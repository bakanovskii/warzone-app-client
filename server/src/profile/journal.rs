//! Keep the historical part of a large profile journal out of raid writes.
use crate::{Error, Result, params};
use postgres::GenericClient;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use warzone_app_client::{
    action_history::ActionHistory,
    production::{Action, State},
};

const MIN_ACTIONS: usize = 1024;
// Charge serialized bytes, including history and live progress. Keep separate
// budgets so a busy raid with a long journal cannot evict every small base.
const MIB: usize = 1024 * 1024;
const SMALL_LIMIT: usize = 8 * MIB;
const ENTRY_LIMIT: usize = 32 * MIB;
const SMALL_BUDGET: usize = 16 * MIB;
const LARGE_BUDGET: usize = 48 * MIB;
const ENTRY_COUNT: usize = 16;

pub type Boundary = (i64, usize);

struct Cached {
    account: String,
    version: i64,
    state: State,
    history: Option<Boundary>,
    bytes: usize,
}

#[derive(Default)]
pub struct Cache {
    // The full state already owns the immutable action blocks. Keep its split
    // point with it, so a hit never depends on a second prefix cache.
    entries: Mutex<VecDeque<Arc<Cached>>>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl Cache {
    // Serialized bytes are used for cache eviction. They do not measure RSS.
    pub fn usage(&self) -> (usize, usize, u64, u64) {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        (
            entries.len(),
            entries.iter().map(|e| e.bytes).sum(),
            self.hits.swap(0, Ordering::Relaxed),
            self.misses.swap(0, Ordering::Relaxed),
        )
    }

    pub fn non_raid_mission(&self, account: &str) -> bool {
        self.entries
            .lock()
            .expect("profile cache")
            .iter()
            .find(|entry| entry.account == account)
            .and_then(|entry| entry.state.mission.as_ref())
            .is_some_and(|session| session.battle.mission != warzone_app_client::online::RAID)
    }

    fn get(&self, account: &str) -> Option<Arc<Cached>> {
        let mut entries = self.entries.lock().expect("profile cache");
        let index = entries.iter().position(|entry| entry.account == account)?;
        let entry = entries.remove(index)?;
        entries.push_front(entry.clone());
        Some(entry)
    }

    fn remember(
        &self,
        account: &str,
        version: i64,
        state: &State,
        history: Option<Boundary>,
        bytes: usize,
    ) {
        // Clone before locking and release evicted states after unlocking. A
        // single large drop can otherwise stall unrelated accounts for ms.
        let entry = (bytes <= ENTRY_LIMIT).then(|| {
            Arc::new(Cached {
                account: account.into(),
                version,
                state: state.clone(),
                history,
                bytes,
            })
        });
        let mut retired = Vec::new();
        let mut entries = self.entries.lock().expect("profile cache");
        if let Some(index) = entries.iter().position(|e| e.account == account) {
            retired.push(entries.remove(index).unwrap());
        }
        if let Some(entry) = entry {
            let small = bytes <= SMALL_LIMIT;
            let budget = if small { SMALL_BUDGET } else { LARGE_BUDGET };
            entries.push_front(entry);
            while entries
                .iter()
                .filter(|e| (e.bytes <= SMALL_LIMIT) == small)
                .map(|e| e.bytes)
                .sum::<usize>()
                > budget
            {
                let index = entries
                    .iter()
                    .rposition(|e| (e.bytes <= SMALL_LIMIT) == small)
                    .unwrap();
                retired.push(entries.remove(index).unwrap());
            }
            if entries.len() > ENTRY_COUNT {
                retired.push(entries.pop_back().unwrap());
            }
        }
        drop(entries);
        drop(retired);
    }

    /// The transaction ID must match on the next read, even after a rollback
    /// followed by a different write with the same logical revision.
    pub fn remember_write(
        &self,
        db: &mut impl GenericClient,
        account: &str,
        state: &State,
        history: Option<Boundary>,
    ) -> Result<()> {
        let row = db.query_one(
            "SELECT xmin::text::bigint,octet_length(state)+coalesce(octet_length(raid_history),0)+coalesce(octet_length(raid_progress),0)
             FROM game_profiles WHERE account_id=$1",
            params![account],
        )?;
        let bytes: i32 = row.try_get(1)?;
        self.remember(account, row.try_get(0)?, state, history, bytes as usize);
        Ok(())
    }
}

fn restore(state: &mut State, prefix: ActionHistory) {
    let tail = std::mem::replace(&mut state.actions, prefix);
    state.actions.extend(tail.iter().cloned());
}

#[derive(Serialize, Deserialize)]
struct Progress<T, U, V, W> {
    mission: T,
    resources: U,
    inventory: U,
    systems: V,
    actions: W,
    revision: u64,
    last_action_time: i64,
    selected: Option<String>,
    camera: [f64; 3],
}

fn restore_progress(state: &mut State, raw: &str) -> Result<()> {
    let progress: Progress<
        warzone_app_client::mission::Session,
        std::collections::BTreeMap<String, i64>,
        Option<warzone_app_client::systems::Systems>,
        Vec<Action>,
    > = serde_json::from_str(raw)?;
    state.mission = Some(progress.mission);
    state.resources = progress.resources;
    state.inventory = progress.inventory;
    state.systems = progress.systems;
    state.actions.extend(progress.actions);
    state.revision = progress.revision;
    state.last_action_time = progress.last_action_time;
    state.selected = progress.selected;
    state.camera = progress.camera;
    Ok(())
}

pub fn decode(raw: &str, history: Option<&str>, progress: Option<&str>) -> Result<State> {
    decode_checkpoint(raw, history, progress, None).map(|(state, _)| state)
}

pub fn decode_checkpoint(
    raw: &str,
    history: Option<&str>,
    progress: Option<&str>,
    version: Option<i64>,
) -> Result<(State, Option<Boundary>)> {
    let mut state: State = serde_json::from_str(raw)?;
    let boundary = if let Some(history) = history {
        let actions: ActionHistory = serde_json::from_str(history)?;
        let len = actions.len();
        restore(&mut state, actions);
        version.map(|revision| (revision, len))
    } else {
        None
    };
    if let Some(progress) = progress {
        restore_progress(&mut state, progress)?;
    }
    Ok((state, boundary))
}

pub struct Loaded {
    pub decode: Duration,
    pub revision: i64,
    pub version: i64,
    pub state: State,
    pub history: Option<Boundary>,
    pub needs_view: bool,
    pub progress_floor: Option<usize>,
}

pub fn load(db: &mut impl GenericClient, cache: &Cache, account: &str) -> Result<Option<Loaded>> {
    let cached = cache.get(account);
    let version = cached.as_ref().map(|entry| entry.version);
    let Some(row) = db.query_opt(
        "SELECT revision, xmin::text::bigint, view_state IS NULL, raid_history_revision,
                CASE WHEN xmin::text::bigint=$2 THEN NULL ELSE state END,
                CASE WHEN xmin::text::bigint=$2 THEN NULL ELSE raid_history END,
                CASE WHEN xmin::text::bigint=$2 THEN NULL ELSE raid_progress END,
                raid_progress_floor
         FROM game_profiles WHERE account_id=$1",
        params![account, version],
    )?
    else {
        return Ok(None);
    };
    let version = row.try_get(1)?;
    let (state, history, decode) = if let Some(raw) = row.try_get::<_, Option<&str>>(4)? {
        drop(cached);
        let start = Instant::now();
        let prefix: Option<&str> = row.try_get(5)?;
        let progress: Option<&str> = row.try_get(6)?;
        let bytes = raw.len() + prefix.map_or(0, str::len) + progress.map_or(0, str::len);
        let (state, history) = decode_checkpoint(raw, prefix, progress, row.try_get(3)?)?;
        let decode = start.elapsed();
        cache.remember(account, version, &state, history, bytes);
        cache.misses.fetch_add(1, Ordering::Relaxed);
        (state, history, decode)
    } else {
        let entry = cached.ok_or_else(|| Error::internal("Missing cached profile"))?;
        cache.hits.fetch_add(1, Ordering::Relaxed);
        (entry.state.clone(), entry.history, Duration::ZERO)
    };
    Ok(Some(Loaded {
        decode,
        revision: row.try_get(0)?,
        version,
        state,
        history,
        needs_view: row.try_get(2)?,
        progress_floor: row
            .try_get::<_, Option<i64>>(7)?
            .map(usize::try_from)
            .transpose()
            .map_err(Error::internal)?,
    }))
}

pub struct Checkpoint {
    pub timing: (Duration, Duration),
    pub history: Option<Boundary>,
}

/// Keep the archived prefix untouched between bounded checkpoints.
pub fn write(
    db: &mut impl GenericClient,
    account: &str,
    revision: u64,
    before: &State,
    state: &mut State,
    boundary: Option<Boundary>,
) -> Result<Checkpoint> {
    write_with_history(db, account, revision, &before.actions, state, boundary)
}

/// Opening a profile and operator checkpoints have no need to clone the
/// entire previous world. A cheap handle to the pre-update log is enough.
pub(super) fn write_with_history(
    db: &mut impl GenericClient,
    account: &str,
    revision: u64,
    previous: &ActionHistory,
    state: &mut State,
    boundary: Option<Boundary>,
) -> Result<Checkpoint> {
    const MAX_CHECKPOINT_TAIL: usize = 512;
    let shared = state.actions.common_prefix(previous);
    if boundary.is_some_and(|(_, length)| shared < length) {
        return Ok(Checkpoint {
            timing: crate::profile::write_state(db, account, revision, state)?,
            history: None,
        });
    }
    let boundary =
        boundary.filter(|(_, length)| state.actions.len() - *length <= MAX_CHECKPOINT_TAIL);
    let length = boundary.map_or(shared, |(_, length)| length);
    if length < MIN_ACTIONS {
        return Ok(Checkpoint {
            timing: crate::profile::write_state(db, account, revision, state)?,
            history: None,
        });
    }
    let start = Instant::now();
    let revision = i64::try_from(revision).map_err(Error::internal)?;
    let tail = state.actions.since(length).cloned().collect();
    let actions = std::mem::replace(&mut state.actions, tail);
    let raw = serde_json::to_string(state);
    state.actions = actions;
    let raw = raw?;
    let view = crate::profile::view_json(state)?;
    let lookup = crate::db::ProfileLookup::from(&*state);
    let prefix = if boundary.is_none() {
        Some(serde_json::to_string(
            &state.actions.iter().take(length).collect::<Vec<_>>(),
        )?)
    } else {
        None
    };
    let encoded = Instant::now();
    if let Some(prefix) = prefix {
        db.execute(
            "UPDATE game_profiles SET revision=$1,state=$2,base_level=$4,base_honor=$5,scene_seed=$6,
                 view_state=$7,raid_history=$8,truce_until=$9,raid_history_revision=$1,raid_progress=NULL,raid_progress_floor=NULL WHERE account_id=$3",
            params![revision, raw, account, lookup.level, lookup.honor, lookup.seed, view, prefix, lookup.truce_until],
        )?;
    } else {
        // Omit the historical column so PostgreSQL can reuse its unchanged
        // TOAST value instead of writing or compressing the journal again.
        db.execute(
            "UPDATE game_profiles SET revision=$1,state=$2,base_level=$4,base_honor=$5,scene_seed=$6,
                 view_state=$7,truce_until=$8,raid_progress=NULL,raid_progress_floor=NULL WHERE account_id=$3",
            params![revision, raw, account, lookup.level, lookup.honor, lookup.seed, view, lookup.truce_until],
        )?;
    }
    Ok(Checkpoint {
        timing: (encoded.duration_since(start), encoded.elapsed()),
        history: Some(boundary.unwrap_or((revision, length))),
    })
}

/// Persist only the live combat state and receipts since the last checkpoint.
/// Any command changing base objects, or editing past receipts, uses a checkpoint.
pub fn write_progress(
    db: &mut impl GenericClient,
    account: &str,
    revision: u64,
    before: &State,
    state: &State,
    progress_floor: Option<usize>,
) -> Result<Option<(Duration, Duration)>> {
    const MAX_TAIL: usize = 256;
    let floor = progress_floor.unwrap_or(before.actions.len());
    if floor > state.actions.len() {
        return Ok(None);
    }
    let Some(mission) = state.mission.as_ref() else {
        return Ok(None);
    };
    if before.facts != state.facts
        || !before.entities.same_allocation(&state.entities)
        || state.actions.len() - floor > MAX_TAIL
        || state.actions.common_prefix(&before.actions) != before.actions.len()
    {
        return Ok(None);
    }
    let start = Instant::now();
    let raw = serde_json::to_string(&Progress {
        mission,
        resources: &state.resources,
        inventory: &state.inventory,
        systems: &state.systems,
        actions: state.actions.since(floor).collect::<Vec<_>>(),
        revision: state.revision,
        last_action_time: state.last_action_time,
        selected: state.selected.clone(),
        camera: state.camera,
    })?;
    let view = crate::profile::view_json(state)?;
    let lookup = crate::db::ProfileLookup::from(state);
    let revision = i64::try_from(revision).map_err(Error::internal)?;
    let floor = i64::try_from(floor).map_err(Error::internal)?;
    let encoded = Instant::now();
    db.execute(
        "UPDATE game_profiles SET revision=$2,raid_progress=$3,raid_progress_floor=$4,
         view_state=$5,base_level=$6,base_honor=$7,truce_until=$8 WHERE account_id=$1",
        params![
            account,
            revision,
            raw,
            floor,
            view,
            lookup.level,
            lookup.honor,
            lookup.truce_until
        ],
    )?;
    Ok(Some((encoded.duration_since(start), encoded.elapsed())))
}

/// Materialize the latest state for binaries that predate split journals.
pub fn checkpoint_all(db: &mut postgres::Transaction<'_>) -> Result<usize> {
    db.batch_execute("LOCK TABLE game_profiles IN ACCESS EXCLUSIVE MODE")?;
    let mut cursor = String::new();
    let mut count = 0;
    loop {
        let rows = db.query(
            "SELECT account_id,revision,state,raid_history,raid_progress FROM game_profiles
             WHERE account_id>$1 AND (raid_progress IS NOT NULL OR raid_history IS NOT NULL)
             ORDER BY account_id LIMIT 32",
            params![cursor],
        )?;
        if rows.is_empty() {
            return Ok(count);
        }
        for row in rows {
            cursor = row.try_get(0)?;
            let revision = u64::try_from(row.try_get::<_, i64>(1)?).map_err(Error::internal)?;
            let state = decode(row.try_get(2)?, row.try_get(3)?, row.try_get(4)?)?;
            crate::profile::write_state(db, &cursor, revision, &state)?;
            count += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use warzone_app_client::Scene;

    #[test]
    fn large_profiles_have_a_separate_bounded_lru() {
        let scene =
            Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
        let state = State::seed(&scene, "cache".into()).unwrap();
        let cache = Cache::default();
        for (i, key) in ["small", "one", "two"].into_iter().enumerate() {
            cache.remember(key, 1, &state, None, if i == 0 { MIB } else { 24 * MIB });
        }
        let pinned = cache.get("one").unwrap();
        cache.remember("three", 1, &state, None, 23 * MIB);
        assert_eq!(cache.usage(), (3, 48 * MIB, 0, 0));
        assert!(cache.get("two").is_none());
        assert!(cache.get("one").is_some());
        assert!(cache.get("small").is_some());
        cache.remember("one", 2, &state, None, ENTRY_LIMIT + 1);
        assert!(cache.get("one").is_none());
        assert_eq!(pinned.version, 1);
        for i in 0..ENTRY_COUNT + 3 {
            cache.remember(&format!("small-{i}"), 3, &state, None, MIB / 2);
        }
        assert!(cache.entries.lock().unwrap().len() <= ENTRY_COUNT);
    }
}
