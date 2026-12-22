mod auth;
mod auto_raid;
mod bots;
mod client_build;
mod db;
mod friends;
mod performance;
mod profile;
mod raid;
mod seasons;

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
    scenes: BTreeMap<u32, Arc<warzone_app_client::Scene>>,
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
    fn scenes(&self, _account: &str) -> Result<&BTreeMap<u32, Arc<warzone_app_client::Scene>>> {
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
            "Ошибка сервера PvP".into(),
        )
    }
    fn retry() -> Self {
        Self(
            StatusCode::SERVICE_UNAVAILABLE,
            "Действие совпало с другим запросом. Попробуй ещё раз.".into(),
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
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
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
    let seed = warzone_app_client::save::digest(&std::fs::read(pack.join("scene.json"))?);
    use profile::migrate::{self, Mode as Migration};
    let migration = match args.as_slice() {
        [op] if op == "--preview-profile-migration" => Some(Migration::Preview),
        [op] if op == "--migrate-profiles" => Some(Migration::Apply),
        [op] if op == "--rollback-profile-migration" => Some(Migration::Rollback),
        _ => None,
    };
    if let Some(mode) = migration {
        let scene = warzone_app_client::Scene::load(&pack).map_err(anyhow::Error::msg)?;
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
    if let Some(cli) = bots::Cli::parse(&args)? {
        return bots::run(&pack, &seed, cli);
    }
    if let [op, account] = args.as_slice()
        && op == "--test-bot-attack"
    {
        ensure!(test, "--test-bot-attack requires WARZONE_TEST=1");
        let account = account
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid test account"))?;
        let report = auto_raid::test_attack(&pack, &seed, rollout, account)?;
        println!("{report}");
        return Ok(());
    }
    use profile::archive::{self, Mode};
    let archive_mode = match args.as_slice() {
        [op] if op == "--preview-profile-archive" => Some(Mode::Preview),
        [op] if op == "--archive-profiles" => Some(Mode::Apply),
        [op] if op == "--restore-profile-archive" => Some(Mode::Restore),
        _ => None,
    };
    if let Some(mode) = archive_mode {
        let scene = warzone_app_client::Scene::load(&pack).map_err(anyhow::Error::msg)?;
        let pool = db::pool()?;
        let mut db = pool.get()?;
        if mode == Mode::Apply {
            db.batch_execute(archive::SCHEMA)?;
        }
        let report = archive::run(&mut db, &scene, &seed, mode)
            .map_err(|error| anyhow::anyhow!("Profile archive: {}", error.1))?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    if let [op, source] = args.as_slice()
        && op == "--install-hospital"
    {
        let old = std::fs::read(Path::new(source).join("scene.json"))?;
        let scene = warzone_app_client::Scene::load(&pack).map_err(anyhow::Error::msg)?;
        let pool = db::pool()?;
        let mut db = pool.get()?;
        let mut tx = db.transaction()?;
        let report = profile::hospital_release::install(&mut tx, &scene, &old, &seed, now())?;
        tx.commit()?;
        if let Some(r) = report {
            println!(
                "Hospital installed. Recovered {} troops on {} bases.",
                r.troops, r.profiles
            );
        } else {
            println!("Compatible pack ready. No hospital recovery needed.");
        }
        return Ok(());
    }
    let activate_test_rules = args.as_slice() == ["--activate-test-season-rules"];
    let preview_recovery = args.as_slice() == ["--preview-recovery-compensation"];
    let checkpoint_raids = args.as_slice() == ["--checkpoint-raids"];
    ensure!(
        args.is_empty()
            || args.as_slice() == ["--reset-season"]
            || activate_test_rules
            || preview_recovery
            || checkpoint_raids,
        "Usage: warzone-pvp [--test-bot-attack ACCOUNT_ID | --install-hospital OLD_PACK | --reset-season | --checkpoint-raids | --preview-profile-migration | --migrate-profiles | --rollback-profile-migration | --preview-profile-archive | --archive-profiles | --restore-profile-archive | --activate-test-season-rules | --preview-recovery-compensation | --generate-bots [--levels LIST] [--output DIR] [--from DIR] [--apply]]. Set WARZONE_DATABASE_URL."
    );
    ensure!(
        !activate_test_rules || test,
        "--activate-test-season-rules requires WARZONE_TEST=1"
    );
    let pool = db::pool()?;
    if preview_recovery {
        let scene = warzone_app_client::Scene::load(&pack).map_err(anyhow::Error::msg)?;
        let mut db = pool.get()?;
        let mut tx = db.build_transaction().read_only(true).start()?;
        let report = profile::recovery_compensation::preview(&mut tx, &scene, &seed, now())
            .map_err(|error| anyhow::anyhow!("Recovery compensation preview: {}", error.1))?;
        println!(
            "Recovery compensation preview: {} troops on {} bases",
            report.troops, report.profiles
        );
        return Ok(());
    }
    {
        let mut db = pool.get()?;
        let mut tx = db.transaction()?;
        // Serialize schema and season initialization across instances.
        tx.query_one("SELECT pg_advisory_xact_lock(57241801)", &[])?;
        tx.batch_execute(db::SCHEMA)?;
        tx.batch_execute(db::RAID_REPLAY_SCHEMA)?;
        tx.batch_execute(profile::checkpoint::SCHEMA)?;
        if args.is_empty() {
            profile::migrate::require_current(&mut tx)?;
        }
        if test {
            tx.batch_execute(db::TEST_GRANTS)?;
        }
        if checkpoint_raids {
            let count = profile::journal::checkpoint_all(&mut tx)
                .map_err(|error| anyhow::anyhow!("Raid checkpoint failed: {}", error.1))?;
            raid::replay::checkpoint_ai(&mut tx)
                .map_err(|error| anyhow::anyhow!("AI checkpoint failed: {}", error.1))?;
            tx.commit()?;
            println!("Checkpointed {count} split raid profiles");
            return Ok(());
        }
        if activate_test_rules {
            let ends = seasons::activate_test_rules(&mut tx, &seed, now())
                .map_err(|err| anyhow::anyhow!("Test season update failed: {}", err.1))?;
            tx.commit()?;
            println!("Test season rules updated. Deadline (Unix seconds): {ends}");
            return Ok(());
        }
        if !args.is_empty() {
            let ends = seasons::reset_timer(&mut tx, &seed, now())
                .map_err(|err| anyhow::anyhow!("Season reset failed: {}", err.1))?;
            tx.commit()?;
            println!("Season timer reset. Deadline (Unix seconds): {ends}");
            return Ok(());
        }
        if !test {
            tx.execute(
                "INSERT INTO player_activity_start DEFAULT VALUES ON CONFLICT DO NOTHING",
                &[],
            )?;
        }
        raid::restore_cooldowns(&mut tx, profile::clock())?;
        seasons::initialize(&mut tx, &seed, now())
            .map_err(|err| anyhow::anyhow!("Season initialization failed: {}", err.1))?;
        tx.commit()?;
    }
    let listen = default("WARZONE_LISTEN", "127.0.0.1:8091");
    let secret = match env::var("WARZONE_AUTH_KEY") {
        Ok(key) => key.into_bytes(),
        Err(_) if test => {
            let mut key = vec![0; 32];
            getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("{e}"))?;
            key
        }
        Err(_) => anyhow::bail!("Set WARZONE_AUTH_KEY"),
    };
    ensure!(
        secret.len() >= 32,
        "WARZONE_AUTH_KEY must contain at least 32 bytes"
    );
    let webhook_secret = match env::var("WARZONE_TELEGRAM_WEBHOOK_SECRET") {
        Ok(value) => value,
        Err(_) if test => auth::TEST_WEBHOOK_SECRET.into(),
        Err(_) => anyhow::bail!("Set WARZONE_TELEGRAM_WEBHOOK_SECRET"),
    };
    ensure!(
        (32..=256).contains(&webhook_secret.len())
            && webhook_secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid WARZONE_TELEGRAM_WEBHOOK_SECRET"
    );
    ensure!(
        test || webhook_secret != auth::TEST_WEBHOOK_SECRET,
        "Generate a private webhook secret"
    );
    let telegram_token = env::var("WARZONE_TELEGRAM_BOT_TOKEN").ok().filter(|token| {
        token.split_once(':').is_some_and(|(id, key)| {
            !id.is_empty()
                && id.bytes().all(|c| c.is_ascii_digit())
                && !key.is_empty()
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        })
    });
    let telegram_chat_url = env::var("WARZONE_TELEGRAM_CHAT_URL")
        .unwrap_or_else(|_| "https://t.me/warzone_restoration".into());
    let telegram_tunnel_port = match env::var("WARZONE_TELEGRAM_TUNNEL_PORT") {
        Ok(port) => Some(port.parse::<NonZeroU16>().map_err(|_| {
            anyhow::anyhow!("WARZONE_TELEGRAM_TUNNEL_PORT must be a nonzero TCP port")
        })?),
        Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => anyhow::bail!("Invalid WARZONE_TELEGRAM_TUNNEL_PORT"),
    };
    let telegram_long_poll = env::var("WARZONE_TELEGRAM_LONG_POLL").as_deref() == Ok("1");
    ensure!(
        !telegram_long_poll || (!test && telegram_token.is_some()),
        "WARZONE_TELEGRAM_LONG_POLL requires a production Telegram bot token"
    );
    let mut scene = warzone_app_client::Scene::load(&pack).map_err(anyhow::Error::msg)?;
    let auto_raids = auto_raid::configured()?;
    let siege_models = raid::ai::Models::load().map_err(anyhow::Error::msg)?;
    if let (Some(policy), Some(value)) = (&playtest_policy, &playtest_value) {
        ensure!(
            rollout == raid::ai::Rollout::BotPercent(0),
            "Select a single PvP test AI"
        );
        warzone_app_client::battle::configure_pvp_playtest(
            &mut scene,
            Path::new(policy),
            Path::new(value),
            96,
        )
        .map_err(anyhow::Error::msg)?;
        println!("PvP test AI: PUCT96 ({})", Path::new(policy).display());
    }
    println!("PvP defence rollout: {rollout:?}");
    {
        let mut db = pool.get()?;
        let mut tx = db.transaction()?;
        tx.query_one("SELECT pg_advisory_xact_lock(57241801)", &[])?;
        let paid = profile::land_compensation::migrate(&mut tx, &scene, &seed, now())
            .map_err(|error| anyhow::anyhow!("Land compensation migration: {}", error.1))?;
        let recovery = profile::recovery_compensation::migrate(&mut tx, &scene, &seed, now())
            .map_err(|error| anyhow::anyhow!("Recovery compensation migration: {}", error.1))?;
        tx.commit()?;
        if let Some(paid) = paid {
            println!("Land compensation migration complete: {paid} accounts credited");
        }
        if let Some(report) = recovery {
            println!(
                "Recovery compensation complete: {} troops on {} bases",
                report.troops, report.profiles
            );
        }
    }
    let mut scenes = BTreeMap::new();
    for language in 0..=2 {
        let mut localized = scene.clone();
        if language != 1 {
            localized
                .select_language(language)
                .map_err(anyhow::Error::msg)?;
        }
        scenes.insert(language, Arc::new(localized));
    }
    let app = Arc::new(Service {
        replay_rules: warzone_app_client::save::digest(&std::fs::read(env::current_exe()?)?),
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
    // Sign-in, sign-out and Telegram callbacks must stay available during rollout.
    let pvp = Router::new()
        .route("/nickname", post(auth::nickname))
        .route("/presence", post(profile::presence))
        .route("/profile", get(profile::open))
        .route("/profile/action", post(profile::apply))
        .route_layer(axum::middleware::from_fn_with_state(
            client_build::ManifestFile::configured(test),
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
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let listener = Listener::bind(&listen).await?;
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
            println!("PvP API listening on {listen}");
            listener.serve(routes).await?;
            Ok(())
        })
}
