//! Temporary native layout controls; the candidate never mutates the live save.
use sdl2::{event::Event, keyboard::Keycode, mouse::MouseButton};
use warzone_app_client::{
    Camera, Entity, Scene,
    production::{ProductionSource, State},
    world::{self, LayoutEdit},
};

#[derive(Default)]
pub struct Editor {
    pub now: i64,
    pub edit: Option<LayoutEdit>,
    pub purchase: Option<u32>,
    pub inventory_unit: Option<u32>,
    pub pay_shortfall: bool,
    pub training: Option<(ProductionSource, u32)>,
    pressed: bool,
    object_drag: Option<([i32; 2], [i32; 2])>,
    map_drag: bool,
    button: Option<bool>,
}

pub enum ResultEvent {
    Pass,
    Consumed,
    Commit(LayoutEdit),
}

fn preview_fence(view: &Scene, candidate: &mut Entity) {
    let Some(world) = &view.world else { return };
    let Some(variants) = world.fences.get(&candidate.type_id) else {
        return;
    };
    let positions = view
        .entities
        .iter()
        .filter(|e| e.uid != candidate.uid && world.fences.contains_key(&e.type_id))
        .map(|e| (e.x as i32, e.y as i32))
        .collect();
    let at = (candidate.x as i32, candidate.y as i32);
    let variant = world::connected_fence_variant(&positions, at);
    if let Some(tracks) = variants.get(&variant) {
        candidate.tracks.clone_from(tracks);
    }
}

impl Editor {
    pub fn owns_pointer(&self) -> bool {
        self.object_drag.is_some() || self.map_drag
    }
    pub fn cancel_pointer(&mut self) {
        self.object_drag = None;
        self.map_drag = false;
        self.pressed = false;
        self.button = None;
    }
    pub fn cancel(&mut self) {
        self.edit = None;
        self.purchase = None;
        self.inventory_unit = None;
        self.pay_shortfall = false;
        self.training = None;
        self.cancel_pointer();
    }

    fn unchanged(state: &State, edit: &LayoutEdit) -> bool {
        state.entities.get(&edit.uid).is_some_and(|e| {
            e["x"].as_i64() == Some(edit.x as i64 + 16)
                && e["y"].as_i64() == Some(edit.y as i64 + 16)
                && e["direction"].as_u64() == Some(edit.direction as u64)
        })
    }

