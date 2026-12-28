//! Native base layout: original expansion grid, footprints and edit transactions.
//! SceneMain.prepareCollisionsData/isIntersect, SceneObject direction cycle and
//! UserProfile.setItemPosition are recovered rules; no guest calls or RPC.

#[cfg(test)]
mod harvester_tests;
pub mod markers;
pub mod migration;

use crate::battle::{GRID, OFFSET};
use crate::construction::HARVESTER;
use crate::production::EventKind;
use crate::{
    Entity, Scene, Track,
    production::{Action, State, number},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet, HashMap},
};

pub const SE: u32 = 0x100000;
pub const SW: u32 = 0x200000;
pub const NE: u32 = 0x400000;
pub const NW: u32 = 0x800000;

// Home and battle maps use the same padded archive grid. Plots are indexed
// in unpadded map space, including the negative side of the original spiral.
const GRID_SIDE: usize = GRID as usize;
pub(crate) const PLOT_SIDE: i32 = 6;

pub(crate) fn plot_origin(plot: [i32; 2]) -> [i32; 2] {
    plot.map(|n| n * PLOT_SIDE)
}

pub fn plot_center(plot: [i32; 2]) -> [i32; 2] {
    plot_origin(plot).map(|n| n + PLOT_SIDE / 2)
}

pub(crate) fn plot_cells(plot: [i32; 2]) -> impl Iterator<Item = [i32; 2]> {
    let [x, y] = plot_origin(plot);
    (x..x + PLOT_SIDE).flat_map(move |a| (y..y + PLOT_SIDE).map(move |b| [a, b]))
}

