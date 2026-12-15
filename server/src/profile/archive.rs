//! Optional checkpointing of already applied receipts. Only server-owned
//! profiles at home are eligible. Unknown action kinds always stay live.
use super::{journal, write_state};
use crate::{Error, Result, db, params};
use postgres::{Client, Transaction};
use std::collections::{HashMap, HashSet};
use warzone_app_client::{
    Scene,
    action_history::ActionHistory,
    production::{Action, State},
    save::digest,
};

pub const SCHEMA: &str = include_str!("../db/profile_archive.sql");
pub const INTERVAL: u64 = 512;
const RECENT: usize = 256;

fn ordered(state: &State) -> bool {
    let mut last = 0;
    state.actions.iter().all(|a| {
        let ok = a.sequence > last && a.sequence <= state.revision;
        last = a.sequence;
        ok
    })
}

fn eligible(state: &State) -> bool {
    state.mission.is_none()
        && !state.mission_paused()
        && state
            .systems
            .as_ref()
            .is_some_and(|s| s.applied_action_revision == state.revision)
        && state.actions.len() >= INTERVAL as usize
}

fn ordinary(a: &Action) -> bool {
    a.shop.is_none() && a.quest_events_pending.is_empty() && !a.gains.contains_key("realMoney")
}

// Preserve entity ordering, the latest event for each entity, all proof of
// unlocks, payments, grants, casualties and the turn confirming each bonus.
pub(super) fn removable(state: &State) -> HashSet<u64> {
    let mut keep = HashSet::new();
    let mut last = HashMap::new();
    let mut bonus_turns = HashSet::new();
    for a in &state.actions {
        if a.kind == "production_resource_topup" {
            keep.insert(a.sequence.saturating_add(1));
        }
        if state.entities.contains_key(&a.uid) && last.insert(a.uid.as_str(), a.sequence).is_none()
        {
            keep.insert(a.sequence);
        }
        if matches!(
            a.kind.as_str(),
            "mission_destroy_bonus" | "mission_destroy_bonus_v2" | "mission_move_bonus"
        ) && let Some(src) = &a.source
        {
            bonus_turns.insert((src.uid.as_str(), a.at));
        }
    }
    keep.extend(last.into_values());
    let mut remove = HashSet::new();
    let mut cycles = HashMap::<&str, (&Action, Option<&Action>)>::new();
    for a in state
        .actions
        .iter()
        .take(state.actions.len().saturating_sub(RECENT))
    {
        let uid = a.uid.as_str();
        if keep.contains(&a.sequence) || !ordinary(a) {
            cycles.remove(uid);
            continue;
        }
        match a.kind.as_str() {
            "world_move" | "world_rotate" | "mission_pause" | "mission_resume"
            | "mission_return" | "mission_cancel"
                if a.source.is_none() && a.gains.is_empty() && a.entropy.is_empty() =>
            {
                remove.insert(a.sequence);
            }
            "mission_action" if a.source.is_none() && !bonus_turns.contains(&(uid, a.at)) => {
                remove.insert(a.sequence);
            }
            // Only archive a complete uninterrupted resource cycle. Shortfalls,
            // speedups, cancellations and unfinished gathers keep their origins.
            "start" if a.source.is_none() => {
                cycles.insert(uid, (a, None));
            }
            "gather_resource" => {
                if let Some((start, None)) = cycles.remove(uid)
                    && start.recipe == a.recipe
                    && a.source
                        .as_ref()
                        .is_some_and(|s| s.uid == a.uid && s.started == start.at)
                {
                    cycles.insert(uid, (start, Some(a)));
                }
            }
            "collect" => {
                if let Some((start, gather)) = cycles.remove(uid)
                    && start.recipe == a.recipe
                {
                    remove.insert(start.sequence);
                    if let Some(gather) = gather {
                        remove.insert(gather.sequence);
                    }
                    remove.insert(a.sequence);
                }
            }
            _ => {
                cycles.remove(uid);
            }
        }
    }
    remove
}

fn merge(active: &ActionHistory, archived: &[Action]) -> Result<ActionHistory> {
    let mut merged = ActionHistory::default();
    let mut old = archived.iter().peekable();
    for a in active {
        while old.peek().is_some_and(|x| x.sequence < a.sequence) {
            merged.push(old.next().unwrap().clone());
        }
        if old.peek().is_some_and(|x| x.sequence == a.sequence) {
            return Err(Error::internal("Duplicate action in archive"));
        }
        merged.push(a.clone());
    }
    merged.extend(old.cloned());
    Ok(merged)
}

struct Plan {
    live: ActionHistory,
    archived: String,
    hash: String,
}

