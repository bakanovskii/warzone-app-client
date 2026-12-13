fn screened_standoff(crossfire: bool) -> (Config, Battle) {
    let mut units = vec![
        troop("guard-0", false, [22, 20], 6, 4, 1, 5, 10),
        troop("guard-1", false, [22, 18], 6, 4, 1, 5, 10),
        troop("guard-2", false, [22, 22], 6, 4, 1, 5, 10),
        troop("guard-3", false, [18, 18], 6, 4, 1, 5, 10),
        troop("guard-4", false, [18, 22], 6, 4, 1, 5, 10),
        troop("gun-0", false, [20, 20], 2, 1, 6, 2, 11),
        troop("gun-1", false, [20, 24], 2, 1, 6, 2, 11),
        troop("intruder", true, [27, 20], 4, 4, 1, 4, 10),
        troop("reserve-intruder", true, [34, 27], 4, 4, 1, 4, 10),
    ];
    for (n, p) in [[29, 18], [29, 20], [29, 22], [30, 20]]
        .into_iter()
        .enumerate()
    {
        units.push(troop(
            &format!("enemy-gun-{n}"),
            true,
            [p[0] + if crossfire { 0 } else { 8 }, p[1]],
            2,
            1,
            6,
            2,
            11,
        ));
    }
    let (c, mut b) = fixture(units);
    b.pvp.as_mut().unwrap().attackers = b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
    (c, b)
}

#[test]
fn mobile_screen_kills_a_staging_counter_despite_four_remaining_enemy_snipers() {
    let (c, mut b) = screened_standoff(false);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert!(
        !planner.threatens_gun(7),
        "Intruder should still be outside the guns' immediate charge radius"
    );
    assert!(planner.has_ranged_attackers());
    assert!(planner.charge_may_target(0, 7));
    assert!(
        planner
            .attack_options(true)
            .iter()
            .any(|s| s.target == 7 && s.damage >= b.units[7].hp)
    );
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue.iter().any(|q| matches!(q, Queued::Attack(_, 7))),
        "Screen chased distant guns instead of stopping their counter: {:?}",
        b.queue
    );
    b.execute(&c).unwrap();
    assert!(b.units[7].hp <= 0);
    assert!((5..7).all(|i| b.units[i].hp == 2));
}

#[test]
fn a_numerically_superior_screen_can_trade_for_a_counter_while_preserving_reserves() {
    let (c, mut b) = screened_standoff(true);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    let shots = planner.attack_options(true);
    let candidates: Vec<_> = shots
        .iter()
        .filter(|s| s.target == 7 && s.damage >= b.units[7].hp)
        .collect();
    assert!(!candidates.is_empty());
    assert!(candidates.iter().all(|s| s.risk >= b.units[s.actor].hp));
    assert!(candidates.iter().any(|s| planner.counter_intercept_ok(s)));
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue.iter().any(|q| matches!(q, Queued::Attack(_, 7))),
        "A protected counter trade was rejected: {:?}",
        b.queue
    );
}

#[test]
fn a_commando_and_sniper_finish_a_wounded_attacker_after_it_kills_the_other_sniper() {
    for hp in [6, 7] {
        let mut tank = troop("tank", true, [32, 21], 12, 5, 3, 2, 7);
        tank.id = 2011;
        tank.heavy = true;
        let mut hq = building("hq", [20, 27], 3, 3);
        hq.id = 1000;
        let (c, mut b) = fixture(vec![
            troop("front-sniper", false, [24, 20], 1, 2, 5, 2, 11),
            troop("screen", false, [21, 20], 2, 2, 1, 5, 10),
            troop("support-sniper", false, [21, 24], 1, 2, 5, 2, 11),
            troop("reserve", false, [21, 18], 2, 2, 1, 5, 10),
            troop("raider", true, [29, 20], hp, 6, 1, 6, 10),
            tank,
            hq,
        ]);
        b.units[4].hp_max = 7;
        assert!(
            b.player_attack_at(&c, 4, 0, [25 - OFFSET, 20 - OFFSET])
                .unwrap()
        );
        assert!(b.units[0].hp <= 0);
        if hp == 6 {
            assert!(
                b.units[4].hp <= 0,
                "Missed a combined kill: {:?}",
                b.visuals
            );
            assert!(b.visuals.iter().any(|v| matches!(
                v,
                VisualEvent::Attack { uid, target, damage: 4, .. }
                    if uid == "support-sniper" && target == "raider"
            )));
        } else {
            assert!(b.units[4].hp > 0, "Six damage killed a seven-HP attacker");
        }
    }
}

#[test]
fn a_counter_interception_does_not_spend_the_last_mobile_screen_in_crossfire() {
    let (c, mut b) = screened_standoff(true);
    for i in 1..5 {
        b.units[i].hp = 0;
    }
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    let shots = planner.attack_options(true);
    assert!(
        shots
            .iter()
            .any(|s| s.actor == 0 && s.target == 7 && s.damage >= b.units[7].hp)
    );
    assert!(
        shots
            .iter()
            .filter(|s| s.actor == 0 && s.target == 7)
            .all(|s| !planner.counter_intercept_ok(s))
    );
    b.tactical_pvp_turn(&c);
    assert!(
        !b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 7))),
        "The last mobile screen was sacrificed: {:?}",
        b.queue
    );
}

#[test]
fn upgraded_counters_can_be_wounded_safely_without_unlocking_random_rifle_charges() {
    for health in [5, 8, 12] {
        for attack in [2, 3] {
            let (c, mut b) = screened_standoff(false);
            b.units[7].hp = health;
            b.units[7].hp_max = health;
            for i in 0..5 {
                b.units[i].attack = attack;
            }
            let map = b.collisions(&c);
            let planner = Planner::new(&b, &map, b.own());
            assert!(planner.has_ranged_attackers() && !planner.threatens_gun(7));
            assert!(
                planner
                    .attack_options(true)
                    .iter()
                    .any(|s| s.target == 7 && s.damage < health && s.risk < b.units[s.actor].hp),
                "Safe counterfire was blocked for upgraded health={health}, attack={attack}"
            );
        }
    }
}

#[test]
#[ignore = "manual timing of five screening hunters and two guns versus four guns and two counters"]
fn screened_standoff_timing() {
    let (c, b) = screened_standoff(true);
    let mut times = Vec::new();
    for _ in 0..20 {
        let mut run = b.clone();
        let start = std::time::Instant::now();
        run.tactical_pvp_turn(&c);
        times.push(start.elapsed().as_secs_f64() * 1000.);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "Screened standoff AI: median={:.2}ms max={:.2}ms",
        times[10], times[19]
    );
}
