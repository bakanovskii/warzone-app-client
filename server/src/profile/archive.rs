//! Offline recovery for databases predating the v2 cutover. Only server-owned
//! profiles at home are eligible. Unknown action kinds always stay live.
use super::{journal, write_state};
use crate::{Error, Result, db, params};
use postgres::{Client, Transaction};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{BufWriter, Write};
use warzone_app_client::{
    Scene,
    action_history::ActionHistory,
    online::RAID_ID,
    production::{Action, State},
    pvp::RESOURCES,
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

// The active raid validates its wallet against these receipts. After settlement
// the wallet and achievements already include the gains. The same kind is also
// used for randomized drops, which retain their source and entropy.
fn ordinary_loot(a: &Action, start: &Action) -> bool {
    a.recipe == RAID_ID
        && a.uid == start.uid
        && a.at >= start.at
        && a.source.is_none()
        && a.at_ms.is_none()
        && a.entropy.is_empty()
        && ordinary(a)
        && !a.gains.is_empty()
        && a.gains.iter().all(|(key, count)| {
            RESOURCES.contains(&key.as_str()) && (1..=i32::MAX as i64).contains(count)
        })
}

// Keep both ends of a settled raid. Only a strictly adjacent preview and
// cancellation without payment, RNG, deployment or rewards may lose its opening.
// Leave old NPC missions, partial raids and nonstandard grants untouched.
fn closed_raid_receipts(state: &State) -> HashSet<u64> {
    let mut archived = HashSet::new();
    // A loss consumes exactly one deployment from the same raid. Keep that
    // pair even after healing, and even when the loss is in the protected tail.
    let losses: HashSet<_> = state
        .actions
        .iter()
        .filter(|a| a.kind == "mission_casualty")
        .filter_map(|a| {
            a.source
                .as_ref()
                .map(|src| (src.uid.as_str(), a.uid.as_str()))
        })
        .collect();
    let mut opened = None;
    let mut pending = Vec::new();
    for a in state
        .actions
        .iter()
        .take(state.actions.len().saturating_sub(RECENT))
    {
        match a.kind.as_str() {
            "mission_open" => {
                pending.clear();
                opened = (a.recipe == RAID_ID
                    && a.uid == format!("mission-{RAID_ID}-{}", a.sequence))
                .then_some(a);
            }
            "mission_deploy" => {
                if let (Some(start), Some(source)) = (opened, &a.source)
                    && source.uid == start.uid
                    && source.started == start.at
                    && a.at >= start.at
                    && ordinary(a)
                    && a.at_ms.is_none()
                    && a.entropy.is_empty()
                    && a.gains.is_empty()
                    && !losses.contains(&(source.uid.as_str(), a.uid.as_str()))
                {
                    pending.push(a);
                }
            }
            "mission_move_bonus" => {
                if let (Some(start), Some(source)) = (opened, &a.source)
                    && source.uid == start.uid
                    && source.started == start.at
                    && a.at >= start.at
                    && ordinary(a)
                    && a.at_ms.is_none()
                    && a.entropy.is_empty()
                    && a.gains.len() == 1
                    && a.gains.get("exp") == Some(&1)
                    && !state.entities.contains_key(&a.uid)
                {
                    pending.push(a);
                }
            }
            "pvp_loot" if opened.is_some_and(|start| ordinary_loot(a, start)) => pending.push(a),
            "mission_win" | "mission_defeat" => {
                if a.recipe == RAID_ID && opened.is_some_and(|start| start.uid == a.uid) {
                    archived.extend(
                        pending
                            .drain(..)
                            .filter(|r| r.at <= a.at)
                            .map(|r| r.sequence),
                    );
                }
                opened = None;
            }
            "mission_cancel" => {
                if let Some(start) = opened.take()
                    && start.sequence.checked_add(1) == Some(a.sequence)
                    && a.recipe == RAID_ID
                    && a.uid == start.uid
                    && a.at >= start.at
                    && [start, a].iter().all(|v| {
                        ordinary(v)
                            && v.source.is_none()
                            && v.at_ms.is_none()
                            && v.entropy.is_empty()
                            && v.gains.is_empty()
                    })
                {
                    archived.insert(start.sequence);
                }
            }
            "mission_return" | "pvp_retreat" => opened = None,
            _ => {}
        }
    }
    archived
}

// Preserve entity ordering, the latest event for each entity, all proof of
// unlocks, payments, casualties and the turn confirming each live bonus.
pub(super) fn removable(state: &State, scene: &Scene) -> HashSet<u64> {
    let mut remove = closed_raid_receipts(state);
    let mut keep = HashSet::new();
    let mut last = HashMap::new();
    let mut bonus_turns = HashSet::new();
    // The last subsecond callback is also the clock floor. Preserve a
    // witness for each native reader generation that could otherwise vanish.
    let mut precise = None;
    let mut loot = None;
    let mut movement = None;
    let mut gather = None;
    for a in &state.actions {
        if a.at_ms.is_some() {
            precise = Some(a.sequence);
        }
        match a.kind.as_str() {
            "pvp_loot" => loot = Some(a.sequence),
            "mission_move_bonus" => movement = Some(a.sequence),
            "gather_material" | "gather_resource" => gather = Some(a.sequence),
            _ => {}
        }
        if a.kind == "production_resource_topup" {
            keep.insert(a.sequence.saturating_add(1));
        }
        if state.entities.contains_key(&a.uid) && last.insert(a.uid.as_str(), a.sequence).is_none()
        {
            keep.insert(a.sequence);
        }
    }
    keep.extend(last.into_values());
    keep.extend(precise);
    keep.extend(loot);
    keep.extend(movement);
    keep.extend(gather);
    remove.retain(|sequence| !keep.contains(sequence));
    for a in state.actions.iter().filter(|a| {
        matches!(
            a.kind.as_str(),
            "mission_destroy_bonus" | "mission_destroy_bonus_v2" | "mission_move_bonus"
        )
    }) {
        if let Some(src) = &a.source
            && !remove.contains(&a.sequence)
        {
            bonus_turns.insert((src.uid.as_str(), a.at));
        }
    }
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
            "mission_action"
                if a.source.is_none()
                    && a.gains.is_empty()
                    && a.entropy.is_empty()
                    && !bonus_turns.contains(&(uid, a.at)) =>
            {
                remove.insert(a.sequence);
            }
            // Only close complete, uninterrupted resource or material cycles.
            // Unit training, speedups, shortfalls and cancellations keep their origins.
            "workshop_start"
                if a.source.is_none()
                    && scene
                        .workshop
                        .as_ref()
                        .and_then(|w| w.recipes.get(&a.recipe))
                        .is_some_and(|r| !r.unit()) =>
            {
                cycles.insert(uid, (a, None));
            }
            "start" if a.source.is_none() => {
                cycles.insert(uid, (a, None));
            }
            "gather_resource" | "gather_material" => {
                if let Some((start, None)) = cycles.remove(uid)
                    && (start.kind == "workshop_start") == (a.kind == "gather_material")
                    && start.at <= a.at
                    && start.recipe == a.recipe
                    && a.source
                        .as_ref()
                        .is_some_and(|s| s.uid == a.uid && s.started == start.at)
                {
                    cycles.insert(uid, (start, Some(a)));
                }
            }
            "collect" | "workshop_collect" => {
                if let Some((start, gather)) = cycles.remove(uid)
                    && (start.kind == "workshop_start") == (a.kind == "workshop_collect")
                    && a.source.is_none()
                    && gather.unwrap_or(start).at <= a.at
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

// Keep the exact existing checksum (including JSON array framing) without
// allocating another profile-sized Vec during checkpointing or rollback.
fn json_digest(value: &impl serde::Serialize) -> Result<String> {
    let mut hash = Sha256::new();
    {
        let mut writer = BufWriter::with_capacity(32 * 1024, &mut hash);
        serde_json::to_writer(&mut writer, value)?;
        writer.flush().map_err(Error::internal)?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn plan(scene: &Scene, state: &State) -> Result<Option<Plan>> {
    if !eligible(state) || !ordered(state) {
        return Ok(None);
    }
    let remove = removable(state, scene);
    if remove.is_empty() {
        return Ok(None);
    }
    state.validate(scene).map_err(Error::internal)?;
    // Clone only the changed suffix. The preceding sealed blocks and their
    // indexes are already immutable, including on the validation path.
    let first = state
        .actions
        .iter()
        .position(|a| remove.contains(&a.sequence))
        .ok_or_else(|| Error::internal("No matching action to archive"))?;
    let mut next = state.clone();
    next.actions.truncate(first);
    next.actions.extend(
        state
            .actions
            .since(first)
            .filter(|a| !remove.contains(&a.sequence))
            .cloned(),
    );
    if next.validate(scene).is_err() {
        // A new rule may need more evidence. Keep the validated original intact.
        eprintln!("Profile archive skipped because the shortened history failed validation");
        return Ok(None);
    }
    let removed = state
        .actions
        .since(first)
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
        hash: json_digest(&state.actions)?,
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
#[cfg(test)]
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
        if !ordered(state) || json_digest(&prefix)? != row.try_get::<_, &str>(3)? {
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
    invalid_profiles: usize,
    changed: usize,
    actions_moved: usize,
    before_bytes: usize,
    after_bytes: usize,
}

// The batch worker speculates on a snapshot. Acquire the same advisory
// lock as a player command only when there is a plan worth publishing.
// Recheck in a new READ COMMITTED statement after obtaining the lock.
pub(super) fn idle_unchanged(
    tx: &mut Transaction<'_>,
    account: &str,
    revision: i64,
    stamp: i64,
) -> Result<bool> {
    let acquired: bool = tx
        .query_one(
            "SELECT pg_try_advisory_xact_lock(hashtextextended($1, 2))",
            params![account],
        )?
        .try_get(0)?;
    if !acquired {
        return Ok(false);
    }
    Ok(tx
        .query_opt(
            "SELECT 1 FROM game_profiles
         WHERE account_id=$1 AND revision=$2 AND xmin::text::bigint=$3
           AND NOT EXISTS (SELECT FROM active_raids WHERE attacker=$1 OR defender=$1)
           AND NOT EXISTS (SELECT FROM player_presence WHERE account_id=$1 AND expires_ms>$4)
           AND NOT EXISTS (SELECT FROM pvp_bots WHERE account_id=$1)
         FOR UPDATE SKIP LOCKED",
            params![account, revision, stamp, super::clock()],
        )?
        .is_some())
}

fn json_size(value: &impl serde::Serialize) -> Result<usize> {
    #[derive(Default)]
    struct Size(usize);
    impl Write for Size {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Size::default();
    serde_json::to_writer(&mut counter, value)?;
    Ok(counter.0)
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
        if mode == Mode::Restore {
            db::lock_account(&mut tx, &cursor)?;
        }
        let Some(row) = tx.query_opt(
            "SELECT revision,state,raid_history,raid_progress,
            EXISTS(SELECT 1 FROM active_raids WHERE attacker=$1 OR defender=$1)
            OR ($2 AND EXISTS(SELECT FROM player_presence WHERE account_id=$1 AND expires_ms>$3)),
            raid_history_revision,xmin::text::bigint
            FROM game_profiles WHERE account_id=$1",
            params![cursor, mode != Mode::Restore, super::clock()],
        )?
        else {
            continue;
        };
        if row.try_get::<_, bool>(4)? {
            report.skipped_busy += 1;
            continue;
        }
        let (mut state, boundary) = journal::decode_checkpoint(
            row.try_get(1)?,
            row.try_get(2)?,
            row.try_get(3)?,
            row.try_get(5)?,
        )?;
        let revision: i64 = row.try_get(0)?;
        let stamp: i64 = row.try_get(6)?;
        drop(row);
        if state.profile_migrated() || state.seed_sha256 != seed || !ordered(&state) {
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
        let previous = boundary
            .filter(|_| mode == Mode::Apply)
            .map(|_| state.actions.clone());
        let size;
        if mode == Mode::Restore {
            size = json_size(&state)?;
            if !restore(&mut tx, &cursor, scene, &mut state)? {
                continue;
            }
        } else {
            let last = if exists {
                latest(&mut tx, &cursor)?
            } else {
                None
            };
            if !due(&state, last) {
                continue;
            }
            // Preview the entire candidate set, including incompatible test
            // saves. Actual publication still fails closed on invalid input.
            if mode == Mode::Preview && eligible(&state) && state.validate(scene).is_err() {
                report.invalid_profiles += 1;
                continue;
            }
            let Some(batch) = plan(scene, &state)? else {
                continue;
            };
            size = json_size(&state)?;
            if mode == Mode::Preview {
                // Exercise restoration without inserting archive rows or
                // changing revisions. Equality includes every original receipt.
                let old: Vec<Action> = serde_json::from_str(&batch.archived)?;
                if merge(&batch.live, &old)? != state.actions {
                    return Err(Error::internal("Archive preview could not restore history"));
                }
                state.actions = batch.live;
            } else {
                if !idle_unchanged(&mut tx, &cursor, revision, stamp)?
                    || latest(&mut tx, &cursor)? != last
                {
                    report.skipped_busy += 1;
                    continue;
                }
                store(&mut tx, &cursor, next, &mut state, batch, last.map(|v| v.0))?;
            }
        }
        if mode != Mode::Preview {
            let revision = u64::try_from(next).map_err(Error::internal)?;
            if let Some(previous) = previous {
                journal::write_with_history(
                    &mut tx, &cursor, revision, &previous, &mut state, boundary,
                )?;
            } else {
                write_state(&mut tx, &cursor, revision, &state)?;
            }
            // Discard the cached response for the old external revision. A stale
            // retry must reload the profile before it can issue another command.
            tx.execute(
                "DELETE FROM profile_action_receipts WHERE account_id=$1",
                params![cursor],
            )?;
        }
        tx.commit()?;
        report.changed += 1;
        report.actions_moved += before.abs_diff(state.actions.len());
        report.before_bytes += size;
        report.after_bytes += json_size(&state)?;
    }
    Ok(report)
}
