#[test]
fn rear_guns_join_the_front_while_hunters_pursue_a_remote_sniper() {
    for artillery in [false, true] {
        let mut gun = troop(
            "gun",
            false,
            [20, 20],
            8,
            if artillery { 6 } else { 2 },
            if artillery { 8 } else { 5 },
            2,
            if artillery { 0 } else { 11 },
        );
        if artillery {
            gun.id = 2015;
            gun.heavy = true;
        }
        let mut units = vec![gun, troop("hunter", false, [25, 20], 6, 3, 1, 5, 10)];
        for n in 0..12 {
            units.push(troop(
                &format!("rifle-{n}"),
                true,
                [33 + n / 4, 18 + n % 4],
                10,
                1,
                2,
                2,
                0,
            ));
        }
        units.push(troop("remote-sniper", true, [40, 20], 8, 2, 6, 2, 11));
        let (c, mut b) = fixture(units);
        let mut trace = Vec::new();
        for _ in 0..6 {
            b.tactical_pvp_turn(&c);
            trace.push(format!("{:?}", b.queue));
            if b.queue.is_empty() {
                break;
            }
            b.execute(&c).unwrap();
            if b.units[0].cell() != [20, 20] {
                break;
            }
        }
        assert_ne!(
            b.units[0].cell(),
            [20, 20],
            "artillery={artillery}: ranged unit was starved by another squad's orders: {trace:?}"
        );
    }
}

fn unreachable_sniper_fixture() -> (Config, Battle) {
    fixture(vec![
        hammer("hunter", [20, 20], 6),
        troop("rifle", true, [22, 20], 25, 1, 2, 2, 0),
        troop("sniper", true, [26, 20], 10, 2, 6, 2, 11),
        building("sealed-wall", [24, 25], 1, 80),
    ])
}

#[test]
fn a_hunter_does_not_mistake_geometric_range_for_a_charge_through_a_wall() {
    let (c, mut b) = unreachable_sniper_fixture();
    b.units[0].speed = 5;
    assert_eq!(b.units[0].range(), b.units[2].range());
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert!(planner.attack_options(true).is_empty());
    assert!(
        planner.hunt_counter().is_none(),
        "Unreachable sniper created a false counterattack opportunity"
    );
}

#[test]
fn a_healthy_hunter_leaves_unanswered_fire_instead_of_waiting_for_critical_health() {
    let (c, mut b) = unreachable_sniper_fixture();
    let map = b.collisions(&c);
    assert!(Planner::new(&b, &map, b.own()).incoming(0, b.units[0].cell(), None) > 0);
    b.tactical_pvp_turn(&c);
    let end = b
        .queue
        .iter()
        .find_map(|q| match q {
            Queued::Move { u: 0, end, .. } => Some(*end),
            _ => None,
        })
        .unwrap_or_else(|| panic!("No useful withdrawal: {:?}", b.queue));
    assert_eq!(
        Planner::new(&b, &map, b.own()).incoming(0, end, None),
        0,
        "Hunter entered fire without being able to answer: {:?}",
        b.queue
    );
    b.execute(&c).unwrap();
    assert_eq!(b.units[0].hp, 6);
}

#[test]
fn a_mobile_screen_can_absorb_a_wound_while_its_sniper_returns_fire() {
    let (c, mut b) = fixture(vec![
        troop("gun", false, [20, 20], 4, 2, 6, 2, 11),
        hammer("screen", [24, 20], 6),
        troop("rifle", true, [26, 20], 10, 1, 2, 2, 0),
        troop("remote-sniper", true, [45, 45], 8, 2, 6, 2, 11),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 2))),
        "A speculative distant hunt displaced real covering fire: {:?}",
        b.queue
    );
    b.execute(&c).unwrap();
    assert!(b.units[2].hp < 10);
}

