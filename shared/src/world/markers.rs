//! Original SP production/construction overlays, drawn between world and HUD.
use crate::{
    Camera, Scene,
    interface::{Action, Hit, View},
    production::{Entities, State, number},
    unit_recovery::HOSPITAL,
};

use std::collections::{BTreeMap, BTreeSet};

mod recovery;

pub(crate) const CLOCK_TEXTURE: &str =
    "assets/bcm_gui_maptooltips_building_withitem_clock_icon.png";
pub(crate) const HOSPITAL_Y: f64 = -55.;

impl State {
    /// Special buildings share their first-tap busy state with the map clock.
    /// A casualty awaiting payment does not use a hospital slot.
    pub fn facility_deadline(&self, scene: &Scene, id: u32) -> Option<i64> {
        match id {
            crate::truce::MID => Some(self.truce_until()).filter(|&t| t > 0),
            HOSPITAL if crate::unit_recovery::hospital_enabled(scene) => self
                .entities
                .iter()
                .filter(|(_, patient)| crate::unit_recovery::paid(patient))
                .filter_map(|(uid, _)| self.unit_recovery_timer(uid))
                .map(|(_, _, end)| end)
                .max(),
            _ => None,
        }
    }

    pub fn facility_busy(&self, scene: &Scene, id: u32, now: i64) -> bool {
        self.facility_deadline(scene, id)
            .is_some_and(|end| end > now)
    }

    pub fn building_timers_hidden(&self) -> bool {
        self.systems.as_ref().is_some_and(|s| {
            s.preferences
                .get("hideBuildingTimers")
                .and_then(|v| v.as_bool())
                == Some(true)
        })
    }

    pub fn unit_timers_hidden(&self) -> bool {
        self.systems.as_ref().is_some_and(|s| {
            s.preferences
                .get("hideUnitTimers")
                .and_then(|v| v.as_bool())
                == Some(true)
        })
    }

    pub(crate) fn set_timer_preference(
        &self,
        scene: &Scene,
        key: &str,
        hidden: bool,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let mut next = self.clone();
        next.systems
            .as_mut()
            .ok_or(msg!(markers.missing_player_settings; self.language_id()))?
            .preferences
            .insert(key.into(), hidden.into());
        next.validate_transition(scene, authoritative)?;
        let message = if hidden {
            msg!(markers.timers_hidden; self.language_id())
        } else {
            msg!(markers.timers_visible; self.language_id())
        };
        Ok((next, message.into()))
    }
}

/// SceneObject.iconMargin, source logical points. Horizontal margin is not
/// zoomed; Building.moveTooltip multiplies the vertical margin by world zoom.
pub fn margin(id: u32) -> [f64; 2] {
    match crate::construction::source_building(id) {
        1005 => [0., -25.],
        1006 => [-15., -35.],
        1016..=1018 | 1035 => [-15., -25.],
        1000
        | 1003
        | 1007
        | 1010
        | crate::tuning::facility::ACADEMY
        | crate::tuning::facility::RESEARCH_CENTER
        | 1026
        | 1027
        | 1034
        | crate::truce::MID => [0., -30.],
        1021 | 1022 | 1036 | 2000..=2999 => [0., -20.],
        _ => [0., 0.],
    }
}
pub fn timer(scene: &Scene, n: i64) -> String {
    let n = n.max(0);
    if n >= 86400 {
        format!(
            "{} {} {:02}:{:02}",
            n / 86400,
            crate::interface::lang(scene, "#days_short2", msg!(lab.d, ru)),
            n / 3600 % 24,
            n / 60 % 60
        )
    } else if n >= 3600 {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    } else {
        format!("{}:{:02}", n / 60, n % 60)
    }
}
#[cfg(test)]
#[test]
fn countdown_switches_to_days_at_midnight() {
    let scene =
        Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    assert_eq!(timer(&scene, 86_399), "23:59:59");
    assert_eq!(timer(&scene, 86_400), "1 д 00:00");
    assert_eq!(timer(&scene, 431_968), "4 д 23:59");
}

struct Work {
    ends: i64,
    ready_at: Option<i64>,
    ready_key: &'static str,
    ready_item: Option<u32>,
    caption: String,
    icon: Option<(u32, f64)>,
}
impl Work {
    fn ready(&self, now: i64) -> bool {
        self.ready_at.is_some_and(|at| now >= at)
    }
}

