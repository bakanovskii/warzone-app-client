//! Mission replay uses the same controls and event queue as a live battle.
use super::*;
use crate::app::scenarios::Frame;

impl Ui {
    fn script_pointer_blocked(&self, scene: &Scene, state: &State) -> bool {
        (self.camera_motion.is_some()
            || state
                .mission
                .as_ref()
                .and_then(|m| m.battle.camera_request.as_ref())
                .is_some_and(|r| r.serial > self.camera_serial))
            && warzone_app_client::story::current(scene, state).is_none()
    }
    pub(super) fn diagnostic_pick_point(
        &self,
        scene: &Scene,
        state: &State,
        uid: &str,
    ) -> Result<Option<[i32; 2]>, String> {
        let e = self
            .view
            .entities
            .iter()
            .find(|e| e.uid == uid)
            .ok_or("Missing visible replay entity")?;
        let source = self.source_view(scene, state);
        let [x, y, w, h] = e.footprint();
        let mut cells = vec![[e.x, e.y]];
        for i in 0..=(w * 2.) as i32 {
            for j in 0..=(h * 2.) as i32 {
                cells.push([x - 0.25 + i as f64 * 0.5, y - 0.25 + j as f64 * 0.5]);
            }
        }
        let mut bonus = false;
        for p in cells {
            let p = self.camera.screen(scene.projection.project(p[0], p[1]));
            let q = [(p[0] + 1e-9).floor() as i32, (p[1] + 1e-9).floor() as i32];
            if q[0] < 0
                || q[1] < warzone_app_client::hud::height(scene, &self.camera)
                || q[0] >= self.camera.width as i32
                || q[1] >= self.camera.height as i32
            {
                continue;
            }
            if !self
                .pick_current([q[0] as f64, q[1] as f64], |_| true)
                .is_some_and(|i| self.view.entities[i].uid == uid)
            {
                continue;
            }
            if let Some(v) = &source {
                if v.blocks(q[0], q[1]) {
                    continue;
                }
                if let Some(action) = v.hit(q[0], q[1]) {
                    bonus |= matches!(action, SourceAction::FallingPickup(..));
                    continue;
                }
            }
            return Ok(Some(q));
        }
        // The source bonus owns its touch rectangle until manual/automatic
        // flight. A test player may wait; never click through it or consume a
        // paid battle command against a different selection.
        if bonus {
            return Ok(None);
        }
        let screen = self.camera.screen(scene.projection.project(e.x, e.y));
        Err(format!(
            "No selectable visible footprint for {uid}; entity={:?}; screen={screen:?}; camera={:?}; story={:?}; pan={}; serial={}; modal={}; notice={:?}",
            [e.x, e.y],
            [self.camera.x, self.camera.y, self.camera.zoom],
            warzone_app_client::story::current(scene, state).map(|s| s.0),
            self.camera_motion.is_some(),
            self.camera_serial,
            source.as_ref().is_some_and(|v| v.modal),
            self.notice
        ))
    }
    fn script_bonus_obstructs(
        &self,
        scene: &Scene,
        state: &State,
        action: &serde_json::Value,
    ) -> bool {
        if !matches!(
            action[0].as_str(),
            Some("move" | "move_confirm" | "attack" | "attack_confirm")
        ) {
            return false;
        }
        action.as_array().is_some_and(|a| {
            a.iter().skip(1).filter_map(|v| v.as_str()).any(|uid| {
                self.diagnostic_pick_point(scene, state, uid)
                    .is_ok_and(|p| p.is_none())
            })
        })
    }
    fn diagnostic_drag_start(&self, scene: &Scene, state: &State) -> Result<[i32; 2], String> {
        let view = self.source_view(scene, state);
        diagnostic_map_drag_start(
            &self.camera,
            warzone_app_client::hud::height(scene, &self.camera),
            view.as_ref(),
        )
        .ok_or_else(|| "No unblocked tactical point for diagnostic camera drag".into())
    }
}

