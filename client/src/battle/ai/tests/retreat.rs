fn approaching_tank(p: [i32; 2], hp: i32, attack: i32) -> Unit {
    let mut u = troop("tank", true, p, hp, attack, 3, 2, 0);
    u.id = 2009;
    u.heavy = true;
    u.hp_max = 8.max(hp);
    u
}

#[test]
fn frontline_units_do_not_run_from_a_wounded_charger() {
    for tank in [false, true] {
        for jeep in [false, true] {
            let mut guard = troop(
                "guard",
                false,
                [20, 20],
                12,
                2,
                if tank { 3 } else { 2 },
                2,
                0,
            );
            if tank {
                guard.id = 2011;
                guard.heavy = true;
                guard.ability = 7;
            }
            let enemy = if jeep {
                let mut hammer = troop("hammer", true, [27, 20], 1, 5, 1, 6, 10);
                hammer.id = 2007;
                hammer.heavy = true;
                hammer
            } else {
                troop("commando", true, [26, 20], 1, 2, 1, 5, 10)
            };
            let (c, mut b) = fixture(vec![guard, enemy]);
            let start = b.units[0].distance_to(&b.units[1]);
            let map = b.collisions(&c);
            let planner = Planner::new(&b, &map, b.own());
            assert!(planner.incoming(0, [20, 20], None) > 0);
            b.tactical_pvp_turn(&c);
            assert!(
                b.queue.iter().all(|q| {
                    !matches!(q, Queued::Move { u: 0, end, .. } if cheb(*end, b.units[1].cell()) > start)
                }),
                "tank={tank}, jeep={jeep}: {:?}",
                b.queue
            );
            b.queue.clear();

            // Getting close enough for the guard to survive and threaten a
            // lethal countershot should still bring the guard forward.
            b.units[1].x = 24.;
            b.tactical_pvp_turn(&c);
            assert!(b.queue.iter().any(|q| {
                matches!(q, Queued::Move { u: 0, end, .. } if cheb(*end, [24, 20]) <= b.units[0].distance)
            }), "No counterpressure for tank={tank}, jeep={jeep}: {:?}", b.queue);
        }
    }
}

#[test]
fn frontline_retreat_reduces_ranged_fire_with_a_charger_nearby() {
    let mut jeep = troop("hammer", true, [27, 20], 1, 5, 1, 6, 10);
    jeep.id = 2007;
    jeep.heavy = true;
    let (c, mut b) = fixture(vec![
        troop("trooper", false, [20, 20], 8, 2, 3, 2, 0),
        jeep,
        troop("sniper", true, [20, 26], 6, 2, 6, 2, 11),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(
        b.queue
            .iter()
            .any(|q| { matches!(q, Queued::Move { u: 0, end, .. } if cheb(*end, [20, 26]) > 6) }),
        "Expected withdrawal from the sniper's firing radius: {:?}",
        b.queue
    );
}

#[test]
fn sniper_repositions_for_allied_cover_instead_of_a_second_nonlethal_tank_shot() {
    let mut sniper = troop("sniper", false, [20, 20], 1, 2, 5, 2, 11);
    sniper.id = 2017;
    let mut cover = troop("armour", false, [16, 22], 10, 5, 3, 2, 7);
    cover.id = 2011;
    cover.heavy = true;
    let (c, mut b) = fixture(vec![
        sniper,
        approaching_tank([25, 20], 6, 4),
        cover,
        troop("reserve", false, [14, 24], 4, 1, 2, 2, 0),
    ]);
    // The 8-HP tank already took the first shot. It now closes by two cells:
    // another shot would wound it, followed by the sniper's death.
    assert!(b.player_move(&c, 1, [23 - OFFSET, 20 - OFFSET]).unwrap());
    assert_eq!(
        b.units[1].hp, 6,
        "Sniper fired a second nonlethal shot instead of escaping"
    );
    assert!(b.units[0].distance_to(&b.units[1]) > 3);
    assert!(b.units[0].distance_to(&b.units[2]) < 4);
    for p in [[21, 20], [19, 20]] {
        assert!(
            b.player_move(&c, 1, [p[0] - OFFSET, p[1] - OFFSET])
                .unwrap()
        );
        assert!(
            b.units[0].hp > 0,
            "Sniper died before reaching allied crossfire"
        );
    }
    assert!(b.units[1].hp <= 0, "Allied line did not finish the pursuer");
}

#[test]
fn sniper_tank_escape_accounts_for_upgraded_health_damage_range_and_support() {
    for speed in [1, 2, 3] {
        for hp in [1, 2, 3] {
            for range in [5, 6] {
                for damage in [2, 3] {
                    let mut sniper = troop("sniper", false, [20, 20], hp, damage, range, speed, 11);
                    sniper.id = 2017;
                    let mut ally = troop("armour", false, [18, 22], 14, 5, 3, 2, 7);
                    ally.heavy = true;
                    ally.id = 2011;
                    let (c, mut b) =
                        fixture(vec![sniper, approaching_tank([23, 20], 8, hp + 2), ally]);
                    b.tactical_pvp_turn(&c);
                    assert!(
                        matches!(b.queue.front(), Some(Queued::Move { u: 0, .. })),
                        "No escape speed={speed} hp={hp} range={range} attack={damage}: {}",
                        serde_json::to_value(&b.queue).unwrap()
                    );
                    b.execute(&c).unwrap();
                    let map = b.collisions(&c);
                    assert!(
                        Planner::new(&b, &map, b.own()).incoming(0, b.units[0].cell(), None) < hp
                    );
                    assert_eq!(b.units[1].hp, 8);
                }
            }
        }
    }
}

#[test]
fn a_sniper_takes_a_lethal_tank_shot_instead_of_withdrawing() {
    let mut cover = troop("armour", false, [16, 22], 14, 5, 3, 2, 7);
    cover.heavy = true;
    cover.id = 2011;
    let (c, mut b) = fixture(vec![
        troop("sniper", false, [20, 20], 1, 2, 5, 2, 11),
        approaching_tank([23, 20], 2, 4),
        cover,
    ]);
    b.tactical_pvp_turn(&c);
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(_, 1))));
    assert!(
        !b.queue
            .iter()
            .any(|q| matches!(q, Queued::Move { u: 0, .. }))
    );
    b.execute(&c).unwrap();
    assert!(b.units[1].hp <= 0);
}

