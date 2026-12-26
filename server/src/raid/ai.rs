//! Draw once at Start. Combat always resumes the stored controller, even after a rollout change.
use crate::{Error, Result, params};
use postgres::GenericClient;
use std::sync::Arc;
use warzone_app_client::battle::{Mission, RaidSiegeModel};

pub const RULES: &str = "rule-based";
pub const MINI_SIEGE: &str = "siege-mini-v2-puct24";
pub const MIX: &str = "siege-mix-v4-131226";
pub const G2: &str = "siege-g2-131226";
pub const G15: &str = "siege-g15-171226";
pub const SPATIAL: &str = "siege-spatial-g15-v1";
pub const SPATIAL_TRIAL: &str = "spatial-v1";
pub const G15_TRIAL: &str = "thirds-v3";
pub const G2_TRIAL: &str = "thirds-v2";
pub const TRIAL: &str = "thirds-v1";

pub struct Models {
    mini: Arc<RaidSiegeModel>,
    mix: Arc<RaidSiegeModel>,
    g2: Arc<RaidSiegeModel>,
    g15: Arc<RaidSiegeModel>,
    spatial: Arc<RaidSiegeModel>,
}

impl Models {
    pub fn load() -> std::result::Result<Self, String> {
        let mini = RaidSiegeModel::from_checkpoints(
            include_bytes!("../../models/siege-mini-v2/value.json"),
            include_bytes!("../../models/siege-mini-v2/policy.json"),
            include_bytes!("../../models/siege-mini-v2/plan.json"),
        )?;
        Ok(Self {
            mini: Arc::new(mini),
            g15: Arc::new(RaidSiegeModel::g15_171226()?),
            spatial: Arc::new(RaidSiegeModel::spatial_g15_v1()?),
            g2: Arc::new(RaidSiegeModel::g2_131226()?),
            mix: Arc::new(RaidSiegeModel::mix_v4_131226()?),
        })
    }

