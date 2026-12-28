use std::{path::PathBuf, sync::Arc};
use warzone_app_client::{
    Camera, Scene,
    expansions::Payment,
    interface::View,
    interface_motion::BottomPlayback,
    production::State,
    save::{Profile, digest},
    world::{NewPlacement, expansion_position},
};

fn fixture() -> (Scene, State, String) {
    let pack = PathBuf::from(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let scene = Scene::load(&pack).expect("run tools/build/prepare.py first");
    let seed = digest(&std::fs::read(pack.join("scene.json")).unwrap());
    let mut state = State::seed(&scene, seed.clone()).unwrap();
    state.test_only = true;
    (scene, state, seed)
}

#[test]
fn clearing_draws_the_tractor_behind_its_obstacle_until_settlement() {
    let (scene, state, _) = fixture();
    let uid = state
        .entities
        .keys()
        .find(|uid| state.can_clear_obstacle(&scene, uid).is_ok())
        .unwrap();
    let (clearing, _) = state.clear_obstacle(&scene, uid, 1_800_000_000).unwrap();
    let start = clearing.pending_obstacle_clears().unwrap()[uid];
    let camera = Camera {
        x: scene.camera[0],
        y: scene.camera[1],
        zoom: scene.camera[2],
        width: 1280,
        height: 720,
    };
    for second in 0..=5 {
        let mut view = View::default();
        warzone_app_client::obstacles::effects(
            &mut view,
            &scene,
            &clearing,
            &camera,
            start + second,
            second as f64,
            None,
        );
        if second == 5 {
            assert!(view.draws.is_empty());
            break;
        }
        let tractor = format!("clearing_tractor:{uid}");
        let obstacle = format!("clearing_obstacle:{uid}");
        let last_vehicle = view
            .draws
            .iter()
            .rposition(|d| d.node.id == tractor)
            .unwrap();
        let first_object = view
            .draws
            .iter()
            .position(|d| d.node.id == obstacle)
            .unwrap();
        assert!(last_vehicle < first_object);
    }
}

#[test]
fn laboratory_collection_marker_uses_each_finished_material_icon() {
    use warzone_app_client::{interface::Action, world_markers};

    let (scene, mut state, _) = fixture();
    let workshop = scene.workshop.as_ref().unwrap();
    let ui = scene.interface.as_ref().unwrap();
    let uid = "laboratory-icon";
    let started = 1_800_000_000;
    let anchor = scene.projection.project(44., 44.);
    let camera = Camera {
        x: anchor[0],
        y: anchor[1],
        zoom: scene.camera[2],
        width: 1280,
        height: 720,
    };
    let mut textures = std::collections::BTreeSet::new();
    for recipe in &workshop.buildings[&1038] {
        state.entities.insert(
            uid.into(),
            serde_json::json!({
                "uid": uid, "type": 1038, "state": 3, "x": 60, "y": 60,
                "productionType": recipe, "productionStartTime": started,
            }),
        );
        let recipe = state.workshop_choice(&scene, uid, 0).unwrap();
        let ready_at = started + recipe.seconds + 1;
        let texture = &ui.item_icons[&recipe.output].nodes[0].texture;
        assert!(textures.insert(texture));
        let marker_prefix = format!("world:{uid}:");
        let view = world_markers::build(&scene, &state, &camera, ready_at);
        let mut marker = view
            .draws
            .iter()
            .filter(|draw| draw.node.id.starts_with(&marker_prefix));
        let artwork = &marker.nth(1).unwrap().node;
        assert_eq!(artwork.texture, *texture);
        let (reference, axis) = if recipe.output < 4804 {
            ("world_ready_fuel", 3)
        } else {
            ("world_ready_iron", 2)
        };
        let reference_size = ui.symbols[reference].nodes[1].rect[axis];
        assert!(
            (artwork.rect[axis] / warzone_app_client::hud::scale(&camera) - reference_size).abs()
                < 0.01
        );
        assert!(marker.next().is_none());
        let index = state.entities.keys().position(|key| key == uid).unwrap();
        assert!(
            view.hits
                .iter()
                .any(|hit| matches!(hit.action, Action::ObjectPrimary(i) if i == index))
        );
        assert!(!world_markers::is_ready(&scene, &state, uid, ready_at - 1));
    }
    assert_eq!(textures.len(), 6);
}

#[test]
fn building_timer_visibility_survives_reopening_and_is_independent_per_save() {
    let (scene, _, seed) = fixture();
    let root = std::env::temp_dir().join(format!("warzone-timer-profile-{}", std::process::id()));
    let first = root.join("first");
    let second = root.join("second");
    {
        let mut profile = Profile::open(&first, &scene, &seed, true).unwrap();
        assert!(!profile.state.building_timers_hidden());
        let (state, _) = warzone_app_client::online::Operation::SetBuildingTimersHidden(true)
            .apply(&profile.state, &scene, 1_795_000_000_000, || Ok(1))
            .unwrap()
            .unwrap();
        profile.commit(&scene, state).unwrap();
    }
    assert!(
        Profile::open(&first, &scene, &seed, true)
            .unwrap()
            .state
            .building_timers_hidden()
    );
    assert!(
        !Profile::open(&second, &scene, &seed, true)
            .unwrap()
            .state
            .building_timers_hidden()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn training_cards_show_academy_population_discounts_for_every_affected_unit() {
    let (scene, mut base, _) = fixture();
    base.resources.insert("level".into(), 30);
    let work = scene.workshop.as_ref().unwrap();
    for recipe in work.recipes.values().filter(|r| r.research != 0) {
        base.systems
            .as_mut()
            .unwrap()
            .set(format!("Research-{}", recipe.research), 1);
    }
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1920,
        height: 1080,
    };
    let mut checked = 0;
    for upgrade in scene.upgrades.as_ref().unwrap().items.values() {
        for modifier in upgrade
            .modifiers
            .iter()
            .filter(|m| m.kind == "item" && m.values.contains_key("population"))
        {
            for unit in &modifier.ids {
                let Some((building, ids)) = work
                    .buildings
                    .iter()
                    .find(|(_, ids)| ids.iter().any(|id| work.recipes[id].output == *unit))
                else {
                    continue;
                };
                let mut state = base.clone();
                state.entities.insert(
                    "training-test".into(),
                    serde_json::json!({"type":building,"state":3}),
                );
                for completed in [false, true] {
                    state
                        .systems
                        .as_mut()
                        .unwrap()
                        .set(format!("Upgrade-{}", upgrade.id), i64::from(completed));
                    let mut view = View::default();
                    assert!(warzone_app_client::interface_windows::workshop(
                        &mut view,
                        &scene,
                        &state,
                        &camera,
                        "training-test",
                        0.,
                        0
                    ));
                    let labels: Vec<_> = view
                        .draws
                        .iter()
                        .filter(|d| d.node.id == "token_txt")
                        .map(|d| d.node.text.clone())
                        .collect();
                    let expected: Vec<_> = ids
                        .iter()
                        .map(|id| {
                            let output = work.recipes[id].output;
                            let mut cost = work.population[&output];
                            if completed && modifier.ids.contains(&output) {
                                cost += modifier.values["population"].as_i64().unwrap();
                            }
                            cost.to_string()
                        })
                        .collect();
                    assert_eq!(
                        labels, expected,
                        "unit={unit} upgrade={} completed={completed}",
                        upgrade.id
                    );
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 7);
}

#[test]
fn skalov_test_grant_is_valid_idempotent_localized_and_playable() {
    let (mut scene, state, _) = fixture();
    let mut word = 10u32;
    let mut entropy = || {
        word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(word)
    };
    let population = state.population(&scene);
    let state = state
        .grant_test_skalov(&scene, 1_795_000_000, &mut entropy)
        .unwrap()
        .unwrap();
    assert!(
        state
            .grant_test_skalov(&scene, 1_795_000_000, &mut entropy)
            .unwrap()
            .is_none()
    );
    assert_eq!(state.population(&scene), population);
    assert_eq!(state.building_count(2100), 1);
    assert!(state.unit_thumbnail(&scene, 2100).is_some());
    let saved: State = serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
    saved.validate(&scene).unwrap();
    for language in [0, 1, 2] {
        scene.select_language(language).unwrap();
        saved.validate(&scene).unwrap();
        assert_eq!(saved.building_count(2100), 1);
    }
    let c = scene.combat.as_ref().unwrap();
    let mut battle =
        warzone_app_client::battle::Battle::new(c, "mission_1", saved.mission_roster(&scene))
            .unwrap();
    let cell = c.missions["mission_1"]
        .zones
        .iter()
        .filter(|z| z.kind == 2)
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .find(|&p| battle.placement_cell(c, p, 2100).is_some())
        .unwrap();
    assert!(battle.place(c, cell, 2100).unwrap());
    let hero = battle
        .units
        .iter()
        .find(|u| u.id == 2100 && u.profile.is_some())
        .unwrap();
    assert!(hero.own && !hero.enemy);
    assert_eq!(
        (hero.hp, hero.attack, hero.distance, hero.speed),
        (5, 1, 2, 2)
    );
    battle
        .render_scene_with_models(&scene, &Default::default())
        .unwrap();
    let mut forged = saved.clone();
    let grant = forged
        .actions
        .iter()
        .position(|a| a.kind == "test_skalov_grant")
        .unwrap();
    forged.actions[grant].kind = warzone_app_client::production::EventKind::TestZombieGrant.into();
    assert!(forged.validate(&scene).is_err());
}

#[test]
fn zombie_grants_use_no_army_capacity_and_keep_both_squads_playable() {
    use warzone_app_client::battle::Battle;
    let (scene, state, _) = fixture();
    let mut word = 0u32;
    let mut entropy = || {
        word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(word)
    };
    let wall = 1_795_000_000;
    let population = state.population(&scene);
    let state = state
        .grant_test_zombies(&scene, wall, &mut entropy)
        .unwrap()
        .unwrap();
    assert!(
        state
            .grant_test_zombies(&scene, wall, &mut entropy)
            .unwrap()
            .is_none()
    );
    assert_eq!(state.population(&scene), population);
    let roster = state.mission_roster(&scene);
    let c = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(c, "mission_1", roster).unwrap();
    for id in [2112, 2113] {
        assert_eq!(state.building_count(id), 1);
        assert!(state.unit_thumbnail(&scene, id).is_some());
        let cell = c.missions["mission_1"]
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .find(|&p| battle.placement_cell(c, p, id).is_some())
            .unwrap();
        assert!(battle.place(c, cell, id).unwrap());
    }
    let world = battle
        .render_scene_with_models(&scene, &Default::default())
        .unwrap();
    assert_eq!(
        world
            .entities
            .iter()
            .filter(|e| [2112, 2113].contains(&e.type_id) && e.archived["enemy"] == false)
            .count(),
        2
    );
}

#[test]
fn league_visit_uses_working_clips_without_exporting_recipe_or_timer() {
    use warzone_app_client::{
        online::BaseVisit,
        world::{SE, SW, WorkAnimation},
    };

    let (scene, mut state, _) = fixture();
    let wall = 1_800_000_000;
    let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    for (uid, id, recipe, x, started, direction) in [
        ("oil", 1007, 1008, 61, now - 10, SE),
        ("ready-oil", 1007, 1008, 64, now - 481, SE),
        ("harvester", 1027, 1016, 67, now - 10, SW),
        ("harvester-turned", 1027, 1004, 65, now - 10, SE),
        ("harvester-quick", 1027, 1005, 66, now - 10, SE),
        ("academy", 1019, 11000, 70, now - 10, SE),
        ("training", 1005, 2001, 73, now - 10, SE),
        ("research", 1020, 10000, 76, now - 10, SE),
    ] {
        state.entities.insert(
            uid.into(),
            serde_json::json!({
                "uid": uid, "type": id, "x": x, "y": 67, "direction": direction, "state": 3,
                "productionType": recipe, "productionStartTime": started
            }),
        );
    }

    let snapshot = BaseVisit::snapshot(&scene, &state, "Opponent".into(), wall).unwrap();
    let wire = serde_json::to_value(snapshot).unwrap();
    for object in wire["objects"].as_array().unwrap() {
        assert!(object.get("productionStartTime").is_none());
        assert!(object.get("productionType").is_none());
    }
    let visit: BaseVisit = serde_json::from_value(wire).unwrap();
    let view = visit.render_scene(&scene).unwrap();
    let owner_view = state.world_entities_at(&scene, Some(now)).unwrap();
    for (uid, working) in [
        ("oil", Some(WorkAnimation::Normal)),
        ("ready-oil", None),
        ("harvester", Some(WorkAnimation::Alternate)),
        ("harvester-turned", Some(WorkAnimation::Alternate)),
        ("harvester-quick", Some(WorkAnimation::Normal)),
        ("academy", Some(WorkAnimation::Normal)),
        ("training", Some(WorkAnimation::Normal)),
        ("research", Some(WorkAnimation::Normal)),
    ] {
        let owner = owner_view.iter().find(|e| e.uid == uid).unwrap();
        let i = visit
            .objects
            .iter()
            .position(|e| e.type_id == owner.type_id && e.x == owner.x && e.y == owner.y)
            .unwrap();
        assert_eq!(visit.objects[i].working, working, "{uid}");
        assert_eq!(
            serde_json::to_value(&view.entities[i].tracks).unwrap(),
            serde_json::to_value(&owner.tracks).unwrap(),
            "{uid}"
        );
        assert!(
            view.entities[i]
                .archived
                .get("productionStartTime")
                .is_none()
        );
    }
    let harvester = |uid| owner_view.iter().find(|e| e.uid == uid).unwrap();
    let work = &scene.world.as_ref().unwrap().working[&1027];
    for uid in ["harvester", "harvester-turned"] {
        let entity = harvester(uid);
        let tracks = &entity.tracks;
        assert!(
            tracks
                .iter()
                .any(|t| t.texture == work.alternate[&entity.direction][0].texture)
        );
        assert!(
            tracks
                .iter()
                .all(|t| t.texture != work.normal[&entity.direction][0].texture)
        );
    }
    assert!(
        harvester("harvester-quick")
            .tracks
            .iter()
            .any(|t| t.texture == work.normal[&SE][0].texture)
    );
}

#[test]
fn league_visit_renders_seed_obstacles_without_an_archived_facing() {
    use warzone_app_client::online::{BaseVisit, VisitObject};
    let (scene, state, _) = fixture();
    let objects: Vec<_> = state
        .world_entities(&scene)
        .unwrap()
        .into_iter()
        .filter(|e| scene.entity_in_visible_world(e))
        .map(|e| VisitObject {
            fallen: false,
            type_id: e.type_id,
            x: e.x,
            y: e.y,
            direction: e.direction,
            stage: 3,
            working: None,
            stats: None,
            model: None,
        })
        .collect();
    assert!(
        objects
            .iter()
            .any(|e| e.type_id >= 8000 && e.direction == 0)
    );
    let visit = BaseVisit {
        name: "Opponent".into(),
        level: 5,
        plots: state.owned_plots().unwrap(),
        objects,
    };
    let view = visit.render_scene(&scene).unwrap();
    assert_eq!(view.entities.len(), visit.objects.len());
    assert!(view.entities.iter().all(|e| e.archived["state"] == 3
        && e.archived.get("buildStartTime").is_none()
        && !e.tracks.is_empty()));
}

#[test]
fn moving_and_turning_construction_preserves_its_timer() {
    use warzone_app_client::{
        construction::phase,
        world::{SE, SW},
    };
    let (scene, mut state, _) = fixture();
    let building = 1038;
    state.resources.extend([
        ("level".into(), 9),
        ("exp".into(), 1000),
        ("playMoney".into(), 5000),
    ]);
    state.sync_preferences();
    let wall = 1_795_000_000;
    let mut rng = 1u32;
    let mut entropy = || {
        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(rng)
    };
    let cells = || (36..54).flat_map(|x| (42..54).map(move |y| [x, y]));
    let [x, y] = cells()
        .find(|&[x, y]| state.placement_type(&scene, building, "", x, y, SE).is_ok())
        .unwrap();
    let (state, _) = state
        .buy_building(
            &scene,
            NewPlacement::new(building, [x, y], SE),
            wall,
            &mut entropy,
        )
        .unwrap();
    let uid = state.selected.clone().unwrap();
    let before = &state.entities[&uid];
    let mut edit = state.begin_layout(&scene, &uid, false).unwrap();
    [edit.x, edit.y] = cells()
        .find(|&[nx, ny]| {
            [nx, ny] != [x, y]
                && [SE, SW].iter().all(|&d| {
                    state
                        .placement_type(&scene, building, &uid, nx, ny, d)
                        .is_ok()
                })
        })
        .unwrap();
    let (moved, _) = state.apply_layout(&scene, &edit, wall + 1).unwrap();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 0.8,
        width: 1920,
        height: 1080,
    };
    let now = state
        .clock(scene.economy.as_ref().unwrap(), wall + 1)
        .unwrap();
    let mut markers = warzone_app_client::world_markers::build_selected(
        &scene,
        &state,
        &camera,
        now,
        None,
        0.,
        Some(&uid),
    );
    let old_draws = markers.draws.clone();
    warzone_app_client::world_markers::follow_layout(&mut markers, &scene, &state, &camera, &edit);
    let from = camera.screen(scene.projection.project(x as f64, y as f64));
    let to = camera.screen(scene.projection.project(edit.x as f64, edit.y as f64));
    let prefix = format!("world:{uid}:");
    assert!(
        old_draws
            .iter()
            .any(|d| d.node.id.starts_with(&prefix) && !d.node.text.is_empty())
    );
    let (hidden, _) = warzone_app_client::online::Operation::SetBuildingTimersHidden(true)
        .apply(&state, &scene, wall * 1000, &mut entropy)
        .unwrap()
        .unwrap();
    let markers_at = |time| {
        warzone_app_client::world_markers::build_selected(
            &scene,
            &hidden,
            &camera,
            time,
            None,
            0.,
            Some(&uid),
        )
    };
    assert!(hidden.building_timers_hidden());
    assert!(
        !markers_at(now)
            .draws
            .iter()
            .any(|d| d.node.id.starts_with(&prefix))
    );
    let ready =
        before["buildStartTime"].as_i64().unwrap() + before["buildTotalTime"].as_i64().unwrap();
    assert!(
        markers_at(ready)
            .draws
            .iter()
            .any(|d| d.node.id.starts_with(&prefix))
    );
    for (old, new) in old_draws.iter().zip(&markers.draws) {
        assert_eq!(old.node.text, new.node.text);
        if old.node.id.starts_with(&prefix) {
            assert!((new.node.rect[0] - old.node.rect[0] - (to[0] - from[0])).abs() < 1e-8);
            assert!((new.node.rect[1] - old.node.rect[1] - (to[1] - from[1])).abs() < 1e-8);
        } else {
            assert_eq!(new.node.rect, old.node.rect);
        }
    }
    let rotate = moved.begin_layout(&scene, &uid, true).unwrap();
    let (turned, _) = moved.apply_layout(&scene, &rotate, wall + 2).unwrap();
    let after = &turned.entities[&uid];
    for field in ["state", "buildStartTime", "buildTotalTime"] {
        assert_eq!(after[field], before[field]);
    }
    assert_eq!(after["direction"], SW);
    assert_eq!(after["x"], edit.x + 16);
    assert_eq!(after["y"], edit.y + 16);
    let now = turned
        .clock(scene.economy.as_ref().unwrap(), wall + 200)
        .unwrap();
    assert_eq!(phase(after, now), 2);
    let map = turned.world_entities_at(&scene, Some(now)).unwrap();
    let entity = map.iter().find(|e| e.uid == uid).unwrap();
    let stage = &scene.world.as_ref().unwrap().catalog[&building].stages[&2][&SW];
    assert_eq!(entity.tracks[0].texture, stage[0].texture);
    let (finished, _) = turned
        .finish_construction(&scene, &uid, wall + 300, &mut entropy)
        .unwrap();
    assert_eq!(finished.entities[&uid]["state"], 3);
}

#[test]
fn second_laboratory_uses_level_ten_and_its_own_cost_and_timer() {
    use warzone_app_client::world::SE;
    let (scene, mut state, _) = fixture();
    let lab = &scene.construction.as_ref().unwrap().buildings[&1038];
    let item = &scene.shop.as_ref().unwrap().items[&1038];
    state.resources.extend([
        ("level".into(), 9),
        ("exp".into(), 1000),
        ("playMoney".into(), 10_000),
    ]);
    state.sync_preferences();
    let location = |state: &State| {
        (36..54)
            .flat_map(|x| (42..54).map(move |y| [x, y]))
            .find(|&[x, y]| state.placement_type(&scene, 1038, "", x, y, SE).is_ok())
            .unwrap()
    };
    let mut word = 0u32;
    let mut entropy = || {
        word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(word)
    };
    let wall = 1_795_000_000;
    let [x, y] = location(&state);
    state = state
        .buy_building(
            &scene,
            NewPlacement::new(1038, [x, y], SE),
            wall,
            &mut entropy,
        )
        .unwrap()
        .0;
    let first = state.selected.clone().unwrap();
    assert_eq!(state.entities[&first]["buildTotalTime"], 300);
    assert_eq!(state.resources["playMoney"], 9_500);
    assert!(state.shop_locked(item));
    assert!(state.building_offer(&scene, 1038).is_err());
    state.resources.insert("realMoney".into(), 600);
    let (early, _) = state.unlock_shop_item(&scene, 1038, wall).unwrap();
    assert_eq!(early.resources["realMoney"], 200);
    assert!(!early.shop_locked(item));
    let [early_x, early_y] = location(&early);
    let paid = early
        .buy_building(
            &scene,
            NewPlacement::new(1038, [early_x, early_y], SE),
            wall,
            &mut entropy,
        )
        .unwrap()
        .0;
    assert_eq!(paid.resources["playMoney"], 8_500);
    assert_eq!(paid.building_count(1038), 2);
    state
        .resources
        .extend([("level".into(), 10), ("exp".into(), 1300)]);
    state.sync_preferences();
    assert!(!state.shop_locked(item));
    assert_eq!(lab.cost_for(1)["playMoney"], 1000);
    let [x, y] = location(&state);
    let (state, _) = state
        .buy_building(
            &scene,
            NewPlacement::new(1038, [x, y], SE),
            wall,
            &mut entropy,
        )
        .unwrap();
    assert_eq!(state.resources["playMoney"], 8_500);
    assert_eq!(
        state.entities[state.selected.as_ref().unwrap()]["buildTotalTime"],
        600
    );
    assert_eq!(state.entities[&first]["buildTotalTime"], 300);
    assert!(state.building_offer(&scene, 1038).is_err());
    state.validate(&scene).unwrap();
}

fn install_turret_raid(scene: &mut Scene, id: u32) {
    use warzone_app_client::{
        battle::{SeedEntity, Zone},
        online::{self, Opponent},
    };
    let mut raid = scene.combat.as_ref().unwrap().missions["pvptutorial_1"].clone();
    raid.mission = online::RAID.into();
    raid.mission_id = online::RAID_ID;
    raid.opponent = Some(Opponent {
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name: "Defence test".into(),
        level: 5,
        resources: [0; 3],
        recovery: None,
        loot_divisor: None,
        honor: [0; 4],
        upgraded_guards: Default::default(),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    raid.fog = [36, 36, 16, 16];
    raid.map_data.clear();
    raid.obstacles.clear();
    raid.triggers.clear();
    raid.locked.clear();
    raid.entities = vec![SeedEntity {
        uid: "turret".into(),
        id,
        x: 30.,
        y: 30.,
        d: "se".into(),
        fraction: "enemy".into(),
    }];
    raid.zones = vec![Zone {
        name: "landing".into(),
        x: 25,
        y: 30,
        w: 4,
        h: 1,
        kind: 2,
    }];
    online::install_raid(scene, (*raid).clone()).unwrap();
}

fn turret_battle(scene: &Scene, x: i32) -> warzone_app_client::battle::Battle {
    use warzone_app_client::{
        battle::{ArmyUnit, Battle},
        online,
    };
    let c = scene.combat.as_ref().unwrap();
    let mut b = Battle::new(
        c,
        online::RAID,
        vec![ArmyUnit {
            uid: "unit".into(),
            type_id: 2001,
        }],
    )
    .unwrap();
    b.initialize_pvp(c, || Ok(0)).unwrap();
    assert!(b.place(c, [x, 30], 2001).unwrap());
    b.start(c).unwrap();
    b
}

#[test]
fn counterattack_result_lists_the_refund_only_on_victory_and_never_awards_glory() {
    use warzone_app_client::{interface_result, mission::Session, online};
    let (mut scene, mut state, _) = fixture();
    install_turret_raid(&mut scene, 1021);
    let mut mission = (*scene.combat.as_ref().unwrap().missions[online::RAID]).clone();
    mission.opponent.as_mut().unwrap().recovery = Some([331, 122, 54]);
    online::install_raid(&mut scene, mission).unwrap();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    for (result, stars, expected) in [
        ("lose", 0, [0; 3]),
        ("win", 1, [165, 61, 27]),
        ("win", 2, [264, 97, 43]),
        ("win", 3, [331, 122, 54]),
    ] {
        let mut battle = turret_battle(&scene, 25);
        battle.pvp.as_mut().unwrap().headquarters_destroyed = matches!(stars, 1 | 3);
        if stars >= 2 {
            battle
                .units
                .iter_mut()
                .find(|u| u.uid == "turret")
                .unwrap()
                .hp = 0;
        }
        assert_eq!(battle.pvp_score().unwrap().stars, stars);
        battle.result = Some(result.into());
        state.mission = Some(Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: scene.camera,
            id: "counterattack".into(),
            opened: 0,
            reward_eligible: false,
            battle,
        });
        let mut view = View::default();
        interface_result::add(&mut view, &scene, &state, &camera, [0.; 3]).unwrap();
        for (requested, earned) in [331, 122, 54].into_iter().zip(expected) {
            let shown = |n| view.draws.iter().any(|d| d.node.text == format!("+{n}"));
            assert_eq!(shown(requested), stars == 3);
            if earned > 0 {
                assert!(shown(earned));
            }
        }
        assert!(!view.draws.iter().any(|d| d.node.id.starts_with("honor_")));
        let mut panel = View::default();
        warzone_app_client::interface_pvp::arena(&mut panel, &scene, &state, &camera).unwrap();
        for (total, earned) in [331, 122, 54].into_iter().zip(expected) {
            assert!(
                panel
                    .draws
                    .iter()
                    .any(|d| d.node.text == format!("{earned}/{total}"))
            );
        }
        if stars > 0 {
            let percent = [0, 50, 80, 100][stars as usize];
            assert!(
                panel
                    .draws
                    .iter()
                    .any(|d| d.node.id == "loot_txt"
                        && d.node.text.ends_with(&format!("{percent}%")))
            );
        }
    }
}

#[test]
fn online_machine_gun_fires_at_a_squad_in_range() {
    use warzone_app_client::{
        battle::VisualEvent,
        battle_motion::{Playback, building_attack_sprite},
    };
    let (mut scene, _, _) = fixture();
    install_turret_raid(&mut scene, 1021);
    let c = scene.combat.as_ref().unwrap();
    for (direction, edge) in [("ne", 31.), ("se", 31.), ("nw", -35.), ("sw", -35.)] {
        let track = &c.animations[&format!("building/1021/{direction}/attack")][0];
        for sprite in track.frames.iter().flatten() {
            let flash = building_attack_sprite(1021, direction, sprite.clone()).unwrap();
            assert!(flash.src[2] < sprite.src[2]);
            if edge > 0. {
                assert!(flash.rect[0] >= edge);
            } else {
                assert!(flash.rect[0] + flash.rect[2] <= edge);
            }
        }
    }
    for (x, fires) in [(26, false), (27, true)] {
        let mut b = turret_battle(&scene, x);
        let before = b.scene(&scene).unwrap();
        assert!(b.skip(c).unwrap());
        assert_eq!(
            b.visuals.iter().any(|event| matches!(event, VisualEvent::Attack { uid, damage, .. } if uid == "turret" && *damage == 1)),
            fires
        );
        if fires {
            let after = b.scene(&scene).unwrap();
            let turret = after.entities.iter().find(|e| e.uid == "turret").unwrap();
            let playback = Playback::new(&before, &after, c, &b.visuals);
            let pose = (0..=(playback.duration * 60.).ceil() as u32)
                .filter_map(|frame| playback.sample("turret", f64::from(frame) / 60.))
                .find(|pose| pose.pose == "attack")
                .expect("turret shot is animated");
            assert_eq!(pose.facing, "nw");
            let tracks = Playback::tracks(c, &pose, turret);
            assert!(std::ptr::eq(
                tracks,
                c.sprites["1021/black/nw/done"].as_slice()
            ));
        }
    }
}

#[test]
fn online_cannon_fires_at_four_cells_only_in_new_battles() {
    use warzone_app_client::battle::{Battle, VisualEvent};
    let (mut scene, _, _) = fixture();
    let Some(cannon) = scene.shop.as_ref().unwrap().items.get(&1022) else {
        return; // A stock IPA has no cannon.
    };
    assert_eq!(cannon.stats["distance"], 4);
    install_turret_raid(&mut scene, 1022);
    let c = scene.combat.as_ref().unwrap();
    assert_eq!(c.defs[&1022].distance, 4);
    assert_eq!(c.defs[&1021].distance, 3);
    let fires = |mut battle: Battle| {
        battle.validate(c).unwrap();
        assert!(battle.skip(c).unwrap());
        battle.visuals.iter().any(
            |event| matches!(event, VisualEvent::Attack { uid, damage: 4, .. } if uid == "turret"),
        )
    };
    assert!(!fires(turret_battle(&scene, 25)));
    let mut battle = turret_battle(&scene, 26);
    assert!(fires(battle.clone()));

    battle
        .units
        .iter_mut()
        .find(|u| u.id == 1022)
        .unwrap()
        .distance = 3;
    assert!(battle.validate(c).is_err());
    let mut saved = serde_json::to_value(battle).unwrap();
    saved.as_object_mut().unwrap().remove("unit_balance_v5");
    assert!(!fires(serde_json::from_value(saved).unwrap()));
}

#[test]
fn online_cannon_plays_its_full_defence_clip_once() {
    use warzone_app_client::{
        battle::VisualEvent, battle_motion::Playback, interface_result, mission::Session,
    };
    let (mut scene, mut state, _) = fixture();
    if !scene.shop.as_ref().unwrap().items.contains_key(&1022) {
        // A stock IPA has no cannon.
        return;
    }
    install_turret_raid(&mut scene, 1022);
    let c = scene.combat.as_ref().unwrap();
    let mut b = turret_battle(&scene, 27);
    let before = b.scene(&scene).unwrap();
    assert!(b.skip(c).unwrap());
    assert!(
        b.visuals
            .iter()
            .any(|e| matches!(e, VisualEvent::Attack{uid,damage:4,..} if uid=="turret"))
    );
    let after = b.scene(&scene).unwrap();
    let turret = after.entities.iter().find(|e| e.uid == "turret").unwrap();
    let playback = Playback::new(&before, &after, c, &b.visuals);
    assert_eq!(
        playback
            .sounds
            .iter()
            .filter(|s| s.type_id == 1022 && s.event == "shoot")
            .count(),
        1
    );
    let clip = &c.animations["building/1022/black/nw/attack"];
    let mut frames = Vec::new();
    for frame in 0..=60 {
        let pose = playback.sample("turret", f64::from(frame) / 60.).unwrap();
        if pose.pose == "attack" {
            let tracks = Playback::tracks(c, &pose, turret);
            assert!(std::ptr::eq(tracks, clip.as_slice()));
            frames.push(tracks.last().unwrap().frame(pose.time).next().unwrap().src);
        }
    }
    frames.dedup();
    let expected: Vec<_> = clip
        .last()
        .unwrap()
        .frames
        .iter()
        .map(|f| f[0].src)
        .collect();
    assert_eq!(expected.len(), 23);
    assert_eq!(frames, expected);

    // Destroyed cannons use their own portrait in the battle summary.
    let index = b.index("turret").unwrap();
    b.units[index].hp = 0;
    b.result = Some("win".into());
    state.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: scene.camera,
        id: "test".into(),
        opened: 0,
        reward_eligible: false,
        battle: b,
    });
    let mut view = View::default();
    interface_result::add(
        &mut view,
        &scene,
        &state,
        &Camera {
            x: 0.,
            y: 0.,
            zoom: 0.8,
            width: 960,
            height: 640,
        },
        [0.; 3],
    )
    .unwrap();
    let ui = scene.interface.as_ref().unwrap();
    let enemy = &ui.enemy_building_thumbs[&1022];
    assert!(view.draws.iter().any(|d| d.node.texture == *enemy));
    assert!(
        !view
            .draws
            .iter()
            .any(|d| d.node.texture == ui.building_thumbs[&1022])
    );
}

#[test]
fn online_raid_keeps_crystals_caps_loot_and_awards_enemy_technology() {
    use warzone_app_client::{
        battle::{SeedEntity, Zone},
        mission::Command,
        online::{self, Opponent},
        reward_effects::Playback,
    };
    let (mut scene, mut state, _) = fixture();
    let config = scene.combat.as_mut().unwrap();
    let mut raid = config.missions["pvptutorial_1"].clone();
    config.defs.get_mut(&1020).unwrap().health = 1;
    raid.mission = online::RAID.into();
    raid.mission_id = online::RAID_ID;
    raid.opponent = Some(Opponent {
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name: "Loot test".into(),
        level: 5,
        resources: [1009, 309, 9],
        recovery: None,
        loot_divisor: std::num::NonZeroU32::new(10),
        honor: [0; 4],
        upgraded_guards: Default::default(),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    raid.fog = [38, 38, 50, 50];
    raid.map_data.clear();
    raid.obstacles.clear();
    raid.triggers.clear();
    raid.locked.clear();
    raid.entities = [
        ("research", 1020, 30., 30.),
        ("headquarters", 1000, 60., 60.),
        ("mine", 1010, 45., 45.),
        ("extractor", 1027, 39., 51.),
    ]
    .into_iter()
    .map(|(uid, id, x, y)| SeedEntity {
        uid: uid.into(),
        id,
        x,
        y,
        d: "se".into(),
        fraction: "enemy".into(),
    })
    .collect();
    raid.zones = vec![Zone {
        name: "landing".into(),
        x: 27,
        y: 30,
        w: 1,
        h: 1,
        kind: 2,
    }];
    let ground_details = scene.ground_details.len();
    online::install_raid(&mut scene, (*raid).clone()).unwrap();
    let installed = &scene.combat.as_ref().unwrap().views[online::RAID];
    assert!(installed.terrain.same_allocation(&scene.terrain));
    assert!(
        !installed
            .ground_details
            .same_allocation(&scene.ground_details)
    );
    assert_eq!(scene.ground_details.len(), ground_details);
    assert_eq!(installed.ground_details.len(), ground_details + 3);
    // A replay of another base must move exactly one ground sprite and
    // leave the original scene and subsequent raids untouched.
    let fields = installed.ground_details.clone();
    let (index, field) = scene
        .entities
        .iter()
        .filter(|e| e.is_crystal_field())
        .enumerate()
        .find(|(_, e)| e.x == 39. && e.y == 51.)
        .unwrap();
    let from = scene.projection.project(field.x, field.y);
    let to = scene.projection.project(51., 51.);
    let mut moved = (*raid).clone();
    moved
        .opponent
        .as_mut()
        .unwrap()
        .relocated_fields
        .insert(field.uid.clone(), [51, 51]);
    moved
        .entities
        .iter_mut()
        .find(|e| e.uid == "extractor")
        .unwrap()
        .x = 51.;
    online::install_raid(&mut scene, moved).unwrap();
    let details = &scene.combat.as_ref().unwrap().views[online::RAID].ground_details;
    assert_eq!(details.len(), fields.len());
    for (i, sprite) in details.iter().enumerate().skip(ground_details) {
        let mut expected = fields[i].rect;
        if i == ground_details + index {
            expected[0] += to[0] - from[0];
            expected[1] += to[1] - from[1];
        }
        assert_eq!(sprite.rect, expected);
    }
    online::install_raid(&mut scene, (*raid).clone()).unwrap();
    let restored = &scene.combat.as_ref().unwrap().views[online::RAID].ground_details;
    assert_eq!(
        restored[ground_details + index].rect,
        fields[ground_details + index].rect
    );
    let wall = 1_795_000_000;
    state.resources.extend([
        ("level".into(), 5),
        ("exp".into(), 340),
        ("playMoney".into(), 1000),
    ]);
    state.sync_preferences();
    for command in [
        Command::Open(online::RAID.into()),
        Command::Place([27, 30], 2001),
        Command::Start,
    ] {
        state = state
            .mission_apply_with_entropy(&scene, &command, wall, || Ok(0))
            .unwrap()
            .0;
    }
    let battle = &state.mission.as_ref().unwrap().battle;
    assert_eq!(battle.pvp.as_ref().unwrap().totals(), [100, 30, 0]);
    let world = state.mission_scene(&scene).unwrap();
    let config = scene.combat.as_ref().unwrap();
    for (uid, key) in [
        ("mine", "1010/black/se/done"),
        ("extractor", "1027/black/sw/done"),
    ] {
        let entity = world.entities.iter().find(|e| e.uid == uid).unwrap();
        assert_eq!(entity.tracks[1].texture, config.sprites[key][1].texture);
    }
    let mut rotated = battle.clone();
    rotated
        .units
        .iter_mut()
        .find(|u| u.uid == "mine")
        .unwrap()
        .direction = "sw".into();
    let rotated = rotated
        .render_scene_with_models(&scene, &Default::default())
        .unwrap();
    for world in [&world, &rotated] {
        let mine = world.entities.iter().find(|e| e.uid == "mine").unwrap();
        assert_eq!(mine.tracks.len(), 3);
        assert!(mine.tracks[2].frame(0.).next().is_some());
        assert_ne!(mine.tracks[1].texture, mine.tracks[2].texture);
    }
    let mut destroyed = battle.clone();
    for u in destroyed
        .units
        .iter_mut()
        .filter(|u| matches!(u.id, 1010 | 1027))
    {
        u.hp = 0;
        u.damaged = true;
    }
    let ruins = destroyed
        .render_scene_with_models(&scene, &Default::default())
        .unwrap();
    assert_eq!(ruins.ground_details, world.ground_details);
    for (uid, key) in [
        ("mine", "1010/black/se/damaged"),
        ("extractor", "1027/black/sw/damaged"),
    ] {
        let entity = ruins.entities.iter().find(|e| e.uid == uid).unwrap();
        assert_eq!(entity.tracks[0].texture, config.sprites[key][0].texture);
    }
    let unit = battle.units.iter().find(|u| u.own).unwrap().uid.clone();
    let attack = Command::Attack(unit, "research".into());
    let count = state.inventory.get("4808").copied().unwrap_or_default();
    let (miss, _) = state
        .mission_apply_with_entropy(&scene, &attack, wall, || Ok(6))
        .unwrap();
    assert_eq!(
        miss.inventory.get("4808").copied().unwrap_or_default(),
        count
    );
    let (hit, _) = state
        .mission_apply_with_entropy(&scene, &attack, wall, || Ok(5))
        .unwrap();
    assert_eq!(hit.inventory["4808"], count + 1);
    let mut playback = Playback::default();
    playback.initialize(state.revision);
    playback.update(&scene, &hit, 1.);
    let mut view = View::default();
    playback.draw(
        &mut view,
        &scene,
        &hit,
        &Camera {
            x: 66.,
            y: 1966.,
            zoom: 0.8,
            width: 960,
            height: 640,
        },
        1.3,
    );
    assert!(
        view.draws
            .iter()
            .any(|draw| draw.node.id.starts_with("bonus:4808:"))
    );
}

#[test]
fn raid_drops_three_resources_and_every_earned_star() {
    use warzone_app_client::{
        battle::{SeedEntity, VisualEvent, Zone},
        battle_motion,
        mission::Command,
        online::{self, Opponent},
        reward_effects,
    };
    let (mut scene, mut state, _) = fixture();
    let config = scene.combat.as_mut().unwrap();
    let mut raid = config.missions["pvptutorial_1"].clone();
    config.defs.get_mut(&1000).unwrap().health = 10;
    raid.mission = online::RAID.into();
    raid.mission_id = online::RAID_ID;
    raid.opponent = Some(Opponent {
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name: "Loot test".into(),
        level: 5,
        resources: [9000, 3000, 1000],
        recovery: None,
        loot_divisor: std::num::NonZeroU32::new(10),
        honor: [0; 4],
        upgraded_guards: Default::default(),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    raid.fog = [38, 38, 50, 50];
    raid.map_data.clear();
    raid.obstacles.clear();
    raid.triggers.clear();
    raid.locked.clear();
    raid.entities = vec![SeedEntity {
        uid: "headquarters".into(),
        id: 1000,
        x: 30.,
        y: 30.,
        d: "se".into(),
        fraction: "enemy".into(),
    }];
    raid.zones = vec![Zone {
        name: "landing".into(),
        x: 27,
        y: 30,
        w: 1,
        h: 1,
        kind: 2,
    }];
    online::install_raid(&mut scene, (*raid).clone()).unwrap();
    let mut wall = 1_795_000_000;
    state.resources.extend([
        ("level".into(), 5),
        ("exp".into(), 340),
        ("playMoney".into(), 100_000),
        ("fuel".into(), 500),
        ("iron".into(), 0),
    ]);
    state.sync_preferences();
    let direction = warzone_app_client::world::SE;
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| {
            state
                .placement_type(&scene, 1016, "", x, y, direction)
                .is_ok()
        })
        .unwrap();
    let mut word = 17u32;
    let mut entropy = || {
        word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(word)
    };
    state = state
        .buy_building(
            &scene,
            NewPlacement::new(1016, [x, y], direction),
            wall,
            &mut entropy,
        )
        .unwrap()
        .0;
    let depot = state.selected.clone().unwrap();
    wall += state.entities[&depot]["buildTotalTime"].as_i64().unwrap() + 1;
    state = state
        .finish_construction(&scene, &depot, wall, &mut entropy)
        .unwrap()
        .0;
    state.resources.insert("playMoney".into(), 1000);
    state.resources.insert("fuel".into(), 0);
    state.sync_preferences();
    let mut broke = state.clone();
    broke.resources.insert("playMoney".into(), 0);
    broke.sync_preferences();
    assert!(
        broke
            .mission_apply_with_entropy(&scene, &Command::Open(online::RAID.into()), wall, || Ok(0))
            .is_err()
    );
    let revenge = broke.open_raid_revenge(&scene, wall, || Ok(0)).unwrap().0;
    assert_eq!(revenge.resources["playMoney"], 0);
    assert_eq!(revenge.mission.unwrap().battle.phase, "placement");
    for command in [
        Command::Open(online::RAID.into()),
        Command::Place([27, 30], 2001),
        Command::Start,
    ] {
        state = state
            .mission_apply_with_entropy(&scene, &command, wall, || Ok(0))
            .unwrap()
            .0;
    }
    assert_eq!(state.resources["playMoney"], 990);
    let unit = state
        .mission
        .as_ref()
        .unwrap()
        .battle
        .units
        .iter()
        .find(|u| u.own)
        .unwrap()
        .uid
        .clone();
    let attack = Command::Attack(unit, "headquarters".into());
    let camera = Camera {
        x: 66.,
        y: 1966.,
        zoom: 0.8,
        width: 960,
        height: 640,
    };
    for shot in 0..10 {
        let (next, _) = state
            .mission_apply_with_entropy(&scene, &attack, wall, || Ok(99))
            .unwrap();
        let battle = &next.mission.as_ref().unwrap().battle;
        let lethal = battle.units[battle.index("headquarters").unwrap()].hp <= 0;
        let attack_drops: Vec<_> = battle
            .visuals
            .iter()
            .filter_map(|event| match event {
                VisualEvent::Attack {
                    target,
                    loot,
                    stars,
                    damage,
                    ..
                } if target == "headquarters" => Some((*loot, *stars, *damage)),
                _ => None,
            })
            .collect();
        assert_eq!(attack_drops.len(), 1);
        let (loot, stars, damage) = attack_drops[0];
        assert_eq!(stars, if lethal { [1, 3] } else { [0, 0] });
        for (r, key) in warzone_app_client::pvp::RESOURCES.iter().enumerate() {
            assert_eq!(
                i64::from(loot[r]),
                next.resources[*key] - state.resources[*key]
            );
        }
        if shot == 0 {
            assert!(!lethal);
            assert_eq!(
                loot,
                [900, 300, 100].map(|pool| pool * damage.min(10 - damage) / 20)
            );
            assert!(loot.into_iter().all(|count| count > 0));
        }
        if lethal {
            // A lone HQ owns the whole gold pool and can only pay its remainder.
            let arena = battle.pvp.as_ref().unwrap();
            assert_eq!(arena.stolen()[0], 900);
            assert_eq!(&loot[1..], &[100, 33]);
        }

        let before = state.mission_scene(&scene).unwrap();
        let after = next.mission_scene(&scene).unwrap();
        let mut motion = battle_motion::Playback::new(
            &before,
            &after,
            scene.combat.as_ref().unwrap(),
            &battle.visuals,
        );
        let drops = motion.take_pvp_drops();
        assert_eq!(drops.len(), 1);
        assert!(motion.take_pvp_drops().is_empty());
        let mut reward = reward_effects::Playback::default();
        reward.initialize(state.revision);
        reward.pvp_drops(&next.mission.as_ref().unwrap().id, next.revision, 0., drops);
        reward.update(&scene, &next, 0.48);
        let mut view = View::default();
        reward.draw(&mut view, &scene, &next, &camera, 0.48);
        if shot == 0 {
            for (id, count) in [1, 4, 5].into_iter().zip(loot) {
                assert!(
                    view.draws
                        .iter()
                        .any(|d| d.node.id == format!("bonus:{id}:count")
                            && d.node.text == format!("+{count}"))
                );
            }
        }
        if lethal {
            assert_eq!(battle.pvp_score().unwrap().stars, 3);
            assert_eq!(
                view.draws
                    .iter()
                    .filter(|d| d.node.id == "pvp_star_drop")
                    .count(),
                3
            );
            return;
        }
        state = next;
    }
    panic!("Headquarters survived ten attacks");
}

#[test]
fn building_costs_color_missing_currency_and_materials_individually() {
    use warzone_app_client::{interface_resources, interface_upgrades, interface_windows};
    let (scene, mut state, _) = fixture();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    state.resources.extend([
        ("level".into(), 17),
        ("playMoney".into(), 100),
        ("fuel".into(), 150),
        ("iron".into(), 24),
    ]);
    state.inventory.insert("4804".into(), 2);
    state
        .systems
        .as_mut()
        .unwrap()
        .set("Research-10004".into(), 1);
    for id in [1005, 1006, 1007, 1010, 1020, 1027, 1038] {
        state
            .entities
            .insert(id.to_string(), serde_json::json!({"type": id, "state": 3}));
    }
    let mut view = View::default();
    let check = |view: &View, id: &str, value: &str, red| {
        assert!(
            view.draws.iter().any(|d| d.node.id == id
                && d.node.text == value
                && (d.node.color == 0xff0000) == red),
            "Missing label {id} {value} (red={red})",
        );
    };
    for (building, label, price, red) in [
        ("1005", "play_money_txt", "175", true),
        ("1006", "iron_txt", "25", true),
        ("1038", "oil_txt", "150", false),
        ("1038", "oil_txt", "675", true),
        ("1038", "item1_txt", "3", true),
        ("1038", "item2_txt", "2", false),
    ] {
        assert!(interface_windows::workshop(
            &mut view, &scene, &state, &camera, building, 0., 0
        ));
        check(&view, label, price, red);
    }
    for (building, price, red) in [
        ("1007", "20", false),
        ("1010", "125", true),
        ("1027", "5", false),
    ] {
        assert!(interface_resources::contracts(
            &mut view, &scene, &state, &camera, building
        ));
        check(&view, "price0_txt", price, red);
    }
    assert!(interface_windows::research(
        &mut view,
        &scene,
        &state,
        &camera,
        "1020",
        Some(0),
        0
    ));
    check(&view, "money_txt", "1500", true);
    check(&view, "oil_txt", "50", false);
    check(&view, "count_txt", "0/2", true);
    check(&view, "count_txt", "2/2", false);

    for (id, count, red) in [(11000, "0/1", true), (11001, "1/1", false)] {
        assert!(interface_upgrades::build(
            &mut view,
            &scene,
            &state,
            &camera,
            Some(2001),
            Some(interface_upgrades::Detail { id, info: false }),
            0.
        ));
        check(&view, "count_txt", count, red);
    }
}

#[test]
fn battle_losses_show_the_upgraded_commando_in_grayscale() {
    use warzone_app_client::{
        battle::{ArmyUnit, Battle},
        interface_result,
        mission::Session,
    };
    let (scene, mut state, _) = fixture();
    state
        .systems
        .as_mut()
        .unwrap()
        .set("Upgrade-11016".into(), 1);
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(
        config,
        "mission_1",
        vec![ArmyUnit {
            uid: "commando".into(),
            type_id: 2005,
        }],
    )
    .unwrap();
    let cell = config.missions["mission_1"]
        .zones
        .iter()
        .filter(|z| z.kind == 2)
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .find(|&cell| battle.placement_cell(config, cell, 2005).is_some())
        .unwrap();
    assert!(battle.place(config, cell, 2005).unwrap());
    battle.units.last_mut().unwrap().hp = 0;
    battle.result = Some("lose".into());
    state.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: scene.camera,
        id: "test".into(),
        opened: 0,
        reward_eligible: true,
        battle,
    });
    let mut view = View::default();
    interface_result::add(
        &mut view,
        &scene,
        &state,
        &Camera {
            x: 0.,
            y: 0.,
            zoom: 0.8,
            width: 960,
            height: 640,
        },
        [0.; 3],
    )
    .unwrap();
    let scout = view.draws.iter().find(|d| d.node.id == "scout1").unwrap();
    assert_eq!(
        scout.node.texture,
        scene.upgrades.as_ref().unwrap().models["bs_units_010_scout_03"].thumbnail
    );
    assert!(scout.grayscale);
    assert!(view.draws.iter().any(|d| d.node.id == "bg" && d.grayscale));
}

#[test]
fn campaign_oil_reward_does_not_leave_a_stale_counter_on_base() {
    use warzone_app_client::{
        battle::Battle,
        mission::Session,
        production::{Action, ProductionSource},
        reward_effects::Playback,
    };
    let (scene, mut state, _) = fixture();
    let battle = Battle::new(scene.combat.as_ref().unwrap(), "mission_1", vec![]).unwrap();
    let target = battle.units.iter().find(|u| u.kind == "building").unwrap();
    let mut playback = Playback::default();
    playback.initialize(state.revision);
    state.revision += 1;
    state.resources.insert("fuel".into(), 135);
    state.actions.push(Action {
        rules: None,
        shop: None,
        source: Some(ProductionSource {
            uid: "mission-test".into(),
            started: 0,
        }),
        sequence: state.revision,
        at: 0,
        at_ms: None,
        uid: target.uid.clone(),
        recipe: target.id,
        kind: warzone_app_client::production::EventKind::MissionDestroyBonus.into(),
        gains: [("fuel".into(), 3)].into(),
        entropy: vec![],
        quest_events_pending: vec![],
    });

    // The base can see the receipt for the first time after leaving the mission.
    playback.update(&scene, &state, 0.);
    assert_eq!(playback.hud_values(&scene, &state, 0).texts["fuel"], "135");

    playback.initialize(state.revision - 1);
    state.mission = Some(Session {
        upgrade_classes: None,
        id: "mission-test".into(),
        opened: 0,
        reward_eligible: true,
        camera: scene.camera,
        camera_serial: 0,
        battle,
    });
    playback.update(&scene, &state, 0.);
    assert_eq!(playback.hud_values(&scene, &state, 0).texts["fuel"], "132");
    state.mission = None;
    playback.update(&scene, &state, 0.1);
    assert_eq!(playback.hud_values(&scene, &state, 0).texts["fuel"], "135");
}

#[test]
fn weekly_league_points_are_separate_from_base_hud() {
    use warzone_app_client::{interface_leagues, online};
    let (scene, mut state, _) = fixture();
    let prefs = state.systems.as_mut().unwrap();
    prefs.set("honor".into(), 4500);
    prefs.set("pvpWeeklyHonor".into(), 0);
    online::update_league(&mut state);
    assert_eq!(
        state.hud_values(&scene, 1_800_000_000).texts["honor"],
        "4500"
    );
    assert_eq!(interface_leagues::current(&state), 0);
    state
        .systems
        .as_mut()
        .unwrap()
        .set("pvpWeeklyHonor".into(), 1000);
    online::update_league(&mut state);
    assert_eq!(interface_leagues::current(&state), 2);
}

#[test]
fn raid_bars_follow_collected_loot_and_use_inventory_art() {
    use warzone_app_client::{battle::Battle, interface_pvp, mission::Session, pvp::Loot};
    let (scene, mut state, _) = fixture();
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(config, "pvptutorial_1", vec![]).unwrap();
    battle.initialize_pvp(config, || Ok(0)).unwrap();
    let arena = battle.pvp.as_mut().unwrap();
    arena.loot = vec![Loot {
        uid: "sample".into(),
        contents: [50, 75, 0],
        stolen: [50, 25, 0],
    }];
    state.mission = Some(Session {
        upgrade_classes: None,
        id: "loot".into(),
        opened: 1_800_000_000,
        reward_eligible: false,
        camera: config.views["pvptutorial_1"].camera,
        camera_serial: 0,
        battle,
    });
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1900,
        height: 910,
    };
    let mut view = View::default();
    interface_pvp::arena(&mut view, &scene, &state, &camera).unwrap();
    let bars: Vec<_> = view
        .draws
        .iter()
        .filter(|d| d.node.id == "raid_loot_progress")
        .collect();
    let numbers: Vec<_> = view
        .draws
        .iter()
        .filter(|d| d.node.id == "raid_loot_amount")
        .map(|d| d.node.text.as_str())
        .collect();
    assert_eq!(bars.len(), 3);
    let mut fills = bars.iter().map(|b| b.progress).collect::<Vec<_>>();
    fills.sort_by(f64::total_cmp);
    assert_eq!(fills, [0., 0.25, 0.5]);
    assert_eq!(numbers, ["0/0", "25/100", "50/100"]);
}

#[test]
fn flash_shop_access_quotes_match_charges_and_respect_limits() {
    use warzone_app_client::{interface::Action, interface_shop};
    let (mut scene, mut state, _) = fixture();
    if !scene.shop.as_ref().unwrap().items.contains_key(&1022) {
        return; // IPA-only pack
    }
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1440,
        height: 720,
    };
    let mut view = View::default();
    let wall = 1_795_000_000;
    state.resources.insert("realMoney".into(), 100);
    state.sync_preferences();
    for (id, price, slots) in [(1022, 20, 1), (3002, 2, 10), (3004, 2, 1)] {
        let item = &scene.shop.as_ref().unwrap().items[&id];
        assert!(state.shop_locked(item));
        assert!(interface_shop::build(
            &mut view, &scene, &state, &camera, item.tab, 0., true
        ));
        let card = format!("shop_item_{id}");
        assert!(view.draws.iter().any(|d| d.node.parents.contains(&card)
            && d.node.id == "btn_real_money_txt"
            && d.node.text == price.to_string()));
        assert!(view.hits.iter().any(|h| h.action == Action::ShopUnlock(id)));
        let (paid, _) = state.unlock_shop_item(&scene, id, wall).unwrap();
        assert_eq!(paid.resources["realMoney"], 100 - price);
        assert_eq!(paid.shop_access(item), slots);
        assert!(!paid.shop_locked(item));
        assert!(paid.unlock_shop_item(&scene, id, wall).is_err());
    }
    let hospital = &scene.shop.as_ref().unwrap().items[&1051];
    assert!(!state.shop_locked(hospital));
    assert!(state.unlock_shop_item(&scene, 1051, wall).is_err());
    state
        .entities
        .insert("hospital".into(), serde_json::json!({"type":1051}));
    assert!(state.shop_locked(hospital));
    assert!(state.unlock_shop_item(&scene, 1051, wall).is_err());
    scene
        .shop
        .as_mut()
        .unwrap()
        .items
        .get_mut(&1022)
        .unwrap()
        .unlock_price = 0;
    assert!(interface_shop::build(
        &mut view, &scene, &state, &camera, 4, 0., true
    ));
    assert!(
        !view
            .hits
            .iter()
            .any(|h| h.action == Action::ShopUnlock(1022))
    );
    assert!(!view.draws.iter().any(|d| d.node.id == "btn_real_money_txt"
        && d.node.parents.iter().any(|p| p == "shop_item_1022")));
}

#[test]
fn bank_cards_align_with_the_buildings_tab_and_buy_buttons_hit_their_own_card() {
    use warzone_app_client::{interface::Action, interface_shop};
    let (scene, state, _) = fixture();
    let mut view = View::default();
    let captions = |view: &View| {
        view.draws
            .iter()
            .filter(|d| {
                d.node.id == "caption_txt"
                    && d.node.parents.iter().any(|p| p.starts_with("shop_item_"))
            })
            .take(3)
            .map(|d| d.node.rect)
            .collect::<Vec<_>>()
    };
    for (width, height) in [(960, 640), (1280, 720)] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height,
        };
        assert!(interface_shop::build(
            &mut view, &scene, &state, &camera, 2, 0., true
        ));
        let expected = captions(&view);
        assert_eq!(expected.len(), 3);
        for online in [true, false] {
            assert!(interface_shop::build(
                &mut view, &scene, &state, &camera, 1, 0., online
            ));
            assert_eq!(captions(&view), expected);
            for item in state.source_shop_items(&scene, 1) {
                let name = format!("shop_item_{}", item.id);
                let [x, y, w, h] = view
                    .draws
                    .iter()
                    .find(|d| d.node.id == "button_txt" && d.node.parents.contains(&name))
                    .unwrap()
                    .node
                    .rect;
                assert_eq!(
                    view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                    Some(Action::ShopBuy(item.id))
                );
            }
        }
    }
}

