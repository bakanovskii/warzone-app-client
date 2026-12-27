use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::OnceLock};
use warzone_app_client::{
    Scene,
    online::Update,
    online_delta::{DeltaReply, JsonDelta, Recovery, Replica, Reply, StateDelta},
    production::{Action, State},
};

fn fixture() -> (&'static Scene, State) {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    let scene = SCENE.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    });
    (scene, State::seed(scene, "test-seed".into()).unwrap())
}
fn update(state: State, revision: u64) -> Update {
    Update {
        state,
        revision,
        now_ms: 1_800_000_000_000,
        changed: true,
        message: "saved".into(),
        visuals: vec![],
        raid: None,
        defences: vec![],
        standings: vec![],
        friends: None,
        visit: None,
        replay: None,
        award: None,
    }
}
fn receipt(i: u64) -> Action {
    Action {
        rules: None,
        shop: None,
        source: None,
        sequence: i,
        at: 1_800_000_000 + i as i64,
        at_ms: None,
        uid: format!("building-{i}"),
        recipe: 1003,
        kind: serde_json::from_value("move".into()).unwrap(),
        gains: BTreeMap::new(),
        entropy: vec![],
        quest_events_pending: vec![],
    }
}
fn roundtrip(before: &State, after: &State) -> State {
    let bytes = serde_json::to_vec(&StateDelta::between(before, after).unwrap()).unwrap();
    let delta: StateDelta = serde_json::from_slice(&bytes).unwrap();
    let actual = delta.apply(before).unwrap();
    let actual_json = serde_json::to_vec(&actual).unwrap();
    let expected_json = serde_json::to_vec(after).unwrap();
    if actual_json != expected_json {
        let i = actual_json
            .iter()
            .zip(&expected_json)
            .position(|(a, b)| a != b)
            .unwrap_or(actual_json.len().min(expected_json.len()));
        panic!(
            "Delta differs at byte {i}: actual={} expected={}",
            String::from_utf8_lossy(
                &actual_json[i.saturating_sub(40)..(i + 80).min(actual_json.len())]
            ),
            String::from_utf8_lossy(
                &expected_json[i.saturating_sub(40)..(i + 80).min(expected_json.len())]
            )
        );
    }
    actual
}

#[test]
fn selling_selected_objects_keeps_online_view_valid_after_delta_or_snapshot() {
    use warzone_app_client::save::Profile;
    let (scene, base) = fixture();
    for kind in ["units", "buildings"] {
        let entity = scene
            .entities
            .iter()
            .find(|e| e.kind == kind && base.sale_quote(scene, &e.uid).is_ok())
            .unwrap_or_else(|| panic!("Missing sale fixture for {kind}"));
        let mut local = base.clone();
        local.selected = Some(entity.uid.clone());
        local.camera = [41., 23., 0.68];
        let (sold, _) = local.demolish(scene, &entity.uid, 1_800_000_000).unwrap();
        assert_eq!(sold.selected, None);
        for delta in [false, true] {
            let reply = if delta {
                Reply::Delta(Box::new(
                    DeltaReply::between(7, &base, update(sold.clone(), 8)).unwrap(),
                ))
            } else {
                Reply::Snapshot(Box::new(update(sold.clone(), 8)))
            };
            let mut replica = Replica {
                revision: 7,
                state: base.clone(),
            };
            let wire = serde_json::to_vec(&reply).unwrap();
            let response = replica
                .receive(serde_json::from_slice(&wire).unwrap())
                .unwrap();
            // The queued snapshot path after a lost reply uses the same rule.
            let mut recovered = response.state.clone();
            recovered.restore_base_selection(local.selected.clone());
            recovered.validate(scene).unwrap();
            assert_eq!(recovered.selected, None);
            let (received, _) = Profile::receive_online(&local, response).unwrap();
            received.validate(scene).unwrap();
            assert_eq!(received.selected, None);
            assert_eq!(received.camera, local.camera);
            assert_eq!(received.entities[&entity.uid]["isDeleted"], true);
            assert_eq!(received.actions.last().unwrap().kind, "entity_sell");
            assert_eq!(received.resources, sold.resources);
        }
    }
}

