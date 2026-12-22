pub(crate) mod archive;
pub(crate) mod checkpoint;
mod daily;
pub(crate) mod hospital_release;
pub(crate) mod journal;
pub(crate) mod land_compensation;
#[cfg(test)]
mod lookup_tests;
pub(crate) mod migrate;
pub(crate) mod recovery_compensation;

use crate::{App, Error, Result, auth::player, raid, seasons};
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
    battle::{GRID, Mission, OFFSET, TutorialCommand},
    mission::{Command, TurnStage},
    online::{
        BaseVisit, Defence, FriendList, LeagueNotice, Operation, RAID, SeasonReward, Standing,
        Update,
    },
    online_delta::{DeltaReply, JsonDelta, MissionPatch, PROTOCOL, Reply},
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
        return crate::bots::fixtures::seed(state, scene, fixture).map_err(Error::internal);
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
    #[serde(default)]
    raid_balances: Option<[i64; 3]>,
}

pub(crate) fn view_json(state: &GameState) -> Result<String> {
    let view = ProfileView {
        state: GameState {
            format: state.format.clone(),
            facts: state.facts.as_ref().map(|_| Default::default()),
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
        raid_balances: Some(
            warzone_app_client::pvp::RESOURCES
                .map(|key| state.resources.get(key).copied().unwrap_or_default()),
        ),
    };
    Ok(serde_json::to_string(&view)?)
}

pub(crate) fn raid_balances(raw: Option<&str>) -> Result<Option<[i64; 3]>> {
    #[derive(Deserialize)]
    struct Balances {
        raid_balances: Option<[i64; 3]>,
    }
    raw.map(serde_json::from_str::<Balances>)
        .transpose()
        .map(|view| view.and_then(|view| view.raid_balances))
        .map_err(Into::into)
}

struct StoredProfile {
    decode: Duration,
    revision: u64,
    state: GameState,
    history: Option<journal::Boundary>,
    progress_floor: Option<usize>,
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
    if let Some(journal::Loaded {
        decode,
        mut revision,
        mut state,
        mut history,
        mut needs_view,
        mut progress_floor,
        ..
    }) = journal::load(db, &app.raid_journals, account)?
    {
        if !state.profile_migrated() {
            return Err(Error::internal("Profile migration required before play"));
        }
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
            progress_floor = None;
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
                 base_level=$4,base_honor=$5,scene_seed=$6,view_state=$7,truce_until=$8,
                 raid_history=NULL,raid_history_revision=NULL,raid_progress=NULL,raid_progress_floor=NULL WHERE account_id=$2 AND revision=$3",
                params![
                    serde_json::to_string(&next)?,
                    account,
                    revision,
                    lookup.level,
                    lookup.honor,
                    lookup.seed,
                    view_json(&next)?,
                    lookup.truce_until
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
            progress_floor = None;
            needs_view = false;
        }
        if needs_view {
            db.execute(
                "UPDATE game_profiles SET view_state=$2,truce_until=$3 WHERE account_id=$1",
                params![account, view_json(&state)?, state.truce_until()],
            )?;
        }
        warzone_app_client::online::update_league(&mut state);
        return Ok(StoredProfile {
            decode,
            revision: u64::try_from(revision).map_err(Error::internal)?,
            state,
            history,
            progress_floor,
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
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed,view_state,profile_created_on,truce_until)
         VALUES ($1,0,$2,$3,$4,$5,$6,CASE WHEN $7 THEN (now() AT TIME ZONE 'Europe/Moscow')::date END,$8)",
        params![
            account,
            serde_json::to_string(&state)?,
            lookup.level,
            lookup.honor,
            lookup.seed,
            view_json(&state)?,
            !app.test,
            lookup.truce_until
        ],
    )?;
    Ok(StoredProfile {
        decode: Duration::ZERO,
        revision: 0,
        state,
        history: None,
        progress_floor: None,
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
) -> Result<Json<serde_json::Value>> {
    let start = Instant::now();
    let result = tokio::task::spawn_blocking(move || {
        let account = player(&app, &headers)?;
        let mut db = app.db()?;
        let mut tx = db.transaction()?;
        crate::db::lock_for_request(&mut tx, &account, start)?;
        raid::mark_online(&mut tx, &account, clock(), !app.test)?;
        let revision: i64 = tx.query_row(
            "SELECT coalesce((SELECT revision FROM game_profiles WHERE account_id=$1),0)",
            params![account],
            |r| r.try_get(0),
        )?;
        tx.commit()?;
        Ok(Json(serde_json::json!({"revision":revision})))
    })
    .await
    .map_err(Error::internal)?;
    crate::performance::record("presence", start.elapsed(), result.is_ok());
    result
}

pub async fn open(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<OpenQuery>,
) -> Result<impl IntoResponse> {
    let start = Instant::now();
    let result = crate::blocking(move || {
        let queue = start.elapsed();
        let (body, decode) = crate::retry_transaction(|| open_profile(&app, &headers, query.playing, start))?;
        let prepared = start.elapsed();
        // Encoding and dropping a large journal must not block an async worker.
        let mut response = ([("x-warzone-raid-draft", "2")], body).into_response();
        let elapsed = start.elapsed();
        crate::performance::stages("profile", &[
            ("queue", queue), ("prepare", prepared - queue),
            ("profile_decode", decode), ("response_json", elapsed - prepared)
        ]);
        let times = format!(
            "app;dur={:.3}, queue;dur={:.3}, profile;dur={:.3}, profile_decode;dur={:.3}, response_json;dur={:.3}",
            elapsed.as_secs_f64() * 1000.,
            queue.as_secs_f64() * 1000.,
            (prepared - queue).as_secs_f64() * 1000.,
            decode.as_secs_f64()*1000.,
            (elapsed - prepared).as_secs_f64() * 1000.
        );
        record_slow("profile", elapsed, &times);
        response.headers_mut().insert(
            "server-timing",
            HeaderValue::from_str(&times).expect("numeric profile timings"),
        );
        Ok(response)
    })
    .await;
    crate::performance::record("profile", start.elapsed(), result.is_ok());
    result
}

fn open_profile(
    app: &App,
    headers: &HeaderMap,
    playing: bool,
    started: Instant,
) -> Result<(Json<Update>, Duration)> {
    let account = player(app, headers)?;
    check_land_pricing(app, headers)?;
    let scenes = app.scenes(&account)?;
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    crate::db::lock_for_request(&mut tx, &account, started)?;
    let scene = &scenes[&1];
    let now_ms = clock();
    let season_end = seasons::active(&mut tx)?;
    let StoredProfile {
        decode,
        mut revision,
        mut state,
        history,
        ..
    } = read(app, scene, &mut tx, &account)?;
    let previous = history.map(|_| state.actions.clone());
    if playing {
        raid::mark_online(&mut tx, &account, now_ms, !app.test)?;
    }
    let raid = raid::current(&mut tx, &account)?.map(|(_, mission)| mission);
    let context = combat_context(app, scenes, &state, raid.as_ref(), None)?;
    let scene = context.as_ref();
    let rewards = deliver_rewards(app, &mut tx, scene, &account, &mut state, now_ms / 1000)?;
    let land =
        land_compensation::deliver_pending(&mut tx, scene, &account, &mut state, now_ms / 1000)?;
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
    let archived =
        raid.is_none() && checkpoint::write(&mut tx, &account, revision + 1, scene, &mut state)?;
    if rewards || land || topped_up || archived {
        // A successful checkpoint has already validated both histories.
        if !archived {
            state.validate(scene).map_err(Error::internal)?;
        }
        revision += 1;
        let saved_history = if let Some(previous) = previous.as_ref() {
            journal::write_with_history(&mut tx, &account, revision, previous, &mut state, history)?
                .history
        } else {
            write_state(&mut tx, &account, revision, &state)?;
            None
        };
        if archived {
            // A retry against the old history must reload the new revision.
            tx.execute(
                "DELETE FROM profile_action_receipts WHERE account_id=$1",
                params![account],
            )?;
            app.raid_journals
                .remember_write(&mut tx, &account, &state, saved_history)?;
        }
    }
    let mut state = raid::with_status(&mut tx, &account, state, season_end)?;
    let award = notice_at_base(&mut tx, &account, &state)?;
    tx.commit()?;
    clear_playtest_history(&mut state);
    Ok((
        Json(Update {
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
            replay: None,
            award,
        }),
        decode,
    ))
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
    #[serde(default)]
    command_id: Option<String>,
}

fn validate_position(operation: &Operation) -> Result<()> {
    if let Operation::StartRaid(edits) | Operation::StartMission(edits) = operation {
        if edits.len() > warzone_app_client::mission::MAX_DEPLOYMENT_EDITS {
            return Err(Error::bad("Слишком много изменений расстановки"));
        }
        for point in edits.iter().filter_map(|edit| edit.position()) {
            check_position(point)?;
        }
        return Ok(());
    }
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
    check_position(point)
}

fn check_position(point: [i32; 2]) -> Result<()> {
    if point
        .into_iter()
        .all(|v| (-OFFSET..GRID - OFFSET).contains(&v))
    {
        Ok(())
    } else {
        Err(Error::bad("За пределами карты"))
    }
}

// Keep log cardinality bounded. Never emit account, entity or request data.
fn action_category(op: &Operation) -> &'static str {
    match op {
        Operation::FindOpponent | Operation::Mission(Command::NextOpponent) => "search",
        Operation::StartRaid(_) => "raid_start",
        Operation::StartMission(_) => "mission_start",
        Operation::Mission(Command::Open(_)) => "mission_open",
        Operation::Mission(Command::AdvanceDialogue) => "mission_dialogue",
        Operation::Mission(Command::PvpDialogue) => "raid_dialogue",
        Operation::Mission(_) => "battle",
        Operation::Gather(..) | Operation::CollectWithLoss(_) | Operation::PickupBonus(_) => {
            "gather"
        }
        Operation::Settle(_) => "timer",
        Operation::ReadDaily(_) => "daily_read",
        Operation::ClaimDaily(_) => "daily_claim",
        Operation::BuyBuilding(..) | Operation::FinishConstruction(_) | Operation::Layout(_) => {
            "construction"
        }
        Operation::PvpStatus
        | Operation::LeagueStandings
        | Operation::FriendsList
        | Operation::VisitBase(_)
        | Operation::Replay(_)
        | Operation::DefenceHistory => "view",
        _ => "base",
    }
}

fn record_slow(category: &'static str, elapsed: Duration, timings: &str) {
    if elapsed >= Duration::from_millis(250) {
        eprintln!("slow_game_request category={category} {timings}");
    }
}

pub async fn apply(
    State(app): State<App>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Result<Response> {
    let start = Instant::now();
    let category = action_category(&request.operation);
    let result = crate::blocking(move || {
        let mut timing = ActionTiming {
            queue: start.elapsed(),
            ..Default::default()
        };
        if request.delta.is_some_and(|version| version != PROTOCOL) {
            return Err(Error::bad("Неподдерживаемая версия дельт"));
        }
        let command = CommandReceipt::parse(&request)?;
        let mut lock_defender = false;
        let result = crate::retry_transaction(|| {
            apply_action(
                &app,
                &headers,
                &request,
                command.as_ref(),
                &mut lock_defender,
                &mut timing,
                start,
            )
        })?;
        let body = result.encode(&mut timing)?;
        let mut response = (
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response();
        let elapsed = start.elapsed();
        let values = [
            ("app", elapsed),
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
            ("outside_tx", timing.outside_tx),
            ("raid_load", timing.raid_load),
            ("profile_decode", timing.decode),
            ("extra_validation", timing.extra_validation),
            ("finalize", timing.finalize),
            ("daily_finish", timing.daily_finish),
            ("award_delivery", timing.award_delivery),
            ("archive", timing.archive),
            ("save_json", timing.save_json),
            ("pg_write", timing.pg_write),
            ("pg_commit", timing.pg_commit),
            ("response_json", timing.response_json),
            ("delta", timing.delta),
        ];
        crate::performance::stages(category, &values);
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
        record_slow(category, elapsed, &value);
        if let Some(hit) = timing.search.projection_hit {
            response.headers_mut().insert(
                "x-warzone-defence-projection",
                HeaderValue::from_static(if hit { "hit" } else { "cold" }),
            );
        }
        if timing.preview_hit {
            response
                .headers_mut()
                .insert("x-warzone-preview", HeaderValue::from_static("hit"));
        }
        response.headers_mut().insert(
            "server-timing",
            HeaderValue::from_str(&value).expect("numeric server timings"),
        );
        Ok(response)
    })
    .await;
    crate::performance::record(category, start.elapsed(), result.is_ok());
    result
}

#[derive(Default)]
struct ActionTiming {
    search: raid::SearchTiming,
    preview_hit: bool,
    league_sql: Duration,
    queue: Duration,
    auth: Duration,
    delta: Duration,
    response_json: Duration,
    locks: Duration,
    scene_wait: Duration,
    scene_context: Duration,
    pool_wait: Duration,
    load: Duration,
    setup: Duration,
    rules: Duration,
    outside_tx: Duration,
    raid_load: Duration,
    decode: Duration,
    turn_stages: Option<[Duration; 3]>,
    extra_validation: Duration,
    finalize: Duration,
    daily_finish: Duration,
    award_delivery: Duration,
    archive: Duration,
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
            view_state=$7,truce_until=$8,raid_history=NULL,raid_history_revision=NULL,raid_progress=NULL,raid_progress_floor=NULL
         WHERE account_id=$3",
        params![
            i64::try_from(revision).map_err(Error::internal)?,
            raw,
            account,
            lookup.level,
            lookup.honor,
            lookup.seed,
            view,
            lookup.truce_until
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
    let task = state.mission.is_none()
        && daily::roll(db, scene, daily::Player::new(account, app.test), state, now)?;
    Ok(season || test || task)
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

fn profile_conflict() -> Error {
    Error(
        StatusCode::CONFLICT,
        "Профиль уже обновился. Открой игру заново.".into(),
    )
}

fn check_revision(request: &Request, revision: u64) -> Result<()> {
    if request.revision != revision && !matches!(request.operation, Operation::AcknowledgeAward(_))
    {
        return Err(profile_conflict());
    }
    Ok(())
}

#[derive(Default)]
struct ViewData {
    defences: Vec<Defence>,
    standings: Vec<Standing>,
    friends: Option<FriendList>,
    visit: Option<BaseVisit>,
    replay: Option<warzone_app_client::online::replay::Recording>,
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
        Operation::Replay(id) => data.replay = Some(raid::replay::recording(db, account, *id)?),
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

struct CommandReceipt<'a> {
    id: &'a str,
    hash: [u8; 32],
}

impl<'a> CommandReceipt<'a> {
    fn parse(request: &'a Request) -> Result<Option<Self>> {
        let Some(id) = request.command_id.as_deref() else {
            return Ok(None);
        };
        if request.delta.is_none()
            || id.len() != 32
            || !id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(Error::bad("Некорректный идентификатор действия"));
        }
        let bytes = serde_json::to_vec(&(request.revision, request.delta, &request.operation))?;
        Ok(Some(Self {
            id,
            hash: hmac_sha256::Hash::hash(&bytes),
        }))
    }

    fn load(
        &self,
        tx: &mut postgres::Transaction<'_>,
        account: &str,
    ) -> Result<Option<ActionResult>> {
        let Some(row) = tx.query_opt(
            "SELECT request_hash,reply,
                    (SELECT revision FROM game_profiles WHERE account_id=$1)
             FROM profile_action_receipts WHERE account_id=$1 AND command_id=$2",
            params![account, self.id],
        )?
        else {
            return Ok(None);
        };
        if row.try_get::<_, &[u8]>(0)? != self.hash {
            return Err(Error::bad(
                "Идентификатор уже использован для другого действия",
            ));
        }
        // An award on profile open or another out-of-band write can advance
        // the account without replacing its last command. Check only actual
        // retries, using the revision already encoded in both reply formats.
        #[derive(Deserialize)]
        struct Committed {
            revision: i64,
        }
        let body: &str = row.try_get(1)?;
        let saved: Committed = serde_json::from_str(body)?;
        if row.try_get::<_, Option<i64>>(2)? != Some(saved.revision) {
            return Err(profile_conflict());
        }
        Ok(Some(ActionResult::Encoded(body.to_owned())))
    }

    fn save(&self, tx: &mut postgres::Transaction<'_>, account: &str, reply: &str) -> Result<()> {
        tx.execute(
            "INSERT INTO profile_action_receipts(account_id,command_id,request_hash,reply)
             VALUES ($1,$2,$3,$4) ON CONFLICT(account_id) DO UPDATE SET
             command_id=excluded.command_id,request_hash=excluded.request_hash,reply=excluded.reply",
            params![account, self.id, &self.hash[..], reply],
        )?;
        Ok(())
    }
}

struct PendingUpdate {
    update: Update,
    base: Option<(u64, GameState)>,
    mission: Option<MissionPatch>,
    passive_status: bool,
}

enum ActionResult {
    State(Box<PendingUpdate>),
    Encoded(String),
}

impl ActionResult {
    fn encode(self, timing: &mut ActionTiming) -> Result<String> {
        let PendingUpdate {
            mut update,
            base,
            mission,
            passive_status,
        } = match self {
            Self::State(pending) => *pending,
            Self::Encoded(body) => return Ok(body),
        };
        let start = Instant::now();
        clear_playtest_history(&mut update.state);
        let reply = if let Some((revision, mut base)) =
            base.filter(|(_, b)| b.facts == update.state.facts)
        {
            clear_playtest_history(&mut base);
            Reply::Delta(Box::new(
                DeltaReply::with_mission(revision, &base, update, mission, passive_status)
                    .map_err(Error::internal)?,
            ))
        } else {
            Reply::Snapshot(Box::new(update))
        };
        timing.delta = start.elapsed();
        let start = Instant::now();
        let body = serde_json::to_string(&reply)?;
        timing.response_json = start.elapsed();
        Ok(body)
    }

    fn commit(
        mut tx: postgres::Transaction<'_>,
        account: &str,
        command: Option<&CommandReceipt<'_>>,
        timing: &mut ActionTiming,
        pending: PendingUpdate,
    ) -> Result<Self> {
        let revision_changed = pending
            .base
            .as_ref()
            .is_some_and(|(revision, _)| *revision != pending.update.revision);
        let mut result = Self::State(Box::new(pending));
        // Keep the most recent committed mutation for retry. A stale revision
        // still protects earlier mutations after the next command replaces it.
        if let Some(command) = command
            && revision_changed
        {
            let body = result.encode(timing)?;
            command.save(&mut tx, account, &body)?;
            result = Self::Encoded(body);
        }
        let start = Instant::now();
        tx.commit()?;
        timing.pg_commit = start.elapsed();
        Ok(result)
    }
}

// Even a view can deliver an award on the write path. A lost response
// should replay the committed reply before a stale version is rejected.
fn view_retry(
    tx: &mut postgres::Transaction<'_>,
    account: &str,
    request: &Request,
    receipt: Option<&CommandReceipt<'_>>,
    revision: u64,
) -> Result<Option<ActionResult>> {
    if request.revision != revision
        && let Some(receipt) = receipt
    {
        return receipt.load(tx, account);
    }
    Ok(None)
}

/// The browser already has the full profile. Read the small projection in a
/// consistent snapshot when presence and season work do not need a writer.
fn read_view(
    app: &App,
    account: &str,
    request: &Request,
    receipt: Option<&CommandReceipt<'_>>,
    timing: &mut ActionTiming,
) -> Result<Option<ActionResult>> {
    if request.delta.is_none()
        || !matches!(
            request.operation,
            Operation::PvpStatus
                | Operation::FriendsList
                | Operation::LeagueStandings
                | Operation::VisitBase(_)
                | Operation::Replay(_)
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
        "SELECT g.revision,g.view_state,s.ends,COALESCE(g.base_level,5)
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
    if let Some(reply) = view_retry(&mut tx, account, request, receipt, revision)? {
        tx.commit()?;
        return Ok(Some(reply));
    }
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
        if matches!(
            request.operation,
            Operation::PvpStatus | Operation::FriendsList | Operation::LeagueStandings
        ) && daily::due(&view.state, row.try_get(3)?, now_ms / 1000)
        {
            return Ok(None);
        }
        if app.raid_fixtures {
            let fixture = tx.query_one(
                "SELECT identity FROM accounts WHERE id=$1",
                params![account],
            )?;
            if crate::auth::fixture(fixture.try_get(0)?) == Some("alpha") {
                return Ok(None);
            }
        }
        if !matches!(
            request.operation,
            Operation::VisitBase(_) | Operation::Replay(_)
        ) && seasons::has_pending(&mut tx, account, app.test)?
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
        replay,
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
    Ok(Some(ActionResult::State(Box::new(PendingUpdate {
        update: Update {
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
            replay,
            award,
        },
        base: Some((revision, base)),
        mission: None,
        passive_status: true,
    }))))
}

struct PreparedCombat {
    versions: (i64, i64),
    now_ms: i64,
    profile: Option<StoredProfile>,
    previous: Option<(String, Mission)>,
    scene: Option<Scene>,
    result: std::result::Result<Option<(GameState, String)>, String>,
    terminal: bool,
}

fn combat_context<'a>(
    app: &App,
    scenes: &'a std::collections::BTreeMap<u32, std::sync::Arc<Scene>>,
    state: &GameState,
    mission: Option<&Mission>,
    siege: Option<raid::ai::Siege>,
) -> Result<Cow<'a, Scene>> {
    let mut context = Cow::Borrowed(scenes[&state.language_id()].as_ref());
    if let Some(mission) = mission {
        raid::prepare_rules(context.to_mut(), Some(mission))?;
    }
    if let Some(siege) = siege {
        let combat = context
            .to_mut()
            .combat
            .as_mut()
            .ok_or_else(|| Error::internal("Missing combat pack"))?;
        warzone_app_client::battle::configure_raid_siege(
            combat,
            app.siege_models.get(siege.controller),
            siege.memory,
        )
        .map_err(Error::internal)?;
    }
    Ok(context)
}

fn simulate_turn(
    operation: &Operation,
    source: &GameState,
    scene: &Scene,
    now_ms: i64,
    timing: &mut ActionTiming,
) -> std::result::Result<Option<(GameState, String)>, String> {
    // The browser sends PvpTimeout when the timer expires. Enforce that same
    // deadline here, including on the optimistic combat path. Keep timeout,
    // resume and return available, so a saved battle can always be closed.
    if matches!(
        operation,
        Operation::Mission(
            Command::Move(..)
                | Command::Attack(..)
                | Command::AttackFrom(..)
                | Command::AttackAll(..)
                | Command::Skip
        )
    ) && source
        .mission
        .as_ref()
        .is_some_and(|s| s.battle.mission == RAID)
        && warzone_app_client::interface_mission_resume::remaining(source, now_ms / 1000) == Some(0)
    {
        return Err("Время боя истекло".into());
    }
    let mut mark = Instant::now();
    let mut prepare = Duration::ZERO;
    let mut command = Duration::ZERO;
    operation.apply_server_observed(
        source,
        scene,
        now_ms,
        || getrandom::u32().map_err(|e| format!("Не удалось получить случайное число: {e}")),
        |stage| {
            let now = Instant::now();
            let elapsed = now.duration_since(mark);
            mark = now;
            match stage {
                TurnStage::Prepared => prepare = elapsed,
                TurnStage::Applied => command = elapsed,
                TurnStage::Validated => timing.turn_stages = Some([prepare, command, elapsed]),
            }
        },
    )
}

fn prepare_combat(
    app: &App,
    scenes: &std::collections::BTreeMap<u32, std::sync::Arc<Scene>>,
    account: &str,
    request: &Request,
    timing: &mut ActionTiming,
) -> Result<Option<PreparedCombat>> {
    let start = Instant::now();
    let mut db = app.db()?;
    let mut tx = db
        .build_transaction()
        .isolation_level(postgres::IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()?;
    // A cold campaign turn must not fetch the journal speculatively here
    // and again under the account lock. Check the raid in the same snapshot.
    let Some(combat) = raid::ai::current_combat(&mut tx, account)? else {
        return Ok(None);
    };
    let load_start = Instant::now();
    let Some(loaded) = journal::load(&mut tx, &app.raid_journals, account)? else {
        return Ok(None);
    };
    timing.raid_load = load_start.elapsed();
    let revision = u64::try_from(loaded.revision).map_err(Error::internal)?;
    if check_revision(request, revision).is_err()
        || loaded.needs_view
        || loaded.state.seed_sha256 != app.seed
        || !loaded.state.mission.as_ref().is_some_and(|session| {
            session.battle.mission == RAID
                && session.battle.phase == "battle"
                && session.battle.result.is_none()
        })
    {
        return Ok(None);
    }
    tx.commit()?;
    drop(db);
    let now_ms = clock();
    let mut state = loaded.state;
    if state
        .adopt_balance(&scenes[&1], now_ms / 1000)
        .map_err(Error::internal)?
        || state.restore_defence_achievement()
    {
        return Ok(None);
    }
    warzone_app_client::online::update_league(&mut state);
    let context = Instant::now();
    let scene =
        combat_context(app, scenes, &state, Some(&combat.mission), combat.siege)?.into_owned();
    timing.scene_context = context.elapsed();
    let rules = Instant::now();
    timing.turn_stages = None;
    let result = simulate_turn(&request.operation, &state, &scene, now_ms, timing);
    timing.rules = rules.elapsed();
    timing.outside_tx = start.elapsed();
    let terminal = result
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .and_then(|(state, _)| state.mission.as_ref())
        .is_some_and(|mission| mission.battle.result.is_some());
    Ok(Some(PreparedCombat {
        versions: (loaded.version, combat.version),
        now_ms,
        profile: Some(StoredProfile {
            decode: loaded.decode,
            revision,
            state,
            history: loaded.history,
            progress_floor: loaded.progress_floor,
        }),
        previous: Some((combat.defender, combat.mission)),
        scene: Some(scene),
        result,
        terminal,
    }))
}

fn apply_action(
    app: &App,
    headers: &HeaderMap,
    request: &Request,
    command_receipt: Option<&CommandReceipt<'_>>,
    lock_defender: &mut bool,
    timing: &mut ActionTiming,
    started: Instant,
) -> Result<ActionResult> {
    let start = Instant::now();
    let account = player(app, headers)?;
    check_land_pricing(app, headers)?;
    timing.auth = start.elapsed();
    validate_position(&request.operation)?;
    if let Some(view) = read_view(app, &account, request, command_receipt, timing)? {
        return Ok(view);
    }
    let start = Instant::now();
    let scenes = app.scenes(&account)?;
    timing.scene_wait = start.elapsed();
    let combat_turn = matches!(
        request.operation,
        Operation::Mission(
            Command::Move(..)
                | Command::Attack(..)
                | Command::AttackFrom(..)
                | Command::AttackAll(..)
                | Command::Skip
        )
    );
    timing.outside_tx = Duration::ZERO;
    let mut prepared = if combat_turn && !app.raid_journals.non_raid_mission(&account) {
        prepare_combat(app, scenes, &account, request, timing)?
    } else {
        None
    };
    let pool_start = Instant::now();
    let mut db = app.db()?;
    timing.pool_wait = pool_start.elapsed();
    let mut tx = db.transaction()?;
    // A raid may change the defending profile when it finishes. Take both
    // account locks in a stable order, including when players raid each other.
    let defender = raid::current_defender(&mut tx, &account)?;
    let isolated_turn = combat_turn
        && !*lock_defender
        && defender.is_some()
        && !prepared.as_ref().is_some_and(|combat| combat.terminal);
    if let Some(defender) = defender.as_deref().filter(|_| !isolated_turn) {
        let mut accounts = [account.as_str(), defender];
        accounts.sort_unstable();
        for id in accounts {
            crate::db::lock_for_request(&mut tx, id, started)?;
        }
    } else {
        crate::db::lock_for_request(&mut tx, &account, started)?;
    }
    if raid::current_defender(&mut tx, &account)? != defender {
        return Err(Error::retry());
    }
    timing.locks = start.elapsed().saturating_sub(timing.outside_tx);
    if let Some(receipt) = command_receipt
        && let Some(reply) = receipt.load(&mut tx, &account)?
    {
        tx.commit()?;
        return Ok(reply);
    }
    let start = Instant::now();
    let StoredProfile {
        decode,
        mut revision,
        state: mut current,
        history,
        progress_floor,
    } = if let Some(combat) = &mut prepared {
        let row = tx
            .query_opt(
                "SELECT p.xmin::text::bigint,a.xmin::text::bigint
             FROM game_profiles p JOIN active_raids a ON a.attacker=p.account_id
             WHERE p.account_id=$1 AND p.revision=$2",
                params![
                    account,
                    i64::try_from(request.revision).map_err(Error::internal)?
                ],
            )?
            .ok_or_else(Error::retry)?;
        if (row.try_get::<_, i64>(0)?, row.try_get::<_, i64>(1)?) != combat.versions {
            return Err(Error::retry());
        }
        combat.profile.take().expect("prepared combat profile")
    } else {
        read(app, &scenes[&1], &mut tx, &account)?
    };
    timing.load = start.elapsed();
    timing.decode = decode;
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
    let now_ms = prepared.as_ref().map_or_else(clock, |combat| combat.now_ms);
    raid::mark_online(&mut tx, &account, clock(), !app.test)?;
    let mut season_end = None;
    let combat = if combat_turn && prepared.is_none() && defender.is_some() {
        raid::ai::current_combat(&mut tx, &account)?
    } else {
        None
    };
    let (previous, siege) = if let Some(prepared) = &mut prepared {
        (prepared.previous.take(), None)
    } else if combat_turn {
        combat.map_or((None, None), |combat| {
            (Some((combat.defender, combat.mission)), combat.siege)
        })
    } else {
        (raid::current(&mut tx, &account)?, None)
    };
    let context_started = Instant::now();
    let mut context = if let Some(prepared) = &mut prepared {
        Cow::Owned(prepared.scene.take().expect("prepared combat scene"))
    } else {
        combat_context(
            app,
            scenes,
            &current,
            previous.as_ref().map(|(_, mission)| mission),
            siege,
        )?
    };
    timing.scene_context = context_started.elapsed();
    let scene = context.as_ref();
    if matches!(
        request.operation,
        Operation::PvpStatus
            | Operation::LeagueStandings
            | Operation::FriendsList
            | Operation::VisitBase(_)
            | Operation::Replay(_)
            | Operation::DefenceHistory
            | Operation::AcknowledgeAward(_)
    ) {
        timing.setup = setup.elapsed();
        let season_end = seasons::active(&mut tx)?;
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
            replay,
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
            && replay.is_none()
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
        return ActionResult::commit(
            tx,
            &account,
            command_receipt,
            timing,
            PendingUpdate {
                update: Update {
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
                    replay,
                    award,
                },
                base: delta_base,
                mission: None,
                passive_status: true,
            },
        );
    }
    let daily_request = matches!(
        request.operation,
        Operation::ReadDaily(_) | Operation::ClaimDaily(_)
    );
    if daily_request && current.mission.is_some() {
        return Err(Error::bad("Сначала заверши текущий бой"));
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
    let actor = daily::Player::new(&account, app.test);
    let mut daily_base;
    let source = if daily_request && warzone_app_client::daily::due(&current, now_ms / 1000) {
        daily_base = current.clone();
        daily::roll(&mut tx, scene, actor, &mut daily_base, now_ms / 1000)?;
        &daily_base
    } else if switching {
        replacement_base = current
            .apply_server_cancel_raid(scene, now_ms / 1000)
            .map_err(Error::bad)?
            .0;
        &replacement_base
    } else {
        &current
    };
    let mut reservation = None;
    let active = if let Operation::Revenge(result) = request.operation {
        Some(raid::revenge(&mut tx, &account, &current, result, now_ms)?)
    } else if searching {
        if let Some(prepared) = app
            .raid_previews
            .take(&mut tx, &account, revision, skip, now_ms)?
        {
            timing.preview_hit = true;
            Some(prepared)
        } else {
            let found = raid::find_timed(
                &scenes[&1],
                &app.seed,
                &mut tx,
                raid::Search {
                    account: &account,
                    player: (&current).into(),
                    skip,
                    now: now_ms,
                },
                &app.raid_defences,
                &mut timing.search,
            )?;
            reservation = found.bot;
            Some((found.target, found.mission))
        }
    } else {
        previous
    };
    // Only matchmaking can open a freshly assigned opponent.
    if matches!(&request.operation, Operation::Mission(Command::Open(name)) if name == RAID) {
        return Err(Error::bad("Сначала найди противника"));
    }
    let draft = match &request.operation {
        Operation::StartRaid(edits) | Operation::StartMission(edits) => {
            let raid = matches!(request.operation, Operation::StartRaid(_));
            if raid != active.is_some()
                || !source
                    .mission
                    .as_ref()
                    .is_some_and(|s| (s.battle.mission == RAID) == raid)
            {
                return Err(Error::bad("Нет соответствующей расстановки"));
            }
            Some(edits)
        }
        _ => None,
    };
    let starts_battle =
        draft.is_some() || matches!(request.operation, Operation::Mission(Command::Start));
    let recovery = active
        .as_ref()
        .and_then(|(_, mission)| mission.opponent.as_ref()?.recovery);
    if starts_battle
        && recovery.is_none()
        && let Some((defender, _)) = &active
    {
        raid::ensure_available(&mut tx, &account, defender, now_ms)?;
    }
    if searching && let Some((_, mission)) = &active {
        raid::prepare_rules(context.to_mut(), Some(mission))?;
    }
    let scene = context.as_ref();
    let mut deployment;
    let source = if let Some(edits) = draft {
        deployment = source.clone();
        deployment
            .edit_deployment(scene, edits)
            .map_err(Error::bad)?;
        &deployment
    } else {
        source
    };
    let retreat =
        active.is_some() && matches!(request.operation, Operation::Mission(Command::Retreat));
    let operation = if searching {
        Operation::Mission(Command::Open(RAID.into()))
    } else if draft.is_some() {
        Operation::Mission(Command::Start)
    } else if retreat {
        Operation::Mission(Command::Surrender)
    } else {
        request.operation.clone()
    };
    // These mutators validate the transition from the server-owned state.
    // ClaimDaily checks the entire paid profile inside daily::claim. ReadDaily
    // only writes a receipt and still needs the fallback check below.
    let validated_turn = matches!(
        operation,
        Operation::Mission(_)
            | Operation::Gather(..)
            | Operation::CollectWithLoss(_)
            | Operation::Production(_)
            | Operation::Workshop(_)
            | Operation::Research(_)
            | Operation::Speedup(_)
            | Operation::PlaceTrained(..)
            | Operation::StartWithShortfall(_)
            | Operation::Layout(_)
            | Operation::ToggleAudio(_)
            | Operation::Repair(_)
            | Operation::RecoverUnit(_)
            | Operation::RecoverUnitWithShortfall(..)
            | Operation::RecoverFromTraining(_)
            | Operation::DiscardWound(_)
            | Operation::ClearObstacle(_)
            | Operation::FinishConstruction(_)
            | Operation::BuyBuilding(..)
            | Operation::BuyDecoration(..)
            | Operation::CancelProcess(_)
            | Operation::BuyLand(..)
            | Operation::Upgrade(_)
            | Operation::BuyUpgrade(..)
            | Operation::UnlockRecipe(..)
            | Operation::UnlockShop(_)
            | Operation::BuyMaterial(_)
            | Operation::BuyResearch(..)
            | Operation::UnlockResearch(..)
            | Operation::ClaimQuest(_)
            | Operation::ClaimDaily(_)
            | Operation::ClaimAchievement(..)
            | Operation::BuySpecial(_)
            | Operation::Truce { .. }
            | Operation::Bank(_)
            | Operation::Demolish(_)
            | Operation::SetBuildingTimersHidden(_)
            | Operation::SetUnitTimersHidden(_)
            | Operation::Language(_)
            | Operation::BeginQuestStory(_)
            | Operation::AdvanceQuestStory
            | Operation::PickupBonus(_)
            | Operation::Settle(_)
    );
    timing.setup = setup.elapsed();
    let start = Instant::now();
    let entropy =
        || getrandom::u32().map_err(|e| format!("Не удалось получить случайное число: {e}"));
    let operation = if let Some(prepared) = prepared {
        prepared.result
    } else {
        timing.turn_stages = None;
        let result = if let Operation::ClaimDaily(day) = request.operation
            && warzone_app_client::daily::current(&current)
                .is_some_and(|task| task.day == day && task.ready())
            && warzone_app_client::daily::current(source).is_none_or(|task| task.day != day)
        {
            // A claim crossing midnight was auto-credited by rollover.
            // Persist it once via the usual passive reward path below.
            Ok(None)
        } else if matches!(request.operation, Operation::Revenge(_)) {
            source
                .open_raid_revenge(scene, now_ms / 1000, entropy)
                .map(Some)
        } else {
            simulate_turn(&operation, source, scene, now_ms, timing)
        };
        timing.rules = start.elapsed();
        result
    }
    .map_err(Error::bad)?;
    let Some((mut state, mut message)) = operation else {
        let delta_base = request.delta.map(|_| (revision, current.clone()));
        let changed = deliver_rewards(app, &mut tx, scene, &account, &mut current, now_ms / 1000)?;
        if changed {
            current.validate(scene).map_err(Error::internal)?;
            revision += 1;
            (timing.save_json, timing.pg_write) =
                write_state(&mut tx, &account, revision, &current)?;
        }
        let season_end = seasons::active(&mut tx)?;
        let state = raid::with_status(&mut tx, &account, current, season_end)?;
        let award = notice_at_base(&mut tx, &account, &state)?;
        return ActionResult::commit(
            tx,
            &account,
            command_receipt,
            timing,
            PendingUpdate {
                update: Update {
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
                    replay: None,
                    award,
                },
                base: delta_base,
                mission: None,
                passive_status: true,
            },
        );
    };
    if !validated_turn {
        let start = Instant::now();
        state.validate(scene).map_err(Error::internal)?;
        timing.extra_validation = start.elapsed();
    }
    if isolated_turn
        && current
            .mission
            .as_ref()
            .is_some_and(|session| session.battle.result.is_none())
        && state
            .mission
            .as_ref()
            .is_some_and(|session| session.battle.result.is_some())
    {
        *lock_defender = true;
        return Err(Error::retry());
    }
    if daily_request {
        actor.request(&mut tx, &request.operation, &state, now_ms / 1000)?;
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
    raid::update_garrison(&mut tx, scene, &account, &current, &state)?;
    let mut matched = None;
    let mut next_preview = None;
    let ongoing_raid = active.is_some()
        && state
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.mission == RAID && m.battle.result.is_none());
    let mut mission_patch = None;
    if let Some((defender, mission)) = active {
        if starts_battle
            && state
                .mission
                .as_ref()
                .is_some_and(|m| m.battle.phase == "battle")
        {
            raid::use_revenge(&mut tx, &account, now_ms)?;
            if recovery.is_none() {
                raid::store_counter_snapshot(&mut tx, scene, &account, source, &defender, now_ms)?;
                raid::record_start(&mut tx, &account, &defender, now_ms)?;
            }
        }
        let replay_command = if starts_battle {
            Some(&Command::Start)
        } else if let Operation::Mission(command) = &request.operation {
            Some(command)
        } else {
            None
        };
        if let Some(command) = replay_command
            && let (Some(before), Some(after)) = (&source.mission, &state.mission)
            && before.battle.result.is_none()
            && (starts_battle || before.battle.phase == "battle")
        {
            let recorder = raid::replay::Recorder {
                attacker: &account,
                now_ms,
                rules: &app.replay_rules,
            };
            if starts_battle {
                let ai = raid::ai::at_start(&mut tx, &defender, app.rollout)?;
                recorder.start(
                    &mut tx,
                    &defender,
                    &mission,
                    raid::replay::Deployment::capture(scene, source, &before.battle),
                    &app.seed,
                    ai,
                )?;
            }
            let replay_delta;
            let delta = if ongoing_raid && combat_turn && request.delta.is_some() {
                let patch = mission_patch.insert(MissionPatch::between(before, after)?);
                patch.battle()
            } else {
                replay_delta = JsonDelta::between(
                    &serde_json::to_value(&before.battle)?,
                    &serde_json::to_value(&after.battle)?,
                );
                replay_delta.as_ref()
            };
            recorder.append(
                &mut tx,
                revision + 1,
                raid::replay::Turn {
                    command,
                    delta,
                    events: &visuals,
                    defence,
                },
            )?;
        }
        if switching {
            raid::drop_revenge_preview(&mut tx, &account)?;
        }
        if searching {
            if recovery.is_none() {
                crate::bots::reserve(
                    &mut tx,
                    &account,
                    &defender,
                    &mission,
                    &state,
                    now_ms,
                    reservation,
                )?;
                raid::record_preview(&mut tx, &account)?;
                next_preview = Some(defender.clone());
            }
            let revenge_of = match request.operation {
                Operation::Revenge(result) => Some(result),
                _ => None,
            };
            tx.execute(
                "INSERT INTO active_raids(attacker,defender,mission,protected_until_ms,revenge_of) VALUES($1,$2,$3,$4,$5)
                 ON CONFLICT(attacker) DO UPDATE SET defender=excluded.defender,mission=excluded.mission,protected_until_ms=excluded.protected_until_ms,
                    battle_id=NULL, defence_ai_memory=NULL, defence_ai=NULL, counter_snapshot=NULL, revenge_of=excluded.revenge_of",
                params![account, defender, serde_json::to_string(&mission)?, 0i64, revenge_of],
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
            let end = seasons::for_points(&mut tx, clock() / 1000)?;
            season_end = Some(end);
            let result = if let Some(refund) = recovery {
                let result = raid::settle_recovery(
                    &mut tx, &account, &defender, &mut state, refund, now_ms,
                )?;
                if state.mission.as_ref().unwrap().battle.result.as_deref() == Some("win") {
                    let [gold, fuel, iron] = refund;
                    message = if state.language_id() == 1 {
                        format!(
                            "Возвращено ресурсов — золото {gold}, топливо {fuel}, железо {iron}"
                        )
                    } else {
                        format!("Recovered {gold} gold, {fuel} fuel and {iron} iron")
                    };
                }
                result
            } else {
                raid::settle(
                    &mut tx, scene, &account, &defender, &state, &mission, now_ms, end,
                )?
            };
            tx.execute(
                "UPDATE active_raids SET protected_until_ms=0 WHERE attacker=$1",
                params![account],
            )?;
            let honor = |profile: &GameState| crate::db::ProfileLookup::from(profile).honor;
            raid::replay::finish(&mut tx, &account, result, honor(&state) - honor(&current))?;
            let started = Instant::now();
            daily::finish(
                &mut tx,
                scene,
                actor,
                &mut state,
                &mission,
                result,
                now_ms / 1000,
            )?;
            timing.daily_finish = started.elapsed();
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
            raid::drop_revenge_preview(&mut tx, &account)?;
        }
    }
    warzone_app_client::online::update_league(&mut state);
    // Intermediate mission turns, like raids, need no passive base status.
    // Always checkpoint and deliver due rewards when the battle ends.
    let ongoing_turn = combat_turn
        && state
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.phase == "battle" && m.battle.result.is_none());
    let quiet_combat = ongoing_turn && request.delta.is_some();
    if !quiet_combat {
        let started = Instant::now();
        if deliver_rewards(app, &mut tx, scene, &account, &mut state, now_ms / 1000)? {
            state.validate(scene).map_err(Error::internal)?;
        }
        timing.award_delivery = started.elapsed();
    }
    if state.mission.is_none() && state.checkpoint_due() {
        let started = Instant::now();
        checkpoint::write(&mut tx, &account, revision + 1, scene, &mut state)?;
        timing.archive = started.elapsed();
    }
    timing.finalize = finalize.elapsed();
    // Keep the normal reward, raid and status paths for setup and dialogue.
    // Only the storage format can be shared with a combat turn. The journal
    // falls back to a checkpoint on base edits, old receipt edits or a long tail.
    let campaign_progress = matches!(
        request.operation,
        Operation::StartMission(_)
            | Operation::Mission(Command::Open(_) | Command::AdvanceDialogue | Command::Start)
    ) && state
        .mission
        .as_ref()
        .is_some_and(|m| m.battle.mission != RAID && m.battle.result.is_none());
    let saved_progress = if ongoing_turn || campaign_progress {
        journal::write_progress(
            &mut tx,
            &account,
            revision + 1,
            &current,
            &state,
            progress_floor,
        )?
    } else {
        None
    };
    let checkpoint = if let Some(written) = saved_progress {
        journal::Checkpoint {
            timing: written,
            history,
        }
    } else {
        journal::write(
            &mut tx,
            &account,
            revision + 1,
            &current,
            &mut state,
            history,
        )?
    };
    (timing.save_json, timing.pg_write) = checkpoint.timing;
    let finalize = Instant::now();
    app.raid_journals
        .remember_write(&mut tx, &account, &state, checkpoint.history)?;
    let preview = next_preview
        .and_then(|previous| raid::preview::Pending::new(&state, revision + 1, previous));
    let (state, award) = if quiet_combat {
        (state, None)
    } else {
        let end = match season_end {
            Some(end) => end,
            None => seasons::active(&mut tx)?,
        };
        let state = raid::with_status(&mut tx, &account, state, end)?;
        let award = notice_at_base(&mut tx, &account, &state)?;
        (state, award)
    };
    timing.finalize += finalize.elapsed();
    let result = ActionResult::commit(
        tx,
        &account,
        command_receipt,
        timing,
        PendingUpdate {
            update: Update {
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
                replay: None,
                award,
            },
            base: request.delta.map(|_| (revision, current)),
            mission: mission_patch,
            passive_status: !quiet_combat,
        },
    )?;
    // Never start speculative work on a retried or rolled-back transaction.
    if let Some(preview) = preview {
        raid::preview::schedule(app.clone(), account, preview);
    }
    Ok(result)
}
