//! Desktop controls for the native mission model. No base actions leak through.
use crate::render::{Art, Hud, PanelView, modal_layout};
use sdl2::{
    event::Event,
    keyboard::Keycode,
    mouse::MouseButton,
    rect::{Point, Rect},
    render::Canvas,
    video::Window,
};
use warzone_app_client::interface::{Action as SourceAction, View as SourceView};
use warzone_app_client::interface_battle::has_goals;
use warzone_app_client::{
    Camera, Scene, battle_selection::Ring, mission::Command, production::State,
};
struct CardGesture {
    index: usize,
    start: [i32; 2],
    point: [i32; 2],
    scroll: f64,
    mode: u8, // pending, horizontal list pan, or vertical deployment
    touch_started: Option<std::time::Instant>,
}
impl CardGesture {
    fn inspecting(&self) -> bool {
        self.mode == 0
            && self
                .touch_started
                .is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(450))
    }
    fn update(&mut self, point: [i32; 2], list_top: f64) {
        // Once the tooltip has opened, do not convert the same long press
        // into a drag or a placement when the player's finger slips.
        if self.inspecting() {
            return;
        }
        self.point = point;
        let (dx, dy) = (point[0] - self.start[0], point[1] - self.start[1]);
        if dx.abs() + dy.abs() <= crate::input_events::slop(8) {
            return;
        }
        // A sideways start may scroll the cards, but leaving the troop strip
        // transfers that same captured gesture to deployment. The first few
        // pixels of hand movement must not permanently lock it to scrolling.
        if (point[1] as f64) < list_top {
            self.mode = 2;
        } else if self.mode == 0 {
            self.mode = if dx.abs() > 2 * dy.abs() { 1 } else { 2 };
        }
    }
}
struct ScriptCamera {
    request: warzone_app_client::battle_camera::Request,
    from: [f64; 2],
    started: std::time::Instant,
    pvp: bool,
}
impl ScriptCamera {
    fn target(&self, projection: &warzone_app_client::Projection, camera: &Camera) -> [f64; 2] {
        if self.pvp {
            let p = projection.project(self.request.point[0] as f64, self.request.point[1] as f64);
            [
                p[0],
                p[1] - (camera.height as f64 * 0.5 - 50. * warzone_app_client::hud::scale(camera))
                    / camera.zoom,
            ]
        } else {
            self.request.target(projection, camera)
        }
    }
}
/// Unlike a scripted camera request, this local cue never locks input or
/// changes the selected unit. Use the playback clock, even for queued turns.
struct DeathPan {
    start: f64,
    from: [f64; 2],
    to: [f64; 2],
}
impl DeathPan {
    const SECONDS: f64 = 0.35;

    fn plan(
        camera: &Camera,
        projection: &warzone_app_client::Projection,
        before: &[warzone_app_client::battle::Unit],
        events: &[warzone_app_client::battle::VisualEvent],
        playback: &warzone_app_client::battle_motion::Playback,
    ) -> Option<Self> {
        // A single volley can kill a whole group. Show the first off-screen
        // casualty only, with no second jump for simultaneous deaths.
        let (at, to) = events
            .iter()
            .filter_map(|event| {
                let warzone_app_client::battle::VisualEvent::Death { uid } = event else {
                    return None;
                };
                // Queued::Death clears ownership in the new battle.
                if !before
                    .iter()
                    .any(|u| u.own && u.kind == "unit" && u.uid == *uid)
                {
                    return None;
                }
                let (at, [x, y]) = playback.death_at(uid)?;
                let to = projection.project(x, y);
                let [sx, sy] = camera.screen(to);
                (!(0. ..=f64::from(camera.width)).contains(&sx)
                    || !(0. ..=f64::from(camera.height)).contains(&sy))
                .then_some((at, to))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        Some(Self {
            start: (at - Self::SECONDS).max(0.),
            from: [camera.x, camera.y],
            to,
        })
    }
    fn advance(&self, camera: &mut Camera, elapsed: f64) -> bool {
        let t = ((elapsed - self.start) / Self::SECONDS).clamp(0., 1.);
        let blend = t * t * (3. - 2. * t);
        camera.x = self.from[0] + (self.to[0] - self.from[0]) * blend;
        camera.y = self.from[1] + (self.to[1] - self.from[1]) * blend;
        t >= 1.
    }
}
pub struct Ui {
    pub now: i64,
    rewards: warzone_app_client::reward_effects::Playback,
    reward_clock: std::time::Instant,
    story_motion: warzone_app_client::interface_story::Playback,
    camera_serial: u64,
    camera_motion: Option<ScriptCamera>,
    death_pan: Option<DeathPan>,
    pub camera: Camera,
    pub view: Scene,
    landing_highlights: Vec<[f64; 4]>,
    health_numbers: crate::render::HealthNumbers,
    landing_started: Option<std::time::Instant>,
    rendered_battle: Option<(String, Vec<warzone_app_client::battle::Unit>)>,
    input: crate::Input,
    selection: warzone_app_client::battle_selection::Selection,
    // Preserve the pre-turn world position through movement, death and selection reset.
    confirmed_target: Option<(Ring, std::time::Instant)>,
    guard_view: Option<warzone_app_client::battle::Battle>,
    revision: u64,
    battle_action_revision: u64,
    unit_index: usize,
    objectives: bool,
    surrender: bool,
    show_wounded_health: bool,
    truce_confirm: bool,
    pause_confirm: bool,
    pressed: Option<u8>,
    source_pressed: Option<SourceAction>,
    source_pointer: [f64; 2],
    mouse_hover: bool,
    press_feedback: warzone_app_client::interface::PressFeedback,
    card_gesture: Option<CardGesture>,
    click_placement: Option<(u32, [i32; 2])>,
    placement_drag: Option<(String, [i32; 2], [i32; 2])>,
    pending_reposition: Option<(String, [i32; 2])>,
    reset_deployment: bool,
    scouting: bool,
    confirm_change: bool,
    landing_effects: std::collections::BTreeMap<String, std::time::Instant>,
    card_return: Option<(u32, [i32; 2], [i32; 2], std::time::Instant)>,
    focus_step: Option<usize>,
    focus_at: f64,
    list_scroll: f64,
    crate_opened: bool,
    result_scroll: [f64; 3],
    result_drag: Option<(usize, i32, f64)>,
    result_velocity: [f64; 3],
    result_clock: std::time::Instant,
    result_sample: Option<(i32, std::time::Instant)>,
    list_drag: Option<(i32, f64)>,
    pub notice: Option<String>,
    energy_confirm: bool,
    energy_refill: bool,
    sound_cursor: usize,
    playback: Option<(
        warzone_app_client::battle_motion::Playback,
        std::time::Instant,
    )>,
}
fn landing_color(raid: bool, seconds: f64) -> sdl2::pixels::Color {
    use sdl2::pixels::Color;
    // BcZonesView draws expansion strips directly, bypassing startBlink.
    if raid {
        return Color::RGBA(0, 255, 0, 128);
    }
    // ZonesView.startBlink uses Back.easeIn with a 0.7s yoyo tween.
    let t = 1. - (seconds.rem_euclid(1.4) / 0.7 - 1.).abs();
    let ease = t * t * (2.70158 * t - 1.70158);
    Color::RGBA(0, 255, 0, ((0.5 - 0.4 * ease) * 255.).round() as u8)
}

#[test]
fn deployment_color_is_independent_of_targeting_style() {
    use sdl2::pixels::Color;
    for t in [0., 0.28, 0.7, 1.12, 1.4] {
        assert_eq!(landing_color(true, t), Color::RGBA(0, 255, 0, 128));
    }
    let campaign = |t| landing_color(false, t);
    assert_eq!(campaign(0.), Color::RGBA(0, 255, 0, 128));
    assert_eq!(campaign(0.), campaign(1.4));
    assert_eq!(campaign(0.28).a, 138);
    assert_eq!(campaign(0.28), campaign(1.12));
    assert!(campaign(0.7).a.abs_diff(26) <= 1);
}

fn fit_landing(camera: &mut Camera, scene: &Scene, state: &State) {
    // Source SceneBattle positions the landing area; it does not shrink it until
    // every cell fits. Keep the early preview rule only for legacy asset packs.
    if warzone_app_client::interface_battle::available(scene) {
        return;
    }
    let Some(s) = &state.mission else {
        return;
    };
    let width = camera.width;
    let height = camera.height;
    if s.battle.phase == "placement"
        && let Some(zone) = scene
            .combat
            .as_ref()
            .and_then(|c| c.missions.get(&s.battle.mission))
            .and_then(|m| m.zones.iter().find(|z| z.kind == 2))
    {
        let x = zone.x as f64 - 0.5;
        let y = zone.y as f64 - 0.5;
        let w = zone.w as f64;
        let h = zone.h as f64;
        let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        let bounds = |cam: &Camera| {
            let p = corners.map(|p| cam.screen(scene.projection.project(p[0], p[1])));
            [
                p.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
                p.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min),
                p.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max),
                p.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max),
            ]
        };
        let top = warzone_app_client::hud::height(scene, camera) as f64 + 20.;
        let bottom = height as f64 - 158.;
        let b = bounds(camera);
        let fit = ((width as f64 - 32.) / (b[2] - b[0]))
            .min((bottom - top) / (b[3] - b[1]))
            .min(1.);
        let density = warzone_app_client::browser::zoom_factor();
        camera.zoom = (camera.zoom * fit).clamp(0.12 * density, 2. * density);
        let b = bounds(camera);
        let dx = if b[0] < 16. {
            16. - b[0]
        } else if b[2] > width as f64 - 16. {
            width as f64 - 16. - b[2]
        } else {
            0.
        };
        let dy = if b[1] < top {
            top - b[1]
        } else if b[3] > bottom {
            bottom - b[3]
        } else {
            0.
        };
        camera.pan(dx, dy);
    }
}
fn reposition_cell(
    scene: &Scene,
    b: &warzone_app_client::battle::Battle,
    camera: &Camera,
    uid: &str,
    start: [i32; 2],
    point: [i32; 2],
) -> Option<[i32; 2]> {
    let u = &b.units[b.index(uid)?];
    let a = camera.world(start.map(|p| p as f64));
    let z = camera.world(point.map(|p| p as f64));
    let a = scene.projection.inverse(a[0], a[1]);
    let z = scene.projection.inverse(z[0], z[1]);
    // An existing world unit keeps its grab offset. The roster-card
    // descent offset belongs only to CHUDBattle.putSoldier, not this drag.
    let offset = f64::from(warzone_app_client::battle::OFFSET);
    Some([
        (u.x - offset + z[0] - a[0] + 0.5).floor() as i32,
        (u.y - offset + z[1] - a[1] + 0.5).floor() as i32,
    ])
}
/// Live battles and spectators pick and draw the same animated poses.
pub(super) struct BattleFrame<'a> {
    pub map: &'a Scene,
    pub camera: &'a Camera,
    pub motion: Option<(&'a warzone_app_client::battle_motion::Playback, f64)>,
    pub inspection_time: Option<f64>,
}
impl BattleFrame<'_> {
    // Selection resolves forecast masks against the original HP bars, so move
    // complete panels to the map layer only after the forecast is assembled.
    // Keep retained_unit_health on the controls to suppress fallback gauges.
    pub fn take_health_layer(controls: &mut SourceView) -> Option<SourceView> {
        if !controls.retained_unit_health {
            return None;
        }
        let draws: Vec<_> = controls
            .draws
            .extract_if(.., |d| {
                d.node
                    .parents
                    .iter()
                    .any(|p| p.starts_with("source_unit_uid_"))
            })
            .collect();
        (!draws.is_empty()).then(|| SourceView {
            draws,
            health_tooltip: controls.health_tooltip.take(),
            ..Default::default()
        })
    }

    pub fn pick(
        &self,
        screen: [f64; 2],
        accept: impl Fn(&warzone_app_client::Entity) -> bool,
    ) -> Option<usize> {
        self.map
            .pick_battle_filtered_positions(self.camera, screen, accept, |e| {
                self.motion
                    .and_then(|(p, t)| p.sample(&e.uid, t))
                    .map_or([e.x, e.y], |p| [p.x, p.y])
            })
    }

    pub fn health(
        &self,
        v: &mut SourceView,
        scene: &Scene,
        b: &warzone_app_client::battle::Battle,
        selected: Option<&str>,
        dragged: Option<&str>,
        show_wounded_health: bool,
    ) {
        v.retained_unit_health = true;
        let motion = self.motion;
        let ghosts = motion.map_or(&[][..], |(p, _)| p.ghosts.as_slice());
        let source_selection = scene.combat.as_ref().is_some_and(|c| c.selection.is_some());
        for entity in self.map.entities.iter().chain(ghosts).filter(|e| {
            dragged != Some(e.uid.as_str())
                && (matches!(e.kind.as_str(), "unit" | "building")
                    || source_selection && e.kind == "decor")
        }) {
            let hit = motion.is_some_and(|(p, t)| {
                p.hits
                    .iter()
                    .any(|h| h.target == entity.uid && h.start <= t && t < h.attack_end)
            });
            let pose = motion.and_then(|(p, t)| p.sample(&entity.uid, t));
            let selected = selected == Some(entity.uid.as_str())
                && (self.inspection_time.is_some()
                    || (!hit && !pose.as_ref().is_some_and(|p| p.pose == "attack")));
            if pose.as_ref().is_some_and(|p| p.hidden()) {
                continue;
            }
            let (x, y, hp) = pose.as_ref().map_or(
                (
                    entity.x,
                    entity.y,
                    entity.archived["hp"].as_f64().unwrap_or(0.),
                ),
                |p| (p.x, p.y, p.hp),
            );
            let max = entity.archived["hp_max"].as_f64().unwrap_or(1.);
            let wounded = show_wounded_health && hp > 0. && hp < max;
            if !hit && !selected && !wounded {
                continue;
            }
            let position = self.camera.screen(scene.projection.project(x, y));
            let health_start = v.draws.len();
            if selected && source_selection {
                if let Some(u) = b.index(&entity.uid).map(|i| &b.units[i]) {
                    if let Some(seconds) = self.inspection_time {
                        warzone_app_client::battle_selection::inspect(
                            v,
                            scene,
                            self.camera,
                            u,
                            [x, y],
                            seconds,
                        );
                    }
                    warzone_app_client::interface_unit_health::full_for_battle(
                        v,
                        scene,
                        self.camera,
                        position,
                        u,
                        hp,
                        b,
                    );
                }
            } else {
                let position = if matches!(entity.kind.as_str(), "building" | "decor") {
                    let scale = warzone_app_client::interface_unit_health::scale(self.camera);
                    let margin = warzone_app_client::world_markers::margin(entity.type_id);
                    [
                        position[0] + margin[0] * scale,
                        position[1] + margin[1] * self.camera.zoom,
                    ]
                } else {
                    position
                };
                warzone_app_client::interface_unit_health::bar_at(
                    v,
                    scene,
                    self.camera,
                    [position[0], position[1] - 20. * self.camera.zoom],
                    hp,
                    max,
                    entity.kind != "unit",
                );
            }
            for d in &mut v.draws[health_start..] {
                if self.inspection_time.is_some() && selected && d.node.id == "health_txt" {
                    d.node.text = (hp.round() as i32).to_string();
                }
                d.node
                    .parents
                    .push(format!("source_unit_uid_{}", entity.uid));
            }
        }
    }
}

// A brief local confirmation, independent of simulation and network latency.
fn target_scale(elapsed: f64) -> Option<f64> {
    let t = elapsed / 0.15;
    (t < 1.).then_some(1. - t * t)
}

impl Ui {
    fn dragged_squad(&self) -> Option<(&str, [i32; 2], [i32; 2])> {
        let (uid, start, point) = self.placement_drag.as_ref()?;
        ((point[0] - start[0]).abs() + (point[1] - start[1]).abs() > crate::input_events::slop(6))
            .then_some((uid.as_str(), *start, *point))
    }

    fn battle_action_revision(state: &State) -> u64 {
        let Some(session) = &state.mission else {
            return 0;
        };
        state
            .actions
            .iter()
            .rev()
            .find(|a| {
                a.uid == session.id
                    && matches!(
                        a.kind.as_str(),
                        "mission_action" | "mission_win" | "mission_defeat"
                    )
            })
            .map_or(0, |a| a.sequence)
    }
    pub fn reward_hud_values(
        &self,
        scene: &Scene,
        state: &State,
        wall: i64,
    ) -> warzone_app_client::hud::Values {
        let mut values = self.rewards.hud_values(scene, state, wall);
        values.pressed = self
            .press_feedback
            .active(self.source_pressed, self.source_pointer);
        values
    }

    pub fn show_energy_refill(&mut self, scene: &Scene, state: &State) -> bool {
        if warzone_app_client::interface_energy::available(scene)
            && state.energy(scene, self.now) < state.max_energy(scene)
        {
            self.energy_refill = true;
            self.notice = None;
            self.input.drag = None;
            true
        } else {
            false
        }
    }
    pub fn update_clock(&mut self, scene: &Scene, state: &State, now: i64) {
        self.now = now;
        if self.energy_refill && state.energy(scene, now) >= state.max_energy(scene) {
            self.energy_confirm = false;
            self.energy_refill = false;
            self.source_pressed = None;
        }
    }
    pub fn pvp_timeout_due(&self, state: &State, now: i64) -> bool {
        self.notice.is_none()
            && !state.mission_paused()
            && state
                .mission
                .as_ref()
                .is_some_and(|s| s.battle.result.is_none())
            && warzone_app_client::interface_mission_resume::remaining(state, now) == Some(0)
    }

    // A recovery snapshot rebuilds the controller. Keep only the undismissed
    // error that triggered it, and only while the same battle is still active.
    pub fn take_recovery_notice(
        &mut self,
        previous: &State,
        recovered: &State,
        reason: &str,
    ) -> Option<String> {
        let old = previous.mission.as_ref()?;
        let new = recovered.mission.as_ref()?;
        if old.id != new.id
            || old.opened != new.opened
            || old.battle.phase != new.battle.phase
            || new.battle.result.is_some()
            || recovered.mission_paused()
        {
            return None;
        }
        self.notice.take_if(|shown| shown == reason)
    }

