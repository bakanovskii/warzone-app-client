//! A claim keeps the tier it paid. Obstacle clearing keeps both the delay
//! and the two reward rolls from the moment the tractor was sent.

use super::Action;
use crate::{achievements::Tier, construction::Bonus, tuning};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Deserialize)]
pub(crate) struct Terms {
    pub obstacle_clear_seconds: i64,
    pub achievements: BTreeMap<u32, [Tier; 3]>,
    pub obstacles: BTreeMap<u32, [Bonus; 2]>,
}

pub(crate) fn versioned(kind: &str) -> bool {
    matches!(
        kind,
        "achievement_claim" | "obstacle_clear" | "obstacle_bonus"
    )
}

pub(crate) fn resolve(receipt: &Action) -> Result<&'static Terms, String> {
    static ARCHIVE: OnceLock<BTreeMap<String, Terms>> = OnceLock::new();
    let terms = ARCHIVE.get_or_init(|| {
        serde_json::from_slice(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/progression.json"
        )))
        .expect("validated progression archive")
    });
    let version = receipt
        .rules
        .as_deref()
        .unwrap_or(tuning::ORIGINAL_PROGRESSION_RULESET);
    terms
        .get(version)
        .ok_or_else(|| "Unknown progression ruleset".into())
}
