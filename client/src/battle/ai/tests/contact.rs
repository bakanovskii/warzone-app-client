fn contact_with_distant_hq(mut units: Vec<Unit>) -> (Config, Battle) {
    let mut headquarters = building("headquarters", [52, 24], 2, 2);
    headquarters.id = 1000;
    units.extend([
        headquarters,
        troop("distant-commando", false, [43, 20], 8, 3, 1, 5, 10),
        troop("distant-sniper", true, [51, 20], 8, 2, 6, 2, 11),
    ]);
    fixture(units)
}

#[test]
fn a_raider_threatening_two_guards_forces_the_more_valuable_squad_to_withdraw() {
    for high_value_first in [false, true] {
        let mut guards = vec![
            troop("sniper", false, [20, 20], 1, 1, 5, 2, 11),
            troop("commando", false, [20, 22], 4, 5, 1, 5, 10),
        ];
        if high_value_first {
            guards.reverse();
        }
        guards.push(troop("raider", true, [25, 21], 20, 5, 3, 2, 0));
        let (c, mut b) = fixture(guards);
        assert!(b.player_move(&c, 2, [23 - OFFSET, 21 - OFFSET]).unwrap());
        let saved = b.index("commando").unwrap();
        let sniper = b.index("sniper").unwrap();
        assert!(b.units[saved].distance_to(&b.units[2]) > b.units[2].distance);
        assert_eq!(b.units[sniper].cell(), [20, 20]);
    }
}

#[test]
fn outranged_sniper_withdraws_before_an_unrelated_counteradvance() {
    let (c, mut b) = fixture(vec![
        troop("short-sniper", false, [20, 20], 8, 2, 5, 2, 11),
        troop("long-sniper", true, [26, 20], 8, 2, 6, 2, 11),
        troop("outrider", false, [40, 20], 12, 4, 2, 2, 0),
        troop("target", true, [44, 20], 3, 2, 1, 5, 10),
    ]);
    let map = b.collisions(&c);
    assert!(matches!(
        Planner::new(&b, &map, b.own()).counterpressure(),
        Some(Plan::Move(2, _))
    ));
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue
            .iter()
            .any(|q| { matches!(q, Queued::Move { u: 0, end, .. } if cheb(*end, [26, 20]) > 6) }),
        "{:?}",
        b.queue
    );
}

#[test]
fn healthy_tank_leaves_unanswered_sniper_fire_before_taking_more_damage() {
    let mut tank = troop("tank", false, [20, 20], 14, 4, 3, 2, 7);
    tank.id = 2011;
    tank.heavy = true;
    let (c, mut b) =
        contact_with_distant_hq(vec![tank, troop("raider", true, [26, 20], 8, 2, 6, 2, 11)]);
    let after_hit = b.units[0].hp - b.units[1].damage_to(&b.units[0]);
    assert!(b.player_attack(&c, 1, 0).unwrap());
    assert_eq!(b.units[0].hp, after_hit);
    assert!(b.units[0].distance_to(&b.units[1]) > 6);
}

#[test]
fn hammer_withdraws_when_upgraded_artillery_outranges_its_charge() {
    let mut hammer = troop("hammer", false, [20, 20], 12, 3, 1, 6, 10);
    hammer.id = 2007;
    hammer.heavy = true;
    let mut gun = troop("sa-1000", true, [28, 20], 12, 5, 8, 1, 0);
    gun.id = 2015;
    gun.heavy = true;
    let (c, mut b) = fixture(vec![hammer, gun]);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue
            .iter()
            .any(|q| { matches!(q, Queued::Move { u: 0, end, .. } if cheb(*end, [28, 20]) > 8) }),
        "{:?}",
        b.queue
    );
}

#[test]
fn artillery_withdrawal_can_take_more_than_two_moves_when_the_guard_can_survive() {
    let mut tank = troop("tank", false, [20, 20], 21, 1, 3, 1, 7);
    tank.id = 2011;
    tank.heavy = true;
    let mut gun = troop("sa-1000", true, [25, 20], 12, 5, 8, 1, 0);
    gun.id = 2015;
    gun.heavy = true;
    let (c, mut b) = fixture(vec![tank, gun]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert!(planner.retreat(0, 5).is_none());
    drop(planner);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue
            .iter()
            .any(|q| { matches!(q, Queued::Move { u: 0, end, .. } if cheb(*end, [25, 20]) > 5) }),
        "{:?}",
        b.queue
    );
}

#[test]
fn wounded_tank_returns_fire_on_the_commando_that_charged_it() {
    let mut tank = troop("tank", false, [20, 20], 7, 4, 3, 2, 7);
    tank.id = 2011;
    tank.heavy = true;
    let (c, mut b) = contact_with_distant_hq(vec![
        tank,
        troop("commando", true, [24, 20], 8, 5, 1, 6, 10),
    ]);
    assert!(b.player_attack(&c, 1, 0).unwrap());
    assert_eq!(b.units[0].hp, 4);
    assert_eq!(b.units[1].hp, 4);
}

#[test]
fn sniper_fires_in_support_of_the_commando_under_immediate_pressure() {
    let (c, mut b) = contact_with_distant_hq(vec![
        troop("sniper", false, [20, 20], 5, 2, 5, 2, 11),
        troop("screen", false, [23, 20], 6, 2, 1, 4, 10),
        troop("raider", true, [27, 20], 10, 1, 2, 2, 0),
    ]);
    assert!(b.player_move(&c, 2, [25 - OFFSET, 20 - OFFSET]).unwrap());
    assert!(b.visuals.iter().any(|v| {
        matches!(v, VisualEvent::Attack { uid, target, .. } if uid == "sniper" && target == "raider")
    }), "{:?}", b.visuals);
}

