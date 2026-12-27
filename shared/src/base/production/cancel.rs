//! Cancellation is an authoritative transaction tied to one paid start.
//! Round each input refund down separately and never grant output or XP.
use crate::production::EventKind;
pub use crate::tuning::PROCESS_REFUND_PERCENT;
use crate::{
    Scene,
    production::{ProductionSource, State, adjust, number},
    production_speedup::Kind,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const _: () = {
    assert!(PROCESS_REFUND_PERCENT >= 0 && PROCESS_REFUND_PERCENT <= 100);
    assert!(crate::tuning::LEGACY_TROOPER_TRAINING_COINS > 0);
};

fn refund(cost: BTreeMap<String, i64>, percent: i64) -> BTreeMap<String, i64> {
    cost.into_iter()
        .filter_map(|(key, n)| {
            // Use a wider intermediate to preserve the entire i64 input range.
            let amount = (i128::from(n) * i128::from(percent) / 100) as i64;
            (amount > 0).then_some((key, amount))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub uid: String,
    pub recipe: u32,
    pub started: i64,
    pub sequence: u64,
}
#[derive(Clone, Debug)]
pub struct Quote {
    pub command: Command,
    pub refund: BTreeMap<String, i64>,
    pub construction: bool,
    pub refund_percent: i64,
}

struct Origin {
    sequence: u64,
    seconds: i64,
    cost: BTreeMap<String, i64>,
    refund_percent: i64,
}
const CANCEL: &str = EventKind::ProcessCancel.as_str();
const BUILDING: &str = EventKind::ProcessCancelBuilding.as_str();

impl State {
    fn cancel_origin(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        started: i64,
        before: u64,
        construction: bool,
    ) -> Result<Origin, String> {
        let e = self
            .entities
            .get(uid)
            .ok_or(msg!(lifecycle.object_not_found; self.language_id()))?;
        let owner = number(e, "type") as u32;
        let terms = if construction {
            super::order::current()
        } else {
            self.order_terms(uid, id, started, before)?
        };
        let mut refund_percent = terms.process_refund_percent;
        let (kind, seconds, mut cost) = if construction {
            let order = crate::construction::order::resolve(e, id)?;
            refund_percent = order.refund_percent();
            if owner != id {
                return Err(msg!(cancel.building_type_changed; self.language_id()).into());
            }
            (
                "building_buy",
                number(e, "buildTotalTime"),
                order.base_cost(),
            )
        } else if owner == crate::tuning::facility::ACADEMY {
            let u = terms
                .upgrades
                .get(&id)
                .ok_or(msg!(cancel.upgrade_not_found; self.language_id()))?;
            let mut cost = u.cost.clone();
            cost.extend(u.items.iter().map(|(i, n)| (format!("item:{i}"), *n)));
            ("upgrade_start", u.seconds, cost)
        } else if owner == crate::tuning::facility::RESEARCH_CENTER {
            let r = terms
                .research
                .get(&id)
                .ok_or(msg!(cancel.research_not_found; self.language_id()))?;
            let mut cost = r.cost.clone();
            cost.extend(r.items.iter().map(|(i, n)| (format!("item:{i}"), *n)));
            ("research_start", r.seconds, cost)
        } else if scene
            .workshop
            .as_ref()
            .is_some_and(|c| c.buildings.get(&owner).is_some_and(|ids| ids.contains(&id)))
        {
            let sequence = self
                .actions
                .order_start(uid, id, "workshop_start", Some(started), before)
                .map_or(0, |a| a.sequence);
            let r = terms.training(self, id, sequence)?;
            let mut cost = r.cost;
            // Old trooper jobs and cancellation receipts retain the paid price.
            if id == crate::balance::TROOPER {
                let mut old = terms.base_training(id)?;
                old.cost.insert(
                    "playMoney".into(),
                    crate::tuning::LEGACY_TROOPER_TRAINING_COINS,
                );
                let old = terms.modified(self, &old, sequence);
                if self.actions.workshop_receipts(sequence).any(|a| {
                    a.rules.is_none()
                        && a.uid == uid
                        && a.gains.get("playMoney")
                            == old.cost.get("playMoney").map(|n| -*n).as_ref()
                }) {
                    cost = old.cost;
                }
            }
            cost.extend(r.items.iter().map(|(i, n)| (format!("item:{i}"), *n)));
            ("workshop_start", r.seconds, cost)
        } else {
            let c = scene
                .economy
                .as_ref()
                .ok_or(msg!(cancel.missing_production_rules; self.language_id()))?;
            if !c
                .buildings
                .get(&owner)
                .is_some_and(|b| b.recipes.contains(&id))
            {
                return Err(msg!(cancel.wrong_building; self.language_id()).into());
            }
            let r = terms.resource(id)?;
            ("start", r.seconds, r.cost.clone())
        };
        let source = self
            .actions
            .order_start(uid, id, kind, Some(started), before);
        let sequence = if let Some(source) = source {
            if construction {
                cost = crate::construction::order::resolve(e, id)?
                    .paid(source)?
                    .into_owned();
            } else if kind != "start"
                && source.gains != cost.iter().map(|(k, n)| (k.clone(), -*n)).collect()
            {
                return Err(
                    msg!(cancel.starting_price_differs_from_amount_paid; self.language_id()).into(),
                );
            }
            source.sequence
        } else {
            let seed = scene
                .entities
                .iter()
                .find(|s| s.uid == uid)
                .ok_or(msg!(cancel.missing_original_paid_order; self.language_id()))?;
            let valid = if construction {
                [1, 2].contains(&number(&seed.archived, "state"))
                    && number(&seed.archived, "buildStartTime") == started
            } else {
                number(&seed.archived, "productionType") == id as i64
                    && number(&seed.archived, "productionStartTime") == started
            };
            if !valid {
                return Err(msg!(cancel.missing_original_paid_order; self.language_id()).into());
            }
            0
        };
        if cost.iter().any(|(k, n)| {
            *n < 0
                || !(matches!(k.as_str(), "playMoney" | "fuel" | "iron" | "realMoney")
                    || k.strip_prefix("item:")
                        .and_then(|id| id.parse::<u32>().ok())
                        .is_some_and(|id| (4000..5000).contains(&id)))
        }) {
            return Err(msg!(cancel.unsupported_process_cost; self.language_id()).into());
        }
        Ok(Origin {
            sequence,
            seconds,
            cost,
            refund_percent,
        })
    }

    pub fn process_cancel_quote(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<Quote, String> {
        if self.gathering(uid) {
            return Err(msg!(cancel.collection_already_started; self.language_id()).into());
        }
        let q = self.production_speedup_quote(scene, uid, wall)?;
        if q.remaining <= 0 {
            return Err(msg!(cancel.process_already_finished; self.language_id()).into());
        }
        let construction = q.kind == Kind::Construction;
        // A new cancellation uses the terms in force at purchase. Validation
        // of a past cancellation below must still accept pre-policy receipts.
        if construction
            && !crate::construction::order::resolve(&self.entities[uid], q.recipe)?.can_cancel()
        {
            return Err(msg!(cancel.cannot_cancel_this_construction; self.language_id()).into());
        }
        let Origin {
            sequence,
            cost,
            refund_percent,
            ..
        } = self.cancel_origin(scene, uid, q.recipe, q.started, u64::MAX, construction)?;
        Ok(Quote {
            command: Command {
                uid: uid.into(),
                recipe: q.recipe,
                started: q.started,
                sequence,
            },
            refund: refund(cost, refund_percent),
            refund_percent,
            construction,
        })
    }

    pub fn cancel_process(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.cancel_process_checked(scene, command, wall, false)
    }
    pub(crate) fn cancel_process_checked(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let quote = self.process_cancel_quote(scene, &command.uid, wall)?;
        if &quote.command != command {
            return Err(
                msg!(cancel.process_has_changed_reopen_this_window; self.language_id()).into(),
            );
        }
        let now = self.clock(
            scene
                .economy
                .as_ref()
                .ok_or(msg!(cancel.missing_clock; self.language_id()))?,
            wall,
        )?;
        let mut next = self.clone();
        for (key, n) in &quote.refund {
            if let Some(id) = key.strip_prefix("item:") {
                adjust(&mut next.inventory, id, *n)?;
            } else {
                adjust(&mut next.resources, key, *n)?;
            }
            if key == "realMoney" {
                let s = next
                    .systems
                    .as_mut()
                    .ok_or(msg!(cancel.missing_profile; self.language_id()))?;
                s.set(
                    "realMoneyFree".into(),
                    (s.integer("realMoneyFree") + n).min(next.resources["realMoney"]),
                );
            }
        }
        let e = next.entities.get_mut(&command.uid).unwrap();
        if quote.construction {
            e["isDeleted"] = true.into();
            if next.selected.as_ref() == Some(&command.uid) {
                next.selected = None;
            }
        } else {
            e["productionType"] = 0.into();
            e["productionStartTime"] = 0.into();
        }
        next.building_receipt(
            now,
            &command.uid,
            command.recipe,
            if quote.construction {
                EventKind::ProcessCancelBuilding
            } else {
                EventKind::ProcessCancel
            },
            quote.refund,
            vec![],
        )?;
        next.actions.last_mut().unwrap().source = Some(ProductionSource {
            uid: command.uid.clone(),
            started: command.started,
        });
        next.validate_transition(scene, authoritative)?;
        let refund_percent = quote.refund_percent;
        Ok((
            next,
            format_msg!(
                cancel.process_cancelled,
                self.language_id(),
                refund_percent = refund_percent
            ),
        ))
    }

    pub(crate) fn construction_cancelled(&self, uid: &str) -> bool {
        self.actions
            .for_uid(uid)
            .any(|a| a.uid == uid && a.kind == BUILDING)
    }

    pub(crate) fn validate_process_cancels(&self, scene: &Scene) -> Result<(), String> {
        let mut used = BTreeSet::new();
        for a in self
            .actions
            .iter()
            .filter(|a| matches!(a.kind.as_str(), CANCEL | BUILDING))
        {
            let source = a.source.as_ref().ok_or("Missing cancellation origin")?;
            let construction = a.kind == BUILDING;
            let Origin {
                sequence,
                seconds,
                cost,
                refund_percent,
            } = self.cancel_origin(
                scene,
                &a.uid,
                a.recipe,
                source.started,
                a.sequence,
                construction,
            )?;
            let expected = refund(cost, refund_percent);
            let terminal = self
                .actions
                .ended_before_cancel(source, sequence, a.sequence);
            if source.uid != a.uid
                || source.started <= 0
                || source.started > a.at
                || a.at > self.last_action_time
                || source
                    .started
                    .checked_add(seconds)
                    .is_none_or(|end| a.at >= end)
                || !used.insert((a.uid.clone(), sequence, source.started))
                || terminal
                || a.gains != expected
                || a.at_ms.is_some()
                || !a.entropy.is_empty()
                || !a.quest_events_pending.is_empty()
                || a.shop.is_some()
            {
                return Err("Invalid cancellation receipt".into());
            }
            let e = &self.entities[&a.uid];
            if construction {
                if e["isDeleted"] != true
                    || self.selected.as_ref() == Some(&a.uid)
                    || self
                        .actions
                        .for_uid(&(a.uid))
                        .any(|b| b.uid == a.uid && b.sequence > a.sequence)
                {
                    return Err("Cancelled building was reused".into());
                }
            } else if !self.actions.for_uid(&(a.uid)).any(|b| {
                b.uid == a.uid
                    && b.sequence > a.sequence
                    && matches!(
                        b.kind.as_str(),
                        "start" | "workshop_start" | "research_start" | "upgrade_start"
                    )
            }) && (number(e, "productionType") != 0
                || number(e, "productionStartTime") != 0)
            {
                return Err("Cancelled process was resurrected".into());
            }
        }
        Ok(())
    }
}