#[test]
fn bank_shows_mercenary_buildings_but_only_offline_games_offer_free_cash() {
    use warzone_app_client::{interface::Action, interface_shop};
    let (scene, state, _) = fixture();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let mut view = View::default();
    for (tab, artwork) in [(2, "tab1"), (1, "tab1_big")] {
        assert!(interface_shop::build(
            &mut view, &scene, &state, &camera, tab, 0., true
        ));
        assert!(view.hits.iter().any(|h| h.action == Action::ShopTab(1)));
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.parents.iter().any(|p| p == artwork))
        );
    }
    assert!(
        !view
            .hits
            .iter()
            .any(|h| matches!(h.action, Action::BankClaim(_)))
    );
    assert!(!view.draws.iter().any(|d| d.node.id == "no_internet_txt"));
    assert_eq!(view.scroll_max, 0.);
    for item in state.source_shop_items(&scene, 1) {
        assert!(
            view.hits
                .iter()
                .any(|h| h.action == Action::ShopBuy(item.id))
        );
        let name = format!("shop_item_{}", item.id);
        let text = |id: &str| {
            view.draws
                .iter()
                .find(|d| d.node.id == id && d.node.parents.contains(&name))
                .unwrap()
                .node
                .text
                .as_str()
        };
        assert_eq!(text("caption_txt"), item.name);
        assert_eq!(text("count_txt"), format!("0/{}", item.max_count(1)));
        assert_eq!(text("real_money_txt"), item.cost["realMoney"].to_string());
    }

    assert!(interface_shop::build(
        &mut view, &scene, &state, &camera, 1, 0., false
    ));
    assert_eq!(
        view.hits
            .iter()
            .filter(|h| matches!(h.action, Action::ShopBuy(_)))
            .count(),
        3
    );
    let end = view.scroll_max;
    assert!(end > 0.);
    assert!(interface_shop::build(
        &mut view, &scene, &state, &camera, 1, end, false
    ));
    assert!(
        view.hits
            .iter()
            .any(|h| matches!(h.action, Action::BankClaim(_)))
    );
}

