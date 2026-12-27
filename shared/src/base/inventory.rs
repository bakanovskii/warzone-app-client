//! SpecialItems/UserProfile inventory and ShopDialog's immediate resource packs.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{State, adjust},
    systems::SpecialItem,
};
use std::collections::BTreeMap;

// Flash special_items.xml uses 4000 for a full refill and 4008 for a small can.
pub const FULL_ENERGY: u32 = 4000;
pub const SMALL_ENERGY: u32 = 4008;
pub use crate::tuning::SMALL_REFILL;
const _: () = assert!(SMALL_REFILL > 0 && SMALL_REFILL < i32::MAX as i64);

impl State {
    /// Spending a stored can is independent of buying an immediate refill in the shop.
    /// The caller can choose only the item ID, never the amount or the timer.
    pub fn use_energy_can(
        &self,
        scene: &Scene,
        item: u32,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let text = |ru, en| if self.language_id() == 1 { ru } else { en };
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time || (self.mission.is_some() && !self.mission_paused()) {
            return Err(text(
                msg!(inventory.energy_can_unavailable, ru),
                msg!(inventory.energy_can_unavailable, en),
            )
            .into());
        }
        self.consume_energy_can(scene, item, now)
    }

    /// The caller checks whether the player is on the base or in a live battle
    /// and supplies the validated profile clock. No currency fallback on failure.
    pub(crate) fn consume_energy_can(
        &self,
        scene: &Scene,
        item: u32,
        now: i64,
    ) -> Result<(Self, String), String> {
        let text = |ru, en| if self.language_id() == 1 { ru } else { en };
        if !matches!(item, FULL_ENERGY | SMALL_ENERGY)
            || self.inventory.get(&item.to_string()).copied().unwrap_or(0) <= 0
        {
            return Err(text(
                msg!(inventory.no_such_energy_can_in_inventory, ru),
                msg!(inventory.no_such_energy_can_in_inventory, en),
            )
            .into());
        }
        let mut recharge = self.recharge(scene, now);
        if recharge.missing <= 0 {
            return Err(text(
                msg!(inventory.energy_is_already_full, ru),
                msg!(inventory.energy_is_already_full, en),
            )
            .into());
        }
        let mut next = self.clone();
        let sys = next.systems.as_mut().ok_or("Missing energy state")?;
        let amount = if item == SMALL_ENERGY {
            recharge.missing.min(SMALL_REFILL)
        } else {
            recharge.missing
        };
        recharge.missing -= amount;
        let end = recharge.deadline(now)?;
        sys.set("energyTime".into(), end);
        next.add_special_item(item, -1)?;
        next.building_receipt(
            now,
            &format!("inventory:{item}"),
            item,
            EventKind::EnergyCanUse,
            BTreeMap::from([("energy".into(), amount)]),
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            format!(
                "+{amount} {}",
                text(msg!(inventory.energy, ru), msg!(inventory.energy, en))
            ),
        ))
    }

    /// addSpecialItem:quantity: initializes an ABSENT key to literal "1", even
    /// for quantity >1. Retain that original behavior, verified at0x33b6c.
    pub fn add_special_item(&mut self, id: u32, delta: i64) -> Result<i64, String> {
        let key = id.to_string();
        let old = self.inventory.get(&key).copied();
        let new = if let Some(n) = old {
            n.checked_add(delta).ok_or("Inventory overflow")?.max(0)
        } else {
            1
        };
        if new >= i32::MAX as i64 {
            return Err("Inventory quantity outside supported range".into());
        }
        self.inventory.insert(key, new);
        Ok(new - old.unwrap_or(0))
    }
    pub fn shop_items<'a>(&self, scene: &'a Scene) -> Vec<&'a SpecialItem> {
        let mut items: Vec<_> = scene
            .progression
            .as_ref()
            .map(|c| {
                c.special_items
                    .values()
                    .filter(|i| !i.outputs.is_empty() && !i.cost.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        items.sort_by_key(|i| (i.order, i.id));
        items
    }
    pub fn buy_special(&self, scene: &Scene, id: u32, wall: i64) -> Result<(Self, String), String> {
        let item = self
            .shop_items(scene)
            .into_iter()
            .find(|i| i.id == id)
            .ok_or(msg!(inventory.this_item_is_not_in_the_resource; self.language_id()))?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        if id == FULL_ENERGY && self.energy(scene, now) == self.max_energy(scene) {
            return Err(msg!(inventory.energy_is_already_full, ru).into());
        }
        let mut next = self.clone();
        let mut gains = BTreeMap::new();
        for (key, price) in &item.cost {
            if *price < 0 || !["realMoney", "playMoney", "fuel", "iron"].contains(&key.as_str()) {
                return Err(msg!(inventory.unsupported_item_price; self.language_id()).into());
            }
            if next.resources.get(key).copied().unwrap_or(0) < *price {
                return Err(
                    msg!(inventory.not_enough_resources_for_purchase; self.language_id()).into(),
                );
            }
            adjust(&mut next.resources, key, -price)?;
            if key == "realMoney" {
                let sys = next.systems.as_mut().ok_or("Missing free cash state")?;
                sys.set(
                    "realMoneyFree".into(),
                    (sys.integer("realMoneyFree") - price).max(0),
                );
            }
        }
        // ShopDialog's resource packs do NOT enforce production storage caps.
        // They apply immediately and are never stored as consumable inventory.
        for award in &item.outputs {
            next.award(award, scene, now, &mut gains)?;
        }
        next.building_receipt(
            now,
            &format!("shop:{id}"),
            id,
            EventKind::ShopBuy,
            gains,
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            format_msg!(
                inventory.purchased,
                self.language_id(),
                item.display_name(scene)
            ),
        ))
    }
}

