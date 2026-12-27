//! Private archive. The caller holds the attacker's lock and commits the profile,
//! replay steps and settlement together.
pub(crate) mod packing;

use crate::{Error, Result, params};
use postgres::Transaction;
use std::collections::BTreeMap;
use warzone_shared::{
    Scene,
    battle::{Battle, Mission, RaidDefenceReport, Unit, VisualEvent},
    mission::Command,
    online_delta::JsonDelta,
};

/// Extend only the archived deployment. Live battles and their deltas
/// keep their original representation, including private inventory UIDs.
#[derive(serde::Serialize)]
pub struct Deployment<'a> {
    #[serde(flatten)]
    battle: &'a Battle,
    attacker_models: BTreeMap<String, String>,
    attacker_level: i64,
}

impl<'a> Deployment<'a> {
    pub fn capture(
        scene: &Scene,
        state: &warzone_shared::production::State,
        battle: &'a Battle,
    ) -> Self {
        let attacker_models = battle
            .units
            .iter()
            .filter(|unit| !unit.enemy && unit.profile.is_some())
            .filter_map(|unit| {
                let model = state.mission_upgraded_model(scene, unit.id)?;
                scene.upgrades.as_ref()?.models.get(model)?;
                Some((unit.uid.clone(), model.to_owned()))
            })
            .collect();
        Self {
            battle,
            attacker_models,
            attacker_level: state.resources["level"],
        }
    }
}

pub struct Recorder<'a> {
    pub attacker: &'a str,
    pub now_ms: i64,
    pub rules: &'a str,
}

pub struct Turn<'a> {
    pub command: &'a Command,
    pub delta: Option<&'a JsonDelta>,
    pub events: &'a [VisualEvent],
    pub defence: Option<RaidDefenceReport>,
}

impl Recorder<'_> {
    pub fn start(
        &self,
        tx: &mut Transaction<'_>,
        defender: &str,
        mission: &Mission,
        deployment: Deployment<'_>,
        seed: &str,
        assignment: super::ai::Assignment,
    ) -> Result<()> {
        let row = tx.query_one(
            "INSERT INTO raid_replays
         (attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment,defence_ai,defence_trial,defender_is_bot)
         VALUES ($1,$2,$3,1,$4,$5,$6::text::jsonb,$7::text::jsonb,$8,$9,$10) RETURNING battle_id",
            params![
                self.attacker,
                defender,
                self.now_ms,
                self.rules,
                seed,
                serde_json::to_string(mission)?,
                serde_json::to_string(&deployment)?,
                assignment.name, assignment.trial, assignment.bot
            ],
        )?;
        tx.query_one(
            "UPDATE active_raids SET battle_id=$3,defence_ai=$4 WHERE attacker=$1 AND defender=$2
         AND battle_id IS NULL RETURNING battle_id",
            params![
                self.attacker,
                defender,
                row.try_get::<_, i64>(0)?,
                assignment.name
            ],
        )?;
        Ok(())
    }

    pub fn append(&self, tx: &mut Transaction<'_>, revision: u64, turn: Turn<'_>) -> Result<()> {
        let row = tx.query_one(
            "SELECT a.battle_id,COALESCE(a.defence_ai,b.defence_ai)
             FROM active_raids a LEFT JOIN raid_replays b ON a.defence_ai IS NULL AND a.battle_id=b.battle_id
             WHERE a.attacker=$1",
            params![self.attacker],
        )?;
        // Raids already in combat at migration time have no original deployment.
        let Some(id) = row.try_get::<_, Option<i64>>(0)? else {
            return Ok(());
        };
        let assigned: Option<&str> = row.try_get(1)?;
        let ai = turn.defence.as_ref().and_then(|report| {
            if report.model {
                assigned
            } else {
                Some(super::ai::RULES)
            }
        });
        let micros = turn
            .defence
            .as_ref()
            .map(|report| report.elapsed_micros as i64);
        if let Some(memory) = turn.defence.and_then(|report| report.memory) {
            tx.execute(
                "UPDATE active_raids SET defence_ai_memory=$2::text::jsonb WHERE attacker=$1",
                params![self.attacker, serde_json::to_string(&memory)?],
            )?;
        }
        tx.execute(
            "INSERT INTO raid_replay_steps
         (battle_id,revision,committed_ms,rules_version,command,events,battle_delta,defence_ai,defence_ai_micros)
         VALUES ($1,$2,$3,$4,$5::text::jsonb,$6::text::jsonb,$7::text::jsonb,$8,$9)",
            params![
                id,
                i64::try_from(revision).map_err(Error::internal)?,
                self.now_ms,
                self.rules,
                serde_json::to_string(turn.command)?,
                serde_json::to_string(turn.events)?,
                turn.delta.map(serde_json::to_string).transpose()?,
                ai,
                micros
            ],
        )?;
        Ok(())
    }
}

