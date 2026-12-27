//! Original SpeedCalc/ResPrice/XMLRecipes/SpecialItem prices. Currency is local
//! game state; these routines never contact a payment service or a server.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{State, adjust},
    research::Research,
    tuning,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const _: () = {
    assert!(tuning::SPEEDUP_SCALE_HOURS > 0);
    assert!(tuning::SPEEDUP_FREE_MINUTES < i32::MAX as u32 / 60);
    assert!(
        tuning::RESOURCE_PRICE_FALLBACK_CASH >= 0
            && tuning::RESOURCE_PRICE_FALLBACK_CASH < i32::MAX as i64
    );
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResourcePrice {
    pub quantity: i64,
    pub price_real: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub resources: BTreeMap<String, ResourcePrice>,
    pub time_power_bits: u32,
    pub time_multiplier_bits: u32,
    pub time_subtrahend_bits: u32,
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        let power = f32::from_bits(self.time_power_bits);
        let multiplier = f32::from_bits(self.time_multiplier_bits);
        let subtrahend = f32::from_bits(self.time_subtrahend_bits);
        if !power.is_finite()
            || power <= 0.
            || !multiplier.is_finite()
            || multiplier <= 0.
            || !subtrahend.is_finite()
            || subtrahend < 0.
            || self.resources.len() != 3
            || ["playMoney", "fuel", "iron"]
                .iter()
                .any(|k| !self.resources.contains_key(*k))
            || self.resources.values().any(|p| {
                p.quantity <= 0
                    || p.quantity >= i32::MAX as i64
                    || p.price_real <= 0
                    || p.price_real >= i32::MAX as i64
            })
        {
            return Err("Invalid price configuration".into());
        }
        // Positive exponent and multiplier make the curve monotone. Check
        // both ends of the paid interval with the same f32 math as a quote.
        if self.time(i64::from(tuning::SPEEDUP_FREE_MINUTES) * 60 + 1)? <= 0 {
            return Err("Speedup curve does not match the free interval".into());
        }
        self.time(i64::from(i32::MAX))?;
        Ok(())
    }
    pub fn time(&self, seconds: i64) -> Result<i64, String> {
        self.time_with_terms(
            seconds,
            tuning::SPEEDUP_FREE_MINUTES,
            tuning::SPEEDUP_SCALE_HOURS,
        )
    }
    pub(crate) fn time_with_terms(
        &self,
        seconds: i64,
        free_minutes: u32,
        scale_hours: u32,
    ) -> Result<i64, String> {
        if !(i32::MIN as i64..=i32::MAX as i64).contains(&seconds) {
            return Err("Price timer outside signed32 range".into());
        }
        // Thumb0x153de0: integer -> double division -> f32; each following
        // pow/multiply/subtract/ceil is binary32, without fused arithmetic.
        if (seconds as f64 / 60.) as f32 <= free_minutes as f32 {
            return Ok(0);
        }
        let base = (seconds as f64 / 3600.) as f32 / scale_hours as f32;
        let power = base.powf(f32::from_bits(self.time_power_bits));
        let product = power * f32::from_bits(self.time_multiplier_bits);
        price_int((product - f32::from_bits(self.time_subtrahend_bits)).ceil())
    }
    pub fn from_cash(&self, kind: &str, cash: i64) -> Result<i64, String> {
        self.resources
            .get(kind)
            .ok_or("Missing conversion resource")?
            .units_for_cash(cash)
    }
    pub fn resource(&self, kind: &str, count: i64) -> Result<i64, String> {
        if !(0..=i32::MAX as i64).contains(&count) {
            return Err("Resource price outside signed32 range".into());
        }
        let Some(p) = self.resources.get(kind) else {
            return Ok(tuning::RESOURCE_PRICE_FALLBACK_CASH);
        };
        p.cash_for_units(count)
    }
}
impl ResourcePrice {
    pub(crate) fn units_for_cash(&self, cash: i64) -> Result<i64, String> {
        if !(0..i32::MAX as i64).contains(&cash) || self.price_real <= 0 || self.quantity <= 0 {
            return Err("Invalid cash conversion".into());
        }
        // ResPrice.calculateResource:fromRealMoney: preserves the f32 operations.
        price_int(((cash as f32 * self.quantity as f32) / self.price_real as f32).ceil())
    }
    pub(crate) fn cash_for_units(&self, count: i64) -> Result<i64, String> {
        let value = count as f32 * (self.price_real as f32 / self.quantity as f32);
        price_int(if (value - value.floor()).abs() < 0.0001 {
            value.round()
        } else {
            value.ceil()
        })
    }
}
fn price_int(v: f32) -> Result<i64, String> {
    if !v.is_finite() || v < 0. || v as f64 >= i32::MAX as f64 {
        Err("Price overflow".into())
    } else {
        Ok(v as i64)
    }
}
fn add(total: &mut i64, unit: i64, count: i64) -> Result<(), String> {
    *total = total
        .checked_add(unit.checked_mul(count).ok_or("Price overflow")?)
        .filter(|n| *n >= 0 && *n < i32::MAX as i64)
        .ok_or("Price overflow")?;
    Ok(())
}
pub fn special_price(scene: &Scene, id: u32) -> Result<i64, String> {
    let c = scene
        .pricing
        .as_ref()
        .ok_or(msg!(pricing.price_calculation_unavailable, ru))?;
    c.validate()?;
    let recipes = &scene.workshop.as_ref().ok_or("Missing workshop")?.recipes;
    MaterialPrices {
        rates: c,
        recipes,
        free: tuning::SPEEDUP_FREE_MINUTES,
        scale: tuning::SPEEDUP_SCALE_HOURS,
        prices: &|key| {
            scene
                .progression
                .as_ref()?
                .special_items
                .get(&key)
                .map(|i| i.cost.get("realMoney").copied())
        },
    }
    .price(id)
}