impl State {
    pub fn needs_recipe_unlock(&self, scene: &Scene, recipe: u32) -> bool {
        scene
            .economy
            .as_ref()
            .and_then(|c| c.recipes.get(&recipe))
            .is_some_and(|r| self.resources["level"] < r.min_level)
            && !self.resource_recipe_unlocked(recipe)
    }
    pub fn unlock_recipe(
        &self,
        scene: &Scene,
        uid: &str,
        recipe: u32,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let config = scene.economy.as_ref().ok_or("Missing recipes")?;
        let e = self
            .entities
            .get(uid)
            .ok_or(msg!(inventory.building_not_found; self.language_id()))?;
        let r = config
            .recipes
            .get(&recipe)
            .ok_or(msg!(inventory.recipe_not_found; self.language_id()))?;
        if crate::production::number(e, "state") != 3
            || e["isDeleted"] == true
            || crate::production::number(e, "productionType") != 0
            || !config
                .buildings
                .get(&(crate::production::number(e, "type") as u32))
                .is_some_and(|b| b.recipes.contains(&recipe))
        {
            return Err(msg!(inventory.cannot_unlock_recipe; self.language_id()).into());
        }
        if !self.needs_recipe_unlock(scene, recipe) {
            return Err(msg!(inventory.recipe_already_available; self.language_id()).into());
        }
        let price = r
            .unlock_price
            .filter(|n| *n >= 0)
            .ok_or(msg!(inventory.missing_unlock_price; self.language_id()))?;
        if self.resources["realMoney"] < price {
            return Err(msg!(inventory.not_enough_cash; self.language_id()).into());
        }
        let now = self.clock(config, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        adjust(&mut next.resources, "realMoney", -price)?;
        let sys = next.systems.as_mut().ok_or("Missing recipe state")?;
        sys.set(
            "realMoneyFree".into(),
            (sys.integer("realMoneyFree") - price).max(0),
        );
        let original = crate::balance::source_recipe(recipe);
        sys.preferences
            .insert(format!("RecipeUnlock-{original}"), true.into());
        next.building_receipt(
            now,
            uid,
            recipe,
            EventKind::RecipeUnlock,
            BTreeMap::from([("realMoney".into(), -price)]),
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            msg!(inventory.recipe_unlocked_and_saved; self.language_id()).into(),
        ))
    }
}
