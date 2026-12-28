//! Deterministic, offline generation. Every building, research, upgrade and
//! trained squad uses the same validated transactions as a real base.
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use warzone_shared::{
    Scene,
    balance::{HARVESTER_RECIPES, WAREHOUSE_IDS},
    construction::{HARVESTER, MERCENARY_LABORATORY, MERCENARY_TENT, MERCENARY_WAREHOUSE},
    expansions::Payment,
    online::{SKALOV, SeasonReward},
    production::{Command, ProductionSource, State},
    pvp::RESOURCES,
    truce::MID,
    tuning::OBSTACLE_CLEAR_SECONDS,
    unit_recovery::HOSPITAL,
    world::{NE, NW, NewPlacement, SE, SW, expansion_position},
};

mod layout;
mod territory;
pub use layout::{Layout, assign};

pub const VERSION: i64 = 16;
const WIRE: u32 = 3001;
const FENCE: u32 = 3002;
const MEDICINE: u32 = 3004;
const CANNON: u32 = 1022;
use crate::{identity::BOT_STEMS as STEMS, tuning as cfg};
use cfg::{
    BOT_GUEST_IDS as GUESTS, BOT_HARVESTER_BUFFER as HARVESTER_BUFFER,
    BOT_HARVESTER_DEFENCE_LEVEL as HARVESTER_DEFENCE_LEVEL,
    BOT_HARVESTER_GUARDS as HARVESTER_GUARDS, BOT_STANDARD_PER_TIER as PER_TIER,
};

const _: () = {
    use crate::tuning::*;
    // Existing DB constraints and deterministic nickname pool support at most 720 bots.
    assert!(MIN_LEVEL >= 5 && MIN_LEVEL <= MAX_LEVEL && MAX_LEVEL <= 40);
    assert!(PER_TIER > 0 && PER_LEVEL <= 20);
    assert!(BOT_REFILL_HOURS > 0 && BOT_TRAINING_COST_FACTOR >= 0 && BOT_PRODUCTION_HOURS >= 0);
    assert!(BOT_GOLD_MIN_BEFORE_BONUS > 0 && BOT_GOLD_PERCENT > 0);
    assert!(BOT_GOLD_START_PERCENT >= 0 && BOT_GOLD_START_PERCENT <= 100);
    assert!(BOT_CLEAR_PERCENT[0] <= BOT_CLEAR_PERCENT[1] && BOT_CLEAR_PERCENT[1] <= 100);
    assert!(BOT_REPLICA_CLEAR_PERCENT <= 100);
    assert!(BOT_ROW_CHANCE <= 100 && BOT_WAREHOUSE_ROW_CHANCE <= 100);
    assert!(BOT_GUEST_LIMIT <= GUESTS.len());
    assert!(
        BOT_START_PERCENT[0] <= BOT_START_PERCENT[1]
            && BOT_START_PERCENT[1] <= 100
            && BOT_START_SPREAD <= BOT_START_PERCENT[0]
    );
    assert!(
        BOT_UPGRADE_DEPTH_STEP > 0
            && BOT_UPGRADE_BUDGET_LIMIT >= 0
            && BOT_UPGRADE_BUDGET_EXTRA_MAX < u32::MAX
    );
    assert!(
        BOT_BUILDINGS_EXTRA_PERCENT_MAX <= 100
            && BOT_OTHER_TROOP_WEIGHT > 0
            && BOT_OTHER_TROOP_WEIGHT <= i32::MAX as u32 / 7
    );
    assert!(BOT_GUEST_ONE_IN > 0 && HARVESTER_BUFFER > 0);
    let mut i = 0;
    while i < 4 {
        assert!(BOT_STYLE_CYCLE[i] < STYLES.len());
        assert!(BOT_SIGNATURE_WEIGHT[i] > 0 && BOT_SIGNATURE_WEIGHT[i] <= i32::MAX as u32 / 7);
        assert!(BOT_RESOURCE_PERCENT[i] > 0 && BOT_RESOURCE_PERCENT[i] <= 10000);
        assert!(BOT_TENTS_PERCENT[i] >= 0 && BOT_TENTS_PERCENT[i] <= 100);
        assert!(BOT_BUILDINGS_PERCENT[i] >= 0 && BOT_BUILDINGS_PERCENT[i] <= 100);
        assert!(
            BOT_ARMY_PERCENT[i] > 0
                && BOT_ARMY_PERCENT[i] <= 100
                && BOT_ARMY_EXTRA_PERCENT_MAX[i] <= 100
        );
        assert!(BOT_UPGRADES_PERCENT[i] >= 0);
        assert!(
            BOT_HOSPITAL_CHANCE[i] <= 100
                && BOT_MINISTRY_CHANCE[i] <= 100
                && BOT_CANNON_CHANCE[i] <= 100
        );
        assert!(
            BOT_MERCENARY_LAB_CHANCE[i] <= 100
                && BOT_MERCENARY_WAREHOUSE_CHANCE[i] <= 100
                && BOT_MERCENARY_TENT_CHANCE[i] <= 100
        );
        assert!(BOT_CANNON_PERCENT[i] > 0 && BOT_CANNON_PERCENT[i] <= 100);
        assert!(
            BOT_FENCE_MIN <= BOT_FENCE_MAX[i]
                && BOT_FENCE_PERCENT[i] <= 100
                && BOT_REINFORCED_PERCENT[i] <= 100
        );
        i += 1;
    }
    i = 1;
    while i < BOT_PLOT_FLOOR.len() {
        assert!(BOT_PLOT_FLOOR[i] >= BOT_PLOT_FLOOR[i - 1]);
        i += 1;
    }
};
#[derive(Clone, Copy)]
pub struct Difficulty {
    pub resource_percent: i64,
    tents_percent: i64,
    buildings_percent: i64,
    army_percent: i64,
    upgrades_percent: i64,
}
pub fn difficulty(slot: u32) -> Difficulty {
    let tier = tier_index(slot);
    Difficulty {
        resource_percent: cfg::BOT_RESOURCE_PERCENT[tier],
        tents_percent: cfg::BOT_TENTS_PERCENT[tier],
        buildings_percent: cfg::BOT_BUILDINGS_PERCENT[tier],
        army_percent: cfg::BOT_ARMY_PERCENT[tier],
        upgrades_percent: cfg::BOT_UPGRADES_PERCENT[tier],
    }
}
fn upgrade_budget(level: i64, slot: u32, roll: i64) -> usize {
    (((level - MIN_LEVEL) * cfg::BOT_UPGRADE_BUDGET_GROWTH + cfg::BOT_UPGRADE_BUDGET_BASE + roll)
        * difficulty(slot).upgrades_percent
        / 100)
        .clamp(0, cfg::BOT_UPGRADE_BUDGET_LIMIT) as usize
}
pub(super) fn production_rates(caps: [i64; 3], slot: u32) -> [i64; 3] {
    caps.map(|n| {
        if n > 0 {
            (n * difficulty(slot).resource_percent / (100 * cfg::BOT_REFILL_HOURS)).max(1)
        } else {
            0
        }
    })
}
fn coin_capacity(scene: &Scene, level: i64, training_coins: i64, historical: bool) -> i64 {
    let hourly_rate = scene
        .economy
        .as_ref()
        .unwrap()
        .recipes
        .values()
        .filter(|r| {
            r.seconds > 0
                && r.min_level <= level
                && (!historical || !HARVESTER_RECIPES.contains(&r.id))
        })
        .filter_map(|r| {
            r.outputs
                .get("playMoney")
                .map(|o| o.count * 3600 / r.seconds)
        })
        .max()
        .unwrap_or(0);
    let base =
        training_coins * cfg::BOT_TRAINING_COST_FACTOR + hourly_rate * cfg::BOT_PRODUCTION_HOURS;
    base.max(cfg::BOT_GOLD_MIN_BEFORE_BONUS) * cfg::BOT_GOLD_PERCENT / 100
}
// Frozen one-time conversion of pre-v15 wallets.
pub(super) fn increased_gold(old_cap: i64) -> i64 {
    old_cap * 5 / 4
}
fn number(value: &serde_json::Value, key: &str) -> i64 {
    value[key].as_i64().unwrap_or(0)
}
fn upgrade_depth(level: i64, unit: u32) -> usize {
    let unlock = cfg::BOT_UPGRADE_START_LEVELS[match unit {
        2005 => 1,
        2017 => 2,
        2007 | 2009 => 3,
        2011 => 4,
        2015 => 5,
        _ => 0,
    }];
    1 + ((level - unlock).max(0) / cfg::BOT_UPGRADE_DEPTH_STEP) as usize
}
pub const STANDARD_SLOTS: u32 = 4 * PER_TIER;
const REPLICA_SLOTS: u32 = 4 * cfg::BOT_PLAYER_LAYOUTS_PER_TIER;
pub const PER_LEVEL: u32 = STANDARD_SLOTS + REPLICA_SLOTS;
pub const POOL_SIZE: usize = (MAX_LEVEL - MIN_LEVEL + 1) as usize * PER_LEVEL as usize;

fn tier_index(slot: u32) -> usize {
    if slot < STANDARD_SLOTS {
        (slot / PER_TIER) as usize
    } else {
        ((slot - STANDARD_SLOTS) % 4) as usize
    }
}
pub const MIN_LEVEL: i64 = cfg::BOT_MIN_LEVEL;
pub const MAX_LEVEL: i64 = cfg::BOT_MAX_LEVEL;
pub const STYLES: [&str; 4] = ["infantry", "ranged", "strike", "fortress"];

// These follow the same style indices as STYLES and BOT_SIGNATURE_WEIGHT.
const SIGNATURES: [&[u32]; 4] = [
    cfg::BOT_INFANTRY_SIGNATURE,
    cfg::BOT_RANGED_SIGNATURE,
    cfg::BOT_STRIKE_SIGNATURE,
    cfg::BOT_FORTRESS_SIGNATURE,
];
const OPENINGS: [&[u32]; 4] = [
    cfg::BOT_INFANTRY_OPENING,
    cfg::BOT_RANGED_OPENING,
    cfg::BOT_STRIKE_OPENING,
    cfg::BOT_FORTRESS_OPENING,
];

fn initial_gold(cap: i64) -> i64 {
    cap * cfg::BOT_GOLD_START_PERCENT / 100
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) >> 16) as u32
    }
    fn range(&mut self, max: u32) -> u32 {
        self.next() % max
    }
}

fn guests(layout: Option<&Layout>, rng: &mut Random, limit: usize, one_in: u32) -> Vec<u32> {
    let mut guests = Vec::new();
    if limit == 0 {
        return guests;
    }
    if let Some(layout) = layout {
        for &(id, ..) in &layout.entities {
            if GUESTS.contains(&id) && !guests.contains(&id) {
                guests.push(id);
                if guests.len() == limit {
                    break;
                }
            }
        }
    } else {
        let mut remaining = GUESTS;
        let mut count = remaining.len();
        for _ in 0..limit {
            if rng.range(one_in) == 0 {
                let index = rng.range(count as u32) as usize;
                guests.push(remaining[index]);
                count -= 1;
                remaining.swap(index, count);
            }
        }
    }
    guests
}

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
pub struct Summary {
    pub difficulty: u32,
    pub resource_percent: i64,
    pub id: String,
    pub name: String,
    pub seed: String,
    pub level: i64,
    pub slot: u32,
    pub style: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_digest: Option<String>,
    pub buildings: BTreeMap<u32, usize>,
    pub decorations: BTreeMap<u32, usize>,
    pub army: BTreeMap<u32, usize>,
    pub upgrades: usize,
    pub population: [i64; 2],
    pub resources: [i64; 3],
    pub caps: [i64; 3],
    pub per_hour: [i64; 3],
    pub plots: usize,
    pub fingerprint: String,
}
pub struct Generated {
    pub state: State,
    pub summary: Summary,
}

fn dry_land(scene: &Scene, state: &State) -> Result<BTreeSet<[i32; 2]>, String> {
    let world = scene.world.as_ref().ok_or("No world")?;
    Ok(state
        .owned_plots()?
        .into_iter()
        .flat_map(|[x, y]| {
            (x * 6..x * 6 + 6).flat_map(move |a| (y * 6..y * 6 + 6).map(move |b| [a, b]))
        })
        .filter(|[x, y]| {
            let [a, b] = [x + 16, y + 16];
            (0..128).contains(&a)
                && (0..128).contains(&b)
                && world.water[a as usize].as_bytes()[b as usize] != b'1'
        })
        .collect())
}

fn land_center(land: &BTreeSet<[i32; 2]>) -> [i32; 2] {
    let n = land.len().max(1) as i32;
    [
        land.iter().map(|p| p[0]).sum::<i32>() / n,
        land.iter().map(|p| p[1]).sum::<i32>() / n,
    ]
}

