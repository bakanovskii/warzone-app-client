use super::*;
use std::path::Path;

// A deterministic fixture for dispatch and transaction tests. This policy
// exists only in test builds, never in the server's model registry.
struct Fixture;

impl Attacker for Fixture {
    fn name(&self) -> &'static str {
        "fixture"
    }

    fn decide(
        &self,
        scene: &Scene,
        state: &State,
        _: &mut RaidAttackSession,
        _: Instant,
    ) -> Result<Command> {
        let combat = scene.combat.as_ref().unwrap();
        let battle = &state.mission.as_ref().unwrap().battle;
        if battle.phase == "battle" {
            return Ok(Command::Surrender);
        }
        if battle.units.iter().any(|unit| unit.own) {
            return Ok(Command::Start);
        }
        let cell = combat.missions[RAID]
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .find(|&cell| battle.placement_cell(combat, cell, 2001).is_some())
            .unwrap();
        Ok(Command::Place(cell, 2001))
    }
}

#[test]
fn no_implicit_attacker() {
    let registry: &[Factory] = &[("fixture", || Ok(Arc::new(Fixture)))];
    assert!(select("0", "", registry).unwrap().is_none());
    for (enabled, name) in [
        ("0", "fixture"),
        ("1", ""),
        ("1", raid::ai::G15),
        ("true", "fixture"),
        ("1", "unknown"),
    ] {
        assert!(select(enabled, name, registry).is_err());
    }
    assert!(select("1", "fixture", ATTACKERS).is_err());
    assert_eq!(
        select("1", evo::NAME, ATTACKERS).unwrap().unwrap().name(),
        evo::NAME
    );
    assert_eq!(
        select("1", "fixture", registry).unwrap().unwrap().name(),
        "fixture"
    );
}

#[test]
fn evo_revision_is_pinned_before_search_and_identified_in_replays() {
    let scene = Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let weights = include_bytes!("../../models/attack-evo18-p3-v9/hyena-v1.json");
    for selector in [evo::FAMILY, evo::NAME] {
        let rollout = configured_model("1", selector).unwrap().unwrap();
        let model = rollout.at_start().unwrap();
        assert_eq!(model.name(), evo::NAME);
        // A session with a policy rejects a second installation.
        let session = model.session(&scene).unwrap();
        assert!(session.with_hyena_policy(weights).is_err());
    }
    let rollout = configured_model("1", evo::CLASSIC).unwrap().unwrap();
    let classic = rollout.at_start().unwrap();
    assert_eq!(classic.name(), evo::CLASSIC);
    assert!(
        classic
            .session(&scene)
            .unwrap()
            .with_hyena_policy(weights)
            .is_ok()
    );
    assert!(configured_model("0", evo::FAMILY).is_err());
    assert!(configured_model("1", "attack-evo18-p3-v9-bad").is_err());
}

#[test]
fn release_trial_preserves_worker_switch_and_rejects_conflicting_pins() {
    assert_eq!(trial_selector("0", "", SPATIAL_TRIAL).unwrap(), "");
    assert_eq!(trial_selector("1", evo::FAMILY, "").unwrap(), evo::FAMILY);
    for name in [evo::NAME, evo::FAMILY, SPATIAL_TRIAL] {
        assert_eq!(
            trial_selector("1", name, SPATIAL_TRIAL).unwrap(),
            SPATIAL_TRIAL
        );
    }
    for name in ["", evo::CLASSIC, evo::SPATIAL, "unknown"] {
        assert!(trial_selector("1", name, SPATIAL_TRIAL).is_err());
    }
    assert!(trial_selector("1", evo::NAME, "unknown").is_err());
    assert!(trial_selector("0", evo::FAMILY, SPATIAL_TRIAL).is_err());
}

