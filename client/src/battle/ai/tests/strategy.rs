#[test]
fn commando_claims_the_edge_of_hostile_range_without_entering_fire() {
    let (c, mut b) = fixture(vec![
        troop("guard", false, [20, 20], 2, 2, 1, 5, 10),
        troop("raider", true, [28, 20], 4, 1, 2, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
        panic!("Expected territorial pressure")
    };
    assert_eq!(cheb(*end, b.units[1].cell()), 3);
    assert!(end[0] > 20);
    assert_eq!(
        Planner::new(&b, &b.collisions(&c), b.own()).incoming(0, *end, None),
        0
    );
}

#[test]
fn a_survivable_one_turn_countershot_takes_priority_over_rear_territory() {
    let mut hq = building("hq", [12, 28], 4, 4);
    hq.id = 1000;
    let (c, mut b) = fixture(vec![
        troop("front_guard", false, [20, 20], 7, 2, 2, 2, 0),
        troop("sniper", true, [24, 20], 2, 3, 5, 3, 11),
        troop("rear_guard", false, [16, 26], 10, 1, 2, 2, 0),
        troop("rear_support", false, [18, 28], 10, 1, 2, 2, 0),
        hq,
    ]);
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
        panic!(
            "Front guard was distracted by rear territory: {:?}",
            serde_json::to_value(&b.queue).unwrap()
        );
    };
    assert!(
        cheb(*end, b.units[1].cell()) <= 2,
        "Did not threaten a countershot: {end:?}"
    );
    b.execute(&c).unwrap();
    assert!(b.player_attack(&c, 1, 0).unwrap());
    assert_eq!(b.units[0].hp, 1);
    assert!(b.units[1].hp <= 0);
}

#[test]
fn counterpressure_refuses_lethal_crossfire_and_commando_support() {
    for charger in [false, true] {
        let support = if charger {
            troop("commando", true, [27, 20], 2, 4, 1, 5, 10)
        } else {
            troop("rifle", true, [24, 22], 4, 1, 5, 2, 0)
        };
        let (c, b) = fixture(vec![
            troop("guard", false, [20, 20], 7, 2, 2, 2, 0),
            troop("sniper", true, [24, 20], 2, 3, 5, 3, 11),
            support,
        ]);
        let map = b.collisions(&c);
        assert!(Planner::new(&b, &map, b.own()).counterpressure().is_none());
    }
}

#[test]
fn counterpressure_requires_a_lethal_reply_within_one_move() {
    for (distance, attack) in [(5, 2), (4, 1)] {
        let (c, b) = fixture(vec![
            troop("guard", false, [20, 20], 7, attack, 2, 2, 0),
            troop("sniper", true, [20 + distance, 20], 2, 3, 5, 3, 11),
        ]);
        let map = b.collisions(&c);
        assert!(Planner::new(&b, &map, b.own()).counterpressure().is_none());
    }
}

#[test]
fn a_wounded_counterattacker_finishes_the_sniper_instead_of_fleeing_for_a_rear_shot() {
    let mut guard = troop("counterattacker", false, [22, 20], 1, 2, 2, 2, 0);
    guard.hp_max = 7;
    let mut hq = building("hq", [12, 28], 4, 4);
    hq.id = 1000;
    let (c, mut b) = fixture(vec![
        guard,
        troop("sniper", true, [24, 20], 2, 3, 5, 3, 11),
        troop("rear_guard", false, [14, 22], 20, 1, 2, 2, 0),
        troop("hq_raider", true, [14, 24], 10, 1, 2, 2, 0),
        hq,
    ]);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))),
        "Missed the survivable countershot: {:?}",
        serde_json::to_value(&b.queue).unwrap()
    );
    assert!(
        !b.queue
            .iter()
            .any(|q| matches!(q, Queued::Move { u: 0, .. }))
    );
    b.execute(&c).unwrap();
    assert_eq!(b.units[0].hp, 1);
    assert!(b.units[1].hp <= 0);
}

