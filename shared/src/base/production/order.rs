//! Paid job terms. The server stamps the start receipt, never the incoming command.
//! The archive contains only inputs to settlement. Live art, capacity and access
//! rules stay on the scene.
pub(crate) mod callbacks;
pub(crate) mod progression;

use super::{Action, EventKind, Recipe, State};
use crate::{pricing, tuning, unit_recovery, upgrades, workshop};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Deserialize)]
pub(crate) struct Study {
    pub seconds: i64,
    pub cost: BTreeMap<String, i64>,
    pub items: BTreeMap<u32, i64>,
    #[serde(default)]
    pub unlock_price: i64,
    #[serde(default)]
    pub modifiers: Vec<upgrades::Modifier>,
}
#[derive(Deserialize)]
pub(crate) struct ShopTerms {
    pub cost: BTreeMap<String, i64>,
    pub unlock_price: i64,
    pub unlock_points: Vec<crate::shop::Point>,
    pub max_count: i64,
}
#[derive(Deserialize)]
pub(crate) struct Terms {
    schema: u8,
    pub shop: BTreeMap<u32, ShopTerms>,
    pub sales: BTreeMap<u32, i64>,
    pub prices: BTreeMap<u32, i64>,
    pub sale_fallback_percent: i64,
    pub wall_unlock_count: i64,
    pub laboratory_extra_unlock_cash: i64,
    pub recovery: unit_recovery::RecoveryTerms,
    pub recipes: BTreeMap<u32, Recipe>,
    pub training: BTreeMap<u32, workshop::Recipe>,
    pub research: BTreeMap<u32, Study>,
    pub upgrades: BTreeMap<u32, Study>,
    pub process_refund_percent: i64,
    pricing: pricing::Config,
    item_prices: BTreeMap<u32, Option<i64>>,
    speedup_free_minutes: u32,
    speedup_scale_hours: u32,
}

fn registry() -> &'static BTreeMap<String, Terms> {
    static ALL: OnceLock<BTreeMap<String, Terms>> = OnceLock::new();
    ALL.get_or_init(|| {
        serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/production.json")))
            .expect("validated production archive")
    })
}
pub(crate) fn current() -> &'static Terms {
    &registry()[tuning::PRODUCTION_RULESET]
}
pub(crate) fn legacy() -> &'static Terms {
    &registry()[tuning::LEGACY_PRODUCTION_RULESET]
}
pub(crate) fn resolve(start: &Action) -> Result<&'static Terms, String> {
    registry()
        .get(
            start
                .rules
                .as_deref()
                .unwrap_or(tuning::LEGACY_PRODUCTION_RULESET),
        )
        .ok_or_else(|| "Unknown production ruleset".into())
}
fn versioned(kind: &str) -> bool {
    matches!(
        kind,
        "start"
            | "research_start"
            | "workshop_start"
            | "upgrade_start"
            | "research_buy"
            | "upgrade_buy"
            | "material_buy"
            | "research_unlock"
            | "workshop_unlock"
            | "recipe_unlock"
            | "entity_sell"
            | "shop_access"
            | "shop_entity"
            | "mission_casualty"
            | "pvp_defence_casualty"
    ) || unit_recovery::START_KINDS.contains(&kind)
}
#[derive(Deserialize)]
pub(crate) struct PropertyTerms {
    #[serde(rename = "playMoney")]
    pub coins: pricing::ResourcePrice,
    pub plot_payment_percent: i64,
    pub plots: BTreeMap<u32, i64>,
    pub building_repair_millis: i64,
    pub repairs: BTreeMap<u32, crate::construction::Bonus>,
}

fn properties() -> &'static BTreeMap<String, PropertyTerms> {
    static ALL: OnceLock<BTreeMap<String, PropertyTerms>> = OnceLock::new();
    ALL.get_or_init(|| {
        serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/property.json")))
            .expect("validated property archive")
    })
}
pub(crate) fn property(a: &Action) -> Result<&'static PropertyTerms, String> {
    properties()
        .get(
            a.rules
                .as_deref()
                .unwrap_or(tuning::ORIGINAL_PROPERTY_RULESET),
        )
        .ok_or_else(|| "Unknown land or repair ruleset".into())
}
pub(crate) fn current_property() -> &'static PropertyTerms {
    &properties()[tuning::PROPERTY_RULESET]
}
fn property_event(kind: &str) -> bool {
    matches!(
        kind,
        "pvp_building_damage" | "building_repair_start" | "building_repair"
    ) || crate::expansions::versioned_purchase(kind)
}
pub(crate) fn stamp(kind: EventKind) -> Option<String> {
    let kind = kind.as_str();
    if kind == "mission_open" {
        Some(tuning::CAMPAIGN_RULESET.to_owned())
    } else if callbacks::versioned(kind) {
        Some(tuning::CALLBACKS_RULESET.to_owned())
    } else if progression::versioned(kind) {
        Some(tuning::PROGRESSION_RULESET.to_owned())
    } else if property_event(kind) {
        Some(tuning::PROPERTY_RULESET.to_owned())
    } else {
        versioned(kind).then(|| tuning::PRODUCTION_RULESET.to_owned())
    }
}

impl Terms {
    pub(crate) fn roll(&self, word: u32, chance: i32) -> bool {
        if self.schema == 1 {
            // SceneMain.checkProbabilityWithValue used 101 outcomes and
            // included the threshold. Only previously paid jobs retain it.
            (word % 101) as i32 <= chance
        } else {
            super::probability(word, chance)
        }
    }

