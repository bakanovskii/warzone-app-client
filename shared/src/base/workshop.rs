//! Original XMLRecipes crafting/training; transactions never execute guest code.
use crate::production::EventKind;
use crate::world::NewPlacement;
use crate::{
    Scene,
    construction::{LABORATORY, source_building},
    entity_guid::entity_guid_from_words,
    production::{Command, ProductionSource, State, adjust, number},
    systems::Award,
    world::{NE, NW, SE, SW},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Recipe {
    pub id: u32,
    pub name: String,
    pub seconds: i64,
    pub min_level: i64,
    pub research: u32,
    pub unlock_price: i64,
    pub cost: BTreeMap<String, i64>,
    pub items: BTreeMap<u32, i64>,
    pub output: u32,
    pub experience: i64,
    pub probability: i32,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub recipes: BTreeMap<u32, Recipe>,
    pub buildings: BTreeMap<u32, Vec<u32>>,
    pub population: BTreeMap<u32, i64>,
}
impl Recipe {
    pub fn unit(&self) -> bool {
        (2000..2999).contains(&self.output)
    }
    // All four factory recipes, including their academy discounts, had even
    // prices and durations. Reconstruct the terms on pre-discount receipts.
    pub(crate) fn restore_factory_terms(&mut self) {
        if crate::balance::FACTORY_RECIPES.contains(&self.id) {
            self.seconds *= 2;
            for cost in self.cost.values_mut() {
                *cost *= 2;
            }
        }
    }
}
fn check_material_ready(
    v: &serde_json::Value,
    r: &Recipe,
    started: i64,
    now: i64,
) -> Result<(), String> {
    if r.unit() {
        return Err(msg!(workshop.place_the_trained_squad_on_your_base, ru).into());
    }
    if number(v, "productionType") != i64::from(r.id) || number(v, "productionStartTime") != started
    {
        return Err(msg!(workshop.production_already_collected, ru).into());
    }
    if started.checked_add(r.seconds).is_none_or(|end| now <= end) {
        return Err(msg!(workshop.production_not_finished_yet, ru).into());
    }
    Ok(())
}

/// Older gather receipts have second precision. They are still deferred
/// deliveries and must not advance collection objectives a second time.
#[derive(Clone, Copy)]
enum WorkshopDelivery {
    Direct,
    Gathered { at_ms: Option<i64> },
}

impl State {
    pub fn workshop_choice(&self, scene: &Scene, uid: &str, index: usize) -> Option<Recipe> {
        if self.workshop_treating(scene, uid) {
            return None;
        }
        let c = scene.workshop.as_ref()?;
        let v = self.entities.get(uid)?;
        let ids = c.buildings.get(&(number(v, "type") as u32))?;
        let id = if number(v, "productionType") != 0 {
            number(v, "productionType") as u32
        } else {
            *ids.get(index % ids.len().max(1))?
        };
        let r = c.recipes.get(&id)?;
        self.display_recipe(scene, uid, v, r).ok()
    }
    fn display_recipe(
        &self,
        scene: &Scene,
        uid: &str,
        v: &serde_json::Value,
        r: &Recipe,
    ) -> Result<Recipe, String> {
        if number(v, "productionType") != i64::from(r.id) {
            return Ok(self.upgraded_recipe(scene, r, self.revision + 1));
        }
        let sequence =
            self.workshop_origin_sequence(uid, r.id, number(v, "productionStartTime"), u64::MAX);
        let mut paid = self.paid_training(r.id, sequence)?;
        paid.name.clone_from(&r.name);
        Ok(paid)
    }
    pub fn workshop_command(&self, scene: &Scene, uid: &str, index: usize) -> Option<Command> {
        if self.production_gathering(uid) {
            return None;
        }
        let r = self.workshop_choice(scene, uid, index)?;
        let v = self.entities.get(uid)?;
        Some(if number(v, "productionType") == 0 {
            Command::Start {
                uid: uid.into(),
                recipe: r.id,
            }
        } else {
            Command::Collect {
                uid: uid.into(),
                recipe: r.id,
                started: number(v, "productionStartTime"),
            }
        })
    }
    pub(crate) fn workshop_recipe(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
    ) -> Result<Recipe, String> {
        if self.workshop_treating(scene, uid) {
            return Err(msg!(lifecycle.recovery_in_progress; self.language_id()).into());
        }
        let v = self
            .entities
            .get(uid)
            .ok_or(msg!(inventory.building_not_found; self.language_id()))?;
        if number(v, "state") != 3 || v["isDeleted"] == true || v["isInBattle"] == true {
            return Err(msg!(speedup.building_unavailable; self.language_id()).into());
        }
        let c = scene
            .workshop
            .as_ref()
            .ok_or(msg!(workshop.workshop_unavailable; self.language_id()))?;
        if !c
            .buildings
            .get(&(number(v, "type") as u32))
            .is_some_and(|v| v.contains(&id))
        {
            return Err(
                msg!(shortfall.recipe_and_building_do_not_match; self.language_id()).into(),
            );
        }
        let r = c
            .recipes
            .get(&id)
            .ok_or(msg!(inventory.recipe_not_found; self.language_id()))?;
        if r.id != id || r.seconds <= 0 || r.experience < 0 {
            return Err("Invalid workshop recipe".into());
        }
        self.display_recipe(scene, uid, v, r)
    }
    pub(crate) fn workshop_clock(&self, scene: &Scene, wall: i64) -> Result<i64, String> {
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        Ok(now)
    }
    pub fn workshop_access(&self, r: &Recipe) -> Result<(), String> {
        let s = self.systems.as_ref().ok_or("Missing native preferences")?;
        if r.research != 0 && !s.flag(&format!("Research-{}", r.research)) {
            return Err(format_msg!(
                workshop.research_required,
                self.language_id(),
                r.research
            ));
        }
        if self.resources["level"] < r.min_level && !s.flag(&format!("RecipeUnlock-{}", r.id)) {
            return Err(format_msg!(
                construction.level_required,
                self.language_id(),
                r.min_level
            ));
        }
        Ok(())
    }
    pub fn population(&self, scene: &Scene) -> (i64, i64) {
        let Some(c) = &scene.workshop else {
            return (0, 0);
        };
        let mut used = 0;
        let mut maximum = 0;
        let mut amounts = std::collections::BTreeMap::new();
        for v in self.entities.values().filter(|v| {
            v["isDeleted"] != true || crate::unit_recovery::visible(v, self.last_action_time)
        }) {
            let id = number(v, "type") as u32;
            let unit = (2000..2999).contains(&id);
            let capacity = (1000..1999).contains(&id) && number(v, "state") == 3;
            if !unit && !capacity {
                continue;
            }
            let amount = *amounts.entry(id).or_insert_with(|| {
                self.upgraded_stat(
                    scene,
                    id,
                    "population",
                    c.population.get(&id).copied().unwrap_or(0),
                )
            });
            if unit {
                used += amount;
            }
            if capacity {
                maximum += amount;
            }
        }
        (used, maximum)
    }
    pub fn unit_ready(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        started: i64,
        wall: i64,
    ) -> Result<Recipe, String> {
        let r = self.workshop_recipe(scene, uid, id)?;
        let now = self.workshop_clock(scene, wall)?;
        let v = &self.entities[uid];
        if !r.unit()
            || number(v, "productionType") != id as i64
            || number(v, "productionStartTime") != started
        {
            return Err(msg!(workshop.already_placed; self.language_id()).into());
        }
        if started.checked_add(r.seconds).is_none_or(|end| now <= end) {
            return Err(msg!(workshop.training_not_finished_yet; self.language_id()).into());
        }
        let (used, max) = self.population(scene);
        let need = scene
            .workshop
            .as_ref()
            .unwrap()
            .population
            .get(&r.output)
            .copied()
            .ok_or("Missing unit population")?;
        let need = self.upgraded_stat(scene, r.output, "population", need);
        if need > 0 && used + need > max {
            return Err(format_msg!(
                workshop.army_full,
                self.language_id(),
                used = used,
                max = max
            ));
        }
        Ok(r)
    }
    pub(crate) fn check_workshop_gather(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        started: i64,
        now: i64,
    ) -> Result<(), String> {
        let recipe = self.workshop_recipe(scene, uid, id)?;
        check_material_ready(&self.entities[uid], &recipe, started, now)?;
        if recipe.probability > 0
            && self
                .inventory
                .get(&recipe.output.to_string())
                .is_some_and(|&count| count >= i64::from(i32::MAX) - 1)
        {
            return Err("Inventory quantity outside supported range".into());
        }
        Ok(())
    }

    pub fn workshop_apply(
        &self,
        scene: &Scene,
        cmd: &Command,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        self.apply_workshop(scene, cmd, wall, WorkshopDelivery::Direct, false, entropy)
    }
    pub(crate) fn workshop_apply_online(
        &self,
        scene: &Scene,
        cmd: &Command,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        self.apply_workshop(scene, cmd, wall, WorkshopDelivery::Direct, true, entropy)
    }

    pub(crate) fn workshop_after_gather(
        &self,
        scene: &Scene,
        cmd: &Command,
        wall: i64,
        at_ms: Option<i64>,
        authoritative: bool,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        self.apply_workshop(
            scene,
            cmd,
            wall,
            WorkshopDelivery::Gathered { at_ms },
            authoritative,
            entropy,
        )
    }
    fn apply_workshop(
        &self,
        scene: &Scene,
        cmd: &Command,
        wall: i64,
        delivery: WorkshopDelivery,
        authoritative: bool,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        if self.production_gathering(cmd.uid()) {
            return Err(msg!(gather.production_collection_in_progress; self.language_id()).into());
        }
        let uid = cmd.uid();
        let id = match cmd {
            Command::Start { recipe, .. } | Command::Collect { recipe, .. } => *recipe,
        };
        let r = self.workshop_recipe(scene, uid, id)?;
        let now = self.workshop_clock(scene, wall)?;
        let v = &self.entities[uid];
        let mut next = self.clone();
        let mut gains = BTreeMap::new();
        let mut words = vec![];
        let kind = match cmd {
            Command::Start { .. } => {
                if number(v, "productionType") != 0 {
                    return Err(msg!(workshop.production_in_progress; self.language_id()).into());
                }
                self.workshop_access(&r)?;
                if now
                    .checked_add(r.seconds)
                    .is_none_or(|end| end >= i32::MAX as i64)
                {
                    return Err(
                        msg!(production.timer_outside_supported_range; self.language_id()).into(),
                    );
                }
                for (item, count) in &r.items {
                    if *count < 0
                        || self.inventory.get(&item.to_string()).copied().unwrap_or(0) < *count
                    {
                        return Err(format_msg!(
                            production.not_enough,
                            self.language_id(),
                            material_name(scene, *item)
                        ));
                    }
                }
                for (key, cost) in &r.cost {
                    if *cost < 0
                        || !["playMoney", "realMoney", "fuel", "iron"].contains(&key.as_str())
                    {
                        return Err("Invalid workshop cost".into());
                    }
                    adjust(&mut next.resources, key, -cost)?;
                    gains.insert(key.clone(), -cost);
                    if key == "realMoney" {
                        let s = next.systems.as_mut().unwrap();
                        s.set(
                            "realMoneyFree".into(),
                            (s.integer("realMoneyFree") - cost).max(0),
                        );
                    }
                }
                for (item, count) in &r.items {
                    adjust(&mut next.inventory, &item.to_string(), -count)?;
                    gains.insert(format!("item:{item}"), -count);
                }
                let e = next.entities.get_mut(uid).unwrap();
                e["productionType"] = id.into();
                e["productionStartTime"] = now.into();
                next.production_progress(scene, "start", id, self.resources["level"], &gains)?;
                EventKind::WorkshopStart
            }
            Command::Collect { started, .. } => {
                check_material_ready(v, &r, *started, now)?;
                if !next.at_top_experience(scene) {
                    next.award(
                        &Award {
                            kind: "experience".into(),
                            count: r.experience.to_string(),
                            item_id: 0,
                        },
                        scene,
                        now,
                        &mut gains,
                    )?;
                }
                let terms = self.order_terms(uid, id, *started, u64::MAX)?;
                let word = entropy()?;
                words.push(word);
                if terms.roll(word, r.probability) {
                    let delta = next.add_special_item(r.output, 1)?;
                    gains.insert(format!("item:{}", r.output), delta);
                    if source_building(number(v, "type") as u32) == LABORATORY
                        && let Some(s) = &mut next.systems
                    {
                        s.achievement("produce_items", delta, false);
                    }
                }
                let e = next.entities.get_mut(uid).unwrap();
                e["productionType"] = 0.into();
                e["productionStartTime"] = 0.into();
                next.production_progress(
                    scene,
                    match delivery {
                        WorkshopDelivery::Gathered { .. } => "gather_collect",
                        WorkshopDelivery::Direct => "collect",
                    },
                    id,
                    self.resources["level"],
                    &gains,
                )?;
                next.update_level(scene, now, &mut gains)?;
                EventKind::WorkshopCollect
            }
        };
        next.building_receipt(now, uid, id, kind, gains, words)?;
        if kind == EventKind::WorkshopStart {
            next.record_vehicle_timer_start(id);
        }
        if let WorkshopDelivery::Gathered { at_ms } = delivery {
            next.actions.last_mut().unwrap().at_ms = at_ms;
        }
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            if kind == EventKind::WorkshopStart {
                format_msg!(workshop.started, self.language_id(), r.name)
            } else {
                format_msg!(
                    workshop.received,
                    self.language_id(),
                    material_name(scene, r.output)
                )
            },
        ))
    }
    pub fn place_trained_unit(
        &self,
        scene: &Scene,
        source: &ProductionSource,
        placement: NewPlacement,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        self.place_trained_unit_checked(scene, source, placement, wall, false, entropy)
    }
    pub(crate) fn place_trained_unit_checked(
        &self,
        scene: &Scene,
        source: &ProductionSource,
        placement: NewPlacement,
        wall: i64,
        authoritative: bool,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        let NewPlacement {
            id,
            x,
            y,
            direction,
        } = placement;
        let r = self.unit_ready(scene, &source.uid, id, source.started, wall)?;
        if ![SE, SW, NE, NW].contains(&direction) {
            return Err(msg!(workshop.invalid_squad_orientation; self.language_id()).into());
        }
        self.placement_type(scene, r.output, "", x, y, direction)?;
        let now = self.workshop_clock(scene, wall)?;
        let mut words = [0; 6];
        for v in &mut words {
            *v = entropy()?;
        }
        let uid = entity_guid_from_words(words);
        if self.entities.contains_key(&uid) {
            return Err(msg!(workshop.duplicate_squad_identifier; self.language_id()).into());
        }
        let mut next = self.clone();
        let mut gains = BTreeMap::new();
        let v = json!({"uid":uid,"type":r.output,"x":x+16,"y":y+16,"direction":direction,"state":0,"buildStep":0,"buildStartTime":0,"buildTotalTime":0,"productionType":0,"productionStartTime":0,"isDeleted":false,"isInBattle":false,"fraction":"player"});
        next.entities.insert(uid.clone(), v);
        let factory = next.entities.get_mut(&source.uid).unwrap();
        factory["productionType"] = 0.into();
        factory["productionStartTime"] = 0.into();
        if !next.at_top_experience(scene) {
            next.award(
                &Award {
                    kind: "experience".into(),
                    count: r.experience.to_string(),
                    item_id: 0,
                },
                scene,
                now,
                &mut gains,
            )?;
        }
        if let Some(c) = &scene.progression {
            let s = next.systems.as_mut().unwrap();
            s.event(c, self.resources["level"], 5, r.output)?;
            s.achievement("train_units", 1, false);
            s.set("firstUnitPlacing".into(), 0);
            s.set("FirstUnitPlacing".into(), 0);
            s.set("FirstUnitPlacingDialog".into(), 0);
        }
        next.update_level(scene, now, &mut gains)?;
        next.selected = Some(uid.clone());
        next.building_receipt(now, &uid, id, EventKind::UnitTrain, gains, words.to_vec())?;
        next.actions.last_mut().unwrap().source = Some(source.clone());
        next.validate_training_source(scene, source, id, next.revision)?;
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            msg!(workshop.squad_placed_on_base; self.language_id()).into(),
        ))
    }
    pub(crate) fn validate_training_source(
        &self,
        scene: &Scene,
        source: &ProductionSource,
        recipe: u32,
        sequence: u64,
    ) -> Result<(), String> {
        let original_start = self.production_origin(&source.uid, recipe, source.started, sequence);
        let imported = scene
            .entities
            .iter()
            .find(|e| e.uid == source.uid)
            .is_some_and(|e| {
                number(&e.archived, "productionType") == recipe as i64
                    && number(&e.archived, "productionStartTime") == original_start
            });
        let starts = self
            .actions
            .order_start(
                &source.uid,
                recipe,
                "workshop_start",
                Some(original_start),
                sequence,
            )
            .is_some();
        if !imported && !starts {
            return Err("Unit source has no production start".into());
        }
        if self.actions.training_uses(source).take(2).count() != 1 {
            return Err("Training source consumed more than once".into());
        }
        Ok(())
    }
    pub fn validate_trained_unit(&self, scene: &Scene, uid: &str) -> Result<(), String> {
        self.validate_trained_unit_at(
            scene,
            uid,
            &crate::world::PlacementCheck::for_save(self, scene),
        )
    }
    pub(crate) fn validate_trained_unit_at(
        &self,
        scene: &Scene,
        uid: &str,
        placement: &crate::world::PlacementCheck<'_>,
    ) -> Result<(), String> {
        let v = &self.entities[uid];
        let c = scene.workshop.as_ref().ok_or("Missing training rules")?;
        let id = number(v, "type") as u32;
        let mut receipts = self.actions.for_uid_kind(uid, "unit_train");
        let a = receipts
            .next()
            .filter(|_| receipts.next().is_none())
            .ok_or("Unit has no unique training receipt")?;
        let r = c
            .recipes
            .get(&a.recipe)
            .filter(|r| r.unit() && r.output == id)
            .ok_or("Invalid unit recipe")?;
        let source = a.source.as_ref().ok_or("Missing unit production source")?;
        let sequence = self.workshop_origin_sequence(&source.uid, r.id, source.started, a.sequence);
        let r = self.paid_training(r.id, sequence)?;
        let factory = self
            .entities
            .get(&source.uid)
            .ok_or("Missing source factory")?;
        if !c
            .buildings
            .get(&(number(factory, "type") as u32))
            .is_some_and(|ids| ids.contains(&r.id))
            || source
                .started
                .checked_add(r.seconds)
                .is_none_or(|end| a.at <= end)
            || a.at > self.last_action_time
            || source.started <= 0
            || a.entropy.len() != 6
            || entity_guid_from_words(a.entropy.clone().try_into().unwrap()) != uid
            || v["uid"] != uid
            || number(v, "state") != 0
            || v["fraction"] != "player"
            || v["isInBattle"] != serde_json::Value::Bool(self.unit_in_mission(uid))
            || !v["isDeleted"].is_boolean()
            || number(v, "productionType") != 0
            || number(v, "buildTotalTime") != 0
            || ![SE, SW, NE, NW].contains(&(number(v, "direction") as u32))
        {
            return Err("Invalid trained unit state/origin".into());
        }
        self.validate_training_source(scene, source, r.id, a.sequence)?;
        if ["x", "y"]
            .iter()
            .any(|k| v[k].as_i64().is_none_or(|n| !(0..128).contains(&n)))
        {
            return Err("Invalid trained unit position".into());
        }
        if v["isDeleted"] != true {
            placement.check(
                id,
                uid,
                number(v, "x") as i32 - 16,
                number(v, "y") as i32 - 16,
                number(v, "direction") as u32,
            )?;
        }
        self.catalog_entity(scene, v, None)?;
        Ok(())
    }
    pub fn validate_workshop(&self, scene: &Scene) -> Result<(), String> {
        self.validate_workshop_unlocks(scene)?;
        let c = scene.workshop.as_ref().unwrap();
        let mut started = std::collections::BTreeMap::new();
        for a in self
            .actions
            .of_kind("workshop_start")
            .filter(|a| a.kind == "workshop_start")
        {
            let previous: Option<&crate::production::Action> = started.insert((&a.uid, a.at), a);
            let duplicate = previous.is_some_and(|previous| {
                !self.actions.order_at(&a.uid, previous.at).any(|cancel| {
                    cancel.kind == "process_cancel"
                        && cancel.uid == a.uid
                        && cancel.recipe == previous.recipe
                        && cancel.sequence > previous.sequence
                        && cancel.sequence < a.sequence
                        && cancel
                            .source
                            .as_ref()
                            .is_some_and(|s| s.started == previous.at)
                })
            });
            if duplicate || !c.recipes.contains_key(&a.recipe) {
                return Err("Invalid/duplicate workshop start".into());
            }
        }
        Ok(())
    }
    pub fn workshop_panel(
        &self,
        scene: &Scene,
        uid: &str,
        index: usize,
        wall: i64,
    ) -> Option<(String, String)> {
        let v = self.entities.get(uid)?;
        let id = number(v, "type") as u32;
        if (2000..2999).contains(&id) && scene.workshop.is_some() {
            let (used, max) = self.population(scene);
            let need = scene
                .workshop
                .as_ref()?
                .population
                .get(&id)
                .copied()
                .unwrap_or(0);
            let need = self.upgraded_stat(scene, id, "population", need);
            return Some((
                format_msg!(
                    workshop.squad_capacity,
                    self.language_id(),
                    used = used,
                    max = max,
                    need = need
                ),
                String::new(),
            ));
        }
        let r = self.workshop_choice(scene, uid, index)?;
        let v = &self.entities[uid];
        if number(v, "productionType") != 0 {
            let left = number(v, "productionStartTime") + r.seconds
                - self.clock(scene.economy.as_ref()?, wall).unwrap_or(0)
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
                } else if r.unit() {
                    msg!(workshop.place_squad; self.language_id()).into()
                } else {
                    msg!(workshop.collect_material; self.language_id()).into()
                },
            ));
        }
        let cost = r
            .cost
            .iter()
            .map(|(k, n)| format!("{n} {}", crate::production::resource_name(k)))
            .chain(
                r.items
                    .iter()
                    .map(|(id, n)| format!("{n} {}", material_name(scene, *id))),
            )
            .collect::<Vec<_>>()
            .join(", ");
        let (used, max) = self.population(scene);
        let access = self.workshop_access(&r).err();
        Some((
            format_msg!(
                workshop.duration_cost,
                self.language_id(),
                r.name,
                r.seconds / 60,
                if r.unit() {
                    format_msg!(
                        workshop.army_used_max,
                        self.language_id(),
                        used = used,
                        max = max
                    )
                } else {
                    String::new()
                },
                cost = cost
            ),
            access.unwrap_or_else(|| msg!(production.start; self.language_id()).into()),
        ))
    }
}