    pub fn get(&self, controller: Controller) -> Arc<RaidSiegeModel> {
        match controller {
            Controller::Mini => self.mini.clone(),
            Controller::G15 => self.g15.clone(),
            Controller::Spatial => self.spatial.clone(),
            Controller::G2 => self.g2.clone(),
            Controller::Mix => self.mix.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rollout {
    BotPercent(u8),
    Thirds,
    ThirdsG2,
    ThirdsG15,
    Spatial,
}

impl Rollout {
    pub fn parse(mode: &str, percent: u8) -> anyhow::Result<Self> {
        match (mode, percent) {
            ("", 0..=100) => Ok(Self::BotPercent(percent)),
            (SPATIAL_TRIAL, 0) => Ok(Self::Spatial),
            (G15_TRIAL, 0) => Ok(Self::ThirdsG15),
            (G2_TRIAL, 0) => Ok(Self::ThirdsG2),
            (TRIAL, 0) => Ok(Self::Thirds),
            _ => anyhow::bail!(
                "Use WARZONE_PVP_SIEGE_PERCENT=0..100 or WARZONE_PVP_DEFENCE_TRIAL=thirds-v1/thirds-v2/thirds-v3/spatial-v1 with zero pilot percent"
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Assignment {
    pub name: &'static str,
    pub trial: Option<&'static str>,
    pub bot: Option<bool>,
}

// Reject the short tail instead of assigning the remainder to the first arm.
fn bucket(word: u32, count: u32) -> Option<u32> {
    (word < u32::MAX - u32::MAX % count).then_some(word % count)
}

fn choose(mode: Rollout, bot: bool, word: u32) -> Option<Assignment> {
    let (name, trial) = match mode {
        Rollout::Spatial => ([G15, SPATIAL][(word & 1) as usize], Some(SPATIAL_TRIAL)),
        Rollout::Thirds => (
            [RULES, MINI_SIEGE, MIX][bucket(word, 3)? as usize],
            Some(TRIAL),
        ),
        Rollout::ThirdsG15 => (
            [G15, MINI_SIEGE, G2][bucket(word, 3)? as usize],
            Some(G15_TRIAL),
        ),
        Rollout::ThirdsG2 => (
            [RULES, MINI_SIEGE, G2][bucket(word, 3)? as usize],
            Some(G2_TRIAL),
        ),
        Rollout::BotPercent(percent) if bot && bucket(word, 100)? < u32::from(percent) => {
            (MINI_SIEGE, None)
        }
        Rollout::BotPercent(_) => (RULES, None),
    };
    Some(Assignment {
        name,
        trial,
        bot: trial.map(|_| bot),
    })
}

pub fn at_start(db: &mut impl GenericClient, defender: &str, mode: Rollout) -> Result<Assignment> {
    if mode == Rollout::BotPercent(0) {
        return Ok(Assignment {
            name: RULES,
            trial: None,
            bot: None,
        });
    }
    let bot: bool = db
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$1)",
            params![defender],
        )?
        .try_get(0)?;
    loop {
        if let Some(assignment) = choose(mode, bot, getrandom::u32().map_err(Error::internal)?) {
            return Ok(assignment);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Controller {
    Mini,
    Mix,
    G2,
    G15,
    Spatial,
}

pub struct Siege {
    pub controller: Controller,
    pub memory: Option<serde_json::Value>,
}

pub(crate) fn resume(name: Option<&str>, memory: Option<&str>) -> Result<Option<Siege>> {
    let controller = match name {
        None | Some(RULES) => return Ok(None),
        Some(MINI_SIEGE) => Controller::Mini,
        Some(G15) => Controller::G15,
        Some(SPATIAL) => Controller::Spatial,
        Some(G2) => Controller::G2,
        Some(MIX) => Controller::Mix,
        Some(_) => return Err(Error::internal("Unknown pinned raid AI")),
    };
    Ok(Some(Siege {
        controller,
        memory: memory
            .map(serde_json::from_str)
            .transpose()?
            .filter(|v: &serde_json::Value| !v.is_null()),
    }))
}

pub struct Combat {
    pub defender: String,
    pub mission: Mission,
    pub siege: Option<Siege>,
    pub version: i64,
}

pub fn current_combat(db: &mut impl GenericClient, account: &str) -> Result<Option<Combat>> {
    let row = db.query_opt(
        "SELECT a.defender,a.mission,COALESCE(a.defence_ai,b.defence_ai),
            COALESCE(a.defence_ai_memory,b.defence_ai_memory)::text,a.xmin::text::bigint
         FROM active_raids a LEFT JOIN raid_replays b ON a.defence_ai IS NULL AND a.battle_id=b.battle_id
         WHERE a.attacker=$1",
        params![account],
    )?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mission: &str = row.try_get(1)?;
    Ok(Some(Combat {
        defender: row.try_get(0)?,
        mission: serde_json::from_str(mission)?,
        siege: resume(row.try_get(2)?, row.try_get(3)?)?,
        version: row.try_get(4)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_thirds_for_both_populations() {
        for (rollout, trial, first, third) in [
            (Rollout::Thirds, TRIAL, RULES, MIX),
            (Rollout::ThirdsG2, G2_TRIAL, RULES, G2),
            (Rollout::ThirdsG15, G15_TRIAL, G15, G2),
        ] {
            for bot in [true, false] {
                let mut counts = [0; 3];
                for word in 0..30_000 {
                    let x = choose(rollout, bot, word).unwrap();
                    assert_eq!((x.trial, x.bot), (Some(trial), Some(bot)));
                    counts[[first, MINI_SIEGE, third]
                        .iter()
                        .position(|&n| n == x.name)
                        .unwrap()] += 1;
                }
                assert_eq!(counts, [10_000; 3]);
                assert_eq!(choose(rollout, bot, u32::MAX), None);
                assert_eq!(choose(rollout, bot, u32::MAX - 1).unwrap().name, third);
            }
        }
    }

    #[test]
    fn spatial_trial_assigns_equal_shares_on_all_bases() {
        for bot in [true, false] {
            for word in [0, 1, 200, 201, u32::MAX - 1, u32::MAX] {
                let assignment = choose(Rollout::Spatial, bot, word).unwrap();
                assert_eq!(assignment.trial, Some(SPATIAL_TRIAL));
                assert_eq!(assignment.bot, Some(bot));
                assert_eq!(assignment.name, if word % 2 == 0 { G15 } else { SPATIAL });
            }
        }
    }

    #[test]
    fn pilot_and_trial_are_exclusive() {
        assert_eq!(Rollout::parse(SPATIAL_TRIAL, 0).unwrap(), Rollout::Spatial);
        assert!(Rollout::parse(SPATIAL_TRIAL, 1).is_err());
        assert_eq!(Rollout::parse(TRIAL, 0).unwrap(), Rollout::Thirds);
        assert!(Rollout::parse(TRIAL, 1).is_err());
        assert_eq!(Rollout::parse(G2_TRIAL, 0).unwrap(), Rollout::ThirdsG2);
        assert!(Rollout::parse(G2_TRIAL, 1).is_err());
        assert_eq!(Rollout::parse(G15_TRIAL, 0).unwrap(), Rollout::ThirdsG15);
        assert!(Rollout::parse(G15_TRIAL, 1).is_err());
        assert!(Rollout::parse("typo", 0).is_err());
        assert!(Rollout::parse("", 101).is_err());
        for percent in [0, 10, 100] {
            let mode = Rollout::parse("", percent).unwrap();
            assert_eq!(
                (0..100)
                    .filter(|&w| choose(mode, true, w).unwrap().name == MINI_SIEGE)
                    .count(),
                usize::from(percent)
            );
            for w in 0..100 {
                assert_eq!(
                    choose(mode, false, w).unwrap(),
                    Assignment {
                        name: RULES,
                        trial: None,
                        bot: None
                    }
                );
            }
        }
    }

    #[test]
    fn resume_uses_pinned_weights_even_before_first_reply() {
        let models = Models::load().unwrap();
        for (name, model) in [
            (G2, &models.g2),
            (G15, &models.g15),
            (SPATIAL, &models.spatial),
            (MIX, &models.mix),
            (MINI_SIEGE, &models.mini),
        ] {
            for memory in [None, Some("null"), Some("{}")] {
                let state = resume(Some(name), memory).unwrap().unwrap();
                assert_eq!(state.memory.is_some(), memory == Some("{}"));
                assert!(Arc::ptr_eq(&models.get(state.controller), model));
            }
        }
        assert!(resume(None, None).unwrap().is_none());
        assert!(resume(Some(RULES), Some("{}")).unwrap().is_none());
        assert!(resume(Some("unknown"), None).is_err());
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn assignments_survive_checkpoints_for_bots_and_players() {
        use crate::raid::{self, replay};
        use warzone_app_client::{Scene, battle::Battle, online::RAID, production::State};
        let scene =
            Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "thirds".into()).unwrap();
        crate::bots::fixtures::seed(&mut state, &scene, "ai-armor").unwrap();
        let mission = raid::target(
            &scene,
            "Defender".into(),
            &state,
            14,
            crate::profile::clock() / 1000,
        )
        .unwrap();
        let mut context = scene.clone();
        raid::prepare_rules(&mut context, Some(&mission)).unwrap();
        let deployment = Battle::new(context.combat.as_ref().unwrap(), RAID, vec![]).unwrap();
        let mut db = crate::db::test_database();
        db.batch_execute("INSERT INTO accounts(id,identity,base_code) VALUES
            ('a','a','a'),('player','player','player'),('bot','bot','bot');
            INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,resource_caps,production_per_hour,updated_ms)
            VALUES('bot',5,1,1,'seed','test','[]','[]',0)").unwrap();
        for (rollout, trial, expected) in [
            (
                Rollout::Thirds,
                TRIAL,
                &[None, Some(Controller::Mini), Some(Controller::Mix)][..],
            ),
            (
                Rollout::ThirdsG2,
                G2_TRIAL,
                &[None, Some(Controller::Mini), Some(Controller::G2)][..],
            ),
            (
                Rollout::ThirdsG15,
                G15_TRIAL,
                &[
                    Some(Controller::G15),
                    Some(Controller::Mini),
                    Some(Controller::G2),
                ][..],
            ),
            (
                Rollout::Spatial,
                SPATIAL_TRIAL,
                &[Some(Controller::G15), Some(Controller::Spatial)][..],
            ),
        ] {
            for (defender, bot) in [("bot", true), ("player", false)] {
                for (word, &controller) in expected.iter().enumerate() {
                    let mut tx = db.transaction().unwrap();
                    let draw = at_start(&mut tx, defender, rollout).unwrap();
                    assert_eq!((draw.trial, draw.bot), (Some(trial), Some(bot)));
                    assert_eq!(
                        at_start(&mut tx, defender, Rollout::BotPercent(100))
                            .unwrap()
                            .name,
                        if bot { MINI_SIEGE } else { RULES }
                    );
                    let assignment = choose(rollout, bot, word as u32).unwrap();
                    let name = assignment.name;
                    tx.execute(
                        "INSERT INTO active_raids(attacker,defender,mission) VALUES('a',$1,$2)",
                        params![defender, serde_json::to_string(&mission).unwrap()],
                    )
                    .unwrap();
                    let recorder = replay::Recorder {
                        attacker: "a",
                        now_ms: 100,
                        rules: "fixture",
                    };
                    recorder
                        .start(
                            &mut tx,
                            defender,
                            &mission,
                            replay::Deployment::capture(&scene, &state, &deployment),
                            "seed",
                            assignment,
                        )
                        .unwrap();
                    let row=tx.query_one("SELECT defence_ai,defence_trial,defender_is_bot FROM raid_replays WHERE attacker='a'",&[]).unwrap();
                    assert_eq!(
                        (
                            row.get::<_, &str>(0),
                            row.get::<_, &str>(1),
                            row.get::<_, bool>(2)
                        ),
                        (name, trial, bot)
                    );
                    let pinned = current_combat(&mut tx, "a").unwrap().unwrap().siege;
                    assert_eq!(pinned.as_ref().map(|s| s.controller), controller);
                    if pinned.is_some() {
                        tx.execute("UPDATE active_raids SET defence_ai_memory=jsonb_build_object('lab_history_window_used',true) WHERE attacker='a'",&[]).unwrap();
                    }
                    replay::checkpoint_ai(&mut tx).unwrap();
                    let restored = current_combat(&mut tx, "a").unwrap().unwrap().siege;
                    assert_eq!(
                        restored.as_ref().map(|s| s.controller),
                        pinned.map(|s| s.controller)
                    );
                    if let Some(siege) = restored {
                        assert_eq!(siege.memory.unwrap()["lab_history_window_used"], true);
                    }
                    tx.rollback().unwrap();
                }
            }
        }
    }
}
