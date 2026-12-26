use super::*;
use warzone_app_client::{
    interface::Action,
    production::{Command, State},
    world::SE,
};

fn marker_edge(down: bool, p: [i32; 2]) -> Event {
    if down {
        Event::MouseButtonDown {
            timestamp: 0,
            window_id: 0,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: p[0],
            y: p[1],
        }
    } else {
        Event::MouseButtonUp {
            timestamp: 0,
            window_id: 0,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: p[0],
            y: p[1],
        }
    }
}

fn marker_motion(from: [i32; 2], to: [i32; 2]) -> Event {
    Event::MouseMotion {
        timestamp: 0,
        window_id: 0,
        which: 0,
        mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
        x: to[0],
        y: to[1],
        xrel: to[0] - from[0],
        yrel: to[1] - from[1],
    }
}

fn assert_marker_gestures(
    scene: &Scene,
    state: &State,
    camera: &Camera,
    now: i64,
    point: [i32; 2],
    uid: &str,
    ready: bool,
) {
    let mut ui = ui::Ui::default();
    ui.now = now;
    assert!(matches!(
        ui.event(&marker_edge(true, point), camera, scene, state),
        ui::EventResult::Consumed
    ));
    assert!(ui.owns_native_pointer());
    assert_eq!(ui.take_button_taps(), 0);
    let tiny = [point[0] + 1, point[1] + 1];
    assert!(matches!(
        ui.event(&marker_motion(point, tiny), camera, scene, state),
        ui::EventResult::Consumed
    ));
    let tap = ui.event(&marker_edge(false, point), camera, scene, state);
    assert!(match tap {
        ui::EventResult::ObjectSelect(target) => !ready && target == uid,
        ui::EventResult::ObjectPrimary(target) => ready && target == uid,
        _ => false,
    });
    assert_eq!(ui.take_button_taps(), 1);
    assert!(!ui.owns_native_pointer());

    // The gesture must remain a pan when returning to the same marker or
    // releasing over the HUD. This is the same ownership rule as main's loop.
    for end in [point, [camera.width as i32 - 30, 20]] {
        let mut ui = ui::Ui::default();
        ui.now = now;
        let mut input = Input::default();
        let mut camera = camera.clone();
        let before = [camera.x, camera.y];
        assert!(matches!(
            ui.event(&marker_edge(true, point), &camera, scene, state),
            ui::EventResult::Consumed
        ));
        let dragged = [point[0] + crate::input_events::slop(5) + 1, point[1]];
        let motion = marker_motion(point, dragged);
        let mut action = ui.event(&motion, &camera, scene, state);
        assert!(matches!(action, ui::EventResult::MapDrag(start) if start == point));
        input.handoff_marker_drag(&mut action);
        assert!(matches!(action, ui::EventResult::Pass));
        assert!(input.event(motion, &mut camera, scene));
        assert_ne!([camera.x, camera.y], before);
        assert!(!ui.owns_native_pointer() && input.drag.is_some() && !ui.guide_map_locked());
        assert!(input.event(marker_motion(dragged, end), &mut camera, scene));
        assert!(input.event(marker_edge(false, end), &mut camera, scene));
        assert!(input.drag.is_none());
        assert_eq!(input.picks, 0);
        assert!(ui.kind.is_none() && ui.selection.is_none());
        assert_eq!(ui.take_button_taps(), 0);
    }

    // Dropped/coalesced motion events and a cancelled touch cannot become taps.
    ui.event(&marker_edge(true, point), camera, scene, state);
    let far = [point[0] + 60, point[1]];
    assert!(matches!(
        ui.event(&marker_edge(false, far), camera, scene, state),
        ui::EventResult::Consumed
    ));
    assert!(!ui.owns_native_pointer());
    ui.event(&marker_edge(true, point), camera, scene, state);
    ui.cancel_pointer();
    assert!(matches!(
        ui.event(&marker_motion(point, far), camera, scene, state),
        ui::EventResult::Pass
    ));

    // A new modal interrupts the pending world gesture instead of moving
    // the map behind it or executing the previous marker's action afterwards.
    ui.event(&marker_edge(true, point), camera, scene, state);
    ui.notice = Some("Interrupted gesture".into());
    assert!(matches!(
        ui.event(&marker_motion(point, far), camera, scene, state),
        ui::EventResult::Consumed
    ));
    ui.native_action(Action::Dismiss, scene, state);
    assert!(matches!(
        ui.event(&marker_edge(false, point), camera, scene, state),
        ui::EventResult::Pass
    ));
}

