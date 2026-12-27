//! The production branch of SceneMain.onSpeedUp, shared by research/workshops.
//! A purchase forces the source timer; collection/placement remains separate.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{ProductionSource, State, number},
};
use std::collections::{BTreeMap, BTreeSet};

// forceProduction marks a finished order by backdating its timer by ten days.
pub(crate) const FORCED_OFFSET: i64 = 864_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Construction,
    Resource,
    Research,
    Workshop,
    Upgrade,
    Recovery,
}
impl Kind {
    fn receipt(self) -> EventKind {
        match self {
            Self::Construction => EventKind::BuildingSpeedup,
            Self::Resource => EventKind::ResourceSpeedup,
            Self::Research => EventKind::ResearchSpeedup,
            Self::Workshop => EventKind::WorkshopSpeedup,
            Self::Upgrade => EventKind::UpgradeSpeedup,
            Self::Recovery => unreachable!("Recovery records completion on the unit"),
        }
    }
}
pub struct Quote {
    pub kind: Kind,
    pub recipe: u32,
    pub started: i64,
    pub remaining: i64,
    pub cash: i64,
}
fn recipe(
    state: &State,
    terms: &super::order::Terms,
    scene: &Scene,
    building: u32,
    id: u32,
    sequence: u64,
) -> Option<(Kind, i64)> {
    if building == crate::tuning::facility::ACADEMY {
        return terms.upgrades.get(&id).map(|r| (Kind::Upgrade, r.seconds));
    }
    if building == crate::tuning::facility::RESEARCH_CENTER {
        return terms.research.get(&id).map(|r| (Kind::Research, r.seconds));
    }
    let c = scene.workshop.as_ref()?;
    if !c.buildings.get(&building)?.contains(&id) {
        return None;
    }
    Some((
        Kind::Workshop,
        terms.training(state, id, sequence).ok()?.seconds,
    ))
}
impl State {
    pub fn production_speedup_quote(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<Quote, String> {
        if self.construction_pending(scene, uid) {
            return self.construction_speedup_quote(scene, uid, wall);
        }
        if let Ok(q) = self.resource_speedup_quote(scene, uid, wall) {
            return Ok(Quote {
                kind: Kind::Resource,
                recipe: q.recipe,
                started: q.started,
                remaining: q.remaining,
                cash: q.cash,
            });
        }
        let e = self
            .entities
            .get(uid)
            .ok_or(msg!(inventory.building_not_found; self.language_id()))?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let hospital = crate::unit_recovery::hospital_enabled(scene);
        let treatment = if hospital {
            self.unit_recovery_timer(uid)
        } else {
            self.facility_recovery_timer(uid)
        };
        if !(hospital && treatment.is_some())
            && (number(e, "state") != 3 || e["isDeleted"] == true || e["isInBattle"] == true)
        {
            return Err(msg!(speedup.building_unavailable; self.language_id()).into());
        }
        if let Some((recipe, started, end)) = treatment {
            let remaining = end.saturating_sub(now);
            if remaining <= 0 {
                return Err(msg!(speedup.recovery_is_already_complete; self.language_id()).into());
            }
            let cash = self.recovery_speedup_price(scene, uid, remaining)?;
            return Ok(Quote {
                kind: Kind::Recovery,
                recipe,
                started,
                remaining,
                cash,
            });
        }
        let id = number(e, "productionType") as u32;
        let started = number(e, "productionStartTime");
        let sequence = self.workshop_origin_sequence(uid, id, started, u64::MAX);
        let terms = self.order_terms(uid, id, started, u64::MAX)?;
        let (kind, seconds) = recipe(self, terms, scene, number(e, "type") as u32, id, sequence)
            .ok_or(msg!(speedup.no_active_research_or_production; self.language_id()))?;
        let remaining = started
            .checked_add(seconds)
            .and_then(|n| n.checked_sub(now))
            .ok_or("Timer overflow")?;
        if !(1..FORCED_OFFSET).contains(&seconds) || started <= 0 || started > now || remaining < 0
        {
            return Err(
                msg!(speedup.production_complete_or_timer_changed; self.language_id()).into(),
            );
        }
        let cash = terms.speedup(remaining)?;
        Ok(Quote {
            kind,
            recipe: id,
            started,
            remaining,
            cash,
        })
    }
    pub fn speedup_production(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.speedup_process(scene, uid, wall, false)
    }
    pub(crate) fn speedup_process(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let q = self.production_speedup_quote(scene, uid, wall)?;
        if q.kind == Kind::Construction {
            return self.speedup_construction_checked(scene, uid, wall, authoritative);
        }
        if q.kind == Kind::Resource {
            return self.speedup_resource_checked(scene, uid, wall, authoritative);
        }
        if q.kind == Kind::Recovery {
            let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
            return self.speedup_unit_recovery(scene, uid, now, q.cash, authoritative);
        }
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
            q.kind.receipt(),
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
            msg!(speedup.ready_to_collect; self.language_id()).into(),
        ))
    }
    /// Keep the original paid start for origin validation after forceProduction
    /// replaces the live timestamp. Every matching force receipt is validated.
    pub(crate) fn production_origin(&self, uid: &str, id: u32, started: i64, before: u64) -> i64 {
        self.actions
            .order_at(uid, started)
            .find(|a| {
                a.sequence < before
                    && a.uid == uid
                    && a.recipe == id
                    && matches!(
                        a.kind.as_str(),
                        "resource_speedup"
                            | "workshop_speedup"
                            | "research_speedup"
                            | "upgrade_speedup"
                    )
                    && a.at.checked_sub(FORCED_OFFSET) == Some(started)
            })
            .and_then(|a| a.source.as_ref())
            .map_or(started, |s| s.started)
    }
    pub(crate) fn production_forced_start(
        &self,
        uid: &str,
        id: u32,
        started: i64,
        before: u64,
    ) -> i64 {
        self.actions
            .order_at(uid, started)
            .find(|a| {
                a.sequence < before
                    && a.uid == uid
                    && a.recipe == id
                    && matches!(
                        a.kind.as_str(),
                        "workshop_speedup"
                            | "research_speedup"
                            | "upgrade_speedup"
                            | "resource_speedup"
                    )
                    && a.source.as_ref().is_some_and(|s| s.started == started)
            })
            .and_then(|a| a.at.checked_sub(FORCED_OFFSET))
            .unwrap_or(started)
    }
    pub(crate) fn validate_production_speedups(&self, scene: &Scene) -> Result<(), String> {
        let mut used = BTreeSet::new();
        for a in self.actions.iter().filter(|a| {
            matches!(
                a.kind.as_str(),
                "research_speedup" | "workshop_speedup" | "upgrade_speedup"
            )
        }) {
            let src = a
                .source
                .as_ref()
                .ok_or("Missing forced production origin")?;
            let e = self
                .entities
                .get(&a.uid)
                .ok_or("Missing forced production building")?;
            let sequence = self.workshop_origin_sequence(&a.uid, a.recipe, src.started, a.sequence);
            let terms = self.order_terms(&a.uid, a.recipe, src.started, a.sequence)?;
            let (kind, seconds) = recipe(
                self,
                terms,
                scene,
                number(e, "type") as u32,
                a.recipe,
                sequence,
            )
            .ok_or("Invalid forced production recipe")?;
            let remaining = src
                .started
                .checked_add(seconds)
                .and_then(|n| n.checked_sub(a.at))
                .ok_or("Invalid forced production timer")?;
            let price = terms.speedup(remaining)?;
            let start = match kind {
                Kind::Research => "research_start",
                Kind::Upgrade => "upgrade_start",
                _ => "workshop_start",
            };
            let native = self
                .actions
                .order_start(&a.uid, a.recipe, start, Some(src.started), a.sequence)
                .is_some();
            let imported = scene.entities.iter().any(|e| {
                e.uid == a.uid
                    && number(&e.archived, "productionType") == a.recipe as i64
                    && number(&e.archived, "productionStartTime") == src.started
            });
            if a.kind != kind.receipt().as_str()
                || src.uid != a.uid
                || src.started <= 0
                || src.started > a.at
                || a.at <= FORCED_OFFSET
                || a.at > self.last_action_time
                || remaining < 0
                || !(1..FORCED_OFFSET).contains(&seconds)
                || !used.insert((a.uid.clone(), src.started))
                || (!native && !imported)
                || a.gains != BTreeMap::from([("realMoney".into(), -price)])
                || !a.entropy.is_empty()
                || !a.quest_events_pending.is_empty()
            {
                return Err("Invalid forced production receipt".into());
            }
        }
        Ok(())
    }
}
