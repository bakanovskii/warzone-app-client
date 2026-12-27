//! Optional autonomous attacks. Inference receives a bot and a projected
//! battlefield only. It never holds an account lock or a database connection.
use crate::{App, Error, Result, params, profile, raid, seasons};
use postgres::{GenericClient, Transaction};
use std::{
    env,
    sync::Arc,
    time::{Duration, Instant},
};
use warzone_shared::{
    Scene,
    battle::{Battle, Mission, RaidAttackSession, RaidDefenceReport, VisualEvent},
    mission::Command,
    online::{Operation, RAID},
    online_delta::JsonDelta,
    production::State,
};

mod evo;
mod manual;
pub(crate) use manual::test_attack;

#[cfg(test)]
mod tests;

#[cfg(test)]
const DAY: i64 = 86_400_000;
use crate::tuning::{
    AUTO_RAID_ACTIVE_MS, AUTO_RAID_AFTER_BOT_MS, AUTO_RAID_AFTER_HUMAN_MS, AUTO_RAID_BOT_JITTER_MS,
    AUTO_RAID_NEW_ACCOUNT_DAYS, BOT_MAX_LEVEL, BOT_MIN_LEVEL,
};
const MIN_LEVEL: i64 = if BOT_MIN_LEVEL > warzone_shared::tuning::PVP_MIN_LEVEL {
    BOT_MIN_LEVEL
} else {
    warzone_shared::tuning::PVP_MIN_LEVEL
};
const _: () = {
    assert!(MIN_LEVEL <= BOT_MAX_LEVEL);
    assert!(AUTO_RAID_AFTER_BOT_MS >= AUTO_RAID_AFTER_HUMAN_MS && AUTO_RAID_AFTER_HUMAN_MS >= 0);
    assert!(AUTO_RAID_ACTIVE_MS > 0 && AUTO_RAID_NEW_ACCOUNT_DAYS >= 0);
};
const DEADLINE: Duration = Duration::from_secs(30);
const MAX_COMMANDS: usize = 256;
// Free vehicle maneuvers still consume time and space in the replay.
const MAX_REPLAY_COMMANDS: usize = 384;
const ELIGIBLE: &str = include_str!("eligible.sql");

// Only registered attack checkpoints may launch the worker. A defence model
// or a missing file must never silently select a different policy.
pub(crate) trait Attacker: Send + Sync {
    fn name(&self) -> &'static str;
    fn session(&self, scene: &Scene) -> Result<RaidAttackSession> {
        RaidAttackSession::new(scene).map_err(Error::internal)
    }
    fn decide(
        &self,
        scene: &Scene,
        state: &State,
        session: &mut RaidAttackSession,
        deadline: Instant,
    ) -> Result<Command>;
}

type Model = Arc<dyn Attacker>;
type Factory = (&'static str, fn() -> anyhow::Result<Model>);

const ATTACKERS: &[Factory] = &[
    (evo::NAME, evo::load),
    (evo::CLASSIC, evo::load_classic),
    (evo::SPATIAL, evo::load_spatial),
];
const SPATIAL_TRIAL: &str = "spatial-v1";

#[derive(Clone)]
pub(crate) enum AttackRollout {
    Fixed(Model),
    Spatial([Model; 2]),
}

impl AttackRollout {
    fn name(&self) -> &'static str {
        match self {
            Self::Fixed(model) => model.name(),
            Self::Spatial(_) => SPATIAL_TRIAL,
        }
    }

    fn choose(&self, word: u32) -> &dyn Attacker {
        match self {
            Self::Fixed(model) => model.as_ref(),
            Self::Spatial(models) => models[(word & 1) as usize].as_ref(),
        }
    }

    fn at_start(&self) -> Result<&dyn Attacker> {
        // Draw independently from the defender. Keep this exact model through settlement.
        let word = match self {
            Self::Fixed(_) => 0,
            Self::Spatial(_) => getrandom::u32().map_err(Error::internal)?,
        };
        Ok(self.choose(word))
    }
}