fn material_name(scene: &Scene, id: u32) -> String {
    scene
        .progression
        .as_ref()
        .and_then(|c| c.special_items.get(&id))
        .map(|i| i.name.clone())
        .unwrap_or_else(|| msg!(pricing.material, ru).into())
}

impl State {
    /// LaboratoryDialog.onUnlockAccess0x1ac371 pays once and sets Recipes flag.
    pub fn unlock_workshop_recipe(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let r = self.workshop_recipe(scene, uid, id)?;
        let now = self.workshop_clock(scene, wall)?;
        if self.workshop_access(&r).is_ok() {
            return Err(msg!(workshop.recipe_already_unlocked; self.language_id()).into());
        }
        if r.research != 0 && !self.research_ready(r.research) {
            return Err(msg!(workshop.complete_research_first; self.language_id()).into());
        }
        if r.unlock_price <= 0 {
            return Err(msg!(workshop.missing_recipe_unlock_price; self.language_id()).into());
        }
        let mut next = self.clone();
        next.charge_cash(r.unlock_price)?;
        next.systems
            .as_mut()
            .ok_or("Missing source preferences")?
            .set(format!("RecipeUnlock-{id}"), 1);
        next.building_receipt(
            now,
            uid,
            id,
            EventKind::WorkshopUnlock,
            BTreeMap::from([("realMoney".into(), -r.unlock_price)]),
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            msg!(workshop.recipe_unlocked; self.language_id()).into(),
        ))
    }
    fn validate_workshop_unlocks(&self, scene: &Scene) -> Result<(), String> {
        let mut seen = HashSet::new();
        for a in self
            .actions
            .of_kind("workshop_unlock")
            .filter(|a| a.kind == "workshop_unlock")
        {
            let r = crate::production::order::resolve(a)?
                .training
                .get(&a.recipe)
                .ok_or("Unknown unlocked workshop recipe")?;
            if !seen.insert(a.recipe)
                || r.unlock_price <= 0
                || a.gains != BTreeMap::from([("realMoney".into(), -r.unlock_price)])
                || !a.entropy.is_empty()
                || !self
                    .systems
                    .as_ref()
                    .is_some_and(|s| s.flag(&format!("RecipeUnlock-{}", a.recipe)))
                || !self.entities.get(&a.uid).is_some_and(|e| {
                    scene
                        .workshop
                        .as_ref()
                        .unwrap()
                        .buildings
                        .get(&(number(e, "type") as u32))
                        .is_some_and(|ids| ids.contains(&a.recipe))
                })
            {
                return Err("Invalid workshop unlock receipt".into());
            }
        }
        Ok(())
    }
}
