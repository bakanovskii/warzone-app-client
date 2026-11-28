//! Keep the historical part of a large profile journal out of raid writes.
use crate::{Error, Result, params};
use postgres::GenericClient;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use warzone_app_client::production::{Action, State};

const MIN_ACTIONS: usize = 1024;
const CACHE_BYTES: usize = 24 * 1024 * 1024;
const CACHE_ENTRIES: usize = 16;

type Prefix = Arc<[Action]>;
pub type Boundary = (i64, usize);

struct Cached {
    account: String,
    version: i64,
    prefix: Prefix,
    bytes: usize,
}

#[derive(Default)]
pub struct Cache(Mutex<VecDeque<Cached>>);

impl Cache {
    pub fn get(&self, account: &str) -> Option<(i64, Prefix)> {
        let mut entries = self.0.lock().expect("raid journal cache");
        let index = entries.iter().position(|entry| entry.account == account)?;
        let entry = entries.remove(index)?;
        let result = (entry.version, entry.prefix.clone());
        entries.push_front(entry);
        Some(result)
    }

    pub fn remember(&self, account: &str, version: i64, raw: &str) -> Result<Prefix> {
        let prefix: Prefix = serde_json::from_str::<Vec<Action>>(raw)?.into();
        if raw.len() <= CACHE_BYTES / 2 {
            let mut entries = self.0.lock().expect("raid journal cache");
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

fn restore(state: &mut State, prefix: &[Action]) {
    state.actions = prefix.iter().chain(state.actions.iter()).cloned().collect();
}

pub fn decode(raw: &str, history: Option<&str>) -> Result<State> {
    let mut state: State = serde_json::from_str(raw)?;
    if let Some(history) = history {
        let mut actions: Vec<Action> = serde_json::from_str(history)?;
        actions.extend(state.actions.iter().cloned());
        state.actions = actions.into();
    }
    Ok(state)
}

pub struct Loaded {
    pub revision: i64,
    pub state: State,
    pub history: Option<Boundary>,
    pub needs_view: bool,
}

pub fn load(db: &mut impl GenericClient, cache: &Cache, account: &str) -> Result<Option<Loaded>> {
    let cached = cache.get(account);
    let version = cached.as_ref().map(|(version, _)| *version);
    let Some(row) = db.query_opt(
        "SELECT revision,state,raid_history_revision,
                CASE WHEN raid_history_revision=$2 THEN NULL ELSE raid_history END,
                view_state IS NULL
         FROM game_profiles WHERE account_id=$1",
        params![account, version],
    )?
    else {
        return Ok(None);
    };
    let revision = row.try_get(0)?;
    let raw: &str = row.try_get(1)?;
    let mut state: State = serde_json::from_str(raw)?;
    let stored: Option<i64> = row.try_get(2)?;
    let boundary = if let Some(stored) = stored {
        let prefix = match cached {
            Some((version, prefix)) if version == stored => prefix,
            _ => cache.remember(account, stored, row.try_get(3)?)?,
        };
        restore(&mut state, &prefix);
        Some((stored, prefix.len()))
    } else {
        None
    };
    Ok(Some(Loaded {
        revision,
        state,
        history: boundary,
        needs_view: row.try_get(4)?,
    }))
}

/// A regular checkpoint folds the prefix back into the profile. During a raid
/// we reuse it while it remains unchanged and write only the live state and
/// newer receipts. Commands can edit earlier receipts, so compare the prefix
/// before deciding whether the existing split is still valid.
pub fn write(
    db: &mut impl GenericClient,
    account: &str,
    revision: u64,
    before: &State,
    state: &mut State,
    boundary: Option<Boundary>,
) -> Result<(Duration, Duration)> {
    let length = boundary.map_or(before.actions.len(), |(_, length)| length);
    if length < MIN_ACTIONS || state.actions.get(..length) != before.actions.get(..length) {
        return crate::profile::write_state(db, account, revision, state);
    }
    let start = Instant::now();
    let revision = i64::try_from(revision).map_err(Error::internal)?;
    let tail = state.actions[length..].iter().cloned().collect();
    let actions = std::mem::replace(&mut state.actions, tail);
    let raw = serde_json::to_string(state);
    state.actions = actions;
    let raw = raw?;
    let view = crate::profile::view_json(state)?;
    let lookup = crate::db::ProfileLookup::from(&*state);
    let prefix = if boundary.is_none() {
        Some(serde_json::to_string(&state.actions[..length])?)
    } else {
        None
    };
    let encoded = Instant::now();
    if let Some(prefix) = prefix {
        db.execute(
            "UPDATE game_profiles SET revision=$1,state=$2,base_level=$4,base_honor=$5,scene_seed=$6,
                 view_state=$7,raid_history=$8,raid_history_revision=$1 WHERE account_id=$3",
            params![revision, raw, account, lookup.level, lookup.honor, lookup.seed, view, prefix],
        )?;
    } else {
        // Omit the historical column so PostgreSQL can reuse its unchanged
        // TOAST value instead of writing or compressing the journal again.
        db.execute(
            "UPDATE game_profiles SET revision=$1,state=$2,base_level=$4,base_honor=$5,scene_seed=$6,
                 view_state=$7 WHERE account_id=$3",
            params![revision, raw, account, lookup.level, lookup.honor, lookup.seed, view],
        )?;
    }
    Ok((encoded.duration_since(start), encoded.elapsed()))
}
