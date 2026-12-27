//! Identities and timer cutovers recorded in old profiles. These are save-format
//! constants, not tunable prices, and never replace the recipe on a paid order.
use crate::production::State;

pub const MINE_RECIPES: [u32; 4] = [1020, 1021, 1022, 1023];
pub const HARVESTER_RECIPES: [u32; 4] = [1004, 1005, 1006, 1007];

/// (Original quest/artwork ID, replacement contract ID), paired by menu slot.
pub(super) fn resource_recipe_aliases() -> impl Iterator<Item = (u32, u32)> {
    [
        ([1000, 1001, 1002, 1003], MINE_RECIPES),
        ([1016, 1017, 1018, 1019], HARVESTER_RECIPES),
    ]
    .into_iter()
    .flat_map(|(original, current)| original.into_iter().zip(current))
}

fn contract_ids(id: u32) -> (u32, u32) {
    resource_recipe_aliases()
        .find(|&(source, current)| id == source || id == current)
        .unwrap_or((id, id))
}

pub fn source_recipe(id: u32) -> u32 {
    contract_ids(id).0
}

// All four vehicles had a factory price change, but only three had an earlier
// change to the Academy's time savings. The two cutovers are independent.
pub(crate) const FACTORY_RECIPES: [u32; 4] = [2009, 2007, 2011, 2015];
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
    /// Old purchases and grants may use either key. Read them in place so
    /// earning a new unlock never depends on a separate balance migration.
    pub(crate) fn resource_recipe_unlocked(&self, id: u32) -> bool {
        let (original, current) = contract_ids(id);
        self.systems.as_ref().is_some_and(|s| {
            s.flag(&format!("RecipeUnlock-{original}"))
                || original != current && s.flag(&format!("RecipeUnlock-{current}"))
        })
    }

    // Factory and hospital jobs share the journal sequence. A speedup can
    // rewrite the start time, so the first new order is the stable boundary.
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
