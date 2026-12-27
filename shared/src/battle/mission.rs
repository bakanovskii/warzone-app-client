//! Atomic profile integration for native mission sessions. Candidate-only changes:
//! caller commits through Profile before publishing a move, casualty or reward.
use crate::production::EventKind;
mod rewards;
use crate::{
    Scene,
    battle::{ArmyUnit, Battle},
    production::{ProductionSource, State, number},
};
pub(crate) use rewards::validate_campaign_rules;
use rewards::{Rewards, Schedule};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_classes: Option<u8>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub camera_serial: u64,
    pub camera: [f64; 3],
    pub id: String,
    pub opened: i64,
    pub reward_eligible: bool,
    pub battle: Battle,
}

impl Session {
    /// Only transfer local input across snapshots of the same attempt.
    /// The current profile revision can change when a setting is acknowledged.
    pub fn same_attempt(&self, other: &Self) -> bool {
        self.id == other.id
            && self.opened == other.opened
            && self.battle.mission == other.battle.mission
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Command {
    RefillEnergy,
    UseEnergyCan(u32),
    PvpDialogue,
    FinishPvp,
    PvpTimeout,
    NextOpponent,
    Open(String),
    Suspend,
    Resume(String),
    AdvanceDialogue,
    Tutorial(crate::battle::TutorialCommand),
    Place([i32; 2], u32),
    Unplace(String),
    Reposition(String, [i32; 2]),
    Start,
    Move(String, [i32; 2]),
    Attack(String, String),
    AttackFrom(String, String, [i32; 2]),
    AttackAll(String),
    Skip,
    CancelPlacement,
    Surrender,
    Retreat,
    Return,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Deployment {
    Place([i32; 2], u32),
    Unplace(String),
    Reposition(String, [i32; 2]),
}

pub const MAX_DEPLOYMENT_EDITS: usize = 512;

impl Deployment {
    pub fn from_command(command: &Command) -> Option<Self> {
        match command {
            Command::Place(point, unit) => Some(Self::Place(*point, *unit)),
            Command::Unplace(uid) => Some(Self::Unplace(uid.clone())),
            Command::Reposition(uid, point) => Some(Self::Reposition(uid.clone(), *point)),
            _ => None,
        }
    }

    pub fn position(&self) -> Option<[i32; 2]> {
        match self {
            Self::Place(point, _) | Self::Reposition(_, point) => Some(*point),
            Self::Unplace(_) => None,
        }
    }

    fn apply(
        &self,
        battle: &mut Battle,
        config: &crate::battle::Config,
        definition: Option<&crate::battle::Definition>,
        state: &State,
    ) -> Result<(bool, &'static str), String> {
        match self {
            Self::Place(point, kind) => {
                let placed = battle.place(config, *point, *kind)?;
                if placed {
                    let unit = battle.units.last_mut().ok_or("Missing placed troop")?;
                    let definition = definition.ok_or("Missing player troop definition")?;
                    let (health, speed) = crate::battle::unit_balance(
                        battle.unit_balance_v2,
                        battle.unit_balance_v4,
                        unit.id,
                        definition.health,
                        definition.speed,
                    );
                    unit.hp = health;
                    unit.hp_max = health;
                    let bonus = state.mission_gift_bonus(
                        unit.id,
                        unit.profile.as_deref().ok_or("Missing deployed profile")?,
                    );
                    unit.attack = definition.attack + bonus * crate::tuning::SKALOV_ATTACK_BONUS;
                    unit.distance = crate::battle::unit_distance(
                        battle.unit_balance_v3,
                        battle.unit_balance_v5,
                        unit.id,
                        definition.distance,
                    ) + bonus * crate::tuning::SKALOV_RANGE_BONUS;
                    unit.speed = speed;
                }
                Ok((placed, msg!(zombies.squad_placed, ru)))
            }
            Self::Unplace(uid) => Ok((
                battle.unplace(uid),
                msg!(mission.squad_returned_to_deployment_list; state.language_id()),
            )),
            Self::Reposition(uid, point) => Ok((
                battle.reposition(config, uid, *point),
                msg!(mission.squad_moved_in_deployment_zone; state.language_id()),
            )),
        }
    }
}

/// Boundaries inside a normal mission turn. Early-return commands may omit stages.
#[derive(Clone, Copy)]
pub enum TurnStage {
    Prepared,
    Applied,
    Validated,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MissionMode {
    Full,
    Online,
    Revenge,
}

impl State {
    /// Applies a placement draft to the board. The actual Start still checks the
    /// authoritative roster and records the deployment in the profile.
    pub fn edit_deployment(&mut self, scene: &Scene, edits: &[Deployment]) -> Result<(), String> {
        let config = scene.combat.as_ref().ok_or("Missing combat rules")?;
        if edits.len() > MAX_DEPLOYMENT_EDITS {
            return Err(msg!(mission.too_many_deployment_changes; self.language_id()).into());
        }
        let mut session = self
            .mission
            .as_ref()
            .filter(|session| {
                session.battle.phase == "placement" && session.battle.result.is_none()
            })
            .ok_or(msg!(mission.no_deployment_in_progress; self.language_id()))?
            .clone();
        let mut definitions = BTreeMap::new();
        for edit in edits {
            let definition = if let Deployment::Place(_, kind) = edit {
                definitions
                    .entry(*kind)
                    .or_insert_with(|| self.mission_player_definition(scene, *kind))
                    .as_ref()
            } else {
                None
            };
            if !edit.apply(&mut session.battle, config, definition, self)?.0 {
                return Err(match edit {
                    Deployment::Place(_, kind) if session.battle.available(*kind) == 0 => {
                        msg!(mission.no_reserve_squads_of_this_type; self.language_id())
                    }
                    Deployment::Unplace(_) => msg!(mission.squad_no_longer_on_the_battlefield, ru),
                    Deployment::Reposition(uid, _) if session.battle.index(uid).is_none() => {
                        msg!(mission.choose_other_squad; self.language_id())
                    }
                    _ => msg!(mission.select_a_free_tile_in_the_deployment, ru),
                }
                .into());
            }
        }
        self.mission = Some(session);
        Ok(())
    }

    /// Deployment receipts are emitted by Start, separately from the preview
    /// opening. Reuse their durable timestamp without changing save checksums.
    pub fn pvp_battle_started_at(&self) -> Option<i64> {
        let session = self
            .mission
            .as_ref()
            .filter(|s| s.battle.pvp.is_some() && s.battle.phase != "placement")?;
        Some(
            self.actions
                .for_source(&session.id)
                .filter(|a| {
                    a.kind == "mission_deploy"
                        && a.source
                            .as_ref()
                            .is_some_and(|s| s.started == session.opened)
                })
                .map(|a| a.at)
                .min()
                .unwrap_or(session.opened),
        )
    }
    /// Both the deployment receipt and the deadline use game time in seconds.
    /// No countdown runs while the player is still arranging troops.
    pub fn pvp_remaining(&self, game_time: i64) -> Option<i64> {
        let start = self.pvp_battle_started_at()?;
        let elapsed = game_time.saturating_sub(start).max(0);
        Some((crate::tuning::PVP_DURATION - elapsed).max(0))
    }

    /// Battle rewards share storage with production gathers already in flight.
    /// Keep legacy over-cap balances intact, but do not add to them.
    fn battle_resource_gain(
        &self,
        scene: &Scene,
        resource: &str,
        count: i64,
    ) -> Result<i64, String> {
        if count < 0 {
            return Err("Negative battle reward".into());
        }
        if !matches!(resource, "fuel" | "iron") {
            return Ok(count);
        }
        let catalog = scene.economy.as_ref().ok_or("Missing storage catalog")?;
        let reserved = self.reserved_gather_resources(scene)?;
        let free = self
            .capacity(catalog, resource)
            .saturating_sub(self.resources[resource])
            .saturating_sub(reserved.get(resource).copied().unwrap_or(0))
            .max(0);
        Ok(count.min(free))
    }

    fn battle_award(
        &mut self,
        award: &crate::systems::Award,
        scene: &Scene,
        now: i64,
        gains: &mut BTreeMap<String, i64>,
    ) -> Result<(), String> {
        if matches!(award.kind.as_str(), "fuel" | "iron") {
            let count = award
                .count
                .parse::<i64>()
                .map_err(|_| "Unsupported award count")?;
            let count = self.battle_resource_gain(scene, &award.kind, count)?;
            if count == 0 {
                return Ok(());
            }
            let mut capped = award.clone();
            capped.count = count.to_string();
            self.award(&capped, scene, now, gains)
        } else {
            self.award(award, scene, now, gains)
        }
    }

    /// Completion history protects replay rewards even if an old preference
    /// import omitted the Mission flag. Never reset completion to pay cash again.
    pub fn campaign_completed(&self, id: u32) -> bool {
        if self
            .facts
            .as_ref()
            .is_some_and(|f| f.completed.contains(&id))
        {
            return true;
        }
        self.systems
            .as_ref()
            .is_some_and(|p| p.flag(&format!("Mission-{id}")))
            || self
                .actions
                .of_kind("mission_win")
                .any(|a| a.kind == "mission_win" && a.recipe == id)
    }
    /// Native scene visibility uses an existing preference-map entry, so old
    /// checksummed saves acquire no implicit serialized field on deserialization.
    pub fn mission_paused(&self) -> bool {
        self.systems
            .as_ref()
            .is_some_and(|p| p.flag("__native_mission_paused"))
    }
    #[cfg(feature = "ui")]
    pub(crate) fn surrendered_pvp_tutorial(&self) -> bool {
        self.mission.as_ref().is_some_and(|s| {
            s.battle.mission == "pvptutorial_1"
                && s.battle.result.as_deref() == Some("lose")
                && self
                    .actions
                    .for_uid_kind(&s.id, "pvp_retreat")
                    .next_back()
                    .is_some()
        })
    }
    pub fn mission_access(&self, scene: &Scene, name: &str) -> Result<(), String> {
        self.check_mission_access(scene, name, false)
    }

    fn check_mission_access(
        &self,
        scene: &Scene,
        name: &str,
        free_revenge: bool,
    ) -> Result<(), String> {
        let c = scene
            .combat
            .as_ref()
            .ok_or(msg!(mission.missing_mission_data; self.language_id()))?;
        let m = c
            .missions
            .get(name)
            .ok_or(msg!(mission.unknown_mission; self.language_id()))?;
        let p = self
            .systems
            .as_ref()
            .ok_or(msg!(mission.missing_game_profile; self.language_id()))?;
        if m.mission_id == 5990 || m.opponent.is_some() {
            if c.pvp.is_none() {
                return Err(msg!(mission.missing_pvp_tutorial_data; self.language_id()).into());
            }
            if m.mission_id == 5990 && p.flag("TutorialPVPComplete") {
                return Err(msg!(mission.tutorial_complete; self.language_id()).into());
            }
            if self.resources["level"] < crate::tuning::PVP_MIN_LEVEL {
                return Err(format_msg!(
                    mission.battles_unlock_at_level,
                    self.language_id(),
                    crate::tuning::PVP_MIN_LEVEL
                ));
            }
            if self.mission_roster(scene).is_empty() {
                return Err(msg!(mission.prepare_your_army_first; self.language_id()).into());
            }
            if !free_revenge
                && self.resources["playMoney"] < crate::pvp::match_price(self.resources["level"])?
            {
                return Err(
                    msg!(mission.not_enough_coins_to_find_an_opponent; self.language_id()).into(),
                );
            }
        }
        if m.parent != 0
            && !p.flag(&format!("Mission-{}", m.parent))
            && !p.flag(&format!("MissionUnlock-{}", m.mission_id))
        {
            let title = c
                .missions
                .values()
                .find(|p| p.mission_id == m.parent)
                .map_or_else(|| m.parent.to_string(), |p| p.title.clone());
            return Err(format_msg!(
                mission.complete_title_first,
                self.language_id(),
                title = title
            ));
        }
        Ok(())
    }
    pub fn mission_roster(&self, scene: &Scene) -> Vec<ArmyUnit> {
        let Some(c) = &scene.combat else {
            return vec![];
        };
        self.entities
            .iter()
            .filter_map(|(uid, v)| {
                let id = number(v, "type") as u32;
                (v["isDeleted"] != true
                    && v["isInBattle"] != true
                    && c.defs.get(&id).is_some_and(|d| d.group == "units"))
                .then(|| ArmyUnit {
                    uid: uid.clone(),
                    type_id: id,
                })
            })
            .collect()
    }
    /// The roster is reserved for the entire unfinished mission, even before deployment.
    pub fn unit_reserved_for_mission(&self, uid: &str) -> bool {
        self.mission.as_ref().is_some_and(|s| {
            s.battle.result.is_none() && s.battle.roster.iter().any(|r| r.uid == uid)
        })
    }
    pub fn unit_in_mission(&self, uid: &str) -> bool {
        self.mission.as_ref().is_some_and(|s| {
            s.battle.phase == "battle"
                && s.battle.result.is_none()
                && s.battle
                    .units
                    .iter()
                    .any(|e| e.profile.as_deref() == Some(uid) && e.hp > 0)
        })
    }
    fn mission_receipt(
        &mut self,
        now: i64,
        s: &Session,
        uid: &str,
        kind: EventKind,
        gains: BTreeMap<String, i64>,
    ) -> Result<(), String> {
        let id = number(
            self.entities.get(uid).ok_or("Missing mission troop")?,
            "type",
        ) as u32;
        self.building_receipt(now, uid, id, kind, gains, vec![])?;
        self.actions.last_mut().unwrap().source = Some(ProductionSource {
            uid: s.id.clone(),
            started: s.opened,
        });
        Ok(())
    }
    pub fn mission_apply(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.mission_apply_with_entropy(scene, command, wall, || {
            Err("PvP allocation requires an entropy provider".into())
        })
    }
    pub fn mission_apply_with_entropy(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        self.apply_mission(scene, command, wall, entropy, MissionMode::Full, |_| {})
    }

    /// Called by the server after it verifies the defence and locks its opponent.
    pub fn open_raid_revenge(
        &self,
        scene: &Scene,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        self.apply_mission(
            scene,
            &Command::Open(crate::online::RAID.into()),
            wall,
            entropy,
            MissionMode::Revenge,
            |_| {},
        )
    }

    pub fn apply_server_cancel_raid(
        &self,
        scene: &Scene,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.apply_server_mission(
            scene,
            &Command::CancelPlacement,
            wall,
            || Err("Unexpected placement entropy".into()),
            |_| {},
        )
    }

    pub(crate) fn apply_server_mission(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
        stage: impl FnMut(TurnStage),
    ) -> Result<(Self, String), String> {
        self.apply_mission(scene, command, wall, entropy, MissionMode::Online, stage)
    }

    pub(crate) fn apply_mission(
        &self,
        scene: &Scene,
        command: &Command,
        wall: i64,
        mut entropy: impl FnMut() -> Result<u32, String>,
        mode: MissionMode,
        mut stage: impl FnMut(TurnStage),
    ) -> Result<(Self, String), String> {
        // A compressed server checkpoint can take the fast path without a
        // full profile validation. Check the original rules before any turn.
        if let Some(arena) = self.mission.as_ref().and_then(|s| s.battle.pvp.as_ref()) {
            arena.tariff()?;
        }
        let c = scene
            .combat
            .as_ref()
            .ok_or(msg!(mission.this_pack_contains_no_native_missions; self.language_id()))?;
        #[cfg(not(target_os = "emscripten"))]
        let command = if c.lab_manual_defence && matches!(command, Command::Retreat) {
            &Command::Surrender
        } else {
            command
        };
        if matches!(command, Command::Return)
            && let Some(s) = self
                .mission
                .as_ref()
                .filter(|s| s.battle.tutorial.is_some())
        {
            use crate::battle::TutorialCommand as T;
            // BattleEndDialog's OK completes the battle part and returns
            // to SceneMain; ID9 is its base-quest focus, not a second
            // instruction to press the tactical return button.
            let dismissed = if s.battle.tutorial_id(c) == 8 {
                self.mission_apply(scene, &Command::Tutorial(T::DismissResult), wall)?
                    .0
            } else {
                self.clone()
            };
            return dismissed.mission_apply(scene, &Command::Tutorial(T::Leave), wall);
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Missing mission clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        match command {
            Command::RefillEnergy | Command::UseEnergyCan(_) => {
                self.check_mission_refill(scene, now)?;
                if let Command::UseEnergyCan(item) = command {
                    return self.consume_energy_can(scene, *item, now);
                }
                return self.buy_special(scene, crate::inventory::FULL_ENERGY, wall);
            }
            Command::Retreat => return self.retreat_from_mission(scene, c, wall, now),
            Command::Resume(name) => return self.resume_mission(scene, c, name, now),
            _ => {}
        }
        if self.mission_paused() {
            return Err(msg!(mission.resume_your_saved_battle_first; self.language_id()).into());
        }
        if let Command::Open(name) = command {
            stage(TurnStage::Prepared);
            let (next, message) = self.open_mission(scene, c, name, now, mode, entropy)?;
            stage(TurnStage::Applied);
            next.validate_mission_transition(scene, self, command, mode)?;
            stage(TurnStage::Validated);
            return Ok((next, message));
        }

        let mut session = self
            .mission
            .clone()
            .ok_or(msg!(mission.no_current_mission; self.language_id()))?;
        stage(TurnStage::Prepared);
        self.prepare_mission_command(c, command, &mut session)?;
        let id = c.missions[&session.battle.mission].mission_id;
        match command {
            Command::Suspend => return self.suspend_mission(scene, &session, id, now),
            Command::CancelPlacement => {
                return self.cancel_mission_placement(scene, &session, id, now, mode);
            }
            Command::Return => return self.return_from_mission(scene, &session, id, now),
            _ => {}
        }

        // All changes below belong to one candidate. Charge energy before
        // drawing reward entropy, then record loot, casualties and the result.
        let mut next = self.clone();
        if session.battle.pvp.is_none()
            && session.battle.result.is_none()
            && self.campaign_completed(id)
        {
            session.reward_eligible = false;
        }
        let rewards = self.mission_rewards(c, &session)?;
        let previous_energy = session.battle.energy;
        self.configure_campaign_reinforcements(scene, &mut session.battle);
        let label = self.execute_mission_command(
            scene,
            command,
            &mut session,
            &mut next,
            rewards.min_descent,
            now,
        )?;
        let cost = rewards
            .schedule
            .turn_cost(&session.battle, previous_energy)?;
        next.spend_energy(scene, now, cost)?;
        next.apply_movement_bonuses(scene, &session, now, rewards.schedule, &mut entropy)?;
        if session.battle.pvp.is_some() {
            self.apply_pvp_loot(scene, &mut next, &mut session, id, now, &mut entropy)?;
        } else if !rewards.no_bonuses {
            self.apply_campaign_loot(scene, &mut next, &session, &rewards, now, &mut entropy)?;
        }
        self.record_mission_turn(scene, &mut next, &session, command, now, &rewards)?;
        if matches!(
            command,
            Command::Tutorial(crate::battle::TutorialCommand::Leave)
        ) {
            for r in &session.battle.roster {
                if let Some(v) = next.entities.get_mut(&r.uid) {
                    v["isInBattle"] = false.into();
                }
            }
            next.building_receipt(
                now,
                &session.id,
                id,
                EventKind::MissionReturn,
                BTreeMap::new(),
                vec![],
            )?;
            next.mission = None;
        } else {
            next.mission = Some(session);
        }
        stage(TurnStage::Applied);
        next.validate_mission_transition(scene, self, command, mode)?;
        stage(TurnStage::Validated);
        Ok((next, label.into()))
    }

    fn check_mission_refill(&self, scene: &Scene, now: i64) -> Result<(), String> {
        let session = self
            .mission
            .as_ref()
            .ok_or(msg!(mission.no_active_battle; self.language_id()))?;
        if self.mission_paused()
            || session.battle.result.is_some()
            || session.battle.tutorial.is_some()
            || crate::story::current(scene, self).is_some()
        {
            return Err(msg!(mission.energy_refill_unavailable; self.language_id()).into());
        }
        if self.pvp_remaining(now) == Some(0) {
            return Err(msg!(mission.battle_time_expired; self.language_id()).into());
        }
        Ok(())
    }

    fn retreat_from_mission(
        &self,
        scene: &Scene,
        c: &crate::battle::Config,
        wall: i64,
        now: i64,
    ) -> Result<(Self, String), String> {
        if let Some(session) = self
            .mission
            .as_ref()
            .filter(|s| s.battle.mission == "pvptutorial_1")
        {
            if self.mission_paused()
                || session.battle.phase != "battle"
                || session.battle.result.is_some()
                || session.battle.pvp_message(c).is_some()
                || session.battle.pvp_score().is_some_and(|s| s.stars > 0)
            {
                return Err(msg!(mission.cannot_retreat_now; self.language_id()).into());
            }
            // Original0x64b91 differs from a timed/dead-army defeat:
            // finishTutorialPVP:NO, ActiveLost+1, no honor reduction,
            // delete battle and return directly, preserving stolen resources.
            let mut returned = self.clone();
            for u in session
                .battle
                .units
                .iter()
                .filter(|u| u.profile.is_some() && u.hp > 0)
            {
                let uid = u.profile.as_ref().unwrap();
                let entity = returned
                    .entities
                    .get_mut(uid)
                    .ok_or("Missing retreating troop archive")?;
                entity["isDeleted"] = true.into();
                entity["isInBattle"] = false.into();
                if returned.selected.as_ref() == Some(uid) {
                    returned.selected = None;
                }
                returned.mission_receipt(
                    now,
                    session,
                    uid,
                    EventKind::MissionCasualty,
                    BTreeMap::new(),
                )?;
            }
            let p = returned.systems.as_mut().ok_or("Missing PvP profile")?;
            p.set(
                "pvpActiveLost".into(),
                p.integer("pvpActiveLost")
                    .checked_add(1)
                    .ok_or("PvP statistics overflow")?,
            );
            p.set("TutorialPVPComplete".into(), 0);
            returned.building_receipt(
                now,
                &session.id,
                5990,
                EventKind::PvpRetreat,
                BTreeMap::new(),
                vec![],
            )?;
            for unit in &session.battle.units {
                if unit.hp <= 0
                    && let Some(uid) = &unit.profile
                {
                    returned.offer_unit_recovery(scene, uid, now);
                }
            }
            returned.mission = None;
            returned.validate(scene)?;
            return Ok((
                returned,
                msg!(mission.retreat_complete_deployed_squads_lost; self.language_id()).into(),
            ));
        }
        // Original confirmation callback0x64b91: deadAllSoldiers,
        // removeDeadSoldiersFromUser,deleteBattleState,returnToMainScreen.
        // Both receipts are published in one Profile commit; no invented
        // BattleEndDialog is inserted into this separate retreat branch.
        let (defeated, _) = self.mission_apply(scene, &Command::Surrender, wall)?;
        let (returned, _) = defeated.mission_apply(scene, &Command::Return, wall)?;
        Ok((
            returned,
            msg!(mission.retreat_complete_deployed_squads_lost; self.language_id()).into(),
        ))
    }

    fn resume_mission(
        &self,
        scene: &Scene,
        c: &crate::battle::Config,
        name: &str,
        now: i64,
    ) -> Result<(Self, String), String> {
        let session = self
            .mission
            .as_ref()
            .ok_or(msg!(mission.no_saved_battle; self.language_id()))?;
        if !self.mission_paused() || session.battle.mission != name {
            return Err(msg!(mission.cannot_resume_battle_now; self.language_id()).into());
        }
        let mut next = self.clone();
        next.systems
            .as_mut()
            .ok_or(msg!(mission.missing_game_profile; self.language_id()))?
            .set("__native_mission_paused".into(), 0);
        next.building_receipt(
            now,
            &session.id,
            c.missions[name].mission_id,
            EventKind::MissionResume,
            BTreeMap::new(),
            vec![],
        )?;
        next.validate(scene)?;
        Ok((
            next,
            msg!(mission.battle_resumed; self.language_id()).into(),
        ))
    }

    fn open_mission(
        &self,
        scene: &Scene,
        c: &crate::battle::Config,
        name: &str,
        now: i64,
        mode: MissionMode,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        self.check_mission_access(scene, name, mode == MissionMode::Revenge)?;
        if self.mission.is_some() {
            return Err(msg!(mission.finish_your_current_mission_first; self.language_id()).into());
        }
        let m = c
            .missions
            .get(name)
            .ok_or(msg!(mission.unknown_mission; self.language_id()))?;
        if name == "tutorial_mission"
            && self.systems.as_ref().is_some_and(|p| {
                p.flag("TutorialComplete") || p.flag("tutorialCompleted") || p.flag("Mission-5000")
            })
        {
            return Err(msg!(mission.tutorial_already_complete; self.language_id()).into());
        }
        let roster = if name == "tutorial_mission" {
            // The original fresh archive already reserves two of its four starter
            // infantry for its tutorial. Reuse those identities, never mint
            // replacement troops or silently clear unrelated reservations.
            self.entities
                .iter()
                .filter(|(_, v)| number(v, "type") == 2001 && v["isDeleted"] != true)
                .map(|(uid, _)| ArmyUnit {
                    uid: uid.clone(),
                    type_id: 2001,
                })
                .collect::<Vec<_>>()
        } else {
            self.mission_roster(scene)
        };
        if roster.is_empty() {
            return Err(crate::interface::lang(
                scene,
                "#nothing_soldiers",
                msg!(mission.empty_army, ru),
            )
            .into());
        }
        if roster.len() < m.min_descent {
            return Err(format_msg!(
                mission.squads_required,
                self.language_id(),
                m.min_descent
            ));
        }
        let mut battle = Battle::new(c, name, roster)?;
        self.configure_campaign_reinforcements(scene, &mut battle);
        let mut initial_entropy = vec![];
        if battle.pvp.is_some() {
            battle.initialize_pvp(c, || {
                let w = entropy()?;
                initial_entropy.push(w);
                Ok(w)
            })?;
        }
        if m.opponent.is_none()
            && let Some(p) = &mut battle.pvp
        {
            p.finish_hint_acknowledged = self
                .systems
                .as_ref()
                .and_then(|s| s.preferences.get("FirstPVPStar"))
                .is_some_and(|v| !v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(1) != 0));
        }
        // BeginPlaceUnits runs campaign rules, including enemy orders. It
        // must fire even when the server has discarded the dialogue artwork.
        // Existing sessions keep their saved continuation on resume.
        battle.enable_story(c)?;
        let mut next = self.clone();
        if m.opponent.is_some() && mode != MissionMode::Revenge {
            let price = crate::pvp::match_price(self.resources["level"])?;
            crate::production::adjust(&mut next.resources, "playMoney", -price)?;
        }
        let revision = self.revision.checked_add(1).ok_or("Revision overflow")?;
        let id = format!("mission-{}-{revision}", m.mission_id);
        let session = Session {
            upgrade_classes: Some(3),
            camera_serial: 0,
            camera: c.views.get(name).map_or([66., 646., 0.5], |v| v.camera),
            id: id.clone(),
            opened: now,
            reward_eligible: !self.campaign_completed(m.mission_id),
            battle,
        };
        next.building_receipt(
            now,
            &id,
            m.mission_id,
            EventKind::MissionOpen,
            BTreeMap::new(),
            initial_entropy,
        )?;
        next.mission = Some(session);
        Ok((
            next,
            format_msg!(
                mission.place_troops_in_the_deployment_zone,
                self.language_id(),
                m.title
            ),
        ))
    }

    fn prepare_mission_command(
        &self,
        c: &crate::battle::Config,
        command: &Command,
        session: &mut Session,
    ) -> Result<(), String> {
        if (session.battle.pvp_intro_active(c)
            || session
                .battle
                .pvp
                .as_ref()
                .is_some_and(|p| !p.messages.is_empty()))
            && !matches!(command, Command::PvpDialogue | Command::PvpTimeout)
        {
            return Err(msg!(mission.finish_the_briefing_first; self.language_id()).into());
        }
        if session.battle.tutorial.is_some()
            && matches!(
                command,
                Command::Suspend
                    | Command::Surrender
                    | Command::Retreat
                    | Command::CancelPlacement
                    | Command::Unplace(_)
            )
        {
            return Err(msg!(mission.finish_the_tutorial_first; self.language_id()).into());
        }
        session.battle.visuals.clear();
        if session
            .battle
            .story
            .as_ref()
            .is_some_and(|s| s.message.is_some())
            && !matches!(command, Command::AdvanceDialogue)
        {
            return Err(msg!(mission.finish_the_conversation_first; self.language_id()).into());
        }
        Ok(())
    }

    fn suspend_mission(
        &self,
        scene: &Scene,
        session: &Session,
        id: u32,
        now: i64,
    ) -> Result<(Self, String), String> {
        if session.battle.phase != "battle" || session.battle.result.is_some() {
            return Err(msg!(mission.no_active_battle_to_leave; self.language_id()).into());
        }
        let mut next = self.clone();
        next.systems
            .as_mut()
            .ok_or(msg!(mission.missing_game_profile; self.language_id()))?
            .set("__native_mission_paused".into(), 1);
        next.building_receipt(
            now,
            &session.id,
            id,
            EventKind::MissionPause,
            BTreeMap::new(),
            vec![],
        )?;
        next.mission.as_mut().unwrap().battle.visuals.clear();
        next.show_legacy_wounds(
            scene,
            now,
            session
                .battle
                .units
                .iter()
                .filter(|u| u.hp <= 0)
                .filter_map(|u| u.profile.clone()),
        );
        next.validate(scene)?;
        Ok((
            next,
            msg!(mission.battle_saved_squads_remain_deployed; self.language_id()).into(),
        ))
    }

    fn cancel_mission_placement(
        &self,
        scene: &Scene,
        session: &Session,
        id: u32,
        now: i64,
        mode: MissionMode,
    ) -> Result<(Self, String), String> {
        if session.battle.phase != "placement" {
            return Err(msg!(mission.save_hint; self.language_id()).into());
        }
        let mut next = self.clone();
        next.building_receipt(
            now,
            &session.id,
            id,
            EventKind::MissionCancel,
            BTreeMap::new(),
            vec![],
        )?;
        next.mission = None;
        if mode == MissionMode::Online && session.battle.mission == crate::online::RAID {
            next.validate_header(scene)?;
        } else {
            next.validate(scene)?;
        }
        Ok((
            next,
            msg!(mission.deployment_cancelled_army_unchanged; self.language_id()).into(),
        ))
    }

    fn return_from_mission(
        &self,
        scene: &Scene,
        session: &Session,
        id: u32,
        now: i64,
    ) -> Result<(Self, String), String> {
        if session.battle.result.is_none() {
            return Err(msg!(mission.mission_still_in_progress; self.language_id()).into());
        }
        let mut next = self.clone();
        next.building_receipt(
            now,
            &session.id,
            id,
            EventKind::MissionReturn,
            BTreeMap::new(),
            vec![],
        )?;
        next.mission = None;
        next.validate(scene)?;
        Ok((
            next,
            msg!(mission.returning_to_base; self.language_id()).into(),
        ))
    }

    fn execute_mission_command(
        &self,
        scene: &Scene,
        command: &Command,
        session: &mut Session,
        next: &mut Self,
        min_descent: usize,
        now: i64,
    ) -> Result<&'static str, String> {
        let c = scene.combat.as_deref().ok_or("Missing combat rules")?;
        let (accepted, label) = match command {
            #[cfg(not(target_os = "emscripten"))]
            Command::Move(..)
            | Command::Attack(..)
            | Command::AttackFrom(..)
            | Command::AttackAll(..)
            | Command::Skip
                if c.lab_manual_defence || c.bounded_puzzle() =>
            {
                (
                    session.battle.puzzle_round(c, command)?,
                    msg!(mission.puzzle_turn_complete; self.language_id()),
                )
            }
            Command::PvpDialogue => {
                let accepted = session.battle.advance_pvp(c)?;
                if session
                    .battle
                    .pvp
                    .as_ref()
                    .is_some_and(|p| p.finish_hint_acknowledged)
                {
                    next.systems.as_mut().unwrap().set("FirstPVPStar".into(), 0);
                }
                (accepted, msg!(mission.briefing_resumed; self.language_id()))
            }
            Command::PvpTimeout => {
                if session.battle.pvp.is_none()
                    || session.battle.result.is_some()
                    || self.pvp_remaining(now) != Some(0)
                {
                    return Err("PvP timer has not expired".into());
                }
                let win = session.battle.pvp_score().is_some_and(|s| s.stars > 0);
                if !win {
                    for u in &mut session.battle.units {
                        if u.own && u.hp > 0 {
                            u.hp = 0;
                            u.own = false;
                        }
                    }
                }
                session.battle.pvp.as_mut().unwrap().messages.clear();
                session.battle.pvp.as_mut().unwrap().intro = c.pvp.as_ref().unwrap().steps.len();
                session.battle.result = Some(if win { "win" } else { "lose" }.into());
                (true, msg!(mission.battle_time_expired; self.language_id()))
            }
            Command::FinishPvp => (
                session.battle.finish_pvp()?,
                msg!(mission.battle_complete; self.language_id()),
            ),
            Command::Tutorial(action) => (
                session.battle.tutorial_apply(c, action)?,
                msg!(mission.tutorial_resumed; self.language_id()),
            ),
            Command::AdvanceDialogue => {
                let message = session
                    .battle
                    .story
                    .as_ref()
                    .and_then(|s| s.message.as_ref())
                    .ok_or(msg!(mission.missing_dialogue; self.language_id()))?;
                let count = crate::story::message_keys(scene, message).len();
                session.battle.advance_story(c, count)?;
                (true, msg!(mission.conversation_resumed; self.language_id()))
            }
            Command::Place(..) | Command::Unplace(_) | Command::Reposition(..) => {
                let edit = Deployment::from_command(command).expect("deployment command");
                let definition = if let Deployment::Place(_, kind) = edit {
                    self.mission_player_definition(scene, kind)
                } else {
                    None
                };
                edit.apply(&mut session.battle, c, definition.as_ref(), self)?
            }
            Command::Start => {
                self.start_mission(scene, c, session, next, min_descent, now)?;
                (true, msg!(mission.battle_started; self.language_id()))
            }
            Command::Move(uid, p) => {
                let i = session
                    .battle
                    .index(uid)
                    .ok_or(msg!(unit_recovery.unit_not_found, ru))?;
                (
                    session.battle.player_move(c, i, *p)?,
                    msg!(mission.squad_moved; self.language_id()),
                )
            }
            Command::Attack(uid, target) => {
                let i = session
                    .battle
                    .index(uid)
                    .ok_or(msg!(unit_recovery.unit_not_found, ru))?;
                let t = session
                    .battle
                    .index(target)
                    .ok_or(msg!(mission.target_not_found; self.language_id()))?;
                (
                    session.battle.player_attack(c, i, t)?,
                    msg!(mission.attack_complete; self.language_id()),
                )
            }
            Command::AttackAll(target) => {
                let t = session
                    .battle
                    .index(target)
                    .ok_or(msg!(mission.target_not_found; self.language_id()))?;
                (
                    session.battle.player_attack_all(c, t)?,
                    msg!(mission.attack_complete; self.language_id()),
                )
            }
            Command::AttackFrom(uid, target, p) => {
                let i = session
                    .battle
                    .index(uid)
                    .ok_or(msg!(unit_recovery.unit_not_found, ru))?;
                let t = session
                    .battle
                    .index(target)
                    .ok_or(msg!(mission.target_not_found; self.language_id()))?;
                (
                    session.battle.player_attack_at(c, i, t, *p)?,
                    msg!(mission.attack_complete; self.language_id()),
                )
            }
            Command::Skip => (
                session.battle.skip(c)?,
                msg!(mission.turn_skipped; self.language_id()),
            ),
            #[cfg(not(target_os = "emscripten"))]
            Command::Surrender if c.lab_manual_defence => {
                if session.battle.phase != "battle" || session.battle.result.is_some() {
                    return Err(msg!(mission.no_active_battle; self.language_id()).into());
                }
                session.battle.result = Some("win".into());
                (true, msg!(mission.garrison_surrendered; self.language_id()))
            }
            Command::Surrender => (
                session.battle.surrender()?,
                msg!(mission.mission_failed_deployed_squads_lost; self.language_id()),
            ),
            _ => return Err(msg!(mission.invalid_mission_command; self.language_id()).into()),
        };
        if !accepted {
            return Err(msg!(mission.invalid_action; self.language_id()).into());
        }
        if session.battle.result.is_some() {
            session.battle.maneuver = None;
            session.battle.maneuver_queue.clear();
        }
        Ok(label)
    }

    fn start_mission(
        &self,
        scene: &Scene,
        c: &crate::battle::Config,
        session: &mut Session,
        next: &mut Self,
        min_descent: usize,
        now: i64,
    ) -> Result<(), String> {
        let id = c.missions[&session.battle.mission].mission_id;
        if session
            .battle
            .units
            .iter()
            .filter(|e| e.profile.is_some())
            .count()
            < min_descent
        {
            return Err(msg!(mission.not_enough_squads_to_deploy; self.language_id()).into());
        }
        session.battle.start(c)?;
        if session.battle.mission == "pvptutorial_1"
            && let Some(p) = &mut session.battle.pvp
        {
            p.messages.push_back(crate::pvp::DESTRUCTION_HINT.into());
        }
        for u in session.battle.units.iter().filter(|u| u.profile.is_some()) {
            let uid = u.profile.as_ref().unwrap();
            let v = next
                .entities
                .get_mut(uid)
                .ok_or("Missing deployed profile unit")?;
            if v["isDeleted"] == true
                || v["isInBattle"] == true && session.battle.tutorial.is_none()
                || number(v, "type") as u32 != u.id
            {
                return Err(msg!(mission.squad_no_longer_available; self.language_id()).into());
            }
            v["isInBattle"] = true.into();
            next.mission_receipt(now, session, uid, EventKind::MissionDeploy, BTreeMap::new())?;
        }
        let p = next.systems.as_mut().unwrap();
        if session.battle.mission == crate::online::RAID
            && c.missions[&session.battle.mission]
                .opponent
                .as_ref()
                .is_none_or(|o| o.recovery.is_none())
            && p.integer("truceUntil") > 0
        {
            p.set("truceUntil".into(), 0);
        }
        if session.battle.pvp.is_none() {
            p.set(format!("MissionStarted-{id}"), 1);
        }
        if let Some(progression) = scene
            .progression
            .as_ref()
            .filter(|_| session.battle.pvp.is_none())
        {
            p.event(progression, next.resources["level"], 8, id)?;
        }
        Ok(())
    }

    fn apply_movement_bonuses(
        &mut self,
        scene: &Scene,
        session: &Session,
        now: i64,
        schedule: &Schedule,
        entropy: &mut impl FnMut() -> Result<u32, String>,
    ) -> Result<(), String> {
        // Roll once per completed friendly move. The default one-in-four
        // condition picks exactly the same words as the original low-bit mask.
        for event in &session.battle.visuals {
            let crate::battle::VisualEvent::Move { uid, .. } = event else {
                continue;
            };
            let u =
                &session.battle.units[session.battle.index(uid).ok_or("Missing moving unit")?];
            if u.enemy || u.kind != "unit" || self.at_top_experience(scene) {
                continue;
            }
            let word = entropy()?;
            if !word.is_multiple_of(schedule.movement_xp_one_in) {
                continue;
            }
            let amount = schedule.movement_xp_amount;
            crate::production::adjust(&mut self.resources, "exp", amount)?;
            self.building_receipt(
                now,
                uid,
                u.id,
                EventKind::MissionMoveBonus,
                BTreeMap::from([("exp".into(), amount)]),
                vec![],
            )?;
            self.actions.last_mut().unwrap().source = Some(ProductionSource {
                uid: session.id.clone(),
                started: session.opened,
            });
        }
        Ok(())
    }

    fn apply_campaign_loot(
        &self,
        scene: &Scene,
        next: &mut Self,
        session: &Session,
        rewards: &Rewards<'_>,
        now: i64,
        entropy: &mut impl FnMut() -> Result<u32, String>,
    ) -> Result<(), String> {
        let mut health: BTreeMap<_, _> = self
            .mission
            .as_ref()
            .unwrap()
            .battle
            .units
            .iter()
            .map(|u| (u.uid.as_str(), u.hp))
            .collect();
        for event in &session.battle.visuals {
            let crate::battle::VisualEvent::Attack { target, damage, .. } = event else {
                continue;
            };
            let u = &session.battle.units[session
                .battle
                .index(target)
                .ok_or("Missing mission loot target")?];
            let hp = health.entry(target.as_str()).or_insert(u.hp + damage);
            let was_alive = *hp > 0;
            *hp -= damage;
            if !matches!(u.kind.as_str(), "building" | "decor") || !was_alive || *hp > 0 {
                continue;
            }
            let mut loot = BTreeMap::new();
            let mut words = vec![];
            let drops = rewards
                .drops
                .get(&u.id)
                .map(Vec::as_slice)
                .unwrap_or_default();
            for drop in drops {
                let word = entropy()?;
                words.push(word);
                if !rewards.schedule.awarded(drop, word, true) {
                    continue;
                }
                next.battle_award(
                    &crate::systems::Award {
                        kind: drop.kind.clone(),
                        count: drop.count.to_string(),
                        item_id: drop.item_id,
                    },
                    scene,
                    now,
                    &mut loot,
                )?;
            }
            if !loot.is_empty() || !words.is_empty() {
                next.building_receipt(
                    now,
                    target,
                    u.id,
                    if drops.iter().any(|drop| rewards.schedule.boosted(drop)) {
                        EventKind::MissionDestroyBonusV2
                    } else {
                        EventKind::MissionDestroyBonus
                    },
                    loot,
                    words,
                )?;
                next.actions.last_mut().unwrap().source = Some(ProductionSource {
                    uid: session.id.clone(),
                    started: session.opened,
                });
            }
        }
        Ok(())
    }

    fn apply_pvp_loot(
        &self,
        scene: &Scene,
        next: &mut Self,
        session: &mut Session,
        id: u32,
        now: i64,
        entropy: &mut impl FnMut() -> Result<u32, String>,
    ) -> Result<(), String> {
        let c = scene.combat.as_deref().ok_or("Missing combat rules")?;
        let pvp = session
            .battle
            .pvp
            .as_mut()
            .ok_or("Missing PvP allocation")?;
        let old = self
            .mission
            .as_ref()
            .and_then(|s| s.battle.pvp.as_ref())
            .ok_or("Missing original PvP allocation")?;
        let before = old.stolen();
        // Uncollected overflow stays with the defender. Adjust the arena
        // itself so wallet receipts, reward UI and server settlement agree.
        for (r, resource) in crate::pvp::RESOURCES.iter().enumerate().skip(1) {
            let mut free = next.battle_resource_gain(scene, resource, i64::MAX)?;
            for (loot, previous) in pvp.loot.iter_mut().zip(&old.loot) {
                if loot.uid != previous.uid || loot.stolen[r] < previous.stolen[r] {
                    return Err("PvP loot identity moved backwards".into());
                }
                let gained = loot.stolen[r] - previous.stolen[r];
                let accepted = i64::from(gained).min(free) as i32;
                let overflow = gained - accepted;
                loot.stolen[r] -= overflow;
                loot.contents[r] += overflow;
                free -= i64::from(accepted);
            }
        }
        let after = pvp.stolen();
        let mut loot_gains = BTreeMap::new();
        for r in 0..3 {
            let count = (after[r] - before[r]) as i64;
            if count < 0 {
                return Err("PvP loot moved backwards".into());
            }
            if count > 0 {
                crate::production::adjust(&mut next.resources, crate::pvp::RESOURCES[r], count)?;
                loot_gains.insert(crate::pvp::RESOURCES[r].into(), count);
            }
        }
        // Consume the accepted gains in hit order for presentation. The
        // aggregate receipt and per-building settlement keep their existing shape.
        let mut accepted: [i32; 3] = std::array::from_fn(|r| after[r] - before[r]);
        for event in &mut session.battle.visuals {
            if let crate::battle::VisualEvent::Attack { loot, .. } = event {
                for (count, remaining) in loot.iter_mut().zip(&mut accepted) {
                    *count = (*count).min(*remaining);
                    *remaining -= *count;
                }
            }
        }
        let mut health: BTreeMap<_, _> = self
            .mission
            .as_ref()
            .unwrap()
            .battle
            .units
            .iter()
            .map(|u| (u.uid.as_str(), u.hp))
            .collect();
        for event in &session.battle.visuals {
            let crate::battle::VisualEvent::Attack { target, damage, .. } = event else {
                continue;
            };
            let u = &session.battle.units[session
                .battle
                .index(target)
                .ok_or("Missing PvP loot target")?];
            let hp = health.entry(target).or_insert(u.hp + damage);
            let was_alive = *hp > 0;
            *hp -= damage;
            if u.kind != "building" || !was_alive || *hp > 0 {
                continue;
            }
            if !matches!(u.id, 3001 | 3002 | 3010 | 3011) {
                next.systems
                    .as_mut()
                    .ok_or("Missing achievement state")?
                    .achievement("destroy_buildings", 1, false);
            }
            let mut bonus_gains = BTreeMap::new();
            let mut bonus_words = vec![];
            for drop in c
                .pvp
                .as_ref()
                .and_then(|p| p.destroy.get(&u.id))
                .into_iter()
                .flatten()
            {
                let word = entropy()?;
                bonus_words.push(word);
                if !drop.awarded(word, true) {
                    continue;
                }
                let award = crate::systems::Award {
                    kind: drop.kind.clone(),
                    count: drop.count.to_string(),
                    item_id: drop.item_id,
                };
                next.battle_award(&award, scene, now, &mut bonus_gains)?;
            }
            if !bonus_words.is_empty() {
                next.building_receipt(
                    now,
                    &session.id,
                    id,
                    EventKind::PvpLoot,
                    bonus_gains,
                    bonus_words,
                )?;
                next.actions.last_mut().unwrap().source = Some(ProductionSource {
                    uid: target.clone(),
                    started: session.opened,
                });
            }
        }
        if let Some(&gold) = loot_gains.get("playMoney") {
            next.systems
                .as_mut()
                .ok_or("Missing achievement state")?
                .achievement("steal_playmoney", gold, false);
        }
        if !loot_gains.is_empty() {
            if let Some(config) = &scene.progression {
                for r in crate::pvp::RESOURCES {
                    if let Some(&count) = loot_gains.get(r) {
                        next.systems
                            .as_mut()
                            .unwrap()
                            .pvp_resource(config, r, count)?;
                    }
                }
            }
            next.building_receipt(now, &session.id, id, EventKind::PvpLoot, loot_gains, vec![])?;
        }
        Ok(())
    }

    fn record_mission_casualties(
        &mut self,
        scene: &Scene,
        session: &Session,
        now: i64,
    ) -> Result<(), String> {
        for u in session.battle.units.iter().filter(|u| u.profile.is_some()) {
            let uid = u.profile.as_ref().unwrap();
            let v = self
                .entities
                .get(uid)
                .ok_or("Missing mission profile unit")?;
            if u.hp <= 0
                && v["isDeleted"] != true
                && !self
                    .actions
                    .for_uid_kind(uid, "mission_casualty")
                    .any(|a| a.source.as_ref().is_some_and(|s| s.uid == session.id))
            {
                let v = self.entities.get_mut(uid).expect("checked profile unit");
                v["isDeleted"] = true.into();
                v["isInBattle"] = false.into();
                if self.selected.as_ref() == Some(uid) {
                    self.selected = None;
                }
                self.mission_receipt(
                    now,
                    session,
                    uid,
                    EventKind::MissionCasualty,
                    BTreeMap::new(),
                )?;
                self.offer_unit_recovery(scene, uid, now);
            }
            if session.battle.result.is_some() {
                self.entities.get_mut(uid).unwrap()["isInBattle"] = false.into();
            }
        }
        Ok(())
    }

    fn record_mission_turn(
        &self,
        scene: &Scene,
        next: &mut Self,
        session: &Session,
        command: &Command,
        now: i64,
        rewards: &Rewards<'_>,
    ) -> Result<(), String> {
        let c = scene.combat.as_deref().ok_or("Missing combat rules")?;
        let previous = &self
            .mission
            .as_ref()
            .ok_or("Missing active mission")?
            .battle;
        let id = c.missions[&previous.mission].mission_id;
        let mut gains = BTreeMap::new();
        next.update_level(scene, now, &mut gains)?;
        next.record_mission_casualties(scene, session, now)?;
        if previous.result.is_none() && session.battle.result.is_some() {
            let tutorial_surrender = session.battle.mission == "pvptutorial_1"
                && session.battle.result.as_deref() == Some("lose")
                && matches!(command, Command::Surrender);
            if session.battle.pvp.is_some() {
                let win = session.battle.result.as_deref() == Some("win");
                let p = next.systems.as_mut().ok_or("Missing PvP profile")?;
                let key = if win {
                    "pvpActiveWins"
                } else {
                    "pvpActiveLost"
                };
                p.set(
                    key.into(),
                    p.integer(key)
                        .checked_add(1)
                        .ok_or("PvP statistics overflow")?,
                );
                if !tutorial_surrender {
                    let honor = session
                        .battle
                        .pvp_honor_reward(c)
                        .ok_or("Missing PvP honor")?;
                    p.set(
                        "honor".into(),
                        p.integer("honor")
                            .checked_add(honor)
                            .ok_or("PvP honor overflow")?
                            .max(0),
                    );
                    p.achievement("achieve_combat_points", honor, false);
                }
                if c.missions[&session.battle.mission].opponent.is_none() {
                    p.set("TutorialPVPComplete".into(), i64::from(!tutorial_surrender));
                }
            } else if session.battle.result.as_deref() == Some("win") {
                // Completed maps are an explicit native replay with no repeat
                // first-completion rewards; never turn imported completion into cash.
                if session.reward_eligible && !self.campaign_completed(id) {
                    for award in rewards.awards {
                        next.battle_award(award, scene, now, &mut gains)?;
                    }
                    next.update_level(scene, now, &mut gains)?;
                    let p = next.systems.as_mut().unwrap();
                    p.set(format!("Mission-{id}"), 1);
                    if let Some(config) = &scene.progression {
                        p.event(config, next.resources["level"], 9, id)?;
                    }
                    let total = p
                        .preferences
                        .iter()
                        .filter(|(k, _)| k.starts_with("Mission-") && p.flag(k))
                        .count() as i64;
                    p.achievement("complete_missions", total, true);
                }
            }
            let kind = if tutorial_surrender {
                EventKind::PvpRetreat
            } else if session.battle.result.as_deref() == Some("win") {
                EventKind::MissionWin
            } else {
                EventKind::MissionDefeat
            };
            next.building_receipt(now, &session.id, id, kind, gains, vec![])?;
            next.show_legacy_wounds(
                scene,
                now,
                session
                    .battle
                    .units
                    .iter()
                    .filter(|u| u.hp <= 0)
                    .filter_map(|u| u.profile.clone()),
            );
        } else {
            next.building_receipt(
                now,
                &session.id,
                id,
                EventKind::MissionAction,
                gains,
                vec![],
            )?;
        }
        Ok(())
    }

    fn validate_mission_transition(
        &self,
        scene: &Scene,
        before: &Self,
        command: &Command,
        mode: MissionMode,
    ) -> Result<(), String> {
        let Some(session) = self
            .mission
            .as_ref()
            .filter(|s| mode == MissionMode::Online && s.battle.result.is_none())
        else {
            return self.validate(scene);
        };
        match command {
            Command::Open(_)
            | Command::AdvanceDialogue
            | Command::PvpDialogue
            | Command::Tutorial(crate::battle::TutorialCommand::Okay)
            | Command::Start => {
                // Server-owned input only. Scripts can award loot, kill units or end
                // the battle even during a conversation. Audit the whole profile if
                // anything beyond setup was recorded, including edits to old receipts.
                let start = before.actions.len();
                if self.actions.common_prefix(&before.actions) != start
                    || !self.actions.since(start).all(|a| {
                        matches!(
                            a.kind.as_str(),
                            "mission_open" | "mission_deploy" | "mission_action"
                        ) && a.gains.is_empty()
                    })
                {
                    return self.validate(scene);
                }
                if matches!(command, Command::Start) {
                    // The placement draft has no reservations. Start must create one
                    // matching receipt for each troop and cannot reuse a previous one.
                    let mut troops = session
                        .battle
                        .units
                        .iter()
                        .filter_map(|u| Some((u.profile.as_deref()?, u.id)))
                        .collect::<BTreeMap<_, _>>();
                    for a in self
                        .actions
                        .for_source(&session.id)
                        .filter(|a| a.kind == "mission_deploy")
                    {
                        if a.sequence <= before.revision
                            || a.source
                                .as_ref()
                                .is_none_or(|s| s.started != session.opened)
                            || !(2000..3000).contains(&a.recipe)
                            || troops.remove(a.uid.as_str()) != Some(a.recipe)
                        {
                            return Err("Invalid native mission reservation receipt".into());
                        }
                    }
                    if !troops.is_empty() {
                        return Err("Missing mission reservation receipt".into());
                    }
                }
                self.validate_reserved_units(scene)?;
            }
            Command::Place(..)
            | Command::Unplace(_)
            | Command::Reposition(..)
            | Command::Move(..)
            | Command::Attack(..)
            | Command::AttackFrom(..)
            | Command::AttackAll(..)
            | Command::Skip => {}
            _ => return self.validate(scene),
        }
        self.validate_header(scene)?;
        self.validate_active_mission(scene)
    }

    fn validate_active_mission(&self, scene: &Scene) -> Result<(), String> {
        if self.mission_paused()
            && self
                .mission
                .as_ref()
                .is_none_or(|s| s.battle.phase != "battle" || s.battle.result.is_some())
        {
            return Err("Invalid paused mission state".into());
        }
        if let Some(session) = &self.mission {
            let paused_receipt = self
                .actions
                .for_uid(&(session.id))
                .rev()
                .find(|a| {
                    a.uid == session.id
                        && ["mission_pause", "mission_resume"].contains(&a.kind.as_str())
                })
                .is_some_and(|a| a.kind == "mission_pause");
            if paused_receipt != self.mission_paused() {
                return Err("Mission visibility differs from its receipt".into());
            }
        }
        if let Some(s) = &self.mission {
            let c = scene
                .combat
                .as_ref()
                .ok_or("Saved mission needs a combat package")?;
            let (opened, _) = self.mission_opening(c, s)?;
            s.battle.validate_with_gifts(
                c,
                &self.mission_player_definitions(scene),
                |id, uid| self.mission_gift_bonus(id, uid),
            )?;
            if let Some(pvp) = &s.battle.pvp {
                if opened.entropy != pvp.entropy {
                    return Err("PvP allocation entropy differs from opening receipt".into());
                }
                let mut received = [0i64; 3];
                for a in self.actions.for_uid_kind(&s.id, "pvp_loot") {
                    if a.recipe != c.missions[&s.battle.mission].mission_id
                        || a.at < s.opened
                        || a.entropy.len() > 64
                        || !a.quest_events_pending.is_empty()
                    {
                        return Err("Invalid PvP loot provenance".into());
                    }
                    for (r, key) in crate::pvp::RESOURCES.iter().enumerate() {
                        received[r] = received[r]
                            .checked_add(*a.gains.get(*key).unwrap_or(&0))
                            .ok_or("PvP loot receipt overflow")?;
                    }
                }
                if received != pvp.stolen().map(i64::from) {
                    return Err("PvP loot and committed wallet receipts diverge".into());
                }
            }
            if let Some(m) = s.battle.story.as_ref().and_then(|s| s.message.as_ref())
                && m.phrase >= crate::story::message_keys(scene, m).len()
            {
                return Err("Saved dialogue phrase is outside its source sequence".into());
            }
            if !s.camera.iter().all(|v| v.is_finite())
                || !(0.12..=2.).contains(&s.camera[2])
                || s.camera_serial > s.battle.camera_request.as_ref().map_or(0, |r| r.serial)
            {
                return Err("Invalid mission camera".into());
            }
            for u in s.battle.units.iter().filter(|u| u.profile.is_some()) {
                let uid = u.profile.as_ref().unwrap();
                let v = self
                    .entities
                    .get(uid)
                    .ok_or("Missing mission unit archive")?;
                if number(v, "type") as u32 != u.id
                    || v["isDeleted"] == true && u.hp > 0
                    || self.unit_in_mission(uid) != (v["isInBattle"] == true)
                        && !(s.battle.tutorial.is_some()
                            && s.battle.phase == "placement"
                            && scene
                                .entities
                                .iter()
                                .any(|e| e.uid == *uid && e.archived["isInBattle"] == true))
                {
                    return Err("Mission/profile unit status diverges".into());
                }
            }
        }
        Ok(())
    }

    fn validate_reserved_units(&self, scene: &Scene) -> Result<(), String> {
        for (uid, v) in &self.entities {
            if v["isInBattle"] == true && !self.unit_in_mission(uid) {
                let imported = scene
                    .entities
                    .iter()
                    .any(|e| e.uid == *uid && e.archived["isInBattle"] == true);
                if !imported {
                    return Err("Orphaned mission reservation".into());
                }
            }
        }
        Ok(())
    }

    pub fn validate_mission(&self, scene: &Scene) -> Result<(), String> {
        let mut opened = BTreeMap::<_, Vec<_>>::new();
        let mut completed = std::collections::HashMap::<_, u64>::new();
        let mut destruction_bonuses = Vec::new();
        let mut movement_bonuses = Vec::new();
        for action in &self.actions {
            match action.kind.as_str() {
                "mission_open" => {
                    opened
                        .entry((action.uid.as_str(), action.at))
                        .or_default()
                        .push(action);
                }
                "mission_destroy_bonus" | "mission_destroy_bonus_v2" => {
                    destruction_bonuses.push(action);
                }
                "mission_move_bonus" => movement_bonuses.push(action),
                _ => {}
            }
        }
        // Only bonus receipts need a later completion at the same timestamp.
        // Other turns need no entry, even on profiles with years of raid history.
        for bonus in destruction_bonuses.iter().chain(&movement_bonuses) {
            if let Some(source) = &bonus.source {
                completed.insert((source.uid.as_str(), bonus.at), 0);
            }
        }
        if !completed.is_empty() {
            for kind in ["mission_action", "mission_win", "mission_defeat"] {
                for action in self.actions.of_kind(kind) {
                    if let Some(latest) = completed.get_mut(&(action.uid.as_str(), action.at)) {
                        *latest = (*latest).max(action.sequence);
                    }
                }
            }
        }
        let mut destroyed = BTreeSet::new();
        for a in destruction_bonuses {
            let source = a
                .source
                .as_ref()
                .ok_or("Missing destruction bonus provenance")?;
            let c = scene
                .combat
                .as_ref()
                .ok_or("Missing destruction bonus config")?;
            let open = opened
                .get(&(source.uid.as_str(), source.started))
                .and_then(|actions| actions.iter().find(|action| action.sequence < a.sequence))
                .ok_or("Missing destruction bonus mission")?;
            let m = c
                .missions
                .values()
                .find(|m| m.mission_id == open.recipe)
                .ok_or("Unknown destruction bonus mission")?;
            let rewards = Rewards::bind(open, c, m)?;
            let drops = rewards
                .drops
                .get(&a.recipe)
                .ok_or("Unknown destruction reward target")?;
            if rewards.no_bonuses
                || !m
                    .entities
                    .iter()
                    .any(|e| e.uid == a.uid && e.id == a.recipe)
                || a.entropy.len() != drops.len()
                || !destroyed.insert((source.uid.clone(), a.uid.clone()))
                || !a.quest_events_pending.is_empty()
                || !completed
                    .get(&(source.uid.as_str(), a.at))
                    .is_some_and(|sequence| *sequence > a.sequence)
            {
                return Err("Invalid destruction bonus receipt".into());
            }
            let mut expected = BTreeMap::<String, i64>::new();
            for (drop, word) in drops.iter().zip(&a.entropy) {
                if !rewards
                    .schedule
                    .awarded(drop, *word, a.kind == "mission_destroy_bonus_v2")
                {
                    continue;
                }
                let key = match drop.kind.as_str() {
                    "experience" => "exp".into(),
                    "item" => format!("item:{}", drop.item_id),
                    k => k.into(),
                };
                *expected.entry(key).or_default() += drop.count as i64;
            }
            // Storage may suppress part of a resource drop. All other drops
            // must still match their original RNG, including legacy receipts.
            for resource in ["fuel", "iron"] {
                if let Some(&maximum) = expected.get(resource) {
                    let actual = a.gains.get(resource).copied().unwrap_or(0);
                    if !(0..=maximum).contains(&actual) {
                        return Err("Destruction reward exceeds rolled resources".into());
                    }
                    expected.insert(resource.into(), actual);
                }
            }
            // Top-level profiles may legitimately suppress XP in award().
            expected.retain(|_, n| *n != 0);
            if a.gains != expected
                && !(self.at_top_experience(scene) && {
                    expected.remove("exp");
                    a.gains == expected
                })
            {
                return Err("Destruction bonus differs from original RNG".into());
            }
        }
        for a in movement_bonuses {
            let source = a
                .source
                .as_ref()
                .ok_or("Missing battle movement bonus provenance")?;
            let open = opened
                .get(&(source.uid.as_str(), source.started))
                .and_then(|actions| actions.iter().find(|action| action.sequence < a.sequence))
                .ok_or("Missing movement bonus mission")?;
            let amount = Schedule::resolve(open)?.movement_xp_amount;
            let valid_end = completed
                .get(&(source.uid.as_str(), a.at))
                .is_some_and(|sequence| *sequence > a.sequence);
            if !valid_end
                || a.gains.len() != 1
                || a.gains.get("exp").copied() != Some(amount)
                || !a.entropy.is_empty()
                || !a.quest_events_pending.is_empty()
                || !scene
                    .combat
                    .as_ref()
                    .is_some_and(|c| c.defs.get(&a.recipe).is_some_and(|d| d.group == "units"))
            {
                return Err("Invalid battle movement XP receipt".into());
            }
        }
        self.validate_active_mission(scene)?;
        self.validate_reserved_units(scene)?;
        // Each (unit, mission) reservation can prove exactly one loss.
        // Consume this local index while validating, without mutating the log.
        let mut reservations = BTreeMap::new();
        for a in self.actions.of_kind("mission_deploy") {
            let source = a
                .source
                .as_ref()
                .ok_or("Missing mission reservation provenance")?;
            let entity = self
                .entities
                .get(&a.uid)
                .ok_or("Missing reserved troop archive")?;
            let mut openings = opened
                .get(&(source.uid.as_str(), source.started))
                .into_iter()
                .flatten()
                .filter(|open| open.sequence < a.sequence);
            // Historic raid receipts remain valid after the live map is removed.
            let valid_opening = openings.next().is_some_and(|open| {
                openings.next().is_none()
                    && (open.recipe == crate::online::RAID_ID
                        || scene.combat.as_ref().is_some_and(|c| {
                            c.missions.values().any(|m| m.mission_id == open.recipe)
                        }))
            });
            if !valid_opening
                || reservations
                    .insert((&a.uid, &source.uid), (source.started, a.sequence))
                    .is_some()
                || a.recipe != number(entity, "type") as u32
                || !(2000..3000).contains(&a.recipe)
                || source.started > a.at
                || a.at > self.last_action_time
                || !a.gains.is_empty()
                || !a.entropy.is_empty()
                || !a.quest_events_pending.is_empty()
            {
                return Err("Invalid native mission reservation receipt".into());
            }
        }
        for a in self.actions.of_kind("mission_casualty") {
            let source = a.source.as_ref().ok_or("Missing casualty provenance")?;
            let deployed =
                reservations
                    .remove(&(&a.uid, &source.uid))
                    .is_some_and(|(started, sequence)| {
                        started == source.started && sequence < a.sequence
                    });
            if !deployed
                || !a.gains.is_empty()
                || !a.entropy.is_empty()
                || !a.quest_events_pending.is_empty()
                || a.at > self.last_action_time
                || !self.valid_recovery_history(scene, a)
            {
                return Err("Invalid casualty receipt".into());
            }
        }
        Ok(())
    }
}
