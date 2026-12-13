#[test]
fn mobile_guards_actually_finish_the_rifle_attacking_their_sniper() {
    for heavy in [false, true] {
        for gun_attack in [2, 4] {
            let guard = if heavy {
                hammer("screen", [18, 20], 6)
            } else {
                troop("screen", false, [18, 20], 6, 3, 1, 5, 10)
            };
            let hp = guard.attack + gun_attack * 2;
            let (c, mut b) = fixture(vec![
                troop("gun", false, [20, 20], 6, gun_attack, 5, 2, 11),
                guard,
                troop("rifle", true, [22, 20], hp, 1, 2, 2, 0),
                troop("remote_sniper", true, [45, 45], 2, 2, 6, 2, 11),
            ]);
            assert!(b.player_attack(&c, 2, 0).unwrap());
            assert!(
                b.units[2].hp <= 0,
                "heavy={heavy} gun_attack={gun_attack}: {:?}",
                b.log
            );
            assert_eq!(b.units[0].hp, 5);
            assert!(b.visuals.iter().any(|v| matches!(v, VisualEvent::Attack { uid, target, .. } if uid == "screen" && target == "rifle")));
        }
    }
}

#[test]
fn stationary_hunters_join_crossfire_even_while_enemy_snipers_remain() {
    let (c, b) = fixture(vec![
        troop("gun", false, [20, 20], 4, 2, 5, 2, 11),
        hammer("screen", [20, 21], 6),
        troop("rifle", true, [21, 20], 9, 1, 1, 2, 0),
        troop("sniper", true, [40, 40], 2, 2, 6, 2, 11),
    ]);
    let map = b.collisions(&c);
    assert!(Planner::new(&b, &map, b.own()).shooters(0, 2).contains(&1));
}

#[test]
fn last_phase_hunters_kill_rifles_and_can_wound_a_tank_without_fleeing() {
    for tank in [false, true] {
        let mut target = troop(
            "target",
            true,
            [24, 20],
            if tank { 9 } else { 5 },
            1,
            if tank { 3 } else { 2 },
            2,
            0,
        );
        if tank {
            target.id = 2011;
            target.heavy = true;
        }
        let (c, mut b) = fixture(vec![hammer("hunter", [20, 20], 6), target]);
        b.tactical_pvp_turn(&c);
        assert!(
            b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))),
            "tank={tank}: {:?}",
            b.queue
        );
        b.execute(&c).unwrap();
        assert_eq!(b.units[1].hp, if tank { 4 } else { 0 });
        assert!(b.units[0].hp > 0);
    }
}

