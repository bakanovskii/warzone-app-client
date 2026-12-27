#[test]
fn an_outranged_rifle_closes_far_enough_to_punish_a_one_cell_withdrawal() {
    let (c, mut b) = fixture(vec![
        troop("guard", false, [20, 20], 12, 3, 2, 2, 0),
        troop("raider", true, [23, 20], 7, 1, 3, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
        panic!("No pursuit: {:?}", b.queue)
    };
    assert_eq!(cheb(*end, b.units[1].cell()), 1);
    b.execute(&c).unwrap();
    assert!(b.player_move(&c, 1, [24 - OFFSET, 20 - OFFSET]).unwrap());
    assert!(
        b.units[1].hp < 7,
        "A single backward cell gave another unanswered shot"
    );
}

#[test]
fn an_outranged_rifle_rejects_a_losing_pursuit_and_leaves_unanswered_fire() {
    for hp in [3, 5, 8] {
        let (c, mut b) = fixture(vec![
            troop("guard", false, [20, 20], hp, 1, 2, 2, 0),
            troop("improved-raider", true, [23, 20], 20, 3, 4, 2, 0),
        ]);
        let map = b.collisions(&c);
        assert!(
            Planner::new(&b, &map, b.own())
                .pursue_outranger(&[])
                .is_none()
        );
        b.tactical_pvp_turn(&c);
        let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
            panic!("hp={hp}: remained under unanswered fire: {:?}", b.queue)
        };
        assert!(cheb(*end, b.units[1].cell()) > 4);
        b.execute(&c).unwrap();
        b.tactical_pvp_turn(&c);
        if let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() {
            assert!(
                cheb(*end, b.units[1].cell()) > 4,
                "Walked back into the losing exchange"
            );
        }
    }
}

#[test]
fn pursuit_accounts_for_crossfire_and_actual_routes() {
    let (c, b) = fixture(vec![
        troop("guard", false, [20, 20], 12, 3, 2, 2, 0),
        troop("raider", true, [23, 20], 7, 1, 3, 2, 0),
        troop("crossfire", true, [23, 22], 20, 6, 4, 2, 0),
    ]);
    let map = b.collisions(&c);
    assert!(
        Planner::new(&b, &map, b.own())
            .pursue_outranger(&[])
            .is_none()
    );
    let (c, b) = fixture(vec![
        troop("guard", false, [20, 20], 12, 3, 2, 2, 0),
        troop("raider", true, [23, 20], 7, 1, 3, 2, 0),
        building("wall", [21, 20], 1, 15),
    ]);
    let map = b.collisions(&c);
    assert!(
        Planner::new(&b, &map, b.own())
            .pursue_outranger(&[])
            .is_none()
    );
}

#[test]
fn st105_closes_on_an_upgraded_rifle_even_with_an_unrelated_shot_available() {
    for rear_skirmish in [false, true] {
        let mut tank = troop("st105", false, [20, 20], 10, 5, 3, 2, 7);
        tank.id = 2011;
        tank.heavy = true;
        let mut units = vec![tank, troop("rifle", true, [27, 20], 12, 5, 4, 3, 0)];
        if rear_skirmish {
            units.push(troop("rear-guard", false, [40, 41], 12, 1, 2, 2, 0));
            units.push(troop("rear-raider", true, [40, 43], 12, 1, 2, 2, 0));
        }
        let (c, mut b) = fixture(units);
        assert!(b.player_move(&c, 1, [24 - OFFSET, 20 - OFFSET]).unwrap());
        assert!(
            b.units[0].distance_to(&b.units[1]) < 3,
            "rear_skirmish={rear_skirmish}: {:?}",
            b.visuals,
        );
        assert!(b.player_attack(&c, 1, 0).unwrap());
        assert_eq!(b.units[1].hp, 7, "{:?}", b.visuals);
    }
}

#[test]
fn hyena_reaches_firing_range_and_finishes_two_snipers_if_it_can_survive() {
    let mut hyena = troop("hyena", false, [20, 20], 14, 4, 3, 3, 0);
    hyena.id = 2009;
    hyena.heavy = true;
    let (c, mut b) = fixture(vec![
        hyena,
        troop("near-sniper", true, [27, 19], 5, 2, 6, 3, 11),
        troop("second-sniper", true, [26, 20], 5, 2, 6, 3, 11),
    ]);
    assert!(b.player_move(&c, 1, [26 - OFFSET, 19 - OFFSET]).unwrap());
    assert!(b.units[0].distance_to(&b.units[1]) <= 3, "{:?}", b.visuals);
    for _ in 0..4 {
        let Some(i) = (1..=2).find(|&i| b.units[i].hp > 0) else {
            break;
        };
        assert!(b.player_attack(&c, i, 0).unwrap());
    }
    assert!(
        b.units[0].hp > 0 && b.units[1..].iter().all(|u| u.hp <= 0),
        "{:?}",
        b.units
    );
}

#[test]
fn hyena_finishes_the_nearer_sniper_under_survivable_covering_fire() {
    for hp in [14, 5] {
        let mut hyena = troop("hyena", false, [20, 20], hp, 4, 3, 3, 0);
        hyena.id = 2009;
        hyena.heavy = true;
        let (c, mut b) = fixture(vec![
            hyena,
            troop("near-sniper", true, [23, 20], 5, 2, 5, 3, 11),
            troop("second-sniper", true, [28, 20], 5, 2, 6, 3, 11),
        ]);
        assert!(b.player_move(&c, 2, [26 - OFFSET, 20 - OFFSET]).unwrap());
        if hp == 14 {
            assert_eq!(b.units[1].hp, 1, "{:?}", b.visuals);
            assert!(b.player_attack(&c, 2, 0).unwrap());
            assert!(b.units[1].hp <= 0);
        } else {
            assert_eq!(b.units[1].hp, 5);
            assert!(b.units[0].distance_to(&b.units[2]) > 6, "{:?}", b.visuals);
        }
    }
}

fn assault_vehicle(id: u32, hp: i32, attack: i32, range: i32, speed: i32) -> Unit {
    let mut armor = troop(
        "armor",
        false,
        [20, 20],
        hp,
        attack,
        range,
        speed,
        if id == 2011 { 7 } else { 0 },
    );
    armor.id = id;
    armor.heavy = true;
    armor
}

#[test]
fn isolated_st105_can_run_down_two_commandos_with_its_infantry_resistance() {
    let (config, mut battle) = fixture(vec![
        assault_vehicle(2011, 10, 5, 3, 2),
        troop("commando", true, [25, 20], 5, 4, 1, 5, 10),
        troop("second-commando", true, [25, 21], 5, 4, 1, 5, 10),
    ]);
    assert!(battle.skip(&config).unwrap());
    assert!(battle.units[0].distance_to(&battle.units[1]) <= 3);
    assert!(battle.player_attack(&config, 1, 0).unwrap());
    assert!(battle.units[1].hp <= 0 || battle.units[2].hp <= 0);
    assert!(battle.units[0].hp > 0);
}

#[test]
fn resistance_changes_whether_the_same_commando_can_stop_the_armor() {
    for id in [2009, 2011] {
        let (config, battle) = fixture(vec![
            assault_vehicle(id, 5, 4, 3, 2),
            troop("commando", true, [25, 20], 4, 6, 1, 5, 10),
        ]);
        let map = battle.collisions(&config);
        let mut planner = Planner::new(&battle, &map, battle.own());
        assert_eq!(
            matches!(planner.armored_assault(&[], None), Some(Plan::Move(0, _))),
            id == 2011
        );
    }
}

#[test]
fn hyena_uses_its_upgraded_range_and_damage_against_heavy_targets() {
    for (target_id, target_hp, target_attack, target_range, ability) in
        [(2007, 6, 5, 1, 10), (2011, 7, 5, 5, 7)]
    {
        for (hp, attack, range, expected) in [(9, 4, 4, false), (13, 7, 4, true), (13, 7, 2, false)]
        {
            let mut target = troop(
                "target",
                true,
                [26, 20],
                target_hp,
                target_attack,
                target_range,
                6,
                ability,
            );
            target.id = target_id;
            target.heavy = true;
            let (config, battle) =
                fixture(vec![assault_vehicle(2009, hp, attack, range, 3), target]);
            let map = battle.collisions(&config);
            let mut planner = Planner::new(&battle, &map, battle.own());
            let advance = planner.armored_assault(&[], None);
            assert_eq!(
                advance.is_some(),
                expected,
                "target={target_id} HP={hp} attack={attack} range={range}"
            );
            if let Some(Plan::Move(0, route)) = advance {
                assert!(cheb(*route.last().unwrap(), battle.units[1].cell()) <= range);
            }
        }
    }
}

#[test]
fn armor_rejects_a_blocked_or_lethal_approach_to_a_sniper() {
    for blocked in [false, true] {
        let mut units = vec![
            assault_vehicle(2009, 9, 4, 4, 3),
            troop(
                "sniper",
                true,
                [26, 20],
                4,
                if blocked { 2 } else { 6 },
                5,
                2,
                11,
            ),
        ];
        if blocked {
            units.push(building("wall", [21, 20], 1, 11));
        } else {
            units.push(troop("second-sniper", true, [26, 21], 4, 6, 5, 2, 11));
        }
        let (config, battle) = fixture(units);
        let map = battle.collisions(&config);
        let mut planner = Planner::new(&battle, &map, battle.own());
        assert!(planner.armored_assault(&[], None).is_none());
    }
}

#[test]
fn armor_leaves_unanswered_fire_even_with_an_unrelated_shot_available() {
    let (config, mut battle) = fixture(vec![
        assault_vehicle(2011, 9, 3, 3, 2),
        troop("long-rifle", true, [24, 20], 14, 8, 4, 2, 0),
        troop("bait", true, [22, 20], 12, 1, 1, 1, 0),
    ]);
    assert!(battle.skip(&config).unwrap());
    assert!(
        battle.units[0].distance_to(&battle.units[1]) > 4,
        "{:?}",
        battle.visuals
    );
    assert_eq!(battle.units[2].hp, 12);
}