#[test]
fn mercenary_bank_buildings_share_production_but_have_independent_prices_and_limits() {
    use warzone_app_client::{
        construction::{MERCENARY_LABORATORY, MERCENARY_TENT, MERCENARY_WAREHOUSE},
        online::Operation,
        world::{LayoutEdit, SE},
    };
    let (scene, base, _) = fixture();
    let economy = scene.economy.as_ref().unwrap();
    let wall = 1_795_000_000;
    let mut word = 0u32;
    let mut entropy = || {
        word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(word)
    };
    assert_eq!(base.source_shop_items(&scene, 1).len(), 3);
    for (id, original, limit, price, name) in [
        (MERCENARY_TENT, 1003, 5, 50, "Палатка наёмников"),
        (MERCENARY_WAREHOUSE, 1016, 5, 50, "Склад наёмников"),
        (MERCENARY_LABORATORY, 1038, 1, 500, "Лаборатория наёмников"),
    ] {
        let item = &scene.shop.as_ref().unwrap().items[&id];
        let normal = &scene.construction.as_ref().unwrap().buildings[&original];
        assert_eq!(item.tab, 1);
        assert_eq!(scene.item_name(id, ""), name);
        assert_eq!(item.cost, [("realMoney".into(), price)].into());
        assert_eq!(item.max_count(1), limit);
        assert_eq!(item.max_count(35), limit);
        assert!(base.building_offer(&scene, id).is_err());
        let mut state = base.clone();
        state.resources.extend([
            ("realMoney".into(), price * (limit + 1)),
            ("playMoney".into(), 500),
            ("fuel".into(), 500),
        ]);
        state.sync_preferences();
        let mut first = String::new();
        for n in 0..limit {
            assert!(!state.shop_locked(item));
            let [x, y] = (32..64)
                .flat_map(|x| (32..64).map(move |y| [x, y]))
                .find(|&[x, y]| state.placement_type(&scene, id, "", x, y, SE).is_ok())
                .unwrap();
            let op = Operation::BuyBuilding(
                id,
                LayoutEdit {
                    uid: String::new(),
                    x,
                    y,
                    direction: SE,
                    rotation_only: false,
                },
            );
            state = op
                .apply_server_observed(&state, &scene, wall * 1000, &mut entropy, |_| {})
                .unwrap()
                .unwrap()
                .0;
            let uid = state.selected.as_ref().unwrap();
            if n == 0 {
                first.clone_from(uid);
            }
            assert_eq!(state.entities[uid]["buildTotalTime"], normal.seconds(n));
            assert_eq!(state.resources["realMoney"], (limit - n) * price);
            assert_eq!(state.resources["playMoney"], 500);
            assert_eq!(state.resources["fuel"], 500);
            if n + 1 == limit {
                assert!(
                    op.apply_server_observed(&state, &scene, wall * 1000, &mut entropy, |_| {})
                        .is_err()
                );
            }
        }
        assert_eq!(
            state.building_count(original),
            base.building_count(original)
        );
        assert!(state.shop_locked(item));
        assert!(state.building_offer(&scene, id).is_err());
        assert!(state.unlock_shop_item(&scene, id, wall).is_err());
        let now = wall + normal.seconds(0);
        state = state
            .finish_construction(&scene, &first, now, &mut entropy)
            .unwrap()
            .0;
        match id {
            MERCENARY_TENT => {
                assert_eq!(state.population(&scene).1, base.population(&scene).1 + 15)
            }
            MERCENARY_WAREHOUSE => {
                for (resource, amount) in [("fuel", 1300), ("iron", 90)] {
                    assert_eq!(
                        state.capacity(economy, resource),
                        base.capacity(economy, resource) + amount
                    );
                }
            }
            MERCENARY_LABORATORY => {
                let workshop = scene.workshop.as_ref().unwrap();
                assert_eq!(workshop.buildings[&id], workshop.buildings[&original]);
                let recipe = state.workshop_choice(&scene, &first, 0).unwrap();
                let start = state.workshop_command(&scene, &first, 0).unwrap();
                state = state
                    .workshop_apply(&scene, &start, now, &mut entropy)
                    .unwrap()
                    .0;
                let collect = state.workshop_command(&scene, &first, 0).unwrap();
                state = state
                    .workshop_apply(&scene, &collect, now + recipe.seconds + 1, || Ok(0))
                    .unwrap()
                    .0;
                let key = recipe.output.to_string();
                let chemist = |s: &State| {
                    s.systems.as_ref().unwrap().preferences["achievements"]["produce_items"]["progress"]
                        .as_i64()
                        .unwrap()
                };
                assert_eq!(chemist(&state), chemist(&base) + 1);
                assert_eq!(
                    state.inventory[&key],
                    base.inventory.get(&key).copied().unwrap_or(0) + 1
                );
            }
            _ => unreachable!(),
        }
        let (quest, index) = scene
            .progression
            .as_ref()
            .unwrap()
            .quests
            .iter()
            .find_map(|q| {
                q.exercises
                    .iter()
                    .position(|e| e.kind == "collect_entity" && e.item_id == original)
                    .map(|i| (q, i))
            })
            .unwrap();
        assert_eq!(
            state.exercise_progress(&scene, quest, index).0,
            base.exercise_progress(&scene, quest, index).0 + 1
        );
        let later = now + 86_400;
        assert!(
            state
                .record_pvp_building_damage(&scene, [(first.as_str(), id)], later)
                .unwrap()
        );
        assert!(state.repair_pending(&scene, &first));
        state = state
            .repair_building(&scene, &first, later, &mut entropy)
            .unwrap()
            .0;
        state.validate(&scene).unwrap();
        let (sold, _) = state.demolish(&scene, &first, later).unwrap();
        assert!(!sold.shop_locked(item));
        assert!(sold.building_offer(&scene, id).is_ok());
    }
}

