//! Spectator playback is deliberately separate from tactical command handling.
//! The private scene owns the historical raid definitions, never the live save.
use super::tactical::BattleFrame;
use crate::{Input, render};
use sdl2::{event::Event, keyboard::Keycode, mouse::MouseButton, render::Canvas, video::Window};
use std::{collections::BTreeMap, time::Instant};
use warzone_app_client::{
    Camera, Scene,
    battle::{Battle, Unit},
    battle_motion::{Playback, SoundCue},
    online::{
        self,
        replay::{Control, Controls, Recording, Step},
    },
};

pub struct Replay {
    pub camera: Camera,
    source: Scene,
    map: Scene,
    battle: Battle,
    initial: Vec<Unit>,
    attacker_models: BTreeMap<String, String>,
    steps: Vec<Step>,
    defender_won: bool,
    input: Input,
    pressed: Option<Control>,
    released: Option<(Control, Instant)>,
    inspected: Option<String>,
    controls: Controls,
    motion: Option<Playback>,
    health_numbers: render::HealthNumbers,
    clock: Instant,
    seconds: f64,
    elapsed: f64,
}

impl Replay {
    pub fn new(
        scene: &Scene,
        recording: Recording,
        viewport: &Camera,
        language: u32,
    ) -> Result<Self, String> {
        let Recording {
            mission,
            attacker_models,
            units,
            steps,
            defender_won,
        } = recording;
        let mut source = scene.clone();
        online::install_raid(&mut source, mission)?;
        let combat = source.combat.as_ref().ok_or("Missing raid data")?;
        let mut battle = Battle::new(combat, online::RAID, vec![])?;
        battle.units = units.clone();
        let map = battle.render_replay_scene(&source, &attacker_models)?;
        let mut camera = Camera {
            x: map.camera[0],
            y: map.camera[1],
            zoom: map.camera[2] * warzone_app_client::browser::zoom_factor(),
            ..viewport.clone()
        };
        // Fit both armies above the playback bar, including the outermost landing tile.
        let mut bounds = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        let offset = f64::from(warzone_app_client::battle::OFFSET);
        // Old archives can include the entire forest and peripheral
        // crystal deposits. Frame combatants rather than terrain.
        for u in units
            .iter()
            .filter(|u| u.kind == "unit" || (u.kind == "building" && !matches!(u.id, 1026 | 1028)))
        {
            let [x, y] = map.projection.project(u.x - offset, u.y - offset);
            bounds = [
                bounds[0].min(x),
                bounds[1].min(y),
                bounds[2].max(x),
                bounds[3].max(y),
            ];
        }
        if bounds[0].is_finite() {
            let [left, top, right, bottom] = bounds;
            let scale = warzone_app_client::hud::scale(&camera);
            camera.zoom = (camera.width as f64 / (right - left + 300.))
                .min((camera.height as f64 - 94. * scale) / (bottom - top + 250.))
                .clamp(
                    0.12 * warzone_app_client::browser::zoom_factor(),
                    scale * 0.52,
                );
            camera.x = (left + right) * 0.5;
            camera.y = (top + bottom) * 0.5 - 40. + 12. * scale / camera.zoom;
        }
        let total = steps.len();
        Ok(Self {
            camera,
            source,
            map,
            battle,
            initial: units,
            attacker_models,
            steps,
            defender_won,
            input: Input::default(),
            pressed: None,
            released: None,
            inspected: None,
            controls: Controls {
                turn: 0,
                total,
                paused: total == 0,
                speed: 1,
                result: (total == 0).then_some(defender_won),
                language,
            },
            motion: None,
            health_numbers: Default::default(),
            clock: Instant::now(),
            seconds: 0.,
            elapsed: 0.,
        })
    }

    pub fn cancel_pointer(&mut self) {
        self.input.drag = None;
        self.pressed = None;
        self.released = None;
    }