fn work(
    scene: &Scene,
    state: &State,
    uid: &str,
    e: &serde_json::Value,
    with_caption: bool,
) -> Option<Work> {
    if e["isDeleted"] == true || e["isInBattle"] == true {
        return None;
    }
    let id = number(e, "type") as u32;
    // Readiness probes need no localized text or formatting.
    let caption = || {
        if with_caption {
            scene.item_name(id, "").to_owned()
        } else {
            String::new()
        }
    };
    let status = number(e, "state");
    if status == 0
        && scene
            .lifecycle
            .as_ref()
            .is_some_and(|c| c.repairs.contains_key(&id))
    {
        return Some(Work {
            ends: 0,
            ready_at: Some(0),
            ready_key: "world_ready_repair",
            ready_item: None,
            caption: caption(),
            icon: None,
        });
    }
    if [1, 2].contains(&status)
        && scene
            .construction
            .as_ref()
            .is_some_and(|c| c.buildings.contains_key(&id))
    {
        let end = number(e, "buildStartTime").saturating_add(number(e, "buildTotalTime"));
        return Some(Work {
            ends: end,
            ready_at: Some(end),
            ready_key: "world_ready_building",
            ready_item: None,
            caption: caption(),
            icon: None,
        });
    }
    if status != 3 {
        return None;
    }
    if let Some(ends) = state.facility_deadline(scene, id) {
        return Some(Work {
            ends,
            ready_at: None,
            ready_key: "",
            ready_item: None,
            caption: caption(),
            icon: None,
        });
    }
    if !crate::unit_recovery::hospital_enabled(scene)
        && let Some((unit, _, end)) = state.facility_recovery_timer(uid)
    {
        return Some(Work {
            ends: end,
            ready_at: None,
            ready_key: "",
            ready_item: None,
            caption: if with_caption {
                scene.item_name(unit, msg!(ui.unit, ru)).into()
            } else {
                String::new()
            },
            icon: None,
        });
    }
    if number(e, "productionType") == 0 {
        return None;
    }
    let recipe = number(e, "productionType") as u32;
    let started = number(e, "productionStartTime");
    if id == crate::tuning::facility::ACADEMY {
        let r = scene.upgrades.as_ref()?.items.get(&recipe)?;
        let ends =
            started.saturating_add(state.study_seconds(uid, recipe, started, u64::MAX).ok()?);
        return Some(Work {
            ends,
            ready_at: Some(ends.saturating_add(1)),
            ready_key: "world_ready_upgrade",
            ready_item: None,
            caption: if with_caption {
                crate::interface::lang(scene, &format!("#upgrade_{recipe}"), &r.name).into()
            } else {
                String::new()
            },
            icon: Some((recipe, f32::from_bits(0x3ee66666) as f64)),
        });
    }
    if id == crate::tuning::facility::RESEARCH_CENTER {
        let r = scene.research.as_ref()?.items.get(&recipe)?;
        let ends =
            started.saturating_add(state.study_seconds(uid, recipe, started, u64::MAX).ok()?);
        return Some(Work {
            ends,
            ready_at: Some(ends.saturating_add(1)),
            ready_key: "world_ready_research",
            ready_item: None,
            caption: if with_caption {
                crate::interface::lang(scene, &format!("#research_{recipe}"), &r.name).into()
            } else {
                String::new()
            },
            icon: Some((recipe, f32::from_bits(0x3f19999a) as f64)),
        });
    }
    if let Some(r) = state.workshop_choice(scene, uid, 0) {
        let ends = started.saturating_add(r.seconds);
        let training_marker = match r.output {
            2005 => "world_ready_commandos",
            2017 => "world_ready_sniper",
            2009 => "world_ready_bmp",
            2015 => "world_ready_artillery",
            2011 => "world_ready_tank",
            _ => "",
        };
        return Some(Work {
            ends,
            ready_at: Some(ends.saturating_add(1)),
            ready_key: if r.unit() {
                if !training_marker.is_empty()
                    && scene
                        .interface
                        .as_ref()
                        .is_some_and(|ui| ui.symbols.contains_key(training_marker))
                {
                    training_marker
                } else if id == 1006 {
                    "world_ready_jeep"
                } else {
                    "world_ready_unit"
                }
            } else {
                "world_ready_material"
            },
            ready_item: (!r.unit()).then_some(r.output),
            caption: if !with_caption {
                String::new()
            } else {
                scene.item_name(r.output, &r.name).into()
            },
            icon: if r.unit() {
                None
            } else {
                Some((recipe, f32::from_bits(0x3f333333) as f64))
            },
        });
    }
    let ec = scene.economy.as_ref()?;
    let r = state
        .order_terms(uid, recipe, started, u64::MAX)
        .ok()?
        .recipes
        .get(&recipe)
        .filter(|r| {
            ec.buildings
                .get(&id)
                .is_some_and(|b| b.recipes.contains(&r.id))
        })?;
    let ends = started.saturating_add(r.seconds);
    let key = if r.outputs.contains_key("iron") {
        "world_ready_iron"
    } else if r.outputs.contains_key("fuel") {
        "world_ready_fuel"
    } else {
        "world_ready_playMoney"
    };
    Some(Work {
        ends,
        ready_at: Some(ends.saturating_add(1)),
        ready_key: key,
        ready_item: None,
        caption: caption(),
        icon: None,
    })
}
#[derive(Clone, Copy)]
struct Gather {
    at_ms: i64,
    duration_ms: i64,
    repair: bool,
}

