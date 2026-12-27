include!(concat!(env!("OUT_DIR"), "/api.rs"));

mod auth;
mod auto_raid;
mod bots;
mod client_build;
mod db;
mod friends;
mod identity {
    include!(concat!(env!("OUT_DIR"), "/identity.rs"));

    pub(crate) fn valid_length(name: &str) -> bool {
        (MIN_LENGTH..=MAX_LENGTH).contains(&name.chars().count())
    }
}
mod performance;
mod profile;
mod raid;
mod seasons;
mod startup;
mod telegram;
mod tuning {
    include!(concat!(env!("OUT_DIR"), "/tuning.rs"));
}

use anyhow::ensure;
use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use db::{Connection, Manager};
use postgres::error::SqlState;
use r2d2::Pool;
use serde_json::json;
use std::{
    collections::BTreeMap,
    env,
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU16,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type App = Arc<Service>;
type Result<T> = std::result::Result<T, Error>;

struct Service {
    db: Pool<Manager>,
    scenes: BTreeMap<u32, Arc<warzone_shared::Scene>>,
    seed: String,
    replay_rules: String,
    rollout: raid::ai::Rollout,
    siege_models: raid::ai::Models,
    webhook_secret: String,
    telegram_token: Option<String>,
    telegram_chat_url: String,
    telegram_tunnel_port: Option<NonZeroU16>,
    friend_notifications_ready: tokio::sync::Notify,
    secret: Vec<u8>,
    test: bool,
    test_banknotes_floor: i64,
    raid_fixtures: bool,
    raid_journals: profile::journal::Cache,
    raid_previews: raid::preview::Cache,
    raid_defences: raid::DefenceCache,
}
impl Service {
    fn db(&self) -> Result<Connection> {
        let started = std::time::Instant::now();
        let db = self.db.get().map_err(Error::internal);
        performance::record("pool_wait", started.elapsed(), db.is_ok());
        db
    }
    fn scenes(&self, _account: &str) -> Result<&BTreeMap<u32, Arc<warzone_shared::Scene>>> {
        Ok(&self.scenes)
    }
    fn telegram_agent(&self, timeout: Duration) -> ureq::Agent {
        let mut builder = ureq::AgentBuilder::new().timeout(timeout).redirects(0);
        if let Some(port) = self.telegram_tunnel_port {
            // Change the TCP destination. The URL still selects Telegram's TLS name.
            builder = builder.resolver(move |origin: &str| {
                if origin != "api.telegram.org:443" {
                    return Err(std::io::Error::other(
                        "Unexpected Telegram tunnel destination",
                    ));
                }
                Ok(vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port.get()))])
            });
        }
        builder.build()
    }
}
#[derive(Debug)]
struct Error(StatusCode, String);
impl Error {
    fn bad(reason: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, reason.into())
    }
    fn internal(reason: impl std::fmt::Display) -> Self {
        eprintln!("Warzone PvP: {reason}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            api_text!(ru, system.error).into(),
        )
    }
    fn retry() -> Self {
        Self(
            StatusCode::SERVICE_UNAVAILABLE,
            api_text!(ru, system.retry).into(),
        )
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(Error::internal)?
}
impl From<postgres::Error> for Error {
    fn from(error: postgres::Error) -> Self {
        if matches!(
            error.code(),
            Some(&SqlState::T_R_SERIALIZATION_FAILURE | &SqlState::T_R_DEADLOCK_DETECTED)
        ) {
            return Self::retry();
        }
        Self::internal(error)
    }
}

fn retry_transaction<T>(mut work: impl FnMut() -> Result<T>) -> Result<T> {
    for attempt in 0..4 {
        match work() {
            Err(Error(StatusCode::SERVICE_UNAVAILABLE, _)) if attempt < 3 => {
                std::thread::sleep(std::time::Duration::from_millis(3 << attempt));
            }
            result => return result,
        }
    }
    unreachable!()
}
impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::internal(error)
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let body = if self.0 == StatusCode::BAD_REQUEST
            && self.1 == warzone_shared::systems::INSUFFICIENT_ENERGY
        {
            json!({"code": self.1, "error": api_text!(ru, battle.insufficient_energy)})
        } else {
            json!({"error": self.1})
        };
        (self.0, Json(body)).into_response()
    }
}