fn select(
    enabled: &str,
    name: &str,
    registry: &[Factory],
) -> anyhow::Result<Option<AttackRollout>> {
    let registered = |id: &str| -> anyhow::Result<Model> {
        let (_, load) = registry
            .iter()
            .find(|(model, _)| *model == id)
            .ok_or_else(|| anyhow::anyhow!("Unregistered WARZONE_PVP_ATTACK_MODEL: {id}"))?;
        let model = load()?;
        anyhow::ensure!(model.name() == id, "Incorrect attack checkpoint");
        Ok(model)
    };
    match (enabled, name) {
        ("0", "") => Ok(None),
        ("1", "") => anyhow::bail!("Set WARZONE_PVP_ATTACK_MODEL to a registered attacker"),
        ("1", SPATIAL_TRIAL) => Ok(Some(AttackRollout::Spatial([
            registered(evo::NAME)?,
            registered(evo::SPATIAL)?,
        ]))),
        ("1", _) => Ok(Some(AttackRollout::Fixed(registered(name)?))),
        _ => anyhow::bail!("Set WARZONE_PVP_AUTO_RAIDS=1 together with WARZONE_PVP_ATTACK_MODEL"),
    }
}

pub(crate) fn configured() -> anyhow::Result<Option<AttackRollout>> {
    let enabled = env::var("WARZONE_PVP_AUTO_RAIDS").unwrap_or_else(|_| "0".into());
    let name = env::var("WARZONE_PVP_ATTACK_MODEL").unwrap_or_default();
    let trial = env::var("WARZONE_PVP_ATTACK_TRIAL").unwrap_or_default();
    configured_model(&enabled, trial_selector(&enabled, &name, &trial)?)
}

// A release can enroll the existing Evo18 worker without changing its on/off
// switch. An operator who pinned a different revision must opt in explicitly.
fn trial_selector<'a>(enabled: &str, name: &'a str, trial: &str) -> anyhow::Result<&'a str> {
    match (trial, enabled, name) {
        ("", _, _) | (SPATIAL_TRIAL, "0", "") => Ok(name),
        (SPATIAL_TRIAL, "1", evo::FAMILY | evo::NAME | SPATIAL_TRIAL) => Ok(SPATIAL_TRIAL),
        _ => anyhow::bail!("Invalid WARZONE_PVP_ATTACK_TRIAL or incompatible attacker"),
    }
}

fn configured_model(enabled: &str, name: &str) -> anyhow::Result<Option<AttackRollout>> {
    // Keep existing installations working and record the precise revision in replays.
    let revision = if name == evo::FAMILY { evo::NAME } else { name };
    select(enabled, revision, ATTACKERS)
}

#[derive(Debug, PartialEq, Eq)]
struct Pair {
    manual: bool,
    defender: String,
    attacker: String,
    versions: [String; 2],
    level: i64,
    name: String,
}

fn select_pair(
    db: &mut impl GenericClient,
    seed: &str,
    now: i64,
    cursor: &str,
    exact: Option<&Pair>,
) -> Result<Option<Pair>> {
    if let Some(pair) = exact.filter(|p| p.manual) {
        return manual::select_pair(db, seed, &pair.defender, Some(&pair.attacker));
    }
    let defender = exact.map(|p| p.defender.as_str());
    let attacker = exact.map(|p| p.attacker.as_str());
    let locked;
    let sql = if exact.is_some() {
        locked = format!("{ELIGIBLE} FOR UPDATE OF d,a,b SKIP LOCKED");
        &locked
    } else {
        ELIGIBLE
    };
    db.query_opt(
        sql,
        params![
            seed,
            now,
            now - AUTO_RAID_AFTER_BOT_MS,
            cursor,
            defender,
            attacker,
            now - AUTO_RAID_AFTER_HUMAN_MS,
            MIN_LEVEL,
            BOT_MAX_LEVEL,
            now - AUTO_RAID_ACTIVE_MS,
            AUTO_RAID_NEW_ACCOUNT_DAYS,
            AUTO_RAID_BOT_JITTER_MS
        ],
    )?
    .map(|r| pair_from_row(r, false))
    .transpose()
}

fn pair_from_row(r: postgres::Row, manual: bool) -> Result<Pair> {
    Ok(Pair {
        manual,
        defender: r.try_get(0)?,
        attacker: r.try_get(1)?,
        versions: [r.try_get(2)?, r.try_get(3)?],
        level: r.try_get(4)?,
        name: r.try_get(5)?,
    })
}

