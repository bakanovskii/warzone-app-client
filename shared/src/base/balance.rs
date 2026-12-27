//! Shared live rules and energy migration.
mod legacy;
use crate::{Scene, production::State};
pub(crate) use legacy::FACTORY_RECIPES;
use legacy::resource_recipe_aliases;
pub use legacy::{HARVESTER_RECIPES, MINE_RECIPES, source_recipe};

pub const WAREHOUSE_IDS: [u32; 2] = [
    crate::tuning::facility::WAREHOUSE,
    crate::tuning::facility::MILITARY_WAREHOUSE,
];
pub(crate) use crate::tuning::facility::CANNON_TOWER as CANNON;
pub(crate) const TROOPER: u32 = 2001;
pub const MERCENARY_TROOPER: u32 = 2028;
pub(crate) const MERCENARY_SCOUT: u32 = 2029;
pub fn mercenary(id: u32) -> bool {
    matches!(id, MERCENARY_TROOPER | MERCENARY_SCOUT)
}
pub(crate) fn hyena(id: u32) -> bool {
    matches!(id, 2009 | 2116)
}

const ENERGY_INTERVAL: &str = "__energy_recover_seconds";

pub(crate) fn energy_interval(scene: &Scene) -> i64 {
    scene
        .progression
        .as_ref()
        .map_or(crate::tuning::ENERGY_RECOVER_SECONDS, |p| {
            p.energy_recover_seconds
        })
}

/// An energy deadline is a partial tick followed by whole ticks. If a new
/// capacity is lower than the debt, only excess whole ticks are discarded.
pub(crate) struct Recharge {
    capacity: i64,
    interval: i64,
    pub missing: i64,
    pub next_seconds: i64,
}

impl Recharge {
    pub(crate) fn new(remaining: i64, interval: i64, capacity: i64) -> Self {
        if remaining <= 0 {
            return Self {
                capacity,
                interval,
                missing: 0,
                next_seconds: interval,
            };
        }
        // An exact multiple means one full tick remains until the next point.
        Self {
            capacity,
            interval,
            missing: (1 + (remaining - 1) / interval).min(capacity),
            next_seconds: 1 + (remaining - 1) % interval,
        }
    }

    pub(crate) fn available(&self) -> i64 {
        self.capacity - self.missing
    }

    fn retime(&mut self, interval: i64) {
        if self.interval != interval {
            // Round up to avoid granting energy before its original tick.
            let scaled = i128::from(self.next_seconds) * i128::from(interval);
            let previous = i128::from(self.interval);
            self.next_seconds = ((scaled + previous - 1) / previous) as i64;
            self.interval = interval;
        }
    }

    pub(crate) fn deadline(&self, now: i64) -> Result<i64, String> {
        if self.missing == 0 {
            return Ok(now - 1);
        }
        (self.missing - 1)
            .checked_mul(self.interval)
            .and_then(|seconds| seconds.checked_add(self.next_seconds))
            .and_then(|seconds| now.checked_add(seconds))
            .ok_or_else(|| "Energy overflow".into())
    }
}

