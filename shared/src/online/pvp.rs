//! Original offline PvP arena rules. No matchmaking or payment service calls.
//! SceneBattle0x58585/0x58779, Model0xecf99, UserProfile0x30f9d/0x316c9.
mod terms;
use crate::{
    battle::Unit,
    tuning::{self, DESTRUCTION_PERCENT, GOLD_RESERVE_DIVISOR, MATCH_COINS, MATCH_LEVEL_STEP},
};
const _: () = {
    assert!(DESTRUCTION_PERCENT > 0 && DESTRUCTION_PERCENT <= 100);
    assert!(MATCH_COINS > 0 && MATCH_LEVEL_STEP > 0);
    assert!(GOLD_RESERVE_DIVISOR >= 3);
    assert!(tuning::HEADQUARTERS_LOOT_DIVISOR > 0);
    assert!(tuning::HIT_LOOT_PERCENT <= 100);
    assert!(tuning::BOOSTED_DROP_MULTIPLIER >= 1 && tuning::BOOSTED_DROP_MULTIPLIER <= 100);
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
pub const RESOURCES: [&str; 3] = ["playMoney", "fuel", "iron"];
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bonus {
    pub count: i32,
    pub probability: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LootConfig {
    pub weights: BTreeMap<u32, [f32; 3]>,
    pub bonuses: BTreeMap<u32, [Bonus; 3]>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    #[serde(rename = "iD")]
    pub id: i32,
    pub text: String,
    #[serde(default = "okay", rename = "btnText")]
    pub button: String,
    #[serde(default, rename = "actionID")]
    pub action: i32,
    #[serde(default, rename = "txtAction")]
    pub directive: String,
    #[serde(default, rename = "useArrow")]
    pub arrow: bool,
}
fn okay() -> String {
    "#OK".into()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Drop {
    pub kind: String,
    pub item_id: u32,
    pub count: i32,
    pub probability: u32,
}
impl Drop {
    pub fn boosted(&self) -> bool {
        self.eligible_for_boost(&tuning::BOOSTED_DROP_ITEMS, &tuning::BOOSTED_DROP_CHANCES)
    }
    pub(crate) fn eligible_for_boost(&self, items: &[u32], chances: &[u32]) -> bool {
        self.kind == "item" && items.contains(&self.item_id) && chances.contains(&self.probability)
    }
    pub fn awarded(&self, word: u32, current: bool) -> bool {
        self.roll(
            word,
            (current && self.boosted()).then_some(tuning::BOOSTED_DROP_MULTIPLIER),
        )
    }
    pub(crate) fn roll(&self, word: u32, factor: Option<u32>) -> bool {
        if let Some(factor) = factor {
            return word % 100 < self.probability
                || word % (100 * factor) < factor * self.probability;
        }
        word % 100 < self.probability
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub steps: Vec<Step>,
    pub loot: LootConfig,
    #[serde(default)]
    pub destroy: BTreeMap<u32, Vec<Drop>>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Loot {
    pub uid: String,
    pub contents: [i32; 3],
    pub stolen: [i32; 3],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TutorialTerms {
    pub resources: [i32; 3],
    pub honor: [i64; 4],
    pub loot_ppm: u32,
}

impl TutorialTerms {
    // Pre-catalog saves lack a tariff. Preserve their original balances and
    // exact floating-point rounding when reconstructing an unfinished raid.
    pub const ORIGINAL: Self = Self {
        resources: [3000, 100, 90],
        honor: [-100, 33, 67, 100],
        loot_ppm: 333_333,
    };
    pub const CURRENT: Self = Self {
        resources: tuning::TUTORIAL_RAID_RESOURCES,
        honor: [
            -tuning::TUTORIAL_RAID_HONOR_LOSS,
            tuning::TUTORIAL_RAID_HONOR_WINS[0],
            tuning::TUTORIAL_RAID_HONOR_WINS[1],
            tuning::TUTORIAL_RAID_HONOR_WINS[2],
        ],
        loot_ppm: tuning::TUTORIAL_RAID_LOOT_PPM,
    };
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Arena {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<std::sync::Arc<terms::Rules>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tutorial_terms: Option<TutorialTerms>,
    /// Absent in existing saves: retain their original 30% rule and checksum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destruction_percent: Option<u32>,
    /// Keep a raid's original gold allocation across updates.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) raid_loot_v2: bool,
    /// Capped raids started in 0.7.5 reserve a quarter for warehouses.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) warehouse_gold: bool,
    pub intro: usize,
    pub loot: Vec<Loot>,
    pub entropy: Vec<u32>,
    pub attackers: Vec<String>,
    pub messages: std::collections::VecDeque<String>,
    pub first_star_shown: bool,
    pub last_stars: u32,
    pub finish_hint_acknowledged: bool,
    pub headquarters_destroyed: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Score {
    pub total: usize,
    pub destroyed: usize,
    pub destruction_finished: usize,
    pub headquarters: bool,
    pub stars: u32,
}
pub(crate) fn eligible(u: &Unit) -> bool {
    u.kind == "building" && !matches!(u.id, 1026 | 1028 | 3000..=3100)
}
pub fn score(units: &[Unit], headquarters_already_destroyed: bool) -> Score {
    score_at(units, headquarters_already_destroyed, DESTRUCTION_PERCENT)
}
pub(crate) fn score_at(
    units: &[Unit],
    headquarters_already_destroyed: bool,
    threshold: u32,
) -> Score {
    let mut s = Score {
        total: 0,
        destroyed: 0,
        destruction_finished: 0,
        headquarters: headquarters_already_destroyed,
        stars: 0,
    };
    for u in units.iter().filter(|u| eligible(u)) {
        s.total += 1;
        if u.hp <= 0 {
            s.destroyed += 1;
            s.destruction_finished += usize::from(u.damaged);
            s.headquarters |= u.id == 1000;
        }
    }
    s.update_stars(threshold);
    s
}

impl Score {
    pub(crate) fn record_destroyed(&mut self, unit: &Unit, threshold: u32) {
        self.destroyed += 1;
        self.headquarters |= unit.id == 1000;
        self.update_stars(threshold);
    }

    fn update_stars(&mut self, threshold: u32) {
        let percent = if self.total == 0 {
            i32::MIN
        } else {
            (self.destroyed as f32 * 100. / self.total as f32) as i32
        };
        self.stars = u32::from(percent >= threshold as i32)
            + u32::from(self.total > 0 && self.destroyed == self.total)
            + u32::from(self.headquarters);
    }
}
pub(crate) const DESTRUCTION_HINT: &str = "#pvptutorial_1_need30persent_1_alice_right";

pub fn match_price(level: i64) -> Result<i64, String> {
    if !(0..=i32::MAX as i64 / MATCH_COINS).contains(&level) {
        return Err("Invalid PvP level".into());
    }
    Ok(MATCH_COINS * (level / MATCH_LEVEL_STEP))
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoldReserve {
    HeadquartersAndHarvesters,
    WithWarehouses(i32),
}

impl LootConfig {
    /// Reserve a quarter per key type (15% each for the two types in 0.7.4).
    /// Missing shares go to other weighted types. Only a base with no such
    /// types divides the whole pool between the remaining key buildings.
    fn gold_by_type(
        &self,
        counts: &BTreeMap<u32, usize>,
        pool: i32,
        rule: GoldReserve,
    ) -> BTreeMap<u32, i32> {
        let keys = [
            1000,
            crate::construction::HARVESTER,
            crate::balance::WAREHOUSE_IDS[0],
        ];
        let (keys, reserved) = match rule {
            GoldReserve::WithWarehouses(divisor) => (&keys[..], pool / divisor),
            GoldReserve::HeadquartersAndHarvesters => {
                (&keys[..2], (i64::from(pool) * 15 / 100) as i32)
            }
        };
        let others = counts.keys().filter_map(|&id| {
            let weight = self.weights.get(&id)?[0];
            (!keys.contains(&id) && weight > 0.).then_some((id, f64::from(weight)))
        });
        let weight: f64 = others.clone().map(|(_, w)| w).sum();
        let mut gold = BTreeMap::new();
        let mut remaining = pool;
        let present = keys.iter().copied().filter(|id| counts.contains_key(id));
        let mut left = present.clone().count() as i32;
        for id in present {
            let amount = if weight == 0. {
                remaining / left
            } else {
                reserved
            };
            gold.insert(id, amount);
            remaining -= amount;
            left -= 1;
        }
        // Round cumulative quotas once per type. Adding duplicate buildings
        // never increases that type's budget, even for small pools.
        let mut cumulative = 0.;
        let mut awarded = 0;
        for (id, w) in others {
            cumulative += w;
            let target = (f64::from(remaining) * cumulative / weight).round() as i32;
            gold.insert(id, target - awarded);
            awarded = target;
        }
        gold
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.weights.len() > 512
            || self.bonuses.len() > 512
            || self
                .weights
                .values()
                .flatten()
                .any(|x| !x.is_finite() || *x < 0. || *x > 1000000.)
            || self
                .bonuses
                .values()
                .flatten()
                .any(|b| b.count < 0 || b.count > 1000000 || b.probability > 100)
        {
            return Err("Invalid original PvP loot configuration".into());
        }
        Ok(())
    }
    /// New capped raids reserve gold shares for HQ, harvesters and warehouses.
    /// Fuel, iron and uncapped scenarios retain the original type weights.
    pub fn distribute(
        &self,
        units: &[Unit],
        resources: [i32; 3],
        divisor: Option<std::num::NonZeroU32>,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Vec<Loot>, String> {
        let reserve = divisor.map(|_| GoldReserve::WithWarehouses(GOLD_RESERVE_DIVISOR));
        self.allocate(
            units,
            resources,
            divisor,
            reserve,
            TutorialTerms::ORIGINAL.loot_ppm,
            entropy,
        )
    }

    pub(crate) fn allocate(
        &self,
        units: &[Unit],
        resources: [i32; 3],
        divisor: Option<std::num::NonZeroU32>,
        reserve: Option<GoldReserve>,
        uncapped_loot_ppm: u32,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Vec<Loot>, String> {
        self.validate()?;
        if units.len() > 4096 || resources.iter().any(|x| *x < 0) {
            return Err("Invalid PvP resource allocation".into());
        }
        let mut counts = BTreeMap::<u32, usize>::new();
        for u in units.iter().filter(|u| (1000..2000).contains(&u.id)) {
            *counts
                .entry(crate::construction::source_building(u.id))
                .or_default() += 1;
        }
        let mut totals = [0f32; 3];
        for id in counts.keys() {
            if let Some(w) = self.weights.get(id) {
                for r in 0..3 {
                    totals[r] += w[r];
                }
            }
        }
        let mut fractions = Vec::with_capacity(units.len());
        let mut result = Vec::with_capacity(units.len());
        let mut seen = BTreeSet::new();
        for u in units {
            if !seen.insert(&u.uid) {
                return Err("Duplicate PvP loot identity".into());
            }
            let mut f = [0.; 3];
            let source = crate::construction::source_building(u.id);
            if let Some(w) = self.weights.get(&source) {
                for r in 0..3 {
                    if totals[r] > 0. {
                        f[r] =
                            w[r] / (totals[r] * counts.get(&source).copied().unwrap_or(1) as f32);
                    }
                }
            }
            fractions.push(f);
            result.push(Loot {
                uid: u.uid.clone(),
                contents: [0; 3],
                stolen: [0; 3],
            });
        }
        for r in 0..3 {
            let pool = match divisor {
                Some(divisor) => (resources[r] as u32 / divisor.get()) as i32,
                None => {
                    // Legacy saves and the NPC tutorial use the original rounding.
                    let raw = f64::from(resources[r]) * (f64::from(uncapped_loot_ppm) / 1_000_000.);
                    if r == 2 {
                        (raw as f32).round() as i32
                    } else {
                        raw as i32
                    }
                }
            };
            if r == 0
                && let Some(rule) = reserve
            {
                // Merge storage variants only for gold. The original resource
                // weights for fuel and iron were computed above.
                let [warehouse, alternate] = crate::balance::WAREHOUSE_IDS;
                let merge_warehouses = matches!(rule, GoldReserve::WithWarehouses(_));
                if merge_warehouses && let Some(n) = counts.remove(&alternate) {
                    *counts.entry(warehouse).or_default() += n;
                }
                let mut gold = self.gold_by_type(&counts, pool, rule);
                for (u, loot) in units.iter().zip(&mut result) {
                    let id = if merge_warehouses && u.id == alternate {
                        warehouse
                    } else {
                        crate::construction::source_building(u.id)
                    };
                    if let Some(left) = gold.get_mut(&id) {
                        let copies = counts.get_mut(&id).unwrap();
                        // Split an indivisible coin in source entity order.
                        let share = (*left as usize).div_ceil(*copies) as i32;
                        loot.contents[0] = share;
                        *left -= share;
                        *copies -= 1;
                    }
                }
                continue;
            }
            let mut remaining = pool;
            // Callback0x31b98 returns1for a lower fraction and0otherwise. Its
            // asymmetric Foundation ordering still needs cross-runtime verification;
            // keep the caller's source entity order rather than use an invalid Ord.
            for (i, u) in units.iter().enumerate() {
                let share = ((pool as f32 * fractions[i][r]).ceil() as i32).min(remaining);
                remaining -= share;
                if (1000..2000).contains(&u.id) && !matches!(u.id, 1026 | 1028) {
                    let mut count = share;
                    if divisor.is_none() {
                        let word = entropy()? % 100;
                        if let Some(b) = self
                            .bonuses
                            .get(&crate::construction::source_building(u.id))
                            .filter(|b| word < b[r].probability)
                        {
                            count = count.checked_add(b[r].count).ok_or("PvP loot overflow")?;
                        }
                    }
                    result[i].contents[r] = count;
                }
            }
        }
        Ok(result)
    }
}
impl Config {
    pub fn validate(&self, c: &crate::battle::Config) -> Result<(), String> {
        self.loot.validate()?;
        let m = c
            .missions
            .get("pvptutorial_1")
            .ok_or("Missing original5990arena")?;
        if m.entities.iter().any(|e| !c.defs.contains_key(&e.id))
            || m.entities
                .iter()
                .filter(|e| c.defs[&e.id].group == "units")
                .count()
                != 1
            || m.entities.iter().any(|e| {
                c.defs[&e.id].group == "units" && e.id != 2018
                    || c.defs[&e.id].group == "buildings" && c.defs[&e.id].attack > 0
            })
        {
            return Err("Only the recovered one-guard NPC arena is currently supported".into());
        }
        let ids = [
            10000, 10002, 10003, 10004, 10005, 10006, 10007, 10008, 10009, 10010, 10012, 10014,
            10015, 10016,
        ];
        if m.mission_id != 5990
            || self.steps.len() != ids.len()
            || self.steps.iter().zip(ids).any(|(s, id)| {
                s.id != id
                    || s.text.len() > 1000
                    || s.button.len() > 100
                    || s.action != 0 && s.action != 1
                    || s.action == 1
                        && !s
                            .directive
                            .strip_prefix("scroll:")
                            .is_some_and(|name| m.zones.iter().any(|z| z.name == name))
            })
            || self.destroy.len() > 512
            || self.destroy.values().any(|drops| {
                drops.len() > 32
                    || drops.iter().any(|d| {
                        d.count < 0
                            || d.count > 1000000
                            || d.probability > 100
                            || !matches!(d.kind.as_str(), "experience" | "item")
                    })
            })
        {
            return Err("Invalid original PvP source configuration".into());
        }
        Ok(())
    }
}
impl Arena {
    pub(crate) fn destruction_threshold(&self) -> u32 {
        self.destruction_percent.unwrap_or(30)
    }

    pub fn empty() -> Self {
        Self {
            rules: Some(std::sync::Arc::new(terms::Rules::current())),
            tutorial_terms: None,
            destruction_percent: Some(DESTRUCTION_PERCENT),
            raid_loot_v2: false,
            warehouse_gold: false,
            intro: 0,
            loot: vec![],
            entropy: vec![],
            attackers: vec![],
            messages: Default::default(),
            first_star_shown: false,
            last_stars: 0,
            finish_hint_acknowledged: false,
            headquarters_destroyed: false,
        }
    }
    pub fn totals(&self) -> [i32; 3] {
        let mut out = [0; 3];
        for l in &self.loot {
            for (r, total) in out.iter_mut().enumerate() {
                *total += l.contents[r] + l.stolen[r];
            }
        }
        out
    }
    pub fn remaining(&self) -> [i32; 3] {
        let mut out = [0; 3];
        for l in &self.loot {
            for (r, total) in out.iter_mut().enumerate() {
                *total += l.contents[r];
            }
        }
        out
    }
    pub fn stolen(&self) -> [i32; 3] {
        let mut out = [0; 3];
        for l in &self.loot {
            for (r, total) in out.iter_mut().enumerate() {
                *total += l.stolen[r];
            }
        }
        out
    }

    /// Apply the saved tariff to the original losses once, rounding down per resource.
    pub fn revenge_refund(&self, losses: [i32; 3], stars: u32) -> Result<[i32; 3], String> {
        let rates = self.revenge_refund_percent()?;
        let percent = *rates.get(stars as usize).ok_or("Invalid revenge score")?;
        if losses.iter().any(|&n| n < 0) {
            return Err("Invalid revenge loss".into());
        }
        Ok(losses.map(|n| (i64::from(n) * percent / 100) as i32))
    }

    /// battleCreateBonusesFrom0x55df9 uses CURRENT remaining resources and the
    /// post-shot health, then collects its destruction reward on the lethal hit.
    /// Destroying an online headquarters draws up to one third of fuel and iron.
    /// In older raids the same rule also applies to gold.
    pub fn hit(
        &mut self,
        uid: &str,
        hp_after: i32,
        max: i32,
        damage: i32,
        has_destroy_bonus: bool,
        raid_headquarters: bool,
    ) -> Result<[i32; 3], String> {
        let rates = self.hit_rates()?;
        let mut out = [0; 3];
        if max <= 0 || damage <= 0 {
            return Ok(out);
        }
        let Some(target) = self.loot.iter().position(|l| l.uid == uid) else {
            return Ok(out);
        };
        if raid_headquarters && hp_after <= 0 {
            let mut limit = self
                .totals()
                .map(|total| total / rates.headquarters_loot_divisor);
            if self.raid_loot_v2 {
                limit[0] = self.loot[target].contents[0];
            }
            // Take from the headquarters first, then from the remaining pool.
            // Keep each withdrawal on its source entry for settlement and overflow.
            for i in std::iter::once(target).chain((0..self.loot.len()).filter(|&i| i != target)) {
                let l = &mut self.loot[i];
                for (r, total) in out.iter_mut().enumerate() {
                    let count = l.contents[r].min(limit[r] - *total);
                    l.contents[r] -= count;
                    l.stolen[r] += count;
                    *total += count;
                }
            }
            return Ok(out);
        }
        let l = &mut self.loot[target];
        for (r, total) in out.iter_mut().enumerate() {
            let count = if hp_after <= 0 {
                if has_destroy_bonus { l.contents[r] } else { 0 }
            } else {
                ((damage.min(hp_after) as f64
                    * l.contents[r] as f64
                    * (f64::from(rates.hit_loot_percent) / 100.0))
                    / max as f64) as i32
            }
            .clamp(0, l.contents[r]);
            l.contents[r] -= count;
            l.stolen[r] += count;
            *total = count;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revenge_rounds_each_resource_after_applying_the_final_star_rate() {
        let arena = Arena::empty();
        let losses = [101, 17, 1];
        assert_eq!(
            arena.revenge_refund_percent().unwrap(),
            tuning::REVENGE_REFUND_PERCENT
        );
        for (stars, expected) in [(0, [0; 3]), (1, [50, 8, 0]), (2, [80, 13, 0]), (3, losses)] {
            assert_eq!(arena.revenge_refund(losses, stars).unwrap(), expected);
        }
        assert_eq!(
            arena.revenge_refund([i32::MAX; 3], 3).unwrap(),
            [i32::MAX; 3]
        );
        assert!(arena.revenge_refund(losses, 4).is_err());
        assert!(arena.revenge_refund([-1, 0, 1], 2).is_err());
    }

    #[test]
    fn saved_revenge_uses_the_accepted_tariff_without_changing_the_save() {
        let mut wire = serde_json::to_value(Arena::empty()).unwrap();
        wire["rules"]["loot"] = tuning::PVP_ORIGINAL_LOOT.into();
        for legacy in [false, true] {
            if legacy {
                wire.as_object_mut().unwrap().remove("rules");
            }
            let arena: Arena = serde_json::from_value(wire.clone()).unwrap();
            let losses = [91, 13, 4];
            assert_eq!(arena.revenge_refund(losses, 0).unwrap(), [0; 3]);
            assert_eq!(arena.revenge_refund(losses, 1).unwrap(), losses);
            assert_eq!(serde_json::to_value(arena).unwrap(), wire);
        }
    }
}