pub(super) fn diagnostic_map_drag_start(
    camera: &Camera,
    hud_height: i32,
    view: Option<&SourceView>,
) -> Option<[i32; 2]> {
    [0.5, 0.3, 0.7, 0.15, 0.85]
        .into_iter()
        .flat_map(|fx| {
            [0.5, 0.35, 0.65, 0.8].into_iter().map(move |fy| {
                [
                    (camera.width as f64 * fx) as i32,
                    (camera.height as f64 * fy) as i32,
                ]
            })
        })
        .find(|p| {
            p[1] >= hud_height
                && view.is_none_or(|v| !v.blocks(p[0], p[1]) && v.hit(p[0], p[1]).is_none())
        })
}

impl Frame<'_> {
    pub(crate) fn waiting_for_input(
        &self,
        script: &serde_json::Value,
        controller: Option<&Ui>,
        ui: &crate::ui::Ui,
    ) -> bool {
        script["steps"].as_array().is_some_and(|steps| {
            steps.iter().any(|step| {
                if step["frame"].as_u64() != Some(self.count) {
                    return false;
                }
                let action = &step["action"];
                let pointer = action[0].as_str().is_some_and(|kind| kind != "key");
                let advance = action[0] == "key" && (action[1] == "Enter" || action[1] == "Space")
                    || pointer && (action[0] == "battle_ui" || action[0] == "ui");
                controller.map_or_else(
                    || !ui.bottom_input_ready() || advance && !ui.story_input_ready(),
                    |u| {
                        !u.result_presentation_ready()
                            || pointer
                                && (u.script_pointer_blocked(self.scene, self.state)
                                    || u.script_bonus_obstructs(self.scene, self.state, action))
                            || advance && !u.story_input_ready(self.scene, self.state)
                    },
                )
            })
        })
    }

    pub(crate) fn mission(
        &self,
        script: &serde_json::Value,
        controller: Option<&Ui>,
        base_camera: &Camera,
        base_ui: &crate::ui::Ui,
    ) -> Result<(), String> {
        let (frame, events, id, scene, state) =
            (self.count, self.events, self.window, self.scene, self.state);
        let click = |[x, y]: [i32; 2]| -> Result<(), String> {
            self.mouse(true, x, y)?;
            self.mouse(false, x, y)
        };
        for step in script["steps"]
            .as_array()
            .ok_or("Missing mission script steps")?
        {
            if step["frame"].as_u64() != Some(frame) {
                continue;
            }
            let a = &step["action"];
            match a[0].as_str().ok_or("Missing script action")? {
                "pointer_down" | "pointer_move" | "pointer_up" => {
                    let name = a[0].as_str().unwrap();
                    let x = a[1].as_i64().ok_or("Missing pointer x")? as i32;
                    let y = a[2].as_i64().ok_or("Missing pointer y")? as i32;
                    if name == "pointer_move" {
                        let count = a[5].as_u64().unwrap_or(1).clamp(1, 1024);
                        let dx = a[3].as_i64().unwrap_or(0) as i32;
                        let dy = a[4].as_i64().unwrap_or(0) as i32;
                        for _ in 0..count {
                            events.push_event(Event::MouseMotion {
                                timestamp: 0,
                                window_id: id,
                                which: 0,
                                mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                                x,
                                y,
                                xrel: dx,
                                yrel: dy,
                            })?;
                        }
                    } else {
                        self.mouse(name == "pointer_down", x, y)?;
                    }
                }
                "base_focus" => {
                    if controller.is_some() {
                        return Err("Base focus inside mission".into());
                    }
                    let uid = a[1].as_str().ok_or("Missing base entity")?;
                    let entities = state.world_entities_at(scene, None)?;
                    let e = entities
                        .iter()
                        .find(|e| e.uid == uid)
                        .ok_or("Missing base entity")?;
                    let p = base_camera.screen(scene.projection.project(e.x, e.y));
                    let (dx, dy) = (
                        (base_camera.width / 2) as i32 - p[0].round() as i32,
                        (base_camera.height / 2) as i32 - p[1].round() as i32,
                    );
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    // A zero-distance focus gesture used to tap a bobbing ready
                    // marker at the camera center. Pan from a point without any
                    // source UI target instead, using ordinary SDL mouse events.
                    let source = base_ui.original_view(scene, state, base_camera);
                    let (x, y) = [0.5, 0.7, 0.3, 0.85]
                        .into_iter()
                        .flat_map(|fx| {
                            [0.5, 0.7, 0.3].into_iter().map(move |fy| {
                                (
                                    (base_camera.width as f64 * fx) as i32,
                                    (base_camera.height as f64 * fy) as i32,
                                )
                            })
                        })
                        .find(|(x, y)| {
                            source.as_ref().is_none_or(|v| {
                                !v.hits.iter().any(|h| {
                                    *x as f64 >= h.rect[0]
                                        && (*x as f64) < h.rect[0] + h.rect[2]
                                        && *y as f64 >= h.rect[1]
                                        && (*y as f64) < h.rect[1] + h.rect[3]
                                })
                            })
                        })
                        .ok_or("No unblocked source point for camera pan")?;
                    self.mouse(true, x, y)?;
                    events.push_event(Event::MouseMotion {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                        x: x + dx,
                        y: y + dy,
                        xrel: dx,
                        yrel: dy,
                    })?;
                    events.push_event(Event::MouseButtonUp {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x: x + dx,
                        y: y + dy,
                    })?;
                }
                "screen_drag" | "deploy" => {
                    let point = |v: &serde_json::Value| -> Result<(i32, i32), String> {
                        let x = v[0].as_i64().ok_or("Missing screen x")? as i32;
                        let y = v[1].as_i64().ok_or("Missing screen y")? as i32;
                        if x < 0
                            || y < 0
                            || x >= base_camera.width as i32
                            || y >= base_camera.height as i32
                        {
                            return Err("Screen drag outside viewport".into());
                        }
                        Ok((x, y))
                    };
                    let ((x, y), (tx, ty)) = if a[0] == "deploy" {
                        let ui = controller.ok_or("No deployment controller")?;
                        let kind = a[1].as_u64().ok_or("Missing deployment type")? as u32;
                        let index = Ui::types(scene, state)
                            .iter()
                            .position(|id| *id == kind)
                            .ok_or("No source unit card")?;
                        let view = ui
                            .source_view(scene, state)
                            .ok_or("No source deployment view")?;
                        let h = view
                            .hits
                            .iter()
                            .find(|h| h.action == SourceAction::Choose(index))
                            .ok_or("No available source unit card")?;
                        let p = ui.camera.screen(scene.projection.project(
                            a[2][0].as_f64().ok_or("Missing drop x")?,
                            a[2][1].as_f64().ok_or("Missing drop y")?,
                        ));
                        let scale = warzone_app_client::hud::scale(&ui.camera);
                        (
                            (
                                (h.rect[0] + h.rect[2] / 2.).round() as i32,
                                (h.rect[1] + h.rect[3] / 2.).round() as i32,
                            ),
                            (
                                (p[0] - 2. * scale).round() as i32,
                                (p[1] - 25. * scale).round() as i32,
                            ),
                        )
                    } else {
                        (point(&a[1])?, point(&a[2])?)
                    };
                    self.mouse(true, x, y)?;
                    if a[0] == "deploy" {
                        // Leave the horizontal card scroller vertically before
                        // crossing the map, as an actual deployment gesture does.
                        events.push_event(Event::MouseMotion {
                            timestamp: 0,
                            window_id: id,
                            which: 0,
                            mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                            x,
                            y: y - 40,
                            xrel: 0,
                            yrel: -40,
                        })?;
                    }
                    events.push_event(Event::MouseMotion {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                        x: tx,
                        y: ty,
                        xrel: tx - x,
                        yrel: ty - y,
                    })?;
                    events.push_event(Event::MouseButtonUp {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x: tx,
                        y: ty,
                    })?;
                }
                "base_place" => {
                    if controller.is_some() {
                        return Err("Base placement inside mission".into());
                    }
                    let (from, anchor) = base_ui
                        .preview_drag_geometry
                        .ok_or("No preview for placement drag")?;
                    let p = base_camera.screen(scene.projection.project(
                        a[1].as_f64().ok_or("Missing placement x")?,
                        a[2].as_f64().ok_or("Missing placement y")?,
                    ));
                    let to = [p[0] + from[0] - anchor[0], p[1] + from[1] - anchor[1]];
                    let (from, to) = (from.map(|n| n.round() as i32), to.map(|n| n.round() as i32));
                    events.push_event(Event::MouseButtonDown {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x: from[0],
                        y: from[1],
                    })?;
                    events.push_event(Event::MouseMotion {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                        x: to[0],
                        y: to[1],
                        xrel: to[0] - from[0],
                        yrel: to[1] - from[1],
                    })?;
                    events.push_event(Event::MouseButtonUp {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x: to[0],
                        y: to[1],
                    })?;
                }
                "base_hover" => {
                    if controller.is_some() {
                        return Err("Base hover inside mission".into());
                    }
                    let x = a
                        .get(1)
                        .and_then(serde_json::Value::as_f64)
                        .ok_or("Missing map x")?;
                    let y = a
                        .get(2)
                        .and_then(serde_json::Value::as_f64)
                        .ok_or("Missing map y")?;
                    let p = base_camera.screen(scene.projection.project(x, y));
                    events.push_event(Event::MouseMotion {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mousestate: sdl2::mouse::MouseState::from_sdl_state(0),
                        x: p[0].round() as i32,
                        y: p[1].round() as i32,
                        xrel: 0,
                        yrel: 0,
                    })?;
                }
                "base_pick" => {
                    if controller.is_some() {
                        return Err("Base pick inside mission".into());
                    }
                    let uid = a[1].as_str().ok_or("Missing base entity")?;
                    let entities = state.world_entities_at(scene, None)?;
                    let entity = entities
                        .iter()
                        .find(|e| e.uid == uid)
                        .ok_or("Missing base entity")?;
                    let p = base_camera.screen(scene.projection.project(entity.x, entity.y));
                    if p[0] < 0.
                        || p[1] < 0.
                        || p[0] >= base_camera.width as f64
                        || p[1] >= base_camera.height as f64
                    {
                        return Err("Base entity outside diagnostic viewport".into());
                    }
                    click([(p[0] + 1e-9).floor() as i32, (p[1] + 1e-9).floor() as i32])?;
                }
                "battle_ui" => {
                    let ui = controller.ok_or("Tactical UI outside mission")?;
                    let a = match a[1].as_str().unwrap_or("") {
                        "energy" => SourceAction::Energy,
                        "energy_buy" => SourceAction::EnergyBuy,
                        "energy_small" => {
                            SourceAction::UseEnergyCan(warzone_app_client::inventory::SMALL_ENERGY)
                        }
                        "energy_full" => {
                            SourceAction::UseEnergyCan(warzone_app_client::inventory::FULL_ENERGY)
                        }
                        "energy_wait" => SourceAction::EnergyWait,
                        "primary" => SourceAction::Primary,
                        "close" => SourceAction::Close,
                        "goals" => SourceAction::Quest(0),
                        "dismiss" => SourceAction::Dismiss,
                        "confirm" => SourceAction::Confirm,
                        "surrender" | "finish" => SourceAction::Cancel,
                        "choose" => SourceAction::Choose(
                            a[2].as_u64().ok_or("Missing troop index")? as usize,
                        ),
                        _ => return Err("Unknown tactical UI action".into()),
                    };
                    let v = ui
                        .source_view(scene, state)
                        .ok_or("Original tactical UI unavailable")?;
                    let h = v
                        .hits
                        .iter()
                        .find(|h| h.action == a)
                        .ok_or("Original tactical action unavailable")?;
                    click([
                        (h.rect[0] + h.rect[2] * 0.5).round() as i32,
                        (h.rect[1] + h.rect[3] * 0.5).round() as i32,
                    ])?;
                }
                "deployment_press" | "deployment_move" | "deployment_release" => {
                    let ui = controller.ok_or("Deployment drag outside mission")?;
                    let name = a[0].as_str().unwrap();
                    let (x, y) = if name == "deployment_press" {
                        let kind = a[1].as_u64().ok_or("Missing troop type")? as u32;
                        let index = Ui::types(scene, state)
                            .iter()
                            .position(|id| *id == kind)
                            .ok_or("Troop absent from roster")?;
                        let v = ui
                            .source_view(scene, state)
                            .ok_or("No source deployment UI")?;
                        let h = v
                            .hits
                            .iter()
                            .find(|h| h.action == SourceAction::Choose(index))
                            .ok_or("Troop thumbnail unavailable")?;
                        (
                            (h.rect[0] + h.rect[2] * 0.5).round() as i32,
                            (h.rect[1] + h.rect[3] * 0.5).round() as i32,
                        )
                    } else {
                        let p = ui.camera.screen(scene.projection.project(
                            a[1][0].as_f64().ok_or("Missing drop x")?,
                            a[1][1].as_f64().ok_or("Missing drop y")?,
                        ));
                        let scale = warzone_app_client::hud::scale(&ui.camera);
                        (
                            (p[0] - 2. * scale).round() as i32,
                            (p[1] - 25. * scale).round() as i32,
                        )
                    };
                    events.push_event(match name {
                        "deployment_press" => Event::MouseButtonDown {
                            timestamp: 0,
                            window_id: id,
                            which: 0,
                            mouse_btn: MouseButton::Left,
                            clicks: 1,
                            x,
                            y,
                        },
                        "deployment_move" => Event::MouseMotion {
                            timestamp: 0,
                            window_id: id,
                            which: 0,
                            mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                            x,
                            y,
                            xrel: 0,
                            yrel: 0,
                        },
                        _ => Event::MouseButtonUp {
                            timestamp: 0,
                            window_id: id,
                            which: 0,
                            mouse_btn: MouseButton::Left,
                            clicks: 1,
                            x,
                            y,
                        },
                    })?;
                }
                "ui_scroll" => {
                    events.push_event(Event::MouseWheel {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        x: 0,
                        y: a[1].as_i64().ok_or("Missing scroll delta")? as i32,
                        direction: sdl2::mouse::MouseWheelDirection::Normal,
                        precise_x: 0.,
                        precise_y: a[1].as_f64().unwrap() as f32,
                        mouse_x: (base_camera.width / 2) as i32,
                        mouse_y: (base_camera.height - 60) as i32,
                    })?;
                }
                "ui" => {
                    use warzone_app_client::interface::Action as A;
                    let action = match a[1].as_str().unwrap_or("") {
                        "show_quest" => A::ShowQuest(
                            a[2].as_u64().ok_or("Missing quest ID")? as u32,
                            a[3].as_u64().ok_or("Missing exercise index")? as usize,
                        ),
                        "land_open" => A::LandOpen(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing land ID")? as u32,
                        ),
                        "land_coins" => A::LandCoins,
                        "land_cash" => A::LandCash,
                        "land_topup" => A::LandTopup,
                        "bonus_pickup" => A::BonusPickup(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing bonus recipe")? as u32,
                        ),
                        "falling_pickup" => {
                            let id = a
                                .get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing falling item")?
                                as u32;
                            let receipt = state
                                .actions
                                .iter()
                                .rev()
                                .find(|a| matches!(a.kind.as_str(), "collect" | "workshop_collect"))
                                .ok_or("Missing production reward")?;
                            A::FallingPickup(
                                receipt.sequence,
                                id,
                                a.get(3).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize,
                            )
                        }
                        "inventory" => A::Inventory,
                        "material_info" => A::MaterialInfo(
                            a.get(2)
                                .and_then(|v| v.as_u64())
                                .ok_or("Expected material ID")? as u32,
                        ),
                        "buy_material" => A::BuyMaterial(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing material id")? as u32,
                        ),
                        "buy_research" => A::BuyResearch(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing research id")? as u32,
                        ),
                        "world_ready" | "world_ready_double" => A::ObjectPrimary(
                            state
                                .entities
                                .keys()
                                .position(|uid| {
                                    Some(uid.as_str())
                                        == a.get(2).and_then(serde_json::Value::as_str)
                                })
                                .ok_or("Missing ready marker entity")?,
                        ),
                        "shop_tab" => A::ShopTab(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing shop tab")? as u32,
                        ),
                        "shop_buy" => A::ShopBuy(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing shop item")? as u32,
                        ),
                        "shop_unlock" => A::ShopUnlock(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing shop item")? as u32,
                        ),
                        "upgrade_unit" | "upgrade_open" | "upgrade_info" | "upgrade_start"
                        | "upgrade_buy" => {
                            let id = a
                                .get(2)
                                .and_then(serde_json::Value::as_u64)
                                .and_then(|n| u32::try_from(n).ok())
                                .ok_or("Missing upgrade action ID")?;
                            match a[1].as_str().unwrap() {
                                "upgrade_unit" => A::UpgradeUnit(id),
                                "upgrade_open" => A::UpgradeOpen(id),
                                "upgrade_info" => A::UpgradeInfo(id),
                                "upgrade_start" => A::UpgradeStart(id),
                                _ => A::UpgradeBuy(id),
                            }
                        }
                        "resource_speedup" => A::ResourceSpeedup,
                        "recipe_access" => A::RecipeAccess(
                            a.get(2)
                                .and_then(|v| v.as_u64())
                                .ok_or("Missing recipe id")? as u32,
                        ),
                        "research_access" => A::ResearchAccess(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing research id")? as u32,
                        ),
                        "claim_quest" => A::ClaimQuest(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing quest id")? as u32,
                        ),
                        "quest" => A::Quest(
                            a.get(2).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize,
                        ),
                        "achievements" => A::Achievements,
                        "leagues" => A::PvpLeagues,
                        "leagues_help" => A::LeaguesHelp,
                        "league_select" => A::LeagueSelect(
                            a.get(2)
                                .and_then(|v| v.as_u64())
                                .ok_or("Missing league index")?
                                as usize,
                        ),
                        "claim_achievement" => A::ClaimAchievement(
                            a[2].as_u64().ok_or("Missing achievement")? as u32,
                            a[3].as_u64().ok_or("Missing achievement tier")? as usize,
                        ),
                        "bank" => A::Bank,
                        "bank_claim" => A::BankClaim(
                            a.get(2)
                                .and_then(|v| v.as_u64())
                                .ok_or("Missing bank offer")? as u32,
                        ),
                        "energy" => A::Energy,
                        "energy_buy" => A::EnergyBuy,
                        "energy_wait" => A::EnergyWait,
                        "primary" => A::Primary,
                        "produce" => A::Produce(
                            a.get(2).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize,
                        ),
                        "choose" => A::Choose(
                            a.get(2).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize,
                        ),
                        "dismiss" => A::Dismiss,
                        "support" => A::Support,
                        "settings" => A::Settings,
                        "close" => A::Close,
                        "tutorial_cancel" => A::TutorialCancel,
                        "music" => A::Music,
                        "language" => A::Language,
                        "english" => A::English,
                        "russian" => A::Russian,
                        "chinese" => A::Chinese,
                        "sound" => A::Sound,
                        "move" => A::Move,
                        "rotate" => A::Rotate,
                        "sell" => A::Sell,
                        "confirm" => A::Confirm,
                        "cancel" => A::Cancel,
                        "construction" => A::Construction,
                        "missions" => A::Missions,
                        "pvp" => A::Pvp,
                        "mission_select" => A::MissionSelect(
                            a.get(2)
                                .and_then(serde_json::Value::as_u64)
                                .ok_or("Missing mission index")?
                                as usize,
                        ),
                        _ => return Err("Unknown source UI action".into()),
                    };
                    let view = base_ui
                        .original_view(scene, state, base_camera)
                        .ok_or("No source interface for diagnostic click")?;
                    let h = view
                        .hits
                        .iter()
                        .find(|h| h.action == action)
                        .ok_or("Source interface action unavailable")?;
                    click([
                        (h.rect[0] + h.rect[2] * 0.5).round() as i32,
                        (h.rect[1] + h.rect[3] * 0.5).round() as i32,
                    ])?;
                    if a[1].as_str() == Some("world_ready_double") {
                        click([
                            (h.rect[0] + h.rect[2] * 0.5).round() as i32,
                            (h.rect[1] + h.rect[3] * 0.5).round() as i32,
                        ])?;
                    }
                }
                "key" => {
                    let k = match a[1].as_str().unwrap_or("") {
                        "F5" => Keycode::F5,
                        "F2" => Keycode::F2,
                        "F6" => Keycode::F6,
                        "F7" => Keycode::F7,
                        "F8" => Keycode::F8,
                        "F9" => Keycode::F9,
                        "H" => Keycode::H,
                        "M" => Keycode::M,
                        "R" => Keycode::R,
                        "L" => Keycode::L,
                        "U" => Keycode::U,
                        "N" => Keycode::N,
                        "Enter" => Keycode::Return,
                        "S" => Keycode::S,
                        "Space" => Keycode::Space,
                        "Esc" => Keycode::Escape,
                        "Tab" => Keycode::Tab,
                        "Q" => Keycode::Q,
                        "F10" => Keycode::F10,
                        "Delete" => Keycode::Delete,
                        "Right" => Keycode::Right,
                        "Left" => Keycode::Left,
                        _ => return Err("Unknown diagnostic key".into()),
                    };
                    self.key(k)?;
                }
                "focus" => {
                    let ui = controller.ok_or("No camera for diagnostic drag")?;
                    let b = &state.mission.as_ref().ok_or("No current battle")?.battle;
                    let unit = &b.units[b
                        .index(a[1].as_str().ok_or("Missing focus squad")?)
                        .ok_or("Unknown focus squad")?];
                    let mut center = [unit.x - 16., unit.y - 16.];
                    if let Some(target) = a[2].as_str() {
                        let t = &b.units[b.index(target).ok_or("Unknown camera target")?];
                        center = [(unit.x + t.x) * 0.5 - 16., (unit.y + t.y) * 0.5 - 16.];
                    } else if a[2].is_array() {
                        center = [
                            (center[0] + a[2][0].as_f64().ok_or("Invalid camera cell")?) * 0.5,
                            (center[1] + a[2][1].as_f64().ok_or("Invalid camera cell")?) * 0.5,
                        ];
                    }
                    let p = ui
                        .camera
                        .screen(scene.projection.project(center[0], center[1]));
                    let (dx, dy) = (
                        (ui.camera.width / 2) as i32 - p[0].round() as i32,
                        (ui.camera.height / 2) as i32 - p[1].round() as i32,
                    );
                    if dx.abs() + dy.abs() > crate::input_events::slop(5) {
                        // A FallingItem can own the viewport center while the
                        // source shot's bonuses scatter. Start the same ordinary
                        // SDL drag on clear map instead of picking up that item.
                        let [x, y] = ui.diagnostic_drag_start(scene, state)?;
                        self.mouse(true, x, y)?;
                        events.push_event(Event::MouseMotion {
                            timestamp: 0,
                            window_id: id,
                            which: 0,
                            mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                            x: x + dx,
                            y: y + dy,
                            xrel: dx,
                            yrel: dy,
                        })?;
                        events.push_event(Event::MouseButtonUp {
                            timestamp: 0,
                            window_id: id,
                            which: 0,
                            mouse_btn: MouseButton::Left,
                            clicks: 1,
                            x: x + dx,
                            y: y + dy,
                        })?;
                    }
                }
                "nav" => {
                    let camera = controller.map_or(base_camera, |u| &u.camera);
                    let i = a[1].as_u64().ok_or("Missing nav index")? as usize;
                    if let Some(ui) = controller
                        && let Some(v) = ui.source_view(scene, state)
                    {
                        if i == 1 {
                            self.key(Keycode::Tab)?;
                            continue;
                        }
                        if state
                            .mission
                            .as_ref()
                            .is_some_and(|m| m.battle.result.is_some())
                            && i == 0
                        {
                            self.key(Keycode::Return)?;
                            continue;
                        }
                        let action = match i {
                            0 => SourceAction::Primary,
                            2 => SourceAction::Quest(0),
                            3 => SourceAction::Close,
                            _ => return Err("Unknown tactical navigation index".into()),
                        };
                        let h = v
                            .hits
                            .iter()
                            .find(|h| h.action == action)
                            .ok_or("Source tactical navigation unavailable")?;
                        click([
                            (h.rect[0] + h.rect[2] / 2.).round() as i32,
                            (h.rect[1] + h.rect[3] / 2.).round() as i32,
                        ])?;
                        continue;
                    }
                    let r = warzone_app_client::hud::navigation(scene, camera);
                    let r = r.get(i).ok_or("Unknown navigation action")?;
                    click([r[0] + r[2] / 2, r[1] + r[3] / 2])?;
                }
                "claim" => {
                    if let Some(ui) = controller
                        && let Some(v) = ui.source_view(scene, state).filter(|v| v.modal)
                    {
                        let h = v
                            .hits
                            .iter()
                            .find(|h| h.action == SourceAction::Confirm)
                            .or_else(|| v.hits.iter().find(|h| h.action == SourceAction::Dismiss));
                        if let Some(h) = h {
                            click([
                                (h.rect[0] + h.rect[2] / 2.).round() as i32,
                                (h.rect[1] + h.rect[3] / 2.).round() as i32,
                            ])?;
                            continue;
                        }
                    }
                    let camera = controller.map_or(base_camera, |u| &u.camera);
                    if controller.is_none()
                        && base_ui.kind == Some(crate::ui::Kind::Missions)
                        && warzone_app_client::interface_campaign::available(scene)
                    {
                        // Preserve old diagnostic "claim" scripts with the actual
                        // two-step source flow: choose a marker, then Start.
                        if !base_ui.campaign_briefing() {
                            self.key(Keycode::Return)?;
                        }
                        let completed = scene
                            .combat
                            .as_ref()
                            .and_then(|c| c.campaign().nth(base_ui.index))
                            .is_some_and(|m| {
                                state
                                    .systems
                                    .as_ref()
                                    .is_some_and(|p| p.flag(&format!("Mission-{}", m.mission_id)))
                            });
                        if !completed {
                            self.key(Keycode::Return)?;
                        }
                    } else {
                        let r = modal_layout(camera).claim;
                        click([r.x() + 20, r.y() + 15])?;
                    }
                }
                "place" | "move" | "attack" | "move_confirm" | "attack_confirm" => {
                    let ui = controller.ok_or("Battle script action outside mission")?;
                    let b = &state
                        .mission
                        .as_ref()
                        .ok_or("Missing script mission")?
                        .battle;
                    let project = |x: f64, y: f64| {
                        let p = ui.camera.screen(scene.projection.project(x, y));
                        [(p[0] + 1e-9).floor() as i32, (p[1] + 1e-9).floor() as i32]
                    };
                    let pick_point = |uid: &str| -> Result<[i32; 2], String> {
                        ui.diagnostic_pick_point(scene,state,uid)?.ok_or_else(||"Transient bonus occludes diagnostic input; wait before admitting the step".into())
                    };
                    if a[0] != "place" {
                        let u = b
                            .index(a[1].as_str().ok_or("Missing selected squad")?)
                            .ok_or("Missing script squad")?;
                        let u = &b.units[u];
                        click(pick_point(&u.uid)?)?;
                    }
                    if a[0] == "attack" || a[0] == "attack_confirm" {
                        let u = b
                            .index(a[2].as_str().ok_or("Missing target")?)
                            .ok_or("Missing script target")?;
                        let u = &b.units[u];
                        click(pick_point(&u.uid)?)?;
                        if a[0] == "attack_confirm" {
                            click(pick_point(&u.uid)?)?;
                        }
                    } else {
                        let p = if a[0] == "place" { &a[1] } else { &a[2] };
                        click(project(
                            p[0].as_f64().ok_or("Missing cell x")?,
                            p[1].as_f64().ok_or("Missing cell y")?,
                        ))?;
                        if a[0] == "move_confirm" {
                            click(project(p[0].as_f64().unwrap(), p[1].as_f64().unwrap()))?;
                        }
                    }
                }
                _ => return Err("Unknown mission script operation".into()),
            }
        }
        Ok(())
    }
}
