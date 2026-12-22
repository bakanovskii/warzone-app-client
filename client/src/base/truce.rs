//! Foreign Ministry consumables from the OK special_items.xml.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{State, adjust, number},
};

pub const MID: u32 = 1040;
/// Item, duration in hours, price in banknotes. Never accept duration or price from the network.
pub const OFFERS: [(u32, i64, i64); 4] =
    [(4579, 2, 1), (4580, 18, 9), (4581, 24, 12), (4582, 48, 20)];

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
            "Сначала построй МИД",
            "Build the Foreign Ministry first",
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
            return Err(text("Перемирие сейчас недоступно", "Truce unavailable right now").into());
        }
        let owned = self.inventory.get(&item.to_string()).copied().unwrap_or(0) > 0;
        if owned != use_item {
            return Err(text("Проверь запас перемирий", "Check your truce inventory").into());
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
                text("Перемирие действует", "Truce active"),
            )
        } else {
            if self.resources.get("realMoney").copied().unwrap_or(0) < price {
                return Err(text("Недостаточно банкнот", "Not enough banknotes").into());
            }
            adjust(&mut next.resources, "realMoney", -price)?;
            sys.set(
                "realMoneyFree".into(),
                (sys.integer("realMoneyFree") - price).max(0),
            );
            next.add_special_item(item, 1)?;
            (
                EventKind::TruceBuy,
                text("Перемирие куплено", "Truce purchased"),
            )
        };
        next.building_receipt(now, uid, item, kind, Default::default(), vec![])?;
        next.validate(scene)?;
        Ok((next, message.into()))
    }
}