fn headquarters_radius(land: &BTreeSet<[i32; 2]>) -> i32 {
    let span = (0..2)
        .map(|axis| {
            land.iter().map(|p| p[axis]).max().unwrap_or(0)
                - land.iter().map(|p| p[axis]).min().unwrap_or(0)
        })
        .max()
        .unwrap_or(0);
    span / 4 + 3
}

fn distance(a: [i32; 2], b: [i32; 2]) -> i32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs())
}

fn harvester_buffer_plots(scene: &Scene, site: [i32; 2]) -> Vec<u32> {
    let expansions = scene.expansions.as_ref().unwrap();
    let water = &scene.world.as_ref().unwrap().water;
    let [fx, fy, fw, fh] = expansions.fog;
    expansions
        .prices
        .keys()
        .copied()
        .filter(|id| {
            let Ok([x, y]) = expansion_position(*id as i32) else {
                return false;
            };
            expansions.available.contains(id)
                && (1..=15).contains(&x)
                && (1..=15).contains(&y)
                && (fx..fx + fw).contains(&(6 * x + 19))
                && (fy..fy + fh).contains(&(6 * y + 19))
                && (6 * x..6 * x + 6).any(|a| {
                    (6 * y..6 * y + 6).any(|b| {
                        distance(site, [a, b]) <= HARVESTER_BUFFER
                            && water[(a + 16) as usize].as_bytes()[(b + 16) as usize] != b'1'
                    })
                })
        })
        .collect()
}

fn harvester_buffer_owned(scene: &Scene, owned: &[[i32; 2]], site: [i32; 2]) -> bool {
    harvester_buffer_plots(scene, site)
        .iter()
        .all(|id| expansion_position(*id as i32).is_ok_and(|p| owned.contains(&p)))
}

fn neighbours([x, y]: [i32; 2]) -> [[i32; 2]; 4] {
    [[x - 1, y], [x + 1, y], [x, y - 1], [x, y + 1]]
}

// Distance to the actual owned dry-land boundary, including bays and cut-outs.
// Buildings do not turn an interior street into a deployment edge.
fn land_depth(land: &BTreeSet<[i32; 2]>) -> BTreeMap<[i32; 2], i32> {
    let mut depth = BTreeMap::new();
    let mut queue = VecDeque::new();
    for &p in land {
        if neighbours(p).iter().any(|q| !land.contains(q)) {
            depth.insert(p, 0);
            queue.push_back(p);
        }
    }
    while let Some(p) = queue.pop_front() {
        let next = depth[&p] + 1;
        for q in neighbours(p) {
            if land.contains(&q) && !depth.contains_key(&q) {
                depth.insert(q, next);
                queue.push_back(q);
            }
        }
    }
    depth
}

fn troop_role(id: u32) -> usize {
    match id {
        2015 | 2017 => 0, // SA-1000 and snipers, inside the defensive screen.
        2005 | 2007 => 1, // Commandos and Hammers, mobile counterattack reserve.
        _ => 2,           // Infantry, tanks and BMPs hold the outer approaches.
    }
}

fn sector(p: [i32; 2], center: [i32; 2]) -> usize {
    usize::from(p[0] >= center[0]) + 2 * usize::from(p[1] >= center[1])
}

struct DefencePlan {
    center: [i32; 2],
    depth: BTreeMap<[i32; 2], i32>,
    radii: [i32; 4],
    counts: [[usize; 3]; 4],
    rear_depth: i32,
    harvester: Option<[i32; 2]>,
    harvester_guards: usize,
}
impl DefencePlan {
    fn new(
        scene: &Scene,
        state: &State,
        center: [i32; 2],
        reachable: &BTreeSet<[i32; 2]>,
    ) -> Result<Self, String> {
        let depth = land_depth(&dry_land(scene, state)?);
        let mut radii = [1; 4];
        let mut maximum_depth = 0;
        for (&p, &d) in &depth {
            // The reachability graph already excludes water and static
            // footprints. Check actual troop occupancy when placing a squad.
            if reachable.contains(&p) {
                let index = sector(p, center);
                radii[index] = radii[index].max(distance(p, center));
                maximum_depth = maximum_depth.max(d);
            }
        }
        Ok(Self {
            center,
            depth,
            radii,
            counts: [[0; 3]; 4],
            rear_depth: maximum_depth.min(3),
            harvester: state.entities.values().find_map(|e| {
                (e["type"] == HARVESTER && e["isDeleted"] != true)
                    .then(|| [number(e, "x") as i32 - 16, number(e, "y") as i32 - 16])
            }),
            harvester_guards: 0,
        })
    }
}

fn generation_seed(scene_seed: &str, level: i64, slot: u32, layout: Option<&str>) -> String {
    let mut input = format!("warzone-bot/{VERSION}/{scene_seed}/{level}/{slot}");
    if let Some(hash) = layout {
        input.push('/');
        input.push_str(hash);
    }
    warzone_shared::save::digest(input.as_bytes())
}

/// Recheck reviewed files before importing them. No DB writes are allowed
/// until every selected profile has passed both this audit and raid opening.
pub fn validate_snapshot(scene: &Scene, scene_seed: &str, g: &Generated) -> Result<(), String> {
    let s = &g.summary;
    let state = &g.state;
    let replica = s.slot >= STANDARD_SLOTS;
    if !(MIN_LEVEL..=MAX_LEVEL).contains(&s.level)
        || s.difficulty != tier_index(s.slot) as u32 + 1
        || s.resource_percent != difficulty(s.slot).resource_percent
        || s.slot >= PER_LEVEL
        || s.id != format!("pvp-bot-{:02}-{:02}", s.level, s.slot)
        || replica != s.layout_digest.is_some()
        || s.layout_digest.as_ref().is_some_and(|digest| {
            digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit())
        })
        || s.seed != generation_seed(scene_seed, s.level, s.slot, s.layout_digest.as_deref())
        || s.style
            != if replica {
                "player"
            } else {
                STYLES[cfg::BOT_STYLE_CYCLE[(s.slot % 4) as usize]]
            }
        || !crate::identity::valid_length(&s.name)
        || s.name.chars().any(char::is_control)
        || state.test_only
        || state.seed_sha256 != scene_seed
        || state.resources["level"] != s.level
        || state.selected.is_some()
        || state.mission.is_some()
        || s.fingerprint
            != warzone_shared::save::digest(&serde_json::to_vec(state).map_err(|e| e.to_string())?)
    {
        return Err("Invalid generated profile identity/checksum".into());
    }
    state.validate(scene)?;
    let reachable = reachable(scene, state, &[])?;
    let land = dry_land(scene, state)?;
    let center = land_center(&land);
    let hqs: Vec<_> = state
        .world_entities(scene)?
        .into_iter()
        .filter(|e| e.type_id == 1000)
        .collect();
    if hqs.len() != 1
        || hqs[0].archived["state"] != 3
        || hqs[0].archived["isInBattle"] == true
        || !scene.entity_in_visible_world(&hqs[0])
        || hqs[0].tracks.is_empty()
    {
        return Err("Generated base must have exactly one visible completed headquarters".into());
    }
    let hq_cell = [hqs[0].x as i32, hqs[0].y as i32];
    if !replica && distance(hq_cell, center) > headquarters_radius(&land) {
        return Err("Headquarters is too far from the base centre".into());
    }
    let plan = DefencePlan::new(scene, state, hq_cell, &reachable)?;
    let mut harvester_guards = 0;
    if s.level >= HARVESTER_DEFENCE_LEVEL {
        let site = plan.harvester.ok_or("Bot has no completed harvester")?;
        if !harvester_buffer_owned(scene, &state.owned_plots()?, site) {
            return Err("Bot harvester is exposed at the land boundary".into());
        }
    }
    let mut sectors = [0usize; 4];
    let mut buildings = BTreeMap::new();
    let mut decorations = BTreeMap::new();
    let mut army = BTreeMap::new();
    for e in state.world_entities(scene)? {
        if (2000..3000).contains(&e.type_id) {
            let cell = [e.x as i32, e.y as i32];
            if plan
                .harvester
                .is_some_and(|site| distance(cell, site) <= HARVESTER_BUFFER)
            {
                harvester_guards += 1;
            }
            sectors[sector(cell, hq_cell)] += 1;
            if !replica
                && troop_role(e.type_id) == 0
                && plan.depth.get(&cell).copied().unwrap_or(-1) < plan.rear_depth
            {
                return Err("Ranged bot squad is exposed at the deployment edge".into());
            }
            if !reachable.contains(&[e.x as i32, e.y as i32]) {
                return Err("Enclosed bot squad".into());
            }
            if !GUESTS.contains(&e.type_id) {
                let r = scene
                    .workshop
                    .as_ref()
                    .unwrap()
                    .recipes
                    .get(&e.type_id)
                    .ok_or("Nonstandard bot troop")?;
                if !state.research_ready(r.research) {
                    return Err("Unresearched bot troop".into());
                }
            }
            *army.entry(e.type_id).or_insert(0usize) += 1;
        } else if (1000..2000).contains(&e.type_id) && ![1026, 1028].contains(&e.type_id) {
            if e.archived["state"] != 3 || e.archived["productionType"] != 0 {
                return Err("Unfinished bot building".into());
            }
            *buildings.entry(e.type_id).or_insert(0usize) += 1;
        } else if e.kind == "decor" {
            *decorations.entry(e.type_id).or_insert(0usize) += 1;
        }
    }
    if replica
        && cfg::BOT_REPLICA_CLEAR_PERCENT == 100
        && state
            .entities
            .keys()
            .any(|uid| state.can_clear_obstacle(scene, uid).is_ok())
    {
        return Err("Player-style base has uncleared territory".into());
    }
    if !replica && s.level >= HARVESTER_DEFENCE_LEVEL && harvester_guards < HARVESTER_GUARDS {
        return Err("Bot harvester has too few defenders".into());
    }
    if GUESTS
        .iter()
        .map(|id| army.get(id).copied().unwrap_or(0))
        .sum::<usize>()
        > cfg::BOT_GUEST_LIMIT
        || GUESTS.iter().any(|id| army.get(id).is_some_and(|&n| n > 1))
    {
        return Err("Too many guest squads".into());
    }
    let population = state.population(scene);
    // Reviewed snapshots can carry the capacity from before tents gained slots.
    let legacy_capacity = population.1 - 3 * buildings.get(&1003).copied().unwrap_or(0) as i64;
    let squads: usize = army.values().sum();
    let mut usable = [0usize; 4];
    for (&p, &depth) in &plan.depth {
        if reachable.contains(&p) && depth >= plan.rear_depth.min(2) {
            usable[sector(p, hq_cell)] += 1;
        }
    }
    // A coastal cut-out or a building can leave a quadrant without any
    // protected cells. Cover every usable side rather than forcing troops
    // back onto the deployment edge to satisfy a geometric quadrant count.
    let sides = usable.iter().filter(|n| **n > 0).count();
    if !replica
        && ((squads >= 6 && sectors.iter().filter(|n| **n > 0).count() < sides.min(3))
            || (squads >= 10
                && sectors
                    .iter()
                    .zip(usable)
                    .any(|(n, space)| *n == 0 && space > 0))
            || sectors.iter().any(|n| *n > squads.div_ceil(2) + 1))
    {
        return Err(format!(
            "Bot {} garrison is concentrated on one side: {sectors:?}",
            s.id
        ));
    }
    for (&id, &count) in &decorations {
        let item = scene
            .shop
            .as_ref()
            .unwrap()
            .items
            .get(&id)
            .ok_or("Unknown bot decoration")?;
        if item.min_level > s.level || count as i64 > item.max_count(s.level) {
            return Err("Bot decoration exceeds level rules".into());
        }
    }
    if buildings != s.buildings
        || decorations != s.decorations
        || army != s.army
        || s.population[0] != population.0
        || ![population.1, legacy_capacity].contains(&s.population[1])
        || population.0 <= 0
        || population.0 > s.population[1]
        || s.plots != state.owned_plots()?.len()
        || s.plots < territory::minimum(s.level, s.slot)
    {
        return Err("Generated base summary differs from profile".into());
    }
    for (&id, &n) in &buildings {
        if let Some(b) = scene.construction.as_ref().unwrap().buildings.get(&id)
            && (b.min_level > s.level || n as i64 > b.max_count(s.level))
        {
            return Err("Bot building exceeds level rules".into());
        }
    }
    for r in scene
        .research
        .as_ref()
        .unwrap()
        .items
        .values()
        .filter(|r| state.research_ready(r.id))
    {
        if r.min_level > s.level
            || !state.research_ready(r.parent)
            || (r.entity != 0 && !buildings.contains_key(&r.entity))
        {
            return Err("Bot research exceeds level rules".into());
        }
    }
    let upgrades = scene.upgrades.as_ref().unwrap();
    let mut allowed = BTreeSet::new();
    for id in [2001, 2005, 2017, 2009, 2007, 2011, 2015] {
        let r = &scene.workshop.as_ref().unwrap().recipes[&id];
        if state.research_ready(r.research)
            && (matches!(id, 2001 | 2005 | 2017) || buildings.contains_key(&1006))
        {
            allowed.extend(
                upgrades
                    .layers(id)?
                    .into_iter()
                    .take(upgrade_depth(s.level, id))
                    .flatten(),
            );
        }
    }
    let max_budget = upgrade_budget(
        s.level,
        s.slot,
        i64::from(cfg::BOT_UPGRADE_BUDGET_EXTRA_MAX),
    );
    if s.upgrades > max_budget {
        return Err("Bot upgrade budget exceeds level".into());
    }
    if upgrades
        .items
        .keys()
        .filter(|id| state.upgrade_ready(**id))
        .count()
        != s.upgrades
    {
        return Err("Bot upgrade summary differs".into());
    }
    for u in upgrades
        .items
        .values()
        .filter(|u| state.upgrade_ready(u.id))
    {
        if !allowed.contains(&u.id)
            || !u.parents.iter().all(|p| state.upgrade_ready(*p))
            || !u.research.iter().all(|r| state.research_ready(*r))
        {
            return Err("Invalid bot upgrade dependencies".into());
        }
    }
    let economy = scene.economy.as_ref().unwrap();
    let caps = ["fuel", "iron"].map(|resource| state.capacity(economy, resource));
    let warehouses = state
        .entities
        .values()
        .filter(|e| {
            e["state"] == 3
                && e["isDeleted"] != true
                && WAREHOUSE_IDS.iter().any(|id| e["type"] == *id)
        })
        .count() as i64;
    // A reviewed bot may have been generated before warehouse capacity increased.
    let legacy_caps = [caps[0] - 550 * warehouses, caps[1] - 15 * warehouses];
    if RESOURCES.map(|k| state.resources[k]) != s.resources
        || ![caps, legacy_caps].contains(&[s.caps[1], s.caps[2]])
        || s.resources
            .iter()
            .zip(s.caps)
            .any(|(n, cap)| *n < 0 || *n > cap || cap >= i32::MAX as i64)
        || s.resources[0] != initial_gold(s.caps[0])
        || s.per_hour != production_rates(s.caps, s.slot)
    {
        return Err("Invalid bot economic budget".into());
    }
    let training_coins: i64 = state
        .actions
        .iter()
        .filter(|a| a.kind == "workshop_start")
        .map(|a| -a.gains.get("playMoney").copied().unwrap_or(0))
        .sum();
    // Reviewed snapshots can predate the harvester yields in the current catalog.
    if ![false, true]
        .into_iter()
        .any(|historical| s.caps[0] == coin_capacity(scene, s.level, training_coins, historical))
    {
        return Err("Bot coin budget differs from production/training".into());
    }
    Ok(())
}

