//! One offline transaction per cutover. The preview runs the same conversion
//! and checks on a read-only snapshot. No historical commands are executed.
use super::{GameState, journal};
use crate::{params, raid};
use anyhow::{Context, Result, ensure};
use postgres::{Client, IsolationLevel, Row, Transaction};
use warzone_app_client::{Scene, battle::Mission, online::RAID};

const SCHEMA: &str = include_str!("migrate.sql");

#[derive(Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Preview,
    Apply,
    Rollback,
}

#[derive(Default, serde::Serialize)]
pub struct Report {
    run_id: Option<i64>,
    profiles: i64,
    bots: i64,
    active_raids: i64,
    already_migrated: i64,
    converted: i64,
    restored: i64,
    source_bytes: u64,
    target_bytes: u64,
}

// Compare every gameplay field, including private mission state and the
// internal revision. Only the DB revision advances when a save is rewritten.
fn gameplay(s: &GameState) -> Result<Vec<u8>> {
    // These decisions rely on provenance as well as entity JSON.
    let mut granted = Vec::new();
    let mut timers = Vec::new();
    for (uid, entity) in &s.entities {
        if entity["type"] == warzone_app_client::online::SKALOV
            && s.gifted_skalov(warzone_app_client::online::SKALOV, uid)
        {
            granted.push(uid);
        }
        if let Some(timer) = s.unit_recovery_timer(uid) {
            timers.push((uid, timer));
        }
    }
    Ok(serde_json::to_vec(&(
        granted,
        timers,
        s.pvp_battle_started_at(),
        &s.seed_sha256,
        s.revision,
        s.test_only,
        &s.resources,
        &s.inventory,
        &s.entities,
        s.camera,
        &s.selected,
        s.last_action_time,
        &s.systems,
        &s.mission,
    ))?)
}

fn convert(state: &mut GameState, scene: &Scene) -> Result<String> {
    let before = gameplay(state)?;
    state.migrate_profile(scene).map_err(anyhow::Error::msg)?;
    ensure!(
        state.profile_migrated(),
        "Missing profile facts after migration"
    );
    let raw = serde_json::to_string(state)?;
    let saved: GameState = serde_json::from_str(&raw)?;
    ensure!(
        saved.profile_migrated() && gameplay(&saved)? == before,
        "Gameplay changed during profile migration"
    );
    saved.validate(scene).map_err(anyhow::Error::msg)?;
    Ok(raw)
}

fn begin_run(tx: &mut Transaction<'_>, seed: &str, count: i64) -> Result<i64> {
    // Match the source table's lifetime in tests using pg_temp.game_profiles.
    let temporary: bool = tx
        .query_one(
            "SELECT relpersistence='t' FROM pg_class WHERE oid='game_profiles'::regclass",
            &[],
        )?
        .try_get(0)?;
    if temporary {
        tx.batch_execute(&SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))?;
    } else {
        tx.batch_execute(SCHEMA)?;
    }
    ensure!(
        tx.query_opt(
            "SELECT id FROM profile_migration_runs WHERE restored_at IS NULL",
            &[]
        )?
        .is_none(),
        "Legacy profiles found after an existing migration"
    );
    Ok(tx
        .query_one(
            "INSERT INTO profile_migration_runs(scene_seed,profiles) VALUES($1,$2) RETURNING id",
            params![seed, count],
        )?
        .try_get(0)?)
}

fn store(
    tx: &mut Transaction<'_>,
    id: i64,
    account: &str,
    revision: i64,
    state: &GameState,
    raw: &str,
    view: &str,
) -> Result<()> {
    let copied = tx.execute(
        "INSERT INTO profile_migration_backup
            (run_id,account_id,revision,state,raid_history,raid_history_revision,
             raid_progress,raid_progress_floor,view_state,base_level,base_honor,truce_until,
             scene_seed,command_id,request_hash,reply)
         SELECT $1,p.account_id,p.revision,p.state,p.raid_history,p.raid_history_revision,
             p.raid_progress,p.raid_progress_floor,p.view_state,p.base_level,p.base_honor,
             p.truce_until,p.scene_seed,r.command_id,r.request_hash,r.reply
         FROM game_profiles p LEFT JOIN profile_action_receipts r USING(account_id)
         WHERE p.account_id=$2 AND p.revision=$3",
        params![id, account, revision],
    )?;
    ensure!(copied == 1, "Could not back up source profile");
    let lookup = crate::db::ProfileLookup::from(state);
    let updated = tx.execute(
        "UPDATE game_profiles SET revision=revision+1,state=$3,view_state=$4,
             base_level=$5,base_honor=$6,truce_until=$7,
             raid_history=NULL,raid_history_revision=NULL,raid_progress=NULL,raid_progress_floor=NULL
         WHERE account_id=$1 AND revision=$2",
        params![account, revision, raw, view, lookup.level,lookup.honor,lookup.truce_until],
    )?;
    ensure!(updated == 1, "Could not write migrated profile");
    tx.execute(
        "DELETE FROM profile_action_receipts WHERE account_id=$1",
        params![account],
    )?;
    Ok(())
}