    fn frame(&self) -> BattleFrame<'_> {
        BattleFrame {
            map: &self.map,
            camera: &self.camera,
            motion: self.motion.as_ref().map(|m| (m, self.elapsed)),
            inspection_time: Some(self.seconds),
        }
    }

    fn inspect(&mut self, x: i32, y: i32) {
        self.inspected = self
            .pick_object(x, y)
            .map(|i| self.map.entities[i].uid.clone());
    }

    fn pick_object(&self, x: i32, y: i32) -> Option<usize> {
        let frame = self.frame();
        let screen = [x as f64, y as f64];
        // Inspect both armies. A soldier in front of a building wins the tap.
        let pick = |units_only: bool| {
            frame.pick(screen, |e| {
                (e.kind == "unit" || !units_only && matches!(e.kind.as_str(), "building" | "decor"))
                    && self.battle.index(&e.uid).is_some_and(|i| {
                        let u = &self.battle.units[i];
                        u.hp > 0 && !u.damaged && !u.passable_decor()
                    })
                    && !frame
                        .motion
                        .and_then(|(m, t)| m.sample(&e.uid, t))
                        .is_some_and(|p| p.hidden())
            })
        };
        pick(true).or_else(|| pick(false))
    }

    fn highlighted(&self) -> Option<Control> {
        self.pressed.or_else(|| {
            self.released
                .filter(|(_, t)| t.elapsed().as_millis() < 120)
                .map(|(button, _)| button)
        })
    }

    fn overlay(&self) -> warzone_app_client::interface::View {
        let mut v = self
            .controls
            .overlay(&self.source, &self.camera, self.highlighted());
        let controls = v.draws.len();
        self.frame().health(
            &mut v,
            &self.source,
            &self.battle,
            self.inspected.as_deref(),
            None,
            warzone_app_client::browser::show_wounded_health(),
        );
        // Keep playback controls above the world tooltips.
        v.draws.rotate_left(controls);
        v.draw_direct = true;
        v
    }

    // Seek between committed positions. Rebuild only the unit array, then draw
    // once, so skipping backwards never queues old animations or sound effects.
    fn seek(&mut self, target: usize) -> Result<(), String> {
        self.battle.units.clone_from(&self.initial);
        for step in &self.steps[..target] {
            step.apply(&mut self.battle.units)?;
        }
        self.map = self
            .battle
            .render_replay_scene(&self.source, &self.attacker_models)?;
        self.motion = None;
        self.health_numbers = Default::default();
        self.elapsed = 0.;
        self.controls.turn = target;
        self.controls.result = (target == self.steps.len()).then_some(self.defender_won);
        self.controls.paused = true;
        Ok(())
    }

    fn command(&mut self, control: Control) -> Result<Control, String> {
        match control {
            Control::Exit => return Ok(control),
            Control::Previous => self.seek(self.controls.turn.saturating_sub(1))?,
            Control::Next => {
                let between = self
                    .motion
                    .as_ref()
                    .is_none_or(|m| self.elapsed >= m.duration.max(0.25));
                self.seek((self.controls.turn + usize::from(between)).min(self.steps.len()))?;
            }
            Control::Speed => {
                self.controls.speed = match self.controls.speed {
                    1 => 2,
                    2 => 4,
                    _ => 1,
                }
            }
            Control::Play => {
                if self.controls.result.is_some() && !self.steps.is_empty() {
                    self.seek(0)?;
                }
                self.controls.paused = !self.controls.paused;
            }
        }
        self.clock = Instant::now();
        Ok(control)
    }

    pub fn event(&mut self, event: Event) -> Result<Option<Control>, String> {
        match event {
            Event::KeyDown {
                keycode: Some(k),
                repeat: false,
                ..
            } => {
                let command = match k {
                    Keycode::Escape => Some(Control::Exit),
                    Keycode::Space => Some(Control::Play),
                    Keycode::Left => Some(Control::Previous),
                    Keycode::Right => Some(Control::Next),
                    _ => None,
                };
                if let Some(command) = command {
                    return self.command(command).map(Some);
                }
            }
            Event::MouseButtonDown {
                x,
                y,
                mouse_btn: MouseButton::Left,
                ..
            } => {
                self.released = None;
                self.pressed = Controls::hit(&self.camera, x, y);
                if self.pressed.is_some() {
                    self.input.drag = None;
                    return Ok(None);
                }
            }
            Event::MouseMotion { x, y, .. } if self.pressed.is_some() => {
                if Controls::hit(&self.camera, x, y) != self.pressed {
                    self.cancel_pointer();
                }
                return Ok(None);
            }
            Event::MouseButtonUp {
                x,
                y,
                mouse_btn: MouseButton::Left,
                ..
            } => {
                if let Some(button) = self.pressed.take() {
                    if Some(button) == Controls::hit(&self.camera, x, y) {
                        self.released = Some((button, Instant::now()));
                        return self.command(button).map(Some);
                    }
                    return Ok(None);
                }
                if let Some((sx, sy, false)) = self.input.drag.take()
                    && (x - sx).abs() + (y - sy).abs() <= crate::input_events::slop(5)
                    && Controls::hit(&self.camera, x, y).is_none()
                {
                    self.inspect(x, y);
                }
                return Ok(None);
            }
            _ => {}
        }
        self.input.event(event, &mut self.camera, &self.map);
        Ok(None)
    }

    pub fn tick(&mut self) -> Result<Vec<SoundCue>, String> {
        let now = Instant::now();
        let dt = (now - self.clock).as_secs_f64().min(0.25);
        self.clock = now;
        self.advance(dt)
    }

    fn advance(&mut self, dt: f64) -> Result<Vec<SoundCue>, String> {
        if self.controls.paused {
            return Ok(vec![]);
        }
        let delta = dt * self.controls.speed as f64;
        self.seconds += delta;
        self.elapsed += delta;
        let mut sounds = vec![];
        let mut gap = self.elapsed;
        if let Some(motion) = &mut self.motion {
            motion.sounds.retain(|cue| {
                if cue.at <= self.elapsed {
                    sounds.push(cue.clone());
                    false
                } else {
                    true
                }
            });
            gap -= motion.duration.max(0.25);
            if gap < 0. {
                return Ok(sounds);
            }
            // Keep the visual tail alive in the gap between turns. At the end
            // of a replay let the last casualty fade before freezing the view.
            if self.elapsed >= motion.visual_duration() {
                self.motion = None;
                self.elapsed = gap;
            }
        }
        if let Some(step) = self.steps.get(self.controls.turn) {
            if gap >= 0.35 {
                step.apply(&mut self.battle.units)?;
                let after = self
                    .battle
                    .render_replay_scene(&self.source, &self.attacker_models)?;
                let mut playback = Playback::new(
                    &self.map,
                    &after,
                    self.source.combat.as_ref().unwrap(),
                    &step.events,
                );
                self.health_numbers
                    .add(playback.take_health_changes(), self.seconds);
                if let Some(previous) = self.motion.take() {
                    playback.inherit_fades(previous, self.elapsed, &after);
                }
                self.motion = Some(playback);
                self.map = after;
                self.controls.turn += 1;
                self.elapsed = 0.;
            }
        } else if self.motion.is_none() {
            self.controls.result = Some(self.defender_won);
            self.controls.paused = true;
        }
        Ok(sounds)
    }

    pub fn draw(
        &self,
        art: &mut render::Art,
        canvas: &mut Canvas<Window>,
    ) -> Result<usize, String> {
        let mut overlay = self.overlay();
        let health = BattleFrame::take_health_layer(&mut overlay);
        art.draw(
            canvas,
            super::MapView {
                source: &self.source,
                world: &self.map,
            },
            &self.camera,
            self.seconds,
            None,
            render::Hud {
                inspected: self.inspected.as_deref(),
                health_numbers: self
                    .controls
                    .result
                    .is_none()
                    .then_some((&self.health_numbers, self.seconds)),
                original: Some(&overlay),
                world_markers: health.as_ref(),
                motion: self.motion.as_ref().map(|m| (m, self.elapsed)),
                landing_effects: None,
                dragged_uid: None,
                tactical: true,
                pvp: true,
                navigation: None,
                zones: None,
                preview: None,
                editing: false,
                resources: &BTreeMap::new(),
                energy: String::new(),
                values: None,
                quests: None,
                detail: "",
                action: "",
                message: "",
            },
        )
    }
}