#[test]
fn counterpressure_uses_improved_health_damage_speed_and_enemy_health() {
    let mut checked = 0;
    for hp in [4, 5, 7, 9] {
        for attack in [1, 2, 3] {
            for sniper_hp in [1, 2, 3] {
                for sniper_attack in [2, 3, 4] {
                    for speed in [1, 2] {
                        for distance in [3, 4] {
                            let mut sniper = troop(
                                "sniper",
                                true,
                                [20 + distance, 20],
                                sniper_hp,
                                sniper_attack,
                                5,
                                3,
                                11,
                            );
                            sniper.id = 2017;
                            let (c, mut b) = fixture(vec![
                                troop("guard", false, [20, 20], hp, attack, 2, speed, 0),
                                sniper,
                            ]);
                            let expected = hp > sniper_attack * 2
                                && attack >= sniper_hp
                                && distance <= 2 + speed;
                            let map = b.collisions(&c);
                            let plan = Planner::new(&b, &map, b.own()).counterpressure();
                            assert_eq!(
                                plan.is_some(),
                                expected,
                                "hp={hp} attack={attack} speed={speed} sniper_hp={sniper_hp} sniper_attack={sniper_attack} gap={distance}"
                            );
                            if expected {
                                b.tactical_pvp_turn(&c);
                                b.execute(&c).unwrap();
                                assert!(
                                    b.player_attack(&c, 1, 0).unwrap(),
                                    "shot rejected hp={hp} attack={attack} speed={speed} sniper_hp={sniper_hp} sniper_attack={sniper_attack} gap={distance} battle={:?}",
                                    serde_json::to_value(&b).unwrap()
                                );
                                assert_eq!(b.units[0].hp, hp - sniper_attack * 2);
                                assert!(b.units[1].hp <= 0);
                            }
                            checked += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked, 432);
}

#[test]
fn headquarters_threat_has_priority_over_a_closer_bait_unit() {
    let mut hq = building("hq", [27, 25], 2, 2);
    hq.id = 1000;
    let (c, mut b) = fixture(vec![
        troop("guard", false, [20, 20], 20, 2, 6, 2, 0),
        troop("hq_attacker", true, [24, 24], 10, 1, 2, 2, 0),
        troop("bait", true, [18, 20], 10, 1, 2, 2, 0),
        hq,
    ]);
    b.tactical_pvp_turn(&c);
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
    assert!(!b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 2))));
}

#[test]
fn territory_expands_the_headquarters_buffer_before_a_remote_resource_building() {
    let mut hq = building("hq", [22, 24], 3, 3);
    hq.id = 1000;
    let (c, mut b) = fixture(vec![
        troop("guard", false, [20, 20], 10, 2, 2, 2, 0),
        troop("raider", true, [28, 24], 2, 1, 2, 2, 0),
        hq,
        building("warehouse", [15, 18], 2, 2),
    ]);
    let map = b.collisions(&c);
    let buffer = |u: &Unit| {
        (15..30)
            .flat_map(|x| (15..30).map(move |y| [x, y]))
            .filter(|&q| {
                if !Battle::free(&map, q) {
                    return false;
                }
                let mut tile = u.clone();
                tile.x = q[0] as f64;
                tile.y = q[1] as f64;
                tile.distance_to(&b.units[2]) <= 2 && cheb(u.cell(), q) <= u.distance
            })
            .count()
    };
    let before = buffer(&b.units[0]);
    let hq = b.units[2].clone();
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
        panic!("HQ perimeter did not expand")
    };
    let mut guard = b.units[0].clone();
    guard.x = end[0] as f64;
    guard.y = end[1] as f64;
    let after = (15..30)
        .flat_map(|x| (15..30).map(move |y| [x, y]))
        .filter(|&q| {
            if !Battle::free(&map, q) {
                return false;
            }
            let mut tile = guard.clone();
            tile.x = q[0] as f64;
            tile.y = q[1] as f64;
            tile.distance_to(&hq) <= 2 && cheb(guard.cell(), q) <= guard.distance
        })
        .count();
    assert!(
        after > before,
        "HQ approach coverage did not grow at {end:?}: {before} -> {after}"
    );
}

#[test]
fn territorial_flank_adds_cells_outside_the_existing_allied_firing_sector() {
    let mut turret = building("turret", [24, 17], 1, 1);
    turret.attack = 1;
    turret.distance = 5;
    let (c, mut b) = fixture(vec![
        troop("guard", false, [20, 22], 10, 1, 3, 3, 0),
        troop("raider", true, [28, 22], 4, 1, 2, 2, 0),
        turret,
    ]);
    let mut copy: Battle = serde_json::from_value(serde_json::to_value(&b).unwrap()).unwrap();
    let map = b.collisions(&c);
    let Some(Plan::Move(0, route)) = Planner::new(&b, &map, b.own()).territory() else {
        panic!("No flank")
    };
    let end = *route.last().unwrap();
    assert!(
        end[0] > 20 && end[1] >= 22,
        "Expected an uncovered lower flank, got {end:?}"
    );
    assert!(route.iter().skip(1).all(|&p| Battle::free(&map, p)));
    b.tactical_pvp_turn(&c);
    copy.tactical_pvp_turn(&c);
    assert_eq!(
        serde_json::to_value(&copy.queue).unwrap(),
        serde_json::to_value(&b.queue).unwrap()
    );
}

#[test]
fn a_profitable_elite_kill_can_justify_losing_the_charging_commando() {
    let mut elite = troop("artillery", true, [25, 20], 2, 8, 8, 1, 0);
    elite.heavy = true;
    elite.id = 2015;
    let (c, mut b) = fixture(vec![
        troop("commando", false, [20, 20], 2, 2, 1, 5, 10),
        elite,
        troop("reserve", false, [18, 21], 10, 1, 2, 1, 0),
        troop("cover", true, [24, 21], 4, 3, 3, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))),
        "Valuable exchange declined"
    );
    b.execute(&c).unwrap();
    assert!(b.units[1].hp <= 0);
    let map = b.collisions(&c);
    assert!(Planner::new(&b, &map, b.own()).incoming(0, b.units[0].cell(), None) >= b.units[0].hp);
}

