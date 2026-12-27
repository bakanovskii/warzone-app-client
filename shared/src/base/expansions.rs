//! Original Landscape/BuyEarthDialog purchase; no network or source-save writes.
use crate::production::EventKind;
use crate::{
    Scene,
    battle::{GRID, OFFSET},
    production::{Action, State, adjust, order},
    tuning::{PLOT_PAYMENT_HISTORY, PLOT_PAYMENT_PERCENT},
    world::{PLOT_SIDE, expansion_position, plot_center},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub prices: BTreeMap<u32, i64>,
    pub available: BTreeSet<u32>,
    pub fog: [i32; 4],
}
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Payment {
    Coins,
    Cash,
    MissingCoins,
}
#[derive(Clone, Copy)]
enum Tariff {
    Original,
    V2,
    Configured,
}
impl Tariff {
    fn rates(self) -> impl Iterator<Item = i64> {
        // Original and v2 receipts can only match their own price. A v3
        // receipt stores the exact debit and must match a published rate.
        let fixed = match self {
            Self::Original => Some(100),
            Self::V2 => Some(PLOT_PAYMENT_HISTORY[0]),
            Self::Configured => None,
        };
        fixed.into_iter().chain(
            PLOT_PAYMENT_HISTORY[1..]
                .iter()
                .copied()
                .chain([PLOT_PAYMENT_PERCENT])
                .filter(move |&n| fixed.is_none() && n != PLOT_PAYMENT_HISTORY[0]),
        )
    }
}
impl Payment {
    fn from_receipt(kind: &str) -> Option<(Self, Tariff)> {
        let (kind, tariff) = if let Some(prefix) = kind.strip_suffix("_v3") {
            (prefix, Tariff::Configured)
        } else if let Some(prefix) = kind.strip_suffix("_v2") {
            (prefix, Tariff::V2)
        } else {
            (kind, Tariff::Original)
        };
        let payment = match kind {
            "land_buy_coins" => Self::Coins,
            "land_buy_cash" => Self::Cash,
            "land_buy_shortfall" => Self::MissingCoins,
            _ => return None,
        };
        Some((payment, tariff))
    }

    fn event(self) -> EventKind {
        match (self, PLOT_PAYMENT_PERCENT == PLOT_PAYMENT_HISTORY[0]) {
            (Self::Coins, true) => EventKind::LandBuyCoinsV2,
            (Self::Cash, true) => EventKind::LandBuyCashV2,
            (Self::MissingCoins, true) => EventKind::LandBuyShortfallV2,
            (Self::Coins, false) => EventKind::LandBuyCoinsV3,
            (Self::Cash, false) => EventKind::LandBuyCashV3,
            (Self::MissingCoins, false) => EventKind::LandBuyShortfallV3,
        }
    }

    fn matches_debit(
        self,
        receipt: &Action,
        pricing: &crate::pricing::ResourcePrice,
        (cash, coins): (i64, i64),
    ) -> Result<bool, String> {
        let gains = &receipt.gains;
        Ok(match self {
            Self::Cash => gains.len() == 1 && gains.get("realMoney") == Some(&-cash),
            Self::Coins => gains.len() == 1 && gains.get("playMoney") == Some(&-coins),
            Self::MissingCoins => {
                let used = gains
                    .get("playMoney")
                    .and_then(|debit| debit.checked_neg())
                    .ok_or("Missing land coin debit")?;
                gains.len() == 2
                    && (0..coins).contains(&used)
                    && gains.get("realMoney") == Some(&-pricing.cash_for_units(coins - used)?)
            }
        })
    }
}

pub(crate) fn versioned_purchase(kind: &str) -> bool {
    matches!(
        Payment::from_receipt(kind),
        Some((_, Tariff::V2 | Tariff::Configured))
    )
}

