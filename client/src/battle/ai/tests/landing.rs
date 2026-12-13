fn sniper_landing(dense: bool) -> (Config, Battle) {
    let mut units = Vec::new();
    for n in 0..5 {
        let p = if dense || n == 0 {
            [24, 20 + n]
        } else {
            [40, 20 + n]
        };
        let mut defender = troop(&format!("guard-{n}"), false, p, 2, 2, 5, 2, 11);
        defender.id = 2017;
        units.push(defender);
    }
    for n in 0..10 {
        let p = [19 + n / 5, 20 + n % 5];
        let mut raider = troop(&format!("raider-{n}"), true, p, 2, 2, 5, 2, 11);
        raider.id = 2017;
        raider.profile = Some(format!("army-{n}"));
        units.push(raider);
    }
    let mut hq = building("hq", [43, 30], 2, 2);
    hq.id = 1000;
    units.push(hq);
    let (config, mut battle) = fixture(units);
    battle.phase = "placement".into();
    battle.start(&config).unwrap();
    (config, battle)
}

#[test]
fn outnumbered_snipers_return_fire_on_the_opening_turn_after_a_reload() {
    let (config, battle) = sniper_landing(true);
    let mut battle: Battle = serde_json::from_slice(&serde_json::to_vec(&battle).unwrap()).unwrap();
    assert_eq!(battle.energy, 0);
    let mut first_reply = battle.clone();
    first_reply.energy = 1;
    let map = first_reply.collisions(&config);
    let mut planner = Planner::new(&first_reply, &map, first_reply.own());
    assert!(matches!(
        planner.choose(),
        Some(Decision {
            reason: DecisionReason::CounterLandingVolley,
            ..
        })
    ));
    assert!(battle.skip(&config).unwrap());
    assert_eq!(battle.units[5..15].iter().filter(|u| u.hp <= 0).count(), 1);
    assert_eq!(
        battle
            .visuals
            .iter()
            .filter(|v| matches!(v, VisualEvent::Attack { .. }))
            .count(),
        5
    );
    assert_eq!(battle.energy, 1);
}

#[test]
fn opening_response_accounts_for_the_first_attacker_volley() {
    let (config, mut battle) = sniper_landing(true);
    assert!(battle.player_attack(&config, 5, 0).unwrap());
    assert!(battle.units[0].hp <= 0);
    assert_eq!(battle.units[5..15].iter().filter(|u| u.hp <= 0).count(), 1);
    assert_eq!(battle.energy, 1);
}

#[test]
fn landing_override_leaves_an_isolated_defender_and_later_turns_to_regular_tactics() {
    for (dense, energy) in [(false, 1), (true, 2)] {
        let (config, mut battle) = sniper_landing(dense);
        battle.energy = energy;
        let map = battle.collisions(&config);
        let planner = Planner::new(&battle, &map, battle.own());
        assert!(
            planner
                .counter_landing_volley(&planner.attack_options(true))
                .is_none()
        );
    }
}
