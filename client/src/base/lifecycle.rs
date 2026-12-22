//! SceneMain.onStartDelete/deleteItemConfirm and onBuildingRepair + 0x8fadc.
//! Deleted archives retain identity, position and production fields. No guest CPU.
use crate::production::EventKind;
use crate::{
    Scene,
    callback_clock::{CallbackTime, time},
    construction::Bonus,
    production::{State, adjust, number},
    systems::Award,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const DAMAGE: &str = EventKind::PvpBuildingDamage.as_str();
const REPAIR_START: &str = EventKind::BuildingRepairStart.as_str();
const REPAIR: &str = EventKind::BuildingRepair.as_str();
pub(crate) const REPAIR_MILLIS: i64 = 1000;

// Restrict new removals only. Historical sales and construction cancellations
// must remain valid when loading an existing profile.
pub(crate) fn permanent_facility(id: u32) -> bool {
    matches!(id, 1019 | 1020 | crate::unit_recovery::HOSPITAL)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub sales: BTreeMap<u32, i64>,
    pub repairs: BTreeMap<u32, Bonus>,
    #[serde(default)]
    pub prices: BTreeMap<u32, i64>,
}
impl State {
    fn sale_value(&self, c: &Config, id: u32) -> Result<i64, String> {
        let nominal = c
            .sales
            .get(&id)
            .copied()
            .ok_or("Продажа этого типа пока недоступна")?;
        let price = if let Some(p) = c.prices.get(&id) {
            // UserProfile.getGameConstantFloat reads the profile dictionary only.
            // ObjC nil.floatValue is zero; constants.xml is NOT a runtime fallback.
            let v = self
                .systems
                .as_ref()
                .and_then(|s| s.preferences.get("constants"))
                .and_then(|v| v.get("SELL_COEF"));
            let coefficient = match v {
                None | Some(serde_json::Value::Null) => 0.0,
                Some(serde_json::Value::Number(n)) => {
                    n.as_f64().ok_or("Invalid sale coefficient")?
                }
                Some(serde_json::Value::String(s)) => {
                    s.parse::<f64>().map_err(|_| "Invalid sale coefficient")?
                }
                _ => return Err("Invalid sale coefficient".into()),
            } as f32;
            let value = (*p as f32) * coefficient;
            if !value.is_finite() || value < 0.0 || value >= i32::MAX as f32 {
                return Err("Sale amount outside supported range".into());
            }
            value as i64
        } else {
            nominal
        };
        if price < 0 {
            return Err("Invalid sale price".into());
        }
        Ok(price)
    }
    pub fn sale_quote(&self, scene: &Scene, uid: &str) -> Result<i64, String> {
        if self.gathering(uid) {
            return Err("Дождись завершения сбора".into());
        }
        let v = self.entities.get(uid).ok_or("Объект не найден")?;
        if self.workshop_treating(scene, uid) {
            return Err("В здании восстанавливается отряд".into());
        }
        let id = number(v, "type") as u32;
        if v["isDeleted"] == true
            || v["isInBattle"] == true
            || self.unit_reserved_for_mission(uid)
            || permanent_facility(id)
            || [1000, 1026, 1027, 1028].contains(&id)
        {
            return Err("Этот объект нельзя продать".into());
        }
        self.sale_value(
            scene.lifecycle.as_ref().ok_or("Missing lifecycle rules")?,
            id,
        )
    }
    pub fn demolish(&self, scene: &Scene, uid: &str, wall: i64) -> Result<(Self, String), String> {
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err("Часы переведены назад".into());
        }
        let price = self.sale_quote(scene, uid)?;
        let id = number(&self.entities[uid], "type") as u32;
        let mut next = self.clone();
        next.entities.get_mut(uid).unwrap()["isDeleted"] = true.into();
        let mut gains = BTreeMap::new();
        if price != 0 {
            adjust(&mut next.resources, "playMoney", price)?;
            gains.insert("playMoney".into(), price);
        }
        if next.selected.as_deref() == Some(uid) {
            next.selected = None;
        }
        next.building_receipt(now, uid, id, EventKind::EntitySell, gains, vec![])?;
        next.validate(scene)?;
        Ok((next, format!("Объект продан · +{price} монет")))
    }
    pub fn repair_pending(&self, scene: &Scene, uid: &str) -> bool {
        self.entities.get(uid).is_some_and(|v| {
            v["isDeleted"] != true
                && v["isInBattle"] != true
                && number(v, "state") == 0
                && self.repair_started_ms(uid).is_none()
                && scene
                    .lifecycle
                    .as_ref()
                    .is_some_and(|c| c.repairs.contains_key(&(number(v, "type") as u32)))
        })
    }
    pub(crate) fn repair_started_ms(&self, uid: &str) -> Option<i64> {
        let started = self.actions.for_uid_kind(uid, REPAIR_START).next_back()?;
        self.actions
            .for_uid_kind(uid, REPAIR)
            .next_back()
            .is_none_or(|finished| finished.sequence < started.sequence)
            .then(|| time(started))
    }

    /// Identifies an unrepaired PvP ruin without changing its owner's archive.
    pub fn is_pvp_ruin(&self, uid: &str) -> bool {
        self.entities
            .get(uid)
            .is_some_and(|v| v["isDeleted"] != true && number(v, "state") == 0)
            && self.actions.for_uid_kind(uid, DAMAGE).next_back().is_some()
    }

    pub fn record_pvp_building_damage<'a>(
        &mut self,
        scene: &Scene,
        destroyed: impl IntoIterator<Item = (&'a str, u32)>,
        wall: i64,
    ) -> Result<bool, String> {
        let Some(rules) = &scene.lifecycle else {
            return Ok(false);
        };
        let clock = CallbackTime::seconds(self, scene, wall)?;
        let now = (clock.now_ms / 1000).max(self.last_action_time);
        let mut changed = false;
        for (uid, id) in destroyed {
            if !rules.repairs.contains_key(&id)
                || self.gathering(uid)
                || !self.entities.get(uid).is_some_and(|v| {
                    number(v, "type") == i64::from(id)
                        && matches!(number(v, "state"), 1..=3)
                        && v["isDeleted"] != true
                        && v["isInBattle"] != true
                })
            {
                continue;
            }
            self.entities.get_mut(uid).unwrap()["state"] = 0.into();
            self.building_receipt(
                now,
                uid,
                id,
                EventKind::PvpBuildingDamage,
                BTreeMap::new(),
                vec![],
            )?;
            changed = true;
        }
        Ok(changed)
    }

    pub fn begin_repair_ms(
        &self,
        scene: &Scene,
        uid: &str,
        wall_ms: i64,
    ) -> Result<(Self, String), String> {
        self.begin_repair_checked(scene, uid, wall_ms, false)
    }
    pub(crate) fn begin_repair_checked(
        &self,
        scene: &Scene,
        uid: &str,
        wall_ms: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        if !self.repair_pending(scene, uid) {
            return Err("Здание сейчас не требует ремонта".into());
        }
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        clock.check_order(self)?;
        let mut next = self.clone();
        next.building_receipt(
            clock.now_ms / 1000,
            uid,
            number(&self.entities[uid], "type") as u32,
            EventKind::BuildingRepairStart,
            BTreeMap::new(),
            vec![],
        )?;
        next.actions.last_mut().unwrap().at_ms = Some(clock.now_ms);
        next.validate_transition(scene, authoritative)?;
        Ok((next, "Ремонт здания".into()))
    }

    fn due_repairs(&self, now_ms: i64) -> impl Iterator<Item = &str> {
        self.pending_repairs()
            .filter(move |(_, at)| now_ms >= *at + REPAIR_MILLIS)
            .map(|(uid, _)| uid)
    }

    pub(crate) fn pending_repairs(&self) -> impl Iterator<Item = (&str, i64)> {
        self.actions.of_kind(REPAIR_START).filter_map(|a| {
            let at = time(a);
            (self.repair_started_ms(&a.uid) == Some(at)).then_some((a.uid.as_str(), at))
        })
    }

    pub(crate) fn repair_deadline_ms(&self) -> Option<i64> {
        self.pending_repairs()
            .map(|(_, at)| at + REPAIR_MILLIS)
            .min()
    }

    pub fn repairs_due_ms(&self, scene: &Scene, wall_ms: i64) -> Result<bool, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        Ok(self.due_repairs(clock.now_ms).next().is_some())
    }

    pub fn settle_repairs_ms(
        &self,
        scene: &Scene,
        wall_ms: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        self.settle_repairs_checked(scene, wall_ms, false, entropy)
    }
    pub(crate) fn settle_repairs_checked(
        &self,
        scene: &Scene,
        wall_ms: i64,
        authoritative: bool,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        let mut due = self.due_repairs(clock.now_ms).peekable();
        if due.peek().is_none() {
            return Ok(None);
        }
        clock.check_order(self)?;
        let mut next = self.clone();
        for uid in due {
            next.finish_building_repair(scene, uid, clock, &mut entropy)?;
        }
        next.validate_transition(scene, authoritative)?;
        Ok(Some(next))
    }

    pub fn repair_building(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        if !self.repair_pending(scene, uid) {
            return Err("Здание сейчас не требует ремонта".into());
        }
        let clock = CallbackTime::seconds(self, scene, wall)?;
        clock.check_order(self)?;
        let mut next = self.clone();
        next.finish_building_repair(scene, uid, clock, entropy)?;
        next.validate(scene)?;
        Ok((next, "Здание отремонтировано".into()))
    }

    fn finish_building_repair(
        &mut self,
        scene: &Scene,
        uid: &str,
        clock: CallbackTime,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(), String> {
        let id = number(&self.entities[uid], "type") as u32;
        let bonus = &scene.lifecycle.as_ref().unwrap().repairs[&id];
        let now = clock.now_ms / 1000;
        let unfinished = number(&self.entities[uid], "buildTotalTime") > 0
            && self
                .actions
                .for_uid_kind(uid, "building_buy")
                .next()
                .is_some()
            && self
                .actions
                .for_uid_kind(uid, "building_finish")
                .next()
                .is_none();
        self.entities.get_mut(uid).unwrap()["state"] = if unfinished { 1 } else { 3 }.into();
        let mut gains = BTreeMap::new();
        let mut words = vec![];
        // 0x8fc48..6a: unsigned arc4random modulo100, with NO sign mask.
        // The original delayed block grants XP; native save commits repair+XP together.
        if bonus.probability > 0 {
            let word = entropy()?;
            words.push(word);
            if ((word % 100) as i64) < bonus.probability {
                self.award(
                    &Award {
                        kind: "experience".into(),
                        count: bonus.count.to_string(),
                        item_id: 0,
                    },
                    scene,
                    now,
                    &mut gains,
                )?;
            }
        }
        self.update_level(scene, now, &mut gains)?;
        self.building_receipt(now, uid, id, EventKind::BuildingRepair, gains, words)?;
        self.actions.last_mut().unwrap().at_ms = clock.stamp(clock.precise);
        Ok(())
    }
    pub fn validate_lifecycle(&self, scene: &Scene) -> Result<(), String> {
        let config = scene.lifecycle.as_ref().unwrap();
        for (uid, v) in &self.entities {
            let seed = scene.entities.iter().find(|s| &s.uid == uid);
            let id = number(v, "type") as u32;
            // Original Entities2.dat keeps tombstones. They predate the native
            // journal and must not require a fabricated sale receipt. Root
            // validation keeps each such archive exact and forbids resurrection.
            if seed.is_some_and(|e| e.archived["isDeleted"] == true) {
                continue;
            }
            if scene.obstacles.is_some() && seed.is_some_and(|e| e.kind == "obstacles") {
                continue;
            }
            let sales: Vec<_> = self
                .actions
                .for_uid(uid)
                .filter(|a| a.uid == *uid && a.kind == "entity_sell")
                .collect();
            if v["isDeleted"] == true {
                if self.construction_cancelled(uid) {
                    if !sales.is_empty() {
                        return Err("Cancelled building was sold".into());
                    }
                    continue;
                }
                if self
                    .actions
                    .for_uid_kinds(
                        uid,
                        &["mission_casualty", crate::unit_recovery::DEFENCE_LOSS],
                    )
                    .next_back()
                    .is_some_and(|loss| {
                        sales
                            .last()
                            .is_none_or(|sale| sale.sequence < loss.sequence)
                    })
                {
                    if !(2000..3000).contains(&id)
                        || !sales.is_empty()
                        || v["isInBattle"] != false
                        || self.selected.as_ref() == Some(uid)
                            && !crate::unit_recovery::visible(v, self.last_action_time)
                    {
                        return Err("Invalid lost troop archive".into());
                    }
                    // Attack and defence casualty receipts validate with their respective rules.
                    continue;
                }
                let price = self.sale_value(config, id)?;
                if sales.len() != 1
                    || sales[0].recipe != id
                    || sales[0].at > self.last_action_time
                    || [1000, 1026, 1027, 1028].contains(&id)
                    || v["isInBattle"] == true
                    || !sales[0].entropy.is_empty()
                    || !sales[0].quest_events_pending.is_empty()
                    || sales[0].gains
                        != if price == 0 {
                            BTreeMap::new()
                        } else {
                            BTreeMap::from([("playMoney".into(), price)])
                        }
                    || self.selected.as_ref() == Some(uid)
                {
                    return Err("Invalid deletion receipt/state".into());
                }
                if self
                    .actions
                    .for_uid(uid)
                    .any(|a| a.uid == *uid && a.sequence > sales[0].sequence)
                {
                    return Err("Deleted object has a later action".into());
                }
            } else if !sales.is_empty() {
                return Err("Sold object was resurrected".into());
            }
            let mut damaged =
                seed.is_some_and(|e| e.kind == "buildings" && number(&e.archived, "state") == 0);
            let bonus = config.repairs.get(&id);
            let mut started = None;
            for a in self
                .actions
                .for_uid_kinds(uid, &[DAMAGE, REPAIR_START, REPAIR])
            {
                let b = bonus.ok_or("Missing repair rule")?;
                if a.recipe != id
                    || a.at <= 0
                    || a.at > self.last_action_time
                    || a.source.is_some()
                    || a.shop.is_some()
                    || !a.quest_events_pending.is_empty()
                {
                    return Err("Invalid building damage or repair receipt".into());
                }
                match a.kind.as_str() {
                    DAMAGE if !damaged && a.entropy.is_empty() && a.gains.is_empty() => {
                        damaged = true
                    }
                    REPAIR_START
                        if damaged
                            && started.is_none()
                            && a.at_ms.is_some()
                            && a.entropy.is_empty()
                            && a.gains.is_empty() =>
                    {
                        started = Some(time(a))
                    }
                    REPAIR
                        if damaged
                            && a.entropy.len() == usize::from(b.probability > 0)
                            && started.is_none_or(|start| time(a) >= start + REPAIR_MILLIS) =>
                    {
                        damaged = false;
                        started = None;
                    }
                    _ => return Err("Invalid building damage or repair sequence".into()),
                }
            }
            if bonus.is_some() && damaged != (number(v, "state") == 0) {
                return Err("Invalid damaged state".into());
            }
        }
        Ok(())
    }
}
