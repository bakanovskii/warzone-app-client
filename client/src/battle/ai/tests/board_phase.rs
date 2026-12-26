#[test]
fn phase_teacher_preserves_legacy_wire_and_accounts_for_paid_commands() {
    let (config, mut b) = hyena_raid();
    let side = SelfPlaySide::Attack;
    let edges = self_play_candidates(&config, &b, side);
    let input = board_teacher_input(&config, &b, side, edges.iter().map(|e| e.action));
    let before = serde_json::to_value(&input).unwrap();
    let row = phase_teacher_input(&config, &b, side, &input).unwrap();
    assert_eq!(row.phase, "regular");
    assert_eq!(row.active, 0);
    assert!(row.queue.is_empty());
    assert_eq!(row.energy, 0);
    assert!(row.cost.iter().all(|&cost| cost == 1));
    let payload = serde_json::to_value(&row).unwrap();
    assert_eq!(payload["schema"], "raid-attack-phase-v1");
    assert_eq!(payload["side"], "attack");
    assert_eq!(before.as_object().unwrap().len(), 5);
    for (name, value) in before.as_object().unwrap() {
        assert_eq!(&payload[name.as_str()], value);
    }
    let guard = SelfPlaySide::Defence;
    let input = board_teacher_input(&config, &b, guard, [SelfPlayAction::Hold]);
    let row = phase_teacher_input(&config, &b, guard, &input).unwrap();
    assert_eq!(row.cost, [0]);
    assert!(phase_teacher_input(&config, &b, side, &input).is_err());
    let hq = b.index("headquarters").unwrap();
    b.units[hq].hp = 0;
    b.units[hq].damaged = true;
    b.pvp.as_mut().unwrap().headquarters_destroyed = true;
    let input = board_teacher_input(
        &config,
        &b,
        side,
        [SelfPlayAction::Hold, SelfPlayAction::Finish],
    );
    let row = phase_teacher_input(&config, &b, side, &input).unwrap();
    assert_eq!(row.cost, [1, 0]);
    b.pvp.as_mut().unwrap().finish_hint_acknowledged = false;
    assert!(phase_teacher_input(&config, &b, side, &input).is_err());
}

#[test]
fn phase_teacher_tracks_real_free_commands_and_active_shooter() {
    let (config, mut b) = hyena_raid();
    let side = SelfPlaySide::Attack;
    assert!(b.player_attack(&config, 1, 2).unwrap());
    for (active, queue) in [(2, vec![1]), (1, vec![])] {
        let edges = self_play_candidates(&config, &b, side);
        let x = board_teacher_input(&config, &b, side, edges.iter().map(|e| e.action));
        let row = phase_teacher_input(&config, &b, side, &x).unwrap();
        assert_eq!(row.phase, "maneuver");
        assert_eq!((row.active, row.queue), (active, queue));
        assert_eq!(row.energy, 1);
        assert_eq!(row.mechanics[active - 1], [0, 2, 1, 0]);
        assert_eq!(row.cost, vec![0; edges.len()]);
        assert!(x.actions.len() > 1);
        assert_eq!(x.actions[0], [0, 0, 0, -1, -1]);
        assert!(
            x.actions[1..]
                .iter()
                .all(|a| a[0] == 2 && a[1] as usize == active)
        );
        let [x0, y0] = b.units[active - 1].cell();
        for x in x0 - 3..=x0 + 3 {
            for y in y0 - 3..=y0 + 3 {
                let mut probe = b.clone();
                let accepted = probe
                    .player_move(&config, active - 1, [x - OFFSET, y - OFFSET])
                    .unwrap();
                assert_eq!(
                    edges.iter().any(|e| e.action
                        == SelfPlayAction::Move {
                            actor: active - 1,
                            cell: [x, y]
                        }),
                    accepted,
                    "slot={active} cell={x},{y}"
                );
                assert_eq!(probe.energy, b.energy);
            }
        }
        let mut probe = b.clone();
        assert!(!probe.player_attack(&config, active - 1, 3).unwrap());
        let attack = board_teacher_input(
            &config,
            &b,
            side,
            [SelfPlayAction::Shot {
                actor: 0,
                target: 3,
            }],
        );
        assert!(phase_teacher_input(&config, &b, side, &attack).is_err());
        let guard = SelfPlaySide::Defence;
        let empty = board_teacher_input(&config, &b, guard, []);
        assert!(phase_teacher_input(&config, &b, guard, &empty).is_err());
        let mut stale = b.clone();
        stale
            .maneuver_queue
            .push_back(stale.units[active - 1].uid.clone());
        assert!(phase_teacher_input(&config, &stale, side, &x).is_err());
        assert!(b.skip(&config).unwrap());
    }
    assert_eq!(b.energy, 1);
    let empty = board_teacher_input(&config, &b, side, []);
    let row = phase_teacher_input(&config, &b, side, &empty).unwrap();
    assert!(row.cost.is_empty());
    assert_eq!(row.phase, "regular");
}