fn nickname(level: i64, slot: u32) -> String {
    // The multiplier is coprime to 720. Every stem occurs six times with
    // different spellings. Neither display names nor player IDs are imported.
    let index = (level - MIN_LEVEL) as usize * PER_LEVEL as usize + slot as usize;
    let code = (index * 137 + 53) % POOL_SIZE;
    let stem = code % STEMS.len();
    let (name, prefix) = STEMS[stem];
    let n = 10 + ((index * 41 + 3) % 89);
    match (code / STEMS.len(), stem % 3) {
        (0, _) => name.into(),
        (1, 0) => format!("{name}{n}"),
        (1, 1) => format!("{name}_{n}"),
        (1, _) => format!("{name}-{}", n % 10),
        (2, 0) => format!("{}_{name}", prefix[0]),
        (2, 1) => format!("{} {name}", prefix[1]),
        (2, _) => format!("{}-{name}", prefix[2]),
        (3, 0) => format!("x{name}x"),
        (3, 1) => format!("{}_{}", name.to_lowercase(), n % 10),
        (3, _) => format!("{}{}", name.to_uppercase(), 100 + n),
        (4, 0) => format!("{name}_X"),
        (4, 1) => format!("{name}{}", 1985 + n % 24),
        (4, _) => format!("{name}-{}", 100 + n),
        (_, 0) => format!("{name} {}", 100 + n),
        (_, 1) => format!("{n}_{name}"),
        _ => format!("{} {name}", prefix[3]),
    }
}

