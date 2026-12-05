use crate::{App, Error, Result, auth::player, raid, raid_history, seasons};
use crate::{db::QueryRows, params};
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use postgres::{GenericClient, IsolationLevel};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    time::{Duration, Instant},
};
use warzone_app_client::{
    Scene,
    battle::{GRID, OFFSET, TutorialCommand},
    mission::{Command, TurnStage},
    online::{
        BaseVisit, Defence, FriendList, LeagueNotice, Operation, RAID, SeasonReward, Standing,
        Update,
    },
    online_delta::{DeltaReply, PROTOCOL, Reply},
    production::State as GameState,
};

pub(crate) fn clock() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn seed_raid_fixture(state: &mut GameState, scene: &Scene, fixture: &str) -> Result<()> {
    if fixture.starts_with("ai-") {
        return crate::test_bases::seed(state, scene, fixture).map_err(Error::internal);
    }
    let (level, plot, buildings): (i64, u32, &[u32]) = match fixture {
        "alpha" | "bravo" | "delta" => (5, 0, &[]),
        "echo" => (5, 334, &[1007, 1016, 1010]),
        "foxtrot" => (7, 505, &[1021, 1019, 1021]),
        "golf" => (10, 572, &[1038, 1020, 1016]),
        _ => return Ok(()),
    };
    let exp = scene
        .progression
        .as_ref()
        .and_then(|p| p.levels.iter().find(|l| l.id == level))
        .ok_or_else(|| Error::internal("Missing test base level"))?
        .experience;
    for (key, value) in [
        ("level", level),
        ("exp", exp),
        ("playMoney", if plot == 0 { 8000 } else { 250_000 }),
        ("fuel", 500),
        ("iron", if plot == 0 { 0 } else { 80 }),
    ] {
        state.resources.insert(key.into(), value);
    }
    let preferences = state
        .systems
        .as_mut()
        .ok_or_else(|| Error::internal("Missing preferences"))?;
    for key in [
        "TutorialComplete",
        "tutorialCompleted",
        "Mission-5000",
        "TutorialPVPComplete",
    ] {
        preferences.set(key.into(), 1);
    }
    for entity in state
        .entities
        .values_mut()
        .filter(|v| v["isInBattle"] == true)
    {
        entity["isInBattle"] = false.into();
    }
    state.sync_preferences();
    if plot != 0 {
        // Build through the normal APIs so fixture profiles have valid
        // purchase/construction receipts and remain editable from the game.
        let mut wall = clock() / 1000 - 86_400;
        *state = state
            .buy_expansion(
                scene,
                plot,
                warzone_app_client::expansions::Payment::Coins,
                wall,
            )
            .map_err(Error::internal)?
            .0;
        let [px, py] =
            warzone_app_client::world::expansion_position(plot as i32).map_err(Error::internal)?;
        let mut plots = state.owned_plots().map_err(Error::internal)?;
        plots.sort_by_key(|[x, y]| (x - px).abs() + (y - py).abs());
        let facing = if level == 7 {
            warzone_app_client::world::SW
        } else {
            warzone_app_client::world::SE
        };
        let mut word = plot;
        let mut entropy = || {
            word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Ok(word)
        };
        for &id in buildings {
            let [bx, by] = plots
                .iter()
                .flat_map(|&[x, y]| {
                    (6 * x..6 * x + 6)
                        .flat_map(move |bx| (6 * y..6 * y + 6).map(move |by| [bx, by]))
                })
                .find(|&[bx, by]| state.placement_type(scene, id, "", bx, by, facing).is_ok())
                .ok_or_else(|| {
                    Error::internal(format!(
                        "No position for building {id} on test base {fixture}"
                    ))
                })?;
            *state = state
                .buy_building(scene, id, bx, by, facing, wall, &mut entropy)
                .map_err(Error::internal)?
                .0;
            let uid = state
                .selected
                .clone()
                .expect("purchased building is selected");
            wall += state.entities[&uid]["buildTotalTime"].as_i64().unwrap_or(0);
            if state.construction_pending(scene, &uid) {
                *state = state
                    .finish_construction(scene, &uid, wall, &mut entropy)
                    .map_err(Error::internal)?
                    .0;
            }
        }
        state.selected = None;
    }
    state.validate(scene).map_err(Error::internal)
}

#[derive(Serialize, Deserialize)]
struct ProfileView {
    state: GameState,
    in_mission: bool,
}

pub(crate) fn view_json(state: &GameState) -> Result<String> {
    let view = ProfileView {
        state: GameState {
            format: state.format.clone(),
            seed_sha256: state.seed_sha256.clone(),
            revision: state.revision,
            test_only: state.test_only,
            resources: Default::default(),
            inventory: Default::default(),
            entities: Default::default(),
            camera: state.camera,
            selected: state.selected.clone(),
            actions: Default::default(),
            last_action_time: state.last_action_time,
            systems: state.systems.clone(),
            mission: None,
        },
        in_mission: state.mission.is_some(),
    };
    Ok(serde_json::to_string(&view)?)
}

