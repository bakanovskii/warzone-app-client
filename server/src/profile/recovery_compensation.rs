use super::{journal, write_state};
use crate::{Error, Result, db::QueryRows, params, raid};
use postgres::GenericClient;
use warzone_app_client::{Scene, online::RAID};

#[derive(Default)]
pub struct Report {
    pub profiles: usize,
    pub troops: usize,
}

pub fn migrate(
    db: &mut impl GenericClient,
    scene: &Scene,
    seed: &str,
    wall: i64,
) -> Result<Option<Report>> {
    if db.execute(
        "INSERT INTO recovery_compensation_migrations(scene_seed) VALUES($1) ON CONFLICT DO NOTHING",
        params![seed],
    )? == 0 {
        return Ok(None);
    }
    db.batch_execute("LOCK TABLE game_profiles IN SHARE ROW EXCLUSIVE MODE")?;
    grant(db, scene, seed, wall).map(Some)
}

pub(super) fn grant(
    db: &mut impl GenericClient,
    scene: &Scene,
    seed: &str,
    wall: i64,
) -> Result<Report> {
    scan(db, scene, seed, wall, true)
}

pub fn preview(
    db: &mut impl GenericClient,
    scene: &Scene,
    seed: &str,
    wall: i64,
) -> Result<Report> {
    scan(db, scene, seed, wall, false)
}

fn scan(
    db: &mut impl GenericClient,
    scene: &Scene,
    seed: &str,
    wall: i64,
    apply: bool,
) -> Result<Report> {
    let mut report = Report::default();
    let mut cursor = String::new();
    loop {
        let rows = db.query_rows(
            r#"SELECT account_id,revision,state,raid_history,raid_progress
               FROM game_profiles
               WHERE scene_seed=$1 AND account_id>$2
                 AND (strpos(state,'"recoveryUntil"')>0 OR strpos(state,'"recoveryReady"')>0
                      OR strpos(state,'"mission":{')>0)
               ORDER BY account_id LIMIT 64"#,
            params![seed, cursor],
            |r| {
                Ok((
                    r.try_get::<_, String>(0)?,
                    r.try_get::<_, i64>(1)?,
                    r.try_get::<_, String>(2)?,
                    r.try_get::<_, Option<String>>(3)?,
                    r.try_get::<_, Option<String>>(4)?,
                ))
            },
        )?;
        if rows.is_empty() {
            break;
        }
        for (account, revision, raw, history, progress) in rows {
            cursor = account;
            let state = journal::decode(&raw, history.as_deref(), progress.as_deref())?;
            let raid_scene = if state
                .mission
                .as_ref()
                .is_some_and(|m| m.battle.mission == RAID)
                && let Some((_, mission)) = raid::current(db, &cursor)?
            {
                let mut context = scene.clone();
                raid::prepare_rules(&mut context, Some(&mission))?;
                Some(context)
            } else {
                None
            };
            let Some((next, count)) = state
                .compensate_unit_recoveries(raid_scene.as_ref().unwrap_or(scene), wall)
                .map_err(|error| Error::internal(format!("Recovery compensation: {error}")))?
            else {
                continue;
            };
            if apply {
                let materialized = progress
                    .as_ref()
                    .map(|_| serde_json::to_string(&state))
                    .transpose()?;
                db.execute(
                    "INSERT INTO recovery_compensation_backups
                        (scene_seed,account_id,revision,state,raid_history,raid_history_revision,view_state)
                     SELECT scene_seed,account_id,revision,coalesce($2::text,state),
                        CASE WHEN $2 IS NULL THEN raid_history END,
                        CASE WHEN $2 IS NULL THEN raid_history_revision END,view_state
                     FROM game_profiles WHERE account_id=$1 ON CONFLICT (scene_seed,account_id) DO NOTHING",
                    params![cursor, materialized],
                )?;
                let revision = u64::try_from(revision).map_err(Error::internal)?;
                write_state(db, &cursor, revision + 1, &next)?;
            }
            report.profiles += 1;
            report.troops += count;
        }
    }
    Ok(report)
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for temporary PostgreSQL tables"]
fn migration_backs_up_wounded_profiles_and_runs_once() {
    use warzone_app_client::production::State;
    let mut db = crate::db::test_database();
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let seed = "recovery-compensation-test";
    let wall = 1_800_000_000;
    let mut state = State::seed(&scene, seed.into()).unwrap();
    let roster = state.mission_roster(&scene);
    let fallen = &roster[0].uid;
    let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    assert!(
        state
            .record_pvp_unit_losses(&scene, [(fallen.as_str(), 2001)], now, wall)
            .unwrap()
    );
    let occupied = state.entities[&roster[1].uid].clone();
    state.entities.get_mut(fallen).unwrap()["x"] = occupied["x"].clone();
    state.entities.get_mut(fallen).unwrap()["y"] = occupied["y"].clone();
    let history = serde_json::to_string(&state.actions).unwrap();
    state.actions = Default::default();
    let raw = serde_json::to_string(&state).unwrap();
    db.execute(
        "INSERT INTO accounts(id,identity,base_code) VALUES('wounded','test:wounded','wounded')",
        &[],
    )
    .unwrap();
    db.execute(
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed,
           raid_history,raid_history_revision) VALUES('wounded',7,$1,$2,0,$3,$4,7)",
        params![raw, state.resources["level"], seed, history],
    )
    .unwrap();
    let report = preview(&mut db, &scene, seed, wall).unwrap();
    assert_eq!((report.profiles, report.troops), (1, 1));
    let mut tx = db.transaction().unwrap();
    let report = migrate(&mut tx, &scene, seed, wall).unwrap().unwrap();
    assert_eq!((report.profiles, report.troops), (1, 1));
    tx.commit().unwrap();
    let row = db
        .query_one(
            "SELECT revision,state FROM game_profiles WHERE account_id='wounded'",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, i64>(0), 8);
    let restored: State = serde_json::from_str(row.get(1)).unwrap();
    restored.validate(&scene).unwrap();
    assert!(
        restored
            .mission_roster(&scene)
            .iter()
            .any(|u| &u.uid == fallen)
    );
    let v = &restored.entities[fallen];
    assert_ne!((&v["x"], &v["y"]), (&occupied["x"], &occupied["y"]));
    let backup = db
        .query_one(
            "SELECT revision,state,raid_history FROM recovery_compensation_backups",
            &[],
        )
        .unwrap();
    assert_eq!(backup.get::<_, i64>(0), 7);
    assert_eq!(backup.get::<_, String>(1), raw);
    assert_eq!(backup.get::<_, String>(2), history);
    let mut tx = db.transaction().unwrap();
    assert!(migrate(&mut tx, &scene, seed, wall).unwrap().is_none());
    tx.commit().unwrap();
}