#[test]
fn a_safe_equal_shot_prevents_an_unnecessary_sacrificial_charge() {
    let mut elite = troop("artillery", true, [25, 20], 2, 8, 8, 1, 0);
    elite.heavy = true;
    elite.id = 2015;
    let (c, mut b) = fixture(vec![
        troop("commando", false, [20, 20], 2, 2, 1, 5, 10),
        elite,
        troop("safe_sniper", false, [20, 25], 4, 2, 6, 2, 11),
        troop("cover", true, [24, 21], 4, 3, 3, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(2, 1))));
    assert!(
        !b.queue
            .iter()
            .any(|q| matches!(q, Queued::Move { u: 0, .. } | Queued::Attack(0, 1)))
    );
}

fn gambit_fixture(escape_speed: i32) -> (Config, Battle) {
    let mut elite = troop("artillery", true, [25, 20], 7, 8, 6, escape_speed, 0);
    elite.heavy = true;
    elite.id = 2015;
    let hammer = |uid: &str, p| {
        let mut u = troop(uid, false, p, 6, 5, 1, 6, 10);
        u.heavy = true;
        u.id = 2007;
        u
    };
    fixture(vec![
        troop("commando", false, [20, 20], 2, 2, 1, 5, 10),
        elite,
        hammer("left", [18, 20]),
        hammer("right", [32, 20]),
        troop("cover", true, [24, 21], 4, 3, 3, 2, 0),
    ])
}

#[test]
fn sacrificial_wound_requires_a_proven_finisher_even_after_the_elite_retreats() {
    let (c, mut b) = gambit_fixture(1);
    let map = b.collisions(&c);
    assert!(Planner::new(&b, &map, b.own()).exchange(0, 1, [24, 19], 2));
    b.tactical_pvp_turn(&c);
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
    b.execute(&c).unwrap();
    assert_eq!(b.units[1].hp, 5);
    // Opponent accepts the sacrifice; the follow-up must actually kill.
    b.units[0].hp = 0;
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue
            .iter()
            .any(|q| matches!(q, Queued::Attack(2 | 3, 1)))
    );
    b.execute(&c).unwrap();
    assert!(b.units[1].hp <= 0);
}

