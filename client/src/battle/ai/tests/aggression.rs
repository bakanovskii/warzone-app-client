fn screened_rear_gun(artillery: bool, rifle_hp: i32) -> (Config, Battle) {
    let mut units = vec![
        troop("rear-sniper", false, [20, 20], 3, 2, 5, 2, 11),
        hammer("front-hammer", [30, 20], 8),
        hammer("flank-hammer", [30, 25], 8),
        troop("front-tank", false, [28, 18], 12, 3, 3, 2, 0),
    ];
    units[1].hp_max = units[1].hp;
    units[2].hp_max = units[2].hp;
    units[3].heavy = true;
    units[3].id = 2011;
    if artillery {
        units[0] = troop("rear-artillery", false, [20, 20], 8, 6, 8, 1, 0);
        units[0].heavy = true;
        units[0].id = 2015;
    }
    for n in 0..12 {
        units.push(troop(
            &format!("rifle-{n}"),
            true,
            [35 + n / 4, 18 + n % 4],
            rifle_hp,
            3,
            3,
            2,
            0,
        ));
    }
    let (c, mut b) = fixture(units);
    b.pvp.as_mut().unwrap().attackers = b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
    (c, b)
}

#[test]
fn a_gun_escapes_a_lethal_commando_charge_before_a_remote_sniper_kill() {
    for artillery in [false, true] {
        let mut gun = troop("gun", false, [20, 20], 2, 2, 5, 2, 11);
        if artillery {
            gun = troop("gun", false, [20, 20], 8, 6, 8, 1, 0);
            gun.id = 2015;
            gun.heavy = true;
        }
        let (c, mut b) = fixture(vec![
            gun,
            troop("attacking-commando", true, [26, 20], 15, 8, 1, 5, 10),
            hammer("distant-hunter", [43, 30], 8),
            troop("distant-sniper", true, [48, 30], 2, 1, 5, 2, 11),
        ]);
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        assert!(planner.incoming(0, b.units[0].cell(), None) >= b.units[0].hp);
        b.tactical_pvp_turn(&c);
        let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
            panic!(
                "artillery={artillery}: exposed gun was left in charge range: {:?}",
                b.queue
            );
        };
        assert_eq!(Planner::new(&b, &map, b.own()).incoming(0, *end, None), 0);
    }
}

#[test]
fn a_supported_gun_pressures_infantry_with_a_remote_counter_still_alive() {
    for (artillery, hammer_escort) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut gun = troop("gun", false, [20, 20], 4, 2, 5, 2, 11);
        if artillery {
            gun = troop("gun", false, [20, 20], 8, 6, 8, 1, 0);
            gun.id = 2015;
            gun.heavy = true;
        }
        let escort = if hammer_escort {
            hammer("screen", [21, 23], 6)
        } else {
            troop("screen", false, [21, 23], 6, 3, 1, 5, 10)
        };
        let (c, mut b) = fixture(vec![
            gun,
            escort,
            troop("hunter", false, [35, 31], 6, 3, 1, 5, 10),
            troop(
                "rifle",
                true,
                [if artillery { 29 } else { 27 }, 20],
                if artillery { 20 } else { 9 },
                1,
                2,
                2,
                0,
            ),
            troop("remote-commando", true, [44, 23], 5, 3, 1, 5, 10),
            troop("remote-sniper", true, [45, 31], 8, 2, 6, 2, 11),
        ]);
        b.pvp.as_mut().unwrap().attackers =
            b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        let landing = [20 + b.units[0].speed, 20];
        assert_eq!(planner.incoming(0, landing, None), 0);
        assert!(
            planner.local_containment(0, landing),
            "artillery={artillery}: a remote counter pinned the gun"
        );
        b.tactical_pvp_turn(&c);
        let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
            panic!(
                "artillery={artillery}: nearby infantry received no pressure: {:?}",
                b.queue
            );
        };
        assert!(cheb(*end, b.units[3].cell()) <= b.units[0].distance);
        b.execute(&c).unwrap();
        b.tactical_pvp_turn(&c);
        assert!(
            b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 3))),
            "artillery={artillery}, hammer_escort={hammer_escort}: no fire after advancing: {:?}",
            b.queue
        );
    }
}

#[test]
fn a_rear_sniper_can_join_its_screen_before_committing_to_a_rifle_duel() {
    let (c, mut b) = screened_rear_gun(false, 8);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert_eq!(planner.remaining_mobile_counters, 0);
    assert_eq!(planner.incoming(0, [22, 20], None), 0);
    assert!(
        planner.ranged_front().is_some(),
        "Safe rear approach was rejected by a future unsupported duel"
    );
    let mut trace = Vec::new();
    for _ in 0..12 {
        b.tactical_pvp_turn(&c);
        trace.push(format!("{:?}", b.queue));
        if b.queue.is_empty() {
            break;
        }
        b.execute(&c).unwrap();
        if b.units[0].cell()[0] >= 24 {
            return;
        }
    }
    panic!("The ranged guard never joined its advancing screen: {trace:?}");
}