pub(crate) fn configure(scene: &mut Scene) {
    crate::battle::configure_damage_hints(scene);
    if let Some(ui) = &mut scene.interface {
        for (old, new) in resource_recipe_aliases() {
            if let Some(texture) = ui.resource_icons.get(&old).cloned() {
                ui.resource_icons.insert(new, texture);
            }
        }
    }
    fn labels(language: &mut std::collections::BTreeMap<String, String>) {
        for (old, new) in resource_recipe_aliases() {
            if let Some(text) = language.get(&format!("#recipe_{old}")).cloned() {
                language.insert(format!("#recipe_{new}"), text);
            }
        }
    }
    if let Some(p) = &mut scene.progression {
        labels(&mut p.language);
    }
    if let Some(l) = &mut scene.localization {
        for language in l.catalogs.values_mut() {
            labels(language);
        }
    }
}
impl State {
    /// Keep the number of missing points and progress towards the next point,
    /// including when only the level's energy limit changed.
    pub fn adopt_balance(&mut self, scene: &Scene, wall: i64) -> Result<bool, String> {
        let interval = energy_interval(scene);
        let now = self
            .clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?
            .max(self.last_action_time);
        let capacity = self.max_energy(scene);
        let Some(p) = &mut self.systems else {
            return Ok(false);
        };
        let recorded = p.integer(ENERGY_INTERVAL);
        let previous = match recorded {
            n if n > 0 => n,
            // Pre-migration saves always used the original minute, regardless of the live interval.
            _ => crate::tuning::LEGACY_ENERGY_RECOVER_SECONDS,
        };
        let deadline = p.integer("energyTime");
        let mut changed = false;
        if deadline > now {
            let mut recharge = Recharge::new(deadline - now, previous, capacity);
            recharge.retime(interval);
            let converted = recharge.deadline(now)?;
            if converted != deadline {
                p.set("energyTime".into(), converted);
                changed = true;
            }
        }
        if recorded == interval {
            return Ok(changed);
        }
        p.set(ENERGY_INTERVAL.into(), interval);
        Ok(true)
    }
    pub(crate) fn initialize_balance(&mut self, scene: &Scene) {
        if let Some(p) = &mut self.systems {
            p.set(ENERGY_INTERVAL.into(), energy_interval(scene));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::SMALL_ENERGY;

    #[test]
    fn energy_rebalance_caps_the_deficit_and_keeps_the_partial_tick() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let original = scene.progression.as_mut().unwrap();
        original.levels[0].max_energy = 60;
        original.energy_recover_seconds = 30;
        let mut seed = State::seed(&scene, "energy-rebalance".into()).unwrap();
        let wall = 1_800_000_000;
        let now = seed.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
        seed.inventory.insert(SMALL_ENERGY.to_string(), 1);
        seed.systems
            .as_mut()
            .unwrap()
            .set("energyTime".into(), now - 1);
        seed.sync_preferences();
        seed.spend_energy(&scene, now, 60).unwrap();
        let at = now + 1;
        for (capacity, interval, available, next_tick, updated) in [
            (40, 30, 0, 29, true),
            (40, 45, 0, 44, true),
            (40, 17, 0, 17, true),
            (75, 30, 15, 29, false),
            (75, 45, 15, 44, true),
        ] {
            let mut changed = scene.clone();
            let levels = changed.progression.as_mut().unwrap();
            levels.levels[0].max_energy = capacity;
            levels.energy_recover_seconds = interval;
            let mut state = seed.clone();
            assert_eq!(state.adopt_balance(&changed, wall + 1).unwrap(), updated);
            assert_eq!(state.energy(&changed, at), available);
            assert_eq!(state.energy_next_seconds(&changed, at), next_tick);
            assert_eq!(state.energy(&changed, at + next_tick - 1), available);
            assert_eq!(state.energy(&changed, at + next_tick), available + 1);
            let mut reloaded: State =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert!(!reloaded.adopt_balance(&changed, wall + 1).unwrap());
            let (mut refilled, _) = reloaded
                .use_energy_can(&changed, SMALL_ENERGY, wall + 1)
                .unwrap();
            assert_eq!(refilled.energy(&changed, at), available + 30);
            assert_eq!(refilled.energy_next_seconds(&changed, at), next_tick);
            refilled.spend_energy(&changed, at, 10).unwrap();
            assert_eq!(refilled.energy(&changed, at), available + 20);
            assert_eq!(refilled.energy_next_seconds(&changed, at), next_tick);
        }
    }

    #[test]
    fn energy_deadlines_round_trip_at_exact_and_partial_ticks() {
        for interval in [1, 17, 30, 60] {
            for remaining in 1..=interval * 61 {
                let charge = Recharge::new(remaining, interval, 60);
                let expected = 60 - (remaining + interval - 1) / interval;
                assert_eq!(charge.available(), expected.max(0));
                assert!((1..=interval).contains(&charge.next_seconds));
                let excess = if expected < 0 { interval } else { 0 };
                assert_eq!(charge.deadline(1).unwrap(), 1 + remaining - excess);
            }
        }
    }
}
