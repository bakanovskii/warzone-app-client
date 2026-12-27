#[test]
fn weak_cover_does_not_justify_losing_a_sniper_to_a_charge() {
    for attack in [1, 6] {
        let (c, b) = fixture(vec![
            troop("sniper", false, [20, 20], 2, 2, 6, 3, 11),
            troop("screen", false, [20, 18], 9, attack, 3, 2, 0),
            troop("commando", true, [23, 20], 6, 3, 1, 5, 10),
        ]);
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        assert_eq!(planner.losing_interception(0, [18, 20]), attack == 1);
        assert_eq!(planner.screen_cover(0, [18, 20]) > 0, attack == 6);
    }
}

#[test]
fn interception_cannot_count_the_sniper_killed_by_combined_enemy_fire() {
    let (c, b) = fixture(vec![
        troop("upgraded_sniper", false, [20, 20], 6, 3, 6, 3, 11),
        troop("weak_screen", false, [20, 18], 9, 1, 3, 2, 0),
        troop("commando", true, [23, 20], 6, 3, 1, 5, 10),
        troop("crossfire", true, [22, 24], 4, 2, 6, 2, 11),
    ]);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert!(b.units[2].damage_to(&b.units[0]) < b.units[0].hp);
    assert!(planner.incoming(0, [18, 20], None) >= b.units[0].hp);
    assert!(planner.losing_interception(0, [18, 20]));
}

fn directional_charge_fixture() -> (Config, Battle) {
    let mut units = vec![
        troop("sniper", false, [21, 20], 1, 2, 5, 1, 11),
        troop("near_screen", false, [18, 19], 7, 4, 3, 2, 0),
        troop("far_screen", false, [18, 21], 7, 2, 2, 2, 0),
        troop("commando", true, [24, 20], 5, 3, 1, 5, 10),
        troop("pressure", true, [25, 20], 3, 1, 4, 2, 0),
    ];
    for (n, p) in [
        [19, 19],
        [19, 21],
        [20, 21],
        [21, 19],
        [21, 21],
        [22, 19],
        [22, 20],
        [22, 21],
    ]
    .into_iter()
    .enumerate()
    {
        units.push(building(&format!("wall-{n}"), p, 1, 1));
    }
    fixture(units)
}

#[test]
fn one_surviving_charge_direction_disqualifies_a_sniper_retreat() {
    let (c, b) = directional_charge_fixture();
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    let p = [20, 20];
    let landings = planner.interception_landings(0, p, 3);
    assert_eq!(
        landings.len(),
        3,
        "Unexpected attack approaches: {landings:?}"
    );
    let mut responses = landings
        .iter()
        .map(|&q| planner.interception_reply(0, p, 3, q))
        .collect::<Vec<_>>();
    responses.sort();
    assert_eq!(responses, vec![4, 6, 6]);
    assert!(planner.losing_interception(0, p));
    assert_eq!(planner.screen_cover(0, p), 0);
    let danger = planner.danger(0, b.units[0].cell());
    assert!(
        planner.retreat(0, danger).is_none(),
        "Sniper still retreats into an unpunished lethal approach"
    );
    for &q in &landings {
        let mut actual = b.clone();
        actual.units[0].x = p[0] as f64;
        actual.units[0].y = p[1] as f64;
        assert!(
            actual
                .player_attack_at(&c, 3, 0, [q[0] - OFFSET, q[1] - OFFSET])
                .unwrap()
        );
        assert!(actual.units[0].hp <= 0);
        if q == [21, 20] {
            assert_eq!(actual.units[3].hp, 1);
        } else {
            assert!(actual.units[3].hp <= 0);
        }
    }
    // With every direction covered, a favourable exchange remains available.
    let mut protected = b.clone();
    protected.units[2].distance = 3;
    let protected_map = protected.collisions(&c);
    let mut protected_plan = Planner::new(&protected, &protected_map, protected.own());
    let danger = protected_plan.danger(0, protected.units[0].cell());
    let route = protected_plan
        .retreat(0, danger)
        .expect("Fully covered retreat was rejected");
    assert!(!protected_plan.losing_interception(0, *route.last().unwrap()));
}