#[tokio::test]
async fn energy_rejection_includes_a_code_and_a_readable_message() {
    let code = warzone_shared::systems::INSUFFICIENT_ENERGY;
    let response = Error::bad(code).into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["code"], "insufficient_energy");
    assert_eq!(body["error"], api_text!(ru, battle.insufficient_energy));
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn random_hex(bytes: usize) -> Result<String> {
    let mut random = vec![0; bytes];
    getrandom::fill(&mut random).map_err(Error::internal)?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

enum Listener {
    Tcp(tokio::net::TcpListener),
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
}

impl Listener {
    async fn bind(address: &str) -> anyhow::Result<Self> {
        if let Some(path) = address.strip_prefix("unix:") {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let path = Path::new(path);
                ensure!(path.is_absolute(), "Use an absolute Unix socket path");
                let listener = tokio::net::UnixListener::bind(path)?;
                // As with the loopback listener, allow a local reverse proxy
                // running under a different user to connect.
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
                return Ok(Self::Unix(listener));
            }
            #[cfg(not(unix))]
            {
                let _ = path;
                anyhow::bail!("Unix sockets are unavailable on this platform");
            }
        }
        let listener = tokio::net::TcpListener::bind(address).await?;
        ensure!(
            listener.local_addr()?.ip().is_loopback(),
            "Bind the PvP API to loopback, behind the web proxy"
        );
        Ok(Self::Tcp(listener))
    }

    async fn serve(self, routes: Router) -> std::io::Result<()> {
        match self {
            Self::Tcp(listener) => axum::serve(listener, routes).await,
            #[cfg(unix)]
            Self::Unix(listener) => axum::serve(listener, routes).await,
        }
    }
}