struct Generator<'a> {
    scene: &'a Scene,
    layout: Option<&'a Layout>,
    courtyard: bool,
    state: State,
    rng: Random,
    wall: i64,
    level: i64,
    slot: u32,
    road: i32,
    center: [i32; 2],
}
impl Generator<'_> {
    fn cells(&self) -> Result<Vec<[i32; 2]>, String> {
        Ok(self
            .state
            .owned_plots()?
            .into_iter()
            .flat_map(|[x, y]| {
                (x * 6..x * 6 + 6).flat_map(move |a| (y * 6..y * 6 + 6).map(move |b| [a, b]))
            })
            .collect())
    }
    fn bounds(&self, id: u32, p: [i32; 2], d: u32) -> [i32; 4] {
        let def = &self.scene.world.as_ref().unwrap().catalog[&id];
        let (w, h) = if [SW, NE].contains(&d) {
            (def.height as i32, def.width as i32)
        } else {
            (def.width as i32, def.height as i32)
        };
        [p[0] - w / 2, p[1] - h / 2, w, h]
    }
    fn occupied(&self, ignore: &str) -> BTreeSet<[i32; 2]> {
        let mut out = BTreeSet::new();
        let carried = self.state.harvester_field(ignore);
        for (uid, e) in &self.state.entities {
            if uid == ignore
                || Some(uid.as_str()) == carried
                || e["isDeleted"] == true
                || (carried.is_none() && self.state.can_clear_obstacle(self.scene, uid).is_ok())
            {
                continue;
            }
            let id = number(e, "type") as u32;
            let [mut x, mut y, mut w, mut h] = self.bounds(
                id,
                [number(e, "x") as i32 - 16, number(e, "y") as i32 - 16],
                number(e, "direction") as u32,
            );
            if id == 1000 && self.courtyard {
                // Keep the headquarters readable, with an open courtyard and
                // access on every side rather than hiding it behind tents.
                x -= 1;
                y -= 1;
                w += 2;
                h += 2;
            }
            out.extend((x..x + w).flat_map(|a| (y..y + h).map(move |b| [a, b])));
        }
        out
    }
    // Occasionally continue a short row like those on player bases. Keep the
    // ordinary sector preference for the other buildings and for blocked rows.
    fn row_extensions(&mut self, id: u32, preferred: [i32; 2]) -> Vec<([i32; 2], u32)> {
        let chance = match id {
            1003 | 1007 | 1010 => cfg::BOT_ROW_CHANCE,
            1016 => cfg::BOT_WAREHOUSE_ROW_CHANCE,
            _ => return Vec::new(),
        };
        if self.rng.range(100) >= chance {
            return Vec::new();
        }
        let mut candidates = Vec::new();
        for e in self
            .state
            .entities
            .values()
            .filter(|e| e["type"] == id && e["isDeleted"] != true)
        {
            let x = number(e, "x") as i32 - 16;
            let y = number(e, "y") as i32 - 16;
            let d = number(e, "direction") as u32;
            let [_, _, w, h] = self.bounds(id, [x, y], d);
            for p in [[x - w, y], [x + w, y], [x, y - h], [x, y + h]] {
                candidates.push((p, d));
            }
        }
        candidates.sort_unstable_by_key(|&(p, d)| (distance(p, preferred), p, d));
        candidates.dedup();
        candidates
    }
    fn position(
        &mut self,
        id: u32,
        ignore: &str,
        preferred: [i32; 2],
        central_courtyard: Option<i32>,
    ) -> Result<([i32; 2], u32), String> {
        let wanted = self.layout.and_then(|l| {
            l.poses(id).nth(if ignore.is_empty() {
                self.state.building_count(id) as usize
            } else {
                0
            })
        });
        let preferred = wanted.map_or(preferred, |p| p.0);
        let occupied = self.occupied(ignore);
        let owned: BTreeSet<_> = self.cells()?.into_iter().collect();
        let headquarters = id == 1000;
        let mut cells: Vec<_> = owned
            .iter()
            .copied()
            .filter(|&p| central_courtyard.is_none_or(|r| distance(p, preferred) <= r))
            .map(|p| {
                let score = (p[0] - preferred[0]).abs()
                    + (p[1] - preferred[1]).abs()
                    + if headquarters {
                        0
                    } else {
                        self.rng.range(8) as i32
                    };
                (score, self.rng.next(), p)
            })
            .collect();
        cells.sort_unstable();
        let first = if self.rng.range(2) == 0 { SE } else { SW };
        let mut directions = vec![first, if first == SE { SW } else { SE }];
        if matches!(id, 1021 | CANNON) {
            directions.extend([NE, NW]);
        }
        // The HQ can interrupt a procedural lane when its existing open
        // courtyard provides routes around it.
        let building = id < 2000 && !headquarters;
        let rows = if ignore.is_empty() && self.layout.is_none() {
            self.row_extensions(id, preferred)
        } else {
            Vec::new()
        };
        let ordinary = cells
            .into_iter()
            .flat_map(|(_, _, p)| directions.iter().map(move |&d| (p, d)));
        for (p, d) in wanted.into_iter().chain(rows).chain(ordinary) {
            let [x, y, w, h] = self.bounds(id, p, d);
            // Move an exposed HQ inward during generation. Never enlarge the
            // defender's territory when projecting the battle.
            if headquarters && territory::hq_footprint([x, y, w, h]).any(|p| !owned.contains(&p)) {
                continue;
            }
            if (x..x + w).any(|a| {
                (y..y + h).any(|b| {
                    // A dense player layout can seal off the whole courtyard.
                    // On retry reserve one through lane to the HQ as well.
                    let road = building
                        && if self.layout.is_some() {
                            self.courtyard && b == self.center[1]
                        } else {
                            (a - self.road).rem_euclid(6) < 2 || (b - self.road).rem_euclid(6) < 2
                        };
                    road || !owned.contains(&[a, b]) || occupied.contains(&[a, b])
                })
            }) {
                continue;
            }
            if (x..x + w).any(|a| {
                (y..y + h).any(|b| {
                    self.scene.world.as_ref().unwrap().water[(a + 16) as usize].as_bytes()
                        [(b + 16) as usize]
                        == b'1'
                })
            }) {
                continue;
            }
            let clear: Vec<_> = self
                .state
                .entities
                .iter()
                .filter_map(|(uid, e)| {
                    if self.state.can_clear_obstacle(self.scene, uid).is_err() {
                        return None;
                    }
                    let [a, b, c, d] = self.bounds(
                        number(e, "type") as u32,
                        [number(e, "x") as i32 - 16, number(e, "y") as i32 - 16],
                        number(e, "direction") as u32,
                    );
                    (x < a + c && a < x + w && y < b + d && b < y + h).then(|| uid.clone())
                })
                .collect();
            if !clear.is_empty() {
                for uid in clear {
                    self.state = self.state.clear_obstacle(self.scene, &uid, self.wall)?.0;
                }
                self.wall += OBSTACLE_CLEAR_SECONDS + 1;
                if let Some(next) = self
                    .state
                    .settle_obstacles(self.scene, self.wall, || Ok(self.rng.next()))?
                {
                    self.state = next;
                }
            }
            if self
                .state
                .placement_type(self.scene, id, ignore, p[0], p[1], d)
                .is_ok()
            {
                return Ok((p, d));
            }
        }
        Err(format!(
            "No connected building slot for {id} at level {} slot {}",
            self.level, self.slot
        ))
    }
    fn expand(&mut self) -> Result<(), String> {
        let mut choices = Vec::new();
        let water = &self.scene.world.as_ref().unwrap().water;
        for id in self.state.available_expansions(self.scene) {
            let [x, y] = expansion_position(id as i32)?;
            let wet = (6 * x..6 * x + 6)
                .flat_map(|a| (6 * y..6 * y + 6).map(move |b| [a + 16, b + 16]))
                .filter(|[a, b]| {
                    !(0..128).contains(a)
                        || !(0..128).contains(b)
                        || water[*a as usize].as_bytes()[*b as usize] == b'1'
                })
                .count();
            let score = (6 * x + 3 - self.center[0]).abs()
                + (6 * y + 3 - self.center[1]).abs()
                + wet as i32 * 2
                + self.rng.range(11) as i32;
            choices.push((score, id));
        }
        choices.sort_unstable();
        let id = choices.first().ok_or("No expansion available for bot")?.1;
        self.state = self
            .state
            .buy_expansion(self.scene, id, Payment::Coins, self.wall)?
            .0;
        Ok(())
    }
    fn secure_harvester_site(&mut self) -> Result<[i32; 2], String> {
        // The primary crystal field is nearest to the starting base. Expand
        // to it and then buy the dry approach plots before reserving buildings.
        let field = self
            .scene
            .entities
            .iter()
            .find(|e| e.type_id == 1026)
            .ok_or("Missing primary crystal field")?;
        let site = [field.x as i32, field.y as i32];
        let plots = harvester_buffer_plots(self.scene, site);
        while let Some(id) = self
            .state
            .available_expansions(self.scene)
            .into_iter()
            .find(|id| plots.contains(id))
        {
            self.state = self
                .state
                .buy_expansion(self.scene, id, Payment::Coins, self.wall)?
                .0;
        }
        self.state
            .placement_type(self.scene, HARVESTER, "", site[0], site[1], SW)?;
        Ok(site)
    }
    // Move last so an optional move cannot change the roster, income rolls or
    // expansion purchases. Keep the original site on crowded bases.
    fn relocate_harvester(&mut self) -> Result<(), String> {
        let Some((uid, _)) = self
            .state
            .entities
            .iter()
            .find(|(_, e)| e["type"] == HARVESTER && e["isDeleted"] != true)
        else {
            return Ok(());
        };
        let mut edit = self.state.begin_layout(self.scene, uid, false)?;
        let original = [edit.x, edit.y];
        let occupied = self.occupied(uid);
        let land = dry_land(self.scene, &self.state)?;
        let owned = self.state.owned_plots()?;
        let troops: BTreeSet<_> = self
            .state
            .world_entities(self.scene)?
            .into_iter()
            .filter(|e| (2000..3000).contains(&e.type_id))
            .map(|e| [e.x as i32, e.y as i32])
            .collect();
        // Historical exports only have the map's original deposits. Prefer an
        // explicitly moved site from a newer layout, never a different deposit.
        let requested = self.layout.and_then(|layout| {
            layout.poses(HARVESTER).find(|(p, _)| {
                !self
                    .scene
                    .entities
                    .iter()
                    .any(|e| e.is_crystal_field() && [e.x as i32, e.y as i32] == *p)
            })
        });
        let mut candidates: Vec<_> = land
            .iter()
            .copied()
            .filter(|&p| {
                let [x, y, w, h] = self.bounds(HARVESTER, p, edit.direction);
                p != original
                    && (x..x + w).all(|a| {
                        (y..y + h).all(|b| land.contains(&[a, b]) && !occupied.contains(&[a, b]))
                    })
            })
            .collect();
        candidates.sort_by_cached_key(|&p| {
            (
                requested.map_or(0, |(q, _)| distance(p, q)),
                self.rng.next(),
            )
        });
        for p in candidates {
            if self.level >= HARVESTER_DEFENCE_LEVEL
                && (!harvester_buffer_owned(self.scene, &owned, p)
                    || self.layout.is_none()
                        && troops
                            .iter()
                            .filter(|&&q| distance(p, q) <= HARVESTER_BUFFER)
                            .count()
                            < HARVESTER_GUARDS)
            {
                continue;
            }
            [edit.x, edit.y] = p;
            if self.state.placement(self.scene, &edit).is_err() {
                continue;
            }
            let next = self.state.apply_layout(self.scene, &edit, self.wall)?.0;
            if reachable(self.scene, &next, &[]).is_ok_and(|open| troops.is_subset(&open)) {
                self.state = next;
                break;
            }
        }
        Ok(())
    }
    fn building_point(&mut self, id: u32) -> [i32; 2] {
        let land = dry_land(self.scene, &self.state).unwrap_or_default();
        let radius = ((land.len() as f64).sqrt() / 3.).round() as i32;
        let directions = [
            [-1, -1],
            [1, -1],
            [1, 1],
            [-1, 1],
            [0, -1],
            [1, 0],
            [0, 1],
            [-1, 0],
        ];
        let count = self
            .state
            .entities
            .values()
            .filter(|e| (1000..2000).contains(&number(e, "type")) && e["isDeleted"] != true)
            .count();
        let direction = directions[(count + self.slot as usize) % directions.len()];
        let radius = if matches!(id, 1021 | CANNON) {
            radius
        } else {
            (radius * 2 / 3).max(4)
        };
        [
            self.center[0] + direction[0] * radius + self.rng.range(5) as i32 - 2,
            self.center[1] + direction[1] * radius + self.rng.range(5) as i32 - 2,
        ]
    }
    fn build(&mut self, id: u32) -> Result<String, String> {
        let preferred = self.building_point(id);
        let (p, d) = self.position_with_expansion(id, "", preferred)?;
        self.build_at(id, p, d)
    }
    fn position_with_expansion(
        &mut self,
        id: u32,
        ignore: &str,
        preferred: [i32; 2],
    ) -> Result<([i32; 2], u32), String> {
        let mut placement = self.position(id, ignore, preferred, None);
        for _ in 0..32 {
            if placement.is_ok() {
                break;
            }
            self.expand()?;
            placement = self.position(id, ignore, preferred, None);
        }
        placement
    }
    fn headquarters_position(&mut self, uid: &str) -> Result<([i32; 2], u32), String> {
        for _ in 0..32 {
            let land = dry_land(self.scene, &self.state)?;
            let center = land_center(&land);
            let radius = headquarters_radius(&land);
            if let Ok(position) = self.position(1000, uid, center, Some(radius)) {
                return Ok(position);
            }
            self.center = center;
            self.expand()?;
        }
        Err("No protected headquarters slot on bot base".into())
    }
    fn build_at(&mut self, id: u32, [x, y]: [i32; 2], d: u32) -> Result<String, String> {
        self.state = self
            .state
            .buy_building(
                self.scene,
                NewPlacement::new(id, [x, y], d),
                self.wall,
                || Ok(self.rng.next()),
            )?
            .0;
        let uid = self.state.selected.clone().ok_or("No new building")?;
        self.wall += number(&self.state.entities[&uid], "buildTotalTime") + 1;
        if self.state.construction_pending(self.scene, &uid) {
            self.state = self
                .state
                .finish_construction(self.scene, &uid, self.wall, || Ok(self.rng.next()))?
                .0;
        }
        Ok(uid)
    }
    fn unit(
        &mut self,
        id: u32,
        factory: Option<&str>,
        reachable: &BTreeSet<[i32; 2]>,
        plan: &mut DefencePlan,
    ) -> Result<(), String> {
        let trained = if let Some(factory) = factory {
            let start = Command::Start {
                uid: factory.into(),
                recipe: id,
            };
            self.state = self
                .state
                .workshop_apply(self.scene, &start, self.wall, || Ok(self.rng.next()))?
                .0;
            let started = number(&self.state.entities[factory], "productionStartTime");
            let recipe = self
                .state
                .workshop_choice(self.scene, factory, 0)
                .ok_or("Lost training recipe")?;
            self.wall += recipe.seconds + 1;
            Some(ProductionSource {
                uid: factory.into(),
                started,
            })
        } else {
            None
        };
        let role = troop_role(id);
        let existing: Vec<_> = self
            .state
            .entities
            .values()
            .filter(|e| (2000..3000).contains(&number(e, "type")) && e["isDeleted"] != true)
            .map(|e| [number(e, "x") as i32 - 16, number(e, "y") as i32 - 16])
            .collect();
        let preferred = self
            .layout
            .and_then(|l| l.poses(id).nth(self.state.building_count(id) as usize));
        let mut candidates = self.cells()?;
        let edge_buffer = if role == 0 {
            plan.rear_depth
        } else {
            plan.rear_depth.min(2)
        };
        let guard_site = plan.harvester.filter(|_| {
            self.level >= HARVESTER_DEFENCE_LEVEL && plan.harvester_guards < HARVESTER_GUARDS
        });
        candidates.retain(|p| {
            reachable.contains(p) && (self.layout.is_some() || plan.depth[p] >= edge_buffer)
        });
        let mut candidates: Vec<_> = candidates
            .into_iter()
            .map(|p| {
                if let Some((target, _)) = preferred {
                    return (distance(p, target), 0, self.rng.next(), p);
                }
                let group = sector(p, plan.center);
                let radial_percent = [21, 34, 48][role];
                let radius = (plan.radii[group] * radial_percent / 100).clamp(4, [6, 8, 10][role]);
                let sign = [
                    if group.is_multiple_of(2) { -1 } else { 1 },
                    if group < 2 { -1 } else { 1 },
                ];
                let preferred = [
                    plan.center[0] + sign[0] * radius,
                    plan.center[1] + sign[1] * radius,
                ];
                let load: usize = plan.counts[group].iter().sum();
                let support = if role != 0
                    && plan.counts[group][0] > 0
                    && plan.counts[group][1] + plan.counts[group][2] == 0
                {
                    80
                } else if role == 0 && plan.counts[group][1] + plan.counts[group][2] > 0 {
                    20
                } else {
                    0
                };
                let crowd = existing.iter().filter(|q| distance(**q, p) <= 1).count() as i32;
                let desired_depth = if role == 0 {
                    plan.rear_depth + 1
                } else if role == 1 {
                    plan.rear_depth
                } else {
                    2
                };
                (
                    guard_site.map_or(0, |site| distance(p, site)),
                    load as i32 * 200 - support
                        + distance(p, preferred) * 18
                        + (distance(p, plan.center) - [8, 10, 12][role]).max(0) * 100
                        + (plan.depth[&p] - desired_depth).abs() * 12
                        + crowd * 15
                        + self.rng.range(5) as i32,
                    self.rng.next(),
                    p,
                )
            })
            .collect();
        candidates.sort_unstable();
        let [x, y] = candidates
            .into_iter()
            .map(|(_, _, _, p)| p)
            .find(|p| {
                self.state
                    .placement_type(self.scene, id, "", p[0], p[1], SW)
                    .is_ok()
            })
            .ok_or("No reachable troop cell")?;
        let facing = preferred.map_or(SW, |v| v.1);
        if plan
            .harvester
            .is_some_and(|site| distance([x, y], site) <= HARVESTER_BUFFER)
        {
            plan.harvester_guards += 1;
        }
        plan.counts[sector([x, y], plan.center)][role] += 1;
        if id == SKALOV {
            // The league receipt, not the shared campaign type, grants the
            // hero bonus. Keep the same six UID rolls and planned guard cell.
            let prize = SeasonReward {
                skalov: true,
                ..Default::default()
            };
            self.state
                .grant_league_prize(self.scene, self.wall, prize)?;
            let edit = warzone_shared::world::LayoutEdit {
                uid: String::new(),
                x,
                y,
                direction: facing,
                rotation_only: false,
            };
            self.state = self
                .state
                .place_league_unit(self.scene, id, &edit, self.wall, || Ok(self.rng.next()))?
                .0;
            return Ok(());
        }
        let placement = NewPlacement::new(id, [x, y], facing);
        self.state = if let Some(source) = trained {
            self.state
                .place_trained_unit(self.scene, &source, placement, self.wall, || {
                    Ok(self.rng.next())
                })?
        } else {
            self.state
                .buy_shop_entity(self.scene, placement, self.wall, || Ok(self.rng.next()))?
        }
        .0;
        Ok(())
    }
    // Player bases often screen a whole side, bending around the next corner.
    // Follow the dry deployment edge even on irregular plots. Alternate sectors
    // between lines and leave gates for the garrison.
    fn fence(
        &mut self,
        free: &mut BTreeSet<[i32; 2]>,
        troops: &BTreeSet<[i32; 2]>,
        plan: &DefencePlan,
    ) -> Result<(), String> {
        let wire = &self.scene.shop.as_ref().unwrap().items[&WIRE];
        let limit = (wire.max_count(self.level) - self.state.building_count(WIRE)).max(0) as usize;
        let tier = tier_index(self.slot);
        // A starter base has a 15-section limit. Give it at least one full
        // side of a pair of plots. Mature bases can screen several approaches.
        let mut budget = (limit * cfg::BOT_FENCE_PERCENT[tier] / 100)
            .clamp(cfg::BOT_FENCE_MIN, cfg::BOT_FENCE_MAX[tier])
            .min(limit);
        // Reinforce the middle of a continuous screen. Keep the same total
        // footprint and gates as wire, including on narrow starter plots.
        let mut reinforced = self
            .scene
            .shop
            .as_ref()
            .unwrap()
            .items
            .get(&FENCE)
            .filter(|item| {
                item.min_level <= self.level
                    && (cfg::BOT_REINFORCED_SKIP_INTERVAL == 0
                        || !self.slot.is_multiple_of(cfg::BOT_REINFORCED_SKIP_INTERVAL))
            })
            .map_or(0, |item| {
                (item.max_count(self.level) - self.state.building_count(FENCE)).max(0)
            }) as usize;
        reinforced = reinforced.min(budget * cfg::BOT_REINFORCED_PERCENT[tier] / 100);
        let mut front = self.slot as usize % 4;
        while budget >= 5 {
            let length = budget.min(18 + tier * 6);
            let mut candidates = Vec::new();
            for &start in free.iter().filter(|p| plan.depth[*p] <= 2) {
                for [dx, dy] in [[1, 0], [0, 1], [-1, 0], [0, -1]] {
                    let step = |[x, y]: [i32; 2], [a, b]: [i32; 2]| [x + a, y + b];
                    let lane = |p: &[i32; 2]| free.contains(p) && plan.depth[p] <= 3;
                    // Trace each straight section just once, from its end.
                    if lane(&step(start, [-dx, -dy])) {
                        continue;
                    }
                    let trace = |from, dir| {
                        std::iter::successors(Some(from), move |&p| Some(step(p, dir)))
                            .take(length)
                            .take_while(lane)
                    };
                    let line: Vec<_> = trace(start, [dx, dy]).collect();
                    if line.len() < 4 {
                        continue;
                    }
                    let end = *line.last().unwrap();
                    for turn in [[-dy, dx], [dy, -dx]] {
                        let mut group = line.clone();
                        group.extend(trace(step(end, turn), turn).take(length - line.len()));
                        if group.len() < 5 {
                            continue;
                        }
                        let depth: i32 = group.iter().map(|p| plan.depth[p]).sum();
                        let mid = group[group.len() / 2];
                        let rank = 4 * (length - group.len()) as i32
                            + 6 * depth / group.len() as i32
                            + 8 * i32::from(sector(mid, plan.center) != front);
                        candidates.push((rank, group));
                        if line.len() == length {
                            break;
                        }
                    }
                }
            }
            candidates.sort_unstable();
            candidates.dedup();
            let mut placed = false;
            for (_, group) in candidates {
                let Ok(connected) = reachable(self.scene, &self.state, &group) else {
                    continue;
                };
                if !troops.is_subset(&connected)
                    || !connected.iter().any(|p| !plan.depth.contains_key(p))
                {
                    continue;
                }
                budget -= group.len();
                let length = reinforced.min(group.len());
                let length = if length >= 5 { length } else { 0 };
                let middle = (group.len() - length) / 2;
                reinforced -= length;
                for (i, [x, y]) in group.into_iter().enumerate() {
                    let material = if (middle..middle + length).contains(&i) {
                        FENCE
                    } else {
                        WIRE
                    };
                    self.state = self
                        .state
                        .buy_shop_entity(
                            self.scene,
                            NewPlacement::new(material, [x, y], SW),
                            self.wall,
                            || Ok(self.rng.next()),
                        )?
                        .0;
                    free.remove(&[x, y]);
                    for p in neighbours([x, y]) {
                        free.remove(&p);
                    }
                }
                front = (front + 1) % 4;
                placed = true;
                break;
            }
            if !placed {
                break;
            }
        }
        Ok(())
    }
    // Dress the finished layout without changing the garrison or its positions.
    fn decorate(&mut self, open: &BTreeSet<[i32; 2]>, plan: &DefencePlan) -> Result<(), String> {
        let entities = self.state.world_entities(self.scene)?;
        let troops: BTreeSet<_> = entities
            .iter()
            .filter(|e| (2000..3000).contains(&e.type_id))
            .map(|e| [e.x as i32, e.y as i32])
            .collect();
        let mut free: BTreeSet<_> = open
            .difference(&troops)
            .copied()
            .filter(|p| plan.depth.contains_key(p))
            .collect();
        let buildings: Vec<_> = entities
            .iter()
            .filter(|e| (1000..2000).contains(&e.type_id) && !e.is_crystal_field())
            .map(|e| (e.type_id, e.footprint().map(|n| n as i32)))
            .collect();
        // Keep a walkable courtyard. A run can turn a corner, but never close a
        // ring. Leave a gap between runs even where two buildings are adjacent.
        for &(id, bounds) in &buildings {
            if id == 1000 {
                for p in perimeter(bounds, 1) {
                    free.remove(&p);
                }
            }
        }
        self.fence(&mut free, &troops, plan)?;
        for id in [3005, 3006, 3009, MEDICINE] {
            let Some(item) = self.scene.shop.as_ref().unwrap().items.get(&id) else {
                continue;
            };
            if item.min_level > self.level {
                continue;
            }
            for _ in 0..self.rng.range(3) {
                let desired = 1 + self.rng.range(2) as usize;
                let limit =
                    (item.max_count(self.level) - self.state.building_count(id)).max(0) as usize;
                if limit == 0 {
                    break;
                }
                let mut options = Vec::new();
                for &(anchor, bounds) in &buildings {
                    // Barrels by the oil supply, ammunition by training and
                    // defence, portable toilets beside the tents.
                    let preferred = match id {
                        3005 => matches!(anchor, 1007 | 1006 | 1016 | MERCENARY_WAREHOUSE),
                        3006 => matches!(anchor, 1005 | 1021 | CANNON | 1016 | MERCENARY_WAREHOUSE),
                        MEDICINE => matches!(anchor, HOSPITAL | 1005 | MERCENARY_TENT),
                        _ => matches!(anchor, 1003 | MERCENARY_TENT),
                    };
                    if !preferred {
                        continue;
                    }
                    let ring = perimeter(bounds, 1);
                    for i in 0..ring.len() {
                        let group: Vec<_> = ring
                            .iter()
                            .cycle()
                            .skip(i)
                            .take(desired.min(limit))
                            .take_while(|p| free.contains(*p))
                            .copied()
                            .collect();
                        if !group.is_empty() {
                            let rank =
                                (desired - group.len()) as i32 * 4 + self.rng.range(6) as i32;
                            options.push((rank, self.rng.next(), group));
                        }
                    }
                }
                options.sort_unstable();
                let mut placed = false;
                for (_, _, group) in options {
                    let connected = reachable(self.scene, &self.state, &group)?;
                    if !troops.is_subset(&connected) {
                        continue;
                    }
                    let dir = if self.rng.range(2) == 0 { SW } else { SE };
                    for [x, y] in group {
                        self.state = self
                            .state
                            .buy_shop_entity(
                                self.scene,
                                NewPlacement::new(id, [x, y], dir),
                                self.wall,
                                || Ok(self.rng.next()),
                            )?
                            .0;
                        free.remove(&[x, y]);
                    }
                    placed = true;
                    break;
                }
                if !placed {
                    break;
                }
            }
        }
        Ok(())
    }
    fn research(&mut self, uid: &str) -> Result<(), String> {
        loop {
            let next = self
                .scene
                .research
                .as_ref()
                .unwrap()
                .items
                .values()
                .find(|r| {
                    !self.state.research_ready(r.id)
                        && r.min_level <= self.level
                        && self.state.research_access(self.scene, r).is_ok()
                })
                .cloned();
            let Some(r) = next else { break };
            self.state = self
                .state
                .research_apply(
                    self.scene,
                    &Command::Start {
                        uid: uid.into(),
                        recipe: r.id,
                    },
                    self.wall,
                )?
                .0;
            let started = number(&self.state.entities[uid], "productionStartTime");
            self.wall += r.seconds + 1;
            self.state = self
                .state
                .research_apply(
                    self.scene,
                    &Command::Collect {
                        uid: uid.into(),
                        recipe: r.id,
                        started,
                    },
                    self.wall,
                )?
                .0;
        }
        Ok(())
    }
    fn upgrades(&mut self, uid: &str, units: &[u32]) -> Result<(), String> {
        let c = self.scene.upgrades.as_ref().unwrap();
        let mut allowed = BTreeSet::new();
        for &unit in units {
            let depth = upgrade_depth(self.level, unit);
            allowed.extend(c.layers(unit)?.into_iter().take(depth).flatten());
        }
        let budget = upgrade_budget(
            self.level,
            self.slot,
            self.rng.range(cfg::BOT_UPGRADE_BUDGET_EXTRA_MAX + 1) as i64,
        );
        for _ in 0..budget {
            let mut available: Vec<_> = allowed
                .iter()
                .copied()
                .filter(|id| {
                    let u = &c.items[id];
                    !self.state.upgrade_ready(*id)
                        && self.state.upgrade_unlocked(u)
                        && u.parents.iter().all(|p| self.state.upgrade_ready(*p))
                        && u.research.iter().all(|r| self.state.research_ready(*r))
                })
                .collect();
            if available.is_empty() {
                break;
            }
            available.sort_unstable();
            let id = available[self.rng.range(available.len() as u32) as usize];
            self.state = self
                .state
                .upgrade_apply(
                    self.scene,
                    &Command::Start {
                        uid: uid.into(),
                        recipe: id,
                    },
                    self.wall,
                )?
                .0;
            let started = number(&self.state.entities[uid], "productionStartTime");
            self.wall += c.items[&id].seconds + 1;
            self.state = self
                .state
                .upgrade_apply(
                    self.scene,
                    &Command::Collect {
                        uid: uid.into(),
                        recipe: id,
                        started,
                    },
                    self.wall,
                )?
                .0;
        }
        Ok(())
    }
}