#[test]
fn hunters_choose_the_less_exposed_flank_of_a_rifle_group() {
    let (c, mut b) = fixture(vec![
        hammer("hunter", [20, 20], 6),
        troop("rifle", true, [25, 20], 5, 1, 2, 2, 0),
        troop("crossfire", true, [25, 23], 30, 5, 2, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    let end = b
        .queue
        .iter()
        .find_map(|q| {
            if let Queued::Move { u: 0, end, .. } = q {
                Some(*end)
            } else {
                None
            }
        })
        .unwrap();
    assert!(cheb(end, b.units[2].cell()) > 2);
    b.execute(&c).unwrap();
    assert!(b.units[1].hp <= 0);
}

#[test]
fn a_ranged_counter_contains_infantry_without_global_army_superiority() {
    for artillery in [false, true] {
        let mut gun = troop(
            "gun",
            false,
            [20, 20],
            if artillery { 8 } else { 2 },
            if artillery { 6 } else { 2 },
            if artillery { 8 } else { 6 },
            2,
            if artillery { 0 } else { 11 },
        );
        if artillery {
            gun.id = 2015;
            gun.heavy = true;
        }
        let mut units = vec![gun];
        for n in 0..20 {
            units.push(troop(
                &format!("rifle-{n}"),
                true,
                [31 + n / 10, 15 + n % 10],
                5,
                1,
                2,
                2,
                0,
            ));
        }
        // A stronger army on the far flank must not prevent this gun from
        // containing the nearby infantry it can actually counter.
        let mut tank = troop("remote_tank", true, [50, 50], 100, 20, 3, 2, 0);
        tank.heavy = true;
        tank.id = 2011;
        units.push(tank);
        let (c, mut b) = fixture(units);
        let map = b.collisions(&c);
        let mut planner = Planner::new(&b, &map, b.own());
        assert!(!planner.has_superiority(), "artillery={artillery}");
        let Some(Plan::Move(0, route)) = planner.territory() else {
            panic!("No local containment for artillery={artillery}");
        };
        assert!(route.last().unwrap()[0] > 20);
        assert_eq!(planner.incoming(0, *route.last().unwrap(), None), 0);
        b.tactical_pvp_turn(&c);
        assert!(matches!(b.queue.front(), Some(Queued::Move { u: 0, .. })));
    }
}

#[test]
fn local_containment_respects_superior_enemy_health_range_and_damage() {
    let (c, mut b) = fixture(vec![
        troop("gun", false, [20, 20], 2, 2, 6, 2, 11),
        troop("upgraded_rifle", true, [28, 20], 30, 5, 4, 3, 0),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert!(!planner.local_containment(0, [22, 20]));
    assert!(planner.territory().is_none());
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue.is_empty(),
        "The detour fallback ignored the losing matchup: {:?}",
        b.queue
    );
}

#[test]
fn support_catches_up_with_an_advanced_gun_and_then_stops_repositioning() {
    let (c, mut b) = fixture(vec![
        troop("gun", false, [26, 20], 4, 2, 6, 2, 11),
        hammer("screen", [15, 20], 6),
        troop("rifle", true, [33, 20], 5, 1, 2, 2, 0),
    ]);
    for _ in 0..5 {
        let map = b.collisions(&c);
        let Some(Plan::Move(i, route)) = Planner::new(&b, &map, b.own()).reinforce_guns() else {
            break;
        };
        assert_eq!(i, 1);
        let end = *route.last().unwrap();
        assert!(cheb(end, b.units[0].cell()) < b.units[1].distance_to(&b.units[0]));
        b.units[1].x = end[0] as f64;
        b.units[1].y = end[1] as f64;
    }
    assert!(b.units[1].distance_to(&b.units[0]) <= 3);
    let map = b.collisions(&c);
    assert!(Planner::new(&b, &map, b.own()).reinforce_guns().is_none());
}

#[test]
fn two_active_guns_do_not_call_the_same_supporter_back_and_forth() {
    let (c, mut b) = fixture(vec![
        troop("west-gun", false, [20, 20], 4, 2, 6, 2, 11),
        troop("east-gun", false, [40, 20], 4, 2, 6, 2, 11),
        hammer("west-support", [12, 20], 6),
        hammer("east-support", [32, 20], 6),
        troop("west-raider", true, [26, 20], 5, 1, 2, 2, 0),
        troop("east-raider", true, [46, 20], 5, 1, 2, 2, 0),
    ]);
    let mut seen = BTreeSet::new();
    for _ in 0..12 {
        let formation = [b.units[2].cell(), b.units[3].cell()];
        assert!(
            seen.insert(formation),
            "Support began patrolling: {formation:?}"
        );
        let map = b.collisions(&c);
        let Some(Plan::Move(i, route)) = Planner::new(&b, &map, b.own()).reinforce_guns() else {
            assert!(b.units[2].distance_to(&b.units[0]) <= 3);
            assert!(b.units[3].distance_to(&b.units[1]) <= 3);
            return;
        };
        let end = *route.last().unwrap();
        assert!(Battle::free(&map, end));
        b.units[i].x = end[0] as f64;
        b.units[i].y = end[1] as f64;
    }
    panic!("Support never settled near its guns");
}

#[test]
fn the_whole_squad_advances_instead_of_alternating_hunt_and_support_orders() {
    for (rifle_hp, front, rotation) in [5, 10, 15].into_iter().flat_map(|hp| {
        [28, 33]
            .into_iter()
            .flat_map(move |front| (0..4).map(move |r| (hp, front, r)))
    }) {
        let rotate = |mut p: [i32; 2]| {
            for _ in 0..rotation {
                p = [60 - p[1], p[0]];
            }
            p
        };
        let mut units = vec![
            troop("gun", false, rotate([20, 20]), 4, 2, 5, 2, 11),
            troop("screen", false, rotate([20, 17]), 6, 3, 1, 5, 10),
        ];
        for n in 0..20 {
            units.push(troop(
                &format!("rifle-{n}"),
                true,
                rotate([front + n / 5, 17 + n % 5]),
                rifle_hp,
                1,
                2,
                2,
                0,
            ));
        }
        let (c, mut b) = fixture(units);
        b.pvp.as_mut().unwrap().attackers =
            b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
        let mut seen = BTreeSet::new();
        let mut trace = Vec::new();
        let mut gun_advanced = false;
        for _ in 0..32 {
            let formation: Vec<_> = b.units.iter().map(|u| (u.cell(), u.hp)).collect();
            assert!(
                seen.insert(formation),
                "hp={rifle_hp} front={front} rotation={rotation}, repeated formation: {trace:?}"
            );
            b.tactical_pvp_turn(&c);
            trace.push(format!("{:?}", b.queue));
            if b.queue.is_empty() {
                break;
            }
            b.execute(&c).unwrap();
            gun_advanced |= b.units[0].distance_to(&b.units[2]) < front - 20;
        }
        assert!(
            gun_advanced,
            "hp={rifle_hp} front={front} rotation={rotation}, gun never joined the front: {trace:?}"
        );
        assert!(
            b.units.iter().skip(2).any(|u| u.hp < rifle_hp),
            "Squad never reached firing contact: {trace:?}"
        );
    }
}

#[test]
fn a_supported_sniper_can_take_a_safe_detour_to_the_infantry_front() {
    for (attack, range, speed, artillery) in [(2, 5, 2, false), (3, 5, 2, false), (6, 8, 1, true)] {
        let mut gun = troop(
            "gun",
            false,
            [20, 20],
            4,
            attack,
            range,
            speed,
            if artillery { 0 } else { 11 },
        );
        if artillery {
            gun.id = 2015;
            gun.heavy = true;
        }
        let mut units = vec![gun, troop("screen", false, [20, 17], 6, 3, 1, 5, 10)];
        for n in 0..20 {
            units.push(troop(
                &format!("rifle-{n}"),
                true,
                [33 + n / 5, 17 + n % 5],
                15,
                1,
                2,
                2,
                0,
            ));
        }
        units.push(building("central-building", [26, 20], 6, 9));
        let (c, mut b) = fixture(units);
        b.pvp.as_mut().unwrap().attackers =
            b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
        let mut seen = BTreeSet::new();
        let mut trace = Vec::new();
        let mut engaged = false;
        for _ in 0..32 {
            let positions = [b.units[0].cell(), b.units[1].cell()];
            assert!(
                seen.insert(positions),
                "attack={attack} speed={speed}: squad repeated its detour: {trace:?}"
            );
            b.tactical_pvp_turn(&c);
            trace.push(format!("{:?}", b.queue));
            if b.queue.is_empty() {
                break;
            }
            b.execute(&c).unwrap();
            if b.units.iter().skip(2).take(20).any(|u| u.hp < 15) {
                engaged = true;
                break;
            }
        }
        assert!(
            engaged,
            "attack={attack} speed={speed}: gun did not reach the front around the building: {trace:?}"
        );
    }
}

#[test]
fn a_free_hunter_is_not_recalled_while_approaching_an_enemy_sniper() {
    let (c, mut b) = fixture(vec![
        troop("gun", false, [20, 20], 4, 2, 5, 2, 11),
        troop("hunter", false, [25, 20], 6, 3, 1, 5, 10),
        troop("enemy-gun", true, [36, 20], 10, 1, 6, 2, 11),
    ]);
    let mut trace = Vec::new();
    for _ in 0..20 {
        let map = b.collisions(&c);
        assert!(Planner::new(&b, &map, b.own()).reinforce_guns().is_none());
        let old = b.units[1].distance_to(&b.units[2]);
        b.tactical_pvp_turn(&c);
        trace.push(format!("{:?}", b.queue));
        b.execute(&c).unwrap();
        if b.units[2].hp < 10 {
            return;
        }
        assert!(
            b.units[1].distance_to(&b.units[2]) <= old,
            "Hunter was called back: {:?}",
            b.log
        );
    }
    panic!("Squad never attacked its target: {trace:?}");
}

#[test]
fn rifles_can_take_a_survivable_wound_to_set_up_joint_lethal_fire() {
    let (c, mut b) = fixture(vec![
        troop("rifle", false, [20, 20], 6, 3, 2, 2, 0),
        troop("support", false, [22, 22], 6, 2, 2, 2, 0),
        troop("raider", true, [24, 20], 5, 2, 2, 2, 0),
    ]);
    let map = b.collisions(&c);
    let Some(Plan::Move(i, route)) = Planner::new(&b, &map, b.own()).counterpressure() else {
        panic!("Rifle refused a winning joint countershot");
    };
    let end = *route.last().unwrap();
    assert_eq!(i, 0);
    assert!(cheb(end, b.units[2].cell()) <= 2);
    assert!(Battle::free(&map, end));
    b.tactical_pvp_turn(&c);
    b.execute(&c).unwrap();
    assert!(b.player_attack(&c, 2, 0).unwrap());
    assert_eq!(b.units[0].hp, 4);
    assert!(b.units[2].hp <= 0);
}

#[test]
fn bounded_followup_matches_the_full_attack_search_with_crossfire_and_obstacles() {
    for elite in [false, true] {
        for blocked in [false, true] {
            let mut units = vec![
                hammer("hunter", [20, 20], 6),
                troop("gun", false, [19, 20], 4, 2, 6, 2, 11),
                troop("support", false, [22, 23], 7, 3, 3, 2, 0),
                troop("raider", true, [25, 20], 9, 2, 2, 2, 0),
                troop("near", true, [20, 21], 5, 2, 1, 2, 0),
            ];
            if elite {
                units.push(troop("sniper", true, [25, 23], 2, 3, 6, 2, 11));
            }
            if blocked {
                units.push(building("wall", [23, 20], 1, 9));
            }
            let (c, b) = fixture(units);
            let map = b.collisions(&c);
            let planner = Planner::new(&b, &map, b.own());
            let exhaustive = planner
                .attack_options(false)
                .iter()
                .map(|s| hit_value(&b.units[s.target], s.damage))
                .max()
                .unwrap_or(0);
            assert_eq!(
                planner.followup_hit(),
                exhaustive,
                "elite={elite} blocked={blocked}"
            );
        }
    }
}

fn breach_fixture(hp: i32) -> (Config, Battle) {
    let mut wall = building("wall", [22, 20], 1, 11);
    wall.hp = hp;
    wall.hp_max = hp;
    fixture(
        vec![
            troop("gun", false, [19, 20], 2, 1, 5, 2, 11),
            hammer("raider", [25, 20], 9),
            wall,
            troop("rifle", true, [24, 21], 10, 1, 2, 2, 0),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, mut u)| {
            if i == 1 {
                u.own = true;
                u.enemy = false;
                u.fraction = "player".into();
            }
            u
        })
        .collect(),
    )
}

#[test]
fn a_gun_anticipates_a_breakable_wall_but_not_an_indestructible_charge_lane() {
    for hp in [1, 100] {
        let (c, mut b) = breach_fixture(hp);
        let map = b.collisions(&c);
        let mut planner = Planner::new(&b, &map, b.own());
        assert_eq!(planner.incoming(0, b.units[0].cell(), None), 0);
        assert_eq!(
            planner.breach_risk(0, b.units[0].cell()) >= b.units[0].hp,
            hp == 1
        );
        if hp == 1 {
            assert!(planner.retreat(0, 5).is_some());
            b.tactical_pvp_turn(&c);
            assert!(
                b.queue
                    .iter()
                    .any(|q| matches!(q, Queued::Move { u: 0, .. })),
                "{:?}",
                b.queue
            );
        }
    }
}

#[test]
fn destroying_cover_opens_the_charge_lane_before_the_defender_decides() {
    let (c, mut b) = breach_fixture(1);
    let old = b.units[0].cell();
    assert!(b.player_attack(&c, 3, 2).unwrap());
    assert!(b.units[2].damaged);
    assert_ne!(
        b.units[0].cell(),
        old,
        "Gun did not leave the newly opened lane: {:?}",
        b.log
    );
    let map = b.collisions(&c);
    assert!(Planner::new(&b, &map, b.own()).incoming(0, b.units[0].cell(), None) < b.units[0].hp);
}

#[test]
fn the_mobile_phase_keeps_two_guards_near_its_own_gun() {
    let (c, b) = fixture(vec![
        troop("gun", false, [20, 20], 4, 2, 6, 2, 11),
        hammer("near-a", [18, 20], 6),
        hammer("near-b", [20, 18], 6),
        hammer("hunter-a", [15, 24], 6),
        hammer("hunter-b", [15, 26], 6),
        troop("raider", true, [33, 25], 3, 2, 1, 5, 10),
        troop("rifle", true, [30, 24], 5, 1, 2, 2, 0),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    let held = planner.screen_reserves();
    assert_eq!(held, BTreeSet::from([1, 2]));
    assert!(!planner.charge_may_target(3, 6));
    if let Some(Plan::Move(i, route)) = planner.hunt_counter() {
        assert!(!held.contains(&i) || planner.near_own_gun(*route.last().unwrap()));
    }
    if let Some(Plan::Move(i, route)) = planner.territory() {
        assert!(!held.contains(&i) || planner.near_own_gun(*route.last().unwrap()));
    }
}

#[test]
#[ignore = "manual timing of ranged containment, support and breakable charge barriers"]
fn coordinated_garrison_timing() {
    let mut units = Vec::new();
    for n in 0..20 {
        let p = [18 + n / 5, 18 + n % 5 * 2];
        units.push(if n % 4 == 0 {
            troop(&format!("gun-{n}"), false, p, 4, 3, 6, 2, 11)
        } else {
            hammer(&format!("guard-{n}"), p, 7)
        });
        let p = [27 + n / 5, 18 + n % 5 * 2];
        units.push(if n % 2 == 0 {
            let mut u = hammer(&format!("raider-{n}"), p, 7);
            u.own = true;
            u.enemy = false;
            u.fraction = "player".into();
            u
        } else {
            troop(&format!("raider-{n}"), true, p, 7, 2, 3, 2, 0)
        });
    }
    for y in [17, 22, 27] {
        let mut wall = building(&format!("wall-{y}"), [24, y], 3, 3);
        wall.hp = 1;
        units.push(wall);
    }
    let (c, b) = fixture(units);
    let mut times = Vec::new();
    for _ in 0..12 {
        let mut run = b.clone();
        let start = std::time::Instant::now();
        run.tactical_pvp_turn(&c);
        times.push(start.elapsed().as_secs_f64() * 1000.);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "Coordinated PvP AI 20v20: median={:.2}ms max={:.2}ms",
        times[6], times[11]
    );
}
