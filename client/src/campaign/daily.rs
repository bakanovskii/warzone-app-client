//! Two banked PvP quests, each with three parallel goals. Only the server
//! supplies the clock, seed, league and settled raid statistics.
use crate::production::EventKind;
use crate::{
    Scene,
    production::State,
    systems::{Award, Exercise, Quest},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const KEY: &str = "__daily_pvp_v1";
const QUICK_TURNS: i64 = 30;
const SMALL_SQUADS: i64 = 10;

pub(super) const COINS: [i64; 5] = [600, 1200, 1800, 2400, 4800];

pub(super) fn band(level: i64) -> usize {
    [10, 15, 20, 30].partition_point(|&n| n <= level)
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

impl Goal {
    fn available(self, level: i64) -> bool {
        match self {
            Scout => level >= 6,
            Guns | Sniper | Foot => level >= 10,
            Factory | Hyena => level >= 15,
            Tank => level >= 21,
            Cannons => level >= 30,
            Higher => (10..40).contains(&level),
            _ => true,
        }
    }

    fn amount(self, band: usize) -> i64 {
        match self {
            Stars | Cannons | Hyena | Sniper => 5,
            Wins | Hq | Factory | Academy => 2,
            Raids | Tank => 3,
            Fuel => [200, 300, 450, 750, 1100][band],
            Iron => [48, 72, 120, 200, 320][band],
            Wells => [3, 4, 6, 9, 12][band],
            Mines => [2, 2, 3, 4, 4][band],
            Guns => [0, 6, 8, 12, 16][band],
            Scout => [8, 6, 5, 5, 5][band],
            Trooper => [14, 10, 8, 8, 8][band],
            _ => 1,
        }
    }

    fn types(self) -> &'static [u32] {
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

    fn gain(self, b: &Battle) -> i64 {
        match self {
            Stars => b.stars.clamp(0, 3),
            Wins => i64::from(b.win),
            Raids => 1,
            Fuel => b.fuel.max(0),
            Iron => b.iron.max(0),
            Perfect => i64::from(b.stars == 3),
            Foot => i64::from(b.win && !b.vehicles),
            Safe => i64::from(b.win && b.losses == 0),
            Quick => i64::from(b.win && b.turns <= QUICK_TURNS),
            Small => i64::from(b.win && b.squads <= SMALL_SQUADS),
            Higher => i64::from(b.win && b.higher),
            _ => b
                .destroyed
                .iter()
                .filter(|id| self.types().contains(id))
                .count() as i64,
        }
    }

    fn exercise(self, value: i64, english: bool) -> Exercise {
        let (key, ru, en) = match self {
            Stars => ("star", "Заработай 5 звёзд", "Earn 5 stars"),
            Wins => ("golden", "Одержи 2 победы", "Win 2 battles"),
            Raids => ("badge", "Заверши 3 боя", "Complete 3 battles"),
            Fuel => ("fuel", "Захвати # ед. нефти", "Loot # oil"),
            Iron => ("iron", "Захвати # ед. железа", "Loot # iron"),
            Perfect => (
                "star",
                "Заработай 3 звезды за один бой",
                "Earn 3 stars in one battle",
            ),
            Hq => (
                "headquarters",
                "Уничтожь 2 вражеских штаба",
                "Destroy 2 enemy HQs",
            ),
            Factory => (
                "minition_factory",
                "Уничтожь 2 завода",
                "Destroy 2 factories",
            ),
            Academy => ("academy", "Уничтожь 2 академии", "Destroy 2 academies"),
            Wells => (
                "oil_derricksL1",
                if value <= 4 {
                    "Уничтожь # нефтяные вышки"
                } else {
                    "Уничтожь # нефтяных вышек"
                },
                "Destroy # oil derricks",
            ),
            Mines => ("mineL1", "Уничтожь # шахты", "Destroy # mines"),
            Guns => (
                "minigun_turret",
                "Уничтожь # пулемётов",
                "Destroy # machine guns",
            ),
            Cannons => ("cannon_turret", "Уничтожь 5 орудий", "Destroy 5 cannons"),
            Tank => ("tank", "Уничтожь 3 танка СТ-105", "Destroy 3 ST-105 tanks"),
            Hyena => ("bmp", "Уничтожь 5 БМП «Гиена»", "Destroy 5 Hyena IFVs"),
            Sniper => ("sniperL1", "Уничтожь 5 снайперов", "Destroy 5 snipers"),
            Scout => (
                "scoutL1",
                "Уничтожь # отрядов разведчиц",
                "Destroy # recon scout squads",
            ),
            Trooper => (
                "trooperL1",
                "Уничтожь # отрядов штурмовиков",
                "Destroy # assault squads",
            ),
            Foot => ("trooperL1", "Победи без техники", "Win without vehicles"),
            Safe => ("vest", "Победи без потерь", "Win without losses"),
            Quick => (
                "clock",
                "Победи за # ходов или быстрее",
                "Win in # turns or fewer",
            ),
            Small => (
                "badge",
                "Победи, высадив не больше # отрядов",
                "Win with at most # squads deployed",
            ),
            Higher => (
                "golden",
                "Победи соперника выше уровнем",
                "Defeat a higher-level opponent",
            ),
        };
        let item_id = if self == Foot {
            2001
        } else {
            self.types().first().copied().unwrap_or(0)
        };
        // These two goals still require one win, including in banked tasks.
        let quantity = match self {
            Quick => QUICK_TURNS,
            Small => SMALL_SQUADS,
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
    targets: [i64; 3],
    awards: Vec<Award>,
}
impl Task {
    pub fn complete(&self) -> [bool; 3] {
        std::array::from_fn(|i| self.counts[i] >= self.targets[i])
    }
    pub fn ready(&self) -> bool {
        ready(self.counts, self.targets)
    }
    pub fn quest(&self, english: bool) -> Quest {
        Quest {
            id: u32::MAX,
            level: 5,
            name: if english {
                "Combat Mission"
            } else {
                "Боевое задание"
            }
            .into(),
            parents: vec![],
            exercises: self
                .goals
                .iter()
                .zip(self.targets)
                .map(|(g, n)| g.exercise(n, english))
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
            ("playMoney", COINS),
            ("fuel", [94, 188, 281, 375, 750]),
            ("iron", [11, 23, 34, 45, 90]),
        ][pick(3)];
        let award = |kind: &str, item_id, count: i64| Award {
            kind: kind.into(),
            item_id,
            count: count.to_string(),
        };
        let mut awards = vec![
            award(resource, 0, quantities[band]),
            award("item", [4801, 4804][pick(2)], [1, 1, 2, 2, 3][band]),
        ];
        if ranked {
            awards.push(award("item", [4807, 4808][pick(2)], 1));
        }
        if pick(20) == 0 {
            awards.push(award("realMoney", 0, 5));
        }
        self.previous = Some(goals);
        self.queue.push(Task {
            day: issued,
            unread: true,
            counts: [0; 3],
            goals,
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
    matches!((counters("counts"), counters("targets")), (Some(counts), Some(targets)) if !ready(counts, targets))
}

fn ready(counts: [i64; 3], targets: [i64; 3]) -> bool {
    counts
        .into_iter()
        .zip(targets)
        .filter(|(c, t)| c >= t)
        .count()
        >= 2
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
        // Original addSpecialItem creates absent keys with a single item.
        // Establish zero first to grant the full advertised material stack.
        if a.kind == "item" {
            state.inventory.entry(a.item_id.to_string()).or_default();
        }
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
    if level < 5 || state.systems.is_none() || !due(state, now) {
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
    let count = elapsed.min(2_i64.saturating_sub(journal.queue.len() as i64));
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
            .saturating_add(goal.gain(battle))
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
        .ok_or("Боевое задание уже открыто или изменилось")?;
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
        return Err("Награда недоступна".into());
    }
    let now = state.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
    if now < state.last_action_time {
        return Err("Часы переведены назад".into());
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
            [Tank, Hyena, Hq, Guns, Cannons, Scout, Sniper, Trooper].map(|g| g.gain(&raid)),
            [1, 1, 1, 2, 1, 2, 1, 2]
        );
        assert!(GROUPS[2].iter().all(|g| g.gain(&raid) == 0));
        let win = Battle { win: true, ..raid };
        assert!(GROUPS[2].iter().all(|g| g.gain(&win) == 1));
        let armored = Battle {
            vehicles: true,
            squads: 11,
            turns: 31,
            losses: 1,
            higher: false,
            ..win
        };
        assert!(GROUPS[2].iter().all(|g| g.gain(&armored) == 0));
        for (goal, ru, en) in [
            (Quick, "30 ходов", "30 turns"),
            (Small, "10 отрядов", "10 squads"),
        ] {
            assert_eq!(goal.amount(0), 1);
            assert!(goal.exercise(1, false).text.contains(ru));
            assert!(goal.exercise(1, true).text.contains(en));
        }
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