    pub fn recover_energy_refill(
        &mut self,
        scene: &Scene,
        previous: &State,
        recovered: &mut State,
        now: i64,
    ) -> Result<bool, String> {
        let same_battle = previous
            .mission
            .as_ref()
            .zip(recovered.mission.as_ref())
            .is_some_and(|(old, next)| {
                old.id == next.id
                    && old.battle.mission == next.battle.mission
                    && next.battle.phase == "battle"
                    && next.battle.result.is_none()
            });
        if !same_battle || previous.mission_paused() || recovered.mission_paused() {
            return Ok(false);
        }
        self.save_camera(recovered);
        self.sync(scene, recovered)?;
        self.cancel_pointer();
        self.notice = None;
        self.update_clock(scene, recovered, now);
        self.show_energy_refill(scene, recovered);
        Ok(true)
    }
    pub fn take_reward_sounds(&mut self) -> Vec<&'static str> {
        self.rewards.take_sounds()
    }
    pub fn take_sounds(&mut self) -> Vec<warzone_app_client::battle_motion::SoundCue> {
        let Some((playback, clock)) = &mut self.playback else {
            return vec![];
        };
        let elapsed = clock.elapsed().as_secs_f64();
        let result = playback
            .sounds
            .iter()
            .filter(|s| s.at <= elapsed)
            .cloned()
            .collect::<Vec<_>>();
        playback.sounds.retain(|s| s.at > elapsed);
        self.sound_cursor += result.len();
        result
    }
    pub fn finish_unit_action(&mut self, state: &State, command: &Command) {
        if let Command::Attack(_, uid) | Command::AttackAll(uid) | Command::AttackFrom(_, uid, _) =
            command
            && self.selection.target.as_ref() == Some(uid)
            && warzone_app_client::browser::new_battle_markers()
            && let Some((_, units)) = &self.rendered_battle
            && let Some((index, target)) = units
                .iter()
                .enumerate()
                .find(|(_, u)| &u.uid == uid && u.player_target())
        {
            let mut ring = Ring::target_world(&self.view.projection, target);
            ring.converts = self.selection.converts_target(index);
            self.confirmed_target = Some((ring, std::time::Instant::now()));
        }
        if state
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.maneuvering().is_some())
        {
            self.select_maneuver(state);
            return;
        }
        if warzone_app_client::browser::pvp_deselect_unit()
            && matches!(
                command,
                Command::Move(..)
                    | Command::Attack(..)
                    | Command::AttackFrom(..)
                    | Command::AttackAll(..)
            )
            && state
                .mission
                .as_ref()
                .is_some_and(|session| session.battle.mission == warzone_app_client::online::RAID)
        {
            self.input.selected = None;
            self.selection = Default::default();
        }
    }

    pub fn selected_type(&self) -> Option<u32> {
        self.input
            .selected
            .and_then(|i| self.view.entities.get(i))
            .filter(|e| e.kind == "unit" && e.archived["enemy"] != true)
            .map(|e| e.type_id)
    }
    fn frame(&self) -> BattleFrame<'_> {
        BattleFrame {
            map: &self.view,
            camera: &self.camera,
            motion: self
                .playback
                .as_ref()
                .map(|(p, t)| (p, t.elapsed().as_secs_f64())),
            inspection_time: None,
        }
    }

    fn pick_current(
        &self,
        screen: [f64; 2],
        accept: impl Fn(&warzone_app_client::Entity) -> bool,
    ) -> Option<usize> {
        self.frame().pick(screen, accept)
    }
    // Prefer a troop in front of the building when their hit areas overlap.
    fn pick_target(
        &self,
        b: &warzone_app_client::battle::Battle,
        screen: [f64; 2],
    ) -> Option<usize> {
        let pick = |own_only: bool| {
            self.pick_current(screen, |e| {
                b.index(&e.uid).is_some_and(|i| {
                    let u = &b.units[i];
                    u.hp > 0
                        && !u.damaged
                        && !u.passable_decor()
                        && (!own_only || u.own && u.kind == "unit")
                })
            })
        };
        let picked = pick(false)?;
        if self.view.entities[picked].kind != "unit" {
            return pick(true).or(Some(picked));
        }
        Some(picked)
    }
    pub fn motion_report(&self) -> Option<serde_json::Value> {
        self.playback
            .as_ref()
            .map(|(p, t)| p.snapshot(t.elapsed().as_secs_f64()))
    }
    pub fn script_pointer_blocked(&self, scene: &Scene, state: &State) -> bool {
        (self.camera_motion.is_some()
            || state
                .mission
                .as_ref()
                .and_then(|m| m.battle.camera_request.as_ref())
                .is_some_and(|r| r.serial > self.camera_serial))
            && warzone_app_client::story::current(scene, state).is_none()
    }
    fn diagnostic_pick_point(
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
    pub fn script_bonus_obstructs(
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
    pub fn script_visuals_pending(&self) -> bool {
        self.motion_active() || self.camera_motion.is_some()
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
    pub fn story_input_ready(&self, scene: &Scene, state: &State) -> bool {
        !(self.motion_active() && warzone_app_client::story::current(scene, state).is_some())
            && self
                .story_motion
                .input_ready(self.reward_clock.elapsed().as_secs_f64())
    }
    fn guard_view(_scene: &Scene, _state: &State) -> Option<warzone_app_client::battle::Battle> {
        #[cfg(not(target_os = "emscripten"))]
        {
            _state
                .mission
                .as_ref()?
                .battle
                .puzzle_selection_view(_scene.combat.as_deref()?)
        }
        #[cfg(target_os = "emscripten")]
        {
            None
        }
    }
    pub fn new(scene: &Scene, state: &State, width: u32, height: u32) -> Result<Self, String> {
        let s = state.mission.as_ref().ok_or("Missing native mission")?;
        let mut camera = Camera {
            x: s.camera[0],
            y: s.camera[1],
            zoom: s.camera[2] * warzone_app_client::browser::zoom_factor(),
            width,
            height,
        };
        let prepared = scene
            .combat
            .as_ref()
            .and_then(|c| c.views.get(&s.battle.mission));
        if warzone_app_client::interface_battle::available(scene)
            && s.battle.mission != warzone_app_client::online::RAID
            && s.battle.tutorial.is_none()
            && s.battle.phase == "placement"
            && state
                .actions
                .last()
                .is_some_and(|a| a.kind == "mission_open")
            && prepared.is_some_and(|v| v.camera == s.camera)
            && let Some(zone) = scene
                .combat
                .as_ref()
                .and_then(|c| c.missions.get(&s.battle.mission))
                .and_then(|m| m.zones.iter().find(|z| z.kind == 2))
        {
            // SceneBattle.init -> scrollToPlaceX:y:onCenter: (0x6584d):
            // first descent area's x+w/2, y-4; phone SP scale .5 and
            // vertical anchor screenHeight/5. Source Draw.coord2Screen2
            // uses the same projection as our scene. ARM at 960x640 has
            // world root (176,-231)*2, equivalent to (128,782,1) here.
            let focus = scene
                .projection
                .project((zone.x + zone.w / 2) as f64, (zone.y - 4) as f64);
            camera.zoom = warzone_app_client::hud::scale(&camera) * 0.5;
            camera.x = focus[0].trunc();
            camera.y = focus[1].trunc() + height as f64 * 0.3 / camera.zoom;
        }
        if s.battle.tutorial.is_some() && s.camera_serial == 0 && s.battle.camera_request.is_none()
        {
            // Accepted original5000initial FBO: root(200.4,-1730), SPzoom.6
            // at960x640, giving this source world center. Do not use browser
            // preview camera(748,3302,.8) from the historical prepared assets.
            camera.x = 66.;
            camera.y = 3150.;
            camera.zoom = warzone_app_client::hud::scale(&camera) * 0.6;
        }
        fit_landing(&mut camera, scene, state);
        let mut result = Self {
            now: state.last_action_time,
            rewards: Default::default(),
            reward_clock: std::time::Instant::now(),
            story_motion: Default::default(),
            camera_serial: s.camera_serial,
            camera_motion: None,
            death_pan: None,
            scouting: !s.battle.units.iter().any(|u| u.profile.is_some())
                && warzone_app_client::interface_battle::scout(scene, state, &camera).is_some(),
            confirm_change: false,
            camera,
            view: state.mission_scene(scene)?,
            health_numbers: Default::default(),
            landing_started: None,
            landing_highlights: scene
                .combat
                .as_ref()
                .and_then(|c| c.missions.get(&s.battle.mission))
                .map(|m| m.landing_highlights())
                .unwrap_or_default(),
            rendered_battle: Self::rendered_battle(state),
            input: crate::Input::default(),
            selection: Default::default(),
            confirmed_target: None,
            guard_view: Self::guard_view(scene, state),
            revision: state.revision,
            battle_action_revision: Self::battle_action_revision(state),
            unit_index: 0,
            objectives: false,
            surrender: false,
            show_wounded_health: warzone_app_client::browser::show_wounded_health(),
            truce_confirm: false,
            pause_confirm: false,
            pressed: None,
            playback: None,
            sound_cursor: 0,
            source_pressed: None,
            source_pointer: [0.; 2],
            mouse_hover: false,
            press_feedback: Default::default(),
            card_gesture: None,
            click_placement: None,
            placement_drag: None,
            pending_reposition: None,
            reset_deployment: false,
            landing_effects: Default::default(),
            card_return: None,
            focus_step: s.battle.tutorial.as_ref().map(|t| t.index),
            focus_at: 0.,
            list_scroll: 0.,
            crate_opened: false,
            result_scroll: [0.; 3],
            result_drag: None,
            result_velocity: [0.; 3],
            result_clock: std::time::Instant::now(),
            result_sample: None,
            list_drag: None,
            notice: None,
            energy_confirm: false,
            energy_refill: false,
        };
        result.select_maneuver(state);
        result.rewards.initialize(state.revision);
        result.admit_camera(scene, state);
        Ok(result)
    }
    fn select_maneuver(&mut self, state: &State) {
        if let Some(uid) = state.mission.as_ref().and_then(|m| m.battle.maneuvering()) {
            self.selection.unit = Some(uid.to_owned());
            self.input.selected = self.view.entities.iter().position(|e| e.uid == uid);
        }
    }
    fn motion_active(&self) -> bool {
        self.playback
            .as_ref()
            .is_some_and(|(p, t)| t.elapsed().as_secs_f64() < p.duration)
    }
    pub fn result_presentation_ready(&self) -> bool {
        !self.motion_active()
    }
    fn admit_camera(&mut self, scene: &Scene, state: &State) {
        // The durable trigger may already have queued the next tutorial pan.
        // Present it only after the committed attack/movement has finished.
        if self.motion_active() {
            return;
        }
        let Some(r) = state
            .mission
            .as_ref()
            .and_then(|s| s.battle.camera_request.as_ref())
            .filter(|r| r.serial > self.camera_serial)
        else {
            return;
        };
        self.camera_serial = r.serial;
        self.input.selected = None;
        self.input.drag = None;
        self.camera_motion = Some(ScriptCamera {
            request: r.clone(),
            from: [self.camera.x, self.camera.y],
            started: std::time::Instant::now(),
            pvp: state
                .mission
                .as_ref()
                .is_some_and(|s| s.battle.pvp.is_some()),
        });
        self.advance_camera(scene);
    }
    fn advance_camera(&mut self, scene: &Scene) {
        if let Some(m) = &self.camera_motion {
            self.death_pan = None;
            let to = m.target(&scene.projection, &self.camera);
            let (p, done) = m
                .request
                .pose(m.from, to, m.started.elapsed().as_secs_f64());
            self.camera.x = p[0];
            self.camera.y = p[1];
            if done {
                self.camera_motion = None;
            }
        } else if let Some(pan) = &self.death_pan
            && (!warzone_app_client::browser::death_camera()
                || self.input.drag.is_some()
                || self.playback.as_ref().is_none_or(|(_, clock)| {
                    pan.advance(&mut self.camera, clock.elapsed().as_secs_f64())
                }))
        {
            self.death_pan = None;
        }
    }
    fn rendered_battle(state: &State) -> Option<(String, Vec<warzone_app_client::battle::Unit>)> {
        let session = state.mission.as_ref()?;
        (session.battle.phase == "battle")
            .then(|| (session.id.clone(), session.battle.units.clone()))
    }

    pub fn sync(&mut self, scene: &Scene, state: &State) -> Result<(), String> {
        self.show_wounded_health = warzone_app_client::browser::show_wounded_health();
        if self.click_placement.is_some_and(|(id, _)| {
            state
                .mission
                .as_ref()
                .is_none_or(|s| s.battle.phase != "placement" || s.battle.available(id) == 0)
        }) {
            self.click_placement = None;
        }
        let elapsed = self.result_clock.elapsed().as_secs_f64();
        self.result_clock = std::time::Instant::now();
        if self.result_drag.is_none()
            && state
                .mission
                .as_ref()
                .is_some_and(|m| m.battle.result.is_some())
        {
            let (_, s) = warzone_app_client::interface_result::layout(scene, state, &self.camera);
            for (row, items) in warzone_app_client::interface_result::rows(scene, state)
                .iter()
                .enumerate()
            {
                let max = (items.len() as f64 * 44. + 30. - 238.).max(0.) * s;
                self.result_scroll[row] = warzone_app_client::scroll_motion::coast(
                    self.result_scroll[row],
                    &mut self.result_velocity[row],
                    max,
                    elapsed,
                );
            }
        }
        let step = state
            .mission
            .as_ref()
            .and_then(|m| m.battle.tutorial.as_ref())
            .map(|t| t.index);
        if step != self.focus_step {
            self.focus_step = step;
            self.focus_at = self.reward_clock.elapsed().as_secs_f64();
        }
        // A slow frame can pass the last attack and the end of its animation.
        // Let take_sounds drain those cues once before retiring the playback.
        if self.playback.as_ref().is_some_and(|(p, t)| {
            p.sounds.is_empty() && t.elapsed().as_secs_f64() >= p.visual_duration()
        }) {
            self.playback = None;
        }
        if self.revision == state.revision {
            self.admit_camera(scene, state);
        }
        self.advance_camera(scene);
        if self.revision != state.revision {
            let selected = self
                .input
                .selected
                .and_then(|i| self.view.entities.get(i))
                .map(|e| e.uid.clone());
            let rendered_battle = Self::rendered_battle(state);
            let next = match (&self.rendered_battle, &rendered_battle) {
                (Some((before, units)), Some((after, _))) if before == after => {
                    state.update_mission_scene(scene, &self.view, units)?
                }
                _ => state.mission_scene(scene)?,
            };
            let battle_action_revision = Self::battle_action_revision(state);
            if let Some(c) = scene.combat.as_ref().filter(|c| {
                !c.animations.is_empty() && battle_action_revision != self.battle_action_revision
            }) {
                let session = state.mission.as_ref().unwrap();
                let events = &session.battle.visuals;
                if let Some((playback, clock)) = &mut self.playback {
                    playback.append(&self.view, &next, c, events, clock.elapsed().as_secs_f64());
                } else {
                    let playback = warzone_app_client::battle_motion::Playback::new(
                        &self.view, &next, c, events,
                    );
                    self.sound_cursor = 0;
                    self.playback =
                        (playback.duration > 0.).then_some((playback, std::time::Instant::now()));
                }
                self.death_pan = None;
                if let Some((before_id, before)) = &self.rendered_battle
                    && before_id == &session.id
                    && let Some((playback, _)) = &self.playback
                    && session.battle.tutorial.is_none()
                    && self.camera_motion.is_none()
                    && self.input.drag.is_none()
                    && warzone_app_client::browser::death_camera()
                    && warzone_app_client::story::current(scene, state).is_none()
                {
                    self.death_pan =
                        DeathPan::plan(&self.camera, &scene.projection, before, events, playback);
                }
            }
            self.rendered_battle = rendered_battle;
            self.guard_view = Self::guard_view(scene, state);
            if battle_action_revision != self.battle_action_revision {
                if let Some((playback, clock)) = &mut self.playback {
                    self.health_numbers.add(
                        playback.take_health_changes(),
                        self.reward_clock.elapsed().as_secs_f64() - clock.elapsed().as_secs_f64(),
                    );
                    self.rewards.pvp_drops(
                        &state.mission.as_ref().unwrap().id,
                        battle_action_revision,
                        self.reward_clock.elapsed().as_secs_f64() - clock.elapsed().as_secs_f64(),
                        playback.take_pvp_drops(),
                    );
                }
                self.selection.reconcile(
                    self.guard_view
                        .as_ref()
                        .unwrap_or(&state.mission.as_ref().unwrap().battle),
                );
            } else {
                self.selection.invalidate_grid();
            }
            self.battle_action_revision = battle_action_revision;
            self.view = next;
            self.pending_reposition = None;
            self.input.selected =
                selected.and_then(|uid| self.view.entities.iter().position(|e| e.uid == uid));
            self.revision = state.revision;
            self.select_maneuver(state);
            self.admit_camera(scene, state);
            if let Some(t) = state
                .mission
                .as_ref()
                .and_then(|s| s.battle.tutorial.as_ref())
            {
                self.input.selected = t
                    .selected
                    .as_ref()
                    .and_then(|uid| self.view.entities.iter().position(|e| &e.uid == uid));
            }
        }
        self.rewards
            .update(scene, state, self.reward_clock.elapsed().as_secs_f64());
        self.rewards.prepare_camera(scene, &self.camera);
        self.story_motion.observe(
            scene,
            state,
            !self.motion_active(),
            self.reward_clock.elapsed().as_secs_f64(),
        );
        Ok(())
    }
    pub fn source_view(&self, scene: &Scene, state: &State) -> Option<SourceView> {
        use warzone_app_client::interface_battle::DeploymentPointer;
        let ghost = self
            .card_gesture
            .as_ref()
            .filter(|g| g.mode == 2)
            .and_then(|g| {
                Self::types(scene, state)
                    .get(g.index)
                    .map(|id| DeploymentPointer::Drag(*id, g.point))
            })
            .or_else(|| {
                self.click_placement
                    .map(|(id, p)| DeploymentPointer::Click(id, p))
            });
        let mut v = if self.scouting {
            warzone_app_client::interface_battle::scout(scene, state, &self.camera)?
        } else {
            warzone_app_client::interface_battle::build(
                scene,
                state,
                &self.camera,
                self.list_scroll,
                ghost,
            )?
        };
        if let Some((id, from, to, started)) = &self.card_return {
            let t = started.elapsed().as_secs_f64() / 0.2;
            if t < 1. {
                let t = warzone_app_client::interface_story::ease(t);
                let point = [
                    (from[0] as f64 + (to[0] - from[0]) as f64 * t).round() as i32,
                    (from[1] as f64 + (to[1] - from[1]) as f64 * t).round() as i32,
                ];
                warzone_app_client::interface_battle::return_thumbnail(
                    &mut v,
                    scene,
                    state,
                    &self.camera,
                    *id,
                    point,
                );
            }
        }
        if state
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.tutorial.is_none() && m.battle.result.is_none())
        {
            warzone_app_client::interface_energy::hud(&mut v, scene, &self.camera);
            warzone_app_client::interface_energy::charge_button(
                &mut v,
                scene,
                &self.camera,
                state,
                self.now,
            );
        }
        #[cfg(ok_hud_preview)]
        if !self.scouting {
            warzone_app_client::interface_pvp::crate_meter(
                &mut v,
                scene,
                state,
                &self.camera,
                self.now,
            );
        }
        warzone_app_client::interface_pvp::timer(&mut v, scene, state, &self.camera, self.now);
        let active = self.motion_active();
        // Keep the translucent loot panel on one render path throughout
        // placement. The inverted WebGL cache rounds half-pixel edges in the
        // opposite direction when a click starts a direct-drawn preview.
        if cfg!(target_os = "emscripten")
            && (active
                || self.camera_motion.is_some()
                || self.input.drag.is_some()
                || state
                    .mission
                    .as_ref()
                    .is_some_and(|m| m.battle.pvp.is_some() && m.battle.phase == "placement"))
        {
            v.draw_direct = true;
        }
        if warzone_app_client::interface_unit_health::available(scene) {
            let b = self
                .guard_view
                .as_ref()
                .unwrap_or(&state.mission.as_ref()?.battle);
            let source_selection = scene.combat.as_ref()?.selection.is_some();
            let (target, squad) = if let Some(t) = &b.tutorial {
                (t.enemy.as_ref(), t.selected.as_ref())
            } else {
                (self.selection.target.as_ref(), self.selection.unit.as_ref())
            };
            let selected = if source_selection {
                target.or(squad).map(String::as_str)
            } else {
                self.input
                    .selected
                    .and_then(|i| self.view.entities.get(i))
                    .map(|e| e.uid.as_str())
            };
            self.frame().health(
                &mut v,
                scene,
                b,
                selected,
                self.dragged_squad().map(|(uid, _, _)| uid),
                self.show_wounded_health,
            );
        }
        if !active || state.mission.as_ref()?.battle.tutorial.is_none() {
            let b = self
                .guard_view
                .as_ref()
                .unwrap_or(&state.mission.as_ref()?.battle);
            if let Some(t) = &b.tutorial {
                let mut selection = warzone_app_client::battle_selection::Selection::default();
                selection.unit = t.selected.clone();
                selection.target = t.enemy.clone();
                if let (Some(uid), Some(p)) = (&t.selected, t.route) {
                    selection.route = warzone_app_client::battle_selection::route(
                        b,
                        scene.combat.as_ref()?,
                        uid,
                        p,
                    )
                    .unwrap_or_default();
                }
                warzone_app_client::battle_selection::markers(
                    &mut v,
                    scene,
                    b,
                    &self.camera,
                    &selection,
                    self.reward_clock.elapsed().as_secs_f64(),
                    None,
                );
            } else {
                let preview = self
                    .pending_reposition
                    .as_ref()
                    .map(|(uid, p)| (uid.as_str(), *p));
                if let Some((uid, start, point)) = self.dragged_squad()
                    && let Some(p) = reposition_cell(scene, b, &self.camera, uid, start, point)
                    && let Some(i) = b.index(uid)
                {
                    let valid = b.can_reposition(scene.combat.as_ref()?, uid, p);
                    if valid {
                        warzone_app_client::interface_battle::deployment_model(
                            &mut v,
                            scene,
                            state,
                            &self.camera,
                            b.units[i].id,
                            p,
                        );
                    }
                    warzone_app_client::interface_battle::return_thumbnail(
                        &mut v,
                        scene,
                        state,
                        &self.camera,
                        b.units[i].id,
                        point,
                    );
                }
                if ghost.is_some() || self.dragged_squad().is_some() {
                    // A placement preview is neither a selection nor an inspection.
                    v.retained_battle_selection = true;
                } else {
                    warzone_app_client::battle_selection::markers(
                        &mut v,
                        scene,
                        b,
                        &self.camera,
                        &self.selection,
                        self.reward_clock.elapsed().as_secs_f64(),
                        preview,
                    );
                }
            }
        } else {
            v.retained_battle_selection = scene.combat.as_ref()?.selection.is_some();
        }
        if let Some((ring, start)) = self.confirmed_target
            && let Some(remaining) = target_scale(start.elapsed().as_secs_f64())
        {
            let mut screen_ring = ring;
            screen_ring.center = self.camera.screen(ring.center);
            v.shrinking_target = Some((screen_ring, remaining));
        }
        self.rewards.draw(
            &mut v,
            scene,
            state,
            &self.camera,
            self.reward_clock.elapsed().as_secs_f64(),
        );
        if self.objectives {
            warzone_app_client::interface_battle::goals(&mut v, scene, state, &self.camera);
        }
        use warzone_app_client::interface::decisions::{self, Decision};
        if (self.truce_confirm || self.pause_confirm || self.surrender)
            && (self.pause_confirm
                || decisions::show(
                    &mut v,
                    scene,
                    state,
                    &self.camera,
                    if self.truce_confirm {
                        Decision::EndTruce
                    } else {
                        Decision::Surrender
                    },
                )
                .is_none())
        {
            let text = if self.truce_confirm {
                if state.language_id() == 1 {
                    "Атака завершит перемирие. Начать бой?"
                } else {
                    "Attacking will end your truce. Start battle?"
                }
            } else if self.pause_confirm {
                warzone_app_client::interface::lang(scene, "#pause_battle", "")
            } else {
                match state.language_id() {
                    1 => "Ты действительно хочешь сдаться?",
                    2 => "你确定要投降吗？",
                    _ => "Are you sure you want to surrender?",
                }
            };
            warzone_app_client::interface_windows::message(&mut v, scene, &self.camera, text, true);
        }
        if self.confirm_change {
            let price =
                warzone_app_client::pvp::match_price(state.resources["level"]).unwrap_or_default();
            let text = match state.language_id() {
                1 => format!("Сменить соперника за {price} монет?\nРасстановка сбросится."),
                2 => format!("花费 {price} 金币更换对手？\n当前部署将被重置。"),
                _ => format!("Change opponent for {price} coins?\nYour deployment will reset."),
            };
            warzone_app_client::interface_windows::message(
                &mut v,
                scene,
                &self.camera,
                &text,
                true,
            );
        }
        if self.energy_refill && !self.energy_confirm {
            warzone_app_client::interface_energy::build(
                &mut v,
                scene,
                state,
                &self.camera,
                self.now,
            );
        }
        if self.energy_confirm
            && decisions::show(&mut v, scene, state, &self.camera, Decision::Refill).is_none()
        {
            let price = warzone_app_client::interface_energy::price(scene);
            let prompt = match state.language_id() {
                1 => format!("Заполнить энергию за {price} банкнот?"),
                2 => format!("花费 {price} 钞票补满能量？"),
                _ => format!("Spend {price} banknotes to refill energy?"),
            };
            warzone_app_client::interface_windows::message(
                &mut v,
                scene,
                &self.camera,
                &prompt,
                true,
            );
        }
        if let Some(text) = &self.notice {
            let mut popup = SourceView::default();
            warzone_app_client::interface_windows::message(
                &mut popup,
                scene,
                &self.camera,
                text,
                false,
            );
            v.draws.extend(popup.draws);
            v.hits = popup.hits;
            v.blocks.clear();
            v.modal = true;
        }
        if !self.motion_active() && self.notice.is_none() && !self.energy_refill {
            let puzzle_message = state
                .mission
                .as_ref()
                .and_then(|s| s.battle.puzzle_result.as_deref())
                .and_then(|result| match result {
                    "pass" => Some("Условие задачи выполнено"),
                    "miss" => Some("Условие задачи сорвано"),
                    "draw" => Some("Ничья по истечении срока"),
                    _ => None,
                });
            let guard_result = self
                .guard_view
                .as_ref()
                .and_then(|b| b.result.as_deref())
                .map(|r| {
                    if r == "lose" {
                        "Победа обороны"
                    } else {
                        "Победа атаки"
                    }
                });
            if let Some(message) = puzzle_message.or(guard_result) {
                warzone_app_client::interface_windows::message(
                    &mut v,
                    scene,
                    &self.camera,
                    message,
                    false,
                );
                for hit in &mut v.hits {
                    if hit.action == SourceAction::Dismiss {
                        hit.action = SourceAction::Close;
                    }
                }
                return Some(v);
            }
            warzone_app_client::interface_result::present(
                &mut v,
                scene,
                state,
                &self.camera,
                self.result_scroll,
                self.crate_opened,
                self.reward_clock.elapsed().as_secs_f64(),
            );
            warzone_app_client::interface_story::add(&mut v, scene, state, &self.camera);
            warzone_app_client::interface_story::focus_animated(
                &mut v,
                scene,
                state,
                &self.camera,
                (self.reward_clock.elapsed().as_secs_f64() - self.focus_at).max(0.),
            );
            self.story_motion.apply(
                &mut v,
                &self.camera,
                self.reward_clock.elapsed().as_secs_f64(),
            );
        }
        // CHUDBattle adds its drag UIImage directly to nativeView after the
        // personage dialog already exists. Keep that captured image on top.
        let mut ghosts = Vec::new();
        v.draws.retain(|d| {
            if d.node.id.starts_with("deployment_drag") {
                ghosts.push(d.clone());
                false
            } else {
                true
            }
        });
        v.draws.extend(ghosts);
        let hover = match &self.card_gesture {
            Some(g) if g.inspecting() => Some(g.start.map(f64::from)),
            None if self.mouse_hover => Some(self.source_pointer),
            _ => None,
        };
        if let Some(point) = hover {
            warzone_app_client::interface_battle::hover_card(
                &mut v,
                point,
                scene,
                state,
                &self.camera,
            );
        }
        self.press_feedback
            .highlight(&mut v, self.source_pressed, self.source_pointer);
        Some(v)
    }
    pub fn source_report(&self, scene: &Scene, state: &State) -> Option<serde_json::Value> {
        let v = self.source_view(scene, state)?;
        Some(
            serde_json::json!({"source_geometry":true,"camera":[self.camera.x,self.camera.y,self.camera.zoom],"script_camera_active":self.camera_motion.is_some(),"presentation_pending":self.motion_active(),"script_camera_serial":self.camera_serial,"result":state.mission.as_ref()?.battle.result,"story_key":warzone_app_client::story::current(scene,state).map(|p|p.0),"placement":state.mission.as_ref()?.battle.phase=="placement",
            "deployment_ghost_cell":v.deployment_ghost_cell,
            "deployment_preview_valid":v.deployment_preview.map(|(_,valid)|valid).or_else(||v.deployment_ghost_cell.map(|_|true)),"result_scroll":self.result_scroll,"energy_refill":self.energy_refill,"objectives":self.objectives,"pause_confirm":self.pause_confirm,"surrender":self.surrender,"notice":self.notice,"scroll":self.list_scroll,"scroll_max":v.scroll_max,
            "selected_type":self.unit_type(scene,state),"selection":{"unit":self.selection.unit,"target":self.selection.target,"route":self.selection.route},"source_markers":v.retained_battle_selection,"draws":v.draws.len(),
            "unit_counts":v.draws.iter().filter(|d|d.node.id=="unit_counter").map(|d|d.node.text.clone()).collect::<Vec<_>>(),
            "bindings":v.draws.iter().filter(|d|["header_txt","hint_txt","goal1_txt","goal2_txt","goal3_txt","battlestart_txt","unit_name"].contains(&d.node.id.as_str())).map(|d|serde_json::json!({"id":d.node.id,"text":d.node.text})).collect::<Vec<_>>(),
            "hit_targets":v.hits.iter().map(|h|serde_json::json!({"action":format!("{:?}",h.action),"rect":h.rect})).collect::<Vec<_>>() }),
        )
    }
    fn source_action(&mut self, a: SourceAction, scene: &Scene, state: &State) -> Option<Command> {
        if self.confirm_change {
            self.confirm_change = false;
            return (a == SourceAction::Confirm).then_some(Command::NextOpponent);
        }
        if self.notice.is_some() {
            if matches!(
                a,
                SourceAction::Dismiss
                    | SourceAction::Close
                    | SourceAction::Confirm
                    | SourceAction::Primary
                    | SourceAction::Cancel
            ) {
                self.notice = None;
                self.card_gesture = None;
                self.source_pressed = None;
                self.input.drag = None;
            }
            return None;
        }
        if let SourceAction::FallingPickup(sequence, id, instance) = a {
            self.rewards.pickup(
                sequence,
                id,
                instance,
                self.reward_clock.elapsed().as_secs_f64(),
            );
            return None;
        }
        if warzone_app_client::story::current(scene, state).is_some()
            && state
                .mission
                .as_ref()
                .and_then(|s| s.battle.tutorial_step(scene.combat.as_ref()?))
                .is_none_or(|s| !s.button.is_empty())
        {
            return (a == SourceAction::Confirm).then_some(Self::dialogue_command(state));
        }
        if state
            .mission
            .as_ref()
            .is_some_and(|s| s.battle.result.is_some())
        {
            // The server already credited this receipt when the battle ended.
            if a == SourceAction::Primary
                && !self.crate_opened
                && warzone_app_client::raid_crate::reward(state).is_some()
            {
                self.crate_opened = true;
                return None;
            }
            return matches!(a, SourceAction::Primary | SourceAction::Close)
                .then_some(Command::Return);
        }
        if self.energy_confirm {
            self.energy_confirm = false;
            if a == SourceAction::Confirm
                && self.energy_refill
                && warzone_app_client::interface_energy::can_buy(scene, state, self.now)
            {
                self.energy_refill = false;
                return Some(Command::RefillEnergy);
            }
            return None;
        }
        match a {
            SourceAction::ScoutOpponent => {
                self.cancel_pointer();
                self.click_placement = None;
                self.card_return = None;
                self.input.selected = None;
                self.selection = Default::default();
                self.scouting = true;
                None
            }
            SourceAction::NextOpponent if self.scouting || !cfg!(ok_hud_preview) => {
                if self.scouting
                    && state
                        .mission
                        .as_ref()
                        .is_some_and(|m| m.battle.units.iter().any(|u| u.profile.is_some()))
                {
                    self.confirm_change = true;
                    None
                } else {
                    Some(Command::NextOpponent)
                }
            }
            SourceAction::ScrollDeployment(dir) => {
                let step = warzone_app_client::interface_battle::scroll_step(&self.camera);
                let max = Self::types(scene, state).len().saturating_sub(5) as f64 * step;
                self.list_scroll = match dir {
                    -2 => 0.,
                    2 => max,
                    _ => ((self.list_scroll / step).round() + dir as f64) * step,
                }
                .clamp(0., max);
                None
            }
            SourceAction::Energy => {
                if state.energy(scene, self.now) >= state.max_energy(scene) {
                    self.notice = Some(warzone_app_client::interface_energy::full_message(scene));
                } else if warzone_app_client::interface_energy::available(scene) {
                    self.energy_refill = true;
                    self.input.drag = None;
                    self.card_gesture = None;
                    self.list_drag = None;
                }
                None
            }
            SourceAction::UseEnergyCan(item)
                if self.energy_refill
                    && warzone_app_client::interface_energy::can_use(
                        scene, state, self.now, item,
                    ) =>
            {
                self.energy_refill = false;
                Some(Command::UseEnergyCan(item))
            }
            SourceAction::EnergyBuy => {
                self.energy_confirm = self.energy_refill
                    && warzone_app_client::interface_energy::can_buy(scene, state, self.now);
                None
            }
            SourceAction::EnergyWait => {
                self.energy_refill = false;
                None
            }
            SourceAction::Dismiss => {
                self.notice = None;
                self.truce_confirm = false;
                self.pause_confirm = false;
                self.surrender = false;
                None
            }
            SourceAction::Confirm => {
                if self.truce_confirm {
                    self.truce_confirm = false;
                    return Some(Command::Start);
                }
                if self.pause_confirm {
                    self.pause_confirm = false;
                    Some(Command::Suspend)
                } else if self.surrender {
                    self.surrender = false;
                    Some(Command::Surrender)
                } else {
                    None
                }
            }
            SourceAction::Cancel if self.guard_view.is_some() => {
                self.surrender = true;
                None
            }
            SourceAction::Cancel => {
                if let Some(b) = state
                    .mission
                    .as_ref()
                    .map(|s| &s.battle)
                    .filter(|b| b.pvp_score().is_some_and(|s| s.stars > 0))
                {
                    return b
                        .pvp
                        .as_ref()
                        .is_some_and(|p| p.finish_hint_acknowledged)
                        .then_some(Command::FinishPvp);
                }
                self.surrender = true;
                None
            }
            SourceAction::Close => {
                if self.notice.take().is_some() {
                    return None;
                }
                if self.energy_refill {
                    self.energy_refill = false;
                    return None;
                }
                if self.objectives {
                    self.objectives = false;
                    None
                } else if self.truce_confirm || self.pause_confirm || self.surrender {
                    self.truce_confirm = false;
                    self.pause_confirm = false;
                    self.surrender = false;
                    None
                } else if state.mission.as_ref().unwrap().battle.phase == "placement" {
                    Some(Command::CancelPlacement)
                } else {
                    self.pause_confirm = true;
                    None
                }
            }
            SourceAction::Primary if self.scouting => {
                // GlobalPvpEnemyPreviewPanel.onAttackClick opens placement
                // without a server command or a truce/energy charge.
                self.scouting = false;
                self.cancel_pointer();
                self.input.selected = None;
                self.selection = Default::default();
                None
            }
            SourceAction::Primary => {
                self.card_gesture = None;
                self.list_drag = None;
                self.source_pressed = None;
                let b = &state.mission.as_ref().unwrap().battle;
                if b.phase == "placement" && !b.units.iter().any(|u| u.profile.is_some()) {
                    self.notice = Some(
                        scene
                            .progression
                            .as_ref()
                            .and_then(|c| c.language.get("#battlefield_no_units"))
                            .cloned()
                            .unwrap_or_else(|| "Высади отряды на поле боя".into()),
                    );
                    None
                } else if b.phase == "placement"
                    && b.mission == warzone_app_client::online::RAID
                    && scene
                        .combat
                        .as_ref()
                        .and_then(|c| c.missions.get(&b.mission))
                        .and_then(|m| m.opponent.as_ref())
                        .is_none_or(|o| o.recovery.is_none())
                    && state.truce_until() > self.now
                {
                    self.truce_confirm = true;
                    None
                } else {
                    Some(Self::primary(state))
                }
            }
            SourceAction::Quest(_) if has_goals(state) => {
                self.card_gesture = None;
                self.list_drag = None;
                self.input.drag = None;
                self.objectives = true;
                None
            }
            SourceAction::ResetDeployment => {
                if state.mission.as_ref().is_some_and(|s| {
                    s.battle.phase == "placement"
                        && s.battle.tutorial.is_none()
                        && s.battle.result.is_none()
                }) {
                    self.reset_deployment = true;
                    self.cancel_pointer();
                    self.click_placement = None;
                    self.card_return = None;
                    self.input.selected = None;
                    self.selection = Default::default();
                    self.landing_effects.clear();
                    self.pending_reposition = None;
                }
                None
            }
            SourceAction::Choose(index) => {
                self.unit_index = index;
                None
            }
            _ => None,
        }
    }
    fn primary(state: &State) -> Command {
        let b = &state.mission.as_ref().unwrap().battle;
        if b.result.is_some() {
            Command::Return
        } else if b.phase == "placement" {
            Command::Start
        } else {
            Command::Skip
        }
    }
    fn cycle(&mut self, state: &State) {
        let b = self
            .guard_view
            .as_ref()
            .unwrap_or(&state.mission.as_ref().unwrap().battle);
        if b.phase == "placement" {
            self.unit_index = self.unit_index.wrapping_add(1);
        } else {
            let ids: Vec<_> = self
                .view
                .entities
                .iter()
                .enumerate()
                .filter(|(_, e)| b.units.iter().any(|u| u.uid == e.uid && u.own && u.hp > 0))
                .map(|(i, _)| i)
                .collect();
            if !ids.is_empty() {
                let i = self
                    .input
                    .selected
                    .and_then(|s| ids.iter().position(|i| *i == s))
                    .map_or(0, |i| (i + 1) % ids.len());
                self.input.selected = Some(ids[i]);
                self.selection.unit = Some(self.view.entities[ids[i]].uid.clone());
                self.selection.clear_pending();
                let e = &self.view.entities[ids[i]];
                let p = self.view.projection.project(e.x, e.y);
                self.camera.x = p[0];
                self.camera.y = p[1];
            }
        }
    }
    fn types(scene: &Scene, state: &State) -> Vec<u32> {
        warzone_app_client::interface_battle::types(scene, state)
    }
    fn unit_type(&self, scene: &Scene, state: &State) -> u32 {
        let types = Self::types(scene, state);
        types
            .get(self.unit_index % types.len().max(1))
            .copied()
            .unwrap_or(2001)
    }
    fn hit(&self, scene: &Scene, x: i32, y: i32) -> Option<u8> {
        let p = Point::new(x, y);
        if let Some(i) = warzone_app_client::hud::navigation(scene, &self.camera)
            .iter()
            .position(|r| {
                let [x, y, w, h] = *r;
                Rect::new(x, y, w as u32, h as u32).contains_point(p)
            })
        {
            return Some(i as u8);
        }
        if Rect::new(16, self.camera.height as i32 - 44, 170, 36).contains_point(p) {
            Some(0)
        } else if Rect::new(200, self.camera.height as i32 - 44, 230, 36).contains_point(p) {
            Some(1)
        } else {
            None
        }
    }
    fn dialogue_command(state: &State) -> Command {
        if state
            .mission
            .as_ref()
            .is_some_and(|s| s.battle.pvp.is_some())
        {
            Command::PvpDialogue
        } else if state
            .mission
            .as_ref()
            .is_some_and(|s| s.battle.tutorial.is_some())
        {
            Command::Tutorial(warzone_app_client::battle::TutorialCommand::Okay)
        } else {
            Command::AdvanceDialogue
        }
    }
    fn modal(&self, state: &State) -> bool {
        self.objectives || self.surrender || state.mission.as_ref().unwrap().battle.result.is_some()
    }
    pub fn zoom_while_placing(&mut self, event: &Event, scene: &Scene) -> bool {
        let Event::MouseWheel { mouse_y, .. } = event else {
            return false;
        };
        if self.camera_motion.is_some()
            || self.objectives
            || self.surrender
            || self.input.drag.is_some()
            || self.placement_drag.is_some()
            || self.card_gesture.is_some()
            || self.list_drag.is_some()
            || f64::from(*mouse_y)
                >= warzone_app_client::interface_battle::bottom_top(scene, &self.camera)
        {
            return false;
        }
        self.input
            .event(event.clone(), &mut self.camera, &self.view)
    }
    // A turn in flight or the last attack animation can lock commands
    // while raid drops are still visible. Sweep before moving the camera.
    fn sweep_locked_raid(&mut self, event: &Event, scene: &Scene, state: &State) {
        if matches!(event, Event::MouseMotion { .. })
            && state
                .mission
                .as_ref()
                .is_some_and(|s| s.battle.pvp.is_some() && s.battle.phase == "battle")
        {
            let view = self.source_view(scene, state);
            crate::input_events::sweep_rewards(
                &mut self.rewards,
                scene,
                &self.camera,
                event,
                view.as_ref(),
                self.reward_clock.elapsed().as_secs_f64(),
            );
        }
    }

    pub fn pan_while_waiting(&mut self, event: Event, scene: &Scene, state: &State) {
        self.sweep_locked_raid(&event, scene, state);
        self.interrupt_death_pan(&event);
        if !matches!(event, Event::MouseButtonUp { .. })
            || self.input.drag.is_some_and(|(_, _, moved)| moved)
        {
            self.input.event(event, &mut self.camera, &self.view);
        } else {
            self.input.drag = None;
        }
    }
    fn interrupt_death_pan(&mut self, event: &Event) {
        if matches!(
            event,
            Event::MouseButtonDown { .. }
                | Event::MouseWheel { .. }
                | Event::KeyDown { .. }
                | Event::Window {
                    win_event: sdl2::event::WindowEvent::SizeChanged(_, _),
                    ..
                }
        ) {
            self.death_pan = None;
        }
    }
    pub fn event(
        &mut self,
        event: Event,
        scene: &Scene,
        state: &State,
    ) -> Result<Option<Command>, String> {
        self.press_feedback.observe(&event, self.source_pressed);
        match &event {
            Event::MouseMotion {
                x,
                y,
                which,
                mousestate,
                ..
            } => {
                self.source_pointer = [*x as f64, *y as f64];
                // SDL_TOUCH_MOUSEID and web touch-drag events also send motion.
                self.mouse_hover = !mousestate.left()
                    && *which != u32::MAX
                    && !warzone_app_client::browser::touch_tap();
            }
            Event::MouseButtonDown { x, y, .. } | Event::MouseButtonUp { x, y, .. } => {
                self.source_pointer = [*x as f64, *y as f64];
                self.mouse_hover = false;
            }
            Event::Window {
                win_event:
                    sdl2::event::WindowEvent::Leave
                    | sdl2::event::WindowEvent::FocusLost
                    | sdl2::event::WindowEvent::SizeChanged(_, _),
                ..
            } => self.mouse_hover = false,
            _ => {}
        }

        self.update_clock(scene, state, self.now);
        self.sync(scene, state)?;
        // Legacy packs show the notice in the footer without a modal button.
        if self.notice.is_some() && !warzone_app_client::interface_battle::available(scene) {
            if matches!(
                event,
                Event::KeyDown {
                    keycode: Some(Keycode::Return | Keycode::Escape),
                    repeat: false,
                    ..
                } | Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    ..
                }
            ) {
                self.notice = None;
                self.cancel_pointer();
            }
            return Ok(None);
        }
        self.interrupt_death_pan(&event);
        // The dialogue can still receive the release while a scripted pan owns
        // the map. Drop only the camera gesture before dispatching the dialogue.
        if self.camera_motion.is_some()
            && matches!(
                event,
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    ..
                }
            )
        {
            self.input.drag = None;
        }
        // SceneBattle's _scrollActive suppresses map input during trigger pans;
        // personage text can still own the click above that scene layer.
        if self.camera_motion.is_some()
            && warzone_app_client::story::current(scene, state).is_none()
            && matches!(
                event,
                Event::MouseButtonDown { .. }
                    | Event::MouseButtonUp { .. }
                    | Event::MouseMotion { .. }
                    | Event::MouseWheel { .. }
            )
        {
            if matches!(
                event,
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    ..
                }
            ) {
                self.cancel_pointer();
            }
            return Ok(None);
        }
        // Preserve the queued animation. Map pan/zoom stays responsive, but
        // another action must wait instead of teleporting every actor to its
        // durable final position (and dropping enemy fire cues).
        if self.motion_active()
            && state.mission.as_ref().is_some_and(|m| {
                m.battle.tutorial.is_some()
                    || m.battle.result.is_some()
                    || warzone_app_client::story::current(scene, state).is_some()
            })
        {
            self.sweep_locked_raid(&event, scene, state);
            self.input.event(event, &mut self.camera, &self.view);
            return Ok(None);
        }
        if matches!(
            event,
            Event::Window {
                win_event: sdl2::event::WindowEvent::SizeChanged(_, _),
                ..
            }
        ) {
            self.card_gesture = None;
            self.source_pressed = None;
            self.list_drag = None;
            self.input.event(event, &mut self.camera, &self.view);
            fit_landing(&mut self.camera, scene, state);
            return Ok(None);
        }
        let b = &state.mission.as_ref().unwrap().battle;
        if b.phase == "placement"
            && b.tutorial.is_none()
            && let Some((uid, start, point)) = &mut self.placement_drag
        {
            match event {
                Event::MouseMotion { x, y, .. } => {
                    *point = [x, y];
                    return Ok(None);
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    let uid = uid.clone();
                    let moved =
                        (x - start[0]).abs() + (y - start[1]).abs() > crate::input_events::slop(6);
                    let p = reposition_cell(scene, b, &self.camera, &uid, *start, [x, y]);
                    self.placement_drag = None;
                    self.input.drag = None;
                    let Some(i) = b.index(&uid) else {
                        return Ok(None);
                    };
                    let unit = &b.units[i];
                    let offset = warzone_app_client::battle::OFFSET;
                    self.input.selected = self.view.entities.iter().position(|e| e.uid == uid);
                    if moved
                        && self.source_view(scene, state).is_some_and(|v| {
                            v.deployment_slots.iter().any(|(id, rect)| {
                                *id == unit.id
                                    && warzone_app_client::interface::contains(
                                        *rect,
                                        [f64::from(x), f64::from(y)],
                                    )
                            })
                        })
                    {
                        if let Some(i) = self.input.selected.take() {
                            self.view.entities.remove(i);
                        }
                        self.landing_effects.remove(&uid);
                        self.selection.unit = None;
                        return Ok(Some(Command::Unplace(uid)));
                    }
                    if moved
                        && let Some(p) = p.filter(|p| *p != unit.cell().map(|c| c - offset))
                        && b.can_reposition(scene.combat.as_ref().unwrap(), &uid, p)
                    {
                        if let Some(i) = self.input.selected {
                            [self.view.entities[i].x, self.view.entities[i].y] = p.map(f64::from);
                        }
                        self.pending_reposition = Some((uid.clone(), p));
                        return Ok(Some(Command::Reposition(uid, p)));
                    }
                    if let Some(i) = self.input.selected {
                        self.view.entities[i].x = unit.x - f64::from(offset);
                        self.view.entities[i].y = unit.y - f64::from(offset);
                    }
                    return Ok(None);
                }
                _ => {}
            }
        }
        let source = self.source_view(scene, state);
        if let Some(v) = source.as_ref().filter(|v| v.modal) {
            if self.notice.is_none()
                && !self.energy_refill
                && warzone_app_client::story::current(scene, state).is_some()
            {
                if !self.story_input_ready(scene, state) {
                    return Ok(None);
                }
                let button_message = warzone_app_client::story::current(scene, state)
                    .is_some_and(|p| p.0 == "#pvp_end_game_short_info");
                match event {
                    Event::KeyDown {
                        keycode: Some(Keycode::Return | Keycode::Space),
                        repeat: false,
                        ..
                    } => return Ok(Some(Self::dialogue_command(state))),
                    Event::MouseButtonDown {
                        mouse_btn: MouseButton::Left,
                        x,
                        y,
                        ..
                    } => {
                        self.source_pressed = if button_message {
                            v.hit(x, y)
                        } else {
                            Some(SourceAction::Confirm)
                        }
                    }
                    Event::MouseButtonUp {
                        mouse_btn: MouseButton::Left,
                        x,
                        y,
                        ..
                    } => {
                        return Ok(self
                            .source_pressed
                            .take()
                            .filter(|a| !button_message || Some(*a) == v.hit(x, y))
                            .map(|_| Self::dialogue_command(state)));
                    }
                    _ => {}
                }
                return Ok(None);
            }
            if self.notice.is_none()
                && state
                    .mission
                    .as_ref()
                    .is_some_and(|s| s.battle.result.is_some())
            {
                if let Event::KeyDown {
                    keycode: Some(Keycode::Return | Keycode::Escape),
                    repeat: false,
                    ..
                } = event
                {
                    let action = if matches!(
                        event,
                        Event::KeyDown {
                            keycode: Some(Keycode::Return),
                            ..
                        }
                    ) {
                        SourceAction::Primary
                    } else {
                        SourceAction::Close
                    };
                    return Ok(self.source_action(action, scene, state));
                }
                let rows = warzone_app_client::interface_result::rows(scene, state);
                let ([x, y], scale) =
                    warzone_app_client::interface_result::layout(scene, state, &self.camera);
                let left = x + 92.;
                let top = y + 125.;
                let row_at = |x: i32, y: i32| {
                    let row = ((y as f64 / scale - top) / 49.).floor() as i32;
                    ((0..3).contains(&row)
                        && x as f64 / scale >= left
                        && x as f64 / scale < left + 238.)
                        .then_some(row as usize)
                };
                match &event {
                    Event::MouseButtonDown {
                        mouse_btn: MouseButton::Left,
                        x,
                        y,
                        ..
                    } => {
                        if let Some(row) = row_at(*x, *y) {
                            self.result_drag = Some((row, *x, self.result_scroll[row]));
                            self.result_sample = Some((*x, std::time::Instant::now()));
                            self.result_velocity[row] = 0.;
                            self.source_pressed = None;
                            return Ok(None);
                        }
                    }
                    Event::MouseMotion { x, .. } => {
                        if let Some((row, start, scroll)) = self.result_drag {
                            let max = (rows[row].len() as f64 * 44. + 30. - 238.).max(0.) * scale;
                            self.result_scroll[row] = warzone_app_client::scroll_motion::rubber(
                                scroll + (start - *x) as f64,
                                max,
                                238. * scale,
                            );
                            if let Some((old, at)) = self.result_sample {
                                self.result_velocity[row] = ((old - *x) as f64
                                    / at.elapsed().as_secs_f64().max(0.001))
                                .clamp(-2000. * scale, 2000. * scale);
                            }
                            self.result_sample = Some((*x, std::time::Instant::now()));
                            return Ok(None);
                        }
                    }
                    Event::MouseButtonUp {
                        mouse_btn: MouseButton::Left,
                        ..
                    } if self.result_drag.take().is_some() => {
                        self.result_sample = None;
                        return Ok(None);
                    }
                    _ => {}
                }
                if let Event::MouseWheel { y, mouse_y, .. } = event {
                    let scale = warzone_app_client::hud::scale(&self.camera);
                    let row = ((mouse_y as f64 / scale - top) / 49.).floor() as i32;
                    if (0..3).contains(&row) {
                        self.result_scroll[row as usize] =
                            (self.result_scroll[row as usize] - y as f64 * 60.).clamp(
                                0.,
                                (rows[row as usize].len() as f64 * 44. + 30. - 238.).max(0.)
                                    * scale,
                            );
                    }
                    return Ok(None);
                }
            }
            match event {
                Event::KeyDown {
                    keycode: Some(Keycode::Escape | Keycode::Return),
                    repeat: false,
                    ..
                } => {
                    if matches!(
                        event,
                        Event::KeyDown {
                            keycode: Some(Keycode::Return),
                            ..
                        }
                    ) && (self.truce_confirm
                        || self.confirm_change
                        || self.pause_confirm
                        || self.surrender
                        || self.energy_confirm)
                    {
                        return Ok(self.source_action(SourceAction::Confirm, scene, state));
                    }
                    if self.energy_confirm {
                        self.energy_confirm = false;
                        return Ok(None);
                    }
                    self.notice = None;
                    self.energy_refill = false;
                    self.objectives = false;
                    self.confirm_change = false;
                    self.truce_confirm = false;
                    self.pause_confirm = false;
                    self.surrender = false;
                }
                Event::KeyDown {
                    keycode: Some(Keycode::Q),
                    repeat: false,
                    ..
                } if self.objectives && self.notice.is_none() => {
                    self.objectives = false;
                }
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    self.source_pressed = v.hit(x, y);
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    let down = self.source_pressed.take();
                    if let Some(action) = down.filter(|_| down == v.hit(x, y)) {
                        return Ok(self.source_action(action, scene, state));
                    }
                }
                Event::Window { .. } => {
                    self.input.event(event, &mut self.camera, &self.view);
                }
                _ => {}
            }
            return Ok(None);
        }
        if b.phase == "battle"
            && crate::input_events::sweep_rewards(
                &mut self.rewards,
                scene,
                &self.camera,
                &event,
                source.as_ref(),
                self.reward_clock.elapsed().as_secs_f64(),
            )
            && b.tutorial.is_some()
        {
            // A tutorial normally treats every release as a board command.
            self.source_pressed = None;
        }
        if let Some(t) = b.tutorial.as_ref() {
            use warzone_app_client::battle::TutorialCommand as T;
            if let Event::KeyDown {
                keycode: Some(Keycode::Return),
                repeat: false,
                ..
            } = event
            {
                return Ok(if b.tutorial_id(scene.combat.as_ref().unwrap()) == 9 {
                    Some(Command::Tutorial(T::Leave))
                } else if b.phase == "placement" {
                    Some(Command::Start)
                } else {
                    None
                });
            }
            if matches!(event, Event::KeyDown { .. } | Event::MouseWheel { .. }) {
                return Ok(None);
            }
            if b.phase == "battle" {
                match event {
                    Event::MouseButtonDown {
                        mouse_btn: MouseButton::Left,
                        ..
                    } => self.source_pressed = Some(SourceAction::Confirm),
                    Event::MouseButtonUp {
                        mouse_btn: MouseButton::Left,
                        x,
                        y,
                        ..
                    } => {
                        if self.source_pressed.take().is_none() {
                            return Ok(None);
                        }
                        if let Some(SourceAction::FallingPickup(sequence, id, instance)) =
                            self.source_view(scene, state).and_then(|v| v.hit(x, y))
                        {
                            self.rewards.pickup(
                                sequence,
                                id,
                                instance,
                                self.reward_clock.elapsed().as_secs_f64(),
                            );
                            return Ok(None);
                        }
                        let c = scene.combat.as_ref().unwrap();
                        if b.tutorial_id(c) == 9 {
                            return Ok(self
                                .source_view(scene, state)
                                .and_then(|v| v.hit(x, y))
                                .filter(|a| *a == SourceAction::Close)
                                .map(|_| Command::Tutorial(T::Leave)));
                        }
                        let picked = self
                            .pick_current([x as f64, y as f64], |e| {
                                b.index(&e.uid)
                                    .is_some_and(|i| b.units[i].hp > 0 && !b.units[i].damaged)
                            })
                            .and_then(|i| b.index(&self.view.entities[i].uid))
                            .filter(|i| b.units[*i].hp > 0 && !b.units[*i].damaged);
                        if let Some(i) = picked {
                            let u = &b.units[i];
                            if u.own {
                                return Ok(Some(Command::Tutorial(T::Select(u.uid.clone()))));
                            }
                            if u.enemy {
                                return Ok(Some(if t.enemy.as_ref() == Some(&u.uid) {
                                    Command::Attack(
                                        t.selected.clone().ok_or("Сначала выбери отряд")?,
                                        u.uid.clone(),
                                    )
                                } else {
                                    Command::Tutorial(T::Enemy(u.uid.clone()))
                                }));
                            }
                        }
                        let w = self.camera.world([x as f64, y as f64]);
                        let p = self.view.projection.inverse(w[0], w[1]);
                        let p = [(p[0] + 1e-9).floor() as i32, (p[1] + 1e-9).floor() as i32];
                        return Ok(Some(if t.route == Some(p) {
                            Command::Move(t.selected.clone().ok_or("Сначала выбери отряд")?, p)
                        } else {
                            Command::Tutorial(T::Route(p))
                        }));
                    }
                    Event::Window { .. } => {
                        self.input.event(event, &mut self.camera, &self.view);
                    }
                    _ => {}
                }
                return Ok(None);
            }
        }
        if let Event::KeyDown {
            keycode: Some(k),
            repeat: false,
            ..
        } = event
        {
            if b.result.is_some() {
                return Ok([Keycode::Return, Keycode::Escape]
                    .contains(&k)
                    .then_some(Command::Return));
            }
            if self.surrender {
                if k == Keycode::Escape {
                    self.surrender = false;
                    return Ok(None);
                }
                if k == Keycode::Return {
                    self.surrender = false;
                    return Ok(Some(Command::Surrender));
                }
                return Ok(None);
            }
            if k == Keycode::Q {
                if !has_goals(state) {
                    return Ok(None);
                }
                self.card_gesture = None;
                self.click_placement = None;
                self.list_drag = None;
                self.input.drag = None;
                self.objectives = !self.objectives;
                return Ok(None);
            }
            if self.objectives {
                if k == Keycode::Escape {
                    self.objectives = false;
                }
                return Ok(None);
            }
            match k {
                Keycode::Return if b.phase == "placement" => {
                    return Ok(if warzone_app_client::interface_battle::available(scene) {
                        self.source_action(SourceAction::Primary, scene, state)
                    } else {
                        Some(Self::primary(state))
                    });
                }
                #[cfg(not(target_os = "emscripten"))]
                Keycode::F8 => return b.lab_puzzle_move(scene.combat.as_ref().unwrap()),
                #[cfg(not(target_os = "emscripten"))]
                Keycode::F9 => return b.lab_puzzle_solution(scene.combat.as_ref().unwrap()),
                Keycode::Space | Keycode::S => {
                    return Ok((b.phase == "battle").then_some(Command::Skip));
                }
                Keycode::F10 => {
                    if b.phase == "battle" {
                        self.surrender = true;
                    }
                    return Ok(None);
                }
                Keycode::Tab => {
                    self.cycle(state);
                    return Ok(None);
                }
                Keycode::Delete => {
                    return Ok(if b.phase == "placement" {
                        self.input
                            .selected
                            .and_then(|i| self.view.entities.get(i))
                            .filter(|e| {
                                b.index(&e.uid)
                                    .is_some_and(|i| b.units[i].profile.is_some())
                            })
                            .map(|e| Command::Unplace(e.uid.clone()))
                    } else {
                        None
                    });
                }
                Keycode::Escape => {
                    let picking = self.click_placement.take().is_some();
                    if self.card_gesture.take().is_some()
                        || self.list_drag.take().is_some()
                        || picking
                    {
                        return Ok(None);
                    }
                    self.input.selected = None;
                    self.selection = Default::default();
                    return Ok((b.phase == "placement").then_some(Command::CancelPlacement));
                }
                _ => {}
            }
        }
        if self.modal(state) {
            let l = modal_layout(&self.camera);
            match event {
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    self.pressed = if l.close.contains_point(Point::new(x, y)) {
                        Some(10)
                    } else if l.claim.contains_point(Point::new(x, y)) {
                        Some(11)
                    } else {
                        None
                    };
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    let pressed = self.pressed.take();
                    let hit = if l.close.contains_point(Point::new(x, y)) {
                        Some(10)
                    } else if l.claim.contains_point(Point::new(x, y)) {
                        Some(11)
                    } else {
                        None
                    };
                    if pressed.is_some() && pressed == hit {
                        if b.result.is_some() {
                            return Ok(Some(Command::Return));
                        }
                        if self.surrender && hit == Some(11) {
                            self.surrender = false;
                            return Ok(Some(Command::Surrender));
                        }
                        self.surrender = false;
                        self.objectives = false;
                    }
                }
                Event::Window { .. } => {
                    self.input.event(event, &mut self.camera, &self.view);
                }
                _ => {}
            }
            return Ok(None);
        }
        if b.phase == "placement" {
            if let Some(v) = self.source_view(scene, state) {
                match &event {
                    Event::MouseWheel { y, mouse_y, .. }
                        if *mouse_y as f64
                            >= warzone_app_client::interface_battle::bottom_top(
                                scene,
                                &self.camera,
                            ) =>
                    {
                        self.list_scroll = (self.list_scroll
                            - *y as f64
                                * warzone_app_client::interface_battle::scroll_step(&self.camera))
                        .clamp(0., v.scroll_max);
                        return Ok(None);
                    }
                    Event::MouseButtonDown {
                        mouse_btn: MouseButton::Left,
                        x,
                        y,
                        which,
                        ..
                    } => {
                        self.source_pressed = v.hit(*x, *y);
                        if let Some(SourceAction::Choose(index)) = self.source_pressed {
                            self.card_return = None;
                            self.unit_index = index;
                            self.card_gesture = Some(CardGesture {
                                index,
                                start: [*x, *y],
                                point: [*x, *y],
                                scroll: self.list_scroll,
                                mode: 0,
                                touch_started: (cfg!(ok_hud_preview)
                                    && b.tutorial.is_none()
                                    && (*which == u32::MAX
                                        || warzone_app_client::browser::touch_tap()))
                                .then(std::time::Instant::now),
                            });
                        } else if v.blocks(*x, *y) && self.source_pressed.is_none() {
                            self.list_drag = Some((*x, self.list_scroll));
                        }
                        if !matches!(self.source_pressed, Some(SourceAction::Choose(_)))
                            && (self.source_pressed.is_some()
                                || warzone_app_client::hud::blocks_point(
                                    scene,
                                    &self.camera,
                                    *x,
                                    *y,
                                ))
                        {
                            self.click_placement = None;
                        }
                        if v.blocks(*x, *y)
                            || self.source_pressed.is_some()
                            || warzone_app_client::hud::blocks_point(scene, &self.camera, *x, *y)
                        {
                            self.input.drag = None;
                            return Ok(None);
                        }
                        // Touch screens often produce no motion before the tap.
                        // Preview at finger-down and still commit only on release.
                        if let Some((_, point)) = &mut self.click_placement {
                            *point = [*x, *y];
                        }
                        let cell = warzone_app_client::interface_battle::placement_cell(
                            scene,
                            &self.camera,
                            [*x as f64, *y as f64],
                        )
                        .map(|p| p + warzone_app_client::battle::OFFSET);
                        // Only the occupied cell grabs a squad. Its larger
                        // inspection hit area can still start a map drag.
                        if !self.scouting
                            && self.click_placement.is_none()
                            && b.tutorial.is_none()
                            && let Some(unit) = b.units.iter().find(|u| {
                                u.own && u.profile.is_some() && u.hp > 0 && u.cell() == cell
                            })
                        {
                            let uid = unit.uid.clone();
                            self.input.selected =
                                self.view.entities.iter().position(|e| e.uid == uid);
                            self.selection.clear_pending();
                            self.selection.unit = Some(uid.clone());
                            self.placement_drag = Some((uid, [*x, *y], [*x, *y]));
                            self.input.drag = None;
                            return Ok(None);
                        }
                    }
                    Event::MouseMotion { x, y, .. } => {
                        if let Some((_, point)) = &mut self.click_placement {
                            *point = [*x, *y];
                        }
                        if let Some(g) = &mut self.card_gesture {
                            let old_mode = g.mode;
                            g.update(
                                [*x, *y],
                                warzone_app_client::interface_battle::bottom_top(
                                    scene,
                                    &self.camera,
                                ),
                            );
                            let dx = *x - g.start[0];
                            if g.mode == 1 {
                                self.list_scroll = (g.scroll - dx as f64).clamp(0., v.scroll_max);
                            } else if old_mode == 1 && g.mode == 2 {
                                self.list_scroll = g.scroll;
                            }
                            if g.mode == 2 {
                                self.click_placement = None;
                            }
                            return Ok(None);
                        }
                        if let Some((x0, scroll)) = self.list_drag {
                            self.list_scroll = (scroll + (x0 - *x) as f64).clamp(0., v.scroll_max);
                            return Ok(None);
                        }
                    }
                    Event::MouseButtonUp {
                        mouse_btn: MouseButton::Left,
                        x,
                        y,
                        ..
                    } => {
                        let list_drag = self.list_drag.take();
                        if let Some(mut g) = self.card_gesture.take() {
                            // A fast release can arrive without a final motion
                            // event. Its coordinates are still the drop point.
                            let old_mode = g.mode;
                            g.update(
                                [*x, *y],
                                warzone_app_client::interface_battle::bottom_top(
                                    scene,
                                    &self.camera,
                                ),
                            );
                            if old_mode == 1 && g.mode == 2 {
                                self.list_scroll = g.scroll;
                            }
                            self.source_pressed = None;
                            self.input.drag = None;
                            if g.inspecting() {
                                self.press_feedback.clear();
                                return Ok(None);
                            }
                            if g.mode == 0
                                && v.hit(*x, *y) == Some(SourceAction::Choose(g.index))
                                && let Some(&id) = Self::types(scene, state).get(g.index)
                            {
                                self.click_placement = Some((id, [*x, *y]));
                                self.input.selected = None;
                                self.selection = Default::default();
                                return Ok(None);
                            }
                            if g.mode == 2 {
                                self.click_placement = None;
                            }
                            // CHUDBattle.onButtonSoldierDragFinish owns the
                            // captured gesture even over another HUD button.
                            // putSoldier validates the offset cell, not the
                            // finger's overlap with the goals/resource icons.
                            if g.mode == 2
                                && *x >= 0
                                && *y >= 0
                                && *x < self.camera.width as i32
                                && *y < self.camera.height as i32
                            {
                                let id = Self::types(scene, state)[g.index];
                                let cell = warzone_app_client::interface_battle::drop_cell(
                                    scene,
                                    &self.camera,
                                    [*x, *y],
                                );
                                if b.placement_cell(scene.combat.as_ref().unwrap(), cell, id)
                                    .is_none()
                                {
                                    let to = v
                                        .hits
                                        .iter()
                                        .find(|h| h.action == SourceAction::Choose(g.index))
                                        .map_or(g.start, |h| {
                                            [
                                                (h.rect[0] + h.rect[2] * 0.5).round() as i32,
                                                (h.rect[1] + h.rect[3] * 0.5).round() as i32,
                                            ]
                                        });
                                    self.card_return =
                                        Some((id, [*x, *y], to, std::time::Instant::now()));
                                    return Ok(None);
                                }
                                return Ok(Some(Command::Place(cell, id)));
                            }
                            return Ok(None);
                        }
                        if let Some(down) = self.source_pressed.take() {
                            self.input.drag = None;
                            return Ok(if Some(down) == v.hit(*x, *y) {
                                self.source_action(down, scene, state)
                            } else {
                                None
                            });
                        }
                        if v.blocks(*x, *y)
                            || warzone_app_client::hud::blocks_point(scene, &self.camera, *x, *y)
                        {
                            if list_drag.is_none_or(|(start, _)| {
                                (*x - start).abs() <= crate::input_events::slop(5)
                            }) {
                                self.click_placement = None;
                            }
                            self.input.drag = None;
                            return Ok(None);
                        }
                    }
                    _ => {}
                }
            }
        } else if let Some(v) = self.source_view(scene, state) {
            match &event {
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } if v.hit(*x, *y).is_some() => {
                    self.source_pressed = v.hit(*x, *y);
                    self.input.drag = None;
                    return Ok(None);
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } if self.source_pressed.is_some() => {
                    let down = self.source_pressed.take().unwrap();
                    self.input.drag = None;
                    return Ok(if Some(down) == v.hit(*x, *y) {
                        self.source_action(down, scene, state)
                    } else {
                        None
                    });
                }
                Event::MouseButtonDown { x, y, .. } | Event::MouseButtonUp { x, y, .. }
                    if v.blocks(*x, *y) =>
                {
                    self.input.drag = None;
                    return Ok(None);
                }
                _ => {}
            }
        }
        if let Event::MouseButtonDown { x, y, .. } | Event::MouseButtonUp { x, y, .. } = &event
            && self
                .source_view(scene, state)
                .is_some_and(|v| v.blocks(*x, *y))
        {
            self.input.drag = None;
            return Ok(None);
        }
        match &event {
            Event::MouseButtonDown {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                let source_placement = warzone_app_client::interface_battle::available(scene);
                self.pressed = if source_placement {
                    None
                } else {
                    self.hit(scene, *x, *y)
                };
                if self.pressed.is_some()
                    || warzone_app_client::hud::blocks_point(scene, &self.camera, *x, *y)
                    || !warzone_app_client::interface_battle::available(scene)
                        && *y >= self.camera.height as i32 - 138
                {
                    self.input.drag = None;
                    return Ok(None);
                }
            }
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                if let Some(button) = self.pressed.take() {
                    self.input.drag = None;
                    if self.hit(scene, *x, *y) != Some(button) {
                        return Ok(None);
                    }
                    return Ok(match button {
                        0 => Some(Self::primary(state)),
                        1 => {
                            self.cycle(state);
                            None
                        }
                        2 => {
                            self.objectives = has_goals(state);
                            None
                        }
                        _ => {
                            if b.phase == "placement" {
                                Some(Command::CancelPlacement)
                            } else {
                                self.surrender = true;
                                None
                            }
                        }
                    });
                }
                let Some((start_x, start_y, moved)) = self.input.drag.take() else {
                    return Ok(None);
                };
                if !moved
                    && (x - start_x).abs() + (y - start_y).abs() > crate::input_events::slop(5)
                {
                    self.camera.pan((x - start_x) as f64, (y - start_y) as f64);
                    self.input.pans += 1;
                    return Ok(None);
                }
                if moved
                    || warzone_app_client::hud::blocks_point(scene, &self.camera, *x, *y)
                    || !warzone_app_client::interface_battle::available(scene)
                        && *y >= self.camera.height as i32 - 138
                {
                    return Ok(None);
                }
                let screen = [*x as f64, *y as f64];
                if b.phase == "placement"
                    && let Some((id, point)) = &mut self.click_placement
                {
                    let id = *id;
                    *point = [*x, *y];
                    let cell = warzone_app_client::interface_battle::placement_cell(
                        scene,
                        &self.camera,
                        screen,
                    );
                    if b.placement_cell(scene.combat.as_ref().unwrap(), cell, id)
                        .is_some()
                    {
                        return Ok(Some(Command::Place(cell, id)));
                    }
                    self.click_placement = None;
                    return Ok(None);
                }
                let b = self.guard_view.as_ref().unwrap_or(b);
                let picked = self.pick_target(b, screen);
                if b.phase == "battle"
                    && scene.combat.as_ref().is_some_and(|c| c.selection.is_some())
                {
                    let world = self.camera.world([*x as f64, *y as f64]);
                    let p = self.view.projection.inverse(world[0], world[1]);
                    let intent = self.selection.click(
                        b,
                        scene.combat.as_ref().unwrap(),
                        picked.map(|i| self.view.entities[i].uid.as_str()),
                        [(p[0] + 1e-9).floor() as i32, (p[1] + 1e-9).floor() as i32],
                    );
                    self.input.selected = self
                        .selection
                        .unit
                        .as_ref()
                        .and_then(|uid| self.view.entities.iter().position(|e| &e.uid == uid));
                    use warzone_app_client::battle_selection::Intent;
                    return Ok(match intent {
                        Intent::None => None,
                        Intent::Move(uid, p) => Some(Command::Move(uid, p)),
                        Intent::Attack(uid, t) => Some(Command::Attack(uid, t)),
                        Intent::AttackAll(t) => Some(Command::AttackAll(t)),
                        Intent::AttackFrom(uid, t, p) => Some(Command::AttackFrom(uid, t, p)),
                    });
                }
                if let Some(i) = picked {
                    let e = &self.view.entities[i];
                    if b.units.iter().any(|u| u.uid == e.uid && u.own && u.hp > 0) {
                        self.input.selected = Some(i);
                        return Ok(None);
                    }
                }
                let world = self.camera.world([*x as f64, *y as f64]);
                let p = self.view.projection.inverse(world[0], world[1]);
                let cell = [(p[0] + 1e-9).floor() as i32, (p[1] + 1e-9).floor() as i32];
                if b.phase == "placement" {
                    self.input.selected = picked;
                    self.selection.clear_pending();
                    self.selection.unit = None;
                    if let Some(i) = picked.and_then(|i| b.index(&self.view.entities[i].uid)) {
                        let unit = &b.units[i];
                        if unit.own {
                            self.selection.unit = Some(unit.uid.clone());
                        } else {
                            self.selection.target = Some(unit.uid.clone());
                        }
                    }
                    if !warzone_app_client::interface_battle::available(scene) && picked.is_none() {
                        return Ok(Some(Command::Place(cell, self.unit_type(scene, state))));
                    }
                    return Ok(None); // Placement comes only from a captured troop-card drag.
                }
                let Some(selected) = self
                    .input
                    .selected
                    .and_then(|i| self.view.entities.get(i))
                    .map(|e| e.uid.clone())
                else {
                    return Ok(None);
                };
                return Ok(Some(if let Some(target) = picked {
                    Command::Attack(selected, self.view.entities[target].uid.clone())
                } else {
                    Command::Move(selected, cell)
                }));
            }
            _ => {}
        }
        self.input.event(event, &mut self.camera, &self.view);
        Ok(None)
    }
    fn panel(&self, scene: &Scene, state: &State) -> Option<PanelView> {
        if warzone_app_client::interface_battle::available(scene) {
            return None;
        }
        let s = state.mission.as_ref().unwrap();
        let b = &s.battle;
        let c = scene.combat.as_ref().unwrap();
        let m = &c.missions[&b.mission];
        let (title, rows, primary, ready) = if let Some(result) = &b.result {
            let lost = b
                .units
                .iter()
                .filter(|u| u.profile.is_some() && u.hp <= 0)
                .count();
            let live = b
                .units
                .iter()
                .filter(|u| u.profile.is_some() && u.hp > 0)
                .count();
            let reward = state
                .actions
                .iter()
                .rev()
                .find(|a| a.uid == s.id && (a.kind == "mission_win" || a.kind == "mission_defeat"))
                .map(|a| {
                    a.gains
                        .iter()
                        .map(|(k, n)| {
                            format!("+{n} {}", warzone_app_client::production::resource_name(k))
                        })
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .unwrap_or_default();
            (
                if result == "win" {
                    "Победа"
                } else {
                    "Поражение"
                }
                .into(),
                vec![
                    m.title.clone(),
                    format!("Вернулось отрядов: {live} · Потеряно: {lost}"),
                    if reward.is_empty() {
                        "Наград нет. Повторы пройденной миссии не выдают первую награду снова."
                            .into()
                    } else {
                        reward
                    },
                ],
                "На базу · Enter".into(),
                true,
            )
        } else if self.surrender {
            (
                "Сдаться?".into(),
                vec![
                    "Все высаженные отряды будут потеряны. Это действие сохранится сразу.".into(),
                    "Esc — продолжить бой".into(),
                ],
                "Сдаться · Enter".into(),
                true,
            )
        } else if self.objectives {
            let rows = b
                .triggers
                .iter()
                .filter_map(|t| {
                    t.actions
                        .iter()
                        .find(|a| a["name"] == "Complete_Objective")
                        .map(|a| {
                            let key = a["data"]["lang"].as_str().unwrap_or(&t.name);
                            let text = scene
                                .progression
                                .as_ref()
                                .and_then(|p| p.language.get(key))
                                .map(String::as_str)
                                .unwrap_or(key);
                            format!(
                                "{} {text}",
                                if t.done.iter().all(|x| *x) {
                                    "✓"
                                } else {
                                    "•"
                                }
                            )
                        })
                })
                .collect();
            (m.title.clone(), rows, String::new(), false)
        } else {
            return None;
        };
        Some(PanelView {
            section: "Миссия".into(),
            title,
            rows,
            awards: String::new(),
            primary_label: primary,
            index: 1,
            total: 1,
            ready,
        })
    }
    pub fn draw(
        &mut self,
        art: &mut Art,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        state: &State,
        wall: i64,
        seconds: f64,
        message: &str,
    ) -> Result<usize, String> {
        // The frame loop already synchronized the camera, story and rewards
        // before draining sounds. Only playback can end as those cues drain.
        if self.revision != state.revision
            || self
                .playback
                .as_ref()
                .is_some_and(|(p, t)| t.elapsed().as_secs_f64() >= p.visual_duration())
        {
            self.sync(scene, state)?;
        }
        self.landing_effects
            .retain(|_, t| t.elapsed() < crate::render::LANDING_TIME);
        let motion = self
            .playback
            .as_ref()
            .map(|(p, t)| (p, t.elapsed().as_secs_f64()));
        let s = state.mission.as_ref().unwrap();
        let b = &s.battle;
        let c = scene.combat.as_ref().unwrap();
        let m = &c.missions[&b.mission];
        let id = self.unit_type(scene, state);
        let detail = if b.phase == "placement" {
            format!(
                "{}: {} · Доступно {} · Tab: другой тип · Delete: убрать выбранный",
                m.title,
                scene.item_name(id, &c.defs[&id].alias),
                b.available(id)
            )
        } else {
            self.input
                .selected
                .and_then(|i| self.view.entities.get(i))
                .and_then(|e| b.units.iter().find(|u| u.uid == e.uid))
                .map_or_else(
                    || {
                        "Выбери свой отряд; ЛКМ по цели — атака, по свободной клетке — движение"
                            .into()
                    },
                    |u| {
                        format!(
                            "Здоровье {}/{} · Атака {} · Дальность {} · Ход {} клеток",
                            u.hp,
                            u.hp_max,
                            u.attack,
                            u.range(),
                            u.speed
                        )
                    },
                )
        };
        let english = state.language_id() == 0;
        let action = match (b.result.is_some(), b.phase.as_str(), english) {
            (true, _, true) => "Return to base · Enter",
            (true, _, false) => "На базу · Enter",
            (_, "placement", true) => "Start battle · Enter",
            (_, "placement", false) => "Начать бой · Enter",
            (_, _, true) => "Skip turn · S",
            (_, _, false) => "Пропустить ход · S",
        };
        let last_log = b.log.last().map(|k| {
            scene
                .progression
                .as_ref()
                .and_then(|p| p.language.get(k))
                .map(String::as_str)
                .unwrap_or(k)
        });
        let zones = if b.phase == "placement" && b.tutorial.is_none() && !self.scouting {
            let elapsed = self
                .landing_started
                .get_or_insert_with(std::time::Instant::now)
                .elapsed();
            let fill = landing_color(
                b.mission == warzone_app_client::online::RAID,
                elapsed.as_secs_f64(),
            );
            Some((self.landing_highlights.as_slice(), fill))
        } else {
            self.landing_started = None;
            None
        };
        let mut source = self.source_view(scene, state);
        let mut health = source.as_mut().and_then(BattleFrame::take_health_layer);
        if self.scouting
            && let Some(opponent) = scene
                .combat
                .as_ref()
                .and_then(|c| c.missions.get(&b.mission))
                .and_then(|m| m.opponent.as_ref())
            && !opponent.owned_plots.is_empty()
        {
            warzone_app_client::interface::land::plot_boundary(
                health.get_or_insert_with(Default::default),
                scene,
                &opponent.owned_plots,
                &self.camera,
            );
        }
        art.draw_with_assets(
            canvas,
            &self.view,
            scene,
            &self.camera,
            seconds,
            self.input.selected,
            Hud {
                health_numbers: Some((
                    &self.health_numbers,
                    self.reward_clock.elapsed().as_secs_f64(),
                )),
                // A selected target and the currently commanded squad coexist.
                inspected: state
                    .mission
                    .as_ref()
                    .and_then(|m| m.battle.tutorial.as_ref())
                    .map_or(self.selection.target.as_deref(), |t| t.enemy.as_deref()),
                original: source.as_ref(),
                world_markers: health.as_ref(),
                motion,
                landing_effects: Some(&self.landing_effects),
                // Keep the original in place when there is no valid drop.
                dragged_uid: self.dragged_squad().and_then(|(uid, _, _)| {
                    (source
                        .as_ref()
                        .is_some_and(|v| v.deployment_ghost_cell.is_some()))
                    .then_some(uid)
                }),
                tactical: true,
                pvp: b.pvp.is_some(),
                navigation: Some([
                    action.into(),
                    if english {
                        "Squads · Tab"
                    } else {
                        "Отряды · Tab"
                    }
                    .into(),
                    if !has_goals(state) {
                        ""
                    } else if english {
                        "Objectives (Q)"
                    } else {
                        "Цели (Q)"
                    }
                    .into(),
                    match (b.phase.as_str(), english) {
                        ("placement", true) => "Cancel · Esc",
                        ("placement", false) => "Отмена · Esc",
                        (_, true) => "Surrender · F10",
                        (_, false) => "Сдаться · F10",
                    }
                    .into(),
                ]),
                zones,
                preview: None,
                editing: false,
                resources: &state.resources,
                energy: state.energy(scene, wall).to_string(),
                values: Some(self.reward_hud_values(scene, state, wall)),
                quests: if motion.is_some() || source.as_ref().is_some_and(|v| v.modal) {
                    None
                } else {
                    self.panel(scene, state)
                },
                detail: &detail,
                action,
                message: if let Some(text) = &self.notice {
                    text
                } else if message.is_empty() {
                    last_log.unwrap_or("ЛКМ — отряд или клетка · Перетаскивание — камера")
                } else {
                    message
                },
            },
        )
    }
    pub fn take_deployment_reset(&mut self) -> bool {
        std::mem::take(&mut self.reset_deployment)
    }

    pub fn cancel_pointer(&mut self) {
        self.press_feedback.clear();
        self.mouse_hover = false;
        self.input.drag = None;
        self.source_pressed = None;
        self.card_gesture = None;
        self.list_drag = None;
        self.placement_drag = None;
    }
    pub fn animate_landing(&mut self, state: &State, command: &Command) -> bool {
        let Some(session) = &state.mission else {
            return false;
        };
        let uid = match command {
            Command::Place(..) => session.battle.units.last().map(|u| u.uid.as_str()),
            Command::Reposition(uid, _) => Some(uid.as_str()),
            _ => None,
        };
        if let Some(uid) = uid {
            self.landing_effects
                .insert(uid.to_owned(), std::time::Instant::now());
        }
        uid.is_some()
    }
    pub fn refresh_deployment(
        &mut self,
        scene: &Scene,
        state: &State,
        command: &Command,
    ) -> Result<(), String> {
        let uid = match command {
            Command::Place(..) => state
                .mission
                .as_ref()
                .and_then(|session| session.battle.units.last())
                .map(|unit| unit.uid.as_str()),
            Command::Unplace(uid) | Command::Reposition(uid, _) => Some(uid.as_str()),
            _ => None,
        }
        .ok_or("Missing deployment entity")?;
        let selected = self
            .input
            .selected
            .and_then(|index| self.view.entities.get(index))
            .map(|entity| entity.uid.clone());
        self.view.entities.retain(|entity| entity.uid != uid);
        if let Some(entity) = state.deployment_entity(scene, uid)? {
            self.view.entities.push(entity);
            warzone_app_client::battle::Battle::sort_render_entities(&mut self.view.entities);
        }
        self.input.selected = selected.and_then(|uid| {
            self.view
                .entities
                .iter()
                .position(|entity| entity.uid == uid)
        });
        self.pending_reposition = None;
        self.selection.invalidate_grid();
        Ok(())
    }
    pub fn reject_deployment_change(&mut self, scene: &Scene, state: &State) -> Result<(), String> {
        self.pending_reposition = None;
        self.view = state.mission_scene(scene)?;
        self.rendered_battle = Self::rendered_battle(state);
        Ok(())
    }
    pub fn save_camera(&self, state: &mut State) {
        if let Some(s) = &mut state.mission {
            // Closing during a cosmetic pan stores its complete destination.
            // Reopening does not replay it or repeat the trigger continuation.
            let point = self
                .camera_motion
                .as_ref()
                .map_or([self.camera.x, self.camera.y], |m| {
                    m.target(&self.view.projection, &self.camera)
                });
            s.camera = [point[0], point[1], self.camera.saved_pose()[2]];
            s.camera_serial = self.camera_serial;
        }
    }
}

/// Private deterministic SDL replay. Only --mission-script enables this entry;
/// no direct calls to the state model, so clicks exercise the ordinary UI path.
fn diagnostic_map_drag_start(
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

pub fn script(
    frame: u64,
    script: &serde_json::Value,
    events: &sdl2::EventSubsystem,
    id: u32,
    controller: Option<&Ui>,
    scene: &Scene,
    base_camera: &Camera,
    state: &State,
    base_ui: &crate::ui::Ui,
) -> Result<(), String> {
    let key = |k| Event::KeyDown {
        timestamp: 0,
        window_id: id,
        keycode: Some(k),
        scancode: None,
        keymod: sdl2::keyboard::Mod::NOMOD,
        repeat: false,
    };
    let click = |p: [i32; 2]| -> Result<(), String> {
        for down in [true, false] {
            let [x, y] = p;
            events.push_event(if down {
                Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: id,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                }
            } else {
                Event::MouseButtonUp {
                    timestamp: 0,
                    window_id: id,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                }
            })?;
        }
        Ok(())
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
                } else if name == "pointer_down" {
                    events.push_event(Event::MouseButtonDown {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    })?;
                } else {
                    events.push_event(Event::MouseButtonUp {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    })?;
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
                events.push_event(Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: id,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                })?;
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
                events.push_event(Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: id,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                })?;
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
                    "choose" => {
                        SourceAction::Choose(a[2].as_u64().ok_or("Missing troop index")? as usize)
                    }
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
                            .ok_or("Missing falling item")? as u32;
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
                                Some(uid.as_str()) == a.get(2).and_then(serde_json::Value::as_str)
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
                    "quest" => {
                        A::Quest(a.get(2).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize)
                    }
                    "achievements" => A::Achievements,
                    "leagues" => A::PvpLeagues,
                    "leagues_help" => A::LeaguesHelp,
                    "league_select" => A::LeagueSelect(
                        a.get(2)
                            .and_then(|v| v.as_u64())
                            .ok_or("Missing league index")? as usize,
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
                    "choose" => {
                        A::Choose(a.get(2).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize)
                    }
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
                            .ok_or("Missing mission index")? as usize,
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
                events.push_event(key(k))?;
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
                    events.push_event(Event::MouseButtonDown {
                        timestamp: 0,
                        window_id: id,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    })?;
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
                        events.push_event(key(Keycode::Tab))?;
                        continue;
                    }
                    if state
                        .mission
                        .as_ref()
                        .is_some_and(|m| m.battle.result.is_some())
                        && i == 0
                    {
                        events.push_event(key(Keycode::Return))?;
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
                        events.push_event(key(Keycode::Return))?;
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
                        events.push_event(key(Keycode::Return))?;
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

#[cfg(test)]
mod diagnostic_drag_checks {
    use super::*;

    fn active_battle() -> (Scene, State, Ui) {
        use warzone_app_client::{battle::Battle, mission::Session};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        scene.select_language(1).unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        state.systems.as_mut().unwrap().set("langID".into(), 1);
        let config = scene.combat.as_ref().unwrap();
        let mut battle = Battle::new(config, "mission_1", vec![]).unwrap();
        battle.phase = "battle".into();
        battle.tutorial = None;
        state.mission = Some(Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: config.views["mission_1"].camera,
            id: "surrender".into(),
            opened: state.last_action_time,
            reward_eligible: false,
            battle,
        });
        let ui = Ui::new(&scene, &state, 960, 640).unwrap();
        (scene, state, ui)
    }

    #[test]
    fn swiping_across_raid_loot_collects_all_resources_once_without_issuing_a_command() {
        let (scene, state, mut ui) = active_battle();
        let position = scene.projection.inverse(ui.camera.x, ui.camera.y);
        ui.rewards.pvp_drops(
            "surrender",
            1,
            0.,
            vec![warzone_app_client::battle_motion::PvpDrop {
                at: 0.,
                position,
                loot: [5, 6, 7],
                stars: [1, 1],
            }],
        );
        ui.reward_clock = std::time::Instant::now() - std::time::Duration::from_millis(800);
        let swipe = Event::MouseMotion {
            timestamp: 0,
            window_id: 0,
            which: u32::MAX,
            mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
            x: 650,
            y: 320,
            xrel: 350,
            yrel: 0,
        };
        assert!(ui.event(swipe.clone(), &scene, &state).unwrap().is_none());
        assert_eq!(
            ui.take_reward_sounds(),
            [
                "ui/vipadanie_bonusov",
                "ui/coin_take",
                "ui/oil_take",
                "ui/ore_take"
            ]
        );
        assert!(ui.event(swipe, &scene, &state).unwrap().is_none());
        assert!(ui.take_reward_sounds().is_empty());
    }

    #[test]
    fn raid_building_drops_can_be_swept_during_pending_turn_and_last_shot() {
        use warzone_app_client::battle::VisualEvent;
        let (scene, mut state, cell, _) = raid_with_enemy_artillery();
        state
            .edit_deployment(&scene, &[crate::Deployment::Place(cell, 2001)])
            .unwrap();
        let battle = &mut state.mission.as_mut().unwrap().battle;
        battle.phase = "battle".into();
        battle.camera_request = None;
        let original_wallet = state.resources.clone();
        for last_shot in [false, true] {
            let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
            let hq = ui.view.entities.iter().find(|e| e.type_id == 1000).unwrap();
            [ui.camera.x, ui.camera.y] = scene.projection.project(hq.x, hq.y);
            // Use the ordinary attack playback and its target coordinates.
            // Avoid committing another turn or rolling rewards in a UI test.
            let battle = &mut state.mission.as_mut().unwrap().battle;
            battle.visuals = vec![VisualEvent::Attack {
                uid: "player_1".into(),
                target: hq.uid.clone(),
                damage: 1,
                facing: "se".into(),
                loot: [5, 6, 7],
                stars: [0; 2],
            }];
            if last_shot {
                battle.result = Some("win".into());
            }
            ui.battle_action_revision = u64::MAX;
            state.revision += 1;
            ui.sync(&scene, &state).unwrap();
            ui.reward_clock -= std::time::Duration::from_millis(800);
            ui.sync(&scene, &state).unwrap();
            assert!(ui.motion_active());
            assert_eq!(ui.take_reward_sounds(), ["ui/vipadanie_bonusov"]);
            let swipe = Event::MouseMotion {
                timestamp: 0,
                window_id: 0,
                which: if last_shot { u32::MAX } else { 0 },
                mousestate: sdl2::mouse::MouseState::from_sdl_state(u32::from(last_shot)),
                x: 650,
                y: 320,
                xrel: 350,
                yrel: 0,
            };
            for first in [true, false] {
                if last_shot {
                    assert!(ui.event(swipe.clone(), &scene, &state).unwrap().is_none());
                } else {
                    ui.pan_while_waiting(swipe.clone(), &scene, &state);
                }
                let sounds = ui.take_reward_sounds();
                if first {
                    assert_eq!(sounds, ["ui/coin_take", "ui/oil_take", "ui/ore_take"]);
                } else {
                    assert!(sounds.is_empty());
                }
            }
            assert_eq!(state.resources, original_wallet);
        }
    }

    #[test]
    fn confirmed_attack_retracts_the_marker_from_the_original_cell() {
        let (scene, state, mut ui) = active_battle();
        let enemy = state
            .mission
            .as_ref()
            .unwrap()
            .battle
            .units
            .iter()
            .find(|u| u.kind == "unit" && u.player_target())
            .unwrap();
        ui.selection.target = Some(enemy.uid.clone());
        ui.finish_unit_action(&state, &Command::Skip);
        assert!(ui.confirmed_target.is_none());
        ui.finish_unit_action(&state, &Command::AttackAll(enemy.uid.clone()));
        let (ring, _) = ui.confirmed_target.unwrap();
        let offset = f64::from(warzone_app_client::battle::OFFSET);
        assert_eq!(
            ring.center,
            scene
                .projection
                .project(enemy.x - offset + 0.5, enemy.y - offset + 0.5)
        );
        assert_eq!(ring.padding() * ring.target_factor(), 1.);
        // Simulate a 2x2 hospital at the same grid position. Its anchor
        // already lies in the centre of the foundation.
        let (_, units) = ui.rendered_battle.as_mut().unwrap();
        let building = units.iter_mut().find(|u| u.uid == enemy.uid).unwrap();
        building.kind = "building".into();
        building.id = 1051;
        building.w = 2;
        building.h = 2;
        ui.confirmed_target = None;
        ui.finish_unit_action(&state, &Command::AttackAll(enemy.uid.clone()));
        let (building_ring, _) = ui.confirmed_target.unwrap();
        assert_eq!(
            building_ring.center,
            scene.projection.project(enemy.x - offset, enemy.y - offset)
        );
        assert!(building_ring.padding() * building_ring.target_factor() > 2.);
        assert_eq!(target_scale(0.), Some(1.));
        assert_eq!(target_scale(0.075), Some(0.75));
        assert_eq!(target_scale(0.15), None);
    }

    #[test]
    fn skip_uses_s_or_space_and_ignores_enter_and_repeats() {
        let (scene, state, mut ui) = active_battle();
        for (k, repeat, skip) in [
            (Keycode::Return, false, false),
            (Keycode::S, false, true),
            (Keycode::Space, false, true),
            (Keycode::S, true, false),
        ] {
            let event = Event::KeyDown {
                timestamp: 0,
                window_id: 0,
                keycode: Some(k),
                scancode: None,
                keymod: sdl2::keyboard::Mod::NOMOD,
                repeat,
            };
            assert_eq!(
                matches!(
                    ui.event(event, &scene, &state).unwrap(),
                    Some(Command::Skip)
                ),
                skip
            );
        }
    }

    #[test]
    fn surrender_requires_an_explicit_yes_and_no_resumes_the_battle() {
        let (scene, state, mut ui) = active_battle();
        let flash = scene
            .interface
            .as_ref()
            .unwrap()
            .production_dialogs
            .contains_key("speed_stop");
        for (answer, accept) in if flash {
            [("Отмена", false), ("Сдаться", true)]
        } else {
            [("Нет", false), ("Да", true)]
        } {
            assert!(
                ui.source_action(SourceAction::Cancel, &scene, &state)
                    .is_none()
            );
            let dialog = ui.source_view(&scene, &state).unwrap();
            assert!(dialog.modal);
            assert!(
                dialog
                    .draws
                    .iter()
                    .any(|d| d.node.text == "Ты действительно хочешь сдаться?")
            );
            let [x, y, w, h] = dialog
                .draws
                .iter()
                .find(|d| d.node.text == answer)
                .unwrap()
                .node
                .rect;
            let action = dialog
                .hit((x + w * 0.5) as i32, (y + h * 0.5) as i32)
                .unwrap();
            let command = ui.source_action(action, &scene, &state);
            if accept {
                assert!(matches!(command, Some(Command::Surrender)));
            } else {
                assert!(command.is_none());
            }
            assert!(!ui.surrender);
        }
    }

    #[test]
    fn idle_wounded_objects_show_health_bars_only_with_the_preference_enabled() {
        use warzone_app_client::{battle::Battle, mission::Session};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        let config = scene.combat.as_ref().unwrap();
        let mut battle = Battle::new(config, "mission_1", vec![]).unwrap();
        battle.phase = "battle".into();
        battle.tutorial = None;
        let mut wounded = Vec::new();
        for kind in ["unit", "building"] {
            let target = battle
                .units
                .iter_mut()
                .find(|u| u.kind == kind && u.hp > 0)
                .unwrap();
            // The first mission's sentries otherwise have only one HP.
            target.hp_max = target.hp_max.max(2);
            target.hp = target.hp_max / 2;
            wounded.push(target.uid.clone());
            let mut ally = target.clone();
            if kind == "unit" {
                ally.id = 2001;
            }
            ally.uid = format!("ally-{kind}");
            ally.enemy = false;
            ally.fraction = "player".into();
            wounded.push(ally.uid.clone());
            battle.units.push(ally);
        }
        let healthy = battle
            .units
            .iter()
            .find(|u| u.kind == "unit" && u.hp == u.hp_max)
            .unwrap()
            .uid
            .clone();
        state.mission = Some(Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: config.views["mission_1"].camera,
            id: "persistent-health".into(),
            opened: 0,
            reward_eligible: false,
            battle,
        });
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        let default_view = ui.source_view(&scene, &state).unwrap();
        assert!(!default_view.draws.iter().any(|d| {
            d.node.id == "progressbar"
                && d.node
                    .parents
                    .iter()
                    .any(|p| p.starts_with("source_unit_uid_"))
        }));
        // Pan a wounded soldier under the middle of the resource panel.
        // Its bar must still be present on the map, never on the HUD layer.
        let soldier = ui
            .view
            .entities
            .iter()
            .find(|e| e.uid == wounded[0])
            .unwrap();
        let [x, y] = scene.projection.project(soldier.x, soldier.y);
        ui.camera.zoom = 1.;
        [ui.camera.x, ui.camera.y] = [x, y + 280.];
        ui.show_wounded_health = true;
        let mut controls = ui.source_view(&scene, &state).unwrap();
        let view = BattleFrame::take_health_layer(&mut controls).unwrap();
        assert!(controls.retained_unit_health && !controls.draws.is_empty());
        assert!(!controls.draws.iter().any(|d| {
            d.node
                .parents
                .iter()
                .any(|p| p == "source_mini_health" || p.starts_with("source_unit_uid_"))
        }));
        let bar = |uid| {
            view.draws.iter().find(|d| {
                d.node.id == "progressbar"
                    && d.node.parents.contains(&format!("source_unit_uid_{uid}"))
            })
        };
        for uid in &wounded {
            let progress = bar(uid).expect("wounded object has a health bar").progress;
            assert!(progress > 0. && progress < 1.);
        }
        let [x, y, w, h] = bar(&wounded[0]).unwrap().node.rect;
        assert!(warzone_app_client::hud::blocks_point(
            &scene,
            &ui.camera,
            (x + w / 2.) as i32,
            (y + h / 2.) as i32
        ));
        assert!(bar(&healthy).is_none());

        // An impact on an unarmed building used to flash its blue inspection
        // panel. Each target should keep its own compact gauge during a hit.
        use warzone_app_client::battle_motion::{Hit, Playback};
        let mut motion = Playback::new(&ui.view, &ui.view, config, &[]);
        for uid in &wounded {
            motion.hits.push(Hit {
                target: uid.clone(),
                clip: String::new(),
                start: 0.,
                end: 0.5,
                attack_end: 1.,
                priority: 1,
            });
        }
        let mut frame = ui.frame();
        frame.motion = Some((&motion, 0.25));
        let mut bars = SourceView::default();
        frame.health(
            &mut bars,
            &scene,
            &state.mission.as_ref().unwrap().battle,
            None,
            None,
            false,
        );
        for uid in &wounded {
            let tag = format!("source_unit_uid_{uid}");
            let part = |id| {
                bars.draws
                    .iter()
                    .find(|d| d.node.id == id && d.node.parents.contains(&tag))
            };
            let gauge = part("progressbar").expect("impact bar");
            let idle = bar(uid).unwrap();
            assert_eq!(gauge.node.rect[2..], idle.node.rect[2..]);
            let unit = ui.view.entities.iter().find(|e| &e.uid == uid).unwrap();
            assert_eq!(part("building_health_ticks").is_some(), unit.kind != "unit");
        }
        assert!(
            !bars.draws.iter().any(|d| d
                .node
                .parents
                .iter()
                .any(|p| p == "source_building_health"))
        );
        frame.motion = Some((&motion, 1.01));
        let mut gone = SourceView::default();
        frame.health(
            &mut gone,
            &scene,
            &state.mission.as_ref().unwrap().battle,
            None,
            None,
            false,
        );
        assert!(gone.draws.is_empty());
    }

    fn raid_with_enemy_artillery() -> (Scene, State, [i32; 2], String) {
        use warzone_app_client::{
            battle::{ArmyUnit, Battle},
            mission::Session,
            online,
        };
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let mut raid = scene.combat.as_ref().unwrap().missions["pvptutorial_1"].clone();
        raid.mission = online::RAID.into();
        raid.mission_id = online::RAID_ID;
        raid.opponent = Some(online::Opponent {
            owned_plots: Default::default(),
            name: "Test opponent".into(),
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
        let gun = raid
            .entities
            .iter_mut()
            .find(|e| (2000..3000).contains(&e.id))
            .unwrap();
        gun.id = 2015;
        let gun_id = gun.uid.clone();
        online::install_raid(&mut scene, (*raid).clone()).unwrap();
        let config = scene.combat.as_ref().unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        let mut battle = Battle::new(
            config,
            online::RAID,
            vec![ArmyUnit {
                uid: "squad".into(),
                type_id: 2001,
            }],
        )
        .unwrap();
        battle.pvp.as_mut().unwrap().intro = config.pvp.as_ref().unwrap().steps.len();
        let cell = raid
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .find(|&p| battle.placement_cell(config, p, 2001).is_some())
            .unwrap();
        state.mission = Some(Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: config.views[online::RAID].camera,
            id: "test-raid".into(),
            opened: state.last_action_time,
            reward_eligible: false,
            battle,
        });
        (scene, state, cell, gun_id)
    }

    #[test]
    fn q_ignores_raid_names_and_preserves_a_deployment_preview() {
        let (scene, mut state, _, _) = raid_with_enemy_artillery();
        let q = || Event::KeyDown {
            timestamp: 0,
            window_id: 0,
            keycode: Some(Keycode::Q),
            scancode: None,
            keymod: sdl2::keyboard::Mod::NOMOD,
            repeat: false,
        };
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        let card = Some((2001, [400, 300]));
        ui.click_placement = card;
        assert!(ui.event(q(), &scene, &state).unwrap().is_none());
        assert!(!ui.objectives);
        assert_eq!(ui.click_placement, card);

        let c = scene.combat.as_ref().unwrap();
        let mission = state.mission.as_mut().unwrap();
        mission.battle = warzone_app_client::battle::Battle::new(c, "mission_1", vec![]).unwrap();
        mission.camera = c.views["mission_1"].camera;
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        assert!(ui.event(q(), &scene, &state).unwrap().is_none());
        assert!(ui.objectives);
        assert!(ui.event(q(), &scene, &state).unwrap().is_none());
        assert!(!ui.objectives);
    }

    #[test]
    fn pvp_timeout_waits_for_the_visible_notice_even_after_recovery() {
        let (scene, mut state, _, _) = raid_with_enemy_artillery();
        state.mission.as_mut().unwrap().battle.phase = "battle".into();
        let deadline = state.pvp_battle_started_at().unwrap()
            + warzone_app_client::interface_mission_resume::PVP_DURATION;
        let mut base = crate::ui::Ui::default();
        let mut battle = Some(Ui::new(&scene, &state, 960, 640).unwrap());
        assert!(
            !battle
                .as_ref()
                .unwrap()
                .pvp_timeout_due(&state, deadline - 1)
        );
        assert!(battle.as_ref().unwrap().pvp_timeout_due(&state, deadline));

        let reason = "Соединение прервано";
        *crate::active_notice(&mut base, &mut battle) = Some(reason.into());
        assert!(base.notice.is_none());
        let mut controller = battle.unwrap();
        assert!(!controller.pvp_timeout_due(&state, deadline));
        let mut restored = Ui::new(&scene, &state, 960, 640).unwrap();
        restored.notice = controller.take_recovery_notice(&state, &state, reason);
        assert!(restored.source_view(&scene, &state).unwrap().modal);
        for now in deadline..deadline + 100 {
            assert!(!restored.pvp_timeout_due(&state, now));
        }
        assert!(
            restored
                .source_action(SourceAction::Dismiss, &scene, &state)
                .is_none()
        );
        assert!(restored.pvp_timeout_due(&state, deadline + 100));
        assert!(
            restored
                .take_recovery_notice(&state, &state, reason)
                .is_none()
        );
        *crate::active_notice(&mut base, &mut None) = Some(reason.into());
        assert_eq!(base.notice.as_deref(), Some(reason));
    }

    #[test]
    fn recovered_battle_drops_unrelated_or_obsolete_notices() {
        let (_, state, mut ui) = active_battle();
        let reason = "Соединение прервано";
        ui.notice = Some(reason.into());
        assert!(
            ui.take_recovery_notice(&state, &state, "Другая ошибка")
                .is_none()
        );
        let mut recovered = state.clone();
        recovered.mission.as_mut().unwrap().id = "other".into();
        assert!(
            ui.take_recovery_notice(&state, &recovered, reason)
                .is_none()
        );
        recovered = state.clone();
        recovered.mission.as_mut().unwrap().battle.result = Some("win".into());
        assert!(
            ui.take_recovery_notice(&state, &recovered, reason)
                .is_none()
        );
    }

    #[cfg(ok_hud_preview)]
    #[test]
    fn crate_opens_in_place_before_returning_and_uses_the_same_mobile_hitbox() {
        for (roll, expected_count) in [(85, None), (0, Some("×2")), (99, Some("×5"))] {
            check_open_crate(roll, expected_count);
        }
    }

    #[cfg(ok_hud_preview)]
    fn check_open_crate(roll: u32, expected_count: Option<&str>) {
        let (scene, mut state, _, _) = raid_with_enemy_artillery();
        let battle = &mut state.mission.as_mut().unwrap().battle;
        battle.phase = "finished".into();
        battle.result = Some("win".into());
        for u in &mut battle.units {
            u.hp = 0;
        }
        battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
        for i in 1..=3 {
            state.mission.as_mut().unwrap().id = format!("test-{i}");
            let paid = warzone_app_client::raid_crate::settle(
                &mut state,
                &scene,
                i,
                1_810_000_000,
                || Ok(roll),
            )
            .unwrap();
            assert_eq!(paid, i == 3);
        }
        let mut ui = Ui::new(&scene, &state, 844, 390).unwrap();
        let view = ui.source_view(&scene, &state).unwrap();
        assert_eq!(
            view.draws
                .iter()
                .filter(|d| d.node.id == "crate_progress" && !d.grayscale)
                .count(),
            3
        );
        let hit = view
            .hits
            .iter()
            .find(|h| h.action == SourceAction::Primary)
            .unwrap();
        let [x, y, w, h] = hit.rect;
        assert!(y + h <= 390. && y > 300.);
        assert_eq!(
            view.hit((x + w - 4.) as i32, (y + h * 0.5) as i32),
            Some(SourceAction::Primary)
        );
        assert!(
            ui.source_action(SourceAction::Primary, &scene, &state)
                .is_none()
        );
        let shown = ui.source_view(&scene, &state).unwrap();
        let find = |id: &str| shown.draws.iter().map(|d| &d.node).find(|n| n.id == id);
        assert_eq!(find("crate_count").map(|n| n.text.as_str()), expected_count);
        let coin = find("crate_coin").unwrap();
        let amount = find("crate_subtitle").unwrap();
        assert_eq!(coin.texture, "ok:place:gold");
        assert!(coin.rect[0] + coin.rect[2] <= amount.rect[0]);
        let coins = warzone_app_client::raid_crate::reward(&state)
            .unwrap()
            .coins;
        assert!(
            amount
                .text
                .starts_with(&format!("+{}", warzone_app_client::hud::grouped(coins)))
        );
        assert!(matches!(
            ui.source_action(SourceAction::Primary, &scene, &state),
            Some(Command::Return)
        ));
    }

    #[cfg(ok_hud_preview)]
    #[test]
    fn scouting_hands_off_to_placement_and_touch_hold_only_inspects() {
        let (scene, mut state, _, _) = raid_with_enemy_artillery();
        let arena = state.mission.as_mut().unwrap().battle.pvp.as_mut().unwrap();
        arena.loot = vec![warzone_app_client::online::pvp::Loot {
            uid: "store".into(),
            contents: [5000, 1000, 200],
            stolen: [0; 3],
        }];
        let mut ui = Ui::new(&scene, &state, 844, 390).unwrap();
        let center = |v: &SourceView, a| {
            let [x, y, w, h] = v.hits.iter().find(|h| h.action == a).unwrap().rect;
            ((x + w / 2.) as i32, (y + h / 2.) as i32)
        };
        let down = |(x, y)| Event::MouseButtonDown {
            timestamp: 0,
            window_id: 0,
            which: u32::MAX,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x,
            y,
        };
        let up = |(x, y)| Event::MouseButtonUp {
            timestamp: 0,
            window_id: 0,
            which: u32::MAX,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x,
            y,
        };
        let view = ui.source_view(&scene, &state).unwrap();
        assert!(view.deployment_slots.is_empty());
        let panel: Vec<_> = view
            .draws
            .iter()
            .filter(|d| d.node.id == "scout_slot")
            .collect();
        assert_eq!(panel.len(), 9);
        assert_eq!(panel[0].node.source, Some([0, 0, 11, 11]));
        assert_eq!(panel[8].node.source, Some([93, 15, 11, 11]));
        for row in panel.chunks_exact(3) {
            for pair in row.windows(2) {
                let [x, _, w, _] = pair[0].node.rect;
                assert_eq!(x + w, pair[1].node.rect[0]);
            }
        }
        assert!(!view.draws.iter().any(|d| d.node.id == "raid_crate_mark"));
        assert!(view.draws.iter().any(|d| d.node.id == "scout_menu"));
        for (action, key) in [
            (SourceAction::NextOpponent, "next_enemy"),
            (SourceAction::Close, "home"),
            (SourceAction::Primary, "attack_btn"),
        ] {
            let point = center(&view, action);
            assert!(ui.event(down(point), &scene, &state).unwrap().is_none());
            let lit = ui.source_view(&scene, &state).unwrap();
            let pressed: Vec<_> = lit
                .draws
                .iter()
                .filter(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
                .map(|d| d.node.id.as_str())
                .collect();
            assert_eq!(pressed, [key]);
            if action == SourceAction::Primary {
                assert!(ui.event(up(point), &scene, &state).unwrap().is_none());
            } else {
                ui.cancel_pointer();
            }
        }
        let view = ui.source_view(&scene, &state).unwrap();
        assert!(!ui.scouting);
        assert_eq!(
            view.draws
                .iter()
                .filter(|d| d.node.id == "raid_crate_mark")
                .count(),
            3
        );
        assert!(
            view.hits
                .iter()
                .all(|h| h.action != SourceAction::NextOpponent)
        );
        assert!(view.draws.iter().all(|d| d.node.id != "deployment_limits"));
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == "placement_menu" && d.node.rect[1] + d.node.rect[3] >= 390.)
        );
        let card = center(&view, SourceAction::Choose(0));
        assert!(ui.event(down(card), &scene, &state).unwrap().is_none());
        let shown = |u: &Ui| {
            u.source_view(&scene, &state)
                .unwrap()
                .draws
                .iter()
                .filter(|d| d.node.id == "placement_stat")
                .count()
        };
        assert_eq!(shown(&ui), 0);
        ui.card_gesture.as_mut().unwrap().touch_started =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(460));
        assert_eq!(shown(&ui), 4);
        assert!(ui.event(up(card), &scene, &state).unwrap().is_none());
        assert_eq!(shown(&ui), 0);
        assert!(ui.click_placement.is_none());
        assert!(ui.event(down(card), &scene, &state).unwrap().is_none());
        assert!(ui.event(up(card), &scene, &state).unwrap().is_none());
        assert!(ui.click_placement.is_some());
    }

    #[cfg(ok_hud_preview)]
    #[test]
    fn pc_deployment_scroll_and_tooltip_follow_the_visible_five_cards() {
        use warzone_app_client::battle::ArmyUnit;
        let (scene, mut state, _, _) = raid_with_enemy_artillery();
        let battle = &mut state.mission.as_mut().unwrap().battle;
        for type_id in [2005, 2017, 2007, 2009, 2011, 2015] {
            battle.roster.push(ArmyUnit {
                uid: format!("reserve-{type_id}"),
                type_id,
            });
        }
        let types = Ui::types(&scene, &state);
        assert_eq!(types.len(), 7);
        for (width, height) in [(844, 390), (960, 640), (1920, 1080)] {
            let mut ui = Ui::new(&scene, &state, width, height).unwrap();
            assert!(ui.scouting);
            assert!(
                ui.source_action(SourceAction::Primary, &scene, &state)
                    .is_none()
            );
            assert!(!ui.scouting);
            for (step, first) in [(1, 1), (2, 2), (-1, 1), (-2, 0)] {
                let view = ui.source_view(&scene, &state).unwrap();
                let action = SourceAction::ScrollDeployment(step);
                let [x, y, w, h] = view.hits.iter().find(|h| h.action == action).unwrap().rect;
                assert_eq!(
                    view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                    Some(action)
                );
                assert!(ui.source_action(action, &scene, &state).is_none());
                let view = ui.source_view(&scene, &state).unwrap();
                assert_eq!(view.deployment_slots.len(), 5);
                for (i, &(id, [x, y, w, h])) in view.deployment_slots.iter().enumerate() {
                    assert_eq!(id, types[first + i]);
                    assert!(x >= 0. && y >= 0. && x + w <= width as f64 && y + h <= height as f64);
                    assert_eq!(
                        view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                        Some(SourceAction::Choose(first + i))
                    );
                }
                for &(id, [x, y, w, h]) in &view.deployment_slots {
                    ui.mouse_hover = true;
                    ui.source_pointer = [x + w / 2., y + h / 2.];
                    let hovered = ui.source_view(&scene, &state).unwrap();
                    let skills: Vec<_> = hovered
                        .draws
                        .iter()
                        .map(|d| &d.node)
                        .filter(|n| n.id == "placement_skill_text")
                        .collect();
                    assert!(skills.iter().all(|n| !n.text.contains('\n')));
                    if id == 2011 {
                        assert_eq!(skills.len(), 2);
                        assert!(skills[0].rect[1] + skills[0].rect[3] <= skills[1].rect[1]);
                    }
                    if id == 2015 {
                        let range = hovered
                            .draws
                            .iter()
                            .map(|d| &d.node)
                            .filter(|n| n.id == "placement_value")
                            .nth(2)
                            .unwrap();
                        assert!(range.text.parse::<u32>().is_ok());
                    }
                }
                let [x, y, w, h] = view.deployment_slots[2].1;
                ui.mouse_hover = true;
                ui.source_pointer = [x + w / 2., y + h / 2.];
                let hovered = ui.source_view(&scene, &state).unwrap();
                assert_eq!(
                    hovered
                        .draws
                        .iter()
                        .filter(|d| d.node.id == "placement_stat")
                        .count(),
                    4
                );
                assert!(hovered.draws.iter().all(|d| !d.node.id.contains("token")));
                assert!(
                    hovered
                        .draws
                        .iter()
                        .filter(|d| d.node.texture.starts_with("ok:place:"))
                        .all(|d| warzone_app_client::interface_battle::placement_png(
                            &d.node.texture
                        )
                        .is_some())
                );
            }
        }
    }

    #[cfg(ok_hud_preview)]
    #[test]
    fn scout_review_preserves_draft_until_a_confirmed_change() {
        let (scene, mut state, cell, _) = raid_with_enemy_artillery();
        state
            .edit_deployment(&scene, &[crate::Deployment::Place(cell, 2001)])
            .unwrap();
        let mut ui = Ui::new(&scene, &state, 844, 390).unwrap();
        assert!(!ui.scouting);
        let before = crate::deployment_returns(&state);
        assert_eq!(before.len(), 1);
        for confirm in [false, true] {
            let v = ui.source_view(&scene, &state).unwrap();
            let [x, y, w, h] = v
                .hits
                .iter()
                .find(|h| h.action == SourceAction::ScoutOpponent)
                .unwrap()
                .rect;
            let (x, y) = ((x + w / 2.) as i32, (y + h / 2.) as i32);
            assert_eq!(v.hit(x, y), Some(SourceAction::ScoutOpponent));
            assert!(
                ui.source_action(SourceAction::ScoutOpponent, &scene, &state)
                    .is_none()
            );
            assert!(
                ui.scouting
                    && ui
                        .source_view(&scene, &state)
                        .unwrap()
                        .deployment_slots
                        .is_empty()
            );
            assert!(
                ui.source_action(SourceAction::NextOpponent, &scene, &state)
                    .is_none()
            );
            assert!(ui.source_view(&scene, &state).unwrap().modal);
            if confirm {
                assert!(matches!(
                    ui.source_action(SourceAction::Confirm, &scene, &state),
                    Some(Command::NextOpponent)
                ));
            } else {
                assert!(
                    ui.source_action(SourceAction::Dismiss, &scene, &state)
                        .is_none()
                );
                assert!(
                    ui.source_action(SourceAction::Primary, &scene, &state)
                        .is_none()
                );
                assert!(!ui.scouting);
            }
            assert!(!ui.take_deployment_reset());
            assert_eq!(before, crate::deployment_returns(&state));
        }
    }

    #[test]
    fn resetting_deployment_clears_the_draft_and_returns_only_placed_troops() {
        use warzone_app_client::battle::ArmyUnit;
        let (scene, mut state, cell, enemy) = raid_with_enemy_artillery();
        let config = scene.combat.as_ref().unwrap();
        let battle = &mut state.mission.as_mut().unwrap().battle;
        battle.roster.push(ArmyUnit {
            uid: "second".into(),
            type_id: 2001,
        });
        let initial_count = battle.units.len();
        let mut draft = vec![crate::Deployment::Place(cell, 2001)];
        state.edit_deployment(&scene, &draft).unwrap();
        let battle = &state.mission.as_ref().unwrap().battle;
        let other = config.missions[&battle.mission]
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .find(|&p| battle.placement_cell(config, p, 2001).is_some())
            .unwrap();
        draft.push(crate::Deployment::Place(other, 2001));
        state.edit_deployment(&scene, &draft[1..]).unwrap();
        assert_eq!(crate::deployment_returns(&state).len(), 2);
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        ui.click_placement = Some((2001, [400, 300]));
        ui.input.selected = Some(0);
        ui.landing_effects
            .insert("player_1".into(), std::time::Instant::now());
        #[cfg(ok_hud_preview)]
        {
            let view = ui.source_view(&scene, &state).unwrap();
            let [x, y, w, h] = view
                .hits
                .iter()
                .find(|hit| hit.action == SourceAction::ResetDeployment)
                .unwrap()
                .rect;
            let (x, y) = ((x + w * 0.5) as i32, (y + h * 0.5) as i32);
            for event in [
                Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: 0,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                },
                Event::MouseButtonUp {
                    timestamp: 0,
                    window_id: 0,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                },
            ] {
                assert!(ui.event(event, &scene, &state).unwrap().is_none());
            }
        }
        #[cfg(not(ok_hud_preview))]
        assert!(
            ui.source_action(SourceAction::ResetDeployment, &scene, &state)
                .is_none()
        );
        assert!(ui.take_deployment_reset());
        assert!(!ui.take_deployment_reset());
        assert!(ui.input.selected.is_none() && ui.click_placement.is_none());
        assert!(ui.landing_effects.is_empty());
        // Reset must still work when appending one more edit is forbidden.
        draft.resize(
            crate::MAX_DEPLOYMENT_EDITS,
            crate::Deployment::Place(cell, 2001),
        );
        crate::reset_deployment_draft(&scene, &mut state, &mut draft).unwrap();
        ui.reject_deployment_change(&scene, &state).unwrap();
        assert!(draft.is_empty());
        let battle = &state.mission.as_ref().unwrap().battle;
        assert_eq!(battle.available(2001), 2);
        assert_eq!(battle.units.len(), initial_count);
        assert!(battle.index(&enemy).is_some());
        assert!(
            !ui.view
                .entities
                .iter()
                .any(|e| e.uid.starts_with("player_"))
        );
        state
            .edit_deployment(&scene, &[crate::Deployment::Place(cell, 2001)])
            .unwrap();
        for tutorial in [true, false] {
            let b = &mut state.mission.as_mut().unwrap().battle;
            b.tutorial = tutorial.then(Default::default);
            b.phase = if tutorial { "placement" } else { "battle" }.into();
            assert!(
                ui.source_action(SourceAction::ResetDeployment, &scene, &state)
                    .is_none()
            );
            assert!(!ui.take_deployment_reset());
            assert!(crate::deployment_returns(&state).is_empty());
        }
    }

    #[test]
    fn settings_reply_keeps_raid_preview_but_changing_opponent_clears_it() {
        let (scene, mut state, cell, _) = raid_with_enemy_artillery();
        let mut draft = vec![crate::Deployment::Place(cell, 2001)];
        let mut preview = state.clone();
        preview.edit_deployment(&scene, &draft).unwrap();
        let mut reply = state.clone();
        reply
            .systems
            .as_mut()
            .unwrap()
            .set("hideUnitTimers".into(), 1);
        crate::reconcile_deployment_draft(&scene, &preview, &mut reply, &mut draft);
        assert_eq!(reply.mission.as_ref().unwrap().battle.available(2001), 0);
        assert_eq!(draft.len(), 1);
        assert!(
            reply
                .edit_deployment(&scene, &draft)
                .unwrap_err()
                .contains("резерве")
        );
        state.mission.as_mut().unwrap().id = "other-raid".into();
        crate::reconcile_deployment_draft(&scene, &preview, &mut state, &mut draft);
        assert!(draft.is_empty());
        assert_eq!(state.mission.as_ref().unwrap().battle.available(2001), 1);
    }

    #[test]
    fn attack_first_click_previews_second_confirms_and_pan_never_fires() {
        let (scene, mut state, cell, enemy) = raid_with_enemy_artillery();
        state
            .edit_deployment(&scene, &[crate::Deployment::Place(cell, 2001)])
            .unwrap();
        let battle = &mut state.mission.as_mut().unwrap().battle;
        battle.phase = "battle".into();
        battle.camera_request = None;
        let shooter = battle.index("player_1").unwrap();
        let target = battle.index(&enemy).unwrap();
        let range = battle.units[shooter].distance_to(&battle.units[target]);
        battle.units[shooter].ability = 0;
        battle.units[shooter].distance = range;
        for selected in [None, Some("player_1".to_owned())] {
            let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
            let troop = ui.view.entities.iter().find(|e| e.uid == enemy).unwrap();
            [ui.camera.x, ui.camera.y] = scene.projection.project(troop.x, troop.y);
            ui.camera.zoom = 1.;
            ui.selection.unit = selected.clone();
            let [x, y] = ui
                .diagnostic_pick_point(&scene, &state, &enemy)
                .unwrap()
                .unwrap();
            let down = || Event::MouseButtonDown {
                timestamp: 0,
                window_id: 0,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            };
            let up = |x| Event::MouseButtonUp {
                timestamp: 0,
                window_id: 0,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            };
            let forecast = |ui: &Ui| {
                ui.source_view(&scene, &state)
                    .unwrap()
                    .draws
                    .iter()
                    .any(|d| d.node.id == "preview_hp_loss")
            };
            ui.source_pointer = [x as f64, y as f64];
            assert!(!forecast(&ui));
            assert!(ui.event(down(), &scene, &state).unwrap().is_none());
            assert!(ui.selection.target.is_none());
            assert!(ui.event(up(x), &scene, &state).unwrap().is_none());
            assert_eq!(
                forecast(&ui),
                warzone_app_client::battle_selection::active_rings(&scene).is_some()
            );
            assert_eq!(ui.selection.target.as_ref(), Some(&enemy));
            assert_eq!(ui.selection.unit, selected);
            assert!(ui.event(down(), &scene, &state).unwrap().is_none());
            let shot = ui.event(up(x), &scene, &state).unwrap();
            match shot {
                Some(Command::Attack(uid, victim)) => {
                    assert_eq!(Some(uid), selected);
                    assert_eq!(victim, enemy);
                }
                Some(Command::AttackAll(victim)) => {
                    assert!(selected.is_none());
                    assert_eq!(victim, enemy);
                }
                other => panic!("missing second-click shot: {other:?}"),
            }
            ui.selection.clear_pending();
            assert!(ui.event(down(), &scene, &state).unwrap().is_none());
            assert!(ui.event(up(x + 50), &scene, &state).unwrap().is_none());
            assert!(ui.selection.target.is_none());
            assert_eq!(ui.selection.unit, selected);
        }
        let battle = &mut state.mission.as_mut().unwrap().battle;
        battle.units[shooter].distance = range - 1;
        let mut selection = warzone_app_client::battle_selection::Selection::default();
        for _ in 0..2 {
            assert_eq!(
                selection.click(battle, scene.combat.as_ref().unwrap(), Some(&enemy), cell),
                warzone_app_client::battle_selection::Intent::None
            );
            assert_eq!(selection.target.as_ref(), Some(&enemy));
        }
    }

    #[test]
    fn death_camera_follows_only_offscreen_friendly_losses_and_yields_to_input() {
        use warzone_app_client::battle::VisualEvent;
        let (scene, mut state, cell, enemy) = raid_with_enemy_artillery();
        state
            .edit_deployment(&scene, &[crate::Deployment::Place(cell, 2001)])
            .unwrap();
        let battle = &mut state.mission.as_mut().unwrap().battle;
        battle.phase = "battle".into();
        battle.camera_request = None;
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        let uid = "player_1".to_string();
        let troop = ui.view.entities.iter().find(|e| e.uid == uid).unwrap();
        let target = scene.projection.project(troop.x, troop.y);
        ui.camera.x = target[0] - 2000. / ui.camera.zoom;
        ui.camera.y = target[1];
        let before = ui.camera.clone();
        let mut visible = before.clone();
        visible.x = target[0];
        let battle = &mut state.mission.as_mut().unwrap().battle;
        battle.visuals = vec![
            VisualEvent::Death { uid: enemy },
            VisualEvent::Death { uid: uid.clone() },
        ];
        let units = battle.units.clone();
        let unit = battle.units.iter_mut().find(|u| u.uid == uid).unwrap();
        unit.own = false;
        unit.hp = 0;
        // Force a new visual sequence without sending an online command.
        ui.battle_action_revision = u64::MAX;
        state.revision += 1;
        ui.sync(&scene, &state).unwrap();
        let playback = &ui.playback.as_ref().unwrap().0;
        let events = &state.mission.as_ref().unwrap().battle.visuals;
        assert!(
            DeathPan::plan(&before, &scene.projection, &units, &events[..1], playback).is_none()
        );
        assert!(DeathPan::plan(&visible, &scene.projection, &units, events, playback).is_none());
        let pan = ui.death_pan.as_ref().unwrap();
        assert_eq!(pan.to, target);
        let mut camera = before.clone();
        assert!(!pan.advance(&mut camera, pan.start + 0.1));
        assert!(before.x < camera.x && camera.x < target[0]);
        assert!(pan.advance(&mut camera, pan.start + 1.));
        assert!((camera.x - target[0]).abs() < 0.01);
        assert_eq!(camera.zoom, before.zoom);
        assert!(ui.camera_motion.is_none());
        ui.pan_while_waiting(
            Event::MouseButtonDown {
                timestamp: 0,
                window_id: 0,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x: 100,
                y: 120,
            },
            &scene,
            &state,
        );
        assert!(ui.death_pan.is_none());
        assert!(ui.input.drag.is_some());
    }

    #[test]
    fn delayed_enemy_shot_is_drained_once_and_attack_presets_have_audio() {
        use warzone_app_client::{battle::VisualEvent, battle_motion::Playback};
        let (scene, mut state, cell, gun_id) = raid_with_enemy_artillery();
        let config = scene.combat.as_ref().unwrap();
        state
            .edit_deployment(&scene, &[crate::Deployment::Place(cell, 2001)])
            .unwrap();
        state.mission.as_mut().unwrap().battle.phase = "battle".into();
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        let events = [VisualEvent::Attack {
            uid: gun_id,
            target: "player_1".into(),
            damage: 1,
            facing: "se".into(),
            loot: [0; 3],
            stars: [0; 2],
        }];
        let motion = Playback::new(&ui.view, &ui.view, config, &events);
        ui.playback = Some((
            motion,
            std::time::Instant::now() - std::time::Duration::from_secs(10),
        ));
        ui.sync(&scene, &state).unwrap();
        let sounds = ui.take_sounds();
        assert!(
            sounds
                .iter()
                .any(|s| s.type_id == 2015 && s.event == "shoot")
        );
        assert!(
            sounds
                .iter()
                .any(|s| s.type_id == 2001 && s.event == "damage")
        );
        assert!(ui.take_sounds().is_empty());
        let audio = scene.audio.as_ref().unwrap();
        for (&id, def) in config.defs.iter().filter(|(_, def)| def.attack > 0) {
            let preset = &audio.units[&id];
            for language in [0, 1, 2] {
                assert!(
                    audio
                        .events_for(language)
                        .contains_key(&format!("{preset}/shoot")),
                    "{}",
                    def.alias
                );
            }
        }
    }

    #[test]
    fn energy_recovery_keeps_the_refill_dialog_camera_and_selection() {
        use warzone_app_client::{battle::Battle, mission::Session, online};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let mut raid = scene.combat.as_ref().unwrap().missions["pvptutorial_1"].clone();
        raid.mission = online::RAID.into();
        raid.mission_id = online::RAID_ID;
        raid.opponent = Some(online::Opponent {
            owned_plots: Default::default(),
            name: "Energy recovery opponent".into(),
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
        online::install_raid(&mut scene, (*raid).clone()).unwrap();
        for name in ["mission_1", online::RAID] {
            for stale_full_energy in [false, true] {
                let mut state = State::seed(&scene, String::new()).unwrap();
                let config = scene.combat.as_ref().unwrap();
                let mut battle = Battle::new(config, name, vec![]).unwrap();
                battle.phase = "battle".into();
                battle.camera_request = None;
                battle.story = None;
                if let Some(arena) = &mut battle.pvp {
                    arena.intro = config.pvp.as_ref().unwrap().steps.len();
                }
                state.mission = Some(Session {
                    upgrade_classes: None,
                    camera_serial: 0,
                    camera: config.views[name].camera,
                    id: "energy-recovery".into(),
                    opened: state.last_action_time,
                    reward_eligible: false,
                    battle,
                });
                let now = state.last_action_time;
                assert!(warzone_app_client::story::current(&scene, &state).is_none());
                let empty_time = now
                    + state.max_energy(&scene)
                        * scene.progression.as_ref().unwrap().energy_recover_seconds;
                let mut recovered = state.clone();
                recovered
                    .systems
                    .as_mut()
                    .unwrap()
                    .set("energyTime".into(), empty_time);
                recovered.revision += 1;
                if !stale_full_energy {
                    state = recovered.clone();
                }
                assert_eq!(recovered.energy(&scene, now), 0);
                let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
                ui.camera.x += 123.;
                ui.camera.y -= 57.;
                ui.camera.zoom *= 0.9;
                ui.camera_motion = None;
                ui.input.selected = (!ui.view.entities.is_empty()).then_some(0);
                let selected = ui.input.selected.map(|i| ui.view.entities[i].uid.clone());
                let pose = ui.camera.saved_pose();
                if stale_full_energy {
                    ui.notice = Some("Недостаточно энергии".into());
                } else {
                    assert!(ui.show_energy_refill(&scene, &state));
                }
                assert!(
                    ui.recover_energy_refill(&scene, &state, &mut recovered, now)
                        .unwrap()
                );
                for _ in 0..3 {
                    ui.update_clock(&scene, &recovered, now);
                    ui.sync(&scene, &recovered).unwrap();
                    assert!(
                        ui.energy_refill,
                        "{name}, stale_full_energy={stale_full_energy}"
                    );
                    assert!(ui.source_view(&scene, &recovered).unwrap().modal);
                    assert_eq!(ui.camera.saved_pose(), pose);
                    assert_eq!(recovered.mission.as_ref().unwrap().camera, pose);
                    assert_eq!(
                        ui.input.selected.map(|i| ui.view.entities[i].uid.clone()),
                        selected
                    );
                }
                use warzone_app_client::inventory::{FULL_ENERGY, SMALL_ENERGY};
                let cost = warzone_app_client::interface_energy::price(&scene);
                recovered.resources.insert("realMoney".into(), cost);
                for items in [
                    &[][..],
                    &[SMALL_ENERGY],
                    &[FULL_ENERGY],
                    &[SMALL_ENERGY, FULL_ENERGY],
                ] {
                    for id in [SMALL_ENERGY, FULL_ENERGY] {
                        recovered
                            .inventory
                            .insert(id.to_string(), if items.contains(&id) { 2 } else { 0 });
                    }
                    let dialog = ui.source_view(&scene, &recovered).unwrap();
                    assert!(
                        dialog
                            .hits
                            .iter()
                            .any(|h| h.action == SourceAction::EnergyBuy)
                    );
                    assert!(
                        dialog
                            .hits
                            .iter()
                            .any(|h| h.action == SourceAction::EnergyWait)
                    );
                    assert_eq!(
                        dialog
                            .draws
                            .iter()
                            .filter(|d| d.node.id == "can_count" && d.node.text.ends_with("×2"))
                            .count(),
                        items.len()
                    );
                    let mut shown = vec![];
                    for hit in &dialog.hits {
                        let SourceAction::UseEnergyCan(item) = hit.action else {
                            continue;
                        };
                        shown.push(item);
                        let [x, y, w, h] = hit.rect;
                        assert_eq!(
                            dialog.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                            Some(hit.action)
                        );
                        assert!(
                            matches!(ui.source_action(hit.action, &scene, &recovered), Some(Command::UseEnergyCan(id)) if id == item)
                        );
                        assert!(!ui.energy_refill && !ui.energy_confirm);
                        assert!(ui.show_energy_refill(&scene, &recovered));
                    }
                    assert_eq!(shown, items);
                }
                // A stale press cannot consume a missing can or silently become a purchase.
                recovered.inventory.remove(&SMALL_ENERGY.to_string());
                assert!(
                    ui.source_action(SourceAction::UseEnergyCan(SMALL_ENERGY), &scene, &recovered)
                        .is_none()
                );
                assert!(ui.energy_refill && !ui.energy_confirm);
                recovered.inventory.insert(SMALL_ENERGY.to_string(), 1);
                recovered.systems.as_mut().unwrap().set(
                    "energyTime".into(),
                    now + 7 * scene.progression.as_ref().unwrap().energy_recover_seconds,
                );
                let almost_full = ui.source_view(&scene, &recovered).unwrap();
                assert_eq!(
                    almost_full
                        .draws
                        .iter()
                        .filter(|d| d.node.id == "can_effect" && d.node.text == "+7")
                        .count(),
                    2
                );
                recovered
                    .systems
                    .as_mut()
                    .unwrap()
                    .set("energyTime".into(), empty_time);
                assert!(
                    ui.source_action(SourceAction::EnergyBuy, &scene, &recovered)
                        .is_none()
                );
                assert!(ui.energy_confirm);
                let confirm = ui.source_view(&scene, &recovered).unwrap();
                assert!(
                    confirm
                        .hits
                        .iter()
                        .any(|h| h.action == SourceAction::Confirm)
                );
                assert!(
                    confirm
                        .hits
                        .iter()
                        .all(|h| matches!(h.action, SourceAction::Confirm | SourceAction::Dismiss))
                );
                // A profile refresh may change the balance between the two clicks.
                recovered.resources.insert("realMoney".into(), cost - 1);
                assert!(
                    ui.source_action(SourceAction::Confirm, &scene, &recovered)
                        .is_none()
                );
                assert!(ui.energy_refill && !ui.energy_confirm);
                let unfunded = ui.source_view(&scene, &recovered).unwrap();
                assert!(
                    !unfunded
                        .hits
                        .iter()
                        .any(|h| h.action == SourceAction::EnergyBuy)
                );
                assert_eq!(
                    unfunded
                        .hits
                        .iter()
                        .filter(|h| matches!(h.action, SourceAction::UseEnergyCan(_)))
                        .count(),
                    2
                );
                assert!(
                    ui.source_action(SourceAction::EnergyBuy, &scene, &recovered)
                        .is_none()
                );
                assert!(!ui.energy_confirm);
                recovered.resources.insert("realMoney".into(), cost);
                assert!(
                    ui.source_action(SourceAction::EnergyBuy, &scene, &recovered)
                        .is_none()
                );
                assert!(ui.energy_confirm);
                assert!(
                    ui.source_action(SourceAction::Dismiss, &scene, &recovered)
                        .is_none()
                );
                assert!(ui.energy_refill && !ui.energy_confirm);
                assert!(
                    ui.source_action(SourceAction::EnergyBuy, &scene, &recovered)
                        .is_none()
                );
                assert!(matches!(
                    ui.source_action(SourceAction::Confirm, &scene, &recovered),
                    Some(Command::RefillEnergy)
                ));
                assert!(
                    ui.source_action(SourceAction::EnergyWait, &scene, &recovered)
                        .is_none()
                );
                assert!(!ui.energy_refill);
                recovered.mission.as_mut().unwrap().id = "another-battle".into();
                assert!(
                    !ui.recover_energy_refill(&scene, &state, &mut recovered, now)
                        .unwrap()
                );
            }
        }
    }

    #[test]
    fn tutorial_releases_camera_when_mouse_up_is_lost_during_scripted_pan() {
        use warzone_app_client::{battle::Battle, mission::Session};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        let config = scene.combat.as_ref().unwrap();
        let mut battle = Battle::new(config, "tutorial_mission", vec![]).unwrap();
        battle.camera_request = None;
        state.mission = Some(Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: config.views["tutorial_mission"].camera,
            id: "tutorial-pan".into(),
            opened: state.last_action_time,
            reward_eligible: false,
            battle,
        });
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        ui.camera_motion = Some(ScriptCamera {
            request: warzone_app_client::battle_camera::Request {
                serial: 1,
                point: [12, 12],
                milliseconds: 2000,
            },
            from: [ui.camera.x, ui.camera.y],
            started: std::time::Instant::now(),
            pvp: false,
        });
        ui.input.drag = Some((300, 300, false));
        ui.event(
            Event::MouseButtonUp {
                timestamp: 0,
                window_id: 0,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x: 300,
                y: 300,
            },
            &scene,
            &state,
        )
        .unwrap();
        assert!(ui.input.drag.is_none());
        ui.camera_motion = None;
        let before = [ui.camera.x, ui.camera.y];
        ui.input.drag = Some((300, 300, false));
        ui.input.event(
            Event::MouseMotion {
                timestamp: 1,
                window_id: 0,
                which: 0,
                mousestate: sdl2::mouse::MouseState::from_sdl_state(0),
                x: 340,
                y: 300,
                xrel: 40,
                yrel: 0,
            },
            &mut ui.camera,
            &ui.view,
        );
        assert!(ui.input.drag.is_none());
        assert_eq!([ui.camera.x, ui.camera.y], before);
    }

    #[test]
    fn dragging_from_a_selected_building_or_unit_pans_the_map() {
        use warzone_app_client::{battle::Battle, mission::Session, online};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let mut raid = scene.combat.as_ref().unwrap().missions["pvptutorial_1"].clone();
        raid.mission = online::RAID.into();
        raid.mission_id = online::RAID_ID;
        raid.opponent = Some(online::Opponent {
            owned_plots: Default::default(),
            name: "Test opponent".into(),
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
        online::install_raid(&mut scene, (*raid).clone()).unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        let config = scene.combat.as_ref().unwrap();

        for name in ["mission_1", "pvptutorial_1", online::RAID] {
            let mut battle = Battle::new(config, name, vec![]).unwrap();
            if let Some(arena) = battle.pvp.as_mut() {
                arena.intro = config.pvp.as_ref().unwrap().steps.len();
            }
            for phase in ["placement", "battle"] {
                battle.phase = phase.into();
                state.mission = Some(Session {
                    upgrade_classes: None,
                    camera_serial: 0,
                    camera: config.views[name].camera,
                    id: "map-drag".into(),
                    opened: state.last_action_time,
                    reward_eligible: false,
                    battle: battle.clone(),
                });
                for kind in ["building", "unit"] {
                    let target = battle
                        .units
                        .iter()
                        .find(|u| u.kind == kind && u.hp > 0)
                        .unwrap();
                    let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
                    let center = scene.projection.project(target.x - 16., target.y - 16.);
                    [ui.camera.x, ui.camera.y] = center;
                    ui.camera.zoom = 1.;
                    let [x, y] = ui
                        .diagnostic_pick_point(&scene, &state, &target.uid)
                        .unwrap()
                        .unwrap();
                    let down = || Event::MouseButtonDown {
                        timestamp: 0,
                        window_id: 0,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    };
                    let up = |x| Event::MouseButtonUp {
                        timestamp: 0,
                        window_id: 0,
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    };
                    assert!(ui.event(down(), &scene, &state).unwrap().is_none());
                    assert!(ui.event(up(x), &scene, &state).unwrap().is_none());
                    assert_eq!(ui.selection.target.as_deref(), Some(target.uid.as_str()));

                    ui.event(down(), &scene, &state).unwrap();
                    ui.event(
                        Event::MouseMotion {
                            timestamp: 0,
                            window_id: 0,
                            which: 0,
                            mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                            x: x + 40,
                            y,
                            xrel: 40,
                            yrel: 0,
                        },
                        &scene,
                        &state,
                    )
                    .unwrap();
                    assert!(ui.event(up(x + 40), &scene, &state).unwrap().is_none());
                    assert_eq!(ui.camera.x, center[0] - 40., "{name} {phase} {kind}");
                    assert_eq!(ui.selection.target.as_deref(), Some(target.uid.as_str()));
                }
                let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
                let view = ui.source_view(&scene, &state).unwrap();
                let next = view
                    .hits
                    .iter()
                    .find(|hit| hit.action == SourceAction::NextOpponent);
                assert_eq!(next.is_some(), name == online::RAID && phase == "placement");
                if let Some(hit) = next {
                    if cfg!(ok_hud_preview) {
                        assert!(view.deployment_slots.is_empty());
                        assert!(view.draws.iter().any(|d| d.node.id == "resources_title"));
                        assert!(view.draws.iter().any(|d| d.node.id=="user_name" && d.node.text=="Test opponent"));
                        assert!(
                            view.draws
                                .iter()
                                .any(|d| d.node.id == "level_txt" && d.node.text == "5")
                        );
                        let price = warzone_app_client::pvp::match_price(state.resources["level"])
                            .unwrap()
                            .to_string();
                        assert!(
                            view.draws
                                .iter()
                                .any(|d| d.node.id == "play_moneyPrice" && d.node.text == price)
                        );
                    } else {
                        let node = |id| &view.draws.iter().find(|d| d.node.id == id).unwrap().node;
                        let title = node("next_opponentFind");
                        let price = node("play_moneyPrice");
                        let button = view
                            .draws
                            .iter()
                            .find(|d| {
                                d.node.kind == "image"
                                    && d.node.parents.iter().any(|p| p == "button_findNext")
                            })
                            .unwrap();
                        let original = scene.interface.as_ref().unwrap().symbols["pvp_confirm"]
                            .nodes
                            .iter()
                            .find(|n| {
                                n.kind == "image"
                                    && n.parents.iter().any(|p| p == "button_findNext")
                            })
                            .unwrap();
                        assert_eq!(button.node.texture, original.texture);
                        assert_eq!(button.node.rect, hit.rect);
                        assert_eq!(
                            title.text,
                            warzone_app_client::interface::lang(&scene, "#pvp_get_next", "")
                        );
                        assert_eq!(
                            price.text,
                            warzone_app_client::pvp::match_price(state.resources["level"])
                                .unwrap()
                                .to_string()
                        );
                        assert_eq!(price.rect[1], title.rect[1]);
                        assert!(price.rect[0] >= title.rect[0] + title.rect[2]);
                        let badge = &scene
                            .hud
                            .as_ref()
                            .unwrap()
                            .nodes
                            .windows(2)
                            .find(|pair| pair[1].binding == "level")
                            .unwrap();
                        let label = view
                            .draws
                            .iter()
                            .position(|d| d.node.id == "level_txt")
                            .unwrap();
                        assert_eq!(view.draws[label - 1].node.texture, badge[0].texture);
                        assert_eq!(view.draws[label].node.font_family, badge[1].font_family);
                    }
                    let [x, y, w, h] = hit.rect;
                    let (x, y) = ((x + w / 2.) as i32, (y + h / 2.) as i32);
                    ui.event(
                        Event::MouseButtonDown {
                            timestamp: 0,
                            window_id: 0,
                            which: 0,
                            mouse_btn: MouseButton::Left,
                            clicks: 1,
                            x,
                            y,
                        },
                        &scene,
                        &state,
                    )
                    .unwrap();
                    let command = ui
                        .event(
                            Event::MouseButtonUp {
                                timestamp: 0,
                                window_id: 0,
                                which: 0,
                                mouse_btn: MouseButton::Left,
                                clicks: 1,
                                x,
                                y,
                            },
                            &scene,
                            &state,
                        )
                        .unwrap();
                    assert!(matches!(command, Some(Command::NextOpponent)));
                }
            }
        }
    }
    #[test]
    fn camera_drag_avoids_real_falling_item_hit_rect_and_modal_windows() {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let mut view = SourceView::default();
        view.hits.push(warzone_app_client::interface::Hit {
            action: SourceAction::FallingPickup(12, 1, 0),
            rect: [450., 285., 60., 70.],
        });
        let point = diagnostic_map_drag_start(&camera, 124, Some(&view)).unwrap();
        assert_ne!(point, [480, 320]);
        assert!(view.hit(point[0], point[1]).is_none());
        view.blocks.push([0., 0., 960., 260.]);
        let point = diagnostic_map_drag_start(&camera, 124, Some(&view)).unwrap();
        assert!(point[1] >= 260);
        view.modal = true;
        assert!(diagnostic_map_drag_start(&camera, 124, Some(&view)).is_none());
    }

    #[test]
    fn deployed_squad_drags_from_its_tile_and_shows_stats_on_battle_click() {
        use warzone_app_client::{
            battle::{ArmyUnit, Battle},
            mission::Session,
        };
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        let config = scene.combat.as_ref().unwrap();
        let mut battle = Battle::new(
            config,
            "mission_1",
            vec![ArmyUnit {
                uid: "drag-check".into(),
                type_id: 2001,
            }],
        )
        .unwrap();
        let zone = config.missions["mission_1"]
            .zones
            .iter()
            .find(|z| z.kind == 2)
            .unwrap();
        let mut free = (zone.x..zone.x + zone.w)
            .flat_map(|x| (zone.y..zone.y + zone.h).map(move |y| [x, y]))
            .filter(|&p| battle.placement_cell(config, p, 2001).is_some());
        let from = free.next().unwrap();
        let to = free.next().unwrap();
        assert!(battle.place(config, from, 2001).unwrap());
        let uid = battle.units.iter().find(|u| u.own).unwrap().uid.clone();
        let world = |p: [i32; 2]| {
            scene
                .projection
                .project(p[0] as f64 + 0.5, p[1] as f64 + 0.5)
        };
        let mut session = Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: config.views["mission_1"].camera,
            id: "squad-tile".into(),
            opened: state.last_action_time,
            reward_eligible: false,
            battle,
        };
        let event = |down, [x, y]: [i32; 2]| {
            if down {
                Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: 0,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                }
            } else {
                Event::MouseButtonUp {
                    timestamp: 0,
                    window_id: 0,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                }
            }
        };
        state.mission = Some(session.clone());
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        [ui.camera.x, ui.camera.y] = world(from);
        ui.camera.zoom = 1.;
        let start = [480, 320];
        let end = ui.camera.screen(world(to)).map(|x| x.round() as i32);
        assert!(
            ui.event(event(true, start), &scene, &state)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            ui.placement_drag.as_ref().map(|d| d.0.as_str()),
            Some(uid.as_str())
        );
        let preview_point = [start[0] + 11, start[1] + 1];
        ui.event(
            Event::MouseMotion {
                timestamp: 0,
                window_id: 0,
                which: 0,
                mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                x: preview_point[0],
                y: preview_point[1],
                xrel: 11,
                yrel: 1,
            },
            &scene,
            &state,
        )
        .unwrap();
        let view = ui.source_view(&scene, &state).unwrap();
        let squad = ui.view.entities.iter().find(|e| e.uid == uid).unwrap();
        assert_eq!([squad.x, squad.y], from.map(f64::from));
        let ghost = view
            .draws
            .iter()
            .find(|d| d.node.id == "deployment_ghost")
            .unwrap();
        let track = &squad.tracks[0];
        let part = track.frame(0.).next().unwrap();
        let [x, y] = scene.projection.project(squad.x, squad.y);
        let point = ui.camera.screen([x + part.rect[0], y + part.rect[1]]);
        assert_eq!(ghost.node.texture, track.texture);
        assert_eq!(ghost.node.source, Some(part.src));
        assert_eq!(ghost.opacity, 128);
        assert_eq!(&ghost.node.rect[..2], &point);
        assert!(view.deployment_preview.is_none());
        assert_eq!(view.deployment_ghost_cell, Some(from));
        assert!(view.battle_rings.is_empty() && view.battle_attack_area.is_empty());
        let [x, y, w, h] = view
            .draws
            .iter()
            .find(|d| d.node.id == "deployment_drag")
            .unwrap()
            .node
            .rect;
        assert_eq!([x + w * 0.5, y + h * 0.5], preview_point.map(f64::from));
        let command = ui.event(event(false, end), &scene, &state).unwrap();
        assert!(matches!(&command, Some(Command::Reposition(id, p)) if id == &uid && *p == to));
        let displayed_cell = |ui: &Ui| {
            let e = ui.view.entities.iter().find(|e| e.uid == uid).unwrap();
            [e.x, e.y]
        };
        ui.sync(&scene, &state).unwrap();
        assert_eq!(displayed_cell(&ui), to.map(f64::from));
        assert!(ui.motion_report().is_none());
        assert!(ui.animate_landing(&state, &command.unwrap()));
        assert!(ui.landing_effects.contains_key(&uid));
        ui.reject_deployment_change(&scene, &state).unwrap();
        assert_eq!(displayed_cell(&ui), from.map(f64::from));
        let view = ui.source_view(&scene, &state).unwrap();
        let (id, [x, y, w, h]) = view.deployment_slots[0];
        assert_eq!(id, 2001);
        assert_eq!(session.battle.available(id), 0);
        assert!(
            ui.event(event(true, start), &scene, &state)
                .unwrap()
                .is_none()
        );
        let slot = [(x + w * 0.5) as i32, (y + h * 0.5) as i32];
        let command = ui.event(event(false, slot), &scene, &state).unwrap();
        assert!(matches!(command, Some(Command::Unplace(id)) if id == uid));
        assert!(ui.view.entities.iter().all(|e| e.uid != uid));

        session.battle.phase = "battle".into();
        state.mission = Some(session);
        let mut ui = Ui::new(&scene, &state, 960, 640).unwrap();
        let [x, y] = world(from);
        [ui.camera.x, ui.camera.y] = [x, y + 230.];
        ui.camera.zoom = 1.;
        let point = [480, 90]; // Below the top bar and to the right of the honor HUD.
        assert!(
            ui.event(event(true, point), &scene, &state)
                .unwrap()
                .is_none()
        );
        assert!(
            ui.event(event(false, point), &scene, &state)
                .unwrap()
                .is_none()
        );
        assert_eq!(ui.selection.unit.as_deref(), Some(uid.as_str()));
        let mut view = ui.source_view(&scene, &state).unwrap();
        let health = BattleFrame::take_health_layer(&mut view).unwrap();
        assert!(!view.battle_attack_area.is_empty());
        let stats = format!("source_unit_uid_{uid}");
        assert!(!view.draws.iter().any(|d| d.node.parents.contains(&stats)));
        assert_eq!(health.health_tooltip.as_deref(), Some(uid.as_str()));
        assert!(health.draws.iter().any(|d| d.node.parents.contains(&stats)));
    }

    #[test]
    fn deployment_accepts_sideways_starts_and_release_without_a_last_motion() {
        use warzone_app_client::{
            battle::{ArmyUnit, Battle},
            mission::Session,
        };
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let seed =
            warzone_app_client::save::digest(&std::fs::read(pack.join("scene.json")).unwrap());
        let mut state = State::seed(&scene, seed).unwrap();
        let config = scene.combat.as_ref().unwrap();
        let battle = Battle::new(
            config,
            "mission_1",
            ["drag-check", "click-check"]
                .into_iter()
                .map(|uid| ArmyUnit {
                    uid: uid.into(),
                    type_id: 2001,
                })
                .collect(),
        )
        .unwrap();
        state.mission = Some(Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: config.views["mission_1"].camera,
            id: "drag-check".into(),
            opened: state.last_action_time,
            reward_eligible: false,
            battle,
        });
        for (width, height) in [(960, 640), (1920, 1080)] {
            for path in [
                "vertical",
                "sideways-first",
                "release-only",
                "horizontal-scroll",
                "click-placement",
            ] {
                let mut ui = Ui::new(&scene, &state, width, height).unwrap();
                let zone = config.missions["mission_1"]
                    .zones
                    .iter()
                    .find(|z| z.kind == 2)
                    .unwrap();
                let focus = scene
                    .projection
                    .project((zone.x + zone.w / 2) as f64, (zone.y + zone.h / 2) as f64);
                ui.camera.x = focus[0];
                ui.camera.y = focus[1];
                ui.camera.zoom = 1.;
                let view = ui.source_view(&scene, &state).unwrap();
                let hit = view
                    .hits
                    .iter()
                    .find(|h| h.action == SourceAction::Choose(0))
                    .unwrap();
                let start = [
                    (hit.rect[0] + hit.rect[2] / 2.) as i32,
                    (hit.rect[1] + hit.rect[3] / 2.) as i32,
                ];
                let scale = warzone_app_client::hud::scale(&ui.camera);
                let battle = &state.mission.as_ref().unwrap().battle;
                let end = (zone.x..zone.x + zone.w)
                    .flat_map(|x| (zone.y..zone.y + zone.h).map(move |y| [x, y]))
                    .filter(|&p| battle.placement_cell(config, p, 2001).is_some())
                    .map(|p| {
                        let screen = ui.camera.screen(
                            scene
                                .projection
                                .project(p[0] as f64 + 0.5, p[1] as f64 + 0.5),
                        );
                        [
                            (screen[0] - 2. * scale).round() as i32,
                            (screen[1] - 25. * scale).round() as i32,
                        ]
                    })
                    .find(|p| {
                        p[0] > 0
                            && p[0] < width as i32
                            && p[1] > 80
                            && (p[1] as f64)
                                < warzone_app_client::interface_battle::bottom_top(
                                    &scene, &ui.camera,
                                ) - 10.
                    })
                    .unwrap();
                let edge = |down, p: [i32; 2]| {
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
                };
                let motion = |p: [i32; 2]| Event::MouseMotion {
                    timestamp: 0,
                    window_id: 0,
                    which: 0,
                    mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                    x: p[0],
                    y: p[1],
                    xrel: 0,
                    yrel: 0,
                };
                if path == "click-placement" {
                    // Hovering before the first click lights only this card.
                    // Touch-emulated motion and leaving the window clear it.
                    let hover = |ui: &mut Ui, event| {
                        assert!(ui.event(event, &scene, &state).unwrap().is_none());
                        ui.source_view(&scene, &state)
                            .unwrap()
                            .draws
                            .into_iter()
                            .filter(|d| {
                                d.node
                                    .parents
                                    .iter()
                                    .any(|p| p == "source_deployment_hover")
                            })
                            .map(|d| d.node.id)
                            .collect::<Vec<_>>()
                    };
                    let idle = |which| Event::MouseMotion {
                        timestamp: 0,
                        window_id: 0,
                        which,
                        mousestate: sdl2::mouse::MouseState::from_sdl_state(0),
                        x: start[0],
                        y: start[1],
                        xrel: 0,
                        yrel: 0,
                    };
                    assert_eq!(
                        hover(&mut ui, idle(0)),
                        ["thumbnail_place_ground", "deployment_unit_2001"]
                    );
                    assert!(hover(&mut ui, idle(u32::MAX)).is_empty());
                    assert_eq!(hover(&mut ui, idle(0)).len(), 2);
                    assert!(
                        hover(
                            &mut ui,
                            Event::Window {
                                timestamp: 0,
                                window_id: 0,
                                win_event: sdl2::event::WindowEvent::Leave,
                            }
                        )
                        .is_empty()
                    );
                    let mut placed = state.clone();
                    let click = |ui: &mut Ui, at, state: &State| {
                        assert!(ui.event(edge(true, at), &scene, state).unwrap().is_none());
                        ui.event(edge(false, at), &scene, state).unwrap()
                    };
                    assert!(click(&mut ui, start, &placed).is_none());
                    let view = ui.source_view(&scene, &placed).unwrap();
                    assert!(
                        view.draws
                            .iter()
                            .any(|d| d.node.id == "deployment_unit_2001" && d.grayscale)
                    );
                    assert!(view.draws.iter().any(|d| d.node.id == "deployment_drag"));
                    assert!(!view.draws.iter().any(|d| d.node.id == "deployment_ghost"));
                    assert!(
                        click(&mut ui, [width as i32 / 2, height as i32 - 3], &placed).is_none()
                    );
                    assert!(ui.click_placement.is_none());
                    assert!(click(&mut ui, start, &placed).is_none());
                    let cells = (zone.x..zone.x + zone.w)
                        .flat_map(|x| (zone.y..zone.y + zone.h).map(move |y| [x, y]))
                        .filter(|&cell| battle.placement_cell(config, cell, 2001).is_some())
                        .map(|cell| {
                            (
                                cell,
                                ui.camera
                                    .screen(
                                        scene
                                            .projection
                                            .project(cell[0] as f64 + 0.5, cell[1] as f64 + 0.5),
                                    )
                                    .map(|p| p.round() as i32),
                            )
                        })
                        .filter(|&(_, [x, y])| {
                            x > 0
                                && x < width as i32
                                && y > 100
                                && f64::from(y)
                                    < warzone_app_client::interface_battle::bottom_top(
                                        &scene, &ui.camera,
                                    )
                                && !warzone_app_client::hud::blocks_point(&scene, &ui.camera, x, y)
                        })
                        .take(2)
                        .collect::<Vec<_>>();
                    assert_eq!(cells.len(), 2);
                    for (index, (cell, point)) in cells.into_iter().enumerate() {
                        // Desktop hover, then a touch with no intervening motion.
                        if index == 0 {
                            ui.event(motion(point), &scene, &placed).unwrap();
                            assert!(
                                ui.source_view(&scene, &placed)
                                    .unwrap()
                                    .draws
                                    .iter()
                                    .any(|d| d.node.id == "deployment_ghost")
                            );
                        }
                        assert!(
                            ui.event(edge(true, point), &scene, &placed)
                                .unwrap()
                                .is_none()
                        );
                        let view = ui.source_view(&scene, &placed).unwrap();
                        assert_eq!(view.deployment_ghost_cell, Some(cell));
                        assert!(
                            view.draws
                                .iter()
                                .any(|d| d.node.id == "deployment_ghost" && d.opacity == 128)
                        );
                        let portrait = view.draws.last().unwrap();
                        assert_eq!(portrait.node.id, "deployment_drag");
                        let [x, _, w, _] = portrait.node.rect;
                        assert!(x > point[0] as f64 || x + w < point[0] as f64);
                        let command = ui.event(edge(false, point), &scene, &placed).unwrap();
                        assert!(
                            matches!(command, Some(Command::Place(p, 2001)) if p == cell),
                            "{width}x{height}, {point:?}, {cell:?}: {command:?}"
                        );
                        assert!(
                            placed
                                .mission
                                .as_mut()
                                .unwrap()
                                .battle
                                .place(config, cell, 2001)
                                .unwrap()
                        );
                        placed.revision += 1;
                        ui.sync(&scene, &placed).unwrap();
                        // The newly occupied cell must not show a second model.
                        assert!(
                            !ui.source_view(&scene, &placed)
                                .unwrap()
                                .draws
                                .iter()
                                .any(|d| d.node.id == "deployment_ghost")
                        );
                        assert_eq!(
                            ui.click_placement.is_some(),
                            placed.mission.as_ref().unwrap().battle.available(2001) > 0
                        );
                    }
                    continue;
                }
                assert!(
                    ui.event(edge(true, start), &scene, &state)
                        .unwrap()
                        .is_none()
                );
                if matches!(path, "sideways-first" | "horizontal-scroll") {
                    ui.event(motion([start[0] + 20, start[1]]), &scene, &state)
                        .unwrap();
                }
                if matches!(path, "vertical" | "sideways-first") {
                    ui.event(motion(end), &scene, &state).unwrap();
                    let view = ui.source_view(&scene, &state).unwrap();
                    assert_eq!(
                        view.deployment_ghost_cell,
                        Some(warzone_app_client::interface_battle::drop_cell(
                            &scene, &ui.camera, end
                        ))
                    );
                    assert!(
                        view.draws
                            .iter()
                            .any(|d| d.node.id == "deployment_ghost" && d.opacity == 128)
                    );
                    let portrait = view.draws.last().unwrap();
                    assert_eq!(portrait.node.id, "deployment_drag");
                    let [x, y, w, h] = portrait.node.rect;
                    assert!((x + w * 0.5 - end[0] as f64).abs() < 0.01);
                    assert!((y + h * 0.5 - end[1] as f64).abs() < 0.01);
                }
                let release = if path == "horizontal-scroll" {
                    [start[0] + 40, start[1]]
                } else {
                    end
                };
                let command = ui.event(edge(false, release), &scene, &state).unwrap();
                if path == "horizontal-scroll" {
                    assert!(command.is_none());
                } else {
                    assert!(
                        matches!(command, Some(Command::Place(_, 2001))),
                        "{path} at {width}x{height}: {command:?}"
                    );
                }
            }
        }
    }
}
