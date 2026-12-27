//! Recoverable battle losses remain tombstones until treatment finishes.
use crate::production::EventKind;
use crate::{
    Entity, Scene,
    production::{Action, ProductionSource, State, adjust, number, order},
    tuning,
    workshop::Recipe,
};
use serde_json::Value;
use std::collections::BTreeMap;

pub const WINDOW: i64 = tuning::RECOVERY_WINDOW_SECONDS;
const _: () = {
    assert!(WINDOW > 0 && WINDOW <= i32::MAX as i64);
    assert!(
        tuning::RECOVERY_SLOTS_PER_CAMP > 0 && tuning::RECOVERY_SLOTS_PER_CAMP <= u16::MAX as usize
    );
    assert!(
        tuning::RECOVERY_SLOTS_PER_FACTORY > 0
            && tuning::RECOVERY_SLOTS_PER_FACTORY <= u16::MAX as usize
    );
    assert!(tuning::RECOVERY_TRAINING_PERCENT > 0 && tuning::RECOVERY_TRAINING_PERCENT <= 100);
    assert!(tuning::RECOVERY_BAND_SIZE > 0 && tuning::RECOVERY_BAND_OFFSET >= 0);
    assert!(
        tuning::LEGACY_RECOVERY_RARE_CASH > 0 && tuning::LEGACY_RECOVERY_FACTORY_MULTIPLIER > 0
    );
};
const LEGACY_START: &str = "unit_recovery_start";
const FULL_PRICE_START: &str = "unit_recovery_start_v2";
pub const START: &str = EventKind::UnitRecoveryStartV3.as_str();
pub const HOSPITAL_START: &str = EventKind::UnitRecoveryStartV4.as_str();
pub(crate) const START_KINDS: &[&str] = &[HOSPITAL_START, START, FULL_PRICE_START, LEGACY_START];
pub(crate) const TRAINED: &str = EventKind::UnitRecoveryTrained.as_str();
const FINISH: &str = EventKind::UnitRecoveryFinish.as_str();
const EXPIRE: &str = EventKind::UnitRecoveryExpire.as_str();
const DISCARD: &str = EventKind::UnitRecoveryDiscard.as_str();
const COMPENSATION: &str = "unit_recovery_compensation";
const TOPUP: &str = EventKind::UnitRecoveryTopup.as_str();
pub(crate) const DEFENCE_LOSS: &str = EventKind::PvpDefenceCasualty.as_str();
pub use crate::tuning::facility::HOSPITAL;
use crate::tuning::facility::{TRAINING_GROUND as CAMP, VEHICLE_FACTORY as FACTORY};

pub fn hospital_enabled(scene: &Scene) -> bool {
    scene
        .construction
        .as_ref()
        .is_some_and(|c| c.buildings.contains_key(&HOSPITAL))
}

fn operational(e: &Value, id: u32) -> bool {
    number(e, "type") == i64::from(id)
        && number(e, "state") == 3
        && e["isDeleted"] != true
        && e["isInBattle"] != true
}

// A one-word receipt retains the original level-based tariff. The second
// word only appears on discounted orders, including pre-hospital profiles.
const UNIQUE_TARIFF: u32 = 2;
const MAX_LEVEL: u32 = tuning::PLAYER_MAX_LEVEL as u32;

// The archive stores amounts and timing. Capacity is checked only when
// admitting a new patient and may change while earlier treatments are active.
#[derive(serde::Deserialize)]
pub(crate) struct RecoveryTerms {
    recovery_window_seconds: i64,
    recovery_training_percent: i64,
    recovery_band_size: u32,
    recovery_band_offset: i64,
    recovery_zombie_rate: i64,
    recovery_zombie_seconds: i64,
    recovery_scout_zombie_rate: i64,
    recovery_scout_zombie_seconds: i64,
    recovery_skalov_rate: i64,
    recovery_skalov_seconds: i64,
    recovery_mercenary_trooper_rate: i64,
    recovery_mercenary_trooper_seconds: i64,
    recovery_mercenary_scout_rate: i64,
    recovery_mercenary_scout_seconds: i64,
    legacy_recovery_zombie_rate: i64,
    legacy_recovery_scout_zombie_rate: i64,
    legacy_recovery_skalov_rate: i64,
    legacy_recovery_factory_multiplier: i64,
    legacy_recovery_rare_cash: i64,
}

struct SpecialRecovery {
    rate: i64,
    seconds: i64,
    legacy_rate: Option<i64>,
}

impl RecoveryTerms {
    fn special(&self, id: u32) -> Option<SpecialRecovery> {
        use crate::{
            balance::{MERCENARY_SCOUT, MERCENARY_TROOPER},
            online::{SCOUT_ZOMBIE, SKALOV, ZOMBIE},
        };
        let (rate, seconds, legacy_rate) = match id {
            SKALOV => (
                self.recovery_skalov_rate,
                self.recovery_skalov_seconds,
                Some(self.legacy_recovery_skalov_rate),
            ),
            SCOUT_ZOMBIE => (
                self.recovery_scout_zombie_rate,
                self.recovery_scout_zombie_seconds,
                Some(self.legacy_recovery_scout_zombie_rate),
            ),
            ZOMBIE => (
                self.recovery_zombie_rate,
                self.recovery_zombie_seconds,
                Some(self.legacy_recovery_zombie_rate),
            ),
            MERCENARY_SCOUT => (
                self.recovery_mercenary_scout_rate,
                self.recovery_mercenary_scout_seconds,
                None,
            ),
            MERCENARY_TROOPER => (
                self.recovery_mercenary_trooper_rate,
                self.recovery_mercenary_trooper_seconds,
                None,
            ),
            _ => return None,
        };
        Some(SpecialRecovery {
            rate,
            seconds,
            legacy_rate,
        })
    }

