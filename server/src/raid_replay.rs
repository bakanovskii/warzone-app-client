//! Private archive. The caller holds the attacker's lock and commits the profile,
//! replay steps and settlement together.
use crate::{Error, Result, params};
use postgres::Transaction;
use warzone_app_client::{
    battle::{Battle, Mission, VisualEvent},
    mission::Command,
    online_delta::JsonDelta,
};

pub struct Recorder<'a> {
    pub attacker: &'a str,
    pub now_ms: i64,
    pub rules: &'a str,
}

impl Recorder<'_> {
    pub fn start(
        &self,
        tx: &mut Transaction<'_>,
        defender: &str,
        mission: &Mission,
        deployment: &Battle,
        seed: &str,
    ) -> Result<()> {
        let row = tx.query_one(
            "INSERT INTO raid_replays
         (attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment)
         VALUES ($1,$2,$3,1,$4,$5,$6::text::jsonb,$7::text::jsonb) RETURNING battle_id",
            params![
                self.attacker,
                defender,
                self.now_ms,
                self.rules,
                seed,
                serde_json::to_string(mission)?,
                serde_json::to_string(deployment)?
            ],
        )?;
        tx.query_one(
            "UPDATE active_raids SET battle_id=$3 WHERE attacker=$1 AND defender=$2
         AND battle_id IS NULL RETURNING battle_id",
            params![self.attacker, defender, row.try_get::<_, i64>(0)?],
        )?;
        Ok(())
    }

    pub fn append(
        &self,
        tx: &mut Transaction<'_>,
        revision: u64,
        command: &Command,
        before: &Battle,
        after: &Battle,
        events: &[VisualEvent],
    ) -> Result<()> {
        let row = tx.query_one(
            "SELECT battle_id FROM active_raids WHERE attacker=$1",
            params![self.attacker],
        )?;
        // Raids already in combat at migration time have no original deployment.
        let Some(id) = row.try_get::<_, Option<i64>>(0)? else {
            return Ok(());
        };
        let delta = JsonDelta::between(
            &serde_json::to_value(before)?,
            &serde_json::to_value(after)?,
        );
        tx.execute(
            "INSERT INTO raid_replay_steps
         (battle_id,revision,committed_ms,rules_version,command,events,battle_delta)
         VALUES ($1,$2,$3,$4,$5::text::jsonb,$6::text::jsonb,$7::text::jsonb)",
            params![
                id,
                i64::try_from(revision).map_err(Error::internal)?,
                self.now_ms,
                self.rules,
                serde_json::to_string(command)?,
                serde_json::to_string(events)?,
                delta.as_ref().map(serde_json::to_string).transpose()?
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
        "UPDATE raid_replays b SET result_id=$2,attacker_honor_delta=$3
         FROM active_raids a WHERE a.attacker=$1 AND b.battle_id=a.battle_id",
        params![attacker, result, honor_delta],
    )?;
    Ok(())
}
