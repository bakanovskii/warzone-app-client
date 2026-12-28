//! Resource production recovered from XMLRecipes, Building and SceneMain.
//! No guest calls. Unsupported families stay archived and cannot be mutated.

pub mod cancel;
pub mod clock;
mod events;
pub mod facts;
pub mod gather;
pub(crate) mod order;
pub mod shortfall;
pub mod speedup;

use crate::Scene;
pub use events::{EventKind, ReceiptKind, ReceiptPolicy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Reward {
    pub count: i64,
    pub probability: i32,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Recipe {
    pub id: u32,
    pub seconds: i64,
    pub min_level: i64,
    #[serde(default)]
    pub unlock_price: Option<i64>,
    pub cost: BTreeMap<String, i64>,
    pub outputs: BTreeMap<String, Reward>,
    pub experience: i64,
    pub special_item: Option<u32>,
    pub special_probability: i32,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Building {
    pub recipes: Vec<u32>,
    pub storage: BTreeMap<String, i64>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub recipes: BTreeMap<u32, Recipe>,
    pub buildings: BTreeMap<u32, Building>,
    pub level_experience: BTreeMap<i64, i64>,
    pub inventory: BTreeMap<String, i64>,
    pub time_shift: i64,
    pub scope: String,
}
impl Config {
    pub fn game_time(&self, wall: i64) -> Result<i64, String> {
        let now = wall
            .checked_add(self.time_shift)
            .ok_or(msg!(production.invalid_time, ru))?;
        if now <= 0 || now > i32::MAX as i64 {
            return Err(msg!(production.time_outside_verified_timer_range, ru).into());
        }
        Ok(now)
    }
}

/// A preview or combat turn usually shares the same base objects as its
/// authoritative snapshot. Clone the map only for a command that edits it.
pub type Entities = crate::shared::Shared<BTreeMap<String, Value>>;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct State {
    pub format: String,
    pub seed_sha256: String,
    pub revision: u64,
    pub test_only: bool,
    pub resources: BTreeMap<String, i64>,
    pub inventory: BTreeMap<String, i64>,
    /// All imported entity fields, including currently unsupported productions.
    pub entities: Entities,
    pub camera: [f64; 3],
    pub selected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<facts::ProfileFacts>,
    /// Live proofs and the recent command suffix, in sequence order.
    pub actions: crate::action_history::ActionHistory,
    pub last_action_time: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub systems: Option<crate::systems::Systems>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission: Option<crate::mission::Session>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Action {
    #[serde(
        default,
        rename = "orderRules",
        skip_serializing_if = "Option::is_none"
    )]
    pub rules: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shop: Option<crate::shop::AccessReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ProductionSource>,
    pub sequence: u64,
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    pub uid: String,
    pub recipe: u32,
    pub kind: ReceiptKind,
    pub gains: BTreeMap<String, i64>,
    pub entropy: Vec<u32>,
    pub quest_events_pending: Vec<(u32, u32)>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ProductionSource {
    pub uid: String,
    pub started: i64,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Command {
    Start {
        uid: String,
        recipe: u32,
    },
    Collect {
        uid: String,
        recipe: u32,
        started: i64,
    },
}
impl Command {
    pub fn uid(&self) -> &str {
        match self {
            Self::Start { uid, .. } | Self::Collect { uid, .. } => uid,
        }
    }
}
/// A percentage counts winning outcomes in the range 0..100.
pub fn probability(word: u32, chance: i32) -> bool {
    ((word % 100) as i32) < chance
}
pub(crate) fn number(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or(0)
}

#[derive(Clone, Copy)]
enum Delivery {
    Direct,
    Reserved,
    ConfirmedLoss(i64),
}

/// Prices and timers on a collect action come from the order's own recipe.
/// Pass the same resolved terms to the preflight and the committed operation.
#[derive(Clone, Copy)]
struct ResourceInputs<'state, 'scene> {
    config: &'scene Config,
    terms: &'static order::Terms,
    entity: &'state Value,
    recipe: &'scene Recipe,
    now: i64,
}

pub(crate) fn adjust(map: &mut BTreeMap<String, i64>, key: &str, delta: i64) -> Result<(), String> {
    let new = map
        .get(key)
        .copied()
        .unwrap_or(0)
        .checked_add(delta)
        .ok_or(msg!(production.resource_value_too_large, ru))?;
    // Resource wraparound/sentinel cases are outside this first audited slice.
    if !(0..i32::MAX as i64).contains(&new) {
        return Err(msg!(production.resource_out_of_range, ru).into());
    }
    map.insert(key.into(), new);
    Ok(())
}
impl State {
    pub fn seed(scene: &Scene, sha: String) -> Result<Self, String> {
        let config = scene
            .economy
            .as_ref()
            .ok_or("This pack has no native production config; export scene-v3")?;
        let mut state = Self {
            format: facts::FORMAT.into(),
            facts: Some(Default::default()),
            seed_sha256: sha,
            revision: 0,
            test_only: false,
            resources: scene
                .resources
                .iter()
                .map(|(k, v)| (k.clone(), *v))
                .collect(),
            inventory: config.inventory.clone(),
            entities: scene
                .entities
                .iter()
                .map(|e| (e.uid.clone(), e.archived.clone()))
                .collect(),
            camera: super::home::CAMERA,
            selected: None,
            actions: Default::default(),
            last_action_time: 0,
            systems: None,
            mission: None,
        };
        super::home::place(&mut state.entities)?;
        state.initialize_systems(scene)?;
        state.initialize_balance(scene);
        state.validate(scene)?;
        Ok(state)
    }
    pub(crate) fn validate_header(&self, scene: &Scene) -> Result<(), String> {
        if !self.profile_header_valid()
            || (scene.construction.is_none() && self.entities.len() != scene.entities.len())
            || self.entities.len() > 10000
            || !self.camera.iter().all(|v| v.is_finite())
            || !(0.12..=2.).contains(&self.camera[2])
            || self
                .selected
                .as_ref()
                .is_some_and(|s| !self.entities.contains_key(s))
            || self
                .resources
                .values()
                .chain(self.inventory.values())
                .any(|n| *n < 0 || *n >= i32::MAX as i64)
            || ["playMoney", "realMoney", "fuel", "iron", "level", "exp"]
                .iter()
                .any(|k| !self.resources.contains_key(*k))
        {
            return Err("Invalid native state; refusing to reset your progress".into());
        }
        Ok(())
    }

    pub(crate) fn validate_transition(
        &self,
        scene: &Scene,
        authoritative: bool,
    ) -> Result<(), String> {
        if authoritative {
            self.validate_header(scene)
        } else {
            self.validate(scene)
        }
    }

    pub fn validate(&self, scene: &Scene) -> Result<(), String> {
        self.validate_header(scene)?;
        self.validate_job_rules()?;
        for e in &scene.entities {
            let v = self.entities.get(&e.uid).ok_or("Missing saved entity")?;
            if e.archived["isDeleted"] == true
                && (v != &e.archived || self.actions.for_uid(&(e.uid)).any(|a| a.uid == e.uid))
            {
                return Err("Imported deleted archive was changed or resurrected".into());
            }
            if v["uid"] != e.uid
                || v["type"] != e.type_id
                || (scene.world.is_none()
                    && (v["x"] != e.archived["x"] || v["y"] != e.archived["y"]))
            {
                return Err("Native entity identity/position differs from seed".into());
            }
        }
        if scene.world.is_some() {
            self.validate_world(scene)?;
        }
        if scene.construction.is_some() {
            self.validate_construction(scene)?;
        }
        if scene.lifecycle.is_some() {
            self.validate_lifecycle(scene)?;
        }
        if scene.workshop.is_some() {
            self.validate_workshop(scene)?;
        }
        if scene.research.is_some() {
            self.validate_research(scene)?;
        }
        if scene.pricing.is_some() {
            self.validate_purchases(scene)?;
        }
        self.validate_bank()?;
        self.validate_obstacles(scene)?;
        self.validate_expansions(scene)?;
        self.validate_shop_accesses(scene)?;
        self.validate_upgrades(scene)?;
        self.validate_callback_times()?;
        self.validate_upgrade_gathers(scene)?;
        self.validate_production_gathers(scene)?;
        self.validate_mission(scene)?;
        self.validate_recovery_fields(scene)?;
        self.validate_quest_story(scene)?;
        self.validate_achievement_claims(scene)?;
        self.validate_process_cancels(scene)?;
        Ok(())
    }
    pub fn capacity(&self, config: &Config, resource: &str) -> i64 {
        self.entities
            .values()
            .filter(|e| {
                number(e, "state") == 3
                    && e["isDeleted"] != true
                    && (1000..2000).contains(&number(e, "type"))
            })
            .filter_map(|e| config.buildings.get(&(number(e, "type") as u32)))
            .map(|b| b.storage.get(resource).copied().unwrap_or(0))
            .sum()
    }
    pub fn clock(&self, config: &Config, wall: i64) -> Result<i64, String> {
        config.game_time(wall)
    }
    pub fn choice(&self, config: &Config, uid: &str, index: usize) -> Option<u32> {
        let e = self.entities.get(uid)?;
        let current = number(e, "productionType");
        if current != 0 {
            return u32::try_from(current).ok();
        }
        let choices = &config.buildings.get(&(number(e, "type") as u32))?.recipes;
        let count = choices.len().min(4);
        choices.get(index % count.max(1)).copied()
    }
    pub fn command(&self, config: &Config, uid: &str, index: usize) -> Option<Command> {
        let e = self.entities.get(uid)?;
        if matches!(number(e, "type"), 1026 | 1028) || self.production_gathering(uid) {
            return None;
        }
        let recipe = self.choice(config, uid, index)?;
        if !config.recipes.contains_key(&recipe) {
            return None;
        }
        Some(if number(e, "productionType") == 0 {
            Command::Start {
                uid: uid.into(),
                recipe,
            }
        } else {
            Command::Collect {
                uid: uid.into(),
                recipe,
                started: number(e, "productionStartTime"),
            }
        })
    }
    /// Returns a NEW state: even a late validation or entropy error cannot mutate
    /// the current session. The caller publishes it only after an atomic save.
    pub fn apply(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        self.apply_production(scene, command, wall, false, entropy)
    }

    pub(crate) fn apply_production(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
        authoritative: bool,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        let mut next = self.clone();
        let message = next.apply_resource(scene, command, wall, Delivery::Direct, None, entropy)?;
        next.validate_transition(scene, authoritative)?;
        Ok((next, message))
    }
    pub(crate) fn resource_after_gather(
        &mut self,
        scene: &Scene,
        command: &Command,
        wall: i64,
        at_ms: Option<i64>,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(), String> {
        self.apply_resource(scene, command, wall, Delivery::Reserved, at_ms, entropy)
            .map(|_| ())
    }
    fn resource_inputs<'a, 'b>(
        &'a self,
        scene: &'b Scene,
        command: &Command,
        wall: i64,
    ) -> Result<ResourceInputs<'a, 'b>, String> {
        if self.production_gathering(command.uid()) {
            return Err(msg!(gather.production_collection_in_progress, ru).into());
        }
        let config = scene
            .economy
            .as_ref()
            .ok_or(msg!(production.production_unavailable_in_this_pack, ru))?;
        let now = self.clock(config, wall)?;
        if now < self.last_action_time {
            return Err(msg!(production.clock_rollback, ru).into());
        }
        let uid = command.uid();
        let e = self
            .entities
            .get(uid)
            .ok_or(msg!(inventory.building_not_found, ru))?;
        if number(e, "state") != 3 || e["isDeleted"] == true || e["isInBattle"] == true {
            return Err(msg!(production.building_unavailable_for_production, ru).into());
        }
        let recipe_id = match command {
            Command::Start { recipe, .. } | Command::Collect { recipe, .. } => *recipe,
        };
        let (recipe, terms) = match command {
            Command::Collect { started, .. } => {
                let terms = self.order_terms(uid, recipe_id, *started, u64::MAX)?;
                (terms.resource(recipe_id)?, terms)
            }
            Command::Start { .. } => (
                config
                    .recipes
                    .get(&recipe_id)
                    .ok_or(msg!(production.unsupported_production, ru))?,
                order::current(),
            ),
        };
        if !(1000..1024).contains(&recipe.id)
            || recipe.id != recipe_id
            || recipe.seconds <= 0
            || recipe.experience < 0
            || !config
                .buildings
                .get(&(number(e, "type") as u32))
                .is_some_and(|b| b.recipes.contains(&recipe_id))
        {
            return Err(msg!(production.wrong_building, ru).into());
        }
        Ok(ResourceInputs {
            config,
            terms,
            entity: e,
            recipe,
            now,
        })
    }

    /// Confirm only the terms shown in the loss dialog. No reservation or
    /// residual delivery survives a successful confirmation.
    pub(crate) fn collect_with_loss(
        &self,
        scene: &Scene,
        quote: &crate::capacity::PartialCollection,
        wall_ms: i64,
        authoritative: bool,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        let clock = clock::CallbackTime::millis(self, scene, wall_ms)?;
        clock.check_order(self)?;
        let cmd = Command::Collect {
            uid: quote.uid.clone(),
            recipe: quote.recipe,
            started: quote.started,
        };
        let now = clock.now_ms / 1000;
        if self
            .collection_capacity_prompt(scene, &quote.uid, now)
            .and_then(|p| p.partial)
            .as_ref()
            != Some(quote)
        {
            return Err(msg!(production.shift_changed; self.language_id()).into());
        }
        let mut next = self.clone();
        next.selected = None;
        next.record_gather_quests(scene, quote.recipe)?;
        next.apply_resource(
            scene,
            &cmd,
            clock.wall,
            Delivery::ConfirmedLoss(quote.amount),
            Some(clock.now_ms),
            entropy,
        )?;
        next.validate_transition(scene, authoritative)?;
        Ok((next, String::new()))
    }
    pub(crate) fn check_resource_gather(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
    ) -> Result<(), String> {
        let Command::Collect { started, .. } = command else {
            return Err("Gather requires ready production".into());
        };
        let inputs = self.resource_inputs(scene, command, wall)?;
        self.check_resource_collection(scene, inputs, *started, Delivery::Direct)
    }

    fn check_resource_collection(
        &self,
        scene: &Scene,
        inputs: ResourceInputs<'_, '_>,
        started: i64,
        delivery: Delivery,
    ) -> Result<(), String> {
        let ResourceInputs {
            config,
            entity: e,
            recipe,
            now,
            ..
        } = inputs;
        if number(e, "productionType") != i64::from(recipe.id)
            || number(e, "productionStartTime") != started
        {
            return Err(msg!(production.already_claimed; self.language_id()).into());
        }
        let ready = started
            .checked_add(recipe.seconds)
            .ok_or(msg!(production.invalid_timer; self.language_id()))?;
        // Original isProductionReady is strictly now > end, not >=.
        if now <= ready {
            return Err(format_msg!(
                production.ready_in_s,
                self.language_id(),
                ready - now + 1
            ));
        }
        if matches!(delivery, Delivery::Direct) {
            let reserved = self.reserved_gather_resources(scene)?;
            for key in ["fuel", "iron"] {
                let amount = recipe.outputs.get(key).map_or(0, |o| o.count);
                if amount <= 0 {
                    continue;
                }
                let space = self.capacity(config, key) - self.resources[key];
                if amount > space {
                    return Err(format_msg!(
                        production.warehouse_full,
                        self.language_id(),
                        self.resource_name(key)
                    ));
                }
                if amount > space - reserved.get(key).copied().unwrap_or(0) {
                    return Err(msg!(production.reserved_capacity; self.language_id()).into());
                }
            }
        }
        let xp = self.resources["exp"]
            .checked_add(recipe.experience)
            .ok_or(msg!(production.experience_overflow; self.language_id()))?;
        if scene.progression.is_none()
            && config
                .level_experience
                .get(&(self.resources["level"] + 1))
                .is_some_and(|threshold| xp >= *threshold)
        {
            return Err(msg!(production.level_up_unavailable; self.language_id()).into());
        }
        if recipe.outputs.values().any(|r| r.count < 0) {
            return Err(msg!(production.invalid_reward; self.language_id()).into());
        }
        if recipe
            .special_item
            .is_some_and(|item| !(4000..5000).contains(&item))
        {
            return Err(msg!(production.unsupported_item; self.language_id()).into());
        }
        Ok(())
    }

    fn apply_resource(
        &mut self,
        scene: &Scene,
        command: &Command,
        wall: i64,
        delivery: Delivery,
        at_ms: Option<i64>,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<String, String> {
        let inputs = self.resource_inputs(scene, command, wall)?;
        let ResourceInputs {
            entity: e,
            recipe,
            terms,
            now,
            ..
        } = inputs;
        let uid = command.uid();
        let recipe_id = recipe.id;
        let previous_level = self.resources["level"];
        let building_type = number(e, "type");
        let production_type = number(e, "productionType");
        // Both normal gathers and confirmed losses have already checked
        // capacity and emitted the same one-per-shift quest events.
        let gathered = !matches!(delivery, Delivery::Direct);
        if let Command::Collect { started, .. } = command {
            self.check_resource_collection(scene, inputs, *started, delivery)?;
        }
        self.initialize_systems(scene)?;
        let mut gains = BTreeMap::new();
        let mut words = Vec::new();
        let (kind, quest_events, message) = match command {
            Command::Start { .. } => {
                if [1026, 1028].contains(&building_type) {
                    return Err(msg!(production.select_harvester; self.language_id()).into());
                }
                if production_type != 0 {
                    return Err(
                        msg!(production.production_already_started; self.language_id()).into(),
                    );
                }
                if self.resources["level"] < recipe.min_level
                    && !self.resource_recipe_unlocked(recipe_id)
                {
                    return Err(format_msg!(
                        construction.level_required,
                        self.language_id(),
                        recipe.min_level
                    ));
                }
                now.checked_add(recipe.seconds)
                    .filter(|v| *v < i32::MAX as i64)
                    .ok_or(msg!(production.timer_outside_supported_range; self.language_id()))?;
                for (key, cost) in &recipe.cost {
                    if *cost < 0
                        || !["playMoney", "realMoney", "fuel", "iron"].contains(&key.as_str())
                    {
                        return Err(msg!(production.unsupported_cost; self.language_id()).into());
                    }
                    if self.resources.get(key).copied().unwrap_or(0) < *cost {
                        return Err(format_msg!(
                            production.not_enough,
                            self.language_id(),
                            self.resource_name(key)
                        ));
                    }
                    adjust(&mut self.resources, key, -cost)?;
                }
                let target = self.entities.get_mut(uid).unwrap();
                target["productionType"] = recipe_id.into();
                target["productionStartTime"] = now.into();
                (
                    EventKind::Start,
                    vec![(3, crate::balance::source_recipe(recipe_id))],
                    msg!(production.production_started_and_saved; self.language_id()).to_string(),
                )
            }
            Command::Collect { .. } => {
                let experience = if self.at_top_experience(scene) {
                    0
                } else {
                    recipe.experience
                };
                adjust(&mut self.resources, "exp", experience)?;
                gains.insert("exp".into(), experience);
                // Original gather order matters for the entropy transcript.
                for key in ["playMoney", "fuel", "iron"] {
                    if let Some(output) = recipe.outputs.get(key)
                        && output.count != 0
                    {
                        let word = entropy()?;
                        words.push(word);
                        if terms.roll(word, output.probability) {
                            let amount = match delivery {
                                Delivery::ConfirmedLoss(amount) => amount,
                                _ => output.count,
                            };
                            adjust(&mut self.resources, key, amount)?;
                            gains.insert(key.into(), amount);
                        }
                    }
                }
                if let Some(item) = recipe.special_item {
                    let word = entropy()?;
                    words.push(word);
                    if terms.roll(word, recipe.special_probability) {
                        self.add_special_item(item, 1)?;
                        gains.insert(format!("item:{item}"), 1);
                    }
                }
                let target = self.entities.get_mut(uid).unwrap();
                target["productionType"] = 0.into();
                target["productionStartTime"] = 0.into();
                let rewards = gains
                    .iter()
                    .map(|(k, n)| format!("+{n} {}", self.resource_name(k)))
                    .collect::<Vec<_>>()
                    .join(", ");
                (
                    EventKind::Collect,
                    vec![(4, crate::balance::source_recipe(recipe_id)), (12, 99999)],
                    format_msg!(
                        production.collected_rewards_saved,
                        self.language_id(),
                        rewards = rewards
                    ),
                )
            }
        };
        self.production_progress(
            scene,
            if gathered && kind == EventKind::Collect {
                "gather_collect"
            } else {
                kind.as_str()
            },
            recipe_id,
            previous_level,
            &gains,
        )?;
        let level_up = self.update_level(scene, now, &mut gains)?;
        let message = if let Some(level) = level_up {
            format_msg!(
                production.message_level_level,
                self.language_id(),
                message = message,
                level = level
            )
        } else {
            message
        };
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or("Save revision overflow")?;
        self.last_action_time = now;
        self.actions.push(Action {
            rules: crate::production::order::stamp(kind),
            at_ms,
            shop: None,
            source: None,
            sequence: self.revision,
            at: now,
            uid: uid.into(),
            recipe: recipe_id,
            kind: kind.into(),
            gains,
            entropy: words,
            quest_events_pending: if self.systems.is_some() {
                Vec::new()
            } else {
                quest_events
            },
        });
        if let Some(s) = &mut self.systems {
            s.applied_action_revision = self.revision;
        }
        self.sync_preferences();
        Ok(message)
    }
    pub fn panel(&self, scene: &Scene, uid: &str, index: usize, wall: i64) -> (String, String) {
        let Some(config) = &scene.economy else {
            return (
                msg!(production.production_not_connected_yet; self.language_id()).into(),
                String::new(),
            );
        };
        let Some(id) = self.choice(config, uid, index) else {
            return (
                msg!(production.select_a_harvester_oil_well_or_mine; self.language_id()).into(),
                String::new(),
            );
        };
        let e = &self.entities[uid];
        let selected = if number(e, "productionType") != 0 {
            self.order_terms(uid, id, number(e, "productionStartTime"), u64::MAX)
                .ok()
                .and_then(|terms| terms.recipes.get(&id))
        } else {
            config.recipes.get(&id)
        };
        let Some(recipe) = selected else {
            return (
                msg!(production.saved_without_controls; self.language_id()).into(),
                String::new(),
            );
        };
        let outputs = recipe
            .outputs
            .iter()
            .map(|(k, v)| format!("{} {}", v.count, self.resource_name(k)))
            .collect::<Vec<_>>()
            .join(", ");
        if number(e, "productionType") != 0 {
            let remaining = number(e, "productionStartTime") + recipe.seconds
                - self.clock(config, wall).unwrap_or(0)
                + 1;
            if remaining > 0 {
                return (
                    format_msg!(
                        production.outputs_time_left,
                        self.language_id(),
                        crate::world_markers::timer(scene, remaining),
                        outputs = outputs
                    ),
                    msg!(production.wait; self.language_id()).into(),
                );
            }
            return (
                format_msg!(
                    production.possible_bonus,
                    self.language_id(),
                    recipe.experience,
                    outputs = outputs
                ),
                msg!(production.collect; self.language_id()).into(),
            );
        }
        let cost = if recipe.cost.is_empty() {
            msg!(production.free; self.language_id()).into()
        } else {
            recipe
                .cost
                .iter()
                .map(|(k, n)| format!("{n} {}", self.resource_name(k)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if self.needs_recipe_unlock(scene, id) {
            return (
                format_msg!(
                    production.unlock_offer,
                    self.language_id(),
                    recipe.min_level,
                    recipe.unlock_price.unwrap_or(0),
                    outputs = outputs
                ),
                msg!(production.unlock_recipe; self.language_id()).into(),
            );
        }
        (
            format_msg!(
                production.output_cost_time,
                self.language_id(),
                recipe.seconds / 60,
                if self.resources["level"] < recipe.min_level {
                    msg!(production.unlocked_early; self.language_id()).into()
                } else {
                    format_msg!(production.level, self.language_id(), recipe.min_level)
                },
                outputs = outputs,
                cost = cost
            ),
            msg!(production.start; self.language_id()).into(),
        )
    }
    pub fn resource_name<'a>(&self, key: &'a str) -> &'a str {
        match key {
            "playMoney" => msg!(production.coins; self.language_id()),
            "realMoney" => msg!(production.cash; self.language_id()),
            "fuel" => msg!(production.oil; self.language_id()),
            "iron" => msg!(production.steel; self.language_id()),
            "exp" => msg!(production.experience; self.language_id()),
            k if k.starts_with("item:") => msg!(production.item; self.language_id()),
            _ => key,
        }
    }
}
