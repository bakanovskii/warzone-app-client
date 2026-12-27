//! The opening receipt owns campaign prices and payouts. A bonus points back to it
//! through the session ID and opening time, even after the player returns.
use super::Session;
use crate::{
    Scene,
    battle::{Battle, Config, Mission},
    production::{Action, State},
    pvp::Drop,
    systems::Award,
    tuning,
};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Deserialize)]
struct MissionTerms {
    min_descent: usize,
    no_bonuses: bool,
    awards: Vec<Award>,
}

#[derive(Deserialize)]
pub(super) struct Schedule {
    battle_action_energy: i64,
    pub(super) movement_xp_one_in: u32,
    pub(super) movement_xp_amount: i64,
    boosted_drop_items: Vec<u32>,
    boosted_drop_chances: Vec<u32>,
    boosted_drop_multiplier: u32,
    missions: BTreeMap<u32, MissionTerms>,
    campaign_drops: BTreeMap<u32, Vec<Drop>>,
}

pub(crate) struct Rewards<'a> {
    pub(crate) awards: &'a [Award],
    pub(super) min_descent: usize,
    pub(super) no_bonuses: bool,
    pub(super) drops: &'a BTreeMap<u32, Vec<Drop>>,
    pub(super) schedule: &'static Schedule,
}

const INVALID_START: &str = "Invalid mission start receipt";

impl Schedule {
    pub(super) fn resolve(open: &Action) -> Result<&'static Self, String> {
        static REGISTRY: OnceLock<BTreeMap<String, Schedule>> = OnceLock::new();
        let id = open
            .rules
            .as_deref()
            .unwrap_or(tuning::ORIGINAL_CAMPAIGN_RULESET);
        let schedules = REGISTRY.get_or_init(|| {
            let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/campaign_terms.json"));
            serde_json::from_slice(bytes).expect("validated campaign terms")
        });
        schedules.get(id).ok_or_else(|| {
            format!("Missing campaign schedule {id}. Restore the archive before rollout.")
        })
    }

    fn action_energy(&self, battle: &Battle) -> i64 {
        // The raid engine versions PvP costs separately. Its tutorial uses the same rules.
        if battle.pvp.is_some() {
            tuning::BATTLE_ACTION_ENERGY
        } else {
            self.battle_action_energy
        }
    }

    pub(super) fn turn_cost(&self, battle: &Battle, previous: i32) -> Result<i64, String> {
        // The battle counter also indexes AI decisions, timed goals and replays.
        // Price its delta without changing those turn numbers.
        let actions = battle
            .energy
            .checked_sub(previous)
            .ok_or("Invalid battle energy delta")?;
        i64::from(actions)
            .checked_mul(self.action_energy(battle))
            .ok_or_else(|| "Battle energy overflow".into())
    }

    pub(super) fn boosted(&self, drop: &Drop) -> bool {
        drop.eligible_for_boost(&self.boosted_drop_items, &self.boosted_drop_chances)
    }

    pub(super) fn awarded(&self, drop: &Drop, word: u32, boosted: bool) -> bool {
        let factor = (boosted && self.boosted(drop)).then_some(self.boosted_drop_multiplier);
        drop.roll(word, factor)
    }
}

pub(crate) fn validate_campaign_rules(open: &Action) -> Result<(), String> {
    Schedule::resolve(open).map(|_| ())
}

impl<'a> Rewards<'a> {
    pub(super) fn bind(open: &Action, c: &'a Config, mission: &'a Mission) -> Result<Self, String> {
        if open.recipe != mission.mission_id {
            return Err(INVALID_START.into());
        }
        let schedule = Schedule::resolve(open)?;
        // New encounters use the configured scene. PvP owns its own payout
        // terms and shares only the movement bonus with single-player battles.
        if open.rules.as_deref() == Some(tuning::CAMPAIGN_RULESET)
            || mission.opponent.is_some()
            || mission.mission == "pvptutorial_1"
        {
            return Ok(Self {
                awards: &mission.awards,
                min_descent: mission.min_descent,
                no_bonuses: mission.no_bonuses,
                drops: &c.destroy_bonuses,
                schedule,
            });
        }
        let saved = schedule
            .missions
            .get(&mission.mission_id)
            .ok_or("Missing original campaign reward terms")?;
        Ok(Self {
            awards: &saved.awards,
            min_descent: saved.min_descent,
            no_bonuses: saved.no_bonuses,
            drops: &schedule.campaign_drops,
            schedule,
        })
    }
}

impl State {
    /// The HUD can also render outside a mission or before a remote scene arrives.
    /// Committing a turn always requires the verified opening receipt below.
    pub(crate) fn displayed_action_energy(&self, scene: &Scene) -> i64 {
        let (Some(session), Some(c)) = (&self.mission, &scene.combat) else {
            return tuning::BATTLE_ACTION_ENERGY;
        };
        self.mission_rewards(c, session)
            .map_or(tuning::BATTLE_ACTION_ENERGY, |terms| {
                terms.schedule.action_energy(&session.battle)
            })
    }