#[test]
fn spatial_trial_loads_both_revisions_and_draws_one_per_battle() {
    assert!(configured_model("0", SPATIAL_TRIAL).is_err());
    assert!(configured_model("0", evo::SPATIAL).is_err());
    assert!(select("1", SPATIAL_TRIAL, &[(evo::NAME, evo::load)]).is_err());
    assert!(
        select(
            "1",
            SPATIAL_TRIAL,
            &[(evo::NAME, evo::load), (evo::SPATIAL, evo::load_classic)]
        )
        .is_err()
    );
    let trial = configured_model("1", SPATIAL_TRIAL).unwrap().unwrap();
    let fixed = configured_model("1", evo::SPATIAL).unwrap().unwrap();
    assert_eq!(trial.name(), SPATIAL_TRIAL);
    for word in [0, 1, 200, 201, u32::MAX - 1, u32::MAX] {
        let selected = trial.choose(word);
        assert_eq!(
            selected.name(),
            if word % 2 == 0 {
                evo::NAME
            } else {
                evo::SPATIAL
            }
        );
        assert_eq!(fixed.choose(word).name(), evo::SPATIAL);
        assert_ne!(selected.name(), trial.name());
    }
}

#[test]
fn spatial_opening_plays_legal_orders_on_the_live_command_path() {
    let mut scene =
        Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let mut source = State::seed(&scene, "auto".into()).unwrap();
    crate::bots::fixtures::seed(&mut source, &scene, "ai-rifles").unwrap();
    let wall = source.last_action_time + 1;
    let now = wall * 1000;
    let mission = raid::target(&scene, "test".into(), &source, 14, wall).unwrap();
    raid::prepare_rules(&mut scene, Some(&mission)).unwrap();
    let mut state = command(&scene, &source, &Command::Open(RAID.into()), now).unwrap();
    let trial = configured_model("1", SPATIAL_TRIAL).unwrap().unwrap();
    let model = trial.choose(1);
    assert_eq!(model.name(), evo::SPATIAL);
    let mut session = model.session(&scene).unwrap();
    let deadline = Instant::now() + DEADLINE;
    for _ in 0..32 {
        let board = &state.mission.as_ref().unwrap().battle;
        if board.energy >= 2 && board.maneuvering().is_none() {
            assert!(source.mission.is_none());
            return;
        }
        let action = if board.pvp_message(scene.combat.as_ref().unwrap()).is_some() {
            Command::PvpDialogue
        } else {
            model
                .decide(&scene, &state, &mut session, deadline)
                .unwrap()
        };
        state = command(&scene, &state, &action, now).unwrap();
    }
    panic!("Spatial attacker failed to finish its opening");
}

#[test]
fn bot_commands_keep_energy_only_on_the_simulation_copy() {
    let mut scene =
        Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let mut source = State::seed(&scene, "auto".into()).unwrap();
    crate::bots::fixtures::seed(&mut source, &scene, "ai-rifles").unwrap();
    let wall = source.last_action_time + 1;
    let now = wall * 1000;
    let full = source.max_energy(&scene);
    source
        .systems
        .as_mut()
        .unwrap()
        .set("energyTime".into(), wall);
    source.spend_energy(&scene, wall, full).unwrap();
    assert_eq!(source.energy(&scene, wall), 0);
    let mission = raid::target(&scene, "test".into(), &source, 14, wall).unwrap();
    raid::prepare_rules(&mut scene, Some(&mission)).unwrap();
    let mut state = command(&scene, &source, &Command::Open(RAID.into()), now).unwrap();
    assert_eq!(state.energy(&scene, wall), full);
    let model = evo::load().unwrap();
    let mut session = model.session(&scene).unwrap();
    for _ in 0..32 {
        let battle = &state.mission.as_ref().unwrap().battle;
        let action = if battle.pvp_message(scene.combat.as_ref().unwrap()).is_some() {
            Command::PvpDialogue
        } else if battle.phase == "placement" {
            model
                .decide(&scene, &state, &mut session, Instant::now() + DEADLINE)
                .unwrap()
        } else {
            break;
        };
        state = command(&scene, &state, &action, now).unwrap();
    }

    // The ordinary server path still charges for the very same move.
    let (ordinary, _) = Operation::Mission(Command::Skip)
        .apply_server_observed(&state, &scene, now, || Ok(1), |_| {})
        .unwrap()
        .unwrap();
    assert_eq!(ordinary.energy(&scene, wall), full - 1);
    for turn in 1..=2 {
        state = command(&scene, &state, &Command::Skip, now).unwrap();
        assert_eq!(state.energy(&scene, wall), full);
        assert_eq!(state.mission.as_ref().unwrap().battle.energy, turn);
    }
    assert_eq!(source.energy(&scene, wall), 0);
    assert!(source.mission.is_none());

    let battle = &state.mission.as_ref().unwrap().battle;
    let end = closing_command(battle);
    assert!(matches!(end, Command::Surrender));
    let lost = command(&scene, &state, &end, now).unwrap();
    assert_eq!(lost.mission.unwrap().battle.result.as_deref(), Some("lose"));
    let mut scored = battle.clone();
    let arena = scored.pvp.as_mut().unwrap();
    arena.headquarters_destroyed = true;
    arena.finish_hint_acknowledged = true;
    assert!(matches!(closing_command(&scored), Command::FinishPvp));
    assert!(scored.finish_pvp().unwrap());
    assert_eq!(scored.result.as_deref(), Some("win"));
}