    fn price(&self, mut quote: Quote, id: u32, receipt: &[u32]) -> Option<Quote> {
        if let Some(s) = self.special(id) {
            let (level, rate) = match receipt {
                [level @ 1..=MAX_LEVEL] => (*level, s.legacy_rate.unwrap_or(s.rate)),
                [level @ 1..=MAX_LEVEL, UNIQUE_TARIFF] if s.legacy_rate.is_some() => {
                    (*level, s.rate)
                }
                _ => return None,
            };
            if self.recovery_band_size == 0
                || self.recovery_band_offset < 0
                || !(1..=i32::MAX as i64).contains(&s.seconds)
            {
                return None;
            }
            let price = i64::from(level.div_ceil(self.recovery_band_size))
                .checked_add(self.recovery_band_offset)?
                .checked_mul(rate)?;
            if !(1..i32::MAX as i64).contains(&price) {
                return None;
            }
            quote.cost = BTreeMap::from([("playMoney".into(), price)]);
            quote.items.clear();
            quote.seconds = s.seconds;
        } else {
            if !receipt.is_empty() || !(1..=100).contains(&self.recovery_training_percent) {
                return None;
            }
            // Round each upgraded training input up independently.
            for n in quote.cost.values_mut().chain(quote.items.values_mut()) {
                let scaled = i128::from(*n) * i128::from(self.recovery_training_percent);
                *n = i64::try_from((scaled + 99) / 100).ok()?;
            }
        }
        Some(quote)
    }
}

fn recovery_terms(id: u32, level: u32) -> Vec<u32> {
    match order::current().recovery.special(id) {
        Some(s) if s.legacy_rate.is_some() => vec![level, UNIQUE_TARIFF],
        Some(_) => vec![level],
        None => vec![],
    }
}

fn recovery_window(loss: &Action) -> Option<i64> {
    let seconds = order::resolve(loss).ok()?.recovery.recovery_window_seconds;
    (1..=i32::MAX as i64).contains(&seconds).then_some(seconds)
}

pub fn visible(v: &Value, now: i64) -> bool {
    v["isDeleted"] == true && (paid(v) || number(v, "recoveryUntil") > now)
}
pub(crate) fn paid(v: &Value) -> bool {
    number(v, "recoveryReady") > 0
}
fn expired(v: &Value, now: i64) -> bool {
    v["isDeleted"] == true && !paid(v) && (1..=now).contains(&number(v, "recoveryUntil"))
}
pub fn wreck_tracks(scene: &Scene, entity: &mut Entity, model: Option<&str>) {
    let facing = crate::entity_state::direction_name(entity.direction as i32);
    if let Some(tracks) = scene
        .combat
        .as_ref()
        .and_then(|c| c.unit_tracks(entity.type_id, model, false, facing, "death"))
    {
        entity.tracks = tracks.clone();
        entity.archived["fallen"] = true.into();
    }
}
pub fn loop_frames(
    track: &crate::Track,
    seconds: f64,
) -> (&[crate::Sprite], &[crate::Sprite], f64) {
    let frames = &track.frames;
    if track.fps <= 0. || frames.len() < 2 {
        let first = frames.first().map_or(&[][..], Vec::as_slice);
        return (first, first, 0.);
    }
    let phase = (seconds * track.fps).rem_euclid(frames.len() as f64);
    let index = phase as usize % frames.len();
    (
        &frames[index],
        &frames[(index + 1) % frames.len()],
        phase.fract(),
    )
}

#[derive(Debug, PartialEq)]
pub struct Quote {
    pub seconds: i64,
    pub cost: BTreeMap<String, i64>,
    pub items: BTreeMap<u32, i64>,
    facility: u32,
    recipe: Option<u32>,
}

// Type, facility and recipe identity are stable asset bindings. A rare unit
// with no training recipe uses a regular unit's timer on the oldest receipts.
struct Training<'a> {
    facility: u32,
    timer: &'a Recipe,
    recipe: Option<u32>,
}

enum TrainingSource<'a> {
    Live,
    Paid(&'a order::Terms),
    BeforeAcademy(&'a order::Terms),
}

fn training(scene: &Scene, id: u32) -> Option<Training<'_>> {
    let workshop = scene.workshop.as_ref()?;
    let def = scene.combat.as_ref()?.defs.get(&id)?;
    if def.group != "units" {
        return None;
    }
    let facility = if def.heavy { FACTORY } else { CAMP };
    let recipe = |output| -> Option<&Recipe> {
        workshop
            .buildings
            .get(&facility)?
            .iter()
            .filter_map(|r| workshop.recipes.get(r))
            .find(|r| r.output == output)
    };
    if let Some(r) = recipe(id) {
        return Some(Training {
            facility,
            timer: r,
            recipe: Some(r.id),
        });
    }
    let fallback = if def.heavy {
        2009
    } else if def.ability == 10 {
        2005
    } else {
        2001
    };
    Some(Training {
        facility,
        timer: recipe(fallback)?,
        recipe: None,
    })
}

impl Quote {
    fn inputs(&self) -> BTreeMap<String, i64> {
        self.cost
            .iter()
            .map(|(k, &v)| (k.clone(), v))
            .chain(self.items.iter().map(|(id, &v)| (format!("item:{id}"), v)))
            .collect()
    }
    fn spend(&self, state: &mut State) -> Result<BTreeMap<String, i64>, String> {
        let mut gains = BTreeMap::new();
        for (resource, &cost) in &self.cost {
            adjust(&mut state.resources, resource, -cost).map_err(|_| {
                state.recovery_text(
                    msg!(unit_recovery.missing_resources, ru),
                    msg!(unit_recovery.missing_resources, en),
                )
            })?;
            gains.insert(resource.clone(), -cost);
            if resource == "realMoney" {
                let prefs = state.systems.as_mut().ok_or("Missing player preferences")?;
                let free = (prefs.integer("realMoneyFree") - cost).max(0);
                prefs.set("realMoneyFree".into(), free);
            }
        }
        for (&id, &cost) in &self.items {
            adjust(&mut state.inventory, &id.to_string(), -cost).map_err(|_| {
                state.recovery_text(
                    msg!(unit_recovery.missing_components, ru),
                    msg!(unit_recovery.missing_components, en),
                )
            })?;
            gains.insert(format!("item:{id}"), -cost);
        }
        Ok(gains)
    }
}

