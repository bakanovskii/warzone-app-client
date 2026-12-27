//! Foreign Ministry consumables from the OK special_items.xml.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{State, adjust, number},
};

pub use crate::tuning::facility::FOREIGN_MINISTRY as MID;
/// Item, duration in hours, price in banknotes. Never accept duration or price from the network.
pub const OFFERS: [(u32, i64, i64); 4] = {
    use crate::tuning::{
        ATTACK_COOLDOWN_MS, DEFENCE_TRUCE_SECONDS, REVENGE_WINDOW_MS, TRUCE_HOURS, TRUCE_PRICES,
    };
    assert!(DEFENCE_TRUCE_SECONDS > 0 && DEFENCE_TRUCE_SECONDS % 3600 == 0);
    assert!(REVENGE_WINDOW_MS > 0 && REVENGE_WINDOW_MS % 3_600_000 == 0);
    assert!(ATTACK_COOLDOWN_MS > 0);
    let mut offers = [(0, 0, 0); 4];
    let mut i = 0;
    while i < offers.len() {
        let hours = TRUCE_HOURS[i];
        let price = TRUCE_PRICES[i];
        assert!(hours > 0 && hours <= i64::MAX / 3600 && price > 0 && price < i32::MAX as i64);
        offers[i] = (4579 + i as u32, hours, price);
        i += 1;
    }
    offers
};

impl State {
    pub fn truce_until(&self) -> i64 {
        self.systems.as_ref().map_or(0, |p| p.integer("truceUntil"))
    }

    pub fn mid_uid(&self, scene: &Scene) -> Option<&str> {
        scene.construction.as_ref()?.buildings.get(&MID)?;
        self.entities.iter().find_map(|(uid, e)| {
            (e["type"] == MID
                && number(e, "state") == 3
                && e["isDeleted"] != true
                && e["isInBattle"] != true
                && !self.construction_pending(scene, uid))
            .then_some(uid.as_str())
        })
    }

    pub fn truce(
        &self,
        scene: &Scene,
        item: u32,
        use_item: bool,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let text = |ru, en| if self.language_id() == 1 { ru } else { en };
        let uid = self.mid_uid(scene).ok_or(text(
            msg!(ui.build_the_foreign_ministry_first, ru),
            msg!(ui.build_the_foreign_ministry_first, en),
        ))?;
        let &(_, hours, price) = OFFERS
            .iter()
            .find(|t| t.0 == item)
            .ok_or("Unknown truce item")?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time
            || self
                .mission
                .as_ref()
                .is_some_and(|s| s.battle.mission == crate::online::RAID)
        {
            return Err(text(
                msg!(truce.truce_unavailable_right_now, ru),
                msg!(truce.truce_unavailable_right_now, en),
            )
            .into());
        }
        let owned = self.inventory.get(&item.to_string()).copied().unwrap_or(0) > 0;
        if owned != use_item {
            return Err(text(
                msg!(truce.check_your_truce_inventory, ru),
                msg!(truce.check_your_truce_inventory, en),
            )
            .into());
        }
        let mut next = self.clone();
        let sys = next.systems.as_mut().ok_or("Missing preferences")?;
        let (kind, message) = if use_item {
            let end = self
                .truce_until()
                .max(now)
                .checked_add(hours * 3600)
                .ok_or("Truce overflow")?;
            sys.set("truceUntil".into(), end);
            next.add_special_item(item, -1)?;
            (
                EventKind::TruceUse,
                text(msg!(truce.truce_active, ru), msg!(truce.truce_active, en)),
            )
        } else {
            if self.resources.get("realMoney").copied().unwrap_or(0) < price {
                return Err(text(
                    msg!(pricing.not_enough_banknotes, ru),
                    msg!(pricing.not_enough_banknotes, en),
                )
                .into());
            }
            adjust(&mut next.resources, "realMoney", -price)?;
            sys.set(
                "realMoneyFree".into(),
                (sys.integer("realMoneyFree") - price).max(0),
            );
            next.add_special_item(item, 1)?;
            (
                EventKind::TruceBuy,
                text(
                    msg!(truce.truce_purchased, ru),
                    msg!(truce.truce_purchased, en),
                ),
            )
        };
        next.building_receipt(now, uid, item, kind, Default::default(), vec![])?;
        next.validate(scene)?;
        Ok((next, message.into()))
    }
}