struct MarkerState {
    revision: u64,
    entities: Entities,
    language: u32,
    resources: [i64; 2],
    blocked: BTreeSet<String>,
    work: BTreeMap<String, Work>,
    gathers: BTreeMap<String, Gather>,
}

// Training can also run out of land even with spare population. All trained
// units occupy a single tile, so one search covers every camp and factory.
fn unit_space(scene: &Scene, state: &State, unit: u32) -> bool {
    let Ok(plots) = state.owned_plots() else {
        return true;
    };
    let placement = super::PlacementCheck::new(state, scene);
    plots
        .into_iter()
        .flat_map(super::plot_cells)
        .any(|[x, y]| placement.check(unit, "", x, y, super::SW).is_ok())
}

impl MarkerState {
    fn resources(state: &State) -> [i64; 2] {
        ["fuel", "iron"].map(|k| state.resources.get(k).copied().unwrap_or(0))
    }

    fn new(scene: &Scene, state: &State) -> Self {
        let gathers = gather_jobs(state);
        let mut blocked = BTreeSet::new();
        let mut space = None;
        let work = state
            .entities
            .iter()
            .filter(|(uid, _)| !gathers.contains_key(*uid))
            .filter_map(|(uid, entity)| {
                let job = work(scene, state, uid, entity, true)?;
                let recipe = number(entity, "productionType") as u32;
                let training = scene
                    .workshop
                    .as_ref()
                    .and_then(|c| c.recipes.get(&recipe))
                    .filter(|r| r.unit());
                if (training.is_some()
                    || matches!(job.ready_key, "world_ready_fuel" | "world_ready_iron"))
                    && (state.collection_limit(scene, uid).is_some()
                        || training.is_some_and(|r| {
                            !*space.get_or_insert_with(|| unit_space(scene, state, r.output))
                        }))
                {
                    blocked.insert(uid.clone());
                }
                Some((uid.clone(), job))
            })
            .collect();
        Self {
            revision: state.revision,
            entities: state.entities.clone(),
            language: state.language_id(),
            resources: Self::resources(state),
            blocked,
            work,
            gathers,
        }
    }

    fn matches(&self, state: &State) -> bool {
        self.revision == state.revision
            && self.entities.same_allocation(&state.entities)
            && self.language == state.language_id()
            && self.resources == Self::resources(state)
    }
}

#[derive(Default)]
pub struct Playback {
    markers: Option<MarkerState>,
    started: BTreeMap<String, f64>,
    gathers: BTreeMap<String, (i64, f64)>,
    next_ready: Option<i64>,
    last_now: Option<i64>,
}
impl Playback {
    pub fn update(&mut self, scene: &Scene, state: &State, now: i64, seconds: f64) {
        self.update_ms(scene, state, now * 1000, seconds);
    }
    pub fn update_ms(&mut self, scene: &Scene, state: &State, now_ms: i64, seconds: f64) {
        let now = now_ms / 1000;
        let changed = self.markers.as_ref().is_none_or(|m| !m.matches(state));
        let backwards = self.last_now.replace(now).is_some_and(|old| now < old);
        if changed {
            let markers = MarkerState::new(scene, state);
            self.gathers
                .retain(|uid, _| markers.gathers.contains_key(uid));
            for (uid, job) in &markers.gathers {
                let elapsed = now_ms.saturating_sub(job.at_ms).max(0) as f64 / 1000.;
                let start = self
                    .gathers
                    .entry(uid.clone())
                    .or_insert((job.at_ms, seconds - elapsed));
                if start.0 != job.at_ms {
                    *start = (job.at_ms, seconds - elapsed);
                }
            }
            self.markers = Some(markers);
        }
        if changed || backwards || self.next_ready.is_some_and(|at| now >= at) {
            let work = &self.markers.as_ref().unwrap().work;
            self.started
                .retain(|uid, _| work.get(uid).is_some_and(|job| job.ready(now)));
            self.next_ready = None;
            for (uid, job) in work {
                if let Some(at) = job.ready_at {
                    if now >= at {
                        if !self.started.contains_key(uid) {
                            self.started.insert(uid.clone(), seconds);
                        }
                    } else {
                        self.next_ready = Some(self.next_ready.map_or(at, |old| old.min(at)));
                    }
                }
            }
        }
    }
    pub fn offset(&self, uid: &str, seconds: f64) -> f64 {
        let Some(start) = self.started.get(uid) else {
            return 0.;
        };
        let phase = (seconds - start).max(0.) % 2.;
        // createIconFinish/createIconRepair: SPTween1s, linear, loop2. Source
        // SPTween.advanceTime reverses alternate loops. Position0 ->10 ->0.
        10. * if phase <= 1. { phase } else { 2. - phase }
    }
    // Vertical translations shared by all OK hint sprites, in twips.
    // The exported first frame is the lowest point of the cycle.
    fn ready_offset(&self, uid: &str, seconds: f64) -> f64 {
        self.started.get(uid).map_or(0., |start| {
            // Keep the 10 point vertical envelope used by the base layout.
            10. - Self::hint_rise(seconds - start)
        })
    }

