//! Original Landscape/BuyEarthDialog purchase; no network or source-save writes.
use crate::{
    Scene,
    production::{State, adjust},
    world::expansion_position,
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
impl Payment {
    fn from_receipt(kind: &str) -> Option<(Self, bool)> {
        let (kind, discounted) = kind
            .strip_suffix("_v2")
            .map_or((kind, false), |old| (old, true));
        let payment = match kind {
            "land_buy_coins" => Self::Coins,
            "land_buy_cash" => Self::Cash,
            "land_buy_shortfall" => Self::MissingCoins,
            _ => return None,
        };
        Some((payment, discounted))
    }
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
        discounted: bool,
    ) -> Result<(i64, i64), String> {
        let cash = *self
            .prices
            .get(&id)
            .ok_or("В исходнике нет цены этого участка")?;
        let coins = pricing.from_cash("playMoney", cash)?;
        Ok(if discounted {
            ((cash + 1) / 2, (coins + 1) / 2)
        } else {
            (cash, coins)
        })
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.prices.len() > 512
            || self.available.len() > 512
            || self.fog.iter().any(|n| !(-128..=256).contains(n))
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
        let Ok([x, y]) = expansion_position(id as i32) else {
            return false;
        };
        let [fx, fy, fw, fh] = self.fog;
        (1..=15).contains(&x)
            && (1..=15).contains(&y)
            && self.available.contains(&id)
            && self.prices.contains_key(&id)
            && !owned.contains_key(&id.to_string())
            && (fx..fx + fw).contains(&(6 * x + 19))
            && (fy..fy + fh).contains(&(6 * y + 19))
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
    pub fn compensable_land_purchases(&self) -> u32 {
        // The base starts with five plots. The first purchase is the quest's
        // sixth plot, regardless of which adjacent plot the player chose.
        self.actions
            .iter()
            .filter(|action| {
                Payment::from_receipt(&action.kind).is_some_and(|(_, discounted)| !discounted)
            })
            .count()
            .saturating_sub(1) as u32
    }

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
            "land_compensation",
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
        let tile = [(cell[0] / 6.).floor() as i32, (cell[1] / 6.).floor() as i32];
        self.available_expansions(scene)
            .into_iter()
            .find(|id| expansion_position(*id as i32).ok() == Some(tile))
    }
    pub fn expansion_quote(&self, scene: &Scene, id: u32) -> Result<Quote, String> {
        if self.mission.is_some() && !self.mission_paused() {
            return Err("Сначала вернись на базу".into());
        }
        let c = scene
            .expansions
            .as_ref()
            .ok_or("Missing expansion catalog")?;
        if !c.candidate(id, self.owned_land()?) {
            return Err("Этот участок недоступен".into());
        }
        let p = scene.pricing.as_ref().ok_or("Missing original prices")?;
        let (cash, coins) = c.cost(p, id, true)?;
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
            return Err("Часы переведены назад".into());
        }
        let mut next = self.clone();
        let mut gains = BTreeMap::new();
        let kind = match payment {
            Payment::Coins => {
                adjust(&mut next.resources, "playMoney", -quote.coins)?;
                gains.insert("playMoney".into(), -quote.coins);
                "land_buy_coins_v2"
            }
            Payment::Cash => {
                next.charge_cash(quote.cash)?;
                gains.insert("realMoney".into(), -quote.cash);
                "land_buy_cash_v2"
            }
            Payment::MissingCoins => {
                if quote.missing == 0 {
                    return Err("Ресурсов уже достаточно; выбери покупку за монеты".into());
                }
                next.charge_cash(quote.topup)?;
                let used = self.resources["playMoney"];
                adjust(&mut next.resources, "playMoney", -used)?;
                gains.insert("playMoney".into(), -used);
                gains.insert("realMoney".into(), -quote.topup);
                "land_buy_shortfall_v2"
            }
        };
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
        next.building_receipt(now, &format!("expansion:{id}"), id, kind, gains, vec![])?;
        next.validate(scene)?;
        Ok((next, "Территория базы расширена".into()))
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
        let prices = scene.pricing.as_ref().ok_or("Missing prices")?;
        for a in self
            .actions
            .iter()
            .filter(|a| a.kind.starts_with("land_buy_"))
        {
            let id = a.recipe;
            if !c.candidate(id, &owned)
                || a.uid != format!("expansion:{id}")
                || !a.entropy.is_empty()
                || a.shop.is_some()
                || a.source.is_some()
                || !a.quest_events_pending.is_empty()
            {
                return Err("Invalid land receipt".into());
            }
            let (payment, discounted) =
                Payment::from_receipt(&a.kind).ok_or("Unknown land purchase")?;
            let (cash, coins) = c.cost(prices, id, discounted)?;
            let expected = match payment {
                Payment::Cash => BTreeMap::from([("realMoney".into(), -cash)]),
                Payment::Coins => BTreeMap::from([("playMoney".into(), -coins)]),
                Payment::MissingCoins => {
                    let used = a
                        .gains
                        .get("playMoney")
                        .and_then(|debit| debit.checked_neg())
                        .ok_or("Missing land coin debit")?;
                    if used < 0 || used >= coins {
                        return Err("Invalid land shortfall".into());
                    }
                    BTreeMap::from([
                        ("playMoney".into(), -used),
                        (
                            "realMoney".into(),
                            -prices.resource("playMoney", coins - used)?,
                        ),
                    ])
                }
            };
            if a.gains != expected {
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

/// SceneMain.isEarthOwned uses 6x6 cells at archived coordinate offset16.
pub fn owns_point(state: &State, x: i32, y: i32) -> bool {
    state.owned_land().is_ok_and(|owned| {
        owned
            .keys()
            .filter_map(|k| {
                k.parse::<i32>()
                    .ok()
                    .and_then(|n| expansion_position(n).ok())
            })
            .any(|[a, b]| (6 * a..6 * a + 6).contains(&x) && (6 * b..6 * b + 6).contains(&y))
    })
}