#[test]
fn spectator_replay_pauses_seeks_restarts_and_does_not_replace_the_live_raid() {
    use warzone_app_client::{battle::VisualEvent, online_delta::JsonDelta};
    let scene =
        Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let config = scene.combat.as_ref().unwrap();
    let mut mission = (*config.missions["pvptutorial_1"]).clone();
    mission.mission = online::RAID.into();
    mission.mission_id = online::RAID_ID;
    mission.opponent = Some(
        serde_json::from_value(serde_json::json!({
            "name":"Replay defender","level":5,"resources":[0,0,0],"honor":[0,0,0,0]
        }))
        .unwrap(),
    );
    let mut units = Battle::new(config, "pvptutorial_1", vec![]).unwrap().units;
    let i = units.iter().position(|u| u.kind == "unit").unwrap();
    units[i].id = 2005;
    units[i].enemy = false;
    units[i].own = true;
    units[i].profile = None;
    let upgraded = "bs_units_010_scout_03";
    let mut moved = units.clone();
    moved[i].x += 1.;
    let unit = &units[i];
    let cell = [unit.x as i32, unit.y as i32];
    let steps = vec![
        Step {
            units: JsonDelta::between(
                &serde_json::to_value(&units).unwrap(),
                &serde_json::to_value(&moved).unwrap(),
            ),
            events: vec![VisualEvent::Move {
                uid: unit.uid.clone(),
                route: vec![cell, [cell[0] + 1, cell[1]]],
            }],
        },
        Step {
            units: None,
            events: vec![],
        },
    ];
    let movie = Recording {
        mission,
        attacker_models: BTreeMap::from([(unit.uid.clone(), upgraded.into())]),
        units,
        steps,
        defender_won: true,
    };
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let mut viewer = Replay::new(&scene, movie, &camera, 1).unwrap();
    assert!(
        !scene
            .combat
            .as_ref()
            .unwrap()
            .missions
            .contains_key(online::RAID)
    );
    let actor = viewer
        .map
        .entities
        .iter()
        .find(|e| e.uid == moved[i].uid)
        .unwrap();
    let check_model = |v: &Replay| {
        let entity = v
            .map
            .entities
            .iter()
            .find(|e| e.uid == moved[i].uid)
            .unwrap();
        assert_eq!(entity.archived["visual_model"], upgraded);
        assert!(v.battle.units[i].profile.is_none());
    };
    check_model(&viewer);
    let [x, y] = viewer
        .camera
        .screen(viewer.map.projection.project(actor.x, actor.y));
    assert!((0. ..960.).contains(&x) && (0. ..540.).contains(&y));
    assert!(
        viewer.camera.zoom > 0.3,
        "the forest must not shrink the battle"
    );
    let tap = |v: &mut Replay, x: i32, y: i32| {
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
            assert!(v.event(event).unwrap() != Some(Control::Exit));
        }
    };
    assert!(viewer.overlay().retained_unit_health);
    tap(&mut viewer, x.round() as i32, y.round() as i32);
    assert_eq!(viewer.inspected.as_deref(), Some(moved[i].uid.as_str()));
    let selected = viewer.overlay();
    assert!(
        selected
            .draws
            .iter()
            .any(|d| d.node.id == "health_txt" && d.node.text == moved[i].hp.to_string())
    );
    assert!(selected.draws.iter().any(|d| d.node.id == "caption_txt"));
    if moved[i].attack > 0 {
        assert!(
            selected
                .draws
                .iter()
                .any(|d| d.node.id == "attack_txt" && d.node.text == moved[i].attack.to_string())
        );
    }
    assert!(selected.retained_battle_selection && selected.battle_route.is_empty());
    assert_eq!(viewer.controls.turn, 0);
    viewer.advance(0.4).unwrap();
    assert!(viewer.motion.is_some());
    check_model(&viewer);
    assert_eq!(viewer.controls.turn, 1);
    let [left, top, w, h] = viewer
        .overlay()
        .draws
        .iter()
        .filter(|d| d.node.id == "replay_control")
        .nth(1)
        .unwrap()
        .node
        .rect;
    tap(&mut viewer, (left + w / 2.) as i32, (top + h / 2.) as i32);
    assert!(viewer.controls.paused && viewer.highlighted() == Some(Control::Play));
    assert_eq!(viewer.inspected.as_deref(), Some(moved[i].uid.as_str()));
    // Select a visible building on the paused map without changing the historical position.
    let sites: Vec<_> = viewer
        .map
        .entities
        .iter()
        .filter(|e| e.kind == "building")
        .map(|e| {
            viewer
                .camera
                .screen(viewer.map.projection.project(e.x + 0.1, e.y + 0.1))
        })
        .collect();
    assert!(sites.into_iter().any(|[x, y]| {
        if !(0. ..960.).contains(&x) || !(0. ..540.).contains(&y) {
            return false;
        }
        tap(&mut viewer, x.round() as i32, y.round() as i32);
        viewer.overlay().draws.iter().any(|d| {
            d.node.id == "health_txt"
                && d.node.parents.iter().any(|p| p == "source_building_health")
        })
    }));
    assert_eq!(viewer.controls.turn, 1);
    let elapsed = viewer.seconds;
    assert!(viewer.advance(1.).unwrap().is_empty());
    assert_eq!(viewer.seconds, elapsed);
    viewer.command(Control::Previous).unwrap();
    check_model(&viewer);
    assert_eq!(viewer.battle.units[i].x, cell[0] as f64);
    viewer.command(Control::Next).unwrap();
    assert_eq!(viewer.battle.units[i].x, moved[i].x);
    viewer.command(Control::Next).unwrap();
    assert_eq!(viewer.controls.result, Some(true));
    viewer.command(Control::Play).unwrap();
    check_model(&viewer);
    assert_eq!(viewer.controls.turn, 0);
    viewer.command(Control::Speed).unwrap();
    viewer.advance(0.2).unwrap();
    assert_eq!(viewer.controls.turn, 1);
    for (width, height) in [(360, 720), (960, 640), (1920, 1080)] {
        viewer.camera.width = width;
        viewer.camera.height = height;
        let overlay = viewer
            .controls
            .overlay(&viewer.source, &viewer.camera, None);
        assert!(
            overlay
                .draws
                .iter()
                .any(|d| d.node.id == "replay_status" && d.node.text == "Ход 1/2")
        );
        assert!(
            !overlay
                .draws
                .iter()
                .any(|d| matches!(d.node.id.as_str(), "replay_progress" | "replay_track"))
        );
        let buttons = overlay
            .draws
            .iter()
            .filter(|d| d.node.id == "replay_control")
            .collect::<Vec<_>>();
        assert_eq!(buttons.len(), 5);
        for (button, control) in buttons.iter().zip([
            Control::Previous,
            Control::Play,
            Control::Next,
            Control::Speed,
            Control::Exit,
        ]) {
            let [x, y, w, h] = button.node.rect;
            assert!(x >= 0. && y >= 0. && x + w <= width as f64 && y + h <= height as f64);
            assert!(
                Controls::hit(&viewer.camera, (x + w / 2.) as i32, (y + h / 2.) as i32)
                    == Some(control)
            );
        }
    }
    assert!(viewer.command(Control::Exit).unwrap() == Control::Exit);
    assert!(
        !scene
            .combat
            .as_ref()
            .unwrap()
            .missions
            .contains_key(online::RAID)
    );
}
