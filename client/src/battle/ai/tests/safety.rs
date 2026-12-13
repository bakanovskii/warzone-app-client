#[test]
fn army_superiority_never_licenses_a_losing_sniper_advance() {
    let (c, b) = fixture(vec![
        troop("gun", false, [20, 20], 2, 1, 5, 2, 11),
        troop("reserve", false, [12, 15], 100, 20, 2, 2, 0),
        troop("improved-rifle", true, [28, 20], 8, 3, 2, 3, 0),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert!(planner.has_superiority());
    assert!(!planner.local_containment(0, [22, 20]));
    if let Some(Plan::Move(0, route)) = planner.territory_for(true) {
        let end = *route.last().unwrap();
        assert!(planner.local_containment(0, end) || planner.safe_ranged_approach(0, end));
        assert!(planner.incoming(0, end, None) < b.units[0].hp);
    }
    if let Some(Plan::Move(0, route)) = planner.advance(true) {
        let end = *route.last().unwrap();
        assert!(planner.local_containment(0, end) || planner.safe_ranged_approach(0, end));
        assert!(planner.incoming(0, end, None) < b.units[0].hp);
    }
}

#[test]
fn a_sniper_opens_space_before_a_durable_rifle_closes_for_a_lethal_shot() {
    for gap in [2, 3, 4] {
        let (c, mut b) = fixture(vec![
            troop("gun", false, [20, 20], 2, 1, 5, 2, 11),
            troop("improved-rifle", true, [20 + gap, 20], 8, 3, 2, 2, 0),
        ]);
        let map = b.collisions(&c);
        assert!(Planner::new(&b, &map, b.own()).gun_needs_space(0));
        b.tactical_pvp_turn(&c);
        let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
            panic!("gap={gap}: chose another nonlethal shot: {:?}", b.queue)
        };
        assert!(cheb(*end, b.units[1].cell()) > gap);
        b.execute(&c).unwrap();
        assert_eq!(b.units[1].hp, 8);
        assert_eq!(b.units[0].hp, 2);
    }
}

#[test]
fn ordinary_pursuit_requires_an_actual_walk_around_buildings() {
    let (c, b) = fixture(vec![
        troop("gun", false, [20, 20], 2, 1, 5, 2, 11),
        troop("rifle", true, [24, 20], 8, 3, 2, 2, 0),
        building("wall", [23, 20], 1, 15),
    ]);
    let map = b.collisions(&c);
    assert!(!Planner::new(&b, &map, b.own()).gun_needs_space(0));
}

#[test]
fn rescuing_exposed_mobile_guards_precedes_speculative_sniper_pressure() {
    let mut tank = troop("tank", false, [20, 23], 12, 3, 3, 2, 0);
    tank.id = 2009;
    tank.heavy = true;
    let (c, mut b) = fixture(vec![
        hammer("hammer", [20, 20], 7),
        tank,
        troop("guard-rifle", false, [20, 26], 8, 3, 2, 2, 0),
        troop("gun", false, [16, 24], 2, 1, 6, 2, 11),
        troop("raider-a", true, [23, 20], 30, 3, 3, 2, 0),
        troop("raider-b", true, [23, 23], 30, 3, 3, 2, 0),
        troop("raider-c", true, [23, 26], 30, 3, 3, 2, 0),
    ]);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert!((0..3).all(|i| planner.incoming(i, b.units[i].cell(), None) > 0));
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u, end, .. }) = b.queue.front() else {
        panic!("No rescue: {:?}", b.queue)
    };
    assert!(
        *u < 3,
        "An unrelated gun advance displaced a rescue: {:?}",
        b.queue
    );
    let planner = Planner::new(&b, &map, b.own());
    assert!(planner.incoming(*u, *end, None) < planner.incoming(*u, b.units[*u].cell(), None));
}

#[test]
fn a_safe_hunter_wounds_the_sniper_firing_at_hq_before_another_zoning_move() {
    let mut hq = building("hq", [20, 24], 3, 3);
    hq.id = 1000;
    let (c, mut b) = fixture(vec![
        troop("hunter", false, [21, 20], 7, 2, 1, 5, 10),
        troop("guard-sniper", false, [17, 24], 2, 1, 6, 2, 11),
        troop("hq-sniper", true, [26, 21], 3, 1, 6, 2, 11),
        hq,
        troop("rifle", true, [30, 24], 8, 1, 2, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 2))),
        "No HQ interception: {:?}",
        b.queue
    );
    b.execute(&c).unwrap();
    assert!(b.units[2].hp < 3);
    assert_eq!(b.units[0].hp, 7);
}

#[test]
fn a_hunter_approaches_the_hq_sniper_before_a_remote_guns_pressure_move() {
    let mut hq = building("hq", [20, 25], 3, 3);
    hq.id = 1000;
    let (c, mut b) = fixture(vec![
        troop("hunter", false, [20, 19], 7, 2, 1, 5, 10),
        troop("guard-sniper", false, [15, 25], 2, 1, 6, 2, 11),
        troop("hq-sniper", true, [27, 25], 3, 1, 6, 2, 11),
        hq,
    ]);
    b.tactical_pvp_turn(&c);
    let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
        panic!("Hunter was displaced by zoning: {:?}", b.queue)
    };
    assert!(cheb(*end, b.units[2].cell()) < 7);
}
