//! Persist two short references per arena. The shared tables stay outside
//! the turn delta and the AI's many temporary battle copies.
use super::{Arena, LootConfig, TutorialTerms};
use crate::tuning;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Debug, Deserialize)]
pub(crate) struct Tariff {
    pub(crate) allocation: LootConfig,
    pub(crate) tutorial: TutorialTerms,
    pub(crate) gold_reserve_divisor: i32,
    pub(crate) headquarters_loot_divisor: i32,
    pub(crate) hit_loot_percent: u32,
    pub(crate) destruction_percent: u32,
    defence_truce_seconds: i64,
    #[serde(default = "original_revenge_refund")]
    revenge_refund_percent: [i64; 4],
}

// Published tariffs before the star-based refund paid the full loss for any win.
fn original_revenge_refund() -> [i64; 4] {
    [0, 100, 100, 100]
}

fn lookup(id: &str) -> Option<&'static Tariff> {
    static TABLES: OnceLock<BTreeMap<String, Tariff>> = OnceLock::new();
    TABLES
        .get_or_init(|| {
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/raid_terms.json")))
                .expect("validated PvP terms")
        })
        .get(id)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rules {
    combat: String,
    loot: String,
}

impl Rules {
    pub(super) fn current() -> Self {
        Self {
            combat: tuning::PVP_COMBAT.into(),
            loot: tuning::PVP_LOOT.into(),
        }
    }
}

impl Arena {
    pub(super) fn hit_rates(&self) -> Result<&'static Tariff, String> {
        let (combat, loot) = self.rules.as_ref().map_or(
            (tuning::PVP_ORIGINAL_COMBAT, tuning::PVP_ORIGINAL_LOOT),
            |v| (v.combat.as_str(), v.loot.as_str()),
        );
        if combat != tuning::PVP_COMBAT {
            return Err(format!(
                "Active PvP battle needs combat rules {combat}, installed {}. Finish it on the previous build before rollout or provide a compatible evaluator.",
                tuning::PVP_COMBAT
            ));
        }
        lookup(loot).ok_or_else(|| {
            format!("Missing PvP tariff {loot}. Restore the published archive before rollout.")
        })
    }

    pub(crate) fn tariff(&self) -> Result<&'static Tariff, String> {
        let rates = self.hit_rates()?;
        // Check the scoring policy when resuming or settling a real match.
        // Offline simulations can vary this threshold independently of loot.
        // Only saves written before the first threshold migration may omit it.
        if self.destruction_percent != Some(rates.destruction_percent)
            && (self.rules.is_some() || self.destruction_percent.is_some())
        {
            return Err("Invalid saved PvP destruction threshold".into());
        }
        Ok(rates)
    }

    pub fn defence_truce_seconds(&self) -> Result<i64, String> {
        Ok(self.tariff()?.defence_truce_seconds)
    }

    pub fn revenge_refund_percent(&self) -> Result<[i64; 4], String> {
        Ok(self.tariff()?.revenge_refund_percent)
    }
}