#[test]
fn joint_volley_clears_a_threat_to_the_screen_before_it_withdraws() {
    let (c, mut b) = contact_with_distant_hq(vec![
        troop("sniper", false, [20, 20], 5, 2, 5, 2, 11),
        troop("screen", false, [23, 20], 5, 3, 1, 4, 10),
        troop("raider", true, [27, 20], 7, 3, 2, 2, 0),
    ]);
    assert!(b.player_move(&c, 2, [25 - OFFSET, 20 - OFFSET]).unwrap());
    assert!(b.units[2].hp <= 0, "{:?}", b.visuals);
    for defender in ["screen", "sniper"] {
        assert!(b.visuals.iter().any(|v| {
            matches!(v, VisualEvent::Attack { uid, target, .. } if uid == defender && target == "raider")
        }), "{defender}: {:?}", b.visuals);
    }
}

#[test]
fn sniper_takes_a_safe_firing_position_for_a_combined_volley() {
    let (c, mut b) = fixture(vec![
        troop("sniper", false, [20, 20], 2, 2, 5, 2, 11),
        troop("commando", false, [20, 24], 5, 3, 1, 5, 10),
        troop("bait", true, [20, 15], 15, 1, 1, 1, 0),
        troop("first", true, [26, 19], 7, 1, 3, 2, 0),
        troop("second", true, [26, 20], 7, 1, 3, 2, 0),
        troop("third", true, [26, 21], 7, 1, 3, 2, 0),
        troop("remote-sniper", true, [43, 34], 3, 2, 6, 2, 11),
    ]);
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
        panic!("No sniper advance: {:?}", b.queue);
    };
    assert!(
        b.units[3..6]
            .iter()
            .all(|u| (4..=5).contains(&cheb(*end, u.cell())))
    );
    let raid_hp = b.units[3..6].iter().map(|u| u.hp).sum::<i32>();
    b.execute(&c).unwrap();
    b.tactical_pvp_turn(&c);
    b.execute(&c).unwrap();
    assert_eq!(
        b.units[3..6].iter().map(|u| u.hp.max(0)).sum::<i32>(),
        raid_hp - 7
    );
}

#[test]
fn rifle_under_unanswered_fire_takes_first_step_of_a_two_turn_escape() {
    let (c, mut b) = fixture(vec![
        troop("rifle", false, [20, 20], 5, 1, 3, 2, 0),
        troop("sniper", true, [24, 20], 4, 2, 6, 2, 11),
    ]);
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
        panic!("Rifle stayed in range: {:?}", b.queue);
    };
    assert!(cheb(*end, [24, 20]) > 4);
    b.execute(&c).unwrap();
    assert!(b.player_attack(&c, 1, 0).unwrap());
    assert!(b.units[0].hp > 0 && b.units[0].distance_to(&b.units[1]) > 6);
}

#[test]
fn reserve_armor_moves_to_intercept_the_sniper_firing_on_infantry() {
    let mut armor = troop("tank", false, [18, 20], 12, 5, 3, 2, 7);
    armor.id = 2011;
    armor.heavy = true;
    let (c, mut b) = fixture(vec![
        armor,
        troop("pinned", false, [21, 20], 3, 1, 3, 2, 0),
        troop("sniper", true, [25, 20], 3, 2, 5, 2, 11),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    let Some(Plan::Move(0, route)) = planner.pursue_outranger(&[]) else {
        panic!("The tank did not start a survivable interception");
    };
    let end = *route.last().unwrap();
    assert!(cheb(end, [25, 20]) < 7 && route.len() <= 3);

    for _ in 0..3 {
        b.tactical_pvp_turn(&c);
        b.execute(&c).unwrap();
    }
    assert!(b.units[0].distance_to(&b.units[2]) <= b.units[0].distance);
}

#[test]
fn a_tank_leaves_free_fire_from_an_upgraded_short_range_guard() {
    let (c, mut battle) = fixture(vec![
        troop("trooper", false, [20, 20], 10, 1, 3, 2, 0),
        troop("upgraded-raider", true, [24, 20], 12, 4, 4, 2, 0),
    ]);
    battle.tactical_pvp_turn(&c);
    assert!(
        matches!(battle.queue.front(), Some(Queued::Move { u: 0, end, .. })
        if cheb(*end, [24,20]) > 4)
    );
}

#[test]
fn a_charge_that_loses_the_attacker_for_a_wound_does_not_force_a_retreat() {
    let (c, b) = fixture(vec![
        troop("gun", false, [20, 20], 10, 3, 5, 2, 11),
        troop("cover", false, [19, 20], 12, 6, 4, 2, 0),
        troop("commando", true, [25, 20], 4, 2, 1, 5, 10),
    ]);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert_eq!(planner.incoming(0, [20, 20], None), 2);
    assert_eq!(planner.actionable_fire(0), 0);
}

#[test]
fn a_withdrawing_screen_checks_the_new_charge_route_to_its_gun() {
    let mut raider = troop("hammer", true, [27, 20], 9, 5, 1, 6, 10);
    raider.heavy = true;
    let (c, b) = fixture(vec![
        troop("screen", false, [22, 20], 4, 1, 2, 2, 0),
        troop("gun", false, [20, 20], 2, 2, 5, 2, 11),
        raider,
        building("top-wall", [24, 19], 11, 1),
        building("bottom-wall", [24, 21], 11, 1),
    ]);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert!(!planner.charge_can_hit(2, 1, [20, 20], None));
    assert!(!planner.opens_charge_lane(0, [23, 20]));
    assert!(planner.opens_charge_lane(0, [22, 22]));
}