#[test]
fn gambit_refuses_a_wound_if_the_target_has_an_uncovered_escape() {
    let (c, mut b) = gambit_fixture(1);
    b.units[3].hp = 0;
    let map = b.collisions(&c);
    assert!(!Planner::new(&b, &map, b.own()).exchange(0, 1, [24, 19], 2));
}

#[test]
fn the_last_guard_is_not_spent_on_a_sacrificial_exchange() {
    let mut elite = troop("artillery", true, [25, 20], 2, 8, 8, 1, 0);
    elite.heavy = true;
    elite.id = 2015;
    let (c, b) = fixture(vec![
        troop("last_guard", false, [20, 20], 2, 2, 1, 5, 10),
        elite,
    ]);
    let map = b.collisions(&c);
    assert!(!Planner::new(&b, &map, b.own()).exchange(0, 1, [24, 19], 2));
}

#[test]
fn a_remote_reserve_does_not_justify_abandoning_an_endangered_headquarters() {
    let mut elite = troop("artillery", true, [25, 20], 2, 8, 8, 1, 0);
    elite.heavy = true;
    elite.id = 2015;
    let mut hq = building("hq", [25, 25], 2, 2);
    hq.id = 1000;
    let (c, b) = fixture(vec![
        troop("screen", false, [20, 20], 2, 2, 1, 5, 10),
        elite,
        troop("remote_reserve", false, [11, 11], 20, 1, 2, 1, 0),
        troop("hq_raider", true, [24, 22], 4, 3, 3, 2, 0),
        hq,
    ]);
    let map = b.collisions(&c);
    assert!(!Planner::new(&b, &map, b.own()).exchange(0, 1, [24, 19], 2));
}

#[test]
fn charge_control_and_territorial_moves_respect_buildings_and_map_edges() {
    let (c, b) = fixture(vec![
        troop("commando", false, [20, 20], 2, 2, 1, 5, 10),
        troop("raider", true, [28, 20], 4, 1, 2, 2, 0),
        building("wall", [23, 20], 1, 15),
    ]);
    let map = b.collisions(&c);
    let field = charge_field(&map, &b.units[0]);
    assert!(!controls(
        &b.units[0],
        [20, 20],
        [25, 20],
        Some(&field),
        &map
    ));
    if let Some(Plan::Move(_, route)) = Planner::new(&b, &map, b.own()).territory() {
        assert!(route.iter().skip(1).all(|&p| Battle::free(&map, p)));
    }
}