    fn hint_rise(elapsed: f64) -> f64 {
        Self::hint_sample((elapsed.max(0.) * 24.) as usize)
    }

    // Only the two-line recovery labels need motion between the 24 Hz
    // source samples. Preserve the discrete playback for the other hints.
    fn recovery_rise(elapsed: f64) -> f64 {
        let phase = elapsed.max(0.) * 24.;
        let frame = phase as usize;
        let start = Self::hint_sample(frame);
        let end = Self::hint_sample(frame.wrapping_add(1));
        start + (end - start) * phase.fract()
    }

    fn hint_sample(frame: usize) -> f64 {
        const Y: [i16; 50] = [
            0, 17, 32, 46, 59, 71, 83, 94, 104, 114, 124, 133, 142, 150, 157, 165, 171, 178, 183,
            188, 193, 197, 199, 199, 200, 199, 199, 198, 194, 189, 185, 179, 174, 167, 160, 153,
            145, 136, 127, 118, 108, 98, 87, 76, 65, 53, 40, 27, 14, 0,
        ];
        f64::from(Y[frame % Y.len()]) / 20.
    }

    fn gather_elapsed(&self, uid: &str, seconds: f64, fallback: f64) -> f64 {
        self.gathers
            .get(uid)
            .map_or(fallback, |(_, at)| (seconds - at).max(0.))
    }
}
pub fn build(scene: &Scene, state: &State, camera: &Camera, now: i64) -> View {
    build_animated(scene, state, camera, now, None, 0.)
}
/// Building.onTouch uses the same strict production / inclusive construction
/// boundary as the marker. Progress tooltips themselves are setTouchable0.
pub fn is_ready(scene: &Scene, state: &State, uid: &str, now: i64) -> bool {
    !state.gathering(uid)
        && state
            .entities
            .get(uid)
            .and_then(|e| work(scene, state, uid, e, false))
            .is_some_and(|w| w.ready(now))
}
pub fn build_animated(
    scene: &Scene,
    state: &State,
    camera: &Camera,
    now: i64,
    playback: Option<&Playback>,
    seconds: f64,
) -> View {
    build_selected(scene, state, camera, now, playback, seconds, None)
}

/// Hints 109 and 113 have the same registration and vertical motion. Place
/// their tips above the home tile, keeping the hit area on the moving frame.
pub(crate) fn resume_unit_hint(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    uid: &str,
    anchor: [f64; 2],
    seconds: f64,
) -> Option<()> {
    let node = hint_node(
        scene,
        camera,
        uid,
        anchor,
        Playback::hint_rise(seconds),
        "busy",
    )?;
    let [x, y, width, height] = node.rect;
    crate::interface::primitives::draw(view, node, 1., None);
    marker_hit(
        view,
        scene,
        camera,
        [x, y, x + width, y + height],
        Action::ResumeMission,
    );
    Some(())
}

fn hint_node(
    scene: &Scene,
    camera: &Camera,
    uid: &str,
    anchor: [f64; 2],
    rise: f64,
    badge: &str,
) -> Option<crate::interface::Node> {
    let texture = scene.interface.as_ref()?.ready_marks.get(badge)?;
    let scale = crate::hud::scale(camera)
        * crate::browser::unit_timer_scale()
        * (camera.zoom / scene.camera[2]).min(1.);
    let height = 29. * scale;
    let width = height * 152. / 163.;
    let x = anchor[0] - width * 0.5;
    let (lift, pad) = if badge == "busy" {
        (20., 32.)
    } else {
        (8., 30.)
    };
    let y = anchor[1] - lift * camera.zoom - (pad + rise) * scale;
    let rect = [x, y, width, height];
    let name = if badge == "busy" { "in_battle" } else { badge };
    crate::interface::primitives::texture_node(
        scene,
        &format!("world:{uid}:{name}"),
        texture.clone(),
        rect,
    )
}