impl State {
    fn recovery_text(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.language_id() == 1 { ru } else { en }
    }

    pub fn hospital_uid(&self) -> Option<&str> {
        self.entities
            .iter()
            .find_map(|(uid, e)| operational(e, HOSPITAL).then_some(uid.as_str()))
    }

    /// (Occupied, available capacity). Paid jobs survive damage, demolition and
    /// pack upgrades, so occupied can temporarily exceed the current capacity.
    pub fn recovery_slots(&self, scene: &Scene, heavy: bool) -> (usize, usize) {
        let building = if heavy { FACTORY } else { CAMP };
        let mut occupied = 0;
        let mut capacity = 0;
        for (_, e) in &self.entities {
            if operational(e, building) {
                capacity += if heavy {
                    tuning::RECOVERY_SLOTS_PER_FACTORY
                } else {
                    tuning::RECOVERY_SLOTS_PER_CAMP
                };
            } else if paid(e)
                && scene
                    .combat
                    .as_ref()
                    .and_then(|c| c.defs.get(&(number(e, "type") as u32)))
                    .is_some_and(|d| d.heavy == heavy)
            {
                occupied += 1;
            }
        }
        (occupied, capacity)
    }

    /// Old packs bind each wound to a workshop. In hospital packs the saved
    /// links on pre-upgrade treatments are retained until settlement only.
    pub(crate) fn workshop_treating(&self, scene: &Scene, uid: &str) -> bool {
        !hospital_enabled(scene) && self.facility_recovery(uid).is_some()
    }

    pub fn recovery_facility(&self, unit: &str) -> Option<&str> {
        self.entities.get(unit)?["recoveryFacility"].as_str()
    }

    pub fn facility_recovery(&self, facility: &str) -> Option<&str> {
        self.entities.get(facility)?["recoveringUnit"].as_str()
    }

    pub fn facility_recovery_timer(&self, facility: &str) -> Option<(u32, i64, i64)> {
        self.unit_recovery_timer(self.facility_recovery(facility)?)
    }

    pub fn unit_recovery_timer(&self, uid: &str) -> Option<(u32, i64, i64)> {
        let unit = self.entities.get(uid)?;
        if !paid(unit) {
            return None;
        }
        let start = self.actions.recovery_start(uid)?;
        Some((start.recipe, start.at, number(unit, "recoveryReady")))
    }

    fn free_recovery_facility(&self, facility: u32) -> Option<&str> {
        self.entities.iter().find_map(|(uid, e)| {
            (operational(e, facility)
                && number(e, "productionType") == 0
                && self.facility_recovery(uid).is_none()
                && !self.gathering(uid))
            .then_some(uid.as_str())
        })
    }

    pub(crate) fn recovery_speedup_price(
        &self,
        scene: &Scene,
        target: &str,
        remaining: i64,
    ) -> Result<i64, String> {
        let uid = if hospital_enabled(scene) {
            target
        } else {
            self.facility_recovery(target)
                .ok_or("Missing recovery patient")?
        };
        let start = self
            .actions
            .recovery_start(uid)
            .ok_or("Missing recovery receipt")?;
        order::resolve(start)?.speedup(remaining)
    }

    fn recovery_training(
        &self,
        scene: &Scene,
        id: u32,
        sequence: u64,
        source: TrainingSource<'_>,
    ) -> Option<Quote> {
        let binding = training(scene, id)?;
        let base = binding.timer;
        let (recipe, terms) = match source {
            TrainingSource::Paid(terms) if binding.recipe.is_some() => {
                (terms.training(self, base.id, sequence).ok()?, terms)
            }
            TrainingSource::Paid(terms) | TrainingSource::BeforeAcademy(terms) => {
                (terms.base_training(base.id).ok()?, terms)
            }
            TrainingSource::Live if binding.recipe.is_some() => (
                self.upgraded_recipe(scene, base, sequence),
                order::current(),
            ),
            TrainingSource::Live => (base.clone(), order::current()),
        };
        if recipe.output != base.output {
            return None;
        }
        let (cost, items) = if binding.recipe.is_some() {
            (recipe.cost, recipe.items)
        } else {
            let cash = terms.recovery.legacy_recovery_rare_cash;
            ([("realMoney".into(), cash)].into(), BTreeMap::new())
        };
        Some(Quote {
            seconds: recipe.seconds,
            cost,
            items,
            facility: binding.facility,
            recipe: binding.recipe,
        })
    }

    fn paid_recovery_quote(
        &self,
        scene: &Scene,
        start: &Action,
        rules: &order::Terms,
    ) -> Option<Quote> {
        let id = start.recipe;
        let source = match start.kind.as_str() {
            START | HOSPITAL_START | FULL_PRICE_START => TrainingSource::Paid(rules),
            LEGACY_START => TrainingSource::BeforeAcademy(rules),
            _ => return None,
        };
        let mut quote = self.recovery_training(scene, id, start.sequence, source)?;
        if matches!(start.kind.as_str(), START | HOSPITAL_START) {
            return rules.recovery.price(quote, id, &start.entropy);
        }
        if quote.facility == FACTORY {
            let multiplier = rules.recovery.legacy_recovery_factory_multiplier;
            quote.seconds = quote.seconds.checked_mul(multiplier)?;
            for amount in quote.cost.values_mut() {
                *amount = amount.checked_mul(multiplier)?;
            }
        }
        Some(quote)
    }

