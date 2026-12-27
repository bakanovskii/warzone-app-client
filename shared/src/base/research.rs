//! ResearchDialogUnit -> SceneMain research transactions. No guest/server calls.
use crate::production::EventKind;
use crate::{
    Scene,
    production::{Action, Command, State, adjust, number, order},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Research {
    pub id: u32,
    pub name: String,
    pub seconds: i64,
    pub unit: u32,
    pub min_level: i64,
    pub parent: u32,
    pub entity: u32,
    pub unlock_price: i64,
    pub cost: BTreeMap<String, i64>,
    pub items: BTreeMap<u32, i64>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub items: BTreeMap<u32, Research>,
}
// Both direct purchases charge the missing inputs and the time to finish.
// A cash ingredient is included in the cash debit, never a second receipt key.
pub(crate) fn validate_study_purchase(a: &Action) -> Result<(), String> {
    let rules = order::resolve(a)?;
    let study = rules.study(a.recipe)?;
    let mut cash = rules.speedup(study.seconds)?;
    let mut entries = 1;
    let missing = |key: &str, required: i64| -> Result<i64, String> {
        let used = a
            .gains
            .get(key)
            .copied()
            .and_then(i64::checked_neg)
            .filter(|n| (0..=required).contains(n))
            .ok_or("Invalid study input receipt")?;
        Ok(required - used)
    };
    for (key, &need) in &study.cost {
        let price = if key == "realMoney" {
            need
        } else {
            entries += 1;
            rules.topup(key, missing(key, need)?)?
        };
        cash = cash.checked_add(price).ok_or("Study price overflow")?;
    }
    for (id, &need) in &study.items {
        let amount = missing(&format!("item:{id}"), need)?;
        let price = rules
            .material_price(*id)?
            .checked_mul(amount)
            .ok_or("Study price overflow")?;
        cash = cash.checked_add(price).ok_or("Study price overflow")?;
        entries += 1;
    }
    if a.gains.len() != entries || a.gains.get("realMoney") != Some(&-cash) {
        return Err("Study price does not match consumed inputs".into());
    }
    Ok(())
}

impl State {
    pub(crate) fn study_seconds(
        &self,
        uid: &str,
        id: u32,
        started: i64,
        before: u64,
    ) -> Result<i64, String> {
        Ok(self
            .order_terms(uid, id, started, before)?
            .study(id)?
            .seconds)
    }

    pub fn research_ready(&self, id: u32) -> bool {
        id == 0
            || self
                .systems
                .as_ref()
                .is_some_and(|s| s.flag(&format!("Research-{id}")))
    }
    pub fn research_choice<'a>(
        &self,
        scene: &'a Scene,
        uid: &str,
        index: usize,
    ) -> Option<&'a Research> {
        let v = self.entities.get(uid)?;
        if number(v, "type") != i64::from(crate::tuning::facility::RESEARCH_CENTER) {
            return None;
        }
        let c = scene.research.as_ref()?;
        let active = number(v, "productionType");
        if active != 0 {
            return c.items.get(&(active as u32));
        }
        c.items.values().nth(index % c.items.len().max(1))
    }
    pub fn research_command(&self, scene: &Scene, uid: &str, index: usize) -> Option<Command> {
        if self.production_gathering(uid) {
            return None;
        }
        let r = self.research_choice(scene, uid, index)?;
        let v = &self.entities[uid];
        if number(v, "productionType") == 0 {
            Some(Command::Start {
                uid: uid.into(),
                recipe: r.id,
            })
        } else {
            Some(Command::Collect {
                uid: uid.into(),
                recipe: r.id,
                started: number(v, "productionStartTime"),
            })
        }
    }
    pub fn research_access(&self, scene: &Scene, r: &Research) -> Result<(), String> {
        // The detail's normal Start callback checks the parent even when
        // an imported paid-access flag bypassed the list's restrictions.
        if !self.research_ready(r.parent) {
            return Err(msg!(research.finish_previous_research_first; self.language_id()).into());
        }
        self.research_dialog_access(scene, r)
    }
    /// ResearchDialog.updateUnit: payment bypasses LEVEL only. The access
    /// button stays hidden while a parent research or required factory is absent.
    pub fn can_buy_research_access(&self, r: &Research) -> bool {
        !self.research_ready(r.id)
            && self.resources["level"] < r.min_level
            && self.research_ready(r.parent)
            && !self
                .systems
                .as_ref()
                .is_some_and(|s| s.flag(&format!("ResearchUnlock-{}", r.id)))
            && (r.entity == 0
                || self.entities.values().any(|v| {
                    number(v, "type") == r.entity as i64
                        && [0, 3].contains(&number(v, "state"))
                        && v["isDeleted"] != true
                }))
    }
    pub fn research_dialog_access(&self, scene: &Scene, r: &Research) -> Result<(), String> {
        if self.research_ready(r.id) {
            return Err(msg!(research.already_researched; self.language_id()).into());
        }
        if self
            .systems
            .as_ref()
            .is_some_and(|s| s.flag(&format!("ResearchUnlock-{}", r.id)))
        {
            return Ok(());
        }
        if !self.research_ready(r.parent) {
            return Err(msg!(research.finish_previous_research_first; self.language_id()).into());
        }
        // UserProfile.isBuildingExist counts completed OR damaged structures,
        // but never unfinished/deleted ones.
        if r.entity != 0
            && !self.entities.values().any(|v| {
                number(v, "type") == r.entity as i64
                    && [0, 3].contains(&number(v, "state"))
                    && v["isDeleted"] != true
            })
        {
            let name = scene
                .world
                .as_ref()
                .and_then(|c| c.catalog.get(&r.entity))
                .map_or(msg!(research.required_building; self.language_id()), |d| {
                    d.name.as_str()
                });
            return Err(format_msg!(
                research.build_first_name,
                self.language_id(),
                name = name
            ));
        }
        if self.resources["level"] < r.min_level
            && !self
                .systems
                .as_ref()
                .is_some_and(|s| s.flag(&format!("ResearchUnlock-{}", r.id)))
        {
            return Err(format_msg!(
                construction.level_required,
                self.language_id(),
                r.min_level
            ));
        }
        Ok(())
    }
    fn research_job<'profile, 'pack>(
        &'profile self,
        scene: &'pack Scene,
        uid: &str,
        id: u32,
    ) -> Result<(&'profile serde_json::Value, &'pack Research), String> {
        let v = self
            .entities
            .get(uid)
            .ok_or(msg!(research.research_center_not_found, ru))?;
        if number(v, "type") != i64::from(crate::tuning::facility::RESEARCH_CENTER)
            || number(v, "state") != 3
            || v["isDeleted"] == true
            || v["isInBattle"] == true
        {
            return Err(msg!(research.research_center_unavailable, ru).into());
        }
        let r = scene
            .research
            .as_ref()
            .and_then(|c| c.items.get(&id))
            .ok_or(msg!(cancel.research_not_found, ru))?;
        Ok((v, r))
    }

    fn check_research_ready(
        &self,
        uid: &str,
        v: &serde_json::Value,
        r: &Research,
        started: i64,
        now: i64,
    ) -> Result<(), String> {
        if number(v, "productionType") != i64::from(r.id)
            || number(v, "productionStartTime") != started
            || self.research_ready(r.id)
        {
            return Err(msg!(research.research_completed_or_changed; self.language_id()).into());
        }
        let seconds = self.study_seconds(uid, r.id, started, u64::MAX)?;
        if started.checked_add(seconds).is_none_or(|end| now <= end) {
            return Err(msg!(research.research_not_complete_yet; self.language_id()).into());
        }
        Ok(())
    }

    pub(crate) fn check_research_gather(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        started: i64,
        now: i64,
    ) -> Result<(), String> {
        let (entity, recipe) = self.research_job(scene, uid, id)?;
        self.check_research_ready(uid, entity, recipe, started, now)
    }

    pub fn research_apply(
        &self,
        scene: &Scene,
        cmd: &Command,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.apply_research(scene, cmd, wall, false, None, false)
    }
    pub(crate) fn research_after_gather(
        &self,
        scene: &Scene,
        cmd: &Command,
        wall: i64,
        at_ms: Option<i64>,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        self.apply_research(scene, cmd, wall, true, at_ms, authoritative)
    }
    pub(crate) fn research_apply_online(
        &self,
        scene: &Scene,
        cmd: &Command,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.apply_research(scene, cmd, wall, false, None, true)
    }

    fn apply_research(
        &self,
        scene: &Scene,
        cmd: &Command,
        wall: i64,
        gathered: bool,
        at_ms: Option<i64>,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        if self.production_gathering(cmd.uid()) {
            return Err(msg!(research.research_collection_in_progress; self.language_id()).into());
        }
        let uid = cmd.uid();
        let id = match cmd {
            Command::Start { recipe, .. } | Command::Collect { recipe, .. } => *recipe,
        };
        let (v, r) = self.research_job(scene, uid, id)?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        let mut gains = BTreeMap::new();
        let (kind, message) = match cmd {
            Command::Start { .. } => {
                self.research_access(scene, r)?;
                if number(v, "productionType") != 0
                    || self
                        .entities
                        .values()
                        .any(|e| e["isDeleted"] != true && number(e, "productionType") == id as i64)
                {
                    return Err(
                        msg!(research.research_already_in_progress; self.language_id()).into(),
                    );
                }
                if r.seconds <= 0
                    || now
                        .checked_add(r.seconds)
                        .is_none_or(|end| end >= i32::MAX as i64)
                {
                    return Err("Invalid research timer".into());
                }
                for (item, count) in &r.items {
                    if *count < 0
                        || self.inventory.get(&item.to_string()).copied().unwrap_or(0) < *count
                    {
                        return Err(msg!(research.missing_materials; self.language_id()).into());
                    }
                }
                for (k, n) in &r.cost {
                    if *n < 0 || !["playMoney", "fuel", "iron"].contains(&k.as_str()) {
                        return Err("Invalid research cost".into());
                    }
                    adjust(&mut next.resources, k, -n)?;
                    gains.insert(k.clone(), -n);
                }
                for (item, count) in &r.items {
                    adjust(&mut next.inventory, &item.to_string(), -count)?;
                    gains.insert(format!("item:{item}"), -count);
                }
                let e = next.entities.get_mut(uid).unwrap();
                e["productionType"] = id.into();
                e["productionStartTime"] = now.into();
                if let Some(c) = &scene.progression {
                    next.systems
                        .as_mut()
                        .unwrap()
                        .event(c, self.resources["level"], 51, id)?;
                }
                (
                    EventKind::ResearchStart,
                    format_msg!(research.research_started, self.language_id(), r.name),
                )
            }
            Command::Collect { started, .. } => {
                self.check_research_ready(uid, v, r, *started, now)?;
                let e = next.entities.get_mut(uid).unwrap();
                e["productionType"] = 0.into();
                e["productionStartTime"] = 0.into();
                let s = next.systems.as_mut().unwrap();
                s.set(format!("Research-{id}"), 1);
                s.achievement("complete_researches", 1, false);
                if let Some(c) = scene.progression.as_ref().filter(|_| !gathered) {
                    s.event(c, self.resources["level"], 52, id)?;
                }
                // Original research block + falling item unlock training/quests,
                // but have NO XP/resource reward. Never invent one here.
                (
                    EventKind::ResearchFinish,
                    format_msg!(
                        research.research_complete_training_unlocked,
                        self.language_id(),
                        r.name
                    ),
                )
            }
        };
        next.building_receipt(now, uid, id, kind, gains, vec![])?;
        next.actions.last_mut().unwrap().at_ms = at_ms;
        if authoritative {
            next.validate_header(scene)?;
        } else {
            next.validate(scene)?;
        }
        Ok((next, message))
    }
    /// ResearchDialog::onResearchUnitBuy consumes available inputs and pays
    /// for the remainder plus the complete original timer, atomically.
    pub fn buy_research(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let v = self
            .entities
            .get(uid)
            .ok_or(msg!(research.research_center_not_found; self.language_id()))?;
        if number(v, "type") != i64::from(crate::tuning::facility::RESEARCH_CENTER)
            || number(v, "state") != 3
            || v["isDeleted"] == true
            || v["isInBattle"] == true
        {
            return Err(msg!(research.research_center_unavailable; self.language_id()).into());
        }
        if number(v, "productionType") != 0 {
            return Err(msg!(research.research_center_busy; self.language_id()).into());
        }
        let r = scene
            .research
            .as_ref()
            .and_then(|c| c.items.get(&id))
            .ok_or(msg!(cancel.research_not_found; self.language_id()))?;
        self.research_dialog_access(scene, r)?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let quote = self.research_quote(scene, r)?;
        let mut next = self.clone();
        next.charge_cash(quote.cash)?;
        let mut gains = BTreeMap::from([("realMoney".into(), -quote.cash)]);
        for (key, used) in quote.consume {
            if let Some(item) = key.strip_prefix("item:") {
                adjust(&mut next.inventory, item, -used)?;
            } else {
                adjust(&mut next.resources, &key, -used)?;
            }
            gains.insert(key, -used);
        }
        let s = next.systems.as_mut().ok_or("Missing research state")?;
        s.set(format!("Research-{id}"), 1);
        s.achievement("complete_researches", 1, false);
        if let Some(c) = &scene.progression {
            for event in [51, 52] {
                s.event(c, self.resources["level"], event, id)?;
            }
        }
        next.building_receipt(now, uid, id, EventKind::ResearchBuy, gains, vec![])?;
        next.validate(scene)?;
        Ok((
            next,
            format_msg!(
                research.researched,
                self.language_id(),
                scene.item_name(r.unit, &r.name)
            ),
        ))
    }
    pub fn unlock_research(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let v = self
            .entities
            .get(uid)
            .ok_or(msg!(research.research_center_not_found; self.language_id()))?;
        if number(v, "type") != i64::from(crate::tuning::facility::RESEARCH_CENTER)
            || number(v, "state") != 3
            || number(v, "productionType") != 0
            || v["isDeleted"] == true
            || v["isInBattle"] == true
        {
            return Err(msg!(research.research_center_unavailable; self.language_id()).into());
        }
        let r = scene
            .research
            .as_ref()
            .and_then(|c| c.items.get(&id))
            .ok_or(msg!(cancel.research_not_found; self.language_id()))?;
        if !self.can_buy_research_access(r) {
            return Err(msg!(research.early_access_locked; self.language_id()).into());
        }
        if r.unlock_price <= 0 {
            return Err(msg!(research.missing_original_access_price; self.language_id()).into());
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        next.charge_cash(r.unlock_price)?;
        next.systems
            .as_mut()
            .unwrap()
            .set(format!("ResearchUnlock-{id}"), 1);
        next.building_receipt(
            now,
            uid,
            id,
            EventKind::ResearchUnlock,
            BTreeMap::from([("realMoney".into(), -r.unlock_price)]),
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            format_msg!(
                research.unlocked,
                self.language_id(),
                scene.item_name(r.unit, &r.name)
            ),
        ))
    }
    pub fn validate_research(&self, scene: &Scene) -> Result<(), String> {
        let c = scene.research.as_ref().unwrap();
        let mut completed = HashSet::new();
        let mut unlocked = HashSet::new();
        for a in self
            .actions
            .of_kind("research_unlock")
            .filter(|a| a.kind == "research_unlock")
        {
            let r = order::resolve(a)?.study(a.recipe)?;
            if !c.items.contains_key(&a.recipe)
                || !unlocked.insert(a.recipe)
                || !self
                    .systems
                    .as_ref()
                    .is_some_and(|s| s.flag(&format!("ResearchUnlock-{}", a.recipe)))
                || self.entities.get(&a.uid).is_none_or(|e| {
                    number(e, "type") != i64::from(crate::tuning::facility::RESEARCH_CENTER)
                })
                || !a.entropy.is_empty()
                || r.unlock_price <= 0
                || a.gains != BTreeMap::from([("realMoney".into(), -r.unlock_price)])
            {
                return Err("Invalid research access receipt".into());
            }
        }

        for a in self
            .actions
            .iter()
            .filter(|a| matches!(a.kind.as_str(), "research_finish" | "research_buy"))
        {
            if !c.items.contains_key(&a.recipe)
                || !completed.insert(a.recipe)
                || !self.research_ready(a.recipe)
                || !a.entropy.is_empty()
                || (a.kind == "research_finish" && !a.gains.is_empty())
                || a.at > self.last_action_time
            {
                return Err("Invalid native research receipt".into());
            }
            if a.kind == "research_buy" {
                if self.entities.get(&a.uid).is_none_or(|e| {
                    number(e, "type") != i64::from(crate::tuning::facility::RESEARCH_CENTER)
                }) {
                    return Err("Invalid paid research receipt".into());
                }
                validate_study_purchase(a)?;
                continue;
            }
            let start = self
                .actions
                .order_start(&a.uid, a.recipe, "research_start", None, a.sequence)
                .map(|b| b.at)
                .or_else(|| {
                    scene
                        .entities
                        .iter()
                        .find(|e| {
                            e.uid == a.uid
                                && number(&e.archived, "productionType") == a.recipe as i64
                        })
                        .map(|e| number(&e.archived, "productionStartTime"))
                });
            let start = start.ok_or("Research completion has no valid start")?;
            let seconds = self.study_seconds(&a.uid, a.recipe, start, a.sequence)?;
            if self
                .production_forced_start(&a.uid, a.recipe, start, a.sequence)
                .checked_add(seconds)
                .is_none_or(|end| a.at <= end)
            {
                return Err("Research completion has no valid start".into());
            }
        }
        Ok(())
    }
    pub fn research_panel(
        &self,
        scene: &Scene,
        uid: &str,
        index: usize,
        wall: i64,
    ) -> Option<(String, String)> {
        let r = self.research_choice(scene, uid, index)?;
        let e = &self.entities[uid];
        if number(e, "productionType") != 0 {
            let started = number(e, "productionStartTime");
            let left = started + self.study_seconds(uid, r.id, started, u64::MAX).ok()?
                - self.clock(scene.economy.as_ref()?, wall).ok()?
                + 1;
            return Some((
                format!(
                    "{} · {}",
                    r.name,
                    if left > 0 {
                        format_msg!(
                            research.time_left,
                            self.language_id(),
                            crate::world_markers::timer(scene, left)
                        )
                    } else {
                        msg!(research.ready; self.language_id()).into()
                    }
                ),
                if left > 0 {
                    msg!(production.wait; self.language_id()).into()
                } else {
                    msg!(ui.complete_research; self.language_id()).into()
                },
            ));
        }
        let cost = r
            .cost
            .iter()
            .map(|(k, n)| format!("{n} {}", crate::production::resource_name(k)))
            .chain(r.items.iter().map(|(id, n)| {
                format!(
                    "{n} {}",
                    scene
                        .progression
                        .as_ref()
                        .and_then(|c| c.special_items.get(id))
                        .map_or(msg!(research.materials; self.language_id()), |v| v
                            .name
                            .as_str())
                )
            }))
            .collect::<Vec<_>>()
            .join(", ");
        Some((
            format_msg!(
                research.price_duration,
                self.language_id(),
                r.name,
                r.seconds / 60,
                cost = cost
            ),
            self.research_access(scene, r)
                .err()
                .unwrap_or_else(|| msg!(research.start_research; self.language_id()).into()),
        ))
    }
}
