//! Frame-specific base diagnostics. Exercise the normal SDL event path with
//! a test profile while keeping scenario shortcuts out of browser builds.
use super::{input_events, render, ui};
use crate::Input;
use sdl2::{
    event::Event,
    keyboard::Keycode,
    mouse::{MouseButton, MouseState, MouseWheelDirection},
};
use warzone_app_client::{Camera, Scene, production::State};

/// A fresh player starts inside the campaign tutorial, without a harvester.
/// Keep synthetic input out of ordinary saves. Build the production fixture
/// through the same validated construction receipts as a player would use.
pub(crate) fn prepare_base(
    profile: &mut warzone_app_client::save::Profile,
    scene: &Scene,
    now: i64,
    production: bool,
) -> Result<(), String> {
    use warzone_app_client::{
        construction::HARVESTER,
        world::{NewPlacement, SW},
    };
    if !profile.state.test_only {
        return Err("Base diagnostics require a separate test profile".into());
    }
    if !profile.state.actions.is_empty() || profile.state.mission.is_some() {
        return Ok(());
    }
    let mut state = profile.state.clone();
    let prefs = state
        .systems
        .as_mut()
        .ok_or("Missing diagnostic preferences")?;
    prefs.set("TutorialComplete".into(), 1);
    prefs.set("tutorialCompleted".into(), 1);
    if production && state.building_count(HARVESTER) == 0 {
        let building = state.building_placement_offer(scene, HARVESTER)?;
        let duration = building.seconds(0);
        let price = building.cost_for(0).into_owned();
        let [x, y] = state
            .harvester_site(scene)
            .ok_or("No accessible test deposit")?;
        state.resources.extend(price);
        state.sync_preferences();
        let start = now.checked_sub(duration).ok_or("Invalid diagnostic time")?;
        let (site, _) = state.buy_building(
            scene,
            NewPlacement::new(HARVESTER, [x, y], SW),
            start,
            || Ok(42),
        )?;
        let uid = site
            .selected
            .as_deref()
            .ok_or("Missing diagnostic building")?;
        state = if site.construction_pending(scene, uid) {
            site.finish_construction(scene, uid, now, || Ok(42))?.0
        } else {
            site
        };
    }
    profile.commit(scene, state)
}

pub(crate) struct Frame<'a> {
    pub count: u64,
    pub window: u32,
    pub events: &'a sdl2::EventSubsystem,
    pub scene: &'a Scene,
    pub world: &'a Scene,
    pub state: &'a State,
}