#[test]
fn move_can_be_cancelled_from_the_hud_even_when_every_tile_is_water() {
    let mut scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let state = State::seed(&scene, "flooded-base".into()).unwrap();
    scene.world.as_mut().unwrap().water.fill("1".repeat(128));
    for id in [1003, 2001] {
        let selected = scene.entities.iter().position(|e| e.type_id == id).unwrap();
        let entity = &scene.entities[selected];
        let original = state.entities[&entity.uid].clone();
        let [x, y] = scene.projection.project(entity.x, entity.y);
        let camera = Camera {
            x,
            y,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let mut ui = ui::Ui::default();
        ui.selection = Some(entity.uid.clone());
        let mut editor = editor::Editor::default();
        for action in [Action::Move, Action::Cancel] {
            ui.editing = editor.edit.is_some();
            let hud = ui.original_view(&scene, &state, &camera).unwrap();
            let [x, y, w, h] = hud.hits.iter().find(|h| h.action == action).unwrap().rect;
            let point = [(x + w / 2.) as i32, (y + h / 2.) as i32];
            assert!(matches!(
                ui.event(&marker_edge(true, point), &camera, &scene, &state),
                ui::EventResult::Consumed
            ));
            let ui::EventResult::Key(key) =
                ui.event(&marker_edge(false, point), &camera, &scene, &state)
            else {
                panic!("Missing HUD action {action:?}");
            };
            let event = Event::KeyDown {
                timestamp: 0,
                window_id: 0,
                keycode: Some(key),
                scancode: None,
                keymod: Mod::NOMOD,
                repeat: false,
            };
            assert!(matches!(
                ui.event(&event, &camera, &scene, &state),
                ui::EventResult::Pass
            ));
            assert!(matches!(
                editor.event(
                    &event,
                    &camera,
                    &scene,
                    &scene,
                    &state,
                    Some(selected),
                    &mut String::new()
                ),
                editor::ResultEvent::Consumed
            ));
            if action == Action::Move {
                let edit = editor.edit.as_mut().unwrap();
                assert_eq!(state.placement(&scene, edit).unwrap_err(), "Здесь вода");
                edit.x += 1;
                assert!(state.apply_layout(&scene, edit, 1_800_000_000).is_err());
                assert!(!editor.preview(&scene, &scene, &state).unwrap().1);
            }
        }
        assert!(editor.edit.is_none());
        assert_eq!(state.entities[&entity.uid], original);
    }
}

#[test]
fn crystal_fields_can_be_selected_without_opening_production() {
    let pack = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut scene = Scene::load(&pack).unwrap();
    let state = State::seed(&scene, "crystal-field-taps".into()).unwrap();
    let fields: Vec<_> = scene
        .entities
        .iter()
        .filter(|e| e.is_crystal_field())
        .cloned()
        .collect();
    assert!(fields.iter().any(|e| e.type_id == 1026));
    assert!(fields.iter().any(|e| e.type_id == 1028));
    for field in fields {
        assert!(state.entities.contains_key(&field.uid));
        assert!(
            state
                .command(scene.economy.as_ref().unwrap(), &field.uid, 0)
                .is_none()
        );
        let mut harvester = field.clone();
        harvester.type_id = 1027;
        harvester.uid = "harvester".into();
        let [x, y] = scene.projection.project(field.x, field.y);
        let mut camera = Camera {
            x,
            y,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let point = [480, 320];
        scene.entities = vec![field];
        assert_eq!(scene.pick(&camera, [480., 320.]), Some(0));
        let mut input = Input::default();
        let mut ui = ui::Ui::default();
        for picks in 1..=2 {
            let previous = input.selected;
            assert!(input.event(marker_edge(true, point), &mut camera, &scene));
            assert!(input.event(marker_edge(false, point), &mut camera, &scene));
            assert_eq!(input.picks, picks);
            assert_eq!(input.selected, Some(0));
            let uid = &scene.entities[input.selected.unwrap()].uid;
            assert!(!ui.open_selected_window(&scene, &state, uid, previous != input.selected));
            assert!(ui.kind.is_none());
        }

        scene.entities.insert(0, harvester);
        assert!(input.event(marker_edge(true, point), &mut camera, &scene));
        assert!(input.event(marker_edge(false, point), &mut camera, &scene));
        assert_eq!(input.picks, 3);
        assert_eq!(scene.entities[input.selected.unwrap()].type_id, 1027);
    }
}

#[test]
fn idle_marker_bobs_with_its_hit_area_and_opens_production_on_first_tap() {
    let mut scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let mut state = State::seed(&scene, "idle-marker".into()).unwrap();
    // The older Flash artwork is optional. Exercise input even without it.
    let marks = &mut scene.interface.as_mut().unwrap().ready_marks;
    marks
        .entry("idle".into())
        .or_insert_with(|| scene.textures.keys().next().unwrap().clone());
    let block = scene.entities.iter().find(|e| e.type_id == 1003).unwrap();
    let uid = &block.uid;
    let index = state.entities.keys().position(|key| key == uid).unwrap();
    let [x, y] = scene.projection.project(block.x, block.y);
    let camera = Camera {
        x,
        y,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    for (building, expected) in [
        (1010, ui::Kind::ResourceProduction),
        (1006, ui::Kind::Production),
    ] {
        state.entities.get_mut(uid).unwrap()["type"] = building.into();
        let mut ui = ui::Ui::default();
        ui.now = 1_800_000_000;
        // A first tap on the model itself only selects.
        assert!(!ui.open_selected_window(&scene, &state, uid, true));
        let marker = |ui: &ui::Ui| {
            let v = ui.world_markers(&scene, &state, &camera);
            let rect = v
                .draws
                .iter()
                .find(|d| d.node.id == format!("world:{uid}:idle"))
                .unwrap()
                .node
                .rect;
            let hit = v
                .hits
                .iter()
                .find(|h| h.action == Action::ObjectSelect(index))
                .unwrap();
            assert!(
                hit.rect
                    .into_iter()
                    .zip(rect)
                    .all(|(a, b)| (a - b).abs() < 1e-8)
            );
            rect
        };
        let rest = marker(&ui);
        ui.animation_seconds = 1.;
        let [left, top, w, h] = marker(&ui);
        let ready = &scene.interface.as_ref().unwrap().symbols["world_ready_unit"].nodes[0];
        let scale = warzone_app_client::hud::scale(&camera)
            * warzone_app_client::browser::map_timer_scale()
            * (camera.zoom / scene.camera[2]).min(1.);
        assert_eq!([w, h], [ready.rect[2] * scale, ready.rect[3] * scale]);
        assert!(top < rest[1]);
        let point = [(left + w / 2.) as i32, (top + h / 2.) as i32];
        ui.event(&marker_edge(true, point), &camera, &scene, &state);
        let ui::EventResult::ObjectSelect(target) =
            ui.event(&marker_edge(false, point), &camera, &scene, &state)
        else {
            panic!("idle marker did not open its building")
        };
        assert_eq!(&target, uid);
        let mut input = Input::default();
        assert!(input.select_marker_object(&mut ui, &scene, &scene, &state, &target));
        assert_eq!(ui.kind, Some(expected));
        assert_eq!(ui.selection.as_ref(), Some(uid));
        assert!(!warzone_app_client::world_markers::is_ready(
            &scene, &state, uid, ui.now
        ));
    }
}

#[test]
fn working_timer_selects_its_building_and_ready_marker_still_collects() {
    let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let mut state = State::seed(&scene, "timer-selection".into()).unwrap();
    state.test_only = true;
    state.resources.extend([
        ("level".into(), 30),
        ("playMoney".into(), 1_000_000),
        ("realMoney".into(), 1000),
        ("iron".into(), 100_000),
        ("fuel".into(), 100_000),
    ]);
    state.sync_preferences();
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(&scene, 1010, "", x, y, SE).is_ok())
        .unwrap();
    let mut word = 7u32;
    let mut rng = || {
        word = word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(word)
    };
    let mut wall = 1_800_000_000;
    state = state
        .buy_building(&scene, 1010, x, y, SE, wall, &mut rng)
        .unwrap()
        .0;
    let uid = state.selected.clone().unwrap();
    let anchor = scene.projection.project(x as f64, y as f64);
    let camera = Camera {
        x: anchor[0],
        y: anchor[1],
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    for stage in 0..3 {
        if stage == 1 {
            wall += state.entities[&uid]["buildTotalTime"].as_i64().unwrap() + 1;
            state = state
                .finish_construction(&scene, &uid, wall, &mut rng)
                .unwrap()
                .0;
            let recipe = scene.economy.as_ref().unwrap().buildings[&1010].recipes[0];
            state = state
                .apply(
                    &scene,
                    &Command::Start {
                        uid: uid.clone(),
                        recipe,
                    },
                    wall,
                    &mut rng,
                )
                .unwrap()
                .0;
        } else if stage == 2 {
            wall += 20 * 60 + 1;
        }
        let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
        let mut view = scene.clone();
        view.entities = state.world_entities_at(&scene, Some(now)).unwrap();
        let mut ui = ui::Ui::default();
        ui.now = now;
        let index = state.entities.keys().position(|key| key == &uid).unwrap();
        let action = if stage == 2 {
            Action::ObjectPrimary(index)
        } else {
            Action::ObjectSelect(index)
        };
        if stage != 2 {
            for zoom in [0.25, 0.6, 1., 2.] {
                let camera = Camera { zoom, ..camera };
                let markers = ui.world_markers(&scene, &state, &camera);
                let background = markers
                    .draws
                    .iter()
                    .find(|draw| {
                        draw.node.id == format!("world:{uid}:")
                            && draw.node.texture
                                == scene.interface.as_ref().unwrap().symbols["world_working"].nodes
                                    [0]
                                .texture
                    })
                    .unwrap();
                let timer = markers
                    .hits
                    .iter()
                    .find(|hit| hit.action == action)
                    .unwrap();
                assert!(
                    timer
                        .rect
                        .iter()
                        .zip(background.node.rect)
                        .all(|(hit, drawn)| (*hit - drawn).abs() < 1e-8),
                    "stage={stage}, zoom={zoom}: invisible title padding stole map clicks"
                );
                let caption = markers
                    .draws
                    .iter()
                    .find(|draw| draw.node.id == format!("world:{uid}:caption_txt"))
                    .unwrap();
                let outside = [
                    caption.node.rect[0] + caption.node.rect[2] - 2.,
                    background.node.rect[1] + background.node.rect[3] / 2.,
                ];
                assert_ne!(
                    markers.hit(outside[0] as i32, outside[1] as i32),
                    Some(action)
                );
                for pressed in [true, false] {
                    let event = if pressed {
                        Event::MouseButtonDown {
                            timestamp: 0,
                            window_id: 0,
                            which: 0,
                            mouse_btn: MouseButton::Left,
                            clicks: 1,
                            x: outside[0] as i32,
                            y: outside[1] as i32,
                        }
                    } else {
                        Event::MouseButtonUp {
                            timestamp: 0,
                            window_id: 0,
                            which: 0,
                            mouse_btn: MouseButton::Left,
                            clicks: 1,
                            x: outside[0] as i32,
                            y: outside[1] as i32,
                        }
                    };
                    assert!(
                        matches!(
                            ui.event(&event, &camera, &scene, &state),
                            ui::EventResult::Pass
                        ),
                        "stage={stage}, zoom={zoom}, pressed={pressed}, window={:?}, notice={:?}, pointer={outside:?}, hit={:?}, hud_blocked={}: a click beside the timer must reach the map",
                        ui.kind,
                        ui.notice,
                        ui.original_view(&scene, &state, &camera)
                            .unwrap()
                            .hit(outside[0] as i32, outside[1] as i32),
                        warzone_app_client::hud::blocks_point(
                            &scene,
                            &camera,
                            outside[0] as i32,
                            outside[1] as i32
                        )
                    );
                }
            }
        }
        let markers = ui.world_markers(&scene, &state, &camera);
        let hit = markers
            .hits
            .iter()
            .find(|hit| hit.action == action)
            .expect("timer must be clickable");
        let point = [
            hit.rect[0] + hit.rect[2] / 2.,
            hit.rect[1] + hit.rect[3] / 2.,
        ];
        assert_marker_gestures(
            &scene,
            &state,
            &camera,
            now,
            [point[0] as i32, point[1] as i32],
            &uid,
            stage == 2,
        );
        assert_eq!(
            ui.original_view(&scene, &state, &camera)
                .unwrap()
                .hit(point[0] as i32, point[1] as i32),
            Some(action)
        );
        let result = ui.native_action(action, &scene, &state);
        if stage == 2 {
            assert!(matches!(result, ui::EventResult::ObjectPrimary(target) if target == uid));
            continue;
        }
        let ui::EventResult::ObjectSelect(target) = result else {
            panic!("timer must select, not finish/collect")
        };
        let mut input = Input::default();
        assert!(input.select_marker_object(&mut ui, &scene, &view, &state, &target));
        assert_eq!(input.selected.map(|i| &view.entities[i].uid), Some(&uid));
        assert_eq!(ui.selection.as_ref(), Some(&uid));
        assert_eq!(ui.kind, Some(ui::Kind::ResourceSpeedup));
        ui.native_action(Action::Close, &scene, &state);
        let controls = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(
            controls.hits.iter().any(|h| h.action == Action::Move),
            "stage={stage}, window={:?}, selection={:?}, can_edit={:?}, controls={:?}",
            ui.kind,
            ui.selection,
            state.can_edit_world(&scene, &uid, false),
            controls.hits.iter().map(|h| h.action).collect::<Vec<_>>()
        );
        assert!(controls.hits.iter().any(|h| h.action == Action::Rotate));
    }
}

#[test]
fn dismissing_full_storage_keeps_ready_production_selected_and_movable() {
    let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    for (building, resource) in [(1010, "iron"), (1007, "fuel")] {
        let mut state = State::seed(&scene, "capacity-layout".into()).unwrap();
        state.test_only = true;
        state.resources.extend([
            ("level".into(), 30),
            ("playMoney".into(), 1_000_000),
            ("realMoney".into(), 1000),
            ("fuel".into(), 100_000),
            ("iron".into(), 100_000),
        ]);
        state.sync_preferences();
        let [x, y] = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&[x, y]| state.placement_type(&scene, building, "", x, y, SE).is_ok())
            .unwrap();
        let mut word = 5u32;
        let mut rng = || {
            word = word.wrapping_mul(1664525).wrapping_add(1013904223);
            Ok(word)
        };
        let mut wall = 1_800_000_000;
        state = state
            .buy_building(&scene, building, x, y, SE, wall, &mut rng)
            .unwrap()
            .0;
        let uid = state.selected.clone().unwrap();
        wall += state.entities[&uid]["buildTotalTime"].as_i64().unwrap() + 1;
        if state.construction_pending(&scene, &uid) {
            state = state
                .finish_construction(&scene, &uid, wall, &mut rng)
                .unwrap()
                .0;
        }
        let recipe = scene.economy.as_ref().unwrap().buildings[&building].recipes[0];
        state = state
            .apply(
                &scene,
                &Command::Start {
                    uid: uid.clone(),
                    recipe,
                },
                wall,
                &mut rng,
            )
            .unwrap()
            .0;
        wall += scene.economy.as_ref().unwrap().recipes[&recipe].seconds + 1;
        let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
        let cap = state.capacity(scene.economy.as_ref().unwrap(), resource);
        state.resources.insert(resource.into(), cap);
        state.sync_preferences();
        let original = state.entities[&uid].clone();
        let wallet = state.resources.clone();
        assert!(warzone_app_client::world_markers::is_ready(
            &scene, &state, &uid, now
        ));
        assert!(!state.gathering(&uid));
        let mut view = scene.clone();
        view.entities = state.world_entities_at(&scene, Some(now)).unwrap();
        let anchor = scene.projection.project(x as f64, y as f64);
        let camera = Camera {
            x: anchor[0],
            y: anchor[1],
            zoom: 1.,
            width: 1280,
            height: 720,
        };
        for selected_before in [None, view.entities.iter().position(|e| e.uid == uid)] {
            for close in [Action::Dismiss, Action::Close] {
                let mut input = Input {
                    selected: selected_before,
                    ..Input::default()
                };
                let mut ui = ui::Ui::default();
                assert!(input.show_collection_capacity(&mut ui, &scene, &view, &state, &uid, now));
                assert!(ui.notice.is_some());
                assert!(matches!(
                    ui.native_action(close, &scene, &state),
                    ui::EventResult::Consumed
                ));
                assert!(ui.notice.is_none());
                assert_eq!(ui.selection.as_deref(), Some(uid.as_str()));
                assert_eq!(
                    input.selected.map(|i| view.entities[i].uid.as_str()),
                    Some(uid.as_str())
                );
                let controls = warzone_app_client::interface::build(
                    &scene,
                    &state,
                    &camera,
                    None,
                    Some(&uid),
                    false,
                    0.,
                    false,
                )
                .unwrap();
                assert!(controls.hits.iter().any(|h| h.action == Action::Move));
                assert!(controls.hits.iter().any(|h| h.action == Action::Rotate));
                let ui::EventResult::Key(key) = ui.native_action(Action::Move, &scene, &state)
                else {
                    panic!("Move button did not activate layout")
                };
                let event = Event::KeyDown {
                    timestamp: 0,
                    window_id: 1,
                    keycode: Some(key),
                    scancode: None,
                    keymod: Mod::NOMOD,
                    repeat: false,
                };
                let mut editor = editor::Editor::default();
                let mut message = String::new();
                editor.event(
                    &event,
                    &camera,
                    &scene,
                    &view,
                    &state,
                    input.selected,
                    &mut message,
                );
                assert_eq!(
                    editor.edit.as_ref().map(|e| e.uid.as_str()),
                    Some(uid.as_str())
                );
            }
        }
        let mut edit = state.begin_layout(&scene, &uid, false).unwrap();
        let [x, y] = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&[x, y]| {
                let mut candidate = edit.clone();
                candidate.x = x;
                candidate.y = y;
                (x != edit.x || y != edit.y) && state.placement(&scene, &candidate).is_ok()
            })
            .unwrap();
        edit.x = x;
        edit.y = y;
        let moved = state.apply_layout(&scene, &edit, wall).unwrap().0;
        for key in ["productionType", "productionStartTime"] {
            assert_eq!(moved.entities[&uid][key], original[key]);
        }
        assert_eq!(moved.resources, wallet);
        assert!(!moved.gathering(&uid));
        assert!(warzone_app_client::world_markers::is_ready(
            &scene, &moved, &uid, now
        ));
        assert!(
            moved
                .collection_capacity_prompt(&scene, &uid, now)
                .is_some()
        );
        moved.validate(&scene).unwrap();
    }
}

#[test]
fn production_drops_follow_hover_touch_and_open_panels() {
    let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let mut state = State::seed(&scene, "collect-input".into()).unwrap();
    let (uid, entity) = state.entities.iter().next().unwrap();
    let [x, y] = scene.projection.project(
        entity["x"].as_i64().unwrap() as f64 - 16.,
        entity["y"].as_i64().unwrap() as f64 - 16.,
    );
    let camera = Camera {
        x,
        y,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    state.revision += 1;
    state.actions.push(warzone_app_client::production::Action {
        shop: None,
        source: None,
        sequence: state.revision,
        at: 0,
        at_ms: None,
        uid: uid.clone(),
        recipe: 0,
        kind: warzone_app_client::production::EventKind::Collect.into(),
        gains: [
            ("fuel".into(), 1),
            ("exp".into(), 1),
            ("item:4801".into(), 1),
        ]
        .into(),
        entropy: vec![],
        quest_events_pending: vec![],
    });
    let point = [640, 360];
    let update = |ui: &mut ui::Ui, seconds: f64| {
        ui.animation_seconds = seconds;
        ui.update_time_ms(&scene, &state, 1_800_000_000_000);
        ui.prepare_reward_camera(&scene, &camera);
    };
    for method in ["hover", "touch", "swipe", "map drag", "panel"] {
        let mut ui = ui::Ui::default();
        ui.initialize_receipts(state.revision - 1);
        update(&mut ui, 0.);
        assert_eq!(ui.take_reward_sounds(), ["ui/vipadanie_bonusov"]);
        match method {
            "swipe" | "map drag" => {
                let mut event = marker_motion([420, 360], [860, 360]);
                if let Event::MouseMotion {
                    which, mousestate, ..
                } = &mut event
                {
                    *which = u32::MAX;
                    *mousestate = sdl2::mouse::MouseState::from_sdl_state(0);
                }
                ui.event(&event, &camera, &scene, &state);
                assert!(ui.take_reward_sounds().is_empty());
                if let Event::MouseMotion { mousestate, .. } = &mut event {
                    *mousestate = sdl2::mouse::MouseState::from_sdl_state(1);
                }
                if method == "map drag" {
                    ui.sweep_rewards(&event, &scene, &camera, None);
                } else {
                    ui.event(&event, &camera, &scene, &state);
                }
                ui.event(&event, &camera, &scene, &state);
            }
            "hover" => {
                let mut event = marker_motion([0, 0], point);
                if let Event::MouseMotion { mousestate, .. } = &mut event {
                    *mousestate = sdl2::mouse::MouseState::from_sdl_state(0);
                }
                ui.event(&event, &camera, &scene, &state);
            }
            "touch" => {
                assert!(matches!(
                    ui.event(&marker_edge(true, point), &camera, &scene, &state),
                    ui::EventResult::Consumed
                ));
                assert!(ui.owns_native_pointer());
                update(&mut ui, 0.1);
                assert!(matches!(
                    ui.event(&marker_edge(false, point), &camera, &scene, &state),
                    ui::EventResult::Consumed
                ));
                assert!(!ui.owns_native_pointer());
                assert_eq!(ui.take_button_taps(), 0);
            }
            _ => {
                ui.kind = Some(ui::Kind::Settings);
                update(&mut ui, 0.);
            }
        }
        assert_eq!(ui.take_reward_sounds(), ["ui/oil_take"], "method={method}");
        update(&mut ui, 0.5);
        let sounds = ui.take_reward_sounds();
        if method == "panel" {
            assert_eq!(sounds, ["ui/vipadanie_bonusov", "ui/get_exp"]);
        } else {
            assert_eq!(sounds, ["ui/vipadanie_bonusov"]);
            ui.event(
                &marker_motion([860, 360], [420, 360]),
                &camera,
                &scene,
                &state,
            );
            assert_eq!(ui.take_reward_sounds(), ["ui/get_exp"]);
            update(&mut ui, 1.);
            ui.event(
                &marker_motion([420, 360], [860, 360]),
                &camera,
                &scene,
                &state,
            );
            assert_eq!(
                ui.take_reward_sounds(),
                ["ui/vipadanie_bonusov", "ui/get_item"]
            );
            assert_eq!(ui.take_reward_request(&state), None);
        }
    }
}
