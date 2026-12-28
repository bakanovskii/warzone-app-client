use super::*;
use std::path::Path;
use warzone_shared::battle::CollisionCell;

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn counterattack_preserves_the_attackers_deployment_perimeter() {
    let scene = Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let mut state = State::seed(&scene, "landing".into()).unwrap();
    state.resources.insert("level".into(), 14);
    let mut db = crate::db::test_database();
    let wall = 1_800_000_000;
    let now = wall * 1000;
    for bot in [false, true] {
        let mut tx = db.transaction().unwrap();
        tx.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('a','a','a'),('d','d','d');
             INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
               VALUES('a',1,'{}',14,0,'landing'),('d',1,'{}',14,0,'landing');
             INSERT INTO active_raids(attacker,defender,mission) VALUES('a','d','{}')",
        )
        .unwrap();
        if bot {
            tx.batch_execute(
                "INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,resource_caps,production_per_hour,updated_ms)
                 VALUES('a',14,0,1,'seed','test','[0,0,0]','[0,0,0]',0)",
            ).unwrap();
        }
        let normal = target(&scene, "Attacker".into(), &state, 14, wall).unwrap();

        store_counter_snapshot(&mut tx, &scene, "a", &state, "d", now).unwrap();
        let id = tx.query_one(
            "INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron,counter_snapshot,revenge_until_ms)
             SELECT attacker,defender,'Attacker',$1,false,0,100,0,0,counter_snapshot,$2 FROM active_raids RETURNING id",
            params![now, now + 60_000],
        ).unwrap().get(0);
        // The stored map stays authoritative even if bot listing changes later.
        tx.batch_execute("DELETE FROM active_raids; DELETE FROM pvp_bots")
            .unwrap();
        let (_, recovery) = revenge(&mut tx, "d", &state, id, now + 1).unwrap();
        assert_eq!(
            serde_json::to_value(&recovery.zones).unwrap(),
            serde_json::to_value(&normal.zones).unwrap()
        );
        assert_eq!(recovery.fog, normal.fog);
        assert_eq!(recovery.map_data, normal.map_data);
        assert_eq!(recovery.opponent.unwrap().recovery, Some([100, 0, 0]));
        if bot {
            // Older bot maps could include virtual land in the landing zones.
            // The archive remains unchanged, including maps predating ownership.
            let archived = |tx: &mut postgres::Transaction<'_>| -> String {
                tx.query_one(
                    "SELECT counter_snapshot FROM raid_results WHERE id=$1",
                    params![id],
                )
                .unwrap()
                .get(0)
            };
            let mut old: Mission = serde_json::from_str(&archived(&mut tx)).unwrap();
            let terms = old.opponent.as_mut().unwrap();
            terms.lifetime_honor = None;
            let mut padded = terms.owned_plots.clone();
            let edge = &normal.zones[0];
            assert!(padded.insert([edge.x.div_euclid(6), edge.y.div_euclid(6)]));
            old.zones = deployment_zones(&padded, old.fog);
            for recorded in [true, false] {
                drop_revenge_preview(&mut tx, "d").unwrap();
                if !recorded {
                    old.opponent.as_mut().unwrap().owned_plots.clear();
                }
                let raw = serde_json::to_string(&old).unwrap();
                tx.execute(
                    "UPDATE raid_results SET counter_snapshot=$2 WHERE id=$1",
                    params![id, raw],
                )
                .unwrap();
                let (_, reply) = revenge(&mut tx, "d", &state, id, now + 2).unwrap();
                let mut expected = old.clone();
                if recorded {
                    expected.zones.clone_from(&normal.zones);
                }
                expected.opponent.as_mut().unwrap().recovery = Some([100, 0, 0]);
                assert_eq!(
                    serde_json::to_value(reply).unwrap(),
                    serde_json::to_value(expected).unwrap()
                );
                assert_eq!(archived(&mut tx), raw);
            }
        }
        tx.rollback().unwrap();
    }
}

