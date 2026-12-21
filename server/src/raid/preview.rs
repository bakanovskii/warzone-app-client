//! Speculative preparation consumes no preview, payment or opponent reservation.
use super::{ATTACK_COOLDOWN_MS, SearchTiming};
use crate::{App, Result, params};
use postgres::Transaction;
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use warzone_app_client::battle::Mission;

const LIFETIME_MS: i64 = 8_000;
const LIMIT: usize = 8;

struct Entry {
    account: String,
    revision: u64,
    previous: String,
    target: String,
    version: i64,
    mission: Mission,
    expires: i64,
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: Mutex<VecDeque<Entry>>,
    busy: AtomicBool,
}

impl Cache {
    pub fn take(
        &self,
        db: &mut Transaction<'_>,
        account: &str,
        revision: u64,
        previous: Option<&str>,
        now: i64,
    ) -> Result<Option<(String, Mission)>> {
        let Some(previous) = previous else {
            return Ok(None);
        };
        let entry = {
            let mut entries = self.entries.lock().expect("prepared opponents");
            entries.retain(|entry| entry.expires >= now);
            let Some(index) = entries.iter().position(|entry| {
                entry.account == account && entry.revision == revision && entry.previous == previous
            }) else {
                return Ok(None);
            };
            entries.remove(index).expect("prepared opponent entry")
        };
        let row = db.query_opt(
            "SELECT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$2)
             FROM game_profiles g WHERE g.account_id=$2 AND g.xmin::text::bigint=$3
               AND g.truce_until<=$4::bigint/1000
               AND (EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$2) OR NOT EXISTS(
                   SELECT 1 FROM active_raids r WHERE r.protected_until_ms>$4
                     AND r.defender=$2 AND r.battle_id IS NOT NULL))
               AND NOT EXISTS(SELECT 1 FROM raid_cooldowns c WHERE c.attacker=$1 AND c.defender=$2
                   AND c.started_ms>$5)",
            params![
                account,
                &entry.target,
                entry.version,
                now,
                now - ATTACK_COOLDOWN_MS
            ],
        )?;
        let Some(row) = row else { return Ok(None) };
        if row.try_get::<_, bool>(0)? && !crate::bots::candidate(db, &entry.target)? {
            return Ok(None);
        }
        Ok(Some((entry.target, entry.mission)))
    }
}

pub(crate) fn schedule(app: App, account: String) {
    if app.raid_previews.busy.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::task::spawn_blocking(move || {
        let _ = prepare(&app, &account);
        app.raid_previews.busy.store(false, Ordering::Release);
    });
}

fn prepare(app: &App, account: &str) -> Result<()> {
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    tx.batch_execute("SET LOCAL lock_timeout='20ms'; SET LOCAL statement_timeout='500ms'")?;
    let Some(saved) = crate::profile::journal::load(&mut tx, &app.raid_journals, account)? else {
        return Ok(());
    };
    if !saved.state.mission.as_ref().is_some_and(|session| {
        session.battle.mission == warzone_app_client::online::RAID
            && session.battle.phase == "placement"
            && session.battle.result.is_none()
    }) {
        return Ok(());
    }
    let Some(previous) = super::current_defender(&mut tx, account)? else {
        return Ok(());
    };
    let now = crate::profile::clock();
    let (target, mission, version) = super::find_timed(
        &app.scenes(account)?[&1],
        &app.seed,
        &mut tx,
        account,
        &saved.state,
        Some(&previous),
        now,
        &app.raid_defences,
        &mut SearchTiming::default(),
    )?;
    tx.commit()?;
    let mut entries = app
        .raid_previews
        .entries
        .lock()
        .expect("prepared opponents");
    entries.retain(|entry| entry.account != account && entry.expires >= now);
    entries.truncate(LIMIT - 1);
    entries.push_front(Entry {
        account: account.into(),
        revision: saved.revision.try_into().map_err(crate::Error::internal)?,
        previous,
        target,
        version,
        mission,
        expires: now + LIFETIME_MS,
    });
    Ok(())
}