#[test]
fn a_minor_shot_elsewhere_does_not_permanently_starve_a_guns_safe_detour() {
    let mut tank = troop("durable-tank", true, [10, 40], 100, 1, 3, 2, 0);
    tank.id = 2011;
    tank.heavy = true;
    let mut units = vec![
        troop("gun", false, [20, 20], 8, 2, 5, 2, 11),
        troop("hunter", false, [25, 20], 6, 3, 1, 5, 10),
        troop("rear-rifle", false, [12, 40], 6, 1, 3, 2, 0),
        tank,
    ];
    for n in 0..12 {
        units.push(troop(
            &format!("rifle-{n}"),
            true,
            [33 + n / 4, 18 + n % 4],
            10,
            1,
            2,
            2,
            0,
        ));
    }
    units.push(troop("remote-sniper", true, [40, 20], 8, 2, 6, 2, 11));
    units.push(building("central-building", [26, 20], 6, 9));
    let (c, mut b) = fixture(units);
    b.pvp.as_mut().unwrap().attackers = b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
    let mut trace = Vec::new();
    for _ in 0..16 {
        b.tactical_pvp_turn(&c);
        trace.push(format!("{:?}", b.queue));
        let fired = b.queue.iter().any(|q| matches!(q, Queued::Attack(0, _)));
        if b.queue.is_empty() {
            break;
        }
        b.execute(&c).unwrap();
        if fired {
            return;
        }
    }
    panic!("An unrelated low-damage shot prevented the ranged squad joining the battle: {trace:?}");
}

#[test]
fn real_player_attacks_and_moves_do_not_create_an_idle_defender_cycle() {
    for hp in [5, 10, 20] {
        let mut units = vec![
            troop("gun", false, [20, 20], 6, 3, 6, 2, 11),
            hammer("hunter", [23, 18], 6),
            troop("support", false, [18, 22], 8, 2, 3, 2, 0),
        ];
        for n in 0..8 {
            units.push(troop(
                &format!("raider-{n}"),
                true,
                [31 + n / 4, 18 + n % 4],
                hp,
                1,
                2,
                2,
                0,
            ));
        }
        units.push(troop("far-scout", true, [45, 35], hp, 1, 2, 2, 0));
        let (c, mut b) = fixture(units);
        let mut seen = BTreeMap::new();
        for turn in 0..80 {
            if b.result.is_some() || b.own().is_empty() || (0..3).all(|i| b.units[i].hp <= 0) {
                break;
            }
            let before: Vec<_> = b.units.iter().map(|u| (u.cell(), u.hp)).collect();
            let guards: Vec<_> = (0..3).filter(|&i| b.units[i].hp > 0).collect();
            let own = b.own();
            let attack = own.iter().find_map(|&i| {
                guards
                    .iter()
                    .find(|&&j| b.units[i].distance_to(&b.units[j]) <= b.units[i].distance)
                    .map(|&j| (i, j))
            });
            let acted = if let Some((i, j)) = attack {
                b.player_attack(&c, i, j).unwrap()
            } else {
                let map = b.collisions(&c);
                let step = own
                    .iter()
                    .filter(|&&i| b.units[i].uid != "far-scout")
                    .find_map(|&i| {
                        let old = guards
                            .iter()
                            .map(|&j| b.units[i].distance_to(&b.units[j]))
                            .min()
                            .unwrap();
                        WAVE.iter()
                            .filter_map(|&(dx, dy)| {
                                let p = [b.units[i].cell()[0] + dx, b.units[i].cell()[1] + dy];
                                let gap = guards
                                    .iter()
                                    .map(|&j| cheb(p, b.units[j].cell()))
                                    .min()
                                    .unwrap();
                                (inside(p[0], p[1]) && Battle::free(&map, p) && gap < old)
                                    .then_some((gap, i, p))
                            })
                            .min()
                            .map(|(_, i, p)| (i, p))
                    });
                if let Some((i, p)) = step {
                    b.player_move(&c, i, p.map(|v| v - OFFSET)).unwrap()
                } else {
                    let i = *own
                        .iter()
                        .find(|&&i| b.units[i].uid == "far-scout")
                        .unwrap_or(&own[0]);
                    let p = [if b.units[i].cell()[0] == 45 { 46 } else { 45 }, 35];
                    b.player_move(&c, i, p.map(|v| v - OFFSET)).unwrap()
                }
            };
            assert!(
                acted,
                "Invalid scripted player action at hp={hp}, turn={turn}"
            );
            let defenders_moved = (0..3).any(|i| before[i].0 != b.units[i].cell());
            let after: Vec<_> = b.units.iter().map(|u| (u.cell(), u.hp)).collect();
            assert!(
                !defenders_moved || !seen.contains_key(&after),
                "hp={hp} turn={turn}: complete battle repeated without damage progress"
            );
            seen.insert(after, turn);
        }
    }
}
