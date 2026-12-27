//! Native mission rules, ported from recovery/battle.py and pathing.py.
//! Those references cite the original SceneBattle/Units/Triggers Thumb addresses.
//! No guest or server calls. Tutorial script/bonuses are outside this module.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
mod ai;
pub(crate) mod art;
pub mod camera;
pub mod mission;
pub mod motion;
#[cfg(not(target_os = "emscripten"))]
mod occupancy;
mod raid;
pub mod selection;
mod tutorial;
mod vehicles;
pub use vehicles::TANK;
pub mod unit_classes;

pub use tutorial::{Tutorial, TutorialCommand, TutorialStep};
pub(crate) const ARTILLERY: u32 = 2015;
use crate::tuning::{
    ARTILLERY_MIN_DISTANCE, INFANTRY_BONUS_MULTIPLIER, INFANTRY_RESISTANCE_DIVISOR,
};

pub(crate) fn configure_damage_hints(scene: &mut crate::Scene) {
    let Some(loc) = &mut scene.localization else {
        return;
    };
    for (&id, catalog) in &mut loc.catalogs {
        // Keep the original localized strings when the pack matches the rules.
        if INFANTRY_BONUS_MULTIPLIER != 2 {
            let factor = INFANTRY_BONUS_MULTIPLIER;
            let text = match id {
                1 => format!(msg!(battle.infantry_damage, ru), factor = factor),
                2 => format!(msg!(battle.infantry_damage, zh), factor = factor),
                _ => format!(msg!(battle.infantry_damage, en), factor = factor),
            };
            catalog.insert("#ability_2".into(), text);
        }
        if INFANTRY_RESISTANCE_DIVISOR != 2 {
            let divisor = INFANTRY_RESISTANCE_DIVISOR;
            let text = match id {
                1 => format!(
                    msg!(battle.damage_from_infantry_divisor, ru),
                    divisor = divisor
                ),
                2 => format!(
                    msg!(battle.damage_from_infantry_divisor, zh),
                    divisor = divisor
                ),
                _ => format!(
                    msg!(battle.damage_from_infantry_divisor, en),
                    divisor = divisor
                ),
            };
            catalog.insert("#ability_7".into(), text);
        }
    }
}

fn reduced_damage(value: i32, divisor: i32) -> i32 {
    value / divisor + i32::from(value % divisor != 0)
}

pub const GRID: i32 = 128;
pub const OFFSET: i32 = 16;
const WAVE: [(i32, i32); 8] = [
    (1, 0),
    (-1, 0),
    (0, -1),
    (0, 1),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
];
const BACK: [(i32, i32); 8] = [
    (0, -1),
    (0, 1),
    (-1, 0),
    (1, 0),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];
fn idx(x: i32, y: i32) -> usize {
    (x * GRID + y) as usize
}
fn inside(x: i32, y: i32) -> bool {
    (0..GRID).contains(&x) && (0..GRID).contains(&y)
}
fn cheb(a: [i32; 2], b: [i32; 2]) -> i32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs())
}

#[derive(Clone, Copy)]
struct CellBounds {
    low: [i32; 2],
    high: [i32; 2],
}