#[test]
fn restored_base_selection_keeps_live_objects_and_drops_hidden_or_missing_objects() {
    let (_, mut state) = fixture();
    let uid = state
        .entities
        .iter()
        .find(|(_, e)| e["isDeleted"] != true && e["isInBattle"] != true)
        .unwrap()
        .0
        .clone();
    state.restore_base_selection(Some(uid.clone()));
    assert_eq!(state.selected, Some(uid.clone()));
    state.entities.get_mut(&uid).unwrap()["isInBattle"] = json!(true);
    state.restore_base_selection(Some(uid.clone()));
    assert_eq!(state.selected, None);
    state.entities.get_mut(&uid).unwrap()["isInBattle"] = json!(false);
    state.entities.get_mut(&uid).unwrap()["isDeleted"] = json!(true);
    state.restore_base_selection(Some(uid.clone()));
    assert_eq!(state.selected, None);
    state.entities.remove(&uid);
    state.restore_base_selection(Some(uid));
    assert_eq!(state.selected, None);
}

#[test]
fn resource_entity_and_nullable_field_changes_roundtrip_without_unchanged_obstacles() {
    let (_, mut before) = fixture();
    before.inventory.insert("test-item".into(), 1);
    let mut after = before.clone();
    let uid = after.entities.keys().next().unwrap().clone();
    after.entities.get_mut(&uid).unwrap()["x"] = json!(41);
    after.entities.get_mut(&uid).unwrap()["optional"] = Value::Null;
    after.entities.insert(
        "new/uid~literal".into(),
        json!({"uid":"new/uid~literal","type":2001}),
    );
    let removed = after
        .entities
        .keys()
        .find(|k| *k != &uid && *k != "new/uid~literal")
        .unwrap()
        .clone();
    after.entities.remove(&removed);
    after.resources.insert("iron".into(), 15);
    after
        .inventory
        .remove(after.inventory.keys().next().unwrap().clone().as_str());
    after.selected = Some(uid.clone());
    after.camera = [12.125, -9.4, 0.68];
    after.revision += 1;
    let delta = StateDelta::between(&before, &after).unwrap();
    assert_eq!(delta.entities.set.len(), 2);
    assert_eq!(delta.entities.remove, vec![removed]);
    roundtrip(&before, &after);
}

#[test]
fn history_appends_only_new_receipts_and_handles_old_updates_and_truncation() {
    let (_, mut before) = fixture();
    before.actions = (0..600).map(receipt).collect();
    let mut after = before.clone();
    after.actions.push(receipt(600));
    let delta = StateDelta::between(&before, &after).unwrap();
    assert_eq!(delta.actions.as_ref().unwrap().append.len(), 1);
    assert!(delta.actions.as_ref().unwrap().set.is_empty());
    assert!(serde_json::to_vec(&delta).unwrap().len() < 3000);
    roundtrip(&before, &after);
    after.actions[2].quest_events_pending.push((7, 3));
    roundtrip(&before, &after);
    after.actions.truncate(7);
    roundtrip(&before, &after);
}

#[test]
fn mission_open_turn_array_changes_and_return_preserve_exact_floats() {
    let (scene, before) = fixture();
    let battle = warzone_app_client::battle::Battle::new(
        scene.combat.as_ref().unwrap(),
        "mission_1",
        before.mission_roster(scene),
    )
    .unwrap();
    let mut after = before.clone();
    after.mission = Some(warzone_app_client::mission::Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: [1.1, 2.2, 0.68],
        id: "mission_1".into(),
        opened: 1234,
        reward_eligible: true,
        battle,
    });
    let opened = roundtrip(&before, &after);
    let session = after.mission.as_mut().unwrap();
    session.camera[0] = -0.0;
    session.camera_serial = 1;
    session.battle.energy += 1;
    if let Some(unit) = session.battle.units.first_mut() {
        unit.x = 41.123456789012345;
        unit.hp -= 1;
    }
    session.battle.units.reverse();
    session.battle.units.pop();
    let moved = roundtrip(&opened, &after);
    after.mission.as_mut().unwrap().camera[0] = 0.0;
    let moved = roundtrip(&moved, &after);
    after.mission = None;
    roundtrip(&moved, &after);
}

