//! SceneMain.onSpeedUp's construction branch and Building.forceBuilding.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{ProductionSource, State, number},
    production_speedup::{Kind, Quote},
};
use std::collections::{BTreeMap, BTreeSet};
impl State {
    pub fn construction_speedup_quote(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<Quote, String> {
        if !self.construction_pending(scene, uid) {
            return Err(msg!(speedup.no_active_construction; self.language_id()).into());
        }
        let e = &self.entities[uid];
        if e["isInBattle"] == true {
            return Err(msg!(speedup.building_unavailable; self.language_id()).into());
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let started = number(e, "buildStartTime");
        let seconds = number(e, "buildTotalTime");
        let remaining = started
            .checked_add(seconds)
            .and_then(|n| n.checked_sub(now))
            .ok_or("Construction timer overflow")?;
        if !(1..864000).contains(&seconds) || started <= 0 || started > now || remaining <= 0 {
            return Err(
                msg!(speedup.construction_finished_or_timer_changed; self.language_id()).into(),
            );
        }
        Ok(Quote {
            kind: Kind::Construction,
            recipe: number(e, "type") as u32,
            started,
            remaining,
            cash: super::order::resolve(e, number(e, "type") as u32)?.speedup(remaining)?,
        })
    }
    pub fn speedup_construction(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.speedup_construction_checked(scene, uid, wall, false)
    }
    pub(crate) fn speedup_construction_checked(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let q = self.construction_speedup_quote(scene, uid, wall)?;
        let now = self.clock(scene.economy.as_ref().unwrap(), wall)?;
        let forced = now
            .checked_sub(864000)
            .filter(|n| *n > 0)
            .ok_or(msg!(speedup.time_outside_speedup_range; self.language_id()))?;
        let mut next = self.clone();
        next.charge_cash(q.cash)?;
        next.entities.get_mut(uid).unwrap()["buildStartTime"] = forced.into();
        next.building_receipt(
            now,
            uid,
            q.recipe,
            EventKind::BuildingSpeedup,
            BTreeMap::from([("realMoney".into(), -q.cash)]),
            vec![],
        )?;
        next.actions.last_mut().unwrap().source = Some(ProductionSource {
            uid: uid.into(),
            started: q.started,
        });
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            msg!(speedup.building_ready_to_finish; self.language_id()).into(),
        ))
    }
    pub(crate) fn forced_creation_start(&self, uid: &str, started: i64) -> i64 {
        self.actions
            .for_uid(uid)
            .find(|a| {
                a.uid == uid
                    && a.kind == "building_speedup"
                    && a.source.as_ref().is_some_and(|s| s.started == started)
            })
            .map_or(started, |a| a.at - 864000)
    }
    pub(crate) fn validate_construction_speedups(&self, scene: &Scene) -> Result<(), String> {
        let mut used = BTreeSet::new();
        for a in self
            .actions
            .of_kind("building_speedup")
            .filter(|a| a.kind == "building_speedup")
        {
            let src = a
                .source
                .as_ref()
                .ok_or("Missing forced construction origin")?;
            let e = self
                .entities
                .get(&a.uid)
                .ok_or("Missing forced construction building")?;
            let seconds = number(e, "buildTotalTime");
            let order = super::order::resolve(e, a.recipe)?;
            let remaining = src
                .started
                .checked_add(seconds)
                .and_then(|n| n.checked_sub(a.at))
                .ok_or("Invalid forced construction timer")?;
            let price = order.speedup(remaining)?;
            let native = self.actions.for_uid(&(a.uid)).any(|b| {
                b.uid == a.uid
                    && b.recipe == a.recipe
                    && b.kind == "building_buy"
                    && b.at == src.started
                    && b.sequence < a.sequence
            });
            let imported = scene.entities.iter().any(|s| {
                s.uid == a.uid
                    && [1, 2].contains(&number(&s.archived, "state"))
                    && number(&s.archived, "buildStartTime") == src.started
            });
            if src.uid != a.uid
                || number(e, "type") != a.recipe as i64
                || src.started <= 0
                || src.started > a.at
                || a.at <= 864000
                || a.at > self.last_action_time
                || !(1..864000).contains(&seconds)
                || !order.timer_matches(seconds)
                || remaining <= 0
                || !used.insert(a.uid.clone())
                || (!native && !imported)
                || number(e, "buildStartTime") != a.at - 864000
                || a.gains != BTreeMap::from([("realMoney".into(), -price)])
                || !a.entropy.is_empty()
                || !a.quest_events_pending.is_empty()
                || self.actions.for_uid(&(a.uid)).any(|b| {
                    b.uid == a.uid && b.kind == "building_finish" && b.sequence <= a.sequence
                })
            {
                return Err("Invalid forced construction receipt".into());
            }
        }
        Ok(())
    }
}