#[test]
fn pvp_profile_shows_the_threshold_of_the_next_league() {
    use warzone_app_client::{interface_leagues, interface_pvp, online};
    let (scene, mut state, _) = fixture();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    for (honor, league, limit, label) in [
        (0, 0, 300, "Бронзовой Лиги!"),
        (300, 1, 1000, "Серебряной Лиги!"),
        (1000, 2, 2000, "Золотой Лиги!"),
        (2000, 3, 0, ""),
        (999, 1, 1000, "Серебряной Лиги!"),
    ] {
        state.systems.as_mut().unwrap().set("honor".into(), honor);
        online::update_league(&mut state);
        assert_eq!(interface_leagues::current(&state), league);
        assert_eq!(state.systems.as_ref().unwrap().integer("honorLvL"), limit);
        let mut view = View::default();
        state
            .systems
            .as_mut()
            .unwrap()
            .set("pvpSeasonEnd".into(), 604_801);
        interface_pvp::profile(&mut view, &scene, &state, &camera, 1).unwrap();
        let trophies = view
            .draws
            .iter()
            .filter(|d| d.node.id.ends_with("_trophy"))
            .collect::<Vec<_>>();
        assert_eq!(trophies.len(), 1);
        assert_eq!(
            trophies[0].node.id,
            [
                "wooden_trophy",
                "bronze_trophy",
                "silver_trophy",
                "golden_trophy"
            ][league]
        );
        let text = |id: &str| {
            view.draws
                .iter()
                .find(|d| d.node.id == id)
                .map(|d| d.node.text.as_str())
        };
        assert_eq!(text("time_to_end"), Some("До конца сезона: 7 д 00:00:00"));
        if league == 3 {
            assert!(text("golden_league").is_none());
            assert!(text("in_gold_league").is_some());
        } else {
            assert_eq!(text("golden_league"), Some(label));
            assert!(
                text("combat_points")
                    .unwrap()
                    .starts_with(&(limit - honor).to_string())
            );
        }
    }
}

#[test]
fn online_defenders_keep_upgrade_stats_for_the_duration_of_the_match() {
    use warzone_app_client::{
        battle::Battle,
        online::{Opponent, RAID, RAID_ID},
    };

    let (mut scene, _, _) = fixture();
    let config = scene.combat.as_mut().unwrap();
    let mut raid = config.missions["pvptutorial_1"].clone();
    let mut guard = config.defs[&2018].clone();
    guard.health += 2;
    guard.attack += 1;
    let expected = [guard.health, guard.attack];
    raid.mission = RAID.into();
    raid.mission_id = RAID_ID;
    raid.opponent = Some(Opponent {
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name: "Test".into(),
        level: 5,
        resources: [0; 3],
        recovery: None,
        loot_divisor: None,
        honor: [0; 4],
        upgraded_guards: [(2018, guard)].into(),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    config.missions.insert(RAID.into(), raid);

    let mut battle = Battle::new(config, RAID, vec![]).unwrap();
    battle.initialize_pvp(config, || Ok(1)).unwrap();
    let guard = battle.units.iter().find(|u| u.id == 2018).unwrap();
    assert_eq!([guard.hp, guard.attack], expected);
    battle.validate(config).unwrap();
}

#[test]
fn selection_rings_follow_the_footprint_at_each_zoom() {
    use warzone_app_client::battle_selection::{Ring, RingSide};

    for (w, h, expected) in [
        (1., 1., 1),
        (2., 2., 2),
        (2., 3., 3),
        (3., 2., 3),
        (5., 5., 4),
    ] {
        for z in [0.5, 1., 1.75] {
            let points = [[0., 0.], [w, 0.], [w, h], [0., h]]
                .map(|[x, y]| [100. + (x - y) * 62. * z, 74. + (x + y) * 32. * z]);
            let own = Ring::base(points, 62. * z, false, 1003);
            let visit = Ring::base(points, 62. * z, true, 1003);
            assert_eq!(own.size, expected);
            assert_eq!(
                own.center,
                [100. + (w - h) * 31. * z, 74. + (w + h) * 16. * z]
            );
            assert_eq!(own.center, visit.center);
            assert_eq!(own.side, RingSide::Own);
            assert_eq!(visit.side, RingSide::Ally);
        }
    }
}

#[test]
fn selection_ring_fire_area_tiles_follow_the_projected_cell_centres() {
    use warzone_app_client::battle_selection::fire_area;

    fire_area(&[], 62., |_, _| panic!("no selection")).unwrap();
    for z in [0.5, 0.83, 1., 1.75] {
        let project = |x: f64, y: f64| [12.5 + (x - y) * 62. * z, -37.25 + (x + y) * 32. * z];
        for (w, h) in [(3, 3), (5, 3), (11, 11)] {
            let points =
                [[0, 0], [w, 0], [w, h], [0, h], [0, 0]].map(|[x, y]| project(x as f64, y as f64));
            let mut cells = Vec::new();
            fire_area(&points, 62. * z, |side, centre| {
                cells.push((side, centre));
                Ok(())
            })
            .unwrap();
            assert_eq!(cells.len(), 2 * (w + h) - 4);
            for x in 0..w {
                for y in 0..h {
                    let side = match (x, y) {
                        (0, 0) => 0,
                        (_, 0) if x == w - 1 => 2,
                        (0, _) if y == h - 1 => 6,
                        _ if x == w - 1 && y == h - 1 => 4,
                        (_, 0) => 1,
                        (0, _) => 7,
                        _ if x == w - 1 => 3,
                        _ if y == h - 1 => 5,
                        _ => continue,
                    };
                    let [cx, cy] = project(x as f64 + 0.5, y as f64 + 0.5);
                    assert!(cells.iter().any(|&(index, [px, py])| {
                        index == side && (px - cx).abs() < 1e-8 && (py - cy).abs() < 1e-8
                    }));
                }
            }
        }
    }
}

#[test]
fn selection_rings_show_the_squad_and_target_together() {
    use warzone_app_client::{
        battle::Battle,
        battle_selection::{self, RingSide},
    };

    let (scene, _, _) = fixture();
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(config, "pvptutorial_1", vec![]).unwrap();
    battle.phase = "battle".into();
    let mut selection = battle_selection::Selection::default();
    let squad = battle.units.iter_mut().find(|u| u.kind == "unit").unwrap();
    squad.own = true;
    squad.enemy = false;
    selection.unit = Some(squad.uid.clone());
    selection.target = Some(
        battle
            .units
            .iter()
            .find(|u| u.id == 1016)
            .unwrap()
            .uid
            .clone(),
    );
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let mut view = View::default();
    battle_selection::markers(&mut view, &scene, &battle, &camera, &selection, 0., None).unwrap();
    let movement = &config.selection.as_ref().unwrap().tiles["move"];
    assert!(
        view.draws
            .iter()
            .any(|d| d.node.texture == movement.texture && d.opacity == 128)
    );
    assert!(!view.draws.iter().any(|d| d.node.id == "flash_battle_cell"));
    let tile = &config.selection.as_ref().unwrap().tiles["unit"].texture;
    let mobile = view.draws.iter().any(|d| d.node.texture == *tile);
    if scene.interface.as_ref().unwrap().selection_rings.is_some() {
        assert!(!mobile);
        assert_eq!(
            view.battle_rings
                .iter()
                .filter(|r| r.side == RingSide::Own)
                .count(),
            1
        );
        assert!(
            view.battle_rings
                .iter()
                .any(|r| r.side == RingSide::Enemy && r.type_id == 1016)
        );
    } else {
        assert!(mobile && view.battle_rings.is_empty());
    }
}

#[test]
fn selection_rings_replace_frames_once_per_reachable_target() {
    use warzone_app_client::{
        battle::Battle,
        battle_selection::{self, RingSide},
    };
    let (scene, _, _) = fixture();
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(config, "pvptutorial_1", vec![]).unwrap();
    battle.phase = "battle".into();
    let mut squad = battle
        .units
        .iter()
        .find(|u| u.kind == "unit")
        .unwrap()
        .clone();
    squad.own = true;
    squad.enemy = false;
    squad.ability = 0;
    squad.distance = 8;
    let mut target = battle.units.iter().find(|u| u.id == 1016).unwrap().clone();
    target.x = squad.x + 5.;
    target.y = squad.y;
    target.appropriate = true;
    target.enemy = true;
    target.own = false;
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let rings = scene.interface.as_ref().unwrap().selection_rings.is_some();
    let mut classic = scene.clone();
    classic.interface.as_mut().unwrap().selection_rings = None;
    for id in [1021, 1022, 1036, 1040, 1051, 2001] {
        target.id = id;
        target.kind = if id == 2001 { "unit" } else { "building" }.into();
        let Some(def) = config.defs.get(&id) else {
            assert!(!rings, "Flash target {id} missing");
            continue;
        };
        target.w = def.width;
        target.h = def.height;
        battle.units = vec![squad.clone(), target.clone()];
        let mut selection = battle_selection::Selection::default();
        if matches!(id, 1040 | 1051) {
            let mut view = View::default();
            battle_selection::markers(&mut view, &classic, &battle, &camera, &selection, 0., None)
                .unwrap();
            let frame = view
                .draws
                .iter()
                .find(|d| d.node.id.starts_with("source_enemy_frame:"))
                .unwrap();
            // A 1.8× frame sits under these buildings' solid foundation.
            let width = 2. * scene.projection.half_width * f64::from(def.width);
            assert!(
                frame.node.rect[2] >= width * 1.1,
                "hidden classic frame for {id}"
            );
        }
        for selected in [false, true] {
            selection.target = selected.then(|| target.uid.clone());
            let mut view = View::default();
            battle_selection::markers(&mut view, &scene, &battle, &camera, &selection, 0., None)
                .unwrap();
            let frame = view
                .draws
                .iter()
                .any(|d| d.node.id.starts_with("source_enemy_frame:"));
            let arrows = &config.selection.as_ref().unwrap().cursor;
            let arrow_visible = view.draws.iter().any(|d| {
                d.node.parents.iter().any(|p| p == "battle_overlay")
                    && arrows.values().any(|a| a.texture == d.node.texture)
            });
            let inner = selected
                && scene
                    .interface
                    .as_ref()
                    .unwrap()
                    .selection_rings
                    .as_ref()
                    .is_some_and(|r| r.target.is_some());
            assert_eq!(
                arrow_visible,
                selected && !inner,
                "{id}, selected={selected}"
            );
            if rings {
                assert!(!frame);
                let mut enemies = view
                    .battle_rings
                    .iter()
                    .filter(|r| r.side == RingSide::Enemy);
                let r = *enemies.next().expect("target ring");
                assert!(enemies.next().is_none(), "duplicate target {id}");
                assert_eq!(
                    view.battle_rings
                        .iter()
                        .filter(|r| r.side == RingSide::Own)
                        .count(),
                    usize::from(selected)
                );
                assert_eq!(r.targeted, inner);
                let world = battle_selection::Ring::target_world(&scene.projection, &target);
                assert_eq!(camera.screen(world.center), r.center);
                assert_eq!(world.target_factor(), r.target_factor());
                assert!(r.target_factor() >= r.size as f64);
                assert_eq!(
                    (r.type_id, r.side, r.size),
                    (id, RingSide::Enemy, target.w as usize)
                );
            } else {
                assert!(view.battle_rings.is_empty());
                assert_eq!(
                    frame,
                    !config.selection.as_ref().unwrap().highlights.is_empty()
                );
            }
        }
    }
}

#[test]
fn unit_health_numbers_share_badge_anchor_and_bar_ignores_wrapped_names() {
    use warzone_app_client::{battle::Battle, interface_unit_health};

    let (scene, _, _) = fixture();
    let combat = scene.combat.as_ref().unwrap();
    let mut unit = Battle::new(combat, "pvptutorial_1", vec![])
        .unwrap()
        .units
        .into_iter()
        .find(|u| u.kind == "unit")
        .unwrap();
    let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} vs {b}");
    for zoom in [0.55, 1., 1.4, 1.65] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom,
            width: 1120,
            height: 670,
        };
        let scale = interface_unit_health::scale(&camera);
        let mut reference = None;
        // Include mercenaries with a wrapped name, a hidden attack badge and
        // a transition from one to two digits. Use fractional map coordinates.
        for (id, hp, attack) in [(2001, 6, 1), (2028, 10, 3), (2028, 9, 0), (2029, 4, 5)] {
            unit.id = id;
            unit.hp = hp;
            unit.hp_max = 10;
            unit.attack = attack;
            let mut view = View::default();
            interface_unit_health::full(
                &mut view,
                &scene,
                &camera,
                [353.75, 447.25],
                &unit,
                hp as f64,
            )
            .unwrap();
            let field = |id| {
                view.draws
                    .iter()
                    .find(|d| d.node.id == id)
                    .unwrap()
                    .node
                    .rect
            };
            let badge = |group| {
                view.draws
                    .iter()
                    .find(|d| {
                        d.node.parents.iter().any(|p| p == group)
                            && d.node.kind == "image"
                            && d.node.rect[2] == 22. * scale
                    })
                    .unwrap()
                    .node
                    .rect
            };
            let disc = badge("health_ext");
            let number = field("health_txt");
            let bar = field("progressbar");
            close(bar[1] + bar[3] / 2., disc[1] + disc[3] / 2.);
            close(bar[0] + bar[2] / 2., 353.75);
            assert_eq!(field("unit_health_ticks"), bar);
            assert_eq!(*reference.get_or_insert((number, bar)), (number, bar));
            if attack > 0 {
                let ammo = badge("attack_ext");
                let damage = field("attack_txt");
                close(
                    number[0] + number[2] - disc[0],
                    damage[0] + damage[2] - ammo[0],
                );
                close(number[1] - disc[1], damage[1] - ammo[1]);
                close(number[3], damage[3]);
            } else {
                assert!(!view.draws.iter().any(|d| d.node.id == "attack_txt"));
            }
        }
    }
}

