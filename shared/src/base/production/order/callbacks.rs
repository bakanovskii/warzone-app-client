//! Start receipts carry the schedule. The cached pending queue stores a duration
//! only when it differs from the original, and is verified against the receipt.
use super::Action;
use crate::tuning;
use serde::Deserialize;
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Deserialize)]
pub(crate) struct Schedule {
    production_gather_seconds: u32,
    upgrade_gather_seconds: u32,
    bonus_flight_delay_millis: i64,
    legacy_production_gather_seconds: u32,
    legacy_bonus_flight_seconds: i64,
}

pub(crate) fn versioned(kind: &str) -> bool {
    matches!(
        kind,
        "gather_resource"
            | "gather_material"
            | "gather_research"
            | "gather_upgrade_flight"
            | "research_finish"
            | "upgrade_finish"
    )
}

fn archive() -> &'static BTreeMap<String, Schedule> {
    static ARCHIVE: OnceLock<BTreeMap<String, Schedule>> = OnceLock::new();
    ARCHIVE.get_or_init(|| {
        serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/callbacks.json")))
            .expect("validated callback schedules")
    })
}

pub(crate) fn resolve(a: &Action) -> Result<&'static Schedule, String> {
    archive()
        .get(
            a.rules
                .as_deref()
                .unwrap_or(tuning::ORIGINAL_CALLBACKS_RULESET),
        )
        .ok_or_else(|| "Unknown callback schedule".into())
}

pub(crate) fn original() -> &'static Schedule {
    &archive()[tuning::ORIGINAL_CALLBACKS_RULESET]
}

pub(crate) fn current() -> &'static Schedule {
    &archive()[tuning::CALLBACKS_RULESET]
}

impl Schedule {
    pub(crate) fn production(&self, precise: bool) -> u32 {
        if precise {
            self.production_gather_seconds
        } else {
            self.legacy_production_gather_seconds
        }
    }

    pub(crate) fn upgrade(&self) -> u32 {
        self.upgrade_gather_seconds
    }

    pub(crate) fn production_override(&self, precise: bool) -> Option<u32> {
        let delay = self.production(precise);
        (delay != original().production(precise)).then_some(delay)
    }

    pub(crate) fn upgrade_override(&self) -> Option<u32> {
        (self.upgrade() != original().upgrade()).then_some(self.upgrade())
    }

    pub(crate) fn flight_ms(&self, precise: bool) -> i64 {
        if precise {
            self.bonus_flight_delay_millis
        } else {
            self.legacy_bonus_flight_seconds * 1000
        }
    }
}