#[test]
fn bot_hyena_maneuvers_are_separate_replay_commands_before_one_defence() {
    use warzone_shared::battle::{SeedEntity, Zone};

    struct Volley;
    impl Attacker for Volley {
        fn name(&self) -> &'static str {
            "fixture"
        }

        fn decide(
            &self,
            _: &Scene,
            state: &State,
            _: &mut RaidAttackSession,
            _: Instant,
        ) -> Result<Command> {
            let b = &state.mission.as_ref().unwrap().battle;
            assert!(b.maneuvering().is_none());
            if b.phase == "placement" {
                let n = b.units.iter().filter(|u| u.own).count();
                return Ok(if n < 2 {
                    Command::Place([25, 26 + n as i32], 2009)
                } else {
                    Command::Start
                });
            }
            Ok(if b.energy == 0 {
                Command::AttackAll("victim".into())
            } else {
                panic!("The closing command must be reserved")
            })
        }
    }

    let scene = Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let mut source = State::seed(&scene, "auto".into()).unwrap();
    crate::bots::fixtures::seed(&mut source, &scene, "ai-armor").unwrap();
    let now = source.last_action_time + 1;
    let mut mission = raid::target(&scene, "test".into(), &source, 14, now).unwrap();
    // Keep the real base and loot. Give two Hyenas a clear approach to it.
    mission.fog = [10, 10, 116, 116];
    mission.min_descent = 2;
    mission.map_data.clear();
    mission.obstacles.clear();
    mission.zones = vec![Zone {
        name: "landing".into(),
        x: 25,
        y: 26,
        w: 1,
        h: 2,
        kind: 2,
    }];
    mission.entities.retain(|u| u.id < 2000);
    mission.entities.push(SeedEntity {
        uid: "victim".into(),
        id: 2001,
        x: 27.,
        y: 26.,
        d: "nw".into(),
        fraction: "enemy".into(),
    });
    let challenge = Challenge {
        pair: Pair {
            manual: false,
            defender: "player".into(),
            attacker: "bot".into(),
            versions: Default::default(),
            level: 14,
            name: "test".into(),
        },
        source,
        mission,
        defence: raid::ai::Assignment {
            name: raid::ai::G15,
            bot: None,
            trial: None,
        },
        started: now * 1000,
    };
    let models = raid::ai::Models::load().unwrap();
    // Two placements, Start, volley and closure. Both free commands
    // still need individual replay entries before the one defence reply.
    let play = |limit| {
        simulate_bounded(
            &scene,
            &models,
            &Volley,
            &challenge,
            Instant::now() + DEADLINE,
            5,
            limit,
        )
        .unwrap()
    };
    let short = play(6);
    assert_eq!(short.steps.len(), 2);
    assert!(matches!(short.steps[1].command, Command::Surrender));
    assert!(short.steps.iter().all(|s| s.defence.is_none()));
    assert_eq!(short.state.mission.unwrap().battle.energy, 0);
    let out = play(7);
    assert_eq!(out.steps.len(), 5);
    assert!(matches!(out.steps[1].command, Command::AttackAll(_)));
    let mut moved = std::collections::BTreeSet::new();
    for step in &out.steps[2..=3] {
        let Command::Move(uid, _) = &step.command else {
            panic!("Expected a free move")
        };
        assert!(moved.insert(uid));
        assert!(
            step.events
                .iter()
                .any(|e| matches!(e, VisualEvent::Move { uid: who, .. } if who == uid))
        );
    }
    assert_eq!(out.steps.iter().filter(|s| s.defence.is_some()).count(), 1);
    assert!(out.steps[3].defence.as_ref().is_some_and(|d| d.model));
    let battle = out.state.mission.unwrap().battle;
    assert_eq!(battle.energy, 1);
    assert!(battle.maneuvering().is_none());
}

