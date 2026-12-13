//! Private archive. The caller holds the attacker's lock and commits the profile,
//! replay steps and settlement together.
use crate::{Error, Result, params};
use postgres::Transaction;
use warzone_app_client::{
    battle::{Battle, Mission, RaidDefenceReport, VisualEvent},
    mission::Command,
    online_delta::JsonDelta,
};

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
        deployment: &Battle,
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
                serde_json::to_string(deployment)?,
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
