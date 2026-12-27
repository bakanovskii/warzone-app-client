//! SceneMain.onStartDelete/deleteItemConfirm and onBuildingRepair + 0x8fadc.
//! Deleted archives retain identity, position and production fields. No guest CPU.
use crate::production::EventKind;
use crate::{
    Scene,
    callback_clock::{CallbackTime, time},
    construction::Bonus,
    production::{Action, State, adjust, number, order},
    systems::Award,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const DAMAGE: &str = EventKind::PvpBuildingDamage.as_str();
const REPAIR_START: &str = EventKind::BuildingRepairStart.as_str();
const REPAIR: &str = EventKind::BuildingRepair.as_str();
const _: () = {
    let millis = crate::tuning::BUILDING_REPAIR_MILLIS;
    assert!(millis > 0 && millis <= i32::MAX as i64);
    assert!(
        crate::tuning::SALE_FALLBACK_PERCENT >= 0 && crate::tuning::SALE_FALLBACK_PERCENT <= 100
    );
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub sales: BTreeMap<u32, i64>,
    pub repairs: BTreeMap<u32, Bonus>,
    #[serde(default)]
    pub prices: BTreeMap<u32, i64>,
}
impl State {
    fn sale_value(
        &self,
        sales: &BTreeMap<u32, i64>,
        prices: &BTreeMap<u32, i64>,
        fallback: i64,
        id: u32,
    ) -> Result<i64, String> {
        let nominal = sales
            .get(&id)
            .copied()
            .ok_or(msg!(lifecycle.this_type_cannot_be_sold_yet; self.language_id()))?;
        let price = if let Some(p) = prices.get(&id) {
            // UserProfile.getGameConstantFloat reads the profile dictionary only.
            // Missing values use the configured fallback (zero in the original profile).
            let v = self
                .systems
                .as_ref()
                .and_then(|s| s.preferences.get("constants"))
                .and_then(|v| v.get("SELL_COEF"));
            let coefficient = match v {
                None | Some(serde_json::Value::Null) => fallback as f64 / 100.,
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
            return Err(msg!(lifecycle.wait_for_collection_to_finish; self.language_id()).into());
        }
        let v = self
            .entities
            .get(uid)
            .ok_or(msg!(lifecycle.object_not_found; self.language_id()))?;
        if self.workshop_treating(scene, uid) {
            return Err(msg!(lifecycle.recovery_in_progress; self.language_id()).into());
        }
        let id = number(v, "type") as u32;
        if v["isDeleted"] == true
            || v["isInBattle"] == true
            || self.unit_reserved_for_mission(uid)
            || crate::tuning::facility::BLOCKED_SALES.contains(&id)
        {
            return Err(msg!(lifecycle.this_object_cannot_be_sold; self.language_id()).into());
        }
        let c = scene.lifecycle.as_ref().ok_or("Missing lifecycle rules")?;
        self.sale_value(
            &c.sales,
            &c.prices,
            crate::tuning::SALE_FALLBACK_PERCENT,
            id,
        )
    }
    pub fn demolish(&self, scene: &Scene, uid: &str, wall: i64) -> Result<(Self, String), String> {
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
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
        Ok((
            next,
            format_msg!(
                lifecycle.object_sold_price_coins,
                self.language_id(),
                price = price
            ),
        ))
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
    fn active_repair(&self, uid: &str) -> Option<&Action> {
        self.actions
            .for_uid_kinds(uid, &[REPAIR_START, REPAIR])
            .next_back()
            .filter(|a| a.kind == REPAIR_START)
    }

    pub(crate) fn repair_started_ms(&self, uid: &str) -> Option<i64> {
        self.active_repair(uid).map(time)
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
            return Err(
                msg!(lifecycle.this_building_does_not_need_repairs; self.language_id()).into(),
            );
        }
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        clock.check_order(self)?;
        let duration = order::current_property().building_repair_millis;
        if clock.now_ms.saturating_add(duration) >= i64::from(i32::MAX) * 1000 {
            return Err(msg!(production.timer_outside_supported_range; self.language_id()).into());
        }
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
        Ok((
            next,
            msg!(lifecycle.building_repair; self.language_id()).into(),
        ))
    }

    // Both the progress bar and settlement follow the same archived timer.
    // Each building may have multiple completed repairs in the journal.
    fn repair_jobs(&self) -> impl Iterator<Item = Result<(&Action, i64), String>> {
        self.actions
            .of_kind(REPAIR_START)
            .filter(|a| {
                self.active_repair(&a.uid)
                    .is_some_and(|s| s.sequence == a.sequence)
            })
            .map(|a| Ok((a, order::property(a)?.building_repair_millis)))
    }

    fn due_repairs(&self, now_ms: i64) -> impl Iterator<Item = Result<&Action, String>> {
        self.repair_jobs().filter_map(move |job| {
            job.map(|(start, duration)| (now_ms >= time(start) + duration).then_some(start))
                .transpose()
        })
    }

    pub(crate) fn pending_repairs(&self) -> impl Iterator<Item = (&str, i64, i64)> {
        self.repair_jobs()
            .flatten()
            .map(|(a, duration)| (a.uid.as_str(), time(a), duration))
    }

    pub(crate) fn repair_deadline_ms(&self) -> Result<Option<i64>, String> {
        self.repair_jobs().try_fold(None, |next: Option<i64>, job| {
            let (start, duration) = job?;
            let deadline = time(start)
                .checked_add(duration)
                .ok_or("Repair deadline overflow")?;
            Ok(Some(next.map_or(deadline, |at| at.min(deadline))))
        })
    }

    pub fn repairs_due_ms(&self, scene: &Scene, wall_ms: i64) -> Result<bool, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        Ok(self.due_repairs(clock.now_ms).next().transpose()?.is_some())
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
        for job in due {
            let start = job?;
            next.finish_building_repair(scene, &start.uid, Some(start), clock, &mut entropy)?;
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
            return Err(
                msg!(lifecycle.this_building_does_not_need_repairs; self.language_id()).into(),
            );
        }
        let clock = CallbackTime::seconds(self, scene, wall)?;
        clock.check_order(self)?;
        let mut next = self.clone();
        next.finish_building_repair(scene, uid, None, clock, entropy)?;
        next.validate(scene)?;
        Ok((
            next,
            msg!(lifecycle.building_repaired; self.language_id()).into(),
        ))
    }

    fn finish_building_repair(
        &mut self,
        scene: &Scene,
        uid: &str,
        start: Option<&Action>,
        clock: CallbackTime,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(), String> {
        let id = number(&self.entities[uid], "type") as u32;
        let terms = match start {
            Some(start) => order::property(start)?,
            None => order::current_property(),
        };
        let bonus = terms.repairs.get(&id).ok_or("Missing repair rule")?;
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
        let receipt = self.actions.last_mut().unwrap();
        receipt.at_ms = clock.stamp(clock.precise);
        if let Some(start) = start {
            // A legacy start has no version. Its completion must retain that
            // same implicit tariff even if the current release has changed.
            receipt.rules.clone_from(&start.rules);
        }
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
                let terms = crate::production::order::resolve(
                    sales.first().ok_or("Missing sale receipt")?,
                )?;
                let price =
                    self.sale_value(&terms.sales, &terms.prices, terms.sale_fallback_percent, id)?;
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
            let mut repairable = config.repairs.contains_key(&id);
            let mut started: Option<&Action> = None;
            for a in self
                .actions
                .for_uid_kinds(uid, &[DAMAGE, REPAIR_START, REPAIR])
            {
                let terms = order::property(a)?;
                let b = terms.repairs.get(&id).ok_or("Missing repair rule")?;
                repairable = true;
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
                        started = Some(a)
                    }
                    REPAIR if damaged && a.entropy.len() == usize::from(b.probability > 0) => {
                        if let Some(start) = started.take() {
                            if a.rules != start.rules
                                || a.at_ms.is_none()
                                || time(a) < time(start) + terms.building_repair_millis
                            {
                                return Err("Repair completion does not match its timer".into());
                            }
                        } else if a.at_ms.is_some() {
                            return Err("Timed repair without a start".into());
                        }
                        damaged = false;
                    }
                    _ => return Err("Invalid building damage or repair sequence".into()),
                }
            }
            if repairable && damaged != (number(v, "state") == 0) {
                return Err("Invalid damaged state".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn repairs_keep_their_start_time_and_reward_across_reloads() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let mut damaged = State::seed(&scene, "repair-history".into()).unwrap();
        let uid = damaged
            .entities
            .iter()
            .find(|(_, e)| e["type"] == 1000)
            .unwrap()
            .0
            .clone();
        let wall = 1_800_000_000;
        assert!(
            damaged
                .record_pvp_building_damage(&scene, [(uid.as_str(), 1000)], wall)
                .unwrap()
        );
        assert!(damaged.actions.last().unwrap().rules.is_some());
        let last_ms = (i64::from(i32::MAX) - scene.economy.as_ref().unwrap().time_shift) * 1000 - 1;
        assert!(damaged.begin_repair_ms(&scene, &uid, last_ms).is_err());
        let mut changed = scene.clone();
        let reward = changed
            .lifecycle
            .as_mut()
            .unwrap()
            .repairs
            .get_mut(&1000)
            .unwrap();
        reward.probability = 0;
        reward.count = 0;

        let at = wall * 1000 + 123;
        for legacy in [false, true] {
            let mut damaged = damaged.clone();
            if legacy {
                damaged.actions.last_mut().unwrap().rules = None;
            }
            // The original synchronous action has no start or millisecond stamp.
            let (mut instant, _) = damaged
                .repair_building(&scene, &uid, wall, || Ok(0))
                .unwrap();
            assert!(instant.actions.last().unwrap().rules.is_some());
            if legacy {
                instant.actions.last_mut().unwrap().rules = None;
            }
            instant.validate(&changed).unwrap();

            let (mut pending, _) = damaged.begin_repair_ms(&scene, &uid, at).unwrap();
            let current = pending.actions.last().unwrap().rules.clone().unwrap();
            if legacy {
                pending.actions.last_mut().unwrap().rules = None;
            }
            let mut pending: State =
                serde_json::from_slice(&serde_json::to_vec(&pending).unwrap()).unwrap();
            pending.fold_profile(&changed, 0).unwrap();
            let duration = if legacy {
                1000
            } else {
                crate::tuning::BUILDING_REPAIR_MILLIS
            };
            let game_ms = pending.callback_game_ms(&changed, at).unwrap();
            assert_eq!(
                pending.pending_repairs().collect::<Vec<_>>(),
                [(uid.as_str(), game_ms, duration)]
            );
            assert_eq!(
                pending.repair_deadline_ms().unwrap(),
                Some(game_ms + duration)
            );
            let mut unknown = pending.clone();
            unknown.actions.last_mut().unwrap().rules = Some("unknown".into());
            assert!(unknown.validate(&changed).is_err());
            assert!(unknown.repair_deadline_ms().is_err());
            assert!(unknown.repairs_due_ms(&changed, at + duration).is_err());
            assert!(
                pending
                    .settle_repairs_ms(&changed, at + duration - 1, || panic!("early repair"))
                    .unwrap()
                    .is_none()
            );
            let done = pending
                .settle_repairs_ms(&changed, at + duration, || Ok(0))
                .unwrap()
                .unwrap();
            let finish = done.actions.last().unwrap();
            assert_eq!(finish.rules, pending.actions.last().unwrap().rules);
            assert_eq!(finish.entropy, [0]);
            assert_eq!(done.resources["exp"], damaged.resources["exp"] + 1);
            assert!(done.repair_deadline_ms().unwrap().is_none());
            assert!(
                done.settle_repairs_ms(&changed, at + duration, || panic!("duplicate repair"))
                    .unwrap()
                    .is_none()
            );
            let mut early = done.clone();
            let finish = early.actions.last_mut().unwrap();
            finish.at_ms = Some(game_ms + duration - 1);
            finish.at = (game_ms + duration - 1) / 1000;
            assert!(early.validate(&changed).is_err());
            let mut mismatch = done;
            mismatch.actions.last_mut().unwrap().rules = legacy.then_some(current);
            assert!(mismatch.validate(&changed).is_err());
        }
    }
}