fn read(db: &mut impl GenericClient, id: &str, version: &str) -> Result<Option<State>> {
    db.query_opt(
        "SELECT state,raid_history,raid_progress FROM game_profiles WHERE account_id=$1 AND xmin::text=$2",
        params![id,version],
    )?.map(|row| profile::journal::decode(row.try_get(0)?,row.try_get(1)?,row.try_get(2)?)).transpose()
}

struct Challenge {
    pair: Pair,
    source: State,
    mission: Mission,
    defence: raid::ai::Assignment,
    started: i64,
}

fn challenge(
    db: &mut impl GenericClient,
    scene: &Scene,
    seed: &str,
    rollout: raid::ai::Rollout,
    cursor: &mut String,
    now: i64,
) -> Result<Option<Challenge>> {
    let Some(pair) = select_pair(db, seed, now, cursor, None)? else {
        return Ok(None);
    };
    cursor.clone_from(&pair.defender);
    prepare(db, scene, seed, rollout, pair, now)
}

fn prepare(
    db: &mut impl GenericClient,
    scene: &Scene,
    seed: &str,
    rollout: raid::ai::Rollout,
    pair: Pair,
    now: i64,
) -> Result<Option<Challenge>> {
    let Some(target) = read(db, &pair.defender, &pair.versions[0])? else {
        return Ok(None);
    };
    let Some(source) = read(db, &pair.attacker, &pair.versions[1])? else {
        return Ok(None);
    };
    if [&target, &source].iter().any(|s| {
        s.mission.is_some()
            || s.test_only
            || s.resources.get("level") != Some(&pair.level)
            || s.seed_sha256 != seed
            || (!pair.manual && s.truce_until() > now / 1000)
    }) {
        return Ok(None);
    }
    if !pair.manual {
        raid::ensure_available(db, &pair.attacker, &pair.defender, now)?;
    }
    let mission =
        raid::auto_raid_target(scene, pair.name.clone(), &target, pair.level, now / 1000)?;
    let defence = raid::ai::at_start(db, &pair.defender, rollout)?;
    Ok(Some(Challenge {
        pair,
        source: crate::bots::combat_profile(source),
        mission,
        defence,
        started: now,
    }))
}

struct Step {
    command: Command,
    events: Vec<VisualEvent>,
    defence: Option<RaidDefenceReport>,
    delta: Option<JsonDelta>,
}

struct Outcome {
    deployment: Battle,
    steps: Vec<Step>,
    state: State,
}

fn command(scene: &Scene, state: &State, command: &Command, now: i64) -> Result<State> {
    let mut next = Operation::Mission(command.clone())
        .apply_server_observed(
            state,
            scene,
            now,
            || getrandom::u32().map_err(|e| e.to_string()),
            |_| {},
        )
        .map_err(Error::bad)?
        .map(|(s, _)| s)
        .ok_or_else(|| Error::bad("Rejected bot move"))?;
    // Open costs no energy. Give the bot a full reserve after Open and every
    // subsequent command on this disposable copy. Battle.energy still counts
    // the actual moves for the search, defence memory and replay.
    next.systems
        .as_mut()
        .ok_or_else(|| Error::internal("Missing bot energy state"))?
        .set("energyTime".into(), now / 1000);
    Ok(next)
}

fn closing_command(battle: &Battle) -> Command {
    if battle.pvp_score().is_some_and(|score| score.stars > 0) {
        Command::FinishPvp
    } else {
        Command::Surrender
    }
}

fn simulate(
    scene: &Scene,
    models: &raid::ai::Models,
    model: &dyn Attacker,
    game: &Challenge,
    deadline: Instant,
) -> Result<Outcome> {
    simulate_bounded(
        scene,
        models,
        model,
        game,
        deadline,
        MAX_COMMANDS,
        MAX_REPLAY_COMMANDS,
    )
}

