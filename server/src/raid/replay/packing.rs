//! Compact only settled replays. The live recorder and settlement path do no
//! extra serialization, and a failed check rolls the whole move back.
use crate::{App, params};
use anyhow::ensure;
use std::time::Duration;

const DAY_MS: i64 = 86_400_000;
const OVERSIZE_RECHECK_MS: i64 = 7 * DAY_MS;
const MAX_STEPS: i64 = 4096;
const MAX_BYTES: i64 = 16 * 1024 * 1024;

pub(crate) fn spawn(app: App) {
    if std::env::var("WARZONE_REPLAY_PACKING").as_deref() == Ok("0") {
        return;
    }
    tokio::spawn(async move {
        let mut after = 0;
        let mut delay = 60;
        loop {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            let app = app.clone();
            let work = tokio::task::spawn_blocking(move || {
                let Some(mut db) = app.db.try_get() else {
                    return (after, Ok(false));
                };
                let mut cursor = after;
                let result = pack_one(&mut db, crate::now() * 1000, &mut cursor);
                (cursor, result)
            })
            .await;
            delay = 60;
            match work {
                Ok((cursor, result)) => {
                    after = cursor;
                    match result {
                        Ok(true) => delay = 10,
                        Ok(false) => {}
                        Err(e) => {
                            eprintln!("Replay packing stopped at battle {cursor} this pass: {e}")
                        }
                    }
                }
                Err(e) => eprintln!("Replay packing worker failed: {e}"),
            }
        }
    });
}