    fn link_recovery(&mut self, uid: &str, facility: &str) {
        self.entities.get_mut(uid).unwrap()["recoveryFacility"] = facility.into();
        self.entities.get_mut(facility).unwrap()["recoveringUnit"] = uid.into();
    }

    fn clear_recovery(&mut self, uid: &str) {
        if let Some(facility) = self.recovery_facility(uid).map(str::to_owned) {
            self.entities
                .get_mut(&facility)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("recoveringUnit");
        }
        let unit = self.entities.get_mut(uid).unwrap().as_object_mut().unwrap();
        for field in ["recoveryUntil", "recoveryReady", "recoveryFacility"] {
            unit.remove(field);
        }
    }

    pub(crate) fn discard_wound(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let now = self.clock(scene.economy.as_ref().ok_or("Missing game clock")?, wall)?;
        if now < self.last_action_time {
            return Err(self
                .recovery_text(
                    msg!(bank.the_clock_has_been_set_back, ru),
                    msg!(bank.the_clock_has_been_set_back, en),
                )
                .into());
        }
        if !self.entities.get(uid).is_some_and(|v| visible(v, now)) {
            return Err(self
                .recovery_text(
                    msg!(unit_recovery.patient_gone, ru),
                    msg!(unit_recovery.patient_gone, en),
                )
                .into());
        }
        let mut next = self.clone();
        next.clear_recovery(uid);
        if next.selected.as_deref() == Some(uid) {
            next.selected = None;
        }
        let id = number(&next.entities[uid], "type") as u32;
        next.building_receipt(
            now,
            uid,
            id,
            EventKind::UnitRecoveryDiscard,
            BTreeMap::new(),
            vec![],
        )?;
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            self.recovery_text(
                msg!(unit_recovery.unit_disbanded, ru),
                msg!(unit_recovery.unit_disbanded, en),
            )
            .into(),
        ))
    }

    pub(crate) fn offer_unit_recovery(&mut self, scene: &Scene, uid: &str, now: i64) {
        // A tutorial retreat can reopen the window for an earlier battle loss.
        // In that case the casualty can predate the current set of rules.
        let Some(window) = self
            .actions
            .for_uid_kinds(uid, &["mission_casualty", DEFENCE_LOSS])
            .next_back()
            .and_then(recovery_window)
        else {
            return;
        };
        let Some(v) = self.entities.get_mut(uid) else {
            return;
        };
        if v["isDeleted"] == true && training(scene, number(v, "type") as u32).is_some() {
            v["recoveryUntil"] = now.saturating_add(window).into();
        }
    }

    pub(crate) fn show_legacy_wounds(
        &mut self,
        scene: &Scene,
        now: i64,
        uids: impl IntoIterator<Item = String>,
    ) {
        for uid in uids {
            let Some(loss) = self.actions.for_uid(&uid).next_back() else {
                continue;
            };
            if loss.kind == "mission_casualty"
                && let Some(window) = recovery_window(loss)
                && loss.at.saturating_add(window) > now
                && self.entities[&uid].get("recoveryUntil").is_none()
                && self.entities[&uid]["isDeleted"] == true
                && training(scene, loss.recipe).is_some()
            {
                self.entities.get_mut(&uid).unwrap()["recoveryUntil"] =
                    loss.at.saturating_add(window).into();
            }
        }
    }

    pub fn record_pvp_unit_losses<'a>(
        &mut self,
        scene: &Scene,
        losses: impl IntoIterator<Item = (&'a str, u32)>,
        raid_opened: i64,
        wall: i64,
    ) -> Result<bool, String> {
        let now = self
            .clock(scene.economy.as_ref().ok_or("Missing game clock")?, wall)?
            .max(self.last_action_time);
        let mut changed = false;
        for (uid, id) in losses {
            if !self.entities.get(uid).is_some_and(|v| {
                number(v, "type") == i64::from(id)
                    && v["isDeleted"] != true
                    && v["isInBattle"] != true
            }) || training(scene, id).is_none()
                || self
                    .facts
                    .as_ref()
                    .and_then(|f| f.returned_at.get(uid))
                    .is_some_and(|at| *at >= raid_opened)
                || self
                    .actions
                    .for_uid_kinds(uid, &[FINISH, TRAINED])
                    .next_back()
                    .is_some_and(|a| a.at >= raid_opened)
            {
                continue;
            }
            let v = self.entities.get_mut(uid).unwrap();
            v["isDeleted"] = true.into();
            v["isInBattle"] = false.into();
            if self.selected.as_deref() == Some(uid) {
                self.selected = None;
            }
            self.building_receipt(
                now,
                uid,
                id,
                EventKind::PvpDefenceCasualty,
                BTreeMap::new(),
                vec![],
            )?;
            self.offer_unit_recovery(scene, uid, now);
            changed = true;
        }
        if changed {
            self.validate(scene)?;
        }
        Ok(changed)
    }

    // The hospital checks capacity once per row. Revalidate each order on click.
    pub(crate) fn current_recovery_price(&self, scene: &Scene, id: u32) -> Option<Quote> {
        let base = self.recovery_training(scene, id, self.revision + 1, TrainingSource::Live)?;
        order::current().recovery.price(
            base,
            id,
            &recovery_terms(id, self.resources["level"] as u32),
        )
    }

    pub fn unit_recovery_quote(&self, scene: &Scene, uid: &str, now: i64) -> Result<Quote, String> {
        let v = self.entities.get(uid).ok_or(self.recovery_text(
            msg!(unit_recovery.unit_not_found, ru),
            msg!(unit_recovery.unit_not_found, en),
        ))?;
        if !visible(v, now) || paid(v) {
            return Err(self
                .recovery_text(
                    msg!(unit_recovery.unit_ineligible, ru),
                    msg!(unit_recovery.unit_ineligible, en),
                )
                .into());
        }
        let quote = self
            .current_recovery_price(scene, number(v, "type") as u32)
            .ok_or(self.recovery_text(
                msg!(unit_recovery.this_unit_cannot_be_recovered, ru),
                msg!(unit_recovery.this_unit_cannot_be_recovered, en),
            ))?;
        if hospital_enabled(scene) {
            self.hospital_uid().ok_or(self.recovery_text(
                msg!(unit_recovery.repair_hospital, ru),
                msg!(unit_recovery.repair_hospital, en),
            ))?;
            let (occupied, capacity) = self.recovery_slots(scene, quote.facility == FACTORY);
            if occupied >= capacity {
                return Err(match (quote.facility, capacity) {
                    (CAMP, 0) => self.recovery_text(
                        msg!(unit_recovery.repair_training_ground, ru),
                        msg!(unit_recovery.repair_training_ground, en),
                    ),
                    (_, 0) => self.recovery_text(
                        msg!(unit_recovery.repair_factory, ru),
                        msg!(unit_recovery.repair_factory, en),
                    ),
                    (CAMP, _) => self.recovery_text(
                        msg!(unit_recovery.infantry_full, ru),
                        msg!(unit_recovery.infantry_full, en),
                    ),
                    _ => self.recovery_text(
                        msg!(unit_recovery.vehicles_full, ru),
                        msg!(unit_recovery.vehicles_full, en),
                    ),
                }
                .into());
            }
        } else {
            self.free_recovery_facility(quote.facility)
                .ok_or(if quote.facility == CAMP {
                    self.recovery_text(
                        msg!(unit_recovery.training_ground_required, ru),
                        msg!(unit_recovery.training_ground_required, en),
                    )
                } else {
                    self.recovery_text(
                        msg!(unit_recovery.factory_required, ru),
                        msg!(unit_recovery.factory_required, en),
                    )
                })?;
        }
        Ok(quote)
    }

    pub fn unit_recovery_shortfall(
        &self,
        scene: &Scene,
        uid: &str,
        now: i64,
    ) -> Result<crate::construction::Shortfall, String> {
        self.input_shortfall(scene, self.unit_recovery_quote(scene, uid, now)?.inputs())
    }

    pub(crate) fn start_unit_recovery(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
        max_topup: Option<i64>,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let now = self.workshop_clock(scene, wall)?;
        let quote = self.unit_recovery_quote(scene, uid, now)?;
        let id = number(&self.entities[uid], "type") as u32;
        let place = self.recovery_position(scene, uid)?;
        let casualty = self
            .actions
            .for_uid(uid)
            .rfind(|a| matches!(a.kind.as_str(), "mission_casualty" | DEFENCE_LOSS))
            .ok_or("Missing recovery casualty")?;
        let mut next = self.clone();
        let missing = self.input_shortfall(scene, quote.inputs())?;
        if !missing.resources.is_empty() {
            if max_topup.is_none_or(|max| missing.cash > max) {
                return Err(self
                    .recovery_text(
                        msg!(unit_recovery.buy_shortfall, ru),
                        msg!(unit_recovery.buy_shortfall, en),
                    )
                    .into());
            }
            let gains = next.purchase_inputs(missing)?;
            next.building_receipt(now, uid, id, EventKind::UnitRecoveryTopup, gains, vec![])?;
        }
        let gains = quote.spend(&mut next)?;
        let v = next.entities.get_mut(uid).unwrap();
        v["x"] = (place[0] + 16).into();
        v["y"] = (place[1] + 16).into();
        v["recoveryReady"] = now
            .checked_add(quote.seconds)
            .ok_or("Invalid recovery timer")?
            .into();
        let kind = if hospital_enabled(scene) {
            EventKind::UnitRecoveryStartV4
        } else {
            let facility =
                self.free_recovery_facility(quote.facility)
                    .ok_or(self.recovery_text(
                        msg!(unit_recovery.this_building_is_busy, ru),
                        msg!(unit_recovery.this_building_is_busy, en),
                    ))?;
            next.link_recovery(uid, facility);
            EventKind::UnitRecoveryStartV3
        };
        let terms = recovery_terms(id, self.resources["level"] as u32);
        next.building_receipt(now, uid, id, kind, gains, terms)?;
        if let Some(recipe) = quote.recipe {
            next.record_vehicle_timer_start(recipe);
        }
        next.actions.last_mut().unwrap().source = casualty.source.clone();
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            self.recovery_text(
                msg!(unit_recovery.recovery_started, ru),
                msg!(unit_recovery.recovery_started, en),
            )
            .into(),
        ))
    }

    fn recovery_position(&self, scene: &Scene, uid: &str) -> Result<[i32; 2], String> {
        let v = &self.entities[uid];
        let id = number(v, "type") as u32;
        let facing = number(v, "direction") as u32;
        let origin = [(number(v, "x") - 16) as i32, (number(v, "y") - 16) as i32];
        let check = crate::world::PlacementCheck::new(self, scene);
        if check.check(id, uid, origin[0], origin[1], facing).is_ok() {
            return Ok(origin);
        }
        let mut cells: Vec<_> = self
            .owned_plots()?
            .into_iter()
            .flat_map(crate::world::plot_cells)
            .collect();
        cells.sort_by_key(|&[x, y]| ((x - origin[0]).abs().max((y - origin[1]).abs()), x, y));
        cells
            .into_iter()
            .find(|&[x, y]| check.check(id, uid, x, y, facing).is_ok())
            .ok_or_else(|| {
                self.recovery_text(
                    msg!(unit_recovery.there_is_no_room_on_your_base, ru),
                    msg!(unit_recovery.there_is_no_room_on_your_base, en),
                )
                .into()
            })
    }

    pub fn prepared_replacement(
        &self,
        scene: &Scene,
        uid: &str,
        now: i64,
    ) -> Option<ProductionSource> {
        // The UI and both command paths consult this before consuming a
        // trained squad. Only legacy packs support this instant substitution.
        if hospital_enabled(scene) {
            return None;
        }
        let wound = self.entities.get(uid)?;
        if paid(wound) || !visible(wound, now) {
            return None;
        }
        let output = number(wound, "type") as u32;
        let catalog = scene.workshop.as_ref()?;
        self.entities.iter().find_map(|(facility, v)| {
            let recipe = number(v, "productionType") as u32;
            if recipe == 0 || catalog.recipes.get(&recipe)?.output != output {
                return None;
            }
            let started = number(v, "productionStartTime");
            let r = self.workshop_recipe(scene, facility, recipe).ok()?;
            (started > 0 && started.checked_add(r.seconds)? < now).then(|| ProductionSource {
                uid: facility.clone(),
                started,
            })
        })
    }

    pub(crate) fn recover_from_training(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let now = self.workshop_clock(scene, wall)?;
        let source = self
            .prepared_replacement(scene, uid, now)
            .ok_or(self.recovery_text(
                msg!(unit_recovery.missing_replacement, ru),
                msg!(unit_recovery.missing_replacement, en),
            ))?;
        let [x, y] = self.recovery_position(scene, uid)?;
        let mut next = self.clone();
        let facility = next.entities.get_mut(&source.uid).unwrap();
        facility["productionType"] = 0.into();
        facility["productionStartTime"] = 0.into();
        next.clear_recovery(uid);
        let unit = next.entities.get_mut(uid).unwrap();
        unit["x"] = (x + 16).into();
        unit["y"] = (y + 16).into();
        unit["isDeleted"] = false.into();
        let id = number(unit, "type") as u32;
        next.building_receipt(
            now,
            uid,
            id,
            EventKind::UnitRecoveryTrained,
            BTreeMap::new(),
            vec![],
        )?;
        next.actions.last_mut().unwrap().source = Some(source.clone());
        let recipe =
            training(scene, id)
                .and_then(|quote| quote.recipe)
                .ok_or(self.recovery_text(
                    msg!(unit_recovery.this_unit_cannot_be_recovered, ru),
                    msg!(unit_recovery.this_unit_cannot_be_recovered, en),
                ))?;
        next.validate_training_source(scene, &source, recipe, next.revision)?;
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            self.recovery_text(
                msg!(unit_recovery.unit_recovered, ru),
                msg!(unit_recovery.unit_recovered, en),
            )
            .into(),
        ))
    }

    pub(crate) fn recovery_deadline_ms(&self, scene: &Scene, now: i64) -> Option<i64> {
        if self.legacy_paused_losses(scene, now).next().is_some() {
            return Some(now * 1000);
        }
        self.entities
            .iter()
            .filter_map(|(uid, v)| {
                if paid(v) {
                    if hospital_enabled(scene) {
                        return Some(number(v, "recoveryReady") * 1000);
                    }
                    if let Some(facility) = self.recovery_facility(uid) {
                        return (number(&self.entities[facility], "state") == 3)
                            .then(|| number(v, "recoveryReady") * 1000);
                    }
                    return training(scene, number(v, "type") as u32)
                        .filter(|q| self.free_recovery_facility(q.facility).is_some())
                        .map(|_| now * 1000);
                }
                let until = number(v, "recoveryUntil");
                (v["isDeleted"] == true && until > 0).then(|| until * 1000)
            })
            .min()
    }

    pub fn unit_recoveries_due(&self, scene: &Scene, now: i64) -> bool {
        self.recovery_deadline_ms(scene, now)
            .is_some_and(|at| at <= now * 1000)
    }

    fn legacy_paused_losses<'a>(
        &'a self,
        scene: &'a Scene,
        now: i64,
    ) -> impl Iterator<Item = &'a str> {
        self.mission
            .iter()
            .filter(move |m| self.mission_paused() && m.battle.result.is_none())
            .flat_map(|m| &m.battle.units)
            .filter(|u| u.hp <= 0)
            .filter_map(|u| u.profile.as_deref())
            .filter(move |uid| {
                self.entities.get(*uid).is_some_and(|v| {
                    v["isDeleted"] == true
                        && v.get("recoveryUntil").is_none()
                        && training(scene, number(v, "type") as u32).is_some()
                }) && self.actions.for_uid(uid).next_back().is_some_and(|loss| {
                    loss.kind == "mission_casualty"
                        && recovery_window(loss)
                            .is_some_and(|window| loss.at.saturating_add(window) > now)
                })
            })
    }

    pub(crate) fn settle_unit_recoveries(
        &self,
        scene: &Scene,
        wall: i64,
        authoritative: bool,
    ) -> Result<Option<Self>, String> {
        let now = self.clock(scene.economy.as_ref().ok_or("Missing game clock")?, wall)?;
        if now < self.last_action_time || !self.unit_recoveries_due(scene, now) {
            return Ok(None);
        }
        let mut next = self.clone();
        let legacy: Vec<_> = self
            .legacy_paused_losses(scene, now)
            .map(str::to_owned)
            .collect();
        if !legacy.is_empty() {
            next.show_legacy_wounds(scene, now, legacy);
            next.building_receipt(
                now,
                "recovery",
                0,
                EventKind::UnitRecoveryLegacy,
                BTreeMap::new(),
                vec![],
            )?;
        }
        for (uid, v) in &self.entities {
            if expired(v, now) {
                next.entities
                    .get_mut(uid)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove("recoveryUntil");
                let id = number(v, "type") as u32;
                next.building_receipt(
                    now,
                    uid,
                    id,
                    EventKind::UnitRecoveryExpire,
                    BTreeMap::new(),
                    vec![],
                )?;
                if next.selected.as_deref() == Some(uid) {
                    next.selected = None;
                }
                continue;
            }
            if !paid(v) {
                continue;
            }
            if !hospital_enabled(scene)
                && next.recovery_facility(uid).is_none()
                && let Some(quote) = training(scene, number(v, "type") as u32)
                && let Some(facility) = next
                    .free_recovery_facility(quote.facility)
                    .map(str::to_owned)
            {
                next.link_recovery(uid, &facility);
                // Saves from before facilities were assigned retain the paid timer.
                next.building_receipt(
                    now,
                    &facility,
                    quote.facility,
                    EventKind::UnitRecoveryLink,
                    BTreeMap::new(),
                    vec![],
                )?;
            }
            if number(v, "recoveryReady") <= now
                && (hospital_enabled(scene)
                    || next
                        .recovery_facility(uid)
                        .is_some_and(|f| number(&next.entities[f], "state") == 3))
            {
                next.finish_recovery(uid, now, BTreeMap::new())?;
            }
        }
        next.validate_transition(scene, authoritative)?;
        Ok(Some(next))
    }

    fn finish_recovery(
        &mut self,
        uid: &str,
        now: i64,
        gains: BTreeMap<String, i64>,
    ) -> Result<(), String> {
        let started = self
            .actions
            .recovery_start(uid)
            .ok_or("Missing recovery training")?;
        let (id, started) = (started.recipe, started.at);
        self.clear_recovery(uid);
        self.entities.get_mut(uid).unwrap()["isDeleted"] = false.into();
        // Normal timers and paid speedups converge here. Compensations and
        // discarded wounds have separate receipts and never count as training.
        self.systems
            .as_mut()
            .ok_or("Missing native preferences")?
            .achievement("train_units", 1, false);
        self.building_receipt(now, uid, id, EventKind::UnitRecoveryFinish, gains, vec![])?;
        self.actions.last_mut().unwrap().source = Some(ProductionSource {
            uid: uid.into(),
            started,
        });
        Ok(())
    }

    pub(crate) fn speedup_unit_recovery(
        &self,
        scene: &Scene,
        target: &str,
        now: i64,
        price: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let uid = if hospital_enabled(scene) {
            target
        } else {
            self.facility_recovery(target).ok_or(self.recovery_text(
                msg!(unit_recovery.no_recovery_in_progress, ru),
                msg!(unit_recovery.no_recovery_in_progress, en),
            ))?
        };
        let mut next = self.clone();
        next.charge_cash(price)?;
        next.finish_recovery(uid, now, [("realMoney".into(), -price)].into())?;
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            self.recovery_text(
                msg!(unit_recovery.unit_recovered, ru),
                msg!(unit_recovery.unit_recovered, en),
            )
            .into(),
        ))
    }

    pub(crate) fn valid_recovery_history(&self, scene: &Scene, casualty: &Action) -> bool {
        let Some(v) = self.entities.get(&casualty.uid) else {
            return false;
        };
        let Some(window) = recovery_window(casualty) else {
            return false;
        };
        let mut later = self.actions.for_uid(&casualty.uid).filter(|a| {
            a.sequence > casualty.sequence
                && !matches!(a.kind.as_str(), "world_move" | "world_rotate")
        });
        let until = number(v, "recoveryUntil");
        let ready = number(v, "recoveryReady");
        if until < 0 || ready < 0 || v["isInBattle"] != false && v["isDeleted"] == true {
            return false;
        }
        // Older saves opened the window when the battle ended. New wounds
        // use the casualty time and can be treated during a paused battle.
        let closed = casualty.source.as_ref().and_then(|source| {
            self.actions.for_uid(&source.uid).find(|a| {
                matches!(
                    a.kind.as_str(),
                    "mission_win" | "mission_defeat" | "pvp_retreat"
                ) && a.sequence > casualty.sequence
            })
        });
        let windows = [Some(casualty), closed];
        let known_deadline = |deadline| {
            windows
                .into_iter()
                .flatten()
                .any(|a| a.at.saturating_add(window) == deadline)
        };
        let first = later.next();
        if first.is_none() {
            return v["isDeleted"] == true && ready == 0 && (until == 0 || known_deadline(until));
        }
        let first = first.unwrap();
        let clean = |a: &Action| {
            a.recipe == casualty.recipe
                && a.at >= casualty.at
                && a.at <= self.last_action_time
                && (a.entropy.is_empty() || matches!(a.kind.as_str(), START | HOSPITAL_START))
                && a.quest_events_pending.is_empty()
                && a.shop.is_none()
        };
        if first.kind == TRAINED {
            let Some(source) = &first.source else {
                return false;
            };
            let Some(Training {
                facility,
                recipe: Some(recipe),
                ..
            }) = training(scene, casualty.recipe)
            else {
                return false;
            };
            let sequence =
                self.workshop_origin_sequence(&source.uid, recipe, source.started, first.sequence);
            let Ok(paid) = self.paid_training(recipe, sequence) else {
                return false;
            };
            return clean(first)
                && first.gains.is_empty()
                && self
                    .entities
                    .get(&source.uid)
                    .is_some_and(|v| number(v, "type") == i64::from(facility))
                && paid.output == casualty.recipe
                && source.started > 0
                && source.started.saturating_add(paid.seconds) < first.at
                && windows.into_iter().flatten().any(|a| {
                    a.sequence < first.sequence
                        && (a.at..a.at.saturating_add(window)).contains(&first.at)
                })
                && self
                    .validate_training_source(scene, source, recipe, first.sequence)
                    .is_ok()
                && returned(v, later);
        }
        if first.kind == COMPENSATION {
            return clean(first)
                && first.source.is_none()
                && first.gains.is_empty()
                && windows.into_iter().flatten().any(|a| {
                    a.sequence < first.sequence
                        && (a.at..a.at.saturating_add(window)).contains(&first.at)
                })
                && returned(v, later);
        }
        if matches!(first.kind.as_str(), EXPIRE | DISCARD) {
            return clean(first)
                && first.source.is_none()
                && first.gains.is_empty()
                && if first.kind == EXPIRE {
                    first.at >= casualty.at.saturating_add(window)
                } else {
                    windows.into_iter().flatten().any(|a| {
                        a.sequence < first.sequence
                            && (a.at..a.at.saturating_add(window)).contains(&first.at)
                    })
                }
                && until == 0
                && ready == 0
                && v["isDeleted"] == true
                && later.next().is_none();
        }
        let start = if first.kind == TOPUP {
            let Some(start) = later.next() else {
                return false;
            };
            start
        } else {
            first
        };
        if !clean(start) {
            return false;
        }
        let Ok(rules) = order::resolve(start) else {
            return false;
        };
        let Some(quote) = self.paid_recovery_quote(scene, start, rules) else {
            return false;
        };
        if first.kind == TOPUP {
            let costs = quote.inputs();
            let mut resource_count = 0;
            let mut price = 0i64;
            for (key, &amount) in &first.gains {
                if key == "realMoney" {
                    continue;
                }
                if amount <= 0 || amount > costs.get(key).copied().unwrap_or(0) {
                    return false;
                }
                let Ok(part) = rules.topup(key, amount) else {
                    return false;
                };
                price = price.saturating_add(part);
                resource_count += 1;
            }
            if !clean(first)
                || first.source.is_some()
                || first.at != start.at
                || first.sequence + 1 != start.sequence
                || resource_count == 0
                || first.gains.get("realMoney") != Some(&-price)
            {
                return false;
            }
        }
        let end = start.at.saturating_add(quote.seconds);
        let correct_price =
            start.gains == quote.inputs().into_iter().map(|(k, v)| (k, -v)).collect();
        if start.source != casualty.source
            || !correct_price
            || !windows.into_iter().flatten().any(|a| {
                a.sequence < start.sequence
                    && (a.at..a.at.saturating_add(window)).contains(&start.at)
            })
        {
            return false;
        }
        if let Some(finish) = later.next() {
            if finish.kind == COMPENSATION {
                return clean(finish)
                    && finish.at >= start.at
                    && finish.source.is_none()
                    && finish.gains.is_empty()
                    && returned(v, later);
            }
            if finish.kind == DISCARD {
                return clean(finish)
                    && finish.at >= start.at
                    && finish.source.is_none()
                    && finish.gains.is_empty()
                    && until == 0
                    && ready == 0
                    && v["isDeleted"] == true
                    && later.next().is_none();
            }
            let correct_finish = if finish.at >= end {
                finish.gains.is_empty()
            } else {
                rules.speedup(end - finish.at).is_ok_and(|price| {
                    finish.gains == BTreeMap::from([("realMoney".into(), -price)])
                })
            };
            finish.kind == FINISH
                && clean(finish)
                && finish.at >= start.at
                && correct_finish
                && finish
                    .source
                    .as_ref()
                    .is_some_and(|s| s.uid == casualty.uid && s.started == start.at)
                && returned(v, later)
        } else {
            v["isDeleted"] == true
                && ready == end
                && known_deadline(until)
                && start.at < until
                && match start.kind.as_str() {
                    LEGACY_START => true,
                    HOSPITAL_START => {
                        hospital_enabled(scene) && self.recovery_facility(&casualty.uid).is_none()
                    }
                    _ => self.recovery_facility(&casualty.uid).is_some(),
                }
        }
    }

    pub(crate) fn validate_recovery_fields(&self, scene: &Scene) -> Result<(), String> {
        for loss in self.actions.of_kind(DEFENCE_LOSS) {
            if loss.source.is_some()
                || !loss.gains.is_empty()
                || !loss.entropy.is_empty()
                || !loss.quest_events_pending.is_empty()
                || loss.at > self.last_action_time
                || self
                    .entities
                    .get(&loss.uid)
                    .is_none_or(|v| number(v, "type") != i64::from(loss.recipe))
                || !self.valid_recovery_history(scene, loss)
            {
                return Err("Invalid PvP defence casualty".into());
            }
        }
        let placement = crate::world::PlacementCheck::for_save(self, scene);
        for (uid, v) in &self.entities {
            if let Some(link) = v.get("recoveringUnit")
                && (link
                    .as_str()
                    .is_none_or(|unit| self.recovery_facility(unit) != Some(uid))
                    || !hospital_enabled(scene)
                        && (v["isDeleted"] == true || number(v, "productionType") != 0)
                    || v["isInBattle"] == true
                    || ![0, 3].contains(&number(v, "state")))
            {
                return Err("Invalid recovery facility".into());
            }
            if let Some(link) = v.get("recoveryFacility")
                && (!paid(v)
                    || link.as_str().is_none_or(|facility| {
                        self.facility_recovery(facility) != Some(uid)
                            || training(scene, number(v, "type") as u32).is_none_or(|q| {
                                number(&self.entities[facility], "type") != i64::from(q.facility)
                            })
                    }))
            {
                return Err("Invalid unit recovery assignment".into());
            }
            if v.get("recoveryUntil").is_none() && v.get("recoveryReady").is_none() {
                continue;
            }
            if v["isDeleted"] != true
                || v["isInBattle"] != false
                || number(v, "recoveryUntil") <= 0
                || v.get("recoveryReady").is_some() && !paid(v)
                || !self
                    .actions
                    .for_uid(uid)
                    .any(|a| matches!(a.kind.as_str(), "mission_casualty" | DEFENCE_LOSS))
                || training(scene, number(v, "type") as u32).is_none()
            {
                return Err("Invalid unit recovery archive".into());
            }
            if paid(v) {
                placement.check(
                    number(v, "type") as u32,
                    uid,
                    number(v, "x") as i32 - 16,
                    number(v, "y") as i32 - 16,
                    number(v, "direction") as u32,
                )?;
            }
        }
        Ok(())
    }
}

fn returned<'a>(unit: &Value, mut later: impl Iterator<Item = &'a Action>) -> bool {
    unit["isDeleted"] != true
        || later.any(|a| {
            matches!(
                a.kind.as_str(),
                "mission_casualty" | DEFENCE_LOSS | "entity_sell"
            )
        })
}