fn plan(scene: &Scene, state: &State) -> Result<Option<Plan>> {
    if !eligible(state) || !ordered(state) {
        return Ok(None);
    }
    let remove = removable(state);
    if remove.is_empty() {
        return Ok(None);
    }
    state.validate(scene).map_err(Error::internal)?;
    let mut next = state.clone();
    next.actions = state
        .actions
        .iter()
        .filter(|a| !remove.contains(&a.sequence))
        .cloned()
        .collect();
    if next.validate(scene).is_err() {
        // A new rule may need more evidence. Keep the validated original intact.
        eprintln!("Profile archive skipped because the shortened history failed validation");
        return Ok(None);
    }
    let removed = state
        .actions
        .iter()
        .filter(|a| remove.contains(&a.sequence))
        .collect::<Vec<_>>();
    let archived = serde_json::to_string(&removed)?;
    let roundtrip: Vec<Action> = serde_json::from_str(&archived)?;
    if !roundtrip.iter().eq(removed) {
        return Err(Error::internal("Profile archive round trip failed"));
    }
    drop(roundtrip);
    Ok(Some(Plan {
        live: next.actions,
        archived,
        hash: digest(&serde_json::to_vec(&state.actions)?),
    }))
}

fn store(
    tx: &mut Transaction<'_>,
    account: &str,
    revision: i64,
    state: &mut State,
    plan: Plan,
    previous: Option<i64>,
) -> Result<()> {
    let backup = previous
        .is_none()
        .then(|| serde_json::to_string(&state))
        .transpose()?;
    let through = i64::try_from(state.revision).map_err(Error::internal)?;
    tx.execute("INSERT INTO profile_action_archive
        (account_id, revision, through_sequence, scene_seed, actions, checkpoint_hash, original_state, previous_revision)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
        params![account, revision, through,state.seed_sha256,plan.archived,plan.hash,backup,previous])?;
    state.actions = plan.live;
    Ok(())
}

fn latest(tx: &mut Transaction<'_>, account: &str) -> Result<Option<(i64, i64)>> {
    let Some(row) = tx.query_opt(
        "SELECT revision,through_sequence FROM profile_action_archive
        WHERE account_id=$1 AND NOT restored ORDER BY revision DESC LIMIT 1",
        params![account],
    )?
    else {
        return Ok(None);
    };
    Ok(Some((row.try_get(0)?, row.try_get(1)?)))
}

fn due(state: &State, last: Option<(i64, i64)>) -> bool {
    last.is_none_or(|(_, n)| state.revision.saturating_sub(n as u64) >= INTERVAL)
}

/// Caller holds the account lock and writes the new state in this transaction.
pub fn checkpoint(
    tx: &mut Transaction<'_>,
    account: &str,
    revision: u64,
    scene: &Scene,
    state: &mut State,
) -> Result<bool> {
    if !eligible(state) {
        return Ok(false);
    }
    let last = latest(tx, account)?;
    if !due(state, last)
        || tx
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM active_raids WHERE attacker=$1 OR defender=$1)",
                params![account],
            )?
            .try_get::<_, bool>(0)?
    {
        return Ok(false);
    }
    let Some(plan) = plan(scene, state)? else {
        return Ok(false);
    };
    store(
        tx,
        account,
        i64::try_from(revision).map_err(Error::internal)?,
        state,
        plan,
        last.map(|(revision, _)| revision),
    )?;
    Ok(true)
}

// Reverse every checkpoint against today's live profile. Later purchases,
// progress and rewards survive a rollback. Never replay actions as commands.
fn restore(
    tx: &mut Transaction<'_>,
    account: &str,
    scene: &Scene,
    state: &mut State,
) -> Result<bool> {
    let rows = tx.query(
        "SELECT revision,through_sequence,scene_seed,checkpoint_hash,previous_revision FROM profile_action_archive
         WHERE account_id=$1 AND NOT restored ORDER BY revision DESC",
        params![account],
    )?;
    if rows.is_empty() {
        return Ok(false);
    }
    let mut previous = Some(rows[0].try_get::<_, i64>(0)?);
    let mut upper_bound = None;
    for row in rows {
        let revision: i64 = row.try_get(0)?;
        let through: i64 = row.try_get(1)?;
        if previous != Some(revision)
            || upper_bound.is_some_and(|limit| through >= limit)
            || row.try_get::<_, &str>(2)? != state.seed_sha256
            || through < 0
            || through as u64 > state.revision
        {
            return Err(Error::internal("Incompatible archive checkpoint"));
        }
        previous = row.try_get(4)?;
        upper_bound = Some(through);
        let batch = tx.query_one(
            "SELECT actions FROM profile_action_archive WHERE account_id=$1 AND revision=$2",
            params![account, revision],
        )?;
        let old: Vec<Action> = serde_json::from_str(batch.try_get(0)?)?;
        if old.last().is_none_or(|a| a.sequence > through as u64) {
            return Err(Error::internal("Invalid archive range"));
        }
        state.actions = merge(&state.actions, &old)?;
        let prefix: Vec<_> = state
            .actions
            .iter()
            .take_while(|a| a.sequence <= through as u64)
            .collect();
        if !ordered(state) || digest(&serde_json::to_vec(&prefix)?) != row.try_get::<_, &str>(3)? {
            return Err(Error::internal("Profile archive checksum mismatch"));
        }
    }
    if previous.is_some() {
        return Err(Error::internal("Incomplete profile archive"));
    }
    state.validate(scene).map_err(Error::internal)?;
    tx.execute(
        "UPDATE profile_action_archive SET restored=TRUE WHERE account_id=$1 AND NOT restored",
        params![account],
    )?;
    Ok(true)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Preview,
    Apply,
    Restore,
}