impl Frame<'_> {
    pub(super) fn key(&self, keycode: Keycode) -> Result<(), String> {
        self.events
            .push_event(input_events::key_press(self.window, keycode))
    }

    pub(super) fn mouse(&self, down: bool, x: i32, y: i32) -> Result<(), String> {
        self.events.push_event(if down {
            Event::MouseButtonDown {
                timestamp: 0,
                window_id: self.window,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        } else {
            Event::MouseButtonUp {
                timestamp: 0,
                window_id: self.window,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        })
    }

    pub(crate) fn self_check(&self, camera: &Camera) -> Result<(), String> {
        let frame = self.count;
        let scene = self.world;

        match frame {
            10 => self.events.push_event(Event::MouseWheel {
                timestamp: 0,
                window_id: self.window,
                which: 0,
                x: 0,
                y: 1,
                direction: MouseWheelDirection::Normal,
                precise_x: 0.,
                precise_y: 1.,
                mouse_x: 300,
                mouse_y: 250,
            })?,
            20 => self.mouse(true, 300, 300)?,
            21 => self.events.push_event(Event::MouseMotion {
                timestamp: 0,
                window_id: self.window,
                which: 0,
                mousestate: MouseState::from_sdl_state(1),
                x: 380,
                y: 340,
                xrel: 80,
                yrel: 40,
            })?,
            22 => self.mouse(false, 380, 340)?,
            50 => self.key(Keycode::Home)?,
            60 | 61 => {
                let e = scene
                    .entities
                    .iter()
                    .find(|e| e.type_id == 1000)
                    .ok_or("Self-check requires headquarters")?;
                let p = camera.screen(scene.projection.project(e.x, e.y));
                self.mouse(frame == 60, p[0].round() as i32, p[1].round() as i32)?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn layout(
        &self,
        mode: &str,
        camera: &mut Camera,
        grab: Option<([f64; 2], [f64; 2])>,
    ) -> Result<(), String> {
        let frame = self.count;
        let view = self.world;

        let uid = "28A3D7B66192873A6BFE";
        let e = view
            .entities
            .iter()
            .find(|e| e.uid == uid)
            .ok_or("World check needs saved tent")?;
        if frame == 0 {
            let p = view.projection.project(43.0, 48.0);
            camera.x = p[0];
            camera.y = p[1];
            camera.zoom = 0.85;
        }
        let point = |x: f64, y: f64| {
            let p = camera.screen(view.projection.project(x, y));
            (p[0].round() as i32, p[1].round() as i32)
        };
        if frame == 5 || frame == 6 {
            let (x, y) = point(e.x, e.y);
            self.mouse(frame == 5, x, y)?;
        }
        if mode == "view" {
            return Ok(());
        }
        if frame == 10 {
            self.key(if mode == "rotate" {
                Keycode::R
            } else {
                Keycode::M
            })?;
        }
        if mode != "rotate" && (frame == 20 || frame == 35) {
            let (x, y) = if frame == 20 && mode == "move" {
                point(47.0, 44.0)
            } else {
                point(43.0, 52.0)
            };
            let (from, anchor) = grab.ok_or("World diagnostic has no editable preview")?;
            let to = [
                x as f64 + from[0] - anchor[0],
                y as f64 + from[1] - anchor[1],
            ];
            self.mouse(true, from[0].round() as i32, from[1].round() as i32)?;
            self.events.push_event(Event::MouseMotion {
                timestamp: 0,
                window_id: self.window,
                which: 0,
                mousestate: MouseState::from_sdl_state(1),
                x: to[0].round() as i32,
                y: to[1].round() as i32,
                xrel: (to[0] - from[0]).round() as i32,
                yrel: (to[1] - from[1]).round() as i32,
            })?;
            self.mouse(false, to[0].round() as i32, to[1].round() as i32)?;
        }
        if mode == "move" && frame == 28 {
            self.key(Keycode::Return)?;
        }
        if frame == 45 {
            match mode {
                "cancel" => self.key(Keycode::Escape)?,
                "rotate" => self.key(Keycode::Return)?,
                _ => self.mouse(true, 70, camera.height as i32 - 25)?,
            }
        }
        if mode == "move" && frame == 46 {
            self.mouse(false, 70, camera.height as i32 - 25)?;
        }
        Ok(())
    }

    pub(crate) fn construction(&self, mode: &str, camera: &mut Camera) -> Result<(), String> {
        let frame = self.count;
        let (view, seed, state) = (self.world, self.scene, self.state);

        if frame == 0 {
            let p = view.projection.project(43.0, 48.0);
            camera.x = p[0];
            camera.y = p[1];
            camera.zoom = 0.85;
        }
        let point = |x: f64, y: f64| {
            let p = camera.screen(view.projection.project(x, y));
            (p[0].round() as i32, p[1].round() as i32)
        };
        if matches!(mode, "place" | "cancel") {
            if frame == 5 {
                self.key(Keycode::C)?;
            }
            if frame == 8 {
                let n = state
                    .building_items(seed)
                    .iter()
                    .position(|b| b.id == 1007)
                    .ok_or("Missing oil shop item")?;
                for _ in 0..n {
                    self.key(Keycode::Right)?;
                }
            }
            if frame == 15 {
                self.key(Keycode::Return)?;
            }
            if frame == 22 || frame == 40 {
                let (x, y) = if frame == 22 {
                    point(47.0, 44.0)
                } else {
                    point(43.0, 52.0)
                };
                self.events.push_event(Event::MouseMotion {
                    timestamp: 0,
                    window_id: self.window,
                    which: 0,
                    mousestate: MouseState::from_sdl_state(0),
                    x,
                    y,
                    xrel: 0,
                    yrel: 0,
                })?;
            }
            if mode == "place" && frame == 30 {
                self.key(Keycode::Return)?;
            }
            if frame == 60 {
                if mode == "cancel" {
                    self.key(Keycode::Escape)?;
                } else {
                    self.mouse(true, 70, camera.height as i32 - 25)?;
                }
            }
            if frame == 61 && mode == "place" {
                self.mouse(false, 70, camera.height as i32 - 25)?;
            }
        } else {
            if frame == 5 || frame == 6 {
                let uid = state
                    .actions
                    .iter()
                    .find(|a| a.kind == "building_buy")
                    .ok_or("Needs purchased building")?
                    .uid
                    .as_str();
                let e = view
                    .entities
                    .iter()
                    .find(|e| e.uid == uid)
                    .ok_or("Purchased building not drawn")?;
                let (x, y) = point(e.x, e.y);
                self.mouse(frame == 5, x, y)?;
            }
            if frame == 30 && matches!(mode, "wait" | "finish" | "produce") {
                self.key(Keycode::Return)?;
            }
        }
        Ok(())
    }

    pub(crate) fn lifecycle(
        &self,
        mode: &str,
        camera: &mut Camera,
        source_ui: &ui::Ui,
    ) -> Result<(), String> {
        let frame = self.count;
        let (view, state) = (self.world, self.state);

        if mode != "view" {
            let e = if mode == "repair" {
                view.entities
                    .iter()
                    .find(|e| state.repair_pending(view, &e.uid))
            } else {
                view.entities.iter().find(|e| e.uid == "389788198448260844")
            };
            if frame == 0 {
                let e = e.ok_or("Missing lifecycle fixture")?;
                let p = view.projection.project(e.x, e.y);
                camera.x = p[0];
                camera.y = p[1];
            }
            if frame == 4 || frame == 5 {
                self.mouse(
                    frame == 4,
                    (camera.width / 2) as i32,
                    (camera.height / 2) as i32,
                )?;
            }
            if frame == 10 && mode != "repair" {
                self.key(Keycode::Delete)?;
            }
            if mode == "cancel" && frame == 22 {
                self.key(Keycode::Escape)?;
            }
            if mode == "sell" && matches!(frame, 12 | 13 | 22 | 23) {
                let point = if view
                    .interface
                    .as_ref()
                    .is_some_and(|c| c.symbols.contains_key("message"))
                {
                    let v = source_ui
                        .original_view(view, state, camera)
                        .ok_or("Missing sale view")?;
                    let h = v
                        .hits
                        .iter()
                        .find(|h| h.action == warzone_app_client::interface::Action::Confirm)
                        .ok_or("Missing source sale confirmation")?;
                    [
                        (h.rect[0] + h.rect[2] / 2.).round() as i32,
                        (h.rect[1] + h.rect[3] / 2.).round() as i32,
                    ]
                } else {
                    let r = render::modal_layout(camera).claim;
                    [r.x() + 30, r.y() + 12]
                };
                // A press elsewhere followed by release on Sell must never confirm.
                if frame == 12 {
                    self.mouse(true, 1, 1)?;
                }
                if frame == 13 {
                    self.mouse(false, point[0], point[1])?;
                }
                if frame == 22 || frame == 23 {
                    self.mouse(frame == 22, point[0], point[1])?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn workshop(&self, mode: &str, camera: &mut Camera) -> Result<(), String> {
        let frame = self.count;
        let (view, seed, state) = (self.world, self.scene, self.state);

        if mode == "view" {
            return Ok(());
        }
        if frame == 0 {
            let p = if mode == "lab-buy" {
                view.projection.project(49.0, 50.0)
            } else {
                let e = if mode.starts_with("train-") {
                    view.entities.iter().find(|e| e.uid == "335977976794178293")
                } else if mode.starts_with("research-") {
                    view.entities.iter().find(|e| {
                        e.type_id == warzone_app_client::tuning::facility::RESEARCH_CENTER
                    })
                } else {
                    view.entities.iter().find(|e| e.type_id == 1038)
                }
                .ok_or("Missing workshop check building")?;
                view.projection.project(e.x, e.y)
            };
            camera.x = p[0];
            camera.y = p[1];
        }
        if mode == "lab-buy" {
            if frame == 5 {
                self.key(Keycode::C)?;
            }
            if frame == 8 {
                let n = state
                    .building_items(seed)
                    .iter()
                    .position(|b| b.id == 1038)
                    .ok_or("Missing lab offer")?;
                for _ in 0..n {
                    self.key(Keycode::Right)?;
                }
            }
        } else if frame == 4 || frame == 5 {
            self.mouse(
                frame == 4,
                (camera.width / 2) as i32,
                (camera.height / 2) as i32,
            )?;
        }
        if (mode.starts_with("steel-") || mode == "train-commando") && frame == 12 {
            self.key(Keycode::Tab)?;
        }
        if frame == 15 {
            self.key(Keycode::Return)?;
        }
        let placement = matches!(mode, "lab-buy" | "train-cancel" | "train-place");
        if mode == "train-place" && (frame == 20 || frame == 21) {
            self.key(Keycode::R)?;
        }
        if placement && (frame == 25 || frame == 36) {
            let (x, y) = if mode == "lab-buy" {
                (49.0, 53.0)
            } else if frame == 25 {
                (47.0, 44.0)
            } else {
                (43.0, 52.0)
            };
            let p = camera.screen(view.projection.project(x, y));
            self.events.push_event(Event::MouseMotion {
                timestamp: 0,
                window_id: self.window,
                which: 0,
                mousestate: MouseState::from_sdl_state(0),
                x: p[0].round() as i32,
                y: p[1].round() as i32,
                xrel: 0,
                yrel: 0,
            })?;
        }
        if mode == "train-place" && frame == 30 {
            self.key(Keycode::Return)?;
        }
        if placement && frame == 45 {
            if mode == "train-cancel" {
                self.key(Keycode::Escape)?;
            } else {
                self.mouse(true, 70, camera.height as i32 - 25)?;
            }
        }
        if matches!(mode, "lab-buy" | "train-place") && frame == 46 {
            self.mouse(false, 70, camera.height as i32 - 25)?;
        }
        Ok(())
    }

    pub(crate) fn systems(
        &self,
        mode: &str,
        camera: &mut Camera,
        input: &mut Input,
        ui: &mut ui::Ui,
        recipe_index: &mut usize,
    ) -> Result<(), String> {
        let (count, world, scene) = (self.count, self.world, self.scene);
        if count == 5 && matches!(mode, "claim" | "unlock") {
            let type_id = if mode == "claim" { 1010 } else { 1007 };
            let i = world
                .entities
                .iter()
                .position(|e| e.type_id == type_id)
                .ok_or("Missing diagnostic building")?;
            input.selected = Some(i);
            let e = &world.entities[i];
            let p = scene.projection.project(e.x, e.y);
            camera.x = p[0];
            camera.y = p[1];
            if mode == "unlock" {
                let c = scene.economy.as_ref().unwrap();
                *recipe_index = c.buildings[&type_id]
                    .recipes
                    .iter()
                    .position(|id| self.state.needs_recipe_unlock(scene, *id))
                    .ok_or("No locked recipe available")?;
            }
        }
        let click_frame = if mode == "claim" { 30 } else { 15 };
        if matches!(mode, "claim" | "shop") && (count == click_frame || count == click_frame + 1) {
            let r = render::modal_layout(camera).claim;
            let x = r.x() + 30;
            let y = r.y() + 12;
            self.mouse(count == click_frame, x, y)?;
        }
        let key = match (mode, count) {
            ("claim", 10) | ("unlock", 10 | 20) => Keycode::Return,
            ("claim", 20) => {
                ui.index = self
                    .state
                    .active_quests(scene)
                    .iter()
                    .position(|q| q.id == 4)
                    .ok_or("Quest4 missing")?;
                Keycode::Q
            }
            ("shop", 5) => {
                ui.index = self
                    .state
                    .shop_items(scene)
                    .iter()
                    .position(|i| i.id == 4001)
                    .ok_or("Pack4001 missing")?;
                Keycode::B
            }
            ("inventory", 5) => Keycode::I,
            ("claim" | "unlock", _) => return Ok(()),
            (_, 5) => Keycode::Q,
            _ => return Ok(()),
        };
        self.key(key)
    }
    pub(crate) fn production(
        &self,
        mode: &str,
        camera: &mut Camera,
        input: &mut Input,
        ui: &ui::Ui,
    ) -> Result<(), String> {
        let (count, world, scene) = (self.count, self.world, self.scene);
        if !matches!(count, 5 | 10 | 11) {
            return Ok(());
        }
        let i = world
            .entities
            .iter()
            .position(|e| e.type_id == warzone_app_client::construction::HARVESTER)
            .ok_or("Production check needs harvester")?;
        let e = &world.entities[i];
        if count == 5 {
            input.selected = (mode != "collect").then_some(i);
            let p = scene.projection.project(e.x, e.y);
            camera.x = p[0];
            camera.y = p[1];
        } else if mode == "collect" {
            // The PC HUD collects via the ready marker. Its index is the
            // saved map order, which differs from the renderer's draw order.
            let index = self
                .state
                .entities
                .keys()
                .position(|key| key == &e.uid)
                .ok_or("Diagnostic harvester missing from profile")?;
            let action = warzone_app_client::interface::Action::ObjectPrimary(index);
            let markers = ui.world_markers(scene, self.state, camera);
            let [x, y, w, h] = markers
                .hits
                .iter()
                .find(|hit| hit.action == action)
                .ok_or("Harvester has no ready marker")?
                .rect;
            self.mouse(count == 10, (x + w / 2.) as i32, (y + h / 2.) as i32)?;
        } else if count == 10 && mode != "idle" {
            self.key(Keycode::Return)?;
        }
        Ok(())
    }
}
