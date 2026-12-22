//! Closed v2 events are write-only for gameplay. Each block contains exactly
//! one new sequence range. PostgreSQL compresses the text in TOAST. Existing
//! blocks, including the offline import backup, are never updated or fetched.
use crate::{Error, Result, params};
use postgres::Transaction;
use warzone_app_client::{Scene, production::State};

pub const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS profile_event_blocks (
        account_id TEXT NOT NULL REFERENCES accounts(id),
        revision BIGINT NOT NULL,
        after_sequence BIGINT NOT NULL,
        through_sequence BIGINT NOT NULL,
        scene_seed TEXT NOT NULL,
        events TEXT NOT NULL,
        PRIMARY KEY (account_id,revision),
        CHECK (after_sequence>=0 AND through_sequence>after_sequence)
    )";

pub fn write(
    tx: &mut Transaction<'_>,
    account: &str,
    revision: u64,
    scene: &Scene,
    state: &mut State,
) -> Result<bool> {
    if !state.checkpoint_due()
        || state.mission.is_some()
        || state.mission_paused()
        || !state
            .systems
            .as_ref()
            .is_some_and(|s| s.applied_action_revision == state.revision)
    {
        return Ok(false);
    }
    let from = state.facts.as_ref().unwrap().through;
    let mut next = state.clone();
    next.fold_profile(scene, 32).map_err(Error::internal)?;
    let to = next.facts.as_ref().unwrap().through;
    if to <= from {
        return Ok(false);
    }
    let pending = state
        .actions
        .iter()
        .filter(|a| a.sequence > from && a.sequence <= to)
        .collect::<Vec<_>>();
    if pending.len() as u64 != to - from {
        return Err(Error::internal("Incomplete profile event range"));
    }
    let data = serde_json::to_string(&pending)?;
    let seq = |n| i64::try_from(n).map_err(Error::internal);
    tx.execute("INSERT INTO profile_event_blocks(account_id, revision, after_sequence, through_sequence, scene_seed, events) VALUES ($1,$2,$3,$4,$5,$6)",
        params![account,seq(revision)?,seq(from)?,seq(to)?,state.seed_sha256,data])?;
    *state = next;
    Ok(true)
}