#[test]
fn rear_guns_supply_covering_fire_against_different_rifle_upgrades() {
    for artillery in [false, true] {
        for hp in [5, 8, 12] {
            let (c, mut b) = screened_rear_gun(artillery, hp);
            if !artillery {
                b.units[0].attack = (hp + 1) / 2;
            }
            let mut fired = false;
            let mut trace = Vec::new();
            for _ in 0..32 {
                b.tactical_pvp_turn(&c);
                trace.push(format!("{:?}", b.queue));
                fired |= b.queue.iter().any(|q| matches!(q, Queued::Attack(0, _)));
                if b.queue.is_empty() || fired {
                    break;
                }
                b.execute(&c).unwrap();
            }
            assert!(
                fired,
                "artillery={artillery}, rifle_hp={hp}: no covering fire: {trace:?}"
            );
        }
    }
}

#[test]
fn an_underpowered_rear_gun_joins_the_front_and_holds_without_sideways_patrols() {
    let (c, mut b) = screened_rear_gun(false, 8);
    let mut seen = BTreeSet::new();
    for _ in 0..32 {
        b.tactical_pvp_turn(&c);
        if b.queue.is_empty() {
            return;
        }
        b.execute(&c).unwrap();
        let position: Vec<_> = b.units.iter().map(|u| (u.cell(), u.hp)).collect();
        assert!(
            seen.insert(position),
            "The formation repeated without combat progress"
        );
    }
}

#[test]
fn rear_approach_stops_at_real_enemy_reach() {
    let (c, mut b) = fixture(vec![
        troop("gun", false, [20, 20], 3, 2, 5, 2, 11),
        troop("rifle", true, [32, 20], 8, 3, 3, 2, 0),
    ]);
    b.pvp.as_mut().unwrap().attackers = vec!["rifle".into()];
    for (range, speed, allowed) in [(3, 2, true), (7, 3, false), (3, 7, false)] {
        b.units[1].distance = range;
        b.units[1].speed = speed;
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        assert_eq!(
            planner.safe_ranged_approach(0, [22, 20]),
            allowed,
            "range={range}, speed={speed}"
        );
        assert!(!planner.safe_ranged_approach(0, [27, 20]));
    }
    b.units[1].ability = 10;
    b.units[1].speed = 6;
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert!(!planner.safe_ranged_approach(0, [22, 20]));
    // A weaker commando still alive on the field need not pin the gun.
    b.units[1].hp = 2;
    b.units[1].speed = 3;
    b.units[1].x = 29.;
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert!(planner.safe_ranged_approach(0, [22, 20]));
    assert!(planner.local_containment(0, [24, 20]));
}

#[test]
fn ranged_pressure_grows_as_live_mobile_counters_disappear() {
    let mut units = vec![troop("gun", false, [20, 20], 8, 3, 6, 2, 11)];
    for n in 0..8 {
        let mut enemy = troop(&format!("counter-{n}"), true, [40 + n, 30], 6, 3, 1, 5, 10);
        if n % 2 == 0 {
            enemy.id = 2007;
            enemy.heavy = true;
        }
        units.push(enemy);
    }
    units.push(troop("rifle", true, [35, 20], 10, 1, 2, 2, 0));
    let (c, mut b) = fixture(units);
    let mut previous = 0;
    for (remaining, expected) in [(8, 133), (4, 160), (2, 200), (1, 250), (0, 500)] {
        for i in 1..=8 {
            b.units[i].hp = if i <= remaining { 6 } else { 0 };
        }
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        let coefficient = planner.ranged_pressure_percent(0);
        assert_eq!(coefficient, expected);
        assert!(coefficient > previous);
        assert_eq!(planner.remaining_mobile_counters, remaining);
        previous = coefficient;
    }
}

#[test]
fn dead_and_undeployed_commandos_do_not_hold_back_the_ranged_line() {
    let (c, mut b) = fixture(vec![
        troop("gun", false, [20, 20], 8, 3, 6, 2, 11),
        troop("counter", true, [35, 20], 6, 3, 1, 5, 10),
    ]);
    b.roster = serde_json::from_value(json!([
        {"uid":"counter","type_id":2005},
        {"uid":"reserve","type_id":2005}
    ]))
    .unwrap();
    b.units[1].uid = "player_1".into();
    b.units[1].profile = Some("counter".into());
    let map = b.collisions(&c);
    assert_eq!(Planner::new(&b, &map, b.own()).remaining_mobile_counters, 1);
    b.units[1].hp = 0;
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert_eq!(planner.remaining_mobile_counters, 0);
    assert_eq!(planner.ranged_pressure_percent(0), 500);
}

