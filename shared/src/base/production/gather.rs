//! Collection follows Building.updateTooltipGatherUsingJuggler0xbf48d.
//! Integer-clock backend receipts retain their legacy boundary.
//! New UI actions reserve storage and mark quests at touch; RNG/wallet at callback.
//! Legacy backend receipts keep their established immediate-commit semantics.
use crate::callback_clock::{CallbackTime, FlightTrigger, flight_delay, time};
use crate::production::{EventKind, order::callbacks};
use crate::{
    Scene,
    production::{Command, ProductionSource, State, number},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
const KEY: &str = "__native_production_gathers";
pub const SECONDS: i64 = crate::tuning::LEGACY_PRODUCTION_GATHER_SECONDS;
pub const SOURCE_SECONDS: i64 = crate::tuning::PRODUCTION_GATHER_SECONDS;
const _: () = {
    assert!(SECONDS > 0 && SECONDS <= i32::MAX as i64);
    assert!(SOURCE_SECONDS > 0 && SOURCE_SECONDS <= i32::MAX as i64);
};
fn seconds(precise: bool) -> i64 {
    if precise { SOURCE_SECONDS } else { SECONDS }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Family {
    Resource,
    Material,
    Research,
}
impl Family {
    fn begin(self) -> EventKind {
        match self {
            Self::Resource => EventKind::GatherResource,
            Self::Material => EventKind::GatherMaterial,
            Self::Research => EventKind::GatherResearch,
        }
    }
    fn start(self) -> &'static str {
        match self {
            Self::Resource => "start",
            Self::Material => "workshop_start",
            Self::Research => "research_start",
        }
    }
    fn finish(self) -> &'static str {
        match self {
            Self::Resource => "collect",
            Self::Material => "workshop_collect",
            Self::Research => "research_finish",
        }
    }
    fn from_begin(kind: &str) -> Option<Self> {
        [Self::Resource, Self::Material, Self::Research]
            .into_iter()
            .find(|f| f.begin().as_str() == kind)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Pending {
    pub family: Family,
    pub recipe: u32,
    pub started: i64,
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delay_seconds: Option<u32>,
    pub sequence: u64,
}
impl Pending {
    pub(crate) fn duration_ms(&self) -> i64 {
        i64::from(
            self.delay_seconds
                .unwrap_or_else(|| callbacks::original().production(self.at_ms.is_some())),
        ) * 1000
    }

    fn deadline_ms(&self) -> i64 {
        self.at_ms.unwrap_or(self.at * 1000) + self.duration_ms()
    }
}
impl State {
    pub fn pending_production_gathers(&self) -> Result<BTreeMap<String, Pending>, String> {
        match self.systems.as_ref().and_then(|s| s.preferences.get(KEY)) {
            None => Ok(BTreeMap::new()),
            Some(v) => serde_json::from_value(v.clone())
                .map_err(|_| "Invalid production gather queue".into()),
        }
    }
    pub fn production_gathering(&self, uid: &str) -> bool {
        self.systems
            .as_ref()
            .and_then(|s| s.preferences.get(KEY))
            .is_some_and(|v| v.get(uid).is_some())
    }
    pub fn gathering(&self, uid: &str) -> bool {
        self.upgrade_gathering(uid)
            || self.production_gathering(uid)
            || self.repair_started_ms(uid).is_some()
    }
    fn save_production_gathers(&mut self, queue: &BTreeMap<String, Pending>) -> Result<(), String> {
        let prefs = &mut self
            .systems
            .as_mut()
            .ok_or("Missing gather preferences")?
            .preferences;
        if queue.is_empty() {
            prefs.remove(KEY);
        } else {
            prefs.insert(
                KEY.into(),
                serde_json::to_value(queue).map_err(|e| e.to_string())?,
            );
        }
        Ok(())
    }
    fn gather_duration(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        family: Family,
        started: i64,
        sequence: u64,
    ) -> Result<i64, String> {
        let e = self.entities.get(uid).ok_or("Missing gather building")?;
        let kind = number(e, "type") as u32;
        let terms = self.order_terms(uid, id, started, sequence)?;
        match family {
            Family::Resource => {
                if [1026, 1028].contains(&kind) {
                    return Err("Use harvester, not crystal field".into());
                }
                let c = scene.economy.as_ref().ok_or("Missing resource catalog")?;
                if !c
                    .buildings
                    .get(&kind)
                    .is_some_and(|b| b.recipes.contains(&id))
                {
                    return Err("Wrong resource gather building".into());
                }
                terms
                    .recipes
                    .get(&id)
                    .map(|r| r.seconds)
                    .ok_or("Unknown gathered resource".into())
            }
            Family::Material => {
                let c = scene.workshop.as_ref().ok_or("Missing workshop catalog")?;
                if !c.buildings.get(&kind).is_some_and(|ids| ids.contains(&id)) {
                    return Err("Wrong material gather building".into());
                }
                terms
                    .training
                    .get(&id)
                    .filter(|r| !r.unit())
                    .ok_or("Training requires placement, not gathering")?;
                let origin = self.workshop_origin_sequence(uid, id, started, sequence);
                Ok(terms.training(self, id, origin)?.seconds)
            }
            Family::Research => {
                if kind != crate::tuning::facility::RESEARCH_CENTER {
                    return Err("Wrong research gather building".into());
                }
                terms
                    .research
                    .get(&id)
                    .map(|r| r.seconds)
                    .ok_or("Unknown gathered research".into())
            }
        }
    }
    pub fn reserved_gather_resources(
        &self,
        _scene: &Scene,
    ) -> Result<BTreeMap<String, i64>, String> {
        let mut reserved = BTreeMap::new();
        for (uid, p) in self
            .pending_production_gathers()?
            .iter()
            .filter(|(_, p)| p.family == Family::Resource)
        {
            let r = self
                .order_terms(uid, p.recipe, p.started, p.sequence)?
                .resource(p.recipe)?;
            for key in ["fuel", "iron"] {
                if let Some(out) = r.outputs.get(key) {
                    let n = reserved.entry(key.into()).or_insert(0i64);
                    *n = n.checked_add(out.count).ok_or("Gather storage overflow")?;
                }
            }
        }
        Ok(reserved)
    }
    pub(super) fn record_gather_quests(
        &mut self,
        scene: &Scene,
        recipe: u32,
    ) -> Result<(), String> {
        if let Some(c) = &scene.progression {
            let s = self.systems.as_mut().ok_or("Missing quest state")?;
            s.event(c, self.resources["level"], 4, recipe)?;
            s.event(c, self.resources["level"], 12, 99999)?;
        }
        Ok(())
    }
    pub fn begin_production_gather(
        &self,
        scene: &Scene,
        cmd: &Command,
        family: Family,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let clock = CallbackTime::seconds(self, scene, wall)?;
        self.begin_production_gather_at(scene, cmd, family, clock, false)
    }
    pub fn begin_production_gather_ms(
        &self,
        scene: &Scene,
        cmd: &Command,
        family: Family,
        wall_ms: i64,
    ) -> Result<(Self, String), String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.begin_production_gather_at(scene, cmd, family, clock, false)
    }
    pub(crate) fn begin_online_production_gather(
        &self,
        scene: &Scene,
        cmd: &Command,
        family: Family,
        wall_ms: i64,
    ) -> Result<(Self, String), String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.begin_production_gather_at(scene, cmd, family, clock, true)
    }

    fn begin_production_gather_at(
        &self,
        scene: &Scene,
        cmd: &Command,
        family: Family,
        clock: CallbackTime,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let wall = clock.wall;
        clock.check_order(self)?;
        let Command::Collect {
            uid,
            recipe,
            started,
        } = cmd
        else {
            return Err("Gather requires ready production".into());
        };
        if self.gathering(uid) {
            return Err(msg!(gather.production_collection_in_progress; self.language_id()).into());
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time
            || now
                .checked_add(seconds(clock.precise))
                .is_none_or(|n| n >= i32::MAX as i64)
        {
            return Err(msg!(gather.invalid_collection_time; self.language_id()).into());
        }
        // A tap reserves a ready order. Material/research rewards are only
        // evaluated when its callback commits, using the same eligibility checks.
        match family {
            Family::Resource => {
                self.gather_duration(scene, uid, *recipe, family, *started, self.revision)?;
                self.check_resource_gather(scene, cmd, wall)?;
            }
            Family::Material => self.check_workshop_gather(scene, uid, *recipe, *started, now)?,
            Family::Research => self.check_research_gather(scene, uid, *recipe, *started, now)?,
        }
        let mut next = self.clone();
        next.selected = None;
        if family != Family::Research {
            next.record_gather_quests(scene, *recipe)?;
        }
        next.building_receipt(now, uid, *recipe, family.begin(), BTreeMap::new(), vec![])?;
        next.actions.last_mut().unwrap().at_ms = clock.stamp(clock.precise);
        next.actions.last_mut().unwrap().source = Some(ProductionSource {
            uid: uid.clone(),
            started: *started,
        });
        let mut queue = self.pending_production_gathers()?;
        queue.insert(
            uid.clone(),
            Pending {
                family,
                recipe: *recipe,
                started: *started,
                at: now,
                at_ms: clock.stamp(clock.precise),
                delay_seconds: callbacks::current().production_override(clock.precise),
                sequence: next.revision,
            },
        );
        next.save_production_gathers(&queue)?;
        if authoritative {
            // Eligibility, timer ordering and storage reservations were checked
            // above. This command only changes the queue and appends its receipt.
            next.validate_header(scene)?;
        } else {
            next.validate(scene)?;
        }
        Ok((next, msg!(gather.collecting; self.language_id()).into()))
    }
    pub(crate) fn production_deadline_ms(&self) -> Result<Option<i64>, String> {
        Ok(self
            .pending_production_gathers()?
            .values()
            .map(Pending::deadline_ms)
            .min())
    }

    pub(crate) fn research_flight_deadline_ms(&self) -> Result<Option<i64>, String> {
        crate::callback_clock::next_flight(self.pending_research_flights())
    }

    pub fn production_gathers_due(&self, scene: &Scene, wall: i64) -> Result<bool, String> {
        let clock = CallbackTime::seconds(self, scene, wall)?;
        self.production_gathers_due_at(scene, clock)
    }
    pub fn production_gathers_due_ms(&self, scene: &Scene, wall_ms: i64) -> Result<bool, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.production_gathers_due_at(scene, clock)
    }
    fn production_gathers_due_at(
        &self,
        _scene: &Scene,
        clock: CallbackTime,
    ) -> Result<bool, String> {
        Ok(self
            .pending_production_gathers()?
            .values()
            .any(|p| clock.now_ms >= p.deadline_ms()))
    }
    pub fn settle_production_gathers(
        &self,
        scene: &Scene,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        let clock = CallbackTime::seconds(self, scene, wall)?;
        self.settle_production_gathers_at(scene, clock, entropy, false)
    }
    pub fn settle_production_gathers_ms(
        &self,
        scene: &Scene,
        wall_ms: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.settle_production_gathers_at(scene, clock, entropy, false)
    }
    pub(crate) fn settle_online_production_gathers(
        &self,
        scene: &Scene,
        wall_ms: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.settle_production_gathers_at(scene, clock, entropy, true)
    }

    fn settle_production_gathers_at(
        &self,
        scene: &Scene,
        clock: CallbackTime,
        mut entropy: impl FnMut() -> Result<u32, String>,
        authoritative: bool,
    ) -> Result<Option<Self>, String> {
        let wall = clock.wall;
        if !self.production_gathers_due_at(scene, clock)? {
            return Ok(None);
        }
        clock.check_order(self)?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        let mut queue = self.pending_production_gathers()?;
        let mut due: Vec<_> = queue
            .iter()
            .filter(|(_, p)| clock.now_ms >= p.deadline_ms())
            .map(|(u, p)| (u.clone(), p.clone()))
            .collect();
        if !authoritative {
            self.validate(scene)?;
        }
        due.sort_by_key(|(_, p)| p.sequence);
        let validate_result = due
            .last()
            .is_some_and(|(_, p)| p.family == Family::Resource);
        for (uid, p) in due {
            queue.remove(&uid);
            next.save_production_gathers(&queue)?;
            let cmd = Command::Collect {
                uid,
                recipe: p.recipe,
                started: p.started,
            };
            match p.family {
                Family::Resource => {
                    next.resource_after_gather(
                        scene,
                        &cmd,
                        wall,
                        clock.stamp(p.at_ms.is_some()),
                        &mut entropy,
                    )?;
                }
                Family::Material => {
                    next = next
                        .workshop_after_gather(
                            scene,
                            &cmd,
                            wall,
                            clock.stamp(p.at_ms.is_some()),
                            authoritative,
                            &mut entropy,
                        )?
                        .0;
                }
                Family::Research => {
                    next = next
                        .research_after_gather(
                            scene,
                            &cmd,
                            wall,
                            clock.stamp(p.at_ms.is_some()),
                            authoritative,
                        )?
                        .0;
                }
            }
        }
        if authoritative {
            next.validate_header(scene)?;
        } else if validate_result {
            next.validate(scene)?;
        }
        Ok(Some(next))
    }
    pub(crate) fn validate_production_gathers(&self, scene: &Scene) -> Result<(), String> {
        let mut expected = BTreeMap::<String, Pending>::new();
        for a in &self.actions {
            if let Some(family) = Family::from_begin(&a.kind) {
                let source = a
                    .source
                    .as_ref()
                    .ok_or("Gather missing production identity")?;
                if source.uid != a.uid
                    || source.started <= 0
                    || a.at <= 0
                    || a.at > self.last_action_time
                    || !a.gains.is_empty()
                    || !a.entropy.is_empty()
                    || a.shop.is_some()
                    || !a.quest_events_pending.is_empty()
                    || expected.contains_key(&a.uid)
                {
                    return Err("Invalid/repeated production gather".into());
                }
                let origin = self
                    .actions
                    .order_start(&a.uid, a.recipe, family.start(), None, a.sequence)
                    .map(|s| s.at)
                    .or_else(|| {
                        scene
                            .entities
                            .iter()
                            .find(|e| {
                                e.uid == a.uid
                                    && number(&e.archived, "productionType") == a.recipe as i64
                            })
                            .map(|e| number(&e.archived, "productionStartTime"))
                    })
                    .ok_or("Gather without production origin")?;
                if self.production_forced_start(&a.uid, a.recipe, origin, a.sequence)
                    != source.started
                {
                    return Err("Gather production timer changed".into());
                }
                let seconds = self.gather_duration(
                    scene,
                    &a.uid,
                    a.recipe,
                    family,
                    source.started,
                    a.sequence,
                )?;
                if a.at <= source.started + seconds {
                    return Err("Gather started before ready".into());
                }
                expected.insert(
                    a.uid.clone(),
                    Pending {
                        family,
                        recipe: a.recipe,
                        started: source.started,
                        at: a.at,
                        at_ms: a.at_ms,
                        delay_seconds: callbacks::resolve(a)?
                            .production_override(a.at_ms.is_some()),
                        sequence: a.sequence,
                    },
                );
            } else if let Some(p) = expected.get(&a.uid) {
                if matches!(a.kind.as_str(), "flight_research" | "flight_research_touch") {
                    continue;
                }
                if a.kind != p.family.finish()
                    || a.recipe != p.recipe
                    || time(a) < p.deadline_ms()
                    || a.at_ms.is_some() != p.at_ms.is_some()
                {
                    return Err("Busy gather has an invalid intervening action".into());
                }
                expected.remove(&a.uid);
            }
        }
        let pending = self.pending_production_gathers()?;
        if pending != expected {
            return Err("Production gather queue differs from history".into());
        }
        let mut flown = std::collections::BTreeSet::new();
        for a in self
            .actions
            .iter()
            .filter(|a| matches!(a.kind.as_str(), "flight_research" | "flight_research_touch"))
        {
            let finished = self
                .actions
                .of_kind("research_finish")
                .find(|f| f.kind == "research_finish" && f.uid == a.uid && f.recipe == a.recipe)
                .ok_or("Research flight without finish")?;
            let gather = self
                .actions
                .of_kind("gather_research")
                .find(|g| g.kind == "gather_research" && g.uid == a.uid && g.recipe == a.recipe)
                .ok_or("Research flight without gather")?;
            if !flown.insert(a.recipe)
                || a.sequence <= finished.sequence
                || finished.sequence <= gather.sequence
                || a.at > self.last_action_time
                || time(a)
                    < time(finished)
                        + if a.kind == "flight_research_touch" {
                            0
                        } else {
                            flight_delay(finished)?
                        }
                || a.at_ms.is_some() != finished.at_ms.is_some()
                || !a.gains.is_empty()
                || !a.entropy.is_empty()
                || a.source.is_some()
                || a.shop.is_some()
                || !a.quest_events_pending.is_empty()
            {
                return Err("Invalid/repeated research flight event".into());
            }
        }
        for (uid, p) in pending {
            let e = self
                .entities
                .get(&uid)
                .ok_or("Missing pending gather entity")?;
            if number(e, "state") != 3
                || e["isDeleted"] == true
                || e["isInBattle"] == true
                || number(e, "productionType") != p.recipe as i64
                || number(e, "productionStartTime") != p.started
            {
                return Err("Pending gather entity changed".into());
            }
        }
        Ok(())
    }
    pub fn pending_research_flights(&self) -> Vec<&crate::production::Action> {
        self.actions
            .of_kind("research_finish")
            .filter(|f| {
                f.kind == "research_finish"
                    && self.actions.of_kind("gather_research").any(|g| {
                        g.kind == "gather_research"
                            && g.uid == f.uid
                            && g.recipe == f.recipe
                            && g.sequence < f.sequence
                    })
                    && !self.actions.iter().any(|a| {
                        matches!(a.kind.as_str(), "flight_research" | "flight_research_touch")
                            && a.recipe == f.recipe
                    })
            })
            .collect()
    }
    pub fn research_flights_due(&self, scene: &Scene, wall: i64) -> Result<bool, String> {
        let clock = CallbackTime::seconds(self, scene, wall)?;
        self.research_flights_due_at(scene, clock)
    }
    pub fn research_flights_due_ms(&self, scene: &Scene, wall_ms: i64) -> Result<bool, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.research_flights_due_at(scene, clock)
    }
    fn research_flights_due_at(&self, _scene: &Scene, clock: CallbackTime) -> Result<bool, String> {
        Ok(self
            .research_flight_deadline_ms()?
            .is_some_and(|at| clock.now_ms >= at))
    }
    pub fn settle_research_flights(
        &self,
        scene: &Scene,
        wall: i64,
    ) -> Result<Option<Self>, String> {
        let clock = CallbackTime::seconds(self, scene, wall)?;
        self.settle_research_flights_at(scene, clock, false)
    }
    pub fn settle_research_flights_ms(
        &self,
        scene: &Scene,
        wall_ms: i64,
    ) -> Result<Option<Self>, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.settle_research_flights_at(scene, clock, false)
    }
    pub(crate) fn settle_research_flights_online(
        &self,
        scene: &Scene,
        wall_ms: i64,
    ) -> Result<Option<Self>, String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.settle_research_flights_at(scene, clock, true)
    }
    fn settle_research_flights_at(
        &self,
        scene: &Scene,
        clock: CallbackTime,
        authoritative: bool,
    ) -> Result<Option<Self>, String> {
        let ids =
            crate::callback_clock::due_flights(self.pending_research_flights(), clock.now_ms)?;
        if ids.is_empty() {
            return Ok(None);
        }
        clock.check_order(self)?;
        let mut next = self.clone();
        for id in ids {
            next = next
                .finish_research_flight(scene, id, clock, FlightTrigger::Timer, authoritative)?
                .0;
        }
        Ok(Some(next))
    }
    pub fn pickup_reward_bonus(
        &self,
        scene: &Scene,
        id: u32,
        wall: i64,
    ) -> Result<(Self, String), String> {
        let clock = CallbackTime::seconds(self, scene, wall)?;
        self.pickup_reward_bonus_at(scene, id, clock, false)
    }
    pub fn pickup_reward_bonus_ms(
        &self,
        scene: &Scene,
        id: u32,
        wall_ms: i64,
    ) -> Result<(Self, String), String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.pickup_reward_bonus_at(scene, id, clock, false)
    }
    pub(crate) fn pickup_reward_bonus_online(
        &self,
        scene: &Scene,
        id: u32,
        wall_ms: i64,
    ) -> Result<(Self, String), String> {
        let clock = CallbackTime::millis(self, scene, wall_ms)?;
        self.pickup_reward_bonus_at(scene, id, clock, true)
    }
    fn pickup_reward_bonus_at(
        &self,
        scene: &Scene,
        id: u32,
        clock: CallbackTime,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        if (11000..11200).contains(&id) {
            self.pickup_upgrade_bonus_at(scene, id, clock, authoritative)
        } else {
            self.finish_research_flight(scene, id, clock, FlightTrigger::Pickup, authoritative)
        }
    }
    fn finish_research_flight(
        &self,
        scene: &Scene,
        id: u32,
        clock: CallbackTime,
        trigger: FlightTrigger,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        let wall = clock.wall;
        if !authoritative {
            self.validate(scene)?;
        }
        clock.check_order(self)?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        let source = self
            .pending_research_flights()
            .into_iter()
            .find(|a| a.recipe == id)
            .ok_or(msg!(gather.bonus_already_collected; self.language_id()))?;
        if now < self.last_action_time || clock.now_ms < trigger.earliest_ms(source)? {
            return Err(msg!(gather.bonus_not_ready_yet; self.language_id()).into());
        }
        let mut next = self.clone();
        if let Some(c) = &scene.progression {
            next.systems.as_mut().ok_or("Missing quest state")?.event(
                c,
                next.resources["level"],
                52,
                id,
            )?;
        }
        next.building_receipt(
            now,
            &source.uid,
            id,
            if trigger == FlightTrigger::Pickup {
                EventKind::FlightResearchTouch
            } else {
                EventKind::FlightResearch
            },
            BTreeMap::new(),
            vec![],
        )?;
        next.actions.last_mut().unwrap().at_ms = clock.stamp(source.at_ms.is_some());
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            msg!(gather.research_bonus_collected; self.language_id()).into(),
        ))
    }
}