/// Walk a rectangular outline clockwise so neighbouring cells share an edge.
fn perimeter([x, y, w, h]: [i32; 4], offset: i32) -> Vec<[i32; 2]> {
    let (left, top, right, bottom) = (
        x - offset,
        y - offset,
        x + w - 1 + offset,
        y + h - 1 + offset,
    );
    (left..right)
        .map(|a| [a, top])
        .chain((top..bottom).map(|b| [right, b]))
        .chain((left + 1..=right).rev().map(|a| [a, bottom]))
        .chain((top + 1..=bottom).rev().map(|b| [left, b]))
        .collect()
}

/// Connected open terrain around the HQ, with original water and static
/// footprints. Troops are movable and therefore do not cut this graph.
fn reachable(
    scene: &Scene,
    state: &State,
    planned: &[[i32; 2]],
) -> Result<BTreeSet<[i32; 2]>, String> {
    let mut blocked: BTreeSet<_> = planned.iter().copied().collect();
    let world = scene.world.as_ref().ok_or("No world")?;
    let mut hq = None;
    for e in state.world_entities(scene)? {
        if (2000..3000).contains(&e.type_id) {
            continue;
        }
        let (w, h) = if [SW, NE].contains(&e.direction) {
            (e.height as i32, e.width as i32)
        } else {
            (e.width as i32, e.height as i32)
        };
        let [x, y] = [e.x as i32 - w / 2, e.y as i32 - h / 2];
        blocked.extend((x..x + w).flat_map(|a| (y..y + h).map(move |b| [a, b])));
        if e.type_id == 1000 {
            hq = Some([x, y, w, h]);
        }
    }
    let [fx, fy, fw, fh] = scene.visible_world_rect().ok_or("No world")?;
    let free = |[x, y]: [i32; 2]| {
        let [a, b] = [x + 16, y + 16];
        (x as f64) >= fx
            && (y as f64) >= fy
            && (x as f64) < fx + fw
            && (y as f64) < fy + fh
            && (0..128).contains(&a)
            && (0..128).contains(&b)
            && world.water[a as usize].as_bytes()[b as usize] != b'1'
            && !blocked.contains(&[x, y])
    };
    let [x, y, w, h] = hq.ok_or("No headquarters")?;
    let mut result = BTreeSet::new();
    let mut queue = VecDeque::new();
    // Select the largest component adjoining HQ, not an isolated pocket.
    let mut best = BTreeSet::new();
    for p in (x - 1..=x + w)
        .flat_map(|a| [y - 1, y + h].map(move |b| [a, b]))
        .chain((y..y + h).flat_map(|b| [x - 1, x + w].map(move |a| [a, b])))
    {
        if !free(p) || best.contains(&p) {
            continue;
        }
        result.clear();
        queue.clear();
        result.insert(p);
        queue.push_back(p);
        while let Some([a, b]) = queue.pop_front() {
            for q in [[a + 1, b], [a - 1, b], [a, b + 1], [a, b - 1]] {
                if free(q) && result.insert(q) {
                    queue.push_back(q);
                }
            }
        }
        if result.len() > best.len() {
            best = result.clone();
        }
    }
    if best.len() < 100 {
        return Err("HQ is enclosed".into());
    }
    Ok(best)
}