#[test]
fn response_only_status_is_overlaid_even_when_revision_and_saved_state_do_not_change() {
    let (_, mut base) = fixture();
    base.systems
        .as_mut()
        .unwrap()
        .preferences
        .insert("playerName".into(), json!("Current nickname"));
    base.systems
        .as_mut()
        .unwrap()
        .preferences
        .insert("pvpSeasonEnd".into(), json!(100));
    let mut client = base.clone();
    client
        .systems
        .as_mut()
        .unwrap()
        .preferences
        .insert("playerName".into(), json!("Old nickname"));
    client
        .systems
        .as_mut()
        .unwrap()
        .preferences
        .insert("pvpSeasonEnd".into(), json!(50));
    let delta = StateDelta::between(&base, &base).unwrap();
    let actual = delta.apply(&client).unwrap();
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(&base).unwrap()
    );
    let mut after = base.clone();
    after
        .systems
        .as_mut()
        .unwrap()
        .preferences
        .remove("playerName");
    roundtrip(&base, &after);
}

#[test]
fn passive_defence_progress_is_overlaid_without_replaying_claimed_rewards() {
    let (_, mut base) = fixture();
    base.systems
        .as_mut()
        .unwrap()
        .preferences
        .get_mut("achievements")
        .unwrap()["defend_base"]["levels"][0]["awardReceived"] = true.into();
    let client = base.clone();
    let systems = base.systems.as_mut().unwrap();
    systems.set("pvpPassiveWins".into(), 7);
    systems.set("pvpPassiveLosts".into(), 3);
    assert!(base.restore_defence_achievement());
    // The action starts from an already updated server snapshot, while the
    // open browser still holds its earlier copy at the same command revision.
    let delta = StateDelta::between(&base, &base).unwrap();
    let actual = delta.apply(&client).unwrap();
    assert_eq!(
        serde_json::to_value(&actual).unwrap(),
        serde_json::to_value(&base).unwrap()
    );
    assert_eq!(actual.resources, client.resources);
    let twice = delta.apply(&actual).unwrap();
    assert_eq!(
        serde_json::to_value(twice).unwrap(),
        serde_json::to_value(&base).unwrap()
    );
}

#[test]
fn duplicate_out_of_order_and_wrong_seed_deltas_cannot_modify_the_replica() {
    let (_, before) = fixture();
    let mut after = before.clone();
    after.resources.insert("iron".into(), 10);
    let bytes = serde_json::to_vec(&Reply::Delta(Box::new(
        DeltaReply::between(7, &before, update(after.clone(), 8)).unwrap(),
    )))
    .unwrap();
    let mut replica = Replica {
        revision: 7,
        state: before.clone(),
    };
    replica
        .receive(serde_json::from_slice(&bytes).unwrap())
        .unwrap();
    assert!(
        replica
            .receive(serde_json::from_slice(&bytes).unwrap())
            .is_err()
    );
    assert_eq!(replica.revision, 8);
    assert_eq!(
        serde_json::to_value(&replica.state).unwrap(),
        serde_json::to_value(&after).unwrap()
    );
    let delta = DeltaReply::between(6, &before, update(after.clone(), 7)).unwrap();
    assert!(replica.receive(Reply::Delta(Box::new(delta))).is_err());
    // A defence refresh captured before the action must not roll back either
    // the balance or the selected language when the player leaves a visit.
    let mut stale = before;
    stale
        .systems
        .as_mut()
        .unwrap()
        .set("langID".into(), i64::from((after.language_id() + 1) % 3));
    assert!(
        replica
            .receive(Reply::Snapshot(Box::new(update(stale, 7))))
            .is_err()
    );
    assert_eq!(replica.state.language_id(), after.language_id());
    assert_eq!(replica.state.resources, after.resources);
    let mut other = after;
    other.seed_sha256 = "other".into();
    assert!(
        replica
            .receive(Reply::Snapshot(Box::new(update(other, 9))))
            .is_err()
    );
    assert_eq!(replica.revision, 8);
}

#[test]
fn malformed_delta_does_not_partially_apply_resources_history_or_entities() {
    let (_, before) = fixture();
    let mut after = before.clone();
    after.resources.insert("iron".into(), 42);
    let mut delta = StateDelta::between(&before, &after).unwrap();
    let uid = before.entities.keys().next().unwrap().clone();
    delta.entities.set.insert(
        uid,
        JsonDelta::Array {
            before: 0,
            length: 2,
            set: BTreeMap::new(),
        },
    );
    assert!(delta.apply(&before).is_err());
    assert_ne!(before.resources["iron"], 42);
    after.actions.push(receipt(1));
    let mut delta = StateDelta::between(&before, &after).unwrap();
    delta.actions.as_mut().unwrap().before += 1;
    assert!(delta.apply(&before).is_err());
}