fn marker_hit(view: &mut View, scene: &Scene, camera: &Camera, touch: [f64; 4], action: Action) {
    let x = touch[0].max(0.);
    let hud_bottom = crate::hud::panel(camera)
        .filter(|_| scene.hud.is_some())
        .map_or_else(
            || crate::hud::height(scene, camera) as f64,
            |p| p.bottom_at((touch[0] + touch[2]) * 0.5),
        );
    let y = touch[1].max(hud_bottom);
    let right = touch[2].min(camera.width as f64);
    let bottom = touch[3].min(camera.height as f64);
    if right > x && bottom > y {
        view.hits.push(Hit {
            action,
            rect: [x, y, right - x, bottom - y],
        });
    }
}

/// Move the existing timer/caption with the layout candidate without touching
/// the saved coordinates or the construction clock.
pub fn follow_layout(
    view: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    edit: &crate::world::LayoutEdit,
) {
    let Some(source) = state.entities.get(&edit.uid) else {
        return;
    };
    let from = camera.screen(scene.projection.project(
        (number(source, "x") - 16) as f64,
        (number(source, "y") - 16) as f64,
    ));
    let to = camera.screen(scene.projection.project(edit.x as f64, edit.y as f64));
    let prefix = format!("world:{}:", edit.uid);
    for draw in &mut view.draws {
        if draw.node.id.starts_with(&prefix) {
            draw.node.rect[0] += to[0] - from[0];
            draw.node.rect[1] += to[1] - from[1];
            if let Some(clip) = &mut draw.clip {
                clip[0] += to[0] - from[0];
                clip[1] += to[1] - from[1];
            }
        }
    }
    view.hits.clear();
}

// An idle factory has no collect command. Do not feed this predicate into
// is_ready, which also controls automatic collection and quest completion.
fn idle_producer(scene: &Scene, entity: &serde_json::Value) -> bool {
    let id = number(entity, "type") as u32;
    if number(entity, "state") != 3
        || number(entity, "productionType") != 0
        || entity["isDeleted"] == true
        || entity["isInBattle"] == true
        || matches!(id, 1026 | 1028)
    {
        return false;
    }
    scene
        .economy
        .as_ref()
        .and_then(|c| c.buildings.get(&id))
        .is_some_and(|b| !b.recipes.is_empty())
        || scene
            .workshop
            .as_ref()
            .and_then(|c| c.buildings.get(&id))
            .is_some_and(|recipes| !recipes.is_empty())
}

#[cfg(test)]
#[test]
fn idle_markers_only_for_finished_unoccupied_producers() {
    let scene =
        Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    for id in [1005, 1006, 1007, 1010, 1027, 1038] {
        let mut e = serde_json::json!({"state":3,"type":id,"productionType":0});
        assert!(idle_producer(&scene, &e));
        for (k, v) in [
            ("state", serde_json::json!(1)),
            ("productionType", serde_json::json!(1004)),
            ("isDeleted", true.into()),
            ("isInBattle", true.into()),
        ] {
            let prev = e[k].clone();
            e[k] = v;
            assert!(!idle_producer(&scene, &e));
            e[k] = prev;
        }
    }
    for id in [1000, 1003, 1016, 1019, 1020, 1026, 1028, 1040, 1051, 3001] {
        assert!(!idle_producer(
            &scene,
            &serde_json::json!({"state":3,"type":id})
        ));
    }
}