#[test]
fn piercing_preview_draws_one_synchronized_mini_bar_per_secondary_target() {
    use warzone_app_client::{
        battle::Battle,
        battle_selection::{self, Selection},
        interface_unit_health,
    };
    let (scene, _, _) = fixture();
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(config, "mission_1", vec![]).unwrap();
    battle.phase = "battle".into();
    let mut primary = battle
        .units
        .iter()
        .find(|u| u.kind == "unit")
        .unwrap()
        .clone();
    primary.uid = "primary".into();
    primary.id = 2001;
    primary.enemy = true;
    primary.own = false;
    primary.heavy = false;
    primary.ability = 0;
    primary.hp = 5;
    primary.hp_max = 5;
    primary.x = 36.;
    primary.y = 36.;
    let mut tank = primary.clone();
    tank.id = 2011;
    tank.enemy = false;
    tank.own = true;
    tank.heavy = true;
    tank.ability = 7;
    tank.distance = 4;
    tank.attack = 7;
    let gun = |uid: &str, x, y| {
        let mut u = tank.clone();
        u.uid = uid.into();
        u.x = x;
        u.y = y;
        u
    };
    let mut east = primary.clone();
    east.uid = "east".into();
    east.x += 1.;
    east.hp = 9;
    east.hp_max = 10;
    let mut south = primary.clone();
    south.uid = "south".into();
    south.id = 1022;
    south.kind = "building".into();
    south.y += 1.;
    south.hp = 6;
    south.hp_max = 8;
    battle.units = vec![
        gun("one", 33., 36.),
        gun("two", 34., 36.),
        gun("three", 36., 34.),
        primary,
        east,
        south,
    ];
    let center = scene.projection.project(20., 20.);
    let camera = Camera {
        x: center[0],
        y: center[1],
        zoom: 1.1,
        width: 1024,
        height: 640,
    };
    let mut selection = Selection::default();
    selection.click(&battle, config, Some("primary"), [0, 0]);
    for (time, after) in [(5., false), (6., true)] {
        let mut view = View::default();
        // Simulate the "show wounded health" layer that precedes selection.
        interface_unit_health::bar_at(&mut view, &scene, &camera, [0., 0.], 9., 10., false)
            .unwrap();
        for d in &mut view.draws {
            d.node.parents.push("source_unit_uid_east".into());
        }
        let start = view.draws.len();
        interface_unit_health::full(
            &mut view,
            &scene,
            &camera,
            camera.screen(center),
            &battle.units[3],
            5.,
        )
        .unwrap();
        for d in &mut view.draws[start..] {
            d.node.parents.push("source_unit_uid_primary".into());
        }
        battle_selection::markers(&mut view, &scene, &battle, &camera, &selection, time, None)
            .unwrap();
        let all: Vec<_> = view
            .draws
            .iter()
            .filter(|d| d.node.id == "progressbar")
            .map(|d| d.node.rect)
            .collect();
        assert_eq!(all.len(), 3);
        for (i, &[x, y, w, h]) in all.iter().enumerate() {
            for &[left, top, width, height] in &all[..i] {
                assert!(
                    x + w <= left || left + width <= x || y + h <= top || top + height <= y,
                    "{all:?}"
                );
            }
        }
        for (uid, hp, loss, max) in [("east", 9., 8., 10.), ("south", 6., 4., 8.)] {
            let key = format!("source_unit_uid_{uid}");
            let nodes = view
                .draws
                .iter()
                .filter(|d| d.node.parents.contains(&key))
                .collect::<Vec<_>>();
            let bars = nodes
                .iter()
                .filter(|d| d.node.id == "progressbar")
                .collect::<Vec<_>>();
            assert_eq!(bars.len(), 1);
            let actual = bars[0].progress;
            let expected = (hp - if after { 0.75 * loss } else { 0. }) / max;
            assert!(
                (actual - expected).abs() < 1e-6,
                "{uid} {actual} vs {expected}"
            );
            assert_eq!(
                nodes
                    .iter()
                    .filter(|d| d.node.id == "preview_hp_shadow")
                    .count(),
                1
            );
            assert!(!nodes.iter().any(|d| !d.node.text.is_empty()));
        }
    }
    assert_eq!((battle.units[4].hp, battle.units[5].hp), (9, 6));
}

#[test]
fn selection_ring_previews_real_volley_and_releases_one_attack_without_mutating_battle() {
    use warzone_app_client::{
        battle::Battle,
        battle_selection::{self, Intent, Selection},
        interface_unit_health,
    };
    let (scene, _, _) = fixture();
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(config, "pvptutorial_1", vec![]).unwrap();
    battle.phase = "battle".into();
    let mut victim = battle
        .units
        .iter()
        .find(|u| u.kind == "unit")
        .unwrap()
        .clone();
    victim.id = 2001;
    victim.enemy = true;
    victim.own = false;
    victim.heavy = false;
    victim.hp = 8;
    victim.hp_max = 10;
    victim.ability = 7;
    let mut squad = victim.clone();
    squad.uid = "own".into();
    squad.enemy = false;
    squad.own = true;
    squad.x -= 3.;
    squad.distance = 4;
    squad.attack = 3;
    squad.ability = 11;
    let mut support = squad.clone();
    support.uid = "support".into();
    support.y += 1.;
    support.ability = 0;
    battle.units = vec![squad, support, victim.clone()];
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let health = |victim: &warzone_app_client::battle::Unit| {
        let mut v = View::default();
        interface_unit_health::full(
            &mut v,
            &scene,
            &camera,
            [0., 0.],
            victim,
            f64::from(victim.hp),
        )
        .unwrap();
        for d in &mut v.draws {
            d.node
                .parents
                .push(format!("source_unit_uid_{}", victim.uid));
        }
        v
    };
    let bar_size = |v: View| {
        let bar = v.draws.iter().find(|d| d.node.id == "progressbar").unwrap();
        [bar.node.rect[2], bar.node.rect[3]]
    };
    let infantry = bar_size(health(&victim));
    let mut fort = victim.clone();
    fort.kind = "building".into();
    fort.id = 1021;
    let structure = bar_size(health(&fort));
    let scale = interface_unit_health::scale(&camera);
    assert_eq!(infantry, [32. * scale, 4. * scale]);
    assert_eq!(structure, [62. * scale, 7. * scale]);
    for attack in [0, 4] {
        fort.attack = attack;
        let info = health(&fort);
        let full = info
            .draws
            .iter()
            .find(|d| d.node.id == "progressbar")
            .unwrap();
        assert_eq!(full.node.kind, "health_lime");
        let panel = info
            .draws
            .iter()
            .find(|d| d.node.kind == "image" && d.node.rect[2] == 84. * scale)
            .unwrap();
        assert_eq!(
            panel.node.rect[3],
            (if attack == 0 { 19. } else { 36. }) * scale
        );
        let ticks = info
            .draws
            .iter()
            .find(|d| d.node.kind == "health_ticks")
            .unwrap();
        assert_eq!(ticks.node.rect, full.node.rect);
        assert_eq!(structure, bar_size(info));
    }
    for (building, expected) in [(false, infantry), (true, [54.5 * scale, 5. * scale])] {
        let mut v = View::default();
        interface_unit_health::bar_at(&mut v, &scene, &camera, [0., 0.], 8., 10., building)
            .unwrap();
        let tick = v.draws.iter().find(|d| d.node.kind == "health_ticks");
        assert!(tick.is_some());
        if let Some(tick) = tick {
            let bar = v.draws.iter().find(|d| d.node.id == "progressbar").unwrap();
            assert_eq!(tick.node.rect, bar.node.rect);
            assert_eq!(tick.progress, 1.);
        }
        assert_eq!(bar_size(v), expected);
    }
    let frame = |battle: &Battle, selection: &Selection, seconds| {
        let mut v = health(&battle.units[2]);
        battle_selection::markers(&mut v, &scene, battle, &camera, selection, seconds, None)
            .unwrap();
        v
    };
    let progress =
        |v: &View, id: &str| v.draws.iter().find(|d| d.node.id == id).map(|d| d.progress);
    let mut selection = Selection::default();
    let tap = |selection: &mut Selection, battle: &Battle| {
        selection.click(battle, config, Some(&victim.uid), [0, 0])
    };
    assert_eq!(tap(&mut selection, &battle), Intent::None);
    let start = frame(&battle, &selection, 5.);
    assert_eq!(progress(&start, "progressbar"), Some(0.8));
    let middle = frame(&battle, &selection, 6.);
    if let Some(art) = battle_selection::active_rings(&scene) {
        assert_eq!(middle.aim_direction("own"), Some("se"));
        assert_eq!(middle.aim_direction("support"), Some("e"));
        assert_eq!(middle.aim_direction(&victim.uid), None);
        // Change target to a building only the support squad can reach.
        // The selected squad must keep its original pose.
        let mut next = battle.clone();
        next.units[0].distance = 1;
        fort.uid = "tower".into();
        fort.id = 1022;
        fort.x = next.units[0].x;
        fort.y = next.units[0].y + 3.;
        next.units.push(fort);
        let unchanged = serde_json::to_value(&next.units).unwrap();
        let mut switched = selection.clone();
        switched.unit = Some("own".into());
        assert_eq!(
            switched.click(&next, config, Some("tower"), [0, 0]),
            Intent::None
        );
        let aimed = frame(&next, &switched, 6.);
        assert_eq!(aimed.aim_direction("own"), None);
        assert_eq!(aimed.aim_direction("tower"), None);
        assert_eq!(aimed.aim_direction("support"), Some("sw"));
        switched.clear_pending();
        assert!(frame(&next, &switched, 7.).battle_aim.is_none());
        assert_eq!(serde_json::to_value(&next.units).unwrap(), unchanged);
        // Infantry bonus and armour: 3 + 2. At 1 s the eased bar has lost 75% of that.
        assert_eq!(progress(&middle, "preview_hp_shadow"), Some(0.8));
        assert!((progress(&middle, "progressbar").unwrap() - 0.425).abs() < 1e-6);
        let check_mask = |v: &View| {
            let layer = |id| v.draws.iter().find(|d| d.node.id == id).unwrap();
            let hp = layer("progressbar");
            let red = layer("preview_hp_shadow");
            assert_eq!(red.node.color, 0xbe5235);
            for part in [hp, red, layer("preview_hp_shade")] {
                assert_eq!(part.node.kind, "health_mask");
                assert_eq!(part.node.rect, hp.node.rect);
                assert_eq!(part.node.texture, hp.node.texture);
            }
            let [x, _, w, _] = hp.clip.unwrap();
            assert_eq!(red.clip.unwrap()[0], x + w);
            assert_eq!(layer("preview_hp_shade").clip.unwrap()[2], w);
        };
        check_mask(&middle);
        let mut structure = battle.clone();
        structure.units[2].kind = "building".into();
        structure.units[2].id = 1022;
        let mut inspect = Selection::default();
        tap(&mut inspect, &structure);
        let structure_preview = frame(&structure, &inspect, 6.);
        check_mask(&structure_preview);
        let hp = middle
            .draws
            .iter()
            .find(|d| d.node.id == "health_txt")
            .unwrap();
        let delta = middle
            .draws
            .iter()
            .find(|d| d.node.id == "preview_hp_loss")
            .unwrap();
        assert_eq!(hp.node.text, "8");
        assert_eq!(delta.node.text, "(-5)");
        assert_eq!(delta.node.color, 0xff3224);
        assert_eq!(delta.node.font_family, "Franklin Gothic Demi Cond");
        assert_eq!(delta.node.font_size, 9. * scale);
        assert!(delta.node.font_size < hp.node.font_size && !delta.node.bold);
        assert!(delta.node.rect[0] >= hp.node.rect[0] + hp.node.rect[2]);
        assert_eq!(delta.node.rect[1], hp.node.rect[1]);
        let bar = middle
            .draws
            .iter()
            .find(|d| d.node.id == "progressbar")
            .unwrap();
        assert!(
            bar.node.rect[1] + bar.node.rect[3] < delta.node.rect[1] + delta.node.font_size * 0.4
        );
        assert_ne!(
            bar.node.color,
            start
                .draws
                .iter()
                .find(|d| d.node.id == "progressbar")
                .unwrap()
                .node
                .color
        );
        let mut lethal = battle.clone();
        lethal.units[2].hp = 1;
        let mut first = Selection::default();
        tap(&mut first, &lethal);
        let hit = frame(&lethal, &first, 5.);
        assert_eq!(progress(&hit, "progressbar"), Some(0.1));
        assert!(
            hit.draws
                .iter()
                .any(|d| d.node.id == "preview_hp_loss" && d.node.text == "(-1)")
        );
        assert_eq!(middle.battle_rings.len(), 3);
        assert_eq!(
            middle.battle_rings.iter().filter(|r| r.targeted).count(),
            usize::from(art.target.is_some())
        );
        let shield = middle
            .draws
            .iter()
            .find(|d| d.node.parents.iter().any(|id| id == "health_ext") && d.node.kind == "image")
            .unwrap();
        let [left, top, width, height] = shield.node.rect;
        assert!(hp.node.rect[0] + hp.node.rect[2] <= left + width);
        assert!(hp.node.rect[1] + hp.node.rect[3] * 0.5 < top + height);
        assert_eq!(bar.node.rect[3], 4. * interface_unit_health::scale(&camera));
        assert_eq!(
            progress(&frame(&battle, &selection, 6.5), "progressbar"),
            Some(0.8)
        );
    } else {
        assert_eq!(progress(&middle, "preview_hp_shadow"), None);
    }
    assert_eq!(
        tap(&mut selection, &battle),
        Intent::AttackAll(victim.uid.clone())
    );
    assert_eq!((battle.units[2].hp, battle.energy), (8, 0));
    let mut replay = health(&victim);
    battle_selection::inspect(&mut replay, &scene, &camera, &victim, [0., 0.], 6.).unwrap();
    assert_eq!(progress(&replay, "preview_hp_shadow"), None);
    assert!(!replay.draws.iter().any(|d| d.node.id == "preview_hp_loss"));
    assert!(replay.battle_rings.iter().all(|r| !r.targeted));
    for u in &mut battle.units[..2] {
        u.distance = 1;
    }
    selection.invalidate_grid();
    let far = frame(&battle, &selection, 7.);
    assert!(far.battle_aim.is_none());
    assert_eq!(progress(&far, "preview_hp_shadow"), None);
    assert!(!far.draws.iter().any(|d| d.node.id == "preview_hp_loss"));
    assert!(far.battle_rings.iter().all(|r| !r.targeted));
}

#[test]
fn selection_ring_melee_arrows_match_reachable_attack_cells() {
    use warzone_app_client::{
        battle::{Battle, OFFSET},
        battle_selection,
    };
    let (mut scene, _, _) = fixture();
    if scene.interface.as_ref().unwrap().selection_rings.is_none() {
        return;
    }
    // The browser applies a language even on startup. A raw Scene::load
    // alone misses lost Flash tracks during the localization round trip.
    let impacts = scene.combat.as_ref().unwrap().hit_clips.clone();
    for language in [1, 0] {
        scene.select_language(language).unwrap();
        let config = scene.combat.as_ref().unwrap();
        for (name, clip) in &impacts {
            assert_eq!(
                config.hit_clips[name].display_tracks(true)[0].texture,
                clip.display_tracks(true)[0].texture
            );
        }
    }
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(config, "pvptutorial_1", vec![]).unwrap();
    battle.phase = "battle".into();
    let mut victim = battle
        .units
        .iter()
        .find(|u| u.kind == "unit")
        .unwrap()
        .clone();
    victim.enemy = true;
    victim.own = false;
    let mut squad = victim.clone();
    squad.uid = "own".into();
    squad.own = true;
    squad.enemy = false;
    squad.x -= 3.;
    squad.y += 1.;
    squad.ability = 10;
    squad.speed = 6;
    let mut blocker = victim.clone();
    blocker.uid = "blocker".into();
    blocker.y -= 1.;
    battle.units = vec![squad.clone(), victim.clone(), blocker];
    let mut selection = battle_selection::Selection::default();
    selection.unit = Some(squad.uid.clone());
    selection.target = Some(victim.uid.clone());
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let anchor = scene.projection.project(victim.x - 16., victim.y - 16.);
    let camera = Camera {
        x: anchor[0],
        y: anchor[1],
        ..camera
    };
    let stats = || {
        let mut v = View::default();
        warzone_app_client::interface_unit_health::full(
            &mut v,
            &scene,
            &camera,
            camera.screen(anchor),
            &victim,
            victim.hp as f64,
        )
        .unwrap();
        for d in &mut v.draws {
            d.node
                .parents
                .push(format!("source_unit_uid_{}", victim.uid));
        }
        v
    };
    let mut view = stats();
    battle_selection::markers(&mut view, &scene, &battle, &camera, &selection, 0., None).unwrap();
    let mut later = stats();
    battle_selection::markers(&mut later, &scene, &battle, &camera, &selection, 0.75, None)
        .unwrap();
    let arrows = &config.selection.as_ref().unwrap().directions;
    let overlay_count = |v: &View| {
        v.draws
            .iter()
            .filter(|d| d.node.parents.iter().any(|p| p == "battle_overlay"))
            .count()
    };
    assert_eq!(overlay_count(&view), 7);
    assert_eq!(overlay_count(&later), 7);
    let [x, y] = victim.cell();
    for (direction, dx, dy) in [
        ("NW", -1, -1),
        ("N", 0, -1),
        ("NE", 1, -1),
        ("E", 1, 0),
        ("SE", 1, 1),
        ("S", 0, 1),
        ("SW", -1, 1),
        ("W", -1, 0),
    ] {
        let reachable = battle.melee_direction_cell(config, &squad, &victim, [x + dx, y + dy]);
        assert_eq!(reachable, direction != "N", "{direction}");
        let parts = |frame: &View| {
            frame
                .draws
                .iter()
                .filter(|d| d.node.texture == arrows[direction].texture)
                .map(|d| d.node.rect)
                .collect::<Vec<_>>()
        };
        let start = parts(&view);
        assert_eq!(start.len(), usize::from(reachable), "{direction}");
        assert_eq!(start, parts(&later), "approach tile moved for {direction}");
        if reachable {
            let cell = [x + dx - OFFSET, y + dy - OFFSET];
            let mut tap = selection.clone();
            assert!(matches!(
                tap.click(&battle, config, None, cell),
                battle_selection::Intent::AttackFrom(_, _, p) if p == cell
            ));
        }
    }
    // A charge is in nominal range, but no actual attack can be queued.
    for dx in -1..=1 {
        for dy in -1..=1 {
            if [dx, dy] == [0, 0] || [dx, dy] == [0, -1] {
                continue;
            }
            let mut wall = victim.clone();
            wall.uid = format!("wall_{dx}_{dy}");
            wall.x += f64::from(dx);
            wall.y += f64::from(dy);
            battle.units.push(wall);
        }
    }
    selection.invalidate_grid();
    let mut blocked = View::default();
    battle_selection::markers(&mut blocked, &scene, &battle, &camera, &selection, 1., None)
        .unwrap();
    assert!(blocked.battle_rings.iter().all(|r| !r.targeted));
    assert!(!battle.player_attack(config, 0, 1).unwrap());
}