#[test]
fn available_allied_crossfire_kills_the_tank_instead_of_retreating() {
    let mut ally = troop("armour", false, [22, 22], 10, 5, 3, 2, 7);
    ally.heavy = true;
    ally.id = 2011;
    let (c, mut b) = fixture(vec![
        troop("sniper", false, [20, 20], 1, 2, 5, 2, 11),
        approaching_tank([23, 20], 6, 4),
        ally,
    ]);
    b.tactical_pvp_turn(&c);
    assert!(!b.queue.iter().any(|q| matches!(q, Queued::Move { .. })));
    b.execute(&c).unwrap();
    assert!(b.units[1].hp <= 0);
    assert_eq!(b.units[0].hp, 1);
}

#[test]
fn a_trapped_sniper_does_not_retreat_into_another_enemys_lethal_crossfire() {
    let (c, mut b) = fixture(vec![
        troop("sniper", false, [20, 20], 1, 2, 5, 2, 11),
        approaching_tank([23, 20], 6, 4),
        troop("crossfire", true, [17, 20], 1, 1, 6, 2, 11),
        troop("support", false, [16, 22], 14, 5, 3, 2, 0),
    ]);
    b.tactical_pvp_turn(&c);
    assert!(
        !b.queue
            .iter()
            .any(|q| matches!(q, Queued::Move { u: 0, .. }))
    );
    assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(..))));
}

#[test]
fn a_wall_blocks_regrouping_even_when_an_ally_is_geometrically_close() {
    let mut ally = troop("armour", false, [16, 22], 14, 5, 3, 2, 7);
    ally.heavy = true;
    ally.id = 2011;
    let (c, b) = fixture(vec![
        troop("sniper", false, [20, 20], 1, 2, 5, 2, 11),
        approaching_tank([23, 20], 6, 4),
        ally,
        building("wall", [18, 20], 1, 19),
    ]);
    let map = b.collisions(&c);
    let planner = Planner::new(&b, &map, b.own());
    let field = Field::new(&map, b.units[0].cell(), b.units[0].heavy, 2, |_| 0);
    for x in 18..=22 {
        for y in 18..=22 {
            if field.steps[idx(x, y)] <= 2 && Battle::free(&map, [x, y]) {
                assert!(
                    planner.regroup_support(0, [x, y]).is_none(),
                    "Imaginary support across a wall from {x},{y}"
                );
            }
        }
    }
}

#[test]
#[ignore = "diagnostic copy of WARZONE_BATTLE_CAPTURE; no database writes"]
fn captured_sniper_retreat_options() {
    let capture: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::var("WARZONE_BATTLE_CAPTURE").unwrap()).unwrap(),
    )
    .unwrap();
    let mut scene =
        crate::Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
            .unwrap();
    crate::online::install_raid(
        &mut scene,
        serde_json::from_value(capture["raid"].clone()).unwrap(),
    )
    .unwrap();
    let state: crate::production::State = serde_json::from_value(capture["state"].clone()).unwrap();
    let mut b = state.mission.unwrap().battle;
    let c = scene.combat.as_ref().unwrap();
    let map = b.collisions(c);
    let mut planner = Planner::new(&b, &map, b.own());
    println!("outmatched={}", planner.outmatched());
    for i in planner.guards.clone() {
        let u = &b.units[i];
        if u.ability != 11 {
            continue;
        }
        let danger = planner.danger(i, u.cell());
        let route = planner.retreat(i, danger);
        println!(
            "sniper {i} {:?} danger={danger} route={route:?} useful={}",
            u.cell(),
            route
                .as_ref()
                .and_then(|r| r.last())
                .is_some_and(|&p| planner.escape_outlook(i, p))
        );
    }
    b.tactical_pvp_turn(c);
    println!("decision={}", serde_json::to_value(&b.queue).unwrap());
}
