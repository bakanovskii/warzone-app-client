//! SceneMain.onSpeedUp + Building.forceProduction for resource contracts.
//! Paying advances the timer; rewards remain uncollected in the building.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{ProductionSource, State, number},
    production_speedup::FORCED_OFFSET,
};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug)]
pub struct Quote {
    pub recipe: u32,
    pub started: i64,
    pub remaining: i64,
    pub cash: i64,
}
impl State {
    pub fn resource_speedup_quote(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<Quote, String> {
        let e = self
            .entities
            .get(uid)
            .ok_or(msg!(inventory.building_not_found; self.language_id()))?;
        let ec = scene.economy.as_ref().ok_or("Missing resource contracts")?;
        let now = self.clock(ec, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        if number(e, "state") != 3 || e["isDeleted"] == true || e["isInBattle"] == true {
            return Err(msg!(speedup.building_unavailable; self.language_id()).into());
        }
        let id = number(e, "productionType") as u32;
        let started = number(e, "productionStartTime");
        let terms = self.order_terms(uid, id, started, u64::MAX)?;
        let r = terms
            .recipes
            .get(&id)
            .filter(|r| r.seconds > 0 && r.seconds < FORCED_OFFSET)
            .ok_or(msg!(resource_speedup.no_active_resource_contract; self.language_id()))?;
        if !ec
            .buildings
            .get(&(number(e, "type") as u32))
            .is_some_and(|b| b.recipes.contains(&id))
        {
            return Err(msg!(resource_speedup.wrong_building; self.language_id()).into());
        }
        let remaining = started
            .checked_add(r.seconds)
            .and_then(|v| v.checked_sub(now))
            .ok_or("Timer overflow")?;
        if started <= 0 || started > now || remaining < 0 {
            return Err(
                msg!(speedup.production_complete_or_timer_changed; self.language_id()).into(),
            );
        }
        let cash = terms.speedup(remaining)?;
        Ok(Quote {
            recipe: id,
            started,
            remaining,
            cash,
        })
    }
    pub fn speedup_resource(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.speedup_resource_checked(scene, uid, wall, false)
    }
    pub(crate) fn speedup_resource_checked(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let q = self.resource_speedup_quote(scene, uid, wall)?;
        // Source event7 uses Building.nRecipeFinishedID, an ephemeral onTouch field,
        // not the current recipe. Current source quests have NO speed_up exercises.
        // Do not invent an identity or silently change future packs' objectives.
        if scene.progression.as_ref().is_some_and(|c| {
            c.quests
                .iter()
                .any(|q| q.exercises.iter().any(|e| e.kind == "speed_up"))
        }) {
            return Err(
                msg!(speedup.missing_original_speedup_task_identity; self.language_id()).into(),
            );
        }
        let now = self.clock(scene.economy.as_ref().unwrap(), wall)?;
        let forced = now
            .checked_sub(FORCED_OFFSET)
            .filter(|n| *n > 0)
            .ok_or(msg!(speedup.time_outside_speedup_range; self.language_id()))?;
        let mut next = self.clone();
        next.charge_cash(q.cash)?;
        next.entities.get_mut(uid).unwrap()["productionStartTime"] = forced.into();
        next.building_receipt(
            now,
            uid,
            q.recipe,
            EventKind::ResourceSpeedup,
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
            msg!(resource_speedup.production_ready_to_collect; self.language_id()).into(),
        ))
    }
    pub(crate) fn validate_resource_speedups(&self, scene: &Scene) -> Result<(), String> {
        let mut sources = BTreeSet::new();
        for a in self
            .actions
            .of_kind("resource_speedup")
            .filter(|a| a.kind == "resource_speedup")
        {
            let src = a.source.as_ref().ok_or("Missing speedup timer source")?;
            let terms = self.order_terms(&a.uid, a.recipe, src.started, a.sequence)?;
            let r = terms.resource(a.recipe)?;
            let e = self
                .entities
                .get(&a.uid)
                .ok_or("Missing speedup building")?;
            let remaining = src
                .started
                .checked_add(r.seconds)
                .and_then(|n| n.checked_sub(a.at))
                .ok_or("Invalid speedup timer")?;
            let price = terms.speedup(remaining)?;
            if src.uid != a.uid
                || src.started <= 0
                || a.at < src.started
                || a.at <= FORCED_OFFSET
                || remaining < 0
                || !sources.insert((a.uid.clone(), src.started))
                || !scene
                    .economy
                    .as_ref()
                    .unwrap()
                    .buildings
                    .get(&(number(e, "type") as u32))
                    .is_some_and(|b| b.recipes.contains(&a.recipe))
                || a.gains != BTreeMap::from([("realMoney".into(), -price)])
                || !a.entropy.is_empty()
                || !a.quest_events_pending.is_empty()
            {
                return Err("Invalid resource speedup receipt".into());
            }
        }
        Ok(())
    }
}