#[test]
fn phase_teacher_negotiation_is_explicit() {
    for (greeting, expected) in [
        ("ready\n", Some(BoardTeacherProtocol::Legacy)),
        (
            "ready raid-attack-phase-v1\n",
            Some(BoardTeacherProtocol::Phase),
        ),
        (
            "ready raid-attack-phase-v1 attack-value\n",
            Some(BoardTeacherProtocol::AttackValue),
        ),
        ("ready raid-attack-phase-v2 attack-value\n", None),
        ("ready raid-attack-phase-v2\n", None),
    ] {
        let mut worker = BoardTeacherWorker {
            protocol: BoardTeacherProtocol::Legacy,
            process: None,
            input: Box::new(std::io::sink()),
            output: std::io::BufReader::new(Box::new(greeting.as_bytes())),
        };
        assert_eq!(worker.ready().ok().map(|_| worker.protocol), expected);
    }
}

#[test]
fn phase_teacher_matches_charge_and_paid_move_costs_with_engine() {
    let (mut config, b) = lab_fixture(vec![
        troop("runner", true, [24, 25], 9, 4, 1, 3, 10),
        troop("guard", false, [27, 25], 9, 2, 2, 1, 0),
        troop("gun", true, [24, 26], 9, 2, 4, 1, 0),
        raid_headquarters(),
    ]);
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    let side = SelfPlaySide::Attack;
    let edges = self_play_candidates(&config, &b, side);
    let input = board_teacher_input(&config, &b, side, edges.iter().map(|e| e.action));
    let row = phase_teacher_input(&config, &b, side, &input).unwrap();
    for kind in [0, 2, 3, 4] {
        assert!(input.actions.iter().any(|a| a[0] == kind));
    }
    for (edge, cost) in edges.iter().zip(row.cost) {
        let mut probe = b.clone();
        assert!(self_play_attacker_command(&config, &mut probe, edge.action).unwrap());
        assert_eq!(probe.energy - b.energy, i32::from(cost));
    }
}

#[test]
fn phase_teacher_value_uses_the_menu_without_changing_the_search_policy() {
    use std::io::{BufReader, Cursor, Write};
    use std::sync::{Arc, Mutex};
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let (mut c, b) = hyena_raid();
    c.lab_pvp_evaluation = RaidEvaluationTerms::ExpectedStars;
    let a = SelfPlaySide::Attack;
    let mut edges = self_play_candidates(&c, &b, a);
    let menu = board_teacher_input(&c, &b, a, edges.iter().map(|e| e.action));
    assert!(edges.len() > 2);
    let prior = |edges: &[SelfPlayEdge]| edges.iter().map(|e| e.prior).collect::<Vec<_>>();
    let original = prior(&edges);
    let capture = Capture::default();
    let mut model: LabSelfPlayValue = serde_json::from_value(serde_json::json!({
        "format":"warzone-self-play-value-v5","training_battles":1,
        "hidden":[],"output_bias":[0.,0.,0.],"board_teacher_value_only":true
    }))
    .unwrap();
    let replies = concat!(
        "{\"stars\":[0,1,0,0],\"priors\":[]}\n",
        "{\"stars\":[0,0,0,1],\"priors\":[]}\n",
        "{\"stars\":[0,0,0,1],\"priors\":[1]}\n",
    );
    model.teacher_worker = Some(Mutex::new(BoardTeacherWorker {
        protocol: BoardTeacherProtocol::AttackValue,
        process: None,
        input: Box::new(capture.clone()),
        output: BufReader::new(Box::new(Cursor::new(replies.as_bytes()))),
    }));
    assert!(board_teacher_evaluate(&c, &b, a, &mut edges, Some(&model), true).is_err());
    assert_eq!(
        self_play_board_teacher(&c, &b, SelfPlaySide::Defence, &mut [], Some(&model)).unwrap(),
        None
    );
    assert!(capture.0.lock().unwrap().is_empty());
    assert_eq!(
        self_play_board_teacher(&c, &b, a, &mut edges, Some(&model)).unwrap(),
        Some(-1. / 3.)
    );
    assert_eq!(prior(&edges), original);
    // A depth-limited call has no edges yet. It still needs the same input.
    assert_eq!(
        self_play_board_teacher(&c, &b, a, &mut [], Some(&model)).unwrap(),
        Some(1.)
    );
    let bytes = capture.0.lock().unwrap().clone();
    let rows = serde_json::Deserializer::from_slice(&bytes)
        .into_iter::<serde_json::Value>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], rows[1]);
    assert_eq!(rows[0]["actions"], serde_json::json!(menu.actions));
    assert!(self_play_board_teacher(&c, &b, a, &mut edges, Some(&model)).is_err());
    assert_eq!(prior(&edges), original);
}
