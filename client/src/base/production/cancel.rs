//! Cancellation is an authoritative transaction tied to one paid start.
//! Refund each consumed input by half, rounded down; never grant output or XP.
use crate::{
    Scene,
    production::{ProductionSource, State, adjust, number},
    production_speedup::Kind,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
}
const CANCEL: &str = "process_cancel";
const BUILDING: &str = "process_cancel_building";

impl State {
    fn cancel_origin(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        started: i64,
        before: u64,
        construction: bool,
    ) -> Result<(u64, i64, BTreeMap<String, i64>), String> {
        let e = self.entities.get(uid).ok_or("Объект не найден")?;
        let owner = number(e, "type") as u32;
        let (kind, seconds, mut cost) = if construction {
            let b = scene
                .construction
                .as_ref()
                .and_then(|c| c.buildings.get(&id))
                .ok_or("Нет правил строительства")?;
            if owner != id {
                return Err("Изменился тип здания".into());
            }
            ("building_buy", number(e, "buildTotalTime"), b.cost.clone())
        } else if owner == 1019 {
            let u = scene
                .upgrades
                .as_ref()
                .and_then(|c| c.items.get(&id))
                .ok_or("Улучшение не найдено")?;
            let mut cost = u.cost.clone();
            cost.extend(u.items.iter().map(|(i, n)| (format!("item:{i}"), *n)));
            ("upgrade_start", u.seconds, cost)
        } else if owner == 1020 {
            let r = scene
                .research
                .as_ref()
                .and_then(|c| c.items.get(&id))
                .ok_or("Исследование не найдено")?;
            let mut cost = r.cost.clone();
            cost.extend(r.items.iter().map(|(i, n)| (format!("item:{i}"), *n)));
            ("research_start", r.seconds, cost)
        } else if let Some(c) = scene
            .workshop
            .as_ref()
            .filter(|c| c.buildings.get(&owner).is_some_and(|ids| ids.contains(&id)))
        {
            let original = c.recipes.get(&id).ok_or("Нет рецепта")?;
            let sequence = self
                .actions
                .for_uid(uid)
                .rfind(|a| {
                    a.uid == uid
                        && a.recipe == id
                        && a.at == started
                        && a.kind == "workshop_start"
                        && a.sequence < before
                })
                .map_or(0, |a| a.sequence);
            let r = self.upgraded_recipe(scene, original, sequence);
            let mut cost = r.cost;
            // Old trooper jobs and cancellation receipts retain the paid price.
            if id == crate::balance::TROOPER {
                let mut old = original.clone();
                old.cost.insert("playMoney".into(), 150);
                let old = self.upgraded_recipe(scene, &old, sequence);
                if self.actions.for_uid(uid).any(|a| {
                    a.sequence == sequence
                        && a.kind == "workshop_start"
                        && a.gains.get("playMoney")
                            == old.cost.get("playMoney").map(|n| -*n).as_ref()
                }) {
                    cost = old.cost;
                }
            }
            cost.extend(r.items.iter().map(|(i, n)| (format!("item:{i}"), *n)));
            ("workshop_start", r.seconds, cost)
        } else {
            let c = scene.economy.as_ref().ok_or("Нет правил производства")?;
            if !c
                .buildings
                .get(&owner)
                .is_some_and(|b| b.recipes.contains(&id))
            {
                return Err("Процесс не принадлежит зданию".into());
            }
            let r = c.recipes.get(&id).ok_or("Нет контракта")?;
            ("start", r.seconds, r.cost.clone())
        };
        let source = self.actions.for_uid(uid).rfind(|a| {
            a.uid == uid
                && a.recipe == id
                && a.at == started
                && a.kind == kind
                && a.sequence < before
        });
        let sequence = if let Some(source) = source {
            if construction {
                let b = &scene.construction.as_ref().unwrap().buildings[&id];
                let paid: BTreeMap<_, _> = source
                    .gains
                    .iter()
                    .map(|(k, n)| {
                        Ok((
                            k.clone(),
                            n.checked_neg()
                                .filter(|n| *n >= 0)
                                .ok_or("Некорректная стоимость строительства")?,
                        ))
                    })
                    .collect::<Result<_, String>>()?;
                if !(0..3).any(|count| *b.cost_for(count) == paid) {
                    return Err("Некорректная стоимость покупки здания".into());
                }
                cost = paid;
            } else if kind != "start"
                && source.gains != cost.iter().map(|(k, n)| (k.clone(), -*n)).collect()
            {
                return Err("Стоимость запуска отличается от оплаченной".into());
            }
            source.sequence
        } else {
            let seed = scene
                .entities
                .iter()
                .find(|s| s.uid == uid)
                .ok_or("Нет исходного оплаченного запуска")?;
            let valid = if construction {
                [1, 2].contains(&number(&seed.archived, "state"))
                    && number(&seed.archived, "buildStartTime") == started
            } else {
                number(&seed.archived, "productionType") == id as i64
                    && number(&seed.archived, "productionStartTime") == started
            };
            if !valid {
                return Err("Нет исходного оплаченного запуска".into());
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
            return Err("Неподдерживаемая стоимость процесса".into());
        }
        Ok((sequence, seconds, cost))
    }

    pub fn process_cancel_quote(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<Quote, String> {
        if self.gathering(uid) {
            return Err("Получение результата уже началось".into());
        }
        let q = self.production_speedup_quote(scene, uid, wall)?;
        if q.remaining <= 0 {
            return Err("Процесс уже завершён".into());
        }
        let construction = q.kind == Kind::Construction;
        if construction && crate::lifecycle::permanent_facility(q.recipe) {
            return Err("Строительство этого здания нельзя отменить".into());
        }
        let (sequence, _, cost) =
            self.cancel_origin(scene, uid, q.recipe, q.started, u64::MAX, construction)?;
        Ok(Quote {
            command: Command {
                uid: uid.into(),
                recipe: q.recipe,
                started: q.started,
                sequence,
            },
            refund: cost
                .into_iter()
                .filter_map(|(k, n)| (n / 2 > 0).then_some((k, n / 2)))
                .collect(),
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
            return Err("Процесс уже изменился. Открой окно заново.".into());
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Нет часов")?, wall)?;
        let mut next = self.clone();
        for (key, n) in &quote.refund {
            if let Some(id) = key.strip_prefix("item:") {
                adjust(&mut next.inventory, id, *n)?;
            } else {
                adjust(&mut next.resources, key, *n)?;
            }
            if key == "realMoney" {
                let s = next.systems.as_mut().ok_or("Нет профиля")?;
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
            if quote.construction { BUILDING } else { CANCEL },
            quote.refund,
            vec![],
        )?;
        next.actions.last_mut().unwrap().source = Some(ProductionSource {
            uid: command.uid.clone(),
            started: command.started,
        });
        next.validate_transition(scene, authoritative)?;
        Ok((next, "Процесс отменён. Возвращено 50% затрат.".into()))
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
            let (sequence, seconds, cost) = self.cancel_origin(
                scene,
                &a.uid,
                a.recipe,
                source.started,
                a.sequence,
                construction,
            )?;
            let expected: BTreeMap<_, _> = cost
                .into_iter()
                .filter_map(|(k, n)| (n / 2 > 0).then_some((k, n / 2)))
                .collect();
            let terminal = self.actions.iter().any(|other| {
                other.sequence > sequence
                    && other.sequence < a.sequence
                    && (other.uid == a.uid
                        && (matches!(
                            other.kind.as_str(),
                            "collect"
                                | "workshop_collect"
                                | "research_finish"
                                | "research_buy"
                                | "upgrade_finish"
                                | "upgrade_buy"
                                | "entity_sell"
                                | "building_finish"
                                | CANCEL
                                | BUILDING
                        ) || other.kind.ends_with("_speedup")
                            || other.kind.starts_with("gather_"))
                        || matches!(
                            other.kind.as_str(),
                            "unit_train" | crate::unit_recovery::TRAINED
                        ) && other
                            .source
                            .as_ref()
                            .is_some_and(|s| s.uid == a.uid && s.started == source.started))
            });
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
