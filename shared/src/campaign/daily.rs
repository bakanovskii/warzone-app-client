//! Banked PvP quests, each with three parallel goals. Only the server
//! supplies the clock, seed, league and settled raid statistics.
use crate::{
    Scene,
    production::State,
    systems::{Award, Exercise, Quest},
};
use crate::{production::EventKind, tuning as t};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const KEY: &str = "__daily_pvp_v1";

pub(super) const fn band(level: i64) -> usize {
    let mut i = 0;
    while i < t::DAILY_BAND_STARTS.len() && level >= t::DAILY_BAND_STARTS[i] {
        i += 1;
    }
    i
}

pub fn day(now: i64) -> i64 {
    now.saturating_add(3 * 3600).div_euclid(86400)
}

#[derive(Default)]
pub struct Battle {
    pub id: i64,
    pub win: bool,
    pub stars: i64,
    pub destroyed: Vec<u32>,
    pub vehicles: bool,
    pub losses: i64,
    pub turns: i64,
    pub squads: i64,
    pub higher: bool,
    /// Net raid loot. Recovered resources from revenge do not qualify.
    pub fuel: i64,
    pub iron: i64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
enum Goal {
    Stars,
    Wins,
    Raids,
    Fuel,
    Iron,
    Perfect,
    Hq,
    Factory,
    Academy,
    Wells,
    Mines,
    Guns,
    Cannons,
    Tank,
    Hyena,
    Sniper,
    Scout,
    Trooper,
    Foot,
    Safe,
    Quick,
    Small,
    Higher,
}
use Goal::*;

const GROUPS: [&[Goal]; 3] = [
    &[Stars, Wins, Raids, Fuel, Iron, Perfect],
    &[
        Hq, Factory, Academy, Wells, Mines, Guns, Cannons, Tank, Hyena, Sniper, Scout, Trooper,
    ],
    &[Foot, Safe, Quick, Small, Higher],
];

// A task already issued must keep its victory conditions after a balance update.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Conditions {
    required: usize,
    quick_turns: i64,
    small_squads: i64,
    destroy_types: Vec<u32>,
}

impl Conditions {
    fn new(destroy: Goal) -> Self {
        Self {
            required: t::DAILY_REQUIRED_GOALS,
            quick_turns: t::DAILY_QUICK_TURNS,
            small_squads: t::DAILY_SMALL_SQUADS,
            destroy_types: destroy.types().to_vec(),
        }
    }
}

impl Default for Conditions {
    fn default() -> Self {
        // Original tasks created before conditions were saved.
        Self {
            required: 2,
            quick_turns: 30,
            small_squads: 10,
            destroy_types: Vec::new(),
        }
    }
}

// Fail the build before a mission generator can select an empty pool or a
// zero target. There must still be a candidate after excluding yesterday's.
const _: () = {
    assert!(t::DAILY_REQUIRED_GOALS > 0 && t::DAILY_REQUIRED_GOALS <= GROUPS.len());
    assert!(t::DAILY_MIN_LEVEL > 0 && t::DAILY_QUEUE_LIMIT > 0);
    assert!(t::DAILY_SMALL_SQUADS > 0 && t::DAILY_QUICK_TURNS > 0);
    assert!(t::DAILY_CASH_ONE_IN > 0 && t::DAILY_CASH_AMOUNT > 0);
    assert!(t::DAILY_RANKED_AMOUNT > 0);
    let mut i = 0;
    while i < t::DAILY_MATERIAL_ITEMS.len() {
        assert!(matches!(t::DAILY_MATERIAL_ITEMS[i], 4801..=4806));
        i += 1;
    }
    i = 0;
    while i < t::DAILY_RANKED_ITEMS.len() {
        assert!(matches!(t::DAILY_RANKED_ITEMS[i], 4807 | 4808));
        i += 1;
    }
    let mut b = 0;
    while b <= t::DAILY_BAND_STARTS.len() {
        assert!(
            t::DAILY_REWARD_COINS[b] > 0
                && t::DAILY_REWARD_FUEL[b] > 0
                && t::DAILY_REWARD_IRON[b] > 0
                && t::DAILY_MATERIAL_AMOUNTS[b] > 0
        );
        if b > 0 {
            let previous = if b == 1 {
                0
            } else {
                t::DAILY_BAND_STARTS[b - 2]
            };
            assert!(t::DAILY_BAND_STARTS[b - 1] > previous);
        }
        let highest = if b == t::DAILY_BAND_STARTS.len() {
            i64::MAX
        } else {
            t::DAILY_BAND_STARTS[b] - 1
        };
        let mut group = 0;
        while group < GROUPS.len() {
            let mut j = 0;
            let mut guaranteed = 0;
            while j < GROUPS[group].len() {
                let goal = GROUPS[group][j];
                if goal.available(t::DAILY_MIN_LEVEL) && !matches!(goal, Higher) {
                    guaranteed += 1;
                }
                if highest >= t::DAILY_MIN_LEVEL
                    && (goal.available(highest) || matches!(goal, Higher))
                {
                    assert!(goal.amount(b) > 0);
                }
                if group == 1 {
                    assert!(!goal.types().is_empty());
                }
                j += 1;
            }
            assert!(guaranteed >= 2);
            group += 1;
        }
        b += 1;
    }
};

