#[test]
fn positional_pressure_settles_instead_of_patrolling_against_a_stationary_enemy() {
    let (c, mut b) = fixture(vec![
        troop("guard", false, [20, 20], 10, 2, 3, 2, 0),
        troop("raider", true, [28, 20], 10, 1, 2, 2, 0),
    ]);
    let mut visited = BTreeSet::from([b.units[0].cell()]);
    for _ in 0..24 {
        let map = b.collisions(&c);
        let Some(Plan::Move(i, route)) = Planner::new(&b, &map, b.own()).territory() else {
            return;
        };
        let end = *route.last().unwrap();
        assert!(visited.insert(end), "Patrol returned to {end:?}");
        b.units[i].x = end[0] as f64;
        b.units[i].y = end[1] as f64;
    }
    panic!("Pressure never settled");
}

#[test]
fn a_sniper_closes_on_two_separated_rifles_from_their_shared_firing_sector() {
    let (c, mut b) = fixture(vec![
        troop("sniper", false, [20, 20], 4, 2, 5, 2, 11),
        troop("north", true, [26, 16], 5, 1, 2, 2, 0),
        troop("south", true, [26, 24], 5, 1, 2, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
        panic!("Sniper did not set up a fork")
    };
    assert!(
        b.units[1..].iter().all(|u| cheb(*end, u.cell()) <= 5),
        "Only one rifle threatened from {end:?}"
    );
    b.execute(&c).unwrap();
    // One target spends its activation escaping; the other remains exposed.
    assert!(b.player_move(&c, 1, [28 - OFFSET, 16 - OFFSET]).unwrap());
    assert_eq!(b.units[1].cell(), [28, 16]);
    assert_eq!(b.units[2].hp, 1, "Sniper missed the target left behind");
}

#[test]
fn outmatched_pressure_does_not_spend_most_health_just_to_reenter_contact() {
    let (c, b) = fixture(vec![
        troop("guard", false, [20, 20], 4, 2, 2, 2, 0),
        troop("first", true, [24, 20], 9, 3, 2, 2, 0),
        troop("second", true, [26, 20], 9, 3, 2, 2, 0),
        troop("third", true, [26, 21], 9, 3, 2, 2, 0),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    if let Some(Plan::Move(i, route)) = planner.territory() {
        let end = *route.last().unwrap();
        assert_eq!(
            planner.incoming(i, end, None),
            0,
            "Unsafe re-entry at {end:?}"
        );
    }
}

#[test]
fn pressure_faces_the_invasion_in_every_direction_instead_of_circling_the_hq() {
    for rotation in 0..4 {
        let rotate = |mut p: [i32; 2]| {
            for _ in 0..rotation {
                p = [80 - p[1], p[0]];
            }
            p
        };
        let mut hq = building("hq", [40, 40], 4, 4);
        hq.id = 1000;
        let (c, mut b) = fixture(vec![
            troop("guard", false, rotate([40, 46]), 10, 2, 3, 2, 0),
            troop("raider", true, rotate([40, 28]), 7, 1, 2, 2, 0),
            hq,
        ]);
        b.pvp.as_mut().unwrap().attackers.push("raider".into());
        let front = [b.units[1].cell()[0] - 40, b.units[1].cell()[1] - 40];
        for _ in 0..3 {
            let map = b.collisions(&c);
            let Some(Plan::Move(i, route)) = Planner::new(&b, &map, b.own()).territory() else {
                panic!("Stopped behind the HQ facing {rotation}");
            };
            let start = b.units[i].cell();
            let end = *route.last().unwrap();
            assert!(
                (end[0] - start[0]) * front[0] + (end[1] - start[1]) * front[1] > 0,
                "Wrong front facing {rotation}: {start:?} -> {end:?}"
            );
            assert!(route.iter().skip(1).all(|&p| Battle::free(&map, p)));
            b.units[i].x = end[0] as f64;
            b.units[i].y = end[1] as f64;
        }
    }
}

#[test]
fn an_outmatched_sniper_waits_for_safe_firing_contact_and_deals_damage() {
    let mut sniper = troop("sniper", false, [20, 20], 1, 2, 5, 2, 11);
    sniper.hp_max = 3;
    let (c, mut b) = fixture(vec![
        sniper,
        troop("first", true, [29, 18], 9, 2, 2, 2, 0),
        troop("second", true, [29, 22], 9, 2, 2, 2, 0),
        troop("third", true, [31, 20], 9, 2, 2, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(b.queue.is_empty());
    for x in [27, 25] {
        assert!(b.player_move(&c, 1, [x - OFFSET, 18 - OFFSET]).unwrap());
        assert_eq!(b.units[0].cell(), [20, 20]);
    }
    assert!(
        b.units[1].hp < 9,
        "Sniper did not fire when the enemy approached"
    );
}

#[test]
fn several_guards_stop_repositioning_instead_of_trading_the_same_cells() {
    let (c, mut b) = fixture(vec![
        troop("left", false, [20, 19], 7, 2, 3, 2, 0),
        troop("right", false, [20, 23], 5, 1, 2, 2, 0),
        troop("north", true, [28, 18], 7, 1, 2, 2, 0),
        troop("south", true, [28, 24], 7, 1, 2, 2, 0),
    ]);
    let mut seen = BTreeSet::new();
    for _ in 0..40 {
        let positions = vec![b.units[0].cell(), b.units[1].cell()];
        assert!(
            seen.insert(positions.clone()),
            "Repeated formation {positions:?}"
        );
        let map = b.collisions(&c);
        let Some(Plan::Move(i, route)) = Planner::new(&b, &map, b.own()).territory() else {
            return;
        };
        let p = *route.last().unwrap();
        b.units[i].x = p[0] as f64;
        b.units[i].y = p[1] as f64;
    }
    panic!("The formation never settled");
}

#[test]
fn advancing_sniper_reduces_the_rifles_safe_escape_cells() {
    for range in [3, 5, 6] {
        let (c, mut b) = fixture(vec![
            troop("sniper", false, [20, 20], 3, 2, range, 2, 11),
            troop("rifle", true, [23 + range, 20], 5, 1, 2, 2, 0),
        ]);
        let map = b.collisions(&c);
        let escape = charge_field(&map, &b.units[1]);
        let options: Vec<_> = (1..127)
            .flat_map(|x| (1..127).map(move |y| [x, y]))
            .filter(|&p| {
                i32::from(escape[idx(p[0], p[1])]) <= b.units[1].speed
                    && (p == b.units[1].cell() || Battle::free(&map, p))
            })
            .collect();
        let before = options
            .iter()
            .filter(|&&p| cheb(p, b.units[0].cell()) > range)
            .count();
        b.tactical_pvp_turn(&c);
        let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
            panic!("No pressure for range={range}");
        };
        let after = options.iter().filter(|&&p| cheb(p, *end) > range).count();
        assert!(
            after < before,
            "Escape area did not shrink for range={range}: {before} -> {after}"
        );
    }
}
#[test]
fn superior_guards_hold_the_line_until_a_raider_can_reach_a_building_flank() {
    let (c, mut b) = fixture(vec![
        troop("gun", false, [21, 20], 9, 3, 5, 2, 11),
        troop("guard", false, [19, 25], 12, 3, 3, 3, 0),
        troop("raider", true, [44, 45], 7, 1, 2, 3, 0),
        building("warehouse", [24, 25], 3, 3),
    ]);
    b.pvp.as_mut().unwrap().attackers.push("raider".into());
    for _ in 0..3 {
        b.tactical_pvp_turn(&c);
        assert!(
            b.queue.is_empty(),
            "Guard chased a distant raider: {:?}",
            b.queue
        );
    }
    b.units[2].x = 27.;
    b.units[2].y = 25.;
    assert!(!Planner::new(&b, &b.collisions(&c), b.own()).holds_base_line());
    b.tactical_pvp_turn(&c);
    assert!(
        !b.queue.is_empty(),
        "No response when the raider approached the warehouse"
    );
}
