//! Real PostgreSQL regressions for the searchable projection of saved profiles.
use crate::{
    db::{ProfileLookup, QueryRows},
    params, raid,
};
use postgres::{Client, GenericClient};
use std::{path::Path, sync::OnceLock};
use warzone_app_client::{Scene, production::State};

fn scene() -> &'static Scene {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    SCENE.get_or_init(|| {
        Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap()
    })
}
fn account(db: &mut Client, id: &str) {
    db.execute(
        "INSERT INTO accounts(id,identity,base_code) VALUES($1,$1,$1)",
        params![id],
    )
    .unwrap();
}
fn insert(db: &mut Client, id: &str, state: &State) {
    account(db, id);
    let lookup = ProfileLookup::from(state);
    db.execute(
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
         VALUES($1,3,$2,$3,$4,$5)",
        params![
            id,
            serde_json::to_string(state).unwrap(),
            lookup.level,
            lookup.honor,
            lookup.seed
        ],
    )
    .unwrap();
}
fn row(db: &mut impl GenericClient, id: &str) -> (i64, String, i64, i64, String) {
    let row = db
        .query_one(
            "SELECT revision,state,base_level,base_honor,scene_seed
        FROM game_profiles WHERE account_id=$1",
            params![id],
        )
        .unwrap();
    (row.get(0), row.get(1), row.get(2), row.get(3), row.get(4))
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn existing_profiles_get_lookup_fields_without_changing_saves_and_restart_skips_decoding() {
    let mut db = crate::db::test_database();
    // The legacy fixture predates recovery backups and their profile foreign key.
    db.batch_execute(
        "DROP TABLE pg_temp.recovery_compensation_backups;
         DROP TABLE pg_temp.game_profiles;
         CREATE TEMP TABLE game_profiles(
             account_id TEXT PRIMARY KEY REFERENCES accounts(id),
             revision BIGINT NOT NULL, state TEXT NOT NULL
         );",
    )
    .unwrap();
    for (id, honor) in [("old", Some(123)), ("no-honor", None)] {
        account(&mut db, id);
        let mut value = serde_json::json!({"resources":{"level":11},"seed_sha256":"legacy","systems":{"preferences":{}}});
        if let Some(honor) = honor {
            value["systems"]["preferences"]["honor"] = honor.into();
        }
        let raw = serde_json::to_string_pretty(&value).unwrap();
        db.execute(
            "INSERT INTO game_profiles VALUES($1,7,$2)",
            params![id, raw],
        )
        .unwrap();
    }
    let before: Vec<(String, i64, String)> = db
        .query(
            "SELECT account_id,revision,state FROM game_profiles ORDER BY account_id",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    let schema = crate::db::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE");
    db.batch_execute(&schema).unwrap();
    for (id, revision, raw) in before {
        let saved = row(&mut db, &id);
        assert_eq!((saved.0, saved.1), (revision, raw));
        assert_eq!(
            (saved.2, saved.3, saved.4),
            (11, if id == "old" { 123 } else { 0 }, "legacy".into())
        );
    }
    // Existing projections must not decode old saves on every API restart.
    db.batch_execute("UPDATE game_profiles SET state='opaque saved bytes'")
        .unwrap();
    db.batch_execute(&schema).unwrap();
    assert_eq!(row(&mut db, "old").1, "opaque saved bytes");
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn compatible_pack_upgrades_keep_hospital_wounds_and_raid_history() {
    use super::hospital_release::install;
    use warzone_app_client::save::digest;
    let legacy = br#"{"construction":{"buildings":{}}}"#;
    let hospital = br#"{"construction":{"buildings":{"1051":{}}}}"#;
    let mut scene = scene().clone();
    scene.provenance["compatible_native_seeds"] =
        serde_json::json!([digest(legacy), digest(hospital)]);
    let mut db = crate::db::test_database();
    let mut tx = db.transaction().unwrap();
    tx.batch_execute("SET LOCAL search_path TO pg_temp")
        .unwrap();
    let previous = digest(hospital);
    assert!(
        install(&mut tx, &scene, legacy, &previous, 1_800_000_000)
            .unwrap()
            .is_some()
    );
    // The following deliberately minimal profile cannot be decoded by a second
    // compensation pass. A compatible pack only changes its scene identity.
    let raw = serde_json::json!({"seed_sha256":previous,"recoveryUntil":42}).to_string();
    tx.batch_execute("INSERT INTO accounts VALUES('base','base','base')")
        .unwrap();
    tx.execute(
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed,
         view_state,raid_history,raid_progress) VALUES('base',10,$1,9,0,$2,$1,'past','ongoing')",
        params![raw, previous],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO profile_action_archive(account_id,revision,through_sequence,scene_seed,
        actions,checkpoint_hash,original_state) VALUES('base',1,1,$1,'[]','checksum','original')",
        params![previous],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO profile_action_receipts VALUES('base','id','abc',$1)",
        params![raw],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO land_price_migrations VALUES($1)",
        params![previous],
    )
    .unwrap();
    let new = digest(b"next");
    assert!(install(&mut tx, &scene, b"{}", &new, 1_800_000_000).is_err());
    for _ in 0..2 {
        assert!(
            install(&mut tx, &scene, hospital, &new, 1_800_000_000)
                .unwrap()
                .is_none()
        );
    }
    let updated = raw.replace(&previous, &new);
    assert_eq!(
        row(&mut tx, "base"),
        (10, updated.clone(), 9, 0, new.clone())
    );
    assert!(
        tx.query_opt(
            "SELECT 1 FROM game_profiles g JOIN profile_action_archive a USING(account_id)
         JOIN profile_action_receipts r USING(account_id)
         WHERE a.scene_seed=$1 AND a.original_state='original' AND g.view_state=$2 AND r.reply=$2
         AND g.raid_history='past' AND g.raid_progress='ongoing'
         AND EXISTS(SELECT 1 FROM recovery_compensation_migrations WHERE scene_seed=$1)
         AND EXISTS(SELECT 1 FROM land_price_migrations WHERE scene_seed=$1)",
            params![new, updated],
        )
        .unwrap()
        .is_some()
    );
    tx.rollback().unwrap();
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn profile_write_commits_or_rolls_back_save_and_lookup_together() {
    let mut db = crate::db::test_database();
    let mut state = State::seed(scene(), "lookup".into()).unwrap();
    insert(&mut db, "player", &state);
    let before = row(&mut db, "player");
    state.resources.insert("level".into(), 9);
    state.systems.as_mut().unwrap().set("honor".into(), 4321);
    state.seed_sha256 = "replacement".into();
    {
        let mut tx = db.transaction().unwrap();
        crate::profile::write_state(&mut tx, "player", 4, &state).unwrap();
        let saved = row(&mut tx, "player");
        assert_eq!(
            (saved.0, saved.2, saved.3, saved.4),
            (4, 9, 4321, "replacement".into())
        );
        assert_eq!(
            serde_json::from_str::<State>(&saved.1).unwrap().resources["level"],
            9
        );
        tx.rollback().unwrap();
    }
    assert_eq!(row(&mut db, "player"), before);
    crate::profile::write_state(&mut db, "player", 4, &state).unwrap();
    let saved = row(&mut db, "player");
    assert_eq!(
        (saved.0, saved.2, saved.3, saved.4),
        (4, 9, 4321, "replacement".into())
    );
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn raid_history_is_lossless_across_writes_cold_reads_and_checkpointing() {
    use super::journal;
    use warzone_app_client::production::Action;

    let mut db = crate::db::test_database();
    let mut original = State::seed(scene(), "raid-journal".into()).unwrap();
    original.actions = (1..=2048)
        .map(|sequence| Action {
            shop: None,
            source: None,
            sequence,
            at: 1,
            at_ms: None,
            uid: "test".into(),
            recipe: 0,
            kind: "test_receipt".into(),
            gains: Default::default(),
            entropy: vec![],
            quest_events_pending: vec![],
        })
        .collect();
    insert(&mut db, "player", &original);
    let mut first = original.clone();
    let mut receipt = first.actions.last().unwrap().clone();
    receipt.sequence += 1;
    first.actions.push(receipt);
    let cache = journal::Cache::default();
    {
        let mut tx = db.transaction().unwrap();
        let written = journal::write(&mut tx, "player", 4, &original, &mut first, None).unwrap();
        assert_eq!(written.history, Some((4, 2048)));
        cache
            .remember_write(&mut tx, "player", &first, written.history)
            .unwrap();
        tx.rollback().unwrap();
    }
    let loaded = journal::load(&mut db, &cache, "player").unwrap().unwrap();
    assert_eq!(loaded.revision, 3);
    assert_eq!(loaded.state.actions, original.actions);
    assert!(loaded.history.is_none());
    let written = journal::write(&mut db, "player", 4, &original, &mut first, None).unwrap();
    cache
        .remember_write(&mut db, "player", &first, written.history)
        .unwrap();
    let loaded = journal::load(&mut db, &cache, "player").unwrap().unwrap();
    assert_eq!(loaded.revision, 4);
    assert!(loaded.decode.is_zero());
    assert_eq!(loaded.history, Some((4, 2048)));
    assert_eq!(loaded.state.actions, first.actions);
    // The rolled-back version was a miss, the committed version was a hit.
    let (entries, bytes, hits, misses) = cache.usage();
    assert_eq!((entries, hits, misses), (1, 1, 1));
    assert!(bytes > 0);
    assert_eq!(cache.usage(), (entries, bytes, 0, 0));
    let mut second = first.clone();
    let mut receipt = second.actions.last().unwrap().clone();
    receipt.sequence += 1;
    second.actions.push(receipt);
    journal::write(&mut db, "player", 5, &first, &mut second, loaded.history).unwrap();
    for cache in [&cache, &journal::Cache::default()] {
        let loaded = journal::load(&mut db, cache, "player").unwrap().unwrap();
        assert_eq!(loaded.history, Some((4, 2048)));
        assert_eq!(loaded.revision, 5);
        assert_eq!(
            serde_json::to_value(loaded.state).unwrap(),
            serde_json::to_value(&second).unwrap()
        );
    }
    assert_eq!(
        serde_json::from_str::<State>(&row(&mut db, "player").1)
            .unwrap()
            .actions
            .len(),
        2
    );
    // A changed row must never borrow a cached prefix from a rolled-back
    // transaction, even if the next transaction reuses the same revision.
    let mut rolled_back = second.clone();
    rolled_back.actions[0].recipe = 77;
    {
        let mut tx = db.transaction().unwrap();
        journal::write(
            &mut tx,
            "player",
            6,
            &rolled_back.clone(),
            &mut rolled_back,
            None,
        )
        .unwrap();
        let tentative = journal::load(&mut tx, &cache, "player").unwrap().unwrap();
        assert_eq!(tentative.revision, 6);
        tx.rollback().unwrap();
    }
    let mut replacement = second.clone();
    replacement.actions[0].recipe = 88;
    journal::write(
        &mut db,
        "player",
        6,
        &replacement.clone(),
        &mut replacement,
        None,
    )
    .unwrap();
    let committed = journal::load(&mut db, &cache, "player").unwrap().unwrap();
    assert_eq!(committed.state.actions[0].recipe, 88);
    assert_eq!(committed.history, Some((6, second.actions.len())));
    let second = committed.state;
    let loaded_history = committed.history;
    let mut edited = second.clone();
    edited.actions[0].recipe = 42;
    journal::write(&mut db, "player", 7, &second, &mut edited, loaded_history).unwrap();
    let loaded = journal::load(&mut db, &cache, "player").unwrap().unwrap();
    assert!(loaded.history.is_none());
    assert_eq!(loaded.state.actions, edited.actions);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn fast_profile_compression_preserves_saved_json_and_survives_restart() {
    let mut db = crate::db::test_database();
    let compression: String = db
        .query_one(
            "SELECT attcompression::text FROM pg_attribute
         WHERE attrelid='game_profiles'::regclass AND attname='state'",
            &[],
        )
        .unwrap()
        .get(0);
    if compression != "l" {
        // PostgreSQL builds without LZ4 keep their existing storage policy.
        return;
    }
    let state = State::seed(scene(), "compression".into()).unwrap();
    insert(&mut db, "compression", &state);
    let saved = row(&mut db, "compression");
    let stored: Option<String> = db
        .query_one(
            "SELECT pg_column_compression(state) FROM game_profiles WHERE account_id='compression'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(stored.as_deref(), Some("lz4"));
    assert_eq!(saved.1, serde_json::to_string(&state).unwrap());
    db.batch_execute(&crate::db::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    assert_eq!(row(&mut db, "compression"), saved);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn manual_league_grants_use_the_current_week_and_rank() {
    let mut db = crate::db::test_database();
    db.batch_execute(&crate::db::TEST_GRANTS.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    for (version, rank) in [(4i64, 50i64), (5, 50), (5, 51)] {
        let player = format!("prize-{version}-{rank}");
        let ends = 1_900_000_000 + version;
        let mut state = State::seed(scene(), "prizes".into()).unwrap();
        insert(&mut db, &player, &state);
        db.execute("INSERT INTO league_season VALUES(1,$1) ON CONFLICT(singleton) DO UPDATE SET ends=excluded.ends",params![ends]).unwrap();
        crate::seasons::pin_schedule(&mut db, ends, version).unwrap();
        db.execute(
            "INSERT INTO local_test_grants(account_id,league,rank,banknotes) VALUES($1,3,$2,0)",
            params![player, rank],
        )
        .unwrap();
        assert!(
            crate::seasons::deliver_test(&mut db, scene(), &player, &mut state, ends - 1).unwrap()
        );
        let reward = crate::seasons::pending_notice(&mut db, &player)
            .unwrap()
            .unwrap()
            .reward;
        assert_eq!(reward.banknotes, if rank == 51 { 50 } else { 100 });
        assert_eq!(reward.skalov, version == 4);
        assert_eq!(reward.scout, version == 5 && rank == 50);
        assert!(
            !crate::seasons::deliver_test(&mut db, scene(), &player, &mut state, ends - 1).unwrap()
        );
    }
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn standings_keep_ties_own_rank_and_eligibility_without_reading_saved_json() {
    let mut db = crate::db::test_database();
    for i in 0..63 {
        let id = format!("p{i:03}");
        account(&mut db, &id);
        let level = if i == 61 { 4 } else { 10 };
        let seed = if i == 62 { "other" } else { "rank" };
        let raw = serde_json::json!({"resources":{"level":level},"seed_sha256":seed,
            "systems":{"preferences":{"honor":1234}}})
        .to_string();
        db.execute(
            "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
            VALUES($1,0,$2,$3,1234,$4)",
            params![id, raw, level as i64, seed],
        )
        .unwrap();
        db.execute(
            "INSERT INTO league_week_scores VALUES(2000000000,$1,100)",
            params![id],
        )
        .unwrap();
    }
    // Reference the old JSON-based ranking with the exact original tie order.
    let reference = raid::RANKS
        .replace(
            "g.base_level",
            "(g.state::jsonb->'resources'->>'level')::bigint",
        )
        .replace("g.scene_seed", "(g.state::jsonb->>'seed_sha256')");
    let limits = warzone_app_client::online::LEAGUE_LIMITS;
    let expected: Vec<(i64, i64, String, i64, i64)> = db
        .query(
            &format!(
                "{reference} SELECT rank,league,account_id,level,honor FROM ranks
        WHERE rank<=50 OR account_id=$6 ORDER BY league,rank"
            ),
            params![
                "rank",
                limits[0].1,
                limits[1].1,
                limits[2].1,
                2000000000i64,
                "p060"
            ],
        )
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4)))
        .collect();
    // Ranking must work even when the bulky state is unavailable to the query.
    db.batch_execute("UPDATE game_profiles SET state='opaque saved bytes'")
        .unwrap();
    crate::seasons::pin_schedule(&mut db, 2_000_000_000, 1).unwrap();
    let actual = raid::standings(&mut db, "p060", "rank", 2000000000).unwrap();
    assert_eq!(actual.len(), 51);
    let actual: Vec<_> = actual
        .iter()
        .map(|r| {
            (
                r.rank as i64,
                r.league as i64,
                r.base_code.clone(),
                r.level,
                r.honor,
            )
        })
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(actual.last().unwrap().0, 61);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn search_keeps_filters_and_falls_back_without_decoding_unselected_profiles() {
    let mut db = crate::db::test_database();
    let mut state = State::seed(scene(), "lookup".into()).unwrap();
    state.resources.insert("level".into(), 5);
    insert(&mut db, "a", &state);
    for id in [
        "b-empty",
        "c-protected",
        "d-protected",
        "e-cooldown",
        "f-skip",
        "g-valid",
        "h-unused",
    ] {
        let mut candidate = state.clone();
        if id == "b-empty" {
            candidate
                .entities
                .retain(|_, e| e["type"].as_i64() != Some(1000));
        }
        if id == "h-unused" {
            candidate.systems.as_mut().unwrap().set("honor".into(), 999);
        }
        insert(&mut db, id, &candidate);
    }
    let mut wrong = state.clone();
    wrong.seed_sha256 = "other".into();
    insert(&mut db, "a-other", &wrong);
    let mut low = state.clone();
    low.resources.insert("level".into(), 4);
    insert(&mut db, "a-low", &low);
    db.batch_execute("UPDATE game_profiles SET state='not JSON' WHERE account_id='h-unused';
        INSERT INTO player_presence VALUES('g-valid',2000);
        UPDATE game_profiles SET truce_until=2 WHERE account_id='c-protected';
        INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment)
         VALUES('a','d-protected',0,1,'test','lookup','{}','{}');
        INSERT INTO active_raids(attacker,defender,mission,protected_until_ms,battle_id)
         SELECT 'a','d-protected','{}',2000,battle_id FROM raid_replays;
        INSERT INTO raid_cooldowns VALUES('a','e-cooldown',1000);").unwrap();
    let found = raid::find(
        scene(),
        "lookup",
        &mut db,
        "a",
        &state,
        Some("f-skip"),
        1001,
    )
    .unwrap();
    assert_eq!(found.0, "g-valid");
    assert_eq!(found.1.opponent.as_ref().unwrap().level, 5);
    let expired = raid::find(
        scene(),
        "lookup",
        &mut db,
        "a",
        &state,
        Some("f-skip"),
        2001,
    )
    .unwrap();
    assert_eq!(expired.0, "c-protected");
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn truce_blocks_new_attacks_until_expiry_and_preserves_saved_raids() {
    let mut db = crate::db::test_database();
    let mut state = State::seed(scene(), "truce".into()).unwrap();
    state.resources.insert("level".into(), 5);
    insert(&mut db, "visitor", &state);
    insert(&mut db, "buyer", &state);
    let find =
        |db: &mut Client, now| raid::find(scene(), "truce", db, "visitor", &state, None, now);
    let (target, mission) = find(&mut db, 1000).unwrap();
    assert_eq!(target, "buyer");
    db.execute(
        "INSERT INTO active_raids(attacker,defender,mission,protected_until_ms)
         VALUES('visitor',$1,$2,0)",
        params![target, serde_json::to_string(&mission).unwrap()],
    )
    .unwrap();

    let mut protected = state.clone();
    protected
        .systems
        .as_mut()
        .unwrap()
        .set("truceUntil".into(), 7202);
    super::write_state(&mut db, "buyer", 4, &protected).unwrap();
    let expiry = 7_202_000;
    assert!(find(&mut db, expiry - 1).is_err());
    // Even a target selected before the purchase must be checked at battle start.
    assert!(raid::ensure_available(&mut db, "visitor", &target, expiry - 1).is_err());
    assert!(raid::ensure_available(&mut db, "buyer", "visitor", expiry - 1).is_ok());
    assert_eq!(
        raid::current(&mut db, "visitor").unwrap().unwrap().0,
        target
    );
    assert!(raid::ensure_available(&mut db, "visitor", &target, expiry).is_ok());
    assert_eq!(find(&mut db, expiry).unwrap().0, target);

    // Clearing the buyer's truce on their own attack must re-open the base immediately.
    super::write_state(&mut db, "buyer", 5, &state).unwrap();
    assert!(raid::ensure_available(&mut db, "visitor", &target, expiry - 1).is_ok());
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn online_truce_survives_reload_and_scouting_but_ends_on_attack() {
    use super::{ActionTiming, journal, simulate_turn, write_state};
    use warzone_app_client::{
        mission::Command,
        online::{Operation, RAID},
        truce::MID,
    };
    let scene = scene();
    if !scene
        .construction
        .as_ref()
        .is_some_and(|c| c.buildings.contains_key(&MID))
    {
        return; // Mobile-only packs do not contain the Foreign Ministry.
    }
    let mut db = crate::db::test_database();
    let mut player = State::seed(scene, "truce".into()).unwrap();
    crate::bots::fixtures::seed(&mut player, scene, "ai-rifles").unwrap();
    insert(&mut db, "other", &player);
    let mut wall = player.last_action_time + 1;
    crate::bots::fixtures::build(&mut player, scene, MID, &mut wall, &mut || Ok(17)).unwrap();
    insert(&mut db, "buyer", &player);
    let turn = |scene: &Scene, state: &State, op| {
        simulate_turn(&op, state, scene, wall * 1000, &mut ActionTiming::default())
            .unwrap()
            .unwrap()
            .0
    };
    let buy = Operation::Truce {
        item: 4579,
        use_item: false,
    };
    let activate = Operation::Truce {
        item: 4579,
        use_item: true,
    };
    let paid = turn(scene, &player, buy);
    assert_eq!(
        paid.resources["realMoney"],
        player.resources["realMoney"] - 1
    );
    assert_eq!(paid.truce_until(), 0);
    write_state(&mut db, "buyer", 4, &paid).unwrap();
    let reload = |db: &mut Client| {
        journal::load(db, &journal::Cache::default(), "buyer")
            .unwrap()
            .unwrap()
            .state
    };
    let protected = turn(scene, &reload(&mut db), activate);
    write_state(&mut db, "buyer", 5, &protected).unwrap();
    let restored = reload(&mut db);
    restored.validate(scene).unwrap();
    assert_eq!(restored.truce_until(), wall + 7200);
    assert_eq!(restored.inventory["4579"], 0);
    assert!(raid::ensure_available(&mut db, "other", "buyer", wall * 1000).is_err());
    let (_, mission) = raid::find(
        scene,
        "truce",
        &mut db,
        "buyer",
        &restored,
        None,
        wall * 1000,
    )
    .unwrap();
    let mut context = scene.clone();
    raid::prepare_rules(&mut context, Some(&mission)).unwrap();
    let scout = turn(
        &context,
        &restored,
        Operation::Mission(Command::Open(RAID.into())),
    );
    let battle = &scout.mission.as_ref().unwrap().battle;
    let combat = context.combat.as_ref().unwrap();
    let cell = combat.missions[RAID]
        .zones
        .iter()
        .filter(|z| z.kind == 2)
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .find(|&cell| battle.placement_cell(combat, cell, 2001).is_some())
        .unwrap();
    let placed = turn(
        &context,
        &scout,
        Operation::Mission(Command::Place(cell, 2001)),
    );
    assert_eq!(placed.truce_until(), restored.truce_until());
    let fighting = turn(&context, &placed, Operation::Mission(Command::Start));
    write_state(&mut db, "buyer", 6, &fighting).unwrap();
    assert_eq!(reload(&mut db).truce_until(), 0);
    assert!(raid::ensure_available(&mut db, "other", "buyer", wall * 1000).is_ok());
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn search_exhausts_levels_in_rings_then_rotates_old_previews() {
    let mut db = crate::db::test_database();
    let mut player = State::seed(scene(), "rings".into()).unwrap();
    player.resources.insert("level".into(), 10);
    insert(&mut db, "viewer", &player);
    for (id, level) in [
        ("near-a", 10),
        ("near-b", 10),
        ("nine", 9),
        ("eleven", 11),
        ("eight", 8),
        ("twelve", 12),
        ("five", 5),
        ("twenty-five", 25),
        ("forty", 40),
    ] {
        let mut state = player.clone();
        state.resources.insert("level".into(), level);
        insert(&mut db, id, &state);
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut gaps = Vec::new();
    let mut skip = None;
    for preview in 1..=6i64 {
        let (id, mission) = raid::find(
            scene(),
            "rings",
            &mut db,
            "viewer",
            &player,
            skip.as_deref(),
            1001,
        )
        .unwrap();
        assert!(seen.insert(id.clone()));
        gaps.push((mission.opponent.unwrap().level - 10).abs());
        db.execute(
            "INSERT INTO opponent_visits VALUES('viewer',$1,$2)",
            params![id, preview],
        )
        .unwrap();
        raid::record_preview(&mut db, "viewer").unwrap();
        skip = Some(id);
    }
    assert_eq!(gaps, vec![0, 0, 1, 1, 2, 2]);
    let mut repeated = std::collections::BTreeSet::new();
    let mut distant = 0;
    for preview in 7..=78i64 {
        let (id, mission) = raid::find(
            scene(),
            "rings",
            &mut db,
            "viewer",
            &player,
            skip.as_deref(),
            1001,
        )
        .unwrap();
        let gap = (mission.opponent.unwrap().level - 10).abs();
        if raid::distant_direction("viewer", preview - 1) == 0 {
            assert!(gap <= 2, "A regular search escaped the nearby pool: {gap}");
            repeated.insert(id.clone());
        } else {
            assert!(gap >= 5);
            distant += 1;
        }
        db.execute(
            "INSERT INTO opponent_visits VALUES('viewer',$1,$2)
             ON CONFLICT(attacker,defender) DO UPDATE SET last_seen=excluded.last_seen",
            params![id, preview],
        )
        .unwrap();
        raid::record_preview(&mut db, "viewer").unwrap();
        skip = Some(id);
    }
    assert_eq!(repeated.len(), 6);
    assert!(distant >= 5);
    let count: i64 = db
        .query_row(
            "SELECT previews FROM pvp_search_progress WHERE account_id='viewer'",
            &[],
            |r| r.try_get(0),
        )
        .unwrap();
    {
        let mut tx = db.transaction().unwrap();
        raid::record_preview(&mut tx, "viewer").unwrap();
    }
    assert_eq!(
        db.query_row(
            "SELECT previews FROM pvp_search_progress WHERE account_id='viewer'",
            &[],
            |r| r.try_get::<_, i64>(0)
        )
        .unwrap(),
        count
    );
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn rare_previews_alternate_distant_sides_and_fall_back_when_unavailable() {
    let mut db = crate::db::test_database();
    let mut player = State::seed(scene(), "rare".into()).unwrap();
    player.resources.insert("level".into(), 15);
    insert(&mut db, "viewer", &player);
    for (id, level) in [("near", 15), ("low", 5), ("high", 40)] {
        let mut state = player.clone();
        state.resources.insert("level".into(), level);
        insert(&mut db, id, &state);
    }
    let step = (8..20i64)
        .find(|n| raid::distant_direction("viewer", *n) != 0)
        .unwrap();
    let mut levels = Vec::new();
    for preview in [step, step + 12] {
        db.execute("INSERT INTO pvp_search_progress VALUES('viewer',$1) ON CONFLICT(account_id) DO UPDATE SET previews=excluded.previews",params![preview]).unwrap();
        let (_, mission) =
            raid::find(scene(), "rare", &mut db, "viewer", &player, None, 1001).unwrap();
        levels.push(mission.opponent.unwrap().level);
    }
    levels.sort();
    assert_eq!(levels, vec![5, 40]);
    db.batch_execute("UPDATE game_profiles SET truce_until=2 WHERE account_id='low'; INSERT INTO raid_cooldowns VALUES('viewer','high',1000)").unwrap();
    let (id, _) = raid::find(scene(), "rare", &mut db, "viewer", &player, None, 1001).unwrap();
    assert_eq!(id, "near");
    for account in ["viewer", "another-player"] {
        assert!((0..8).all(|n| raid::distant_direction(account, n) == 0));
        assert_eq!(
            (8..152)
                .filter(|n| raid::distant_direction(account, *n) != 0)
                .count(),
            12
        );
    }
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn counterattack_uses_frozen_base_and_only_refunds_a_win_once() {
    use warzone_app_client::{mission::Command, online::RAID, pvp::Loot};
    let mut db = crate::db::test_database();
    let mut player = State::seed(scene(), "revenge-both".into()).unwrap();
    crate::bots::fixtures::seed(&mut player, scene(), "ai-rifles").unwrap();
    let now = super::clock();
    let end = now / 1000 + 86400;
    let mut defender = player.clone();
    defender.resources.insert("fuel".into(), 17);
    defender.sync_preferences();
    insert(&mut db, "defender", &defender);
    insert(&mut db, "attacker", &player);
    db.batch_execute(
        "INSERT INTO profile_action_receipts VALUES('defender','previous','abc','stale wallet')",
    )
    .unwrap();
    let cache = super::journal::Cache::default();
    let previous = super::journal::load(&mut db, &cache, "defender")
        .unwrap()
        .unwrap();
    crate::seasons::pin_schedule(&mut db, end, 1).unwrap();
    let mission = raid::target(scene(), "Defender".into(), &defender, 14, now / 1000).unwrap();
    let mut context = scene().clone();
    raid::prepare_rules(&mut context, Some(&mission)).unwrap();
    let mut attack = player
        .mission_apply_with_entropy(&context, &Command::Open(RAID.into()), now / 1000, || Ok(17))
        .unwrap()
        .0;
    db.execute(
        "INSERT INTO active_raids(attacker,defender,mission,protected_until_ms)
        VALUES('attacker','defender',$1,0)",
        params![serde_json::to_string(&mission).unwrap()],
    )
    .unwrap();
    raid::store_counter_snapshot(&mut db, scene(), "attacker", &attack, "defender", now).unwrap();
    let replay: i64 = db.query_row(
        r#"INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment)
            VALUES('attacker','defender',$1,1,'test','revenge-both',$2::text::jsonb,'{"units":[]}') RETURNING battle_id"#,
        params![now,serde_json::to_string(&mission).unwrap()], |r|r.try_get(0)).unwrap();
    db.execute("UPDATE active_raids SET battle_id=$1", params![replay])
        .unwrap();
    raid::record_start(&mut db, "attacker", "defender", now).unwrap();
    assert!(raid::ensure_available(&mut db, "third", "defender", now + 1).is_err());
    let battle = &mut attack.mission.as_mut().unwrap().battle;
    battle.result = Some("win".into());
    battle.pvp.as_mut().unwrap().loot = vec![Loot {
        uid: "mock".into(),
        contents: [0; 3],
        stolen: [100, 90, 4],
    }];
    let id = raid::settle(
        &mut db, &context, "attacker", "defender", &attack, &mission, now, end,
    )
    .unwrap();
    db.execute(
        "UPDATE raid_replays SET result_id=$1,attacker_honor_delta=0 WHERE battle_id=$2",
        params![id, replay],
    )
    .unwrap();
    db.execute(r#"INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events)
        VALUES($1,1,1,'test','"Skip"','[]')"#,params![replay]).unwrap();
    assert_eq!(
        raid::replay::recording(&mut db, "defender", id)
            .unwrap()
            .steps
            .len(),
        1
    );
    assert!(raid::replay::recording(&mut db, "attacker", id).is_err());
    let saved = row(&mut db, "defender");
    assert_eq!(saved.0, 4);
    let buyer: State = serde_json::from_str(&saved.1).unwrap();
    let latest = super::journal::load(&mut db, &cache, "defender")
        .unwrap()
        .unwrap();
    assert_eq!(latest.state.resources, buyer.resources);
    assert_eq!(latest.revision, saved.0);
    assert!(
        db.query_opt(
            "SELECT 1 FROM profile_action_receipts WHERE account_id='defender'",
            &[]
        )
        .unwrap()
        .is_none()
    );
    let stale = super::Request {
        revision: previous.revision as u64,
        operation: super::Operation::BuyMaterial(1),
        command_id: None,
        delta: None,
    };
    assert_eq!(
        super::check_revision(&stale, latest.revision as u64)
            .unwrap_err()
            .0,
        axum::http::StatusCode::CONFLICT
    );
    assert_eq!(buyer.truce_until(), now / 1000 + 8 * 3600);
    let report = &raid::history(&mut db, "defender", "revenge-both", now).unwrap()[0];
    assert!(report.can_replay && report.can_revenge && report.can_recover);
    assert_eq!(report.resources, [100, 17, 4]); // wallet capped the attacker's loot
    // Old, suspended fights may not expose a snapshot. They must still
    // finish, but not damage a defender who has since received a new shield.
    let mut stale = db.transaction().unwrap();
    stale
        .batch_execute("UPDATE active_raids SET counter_snapshot=NULL,protected_until_ms=1")
        .unwrap();
    let archived = raid::settle(
        &mut stale,
        &context,
        "attacker",
        "defender",
        &attack,
        &mission,
        now + 1,
        end,
    )
    .unwrap();
    assert_eq!(row(&mut stale, "defender"), saved);
    assert!(stale.query_one("SELECT shielded AND counter_snapshot IS NULL AND (coins+fuel+iron)=0 FROM raid_results WHERE id=$1",params![archived]).unwrap().get::<_,bool>(0));
    assert_eq!(
        raid::history(&mut stale, "defender", "revenge-both", now + 1)
            .unwrap()
            .len(),
        1
    );
    stale
        .batch_execute("UPDATE game_profiles SET truce_until=0")
        .unwrap();
    let legacy = raid::settle(
        &mut stale,
        &context,
        "attacker",
        "defender",
        &attack,
        &mission,
        now + 2,
        end,
    )
    .unwrap();
    let old_report = &raid::history(&mut stale, "defender", "revenge-both", now + 2).unwrap()[0];
    assert_eq!(old_report.id, legacy);
    assert!(!old_report.can_revenge && !old_report.can_recover);
    stale.rollback().unwrap();
    db.batch_execute("DELETE FROM active_raids;
        UPDATE game_profiles SET state='changed after deployment',truce_until=2100000000 WHERE account_id='attacker'").unwrap();
    let untouched = row(&mut db, "attacker");
    assert!(raid::revenge(&mut db, "third", &buyer, id, now).is_err());
    let deadline = now + 16 * 3_600_000;
    for (time, can_recover) in [(deadline, true), (deadline + 1, false)] {
        let reports = raid::history(&mut db, "defender", "revenge-both", time).unwrap();
        assert_eq!(
            reports.iter().find(|r| r.id == id).unwrap().can_recover,
            can_recover
        );
    }
    assert!(raid::revenge(&mut db, "defender", &buyer, id, deadline + 1).is_err());
    let (_, cancelled) = raid::revenge(&mut db, "defender", &buyer, id, deadline).unwrap();
    assert!(raid::use_revenge(&mut db, "defender", deadline + 1).is_err());
    raid::prepare_rules(&mut context, Some(&cancelled)).unwrap();
    let (preview, _) = buyer
        .open_raid_revenge(&context, now / 1000 + 1, || Ok(17))
        .unwrap();
    assert!(
        preview
            .apply_server_cancel_raid(&context, now / 1000 + 1)
            .unwrap()
            .0
            .mission
            .is_none()
    );
    raid::drop_revenge_preview(&mut db, "defender").unwrap();
    let (_, snapshot) = raid::revenge(&mut db, "defender", &buyer, id, now).unwrap();
    let terms = snapshot.opponent.as_ref().unwrap();
    assert_eq!(terms.recovery, Some([100, 17, 4]));
    assert_eq!(terms.resources, [0; 3]);
    assert_eq!(terms.honor, [0; 4]);
    raid::prepare_rules(&mut context, Some(&snapshot)).unwrap();
    let opened = buyer
        .open_raid_revenge(&context, now / 1000 + 1, || Ok(17))
        .unwrap()
        .0;
    let combat = context.combat.as_ref().unwrap();
    let cell = combat.missions[RAID]
        .zones
        .iter()
        .filter(|z| z.kind == 2)
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .find(|&cell| {
            opened
                .mission
                .as_ref()
                .unwrap()
                .battle
                .placement_cell(combat, cell, 2001)
                .is_some()
        })
        .unwrap();
    let mut counter = opened
        .mission_apply(&context, &Command::Place(cell, 2001), now / 1000 + 2)
        .unwrap()
        .0
        .mission_apply(&context, &Command::Start, now / 1000 + 3)
        .unwrap()
        .0;
    assert_eq!(counter.truce_until(), buyer.truce_until());
    let deadline = (counter.pvp_battle_started_at().unwrap() + 2700) * 1000;
    let timed = |state: &State, command| {
        super::simulate_turn(
            &super::Operation::Mission(command),
            state,
            &context,
            deadline,
            &mut super::ActionTiming::default(),
        )
    };
    assert!(timed(&counter, Command::Skip).is_err());
    assert!(timed(&counter, Command::AttackAll("hq".into())).is_err());
    let expired = timed(&counter, Command::PvpTimeout).unwrap().unwrap().0;
    assert_eq!(
        expired.mission.as_ref().unwrap().battle.result.as_deref(),
        Some("lose")
    );
    assert!(
        timed(&expired, Command::Return)
            .unwrap()
            .unwrap()
            .0
            .mission
            .is_none()
    );
    db.execute(
        "INSERT INTO active_raids(attacker,defender,mission,revenge_of,protected_until_ms)
        VALUES('defender','attacker',$1,$2,0)",
        params![serde_json::to_string(&snapshot).unwrap(), id],
    )
    .unwrap();
    raid::use_revenge(&mut db, "defender", deadline).unwrap();
    assert!(raid::revenge(&mut db, "defender", &buyer, id, now).is_err());
    let wallet = counter.resources.clone();
    let mut defeat = counter.clone();
    defeat.mission.as_mut().unwrap().battle.result = Some("lose".into());
    let mut tx = db.transaction().unwrap();
    raid::settle_recovery(
        &mut tx,
        "defender",
        "attacker",
        &mut defeat,
        report.resources,
        now,
    )
    .unwrap();
    assert_eq!(defeat.resources, wallet);
    tx.rollback().unwrap();
    counter.mission.as_mut().unwrap().battle.result = Some("win".into());
    let response = raid::settle_recovery(
        &mut db,
        "defender",
        "attacker",
        &mut counter,
        report.resources,
        now,
    )
    .unwrap();
    assert_eq!(counter.resources["fuel"], wallet["fuel"] + 17);
    assert_eq!(counter.resources["iron"], wallet["iron"] + 4);
    assert_eq!(counter.resources["playMoney"], wallet["playMoney"] + 100);
    assert!(
        raid::settle_recovery(
            &mut db,
            "defender",
            "attacker",
            &mut counter,
            report.resources,
            now
        )
        .is_err()
    );
    assert_eq!(counter.resources["fuel"], wallet["fuel"] + 17);
    assert_eq!(row(&mut db, "attacker"), untouched);
    let mut legacy = db.transaction().unwrap();
    assert!(
        raid::history(&mut legacy, "attacker", "revenge-both", now)
            .unwrap()
            .is_empty()
    );
    legacy.rollback().unwrap();
    db.execute(
        r#"INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,
            mission,deployment,result_id,attacker_honor_delta)
            VALUES('defender','attacker',$1,1,'test','revenge-both',$2::text::jsonb,'{"units":[]}', $3,0)"#,
        params![now,serde_json::to_string(&snapshot).unwrap(),response],
    ).unwrap();
    let unread = |db: &mut postgres::Client| {
        warzone_app_client::online::unread_defences(
            &raid::with_status(db, "attacker", player.clone(), end).unwrap(),
        )
    };
    assert_eq!(unread(&mut db), 1);
    let incoming = &raid::history(&mut db, "attacker", "revenge-both", now).unwrap()[0];
    assert!(incoming.recovery && incoming.can_replay);
    assert!(!incoming.can_revenge && !incoming.can_recover);
    assert_eq!(
        (incoming.id, incoming.honor, incoming.resources),
        (response, 0, [0; 3])
    );
    assert_eq!(unread(&mut db), 0);
    let original = &raid::history(&mut db, "defender", "revenge-both", now).unwrap()[0];
    assert!(!original.can_recover && !original.can_revenge && !original.recovery);
    assert_eq!(original.revenge_replay, Some(response));
    for participant in ["attacker", "defender"] {
        let recording = raid::replay::recording(&mut db, participant, response).unwrap();
        assert_eq!(recording.mission.opponent.unwrap().recovery, Some([0; 3]));
        assert!(!recording.defender_won);
    }
    assert!(raid::replay::recording(&mut db, "third", response).is_err());
    assert!(raid::revenge(&mut db, "attacker", &player, response, now).is_err());
    assert_eq!(row(&mut db, "attacker"), untouched);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn legacy_raids_without_a_snapshot_do_not_target_the_live_attacker() {
    let mut db = crate::db::test_database();
    let mut player = State::seed(scene(), "legacy".into()).unwrap();
    player.resources.insert("level".into(), 10);
    insert(&mut db, "attacker", &player);
    insert(&mut db, "defender", &player);
    db.batch_execute("INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron)
        VALUES('attacker','defender','Attacker',1000,false,0,500,0,0)").unwrap();
    let report = &raid::history(&mut db, "defender", "legacy", 1001).unwrap()[0];
    assert!(!report.can_revenge && !report.can_recover);
    assert!(raid::revenge(&mut db, "defender", &player, report.id, 1001).is_err());
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn campaign_open_and_dialogue_survive_cold_reads_without_rewriting_base() {
    use super::journal;
    use warzone_app_client::mission::Command;

    let mut db = crate::db::test_database();
    let scene = scene();
    let base = State::seed(scene, "campaign".into()).unwrap();
    insert(&mut db, "campaign", &base);
    let original = row(&mut db, "campaign").1;
    let mut before = base;
    let mut floor = None;
    for (revision, command) in [
        (4, Command::Open("mission_1".into())),
        (5, Command::AdvanceDialogue),
    ] {
        let (next, _) = before
            .mission_apply(scene, &command, before.last_action_time + 1)
            .unwrap();
        assert!(
            journal::write_progress(&mut db, "campaign", revision, &before, &next, floor)
                .unwrap()
                .is_some()
        );
        let loaded = journal::load(&mut db, &journal::Cache::default(), "campaign")
            .unwrap()
            .unwrap();
        assert_eq!(row(&mut db, "campaign").1, original);
        assert_eq!(loaded.revision, revision as i64);
        assert_eq!(
            serde_json::to_value(&loaded.state).unwrap(),
            serde_json::to_value(next).unwrap()
        );
        floor = loaded.progress_floor;
        before = loaded.state;
    }
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn live_combat_recovers_from_a_cold_cache_and_folds_back_into_the_profile() {
    use super::journal;
    use warzone_app_client::{battle::Battle, mission::Session};

    let mut db = crate::db::test_database();
    let scene = scene();
    let config = scene.combat.as_ref().unwrap();
    let mission = config.missions.keys().next().unwrap();
    let mut checkpoint = State::seed(scene, "live-raid".into()).unwrap();
    checkpoint.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: checkpoint.camera,
        id: "raid-test".into(),
        opened: 1,
        reward_eligible: false,
        battle: Battle::new(config, mission, vec![]).unwrap(),
    });
    insert(&mut db, "live-raid", &checkpoint);
    let mut live = checkpoint.clone();
    live.resources.insert("fuel".into(), 17);
    live.mission.as_mut().unwrap().battle.energy += 2;
    {
        let mut tx = db.transaction().unwrap();
        assert!(
            journal::write_progress(&mut tx, "live-raid", 4, &checkpoint, &live, None)
                .unwrap()
                .is_some()
        );
        tx.rollback().unwrap();
    }
    let old = journal::load(&mut db, &journal::Cache::default(), "live-raid")
        .unwrap()
        .unwrap();
    assert_eq!(old.revision, 3);
    journal::write_progress(&mut db, "live-raid", 4, &checkpoint, &live, None).unwrap();
    let reloaded = journal::load(&mut db, &journal::Cache::default(), "live-raid")
        .unwrap()
        .unwrap();
    assert_eq!(reloaded.revision, 4);
    assert_eq!(
        serde_json::to_value(reloaded.state).unwrap(),
        serde_json::to_value(&live).unwrap()
    );
    assert_eq!(
        serde_json::from_str::<State>(&row(&mut db, "live-raid").1)
            .unwrap()
            .resources,
        checkpoint.resources
    );
    let mut tx = db.transaction().unwrap();
    assert_eq!(journal::checkpoint_all(&mut tx).unwrap(), 1);
    tx.commit().unwrap();
    let saved = row(&mut db, "live-raid");
    assert_eq!(saved.0, 4);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&saved.1).unwrap(),
        serde_json::to_value(live).unwrap()
    );
}

// These tests exercise the offline v1 recovery tool against its original format.
fn legacy_archive_seed(scene: &warzone_app_client::Scene, seed: String) -> Result<State, String> {
    let mut state = State::seed(scene, seed)?;
    state.format = "warzone-desktop-state-v1".into();
    state.facts = None;
    Ok(state)
}

fn add_old_turns(state: &mut State, count: u64) {
    for _ in 0..count {
        state.revision += 1;
        state.actions.push(warzone_app_client::production::Action {
            shop: None,
            source: None,
            sequence: state.revision,
            at: 1,
            at_ms: None,
            uid: "finished-mission".into(),
            recipe: 5990,
            kind: "mission_action".into(),
            gains: Default::default(),
            entropy: vec![],
            quest_events_pending: vec![],
        });
    }
    state.systems.as_mut().unwrap().applied_action_revision = state.revision;
}

fn closed_raid_history() -> State {
    use warzone_app_client::{online::RAID_ID, production::ProductionSource};
    let mut state = legacy_archive_seed(scene(), "raid-moves".into()).unwrap();
    add_old_turns(&mut state, 512);
    for i in 0..state.actions.len() {
        state.actions[i].kind = "unknown_future_receipt".into();
    }
    let unit = scene()
        .combat
        .as_ref()
        .unwrap()
        .defs
        .iter()
        .find(|(_, def)| def.group == "units")
        .unwrap()
        .0;
    let raid = format!("mission-{RAID_ID}-1");
    for (i, kind) in [
        "mission_open",
        "mission_move_bonus",
        "mission_action",
        "pvp_loot",
        "mission_move_bonus",
        "mission_win",
    ]
    .into_iter()
    .enumerate()
    {
        let a = &mut state.actions[i];
        a.uid = raid.clone();
        a.recipe = RAID_ID;
        a.kind = kind.into();
        if kind == "mission_move_bonus" {
            a.uid = "player_1".into();
            a.recipe = *unit;
            a.gains.insert("exp".into(), 1);
            a.source = Some(ProductionSource {
                uid: raid.clone(),
                started: 1,
            });
        }
    }
    state.actions[3].gains.insert("playMoney".into(), 11);
    *state.resources.get_mut("playMoney").unwrap() += 11;
    *state.resources.get_mut("exp").unwrap() += 2;
    state.last_action_time = 1;
    state.sync_preferences();
    state.validate(scene()).unwrap();
    state
}

#[test]
fn archive_keeps_reader_marker_and_turns_for_remaining_bonuses() {
    use super::archive::removable;
    let state = closed_raid_history();
    assert_eq!(removable(&state, scene()), [2].into());

    let mut mixed = state.clone();
    mixed.actions[4].kind = "mission_destroy_bonus_v2".into();
    assert_eq!(removable(&mixed, scene()), [].into());
    let mut reward = state.clone();
    reward.actions[2].gains.insert("level".into(), 1);
    assert_eq!(removable(&reward, scene()), [2].into());

    let mut unfinished = state.clone();
    unfinished.actions[5].kind = "mission_action".into();
    assert!(removable(&unfinished, scene()).is_empty());
    unfinished.actions[256] = state.actions[5].clone();
    unfinished.actions[256].sequence = 257;
    assert!(removable(&unfinished, scene()).is_empty());
    let mut npc = state;
    npc.actions[0].recipe = 5990;
    npc.actions[5].recipe = 5990;
    assert!(removable(&npc, scene()).is_empty());
}

fn two_settled_raids() -> State {
    let mut state = closed_raid_history();
    for (index, original) in [(6, 0), (7, 3), (8, 5)] {
        let mut action = state.actions[original].clone();
        action.uid = format!("mission-{}-7", action.recipe);
        action.sequence = index as u64 + 1;
        state.actions[index] = action;
    }
    state.actions[8].kind = "mission_defeat".into();
    state.actions[3].gains.insert("fuel".into(), 1);
    state.actions[3].gains.insert("iron".into(), 1);
    for (key, count) in [("playMoney", 11), ("fuel", 1), ("iron", 1)] {
        *state.resources.get_mut(key).unwrap() += count;
    }
    state.sync_preferences();
    state.validate(scene()).unwrap();
    state
}

#[test]
fn batch_moves_only_settled_resource_loot_and_preserves_a_reader_marker() {
    use super::archive::removable;
    let state = two_settled_raids();
    assert_eq!(removable(&state, scene()), [2, 4].into());
    let retained = |state: &State| !removable(state, scene()).contains(&4);
    let mut loss = state.clone();
    loss.actions[5].kind = "mission_defeat".into();
    assert!(!retained(&loss));
    for kind in [
        "mission_cancel",
        "pvp_retreat",
        "mission_action",
        "mission_return",
    ] {
        let mut partial = state.clone();
        partial.actions[5].kind = kind.into();
        assert!(retained(&partial));
    }
    let mut recent = state.clone();
    recent.actions.truncate(261);
    assert!(retained(&recent));
    let mut protected = state.clone();
    protected.actions[2].kind = "production_resource_topup".into();
    assert!(retained(&protected));
    let mut bonus = state.clone();
    bonus.actions[3].entropy.push(42);
    assert!(retained(&bonus));
    bonus.actions[3].entropy.clear();
    bonus.actions[3].source = state.actions[1].source.clone();
    assert!(retained(&bonus));
    for (resource, amount) in [("realMoney", 1), ("exp", 1), ("fuel", -1), ("iron", 0)] {
        let mut other = state.clone();
        other.actions[3].gains.insert(resource.into(), amount);
        assert!(retained(&other));
    }
    let mut other = state.clone();
    other.actions[3].uid = state.actions[7].uid.clone();
    assert!(retained(&other));
    let mut npc = state.clone();
    npc.actions[3].recipe = 5990;
    assert!(retained(&npc));
    let mut pending = state;
    pending.actions[3].quest_events_pending.push((1, 1));
    assert!(retained(&pending));
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn batch_raid_receipts_restore_exact_history_without_replaying_xp_or_loot() {
    use super::{
        archive::{self, Mode},
        journal,
    };
    let mut db = crate::db::test_database();
    db.batch_execute(&archive::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    let full = two_settled_raids();
    insert(&mut db, "moves", &full);
    let migrate = |db: &mut Client, mode| archive::run(db, scene(), "raid-moves", mode);
    let cache = journal::Cache::default();
    let load = |db: &mut Client| journal::load(db, &cache, "moves").unwrap().unwrap();
    migrate(&mut db, Mode::Preview).unwrap();
    assert_eq!(load(&mut db).revision, 3);
    migrate(&mut db, Mode::Apply).unwrap();
    let compact = load(&mut db);
    assert_eq!(compact.revision, 4);
    let mut expected = full.clone();
    expected.actions = full
        .actions
        .iter()
        .filter(|a| !matches!(a.sequence, 2 | 4))
        .cloned()
        .collect();
    assert_eq!(
        serde_json::to_vec(&compact.state).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    compact.state.validate(scene()).unwrap();
    migrate(&mut db, Mode::Apply).unwrap();
    assert_eq!(load(&mut db).revision, 4);
    migrate(&mut db, Mode::Restore).unwrap();
    assert_eq!(
        serde_json::to_vec(&load(&mut db).state).unwrap(),
        serde_json::to_vec(&full).unwrap()
    );
    let mut broken = full;
    broken.actions[1].gains.insert("exp".into(), 2);
    super::write_state(&mut db, "moves", 6, &broken).unwrap();
    let preview = serde_json::to_value(migrate(&mut db, Mode::Preview).unwrap()).unwrap();
    assert_eq!(preview["invalid_profiles"], 1);
    assert_eq!(preview["changed"], 0);
    assert!(migrate(&mut db, Mode::Apply).is_err());
    assert_eq!(load(&mut db).revision, 6);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn archive_reuses_unchanged_split_history_and_restores_legacy_digest() {
    use super::{
        archive::{self, Mode},
        journal,
    };
    use warzone_app_client::save::digest;
    let mut db = crate::db::test_database();
    db.batch_execute(&archive::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    let mut base = legacy_archive_seed(scene(), "archive-split".into()).unwrap();
    add_old_turns(&mut base, 2048);
    for i in 0..base.actions.len() {
        base.actions[i].kind = "unknown_future_receipt".into();
    }
    base.actions[1].uid = "отряд \"A\"".into();
    insert(&mut db, "split", &base);
    let mut full = base.clone();
    add_old_turns(&mut full, 512);
    journal::write(&mut db, "split", 4, &base, &mut full, None).unwrap();
    let cache = journal::Cache::default();
    let original = journal::load(&mut db, &cache, "split").unwrap().unwrap();
    assert_eq!(original.history, Some((4, 2048)));
    archive::run(&mut db, scene(), "archive-split", Mode::Apply).unwrap();
    let compact = journal::load(&mut db, &cache, "split").unwrap().unwrap();
    assert_eq!(compact.revision, 5);
    assert_eq!(compact.history, original.history);
    assert_eq!(compact.state.actions.len(), 2304);
    assert!(
        compact
            .state
            .actions
            .iter()
            .take(2048)
            .eq(base.actions.iter())
    );
    assert!(
        compact
            .state
            .actions
            .since(2048)
            .eq(full.actions.since(2304))
    );
    let row = db
        .query_one(
            "SELECT checkpoint_hash FROM profile_action_archive WHERE account_id='split'",
            &[],
        )
        .unwrap();
    assert_eq!(
        row.get::<_, String>(0),
        digest(&serde_json::to_vec(&full.actions).unwrap())
    );
    archive::run(&mut db, scene(), "archive-split", Mode::Restore).unwrap();
    let restored = journal::load(&mut db, &cache, "split").unwrap().unwrap();
    assert_eq!(
        serde_json::to_vec(&restored.state).unwrap(),
        serde_json::to_vec(&full).unwrap()
    );
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn profile_archive_is_reversible_and_never_replays_awards() {
    use super::{
        archive::{self, Mode},
        journal,
    };
    use warzone_app_client::online_delta::StateDelta;
    let mut db = crate::db::test_database();
    let mut state = legacy_archive_seed(scene(), "archive-test".into()).unwrap();
    add_old_turns(&mut state, 2048);
    state.actions[7].kind = "unknown_future_receipt".into();
    state.actions[9].gains.insert("realMoney".into(), -1);
    state.actions[10].quest_events_pending.push((3, 4));
    let full = state.clone();
    insert(&mut db, "player", &state);
    let load = |db: &mut Client| {
        journal::load(db, &journal::Cache::default(), "player")
            .unwrap()
            .unwrap()
    };
    let migrate = |db: &mut Client, mode| archive::run(db, scene(), "archive-test", mode);
    migrate(&mut db, Mode::Preview).unwrap();
    assert_eq!(load(&mut db).revision, 3);
    assert_eq!(load(&mut db).state.actions, full.actions);
    db.batch_execute(&archive::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    {
        let mut tx = db.transaction().unwrap();
        let mut candidate = state.clone();
        assert!(archive::checkpoint(&mut tx, "player", 4, scene(), &mut candidate).unwrap());
        tx.rollback().unwrap();
        assert_eq!(
            db.query_one("SELECT COUNT(*) FROM profile_action_archive", &[])
                .unwrap()
                .get::<_, i64>(0),
            0
        );
    }
    account(&mut db, "attacker");
    db.execute(
        "INSERT INTO active_raids(attacker,defender,mission) VALUES('attacker','player','{}')",
        &[],
    )
    .unwrap();
    migrate(&mut db, Mode::Apply).unwrap();
    assert_eq!(load(&mut db).revision, 3);
    db.execute("DELETE FROM active_raids WHERE attacker='attacker'", &[])
        .unwrap();
    migrate(&mut db, Mode::Apply).unwrap();
    let compact = load(&mut db);
    assert_eq!(compact.revision, 4);
    assert_eq!(compact.state.actions.len(), 259);
    assert_eq!(compact.state.actions[0], state.actions[7]);
    assert_eq!(compact.state.actions[1], state.actions[9]);
    assert_eq!(compact.state.actions[2], state.actions[10]);
    let delta = StateDelta::between(&state, &compact.state).unwrap();
    let result = delta.apply(&state).unwrap();
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::to_value(&compact.state).unwrap()
    );
    assert_eq!(
        compact.state.actions.since(3).collect::<Vec<_>>(),
        full.actions.since(1792).collect::<Vec<_>>()
    );
    migrate(&mut db, Mode::Apply).unwrap();
    assert_eq!(load(&mut db).revision, 4);
    let mut next = compact.state;
    add_old_turns(&mut next, 512);
    super::write_state(&mut db, "player", 5, &next).unwrap();
    migrate(&mut db, Mode::Apply).unwrap();
    let mut live = load(&mut db).state;
    assert_eq!(load(&mut db).revision, 6);
    db.execute(
        "UPDATE profile_action_archive SET restored=TRUE WHERE revision=4",
        &[],
    )
    .unwrap();
    assert!(migrate(&mut db, Mode::Restore).is_err());
    assert_eq!(load(&mut db).revision, 6);
    db.execute(
        "UPDATE profile_action_archive SET restored=FALSE WHERE revision=4",
        &[],
    )
    .unwrap();
    add_old_turns(&mut live, 1);
    live.resources.insert("realMoney".into(), 57);
    super::write_state(&mut db, "player", 7, &live).unwrap();
    let backup = db
        .query_one(
            "SELECT original_state FROM profile_action_archive WHERE revision=4",
            &[],
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(backup.get(0)).unwrap(),
        serde_json::to_value(&full).unwrap()
    );
    migrate(&mut db, Mode::Restore).unwrap();
    let restored = load(&mut db);
    assert_eq!(restored.revision, 8);
    let mut expected = full.clone();
    add_old_turns(&mut expected, 513);
    expected.resources.insert("realMoney".into(), 57);
    assert_eq!(
        serde_json::to_value(restored.state).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    migrate(&mut db, Mode::Restore).unwrap();
    assert_eq!(load(&mut db).revision, 8);
    migrate(&mut db, Mode::Apply).unwrap();
    db.execute(
        "UPDATE profile_action_archive SET checkpoint_hash='damaged' WHERE NOT restored",
        &[],
    )
    .unwrap();
    assert!(migrate(&mut db, Mode::Restore).is_err());
    assert_eq!(load(&mut db).revision, 9);
    assert_eq!(load(&mut db).state.actions.len(), 259);
}

#[test]
fn keep_bonus_turns_and_unfinished_or_paid_production() {
    use warzone_app_client::production::ProductionSource;
    let mut state = State::seed(scene(), "test".into()).unwrap();
    add_old_turns(&mut state, 512);
    for (i, kind) in [
        "start",
        "gather_resource",
        "collect",
        "production_resource_topup",
        "start",
        "collect",
        "start",
        "speedup",
        "collect",
        "mission_destroy_bonus_v2",
        "mission_action",
        "mission_action",
        "start",
    ]
    .iter()
    .enumerate()
    {
        let a = &mut state.actions[i];
        a.kind = kind.to_string();
        a.uid = "well".into();
    }
    for i in [1, 9] {
        state.actions[i].source = Some(ProductionSource {
            uid: "well".into(),
            started: 1,
        });
    }
    state.actions[11].at = 2;
    state.actions[511].kind = "gather_resource".into();
    state.actions[255].kind = "start".into();
    state.actions[256].kind = "collect".into();
    let removed = super::archive::removable(&state, scene());
    for i in 0..13 {
        assert_eq!(
            removed.contains(&state.actions[i].sequence),
            matches!(i, 0..=2 | 11),
            "index {i}"
        );
    }
    assert!(!removed.contains(&state.actions[255].sequence));
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn active_days_distinguish_moscow_midnight_legacy_profiles_and_mature_cohorts() {
    let mut db = crate::db::test_database();
    db.batch_execute(
        "SET TIME ZONE 'America/Los_Angeles';
         INSERT INTO player_activity_start(started_at) VALUES(now() - interval '62 days');
         INSERT INTO accounts(id,identity,base_code)
         SELECT id,id,id FROM unnest(ARRAY['legacy','bot','test','first','second','yesterday']) id;
         INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed,profile_created_on)
         SELECT id,0,'opaque',5,0,'seed',
                CASE WHEN id <> 'legacy' THEN (now() AT TIME ZONE 'Europe/Moscow')::date - 40 END FROM accounts;
         INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,
             resource_caps,production_per_hour,updated_ms)
         VALUES('bot',5,0,1,'seed','style','{}','{}',0);"
    ).unwrap();
    let midnight: i64 = db
        .query_one(
            "SELECT (extract(epoch FROM
        (((now() AT TIME ZONE 'Europe/Moscow')::date - 30)::timestamp AT TIME ZONE 'Europe/Moscow')
        ) * 1000)::bigint",
            &[],
        )
        .unwrap()
        .get(0);
    let day = 86_400_000;
    // The setup crosses midnight within one presence renewal interval.
    for player in ["first", "second", "legacy", "test", "bot"] {
        for t in [midnight - 10_000, midnight - 1, midnight - 1] {
            raid::mark_online(&mut db, player, t, player != "test").unwrap();
        }
    }
    for t in [midnight, midnight + 100, midnight + day * 29] {
        raid::mark_online(&mut db, "first", t, true).unwrap();
    }
    raid::mark_online(&mut db, "yesterday", midnight + day * 29, true).unwrap();
    {
        let mut tx = db.transaction().unwrap();
        raid::mark_online(&mut tx, "second", midnight, true).unwrap();
        tx.rollback().unwrap();
    }
    assert_eq!(
        db.query_one("SELECT count(*) FROM player_active_days", &[])
            .unwrap()
            .get::<_, i64>(0),
        6
    );
    let report = include_str!("../../../tools/pvp/retention.sql")
        .split_once("WITH bounds AS")
        .unwrap()
        .1;
    let sql = |days, weekly| {
        let query = report
            .trim_end()
            .trim_end_matches(';')
            .replace(":'weekly'", if weekly { "true" } else { "false" })
            .replace(":'days'", &format!("{days}"));
        format!(
            "SELECT dau,wau,mau,new_players,d1_pct::text,d3_pct::text,d7_pct::text,
                        d14_pct::text,d30_pct::text
                 FROM (WITH bounds AS{query}) r ORDER BY day_msk DESC"
        )
    };
    let rows = db.query(&sql(31, false), &[]).unwrap();
    let cohort = &rows[30];
    assert_eq!(cohort.get::<_, i64>(0), 3);
    assert_eq!(cohort.get::<_, i64>(3), 2);
    assert_eq!(cohort.get::<_, &str>(4), "50.0");
    for i in 5..=7 {
        assert_eq!(cohort.get::<_, &str>(i), "0.0");
    }
    assert_eq!(cohort.get::<_, &str>(8), "50.0");
    let weeks = db.query(&sql(60, true), &[]).unwrap();
    let first_week = weeks.iter().find(|row| row.get::<_, i64>(3) == 2).unwrap();
    assert_eq!(first_week.get::<_, &str>(4), "50.0");
    assert!(db.query(&sql(6, true), &[]).unwrap().is_empty());
    let yesterday = db.query_one(&sql(1, false), &[]).unwrap();
    assert_eq!(yesterday.get::<_, i64>(0), 2);
    assert_eq!(yesterday.get::<_, i64>(1), 2);
    assert_eq!(yesterday.get::<_, i64>(2), 2);
    assert_eq!(yesterday.get::<_, i64>(3), 1);
    assert_eq!(yesterday.get::<_, Option<&str>>(4), None);
    let before = &rows[1];
    assert_eq!(before.get::<_, i64>(0), 0);
    assert_eq!(before.get::<_, i64>(1), 0);
    // The full first cohort still falls on the first day of this 30-day window.
    assert_eq!(before.get::<_, i64>(2), 3);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn active_garrison_preserves_home_formation_but_uses_live_balances() {
    use warzone_app_client::{mission::Command, online::RAID};
    let mut db = crate::db::test_database();
    let now = super::clock();
    let mut state = State::seed(scene(), "garrison".into()).unwrap();
    crate::bots::fixtures::seed(&mut state, scene(), "ai-rifles").unwrap();
    insert(&mut db, "visitor", &state);
    insert(&mut db, "outbound", &state);
    let home = raid::target(scene(), "home".into(), &state, 14, now / 1000).unwrap();
    let mut ctx = scene().clone();
    raid::prepare_rules(&mut ctx, Some(&home)).unwrap();
    let before = state
        .mission_apply_with_entropy(&ctx, &Command::Open(RAID.into()), now / 1000, || Ok(31))
        .unwrap()
        .0;
    let combat = ctx.combat.as_ref().unwrap();
    let battle = &before.mission.as_ref().unwrap().battle;
    let cell = combat.missions[RAID]
        .zones
        .iter()
        .filter(|z| z.kind == 2)
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .find(|&cell| battle.placement_cell(combat, cell, 2001).is_some())
        .unwrap();
    let turn = |s: &State, cmd| {
        s.mission_apply_with_entropy(&ctx, &cmd, now / 1000, || Ok(37))
            .unwrap()
            .0
    };
    let placed = turn(&before, Command::Place(cell, 2001));
    let mut active = turn(&placed, Command::Start);
    let deployed = active
        .entities
        .iter()
        .find(|(_, e)| e["isInBattle"] == true)
        .unwrap()
        .0
        .clone();
    let uid = &deployed;
    // Pre-update battles have no saved projection. A living deployed guard still belongs at home.
    assert!(
        raid::target(scene(), "home".into(), &active, 14, now / 1000)
            .unwrap()
            .entities
            .iter()
            .any(|e| e.uid == *uid)
    );
    raid::update_garrison(&mut db, scene(), "outbound", &placed, &active).unwrap();
    let mut valid = active.clone();
    active.entities.get_mut(uid).unwrap()["isDeleted"] = true.into();
    active.resources.insert("fuel".into(), 73);
    active.sync_preferences();
    super::write_state(&mut db, "outbound", 5, &active).unwrap();
    let find = |db: &mut Client| {
        raid::find(scene(), "garrison", db, "visitor", &state, None, now)
            .unwrap()
            .1
    };
    let copy = find(&mut db);
    assert_eq!(copy.opponent.as_ref().unwrap().resources[1], 73);
    assert!(copy.entities.iter().any(|e| e.uid == *uid));
    assert_ne!(copy.opponent.as_ref().unwrap().honor, [0; 4]);
    let mut stale = active.clone();
    stale.mission.as_mut().unwrap().id.push_str("-other");
    super::write_state(&mut db, "outbound", 6, &stale).unwrap();
    assert!(!find(&mut db).entities.iter().any(|e| e.uid == *uid));
    // A defence settlement must debit the current wallet without undoing the
    // player's concurrent outgoing commands or restoring their pre-battle save.
    valid.resources.insert("fuel".into(), 2);
    valid.sync_preferences();
    super::write_state(&mut db, "outbound", 7, &valid).unwrap();
    let mut attacker = before;
    let battle = &mut attacker.mission.as_mut().unwrap().battle;
    battle.result = Some("win".into());
    battle.pvp.as_mut().unwrap().loot[0].stolen[1] = 5;
    let mut tx = db.transaction().unwrap();
    crate::seasons::pin_schedule(&mut tx, 2_000_000_000, 1).unwrap();
    raid::settle(
        &mut tx,
        scene(),
        "visitor",
        "outbound",
        &attacker,
        &home,
        now,
        2_000_000_000,
    )
    .unwrap();
    tx.commit().unwrap();
    let saved = super::journal::load(&mut db, &super::journal::Cache::default(), "outbound")
        .unwrap()
        .unwrap()
        .state;
    assert_eq!(saved.resources["fuel"], 0);
    assert_eq!(saved.truce_until(), now / 1000 + 8 * 3600);
    assert_eq!(
        serde_json::to_value(&saved.mission).unwrap(),
        serde_json::to_value(&valid.mission).unwrap()
    );
    assert!(raid::ensure_available(&mut db, "visitor", "outbound", now).is_err());
    assert!(
        db.query_one(
            "SELECT defence_snapshot IS NOT NULL FROM game_profiles WHERE account_id='outbound'",
            &[]
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    raid::update_garrison(&mut db, scene(), "outbound", &active, &state).unwrap();
    assert!(
        db.query_one(
            "SELECT defence_snapshot IS NULL FROM game_profiles WHERE account_id='outbound'",
            &[]
        )
        .unwrap()
        .get::<_, bool>(0)
    );
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn batch_archive_yields_to_players_and_rechecks_snapshot_before_publication() {
    use super::archive::{self, Mode, idle_unchanged};
    let mut db = crate::db::test_database();
    db.batch_execute(&archive::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    let mut state = legacy_archive_seed(scene(), "idle".into()).unwrap();
    add_old_turns(&mut state, 1024);
    let id = "archive-guard";
    insert(&mut db, id, &state);
    let stamp: i64 = db
        .query_one("SELECT xmin::text::bigint FROM game_profiles", &[])
        .unwrap()
        .get(0);
    let apply = |db: &mut Client| {
        archive::run(db, scene(), "idle", Mode::Apply).unwrap();
        row(db, id).0
    };
    let mut other = crate::db::test_database();
    let mut player = other.transaction().unwrap();
    crate::db::lock_account(&mut player, id).unwrap();
    assert_eq!(apply(&mut db), 3);
    player.rollback().unwrap();
    db.execute(
        "INSERT INTO player_presence(account_id,expires_ms) VALUES($1,$2)",
        params![id, super::clock() + 60000],
    )
    .unwrap();
    assert_eq!(apply(&mut db), 3);
    let valid =
        |db: &mut Client| idle_unchanged(&mut db.transaction().unwrap(), id, 3, stamp).unwrap();
    assert!(!valid(&mut db));
    db.execute("DELETE FROM player_presence", &[]).unwrap();
    assert!(valid(&mut db));
    db.execute("UPDATE game_profiles SET revision=revision", &[])
        .unwrap();
    assert!(!valid(&mut db));
    assert_eq!(apply(&mut db), 4);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn busy_account_rolls_back_once_and_allows_an_independent_request() {
    use super::{ActionResult, CommandReceipt};
    use crate::{db::lock_for_request, retry_transaction};
    use axum::http::StatusCode;
    use std::time::{Duration, Instant};

    let mut db = crate::db::test_database();
    let mut other = crate::db::test_database();
    let mut blocker = other.transaction().unwrap();
    crate::db::lock_account(&mut blocker, "lock-b").unwrap();
    let id = "lock-a";
    let mut profile = State::seed(scene(), "lock-test".into()).unwrap();
    profile.resources.insert("playMoney".into(), 100);
    insert(&mut db, id, &profile);
    let debit = |tx: &mut postgres::Transaction<'_>| -> Result<(), crate::Error> {
        let (_, json, ..) = row(tx, id);
        let mut current: State = serde_json::from_str(&json)?;
        *current.resources.get_mut("playMoney").unwrap() -= 10;
        tx.execute(
            "UPDATE game_profiles SET revision=revision+1,state=$2 WHERE account_id=$1",
            params![id, serde_json::to_string(&current)?],
        )?;
        Ok(())
    };
    let receipt = CommandReceipt {
        id: "0123456789abcdef0123456789abcdef",
        hash: [1; 32],
    };
    let answer = r#"{"revision":4}"#;
    // The test's statement timeout is longer than either expected wait,
    // but shorter than the ordinary per-account maximum.
    db.batch_execute("SET statement_timeout='1s'; SET lock_timeout='40ms'")
        .unwrap();
    let mut attempts = 0;
    let start = Instant::now();
    let result = retry_transaction(|| {
        attempts += 1;
        let mut tx = db.transaction()?;
        lock_for_request(&mut tx, id, start)?;
        // Stage a debit deliberately to prove transaction rollback on timeout.
        debit(&mut tx)?;
        receipt.save(&mut tx, id, answer)?;
        lock_for_request(&mut tx, "lock-b", start)?;
        Ok(())
    });
    assert!(matches!(result, Err(crate::Error(StatusCode::LOCKED, _))));
    assert_eq!(attempts, 1);
    assert_eq!(row(&mut db, id).0, 3);
    let balance = |db: &mut Client| {
        serde_json::from_str::<State>(&row(db, id).1)
            .unwrap()
            .resources["playMoney"]
    };
    assert_eq!(balance(&mut db), 100);
    assert_eq!(
        db.query_one("SHOW lock_timeout", &[])
            .unwrap()
            .get::<_, &str>(0),
        "40ms"
    );
    db.batch_execute("SET lock_timeout=0").unwrap();
    {
        let mut tx = db.transaction().unwrap();
        let queued = Instant::now() - Duration::from_millis(11_900);
        assert!(matches!(
            lock_for_request(&mut tx, "lock-b", queued),
            Err(crate::Error(StatusCode::LOCKED, _))
        ));
    }
    let mut independent = db.transaction().unwrap();
    lock_for_request(&mut independent, "lock-c", Instant::now()).unwrap();
    independent.commit().unwrap();
    blocker.rollback().unwrap();

    // The first successful delivery commits once. A duplicate reads its receipt.
    for duplicate in [false, true] {
        let mut tx = db.transaction().unwrap();
        let started = Instant::now();
        lock_for_request(&mut tx, id, started).unwrap();
        lock_for_request(&mut tx, "lock-b", started).unwrap();
        let reply = receipt.load(&mut tx, id).unwrap();
        if duplicate {
            assert!(matches!(reply, Some(ActionResult::Encoded(body)) if body == answer));
        } else {
            assert!(reply.is_none());
            debit(&mut tx).unwrap();
            receipt.save(&mut tx, id, answer).unwrap();
        }
        tx.commit().unwrap();
    }
    assert_eq!(row(&mut db, id).0, 4);
    assert_eq!(balance(&mut db), 90);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn lost_view_reply_replays_only_the_current_commit() {
    use super::{ActionResult, CommandReceipt, Operation, PROTOCOL, Request, view_retry};
    use axum::http::StatusCode;
    let mut db = crate::db::test_database();
    insert(
        &mut db,
        "visitor",
        &State::seed(scene(), "receipt".into()).unwrap(),
    );
    let request = Request {
        revision: 3,
        operation: Operation::PvpStatus,
        delta: Some(PROTOCOL),
        command_id: Some("abc12345678901234567890123456789".into()),
    };
    let receipt = CommandReceipt::parse(&request).unwrap().unwrap();
    let answer = r#"{"revision":4,"from_revision":3,"changed":true}"#;
    for commit in [false, true] {
        let mut tx = db.transaction().unwrap();
        assert!(receipt.load(&mut tx, "visitor").unwrap().is_none());
        tx.execute(
            "UPDATE game_profiles SET revision=4 WHERE account_id='visitor'",
            &[],
        )
        .unwrap();
        receipt.save(&mut tx, "visitor", answer).unwrap();
        if commit {
            tx.commit().unwrap();
        } else {
            tx.rollback().unwrap();
        }
        assert_eq!(row(&mut db, "visitor").0, if commit { 4 } else { 3 });
    }
    let mut tx = db.build_transaction().read_only(true).start().unwrap();
    let retry = view_retry(&mut tx, "visitor", &request, Some(&receipt), 4).unwrap();
    assert!(matches!(retry,Some(ActionResult::Encoded(body)) if body==answer));
    let reused = CommandReceipt {
        id: receipt.id,
        hash: [0; 32],
    };
    assert!(matches!(
        reused.load(&mut tx, "visitor"),
        Err(crate::Error(StatusCode::BAD_REQUEST, _))
    ));
    tx.commit().unwrap();
    // A grant at login has no command ID but must invalidate the old delta.
    db.execute(
        "UPDATE game_profiles SET revision=5 WHERE account_id='visitor'",
        &[],
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        receipt.load(&mut tx, "visitor"),
        Err(crate::Error(StatusCode::CONFLICT, _))
    ));
    assert!(matches!(
        view_retry(&mut tx, "visitor", &request, Some(&receipt), 5),
        Err(crate::Error(StatusCode::CONFLICT, _))
    ));
}

#[test]
fn archive_keeps_loss_proofs_and_only_closes_known_material_cycles() {
    use super::archive::removable;
    use warzone_app_client::production::ProductionSource;
    let mut state = two_settled_raids();
    let (uid, entity) = state
        .entities
        .iter()
        .find(|(_, e)| {
            e["type"]
                .as_u64()
                .is_some_and(|id| (2000..3000).contains(&id))
                && e["isDeleted"] != true
        })
        .unwrap();
    let uid = uid.to_owned();
    // Entity order and last command must survive the checkpoint.
    let raid = state.actions[6].uid.clone();
    let mut deploy = state.actions[7].clone();
    deploy.kind = "mission_deploy".into();
    deploy.uid = uid.clone();
    deploy.recipe = entity["type"].as_u64().unwrap() as u32;
    deploy.gains.clear();
    deploy.source = Some(ProductionSource {
        uid: raid,
        started: 1,
    });
    state.actions[2].uid = uid.clone();
    state.actions[2].kind = "unknown_before".into();
    state.actions[7] = deploy.clone();
    state.actions[340].uid = uid;
    state.actions[340].kind = "unknown_after".into();
    state.validate(scene()).unwrap();
    assert!(removable(&state, scene()).contains(&8));
    let mut loss = state.clone();
    deploy.kind = "mission_casualty".into();
    deploy.sequence = 301;
    loss.actions[300] = deploy;
    assert!(!removable(&loss, scene()).contains(&8));
    let mut interrupted = state.clone();
    interrupted.actions[8].kind = "mission_cancel".into();
    assert!(!removable(&interrupted, scene()).contains(&8));

    let mat = scene()
        .workshop
        .as_ref()
        .unwrap()
        .recipes
        .values()
        .find(|r| !r.unit())
        .unwrap();
    for (i, kind) in ["workshop_start", "gather_material", "workshop_collect"]
        .into_iter()
        .enumerate()
    {
        let a = &mut state.actions[i + 30];
        a.uid = "lab".into();
        a.recipe = mat.id;
        a.kind = kind.into();
        if i == 1 {
            a.source = Some(ProductionSource {
                uid: "lab".into(),
                started: 1,
            });
            a.at_ms = Some(1001);
        }
    }
    state.actions[350].kind = "gather_resource".into();
    let picked = |s: &State| {
        (31..=33)
            .filter(|id| removable(s, scene()).contains(id))
            .count()
    };
    // Last precise callback still sets the clock floor.
    assert_eq!(picked(&state), 0);
    state.actions[350].at_ms = Some(1002);
    assert_eq!(picked(&state), 3);
    for kind in [
        "process_cancel",
        "workshop_speedup",
        "gather_resource",
        "gather_new_kind",
    ] {
        let mut partial = state.clone();
        partial.actions[31].kind = kind.into();
        assert_eq!(picked(&partial), 0);
    }
    state.actions[32].kind = "unit_train".into();
    assert_eq!(picked(&state), 0);
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn live_and_offline_archive_share_checkpoints_across_restart_and_new_orders() {
    use super::{
        archive::{self, Mode},
        journal,
    };
    use warzone_app_client::online_delta::StateDelta;
    let mut db = crate::db::test_database();
    db.batch_execute(&archive::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    let mut original = two_settled_raids();
    let mat = scene()
        .workshop
        .as_ref()
        .unwrap()
        .recipes
        .values()
        .find(|r| !r.unit())
        .unwrap();
    original.actions[50].kind = "workshop_start".into();
    original.actions[50].recipe = mat.id;
    original.actions[50].uid = "old-lab".into();
    original.validate(scene()).unwrap();
    insert(&mut db, "restart", &original);
    let load = |db: &mut Client| {
        journal::load(db, &journal::Cache::default(), "restart")
            .unwrap()
            .unwrap()
            .state
    };
    let batch = |db: &mut Client, mode| archive::run(db, scene(), "raid-moves", mode).unwrap();
    let mut current = original.clone();
    {
        let mut tx = db.transaction().unwrap();
        assert!(archive::checkpoint(&mut tx, "restart", 4, scene(), &mut current).unwrap());
        super::write_state(&mut tx, "restart", 4, &current).unwrap();
        tx.commit().unwrap();
    }
    let mut cold = load(&mut db);
    cold.validate(scene()).unwrap();
    let delta = StateDelta::between(&original, &cold).unwrap();
    assert_eq!(delta.actions.as_ref().unwrap().archived, [(1, 2), (3, 4)]);
    assert_eq!(delta.apply(&original).unwrap().actions, cold.actions);
    assert!(cold.actions.iter().any(|a| a.sequence == 51));
    add_old_turns(&mut cold, 600);
    add_old_turns(&mut original, 600);
    super::write_state(&mut db, "restart", 5, &cold).unwrap();
    batch(&mut db, Mode::Apply);
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM profile_action_archive WHERE NOT restored",
            &[]
        )
        .unwrap()
        .get::<_, i64>(0),
        2
    );
    let mut after = load(&mut db);
    assert!(after.actions.iter().any(|a| a.sequence == 51));
    add_old_turns(&mut after, 3);
    add_old_turns(&mut original, 3);
    super::write_state(&mut db, "restart", 7, &after).unwrap();
    batch(&mut db, Mode::Restore);
    assert_eq!(
        serde_json::to_vec(&load(&mut db)).unwrap(),
        serde_json::to_vec(&original).unwrap()
    );
}

#[test]
fn archive_only_discards_an_empty_adjacent_raid_preview() {
    use super::archive::removable;
    use warzone_app_client::online::RAID_ID;
    let mut profile = State::seed(scene(), "empty-preview".into()).unwrap();
    add_old_turns(&mut profile, 512);
    for (i, kind) in ["mission_open", "mission_cancel"].into_iter().enumerate() {
        let a = &mut profile.actions[i];
        a.kind = kind.into();
        a.recipe = RAID_ID;
        a.uid = format!("mission-{RAID_ID}-1");
    }
    assert!(removable(&profile, scene()).contains(&1));
    let mut random = profile.clone();
    random.actions[0].entropy.push(99);
    assert!(!removable(&random, scene()).contains(&1));
    let mut different = profile.clone();
    different.actions[1].uid = "other".into();
    assert!(!removable(&different, scene()).contains(&1));
    profile.actions[1].sequence = 3;
    assert!(!removable(&profile, scene()).contains(&1));
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn paid_training_survives_archival_cold_open_cancel_and_same_second_restart() {
    use super::{
        archive::{self, Mode},
        journal,
    };
    use warzone_app_client::{production::Command, world::SE};
    let mut db = crate::db::test_database();
    db.batch_execute(&archive::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    let scene = scene();
    let mut base = legacy_archive_seed(scene, "training-archive".into()).unwrap();
    base.test_only = true;
    base.resources.extend([
        ("level".into(), 30),
        ("exp".into(), 100_000),
        ("playMoney".into(), 1_000_000),
        ("fuel".into(), 50_000),
        ("iron".into(), 50_000),
    ]);
    base.sync_preferences();
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| base.placement_type(scene, 1005, "", x, y, SE).is_ok())
        .unwrap();
    let mut wall = 1_795_000_000;
    let mut word = 9u32;
    let mut entropy = || {
        word = word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(word)
    };
    base = base
        .buy_building(scene, 1005, x, y, SE, wall, &mut entropy)
        .unwrap()
        .0;
    let uid = base.selected.clone().unwrap();
    wall += base.entities[&uid]["buildTotalTime"].as_i64().unwrap() + 1;
    if base.construction_pending(scene, &uid) {
        base = base
            .finish_construction(scene, &uid, wall, &mut entropy)
            .unwrap()
            .0;
    }
    let start = Command::Start {
        uid: uid.clone(),
        recipe: 2001,
    };
    let mut active = base
        .workshop_apply(scene, &start, wall, &mut entropy)
        .unwrap()
        .0;
    let earlier = active.actions.len();
    add_old_turns(&mut active, 800);
    for i in earlier..active.actions.len() {
        active.actions[i].at = active.last_action_time;
    }
    let original = active.process_cancel_quote(scene, &uid, wall).unwrap();
    insert(&mut db, "order", &active);
    archive::run(&mut db, scene, "training-archive", Mode::Apply).unwrap();
    let load = |db: &mut Client| {
        journal::load(db, &journal::Cache::default(), "order")
            .unwrap()
            .unwrap()
            .state
    };
    let compact = load(&mut db);
    assert!(compact.actions.len() < active.actions.len());
    let quote = compact.process_cancel_quote(scene, &uid, wall).unwrap();
    assert_eq!(quote.command, original.command);
    assert_eq!(quote.refund, original.refund);
    let cancel_restart = |s: &State| {
        let cancelled = s.cancel_process(scene, &quote.command, wall).unwrap().0;
        let restarted = cancelled
            .workshop_apply(scene, &start, wall, || Ok(99))
            .unwrap()
            .0;
        assert!(
            restarted
                .cancel_process(scene, &quote.command, wall)
                .is_err()
        );
        restarted
    };
    let expected = cancel_restart(&active);
    let restarted = cancel_restart(&compact);
    super::write_state(&mut db, "order", 5, &restarted).unwrap();
    archive::run(&mut db, scene, "training-archive", Mode::Restore).unwrap();
    assert_eq!(
        serde_json::to_vec(&load(&mut db)).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for temporary PostgreSQL tables"]
fn checkpoint_blocks_never_overlap_or_supply_gameplay_state() {
    use super::checkpoint;
    let mut db = crate::db::test_database();
    db.batch_execute(&checkpoint::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    let mut original = State::seed(scene(), "event-block".into()).unwrap();
    insert(&mut db, "blocks", &original);
    let mut tx = db.transaction().unwrap();
    for rev in [4, 5] {
        let start = original.revision;
        add_old_turns(&mut original, 512);
        for a in &mut original.actions {
            if a.sequence > start {
                a.uid = format!("ended-{}", a.sequence);
            }
        }
        let mut next = original.clone();
        assert!(checkpoint::write(&mut tx, "blocks", rev, scene(), &mut next).unwrap());
        assert_eq!(next.actions.len(), 32);
        assert!(!checkpoint::write(&mut tx, "blocks", rev + 1, scene(), &mut next).unwrap());
        assert!(warzone_app_client::online_delta::StateDelta::between(&original, &next).is_err());
        original = next;
    }
    let blocks=tx.query("SELECT after_sequence,through_sequence,events FROM profile_event_blocks ORDER BY revision",&[]).unwrap();
    let mut end = 0;
    for row in blocks {
        assert_eq!(row.get::<_, i64>(0), end);
        let events: Vec<warzone_app_client::production::Action> =
            serde_json::from_str(row.get(2)).unwrap();
        for a in events {
            end += 1;
            assert_eq!(a.sequence, end as u64);
        }
        assert_eq!(row.get::<_, i64>(1), end);
    }
    assert_eq!(end, 992);
    super::write_state(&mut tx, "blocks", 5, &original).unwrap();
    tx.batch_execute("DROP TABLE pg_temp.profile_event_blocks")
        .unwrap();
    let loaded = super::journal::load(&mut tx, &Default::default(), "blocks")
        .unwrap()
        .unwrap();
    loaded.state.validate(scene()).unwrap();
    assert_eq!(loaded.state.facts, original.facts);
    assert_eq!(loaded.state.actions, original.actions);
}