#[test]
fn clipped_edges_corners_and_holes_match_the_three_cell_perimeter() {
    // All ownership patterns around one plot, including disconnected edges,
    // a one-plot cavity, non-aligned fog and the archive grid limits.
    for (origin, fog) in [
        ([6, 8], [32, 26, 74, 68]),
        ([-2, -2], [0, 0, 18, 19]),
        ([17, 18], [114, 110, 14, 18]),
    ] {
        for mask in 1..512 {
            let plots: BTreeSet<_> = (0..9)
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| [origin[0] + i % 3 - 1, origin[1] + i / 3 - 1])
                .collect();
            let zones = deployment_zones(&plots, fog);
            let mut cells = BTreeSet::new();
            for z in zones {
                for x in z.x..z.x + z.w {
                    for y in z.y..z.y + z.h {
                        assert!(cells.insert([x, y]), "overlapping areas at {x},{y}");
                    }
                }
            }
            let [fx, fy, fw, fh] = fog;
            let mut expected = BTreeSet::new();
            for x in fx - OFFSET..fx + fw - OFFSET {
                for y in fy - OFFSET..fy + fh - OFFSET {
                    if !plots.contains(&[x.div_euclid(6), y.div_euclid(6)])
                        && plots.iter().any(|&[a, b]| {
                            (6 * a - 3..6 * a + 9).contains(&x)
                                && (6 * b - 3..6 * b + 9).contains(&y)
                        })
                    {
                        expected.insert([x, y]);
                    }
                }
            }
            assert_eq!(cells, expected, "mask {mask:09b} fog {fog:?}");
        }
    }
}

#[test]
fn shore_paint_keeps_occupied_land_while_placement_checks_collisions() {
    use warzone_shared::battle::SeedEntity;
    let mut scene =
        Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let state = State::seed(&scene, "coast".into()).unwrap();
    let mut m = target(&scene, "Coast".into(), &state, 5, 1_800_000_000).unwrap();
    let entity = |id, x| SeedEntity {
        uid: format!("example_{id}"),
        id,
        x,
        y: 56.,
        d: "se".into(),
        fraction: "enemy".into(),
    };
    m.entities.push(entity(2001, 39.));
    m.entities.push(entity(3004, 40.));
    m.obstacles.push(entity(8002, 41.));
    let (mut b, cells) = checked_landing_cells(&mut scene, m);
    let c = scene.combat.as_ref().unwrap();
    let grid = b.collisions(c);
    for (x, free) in [(39, false), (40, true), (41, false), (42, false)] {
        let p = [x, 56];
        let index = ((x + OFFSET) * GRID + 56 + OFFSET) as usize;
        assert_eq!(grid[index] == CollisionCell::Free, free, "tile {x}");
        assert_eq!(cells.contains(&p), x != 42, "only tile 42 is water");
        assert_eq!(b.placement_cell(c, p, 2001).is_some(), free);
    }
    let highlights = c.missions[RAID].landing_highlights();
    assert!(b.place(c, [40, 56], 2001).unwrap());
    assert_eq!(highlights, c.missions[RAID].landing_highlights());
}

#[test]
fn water_splits_one_landing_strip_into_separate_dry_runs() {
    let scene = Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
    let state = State::seed(&scene, "split".into()).unwrap();
    let mut m = target(&scene, "Coast".into(), &state, 5, 1_800_000_000).unwrap();
    m.zones = vec![Zone {
        name: "beach".into(),
        x: 39,
        y: 56,
        w: 5,
        h: 1,
        kind: 2,
    }];
    m.map_data = [40, 42].map(|x| [x + OFFSET, 56 + OFFSET, 7000]).to_vec();
    assert_eq!(
        m.landing_highlights(),
        [[39., 56., 1., 1.], [41., 56., 1., 1.], [43., 56., 1., 1.]]
    );
}