#[test]
fn guns_leave_a_nuisance_shot_to_protect_threatened_buildings() {
    for artillery in [false, true] {
        for headquarters in [false, true] {
            let mut gun = troop(
                "gun",
                false,
                [20, 20],
                8,
                if artillery { 6 } else { 3 },
                if artillery { 8 } else { 6 },
                if artillery { 1 } else { 2 },
                if artillery { 0 } else { 11 },
            );
            if artillery {
                gun.id = 2015;
                gun.heavy = true;
            }
            let mut asset = building("protected", [29, 22], 3, 3);
            if headquarters {
                asset.id = 1000;
            }
            let mut units = vec![
                gun,
                hammer("support", [19, 22], 6),
                troop("nuisance", true, [19, 25], 100, 0, 0, 0, 0),
                asset,
            ];
            for n in 0..12 {
                units.push(troop(
                    &format!("rifle-{n}"),
                    true,
                    [35 + n / 4, 20 + n % 4],
                    20,
                    1,
                    2,
                    2,
                    0,
                ));
            }
            let (c, mut b) = fixture(units);
            let map = b.collisions(&c);
            assert!(Planner::new(&b, &map, b.own()).needs_firing_position(0));
            let mut trace = Vec::new();
            let mut fired = false;
            for _ in 0..20 {
                b.tactical_pvp_turn(&c);
                trace.push(format!("{:?}", b.queue));
                fired = b
                    .queue
                    .iter()
                    .any(|q| matches!(q, Queued::Attack(0,t) if *t >= 4));
                if fired || b.queue.is_empty() {
                    break;
                }
                b.execute(&c).unwrap();
            }
            assert!(
                fired,
                "artillery={artillery}, headquarters={headquarters}: gun failed to protect its building: {trace:?}"
            );
            assert!(b.units[0].cell()[0] > 20);
        }
    }
}

#[test]
fn slow_artillery_can_finish_infantry_after_one_survivable_hit() {
    let mut gun = troop("artillery", false, [20, 20], 8, 6, 8, 1, 0);
    gun.id = 2015;
    gun.heavy = true;
    let (c, mut b) = fixture(vec![gun, troop("rifle", true, [32, 20], 20, 1, 2, 2, 0)]);
    let map = b.collisions(&c);
    assert!(Planner::new(&b, &map, b.own()).local_containment(0, [21, 20]));
    // Upgraded range, speed and health still rule out a losing approach.
    b.units[1].hp = 30;
    b.units[1].distance = 4;
    b.units[1].speed = 3;
    let map = b.collisions(&c);
    assert!(!Planner::new(&b, &map, b.own()).local_containment(0, [21, 20]));
}

#[test]
fn maximum_ranged_aggression_never_authorizes_lethal_crossfire() {
    let (c, b) = fixture(vec![
        troop("gun", false, [20, 20], 4, 3, 6, 2, 11),
        troop("rifle-a", true, [25, 19], 15, 3, 3, 2, 0),
        troop("rifle-b", true, [25, 21], 15, 3, 3, 2, 0),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert_eq!(planner.ranged_pressure_percent(0), 500);
    assert!(planner.incoming(0, [22, 20], None) >= b.units[0].hp);
    assert!(!planner.pressure_exposure(0, [22, 20], 0, 6, false, &map));
    if let Some(Plan::Move(i, route)) = planner.territory_for(true) {
        assert!(planner.incoming(i, *route.last().unwrap(), None) < b.units[i].hp);
    }
}

#[test]
fn trooper_finishes_a_sniper_instead_of_withdrawing_from_its_fire() {
    let (c, mut b) = fixture(vec![
        troop("trooper", false, [20, 20], 2, 3, 3, 2, 0),
        troop("sniper", true, [23, 20], 3, 2, 6, 2, 11),
        troop("screen", false, [20, 23], 8, 1, 2, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
}

#[test]
fn shorter_range_sniper_leaves_the_opposing_snipers_unanswered_fire() {
    let (c, mut b) = fixture(vec![
        troop("short", false, [20, 20], 4, 2, 5, 2, 11),
        troop("long", true, [26, 20], 4, 2, 6, 2, 11),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue
            .iter()
            .any(|q| { matches!(q, Queued::Move { u: 0, end, .. } if cheb(*end, [26, 20]) > 6) }),
        "expected to leave the opposing sniper's range: {:?}",
        b.queue
    );
}