pub fn build_selected(
    scene: &Scene,
    state: &State,
    camera: &Camera,
    now: i64,
    playback: Option<&Playback>,
    seconds: f64,
    selected: Option<&str>,
) -> View {
    let mut v = View::default();
    let Some(c) = &scene.interface else {
        return v;
    };
    if !c.symbols.contains_key("world_working") {
        return v;
    }
    let scale = crate::hud::scale(camera);
    let timer_scale = crate::browser::map_timer_scale();
    let unit_timer_scale = crate::browser::unit_timer_scale();
    let health_scale = crate::interface_unit_health::scale(camera);
    crate::interface_mission_resume::units(&mut v, scene, state, camera, seconds);
    let current;
    let markers = if let Some(cached) = playback
        .and_then(|p| p.markers.as_ref())
        .filter(|m| m.matches(state))
    {
        cached
    } else {
        current = MarkerState::new(scene, state);
        &current
    };
    let hide_timers = state.building_timers_hidden();
    let hide_units = state.unit_timers_hidden();
    let idle_badge = c
        .ready_marks
        .get("idle")
        .filter(|_| crate::browser::idle_markers());
    // Idle and finished producers share the same 27×29 building bubble.
    // Zoom, timer preferences and display scaling apply to both together.
    let building_badge_scale = scale * timer_scale * (camera.zoom / scene.camera[2]).min(1.);
    let idle_rise = Playback::hint_rise(seconds);
    let mut patients = Vec::new();
    for (index, (uid, e)) in state.entities.iter().enumerate() {
        if let Some(pending) = markers.gathers.get(uid) {
            let repairing = pending.repair;
            if let Some(symbol) = c.symbols.get("world_gathering") {
                let anchor = camera.screen(
                    scene
                        .projection
                        .project((number(e, "x") - 16) as f64, (number(e, "y") - 16) as f64),
                );
                let mut offset = margin(number(e, "type") as u32);
                offset[1] += 7.;
                let scale = scale * timer_scale;
                let o = [
                    anchor[0] / scale + offset[0],
                    anchor[1] / scale + offset[1] * camera.zoom,
                ];
                let at = v.draws.len();
                v.add(
                    symbol,
                    o,
                    scale,
                    |_| true,
                    |n| {
                        (n.id == "caption_txt").then(|| {
                            if repairing {
                                crate::interface::lang(scene, "#repair_hint", msg!(game.repair, ru))
                                    .into()
                            } else {
                                crate::interface::lang(scene, "#collect_hint", "").into()
                            }
                        })
                    },
                    None,
                );
                let elapsed = (now - pending.at_ms / 1000).max(0) as f64;
                let progress =
                    (playback.map_or(elapsed, |p| p.gather_elapsed(uid, seconds, elapsed)) * 1000.
                        / pending.duration_ms as f64)
                        .clamp(0., 1.);
                let rect = symbol
                    .frames
                    .get("progressbar")
                    .or_else(|| symbol.slots.get("progressbar"));
                for d in &mut v.draws[at..] {
                    if d.node.id == "progressbar"
                        || d.node.parents.iter().any(|p| p == "progressbar")
                    {
                        if progress == 0. {
                            d.progress = 0.;
                        }
                        if let Some(r) = rect {
                            d.clip = Some([
                                (o[0] + r[0]) * scale,
                                (o[1] + r[1]) * scale,
                                r[2] * scale * progress,
                                r[3] * scale,
                            ]);
                        }
                    }
                    d.node.id = format!("world:{uid}:gather:{}", d.node.id);
                }
                // Building.createTooltipGather explicitly setsTouchable0.
            }
            continue;
        }
        let recovery = crate::unit_recovery::visible(e, now);
        let recovering = recovery && crate::unit_recovery::paid(e);
        let recovery_work;
        let work = if recovery {
            if hide_units {
                continue;
            }
            let anchor = camera.screen(
                scene
                    .projection
                    .project((number(e, "x") - 16) as f64, (number(e, "y") - 16) as f64),
            );
            let deadline = if recovering {
                "recoveryReady"
            } else {
                "recoveryUntil"
            };
            let ends = number(e, deadline);
            if let Some(icon) = hint_node(
                scene,
                camera,
                uid,
                anchor,
                0., // Lay out all neighbours at rest before moving the group.
                if recovering { "heal" } else { "heal_red" },
            ) {
                let [x, y, w, h] = icon.rect;
                let travel = (10. * h / 29.).round();
                if x < camera.width as f64
                    && y - travel < camera.height as f64
                    && x + w > 0.
                    && y + h > 0.
                {
                    patients.push(recovery::Marker {
                        uid,
                        icon,
                        recovering,
                        index,
                        remaining: ends.saturating_sub(now),
                    });
                }
                continue;
            }
            // Legacy packs without the Flash library retain the IPA tooltip.
            recovery_work = Work {
                ends,
                ready_at: None,
                ready_key: "",
                ready_item: None,
                caption: String::new(),
                icon: None,
            };
            &recovery_work
        } else if let Some(work) = markers.work.get(uid) {
            work
        } else {
            if let Some(texture) = idle_badge
                && selected != Some(uid.as_str())
                && idle_producer(scene, e)
            {
                let [ax, ay] = camera.screen(
                    scene
                        .projection
                        .project((number(e, "x") - 16) as f64, (number(e, "y") - 16) as f64),
                );
                let [dx, dy] = margin(number(e, "type") as u32);
                let (w, h) = (27. * building_badge_scale, 29. * building_badge_scale);
                let x = ax + (dx + 5.) * building_badge_scale - w * 0.5;
                let y = ay + dy * camera.zoom * scale - (32. + idle_rise) * building_badge_scale;
                if x + w > 0.
                    && y + h > 0.
                    && x < camera.width as f64
                    && y < camera.height as f64
                    && let Some(node) = crate::interface::primitives::texture_node(
                        scene,
                        &format!("world:{uid}:idle"),
                        texture.clone(),
                        [x, y, w, h],
                    )
                {
                    crate::interface::primitives::draw(&mut v, node, 1., None);
                    marker_hit(
                        &mut v,
                        scene,
                        camera,
                        [x, y, x + w, y + h],
                        Action::ObjectSelect(index),
                    );
                }
            }
            continue;
        };
        let facility_timer =
            work.ready_at.is_none() && (e["type"] == HOSPITAL || e["type"] == crate::truce::MID);
        if facility_timer {
            if work.ends <= now {
                continue;
            }
            if selected == Some(uid.as_str()) {
                v.selected_facility_busy = true;
            }
        }
        let ready = work.ready(now);
        if hide_timers && !ready && !recovery {
            continue;
        }
        let ready_item = work.ready_item.filter(|_| ready).and_then(|id| {
            let marker = c.symbols.get("world_ready_item")?;
            let frame = *marker.frames.get("imageFrame")?;
            let icon = c.item_icons.get(&id)?;
            let artwork = icon.nodes.first()?;
            Some((marker, frame, icon, artwork.rect))
        });
        let key = if ready {
            work.ready_key
        } else {
            "world_working"
        };
        let Some(symbol) = ready_item
            .map(|(marker, ..)| marker)
            .or_else(|| c.symbols.get(key))
        else {
            continue;
        };
        let anchor = camera.screen(
            scene
                .projection
                .project((number(e, "x") - 16) as f64, (number(e, "y") - 16) as f64),
        );
        let mut offset = margin(number(e, "type") as u32);
        if recovery {
            offset[1] = 0.;
        } else if !ready {
            offset[1] += 7.;
        }
        // The unit frame has an empty centre. Keep the actual product on top,
        // including the workshop's individual resource and vehicle portraits.
        let (badge, portrait) = match key.strip_prefix("world_ready_") {
            Some(name @ ("iron" | "fuel" | "playMoney" | "repair" | "research")) => (name, false),
            Some("upgrade") => ("research", false),
            Some(_) => ("unit", true),
            None => ("", false),
        };
        let badge = if ready && markers.blocked.contains(uid) {
            match badge {
                "fuel" => "fuel_red",
                "iron" => "iron_red",
                "unit" => "unit_red",
                _ => badge,
            }
        } else {
            badge
        };
        let mark = c.ready_marks.get(badge);
        let bob = if mark.is_some() {
            playback.map_or(0., |p| p.ready_offset(uid, seconds))
        } else if ready {
            playback.map_or(0., |p| p.offset(uid, seconds))
        } else {
            0.
        };
        // Ready bubbles belong to the world parent. Keep their authored size
        // at the default view, and shrink with the scene when zooming out.
        let marker_scale = if ready {
            building_badge_scale
        } else if recovery {
            health_scale * unit_timer_scale * 0.78
        } else {
            health_scale * timer_scale
        };
        let dy = if facility_timer {
            let anchor_y = if e["type"] == HOSPITAL {
                HOSPITAL_Y
            } else {
                margin(crate::truce::MID)[1]
            };
            anchor_y * camera.zoom
        } else {
            offset[1] * camera.zoom * scale
        };
        let o = [
            anchor[0] / marker_scale
                + offset[0]
                + if ready && work.ready_key != "world_ready_repair" {
                    5.
                } else {
                    0.
                },
            (anchor[1] + dy) / marker_scale + bob,
        ];
        let remaining = work.ends.saturating_sub(now);
        let text = if recovery {
            recovery::timer(scene, remaining)
        } else {
            timer(scene, remaining)
        };
        let short = text.len() < 6;
        let start = v.draws.len();
        let icon = work
            .icon
            .and_then(|(id, factor)| c.work_icons.get(&id).map(|s| (s, factor)));
        v.add(
            symbol,
            o,
            marker_scale,
            |n| {
                if ready {
                    return true;
                }
                !n.parents.iter().any(|p| p == "icon_place")
                    && match n.id.as_str() {
                        "caption_txt" if recovery => false,
                        "clock_icon" => icon.is_none(),
                        "timer_short_txt" => short,
                        "timer_txt" => !short,
                        _ => true,
                    }
            },
            |n| {
                Some(match n.id.as_str() {
                    "caption_txt" => work.caption.clone(),
                    "timer_txt" | "timer_short_txt" => text.clone(),
                    _ => String::new(),
                })
            },
            None,
        );
        if let Some(texture) = mark
            && start < v.draws.len()
        {
            let frame = &mut v.draws[start].node;
            let [x, y, w, h] = frame.rect;
            let atlas = &scene.textures[texture];
            let width = h * f64::from(atlas.width) / f64::from(atlas.height);
            frame.rect = [x + (w - width) * 0.5, y, width, h];
            frame.source = None;
            frame.texture.clone_from(texture);
            if !portrait {
                v.draws.truncate(start + 1);
            }
        }
        if let Some((_, [x, y, w, h], icon, [left, top, width, height])) = ready_item {
            // Center on the authored slot and match the scale of the iron
            // and oil artwork, which extends past the blue bubble.
            let fit = (36. / width).min(28. / height);
            v.add(
                icon,
                [
                    (o[0] + x + w / 2.) / fit - left - width / 2.,
                    (o[1] + y + h / 2.) / fit - top - height / 2.,
                ],
                marker_scale * fit,
                |_| true,
                |_| None,
                None,
            );
        } else if !ready && let Some((icon, factor)) = icon {
            let slot = &symbol.slots["icon_place"];
            v.add(
                icon,
                [(o[0] + slot[0]) / factor, (o[1] + slot[1]) / factor],
                marker_scale * factor,
                |_| true,
                |_| None,
                None,
            );
        }
        let mut bounds = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for d in &mut v.draws[start..] {
            if recovery && matches!(d.node.id.as_str(), "timer_txt" | "timer_short_txt") {
                d.node.color = if recovering { 0xc6ff00 } else { 0xff0000 };
                let outline = 0.55 * marker_scale;
                d.node.glow = Some(crate::interface::TextEffect {
                    color: 0,
                    alpha: 1.,
                    strength: 1.,
                    blur_x: outline,
                    blur_y: outline,
                    offset_x: 0.,
                    offset_y: 0.,
                });
            }
            if recovery
                && d.node.id == "clock_icon"
                && let Some(upgrade) = scene
                    .upgrades
                    .as_ref()
                    .and_then(|c| c.items.get(&if recovering { 11114 } else { 11004 }))
                && scene.textures.contains_key(&upgrade.icon)
            {
                d.node.texture = upgrade.icon.clone();
            }
            d.node.id = format!("world:{uid}:{}", d.node.id);
            bounds[0] = bounds[0].min(d.node.rect[0]);
            bounds[1] = bounds[1].min(d.node.rect[1]);
            bounds[2] = bounds[2].max(d.node.rect[0] + d.node.rect[2]);
            bounds[3] = bounds[3].max(d.node.rect[1] + d.node.rect[3]);
        }
        // A selected layout candidate can move on screen while its saved
        // anchor is off screen. Keep its tooltip until follow_layout runs.
        if selected != Some(uid.as_str())
            && (bounds[2] < 0.
                || bounds[0] > camera.width as f64
                || bounds[3] < 0.
                || bounds[1] > camera.height as f64)
        {
            v.draws.truncate(start);
            continue;
        }
        {
            let touch = if ready {
                bounds
            } else {
                // The title's text field is much wider than the timer panel.
                // Its empty space must pass clicks through to nearby objects.
                // Work-item artwork can also have transparent placement space;
                // use only the panel from the tooltip's own symbol.
                let Some(panel) = symbol
                    .nodes
                    .iter()
                    .find(|n| n.kind == "image" && n.parents.is_empty())
                else {
                    continue;
                };
                let [left, top, width, height] = panel.rect;
                [
                    (o[0] + left) * marker_scale,
                    (o[1] + top) * marker_scale,
                    (o[0] + left + width) * marker_scale,
                    (o[1] + top + height) * marker_scale,
                ]
            };
            let action = if recovery {
                Action::RecoverUnit(index)
            } else if ready {
                Action::ObjectPrimary(index)
            } else {
                Action::ObjectSelect(index)
            };
            marker_hit(&mut v, scene, camera, touch, action);
        }
    }
    if !patients.is_empty() {
        recovery::draw(
            &mut v,
            scene,
            camera,
            patients,
            state.language_id() == 1,
            Playback::recovery_rise(seconds),
        );
    }
    v
}

fn gather_jobs(state: &State) -> BTreeMap<String, Gather> {
    let mut jobs: BTreeMap<_, _> = state
        .pending_upgrade_gathers()
        .unwrap_or_default()
        .into_iter()
        .map(|(uid, p)| {
            (
                uid,
                Gather {
                    at_ms: p.at_ms.unwrap_or(p.at * 1000),
                    duration_ms: p.duration_ms(),
                    repair: false,
                },
            )
        })
        .collect();
    jobs.extend(
        state
            .pending_production_gathers()
            .unwrap_or_default()
            .into_iter()
            .map(|(uid, p)| {
                (
                    uid,
                    Gather {
                        at_ms: p.at_ms.unwrap_or(p.at * 1000),
                        duration_ms: p.duration_ms(),
                        repair: false,
                    },
                )
            }),
    );
    jobs.extend(state.pending_repairs().map(|(uid, at_ms, duration_ms)| {
        (
            uid.into(),
            Gather {
                at_ms,
                duration_ms,
                repair: true,
            },
        )
    }));
    jobs
}