fn simulate_bounded(
    scene: &Scene,
    models: &raid::ai::Models,
    model: &dyn Attacker,
    game: &Challenge,
    deadline: Instant,
    mut commands_left: usize,
    replay_limit: usize,
) -> Result<Outcome> {
    let mut scene = scene.clone();
    raid::prepare_rules(&mut scene, Some(&game.mission))?;
    let mut state = command(
        &scene,
        &game.source,
        &Command::Open(RAID.into()),
        game.started,
    )?;
    let mut session = model.session(&scene)?;
    let mut deployment = None;
    let mut steps = vec![];
    let mut memory = None;
    for remaining in (1..=replay_limit).rev() {
        if commands_left == 0 || Instant::now() >= deadline {
            break;
        }
        let before = &state
            .mission
            .as_ref()
            .ok_or_else(|| Error::bad("Missing bot battle"))?
            .battle;
        let pending = before.maneuvering().is_some();
        let mut action = if before.pvp_message(scene.combat.as_ref().unwrap()).is_some() {
            Command::PvpDialogue
        } else if !pending && commands_left.min(remaining) == 1 && before.phase == "battle" {
            closing_command(before)
        } else if pending {
            // Resolve one vehicle at a time through the ordinary command path.
            // Each step consumes a replay slot but no additional battle energy.
            session
                .maneuver(before, deadline)
                .map_err(Error::internal)?
        } else {
            model.decide(&scene, &state, &mut session, deadline)?
        };
        match (&action, deployment.is_some()) {
            (Command::Start, false) => deployment = Some(before.clone()),
            (Command::Place(..) | Command::Reposition(..) | Command::Unplace(_), false)
            | (
                Command::Attack(..)
                | Command::AttackFrom(..)
                | Command::AttackAll(_)
                | Command::Move(..)
                | Command::Skip
                | Command::FinishPvp
                | Command::Surrender,
                true,
            )
            | (Command::PvpDialogue, _) => (),
            _ => return Err(Error::bad("Unexpected bot command")),
        }
        if deployment.is_some()
            && !steps.is_empty()
            && let Some(siege) = raid::ai::resume(Some(game.defence.name), None)?
        {
            warzone_shared::battle::configure_raid_siege(
                scene.combat.as_mut().unwrap(),
                models.get(siege.controller),
                memory.clone(),
            )
            .map_err(Error::internal)?;
        }
        let mut next = command(&scene, &state, &action, game.started)?;
        // A volley and its full maneuver queue precede a single garrison
        // reply. If they cannot fit with a closing command, discard the
        // speculative shot before saving any events, memory or replay deltas.
        if next
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.maneuvers_remaining() > remaining.saturating_sub(2))
        {
            if pending
                || !matches!(
                    action,
                    Command::Attack(..) | Command::AttackFrom(..) | Command::AttackAll(_)
                )
            {
                return Err(Error::bad("Unexpected bot maneuver queue"));
            }
            action = closing_command(before);
            next = command(&scene, &state, &action, game.started)?;
        }
        if !(pending && matches!(action, Command::Move(..) | Command::Skip)) {
            commands_left -= 1;
        }
        if let Some(start) = deployment.as_ref() {
            let after = &mut next
                .mission
                .as_mut()
                .ok_or_else(|| Error::bad("Missing bot result"))?
                .battle;
            let events = std::mem::take(&mut after.visuals);
            let mut defence = after.take_raid_defence_report();
            if let Some(m) = defence.as_mut().and_then(|d| d.memory.take()) {
                memory = Some(m)
            }
            let delta = JsonDelta::between(
                &serde_json::to_value(before)?,
                &serde_json::to_value(&*after)?,
            );
            steps.push(Step {
                command: action,
                events,
                defence,
                delta,
            });
            if after.result.is_some() && Instant::now() < deadline {
                return Ok(Outcome {
                    deployment: start.clone(),
                    steps,
                    state: next,
                });
            }
        }
        state = next;
    }
    Err(Error::bad("Automated raid exceeded its budget"))
}

