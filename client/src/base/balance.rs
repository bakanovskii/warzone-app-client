//! Shared live rules. Keep historical resource recipes for receipts and running jobs.
use crate::{Scene, production::State};
pub const WAREHOUSE_IDS: [u32; 2] = [1016, 1035];
pub const MINE_RECIPES: [u32; 4] = [1020, 1021, 1022, 1023];
pub const HARVESTER_RECIPES: [u32; 4] = [1004, 1005, 1006, 1007];
pub fn source_recipe(id: u32) -> u32 {
    match id {
        1004..=1007 => id + 12,
        1020..=1023 => id - 20,
        _ => id,
    }
}

fn resource_recipe_aliases() -> impl Iterator<Item = (u32, u32)> {
    MINE_RECIPES
        .into_iter()
        .chain(HARVESTER_RECIPES)
        .map(|id| (source_recipe(id), id))
}

pub(crate) const CANNON: u32 = 1022;
pub(crate) const TROOPER: u32 = 2001;
pub(crate) const FACTORY_RECIPES: [u32; 4] = [2009, 2007, 2011, 2015];
pub const MERCENARY_TROOPER: u32 = 2028;
pub(crate) const MERCENARY_SCOUT: u32 = 2029;
pub fn mercenary(id: u32) -> bool {
    matches!(id, MERCENARY_TROOPER | MERCENARY_SCOUT)
}
pub(crate) fn hyena(id: u32) -> bool {
    matches!(id, 2009 | 2116)
}

// First order made with the new Academy timers. A profile can have earlier
// factory and hospital orders still running, including paid speedups.
const VEHICLE_TIMERS_FROM: &str = "__vehicle_timers_v2_from";
fn vehicle_bonus(recipe: u32) -> Option<(i64, i64)> {
    // Seconds saved before and after the rebalance.
    match recipe {
        2009 => Some((180, 600)),
        2007 => Some((600, 1200)),
        2015 => Some((1800, 3600)),
        _ => None,
    }
}

impl State {
    pub(crate) fn record_vehicle_timer_start(&mut self, recipe: u32) {
        if vehicle_bonus(recipe).is_some()
            && let Some(s) = &mut self.systems
            && s.integer(VEHICLE_TIMERS_FROM) == 0
        {
            s.set(VEHICLE_TIMERS_FROM.into(), self.revision as i64);
        }
    }

    pub(crate) fn recipe_time_modifier(&self, id: u32, sequence: u64, current: i64) -> i64 {
        if let Some((old, new)) = vehicle_bonus(id)
            && current == -new
            && sequence <= self.revision
        {
            let from = self
                .systems
                .as_ref()
                .map_or(0, |s| s.integer(VEHICLE_TIMERS_FROM));
            if from == 0 || sequence < from as u64 {
                return -old;
            }
        }
        current
    }
}