fn check_material(id: u32) -> Result<(), String> {
    if !(4801..=4809).contains(&id) {
        return Err(msg!(pricing.this_material_is_not_for_sale, ru).into());
    }
    Ok(())
}

pub fn material_price(scene: &Scene, id: u32) -> Result<i64, String> {
    check_material(id)?;
    special_price(scene, id)
}
pub(crate) struct MaterialPrices<'a> {
    pub rates: &'a Config,
    pub recipes: &'a BTreeMap<u32, crate::workshop::Recipe>,
    pub free: u32,
    pub scale: u32,
    pub prices: &'a dyn Fn(u32) -> Option<Option<i64>>,
}
impl MaterialPrices<'_> {
    pub fn price(&self, id: u32) -> Result<i64, String> {
        self.special(id, &mut BTreeSet::new())
    }
    fn special(&self, id: u32, visiting: &mut BTreeSet<u32>) -> Result<i64, String> {
        let price = (self.prices)(id).ok_or(msg!(pricing.material_not_found, ru))?;
        if !(4800..=4820).contains(&id) || (4807..=4809).contains(&id) {
            return price
                .filter(|n| *n >= 0 && *n < i32::MAX as i64)
                .ok_or_else(|| msg!(pricing.missing_original_item_price, ru).into());
        }
        if visiting.len() >= 24 || !visiting.insert(id) {
            return Err("Cyclic material recipe".into());
        }
        let Some(r) = self
            .recipes
            .values()
            .find(|r| (2050..2071).contains(&r.id) && r.output == id)
        else {
            visiting.remove(&id);
            return Ok(0);
        };
        let mut total = self
            .rates
            .time_with_terms(r.seconds, self.free, self.scale)?;
        for key in ["playMoney", "fuel", "iron"] {
            add(
                &mut total,
                self.rates
                    .resource(key, r.cost.get(key).copied().unwrap_or(0))?,
                1,
            )?;
        }
        for (item, count) in &r.items {
            if *count < 0 {
                return Err("Negative material input".into());
            }
            add(&mut total, self.special(*item, visiting)?, *count)?;
        }
        visiting.remove(&id);
        Ok(total)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    pub cash: i64,
    pub consume: BTreeMap<String, i64>,
}
impl State {
    pub fn research_quote(&self, scene: &Scene, r: &Research) -> Result<Quote, String> {
        let c = scene
            .pricing
            .as_ref()
            .ok_or(msg!(pricing.price_calculation_unavailable; self.language_id()))?;
        let mut total = c.time(r.seconds)?;
        let mut consume = BTreeMap::new();
        for (key, need) in &r.cost {
            if *need < 0 || !["playMoney", "fuel", "iron"].contains(&key.as_str()) {
                return Err("Invalid research currency".into());
            }
            let have = self.resources.get(key).copied().unwrap_or(0);
            if have < 0 {
                return Err("Negative resource balance".into());
            }
            let used = have.min(*need);
            add(&mut total, c.resource(key, need - used)?, 1)?;
            consume.insert(key.clone(), used);
        }
        for (id, need) in &r.items {
            if *need < 0 {
                return Err("Invalid research material count".into());
            }
            let have = self.inventory.get(&id.to_string()).copied().unwrap_or(0);
            if have < 0 {
                return Err("Negative inventory".into());
            }
            let used = have.min(*need);
            add(&mut total, special_price(scene, *id)?, need - used)?;
            consume.insert(format!("item:{id}"), used);
        }
        Ok(Quote {
            cash: total,
            consume,
        })
    }
    pub(crate) fn banknote_shortage(&self) -> String {
        msg!(pricing.not_enough_banknotes; self.language_id()).into()
    }
    pub(crate) fn charge_cash(&mut self, cash: i64) -> Result<(), String> {
        if cash < 0 || cash >= i32::MAX as i64 {
            return Err("Invalid cash price".into());
        }
        if self.resources["realMoney"] < cash {
            return Err(self.banknote_shortage());
        }
        adjust(&mut self.resources, "realMoney", -cash)?;
        let s = self.systems.as_mut().ok_or("Missing free cash state")?;
        s.set(
            "realMoneyFree".into(),
            (s.integer("realMoneyFree") - cash).max(0),
        );
        Ok(())
    }
    /// ResearchDialogUnit::buyItem buys ONE, not the whole missing quantity.
    pub fn buy_material(
        &self,
        scene: &Scene,
        id: u32,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let cash = material_price(scene, id)?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        next.charge_cash(cash)?;
        let gained = next.add_special_item(id, 1)?;
        let gains = BTreeMap::from([("realMoney".into(), -cash), (format!("item:{id}"), gained)]);
        next.building_receipt(
            now,
            &format!("inventory:{id}"),
            id,
            EventKind::MaterialBuy,
            gains,
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            format_msg!(
                inventory.purchased,
                self.language_id(),
                scene.item_name(id, msg!(pricing.material; self.language_id()))
            ),
        ))
    }
    pub fn validate_purchases(&self, scene: &Scene) -> Result<(), String> {
        self.validate_building_topups(scene)?;
        self.validate_production_topups(scene)?;
        self.validate_resource_speedups(scene)?;
        self.validate_production_speedups(scene)?;
        self.validate_construction_speedups(scene)?;
        for a in self.actions.of_kind("material_buy") {
            check_material(a.recipe)?;
            let price = crate::production::order::resolve(a)?.material_price(a.recipe)?;
            if a.uid != format!("inventory:{}", a.recipe)
                || a.gains
                    != BTreeMap::from([
                        ("realMoney".into(), -price),
                        (format!("item:{}", a.recipe), 1),
                    ])
                || !a.entropy.is_empty()
            {
                return Err("Invalid material purchase receipt".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linear_curve() -> Config {
        Config {
            resources: ["playMoney", "fuel", "iron"]
                .into_iter()
                .map(|name| {
                    (
                        name.into(),
                        ResourcePrice {
                            quantity: 1,
                            price_real: 1,
                        },
                    )
                })
                .collect(),
            time_power_bits: 1f32.to_bits(),
            time_multiplier_bits: 1f32.to_bits(),
            time_subtrahend_bits: 0f32.to_bits(),
        }
    }

    #[test]
    fn alternate_curve_accepts_the_last_free_second_and_charges_the_next_one() {
        let config = linear_curve();
        config.validate().unwrap();
        let boundary = i64::from(tuning::SPEEDUP_FREE_MINUTES) * 60;
        assert_eq!(config.time(boundary - 1).unwrap(), 0);
        assert_eq!(config.time(boundary).unwrap(), 0);
        assert!(config.time(boundary + 1).unwrap() > 0);
    }

    #[test]
    fn invalid_curve_or_resource_denominator_is_rejected_before_an_order() {
        for power in [f32::NAN, f32::INFINITY, 0., -1.] {
            let mut config = linear_curve();
            config.time_power_bits = power.to_bits();
            assert!(config.validate().is_err());
        }
        let mut config = linear_curve();
        config.time_multiplier_bits = f32::MAX.to_bits();
        assert!(config.validate().is_err());
        let mut config = linear_curve();
        config.time_subtrahend_bits = f32::MAX.to_bits();
        assert!(config.validate().is_err());
        let mut config = linear_curve();
        config.resources.get_mut("fuel").unwrap().price_real = 0;
        assert!(config.validate().is_err());
    }
}
