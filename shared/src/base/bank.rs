//! Explicit offline bank catalog. Artwork/localized names are original; free
//! quantities are for the user's local game, never an emulated App Store sale.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{State, adjust},
    tuning::OFFLINE_BANK_CASH,
};
use std::collections::BTreeMap;
#[derive(Clone, Copy)]
pub struct Offer {
    pub id: u32,
    pub cash: i64,
}
const CATALOG_START: usize = OFFLINE_BANK_CASH.len() - 5;
pub const OFFERS: [Offer; 5] = {
    assert!(OFFLINE_BANK_CASH.len() >= 5 && OFFLINE_BANK_CASH.len().is_multiple_of(5));
    let mut offers = [Offer { id: 0, cash: 0 }; 5];
    let mut i = 0;
    while i < offers.len() {
        let cash = OFFLINE_BANK_CASH[CATALOG_START + i];
        assert!(cash > 0 && cash < i32::MAX as i64);
        offers[i] = Offer {
            id: i as u32 + 1,
            cash,
        };
        i += 1;
    }
    offers
};
pub fn offer(id: u32) -> Option<&'static Offer> {
    OFFERS.iter().find(|o| o.id == id)
}
pub fn available(scene: &Scene) -> bool {
    matches!(
        scene.provenance["local_bank"]["format"].as_str(),
        Some("warzone-local-free-bank-v1" | "warzone-local-free-bank-v2")
    ) && scene.interface.as_ref().is_some_and(|c| {
        OFFERS
            .iter()
            .all(|o| c.symbols.contains_key(&format!("bank_cash_{}", o.id)))
    })
}
impl State {
    pub fn claim_bank_offer(
        &self,
        scene: &Scene,
        id: u32,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let o = offer(id).ok_or(msg!(bank.bank_offer_not_found; self.language_id()))?;
        if !available(scene) {
            return Err(msg!(bank.the_bank_requires_a_new_asset_pack; self.language_id()).into());
        }
        if self.resources["realMoney"] >= i32::MAX as i64 - o.cash {
            return Err(msg!(bank.banknote_balance_limit_reached; self.language_id()).into());
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        adjust(&mut next.resources, "realMoney", o.cash)?;
        let prefs = next.systems.as_mut().ok_or("Missing native preferences")?;
        let free = prefs
            .integer("realMoneyFree")
            .checked_add(o.cash)
            .filter(|n| *n < i32::MAX as i64)
            .ok_or("Free cash balance overflow")?;
        prefs.set("realMoneyFree".into(), free);
        // Each published row keeps its own IDs, including on old saves.
        let receipt = id + CATALOG_START as u32;
        next.building_receipt(
            now,
            &format!("local-bank:cash:{receipt}"),
            receipt,
            EventKind::BankFree,
            BTreeMap::from([("realMoney".into(), o.cash)]),
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            format_msg!(bank.received_banknotes, self.language_id(), o.cash),
        ))
    }
    pub(crate) fn validate_bank(&self) -> Result<(), String> {
        for a in self
            .actions
            .of_kind("bank_free")
            .filter(|a| a.kind == "bank_free")
        {
            let cash = a
                .recipe
                .checked_sub(1)
                .and_then(|i| OFFLINE_BANK_CASH.get(i as usize).copied())
                .ok_or("Unknown local bank offer")?;
            if a.uid != format!("local-bank:cash:{}", a.recipe)
                || a.gains != BTreeMap::from([("realMoney".into(), cash)])
                || !a.entropy.is_empty()
                || a.shop.is_some()
                || a.source.is_some()
                || a.at_ms.is_some()
                || !a.quest_events_pending.is_empty()
            {
                return Err("Invalid local bank receipt".into());
            }
        }
        Ok(())
    }
}
