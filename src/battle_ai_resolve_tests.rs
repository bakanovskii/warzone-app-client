fn hammer(uid: &str, p: [i32; 2], hp: i32) -> Unit {
    let mut u = troop(uid, false, p, hp, 5, 1, 6, 10);
    u.id = 2007;
    u.heavy = true;
    u.hp_max = 6;
    u
}

#[test]
fn hammers_use_joint_counterfire_instead_of_saving_one_and_losing_the_other() {
    let (c, mut b) = fixture(vec![
        hammer("wounded", [20, 20], 2),
        troop("scout", true, [21, 20], 8, 4, 1, 5, 10),
        hammer("partner", [21, 21], 6),
        {
            let mut support = troop("armour_support", true, [24, 20], 2, 3, 3, 2, 0);
            support.heavy = true;
            support.id = 2009;
            support
        },
        troop("protected_sniper", false, [18, 20], 2, 2, 5, 2, 11),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue
            .iter()
            .any(|q| matches!(q, Queued::Attack(0 | 2, 1))),
        "Joint lethal reply missed: {:?}",
        serde_json::to_value(&b.queue).unwrap()
    );
    b.execute(&c).unwrap();
    assert!(b.units[1].hp <= 0);
}

#[test]
fn an_outnumbered_rifle_line_fires_a_volley_instead_of_repeatedly_falling_back() {
    let mut units = Vec::new();
    for n in 0..5 {
        units.push(troop(
            &format!("guard-{n}"),
            false,
            [20, 18 + n],
            4,
            1,
            2,
            2,
            0,
        ));
    }
    for n in 0..14 {
        units.push(troop(
            &format!("raider-{n}"),
            true,
            [22 + n / 5, 18 + n % 5],
            7,
            2,
            2,
            2,
            0,
        ));
    }
    let (c, mut b) = fixture(units);
    let before: i32 = b.own().iter().map(|&i| b.units[i].hp).sum();
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue.iter().any(|q| matches!(q, Queued::Attack(..))),
        "No return volley in an outmatched battle"
    );
    b.execute(&c).unwrap();
    let after: i32 = b.own().iter().map(|&i| b.units[i].hp.max(0)).sum();
    assert!(before - after >= 3, "Allied fire did not combine");
}

#[test]
fn a_losing_pair_of_hammers_can_finish_one_rifle_with_consecutive_charges_to_protect_hq() {
    let mut units = vec![hammer("first", [20, 20], 6), hammer("second", [20, 22], 6)];
    for (n, p) in [[25, 20], [25, 19], [25, 21], [26, 19], [26, 20], [26, 21]]
        .into_iter()
        .enumerate()
    {
        units.push(troop(&format!("raider-{n}"), true, p, 7, 2, 2, 2, 0));
    }
    let mut hq = building("hq", [28, 20], 2, 2);
    hq.id = 1000;
    units.push(hq);
    let (c, mut b) = fixture(units);
    b.tactical_pvp_turn(&c);
    let (actor, target) = b
        .queue
        .iter()
        .find_map(|q| match q {
            Queued::Attack(i, t) if *i < 2 => Some((*i, *t)),
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!(
                "No attrition charge: {}",
                serde_json::to_value(&b.queue).unwrap()
            )
        });
    b.execute(&c).unwrap();
    assert_eq!(b.units[target].hp, 2);
    assert!(b.player_attack(&c, target, actor).unwrap());
    assert!(b.units[actor].hp <= 0);
    assert!(
        b.units[target].hp <= 0,
        "Second Hammer abandoned the wounded target"
    );
}

