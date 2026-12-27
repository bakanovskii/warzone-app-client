//! SceneBattle selection/route/target presentation. Entirely transient: selecting
//! or previewing does not spend energy, reserve troops or write a game receipt.
use crate::{
    Camera, Scene, Track,
    battle::{self, Battle, CollisionCell, OFFSET, Unit},
    interface::{Draw, View},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub tiles: BTreeMap<String, Track>,
    pub cursor: BTreeMap<String, Track>,
    pub directions: BTreeMap<String, Track>,
    #[serde(default)]
    pub highlights: BTreeMap<String, Track>,
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if self.tiles.len() != 3
            || self.cursor.len() != 4
            || self.directions.len() != 8
            || ["NW", "N", "NE", "E", "SE", "S", "SW", "W"]
                .iter()
                .any(|k| !self.directions.contains_key(*k))
            || ["move", "stop", "unit"]
                .iter()
                .any(|k| !self.tiles.contains_key(*k))
            || ["ne", "sw", "se", "nw"]
                .iter()
                .any(|k| !self.cursor.contains_key(*k))
            || (!self.highlights.is_empty() && self.highlights.len() != 7)
            || (!self.highlights.is_empty()
                && ["1x1", "2x2", "2x3_right", "2x3_left", "3x3", "4x4", "5x5"]
                    .iter()
                    .any(|k| !self.highlights.contains_key(*k)))
            || self
                .tiles
                .values()
                .chain(self.cursor.values())
                .chain(self.directions.values())
                .chain(self.highlights.values())
                .any(|t| {
                    !t.fps.is_finite() || t.fps < 0. || t.frames.is_empty() || t.frames.len() > 512
                })
        {
            return Err("Invalid original battle selection assets".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RingTextures {
    pub green: [String; 4],
    pub yellow: [String; 4],
    pub red: [String; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blue: Option<[String; 4]>,
    /// N, NO, O, SO, S, SW, W, NW in the Flash symbol names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fire_area: Option<[String; 8]>,
    /// Valid and blocked placement previews.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<[String; 2]>,
}

/// Draw the Flash hitArea tiles along the same projected outline used by the
/// classic mode. Both base inspection and live or replay battles supply this
/// outline in screen pixels. Each sprite is registered at its cell centre.
pub fn fire_area(
    points: &[[f64; 2]],
    half_width: f64,
    mut draw: impl FnMut(usize, [f64; 2]) -> Result<(), String>,
) -> Result<(), String> {
    let &[north, east, _, west, _] = points else {
        return Ok(());
    };
    let width = ((east[0] - north[0]) / half_width).round();
    let height = ((north[0] - west[0]) / half_width).round();
    // At most the whole 128-cell battlefield in each direction.
    if !(2.0..=257.0).contains(&width) || !(2.0..=257.0).contains(&height) {
        return Ok(());
    }
    let cell = |x: f64, y: f64| {
        [0, 1].map(|i| {
            north[i] + (east[i] - north[i]) * x / width + (west[i] - north[i]) * y / height
        })
    };
    // SelectionViewUtils.generageFireArea places the straight edges first.
    // Each corner carries both adjoining strokes, so draw it exactly once.
    for i in 1..width as usize - 1 {
        draw(1, cell(i as f64 + 0.5, 0.5))?;
        draw(5, cell(i as f64 + 0.5, height - 0.5))?;
    }
    for i in 1..height as usize - 1 {
        draw(7, cell(0.5, i as f64 + 0.5))?;
        draw(3, cell(width - 0.5, i as f64 + 0.5))?;
    }
    draw(0, cell(0.5, 0.5))?;
    draw(4, cell(width - 0.5, height - 0.5))?;
    draw(6, cell(0.5, height - 0.5))?;
    draw(2, cell(width - 0.5, 0.5))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingSide {
    Own,
    Ally,
    Enemy,
}

#[derive(Clone, Copy, Debug)]
pub struct Ring {
    pub center: [f64; 2],
    pub size: usize,
    pub side: RingSide,
    pub type_id: u32,
    pub targeted: bool,
    /// Use the conversion silhouette instead of a second cursor on this target.
    pub converts: bool,
}

pub fn active_rings(scene: &Scene) -> Option<&RingTextures> {
    scene.interface.as_ref()?.selection_rings.as_ref()
}

impl Ring {
    fn battle(scene: &Scene, camera: &Camera, u: &Unit, x: f64, y: f64) -> Self {
        let mut ring = Self::world(&scene.projection, u, x, y);
        ring.center = camera.screen(ring.center);
        ring
    }

    pub fn target_world(projection: &crate::Projection, u: &Unit) -> Self {
        Self::world(
            projection,
            u,
            u.x - f64::from(OFFSET),
            u.y - f64::from(OFFSET),
        )
    }

    fn world(projection: &crate::Projection, u: &Unit, x: f64, y: f64) -> Self {
        let [w, h] = if u.kind == "unit" { [1, 1] } else { u.size() };
        // Odd dimensions are anchored at the top corner of the middle cell.
        let center = projection.project(x + f64::from(w % 2) * 0.5, y + f64::from(h % 2) * 0.5);
        Self {
            targeted: false,
            converts: false,
            type_id: u.id,
            center,
            size: w.max(h).clamp(1, 4) as usize,
            side: if u.own {
                RingSide::Own
            } else if u.enemy || u.player_target() {
                RingSide::Enemy
            } else {
                RingSide::Ally
            },
        }
    }

    /// Leave the rim outside wide foundations at the smallest pulse.
    pub fn padding(self) -> f64 {
        match self.type_id {
            1021 | 1022 | 1036 => 1.20,
            1051 | 3004 | 3002 => 1.12,
            _ if self.size == 2 => 1.12,
            _ => 1.,
        }
    }

    /// Cursor 85 fits a single squad. Keep the same ratio to the visible
    /// width of each red selection symbol, excluding transparent margins.
    pub fn target_factor(self) -> f64 {
        [105., 235., 353., 473.][self.size.clamp(1, 4) - 1] / 105.
    }

    pub fn base(points: [[f64; 2]; 4], half_width: f64, visiting: bool, type_id: u32) -> Self {
        let [a, b, c, d] = points;
        let span = (b[0] - a[0]).abs().max((d[0] - a[0]).abs());
        Self {
            targeted: false,
            converts: false,
            type_id,
            center: [(a[0] + c[0]) * 0.5, (a[1] + c[1]) * 0.5],
            size: (span / half_width).round().clamp(1., 4.) as usize,
            side: if visiting {
                RingSide::Ally
            } else {
                RingSide::Own
            },
        }
    }
}

type MovementFieldCache = Option<(String, [i32; 2], i32, Vec<i32>)>;
#[derive(Clone, Debug)]
struct VolleyPreview {
    piercing: Arc<[(usize, i32)]>,
    shooters: Arc<[usize]>,
    facings: Arc<BTreeMap<String, String>>,
    attacker: Option<usize>,
    target: usize,
    damage: Option<i32>,
    converts: bool,
    start: Option<f64>,
}
#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub unit: Option<String>,
    pub target: Option<String>,
    pub route: Vec<[i32; 2]>,
    field: std::cell::RefCell<MovementFieldCache>,
    highlighted: std::cell::RefCell<Option<Vec<String>>>,
    collisions: std::cell::RefCell<Option<Vec<CollisionCell>>>,
    volley: std::cell::RefCell<Option<VolleyPreview>>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    None,
    Move(String, [i32; 2]),
    Attack(String, String),
    AttackAll(String),
    AttackFrom(String, String, [i32; 2]),
}

fn live(u: &Unit) -> bool {
    u.hp > 0 && !u.damaged
}
fn dimensions(u: &Unit) -> (i32, i32) {
    let [w, h] = u.size();
    (w, h)
}

/// The deployment marker follows the same rotated rectangle as collision.
fn placement_outline(projection: &crate::Projection, u: &Unit) -> [[f64; 2]; 4] {
    let [w, h] = u.size();
    let [x, y] = u.cell().map(|p| p - OFFSET);
    let (a, b) = (x - w / 2, y - h / 2);
    [[a, b], [a + w, b], [a + w, b + h], [a, b + h]].map(|[x, y]| {
        let [px, py] = projection.project(f64::from(x), f64::from(y));
        [px, py + 3.]
    })
}
pub fn route(b: &Battle, c: &battle::Config, uid: &str, cell: [i32; 2]) -> Option<Vec<[i32; 2]>> {
    let u = b.units.get(b.index(uid)?)?;
    if !u.own || !live(u) || u.kind != "unit" {
        return None;
    }
    let end = [cell[0] + OFFSET, cell[1] + OFFSET];
    if !end.iter().all(|v| (1..=126).contains(v)) {
        return None;
    }
    let map = b.collisions(c);
    if map[(end[0] * 128 + end[1]) as usize] != CollisionCell::Free {
        return None;
    }
    let speed = b.travel_limit(u);
    let p = battle::trace(&map, u.cell(), end, speed, b.movement_heavy(u))?;
    (p.len() > 1 && p.len() - 1 <= speed as usize).then_some(p)
}
impl Selection {
    pub fn clear_pending(&mut self) {
        self.target = None;
        self.volley.get_mut().take();
        self.route.clear();
    }
    pub fn invalidate_grid(&mut self) {
        self.volley.get_mut().take();
        self.field.get_mut().take();
        self.highlighted.get_mut().take();
        self.collisions.get_mut().take();
    }
    // Forecast and confirmation share the same charge and support-fire plan.
    // The animation clock starts on the first rendered frame, not at input time.
    fn preview(
        &self,
        b: &Battle,
        c: &battle::Config,
        target: usize,
        seconds: Option<f64>,
    ) -> VolleyPreview {
        let attacker = self.unit.as_deref().and_then(|uid| b.index(uid));
        let mut cache = self.volley.borrow_mut();
        if let Some(plan) = cache.as_mut()
            && plan.attacker == attacker
            && plan.target == target
        {
            plan.start = plan.start.or(seconds);
            return plan.clone();
        }
        let (damage, shooters) = match b.preview_volley(c, attacker, target) {
            Some((damage, shooters)) => (Some(damage), shooters),
            None => (None, Vec::new()),
        };
        // VictimBehaviour.takeAimTarget uses the idle art of every participant.
        // Use the committed shot's facing rule here as well. Never turn a unit
        // in the actual battle or include a selected squad that cannot fire.
        let shots = b.piercing_preview(&shooters, target);
        let plan = VolleyPreview {
            piercing: shots.losses.into(),
            attacker,
            target,
            damage,
            converts: shooters
                .iter()
                .any(|&i| b.units[i].infection(&b.units[target]).is_some()),
            shooters: shooters.into(),
            facings: Arc::new(shots.facings),
            // Scripted tutorial selections are recreated on every draw.
            start: if b.tutorial.is_some() {
                Some(0.)
            } else {
                seconds
            },
        };
        *cache = Some(plan.clone());
        plan
    }
    /// Retain the same colour while cursor 85 shrinks after confirmation.
    pub fn converts_target(&self, index: usize) -> bool {
        self.volley
            .borrow()
            .as_ref()
            .is_some_and(|p| p.target == index && p.converts)
    }
    pub fn reconcile(&mut self, b: &Battle) {
        self.invalidate_grid();
        self.clear_pending();
        if let Some(uid) = b.maneuvering() {
            self.unit = Some(uid.to_owned());
            return;
        }
        if self.unit.as_ref().is_some_and(|uid| {
            b.index(uid)
                .is_none_or(|i| !live(&b.units[i]) || !b.units[i].own)
        }) {
            self.unit = None;
        }
        if self
            .target
            .as_ref()
            .is_some_and(|uid| b.index(uid).is_none_or(|i| !live(&b.units[i])))
        {
            self.target = None;
        }
        self.route.clear();
    }
    /// The first click inspects, the next click on the same target confirms.
    /// A reachable approach tile can also confirm a directional charge.
    pub fn click(
        &mut self,
        b: &Battle,
        c: &battle::Config,
        picked: Option<&str>,
        cell: [i32; 2],
    ) -> Intent {
        if b.phase != "battle" || b.result.is_some() {
            return Intent::None;
        }
        if let Some(uid) = b.maneuvering() {
            if self.unit.as_deref() != Some(uid) {
                self.clear_pending();
                self.invalidate_grid();
            }
            self.unit = Some(uid.to_owned());
            // Inspection takes precedence over confirming an overlapping route
            // tile. A second tap still cannot fire during a free maneuver.
            if let Some(t) = picked.and_then(|id| b.index(id)).map(|i| &b.units[i])
                && live(t)
                && !t.passable_decor()
                && t.uid != uid
            {
                self.clear_pending();
                self.target = Some(t.uid.clone());
                return Intent::None;
            }
            self.target = None;
            if self.route.last() == Some(&cell.map(|v| v + OFFSET)) {
                return Intent::Move(uid.to_owned(), cell);
            }
            self.route = route(b, c, uid, cell).unwrap_or_default();
            return Intent::None;
        }
        if let (Some(uid), Some(tid)) = (&self.unit, &self.target)
            // A sprite can overlap an approach tile. Picking another unit
            // changes the selection instead of charging the previous target.
            && picked.is_none_or(|id| id == tid)
            && let (Some(u), Some(t)) = (
                b.index(uid).map(|i| &b.units[i]),
                b.index(tid).map(|i| &b.units[i]),
            )
            && b.melee_direction_cell(c, u, t, [cell[0] + OFFSET, cell[1] + OFFSET])
        {
            return Intent::AttackFrom(uid.clone(), tid.clone(), cell);
        }
        if let Some(index) = picked.and_then(|uid| b.index(uid))
            && let t = &b.units[index]
            && live(t)
            && !t.passable_decor()
        {
            if t.own && t.kind == "unit" {
                self.unit = Some(t.uid.clone());
                self.clear_pending();
                return Intent::None;
            }
            if t.player_target() {
                self.route.clear();
                if self.target.as_ref() != Some(&t.uid) {
                    self.target = Some(t.uid.clone());
                    self.volley.get_mut().take();
                    return Intent::None;
                }
                let plan = self.preview(b, c, index, None);
                if plan.shooters.is_empty() || self.unit.is_some() && plan.attacker.is_none() {
                    return Intent::None;
                }
                if let Some(uid) = &self.unit {
                    return Intent::Attack(uid.clone(), t.uid.clone());
                }
                return Intent::AttackAll(t.uid.clone());
            }
            return Intent::None;
        }
        self.target = None;
        self.volley.get_mut().take();
        let Some(uid) = &self.unit else {
            return Intent::None;
        };
        if self.route.last() == Some(&[cell[0] + OFFSET, cell[1] + OFFSET]) {
            return Intent::Move(uid.clone(), cell);
        }
        self.route = route(b, c, uid, cell).unwrap_or_default();
        if self.route.is_empty()
            && let Some(u) = b.index(uid).map(|i| &b.units[i])
            && (cell[0] + OFFSET - u.cell()[0])
                .abs()
                .max((cell[1] + OFFSET - u.cell()[1]).abs())
                > u.speed
        {
            self.unit = None;
        }
        Intent::None
    }
}
/// Original groups by unit type in an NSDictionary. Its enumeration is not a
/// gameplay rule. Place the sniper with the scouts before vehicles.
pub fn types(b: &Battle) -> Vec<u32> {
    let mut ids: Vec<_> = b.roster.iter().map(|u| u.type_id).collect();
    ids.sort_unstable_by_key(|&id| if id == 2017 { (2005, 1) } else { (id, 0) });
    ids.dedup();
    ids
}
/// A marker's draw order and opacity travel together.
pub(crate) enum MarkerLayer {
    Underlay(u8),
    Overlay(u8),
}

pub(crate) fn sprite(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    track: &Track,
    position: [f64; 2],
    seconds: f64,
    layer: MarkerLayer,
) -> Option<()> {
    let (parent, opacity) = match layer {
        MarkerLayer::Underlay(alpha) => ("battle_underlay", alpha),
        MarkerLayer::Overlay(alpha) => ("battle_overlay", alpha),
    };
    let template = scene
        .interface
        .as_ref()?
        .symbols
        .get("unit_health")?
        .nodes
        .first()?;
    for part in track.frame(seconds) {
        let mut n = template.clone();
        n.id = "source_battle_marker".into();
        n.parents = vec![parent.into()];
        n.texture = track.texture.clone();
        n.source = Some(part.src);
        let p = camera.screen([position[0] + part.rect[0], position[1] + part.rect[1]]);
        n.rect = [
            p[0],
            p[1],
            part.rect[2] * camera.zoom,
            part.rect[3] * camera.zoom,
        ];
        v.draws.push(Draw {
            node: n,
            clip: None,
            progress: 1.,
            opacity,
            grayscale: false,
        });
    }
    Some(())
}
/// The two outlines enclose complete cells, including the diagonals.
/// A first legal shot at distance three leaves a 5 × 5 inner square.
pub(crate) fn firing_area(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    u: &Unit,
    [x, y]: [f64; 2],
) {
    let outline = |radius: i32| {
        let r = f64::from(radius);
        let (x, y) = (x - r, y - r);
        let n = 2. * r + 1.;
        [[x, y], [x + n, y], [x + n, y + n], [x, y + n], [x, y]]
            .map(|p| camera.screen(scene.projection.project(p[0], p[1])))
            .to_vec()
    };
    let max = if u.kind == "unit" {
        u.range()
    } else {
        u.distance
    };
    if max > 0 {
        view.battle_attack_area = outline(max);
        view.battle_blind_area = if u.min_distance() > 1 {
            outline(u.min_distance() - 1)
        } else {
            Vec::new()
        };
    }
}

/// Show one inspectable unit without move previews or attack commands.
/// During a replay its visible position can lag behind its committed cell.
pub fn inspect(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    u: &Unit,
    [x, y]: [f64; 2],
    seconds: f64,
) -> Option<()> {
    let art = scene.combat.as_ref()?.selection.as_ref()?;
    let rings = active_rings(scene).is_some() && crate::browser::new_battle_markers();
    v.retained_battle_selection = true;
    firing_area(v, scene, camera, u, [x, y]);
    if rings {
        let ring = Ring::battle(scene, camera, u, x, y);
        if !v.battle_rings.iter().any(|r| r.center == ring.center) {
            v.battle_rings.push(ring);
        }
    }
    let tile = &art.tiles["unit"];
    if matches!(u.kind.as_str(), "building" | "decor") && u.size() != [1, 1] {
        v.battle_footprint =
            Some(placement_outline(&scene.projection, u).map(|p| camera.screen(p)));
    } else if !rings {
        sprite(
            v,
            scene,
            camera,
            tile,
            scene.projection.project(x, y),
            seconds,
            MarkerLayer::Underlay(255),
        );
    }
    Some(())
}

pub fn markers(
    v: &mut View,
    scene: &Scene,
    b: &Battle,
    camera: &Camera,
    selection: &Selection,
    seconds: f64,
    placement: Option<(&str, [i32; 2])>,
) -> Option<()> {
    v.battle_aim = None;
    let c = scene.combat.as_ref()?;
    let art = c.selection.as_ref()?;
    let textures = active_rings(scene);
    let rings = textures.is_some() && crate::browser::new_battle_markers();
    v.retained_battle_selection = true;
    if b.phase == "placement" && b.result.is_none() {
        if let Some(u) = selection
            .target
            .as_ref()
            .or(selection.unit.as_ref())
            .and_then(|id| b.index(id))
            .map(|i| &b.units[i])
            .filter(|u| live(u))
        {
            let [x, y] = placement.filter(|(uid, _)| *uid == u.uid).map_or(
                [u.x - f64::from(OFFSET), u.y - f64::from(OFFSET)],
                |(_, point)| point.map(f64::from),
            );
            inspect(v, scene, camera, u, [x, y], seconds)?;
        }
        return Some(());
    }
    if b.phase != "battle" || b.result.is_some() {
        return Some(());
    }
    let target = selection.target.as_ref();
    let selected = selection
        .unit
        .as_ref()
        .and_then(|s| b.index(s))
        .map(|i| &b.units[i])
        .filter(|u| live(u));
    let mut collisions = selection.collisions.borrow_mut();
    let map = collisions.get_or_insert_with(|| b.collisions(c));
    if b.maneuvering().is_none() && (rings || !art.highlights.is_empty()) {
        let mut cache = selection.highlighted.borrow_mut();
        if cache.is_none() {
            *cache = Some(highlighted_targets(b, map));
        }
        for uid in cache.as_ref()? {
            let t = &b.units[b.index(uid)?];
            if rings {
                // The explicit target gets a ring even outside firing range below.
                if target != Some(uid) {
                    v.battle_rings.push(Ring::battle(
                        scene,
                        camera,
                        t,
                        t.x - OFFSET as f64,
                        t.y - OFFSET as f64,
                    ));
                }
                continue;
            }
            let (w, h) = if t.kind == "unit" {
                (1, 1)
            } else {
                dimensions(t)
            };
            let key = match (w, h) {
                (1, 1) => "1x1",
                (2, 2) => "2x2",
                (2, 3) => "2x3_right",
                (3, 2) => "2x3_left",
                (3, 3) => "3x3",
                (4, 4) => "4x4",
                (5, 5) => "5x5",
                _ => continue,
            };
            // A full-width foundation hides the classic underlay at 1.8×.
            let factor = if matches!(
                crate::construction::source_building(t.id),
                1003 | 1006
                    | crate::tuning::facility::ACADEMY
                    | crate::tuning::facility::RESEARCH_CENTER
                    | 1034
                    | 1038
                    | 1501
                    | 1502
                    | crate::truce::MID
                    | crate::unit_recovery::HOSPITAL
            ) {
                if (w, h) == (2, 3) { 2.25 } else { 2. }
            } else {
                1.8
            };
            let p = scene
                .projection
                .project(t.x - OFFSET as f64, t.y - OFFSET as f64);
            let anchor = camera.screen(p);
            let begin = v.draws.len();
            sprite(
                v,
                scene,
                camera,
                &art.highlights[key],
                p,
                seconds,
                MarkerLayer::Underlay(255),
            )?;
            for d in &mut v.draws[begin..] {
                d.node.id = format!("source_enemy_frame:{}", t.uid);
                for (axis, anchor) in anchor.iter().enumerate() {
                    d.node.rect[axis] = anchor + (d.node.rect[axis] - anchor) * factor;
                    d.node.rect[axis + 2] *= factor;
                }
            }
        }
    }
    if let Some(u) = selected {
        let start = u.cell();
        let speed = b.travel_limit(u);
        let mut cached = selection.field.borrow_mut();
        if cached
            .as_ref()
            .is_none_or(|(uid, p, s, _)| uid != &u.uid || *p != start || *s != speed)
        {
            *cached = Some((
                u.uid.clone(),
                start,
                speed,
                battle::distance_map(map, start, speed, b.movement_heavy(u))?,
            ));
        }
        let distances = &cached.as_ref()?.3;
        for dx in -speed..=speed {
            for dy in -speed..=speed {
                let (x, y) = (start[0] + dx, start[1] + dy);
                if !(0..128).contains(&x) || !(0..128).contains(&y) {
                    continue;
                }
                let k = (x * 128 + y) as usize;
                let occupied = map[k] != CollisionCell::Free;
                let center = dx == 0 && dy == 0;
                let (key, alpha) = if occupied && !center {
                    if b.units
                        .iter()
                        .any(|e| e.kind == "unit" && e.enemy && live(e) && e.cell() == [x, y])
                    {
                        continue;
                    }
                    ("stop", 255)
                } else if center || distances[k] > 0 && distances[k] - 1 <= speed {
                    ("move", 128)
                } else {
                    continue;
                };
                sprite(
                    v,
                    scene,
                    camera,
                    &art.tiles[key],
                    scene
                        .projection
                        .project((x - OFFSET) as f64, (y - OFFSET) as f64),
                    seconds,
                    MarkerLayer::Underlay(alpha),
                );
            }
        }
        let (x, y) = (u.x - OFFSET as f64, u.y - OFFSET as f64);
        if rings {
            v.battle_rings.push(Ring::battle(scene, camera, u, x, y));
        } else {
            sprite(
                v,
                scene,
                camera,
                &art.tiles["unit"],
                scene.projection.project(x, y),
                seconds,
                MarkerLayer::Underlay(255),
            );
        }
        v.battle_route = selection
            .route
            .iter()
            .map(|p| {
                let p = scene
                    .projection
                    .project((p[0] - OFFSET) as f64, (p[1] - OFFSET) as f64);
                camera.screen([p[0], p[1] + 32.])
            })
            .collect();
        // A maneuver limits movement and actions, not the weapon's range.
        if target.is_none() {
            firing_area(v, scene, camera, u, [x, y]);
        }
    }
    // A maneuver may inspect other squads, fortifications and unarmed
    // buildings. Keep the Hyena selected and never prepare another volley.
    if b.maneuvering().is_some() {
        if let Some(t) = target.and_then(|id| b.index(id)).map(|i| &b.units[i])
            && live(t)
        {
            inspect(
                v,
                scene,
                camera,
                t,
                [t.x - OFFSET as f64, t.y - OFFSET as f64],
                seconds,
            )?;
        }
        return Some(());
    }
    // Attack cursors belong to the explicitly selected target. General red
    // reachability frames are a separate original layer, drawn above.
    for (i, t) in b
        .units
        .iter()
        .enumerate()
        .filter(|(_, t)| live(t) && t.player_target() && target == Some(&t.uid))
    {
        // Keep perimeter arrows only for classic mode or older art packs.
        let has_cursor = rings && textures.is_some_and(|art| art.target.is_some());
        if textures.is_some() {
            let mut ring = Ring::battle(scene, camera, t, t.x - OFFSET as f64, t.y - OFFSET as f64);
            let plan = selection.preview(b, c, i, Some(seconds));
            if let Some(damage) = plan.damage {
                v.battle_aim = Some(plan.facings);
                ring.targeted = has_cursor;
                for &index in plan
                    .shooters
                    .iter()
                    .filter(|&&i| rings && Some(i) != plan.attacker)
                {
                    let other = &b.units[index];
                    v.battle_rings.push(Ring::battle(
                        scene,
                        camera,
                        other,
                        other.x - f64::from(OFFSET),
                        other.y - f64::from(OFFSET),
                    ));
                }
                let elapsed = seconds - plan.start.unwrap_or(seconds);
                ring.converts = plan.converts;
                if plan.converts {
                    v.conversion_preview = Some(t.uid.clone());
                }
                crate::interface_unit_health::preview_damage(v, t, damage, elapsed);
                for &(victim, loss) in plan.piercing.iter() {
                    let secondary = &b.units[victim];
                    let mark = Ring::battle(
                        scene,
                        camera,
                        secondary,
                        secondary.x - f64::from(OFFSET),
                        secondary.y - f64::from(OFFSET),
                    );
                    if has_cursor {
                        v.piercing_focus.push(secondary.uid.clone());
                        // A reachable target already has an outer ring. Upgrade it
                        // in place, keeping a single pulse even in a joint volley.
                        if let Some(existing) = v
                            .battle_rings
                            .iter_mut()
                            .find(|r| r.center == mark.center && r.type_id == mark.type_id)
                        {
                            existing.targeted = true;
                        } else {
                            v.battle_rings.push(Ring {
                                targeted: true,
                                ..mark
                            });
                        }
                    }
                    crate::interface_unit_health::preview_secondary(
                        v, scene, camera, mark, secondary, loss, elapsed,
                    );
                }
            }
            if rings {
                v.battle_rings.push(ring);
            }
        }
        let (w, h) = dimensions(t);
        let (a0, a1, b0, b1) = (-(w / 2), w - w / 2, -(h / 2), h - h / 2);
        let p = |a, b| [62. * (a - b) as f64, 32. * (a + b) as f64];
        let mid = |a: [f64; 2], b: [f64; 2], dx: f64| {
            [
                ((a[0] + b[0]) / 2.).trunc() + dx,
                ((a[1] + b[1]) / 2.).trunc(),
            ]
        };
        let base = scene
            .projection
            .project(t.x - OFFSET as f64, t.y - OFFSET as f64);
        if target == Some(&t.uid) {
            firing_area(
                v,
                scene,
                camera,
                t,
                [t.x - OFFSET as f64, t.y - OFFSET as f64],
            );
        }
        let can_attack = b.units.iter().any(|u| {
            u.kind == "unit"
                && u.own
                && live(u)
                && u.volley_at(t, selected.is_some_and(|s| u.uid == s.uid))
        });
        if target == Some(&t.uid)
            && let Some(u) = selected.filter(|u| u.ability == 10)
        {
            // showAttackDirectionAreaForUnit:AndVictim:0x6a719 uses all
            // perimeter cells, not just eight guessed positions around a building.
            let x0 = t.cell()[0] - w / 2 - 1;
            let y0 = t.cell()[1] - h / 2 - 1;
            let x1 = x0 + w + 1;
            let y1 = y0 + h + 1;
            let mut tiles = vec![
                ("NW", [x0, y0]),
                ("NE", [x1, y0]),
                ("SW", [x0, y1]),
                ("SE", [x1, y1]),
            ];
            for x in x0 + 1..x1 {
                tiles.push(("N", [x, y0]));
                tiles.push(("S", [x, y1]));
            }
            for y in y0 + 1..y1 {
                tiles.push(("W", [x0, y]));
                tiles.push(("E", [x1, y]));
            }
            // Both interfaces use the static IPA tile for each approach cell.
            let cached = selection.field.borrow();
            let distances = &cached.as_ref()?.3;
            for (direction, cell) in tiles {
                // trace uses this same distance field. Reuse the selected squad's
                // cached field instead of rebuilding the128x128 wave for every arrow.
                if cell.iter().all(|v| (1..127).contains(v)) && {
                    let k = (cell[0] * 128 + cell[1]) as usize;
                    map[k] == CollisionCell::Free && distances[k] > 0 && distances[k] - 1 <= u.speed
                } {
                    let position = scene
                        .projection
                        .project((cell[0] - OFFSET) as f64, (cell[1] - OFFSET) as f64);
                    sprite(
                        v,
                        scene,
                        camera,
                        &art.directions[direction],
                        position,
                        seconds,
                        MarkerLayer::Overlay(255),
                    );
                }
            }
        }
        if !has_cursor && can_attack && !selected.is_some_and(|u| u.ability == 10) {
            for (d, at) in [
                ("ne", mid(p(a0, b0), p(a1, b0), -33.)),
                ("sw", mid(p(a1, b1), p(a0, b1), 0.)),
                ("se", mid(p(a1, b0), p(a1, b1), -33.)),
                ("nw", mid(p(a0, b1), p(a0, b0), 0.)),
            ] {
                sprite(
                    v,
                    scene,
                    camera,
                    &art.cursor[d],
                    [base[0] + at[0], base[1] + at[1]],
                    seconds,
                    MarkerLayer::Overlay(255),
                );
            }
        }
    }
    if rings {
        return Some(());
    }
    // The movement area must not wash a reachable enemy's red outline green.
    // These remain world underlays (below the actors), above the walk tiles.
    let mut frames = Vec::new();
    v.draws.retain(|d| {
        if d.node.id.starts_with("source_enemy_frame:") {
            frames.push(d.clone());
            false
        } else {
            true
        }
    });
    v.draws.extend(frames);
    Some(())
}

// SceneBattle.isEnemyAvailableForFire0x58cbd checks all own squads, even before
// selection. Melee uses the reachable area, rather than distance through walls.
fn highlighted_targets(b: &Battle, map: &[CollisionCell]) -> Vec<String> {
    let own: Vec<_> = b
        .units
        .iter()
        .filter(|u| u.own && u.kind == "unit" && live(u))
        .collect();
    let fields: Vec<_> = own
        .iter()
        .map(|u| {
            if u.ability == 10 {
                battle::distance_map(map, u.cell(), u.speed, b.movement_heavy(u))
            } else {
                None
            }
        })
        .collect();
    b.units
        .iter()
        .filter(|t| {
            live(t)
                && t.player_target()
                && (t.kind == "unit" && t.enemy
                    || matches!(t.kind.as_str(), "building" | "decor")
                        && t.appropriate
                        && !(3000..=3100).contains(&t.id)
                        && !matches!(t.id, 1026 | 1028))
        })
        .filter(|t| {
            own.iter().zip(&fields).any(|(u, field)| {
                if u.ability != 10 {
                    return u.direct_fire_at(u.distance_to(t));
                }
                let Some(field) = field else { return false };
                let (w, h) = dimensions(t);
                let x0 = t.cell()[0] - w / 2 - 1;
                let y0 = t.cell()[1] - h / 2 - 1;
                let x1 = x0 + w + 1;
                let y1 = y0 + h + 1;
                (x0..=x1).any(|x| {
                    (y0..=y1).any(|y| {
                        if x != x0 && x != x1 && y != y0 && y != y1 {
                            return false;
                        }
                        if [x, y] == u.cell() {
                            return true;
                        }
                        if !(1..127).contains(&x) || !(1..127).contains(&y) {
                            return false;
                        }
                        let k = (x * 128 + y) as usize;
                        map[k] == CollisionCell::Free && field[k] > 0 && field[k] - 1 <= u.speed
                    })
                })
            })
        })
        .map(|t| t.uid.clone())
        .collect()
}