#[cfg(test)]
pub fn generate(
    scene: &Scene,
    scene_seed: &str,
    level: i64,
    slot: u32,
    now: i64,
) -> Result<Generated, String> {
    generate_layout(scene, scene_seed, level, slot, now, None)
}
pub fn generate_layout(
    scene: &Scene,
    scene_seed: &str,
    level: i64,
    slot: u32,
    now: i64,
    layout: Option<&Layout>,
) -> Result<Generated, String> {
    generate_with_courtyard(
        scene,
        scene_seed,
        level,
        slot,
        now,
        layout,
        layout.is_none(),
    )
}
fn generate_with_courtyard(
    scene: &Scene,
    scene_seed: &str,
    level: i64,
    slot: u32,
    now: i64,
    layout: Option<&Layout>,
    courtyard: bool,
) -> Result<Generated, String> {
    if !(MIN_LEVEL..=MAX_LEVEL).contains(&level)
        || slot >= PER_LEVEL
        || (slot >= STANDARD_SLOTS) != layout.is_some()
    {
        return Err("Unsupported bot level, slot or layout".into());
    }
    let layout_digest = layout.map(Layout::digest);
    let seed = generation_seed(scene_seed, level, slot, layout_digest.as_deref());
    // Keep the original land seed independent of the generator revision.
    let layout_seed = warzone_shared::save::digest(
        format!("warzone-bot/6/{scene_seed}/{level}/{slot}").as_bytes(),
    );
    let entropy = u64::from_str_radix(&layout_seed[..16], 16).map_err(|e| e.to_string())?;
    let mut state = State::seed(scene, scene_seed.into())?;
    let experience = scene
        .progression
        .as_ref()
        .unwrap()
        .levels
        .iter()
        .find(|v| v.id == level)
        .ok_or("Unknown bot level")?
        .experience;
    state.resources.extend([
        ("level".into(), level),
        ("exp".into(), experience),
        ("playMoney".into(), 100_000_000),
        ("fuel".into(), 20_000_000),
        ("iron".into(), 20_000_000),
        ("realMoney".into(), 1_000_000),
    ]);
    let materials: BTreeSet<_> = scene
        .upgrades
        .as_ref()
        .unwrap()
        .items
        .values()
        .flat_map(|u| u.items.keys().copied())
        .chain(
            scene
                .research
                .as_ref()
                .unwrap()
                .items
                .values()
                .flat_map(|r| r.items.keys().copied()),
        )
        .chain(
            scene
                .workshop
                .as_ref()
                .unwrap()
                .recipes
                .values()
                .flat_map(|r| r.items.keys().copied()),
        )
        .collect();
    for id in materials {
        state.inventory.insert(id.to_string(), 100_000);
    }
    for key in [
        "TutorialComplete",
        "tutorialCompleted",
        "Mission-5000",
        "TutorialPVPComplete",
    ] {
        state.systems.as_mut().unwrap().set(key.into(), 1);
    }
    for e in state
        .entities
        .values_mut()
        .filter(|e| e["isInBattle"] == true)
    {
        e["isInBattle"] = false.into();
    }
    state.sync_preferences();
    let mut g = Generator {
        layout,
        courtyard,
        scene,
        state,
        rng: Random(entropy),
        wall: now - 365 * 86400,
        level,
        slot,
        road: (entropy % 6) as i32,
        center: [48, 46],
    };
    let troops: Vec<_> = g
        .state
        .entities
        .iter()
        .filter(|(_, e)| (2000..3000).contains(&number(e, "type")))
        .map(|(uid, _)| uid.clone())
        .collect();
    for uid in troops {
        g.state = g.state.demolish(scene, &uid, g.wall)?.0;
    }
    if let Some(layout) = layout {
        g.acquire_layout_plots(layout)?;
    }
    // Give procedural starter layouts room for the first two wire runs.
    // The final pass releases unused edges after the garrison is in place.
    let mut plots = territory::minimum(level, slot);
    if layout.is_none() {
        plots = plots.max(8);
    }
    if level >= HARVESTER_DEFENCE_LEVEL {
        let site = g.secure_harvester_site()?;
        g.build_at(HARVESTER, site, SW)?;
    }
    while g.state.owned_plots()?.len() < plots {
        g.expand()?;
    }
    g.center = land_center(&dry_land(scene, &g.state)?);
    // Move the imported HQ and tent into the same open-lane layout as new objects.
    for id in [1000, 1003] {
        let uid = g
            .state
            .entities
            .iter()
            .find(|(_, e)| e["type"] == id && e["isDeleted"] != true)
            .ok_or("Missing seed building")?
            .0
            .clone();
        let ([x, y], d) = if id == 1000 {
            g.headquarters_position(&uid)?
        } else {
            let preferred = g.building_point(id);
            g.position_with_expansion(id, &uid, preferred)?
        };
        let mut edit = g.state.begin_layout(scene, &uid, false)?;
        edit.x = x;
        edit.y = y;
        edit.direction = d;
        if g.state.entities[&uid]["x"] != x + 16
            || g.state.entities[&uid]["y"] != y + 16
            || g.state.entities[&uid]["direction"] != d
        {
            g.state = g.state.apply_layout(scene, &edit, g.wall)?.0;
        }
        if id == 1000 {
            g.center = [x, y];
        }
    }
    let style = cfg::BOT_STYLE_CYCLE[(slot % 4) as usize];
    // Reserve large footprints before tents, warehouses and guns fragment the
    // buildable blocks. Open lanes stay available throughout placement.
    let barracks = g.build(1005)?;
    let academy = g.build(1019)?;
    g.build(1038)?;
    let factory = if level >= scene.construction.as_ref().unwrap().buildings[&1006].min_level {
        Some(g.build(1006)?)
    } else {
        None
    };
    if level >= scene.construction.as_ref().unwrap().buildings[&1020].min_level {
        let research = g.build(1020)?;
        g.research(&research)?;
    }
    // Vary premium infrastructure independently of the garrison style.
    // Only the Flash pack supplies the hospital, Foreign Ministry and gun tower.
    let tier = tier_index(slot);
    for (id, chance) in [
        (HOSPITAL, cfg::BOT_HOSPITAL_CHANCE[tier]),
        (MID, cfg::BOT_MINISTRY_CHANCE[tier]),
        (MERCENARY_LABORATORY, cfg::BOT_MERCENARY_LAB_CHANCE[tier]),
        (
            MERCENARY_WAREHOUSE,
            cfg::BOT_MERCENARY_WAREHOUSE_CHANCE[tier],
        ),
        (MERCENARY_TENT, cfg::BOT_MERCENARY_TENT_CHANCE[tier]),
    ] {
        if g.rng.range(100) < chance && g.state.building_offer(scene, id).is_ok() {
            g.build(id)?;
        }
    }
    for id in [1003, 1016, 1007, 1010, 1021] {
        let b = &scene.construction.as_ref().unwrap().buildings[&id];
        let max = b.max_count(level);
        let rules = difficulty(slot);
        let percent = match id {
            1003 => rules.tents_percent,
            1021 if style == 3 => rules.buildings_percent + cfg::BOT_FORTRESS_EXTRA_PERCENT,
            _ => rules.buildings_percent,
        } + if id == 1003 && tier_index(slot) == 3 {
            0
        } else {
            g.rng.range(cfg::BOT_BUILDINGS_EXTRA_PERCENT_MAX + 1) as i64
        };
        let count = ((max * percent + if id == 1003 { 99 } else { 0 }) / 100)
            .max(1)
            .min(max);
        while g.state.building_count(id) < count {
            g.build(id)?;
        }
    }
    if g.rng.range(100) < cfg::BOT_CANNON_CHANCE[tier]
        && g.state.building_offer(scene, CANNON).is_ok()
    {
        let limit = scene.construction.as_ref().unwrap().buildings[&CANNON].max_count(level);
        let count = (limit * cfg::BOT_CANNON_PERCENT[tier] / 100).clamp(1, limit);
        for _ in 0..count {
            g.build(CANNON)?;
        }
    }
    if level < HARVESTER_DEFENCE_LEVEL
        && let Some(site) = g.state.harvester_site(scene)
        && g.state.building_offer(scene, HARVESTER).is_ok()
    {
        g.build_at(HARVESTER, site, SW)?;
    }
    // Later large buildings can require additional plots. Centre the HQ again
    // on the final land footprint before assigning any defensive positions.
    let hq = g
        .state
        .entities
        .iter()
        .find(|(_, e)| e["type"] == 1000 && e["isDeleted"] != true)
        .ok_or("Missing completed headquarters")?
        .0
        .clone();
    let ([x, y], d) = g.headquarters_position(&hq)?;
    let mut edit = g.state.begin_layout(scene, &hq, false)?;
    edit.x = x;
    edit.y = y;
    edit.direction = d;
    if g.state.entities[&hq]["x"] != x + 16
        || g.state.entities[&hq]["y"] != y + 16
        || g.state.entities[&hq]["direction"] != d
    {
        g.state = g.state.apply_layout(scene, &edit, g.wall)?.0;
    }
    g.center = [x, y];
    let mut units = vec![2001];
    for id in [2005, 2017, 2009, 2007, 2011, 2015] {
        let r = &scene.workshop.as_ref().unwrap().recipes[&id];
        if g.state.research_ready(r.research) && (id == 2005 || id == 2017 || factory.is_some()) {
            units.push(id);
        }
    }
    g.upgrades(&academy, &units)?;
    let clearing = if layout.is_some() {
        cfg::BOT_REPLICA_CLEAR_PERCENT
    } else {
        let [low, high] = cfg::BOT_CLEAR_PERCENT;
        low + g.rng.range(high - low + 1)
    };
    g.clean_land(clearing)?;
    // A compact formation plus the extra buildings for a higher tier can
    // seal off the HQ. Repeat once reserving a courtyard and access lane.
    let reachable = match reachable(scene, &g.state, &[]) {
        Err(_) if !courtyard => {
            return generate_with_courtyard(scene, scene_seed, level, slot, now, layout, true);
        }
        other => other?,
    };
    let mut defence = DefencePlan::new(scene, &g.state, g.center, &reachable)?;
    let cap = g.state.population(scene).1;
    let percent = (difficulty(slot).army_percent
        + g.rng.range(cfg::BOT_ARMY_EXTRA_PERCENT_MAX[tier] + 1) as i64)
        .min(100);
    let target = cap * percent / 100;
    let mut training_coins = 0;
    let mut roster = Vec::new();
    let mut used = 0;
    if let Some(layout) = layout {
        // An anonymised export is sorted by type. Mix its order so low
        // population caps do not systematically drop every trained vehicle.
        let mut candidates: Vec<_> = layout
            .entities
            .iter()
            .map(|e| e.0)
            .filter(|id| units.contains(id))
            .collect();
        candidates.sort_by_cached_key(|_| g.rng.next());
        for id in candidates {
            let cost = g.state.upgraded_stat(
                scene,
                id,
                "population",
                scene.workshop.as_ref().unwrap().population[&id],
            );
            if cost > 0 && used + cost <= target {
                used += cost;
                roster.push(id);
            }
        }
    }
    loop {
        let choices: Vec<_> = units
            .iter()
            .copied()
            .filter(|id| {
                let base = scene.workshop.as_ref().unwrap().population[id];
                used + g.state.upgraded_stat(scene, *id, "population", base) <= target
            })
            .collect();
        if choices.is_empty() {
            break;
        }
        let weights: Vec<_> = choices
            .iter()
            .map(|id| {
                if SIGNATURES[style].contains(id) {
                    cfg::BOT_SIGNATURE_WEIGHT[style]
                } else {
                    cfg::BOT_OTHER_TROOP_WEIGHT
                }
            })
            .collect();
        let mut roll = g.rng.range(weights.iter().sum()) as i32;
        let mut id = choices[0];
        for (&candidate, weight) in choices.iter().zip(weights) {
            roll -= weight as i32;
            if roll < 0 {
                id = candidate;
                break;
            }
        }
        // Include a signature squad even when the remaining rolls favor support.
        if used == 0
            && let Some(&first) = OPENINGS[style]
                .iter()
                .find(|candidate| choices.contains(candidate))
        {
            id = first;
        }
        let base = scene.workshop.as_ref().unwrap().population[&id];
        let space = g.state.upgraded_stat(scene, id, "population", base);
        if space <= 0 {
            return Err("Invalid generated training population".into());
        }
        used += space;
        roster.push(id);
    }
    // Allocate scarce protected cells first. Infantry cannot occupy the rear
    // positions before the snipers/artillery for that group have been placed.
    roster.sort_by_key(|id| troop_role(*id));
    for id in roster {
        let owner = if [2001, 2005, 2017].contains(&id) {
            &barracks
        } else {
            factory.as_ref().ok_or("No factory")?
        };
        training_coins += g
            .state
            .upgraded_recipe(
                scene,
                &scene.workshop.as_ref().unwrap().recipes[&id],
                g.state.revision + 1,
            )
            .cost
            .get("playMoney")
            .copied()
            .unwrap_or(0);
        g.unit(id, Some(owner), &reachable, &mut defence)?;
    }
    if level >= cfg::BOT_GUEST_MIN_LEVEL {
        for id in guests(
            layout,
            &mut g.rng,
            cfg::BOT_GUEST_LIMIT,
            cfg::BOT_GUEST_ONE_IN,
        ) {
            if id == SKALOV || g.state.shop_placement_offer(scene, id).is_ok() {
                g.unit(id, None, &reachable, &mut defence)?;
            }
        }
    }
    if g.wall >= now {
        return Err("Bot history extends into the future".into());
    }
    let caps = [
        coin_capacity(scene, level, training_coins, false),
        g.state.capacity(scene.economy.as_ref().unwrap(), "fuel"),
        g.state.capacity(scene.economy.as_ref().unwrap(), "iron"),
    ];
    let [low, high] = cfg::BOT_START_PERCENT;
    let richness = low + g.rng.range(high - low + 1);
    let spread = cfg::BOT_START_SPREAD;
    let mut resources = caps.map(|cap| {
        (cap * i64::from(richness + g.rng.range(2 * spread + 1) - spread)
            * difficulty(slot).resource_percent
            / 10_000)
            .min(cap)
    });
    // Preserve all three RNG draws above so the fuel and iron rolls stay stable.
    resources[0] = initial_gold(caps[0]);
    if let Some(layout) = layout {
        g.place_decor(layout, &reachable)?;
    } else {
        g.decorate(&reachable, &defence)?;
    }
    territory::compact(scene, &mut g.state, level, slot)?;
    g.relocate_harvester()?;
    let per_hour = production_rates(caps, slot);
    for (key, value) in RESOURCES.into_iter().zip(resources) {
        g.state.resources.insert(key.into(), value);
    }
    g.state.resources.insert("realMoney".into(), 0);
    g.state.resources.insert("level".into(), level);
    g.state.resources.insert("exp".into(), experience);
    for n in g.state.inventory.values_mut() {
        *n = 0;
    }
    let prefs = g.state.systems.as_mut().unwrap();
    prefs.set("realMoneyFree".into(), 0);
    prefs.set("honor".into(), 0);
    g.state.selected = None;
    g.state.camera = [
        scene
            .projection
            .project(g.center[0] as f64, g.center[1] as f64)[0],
        scene
            .projection
            .project(g.center[0] as f64, g.center[1] as f64)[1],
        0.7,
    ];
    g.state.sync_preferences();
    g.state.validate(scene)?;
    let mut buildings = BTreeMap::new();
    let mut decorations = BTreeMap::new();
    let mut army = BTreeMap::new();
    for e in g.state.entities.values().filter(|e| e["isDeleted"] != true) {
        let id = number(e, "type") as u32;
        if (1000..2000).contains(&id) && ![1026, 1028].contains(&id) {
            *buildings.entry(id).or_default() += 1;
        }
        if (2000..3000).contains(&id) {
            *army.entry(id).or_default() += 1;
        }
        if (3000..=3100).contains(&id) {
            *decorations.entry(id).or_default() += 1;
        }
    }
    let population = g.state.population(scene);
    if population.0 <= 0 || population.0 > population.1 {
        return Err("Invalid bot population".into());
    }
    for (id, count) in &buildings {
        if let Some(b) = scene.construction.as_ref().unwrap().buildings.get(id)
            && *count as i64 > b.max_count(level)
        {
            return Err("Bot exceeds building limit".into());
        }
    }
    let summary = Summary {
        difficulty: tier_index(slot) as u32 + 1,
        resource_percent: difficulty(slot).resource_percent,
        id: format!("pvp-bot-{level:02}-{slot:02}"),
        name: nickname(level, slot),
        seed,
        level,
        slot,
        style: if layout.is_some() {
            "player"
        } else {
            STYLES[style]
        }
        .into(),
        layout_digest,
        buildings,
        decorations,
        army,
        upgrades: scene
            .upgrades
            .as_ref()
            .unwrap()
            .items
            .keys()
            .filter(|id| g.state.upgrade_ready(**id))
            .count(),
        population: [population.0, population.1],
        resources,
        caps,
        per_hour,
        plots: g.state.owned_plots()?.len(),
        fingerprint: warzone_shared::save::digest(
            &serde_json::to_vec(&g.state).map_err(|e| e.to_string())?,
        ),
    };
    Ok(Generated {
        state: g.state,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scene() -> Scene {
        Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
            .unwrap()
    }

    fn check_harvester(scene: &Scene, state: &State) -> [i32; 2] {
        let (uid, harvest) = state
            .entities
            .iter()
            .find(|(_, e)| e["type"] == HARVESTER)
            .unwrap();
        let field = state.harvester_field(uid).unwrap();
        let pos = |e: &serde_json::Value| [number(e, "x") as i32, number(e, "y") as i32];
        let site = pos(harvest);
        assert_eq!(site, pos(&state.entities[field]));
        for seed in scene.entities.iter().filter(|e| e.is_crystal_field()) {
            if seed.uid == field {
                let moves = state
                    .actions
                    .iter()
                    .filter(|a| a.uid == *uid && a.kind == "world_move")
                    .count();
                assert_eq!(moves, usize::from(site != pos(&seed.archived)));
            } else {
                assert_eq!(pos(&state.entities[&seed.uid]), pos(&seed.archived));
            }
        }
        site
    }

    #[test]
    fn guest_slots_keep_old_draws_and_never_repeat_the_hero() {
        for seed in 0..64 {
            let mut rng = Random(seed);
            let mut previous = Random(seed);
            let expected = (previous.range(8) == 0)
                .then(|| GUESTS[previous.range(GUESTS.len() as u32) as usize]);
            assert_eq!(guests(None, &mut rng, 1, 8), expected.as_slice());
            assert_eq!(rng.next(), previous.next());
        }
        let mut rng = Random(21);
        let all = guests(None, &mut rng, GUESTS.len(), 1);
        assert_eq!(
            all.into_iter().collect::<BTreeSet<_>>(),
            BTreeSet::from(GUESTS)
        );
        let layout = Layout {
            level: 20,
            plots: BTreeSet::new(),
            entities: vec![(SKALOV, 0, 0, SW), (SKALOV, 0, 0, SW), (2112, 0, 0, SW)],
        };
        assert_eq!(guests(Some(&layout), &mut rng, 2, 1), [SKALOV, 2112]);
        assert!(guests(Some(&layout), &mut rng, 0, 1).is_empty());
    }

    #[test]
    fn skalov_guest_gets_one_league_bonus_on_new_and_legacy_bases() {
        let scene = scene();
        let wall = 1_800_000_000;
        let mut state = generate(&scene, "hero", 5, 0, wall).unwrap().state;
        state.resources.insert("realMoney".into(), 500);
        state.sync_preferences();
        let center = land_center(&dry_land(&scene, &state).unwrap());
        let reachable = reachable(&scene, &state, &[]).unwrap();
        let mut plan = DefencePlan::new(&scene, &state, center, &reachable).unwrap();
        let mut g = Generator {
            scene: &scene,
            layout: None,
            courtyard: true,
            state: state.clone(),
            rng: Random(99),
            wall,
            level: 8,
            slot: 0,
            road: 0,
            center,
        };
        g.unit(SKALOV, None, &reachable, &mut plan).unwrap();
        let (uid, hero) = g
            .state
            .entities
            .iter()
            .find(|(_, e)| e["type"] == SKALOV)
            .unwrap();
        assert!(g.state.gifted_skalov(SKALOV, uid));
        let mut rng = Random(99);
        let legacy = state
            .buy_shop_entity(
                &scene,
                NewPlacement::new(
                    SKALOV,
                    [number(hero, "x") as i32 - 16, number(hero, "y") as i32 - 16],
                    SW,
                ),
                wall,
                || Ok(rng.next()),
            )
            .unwrap()
            .0;
        // The shop and the placement planner draw different random numbers
        // before generating a UID. Check each hero against its own receipt.
        let legacy_uid = legacy
            .entities
            .iter()
            .find(|(_, e)| e["type"] == SKALOV)
            .unwrap()
            .0;
        let old = serde_json::to_vec(&legacy).unwrap();
        let expected = &state.upgraded_player_definitions(&scene)[&SKALOV];
        let bonus = (expected.attack + 1, expected.distance + 1);
        for (bot, hero_uid) in [(&g.state, uid), (&legacy, legacy_uid)] {
            let projected = crate::bots::combat_profile(bot.clone());
            projected.validate(&scene).unwrap();
            assert!(projected.gifted_skalov(SKALOV, hero_uid));
            let visit =
                warzone_shared::online::BaseVisit::snapshot(&scene, &projected, "Bot".into(), wall)
                    .unwrap();
            let stats = visit
                .objects
                .iter()
                .find(|o| o.type_id == SKALOV)
                .unwrap()
                .stats
                .unwrap();
            assert_eq!((stats.attack, stats.distance), bonus);
            let mission = crate::raid::target(&scene, "Bot".into(), &projected, 5, wall).unwrap();
            let guard = &mission.opponent.unwrap().upgraded_guards[&SKALOV];
            assert_eq!((guard.attack, guard.distance), bonus);
        }
        assert_eq!(serde_json::to_vec(&legacy).unwrap(), old);
        assert!(!legacy.gifted_skalov(SKALOV, legacy_uid));
    }
    #[test]
    fn each_level_has_five_opponents_in_each_difficulty_tier() {
        let mut tiers = [0; 4];
        for slot in 0..PER_LEVEL {
            let tier = tier_index(slot);
            tiers[tier] += 1;
            assert_eq!(difficulty(slot).resource_percent, [75, 100, 125, 150][tier]);
        }
        assert_eq!(tiers, [5; 4]);
        assert_eq!(POOL_SIZE, 720);
    }

    #[test]
    fn each_extra_slot_uses_one_distinct_anonymised_layout() {
        let mut layouts = Vec::new();
        for level in MIN_LEVEL..=MAX_LEVEL {
            for y in 60..64 {
                layouts.push(Layout {
                    level,
                    plots: BTreeSet::from([334]),
                    entities: vec![(1000, 64, 62, SW), (2001, 44 + level as i32, y, SW)],
                });
            }
        }
        let selected = assign(&layouts).unwrap();
        assert_eq!(selected.len(), 144);
        assert_eq!(
            selected.values().copied().collect::<BTreeSet<_>>().len(),
            144
        );
        for ((level, slot), i) in selected {
            assert_eq!(level, layouts[i].level);
            assert!((STANDARD_SLOTS..PER_LEVEL).contains(&slot));
        }
        layouts[0] = layouts[1].clone();
        assert!(assign(&layouts).is_err());
    }

    #[test]
    fn land_floors_grow_with_level_and_are_shared_across_layout_sources() {
        for tier in 0..4 {
            let standard = tier * PER_TIER;
            let replica = STANDARD_SLOTS + tier;
            for level in MIN_LEVEL..=MAX_LEVEL {
                let plots = territory::minimum(level, standard);
                assert_eq!(plots, territory::minimum(level, replica));
                if level < MAX_LEVEL {
                    assert!(plots <= territory::minimum(level + 1, standard));
                }
            }
        }
        assert!(territory::minimum(39, 0) > territory::minimum(9, PER_LEVEL - 1));
    }

    #[test]
    fn player_style_preserves_an_open_garrison_and_clears_obstacles() {
        let scene = scene();
        let layout = Layout {
            level: 5,
            plots: BTreeSet::from([334, 387, 388, 444, 445, 506]),
            entities: vec![(1000, 64, 62, SW), (2001, 64, 65, SW)],
        };
        let g = generate_layout(
            &scene,
            "layout",
            5,
            STANDARD_SLOTS,
            1_800_000_000,
            Some(&layout),
        )
        .unwrap();
        validate_snapshot(&scene, "layout", &g).unwrap();
        crate::raid::validate_bot(&scene, &g.state).unwrap();
        check_harvester(&scene, &g.state);
        assert_eq!(g.summary.style, "player");
        let owned: BTreeSet<_> = g.state.owned_plots().unwrap().into_iter().collect();
        let zones = crate::raid::deployment_zones(&owned, scene.expansions.as_ref().unwrap().fog);
        let landing: Vec<_> =
            crate::raid::dry_landing_cells(&zones, &scene.world.as_ref().unwrap().water).collect();
        assert!(!landing.is_empty());
        assert!(
            landing
                .iter()
                .all(|p| !owned.contains(&p.map(|n| n.div_euclid(6))))
        );
        assert_eq!(g.summary.plots, owned.len());
        if cfg::BOT_REPLICA_CLEAR_PERCENT == 100 {
            assert!(
                g.state
                    .entities
                    .keys()
                    .all(|uid| g.state.can_clear_obstacle(&scene, uid).is_err())
            );
        }
        assert!(
            g.state
                .entities
                .values()
                .any(|e| e["type"] == 1000 && e["x"] == 64 && e["y"] == 62)
        );
    }

    #[test]
    fn exposed_replica_headquarters_keeps_a_real_border_after_compaction() {
        let scene = scene();
        let layout = Layout {
            level: 5,
            plots: BTreeSet::from([334, 387, 388, 444, 445, 506]),
            entities: vec![(1000, 54, 61, SW), (2001, 64, 65, SW)],
        };
        let base = generate_layout(
            &scene,
            "edge",
            5,
            STANDARD_SLOTS,
            1_800_000_000,
            Some(&layout),
        )
        .unwrap();
        let mission = crate::raid::validate_bot(&scene, &base.state).unwrap();
        let hq = base
            .state
            .world_entities(&scene)
            .unwrap()
            .into_iter()
            .find(|e| e.type_id == 1000)
            .unwrap();
        let [x, y, w, h] = hq.footprint().map(|n| n as i32);
        let land = base.state.owned_plots().unwrap();
        for a in x - 1..=x + w {
            for b in y - 1..=y + h {
                assert!(land.contains(&[a.div_euclid(6), b.div_euclid(6)]));
            }
        }
        assert!(
            crate::raid::dry_landing_cells(&mission.zones, &scene.world.as_ref().unwrap().water)
                .all(|[a, b]| !(x - 1..=x + w).contains(&a) || !(y - 1..=y + h).contains(&b))
        );
    }

    #[test]
    fn replica_harvester_respects_a_moved_site_and_keeps_the_same_garrison() {
        let scene = scene();
        let mut layout = Layout {
            level: HARVESTER_DEFENCE_LEVEL,
            plots: BTreeSet::from([334, 387, 388, 444, 445, 506]),
            entities: vec![(1000, 64, 62, SW), (2001, 64, 65, SW)],
        };
        let build = |layout: &Layout, slot| {
            let g = generate_layout(
                &scene,
                "miner",
                layout.level,
                slot,
                1_800_000_000,
                Some(layout),
            )
            .unwrap();
            validate_snapshot(&scene, "miner", &g).unwrap();
            let raid = crate::raid::validate_bot(&scene, &g.state).unwrap();
            let fields = raid.opponent.unwrap().relocated_fields;
            let harvest = raid.entities.iter().find(|e| e.id == HARVESTER).unwrap();
            let field = g.state.harvester_field(&harvest.uid).unwrap();
            let seed = scene.entities.iter().find(|e| e.uid == field).unwrap();
            let site = [harvest.x as i32, harvest.y as i32];
            assert_eq!(
                fields.get(field).copied(),
                (site != [seed.x as i32, seed.y as i32]).then_some(site)
            );
            g
        };
        let mut moved = None;
        for slot in STANDARD_SLOTS..PER_LEVEL {
            let g = build(&layout, slot);
            let site = check_harvester(&scene, &g.state);
            if g.state
                .actions
                .iter()
                .any(|a| a.recipe == HARVESTER && a.kind == "world_move")
            {
                moved = Some((g, site));
            }
        }
        let (base, [x, y]) = moved.expect("No viable move in any replica slot");
        layout.entities.push((HARVESTER, x, y, SW));
        let replay = build(&layout, base.summary.slot);
        assert_eq!(check_harvester(&scene, &replay.state), [x, y]);
        assert_eq!(base.summary.fingerprint, replay.summary.fingerprint);
    }

    #[test]
    fn nicknames_are_unique_and_acceptable_for_all_slots() {
        let mut seen = BTreeSet::new();
        for l in MIN_LEVEL..=MAX_LEVEL {
            for s in 0..PER_LEVEL {
                let name = nickname(l, s);
                assert!(crate::identity::valid_length(&name), "{name}");
                assert!(seen.insert(name.to_lowercase()), "{name}");
            }
        }
    }
    #[test]
    fn upgraded_garrisons_cover_the_base_with_protected_ranged_units() {
        let scene = scene();
        let mut decor = BTreeSet::new();
        let mut built = BTreeSet::new();
        let mut corners = false;
        let (mut grouped, mut total) = (0, 0);
        let mut harvesters = BTreeSet::new();
        for slot in 0..STANDARD_SLOTS {
            let generated = generate(&scene, "defence", 40, slot, 1_800_000_000).unwrap();
            validate_snapshot(&scene, "defence", &generated).unwrap();
            crate::raid::validate_bot(&scene, &generated.state).unwrap();
            harvesters.insert(check_harvester(&scene, &generated.state));
            let units = generated.state.world_entities(&scene).unwrap();
            for e in units
                .iter()
                .filter(|e| matches!(e.type_id, 1003 | 1007 | 1010 | 1016))
            {
                let [x, y, w, h] = e.footprint();
                total += 1;
                if units.iter().any(|other| {
                    let [a, b, width, height] = other.footprint();
                    other.type_id == e.type_id
                        && [w, h] == [width, height]
                        && (((a - x).abs() == w && b == y) || ((b - y).abs() == h && a == x))
                }) {
                    grouped += 1;
                }
            }
            built.extend(generated.summary.buildings.keys().copied());
            built.extend(generated.summary.decorations.keys().copied());
            let wire: BTreeSet<_> = units
                .iter()
                .filter(|e| matches!(e.type_id, WIRE | FENCE))
                .map(|e| [e.x as i32, e.y as i32])
                .collect();
            assert!(wire.len() >= 35);
            let mut remaining = wire.clone();
            let mut longest = 0;
            while let Some(first) = remaining.pop_first() {
                let mut queue = vec![first];
                let mut length = 0;
                while let Some(p) = queue.pop() {
                    length += 1;
                    queue.extend(neighbours(p).into_iter().filter(|q| remaining.remove(q)));
                }
                assert!(length >= 5);
                longest = longest.max(length);
            }
            assert!(longest >= 12);
            for &p in &wire {
                let [left, right, top, bottom] = neighbours(p).map(|q| wire.contains(&q));
                assert!(left || right || top || bottom, "isolated wire at {p:?}");
                corners |= (left || right) && (top || bottom);
            }
            for e in units
                .iter()
                .filter(|e| matches!(e.type_id, MEDICINE | 3005 | 3006 | 3009))
            {
                decor.insert(e.type_id);
                assert!(units.iter().any(|b| {
                    let suitable = match e.type_id {
                        3005 => matches!(b.type_id, 1006 | 1007 | 1016 | MERCENARY_WAREHOUSE),
                        3006 => {
                            matches!(b.type_id, 1005 | 1016 | 1021 | CANNON | MERCENARY_WAREHOUSE)
                        }
                        MEDICINE => matches!(b.type_id, HOSPITAL | 1005 | MERCENARY_TENT),
                        _ => matches!(b.type_id, 1003 | MERCENARY_TENT),
                    };
                    suitable
                        && perimeter(b.footprint().map(|n| n as i32), 1)
                            .contains(&[e.x as i32, e.y as i32])
                }));
            }
            let hq = units.iter().find(|e| e.type_id == 1000).unwrap();
            let center = [hq.x as i32, hq.y as i32];
            let mut radii = [Vec::new(), Vec::new(), Vec::new()];
            for e in units.iter().filter(|e| (2000..3000).contains(&e.type_id)) {
                radii[troop_role(e.type_id)].push(distance([e.x as i32, e.y as i32], center));
            }
            if !radii[0].is_empty() && !radii[2].is_empty() {
                let mean = |r: &Vec<i32>| r.iter().sum::<i32>() as f64 / r.len() as f64;
                assert!(
                    mean(&radii[0]) <= mean(&radii[2]) + 1.,
                    "ranged units outside the screen in slot {slot}: {radii:?}"
                );
            }
        }
        assert!(corners);
        assert!(harvesters.len() > 1);
        // Keep both aligned groups and standalone buildings across the tiers.
        assert!(
            (25..=70).contains(&(grouped * 100 / total)),
            "{grouped}/{total}"
        );
        assert!(BTreeSet::from([3005, 3006, 3009]).is_subset(&decor));
        for id in [
            MERCENARY_TENT,
            MERCENARY_LABORATORY,
            MERCENARY_WAREHOUSE,
            HOSPITAL,
            MID,
            MEDICINE,
            CANNON,
            FENCE,
        ] {
            if scene.shop.as_ref().unwrap().items.contains_key(&id) {
                assert!(built.contains(&id), "Missing {id} across all defence tiers");
            }
        }
    }
    #[test]
    fn reviewed_bases_cannot_omit_or_hide_the_headquarters() {
        let scene = scene();
        let mut g = generate(&scene, "headquarters", 5, 0, 1_800_000_000).unwrap();
        let uid = g
            .state
            .entities
            .iter()
            .find(|(_, e)| e["type"] == 1000)
            .unwrap()
            .0
            .clone();
        for key in ["isDeleted", "isInBattle"] {
            g.state.entities.get_mut(&uid).unwrap()[key] = true.into();
            g.summary.fingerprint =
                warzone_shared::save::digest(&serde_json::to_vec(&g.state).unwrap());
            assert!(validate_snapshot(&scene, "headquarters", &g).is_err());
            assert!(crate::raid::validate_bot(&scene, &g.state).is_err());
            g.state.entities.get_mut(&uid).unwrap()[key] = false.into();
        }
    }
    #[test]
    fn pre_update_harvester_coin_budgets_remain_valid_for_reviewed_bots() {
        let scene = scene();
        let mut historical = scene.clone();
        let economy = historical.economy.as_mut().unwrap();
        economy
            .recipes
            .retain(|id, _| !HARVESTER_RECIPES.contains(id));
        economy
            .buildings
            .get_mut(&warzone_shared::construction::HARVESTER)
            .unwrap()
            .recipes
            .retain(|id| !HARVESTER_RECIPES.contains(id));
        let wall = 1_800_000_000;
        let reviewed = generate(&historical, "old-harvester", 5, 0, wall).unwrap();
        let current = generate(&scene, "old-harvester", 5, 0, wall).unwrap();
        assert!(reviewed.summary.caps[0] < current.summary.caps[0]);
        validate_snapshot(&scene, "old-harvester", &reviewed).unwrap();
        validate_snapshot(&scene, "old-harvester", &current).unwrap();
    }

    #[test]
    fn generation_is_reproducible_and_each_early_slot_has_a_distinct_legal_layout() {
        let scene = scene();
        let now = 1_800_000_000;
        let mut maps = BTreeSet::new();
        let mut harvesters = BTreeSet::new();
        for slot in 0..STANDARD_SLOTS {
            let a = generate(&scene, "test", 5, slot, now).unwrap();
            let b = generate(&scene, "test", 5, slot, now).unwrap();
            assert_eq!(a.summary.fingerprint, b.summary.fingerprint);
            validate_snapshot(&scene, "test", &a).unwrap();
            harvesters.insert(check_harvester(&scene, &a.state));
            let mut layout: Vec<_> = a
                .state
                .entities
                .values()
                .filter(|e| e["isDeleted"] != true)
                .map(|e| {
                    (
                        number(e, "type"),
                        number(e, "x"),
                        number(e, "y"),
                        number(e, "direction"),
                    )
                })
                .collect();
            layout.sort_unstable();
            assert!(maps.insert(layout));
            assert_eq!(a.state.resources["level"], 5);
            assert_eq!(a.summary.decorations.len(), 1);
            assert!((10..=15).contains(&a.summary.decorations[&WIRE]));
            assert!(a.summary.army.keys().all(|id| *id == 2001));
            if tier_index(slot) >= 2 {
                assert!(a.summary.upgrades > 0);
            }
            assert_eq!(
                a.summary.resources[0],
                a.summary.caps[0] * cfg::BOT_GOLD_START_PERCENT / 100
            );
            assert!(
                a.summary
                    .resources
                    .into_iter()
                    .zip(a.summary.caps)
                    .skip(1)
                    .all(
                        |(n, cap)| n >= cap * difficulty(slot).resource_percent / 400
                            && n <= (cap * 3 * difficulty(slot).resource_percent / 400).min(cap)
                    )
            );
        }
        assert!(harvesters.len() > 1);
    }
}
