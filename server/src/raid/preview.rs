//! Speculative preparation consumes no preview, payment or opponent reservation.
use super::{ATTACK_COOLDOWN_MS, Search, SearchPlayer, SearchTiming};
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
    is_bot: bool,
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
        // A reservation can change the wallet right up to candidate(). Read
        // xmin in a fresh statement after taking the same lock as a live search.
        if entry.is_bot && !crate::bots::candidate(db, &entry.target)? {
            return Ok(None);
        }
        let row = db.query_opt(
            "SELECT 1
             FROM game_profiles g WHERE g.account_id=$2 AND g.xmin::text::bigint=$3
               AND g.truce_until<=$4::bigint/1000
               AND ($6::boolean OR NOT EXISTS(
                   SELECT 1 FROM active_raids r WHERE r.protected_until_ms>$4
                     AND r.defender=$2 AND r.battle_id IS NOT NULL))
               AND NOT EXISTS(SELECT 1 FROM raid_cooldowns c WHERE c.attacker=$1 AND c.defender=$2
                   AND c.started_ms>$5)",
            params![
                account,
                &entry.target,
                entry.version,
                now,
                now - ATTACK_COOLDOWN_MS,
                entry.is_bot
            ],
        )?;
        Ok(row.map(|_| (entry.target, entry.mission)))
    }
}

pub(crate) struct Pending {
    player: SearchPlayer,
    revision: u64,
    previous: String,
}

impl Pending {
    pub fn new(
        state: &warzone_app_client::production::State,
        revision: u64,
        previous: String,
    ) -> Option<Self> {
        let battle = &state.mission.as_ref()?.battle;
        if battle.mission != warzone_app_client::online::RAID
            || battle.phase != "placement"
            || battle.result.is_some()
            || state.mission_paused()
        {
            return None;
        }
        Some(Self {
            player: state.into(),
            revision,
            previous,
        })
    }

    fn build(
        self,
        tx: &mut Transaction<'_>,
        scene: &warzone_app_client::Scene,
        seed: &str,
        account: &str,
        cache: &super::DefenceCache,
        now: i64,
    ) -> Result<Entry> {
        let Self {
            player,
            revision,
            previous,
        } = self;
        // A decoded bot wallet is only valid in the selecting transaction.
        // Keep only the public mission and its version for speculative previews.
        let super::SearchResult {
            target,
            mission,
            version,
            is_bot,
            ..
        } = super::find_timed(
            scene,
            seed,
            tx,
            Search {
                account,
                player,
                skip: Some(&previous),
                now,
            },
            cache,
            &mut SearchTiming::default(),
        )?;
        Ok(Entry {
            account: account.into(),
            revision,
            previous,
            target,
            is_bot,
            version,
            mission,
            expires: now + LIFETIME_MS,
        })
    }
}

pub(crate) fn schedule(app: App, account: String, pending: Pending) {
    if app.raid_previews.busy.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::task::spawn_blocking(move || {
        let _ = prepare(&app, &account, pending);
        app.raid_previews.busy.store(false, Ordering::Release);
    });
}