impl Goal {
    const fn available(self, level: i64) -> bool {
        let minimum = match self {
            Stars => t::DAILY_BATTLE_LEVELS[0],
            Wins => t::DAILY_BATTLE_LEVELS[1],
            Raids => t::DAILY_BATTLE_LEVELS[2],
            Fuel => t::DAILY_BATTLE_LEVELS[3],
            Iron => t::DAILY_BATTLE_LEVELS[4],
            Perfect => t::DAILY_BATTLE_LEVELS[5],
            Hq => t::DAILY_DESTROY_LEVELS[0],
            Factory => t::DAILY_DESTROY_LEVELS[1],
            Academy => t::DAILY_DESTROY_LEVELS[2],
            Wells => t::DAILY_DESTROY_LEVELS[3],
            Mines => t::DAILY_DESTROY_LEVELS[4],
            Guns => t::DAILY_DESTROY_LEVELS[5],
            Cannons => t::DAILY_DESTROY_LEVELS[6],
            Tank => t::DAILY_DESTROY_LEVELS[7],
            Hyena => t::DAILY_DESTROY_LEVELS[8],
            Sniper => t::DAILY_DESTROY_LEVELS[9],
            Scout => t::DAILY_DESTROY_LEVELS[10],
            Trooper => t::DAILY_DESTROY_LEVELS[11],
            Foot => t::DAILY_CHALLENGE_LEVELS[0],
            Safe => t::DAILY_CHALLENGE_LEVELS[1],
            Quick => t::DAILY_CHALLENGE_LEVELS[2],
            Small => t::DAILY_CHALLENGE_LEVELS[3],
            Higher => t::DAILY_CHALLENGE_LEVELS[4],
        };
        level >= minimum && (!matches!(self, Higher) || level < t::DAILY_HIGHER_MAX_EXCLUSIVE)
    }

    const fn amount(self, band: usize) -> i64 {
        match self {
            Stars => t::DAILY_STARS[band],
            Wins => t::DAILY_WINS[band],
            Raids => t::DAILY_RAIDS[band],
            Fuel => t::DAILY_FUEL[band],
            Iron => t::DAILY_IRON[band],
            Perfect => t::DAILY_PERFECT[band],
            Hq => t::DAILY_HQ[band],
            Factory => t::DAILY_FACTORY[band],
            Academy => t::DAILY_ACADEMY[band],
            Wells => t::DAILY_WELLS[band],
            Mines => t::DAILY_MINES[band],
            Guns => t::DAILY_GUNS[band],
            Cannons => t::DAILY_CANNONS[band],
            Tank => t::DAILY_TANK[band],
            Hyena => t::DAILY_HYENA[band],
            Sniper => t::DAILY_SNIPER[band],
            Scout => t::DAILY_SCOUT[band],
            Trooper => t::DAILY_TROOPER[band],
            Foot => t::DAILY_FOOT[band],
            Safe => t::DAILY_SAFE[band],
            Quick => t::DAILY_QUICK[band],
            Small => t::DAILY_SMALL[band],
            Higher => t::DAILY_HIGHER[band],
        }
    }