#[test]
fn deployment_outline_covers_the_rotated_building_footprint() {
    use warzone_app_client::{battle::Battle, battle_selection};

    let (scene, _, _) = fixture();
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(config, "pvptutorial_1", vec![]).unwrap();
    let building = battle.units.iter().position(|u| u.id == 1016).unwrap();
    let mut selection = battle_selection::Selection::default();
    selection.target = Some(battle.units[building].uid.clone());
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };

    for (facing, expected) in [
        ("se", [3., 2.]),
        ("sw", [2., 3.]),
        ("ne", [2., 3.]),
        ("nw", [3., 2.]),
    ] {
        battle.units[building].direction = facing.into();
        let mut view = View::default();
        battle_selection::markers(&mut view, &scene, &battle, &camera, &selection, 0., None)
            .unwrap();
        let [a, b, _, d] = view.battle_footprint.expect("building selection outline");
        if scene.interface.as_ref().unwrap().selection_rings.is_some() {
            assert_eq!(view.battle_rings.len(), 1);
            let ring = view.battle_rings[0];
            assert_eq!(ring.size, 3);
            assert_eq!(ring.side, battle_selection::RingSide::Enemy);
            // The IPA deployment outline is offset by three pixels.
            assert_eq!(ring.center, [(b[0] + d[0]) * 0.5, (b[1] + d[1]) * 0.5 - 3.]);
        } else {
            assert!(view.battle_rings.is_empty());
        }
        let [ax, ay] = scene.projection.inverse(a[0], a[1]);
        let [bx, _] = scene.projection.inverse(b[0], b[1]);
        let [_, dy] = scene.projection.inverse(d[0], d[1]);
        assert!((bx - ax - expected[0]).abs() < 1e-9);
        assert!((dy - ay - expected[1]).abs() < 1e-9);
    }
}

#[test]
fn flash_building_ruins_follow_the_facing_and_side_in_battle() {
    use warzone_app_client::battle::Battle;

    let (scene, _, _) = fixture();
    let config = scene.combat.as_ref().unwrap();
    let world = scene.world.as_ref().unwrap();
    for id in [1000, 1003, 1005, 1006, 1007, 1010, 1016, 1502] {
        if !world.flash_rotations.contains(&id) {
            continue;
        }
        let mut battle = Battle::new(config, "mission_1", vec![]).unwrap();
        battle.tutorial = None;
        let unit = battle
            .units
            .iter_mut()
            .find(|u| u.kind == "building")
            .unwrap();
        unit.id = id;
        let uid = unit.uid.clone();
        for facing in ["sw", "se", "ne", "nw"] {
            for (fraction, side) in [("enemy", "black/"), ("player", "")] {
                for (damaged, pose) in [(false, "done"), (true, "damaged")] {
                    let unit = battle.units.iter_mut().find(|u| u.uid == uid).unwrap();
                    unit.fraction = fraction.into();
                    unit.direction = facing.into();
                    unit.damaged = damaged;
                    let rendered = battle.scene(&scene).unwrap();
                    let actual = rendered.entities.iter().find(|e| e.uid == uid).unwrap();
                    let expected = &config.sprites[&format!("{id}/{side}{facing}/{pose}")];
                    assert_eq!(actual.archived["state"], if damaged { 0 } else { 3 });
                    assert_eq!(
                        serde_json::to_value(&actual.tracks).unwrap(),
                        serde_json::to_value(expected).unwrap()
                    );
                }
            }
        }
    }
}

#[test]
fn both_commandos_attack_from_the_long_side_of_a_harvester() {
    use warzone_app_client::battle::{Battle, SeedEntity, VisualEvent};

    let (mut scene, _, _) = fixture();
    let c = scene.combat.as_mut().unwrap();
    let mission = c.missions.get_mut("pvptutorial_1").unwrap();
    let harvester = mission
        .entities
        .iter()
        .find(|e| e.id == 1027)
        .unwrap()
        .clone();
    mission.entities = vec![harvester.clone()];
    mission.obstacles.clear();
    mission.triggers.clear();
    for (index, dy) in [-1., 0.].into_iter().enumerate() {
        mission.entities.push(SeedEntity {
            uid: format!("commando-{index}"),
            id: 2005,
            x: harvester.x + 3.,
            y: harvester.y + dy,
            d: "nw".into(),
            fraction: "player".into(),
        });
    }
    let mut battle = Battle::new(c, "pvptutorial_1", vec![]).unwrap();
    battle.phase = "battle".into();
    let target = battle.index(&harvester.uid).unwrap();
    let first = battle.index("commando-0").unwrap();
    let second = battle.index("commando-1").unwrap();
    battle.units[first].own = true;
    battle.units[second].own = true;
    let before = battle.units[target].hp;
    let expected_damage = battle.units[first].attack + battle.units[second].attack;

    for attacker in [first, second] {
        let mut turn = battle.clone();
        assert!(turn.player_attack(c, attacker, target).unwrap());
        assert_eq!(before - turn.units[target].hp, expected_damage);
        let attacks: Vec<_> = turn
            .visuals
            .iter()
            .filter_map(|e| match e {
                VisualEvent::Attack { uid, target, .. } if target == &harvester.uid => {
                    Some(uid.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(attacks, ["commando-0", "commando-1"]);
    }
}

#[test]
fn battle_target_cells_are_aligned_on_every_map_and_zoom() {
    use std::collections::BTreeMap;
    use warzone_app_client::battle::Battle;
    let (scene, _, _) = fixture();
    let combat = scene.combat.as_ref().unwrap();
    let mut checked = 0;
    for mission in combat.missions.keys() {
        let battle = Battle::new(combat, mission, vec![]).unwrap();
        let view = battle
            .render_scene_with_models(&scene, &BTreeMap::new())
            .unwrap();
        for entity in &view.entities {
            if [1026, 1028].contains(&entity.type_id) {
                continue; // Resource fields resolve to their harvester, not themselves.
            }
            let anchor = view.projection.project(entity.x, entity.y);
            let points = if entity.kind == "unit" {
                vec![
                    [anchor[0] - 20., anchor[1] + 15.],
                    [anchor[0] + 20., anchor[1] + 15.],
                ]
            } else {
                let [x, y, w, h] = entity.footprint();
                vec![
                    // This lower corner was outside the shifted lean-view hitbox.
                    view.projection.project(x + w - 0.1, y + h - 0.1),
                    view.projection.project(x + 0.1, y + 0.1),
                ]
            };
            for zoom in [0.12, 0.5, 1., 2.] {
                let camera = Camera {
                    x: anchor[0],
                    y: anchor[1],
                    zoom,
                    width: 1920,
                    height: 1080,
                };
                for point in &points {
                    let picked = view.pick_battle_filtered_positions(
                        &camera,
                        camera.screen(*point),
                        |e| e.uid == entity.uid,
                        |e| [e.x, e.y],
                    );
                    assert_eq!(
                        picked.map(|i| &view.entities[i].uid),
                        Some(&entity.uid),
                        "{}: {} facing {} at {zoom}",
                        mission,
                        entity.uid,
                        entity.direction
                    );
                }
            }
            checked += 1;
        }
    }
    assert!(checked > 500, "Only checked {checked} targets");
}

#[test]
fn battle_picking_preserves_neighbors_filters_and_moving_poses() {
    use std::collections::BTreeMap;
    use warzone_app_client::battle::Battle;
    let (scene, _, _) = fixture();
    let battle = Battle::new(scene.combat.as_ref().unwrap(), "mission_1", vec![]).unwrap();
    let mut view = battle
        .render_scene_with_models(&scene, &BTreeMap::new())
        .unwrap();
    let mut first = view
        .entities
        .iter()
        .find(|e| e.kind == "unit")
        .unwrap()
        .clone();
    first.x = 10.;
    first.y = 10.;
    first.uid = "front".into();
    let mut neighbor = first.clone();
    neighbor.x = 11.;
    neighbor.uid = "neighbor".into();
    view.entities = vec![neighbor, first];
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 0.5,
        width: 1920,
        height: 1080,
    };
    let anchor = view.projection.project(11., 10.);
    let click = camera.screen([anchor[0], anchor[1] + 15.]);
    let pick = |point, accept: fn(&warzone_app_client::Entity) -> bool| {
        view.pick_battle_filtered_positions(&camera, point, accept, |e| [e.x, e.y])
    };
    assert_eq!(
        pick(click, |_| true),
        Some(0),
        "Front target stole a neighbor hit"
    );
    assert_eq!(pick(click, |e| e.uid == "front"), None);
    assert_eq!(pick(click, |_| false), None);
    let anchor = view.projection.project(15., 16.);
    let click = camera.screen([anchor[0], anchor[1] + 15.]);
    assert_eq!(
        pick(click, |_| true),
        None,
        "Distant empty ground must remain empty"
    );
    assert_eq!(
        view.pick_battle_filtered_positions(&camera, click, |e| e.uid == "front", |_| [15., 16.]),
        Some(1)
    );
    // Catalog retention must not change the interactive battle hitbox.
    view.combat = scene.combat.clone();
    assert_eq!(
        view.pick_battle_filtered_positions(&camera, click, |e| e.uid == "front", |_| [15., 16.]),
        Some(1)
    );
}

#[test]
fn interrupted_saves_recover_only_valid_compatible_backups_without_resetting() {
    use std::fs;
    let (scene, _, seed) = fixture();
    let root = std::env::temp_dir().join(format!("warzone-recovery-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    for fault in [
        "truncated",
        "checksum",
        "missing",
        "both",
        "all",
        "future",
        "seed",
        "stale",
    ] {
        let path = root.join(fault);
        let starting;
        {
            let mut profile = Profile::open(&path, &scene, &seed, true).unwrap();
            starting = profile.state.resources["realMoney"];
            let mut state = profile.state.clone();
            state.resources.insert("realMoney".into(), starting + 10);
            profile.commit(&scene, state).unwrap();
        }
        {
            // Save a session checkpoint at +10, then two distinct revisions.
            let mut profile = Profile::open(&path, &scene, &seed, true).unwrap();
            for amount in [20, 30] {
                let mut state = profile.state.clone();
                state
                    .resources
                    .insert("realMoney".into(), starting + amount);
                profile.commit(&scene, state).unwrap();
            }
        }
        let original = fs::read(path.join("state.json")).unwrap();
        match fault {
            "missing" => fs::remove_file(path.join("state.json")).unwrap(),
            "checksum" => {
                let mut json: serde_json::Value = serde_json::from_slice(&original).unwrap();
                json["state"]["resources"]["realMoney"] = 999999.into();
                fs::write(path.join("state.json"), serde_json::to_vec(&json).unwrap()).unwrap();
            }
            "future" | "seed" => {
                let mut json: serde_json::Value = serde_json::from_slice(&original).unwrap();
                if fault == "future" {
                    json["format"] = "warzone-desktop-save-v999".into();
                } else {
                    let mut state: State = serde_json::from_value(json["state"].take()).unwrap();
                    state.seed_sha256 = "different-seed".into();
                    json["sha256"] = digest(&serde_json::to_vec(&state).unwrap()).into();
                    json["state"] = serde_json::to_value(state).unwrap();
                }
                fs::write(path.join("state.json"), serde_json::to_vec(&json).unwrap()).unwrap();
            }
            "stale" => {
                for name in ["state.json", "state.bak"] {
                    fs::write(
                        path.join(format!(".{name}.{}.tmp", std::process::id())),
                        b"interrupted",
                    )
                    .unwrap();
                }
            }
            _ => {
                fs::write(path.join("state.json"), b"{\"format\":").unwrap();
                if matches!(fault, "both" | "all") {
                    fs::write(path.join("state.bak"), b"damaged backup").unwrap();
                }
                if fault == "all" {
                    fs::write(path.join("state.checkpoint.bak"), b"damaged checkpoint").unwrap();
                }
            }
        }
        let broken = fs::read(path.join("state.json")).ok();
        let result = Profile::open(&path, &scene, &seed, true);
        if matches!(fault, "all" | "future" | "seed") {
            assert!(result.is_err(), "{fault} was silently reset/replaced");
            assert_eq!(fs::read(path.join("state.json")).ok(), broken);
            continue;
        }
        let mut profile = result.unwrap_or_else(|error| panic!("{fault}: {error}"));
        let expected = if fault == "both" {
            10
        } else if fault == "stale" {
            30
        } else {
            20
        };
        assert_eq!(
            profile.state.resources["realMoney"],
            starting + expected,
            "{fault}"
        );
        assert_eq!(profile.recovered_from.is_some(), fault != "stale");
        if fault != "stale" && fault != "missing" {
            let quarantined: Vec<_> = fs::read_dir(&path)
                .unwrap()
                .map(Result::unwrap)
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".state.damaged.")
                })
                .collect();
            assert_eq!(quarantined.len(), 1, "{fault}");
            assert_eq!(fs::read(quarantined[0].path()).unwrap(), broken.unwrap());
        }
        // Recovery must also support the next durable write and a clean reopen.
        let mut state = profile.state.clone();
        state.resources.insert("realMoney".into(), starting + 40);
        profile.commit(&scene, state).unwrap();
        drop(profile);
        let reopened = Profile::open(&path, &scene, &seed, true).unwrap();
        assert_eq!(reopened.state.resources["realMoney"], starting + 40);
        assert!(reopened.recovered_from.is_none());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn every_priced_plot_can_be_bought_picked_and_reopened() {
    let (scene, mut state, seed) = fixture();
    state.resources.insert("realMoney".into(), 1_000_000);
    let initial = state.systems.as_ref().unwrap().preferences["expansionsMap"]
        .as_object()
        .unwrap()
        .len();
    let count = scene.expansions.as_ref().unwrap().prices.len();
    assert_eq!(count, 100);
    let mut purchases = 0;
    let mut spent = 0;
    while let Some(id) = state.available_expansions(&scene).first().copied() {
        let [x, y] = expansion_position(id as i32).unwrap();
        let point = scene
            .projection
            .project((x * 6 + 3) as f64, (y * 6 + 3) as f64);
        for zoom in [0.12, 0.5, 1., 2.] {
            let camera = Camera {
                x: point[0],
                y: point[1],
                zoom,
                width: 1920,
                height: 1080,
            };
            assert_eq!(
                state.expansion_at(&scene, &camera, camera.screen(point)),
                Some(id)
            );
        }
        let price = state.expansion_quote(&scene, id).unwrap().cash;
        let (next, _) = state
            .buy_expansion(&scene, id, Payment::Cash, 1_800_000_000 + purchases)
            .unwrap();
        assert!(
            next.buy_expansion(&scene, id, Payment::Cash, 1_800_000_001 + purchases)
                .is_err()
        );
        spent += price;
        purchases += 1;
        state = next;
    }
    assert_eq!(purchases as usize + initial, count);
    assert_eq!(state.resources["realMoney"], 1_000_000 - spent);
    assert!(state.available_expansions(&scene).is_empty());
    state.validate(&scene).unwrap();
    let path = std::env::temp_dir().join(format!("warzone-land-regression-{}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    {
        let mut profile = Profile::open(&path, &scene, &seed, true).unwrap();
        profile.commit(&scene, state.clone()).unwrap();
    }
    {
        let profile = Profile::open(&path, &scene, &seed, true).unwrap();
        assert_eq!(profile.state.resources, state.resources);
        assert!(profile.state.available_expansions(&scene).is_empty());
    }
    std::fs::remove_dir_all(path).unwrap();

    // From this same, fully purchased map, build on each of the three
    // deposits and verify the original first price and the two new tiers.
    use warzone_app_client::{construction::HARVESTER, world::SW};
    state.resources.insert("playMoney".into(), 10_000);
    let mut used = Vec::new();
    let mut word = 0u32;
    for (i, (price, duration)) in [(100, 300), (200, 600), (300, 900)].into_iter().enumerate() {
        let site = state.harvester_site(&scene).expect("free owned deposit");
        assert!(!used.contains(&site));
        used.push(site);
        let coins = state.resources["playMoney"];
        state = state
            .buy_building(
                &scene,
                NewPlacement::new(HARVESTER, site, SW),
                1_800_000_200 + i as i64,
                || {
                    word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    Ok(word)
                },
            )
            .unwrap()
            .0;
        assert_eq!(state.resources["playMoney"], coins - price);
        assert_eq!(
            state.entities[state.selected.as_ref().unwrap()]["buildTotalTime"],
            duration
        );
    }
    let uid = state.selected.clone().unwrap();
    assert!(state.begin_layout(&scene, &uid, false).is_err());
    if scene
        .world
        .as_ref()
        .unwrap()
        .flash_rotations
        .contains(&HARVESTER)
    {
        use warzone_app_client::world::{NE, NW, SE};
        for direction in [SE, NE, NW, SW] {
            let edit = state.begin_layout(&scene, &uid, true).unwrap();
            assert_eq!(edit.direction, direction);
            let mut moved = edit.clone();
            moved.x += 1;
            assert!(state.placement(&scene, &moved).is_err());
            state = state.apply_layout(&scene, &edit, 1_800_000_210).unwrap().0;
            state.validate(&scene).unwrap();
        }
    } else {
        assert!(state.begin_layout(&scene, &uid, true).is_err());
    }
    assert_eq!(state.building_count(HARVESTER), 3);
    assert!(state.harvester_site(&scene).is_none());
    assert!(state.building_placement_offer(&scene, HARVESTER).is_err());
}

#[test]
fn map_only_zones_never_offer_a_dead_purchase() {
    let (scene, state, _) = fixture();
    for id in [49, 70, 95, 789, 870, 871, 956, 957, 1046] {
        assert!(!state.available_expansions(&scene).contains(&id));
        assert!(state.expansion_quote(&scene, id).is_err());
    }
}

#[test]
fn bottom_transition_blocks_its_controls_but_accepts_rapid_map_clicks() {
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let mut motion = BottomPlayback::default();
    let mut view = View::default();
    motion.apply("none".into(), 84., &camera, 0., &mut view);
    motion.apply("selected".into(), 84., &camera, 0.01, &mut view);
    assert!(motion.active(0.02));
    for time in [0.02, 0.04, 0.08, 0.12, 0.16, 0.20, 0.26] {
        assert!(!motion.blocks_point(time, [480., 300.]));
        assert!(motion.blocks_point(time, [480., 620.]));
    }
    assert!(!motion.blocks_point(0.32, [480., 620.]));
    assert!(!view.modal);
}

#[test]
fn animation_frames_are_shared_by_entity_clones() {
    let (scene, _, _) = fixture();
    let mut checked = 0;
    for entity in &scene.entities {
        let copy = entity.clone();
        for (a, b) in entity.tracks.iter().zip(copy.tracks.iter()) {
            assert!(Arc::ptr_eq(&a.frames, &b.frames));
            if let (Some(a), Some(b)) = (&a.ambient, &b.ambient) {
                assert!(Arc::ptr_eq(a, b));
            }
            checked += 1;
        }
    }
    assert!(checked > 100);
}

#[test]
fn all_base_models_upgrades_working_and_battle_idle_use_complete_timelines() {
    let (mut scene, _, _) = fixture();
    // Match the real startup path: the initial language is applied after load.
    scene.select_language(1).unwrap();
    let check = |tracks: &[warzone_app_client::Track]| {
        for t in tracks.iter().filter(|t| t.fps > 0.) {
            assert!(
                t.ambient.is_some(),
                "Missing ambient timeline: {}",
                t.texture
            );
        }
    };
    for entity in &scene.entities {
        check(&entity.tracks);
    }
    let world = scene.world.as_ref().unwrap();
    for def in world.catalog.values() {
        for tracks in def.variants.values() {
            check(tracks);
        }
    }
    for work in world.working.values() {
        for tracks in work.normal.values().chain(work.alternate.values()) {
            check(tracks);
        }
    }
    for model in scene.upgrades.as_ref().unwrap().models.values() {
        for tracks in model.variants.values() {
            check(tracks);
        }
    }
    let combat = scene.combat.as_ref().unwrap();
    for tracks in combat
        .sprites
        .values()
        .chain(combat.views.values().flat_map(|v| v.sprites.values()))
    {
        check(tracks);
    }
    // Attacks/runs/deaths have event clocks and one-shot lifetimes, not idle phases.
    for tracks in combat.animations.values() {
        assert!(tracks.iter().all(|t| t.ambient.is_none()));
    }
}

#[test]
fn replay_button_uses_selected_language_without_losing_ambient_clips() {
    use warzone_app_client::{interface::Action, interface_campaign};
    let (mut scene, mut state, _) = fixture();
    let original = scene.clone();
    let mission_id = scene
        .combat
        .as_ref()
        .unwrap()
        .campaign()
        .next()
        .unwrap()
        .mission_id;
    state
        .systems
        .as_mut()
        .unwrap()
        .preferences
        .insert(format!("Mission-{mission_id}"), true.into());
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1920,
        height: 1080,
    };
    for (language, text) in [
        (0, "Replay mission"),
        (1, "Пройти снова"),
        (2, "重玩任务"),
        (0, "Replay mission"),
    ] {
        state
            .systems
            .as_mut()
            .unwrap()
            .preferences
            .insert("langID".into(), language.into());
        scene.select_language(language).unwrap();
        let mut view = View::default();
        assert!(interface_campaign::build(
            &mut view,
            &scene,
            &state,
            &camera,
            Some(0),
            [0., 0.],
            2.
        ));
        assert!(view.draws.iter().any(|d| matches!(
            d.node.id.as_str(),
            "startmissionbtn_txt" | "play_txt"
        ) && d.node.text == text));
        assert!(view.hits.iter().any(|h| h.action == Action::Primary));
        for (&id, def) in &original.world.as_ref().unwrap().catalog {
            for (&direction, tracks) in &def.variants {
                for (a, b) in tracks
                    .iter()
                    .zip(&scene.world.as_ref().unwrap().catalog[&id].variants[&direction])
                {
                    if let Some(clip) = &a.ambient {
                        assert!(Arc::ptr_eq(
                            clip,
                            b.ambient
                                .as_ref()
                                .expect("Language projection dropped ambient clip")
                        ));
                    }
                }
            }
        }
    }
}

#[test]
fn trooper_plays_all_fifty_idle_frames_and_flag_keeps_the_original_period() {
    let (scene, _, _) = fixture();
    let world = scene.world.as_ref().unwrap();
    let tracks = &world.catalog[&2001].variants[&warzone_app_client::world::SE];
    let body = tracks
        .iter()
        .find(|t| {
            t.ambient
                .as_ref()
                .is_some_and(|c| !c.symbol.contains("_shadow_"))
        })
        .unwrap();
    let clip = body.ambient.as_ref().unwrap();
    assert_eq!(clip.fps, 8.);
    let warzone_app_client::animation::Kind::Clip { frames } = &clip.nodes[clip.roots[0]].kind
    else {
        panic!("Not a unit clip")
    };
    assert_eq!(frames.len(), 50);
    let sprites = |track: &warzone_app_client::Track, t| {
        serde_json::to_value(track.frame(t).collect::<Vec<_>>()).unwrap()
    };
    assert_ne!(sprites(body, 0.0001), sprites(body, 1.5001));
    assert_eq!(sprites(body, 0.0001), sprites(body, 6.2501));
    let flag = world.catalog[&1003].variants[&warzone_app_client::world::SE]
        .iter()
        .find(|t| t.fps > 0.)
        .unwrap();
    let clip = flag.ambient.as_ref().unwrap();
    assert_eq!(clip.symbol, "bs_animations_001_barracks_se_idle");
    assert_eq!(
        clip.fps,
        if world.flash_rotations.contains(&1003) {
            30.
        } else {
            15.
        }
    );
    assert_eq!(sprites(flag, 0.0001), sprites(flag, 20. / 15. + 0.0001));
    assert_ne!(sprites(flag, 0.0001), sprites(flag, 2.0001));
}

#[test]
fn flash_tent_flags_play_full_child_loops_on_both_sides_in_all_four_facings() {
    use warzone_app_client::world::{NE, NW, SE, SW};
    let (mut scene, _, _) = fixture();
    if !scene
        .world
        .as_ref()
        .unwrap()
        .flash_rotations
        .contains(&1003)
    {
        return;
    }
    scene.select_language(1).unwrap();
    let world = scene.world.as_ref().unwrap();
    let combat = scene.combat.as_ref().unwrap();
    for (side, suffix) in [("", ""), ("black/", "_black")] {
        for (facing, key) in [("ne", NE), ("nw", NW), ("se", SE), ("sw", SW)] {
            for id in [1003, 1034, 1500] {
                let track = &combat.sprites[&format!("{id}/{side}{facing}/done")][2];
                let clip = track.ambient.as_ref().unwrap();
                assert_eq!(
                    clip.symbol,
                    format!("bs_animations_001_barracks{suffix}_{facing}_idle")
                );
                assert_eq!(track.texture, clip.texture);
                assert_eq!((track.fps, track.frames.len()), (30., 40));
                let frame = |i: u32| track.frame((f64::from(i) + 0.5) / 30.).next().unwrap();
                let cells: std::collections::BTreeSet<_> = (0..40).map(|i| frame(i).src).collect();
                assert_eq!(cells.len(), 40);
                assert_eq!(frame(40).src, frame(0).src);
                assert!((1..40).all(|i| frame(i).rect == frame(0).rect));
                if side.is_empty() {
                    let base = &world.catalog[&id].variants[&key][2];
                    assert!(Arc::ptr_eq(clip, base.ambient.as_ref().unwrap()));
                    if id == 1003 {
                        let mercenary = &world.catalog[&1803].variants[&key][2];
                        assert!(Arc::ptr_eq(clip, mercenary.ambient.as_ref().unwrap()));
                    }
                }
            }
        }
    }
}

#[test]
fn hospital_flags_outlive_the_six_second_staff_loop_in_every_direction() {
    use warzone_app_client::unit_recovery::HOSPITAL;
    let (mut scene, _, _) = fixture();
    scene.select_language(1).unwrap();
    let world = scene.world.as_ref().unwrap();
    if !world.flash_rotations.contains(&HOSPITAL) {
        return;
    }
    let variants = &world.catalog[&HOSPITAL].variants;
    assert_eq!(variants.len(), 4);
    for (direction, tracks) in variants {
        let [_, _, staff, flags] = tracks.as_slice() else {
            panic!("expected independent hospital staff and flags");
        };
        let working = &world.working[&HOSPITAL].normal[direction][0];
        assert_eq!((working.fps, working.frames.len()), (25., 200));
        assert_eq!((staff.fps, staff.frames.len()), (25., 150));
        assert_eq!((flags.fps, flags.frames.len()), (25., 40));
        let frame = |i: u32| flags.frame((f64::from(i) + 0.5) / 25.).next().unwrap().src;
        let cells: std::collections::BTreeSet<_> = (0..40).map(frame).collect();
        assert_eq!(cells.len(), 40);
        assert_eq!(frame(150), frame(30));
        assert_eq!(frame(160), frame(0));
    }
}

#[test]
fn independent_object_clocks_survive_world_rebuilds_and_large_time_values() {
    use warzone_app_client::animation::idle_time;
    let (scene, state, _) = fixture();
    let a = state.world_entities(&scene).unwrap();
    let b = state.world_entities(&scene).unwrap();
    let units: Vec<_> = a.iter().filter(|e| e.type_id == 2001).collect();
    let times: std::collections::BTreeSet<_> = units
        .iter()
        .map(|e| (idle_time(&e.uid, 0.) * 8.) as u64 % 50)
        .collect();
    assert!(
        times.len() > 1,
        "Identical squads must not share an idle phase"
    );
    for entity in a
        .iter()
        .filter(|e| e.tracks.iter().any(|t| t.ambient.is_some()))
    {
        let same = b.iter().find(|e| e.uid == entity.uid).unwrap();
        assert_eq!(idle_time(&entity.uid, 217.71), idle_time(&same.uid, 217.71));
        assert!(
            (idle_time(&entity.uid, 217.71) - idle_time(&entity.uid, 217.70) - 0.01).abs() < 1e-10
        );
        for (a, b) in entity.tracks.iter().zip(&same.tracks) {
            if let (Some(a), Some(b)) = (&a.ambient, &b.ambient) {
                assert!(Arc::ptr_eq(a, b));
            }
        }
    }
}

#[test]
fn mission_briefing_retains_the_campaign_map_and_its_offset() {
    use warzone_app_client::{interface::Action, interface_campaign};
    let (scene, state, _) = fixture();
    for (width, height) in [(960, 640), (1920, 1080)] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height,
        };
        let offset = [75., 210.];
        let mut map = View::default();
        let mut briefing = View::default();
        assert!(interface_campaign::build(
            &mut map, &scene, &state, &camera, None, offset, 1.25,
        ));
        assert!(interface_campaign::build(
            &mut briefing,
            &scene,
            &state,
            &camera,
            Some(0),
            offset,
            1.25,
        ));
        assert!(briefing.draws.len() > map.draws.len());
        assert_eq!(
            serde_json::to_value(&briefing.draws[..map.draws.len()]).unwrap(),
            serde_json::to_value(&map.draws).unwrap(),
        );
        assert!(
            briefing
                .hits
                .iter()
                .all(|hit| matches!(hit.action, Action::Close | Action::Primary))
        );
    }
}

#[test]
fn starting_a_campaign_without_troops_returns_the_original_warning() {
    use warzone_app_client::mission::Command;
    let (scene, mut state, _) = fixture();
    let combat = scene.combat.as_ref().unwrap();
    for troop in state.mission_roster(&scene) {
        state = state.demolish(&scene, &troop.uid, 1).unwrap().0;
    }
    let name = combat.campaign_names().next().unwrap().clone();
    let parent = combat.missions[&name].parent;
    state
        .systems
        .as_mut()
        .unwrap()
        .set(format!("Mission-{parent}"), 1);
    state.validate(&scene).unwrap();
    assert!(state.mission_roster(&scene).is_empty());
    assert!(state.mission_access(&scene, &name).is_ok());
    assert_eq!(
        state
            .mission_apply(&scene, &Command::Open(name), 1)
            .err()
            .unwrap(),
        "У тебя нет армии! Отправляйся на базу и начни тренировку войск.",
    );
    assert!(state.mission.is_none());
}

#[test]
fn wide_panels_cover_the_viewport_and_controls_follow_their_art() {
    use warzone_app_client::interface::{self, Action, Screen};
    let (scene, state, _) = fixture();
    for (width, height) in [(1420, 800), (1910, 910), (2560, 1080)] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height,
        };
        for screen in [Screen::Inventory, Screen::Settings] {
            let view = interface::build(&scene, &state, &camera, Some(screen), None, false, false)
                .unwrap();
            let close = view
                .hits
                .iter()
                .find(|h| h.action == Action::Close)
                .unwrap();
            if screen == Screen::Inventory {
                let panel = view
                    .draws
                    .iter()
                    .find(|d| d.node.id == "panel")
                    .unwrap()
                    .node
                    .rect;
                assert!((panel[0] * 2. + panel[2] - width as f64).abs() < 1.);
                assert!((panel[1] * 2. + panel[3] - height as f64).abs() < 1.);
                assert!(panel[0] >= 0. && panel[1] >= 0.);
                assert!(close.rect[0] > panel[0] + panel[2] * 0.9);
                assert!(close.rect[0] + close.rect[2] < panel[0] + panel[2]);
            } else {
                assert!(view.draws.iter().any(|d| d.node.kind == "image"
                    && d.node.id.is_empty()
                    && d.node.rect[0] <= 1.
                    && d.node.rect[0] + d.node.rect[2] >= width as f64 - 1.));
                assert!(close.rect[0] > width as f64 * 0.8);
            }
            assert_eq!(
                view.hit(
                    (close.rect[0] + close.rect[2] / 2.) as i32,
                    (close.rect[1] + close.rect[3] / 2.) as i32
                ),
                Some(Action::Close)
            );
        }
        for panel in ["achievements", "leagues", "leagues_help", "pvp"] {
            let mut view = View::default();
            if panel == "achievements" {
                warzone_app_client::interface_achievements::build(
                    &mut view, &scene, &state, &camera, 0.,
                )
                .unwrap();
            } else if panel == "leagues" {
                warzone_app_client::interface_leagues::build(
                    &mut view, &scene, &state, &camera, 0, None,
                )
                .unwrap();
            } else if panel == "leagues_help" {
                warzone_app_client::interface_leagues::help(&mut view, &scene, &state, &camera, 0.)
                    .unwrap();
            } else {
                warzone_app_client::interface_pvp::profile(&mut view, &scene, &state, &camera, 0)
                    .unwrap();
            }
            assert!(view.draws.iter().any(|d| d.node.kind == "image"
                && d.node.id.is_empty()
                && d.node.rect[0] <= 1.
                && d.node.rect[0] + d.node.rect[2] >= width as f64 - 1.));
            let close = view
                .hits
                .iter()
                .find(|h| h.action == Action::Close)
                .unwrap();
            assert!(close.rect[0] > width as f64 * 0.8, "{panel}");
            assert_eq!(
                view.hit(
                    (close.rect[0] + close.rect[2] / 2.) as i32,
                    (close.rect[1] + close.rect[3] / 2.) as i32
                ),
                Some(Action::Close)
            );
        }
        let root = interface::wide_panel(
            &scene.interface.as_ref().unwrap().symbols["deployment"],
            &camera,
            &["battlestart_btn", "battlestart_txt", "battlereturn_btn"],
        );
        let scale = warzone_app_client::hud::scale(&camera);
        assert!((root.size[0] * scale - width as f64).abs() < 0.01);
        assert!(root.buttons["battlestart_btn"][0] * scale > width as f64 * 0.75);
    }
}

