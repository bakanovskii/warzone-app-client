//! Resolve only server-written building terms. The purchase command supplies
//! no version, copy tier, price, duration or percentage.
use super::{Bonus, HARVESTER, LABORATORY, tier_cost};
use crate::{pricing, production::Action, tuning};
use serde::Deserialize;
use serde_json::Value;
use std::{borrow::Cow, collections::BTreeMap, sync::OnceLock};

#[derive(Deserialize)]
struct Tariff {
    buildings: BTreeMap<u32, Terms>,
    harvester_coin_multipliers: Vec<i64>,
    laboratory_coin_multipliers: Vec<i64>,
    process_refund_percent: i64,
    pricing: pricing::Config,
    speedup_free_minutes: u32,
    speedup_scale_hours: u32,
}

#[derive(Deserialize)]
struct Terms {
    can_cancel: bool,
    cost: BTreeMap<String, i64>,
    times: BTreeMap<i64, i64>,
    awards: Vec<Bonus>,
}

pub(crate) struct Order {
    tariff: &'static Tariff,
    terms: &'static Terms,
    multipliers: &'static [i64],
    copy: Option<i64>,
}

pub(crate) fn resolve(entity: &Value, id: u32) -> Result<Order, String> {
    static REGISTRY: OnceLock<BTreeMap<String, Tariff>> = OnceLock::new();
    let tariffs = REGISTRY.get_or_init(|| {
        serde_json::from_slice(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/construction.json"
        )))
        .expect("validated construction tariffs")
    });
    let (version, copy) = match (entity.get("buildRules"), entity.get("buildCopy")) {
        (None, None) => (tuning::LEGACY_CONSTRUCTION_RULESET, None),
        (Some(v), Some(n)) => (
            v.as_str().ok_or("Invalid construction ruleset")?,
            Some(
                n.as_i64()
                    .filter(|n| (1..=65535).contains(n))
                    .ok_or("Invalid building copy")?,
            ),
        ),
        _ => return Err("Incomplete construction terms".into()),
    };
    let tariff = tariffs.get(version).ok_or("Unknown construction ruleset")?;
    let terms = tariff
        .buildings
        .get(&id)
        .ok_or("Missing archived building")?;
    let multipliers: &[i64] = match id {
        HARVESTER => &tariff.harvester_coin_multipliers,
        LABORATORY => &tariff.laboratory_coin_multipliers,
        _ => &[1],
    };
    Ok(Order {
        tariff,
        terms,
        multipliers,
        copy,
    })
}

impl Order {
    pub(super) fn timer_matches(&self, seconds: i64) -> bool {
        match self.copy {
            Some(copy) => self
                .terms
                .times
                .range(..=copy)
                .next_back()
                .is_some_and(|(_, &t)| t == seconds),
            None => self.terms.times.values().any(|&t| t == seconds),
        }
    }

    pub(super) fn validate(&self, receipt: &Action, seconds: i64) -> Result<(), String> {
        if !self.timer_matches(seconds) {
            return Err("Invalid construction timer".into());
        }
        // Older purchases were validated for their debit only upon cancellation.
        // Some predate the current coin multipliers. Keep their validator intact.
        if self.copy.is_some() {
            self.paid(receipt)?;
        }
        Ok(())
    }

    pub(crate) fn paid(&self, receipt: &Action) -> Result<Cow<'_, BTreeMap<String, i64>>, String> {
        let matches = |existing| {
            let cost = tier_cost(&self.terms.cost, self.multipliers, existing);
            (receipt.gains.len() == cost.len()
                && cost.iter().all(|(k, n)| receipt.gains.get(k) == Some(&-n)))
            .then_some(cost)
        };
        match self.copy {
            Some(n) => matches(n - 1),
            None => (0..self.multipliers.len() as i64).find_map(matches),
        }
        .ok_or_else(|| "Invalid construction debit".into())
    }

    pub(crate) fn base_cost(&self) -> BTreeMap<String, i64> {
        self.terms.cost.clone()
    }

    pub(crate) fn can_cancel(&self) -> bool {
        self.terms.can_cancel
    }

    pub(crate) fn refund_percent(&self) -> i64 {
        self.tariff.process_refund_percent
    }

    pub(super) fn awards(&self) -> &[Bonus] {
        &self.terms.awards
    }

    pub(super) fn topup_limit(
        &self,
        receipt: &Action,
    ) -> Result<Cow<'_, BTreeMap<String, i64>>, String> {
        if self.copy.is_some() {
            return self.paid(receipt);
        }
        // Unversioned top-ups used the highest tier as the cap.
        Ok(tier_cost(
            &self.terms.cost,
            self.multipliers,
            self.multipliers.len() as i64 - 1,
        ))
    }

    pub(super) fn topup(&self, key: &str, count: i64) -> Result<i64, String> {
        self.tariff.pricing.resource(key, count)
    }

    pub(super) fn speedup(&self, seconds: i64) -> Result<i64, String> {
        self.tariff.pricing.time_with_terms(
            seconds,
            self.tariff.speedup_free_minutes,
            self.tariff.speedup_scale_hours,
        )
    }
}