const ENERGY_INTERVAL: &str = "__energy_recover_seconds";
pub(crate) fn configure(scene: &mut Scene) {
    if let Some(loc) = &mut scene.localization {
        for (id, maneuver, piercing) in [
            (0, "Maneuver", "Piercing shot"),
            (1, "Манёвр", "Сквозной выстрел"),
            (2, "机动", "穿透射击"),
        ] {
            if let Some(catalog) = loc.catalogs.get_mut(&id) {
                catalog.insert("#ability_maneuver".into(), maneuver.into());
                catalog.insert("#ability_piercing".into(), piercing.into());
            }
        }
    }
    // The Flash quest variant grants one slot from level 1 but requires level 8.
    // In this shop a slot below the minimum means paid early access. Apply the
    // level gate to both catalogues so the card and placement agree.
    if let Some(item) = scene
        .shop
        .as_mut()
        .and_then(|s| s.items.get_mut(&crate::truce::MID))
        && let Some(building) = scene
            .construction
            .as_mut()
            .and_then(|s| s.buildings.get_mut(&crate::truce::MID))
    {
        for limit in item.limits.iter_mut().chain(&mut building.limits) {
            limit.level = limit.level.max(item.min_level);
        }
    }
    if let Some(shop) = &mut scene.shop {
        // The released Flash scene omitted these buildings.xml access prices.
        // Restore them here so existing profiles and bot layouts keep their seed.
        for (id, price) in [(CANNON, 20), (crate::unit_recovery::HOSPITAL, 12)] {
            if let Some(item) = shop.items.get_mut(&id)
                && item.unlock_price == 0
                && item.unlock_points.is_empty()
            {
                item.unlock_price = price;
            }
        }
        for (id, price) in [(MERCENARY_TROOPER, 200), (MERCENARY_SCOUT, 300)] {
            if let Some(item) = shop.items.get_mut(&id) {
                item.cost.insert("realMoney".into(), price);
                item.stats.insert("population".into(), 0);
            }
        }
    }
    if let Some(workshop) = &mut scene.workshop {
        workshop.population.insert(1003, 15);
        // The Academy subtracts 2 and 3 slots respectively from these base costs.
        workshop.population.insert(2009, 8);
        workshop.population.insert(2011, 13);
        for id in [MERCENARY_TROOPER, MERCENARY_SCOUT] {
            workshop.population.insert(id, 0);
        }
        if let Some(recipe) = workshop.recipes.get_mut(&TROOPER) {
            recipe.cost.insert("playMoney".into(), 175);
        }
        for id in FACTORY_RECIPES {
            if let Some(recipe) = workshop.recipes.get_mut(&id) {
                recipe.seconds /= 2;
                for amount in recipe.cost.values_mut() {
                    *amount /= 2;
                }
            }
        }
    }
    // The Academy description and order quotes use the same absolute modifier.
    if let Some(upgrades) = &mut scene.upgrades {
        for modifier in upgrades.items.values_mut().flat_map(|u| &mut u.modifiers) {
            if modifier.kind == "recipe"
                && modifier.ids.iter().all(|id| FACTORY_RECIPES.contains(id))
                && let Some(seconds) = modifier.values.get("time").and_then(|v| v.as_i64())
            {
                let time = match modifier.ids.as_slice() {
                    [id] => vehicle_bonus(*id).map_or(seconds / 2, |(_, new)| -new),
                    _ => seconds / 2,
                };
                modifier.values.insert("time".into(), time.into());
            }
        }
    }
    if let Some(combat) = scene.combat.as_deref_mut() {
        // Flash's destroyCompleteBonus grants honor. The mobile PvP table is
        // separate and accepts only XP and items. Match the research centre
        // and machine gun without copying technology drops, loot or honor.
        if let Some(pvp) = &mut combat.pvp {
            for (id, source) in [
                (crate::truce::MID, 1020),
                (crate::unit_recovery::HOSPITAL, 1020),
                (CANNON, 1021),
            ] {
                if combat.defs.contains_key(&id)
                    && let Some(xp) = pvp
                        .destroy
                        .get(&source)
                        .and_then(|drops| drops.iter().find(|d| d.kind == "experience"))
                        .cloned()
                {
                    let drops = pvp.destroy.entry(id).or_default();
                    if !drops.iter().any(|d| d.kind == "experience") {
                        drops.push(xp);
                    }
                }
            }
        }
        for (&id, unit) in combat.defs.iter_mut() {
            if id == CANNON {
                unit.distance += 1;
                if let Some(item) = scene.shop.as_mut().and_then(|s| s.items.get_mut(&id)) {
                    item.stats
                        .insert("distance".into(), i64::from(unit.distance));
                }
            }
            if id == crate::online::ZOMBIE {
                unit.speed += 1;
            }
            if hyena(id) {
                unit.health += 1;
                unit.speed += 1;
                unit.distance += 1;
            }
        }
    }
    if let Some(p) = &mut scene.progression {
        p.energy_recover_seconds = (p.energy_recover_seconds / 2).max(1);
    }
    if let Some(e) = &mut scene.economy {
        for id in WAREHOUSE_IDS {
            if let Some(warehouse) = e.buildings.get_mut(&id) {
                warehouse.storage.insert("fuel".into(), 1300);
                warehouse.storage.insert("iron".into(), 90);
            }
        }
        for (building, recipes, resource, counts) in [
            (1010, MINE_RECIPES, "iron", [10, 25, 60, 140]),
            (
                crate::construction::HARVESTER,
                HARVESTER_RECIPES,
                "playMoney",
                [150, 480, 1800, 4800],
            ),
        ] {
            for (id, count) in recipes.into_iter().zip(counts) {
                if let Some(mut recipe) = e.recipes.get(&source_recipe(id)).cloned() {
                    recipe.id = id;
                    if let Some(reward) = recipe.outputs.get_mut(resource) {
                        reward.count = count;
                    }
                    e.recipes.insert(id, recipe);
                }
            }
            if let Some(b) = e.buildings.get_mut(&building) {
                b.recipes = recipes
                    .into_iter()
                    .chain(recipes.map(source_recipe))
                    .collect();
            }
        }
    }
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
    /// Convert the outstanding recharge once, preserving the energy amount and
    /// fractional progress instead of interpreting an old minute as 30 seconds.
    pub fn adopt_balance(&mut self, scene: &Scene, wall: i64) -> Result<bool, String> {
        let level_changed = self.adopt_experience_curve(scene);
        let interval = scene
            .progression
            .as_ref()
            .map_or(30, |p| p.energy_recover_seconds);
        let now = self
            .clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?
            .max(self.last_action_time);
        let Some(p) = &mut self.systems else {
            return Ok(false);
        };
        if p.integer(ENERGY_INTERVAL) == interval {
            return Ok(level_changed);
        }
        let previous = match p.integer(ENERGY_INTERVAL) {
            n if n > 0 => n,
            _ => interval * 2,
        };
        let remaining = p.integer("energyTime").saturating_sub(now).max(0);
        if remaining > 0 {
            let converted = (remaining.checked_mul(interval).ok_or("Energy overflow")? + previous
                - 1)
                / previous;
            p.set(
                "energyTime".into(),
                now.checked_add(converted).ok_or("Energy overflow")?,
            );
        }
        for (old, new) in (1000..1004).zip(MINE_RECIPES) {
            if p.flag(&format!("RecipeUnlock-{old}")) {
                p.set(format!("RecipeUnlock-{new}"), 1);
            }
        }
        p.set(ENERGY_INTERVAL.into(), interval);
        Ok(true)
    }
    pub(crate) fn initialize_balance(&mut self, scene: &Scene) {
        if let Some(p) = &mut self.systems {
            p.set(
                ENERGY_INTERVAL.into(),
                scene
                    .progression
                    .as_ref()
                    .map_or(30, |c| c.energy_recover_seconds),
            );
        }
    }
}