pub fn finish(
    tx: &mut Transaction<'_>,
    attacker: &str,
    result: i64,
    honor_delta: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE raid_replays b SET result_id=$2,attacker_honor_delta=$3,defence_ai_memory=NULL
         FROM active_raids a WHERE a.attacker=$1 AND b.battle_id=a.battle_id",
        params![attacker, result, honor_delta],
    )?;
    tx.execute(
        "UPDATE active_raids SET defence_ai_memory=NULL WHERE attacker=$1 AND defence_ai_memory IS NOT NULL",
        params![attacker],
    )?;
    Ok(())
}

/// Make active AI state readable by a previous binary before a stopped rollback.
pub fn checkpoint_ai(tx: &mut Transaction<'_>) -> Result<()> {
    tx.batch_execute(
        "UPDATE raid_replays b SET defence_ai_memory=a.defence_ai_memory
         FROM active_raids a WHERE a.battle_id=b.battle_id AND a.defence_ai_memory IS NOT NULL;
         UPDATE active_raids SET defence_ai=NULL,defence_ai_memory=NULL
         WHERE defence_ai IS NOT NULL OR defence_ai_memory IS NOT NULL",
    )?;
    Ok(())
}

// These three packs produced the format-1 archives before attacker_models.
// Their 367 legal Academy builds give the same 185 distinct stat lines.
// Keep these historical rules independent of the current balance and artwork.
const LEGACY_PACKS: [&str; 3] = [
    "ecca4e2ee8f79067a1d872ccb3fd186de3f7a4192cc233e49997bbb3bf2b7b54",
    "42fe87db8e96368567f7fed04beb4bc4a27401b2a0dd410ec87662d7a26e31c6",
    "497cfa1d4af652bcf65aee03719ce05eb85dceeaff789b8a7ceed5fcbd575cc8",
];

fn legacy_model(unit: &Unit) -> Option<&'static str> {
    // Match complete deployment stats, never current HP or a single threshold.
    Some(
        match (
            unit.id,
            [unit.hp_max, unit.attack, unit.distance, unit.speed],
        ) {
            (2001, [10..=12, 3..=4, 3, 2..=3] | [10..=12, 5, 3, 3]) => "bs_units_051_newtrooper_02",
            (2001, [12, 5, 4, 3]) => "bs_units_051_newtrooper_03",
            (2005, [4..=6, 5..=6, 1, 6]) => "bs_units_010_scout_02",
            (2005, [7, 6, 1, 6]) => "bs_units_010_scout_03",
            (2007, [10..=12, 6, 1, 7..=9]) => "bs_units_012_jeep_02",
            (2007, [12, 7, 1, 9]) => "bs_units_012_jeep_03",
            (2009, [12, 7..=8, 3, 3..=4] | [13, 8, 3, 3..=4]) => "bs_units_004_bmp_02",
            (2009, [13, 8, 4, 4]) => "bs_units_004_bmp_03",
            (2011, [12, 7, 5, 4..=5] | [13..=14, 7..=8, 5, 4..=5] | [15, 7..=8, 5, 5]) => {
                "bs_units_007_tank_02"
            }
            (2011, [15, 8, 6, 5]) => "bs_units_007_tank_03",
            (2015, [6, 7, 7..=9, 3]) => "bs_units_009_artillery_02",
            (2015, [6, 8, 9, 3]) => "bs_units_009_artillery_03",
            (2017, [3..=4, 4..=5, 6, 3] | [5, 5, 6, 3]) => "bs_units_052_newsniper_02",
            (2017, [5, 6, 6, 3]) => "bs_units_052_newsniper_03",
            _ => return None,
        },
    )
}