/// Both profile migration and pack installation must validate an online
/// battle against its saved opponent rather than the current base layout.
pub(super) fn prepare_saved_raid(
    scene: &mut Scene,
    state: &GameState,
    snapshot: Option<&str>,
) -> Result<bool> {
    let mission: Option<Mission> = snapshot.map(serde_json::from_str).transpose()?;
    ensure!(
        mission.is_some()
            == state
                .mission
                .as_ref()
                .is_some_and(|s| s.battle.mission == RAID),
        "Incomplete raid context"
    );
    if let Some(m) = &mission {
        ensure!(
            m.mission == RAID
                && m.mission_id == warzone_app_client::online::RAID_ID
                && m.opponent.is_some(),
            "Invalid raid snapshot"
        );
    }
    // A previous row may have installed a different player's raid.
    raid::prepare_rules(scene, mission.as_ref()).map_err(|e| anyhow::anyhow!("{}", e.1))?;
    Ok(mission.is_some())
}

fn process(
    tx: &mut Transaction<'_>,
    row: Row,
    scenes: &mut [Scene; 3],
    seed: &str,
    apply: bool,
    report: &mut Report,
) -> Result<()> {
    let account: &str = row.try_get(0)?;
    let revision: i64 = row.try_get(1)?;
    let raw: &str = row.try_get(2)?;
    let history: Option<&str> = row.try_get(3)?;
    let progress: Option<&str> = row.try_get(4)?;
    let mut state = journal::decode(raw, history, progress)
        .map_err(|e| anyhow::anyhow!("Profile decode failed: {}", e.1))?;
    ensure!(
        state.seed_sha256 == seed && row.try_get::<_, &str>(5)? == seed,
        "Incompatible scene seed"
    );
    let scene = &mut scenes[state.language_id() as usize];
    if prepare_saved_raid(scene, &state, row.try_get(6)?)? {
        report.active_raids += 1;
    }
    report.bots += i64::from(row.try_get::<_, bool>(7)?);
    let source_bytes =
        (raw.len() + history.map_or(0, str::len) + progress.map_or(0, str::len)) as u64;
    report.source_bytes += source_bytes;
    if state.profile_migrated() {
        state.validate(scene).map_err(anyhow::Error::msg)?;
        report.already_migrated += 1;
        report.target_bytes += source_bytes;
        return Ok(());
    }
    ensure!(
        (0..i64::MAX).contains(&revision),
        "Invalid profile revision"
    );
    let encoded = convert(&mut state, scene)?;
    let view = super::view_json(&state).map_err(|e| anyhow::anyhow!("{}", e.1))?;
    if apply {
        let run = match report.run_id {
            Some(id) => id,
            None => *report.run_id.insert(begin_run(tx, seed, report.profiles)?),
        };
        store(tx, run, account, revision, &state, &encoded, &view)?;
    }
    report.target_bytes += encoded.len() as u64;
    report.converted += 1;
    Ok(())
}