#[test]
fn snapshot_recovery_preserves_committed_response_metadata_without_repeating_a_command() {
    let (_, before) = fixture();
    let mut after = before.clone();
    after.resources.insert("iron".into(), 42);
    let mut committed = update(after.clone(), 8);
    committed.award = Some(warzone_app_client::online::LeagueNotice {
        id: 3,
        league: 1,
        rank: 2,
        reward: Default::default(),
        new_year: false,
        land_compensation: None,
    });
    let delta = DeltaReply::between(7, &before, committed).unwrap();
    let mut snapshot = update(after, 8);
    snapshot.now_ms += 10_000;
    let Recovery::Confirmed(recovered) =
        Recovery::from_snapshot(7, Some(Reply::Delta(Box::new(delta))), snapshot)
    else {
        panic!("lost matching command metadata")
    };
    assert_eq!(recovered.now_ms, 1_800_000_010_000);
    assert_eq!(recovered.message, "saved");
    assert_eq!(recovered.award.unwrap().id, 3);
    assert!(recovered.changed);
}

#[test]
fn a_profile_get_cannot_confirm_a_lost_or_mismatched_command_reply() {
    let (_, state) = fixture();
    let delta = |from, to| {
        let reply = DeltaReply::between(from, &state, update(state.clone(), to)).unwrap();
        Some(Reply::Delta(Box::new(reply)))
    };
    for (reply, revision) in [
        (serde_json::from_slice::<Reply>(b"{").ok(), 7),
        (None, 8),
        (delta(7, 7), 7),
        (delta(6, 8), 8),
        (delta(7, 8), 9),
        (delta(7, 9), 9),
    ] {
        let mut snapshot = update(state.clone(), revision);
        snapshot.message.clear();
        let Recovery::Unconfirmed(restored) = Recovery::from_snapshot(7, reply, snapshot) else {
            panic!("a GET was mistaken for a successful command")
        };
        assert_eq!(restored.revision, revision);
        assert!(restored.message.is_empty());
    }
}

#[test]
fn no_op_delta_and_full_snapshot_clients_remain_compatible() {
    let (_, state) = fixture();
    let mut replica = Replica {
        revision: 5,
        state: state.clone(),
    };
    let mut no_op = update(state.clone(), 5);
    no_op.changed = false;
    let wire = Reply::Delta(Box::new(DeltaReply::between(5, &state, no_op).unwrap()));
    let reply = replica
        .receive(serde_json::from_slice(&serde_json::to_vec(&wire).unwrap()).unwrap())
        .unwrap();
    assert!(!reply.changed);
    assert_eq!(replica.revision, 5);
    let snapshot = serde_json::to_vec(&update(state, 6)).unwrap();
    assert!(matches!(
        serde_json::from_slice::<Reply>(&snapshot).unwrap(),
        Reply::Snapshot(_)
    ));
    replica
        .receive(serde_json::from_slice(&snapshot).unwrap())
        .unwrap();
    assert_eq!(replica.revision, 6);
}

#[test]
fn archive_delta_keeps_order_across_blocks_and_rejects_bad_references() {
    let (_, mut base) = fixture();
    base.actions = (1..=2048).map(receipt).collect();
    let mut next = base.clone();
    next.actions = base
        .actions
        .iter()
        .filter(|a| !matches!(a.sequence, 2 | 513 | 1520))
        .cloned()
        .collect();
    next.actions.push(receipt(2049));
    let delta = StateDelta::between(&base, &next).unwrap();
    let patch = delta.actions.as_ref().unwrap();
    assert_eq!(patch.archived, [(1, 2), (512, 513), (1519, 1520)]);
    assert!(patch.set.is_empty());
    assert_eq!(patch.append.len(), 1);
    assert!(serde_json::to_vec(patch).unwrap().len() < 512);
    roundtrip(&base, &next);
    for ids in [
        vec![(512, 513), (1, 2), (1519, 1520)],
        vec![(1, 2), (1, 2), (1519, 1520)],
        vec![(1, 3), (512, 513), (1519, 1520)],
        vec![(1, 2)],
        vec![(1, 2), (512, 513), (2048, 2049)],
    ] {
        let mut broken = StateDelta::between(&base, &next).unwrap();
        broken.actions.as_mut().unwrap().archived = ids;
        assert!(broken.apply(&base).is_err());
    }
    assert_eq!(base.actions.len(), 2048);
    next.actions[600].uid = "edited".into();
    roundtrip(&base, &next);
}