#[derive(Default, serde::Serialize)]
pub struct Report {
    scanned: usize,
    skipped_busy: usize,
    skipped_incompatible: usize,
    changed: usize,
    actions_moved: usize,
    before_bytes: usize,
    after_bytes: usize,
}

pub fn run(db: &mut Client, scene: &Scene, seed: &str, mode: Mode) -> Result<Report> {
    let mut report = Report::default();
    let exists: bool = db
        .query_one(
            "SELECT to_regclass('profile_action_archive') IS NOT NULL",
            &[],
        )?
        .try_get(0)?;
    if mode == Mode::Restore && !exists {
        return Ok(report);
    }
    let mut cursor = String::new();
    loop {
        let mut tx = db
            .build_transaction()
            .read_only(mode == Mode::Preview)
            .start()?;
        let Some(row) = tx.query_opt(
            "SELECT account_id FROM game_profiles p WHERE account_id>$1
            AND NOT EXISTS (SELECT 1 FROM pvp_bots b WHERE b.account_id=p.account_id)
            ORDER BY account_id LIMIT 1",
            params![cursor],
        )?
        else {
            break;
        };
        cursor = row.try_get(0)?;
        report.scanned += 1;
        if mode != Mode::Preview {
            db::lock_account(&mut tx, &cursor)?;
        }
        let Some(row) = tx.query_opt(
            "SELECT revision,state,raid_history,raid_progress,
            EXISTS(SELECT 1 FROM active_raids WHERE attacker=$1 OR defender=$1)
            FROM game_profiles WHERE account_id=$1",
            params![cursor],
        )?
        else {
            continue;
        };
        if row.try_get::<_, bool>(4)? {
            report.skipped_busy += 1;
            continue;
        }
        let mut state = journal::decode(row.try_get(1)?, row.try_get(2)?, row.try_get(3)?)?;
        let revision: i64 = row.try_get(0)?;
        drop(row);
        if state.seed_sha256 != seed || !ordered(&state) {
            report.skipped_incompatible += 1;
            continue;
        }
        if state.mission.is_some() || state.mission_paused() {
            report.skipped_busy += 1;
            continue;
        }
        let next = revision
            .checked_add(1)
            .ok_or_else(|| Error::internal("Profile revision overflow"))?;
        let before = state.actions.len();
        let size = serde_json::to_vec(&state)?.len();
        let changed = match mode {
            Mode::Preview => {
                if (!exists || due(&state, latest(&mut tx, &cursor)?))
                    && let Some(batch) = plan(scene, &state)?
                {
                    state.actions = batch.live;
                    true
                } else {
                    false
                }
            }
            Mode::Apply => checkpoint(
                &mut tx,
                &cursor,
                u64::try_from(next).map_err(Error::internal)?,
                scene,
                &mut state,
            )?,
            Mode::Restore => restore(&mut tx, &cursor, scene, &mut state)?,
        };
        if changed {
            report.changed += 1;
            report.actions_moved += before.abs_diff(state.actions.len());
            report.before_bytes += size;
            report.after_bytes += serde_json::to_vec(&state)?.len();
            if mode != Mode::Preview {
                write_state(
                    &mut tx,
                    &cursor,
                    u64::try_from(next).map_err(Error::internal)?,
                    &state,
                )?;
                // Discard the cached response for the old external revision. A stale
                // retry must reload the profile before it can issue another command.
                tx.execute(
                    "DELETE FROM profile_action_receipts WHERE account_id=$1",
                    params![cursor],
                )?;
            }
        }
        tx.commit()?;
    }
    Ok(report)
}