#[test]
fn every_charge_approach_is_checked_for_both_mobile_types_and_upgrades() {
    let (_, base) = directional_charge_fixture();
    for heavy in [false, true] {
        for attack in [4, 5] {
            for rotation in 0..4 {
                let rotate = |mut p: [i32; 2]| {
                    for _ in 0..rotation {
                        p = [60 - p[1], p[0]];
                    }
                    p
                };
                let mut units = base.units.clone();
                units[1].attack = attack;
                units[3].hp = attack + 1;
                units[3].hp_max = 6;
                if heavy {
                    units[3].heavy = true;
                    units[3].id = 2007;
                    units[3].speed = 6;
                    units[3].attack = 5;
                }
                for u in &mut units {
                    let p = rotate(u.cell());
                    u.x = p[0] as f64;
                    u.y = p[1] as f64;
                }
                let (c, b) = fixture(units);
                let map = b.collisions(&c);
                let mut planner = Planner::new(&b, &map, b.own());
                let p = rotate([20, 20]);
                let landings = planner.interception_landings(0, p, 3);
                assert_eq!(
                    landings.len(),
                    3,
                    "heavy={heavy} attack={attack} rotation={rotation} enemy={:?} target={p:?}",
                    b.units[3].cell()
                );
                assert!(planner.losing_interception(0, p));
                let danger = planner.danger(0, b.units[0].cell());
                assert!(planner.retreat(0, danger).is_none());
                for q in landings {
                    let mut actual = b.clone();
                    actual.units[0].x = p[0] as f64;
                    actual.units[0].y = p[1] as f64;
                    assert!(
                        actual
                            .player_attack_at(&c, 3, 0, [q[0] - OFFSET, q[1] - OFFSET])
                            .unwrap()
                    );
                    if q == rotate([21, 20]) {
                        assert_eq!(actual.units[3].hp, 1);
                    } else {
                        assert!(actual.units[3].hp <= 0);
                    }
                }
            }
        }
    }
}

#[test]
fn a_building_blocking_the_uncovered_side_restores_a_sound_interception() {
    let (_, b) = directional_charge_fixture();
    let mut units = b.units;
    units[0].x = 22.;
    units[0].y = 22.;
    units[0].speed = 3;
    units.push(building("covered_exit", [21, 20], 1, 1));
    let (c, b) = fixture(units);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    let p = [20, 20];
    assert_eq!(planner.interception_landings(0, p, 3).len(), 2);
    assert!(planner.screen_stops(0, p, 3));
    assert!(!planner.losing_interception(0, p));
}

#[test]
fn infantry_charges_unlock_when_only_the_enemy_line_remains() {
    let mut units = vec![hammer("guard", [20, 20], 6)];
    for n in 0..10 {
        units.push(troop(
            &format!("rifle-{n}"),
            true,
            [25 + n / 5, 18 + n % 5],
            10,
            3,
            2,
            2,
            0,
        ));
    }
    let mut hq = building("hq", [25, 24], 4, 4);
    hq.id = 1000;
    units.push(hq);
    let (c, mut b) = fixture(units);
    let allowed = |b: &Battle| {
        let map = b.collisions(&c);
        Planner::new(b, &map, b.own()).charge_may_target(0, 1)
    };
    assert!(allowed(&b));
    b.units.last_mut().unwrap().hp = 0;
    assert!(allowed(&b));
    b.units.last_mut().unwrap().hp = 100;
    let old = b.units[0].clone();
    b.units[0].hp = 100;
    b.units[0].hp_max = 100;
    b.units[0].attack = 100;
    assert!(allowed(&b));
    b.units[0] = old;
    let mut sniper = troop("sniper", true, [35, 20], 2, 2, 6, 2, 11);
    sniper.id = 2017;
    b.units.push(sniper);
    assert!(!allowed(&b));
}