    pub fn plan_building(
        &mut self,
        scene: &Scene,
        state: &State,
        camera: &Camera,
        id: u32,
    ) -> Result<(), String> {
        if scene
            .construction
            .as_ref()
            .is_some_and(|c| c.buildings.contains_key(&id))
        {
            state.building_placement_offer(scene, id)?;
        } else {
            state.shop_placement_offer(scene, id)?;
        }
        let p = if id == warzone_app_client::construction::HARVESTER {
            state
                .harvester_site(scene)
                .ok_or(msg!(editor.unlock_a_plot_with_a_free_crystal; state.language_id()))?
                .map(f64::from)
        } else {
            scene.projection.inverse(camera.x, camera.y)
        };
        self.cancel();
        self.purchase = Some(id);
        self.edit = Some(LayoutEdit {
            uid: String::new(),
            x: p[0].round().clamp(-16.0, 111.0) as i32,
            y: p[1].round().clamp(-16.0, 111.0) as i32,
            direction: world::SW,
            rotation_only: false,
        });
        Ok(())
    }
    pub fn continue_purchase(
        &mut self,
        scene: &Scene,
        state: &State,
        camera: &Camera,
        placed: &LayoutEdit,
    ) -> bool {
        let item = self.purchase.take();
        self.cancel();
        let Some(id) = item else { return false };
        if !matches!(id, 3001 | 3002 | 3005 | 3006 | 3009 | 3010 | 3011)
            && !warzone_app_client::balance::mercenary(id)
        {
            return false;
        }
        if self.plan_building(scene, state, camera, id).is_err() {
            return false;
        }
        if let Some(next) = &mut self.edit {
            next.x = placed.x;
            next.y = placed.y;
            next.direction = placed.direction;
        }
        true
    }
    pub fn plan_training(
        &mut self,
        scene: &Scene,
        state: &State,
        camera: &Camera,
        source: ProductionSource,
        id: u32,
        wall: i64,
    ) -> Result<(), String> {
        state.unit_ready(scene, &source.uid, id, source.started, wall)?;
        let p = scene.projection.inverse(camera.x, camera.y);
        self.plan_squad(p);
        self.training = Some((source, id));
        Ok(())
    }
    pub fn plan_inventory_unit(&mut self, scene: &Scene, camera: &Camera, id: u32) {
        self.plan_squad(scene.projection.inverse(camera.x, camera.y));
        self.inventory_unit = Some(id);
    }
    fn plan_squad(&mut self, p: [f64; 2]) {
        self.cancel();
        self.edit = Some(LayoutEdit {
            uid: String::new(),
            x: p[0].round().clamp(-16.0, 111.0) as i32,
            y: p[1].round().clamp(-16.0, 111.0) as i32,
            direction: world::SW,
            rotation_only: false,
        });
    }
    pub fn cancel_if_unavailable(&mut self, scene: &Scene, state: &State) -> Option<String> {
        if let Some(id) = self.inventory_unit {
            if !state.has_league_unit(id) {
                self.cancel();
                return Some(
                    msg!(editor.squad_unavailable_in_inventory; state.language_id()).into(),
                );
            }
            return None;
        }
        if self.purchase.is_some() || self.training.is_some() {
            return None;
        }
        let edit = self.edit.as_ref()?;
        let error = state
            .can_edit_world(scene, &edit.uid, edit.rotation_only)
            .err()?;
        self.cancel();
        Some(error)
    }
    pub fn event(
        &mut self,
        event: &Event,
        camera: &Camera,
        super::MapView {
            source: seed,
            world: view,
        }: super::MapView<'_>,
        state: &State,
        selected: Option<usize>,
        message: &mut String,
    ) -> ResultEvent {
        if let Some(error) = self.cancel_if_unavailable(seed, state) {
            *message = error;
            return ResultEvent::Consumed;
        }
        let key = match event {
            Event::KeyDown {
                keycode: Some(k),
                repeat: false,
                ..
            } => Some(*k),
            _ => None,
        };
        if self.edit.is_none() {
            // Screen buttons share the same action as M/R. Bottom panel clicks
            // cannot leak into camera picking or production controls.
            let requested = match event {
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } if seed.interface.is_none()
                    && (camera.height as i32 - 132..camera.height as i32 - 106).contains(y)
                    && (camera.width as i32 - 320..camera.width as i32 - 14).contains(x) =>
                {
                    self.button = Some(*x >= camera.width as i32 - 164);
                    return ResultEvent::Consumed;
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } if seed.interface.is_none()
                    && (camera.height as i32 - 132..camera.height as i32 - 106).contains(y)
                    && (camera.width as i32 - 320..camera.width as i32 - 14).contains(x) =>
                {
                    let rotate = *x >= camera.width as i32 - 164;
                    if self.button.take() != Some(rotate) {
                        return ResultEvent::Consumed;
                    }
                    Some(rotate)
                }
                _ => match key {
                    Some(Keycode::M) => Some(false),
                    Some(Keycode::R) => Some(true),
                    _ => None,
                },
            };
            if let Some(rotate) = requested {
                self.button = None;
                if let Some(e) = selected.and_then(|i| view.entities.get(i)) {
                    match state.begin_layout(seed, &e.uid, rotate) {
                        Ok(edit) => {
                            self.edit = Some(edit);
                            *message =
                                msg!(editor.choose_a_spot_r_to_rotate_enter; state.language_id())
                                    .into();
                        }
                        Err(text) => *message = text,
                    }
                }
                return ResultEvent::Consumed;
            }
            // Any other release invalidates a partially pressed editor button.
            if matches!(event, Event::MouseButtonUp { .. }) {
                self.pressed = false;
                self.button = None;
            }
            return ResultEvent::Pass;
        }
        // SceneMain.onTouch0xa4b89 distinguishes the editing object from
        // background scrolling. Hover never moves an object; drag preserves
        // the grab offset instead of snapping its anchor to the pointer.
        if seed.interface.is_some() {
            match event {
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    let hit = self.preview(seed, view, state).is_some_and(|(e, _, _)| {
                        let p = view.projection.project(e.x, e.y);
                        let pointer = camera.world([*x as f64, *y as f64]);
                        let tile = view.projection.inverse(pointer[0], pointer[1]);
                        let [a, b, w, h] = e.footprint();
                        (tile[0] >= a && tile[0] < a + w && tile[1] >= b && tile[1] < b + h)
                            || e.tracks.iter().flat_map(|t| t.frame(0.)).any(|part| {
                                let q = camera.screen([p[0] + part.rect[0], p[1] + part.rect[1]]);
                                *x as f64 >= q[0]
                                    && *x as f64 <= q[0] + part.rect[2] * camera.zoom
                                    && *y as f64 >= q[1]
                                    && *y as f64 <= q[1] + part.rect[3] * camera.zoom
                            })
                    });
                    let e = self.edit.as_ref().unwrap();
                    if hit {
                        self.object_drag = Some(([*x, *y], [e.x, e.y]));
                        return ResultEvent::Consumed;
                    }
                    self.map_drag = true;
                    return ResultEvent::Pass;
                }
                Event::MouseMotion {
                    x, y, mousestate, ..
                } => {
                    if !mousestate.left() {
                        self.cancel_pointer();
                        return ResultEvent::Pass;
                    }
                    if self.map_drag {
                        return ResultEvent::Pass;
                    }
                    if let Some((grab, start)) = self.object_drag {
                        let a = camera.world(grab.map(|v| v as f64));
                        let b = camera.world([*x as f64, *y as f64]);
                        let a = view.projection.inverse(a[0], a[1]);
                        let b = view.projection.inverse(b[0], b[1]);
                        let e = self.edit.as_mut().unwrap();
                        e.x = (start[0] as f64 + b[0] - a[0]).round().clamp(-16., 111.) as i32;
                        e.y = (start[1] as f64 + b[1] - a[1]).round().clamp(-16., 111.) as i32;
                        if [e.x, e.y] != start {
                            e.rotation_only = false;
                        }
                    }
                    return ResultEvent::Consumed;
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    ..
                } => {
                    self.map_drag = false;
                    self.object_drag = None;
                    return ResultEvent::Consumed;
                }
                Event::MouseWheel { .. } => return ResultEvent::Pass,
                _ => {}
            }
        }
        let edit = self.edit.as_mut().unwrap();
        match event {
            Event::Quit { .. } | Event::Window { .. } => return ResultEvent::Pass,
            Event::KeyDown {
                keycode: Some(Keycode::Escape),
                repeat: false,
                ..
            } => {
                self.cancel();
                *message = msg!(editor.change_cancelled; state.language_id()).into();
            }
            Event::KeyDown {
                keycode: Some(Keycode::Return),
                repeat: false,
                ..
            } => {
                if self.purchase.is_none()
                    && self.inventory_unit.is_none()
                    && self.training.is_none()
                    && Self::unchanged(state, edit)
                {
                    // Confirming the unchanged source position closes editing;
                    // it must not forge a move receipt or a quest event.
                    self.cancel();
                    return ResultEvent::Consumed;
                }
                return ResultEvent::Commit(edit.clone());
            }
            Event::KeyDown {
                keycode: Some(Keycode::R),
                repeat: false,
                ..
            } => {
                let Some(world) = &seed.world else {
                    return ResultEvent::Consumed;
                };
                if let Some(id) = self.inventory_unit.or(self.purchase).or_else(|| {
                    self.training.as_ref().and_then(|(_, id)| {
                        seed.workshop.as_ref()?.recipes.get(id).map(|r| r.output)
                    })
                }) {
                    edit.direction = world.next_direction(id, edit.direction);
                } else if let Err(text) = state.can_edit_world(seed, &edit.uid, true) {
                    *message = text;
                } else {
                    edit.direction = world.next_direction(
                        state.entities[&edit.uid]["type"].as_u64().unwrap() as u32,
                        edit.direction,
                    );
                }
            }
            Event::KeyDown {
                keycode: Some(Keycode::M),
                repeat: false,
                ..
            } => edit.rotation_only = false,
            Event::KeyDown {
                keycode: Some(k), ..
            } if matches!(
                *k,
                Keycode::Left | Keycode::Right | Keycode::Up | Keycode::Down
            ) =>
            {
                edit.rotation_only = false;
                match *k {
                    Keycode::Left => edit.x = edit.x.saturating_sub(1),
                    Keycode::Right => edit.x = edit.x.saturating_add(1),
                    Keycode::Up => edit.y = edit.y.saturating_sub(1),
                    Keycode::Down => edit.y = edit.y.saturating_add(1),
                    _ => {}
                }
            }
            Event::MouseMotion { x, y, .. }
                if !edit.rotation_only
                    && *y >= 78
                    && *y
                        < camera.height as i32 - warzone_app_client::hud::bottom_reserved(seed) =>
            {
                let p = camera.world([*x as f64, *y as f64]);
                let p = view.projection.inverse(p[0], p[1]);
                edit.x = p[0].round().clamp(-16.0, 111.0) as i32;
                edit.y = p[1].round().clamp(-16.0, 111.0) as i32;
            }
            Event::MouseButtonDown {
                mouse_btn: MouseButton::Left,
                ..
            } => self.pressed = true,
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } if std::mem::take(&mut self.pressed) => {
                if seed.interface.is_none()
                    && *y >= camera.height as i32 - 44
                    && (200..430).contains(x)
                {
                    self.cancel();
                    *message = msg!(editor.change_cancelled; state.language_id()).into();
                } else if (*y >= 78
                    && *y < camera.height as i32 - warzone_app_client::hud::bottom_reserved(seed))
                    || (seed.interface.is_none()
                        && *y >= camera.height as i32 - 44
                        && (16..186).contains(x))
                {
                    return ResultEvent::Commit(edit.clone());
                }
            }
            _ => {}
        }
        ResultEvent::Consumed
    }
    /// Current body grab point for real-pointer diagnostics, never a save edit.
    #[cfg(not(target_os = "emscripten"))]
    pub fn drag_geometry(
        &self,
        seed: &Scene,
        view: &Scene,
        state: &State,
        camera: &Camera,
    ) -> Option<([f64; 2], [f64; 2])> {
        let (e, _, _) = self.preview(seed, view, state)?;
        let part = e
            .tracks
            .iter()
            .flat_map(|t| t.frame(0.))
            .max_by(|a, b| (a.rect[2] * a.rect[3]).total_cmp(&(b.rect[2] * b.rect[3])))?;
        let origin = view.projection.project(e.x, e.y);
        Some((
            camera.screen([
                origin[0] + part.rect[0] + part.rect[2] / 2.,
                origin[1] + part.rect[1] + part.rect[3] / 2.,
            ]),
            camera.screen(origin),
        ))
    }
    pub fn preview(
        &self,
        seed: &Scene,
        view: &Scene,
        state: &State,
    ) -> Option<(Entity, bool, String)> {
        let edit = self.edit.as_ref()?;
        if let Some(id) = self.inventory_unit.or(self.purchase).or_else(|| {
            self.training
                .as_ref()
                .and_then(|(_, id)| seed.workshop.as_ref()?.recipes.get(id).map(|r| r.output))
        }) {
            let mut e = state
                .building_preview(seed, id, edit.x, edit.y, edit.direction)
                .ok()?;
            preview_fence(view, &mut e);
            let error = state
                .placement_type(seed, id, "", edit.x, edit.y, edit.direction)
                .err();
            let hint = if e.kind == "units" {
                msg!(editor.press_enter_to_place_the_squad; state.language_id())
            } else {
                msg!(editor.press_enter_to_start_building; state.language_id())
            };
            return Some((e, error.is_none(), error.unwrap_or_else(|| hint.into())));
        }
        state
            .can_edit_world(seed, &edit.uid, edit.rotation_only)
            .ok()?;
        let mut e = view.entities.iter().find(|e| e.uid == edit.uid)?.clone();
        e.x = edit.x as f64;
        e.y = edit.y as f64;
        let rotated = e.direction != edit.direction;
        if rotated {
            if let Some(tracks) = seed
                .world
                .as_ref()?
                .catalog
                .get(&e.type_id)?
                .variants
                .get(&edit.direction)
            {
                e.tracks = tracks.clone();
            }
            e.direction = edit.direction;
            e.archived["direction"] = edit.direction.into();
        }
        if e.kind == "buildings" && e.archived["state"] != 3 {
            e.tracks = state
                .catalog_entity(seed, &e.archived, Some(self.now))
                .ok()?
                .tracks;
        } else if let Some(tracks) = state.upgraded_tracks(seed, e.type_id, edit.direction) {
            e.tracks = tracks.clone();
        }
        if rotated && e.kind == "buildings" {
            state.apply_working_animation(seed, &mut e, self.now);
        }
        if e.archived["fallen"] == true {
            let model = state.upgraded_model(seed, e.type_id);
            warzone_app_client::unit_recovery::wreck_tracks(seed, &mut e, model);
        }
        preview_fence(view, &mut e);
        let error = state.placement(seed, edit).err();
        Some((
            e,
            error.is_none(),
            error.unwrap_or_else(|| {
                msg!(editor.press_enter_or_click_to_save_press; state.language_id()).into()
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl2::mouse::MouseState;

    #[test]
    fn base_click_selects_unit_and_only_explicit_move_starts_layout() {
        let mut scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let state = State::seed(&scene, String::new()).unwrap();
        let unit = state
            .world_entities(&scene)
            .unwrap()
            .into_iter()
            .find(|e| e.type_id == 2001 && state.entities[&e.uid]["isInBattle"] != true)
            .unwrap();
        let [x, y] = scene.projection.project(unit.x, unit.y);
        let mut camera = Camera {
            x,
            y,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        scene.entities = vec![unit];
        let mut input = crate::Input::default();
        let mut editor = Editor::default();
        let mut message = String::new();
        for (x, hover_x, expected) in [(480, 660, Some(0)), (660, 480, None), (480, 660, Some(0))] {
            for event in [
                Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: 1,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y: 320,
                },
                Event::MouseButtonUp {
                    timestamp: 0,
                    window_id: 1,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y: 320,
                },
                Event::MouseMotion {
                    timestamp: 0,
                    window_id: 1,
                    which: 0,
                    mousestate: MouseState::from_sdl_state(0),
                    x: hover_x,
                    y: 320,
                    xrel: hover_x - x,
                    yrel: 0,
                },
            ] {
                assert!(input.event(event.clone(), &mut camera, &scene));
                assert!(matches!(
                    editor.event(
                        &event,
                        &camera,
                        crate::app::MapView {
                            source: &scene,
                            world: &scene
                        },
                        &state,
                        input.selected,
                        &mut message
                    ),
                    ResultEvent::Pass
                ));
            }
            assert_eq!(input.selected, expected);
            assert!(editor.edit.is_none());
        }
        let start = Event::KeyDown {
            timestamp: 0,
            window_id: 1,
            keycode: Some(Keycode::M),
            scancode: None,
            keymod: sdl2::keyboard::Mod::NOMOD,
            repeat: false,
        };
        assert!(matches!(
            editor.event(
                &start,
                &camera,
                crate::app::MapView {
                    source: &scene,
                    world: &scene
                },
                &state,
                input.selected,
                &mut message
            ),
            ResultEvent::Consumed
        ));
        assert_eq!(editor.edit.unwrap().uid, scene.entities[0].uid);
    }

    #[test]
    fn fence_preview_joins_wire_and_skips_the_moved_section() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "fence-preview".into()).unwrap();
        let mut view = scene.clone();
        view.entities.clear();
        for (uid, id, x, y) in [("post", 3002, 39, 40), ("wire", 3001, 40, 39)] {
            let mut e = state.building_preview(&scene, id, x, y, world::SW).unwrap();
            e.uid = uid.into();
            e.archived["uid"] = uid.into();
            state.entities.insert(e.uid.clone(), e.archived.clone());
            view.entities.push(e);
        }
        let mut editor = Editor {
            purchase: Some(3002),
            edit: Some(LayoutEdit {
                uid: String::new(),
                x: 40,
                y: 40,
                direction: world::SW,
                rotation_only: false,
            }),
            ..Default::default()
        };
        let variants = &scene.world.as_ref().unwrap().fences[&3002];
        let (new, _, _) = editor.preview(&scene, &view, &state).unwrap();
        assert_eq!(new.tracks[0].texture, variants[&6][0].texture);
        editor.purchase = None;
        editor.edit.as_mut().unwrap().uid = "post".into();
        let (moved, _, _) = editor.preview(&scene, &view, &state).unwrap();
        assert_eq!(moved.tracks[0].texture, variants[&3][0].texture);
    }

    #[test]
    fn repeat_decorations_charge_each_placement_and_cancel_the_next_preview() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "decor-test".into()).unwrap();
        state.resources.extend([
            ("level".into(), 30),
            ("exp".into(), 100_000),
            ("playMoney".into(), 100_000),
            ("realMoney".into(), 1000),
            ("fuel".into(), 100_000),
            ("iron".into(), 100_000),
        ]);
        state.sync_preferences();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 900,
            height: 650,
        };
        let mut editor = Editor::default();
        let mut word = 0;
        for id in [3005, 3006, 3009] {
            editor.plan_building(&scene, &state, &camera, id).unwrap();
            let costs = &scene.shop.as_ref().unwrap().items[&id].cost;
            for _ in 0..2 {
                let edit = editor.edit.as_mut().unwrap();
                [edit.x, edit.y] = (30..60)
                    .flat_map(|x| (30..60).map(move |y| [x, y]))
                    .find(|&[x, y]| {
                        state
                            .placement_type(&scene, id, "", x, y, edit.direction)
                            .is_ok()
                    })
                    .unwrap();
                let placed = edit.clone();
                let (next, _) =
                    warzone_app_client::online::Operation::BuyDecoration(id, placed.clone())
                        .apply(&state, &scene, 1_800_000_000_000, || {
                            word += 1;
                            Ok(word)
                        })
                        .unwrap()
                        .unwrap();
                for (resource, cost) in costs {
                    assert_eq!(next.resources[resource], state.resources[resource] - cost);
                }
                state = next;
                assert!(editor.continue_purchase(&scene, &state, &camera, &placed));
                assert_eq!(editor.purchase, Some(id));
            }
            editor.cancel();
            assert!(editor.edit.is_none() && editor.purchase.is_none());
        }
    }

    #[test]
    fn a_stale_unit_editor_is_canceled_when_the_unit_is_deleted() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        let uid = state
            .entities
            .iter()
            .find(|(_, e)| e["type"] == 2001 && e["isInBattle"] != true)
            .unwrap()
            .0
            .clone();
        let edit = state.begin_layout(&scene, &uid, false).unwrap();
        let mut editor = Editor {
            edit: Some(edit),
            ..Default::default()
        };
        let mut world = scene.clone();
        world.entities = state.world_entities(&scene).unwrap();
        let b = warzone_app_client::battle::Battle::new(
            scene.combat.as_ref().unwrap(),
            "mission_1",
            vec![warzone_app_client::battle::ArmyUnit {
                uid: uid.clone(),
                type_id: 2001,
            }],
        )
        .unwrap();
        state.mission = Some(warzone_app_client::mission::Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: [0., 0., 1.],
            id: "reserved".into(),
            opened: 1000,
            reward_eligible: false,
            battle: b,
        });
        state.entities.get_mut(&uid).unwrap()["isDeleted"] = true.into();
        assert!(editor.preview(&scene, &world, &state).is_none());
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let event = Event::MouseMotion {
            timestamp: 0,
            window_id: 1,
            which: 0,
            mousestate: MouseState::from_sdl_state(1),
            x: 400,
            y: 300,
            xrel: 10,
            yrel: 10,
        };
        let mut message = String::new();
        assert!(matches!(
            editor.event(
                &event,
                &camera,
                crate::app::MapView {
                    source: &scene,
                    world: &world
                },
                &state,
                None,
                &mut message
            ),
            ResultEvent::Consumed
        ));
        assert!(editor.edit.is_none());
        assert!(message.contains("нельзя перемещать"));
    }

    #[test]
    fn rotation_preview_keeps_the_active_oil_pump_in_its_new_facing() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        let uid = "active-pump";
        state.entities.insert(
            uid.into(),
            serde_json::json!({
                "uid": uid, "type": 1007, "x": 64, "y": 64, "direction": world::SE,
                "state": 3, "productionType": 1008, "productionStartTime": 1000
            }),
        );
        let mut view = scene.clone();
        view.entities = state.world_entities_at(&scene, Some(1010)).unwrap();
        let edit = state.begin_layout(&scene, uid, true).unwrap();
        let facing = edit.direction;
        let editor = Editor {
            now: 1010,
            edit: Some(edit),
            ..Default::default()
        };
        let (preview, _, _) = editor.preview(&scene, &view, &state).unwrap();
        let work = &scene.world.as_ref().unwrap().working[&1007].normal[&facing];
        let layers = &preview.tracks[preview.tracks.len() - work.len()..];
        assert_eq!(
            serde_json::to_value(layers).unwrap(),
            serde_json::to_value(work).unwrap()
        );
        assert_eq!(state.entities[uid]["direction"], world::SE);
        assert_eq!(preview.archived["direction"], facing);
    }

    #[test]
    fn rotating_then_dragging_moves_both_finished_and_unfinished_buildings() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        for status in [1, 3] {
            let mut state = State::seed(&scene, String::new()).unwrap();
            let uid = "rotate-then-move".to_string();
            let original = serde_json::json!({"uid":uid,"type":1038,"x":64,"y":64,
                "direction":world::SE,"state":status,"buildStartTime":1000,"buildTotalTime":1000});
            state.entities.insert(uid.clone(), original.clone());
            let mut view = scene.clone();
            view.entities = state.world_entities_at(&scene, Some(1100)).unwrap();
            let selected = view.entities.iter().position(|e| e.uid == uid);
            let center = scene.projection.project(48., 48.);
            let camera = Camera {
                x: center[0],
                y: center[1],
                zoom: 1.,
                width: 1200,
                height: 800,
            };
            let mut editor = Editor {
                now: 1100,
                ..Default::default()
            };
            let mut message = String::new();
            let rotate = Event::KeyDown {
                timestamp: 0,
                window_id: 1,
                keycode: Some(Keycode::R),
                scancode: None,
                keymod: sdl2::keyboard::Mod::NOMOD,
                repeat: false,
            };
            editor.event(
                &rotate,
                &camera,
                crate::app::MapView {
                    source: &scene,
                    world: &view,
                },
                &state,
                selected,
                &mut message,
            );
            assert!(editor.edit.as_ref().unwrap().rotation_only);
            let direction = editor.edit.as_ref().unwrap().direction;
            assert_ne!(direction, world::SE);
            let press = Event::MouseButtonDown {
                timestamp: 0,
                window_id: 1,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x: 600,
                y: 400,
            };
            assert!(matches!(
                editor.event(
                    &press,
                    &camera,
                    crate::app::MapView {
                        source: &scene,
                        world: &view
                    },
                    &state,
                    selected,
                    &mut message
                ),
                ResultEvent::Consumed
            ));
            let motion = Event::MouseMotion {
                timestamp: 0,
                window_id: 1,
                which: 0,
                mousestate: MouseState::from_sdl_state(1),
                x: 760,
                y: 432,
                xrel: 160,
                yrel: 32,
            };
            assert!(matches!(
                editor.event(
                    &motion,
                    &camera,
                    crate::app::MapView {
                        source: &scene,
                        world: &view
                    },
                    &state,
                    selected,
                    &mut message
                ),
                ResultEvent::Consumed
            ));
            let edit = editor.edit.as_ref().unwrap();
            assert!(!edit.rotation_only);
            assert_eq!([edit.x, edit.y], [50, 47]);
            assert_eq!(edit.direction, direction);
            assert_eq!(state.entities[&uid], original);
        }
    }

    #[test]
    fn construction_drag_captures_footprint_and_keeps_stage_timer_and_grab_offset() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        let uid = "construction-drag".to_string();
        let original = serde_json::json!({"uid":uid, "type":1038, "x":64, "y":64,
            "direction": world::SE, "state":1, "buildStartTime":1000, "buildTotalTime":1000});
        state.entities.insert(uid.clone(), original.clone());
        let mut view = scene.clone();
        view.entities = state.world_entities_at(&scene, Some(1100)).unwrap();
        let entity = view.entities.iter().find(|e| e.uid == uid).unwrap();
        let center = scene.projection.project(entity.x, entity.y);
        let camera = Camera {
            x: center[0],
            y: center[1],
            zoom: 1.,
            width: 1200,
            height: 800,
        };
        let mut editor = Editor {
            now: 1100,
            edit: Some(LayoutEdit {
                uid: uid.clone(),
                x: entity.x as i32,
                y: entity.y as i32,
                direction: entity.direction,
                rotation_only: false,
            }),
            ..Default::default()
        };
        let first = editor.preview(&scene, &view, &state).unwrap().0;
        let [a, b, w, h] = first.footprint();
        let grab = camera
            .screen(scene.projection.project(a + w - 0.3, b + h - 0.3))
            .map(|v| v.round() as i32);
        let press = Event::MouseButtonDown {
            timestamp: 0,
            window_id: 1,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: grab[0],
            y: grab[1],
        };
        let mut message = String::new();
        assert!(matches!(
            editor.event(
                &press,
                &camera,
                crate::app::MapView {
                    source: &scene,
                    world: &view
                },
                &state,
                None,
                &mut message
            ),
            ResultEvent::Consumed
        ));
        assert!(editor.object_drag.is_some());
        let motion = Event::MouseMotion {
            timestamp: 0,
            window_id: 1,
            which: 0,
            mousestate: MouseState::from_sdl_state(1),
            x: grab[0] + 160,
            y: grab[1] + 32,
            xrel: 160,
            yrel: 32,
        };
        assert!(matches!(
            editor.event(
                &motion,
                &camera,
                crate::app::MapView {
                    source: &scene,
                    world: &view
                },
                &state,
                None,
                &mut message
            ),
            ResultEvent::Consumed
        ));
        let moved = editor.edit.clone().unwrap();
        assert_eq!(
            [moved.x, moved.y],
            [entity.x as i32 + 2, entity.y as i32 - 1]
        );
        assert_eq!(state.entities[&uid], original);
        editor.now = 1600;
        let preview = editor.preview(&scene, &view, &state).unwrap().0;
        let expected = state.catalog_entity(&scene, &original, Some(1600)).unwrap();
        assert_eq!(preview.tracks[0].texture, expected.tracks[0].texture);
        assert_ne!(preview.tracks[0].texture, first.tracks[0].texture);
        // A lost release is recovered by the next hover; the candidate must
        // stop following the pointer and must remain editable afterwards.
        let hover = Event::MouseMotion {
            timestamp: 0,
            window_id: 1,
            which: 0,
            mousestate: MouseState::from_sdl_state(0),
            x: grab[0] + 300,
            y: grab[1] + 100,
            xrel: 140,
            yrel: 68,
        };
        editor.event(
            &hover,
            &camera,
            crate::app::MapView {
                source: &scene,
                world: &view,
            },
            &state,
            None,
            &mut message,
        );
        assert!(!editor.owns_pointer());
        assert_eq!(
            [
                editor.edit.as_ref().unwrap().x,
                editor.edit.as_ref().unwrap().y
            ],
            [moved.x, moved.y]
        );
    }
}