#[test]
fn composition_recognizes_a_screened_sniper_against_unupgraded_rifles() {
    let mut sniper = troop("sniper", false, [20, 20], 2, 2, 6, 2, 11);
    sniper.id = 2017;
    let mut units = vec![sniper, troop("screen", false, [22, 20], 4, 2, 1, 5, 10)];
    for n in 0..10 {
        units.push(troop(
            &format!("rifle-{n}"),
            true,
            [27 + n / 5, 18 + n % 5],
            3,
            1,
            2,
            2,
            0,
        ));
    }
    let (c, mut b) = fixture(units);
    let map = b.collisions(&c);
    assert!(!Planner::new(&b, &map, b.own()).outmatched());
    for u in b.units.iter_mut().filter(|u| u.own) {
        u.hp = 20;
        u.hp_max = 20;
        u.attack = 6;
    }
    let map = b.collisions(&c);
    assert!(
        Planner::new(&b, &map, b.own()).outmatched(),
        "Upgraded infantry must materially change the forecast"
    );
}
#[test]
fn retreat_prefers_the_safe_side_of_a_surviving_interceptor() {
    let mut sniper = troop("sniper", false, [20, 20], 2, 2, 6, 4, 11);
    sniper.id = 2017;
    let (c, b) = fixture(vec![
        sniper,
        troop("screen", false, [17, 20], 7, 9, 2, 2, 0),
        troop("charger", true, [24, 20], 9, 3, 1, 5, 10),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    let danger = planner.danger(0, [20, 20]);
    let route = planner.retreat(0, danger).unwrap();
    let end = *route.last().unwrap();
    assert!(
        end[0] < 17,
        "Retreat stopped in front of the defender: {end:?}"
    );
    assert!(planner.screen_cover(0, end) > 0);
    assert!(cheb(end, b.units[2].cell()) > b.units[2].range());
}
#[test]
fn a_mobile_guard_does_not_abandon_the_last_screen_of_its_sniper() {
    let mut sniper = troop("sniper", false, [20, 20], 2, 2, 6, 2, 11);
    sniper.id = 2017;
    let (c, b) = fixture(vec![
        sniper,
        troop("screen", false, [22, 20], 7, 3, 1, 5, 10),
        troop("charger", true, [25, 20], 6, 3, 1, 5, 10),
    ]);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert!(planner.abandons_screen(1, [29, 20]));
    assert!(!planner.abandons_screen(1, [21, 21]));
}

#[test]
fn an_outmatched_mobile_guard_stages_outside_artillery_fire_instead_of_patrolling() {
    let mut artillery = troop("artillery", true, [34, 20], 20, 8, 8, 1, 0);
    artillery.heavy = true;
    artillery.id = 2015;
    let (c, b) = fixture(vec![
        troop("hunter", false, [20, 20], 4, 3, 1, 5, 10),
        artillery,
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert!(planner.outmatched());
    let Some(Plan::Move(0, route)) = planner.hunt_counter() else {
        panic!("No counter-hunting approach");
    };
    let end = *route.last().unwrap();
    let gap = cheb(end, b.units[1].cell());
    assert!(gap < 14 && gap > b.units[1].range());
    assert_eq!(planner.incoming(0, end, None), 0);
    assert!(route.iter().skip(1).all(|&p| Battle::free(&map, p)));
}
#[test]
fn a_trooper_moves_ahead_of_the_sniper_and_commando_to_contest_a_building() {
    let (c, mut b) = fixture(vec![
        troop("trooper", false, [22, 20], 14, 4, 3, 2, 0),
        troop("sniper", false, [24, 22], 4, 3, 5, 2, 11),
        troop("commando", false, [24, 17], 4, 4, 1, 5, 10),
        approaching_tank([31, 20], 14, 4),
        troop("raiding-commando", true, [33, 24], 6, 4, 1, 5, 10),
        building("warehouse", [28, 24], 2, 2),
    ]);
    for _ in 0..2 {
        assert!(b.skip(&c).unwrap());
    }
    let raider = &b.units[3];
    assert!(b.units[0].distance_to(raider) < b.units[1].distance_to(raider));
    assert!(b.units[0].distance_to(raider) < b.units[2].distance_to(raider));
    assert_eq!(b.units[1].cell(), [24, 22]);
    assert_eq!(b.units[2].cell(), [24, 17]);

    assert!(b.player_move(&c, 3, [29 - OFFSET, 20 - OFFSET]).unwrap());
    assert!(b.units[0].distance_to(&b.units[3]) <= b.units[0].distance);
    assert_eq!(b.units[3].hp, 14 - 4 - 3);
}

#[test]
fn a_frontline_advance_accepts_a_joint_exchange_but_refuses_a_losing_volley() {
    for (hp, attack, support, worth_advancing) in
        [(5, 5, 3, false), (14, 1, 1, false), (14, 5, 3, true)]
    {
        let (c, b) = fixture(vec![
            troop("trooper", false, [22, 20], hp, attack, 3, 2, 0),
            troop("sniper", false, [22, 23], 4, support, 5, 2, 11),
            troop("raider", true, [27, 20], 12, 5, 4, 2, 0),
            building("warehouse", [25, 23], 1, 1),
        ]);
        let map = b.collisions(&c);
        let mut planner = Planner::new(&b, &map, b.own());
        if worth_advancing {
            let Some(Plan::Move(0, route)) = planner.frontline_plan() else {
                panic!("The tank did not advance into supported firing range");
            };
            assert!(cheb(*route.last().unwrap(), b.units[2].cell()) <= b.units[0].distance);
        } else {
            assert!(planner.frontline_plan().is_none());
        }
    }
}