    pub(crate) fn mission_rewards<'a>(
        &self,
        c: &'a Config,
        session: &Session,
    ) -> Result<Rewards<'a>, String> {
        self.mission_opening(c, session).map(|(_, rewards)| rewards)
    }

    // Validation, authoritative turns and the results window must all select
    // the same opening receipt. A session cannot have two competing schedules.
    pub(super) fn mission_opening<'a>(
        &self,
        c: &'a Config,
        session: &Session,
    ) -> Result<(&Action, Rewards<'a>), String> {
        if session.opened <= 0 || session.opened > self.last_action_time {
            return Err(INVALID_START.into());
        }
        let mut openings = self
            .actions
            .for_uid_kind(&session.id, "mission_open")
            .filter(|a| a.at == session.opened);
        let open = openings.next().ok_or(INVALID_START)?;
        if openings.next().is_some() {
            return Err(INVALID_START.into());
        }
        let mission = c
            .missions
            .get(&session.battle.mission)
            .ok_or("Unknown campaign mission")?;
        Ok((open, Rewards::bind(open, c, mission)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::production::{EventKind, ProductionSource};

    #[test]
    fn campaign_price_is_per_action_and_never_replaces_the_raid_engine_price() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let c = scene.combat.as_ref().unwrap();
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/campaign_terms.json"));
        let mut schedules: BTreeMap<String, Schedule> = serde_json::from_slice(bytes).unwrap();
        let saved = schedules.get_mut(tuning::CAMPAIGN_RULESET).unwrap();
        saved.battle_action_energy = tuning::BATTLE_ACTION_ENERGY + 3;
        let mut battle = Battle::new(c, "mission_1", vec![]).unwrap();
        battle.energy = 9;
        assert_eq!(saved.turn_cost(&battle, 9).unwrap(), 0);
        assert_eq!(
            saved.turn_cost(&battle, 7).unwrap(),
            2 * saved.battle_action_energy
        );
        assert_eq!(battle.energy, 9);
        let mut raid = Battle::new(c, "pvptutorial_1", vec![]).unwrap();
        raid.energy = 9;
        assert_eq!(
            saved.turn_cost(&raid, 7).unwrap(),
            2 * tuning::BATTLE_ACTION_ENERGY
        );
        raid.mission = crate::online::RAID.into();
        assert_eq!(
            saved.turn_cost(&raid, 7).unwrap(),
            2 * tuning::BATTLE_ACTION_ENERGY
        );
    }

    #[test]
    fn hud_and_committed_turns_share_the_serialized_opening_price() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "campaign-energy".into()).unwrap();
        state.resources.extend([
            ("level".into(), 5),
            ("exp".into(), 340),
            ("playMoney".into(), 8000),
        ]);
        state.sync_preferences();
        let wall = 1_800_000_000;
        let (mut active, _) = state
            .mission_apply(
                &scene,
                &crate::mission::Command::Open("mission_1".into()),
                wall,
            )
            .unwrap();
        let c = scene.combat.as_ref().unwrap();
        for (rules, expected) in [
            (Some(tuning::CAMPAIGN_RULESET), tuning::BATTLE_ACTION_ENERGY),
            (Some(tuning::ORIGINAL_CAMPAIGN_RULESET), 1),
            (None, 1),
        ] {
            let open = active.actions.last_mut().unwrap();
            assert_eq!(open.kind, "mission_open");
            open.rules = rules.map(str::to_owned);
            let loaded: State =
                serde_json::from_slice(&serde_json::to_vec(&active).unwrap()).unwrap();
            let session = loaded.mission.as_ref().unwrap();
            let terms = loaded.mission_rewards(c, session).unwrap();
            let mut battle = session.battle.clone();
            battle.energy += 1;
            assert_eq!(
                terms
                    .schedule
                    .turn_cost(&battle, session.battle.energy)
                    .unwrap(),
                expected
            );
            assert_eq!(loaded.displayed_action_energy(&scene), expected);
        }
    }

    #[test]
    fn old_campaign_receipts_keep_their_rewards_when_the_live_catalog_changes() {
        let mut scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "campaign".into()).unwrap();
        let uid = "old-session";
        let time = 1_800_000_000;
        state
            .building_receipt(
                time,
                uid,
                5010,
                EventKind::MissionOpen,
                BTreeMap::new(),
                vec![],
            )
            .unwrap();
        let open = state.actions.last_mut().unwrap();
        assert_eq!(open.rules.as_deref(), Some(tuning::CAMPAIGN_RULESET));
        open.rules = Some("unavailable".into());
        assert!(validate_campaign_rules(open).is_err());
        open.rules = None;

        // The original tent grants four XP and 100 coins for every roll.
        let c = scene.combat.as_mut().unwrap();
        let mission = c.missions.get_mut("mission_3_1").unwrap();
        let target = mission
            .entities
            .iter()
            .find(|e| e.id == 1003)
            .unwrap()
            .uid
            .clone();
        mission.no_bonuses = true;
        mission.min_descent = 4;
        mission.awards.clear();
        c.destroy_bonuses.clear();
        let old = Rewards::bind(open, c, &c.missions["mission_3_1"]).unwrap();
        assert_eq!(old.min_descent, 1);
        assert_eq!(old.awards[0].count, "2500");
        assert!(!old.no_bonuses);
        let source = ProductionSource {
            uid: uid.into(),
            started: time,
        };
        state
            .building_receipt(
                time + 1,
                &target,
                1003,
                EventKind::MissionDestroyBonus,
                BTreeMap::from([("exp".into(), 4), ("playMoney".into(), 100)]),
                vec![17, 99],
            )
            .unwrap();
        state.actions.last_mut().unwrap().source = Some(source.clone());
        state
            .building_receipt(
                time + 1,
                "mover",
                2001,
                EventKind::MissionMoveBonus,
                BTreeMap::from([("exp".into(), 1)]),
                vec![],
            )
            .unwrap();
        state.actions.last_mut().unwrap().source = Some(source);
        state
            .building_receipt(
                time + 1,
                uid,
                5010,
                EventKind::MissionWin,
                BTreeMap::new(),
                vec![],
            )
            .unwrap();
        state.validate_mission(&scene).unwrap();
        let mut forged = state.clone();
        let index = forged
            .actions
            .iter()
            .position(|a| a.kind == "mission_destroy_bonus")
            .unwrap();
        forged.actions[index].gains.insert("playMoney".into(), 101);
        assert!(forged.validate_mission(&scene).is_err());
    }
}