#[test]
fn academy_trees_cover_wide_and_tall_viewports_while_scrolling() {
    let (scene, state, _) = fixture();
    let upgrades = scene.upgrades.as_ref().unwrap();
    let (mut dashed_links, mut round_turns) = (0, 0);
    for (width, height) in [
        (960, 640),
        (1920, 1080),
        (2560, 1080),
        (844, 390),
        (390, 844),
    ] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height,
        };
        for unit in &upgrades.unit_order {
            let layers = upgrades.layers(*unit).unwrap();
            for scroll in [0., 500.] {
                let mut view = View::default();
                assert!(warzone_app_client::interface_upgrades::build(
                    &mut view,
                    &scene,
                    &state,
                    &camera,
                    Some(*unit),
                    None,
                    scroll,
                ));
                let background = view
                    .draws
                    .iter()
                    .find(|d| d.node.id == "background")
                    .unwrap();
                assert_eq!(
                    background.node.rect,
                    [0., 0., width as f64, height as f64],
                    "unit {unit}, {width}x{height}, scroll {scroll}"
                );
                let close = view
                    .hits
                    .iter()
                    .find(|h| h.action == warzone_app_client::interface::Action::Close)
                    .unwrap();
                assert!(close.rect[0] + close.rect[2] <= width as f64);
                assert!(close.rect[1] + close.rect[3] <= height as f64);
                dashed_links += view
                    .draws
                    .iter()
                    .filter(|d| d.node.id == "academy_connector_dash")
                    .count();
                round_turns += view
                    .draws
                    .iter()
                    .filter(|d| {
                        d.node.id == "academy_connector_turn" && d.node.rect[2] == d.node.rect[3]
                    })
                    .count();
                let backdrop = |id| {
                    let group = format!("upgrade_cell_{id}");
                    view.draws
                        .iter()
                        .find(|d| d.node.parents.first() == Some(&group))
                        .unwrap()
                        .node
                        .rect
                };
                for pair in layers.windows(2) {
                    if pair[0].len() != 1
                        || pair[1].len() != 3
                        || upgrades.items[&pair[0][0]].model(*unit).is_none()
                    {
                        continue;
                    }
                    let [x, y, w, h] = backdrop(pair[0][0]);
                    let turns = view
                        .draws
                        .iter()
                        .filter_map(|d| {
                            let [tx, ty, tw, th] = d.node.rect;
                            (d.node.id == "academy_connector_turn"
                                && (tx + tw / 2. - (x + w * 0.77)).abs() < 0.001)
                                .then_some(ty + th / 2.)
                        })
                        .collect::<Vec<_>>();
                    assert!(
                        turns.iter().any(|&ty| ty < y),
                        "Missing upper turn for unit {unit}"
                    );
                    assert!(
                        turns.iter().any(|&ty| ty > y + h),
                        "Missing lower turn for unit {unit}"
                    );
                }
                for layer in &layers {
                    let mut cards: Vec<_> = layer.iter().map(|id| backdrop(*id)).collect();
                    cards.sort_by(|a, b| a[1].total_cmp(&b[1]));
                    for card in &cards {
                        let lane = (card[1] + card[3] / 2.) / (height as f64 / 3.) - 0.5;
                        assert!((0. ..=2.).contains(&lane.round()));
                        assert!((lane - lane.round()).abs() < 0.001);
                        if cards.len() == 1 {
                            assert!((lane - 1.).abs() < 0.001);
                        }
                    }
                    assert!(
                        cards
                            .windows(2)
                            .all(|pair| pair[0][1] + pair[0][3] <= pair[1][1])
                    );
                    for id in layer {
                        let [x, y, w, h] = backdrop(*id);
                        let scale = warzone_app_client::hud::scale(&camera);
                        let gap = 6. * scale;
                        let endpoints = view
                            .draws
                            .iter()
                            .filter(|d| {
                                let [ax, ay, aw, ah] = d.node.rect;
                                d.node.id == "academy_connector_arrow"
                                    && if aw > ah {
                                        (ax + aw + gap - x).abs() < 0.001
                                            && ay >= y
                                            && ay + ah <= y + h
                                    } else {
                                        ax >= x
                                            && ax + aw <= x + w
                                            && ((ay + ah + gap - y).abs() < 0.001
                                                || (ay - gap - y - h).abs() < 0.001)
                                    }
                            })
                            .count();
                        assert_eq!(
                            endpoints,
                            upgrades.items[id].parents.len(),
                            "unit {unit}, upgrade {id}"
                        );
                    }
                }
                // A third prerequisite may feed into the row above it. The
                // two existing tracks must not move just because that row ends.
                let center = |id| {
                    let r = backdrop(id);
                    r[1] + r[3] / 2.
                };
                // The branch order is a presentation choice, separate from
                // prerequisite order. Keep the entire chain in the same row.
                match unit {
                    2005 => {
                        assert!(center(11113) < center(11112));
                        assert_eq!(center(11113), center(11115));
                        assert_eq!(center(11112), center(11114));
                    }
                    2009 => {
                        assert!(center(11127) < center(11126));
                        assert!(center(11126) < center(11128));
                        assert_eq!(center(11127), center(11135));
                        assert_eq!(center(11126), center(11129));
                    }
                    2011 => {
                        assert!(center(11183) < center(11184));
                        assert!(center(11184) < center(11055));
                        assert_eq!(center(11183), center(11186));
                        assert_eq!(center(11055), center(11185));
                    }
                    _ => {}
                }
                let continuations = match unit {
                    2005 => [(11009, 11111, 11014), (11010, 11013, 11015)],
                    2007 => [(11024, 11117, 11029), (11025, 11028, 11030)],
                    2017 => [(11017, 11105, 11022), (11018, 11021, 11110)],
                    _ => continue,
                };
                for (start, linked, end) in continuations {
                    assert!((center(start) - center(linked)).abs() < 0.001);
                    assert!((center(linked) - center(end)).abs() < 0.001);
                }
            }
        }
    }
    assert!(dashed_links > 0 && round_turns > 0);
}

#[test]
fn russian_tank_quest_and_material_descriptions_match_gameplay() {
    let (mut scene, _, _) = fixture();
    scene.select_language(1).unwrap();
    let quests = &scene.progression.as_ref().unwrap().quests;
    let quest = quests.iter().find(|q| q.id == 129).unwrap();
    assert_eq!(quest.exercises[0].item_id, 10005);
    assert_eq!(quest.exercises[1].item_id, 2011);
    assert_eq!(scene.item_name(2011, ""), "Танк СТ-105");
    assert_eq!(
        quest.exercises[0].text,
        "Проведи исследование Танка СТ-105."
    );
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    for (id, description) in [
        (4807, "Попадается в своих и вражеских добывающих зданиях."),
        (
            4808,
            "Добываются при разрушении вражеских штабов, лабораторий, академий и центров исследований.",
        ),
    ] {
        let mut v = View::default();
        warzone_app_client::interface_upgrades::material_info(&mut v, &scene, &camera, id);
        assert!(
            v.draws
                .iter()
                .any(|d| d.node.id == "description_txt" && d.node.text.ends_with(description))
        );
    }
    scene.select_language(2).unwrap();
    let quests = &scene.progression.as_ref().unwrap().quests;
    let quest = quests.iter().find(|q| q.id == 129).unwrap();
    assert!(quest.exercises[0].text.contains("ST-105"));
}