fn seed(db: &mut postgres::Client, state: &State, now: i64) {
    for id in ["attacker", "player", "other"] {
        db.execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES($1,$1,$1)",
            params![id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
                    VALUES($1,3,$2,14,0,'auto')",
            params![id, serde_json::to_string(state).unwrap()],
        )
        .unwrap();
    }
    db.execute("INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,resource_caps,production_per_hour,updated_ms)
         VALUES('attacker',14,0,1,'seed','test','[0,0,0]','[0,0,0]',$1)",params![now]).unwrap();
    db.execute(
        "INSERT INTO player_presence(account_id,expires_ms) VALUES('player',$1)",
        params![now + 90_000],
    )
    .unwrap();
    seasons::current(db, "auto", now / 1000).unwrap();
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn automatic_raids_wait_for_human_attacks_bot_limit_and_truce() {
    let scene = Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let mut db = crate::db::test_database();
    let state = State::seed(&scene, "auto".into()).unwrap();
    let now = 1_800_000_000_000_i64;
    seed(&mut db, &state, now);
    let pair = select_pair(&mut db, "auto", now, "", None)
        .unwrap()
        .unwrap();
    let check = |tx: &mut Transaction<'_>, at, available| {
        // A new raid or a shield purchased during simulation must also be
        // observed by the second pass under the account locks.
        for exact in [None, Some(&pair)] {
            assert_eq!(
                select_pair(tx, "auto", at, "", exact).unwrap().is_some(),
                available,
                "at={at} recheck={}",
                exact.is_some()
            );
        }
    };
    {
        let attacker = "other";
        let mut tx = db.transaction().unwrap();
        let start = now - AUTO_RAID_AFTER_HUMAN_MS;
        raid::record_start(&mut tx, attacker, "player", start).unwrap();
        check(&mut tx, now - 1, false);
        check(&mut tx, now, true);
        tx.execute(
            "INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron)
             VALUES($1,'player',$1,$2,true,0,0,0,0)",
            params![attacker, start + 60_000],
        ).unwrap();
        check(&mut tx, now + 59_999, false);
        check(&mut tx, now + 60_000, true);
        tx.batch_execute("UPDATE raid_results SET recovery=true")
            .unwrap();
        check(&mut tx, now, true);
        tx.batch_execute("UPDATE raid_results SET recovery=false,shielded=true")
            .unwrap();
        check(&mut tx, now, true);
    }
    // Locate the exact deadline through the real selection query. Repeated polls,
    // the locked recheck and both records of the same automated raid must agree.
    let mut waits = std::collections::BTreeSet::new();
    for start in [now, now - DAY, now - 2 * DAY] {
        let mut tx = db.transaction().unwrap();
        raid::record_start(&mut tx, "attacker", "player", start).unwrap();
        let mut first = start + AUTO_RAID_AFTER_BOT_MS;
        let mut last = first + AUTO_RAID_BOT_JITTER_MS;
        check(&mut tx, first - 1, false);
        check(&mut tx, last, true);
        while first < last {
            let mid = first + (last - first) / 2;
            if select_pair(&mut tx, "auto", mid, "", None)
                .unwrap()
                .is_some()
            {
                last = mid;
            } else {
                first = mid + 1;
            }
        }
        waits.insert(first - start);
        check(&mut tx, first - 1, false);
        check(&mut tx, first, true);
        tx.execute("DELETE FROM raid_cooldowns WHERE defender='player'", &[])
            .unwrap();
        tx.execute(
            "INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron)
             VALUES('attacker','player','attacker',$1,true,0,0,0,0)",
            params![start],
        ).unwrap();
        check(&mut tx, first - 1, false);
        check(&mut tx, first, true);
    }
    if AUTO_RAID_BOT_JITTER_MS > 0 {
        assert!(waits.len() > 1, "successive bot raids need distinct delays");
    }
    let mut tx = db.transaction().unwrap();
    tx.execute(
        "UPDATE game_profiles SET truce_until=$1 WHERE account_id='player'",
        params![now / 1000 + 1],
    )
    .unwrap();
    check(&mut tx, now + 999, false);
    check(&mut tx, now + 1000, true);
    check(&mut tx, now + 90_000 + 7 * DAY, false);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn automated_raid_rechecks_pair_and_commits_once() {
    let scene = Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let mut db = crate::db::test_database();
    let mut state = State::seed(&scene, "auto".into()).unwrap();
    crate::bots::fixtures::seed(&mut state, &scene, "ai-rifles").unwrap();
    let now = (state.last_action_time + 1) * 1000;
    seed(&mut db, &state, now);
    let next = |db: &mut postgres::Client, at| select_pair(db, "auto", at, "", None).unwrap();
    assert_eq!(next(&mut db, now).unwrap().defender, "player"); // online is eligible
    for sql in [
        "UPDATE pvp_bots SET enabled=false",
        "UPDATE game_profiles SET base_level=4 WHERE account_id='player'",
        "UPDATE game_profiles SET scene_seed='old' WHERE account_id='player'",
        "UPDATE game_profiles SET truce_until=99999999999 WHERE account_id='player'",
        "UPDATE player_presence SET expires_ms=0",
        "INSERT INTO active_raids(attacker,defender,mission) VALUES('player','other','{}')",
        "INSERT INTO raid_cooldowns VALUES('other','player',9999999999999)",
    ] {
        let mut tx = db.transaction().unwrap();
        tx.batch_execute(sql).unwrap();
        assert!(
            select_pair(&mut tx, "auto", now, "", None)
                .unwrap()
                .is_none(),
            "{sql}"
        );
    }
    let get = |db: &mut postgres::Client| {
        challenge(
            db,
            &scene,
            "auto",
            raid::ai::Rollout::BotPercent(0),
            &mut String::new(),
            now,
        )
        .unwrap()
        .unwrap()
    };
    let first = get(&mut db);
    let terms = first.mission.opponent.as_ref().unwrap().honor;
    let ordinary = raid::target(&scene, "player".into(), &state, 14, now / 1000)
        .unwrap()
        .opponent
        .unwrap()
        .honor;
    assert!(terms[3] < ordinary[3]);
    let duplicate = get(&mut db);
    let models = raid::ai::Models::load().unwrap();
    let run = |game: &Challenge| {
        simulate(&scene, &models, &Fixture, game, Instant::now() + DEADLINE).unwrap()
    };
    assert!(simulate(&scene, &models, &Fixture, &first, Instant::now()).is_err());
    let outcome = run(&first);
    {
        let mut tx = db.transaction().unwrap();
        tx.execute(
            "INSERT INTO raid_cooldowns VALUES('other','player',$1)",
            params![now],
        )
        .unwrap();
        assert!(
            settle(&mut tx, &scene, "test", "fixture", first, outcome, now)
                .unwrap()
                .is_none()
        );
    }
    let game = get(&mut db);
    let mut tx = db.transaction().unwrap();
    let outcome = run(&game);
    assert!(
        settle(&mut tx, &scene, "test", "fixture", game, outcome, now)
            .unwrap()
            .is_some()
    );
    tx.commit().unwrap();
    let mut tx = db.transaction().unwrap();
    let outcome = run(&duplicate);
    assert!(
        settle(&mut tx, &scene, "test", "fixture", duplicate, outcome, now)
            .unwrap()
            .is_none()
    );
    tx.commit().unwrap();
    let row = db
        .query_one(
            "SELECT (SELECT count(*) FROM raid_results),
        (SELECT count(*) FROM active_raids),(SELECT count(*) FROM raid_replay_steps),
        (SELECT attacker_ai FROM raid_replays WHERE result_id IS NOT NULL)",
            &[],
        )
        .unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (1, 0));
    assert!(row.get::<_, i64>(2) >= 2);
    assert_eq!(row.get::<_, String>(3), "fixture");
    // Fixture surrenders at zero stars. The report is from the defender's
    // perspective, while the replay stores the attacker's original terms.
    let history = raid::history(&mut db, "player", "auto", now).unwrap();
    assert_eq!(history.len(), 1);
    assert!(history[0].won && history[0].can_replay);
    assert_eq!(history[0].stars, Some(0));
    assert_eq!(history[0].honor, -terms[0]);
    let end = seasons::current(&mut db, "auto", now / 1000).unwrap();
    assert_eq!(seasons::points(&mut db, "player", end).unwrap(), -terms[0]);
    let archived: String = db
        .query_one(
            "SELECT mission#>>'{opponent,honor}' FROM raid_replays WHERE result_id=$1",
            params![history[0].id],
        )
        .unwrap()
        .get(0);
    assert_eq!(serde_json::from_str::<[i64; 4]>(&archived).unwrap(), terms);
    let earliest = now + AUTO_RAID_AFTER_BOT_MS;
    assert!(next(&mut db, earliest - 1).is_none());
    assert!(next(&mut db, earliest + AUTO_RAID_BOT_JITTER_MS).is_some());
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn spatial_raid_records_both_assigned_revisions() {
    check_spatial_replay(AttackRollout::Fixed(Arc::new(Fixture)), &[Fixture.name()]);
}

// Keep real model searches on the optimized PostgreSQL suite. The transaction
// checks above and below run in both profiles with the same production deadline.
#[cfg(not(debug_assertions))]
#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn spatial_search_records_both_assigned_revisions() {
    check_spatial_replay(
        configured_model("1", SPATIAL_TRIAL).unwrap().unwrap(),
        &[evo::NAME, evo::SPATIAL],
    );
}

fn check_spatial_replay(attacks: AttackRollout, allowed: &[&str]) {
    let scene = Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let mut db = crate::db::test_database();
    let mut bots = State::seed(&scene, "auto".into()).unwrap();
    crate::bots::fixtures::seed(&mut bots, &scene, "ai-tester").unwrap();
    seed(&mut db, &bots, profile::clock());
    let mut player = State::seed(&scene, "auto".into()).unwrap();
    crate::bots::fixtures::seed(&mut player, &scene, "ai-rifles").unwrap();
    db.execute(
        "UPDATE game_profiles SET state=$1 WHERE account_id='player'",
        params![serde_json::to_string(&player).unwrap()],
    )
    .unwrap();
    let report = manual::run_once(
        &mut db,
        &scene,
        "auto",
        raid::ai::Rollout::Spatial,
        "player",
        "test",
        &attacks,
    )
    .unwrap();
    let row = db
        .query_one(
            "SELECT attacker_ai,defence_ai,defence_trial,defender_is_bot,
                (SELECT count(*) FROM raid_replay_all_steps s WHERE s.battle_id=r.battle_id
                 AND s.defence_ai NOT IN (r.defence_ai, 'rule-based'))
             FROM raid_replays r WHERE result_id=$1",
            params![report["id"].as_i64().unwrap()],
        )
        .unwrap();
    let attacker = row.get::<_, &str>(0);
    let defender = row.get::<_, &str>(1);
    assert_eq!(report["model"], attacker);
    assert!(allowed.contains(&attacker));
    assert!([raid::ai::G15, raid::ai::SPATIAL].contains(&defender));
    assert_eq!(row.get::<_, &str>(2), raid::ai::SPATIAL_TRIAL);
    assert!(!row.get::<_, bool>(3));
    assert_eq!(row.get::<_, i64>(4), 0);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn manual_attack_replays_and_bypasses_only_timing() {
    check_manual_attack(Arc::new(Fixture));
}

#[cfg(not(debug_assertions))]
#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn manual_attack_with_live_search_records_the_pinned_model() {
    let attacker = evo::load().unwrap();
    assert_eq!(attacker.name(), evo::NAME);
    check_manual_attack(attacker);
}

fn check_manual_attack(attacker: Model) {
    let revision = attacker.name();
    let scene = Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let mut db = crate::db::test_database();
    let mut state = State::seed(&scene, "auto".into()).unwrap();
    crate::bots::fixtures::seed(&mut state, &scene, "ai-tester").unwrap();
    let now = profile::clock();
    seed(&mut db, &state, now);
    let mut player = State::seed(&scene, "auto".into()).unwrap();
    crate::bots::fixtures::seed(&mut player, &scene, "ai-rifles").unwrap();
    let expiry = now / 1000 + 36000;
    player
        .systems
        .as_mut()
        .unwrap()
        .set("truceUntil".into(), expiry);
    player.sync_preferences();
    db.execute(
        "UPDATE game_profiles SET state=$1,truce_until=$2 WHERE account_id='player'",
        params![serde_json::to_string(&player).unwrap(), expiry],
    )
    .unwrap();
    db.execute(
        "INSERT INTO raid_cooldowns VALUES('attacker','player',$1)",
        params![now],
    )
    .unwrap();
    assert!(
        select_pair(&mut db, "auto", now, "", None)
            .unwrap()
            .is_none()
    );
    for sql in [
        "UPDATE pvp_bots SET enabled=false",
        "UPDATE game_profiles SET scene_seed='old' WHERE account_id='player'",
        "INSERT INTO active_raids(attacker,defender,mission) VALUES('player','other','{}')",
        "INSERT INTO active_raids(attacker,defender,mission) VALUES('other','attacker','{}')",
    ] {
        let mut tx = db.transaction().unwrap();
        tx.batch_execute(sql).unwrap();
        assert!(
            manual::select_pair(&mut tx, "auto", "player", None)
                .unwrap()
                .is_none(),
            "{sql}"
        );
    }
    let report = manual::run_once(
        &mut db,
        &scene,
        "auto",
        raid::ai::Rollout::BotPercent(0),
        "player",
        "test",
        &AttackRollout::Fixed(attacker),
    )
    .unwrap();
    assert!(report["steps"].as_i64().unwrap() > 0);
    let row = db
        .query_one(
            "SELECT truce_until,(SELECT count(*) FROM active_raids),
        (SELECT count(*) FROM raid_results WHERE counter_snapshot IS NOT NULL),
        (SELECT attacker_ai FROM raid_replays WHERE result_id=$1)
        FROM game_profiles WHERE account_id='player'",
            params![report["id"].as_i64().unwrap()],
        )
        .unwrap();
    assert_eq!(row.get::<_, i64>(0), expiry);
    assert_eq!(row.get::<_, i64>(1), 0);
    assert_eq!(
        row.get::<_, i64>(2),
        i64::from(report["loot"] != serde_json::json!([0, 0, 0]))
    );
    assert_eq!(report["model"], revision);
    assert_eq!(row.get::<_, String>(3), revision);
    assert!(
        manual::select_pair(&mut db, "auto", "player", None)
            .unwrap()
            .is_some()
    );
}