/// Project the private archive down to the deployed pieces and their visual
/// changes. No command, reserve roster, energy balance, AI state or seed leaves
/// the server. An attack still in progress never has a settled result to join.
pub fn recording(
    db: &mut impl postgres::GenericClient,
    account: &str,
    result_id: i64,
) -> Result<warzone_shared::online::replay::Recording> {
    use warzone_shared::online::replay::{Recording, Step};
    let missing = || Error::bad(api_text!(ru, battle.replay_missing));
    let row = db
        .query_opt(
            "SELECT b.battle_id,b.mission::text,(b.deployment->'units')::text,r.won,
                (b.deployment->'attacker_models')::text,
                CASE WHEN NOT (b.deployment ? 'attacker_models')
                     THEN (r.counter_snapshot::jsonb #> '{opponent,upgraded_guards}')::text END, b.scene_seed
         FROM raid_results r JOIN raid_replays b ON b.result_id=r.id
            AND b.defender=r.defender AND b.attacker=r.attacker
         WHERE r.id=$1 AND (r.defender=$2 OR (r.recovery AND r.attacker=$2))
            AND NOT r.shielded AND b.format_version=1",
            params![result_id, account],
        )?
        .ok_or_else(missing)?;
    let id: i64 = row.try_get(0)?;
    let archived = row.try_get::<_, Option<&str>>(4)?;
    let infer = archived.is_none() && LEGACY_PACKS.contains(&row.try_get::<_, &str>(6)?);
    let mut movie = Recording {
        mission: serde_json::from_str(row.try_get(1)?)?,
        units: serde_json::from_str(row.try_get(2)?)?,
        defender_won: row.try_get(3)?,
        attacker_models: archived
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default(),
        steps: vec![],
    };
    // Both sides can replay a counterattack. Playback needs the mode only,
    // never the exact amount restored to the counterattacker's wallet.
    if let Some(opponent) = &mut movie.mission.opponent
        && opponent.recovery.is_some()
    {
        opponent.recovery = Some([0; 3]);
    }
    // Only legacy deployments may use the invader's frozen base. Even an
    // empty model map is authoritative when the recorder supplied one.
    let guards: BTreeMap<u32, warzone_shared::battle::Definition> = row
        .try_get::<_, Option<&str>>(5)?
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default();
    for unit in &mut movie.units {
        if unit.profile.take().is_none() || unit.enemy || archived.is_some() {
            continue;
        }
        let deployed = if infer { legacy_model(unit) } else { None };
        if let Some(model) = deployed.or_else(|| guards.get(&unit.id).map(|g| g.model.as_str())) {
            movie
                .attacker_models
                .insert(unit.uid.clone(), model.to_owned());
        }
    }
    // A skip that only advances to the next IFV has no visible turn.
    // Keep ordinary skips, including those from legacy recordings.
    let rows = db.query(
        "SELECT (battle_delta #> '{set,units}')::text,events::text,
                command = '\"Start\"'::jsonb
         FROM raid_replay_all_steps WHERE battle_id=$1 AND
            (battle_delta #> '{set,units}' IS NOT NULL OR events <> '[]'::jsonb
             OR (command = '\"Skip\"'::jsonb AND battle_delta #> '{set,maneuver}' IS NULL))
         ORDER BY revision",
        params![id],
    )?;
    for row in rows {
        let mut step = Step {
            units: row
                .try_get::<_, Option<&str>>(0)?
                .map(serde_json::from_str)
                .transpose()?,
            events: serde_json::from_str(row.try_get(1)?)?,
        };
        // Any newly summoned unit or index shift can carry an inventory UID.
        if let Some(patch) = &mut step.units {
            let JsonDelta::Array { set, .. } = patch else {
                return Err(missing());
            };
            for patch in set.values_mut() {
                match patch {
                    JsonDelta::Set { value } if value.is_object() => {
                        value["profile"] = serde_json::Value::Null
                    }
                    JsonDelta::Object { set, .. } => {
                        set.remove("profile");
                    }
                    _ => return Err(missing()),
                }
            }
        }
        // Start can change deployment flags without consuming a player's turn.
        if row.try_get::<_, bool>(2)? && step.events.is_empty() {
            step.apply(&mut movie.units).map_err(|_| missing())?;
        } else {
            movie.steps.push(step);
        }
    }
    Ok(movie)
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn replay_keeps_attacker_art_without_exposing_the_inventory() {
    use warzone_shared::{Scene, production::State};
    let scene =
        Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
            .unwrap();
    let mut attacker = State::seed(&scene, "appearance".into()).unwrap();
    let upgrade = scene
        .upgrades
        .as_ref()
        .unwrap()
        .items
        .values()
        .find(|u| u.model(2001).is_some())
        .unwrap();
    attacker
        .systems
        .as_mut()
        .unwrap()
        .set(format!("Upgrade-{}", upgrade.id), 1);
    let expected = attacker.upgraded_model(&scene, 2001).unwrap();
    let combat = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(combat, "pvptutorial_1", vec![]).unwrap();
    let mut troop = battle
        .units
        .iter()
        .find(|u| u.kind == "unit")
        .unwrap()
        .clone();
    troop.id = 2001;
    troop.uid = "player_1".into();
    troop.enemy = false;
    troop.profile = Some("private-inventory-id".into());
    battle.units = vec![troop];
    let deployment = Deployment::capture(&scene, &attacker, &battle);
    let mut deployment = serde_json::to_value(deployment).unwrap();
    assert_eq!(
        deployment["pvp"]["rules"]["combat"],
        warzone_shared::tuning::PVP_COMBAT
    );
    // Playback must read committed events even if the simulator that created
    // this deployment and its payout table are both retired.
    deployment["pvp"]["rules"] =
        serde_json::json!({"combat": "retired-evaluator", "loot": "retired-tariff"});
    let mut db = crate::db::test_database();
    db.batch_execute("INSERT INTO accounts(id,identity,base_code) VALUES ('a','a','a'),('d','d','d');
        INSERT INTO raid_results(id,attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron)
        VALUES(1,'a','d','A',1,false,0,10,0,0)").unwrap();
    db.execute("INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment,result_id,attacker_honor_delta)
        VALUES('a','d',1,1,'test','appearance',$1::text::jsonb,$2::text::jsonb,1,0)",
        params![serde_json::to_string(&combat.missions["pvptutorial_1"]).unwrap(),serde_json::to_string(&deployment).unwrap()]).unwrap();
    db.batch_execute(r#"INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events)
        SELECT 1,i,i,'v1','"Skip"','[]' FROM generate_series(1,40) i"#).unwrap();
    db.batch_execute(r#"INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events,battle_delta)
        VALUES(1,41,41,'v1','"Skip"','[]','{"kind":"object","set":{"maneuver":{"kind":"set","value":"ifv2"}},"remove":["maneuver_queue"]}')"#).unwrap();
    let movie = recording(&mut db, "d", 1).unwrap();
    assert_eq!(movie.steps.len(), 40);
    assert!(packing::pack_one(&mut db, 90_000_000, &mut 0).unwrap());
    assert!(recording(&mut db, "a", 1).is_err());
    assert_eq!(
        serde_json::to_value(&movie).unwrap(),
        serde_json::to_value(recording(&mut db, "d", 1).unwrap()).unwrap()
    );
    assert_eq!(movie.attacker_models["player_1"], expected);
    let public = serde_json::to_string(&movie).unwrap();
    assert!(!public.contains("private-inventory-id"));
    assert!(!public.contains("retired-evaluator"));
    assert!(!public.contains("retired-tariff"));
    // Legacy deployments may still have the invader's frozen base for revenge.
    db.execute(
        "UPDATE raid_replays SET deployment=deployment-'attacker_models'",
        &[],
    )
    .unwrap();
    assert!(
        recording(&mut db, "d", 1)
            .unwrap()
            .attacker_models
            .is_empty()
    );
    let mut guard = combat.defs[&2001].clone();
    guard.model = expected.into();
    let snapshot = serde_json::json!({"opponent":{"upgraded_guards":{"2001":guard}}});
    db.execute(
        "UPDATE raid_results SET counter_snapshot=$1",
        params![snapshot.to_string()],
    )
    .unwrap();
    assert_eq!(
        recording(&mut db, "d", 1).unwrap().attacker_models["player_1"],
        expected
    );
    db.execute(
        "UPDATE raid_replays SET deployment=deployment || '{\"attacker_models\":{}}'::jsonb",
        &[],
    )
    .unwrap();
    assert!(
        recording(&mut db, "d", 1)
            .unwrap()
            .attacker_models
            .is_empty()
    );

    // Regression: the 6 December archive had twelve maxed snipers, no
    // revenge snapshot and a different scene digest from today's client.
    db.execute("UPDATE raid_results SET counter_snapshot=NULL", &[])
        .unwrap();
    let mut sniper = battle.units[0].clone();
    sniper.id = 2017;
    sniper.hp = 1;
    sniper.hp_max = 5;
    sniper.attack = 6;
    sniper.distance = 6;
    sniper.speed = 3;
    let mut units: Vec<_> = (1..=12)
        .map(|i| {
            let mut u = sniper.clone();
            u.uid = format!("player_{i}");
            u
        })
        .collect();
    let mut opponent = sniper.clone();
    opponent.enemy = true;
    opponent.uid = "guard".into();
    units.push(opponent);
    for seed in LEGACY_PACKS {
        db.execute("UPDATE raid_replays SET deployment=jsonb_build_object('units',$1::text::jsonb),scene_seed=$2",
            params![serde_json::to_string(&units).unwrap(),seed]).unwrap();
        let movie = recording(&mut db, "d", 1).unwrap();
        assert_eq!(movie.attacker_models.len(), 12);
        assert!(movie.units.iter().all(|u| u.profile.is_none()));
        assert!(
            movie
                .attacker_models
                .values()
                .all(|m| m == "bs_units_052_newsniper_03")
        );
        assert!(!movie.attacker_models.contains_key("guard"));
    }
    db.execute(
        "UPDATE raid_replays SET deployment=deployment || '{\"attacker_models\":{}}'::jsonb",
        &[],
    )
    .unwrap();
    assert!(
        recording(&mut db, "d", 1)
            .unwrap()
            .attacker_models
            .is_empty()
    );
    db.execute(
        "UPDATE raid_replays SET deployment=deployment-'attacker_models',scene_seed='unknown'",
        &[],
    )
    .unwrap();
    assert!(
        recording(&mut db, "d", 1)
            .unwrap()
            .attacker_models
            .is_empty()
    );
    sniper.attack = 5;
    assert_eq!(legacy_model(&sniper), Some("bs_units_052_newsniper_02"));
    sniper.speed = 4;
    assert_eq!(legacy_model(&sniper), None);
}