// Wire and fence sections share their neighbors but keep their own artwork.
pub fn connected_fence_variant(fences: &BTreeSet<(i32, i32)>, (x, y): (i32, i32)) -> u32 {
    let mask = [(x - 1, y), (x, y - 1), (x + 1, y), (x, y + 1)]
        .iter()
        .fold(0, |bits, p| bits * 2 + usize::from(fences.contains(p)));
    const TYPES: [u32; 16] = [11, 3, 7, 10, 3, 3, 2, 1, 7, 9, 7, 8, 6, 5, 4, 11];
    TYPES[mask]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Definition {
    pub kind: String,
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub variants: BTreeMap<u32, Vec<Track>>,
    #[serde(default)]
    pub stages: BTreeMap<u32, BTreeMap<u32, Vec<Track>>>,
}
impl Definition {
    pub(crate) fn tracks(&self, stage: u32, direction: u32) -> Option<&Vec<Track>> {
        if stage == 3 {
            self.variants.get(&direction)
        } else {
            self.stages.get(&stage)?.get(&direction)
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HitArea {
    pub rect: [f64; 4],
    pub ellipse: bool,
}
impl HitArea {
    pub fn contains(&self, p: [f64; 2]) -> bool {
        let [x, y, w, h] = self.rect;
        if self.ellipse {
            ((p[0] - x - w / 2.) / (w / 2.)).powi(2) + ((p[1] - y - h / 2.) / (h / 2.)).powi(2) < 1.
        } else {
            p[0] >= x && p[0] <= x + w && p[1] >= y && p[1] <= y + h
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    /// Optional override already in map coordinates. Use Scene::visible_world_rect
    /// to resolve the bounds when the pack supplies only the expansion fog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_rect: Option<[f64; 4]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hit_areas: BTreeMap<u32, BTreeMap<u32, Vec<HitArea>>>,
    pub grid_size: usize,
    /// Indexed [archive x][archive y], exactly Landscape.nMapData, not screen rows.
    pub water: Vec<String>,
    pub catalog: BTreeMap<u32, Definition>,
    /// Buildings and decor with complete four-way artwork in this asset pack.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flash_rotations: Vec<u32>,
    #[serde(default)]
    pub fences: BTreeMap<u32, BTreeMap<u32, Vec<Track>>>,
    #[serde(default)]
    pub working: BTreeMap<u32, Working>,
}

impl Scene {
    pub fn visible_world_rect(&self) -> Option<[f64; 4]> {
        let world = self.world.as_ref()?;
        if let Some(rect) = world.visible_rect {
            return Some(rect);
        }
        let Some(expansions) = &self.expansions else {
            // Standalone world fixtures predate the expansion catalog.
            return Some([16., 10., 74., 68.]);
        };
        let [x, y, w, h] = expansions.fog.map(f64::from);
        let padding = f64::from(OFFSET);
        Some([x - padding, y - padding, w, h])
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Working {
    pub normal: BTreeMap<u32, Vec<Track>>,
    #[serde(default)]
    pub alternate: BTreeMap<u32, Vec<Track>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkAnimation {
    Normal,
    Alternate,
}

fn independent_layer(track: &Track) -> bool {
    track
        .ambient
        .as_ref()
        .is_some_and(|clip| clip.overlay_for.is_some())
}

impl Working {
    fn tracks(&self, animation: WorkAnimation, direction: u32) -> Option<&Vec<Track>> {
        match animation {
            WorkAnimation::Normal => &self.normal,
            WorkAnimation::Alternate => &self.alternate,
        }
        .get(&direction)
    }

    pub(crate) fn apply(&self, animation: WorkAnimation, direction: u32, tracks: &mut Vec<Track>) {
        if let Some(working) = self.tracks(animation, direction) {
            if animation == WorkAnimation::Normal {
                tracks.retain(|track| track.fps == 0. || independent_layer(track));
            }
            tracks.extend(working.iter().cloned());
        }
    }
}

impl Config {
    /// Placement, construction stages and visits need the direction keys.
    /// The API never renders their tracks. League zombie directions are supplied
    /// by supplemental artwork in the client and are absent from scene.json.
    pub(crate) fn retain_placement_data(&mut self) {
        self.fences.clear();
        self.hit_areas.clear();
        for (&id, def) in &mut self.catalog {
            if crate::zombies::IDS.contains(&id) {
                def.variants = [SE, SW, NE, NW].map(|facing| (facing, Vec::new())).into();
            }
            for tracks in def
                .variants
                .values_mut()
                .chain(def.stages.values_mut().flat_map(|stage| stage.values_mut()))
            {
                *tracks = Vec::new();
            }
        }
        for work in self.working.values_mut() {
            for tracks in work.normal.values_mut().chain(work.alternate.values_mut()) {
                *tracks = Vec::new();
            }
        }
    }

    fn four_facings(&self, id: u32) -> bool {
        matches!(id, 2000..=2998 | 1021 | 1022 | 1036 | 3004)
            || self
                .flash_rotations
                .contains(&crate::construction::source_building(id))
    }

    pub fn next_direction(&self, id: u32, direction: u32) -> u32 {
        match direction {
            SW => SE,
            SE if self.four_facings(id) => NE,
            NE if self.four_facings(id) => NW,
            _ => SW,
        }
    }

    pub(crate) fn allows_direction(&self, id: u32, direction: u32) -> bool {
        matches!(direction, SE | SW) || (matches!(direction, NE | NW) && self.four_facings(id))
    }

    pub(crate) fn validate_geometry(&self, scene: &Scene) -> Result<(), String> {
        if self.grid_size != GRID_SIDE
            || self.water.len() != GRID_SIDE
            || self
                .water
                .iter()
                .any(|r| r.len() != GRID_SIDE || !r.bytes().all(|b| b == b'0' || b == b'1'))
        {
            return Err("Invalid native world grid".into());
        }
        if self.visible_rect.is_some_and(|[x, y, w, h]| {
            !(x + w).is_finite() || !(y + h).is_finite() || w <= 0. || h <= 0.
        }) {
            return Err("Invalid visible world rectangle".into());
        }
        for id in &self.flash_rotations {
            let Some(d) = self.catalog.get(id) else {
                return Err(format!("Missing Flash rotation object {id}"));
            };
            if !matches!(d.kind.as_str(), "buildings" | "decor")
                || std::iter::once(&d.variants)
                    .chain(d.stages.values())
                    .chain(self.working.get(id).map(|work| &work.normal))
                    .any(|variants| {
                        [SE, SW, NE, NW]
                            .iter()
                            .any(|dir| variants.get(dir).is_none_or(Vec::is_empty))
                    })
            {
                return Err(format!("Incomplete Flash directions for {id}"));
            }
        }
        for d in self.catalog.values() {
            if !d.width.is_finite()
                || !d.height.is_finite()
                || !(1.0..=32.0).contains(&d.width)
                || !(1.0..=32.0).contains(&d.height)
                || d.width.fract() != 0.0
                || d.height.fract() != 0.0
            {
                return Err("Invalid catalog footprint".into());
            }
        }
        for e in &scene.entities {
            let d = self.catalog.get(&e.type_id).ok_or("Missing catalog type")?;
            if d.kind != e.kind || d.width != e.width || d.height != e.height {
                return Err("Seed and catalog definitions disagree".into());
            }
        }
        Ok(())
    }

    pub(crate) fn validate_art(&self, scene: &Scene) -> Result<(), String> {
        for variants in self.hit_areas.values() {
            for shapes in variants.values() {
                if shapes.len() > 32
                    || shapes.iter().any(|s| {
                        s.rect.iter().any(|v| !v.is_finite()) || s.rect[2] <= 0. || s.rect[3] <= 0.
                    })
                {
                    return Err("Invalid source hit-test shapes".into());
                }
            }
        }
        // Reuse the same atlas bounds checks as initial instance visuals.
        let mut visuals = scene.clone();
        visuals.world = None;
        // This recursive pass validates sprite tracks only; the full catalog
        // and its shop references were checked against the real scene above.
        visuals.shop = None;
        visuals.upgrades = None;
        visuals.entities.clear();
        for (&id, d) in &self.catalog {
            for (&direction, tracks) in &d.variants {
                if ![SE, SW, NE, NW].contains(&direction) {
                    return Err("Invalid catalog direction".into());
                }
                visuals.entities.push(Entity {
                    uid: format!("{id}:{direction}"),
                    type_id: id,
                    kind: d.kind.clone(),
                    name: d.name.clone(),
                    x: 0.0,
                    y: 0.0,
                    direction,
                    width: d.width,
                    height: d.height,
                    archived: serde_json::Value::Null,
                    tracks: tracks.clone(),
                });
            }
            for (&stage, variants) in &d.stages {
                if ![0, 1, 2].contains(&stage) {
                    return Err("Invalid construction visual stage".into());
                }
                for (&direction, tracks) in variants {
                    visuals.entities.push(Entity {
                        uid: format!("{id}:{stage}:{direction}"),
                        type_id: id,
                        kind: d.kind.clone(),
                        name: d.name.clone(),
                        x: 0.0,
                        y: 0.0,
                        direction,
                        width: d.width,
                        height: d.height,
                        archived: serde_json::Value::Null,
                        tracks: tracks.clone(),
                    });
                }
            }
        }
        for (&id, variants) in &self.fences {
            if ![3001, 3002, 3010, 3011].contains(&id) || variants.len() != 11 {
                return Err("Invalid fence variants".into());
            }
            for (&variant, tracks) in variants {
                if !(1..=11).contains(&variant) {
                    return Err("Invalid fence type".into());
                }
                visuals.entities.push(Entity {
                    uid: format!("fence:{id}:{variant}"),
                    type_id: id,
                    kind: "decor".into(),
                    name: String::new(),
                    x: 0.,
                    y: 0.,
                    direction: SE,
                    width: 1.,
                    height: 1.,
                    archived: serde_json::Value::Null,
                    tracks: tracks.clone(),
                });
            }
        }
        for (&id, work) in &self.working {
            let def = self
                .catalog
                .get(&id)
                .filter(|d| d.kind == "buildings")
                .ok_or("Unknown working building")?;
            if work.normal.is_empty() || (!work.alternate.is_empty() && id != 1027) {
                return Err("Invalid working building variants".into());
            }
            for (&direction, tracks) in work.normal.iter().chain(work.alternate.iter()) {
                if ![SE, SW, NE, NW].contains(&direction) || tracks.is_empty() {
                    return Err("Invalid production direction".into());
                }
                visuals.entities.push(Entity {
                    uid: format!("work:{id}:{direction}:{}", visuals.entities.len()),
                    type_id: id,
                    kind: "buildings".into(),
                    name: String::new(),
                    x: 0.,
                    y: 0.,
                    direction,
                    width: def.width,
                    height: def.height,
                    archived: serde_json::Value::Null,
                    tracks: tracks.clone(),
                });
            }
        }
        visuals.validate()?;
        Ok(())
    }
}

/// UserProfile.getExpansionPositionX/Y: six by six tiles in a diamond spiral.
pub fn expansion_position(id: i32) -> Result<[i32; 2], String> {
    if !(1..=32768).contains(&id) {
        return Err("Invalid expansion ID".into());
    }
    if id == 1 {
        return Ok([0, 0]);
    }
    let k = id - 1;
    let n = ((((2 * k - 1) as f64).sqrt() + 1.0) * 0.5) as f32;
    let n = n.floor() as i32;
    let off = k - ((2 * n * (n - 1)) | 1);
    let x = if off <= 2 * n {
        if off > n { 2 * n - off } else { off }
    } else if off > 3 * n {
        off - 4 * n
    } else {
        2 * n - off
    };
    let y = if off <= 2 * n { off - n } else { 3 * n - off };
    Ok([x, y])
}
fn position(v: &serde_json::Value) -> Result<[i32; 2], String> {
    let get = |k: &str| {
        v[k].as_f64()
            .filter(|n| n.is_finite() && n.fract() == 0.0 && (0.0..f64::from(GRID)).contains(n))
            .map(|n| n as i32)
            .ok_or_else(|| "Invalid archived world coordinate".to_string())
    };
    Ok([get("x")?, get("y")?])
}
fn footprint(d: &Definition, p: [i32; 2], direction: u32) -> [i32; 4] {
    let (w, h) = if [SW, NE].contains(&direction) {
        (d.height as i32, d.width as i32)
    } else {
        (d.width as i32, d.height as i32)
    };
    [p[0] - w / 2, p[1] - h / 2, w, h]
}

/// SceneObject.getCenterPoint averages the four projected footprint corners.
/// Even dimensions shift their center by half a cell. SceneMain.sortAllObjects
/// compares screen Y, then X, then type (crystal1028 is treated as1026).
pub fn depth_key(entity: &Entity, projection: &crate::Projection) -> [f64; 3] {
    depth_key_at(entity, projection, entity.x, entity.y)
}
pub fn depth_key_at(entity: &Entity, projection: &crate::Projection, x: f64, y: f64) -> [f64; 3] {
    let (w, h) = if [SW, NE].contains(&entity.direction) {
        (entity.height as i32, entity.width as i32)
    } else {
        (entity.width as i32, entity.height as i32)
    };
    let p = projection.project(
        x - if w % 2 == 0 { 0.5 } else { 0. },
        y - if h % 2 == 0 { 0.5 } else { 0. },
    );
    [
        p[1],
        p[0],
        if entity.type_id == 1028 {
            1026.
        } else {
            entity.type_id as f64
        },
    ]
}
pub fn depth_compare(a: &Entity, b: &Entity, p: &crate::Projection) -> std::cmp::Ordering {
    let a = depth_key(a, p);
    let b = depth_key(b, p);
    a[0].total_cmp(&b[0])
        .then_with(|| a[1].total_cmp(&b[1]))
        .then_with(|| a[2].total_cmp(&b[2]))
}

/// Production SPAnimation.restart is transient; it must not change the save.
#[derive(Default)]
pub struct WorkingPlayback {
    starts: BTreeMap<String, ([i64; 3], Option<String>, f64)>,
}
impl WorkingPlayback {
    pub fn clock(&mut self, scene: &Scene, entity: &Entity, track: &Track, seconds: f64) -> f64 {
        let Some(work) = scene
            .world
            .as_ref()
            .and_then(|c| c.working.get(&entity.type_id))
        else {
            return seconds;
        };
        let production = number(&entity.archived, "productionType");
        let recovering = entity.archived["recoveringUnit"]
            .as_str()
            .filter(|_| !crate::unit_recovery::hospital_enabled(scene));
        // The hospital has no production receipt. Its working track is
        // installed for the whole interval with at least one active patient.
        let hospital = entity.type_id == crate::unit_recovery::HOSPITAL;
        if (production == 0 && recovering.is_none() && !hospital)
            || !work
                .normal
                .values()
                .chain(work.alternate.values())
                .flatten()
                .any(|t| t.texture == track.texture)
        {
            if hospital && track.fps > 0. && !independent_layer(track) {
                // Seeing the idle animation ends the previous work cycle.
                self.starts.remove(&entity.uid);
            }
            return seconds;
        }
        let signature = [
            production,
            number(&entity.archived, "productionStartTime"),
            entity.direction as i64,
        ];
        let entry = self
            .starts
            .entry(entity.uid.clone())
            .or_insert_with(|| (signature, recovering.map(str::to_owned), seconds));
        if entry.0 != signature || entry.1.as_deref() != recovering {
            *entry = (signature, recovering.map(str::to_owned), seconds);
        }
        (seconds - entry.2).max(0.)
    }
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct LayoutEdit {
    pub uid: String,
    /// Map/wire coordinates; the archive offset is applied exactly once.
    pub x: i32,
    pub y: i32,
    pub direction: u32,
    pub rotation_only: bool,
}

/// A new object has a type and pose. Its UID is assigned only on success.
/// Keep these fields together through price checks, top-ups and placement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NewPlacement {
    /// Shop or building type, or the recipe for a trained unit.
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub direction: u32,
}

impl NewPlacement {
    /// Coordinates are map cells. Only the archive writer adds the grid offset.
    pub const fn new(id: u32, [x, y]: [i32; 2], direction: u32) -> Self {
        Self {
            id,
            x,
            y,
            direction,
        }
    }
}

impl LayoutEdit {
    pub(crate) fn placement(&self, id: u32) -> NewPlacement {
        NewPlacement::new(id, [self.x, self.y], self.direction)
    }
}

/// Reuse geometry across the placement checks of one immutable profile.
pub(crate) struct PlacementCheck<'a> {
    state: &'a State,
    scene: &'a Scene,
    owned: OnceCell<[[bool; GRID_SIDE]; GRID_SIDE]>,
    reserve_wounds: bool,
    obstacles: OnceCell<Vec<PlacementObstacle<'a>>>,
}

struct PlacementObstacle<'a> {
    uid: &'a str,
    footprint: Result<[i32; 4], String>,
}

impl<'a> PlacementCheck<'a> {
    pub(crate) fn new(state: &'a State, scene: &'a Scene) -> Self {
        Self {
            state,
            scene,
            owned: OnceCell::new(),
            reserve_wounds: true,
            obstacles: OnceCell::new(),
        }
    }

    // Earlier clients allowed building on untreated casualties. Keep such saves
    // loadable so the player can move the casualty or recover it nearby.
    pub(crate) fn for_save(state: &'a State, scene: &'a Scene) -> Self {
        Self {
            reserve_wounds: false,
            ..Self::new(state, scene)
        }
    }

    pub(crate) fn check(
        &self,
        id: u32,
        ignore: &str,
        px: i32,
        py: i32,
        direction: u32,
    ) -> Result<(), String> {
        self.inspect(id, ignore, [px, py], direction, |_, reason| {
            Err(reason.into())
        })
    }

    // Validation stops at the first failure. A preview uses the same checks
    // but gathers every affected cell without authorising placement.
    fn inspect(
        &self,
        id: u32,
        ignore: &str,
        [px, py]: [i32; 2],
        direction: u32,
        mut blocked: impl FnMut([i32; 2], &str) -> Result<(), String>,
    ) -> Result<(), String> {
        let cfg = self.scene.world.as_ref().ok_or("Missing world catalog")?;
        let definition = cfg.catalog.get(&id).ok_or("Unknown placement type")?;
        let bounds = -OFFSET..GRID - OFFSET;
        if !bounds.contains(&px) || !bounds.contains(&py) {
            return Err(msg!(world.outside_the_map, ru).into());
        }
        let origin = [px + OFFSET, py + OFFSET];
        let [x, y, w, h] = footprint(definition, origin, direction);
        // A purchase needs a field at the destination. An installed harvester
        // carries its own field and cannot take over another one.
        let field = if id == HARVESTER {
            let uid = if ignore.is_empty() {
                self.state.crystal_field_at(origin)
            } else {
                self.state.harvester_field(ignore)
            }
            .ok_or(msg!(world.place_the_harvester_on_a_crystal_field, ru))?;
            let v = &self.state.entities[uid];
            if let Some(installed) = self.state.entities.get(ignore)
                && installed["state"] != 3
                && position(installed)? != origin
            {
                return Err(
                    msg!(world.cannot_move_this_object_now; self.state.language_id()).into(),
                );
            }
            let field = cfg
                .catalog
                .get(&(number(v, "type") as u32))
                .ok_or("Missing crystal field type")?;
            if footprint(field, origin, number(v, "direction") as u32) != [x, y, w, h] {
                return Err("Harvester and crystal field must occupy the same cells".into());
            }
            Some(uid)
        } else {
            None
        };
        let obstacles = || {
            self.obstacles.get_or_init(|| {
                self.state
                    .entities
                    .iter()
                    .filter(|(uid, _)| !self.state.hidden_obstacle(uid))
                    .filter(|(_, v)| {
                        v["isDeleted"] != true
                            || crate::unit_recovery::paid(v)
                            || self.reserve_wounds
                                && crate::unit_recovery::visible(v, self.state.last_action_time)
                    })
                    .map(|(uid, v)| {
                        let kind = number(v, "type") as u32;
                        let footprint = cfg
                            .catalog
                            .get(&kind)
                            .ok_or_else(|| "Missing collision type".to_owned())
                            .and_then(|d| {
                                Ok(footprint(d, position(v)?, number(v, "direction") as u32))
                            });
                        PlacementObstacle { uid, footprint }
                    })
                    .collect()
            })
        };
        if self.owned.get().is_none() {
            let mut owned = [[false; GRID_SIDE]; GRID_SIDE];
            for [x, y] in self.state.owned_plots()?.into_iter().flat_map(plot_cells) {
                if bounds.contains(&x) && bounds.contains(&y) {
                    owned[(x + OFFSET) as usize][(y + OFFSET) as usize] = true;
                }
            }
            let _ = self.owned.set(owned);
        }
        let owned = self.owned.get().unwrap();
        for a in x..x + w {
            for b in y..y + h {
                if !(0..GRID).contains(&a)
                    || !(0..GRID).contains(&b)
                    || !owned[a as usize][b as usize]
                {
                    blocked([a, b], msg!(world.buy_this_plot_first, ru))?;
                } else if cfg.water[a as usize].as_bytes()[b as usize] == b'1' {
                    blocked([a, b], msg!(world.water_here, ru))?;
                }
            }
        }
        for e in obstacles() {
            if e.uid == ignore || Some(e.uid) == field {
                continue;
            }
            let &[a, b, c, d] = e.footprint.as_ref().map_err(Clone::clone)?;
            if x < a + c && a < x + w && y < b + d && b < y + h {
                for i in x.max(a)..(x + w).min(a + c) {
                    for j in y.max(b)..(y + h).min(b + d) {
                        blocked([i, j], msg!(world.another_object_occupies_this_spot, ru))?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl State {
    fn crystal_field_at(&self, p: [i32; 2]) -> Option<&str> {
        self.entities.iter().find_map(|(uid, v)| {
            (matches!(number(v, "type"), 1026 | 1028)
                && v["isDeleted"] != true
                && position(v).ok() == Some(p))
            .then_some(uid.as_str())
        })
    }

    /// Both archives share one anchor. Resolve it from the saved pose, since
    /// during a drag the preview is already at the proposed destination.
    pub fn harvester_field(&self, uid: &str) -> Option<&str> {
        let v = self.entities.get(uid)?;
        if v["type"] != HARVESTER || v["isDeleted"] == true {
            return None;
        }
        self.crystal_field_at(position(v).ok()?)
    }

    pub fn can_edit_world(&self, scene: &Scene, uid: &str, rotate: bool) -> Result<(), String> {
        if self.gathering(uid) {
            return Err(msg!(lifecycle.wait_for_collection_to_finish; self.language_id()).into());
        }
        let cfg = scene
            .world
            .as_ref()
            .ok_or(msg!(world.unavailable; self.language_id()))?;
        let v = self
            .entities
            .get(uid)
            .ok_or(msg!(lifecycle.object_not_found; self.language_id()))?;
        let id = number(v, "type") as u32;
        let d = cfg
            .catalog
            .get(&id)
            .ok_or(msg!(world.unknown_object_type; self.language_id()))?;
        if d.kind == "obstacles"
            || matches!(id, 1026 | 1028)
            // An unfinished order can still be cancelled, leaving a bare field.
            || (id == HARVESTER && !rotate && v["state"] != 3)
            || (id == HARVESTER && rotate && !cfg.four_facings(id))
            || v["isDeleted"] == true && !crate::unit_recovery::visible(v, self.last_action_time)
            || (d.kind == "buildings" && !matches!(number(v, "state"), 1..=3))
        {
            return Err(msg!(world.cannot_move_this_object_now; self.language_id()).into());
        }
        // Fence orientation is connectivity, not a facing direction.
        if rotate && [3001, 3002, 3010, 3011].contains(&id) {
            return Err(msg!(world.fence_orientation; self.language_id()).into());
        }
        Ok(())
    }
    pub fn begin_layout(
        &self,
        scene: &Scene,
        uid: &str,
        rotate: bool,
    ) -> Result<LayoutEdit, String> {
        self.can_edit_world(scene, uid, rotate)?;
        let v = &self.entities[uid];
        let [x, y] = position(v)?;
        let direction = number(v, "direction") as u32;
        Ok(LayoutEdit {
            uid: uid.into(),
            x: x - OFFSET,
            y: y - OFFSET,
            direction: if rotate {
                scene
                    .world
                    .as_ref()
                    .unwrap()
                    .next_direction(number(v, "type") as u32, direction)
            } else {
                direction
            },
            rotation_only: rotate,
        })
    }
    pub fn placement(&self, scene: &Scene, edit: &LayoutEdit) -> Result<(), String> {
        self.can_edit_world(scene, &edit.uid, edit.rotation_only)?;
        let cfg = scene.world.as_ref().unwrap();
        let v = &self.entities[&edit.uid];
        let id = number(v, "type") as u32;
        let original = number(v, "direction") as u32;
        if edit.direction != original {
            self.can_edit_world(scene, &edit.uid, true)?;
            if !cfg.allows_direction(id, edit.direction) {
                return Err(msg!(shop.invalid_object_orientation; self.language_id()).into());
            }
        }
        if edit.direction != original && !cfg.catalog[&id].variants.contains_key(&edit.direction) {
            return Err(msg!(world.missing_graphics_for_this_direction; self.language_id()).into());
        }
        if edit.rotation_only && position(v)?.map(|v| v - OFFSET) != [edit.x, edit.y] {
            return Err(
                msg!(world.rotation_does_not_change_object_position; self.language_id()).into(),
            );
        }
        self.placement_type(scene, id, &edit.uid, edit.x, edit.y, edit.direction)
    }
    /// Failure of a whole-object rule (e.g. no crystal field) leaves the
    /// entire footprint invalid. Cell coordinates here use the map origin.
    pub fn placement_conflicts(&self, scene: &Scene, entity: &Entity) -> Vec<[i32; 2]> {
        let mut cells = Vec::new();
        let checked = PlacementCheck::new(self, scene).inspect(
            entity.type_id,
            &entity.uid,
            [entity.x as i32, entity.y as i32],
            entity.direction,
            |[x, y], _| {
                cells.push([x - OFFSET, y - OFFSET]);
                Ok(())
            },
        );
        if checked.is_err() {
            cells.clear();
        }
        cells
    }
    pub fn placement_type(
        &self,
        scene: &Scene,
        id: u32,
        ignore: &str,
        px: i32,
        py: i32,
        direction: u32,
    ) -> Result<(), String> {
        PlacementCheck::new(self, scene).check(id, ignore, px, py, direction)
    }
    pub fn apply_layout(
        &self,
        scene: &Scene,
        edit: &LayoutEdit,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.apply_layout_checked(scene, edit, wall, false)
    }

    pub(crate) fn apply_online_layout(
        &self,
        scene: &Scene,
        edit: &LayoutEdit,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.apply_layout_checked(scene, edit, wall, true)
    }

    fn apply_layout_checked(
        &self,
        scene: &Scene,
        edit: &LayoutEdit,
        wall: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        self.placement(scene, edit)?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let v = &self.entities[&edit.uid];
        let wounded = v["isDeleted"] == true;
        if wounded && !crate::unit_recovery::visible(v, now) {
            return Err(msg!(world.squad_recovery_time_expired; self.language_id()).into());
        }
        if position(v)? == [edit.x + OFFSET, edit.y + OFFSET]
            && number(v, "direction") == edit.direction as i64
        {
            return Err(msg!(world.object_position_unchanged; self.language_id()).into());
        }
        let mut next = self.clone();
        let id = number(v, "type") as u32;
        if id == HARVESTER && !edit.rotation_only {
            let field = self
                .harvester_field(&edit.uid)
                .ok_or("Missing harvester field")?;
            let deposit = next.entities.get_mut(field).unwrap();
            deposit["x"] = (edit.x + OFFSET).into();
            deposit["y"] = (edit.y + OFFSET).into();
        }
        let v = next.entities.get_mut(&edit.uid).unwrap();
        v["x"] = (edit.x + OFFSET).into();
        v["y"] = (edit.y + OFFSET).into();
        v["direction"] = edit.direction.into();
        let level = next.resources["level"];
        if !wounded && let Some(c) = &scene.progression {
            next.systems.as_mut().ok_or("Missing quest state")?.event(
                c,
                level,
                if edit.rotation_only { 11 } else { 1 },
                id,
            )?;
        }
        next.revision = next.revision.checked_add(1).ok_or("Revision overflow")?;
        next.last_action_time = now;
        next.systems.as_mut().unwrap().applied_action_revision = next.revision;
        next.actions.push(Action {
            rules: None,
            at_ms: None,
            shop: None,
            source: None,
            sequence: next.revision,
            at: now,
            uid: edit.uid.clone(),
            recipe: id,
            kind: if edit.rotation_only {
                EventKind::WorldRotate
            } else {
                EventKind::WorldMove
            }
            .into(),
            gains: BTreeMap::new(),
            entropy: vec![],
            quest_events_pending: vec![],
        });
        next.selected = Some(edit.uid.clone());
        next.sync_preferences();
        if authoritative {
            // Placement checked the complete footprint, including any field.
            next.validate_header(scene)?;
        } else {
            next.validate(scene)?;
        }
        Ok((
            next,
            if edit.rotation_only {
                msg!(world.object_rotated; self.language_id())
            } else {
                msg!(world.object_moved; self.language_id())
            }
            .into(),
        ))
    }
    pub fn validate_world(&self, scene: &Scene) -> Result<(), String> {
        let placement = PlacementCheck::for_save(self, scene);
        for seed in &scene.entities {
            let v = &self.entities[&seed.uid];
            position(v)?;
            if v["x"] != seed.archived["x"]
                || v["y"] != seed.archived["y"]
                || v["direction"] != seed.archived["direction"]
            {
                let p = position(v)?;
                let direction = v["direction"]
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or("Invalid saved direction")?;
                if seed.is_crystal_field() {
                    // The owning building validates the common footprint. A
                    // raid can destroy it without moving or deleting its field.
                    if direction != seed.direction
                        || v["isDeleted"] == true
                        || !self.entities.iter().any(|(uid, e)| {
                            e["type"] == HARVESTER
                                && e["isDeleted"] != true
                                && (e["state"] == 3 || self.is_pvp_ruin(uid))
                                && position(e).ok() == Some(p)
                        })
                    {
                        return Err("Moved crystal field without its installed harvester".into());
                    }
                    continue;
                }
                if v["isDeleted"] != true {
                    placement.check(
                        seed.type_id,
                        &seed.uid,
                        p[0] - OFFSET,
                        p[1] - OFFSET,
                        direction,
                    )?;
                }
                // A moved fence may retain its original connectivity mask.
                if direction != seed.direction {
                    let cfg = scene.world.as_ref().ok_or("Missing world catalog")?;
                    if !cfg.allows_direction(seed.type_id, direction) {
                        return Err("Invalid saved direction for this type".into());
                    }
                    if !cfg.catalog[&seed.type_id].variants.contains_key(&direction) {
                        return Err("Missing saved facing artwork".into());
                    }
                }
                if seed.kind == "obstacles" || (seed.kind == "decor" && direction != seed.direction)
                {
                    return Err("Saved pose changes a fixed object".into());
                }
            }
        }
        Ok(())
    }
    pub fn world_entities(&self, scene: &Scene) -> Result<Vec<Entity>, String> {
        self.world_entities_at(scene, None)
    }
    /// Keep local selection only while the entity is still visible on the base.
    /// Deleted entities remain in the authoritative archive as tombstones.
    pub fn restore_base_selection(&mut self, selected: Option<String>) {
        self.selected = selected.filter(|uid| {
            self.entities.get(uid).is_some_and(|e| {
                !self.hidden_obstacle(uid)
                    && (e["isDeleted"] != true
                        || crate::unit_recovery::visible(e, self.last_action_time))
                    && (e["isInBattle"] != true
                        || self.mission_paused() && self.unit_in_mission(uid))
            })
        });
    }
    pub fn world_entities_at(
        &self,
        scene: &Scene,
        now: Option<i64>,
    ) -> Result<Vec<Entity>, String> {
        self.world_entities_with_deployed(scene, now, self.mission_paused())
    }

    /// Detect clock-driven artwork changes while the profile revision is stable.
    /// Countdown text is updated separately from the world entity tracks.
    pub fn world_visuals_changed(
        &self,
        scene: &Scene,
        rendered: &[Entity],
        before: i64,
        now: i64,
    ) -> bool {
        if now <= before {
            return now < before;
        }
        rendered.iter().any(|e| {
            let v = &e.archived;
            if v["isDeleted"] == true {
                return !crate::unit_recovery::visible(v, now);
            }
            if e.kind != "buildings" {
                return false;
            }
            if matches!(number(v, "state"), 1 | 2)
                && crate::construction::phase(v, before) != crate::construction::phase(v, now)
            {
                return true;
            }
            if !matches!(
                e.type_id,
                crate::truce::MID | crate::unit_recovery::HOSPITAL
            ) && number(v, "productionType") == 0
                && !self.workshop_treating(scene, &e.uid)
            {
                return false;
            }
            let animation = |at| self.working_animation(scene, e, at).map(|(_, kind)| kind);
            animation(before) != animation(now)
        })
    }

    pub(crate) fn working_animation<'a>(
        &self,
        scene: &'a Scene,
        entity: &Entity,
        now: i64,
    ) -> Option<(&'a Working, WorkAnimation)> {
        let work = scene.world.as_ref()?.working.get(&entity.type_id)?;
        let v = &entity.archived;
        if entity.type_id == crate::truce::MID {
            return (number(v, "state") == 3
                && self.truce_until() > now
                && work
                    .tracks(WorkAnimation::Normal, entity.direction)
                    .is_some())
            .then_some((work, WorkAnimation::Normal));
        }
        if entity.type_id == crate::unit_recovery::HOSPITAL {
            let treating = number(v, "state") == 3
                && self.entities.iter().any(|(uid, e)| {
                    number(e, "recoveryReady") > now
                        && self
                            .unit_recovery_timer(uid)
                            .is_some_and(|(_, start, _)| now >= start)
                });
            return treating
                .then(|| work.tracks(WorkAnimation::Normal, entity.direction))
                .flatten()
                .map(|_| (work, WorkAnimation::Normal));
        }
        if !crate::unit_recovery::hospital_enabled(scene)
            && let Some((_, start, _)) = self.facility_recovery_timer(&entity.uid)
        {
            // A public visit can show an offline player's job before the
            // finish callback releases both the unit and its building.
            return (number(v, "state") == 3
                && now >= start
                && work
                    .tracks(WorkAnimation::Normal, entity.direction)
                    .is_some())
            .then_some((work, WorkAnimation::Normal));
        }
        let started = number(v, "productionStartTime");
        if number(v, "state") != 3 || started <= 0 || now < started {
            return None;
        }
        let id = number(v, "productionType") as u32;
        let terms = self.order_terms(&entity.uid, id, started, u64::MAX).ok()?;
        let duration = match entity.type_id {
            crate::tuning::facility::ACADEMY | crate::tuning::facility::RESEARCH_CENTER => {
                terms.study(id).ok()?.seconds
            }
            _ if terms.training.contains_key(&id) => {
                let seq = self.workshop_origin_sequence(&entity.uid, id, started, u64::MAX);
                terms.training(self, id, seq).ok()?.seconds
            }
            _ => terms.resource(id).ok()?.seconds,
        };
        if now > started.saturating_add(duration) || self.gathering(&entity.uid) {
            return None;
        }
        let animation = if entity.type_id == crate::construction::HARVESTER
            && crate::balance::source_recipe(id) == 1016
        {
            WorkAnimation::Alternate
        } else {
            WorkAnimation::Normal
        };
        work.tracks(animation, entity.direction)
            .map(|_| (work, animation))
    }

    /// Apply production to fresh idle tracks, including during a rotation preview.
    pub fn apply_working_animation(&self, scene: &Scene, entity: &mut Entity, now: i64) {
        if let Some((work, animation)) = self.working_animation(scene, entity, now) {
            work.apply(animation, entity.direction, &mut entity.tracks);
        }
    }

    /// Legacy battles without a deployment snapshot still defend with the
    /// living squads at their home positions. Never expose unrelated hidden units.
    pub fn world_entities_for_defence(&self, scene: &Scene) -> Result<Vec<Entity>, String> {
        self.world_entities_with_deployed(scene, None, true)
    }

    pub(crate) fn world_entities_for_visit(
        &self,
        scene: &Scene,
        now: i64,
    ) -> Result<Vec<Entity>, String> {
        // The visit exports visual state, not the expanded sprite tracks.
        self.world_entities_with_deployed(scene, Some(now), true)
    }

    fn world_entities_with_deployed(
        &self,
        scene: &Scene,
        now: Option<i64>,
        show_deployed: bool,
    ) -> Result<Vec<Entity>, String> {
        let seeds: HashMap<_, _> = scene.entities.iter().map(|e| (e.uid.as_str(), e)).collect();
        let mut result = Vec::with_capacity(self.entities.len());
        for (uid, v) in &self.entities {
            let fallen = crate::unit_recovery::visible(v, now.unwrap_or(self.last_action_time));
            if v["isDeleted"] == true && !fallen || self.hidden_obstacle(uid) {
                continue;
            }
            let deployed = self.unit_in_mission(uid);
            if v["isInBattle"] == true && !(show_deployed && deployed) {
                continue;
            }
            let mut e = if let Some(&seed) = seeds.get(uid.as_str()) {
                let mut e = seed.clone();
                let [x, y] = position(v)?;
                e.x = (x - OFFSET) as f64;
                e.y = (y - OFFSET) as f64;
                e.direction = number(v, "direction") as u32;
                e.archived = v.clone();
                if e.kind == "buildings"
                    && (v["state"] != seed.archived["state"]
                        || now.is_some() && matches!(number(v, "state"), 1 | 2))
                {
                    e.tracks = self.catalog_entity(scene, v, now)?.tracks;
                } else if e.direction != seed.direction {
                    e.tracks = scene
                        .world
                        .as_ref()
                        .and_then(|c| c.catalog.get(&e.type_id))
                        .and_then(|d| d.variants.get(&e.direction))
                        .ok_or("Missing saved facing artwork")?
                        .clone();
                }
                if (e.kind != "buildings" || number(v, "state") == 3)
                    && let Some(upgraded) = self.upgraded_tracks(scene, e.type_id, e.direction)
                {
                    e.tracks = upgraded.clone();
                }
                e
            } else {
                self.catalog_entity(scene, v, now)?
            };
            if deployed
                && let Some(tracks) = self
                    .mission_upgraded_tracks(scene, e.type_id, e.direction)
                    .or_else(|| {
                        scene
                            .world
                            .as_ref()?
                            .catalog
                            .get(&e.type_id)?
                            .variants
                            .get(&e.direction)
                    })
            {
                e.tracks = tracks.clone();
            }
            if let Some(now) = now {
                self.apply_working_animation(scene, &mut e, now);
            }
            if fallen {
                crate::unit_recovery::wreck_tracks(
                    scene,
                    &mut e,
                    self.upgraded_model(scene, number(v, "type") as u32),
                );
            }
            result.push(e);
        }
        if let Some(c) = &scene.world {
            let fences = result
                .iter()
                .filter(|e| c.fences.contains_key(&e.type_id))
                .map(|e| (e.x as i32, e.y as i32))
                .collect();
            for e in &mut result {
                if let Some(art) = c.fences.get(&e.type_id) {
                    let at = (e.x as i32, e.y as i32);
                    let variant = connected_fence_variant(&fences, at);
                    e.tracks = art
                        .get(&variant)
                        .ok_or("Missing connected fence art")?
                        .clone();
                }
            }
        }
        // Preserve imported order. New objects are appended by the source
        // placement handlers before sortAllObjects; their random GUID is not a
        // depth criterion. The first durable receipt recovers that append order
        // on reload without introducing a second saved list.
        let order: std::collections::HashMap<_, _> = scene
            .entities
            .iter()
            .enumerate()
            .map(|(i, e)| (e.uid.as_str(), i))
            .collect();
        let mut created = std::collections::HashMap::new();
        for a in &self.actions {
            if !order.contains_key(a.uid.as_str()) {
                created.entry(a.uid.as_str()).or_insert(a.sequence);
            }
        }
        result.sort_by(|a, b| {
            depth_compare(a, b, &scene.projection)
                .then_with(|| {
                    order
                        .get(a.uid.as_str())
                        .copied()
                        .unwrap_or(usize::MAX)
                        .cmp(&order.get(b.uid.as_str()).copied().unwrap_or(usize::MAX))
                })
                .then_with(|| {
                    if !order.contains_key(a.uid.as_str()) && !order.contains_key(b.uid.as_str()) {
                        created
                            .get(a.uid.as_str())
                            .copied()
                            .unwrap_or(u64::MAX)
                            .cmp(&created.get(b.uid.as_str()).copied().unwrap_or(u64::MAX))
                            .then(a.uid.cmp(&b.uid))
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
        });
        Ok(result)
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;
    use serde_json::json;

    fn scene() -> Scene {
        serde_json::from_value(json!({
            "format": "warzone-desktop-scene-v1",
            "projection": {"half_width": 1, "half_height": 1, "offset_x": 0, "offset_y": 0},
            "camera": [0, 0, 1], "textures": {}, "terrain": [], "entities": [],
            "resources": {}, "font": "", "provenance": {"archive_coordinate_offset": 16},
            "world": {"grid_size": 128, "water": vec!["0".repeat(128); 128], "catalog": {}},
            "expansions": {"fog": [32, 26, 74, 68], "available": [], "prices": {}}
        }))
        .unwrap()
    }

    #[test]
    fn fog_origin_is_unpadded_once_for_visibility_and_camera() {
        let mut scene = scene();
        scene.validate().unwrap();
        assert_eq!(scene.visible_world_rect(), Some([16., 10., 74., 68.]));
        assert!(
            serde_json::to_value(&scene).unwrap()["world"]
                .get("visible_rect")
                .is_none()
        );
        scene.expansions.as_mut().unwrap().fog = [20, 13, 30, 40];
        assert_eq!(scene.visible_world_rect(), Some([4., -3., 30., 40.]));
        let [x, y] = scene.projection.project(60., -10.);
        let mut camera = crate::Camera {
            x,
            y,
            zoom: 1.,
            width: 640,
            height: 480,
        };
        camera.constrain(&scene);
        assert_eq!(scene.projection.inverse(camera.x, camera.y), [34., -3.]);
        scene.provenance["archive_coordinate_offset"] = 15.into();
        assert!(scene.validate().is_err());
    }

    #[test]
    fn explicit_map_bounds_take_priority_and_partial_scenes_still_work() {
        let mut scene = scene();
        let rect = [8., 6., 24., 10.];
        scene.world.as_mut().unwrap().visible_rect = Some(rect);
        scene.validate().unwrap();
        assert_eq!(scene.visible_world_rect(), Some(rect));
        scene.expansions = None;
        assert_eq!(scene.visible_world_rect(), Some(rect));
        scene.world.as_mut().unwrap().visible_rect = Some([0., 0., -1., 10.]);
        assert!(scene.validate().is_err());
        scene.world.as_mut().unwrap().visible_rect = None;
        assert_eq!(scene.visible_world_rect(), Some([16., 10., 74., 68.]));
        scene.world = None;
        assert_eq!(scene.visible_world_rect(), None);
        scene.validate().unwrap();
    }

    #[test]
    fn plot_cells_keep_column_order_and_include_the_last_cell() {
        assert_eq!(plot_center([8, 7]), [51, 45]);
        let cells = plot_cells([-1, 2]).collect::<Vec<_>>();
        assert_eq!(cells.len(), 36);
        assert_eq!(cells[0], [-6, 12]);
        assert_eq!(cells[5], [-6, 17]);
        assert_eq!(cells[6], [-5, 12]);
        assert_eq!(cells[35], [-1, 17]);
    }
}

#[cfg(test)]
mod rotation_tests {
    use super::*;

    #[test]
    fn fence_connections_cover_all_neighbor_masks() {
        let neighbors = [(-1, 0), (0, -1), (1, 0), (0, 1)];
        for (mask, expected) in [11, 3, 7, 10, 3, 3, 2, 1, 7, 9, 7, 8, 6, 5, 4, 11]
            .into_iter()
            .enumerate()
        {
            let fences = neighbors
                .into_iter()
                .enumerate()
                .filter_map(|(i, at)| (mask & (8 >> i) != 0).then_some(at))
                .collect();
            assert_eq!(connected_fence_variant(&fences, (0, 0)), expected);
        }
    }

    fn config() -> Config {
        serde_json::from_value(serde_json::json!({
            "grid_size": 128, "water": [], "catalog": {}
        }))
        .unwrap()
    }

    #[test]
    fn medicines_turn_through_all_four_facings() {
        let cfg = config();
        for [start, end] in [[SE, NE], [NE, NW], [NW, SW], [SW, SE]] {
            assert_eq!(cfg.next_direction(3004, start), end);
            assert!(cfg.allows_direction(3004, end));
        }
        assert!(!cfg.allows_direction(3004, 0));
        for id in [3005, 3006, 1003] {
            assert_eq!(cfg.next_direction(id, SE), SW);
            assert_eq!(cfg.next_direction(id, SW), SE);
            assert!(!cfg.allows_direction(id, NE));
        }
    }

    #[test]
    fn flash_turns_are_pack_specific_and_follow_mercenary_artwork() {
        let mut cfg = config();
        assert!(!cfg.allows_direction(1803, NW));
        assert!(!cfg.allows_direction(3005, NW));
        cfg.flash_rotations.extend([1003, 3005]);
        for id in [1003, 1803, 3005] {
            for [start, end] in [[SE, NE], [NE, NW], [NW, SW], [SW, SE]] {
                assert_eq!(cfg.next_direction(id, start), end);
                assert!(cfg.allows_direction(id, end));
            }
            assert!(!cfg.allows_direction(id, 0));
            assert!(!cfg.allows_direction(id, SW | NE));
        }
        for id in [1016, 1816] {
            assert_eq!(cfg.next_direction(id, SE), SW);
            assert!(!cfg.allows_direction(id, NW));
        }
    }

    #[test]
    fn raid_mine_preserves_flash_conveyors_and_only_folds_mobile_facings() {
        use crate::{battle::Battle, online};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let combat = scene.combat.as_mut().unwrap();
        let mut battle = Battle::new(combat, "mission_1", vec![]).unwrap();
        let mut mine = battle
            .units
            .iter()
            .find(|u| u.kind == "building")
            .unwrap()
            .clone();
        mine.id = 1010;
        mine.fraction = "enemy".into();
        let mission = combat.missions["mission_1"].clone();
        let view = combat.views["mission_1"].clone();
        combat.missions.insert(online::RAID.into(), mission);
        combat.views.insert(online::RAID.into(), view);
        battle.mission = online::RAID.into();
        for dir in ["se", "sw", "ne", "nw"] {
            let mut tracks = combat.sprites["1010/black/sw/done"].clone();
            tracks[1].texture = dir.into();
            combat
                .sprites
                .insert(format!("1010/black/{dir}/done"), tracks);
        }
        let layers = combat.sprites["1010/black/sw/done"].len();
        scene.world.as_mut().unwrap().flash_rotations = vec![1010];
        online::configure_raid_mine(&mut scene);
        for flash in [true, false] {
            if !flash {
                scene.world.as_mut().unwrap().flash_rotations.clear();
            }
            for (dir, mobile) in [("se", "se"), ("sw", "sw"), ("ne", "sw"), ("nw", "se")] {
                mine.direction = dir.into();
                let entity = battle
                    .render_deployment_unit(&scene, &mine, None)
                    .unwrap()
                    .unwrap();
                assert_eq!(entity.tracks.len(), layers);
                assert_eq!(entity.tracks[1].texture, if flash { dir } else { mobile });
            }
        }
    }

    #[test]
    fn online_build_and_rotation_use_the_same_facings_as_save_validation() {
        use crate::{construction::MERCENARY_TENT, online::Operation};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, "rotation-test".into()).unwrap();
        state.resources.insert("realMoney".into(), 500);
        state.sync_preferences();
        let id = MERCENARY_TENT;
        let [x, y] = (32..64)
            .flat_map(|x| (32..64).map(move |y| [x, y]))
            .find(|&[x, y]| {
                [NE, NW]
                    .iter()
                    .all(|&dir| state.placement_type(&scene, id, "", x, y, dir).is_ok())
            })
            .unwrap();
        let buy = Operation::BuyBuilding(
            id,
            LayoutEdit {
                uid: String::new(),
                x,
                y,
                direction: NE,
                rotation_only: false,
            },
        );
        let apply = |op: &Operation, state: &State, scene: &Scene| {
            op.apply_server_observed(state, scene, 1_800_000_000_000, || Ok(42), |_| {})
        };
        scene.world.as_mut().unwrap().flash_rotations.clear();
        assert!(apply(&buy, &state, &scene).is_err());
        scene.world.as_mut().unwrap().flash_rotations.push(1003);
        let (built, _) = apply(&buy, &state, &scene).unwrap().unwrap();
        let uid = built.selected.as_ref().unwrap();
        let edit = built.begin_layout(&scene, uid, true).unwrap();
        assert_eq!(edit.direction, NW);
        let (rotated, _) = apply(&Operation::Layout(edit), &built, &scene)
            .unwrap()
            .unwrap();
        assert_eq!(rotated.entities[uid]["direction"], NW);
        rotated.validate_construction(&scene).unwrap();
        scene.world.as_mut().unwrap().flash_rotations.clear();
        assert!(rotated.validate_construction(&scene).is_err());
    }
}