fn scan(tx: &mut Transaction<'_>, scene: &Scene, seed: &str, apply: bool) -> Result<Report> {
    let mut report = Report {
        profiles: tx
            .query_one("SELECT count(*) FROM game_profiles", &[])?
            .try_get(0)?,
        ..Default::default()
    };
    let mut scenes = [scene.clone(), scene.clone(), scene.clone()];
    for language in [0, 2] {
        scenes[language]
            .select_language(language as u32)
            .map_err(anyhow::Error::msg)?;
    }
    // Bound client memory by the largest individual save. Neither membership
    // in the bot pool nor a live/paused mission is a reason to skip a row.
    tx.batch_execute(
        "DECLARE profile_scan NO SCROLL CURSOR FOR
        SELECT g.account_id,g.revision,g.state,g.raid_history,g.raid_progress,g.scene_seed,
               a.mission,b.account_id IS NOT NULL
        FROM game_profiles g LEFT JOIN active_raids a ON a.attacker=g.account_id
        LEFT JOIN pvp_bots b ON b.account_id=g.account_id ORDER BY g.account_id",
    )?;
    while let Some(row) = tx.query_opt("FETCH NEXT FROM profile_scan", &[])? {
        let account: String = row.try_get(0)?;
        process(tx, row, &mut scenes, seed, apply, &mut report)
            .with_context(|| format!("Profile {account}"))?;
        let done = report.converted + report.already_migrated;
        if done % 100 == 0 {
            eprintln!("Validated {done}/{} profiles", report.profiles);
        }
    }
    tx.batch_execute("CLOSE profile_scan")?;
    ensure!(
        report.converted + report.already_migrated == report.profiles,
        "Incomplete profile scan"
    );
    ensure!(
        tx.query_opt(
            "SELECT 1 FROM active_raids a LEFT JOIN game_profiles d ON d.account_id=a.defender
         LEFT JOIN game_profiles p ON p.account_id=a.attacker
         WHERE p.account_id IS NULL OR d.account_id IS NULL LIMIT 1",
            &[]
        )?
        .is_none(),
        "Active raid has no corresponding profile"
    );
    if let Some(id) = report.run_id {
        tx.query_one(
            "UPDATE profile_migration_runs SET converted=$2 WHERE id=$1
             AND $2=(SELECT count(*) FROM profile_migration_backup WHERE run_id=$1)
             RETURNING id",
            params![id, report.converted],
        )?;
    }
    Ok(report)
}

// Rollback is only for the stopped-service interval. Compare PostgreSQL tuple
// versions too: some bot wallet writes intentionally keep the public revision.
fn rollback(tx: &mut Transaction<'_>, seed: &str) -> Result<Report> {
    tx.batch_execute(
        "LOCK TABLE profile_migration_runs,profile_migration_backup
                      IN ACCESS EXCLUSIVE MODE NOWAIT",
    )?;
    let Some(run) = tx.query_opt(
        "SELECT id,scene_seed,profiles,converted FROM profile_migration_runs WHERE restored_at IS NULL",
        &[],
    )? else {
        return Ok(Report::default());
    };
    let id: i64 = run.try_get(0)?;
    ensure!(
        run.try_get::<_, &str>(1)? == seed,
        "Rollback requires the original scene pack"
    );
    let profiles: i64 = run.try_get(2)?;
    let changed: i64 = run.try_get(3)?;
    let counts = tx.query_one(
        "SELECT (SELECT count(*) FROM game_profiles),
                (SELECT count(*) FROM profile_migration_backup WHERE run_id=$1),
                count(*)
         FROM profile_migration_backup b
         JOIN profile_migration_runs m ON m.id=b.run_id
         JOIN game_profiles p ON p.account_id=b.account_id
         WHERE b.run_id=$1 AND p.xmin=m.xmin AND b.xmin=m.xmin
            AND p.revision=b.revision+1 AND p.scene_seed=m.scene_seed
            AND NOT EXISTS (SELECT FROM profile_action_receipts r WHERE r.account_id=p.account_id)",
        params![id],
    )?;
    ensure!(
        changed > 0
            && counts.try_get::<_, i64>(0)? == profiles
            && counts.try_get::<_, i64>(1)? == changed
            && counts.try_get::<_, i64>(2)? == changed,
        "Profiles, receipts or backups changed after cutover; rollback refused"
    );
    // All profile fields that were written, including the serialized lookup
    // view, are restored exactly. Never recompute them from current rules.
    let restored = tx.execute(
        "UPDATE game_profiles p SET revision=b.revision,state=b.state,
            raid_history=b.raid_history,raid_history_revision=b.raid_history_revision,
            raid_progress=b.raid_progress,raid_progress_floor=b.raid_progress_floor,
            view_state=b.view_state,base_level=b.base_level,base_honor=b.base_honor,
            truce_until=b.truce_until,scene_seed=b.scene_seed
         FROM profile_migration_backup b WHERE b.run_id=$1 AND b.account_id=p.account_id",
        params![id],
    )?;
    ensure!(restored == changed as u64, "Incomplete profile rollback");
    tx.execute(
        "INSERT INTO profile_action_receipts(account_id,command_id,request_hash,reply)
        SELECT account_id,command_id,request_hash,reply FROM profile_migration_backup
        WHERE run_id=$1 AND command_id IS NOT NULL",
        params![id],
    )?;
    tx.execute(
        "UPDATE profile_migration_runs SET restored_at=now() WHERE id=$1",
        params![id],
    )?;
    Ok(Report {
        run_id: Some(id),
        profiles,
        restored: changed,
        ..Default::default()
    })
}