struct StoredProfile {
    revision: u64,
    state: GameState,
    history: Option<raid_history::Boundary>,
}

fn read(
    app: &App,
    scene: &Scene,
    db: &mut impl GenericClient,
    account: &str,
) -> Result<StoredProfile> {
    let test_identity = if app.raid_fixtures {
        Some(db.query_row(
            "SELECT identity FROM accounts WHERE id=$1",
            params![account],
            |r| r.try_get::<_, String>(0),
        )?)
    } else {
        None
    };
    let test_fixture = test_identity.as_deref().and_then(crate::auth::fixture);
    let alpha = test_fixture == Some("alpha");
    let entropy = || getrandom::u32().map_err(|e| e.to_string());
    if let Some(raid_history::Loaded {
        mut revision,
        mut state,
        mut history,
        mut needs_view,
    }) = raid_history::load(db, &app.raid_journals, account)?
    {
        if state.seed_sha256 != app.seed {
            return Err(Error(
                StatusCode::CONFLICT,
                "Для профиля требуется совместимая карта".into(),
            ));
        }
        let balance_changed = state
            .adopt_balance(scene, clock() / 1000)
            .map_err(Error::internal)?;
        let defence_changed = state.restore_defence_achievement();
        if balance_changed {
            revision += 1;
        }
        if balance_changed || defence_changed {
            write_state(
                db,
                account,
                u64::try_from(revision).map_err(Error::internal)?,
                &state,
            )?;
            history = None;
            needs_view = false;
        }
        if alpha
            && state.mission.is_none()
            && let Some(next) = state
                .grant_test_zombies(scene, clock() / 1000, entropy)
                .map_err(Error::internal)?
        {
            let lookup = crate::db::ProfileLookup::from(&next);
            let updated = db.execute(
                "UPDATE game_profiles SET revision=revision+1,state=$1,
                 base_level=$4,base_honor=$5,scene_seed=$6,view_state=$7,
                 raid_history=NULL,raid_history_revision=NULL WHERE account_id=$2 AND revision=$3",
                params![
                    serde_json::to_string(&next)?,
                    account,
                    revision,
                    lookup.level,
                    lookup.honor,
                    lookup.seed,
                    view_json(&next)?
                ],
            )?;
            if updated != 1 {
                return Err(Error(
                    StatusCode::CONFLICT,
                    "Профиль изменился. Повтори запрос.".into(),
                ));
            }
            revision += 1;
            state = next;
            history = None;
            needs_view = false;
        }
        if needs_view {
            db.execute(
                "UPDATE game_profiles SET view_state=$2 WHERE account_id=$1",
                params![account, view_json(&state)?],
            )?;
        }
        warzone_app_client::online::update_league(&mut state);
        return Ok(StoredProfile {
            revision: u64::try_from(revision).map_err(Error::internal)?,
            state,
            history,
        });
    }
    let mut state = GameState::seed(scene, app.seed.clone()).map_err(Error::internal)?;
    if let Some(fixture) = test_fixture {
        seed_raid_fixture(&mut state, scene, fixture)?;
        if alpha
            && let Some(next) = state
                .grant_test_zombies(scene, clock() / 1000, entropy)
                .map_err(Error::internal)?
        {
            state = next;
        }
    }
    warzone_app_client::online::update_league(&mut state);
    let lookup = crate::db::ProfileLookup::from(&state);
    db.execute(
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed,view_state)
         VALUES ($1,0,$2,$3,$4,$5,$6)",
        params![
            account,
            serde_json::to_string(&state)?,
            lookup.level,
            lookup.honor,
            lookup.seed,
            view_json(&state)?
        ],
    )?;
    Ok(StoredProfile {
        revision: 0,
        state,
        history: None,
    })
}

#[derive(Deserialize)]
pub struct OpenQuery {
    #[serde(default)]
    playing: bool,
}

