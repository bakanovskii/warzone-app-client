#[test]
fn passable_decor_allows_raid_transit_landing_and_clicks_for_both_movement_classes() {
    use crate::battle_selection::{Intent, Selection};
    for heavy in [false, true] {
        for id in [3004, 3005, 3006, 3009] {
            let mut mover = troop("mover", true, [20, 20], 5, 2, 1, 2, 0);
            mover.id = if heavy { 2011 } else { 2001 };
            mover.heavy = heavy;
            let mut decor = building("decor", [21, 20], 1, 1);
            decor.id = id;
            decor.kind = "decor".into();
            let (mut c, mut b) = fixture(vec![mover, decor]);
            c.missions.get_mut(crate::online::RAID).unwrap().fog = [20, 20, 3, 1];
            let map = b.collisions(&c);
            assert!(Battle::free(&map, [21, 20]));
            assert_eq!(charge_field(&map, &b.units[0])[idx(22, 20)], 2);
            assert!(!b.units[1].player_target());
            assert!(
                Field::new(&map, [20, 20], heavy, 2, |_| 0)
                    .route([22, 20])
                    .is_some()
            );
            let mut selection = Selection::default();
            selection.click(&b, &c, Some("mover"), [20 - OFFSET, 20 - OFFSET]);
            let end = [21 - OFFSET, 20 - OFFSET];
            assert_eq!(selection.click(&b, &c, Some("decor"), end), Intent::None);
            assert_eq!(
                selection.click(&b, &c, Some("decor"), end),
                Intent::Move("mover".into(), end)
            );
            assert!(b.run_move(&c, 0, [21, 20], None).is_some());
            assert_eq!(b.collisions(&c)[idx(21, 20)].id(), b.units[0].id);
            assert!(b.run_move(&c, 0, [22, 20], None).is_some());
            assert!(Battle::free(&b.collisions(&c), [21, 20]));
        }
    }
}

#[test]
fn passable_decor_never_opens_walls_obstacles_buildings_or_water() {
    let mut decor = building("decor", [21, 20], 1, 1);
    decor.id = 3005;
    decor.kind = "decor".into();
    for (id, kind) in [
        (3001, "decor"),
        (3002, "decor"),
        (3010, "decor"),
        (3011, "decor"),
        (1021, "building"),
        (1000, "building"),
        (8000, "obstacle"),
    ] {
        let mut blocker = building("wall", [21, 20], 1, 1);
        blocker.id = id;
        blocker.kind = kind.into();
        let (mut c, mut b) = fixture(vec![
            troop("mover", true, [20, 20], 5, 2, 1, 2, 0),
            decor.clone(),
            blocker,
        ]);
        c.missions.get_mut(crate::online::RAID).unwrap().fog = [20, 20, 3, 1];
        assert_eq!(b.collisions(&c)[idx(21, 20)], CollisionCell::Blocked(id));
        assert!(b.run_move(&c, 0, [22, 20], None).is_none());
        b.units.pop();
        c.missions.get_mut(crate::online::RAID).unwrap().map_data = vec![[21, 20, 7000]];
        assert!(b.run_move(&c, 0, [21, 20], None).is_none());
    }
}

#[test]
fn prepared_enemy_moves_cannot_end_on_another_living_squad() {
    for pending in [false, true] {
        let (c, mut b) = fixture(vec![
            troop("moving", false, [20, 20], 4, 1, 2, 2, 0),
            troop("standing", false, [21, 20], 4, 1, 2, 2, 0),
        ]);
        b.units[1].pending = pending;
        b.queue.push_back(Queued::Move {
            u: 0,
            end: [21, 20],
            start: None,
            route: Some(vec![[20, 20], [21, 20]]),
        });
        assert_eq!(
            b.execute(&c).unwrap_err(),
            "Battle movement destination is occupied"
        );
        assert_eq!(b.units[0].cell(), [20, 20]);
        assert_eq!(b.units[1].cell(), [21, 20]);
    }
}

#[test]
fn simultaneous_charges_reserve_different_landing_cells() {
    for heavy in [false, true] {
        let mut left = troop("left", false, [20, 20], 6, 2, 1, 6, 10);
        let mut right = troop("right", false, [19, 20], 6, 2, 1, 6, 10);
        if heavy {
            for u in [&mut left, &mut right] {
                u.id = 2007;
                u.heavy = true;
            }
        }
        let (c, mut b) = fixture(vec![
            left,
            right,
            troop("target", true, [24, 20], 20, 1, 2, 2, 0),
        ]);
        assert!(b.queue_attack(&c, 0, 2));
        assert!(b.queue_attack(&c, 1, 2));
        assert_ne!(b.units[0].cell(), b.units[1].cell());
        b.execute(&c).unwrap();
        assert_ne!(b.units[0].cell(), b.units[1].cell());
        assert_eq!(
            b.visuals
                .iter()
                .filter(|e| matches!(e, VisualEvent::Move { .. }))
                .count(),
            2
        );
    }
}