impl CellBounds {
    fn distance_from(self, [x, y]: [i32; 2]) -> i32 {
        0.max(self.low[0] - x)
            .max(x - self.high[0])
            .max(self.low[1] - y)
            .max(y - self.high[1])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionCell {
    Free,
    LightUnit(u32),
    Blocked(u32),
}
impl CollisionCell {
    pub fn id(self) -> u32 {
        match self {
            Self::Free => 0,
            Self::LightUnit(id) | Self::Blocked(id) => id,
        }
    }
    fn allows_transit(self, heavy: bool) -> bool {
        match self {
            Self::Free => true,
            Self::LightUnit(_) => !heavy,
            Self::Blocked(_) => false,
        }
    }
}
/// Original repeated row-major sweeps and backtracking neighbour order.
/// Returns start..end, retaining the source's diagonal/corner-cutting rules.
pub fn trace(
    c: &[CollisionCell],
    start: [i32; 2],
    end: [i32; 2],
    dist: i32,
    heavy: bool,
) -> Option<Vec<[i32; 2]>> {
    if c.len() != 16384
        || !inside(start[0], start[1])
        || !end.iter().all(|n| (1..=126).contains(n))
        || !(0..=64).contains(&dist)
    {
        return None;
    }
    let m = distance_map(c, start, dist, heavy)?;
    let mut p = end;
    let mut out = vec![p];
    if m[idx(p[0], p[1])] == 0 {
        return None;
    }
    while m[idx(p[0], p[1])] != 1 {
        if out.len() > 128 || !p.iter().all(|v| (1..=126).contains(v)) {
            return None;
        }
        let mut best = 1024;
        let mut next = None;
        for (dx, dy) in BACK {
            let n = [p[0] + dx, p[1] + dy];
            let v = m[idx(n[0], n[1])];
            if v > 0 && v < best {
                best = v;
                next = Some(n);
            }
        }
        p = next?;
        out.push(p);
    }
    out.reverse();
    Some(out)
}
/// Same source sweeps as trace; shared by the moving-area overlay so selecting
/// a troop computes the field once instead of tracing every visible cell.
pub fn distance_map(
    c: &[CollisionCell],
    start: [i32; 2],
    dist: i32,
    heavy: bool,
) -> Option<Vec<i32>> {
    if c.len() != 16384 || !inside(start[0], start[1]) || !(0..=64).contains(&dist) {
        return None;
    }
    Some(distance_sweeps(c, start, dist, heavy, 16384, idx))
}

// The lab only reads a small window. Keep exactly the same sweep order and
// one-cell fringe in both layouts, including paths longer than the move limit.
fn distance_sweeps(
    c: &[CollisionCell],
    start: [i32; 2],
    dist: i32,
    heavy: bool,
    len: usize,
    offset: impl Fn(i32, i32) -> usize,
) -> Vec<i32> {
    let mut m = vec![0i32; len];
    let mut done = vec![false; len];
    m[offset(start[0], start[1])] = 1;
    loop {
        let mut changed = false;
        for x in (start[0] - dist).max(1)..=(start[0] + dist).min(126) {
            for y in (start[1] - dist).max(1)..=(start[1] + dist).min(126) {
                let k = offset(x, y);
                let v = m[k];
                if v == 0 || done[k] {
                    continue;
                }
                done[k] = true;
                for (dx, dy) in WAVE {
                    let nk = offset(x + dx, y + dy);
                    if done[nk] || !c[idx(x + dx, y + dy)].allows_transit(heavy) {
                        continue;
                    }
                    if m[nk] == 0 || m[nk] > v + 1 {
                        m[nk] = v + 1;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    m
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Definition {
    pub group: String,
    pub alias: String,
    pub model: String,
    pub width: i32,
    pub height: i32,
    pub health: i32,
    pub attack: i32,
    pub distance: i32,
    pub speed: i32,
    pub ability: i32,
    pub heavy: bool,
}
impl Definition {
    fn battle_kind(&self) -> &'static str {
        match self.group.as_str() {
            "units" => "unit",
            "decor" => "decor",
            "obstacles" => "obstacle",
            _ => "building",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SeedEntity {
    pub uid: String,
    pub id: u32,
    pub x: f64,
    pub y: f64,
    #[serde(default = "se")]
    pub d: String,
    #[serde(default = "neutral")]
    pub fraction: String,
}
fn se() -> String {
    "se".into()
}
fn neutral() -> String {
    "neutral".into()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Zone {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    #[serde(default, rename = "type")]
    pub kind: i32,
}
impl Zone {
    fn contains(&self, p: [i32; 2]) -> bool {
        self.x + OFFSET <= p[0]
            && p[0] < self.x + OFFSET + self.w
            && self.y + OFFSET <= p[1]
            && p[1] < self.y + OFFSET + self.h
    }
    fn contains_trigger(&self, p: [i32; 2], relaxed: bool) -> bool {
        // One-cell story checkpoints become strips; landing/AI geometry and
        // the tutorial's exact scripted cells keep their authored dimensions.
        let dx = i32::from(relaxed && self.kind != 2 && self.w == 1);
        let dy = i32::from(relaxed && self.kind != 2 && self.h == 1);
        p[0] >= self.x + OFFSET - dx
            && p[1] >= self.y + OFFSET - dy
            && p[0] < self.x + OFFSET + self.w + dx
            && p[1] < self.y + OFFSET + self.h + dy
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mission {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opponent: Option<crate::online::Opponent>,
    #[serde(default)]
    pub no_bonuses: bool,
    #[serde(default)]
    pub map_position: [i32; 2],
    #[serde(default)]
    pub map_marker: String,
    #[serde(default)]
    pub unlock_price: i64,
    #[serde(default)]
    pub parent: u32,
    #[serde(default)]
    pub awards: Vec<crate::systems::Award>,
    #[serde(default = "one")]
    pub min_descent: usize,
    pub mission: String,
    pub mission_id: u32,
    pub title: String,
    pub entities: Vec<SeedEntity>,
    pub obstacles: Vec<SeedEntity>,
    pub zones: Vec<Zone>,
    pub triggers: Vec<Value>,
    pub fractions: Vec<String>,
    pub locked: Vec<Value>,
    pub fog: [i32; 4],
    pub map_data: Vec<[i32; 3]>,
}
impl Mission {
    fn battle_entities(&self) -> impl Iterator<Item = &SeedEntity> {
        // The raid snapshot already contains scenery. Keep it out of the
        // mutable battle state sent with each online action.
        self.entities.iter().chain(
            self.obstacles
                .iter()
                .filter(|_| self.mission != crate::online::RAID),
        )
    }
}
fn one() -> usize {
    1
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HitClip {
    pub priority: u32,
    pub tracks: Vec<crate::Track>,
    #[serde(skip)]
    pub(crate) flash_tracks: Vec<crate::Track>,
}

impl HitClip {
    pub fn display_tracks(&self, flash: bool) -> &[crate::Track] {
        if flash && !self.flash_tracks.is_empty() {
            &self.flash_tracks
        } else {
            &self.tracks
        }
    }
}
// A single request-local entry shared by the search configurations.
// The read-only movement grid shares unchanged footprints across rollouts.
// An ignored UID or a mutable map always uses an independent grid.
#[cfg(not(target_os = "emscripten"))]
#[derive(Debug)]
struct RaidTerrain {
    mission: crate::shared::Shared<Mission>,
    defs: crate::shared::Shared<BTreeMap<u32, Definition>>,
    base: Vec<CollisionCell>,
    blockers: Vec<(usize, CollisionCell)>,
    occupancy: std::sync::Mutex<occupancy::RaidOccupancy>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub destroy_bonuses: crate::shared::Shared<BTreeMap<u32, Vec<crate::pvp::Drop>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pvp: Option<crate::pvp::Config>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<crate::battle_selection::Config>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tutorial_steps: Vec<TutorialStep>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hit_clips: crate::shared::Shared<BTreeMap<String, HitClip>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hit_types: crate::shared::Shared<BTreeMap<u32, String>>,
    pub defs: crate::shared::Shared<BTreeMap<u32, Definition>>,
    pub missions: crate::shared::Shared<BTreeMap<String, crate::shared::Shared<Mission>>>,
    #[serde(default)]
    pub views: crate::shared::Shared<BTreeMap<String, crate::shared::Shared<MissionView>>>,
    #[serde(skip)]
    pub campaign_ground: BTreeMap<String, crate::TerrainLayer>,
    #[serde(default)]
    pub sprites: crate::shared::Shared<BTreeMap<String, Vec<crate::Track>>>,
    #[serde(default)]
    pub animations: crate::shared::Shared<BTreeMap<String, Vec<crate::Track>>>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_checkpoint: Option<ai::Checkpoint>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    lab_self_play: Option<std::sync::Arc<ai::LabSelfPlayController>>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_objective: Option<ai::LabObjective>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_roster_limit: Option<usize>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_manual_defence: bool,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_rollout: bool,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    lab_terrain: std::sync::OnceLock<std::sync::Arc<RaidTerrain>>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    lab_boards: Option<std::sync::Arc<std::sync::Mutex<Vec<Battle>>>>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_split_turns: bool,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_pvp_evaluation: ai::RaidEvaluationTerms,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_search_repair: Option<ai::RaidSearchRepair>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_decisions: Option<std::sync::Arc<ai::LabDecisionLog>>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    pub(crate) lab_hyena: Option<std::sync::Arc<ai::HyenaController>>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    raid_siege: Option<ai::RaidSiegeTurn>,
}
#[cfg(not(target_os = "emscripten"))]
pub use ai::{
    Checkpoint, LabExports, LabObjective, LabRaidAttackFocus, LabRaidAttackGate, LabRaidAttackMode,
    LabRaidControllerMode, LabRaidDefenceLabels, LabRaidDefender, LabRaidGoalModel,
    LabRaidOutcomeModel, LabRaidOutcomeStrategy, LabRaidTeacherJob, LabReanalysis, LabScenario,
    LabSelfPlay, LabSelfPlayPolicy, LabSelfPlayValue, LabSuite, RaidAttackModel, RaidAttackSession,
    RaidBoardHeads, RaidDefenceReport, RaidGumbelRoot, RaidLabCourse, RaidNativeReplayAudit,
    RaidPlanSearchMode, RaidRootReport, RaidSearchRepair, RaidSiegeExperiment, RaidSiegeModel,
    RaidTrainingSchedule, benchmark_lab, compare_raid_depths, configure_lab,
    configure_pvp_playtest, configure_raid_siege, configure_self_play_lab,
    evaluate_raid_attack_plans, evaluate_raid_controller, evaluate_raid_starts, exam_lab_puzzles,
    export_raid_defence_labels, inspect_lab_position, inspect_self_play_positions,
    lab_puzzle_definitions, load_lab_puzzle_file, raid_star_self_play, raid_star_training_schedule,
    reanalyze_self_play, replay_native_siege, replay_native_siege_with_policy, run_lab_self_play,
    stream_lab_puzzles, train_lab,
};
impl Config {
    #[cfg(not(target_os = "emscripten"))]
    pub(crate) fn retain_lab_settings(&mut self, source: &Self) {
        self.lab_checkpoint.clone_from(&source.lab_checkpoint);
        self.lab_self_play.clone_from(&source.lab_self_play);
        self.lab_objective = source.lab_objective;
        self.lab_roster_limit = source.lab_roster_limit;
        self.lab_manual_defence = source.lab_manual_defence;
    }

    /// Resolve one unit/model consistently for idle and action playback.
    /// Some original heroes have no enemy palette; their own canonical art
    /// still supplies all eight facings, unlike four-way base-map variants.
    pub(crate) fn unit_tracks(
        &self,
        id: u32,
        model: Option<&str>,
        enemy: bool,
        facing: &str,
        pose: &str,
    ) -> Option<&Vec<crate::Track>> {
        let desired = crate::zombies::sprite_side(enemy);
        let canonical = if crate::zombies::IDS.contains(&id) {
            "black"
        } else {
            "yellow"
        };
        let id_key = id.to_string();
        let base = &self.defs.get(&id)?.model;
        // An enemy palette always takes precedence over a friendly silhouette.
        // Hero-only canonical art is tinted by the renderer as a final fallback.
        for side in [desired, canonical] {
            for (idle, action) in model
                .into_iter()
                .map(|m| (m, m))
                .chain(std::iter::once((id_key.as_str(), base.as_str())))
            {
                let (catalog, key) = if pose == "idle" {
                    (&self.sprites, format!("{idle}/{side}/{facing}"))
                } else {
                    (&self.animations, format!("{action}/{side}/{facing}/{pose}"))
                };
                if let Some(t) = catalog.get(&key).filter(|t| !t.is_empty()) {
                    return Some(t);
                }
            }
            if desired == canonical {
                break;
            }
        }
        None
    }
    pub fn needs_enemy_tint(&self, id: u32, model: Option<&str>, facing: &str, pose: &str) -> bool {
        let Some(def) = self.defs.get(&id) else {
            return false;
        };
        let id_key = id.to_string();
        !model
            .into_iter()
            .chain(std::iter::once(if pose == "idle" {
                id_key.as_str()
            } else {
                def.model.as_str()
            }))
            .any(|name| {
                let (catalog, key) = if pose == "idle" {
                    (&self.sprites, format!("{name}/black/{facing}"))
                } else {
                    (&self.animations, format!("{name}/black/{facing}/{pose}"))
                };
                catalog.get(&key).is_some_and(|t| !t.is_empty())
            })
    }

    pub fn campaign(&self) -> impl DoubleEndedIterator<Item = &Mission> {
        self.missions
            .values()
            .map(|m| &**m)
            .filter(|m| !matches!(m.mission_id, 5000 | 5990) && m.opponent.is_none())
    }
    pub fn campaign_names(&self) -> impl DoubleEndedIterator<Item = &String> {
        self.missions
            .iter()
            .filter(|(_, m)| !matches!(m.mission_id, 5000 | 5990) && m.opponent.is_none())
            .map(|(k, _)| k)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MissionView {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ground_details: crate::TerrainLayer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground_detail_layer: Option<usize>,
    pub terrain: crate::TerrainLayer,
    pub camera: [f64; 3],
    pub sprites: BTreeMap<String, Vec<crate::Track>>,
    pub fences: BTreeMap<String, Vec<crate::Track>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArmyUnit {
    pub uid: String,
    pub type_id: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Unit {
    pub uid: String,
    pub id: u32,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub direction: String,
    pub fraction: String,
    pub w: i32,
    pub h: i32,
    pub hp: i32,
    pub hp_max: i32,
    pub attack: i32,
    pub distance: i32,
    // Replay frames contain units independently of the battle session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) artillery_blind: bool,
    pub speed: i32,
    pub ability: i32,
    pub heavy: bool,
    pub enemy: bool,
    pub own: bool,
    pub mode: i32,
    pub zone: [i32; 4],
    pub target: Option<String>,
    pub appropriate: bool,
    pub damaged: bool,
    pub profile: Option<String>,
    pub pending: bool,
    pub by_trigger: bool,
}
impl Unit {
    pub(crate) fn same_render_state(&self, other: &Self) -> bool {
        self.id == other.id
            && self.kind == other.kind
            && self.x.to_bits() == other.x.to_bits()
            && self.y.to_bits() == other.y.to_bits()
            && self.direction == other.direction
            && self.fraction == other.fraction
            && self.w == other.w
            && self.h == other.h
            && self.hp == other.hp
            && self.hp_max == other.hp_max
            && self.enemy == other.enemy
            && self.profile.is_some() == other.profile.is_some()
            && self.damaged == other.damaged
    }

    /// The supported decor.xml items with canPass=1. Fences and wire share
    /// the decor group, but remain physical, destructible barriers.
    pub fn passable_decor(&self) -> bool {
        passable_decoration(&self.kind, self.id)
    }
    fn collision_body(&self) -> CollisionCell {
        if self.passable_decor() {
            CollisionCell::Free
        } else if self.kind == "unit" && !self.heavy {
            CollisionCell::LightUnit(self.id)
        } else {
            CollisionCell::Blocked(self.id)
        }
    }
    /// SceneBattle distinguishes enemy troops by bIsEnemy, while every
    /// destructible Building (including fences tagged player in mission XML)
    /// can be targeted. The map fraction alone is not an ownership flag.
    pub fn player_target(&self) -> bool {
        !self.own
            && !self.passable_decor()
            && ((self.kind == "unit" && self.enemy)
                || matches!(self.kind.as_str(), "building" | "decor"))
    }
    fn keeps_fraction_alive(&self, fraction: &str) -> bool {
        self.hp > 0
            && self.fraction == fraction
            && !self.passable_decor()
            && !matches!(self.id, 3001 | 3002 | 3010 | 3011)
            && matches!(self.kind.as_str(), "unit" | "building" | "decor")
    }
    pub fn cell(&self) -> [i32; 2] {
        [self.x as i32, self.y as i32]
    }
    pub fn size(&self) -> [i32; 2] {
        if ["se", "nw"].contains(&self.direction.as_str()) {
            [self.w, self.h]
        } else {
            [self.h, self.w]
        }
    }
    pub fn distance_to(&self, t: &Unit) -> i32 {
        t.distance_from(self.cell())
    }
    fn distance_bounds(&self) -> CellBounds {
        let [x, y] = self.cell();
        if self.kind == "unit" || (self.w == 1 && self.h == 1) {
            return CellBounds {
                low: [x, y],
                high: [x, y],
            };
        }
        let [w, h] = self.size();
        let [left, top] = [x - w / 2, y - h / 2];
        CellBounds {
            low: [left, top],
            high: [left + w - 1, top + h - 1],
        }
    }
    fn distance_from(&self, a: [i32; 2]) -> i32 {
        self.distance_bounds().distance_from(a)
    }
    fn can_move_and_attack(&self) -> bool {
        self.ability == 10
    }
    fn is_player_reinforcement(&self) -> bool {
        self.by_trigger && !self.enemy && self.kind == "unit" && self.fraction == "player"
    }
    fn has_infantry_damage_bonus(&self) -> bool {
        self.ability == 11
    }
    fn resists_infantry(&self) -> bool {
        self.ability == 7
    }
    pub fn range(&self) -> i32 {
        if self.can_move_and_attack() {
            self.speed + 1
        } else {
            self.distance
        }
    }
    pub fn min_distance(&self) -> i32 {
        if self.artillery_blind {
            ARTILLERY_MIN_DISTANCE
        } else {
            0
        }
    }
    // A unit joining a volley cannot charge. A selected unit may do so.
    fn direct_fire_at(&self, gap: i32) -> bool {
        gap >= self.min_distance() && gap <= self.distance
    }
    fn attack_at(&self, gap: i32) -> bool {
        gap >= self.min_distance() && gap <= self.range()
    }
    #[cfg(not(target_os = "emscripten"))]
    fn attack_gap(&self, gap: i32) -> i32 {
        (gap - self.range()).max(self.min_distance() - gap).max(0)
    }
    fn volley_at(&self, target: &Unit, selected: bool) -> bool {
        let gap = self.distance_to(target);
        if selected {
            self.attack_at(gap)
        } else {
            self.direct_fire_at(gap)
        }
    }
    fn infection(&self, target: &Unit) -> Option<u32> {
        if !crate::zombies::IDS.contains(&self.id)
            || target.kind != "unit"
            || target.heavy
            || crate::zombies::IDS.contains(&target.id)
            || self.enemy == target.enemy
        {
            return None;
        }
        Some(crate::zombies::infected_type(target.id))
    }

    pub fn damage_to(&self, t: &Unit) -> i32 {
        if self.infection(t).is_some() {
            return t.hp.max(0);
        }
        let mut a = self.attack;
        if self.has_infantry_damage_bonus() && t.kind == "unit" && !t.heavy && a != 0 {
            a = a.saturating_mul(INFANTRY_BONUS_MULTIPLIER);
        }
        if self.kind == "unit" && !self.heavy && t.kind == "unit" && t.resists_infantry() {
            a = reduced_damage(a, INFANTRY_RESISTANCE_DIVISOR);
        }
        a
    }
    fn can_attack(&self) -> bool {
        [1, 2, 4].contains(&self.mode) && (self.kind == "unit" || self.attack != 0)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Trigger {
    pub name: String,
    pub on: bool,
    pub events: Vec<Value>,
    pub actions: Vec<Value>,
    pub done: Vec<bool>,
    pub conditions: Vec<Value>,
}
/// Persisted only for missions opened with original story presentation. Old
/// saves omit this whole field and keep their original checksum representation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoryFlow {
    pub message: Option<StoryMessage>,
    tasks: VecDeque<StoryTask>,
    #[serde(skip)]
    pumping: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoryMessage {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub canonical_phrases: bool,
    pub mask: String,
    pub phrase: usize,
    trigger: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum StoryTask {
    Trigger(usize),
    Event {
        code: i32,
        data: Value,
        trigger: usize,
        event: usize,
    },
    Results(usize),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Queued {
    Move {
        u: usize,
        end: [i32; 2],
        start: Option<[i32; 2]>,
        route: Option<Vec<[i32; 2]>>,
    },
    Attack(usize, usize),
    Death(usize, usize),
}
/// Committed turn presentation only. Excluded from saves/checksums: a restart
/// resumes the durable final state rather than replaying an old turn or reward.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum VisualEvent {
    Move {
        uid: String,
        route: Vec<[i32; 2]>,
    },
    Attack {
        uid: String,
        target: String,
        damage: i32,
        facing: String,
        #[serde(default, skip_serializing_if = "no_loot")]
        loot: [i32; 3],
        #[serde(default, skip_serializing_if = "no_stars")]
        stars: [u32; 2],
    },
    Death {
        uid: String,
    },
}
fn no_loot(loot: &[i32; 3]) -> bool {
    *loot == [0; 3]
}
fn no_stars(stars: &[u32; 2]) -> bool {
    *stars == [0; 2]
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Battle {
    /// Older active battles keep their original unit definitions until return.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unit_balance_v2: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unit_balance_v3: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unit_balance_v4: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unit_balance_v5: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) vehicle_skills: bool,
    // In 0.7.4 only a volley that killed a squad unlocked a maneuver.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    maneuver_after_shot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    maneuver: Option<String>,
    // Keep the active UID in the original save field. Older saves have no tail.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    maneuver_queue: VecDeque<String>,
    // Battles saved before 0.7.4 keep unrestricted fire when this field is absent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    artillery_blind: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pvp: Option<crate::pvp::Arena>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tutorial: Option<Tutorial>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_request: Option<crate::battle_camera::Request>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<StoryFlow>,
    pub mission: String,
    pub phase: String,
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub puzzle_result: Option<String>,
    pub energy: i32,
    pub units: Vec<Unit>,
    pub roster: Vec<ArmyUnit>,
    pub triggers: Vec<Trigger>,
    pub log: Vec<String>,
    queue: VecDeque<Queued>,
    pending_deaths: BTreeSet<usize>,
    route_shortest: Vec<[i32; 2]>,
    #[serde(skip)]
    pub visuals: Vec<VisualEvent>,
    #[serde(skip)]
    campaign_reinforcements: BTreeMap<u32, Definition>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lab_played: Option<ai::LabPlayedPositions>,
    #[cfg(not(target_os = "emscripten"))]
    #[serde(skip)]
    raid_defence_report: Option<ai::RaidDefenceReport>,
}
pub(crate) fn unit_balance(v2: bool, v4: bool, id: u32, health: i32, speed: i32) -> (i32, i32) {
    if !v2 && crate::balance::hyena(id) {
        (health - 1, speed - 1)
    } else if !v4 && id == crate::online::ZOMBIE {
        (health, speed - 1)
    } else {
        (health, speed)
    }
}

pub(crate) fn unit_distance(v3: bool, v5: bool, id: u32, distance: i32) -> i32 {
    if (!v3 && crate::balance::hyena(id)) || (!v5 && id == crate::balance::CANNON) {
        distance - 1
    } else {
        distance
    }
}

fn battle_attack(d: &Definition, opponent: Option<&crate::online::Opponent>, uid: &str) -> i32 {
    if d.group == "buildings" && opponent.and_then(|o| o.construction_stage(uid)).is_some() {
        0
    } else {
        d.attack
    }
}

impl Battle {
    pub fn new(c: &Config, name: &str, roster: Vec<ArmyUnit>) -> Result<Self, String> {
        #[cfg(not(target_os = "emscripten"))]
        let roster = if name == crate::online::RAID
            && let Some(limit) = c.lab_roster_limit
        {
            roster.into_iter().take(limit).collect()
        } else {
            roster
        };
        let m = c.missions.get(name).ok_or("Unknown mission")?;
        if name == "tutorial_mission" && c.tutorial_steps.len() != 27 {
            return Err(
                "Tutorial choreography is not supported in the normal mission engine".into(),
            );
        }
        let vehicle_skills = !matches!(name, "tutorial_mission" | "pvptutorial_1");
        let mut b = Self {
            unit_balance_v2: true,
            unit_balance_v3: true,
            unit_balance_v4: true,
            unit_balance_v5: true,
            vehicle_skills,
            maneuver_after_shot: vehicle_skills,
            maneuver: None,
            maneuver_queue: VecDeque::new(),
            artillery_blind: true,
            pvp: (name == "pvptutorial_1" || m.opponent.is_some()).then(crate::pvp::Arena::empty),
            tutorial: (name == "tutorial_mission").then(Tutorial::default),
            camera_request: None,
            story: None,
            mission: name.into(),
            phase: "placement".into(),
            result: None,
            puzzle_result: None,
            energy: 0,
            units: vec![],
            roster,
            triggers: vec![],
            log: vec![],
            queue: VecDeque::new(),
            pending_deaths: BTreeSet::new(),
            route_shortest: vec![],
            visuals: vec![],
            campaign_reinforcements: BTreeMap::new(),
            #[cfg(not(target_os = "emscripten"))]
            lab_played: None,
            #[cfg(not(target_os = "emscripten"))]
            raid_defence_report: None,
        };
        for e in m.battle_entities() {
            b.add(c, e, false, b.pvp.is_none())?;
        }
        for t in &m.triggers {
            let mut a = vec![];
            for v in t["actions"].as_array().ok_or("Invalid mission actions")? {
                let name = v["name"].as_str().unwrap_or("");
                if ![
                    "MessageBoxAction",
                    "CloseMissionAction",
                    "SpawnEntityAction",
                    "ShowEntityAction",
                    "SetTargetForIA",
                    "Complete_Objective",
                    "MoveCameraAction",
                    "ActiveTriggerAction",
                ]
                .contains(&name)
                {
                    continue;
                }
                if name == "MessageBoxAction" {
                    a.insert(0, v.clone());
                } else {
                    a.push(v.clone());
                }
            }
            b.triggers.push(Trigger {
                name: t["name"].as_str().unwrap_or("").into(),
                on: true,
                events: t["events"].as_array().cloned().unwrap_or_default(),
                done: vec![false; a.len()],
                actions: a,
                conditions: t["conditions"].as_array().cloned().unwrap_or_default(),
            });
        }
        Ok(b)
    }
    fn add(
        &mut self,
        c: &Config,
        e: &SeedEntity,
        spawned: bool,
        mission: bool,
    ) -> Result<usize, String> {
        let opponent = c
            .missions
            .get(&self.mission)
            .and_then(|m| m.opponent.as_ref());
        let guard = opponent.and_then(|o| o.upgraded_guards.get(&e.id));
        let d = c
            .defs
            .get(&e.id)
            .ok_or("Unknown battle entity definition")?;
        let guard = guard.filter(|_| d.group == "units" && e.fraction == "enemy");
        let reinforcement = (spawned && d.group == "units" && e.fraction == "player")
            .then(|| self.campaign_reinforcements.get(&e.id))
            .flatten();
        let d = guard.or(reinforcement).unwrap_or(d);
        let (health, speed) = unit_balance(
            self.unit_balance_v2 || guard.is_some(),
            self.unit_balance_v4 || guard.is_some(),
            e.id,
            d.health,
            d.speed,
        );
        let kind = d.battle_kind();
        let tutorial_friend = self.tutorial.is_some()
            && [2001, 2003, 2005, 2007, 2008, 2009, 2028, 2100].contains(&e.id);
        let own = kind == "unit"
            && mission
            && self.mission != crate::online::RAID
            && [2100, 2114].contains(&e.id);
        let enemy = kind == "unit"
            && if mission {
                !own && !tutorial_friend
            } else {
                e.fraction != "player"
            };
        let i = self.units.len();
        self.units.push(Unit {
            uid: e.uid.clone(),
            id: e.id,
            kind: kind.into(),
            x: e.x + OFFSET as f64,
            y: e.y + OFFSET as f64,
            direction: e.d.clone(),
            fraction: e.fraction.clone(),
            w: d.width,
            h: d.height,
            hp: health,
            hp_max: health,
            attack: battle_attack(d, opponent, &e.uid),
            artillery_blind: self.artillery_blind && e.id == ARTILLERY,
            // A raid can also supply a guard definition with its range already
            // frozen at the time the opponent was selected.
            distance: unit_distance(
                self.unit_balance_v3 || guard.is_some(),
                self.unit_balance_v5,
                e.id,
                d.distance,
            ),
            speed,
            ability: d.ability,
            heavy: d.heavy,
            enemy,
            own: own || (spawned && kind == "unit" && !enemy),
            mode: if spawned || self.tutorial.is_some() && kind == "unit" {
                2
            } else {
                0
            },
            zone: [0; 4],
            target: None,
            appropriate: e.fraction != "neutral",
            damaged: false,
            profile: None,
            pending: false,
            by_trigger: spawned,
        });
        Ok(i)
    }
    pub(crate) fn is_campaign(&self) -> bool {
        self.pvp.is_none() && self.tutorial.is_none()
    }
    pub(crate) fn visual_unit_model<'a>(
        &self,
        config: &'a Config,
        unit: &Unit,
        upgrade: impl FnOnce(u32) -> Option<&'a str>,
    ) -> Option<&'a str> {
        if unit.enemy {
            config
                .missions
                .get(&self.mission)?
                .opponent
                .as_ref()?
                .upgraded_guards
                .get(&unit.id)
                .filter(|guard| guard.model != config.defs[&unit.id].model)
                .map(|guard| guard.model.as_str())
        } else if unit.profile.is_some() || self.is_campaign() && unit.is_player_reinforcement() {
            upgrade(unit.id)
        } else {
            None
        }
    }
    pub(crate) fn set_campaign_reinforcements(&mut self, defs: BTreeMap<u32, Definition>) {
        for u in self
            .units
            .iter_mut()
            .filter(|u| u.is_player_reinforcement())
        {
            if let Some(d) = defs.get(&u.id) {
                let (health, speed) = unit_balance(
                    self.unit_balance_v2,
                    self.unit_balance_v4,
                    u.id,
                    d.health,
                    d.speed,
                );
                if u.hp > 0 {
                    // Upgrade reinforcements already present in older saves without healing their wounds.
                    u.hp = (health - (u.hp_max - u.hp)).max(1).min(health);
                }
                u.hp_max = health;
                u.speed = speed;
                u.attack = d.attack;
                u.distance =
                    unit_distance(self.unit_balance_v3, self.unit_balance_v5, u.id, d.distance);
            }
        }
        self.campaign_reinforcements = defs;
    }
    pub fn index(&self, uid: &str) -> Option<usize> {
        self.units.iter().position(|u| u.uid == uid)
    }
    fn alive(&self, i: usize) -> bool {
        self.units[i].hp > 0 && !self.pending_deaths.contains(&i)
    }
    fn own(&self) -> Vec<usize> {
        self.units
            .iter()
            .enumerate()
            .filter(|(_, u)| u.own && u.hp > 0)
            .map(|(i, _)| i)
            .collect()
    }
    fn attackers(&self) -> (Vec<usize>, Vec<usize>) {
        let mut enemies = vec![];
        let mut buildings = vec![];
        for (i, u) in self.units.iter().enumerate() {
            if u.hp < 1 {
                continue;
            }
            if u.kind == "unit" && u.enemy {
                enemies.push(i);
            } else if ["building", "decor"].contains(&u.kind.as_str())
                && (u.can_attack() || (self.mission == crate::online::RAID && u.attack > 0))
                && !u.damaged
                && u.appropriate
            {
                buildings.push(i);
            }
        }
        (enemies, buildings)
    }
    pub(crate) fn movement_heavy(&self, u: &Unit) -> bool {
        if self.mission == crate::online::RAID {
            return u.heavy;
        }
        // Campaign scripts were authored for the original movement rules.
        matches!(u.id, 2006 | 2007 | 2009 | 2011 | 2015)
    }

    fn movement_body(&self, u: &Unit) -> CollisionCell {
        if self.mission == crate::online::RAID || u.kind != "unit" {
            return u.collision_body();
        }
        if (2000..3000).contains(&u.id) && !self.movement_heavy(u) {
            CollisionCell::LightUnit(u.id)
        } else {
            CollisionCell::Blocked(u.id)
        }
    }

    pub fn collisions(&self, c: &Config) -> Vec<CollisionCell> {
        self.collisions_ignoring(c, None)
    }
    #[cfg(not(target_os = "emscripten"))]
    fn raid_terrain<'a>(c: &'a Config, m: &crate::shared::Shared<Mission>) -> &'a RaidTerrain {
        c.lab_terrain.get_or_init(|| {
            let base = Self::collision_background(m);
            let mut filled = base.clone();
            Self::stationary_blockers(&mut filled, c, m, true);
            let blockers = filled
                .into_iter()
                .enumerate()
                .filter(|&(i, cell)| cell != base[i])
                .collect();
            std::sync::Arc::new(RaidTerrain {
                mission: m.clone(),
                defs: c.defs.clone(),
                base,
                blockers,
                occupancy: Default::default(),
            })
        })
    }

    #[cfg(target_os = "emscripten")]
    fn movement_map(&self, c: &Config) -> Vec<CollisionCell> {
        self.collisions(c)
    }

    fn collisions_ignoring(&self, c: &Config, ignore: Option<&str>) -> Vec<CollisionCell> {
        let m = &c.missions[&self.mission];
        #[cfg(not(target_os = "emscripten"))]
        if c.lab_rollout && self.mission == crate::online::RAID {
            let terrain = Self::raid_terrain(c, m);
            // Holding a Shared clone forces later edits through copy-on-write.
            // A changed request must never read terrain from an older mission.
            if std::ptr::eq(&*terrain.mission, &**m) && std::ptr::eq(&*terrain.defs, &*c.defs) {
                let mut out = terrain.base.clone();
                self.occupy_units(&mut out, ignore);
                for &(i, cell) in &terrain.blockers {
                    if out[i] == CollisionCell::Free {
                        out[i] = cell;
                    }
                }
                return out;
            }
        }
        let mut out = Self::collision_background(m);
        self.occupy_units(&mut out, ignore);
        Self::stationary_blockers(&mut out, c, m, self.mission == crate::online::RAID);
        out
    }

    fn collision_background(m: &Mission) -> Vec<CollisionCell> {
        let [fx, fy, fw, fh] = m.fog;
        let grid = GRID as usize;
        let x0 = fx.clamp(0, GRID) as usize;
        let x1 = (fx + fw).clamp(0, GRID) as usize;
        let y0 = fy.clamp(0, GRID) as usize;
        let y1 = (fy + fh).clamp(0, GRID) as usize;
        let mut out = vec![CollisionCell::Blocked(80000); grid * grid];
        if x0 < x1 && y0 < y1 {
            for row in out[x0 * grid..x1 * grid].chunks_exact_mut(grid) {
                row[y0..y1].fill(CollisionCell::Free);
            }
        }
        // Water always overrides other occupants. All later writes require Free.
        for [x, y, v] in &m.map_data {
            if *v == 7000 && *x >= fx && *x < fx + fw && *y >= fy && *y < fy + fh && inside(*x, *y)
            {
                out[idx(*x, *y)] = CollisionCell::Blocked(7000);
            }
        }
        out
    }

    fn footprint(&self, e: &Unit) -> Option<([i32; 2], [i32; 2], CollisionCell)> {
        if e.pending
            || (e.kind == "unit" && e.hp < 1)
            || (["building", "decor"].contains(&e.kind.as_str()) && e.damaged)
        {
            return None;
        }
        let [mut w, mut h] = e.size();
        let [mut x, mut y] = e.cell();
        if (8000..=8100).contains(&e.id) {
            let fx = e.x - x as f64;
            let fy = e.y - y as f64;
            if fx > 0.25 {
                x += 1;
                w = 2;
            }
            if 1. - fx < 0.25 {
                w = 1;
            }
            if fy > 0.25 {
                y += 1;
                h = 2;
            }
            if 1. - fy < 0.25 {
                h = 1;
            }
        }
        Some(([x, y], [w, h], self.movement_body(e)))
    }
    fn occupy_units(&self, out: &mut [CollisionCell], ignore: Option<&str>) {
        for e in &self.units {
            if Some(e.uid.as_str()) != ignore
                && let Some((pos, size, body)) = self.footprint(e)
            {
                Self::occupy(out, pos, size, body);
            }
        }
    }

    fn stationary_blockers(out: &mut [CollisionCell], c: &Config, m: &Mission, raid: bool) {
        if raid {
            for e in &m.obstacles {
                let d = &c.defs[&e.id];
                Self::occupy(
                    out,
                    [e.x as i32 + OFFSET, e.y as i32 + OFFSET],
                    [d.width, d.height],
                    CollisionCell::Blocked(e.id),
                );
            }
        }
        for (row, runs) in m.locked.iter().enumerate() {
            if let Some(a) = runs.as_array() {
                for pair in a.chunks_exact(2) {
                    if let (Some(start), Some(end)) = (pair[0].as_i64(), pair[1].as_i64()) {
                        for y in start..end {
                            let (x, y) = (row as i32 + OFFSET, y as i32 + OFFSET);
                            if inside(x, y) && out[idx(x, y)] == CollisionCell::Free {
                                out[idx(x, y)] = CollisionCell::Blocked(7008);
                            }
                        }
                    }
                }
            }
        }
    }

    fn occupy(map: &mut [CollisionCell], [x, y]: [i32; 2], [w, h]: [i32; 2], cell: CollisionCell) {
        for px in x - w / 2..x - w / 2 + w {
            for py in y - h / 2..y - h / 2 + h {
                if inside(px, py) && map[idx(px, py)] == CollisionCell::Free {
                    map[idx(px, py)] = cell;
                }
            }
        }
    }
    fn free(c: &[CollisionCell], p: [i32; 2]) -> bool {
        inside(p[0], p[1]) && c[idx(p[0], p[1])] == CollisionCell::Free
    }
    pub fn available(&self, t: u32) -> usize {
        self.roster
            .iter()
            .filter(|u| {
                u.type_id == t
                    && !self
                        .units
                        .iter()
                        .any(|e| e.profile.as_ref() == Some(&u.uid))
            })
            .count()
    }
    /// Keep the campaign's authored areas. PvP draws the free portions of
    /// each landing patch using the same collision map as place/reposition.
    pub fn landing_highlights(&self, c: &Config, dragged: Option<&str>) -> Vec<[f64; 4]> {
        let map =
            (self.mission == crate::online::RAID).then(|| self.collisions_ignoring(c, dragged));
        let blocked = |x, y| {
            map.as_ref()
                .is_some_and(|grid| !Self::free(grid, [x + OFFSET, y + OFFSET]))
        };
        let mut rects = Vec::new();
        for z in c.missions[&self.mission]
            .zones
            .iter()
            .filter(|z| z.kind == 2)
        {
            let right = z.x + z.w;
            let bottom = z.y + z.h;
            if map.is_none() || !(z.x..right).any(|x| (z.y..bottom).any(|y| blocked(x, y))) {
                rects.push([z.x as f64, z.y as f64, z.w as f64, z.h as f64]);
                continue;
            }
            for y in z.y..bottom {
                let mut start = z.x;
                for x in z.x..=right {
                    if x == right || blocked(x, y) {
                        if x > start {
                            rects.push([start as f64, y as f64, (x - start) as f64, 1.]);
                        }
                        start = x + 1;
                    }
                }
            }
        }
        rects
    }

    /// The preview and drop must agree, including descent zones and tutorial
    /// snapping. A rejected pointer drop is a cancellation, not a model error.
    pub fn placement_cell(&self, c: &Config, p: [i32; 2], t: u32) -> Option<[i32; 2]> {
        self.placement_cell_ignoring(c, p, t, None)
    }
    fn placement_cell_ignoring(
        &self,
        c: &Config,
        p: [i32; 2],
        t: u32,
        ignore: Option<&str>,
    ) -> Option<[i32; 2]> {
        if self.pvp_intro_active(c) {
            return None;
        }
        if self.phase != "placement" || self.story.as_ref().is_some_and(|s| s.message.is_some()) {
            return None;
        }
        let p = if self.tutorial.is_some() {
            let step = self.tutorial_step(c)?;
            if ![2, 3].contains(&step.id) || t != 2001 || cheb(p, step.point()) > 1 {
                return None;
            }
            step.point()
        } else {
            p
        };
        let internal = [p[0] + OFFSET, p[1] + OFFSET];
        let m = &c.missions[&self.mission];
        if self.tutorial.is_none() && !m.zones.iter().any(|z| z.kind == 2 && z.contains(internal))
            || !Self::free(&self.collisions_ignoring(c, ignore), internal)
        {
            return None;
        }
        Some(p)
    }
    pub fn place(&mut self, c: &Config, p: [i32; 2], t: u32) -> Result<bool, String> {
        let Some(p) = self.placement_cell(c, p, t) else {
            return Ok(false);
        };
        let Some(profile) = self
            .roster
            .iter()
            .find(|u| {
                u.type_id == t
                    && !self
                        .units
                        .iter()
                        .any(|e| e.profile.as_ref() == Some(&u.uid))
            })
            .map(|u| u.uid.clone())
        else {
            return Ok(false);
        };
        let uid = (1..)
            .map(|n| format!("player_{n}"))
            .find(|uid| !self.units.iter().any(|u| u.uid == *uid))
            .unwrap();
        let i = self.add(
            c,
            &SeedEntity {
                uid,
                id: t,
                x: p[0] as f64,
                y: p[1] as f64,
                d: self.landing_direction(c, p).into(),
                fraction: "player".into(),
            },
            false,
            false,
        )?;
        self.units[i].own = true;
        self.units[i].mode = 2;
        self.units[i].profile = Some(profile);
        if self.tutorial.is_some() {
            self.units[i].direction = "se".into();
            self.tutorial_next(c)?;
        }
        Ok(true)
    }
    /// SceneBattle.getStartUnitDirectionOfPosX:Y: faces inward from the
    /// nearest fog edge. Equal distances retain the source NE default.
    pub fn landing_direction(&self, c: &Config, p: [i32; 2]) -> &'static str {
        let [x, y, w, h] = c.missions[&self.mission].fog;
        let (left, top, right, bottom) = (
            p[0] + OFFSET - x,
            p[1] + OFFSET - y,
            x + w - p[0] - OFFSET,
            y + h - p[1] - OFFSET,
        );
        let mut d = "ne";
        if left < top && left < bottom {
            d = "se"
        }
        if top < left && top < right {
            d = "sw"
        }
        if bottom < left && bottom < right {
            d = "ne"
        }
        if right < bottom && right < top {
            d = "nw"
        }
        d
    }
    pub fn can_reposition(&self, c: &Config, uid: &str, p: [i32; 2]) -> bool {
        self.tutorial.is_none()
            && self.index(uid).is_some_and(|i| {
                let u = &self.units[i];
                u.own
                    && u.profile.is_some()
                    && self
                        .placement_cell_ignoring(c, p, u.id, Some(uid))
                        .is_some()
            })
    }
    pub fn reposition(&mut self, c: &Config, uid: &str, p: [i32; 2]) -> bool {
        if !self.can_reposition(c, uid, p) {
            return false;
        }
        let i = self.index(uid).unwrap();
        let d = self.landing_direction(c, p);
        self.units[i].x = (p[0] + OFFSET) as f64;
        self.units[i].y = (p[1] + OFFSET) as f64;
        self.units[i].direction = d.into();
        true
    }
    pub fn start(&mut self, c: &Config) -> Result<(), String> {
        if self.pvp_intro_active(c) {
            return Err(msg!(mission.finish_the_briefing_first, ru).into());
        }
        if self.tutorial.is_some() && self.tutorial_id(c) != 4 {
            return Err(msg!(battle.finish_the_tutorial_deployment_first, ru).into());
        }
        if self.phase != "placement"
            || self.story.as_ref().is_some_and(|s| s.message.is_some())
            || !self.units.iter().any(|u| u.profile.is_some())
        {
            return Err(msg!(battle.deploy_at_least_one_squad, ru).into());
        }
        self.phase = "battle".into();
        if self.tutorial.is_some() {
            self.tutorial_next(c)?;
        }
        let own = self.own();
        for s in own {
            for i in 0..self.units.len() {
                if self.units[i].enemy
                    && self.units[i].hp > 0
                    && self.units[i].mode == 0
                    && self.units[s].distance_to(&self.units[i]) <= self.units[i].speed
                {
                    self.units[i].mode = 2;
                }
            }
        }
        self.fire(c, 206, json!({}), 0)?;
        #[cfg(not(target_os = "emscripten"))]
        self.lab_record_attack_turn(c);
        Ok(())
    }
    fn melee_pos(&self, c: &Config, t: usize, a: usize) -> Option<[i32; 2]> {
        let v = &self.units[t];
        let u = &self.units[a];
        let [w, h] = v.size();
        let x0 = (v.x - (w / 2) as f64 - 1.) as i32;
        let y0 = (v.y - (h / 2) as f64 - 1.) as i32;
        let x1 = x0 + w + 1;
        let y1 = y0 + h + 1;
        let mut map = self.collisions(c);
        // Queued charges already store their destination, but their pending
        // bodies are omitted from the ordinary execution-time map. Reserve
        // those destinations while choosing another charge in this turn.
        for other in self
            .units
            .iter()
            .filter(|other| other.pending && other.hp > 0)
        {
            Self::occupy(
                &mut map,
                other.cell(),
                other.size(),
                self.movement_body(other),
            );
        }
        let mut best = None;
        let mut distance = 100.;
        for x in x0..=x1 {
            for y in y0..=y1 {
                if x != x0 && x != x1 && y != y0 && y != y1 {
                    continue;
                }
                let p = [x, y];
                if p == u.cell() {
                    return Some(p);
                }
                if Self::free(&map, p) {
                    let d = ((u.x - x as f64).powi(2) + (u.y - y as f64).powi(2)).sqrt();
                    if d < distance
                        && trace(&map, u.cell(), p, u.speed, self.movement_heavy(u))
                            .is_some_and(|r| r.len() - 1 <= u.speed as usize)
                    {
                        best = Some(p);
                        distance = d;
                    }
                }
            }
        }
        best
    }
    fn queue_attack(&mut self, c: &Config, a: usize, t: usize) -> bool {
        if self.units[a].can_move_and_attack() {
            let Some(pos) = self.melee_pos(c, t, a) else {
                return false;
            };
            let start = self.units[a].cell();
            if pos != start {
                self.queue.push_back(Queued::Move {
                    u: a,
                    end: pos,
                    start: Some(start),
                    route: None,
                });
                self.units[a].x = pos[0] as f64;
                self.units[a].y = pos[1] as f64;
                self.units[a].pending = true;
            }
        }
        self.queue.push_back(Queued::Attack(a, t));
        true
    }
    fn queued_damage(&self, t: usize) -> i32 {
        self.queue
            .iter()
            .filter_map(|q| match q {
                Queued::Attack(a, b) if *b == t => Some(self.units[*a].damage_to(&self.units[t])),
                _ => None,
            })
            .sum()
    }
    fn will_die(&self, t: usize) -> bool {
        self.units[t].hp <= self.queued_damage(t)
    }
    fn queue_death(&mut self, t: usize, by: usize) {
        if self.pending_deaths.insert(t) {
            self.queue.push_back(Queued::Death(t, by));
        }
    }
    /// Keep the casualty's original identity for objectives, replays and
    /// recovery. Only roster troops carry a persistent profile reference.
    fn raise_zombie(
        &mut self,
        c: &Config,
        victim: usize,
        attacker: usize,
        id: u32,
    ) -> Result<(), String> {
        let target = &self.units[victim];
        let source = &self.units[attacker];
        let enemy = source.enemy;
        let seed = SeedEntity {
            uid: crate::zombies::infected_uid(&target.uid),
            id,
            x: target.x - OFFSET as f64,
            y: target.y - OFFSET as f64,
            d: target.direction.clone(),
            fraction: source.fraction.clone(),
        };
        let slot = self.add(c, &seed, false, false)?;
        let raised = &mut self.units[slot];
        raised.enemy = enemy;
        raised.own = !enemy;
        raised.mode = 2;
        Ok(())
    }

    fn run_move(
        &mut self,
        c: &Config,
        u: usize,
        end: [i32; 2],
        start: Option<[i32; 2]>,
    ) -> Option<Vec<[i32; 2]>> {
        let map = self.movement_map(c);
        let e = &self.units[u];
        let r = trace(
            &map,
            start.unwrap_or(e.cell()),
            end,
            self.travel_limit(e),
            self.movement_heavy(e),
        )?;
        if r.len() - 1 > self.travel_limit(e) as usize || !Self::free(&map, end) {
            return None;
        }
        if r.len() > 1 {
            self.units[u].direction = direction(r[r.len() - 2], end, &self.units[u].direction);
        }
        self.units[u].x = end[0] as f64;
        self.units[u].y = end[1] as f64;
        self.units[u].pending = false;
        Some(r)
    }
    fn execute(&mut self, c: &Config) -> Result<(), String> {
        self.execute_queue(c, true)
    }

    fn execute_player_turn(&mut self, c: &Config) -> Result<(), String> {
        // Full PvP resolves the score after the garrison's reply, including
        // when the attacker has just destroyed the last scored building.
        #[cfg(not(target_os = "emscripten"))]
        if c.lab_split_turns
            && c.lab_objective == Some(LabObjective::Pvp)
            && self.mission == crate::online::RAID
            && self.pvp.is_some()
        {
            return self.execute_queue(c, false);
        }
        self.execute(c)
    }

    fn execute_queue(&mut self, c: &Config, check_results: bool) -> Result<(), String> {
        // A volley is simultaneous. Lock the rays before applying damage so
        // a second tank never redirects to an enemy absent from the preview.
        let mut rays = BTreeMap::new();
        if self.vehicle_skills {
            for q in &self.queue {
                if let Queued::Attack(a, t) = *q
                    && let Some(shot) = self.piercing_shot(a, t)
                {
                    rays.insert((a, t), shot);
                }
            }
        }
        let mut infections = BTreeMap::new();
        let mut tutorial_death = false;
        let mut pvp_score = None;
        self.visuals.clear();
        let mut events = vec![];
        let mut steps = 0;
        while let Some(q) = self.queue.pop_front() {
            steps += 1;
            if steps > 4096 {
                return Err("Battle queue limit".into());
            }
            match q {
                Queued::Move {
                    u,
                    end,
                    start,
                    route,
                } => {
                    if self.units.iter().enumerate().any(|(i, other)| {
                        i != u && other.kind == "unit" && other.hp > 0 && other.cell() == end
                    }) {
                        return Err("Battle movement destination is occupied".into());
                    }
                    // Direct movement is paid in player_move. A queued
                    // charge is already included in the cost of its attack.
                    let route = route.or_else(|| self.run_move(c, u, end, start));
                    if let Some(r) = route {
                        if r.last() != Some(&end) {
                            return Err("Invalid prepared battle route".into());
                        }
                        // Precomputed routes bypass run_move (which normally
                        // writes the endpoint). Commit them too, otherwise the
                        // animation ends at a different cell than the save.
                        let unit = &mut self.units[u];
                        if r.len() > 1 {
                            unit.direction = direction(r[r.len() - 2], end, &unit.direction);
                        }
                        unit.x = end[0] as f64;
                        unit.y = end[1] as f64;
                        unit.pending = false;
                        self.visuals.push(VisualEvent::Move {
                            uid: self.units[u].uid.clone(),
                            route: r.clone(),
                        });
                        let e = &self.units[u];
                        let relaxed = self.tutorial.is_none();
                        let zones = &c.missions[&self.mission].zones;
                        let mut crossing = |prev: [i32; 2], next: [i32; 2]| {
                            // Emit only boundary crossings, in route order. A
                            // deep destination (or a route through a thin zone)
                            // must not lose an earlier enter/leave event.
                            if r.len() == 1
                                || zones.iter().any(|zone| {
                                    zone.contains_trigger(prev, relaxed)
                                        != zone.contains_trigger(next, relaxed)
                                })
                            {
                                events.push((202,json!({"eX0":prev[0],"eY0":prev[1],"eX1":next[0],"eY1":next[1],"type":e.id,"isEnemy":e.enemy,"uid":e.uid,"fraction":e.fraction})));
                            }
                        };
                        if r.len() == 1 {
                            crossing([-1, -1], end);
                        } else {
                            for pair in r.windows(2) {
                                crossing(pair[0], pair[1]);
                            }
                        }
                        if self.tutorial.is_some() {
                            self.tutorial_moved(c, u)?;
                        }
                    }
                }
                Queued::Attack(a, t) => {
                    if self.units[a].hp > 0 {
                        let shot = rays.get(&(a, t)).copied();
                        self.units[a].direction = if self.units[a].kind == "unit" {
                            self.shot_facing(a, t, shot)
                        } else {
                            let p = self.units[a].cell();
                            let t = self.units[t].cell();
                            let dx = t[0] - p[0];
                            let dy = t[1] - p[1];
                            if dx == 0 && dy == 0 {
                                self.units[a].direction.clone()
                            } else {
                                if dx.abs() < dy.abs() {
                                    if dy < 0 { "ne" } else { "sw" }
                                } else {
                                    if dx < 0 { "nw" } else { "se" }
                                }
                                .into()
                            }
                        };
                        // battleDoAttack:to: starts every queued shooter's
                        // animation before checking the target's health. A
                        // simultaneous lethal shot must not erase crossfire.
                        // All participants in a volley hit together. Even when
                        // another shot was processed first, convert only once.
                        if let Some(id) = self.units[a].infection(&self.units[t]) {
                            infections.entry(t).or_insert((a, id));
                        }
                        let secondary = shot
                            .filter(|s| self.units[s.target].hp > 0)
                            .map(|s| (s.target, s.damage));
                        let primary = self.units[a].damage_to(&self.units[t]);
                        for (t, power) in std::iter::once((t, primary)).chain(secondary) {
                            let was_alive = self.units[t].hp > 0;
                            let damage = if was_alive { power } else { 0 };
                            let target = &self.units[t];
                            let mut stars = [0; 2];
                            if damage >= target.hp
                                && was_alive
                                && crate::pvp::eligible(target)
                                && let Some(arena) = &self.pvp
                            {
                                let score =
                                    pvp_score.get_or_insert_with(|| self.pvp_score().unwrap());
                                let before = score.stars;
                                score.record_destroyed(target, arena.destruction_threshold());
                                if score.stars > before {
                                    stars = [before + 1, score.stars];
                                }
                            }
                            self.units[t].hp -= damage;
                            let u = &self.units[t];
                            let mut loot = [0; 3];
                            if damage > 0
                                && u.kind == "building"
                                && let Some(p) = &mut self.pvp
                            {
                                loot = p.hit(
                                    &u.uid,
                                    u.hp,
                                    u.hp_max,
                                    damage,
                                    c.pvp
                                        .as_ref()
                                        .and_then(|c| c.destroy.get(&u.id))
                                        .is_some_and(|a| !a.is_empty()),
                                    self.mission == crate::online::RAID && u.id == 1000,
                                )?;
                            }
                            self.visuals.push(VisualEvent::Attack {
                                uid: self.units[a].uid.clone(),
                                target: u.uid.clone(),
                                damage,
                                facing: self.units[a].direction.clone(),
                                loot,
                                stars,
                            });
                            if damage > 0 {
                                self.log.push(format!(
                                    "{} → {}: −{damage}",
                                    c.defs[&self.units[a].id].alias,
                                    c.defs[&self.units[t].id].alias
                                ));
                            }
                            if was_alive && self.units[t].hp <= 0 {
                                self.queue_death(t, a);
                            }
                        }
                    }
                }
                Queued::Death(t, _) => {
                    self.visuals.push(VisualEvent::Death {
                        uid: self.units[t].uid.clone(),
                    });
                    self.pending_deaths.remove(&t);
                    let tutorial_id = self.tutorial_id(c);
                    let e = &mut self.units[t];
                    e.hp = e.hp.min(0);
                    if e.kind != "unit" {
                        e.damaged = true;
                    }
                    e.own = false;
                    if e.enemy && self.tutorial.is_some() && [61, 62].contains(&tutorial_id) {
                        self.tutorial_next(c)?;
                        tutorial_death = true;
                        continue;
                    }
                    events.push((203, json!({"fraction":e.fraction,"uid":e.uid,"type":e.id})));
                    if let Some((attacker, id)) = infections.remove(&t) {
                        self.raise_zombie(c, t, attacker, id)?;
                    }
                }
            }
        }
        for (code, data) in events {
            self.fire(c, code, data, 0)?;
        }
        if check_results && !tutorial_death {
            self.check_results(c, 0)
        } else {
            Ok(())
        }
    }
    pub fn player_move(&mut self, c: &Config, u: usize, p: [i32; 2]) -> Result<bool, String> {
        if let Some(t) = &self.tutorial
            && (![106, 107].contains(&self.tutorial_id(c))
                || t.selected.as_deref() != self.units.get(u).map(|u| u.uid.as_str())
                || t.route != Some(p))
        {
            return Ok(false);
        }
        if self.pvp.as_ref().is_some_and(|p| !p.messages.is_empty())
            || self.story.as_ref().is_some_and(|s| s.message.is_some())
            || self.phase != "battle"
            || self.result.is_some()
            || u >= self.units.len()
            || !self.units[u].own
            || !self.alive(u)
        {
            return Ok(false);
        }
        if self.travel_limit(&self.units[u]) == 0 {
            return Ok(false);
        }
        let end = [p[0] + OFFSET, p[1] + OFFSET];
        let Some(r) = self.run_move(c, u, end, None) else {
            return Ok(false);
        };
        if r.len() < 2 {
            return Ok(false);
        }
        if self.maneuver.take().is_none() {
            self.energy += 1;
        }
        self.queue.push_back(Queued::Move {
            u,
            end,
            start: None,
            route: Some(r),
        });
        if !self.maneuver_queue.is_empty() {
            return self.resolve_before_reply(c);
        }
        if self.tutorial.is_some() {
            self.tutorial.as_mut().unwrap().route = None;
            if !self.enemy_can_attack(c) {
                self.tutorial_enemy_move(c);
            }
        } else {
            self.enemy_turn(c);
        }
        self.execute_player_turn(c)?;
        Ok(true)
    }
    pub fn player_attack(&mut self, c: &Config, selected: usize, t: usize) -> Result<bool, String> {
        self.player_attack_from(c, Some(selected), t, None)
    }
    pub fn player_attack_all(&mut self, c: &Config, t: usize) -> Result<bool, String> {
        self.player_attack_from(c, None, t, None)
    }
    pub fn player_attack_at(
        &mut self,
        c: &Config,
        selected: usize,
        t: usize,
        p: [i32; 2],
    ) -> Result<bool, String> {
        self.player_attack_from(c, Some(selected), t, Some([p[0] + OFFSET, p[1] + OFFSET]))
    }
    pub fn melee_direction_cell(&self, c: &Config, u: &Unit, t: &Unit, p: [i32; 2]) -> bool {
        if !u.can_move_and_attack()
            || !u.own
            || u.hp <= 0
            || t.hp <= 0
            || t.damaged
            || !t.player_target()
        {
            return false;
        }
        let [w, h] = t.size();
        let (x, y) = (t.cell()[0] - w / 2 - 1, t.cell()[1] - h / 2 - 1);
        if p[0] < x
            || p[0] > x + w + 1
            || p[1] < y
            || p[1] > y + h + 1
            || p[0] != x && p[0] != x + w + 1 && p[1] != y && p[1] != y + h + 1
        {
            return false;
        }
        if p == u.cell() {
            return true;
        }
        let map = self.movement_map(c);
        Self::free(&map, p)
            && trace(&map, u.cell(), p, u.speed, self.movement_heavy(u))
                .is_some_and(|r| r.len() - 1 <= u.speed as usize)
    }
    // Reuse the actual charge destinations and support-fire rules without
    // spending energy, committing moves, running the AI or emitting events.
    fn preview_volley(
        &self,
        c: &Config,
        selected: Option<usize>,
        t: usize,
    ) -> Option<(i32, Vec<usize>)> {
        let mut plan = self.clone();
        let start = plan.queue.len();
        plan.queue_player_volley(c, selected, t, None)?;
        // Outlining the participating squads must not rotate them before
        // an attack has actually been issued.
        let shooters = plan
            .queue
            .iter()
            .skip(start)
            .filter_map(|action| match action {
                Queued::Attack(a, target) if *target == t => Some(*a),
                _ => None,
            })
            .collect();
        Some((plan.queued_damage(t), shooters))
    }
    fn queue_player_volley(
        &mut self,
        c: &Config,
        selected: Option<usize>,
        t: usize,
        position: Option<[i32; 2]>,
    ) -> Option<usize> {
        if let Some(tutorial) = &self.tutorial
            && (selected.is_none()
                || ![61, 62].contains(&self.tutorial_id(c))
                || tutorial.selected.as_deref()
                    != selected
                        .and_then(|i| self.units.get(i))
                        .map(|u| u.uid.as_str())
                || tutorial.enemy.as_deref() != self.units.get(t).map(|u| u.uid.as_str()))
        {
            return None;
        }
        if self.pvp.as_ref().is_some_and(|p| !p.messages.is_empty())
            || self.story.as_ref().is_some_and(|s| s.message.is_some())
            || self.phase != "battle"
            || self.result.is_some()
            || t >= self.units.len()
            || selected
                .is_some_and(|i| i >= self.units.len() || !self.units[i].own || !self.alive(i))
            || !self.alive(t)
        {
            return None;
        }
        if self.maneuver.is_some() || !self.units[t].player_target() {
            return None;
        }
        if let Some(p) = position
            && selected
                .is_none_or(|i| !self.melee_direction_cell(c, &self.units[i], &self.units[t], p))
        {
            return None;
        }
        // The selected artillery may be in its blind zone while a friendly
        // squad can still shoot. Credit the actual shooter in that case.
        let primary = selected.filter(|&s| {
            let gun = &self.units[s];
            !gun.artillery_blind || gun.attack_at(gun.distance_to(&self.units[t]))
        });
        let mut credited = None;
        for i in 0..self.units.len() {
            let u = &self.units[i];
            if u.kind == "unit"
                && u.own
                && self.alive(i)
                && u.volley_at(&self.units[t], Some(i) == selected)
                && if let Some(pos) = position.filter(|_| Some(i) == selected) {
                    let start = self.units[i].cell();
                    if pos != start {
                        self.queue.push_back(Queued::Move {
                            u: i,
                            end: pos,
                            start: Some(start),
                            route: None,
                        });
                        self.units[i].x = pos[0] as f64;
                        self.units[i].y = pos[1] as f64;
                        self.units[i].pending = true;
                    }
                    self.queue.push_back(Queued::Attack(i, t));
                    true
                } else {
                    self.queue_attack(c, i, t)
                }
            {
                credited.get_or_insert(primary.unwrap_or(i));
            }
        }
        credited
    }
    fn player_attack_from(
        &mut self,
        c: &Config,
        selected: Option<usize>,
        t: usize,
        position: Option<[i32; 2]>,
    ) -> Result<bool, String> {
        let Some(credited) = self.queue_player_volley(c, selected, t, position) else {
            return Ok(false);
        };
        self.energy += 1;
        let maneuvers = self.maneuver_candidates(c, t, selected);
        let penetrates = self
            .queue
            .iter()
            .any(|q| matches!(q,Queued::Attack(a,v) if self.penetration(*a,*v).is_some()));
        if self.will_die(t) {
            self.queue_death(t, credited);
        }
        if let Some(tutorial) = self.tutorial.as_mut() {
            tutorial.enemy = None;
        } else if !maneuvers.is_empty() || penetrates || self.mission == crate::online::RAID && self.queue.iter().any(|q|
            matches!(q, Queued::Attack(a, _) if self.units[*a].infection(&self.units[t]).is_some()))
        {
            self.maneuver_queue = maneuvers;
            return self.resolve_before_reply(c);
        } else {
            self.enemy_turn(c);
        }
        self.execute_player_turn(c)?;
        Ok(true)
    }
    pub fn skip(&mut self, c: &Config) -> Result<bool, String> {
        if self.tutorial.is_some() {
            return Ok(false);
        }
        if self.pvp.as_ref().is_some_and(|p| !p.messages.is_empty())
            || self.phase != "battle"
            || self.result.is_some()
            || self.story.as_ref().is_some_and(|s| s.message.is_some())
        {
            return Ok(false);
        }
        if self.maneuver.take().is_none() {
            self.energy += 1;
        } else if !self.maneuver_queue.is_empty() {
            return self.resolve_before_reply(c);
        }
        self.enemy_turn(c);
        self.execute_player_turn(c)?;
        Ok(true)
    }
    pub(crate) fn surrender(&mut self) -> Result<bool, String> {
        if self.phase != "battle" || self.result.is_some() {
            return Err(msg!(mission.no_active_battle, ru).into());
        }
        self.maneuver = None;
        self.maneuver_queue.clear();
        // The original surrender action loses all deployed troops.
        for unit in &mut self.units {
            if unit.own && unit.hp > 0 {
                unit.hp = 0;
                unit.own = false;
            }
        }
        self.result = Some("lose".into());
        Ok(true)
    }
    // Scripted AI picks a target before the queued player move has run.
    // A unit stepping into the blind zone is already safe on this response.
    fn response_distance(&self, actor: usize, target: usize) -> i32 {
        let gun = &self.units[actor];
        if gun.artillery_blind
            && let Some(cell) = self.queue.iter().rev().find_map(|q| match q {
                Queued::Move { u, end, .. } if *u == target => Some(*end),
                _ => None,
            })
        {
            return cheb(gun.cell(), cell);
        }
        self.units[target].distance_to(gun)
    }
    fn enemy_can_attack(&mut self, c: &Config) -> bool {
        if self.result.is_some() {
            return false;
        }
        let (enemies, buildings) = self.attackers();
        let own = self.own();
        for &i in &enemies {
            if !self.alive(i) {
                self.units[i].target = None;
                continue;
            }
            if let Some(target) = self.units[i].target.clone() {
                for &s in &own {
                    if self.units[s].uid != target {
                        continue;
                    }
                    if self.alive(s) {
                        if !self.units[i].attack_at(self.response_distance(i, s))
                            || !self.units[i].can_attack()
                            || (self.units[i].can_move_and_attack()
                                && self.melee_pos(c, s, i).is_none())
                        {
                            self.units[i].target = None;
                            continue;
                        }
                        return true;
                    }
                    self.units[i].target = None;
                }
                if self.units[i].target.is_some() && self.units[i].mode == 2 {
                    return own.iter().any(|s| {
                        self.alive(*s)
                            && self.units[i].attack_at(self.response_distance(i, *s))
                            && self.units[i].can_attack()
                    });
                }
            }
        }
        for &i in &buildings {
            if !self.alive(i) {
                self.units[i].target = None;
                continue;
            }
            if let Some(target) = self.units[i].target.clone() {
                for &s in &own {
                    if self.units[s].uid != target {
                        continue;
                    }
                    if !self.alive(s) {
                        self.units[i].target = None;
                    }
                    if self.units[i].target.is_some()
                        && self.units[i].direct_fire_at(self.response_distance(i, s))
                        && self.units[i].can_attack()
                    {
                        return true;
                    }
                    self.units[i].target = None;
                }
            }
        }
        let mut best: Option<usize> = None;
        let mut best_d = -1;
        for &s in &own {
            if !self.alive(s) {
                continue;
            }
            for group in [&enemies, &buildings] {
                for &i in group {
                    if !self.alive(i) {
                        continue;
                    }
                    let e = &self.units[i];
                    let d = self.response_distance(i, s);
                    let range = if e.kind == "unit" {
                        e.range()
                    } else {
                        e.distance
                    };
                    if d > range
                        || d < e.min_distance()
                        || !e.can_attack()
                        || (e.kind == "unit"
                            && e.can_move_and_attack()
                            && self.melee_pos(c, s, i).is_none())
                    {
                        continue;
                    }
                    if best.is_none() {
                        self.units[i].target = Some(self.units[s].uid.clone());
                        best = Some(s);
                        best_d = d;
                    }
                    let b = best.unwrap();
                    if self.units[s].hp < self.units[b].hp
                        || (self.units[s].hp == self.units[b].hp
                            && (d < best_d
                                || (d == best_d
                                    && self.units[b].damage_to(&self.units[i])
                                        < self.units[s].damage_to(&self.units[i]))))
                    {
                        self.units[i].target = Some(self.units[s].uid.clone());
                        best = Some(s);
                        best_d = d;
                    }
                }
            }
        }
        let Some(best) = best else {
            return false;
        };
        let mut top = -1;
        for group in [&enemies, &buildings] {
            let mut holder: Option<usize> = None;
            for &i in group {
                if let Some(target) = &self.units[i].target {
                    let a = self.units[i].damage_to(&self.units[best]);
                    if target != &self.units[best].uid || a <= top {
                        self.units[i].target = None;
                    } else {
                        if let Some(h) = holder {
                            self.units[h].target = None;
                        }
                        holder = Some(i);
                        top = a;
                    }
                }
            }
        }
        true
    }
    fn focus_fire(&mut self, c: &Config, a: usize, t: usize) {
        let (enemies, buildings) = self.attackers();
        for i in enemies.into_iter().chain(buildings) {
            if self.alive(i)
                && i != a
                && self.units[i].can_attack()
                && self.units[i].direct_fire_at(self.response_distance(i, t))
            {
                self.queue_attack(c, i, t);
            }
        }
        if self.will_die(t) {
            self.queue_death(t, a);
        }
    }
    fn enemy_do_attack(&mut self, c: &Config) {
        let (enemies, buildings) = self.attackers();
        let own = self.own();
        let mut attacked = false;
        for i in enemies {
            let Some(target) = self.units[i].target.clone() else {
                continue;
            };
            if attacked {
                return;
            }
            for &s in &own {
                if self.units[s].uid != target {
                    continue;
                }
                if !self.alive(s) {
                    self.units[i].target = None;
                } else if self.units[i].attack_at(self.response_distance(i, s)) {
                    self.queue_attack(c, i, s);
                    self.focus_fire(c, i, s);
                    return;
                }
                break;
            }
            if self.units[i].mode != 2 {
                break;
            }
            attacked = false;
            for &s in &own {
                if self.alive(s) && self.units[i].attack_at(self.response_distance(i, s)) {
                    self.queue_attack(c, i, s);
                    self.focus_fire(c, i, s);
                    attacked = true;
                    break;
                }
            }
        }
        if attacked {
            return;
        }
        for i in buildings {
            if let Some(target) = self.units[i].target.clone()
                && let Some(s) = own.iter().find(|s| self.units[**s].uid == target)
            {
                self.queue_attack(c, i, *s);
                self.focus_fire(c, i, *s);
                return;
            }
        }
    }
    fn queue_can_move(&self, u: usize) -> bool {
        !self
            .queue
            .iter()
            .any(|q| matches!(q,Queued::Attack(a,_)|Queued::Death(a,_) if *a==u))
    }
    fn candidates(&self, i: usize, t: [i32; 2], step: i32) -> Vec<[i32; 2]> {
        let e = &self.units[i];
        let [ex, ey] = e.cell();
        let dx = (t[0] as f64 - e.x) as i32;
        let dy = (t[1] as f64 - e.y) as i32;
        let px = (step as f64 * dx.signum() as f64 + e.x) as i32;
        let py = (step as f64 * dy.signum() as f64 + e.y) as i32;
        vec![
            [px, py],
            [px + 1, py],
            [px - 1, py],
            [px, py + 1],
            [px, py - 1],
            [ex, py],
            [px, ey],
        ]
    }
    fn enemy_move_to(&mut self, c: &Config, i: usize, t: [i32; 2]) -> bool {
        let e = &self.units[i];
        let d = cheb(e.cell(), t);
        let map = self.collisions(c);
        if d == 1 {
            if Self::free(&map, t) {
                self.queue.push_back(Queued::Move {
                    u: i,
                    end: t,
                    start: None,
                    route: None,
                });
                return true;
            }
            return false;
        }
        if d < 2 || d >= e.speed * 8 {
            return false;
        }
        for p in self.candidates(i, t, d.min(e.speed)) {
            if Self::free(&map, p)
                && trace(&map, e.cell(), p, 2 * e.speed, self.movement_heavy(e))
                    .is_some_and(|r| r.len() - 1 <= e.speed as usize)
            {
                self.queue.push_back(Queued::Move {
                    u: i,
                    end: p,
                    start: None,
                    route: None,
                });
                return true;
            }
        }
        false
    }
    fn route_endpoint(&self, c: &Config, i: usize, t: [i32; 2]) -> [i32; 2] {
        let e = &self.units[i];
        let d = cheb(e.cell(), t);
        let map = self.collisions(c);
        if d <= 1 {
            return if Self::free(&map, t) { t } else { [0, 0] };
        }
        if d >= e.speed * 8 {
            return [0, 0];
        }
        let step = if e.speed >= d { d - 1 } else { e.speed };
        for p in self.candidates(i, t, step) {
            if Self::free(&map, p)
                && trace(&map, e.cell(), p, 2 * e.speed, self.movement_heavy(e))
                    .is_some_and(|r| r.len() - 1 <= e.speed as usize)
            {
                return p;
            }
        }
        [0, 0]
    }
    fn move_min_distance(&mut self, c: &Config, i: usize, t: usize) {
        let e = &self.units[i];
        let target = &self.units[t];
        let r = e.range();
        let dx = (target.x - e.x) as i32;
        let dy = (target.y - e.y) as i32;
        let (xmin, xmax, ymin, ymax) = (
            (target.x - r as f64) as i32,
            (target.x + r as f64) as i32,
            (target.y - r as f64) as i32,
            (target.y + r as f64) as i32,
        );
        let mut cells = vec![];
        if dx != 0 {
            let x = if dx < 0 { xmax } else { xmin };
            for y in ymin..=ymax {
                cells.push([x, y]);
            }
        }
        if dy != 0 {
            let y = if dy < 0 { ymax } else { ymin };
            for x in xmin..=xmax {
                cells.push([x, y]);
            }
        }
        let map = self.collisions(c);
        let mut best: Option<Vec<[i32; 2]>> = None;
        for p in cells {
            if !Self::free(&map, p) {
                continue;
            }
            if let Some(path) = trace(&map, e.cell(), p, 30, self.movement_heavy(e))
                && best.as_ref().is_none_or(|b| path.len() < b.len())
            {
                best = Some(path);
            }
        }
        if let Some(p) = best {
            self.route_shortest = p;
        }
        let path = &self.route_shortest;
        if path.is_empty() {
            return;
        }
        let n = (self.units[i].speed as usize).min(path.len() - 1);
        for k in (0..=n).rev() {
            if Self::free(&map, path[k]) {
                self.queue.push_back(Queued::Move {
                    u: i,
                    end: path[k],
                    start: None,
                    route: None,
                });
                return;
            }
        }
        self.queue.push_back(Queued::Move {
            u: i,
            end: path[0],
            start: None,
            route: None,
        });
    }
    fn enemy_do_move(&mut self, c: &Config) {
        let enemies: Vec<usize> = self
            .units
            .iter()
            .enumerate()
            .filter(|(_, u)| u.kind == "unit" && u.enemy)
            .map(|(i, _)| i)
            .collect();
        let own = self.own();
        for &i in &enemies {
            let e = &self.units[i];
            if e.hp >= 1
                && e.mode == 2
                && self.queue_can_move(i)
                && let Some(target) = &e.target
                && let Some(s) = own.iter().find(|s| self.units[**s].uid == *target)
                && self.enemy_move_to(c, i, self.units[*s].cell())
            {
                return;
            }
        }
        for i in enemies {
            let e = &self.units[i];
            if e.hp < 1 || !self.queue_can_move(i) {
                continue;
            }
            if [1, 2].contains(&e.mode) {
                for &s in &own {
                    if !self.alive(s) {
                        continue;
                    }
                    let mut r = self.units[s].range();
                    if self.units[s].can_move_and_attack() {
                        r /= 2;
                    }
                    if (self.units[s].min_distance()..=r)
                        .contains(&self.units[s].distance_to(&self.units[i]))
                    {
                        self.move_min_distance(c, i, s);
                        return;
                    }
                }
            }
            let e = &self.units[i];
            let center = [e.zone[0] + e.zone[2] / 2, e.zone[1] + e.zone[3] / 2];
            if e.mode == 4 {
                let p = self.route_endpoint(c, i, center);
                if own
                    .iter()
                    .any(|s| self.units[i].attack_at(self.units[i].distance_to(&self.units[*s])))
                {
                    for &s in &own {
                        if self.units[i].attack_at(cheb(p, self.units[s].cell())) {
                            self.move_min_distance(c, i, s);
                            return;
                        }
                    }
                    return;
                }
            }
            if [3, 4].contains(&self.units[i].mode) && self.enemy_move_to(c, i, center) {
                return;
            }
        }
    }
    fn enemy_turn(&mut self, c: &Config) {
        #[cfg(not(target_os = "emscripten"))]
        if c.lab_split_turns {
            return;
        }
        if self.pvp.is_some() {
            self.pvp_enemy_turn(c);
            return;
        }
        if self.enemy_can_attack(c) {
            self.enemy_do_attack(c);
        } else {
            self.enemy_do_move(c);
        }
    }
    fn event_matches(&self, c: &Config, event: &Value, code: i32, data: &Value) -> bool {
        let d = &event["data"];
        let name = event["name"].as_str().unwrap_or("");
        let ev = match name {
            "UnitEnterOrLeaveZone" => {
                if d["mEv"] == "enter" {
                    200
                } else {
                    201
                }
            }
            "DestroyEntity" => 203,
            "DestroyAllEntity" => 204,
            "BeginPlaceUnits" => 205,
            "EndPlaceUnits" | "StartBattle" => 206,
            _ => -1,
        };
        if ev != code {
            return false;
        }
        let fraction = if name == "DestroyAllEntity" {
            &d["mFraction"]
        } else {
            &d["mUnitFilter"]["mFraction"]
        };
        if let Some(f) = fraction.as_str().filter(|v| *v != "{ANY}")
            && let Some(actual) = data["fraction"].as_str()
            && actual != f
        {
            return false;
        }
        let f = &d["mUnitFilter"];
        for (key, actual) in [("mItemId", "type"), ("mSceneId", "uid")] {
            let expected = &f[key];
            if !expected.is_null() && expected != "{ANY}" {
                if key == "mItemId" {
                    let n = expected
                        .as_i64()
                        .or_else(|| expected.as_str()?.parse().ok());
                    if data[actual].as_i64() != n {
                        return false;
                    }
                } else if &data[actual] != expected {
                    return false;
                }
            }
        }
        if code == 200 || code == 201 {
            let p0 = [
                data["eX0"].as_i64().unwrap_or(-1) as i32,
                data["eY0"].as_i64().unwrap_or(-1) as i32,
            ];
            let p1 = [
                data["eX1"].as_i64().unwrap_or(-1) as i32,
                data["eY1"].as_i64().unwrap_or(-1) as i32,
            ];
            let z = d["mZoneFilter"]["mZoneId"].as_str();
            return c.missions[&self.mission].zones.iter().any(|zone| {
                (z.is_none() || z == Some("{ANY}") || z == Some(zone.name.as_str()))
                    && if code == 200 {
                        zone.contains_trigger(p1, self.tutorial.is_none())
                            && !zone.contains_trigger(p0, self.tutorial.is_none())
                    } else {
                        zone.contains_trigger(p0, self.tutorial.is_none())
                            && !zone.contains_trigger(p1, self.tutorial.is_none())
                    }
            });
        }
        true
    }
    fn can_spawn(&self, i: usize, fraction: &Value) -> bool {
        self.triggers[i].actions.iter().enumerate().any(|(j, a)| {
            !self.triggers[i].done[j]
                && ["SpawnEntityAction", "ShowEntityAction"]
                    .contains(&a["name"].as_str().unwrap_or(""))
                && a["data"]["mFraction"] == *fraction
        })
    }
    fn fire(&mut self, c: &Config, code: i32, data: Value, depth: usize) -> Result<(), String> {
        if self.story.is_some() {
            return self.story_task(
                c,
                StoryTask::Event {
                    code,
                    data,
                    trigger: 0,
                    event: 0,
                },
            );
        }
        if depth > 256 {
            return Err("Cyclic mission triggers".into());
        }
        let codes = if code == 202 {
            vec![200, 201]
        } else {
            vec![code]
        };
        for i in 0..self.triggers.len() {
            for ev in &codes {
                let t = &self.triggers[i];
                if !t.on {
                    continue;
                }
                if code == 204
                    && (0..self.triggers.len()).any(|o| {
                        o != i && self.triggers[o].on && self.can_spawn(o, &data["fraction"])
                    })
                {
                    continue;
                }
                if t.conditions.is_empty()
                    && t.events
                        .iter()
                        .any(|e| self.event_matches(c, e, *ev, &data))
                {
                    self.perform_next(c, i, depth + 1)?;
                }
            }
        }
        Ok(())
    }
    fn objective_complete(t: &Trigger) -> bool {
        !t.actions.iter().any(|a| a["name"] == "Complete_Objective") || t.done.iter().all(|v| *v)
    }
    fn perform_next(&mut self, c: &Config, i: usize, depth: usize) -> Result<(), String> {
        if self.story.is_some() {
            return self.story_task(c, StoryTask::Trigger(i));
        }
        self.perform_next_now(c, i, depth)
    }
    fn perform_next_now(&mut self, c: &Config, i: usize, depth: usize) -> Result<(), String> {
        if depth > 256 {
            return Err("Mission action limit".into());
        }
        let t = &self.triggers[i];
        if let Some(j) = (0..t.actions.len()).find(|j| {
            !t.done[*j] && (t.actions[*j]["name"] != "Complete_Objective" || t.actions.len() < 2)
        }) {
            return self.perform(c, i, j, depth + 1);
        }
        self.triggers[i].on = false;
        let pending: Vec<usize> = self.triggers[i]
            .actions
            .iter()
            .enumerate()
            .filter(|(j, a)| a["name"] == "Complete_Objective" && !self.triggers[i].done[*j])
            .map(|(j, _)| j)
            .collect();
        for j in pending {
            self.perform(c, i, j, depth + 1)?;
        }
        Ok(())
    }
    fn perform(&mut self, c: &Config, i: usize, j: usize, depth: usize) -> Result<(), String> {
        if depth > 256 {
            return Err("Mission action limit".into());
        }
        let a = self.triggers[i].actions[j].clone();
        self.triggers[i].done[j] = true;
        let d = &a["data"];
        match a["name"].as_str().unwrap_or("") {
            "MessageBoxAction" => {
                let mask = d
                    .as_str()
                    .or_else(|| d["msg"].as_str())
                    .unwrap_or("")
                    .to_string();
                self.log.push(mask.clone());
                if let Some(story) = self.story.as_mut().filter(|_| self.result.is_none()) {
                    story.message = Some(StoryMessage {
                        canonical_phrases: true,
                        mask,
                        phrase: 0,
                        trigger: i,
                    });
                }
            }
            "MoveCameraAction" => {
                let serial = self
                    .camera_request
                    .as_ref()
                    .map_or(Some(1), |r| r.serial.checked_add(1))
                    .ok_or("Camera request overflow")?;
                let mut point = [0; 2];
                for (i, key) in ["x", "y"].into_iter().enumerate() {
                    point[i] = i32::try_from(
                        d["mPosition"][key]
                            .as_i64()
                            .ok_or("Invalid source camera point")?,
                    )
                    .map_err(|_| "Camera point overflow")?;
                }
                let milliseconds = u32::try_from(
                    d["mDuration"]
                        .as_i64()
                        .ok_or("Invalid source camera duration")?,
                )
                .map_err(|_| "Camera duration overflow")?;
                self.camera_request = Some(crate::battle_camera::Request {
                    serial,
                    point,
                    milliseconds,
                });
            }
            "SetTargetForIA" => {
                let zone = c.missions[&self.mission]
                    .zones
                    .iter()
                    .find(|z| Some(z.name.as_str()) == d["mZoneFilter"]["mZoneId"].as_str())
                    .map_or([0; 4], |z| [z.x + OFFSET, z.y + OFFSET, z.w, z.h]);
                let mode = d["mAIMode"].as_i64().ok_or("Invalid AI mode")? as i32;
                for e in &mut self.units {
                    if Some(e.fraction.as_str()) == d["mFraction"].as_str() {
                        if e.kind == "unit" {
                            e.mode = mode;
                            e.zone = zone;
                        } else if ["building", "decor"].contains(&e.kind.as_str()) {
                            e.mode = mode;
                        }
                    }
                }
            }
            "SpawnEntityAction" | "ShowEntityAction" => {
                let p = [
                    d["mPosition"]["x"].as_i64().ok_or("Invalid spawn x")? as i32 + OFFSET,
                    d["mPosition"]["y"].as_i64().ok_or("Invalid spawn y")? as i32 + OFFSET,
                ];
                let map = self.collisions(c);
                let mut point = p;
                if !Self::free(&map, p) {
                    'search: for r in 1..12 {
                        for dx in -r..=r {
                            for dy in -r..=r {
                                let q = [p[0] + dx, p[1] + dy];
                                if dx.abs().max(dy.abs()) == r && Self::free(&map, q) {
                                    point = q;
                                    break 'search;
                                }
                            }
                        }
                    }
                }
                let e = SeedEntity {
                    uid: format!("spawn_{}", self.units.len()),
                    id: d["mEntityFilter"]["mItemId"]
                        .as_u64()
                        .ok_or("Invalid spawn type")? as u32,
                    x: (point[0] - OFFSET) as f64,
                    y: (point[1] - OFFSET) as f64,
                    d: d["mDir"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("nw")
                        .into(),
                    fraction: d["mFraction"]
                        .as_str()
                        .ok_or("Invalid spawn fraction")?
                        .into(),
                };
                self.add(c, &e, true, false)?;
            }
            "Complete_Objective" => {
                self.log.push(d["lang"].as_str().unwrap_or("").into());
                if self.triggers.iter().all(Self::objective_complete) {
                    self.result = Some("win".into());
                    return Ok(());
                }
            }
            "CloseMissionAction" => {
                let win = d == "complete";
                if !win {
                    for u in &mut self.units {
                        if u.kind == "unit" && !u.enemy && u.hp > 0 {
                            u.hp = 0;
                            u.own = false;
                        }
                    }
                }
                self.result = Some(if win { "win" } else { "lose" }.into());
                return Ok(());
            }
            _ => {}
        }
        self.perform_next(c, i, depth + 1)
    }
    fn check_results(&mut self, c: &Config, depth: usize) -> Result<(), String> {
        if self.pvp.is_some() {
            self.pvp_results()?;
            #[cfg(not(target_os = "emscripten"))]
            if !c.lab_rollout
                && self.mission == crate::online::RAID
                && let Some(objective) = c.lab_objective
            {
                self.finish_lab_objective(objective)?;
            }
            #[cfg(not(target_os = "emscripten"))]
            self.lab_record_attack_turn(c);
            return Ok(());
        }
        if self.story.is_some() {
            return self.story_task(c, StoryTask::Results(0));
        }
        if self.result.is_some() || self.phase != "battle" {
            return Ok(());
        }
        if self.own().is_empty() {
            self.result = Some("lose".into());
            return Ok(());
        }
        for f in &c.missions[&self.mission].fractions {
            if !self.units.iter().any(|e| e.keeps_fraction_alive(f)) {
                if f == "player" {
                    self.result = Some("lose".into());
                    return Ok(());
                }
                self.fire(c, 204, json!({"fraction":f}), depth + 1)?;
                if self.result.is_some() {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
    /// Reference-compatible view for the cached Python/ARM-derived replay oracle.
    pub fn view(&self) -> Value {
        json!({"energy":self.energy,"phase":self.phase,"result":self.result,
        "ents":self.units.iter().filter(|e|e.kind!="obstacle").map(|e|json!({"uid":e.uid,"id":e.id,"kind":e.kind,"x":e.x-OFFSET as f64,"y":e.y-OFFSET as f64,"hp":e.hp,"mode":e.mode,"enemy":e.enemy,"fraction":e.fraction,"target":e.target,"direction":e.direction})).collect::<Vec<_>>(),
        "objectives":self.triggers.iter().filter(|t|t.actions.iter().any(|a|a["name"]=="Complete_Objective")).map(|t|json!([t.name,Self::objective_complete(t)])).collect::<Vec<_>>()})
    }
}
pub fn passable_decoration(kind: &str, id: u32) -> bool {
    kind == "decor" && matches!(id, 3004..=3006 | 3009)
}

fn direction(a: [i32; 2], b: [i32; 2], old: &str) -> String {
    match ((b[0] - a[0]).signum(), (b[1] - a[1]).signum()) {
        (1, 0) => "se",
        (0, 1) => "sw",
        (0, -1) => "ne",
        (-1, 0) => "nw",
        (-1, -1) => "n",
        (1, 1) => "s",
        (1, -1) => "e",
        (-1, 1) => "w",
        _ => old,
    }
    .into()
}

impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(p) = &self.pvp {
            p.validate(self)?;
        }
        if let Some(s) = &self.selection {
            s.validate()?;
        }
        if self.defs.len() > 512 || self.missions.len() > 64 {
            return Err("Battle config limit".into());
        }
        if self.hit_clips.len() > 16
            || self.hit_types.len() > 512
            || self
                .hit_types
                .iter()
                .any(|(id, clip)| !self.defs.contains_key(id) || !self.hit_clips.contains_key(clip))
            || self.hit_clips.values().any(|c| {
                c.priority > 100
                    || c.tracks.is_empty()
                    || c.tracks.len() > 16
                    || c.tracks
                        .iter()
                        .any(|t| !t.fps.is_finite() || t.fps <= 0. || t.frames.is_empty())
            })
        {
            return Err("Invalid battle hit catalog".into());
        }
        for d in self.defs.values() {
            if !(1..=16).contains(&d.width)
                || !(1..=16).contains(&d.height)
                || !(0..=1000000).contains(&d.health)
                || !(0..=100000).contains(&d.attack)
                || !(0..=32).contains(&d.speed)
                || !(0..=64).contains(&d.distance)
            {
                return Err("Invalid battle definition".into());
            }
        }
        for (key, m) in &self.missions {
            let [x, y, w, h] = m.fog;
            if key != &m.mission
                || m.entities.len() + m.obstacles.len() > 4096
                || m.triggers.len() > 256
                || w <= 0
                || h <= 0
                || !inside(x, y)
                || !inside(x + w - 1, y + h - 1)
                || m.min_descent > 1000
                || m.map_position.iter().any(|n| n.unsigned_abs() > 10000)
                || !(0..=1000000).contains(&m.unlock_price)
            {
                return Err("Invalid mission geometry".into());
            }
            let mut ids = BTreeSet::new();
            for e in m.entities.iter().chain(&m.obstacles) {
                if !ids.insert(&e.uid)
                    || !self.defs.contains_key(&e.id)
                    || !e.x.is_finite()
                    || !e.y.is_finite()
                    || !(-16.0..112.0).contains(&e.x)
                    || !(-16.0..112.0).contains(&e.y)
                {
                    return Err("Invalid mission seed identity/position".into());
                }
            }
        }
        Ok(())
    }
}
impl Battle {
    pub fn validate(&self, c: &Config) -> Result<(), String> {
        self.validate_with_player(c, &BTreeMap::new())
    }
    /// Deployed troops and player reinforcements use the mission's upgrade snapshot.
    pub fn validate_with_player(
        &self,
        c: &Config,
        player: &BTreeMap<u32, Definition>,
    ) -> Result<(), String> {
        self.validate_with_gifts(c, player, |_, _| 0)
    }
    fn validate_with_gifts(
        &self,
        c: &Config,
        player: &BTreeMap<u32, Definition>,
        gift_bonus: impl Fn(u32, &str) -> i32,
    ) -> Result<(), String> {
        let m = c
            .missions
            .get(&self.mission)
            .ok_or("Saved battle belongs to unknown mission")?;
        if let Some(_verdict) = self.puzzle_result.as_deref() {
            #[cfg(target_os = "emscripten")]
            return Err("Unexpected puzzle result in online battle".into());
            #[cfg(not(target_os = "emscripten"))]
            if !c.valid_puzzle_result(self, _verdict) {
                return Err("Invalid local puzzle result".into());
            }
        }
        self.validate_maneuver(c)?;
        self.validate_tutorial(c)?;
        self.validate_pvp(c)?;
        if let Some(r) = &self.camera_request
            && (r.serial == 0
                || r.serial > 1_000_000
                || r.milliseconds > 60_000
                || r.point.iter().any(|v| !(-16..=128).contains(v))
                || !(self.pvp_camera_valid(c, r)
                    || self.tutorial.as_ref().is_some_and(|t| {
                        c.tutorial_steps.iter().take(t.index).any(|s| {
                            s.action != 0
                                && s.point() == r.point
                                && r.milliseconds == if s.action == 1 { 2000 } else { 1000 }
                        })
                    })
                    || self.triggers.iter().any(|t| {
                        t.actions.iter().zip(&t.done).any(|(a, done)| {
                            *done
                                && a["name"] == "MoveCameraAction"
                                && a["data"]["mPosition"]["x"] == r.point[0]
                                && a["data"]["mPosition"]["y"] == r.point[1]
                                && a["data"]["mDuration"] == r.milliseconds
                        })
                    })))
        {
            return Err("Invalid saved script camera request".into());
        }
        if !["placement", "battle"].contains(&self.phase.as_str())
            || self
                .result
                .as_ref()
                .is_some_and(|s| !["win", "lose"].contains(&s.as_str()))
            || self.energy < 0
            || self.energy > 1000000
            || self.units.len() > 4096
            || self.roster.len() > 1000
            || self.log.len() > 100000
            || !self.queue.is_empty()
            || !self.pending_deaths.is_empty()
        {
            return Err("Invalid saved battle state".into());
        }
        let mut ids = BTreeSet::new();
        let mut profiles = BTreeSet::new();
        let mut roster = BTreeSet::new();
        for r in &self.roster {
            if !roster.insert(&r.uid) || !c.defs.get(&r.type_id).is_some_and(|d| d.group == "units")
            {
                return Err("Invalid mission roster".into());
            }
        }
        for (_slot, u) in self.units.iter().enumerate() {
            let guard = m
                .opponent
                .as_ref()
                .filter(|_| u.profile.is_none() && u.enemy && u.kind == "unit")
                .and_then(|o| o.upgraded_guards.get(&u.id));
            let reinforcement = self.is_campaign() && u.is_player_reinforcement();
            let base = c.defs.get(&u.id).ok_or("Missing battle type")?;
            let d = if u.profile.is_some() || reinforcement {
                player.get(&u.id)
            } else {
                guard
            }
            .unwrap_or(base);
            let bonus = u.profile.as_deref().map_or(0, |uid| gift_bonus(u.id, uid));
            let matches_definition = |d: &Definition| {
                let (health, speed) = unit_balance(
                    self.unit_balance_v2 || guard.is_some(),
                    self.unit_balance_v4 || guard.is_some(),
                    u.id,
                    d.health,
                    d.speed,
                );
                let profile = (
                    health,
                    battle_attack(d, m.opponent.as_ref(), &u.uid)
                        + bonus * crate::tuning::SKALOV_ATTACK_BONUS,
                    unit_distance(
                        self.unit_balance_v3 || guard.is_some(),
                        self.unit_balance_v5,
                        u.id,
                        d.distance,
                    ) + bonus * crate::tuning::SKALOV_RANGE_BONUS,
                    speed,
                    d.ability,
                    d.heavy,
                );
                #[cfg(not(target_os = "emscripten"))]
                let profile = if self.phase == "battle" && self.mission == crate::online::RAID {
                    c.puzzle_stats(_slot)
                        .map_or(profile, |stats| stats.profile(profile))
                } else {
                    profile
                };
                u.hp <= profile.0
                    && u.w == d.width
                    && u.h == d.height
                    && (u.hp_max, u.attack, u.distance, u.speed, u.ability, u.heavy) == profile
            };
            if !ids.insert(&u.uid)
                || u.kind != base.battle_kind()
                || u.artillery_blind != (self.artillery_blind && u.id == ARTILLERY)
                || !u.x.is_finite()
                || !u.y.is_finite()
                || !inside(u.x as i32, u.y as i32)
                || u.hp < -1000000
                || !(matches_definition(d) || reinforcement && matches_definition(base))
                || u.pending
                || !(0..=4).contains(&u.mode)
                || !["se", "sw", "ne", "nw", "n", "s", "e", "w"].contains(&u.direction.as_str())
            {
                return Err("Invalid saved battle unit".into());
            }
            if let Some(p) = &u.profile
                && (!profiles.insert(p)
                    || !self.roster.iter().any(|r| r.uid == *p && r.type_id == u.id)
                    || u.enemy
                    || u.kind != "unit")
            {
                return Err("Invalid mission unit ownership".into());
            }
            if let Some(t) = &u.target
                && !self.units.iter().any(|e| &e.uid == t)
            {
                return Err("Invalid AI target".into());
            }
        }
        if m.battle_entities()
            .any(|s| !self.units.iter().any(|u| u.uid == s.uid && u.id == s.id))
        {
            return Err("Mission seed object missing".into());
        }
        let initial = Self::new(c, &self.mission, self.roster.clone())?;
        if let Some(s) = &self.story
            && (s.pumping
                || s.tasks.len() > 1024
                || s.message.as_ref().is_some_and(|m| {
                    m.phrase > 1000
                        || !self.triggers.get(m.trigger).is_some_and(|t| {
                            t.actions.iter().zip(&t.done).any(|(a, done)| {
                                *done
                                    && a["name"] == "MessageBoxAction"
                                    && (a["data"].as_str().or_else(|| a["data"]["msg"].as_str())
                                        == Some(m.mask.as_str()))
                            })
                        })
                })
                || s.tasks.iter().any(|t| match t {
                    StoryTask::Trigger(i) => *i >= self.triggers.len(),
                    StoryTask::Event {
                        code,
                        trigger,
                        event,
                        ..
                    } => {
                        !(200..=206).contains(code)
                            || *trigger > self.triggers.len()
                            || *event > usize::from(*code == 202)
                    }
                    StoryTask::Results(f) => *f > m.fractions.len(),
                }))
        {
            return Err("Invalid saved story continuation".into());
        }
        if self.triggers.len() != initial.triggers.len() {
            return Err("Saved mission triggers changed".into());
        }
        for (t, s) in self.triggers.iter().zip(&initial.triggers) {
            if t.name != s.name
                || t.events != s.events
                || t.actions != s.actions
                || t.conditions != s.conditions
                || t.done.len() != s.done.len()
            {
                return Err("Saved mission script differs from source".into());
            }
        }
        Ok(())
    }
    pub fn unplace(&mut self, uid: &str) -> bool {
        if self.tutorial.is_some() {
            return false;
        }
        if self.phase != "placement" || self.story.as_ref().is_some_and(|s| s.message.is_some()) {
            return false;
        }
        let Some(i) = self.index(uid).filter(|i| self.units[*i].profile.is_some()) else {
            return false;
        };
        self.units.remove(i);
        true
    }

    pub fn enable_story(&mut self, c: &Config) -> Result<(), String> {
        if self.pvp.is_some() {
            return Ok(());
        }
        if self.tutorial.is_some() {
            return Ok(());
        }
        if self.story.is_some() {
            return Err("Mission story is already initialized".into());
        }
        self.story = Some(StoryFlow {
            message: None,
            tasks: VecDeque::new(),
            pumping: false,
        });
        // BeginPlaceUnits is source event205; it precedes user deployment.
        self.fire(c, 205, json!({}), 0)
    }
    pub fn advance_story(&mut self, c: &Config, phrase_count: usize) -> Result<(), String> {
        let story = self
            .story
            .as_mut()
            .ok_or(msg!(battle.no_conversation, ru))?;
        let message = story
            .message
            .as_mut()
            .ok_or(msg!(mission.missing_dialogue, ru))?;
        if phrase_count == 0 || message.phrase >= phrase_count {
            return Err("Invalid story phrase".into());
        }
        message.phrase += 1;
        if message.phrase == phrase_count {
            story.message = None;
            self.pump_story(c)?;
        }
        Ok(())
    }
    fn story_task(&mut self, c: &Config, task: StoryTask) -> Result<(), String> {
        let s = self.story.as_mut().ok_or("Missing story continuation")?;
        if s.pumping {
            s.tasks.push_front(task);
        } else {
            s.tasks.push_back(task);
        }
        self.pump_story(c)
    }
    fn pump_story(&mut self, c: &Config) -> Result<(), String> {
        if self
            .story
            .as_ref()
            .is_none_or(|s| s.pumping || s.message.is_some())
        {
            return Ok(());
        }
        self.story.as_mut().unwrap().pumping = true;
        let result = (|| {
            for _ in 0..4096 {
                if self.story.as_ref().unwrap().message.is_some() {
                    return Ok(());
                }
                let Some(task) = self.story.as_mut().unwrap().tasks.pop_front() else {
                    return Ok(());
                };
                match task {
                    StoryTask::Trigger(i) => self.perform_next_now(c, i, 0)?,
                    StoryTask::Event {
                        code,
                        data,
                        trigger,
                        event,
                    } => {
                        let codes: &[i32] = if code == 202 {
                            &[200, 201]
                        } else {
                            std::slice::from_ref(&code)
                        };
                        if trigger >= self.triggers.len() {
                            continue;
                        }
                        let (next_trigger, next_event) = if event + 1 < codes.len() {
                            (trigger, event + 1)
                        } else {
                            (trigger + 1, 0)
                        };
                        self.story
                            .as_mut()
                            .unwrap()
                            .tasks
                            .push_front(StoryTask::Event {
                                code,
                                data: data.clone(),
                                trigger: next_trigger,
                                event: next_event,
                            });
                        let t = &self.triggers[trigger];
                        if t.on
                            && t.conditions.is_empty()
                            && !(code == 204
                                && (0..self.triggers.len()).any(|o| {
                                    o != trigger
                                        && self.triggers[o].on
                                        && self.can_spawn(o, &data["fraction"])
                                }))
                            && t.events
                                .iter()
                                .any(|e| self.event_matches(c, e, codes[event], &data))
                        {
                            self.perform_next(c, trigger, 0)?;
                        }
                    }
                    StoryTask::Results(fraction) => {
                        if self.result.is_some() || self.phase != "battle" {
                            continue;
                        }
                        if self.own().is_empty() {
                            self.result = Some("lose".into());
                            continue;
                        }
                        let Some(f) = c.missions[&self.mission].fractions.get(fraction) else {
                            continue;
                        };
                        self.story
                            .as_mut()
                            .unwrap()
                            .tasks
                            .push_front(StoryTask::Results(fraction + 1));
                        let empty = !self.units.iter().any(|e| e.keeps_fraction_alive(f));
                        if empty {
                            if f == "player" {
                                self.result = Some("lose".into());
                            } else {
                                self.fire(c, 204, json!({"fraction":f}), 0)?;
                            }
                        }
                    }
                }
            }
            Err("Mission story continuation limit".into())
        })();
        self.story.as_mut().unwrap().pumping = false;
        result
    }
}

impl Battle {
    pub fn scene(&self, base: &crate::Scene) -> Result<crate::Scene, String> {
        self.scene_with_models(base, &BTreeMap::new())
    }
    pub fn scene_with_models(
        &self,
        base: &crate::Scene,
        models: &BTreeMap<u32, String>,
    ) -> Result<crate::Scene, String> {
        // Keep the full public Scene API for inspection/model clients. The
        // interactive controller explicitly requests the lean render view.
        let world = self.render_scene_with_models(base, models)?;
        let mut scene = base.clone();
        scene.interface = None;
        scene.world = None;
        scene.terrain = world.terrain;
        scene.ground_details = world.ground_details;
        scene.campaign_ground = world.campaign_ground;
        scene.ground_detail_layer = world.ground_detail_layer;
        scene.camera = world.camera;
        scene.entities = world.entities;
        Ok(scene)
    }
    pub fn render_scene_with_models(
        &self,
        base: &crate::Scene,
        models: &BTreeMap<u32, String>,
    ) -> Result<crate::Scene, String> {
        self.render_scene_by(base, |c, unit| {
            self.visual_unit_model(c, unit, |id| models.get(&id).map(String::as_str))
        })
    }

    /// The replay omits inventory references. Resolve the attacking sprites
    /// by their recorded battle UID, keeping the defender's garrison snapshot.
    pub fn render_replay_scene(
        &self,
        base: &crate::Scene,
        attacker_models: &BTreeMap<String, String>,
    ) -> Result<crate::Scene, String> {
        self.render_scene_by(base, |c, unit| {
            if unit.enemy {
                self.visual_unit_model(c, unit, |_| None)
            } else {
                let model = attacker_models.get(&unit.uid)?;
                base.upgrades
                    .as_ref()?
                    .models
                    .get(model)
                    .filter(|art| art.unit == unit.id)
                    .map(|_| model.as_str())
            }
        })
    }

    fn render_scene_by<'a>(
        &self,
        base: &'a crate::Scene,
        resolve: impl Fn(&'a Config, &Unit) -> Option<&'a str>,
    ) -> Result<crate::Scene, String> {
        let c = base
            .combat
            .as_ref()
            .ok_or("Missing mission renderer config")?;
        let v = c
            .views
            .get(&self.mission)
            .ok_or("Missing original mission artwork")?;
        // A render view owns only world geometry and entity tracks. Cloning
        // every mission, animation and UI catalog on each shot caused a pause;
        // the renderer borrows those immutable assets from the source Scene.
        let mut scene = crate::Scene {
            achievements: None,
            obstacles: None,
            quest_navigation: None,
            expansions: None,
            localization: None,
            upgrades: None,
            shop: None,
            interface: None,
            audio: None,
            format: base.format.clone(),
            projection: base.projection.clone(),
            camera: v.camera,
            textures: base.textures.clone(),
            terrain: v.terrain.clone(),
            ground_details: v.ground_details.clone(),
            campaign_ground: c.campaign_ground.get(&self.mission).cloned(),
            ground_detail_layer: v.ground_detail_layer,
            entities: vec![],
            resources: base.resources.clone(),
            economy: None,
            progression: None,
            world: None,
            construction: None,
            lifecycle: None,
            workshop: None,
            research: None,
            pricing: None,
            hud: base.hud.clone(),
            combat: None,
            presentation: base.presentation.clone(),
            font: base.font.clone(),
            provenance: base.provenance.clone(),
        };
        // Base fog/hit areas belong to SceneMain. Keeping them clips mission
        // troops and clamps the battle camera to an unrelated base rectangle.
        scene.world = None;
        if self.mission == crate::online::RAID {
            let mission = &c.missions[&self.mission];
            if let Some(opponent) = &mission.opponent {
                for e in &opponent.inactive_buildings {
                    let d = base
                        .world
                        .as_ref()
                        .and_then(|world| world.catalog.get(&e.type_id))
                        .ok_or("Unknown raid building")?;
                    let tracks = d
                        .tracks(e.stage, e.direction)
                        .ok_or("Missing raid building artwork")?
                        .iter()
                        .filter(|track| track.fps == 0.)
                        .cloned()
                        .collect();
                    scene.entities.push(crate::Entity {
                        uid: e.uid.clone(),
                        type_id: e.type_id,
                        kind: d.kind.clone(),
                        name: d.name.clone(),
                        x: e.x,
                        y: e.y,
                        direction: e.direction,
                        width: d.width,
                        height: d.height,
                        archived: json!({"state": e.stage}),
                        tracks,
                    });
                }
            }
            for e in &mission.obstacles {
                let d = &c.defs[&e.id];
                let tracks = c
                    .sprites
                    .get(&format!("{}/static", e.id))
                    .ok_or("Missing raid obstacle artwork")?;
                scene.entities.push(crate::Entity {
                    uid: e.uid.clone(),
                    type_id: e.id,
                    kind: "obstacle".into(),
                    name: d.alias.clone(),
                    x: e.x,
                    y: e.y,
                    direction: crate::world::SE,
                    width: d.width as f64,
                    height: d.height as f64,
                    archived: serde_json::Value::Null,
                    tracks: tracks.clone(),
                });
            }
        }
        for unit in &self.units {
            let model = resolve(c, unit);
            if let Some(entity) = self.render_unit(base, c, v, unit, model)? {
                scene.entities.push(entity);
            }
        }
        Self::sort_render_entities(&mut scene.entities);
        Ok(scene)
    }
    pub(crate) fn render_deployment_unit(
        &self,
        base: &crate::Scene,
        unit: &Unit,
        player_model: Option<&str>,
    ) -> Result<Option<crate::Entity>, String> {
        let c = base
            .combat
            .as_ref()
            .ok_or("Missing mission renderer config")?;
        let v = c
            .views
            .get(&self.mission)
            .ok_or("Missing original mission artwork")?;
        let model = self.visual_unit_model(c, unit, |_| player_model);
        self.render_unit(base, c, v, unit, model)
    }

    fn render_unit(
        &self,
        base: &crate::Scene,
        c: &Config,
        v: &MissionView,
        u: &Unit,
        model: Option<&str>,
    ) -> Result<Option<crate::Entity>, String> {
        // createObjectBuilding0x4f38d omits damaged fences3000..3100;
        // ordinary destroyed buildings retain their original ruin artwork.
        if (u.kind == "unit" && u.hp <= 0) || (u.damaged && (3000..=3100).contains(&u.id)) {
            return Ok(None);
        }
        let x = u.x - OFFSET as f64;
        let y = u.y - OFFSET as f64;
        let opponent = c.missions[&self.mission].opponent.as_ref();
        let construction_stage = if u.kind == "building" && !u.damaged {
            opponent.and_then(|o| o.construction_stage(&u.uid))
        } else {
            None
        };
        let stage = if u.damaged { "damaged" } else { "done" };
        let black_facing = match (self.mission.as_str(), u.id, u.damaged) {
            // Raider art for the extractor has a single fixed orientation.
            (crate::online::RAID, 1027, _) => "sw",
            // Only the mobile mine needs to reuse the two southern views.
            (crate::online::RAID, 1010, false)
                if !base
                    .world
                    .as_ref()
                    .is_some_and(|world| world.flash_rotations.contains(&1010)) =>
            {
                match u.direction.as_str() {
                    "sw" | "ne" => "sw",
                    _ => "se",
                }
            }
            _ => &u.direction,
        };
        let art_id = if u.id == 1036 {
            1021
        } else {
            crate::construction::source_building(u.id)
        };
        let black_key = format!("{art_id}/black/{black_facing}/{stage}");
        let black_building = u.kind == "building"
            && self.tutorial.is_none()
            && construction_stage.is_none()
            && u.fraction != "player"
            && c.sprites.contains_key(&black_key);
        let key = if black_building {
            black_key
        } else if u.kind == "unit" {
            format!(
                "{}/{}/{}",
                model.map(str::to_owned).unwrap_or_else(|| u.id.to_string()),
                crate::zombies::sprite_side(u.enemy),
                u.direction
            )
        } else if u.kind == "obstacle" {
            format!("{}/static", u.id)
        } else {
            format!("{art_id}/{}/{stage}", u.direction)
        };
        let tracks = if u.kind == "decor" {
            v.fences
                .get(&format!("{},{}", x as i32, y as i32))
                .or_else(|| v.sprites.get(&key))
        } else {
            v.sprites.get(&key)
        };
        let tracks = tracks
            .filter(|t| !t.is_empty())
            .or_else(|| c.sprites.get(&key).filter(|t| !t.is_empty()))
            .or_else(|| {
                (u.kind == "unit")
                    .then(|| c.unit_tracks(u.id, model, u.enemy, &u.direction, "idle"))
                    .flatten()
            });
        let d = &c.defs[&u.id];
        let direction = match u.direction.as_str() {
            "se" => 0x100000,
            "sw" => 0x200000,
            "ne" => 0x400000,
            "nw" => 0x800000,
            "n" => 0x1000000,
            "s" => 0x2000000,
            "e" => 0x4000000,
            "w" => 0x8000000,
            _ => return Err("Unknown battle facing".into()),
        };
        let tracks = if let Some(stage) = construction_stage {
            base.world
                .as_ref()
                .and_then(|world| world.catalog.get(&u.id))
                .and_then(|definition| definition.tracks(stage, direction))
                .ok_or("Missing raid construction artwork")?
                .iter()
                .filter(|track| track.fps == 0.)
                .cloned()
                .collect()
        } else {
            tracks
                .or_else(|| {
                    if self.mission != crate::online::RAID {
                        return None;
                    }
                    let world = base.world.as_ref()?;
                    if u.damaged {
                        c.sprites.get(&format!("{art_id}/{}/damaged", u.direction))
                    } else {
                        world.catalog.get(&u.id)?.variants.get(&direction)
                    }
                })
                .ok_or_else(|| format!("Missing original battle artwork: {key}"))?
                .clone()
        };
        let visual_state = if u.damaged {
            0
        } else {
            construction_stage.unwrap_or(3)
        };
        Ok(Some(crate::Entity {
            uid: u.uid.clone(),
            type_id: u.id,
            kind: u.kind.clone(),
            name: d.alias.clone(),
            x,
            y,
            direction,
            width: u.w as f64,
            height: u.h as f64,
            archived: json!({"uid":u.uid,"type":u.id,"x":u.x,"y":u.y,"direction":direction,"state":visual_state,"hp":u.hp,"hp_max":u.hp_max,"enemy":u.enemy,"visual_model":model,"black_building":black_building}),
            tracks,
        }))
    }

    pub fn sort_render_entities(entities: &mut [crate::Entity]) {
        entities.sort_by(|a, b| {
            (a.y * 128. + a.x)
                .partial_cmp(&(b.y * 128. + b.x))
                .unwrap()
                .then(a.uid.cmp(&b.uid))
        });
    }
}

impl Config {
    pub fn validate_art(&self, scene: &crate::Scene) -> Result<(), String> {
        motion::validate_muzzles(self)?;
        let region = |texture: &str, src: [u32; 4], rect: [f64; 4]| -> Result<(), String> {
            let t = scene.textures.get(texture).ok_or("Missing mission PNG")?;
            if src[2] == 0
                || src[3] == 0
                || src[0].checked_add(src[2]).is_none_or(|x| x > t.width)
                || src[1].checked_add(src[3]).is_none_or(|y| y > t.height)
                || !rect.iter().all(|x| x.is_finite())
                || rect[2] <= 0.
                || rect[3] <= 0.
            {
                return Err("Mission sprite outside original atlas".into());
            }
            Ok(())
        };
        for (name, tiles) in &self.campaign_ground {
            if !self.views.contains_key(name) || tiles.len() > 20000 {
                return Err("Invalid Flash ground layer".into());
            }
            for tile in tiles.iter() {
                region(&tile.texture, tile.src, tile.rect)?;
            }
        }
        for (name, v) in &self.views {
            if !self.missions.contains_key(name)
                || !v.camera.iter().all(|x| x.is_finite())
                || !(0.12..=2.).contains(&v.camera[2])
                || v.terrain.len() > 100000
                || v.ground_details.len() > 20000
                || v.ground_detail_layer.is_some_and(|i| i > v.terrain.len())
                || v.sprites.len() > 4096
            {
                return Err("Invalid mission visual scope".into());
            }
            for t in v.terrain.iter().chain(&v.ground_details) {
                region(&t.texture, t.src, t.rect)?;
            }
        }
        if let Some(s) = &self.selection {
            for t in s
                .tiles
                .values()
                .chain(s.cursor.values())
                .chain(s.directions.values())
            {
                for f in t.frames.iter() {
                    for p in f {
                        region(&t.texture, p.src, p.rect)?;
                    }
                }
            }
        }
        for tracks in self
            .sprites
            .values()
            .chain(self.animations.values())
            .chain(
                self.hit_clips
                    .values()
                    .flat_map(|c| [&c.tracks, &c.flash_tracks]),
            )
            .chain(
                self.views
                    .values()
                    .flat_map(|v| v.sprites.values().chain(v.fences.values())),
            )
        {
            for t in tracks {
                if !t.fps.is_finite()
                    || !(0.0..=60.).contains(&t.fps)
                    || t.frames.is_empty()
                    || t.frames.len() > 256
                {
                    return Err("Invalid mission animation".into());
                }
                for f in t.frames.iter() {
                    for p in f {
                        region(&t.texture, p.src, p.rect)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod trigger_checks {
    use super::*;

    fn config(height: i32, fraction: &str) -> Config {
        let triggers = ["enter", "leave"].map(|ev| {
            json!({"name":ev,
                "events":[{"name":"UnitEnterOrLeaveZone", "data":{
                    "mEv":ev, "mZoneFilter":{"mZoneId":"checkpoint"},
                    "mUnitFilter":{"mFraction":fraction}}}],
                "actions":[{"name":"MessageBoxAction", "data":ev}]})
        });
        serde_json::from_value(json!({
            "defs": {"2100": {"group":"units", "alias":"test", "model":"test",
                "width":1, "height":1, "health":10, "attack":0,
                "distance":0, "speed":20, "ability":0, "heavy":false}},
            "missions": {"route": {"mission":"route", "mission_id":1, "title":"Route",
                "entities":[{"uid":"player", "id":2100, "x":5, "y":12, "fraction":"player"}],
                "obstacles":[], "zones":[{"name":"checkpoint", "x":0,
                    "y":if height == 1 {9} else {5}, "w":16, "h":height}],
                "triggers":triggers,
                "fractions":[], "locked":[], "fog":[0,0,128,128], "map_data":[]}},
            "sprites":{}, "animations":{}
        }))
        .unwrap()
    }

    #[test]
    fn campaign_hyenas_use_current_stats_for_allies_and_enemies_spawned_by_triggers() {
        let scene = crate::Scene::load(
            &std::path::PathBuf::from(env!("WARZONE_REPO_ROOT")).join("assets/pack"),
        )
        .unwrap();
        let c = scene.combat.as_ref().unwrap();
        let state = crate::production::State::seed(&scene, "hyena-campaign".into()).unwrap();
        let player = state.upgraded_player_definitions(&scene);
        for (id, hp, speed) in [(2009, 9, 3), (2116, 13, 4)] {
            assert_eq!(
                (c.defs[&id].health, c.defs[&id].speed, c.defs[&id].distance),
                (hp, speed, 4)
            );
        }
        let mut sides = BTreeSet::new();
        for name in c.campaign_names() {
            let mut battle = Battle::new(c, name, vec![]).unwrap();
            let spawns: Vec<_> = battle
                .triggers
                .iter()
                .enumerate()
                .flat_map(|(i, trigger)| {
                    trigger
                        .actions
                        .iter()
                        .enumerate()
                        .filter_map(move |(j, action)| {
                            (matches!(
                                action["name"].as_str(),
                                Some("SpawnEntityAction" | "ShowEntityAction")
                            ) && action["data"]["mEntityFilter"]["mItemId"]
                                .as_u64()
                                .is_some_and(|id| crate::balance::hyena(id as u32)))
                            .then_some((i, j))
                        })
                })
                .collect();
            let mut old_battle = battle.clone();
            old_battle.unit_balance_v2 = false;
            old_battle.unit_balance_v3 = false;
            state.configure_campaign_reinforcements(&scene, &mut old_battle);
            state.configure_campaign_reinforcements(&scene, &mut battle);
            for (i, j) in spawns {
                old_battle.perform(c, i, j, 0).unwrap();
                state.configure_campaign_reinforcements(&scene, &mut old_battle);
                let old = old_battle.units.last().unwrap();
                assert_eq!(
                    (old.hp_max, old.speed, old.distance),
                    (c.defs[&old.id].health - 1, c.defs[&old.id].speed - 1, 3)
                );
                old_battle.validate_with_player(c, &player).unwrap();
                battle.perform(c, i, j, 0).unwrap();
                let unit = battle.units.last().unwrap();
                assert!(unit.by_trigger);
                assert_eq!(
                    (unit.hp_max, unit.speed, unit.distance),
                    (c.defs[&unit.id].health, c.defs[&unit.id].speed, 4)
                );
                sides.insert(unit.enemy);
                battle.validate_with_player(c, &player).unwrap();
            }
        }
        assert_eq!(sides, [false, true].into());
    }

    #[test]
    fn campaign_reinforcements_use_academy_stats_and_art_and_keep_existing_wounds() {
        let scene = crate::Scene::load(
            &std::path::PathBuf::from(env!("WARZONE_REPO_ROOT")).join("assets/pack"),
        )
        .unwrap();
        let mut state = crate::production::State::seed(&scene, "reinforcements".into()).unwrap();
        state
            .systems
            .as_mut()
            .unwrap()
            .set("Upgrade-11016".into(), 1);
        let c = scene.combat.as_ref().unwrap();
        let mut battle = Battle::new(c, "mission_2_3", vec![]).unwrap();
        let spawns: Vec<_> = battle
            .triggers
            .iter()
            .enumerate()
            .flat_map(|(i, trigger)| {
                trigger
                    .actions
                    .iter()
                    .enumerate()
                    .filter_map(move |(j, action)| {
                        (action["name"] == "SpawnEntityAction"
                            && action["data"]["mFraction"] == "player")
                            .then_some((i, j))
                    })
            })
            .collect();
        let old_index = battle.units.len();
        let (i, j) = spawns[0];
        battle.perform(c, i, j, 0).unwrap();
        battle.units[old_index].hp -= 1;
        let defs = state.upgraded_player_definitions(&scene);
        battle.validate_with_player(c, &defs).unwrap();

        state.configure_campaign_reinforcements(&scene, &mut battle);
        let new_index = battle.units.len();
        let (i, j) = spawns[1];
        battle.perform(c, i, j, 0).unwrap();
        let def = &defs[&2005];
        assert!(def.health > c.defs[&2005].health);
        assert_eq!(battle.units[old_index].hp, def.health - 1);
        let new_unit = &battle.units[new_index];
        assert_eq!(
            (
                new_unit.hp,
                new_unit.attack,
                new_unit.distance,
                new_unit.speed
            ),
            (def.health, def.attack, def.distance, def.speed)
        );
        battle.validate_with_player(c, &defs).unwrap();
        let model = state.upgraded_model(&scene, 2005).unwrap();
        let view = battle
            .render_scene_with_models(&scene, &BTreeMap::from([(2005, model.into())]))
            .unwrap();
        assert_eq!(
            view.entities
                .iter()
                .find(|e| e.uid == new_unit.uid)
                .unwrap()
                .archived["visual_model"],
            model,
        );
    }

    #[test]
    fn passable_decor_in_campaign_allows_saving_a_squad_on_the_same_tile() {
        let mut c = config(1, "enemy");
        let mut decor = c.defs[&2100].clone();
        decor.group = "decor".into();
        decor.speed = 0;
        c.defs.insert(3005, decor);
        let mission = c.missions.get_mut("route").unwrap();
        mission.fog = [5 + OFFSET, 10 + OFFSET, 1, 3];
        for y in [10, 11] {
            mission.entities.push(SeedEntity {
                uid: format!("barrels-{y}"),
                id: 3005,
                x: 5.,
                y: f64::from(y),
                d: "se".into(),
                fraction: "enemy".into(),
            });
        }
        let mut battle = Battle::new(&c, "route", vec![]).unwrap();
        battle.phase = "battle".into();
        assert!(battle.player_move(&c, 0, [5, 10]).unwrap());
        assert_eq!(battle.units[0].cell(), battle.units[1].cell());
        assert!(!battle.units[1].keeps_fraction_alive("enemy"));
        let mut loaded: Battle =
            serde_json::from_value(serde_json::to_value(battle).unwrap()).unwrap();
        loaded.validate(&c).unwrap();
        loaded.units[1].kind = "building".into();
        assert!(loaded.validate(&c).is_err());
    }

    #[test]
    fn movement_crosses_thin_zones_and_enters_deep_zones_without_stopping_on_the_edge() {
        for (height, end, expected) in [
            (1, [5, 5], vec!["enter", "leave"]),
            (6, [5, 6], vec!["enter"]),
            // Stop alongside the authored single-cell checkpoint.
            (1, [5, 10], vec!["enter"]),
        ] {
            let c = config(height, "player");
            let mut battle = Battle::new(&c, "route", vec![]).unwrap();
            battle.phase = "battle".into();
            assert!(battle.player_move(&c, 0, end).unwrap());
            assert_eq!(battle.log, expected, "height {height}, end {end:?}");
        }
        // Passing the same checkpoints with the wrong faction must not fire.
        let c = config(1, "enemy");
        let mut battle = Battle::new(&c, "route", vec![]).unwrap();
        battle.phase = "battle".into();
        assert!(battle.player_move(&c, 0, [5, 5]).unwrap());
        assert!(battle.log.is_empty());
    }

    #[test]
    fn checkpoint_strips_preserve_landing_tutorial_and_wide_zone_dimensions() {
        let mut zone = Zone {
            name: "checkpoint".into(),
            x: 10,
            y: 10,
            w: 16,
            h: 1,
            kind: 0,
        };
        for y in 9..=11 {
            assert!(zone.contains_trigger([OFFSET + 15, OFFSET + y], true));
        }
        for p in [[9, 10], [26, 10], [15, 8], [15, 12]] {
            assert!(!zone.contains_trigger(p.map(|v| v + OFFSET), true));
        }
        assert!(!zone.contains_trigger([OFFSET + 15, OFFSET + 9], false));
        assert!(!zone.contains([OFFSET + 15, OFFSET + 9]));
        zone.kind = 2;
        assert!(!zone.contains_trigger([OFFSET + 15, OFFSET + 9], true));
        zone.kind = 0;
        zone.h = 5;
        assert!(!zone.contains_trigger([OFFSET + 15, OFFSET + 9], true));
        zone.w = 1;
        assert!(zone.contains_trigger([OFFSET + 9, OFFSET + 12], true));
        assert!(!zone.contains_trigger([OFFSET + 8, OFFSET + 12], true));
    }

    #[test]
    fn source_mission_checkpoint_events_accept_their_zone_boundaries() {
        let scene = crate::Scene::load(
            &std::path::PathBuf::from(env!("WARZONE_REPO_ROOT")).join("assets/pack"),
        )
        .unwrap();
        let c = scene.combat.as_ref().unwrap();
        let mut checked = 0;
        for (name, mission) in &c.missions {
            let battle = Battle::new(c, name, vec![]).unwrap();
            for event in mission
                .triggers
                .iter()
                .flat_map(|t| t["events"].as_array().unwrap())
                .filter(|e| e["name"] == "UnitEnterOrLeaveZone")
            {
                let zone = mission
                    .zones
                    .iter()
                    .find(|z| {
                        Some(z.name.as_str()) == event["data"]["mZoneFilter"]["mZoneId"].as_str()
                    })
                    .unwrap();
                let dy = i32::from(battle.tutorial.is_none() && zone.kind != 2 && zone.h == 1);
                let x = zone.x + zone.w / 2 + OFFSET;
                let y = zone.y + zone.h + dy + OFFSET;
                let filter = &event["data"]["mUnitFilter"];
                let fraction = filter["mFraction"]
                    .as_str()
                    .filter(|f| *f != "{ANY}")
                    .unwrap_or("player");
                let uid = filter["mSceneId"]
                    .as_str()
                    .filter(|id| *id != "{ANY}")
                    .unwrap_or("checkpoint-test");
                let data = json!({"eX0":x, "eY0":y, "eX1":x, "eY1":y-1, "fraction":fraction, "uid":uid, "type":2001});
                assert!(
                    battle.event_matches(c, event, 200, &data),
                    "{name}: {}",
                    zone.name
                );
                checked += 1;
            }
        }
        assert!(checked >= 20, "Only checked {checked} source events");
    }
}
