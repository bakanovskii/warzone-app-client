//! The rollout percentage is applied only once, when a bot-base raid starts.
use crate::{Error, Result, params};
use postgres::GenericClient;
use std::sync::Arc;
use warzone_app_client::battle::{Mission, RaidSiegeModel};

pub const RULES: &str = "rule-based";
pub const MINI_SIEGE: &str = "siege-mini-v2-puct24";

pub fn model() -> Result<Arc<RaidSiegeModel>> {
    RaidSiegeModel::from_checkpoints(
        include_bytes!("../../models/siege-mini-v2/value.json"),
        include_bytes!("../../models/siege-mini-v2/policy.json"),
        include_bytes!("../../models/siege-mini-v2/plan.json"),
    )
    .map(Arc::new)
    .map_err(Error::internal)
}

fn choose(percent: u8, bot: bool, bucket: u8) -> &'static str {
    if bot && bucket < percent {
        MINI_SIEGE
    } else {
        RULES
    }
}

pub fn at_start(db: &mut impl GenericClient, defender: &str, percent: u8) -> Result<&'static str> {
    if percent == 0 {
        return Ok(RULES);
    }
    let bot: bool = db
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$1)",
            params![defender],
        )?
        .try_get(0)?;
    if !bot {
        return Ok(RULES);
    }
    // Reject the incomplete final hundred to give every bucket the same weight.
    let bucket = loop {
        let word = getrandom::u32().map_err(Error::internal)?;
        if word < u32::MAX - u32::MAX % 100 {
            break (word % 100) as u8;
        }
    };
    Ok(choose(percent, bot, bucket))
}

pub struct Combat {
    pub defender: String,
    pub mission: Mission,
    pub memory: Option<serde_json::Value>,
    pub version: i64,
}

pub fn current_combat(db: &mut impl GenericClient, account: &str) -> Result<Option<Combat>> {
    let row = db.query_opt(
        "SELECT a.defender,a.mission,
            CASE WHEN COALESCE(a.defence_ai,b.defence_ai)=$2 THEN COALESCE(a.defence_ai_memory,b.defence_ai_memory,'null'::jsonb)::text END,
            a.xmin::text::bigint
         FROM active_raids a LEFT JOIN raid_replays b ON a.defence_ai IS NULL AND a.battle_id=b.battle_id
         WHERE a.attacker=$1",
        params![account, MINI_SIEGE],
    )?;
    let Some(row) = row else {
        return Ok(None);
    };
    let mission: &str = row.try_get(1)?;
    let memory: Option<&str> = row.try_get(2)?;
    Ok(Some(Combat {
        defender: row.try_get(0)?,
        mission: serde_json::from_str(mission)?,
        memory: memory.map(serde_json::from_str).transpose()?,
        version: row.try_get(3)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot_enrolls_exactly_one_in_ten_bot_buckets() {
        assert_eq!(
            (0..100)
                .filter(|&bucket| choose(10, true, bucket) == MINI_SIEGE)
                .count(),
            10
        );
        assert!((0..100).all(|bucket| choose(10, false, bucket) == RULES));
        assert!((0..100).all(|bucket| choose(0, true, bucket) == RULES));
        assert!(model().is_ok());
    }
}