pub fn is_purchase(kind: &str) -> bool {
    Payment::from_receipt(kind).is_some()
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct LandCompensation {
    pub plots: u32,
}
impl LandCompensation {
    pub fn coins(self) -> i64 {
        i64::from(self.plots) * 10_000
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub coins: i64,
    pub cash: i64,
    pub missing: i64,
    pub topup: i64,
}
impl Config {
    fn cost(
        &self,
        pricing: &crate::pricing::Config,
        id: u32,
        percent: i64,
    ) -> Result<(i64, i64), String> {
        let cash = *self
            .prices
            .get(&id)
            .ok_or(msg!(expansions.no_original_price_for_this_plot, ru))?;
        let rate = pricing
            .resources
            .get("playMoney")
            .ok_or("Missing conversion resource")?;
        Self::discounted(rate, cash, percent)
    }
    fn discounted(
        rate: &crate::pricing::ResourcePrice,
        cash: i64,
        percent: i64,
    ) -> Result<(i64, i64), String> {
        let coins = rate.units_for_cash(cash)?;
        // The conversion precedes the discount. Rounding the cash price
        // before conversion changes the coin amount on odd-priced parcels.
        let pay = |amount: i64| (amount * percent + 99) / 100;
        Ok((pay(cash), pay(coins)))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.prices.len() > 512
            || self.available.len() > 512
            || self.fog.iter().any(|n| !(-GRID..=2 * GRID).contains(n))
            || self.fog[2] <= 0
            || self.fog[3] <= 0
        {
            return Err("Invalid expansion catalog".into());
        }
        for (id, cash) in &self.prices {
            expansion_position(*id as i32)?;
            if !(0..i32::MAX as i64).contains(cash) {
                return Err("Invalid expansion price".into());
            }
        }
        for id in &self.available {
            expansion_position(*id as i32)?;
        }
        Ok(())
    }
    fn candidate(&self, id: u32, owned: &Map<String, Value>) -> bool {
        self.available.contains(&id) && self.prices.contains_key(&id) && self.connected(id, owned)
    }
    fn connected(&self, id: u32, owned: &Map<String, Value>) -> bool {
        let Ok([x, y]) = expansion_position(id as i32) else {
            return false;
        };
        let [fx, fy, fw, fh] = self.fog;
        let [cx, cy] = plot_center([x, y]);
        // The source excludes the zero row and column of the unpadded map.
        let interior = 1..(GRID - 2 * OFFSET) / PLOT_SIDE;
        interior.contains(&x)
            && interior.contains(&y)
            && !owned.contains_key(&id.to_string())
            && (fx..fx + fw).contains(&(cx + OFFSET))
            && (fy..fy + fh).contains(&(cy + OFFSET))
            && owned
                .keys()
                .filter_map(|k| {
                    k.parse::<i32>()
                        .ok()
                        .and_then(|n| expansion_position(n).ok())
                })
                .any(|[a, b]| (a - x).abs() + (b - y).abs() == 1)
    }
}
impl State {
    pub fn grant_land_compensation(
        &mut self,
        scene: &Scene,
        wall: i64,
        grant: LandCompensation,
    ) -> Result<bool, String> {
        if !(1..=512).contains(&grant.plots) {
            return Err("Invalid compensated plot count".into());
        }
        let coins = grant.coins();
        let balance = *self
            .resources
            .get("playMoney")
            .ok_or("Missing coin balance")?;
        if balance >= i64::from(i32::MAX) - coins {
            return Ok(false);
        }
        let now = self
            .clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?
            .max(self.last_action_time);
        adjust(&mut self.resources, "playMoney", coins)?;
        self.building_receipt(
            now,
            "land_compensation",
            grant.plots,
            EventKind::LandCompensation,
            BTreeMap::from([("playMoney".into(), coins)]),
            vec![],
        )?;
        Ok(true)
    }

    fn owned_land(&self) -> Result<&Map<String, Value>, String> {
        self.systems
            .as_ref()
            .and_then(|s| s.preferences.get("expansionsMap"))
            .and_then(Value::as_object)
            .ok_or_else(|| "Missing owned land".into())
    }
    pub fn owned_plots(&self) -> Result<Vec<[i32; 2]>, String> {
        self.owned_land()?
            .keys()
            .map(|id| expansion_position(id.parse().map_err(|_| "Invalid expansion key")?))
            .collect()
    }
    pub fn available_expansions(&self, scene: &Scene) -> Vec<u32> {
        let Some(c) = &scene.expansions else {
            return vec![];
        };
        let Ok(owned) = self.owned_land() else {
            return vec![];
        };
        c.prices
            .keys()
            .copied()
            .filter(|id| c.candidate(*id, owned))
            .collect()
    }
    pub fn expansion_at(
        &self,
        scene: &Scene,
        camera: &crate::Camera,
        point: [f64; 2],
    ) -> Option<u32> {
        let world = camera.world(point);
        let cell = scene.projection.inverse(world[0], world[1]);
        let tile = cell.map(|v| (v / f64::from(PLOT_SIDE)).floor() as i32);
        self.available_expansions(scene)
            .into_iter()
            .find(|id| expansion_position(*id as i32).ok() == Some(tile))
    }
    pub fn expansion_quote(&self, scene: &Scene, id: u32) -> Result<Quote, String> {
        if self.mission.is_some() && !self.mission_paused() {
            return Err(msg!(expansions.return_to_your_base_first; self.language_id()).into());
        }
        let c = scene
            .expansions
            .as_ref()
            .ok_or("Missing expansion catalog")?;
        if !c.candidate(id, self.owned_land()?) {
            return Err(msg!(expansions.this_plot_is_unavailable; self.language_id()).into());
        }
        let p = scene.pricing.as_ref().ok_or("Missing original prices")?;
        let (cash, coins) = c.cost(p, id, PLOT_PAYMENT_PERCENT)?;
        let missing = (coins - self.resources["playMoney"]).max(0);
        Ok(Quote {
            coins,
            cash,
            missing,
            topup: p.resource("playMoney", missing)?,
        })
    }
    pub fn buy_expansion(
        &self,
        scene: &Scene,
        id: u32,
        payment: Payment,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let quote = self.expansion_quote(scene, id)?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        let mut gains = BTreeMap::new();
        match payment {
            Payment::Coins => {
                adjust(&mut next.resources, "playMoney", -quote.coins)?;
                gains.insert("playMoney".into(), -quote.coins);
            }
            Payment::Cash => {
                next.charge_cash(quote.cash)?;
                gains.insert("realMoney".into(), -quote.cash);
            }
            Payment::MissingCoins => {
                if quote.missing == 0 {
                    return Err(msg!(expansions.enough_coins; self.language_id()).into());
                }
                next.charge_cash(quote.topup)?;
                let used = self.resources["playMoney"];
                adjust(&mut next.resources, "playMoney", -used)?;
                gains.insert("playMoney".into(), -used);
                gains.insert("realMoney".into(), -quote.topup);
            }
        }
        let systems = next.systems.as_mut().ok_or("Missing preferences")?;
        systems
            .preferences
            .get_mut("expansionsMap")
            .and_then(Value::as_object_mut)
            .ok_or("Missing land map")?
            .insert(id.to_string(), 1.into());
        systems.achievement("buy_expansions", 1, false);
        if let Some(c) = &scene.progression {
            systems.event(c, next.resources["level"], 6, 0)?;
        }
        next.building_receipt(
            now,
            &format!("expansion:{id}"),
            id,
            payment.event(),
            gains,
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            msg!(expansions.base_expanded; self.language_id()).into(),
        ))
    }
    pub fn validate_expansions(&self, scene: &Scene) -> Result<(), String> {
        let Some(c) = &scene.expansions else {
            return Ok(());
        };
        let mut owned = scene
            .progression
            .as_ref()
            .and_then(|p| p.seed_preferences.get("expansionsMap"))
            .and_then(Value::as_object)
            .ok_or("Missing seed land")?
            .clone();
        for a in self
            .actions
            .iter()
            .filter(|a| a.kind.starts_with("land_buy_"))
        {
            let id = a.recipe;
            if !c.connected(id, &owned)
                || a.uid != format!("expansion:{id}")
                || !a.entropy.is_empty()
                || a.shop.is_some()
                || a.source.is_some()
                || !a.quest_events_pending.is_empty()
            {
                return Err("Invalid land receipt".into());
            }
            let (payment, tariff) =
                Payment::from_receipt(&a.kind).ok_or("Unknown land purchase")?;
            let terms = order::property(a)?;
            let cash = *terms
                .plots
                .get(&id)
                .ok_or("Missing historical land price")?;
            let check = |rate| {
                payment.matches_debit(
                    a,
                    &terms.coins,
                    Config::discounted(&terms.coins, cash, rate)?,
                )
            };
            let verified = if a.rules.is_some() {
                // A stamped purchase must match one exact percentage. Older
                // receipts carry only the amount and the payment generation.
                let percent = terms.plot_payment_percent;
                let compatible = match tariff {
                    Tariff::Original => false,
                    Tariff::V2 => percent == PLOT_PAYMENT_HISTORY[0],
                    Tariff::Configured => percent != PLOT_PAYMENT_HISTORY[0],
                };
                compatible && check(percent)?
            } else {
                let mut matched = false;
                for rate in tariff.rates() {
                    if check(rate)? {
                        matched = true;
                        break;
                    }
                }
                matched
            };
            if !verified {
                return Err("Invalid land cost receipt".into());
            }
            owned.insert(id.to_string(), 1.into());
        }
        if self.owned_land()? != &owned {
            return Err("Owned land differs from seed and purchase history".into());
        }
        Ok(())
    }
}

/// SceneMain.isEarthOwned checks a cell in unpadded map coordinates.
pub fn owns_point(state: &State, x: i32, y: i32) -> bool {
    let plot = [x.div_euclid(PLOT_SIDE), y.div_euclid(PLOT_SIDE)];
    state.owned_land().is_ok_and(|owned| {
        owned
            .keys()
            .filter_map(|k| {
                k.parse::<i32>()
                    .ok()
                    .and_then(|n| expansion_position(n).ok())
            })
            .any(|owned| owned == plot)
    })
}

#[cfg(test)]
mod tariff_tests {
    use super::*;

    #[test]
    fn connected_plots_use_the_padded_center_and_exclude_the_far_edge() {
        let owned = Map::from_iter([("387".into(), 1.into())]);
        let mut config = Config {
            available: BTreeSet::new(),
            prices: BTreeMap::new(),
            fog: [67, 61, 1, 1],
        };
        assert_eq!(expansion_position(444).unwrap(), [8, 7]);
        assert!(config.connected(444, &owned));
        config.fog = [66, 60, 1, 1];
        assert!(!config.connected(444, &owned));
        config.fog = [66, 60, 2, 2];
        assert!(config.connected(444, &owned));
        config.fog = [0, 0, 128, 128];
        let edge = Map::from_iter([("129".into(), 1.into())]);
        assert!(!config.connected(100, &edge));
        assert!(config.connected(162, &edge));
    }

    #[test]
    fn discounts_are_applied_to_converted_prices_and_receipts_keep_their_own_tariffs() {
        let mut scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let pricing = scene.pricing.as_ref().unwrap();
        let cfg = scene.expansions.as_mut().unwrap();
        cfg.prices.insert(71, 3);
        let coins = pricing.from_cash("playMoney", 3).unwrap();
        assert_eq!(cfg.cost(pricing, 71, 25).unwrap(), (1, (coins + 3) / 4));
        assert_eq!(cfg.cost(pricing, 71, 50).unwrap(), (2, (coins + 1) / 2));
        assert_eq!(cfg.cost(pricing, 71, 100).unwrap(), (3, coins));
        assert_eq!(Tariff::Original.rates().collect::<Vec<_>>(), [100]);
        assert_eq!(Tariff::V2.rates().collect::<Vec<_>>(), [50]);
        assert!(Tariff::Configured.rates().all(|n| n != 50));
        assert!(Payment::from_receipt("land_buy_cash_v3").is_some());
        assert!(Payment::from_receipt("land_buy_cash_v3_extra").is_none());
    }
}