#[test]
fn a_weaker_garrison_holds_position_until_it_can_fire() {
    let (c, mut b) = fixture(vec![
        troop("guard", false, [20, 20], 4, 1, 2, 2, 0),
        troop("first", true, [28, 20], 7, 2, 2, 2, 0),
        troop("second", true, [29, 20], 7, 2, 2, 2, 0),
        troop("third", true, [28, 21], 7, 2, 2, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(b.queue.is_empty());
    b.units[1].x = 22.;
    b.tactical_pvp_turn(&c);
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
}

#[test]
fn a_doomed_rifle_prefers_useful_damage_to_an_empty_retreat() {
    let mut guard = troop("last", false, [20, 20], 1, 2, 2, 2, 0);
    guard.hp_max = 7;
    let (c, mut b) = fixture(vec![
        guard,
        troop("first", true, [22, 20], 7, 2, 2, 2, 0),
        troop("second", true, [24, 20], 7, 2, 2, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
    b.execute(&c).unwrap();
    assert_eq!(b.units[1].hp, 5);
}

#[test]
fn overlapping_allied_coverage_still_allows_more_crossfire_to_join_the_front() {
    let mut turret = building("turret", [24, 22], 1, 1);
    turret.attack = 1;
    turret.distance = 8;
    let (c, b) = fixture(vec![
        troop("guard", false, [20, 22], 7, 2, 3, 2, 0),
        troop("raider", true, [28, 22], 7, 1, 2, 2, 0),
        turret,
    ]);
    let map = b.collisions(&c);
    assert!(matches!(
        Planner::new(&b, &map, b.own()).territory(),
        Some(Plan::Move(0, _))
    ));
}

#[test]
fn outmatched_rifles_return_joint_fire_across_health_damage_and_range_upgrades() {
    for hp in [4, 5, 7] {
        for attack in [1, 2, 3] {
            for range in [2, 3] {
                let mut units = Vec::new();
                for n in 0..3 {
                    units.push(troop(
                        &format!("guard-{n}"),
                        false,
                        [20, 18 + n],
                        hp,
                        attack,
                        range,
                        2,
                        0,
                    ));
                }
                for n in 0..9 {
                    units.push(troop(
                        &format!("raider-{n}"),
                        true,
                        [22 + n / 3, 18 + n % 3],
                        hp + 3,
                        attack + 1,
                        range,
                        2,
                        0,
                    ));
                }
                let (c, mut b) = fixture(units);
                let before: i32 = b.own().iter().map(|&i| b.units[i].hp).sum();
                b.tactical_pvp_turn(&c);
                assert!(
                    b.queue.iter().any(|q| matches!(q, Queued::Attack(..))),
                    "No reply for hp={hp} attack={attack} range={range}"
                );
                b.execute(&c).unwrap();
                let after: i32 = b.own().iter().map(|&i| b.units[i].hp.max(0)).sum();
                assert!(
                    before - after >= attack * 2,
                    "No crossfire for hp={hp} attack={attack} range={range}"
                );
            }
        }
    }
}

#[test]
fn an_outmatched_rifle_finishes_a_wounded_raider_before_chipping_a_healthy_one() {
    let mut target = troop("wounded", true, [22, 20], 1, 2, 2, 2, 0);
    target.hp_max = 7;
    let (c, mut b) = fixture(vec![
        troop("guard", false, [20, 20], 1, 1, 2, 2, 0),
        troop("healthy", true, [22, 19], 7, 2, 2, 2, 0),
        target,
    ]);
    b.tactical_pvp_turn(&c);
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 2))));
    b.execute(&c).unwrap();
    assert!(b.units[2].hp <= 0);
    assert_eq!(b.units[1].hp, 7);
}

#[test]
#[ignore = "manual close-combat timing including mixed charging guards"]
fn contested_turn_timing() {
    for mixed in [false, true] {
        let mut units = Vec::new();
        for n in 0..20 {
            let p = [18 + n / 5, 18 + n % 5];
            units.push(if mixed && n % 2 == 0 {
                hammer(&format!("guard-{n}"), p, 6)
            } else {
                troop(&format!("guard-{n}"), false, p, 7, 2, 3, 2, 0)
            });
            units.push(troop(
                &format!("raider-{n}"),
                true,
                [24 + n / 5, 18 + n % 5],
                7,
                2,
                3,
                2,
                0,
            ));
        }
        let (c, b) = fixture(units);
        if std::env::var_os("WARZONE_AI_PROFILE").is_some() {
            let map = b.collisions(&c);
            let mut planner = Planner::new(&b, &map, b.own());
            let start = std::time::Instant::now();
            let _ = planner.attack_options(true);
            let shots = start.elapsed();
            let start = std::time::Instant::now();
            let _ = planner.combat_decision();
            let combat = start.elapsed();
            let start = std::time::Instant::now();
            let _ = planner.territory();
            let territory = start.elapsed();
            let start = std::time::Instant::now();
            let _ = planner.hunt_counter();
            println!(
                "AI stages mixed={mixed}: shots={shots:?} combat={combat:?} territory={territory:?} hunt={:?}",
                start.elapsed()
            );
        }
        let mut times = Vec::new();
        for _ in 0..20 {
            let mut run = b.clone();
            let start = std::time::Instant::now();
            run.tactical_pvp_turn(&c);
            times.push(start.elapsed().as_secs_f64() * 1000.);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "Contested PvP AI 20v20 mixed={mixed}: median={:.2}ms max={:.2}ms",
            times[10], times[19]
        );
    }
}

#[test]
#[ignore = "diagnostic replay of an explicit WARZONE_BATTLE_CAPTURE; no database writes"]
fn captured_garrison_decision() {
    let capture: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::var("WARZONE_BATTLE_CAPTURE").unwrap()).unwrap(),
    )
    .unwrap();
    let mut scene =
        crate::Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/pack"))
            .unwrap();
    crate::online::install_raid(
        &mut scene,
        serde_json::from_value(capture["raid"].clone()).unwrap(),
    )
    .unwrap();
    let state: crate::production::State = serde_json::from_value(capture["state"].clone()).unwrap();
    let mut b = state.mission.unwrap().battle;
    b.tactical_pvp_turn(scene.combat.as_ref().unwrap());
    println!("decision={}", serde_json::to_value(&b.queue).unwrap());
    b.execute(scene.combat.as_ref().unwrap()).unwrap();
    println!("events={}", serde_json::to_value(&b.visuals).unwrap());
}