/// Run once before starting endpoint handlers, wallets and scheduled jobs.
/// Fast path for our compact serde JSON. External writers may reorder keys.
pub(crate) fn require_current(tx: &mut Transaction<'_>) -> Result<()> {
    ensure!(
        tx.query_opt(
            r#"SELECT 1 FROM game_profiles WHERE CASE
            WHEN left(state, 64) LIKE '{"format":"warzone-desktop-state-v2",%' THEN false
            ELSE state::json->>'format' IS DISTINCT FROM 'warzone-desktop-state-v2'
            END LIMIT 1"#,
            &[]
        )?
        .is_none(),
        "Offline profile migration required. Stop writers and run --preview-profile-migration before --migrate-profiles"
    );
    Ok(())
}

pub fn run(db: &mut Client, scene: &Scene, seed: &str, mode: Mode) -> Result<Report> {
    let mut tx = if mode == Mode::Preview {
        db.build_transaction()
            .read_only(true)
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()?
    } else {
        let mut tx = db.transaction()?;
        tx.query_one("SELECT pg_advisory_xact_lock(57241801)", &[])?;
        tx.batch_execute(
            "LOCK TABLE game_profiles,profile_action_receipts,active_raids,pvp_bots
            IN ACCESS EXCLUSIVE MODE NOWAIT",
        )
        .context("Stop the API and profile writers before migration")?;
        tx
    };
    let report = match mode {
        Mode::Preview | Mode::Apply => scan(&mut tx, scene, seed, mode == Mode::Apply)?,
        Mode::Rollback => rollback(&mut tx, seed)?,
    };
    tx.commit()?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, sync::OnceLock};
    use warzone_app_client::mission::Command;

    const SEED: &str = "profile-migration-test";

    fn scene() -> &'static Scene {
        static SCENE: OnceLock<Scene> = OnceLock::new();
        SCENE.get_or_init(|| {
            Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap()
        })
    }

    fn legacy(state: &GameState) -> GameState {
        let mut value = serde_json::to_value(state).unwrap();
        value.as_object_mut().unwrap().remove("facts");
        value["format"] = "warzone-desktop-state-v1".into();
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn old_profile_round_trip_keeps_gameplay_and_validates_the_new_save() {
        let mut state = legacy(&GameState::seed(scene(), SEED.into()).unwrap());
        assert!(!state.profile_migrated());
        let before = gameplay(&state).unwrap();
        let raw = convert(&mut state, scene()).unwrap();
        let saved: GameState = serde_json::from_str(&raw).unwrap();
        assert!(saved.profile_migrated());
        assert_eq!(before, gameplay(&saved).unwrap());
    }

    fn snapshot(db: &mut Client) -> String {
        db.query_one(
            "SELECT json_build_array((SELECT json_agg(g ORDER BY g.account_id) FROM game_profiles g),
               (SELECT json_agg(a ORDER BY a.attacker) FROM active_raids a),
               (SELECT json_agg(r ORDER BY r.account_id) FROM profile_action_receipts r))::text",
            &[],
        ).unwrap().get(0)
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for temporary PostgreSQL tables"]
    fn migration_is_atomic_and_restores_split_raids_bots_and_receipts_before_play() {
        let mut db = crate::db::test_database();
        let mut base = legacy(&GameState::seed(scene(), SEED.into()).unwrap());
        super::super::seed_raid_fixture(&mut base, scene(), "alpha").unwrap();
        let mission = raid::target(scene(), "Defender".into(), &base, 5, 1_800_000_000).unwrap();
        let mut combat = scene().clone();
        raid::prepare_rules(&mut combat, Some(&mission)).unwrap();
        let (opened, _) = base
            .mission_apply_with_entropy(&combat, &Command::Open(RAID.into()), 1_800_000_000, || {
                Ok(17)
            })
            .unwrap();
        let opened = legacy(&opened);
        let mut tail = serde_json::to_value(&opened).unwrap();
        let history = serde_json::to_string(&tail["actions"]).unwrap();
        tail["actions"] = serde_json::json!([]);
        let raw = serde_json::to_string(&base).unwrap();
        let map = serde_json::to_string(&mission).unwrap();
        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('a','a','a'),('bot','bot','b'),('z','z','z');
             INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,resource_caps,production_per_hour,updated_ms)
                VALUES('bot',5,0,1,'seed','test','[]','[]',0);
             INSERT INTO profile_action_receipts VALUES('a','previous','abc','old reply')",
        ).unwrap();
        db.execute(
            "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
             VALUES('a',12,$1,5,0,$2),('bot',9,$1,5,0,$2),('z',0,'{}',5,0,$2)",
            params![raw, SEED],
        )
        .unwrap();
        db.execute(
            "UPDATE game_profiles SET raid_history=$1,raid_history_revision=11,raid_progress=$2,
               raid_progress_floor=$3,defence_snapshot='preserve' WHERE account_id='a'",
            params![history, tail.to_string(), opened.actions.len() as i64],
        )
        .unwrap();
        db.execute(
            "INSERT INTO active_raids(attacker,defender,mission) VALUES('a','bot',$1)",
            params![map],
        )
        .unwrap();
        db.execute(
            r#"WITH result AS (
                INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron)
                VALUES('a','bot','a',10,true,0,0,0,0) RETURNING id)
             INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,
                 mission,deployment,result_id,attacker_honor_delta)
             SELECT 'a','bot',1,1,'test',$1,$2::text::jsonb,'{"units":[]}',id,0 FROM result"#,
            params![SEED,map],
        ).unwrap();
        let movie = |db: &mut Client| {
            serde_json::to_vec(&raid::replay::recording(db, "bot", 1).unwrap()).unwrap()
        };
        let old_movie = movie(&mut db);
        let broken = snapshot(&mut db);
        assert!(run(&mut db, scene(), SEED, Mode::Apply).is_err());
        assert_eq!(snapshot(&mut db), broken);
        db.execute("DELETE FROM game_profiles WHERE account_id='z'", &[])
            .unwrap();
        assert!(require_current(&mut db.transaction().unwrap()).is_err());
        let old = snapshot(&mut db);
        let preview = run(&mut db, scene(), SEED, Mode::Preview).unwrap();
        assert_eq!(
            (
                preview.profiles,
                preview.converted,
                preview.bots,
                preview.active_raids
            ),
            (2, 2, 1, 1)
        );
        assert_eq!(snapshot(&mut db), old);
        let applied = run(&mut db, scene(), SEED, Mode::Apply).unwrap();
        assert_eq!(applied.converted, 2);
        require_current(&mut db.transaction().unwrap()).unwrap();
        let row = db
            .query_one(
                "SELECT state,view_state FROM game_profiles WHERE account_id='a' AND revision=13
              AND raid_history IS NULL AND raid_progress IS NULL AND defence_snapshot='preserve'
              AND NOT EXISTS(SELECT FROM profile_action_receipts)",
                &[],
            )
            .unwrap();
        let restored: GameState = serde_json::from_str(row.get(0)).unwrap();
        assert!(restored.profile_migrated());
        restored.validate(&combat).unwrap();
        assert_eq!(gameplay(&restored).unwrap(), gameplay(&opened).unwrap());
        assert_eq!(
            row.get::<_, &str>(1),
            super::super::view_json(&restored).unwrap()
        );
        assert_eq!(movie(&mut db), old_movie);
        let again = run(&mut db, scene(), SEED, Mode::Apply).unwrap();
        assert_eq!((again.already_migrated, again.converted), (2, 0));
        assert_eq!(
            run(&mut db, scene(), SEED, Mode::Rollback)
                .unwrap()
                .restored,
            2
        );
        assert_eq!(snapshot(&mut db), old);
        assert_eq!(movie(&mut db), old_movie);

        run(&mut db, scene(), SEED, Mode::Apply).unwrap();
        db.execute(
            "UPDATE game_profiles SET state=state WHERE account_id='bot'",
            &[],
        )
        .unwrap();
        let live = snapshot(&mut db);
        assert!(run(&mut db, scene(), SEED, Mode::Rollback).is_err());
        assert_eq!(snapshot(&mut db), live);
    }
}