fn main() -> anyhow::Result<()> {
    let default = |name, value: &str| env::var(name).unwrap_or_else(|_| value.to_owned());
    let pack = PathBuf::from(default("WARZONE_PACK", "assets/pack"));
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let [op, rest @ ..] = args.as_slice()
        && op == "--profile-event-report"
    {
        ensure!(
            rest.len() <= 1,
            "Usage: --profile-event-report [ACCOUNT_ID]"
        );
        let account = rest
            .first()
            .map(|s| {
                s.to_str()
                    .ok_or_else(|| anyhow::anyhow!("Invalid account ID"))
            })
            .transpose()?;
        let pool = db::pool()?;
        let mut db = pool.get()?;
        let report = profile::events::report(&mut db, account)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    // Bot import validates renderable defences. Release verification checks all
    // media. Live game requests and save migrations need only scene.json.
    let bots_cli = bots::Cli::parse(&args)?;
    let (mut scene, seed) = if bots_cli.is_some() || args.as_slice() == ["--release-info"] {
        warzone_shared::Scene::load_with_seed(&pack)
    } else {
        warzone_shared::Scene::load_gameplay(&pack)
    }
    .map_err(anyhow::Error::msg)?;
    // A release check must run against the actual executable and pack with no
    // credentials, database connection, scheduler or HTTP listener.
    if args.as_slice() == ["--release-info"] {
        println!(
            "{}",
            json!({
                "scene": seed,
                "contract": warzone_shared::tuning::CONTRACT_HASH,
                "balance": warzone_shared::tuning::BALANCE_HASH,
                "server": tuning::BALANCE_HASH,
                "events": seasons::events::EVENT_HASH,
            })
        );
        return Ok(());
    }
    use profile::migrate::{self, Mode as Migration};
    let migration = match args.as_slice() {
        [op] if op == "--preview-profile-migration" => Some(Migration::Preview),
        [op] if op == "--migrate-profiles" => Some(Migration::Apply),
        [op] if op == "--rollback-profile-migration" => Some(Migration::Rollback),
        _ => None,
    };
    if let Some(mode) = migration {
        let pool = db::pool()?;
        let mut db = pool.get()?;
        let report = migrate::run(&mut db, &scene, &seed, mode)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let test = env::var("WARZONE_TEST").as_deref() == Ok("1");
    let rollout = raid::ai::Rollout::parse(
        &env::var("WARZONE_PVP_DEFENCE_TRIAL").unwrap_or_default(),
        env::var("WARZONE_PVP_SIEGE_PERCENT")
            .unwrap_or_else(|_| "0".into())
            .parse()?,
    )?;
    let test_banknotes_floor = env::var("WARZONE_TEST_BANKNOTES_FLOOR")
        .ok()
        .map(|amount| amount.parse::<i64>())
        .transpose()?;
    ensure!(
        test_banknotes_floor
            .is_none_or(|amount| test && (1..i64::from(i32::MAX)).contains(&amount)),
        "WARZONE_TEST_BANKNOTES_FLOOR requires WARZONE_TEST=1 and a positive amount below i32::MAX"
    );
    let playtest_policy = env::var_os("WARZONE_TEST_PVP_POLICY");
    let playtest_value = env::var_os("WARZONE_TEST_PVP_VALUE");
    ensure!(
        (playtest_policy.is_none() && playtest_value.is_none())
            || (test && playtest_policy.is_some() && playtest_value.is_some()),
        "WARZONE_TEST_PVP_POLICY and WARZONE_TEST_PVP_VALUE require each other and WARZONE_TEST=1"
    );
    if let Some(cli) = bots_cli {
        return bots::run(scene, &seed, cli);
    }
    if let [op, account] = args.as_slice()
        && op == "--test-bot-attack"
    {
        ensure!(test, "--test-bot-attack requires WARZONE_TEST=1");
        let account = account
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid test account"))?;
        let report = auto_raid::test_attack(&scene, &seed, rollout, account)?;
        println!("{report}");
        return Ok(());
    }
    if let [op, source] = args.as_slice()
        && (op == "--install-pack" || op == "--preview-pack")
    {
        let old = std::fs::read(Path::new(source).join("scene.json"))?;
        let pool = db::pool()?;
        let mut db = pool.get()?;
        let mut tx = db.transaction()?;
        let changed = profile::pack::install(&mut tx, &scene, &old, &seed, now())?;
        if op == "--preview-pack" {
            tx.rollback()?;
            println!("Pack preview rolled back. Profiles requiring updates: {changed}.");
        } else {
            tx.commit()?;
            println!("Compatible pack installed. Updated {changed} profiles.");
        }
        return Ok(());
    }
    let activate_test_rules = args.as_slice() == ["--activate-test-season-rules"];
    let checkpoint_raids = args.as_slice() == ["--checkpoint-raids"];
    ensure!(
        args.is_empty()
            || args.as_slice() == ["--reset-season"]
            || activate_test_rules
            || checkpoint_raids,
        "Usage: warzone-pvp [--release-info | --test-bot-attack ACCOUNT_ID | --preview-pack OLD_PACK | --install-pack OLD_PACK | --profile-event-report | --reset-season | --checkpoint-raids | --preview-profile-migration | --migrate-profiles | --rollback-profile-migration | --activate-test-season-rules | --generate-bots [--levels LIST] [--output DIR] [--from DIR | --layouts FILE] [--apply] [--refresh]]. Set WARZONE_DATABASE_URL."
    );
    ensure!(
        !activate_test_rules || test,
        "--activate-test-season-rules requires WARZONE_TEST=1"
    );
    if !args.is_empty() {
        let pool = db::pool()?;
        let mut db = pool.get()?;
        let mut tx = db.transaction()?;
        startup::schema(&mut tx, test)?;
        if checkpoint_raids {
            let count = profile::journal::checkpoint_all(&mut tx)
                .map_err(|error| anyhow::anyhow!("Raid checkpoint failed: {}", error.1))?;
            raid::replay::checkpoint_ai(&mut tx)
                .map_err(|error| anyhow::anyhow!("AI checkpoint failed: {}", error.1))?;
            tx.commit()?;
            println!("Checkpointed {count} split raid profiles");
            return Ok(());
        }
        profile::pack::require_ready(&mut tx, &seed)?;
        if activate_test_rules {
            let ends = seasons::activate_test_rules(&mut tx, &seed, now())
                .map_err(|err| anyhow::anyhow!("Test season update failed: {}", err.1))?;
            tx.commit()?;
            println!("Test season rules updated. Deadline (Unix seconds): {ends}");
            return Ok(());
        }
        let ends = seasons::reset_timer(&mut tx, &seed, now())
            .map_err(|err| anyhow::anyhow!("Season reset failed: {}", err.1))?;
        tx.commit()?;
        println!("Season timer reset. Deadline (Unix seconds): {ends}");
        return Ok(());
    }

    let settings = startup::Settings::load(test)?;
    let auto_raids = auto_raid::configured()?;
    let siege_models = raid::ai::Models::load().map_err(anyhow::Error::msg)?;
    if let (Some(policy), Some(value)) = (&playtest_policy, &playtest_value) {
        ensure!(
            rollout == raid::ai::Rollout::BotPercent(0),
            "Select a single PvP test AI"
        );
        warzone_shared::battle::configure_pvp_playtest(
            &mut scene,
            Path::new(policy),
            Path::new(value),
            96,
        )
        .map_err(anyhow::Error::msg)?;
        println!("PvP test AI: PUCT96 ({})", Path::new(policy).display());
    }
    println!("PvP defence rollout: {rollout:?}");
    let scenes = scene
        .localized_scenes()
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .enumerate()
        .map(|(language, localized)| (language as u32, Arc::new(localized)))
        .collect();
    let replay_rules = warzone_shared::save::digest(&std::fs::read(env::current_exe()?)?);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let pool = db::pool()?;
    let listener = {
        let mut db = pool.get()?;
        settings.start(&mut db, &seed, &runtime)?
    };
    let startup::Settings {
        listen,
        secret,
        webhook_secret,
        telegram_token,
        telegram_chat_url,
        telegram_tunnel_port,
        telegram_long_poll,
        ..
    } = settings;
    let app = Arc::new(Service {
        replay_rules,
        rollout,
        siege_models,
        db: pool,
        scenes,
        seed,
        webhook_secret,
        telegram_token,
        telegram_chat_url,
        telegram_tunnel_port,
        friend_notifications_ready: tokio::sync::Notify::new(),
        secret,
        test,
        test_banknotes_floor: test_banknotes_floor.unwrap_or_default(),
        raid_fixtures: test && env::var("WARZONE_TEST_RAIDS").as_deref() == Ok("1"),
        raid_journals: Default::default(),
        raid_previews: Default::default(),
        raid_defences: Default::default(),
    });
    drop(scene);
    // Keep the build check ahead of JSON decoding and any profile/lease writes.
    // Legacy Telegram sign-in, sign-out and callbacks stay available during rollout.
    let pvp = Router::new()
        .route("/gift", post(auth::gift))
        .route("/nickname", post(auth::nickname))
        .route("/presence", post(profile::presence))
        .route("/profile", get(profile::open))
        .route("/profile/action", post(profile::apply));
    let pvp = if test {
        pvp.route("/test/gift", post(profile::test_gift))
    } else {
        pvp
    };
    let pvp = pvp
        .route_layer(axum::middleware::from_fn_with_state(
            client_build::ManifestFile::configured(test, &app.seed),
            client_build::enforce,
        ))
        .route("/telegram/start", post(auth::start))
        .route("/telegram/verify", post(auth::verify))
        .route("/telegram/mini-app", post(auth::mini_app_login))
        .route("/telegram/webhook", post(auth::webhook))
        .route("/me", get(auth::me))
        .route("/logout", post(auth::logout));
    let routes = Router::new()
        .nest("/api/pvp", pvp)
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(axum::middleware::map_response(
            |mut res: Response| async move {
                res.headers_mut()
                    .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
                res
            },
        ))
        .with_state(app.clone());
    runtime.block_on(async {
        performance::spawn(app.clone());
        raid::replay::packing::spawn(app.clone());
        friends::start_delivery(&app);
        seasons::spawn(app.clone());
        if let Some(model) = auto_raids {
            auto_raid::spawn(app.clone(), model);
        }
        if telegram_long_poll {
            auth::start_polling(&app);
        }
        println!(
            "Shared rules {}, server rules {}",
            warzone_shared::tuning::BALANCE_HASH,
            tuning::BALANCE_HASH
        );
        println!("PvP API listening on {listen}");
        listener.serve(routes).await?;
        Ok(())
    })
}
