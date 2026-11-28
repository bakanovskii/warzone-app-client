//! Combat-only upgrade inheritance. Units retain their own art and army cost.
use crate::balance::{MERCENARY_SCOUT, MERCENARY_TROOPER, TROOPER};

pub fn inherits_stat(version: u8, unit: u32, source: u32, upgrade: u32, stat: &str) -> bool {
    if !matches!(stat, "health" | "attack" | "distance" | "speed") {
        return false;
    }
    match (unit, source) {
        (crate::online::SKALOV, TROOPER) => version >= 1,
        // The mercenary bases already include the bonuses through the model
        // change to tier two (11003 / 11012). Only later combat nodes stack.
        (MERCENARY_TROOPER, TROOPER) => {
            version >= 2 && matches!(upgrade, 11098..=11101 | 11103 | 11008)
        }
        (MERCENARY_SCOUT, 2005) => version >= 2 && matches!(upgrade, 11112 | 11114 | 11115 | 11016),
        _ => false,
    }
}