#[test]
fn academy_lists_the_tank_discount_before_the_production_time_change() {
    let (mut scene, _, _) = fixture();
    for (language, expected) in [
        (1, "Экономит 20%\nПроизводство: −30 минут"),
        (0, "Reduces costs 20%\nProduction: −30 minutes"),
        (2, "减少成本 20%\n生产: −30 分钟"),
    ] {
        scene.select_language(language).unwrap();
        let item = &scene.upgrades.as_ref().unwrap().items[&11138];
        assert_eq!(
            warzone_app_client::interface_upgrades::description(&scene, item)
                .replace('\u{a0}', " "),
            expected
        );
    }
}

#[test]
fn academy_training_effects_wrap_inside_the_card_without_splitting_the_duration() {
    let (mut scene, state, _) = fixture();
    scene.select_language(1).unwrap();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1920,
        height: 1080,
    };
    let scale = warzone_app_client::hud::scale(&camera);
    for (unit, upgrade) in [(2005, 11010), (2017, 11106)] {
        let mut view = View::default();
        assert!(warzone_app_client::interface_upgrades::build(
            &mut view,
            &scene,
            &state,
            &camera,
            Some(unit),
            None,
            0.,
        ));
        let group = format!("upgrade_cell_{upgrade}");
        let nodes: Vec<_> = view
            .draws
            .iter()
            .filter(|d| d.node.parents.first() == Some(&group))
            .collect();
        let card = nodes[0].node.rect;
        let label = &nodes
            .iter()
            .find(|d| d.node.id == "upgrade_modifires_txt")
            .unwrap()
            .node;
        assert!(label.multiline);
        assert!(label.text.ends_with("−3\u{a0}минуты"));
        assert!(label.rect[0] + label.rect[2] <= card[0] + card[2] - 7. * scale + 0.001);
    }
}

#[test]
fn academy_completion_uses_the_full_progress_track_only_at_100_percent() {
    use warzone_app_client::interface_upgrades::build;
    let (scene, mut state, _) = fixture();
    let upgrades = scene.upgrades.as_ref().unwrap();
    let unit = upgrades.unit_order[0];
    let ids: Vec<_> = upgrades
        .layers(unit)
        .unwrap()
        .into_iter()
        .flatten()
        .collect();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let group = format!("upgrades_unit_{unit}");
    for completed in [0, 1, ids.len()] {
        let systems = state.systems.as_mut().unwrap();
        for (i, id) in ids.iter().enumerate() {
            systems.set(format!("Upgrade-{id}"), i64::from(i < completed));
        }
        let mut view = View::default();
        assert!(build(&mut view, &scene, &state, &camera, None, None, 0.));
        let draw = |id| {
            view.draws
                .iter()
                .find(|d| d.node.id == id && d.node.parents.first() == Some(&group))
                .unwrap()
        };
        let bar = draw("progressbar");
        let frame = draw("progress").node.rect;
        assert_eq!(bar.progress, completed as f64 / ids.len() as f64);
        assert_eq!(
            draw("progress_text").node.text,
            format!("{}%", completed * 100 / ids.len())
        );
        let left = bar.node.rect[0] - frame[0];
        let right = frame[0] + frame[2] - bar.node.rect[0] - bar.node.rect[2] * bar.progress;
        if completed == ids.len() {
            assert!(
                (right - left).abs() < 0.001,
                "The completed fill should reach both inner edges"
            );
        } else {
            assert!(right > left);
        }
    }
}

#[test]
fn academy_upgrade_dialogs_keep_the_scrolled_tree_behind_them() {
    use warzone_app_client::{
        interface::Action,
        interface_upgrades::{Detail, build},
    };
    let (scene, state, _) = fixture();
    let upgrades = scene.upgrades.as_ref().unwrap();
    let unit = upgrades.unit_order[0];
    let upgrade = upgrades.layers(unit).unwrap()[0][0];
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1920,
        height: 1080,
    };
    let scroll = 240.;
    let mut tree = View::default();
    assert!(build(
        &mut tree,
        &scene,
        &state,
        &camera,
        Some(unit),
        None,
        scroll
    ));
    for info in [false, true] {
        let mut dialog = View::default();
        assert!(build(
            &mut dialog,
            &scene,
            &state,
            &camera,
            Some(unit),
            Some(Detail { id: upgrade, info }),
            scroll
        ));
        assert!(dialog.modal);
        assert_eq!(dialog.scroll_max, tree.scroll_max);
        assert_eq!(dialog.draws[tree.draws.len()].node.id, "source_popup_shade");
        for (actual, expected) in dialog.draws.iter().zip(&tree.draws) {
            assert_eq!(actual.node.id, expected.node.id);
            assert_eq!(actual.node.rect, expected.node.rect);
        }
        assert!(dialog.hits.iter().any(|h| h.action == Action::Close));
        assert!(
            !dialog
                .hits
                .iter()
                .any(|h| matches!(h.action, Action::UpgradeOpen(_) | Action::UpgradeInfo(_)))
        );
    }
}

#[test]
fn right_side_story_keeps_its_distance_from_the_right_edge() {
    let (scene, state, _) = fixture();
    let mut previous: Option<f64> = None;
    let mut balloon_edge: Option<f64> = None;
    for width in [1420, 1920, 2560] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height: 800,
        };
        let mut view = View::default();
        warzone_app_client::interface_story::add_message(
            &mut view,
            &scene,
            &state,
            &camera,
            "#dialog_stein_right",
            "В атаку!",
        )
        .unwrap();
        let portrait = view
            .draws
            .iter()
            .find(|d| d.node.parents.iter().any(|p| p == "source_story_portrait"))
            .unwrap();
        let distance = width as f64 - portrait.node.rect[0] - portrait.node.rect[2];
        if let Some(previous) = previous {
            assert!((distance - previous).abs() < 0.01);
        }
        previous = Some(distance);
        let text = view.draws.iter().find(|d| d.node.id == "hint_txt").unwrap();
        let edge = width as f64 - text.node.rect[0] - text.node.rect[2];
        if let Some(previous) = balloon_edge {
            assert!((edge - previous).abs() < 0.01);
        }
        balloon_edge = Some(edge);
    }
}

#[test]
fn inventory_actions_follow_the_selected_tab_and_actual_stock() {
    use warzone_app_client::interface::{Action, inventory};
    let (mut scene, mut state, _) = fixture();
    // Older packs have a single baked frame. Exercise the split button
    // even when testing against such a pack, using a known valid texture.
    let ui = scene.interface.as_mut().unwrap();
    let texture = ui.symbols["inventory_item_template"].nodes[0]
        .texture
        .clone();
    for key in ["arrows", "close"] {
        ui.inventory_art
            .entry(key.into())
            .or_insert_with(|| texture.clone());
    }
    state.inventory.clear();
    state.inventory.insert("4579".into(), 1);
    state.inventory.insert("4581".into(), 0);
    assert_eq!(inventory::initial(&state), 1);
    for id in [2028, 2100, 2112, 2113] {
        state.inventory.insert(id.to_string(), 1);
    }
    assert_eq!(inventory::initial(&state), 0);
    let camera = Camera {
        width: 844,
        height: 390,
        x: 0.,
        y: 0.,
        zoom: 1.,
    };
    for tab in 0..=2 {
        let v = inventory::build(&scene, &state, &camera, tab);
        let hit = |action| v.hits.iter().any(|h| h.action == action);
        // All currently available stock fits a single page. Neither side
        // of the frame should accept clicks or get press feedback.
        let panel = &v.draws.iter().find(|d| d.node.id == "panel").unwrap().node;
        let [left, top, width, height] = panel.rect;
        assert!(
            v.draws
                .iter()
                .any(|d| d.node.id == "arrows" && d.node.kind == "image")
        );
        for side in [0.02, 0.98] {
            assert_eq!(
                v.hit((left + side * width) as i32, (top + 0.5 * height) as i32),
                None
            );
        }
        for id in [2028, 2100, 2112, 2113] {
            assert_eq!(hit(Action::InventoryPlace(id)), tab == 0);
        }
        if tab == 0 {
            let mercenary = v
                .draws
                .iter()
                .find(|d| d.node.id == "inventory_icon")
                .unwrap();
            let [x, _, w, _] = mercenary.node.rect;
            let [left, _, width, _] = mercenary.clip.unwrap();
            assert!((x + w / 2. - left - width / 2.).abs() < 0.01);
            assert!(
                mercenary
                    .node
                    .parents
                    .iter()
                    .any(|p| p == "production_icon")
            );
            for id in [2028, 2100, 2112, 2113] {
                let d = &scene.combat.as_ref().unwrap().defs[&id];
                let gift = i64::from(id == 2100);
                for (key, base, bonus) in [
                    ("health", d.health, 0),
                    ("attack", d.attack, gift),
                    ("distance", d.distance, gift),
                    ("speed", d.speed, 0),
                ] {
                    let text =
                        (state.upgraded_stat(&scene, id, key, i64::from(base)) + bonus).to_string();
                    assert!(v.draws.iter().any(|d| d.node.id == format!("{key}_txt")
                        && d.node.text == text
                        && d.node.parents.contains(&format!("inventory_unit_{id}"))));
                }
            }
            assert_eq!(
                v.draws
                    .iter()
                    .filter(|d| d.node.id == "unit_ability_zombie")
                    .count(),
                2
            );
            assert!(v.draws.iter().any(|d| d.node.id == "unit_ability_knife"));
        }
        assert_eq!(hit(Action::Truce(4579, true)), tab == 1);
        assert!(!hit(Action::Truce(4581, true)));
        for h in &v.hits {
            let [x, y, w, hgt] = h.rect;
            assert!(x >= 0. && y >= 0. && x + w <= 844. && y + hgt <= 390.);
            assert_eq!(
                v.hit((x + w / 2.) as i32, (y + hgt / 2.) as i32),
                Some(h.action)
            );
        }
        let [x, y, w, h] = v
            .hits
            .iter()
            .find(|h| h.action == Action::Close)
            .unwrap()
            .rect;
        let mut pressed = v.clone();
        pressed.highlight_pressed(Some(Action::Close), [x + w / 2., y + h / 2.]);
        let lit: Vec<_> = pressed
            .draws
            .iter()
            .filter(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
            .map(|d| d.node.id.as_str())
            .collect();
        assert_eq!(lit, ["close"]);
    }
}

#[test]
fn inventory_taps_show_the_localized_academy_tip_next_to_the_selected_card() {
    use warzone_app_client::interface::{Action, inventory};
    use warzone_app_client::interface_upgrades;
    let (mut scene, mut state, _) = fixture();
    state.inventory.clear();
    for id in 4801..=4808 {
        state.inventory.insert(id.to_string(), 1);
    }
    state.inventory.insert("4579".into(), 1);
    for (lang, width, height, name) in [(1, 844, 390, "Иридий"), (0, 1920, 1080, "Iridium")] {
        scene.select_language(lang).unwrap();
        let camera = Camera {
            width,
            height,
            x: 0.,
            y: 0.,
            zoom: 1.,
        };
        let v = inventory::build(&scene, &state, &camera, 1);
        assert_eq!(scene.item_name(4807, ""), name);
        assert!(
            !v.hits
                .iter()
                .any(|h| h.action == Action::MaterialInfo(4579))
        );
        for id in 4801..=4808 {
            let action = Action::MaterialInfo(id);
            let [x, y, w, h] = v.hits.iter().find(|h| h.action == action).unwrap().rect;
            assert_eq!(
                v.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(action)
            );
            let mut shown = v.clone();
            interface_upgrades::material_info(&mut shown, &scene, &camera, id);
            let node = |key| &shown.draws.iter().find(|d| d.node.id == key).unwrap().node;
            assert_eq!(node("header_txt").text, scene.item_name(id, ""));
            assert!(!node("description_txt").text.is_empty());
            assert_eq!(node("material_edge").rect, [x, y, w, h]);
            let [a, b, c, d] = node("material_tip").rect;
            assert!(a >= 0. && b >= 0. && a + c <= width as f64 && b + d <= height as f64);
            assert!(b + d <= y || b >= y + h);
            assert_eq!(shown.hit(1, 1), Some(Action::Dismiss));
            shown.highlight_pressed(Some(Action::Dismiss), [1., 1.]);
            assert!(
                !shown.draws.iter().any(|d| d
                    .node
                    .parents
                    .iter()
                    .any(|p| p == "source_button_pressed"))
            );
        }
    }
}

#[test]
fn inventory_counts_are_foreground_above_large_resource_art() {
    use warzone_app_client::interface::{self, Screen};
    let (scene, mut state, _) = fixture();
    state.inventory.clear();
    state.inventory.insert("4807".into(), 2);
    state.inventory.insert("4801".into(), 3);
    state.inventory.insert("4808".into(), 4);
    let camera = Camera {
        x: 190.,
        y: 3054.,
        zoom: 0.85,
        width: 1920,
        height: 1080,
    };
    let view = interface::build(
        &scene,
        &state,
        &camera,
        Some(Screen::Inventory),
        None,
        false,
        false,
    )
    .unwrap();
    let last_image = view
        .draws
        .iter()
        .rposition(|d| d.node.kind == "image")
        .unwrap();
    let counts = view
        .draws
        .iter()
        .enumerate()
        .filter(|(_, d)| d.node.id == "number_txt")
        .collect::<Vec<_>>();
    assert_eq!(counts.len(), 3);
    for (index, draw) in counts {
        assert!(index > last_image);
        assert!(draw.clip.is_some());
        assert!(["x2", "x3", "x4"].contains(&draw.node.text.as_str()));
    }
    let ui = scene.interface.as_ref().unwrap();
    for id in [4807, 4808] {
        let texture = &ui.item_icons[&id].nodes[0].texture;
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == "inventory_icon" && d.node.texture == *texture)
        );
    }
}

#[test]
fn ministry_truce_is_consumed_once_extends_and_ends_on_attack() {
    use warzone_app_client::{
        interface::{self, Action},
        mission::Command,
        online,
        truce::{MID, OFFERS},
        world::SE,
    };
    let (mut scene, mut state, _) = fixture();
    if !scene
        .construction
        .as_ref()
        .unwrap()
        .buildings
        .contains_key(&MID)
    {
        return;
    }
    let wall = 1_795_000_000;
    state.resources.extend([
        ("level".into(), 9),
        ("exp".into(), 1000),
        ("playMoney".into(), 10000),
        ("fuel".into(), 2000),
        ("iron".into(), 100),
        ("realMoney".into(), 42),
    ]);
    state.sync_preferences();
    assert!(state.truce(&scene, 4579, false, wall).is_err());
    let mut early = state.clone();
    early.resources.insert("level".into(), 7);
    early.resources.insert("exp".into(), 640);
    early.sync_preferences();
    let item = &scene.shop.as_ref().unwrap().items[&MID];
    assert!(early.shop_locked(item));
    assert!(early.building_offer(&scene, MID).is_err());
    let early = early.unlock_shop_item(&scene, MID, wall).unwrap().0;
    assert_eq!(early.resources["realMoney"], 37);
    assert!(!early.shop_locked(item));
    assert!(early.building_offer(&scene, MID).is_ok());
    let [x, y] = (36..54)
        .flat_map(|x| (42..54).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(&scene, MID, "", x, y, SE).is_ok())
        .unwrap();
    let mut word = 0u32;
    let mut entropy = || {
        word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(word)
    };
    state = state
        .buy_building(
            &scene,
            NewPlacement::new(MID, [x, y], SE),
            wall,
            &mut entropy,
        )
        .unwrap()
        .0;
    let uid = state.selected.clone().unwrap();
    assert_eq!(state.resources["playMoney"], 7500);
    assert_eq!(state.resources["fuel"], 1500);
    assert_eq!(state.resources["iron"], 95);
    assert!(state.building_offer(&scene, MID).is_err());
    assert!(state.truce(&scene, 4579, false, wall).is_err());
    let now = wall + 300;
    state = state
        .finish_construction(&scene, &uid, now, &mut entropy)
        .unwrap()
        .0;
    assert!(state.truce(&scene, 9999, false, now).is_err());
    let mut end = now;
    let mut cash = 42;
    for (id, hours, price) in OFFERS {
        assert!(state.truce(&scene, id, true, now).is_err());
        state = state.truce(&scene, id, false, now).unwrap().0;
        // Activation can occur on a later release. The release checker pins
        // the duration for this ID even if the shop price changes.
        state = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        cash -= price;
        assert_eq!(state.resources["realMoney"], cash);
        assert!(state.truce(&scene, id, false, now).is_err());
        if id == 4579 {
            assert_eq!(state.truce_until(), 0);
        }
        let mut v = View::default();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 640,
            height: 360,
        };
        interface::mid::build(&mut v, &scene, &state, &camera, now);
        assert!(v.hits.iter().any(|h| h.action == Action::Truce(id, true)));
        assert_eq!(v.hits.len(), 5);
        for h in v.hits {
            let [x, y, w, h] = h.rect;
            assert!(x >= 0. && y >= 0. && x + w <= 640. && y + h <= 360.);
        }
        state = state.truce(&scene, id, true, now).unwrap().0;
        end += hours * 3600;
        assert_eq!(state.truce_until(), end);
        assert_eq!(state.resources["realMoney"], cash);
    }
    assert!(state.truce(&scene, 4579, false, now).is_err());
    let active = state.world_entities_at(&scene, Some(end - 1)).unwrap();
    assert!(state.world_visuals_changed(&scene, &active, end - 1, end));
    let idle = state.world_entities_at(&scene, Some(end)).unwrap();
    let tracks = |all: &[warzone_app_client::Entity]| {
        all.iter()
            .find(|e| e.uid == uid)
            .unwrap()
            .tracks
            .iter()
            .map(|t| t.texture.clone())
            .collect::<Vec<_>>()
    };
    assert_ne!(tracks(&active), tracks(&idle));
    let [cx, cy] = scene.projection.project(x as f64, y as f64);
    let camera = Camera {
        x: cx,
        y: cy,
        zoom: 1.,
        width: 1100,
        height: 658,
    };
    let markers = |at, selected| {
        warzone_app_client::world_markers::build_selected(
            &scene, &state, &camera, at, None, 0., selected,
        )
    };
    let marker = format!("world:{uid}:");
    let plain = markers(end - 1, None);
    let mut selected = markers(end - 1, Some(&uid));
    // Busy facilities keep the original world timer and caption in place.
    // Selection adds a ring without duplicating the name or showing health.
    interface::unit_health::base(&mut selected, &scene, &state, &camera, &uid).unwrap();
    assert!(selected.base_selection.is_some());
    let caption = format!("{marker}caption_txt");
    for v in [&plain, &selected] {
        assert_eq!(v.draws.iter().filter(|d| d.node.id == caption).count(), 1);
    }
    assert!(!selected.draws.iter().any(|d| matches!(
        d.node.id.as_str(),
        "caption_txt" | "health_txt" | "progressbar"
    )));
    let clock = |v: &View| {
        v.draws
            .iter()
            .find(|d| d.node.id.starts_with(&marker) && d.node.text == "0:01")
            .unwrap()
            .node
            .rect
    };
    assert_eq!(clock(&selected), clock(&plain));
    let mut expired = markers(end, Some(&uid));
    assert!(!expired.draws.iter().any(|d| d.node.id.starts_with(&marker)));
    interface::unit_health::base(&mut expired, &scene, &state, &camera, &uid).unwrap();
    assert!(expired.draws.iter().any(|d| d.node.id == "health_txt"));
    install_turret_raid(&mut scene, MID);
    for command in [
        Command::Open(online::RAID.into()),
        Command::Place([27, 30], 2001),
        Command::Start,
    ] {
        assert_eq!(state.truce_until(), end);
        state = state
            .mission_apply_with_entropy(&scene, &command, now, || Ok(0))
            .unwrap()
            .0;
    }
    assert_eq!(state.truce_until(), 0);
}