fn prepare(app: &App, account: &str, pending: Pending) -> Result<()> {
    // The request path always wins when the pool is saturated. The caller
    // already has the committed search inputs. take() checks their freshness.
    let Some(mut db) = app.db.try_get() else {
        return Ok(());
    };
    let mut tx = db.transaction()?;
    tx.batch_execute("SET LOCAL lock_timeout='20ms'; SET LOCAL statement_timeout='500ms'")?;
    let now = crate::profile::clock();
    let entry = pending.build(
        &mut tx,
        &app.scenes(account)?[&1],
        &app.seed,
        account,
        &app.raid_defences,
        now,
    )?;
    tx.commit()?;
    let mut entries = app
        .raid_previews
        .entries
        .lock()
        .expect("prepared opponents");
    entries.retain(|entry| entry.account != account && entry.expires >= now);
    entries.truncate(LIMIT - 1);
    entries.push_front(entry);
    Ok(())
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn prefetch_uses_committed_inputs_and_rechecks_both_players() {
    use warzone_app_client::{Scene, mission::Command, online::RAID, production::State};
    let mut db = crate::db::test_database();
    let now = crate::profile::clock();
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let mut scene = Scene::load(&pack).unwrap();
    let mut home = State::seed(&scene, "test".into()).unwrap();
    crate::bots::fixtures::seed(&mut home, &scene, "ai-rifles").unwrap();
    home.resources.insert("level".into(), 14);
    assert!(Pending::new(&home, 1, "other".into()).is_none());
    let mission = super::target(&scene, "home".into(), &home, 14, now / 1000).unwrap();
    super::prepare_rules(&mut scene, Some(&mission)).unwrap();
    let mut active = home
        .mission_apply_with_entropy(&scene, &Command::Open(RAID.into()), now / 1000, || Ok(31))
        .unwrap()
        .0;
    // Deliberately omit the attacker's profile and active_raids row. Building
    // the next opponent must not have to read either of them.
    db.batch_execute(
        "INSERT INTO accounts(id,identity,base_code) VALUES('a','tg:1','aaa'),('b','tg:2','bbb')",
    )
    .unwrap();
    db.execute(
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
                VALUES('b',1,$1,14,0,'test')",
        params![serde_json::to_string(&home).unwrap()],
    )
    .unwrap();
    let cache = Cache::default();
    let defence = super::DefenceCache::default();
    let build = |tx: &mut Transaction<'_>| {
        let pending = Pending::new(&active, 9, "other".into()).unwrap();
        let entry = pending
            .build(tx, &scene, "test", "a", &defence, now)
            .unwrap();
        cache.entries.lock().unwrap().push_front(entry);
    };
    let mut tx = db.transaction().unwrap();
    build(&mut tx);
    let take = |tx: &mut Transaction<'_>, revision, previous| {
        cache
            .take(tx, "a", revision, Some(previous), now)
            .unwrap()
            .map(|(id, _)| id)
    };
    assert_eq!(take(&mut tx, 10, "other"), None);
    assert_eq!(take(&mut tx, 9, "wrong"), None);
    assert_eq!(take(&mut tx, 9, "other").as_deref(), Some("b"));
    assert_eq!(take(&mut tx, 9, "other"), None);
    build(&mut tx);
    tx.commit().unwrap();
    db.execute(
        "UPDATE game_profiles SET revision=revision+1 WHERE account_id='b'",
        &[],
    )
    .unwrap();
    assert_eq!(take(&mut db.transaction().unwrap(), 9, "other"), None);
    active.mission.as_mut().unwrap().battle.phase = "battle".into();
    assert!(Pending::new(&active, 10, "other".into()).is_none());
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn prefetch_rechecks_bot_wallet_after_locking_even_with_cached_geometry() {
    use warzone_app_client::{Scene, production::State};
    let mut db = crate::db::test_database();
    let now = crate::profile::clock();
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let mut home = State::seed(&scene, "test".into()).unwrap();
    crate::bots::fixtures::seed(&mut home, &scene, "ai-rifles").unwrap();
    home.resources.insert("level".into(), 14);
    db.batch_execute(
        "INSERT INTO accounts(id,identity,base_code) VALUES('b','bot:b','bbb');
         INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,
                              resource_caps,production_per_hour,updated_ms)
         VALUES('b',14,0,1,'test','test','[1000,1000,1000]','[0,0,0]',0)",
    )
    .unwrap();
    db.execute(
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed,view_state)
         VALUES('b',1,$1,14,0,'test',$2)",
        params![serde_json::to_string(&home).unwrap(), crate::profile::view_json(&home).unwrap()],
    )
    .unwrap();
    let cache = Cache::default();
    let defence = super::DefenceCache::default();
    let build = |tx: &mut Transaction<'_>| {
        let entry = Pending {
            player: (&home).into(),
            revision: 9,
            previous: "other".into(),
        }
        .build(tx, &scene, "test", "a", &defence, now)
        .unwrap();
        cache.entries.lock().unwrap().push_front(entry);
    };
    let mut tx = db.transaction().unwrap();
    build(&mut tx);
    assert!(
        cache
            .take(&mut tx, "a", 9, Some("other"), now)
            .unwrap()
            .is_some()
    );
    build(&mut tx);
    tx.commit().unwrap();

    // Simulate a competing wallet write exactly when candidate() reads
    // enabled. The next statement must see a new xmin at the same revision.
    db.batch_execute(
        "ALTER TABLE pg_temp.pvp_bots RENAME TO original_bots;
         CREATE FUNCTION pg_temp.change_wallet(text) RETURNS boolean LANGUAGE sql VOLATILE AS $$
             UPDATE pg_temp.game_profiles SET view_state=NULL WHERE account_id=$1 RETURNING true
         $$;
         CREATE TEMP VIEW pvp_bots AS
             SELECT account_id,pg_temp.change_wallet(account_id) AS enabled FROM original_bots",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(
        cache
            .take(&mut tx, "a", 9, Some("other"), now)
            .unwrap()
            .is_none()
    );
    assert!(
        tx.query_one(
            "SELECT view_state IS NULL AND revision=1 FROM game_profiles WHERE account_id='b'",
            &[]
        )
        .unwrap()
        .get::<_, bool>(0)
    );
}