// No preview or partial combat is persisted. Keep the bot's generated roster
// intact. The defender, rematch snapshot, cooldown, score and replay are
// committed together using the same functions as an ordinary raid.
fn settle(
    tx: &mut Transaction<'_>,
    scene: &Scene,
    rules: &str,
    model: &str,
    game: Challenge,
    out: Outcome,
    now: i64,
) -> Result<Option<i64>> {
    let (a, d) = (&game.pair.attacker, &game.pair.defender);
    tx.batch_execute("SET LOCAL lock_timeout='150ms'; SET LOCAL statement_timeout='2s'")?;
    let mut ids = [a, d];
    ids.sort_unstable();
    for id in ids {
        if !tx
            .query_one(
                "SELECT pg_try_advisory_xact_lock(hashtextextended($1, 2))",
                params![id],
            )?
            .try_get::<_, bool>(0)?
        {
            return Ok(None);
        }
    }
    let seed = &game.source.seed_sha256;
    if select_pair(tx, seed, now, "", Some(&game.pair))?.as_ref() != Some(&game.pair) {
        return Ok(None);
    }
    if !game.pair.manual {
        raid::ensure_available(tx, a, d, now)?;
    }
    let end = seasons::for_points(tx, now / 1000)?;
    tx.execute(
        "INSERT INTO active_raids(attacker,defender,mission) VALUES($1,$2,$3)",
        params![a, d, serde_json::to_string(&game.mission)?],
    )?;
    raid::store_counter_snapshot(tx, scene, a, &game.source, d, now)?;
    raid::record_start(tx, a, d, now)?;
    let recorder = raid::replay::Recorder {
        attacker: a,
        now_ms: now,
        rules,
    };
    recorder.start(
        tx,
        d,
        &game.mission,
        raid::replay::Deployment::capture(scene, &game.source, &out.deployment),
        seed,
        game.defence,
    )?;
    tx.execute("UPDATE raid_replays SET attacker_ai=$2 WHERE battle_id=(SELECT battle_id FROM active_raids WHERE attacker=$1)",params![a,model])?;
    for (i, s) in out.steps.into_iter().enumerate() {
        recorder.append(
            tx,
            i as u64 + 1,
            raid::replay::Turn {
                command: &s.command,
                delta: s.delta.as_ref(),
                events: &s.events,
                defence: s.defence,
            },
        )?;
    }
    let id = raid::settle(
        tx,
        scene,
        &out.state,
        &game.mission,
        raid::Settlement {
            attacker: a,
            defender: d,
            now_ms: now,
            season_end_seconds: end,
        },
    )?;
    raid::replay::finish(tx, a, id, 0)?;
    tx.execute("DELETE FROM active_raids WHERE attacker=$1", params![a])?;
    Ok(Some(id))
}

fn run(app: &App, rollout: &AttackRollout, cursor: &mut String) -> Result<()> {
    let scene = &app.scenes[&1];
    let game = {
        let Some(mut conn) = app.db.try_get() else {
            return Ok(());
        };
        let mut tx = conn.transaction()?;
        tx.batch_execute("SET LOCAL statement_timeout='2s'")?;
        let game = challenge(
            &mut tx,
            scene,
            &app.seed,
            app.rollout,
            cursor,
            profile::clock(),
        )?;
        tx.commit()?;
        game
    };
    let Some(game) = game else { return Ok(()) };
    let model = rollout.at_start()?;
    let started = Instant::now();
    let out = simulate(scene, &app.siege_models, model, &game, started + DEADLINE);
    // Expired or rejected simulations have no replay. Keep their assignments
    // observable without logging either player's identity.
    if matches!(rollout, AttackRollout::Spatial(_))
        || game.defence.trial == Some(raid::ai::SPATIAL_TRIAL)
    {
        println!(
            "PvP trial simulation attack={} defence={} simulated={} elapsed_ms={}",
            model.name(),
            game.defence.name,
            out.is_ok(),
            started.elapsed().as_millis()
        );
    }
    let out = out?;
    let Some(mut conn) = app.db.try_get() else {
        return Ok(());
    };
    let mut tx = conn.transaction()?;
    if settle(
        &mut tx,
        scene,
        &app.replay_rules,
        model.name(),
        game,
        out,
        profile::clock(),
    )?
    .is_some()
    {
        tx.commit()?;
    }
    Ok(())
}

pub(crate) fn spawn(app: App, rollout: AttackRollout) {
    println!("Automated PvP raids enabled with {}", rollout.name());
    tokio::spawn(async move {
        let mut cursor = String::new();
        loop {
            // One candidate at a time. Never catch up with a burst after downtime.
            tokio::time::sleep(Duration::from_secs(30)).await;
            let (app, rollout) = (app.clone(), rollout.clone());
            let next = tokio::task::spawn_blocking(move || {
                if let Err(e) = run(&app, &rollout, &mut cursor) {
                    eprintln!("Automated raid skipped: {}", e.1);
                }
                cursor
            })
            .await;
            match next {
                Ok(value) => cursor = value,
                Err(e) => {
                    eprintln!("Automated raids stopped: {e}");
                    return;
                }
            }
        }
    });
}