#[test]
fn repeated_enemy_turns_keep_living_squads_on_distinct_cells() {
    let (c, mut b) = fixture(vec![
        troop("left", false, [20, 19], 10, 2, 2, 2, 0),
        troop("right", false, [20, 21], 10, 2, 2, 2, 0),
        troop("raider", true, [28, 20], 20, 1, 2, 2, 0),
    ]);
    for _ in 0..20 {
        b.tactical_pvp_turn(&c);
        b.execute(&c).unwrap();
        let mut cells = BTreeSet::new();
        for u in b.units.iter().filter(|u| u.kind == "unit" && u.hp > 0) {
            assert!(
                cells.insert(u.cell()),
                "Duplicate living squad at {:?}",
                u.cell()
            );
        }
    }
}

#[test]
fn equal_or_weaker_garrisons_do_not_start_an_encirclement() {
    for hp in [4, 10] {
        let (c, mut b) = fixture(vec![
            troop("guard", false, [20, 20], hp, 1, 2, 2, 0),
            troop("raider", true, [28, 20], 10, 1, 2, 2, 0),
        ]);
        let map = b.collisions(&c);
        let mut planner = Planner::new(&b, &map, b.own());
        assert!(!planner.has_superiority());
        assert!(planner.territory().is_none());
        b.tactical_pvp_turn(&c);
        assert!(
            b.queue.is_empty(),
            "Started an unsolicited advance at hp={hp}"
        );
    }
}

#[test]
fn numerical_or_upgrade_superiority_allows_directional_pressure() {
    for numerical in [false, true] {
        let mut units = vec![
            troop(
                "guard",
                false,
                [20, 20],
                10,
                if numerical { 1 } else { 2 },
                2,
                2,
                0,
            ),
            troop("raider", true, [28, 20], 10, 1, 2, 2, 0),
        ];
        if numerical {
            units.push(troop("support", false, [20, 22], 10, 1, 2, 2, 0));
        }
        let (c, mut b) = fixture(units);
        let map = b.collisions(&c);
        assert!(Planner::new(&b, &map, b.own()).has_superiority());
        b.tactical_pvp_turn(&c);
        assert!(matches!(b.queue.front(), Some(Queued::Move { .. })));
    }
}

#[test]
fn new_pvp_unit_types_follow_their_movement_class_on_a_narrow_route() {
    let start = [20, 20];
    let end = [22, 20];
    for (mover_heavy, blocker_heavy) in [(false, false), (false, true), (true, false)] {
        let mut mover = troop("mover", true, start, 5, 2, 1, 2, 10);
        mover.id = 3001;
        mover.heavy = mover_heavy;
        let mut blocker = troop("blocker", false, [21, 20], 5, 2, 1, 2, 0);
        blocker.id = 3002;
        blocker.heavy = blocker_heavy;
        let (mut c, mut b) = fixture(vec![mover, blocker]);
        c.missions.get_mut(crate::online::RAID).unwrap().fog = [20, 20, 3, 1];
        let map = b.collisions(&c);
        let can_pass = !mover_heavy && !blocker_heavy;

        assert!(!Battle::free(&map, [21, 20]));
        assert_eq!(
            crate::battle_selection::route(&b, &c, "mover", end.map(|n| n - OFFSET)).is_some(),
            can_pass
        );
        assert_eq!(
            Field::new(&map, start, mover_heavy, 2, |_| 0)
                .route(end)
                .is_some(),
            can_pass
        );
        assert_eq!(
            charge_field(&map, &b.units[0])[idx(end[0], end[1])] == 2,
            can_pass
        );
        assert_eq!(b.run_move(&c, 0, end, None).is_some(), can_pass);
    }
}

#[test]
fn collision_fog_keeps_terrain_and_occupancy_priority_at_the_boundary() {
    let (mut config, battle) = fixture(vec![
        troop("outside", false, [19, 20], 5, 2, 1, 2, 0),
        troop("under_water", false, [20, 20], 5, 2, 1, 2, 0),
        troop("mover", true, [22, 20], 5, 2, 1, 2, 0),
    ]);
    let mission = config.missions.get_mut(crate::online::RAID).unwrap();
    mission.fog = [20, 20, 3, 2];
    mission.map_data = vec![[19, 20, 7000], [20, 20, 7000]];
    mission.locked = vec![Value::Null; (21 - OFFSET) as usize];
    mission.locked.push(json!([21 - OFFSET, 22 - OFFSET]));

    let map = battle.collisions_ignoring(&config, Some("mover"));
    for (cell, id) in [
        ([19, 20], 80000),
        ([20, 20], 7000),
        ([20, 21], 0),
        ([21, 21], 7008),
        ([22, 20], 0),
        ([23, 20], 80000),
        ([22, 22], 80000),
    ] {
        assert_eq!(map[idx(cell[0], cell[1])].id(), id, "{cell:?}");
    }
}
