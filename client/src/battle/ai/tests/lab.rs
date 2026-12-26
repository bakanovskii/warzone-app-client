fn raid_armour(uid: &str, own: bool, cell: [i32; 2], hp: i32, range: i32) -> Unit {
    let mut unit = troop(
        uid,
        own,
        cell.map(|n| n + OFFSET),
        hp,
        if own { 4 } else { 5 },
        range,
        2,
        if own { 0 } else { 7 },
    );
    unit.id = if own { 2009 } else { 2011 };
    unit.heavy = true;
    unit
}

fn raid_headquarters() -> Unit {
    let mut hq = building("headquarters", [55 + OFFSET, 48 + OFFSET], 4, 4);
    hq.id = 1000;
    hq
}

fn lab_fixture(units: Vec<Unit>) -> (Config, Battle) {
    let (mut config, battle) = fixture(units);
    config.missions.get_mut(crate::online::RAID).unwrap().fog = [10, 10, 116, 116];
    (config, battle)
}

#[test]
fn lab_raid_terrain_preserves_water_occupancy_and_request_isolation() {
    let (mut original, mut battle) = lab_fixture(vec![
        troop("moving", true, [31, 32], 8, 2, 4, 3, 0),
        troop("in_water", true, [32, 32], 8, 2, 4, 3, 0),
        building("footprint", [51, 52], 2, 2),
    ]);
    let m = original.missions.get_mut(crate::online::RAID).unwrap();
    m.obstacles.push(
        serde_json::from_value(json!({
            "uid": "static", "id": 1001, "x": 16, "y": 16
        }))
        .unwrap(),
    );
    m.map_data.push([32, 32, 7000]);
    m.locked = vec![json!([]); 17];
    m.locked[16] = json!([16, 19]);
    let mut cached = original.clone();
    cached.lab_rollout = true;
    let check = |board: &Battle, config: &Config| {
        let mut plain = config.clone();
        plain.lab_rollout = false;
        for uid in [None, Some("moving"), Some("in_water")] {
            assert!(
                board.collisions_ignoring(config, uid) == board.collisions_ignoring(&plain, uid)
            );
        }
    };
    check(&battle, &cached);
    let initial = battle.collisions(&cached);
    assert_eq!(initial[idx(31, 32)], CollisionCell::LightUnit(2001));
    assert_eq!(initial[idx(32, 32)], CollisionCell::Blocked(7000));
    assert_eq!(initial[idx(32, 33)], CollisionCell::Blocked(7008));
    assert!(cached.lab_terrain.get().is_some());
    battle.units[0].x = 32.;
    battle.units[0].y = 33.;
    battle.units[2].damaged = true;
    check(&battle, &cached);
    let moved = battle.collisions(&cached);
    assert_eq!(moved[idx(31, 32)], CollisionCell::Blocked(1001));
    assert_eq!(moved[idx(32, 33)], CollisionCell::LightUnit(2001));
    assert_eq!(moved[idx(51, 52)], CollisionCell::Free);
    battle.units[0].hp = 0;
    check(&battle, &cached);
    let mut other = cached.clone();
    other.defs.get_mut(&1001).unwrap().width = 4;
    check(&battle, &other);
    assert_eq!(
        battle.collisions(&other)[idx(30, 32)],
        CollisionCell::Blocked(1001)
    );
    let mut changed = cached.clone();
    let m = changed.missions.get_mut(crate::online::RAID).unwrap();
    m.map_data.clear();
    m.obstacles.clear();
    m.locked.clear();
    check(&battle, &changed);
    assert_eq!(
        battle.collisions(&changed)[idx(32, 32)],
        CollisionCell::LightUnit(2001)
    );
    assert_eq!(
        battle.collisions(&cached)[idx(32, 32)],
        CollisionCell::Blocked(7000)
    );
}

fn hyena_raid() -> (Config, Battle) {
    let mut wing = raid_armour("wing", true, [34, 44], 3, 4);
    wing.id = 2116;
    wing.speed = 4;
    let (mut config, battle) = lab_fixture(vec![
        raid_armour("lead", true, [34, 43], 3, 4),
        wing,
        troop("victim", false, [36 + OFFSET, 43 + OFFSET], 5, 1, 2, 0, 0),
        troop("cover", false, [37 + OFFSET, 43 + OFFSET], 9, 7, 3, 0, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    (config, battle)
}

#[test]
fn hyena_maneuver_generates_only_the_current_shooters_free_steps() {
    let (config, mut board) = hyena_raid();
    assert!(board.player_attack(&config, 1, 2).unwrap());
    for (actor, left) in [(1, 2), (0, 1)] {
        assert_eq!(board.maneuvers_remaining(), left);
        assert_eq!(board.maneuvering(), Some(board.units[actor].uid.as_str()));
        assert!(self_play_candidates(&config, &board, SelfPlaySide::Defence).is_empty());
        assert!(
            self_play_apply(
                &config,
                &mut board,
                SelfPlaySide::Defence,
                SelfPlayAction::Hold
            )
            .is_err()
        );
        let actions = self_play_candidates(&config, &board, SelfPlaySide::Attack);
        assert!(actions.len() > 1);
        assert_eq!(actions[0].action, SelfPlayAction::Hold);
        for edge in &actions[1..] {
            let SelfPlayAction::Move { actor: i, cell } = edge.action else {
                panic!("Unexpected maneuver {:?}", edge.action);
            };
            assert_eq!(i, actor);
            assert!((1..=2).contains(&cheb(board.units[i].cell(), cell)));
            let mut probe = board.clone();
            assert!(self_play_attacker_command(&config, &mut probe, edge.action).unwrap());
            assert_eq!(probe.energy, 1);
        }
        assert!(board.skip(&config).unwrap());
    }
    assert!(board.maneuvering().is_none());
    assert_eq!(board.energy, 1);
}

#[test]
fn hyena_maneuver_keeps_one_paid_ply_and_one_native_reply() {
    let (config, start) = hyena_raid();
    let game = RaidGame {
        board: start.clone(),
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let action = SelfPlayAction::Shot {
        actor: 0,
        target: 2,
    };
    let mut split = game.clone();
    split.apply(&config, action).unwrap();
    assert_eq!((split.plies, split.side), (1, SelfPlaySide::Defence));
    assert_eq!(split.board.energy, 1);
    assert!(split.board.maneuvering().is_none());
    assert_ne!(split.board.units[0].cell(), split.board.units[1].cell());
    for i in [0, 1] {
        let vehicle = &split.board.units[i];
        assert!(vehicle.distance_to(&split.board.units[3]) > 3);
        assert!((1..=2).contains(&cheb(start.units[i].cell(), vehicle.cell())));
    }
    let mut volley = start.clone();
    assert!(self_play_apply_volley(&config, &mut volley, 2).unwrap());
    assert_eq!(volley.view(), split.board.view());
    split.apply(&config, SelfPlayAction::Hold).unwrap();
    let model = std::sync::Arc::new(
        RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap(),
    );
    let mut line =
        RaidSettlementLine::restore(&config, &model, &(game, SiegeMemory::default())).unwrap();
    line.play(action).unwrap();
    assert_eq!(line.attacks, vec![action]);
    assert_eq!((line.game.plies, line.game.side), (2, SelfPlaySide::Attack));
    assert_eq!(line.game.board.energy, 1);
    assert_eq!(line.game.board.view(), split.board.view());
}

#[test]
fn recorded_volley_waits_for_each_human_maneuver_before_defence() {
    use crate::mission::Command;
    let (config, mut board) = hyena_raid();
    let model = std::sync::Arc::new(
        RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap(),
    );
    let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
    let shot = Command::Attack(board.units[1].uid.clone(), board.units[2].uid.clone());
    assert!(native.replay_order(&mut board, &shot).unwrap().is_none());
    assert_eq!((board.energy, board.maneuvers_remaining()), (1, 2));
    let wrong = Command::Move(board.units[0].uid.clone(), [33, 42]);
    assert!(archived_maneuver_decision(&native.config, &board, &wrong, 2, 2).is_err());
    let skip = Command::Skip;
    let first = archived_maneuver_decision(&native.config, &board, &skip, 2, 2).unwrap();
    assert_eq!(first["selected"], 0);
    assert_eq!(first["remaining"], 2);
    assert_eq!(first["branches"][0]["suffix"], 1);
    assert!(native.replay_order(&mut board, &skip).unwrap().is_none());
    assert_eq!((board.energy, board.maneuvers_remaining()), (1, 1));
    let edges = self_play_candidates(&native.config, &board, SelfPlaySide::Attack);
    let SelfPlayAction::Move { actor, cell } = edges[1].action else {
        panic!("Expected a legal movement");
    };
    let movement = Command::Move(board.units[actor].uid.clone(), cell.map(|x| x - OFFSET));
    let last = archived_maneuver_decision(&native.config, &board, &movement, 2, 3).unwrap();
    assert_eq!(last["selected"], 1);
    assert_eq!(last["phase_input"]["queue"], json!([]));
    let reply = native.replay_order(&mut board, &movement).unwrap().unwrap();
    assert_eq!((board.energy, board.maneuvers_remaining()), (1, 0));
    assert_eq!(last["branches"][1]["reply"], json!(reply.action));
    assert_eq!(
        last["branches"][1]["after"],
        json!(raid_position_key(&self_play_position(
            &board,
            SelfPlaySide::Attack
        )))
    );
}

#[test]
fn maneuver_branches_preserve_the_real_queue_and_native_reply() {
    let (mut config, start) = hyena_raid();
    let model = std::sync::Arc::new(
        RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap(),
    );
    let mut baseline = RaidNativeDefence::new(&config, Some(&model)).unwrap();
    let mut expected = start.clone();
    let reply = baseline
        .turn(&mut expected, |c, b| {
            self_play_apply_attacker(
                c,
                b,
                SelfPlayAction::Shot {
                    actor: 1,
                    target: 2,
                },
            )
        })
        .unwrap()
        .unwrap();
    let trial = || HyenaTrial {
        collect: true,
        branches: true,
        ..Default::default()
    };
    assert!(HyenaController::new(trial(), false).is_err());
    assert!(
        HyenaController::new(
            HyenaTrial {
                collect: false,
                ..trial()
            },
            true
        )
        .is_err()
    );
    let observer = HyenaController::new(trial(), true).unwrap();
    config.lab_hyena = Some(observer.clone());
    let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
    let mut board = start;
    let actual = native
        .turn(&mut board, |c, b| {
            assert!(b.player_attack(c, 1, 2)?);
            assert_eq!(self_play_resolve_maneuvers(c, b, Some(2))?, 2);
            Ok(true)
        })
        .unwrap()
        .unwrap();
    assert_eq!(board.view(), expected.view());
    assert_eq!(actual.action, reply.action);
    observer.check_reply(2, &board, actual.action).unwrap();
    assert!(observer.check_reply(3, &board, actual.action).is_err());
    let rows = observer.result().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["phase_input"]["queue"], json!([1]));
    assert_eq!(rows[1]["phase_input"]["queue"], json!([]));
    for (row, slot) in rows.iter().zip([2, 1]) {
        let input = &row["phase_input"];
        assert_eq!(input["phase"], "maneuver");
        assert_eq!(input["active"], slot);
        assert_eq!(input["energy"], 1);
        assert_eq!(row["target_slot"], 3);
        assert!(input.get("branches").is_none());
        let branches = row["branches"].as_array().unwrap();
        assert_eq!(branches.len(), input["actions"].as_array().unwrap().len());
        assert_eq!(input["cost"], json!(vec![0; branches.len()]));
        assert_eq!(row["actions"][0], "hold");
        assert!(branches.iter().all(|b| b["suffix"] == slot - 1));
        assert!(branches.iter().any(|b| b["after"] != branches[0]["after"]));
    }
}

#[test]
fn hyena_maneuver_records_the_paid_analyst_shot_for_replay() {
    let (config, mut start) = hyena_raid();
    start.energy = 1;
    start.units[2].attack = 8;
    start.units[3].hp = 0;
    let mut played = start.clone();
    let mut analyst = SelfPlayPlanner::default();
    let action = analyst
        .play(&config, &mut played, SelfPlaySide::Attack, None)
        .unwrap();
    assert!(matches!(action, SelfPlayAction::Shot { target: 2, .. }));
    assert!(played.maneuvering().is_none());
    assert_eq!(played.energy, 2);
    assert_ne!(played.units[1].cell(), start.units[1].cell());
    self_play_apply(&config, &mut start, SelfPlaySide::Attack, action).unwrap();
    assert_eq!(played.view(), start.view());
}

#[test]
fn hyena_maneuver_archive_keeps_the_selected_shooter_and_waits_for_the_free_step() {
    let (config, board) = hyena_raid();
    check_hyena_archive_order(config, board);
    let (config, mut board) = hyena_raid();
    board.units[2].kind = "building".into();
    board.units[2].hp = 20;
    board.units[2].hp_max = 20;
    check_hyena_archive_order(config, board);
}

fn check_hyena_archive_order(config: Config, board: Battle) {
    let mut groups = Vec::new();
    for (actor, uid) in [(0, "lead"), (1, "wing")] {
        let command = crate::mission::Command::Attack(uid.into(), "victim".into());
        let mut recorded = board.clone();
        assert!(replay_archive_attack(&config, &mut recorded, &command).unwrap());
        let observed: Vec<_> = recorded
            .units
            .iter()
            .map(|u| {
                let [x, y] = u.cell();
                (u.uid.clone(), x, y, u.hp)
            })
            .collect();
        let parity = archive_action_parity(&config, &board, &command, &observed).unwrap();
        assert_eq!(parity["native_match"], true);
        assert_eq!(parity["split_match"], true);
        assert_eq!(parity["equivalent"]["shot"]["actor"], actor);
        let label =
            archived_attack_training_position(&config, &board, &command, false, true).unwrap();
        assert_eq!(label["status"], "labelled");
        let matched = label["equivalent"].as_array().unwrap();
        assert_eq!(matched.len(), 1);
        groups.push(label["groups"][matched[0].as_u64().unwrap() as usize].clone());
    }
    assert_ne!(groups[0], groups[1]);
}

#[test]
fn hyena_maneuver_session_matches_split_search_without_new_decisions() {
    let (config, start) = hyena_raid();
    let mut session = RaidAttackSession::from_config(config.clone());
    let model = RaidAttackModel::from_checkpoints(
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.json"),
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.leaf"),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    assert!(session.maneuver(&start, deadline).is_err());
    let mut expected = start.clone();
    let action = SelfPlayAction::Shot {
        actor: 1,
        target: 2,
    };
    assert!(self_play_apply_attacker(&config, &mut expected, action).unwrap());
    let mut live = start.clone();
    assert!(self_play_attacker_command(&config, &mut live, action).unwrap());
    assert!(session.maneuver(&live, std::time::Instant::now()).is_err());
    let mut corrupt = live.clone();
    corrupt.maneuver_queue.push_back("wing".into());
    assert!(session.maneuver(&corrupt, deadline).is_err());
    for uid in ["wing", "lead"] {
        let step = session.decide(&model, &live, deadline).unwrap();
        assert!(matches!(&step, crate::mission::Command::Move(actor, _) if actor == uid));
        assert!(replay_archive_attack(&config, &mut live, &step).unwrap());
        assert_eq!(live.energy, 1);
        assert!(session.history.is_empty());
    }
    assert!(live.maneuvering().is_none());
    assert_eq!(live.view(), expected.view());
    let mut tie = start;
    tie.units[3].hp = 0;
    tie.units[4].x = f64::from(39 + OFFSET);
    tie.units[4].y = f64::from(45 + OFFSET);
    assert!(tie.player_attack_all(&config, 2).unwrap());
    assert!(matches!(
        session.maneuver(&tie, deadline).unwrap(),
        crate::mission::Command::Skip
    ));
}

#[test]
fn hyena_shipped_policy_uses_the_same_free_steps_in_search_and_play() {
    let (config, mut start) = hyena_raid();
    start.units[2].hp = 20;
    start.units[2].hp_max = 20;
    let session = RaidAttackSession::from_config(config.clone())
        .with_hyena_policy(include_bytes!(
            "../../../../../server/models/attack-evo18-p3-v9/hyena-v1.json"
        ))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    for kind in ["unit", "building"] {
        start.units[2].kind = kind.into();
        let action = SelfPlayAction::Shot {
            actor: 1,
            target: 2,
        };
        let mut expected = start.clone();
        assert!(self_play_apply_attacker(&session.config, &mut expected, action).unwrap());
        let mut live = start.clone();
        assert!(self_play_attacker_command(&config, &mut live, action).unwrap());
        assert!(live.units[2].hp > 0);
        for uid in ["wing", "lead"] {
            assert_eq!(live.maneuvering(), Some(uid));
            let step = session.maneuver(&live, deadline).unwrap();
            assert!(replay_archive_attack(&config, &mut live, &step).unwrap());
            assert_eq!(live.energy, 1);
        }
        assert!(live.maneuvering().is_none());
        assert_eq!(live.view(), expected.view());
    }
}

#[test]
fn hyena_learned_steps_follow_shooter_order_for_survivors_and_buildings() {
    for building in [false, true] {
        let (config, mut board) = hyena_raid();
        if building {
            board.units[2].kind = "building".into();
        }
        board.units[2].hp = 20;
        board.units[2].hp_max = 20;
        let mut edges = [0, 1]
            .map(|actor| SelfPlayEdge::new(SelfPlayAction::Shot { actor, target: 2 }, 0.))
            .to_vec();
        assert_eq!(
            raid_merge_stationary_volleys(&board, &mut edges, RaidVolleyPrior::Sum),
            0
        );
        let mut config = config;
        config.lab_hyena = Some(
            HyenaController::new(
                HyenaTrial {
                    collect: true,
                    ..Default::default()
                },
                true,
            )
            .unwrap(),
        );
        assert!(board.player_attack(&config, 1, 2).unwrap());
        assert!(board.units[2].hp > 0);
        assert_eq!(board.maneuvers_remaining(), 2);
        let mut simulated = board.clone();
        self_play_finish_maneuvers(&config, &mut simulated).unwrap();
        assert!(
            config
                .lab_hyena
                .as_ref()
                .unwrap()
                .result()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            self_play_resolve_maneuvers(&config, &mut board, Some(2)).unwrap(),
            2
        );
        assert_eq!(
            self_play_resolve_maneuvers(&config, &mut board, None).unwrap(),
            0
        );
        assert_eq!(board.view(), simulated.view());
        assert_eq!(board.energy, 1);
        let log = config.lab_hyena.as_ref().unwrap().result().unwrap();
        assert_eq!(log.len(), 2);
        for (row, actor) in log.iter().zip([1, 0]) {
            assert_eq!(row["actor"], actor);
            assert_eq!(row["unit"], !building);
            assert_eq!(row["survived"], true);
            assert_eq!(row["actions"][0], "hold");
            assert_eq!(row["features"][0].as_array().unwrap().len(), HYENA_WIDTH);
        }
    }
}

#[test]
fn hyena_policy_can_decline_a_free_step_without_changing_old_games() {
    let (config, mut board) = hyena_raid();
    board.units[0].hp = 0;
    let new_session = || RaidAttackSession::from_config(config.clone());
    let policy = |value| {
        let mut w = [0.; HYENA_WIDTH];
        w[2] = value;
        serde_json::to_vec(&json!({"format":"warzone-hyena-v1","weights":w})).unwrap()
    };
    assert!(new_session().with_hyena_policy(&policy(17.)).is_err());
    let session = new_session().with_hyena_policy(&policy(2.)).unwrap();
    let mut legacy = board.clone();
    legacy.maneuver_after_shot = false;
    legacy.units[2].hp = 1;
    assert!(legacy.player_attack(&config, 1, 2).unwrap());
    assert_eq!(
        self_play_maneuver_action(&session.config, &legacy).unwrap(),
        self_play_maneuver_action(&config, &legacy).unwrap()
    );
    board.units[2].hp = 20;
    board.units[2].hp_max = 20;
    assert!(board.player_attack(&config, 1, 2).unwrap());
    assert_eq!(board.maneuvers_remaining(), 1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    assert!(matches!(
        session.maneuver(&board, deadline).unwrap(),
        crate::mission::Command::Skip
    ));
    assert!(board.skip(&config).unwrap());
    assert_eq!(board.energy, 1);
    assert_eq!(board.maneuvers_remaining(), 0);
}

#[test]
fn hyena_maneuver_in_legacy_raids_still_requires_a_kill() {
    let (config, start) = hyena_raid();
    for skills in [false, true] {
        let mut board = start.clone();
        board.vehicle_skills = skills;
        board.maneuver_after_shot = false;
        if skills {
            board.units[2].hp = 9;
        }
        assert!(self_play_apply_volley(&config, &mut board, 2).unwrap());
        assert_eq!(board.units[2].hp > 0, skills);
        assert!(board.maneuvering().is_none());
        for i in [0, 1] {
            assert_eq!(board.units[i].cell(), start.units[i].cell());
        }
    }
}

#[test]
fn afterstate_schedule_keeps_independent_reply_windows() {
    let value = include_bytes!("../../../../../server/models/siege-mini-v2/value.json");
    let checkpoint = || LabSelfPlayValue::from_bytes(value).unwrap();
    let mut model = RaidSiegeModel::from_checkpoints(
        value,
        include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
    )
    .unwrap();
    assert!(model.lab_afterstates.is_empty());
    assert!(model.add_lab_afterstate_reply(0, checkpoint(), 0.).is_err());
    assert!(
        model
            .add_lab_afterstate_reply(4, checkpoint(), f64::NAN)
            .is_err()
    );
    model
        .add_lab_afterstate_reply(6, checkpoint(), 0.025)
        .unwrap();
    model
        .add_lab_afterstate_reply(4, checkpoint(), 0.1)
        .unwrap();
    assert!(model.add_lab_afterstate_reply(4, checkpoint(), 0.).is_err());
    assert!(model.limit_lab_afterstate_to_reply(1).is_err());
    let margin = |energy| {
        model
            .lab_afterstates
            .iter()
            .find(|step| step.active(energy))
            .map(|step| step.margin)
    };
    assert_eq!(margin(4), Some(0.1));
    assert_eq!(margin(5), None);
    assert_eq!(margin(6), Some(0.025));
    model.use_lab_afterstate(checkpoint(), 0.).unwrap();
    assert!(model.add_lab_afterstate_reply(4, checkpoint(), 0.).is_err());
    model.limit_lab_afterstate_to_reply(6).unwrap();
    assert_eq!(model.lab_afterstates.len(), 1);
    assert!(!model.lab_afterstates[0].active(4));
    assert!(model.lab_afterstates[0].active(6));
}

#[test]
fn history_v2_distinguishes_commands_despite_identical_support_damage() {
    let (_, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 7, 3, 5, 2, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        troop("second guard", false, [26, 26], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let local = |action| history_afterstate::local_inputs(&board, action);
    let first = local(SelfPlayAction::Shot {
        actor: 1,
        target: 0,
    });
    let second = local(SelfPlayAction::Shot {
        actor: 2,
        target: 0,
    });
    assert_eq!(first.len(), 56);
    assert_eq!(first[1], 1.);
    assert_ne!(first[4], second[4]);
    assert_eq!(&first[16..28], &second[16..28]);
    assert_eq!(first[37], 8. / 7.);
    assert_eq!(first[38], 1.);
    assert!(first[40] > 0.);
    assert_eq!(first[41], 0.);
    let north = local(SelfPlayAction::Move {
        actor: 1,
        cell: [25, 24],
    });
    let south = local(SelfPlayAction::Move {
        actor: 1,
        cell: [25, 26],
    });
    assert_eq!(north[31], -1. / 8.);
    assert_eq!(south[31], 1. / 8.);
    assert_ne!(north[52], south[52]);
    assert_eq!(local(SelfPlayAction::Hold).iter().sum::<f64>(), 1.);
}

#[test]
fn history_afterstate_uses_the_captured_prefix_and_updates_the_chosen_course() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let model = || {
        RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap()
    };
    let play = |model: RaidSiegeModel| {
        let model = std::sync::Arc::new(model);
        let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
        let mut position = board.clone();
        let first = native
            .turn(&mut position, |c, b| b.skip(c))
            .unwrap()
            .unwrap();
        native.capture_root().unwrap();
        native
            .config
            .raid_siege
            .as_mut()
            .unwrap()
            .capture_afterstates = true;
        let second = native
            .turn(&mut position, |c, b| b.skip(c))
            .unwrap()
            .unwrap();
        (first, second, native.memory().unwrap(), position)
    };

    let mut capture = model();
    capture.record_lab_pressure_history();
    let (first, second, _, after) = play(capture);
    let sample = second.pressure_sample.unwrap();
    let tail = &sample.features[RAID_COURSE_FEATURES..];
    assert_eq!(tail.len(), 16);
    // Each idle order contributes 0.1. The first order still carries weight 0.6.
    assert!((tail[4] - 0.16).abs() < 1e-12);
    let stock = raid_afterstate_inputs(&config, &after, &model().value);
    assert_eq!(stock.len(), 135);
    let offers = second.root.unwrap().afterstate_offers;
    let (course, alternative, features, _) = offers
        .iter()
        .find(|(_, action, x, stars)| {
            Some(*action) != second.action && stars.is_none() && *x != stock
        })
        .expect("fixture needs a different nonterminal afterstate");
    let index = (0..stock.len())
        .max_by(|&a, &b| {
            (stock[a] - features[a])
                .abs()
                .total_cmp(&(stock[b] - features[b]).abs())
        })
        .unwrap();
    let mut center = vec![0.; 151];
    let mut scale = vec![1.; 151];
    let mut weights = vec![0.; 151];
    center[index] = stock[index];
    scale[index] = (stock[index] - features[index]).abs();
    weights[index] = (stock[index] - features[index]).signum();
    // Only the accumulated second-turn history opens this ReLU.
    center[139] = 0.16;
    weights[139] = 100.;
    let checkpoint = serde_json::to_vec(&json!({
        "format": "warzone-history-value-v1", "center": center, "scale": scale,
        "hidden": {"weights": [weights], "bias": [1.]},
        "weights": [[0.], [0.], [0.], [1.]], "bias": [0., 0., 0., 0.],
    }))
    .unwrap();
    let mut tested = model();
    assert!(
        tested
            .use_lab_history_afterstate(&checkpoint, 0, 0.)
            .is_err()
    );
    assert!(
        tested
            .use_lab_history_afterstate(&checkpoint, 2, f64::NAN)
            .is_err()
    );
    tested
        .use_lab_history_afterstate(&checkpoint, 2, 0.01)
        .unwrap();
    assert!(
        tested
            .use_lab_history_afterstate(&checkpoint, 4, 0.)
            .is_err()
    );
    let (a, b, memory, _) = play(tested);
    assert_eq!(a.action, first.action);
    assert_eq!(b.action, Some(*alternative));
    assert_eq!(memory.course, Some(*course));
    let mut observed = Vec::new();
    memory.lab_visible_pressure.unwrap().extend(&mut observed);
    assert_eq!(observed, tail);

    let mut gated = model();
    gated
        .use_lab_history_afterstate(&checkpoint, 2, 3.)
        .unwrap();
    assert_eq!(play(gated).1.action, second.action);

    // A veto must restore the stock course and leave the change available.
    // A frozen fallback can itself be a replacement and must spend it.
    let policy = || {
        LabSelfPlayPolicy::from_bytes(&serde_json::to_vec(&json!({
        "format": ARCHIVED_ATTACK_POLICY, "training_battles": 1,
        "hidden": [{"weights": vec![0.; ARCHIVED_ATTACK_POLICY_INPUTS], "bias": 0., "output": 0.}],
    })).unwrap()).unwrap()
    };
    let mut neutral: Value = serde_json::from_slice(&checkpoint).unwrap();
    neutral["weights"][3][0] = json!(0.);
    let neutral = serde_json::to_vec(&neutral).unwrap();
    for fallback in [false, true] {
        let mut reviewed = model();
        assert!(
            reviewed
                .review_lab_history_choices(None, vec![policy()], 2, 0, 0.)
                .is_err()
        );
        reviewed
            .use_lab_history_window(if fallback { &neutral } else { &checkpoint }, 2, 4, 0.01)
            .unwrap();
        for (width, counter, margin) in [(0, 0, 0.), (17, 0, 0.), (1, 5, 0.), (1, 1, f64::NAN)] {
            assert!(
                reviewed
                    .review_lab_history_choices(None, vec![policy()], width, counter, margin)
                    .is_err()
            );
        }
        assert!(
            reviewed
                .review_lab_history_choices(None, vec![], 1, 0, 0.)
                .is_err()
        );
        reviewed
            .review_lab_history_choices(
                fallback.then_some(checkpoint.as_slice()),
                vec![policy(), policy()],
                2,
                2,
                2.,
            )
            .unwrap();
        if fallback {
            assert!(reviewed.limit_lab_history_review_to_ties().is_err());
        }
        reviewed.set_lab_history_win_bonus(6.).unwrap();
        let (_, reply, memory, _) = play(reviewed);
        assert_eq!(
            reply.action,
            if fallback {
                Some(*alternative)
            } else {
                second.action
            }
        );
        assert_eq!(memory.lab_history_window_used, fallback);
        if fallback {
            assert_eq!(memory.course, Some(*course));
        }
    }
    let mut tied = model();
    tied.use_lab_history_window(&neutral, 2, 4, 0.).unwrap();
    assert!(tied.limit_lab_history_review_to_ties().is_err());
    tied.review_lab_history_choices(None, vec![policy()], 2, 0, -0.01)
        .unwrap();
    assert!(tied.limit_lab_history_review_to_ties().is_err());
    tied.review_lab_history_choices(None, vec![policy()], 2, 0, 0.)
        .unwrap();
    tied.limit_lab_history_review_to_ties().unwrap();
    let (_, reply, memory, _) = play(tied);
    assert_eq!(reply.action, second.action);
    assert!(!memory.lab_history_window_used);

    // At an unreachable margin a wider shortlist changes only the exported
    // offers. The stock root and the played action must stay intact.
    for extra in [0, 1, 32] {
        let mut wider = model();
        assert!(wider.set_lab_history_extra_actions(extra).is_err());
        wider.use_lab_history_window(&checkpoint, 2, 4, 3.).unwrap();
        assert!(wider.set_lab_history_extra_actions(33).is_err());
        wider.set_lab_history_extra_actions(extra).unwrap();
        let (_, reply, memory, _) = play(wider);
        assert_eq!(reply.action, second.action);
        assert!(!memory.lab_history_window_used);
        let root = reply.root.unwrap();
        let expanded = &root.afterstate_offers;
        assert!(expanded.starts_with(&offers));
        let added = &expanded[offers.len()..];
        assert_eq!(
            added.len(),
            usize::from(extra).min(root.candidates.len() - offers.len())
        );
        for (i, (_, action, _, _)) in added.iter().enumerate() {
            assert_ne!(Some(*action), second.action);
            assert!(root.candidates.iter().any(|e| e.action == *action));
            assert!(
                expanded[..offers.len() + i]
                    .iter()
                    .all(|(_, a, _, _)| a != action)
            );
        }
    }

    // At reply one the model has no preference. The offer at reply two must
    // remain available independently on every branch, even on a cache hit.
    let mut window = model();
    window
        .use_lab_history_window(&checkpoint, 1, 4, 0.01)
        .unwrap();
    let window = std::sync::Arc::new(window);
    let shared = RaidSearchReuseScope::begin(true, false);
    let mut native = RaidNativeDefence::new(&config, Some(&window)).unwrap();
    let mut position = board.clone();
    assert_eq!(
        native
            .turn(&mut position, |c, b| b.skip(c))
            .unwrap()
            .unwrap()
            .action,
        first.action
    );
    assert!(!native.memory().unwrap().lab_history_window_used);
    let mut fork = native.clone();
    let mut branch = position.clone();
    let mut forced = native.clone();
    forced.force(second.action.unwrap(), None).unwrap();
    forced
        .turn(&mut position.clone(), |c, b| b.skip(c))
        .unwrap();
    assert!(!forced.memory().unwrap().lab_history_window_used);
    let chosen = native
        .turn(&mut position, |c, b| b.skip(c))
        .unwrap()
        .unwrap();
    assert_eq!(chosen.action, Some(*alternative));
    let state = native.memory().unwrap();
    assert!(state.lab_history_window_used);
    assert_eq!(state.course, Some(*course));
    assert!(!fork.memory().unwrap().lab_history_window_used);
    let other = fork.turn(&mut branch, |c, b| b.skip(c)).unwrap().unwrap();
    assert_eq!(other.action, chosen.action);
    assert!(shared.result()["hits"].as_u64().unwrap() > 0);

    // At the same position, a spent window must yield the stock decision.
    let mut replay = RaidNativeDefence::new(&config, Some(&window)).unwrap();
    let mut start = board.clone();
    replay.turn(&mut start, |c, b| b.skip(c)).unwrap();
    let mut spent = replay.memory().unwrap();
    spent.lab_history_window_used = true;
    replay.resume(spent).unwrap();
    assert_eq!(
        replay
            .turn(&mut start, |c, b| b.skip(c))
            .unwrap()
            .unwrap()
            .action,
        second.action
    );
    assert!(replay.memory().unwrap().lab_history_window_used);
    let fresh = RaidNativeDefence::new(&config, Some(&window)).unwrap();
    assert!(!fresh.memory().unwrap().lab_history_window_used);
    let stock = std::sync::Arc::new(model());
    let mut plain = RaidNativeDefence::new(&config, Some(&stock)).unwrap();
    plain.resume(state).unwrap();
    let expected = plain
        .turn(&mut position.clone(), |c, b| b.skip(c))
        .unwrap()
        .unwrap();
    let third = native
        .turn(&mut position, |c, b| b.skip(c))
        .unwrap()
        .unwrap();
    assert_eq!(third.action, expected.action);
    assert!(native.memory().unwrap().lab_history_window_used);

    // Keep observing visible attacks during the gap. A change at reply two
    // permits reply four, including after serializing and restoring the memory.
    let budget = |gap| {
        let mut repeated = model();
        repeated
            .use_lab_budgeted_history_window(&checkpoint, 1, 4, 0.01, 2, gap)
            .unwrap();
        std::sync::Arc::new(repeated)
    };
    let repeated = budget(2);
    let mut live = RaidNativeDefence::new(&config, Some(&repeated)).unwrap();
    let mut battle = board.clone();
    live.turn(&mut battle, |c, b| b.skip(c)).unwrap();
    let entry = live.memory().unwrap();
    let before = battle.clone();
    assert_eq!(
        live.turn(&mut battle, |c, b| b.skip(c))
            .unwrap()
            .unwrap()
            .action,
        chosen.action
    );
    let progress = live.memory().unwrap().lab_history_progress.unwrap();
    assert_eq!((progress.changes, progress.last_reply), (1, 2));
    assert_eq!(
        live.turn(&mut battle, |c, b| b.skip(c))
            .unwrap()
            .unwrap()
            .action,
        expected.action
    );
    let cooldown = live.memory().unwrap();
    let mut observed = Vec::new();
    cooldown
        .lab_visible_pressure
        .as_ref()
        .unwrap()
        .extend(&mut observed);
    assert!((observed[4] - 0.196).abs() < 1e-12);
    assert!(!repeated.lab_afterstates[0].ready(3, &cooldown));
    assert!(repeated.lab_afterstates[0].ready(4, &cooldown));

    // Replay the known profitable decision with just one remaining change.
    // A forced fork spends nothing, even when it plays the proposed action.
    let consecutive = budget(1);
    let mut remaining = RaidNativeDefence::new(&config, Some(&consecutive)).unwrap();
    remaining
        .resume(SiegeMemory {
            lab_history_progress: Some(RaidWindowProgress {
                changes: 1,
                last_reply: 1,
            }),
            ..entry
        })
        .unwrap();
    let mut forced = remaining.clone();
    forced.force(*alternative, Some(*course)).unwrap();
    forced.turn(&mut before.clone(), |c, b| b.skip(c)).unwrap();
    assert_eq!(
        forced
            .memory()
            .unwrap()
            .lab_history_progress
            .unwrap()
            .last_reply,
        1
    );
    // Unlike a forced reply, a window choice shares the live eligibility,
    // observed orders, course and remaining budget of the normal scorer.
    let mut inspected = remaining.clone();
    inspected.capture_root().unwrap();
    inspected
        .config
        .raid_siege
        .as_mut()
        .unwrap()
        .capture_afterstates = true;
    let root = inspected
        .turn(&mut before.clone(), |c, b| b.skip(c))
        .unwrap()
        .unwrap()
        .root
        .unwrap();
    let (reference, label) = root.history_reference.unwrap();
    assert_eq!(Some(reference), second.action);
    assert_eq!(root.history_inputs.as_deref(), Some(tail));
    assert!(
        root.afterstate_offers
            .iter()
            .any(|offer| offer.1 == reference)
    );
    let mut keep = remaining.clone();
    keep.apply_probe(RaidAuditProbe {
        ply: 4,
        action: reference,
        course: label,
        history_choice: true,
    })
    .unwrap();
    let kept = keep
        .turn(&mut before.clone(), |c, b| b.skip(c))
        .unwrap()
        .unwrap();
    assert_eq!(kept.action, Some(reference));
    assert_eq!(keep.memory().unwrap().course, label);
    assert_eq!(
        keep.memory()
            .unwrap()
            .lab_history_progress
            .unwrap()
            .last_reply,
        1
    );
    let probe = RaidAuditProbe {
        ply: 4,
        action: *alternative,
        course: Some(*course),
        history_choice: true,
    };
    let mut replace = remaining.clone();
    replace.apply_probe(probe).unwrap();
    let changed = replace
        .turn(&mut before.clone(), |c, b| b.skip(c))
        .unwrap()
        .unwrap();
    assert_eq!(changed.action, Some(*alternative));
    assert!(replace.memory().unwrap().lab_history_window_used);
    assert_eq!(replace.memory().unwrap().course, Some(*course));
    let mut invalid = remaining.clone();
    invalid
        .apply_probe(RaidAuditProbe {
            action: SelfPlayAction::Finish,
            ..probe
        })
        .unwrap();
    assert!(invalid.turn(&mut before.clone(), |c, b| b.skip(c)).is_err());
    replace.apply_probe(probe).unwrap();
    assert!(replace.turn(&mut before.clone(), |c, b| b.skip(c)).is_err());
    let picked = remaining
        .turn(&mut before.clone(), |c, b| b.skip(c))
        .unwrap()
        .unwrap();
    assert_eq!(picked.action, chosen.action);
    let exhausted = remaining.memory().unwrap();
    assert!(exhausted.lab_history_window_used);
    assert!(exhausted.lab_history_progress.is_none());
    assert!(!consecutive.lab_afterstates[0].ready(3, &exhausted));
    assert!(!forced.memory().unwrap().lab_history_window_used);
}

#[test]
fn raid_coverage_counts_completed_paths_and_the_strongest_sampled_reply() {
    let (_, board) = lab_fixture(vec![raid_headquarters()]);
    let edge = |visits, total| SelfPlayEdge {
        visits,
        total,
        ..SelfPlayEdge::new(SelfPlayAction::Hold, 0.)
    };
    let mut selected = edge(5, 1.);
    selected.transition = Some(SelfPlayTransition::Position(Box::new(SelfPlayChild {
        key: self_play_position(&board, SelfPlaySide::Attack),
        battle: board.into(),
        node: SelfPlayNode {
            edges: vec![edge(1, -0.5), edge(3, 2.25), edge(0, 0.)],
            ..Default::default()
        },
    })));
    assert_eq!(raid_verified_defence_value(&selected), -0.75);
    assert_eq!(raid_verified_defence_value(&edge(2, 1.)), 0.5);
    let root = SelfPlayNode {
        edges: vec![selected, edge(2, 0.)],
        ..Default::default()
    };
    let mut depths = Vec::new();
    raid_leaf_depths(&root, 1, &mut depths);
    assert_eq!(depths, [0, 3, 4]);
}

#[test]
fn archive_surrender_settles_without_garrison_action() {
    let (config, mut board) = lab_fixture(vec![
        troop("raider", true, [67, 63], 6, 3, 3, 2, 0),
        troop("guard", false, [69, 63], 8, 3, 3, 2, 0),
        raid_headquarters(),
    ]);
    assert!(
        replay_archive_attack(&config, &mut board, &crate::mission::Command::Surrender).unwrap()
    );
    assert_eq!(board.result.as_deref(), Some("lose"));
    assert_eq!(board.units[0].hp, 0);
    assert!(!board.units[0].own);
    assert_eq!(board.units[1].hp, 8);
    assert_eq!(raid_official_payout(&config, &board).unwrap().stars, 0);
}

#[test]
fn rule_proposal_uses_a_legal_garrison_attack() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [67, 63], 1, 1, 3, 2, 0),
        troop("guard", false, [69, 63], 8, 3, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    let action = SelfPlayAction::Shot {
        actor: 1,
        target: 0,
    };
    assert_eq!(
        raid_rule_nomination(&config, &board, &[(0, 1)]),
        Some(action)
    );
    assert!(
        self_play_candidates(&config, &board, SelfPlaySide::Defence)
            .iter()
            .any(|edge| edge.action == action)
    );
}

#[test]
fn learned_raid_goal_changes_after_a_target_is_destroyed() {
    let (_, mut board) = lab_fixture(vec![
        troop("raider", true, [65, 63], 8, 4, 3, 2, 0),
        troop("guard", false, [67, 63], 8, 3, 3, 2, 0),
        raid_headquarters(),
    ]);
    let width = RAID_ATTACK_GOAL_FEATURES;
    let model = LabRaidGoalModel(RaidDefenceNetwork {
        center: vec![0.; width],
        scale: vec![1.; width],
        mask: vec![false; width],
        layers: vec![RaidDefenceLayer {
            weights: vec![vec![0.; width]; 4],
            bias: vec![0., 0., 1., 2.],
        }],
    });
    let mut goal = RaidLearnedGoal::default();
    assert!(matches!(
        goal.strategy(&board, &model),
        RaidAttackStrategy::Headquarters
    ));
    goal.observe(SelfPlayAction::Shot {
        actor: 0,
        target: 2,
    });
    assert!(matches!(
        goal.strategy(&board, &model),
        RaidAttackStrategy::Headquarters
    ));
    board.units[2].hp = 0;
    assert!(matches!(
        goal.strategy(&board, &model),
        RaidAttackStrategy::Garrison
    ));
}

#[test]
fn raid_trajectory_counts_raiders_after_their_ownership_flag_is_cleared() {
    let mut raider = troop("raider", true, [25, 25], 10, 4, 4, 2, 0);
    raider.profile = Some("deployed".into());
    let guard = troop("guard", false, [30, 25], 10, 4, 4, 2, 0);
    let (_, mut battle) = lab_fixture(vec![raider, guard, raid_headquarters()]);
    assert_eq!(&RaidTrajectorySample::progress(&battle)[2..], &[0., 0.]);
    battle.units[0].own = false;
    battle.units[0].hp = 0;
    assert_eq!(&RaidTrajectorySample::progress(&battle)[2..], &[1., 0.]);
}

#[test]
fn raid_relations_preserve_the_target_and_native_support_damage() {
    let (mut config, board) = lab_fixture(vec![
        troop("target", true, [45, 50], 7, 4, 4, 2, 0),
        troop("other", true, [44, 49], 5, 6, 6, 3, 11),
        troop("actor", false, [46, 50], 8, 3, 3, 2, 0),
        troop("support", false, [47, 51], 8, 4, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let shot = SelfPlayAction::Shot {
        actor: 2,
        target: 0,
    };
    let mut after = board.clone();
    self_play_apply(&config, &mut after, SelfPlaySide::Defence, shot).unwrap();
    let mut fields = vec![0.; RAID_GROUNDED_WIDTH];
    raid_outcome_relations(&board, &after, shot, &mut fields);
    let relation = &fields[RAID_GROUNDED_WIDTH..];
    assert_eq!(
        relation.len(),
        RAID_RELATION_GROUPS * RAID_RELATION_SLOTS * RAID_RELATION_FIELDS
    );
    assert_eq!(&relation[..2], &[1., 1.]);
    assert_eq!(&relation[7..9], &[7. / 16., 0.]);
    assert_eq!(relation[RAID_RELATION_FIELDS + 8], 5. / 16.);
    assert_eq!(relation[2 * RAID_RELATION_FIELDS], 0.);

    let model = LabRaidOutcomeModel {
        format: "warzone-raid-outcome-proposal-v3".into(),
        hidden: Vec::new(),
        output_bias: vec![0.; 4],
        relations: (0..RAID_RELATION_CHANNELS)
            .map(|_| RaidRelationNeuron {
                weights: std::array::from_fn(|i| f64::from(i == 8)),
                bias: 0.,
            })
            .collect(),
    };
    let encoded = model.representation(&fields).into_owned();
    assert_eq!(encoded.len(), RAID_GROUNDED_WIDTH + RAID_RELATION_WIDTH);
    assert_eq!(encoded[RAID_GROUNDED_WIDTH], 5. / 16.);
    assert_eq!(
        encoded[RAID_GROUNDED_WIDTH + RAID_RELATION_CHANNELS],
        5. / 32.
    );
    for i in RAID_GROUNDED_WIDTH..RAID_GROUNDED_WIDTH + RAID_RELATION_FIELDS {
        fields.swap(i, i + RAID_RELATION_FIELDS);
    }
    assert_eq!(model.representation(&fields).as_ref(), encoded);
}

#[test]
fn raid_tactical_window_uses_a_legal_volley_instead_of_giving_away_a_guard() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [45, 50], 7, 8, 6, 2, 0),
        troop("waiting raider", true, [60, 60], 8, 2, 2, 2, 0),
        troop("guard", false, [50, 50], 10, 2, 2, 2, 0),
        troop("threatened shooter", false, [43, 50], 5, 4, 3, 2, 0),
        troop("support", false, [43, 51], 10, 3, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let edges = self_play_candidates(&config, &board, SelfPlaySide::Defence);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let selected = raid_tactical_window(&config, &board, &edges, hold)
        .unwrap()
        .unwrap();
    assert!(matches!(
        edges[selected].action,
        SelfPlayAction::Shot { target: 0, .. }
    ));
    assert!(
        raid_tactical_window(&config, &board, &edges, selected)
            .unwrap()
            .is_none()
    );
    assert!(
        raid_late_teacher_options(&config, &board, &edges, hold)
            .unwrap()
            .contains(&selected)
    );
}

#[test]
fn wide_raid_teacher_compares_a_withdrawal_and_counterfire() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [45, 50], 7, 8, 6, 2, 0),
        troop("waiting raider", true, [60, 60], 8, 2, 2, 2, 0),
        troop("threatened guard", false, [40, 50], 5, 4, 5, 2, 0),
        troop("support", false, [43, 51], 10, 3, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let side = SelfPlaySide::Defence;
    let edges = self_play_candidates(&config, &board, side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let game = RaidGame {
        board,
        side,
        plies: 7,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let options = raid_wide_teacher_options(&config, &game, &edges, [hold, hold], None).unwrap();
    assert!(
        options
            .iter()
            .any(|&i| matches!(edges[i].action, SelfPlayAction::Move { actor: 2, .. }))
    );
    assert!(
        options
            .iter()
            .any(|&i| matches!(edges[i].action, SelfPlayAction::Shot { target: 0, .. }))
    );
    assert!(!options.contains(&hold));
    assert_eq!(options.iter().collect::<BTreeSet<_>>().len(), options.len());
    assert!(options.len() <= 5);
}

#[test]
fn native_tactical_offers_preserve_the_siege_anchor_after_headquarters_loss() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 0;
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [45, 50], 7, 8, 6, 2, 0),
        troop("waiting raider", true, [60, 60], 8, 2, 2, 2, 0),
        troop("threatened guard", false, [40, 50], 5, 4, 5, 2, 0),
        troop("support", false, [43, 51], 10, 3, 3, 2, 0),
        headquarters,
        building("depot", [75, 66], 2, 2),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let game = RaidGame {
        board,
        side: SelfPlaySide::Defence,
        plies: 7,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let edges = self_play_candidates(&config, &game.board, game.side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let model = LabRaidOutcomeModel {
        format: "warzone-raid-plan-policy-v1".into(),
        hidden: Vec::new(),
        output_bias: vec![0.],
        relations: Vec::new(),
    };
    let mut course = None;
    let selected =
        raid_plan_policy_choice(&config, &game, &edges, hold, &mut course, &model).unwrap();
    let offers = raid_override_offers(
        &config,
        &game,
        &edges,
        hold,
        None,
        &model,
        RaidOverrideScope::Tactical,
    )
    .unwrap()
    .unwrap();
    assert_eq!(offers.anchor, (course.unwrap(), selected));
    assert!(
        offers
            .alternatives
            .iter()
            .any(|&((_, i), _)| matches!(edges[i].action, SelfPlayAction::Shot { target: 0, .. }))
    );
    assert!(
        offers
            .alternatives
            .iter()
            .all(|&((_, i), ref features)| i != selected
                && features.len() == 2 * RAID_PLAN_POLICY_FIELDS)
    );
    assert!(
        raid_override_offers(
            &config,
            &game,
            &edges,
            hold,
            None,
            &model,
            RaidOverrideScope::Shortlist
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn attack_focus_changes_target_odds_without_changing_the_move_priors() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [45, 50], 7, 4, 5, 2, 0),
        troop("guard", false, [47, 50], 8, 3, 5, 2, 0),
        building("depot", [46, 52], 2, 2),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    let mut edges = self_play_candidates(&config, &board, SelfPlaySide::Attack);
    for edge in &mut edges {
        edge.prior = 1.;
    }

    let mut history = RaidAttackHistory::default();
    for target in [0, 1, 0, 1, 1, 1, 1] {
        history.observe(target);
    }
    let history = history.features().unwrap();
    assert_eq!(history, [1., 1., 5. / 6., 5. / 7., 7. / 20.]);
    let focus = LabRaidAttackFocus {
        format: "warzone-raid-attack-focus-v1".into(),
        board: RaidAttackFocusLogit {
            coefficients: vec![0.; 18],
            intercept: 0.,
        },
        extended: RaidAttackFocusLogit {
            coefficients: (0..23)
                .map(|i| if i == 18 { 3_f64.ln() } else { 0. })
                .collect(),
            intercept: 0.,
        },
    };
    let totals = |edges: &[SelfPlayEdge]| {
        let mut result = [0.; 3];
        for edge in edges {
            result[raid_attack_target_type(&board, edge.action).unwrap_or(2)] += edge.prior;
        }
        result
    };
    let before = totals(&edges);
    assert!(before.iter().all(|p| *p > 0.));
    focus.reweight(&board, &mut edges, history);
    let after = totals(&edges);
    assert_eq!(before[2], after[2]);
    assert!((before[0] + before[1] - after[0] - after[1]).abs() < 1e-10);
    assert!((after[1] / after[0] - 3. * before[1] / before[0]).abs() < 1e-10);
}

#[test]
fn raid_plan_policy_scores_a_unique_shortlist_of_legal_actions() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [45, 50], 7, 4, 6, 2, 0),
        troop("second raider", true, [54, 51], 8, 2, 2, 2, 0),
        troop("guard", false, [46, 50], 5, 4, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let game = RaidGame {
        board,
        side: SelfPlaySide::Defence,
        plies: 5,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let edges = self_play_candidates(&config, &game.board, game.side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let offered = raid_plan_policy_inputs(&config, &game, &edges, hold, None, false).unwrap();
    assert!(offered.len() > 1);
    assert_eq!(offered[0].1, hold);
    assert_eq!(
        offered
            .iter()
            .map(|(_, i, _)| i)
            .collect::<BTreeSet<_>>()
            .len(),
        offered.len()
    );
    for (_, index, inputs) in &offered {
        assert_eq!(inputs.len(), RAID_PLAN_POLICY_FIELDS);
        assert_eq!(
            inputs[RAID_PLAN_POLICY_FIELDS - 2],
            f32::from(*index == hold)
        );
        let mut branch = game.clone();
        branch.apply(&config, edges[*index].action).unwrap();
    }

    let model = LabRaidOutcomeModel {
        format: "warzone-raid-plan-policy-v1".into(),
        hidden: vec![RaidOutcomeNeuron {
            weights: (0..RAID_PLAN_POLICY_FIELDS)
                .map(|i| f64::from(i + 2 == RAID_PLAN_POLICY_FIELDS))
                .collect(),
            bias: 0.,
            output: vec![1.],
        }],
        output_bias: vec![0.],
        relations: Vec::new(),
    };
    let mut retained = None;
    let selected =
        raid_plan_policy_choice(&config, &game, &edges, hold, &mut retained, &model).unwrap();
    assert_eq!(selected, hold);
    assert!(retained == Some(DefenceCourse::Tactical));
}

#[test]
fn headquarters_shortlist_can_offer_a_legal_move_against_an_existing_shooter() {
    let raider = troop("raider", true, [65, 60], 10, 3, 6, 2, 0);
    let guard = troop("guard", false, [60, 64], 11, 5, 4, 2, 0);
    let mut hq = building("headquarters", [60, 60], 1, 1);
    hq.id = 1000;
    let (mut config, board) = lab_fixture(vec![raider, guard, hq]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    let action = SelfPlayAction::Move {
        actor: 1,
        cell: [62, 62],
    };
    let edge = self_play_candidates(&config, &board, SelfPlaySide::Defence)
        .into_iter()
        .find(|edge| edge.action == action)
        .expect("intercept must be legal");
    let edges = [edge];
    assert!(raid_perimeter_move(&config, &board, &board.units[2], &edges, &[], false).is_none());
    assert!(matches!(
        raid_perimeter_move(&config, &board, &board.units[2], &edges, &[], true),
        Some((DefenceCourse::Intercept(0), 0))
    ));
}

#[test]
fn raid_teacher_reuses_only_the_same_legal_first_contact() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [45, 50], 7, 8, 6, 2, 0),
        troop("guard", false, [46, 50], 5, 4, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let game = RaidGame {
        board,
        side: SelfPlaySide::Defence,
        plies: 5,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let edges = self_play_candidates(&config, &game.board, game.side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let shot = edges
        .iter()
        .position(|edge| matches!(edge.action, SelfPlayAction::Shot { target: 0, .. }))
        .unwrap();
    let terms = game.board.pvp_honor_terms(&config).unwrap();
    let branch = |index: usize, stars: [u32; 2]| RaidMatchedBranch {
        action: edges[index].action,
        features: raid_outcome_features(
            &config,
            &game,
            &edges[index],
            RaidOutcomeFeatures::Relational,
        )
        .unwrap(),
        payouts: stars
            .map(|stars| RaidPayout {
                stars,
                honor: terms[stars as usize],
            })
            .to_vec(),
    };
    let mut fork = RaidMatchedFork {
        ply: 6,
        selected: Some(edges[shot].action),
        branches: vec![branch(hold, [2, 2]), branch(shot, [1, 2])],
    };
    let mut stats = RaidContinuationStats::default();
    assert_eq!(
        raid_reuse_contact_anchor(
            &config,
            &game,
            &edges,
            [hold, shot].into_iter(),
            &fork,
            Some(0),
            &mut stats
        )
        .unwrap(),
        shot,
    );
    assert_eq!(stats.matched_honor, Some(terms[1]));
    assert_eq!(stats.rollouts, 0);
    assert!(stats.cached_anchor);

    fork.branches[1].features[0] += 1.;
    assert!(
        raid_reuse_contact_anchor(
            &config,
            &game,
            &edges,
            [hold, shot].into_iter(),
            &fork,
            Some(0),
            &mut stats
        )
        .is_err()
    );
}

#[test]
fn raid_teacher_rejects_a_trade_that_fails_against_one_attacker() {
    let payouts = |honors: [i64; 3]| honors.map(|honor| RaidPayout { stars: 0, honor });
    assert_eq!(
        raid_settlement_gain(&payouts([2, 3, 4]), &payouts([-4, 3, 5]), 0, 0),
        None
    );
    assert_eq!(
        raid_settlement_gain(&payouts([2, 3, 4]), &payouts([-4, 3, 4]), 0, 0),
        Some(6)
    );
    assert_eq!(
        raid_settlement_gain(&payouts([2, 3, 4]), &payouts([-4, 3, 5]), 2, 0),
        None
    );
    assert_eq!(
        raid_settlement_gain(&payouts([2, 3, 4]), &payouts([-4, 2, 3]), 2, 0),
        Some(6)
    );
    assert_eq!(
        raid_settlement_gain(&payouts([2, 3, 4]), &payouts([2, 2, 3]), 2, 0),
        Some(0)
    );
    assert_eq!(
        raid_settlement_gain(&payouts([2, 3, 4]), &payouts([-4, 3, 1]), 1, 2),
        None
    );
    assert_eq!(
        raid_settlement_gain(&payouts([2, 3, 4]), &payouts([-4, 2, 3]), 1, 2),
        Some(7)
    );
}

#[test]
fn trained_opening_override_uses_only_the_first_offered_turn() {
    let scope: RaidOverrideScope = serde_json::from_str("\"precontact_plans\"").unwrap();
    assert_eq!(scope, RaidOverrideScope::PrecontactPlans);
    assert!(scope.single_review());
    assert!(RaidOverrideScope::PrecontactRouteContext.single_review());
    assert!(RaidOverrideScope::Tactical.single_review());
    assert!(!RaidOverrideScope::Shortlist.single_review());
}

#[test]
fn guarded_raid_move_accounts_for_a_second_lethal_attacker() {
    let (mut config, board) = lab_fixture(vec![
        troop("first raider", true, [45, 50], 8, 7, 5, 2, 0),
        troop("second raider", true, [40, 55], 8, 7, 4, 2, 0),
        troop("exposed guard", false, [40, 50], 5, 2, 2, 2, 0),
        troop("reserve", false, [70, 70], 8, 2, 2, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let hold = SelfPlayAction::Hold;
    let exposed = SelfPlayAction::Move {
        actor: 2,
        cell: [40, 51],
    };

    assert_eq!(
        raid_immediate_guard_loss(&config, &board, hold).unwrap(),
        raid_immediate_guard_loss(&config, &board, exposed).unwrap(),
    );
    assert!(raid_uncompensated_guard_loss(&config, &board, hold, exposed, 2).unwrap());
    assert!(!raid_uncompensated_guard_loss(&config, &board, exposed, hold, 2).unwrap());
}

#[test]
fn paid_attack_continuation_checks_legal_building_fire_and_counterattack() {
    let mut factory = building("factory", [27, 24], 1, 1);
    factory.hp = 5;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        factory,
        troop("guard", false, [33, 25], 10, 9, 3, 5, 0),
        building("barracks", [45, 45], 2, 2),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().headquarters_destroyed = true;
    assert!(board.pvp_can_finish());
    let mut game = RaidGame {
        board,
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let shot = SelfPlayAction::Shot {
        actor: 0,
        target: 1,
    };
    let edges = [SelfPlayAction::Finish, shot].map(|action| SelfPlayEdge::new(action, 0.));
    let pursuit = raid_paid_attack_continuation(&config, &game, &edges)
        .unwrap()
        .unwrap();
    assert_eq!(edges[pursuit.edge].action, shot);

    game.board.units[2].x = 28.;
    assert!(
        raid_paid_attack_continuation(&config, &game, &edges)
            .unwrap()
            .is_none()
    );
}

#[test]
fn volley_shortlist_keeps_distinct_targets_and_exposes_a_divergent_reply() {
    let unchanged = |stars| [[stars, 2, 8, 0, -20]; 2];
    let ranks = [
        (unchanged(3), [3, 4]),
        (unchanged(3), [3, 19]),
        (unchanged(3), [3, 34]),
        (unchanged(2), [24, 21]),
        (unchanged(2), [30, 21]),
        (unchanged(2), [32, 21]),
        ([[0, 0, 2, -2, -22], [1, 1, 8, 0, -19]], [37, 21]),
    ];
    let selected = raid_volley_shortlist(&ranks);
    assert!(selected.contains(&0));
    assert!(!selected.contains(&1));
    assert!(!selected.contains(&2));
    assert!(selected.contains(&3));
    assert!(selected.contains(&6));
}

#[test]
fn pvp_grouped_volleys_preserve_the_native_turn() {
    let (config, board) = lab_fixture(vec![
        troop("left", true, [28, 27], 8, 3, 4, 2, 0),
        troop("right", true, [28, 29], 8, 3, 4, 2, 0),
        building("factory", [30, 28], 1, 1),
        troop("guard", false, [32, 27], 10, 5, 4, 3, 0),
        building("barracks", [45, 45], 1, 1),
    ]);
    let native = RaidNativeDefence::new(&config, None).unwrap();
    for hp in [5, 15] {
        let mut left = board.clone();
        left.units[2].hp = hp;
        let mut right = left.clone();
        assert!(left.player_attack(&native.config, 0, 2).unwrap());
        assert!(right.player_attack(&native.config, 1, 2).unwrap());
        assert_eq!(
            serde_json::to_value(left).unwrap(),
            serde_json::to_value(right).unwrap()
        );
    }

    let shots = [0, 1].map(|actor| SelfPlayAction::Shot { actor, target: 2 });
    let charge = SelfPlayAction::Charge {
        actor: 3,
        target: 2,
        cell: [29, 28],
    };
    let candidates = [shots[0], shots[1], charge, SelfPlayAction::Hold];
    let edges: Vec<_> = candidates
        .into_iter()
        .zip([0.4, 0.2, 0.3, 0.1])
        .map(|(action, prior)| {
            let mut edge = SelfPlayEdge::new(action, 0.);
            edge.prior = prior;
            edge
        })
        .collect();
    for (mode, expected) in [
        (RaidVolleyPrior::Mean, 3. / 7.),
        (RaidVolleyPrior::Sum, 0.6),
    ] {
        let mut edges = edges.clone();
        assert_eq!(raid_merge_stationary_volleys(&board, &mut edges, mode), 1);
        assert_eq!(
            edges.iter().map(|edge| edge.action).collect::<Vec<_>>(),
            [shots[0], charge, SelfPlayAction::Hold]
        );
        assert!((edges[0].prior - expected).abs() < 1e-12);
    }
}

#[test]
fn native_settlement_search_proves_a_larger_payout_with_complete_turns() {
    let mut factory = building("factory", [27, 24], 1, 1);
    factory.hp = 5;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        factory,
        building("barracks", [45, 45], 2, 2),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let game = RaidGame {
        board,
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let defender = RaidNativeDefence::new(&config, None).unwrap();
    assert_eq!(
        raid_available_payout(&config, &game.board, game.side)
            .unwrap()
            .stars,
        1
    );
    assert!(
        raid_search_native_settlement(&config, &game, &defender, 3)
            .unwrap()
            .is_none()
    );
    let witness = raid_search_native_settlement(&config, &game, &defender, 12)
        .unwrap()
        .unwrap();
    assert_eq!(witness.attacks.last(), Some(&SelfPlayAction::Finish));
    assert_eq!(
        raid_official_payout(&config, &witness.game.board)
            .unwrap()
            .stars,
        2
    );
}

#[test]
fn attack_payout_search_can_prove_the_first_star_before_finish_is_legal() {
    let mut headquarters = building("headquarters", [27, 24], 1, 1);
    headquarters.id = 1000;
    headquarters.hp = 5;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        headquarters,
        building("barracks", [65, 65], 2, 2),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let floor = board.pvp_honor_terms(&config).unwrap()[0];
    board.pvp.as_mut().unwrap().destruction_percent = Some(100);
    let game = RaidGame {
        board,
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let defender = RaidNativeDefence::new(&config, None).unwrap();
    assert!(raid_available_payout(&config, &game.board, game.side).is_none());
    let witness = raid_search_attack_payout(&config, &game, &defender, 12, floor, true)
        .unwrap()
        .unwrap();
    assert_eq!(witness.attacks.last(), Some(&SelfPlayAction::Finish));
    let mut replay = RaidSettlementLine {
        game,
        defender,
        attacks: Vec::new(),
    };
    for action in witness.attacks {
        replay.play(action).unwrap();
    }
    let payout = raid_official_payout(&config, &replay.game.board).unwrap();
    assert_eq!(payout.stars, 1);
    assert!(payout.honor > floor);
    assert_eq!(replay.game.plies, witness.game.plies);
}

#[test]
fn raid_attack_strategies_follow_distinct_legal_routes_before_contact() {
    let mut headquarters = building("headquarters", [42, 30], 2, 2);
    headquarters.id = 1000;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [30, 30], 12, 4, 4, 3, 0),
        headquarters,
        building("factory", [30, 42], 2, 2),
        troop("guard", false, [20, 30], 5, 1, 2, 2, 0),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    let edges = self_play_action_candidates(&config, &board, SelfPlaySide::Attack, true);
    let baseline = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let mut directions = BTreeSet::new();
    for (strategy, target) in RaidAttackStrategy::ALL.into_iter().zip([1, 2, 3]) {
        let mut memory = RaidAttackPlan::default();
        let option = strategy
            .choose(&config, &board, &edges, baseline, &mut memory, false)
            .unwrap();
        assert_eq!(option.target, Some(target), "{}", strategy.label());
        let SelfPlayAction::Move { actor: 0, cell } = edges[option.edge].action else {
            panic!(
                "{} should take a legal step toward the chosen objective",
                strategy.label()
            );
        };
        assert!(directions.insert(cell));
    }
    let game = RaidGame {
        board: board.clone(),
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let candidates = raid_strategic_reply_candidates(&config, &game, &edges, baseline).unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|&(_, target)| target.unwrap())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([1, 2, 3])
    );
    assert!(candidates
        .iter()
        .all(|&(i, _)| matches!(edges[i].action, SelfPlayAction::Move { cell, .. } if directions.contains(&cell))));
    board.units[3].hp = 0;
    assert!(matches!(
        RaidAttackStrategy::Garrison.objective(&board, board.pvp_score().unwrap()),
        RaidAttackStrategy::Headquarters
    ));
}

#[test]
fn moving_a_guard_can_open_a_building_attack_without_a_legal_counter() {
    let mut headquarters = building("headquarters", [48, 45], 1, 1);
    headquarters.id = 1000;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [27, 25], 4, 3, 3, 2, 0),
        troop("guard", false, [25, 25], 6, 5, 3, 3, 0),
        building("factory", [29, 25], 1, 1),
        building("barracks", [45, 45], 1, 1),
        building("supply", [46, 45], 1, 1),
        headquarters,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    let hold = SelfPlayAction::Hold;
    let move_guard = SelfPlayAction::Move {
        actor: 1,
        cell: [22, 25],
    };

    let all = RaidBuildingGuardScope::All;
    let objectives = RaidBuildingGuardScope::Objectives;
    assert!(raid_opens_unanswered_building_attack(&config, &board, hold, move_guard, all).unwrap());
    assert!(
        !raid_opens_unanswered_building_attack(&config, &board, move_guard, hold, all).unwrap()
    );
    assert!(
        !raid_opens_unanswered_building_attack(&config, &board, hold, move_guard, objectives)
            .unwrap()
    );
    board.units[3].hp = 0;
    assert!(
        raid_opens_unanswered_building_attack(&config, &board, hold, move_guard, objectives)
            .unwrap()
    );
    board.units[3].hp = board.units[3].hp_max;
    let headquarters = board.index("headquarters").unwrap();
    [board.units[2].x, board.units[2].y] = [48., 45.];
    [board.units[headquarters].x, board.units[headquarters].y] = [29., 25.];
    assert!(
        raid_opens_unanswered_building_attack(&config, &board, hold, move_guard, objectives)
            .unwrap()
    );
}

#[test]
fn archived_attack_policy_distinguishes_cash_out_from_waiting() {
    let (_, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 10, 4, 4, 2, 0),
        building("factory", [35, 35], 1, 1),
    ]);
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
    assert!(battle.pvp_can_finish());
    let board = SelfPlayPolicyPosition::new(&battle, SelfPlaySide::Attack);
    let context = ArchivedAttackContext::new(&board);
    let wait = context.features(&board, SelfPlayAction::Hold);
    let finish = context.features(&board, SelfPlayAction::Finish);
    assert_eq!(
        &wait[..ENTITY_POLICY_INPUTS],
        &finish[..ENTITY_POLICY_INPUTS]
    );
    assert_eq!(
        &wait[ENTITY_POLICY_INPUTS + 5..ENTITY_POLICY_INPUTS + 7],
        &[0., 1.]
    );
    assert_eq!(
        &finish[ENTITY_POLICY_INPUTS + 5..ENTITY_POLICY_INPUTS + 7],
        &[1., 1.]
    );
}

#[test]
fn archived_attack_reuses_only_position_and_actor_features() {
    let (_, battle) = lab_fixture(vec![
        troop("tank", true, [48, 48], 14, 3, 5, 2, 0),
        troop("raider", true, [30, 30], 6, 2, 1, 3, 0),
        troop("east", false, [50, 48], 11, 3, 3, 1, 0),
        troop("south", false, [48, 50], 12, 3, 3, 1, 0),
        troop("north", false, [48, 46], 13, 3, 3, 1, 0),
        troop("west", false, [46, 48], 14, 3, 3, 1, 0),
        building("factory", [53, 49], 3, 2),
        raid_headquarters(),
    ]);
    let position = SelfPlayPolicyPosition::new(&battle, SelfPlaySide::Attack);
    let context = ArchivedAttackContext::new(&position);
    let targets: Vec<_> = battle
        .units
        .iter()
        .filter(|u| u.hp > 0 && !u.damaged && u.player_target() && crate::pvp::eligible(u))
        .collect();
    assert!(!targets.is_empty());
    for (actor, cell) in [(0, [48, 48]), (1, [31, 31]), (0, [47, 48]), (1, [29, 29])] {
        let row = context.features(&position, SelfPlayAction::Move { actor, cell });
        let mut sorted: Vec<_> = position
            .enemies
            .iter()
            .map(|&i| {
                let unit = &battle.units[i];
                let [x, y] = unit.cell();
                (unit.distance_from(cell), x - cell[0], y - cell[1], i)
            })
            .collect();
        assert!(sorted.len() > ENTITY_SLOTS);
        sorted.sort_unstable();
        for (slot, &(_, _, _, i)) in sorted.iter().take(ENTITY_SLOTS).enumerate() {
            let base = SELF_PLAY_POLICY_INPUTS + (ENTITY_SLOTS + slot) * ENTITY_FIELDS;
            assert_eq!(row[base + 4], battle.units[i].hp as f32 / 16.);
        }
        let unit = &battle.units[actor];
        let gap = |p| {
            targets
                .iter()
                .map(|t| (t.distance_from(p) - unit.range()).clamp(0, 24))
                .min()
                .unwrap() as f32
                / 24.
        };
        let count = targets
            .iter()
            .filter(|t| t.distance_from(cell) <= unit.range())
            .count();
        assert_eq!(
            &row[ENTITY_POLICY_INPUTS + 8..ENTITY_POLICY_INPUTS + 11],
            &[gap(unit.cell()), gap(cell), count.min(12) as f32 / 12.]
        );
    }
}

#[test]
fn packed_policy_matches_scalar_bits_including_partial_blocks() {
    let mut state = 0x232u32;
    let mut sample = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state as i32 as f32) / 1357911133.
    };
    for width in [
        28,
        SELF_PLAY_POLICY_INPUTS,
        ROUTE_POLICY_INPUTS,
        SELF_PLAY_POLICY_INPUTS + BLOCKADE_FIELDS,
        ENTITY_POLICY_INPUTS,
        ENTITY_FINISH_INPUTS,
        ENTITY_CONTEXT_INPUTS,
        REPLY_POLICY_INPUTS,
        COVERAGE_POLICY_INPUTS,
        ARCHIVED_ATTACK_POLICY_INPUTS,
        SPATIAL_POLICY_INPUTS,
    ] {
        let rows: Vec<_> = (0..128)
            .map(|_| SelfPlayPolicyNeuron {
                weights: (0..width).map(|_| sample()).collect(),
                bias: sample(),
                output: sample(),
            })
            .collect();
        for count in [1, 15, 16, 17, 63, 64, 127, 128] {
            let neurons = &rows[..count];
            let layer = PolicyLayer::try_from(neurons.to_vec()).unwrap();
            for _ in 0..4 {
                let features: Vec<_> = (0..width).map(|_| sample()).collect();
                assert_eq!(
                    layer.logit(&features).to_bits(),
                    self_play_logit(neurons, &features).to_bits(),
                    "width {width}, count {count}"
                );
            }
        }
    }
}

#[test]
fn packed_policy_rejects_malformed_checkpoints_before_inference() {
    let row = || json!({"weights": vec![0.; SELF_PLAY_POLICY_INPUTS], "bias": 0., "output": 1.});
    let load = |rows: Vec<Value>| {
        LabSelfPlayPolicy::from_bytes(
            &serde_json::to_vec(&json!({
                "format": "warzone-self-play-policy-v2", "training_battles": 1, "hidden": rows
            }))
            .unwrap(),
        )
    };
    assert!(load(vec![row(); 128]).is_ok());
    assert!(load(vec![row(); 129]).is_err());
    assert!(load(vec![]).is_err());
    let mut short = row();
    short["weights"].as_array_mut().unwrap().pop();
    assert!(load(vec![short.clone()]).is_err());
    assert!(load(vec![row(), short]).is_err());
    for key in ["bias", "output"] {
        let mut bad = row();
        bad[key] = json!(-101.);
        assert!(load(vec![row(), bad]).is_err());
    }
    let mut bad = row();
    bad["weights"][0] = json!(101.);
    assert!(load(vec![bad]).is_err());
}

#[test]
fn entity_policy_can_learn_finish_separately_and_preserves_a_zero_weight_upgrade() {
    let (config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        building("factory", [40, 35], 2, 2),
    ]);
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let edges = [
        SelfPlayEdge::new(SelfPlayAction::Hold, 0.),
        SelfPlayEdge::new(SelfPlayAction::Finish, 0.),
    ];
    let mut weights = vec![0.; ENTITY_POLICY_INPUTS + 1];
    let load = |weights: &[f32]| {
        LabSelfPlayPolicy::from_bytes(
            &serde_json::to_vec(&json!({
                "format": ENTITY_FINISH_POLICY, "training_battles": 1,
                "hidden": [{"weights": weights, "bias": 0., "output": 1.}]
            }))
            .unwrap(),
        )
    };
    assert!(load(&weights[..ENTITY_POLICY_INPUTS]).is_err());
    let priors = |weights: &[f32]| {
        load(weights)
            .unwrap()
            .probabilities(&config, &battle, SelfPlaySide::Attack, &edges)
    };
    assert_eq!(priors(&weights), [0.5, 0.5]);
    weights[ENTITY_POLICY_INPUTS] = 1.;
    let changed = priors(&weights);
    assert!((changed[1] / changed[0] - 1_f64.exp()).abs() < 1e-12);
}

#[test]
fn entity_context_policy_sees_remote_damage_without_changing_the_v10_prefix() {
    let (config, board) = lab_fixture(vec![
        troop("guard", false, [45, 45], 12, 4, 3, 2, 0),
        troop("near1", true, [48, 45], 6, 3, 3, 1, 0),
        troop("near2", true, [48, 46], 6, 3, 3, 1, 0),
        troop("near3", true, [48, 47], 6, 3, 3, 1, 0),
        troop("far", true, [72, 60], 10, 3, 3, 1, 0),
        raid_headquarters(),
    ]);
    let mut damaged = board.clone();
    damaged.units[4].hp = 2;
    let side = SelfPlaySide::Defence;
    let action = SelfPlayAction::Move {
        actor: 0,
        cell: [46, 45],
    };
    let edges = [
        SelfPlayEdge::new(action, 0.),
        SelfPlayEdge::new(SelfPlayAction::Hold, 0.),
    ];
    let inputs = |b: &Battle, format| {
        let position = SelfPlayPolicyPosition::new(b, side);
        PolicyInputContext::new(format, &config, &position).with_features(
            &position,
            action,
            <[f32]>::to_vec,
        )
    };
    let base = inputs(&board, ENTITY_FINISH_POLICY);
    let before = inputs(&board, ENTITY_CONTEXT_POLICY);
    let after = inputs(&damaged, ENTITY_CONTEXT_POLICY);
    assert_eq!(base.len(), 105);
    assert_eq!(before.len(), 113);
    assert_eq!(&before[..105], base);
    assert_eq!(&after[..105], base);
    assert_eq!(before[108] - after[108], 8. / 64.);
    let load = |format: &str, weights: &[f32]| {
        LabSelfPlayPolicy::from_bytes(
            &serde_json::to_vec(&json!({
                "format": format, "training_battles": 1,
                "hidden": [{"weights": weights, "bias": -1., "output": 1.}]
            }))
            .unwrap(),
        )
    };
    let mut w = [0.; ENTITY_CONTEXT_INPUTS];
    w[2] = 2.;
    assert!(load(ENTITY_FINISH_POLICY, &w).is_err());
    assert!(load(ENTITY_CONTEXT_POLICY, &w[..105]).is_err());
    let old = load(ENTITY_FINISH_POLICY, &w[..105]).unwrap();
    let zero = load(ENTITY_CONTEXT_POLICY, &w).unwrap();
    for b in [&board, &damaged] {
        assert_eq!(
            zero.probabilities(&config, b, side, &edges),
            old.probabilities(&config, b, side, &edges)
        );
    }
    w[108] = 1.;
    let new = load(ENTITY_CONTEXT_POLICY, &w).unwrap();
    assert!(
        new.probabilities(&config, &board, side, &edges)[0]
            > new.probabilities(&config, &damaged, side, &edges)[0]
    );
}

#[test]
fn entity_context_policy_preserves_teacher_indices_and_exports_matching_inputs() {
    let (config, board) = lab_fixture(vec![
        troop("first", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let run = |extended: bool, width: usize| {
        let mut model = RaidSiegeModel::g2_131226().unwrap();
        if extended {
            model.policy.format = ENTITY_CONTEXT_POLICY.into();
            for block in std::sync::Arc::make_mut(&mut model.policy.hidden.0) {
                block
                    .columns
                    .resize(ENTITY_CONTEXT_INPUTS, [0.; POLICY_LANES]);
            }
        }
        let model = std::sync::Arc::new(model);
        let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
        native.capture_root().unwrap();
        let siege = native.config.raid_siege.as_mut().unwrap();
        siege.lab_line_step = Some(RaidLineStep::TeacherOffer);
        siege.lab_line_follow_course = true;
        siege.lab_line_teacher = Some(RaidLineTeacher {
            budget: 64,
            replies: vec![1],
            proposal_weights: Some(vec![0.; width]),
            menu_visits: None,
            menu_probe: None,
            negative_limit: None,
        });
        native.turn(&mut board.clone(), |c, b| b.skip(c))
    };
    assert!(run(false, 113).is_err());
    let root = |extended, width| run(extended, width).unwrap().unwrap().root.unwrap();
    let old = root(false, 105);
    let new = root(true, 113);
    let a = old.line_search_target.unwrap();
    let b = new.line_search_target.unwrap();
    assert_eq!(a.source_indices, b.source_indices);
    assert_eq!(a.visits, b.visits);
    assert_eq!(a.teacher, b.teacher);
    assert_eq!(root(true, 105).line_search_target.as_ref(), Some(&b));
    let chosen = new.line_policy_inputs.unwrap();
    assert_eq!(chosen, b.inputs[b.teacher.as_ref().unwrap().selected_index]);
    assert_eq!(chosen.len(), 113);
    for (x, y) in a.inputs.iter().zip(&b.inputs) {
        assert_eq!(x, &y[..105]);
        assert_eq!(&chosen[105..], &y[105..]);
    }
}

#[test]
fn finish_head_distinguishes_withdrawal_from_hold_only_for_a_last_raider() {
    let (config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        troop("guard", false, [30, 25], 10, 5, 3, 0, 0),
        building("factory", [40, 35], 2, 2),
    ]);
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
    assert!(battle.pvp_can_finish());
    let edges = [
        SelfPlayEdge::new(SelfPlayAction::Hold, 0.),
        SelfPlayEdge::new(SelfPlayAction::Finish, 0.),
    ];
    let side = SelfPlaySide::Attack;
    let mut policy = LabSelfPlayPolicy {
        format: "warzone-self-play-policy-v3".into(),
        training_battles: 1,
        hidden: PolicyLayer::default(),
        finish_head: None,
        sustained_fire_head: None,
    };
    assert_eq!(
        policy.probabilities(&config, &battle, side, &edges),
        [0.5, 0.5]
    );
    policy.finish_head = Some([1., 0., 0., 0., 0., 0.]);
    let changed = policy.probabilities(&config, &battle, side, &edges);
    assert!((changed[1] / changed[0] - 1_f64.exp()).abs() < 1e-12);
    battle
        .units
        .push(troop("second", true, [26, 25], 9, 4, 4, 2, 0));
    assert_eq!(
        policy.probabilities(&config, &battle, side, &edges),
        [0.5, 0.5]
    );
}

#[test]
fn sustained_fire_counts_building_damage_and_guard_approach() {
    let mut target = building("factory", [27, 24], 1, 1);
    target.hp = 5;
    let (mut config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        target,
        troop("guard", false, [33, 25], 10, 5, 3, 5, 0),
        building("barracks", [45, 45], 2, 2),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let plan = pvp_sustained_fire(&config, &battle).unwrap();
    assert!(plan.certain);
    assert_eq!(
        plan.action(),
        SelfPlayAction::Shot {
            actor: 0,
            target: 1
        }
    );
    assert_eq!(plan.shots(), 2);
    assert_eq!(plan.honor, 67);
    assert_eq!(plan.features[3], 1. - 5. / 9.);
    let policy = LabSelfPlayPolicy {
        format: "warzone-self-play-policy-v3".into(),
        training_battles: 1,
        hidden: PolicyLayer::default(),
        finish_head: None,
        sustained_fire_head: Some([1., 0., 0., 0.]),
    };
    let edges = [SelfPlayAction::Finish, plan.action(), SelfPlayAction::Hold]
        .map(|action| SelfPlayEdge::new(action, 0.));
    let probabilities = policy.probabilities(&config, &battle, SelfPlaySide::Attack, &edges);
    assert_eq!(probabilities[0], probabilities[2]);
    assert!(probabilities[1] > probabilities[0]);
    assert_eq!(
        pvp_sustained_fire_row(&config, &battle, &policy, plan, 0).unwrap()["plan_honor"],
        67
    );

    battle.units[0].hp = 5;
    let opportunity = pvp_sustained_fire(&config, &battle).unwrap();
    assert!(!opportunity.certain);
    assert_eq!(
        pvp_sustained_fire_row(&config, &battle, &policy, opportunity, 0).unwrap()["finish_honor"],
        33
    );
    battle.units[2].x = 28.;
    assert!(pvp_sustained_fire(&config, &battle).is_none());
    battle.units[2].x = 33.;
    let mut wall = building("wall", [30, 25], 1, 21);
    wall.id = 3001;
    battle.units.push(wall);
    let blocked = pvp_sustained_fire(&config, &battle).unwrap();
    assert!(blocked.certain);
    assert_eq!(blocked.features[3], 1.);
    battle.units.pop();
    battle.units[2].hp = 0;
    assert!(pvp_sustained_fire(&config, &battle).is_some());
}

#[test]
fn pvp_withdrawal_value_uses_the_payoff_features_only_on_the_defenders_reply() {
    let mut target = building("factory", [27, 24], 1, 1);
    target.hp = 8;
    let (config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        target,
        building("barracks", [45, 45], 2, 2),
    ]);
    let head = |width, output_bias| PvpValueHead {
        hidden: vec![PvpValueNeuron {
            weights: vec![0.; width],
            bias: 0.,
            output: [0.; 4],
        }],
        output_bias,
        spatial: Vec::new(),
        side: None,
        standalone: false,
        shared_across_turns: false,
    };
    let mut value = LabSelfPlayValue {
        format: "warzone-self-play-value-v5".into(),
        training_battles: 1,
        hidden: Vec::new(),
        output_bias: [0.; 3],
        reply_threat: None,
        unit_encoder: Vec::new(),
        relation_encoder: Vec::new(),
        ply_discount: None,
        finish_time: None,
        pvp_head: Some(head(PVP_VALUE_BASE, [0.; 4])),
        pvp_withdrawal_head: Some(head(
            PVP_VALUE_BASE + PVP_WITHDRAWAL_FIELDS,
            [0., 0., 2., 0.],
        )),
        pvp_objective_head: None,
        raid_plan_head: None,
        pvp_siege_head: None,
        board_teacher: None,
        board_teacher_value_only: false,
        board_teacher_root_policy: false,
        board_teacher_policy_residual: false,
        teacher_worker: None,
    };
    let predict = |battle: &Battle, side| value.pvp_probabilities(&config, battle, side).unwrap();
    assert_eq!(predict(&battle, SelfPlaySide::Defence), [0.25; 4]);
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
    assert_eq!(
        pvp_withdrawal_features(&battle),
        [1. / 3., 0., 1. / 12., 0.5, 0., 0.5]
    );
    assert_eq!(predict(&battle, SelfPlaySide::Attack), [0.25; 4]);
    assert!(predict(&battle, SelfPlaySide::Defence)[2] > 0.5);

    let mut correction = head(PVP_VALUE_BASE + RAID_OBJECTIVE_FIELDS, [0., 0., 3., 0.]);
    correction.side = Some(SelfPlaySide::Defence);
    value.pvp_objective_head = Some(correction);
    assert_eq!(
        value
            .pvp_probabilities(&config, &battle, SelfPlaySide::Attack)
            .unwrap(),
        [0.25; 4]
    );
    assert!(
        value
            .pvp_probabilities(&config, &battle, SelfPlaySide::Defence)
            .unwrap()[2]
            > 0.9
    );
    let head = value.pvp_objective_head.as_mut().unwrap();
    head.standalone = true;
    let expected = head.probabilities(&vec![0.; PVP_VALUE_BASE + RAID_OBJECTIVE_FIELDS], &[]);
    assert_eq!(
        value
            .pvp_probabilities(&config, &battle, SelfPlaySide::Defence)
            .unwrap(),
        expected,
    );
    assert_eq!(
        value
            .pvp_probabilities(&config, &battle, SelfPlaySide::Attack)
            .unwrap(),
        [0.25; 4],
    );
    let head = value.pvp_objective_head.as_mut().unwrap();
    head.standalone = false;
    head.shared_across_turns = true;
    let attack = value
        .pvp_probabilities(&config, &battle, SelfPlaySide::Attack)
        .unwrap();
    assert!((attack[2] - expected[2]).abs() < 1e-12);
    let defence = value
        .pvp_probabilities(&config, &battle, SelfPlaySide::Defence)
        .unwrap();
    assert!(defence[2] > attack[2]);
}

#[test]
fn raid_payout_requires_native_settlement_at_any_ply() {
    let (mut config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        building("factory", [40, 35], 2, 2),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    battle.energy = 120;
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;

    assert_eq!(
        RaidStop::at(&battle, 240, 240, 1),
        Some(RaidStop::TurnLimit)
    );
    assert_eq!(
        RaidStop::at(&battle, 200, 240, 3),
        Some(RaidStop::Repetition)
    );
    assert_eq!(self_play_search_terminal(&config, &battle), None);
    assert!(raid_official_payout(&config, &battle).is_none());
    assert!(raid_available_payout(&config, &battle, SelfPlaySide::Defence).is_none());
    let review = self_play_review_line(
        &config,
        battle.clone(),
        SelfPlaySide::Attack,
        BTreeMap::from([(self_play_position(&battle, SelfPlaySide::Attack), 3)]),
        &[],
        None,
        None,
    )
    .unwrap();
    assert_eq!(review["third_repetition"], true);
    assert!(review["payout"].is_null());
    assert!(
        review["legal_actions"]
            .as_array()
            .unwrap()
            .contains(&json!(SelfPlayAction::Finish))
    );
    let cash_out = raid_available_payout(&config, &battle, SelfPlaySide::Attack).unwrap();
    assert_eq!(cash_out.stars, 1);
    assert!(battle.finish_pvp().unwrap());
    assert_eq!(RaidStop::at(&battle, 240, 240, 3), Some(RaidStop::Terminal));
    let paid = raid_official_payout(&config, &battle).unwrap();
    assert_eq!(paid.honor, cash_out.honor);
    assert_eq!(self_play_search_terminal(&config, &battle), Some(0.33));
}

#[test]
fn raid_escape_is_opt_in_once_and_breaks_hit_ties_in_menu_order() {
    let (_, board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 3, 2, 2, 0),
        troop("guard", false, [50, 48], 12, 3, 2, 2, 0),
        raid_headquarters(),
    ]);
    let mut game = RaidGame {
        board,
        side: SelfPlaySide::Attack,
        plies: 4,
        history: Default::default(),
        memory: Default::default(),
    };
    let shot = SelfPlayAction::Shot {
        actor: 0,
        target: 1,
    };
    let charge = SelfPlayAction::Charge {
        actor: 0,
        target: 1,
        cell: [49, 48],
    };
    let mut edges = [SelfPlayAction::Hold, shot, charge].map(|a| SelfPlayEdge::new(a, 0.));
    edges[0].visits = 29;
    let mut options: RaidAttackOptions =
        serde_json::from_value(json!({"escape_repetition": true})).unwrap();
    assert_eq!(options.escape_action(&game, Some(4), &edges, 0), None);
    options.escape_repetition = true;
    assert_eq!(options.escape_action(&game, None, &edges, 0), None);
    assert_eq!(options.escape_action(&game, Some(2), &edges, 0), None);
    assert_eq!(options.escape_action(&game, Some(4), &edges, 0), Some(shot));
    edges[2].visits = 1;
    assert_eq!(
        options.escape_action(&game, Some(4), &edges, 0),
        Some(charge)
    );
    assert_eq!(options.escape_action(&game, Some(4), &edges, 1), None);
    edges[1].visits = 1;
    assert_eq!(options.escape_action(&game, Some(3), &edges, 0), Some(shot));
    assert_eq!(edges[0].visits, 29);
    game.side = SelfPlaySide::Defence;
    assert_eq!(options.escape_action(&game, Some(4), &edges, 0), None);
    game.side = SelfPlaySide::Attack;
    edges[2].action = SelfPlayAction::Finish;
    assert_eq!(options.escape_action(&game, Some(4), &edges, 0), None);
}

#[test]
fn raid_escape_without_hits_avoids_visited_cells_and_prefers_progress() {
    let (_, board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 3, 2, 2, 0),
        building("target", [56, 48], 1, 1),
    ]);
    let mut game = RaidGame {
        board,
        side: SelfPlaySide::Attack,
        plies: 12,
        history: Default::default(),
        memory: Default::default(),
    };
    let options = RaidAttackOptions {
        escape_repetition: true,
        ..Default::default()
    };
    let mut edges = [46, 50, 47, 49].map(|x| {
        SelfPlayEdge::new(
            SelfPlayAction::Move {
                actor: 0,
                cell: [x, 48],
            },
            0.,
        )
    });
    edges[0].visits = 25;
    edges[1].visits = 5;
    edges[2].visits = 2;
    let escape = |game: &RaidGame| options.escape_action(game, Some(12), &edges, 0);
    assert_eq!(escape(&game), Some(edges[1].action));
    let mut previous = self_play_position(&game.board, game.side);
    for (x, expected) in [
        (50, Some(edges[3].action)),
        (49, Some(edges[2].action)),
        (47, None),
    ] {
        previous.1[0][0] = x;
        game.history.insert(previous.clone(), 1);
        assert_eq!(escape(&game), expected);
    }
}

#[test]
fn raid_repetition_extension_plays_another_command_without_claiming_a_payout() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 3, 2, 2, 0),
        troop("guard", false, [54, 48], 12, 3, 2, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let dir = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("training/matchups");
    let value = LabSelfPlayValue::load(&dir.join("value.json")).unwrap();
    let policy = LabSelfPlayPolicy::load(&dir.join("policy.json")).unwrap();
    let side = SelfPlaySide::Attack;
    let position = self_play_position(&board, side);
    let play = |visits, previous| {
        let runner = RaidMatch {
            attack_export: RaidAttackOptions {
                repetition_visits: visits,
                ..Default::default()
            },
            config: &config,
            value: &value,
            policy: &policy,
            budget: 8,
            limit: 5,
            pilots: [RaidPilot::ArchivedAttack(&policy), RaidPilot::Search],
            measure_defence: false,
            force_defence: Vec::new(),
            opening_probe: false,
        };
        runner
            .play(
                RaidGame {
                    board: board.clone(),
                    side,
                    plies: 4,
                    history: BTreeMap::from([(position.clone(), previous)]),
                    memory: Default::default(),
                },
                None,
            )
            .unwrap()
    };
    let original = play(None, 2);
    assert_eq!(original.termination, RaidStop::Repetition);
    assert_eq!(original.plies, 4);
    assert!(json!(original).get("repetition_visits").is_none());
    let extended = play(Some(6), 2);
    assert_eq!(extended.termination, RaidStop::TurnLimit);
    assert_eq!(extended.plies, 5);
    assert_eq!(extended.first_repetition_ply, Some(4));
    assert_eq!(extended.repetition_challenges, 0);
    assert!(extended.payout.is_none() && extended.settled_at_stop.is_none());
    assert_eq!(play(Some(6), 5).termination, RaidStop::Repetition);
    for (visits, settle, challenges, ok) in [
        (2, false, 0, false),
        (3, false, 0, true),
        (6, true, 0, false),
        (6, false, 1, false),
        (12, false, 0, true),
        (13, false, 0, false),
    ] {
        let options: RaidAttackOptions =
            serde_json::from_value(json!({"repetition_visits": visits})).unwrap();
        assert_eq!(options.validate(settle, challenges).is_ok(), ok);
    }
}

#[test]
fn raid_repetition_search_cuts_later_visits_and_restores_history() {
    let (mut config, battle) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 3, 2, 2, 0),
        troop("guard", false, [54, 48], 12, 3, 2, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Pvp);
    let side = SelfPlaySide::Attack;
    let key = self_play_position(&battle, side.other());
    let dir = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("training/matchups");
    let value = LabSelfPlayValue::load(&dir.join("value.json")).unwrap();
    for visits in [1, 2, 3, 6, u8::MAX] {
        let mut history = BTreeMap::from([(key.clone(), visits)]);
        let mut context = raid_search_context(&config, &mut history, &value);
        let mut root = SelfPlayNode::default();
        root.expand(&config, &battle, side);
        let hold = root
            .edges
            .iter()
            .position(|edge| edge.action == SelfPlayAction::Hold)
            .unwrap();
        root.visit(hold, &battle, side, SELF_PLAY_DEPTH, &mut context)
            .unwrap();
        let Some(SelfPlayTransition::Position(child)) = &root.edges[hold].transition else {
            panic!("Holding alone must not end the game");
        };
        assert_eq!(child.key, key);
        assert_eq!(child.node.ready, visits == 1);
        assert_eq!(history, BTreeMap::from([(key.clone(), visits)]));
    }
}

#[test]
fn raid_next_star_requires_an_extra_building_even_if_the_reply_is_fatal() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 0;
    headquarters.damaged = true;
    let mut exposed = building("storage", [27, 24], 1, 1);
    exposed.hp = 4;
    let (mut config, battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        troop("guard", false, [45, 30], 10, 10, 4, 0, 0),
        headquarters,
        exposed,
        building("factory", [46, 46], 1, 1),
        building("barracks", [48, 46], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    let mut game = RaidGame {
        board: battle,
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let payout = |game: &RaidGame| {
        let line = raid_next_star_payout(&config, game, false).unwrap();
        (line.honor, line.shots)
    };
    game.board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    assert_eq!(payout(&game), (0.67, 1));

    game.board.pvp.as_mut().unwrap().destruction_percent = Some(60);
    assert_eq!(payout(&game), (f64::NEG_INFINITY, 0));

    game.board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    game.board.units[1].x = 29.;
    game.board.units[1].y = 25.;
    assert_eq!(payout(&game), (0.67, 1));
}

#[test]
fn raid_retargets_to_a_building_after_the_first_shooter_is_killed() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 0;
    headquarters.damaged = true;
    let mut storage = building("storage", [27, 24], 1, 1);
    storage.hp = 5;
    let mut factory = building("factory", [49, 25], 1, 1);
    factory.hp = 4;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 4, 2, 2, 2, 0),
        troop("second_raider", true, [45, 25], 9, 4, 2, 2, 0),
        troop("guard", false, [25, 29], 10, 8, 4, 0, 0),
        headquarters,
        storage,
        factory,
        building("barracks", [50, 50], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    let game = RaidGame {
        board,
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };

    let fixed = raid_next_star_payout(&config, &game, false).unwrap();
    assert_eq!((fixed.honor, fixed.shots), (f64::NEG_INFINITY, 1));
    let switched = raid_next_star_payout(&config, &game, true).unwrap();
    assert_eq!((switched.honor, switched.shots), (0.67, 2));
    assert_eq!(switched.retargeted, [[4, 5]]);
}

#[test]
fn archived_attack_wide_shortlist_retains_old_choices_and_covers_another_unit() {
    let edges: Vec<_> = (0..196)
        .map(|index| {
            SelfPlayEdge::new(
                SelfPlayAction::Move {
                    actor: usize::from(index == 195),
                    cell: [index, 0],
                },
                -f64::from(index),
            )
        })
        .collect();
    let narrow = archived_attack_shortlist(&edges);
    let wide = archived_attack_wide_shortlist(&edges);
    assert!(wide.starts_with(&narrow));
    assert_eq!(wide.len(), 160);
    assert!(wide.contains(&195));
    assert_eq!(wide.iter().collect::<BTreeSet<_>>().len(), wide.len());
}

#[test]
fn raid_routes_can_screen_the_next_star_without_reopening_the_opening_model() {
    let mut factory = building("factory", [34, 30], 1, 1);
    factory.hp = 4; // Reachable within the eight-turn approach horizon.
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [25, 30], 7, 4, 3, 3, 0),
        troop("guard", false, [29, 28], 9, 6, 2, 3, 0),
        factory,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let game = RaidGame {
        board,
        side: SelfPlaySide::Defence,
        plies: 9,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    assert_eq!(game.board.pvp_score().unwrap().stars, 1);
    assert!(RaidLabCoursePhase::FirstStar.reached(&config, &game, 5, false));
    assert!(raid_opening_routes(&config, &game).is_empty());
    let routes = raid_payout_approach_routes(&config, &game);
    assert!(routes.iter().any(|route| route.target == 2));
    let edges = self_play_candidates(&config, &game.board, game.side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    assert!(!raid_opening_plan_options_for(&game, &edges, hold, &routes).is_empty());
}

#[test]
fn raid_teacher_proposes_legal_intercepts_before_first_contact() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [25, 30], 7, 4, 3, 3, 0),
        troop("guard", false, [29, 28], 9, 6, 2, 3, 0),
        building("factory", [34, 30], 1, 1),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    let game = RaidGame {
        board,
        side: SelfPlaySide::Defence,
        plies: 1,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let edges = self_play_candidates(&config, &game.board, game.side);
    assert!(!edges.iter().any(|edge| matches!(
        edge.action,
        SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
    )));
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let plans = raid_opening_plan_options(&config, &game, &edges, hold);
    assert!(!plans.is_empty());
    for index in plans {
        assert!(matches!(
            edges[index].action,
            SelfPlayAction::Move { actor: 1, .. }
        ));
        let mut branch = game.clone();
        branch.apply(&config, edges[index].action).unwrap();
    }
    let route = RaidOpeningRoute {
        actor: 0,
        target: 2,
        cell: [27, 30],
        turns: 2,
    };
    let open = raid_opening_route_inputs(
        &config,
        &game,
        SelfPlayAction::Hold,
        std::slice::from_ref(&route),
    )
    .unwrap();
    let block = SelfPlayAction::Move {
        actor: 1,
        cell: route.cell,
    };
    let closed = raid_opening_route_inputs(&config, &game, block, &[route]).unwrap();
    assert_eq!((open[3], closed[3]), (1., 0.));
    assert_eq!(open.len(), RAID_OPENING_ROUTE_FIELDS);
    assert!(closed[10..].iter().all(|&value| value == 0.));

    let route = RaidOpeningRoute {
        actor: 0,
        target: 2,
        cell: [27, 30],
        turns: 2,
    };
    let alternatives = raid_early_pressure_options(&config, &game, &edges, hold, &[route]).unwrap();
    assert!(alternatives.iter().any(|&i| edges[i].action == block));
    let model = LabRaidOutcomeModel {
        format: "warzone-raid-plan-policy-v1".into(),
        hidden: Vec::new(),
        output_bias: vec![0.],
        relations: Vec::new(),
    };
    assert!(
        raid_override_offers(
            &config,
            &game,
            &edges,
            hold,
            None,
            &model,
            RaidOverrideScope::Tactical
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn raid_teacher_can_stop_a_first_percentage_star_with_headquarters_intact() {
    let mut factory = building("factory", [27, 24], 1, 1);
    factory.hp = 1;
    let mut ruined = building("ruins", [48, 65], 1, 1);
    ruined.hp = 0;
    ruined.damaged = true;
    let (mut config, mut board) = lab_fixture(vec![
        troop("firing raider", true, [25, 25], 3, 5, 3, 2, 0),
        troop("distant raider", true, [45, 50], 9, 4, 2, 2, 0),
        troop("guard", false, [25, 28], 10, 4, 3, 2, 0),
        factory,
        ruined,
        building("barracks", [50, 50], 1, 1),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    let game = RaidGame {
        board,
        side: SelfPlaySide::Defence,
        plies: 7,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let edges = self_play_candidates(&config, &game.board, game.side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let shot = SelfPlayAction::Shot {
        actor: 2,
        target: 0,
    };

    assert!(raid_near_first_percentage_star(&game.board, 1));
    assert_eq!(
        raid_payable_after_reply(&config, &game, SelfPlayAction::Hold).unwrap(),
        1
    );
    assert_eq!(raid_payable_after_reply(&config, &game, shot).unwrap(), 0);
    let proposals = raid_first_percentage_counters(&config, &game, &edges, hold, &[]).unwrap();
    assert!(
        proposals
            .iter()
            .any(|&(_, index)| edges[index].action == shot)
    );

    let mut earlier = game.board.clone();
    earlier.units[4].hp = earlier.units[4].hp_max;
    earlier.units[4].damaged = false;
    assert!(!raid_near_first_percentage_star(&earlier, 1));
    assert!(raid_near_first_percentage_star(&earlier, 2));
}

#[test]
fn raid_late_payout_option_stops_the_raid_turn_that_buys_the_next_star() {
    let mut factory = building("factory", [27, 24], 1, 1);
    factory.hp = 1;
    let (mut config, mut board) = lab_fixture(vec![
        troop("firing raider", true, [25, 25], 3, 5, 3, 2, 0),
        troop("distant raider", true, [45, 50], 9, 4, 2, 2, 0),
        troop("guard", false, [25, 28], 10, 4, 3, 2, 0),
        factory,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let game = RaidGame {
        board,
        side: SelfPlaySide::Defence,
        plies: 5,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let edges = self_play_candidates(&config, &game.board, game.side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let counter = SelfPlayAction::Shot {
        actor: 2,
        target: 0,
    };
    let shot = edges
        .iter()
        .position(|edge| edge.action == counter)
        .unwrap();

    assert_eq!(
        raid_payable_after_reply(&config, &game, SelfPlayAction::Hold).unwrap(),
        3
    );
    assert_eq!(
        raid_payable_after_reply(&config, &game, counter).unwrap(),
        1
    );
    assert_eq!(
        raid_late_payout_option(&config, &game, &edges, [hold, shot], None, &[]).unwrap(),
        Some(shot)
    );
    assert_eq!(
        raid_late_payout_option(&config, &game, &edges, [shot, hold], None, &[]).unwrap(),
        None
    );
    let retreat = SelfPlayAction::Move {
        actor: 2,
        cell: [25, 30],
    };
    assert!(edges.iter().any(|edge| edge.action == retreat));
    assert!(
        raid_loses_building_counterfire(&config, &game, SelfPlayAction::Hold, retreat).unwrap()
    );
    assert!(
        !raid_loses_building_counterfire(&config, &game, retreat, SelfPlayAction::Hold).unwrap()
    );
    assert!(
        !raid_loses_building_counterfire(&config, &game, counter, SelfPlayAction::Hold).unwrap()
    );

    let mut after_headquarters = game.clone();
    after_headquarters.board.units.extend([
        building("barracks", [45, 28], 1, 1),
        building("storage", [48, 30], 1, 1),
    ]);
    after_headquarters
        .board
        .pvp
        .as_mut()
        .unwrap()
        .destruction_percent = Some(50);
    let edges = self_play_candidates(&config, &after_headquarters.board, game.side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let shot = edges
        .iter()
        .position(|edge| edge.action == counter)
        .unwrap();
    assert!(raid_one_building_from_star(&after_headquarters.board).is_none());
    assert_eq!(
        raid_building_pressure_option(&config, &after_headquarters, &edges, hold, &[]).unwrap(),
        Some(shot),
    );
}

#[test]
fn raid_formation_focus_accounts_for_support_when_choosing_its_target() {
    let (mut config, board) = lab_fixture(vec![
        troop("firing raider", true, [28, 25], 8, 3, 5, 0, 0),
        troop("distant raider", true, [48, 25], 10, 3, 3, 1, 0),
        troop("first guard", false, [25, 25], 8, 4, 4, 0, 0),
        troop("supporting guard", false, [26, 28], 8, 4, 4, 0, 0),
        building("factory", [31, 25], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    let game = RaidGame {
        board,
        side: SelfPlaySide::Defence,
        plies: 1,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let edges = self_play_candidates(&config, &game.board, game.side);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let (course, edge) = raid_formation_focus(&config, &game, &edges, hold, None, false)
        .unwrap()
        .unwrap();
    assert_eq!(course, DefenceCourse::Intercept(0));
    let mut after = game.board.clone();
    self_play_apply(&config, &mut after, game.side, edges[edge].action).unwrap();
    assert_eq!(after.units[0].hp, 0);
    assert_eq!(after.units[1].hp, 10);
}

#[test]
fn raid_deep_search_checks_the_attackers_exit_before_accepting_a_defence_move() {
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 5, 5, 4, 0, 0),
        troop("guard", false, [25, 25], 8, 5, 3, 0, 0),
        building("factory", [31, 25], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let mut root = RaidDeepNode::new(board, SelfPlaySide::Defence);
    let counter = SelfPlayAction::Shot {
        actor: 1,
        target: 0,
    };
    root.set_actions(vec![SelfPlayAction::Hold, counter]);
    let history = BTreeMap::new();
    let mut search = RaidDeepSearch {
        config: &config,
        value: None,
        history: &history,
        remaining: 0,
        opening: false,
    };
    let depth = RaidDeepDepth {
        plies: 2,
        can_extend: false,
        extension: false,
    };
    let mut path = Vec::new();
    let window = (f64::NEG_INFINITY, f64::INFINITY);
    assert_eq!(
        search.visit(&mut root, depth, window, &mut path).unwrap(),
        None
    );
    assert_eq!(root.preferred, None);
    search.remaining = 12;
    assert_eq!(
        search.visit(&mut root, depth, window, &mut path).unwrap(),
        Some(0.33)
    );
    assert_eq!(root.preferred, Some(counter));
    let remaining = search.remaining;
    assert_eq!(
        search.visit(&mut root, depth, window, &mut path).unwrap(),
        Some(0.33)
    );
    assert_eq!(search.remaining, remaining);
}

#[test]
fn raid_forecast_respects_terminal_payout_and_preserves_the_original_board() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [67, 63], 1, 1, 3, 2, 0),
        troop("guard", false, [69, 63], 8, 3, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_pvp_evaluation = RaidEvaluationTerms::Stars;
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let mut model = RaidSiegeModel::from_checkpoints(
        include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
    )
    .unwrap();
    assert!(model.lab_reply_forecast.is_none());
    assert!(model.use_lab_forecast_counters(2).is_err());
    assert!(model.use_lab_reply_forecast(0, None, 0.).is_err());
    assert!(model.use_lab_reply_forecast(17, None, 0.).is_err());
    assert!(model.use_lab_reply_forecast(4, None, f64::NAN).is_err());
    let wrong = LabSelfPlayPolicy::from_bytes(include_bytes!(
        "../../../../../server/models/siege-mini-v2/policy.json"
    ))
    .unwrap();
    assert!(model.use_lab_reply_forecast(4, Some(wrong), 0.).is_err());
    model.use_lab_reply_forecast(4, None, 0.).unwrap();
    let review = model.lab_reply_forecast.as_ref().unwrap();
    let before = serde_json::to_vec(&board).unwrap();
    let shot = SelfPlayAction::Shot {
        actor: 1,
        target: 0,
    };
    assert_eq!(
        review
            .attack_value(&config, &board, shot, &model.value)
            .unwrap(),
        -1.
    );
    let hold = review
        .attack_value(&config, &board, SelfPlayAction::Hold, &model.value)
        .unwrap();
    assert!((-1.0..=1.0).contains(&hold));
    assert_eq!(review.counter_width, 0);
    assert!(model.use_lab_forecast_counters(5).is_err());
    model.use_lab_forecast_counters(2).unwrap();
    let review = model.lab_reply_forecast.as_ref().unwrap();
    assert_eq!(review.counter_width, 2);
    assert_eq!(
        review
            .attack_value(&config, &board, shot, &model.value)
            .unwrap(),
        -1.
    );
    // The guard can end the battle now. The deeper evaluation must choose
    // this reply even when the remaining branches are much better for attack.
    assert_eq!(
        review
            .defence_turn(&config, &board, &model.value, 2)
            .unwrap(),
        -1.
    );
    let extended = review
        .attack_value(&config, &board, SelfPlayAction::Hold, &model.value)
        .unwrap();
    assert!((-1.0..=1.0).contains(&extended));
    model.use_lab_forecast_counters(0).unwrap();
    let reset = model.lab_reply_forecast.as_ref().unwrap();
    assert_eq!(
        reset
            .attack_value(&config, &board, SelfPlayAction::Hold, &model.value)
            .unwrap(),
        hold
    );
    assert_eq!(serde_json::to_vec(&board).unwrap(), before);
}

#[test]
fn archived_raid_handoff_switches_on_the_next_attack_turn() {
    let policy = || LabSelfPlayPolicy {
        format: ARCHIVED_ATTACK_POLICY.into(),
        training_battles: 1,
        hidden: PolicyLayer::default(),
        finish_head: None,
        sustained_fire_head: None,
    };
    let (first, second) = (policy(), policy());
    for (opening_turns, ply, expected) in [
        (0, 0, &second),
        (12, 22, &first),
        (12, 24, &second),
        (12, 26, &second),
    ] {
        let pilot = RaidPilot::ArchiveHandoff {
            opening: &first,
            continuation: &second,
            opening_turns,
        };
        let RaidPilot::ArchivedAttack(active) = pilot.at_ply(ply) else {
            panic!("expected an archived attack policy");
        };
        assert!(std::ptr::eq(active, expected));
    }
}

#[test]
fn staged_raid_attacker_keeps_models_and_changes_goal_after_eight_turns() {
    let model = RaidSiegeModel::from_checkpoints(
        include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
    )
    .unwrap();
    let pilot =
        RaidPilot::attack_strategy("garrison_then_hq", &model.value, &model.policy, 48).unwrap();
    assert!(matches!(
        pilot.at_ply(14),
        RaidPilot::StrategicAttack(_, _, 48, RaidAttackStrategy::Garrison)
    ));
    let RaidPilot::StrategicAttack(value, policy, 48, RaidAttackStrategy::Headquarters) =
        pilot.at_ply(16)
    else {
        panic!("the challenger should switch to headquarters on its ninth action");
    };
    assert!(std::ptr::eq(value, &model.value));
    assert!(std::ptr::eq(policy, &model.policy));
    assert!(matches!(
        pilot.after_repetition(),
        Some(RaidPilot::StrategicAttack(
            _,
            _,
            48,
            RaidAttackStrategy::Headquarters
        ))
    ));
}

#[test]
fn lab_repair_checks_finalists_inside_the_budget_and_replays_the_selected_course() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let mut model = RaidSiegeModel::from_checkpoints(
        include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
    )
    .unwrap();
    let checkpoint = serde_json::to_vec(&json!({
        "format": "warzone-history-value-v1", "center": vec![0.; 151], "scale": vec![1.; 151],
        "hidden": {"weights": [vec![0.; 151]], "bias": [0.]},
        "weights": [[0.], [0.], [0.], [0.]], "bias": [0., 0., 0., 0.],
    }))
    .unwrap();
    model
        .use_lab_budgeted_history_window(&checkpoint, 1, 24, 0.1, 3, 1)
        .unwrap();
    model.set_lab_history_extra_actions(12).unwrap();
    let mode = RaidSearchRepair {
        coverage: 8,
        verify: 2,
        finish_floor: true,
        deep_policy: true,
        history: true,
    };
    for (coverage, verify) in [(0, 1), (19, 2), (0, 8), (usize::MAX, usize::MAX)] {
        assert!(
            model
                .use_lab_search_repair(RaidSearchRepair {
                    coverage,
                    verify,
                    ..mode
                })
                .is_err()
        );
    }
    model.use_lab_search_repair(mode).unwrap();
    let model = std::sync::Arc::new(model);
    let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
    let mut replay = native.clone();
    native.capture_root().unwrap();
    native
        .config
        .raid_siege
        .as_mut()
        .unwrap()
        .capture_afterstates = true;
    let mut position = board.clone();
    let result = native
        .turn(&mut position, |c, b| b.skip(c))
        .unwrap()
        .unwrap();
    let root = result.root.unwrap();
    let selected = result.action.unwrap();
    let (original, _) = root.history_reference.unwrap();
    assert_eq!(root.mix_action, Some(original));
    assert_eq!(root.budget_before, Some(3));
    let order = root.menu_order(selected);
    assert_eq!(order[0], original);
    assert_eq!(
        order[1..],
        root.afterstate_offers
            .iter()
            .map(|o| o.1)
            .filter(|&action| action != original)
            .collect::<Vec<_>>()
    );
    assert!(order.contains(&selected));
    assert_eq!(
        root.simulation_depths.iter().sum::<usize>(),
        SIEGE_SIMULATIONS
    );
    assert_eq!(
        root.candidates
            .iter()
            .map(|edge| edge.visits)
            .sum::<usize>(),
        SIEGE_SIMULATIONS
    );
    assert!(
        root.candidates.iter().filter(|e| e.visits > 0).count() >= root.candidates.len().min(8)
    );
    for action in [selected, original, root.puct_choice] {
        assert!(
            root.candidates
                .iter()
                .any(|e| e.action == action && e.visits >= 2)
        );
        assert!(
            root.afterstate_offers
                .iter()
                .any(|(_, a, _, _)| *a == action)
        );
    }
    replay
        .apply_probe(RaidAuditProbe {
            ply: 2,
            action: selected,
            course: root.selected_course,
            history_choice: true,
        })
        .unwrap();
    let mut before = board.clone();
    let forced = replay.turn(&mut before, |c, b| b.skip(c)).unwrap().unwrap();
    assert_eq!(forced.action, result.action);
    assert_eq!(json!(replay.memory()), json!(native.memory()));

    let mut game = RaidGame {
        board,
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: Default::default(),
    };
    let position = self_play_position(&game.board, game.side);
    let key = raid_controller_key(&game, Some(&native), &position).unwrap();
    native
        .config
        .raid_siege
        .as_mut()
        .unwrap()
        .memory
        .lab_history_window_used = true;
    let changed = raid_controller_key(&game, Some(&native), &position).unwrap();
    assert_ne!(key, changed);
    for (i, state, expected) in [
        (1, key, 1),
        (2, key, 2),
        (3, changed, 1),
        (4, key, 3),
        (6, changed, 6),
    ] {
        assert_eq!(
            raid_controller_visits(&mut game.memory, Some(state), i),
            expected
        );
    }
    assert_eq!(raid_controller_visits(&mut game.memory, None, 3), 3);
}

#[test]
fn native_repetition_history_records_the_resolved_garrison_reply() {
    let (mut config, before) = lab_fixture(vec![
        troop("charging raider", true, [25, 25], 12, 3, 1, 3, 10),
        troop("guard", false, [29, 25], 12, 4, 3, 2, 0),
        raid_headquarters(),
    ]);
    let mut queued = before.clone();
    queued.energy = 1;
    queued.units[0].x = 28.;
    queued.units[0].pending = true;
    queued.queue.push_back(crate::battle::Queued::Move {
        u: 0,
        end: [28, 25],
        start: Some([25, 25]),
        route: None,
    });
    queued.queue.push_back(crate::battle::Queued::Attack(0, 1));
    let mut model = RaidSiegeModel::from_checkpoints(
        include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
        include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
    )
    .unwrap();
    model.use_lab_resolved_history();
    model.use_lab_search_utility("covered-stars-puct").unwrap();
    configure_raid_siege(&mut config, std::sync::Arc::new(model), None).unwrap();
    let pilot = config.raid_siege.as_mut().unwrap();
    pilot.capture_root = true;
    let decision = config
        .raid_siege
        .as_ref()
        .unwrap()
        .defence(&config, &queued, &[(0, 1)])
        .unwrap();
    let memory: SiegeMemory = serde_json::from_value(decision.memory).unwrap();
    let root = decision.root.unwrap();
    assert_eq!(
        root.candidates
            .iter()
            .map(|edge| edge.visits)
            .sum::<usize>(),
        SIEGE_SIMULATIONS
    );
    assert!(
        root.candidates
            .iter()
            .filter(|edge| edge.visits > 0)
            .count()
            >= 2
    );
    assert!(
        root.candidates
            .iter()
            .any(|edge| edge.action == decision.selected && edge.visits > 0)
    );

    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    config.raid_siege = None;
    let key = |board: &Battle, side| raid_position_key(&self_play_position(board, side));
    assert_ne!(
        key(&before, SelfPlaySide::Attack),
        key(&queued, SelfPlaySide::Attack)
    );
    assert!(
        !memory
            .positions
            .iter()
            .any(|(position, _)| *position == key(&queued, SelfPlaySide::Attack))
    );
    let mut resolved = queued;
    resolved.execute_queue(&config, false).unwrap();
    let after_attack = key(&resolved, SelfPlaySide::Defence);
    self_play_apply(
        &config,
        &mut resolved,
        SelfPlaySide::Defence,
        decision.selected,
    )
    .unwrap();
    assert_eq!(memory.positions.len(), 2);
    assert!(memory.positions.contains(&(after_attack, 1)));
    assert!(
        memory
            .positions
            .contains(&(key(&resolved, SelfPlaySide::Attack), 1))
    );
}

#[test]
fn raid_plan_memory_survives_server_round_trip_and_reads_legacy_history() {
    let positions = vec![(SelfPlaySide::Attack, vec![[25, 26, 9]])];
    let legacy: LabPlayedPositions = serde_json::from_value(json!(positions)).unwrap();
    assert_eq!(legacy.positions, positions);
    assert!(legacy.raid.is_none());

    let mut state = legacy;
    let memory = state.raid.get_or_insert_with(Default::default);
    memory.attack.target = Some(3);
    memory.attack.visited.insert((1, [25, 26]));
    memory.intercept = Some(1);

    let restored: LabPlayedPositions = serde_json::from_value(json!(state)).unwrap();
    assert_eq!(restored.positions, positions);
    let memory = restored.raid.unwrap();
    assert_eq!(memory.attack.target, Some(3));
    assert!(memory.attack.visited.contains(&(1, [25, 26])));
    assert_eq!(memory.intercept, Some(1));
}

#[test]
fn raid_plan_features_distinguish_waiting_and_withdrawal() {
    let (mut config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        building("factory", [40, 35], 2, 2),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let inputs = |action, intent| {
        raid_plan_features(
            &config,
            &battle,
            SelfPlaySide::Attack,
            RaidOption::new(0, intent),
            &SelfPlayEdge::new(action, 0.),
            &RaidPlanMemory::default(),
        )
        .unwrap()
    };
    let (wait, pending) = inputs(SelfPlayAction::Hold, RaidIntent::Search);
    let (withdraw, settled) = inputs(SelfPlayAction::Finish, RaidIntent::Finish);
    assert_eq!(wait.len(), RAID_PLAN_FIELDS);
    assert_ne!(wait, withdraw);
    assert!(pending.is_none());
    assert_eq!(settled.unwrap().stars, 1);
}

#[test]
fn raid_attack_ranker_only_sees_a_choice_when_it_can_change_goals() {
    let mut headquarters = building("headquarters", [38, 25], 1, 1);
    headquarters.id = 1000;
    let (mut config, battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 2, 3, 0),
        headquarters,
        building("factory", [25, 38], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    let edges = self_play_candidates(&config, &battle, SelfPlaySide::Attack);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();

    let mut plan = RaidAttackPlan::default();
    let opening =
        raid_commitment_options(&config, &battle, &edges, hold, &mut plan, false).unwrap();
    assert!(opening.iter().any(|option| option.target == Some(1)));
    assert!(opening.iter().any(|option| option.target == Some(2)));
    assert!(
        opening
            .iter()
            .all(|option| edges[option.edge].action != SelfPlayAction::Hold)
    );

    // The heuristic ranks HQ first. The route selected earlier still runs when safe.
    plan.target = Some(2);
    let committed =
        raid_commitment_options(&config, &battle, &edges, hold, &mut plan, false).unwrap();
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0].target, Some(2));
    assert_ne!(committed[0].edge, hold);
}

#[test]
fn raid_ranker_cannot_cash_out_while_the_native_plan_continues() {
    let (mut config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 2, 3, 0),
        building("factory", [38, 25], 1, 1),
        building("barracks", [25, 38], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let edges = self_play_candidates(&config, &battle, SelfPlaySide::Attack);
    assert!(
        edges
            .iter()
            .any(|edge| edge.action == SelfPlayAction::Finish)
    );
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let options = raid_commitment_options(
        &config,
        &battle,
        &edges,
        hold,
        &mut RaidAttackPlan::default(),
        false,
    )
    .unwrap();
    assert!(options.len() > 1);
    assert!(
        options
            .iter()
            .all(|option| option.intent == RaidIntent::Building)
    );
}

#[test]
fn raid_attack_banks_the_payout_when_the_position_returns() {
    let (mut config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 2, 3, 0),
        building("factory", [42, 42], 1, 1),
        building("barracks", [45, 50], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let edges = self_play_candidates(&config, &battle, SelfPlaySide::Attack);
    let hold = edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let options = raid_commitment_options(
        &config,
        &battle,
        &edges,
        hold,
        &mut RaidAttackPlan::default(),
        true,
    )
    .unwrap();
    assert_eq!(options.len(), 1);
    let action = edges[options[0].edge].action;
    assert_eq!(action, SelfPlayAction::Finish);
    self_play_apply(&config, &mut battle, SelfPlaySide::Attack, action).unwrap();
    assert_eq!(raid_official_payout(&config, &battle).unwrap().stars, 1);
}

#[test]
fn two_star_routes_plan_before_an_exact_repeat_only_when_enabled() {
    let mut hq = building("headquarters", [32, 25], 1, 1);
    hq.id = 1000;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 2, 3, 0),
        hq,
        building("last", [37, 25], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let model = RaidAttackModel::from_checkpoints(
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.json"),
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.leaf"),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let new_session = || RaidAttackSession::from_config(config.clone());
    let mut candidate = new_session().with_two_star_routes().unwrap();
    for stars in 0..=1 {
        board.pvp.as_mut().unwrap().headquarters_destroyed = stars == 1;
        board.units[0].x += 1.;
        assert_eq!(board.pvp_score().unwrap().stars, stars);
        candidate.decide(&model, &board, deadline).unwrap();
        assert!(candidate.plan.visited.is_empty());
    }
    board.units[1].hp = 0;
    assert_eq!(board.pvp_score().unwrap().stars, 2);
    assert!(board.pvp_can_finish());
    let mut stock = new_session();
    stock.decide(&model, &board, deadline).unwrap();
    assert!(stock.plan.visited.is_empty());
    candidate.decide(&model, &board, deadline).unwrap();
    assert!(!candidate.plan.visited.is_empty());
    assert!(candidate.with_two_star_routes().is_err());

    stock.decide(&model, &board, deadline).unwrap();
    assert!(!stock.plan.visited.is_empty());
    assert!(matches!(
        stock.decide(&model, &board, deadline).unwrap(),
        crate::mission::Command::FinishPvp
    ));
}

#[test]
fn raid_forecast_branches_are_order_independent_and_stop_on_terminal() {
    let mut hq = building("headquarters", [28, 25], 1, 1);
    hq.id = 1000;
    hq.hp = 1;
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 6, 4, 3, 0),
        hq,
        troop("guard", false, [25, 27], 8, 3, 3, 2, 0),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let model = RaidAttackModel::from_checkpoints(
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.json"),
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.leaf"),
    )
    .unwrap();
    let menu = self_play_candidates(&config, &board, SelfPlaySide::Attack);
    let hit = menu
        .iter()
        .position(|e| matches!(e.action, SelfPlayAction::Shot { target: 1, .. }))
        .unwrap();
    let walk = menu
        .iter()
        .position(|e| matches!(e.action, SelfPlayAction::Move { .. }))
        .unwrap();
    let session = RaidAttackSession::from_config(config);
    let preview = |indices: &[usize]| session.forecast_candidates(&model, &board, indices);
    let a = preview(&[hit, walk]).unwrap();
    let b = preview(&[walk, hit]).unwrap();
    assert_eq!(a["rows"][0], b["rows"][1]);
    assert_eq!(a["rows"][1], b["rows"][0]);
    assert_eq!(a["input"]["actions"].as_array().unwrap().len(), menu.len());
    let terminal = &a["rows"][0];
    // The last building still allows one garrison reply before settlement.
    assert_eq!(terminal["after"][2], 3.);
    assert_eq!(terminal["after"][0], 0.);
    assert_eq!(terminal["answered"][0], 1.);
    assert_eq!(terminal["continued"], terminal["answered"]);
    assert!(!terminal["reply"].is_null() && terminal["follow"].is_null());
    assert!(!a["rows"][1]["reply"].is_null());
    assert!(!a["rows"][1]["follow"].is_null());
    assert!(session.history.is_empty());
    assert!(preview(&[]).is_err());
    assert!(preview(&[menu.len()]).is_err());
    assert!(preview(&[walk; 9]).is_err());
}

#[test]
fn raid_root_budget_changes_visits_without_changing_the_input_or_depth_limit() {
    let mut hq = building("headquarters", [28, 25], 1, 25);
    hq.id = 1000;
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 6, 2, 3, 0),
        troop("support", true, [25, 24], 9, 6, 2, 3, 0),
        hq,
        building("other", [25, 28], 1, 25),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let model = RaidAttackModel::from_checkpoints(
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.json"),
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.leaf"),
    )
    .unwrap();
    let mut player = RaidAttackSession::from_config(config);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    assert!(
        player
            .decide_with_root_budget(&model, &board, deadline, 0, &mut |_| panic!())
            .is_err()
    );
    let expired = std::time::Instant::now();
    assert!(
        player
            .decide_with_root_budget(&model, &board, expired, 256, &mut |_| Ok(None))
            .is_err()
    );
    assert!(player.history.is_empty());
    let mut menu = None;
    let mut policy = |input: serde_json::Value| {
        let n = input["actions"].as_array().unwrap().len();
        assert!(n > 2);
        if let Some(original) = &menu {
            assert_eq!(original, &input);
        } else {
            menu = Some(input);
        }
        let mut weights = vec![1.0; n];
        weights[1] = 3.0;
        weights[2] = 3.0;
        Ok(Some(weights))
    };
    let (cmd, counts) = player
        .clone()
        .decide_with_root_policy(&model, &board, deadline, &mut policy)
        .unwrap();
    let mut previous = vec![0; counts.len()];
    for budget in [1, 32, 256] {
        let (actual, r) = player
            .clone()
            .decide_with_root_budget(&model, &board, deadline, budget, &mut policy)
            .unwrap();
        assert_eq!(r.visits.len(), counts.len());
        assert_eq!(r.means.len(), r.visits.len());
        assert_eq!(r.visits.iter().sum::<usize>(), budget);
        assert_eq!(r.depths.len(), SELF_PLAY_DEPTH + 1);
        assert_eq!(r.depths.iter().sum::<usize>(), budget);
        assert!(r.cutoffs <= r.depths[SELF_PLAY_DEPTH]);
        assert!(r.visits[r.search_index.unwrap()] > 0);
        assert_eq!(r.proposal.unwrap().0, 1);
        for ((&n, q), old) in r.visits.iter().zip(r.means).zip(previous) {
            assert!(n >= old);
            assert_eq!(q.is_some(), n > 0);
            assert!(q.is_none_or(f64::is_finite));
        }
        if budget == 32 {
            assert_eq!(counts, r.visits);
            assert_eq!(
                serde_json::to_value(&cmd).unwrap(),
                serde_json::to_value(actual).unwrap()
            );
        }
        previous = r.visits;
    }
}

#[test]
fn raid_root_policy_reads_the_legal_menu_before_search_and_keeps_the_budget() {
    let mut hq = building("headquarters", [28, 25], 1, 25);
    hq.id = 1000;
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 6, 2, 3, 0),
        troop("support", true, [25, 24], 9, 6, 2, 3, 0),
        hq,
        building("other", [25, 28], 1, 25),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let model = RaidAttackModel::from_checkpoints(
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.json"),
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.leaf"),
    )
    .unwrap();
    let mut player = RaidAttackSession::from_config(config);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let original = player.clone().decide(&model, &board, deadline).unwrap();
    let mut menu = None;
    let (control, first) = player
        .clone()
        .decide_with_root_policy(&model, &board, deadline, &mut |input| {
            assert!(input.get("visits").is_none());
            assert_eq!(input["phase"], "regular");
            assert_eq!(input["energy"], board.energy);
            assert!(menu.replace(input).is_none());
            Ok(None)
        })
        .unwrap();
    assert_eq!(
        serde_json::to_value(control).unwrap(),
        serde_json::to_value(original).unwrap()
    );
    let board_input = menu.unwrap();
    let n = board_input["actions"].as_array().unwrap().len();
    assert_eq!(first.len(), n);
    assert_eq!(first.iter().sum::<usize>(), 32);
    for weights in [
        vec![],
        vec![0.0; n],
        vec![-1.0; n],
        vec![f64::NAN; n],
        vec![f64::INFINITY; n],
        vec![1.0; n + 1],
    ] {
        assert!(
            player
                .decide_with_root_policy(&model, &board, deadline, &mut |_| Ok(Some(
                    weights.clone()
                )))
                .is_err()
        );
        assert!(player.history.is_empty());
    }
    let i = first.iter().enumerate().min_by_key(|(_, v)| *v).unwrap().0;
    let (_, second) = player
        .decide_with_root_policy(&model, &board, deadline, &mut |input| {
            assert_eq!(input, board_input);
            let mut weights = vec![0.0; n];
            weights[i] = 3.0;
            Ok(Some(weights))
        })
        .unwrap();
    assert_eq!(second.iter().sum::<usize>(), 32);
    assert!(second[i] > first[i]);
}

#[test]
fn raid_candidates_spend_the_original_budget_and_only_accept_searched_actions() {
    let mut hq = building("headquarters", [28, 25], 1, 25);
    hq.id = 1000;
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 6, 2, 3, 0),
        troop("support", true, [25, 24], 9, 6, 2, 3, 0),
        hq,
        building("other", [25, 28], 1, 25),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let model = RaidAttackModel::from_checkpoints(
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.json"),
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.leaf"),
    )
    .unwrap();
    let mut player = RaidAttackSession::from_config(config.clone());
    let mut other = player.clone();
    let now = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let mut command = None;
    let played = player
        .decide_with_candidates(&model, &board, now, &mut |root| {
            let visits = root["visits"].as_array().unwrap();
            assert_eq!(
                visits.iter().map(|r| r[1].as_u64().unwrap()).sum::<u64>(),
                32
            );
            let choices = root["choices"].as_array().unwrap();
            assert!(choices.len() >= 2);
            for r in choices {
                assert!(
                    visits
                        .iter()
                        .any(|v| v[0] == r["index"] && v[1] == r["visits"])
                );
            }
            let alt = &choices[1];
            assert!(alt["visits"].as_u64().unwrap() >= 2);
            command = Some(alt["command"].clone());
            Ok(Some(alt["index"].as_u64().unwrap() as usize))
        })
        .unwrap();
    assert_eq!(serde_json::to_value(played).unwrap(), command.unwrap());
    assert!(player.plan.visited.is_empty());
    assert!(other.history.is_empty());
    assert!(
        other
            .decide_with_candidates(&model, &board, now, &mut |_| Ok(Some(usize::MAX)))
            .is_err()
    );
}

#[test]
fn raid_move_proposal_keeps_two_cells_without_extra_visits() {
    let mut hq = building("headquarters", [28, 25], 1, 25);
    hq.id = 1000;
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 6, 2, 3, 0),
        troop("support", true, [25, 24], 9, 6, 2, 3, 0),
        hq,
        building("other", [25, 28], 1, 25),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let model = RaidAttackModel::from_checkpoints(
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.json"),
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.leaf"),
    )
    .unwrap();
    let menu = self_play_candidates(&config, &board, SelfPlaySide::Attack);
    let moves: Vec<_> = (0..menu.len())
        .filter(|&i| matches!(menu[i].action, SelfPlayAction::Move { .. }))
        .collect();
    let session = RaidAttackSession::from_config(config);
    let run = |rank: Option<&[usize]>| {
        let mut player = session.clone();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        let mut event = serde_json::Value::Null;
        let mut review = |e| {
            event = e;
            Ok(None)
        };
        let cmd = if let Some(rank) = rank {
            player.decide_with_move_proposals(&model, &board, deadline, rank, &mut review)?
        } else {
            player.decide_with_candidates(&model, &board, deadline, &mut review)?
        };
        Ok::<_, String>((serde_json::json!(cmd), event))
    };
    let input = session.move_proposal_input(&board).unwrap();
    assert!(session.history.is_empty());
    let mut invalid = board.clone();
    invalid.phase = "placement".into();
    assert!(session.move_proposal_input(&invalid).is_err());
    let original = run(None).unwrap();
    assert_eq!(input, original.1["input"]);
    assert_eq!(original, run(Some(&[])).unwrap());
    assert!(original.1.get("proposal").is_none());
    let (cmd, event) = run(Some(&moves)).unwrap();
    assert_eq!(original.1["first"], event["first"]);
    assert_eq!(original.1["input"], event["input"]);
    assert_eq!(cmd, event["choices"][0]["command"]);
    let p = event["proposal"].as_u64().unwrap() as usize;
    let cells: Vec<_> = event["choices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| {
            let i = o["index"].as_u64().unwrap() as usize;
            raid_candidate_group(menu[i].action) == raid_candidate_group(menu[p].action)
        })
        .collect();
    assert!(cells.len() >= 2);
    assert!(
        cells
            .iter()
            .any(|o| o["index"] == p && o["visits"].as_u64().unwrap() >= 2)
    );
    assert!(
        cells
            .iter()
            .any(|o| o["index"] != p && o["visits"].as_u64().unwrap() >= 2)
    );
    assert_eq!(
        event["visits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r[1].as_u64().unwrap())
            .sum::<u64>(),
        32
    );
    assert!(run(Some(&[menu.len()])).is_err());
    let other = (0..menu.len()).find(|i| !moves.contains(i)).unwrap();
    assert!(run(Some(&[other])).is_err());
}

#[test]
fn raid_destination_retains_the_tree_mover_and_the_fire_order() {
    let mut hq = building("headquarters", [37, 25], 1, 25);
    hq.id = 1000;
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 6, 2, 3, 0),
        troop("support", true, [25, 24], 9, 6, 2, 3, 0),
        hq,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let model = RaidAttackModel::from_checkpoints(
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.json"),
        include_bytes!("../../../../../server/models/attack-evo18-p3-v9/player.actor.leaf"),
    )
    .unwrap();
    let session = RaidAttackSession::from_config(config.clone());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let original = session
        .clone()
        .decide_with_candidates(&model, &board, deadline, &mut |_| Ok(None))
        .unwrap();
    let mut winner = None;
    let shadow = session
        .clone()
        .decide_with_destination(&model, &board, deadline, &mut |event| {
            assert_eq!(event["budget"], 32);
            assert_eq!(event["input"], session.move_proposal_input(&board)?);
            winner = event["winner"].as_u64().map(|n| n as usize);
            Ok(None)
        })
        .unwrap();
    assert_eq!(serde_json::json!(original), serde_json::json!(shadow));
    let winner = winner.expect("expected a movement before firing range");
    let edges = self_play_candidates(&config, &board, SelfPlaySide::Attack);
    let group = |i: usize| raid_candidate_group(edges[i].action);
    let second = (0..edges.len())
        .find(|&i| i != winner && group(i) == group(winner))
        .unwrap();
    let other = (0..edges.len())
        .find(|&i| group(i).0 == 0 && group(i) != group(winner))
        .unwrap();
    let change = |i| {
        session
            .clone()
            .decide_with_destination(&model, &board, deadline, &mut |_| Ok(Some(i)))
    };
    let expected = RaidAttackSession::command(&board, edges[second].action);
    assert_eq!(
        serde_json::json!(change(second).unwrap()),
        serde_json::json!(expected)
    );
    assert!(change(other).is_err());
    assert!(change(usize::MAX).is_err());
    let mut near = building("headquarters", [26, 25], 1, 1);
    near.id = 1000;
    let (mut cfg, target) = lab_fixture(vec![troop("gun", true, [25, 25], 9, 6, 2, 3, 0), near]);
    cfg.lab_objective = Some(LabObjective::Pvp);
    cfg.lab_rollout = true;
    cfg.lab_split_turns = true;
    let firing = RaidAttackSession::from_config(cfg);
    let shot = firing
        .clone()
        .decide_with_candidates(&model, &target, deadline, &mut |_| Ok(None))
        .unwrap();
    let unchanged = firing
        .clone()
        .decide_with_destination(&model, &target, deadline, &mut |_| {
            panic!("a shot has no movement choice")
        })
        .unwrap();
    assert!(serde_json::json!(shot).get("Attack").is_some());
    assert_eq!(serde_json::json!(shot), serde_json::json!(unchanged));
}

#[test]
fn raid_attack_plan_uses_a_legal_route_around_a_blocked_headquarters_lane() {
    let mut wall = building("wall", [28, 25], 1, 7);
    wall.id = 3001;
    let mut headquarters = building("headquarters", [37, 25], 1, 1);
    headquarters.id = 1000;
    let (mut config, mut battle) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 2, 3, 0),
        wall,
        headquarters,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    let edges = self_play_candidates(&config, &battle, SelfPlaySide::Attack);
    let baseline = edges
        .iter()
        .position(|e| e.action == SelfPlayAction::Hold)
        .unwrap();
    let mut planner = RaidAttackPlan::default();
    let selected = planner.choose(&config, &battle, &edges, baseline).unwrap();
    let SelfPlayAction::Move { actor: 0, cell } = edges[selected].action else {
        panic!("Expected an approach to headquarters");
    };
    assert_ne!(cell[1], 25);
    assert_eq!(planner.target, Some(2));
    self_play_apply(
        &config,
        &mut battle,
        SelfPlaySide::Attack,
        edges[selected].action,
    )
    .unwrap();
    assert_eq!(battle.units[0].cell(), cell);
}

include!("board_phase.rs");

#[test]
fn board_teacher_records_geometry_destinations_and_attacker_payoffs() {
    let (mut config, battle) = lab_fixture(vec![
        troop("raider", true, [24, 25], 9, 4, 4, 2, 0),
        troop("guard", false, [30, 25], 10, 5, 3, 0, 0),
    ]);
    let mission = config.missions.get_mut(crate::online::RAID).unwrap();
    mission.fog = [20, 24, 12, 4];
    mission.map_data.push([31, 27, 7000]);
    let actions = [
        SelfPlayAction::Move {
            actor: 0,
            cell: [25, 25],
        },
        SelfPlayAction::Move {
            actor: 0,
            cell: [26, 25],
        },
        SelfPlayAction::Hold,
    ];
    let input = board_teacher_input(&config, &battle, SelfPlaySide::Attack, actions);
    let reversed = board_teacher_input(&config, &battle, SelfPlaySide::Defence, actions);
    assert_eq!(input.shape, [4, 12]);
    assert_eq!(input.terrain.as_bytes()[47], b'2');
    assert_eq!(
        input.actions,
        [[2, 1, 0, 5, 1], [2, 1, 0, 6, 1], [0, 0, 0, -1, -1]]
    );
    assert_eq!(&input.units[0][..2], &[4., 1.]);
    assert_eq!(input.units, reversed.units);
    assert_eq!(input.globals[0], 1.);
    assert_eq!(reversed.globals[0], 0.);
    let payout = [-200, 30, 60, 90];
    assert_eq!(self_play_expected_honor([1., 0., 0., 0.], payout), -1.);
    assert_eq!(self_play_expected_honor([0., 0., 0., 1.], payout), 0.45);
}

#[test]
fn mobility_distinguishes_a_second_move_exit_from_a_dead_end() {
    let mut raider = troop("raider", true, [23, 25], 9, 4, 4, 2, 0);
    raider.heavy = true;
    let mut guard = troop("guard", false, [22, 25], 10, 5, 3, 0, 0);
    guard.heavy = true;
    let (mut config, mut board) = lab_fixture(vec![raider, guard]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    board.energy = 1;
    config.missions.get_mut(crate::online::RAID).unwrap().fog = [20, 25, 8, 1];
    let simple = self_play_value_features(&board, SelfPlaySide::Attack);
    let open_patches = pvp_value_patches(&config, &board);
    let open = self_play_mobility_features(&config, &board, SelfPlaySide::Attack);
    assert_eq!(open[0], 0.);
    assert!(open[1] > 0.);
    let geometry = self_play_geometry_features(&config, &board, SelfPlaySide::Attack);
    assert_eq!(&geometry[..8], &open);
    assert_eq!(&geometry[8..], &[0., 1. / 6., 0., 0.]);
    // All possible replies to this five-action win. The stationary gun can
    // shoot once before the raider reaches x=26, where only the raider has range.
    let shoot = SelfPlayAction::Shot {
        actor: 0,
        target: 1,
    };
    let mut lines = vec![board.clone()];
    for action in [
        SelfPlayAction::Move {
            actor: 0,
            cell: [25, 25],
        },
        SelfPlayAction::Move {
            actor: 0,
            cell: [26, 25],
        },
        shoot,
        shoot,
        shoot,
    ] {
        let mut next = Vec::new();
        for mut pos in lines {
            self_play_apply(&config, &mut pos, SelfPlaySide::Attack, action).unwrap();
            if let Some(v) = self_play_terminal(&pos) {
                assert_eq!(v, 1.);
                continue;
            }
            for edge in self_play_candidates(&config, &pos, SelfPlaySide::Defence) {
                let mut after = pos.clone();
                self_play_apply(&config, &mut after, SelfPlaySide::Defence, edge.action).unwrap();
                assert!(self_play_terminal(&after).is_none());
                next.push(after);
            }
        }
        lines = next;
    }
    assert!(lines.is_empty());
    board.units[0].x = 21.;
    assert_ne!(
        open_patches[0].data,
        pvp_value_patches(&config, &board)[0].data
    );
    let closed = self_play_mobility_features(&config, &board, SelfPlaySide::Attack);
    let geometry = self_play_geometry_features(&config, &board, SelfPlaySide::Attack);
    assert_eq!(&geometry[..8], &closed);
    assert_eq!(&geometry[8..], &[0.; 4]);
    assert_eq!(
        simple,
        self_play_value_features(&board, SelfPlaySide::Attack)
    );
    assert_eq!(&closed[..4], &[0., 0., 1. / 6., 1. / 6.]);
    let reversed = self_play_mobility_features(&config, &board, SelfPlaySide::Defence);
    assert_eq!(&closed[..4], &reversed[4..]);
    // After any first move a shot leaves the trapped raider unable to
    // survive the next reply, even when it spends both actions shooting.
    for edge in self_play_candidates(&config, &board, SelfPlaySide::Attack) {
        let mut pos = board.clone();
        self_play_apply(&config, &mut pos, SelfPlaySide::Attack, edge.action).unwrap();
        self_play_apply(
            &config,
            &mut pos,
            SelfPlaySide::Defence,
            SelfPlayAction::Shot {
                actor: 1,
                target: 0,
            },
        )
        .unwrap();
        assert_eq!(
            self_play_proven_finish(&config, &pos, SelfPlaySide::Attack, 2, &BTreeMap::new())
                .unwrap(),
            Some(-1)
        );
    }
}

#[test]
fn proven_finish_requires_a_winning_reply_after_every_legal_action() {
    let (mut config, mut board) = lab_fixture(vec![
        troop("trapped", true, [21, 25], 1, 1, 1, 1, 0),
        troop("shooter", false, [23, 25], 10, 5, 4, 1, 0),
    ]);
    config.missions.get_mut(crate::online::RAID).unwrap().fog = [20, 25, 6, 1];
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    board.energy = 1;
    let proof =
        |side, ply, seen: &_| self_play_proven_finish(&config, &board, side, ply, seen).unwrap();
    let empty = BTreeMap::new();
    assert_eq!(proof(SelfPlaySide::Defence, 1, &empty), Some(1));
    assert_eq!(proof(SelfPlaySide::Attack, 2, &empty), Some(-1));
    assert_eq!(
        proof(SelfPlaySide::Attack, SELF_PLAY_PLY_LIMIT - 1, &empty),
        None
    );
    let repeats = BTreeMap::from([(self_play_position(&board, SelfPlaySide::Defence), 2)]);
    assert_eq!(proof(SelfPlaySide::Attack, 2, &repeats), None);
}

#[test]
fn value_relations_keep_support_with_the_target_it_can_hit() {
    let (_, mut board) = lab_fixture(vec![
        raid_headquarters(),
        troop("raider", true, [60, 60], 9, 4, 4, 3, 0),
        troop("support", true, [60, 61], 6, 4, 4, 2, 0),
        troop("guard", false, [63, 60], 7, 3, 3, 2, 0),
    ]);
    let [attack, defence] = self_play_value_relation_rows(&board, SelfPlaySide::Attack);
    assert_eq!(attack.len(), 4);
    assert_eq!(defence.len(), 2);
    assert_eq!(attack[0][14], 4. / 16.);
    assert_eq!(attack[0][15], 1.);
    assert_eq!(attack[1][18], 1.);
    let flipped = self_play_value_relation_rows(&board, SelfPlaySide::Defence);
    assert_eq!(flipped, [defence, attack]);

    board.units[2].x = 52.;
    let [attack, _] = self_play_value_relation_rows(&board, SelfPlaySide::Attack);
    assert_eq!(attack[0][14], 0.);
    assert_eq!(attack[0][15], 0.);
}

#[test]
fn finish_routes_cross_a_distant_detour_and_can_exclude_a_threatened_gap() {
    let hq = building("headquarters", [30, 25], 1, 1);
    let mut grid = vec![CollisionCell::Blocked(7000); (GRID * GRID) as usize];
    for x in 20..=29 {
        grid[idx(x, 25)] = CollisionCell::Free;
    }
    grid[idx(25, 25)] = CollisionCell::Blocked(7000);
    grid[idx(25, 26)] = CollisionCell::Free;
    let start = idx(20, 25);
    assert_eq!(finish_route_field(&grid, &hq, 0, 1, &[])[start], 9);
    let mut threatened = vec![false; grid.len()];
    threatened[idx(25, 26)] = true;
    assert_eq!(
        finish_route_field(&grid, &hq, 0, 1, &threatened)[start],
        u16::MAX
    );
}

#[test]
fn predicted_finish_breaks_close_attacking_choices_without_selecting_a_bad_trade() {
    let (config, board) = lab_fixture(vec![
        raid_headquarters(),
        troop("raider", true, [60, 60], 9, 4, 4, 3, 0),
    ]);
    let mut inputs = vec![0.; SELF_PLAY_VALUE_INPUTS];
    inputs[28] = 1.;
    let mut model = LabSelfPlayValue::load(
        &std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("training/matchups/value.json"),
    )
    .unwrap();
    model.finish_time = Some(SelfPlayFinishTime {
        routes: false,
        bias: 0.,
        hidden: vec![SelfPlayPolicyNeuron {
            weights: inputs,
            bias: 0.,
            output: 1.,
        }],
    });
    let edges = [(20, 0.69, 40), (14, 0.64, 34), (18, 0.25, 4)]
        .into_iter()
        .map(|(visits, score, hp)| {
            let mut after = board.clone();
            after.units[0].hp = hp;
            after.units[0].hp_max = 40;
            SelfPlayEdge {
                visits,
                total: visits as f64 * score,
                transition: Some(SelfPlayTransition::Position(Box::new(SelfPlayChild {
                    key: self_play_position(&after, SelfPlaySide::Defence),
                    battle: after.into(),
                    node: SelfPlayNode::default(),
                }))),
                ..SelfPlayEdge::new(SelfPlayAction::Hold, 0.)
            }
        })
        .collect();
    let root = SelfPlayNode {
        edges,
        ..SelfPlayNode::default()
    };
    assert_eq!(
        self_play_tempo_choice(&config, SelfPlaySide::Attack, &root, 0, Some(&model)),
        1
    );
    assert_eq!(
        self_play_tempo_choice(&config, SelfPlaySide::Defence, &root, 0, Some(&model)),
        0
    );
}

#[test]
fn certified_policy_win_survives_replies_or_disappears_when_the_enemy_can_escape() {
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [22, 25], 9, 4, 2, 0, 0),
        troop("guard", false, [24, 25], 7, 5, 2, 0, 0),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    board.energy = 1;
    let side = SelfPlaySide::Attack;
    let (root, _) = self_play_root(
        &config,
        &board,
        side,
        Default::default(),
        None,
        false,
        &mut SelfPlayRng(0),
    );
    let mut history = BTreeMap::from([(self_play_position(&board, side), 1)]);
    let original_history = history.clone();
    assert_eq!(
        self_play_proven_actions(&config, &board, side, &root, &mut history, 1).unwrap(),
        None
    );
    let (depth, actions) = self_play_proven_actions(&config, &board, side, &root, &mut history, 3)
        .unwrap()
        .unwrap();
    assert_eq!(depth, 3);
    let shot = SelfPlayAction::Shot {
        actor: 0,
        target: 1,
    };
    assert_eq!(
        actions
            .iter()
            .map(|&i| root.edges[i].action)
            .collect::<Vec<_>>(),
        [shot]
    );
    assert_eq!(history, original_history);

    let position = SelfPlayPolicyPosition::new(&board, side);
    let spatial = SpatialPolicyContext::new(&config, &position);
    let inputs = spatial.features(&position, shot);
    assert_eq!(
        inputs[..ENTITY_POLICY_INPUTS],
        spatial.entities.features(&position, shot)
    );
    assert_eq!(
        &inputs[ENTITY_POLICY_INPUTS + 60..][..5],
        &[0.5, 0., 1., 1. / 6., 1. / 6.]
    );

    board.units[1].speed = 1;
    let (root, _) = self_play_root(
        &config,
        &board,
        side,
        Default::default(),
        None,
        false,
        &mut SelfPlayRng(0),
    );
    assert_eq!(
        self_play_proven_actions(&config, &board, side, &root, &mut history, 3).unwrap(),
        None
    );
    assert_eq!(history, original_history);
}

#[test]
fn self_play_adaptive_search_extends_close_choices_and_stops_on_a_win() {
    let mut node = SelfPlayNode {
        visits: 32,
        edges: vec![
            SelfPlayEdge::new(SelfPlayAction::Hold, 0.),
            SelfPlayEdge::new(
                SelfPlayAction::Shot {
                    actor: 0,
                    target: 1,
                },
                0.,
            ),
        ],
        ..Default::default()
    };
    for edge in &mut node.edges {
        edge.visits = 16;
    }
    assert!(node.needs_more_search(SelfPlaySide::Defence, false, true));
    node.edges[0].visits = 31;
    node.edges[1].visits = 1;
    assert!(!node.needs_more_search(SelfPlaySide::Defence, false, true));
    assert!(node.needs_more_search(SelfPlaySide::Defence, true, true));
    node.edges[0].transition = Some(SelfPlayTransition::Terminal(-1.));
    assert!(!node.needs_more_search(SelfPlaySide::Defence, true, true));
}

#[test]
fn self_play_returns_are_discounted_once_per_ply() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 2, 1, 1, 2, 0),
        troop("guard", false, [50, 48], 5, 4, 3, 2, 0),
    ]);
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let value = LabSelfPlayValue {
        format: "warzone-self-play-value-v2".into(),
        training_battles: 1,
        hidden: vec![],
        output_bias: [0.; 3],
        reply_threat: None,
        relation_encoder: vec![],
        unit_encoder: vec![],
        ply_discount: Some(0.9),
        finish_time: None,
        pvp_head: None,
        pvp_withdrawal_head: None,
        pvp_objective_head: None,
        raid_plan_head: None,
        pvp_siege_head: None,
        board_teacher: None,
        board_teacher_value_only: false,
        board_teacher_root_policy: false,
        board_teacher_policy_residual: false,
        teacher_worker: None,
    };
    let shot = || {
        SelfPlayEdge::new(
            SelfPlayAction::Shot {
                actor: 1,
                target: 0,
            },
            0.,
        )
    };
    let mut after_hold = board.clone();
    self_play_apply(
        &config,
        &mut after_hold,
        SelfPlaySide::Attack,
        SelfPlayAction::Hold,
    )
    .unwrap();
    let mut hold = SelfPlayEdge::new(SelfPlayAction::Hold, 0.);
    hold.transition = Some(SelfPlayTransition::Position(Box::new(SelfPlayChild {
        key: self_play_position(&after_hold, SelfPlaySide::Defence),
        battle: after_hold.clone().into(),
        node: SelfPlayNode {
            ready: true,
            edges: vec![shot()],
            ..Default::default()
        },
    })));
    let mut history = BTreeMap::new();
    let mut search = SelfPlaySearch {
        config: &config,
        history: &mut history,
        value: Some(&value),
        reply_policy: None,
        verify_replies: false,
        solve_terminal: false,
        gumbel_interior: false,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    };
    let mut immediate = SelfPlayNode {
        edges: vec![shot()],
        ..Default::default()
    };
    let mut delayed = SelfPlayNode {
        edges: vec![hold],
        ..Default::default()
    };
    let direct = immediate
        .visit(0, &after_hold, SelfPlaySide::Defence, 1, &mut search)
        .unwrap();
    let two_plies = delayed
        .visit(0, &board, SelfPlaySide::Attack, 2, &mut search)
        .unwrap();
    assert_eq!(direct, -0.9);
    assert!((two_plies + 0.81).abs() < 1e-12);
}

#[test]
fn reply_threat_checks_a_legal_capture_only_on_the_first_attack_reply() {
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 8, 6, 4, 2, 0),
        troop("guard", false, [51, 48], 5, 1, 2, 2, 0),
    ]);
    board.energy = 1;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let shot = SelfPlayAction::Shot {
        actor: 0,
        target: 1,
    };
    let trace = |board: &Battle, threshold, depth, verify_replies| {
        let value = LabSelfPlayValue {
            format: "warzone-self-play-value-v2".into(),
            training_battles: 1,
            hidden: vec![],
            output_bias: [0.; 3],
            relation_encoder: vec![],
            unit_encoder: Vec::new(),
            ply_discount: None,
            finish_time: None,
            pvp_head: None,
            pvp_withdrawal_head: None,
            pvp_objective_head: None,
            raid_plan_head: None,
            pvp_siege_head: None,
            board_teacher: None,
            board_teacher_value_only: false,
            board_teacher_root_policy: false,
            board_teacher_policy_residual: false,
            teacher_worker: None,
            reply_threat: Some(SelfPlayReplyThreat {
                hidden: vec![],
                threshold,
            }),
        };
        let mut history = BTreeMap::new();
        let mut search = SelfPlaySearch {
            config: &config,
            history: &mut history,
            value: Some(&value),
            reply_policy: None,
            gumbel_interior: false,
            verify_replies,
            solve_terminal: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
            recorded_history: None,
        };
        let mut node = SelfPlayNode::default();
        let score = node
            .search(board, SelfPlaySide::Attack, depth, &mut search)
            .unwrap();
        assert!(history.is_empty());
        (
            score,
            node.edges
                .iter()
                .filter(|e| e.visits > 0)
                .map(|e| e.action)
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        trace(&board, -1., SELF_PLAY_DEPTH - 1, false),
        (1., vec![shot])
    );
    assert!(trace(&board, 1., SELF_PLAY_DEPTH - 1, false).1.is_empty());
    assert!(trace(&board, -1., SELF_PLAY_DEPTH - 2, false).1.is_empty());
    let line = [SelfPlayAction::Hold, shot];
    let replay = self_play_review_line(
        &config,
        board.clone(),
        SelfPlaySide::Defence,
        BTreeMap::new(),
        &line,
        None,
        None,
    )
    .unwrap();
    assert_eq!(replay["attacker_value"], 1.);
    assert_eq!(replay["legal_actions"], json!([]));
    assert!(
        self_play_review_line(
            &config,
            board.clone(),
            SelfPlaySide::Defence,
            BTreeMap::new(),
            &[shot],
            None,
            None
        )
        .is_err()
    );
    let mut opening = board.clone();
    opening.energy = 0;
    let immediate = self_play_review_line(
        &config,
        opening,
        SelfPlaySide::Attack,
        BTreeMap::new(),
        &[shot],
        None,
        None,
    )
    .unwrap();
    assert_eq!(immediate["attacker_value"], 1.);
    board.units[1].hp = 7;
    assert!(trace(&board, -1., SELF_PLAY_DEPTH - 1, false).1.is_empty());
    assert_eq!(trace(&board, 1., SELF_PLAY_DEPTH - 1, true).1, vec![shot]);
    assert!(trace(&board, 1., SELF_PLAY_DEPTH - 2, true).1.is_empty());
}

#[test]
fn value_fork_uses_the_attacking_outcome_and_respects_the_original_turn_limit() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 8, 6, 4, 2, 0),
        troop("guard", false, [51, 48], 5, 1, 2, 2, 0),
    ]);
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let history = BTreeMap::from([(self_play_position(&board, SelfPlaySide::Defence), 1)]);
    let value = LabSelfPlayValue {
        format: "warzone-self-play-value-v2".into(),
        training_battles: 1,
        hidden: vec![],
        output_bias: [0.; 3],
        relation_encoder: vec![],
        unit_encoder: Vec::new(),
        ply_discount: None,
        finish_time: None,
        pvp_head: None,
        pvp_withdrawal_head: None,
        pvp_objective_head: None,
        raid_plan_head: None,
        pvp_siege_head: None,
        board_teacher: None,
        board_teacher_value_only: false,
        board_teacher_root_policy: false,
        board_teacher_policy_residual: false,
        teacher_worker: None,
        reply_threat: None,
    };
    let policy = LabSelfPlayPolicy {
        format: "warzone-self-play-policy-v2".into(),
        training_battles: 1,
        hidden: PolicyLayer::default(),
        finish_head: None,
        sustained_fire_head: None,
    };
    let play = |history: &BTreeMap<SelfPlayPosition, u8>, ply| {
        self_play_value_fork(
            &config,
            board.clone(),
            history,
            SelfPlayFork {
                action: SelfPlayAction::Hold,
                side: SelfPlaySide::Defence,
                ply,
                simulations: 4,
                force_reply: true,
                defender: None,
            },
            (&value, &policy),
        )
        .unwrap()
    };
    let scored = play(&history, 1);
    assert_eq!(scored["attacker_value"], 1.);
    assert_eq!(scored["features"][0], 1.);
    assert_eq!(scored["continuation_plies"], 1);
    assert_eq!(scored["forced_reply"]["shot"]["target"], 1);
    let limited = play(&history, SELF_PLAY_PLY_LIMIT - 1);
    assert_eq!(limited["termination"], "turn_limit");
    assert!(limited["attacker_value"].is_null());
    let mut repeated = history;
    repeated.insert(self_play_position(&board, SelfPlaySide::Attack), 2);
    let drawn = play(&repeated, 3);
    assert_eq!(drawn["attacker_value"], 0.);
    assert_eq!(drawn["termination"], "repetition");
}

#[test]
fn self_play_opening_pairs_preserve_the_immediate_trade() {
    let (mut config, battle) = lab_fixture(vec![
        troop("raider", true, [48, 48], 4, 6, 4, 2, 0),
        troop("support", true, [49, 49], 12, 5, 4, 2, 0),
        troop("guard", false, [52, 48], 4, 4, 4, 2, 0),
    ]);
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let mut root = SelfPlayNode::default();
    root.expand(&config, &battle, SelfPlaySide::Defence);
    let index = |action| {
        root.edges
            .iter()
            .position(|edge| edge.action == action)
            .unwrap()
    };
    let hold = index(SelfPlayAction::Hold);
    let (exposed, pair) = self_play_opening_pair(&config, &battle, &root, hold).unwrap();
    assert!(exposed);
    let [safe, compared] = pair.expect("The guard can escape while keeping the same trade as hold");
    assert_eq!(compared, hold);
    assert!(matches!(
        root.edges[safe].action,
        SelfPlayAction::Move { actor: 2, .. }
    ));
    let shot = index(SelfPlayAction::Shot {
        actor: 2,
        target: 0,
    });
    assert_eq!(
        self_play_opening_pair(&config, &battle, &root, shot).unwrap(),
        (true, None)
    );
}

#[test]
fn self_play_tactical_root_compares_shot_with_withdrawal_and_headquarters_intercept() {
    let guard = raid_armour("guard", false, [47, 47], 6, 4);
    let raider = raid_armour("raider", true, [51, 47], 9, 4);
    let mut artillery = raid_armour("artillery", false, [51, 54], 6, 5);
    artillery.speed = 1;
    let (mut config, battle) = lab_fixture(vec![guard, raider, artillery, raid_headquarters()]);
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Headquarters);
    let side = SelfPlaySide::Defence;
    let shot = SelfPlayAction::Shot {
        actor: 0,
        target: 1,
    };
    let withdrawal = SelfPlayAction::Move {
        actor: 0,
        cell: [46 + OFFSET, 47 + OFFSET],
    };
    let similar = SelfPlayAction::Move {
        actor: 0,
        cell: [46 + OFFSET, 48 + OFFSET],
    };
    let intercept = SelfPlayAction::Move {
        actor: 2,
        cell: [51 + OFFSET, 53 + OFFSET],
    };

    let mut root = SelfPlayNode {
        ready: true,
        edges: vec![
            SelfPlayEdge::new(shot, 3.),
            SelfPlayEdge::new(withdrawal, 2.),
            SelfPlayEdge::new(similar, 1.),
            SelfPlayEdge::new(intercept, 0.),
        ],
        ..Default::default()
    };
    let representatives = self_play_root_representatives(&battle, side, &root.edges, 3);
    assert_eq!(representatives, vec![0, 1, 3]);

    let mut history = BTreeMap::from([(self_play_position(&battle, side), 1)]);
    let mut search = SelfPlaySearch {
        config: &config,
        history: &mut history,
        value: None,
        reply_policy: None,
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: false,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    };
    for index in representatives {
        root.visit(index, &battle, side, 12, &mut search).unwrap();
        root.visit(index, &battle, side, 12, &mut search).unwrap();
        let Some(SelfPlayTransition::Position(child)) = &root.edges[index].transition else {
            panic!("The opponent must get a reply");
        };
        assert_eq!(child.node.visits, 1);
    }
    assert_eq!(root.visits, 6);
}

#[test]
fn self_play_gumbel_halves_actions_and_keeps_the_budget() {
    let schedule = self_play_gumbel_schedule(32, 8);
    assert_eq!(&schedule[..8], &[0; 8]);
    assert_eq!(&schedule[8..16], &[1, 1, 1, 1, 2, 2, 2, 2]);
    assert_eq!(
        &schedule[16..],
        &[3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10]
    );
    assert_eq!(self_play_gumbel_schedule(3, 1), vec![0, 1, 2]);
}

#[test]
fn self_play_gumbel_picks_a_winning_shot_for_either_side() {
    let (mut config, battle) = lab_fixture(vec![
        troop("attacker", true, [48, 48], 2, 2, 3, 2, 0),
        troop("defender", false, [51, 48], 2, 2, 3, 2, 0),
    ]);
    config.lab_split_turns = true;
    for (side, actor, target) in [(SelfPlaySide::Attack, 0, 1), (SelfPlaySide::Defence, 1, 0)] {
        for gumbel_interior in [false, true] {
            let (mut root, _) = self_play_root(
                &config,
                &battle,
                side,
                SelfPlayNode::default(),
                None,
                false,
                &mut SelfPlayRng(1),
            );
            let actions = root.edges.len();
            let schedule = self_play_gumbel_schedule(32, actions.min(8));
            let mut history = BTreeMap::from([(self_play_position(&battle, side), 1)]);
            let mut search = SelfPlaySearch {
                config: &config,
                history: &mut history,
                value: None,
                reply_policy: None,
                gumbel_interior,
                verify_replies: false,
                solve_terminal: false,
                depth_limit: SELF_PLAY_DEPTH,
                depth_trace: None,
                recorded_history: None,
            };
            let selected = root
                .gumbel_root_search(&battle, side, &schedule, &vec![0.; actions], &mut search)
                .unwrap();
            assert_eq!(
                root.edges[selected].action,
                SelfPlayAction::Shot { actor, target }
            );
            assert_eq!(root.visits, 32);
            assert!(root.edges.iter().filter(|edge| edge.visits > 0).count() <= 8);
        }
    }
}

fn learned_move(c: &Config, b: &Battle) -> Option<Decision> {
    let map = b.collisions(c);
    let mut planner = Planner::new(b, &map, b.own());
    let baseline = planner.choose();
    let checkpoint = Checkpoint {
        format: LAB_SEARCH,
        epoch: 32,
        // Version 2, epoch 32, with the training parameters in train_lab.
        weights: [
            1.0541279654976645,
            0.,
            0.,
            -0.39859887364820307,
            -0.3795528501479832,
            0.3973105241736232,
            0.290684429903041,
        ],
        network: None,
        branch_limit: None,
    };
    planner.choose_checkpoint(c, baseline, &checkpoint)
}

#[test]
fn lab_tank_moves_into_a_survivable_lethal_countershot() {
    let (c, b) = lab_fixture(vec![
        raid_armour("tank", false, [53, 45], 10, 3),
        raid_armour("hyena", true, [49, 47], 5, 4),
        raid_headquarters(),
    ]);
    let decision = learned_move(&c, &b).unwrap();
    let Plan::Move(0, ref route) = decision.plan else {
        panic!("Expected the tank to set up a shot: {:?}", decision.reason);
    };
    let end = *route.last().unwrap();
    assert!(
        b.units[1].distance_from(end) <= b.units[0].distance,
        "{end:?}"
    );
    let mut after = b.clone();
    after.queue_garrison_action(Some(decision), vec![]);
    after.execute(&c).unwrap();
    assert!(after.player_attack(&c, 1, 0).unwrap());
    assert!(after.units[0].hp > 0);
    // The tank can fire back once the Hyena ends its optional maneuver.
    assert_eq!(after.maneuvering(), Some("hyena"));
    assert!(after.units[1].hp > 0);
    assert!(after.skip(&c).unwrap());
    assert!(after.units[1].hp <= 0);
}

#[test]
fn lab_tank_withdraws_when_the_approach_would_be_lethal() {
    let (c, b) = lab_fixture(vec![
        raid_armour("tank", false, [53, 45], 4, 3),
        raid_armour("hyena", true, [49, 47], 5, 4),
        raid_headquarters(),
    ]);
    let decision = learned_move(&c, &b).unwrap();
    let Plan::Move(0, route) = decision.plan else {
        panic!(
            "Expected the tank to leave lethal fire: {:?}",
            decision.reason
        );
    };
    assert!(b.units[1].distance_from(*route.last().unwrap()) > b.units[1].distance);
}

#[test]
fn lab_considers_the_last_snipers_escape_before_a_redundant_shot() {
    let mut sniper = troop("sniper", false, [50 + OFFSET, 50 + OFFSET], 1, 2, 5, 2, 11);
    sniper.id = 2017;
    let (c, b) = lab_fixture(vec![
        raid_armour("tank", false, [50, 46], 10, 3),
        sniper,
        raid_armour("hyena", true, [47, 50], 5, 4),
        raid_headquarters(),
        building("blocked approach", [50 + OFFSET, 47 + OFFSET], 5, 1),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    let baseline = planner.choose();
    let branches = planner.lab_branches(&c, baseline, LAB_SEARCH);
    assert!(branches.iter().any(|branch| {
        matches!(branch.decision.as_ref().map(|d| &d.plan), Some(Plan::Move(1, route))
            if b.units[2].distance_from(*route.last().unwrap()) > b.units[2].distance)
    }));
    let decision = learned_move(&c, &b).unwrap();
    let Plan::Move(1, route) = decision.plan else {
        panic!("Expected a retreat by the sniper: {:?}", decision.reason);
    };
    let end = *route.last().unwrap();
    assert!(
        b.units[2].distance_from(end) > b.units[2].distance,
        "{end:?}"
    );
    assert!(
        end[0] > b.units[0].cell()[0]
            && b.units[0].distance_from(end) <= b.units[0].distance + b.units[0].speed,
        "{end:?}"
    );
}

#[test]
fn lab_checks_a_free_sniper_kill_before_repositioning_the_tank() {
    for tank in [[50, 47], [50, 48]] {
        check_sniper_cover(tank);
    }
}

fn check_sniper_cover(tank: [i32; 2]) {
    let mut sniper = troop("sniper", false, [50 + OFFSET, 50 + OFFSET], 1, 2, 5, 2, 11);
    sniper.id = 2017;
    let (mut c, b) = lab_fixture(vec![
        raid_armour("tank", false, tank, 10, 3),
        sniper,
        raid_armour("hyena", true, [46, 51], 5, 4),
        raid_headquarters(),
    ]);
    c.lab_rollout = true;
    let map = b.collisions(&c);
    let move_tank = |p: [i32; 2]| {
        let route = trace(&map, b.units[0].cell(), p.map(|n| n + OFFSET), 2, true).unwrap();
        let mut position = b.clone();
        position.queue_garrison_action(
            Some(DecisionReason::ReinforceGuns.select(Plan::Move(0, route))),
            vec![],
        );
        position.execute(&c).unwrap();
        position
    };
    let leaving = move_tank([48, 46]);
    let covering = move_tank([48, 49]);

    let mut free_shot = leaving.clone();
    assert!(free_shot.player_attack(&c, 2, 1).unwrap());
    assert!(free_shot.units[1].hp <= 0);
    assert_eq!(free_shot.units[2].hp, 5);
    assert!(lab_unanswered_gun_loss(&leaving, &free_shot) > 0.);

    let mut punished_shot = covering.clone();
    assert!(punished_shot.player_attack(&c, 2, 1).unwrap());
    assert!(punished_shot.units[2].hp <= 0);
    assert_eq!(lab_unanswered_gun_loss(&covering, &punished_shot), 0.);

    let loss = lab_search_value(&c, &b, &leaving, true);
    assert!(loss < lab_search_value(&c, &b, &leaving, false));
    assert!(loss < lab_search_value(&c, &b, &covering, true));
    assert!(
        lab_tactical_value(&c, &b, &leaving, false, None)
            < lab_tactical_value(&c, &b, &covering, false, None)
    );

    let mut planner = Planner::new(&b, &map, b.own());
    let baseline = planner.choose();
    let checkpoint = Checkpoint {
        format: LAB_COVER,
        epoch: 32,
        weights: [0.; LAB_FEATURES],
        network: None,
        branch_limit: None,
    };
    let decision = planner.choose_checkpoint(&c, baseline, &checkpoint);
    let support = match decision.as_ref().map(|choice| &choice.plan) {
        Some(Plan::Attack(i, t, _)) => planner.shooters(*i, *t),
        _ => vec![],
    };
    let mut chosen = b.clone();
    chosen.queue_garrison_action(decision, support);
    chosen.execute(&c).unwrap();
    let mut reply = chosen.clone();
    if reply.player_attack(&c, 2, 1).unwrap() {
        assert_eq!(lab_unanswered_gun_loss(&chosen, &reply), 0.);
    }
}

#[test]
fn lab_samples_a_lethal_sniper_shot_even_behind_higher_raw_damage() {
    let mut sniper = troop("sniper", false, [50, 50], 1, 2, 5, 2, 11);
    sniper.id = 2017;
    let light_raider = troop("rifle", true, [52, 50], 4, 1, 2, 2, 0);
    let heavy_raider = troop("heavy", true, [45, 45], 10, 5, 4, 2, 0);
    let (_, b) = lab_fixture(vec![
        sniper,
        light_raider,
        heavy_raider,
        building("building1", [44, 43], 1, 1),
        building("building2", [43, 43], 1, 1),
        building("building3", [46, 43], 1, 1),
    ]);
    assert!(
        lab_replies(&b, false)
            .iter()
            .all(|&(_, target)| target != 0)
    );
    assert_eq!(lab_replies(&b, true)[0], (1, 0));
}

#[test]
fn lab_suites_use_disjoint_layouts_and_place_every_unit_on_free_land() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let scene = crate::Scene::load(&pack).unwrap();
    let mut training = BTreeSet::new();
    let mut validation = BTreeSet::new();
    let mut pressure = BTreeSet::new();
    let mut blind = BTreeSet::new();
    let mut stress = BTreeSet::new();
    let mut curriculum = BTreeSet::new();
    let mut expanded = BTreeSet::new();
    for (suite, layouts) in [
        (LabSuite::Train, &mut training),
        (LabSuite::Validation, &mut validation),
        (LabSuite::Pressure, &mut pressure),
        (LabSuite::Blind, &mut blind),
        (LabSuite::Stress, &mut stress),
        (LabSuite::Curriculum, &mut curriculum),
        (LabSuite::Expanded, &mut expanded),
    ] {
        let mut styles = BTreeSet::new();
        let mut army_sizes = BTreeSet::new();
        for number in 0..if suite.varied_armies() { 216 } else { 36 } {
            let (layout, style, seed) = suite.scenario(number);
            layouts.insert(layout);
            styles.insert(style);
            let (config, battle) = lab_start(
                &scene,
                seed,
                None,
                layout,
                LabObjective::Headquarters,
                suite,
                None,
            )
            .unwrap();
            let mission = &config.missions[crate::online::RAID];
            let water: BTreeSet<_> = mission
                .map_data
                .iter()
                .filter_map(|&[x, y, t]| (t == 7000).then_some([x, y]))
                .collect();
            let mut occupied = BTreeSet::new();
            for unit in &battle.units {
                let [w, h] = unit.size();
                let [x, y] = unit.cell();
                for x in x - w / 2..x - w / 2 + w {
                    for y in y - h / 2..y - h / 2 + h {
                        assert!(
                            !water.contains(&[x, y]) && occupied.insert([x, y]),
                            "{layout:?} {seed}: {} at {x},{y}",
                            unit.uid
                        );
                    }
                }
            }
            army_sizes.insert(battle.own().len());
        }
        assert_eq!(
            army_sizes,
            if suite.varied_armies() {
                BTreeSet::from([2, 3, 5, 6])
            } else {
                BTreeSet::from([4])
            }
        );
        assert_eq!(
            styles.len(),
            match suite {
                LabSuite::Pressure => 1,
                LabSuite::Blind => 4,
                _ => 3,
            }
        );
    }
    assert_eq!(training.len(), 3);
    assert_eq!(validation.len(), 2);
    assert_eq!(pressure.len(), 3);
    assert_eq!(blind.len(), 2);
    assert!(training.is_disjoint(&validation));
    assert!(training.is_disjoint(&pressure));
    assert!(blind.is_disjoint(&training));
    assert!(blind.is_disjoint(&validation));
    assert!(blind.is_disjoint(&pressure));
    assert_eq!(stress.len(), 2);
    assert!(stress.is_disjoint(&training));
    assert!(stress.is_disjoint(&validation));
    assert!(stress.is_disjoint(&pressure));
    assert!(stress.is_disjoint(&blind));
    assert_eq!(curriculum, training);
    assert_eq!(expanded, curriculum.union(&stress).copied().collect());
    assert!(expanded.is_disjoint(&validation));
    assert!(expanded.is_disjoint(&blind));
}

#[test]
fn lab_playable_duel_ends_after_the_only_defender_is_killed() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut scene = crate::Scene::load(&pack).unwrap();
    configure_lab(&mut scene, None, LabScenario::Duel, None).unwrap();
    scene.select_language(1).unwrap();
    let config = scene.combat.as_ref().unwrap();
    assert_eq!(config.lab_objective, Some(LabObjective::Elimination));
    let roster = (0..4)
        .map(|n| ArmyUnit {
            uid: format!("raider-{n}"),
            type_id: 2009,
        })
        .collect();
    let mut battle = Battle::new(config, crate::online::RAID, roster).unwrap();
    assert_eq!(battle.roster.len(), 1);
    assert_eq!(battle.units.len(), 1);
    assert!(lab_headquarters(&battle).is_none());
    battle.initialize_pvp(config, || Ok(13)).unwrap();
    assert!(battle.place(config, [48, 46], 2009).unwrap());
    assert!(!battle.place(config, [47, 46], 2009).unwrap());
    battle.start(config).unwrap();
    battle.units[0].hp = 1;
    assert!(battle.player_attack(config, 1, 0).unwrap());
    assert_eq!(battle.result.as_deref(), Some("win"));
}

#[test]
fn lab_playable_scenarios_match_the_same_arena_setup_and_set_deployable_rosters() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut headquarters_tiles = BTreeSet::new();
    for scenario in [
        LabScenario::Standard,
        LabScenario::Crossfire,
        LabScenario::Headquarters,
        LabScenario::Flank,
        LabScenario::Switchback,
        LabScenario::Breach,
        LabScenario::Salient,
        LabScenario::Screen,
        LabScenario::Strongpoint,
    ] {
        let mut scene = crate::Scene::load(&pack).unwrap();
        let starter_uids: BTreeSet<_> = scene
            .entities
            .iter()
            .filter(|entity| entity.type_id == 2001)
            .map(|entity| entity.uid.clone())
            .collect();
        let (layout, seed, title) = scenario.setup();
        let objective = scenario.default_objective().unwrap_or(LabObjective::Raid);
        let (arena, deployed) = lab_start(
            &scene,
            seed,
            None,
            layout,
            objective,
            LabSuite::Legacy,
            None,
        )
        .unwrap();
        let name = configure_lab(&mut scene, None, scenario, None).unwrap();
        if let Some(title) = title {
            assert!(name.split(" · ").any(|part| part == title));
        }
        deployed
            .render_scene_with_models(&scene, &BTreeMap::new())
            .unwrap_or_else(|error| panic!("{scenario:?}: {error}"));
        let mission = &scene.combat.as_ref().unwrap().missions[crate::online::RAID];
        let entity_data = |m: &Mission| {
            m.entities
                .iter()
                .map(|u| (u.id, u.x, u.y))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            entity_data(mission),
            entity_data(&arena.missions[crate::online::RAID])
        );
        let hq = mission.entities.iter().find(|u| u.id == 1000);
        if objective == LabObjective::Elimination {
            assert!(hq.is_none());
        } else {
            let hq = hq.unwrap();
            assert!(headquarters_tiles.insert([hq.x as i32, hq.y as i32]));
        }
        if matches!(scenario, LabScenario::Screen | LabScenario::Strongpoint) {
            let [x, y, w, h] = mission.fog;
            let map = deployed.collisions(&arena);
            let inside = |[tx, ty]: [i32; 2]| (x..x + w).contains(&tx) && (y..y + h).contains(&ty);
            for unit in &deployed.units {
                let [tx, ty] = unit.cell();
                let [width, height] = unit.size();
                let [left, top] = [tx - width / 2, ty - height / 2];
                assert!(
                    inside([left, top]) && inside([left + width - 1, top + height - 1]),
                    "{scenario:?}: {} at {tx},{ty}",
                    unit.uid
                );
            }
            assert!((0..w).all(|dx| {
                !Battle::free(&map, [x + dx, y - 1]) && !Battle::free(&map, [x + dx, y + h])
            }));
            assert!((0..h).all(|dy| {
                !Battle::free(&map, [x - 1, y + dy]) && !Battle::free(&map, [x + w, y + dy])
            }));
        }
        let roster: Vec<_> = scene
            .entities
            .iter()
            .filter(|entity| starter_uids.contains(&entity.uid))
            .map(|entity| {
                assert_eq!(entity.archived["type"], json!(entity.type_id));
                assert_eq!(entity.archived["isInBattle"], json!(false));
                entity.type_id
            })
            .collect();
        assert_eq!(roster, lab_army(seed));
        assert_eq!(deployed.own().len(), roster.len());
    }
}

#[test]
fn lab_attacker_styles_choose_different_actions_under_fire() {
    let mut raider = troop("raider", true, [45 + OFFSET, 46 + OFFSET], 1, 2, 5, 2, 11);
    raider.id = 2017;
    let mut guard = troop("guard", false, [49 + OFFSET, 46 + OFFSET], 1, 2, 5, 2, 11);
    guard.id = 2017;
    let (config, battle) = lab_fixture(vec![raider, guard, raid_headquarters()]);
    let mut focused = battle.clone();
    assert!(
        LabAttacker::FocusFire
            .act(&config, &mut focused, 0, LabObjective::Headquarters)
            .unwrap()
    );
    assert!(focused.units[1].hp <= 0);

    let mut rush = battle.clone();
    assert!(
        LabAttacker::HeadquartersRush
            .act(&config, &mut rush, 0, LabObjective::Headquarters)
            .unwrap()
    );
    assert!(
        rush.units[0].distance_to(&rush.units[2]) < battle.units[0].distance_to(&battle.units[2])
    );

    let mut skirmish = battle.clone();
    assert!(
        LabAttacker::Skirmish
            .act(&config, &mut skirmish, 0, LabObjective::Headquarters)
            .unwrap()
    );
    assert!(skirmish.units[0].distance_to(&battle.units[1]) > battle.units[1].distance);
}

#[test]
fn lab_raid_can_end_with_headquarters_intact_after_the_last_defence_falls() {
    let guard = troop("guard", false, [51, 50], 1, 1, 1, 1, 0);
    let raider = troop("raider", true, [50, 50], 10, 5, 2, 2, 0);
    let mut turret = building("turret", [54, 50], 1, 1);
    turret.attack = 2;
    turret.distance = 1;
    let (c, mut battle) = lab_fixture(vec![raider, guard, turret, raid_headquarters()]);

    assert!(battle.player_attack(&c, 0, 1).unwrap());
    assert_eq!(LabObjective::Raid.finish(&mut battle).unwrap(), None);
    battle.units[2].hp = 0;
    assert_eq!(
        LabObjective::Headquarters.finish(&mut battle).unwrap(),
        None
    );
    let victory = LabObjective::Raid.finish(&mut battle).unwrap();
    assert_eq!(victory, Some(LabVictory::Garrison));
    let outcome = LabEnd::new(&battle, LabObjective::Raid, victory);
    assert_eq!(outcome.attacker_won, Some(true));
    assert!(!outcome.headquarters_destroyed);
}

#[test]
fn lab_pvp_earns_honor_with_the_regular_finish_rules() {
    let mut hq = raid_headquarters();
    hq.hp = 1;
    let (mut config, mut battle) = lab_fixture(vec![
        troop("raider", true, [67, 64], 10, 5, 4, 2, 0),
        troop("guard", false, [67, 65], 1, 1, 1, 1, 0),
        hq,
        building("store", [75, 65], 1, 1),
        building("factory", [75, 70], 1, 1),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Pvp);
    let side = SelfPlaySide::Attack;
    self_play_apply(
        &config,
        &mut battle,
        side,
        SelfPlayAction::Shot {
            actor: 0,
            target: 1,
        },
    )
    .unwrap();
    assert!(battle.result.is_none());
    assert_eq!(self_play_pvp_settlement(&config, &battle), Some((0, -100)));
    assert!(
        !self_play_candidates(&config, &battle, side)
            .iter()
            .any(|edge| edge.action == SelfPlayAction::Finish)
    );
    self_play_apply(&config, &mut battle, side.other(), SelfPlayAction::Hold).unwrap();
    self_play_apply(
        &config,
        &mut battle,
        side,
        SelfPlayAction::Shot {
            actor: 0,
            target: 2,
        },
    )
    .unwrap();
    self_play_apply(&config, &mut battle, side.other(), SelfPlayAction::Hold).unwrap();
    assert!(battle.result.is_none());
    assert_eq!(self_play_pvp_settlement(&config, &battle), Some((1, 33)));
    assert!(
        self_play_candidates(&config, &battle, side)
            .iter()
            .any(|edge| edge.action == SelfPlayAction::Finish)
    );

    let mut wiped = battle.clone();
    wiped.units[0].hp = 0;
    wiped.pvp_results().unwrap();
    assert_eq!(self_play_search_terminal(&config, &wiped), Some(0.33));

    let mut cleared = battle.clone();
    cleared.units[3].hp = 0;
    cleared.units[4].hp = 0;
    cleared.pvp_results().unwrap();
    assert_eq!(self_play_search_terminal(&config, &cleared), Some(1.));

    self_play_apply(&config, &mut battle, side, SelfPlayAction::Finish).unwrap();
    assert_eq!(self_play_search_terminal(&config, &battle), Some(0.33));
}

#[test]
fn lab_sparse_attack_export_covers_late_plies_without_expanding_the_menu_budget() {
    assert!(raid_attack_export_plies(&[1, 79, 159, 319, 639, 959], 960, false).is_ok());
    let plies: Vec<_> = (1..=97).step_by(2).collect();
    assert!(raid_attack_export_plies(&plies[..48], 960, true).is_ok());
    assert!(raid_attack_export_plies(&plies, 960, true).is_err());
    for bad in [
        &[][..],
        &[0],
        &[2],
        &[961],
        &[1, 1],
        &[5, 3],
        &[1, 3, 5, 7, 9, 11, 13],
    ] {
        assert!(raid_attack_export_plies(bad, 960, false).is_err());
    }
}

#[test]
fn lab_full_attack_trajectory_includes_decisions_outside_the_legacy_shortlist() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 4, 3, 5, 0),
        troop("guard", false, [54, 48], 12, 3, 4, 3, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    let game = RaidGame {
        board,
        side: SelfPlaySide::Attack,
        plies: 0,
        history: BTreeMap::new(),
        memory: Default::default(),
    };
    let mut node = SelfPlayNode::default();
    node.expand(&config, &game.board, game.side);
    let old = archived_attack_shortlist(&node.edges);
    let index = (0..node.edges.len()).find(|i| !old.contains(i)).unwrap();
    node.edges[index].visits = 7;
    assert!(
        raid_attack_trajectory_sample(&config, &game, &node.edges, index, None, None).is_none()
    );
    let prefix = Sha256::new();
    let row =
        raid_attack_trajectory_sample(&config, &game, &node.edges, index, Some(&prefix), None)
            .unwrap();
    let mut sample =
        raid_attack_trajectory_sample(&config, &game, &node.edges, index, Some(&prefix), Some(42))
            .unwrap();
    assert!(
        serde_json::to_value(&sample)
            .unwrap()
            .get("phase_input")
            .is_none()
    );
    assert!(
        sample
            .attach_phase(&config, &game, &node.edges[1..])
            .is_err()
    );
    sample.attach_phase(&config, &game, &node.edges).unwrap();
    let input = board_teacher_input(
        &config,
        &game.board,
        game.side,
        node.edges.iter().map(|e| e.action),
    );
    let phase = phase_teacher_input(&config, &game.board, game.side, &input).unwrap();
    assert_eq!(
        sample.phase_input,
        Some(serde_json::to_value(phase).unwrap())
    );
    assert_eq!(
        sample.phase_input.as_ref().unwrap()["actions"]
            .as_array()
            .unwrap()
            .len(),
        node.edges.len()
    );
    assert!(sample.actions.is_none());
    assert_eq!(sample.chosen, index);
    assert_eq!(sample.legal, Some(node.edges.len()));
    assert_eq!(sample.state_digest, row.state_digest);
    let ids = sample.ids.unwrap();
    assert_eq!(ids, raid_attack_sample_ids(&node.edges, 42, game.plies));
    assert_eq!(ids.len(), node.edges.len().min(49));
    assert!(ids.windows(2).all(|p| p[0] < p[1]));
    assert!(ids.contains(&index));
    assert_eq!(sample.visits.unwrap().iter().sum::<usize>(), 7);
    for (&id, features) in ids.iter().zip(&sample.inputs) {
        assert_eq!(*features, row.inputs[id]);
    }
    assert_eq!(row.chosen, index);
    assert_eq!(row.inputs.len(), node.edges.len());
    assert_eq!(row.visits.unwrap()[index], 7);
    assert_eq!(row.actions.unwrap()[index], node.edges[index].action);
    assert_eq!(row.state_digest.unwrap().len(), 64);
}

#[test]
fn lab_repair_bounds_earned_stars_on_defence_leaves_and_repetitions() {
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 9, 4, 4, 2, 0),
        building("factory", [27, 24], 1, 1),
        building("barracks", [45, 45], 2, 2),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.missions.get_mut(&board.mission).unwrap().opponent = Some(
        serde_json::from_value(json!({
            "name": "uneven honor",
            "level": 1,
            "resources": [0, 0, 0],
            "honor": [-250, 83, 167, 250],
        }))
        .unwrap(),
    );
    let mut value = RaidSiegeModel::g2_131226().unwrap().value;
    let head = value.pvp_head.as_mut().unwrap();
    head.hidden.clear();
    head.output_bias = [1000., 0., 0., 0.];
    let attack = SelfPlaySide::Attack;
    let defence = SelfPlaySide::Defence;
    let estimate = |c: &Config, b: &Battle, side| self_play_estimate(c, b, side, Some(&value));
    let repair = Some(RaidSearchRepair {
        finish_floor: true,
        ..Default::default()
    });
    config.lab_search_repair = repair;
    assert_eq!(estimate(&config, &board, defence), -1.);
    board.pvp.as_mut().unwrap().headquarters_destroyed = true;
    assert_eq!(board.pvp_score().unwrap().stars, 1);
    assert!(board.pvp_can_finish());
    config.lab_search_repair = None;
    assert_eq!(estimate(&config, &board, defence), -1.);
    assert_eq!(estimate(&config, &board, attack), 83. / 250.);
    config.lab_search_repair = repair;
    assert_eq!(estimate(&config, &board, defence), 83. / 250.);
    assert_eq!(
        self_play_repetition_reward(&config, &board, defence, Some(&value)),
        83. / 250.
    );
    assert_eq!(raid_leaf_value(&config, &board, defence, 0.9), 0.9);
    config.lab_pvp_evaluation = RaidEvaluationTerms::ExpectedStars;
    assert_eq!(estimate(&config, &board, defence), -1. / 3.);
    config.lab_pvp_evaluation = RaidEvaluationTerms::Honor;
    config
        .missions
        .get_mut(&board.mission)
        .unwrap()
        .opponent
        .as_mut()
        .unwrap()
        .honor = [-200, 150, 100, 100];
    assert_eq!(estimate(&config, &board, defence), 0.5);
    assert_eq!(estimate(&config, &board, attack), 0.75);
    board.pvp.as_mut().unwrap().finish_hint_acknowledged = false;
    assert_eq!(estimate(&config, &board, attack), 0.5);
}

#[test]
fn lab_repair_backs_up_finish_without_rewarding_a_bad_attack() {
    let mut hq = raid_headquarters();
    hq.hp = 1;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [67, 64], 10, 5, 4, 2, 0),
        hq,
        building("store", [75, 65], 1, 1),
        building("factory", [75, 70], 1, 1),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Pvp);
    let attack = SelfPlaySide::Attack;
    self_play_apply(
        &config,
        &mut board,
        attack,
        SelfPlayAction::Shot {
            actor: 0,
            target: 1,
        },
    )
    .unwrap();
    let mut after = board.clone();
    self_play_apply(&config, &mut after, attack.other(), SelfPlayAction::Hold).unwrap();
    assert_eq!(
        raid_available_payout(&config, &after, attack)
            .unwrap()
            .stars,
        1
    );
    for (floor, expected) in [(false, -1.), (true, 0.33)] {
        config.lab_search_repair = floor.then_some(RaidSearchRepair {
            finish_floor: true,
            ..Default::default()
        });
        let mut parent = SelfPlayNode::default();
        parent.expand(&config, &board, attack.other());
        let index = parent
            .edges
            .iter()
            .position(|e| e.action == SelfPlayAction::Hold)
            .unwrap();
        let mut node = SelfPlayNode::default();
        node.expand(&config, &after, attack);
        // Force descent along a known losing continuation while Finish is legal.
        node.edges.retain(|e| e.action == SelfPlayAction::Hold);
        node.edges[0].transition = Some(SelfPlayTransition::Terminal(-1.));
        parent.edges[index].transition =
            Some(SelfPlayTransition::Position(Box::new(SelfPlayChild {
                battle: after.clone().into(),
                key: self_play_position(&after, attack),
                node,
            })));
        let mut history = BTreeMap::new();
        let mut search = SelfPlaySearch {
            config: &config,
            history: &mut history,
            value: None,
            reply_policy: None,
            gumbel_interior: false,
            verify_replies: false,
            solve_terminal: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
            recorded_history: None,
        };
        let value = parent
            .visit(index, &board, attack.other(), SELF_PLAY_DEPTH, &mut search)
            .unwrap();
        assert_eq!(value, expected);
        assert_eq!(parent.edges[index].average(), -expected);
        assert_eq!(
            raid_visited_replies(&parent.edges[index])
                .next()
                .unwrap()
                .average(),
            -1.
        );
    }
}

#[test]
fn pvp_search_distinguishes_stars_when_the_official_honor_is_equal() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 1;
    let mut reserve = building("reserve", [66, 66], 1, 1);
    reserve.hp = 1;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [67, 64], 8, 5, 4, 2, 0),
        headquarters,
        reserve,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.missions.get_mut(&board.mission).unwrap().opponent = Some(
        serde_json::from_value(json!({
            "name": "same honor",
            "level": 1,
            "resources": [0, 0, 0],
            "honor": [-100, 1, 1, 1],
        }))
        .unwrap(),
    );
    board.pvp.as_mut().unwrap().destruction_percent = Some(75);

    self_play_apply(
        &config,
        &mut board,
        SelfPlaySide::Attack,
        SelfPlayAction::Shot {
            actor: 0,
            target: 1,
        },
    )
    .unwrap();
    self_play_apply(
        &config,
        &mut board,
        SelfPlaySide::Defence,
        SelfPlayAction::Hold,
    )
    .unwrap();
    let inputs = raid_withdrawal_inputs(&config, &board).unwrap();
    assert_eq!(inputs[16], 0.01);
    assert_eq!(inputs[19], 0.);
    let mut first = board.clone();
    self_play_apply(
        &config,
        &mut first,
        SelfPlaySide::Attack,
        SelfPlayAction::Finish,
    )
    .unwrap();
    self_play_apply(
        &config,
        &mut board,
        SelfPlaySide::Attack,
        SelfPlayAction::Shot {
            actor: 0,
            target: 2,
        },
    )
    .unwrap();
    self_play_apply(
        &config,
        &mut board,
        SelfPlaySide::Defence,
        SelfPlayAction::Hold,
    )
    .unwrap();
    assert_eq!(
        raid_official_payout(&config, &first).map(|p| (p.stars, p.honor)),
        Some((1, 1))
    );
    assert_eq!(
        raid_official_payout(&config, &board).map(|p| (p.stars, p.honor)),
        Some((3, 1))
    );
    assert_eq!(
        self_play_search_terminal(&config, &first),
        self_play_search_terminal(&config, &board)
    );

    let terms = board.pvp_honor_terms(&config);
    assert_eq!(
        RaidSearchUtility::Honor.evaluation(terms, 0),
        RaidEvaluationTerms::Honor
    );
    assert_eq!(
        RaidSearchUtility::DistinctStars.evaluation(terms, 0),
        RaidEvaluationTerms::Stars
    );
    assert_eq!(
        RaidSearchUtility::DistinctStars.evaluation(Some([-100, 33, 67, 100]), 1),
        RaidEvaluationTerms::Honor
    );
    assert_eq!(
        RaidSearchUtility::DistinctAfterStar.evaluation(terms, 0),
        RaidEvaluationTerms::Honor
    );
    assert_eq!(
        RaidSearchUtility::DistinctAfterStar.evaluation(terms, 1),
        RaidEvaluationTerms::Stars
    );
    config.lab_pvp_evaluation = RaidEvaluationTerms::Stars;
    assert_eq!(self_play_search_terminal(&config, &first), Some(0.33));
    assert_eq!(self_play_search_terminal(&config, &board), Some(1.));
    assert_eq!(raid_official_payout(&config, &board).unwrap().honor, 1);
    config.lab_pvp_evaluation = RaidSearchUtility::HonorTieBreak.evaluation(terms, 0);
    assert_eq!(raid_search_terms(&config, &board), Some([-400, 5, 6, 7]));
    assert_eq!(self_play_search_terminal(&config, &first), Some(5. / 400.));
    assert_eq!(self_play_search_terminal(&config, &board), Some(7. / 400.));
    config.lab_pvp_evaluation = RaidSearchUtility::ExpectedStarsPuct.evaluation(terms, 0);
    let star_terms = raid_search_terms(&config, &board).unwrap();
    assert_eq!(star_terms, [-3, -1, 1, 3]);
    assert_eq!(self_play_expected_honor([0.5, 0., 0., 0.5], star_terms), 0.);
    assert_eq!(self_play_search_terminal(&config, &first), Some(-1. / 3.));
    assert_eq!(self_play_search_terminal(&config, &board), Some(1.));
    config.lab_pvp_evaluation = RaidSearchUtility::PreventThreePuct.evaluation(terms, 0);
    let third_star_terms = raid_search_terms(&config, &board).unwrap();
    assert!(
        self_play_expected_honor([0.5, 0., 0., 0.5], third_star_terms)
            > self_play_expected_honor([0., 0., 1., 0.], third_star_terms)
    );
    assert_eq!(self_play_search_terminal(&config, &first), Some(-0.95));
    assert_eq!(self_play_search_terminal(&config, &board), Some(1.));
    assert_eq!(raid_official_payout(&config, &board).unwrap().honor, 1);
}

#[test]
fn pvp_last_building_is_settled_after_the_garrison_volley() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 1;
    let (mut native, initial) = lab_fixture(vec![
        troop("raider", true, [67, 64], 6, 5, 4, 2, 0),
        troop("guard", false, [67, 66], 8, 3, 3, 2, 0),
        troop("support", false, [68, 66], 8, 2, 3, 2, 0),
        headquarters,
    ]);
    native.lab_rollout = true;
    native.lab_objective = Some(LabObjective::Pvp);
    let mut split = native.clone();
    split.lab_split_turns = true;
    let action = SelfPlayAction::Shot {
        actor: 0,
        target: 3,
    };
    for hp in [5, 6] {
        let mut start = initial.clone();
        start.units[0].hp = hp;
        assert!(
            self_play_attack_reply(&split, &start, false)
                .unwrap()
                .attacker_wins
        );
        assert_eq!(raid_immediate_payable_stars(&split, &start).unwrap(), 3);
        let mut regular = start.clone();
        assert!(regular.player_attack(&native, 0, 3).unwrap());

        let mut projected = start.clone();
        self_play_apply(&split, &mut projected, SelfPlaySide::Attack, action).unwrap();
        assert_eq!(projected.pvp_score().unwrap().stars, 3);
        assert_eq!(projected.units[0].hp, hp);
        assert!(raid_official_payout(&split, &projected).is_none());
        assert!(raid_available_payout(&split, &projected, SelfPlaySide::Defence).is_none());
        assert_eq!(
            pvp_last_raider_kill(&split, &projected).unwrap().is_some(),
            hp == 5
        );

        let mut garrison = SelfPlayPlanner::default();
        garrison.observe(&projected);
        garrison
            .play(&split, &mut projected, SelfPlaySide::Defence, None)
            .unwrap();
        assert_eq!(projected.view(), regular.view());
        let payout = raid_official_payout(&split, &projected).unwrap();
        assert_eq!((payout.stars, payout.honor), (3, 100));

        let game = RaidGame {
            board: start,
            side: SelfPlaySide::Attack,
            plies: 0,
            history: BTreeMap::new(),
            memory: RaidPlanMemory::default(),
        };
        let siege = raid_siege_rollout(&split, &game, 3, action).unwrap();
        assert_eq!(siege.shots, 1);
        assert_eq!(siege.payable_stars, 3);
        assert_eq!(siege.honor, 1.);
    }
}

#[test]
fn pvp_immediate_payout_can_reach_the_destruction_threshold_before_the_headquarters() {
    let mut store = building("store", [44, 44], 1, 1);
    store.hp = 5;
    let mut destroyed = building("destroyed", [53, 47], 1, 1);
    destroyed.hp = 0;
    destroyed.damaged = true;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [42, 44], 6, 5, 3, 2, 0),
        troop("guard", false, [45, 44], 8, 6, 3, 2, 0),
        raid_headquarters(),
        store,
        destroyed,
        building("factory", [54, 51], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    assert_eq!(board.pvp_score().unwrap().stars, 0);
    assert!(!board.pvp_score().unwrap().headquarters);
    assert_eq!(raid_immediate_payable_stars(&config, &board).unwrap(), 1);
    board.units[0].hp += 1;
    assert_eq!(raid_immediate_payable_stars(&config, &board).unwrap(), 1);
    board.units[3].hp += 1;
    assert_eq!(raid_immediate_payable_stars(&config, &board).unwrap(), 0);
}

#[test]
fn pvp_objective_guard_uses_the_second_attack_and_the_garrison_reply() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 9;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [67, 64], 6, 5, 4, 2, 0),
        troop("guard", false, [67, 67], 8, 3, 3, 2, 0),
        headquarters,
        building("reserve", [79, 74], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(75);

    assert_eq!(
        raid_objective_attack_ceiling(&config, &board, 0, RaidObjectiveGuard::Immediate).unwrap(),
        0
    );
    assert_eq!(
        raid_objective_attack_ceiling(&config, &board, 0, RaidObjectiveGuard::Reply).unwrap(),
        1
    );
    let counter = SelfPlayAction::Shot {
        actor: 1,
        target: 0,
    };
    let guarded =
        raid_project_objective_action(&config, &board, SelfPlaySide::Defence, counter).unwrap();
    assert_eq!(guarded.units[0].hp, 3);
    assert_eq!(
        raid_objective_attack_ceiling(&config, &guarded, 0, RaidObjectiveGuard::Reply).unwrap(),
        0
    );
}

#[test]
fn pvp_objective_guard_checks_legal_move_then_shot() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 5;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [66, 64], 8, 5, 1, 2, 0),
        headquarters,
        building("reserve", [79, 74], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(75);

    assert_eq!(
        raid_objective_attack_ceiling(&config, &board, 0, RaidObjectiveGuard::Immediate).unwrap(),
        0
    );
    assert_eq!(
        raid_objective_attack_ceiling(&config, &board, 0, RaidObjectiveGuard::Reply).unwrap(),
        1
    );
    assert_eq!(
        raid_certified_objective_payout(&config, &board, 1, true).unwrap(),
        Some(1)
    );
    board.units[0].speed = 0;
    assert_eq!(
        raid_certified_objective_payout(&config, &board, 1, true).unwrap(),
        Some(0)
    );
    board.units[0].speed = 6;
    assert_eq!(
        raid_certified_objective_payout(&config, &board, 1, true).unwrap(),
        None
    );
    assert_eq!(
        raid_certified_objective_payout(&config, &board, 1, false).unwrap(),
        Some(1)
    );
}

#[test]
fn pvp_objective_split_threshold_requires_two_buildings_and_beats_every_reply() {
    let mut store = building("store", [39, 43], 1, 1);
    let mut depot = building("depot", [43, 45], 1, 1);
    store.hp = 1;
    depot.hp = 1;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [42, 42], 5, 5, 4, 2, 0),
        troop("other raider", true, [50, 49], 5, 2, 2, 2, 0),
        troop("guard", false, [53, 42], 8, 6, 3, 2, 0),
        raid_headquarters(),
        store,
        depot,
        building("reserve", [55, 37], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    assert_eq!(raid_objective_split_targets(&board), BTreeSet::from([4, 5]));
    assert_eq!(
        raid_objective_attack_ceiling(&config, &board, 0, RaidObjectiveGuard::RescueTrade).unwrap(),
        0
    );
    assert_eq!(
        raid_objective_attack_ceiling(&config, &board, 0, RaidObjectiveGuard::RescueThreshold)
            .unwrap(),
        1
    );

    board.units[2].x = 42.;
    board.units[2].y = 44.;
    assert_eq!(
        raid_objective_attack_ceiling(&config, &board, 0, RaidObjectiveGuard::RescueThreshold)
            .unwrap(),
        0
    );
}

#[test]
fn pvp_objective_counterfire_nominates_distinct_shooters_against_the_threat() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 5;
    let (mut config, board) = lab_fixture(vec![
        troop("headquarters threat", true, [67, 64], 9, 5, 4, 2, 0),
        troop("distant raider", true, [64, 67], 6, 4, 1, 2, 0),
        troop("guard", false, [66, 65], 8, 3, 3, 2, 0),
        troop("other guard", false, [67, 67], 8, 4, 3, 2, 0),
        headquarters,
        building("reserve", [79, 74], 1, 1),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;

    let moves = self_play_action_candidates(&config, &board, SelfPlaySide::Defence, true);
    let proposals =
        raid_objective_counterfire_moves(&config, &board, &board, &moves, &BTreeSet::new());
    let actions: Vec<_> = proposals
        .into_iter()
        .map(|(_, index)| moves[index].action)
        .collect();
    assert!(actions.contains(&SelfPlayAction::Shot {
        actor: 2,
        target: 0
    }));
    assert!(actions.contains(&SelfPlayAction::Shot {
        actor: 3,
        target: 0
    }));
    assert!(
        actions
            .iter()
            .all(|action| matches!(action, SelfPlayAction::Shot { target: 0, .. }))
    );
}

#[test]
fn pvp_objective_risk_checkpoint_predicts_the_later_threat_and_payout() {
    let mut weights = vec![vec![0.; RAID_PLAN_POLICY_FIELDS]; 10];
    weights[3][0] = 2.;
    let bytes = serde_json::to_vec(&json!({
        "format": "warzone-objective-tactical-risk-v1",
        "architecture": [RAID_PLAN_POLICY_FIELDS, 10],
        "center": vec![0.5; RAID_PLAN_POLICY_FIELDS],
        "scale": vec![0.25; RAID_PLAN_POLICY_FIELDS],
        "network": {"0.weight": weights, "0.bias": vec![0.; 10]},
        "fit": {"strict_threshold": {"margin": 0.1}},
    }))
    .unwrap();
    let model = RaidObjectiveRisk::from_bytes(&bytes, false).unwrap();
    let mut features = vec![0.5; RAID_PLAN_POLICY_FIELDS];
    assert_eq!(model.scores(&features), (1.5, 1.5));
    features[0] = 0.75;
    let (risk, payout) = model.scores(&features);
    assert!((risk - (1. + 1. / (1. + (-2f32).exp()))).abs() < 1e-6);
    assert_eq!(payout, 1.5);
}

#[test]
fn pvp_objective_exchange_retains_the_value_of_a_nonlethal_countershot() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [67, 64], 8, 2, 3, 2, 0),
        troop("guard", false, [65, 62], 8, 3, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let countershot = SelfPlayAction::Shot {
        actor: 1,
        target: 0,
    };
    let move_away = SelfPlayAction::Move {
        actor: 1,
        cell: [64, 63],
    };
    assert_eq!(
        raid_immediate_guard_loss(&config, &board, countershot).unwrap(),
        (false, 0.)
    );
    assert_eq!(
        raid_immediate_guard_loss(&config, &board, move_away).unwrap(),
        (false, 0.)
    );
    let shot =
        raid_project_objective_action(&config, &board, SelfPlaySide::Defence, countershot).unwrap();
    let moved =
        raid_project_objective_action(&config, &board, SelfPlaySide::Defence, move_away).unwrap();
    let paid = |board| {
        raid_counterplay_reply_risk_for_board(&config, board, SelfPlaySide::Attack)
            .unwrap()
            .attacker_material
    };
    assert!(paid(&shot) < paid(&moved));
}

#[test]
fn pvp_tactical_counterfire_distinguishes_a_punishable_charge_from_free_damage() {
    let (mut config, mut board) = lab_fixture(vec![
        troop("charging raider", true, [50, 50], 4, 5, 1, 5, 10),
        troop("exposed guard", false, [55, 50], 3, 1, 1, 2, 0),
        troop("covering gun", false, [58, 50], 8, 8, 4, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let assess = |board: &Battle, mode| {
        raid_tactical_exchange_score(&config, board, board, mode, &mut 1_800)
            .unwrap()
            .unwrap()
    };
    let immediate = assess(&board, RaidTacticalExchange::Immediate);
    let countered = assess(&board, RaidTacticalExchange::Counterfire);
    assert!(immediate > self_play_material(&board));
    assert!((countered - self_play_material(&board)).abs() < 1e-8);

    board.units[2].x = 63.;
    assert_eq!(
        assess(&board, RaidTacticalExchange::Counterfire),
        assess(&board, RaidTacticalExchange::Immediate),
    );
    assert_eq!(
        assess(&board, RaidTacticalExchange::Casualties),
        lab_value(&board.units[1]),
    );
    board.units[0].attack = 1;
    assert_eq!(assess(&board, RaidTacticalExchange::Casualties), 0.);
    assert!(assess(&board, RaidTacticalExchange::Immediate) > self_play_material(&board));
    assert!(
        raid_tactical_exchange_score(
            &config,
            &board,
            &board,
            RaidTacticalExchange::Counterfire,
            &mut 0
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn raid_attack_can_earn_a_third_star_even_when_the_last_raider_dies() {
    let mut headquarters = raid_headquarters();
    headquarters.hp = 0;
    headquarters.damaged = true;
    let mut store = building("store", [70, 64], 1, 1);
    store.hp = 1;
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [67, 64], 5, 5, 4, 2, 0),
        troop("guard", false, [67, 66], 8, 3, 3, 2, 0),
        troop("support", false, [68, 66], 8, 2, 3, 2, 0),
        headquarters,
        store,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    assert_eq!(board.pvp_score().unwrap().stars, 2);
    let shot = SelfPlayAction::Shot {
        actor: 0,
        target: 4,
    };
    for hp in [5, 6] {
        board.units[0].hp = hp;
        let edges = self_play_candidates(&config, &board, SelfPlaySide::Attack);
        let baseline = edges.iter().position(|edge| edge.action == shot).unwrap();
        let selected = RaidAttackPlan::default()
            .choose(&config, &board, &edges, baseline)
            .unwrap();
        assert_eq!(edges[selected].action, shot);
    }
}

#[test]
fn pvp_garrison_sees_all_raiders_in_an_overkill_volley() {
    let (mut config, mut board) = lab_fixture(vec![
        troop("first", true, [48, 48], 4, 3, 4, 2, 0),
        troop("support", true, [48, 49], 4, 3, 4, 2, 0),
        troop("unarmed", true, [48, 50], 4, 0, 4, 2, 0),
        troop("sniper", false, [50, 49], 2, 2, 5, 2, 11),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_split_turns = true;
    assert!(board.player_attack_all(&config, 3).unwrap());
    assert!(board.visuals.iter().any(|event| matches!(
        event,
        VisualEvent::Attack { uid, damage: 0, .. } if uid == "support"
    )));
    let mut garrison = SelfPlayPlanner::default();
    garrison.observe(&board);
    assert_eq!(garrison.incoming_hits, vec![(0, 3), (1, 3)]);
}

#[test]
fn lab_alpha_beta_finds_lethal_shot_and_preserves_history() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 4, 3, 2, 0),
        troop("guard", false, [50, 48], 3, 3, 3, 2, 0),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let side = SelfPlaySide::Attack;
    let initial_history = BTreeMap::from([(self_play_position(&board, side), 1)]);
    let mut history = initial_history.clone();
    let (mut root, _) = self_play_root(
        &config,
        &board,
        side,
        Default::default(),
        None,
        false,
        &mut SelfPlayRng(0),
    );
    let mut search = SelfPlaySearch {
        config: &config,
        history: &mut history,
        value: None,
        reply_policy: None,
        gumbel_interior: false,
        solve_terminal: false,
        verify_replies: false,
        depth_limit: 12,
        depth_trace: None,
        recorded_history: None,
    };
    let mut stats = SelfPlayAlphaBetaStats::default();
    let selected =
        self_play_alpha_beta(&board, side, &mut root, &mut search, 64, 12, &mut stats).unwrap();
    assert_eq!(
        root.edges[selected].action,
        SelfPlayAction::Shot {
            actor: 0,
            target: 1
        }
    );
    assert!(stats.nodes <= 64);
    assert_eq!(history, initial_history);
}

#[test]
fn lab_zero_star_raid_victory_commits_and_returns_to_base() {
    use crate::{mission::Command, production::State};

    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut scene = crate::Scene::load(&pack).unwrap();
    configure_lab(
        &mut scene,
        None,
        LabScenario::Standard,
        Some(LabObjective::Raid),
    )
    .unwrap();
    let mission = scene
        .combat
        .as_mut()
        .unwrap()
        .missions
        .get_mut(crate::online::RAID)
        .unwrap();
    mission
        .entities
        .retain(|unit| unit.id < 2000 || unit.uid == "lab-3");
    let defender = mission
        .entities
        .iter_mut()
        .find(|unit| unit.uid == "lab-3")
        .unwrap();
    defender.id = 2017;
    defender.x = 50.;
    defender.y = 46.;
    scene.select_language(1).unwrap();
    let config = scene.combat.as_ref().unwrap();
    let seed = crate::save::digest(&std::fs::read(pack.join("scene.json")).unwrap());
    let mut state = State::seed(&scene, seed).unwrap();
    state.test_only = true;
    state.resources.insert("level".into(), 5);
    state.sync_preferences();
    let now = 1_800_000_000;
    let (mut state, _) = state.open_raid_revenge(&scene, now, || Ok(13)).unwrap();
    for command in [Command::Place([48, 46], 2009), Command::Start] {
        (state, _) = state
            .mission_apply_with_entropy(&scene, &command, now, || Ok(13))
            .unwrap();
    }
    let mut premature = state.mission.as_ref().unwrap().battle.clone();
    premature.result = Some("win".into());
    assert_eq!(
        premature.validate_pvp(config).unwrap_err(),
        "PvP victory without a star"
    );

    (state, _) = state
        .mission_apply_with_entropy(
            &scene,
            &Command::Attack("player_1".into(), "lab-3".into()),
            now,
            || Ok(13),
        )
        .unwrap();
    let battle = &state.mission.as_ref().unwrap().battle;
    assert_eq!(battle.result.as_deref(), Some("win"));
    assert_eq!(battle.pvp_score().unwrap().stars, 0);
    let mut regular = (**config).clone();
    regular.lab_objective = None;
    assert_eq!(
        battle.validate_pvp(&regular).unwrap_err(),
        "PvP victory without a star"
    );
    (state, _) = state.mission_apply(&scene, &Command::Return, now).unwrap();
    assert!(state.mission.is_none());
}

#[test]
fn lab_elimination_advances_without_headquarters_and_stops_on_the_last_guard() {
    let guard = troop("guard", false, [58, 50], 1, 0, 1, 1, 0);
    let raider = troop("raider", true, [50, 50], 10, 5, 2, 2, 0);
    let (c, mut battle) = lab_fixture(vec![raider, guard]);
    assert_eq!(LabObjective::Elimination.finish(&mut battle).unwrap(), None);
    for turn in 0..8 {
        assert!(
            LabAttacker::FrontlineRush
                .act(&c, &mut battle, turn, LabObjective::Elimination)
                .unwrap()
        );
        if let Some(victory) = LabObjective::Elimination.finish(&mut battle).unwrap() {
            assert_eq!(victory, LabVictory::Garrison);
            assert!(battle.units[1].hp <= 0);
            assert!(battle.units[0].hp > 0);
            return;
        }
    }
    panic!("Elimination did not finish");
}

#[test]
fn self_play_value_can_distinguish_objectives_on_the_same_board() {
    let hq = raid_headquarters();
    let raider = troop("raider", true, [48, 50], 9, 4, 4, 3, 0);
    let (mut config, board) = lab_fixture(vec![raider, hq]);
    let objective_start = SELF_PLAY_VALUE_INPUTS + VALUE_CONTACT_INPUTS + VALUE_POOL_FIELDS;
    let value = LabSelfPlayValue {
        format: "warzone-self-play-value-v6".into(),
        training_battles: 1,
        hidden: [[0., 0., 1.], [1., 0., 0.]]
            .into_iter()
            .enumerate()
            .map(|(i, output)| {
                let mut weights = vec![0.; objective_start + VALUE_OBJECTIVE_INPUTS];
                weights[objective_start + i] = 1.;
                SelfPlayValueNeuron {
                    weights,
                    bias: 0.,
                    output,
                }
            })
            .collect(),
        output_bias: [0.; 3],
        reply_threat: None,
        ply_discount: None,
        finish_time: None,
        pvp_head: None,
        pvp_withdrawal_head: None,
        pvp_objective_head: None,
        raid_plan_head: None,
        pvp_siege_head: None,
        board_teacher: None,
        board_teacher_value_only: false,
        board_teacher_root_policy: false,
        board_teacher_policy_residual: false,
        teacher_worker: None,
        relation_encoder: vec![],
        unit_encoder: (0..VALUE_EMBEDDING_WIDTH)
            .map(|_| ValueUnitNeuron {
                weights: [0.; VALUE_UNIT_FIELDS],
                bias: 0.,
            })
            .collect(),
    };
    for (objective, expected_sign) in [
        (LabObjective::Raid, 1),
        (LabObjective::Headquarters, -1),
        (LabObjective::Elimination, 0),
    ] {
        config.lab_objective = Some(objective);
        let estimate = value.value(&config, &board, SelfPlaySide::Attack);
        assert_eq!((estimate * 10.).round() as i32, expected_sign * 4);
    }
}

#[test]
fn lab_self_play_raid_allows_flanking_charge_on_headquarters() {
    let mut hq = raid_headquarters();
    hq.hp = 5;
    let (mut c, initial) = lab_fixture(vec![
        troop("hammer", true, [65, 64], 8, 5, 1, 6, 10),
        hq,
        troop("guard", false, [74, 68], 4, 2, 3, 2, 0),
    ]);
    c.lab_split_turns = true;
    c.lab_objective = Some(LabObjective::Raid);
    let side = SelfPlaySide::Attack;
    let charges: Vec<_> = self_play_candidates(&c, &initial, side)
        .into_iter()
        .map(|edge| edge.action)
        .filter(|action| {
            matches!(
                action,
                SelfPlayAction::Charge {
                    actor: 0,
                    target: 1,
                    ..
                }
            )
        })
        .collect();
    assert!(charges.len() > 1);
    for charge in charges {
        let mut after = initial.clone();
        self_play_apply(&c, &mut after, side, charge).unwrap();
        assert!(after.units[2].hp > 0);
        assert_eq!(self_play_terminal(&after), Some(1.));
        assert!(after.pvp_score().unwrap().headquarters);
    }
}

#[test]
fn lab_self_play_raid_turret_supports_the_garrison_volley() {
    let mut turret = building("turret", [68, 63], 1, 1);
    turret.id = 1021;
    turret.attack = 3;
    turret.distance = 4;
    let (mut c, mut battle) = lab_fixture(vec![
        troop("attacker", true, [65, 63], 5, 2, 2, 2, 0),
        troop("guard", false, [65, 65], 5, 2, 3, 2, 0),
        turret,
        raid_headquarters(),
    ]);
    c.lab_split_turns = true;
    c.lab_objective = Some(LabObjective::Raid);
    let side = SelfPlaySide::Defence;
    let turret_shot = SelfPlayAction::Shot {
        actor: 2,
        target: 0,
    };
    assert!(
        self_play_candidates(&c, &battle, side)
            .iter()
            .any(|e| e.action == turret_shot)
    );
    self_play_apply(
        &c,
        &mut battle,
        side,
        SelfPlayAction::Shot {
            actor: 1,
            target: 0,
        },
    )
    .unwrap();
    assert_eq!(self_play_terminal(&battle), Some(-1.));
}

#[test]
fn lab_self_play_checks_lethal_charge_with_stationary_support_and_terrain() {
    let mut hammer = troop("hammer", true, [50, 43], 4, 3, 1, 6, 10);
    hammer.heavy = true;
    let sniper = troop("sniper", false, [58, 43], 4, 2, 5, 2, 11);
    let gun = troop("gun", true, [57, 51], 4, 1, 6, 1, 0);
    let exposed = SelfPlayAction::Move {
        actor: 1,
        cell: [56, 45],
    };
    let safe = SelfPlayAction::Move {
        actor: 1,
        cell: [60, 43],
    };
    for (with_support, blocked, penalized) in [
        (false, false, false),
        (true, false, true),
        (true, true, false),
    ] {
        let mut units = vec![hammer.clone(), sniper.clone()];
        if with_support {
            units.push(gun.clone());
        }
        if blocked {
            units.push(building("wall", [53, 43], 1, 19));
        }
        let (c, b) = lab_fixture(units);
        let side = SelfPlaySide::Defence;
        let mut root = SelfPlayNode::default();
        root.expand(&c, &b, side);
        let index = |action| root.edges.iter().position(|e| e.action == action).unwrap();
        let (exposed, safe) = (index(exposed), index(safe));
        let before = root.edges[exposed].prior / root.edges[safe].prior;
        self_play_check_charge_replies(&c, &b, side, &mut root.edges);
        let after = root.edges[exposed].prior / root.edges[safe].prior;
        let expected = if penalized { 0.1 * before } else { before };
        assert!((after - expected).abs() < 1e-9);
    }
}

#[test]
fn lab_self_play_defence_routes_match_the_zero_risk_planner() {
    let start = [60, 60];
    let mut unit = troop("defender", false, start, 10, 5, 1, 6, 10);
    let mut map = vec![CollisionCell::Free; (GRID * GRID) as usize];
    for y in 58..=63 {
        map[idx(61, y)] = CollisionCell::Blocked(3002);
    }
    map[idx(61, 60)] = CollisionCell::LightUnit(2005);
    for heavy in [false, true] {
        unit.heavy = heavy;
        let expected = Field::new(&map, start, heavy, unit.speed as usize, |_| 0);
        for x in 53..=67 {
            for y in 53..=67 {
                let cell = [x, y];
                assert_eq!(
                    self_play_defence_route(&map, &unit, cell),
                    expected.route(cell),
                    "cell {cell:?}, heavy {heavy}"
                );
            }
        }
    }
}

#[test]
fn lab_self_play_policy_replies_keep_reused_priors_intact() {
    let (mut config, battle) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 3, 4, 3, 0),
        troop("guard", false, [54, 48], 12, 3, 4, 3, 0),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let mut weights = vec![0.; SELF_PLAY_POLICY_INPUTS];
    weights[2] = 4.;
    let policy = LabSelfPlayPolicy {
        format: "warzone-self-play-policy-v2".into(),
        training_battles: 1,
        finish_head: None,
        sustained_fire_head: None,
        hidden: vec![SelfPlayPolicyNeuron {
            weights,
            bias: 0.,
            output: 1.,
        }]
        .try_into()
        .unwrap(),
    };
    let side = SelfPlaySide::Attack;
    let mut root = SelfPlayNode::default();
    root.expand(&config, &battle, side);
    let index = root
        .edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let mut history = BTreeMap::new();
    let mut context = SelfPlaySearch {
        config: &config,
        history: &mut history,
        value: None,
        reply_policy: Some(&policy),
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: false,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    };
    for _ in 0..2 {
        root.visit(index, &battle, side, SELF_PLAY_DEPTH, &mut context)
            .unwrap();
    }
    let Some(SelfPlayTransition::Position(child)) = &mut root.edges[index].transition else {
        panic!("Hold must allow an opponent reply");
    };
    let mut fresh = SelfPlayNode::default();
    fresh.expand(&config, &child.battle, side.other());
    let mut learned = SelfPlayNode::default();
    learned.expand(&config, &child.battle, side.other());
    policy.apply_priors(&config, &child.battle, side.other(), &mut learned.edges);
    let cached = child.node.reply_priors.as_ref().unwrap();
    assert_eq!(cached.len(), fresh.edges.len());
    assert!(
        cached
            .iter()
            .zip(&fresh.edges)
            .any(|(&prior, edge)| (prior - edge.prior).abs() > 1e-9)
    );
    for (index, edge) in child.node.edges.iter().enumerate() {
        assert_eq!(edge.prior, fresh.edges[index].prior);
        assert_eq!(cached[index], learned.edges[index].prior);
    }
    child.node.reset_search();
    assert!(child.node.reply_priors.is_none());

    // At depth two below the root the old search ignored the supplied policy.
    for enabled in [false, true] {
        let mut deep = config.clone();
        deep.lab_search_repair = Some(RaidSearchRepair {
            deep_policy: enabled,
            ..Default::default()
        });
        let mut history = BTreeMap::new();
        let mut search = SelfPlaySearch {
            config: &deep,
            history: &mut history,
            value: None,
            reply_policy: Some(&policy),
            gumbel_interior: false,
            verify_replies: false,
            solve_terminal: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
            recorded_history: None,
        };
        let mut node = SelfPlayNode::default();
        node.expand(&deep, &battle, side);
        node.search(&battle, side, SELF_PLAY_DEPTH - 2, &mut search)
            .unwrap();
        assert_eq!(node.reply_priors.is_some(), enabled);
    }
}

#[test]
fn lab_search_depth_counts_cutoffs_separately_from_terminal_actions() {
    let (mut config, battle) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 4, 3, 2, 0),
        troop("guard", false, [50, 48], 3, 3, 3, 2, 0),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let side = SelfPlaySide::Attack;
    let mut history = BTreeMap::from([(self_play_position(&battle, side), 1)]);
    let (mut root, _) = self_play_root(
        &config,
        &battle,
        side,
        Default::default(),
        None,
        false,
        &mut SelfPlayRng(0),
    );
    let mut trace = SelfPlayDepthTrace::new(1);
    let mut context = SelfPlaySearch {
        config: &config,
        history: &mut history,
        value: None,
        reply_policy: None,
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: false,
        depth_limit: 1,
        depth_trace: Some(&mut trace),
        recorded_history: None,
    };
    for action in [
        SelfPlayAction::Hold,
        SelfPlayAction::Shot {
            actor: 0,
            target: 1,
        },
    ] {
        let index = root
            .edges
            .iter()
            .position(|edge| edge.action == action)
            .unwrap();
        root.visit(index, &battle, side, 1, &mut context).unwrap();
    }
    assert_eq!(trace.simulation_depths, [0, 2]);
    assert_eq!(trace.cutoff_evaluations, 1);
}

#[test]
fn lab_short_refutation_replaces_a_proven_loss() {
    let (mut config, battle) = lab_fixture(vec![
        troop("raider", true, [48, 48], 3, 1, 1, 3, 0),
        troop("guard", false, [50, 48], 8, 4, 3, 0, 0),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let side = SelfPlaySide::Attack;
    let opening = BTreeMap::from([(self_play_position(&battle, side), 1)]);
    let mut history = opening.clone();
    let (mut root, _) = self_play_root(
        &config,
        &battle,
        side,
        Default::default(),
        None,
        false,
        &mut SelfPlayRng(0),
    );
    let hold = root
        .edges
        .iter()
        .position(|edge| edge.action == SelfPlayAction::Hold)
        .unwrap();
    let retreat = root
        .edges
        .iter()
        .position(|edge| {
            edge.action
                == SelfPlayAction::Move {
                    actor: 0,
                    cell: [45, 48],
                }
        })
        .unwrap();
    root.edges[retreat].visits = 1;
    let mut context = SelfPlaySearch {
        config: &config,
        history: &mut history,
        value: None,
        reply_policy: None,
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: false,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    };
    let mut stats = SelfPlayRefutations::default();
    let picked =
        self_play_check_refutation(&battle, side, &root, hold, &mut context, &mut stats).unwrap();
    assert_eq!(picked, retreat);
    assert_eq!(stats.refuted, 1);
    assert_eq!(stats.replaced, 1);
    assert_eq!(history, opening);
}

#[test]
fn raid_attack_root_reuse_preserves_action_and_respects_repetition_history() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 3, 4, 3, 0),
        troop("guard", false, [54, 48], 12, 3, 4, 3, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let model_dir = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("training/matchups");
    let policy = LabSelfPlayPolicy::load(&model_dir.join("policy.json")).unwrap();
    let value = LabSelfPlayValue::load(&model_dir.join("value.json")).unwrap();
    let side = SelfPlaySide::Attack;
    let position = self_play_position(&board, side);
    let mut game = RaidGame {
        board,
        side,
        plies: 0,
        history: BTreeMap::from([(position.clone(), 1)]),
        memory: RaidPlanMemory::default(),
    };
    let cache = RaidSearchReuseScope::begin(false, true);
    let search = |game: &mut RaidGame| {
        let fingerprint = raid_attack_history_fingerprint(&game.history);
        let (mut root, _) = self_play_root(
            &config,
            &game.board,
            side,
            SelfPlayNode::default(),
            Some(&policy),
            false,
            &mut SelfPlayRng(0),
        );
        let chosen = raid_native_attack_search(
            &config,
            game,
            &mut root,
            (&value, &policy),
            24,
            Some(fingerprint),
        )
        .unwrap();
        let stats = root
            .edges
            .iter()
            .map(|edge| (edge.action, edge.visits, edge.total))
            .collect::<Vec<_>>();
        (root.edges[chosen].action, stats)
    };
    let original = search(&mut game);
    assert_eq!(search(&mut game), original);
    assert_eq!(cache.result()["attack"]["hits"], 1);
    game.history.insert(position, 2);
    search(&mut game);
    assert_eq!(cache.result()["attack"]["hits"], 1);
    assert_eq!(cache.result()["attack"]["cached_roots"], 2);
}

#[test]
fn branch_snapshots_stop_at_the_last_shared_decision_and_check_the_deployment() {
    let (_, board) = lab_fixture(vec![
        troop("tank", true, [48, 48], 12, 4, 3, 2, 0),
        raid_headquarters(),
    ]);
    let mut path = RaidBranchPath::default();
    let mut frames = Vec::new();
    let mut trace = Vec::new();
    let start = r#"{"raid":"abc","position":{"energy":0},"defence_line":["plan_trace"]}"#;
    let branch = r#"{"raid":"abc","position":{"energy":0},"defence_line":["stock","puct"]}"#;
    path.begin(
        start,
        &[RaidLineStep::PlanTrace; 24],
        &mut frames,
        &mut trace,
    )
    .unwrap();
    assert!(!path.save_at(0) && !path.save_at(11) && path.save_at(12));
    for n in [12, 24] {
        let mut game = RaidGame {
            board: board.clone(),
            plies: 2 * n,
            side: SelfPlaySide::Attack,
            history: BTreeMap::new(),
            memory: Default::default(),
        };
        game.memory.controller_visits.insert([9; 16], 2);
        path.points.insert(
            n,
            RaidBranchPoint {
                game,
                memory: SiegeMemory::default(),
                first_repetition_ply: Some(4),
                planning_decisions: 1,
                plan_overrides: 1,
                building_guard_searches: 0,
                objective_priors: 0,
                native_reviews: None,
            },
        );
    }
    for n in 1..=24 {
        path.frames
            .push(json!({"plan":{},"reply":n,"search_target":{}}));
        for side in [SelfPlaySide::Attack, SelfPlaySide::Defence] {
            path.trace.push(RaidDecisionTrace {
                ply: path.trace.len() + 1,
                side,
                action: SelfPlayAction::Hold,
                baseline: SelfPlayAction::Hold,
                after_reply: true,
                headquarters_hp: None,
                stars: 0,
                plans: Vec::new(),
                attack_memory: None,
            });
        }
    }
    let mut steps = [RaidLineStep::Stock; 24];
    steps[13] = RaidLineStep::Puct;
    path.begin(branch, &steps, &mut frames, &mut trace).unwrap();
    assert_eq!(
        (path.reused, path.points.len(), frames.len(), trace.len()),
        (12, 1, 12, 24)
    );
    assert!(
        frames
            .iter()
            .all(|f| f.get("plan").is_none() && f.get("search_target").is_some())
    );
    assert_eq!(
        path.points[&12].game.memory.controller_visits.get(&[9; 16]),
        Some(&2)
    );
    assert!(path.save_at(14) && path.save_at(19) && !path.save_at(20));
    path.frames = std::mem::take(&mut frames);
    path.trace = std::mem::take(&mut trace);
    let changed = branch.replace("energy\":0", "energy\":1");
    path.begin(&changed, &steps, &mut frames, &mut trace)
        .unwrap();
    assert_eq!(path.reused, 0);
    assert!(path.points.is_empty() && frames.is_empty() && trace.is_empty());
}

#[test]
fn local_attack_window_matches_the_full_sweep_on_borders_and_obstacles() {
    let map: Vec<_> = (0..16384)
        .map(|k| match (k * 17 + k / 128 * 31) % 13 {
            0 | 1 => CollisionCell::Blocked(1),
            2 | 3 => CollisionCell::LightUnit(2),
            _ => CollisionCell::Free,
        })
        .collect();
    for (origin, speed) in [
        ([1, 1], 0),
        ([0, 3], 3),
        ([3, 5], 4),
        ([33, 80], 1),
        ([88, 63], 7),
        ([126, 125], 5),
        ([64, 64], 64),
    ] {
        for heavy in [true, false] {
            let full = distance_map(&map, origin, speed, heavy).unwrap();
            let local = self_play_distances(&map, origin, speed, heavy).unwrap();
            for x in 0..GRID {
                for y in 0..GRID {
                    assert_eq!(
                        local([x, y]),
                        (2..=speed + 1).contains(&full[idx(x, y)]),
                        "origin={origin:?} at [{x},{y}], speed={speed} heavy={heavy}"
                    );
                }
            }
        }
    }
}

#[test]
fn cached_transit_windows_match_sweeps_after_moves_and_board_changes() {
    let mut map = vec![CollisionCell::Free; 16384];
    for seed in 0..12 {
        for (index, cell) in map.iter_mut().enumerate() {
            *cell = match (index * 37 + index / 128 * 23 + seed * 17) % 31 {
                0..=4 => CollisionCell::Blocked(8),
                5..=9 => CollisionCell::LightUnit(7),
                _ => CollisionCell::Free,
            };
        }
        for speed in [0, 1, 2, 3, 4, 5, 6, 7, 8] {
            for origin in [[6, 6], [1, 10], [50, 96], [121, 121], [126, 64]] {
                for heavy in [true, false, false] {
                    let old = distance_map(&map, origin, speed, heavy).unwrap();
                    let cached = self_play_distances(&map, origin, speed, heavy).unwrap();
                    for x in (origin[0] - speed - 1).max(0)..=(origin[0] + speed + 1).min(127) {
                        for y in (origin[1] - speed - 1).max(0)..=(origin[1] + speed + 1).min(127) {
                            assert_eq!(
                                cached([x, y]),
                                (2..=speed + 1).contains(&old[idx(x, y)]),
                                "seed={seed}, origin={origin:?}, speed={speed}, heavy={heavy}, [{x},{y}]"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn nearest_objective_pruning_preserves_gap_at_every_move() {
    let mut buildings = [
        building("east", [21, 21], 2, 5),
        building("far", [95, 78], 8, 3),
        building("west", [11, 23], 7, 4),
        building("overlap", [21, 21], 1, 1),
    ];
    buildings[2].direction = "ne".into();
    let footprints = buildings.each_ref().map(Unit::distance_bounds);
    let mut kept = Vec::new();
    for n in 0..=footprints.len() {
        let all = &footprints[..n];
        for origin in [[1, 2], [15, 17], [20, 20], [28, 27], [83, 101]] {
            for speed in [1, 3, 5, 9] {
                for range in [1, 3, 6, 15] {
                    let closest = |group: &[CellBounds], p| {
                        group
                            .iter()
                            .map(|b| (b.distance_from(p) - range).max(0))
                            .min()
                            .unwrap_or(0)
                    };
                    assert_eq!(
                        nearby_objectives(all, origin, speed, range, &mut kept),
                        closest(all, origin)
                    );
                    for x in origin[0] - speed..=origin[0] + speed {
                        for y in origin[1] - speed..=origin[1] + speed {
                            assert_eq!(closest(&kept, [x, y]), closest(all, [x, y]));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn local_charge_mask_matches_full_breadth_first_search() {
    let mut map = vec![CollisionCell::Free; 16384];
    for seed in 0..4 {
        if seed > 0 {
            for (k, cell) in map.iter_mut().enumerate() {
                *cell = match (k * 17 + k / 128 * 31 + seed) % 11 {
                    0..=2 => CollisionCell::Blocked(1),
                    3..=4 => CollisionCell::LightUnit(2),
                    _ => CollisionCell::Free,
                };
            }
        }
        for origin in [[0, 3], [1, 1], [66, 75], [126, 125], [127, 127]] {
            for speed in [0, 1, 2, 3, 4, 5, 6, 9] {
                let mut unit = troop("guard", false, origin, 10, 4, 1, speed, 10);
                for heavy in [true, false] {
                    unit.heavy = heavy;
                    let full = charge_field(&map, &unit);
                    let local = self_play_charge_field(&map, &unit);
                    for x in 0..GRID {
                        for y in 0..GRID {
                            assert_eq!(
                                local([x, y]),
                                full[idx(x, y)] != u8::MAX,
                                "origin={origin:?} at [{x},{y}], speed={speed} heavy={heavy}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn pruned_move_threats_match_every_destination_bit_for_bit() {
    let mut enemies = [
        troop("close", false, [41, 44], 4, 12, 3, 1, 0),
        troop("resistant", false, [34, 41], 40, 4, 7, 2, 7),
        troop("remote", false, [10, 82], 60, 16, 5, 3, 11),
        building("turret", [45, 37], 4, 3),
    ];
    enemies[3].hp = 50;
    enemies[3].attack = 10;
    enemies[3].distance = 6;
    let mut threats = SelfPlayThreats::default();
    for speed in [1, 3, 5, 9] {
        for ability in [0, 7, 10, 11] {
            let actor = troop("actor", true, [40, 40], 32, 13, 3, speed, ability);
            for n in 0..=enemies.len() {
                let targets = &enemies[..n];
                threats.prepare(&actor, targets.iter());
                for x in 40 - speed..=40 + speed {
                    for y in 40 - speed..=40 + speed {
                        let p = [x, y];
                        let mut risk = 0;
                        let mut contact = 0_f64;
                        for target in targets {
                            if cheb(target.cell(), p) <= target.distance {
                                risk += target.damage_to(&actor);
                            }
                            let damage = f64::from(actor.damage_to(target).min(target.hp));
                            let gap = (target.distance_from(p) - actor.range()).max(0);
                            contact = contact.max(damage / (1. + f64::from(gap) * 0.7));
                        }
                        let (actual_risk, actual_contact) = threats.evaluate(p);
                        assert_eq!(risk, actual_risk);
                        assert_eq!(contact.to_bits(), actual_contact.to_bits());
                    }
                }
            }
        }
    }
}

#[test]
fn cached_footprints_preserve_rotated_rectangles_and_single_cell_troops() {
    for mut unit in [
        building("factory", [38, 42], 4, 3),
        troop("tank", true, [38, 42], 20, 4, 4, 2, 0),
    ] {
        unit.w = 4;
        unit.h = 3;
        for direction in ["se", "ne", "nw", "sw"] {
            unit.direction = direction.into();
            let bounds = unit.distance_bounds();
            let [w, h] = if unit.kind == "unit" {
                [1, 1]
            } else {
                unit.size()
            };
            let [left, top] = [38 - w / 2, 42 - h / 2];
            for x in 32..=44 {
                for y in 36..=48 {
                    let closest = [x.clamp(left, left + w - 1), y.clamp(top, top + h - 1)];
                    assert_eq!(bounds.distance_from([x, y]), cheb([x, y], closest));
                }
            }
        }
    }
}

#[test]
fn deferred_leaves_preserve_puct_visits_and_values_on_both_sides() {
    fn compare(eager: &SelfPlayNode, deferred: &SelfPlayNode) -> usize {
        assert_eq!(eager.ready, deferred.ready);
        assert_eq!(eager.visits, deferred.visits);
        assert_eq!(eager.total.to_bits(), deferred.total.to_bits());
        assert_eq!(eager.solved, deferred.solved);
        if deferred.ready && deferred.edges.is_empty() {
            assert_eq!(deferred.visits, 0);
            assert!(!eager.edges.is_empty());
            assert!(eager.edges.iter().all(|edge| edge.visits == 0));
            return 1;
        }
        assert_eq!(eager.edges.len(), deferred.edges.len());
        let mut skipped = 0;
        for (a, b) in eager.edges.iter().zip(&deferred.edges) {
            assert_eq!(a.action, b.action);
            assert_eq!(a.prior.to_bits(), b.prior.to_bits());
            assert_eq!(a.visits, b.visits);
            assert_eq!(a.total.to_bits(), b.total.to_bits());
            match (&a.transition, &b.transition) {
                (Some(SelfPlayTransition::Position(a)), Some(SelfPlayTransition::Position(b))) => {
                    skipped += compare(&a.node, &b.node);
                }
                (Some(SelfPlayTransition::Terminal(a)), Some(SelfPlayTransition::Terminal(b))) => {
                    assert_eq!(a.to_bits(), b.to_bits());
                }
                (None, None) => {}
                _ => panic!("Search took a different transition"),
            }
        }
        skipped
    }

    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("other", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Pvp);
    let model = RaidSiegeModel::mix_v4_131226().unwrap();
    let run = |side, defer_leaf_moves, reply_policy: bool| {
        let mut recorded = BTreeMap::new();
        raid_record_position(&mut recorded, &board, side);
        let (mut root, _) = self_play_root(
            &config,
            &board,
            side,
            SelfPlayNode::default(),
            Some(&model.policy),
            false,
            &mut SelfPlayRng(0),
        );
        root.defer_leaf_moves = defer_leaf_moves;
        let mut trace = SelfPlayDepthTrace::new(SELF_PLAY_DEPTH);
        let mut history = BTreeMap::new();
        let mut search = raid_search_context(&config, &mut history, &model.value);
        search.recorded_history = Some(&recorded);
        search.reply_policy = reply_policy.then_some(&model.policy);
        search.depth_trace = Some(&mut trace);
        let mut decisions = Vec::new();
        for _ in 0..96 {
            let value = root
                .search(&board, side, SELF_PLAY_DEPTH, &mut search)
                .unwrap();
            decisions.push((value.to_bits(), root.select(false, &mut SelfPlayRng(0))));
        }
        assert!(history.is_empty());
        let mut depths = Vec::new();
        raid_leaf_depths(&root, 1, &mut depths);
        assert_eq!(depths.iter().sum::<usize>(), 96);
        assert!(depths.len() > 2);
        (
            root,
            (
                decisions,
                depths,
                trace.simulation_depths,
                trace.cutoff_evaluations,
            ),
        )
    };
    for side in [SelfPlaySide::Attack, SelfPlaySide::Defence] {
        for reply_policy in [false, true] {
            let (eager, stats) = run(side, false, reply_policy);
            let (deferred, actual) = run(side, true, reply_policy);
            assert_eq!(stats, actual);
            assert!(compare(&eager, &deferred) > 0);
        }
    }
}

#[test]
fn lab_self_play_reused_subtree_matches_a_fresh_search() {
    let (mut config, mut battle) = lab_fixture(vec![
        troop("raider", true, [48, 48], 12, 3, 4, 3, 0),
        troop("guard", false, [54, 48], 12, 3, 4, 3, 0),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let attack = SelfPlaySide::Attack;
    let defence = SelfPlaySide::Defence;
    let mut history = BTreeMap::from([(self_play_position(&battle, attack), 1)]);
    let (mut root, _) = self_play_root(
        &config,
        &battle,
        attack,
        SelfPlayNode::default(),
        None,
        true,
        &mut SelfPlayRng(1),
    );
    let mut context = SelfPlaySearch {
        config: &config,
        history: &mut history,
        value: None,
        reply_policy: None,
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: false,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    };
    for _ in 0..64 {
        root.search(&battle, attack, 12, &mut context).unwrap();
    }
    let (action, mut child) = root
        .edges
        .into_iter()
        .find_map(|edge| match edge.transition {
            Some(SelfPlayTransition::Position(child)) if child.node.visits > 0 => {
                Some((edge.action, child))
            }
            _ => None,
        })
        .expect("search should have explored at least one reply");
    self_play_apply(&config, &mut battle, attack, action).unwrap();
    battle.visuals.clear();
    battle.log.clear();
    history.insert(self_play_position(&battle, defence), 1);
    child.node.reset_search();
    let search = |node, mut seen| {
        let (mut root, _) = self_play_root(
            &config,
            &battle,
            defence,
            node,
            None,
            true,
            &mut SelfPlayRng(2),
        );
        let mut context = SelfPlaySearch {
            config: &config,
            history: &mut seen,
            value: None,
            reply_policy: None,
            gumbel_interior: false,
            verify_replies: false,
            solve_terminal: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
            recorded_history: None,
        };
        for _ in 0..32 {
            root.search(&battle, defence, 12, &mut context).unwrap();
        }
        root.edges
            .into_iter()
            .map(|edge| (edge.action, edge.visits, edge.total))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        search(child.node, history.clone()),
        search(SelfPlayNode::default(), history),
    );
}

#[test]
fn lab_tactics_checks_a_charge_that_makes_the_volley_lethal() {
    let (mut config, battle) = lab_fixture(vec![
        troop("armor", true, [65, 67], 9, 4, 4, 3, 0),
        troop("commando", true, [64, 69], 2, 2, 1, 5, 10),
        troop("guard", false, [69, 68], 6, 5, 1, 6, 10),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;

    assert_eq!(lab_reply_to(&battle, 2), Some((4, 0)));
    assert_eq!(lab_supported_charge_replies(&battle), vec![(1, 2)]);
    let mut reply = battle;
    assert!(reply.player_attack(&config, 1, 2).unwrap());
    assert_eq!(reply.units[2].hp, 0);
}

#[test]
fn lab_self_play_charge_and_response_match_regular_pvp_volley() {
    let (mut c, initial) = lab_fixture(vec![
        troop("commando", true, [48, 48], 4, 2, 1, 5, 10),
        troop("sniper", true, [49, 51], 4, 2, 5, 2, 11),
        troop("victim", false, [52, 48], 2, 3, 3, 2, 0),
        troop("tank", false, [54, 48], 12, 4, 3, 2, 0),
        troop("gun", false, [55, 48], 8, 2, 4, 2, 0),
    ]);
    c.lab_rollout = true;
    c.lab_objective = Some(LabObjective::Elimination);
    let landing = [52, 47];
    let mut regular = initial.clone();
    assert!(
        regular
            .player_attack_at(&c, 0, 2, landing.map(|n| n - OFFSET))
            .unwrap()
    );
    assert!(regular.units[0].hp <= 0);
    assert!(regular.units[2].hp <= 0);
    let primary = regular
        .visuals
        .iter()
        .find_map(|event| match event {
            VisualEvent::Attack { uid, target, .. } if target == "commando" => regular.index(uid),
            _ => None,
        })
        .unwrap();

    c.lab_split_turns = true;
    let mut split = initial;
    let attack = SelfPlayAction::Charge {
        actor: 0,
        target: 2,
        cell: landing,
    };
    assert!(
        self_play_candidates(&c, &split, SelfPlaySide::Attack)
            .iter()
            .any(|edge| edge.action == attack)
    );
    self_play_apply(&c, &mut split, SelfPlaySide::Attack, attack).unwrap();
    assert_eq!(split.units[0].hp, 4);
    assert_eq!(split.units[0].cell(), landing);
    assert!(split.units[2].hp <= 0);
    let mut ruled = split.clone();
    let mut rules = SelfPlayPlanner::default();
    rules.observe(&ruled);
    assert_eq!(
        rules
            .play(&c, &mut ruled, SelfPlaySide::Defence, None)
            .unwrap(),
        SelfPlayAction::Shot {
            actor: primary,
            target: 0
        }
    );
    let mut ruled_visuals = split.visuals.clone();
    ruled_visuals.extend(ruled.visuals.iter().cloned());
    assert_eq!(ruled.view(), regular.view());
    assert_eq!(json!(ruled_visuals), json!(regular.visuals));
    let mut visuals = std::mem::take(&mut split.visuals);
    self_play_apply(
        &c,
        &mut split,
        SelfPlaySide::Defence,
        SelfPlayAction::Shot {
            actor: primary,
            target: 0,
        },
    )
    .unwrap();
    visuals.extend(split.visuals.iter().cloned());
    assert_eq!(split.view(), regular.view());
    assert_eq!(json!(visuals), json!(regular.visuals));
}

#[test]
fn lab_self_play_tree_respects_the_moving_side_and_counts_root_visits() {
    let (mut c, initial) = lab_fixture(vec![
        troop("attacker", true, [48, 48], 2, 2, 3, 2, 0),
        troop("defender", false, [51, 48], 2, 2, 3, 2, 0),
    ]);
    c.lab_split_turns = true;
    for (side, actor, target) in [(SelfPlaySide::Attack, 0, 1), (SelfPlaySide::Defence, 1, 0)] {
        let mut tree = SelfPlayNode::default();
        let mut rng = SelfPlayRng(23);
        let position = self_play_position(&initial, side);
        let mut history = BTreeMap::from([(position.clone(), 1)]);
        tree.expand(&c, &initial, side);
        let mut context = SelfPlaySearch {
            config: &c,
            history: &mut history,
            value: None,
            reply_policy: None,
            gumbel_interior: false,
            verify_replies: false,
            solve_terminal: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
            recorded_history: None,
        };
        for _ in 0..16 {
            tree.search(&initial, side, 12, &mut context).unwrap();
        }
        assert_eq!(history, BTreeMap::from([(position, 1)]));
        let selected = &tree.edges[tree.select(false, &mut rng)];
        assert_eq!(selected.action, SelfPlayAction::Shot { actor, target });
        assert_eq!(selected.average(), 1.);
        assert_eq!(tree.edges.iter().map(|edge| edge.visits).sum::<usize>(), 16);
    }
}

#[test]
fn self_play_manual_turn_matches_the_arena_after_the_players_move() {
    let (mut config, mut manual) = lab_fixture(vec![
        troop("raider", true, [49, 48], 5, 3, 3, 2, 0),
        troop("second", true, [43, 47], 8, 4, 2, 2, 0),
        troop("guard", false, [52, 48], 8, 3, 3, 2, 0),
        troop("support", false, [52, 49], 5, 2, 4, 2, 0),
    ]);
    let model = std::sync::Arc::new(LabSelfPlayController {
        puzzle: None,
        policy: LabSelfPlayPolicy {
            format: "warzone-self-play-policy-v3".into(),
            training_battles: 1,
            finish_head: None,
            sustained_fire_head: None,
            hidden: vec![SelfPlayPolicyNeuron {
                weights: vec![0.; ENTITY_POLICY_INPUTS],
                bias: 0.,
                output: 0.,
            }]
            .try_into()
            .unwrap(),
        },
        value: LabSelfPlayValue {
            format: "warzone-self-play-value-v2".into(),
            training_battles: 1,
            hidden: vec![],
            output_bias: [0.; 3],
            relation_encoder: vec![],
            unit_encoder: Vec::new(),
            ply_discount: None,
            finish_time: None,
            pvp_head: None,
            pvp_withdrawal_head: None,
            pvp_objective_head: None,
            raid_plan_head: None,
            pvp_siege_head: None,
            board_teacher: None,
            board_teacher_value_only: false,
            board_teacher_root_policy: false,
            board_teacher_policy_residual: false,
            teacher_worker: None,
            reply_threat: None,
        },
        simulations: 32,
        policy_path: "policy.json".into(),
        value_path: "value.json".into(),
    });
    config.lab_self_play = Some(model.clone());
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut scene = crate::Scene::load(&pack).unwrap();
    scene.combat.as_mut().unwrap().lab_self_play = Some(model.clone());
    scene.select_language(1).unwrap();
    assert!(std::sync::Arc::ptr_eq(
        scene
            .combat
            .as_ref()
            .unwrap()
            .lab_self_play
            .as_ref()
            .unwrap(),
        &model,
    ));
    config.lab_objective = Some(LabObjective::Raid);
    manual.lab_record_attack_turn(&config);
    let mut arena = manual.clone();
    let mut split = config.clone();
    split.lab_split_turns = true;
    split.lab_rollout = true;
    let start = self_play_position(&arena, SelfPlaySide::Attack);
    let landing = [50, 48];
    assert!(
        arena
            .player_move(&split, 0, landing.map(|n| n - OFFSET))
            .unwrap()
    );
    let mut history = BTreeMap::from([
        (start, 1),
        (self_play_position(&arena, SelfPlaySide::Defence), 1),
    ]);
    let mut rng = SelfPlayRng(0);
    let side = SelfPlaySide::Defence;
    let (mut root, _) = self_play_root(
        &split,
        &arena,
        side,
        Default::default(),
        Some(&model.policy),
        false,
        &mut rng,
    );
    let mut search = SelfPlaySearch {
        config: &split,
        history: &mut history,
        value: Some(&model.value),
        reply_policy: None,
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: false,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    };
    for _ in 0..32 {
        root.search(&arena, side, SELF_PLAY_DEPTH, &mut search)
            .unwrap();
    }
    let action = root.edges[root.select(false, &mut rng)].action;
    self_play_apply(&split, &mut arena, side, action).unwrap();
    assert!(
        manual
            .player_move(&config, 0, landing.map(|n| n - OFFSET))
            .unwrap()
    );
    assert_eq!(
        self_play_position(&manual, side),
        self_play_position(&arena, side)
    );
    assert_eq!(manual.result, arena.result);
    let history = &manual.lab_played.as_ref().unwrap().positions;
    assert_eq!(history.len(), 3);
    assert_eq!(
        history.last(),
        Some(&self_play_position(&manual, SelfPlaySide::Attack))
    );
}

#[test]
fn choosing_either_stationary_shooter_for_a_volley_leaves_the_same_board() {
    let (mut config, battle) = lab_fixture(vec![
        troop("raider-a", true, [48, 48], 7, 3, 4, 2, 0),
        troop("raider-b", true, [49, 49], 7, 3, 4, 2, 0),
        troop("guard-a", false, [51, 48], 7, 2, 4, 2, 0),
        troop("guard-b", false, [51, 49], 5, 2, 4, 2, 0),
    ]);
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Raid);
    for (side, actors, target) in [
        (SelfPlaySide::Attack, [0, 1], 3),
        (SelfPlaySide::Defence, [2, 3], 0),
    ] {
        let boards = actors.map(|actor| {
            let mut after = battle.clone();
            self_play_apply(
                &config,
                &mut after,
                side,
                SelfPlayAction::Shot { actor, target },
            )
            .unwrap();
            (self_play_position(&after, side.other()), after.result)
        });
        assert_eq!(boards[0], boards[1]);
    }
}

#[test]
fn entity_policy_sees_the_unit_covered_by_a_tank_move_and_a_supported_kill() {
    let (_, battle) = lab_fixture(vec![
        troop("tank", true, [48, 48], 10, 5, 3, 2, 0),
        troop("left", false, [44, 48], 5, 2, 3, 2, 0),
        troop("right", false, [52, 48], 8, 2, 3, 2, 0),
    ]);
    let position = SelfPlayPolicyPosition::new(&battle, SelfPlaySide::Attack);
    let context = SelfPlayEntityContext::new(&position);
    let movement = |x| SelfPlayAction::Move {
        actor: 0,
        cell: [x, 48],
    };
    assert_eq!(
        position.features(movement(47)),
        position.features(movement(49))
    );
    let left = context.features(&position, movement(47));
    let right = context.features(&position, movement(49));
    let foe = SELF_PLAY_POLICY_INPUTS + ENTITY_SLOTS * ENTITY_FIELDS;
    assert_eq!(left[foe + 4], 5. / 16.);
    assert_eq!(right[foe + 4], 8. / 16.);
    assert_eq!(left[foe + 11], 1.);
    assert_eq!(right[foe + 11], 5. / 8.);
    let hold = context.features(&position, SelfPlayAction::Hold);
    assert_eq!(hold[SELF_PLAY_POLICY_INPUTS], 1.);
    assert_eq!(hold[foe + 11], 0.);

    let (_, battle) = lab_fixture(vec![
        troop("raider", true, [48, 48], 4, 3, 3, 2, 0),
        troop("guard", false, [50, 48], 7, 2, 3, 2, 0),
        troop("support", false, [50, 49], 5, 2, 3, 2, 0),
    ]);
    let position = SelfPlayPolicyPosition::new(&battle, SelfPlaySide::Defence);
    let context = SelfPlayEntityContext::new(&position);
    let row = context.features(
        &position,
        SelfPlayAction::Shot {
            actor: 1,
            target: 0,
        },
    );
    assert_eq!(row[25], 1.);
    assert!(row[foe..].iter().all(|&x| x == 0.));
    assert_eq!(row[SELF_PLAY_POLICY_INPUTS + 11], 0.);
}

#[test]
fn lab_self_play_policy_keeps_legal_actions_and_weights_a_supported_kill() {
    let (c, battle) = lab_fixture(vec![
        troop("actor", true, [48, 48], 6, 2, 3, 2, 0),
        troop("support", true, [48, 49], 6, 3, 4, 2, 0),
        troop("foe", false, [50, 48], 5, 4, 3, 2, 0),
    ]);
    let side = SelfPlaySide::Attack;
    let shot = SelfPlayAction::Shot {
        actor: 0,
        target: 2,
    };
    let row = SelfPlayPolicyPosition::new(&battle, side).features(shot);
    assert_eq!(row[3], 1.);
    assert_eq!(row[16], 4. / 6.);
    assert_eq!(row[17], 0.);
    assert_eq!(row[24], 1.);
    assert_eq!(row[25], 1.);
    let mut weights = [0.; SELF_PLAY_POLICY_INPUTS];
    weights[3] = 12.;
    let policy = LabSelfPlayPolicy {
        format: "warzone-self-play-policy-v1".into(),
        training_battles: 1,
        finish_head: None,
        sustained_fire_head: None,
        hidden: vec![SelfPlayPolicyNeuron {
            weights: weights.to_vec(),
            bias: 0.,
            output: 1.,
        }]
        .try_into()
        .unwrap(),
    };
    let mut root = SelfPlayNode::default();
    root.expand(&c, &battle, side);
    let actions: Vec<_> = root.edges.iter().map(|edge| edge.action).collect();
    let i = actions.iter().position(|&action| action == shot).unwrap();
    let original = root.edges[i].prior;
    policy.apply_priors(&c, &battle, side, &mut root.edges);
    assert_eq!(
        actions,
        root.edges
            .iter()
            .map(|edge| edge.action)
            .collect::<Vec<_>>()
    );
    assert!(root.edges[i].prior > original);
    assert!(root.edges.iter().all(|edge| edge.prior > 0.));
    assert!((root.edges.iter().map(|edge| edge.prior).sum::<f64>() - 1.).abs() < 1e-9);
}

#[test]
fn lab_a_wipeout_with_no_attacker_left_is_a_loss() {
    let raider = troop("raider", true, [50, 50], 0, 5, 2, 2, 0);
    let guard = troop("guard", false, [58, 50], 0, 1, 1, 1, 0);
    let (_, mut battle) = lab_fixture(vec![raider, guard]);
    battle.pvp_results().unwrap();
    assert_eq!(LabObjective::Elimination.finish(&mut battle).unwrap(), None);
    assert_eq!(
        LabEnd::new(&battle, LabObjective::Elimination, None).attacker_won,
        Some(false)
    );
}

#[test]
fn lab_selective_counterplay_scores_charge_sacrifices_only_with_a_headquarters() {
    let raider = troop("raider", true, [50, 50], 8, 5, 2, 2, 0);
    let guard = troop("guard", false, [53, 50], 2, 2, 1, 5, 10);
    let (c, mut battle) = lab_fixture(vec![raider, guard, raid_headquarters()]);
    let charge = LabBranch {
        decision: Some(DecisionReason::RankedAttack.select(Plan::Attack(
            1,
            0,
            Some(vec![[53, 50], [52, 50], [51, 50]]),
        ))),
        position: battle.clone(),
        features: [0.; LAB_FEATURES],
        hq_intercept: false,
    };
    let map = battle.collisions(&c);
    let planner = Planner::new(&battle, &map, battle.own());
    let broad = planner.lab_refinement(&charge, LAB_COUNTERPLAY);
    assert_eq!(broad.charge, Some(1));
    assert!(broad.hunt_reply);
    let selective = planner.lab_refinement(&charge, LAB_SELECTIVE_COUNTERPLAY);
    assert_eq!(selective.charge, Some(1));
    assert!(!selective.hunt_reply);
    battle.units.pop();
    let map = battle.collisions(&c);
    let planner = Planner::new(&battle, &map, battle.own());
    let selective = planner.lab_refinement(&charge, LAB_SELECTIVE_COUNTERPLAY);
    assert_eq!(selective.charge, None);
    assert!(!selective.hunt_reply);
}

#[test]
fn lab_protects_the_only_charge_unit_when_a_long_range_raider_survives_the_trade() {
    let mut gun = troop("artillery", true, [50, 50], 1, 5, 6, 1, 0);
    gun.heavy = true;
    let commando = troop("commando", false, [53, 50], 2, 2, 1, 5, 10);
    let armor = troop("armor", false, [54, 50], 9, 4, 4, 3, 0);
    let (_, branch) = lab_fixture(vec![gun, commando, armor, raid_headquarters()]);
    let mut reply = branch.clone();
    reply.units[1].hp = 0;
    let cost = lab_value(&branch.units[1]) / 16.;
    let broad = LabChargeRisk::PreserveInterceptor;
    let narrow = LabChargeRisk::FinishArtillery;
    let existing = LabChargeRisk::ExistingArtilleryTarget;
    assert!(lab_charge_cost(&branch, &branch, &reply, 1, cost, broad) > 0.5);
    assert!(lab_charge_cost(&branch, &branch, &reply, 1, cost, narrow) > 0.5);
    assert!(lab_charge_cost(&branch, &branch, &reply, 1, cost, existing) > 0.5);
    let mut healthy_gun = branch.clone();
    healthy_gun.units[0].hp = 3;
    assert!(lab_charge_cost(&healthy_gun, &branch, &reply, 1, cost, narrow) > 0.5);
    assert_eq!(
        lab_charge_cost(&healthy_gun, &branch, &reply, 1, cost, existing),
        0.
    );
    assert_eq!(
        lab_charge_cost(&branch, &branch, &reply, 1, cost + 0.1, narrow),
        0.
    );
    reply.units[0].heavy = false;
    assert_eq!(
        lab_charge_cost(&branch, &branch, &reply, 1, cost, narrow),
        0.
    );
    reply.units[0].heavy = true;
    reply.units[2].ability = 10;
    assert_eq!(
        lab_charge_cost(&branch, &branch, &reply, 1, cost, narrow),
        0.
    );
}

#[test]
fn lab_endgame_values_the_survival_of_the_last_guard() {
    let raider = troop("raider", true, [50, 50], 1, 2, 4, 2, 0);
    let guard = troop("guard", false, [53, 50], 1, 2, 3, 2, 0);
    let (config, battle) = lab_fixture(vec![raider, guard]);
    let mut shot = battle.clone();
    shot.queue_garrison_action(
        Some(DecisionReason::RankedAttack.select(Plan::Attack(1, 0, None))),
        vec![],
    );
    shot.execute(&config).unwrap();
    let attack = lab_continuation_value(&config, &battle, &shot).unwrap();
    let hold = lab_continuation_value(&config, &battle, &battle).unwrap();
    assert!(attack > hold + 2., "{attack} vs {hold}");
}

#[test]
fn lab_recorded_reply_requires_the_matching_player_projection() {
    let raider = troop("raider", true, [50, 50], 10, 2, 4, 2, 0);
    let guard = troop("guard", false, [53, 50], 10, 2, 3, 2, 0);
    let (mut config, after) = lab_fixture(vec![raider, guard]);
    let checkpoint = Checkpoint {
        format: LAB_REFINEMENT,
        epoch: 1,
        weights: [0.; LAB_FEATURES],
        network: None,
        branch_limit: None,
    };
    let log = std::sync::Arc::new(LabDecisionLog::default());
    config.lab_checkpoint = Some(checkpoint.clone());
    config.lab_decisions = Some(log.clone());
    config.lab_rollout = true;
    let mut battle = after.clone();
    assert!(battle.player_attack_all(&config, 1).unwrap());
    let captured = log.rows.lock().unwrap()[0].clone();
    let mut expected = after.clone();
    expected.energy = captured["turn"].as_i64().unwrap() as i32;
    expected.units = serde_json::from_value(captured["units"].clone()).unwrap();
    let mut next = json!({"position": expected, "player_hits": captured["player_hits"]});

    assert!(matches!(
        lab_recorded_reply(&config, &after, &next, &checkpoint).unwrap(),
        Some(LabRecordedReply::Attack { target: 1 })
    ));
    next["position"]["units"][1]["hp"] = 1.into();
    assert!(
        lab_recorded_reply(&config, &after, &next, &checkpoint)
            .unwrap()
            .is_none()
    );
}

#[test]
fn lab_neural_shortlist_uses_action_features_and_preserves_tactical_tie_order() {
    let raider = troop("raider", true, [50, 50], 5, 4, 2, 2, 0);
    let mut guard = troop("guard", false, [52, 50], 10, 3, 4, 2, 0);
    guard.hp = 5;
    let (_, battle) = lab_fixture(vec![raider, guard]);
    let candidate = |plan: Option<Plan>| LabBranch {
        decision: plan.map(|plan| DecisionReason::RankedAttack.select(plan)),
        position: battle.clone(),
        features: [0.; LAB_FEATURES],
        hq_intercept: false,
    };
    let attack = candidate(Some(Plan::Attack(1, 0, None)));
    assert_eq!(
        lab_rank_inputs(&battle, &attack),
        [0., 0., 0., 0., 0., 0., 0., 0., 1., 0.5, 0.375, 0.5, 1., 0.5],
    );
    let mut weights = [0.; LAB_RANK_INPUTS];
    weights[7] = 1.;
    weights[8] = 2.;
    let network = LabNetwork {
        branches: 2,
        keep_baseline: false,
        value_mix: None,
        center: vec![0.; LAB_RANK_INPUTS],
        scale: vec![1.; LAB_RANK_INPUTS],
        hidden: vec![LabNeuron {
            weights: weights.to_vec(),
            bias: 0.,
            output: 1.,
        }],
        bias: 0.,
    };
    assert!(network.valid());
    assert_eq!(network.outcome_adjustment(&battle, &attack, -10.), 0.);
    let calibrated = LabNetwork {
        value_mix: Some(0.3),
        ..network.clone()
    };
    assert_eq!(calibrated.outcome_adjustment(&battle, &attack, -10.), 0.15);
    let mut checkpoint = Checkpoint {
        format: LAB_NEURAL,
        epoch: 1,
        weights: [0.; LAB_FEATURES],
        network: Some(network.into()),
        branch_limit: None,
    };
    let movement = || candidate(Some(Plan::Move(1, vec![[52, 50], [53, 50]])));
    let result = checkpoint.shortlist(&battle, vec![movement(), candidate(None), attack]);
    assert_eq!(result.len(), 2);
    assert!(matches!(
        result[0].decision.as_ref().unwrap().plan,
        Plan::Move(..)
    ));
    assert!(matches!(
        result[1].decision.as_ref().unwrap().plan,
        Plan::Attack(..)
    ));
    checkpoint.set_branch_limit(1).unwrap();
    let result = checkpoint.shortlist(
        &battle,
        vec![movement(), candidate(Some(Plan::Attack(1, 0, None)))],
    );
    assert_eq!(result.len(), 1);
    assert!(matches!(
        result[0].decision.as_ref().unwrap().plan,
        Plan::Attack(..)
    ));
}

#[test]
fn lab_tactics_checks_escape_instead_of_counting_a_kill_after_holding() {
    let tank = raid_armour("tank", false, [50, 46], 10, 3);
    let commando = troop(
        "raider commando",
        true,
        [48 + OFFSET, 47 + OFFSET],
        2,
        2,
        1,
        5,
        10,
    );
    let (mut config, battle) = lab_fixture(vec![
        tank,
        commando,
        raid_armour("hyena", true, [47, 52], 9, 4),
        raid_headquarters(),
    ]);
    config.lab_rollout = true;
    let (commando, escape) = lab_attacker_withdrawals(&config, &battle)
        .into_iter()
        .find(|(i, _)| *i == 1)
        .expect("the commando can withdraw");
    let mut escaped = battle.clone();
    assert!(escaped.player_move(&config, commando, escape).unwrap());
    assert!(escaped.units[commando].hp > 0);
    let mut shot = battle.clone();
    shot.queue_garrison_action(
        Some(DecisionReason::SafeCounterattack.select(Plan::Attack(0, 1, None))),
        vec![],
    );
    shot.execute(&config).unwrap();
    assert!(shot.units[commando].hp <= 0);
    assert!(
        lab_tactical_value(&config, &battle, &shot, false, None)
            > lab_tactical_value(&config, &battle, &battle, false, None)
    );
}

#[test]
fn lab_tactics_offers_tank_counterpressure_against_a_raider_that_needs_two_hits() {
    let tank = raid_armour("tank", false, [50, 46], 10, 3);
    let hyena = raid_armour("hyena", true, [47, 51], 9, 4);
    let (config, battle) = lab_fixture(vec![tank, hyena, raid_headquarters()]);
    let map = battle.collisions(&config);
    let planner = Planner::new(&battle, &map, battle.own());
    assert!(battle.units[0].damage_to(&battle.units[1]) < battle.units[1].hp);
    let moves = planner.lab_armored_moves();
    assert!(moves.iter().any(|plan| {
        matches!(plan, Plan::Move(0, route)
            if battle.units[1].distance_from(*route.last().unwrap()) <= battle.units[0].range()
            && planner.incoming(0, *route.last().unwrap(), None) < battle.units[0].hp)
    }));
}

#[test]
fn lab_tactics_punishes_an_armored_raider_at_headquarters() {
    let mut tank = raid_armour("tank", false, [57, 48], 10, 3);
    tank.mode = 0;
    let mut hyena = raid_armour("hyena", true, [54, 45], 9, 4);
    hyena.speed = 3;
    let mut headquarters = raid_headquarters();
    headquarters.enemy = false;
    headquarters.hp = 32;
    headquarters.hp_max = 40;
    let mut supply = building("supply", [52 + OFFSET, 44 + OFFSET], 2, 2);
    supply.id = 1003;
    supply.hp = 8;
    supply.hp_max = 8;
    supply.enemy = false;
    let mut storage = building("storage", [52 + OFFSET, 52 + OFFSET], 2, 2);
    storage.id = 1007;
    storage.hp = 12;
    storage.hp_max = 12;
    storage.enemy = false;
    let (mut config, mut battle) = lab_fixture(vec![tank, hyena, headquarters, supply, storage]);
    battle.pvp.as_mut().unwrap().attackers.push("hyena".into());
    config.lab_rollout = true;
    let map = battle.collisions(&config);
    let mut planner = Planner::new(&battle, &map, battle.own());
    let baseline = planner.choose();
    let checkpoint = Checkpoint {
        format: LAB_TACTICS,
        epoch: 1,
        weights: [0.; LAB_FEATURES],
        network: None,
        branch_limit: None,
    };
    let decision = planner
        .choose_checkpoint(&config, baseline, &checkpoint)
        .unwrap();
    assert!(matches!(decision.plan, Plan::Attack(0, 1, None)));
}

#[test]
fn lab_tactics_intercepts_a_commando_chipping_the_headquarters() {
    let tank = raid_armour("tank", false, [52, 49], 10, 3);
    let commando = troop("commando", true, [57 + OFFSET, 47 + OFFSET], 2, 2, 1, 5, 10);
    let mut headquarters = raid_headquarters();
    headquarters.enemy = false;
    headquarters.hp = 28;
    headquarters.hp_max = 40;
    let (mut config, mut battle) = lab_fixture(vec![tank, commando, headquarters]);
    config.lab_rollout = true;
    let map = battle.collisions(&config);
    let mut planner = Planner::new(&battle, &map, battle.own());
    planner.player_hits = vec![(1, 2)];
    let baseline = planner.choose();
    let checkpoint = Checkpoint {
        format: LAB_HEADQUARTERS_DEFENCE,
        epoch: 1,
        weights: [0.; LAB_FEATURES],
        network: None,
        branch_limit: None,
    };
    let decision = planner
        .choose_checkpoint(&config, baseline, &checkpoint)
        .expect("the tank needs to answer the ongoing attack");
    assert!(matches!(&decision.plan, Plan::Move(0, route)
        if battle.units[1].distance_from(*route.last().unwrap()) <= battle.units[0].range()));
    battle.queue_garrison_action(Some(decision), vec![]);
    battle.execute(&config).unwrap();
    assert!(battle.player_attack(&config, 1, 2).unwrap());
    assert!(battle.units[1].hp <= 0);
}

#[test]
fn lab_refinement_stages_a_charge_outside_the_snipers_firing_range() {
    let guard = troop("guard", false, [50 + OFFSET, 52 + OFFSET], 2, 2, 1, 5, 10);
    let mut sniper = troop("raider", true, [49 + OFFSET, 44 + OFFSET], 1, 2, 5, 2, 11);
    sniper.id = 2017;
    let (config, battle) = lab_fixture(vec![guard, sniper, raid_headquarters()]);
    let map = battle.collisions(&config);
    let mut planner = Planner::new(&battle, &map, battle.own());
    planner.player_hits = vec![(1, 2)];
    let Some(Plan::Move(0, route)) = planner.lab_hq_intercept(LAB_REFINEMENT) else {
        panic!("Expected a safe first step towards the sniper");
    };
    let landing = *route.last().unwrap();
    assert!(battle.units[1].distance_from(landing) > battle.units[1].range());
    assert!(battle.units[1].distance_from(landing) <= battle.units[0].range());
}

#[test]
fn lab_headquarters_interception_routes_slow_artillery_around_buildings() {
    let mut artillery = raid_armour("artillery", false, [51, 47], 5, 6);
    artillery.id = 2015;
    artillery.speed = 1;
    let hyena = raid_armour("hyena", true, [62, 53], 9, 4);
    let mut hq = raid_headquarters();
    hq.x = f64::from(61 + OFFSET);
    hq.enemy = false;
    hq.hp = 40;
    hq.hp_max = 40;
    let wall = building("wall", [53 + OFFSET, 48 + OFFSET], 1, 3);
    let (config, mut battle) = lab_fixture(vec![artillery, hyena, hq, wall]);
    assert!(battle.units[1].distance_to(&battle.units[2]) <= battle.units[1].distance);

    let firing_turn = (0..8)
        .find(|&turn| {
            if battle.units[0].distance_to(&battle.units[1]) <= battle.units[0].distance {
                return true;
            }
            let map = battle.collisions(&config);
            let mut planner = Planner::new(&battle, &map, battle.own());
            if turn > 0 {
                planner.player_hits = vec![(1, 2)];
            }
            let plan = planner
                .lab_hq_intercept(LAB_PROTECT_EXISTING_COUNTER)
                .expect("HQ can survive until the artillery gets into range");
            battle.queue_garrison_action(
                Some(DecisionReason::InterceptAtHeadquarters.select(plan)),
                vec![],
            );
            battle.execute(&config).unwrap();
            battle.units[2].hp -= 4;
            false
        })
        .expect("artillery must reach its firing tile");
    assert!(firing_turn > 3);
    assert!(battle.units[1].distance_to(&battle.units[0]) > battle.units[1].distance);
}

#[test]
fn lab_refinement_checks_a_second_lethal_volley_after_a_tank_advance() {
    let tank = raid_armour("tank", false, [55, 50], 10, 3);
    let mut raider = raid_armour("raider", true, [51, 50], 9, 4);
    raider.attack = 5;
    let (mut config, battle) = lab_fixture(vec![tank, raider, raid_headquarters()]);
    config.lab_rollout = true;
    let mut reply = battle.clone();
    reply.units[0].hp = 5;
    let after = lab_repeat_fire(&config, &battle, &reply, 0)
        .expect("the raider can repeat the volley and destroy the tank");
    assert!(after.units[0].hp <= 0);
}

#[test]
fn firing_route_counts_legal_stops_and_uses_the_target_footprint() {
    let mut target = troop("target", true, [60, 60], 9, 4, 3, 2, 0);
    let mut map = vec![CollisionCell::Blocked(7000); (GRID * GRID) as usize];
    for x in 50..60 {
        map[idx(x, 60)] = CollisionCell::Free;
    }
    let turns = |m: &[CollisionCell], t: &Unit, heavy| {
        turns_to_firing_range(m, &[t], 1, 2, heavy)[idx(53, 60)]
    };
    assert_eq!(turns(&map, &target, true), 3);
    map[idx(55, 60)] = CollisionCell::LightUnit(2005);
    assert_eq!(turns(&map, &target, false), 4);
    assert_eq!(turns(&map, &target, true), ROUTE_FAR);
    map[idx(55, 60)] = CollisionCell::Free;
    target.kind = "building".into();
    target.w = 5;
    target.h = 5;
    assert_eq!(turns(&map, &target, true), 2);
}

#[test]
fn blockade_inputs_compare_hq_entries_and_only_activate_for_a_direct_fire_duel() {
    let (config, mut battle) = lab_fixture(vec![
        raid_headquarters(),
        troop("guard", false, [73, 64], 10, 5, 3, 2, 0),
        troop("raider", true, [79, 61], 9, 4, 4, 3, 0),
    ]);
    let pos = SelfPlayPolicyPosition::new(&battle, SelfPlaySide::Defence);
    let context = HeadquartersBlockade::new(&config, &pos).unwrap();
    let move_to = |cell| SelfPlayAction::Move { actor: 1, cell };
    let south = context.features(&pos, move_to([74, 66]));
    let north = context.features(&pos, move_to([73, 62]));
    assert_eq!(north[0], 1.);
    assert!(north[12] < south[12]);
    let mut elimination = config.clone();
    elimination.lab_objective = Some(LabObjective::Elimination);
    assert!(HeadquartersBlockade::new(&elimination, &pos).is_none());
    assert!(
        HeadquartersBlockade::new(
            &config,
            &SelfPlayPolicyPosition::new(&battle, SelfPlaySide::Attack)
        )
        .is_none()
    );
    battle
        .units
        .push(troop("ally", false, [66, 64], 10, 5, 3, 2, 0));
    let pos = SelfPlayPolicyPosition::new(&battle, SelfPlaySide::Defence);
    let inputs = PolicyInputContext::new("warzone-self-play-policy-v5", &config, &pos);
    inputs.with_features(&pos, SelfPlayAction::Hold, |x| {
        assert_eq!(x[..32], pos.features(SelfPlayAction::Hold));
        assert_eq!(x[32..], [0.; BLOCKADE_FIELDS]);
    });
}

#[test]
fn tactical_puzzles_distinguish_hp_thresholds_and_blocked_passages() {
    let root = std::path::Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack")).unwrap();
    let policy = LabSelfPlayPolicy::load(&root.join("training/matchups/policy.json")).unwrap();
    let value = LabSelfPlayValue::load(&root.join("training/matchups/value.json")).unwrap();
    let rows = exam_lab_puzzles(&scene, "all", &policy, &value, 1).unwrap();
    let mut ids = BTreeSet::new();
    for row in &rows {
        let id = row["id"].as_str().unwrap();
        assert!(ids.insert(id), "duplicate puzzle {id}");
        assert_eq!(id.parse::<LabScenario>().unwrap().puzzle().unwrap().id, id);
        if row["plies"].is_null() {
            assert_eq!(row["status"], "practice");
            assert!(row.get("correct").is_none());
            if row["objective"] == "headquarters" {
                assert!(
                    row["units"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|u| u["type"] == 1000 && u["hp"] == 40)
                );
            } else {
                assert_eq!(row["objective"], "elimination");
            }
            continue;
        }
        let count = row["correct"].as_array().unwrap().len();
        assert!(
            count < row["legal"].as_u64().unwrap() as usize
                || matches!(id, "pass-closed" | "crossing-counterfire-wounded"),
            "every action solves {id}"
        );
        assert_eq!(
            count == 0,
            matches!(
                id,
                "hammer-trap"
                    | "counterturn-slow"
                    | "diagonal-full-hp"
                    | "building-hammer-open"
                    | "volley-counterturn-armour"
                    | "dense-landing-armour"
                    | "infantry-lane-heavy"
                    | "countercharge-wounded"
                    | "ranged-safe-fork-long"
            ),
            "{id}"
        );
        assert_eq!(
            row["solution_line"].as_array().unwrap().is_empty(),
            count == 0,
            "{id}"
        );
        if count > 0 {
            assert!(
                row["correct"]
                    .as_array()
                    .unwrap()
                    .contains(&row["solution_line"][0])
            );
        }
    }
    let row = |name| rows.iter().find(|r| r["id"] == name).unwrap();
    assert_eq!(
        row("same-board-garrison")["correct"],
        json!([{"shot":{"actor":2,"target":1}}])
    );
    let hq_openings = row("same-board-headquarters")["correct"]
        .as_array()
        .unwrap();
    assert!(!hq_openings.is_empty() && hq_openings.iter().all(|m| m.get("move").is_some()));
    assert_eq!(
        row("diagonal-intercept")["correct"],
        json!([{"move":{"actor":1,"cell":[67,65]}}])
    );
    for (name, x) in [("counterturn", 67), ("counterturn-wounded", 63)] {
        assert!(
            row(name)["correct"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["move"]["cell"][0] == x)
        );
    }
    assert_eq!(
        row("building-hammer")["correct"],
        json!([{"shot":{"actor":2,"target":1}}])
    );
    for id in ["hq-three-shots", "crossing-counterfire"] {
        let scenario: LabScenario = id.parse().unwrap();
        let mut shorter = scenario.puzzle().unwrap().clone();
        shorter.plies = Some(5);
        let bounded = shorter
            .exam(&scene, &policy, &value, 1, PuzzleOutput::Exam)
            .unwrap();
        assert_eq!(
            bounded["status"], "no_solution",
            "{id} should need four actions"
        );
    }
    assert_eq!(row("pass-closed")["ideal"], "draw");
    assert_eq!(row("pass-closed")["endgame"]["ideal"], "draw");
    assert!(row("pass-closed")["endgame"]["forced_plies"].is_null());
    let mut duel = "pass-closed"
        .parse::<LabScenario>()
        .unwrap()
        .puzzle()
        .unwrap()
        .clone();
    duel.size = [4, 1];
    duel.rocks.clear();
    duel.attack = vec![PuzzleTroop(2009, 0, 0, 9)];
    duel.defence = vec![PuzzleTroop(2011, 2, 0, 7)];
    duel.stats = [
        (
            "a0".into(),
            PuzzleStats {
                health: Some(9),
                speed: Some(0),
                attack: Some(4),
                ..Default::default()
            },
        ),
        (
            "d0".into(),
            PuzzleStats {
                health: Some(7),
                speed: Some(0),
                attack: Some(5),
                ..Default::default()
            },
        ),
    ]
    .into();
    let (config, board) = duel.opening(&scene).unwrap();
    for side in [SelfPlaySide::Attack, SelfPlaySide::Defence] {
        duel.side = side;
        let solved = duel.duel_endgame(&config, &board).unwrap();
        assert_eq!(solved["ideal"], json!(side));
        assert_eq!(solved["forced_plies"], 3);
        let comparison = duel
            .duel_training(&scene, &policy, &value, 8, true)
            .unwrap();
        let first = &comparison["positions"][0];
        assert_eq!(first["side"], json!(side));
        assert_eq!(first["outcomes"], json!([-1, 1]));
        assert_eq!(first["inputs"].as_array().unwrap().len(), 2);
    }
    assert_eq!(row("countercharge-wounded")["ideal"], "attack");
    assert_eq!(row("crossing-counterfire-wounded")["ideal"], "draw");
    assert_eq!(
        row("pass-closed-error")["correct"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let pair = row("crossfire-pair-narrow")["correct"].as_array().unwrap();
    assert_eq!(pair.len(), 2);
    assert!(pair.iter().all(|e| e.get("shot").is_some()));
    for (id, direction) in [("hq-flank-guard-north", -1), ("hq-flank-guard-south", 1)] {
        let r = row(id);
        let y = r["units"][1]["cell"][1].as_i64().unwrap();
        let answers = r["correct"].as_array().unwrap();
        assert_eq!(answers.len(), 6);
        assert!(
            answers
                .iter()
                .all(|e| (e["move"]["cell"][1].as_i64().unwrap() - y).signum() == direction)
        );
    }
    for (id, dy, building) in [
        ("mirror-guard-north", 2, 1000),
        ("mirror-guard-south", -2, 1003),
    ] {
        let r = row(id);
        let guard = &r["units"][0];
        let visitor = &r["units"][2];
        assert_eq!(r["units"][1]["type"], building);
        for field in ["hp", "attack", "range", "speed", "ability", "heavy"] {
            assert_eq!(guard[field], visitor[field], "{id}: {field}");
        }
        let x = guard["cell"][0].as_i64().unwrap();
        let y = guard["cell"][1].as_i64().unwrap();
        assert_eq!(visitor["cell"], json!([x - 5, y + dy]));
        assert_eq!(
            r["correct"],
            json!([{"move":{"actor":0,"cell":[x - 2, y + dy]}}])
        );
    }
    assert_eq!(
        row("mirror-raid-punish")["correct"],
        json!([{"move": {"actor": 2, "cell": [70,70]}}, {"move": {"actor": 2, "cell": [70,71]}}])
    );
    for (id, target) in [("mirror-raid-close", 0), ("mirror-raid-hold", 1)] {
        assert_eq!(
            row(id)["correct"],
            json!([{"shot": {"actor": 2, "target": target}}])
        );
    }
    let escape = row("crossfire-pair-escape");
    assert_eq!(escape["correct"], json!([{"shot":{"actor":0,"target":1}}]));
    let line = escape["solution_line"].as_array().unwrap();
    assert_eq!(line[1]["move"]["actor"], 2);
    assert_eq!(line[2]["move"]["actor"], 0);
    for (id, actor, moves) in [
        ("crossfire-pair-reinforce", 2, 5),
        ("artillery-retreat-under-cover", 2, 3),
    ] {
        let correct = row(id)["correct"].as_array().unwrap();
        assert_eq!(correct.len(), moves, "{id}");
        assert!(correct.iter().all(|a| a["move"]["actor"] == actor), "{id}");
    }
    let form = row("crossfire-pair-form");
    assert!(
        form["correct"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m.get("move").is_some())
    );
    let scenario: LabScenario = "crossfire-pair-form".parse().unwrap();
    let p = scenario.puzzle().unwrap();
    let (_, mut board) = p.opening(&scene).unwrap();
    for unit in &board.units[1..] {
        assert!(unit.distance_to(&board.units[0]) > unit.range());
    }
    for i in 1..3 {
        board.units[i].hp = 0;
        assert!(!p.kept_protected_units(&board).unwrap());
        board.units[i].hp = 4;
    }
    let continuations = p.pair_followups(&scene).unwrap();
    for hp in [3, 4] {
        assert!(
            continuations.iter().any(|next| {
                next.plies == Some(5)
                    && next.attack[0].1 == 1
                    && next.attack[0].2 == 0
                    && next.attack[0].3 == hp
                    && next.attack[1].1 == 0
                    && next.attack[1].2 == 2
                    && next.attack[1].3 == 4
                    && next.defence[0].1 == 4
                    && next.defence[0].2 == 1
                    && next.defence[0].3 == 4
            }),
            "missing reply with first attacker at {hp} HP"
        );
    }
    let setup = row("setup-hammer")["correct"].as_array().unwrap();
    assert!(setup.iter().any(|e| e.get("shot").is_some()));
    assert!(setup.iter().any(|e| e["move"]["actor"] == 0));
    for (id, initial_range) in [
        ("raid-hq-flank", true),
        ("raid-hq-flank-v2", false),
        ("hq-three-shots-guard-close", false),
    ] {
        let scenario: LabScenario = id.parse().unwrap();
        let p = scenario.puzzle().unwrap();
        let (_, b) = p.opening(&scene).unwrap();
        let a = &b.units[p.defence.len()];
        let guard = &b.units[p.defence.len() - 1];
        assert_eq!(a.distance_to(guard) <= a.range(), initial_range);
    }
    for id in ["infantry-lane-light", "infantry-lane-heavy"] {
        let u = &row(id)["units"][2];
        assert_eq!(u["type"], 2007);
        assert_eq!(u["heavy"], id.ends_with("heavy"));
    }
    let hammer = rows.iter().find(|r| r["id"] == "hammer-finish").unwrap();
    assert_eq!(hammer["correct"], json!([{"shot":{"actor":0,"target":2}}]));
    let fork = rows.iter().find(|r| r["id"] == "fork-break").unwrap();
    // Two escapes beyond maximum range and six inside the SA-1000 blind zone.
    let gun: [i32; 2] = serde_json::from_value(fork["units"][2]["cell"].clone()).unwrap();
    let mut safe = [0; 2];
    for action in fork["correct"].as_array().unwrap() {
        let cell: [i32; 2] = serde_json::from_value(action["move"]["cell"].clone()).unwrap();
        let gap = cheb(cell, gun);
        assert!(!(3..=6).contains(&gap));
        safe[usize::from(gap < 3)] += 1;
    }
    assert_eq!(safe, [2, 6]);
}

#[test]
fn puzzle_defender_can_select_a_guard_and_finish_the_raid_before_an_attacking_reply() {
    use crate::battle_selection::{Intent, Selection};
    use crate::mission::Command;

    let (mut config, mut board) = lab_fixture(vec![
        troop("guard", false, [23, 24], 5, 3, 4, 2, 0),
        troop("visitor", true, [25, 24], 2, 2, 3, 2, 0),
    ]);
    assert!(board.puzzle_selection_view(&config).is_none());
    config.lab_manual_defence = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let view = board.puzzle_selection_view(&config).unwrap();
    let mut selection = Selection::default();
    selection.click(&view, &config, Some("guard"), [7, 8]);
    selection.click(&view, &config, Some("visitor"), [9, 8]);
    let Intent::Attack(guard, visitor) = selection.click(&view, &config, Some("visitor"), [9, 8])
    else {
        panic!("expected a confirmed shot at the visiting army");
    };
    assert!(
        !board
            .puzzle_round(&config, &Command::Attack(visitor.clone(), guard.clone()))
            .unwrap()
    );
    assert!(
        board
            .puzzle_round(&config, &Command::Attack(guard, visitor))
            .unwrap()
    );
    assert_eq!(board.result.as_deref(), Some("lose"));
    assert_eq!(board.units[0].hp, 5);
}

#[test]
fn reply_features_see_a_charge_around_an_open_flank_after_the_same_shot() {
    let root = std::path::Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack")).unwrap();
    let threat = |name: &str| {
        let scenario: LabScenario = name.parse().unwrap();
        let (config, board) = scenario.puzzle().unwrap().opening(&scene).unwrap();
        let position = SelfPlayPolicyPosition::new(&board, SelfPlaySide::Attack);
        let context = ReplyPolicyContext::new(&config, &position, false);
        let features = context.features(
            &position,
            SelfPlayAction::Shot {
                actor: 2,
                target: 1,
            },
        );
        [
            features[ENTITY_POLICY_INPUTS + 12 + 1],
            features[ENTITY_POLICY_INPUTS + 12 + 3],
        ]
    };
    assert_eq!(threat("building-hammer"), [0., 0.]);
    let [charge_or_shot, direct_only] = threat("building-hammer-open");
    assert!(charge_or_shot > 0.);
    assert_eq!(direct_only, 0.);
}

#[test]
fn puzzle_labels_and_features_do_not_depend_on_the_mercenary_variant_of_a_unit() {
    let root = std::path::Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack")).unwrap();
    let policy = LabSelfPlayPolicy::load(&root.join("training/matchups/policy.json")).unwrap();
    let value = LabSelfPlayValue::load(&root.join("training/matchups/value.json")).unwrap();
    let scenario: LabScenario = "building-commandos".parse().unwrap();
    let original = scenario.puzzle().unwrap();
    let mut mercenaries = original.clone();
    for unit in &mut mercenaries.attack {
        assert_eq!(unit.0, 2005);
        unit.0 = 2004;
    }
    let solve = |puzzle: &LabPuzzle| {
        puzzle
            .exam(
                &scene,
                &policy,
                &value,
                0,
                PuzzleOutput::Dataset {
                    format: "warzone-self-play-policy-v6",
                    prove: true,
                },
            )
            .unwrap()
    };
    let first = solve(original);
    let second = solve(&mercenaries);
    for field in ["actions", "correct", "inputs"] {
        assert_eq!(
            first[field], second[field],
            "different {field} after an equivalent unit substitution"
        );
    }
    // Give an unrelated sprite the same movement class, attack and abilities.
    let (_, board) = original.opening(&scene).unwrap();
    let mut swapped = original.clone();
    for (slot, troop) in swapped.attack.iter_mut().enumerate() {
        troop.0 = 2017;
        let u = &board.units[original.defence.len() + slot];
        swapped.stats.insert(
            format!("a{slot}"),
            PuzzleStats {
                health: Some(u.hp_max),
                attack: Some(u.attack),
                distance: Some(u.distance),
                speed: Some(u.speed),
                ability: Some(u.ability),
                heavy: Some(u.heavy),
            },
        );
    }
    let reskinned = solve(&swapped);
    for field in ["actions", "correct", "inputs", "parent_prior", "selected"] {
        assert_eq!(
            first[field], reskinned[field],
            "unit ID leaked into {field}"
        );
    }
}

#[test]
fn proven_winning_branch_outweighs_an_earlier_monte_carlo_leader() {
    let root = std::path::Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack")).unwrap();
    let scenario: LabScenario = "range-edge".parse().unwrap();
    let (config, board) = scenario.puzzle().unwrap().opening(&scene).unwrap();
    let side = SelfPlaySide::Attack;
    let mut node = SelfPlayNode::default();
    node.expand(&config, &board, side);
    node.edges[0].visits = 24;
    node.visits = 24;
    let terminal = node
        .edges
        .iter()
        .position(|e| matches!(e.action, SelfPlayAction::Shot { .. }))
        .unwrap();
    let mut context = SelfPlaySearch {
        config: &config,
        history: &mut BTreeMap::new(),
        value: None,
        reply_policy: None,
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: true,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    };
    assert_eq!(
        node.visit(terminal, &board, side, SELF_PLAY_DEPTH, &mut context)
            .unwrap(),
        1.
    );
    assert_eq!(node.solved, Some(1));
    assert_eq!(node.select(false, &mut SelfPlayRng(0)), terminal);
    node.reset_search();
    assert_eq!(node.solved, None);
    assert!(node.edges.iter().all(|edge| edge.solved.is_none()));
}

#[test]
fn an_equal_intruder_who_commits_to_the_exchange_loses_to_the_first_shot() {
    let scene =
        crate::Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
            .unwrap();
    let scenario: LabScenario = "mirror-guard-north".parse().unwrap();
    let mut puzzle = scenario.puzzle().unwrap().clone();
    puzzle.attack[0].1 = 4;
    puzzle.attack[0].2 = 4;
    puzzle.attack_moves = vec![("a0".into(), [2, 2])];
    let (config, mut board) = puzzle.opening(&scene).unwrap();
    let opening = puzzle.opening_move(&config, &board).unwrap();
    self_play_apply(&config, &mut board, SelfPlaySide::Attack, opening).unwrap();
    let shoot = SelfPlayAction::Shot {
        actor: 0,
        target: 2,
    };
    assert!(
        puzzle
            .lost_on_move(&config, &board, &board, SelfPlaySide::Defence)
            .unwrap()
    );
    let mut side = SelfPlaySide::Defence;
    while self_play_terminal(&board).is_none() {
        let action = if side == SelfPlaySide::Defence {
            shoot
        } else {
            SelfPlayAction::Shot {
                actor: 2,
                target: 0,
            }
        };
        let before = board.clone();
        self_play_apply(&config, &mut board, side, action).unwrap();
        assert!(!puzzle.lost_on_move(&config, &before, &board, side).unwrap());
        side = side.other();
    }
    assert_eq!([board.units[0].hp, board.units[2].hp], [1, 0]);
}

#[test]
fn a_nonlethal_shot_can_leave_the_guard_under_a_free_counterattack() {
    let (mut config, mut board) = lab_fixture(vec![
        troop("raider", true, [67, 64], 6, 5, 4, 2, 0),
        troop("guard", false, [67, 65], 1, 1, 1, 1, 0),
        raid_headquarters(),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Pvp);

    let shot = SelfPlayAction::Shot {
        actor: 1,
        target: 0,
    };
    let (terminal_loss, lost_guard_value) =
        raid_immediate_guard_loss(&config, &board, shot).unwrap();
    assert!(!terminal_loss && lost_guard_value > 0.);

    let trace = |board: &Battle| {
        let game = RaidGame {
            board: board.clone(),
            side: SelfPlaySide::Defence,
            plies: 1,
            history: BTreeMap::new(),
            memory: RaidPlanMemory::default(),
        };
        let mut after = game.board.clone();
        self_play_apply(&config, &mut after, game.side, shot).unwrap();
        let mut features = Vec::new();
        raid_contact_trace(&config, &game, &after, &mut features).unwrap();
        assert_eq!(features.len(), RAID_CONTACT_TRACE_FIELDS);
        let assault = &features[RAID_CONTACT_TRACE_FIELDS / 2..];
        [assault[0], assault[2]]
    };
    assert_eq!(trace(&board), [0.25, 0.]);

    board.units[1].attack = board.units[0].hp;
    assert_eq!(
        raid_immediate_guard_loss(&config, &board, shot).unwrap(),
        (false, 0.)
    );
    assert_eq!(trace(&board), [0., 0.25]);
}

/// Unlimited-turn reachability for this two-soldier board. Damage is irreversible,
/// so smaller HP layers are solved first. Within a layer the least fixed point
/// contains exactly the positions where the visitor can force the requested hits.
#[test]
fn mirror_raid_ideal_guard_concedes_three_headquarters_hits() {
    let scene =
        crate::Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
            .unwrap();
    let scenario: LabScenario = "mirror-raid".parse().unwrap();
    let puzzle = scenario.puzzle().unwrap();
    let (config, board) = puzzle.opening(&scene).unwrap();
    let (a, d, hq) = (&board.units[2], &board.units[0], &board.units[1]);
    // These reductions require two light direct-fire pieces, no supporting fire,
    // one point per hit and a static map on which the unguarded HQ is reachable.
    assert_eq!(board.units.len(), 3);
    for (soldier, foe) in [(a, d), (d, a)] {
        assert_eq!(
            (
                soldier.hp,
                soldier.range(),
                soldier.speed,
                soldier.ability,
                soldier.heavy
            ),
            (4, 2, 2, 0, false)
        );
        assert_eq!(soldier.damage_to(foe), 1);
    }
    assert_eq!((hq.attack, hq.hp, a.damage_to(hq)), (0, 40, 1));
    let mut empty = board.clone();
    empty.units[0].hp = 0;
    empty.units[2].hp = 0;
    let map = empty.collisions(&config);
    let [ox, oy] = puzzle.origin.map(|v| v + OFFSET);
    let cells: Vec<_> = (ox..ox + puzzle.size[0])
        .flat_map(|x| (oy..oy + puzzle.size[1]).map(move |y| [x, y]))
        .filter(|&p| Battle::free(&map, p))
        .collect();
    let index = |cell| cells.binary_search(&cell).unwrap();
    let n = cells.len();
    let graph = |actor: usize, side| {
        let mut single = empty.clone();
        single.units[actor] = board.units[actor].clone();
        cells
            .iter()
            .enumerate()
            .map(|(i, &[x, y])| {
                single.units[actor].x = f64::from(x);
                single.units[actor].y = f64::from(y);
                self_play_candidates(&config, &single, side)
                    .into_iter()
                    .filter_map(|edge| match edge.action {
                        SelfPlayAction::Hold => Some(i),
                        SelfPlayAction::Move { cell, .. } => Some(index(cell)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    // Light infantry can pass through each other. Only the occupied destination
    // must be excluded when using the single-soldier movement graph.
    let moves = graph(2, SelfPlaySide::Attack);
    assert_eq!(moves, graph(0, SelfPlaySide::Defence));
    let hq_shot: Vec<_> = cells
        .iter()
        .map(|&p| hq.distance_from(p) <= a.range())
        .collect();
    let mut connected = hq_shot.clone();
    loop {
        let next: Vec<_> = moves
            .iter()
            .map(|dest| dest.iter().any(|&i| connected[i]))
            .collect();
        if next == connected {
            break;
        }
        connected = next;
    }
    assert!(connected.iter().all(|&yes| yes));
    let initial = index(a.cell()) * n + index(d.cell());
    let contact: Vec<_> = cells
        .iter()
        .flat_map(|&p| cells.iter().map(move |&q| cheb(p, q) <= a.range()))
        .collect();
    // Each entry is the attacker's forced result on [attacker turn, defender turn].
    let blank = vec![vec![[false; 2]; n * n]; 16];
    let mut previous = blank.clone();
    for hits in 1..=hq.hp {
        let mut current = blank.clone();
        for attacker_hp in 1..=4 {
            for guard_hp in 1..=4 {
                let layer = (attacker_hp - 1) * 4 + guard_hp - 1;
                let mut win = vec![[false; 2]; n * n];
                loop {
                    let mut changed = false;
                    for (i, attacker_moves) in moves.iter().enumerate() {
                        for (j, guard_moves) in moves.iter().enumerate() {
                            if i == j {
                                continue;
                            }
                            let state = i * n + j;
                            if !win[state][0] {
                                let hit_hq = hq_shot[i] && (hits == 1 || previous[layer][state][1]);
                                let hit_guard = contact[state]
                                    && (guard_hp == 1 || current[layer - 1][state][1]);
                                if hit_hq
                                    || hit_guard
                                    || attacker_moves.iter().any(|&k| k != j && win[k * n + j][1])
                                {
                                    win[state][0] = true;
                                    changed = true;
                                }
                            }
                            if !win[state][1] {
                                let beats_shot = !contact[state]
                                    || (attacker_hp > 1 && current[layer - 4][state][0]);
                                if beats_shot
                                    && guard_moves.iter().all(|&k| k == i || win[i * n + k][0])
                                {
                                    win[state][1] = true;
                                    changed = true;
                                }
                            }
                        }
                    }
                    if !changed {
                        break;
                    }
                }
                current[layer] = win;
            }
        }
        // One remaining HP also tests whether the first hit can be landed
        // without ever taking a guard shot along the way.
        if hits == 1 {
            assert!(
                !current[3][initial][0],
                "the guard can deny a free first hit"
            );
        }
        assert_eq!(current[15][initial][0], hits <= 3, "forced hits: {hits}");
        // All HP layers are identical. The same recurrence will give the same
        // answer for every remaining HQ hit up to destruction.
        if hits > 1 && current == previous {
            break;
        }
        previous = current;
    }

    // Full-health guard replies from the playtests, checked against every
    // continuation (including cycles), independently of any checkpoint.
    let cell_at = |[x, y]: [i32; 2]| index([ox + x, oy + y]);
    for (raider, guard, safe_cells, safe_shot) in [
        ([3, 7], [6, 9], &[[6, 7], [7, 7], [8, 7]][..], false),
        ([6, 2], [7, 4], &[][..], true),
        ([5, 3], [8, 4], &[[8, 4], [8, 3]][..], false),
    ] {
        let (a, d) = (cell_at(raider), cell_at(guard));
        let safe_moves: BTreeSet<_> = moves[d]
            .iter()
            .copied()
            .filter(|&to| to != a && !previous[15][a * n + to][0])
            .collect();
        assert_eq!(
            safe_moves,
            safe_cells.iter().copied().map(cell_at).collect()
        );
        // With equal damage, firing passes the turn to a 3-HP raider against a 4-HP guard.
        assert_eq!(contact[a * n + d] && !previous[11][a * n + d][0], safe_shot);
    }
}

#[test]
fn opposition_raid_punishes_the_reply_that_was_actually_played() {
    let scene =
        crate::Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
            .unwrap();
    let scenario: LabScenario = "mirror-raid-punish".parse().unwrap();
    let puzzle = scenario.puzzle().unwrap();
    let (config, mut board) = puzzle.opening(&scene).unwrap();
    let [ox, oy] = puzzle.origin.map(|v| v + OFFSET);
    let advance = SelfPlayAction::Move {
        actor: 2,
        cell: [ox + 7, oy + 9],
    };
    let close = SelfPlayAction::Move {
        actor: 0,
        cell: [ox + 7, oy + 8],
    };
    board
        .puzzle_half(&config, Some(puzzle), SelfPlaySide::Attack, advance)
        .unwrap();
    assert!(board.puzzle_result.is_none());
    for (reply, id, target) in [
        (close, "mirror-raid-close", 0),
        (SelfPlayAction::Hold, "mirror-raid-hold", 1),
    ] {
        let mut continuation = board.clone();
        continuation
            .puzzle_half(&config, Some(puzzle), SelfPlaySide::Defence, reply)
            .unwrap();
        let standalone: LabScenario = id.parse().unwrap();
        let (_, fork) = standalone.puzzle().unwrap().opening(&scene).unwrap();
        assert_eq!(
            self_play_position(&fork, SelfPlaySide::Attack),
            self_play_position(&continuation, SelfPlaySide::Attack)
        );
        for action in [
            SelfPlayAction::Shot { actor: 2, target },
            if target == 0 {
                SelfPlayAction::Shot {
                    actor: 2,
                    target: 1,
                }
            } else {
                SelfPlayAction::Hold
            },
        ] {
            let mut graded = continuation.clone();
            graded
                .puzzle_half(&config, Some(puzzle), SelfPlaySide::Attack, action)
                .unwrap();
            assert_eq!(
                graded.puzzle_result.as_deref(),
                Some(if action == (SelfPlayAction::Shot { actor: 2, target }) {
                    "pass"
                } else {
                    "miss"
                })
            );
        }
        // Play out the stationary exchange or the uncontested siege using ordinary combat.
        let shots = continuation.units[target].hp;
        for turn in 1..=shots {
            self_play_apply(
                &config,
                &mut continuation,
                SelfPlaySide::Attack,
                SelfPlayAction::Shot { actor: 2, target },
            )
            .unwrap();
            if turn < shots {
                let counter = if target == 0 {
                    SelfPlayAction::Shot {
                        actor: 0,
                        target: 2,
                    }
                } else {
                    SelfPlayAction::Hold
                };
                self_play_apply(&config, &mut continuation, SelfPlaySide::Defence, counter)
                    .unwrap();
            }
        }
        assert_eq!(self_play_terminal(&continuation), Some(1.));
        assert_eq!(continuation.units[2].hp, if target == 0 { 1 } else { 4 });
    }
}

#[test]
fn opposition_loses_on_access_to_the_protected_footprint_or_a_single_hit() {
    let root = std::path::Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack")).unwrap();
    for (id, guard_x, attacker_x) in [("mirror-guard-north", 8, 7), ("mirror-guard-south", 9, 8)] {
        let scenario: LabScenario = id.parse().unwrap();
        let mut puzzle = scenario.puzzle().unwrap().clone();
        puzzle.defence[0].1 = guard_x;
        puzzle.attack[0].1 = attacker_x - 2;
        puzzle.attack[0].2 = 8;
        puzzle.attack_moves = vec![("a0".into(), [2, 0])];
        // Even without an explicit mode a lone utility building is a raid target.
        puzzle.objective = None;
        let (config, mut board) = puzzle.opening(&scene).unwrap();
        let opening = puzzle.opening_move(&config, &board).unwrap();
        self_play_apply(&config, &mut board, SelfPlaySide::Attack, opening).unwrap();
        let guard_shot = SelfPlayAction::Shot {
            actor: 0,
            target: 2,
        };
        let mut live = board.clone();
        live.puzzle_half(&config, Some(&puzzle), SelfPlaySide::Defence, guard_shot)
            .unwrap();
        assert_eq!(live.puzzle_result.as_deref(), Some("miss"), "{id}");
        assert_eq!(live.units[1].hp, board.units[1].hp);
        self_play_apply(&config, &mut board, SelfPlaySide::Defence, guard_shot).unwrap();
        let shot = SelfPlayAction::Shot {
            actor: 2,
            target: 1,
        };
        assert!(
            self_play_candidates(&config, &board, SelfPlaySide::Attack)
                .iter()
                .any(|edge| edge.action == shot),
            "{id}"
        );
        board
            .puzzle_half(&config, Some(&puzzle), SelfPlaySide::Attack, shot)
            .unwrap();
        assert_eq!(board.puzzle_result.as_deref(), Some("miss"), "{id}");
        assert_eq!(board.units[1].hp, puzzle.start_hp("d1").unwrap() - 1);
    }
}

#[test]
fn puzzle_deadline_ends_on_the_same_half_turn_as_the_proof() {
    let root = std::path::Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack")).unwrap();
    for (id, expected) in [
        ("pass-closed", "draw"),
        ("range-edge", "miss"),
        ("mirror-guard-north", "miss"),
        ("range-corner", "miss"),
    ] {
        let scenario: LabScenario = id.parse().unwrap();
        let puzzle = scenario.puzzle().unwrap();
        let (config, mut board) = puzzle.opening(&scene).unwrap();
        let mut side = SelfPlaySide::Attack;
        if side != puzzle.side {
            let opening = puzzle.opening_move(&config, &board).unwrap();
            board
                .puzzle_half(&config, Some(puzzle), side, opening)
                .unwrap();
            assert_eq!(board.puzzle_result, None);
            side = side.other();
        }
        let mut cache = PuzzleSolutions::default();
        let horizon = puzzle.plies.unwrap();
        let (_, continuation) = puzzle
            .branch(
                &config,
                &board,
                side,
                SelfPlayAction::Hold,
                horizon - 1,
                &mut cache,
            )
            .unwrap();
        for action in std::iter::once(SelfPlayAction::Hold).chain(continuation) {
            assert!(board.result.is_none());
            board
                .puzzle_half(&config, Some(puzzle), side, action)
                .unwrap();
            side = side.other();
        }
        assert_eq!(board.puzzle_result.as_deref(), Some(expected), "{id}");
    }
}

#[test]
fn star_training_opponents_are_explicit_and_exclude_withdrawal() {
    assert!(training_opponent(None, false).unwrap().is_none());
    assert!(training_opponent(None, true).unwrap().is_none());
    for style in RaidAttackStrategy::ALL {
        let label = Some(style.label());
        assert_eq!(
            training_opponent(label, false).unwrap().unwrap().label(),
            style.label()
        );
        assert!(training_opponent(label, true).is_err());
    }
    assert!(training_opponent(Some("unknown"), false).is_err());
}

#[test]
fn star_cleanup_preserves_the_optional_stalled_game_budget() {
    assert_eq!(star_continuation_limit(84, 384, true, false), 384);
    assert_eq!(star_continuation_limit(84, 384, true, true), 640);
    assert_eq!(star_continuation_limit(384, 384, false, true), 640);
    assert_eq!(star_continuation_limit(84, 384, false, true), 340);
    assert_eq!(
        star_continuation_limit(84, usize::MAX, true, true),
        usize::MAX
    );
}

#[test]
fn star_cleanup_requires_a_live_pvp_attacker_and_no_remaining_defences() {
    let mut turret = building("turret", [48, 48], 1, 1);
    turret.id = 1021;
    turret.attack = 3;
    turret.distance = 4;
    let (_, mut board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        turret,
        raid_headquarters(),
        building("storage", [46, 46], 1, 1),
    ]);
    let ready = |b: &Battle| star_cleanup_ready(b, SelfPlaySide::Attack);
    board.units[1].hp = 0;
    board.units[2].damaged = true;
    assert!(!ready(&board));
    board.units[3].hp = 0;
    board.units[3].damaged = true;
    assert!(ready(&board));
    assert!(!star_cleanup_ready(&board, SelfPlaySide::Defence));

    board.units[2].damaged = false;
    assert!(!ready(&board));
    board.units[2].hp = 0;
    assert!(ready(&board));
    board.units[1].hp = 1;
    assert!(!ready(&board));
    board.units[1].hp = 0;
    board.units[0].hp = 0;
    assert!(!ready(&board));
    board.units[0].hp = 1;
    board.result = Some("win".into());
    assert!(!ready(&board));
    board.result = None;
    assert!(ready(&board));
    board.pvp = None;
    assert!(!ready(&board));
}

#[test]
fn star_objective_inputs_track_distance_and_headquarters_progress_from_deployment() {
    let (config, mut board) = lab_fixture(vec![
        troop("raider", true, [25, 25], 40, 3, 5, 2, 0),
        raid_headquarters(),
        building("storage", [86, 74], 1, 1),
    ]);
    let attack = |b: &Battle| raid_objective_inputs(&config, b, SelfPlaySide::Attack);
    let start: [f64; 16] = attack(&board);
    assert_eq!(&start[..6], &[0., 0., 1. / 12., 0., 1., 0.]);
    assert_eq!(&start[6..10], &[-1., 0.33, 0.67, 1.]);
    assert_eq!(&start[10..], &[1., 0., 0., 1., 1., 2. / 48.]);

    board.units[0].x = board.units[1].x - 4.;
    board.units[0].y = board.units[1].y;
    let near = attack(&board);
    assert_eq!(&near[3..6], &[0.5, 0., 0.03]);
    assert_eq!(near[14], 0.);
    board.units[1].hp = 0;
    board.units[1].damaged = true;
    let after = attack(&board);
    assert_eq!(&after[..3], &[2. / 3., 0.5, 0.]);
    assert_eq!(&after[10..14], &[1., 1., 1., 0.]);
    let defence = raid_objective_inputs(&config, &board, SelfPlaySide::Defence);
    assert_eq!(&defence[10..14], &[0., 0., 1., 0.]);
}

#[test]
fn star_teacher_replays_only_verified_nonterminal_commands() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let mut expected = board.clone();
    let mut rules = RaidNativeDefence::new(&config, None).unwrap();
    rules.turn(&mut expected, |c, b| b.skip(c)).unwrap();
    let step = RaidNativeRecordedStep {
        command: crate::mission::Command::Skip,
        energy: expected.energy,
        result: expected.result.clone(),
        observed: expected
            .units
            .iter()
            .map(|u| {
                let [x, y] = u.cell();
                (u.uid.clone(), x, y, u.hp)
            })
            .collect(),
    };
    let mut teacher = StarTeacher {
        depth: 32,
        prioritize_win: true,
        rule_prefix: vec![step],
        widening_divisor: 0,
        avoid_repetition: false,
        repetition_probes: 0,
        objective_inputs: false,
        strategic_cleanup: false,
    };
    let mut history = BTreeMap::new();
    let mut actual = board.clone();
    teacher.prepare(&config, &mut actual, &mut history).unwrap();
    assert!(teacher.rule_prefix[0].matches(&actual));
    assert_eq!(history.len(), 1);
    assert_eq!(
        history[&self_play_position(&board, SelfPlaySide::Attack)],
        1
    );
    let key = self_play_position(&board, SelfPlaySide::Attack);
    history.insert(key.clone(), 2);
    teacher
        .prepare(&config, &mut board.clone(), &mut history)
        .unwrap();
    assert_eq!(history[&key], 2);
    teacher.rule_prefix[0].energy += 1;
    assert!(
        teacher
            .prepare(&config, &mut board.clone(), &mut BTreeMap::new())
            .is_err()
    );
    teacher.rule_prefix.clear();
    for depth in [0, 33] {
        teacher.depth = depth;
        assert!(
            teacher
                .prepare(&config, &mut board.clone(), &mut BTreeMap::new())
                .is_err()
        );
    }
}

#[test]
fn star_teacher_does_not_accept_unknown_search_options() {
    let teacher: StarTeacher = serde_json::from_value(json!({"depth":12})).unwrap();
    assert!(!teacher.prioritize_win);
    assert!(!teacher.objective_inputs);
    assert!(!teacher.strategic_cleanup);
    assert!(teacher.rule_prefix.is_empty());
    assert!(serde_json::from_value::<StarTeacher>(json!({"depth":12,"outcome":3})).is_err());
}

#[test]
fn star_teacher_keeps_deep_policy_independent_of_utility_and_resets_each_row() {
    let (mut config, _) = lab_fixture(vec![raid_headquarters()]);
    for (win, expected) in [
        (true, RaidEvaluationTerms::Stars),
        (false, RaidEvaluationTerms::ExpectedStars),
    ] {
        let teacher = StarTeacher {
            depth: 32,
            prioritize_win: win,
            rule_prefix: vec![],
            widening_divisor: 0,
            avoid_repetition: false,
            repetition_probes: 0,
            objective_inputs: false,
            strategic_cleanup: false,
        };
        StarTeacher::configure(&mut config, Some(&teacher));
        assert_eq!(config.lab_pvp_evaluation, expected);
        assert!(config.lab_search_repair.unwrap().deep_policy);
    }
    StarTeacher::configure(&mut config, None);
    assert_eq!(
        config.lab_pvp_evaluation,
        RaidEvaluationTerms::ExpectedStars
    );
    assert!(config.lab_search_repair.is_none());
}

#[test]
fn plan_attack_filter_preserves_order_and_scores_for_shots_and_charges() {
    let (mut config, board) = lab_fixture(vec![
        troop("commando", true, [48, 48], 4, 2, 1, 5, 10),
        troop("sniper", true, [49, 51], 4, 2, 5, 2, 11),
        troop("victim", false, [52, 48], 2, 3, 3, 2, 0),
        troop("tank", false, [54, 48], 12, 4, 3, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    let fights = |movement| {
        self_play_action_candidates(&config, &board, SelfPlaySide::Attack, movement)
            .into_iter()
            .filter(|e| {
                matches!(
                    e.action,
                    SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                )
            })
            .map(|e| (e.action, e.prior))
            .collect::<Vec<_>>()
    };
    let full = fights(true);
    assert!(
        full.iter()
            .any(|(a, _)| matches!(a, SelfPlayAction::Shot { .. }))
    );
    assert!(
        full.iter()
            .any(|(a, _)| matches!(a, SelfPlayAction::Charge { .. }))
    );
    assert_eq!(full, fights(false));
}

#[test]
fn star_widening_caps_new_edges_at_every_depth_and_resets() {
    fn check(node: &SelfPlayNode, divisor: u8) {
        assert_eq!(node.widening_divisor, divisor);
        let mut opened = 0;
        for edge in &node.edges {
            if edge.visits > 0 {
                opened += 1;
            }
            if let Some(SelfPlayTransition::Position(child)) = &edge.transition {
                check(&child.node, divisor);
            }
        }
        assert_eq!(node.opened, opened);
        assert!(opened <= 1 + (node.visits.saturating_sub(1) / usize::from(divisor)).isqrt());
    }
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Pvp);
    let model = RaidSiegeModel::mix_v4_131226().unwrap();
    let side = SelfPlaySide::Defence;
    for divisor in [1, 4] {
        let mut root = SelfPlayNode {
            widening_divisor: divisor,
            ..Default::default()
        };
        root.expand(&config, &board, side);
        let mut history = BTreeMap::new();
        let mut search = raid_search_context(&config, &mut history, &model.value);
        for i in 1..=96 {
            root.search(&board, side, SELF_PLAY_DEPTH, &mut search)
                .unwrap();
            assert_eq!(root.visits, i);
            check(&root, divisor);
        }
        assert!(root.opened > 1 && root.opened < root.edges.len());
        root.reset_search();
        check(&root, divisor);
        assert_eq!(root.opened, 0);
        assert!(history.is_empty());
    }
}

#[test]
fn star_repetition_redirects_only_a_third_visit_without_forcing_finish() {
    let (_, board) = lab_fixture(vec![raid_headquarters()]);
    for side in [SelfPlaySide::Attack, SelfPlaySide::Defence] {
        let key = self_play_position(&board, side.other());
        let mut history = BTreeMap::from([(key.clone(), 1)]);
        let mut stats = StarRepetitions::default();
        let mut root = SelfPlayNode::default();
        let mut looping = SelfPlayEdge::new(SelfPlayAction::Hold, 0.);
        looping.visits = 8;
        looping.transition = Some(SelfPlayTransition::Position(Box::new(SelfPlayChild {
            key: key.clone(),
            battle: board.clone().into(),
            node: SelfPlayNode::default(),
        })));
        root.edges.push(looping);
        let mut finish = SelfPlayEdge::new(SelfPlayAction::Finish, 0.);
        finish.visits = 3;
        finish.transition = Some(SelfPlayTransition::Terminal(0.));
        root.edges.push(finish);
        let mut shot = SelfPlayEdge::new(
            SelfPlayAction::Shot {
                actor: 0,
                target: 1,
            },
            0.,
        );
        shot.visits = 1;
        shot.transition = Some(SelfPlayTransition::Terminal(1.));
        root.edges.push(shot);
        assert_eq!(stats.choose(&root, 0, side, &history), Some(0));
        assert_eq!(stats.attempted, 0);
        history.insert(key, 2);
        assert_eq!(stats.choose(&root, 0, side, &history), Some(2));
        assert_eq!(stats.choose(&root, 1, side, &history), Some(1));
        root.edges[2].visits = 0;
        assert_eq!(stats.choose(&root, 0, side, &history), None);
        assert_eq!(stats.attempted, 2);
        assert_eq!(
            stats.attack_redirects,
            usize::from(side == SelfPlaySide::Attack)
        );
        assert_eq!(
            stats.defence_redirects,
            usize::from(side == SelfPlaySide::Defence)
        );
    }
}

#[test]
fn star_probe_budget_requires_repetition_avoidance_and_has_a_cap() {
    let (config, board) = lab_fixture(vec![raid_headquarters()]);
    for (enabled, budget, valid) in [
        (false, 0, true),
        (false, 1, false),
        (true, 64, true),
        (true, 65, false),
    ] {
        let t: StarTeacher = serde_json::from_value(
            json!({"depth":12,"avoid_repetition":enabled,"repetition_probes":budget}),
        )
        .unwrap();
        assert_eq!(
            t.prepare(&config, &mut board.clone(), &mut BTreeMap::new())
                .is_ok(),
            valid
        );
    }
}

#[test]
fn star_rescue_tests_unvisited_moves_in_prior_order_and_preserves_visits() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Pvp);
    let model = RaidSiegeModel::g2_131226().unwrap();
    for side in [SelfPlaySide::Attack, SelfPlaySide::Defence] {
        let mut root = SelfPlayNode::default();
        root.expand(&config, &board, side);
        let mut moves = root
            .edges
            .iter()
            .filter(|e| matches!(e.action, SelfPlayAction::Move { .. }));
        let mut safe = moves.next().unwrap().clone();
        let mut repeated = moves.next().unwrap().clone();
        safe.prior = 0.1;
        repeated.prior = 0.9;
        let mut visited = SelfPlayEdge::new(SelfPlayAction::Hold, 2.);
        visited.visits = 12;
        let mut after = board.clone();
        self_play_apply(&config, &mut after, side, repeated.action).unwrap();
        let key = self_play_position(&after, side.other());
        root.edges = vec![
            visited,
            SelfPlayEdge::new(SelfPlayAction::Finish, 2.),
            safe,
            repeated,
        ];
        let mut history = BTreeMap::from([(key.clone(), 2)]);
        let search = raid_search_context(&config, &mut history, &model.value);
        let mut stats = StarRepetitions::default();
        assert_eq!(
            stats.probe(&root, &board, side, &search, 0, false).unwrap(),
            None
        );
        assert_eq!(stats.probes, 0);
        assert_eq!(
            stats.probe(&root, &board, side, &search, 1, false).unwrap(),
            None
        );
        assert_eq!(
            stats.probe(&root, &board, side, &search, 12, true).unwrap(),
            Some(2)
        );
        assert_eq!(
            (
                stats.probes,
                stats.exits,
                stats.fast_stalls,
                stats.full_rescues
            ),
            (3, 1, 2, 1)
        );
        assert_eq!(
            stats.attack_rescues,
            usize::from(side == SelfPlaySide::Attack)
        );
        assert_eq!(
            stats.defence_rescues,
            usize::from(side == SelfPlaySide::Defence)
        );
        assert_eq!(
            root.edges.iter().map(|e| e.visits).collect::<Vec<_>>(),
            [12, 0, 0, 0]
        );
        assert!(root.edges.iter().all(|e| e.transition.is_none()));
        assert_eq!(history.len(), 1);
        assert_eq!(history[&key], 2);
    }
}

#[test]
fn star_rescue_maximizes_attack_value_and_minimizes_it_for_defence() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 4, 5, 2, 0),
        troop("guard", false, [25, 25], 40, 4, 5, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    config.lab_objective = Some(LabObjective::Elimination);
    let model = RaidSiegeModel::g2_131226().unwrap();
    for (side, actor) in [(SelfPlaySide::Attack, 0), (SelfPlaySide::Defence, 1)] {
        let shot = SelfPlayAction::Shot {
            actor,
            target: 1 - actor,
        };
        let root = SelfPlayNode {
            edges: vec![
                SelfPlayEdge::new(SelfPlayAction::Hold, 1.),
                SelfPlayEdge::new(shot, 0.),
            ],
            ..Default::default()
        };
        let mut history = BTreeMap::new();
        let mut search = raid_search_context(&config, &mut history, &model.value);
        // Use material alone. A hit improves the acting side's position over holding.
        search.value = None;
        let mut stats = StarRepetitions::default();
        let best = stats.probe(&root, &board, side, &search, 2, true).unwrap();
        assert_eq!(stats.exits, 2);
        assert_eq!(best, Some(1), "{side:?}");
    }
}

#[test]
fn raid_line_preserves_stock_and_expires_after_one_reply() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let model = std::sync::Arc::new(
        RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap(),
    );
    let run = |step: Option<RaidLineStep>| {
        let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
        let mut position = board.clone();
        if step.is_some() {
            native.capture_root().unwrap();
            native.config.raid_siege.as_mut().unwrap().lab_line_step = step;
        }
        let report = native
            .turn(&mut position, |c, b| b.skip(c))
            .unwrap()
            .unwrap();
        assert!(
            native
                .config
                .raid_siege
                .as_ref()
                .unwrap()
                .lab_line_step
                .is_none()
        );
        (
            report.action,
            report.root,
            json!(native.memory()),
            raid_position_key(&self_play_position(&position, SelfPlaySide::Attack)),
        )
    };
    let (action, _, memory, after) = run(None);
    let (selected, root, observed, end) = run(Some(RaidLineStep::Stock));
    assert_eq!(action, selected);
    let stock = root.unwrap();
    assert_eq!(stock.line_stock, action);
    assert_eq!(stock.line_inputs.as_ref().unwrap().len(), 135);
    assert!(stock.line_plan.is_none());
    let (selected, traced, retained, final_key) = run(Some(RaidLineStep::PlanTrace));
    let traced = traced.unwrap();
    assert_eq!((selected, &retained, final_key), (action, &memory, after));
    assert_eq!(traced.line_policy_inputs, stock.line_policy_inputs);
    assert_eq!(traced.puct_choice, stock.puct_choice);
    let offers = traced.line_plan.unwrap();
    assert!(offers.iter().any(|e| e.action == traced.puct_choice));
    let best = offers
        .iter()
        .max_by(|a, b| a.logit.total_cmp(&b.logit))
        .unwrap();
    assert_eq!(Some(best.action), action);
    for offer in offers {
        assert_eq!(traced.candidates[offer.source_index].action, offer.action);
        assert_eq!(traced.candidates[offer.source_index].visits, offer.visits);
        assert_eq!(model.plans.logits(offer.inputs.iter())[0], offer.logit);
    }
    assert_eq!((memory, after), (observed, end));
    let (alternative, root, memory, after) = run(Some(RaidLineStep::Move));
    let replay: RaidLineStep = serde_json::from_value(json!({"replay":{
        "stock":action,"action":alternative,"after":after
    }}))
    .unwrap();
    let (replayed, _, retained, end) = run(Some(replay));
    assert_eq!((replayed, retained, end), (alternative, memory, after));
    let mut frame = json!({"reply":1, "stock":action, "played":replayed, "after":end});
    RaidLineStep::verify_replays(&[replay], &[frame.clone()]).unwrap();
    assert!(RaidLineStep::verify_replays(&[replay], &[]).is_err());
    frame["after"] = json!([]);
    assert!(RaidLineStep::verify_replays(&[replay], &[frame]).is_err());
    let root = root.unwrap();
    assert_eq!(root.line_stock, action);
    assert_eq!(stock.line_inputs, root.line_inputs);
    let before = stock.line_policy_inputs.unwrap();
    let other = root.line_policy_inputs.unwrap();
    assert_eq!(before.len(), other.len());
    assert!(!before.is_empty());
    assert_ne!(before, other);
    assert!(
        root.candidates
            .iter()
            .any(|e| Some(e.action) == alternative)
    );
    assert_ne!(action, alternative);
}

#[test]
fn raid_line_negative_sample_is_independent_of_command_order() {
    let mut edges = (0..32)
        .map(|x| {
            SelfPlayEdge::new(
                SelfPlayAction::Move {
                    actor: 0,
                    cell: [x, 1],
                },
                0.,
            )
        })
        .collect::<Vec<_>>();
    edges[10].visits = 13;
    edges[23].visits = 2;
    let stock = edges[5].action;
    let selected = raid_line_sample_indices([7; 16], &edges, stock, 3);
    let wider = raid_line_sample_indices([7; 16], &edges, stock, 32);
    assert_eq!(wider.len(), edges.len().min(34));
    assert!(selected.iter().all(|i| wider.contains(i)));
    assert_eq!(selected.len(), 5);
    for required in [5, 10, 23] {
        assert!(selected.contains(&required));
    }
    edges.reverse();
    let reversed = raid_line_sample_indices([7; 16], &edges, stock, 3);
    assert_eq!(
        reversed
            .into_iter()
            .rev()
            .map(|j| edges.len() - 1 - j)
            .collect::<Vec<_>>(),
        selected
    );
}

#[test]
fn raid_line_offer_commits_the_selected_compact_course() {
    let stock = SelfPlayAction::Hold;
    let action = SelfPlayAction::Move {
        actor: 3,
        cell: [7, 9],
    };
    let offer = |action, course, source_index| RaidPlanOffer {
        action,
        course,
        source_index,
        visits: 1,
        prior: 0.5,
        inputs: Vec::new(),
        logit: 0.,
    };
    let from = DefenceCourse::Intercept(4);
    let to = DefenceCourse::Intercept(8);
    let menu = [offer(stock, from, 0), offer(action, to, 1)];
    let step = serde_json::from_value::<RaidLineStep>(
        json!({"offer": {"stock": stock, "action": action}}),
    )
    .unwrap();
    assert!(RaidLineStep::validate_courses(None, true).is_err());
    assert!(RaidLineStep::validate_courses(Some(&[step]), false).is_err());
    RaidLineStep::validate_courses(Some(&[step]), true).unwrap();
    let replay = RaidLineStep::Replay {
        stock,
        action,
        after: [2; 16],
    };
    let teacher = serde_json::from_value::<RaidLineStep>(json!("teacher_offer")).unwrap();
    assert!(teacher.uses_teacher());
    assert!(RaidLineStep::validate_courses(Some(&[teacher]), false).is_err());
    RaidLineStep::validate_courses(Some(&[teacher]), true).unwrap();
    for changed in [
        step,
        replay,
        RaidLineStep::Puct,
        RaidLineStep::Teacher,
        teacher,
    ] {
        let mut retained = Some(from);
        assert_eq!(
            raid_line_follow_course(changed, stock, action, &menu, &mut retained).unwrap(),
            Some(true)
        );
        assert_eq!(retained, Some(to));
    }
    let frame = json!({"reply":1, "stock":stock, "played":action, "line_offered":true});
    RaidLineStep::verify_replays(&[step], std::slice::from_ref(&frame)).unwrap();
    assert!(RaidLineStep::verify_replays(&[step], &[]).is_err());
    assert!(RaidLineStep::verify_replays(&[replay], &[frame]).is_err());
    assert!(
        serde_json::to_value(&menu[0])
            .unwrap()
            .get("course")
            .is_none()
    );
}

#[test]
fn raid_line_offer_rejects_missing_or_ambiguous_interventions() {
    let stock = SelfPlayAction::Hold;
    let action = SelfPlayAction::Shot {
        actor: 1,
        target: 2,
    };
    let step = RaidLineStep::Offer { stock, action };
    let current = RaidPlanOffer {
        action: stock,
        course: DefenceCourse::Tactical,
        source_index: 0,
        visits: 1,
        prior: 1.,
        inputs: Vec::new(),
        logit: 0.,
    };
    let other = RaidPlanOffer {
        action,
        course: DefenceCourse::Cover(2),
        ..current.clone()
    };
    let menu = [current, other.clone(), other];
    let mut retained = Some(DefenceCourse::Tactical);
    for offers in [&menu[..1], &menu[..], &menu[1..]] {
        assert!(raid_line_follow_course(step, stock, action, offers, &mut retained).is_err());
        assert_eq!(retained, Some(DefenceCourse::Tactical));
    }
    assert!(raid_line_follow_course(step, action, stock, &menu[..2], &mut retained).is_err());
    assert!(raid_line_follow_course(step, stock, stock, &menu[..2], &mut retained).is_err());
    assert_eq!(
        raid_line_follow_course(RaidLineStep::Puct, stock, stock, &[], &mut retained).unwrap(),
        None
    );
    assert_eq!(retained, Some(DefenceCourse::Tactical));
    assert!(
        raid_line_follow_course(
            RaidLineStep::TeacherOffer,
            stock,
            action,
            &menu[..1],
            &mut retained
        )
        .is_err()
    );
    assert_eq!(retained, Some(DefenceCourse::Tactical));
    assert_eq!(
        raid_line_follow_course(
            RaidLineStep::Teacher,
            stock,
            action,
            &menu[..1],
            &mut retained
        )
        .unwrap(),
        Some(false)
    );
    assert!(retained.is_none());
}

#[test]
fn raid_line_exports_search_visits_before_any_forced_reply() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let model = std::sync::Arc::new(RaidSiegeModel::g2_131226().unwrap());
    let run = |step, capture| {
        let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
        native.capture_root().unwrap();
        let siege = native.config.raid_siege.as_mut().unwrap();
        siege.lab_line_step = Some(step);
        siege.lab_line_visits = capture;
        let mut position = board.clone();
        let report = native
            .turn(&mut position, |c, b| b.skip(c))
            .unwrap()
            .unwrap();
        assert!(!native.config.raid_siege.as_ref().unwrap().lab_line_visits);
        report.root.unwrap()
    };
    let plain = run(RaidLineStep::Stock, false);
    assert!(plain.line_search_target.is_none());
    let stock = run(RaidLineStep::Stock, true);
    assert_eq!(stock.line_stock, plain.line_stock);
    let alternative = run(RaidLineStep::Move, true);
    assert_eq!(stock.line_search_target, alternative.line_search_target);
    let target = stock.line_search_target.unwrap();
    assert_eq!(target.inputs.len(), target.visits.len());
    assert!(target.inputs.iter().all(|x| x.len() == 105));
    assert!(target.inputs.contains(&stock.line_policy_inputs.unwrap()));
    assert!(target.visits.iter().filter(|&&n| n == 0).count() <= 3);
    let visits = |v: &[usize]| v.iter().copied().filter(|&n| n > 0).collect::<Vec<_>>();
    let counts = plain
        .candidates
        .iter()
        .map(|e| e.visits)
        .collect::<Vec<_>>();
    assert!(!visits(&counts).is_empty());
    assert_eq!(visits(&target.visits), visits(&counts));
    assert_eq!(target.legal, counts.len());
    assert_eq!(
        target
            .source_indices
            .iter()
            .map(|&i| counts[i])
            .collect::<Vec<_>>(),
        target.visits
    );
}

#[test]
fn raid_line_pair_charges_the_same_budget_as_deep_puct() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let model = std::sync::Arc::new(RaidSiegeModel::g2_131226().unwrap());
    let run = |step| {
        let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
        native.capture_root().unwrap();
        let siege = native.config.raid_siege.as_mut().unwrap();
        siege.lab_line_step = Some(step);
        siege.lab_line_follow_course = true;
        let mut position = board.clone();
        let report = native
            .turn(&mut position, |c, b| b.skip(c))
            .unwrap()
            .unwrap();
        let root = report.root.unwrap();
        assert_eq!(report.action, root.line_stock);
        assert!(root.line_offered.is_none() && root.line_search_target.is_none());
        assert_eq!(root.selected_course, native.memory().unwrap().course);
        root
    };
    let stock = run(RaidLineStep::PlanTrace);
    let deeper = run(RaidLineStep::PlanDeep);
    let pair = run(RaidLineStep::PlanPair);
    let visits = |r: &RaidRootCoverage| r.candidates.iter().map(|e| e.visits).sum::<usize>();
    assert_eq!(
        [visits(&stock), visits(&deeper), visits(&pair)],
        [24, 32, 32]
    );
    assert!(stock.line_review.is_none() && deeper.line_review.is_none());
    assert_eq!(stock.line_plan, pair.line_plan);
    let mut ranked = stock.line_plan.unwrap();
    ranked.sort_by(|a, b| b.logit.total_cmp(&a.logit));
    let review = pair.line_review.unwrap();
    assert_eq!(review.planner, stock.line_stock.unwrap());
    assert_eq!(review.runner_up, Some(ranked[1].action));
    assert_eq!(review.extra, [4, 4]);
    for (a, b) in stock.candidates.iter().zip(&pair.candidates) {
        assert_eq!(a.action, b.action);
        assert_eq!(
            b.visits - a.visits,
            if ranked[..2].iter().any(|o| o.action == b.action) {
                4
            } else {
                0
            }
        );
    }
    let selected = usize::from(review.values[1] > review.values[0] + 0.05);
    assert_eq!(pair.line_stock, Some(ranked[selected].action));
    assert_eq!(pair.selected_course, Some(ranked[selected].course));
}

#[test]
fn raid_line_contenders_preserve_compact_courses_and_rank_within_a_target_group() {
    let mut edges = (0..6)
        .map(|target| SelfPlayEdge::new(SelfPlayAction::Shot { actor: 7, target }, 0.))
        .collect::<Vec<_>>();
    for (i, e) in edges.iter_mut().enumerate() {
        e.visits = [6, 6, 5, 5, 0, 5][i];
        e.total = [1., 1., 1., 2., 0., 1.][i];
        e.prior = (i + 1) as f64 / 21.;
    }
    let menu = [0, 1].map(|i| RaidPlanOffer {
        action: edges[i].action,
        source_index: i,
        prior: edges[i].prior,
        visits: edges[i].visits,
        inputs: vec![],
        logit: 0.,
        course: DefenceCourse::Tactical,
    });
    assert_eq!(raid_plan_contender_indices(&edges, &menu), vec![3, 2]);
    assert!(raid_plan_contender_indices(&edges, &[]).is_empty());
    let before = edges.clone();
    raid_equal_menu_priors(&mut edges, &menu);
    assert_eq!(edges[0].prior, edges[1].prior);
    assert!((edges.iter().map(|e| e.prior).sum::<f64>() - 1.).abs() < 1e-12);
    for (i, (a, b)) in edges.iter().zip(&before).enumerate() {
        assert_eq!((a.visits, a.total), (b.visits, b.total));
        if i >= 2 {
            assert_eq!(a.prior, b.prior);
        }
    }
}

#[test]
fn raid_line_teacher_offer_encodes_unvisited_moves_with_native_features() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let side = SelfPlaySide::Defence;
    let mut edges = self_play_candidates(&config, &board, side);
    let baseline = edges
        .iter()
        .position(|e| e.action == SelfPlayAction::Hold)
        .unwrap();
    edges[baseline].visits = 24;
    let game = RaidGame {
        board,
        side,
        plies: 7,
        history: BTreeMap::new(),
        memory: RaidPlanMemory::default(),
    };
    let retained = Some(DefenceCourse::Tactical);
    let model = RaidSiegeModel::g2_131226().unwrap();
    let menu = raid_plan_policy_inputs(&config, &game, &edges, baseline, retained, false).unwrap();
    let index = edges
        .iter()
        .enumerate()
        .position(|(i, e)| {
            matches!(e.action, SelfPlayAction::Move { .. }) && !menu.iter().any(|m| m.1 == i)
        })
        .unwrap();
    let extra = raid_plan_tactical_offers(
        &config,
        &game,
        &edges,
        baseline,
        retained,
        &model.plans,
        [index],
    )
    .unwrap();
    assert_eq!(extra.len(), 1);
    let offer = &extra[0];
    assert_eq!(offer.action, edges[index].action);
    assert_eq!(offer.source_index, index);
    assert_eq!(offer.course, DefenceCourse::Tactical);
    assert_eq!(offer.visits, 0);
    assert_eq!(offer.inputs.len(), 161);
    assert_eq!(&offer.inputs[154..], &[1., 0., 0., 0., 1., 0., 0.]);
    assert_eq!(offer.logit, model.plans.logits(offer.inputs.iter())[0]);
}

#[test]
fn raid_line_teacher_charges_seed_visits_without_changing_stock_play() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let model = std::sync::Arc::new(RaidSiegeModel::g2_131226().unwrap());
    let run = |step, request| {
        let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
        native.capture_root().unwrap();
        let siege = native.config.raid_siege.as_mut().unwrap();
        siege.lab_line_step = Some(step);
        siege.lab_line_follow_course = matches!(step, RaidLineStep::TeacherOffer);
        siege.lab_line_teacher = request;
        let mut position = board.clone();
        let report = native
            .turn(&mut position, |c, b| b.skip(c))
            .unwrap()
            .unwrap();
        assert!(
            native
                .config
                .raid_siege
                .as_ref()
                .unwrap()
                .lab_line_teacher
                .is_none()
        );
        (
            report.action,
            report.root.unwrap(),
            json!(native.memory()),
            raid_position_key(&self_play_position(&position, SelfPlaySide::Attack)),
        )
    };
    let (action, plain, memory, end) = run(RaidLineStep::Stock, None);
    for budget in [24, 96, 256, 512] {
        let request = RaidLineTeacher {
            budget,
            replies: vec![1],
            proposal_weights: Some(vec![0.01; 105]),
            menu_visits: None,
            menu_probe: None,
            negative_limit: None,
        };
        let (actual, root, state, after) = run(RaidLineStep::Stock, Some(request.clone()));
        assert_eq!(action, actual);
        assert_eq!(root.puct_choice, plain.puct_choice);
        assert_eq!((&memory, end), (&state, after));
        let target = root.line_search_target.unwrap();
        let meta = target.teacher.as_ref().unwrap();
        assert_eq!(target.visits.iter().sum::<usize>(), budget);
        assert_eq!(target.legal, root.candidates.len());
        assert_eq!(target.source_indices.len(), target.visits.len());
        assert!(target.source_indices.windows(2).all(|p| p[0] < p[1]));
        assert_eq!(
            root.candidates[target.source_indices[meta.stock_index]].action,
            action.unwrap()
        );
        assert_eq!(
            root.candidates[target.source_indices[meta.baseline_index]].action,
            root.puct_choice
        );
        assert_eq!(
            target.inputs[meta.stock_index],
            root.line_policy_inputs.unwrap()
        );
        assert!(target.visits[meta.stock_index] > 0 && target.visits[meta.baseline_index] > 0);
        let (_, forced, _, _) = run(RaidLineStep::Teacher, Some(request));
        assert_eq!(forced.line_search_target.as_deref(), Some(target.as_ref()));
        assert_eq!(
            target.inputs[meta.selected_index],
            forced.line_policy_inputs.unwrap()
        );
    }
    let standard = RaidLineTeacher {
        budget: 128,
        replies: vec![1],
        proposal_weights: None,
        menu_visits: None,
        menu_probe: None,
        negative_limit: None,
    };
    let ordinary = run(RaidLineStep::Stock, Some(standard.clone()))
        .1
        .line_search_target
        .unwrap();
    assert!(ordinary.teacher.as_ref().unwrap().menu_seeds.is_none());
    let (_, traced, _, _) = run(RaidLineStep::PlanTrace, None);
    let original = traced.line_plan.unwrap();
    assert!(!original.is_empty());
    let (played, branch, _, _) = run(RaidLineStep::TeacherOffer, Some(standard.clone()));
    assert_eq!(branch.line_stock, action);
    assert_eq!(branch.puct_choice, plain.puct_choice);
    assert_eq!(branch.line_search_target.as_ref(), Some(&ordinary));
    let menu = branch.line_plan.unwrap();
    assert!(menu.starts_with(&original));
    let chosen = played.unwrap();
    let extra = usize::from(!original.iter().any(|o| o.action == chosen));
    assert_eq!(menu.len(), original.len() + extra);
    let offer = menu.iter().find(|o| o.action == chosen).unwrap();
    let i = ordinary.teacher.as_ref().unwrap().selected_index;
    assert_eq!(offer.source_index, ordinary.source_indices[i]);
    assert_eq!(offer.visits, plain.candidates[offer.source_index].visits);
    assert_eq!(branch.selected_course, Some(offer.course));
    assert_eq!(branch.line_offered, (played != action).then_some(true));
    let expanded = RaidLineTeacher {
        negative_limit: Some(32),
        ..standard.clone()
    };
    let (actual, root, state, after) = run(RaidLineStep::Stock, Some(expanded));
    assert_eq!((action, &memory, end), (actual, &state, after));
    let wide = root.line_search_target.unwrap();
    assert_eq!(wide.teacher.as_ref().unwrap().negative_limit, Some(32));
    for (j, idx) in ordinary.source_indices.iter().enumerate() {
        let k = wide.source_indices.binary_search(idx).unwrap();
        assert_eq!(ordinary.visits[j], wide.visits[k]);
        assert_eq!(ordinary.inputs[j], wide.inputs[k]);
    }
    assert_eq!(wide.visits.iter().sum::<usize>(), standard.budget);
    for minimum in [0, 1, 2, 4] {
        let request = RaidLineTeacher {
            menu_visits: Some(minimum),
            ..standard.clone()
        };
        let (actual, root, state, after) = run(RaidLineStep::Stock, Some(request.clone()));
        assert_eq!((action, &memory, end), (actual, &state, after));
        let target = root.line_search_target.unwrap();
        let seeds = target
            .teacher
            .as_ref()
            .unwrap()
            .menu_seeds
            .as_ref()
            .unwrap();
        assert_eq!(target.visits.iter().sum::<usize>(), 128);
        assert_eq!(seeds.minimum, minimum);
        if minimum == 0 {
            assert_eq!(seeds.added, 0);
            assert_eq!(ordinary.visits, target.visits);
            assert_eq!(ordinary.source_indices, target.source_indices);
        }
        let menu = root.line_plan.unwrap();
        assert!(!menu.is_empty());
        for offer in menu.iter().filter(|o| o.visits == 0) {
            let count = seeds
                .source_indices
                .iter()
                .filter(|&&i| i == offer.source_index)
                .count();
            assert!(count >= minimum);
            if count > 0 {
                let i = target
                    .source_indices
                    .binary_search(&offer.source_index)
                    .unwrap();
                assert!(target.visits[i] >= count);
            }
        }
        let (_, forced, _, _) = run(RaidLineStep::Teacher, Some(request));
        assert_eq!(forced.line_search_target.as_deref(), Some(target.as_ref()));
        for probe in [RaidMenuProbe::Trace, RaidMenuProbe::EqualPriors] {
            let request = RaidLineTeacher {
                menu_probe: Some(probe),
                menu_visits: Some(minimum),
                ..standard.clone()
            };
            let (played, result, state, after) = run(RaidLineStep::PlanTrace, Some(request));
            assert_eq!((played, &state, after), (action, &memory, end));
            let mut observed = result.line_search_target.unwrap();
            let trace = observed
                .teacher
                .as_mut()
                .unwrap()
                .inspection
                .take()
                .unwrap();
            assert_eq!(trace.simulations.len(), 128);
            assert!(trace.contenders.len() <= 2);
            for o in trace.contenders {
                assert!(o.visits > 0 && !menu.iter().any(|a| a.action == o.action));
                assert_eq!(o.course, DefenceCourse::Tactical);
            }
            if probe == RaidMenuProbe::Trace {
                assert_eq!(observed, target);
            }
            for (i, n) in observed.source_indices.iter().zip(&observed.visits) {
                assert_eq!(trace.simulations.iter().filter(|(j, _)| j == i).count(), *n);
            }
        }
    }
}

#[test]
fn raid_line_covers_late_replies_without_increasing_teacher_budget() {
    let line = [RaidLineStep::Stock; 480];
    assert!(RaidLineStep::valid_line(&line));
    assert!(!RaidLineStep::valid_line(&[]));
    assert!(!RaidLineStep::valid_line(&[RaidLineStep::Stock; 481]));
    let mut teacher = RaidLineTeacher {
        budget: 96,
        replies: vec![1, 32, 63, 180, 270, 480],
        proposal_weights: None,
        menu_visits: None,
        menu_probe: None,
        negative_limit: None,
    };
    assert!(teacher.validate(&line).is_ok());
    teacher.replies.push(481);
    assert!(teacher.validate(&line).is_err());
    teacher.replies = vec![481];
    assert!(teacher.validate(&line).is_err());
}

#[test]
fn raid_line_teacher_checks_budget_support_and_replies() {
    let request = RaidLineTeacher {
        budget: 96,
        replies: vec![1, 2],
        proposal_weights: None,
        menu_visits: None,
        menu_probe: None,
        negative_limit: None,
    };
    let steps = [RaidLineStep::Stock; 2];
    assert!(request.validate(&steps).is_ok());
    for bad in [
        RaidLineTeacher {
            negative_limit: Some(0),
            ..request.clone()
        },
        RaidLineTeacher {
            menu_probe: Some(RaidMenuProbe::Trace),
            ..request.clone()
        },
        RaidLineTeacher {
            menu_visits: Some(5),
            ..request.clone()
        },
        RaidLineTeacher {
            menu_visits: Some(1),
            proposal_weights: Some(vec![0.; 105]),
            ..request.clone()
        },
        RaidLineTeacher {
            budget: 23,
            ..request.clone()
        },
        RaidLineTeacher {
            budget: 513,
            ..request.clone()
        },
        RaidLineTeacher {
            replies: vec![1, 1],
            ..request.clone()
        },
        RaidLineTeacher {
            replies: vec![3],
            ..request.clone()
        },
        RaidLineTeacher {
            proposal_weights: Some(vec![0.; 104]),
            ..request.clone()
        },
        RaidLineTeacher {
            proposal_weights: Some(vec![f32::NAN; 105]),
            ..request.clone()
        },
    ] {
        assert!(bad.validate(&steps).is_err());
    }
}

#[test]
fn raid_exploration_and_prefix_are_bounded_by_the_fork() {
    let action = SelfPlayAction::Move {
        actor: 2,
        cell: [6, 8],
    };
    let mut edges: Vec<_> = (0..6)
        .map(|i| {
            SelfPlayEdge::new(
                SelfPlayAction::Move {
                    actor: i,
                    cell: [6, 8],
                },
                i as f64,
            )
        })
        .collect();
    edges[0].visits = 1;
    edges.push(SelfPlayEdge::new(SelfPlayAction::Hold, -2.));
    assert_eq!(RaidLineStep::explore(&edges, 1, 0), Some(2));
    assert_eq!(RaidLineStep::explore(&edges, 1, 3), Some(3));
    assert_eq!(RaidLineStep::explore(&edges[..2], 1, 2), None);
    let replay = RaidLineStep::Replay {
        stock: SelfPlayAction::Hold,
        action,
        after: [0; 16],
    };
    assert!(
        RaidLineStep::validate_prefix(&[RaidLineStep::Stock, replay], &[action, action]).is_ok()
    );
    assert!(RaidLineStep::validate_prefix(&[RaidLineStep::Stock], &[action]).is_err());
    assert!(RaidLineStep::validate_prefix(&[], &[action]).is_err());
    assert!(RaidLineStep::validate_prefix(&[replay, replay], &[action, action]).is_err());
    assert!(RaidLineStep::validate_prefix(&[replay], &[action, action]).is_err());
}

#[test]
fn switch_boundary_requires_adjacent_opposite_settlements() {
    for values in [
        vec![true, false],
        vec![false, false, true, false, true],
        vec![true, false, true, true, false, false],
    ] {
        let i = raid_switch_interval(values.len() - 1, |i| Ok(Some(values[i])))
            .unwrap()
            .unwrap();
        assert_ne!(values[i - 1], values[i]);
        assert_eq!(values[i - 1], values[0]);
    }
    assert_eq!(raid_switch_interval(6, |_| Ok(Some(false))).unwrap(), None);
    assert_eq!(
        raid_switch_interval(8, |i| Ok((i != 4).then_some(i < 4))).unwrap(),
        None
    );
    assert!(raid_switch_interval(8, |_| Err("replay".into())).is_err());
}

#[test]
fn raid_gumbel_stage_spends_every_budget_in_equal_elimination_sweeps() {
    for k in 1..=32 {
        for budget in 1..=1024 {
            let mut active = k.min(budget);
            let mut remaining = budget;
            while remaining != 0 {
                let spent = RaidGumbelRoot::stage(remaining, active);
                assert!((1..=remaining).contains(&spent));
                if remaining == budget {
                    assert!(spent >= active);
                }
                if spent < remaining {
                    assert_eq!(spent % active, 0);
                    assert!(active > 2);
                }
                remaining -= spent;
                active = active.div_ceil(2);
            }
        }
    }
}

#[test]
fn raid_gumbel_limits_support_and_chooses_defender_q_even_at_tiny_budgets() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let model = RaidSiegeModel::g2_131226().unwrap();
    let mut history = BTreeMap::new();
    let mut search = raid_search_context(&config, &mut history, &model.value);
    search.value = None;
    for (k, budget) in [
        (1, 3),
        (2, 3),
        (5, 17),
        (32, 1),
        (32, 24),
        (32, 33),
        (32, 1024),
    ] {
        let n = k.min(budget);
        let mut root = SelfPlayNode::default();
        for i in 0..40 {
            let mut edge = SelfPlayEdge::new(
                SelfPlayAction::Move {
                    actor: 2,
                    cell: [25, 26],
                },
                0.,
            );
            edge.prior = 1. / 40.;
            // Higher source indices yield steadily better outcomes for defence.
            edge.transition = Some(SelfPlayTransition::Terminal(-(i as f64) / 40.));
            root.edges.push(edge);
        }
        let mode = RaidGumbelRoot {
            k,
            seed: 1,
            noise: 0.,
        };
        let (chosen, trace) = mode
            .search(&mut root, &board, budget, &mut search, None)
            .unwrap();
        assert_eq!(chosen, n - 1);
        assert!(trace.is_none());
        assert_eq!(root.visits, budget);
        assert!(root.edges[..n].iter().all(|edge| edge.visits > 0));
        assert!(root.edges[n..].iter().all(|edge| edge.visits == 0));
        assert_eq!(
            root.edges.iter().map(|edge| edge.visits).sum::<usize>(),
            budget
        );
        if k == 32 && budget == 1024 {
            let mut counts = root.edges[..n].iter().map(|e| e.visits).collect::<Vec<_>>();
            counts.sort_unstable();
            // The first round spends 6 visits each, then exactly half survive.
            assert_eq!(counts.iter().filter(|&&v| v == 6).count(), 16);
            assert_eq!(counts[30], counts[31]);
        }
    }
}

#[test]
fn raid_gumbel_trace_is_reproducible_and_matches_the_played_command() {
    let (config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    let run = |seed, noise, trace| {
        let mut model = RaidSiegeModel::g2_131226().unwrap();
        assert!(model.lab_gumbel_root.is_none());
        model.set_lab_search_budget(23, None).unwrap();
        model
            .use_lab_gumbel_root(RaidGumbelRoot { k: 7, seed, noise })
            .unwrap();
        let model = std::sync::Arc::new(model);
        let mut native = RaidNativeDefence::new(&config, Some(&model)).unwrap();
        if trace {
            native.capture_root().unwrap();
            native.config.raid_siege.as_mut().unwrap().lab_line_step =
                Some(RaidLineStep::PlanTrace);
        }
        let mut position = board.clone();
        let result = native
            .turn(&mut position, |c, b| b.skip(c))
            .unwrap()
            .unwrap();
        let action = result.action.unwrap();
        let state = (
            action,
            json!(native.memory()),
            raid_position_key(&self_play_position(&position, SelfPlaySide::Attack)),
        );
        let target = result.root.map(|root| {
            assert_eq!(root.puct_choice, action);
            assert!(root.line_plan.is_none());
            let target = root.line_gumbel.unwrap();
            let selected = target["selected_index"].as_u64().unwrap() as usize;
            assert_eq!(target["actions"][selected], json!(action));
            assert_eq!(
                target["inputs"][selected],
                json!(root.line_policy_inputs.unwrap())
            );
            let ids = target["source_indices"].as_array().unwrap();
            assert_eq!(ids.len(), root.candidates.len().min(7));
            assert_eq!(target["budget"], 23);
            let mut total = 0;
            let mut mass = 0.;
            for (j, index) in ids.iter().enumerate() {
                let candidate = &root.candidates[index.as_u64().unwrap() as usize];
                assert_eq!(json!(candidate.action), target["actions"][j]);
                assert_eq!(json!(candidate.visits), target["visits"][j]);
                assert_eq!(json!(candidate.prior), target["priors"][j]);
                assert!(candidate.visits > 0);
                assert!(target["q"][j].as_f64().unwrap().is_finite());
                assert_eq!(target["inputs"][j].as_array().unwrap().len(), 105);
                total += candidate.visits;
                mass += target["target"][j].as_f64().unwrap();
            }
            assert_eq!(total, 23);
            assert!((mass - 1.).abs() < 1e-10);
            target
        });
        (state, target)
    };
    let (state, trace) = run(99, 1., true);
    assert_eq!(state, run(99, 1., false).0);
    assert_eq!(trace, run(99, 1., true).1);
    assert_ne!(
        trace.unwrap()["noise"],
        run(100, 1., true).1.unwrap()["noise"]
    );
    assert_eq!(run(99, 0., true), run(100, 0., true));
}

#[test]
fn raid_gumbel_rejects_bad_settings_and_competing_root_budgets() {
    let mut model = RaidSiegeModel::g2_131226().unwrap();
    model.set_lab_search_budget(1024, None).unwrap();
    let settings = RaidGumbelRoot {
        k: 32,
        seed: 0,
        noise: 1.,
    };
    for (k, noise) in [
        (0, 0.),
        (33, 1.),
        (1, -0.1),
        (1, f64::NAN),
        (1, f64::INFINITY),
    ] {
        assert!(
            model
                .use_lab_gumbel_root(RaidGumbelRoot {
                    k,
                    noise,
                    ..settings
                })
                .is_err()
        );
    }
    let repair = RaidSearchRepair {
        coverage: 1,
        ..Default::default()
    };
    model.use_lab_search_repair(repair).unwrap();
    assert!(model.use_lab_gumbel_root(settings).is_err());
    model
        .use_lab_search_repair(RaidSearchRepair {
            coverage: 0,
            deep_policy: true,
            ..repair
        })
        .unwrap();
    model.use_lab_gumbel_root(settings).unwrap();
    assert!(model.lab_search_repair.unwrap().deep_policy);
    assert!(model.use_lab_search_repair(repair).is_err());
}

#[test]
fn raid_locked_replay_preserves_the_next_searched_root() {
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let defence = std::sync::Arc::new(RaidSiegeModel::g2_131226().unwrap());
    let policy = LabSelfPlayPolicy::from_bytes(
        &serde_json::to_vec(&json!({
            "format": ARCHIVED_ATTACK_POLICY, "training_battles": 1,
            "hidden": [{"weights": vec![0.; ARCHIVED_ATTACK_POLICY_INPUTS], "bias": 0., "output": 1.}],
        }))
        .unwrap(),
    )
    .unwrap();
    let run = |replay_targets_only| {
        let runner = RaidMatch {
            attack_export: RaidAttackOptions {
                replay_targets_only,
                full_attack_trajectory: true,
                archived_budget: Some(64),
                ..Default::default()
            },
            config: &config,
            value: &defence.value,
            policy: &defence.policy,
            budget: 64,
            limit: 4,
            pilots: [
                RaidPilot::ArchivedAttack(&policy),
                RaidPilot::NativeDefence(Some(&defence)),
            ],
            measure_defence: false,
            force_defence: Vec::new(),
            opening_probe: false,
        };
        let mut trajectory = Vec::new();
        let mut trace = Vec::new();
        runner
            .play_resumed(
                RaidGame {
                    board: board.clone(),
                    side: SelfPlaySide::Attack,
                    plies: 0,
                    history: Default::default(),
                    memory: Default::default(),
                },
                RaidResume::default(),
                RaidObservers {
                    attack_trajectory: Some(&mut trajectory),
                    attack_trajectory_plies: Some(&[3]),
                    line_attack_prefix: &[SelfPlayAction::Hold; 2],
                    trace: Some(&mut trace),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(trajectory.len(), 1);
        assert_eq!(trajectory[0].ply, 2);
        assert_eq!(
            trajectory[0].visits.as_ref().unwrap().iter().sum::<usize>(),
            64
        );
        (raid_command_digest(&trace).unwrap(), json!(trajectory))
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn raid_opponent_priors_are_opt_in_and_apply_only_to_the_requested_search() {
    assert!(RaidOpponentMode::parse(Some("unknown")).is_err());
    let json: RaidAttackOptions = serde_json::from_value(json!({"opponent":"both"})).unwrap();
    assert!(json.opponent == RaidOpponentMode::Off);
    let (mut config, board) = lab_fixture(vec![
        troop("raider", true, [28, 25], 40, 3, 5, 2, 0),
        troop("second raider", true, [36, 25], 40, 3, 3, 1, 0),
        troop("guard", false, [25, 25], 28, 4, 4, 2, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let defence = std::sync::Arc::new(RaidSiegeModel::g2_131226().unwrap());
    // A flat prior and a policy strongly favouring Hold probe different
    // responses on exactly the same board. Visit counts can tie for one prior.
    let mut changed = [false; 2];
    for (hold, budget) in [(0., 128), (12., 128), (12., 512)] {
        let mut weights = vec![0.; ARCHIVED_ATTACK_POLICY_INPUTS];
        weights[1] = hold;
        let policy = LabSelfPlayPolicy::from_bytes(
            &serde_json::to_vec(&json!({
                "format": ARCHIVED_ATTACK_POLICY, "training_battles": 1,
                "hidden": [{"weights": weights, "bias": 0., "output": 1.}],
            }))
            .unwrap(),
        )
        .unwrap();
        let run = |mode, probe: Option<RaidMenuProbe>| {
            let runner = RaidMatch {
                attack_export: RaidAttackOptions {
                    opponent: RaidOpponentMode::parse(mode).unwrap(),
                    full_attack_trajectory: true,
                    archived_budget: Some(96),
                    ..Default::default()
                },
                config: &config,
                value: &defence.value,
                policy: &defence.policy,
                budget: 64,
                limit: 2,
                pilots: [
                    RaidPilot::ArchivedAttack(&policy),
                    RaidPilot::NativeDefence(Some(&defence)),
                ],
                measure_defence: false,
                force_defence: Vec::new(),
                opening_probe: false,
            };
            let mut frames = Vec::new();
            let mut trajectory = Vec::new();
            let teacher = RaidLineTeacher {
                budget,
                replies: vec![1],
                proposal_weights: None,
                menu_visits: probe.map(|_| 0),
                menu_probe: probe,
                negative_limit: None,
            };
            runner
                .play_resumed(
                    RaidGame {
                        board: board.clone(),
                        side: SelfPlaySide::Attack,
                        plies: 0,
                        history: Default::default(),
                        memory: Default::default(),
                    },
                    RaidResume::default(),
                    RaidObservers {
                        attack_trajectory: Some(&mut trajectory),
                        defence_line: Some((&[RaidLineStep::PlanTrace], &mut frames)),
                        // Keep the observed defence position fixed even if the attack search changes.
                        line_attack_prefix: &[SelfPlayAction::Hold],
                        line_teacher: Some(&teacher),
                        ..Default::default()
                    },
                )
                .unwrap();
            let attack = trajectory.remove(0).visits.unwrap();
            let teacher = frames.remove(0)["search_target"]["visits"].clone();
            assert_eq!(attack.iter().sum::<usize>(), 96);
            assert_eq!(
                teacher
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| n.as_u64().unwrap())
                    .sum::<u64>(),
                budget as u64
            );
            (attack, teacher)
        };
        let traced = run(None, Some(RaidMenuProbe::Trace));
        let actor = run(None, Some(RaidMenuProbe::ActorReplies));
        assert_eq!(actor.0, traced.0);
        assert_eq!(actor.1, run(Some("defence"), Some(RaidMenuProbe::Trace)).1);
        let run = |mode| run(mode, None);
        let off = run(None);
        assert_eq!(off, run(Some("off")));
        let attack = run(Some("attack"));
        let defending = run(Some("defence"));
        assert_eq!(off.0, defending.0);
        assert_eq!(off.1, attack.1);
        changed[0] |= off.0 != attack.0;
        changed[1] |= off.1 != defending.1;
        assert_eq!(run(Some("both")), (attack.0, defending.1));
    }
    assert_eq!(changed, [true, true]);
}

#[test]
fn lab_sa1000_lands_in_range_of_the_rotated_building_when_possible() {
    let mut store = building("store", [44, 44], 1, 3);
    store.direction = "ne".into();
    let (_, mut board) = lab_fixture(vec![store]);
    // The west edge is x=43. A landing at x=41 is three from the centre
    // but only two from the target. Previous battles keep the closest cell.
    let best = |board: &Battle, id, cells: &[i32]| {
        cells
            .iter()
            .copied()
            .min_by_key(|&x| board.raid_landing_key(id, 6, &board.units[0], [x, 44]))
            .unwrap()
    };
    board.artillery_blind = true;
    let cells = [41, 36, 40, 42];
    assert_eq!(best(&board, ARTILLERY, &cells), 40);
    assert_eq!(best(&board, ARTILLERY, &[41, 42]), 41);
    assert_eq!(best(&board, ARTILLERY, &[36, 35]), 36);
    assert_eq!(best(&board, 2001, &cells), 42);
    board.artillery_blind = false;
    assert_eq!(best(&board, ARTILLERY, &cells), 42);
}

#[test]
fn lab_sa1000_blind_zone_matches_siege_value_and_cover_features() {
    let mut store = building("store", [44, 44], 1, 1);
    store.hp = 5;
    let (mut config, mut board) = lab_fixture(vec![
        artillery(true, [42, 44]),
        troop("guard", false, [42, 46], 5, 1, 1, 1, 0),
        raid_headquarters(),
        store,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(50);
    for (x, blind, legal) in [(42, true, false), (41, true, true), (42, false, true)] {
        board.units[0].x = f64::from(x);
        board.units[0].artillery_blind = blind;
        let pos = SelfPlayPolicyPosition::new(&board, SelfPlaySide::Attack);
        let edge = SelfPlayAction::Move {
            actor: 0,
            cell: [x, 44],
        };
        let features = ArchivedAttackContext::new(&pos).features(&pos, edge);
        assert_eq!(features[ENTITY_POLICY_INPUTS + 10] > 0., legal);
        assert_eq!(pvp_withdrawal_features(&board)[3] > 0., legal);
        assert_eq!(raid_building_shot(&config, &board, 3).is_some(), legal);
        assert_eq!(
            raid_immediate_payable_stars(&config, &board).unwrap(),
            u32::from(legal)
        );
        assert_eq!(
            raid_volley_at(&board, &[0], &board.units[1], [44, 44]) > 0,
            legal
        );
    }
}

#[test]
fn lab_sa1000_must_back_out_of_blind_zone_before_counterfire() {
    let (config, board) = lab_fixture(vec![
        artillery(false, [42, 44]),
        troop("raider", true, [44, 44], 4, 1, 1, 1, 0),
        raid_headquarters(),
    ]);
    let raider = &board.units[1];
    assert_eq!(raid_volley_reply_risk(&board), 0);
    assert_eq!(
        sustained_fire_incoming(&config, &board, raider, &[], 1),
        (0, 0)
    );
    assert_eq!(
        sustained_fire_incoming(&config, &board, raider, &[], 2),
        (0, 5)
    );
    let mut relations = Vec::new();
    raid_outcome_relations(
        &board,
        &board,
        SelfPlayAction::Move {
            actor: 1,
            cell: raider.cell(),
        },
        &mut relations,
    );
    let offset = RAID_RELATION_SLOTS * RAID_RELATION_FIELDS;
    assert_eq!(&relations[offset + 20..offset + 22], &[0., 0.]);
}

#[test]
fn lab_st105_piercing_can_secure_a_star_from_two_buildings_in_one_volley() {
    let mut tank = troop("tank", true, [42, 44], 6, 5, 2, 1, 0);
    tank.id = TANK;
    let mut store = building("store", [44, 44], 1, 1);
    store.hp = 5;
    let mut factory = building("factory", [45, 44], 1, 1);
    factory.hp = 3;
    let (mut config, mut board) = lab_fixture(vec![tank, store, factory, raid_headquarters()]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    board.pvp.as_mut().unwrap().destruction_percent = Some(60);
    let shot = SelfPlayAction::Shot {
        actor: 0,
        target: 1,
    };
    assert_eq!(raid_building_shot(&config, &board, 2), Some(shot));
    assert_eq!(raid_immediate_payable_stars(&config, &board).unwrap(), 1);
    let mut after = board.clone();
    self_play_apply(&config, &mut after, SelfPlaySide::Attack, shot).unwrap();
    assert_eq!(after.pvp_score().unwrap().stars, 1);
    board.vehicle_skills = false;
    assert!(raid_building_shot(&config, &board, 2).is_none());
    assert_eq!(raid_immediate_payable_stars(&config, &board).unwrap(), 0);
}

#[test]
fn lab_st105_supporting_rays_remove_one_counter_from_policy_and_prior() {
    for own in [true, false] {
        let side = if own {
            SelfPlaySide::Attack
        } else {
            SelfPlaySide::Defence
        };
        let mut first = troop("tank1", own, [42, 44], 10, 5, 3, 1, 0);
        first.id = TANK;
        let mut second = first.clone();
        second.uid = "tank2".into();
        second.x -= 1.;
        let (mut config, mut board) = lab_fixture(vec![
            troop("leader", own, [42, 43], 8, 2, 3, 1, 0),
            first,
            second,
            troop("screen", !own, [44, 44], 2, 2, 4, 1, 0),
            troop("gun", !own, [45, 44], 5, 3, 4, 1, 0),
            raid_headquarters(),
        ]);
        config.lab_objective = Some(LabObjective::Pvp);
        config.lab_rollout = true;
        config.lab_split_turns = true;
        let action = SelfPlayAction::Shot {
            actor: 0,
            target: 3,
        };
        let prior = |b: &Battle| {
            self_play_action_candidates(&config, b, side, false)
                .into_iter()
                .find(|e| e.action == action)
                .unwrap()
                .prior
        };
        let pos = SelfPlayPolicyPosition::new(&board, side);
        assert_eq!(pos.piercing_losses(action), vec![(4, 5)]);
        let features = SelfPlayEntityContext::new(&pos).features(&pos, action);
        assert_eq!(features[17], 0.);
        if !own {
            assert_eq!(history_afterstate::local_inputs(&board, action)[41], 0.);
            assert_eq!(raid_volley_reply_risk(&board), 7);
            assert!(raid_reply_cost(&config, &board, &board) > 2.);
        }
        assert_eq!(
            features[SELF_PLAY_POLICY_INPUTS + ENTITY_SLOTS * ENTITY_FIELDS],
            0.
        );
        let mut after = board.clone();
        self_play_apply(&config, &mut after, side, action).unwrap();
        assert!(after.units[4].hp <= 0);
        let hit_both = prior(&board);
        board.vehicle_skills = false;
        assert!(prior(&board) < hit_both);
        assert!(SelfPlayPolicyPosition::new(&board, side).features(action)[17] > 0.);
    }
}

#[test]
fn lab_st105_can_finish_the_last_headquarters_through_a_live_guard() {
    let mut tank = troop("tank", true, [42, 44], 6, 5, 2, 1, 0);
    tank.id = TANK;
    let mut hq = building("headquarters", [45, 44], 1, 1);
    hq.hp = 3;
    hq.id = 1000;
    let (mut config, mut board) = lab_fixture(vec![
        tank,
        troop("screen", false, [44, 44], 9, 1, 1, 1, 0),
        hq,
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    for enabled in [true, false] {
        board.vehicle_skills = enabled;
        let mut fuel = 50;
        assert_eq!(
            hq_can_fall(&config, &board, 2, 1, &mut fuel).unwrap(),
            enabled
        );
        assert_eq!(
            raid_immediate_payable_stars(&config, &board).unwrap(),
            if enabled { 3 } else { 0 }
        );
        assert_eq!(
            raid_immediate_payable_stars_for(&config, &board, |u| u.id != 1000).unwrap(),
            0
        );
        let reply = self_play_attack_reply(&config, &board, false).unwrap();
        assert_eq!(reply.attacker_wins, enabled);
        let pos = SelfPlayPolicyPosition::new(&board, SelfPlaySide::Attack);
        let pressure =
            ReplyPolicyContext::new(&config, &pos, false).pressure(&board, SelfPlaySide::Attack);
        assert_eq!(pressure[4], f32::from(enabled));
    }
}

#[test]
fn attack_contest_keeps_four_distinct_plans_and_respects_cash_out() {
    let (_, board) = lab_fixture(vec![
        raid_armour("lead", true, [48, 48], 12, 5),
        raid_armour("wing", true, [48, 47], 12, 5),
        raid_headquarters(),
        building("barracks", [50 + OFFSET, 45 + OFFSET], 2, 2),
        raid_armour("guard", false, [46, 46], 12, 5),
    ]);
    let mut edges = vec![
        SelfPlayEdge::new(
            SelfPlayAction::Shot {
                actor: 0,
                target: 2,
            },
            0.,
        ),
        SelfPlayEdge::new(
            SelfPlayAction::Shot {
                actor: 1,
                target: 2,
            },
            1.,
        ),
        SelfPlayEdge::new(
            SelfPlayAction::Shot {
                actor: 0,
                target: 3,
            },
            0.,
        ),
        SelfPlayEdge::new(
            SelfPlayAction::Shot {
                actor: 0,
                target: 4,
            },
            2.,
        ),
        SelfPlayEdge::new(
            SelfPlayAction::Move {
                actor: 1,
                cell: [63, 64],
            },
            0.,
        ),
    ];
    let mut ids = raid_contest_candidates(&board, &edges).unwrap();
    assert_eq!(ids[0], 3);
    ids.sort_unstable();
    assert_eq!(ids, [1, 2, 3, 4]);
    assert!(raid_contest_candidates(&board, &edges[..4]).is_none());
    edges.push(SelfPlayEdge::new(SelfPlayAction::Finish, 0.));
    assert!(raid_contest_candidates(&board, &edges).is_none());
}

#[test]
fn attack_contest_spends_exact_budget_and_balances_history() {
    let (config, board) = hyena_raid();
    let dir = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("training/matchups");
    let value = LabSelfPlayValue::load(&dir.join("value.json")).unwrap();
    let side = SelfPlaySide::Attack;
    let history = BTreeMap::from([(self_play_position(&board, side), 1)]);
    let mut game = RaidGame {
        board,
        side,
        plies: 0,
        history: history.clone(),
        memory: Default::default(),
    };
    let mut root = SelfPlayNode {
        defer_leaf_moves: true,
        ..Default::default()
    };
    root.expand(&config, &game.board, side);
    let menu: Vec<_> = root.edges.iter().map(|e| e.action).collect();
    let mut report = RaidContestReport::default();
    let choice = raid_contest_search(
        &config,
        &mut game,
        &mut root,
        (&value, None),
        RaidAttackContest::Opening,
        &mut report,
    )
    .unwrap();
    assert_eq!(root.visits, 32);
    assert_eq!(history, game.history);
    assert_eq!(
        menu,
        root.edges.iter().map(|e| e.action).collect::<Vec<_>>()
    );
    assert_eq!(report.decisions, 1);
    assert_eq!(choice, report.opening[0].id);
    assert_eq!(
        report.opening.iter().map(|e| e.visits).collect::<Vec<_>>(),
        [12, 12, 4, 4]
    );
    for e in report.opening {
        assert_eq!(e.reply_visits, if e.terminal { 0 } else { e.visits - 1 });
    }
}

#[test]
fn shared_raid_features_match_separate_inputs_bitwise() {
    let (_, mut b) = hyena_raid();
    let encoder: Vec<_> = (0..VALUE_EMBEDDING_WIDTH)
        .map(|i| ValueUnitNeuron {
            bias: (i as f64 - 7.) / 8.,
            weights: std::array::from_fn(|j| if i == j { 1. } else { 0.003 * (1 + j) as f64 }),
        })
        .collect();
    for step in 0..24 {
        let u = &mut b.units[0];
        u.x = 35. + f64::from(OFFSET + step % 5);
        u.y = 42. + f64::from(OFFSET + step % 7);
        u.artillery_blind = step % 2 == 0;
        u.ability = [7, 10, 11][step as usize % 3];
        u.attack = step % 4;
        u.speed = step % 6;
        b.units[1].hp = step % 3;
        let last = b.units.len() - 1;
        b.units[last].damaged = step % 5 == 1;
        b.units[2].w = 3;
        b.units[2].h = 2;
        b.units[2].kind = "building".into();
        b.units[2].appropriate = true;
        for side in [SelfPlaySide::Attack, SelfPlaySide::Defence] {
            let original: Vec<_> = self_play_value_features(&b, side)
                .into_iter()
                .chain(self_play_contact_features(&b, side))
                .chain(self_play_value_pool(&b, side, &encoder))
                .map(f64::to_bits)
                .collect();
            let joint: Vec<_> = self_play_joint_value_inputs(&b, side, &encoder)
                .into_iter()
                .map(f64::to_bits)
                .collect();
            assert_eq!(original, joint, "step {step}");
        }
    }
}

#[test]
fn lab_replaces_terrain_and_search_storage_between_raid_requests() {
    let (mut config, board) = hyena_raid();
    let name = &board.mission;
    let mut mission = (*config.missions[name]).clone();
    install_raid_mission(&mut config, name, mission.clone());
    let first = config.clone();
    let before = board.collisions(&first);
    mission.map_data.push([32, 32, 7000]);
    install_raid_mission(&mut config, name, mission);
    let terrain = config.lab_terrain.get().unwrap();
    assert!(std::ptr::eq(&*terrain.mission, &*config.missions[name]));
    assert!(!std::sync::Arc::ptr_eq(
        first.lab_boards.as_ref().unwrap(),
        config.lab_boards.as_ref().unwrap()
    ));
    let mut plain = config.clone();
    plain.lab_rollout = false;
    assert_ne!(before[idx(32, 32)], board.collisions(&config)[idx(32, 32)]);
    assert!(board.collisions(&config) == board.collisions(&plain));
    assert!(board.collisions(&first) == before);
}

#[test]
fn lab_search_board_reuses_only_discarded_storage_and_resets_maneuvers() {
    let (mut config, board) = hyena_raid();
    let mission = (*config.missions[&board.mission]).clone();
    install_raid_mission(&mut config, &board.mission, mission);
    let mut child = SearchBoard::copy(&config, &board);
    let first = child.units[0].uid.as_ptr();
    assert!(child.player_attack(&config, 1, 2).unwrap());
    assert_eq!(child.maneuvers_remaining(), 2);
    let sibling = SearchBoard::copy(&config, &board);
    assert_ne!(sibling.units[0].uid.as_ptr(), first);
    assert_eq!(sibling.maneuvers_remaining(), 0);
    drop(child);
    let mut next = SearchBoard::copy(&config, &board);
    assert_eq!(next.units[0].uid.as_ptr(), first);
    assert_eq!(next.maneuvers_remaining(), 0);
    assert_eq!(
        serde_json::to_value(&*next).unwrap(),
        serde_json::to_value(&board).unwrap()
    );
    next.units.truncate(1);
    next.units[0].hp = 0;
    drop(next);
    let restored = SearchBoard::copy(&config, &board);
    assert_eq!(
        serde_json::to_value(&*restored).unwrap(),
        serde_json::to_value(&*sibling).unwrap()
    );
}
#[test]
fn lab_cached_movement_map_rewinds_overlaps_and_branch_changes() {
    use crate::battle::occupancy::MovementMap;
    let (mut c, mut b) = lab_fixture(vec![
        troop("first", true, [31, 32], 8, 2, 4, 3, 0),
        troop("second", false, [31, 32], 9, 2, 4, 3, 0),
        building("footprint", [51, 52], 2, 3),
        building("overlap", [52, 52], 2, 2),
    ]);
    b.units[1].heavy = true;
    let m = c.missions.get_mut(crate::online::RAID).unwrap();
    m.obstacles.push(
        serde_json::from_value(json!({
            "uid":"static","id":1001,"x":16,"y":16
        }))
        .unwrap(),
    );
    m.map_data.push([32, 32, 7000]);
    m.locked = vec![json!([]); 17];
    m.locked[16] = json!([16, 19]);
    let mut plain = c.clone();
    plain.lab_rollout = false;
    c.lab_rollout = true;
    c.lab_boards = Some(Default::default());
    let check = |board: &Battle| {
        let first = board.movement_map(&c);
        assert!(matches!(first, MovementMap::Cached(_)));
        assert_eq!(&first[..], board.collisions(&plain));
        // A recursive user cannot overwrite a map still in use.
        let mut nested = board.clone();
        nested.units[0].x += 4.;
        let other = nested.movement_map(&c);
        assert!(matches!(other, MovementMap::Full(_)));
        assert_eq!(&other[..], nested.collisions(&plain));
        assert_eq!(&first[..], board.collisions(&plain));
    };
    let original = b.clone();
    check(&b);
    b.units[0].pending = true;
    check(&b);
    b.units[1].hp = 0;
    b.units[2].direction = "ne".into();
    check(&b);
    b.units[2].damaged = true;
    check(&b);
    b.units.truncate(2);
    check(&b);
    b.units
        .push(troop("raised", false, [32, 33], 4, 1, 1, 0, 0));
    check(&b);
    check(&original);
    let mut unpooled = c.clone();
    unpooled.lab_boards = None;
    assert!(matches!(b.movement_map(&unpooled), MovementMap::Full(_)));
    b.units[0].pending = false;
    for step in 0..96 {
        b.units[0].x = f64::from(30 + step % 6);
        b.units[0].y = f64::from(30 + (step / 6) % 5);
        b.units[1].hp = step % 2;
        b.units[2].heavy = step % 3 == 0;
        check(&b);
    }
    let mut other = c.clone();
    other
        .missions
        .get_mut(crate::online::RAID)
        .unwrap()
        .map_data
        .clear();
    let map = original.movement_map(&other);
    assert!(matches!(map, MovementMap::Full(_)));
    assert_eq!(&map[..], original.collisions(&other));
}

// The oracle deliberately avoids SearchBoard, the new edge cache and any undo code.
fn audit_paid_clone(
    c: &Config,
    before: &Battle,
    side: SelfPlaySide,
    action: SelfPlayAction,
) -> Battle {
    let mut b = before.clone();
    if side == SelfPlaySide::Attack {
        assert!(self_play_attacker_command(c, &mut b, action).unwrap());
        while b.maneuvering().is_some() {
            let count = b.maneuvers_remaining();
            let energy = b.energy;
            let step = self_play_choose_maneuver(c, &b, None).unwrap();
            assert!(self_play_attacker_command(c, &mut b, step).unwrap());
            assert!(b.maneuvers_remaining() < count);
            assert_eq!(b.energy, energy);
        }
    } else {
        let (decision, support) = self_play_defence_plan(c, &b, action).unwrap();
        b.queue_garrison_action(decision, support);
        b.execute(c).unwrap();
    }
    LabObjective::Pvp.finish(&mut b).unwrap();
    b
}

fn audit_board(c: &Config, got: &Battle, expected: &Battle, side: SelfPlaySide) {
    // Includes non-serialized visuals, reinforcement definitions and defence report.
    assert_eq!(format!("{got:?}"), format!("{expected:?}"));
    assert_eq!(got.pvp_score(), expected.pvp_score());
    assert_eq!(
        self_play_position(got, side),
        self_play_position(expected, side)
    );
    // Switch off terrain caching ONLY for independent collision reconstruction.
    // The full non-rollout simulator has different maneuver rules.
    let mut plain = c.clone();
    plain.lab_rollout = false;
    for ignored in std::iter::once(None).chain(expected.units.iter().map(|u| Some(u.uid.as_str())))
    {
        let reference = expected.collisions_ignoring(&plain, ignored);
        let actual = got.collisions_ignoring(c, ignored);
        assert!(
            actual == reference,
            "bad collision layer, ignore={ignored:?}"
        );
    }
    if expected.result.is_none() {
        let commands = |b: &Battle| {
            self_play_candidates(c, b, side)
                .into_iter()
                .map(|e| (e.action, e.prior.to_bits()))
                .collect::<Vec<_>>()
        };
        assert_eq!(commands(got), commands(expected));
    }
}

fn audit_edge(c: &Config, parent: &Battle, side: SelfPlaySide, action: SelfPlayAction) -> Battle {
    let frozen = parent.clone();
    let mut expected = audit_paid_clone(c, &frozen, side, action);
    let next = side.other();
    let key = self_play_position(&expected, next);
    let terminal = self_play_search_terminal(c, &expected);
    expected.visuals.clear();
    expected.log.clear();
    let mut root = SelfPlayNode {
        edges: vec![SelfPlayEdge::new(action, 0.)],
        ..Default::default()
    };
    for count in [0_u8, 2, u8::MAX, 1, 0] {
        let frozen_history = if count == 0 {
            BTreeMap::new()
        } else {
            BTreeMap::from([(key.clone(), count)])
        };
        let mut history = frozen_history.clone();
        let recorded = BTreeMap::from([(raid_position_key(&key), 1_u8)]);
        let mut context = SelfPlaySearch {
            config: c,
            history: &mut history,
            recorded_history: Some(&recorded),
            value: None,
            reply_policy: None,
            verify_replies: false,
            solve_terminal: false,
            gumbel_interior: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
        };
        let value = root.visit(0, parent, side, 1, &mut context).unwrap();
        assert_eq!(history, frozen_history);
        audit_board(c, parent, &frozen, side);
        match (&root.edges[0].transition, terminal) {
            (Some(SelfPlayTransition::Terminal(v)), Some(score)) => {
                assert_eq!(v.to_bits(), score.to_bits());
                assert_eq!(value.to_bits(), score.to_bits());
            }
            (Some(SelfPlayTransition::Position(child)), None) => {
                assert_eq!(child.key, key);
                audit_board(c, &child.battle, &expected, next);
                let reference = if count > 0 {
                    self_play_repetition_reward(c, &expected, next, None)
                } else {
                    self_play_estimate(c, &expected, next, None)
                };
                assert_eq!(value.to_bits(), reference.to_bits());
            }
            _ => panic!("wrong transition for {action:?}"),
        }
    }
    expected
}

#[test]
fn lab_differential_paid_turns_and_unit_growth() {
    use SelfPlaySide::{Attack, Defence};
    let (mut c, origin) = hyena_raid();
    c.lab_boards = Some(Default::default());
    let shot = SelfPlayAction::Shot {
        actor: 1,
        target: 2,
    };
    let after = audit_edge(&c, &origin, Attack, shot);
    assert_eq!(after.energy, origin.energy + 1);
    assert_eq!(after.maneuvers_remaining(), 0);
    for i in [0, 1] {
        assert_ne!(after.units[i].cell(), origin.units[i].cell());
    }
    audit_edge(&c, &origin, Attack, SelfPlayAction::Hold);
    audit_edge(&c, &after, Defence, SelfPlayAction::Hold);
    let mut infected = troop("source", true, [40, 40], 9, 2, 1, 1, 0);
    infected.id = crate::online::ZOMBIE;
    let (mut c, initial) = lab_fixture(vec![
        infected,
        troop("victim", false, [41, 40], 20, 1, 1, 2, 0),
        troop("guard", false, [44, 40], 10, 2, 5, 2, 0),
        raid_headquarters(),
    ]);
    c.lab_rollout = true;
    c.lab_split_turns = true;
    c.lab_objective = Some(LabObjective::Pvp);
    c.lab_boards = Some(Default::default());
    let infect = SelfPlayAction::Shot {
        actor: 0,
        target: 1,
    };
    let grown = audit_edge(&c, &initial, Attack, infect);
    assert_eq!(grown.units.len(), initial.units.len() + 1);
    assert_eq!(grown.units.last().unwrap().uid, "infected_victim");
    assert!(grown.units[1].hp <= 0);
    audit_edge(&c, &initial, Attack, SelfPlayAction::Hold);
    let reply = SelfPlayAction::Shot {
        actor: 2,
        target: grown.units.len() - 1,
    };
    audit_edge(&c, &grown, Defence, reply);
    audit_edge(&c, &initial, Attack, infect);
}
