//! Keep the historical part of a large profile journal out of raid writes.
use crate::{Error, Result, params};
use postgres::GenericClient;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};
use warzone_app_client::{
    action_history::ActionHistory,
    production::{Action, State},
};

const MIN_ACTIONS: usize = 1024;
const CACHE_BYTES: usize = 24 * 1024 * 1024;
const CACHE_ENTRIES: usize = 16;

type Prefix = ActionHistory;
pub type Boundary = (i64, usize);

struct Cached {
    account: String,
    version: i64,
    prefix: Prefix,
    bytes: usize,
}

const STATE_CACHE_BYTES: usize = 16 * 1024 * 1024;
const STATE_CACHE_ENTRIES: usize = 8;

struct CachedState {
    account: String,
    version: i64,
    state: State,
    bytes: usize,
}

#[derive(Default)]
pub struct Cache {
    history: Mutex<VecDeque<Cached>>,
    states: Mutex<VecDeque<CachedState>>,
}

impl Cache {
    /// Only a hint to skip speculative raid preparation. Even a stale hit
    /// falls back to the ordinary locked load and revision check.
    pub fn non_raid_mission(&self, account: &str) -> bool {
        self.states
            .lock()
            .expect("profile state cache")
            .iter()
            .find(|entry| entry.account == account)
            .and_then(|entry| entry.state.mission.as_ref())
            .is_some_and(|session| session.battle.mission != warzone_app_client::online::RAID)
    }

    fn state(&self, account: &str) -> Option<(i64, State)> {
        let mut states = self.states.lock().expect("profile state cache");
        let index = states.iter().position(|entry| entry.account == account)?;
        let entry = states.remove(index)?;
        let result = (entry.version, entry.state.clone());
        states.push_front(entry);
        Some(result)
    }

    fn remember_state(&self, account: &str, version: i64, state: &State, bytes: usize) {
        if bytes > STATE_CACHE_BYTES / 2 {
            return;
        }
        let mut states = self.states.lock().expect("profile state cache");
        states.retain(|entry| entry.account != account);
        states.push_front(CachedState {
            account: account.into(),
            version,
            state: state.clone(),
            bytes,
        });
        while states.len() > STATE_CACHE_ENTRIES
            || states.iter().map(|state| state.bytes).sum::<usize>() > STATE_CACHE_BYTES
        {
            states.pop_back();
        }
    }

    /// Cache an already encoded, validated revision entered in this transaction.
    /// Readers compare the row transaction ID, so a failed commit cannot publish it.
    pub fn remember_write(
        &self,
        db: &mut impl GenericClient,
        account: &str,
        state: &State,
    ) -> Result<()> {
        let row = db.query_one(
            "SELECT xmin::text::bigint,octet_length(state)+coalesce(octet_length(raid_history),0)+coalesce(octet_length(raid_progress),0)
             FROM game_profiles WHERE account_id=$1",
            params![account],
        )?;
        let bytes: i32 = row.try_get(1)?;
        self.remember_state(account, row.try_get(0)?, state, bytes as usize);
        Ok(())
    }

    pub fn get(&self, account: &str) -> Option<(i64, Prefix)> {
        let mut entries = self.history.lock().expect("raid journal cache");
        let index = entries.iter().position(|entry| entry.account == account)?;
        let entry = entries.remove(index)?;
        let result = (entry.version, entry.prefix.clone());
        entries.push_front(entry);
        Some(result)
    }

    pub fn remember(&self, account: &str, version: i64, raw: &str) -> Result<Prefix> {
        let prefix: Prefix = serde_json::from_str(raw)?;
        if raw.len() <= CACHE_BYTES / 2 {
            let mut entries = self.history.lock().expect("raid journal cache");
            entries.retain(|entry| entry.account != account);
            entries.push_front(Cached {
                account: account.into(),
                version,
                prefix: prefix.clone(),
                bytes: raw.len(),
            });
            while entries.len() > CACHE_ENTRIES
                || entries.iter().map(|entry| entry.bytes).sum::<usize>() > CACHE_BYTES
            {
                entries.pop_back();
            }
        }
        Ok(prefix)
    }
}

fn restore(state: &mut State, prefix: &ActionHistory) {
    let tail = std::mem::replace(&mut state.actions, prefix.clone());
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
        restore(&mut state, &actions);
        version.map(|revision| (revision, actions.len()))
    } else {
        None
    };
    if let Some(progress) = progress {
        restore_progress(&mut state, progress)?;
    }
    Ok((state, boundary))
}