    const fn types(self) -> &'static [u32] {
        match self {
            Hq => &t::DAILY_HQ_TYPES,
            Factory => &t::DAILY_FACTORY_TYPES,
            Academy => &t::DAILY_ACADEMY_TYPES,
            Wells => &t::DAILY_WELLS_TYPES,
            Mines => &t::DAILY_MINES_TYPES,
            Guns => &t::DAILY_GUNS_TYPES,
            Cannons => &t::DAILY_CANNONS_TYPES,
            Tank => &t::DAILY_TANK_TYPES,
            Hyena => &t::DAILY_HYENA_TYPES,
            Sniper => &t::DAILY_SNIPER_TYPES,
            Scout => &t::DAILY_SCOUT_TYPES,
            Trooper => &t::DAILY_TROOPER_TYPES,
            _ => &[],
        }
    }

    fn task_types(self, conditions: &Conditions) -> &[u32] {
        if self.types().is_empty() {
            return &[];
        }
        if !conditions.destroy_types.is_empty() {
            return &conditions.destroy_types;
        }
        // Only legacy tasks have no embedded type list. Their original targets
        // stay valid even if the live catalog changes before the first login.
        match self {
            Hq => &[1000],
            Factory => &[1006],
            Academy => &[1019],
            Wells => &[1007],
            Mines => &[1010],
            Guns => &[1021, 1036],
            Cannons => &[1022],
            Tank => &[2011],
            Hyena => &[2009],
            Sniper => &[2017],
            Scout => &[2005, 2029],
            Trooper => &[2001, 2028],
            _ => &[],
        }
    }

    fn gain(self, b: &Battle, conditions: &Conditions) -> i64 {
        match self {
            Stars => b.stars.clamp(0, 3),
            Wins => i64::from(b.win),
            Raids => 1,
            Fuel => b.fuel.max(0),
            Iron => b.iron.max(0),
            Perfect => i64::from(b.stars == 3),
            Foot => i64::from(b.win && !b.vehicles),
            Safe => i64::from(b.win && b.losses == 0),
            Quick => i64::from(b.win && b.turns <= conditions.quick_turns),
            Small => i64::from(b.win && b.squads <= conditions.small_squads),
            Higher => i64::from(b.win && b.higher),
            _ => b
                .destroyed
                .iter()
                .filter(|id| self.task_types(conditions).contains(id))
                .count() as i64,
        }
    }

    fn exercise(self, value: i64, english: bool, conditions: &Conditions) -> Exercise {
        let form = |one, few, many| match (value % 100, value % 10) {
            (11..=14, _) => many,
            (_, 1) => one,
            (_, 2..=4) => few,
            _ => many,
        };
        let english_form = |one, plural| if value == 1 { one } else { plural };
        let (key, ru, en) = match self {
            Stars => (
                "star",
                form(
                    msg!(daily.earn_stars_one, ru),
                    msg!(daily.earn_stars_few, ru),
                    msg!(daily.earn_stars_many, ru),
                ),
                english_form(
                    msg!(daily.earn_stars_one, en),
                    msg!(daily.earn_stars_many, en),
                ),
            ),
            Wins => (
                "golden",
                form(
                    msg!(daily.win_battles_one, ru),
                    msg!(daily.win_battles_few, ru),
                    msg!(daily.win_battles_many, ru),
                ),
                english_form(
                    msg!(daily.win_battles_one, en),
                    msg!(daily.win_battles_many, en),
                ),
            ),
            Raids => (
                "badge",
                form(
                    msg!(daily.complete_battles_one, ru),
                    msg!(daily.complete_battles_few, ru),
                    msg!(daily.complete_battles_many, ru),
                ),
                english_form(
                    msg!(daily.complete_battles_one, en),
                    msg!(daily.complete_battles_many, en),
                ),
            ),
            Fuel => ("fuel", msg!(daily.loot_oil, ru), msg!(daily.loot_oil, en)),
            Iron => ("iron", msg!(daily.loot_iron, ru), msg!(daily.loot_iron, en)),
            Perfect => (
                "star",
                msg!(daily.earn_3_stars_in_one_battle, ru),
                msg!(daily.earn_3_stars_in_one_battle, en),
            ),
            Hq => (
                "headquarters",
                form(
                    msg!(daily.destroy_enemy_hqs_one, ru),
                    msg!(daily.destroy_enemy_hqs_few, ru),
                    msg!(daily.destroy_enemy_hqs_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_enemy_hqs_one, en),
                    msg!(daily.destroy_enemy_hqs_many, en),
                ),
            ),
            Factory => (
                "minition_factory",
                form(
                    msg!(daily.destroy_factories_one, ru),
                    msg!(daily.destroy_factories_few, ru),
                    msg!(daily.destroy_factories_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_factories_one, en),
                    msg!(daily.destroy_factories_many, en),
                ),
            ),
            Academy => (
                "academy",
                form(
                    msg!(daily.destroy_academies_one, ru),
                    msg!(daily.destroy_academies_few, ru),
                    msg!(daily.destroy_academies_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_academies_one, en),
                    msg!(daily.destroy_academies_many, en),
                ),
            ),
            Wells => (
                "oil_derricksL1",
                form(
                    msg!(daily.destroy_oil_derricks_one, ru),
                    msg!(daily.destroy_oil_derricks_few, ru),
                    msg!(daily.destroy_oil_derricks_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_oil_derricks_one, en),
                    msg!(daily.destroy_oil_derricks_many, en),
                ),
            ),
            Mines => (
                "mineL1",
                form(
                    msg!(daily.destroy_mines_one, ru),
                    msg!(daily.destroy_mines_few, ru),
                    msg!(daily.destroy_mines_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_mines_one, en),
                    msg!(daily.destroy_mines_many, en),
                ),
            ),
            Guns => (
                "minigun_turret",
                form(
                    msg!(daily.destroy_machine_guns_one, ru),
                    msg!(daily.destroy_machine_guns_few, ru),
                    msg!(daily.destroy_machine_guns_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_machine_guns_one, en),
                    msg!(daily.destroy_machine_guns_many, en),
                ),
            ),
            Cannons => (
                "cannon_turret",
                form(
                    msg!(daily.destroy_cannons_one, ru),
                    msg!(daily.destroy_cannons_few, ru),
                    msg!(daily.destroy_cannons_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_cannons_one, en),
                    msg!(daily.destroy_cannons_many, en),
                ),
            ),
            Tank => (
                "tank",
                form(
                    msg!(daily.destroy_st_105_tanks_one, ru),
                    msg!(daily.destroy_st_105_tanks_few, ru),
                    msg!(daily.destroy_st_105_tanks_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_st_105_tanks_one, en),
                    msg!(daily.destroy_st_105_tanks_many, en),
                ),
            ),
            Hyena => (
                "bmp",
                msg!(daily.destroy_hyena_ifvs, ru),
                english_form(
                    msg!(daily.destroy_hyena_ifvs_one, en),
                    msg!(daily.destroy_hyena_ifvs, en),
                ),
            ),
            Sniper => (
                "sniperL1",
                form(
                    msg!(daily.destroy_snipers_one, ru),
                    msg!(daily.destroy_snipers_few, ru),
                    msg!(daily.destroy_snipers_few, ru),
                ),
                english_form(
                    msg!(daily.destroy_snipers_one, en),
                    msg!(daily.destroy_snipers_few, en),
                ),
            ),
            Scout => (
                "scoutL1",
                form(
                    msg!(daily.destroy_recon_scout_squads_one, ru),
                    msg!(daily.destroy_recon_scout_squads_few, ru),
                    msg!(daily.destroy_recon_scout_squads_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_recon_scout_squads_one, en),
                    msg!(daily.destroy_recon_scout_squads_many, en),
                ),
            ),
            Trooper => (
                "trooperL1",
                form(
                    msg!(daily.destroy_assault_squads_one, ru),
                    msg!(daily.destroy_assault_squads_few, ru),
                    msg!(daily.destroy_assault_squads_many, ru),
                ),
                english_form(
                    msg!(daily.destroy_assault_squads_one, en),
                    msg!(daily.destroy_assault_squads_many, en),
                ),
            ),
            Foot => (
                "trooperL1",
                msg!(daily.win_without_vehicles, ru),
                msg!(daily.win_without_vehicles, en),
            ),
            Safe => (
                "vest",
                msg!(daily.win_without_losses, ru),
                msg!(daily.win_without_losses, en),
            ),
            Quick => (
                "clock",
                msg!(daily.win_in_turns_or_fewer, ru),
                msg!(daily.win_in_turns_or_fewer, en),
            ),
            Small => (
                "badge",
                msg!(daily.win_with_at_most_squads_deployed, ru),
                msg!(daily.win_with_at_most_squads_deployed, en),
            ),
            Higher => (
                "golden",
                msg!(daily.defeat_a_higher_level_opponent, ru),
                msg!(daily.defeat_a_higher_level_opponent, en),
            ),
        };
        let item_id = if self == Foot {
            2001
        } else {
            self.task_types(conditions).first().copied().unwrap_or(0)
        };
        // The quick and small goals describe the condition per win.
        let quantity = match self {
            Quick => conditions.quick_turns,
            Small => conditions.small_squads,
            _ => value,
        };
        Exercise {
            kind: "daily".into(),
            value,
            item_id,
            recipes: None,
            text: (if english { en } else { ru }).replace('#', &quantity.to_string()),
            icon: if item_id == 0 {
                key.into()
            } else {
                format!("bc_gui_011_custom_quest_icon_{key}")
            },
            hint: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub day: i64,
    pub unread: bool,
    pub counts: [i64; 3],
    goals: [Goal; 3],
    #[serde(default)]
    conditions: Conditions,
    targets: [i64; 3],
    awards: Vec<Award>,
}
impl Task {
    pub fn complete(&self) -> [bool; 3] {
        std::array::from_fn(|i| self.counts[i] >= self.targets[i])
    }
    pub fn ready(&self) -> bool {
        ready(self.counts, self.targets, self.conditions.required)
    }
    #[cfg(feature = "ui")]
    pub(crate) fn instruction(&self, english: bool) -> &'static str {
        match (self.conditions.required, english) {
            (1, true) => msg!(daily.complete_any_1_of_3_objectives, en),
            (1, false) => msg!(daily.complete_any_1_of_3_objectives, ru),
            (3, true) => msg!(daily.complete_all_3_objectives, en),
            (3, false) => msg!(daily.complete_all_3_objectives, ru),
            (_, true) => msg!(daily.complete_any_2_of_3_objectives, en),
            (_, false) => msg!(daily.complete_any_2_of_3_objectives, ru),
        }
    }
    pub fn quest(&self, english: bool) -> Quest {
        Quest {
            id: u32::MAX,
            level: t::DAILY_MIN_LEVEL,
            name: if english {
                msg!(daily.combat_mission, en)
            } else {
                msg!(daily.combat_mission, ru)
            }
            .into(),
            parents: vec![],
            exercises: self
                .goals
                .iter()
                .zip(self.targets)
                .map(|(g, n)| g.exercise(n, english, &self.conditions))
                .collect(),
            awards: self.awards.clone(),
            test_mode: 0,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    last_day: Option<i64>,
    last_battle: i64,
    previous: Option<[Goal; 3]>,
    queue: Vec<Task>,
}
impl Journal {
    fn load(state: &State) -> Result<Self, String> {
        match state.systems.as_ref().and_then(|s| s.preferences.get(KEY)) {
            None => Ok(Self::default()),
            Some(v) => Self::deserialize(v).map_err(|e| e.to_string()),
        }
    }
    fn save(self, state: &mut State) {
        state
            .systems
            .as_mut()
            .expect("daily quests require systems")
            .preferences
            .insert(KEY.into(), serde_json::json!(self));
    }
    fn issue(&mut self, issued: i64, level: i64, ranked: bool, seed: u64) {
        // SplitMix64 produces an independent sequence per player and day.
        let mut cursor = seed.wrapping_add((issued as u64).wrapping_mul(0xd1342543de82ef95));
        let mut pick = |limit: usize| {
            cursor = cursor.wrapping_add(0x9e3779b97f4a7c15);
            let mut x = cursor;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
            ((x ^ (x >> 31)) % limit as u64) as usize
        };
        let band = band(level);
        let goals = std::array::from_fn(|i| {
            let options: Vec<_> = GROUPS[i]
                .iter()
                .copied()
                .filter(|&g| g.available(level) && self.previous.is_none_or(|p| p[i] != g))
                .collect();
            options[pick(options.len())]
        });
        let (resource, quantities) = [
            ("playMoney", t::DAILY_REWARD_COINS),
            ("fuel", t::DAILY_REWARD_FUEL),
            ("iron", t::DAILY_REWARD_IRON),
        ][pick(3)];
        let award = |kind: &str, item_id, count: i64| Award {
            kind: kind.into(),
            item_id,
            count: count.to_string(),
        };
        let mut awards = vec![
            award(resource, 0, quantities[band]),
            award(
                "item",
                t::DAILY_MATERIAL_ITEMS[pick(t::DAILY_MATERIAL_ITEMS.len())],
                t::DAILY_MATERIAL_AMOUNTS[band],
            ),
        ];
        if ranked {
            awards.push(award(
                "item",
                t::DAILY_RANKED_ITEMS[pick(t::DAILY_RANKED_ITEMS.len())],
                t::DAILY_RANKED_AMOUNT,
            ));
        }
        if pick(t::DAILY_CASH_ONE_IN) == 0 {
            awards.push(award("realMoney", 0, t::DAILY_CASH_AMOUNT));
        }
        self.previous = Some(goals);
        self.queue.push(Task {
            day: issued,
            unread: true,
            counts: [0; 3],
            goals,
            conditions: Conditions::new(goals[1]),
            targets: goals.map(|g| g.amount(band)),
            awards,
        });
    }
}

fn entry(state: &State) -> Option<&serde_json::Value> {
    state
        .systems
        .as_ref()?
        .preferences
        .get(KEY)?
        .get("queue")?
        .get(0)
}

pub(crate) fn active_day(state: &State) -> Option<i64> {
    entry(state)?.get("day")?.as_i64()
}

// Opening the window is tracked independently of the visible "new" marker.
// Only read the counters here, without allocating goal or reward strings.
pub(crate) fn show_new(state: &State) -> bool {
    let Some(task) = entry(state) else {
        return false;
    };
    if task.get("unread").and_then(|v| v.as_bool()) != Some(true) {
        return false;
    }
    let counters = |key: &str| <[i64; 3]>::deserialize(task.get(key)?).ok();
    let required = task
        .get("conditions")
        .and_then(|c| c.get("required")?.as_u64())
        .unwrap_or(2) as usize;
    matches!((counters("counts"), counters("targets")), (Some(counts), Some(targets)) if !ready(counts, targets,required))
}

fn ready(counts: [i64; 3], targets: [i64; 3], required: usize) -> bool {
    counts
        .into_iter()
        .zip(targets)
        .filter(|(c, t)| c >= t)
        .count()
        >= required
}

pub fn current(state: &State) -> Option<Task> {
    Task::deserialize(entry(state)?).ok()
}

/// Nominal Moscow days of the active mission and any banked mission.
/// A catch-up mission can become available later than its nominal day.
pub fn mission_days(state: &State) -> Vec<i64> {
    state
        .systems
        .as_ref()
        .and_then(|s| s.preferences.get(KEY)?.get("queue")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(|task| task.get("day")?.as_i64())
        .collect()
}

pub fn due(state: &State, now: i64) -> bool {
    state
        .systems
        .as_ref()
        .and_then(|s| s.preferences.get(KEY))
        .and_then(|v| v.get("last_day")?.as_i64())
        .is_none_or(|last| last < day(now))
}

pub(super) fn credit_awards(
    state: &mut State,
    scene: &Scene,
    awards: &[Award],
    now: i64,
) -> Result<BTreeMap<String, i64>, String> {
    let mut gains = BTreeMap::new();
    for a in awards {
        state.award(a, scene, now, &mut gains)?;
    }
    Ok(gains)
}

fn credit(
    state: &mut State,
    scene: &Scene,
    task: &Task,
    now: i64,
) -> Result<BTreeMap<String, i64>, String> {
    let gains = credit_awards(state, scene, &task.awards, now)?;
    state
        .systems
        .as_mut()
        .ok_or("Missing preferences")?
        .achievement("complete_quests", 1, false);
    state.sync_preferences();
    Ok(gains)
}

/// Called under the profile lock. The server persists one revision for its
/// transaction, including any auto-credited reward from an older quest.
pub fn roll(
    state: &mut State,
    scene: &Scene,
    now: i64,
    ranked: bool,
    seed: u64,
) -> Result<bool, String> {
    let level = state.resources.get("level").copied().unwrap_or_default();
    if level < t::DAILY_MIN_LEVEL || state.systems.is_none() || !due(state, now) {
        return Ok(false);
    }
    let mut journal = Journal::load(state)?;
    let today = day(now);
    if journal.queue.first().is_some_and(Task::ready) {
        let mut next = state.clone();
        credit(&mut next, scene, &journal.queue.remove(0), now)?;
        *state = next;
    }
    let elapsed = journal.last_day.map_or(1, |d| today.saturating_sub(d));
    let count = elapsed.min(t::DAILY_QUEUE_LIMIT.saturating_sub(journal.queue.len() as i64));
    for ago in (0..count).rev() {
        journal.issue(today - ago, level, ranked, seed);
    }
    journal.last_day = Some(today);
    journal.save(state);
    Ok(true)
}

/// Called exactly at settlement, after checking the raid was actually fought.
/// A player can have just one active raid, so settled raid IDs increase.
pub fn record(state: &mut State, battle: &Battle) -> bool {
    state
        .systems
        .as_mut()
        .and_then(|s| s.preferences.get_mut(KEY))
        .is_some_and(|entry| record_progress(entry, battle))
}

// Keep progress separate from credit(): the server has already validated
// the terminal battle, and only this preference may change on a normal raid.
fn record_progress(entry: &mut serde_json::Value, battle: &Battle) -> bool {
    let Ok(mut journal) = Journal::deserialize(&*entry) else {
        return false;
    };
    if battle.id <= journal.last_battle {
        return false;
    }
    let Some(task) = journal.queue.first_mut() else {
        return false;
    };
    if task.ready() {
        return false;
    }
    journal.last_battle = battle.id;
    for (i, goal) in task.goals.iter().enumerate() {
        task.counts[i] = task.counts[i]
            .saturating_add(goal.gain(battle, &task.conditions))
            .min(task.targets[i]);
    }
    // Progress is independent of the first explicit visit to the dialog.
    *entry = serde_json::json!(journal);
    true
}

pub fn read(state: &State, issued: i64) -> Result<(State, String), String> {
    let mut journal = Journal::load(state)?;
    let task = journal
        .queue
        .first_mut()
        .filter(|t| t.day == issued && t.unread)
        .ok_or(msg!(daily.combat_mission_already_opened_or_changed; state.language_id()))?;
    task.unread = false;
    let mut next = state.clone();
    journal.save(&mut next);
    next.building_receipt(
        state.last_action_time,
        &format!("daily:{issued}"),
        0,
        EventKind::DailyRead,
        BTreeMap::new(),
        vec![],
    )?;
    Ok((next, String::new()))
}

pub fn claim(
    state: &State,
    scene: &Scene,
    issued: i64,
    wall: i64,
) -> Result<(State, String), String> {
    let mut journal = Journal::load(state)?;
    if !journal
        .queue
        .first()
        .is_some_and(|t| t.day == issued && t.ready())
    {
        return Err(msg!(daily.reward_unavailable; state.language_id()).into());
    }
    let now = state.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
    if now < state.last_action_time {
        return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
    }
    let mut next = state.clone();
    let gains = credit(&mut next, scene, &journal.queue.remove(0), now)?;
    journal.save(&mut next);
    next.building_receipt(
        now,
        &format!("daily:{issued}"),
        0,
        EventKind::DailyClaim,
        gains,
        vec![],
    )?;
    next.validate(scene)?;
    Ok((next, String::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn schedule_and_eligibility_follow_design() {
        assert_eq!(day(21 * 3600 - 1), 0);
        assert_eq!(day(21 * 3600), 1);
        assert_eq!(Iron.amount(4), 320);
        assert_eq!(Iron.amount(0), 48);
        assert_eq!(GROUPS.iter().map(|g| g.len()).sum::<usize>(), 23);
        let mut bonuses = [0; 2];
        for level in 5..=40 {
            let mut j = Journal::default();
            for date in 1..=64 {
                let previous = j.previous;
                let ranked = date % 2 == 0;
                // Vary accounts too. Repeating the same seed across levels
                // repeats the same reward rolls for each of the 64 dates.
                j.issue(date, level, ranked, 77 + level as u64);
                let task = j.queue.pop().unwrap();
                for (i, g) in task.goals.iter().enumerate() {
                    assert!(GROUPS[i].contains(g) && g.available(level));
                    assert!(previous.is_none_or(|p| p[i] != *g));
                    assert!(task.targets[i] > 0);
                }
                assert_eq!(
                    task.awards.iter().any(|a| matches!(a.item_id, 4807 | 4808)),
                    ranked
                );
                for a in &task.awards {
                    if a.kind == "realMoney" {
                        bonuses[usize::from(ranked)] += 1;
                        assert_eq!(a.count, "5");
                    }
                }
                for english in [false, true] {
                    let quest = task.quest(english);
                    assert!(
                        quest
                            .exercises
                            .iter()
                            .all(|e| !e.icon.is_empty() && !e.text.contains('#'))
                    );
                }
            }
        }
        assert!(bonuses.into_iter().all(|n| (30..90).contains(&n)));
    }

    #[test]
    fn objective_counts_follow_each_language() {
        let text =
            |goal: Goal, value, english| goal.exercise(value, english, &Conditions::new(goal)).text;
        for (n, ending) in [(1, "звезду"), (2, "звезды"), (11, "звёзд"), (21, "звезду")]
        {
            assert_eq!(text(Stars, n, false), format!("Заработай {n} {ending}"));
        }
        assert_eq!(text(Stars, 1, true), "Earn 1 star");
        assert_eq!(text(Stars, 21, true), "Earn 21 stars");
        assert_eq!(text(Academy, 1, true), "Destroy 1 academy");
        assert_eq!(text(Academy, 2, true), "Destroy 2 academies");
        assert_eq!(text(Hyena, 1, true), "Destroy 1 Hyena IFV");
        assert_eq!(text(Sniper, 1, true), "Destroy 1 sniper");
    }

    #[test]
    fn targets_match_game_types_and_win_conditions() {
        let raid = Battle {
            destroyed: vec![
                2007, 2009, 2011, 2015, 1000, 1005, 1021, 1036, 1022, 2005, 2029, 2017, 2001, 2028,
            ],
            squads: 10,
            turns: 30,
            higher: true,
            ..Default::default()
        };
        assert_eq!(
            [Tank, Hyena, Hq, Guns, Cannons, Scout, Sniper, Trooper]
                .map(|g| g.gain(&raid, &Conditions::new(g))),
            [1, 1, 1, 2, 1, 2, 1, 2]
        );
        assert!(
            GROUPS[2]
                .iter()
                .all(|g| g.gain(&raid, &Conditions::new(*g)) == 0)
        );
        let win = Battle { win: true, ..raid };
        assert!(
            GROUPS[2]
                .iter()
                .all(|g| g.gain(&win, &Conditions::new(*g)) == 1)
        );
        let armored = Battle {
            vehicles: true,
            squads: 11,
            turns: 31,
            losses: 1,
            higher: false,
            ..win
        };
        assert!(
            GROUPS[2]
                .iter()
                .all(|g| g.gain(&armored, &Conditions::new(*g)) == 0)
        );
        for (goal, ru, en) in [
            (Quick, "30 ходов", "30 turns"),
            (Small, "10 отрядов", "10 squads"),
        ] {
            assert_eq!(goal.amount(0), 1);
            assert!(
                goal.exercise(1, false, &Conditions::new(goal))
                    .text
                    .contains(ru)
            );
            assert!(
                goal.exercise(1, true, &Conditions::new(goal))
                    .text
                    .contains(en)
            );
        }
    }

    #[test]
    fn issued_task_retains_conditions_and_display_after_reloading() {
        let mut journal = Journal::default();
        journal.issue(1, 15, false, 1);
        let mut task = journal.queue.pop().unwrap();
        task.goals = [Wins, Hq, Quick];
        task.targets = [5, 1, 1];
        task.conditions = Conditions {
            required: 1,
            quick_turns: 17,
            small_squads: 3,
            destroy_types: vec![1010],
        };
        let mut payload = serde_json::to_value(&task).unwrap();
        let task = Task::deserialize(&payload).unwrap();
        let quest = task.quest(false);
        assert!(quest.exercises[0].text.contains("5 побед"));
        assert!(quest.exercises[2].text.contains("17 ходов"));
        let battle = Battle {
            win: true,
            turns: 18,
            destroyed: vec![1010],
            ..Default::default()
        };
        assert_eq!(Quick.gain(&battle, &task.conditions), 0);
        assert_eq!(Hq.gain(&battle, &task.conditions), 1);
        assert!(ready([0, 1, 0], task.targets, task.conditions.required));
        payload.as_object_mut().unwrap().remove("conditions");
        let legacy = Task::deserialize(&payload).unwrap();
        assert_eq!(Quick.gain(&battle, &legacy.conditions), 1);
        assert_eq!(Hq.gain(&battle, &legacy.conditions), 0);
    }

    #[test]
    fn playing_and_finishing_without_opening_keeps_the_first_visit_available() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let mut state = State::seed(&scene, "daily".into()).unwrap();
        let now = 1_780_000_000;
        state.resources.insert("level".into(), 5);
        roll(&mut state, &scene, now, false, 1).unwrap();
        let mut journal = Journal::load(&state).unwrap();
        let task = &mut journal.queue[0];
        task.goals = [Wins, Hq, Foot];
        task.conditions = Conditions::new(Hq);
        task.targets = [2, 2, 1];
        journal.save(&mut state);
        for id in 1..=2 {
            assert!(record(
                &mut state,
                &Battle {
                    id,
                    win: true,
                    ..Default::default()
                }
            ));
            let task = current(&state).unwrap();
            assert_eq!(task.ready(), id == 2);
            assert!(task.unread);
            assert_eq!(show_new(&state), !task.ready());
            let (opened, _) = read(&state, task.day).unwrap();
            assert!(!show_new(&opened));
            assert!(!current(&opened).unwrap().unread);
            assert!(read(&opened, task.day).is_err());
        }
    }

    #[test]
    fn terminal_progress_only_changes_the_journal_and_midnight_pays_once() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let mut state = State::seed(&scene, "daily".into()).unwrap();
        let midnight = (day(1_780_000_000) + 1) * 86400 - 3 * 3600;
        let issued = day(midnight - 1);
        state.resources.insert("level".into(), 5);
        let definition = scene
            .achievements
            .as_ref()
            .unwrap()
            .definitions
            .iter()
            .find(|d| d.key == "complete_quests")
            .unwrap();
        let threshold = definition.tiers[0].need;
        state
            .systems
            .as_mut()
            .unwrap()
            .achievement(&definition.key, threshold - 1, true);
        roll(&mut state, &scene, midnight - 1, true, 5).unwrap();
        let mut journal = Journal::load(&state).unwrap();
        journal.queue[0].goals = [Wins, Hq, Foot];
        journal.queue[0].conditions = Conditions::new(Hq);
        journal.queue[0].targets = [1, 2, 1];
        journal.save(&mut state);
        let battle = Battle {
            id: 8,
            win: true,
            squads: 1,
            ..Default::default()
        };
        let mut completed = state.clone();
        assert!(record(&mut completed, &battle));
        assert!(!record(&mut completed, &battle));
        Journal::load(&completed).unwrap().save(&mut state);
        assert_eq!(
            serde_json::to_value(state).unwrap(),
            serde_json::to_value(&completed).unwrap()
        );

        let claim_paid = |s: &State| {
            crate::online::Operation::ClaimDaily(issued).apply_server_observed(
                s,
                &scene,
                (midnight - 1) * 1000,
                || Ok(0),
                |_| {},
            )
        };
        // A header check alone wouldn't detect tampered entity identities.
        let mut broken = completed.clone();
        broken.entities.get_mut(&scene.entities[0].uid).unwrap()["uid"] = "bad-id".into();
        broken.validate_header(&scene).unwrap();
        assert!(claim_paid(&broken).is_err());
        let (paid, _) = claim_paid(&completed).unwrap().unwrap();
        assert!(claim_paid(&paid).is_err());
        let progress = |s: &State| s.achievement_progress(definition);
        assert_eq!(progress(&completed).count, threshold - 1);
        assert!(!progress(&completed).ready);
        assert_eq!(progress(&paid).count, threshold);
        assert!(progress(&paid).ready);
        assert!(roll(&mut completed, &scene, midnight, true, 5).unwrap());
        assert_eq!(progress(&completed), progress(&paid));
        assert_eq!(completed.resources, paid.resources);
        assert_eq!(completed.inventory, paid.inventory);
        assert!(claim_paid(&completed).is_err());
        assert!(!record(&mut completed, &battle));
        assert!(!roll(&mut completed, &scene, midnight, true, 5).unwrap());
        assert_eq!(progress(&completed).count, threshold);
    }

    #[test]
    fn banking_duplicate_raid_and_atomic_payout() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let mut state = State::seed(&scene, "daily".into()).unwrap();
        let now = 1_780_000_000;
        state.resources.insert("level".into(), 4);
        assert!(!roll(&mut state, &scene, now, false, 1).unwrap());
        state.resources.insert("level".into(), 30);
        assert!(roll(&mut state, &scene, now, true, 1).unwrap());
        assert!(!roll(&mut state, &scene, now, false, 2).unwrap());
        let today = day(now);
        assert!(current(&state).unwrap().unread);
        let (mut state, _) = read(&state, today).unwrap();
        assert!(!current(&state).unwrap().unread);
        let mut j = Journal::load(&state).unwrap();
        let task = &mut j.queue[0];
        task.goals = [Stars, Hq, Foot];
        task.conditions = Conditions::new(Hq);
        task.targets = [5, 2, 1];
        let item = task.awards[1].item_id.to_string();
        state.inventory.remove(&item);
        j.save(&mut state);
        let mut raid = Battle {
            id: 17,
            win: true,
            stars: 3,
            vehicles: true,
            destroyed: vec![1000],
            ..Default::default()
        };
        assert!(record(&mut state, &raid));
        assert!(!record(&mut state, &raid));
        assert!(claim(&state, &scene, today, now).is_err());
        assert!(roll(&mut state, &scene, now + 3 * 86400, false, 2).unwrap());
        assert!(roll(&mut state, &scene, now + 8 * 86400, false, 3).unwrap());
        assert_eq!(Journal::load(&state).unwrap().queue.len(), 2);
        assert_eq!(current(&state).unwrap().counts, [3, 1, 0]);
        raid.id += 1;
        assert!(record(&mut state, &raid));
        assert_eq!(current(&state).unwrap().complete(), [true, true, false]);
        let (mut paid, _) = claim(&state, &scene, today, now + 8 * 86400).unwrap();
        assert_eq!(paid.inventory[&item], 3);
        assert!(!record(&mut paid, &raid));
        assert!(claim(&paid, &scene, today, now + 8 * 86400).is_err());
        assert!(roll(&mut state, &scene, now + 9 * 86400, false, 4).unwrap());
        assert_eq!(paid.resources, state.resources);
        assert_eq!(paid.inventory, state.inventory);
        assert_eq!(current(&state).unwrap().day, today + 3);
        assert!(!roll(&mut state, &scene, now + 9 * 86400, false, 5).unwrap());
    }
}