    pub(super) fn inputs(
        &self,
        state: &State,
        start: &Action,
    ) -> Result<BTreeMap<String, i64>, String> {
        let (mut cost, items) = match start.kind.as_str() {
            "start" => return Ok(self.resource(start.recipe)?.cost.clone()),
            "workshop_start" => {
                let r = self.training(state, start.recipe, start.sequence)?;
                (r.cost, r.items)
            }
            "research_start" | "upgrade_start" => {
                let r = self.study(start.recipe)?;
                (r.cost.clone(), r.items.clone())
            }
            _ => return Err("Expected production start".into()),
        };
        cost.extend(items.into_iter().map(|(id, n)| (format!("item:{id}"), n)));
        Ok(cost)
    }
    pub(crate) fn speedup(&self, remaining: i64) -> Result<i64, String> {
        self.pricing.time_with_terms(
            remaining,
            self.speedup_free_minutes,
            self.speedup_scale_hours,
        )
    }
    pub(crate) fn topup(&self, key: &str, count: i64) -> Result<i64, String> {
        if let Some(item) = key.strip_prefix("item:") {
            let id = item.parse().map_err(|_| "Invalid material ID")?;
            self.material_price(id)?
                .checked_mul(count)
                .ok_or_else(|| "Resource price overflow".into())
        } else {
            self.pricing.resource(key, count)
        }
    }
    pub(crate) fn material_price(&self, id: u32) -> Result<i64, String> {
        pricing::MaterialPrices {
            rates: &self.pricing,
            recipes: &self.training,
            free: self.speedup_free_minutes,
            scale: self.speedup_scale_hours,
            prices: &|key| self.item_prices.get(&key).copied(),
        }
        .price(id)
    }
    pub(crate) fn base_training(&self, id: u32) -> Result<workshop::Recipe, String> {
        self.training
            .get(&id)
            .cloned()
            .ok_or_else(|| "Missing archived training recipe".into())
    }
    pub(crate) fn training(
        &self,
        state: &State,
        id: u32,
        sequence: u64,
    ) -> Result<workshop::Recipe, String> {
        let r = self
            .training
            .get(&id)
            .ok_or("Missing archived training recipe")?;
        Ok(self.modified(state, r, sequence))
    }
    pub(super) fn modified(
        &self,
        state: &State,
        r: &workshop::Recipe,
        sequence: u64,
    ) -> workshop::Recipe {
        state.apply_recipe_modifiers(
            r,
            sequence,
            self.upgrades
                .iter()
                .map(|(key, u)| (*key, u.modifiers.as_slice())),
        )
    }
    pub(crate) fn study(&self, id: u32) -> Result<&Study, String> {
        self.research
            .get(&id)
            .or_else(|| self.upgrades.get(&id))
            .ok_or_else(|| "Missing archived research or upgrade".into())
    }
    pub(crate) fn resource(&self, id: u32) -> Result<&Recipe, String> {
        self.recipes
            .get(&id)
            .ok_or_else(|| "Missing archived resource contract".into())
    }
}
impl State {
    pub(crate) fn validate_job_rules(&self) -> Result<(), String> {
        for a in self.actions.iter().filter(|a| a.rules.is_some()) {
            if a.kind == "mission_open" {
                crate::mission::validate_campaign_rules(a)?;
                continue;
            }
            if callbacks::versioned(a.kind.as_str()) {
                callbacks::resolve(a)?;
                continue;
            }
            if progression::versioned(a.kind.as_str()) {
                progression::resolve(a)?;
                continue;
            }
            if property_event(a.kind.as_str()) {
                property(a)?;
                continue;
            }
            if !versioned(a.kind.as_str()) {
                return Err("Unexpected production ruleset".into());
            }
            let terms = resolve(a)?;
            if a.kind == "recipe_unlock" {
                let price = terms
                    .resource(a.recipe)?
                    .unlock_price
                    .ok_or("Missing recipe unlock price")?;
                if a.gains != BTreeMap::from([("realMoney".into(), -price)])
                    || !self.resource_recipe_unlocked(a.recipe)
                    || !a.entropy.is_empty()
                {
                    return Err("Invalid recipe unlock receipt".into());
                }
            }
            // Resource starts have no recorded gains in the original journal.
            if matches!(
                a.kind.as_str(),
                "workshop_start" | "research_start" | "upgrade_start"
            ) {
                let inputs = terms.inputs(self, a)?;
                if a.gains.len() != inputs.len()
                    || inputs.iter().any(|(k, n)| a.gains.get(k) != Some(&-n))
                {
                    return Err("Order debit does not match archived terms".into());
                }
            }
        }
        Ok(())
    }
    pub(crate) fn order_terms(
        &self,
        uid: &str,
        id: u32,
        started: i64,
        before: u64,
    ) -> Result<&'static Terms, String> {
        let origin = self.production_origin(uid, id, started, before);
        let start = self.actions.order_at(uid, origin).rfind(|a| {
            a.recipe == id
                && a.at == origin
                && a.sequence < before
                && matches!(
                    a.kind.as_str(),
                    "start" | "workshop_start" | "research_start" | "upgrade_start"
                )
        });
        start.map_or_else(|| Ok(legacy()), resolve)
    }
    pub(crate) fn paid_training(&self, id: u32, sequence: u64) -> Result<workshop::Recipe, String> {
        let start = self
            .actions
            .workshop_receipts(sequence)
            .find(|a| a.recipe == id);
        let terms = match start {
            Some(a) => resolve(a)?,
            None if sequence == 0 => legacy(),
            None => return Err("Training order without receipt".into()),
        };
        terms.training(self, id, sequence)
    }
}
