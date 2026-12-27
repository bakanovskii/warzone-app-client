#[test]
fn wounded_guns_can_stop_an_approach_with_real_mutual_crossfire() {
    let mut gun = troop("gun", false, [20, 20], 1, 2, 5, 2, 11);
    gun.hp_max = 3;
    let mut partner = gun.clone();
    partner.uid = "partner".into();
    partner.x = 22.0;
    let (c, mut b) = fixture(vec![
        gun,
        partner,
        troop("rifle", true, [32, 20], 5, 1, 3, 3, 0),
    ]);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert_eq!(planner.ranged_cover(0, [20, 20], 2), (4, 4));
    assert!(planner.local_containment(0, [20, 20]));
    // This neighbour covers only one side: it cannot guarantee the volley.
    b.units[1].x = 24.0;
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    assert_eq!(planner.ranged_cover(0, [20, 20], 2), (0, 0));
    assert!(!planner.local_containment(0, [20, 20]));
}

#[test]
fn surviving_snipers_regroup_and_engage_upgraded_rifles_after_the_hq_falls() {
    for destroyed_hq in [false, true] {
        let mut left = troop("left", false, [20, 20], 1, 2, 5, 2, 11);
        left.hp_max = 3;
        let mut right = left.clone();
        right.uid = "right".into();
        right.y = 28.0;
        let mut units = vec![left, right];
        for n in 0..8 {
            units.push(troop(
                &format!("rifle-{n}"),
                true,
                [32 + n / 4, 20 + n % 4],
                5,
                1,
                3,
                3,
                0,
            ));
        }
        if destroyed_hq {
            let mut hq = building("ruined-hq", [25, 24], 3, 3);
            hq.id = 1000;
            hq.hp = 0;
            hq.damaged = true;
            units.push(hq);
        }
        let (c, mut b) = fixture(units);
        b.pvp.as_mut().unwrap().attackers =
            b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
        let initial_gap = b.units[0].distance_to(&b.units[1]);
        let mut regrouped = false;
        let mut fired = false;
        let mut seen = BTreeSet::new();
        let mut trace = Vec::new();
        for _ in 0..32 {
            b.tactical_pvp_turn(&c);
            trace.push(format!("{:?}", b.queue));
            fired = b
                .queue
                .iter()
                .any(|q| matches!(q,Queued::Attack(i,t) if *i<2 && *t>=2));
            if fired || b.queue.is_empty() {
                break;
            }
            b.execute(&c).unwrap();
            regrouped |= b.units[0].distance_to(&b.units[1]) < initial_gap;
            assert!(
                seen.insert([b.units[0].cell(), b.units[1].cell()]),
                "Ranged squad patrol cycle: {trace:?}"
            );
        }
        assert!(
            regrouped && fired,
            "destroyed_hq={destroyed_hq}: guns never formed a firing line: {trace:?}"
        );
    }
}

#[test]
fn outnumbered_line_guards_can_approach_a_survivable_firing_position() {
    for tank in [false, true] {
        let mut guard = troop(
            "guard",
            false,
            [20, 20],
            12,
            3,
            if tank { 3 } else { 2 },
            2,
            0,
        );
        if tank {
            guard.id = 2009;
            guard.heavy = true;
        }
        let mut units = vec![guard];
        for n in 0..8 {
            units.push(troop(
                &format!("rifle-{n}"),
                true,
                [32 + n / 4, 20 + n % 4],
                30,
                1,
                2,
                2,
                0,
            ));
        }
        let mut hq = building("ruined-hq", [25, 24], 3, 3);
        hq.id = 1000;
        hq.hp = 0;
        hq.damaged = true;
        units.push(hq);
        let (c, mut b) = fixture(units);
        b.pvp.as_mut().unwrap().attackers =
            b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
        let map = b.collisions(&c);
        let mut planner = Planner::new(&b, &map, b.own());
        assert!(!planner.has_superiority());
        assert!(
            planner.territory().is_none(),
            "A weak line should not start a broad encirclement"
        );
        let Some(Plan::Move(0, route)) = planner.advance(false) else {
            panic!("tank={tank}: safe reinforcement was blocked")
        };
        assert!(route.last().unwrap()[0] > 20);
        assert!(planner.incoming(0, *route.last().unwrap(), None) < b.units[0].hp);
    }
}

#[test]
fn infantry_cleanup_hunters_make_contact_instead_of_switching_standoffs() {
    let (c, mut b) = fixture(vec![
        troop("hunter", false, [20, 22], 5, 2, 1, 5, 10),
        troop("stack-a", true, [28, 18], 30, 1, 2, 2, 0),
        troop("stack-b", true, [28, 26], 30, 1, 2, 2, 0),
    ]);
    let mut seen = BTreeSet::new();
    let mut trace = Vec::new();
    let mut attacked = false;
    for _ in 0..12 {
        b.tactical_pvp_turn(&c);
        trace.push(format!("{:?}", b.queue));
        attacked = b.queue.iter().any(|q| matches!(q, Queued::Attack(0, _)));
        if attacked || b.queue.is_empty() {
            break;
        }
        b.execute(&c).unwrap();
        assert!(
            seen.insert(b.units[0].cell()),
            "Hunter patrol cycle: {trace:?}"
        );
    }
    assert!(
        attacked,
        "Hunter never committed to either rifle stack: {trace:?}"
    );
}

