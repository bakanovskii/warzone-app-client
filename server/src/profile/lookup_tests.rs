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
        "c-online",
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
        INSERT INTO player_presence VALUES('c-online',2000);
        INSERT INTO active_raids(attacker,defender,mission,protected_until_ms) VALUES('d-protected','a','{}',2000);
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
    assert_eq!(expired.0, "c-online");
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
    db.batch_execute("INSERT INTO player_presence VALUES('low',2000); INSERT INTO raid_cooldowns VALUES('viewer','high',1000)").unwrap();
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
fn revenge_is_available_after_either_defence_result_but_only_once() {
    let mut db = crate::db::test_database();
    let mut player = State::seed(scene(), "revenge-both".into()).unwrap();
    player.resources.insert("level".into(), 10);
    insert(&mut db, "defender", &player);
    insert(&mut db, "attacker", &player);
    let now = 1_800_000_000_000i64;
    for won in [true, false] {
        let id:i64=db.query_row("INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron) VALUES('attacker','defender','Attacker',$1,$2,0,0,0,0) RETURNING id",params![now,won],|r|r.try_get(0)).unwrap();
        let history = raid::history(&mut db, "defender", "revenge-both", now).unwrap();
        assert!(history.iter().find(|r| r.id == id).unwrap().can_revenge);
        let (attacker, _) = raid::revenge(scene(), &mut db, "defender", &player, id, now).unwrap();
        assert_eq!(attacker, "attacker");
        raid::use_revenge(&mut db, "defender", now).unwrap();
        assert!(raid::revenge(scene(), &mut db, "defender", &player, id, now).is_err());
        let history = raid::history(&mut db, "defender", "revenge-both", now).unwrap();
        assert!(!history.iter().find(|r| r.id == id).unwrap().can_revenge);
    }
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

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn profile_archive_is_reversible_and_never_replays_awards() {
    use super::{
        archive::{self, Mode},
        journal,
    };
    use warzone_app_client::online_delta::StateDelta;
    let mut db = crate::db::test_database();
    let mut state = State::seed(scene(), "archive-test".into()).unwrap();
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
    state.actions[255].kind = "start".into();
    state.actions[256].kind = "collect".into();
    let removed = super::archive::removable(&state);
    for i in 0..13 {
        assert_eq!(
            removed.contains(&state.actions[i].sequence),
            matches!(i, 0..=2 | 11),
            "index {i}"
        );
    }
    assert!(!removed.contains(&state.actions[255].sequence));
}