pub struct Loaded {
    pub revision: i64,
    pub version: i64,
    pub state: State,
    pub history: Option<Boundary>,
    pub needs_view: bool,
    pub progress_floor: Option<usize>,
}

pub fn load(db: &mut impl GenericClient, cache: &Cache, account: &str) -> Result<Option<Loaded>> {
    let cached = cache.get(account);
    let version = cached.as_ref().map(|(version, _)| *version);
    let cached_state = cache.state(account);
    let state_version = cached_state.as_ref().map(|(version, _)| *version);
    let Some(row) = db.query_opt(
        "SELECT revision,CASE WHEN xmin::text::bigint=$3 THEN NULL ELSE state END,
                raid_history_revision,
                CASE WHEN raid_history_revision=$2 THEN NULL ELSE raid_history END,
                view_state IS NULL,xmin::text::bigint,
                octet_length(state)+coalesce(octet_length(raid_history),0)+coalesce(octet_length(raid_progress),0),raid_progress_floor,
                CASE WHEN xmin::text::bigint=$3 THEN NULL ELSE raid_progress END
         FROM game_profiles WHERE account_id=$1",
        params![account, version, state_version],
    )?
    else {
        return Ok(None);
    };
    let revision = row.try_get(0)?;
    let raw: Option<&str> = row.try_get(1)?;
    let mut state: State = if let Some(raw) = raw {
        serde_json::from_str(raw)?
    } else {
        cached_state
            .ok_or_else(|| Error::internal("Missing cached profile"))?
            .1
    };
    let stored: Option<i64> = row.try_get(2)?;
    let boundary = if let Some(stored) = stored {
        let prefix = match cached {
            Some((version, prefix)) if version == stored => prefix,
            _ => cache.remember(account, stored, row.try_get(3)?)?,
        };
        if raw.is_some() {
            restore(&mut state, &prefix);
        }
        Some((stored, prefix.len()))
    } else {
        None
    };
    if raw.is_some() {
        if let Some(progress) = row.try_get::<_, Option<&str>>(8)? {
            restore_progress(&mut state, progress)?;
        }
        let bytes: i32 = row.try_get(6)?;
        cache.remember_state(account, row.try_get(5)?, &state, bytes as usize);
    }
    Ok(Some(Loaded {
        revision,
        version: row.try_get(5)?,
        state,
        history: boundary,
        needs_view: row.try_get(4)?,
        progress_floor: row
            .try_get::<_, Option<i64>>(7)?
            .map(usize::try_from)
            .transpose()
            .map_err(Error::internal)?,
    }))
}

/// Keep the archived prefix untouched between bounded checkpoints.
pub fn write(
    db: &mut impl GenericClient,
    account: &str,
    revision: u64,
    before: &State,
    state: &mut State,
    boundary: Option<Boundary>,
) -> Result<(Duration, Duration)> {
    const MAX_CHECKPOINT_TAIL: usize = 512;
    let shared = state.actions.common_prefix(&before.actions);
    if boundary.is_some_and(|(_, length)| shared < length) {
        return crate::profile::write_state(db, account, revision, state);
    }
    let boundary =
        boundary.filter(|(_, length)| state.actions.len() - *length <= MAX_CHECKPOINT_TAIL);
    let length = boundary.map_or(shared, |(_, length)| length);
    if length < MIN_ACTIONS {
        return crate::profile::write_state(db, account, revision, state);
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
                 view_state=$7,raid_history=$8,raid_history_revision=$1,raid_progress=NULL,raid_progress_floor=NULL WHERE account_id=$3",
            params![revision, raw, account, lookup.level, lookup.honor, lookup.seed, view, prefix],
        )?;
    } else {
        // Omit the historical column so PostgreSQL can reuse its unchanged
        // TOAST value instead of writing or compressing the journal again.
        db.execute(
            "UPDATE game_profiles SET revision=$1,state=$2,base_level=$4,base_honor=$5,scene_seed=$6,
                 view_state=$7,raid_progress=NULL,raid_progress_floor=NULL WHERE account_id=$3",
            params![revision, raw, account, lookup.level, lookup.honor, lookup.seed, view],
        )?;
    }
    Ok((encoded.duration_since(start), encoded.elapsed()))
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
    if !before.entities.same_allocation(&state.entities)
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
         view_state=$5,base_level=$6,base_honor=$7 WHERE account_id=$1",
        params![
            account,
            revision,
            raw,
            floor,
            view,
            lookup.level,
            lookup.honor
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