#[test]
fn line_guards_take_over_when_the_last_hunter_falls_after_hq_loss() {
    let mut tank = troop("hyena", false, [16, 26], 12, 3, 3, 2, 0);
    tank.id = 2009;
    tank.heavy = true;
    let mut hq = building("ruined-hq", [21, 24], 3, 3);
    hq.id = 1000;
    hq.hp = 0;
    hq.damaged = true;
    let (c, mut b) = fixture(vec![
        troop("commando", false, [22, 22], 3, 2, 1, 5, 10),
        troop("rifle", false, [16, 22], 10, 3, 2, 2, 0),
        tank,
        troop("stack-a", true, [29, 19], 40, 1, 2, 2, 0),
        troop("stack-b", true, [29, 25], 40, 1, 2, 2, 0),
        hq,
    ]);
    b.pvp.as_mut().unwrap().attackers = b.own().iter().map(|&i| b.units[i].uid.clone()).collect();
    let mut seen = BTreeSet::new();
    let mut trace = Vec::new();
    let mut joined = false;
    for _ in 0..32 {
        b.tactical_pvp_turn(&c);
        trace.push(format!("{:?}", b.queue));
        joined |= b
            .queue
            .iter()
            .any(|q| matches!(q, Queued::Move { u: 1 | 2, .. } | Queued::Attack(1 | 2, _)));
        if joined || b.queue.is_empty() {
            break;
        }
        let hunter_attacked = b.queue.iter().any(|q| matches!(q, Queued::Attack(0, _)));
        b.execute(&c).unwrap();
        if hunter_attacked {
            b.units[0].hp = 0;
        }
        let state: Vec<_> = b.units.iter().map(|u| (u.cell(), u.hp)).collect();
        assert!(
            seen.insert(state),
            "One mobile guard monopolized the turn: {trace:?}"
        );
    }
    assert!(
        joined,
        "Line units never joined the surviving hunter: {trace:?}"
    );
}

#[test]
fn a_hunter_does_not_switch_to_an_equally_distant_infantry_standoff() {
    let (c, b) = fixture(vec![
        troop("hunter", false, [25, 22], 1, 1, 1, 5, 10),
        troop("stack-a", true, [28, 20], 20, 2, 2, 2, 0),
        troop("stack-b", true, [28, 26], 20, 2, 2, 2, 0),
    ]);
    let map = b.collisions(&c);
    let mut planner = Planner::new(&b, &map, b.own());
    assert!(
        planner.hunt_plan().is_none(),
        "Changing infantry stacks without improving contact must not consume a turn"
    );
}
#[test]
fn a_sniper_or_artillery_fires_at_the_last_rifle_without_waiting_for_encirclement() {
    for artillery in [false, true] {
        let mut gun = troop("gun", false, [20, 20], 8, 3, 6, 2, 11);
        if artillery {
            gun.id = 2015;
            gun.ability = 0;
            gun.heavy = true;
        }
        let (c, mut b) = fixture(vec![
            gun,
            troop("tank", false, [26, 24], 10, 5, 2, 2, 0),
            troop("rifle", false, [23, 24], 8, 2, 2, 2, 0),
            troop("raider", true, [25, 20], 10, 2, 2, 4, 0),
            building("warehouse", [27, 20], 3, 3),
        ]);
        for _ in 0..4 {
            b.tactical_pvp_turn(&c);
            assert!(
                b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 3))),
                "artillery={artillery}: moved instead of taking a safe shot: {:?}",
                b.queue
            );
            b.execute(&c).unwrap();
            if b.units[3].hp <= 0 {
                break;
            }
        }
        assert!(b.units[3].hp <= 0);
    }
}

#[test]
fn every_move_and_attack_unit_charges_for_one_energy_with_either_control() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let scene = crate::Scene::load(&pack).unwrap();
    let mut tested = BTreeSet::new();
    for (&id, def) in &scene.combat.as_ref().unwrap().defs {
        if !(2000..3000).contains(&id) || def.ability != 10 {
            continue;
        }
        tested.insert(id);
        let landing = 20 + def.speed.min(4);
        for manual in [false, true] {
            let mut charger = troop("charger", true, [20, 20], 6, 5, 1, def.speed, def.ability);
            charger.id = id;
            charger.heavy = def.heavy;
            let (c, mut b) = fixture(vec![charger, building("target", [landing + 1, 20], 1, 1)]);
            let energy = b.energy;
            let attacked = if manual {
                b.player_attack_at(&c, 0, 1, [landing - OFFSET, 20 - OFFSET])
                    .unwrap()
            } else {
                b.player_attack(&c, 0, 1).unwrap()
            };
            assert!(attacked, "unit={id}, manual={manual}");
            assert_eq!(b.units[0].distance_to(&b.units[1]), 1);
            assert_eq!(b.energy - energy, 1);
            assert!(
                b.player_move(&c, 0, [landing - OFFSET, 21 - OFFSET])
                    .unwrap()
            );
            assert_eq!(b.energy - energy, 2);
        }
    }
    assert!(
        [2005, 2007, 2029, crate::online::SCOUT_ZOMBIE]
            .into_iter()
            .all(|id| tested.contains(&id))
    );
}