#[test]
fn a_hunter_approaches_the_sniper_instead_of_charging_a_nearby_rifle() {
    let (c, mut b) = fixture(vec![
        hammer("guard", [20, 20], 6),
        troop("rifle", true, [24, 23], 2, 1, 2, 2, 0),
        troop("sniper", true, [30, 20], 2, 2, 6, 2, 11),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert!(planner.attack_options(true).iter().all(|s| s.target != 1));
    let Some(Plan::Move(0, route)) = planner.hunt_counter() else {
        panic!("Hunter did not approach the valuable target")
    };
    assert!(cheb(*route.last().unwrap(), b.units[2].cell()) < 10);
    b.tactical_pvp_turn(&c);
    assert!(!b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
}

#[test]
fn hunters_can_pick_off_rifles_when_their_gun_is_not_under_threat() {
    let (c, b) = fixture(vec![
        hammer("guard", [20, 20], 6),
        troop("sniper", false, [18, 20], 2, 2, 6, 2, 11),
        troop("rifle", true, [27, 20], 3, 1, 2, 2, 0),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert!(planner.hunt_counter().is_some());
    assert!(planner.charge_may_target(0, 2));
}

#[test]
fn several_exposed_guards_regroup_instead_of_waiting_for_fatal_health() {
    let (c, mut b) = fixture(vec![
        troop("first", false, [20, 20], 8, 1, 2, 3, 0),
        troop("second", false, [20, 22], 8, 1, 2, 3, 0),
        troop("sniper", false, [16, 20], 2, 2, 6, 2, 11),
        troop("enemy", true, [24, 20], 10, 2, 5, 2, 11),
    ]);
    let map = b.collisions(&c);
    let Some(Decision {
        plan: Plan::Move(i, route),
        ..
    }) = Planner::new(&b, &map, b.own()).combat_decision()
    else {
        panic!("Exposed line did not regroup")
    };
    assert!(i < 2);
    assert_eq!(
        Planner::new(&b, &map, b.own()).incoming(i, *route.last().unwrap(), None),
        0
    );
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue
            .iter()
            .any(|q| matches!(q, Queued::Move { u: 0 | 1, .. }))
    );
}
#[test]
fn hunters_commit_a_lethal_elite_attack_instead_of_circling_under_crossfire() {
    for heavy in [false, true] {
        for upgraded in [false, true] {
            let mut hunter = if heavy {
                hammer("hunter", [20, 20], 6)
            } else {
                troop("hunter", false, [20, 20], 3, 2, 1, 5, 10)
            };
            let hp = if upgraded { 4 } else { 2 };
            hunter.attack = hp;
            let (c, mut b) = fixture(vec![
                hunter,
                hammer("reserve", [15, 35], 6),
                troop("sniper", true, [24, 20], hp, 2, 6, 2, 11),
                troop("crossfire", true, [26, 20], 20, 20, 4, 2, 0),
            ]);
            b.tactical_pvp_turn(&c);
            assert!(
                b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 2))),
                "heavy={heavy} upgraded={upgraded}: {:?}",
                b.queue
            );
            b.execute(&c).unwrap();
            assert!(b.units[2].hp <= 0);
        }
    }
}

#[test]
fn many_enemy_guns_leave_a_small_mobile_reserve_but_do_not_prevent_safe_kills() {
    for hunters in [1, 2, 4] {
        for hp in [2, 100] {
            let mut units = vec![troop("hunter", false, [20, 20], hp, 2, 1, 5, 10)];
            for n in 1..hunters {
                units.push(hammer(&format!("reserve-{n}"), [15 + n, 40], 6));
            }
            for (n, p) in [[24, 20], [25, 19], [25, 21]].into_iter().enumerate() {
                units.push(troop(&format!("sniper-{n}"), true, p, 2, 3, 6, 2, 11));
            }
            let (c, mut b) = fixture(units);
            b.tactical_pvp_turn(&c);
            let attacks = b.queue.iter().any(|q| matches!(q, Queued::Attack(0, _)));
            assert_eq!(
                attacks,
                hunters > 1 || hp == 100,
                "hunters={hunters} hp={hp}: {:?}",
                b.queue
            );
            b.execute(&c).unwrap();
            for n in 1..hunters as usize {
                assert!(b.units[n].hp > 0);
            }
        }
    }
}

#[test]
fn a_mobile_screen_is_not_cover_when_its_countercharge_enters_a_rifle_horde() {
    let units = vec![
        troop("sniper", false, [20, 20], 1, 2, 5, 3, 11),
        hammer("screen", [17, 20], 6),
        troop("commando", true, [23, 20], 5, 3, 1, 5, 10),
    ];
    for horde in [false, true] {
        let mut units = units.clone();
        if horde {
            for n in 0..20 {
                let p = [23 + n / 5, 17 + n % 5];
                if p != [23, 20] {
                    units.push(troop(&format!("rifle-{n}"), true, p, 5, 2, 3, 2, 0));
                }
            }
        }
        let (c, b) = fixture(units);
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        let reply = planner.interception_reply(0, [20, 20], 2, [21, 20]);
        assert_eq!(
            reply >= b.units[2].hp,
            !horde,
            "horde={horde} reply={reply}"
        );
        if horde {
            assert_eq!(planner.screen_cover(0, [20, 20]), 0);
        }
    }
}

#[test]
fn one_enemy_volley_cannot_kill_both_the_victim_and_its_interceptor() {
    for hp in [6, 7] {
        let (c, b) = fixture(vec![
            troop("sniper", false, [20, 20], 2, 2, 5, 3, 11),
            troop("screen", false, [18, 20], hp, 6, 4, 2, 0),
            troop("commando", true, [23, 20], 5, 3, 1, 5, 10),
            troop("crossfire", true, [18, 23], 10, 6, 5, 2, 0),
        ]);
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        assert!(planner.interception_reply(0, [20, 20], 2, [21, 20]) >= 5);
    }
}

#[test]
fn raid_obstacles_block_both_hunting_routes_and_mobile_interception_cover() {
    let (mut c, b) = fixture(vec![
        hammer("hunter", [20, 20], 6),
        troop("sniper", true, [24, 20], 2, 2, 6, 2, 11),
    ]);
    let mut obstacle = c.defs[&2007].clone();
    obstacle.group = "junk".into();
    obstacle.width = 1;
    obstacle.height = 40;
    c.defs.insert(8001, obstacle);
    c.missions
        .get_mut(crate::online::RAID)
        .unwrap()
        .obstacles
        .push(SeedEntity {
            uid: "tree-wall".into(),
            id: 8001,
            x: (22 - OFFSET) as f64,
            y: (30 - OFFSET) as f64,
            d: "se".into(),
            fraction: "neutral".into(),
        });
    let map = b.collisions(&c);
    assert_eq!(map[idx(22, 20)].id(), 8001);
    let planner = Planner::new(&b, &map, b.own());
    assert!(planner.attack_options(true).is_empty());
    let field = charge_field(&map, &b.units[0]);
    assert_eq!(field[idx(23, 20)], u8::MAX);
}

#[test]
fn new_heavy_units_use_weapon_profile_to_decide_if_they_hold_against_chargers() {
    let mut guard = troop("vehicle", false, [20, 20], 10, 5, 3, 2, 0);
    guard.id = 3001;
    guard.heavy = true;
    assert!(holds_position_against_charges(&guard));
    guard.distance = 6;
    assert!(!holds_position_against_charges(&guard));
    guard.ability = 7;
    assert!(holds_position_against_charges(&guard));
    guard.distance = 1;
    guard.ability = 10;
    assert!(!holds_position_against_charges(&guard));
}