pub async fn presence(
    State(app): State<App>,
    headers: HeaderMap,
    Json(()): Json<()>,
) -> Result<StatusCode> {
    tokio::task::spawn_blocking(move || {
        let account = player(&app, &headers)?;
        let mut db = app.db()?;
        let mut tx = db.transaction()?;
        crate::db::lock_account(&mut tx, &account)?;
        raid::mark_online(&mut tx, &account, clock())?;
        tx.commit()?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
    .map_err(Error::internal)?
}

pub async fn open(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<OpenQuery>,
) -> Result<Json<Update>> {
    tokio::task::spawn_blocking(move || {
        crate::retry_transaction(|| open_profile(&app, &headers, query.playing))
    })
    .await
    .map_err(Error::internal)?
}

fn open_profile(app: &App, headers: &HeaderMap, playing: bool) -> Result<Json<Update>> {
    let account = player(app, headers)?;
    check_land_pricing(app, headers)?;
    let scenes = app.scenes(&account)?;
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    crate::db::lock_account(&mut tx, &account)?;
    let scene = &scenes[&1];
    let now_ms = clock();
    if playing {
        raid::mark_online(&mut tx, &account, now_ms)?;
    }
    let season_end = seasons::current(&mut tx, &app.seed, now_ms / 1000)?;
    let StoredProfile {
        mut revision,
        mut state,
        ..
    } = read(app, scene, &mut tx, &account)?;
    let raid = raid::current(&mut tx, &account)?.map(|(_, mission)| mission);
    let mut context = (**scenes
        .get(&state.language_id())
        .expect("loaded game language"))
    .clone();
    raid::prepare_rules(&mut context, raid.as_ref())?;
    let scene = &context;
    let rewards = deliver_rewards(app, &mut tx, scene, &account, &mut state, now_ms / 1000)?;
    let land = crate::land_compensation::deliver_pending(
        &mut tx,
        scene,
        &account,
        &mut state,
        now_ms / 1000,
    )?;
    let mut topped_up = false;
    if app.test_banknotes_floor > 0 && state.mission.is_none() {
        let banknotes = app.test_banknotes_floor - state.resources["realMoney"];
        if banknotes > 0 {
            let prize = SeasonReward {
                banknotes,
                ..Default::default()
            };
            let granted = state
                .grant_league_prize(scene, now_ms / 1000, prize, || {
                    getrandom::u32().map_err(|error| error.to_string())
                })
                .map_err(Error::internal)?;
            topped_up = granted.banknotes > 0;
        }
    }
    if rewards || land || topped_up {
        state.validate(scene).map_err(Error::internal)?;
        revision += 1;
        write_state(&mut tx, &account, revision, &state)?;
    }
    let mut state = raid::with_status(&mut tx, &account, state, season_end)?;
    let award = notice_at_base(&mut tx, &account, &state)?;
    tx.commit()?;
    clear_playtest_history(&mut state);
    Ok(Json(Update {
        revision,
        state,
        now_ms,
        changed: true,
        message: String::new(),
        visuals: vec![],
        raid,
        defences: vec![],
        standings: vec![],
        friends: None,
        visit: None,
        award,
    }))
}

fn clear_playtest_history(state: &mut GameState) {
    if let Some(session) = &mut state.mission {
        session.battle.clear_pvp_playtest_history();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    revision: u64,
    operation: Operation,
    #[serde(default)]
    delta: Option<u32>,
}

fn validate_position(operation: &Operation) -> Result<()> {
    let point = match operation {
        Operation::Mission(
            Command::Place(p, _)
            | Command::Reposition(_, p)
            | Command::Move(_, p)
            | Command::AttackFrom(_, _, p)
            | Command::Tutorial(TutorialCommand::Route(p)),
        ) => *p,
        Operation::Layout(edit)
        | Operation::BuyBuilding(_, edit)
        | Operation::BuyDecoration(_, edit)
        | Operation::PlaceTrained(_, _, edit) => [edit.x, edit.y],
        _ => return Ok(()),
    };
    if point
        .into_iter()
        .all(|v| (-OFFSET..GRID - OFFSET).contains(&v))
    {
        Ok(())
    } else {
        Err(Error::bad("За пределами карты"))
    }
}

pub async fn apply(
    State(app): State<App>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Result<Response> {
    let start = Instant::now();
    tokio::task::spawn_blocking(move || {
        let mut timing = ActionTiming {
            queue: start.elapsed(),
            ..Default::default()
        };
        if request.delta.is_some_and(|version| version != PROTOCOL) {
            return Err(Error::bad("Неподдерживаемая версия дельт"));
        }
        let (mut update, base) =
            crate::retry_transaction(|| apply_action(&app, &headers, &request, &mut timing))?;
        let encode_delta = Instant::now();
        // The native AI history belongs to the saved raid. The browser's
        // battle type has no matching field for an incremental array patch.
        clear_playtest_history(&mut update.state);
        let reply = if let Some((revision, mut base)) = base {
            clear_playtest_history(&mut base);
            Reply::Delta(Box::new(
                DeltaReply::between(revision, &base, update).map_err(Error::internal)?,
            ))
        } else {
            Reply::Snapshot(Box::new(update))
        };
        let delta_ms = encode_delta.elapsed();
        let encode = Instant::now();
        let mut response = Json(reply).into_response();
        let response_json = encode.elapsed();
        let values = [
            ("app", start.elapsed()),
            ("queue", timing.queue),
            ("auth", timing.auth),
            ("locks", timing.locks),
            ("scene_wait", timing.scene_wait),
            ("scene_context", timing.scene_context),
            ("matchmaking_sql", timing.search.sql),
            ("opponent_load", timing.search.load),
            ("opponent_build", timing.search.build),
            ("league_sql", timing.league_sql),
            ("pool_wait", timing.pool_wait),
            ("load", timing.load),
            ("setup", timing.setup),
            ("rules", timing.rules),
            ("extra_validation", timing.extra_validation),
            ("finalize", timing.finalize),
            ("save_json", timing.save_json),
            ("pg_write", timing.pg_write),
            ("pg_commit", timing.pg_commit),
            ("response_json", response_json),
            ("delta", delta_ms),
        ];
        let value = values
            .into_iter()
            .chain(timing.turn_stages.into_iter().flat_map(|times| {
                ["turn_prepare", "turn_command", "turn_validate"]
                    .into_iter()
                    .zip(times)
            }))
            .map(|(name, duration)| format!("{name};dur={:.3}", duration.as_secs_f64() * 1000.))
            .collect::<Vec<_>>()
            .join(", ");
        response.headers_mut().insert(
            "server-timing",
            HeaderValue::from_str(&value).expect("numeric server timings"),
        );
        Ok(response)
    })
    .await
    .map_err(Error::internal)?
}

#[derive(Default)]
struct ActionTiming {
    search: raid::SearchTiming,
    league_sql: Duration,
    queue: Duration,
    auth: Duration,
    locks: Duration,
    scene_wait: Duration,
    scene_context: Duration,
    pool_wait: Duration,
    load: Duration,
    setup: Duration,
    rules: Duration,
    turn_stages: Option<[Duration; 3]>,
    extra_validation: Duration,
    finalize: Duration,
    save_json: Duration,
    pg_write: Duration,
    pg_commit: Duration,
}

pub(crate) fn write_state(
    db: &mut impl GenericClient,
    account: &str,
    revision: u64,
    state: &GameState,
) -> Result<(Duration, Duration)> {
    let start = Instant::now();
    let lookup = crate::db::ProfileLookup::from(state);
    let raw = serde_json::to_string(state)?;
    let view = view_json(state)?;
    let encoded = Instant::now();
    db.execute(
        "UPDATE game_profiles SET revision=$1,state=$2,base_level=$4,base_honor=$5,scene_seed=$6,
            view_state=$7,raid_history=NULL,raid_history_revision=NULL
         WHERE account_id=$3",
        params![
            i64::try_from(revision).map_err(Error::internal)?,
            raw,
            account,
            lookup.level,
            lookup.honor,
            lookup.seed,
            view
        ],
    )?;
    Ok((encoded.duration_since(start), encoded.elapsed()))
}

fn deliver_rewards(
    app: &App,
    db: &mut impl GenericClient,
    scene: &Scene,
    account: &str,
    state: &mut GameState,
    now: i64,
) -> Result<bool> {
    let season = seasons::deliver(db, scene, account, state, now)?;
    let test = app.test && seasons::deliver_test(db, scene, account, state, now)?;
    Ok(season || test)
}

fn check_land_pricing(app: &App, headers: &HeaderMap) -> Result<()> {
    if !app.test
        && headers
            .get("x-warzone-land-pricing")
            .is_none_or(|version| version != "2")
    {
        return Err(Error(
            StatusCode::UPGRADE_REQUIRED,
            "Обнови вкладку игры, чтобы загрузить новые цены на территории.".into(),
        ));
    }
    Ok(())
}

fn notice_at_base(
    db: &mut impl GenericClient,
    account: &str,
    state: &GameState,
) -> Result<Option<LeagueNotice>> {
    if state.mission.is_some() {
        return Ok(None);
    }
    seasons::pending_notice(db, account)
}

fn check_revision(request: &Request, revision: u64) -> Result<()> {
    if request.revision != revision && !matches!(request.operation, Operation::AcknowledgeAward(_))
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "Профиль уже обновился. Открой игру заново.".into(),
        ));
    }
    Ok(())
}

#[derive(Default)]
struct ViewData {
    defences: Vec<Defence>,
    standings: Vec<Standing>,
    friends: Option<FriendList>,
    visit: Option<BaseVisit>,
}

fn view_data(
    app: &App,
    db: &mut impl GenericClient,
    account: &str,
    operation: &Operation,
    season_end: i64,
    now_ms: i64,
    timing: &mut ActionTiming,
) -> Result<ViewData> {
    let mut data = ViewData::default();
    match operation {
        Operation::DefenceHistory => data.defences = raid::history(db, account, &app.seed, now_ms)?,
        Operation::LeagueStandings => {
            let start = Instant::now();
            data.standings = raid::standings(db, account, &app.seed, season_end)?;
            timing.league_sql = start.elapsed();
        }
        Operation::FriendsList => {
            data.friends = Some(crate::friends::game_list(db, account, &app.seed)?)
        }
        Operation::VisitBase(code) => {
            data.visit = Some(raid::visit(
                &app.scenes(account)?[&1],
                db,
                account,
                code,
                &app.seed,
                now_ms / 1000,
            )?);
        }
        _ => {}
    }
    Ok(data)
}

type ActionResult = (Update, Option<(u64, GameState)>);

/// The browser already has the full profile. Read the small projection in a
/// consistent snapshot when presence and season work do not need a writer.
fn read_view(
    app: &App,
    account: &str,
    request: &Request,
    timing: &mut ActionTiming,
) -> Result<Option<ActionResult>> {
    if request.delta.is_none()
        || !matches!(
            request.operation,
            Operation::PvpStatus
                | Operation::FriendsList
                | Operation::LeagueStandings
                | Operation::VisitBase(_)
        )
    {
        return Ok(None);
    }
    let start = Instant::now();
    let mut db = app.db()?;
    timing.pool_wait = start.elapsed();
    let mut tx = db
        .build_transaction()
        .isolation_level(IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()?;
    let start = Instant::now();
    let now_ms = clock();
    // Actions refresh the lease with ample time to spare. The browser's
    // existing 25-second heartbeat keeps passive reads on this path.
    let row = tx.query_opt(
        "SELECT g.revision,g.view_state,s.ends
         FROM game_profiles g
         JOIN player_presence p USING(account_id)
         CROSS JOIN league_season s
         WHERE g.account_id=$1 AND g.scene_seed=$2 AND g.view_state IS NOT NULL
           AND p.expires_ms>=$3 AND s.ends>$4",
        params![
            account,
            app.seed,
            now_ms + raid::PRESENCE_REFRESH_MARGIN_MS,
            now_ms / 1000
        ],
    )?;
    let Some(row) = row else {
        return Ok(None);
    };
    let revision = u64::try_from(row.try_get::<_, i64>(0)?).map_err(Error::internal)?;
    check_revision(request, revision)?;
    let mut view: ProfileView = serde_json::from_str(row.try_get(1)?)?;
    let season_end = row.try_get(2)?;
    let scene = &app.scenes(account)?[&1];
    if view
        .state
        .adopt_balance(scene, now_ms / 1000)
        .map_err(Error::internal)?
        || view.state.restore_defence_achievement()
    {
        return Ok(None);
    }
    if !view.in_mission {
        if app.raid_fixtures {
            let fixture = tx.query_one(
                "SELECT identity FROM accounts WHERE id=$1",
                params![account],
            )?;
            if crate::auth::fixture(fixture.try_get(0)?) == Some("alpha") {
                return Ok(None);
            }
        }
        if !matches!(request.operation, Operation::VisitBase(_))
            && seasons::has_pending(&mut tx, account, app.test)?
        {
            return Ok(None);
        }
    }
    timing.load = start.elapsed();
    let start = Instant::now();
    let ViewData {
        defences,
        standings,
        friends,
        visit,
    } = view_data(
        app,
        &mut tx,
        account,
        &request.operation,
        season_end,
        now_ms,
        timing,
    )?;
    let base = view.state.clone();
    let state = raid::with_status(&mut tx, account, view.state, season_end)?;
    let award = if view.in_mission {
        None
    } else {
        seasons::pending_notice(&mut tx, account)?
    };
    timing.finalize = start.elapsed();
    let start = Instant::now();
    tx.commit()?;
    timing.pg_commit = start.elapsed();
    Ok(Some((
        Update {
            revision,
            state,
            now_ms,
            changed: false,
            message: String::new(),
            visuals: vec![],
            raid: None,
            defences,
            standings,
            friends,
            visit,
            award,
        },
        Some((revision, base)),
    )))
}

fn apply_action(
    app: &App,
    headers: &HeaderMap,
    request: &Request,
    timing: &mut ActionTiming,
) -> Result<ActionResult> {
    let start = Instant::now();
    let account = player(app, headers)?;
    check_land_pricing(app, headers)?;
    timing.auth = start.elapsed();
    validate_position(&request.operation)?;
    if let Some(view) = read_view(app, &account, request, timing)? {
        return Ok(view);
    }
    let start = Instant::now();
    let scenes = app.scenes(&account)?;
    timing.scene_wait = start.elapsed();
    let pool_start = Instant::now();
    let mut db = app.db()?;
    timing.pool_wait = pool_start.elapsed();
    let mut tx = db.transaction()?;
    // A raid may change the defending profile when it finishes. Take both
    // account locks in a stable order, including when players raid each other.
    let defender = raid::current_defender(&mut tx, &account)?;
    if let Some(defender) = defender.as_deref() {
        let mut accounts = [account.as_str(), defender];
        accounts.sort_unstable();
        for id in accounts {
            crate::db::lock_account(&mut tx, id)?;
        }
    } else {
        crate::db::lock_account(&mut tx, &account)?;
    }
    if raid::current_defender(&mut tx, &account)? != defender {
        return Err(Error::retry());
    }
    timing.locks = start.elapsed();
    let start = Instant::now();
    let StoredProfile {
        mut revision,
        state: mut current,
        history,
    } = read(app, &scenes[&1], &mut tx, &account)?;
    timing.load = start.elapsed();
    let acknowledging_award = matches!(request.operation, Operation::AcknowledgeAward(_));
    check_revision(request, revision)?;
    if matches!(request.operation, Operation::Bank(_)) {
        return Err(Error::bad(
            "Бесплатные банкноты доступны только в одиночной игре",
        ));
    }
    if matches!(&request.operation, Operation::BuyDecoration(id, _) if warzone_app_client::zombies::sold_offline(*id))
    {
        return Err(Error::bad("Эти отряды продаются только в одиночной игре"));
    }
    let setup = Instant::now();
    let now_ms = clock();
    raid::mark_online(&mut tx, &account, now_ms)?;
    let season_end = seasons::current(&mut tx, &app.seed, now_ms / 1000)?;
    let (previous, siege_memory) = if matches!(
        request.operation,
        Operation::Mission(
            Command::Move(..)
                | Command::Attack(..)
                | Command::AttackFrom(..)
                | Command::AttackAll(..)
                | Command::Skip
        )
    ) {
        crate::raid_ai::current_combat(&mut tx, &account)?
    } else {
        (raid::current(&mut tx, &account)?, None)
    };
    let context_started = Instant::now();
    let base_scene = scenes
        .get(&current.language_id())
        .expect("loaded game language")
        .as_ref();
    let mut context = Cow::Borrowed(base_scene);
    if let Some((_, mission)) = &previous {
        raid::prepare_rules(context.to_mut(), Some(mission))?;
    }
    if let Some(memory) = siege_memory {
        let combat = context
            .to_mut()
            .combat
            .as_mut()
            .ok_or_else(|| Error::internal("Missing combat pack"))?;
        warzone_app_client::battle::configure_raid_siege(
            combat,
            app.siege_model.clone(),
            (!memory.is_null()).then_some(memory),
        )
        .map_err(Error::internal)?;
    }
    timing.scene_context = context_started.elapsed();
    let scene = context.as_ref();
    if matches!(
        request.operation,
        Operation::PvpStatus
            | Operation::LeagueStandings
            | Operation::FriendsList
            | Operation::VisitBase(_)
            | Operation::DefenceHistory
            | Operation::AcknowledgeAward(_)
    ) {
        timing.setup = setup.elapsed();
        let view_started = Instant::now();
        if let Operation::AcknowledgeAward(id) = request.operation {
            tx.execute(
                "DELETE FROM league_notices WHERE id=$1 AND account_id=$2",
                params![id, account],
            )?;
        }
        let ViewData {
            defences,
            standings,
            friends,
            visit,
        } = view_data(
            app,
            &mut tx,
            &account,
            &request.operation,
            season_end,
            now_ms,
            timing,
        )?;
        let delta_base = request.delta.map(|_| (revision, current.clone()));
        let changed = visit.is_none()
            && deliver_rewards(app, &mut tx, scene, &account, &mut current, now_ms / 1000)?;
        if changed {
            current.validate(scene).map_err(Error::internal)?;
            revision += 1;
            (timing.save_json, timing.pg_write) =
                write_state(&mut tx, &account, revision, &current)?;
        }
        let state = raid::with_status(&mut tx, &account, current, season_end)?;
        let award = notice_at_base(&mut tx, &account, &state)?;
        timing.finalize = view_started.elapsed();
        let start = Instant::now();
        tx.commit()?;
        timing.pg_commit = start.elapsed();
        return Ok((
            Update {
                revision,
                state,
                now_ms,
                changed: changed || acknowledging_award,
                message: String::new(),
                visuals: vec![],
                raid: None,
                defences,
                standings,
                friends,
                visit,
                award,
            },
            delta_base,
        ));
    }
    let switching = matches!(request.operation, Operation::Mission(Command::NextOpponent));
    let searching = switching
        || matches!(
            request.operation,
            Operation::FindOpponent | Operation::Revenge(_)
        );
    if searching && !switching && previous.is_some() {
        return Err(Error::bad("Сначала заверши текущий бой"));
    }
    let skip = if switching {
        if !current.mission.as_ref().is_some_and(|session| {
            session.battle.mission == RAID
                && session.battle.phase == "placement"
                && session.battle.result.is_none()
                && !current.mission_paused()
        }) {
            return Err(Error::bad("Соперника можно сменить до начала боя"));
        }
        Some(
            previous
                .as_ref()
                .ok_or_else(|| Error::bad("Нет текущего соперника"))?
                .0
                .as_str(),
        )
    } else {
        None
    };
    if switching {
        crate::bots::release_preview(&mut tx, &account, now_ms)?;
    }
    let replacement_base;
    let source = if switching {
        replacement_base = current
            .mission_apply(scene, &Command::CancelPlacement, now_ms / 1000)
            .map_err(Error::bad)?
            .0;
        &replacement_base
    } else {
        &current
    };
    let active = if let Operation::Revenge(result) = request.operation {
        Some(raid::revenge(
            &scenes[&1],
            &mut tx,
            &account,
            &current,
            result,
            now_ms,
        )?)
    } else if searching {
        Some(raid::find_timed(
            &scenes[&1],
            &app.seed,
            &mut tx,
            &account,
            &current,
            skip,
            now_ms,
            &mut timing.search,
        )?)
    } else {
        previous
    };
    // Only matchmaking can open a freshly assigned opponent.
    if matches!(&request.operation, Operation::Mission(Command::Open(name)) if name == RAID) {
        return Err(Error::bad("Сначала найди противника"));
    }
    let starts_battle = matches!(request.operation, Operation::Mission(Command::Start));
    if starts_battle && let Some((defender, _)) = &active {
        raid::ensure_available(&mut tx, &account, defender, now_ms)?;
    }
    if searching && let Some((_, mission)) = &active {
        raid::prepare_rules(context.to_mut(), Some(mission))?;
    }
    let scene = context.as_ref();
    let retreat =
        active.is_some() && matches!(request.operation, Operation::Mission(Command::Retreat));
    let operation = if searching {
        Operation::Mission(Command::Open(RAID.into()))
    } else if retreat {
        Operation::Mission(Command::Surrender)
    } else {
        request.operation.clone()
    };
    // These shared mutators already validate their complete returned state.
    // Keep the fallback for operations without that guarantee, and validate
    // again below if server-side reward delivery changes the result.
    let validated_turn = matches!(
        operation,
        Operation::Mission(_)
            | Operation::Gather(..)
            | Operation::Production(_)
            | Operation::Workshop(_)
            | Operation::Research(_)
            | Operation::Speedup(_)
            | Operation::PlaceTrained(..)
            | Operation::StartWithShortfall(_)
            | Operation::Layout(_)
            | Operation::ToggleAudio(_)
            | Operation::Repair(_)
            | Operation::Settle(
                warzone_app_client::online::Timer::ProductionGathers
                    | warzone_app_client::online::Timer::BuildingRepairs
            )
    );
    timing.setup = setup.elapsed();
    let start = Instant::now();
    let entropy =
        || getrandom::u32().map_err(|e| format!("Не удалось получить случайное число: {e}"));
    timing.turn_stages = None;
    let operation = if matches!(request.operation, Operation::Revenge(_)) {
        source
            .open_raid_revenge(scene, now_ms / 1000, entropy)
            .map(Some)
    } else {
        let mut mark = start;
        let mut prepare = Duration::ZERO;
        let mut command = Duration::ZERO;
        operation.apply_observed(source, scene, now_ms, entropy, |stage| {
            let now = Instant::now();
            let elapsed = now.duration_since(mark);
            mark = now;
            match stage {
                TurnStage::Prepared => prepare = elapsed,
                TurnStage::Applied => command = elapsed,
                TurnStage::Validated => timing.turn_stages = Some([prepare, command, elapsed]),
            }
        })
    }
    .map_err(Error::bad)?;
    timing.rules = start.elapsed();
    let Some((mut state, message)) = operation else {
        let delta_base = request.delta.map(|_| (revision, current.clone()));
        let changed = deliver_rewards(app, &mut tx, scene, &account, &mut current, now_ms / 1000)?;
        if changed {
            current.validate(scene).map_err(Error::internal)?;
            revision += 1;
            (timing.save_json, timing.pg_write) =
                write_state(&mut tx, &account, revision, &current)?;
        }
        let state = raid::with_status(&mut tx, &account, current, season_end)?;
        let award = notice_at_base(&mut tx, &account, &state)?;
        let start = Instant::now();
        tx.commit()?;
        timing.pg_commit = start.elapsed();
        return Ok((
            Update {
                revision,
                state,
                now_ms,
                changed,
                message: String::new(),
                visuals: vec![],
                raid: None,
                defences: vec![],
                standings: vec![],
                friends: None,
                visit: None,
                award,
            },
            delta_base,
        ));
    };
    if !validated_turn {
        let start = Instant::now();
        state.validate(scene).map_err(Error::internal)?;
        timing.extra_validation = start.elapsed();
    }
    let finalize = Instant::now();
    let (visuals, defence) = state.mission.as_mut().map_or_else(
        || (Vec::new(), None),
        |m| {
            (
                std::mem::take(&mut m.battle.visuals),
                m.battle.take_raid_defence_report(),
            )
        },
    );
    let mut matched = None;
    let ongoing_raid = active.is_some()
        && state
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.mission == RAID && m.battle.result.is_none());
    if let Some((defender, mission)) = active {
        if starts_battle
            && state
                .mission
                .as_ref()
                .is_some_and(|m| m.battle.phase == "battle")
        {
            raid::use_revenge(&mut tx, &account, now_ms)?;
            raid::record_start(&mut tx, &account, &defender, now_ms)?;
        }
        if let Operation::Mission(command) = &request.operation
            && let (Some(before), Some(after)) = (&current.mission, &state.mission)
            && before.battle.result.is_none()
            && (starts_battle || before.battle.phase == "battle")
        {
            let recorder = crate::raid_replay::Recorder {
                attacker: &account,
                now_ms,
                rules: &app.replay_rules,
            };
            if starts_battle {
                let ai = crate::raid_ai::at_start(&mut tx, &defender, app.siege_percent)?;
                recorder.start(&mut tx, &defender, &mission, &before.battle, &app.seed, ai)?;
            }
            recorder.append(
                &mut tx,
                revision + 1,
                crate::raid_replay::Turn {
                    command,
                    before: &before.battle,
                    after: &after.battle,
                    events: &visuals,
                    defence,
                },
            )?;
        }
        if switching {
            tx.execute(
                "DELETE FROM active_revenges WHERE account_id=$1",
                params![&account],
            )?;
        }
        if searching {
            crate::bots::reserve(&mut tx, &account, &defender, &mission, &state, now_ms)?;
            raid::record_preview(&mut tx, &account)?;
            tx.execute(
                "INSERT INTO active_raids(attacker,defender,mission,protected_until_ms) VALUES($1,$2,$3,$4)
                 ON CONFLICT(attacker) DO UPDATE SET defender=excluded.defender,mission=excluded.mission,protected_until_ms=excluded.protected_until_ms",
                params![account, defender, serde_json::to_string(&mission)?, now_ms + 2_700_000],
            )?;
            tx.execute(
                "INSERT INTO opponent_visits(attacker,defender,last_seen) VALUES($1,$2,$3)
                 ON CONFLICT(attacker,defender) DO UPDATE SET last_seen=excluded.last_seen",
                params![
                    account,
                    defender,
                    i64::try_from(revision + 1).map_err(Error::internal)?
                ],
            )?;
            matched = Some(mission);
        } else if current
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.result.is_none())
            && state
                .mission
                .as_ref()
                .is_some_and(|m| m.battle.result.is_some())
        {
            tx.execute(
                "UPDATE active_raids SET protected_until_ms=0 WHERE attacker=$1",
                params![account],
            )?;
            let result = raid::settle(
                &mut tx, scene, &account, &defender, &state, &mission, now_ms, season_end,
            )?;
            let honor = |profile: &GameState| crate::db::ProfileLookup::from(profile).honor;
            crate::raid_replay::finish(&mut tx, &account, result, honor(&state) - honor(&current))?;
        }
        if retreat {
            (state, _) = state
                .mission_apply(scene, &Command::Return, now_ms / 1000)
                .map_err(Error::bad)?;
        }
        if state.mission.is_none() {
            crate::bots::release_preview(&mut tx, &account, now_ms)?;
            tx.execute(
                "DELETE FROM active_raids WHERE attacker=$1",
                params![&account],
            )?;
            tx.execute(
                "DELETE FROM active_revenges WHERE account_id=$1",
                params![&account],
            )?;
        }
    }
    warzone_app_client::online::update_league(&mut state);
    if deliver_rewards(app, &mut tx, scene, &account, &mut state, now_ms / 1000)? {
        state.validate(scene).map_err(Error::internal)?;
    }
    timing.finalize = finalize.elapsed();
    (timing.save_json, timing.pg_write) = if ongoing_raid {
        raid_history::write(
            &mut tx,
            &account,
            revision + 1,
            &current,
            &mut state,
            history,
        )?
    } else {
        write_state(&mut tx, &account, revision + 1, &state)?
    };
    let finalize = Instant::now();
    let state = raid::with_status(&mut tx, &account, state, season_end)?;
    let award = notice_at_base(&mut tx, &account, &state)?;
    timing.finalize += finalize.elapsed();
    let start = Instant::now();
    tx.commit()?;
    timing.pg_commit = start.elapsed();
    Ok((
        Update {
            revision: revision + 1,
            state,
            now_ms,
            changed: true,
            message,
            visuals,
            raid: matched,
            defences: vec![],
            standings: vec![],
            friends: None,
            visit: None,
            award,
        },
        request.delta.map(|_| (revision, current)),
    ))
}