// Return true after handling one battle (packed or deferred). Wrap after each
// pass to pick up late settlements, transient failures and skipped locks.
pub(super) fn pack_one(
    db: &mut postgres::Client,
    now_ms: i64,
    after: &mut i64,
) -> anyhow::Result<bool> {
    let mut tx = db.transaction()?;
    tx.batch_execute("SET LOCAL lock_timeout='100ms'; SET LOCAL statement_timeout='2s'")?;
    let Some(row) = tx.query_opt(
        "SELECT b.battle_id FROM raid_replays b
         JOIN raid_results r ON r.id=b.result_id AND r.attacker=b.attacker AND r.defender=b.defender
         WHERE b.battle_id>$1 AND b.result_id IS NOT NULL AND b.packed_steps IS NULL
           AND b.format_version=1 AND b.started_ms <= $2 AND r.finished <= $2
           AND (b.pack_after_ms IS NULL OR b.pack_after_ms <= $3)
           AND NOT EXISTS (SELECT FROM active_raids a WHERE a.battle_id=b.battle_id)
           AND EXISTS (SELECT FROM raid_replay_steps s WHERE s.battle_id=b.battle_id)
         ORDER BY b.battle_id LIMIT 1 FOR UPDATE OF b SKIP LOCKED",
        params![*after, now_ms - DAY_MS, now_ms],
    )?
    else {
        *after = 0;
        return Ok(false);
    };
    let id: i64 = row.try_get(0)?;
    *after = id;
    // Count from the key index first so long games need no JSON expansion.
    let count: i64 = tx
        .query_one(
            "SELECT count(*) FROM (SELECT FROM raid_replay_steps WHERE battle_id=$1 LIMIT $2) s",
            params![id, MAX_STEPS + 1],
        )?
        .try_get(0)?;
    ensure!(count > 0, "missing replay steps");
    if count > MAX_STEPS || tx.query_one(
        "SELECT sum(octet_length(row_to_json(s)::text)) FROM raid_replay_steps s WHERE battle_id=$1",
        params![id],
    )?.try_get::<_, i64>(0)? > MAX_BYTES {
        let next = now_ms + OVERSIZE_RECHECK_MS;
        tx.execute(
            "UPDATE raid_replays SET pack_after_ms=$2 WHERE battle_id=$1",
            params![id, next],
        )?;
        tx.commit()?;
        eprintln!("Replay packing deferred battle={id} reason=size retry_ms={next}");
        return Ok(true);
    }
    let stored = tx.execute(
        "UPDATE raid_replays SET pack_after_ms=NULL, packed_steps=(
             SELECT jsonb_agg(s ORDER BY s.revision)
             FROM raid_replay_steps s WHERE s.battle_id=$1
         ) WHERE battle_id=$1 AND packed_steps IS NULL",
        params![id],
    )?;
    ensure!(stored == 1, "unexpected replay header");
    // Read the stored array back through the same composite type as the view.
    // Compare every field, including SQL NULL, before releasing the originals.
    let removed = tx.execute(
        "DELETE FROM raid_replay_steps s USING raid_replays b
         CROSS JOIN LATERAL jsonb_populate_recordset(NULL::raid_replay_steps, b.packed_steps) p
         WHERE b.battle_id=$1 AND s.battle_id=$1 AND p.revision=s.revision
           AND s IS NOT DISTINCT FROM p",
        params![id],
    )?;
    ensure!(removed == count as u64, "replay round trip mismatch");
    tx.commit()?;
    Ok(true)
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn oversized_replays_keep_steps_and_wait_between_passes() {
    let mut db = crate::db::test_database();
    db.batch_execute(r#"
        INSERT INTO accounts(id,identity,base_code) VALUES ('a','a','a'),('d','d','d');
        INSERT INTO raid_results(id,attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron)
        SELECT i,'a','d','A',1,false,0,10,0,0 FROM generate_series(1,3) i;
        INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment,result_id,attacker_honor_delta)
        SELECT 'a','d',1,1,'v1','seed','{}','{}',i,0 FROM generate_series(1,3) i;
        INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events)
        SELECT 1,i,i,'v1','"Skip"','[]' FROM generate_series(1,4097) i;
        INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events)
        SELECT 2,i,i,'v1','"Skip"',to_jsonb(repeat('x', 1024*1024)) FROM generate_series(1,16) i;
        INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events)
        VALUES(3,1,1,'v1','"Skip"','[]');
    "#).unwrap();
    let mut cursor = 0;
    let now = DAY_MS + 2;
    for battle in 1..=3 {
        assert!(pack_one(&mut db, now, &mut cursor).unwrap());
        assert_eq!(cursor, battle);
    }
    let next = now + OVERSIZE_RECHECK_MS;
    let saved = db
        .query_one(
            "SELECT count(*) FILTER (WHERE pack_after_ms=$1 AND packed_steps IS NULL),
                bool_and((battle_id=3)=(packed_steps IS NOT NULL)),
                (SELECT count(*) FROM raid_replay_all_steps)
         FROM raid_replays",
            params![next],
        )
        .unwrap();
    assert_eq!(saved.get::<_, i64>(0), 2);
    assert!(saved.get::<_, bool>(1));
    assert_eq!(saved.get::<_, i64>(2), 4097 + 16 + 1);
    // Neither a cursor reset nor re-running the schema forgets the deferral.
    cursor = 0;
    db.batch_execute(&crate::db::RAID_REPLAY_SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    assert!(!pack_one(&mut db, next - 1, &mut cursor).unwrap());
    assert!(pack_one(&mut db, next, &mut cursor).unwrap());
    assert_eq!(cursor, 1);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn packing_is_reversible_and_skips_active_recent_and_unsupported_replays() {
    let mut db = crate::db::test_database();
    db.batch_execute(r#"
        INSERT INTO accounts(id,identity,base_code) VALUES ('a','a','a'),('d','d','d');
        INSERT INTO raid_results(id,attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron)
        SELECT i,'a','d','A',CASE WHEN i=2 THEN 99 ELSE 1 END,false,0,10,0,0 FROM generate_series(1,5) i;
        INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment,result_id,attacker_honor_delta)
        SELECT 'a','d',1,CASE WHEN i=3 THEN 2 ELSE 1 END,'v1','seed','{}','{}',
               CASE WHEN i<6 THEN i END,CASE WHEN i<6 THEN 1 END FROM generate_series(1,6) i;
        INSERT INTO active_raids(attacker,defender,mission,battle_id) VALUES('a','d','{}',4);
        INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events,battle_delta,defence_ai,defence_ai_micros)
        SELECT b,2*i,i,'v1','"Skip"','[{"tick":1}]',
               CASE WHEN b=1 THEN 'null'::jsonb WHEN i>10 THEN '{"set":{"score":1}}'::jsonb END,
               CASE WHEN i>5 THEN 'model' END,i*1000
        FROM generate_series(1,6) b, generate_series(1,64) i;
        CREATE TEMP TABLE original AS SELECT * FROM raid_replay_steps;
    "#).unwrap();
    let mut cursor = 0;
    // JSON null and SQL NULL are different. Refuse an inexact conversion,
    // roll it back and continue with the next eligible battle.
    let now = DAY_MS + 2;
    let err = pack_one(&mut db, now, &mut cursor).unwrap_err();
    assert!(err.to_string().contains("round trip"), "{err:?}");
    assert_eq!(cursor, 1);
    assert!(pack_one(&mut db, now, &mut cursor).unwrap());
    assert_eq!(cursor, 5);
    assert!(!pack_one(&mut db, now, &mut cursor).unwrap());
    assert_eq!(cursor, 0);
    let unchanged = "SELECT NOT EXISTS ((TABLE original EXCEPT ALL TABLE raid_replay_all_steps)
                     UNION ALL (TABLE raid_replay_all_steps EXCEPT ALL TABLE original))";
    assert!(db.query_one(unchanged, &[]).unwrap().get::<_, bool>(0));
    assert!(
        db.query_one(
            "SELECT count(*)=5*64 AND bool_and(battle_id<>5) FROM raid_replay_steps",
            &[]
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    // Reinitialization on the next boot must preserve all stored rows.
    db.batch_execute(&crate::db::RAID_REPLAY_SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    assert!(db.query_one(unchanged, &[]).unwrap().get::<_, bool>(0));
    for _ in 0..2 {
        db.batch_execute(include_str!("../../../../tools/pvp/replay_restore.sql"))
            .unwrap();
        assert!(db.query_one(unchanged, &[]).unwrap().get::<_, bool>(0));
        assert_eq!(
            db.query_one("SELECT count(*) FROM raid_replay_steps", &[])
                .unwrap()
                .get::<_, i64>(0),
            384
        );
    }
}
