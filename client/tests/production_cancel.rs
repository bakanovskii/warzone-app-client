use std::{path::Path, sync::OnceLock};
use warzone_app_client::{
    Camera, Scene,
    interface::{Action, View},
    production::{Command, State},
    world::SE,
};

fn fixture(building: u32) -> (Scene, State, String, i64) {
    building_fixture(building, true)
}

fn building_fixture(building: u32, finish: bool) -> (Scene, State, String, i64) {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    let scene = SCENE
        .get_or_init(|| {
            Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
        })
        .clone();
    let mut state = State::seed(&scene, "cancel-test".into()).unwrap();
    state.test_only = true;
    state.systems.as_mut().unwrap().set("langID".into(), 1);
    state.resources.extend([
        ("level".into(), 30),
        ("exp".into(), 100_000),
        ("playMoney".into(), 20_000_000),
        ("fuel".into(), 100_000),
        ("iron".into(), 100_000),
        ("realMoney".into(), 100_000),
    ]);
    for id in 4000..5000 {
        state.inventory.insert(id.to_string(), 100);
    }
    state
        .systems
        .as_mut()
        .unwrap()
        .set("UpgradeUnlock-11000".into(), 1);
    state.sync_preferences();
    let mut wall = 1_795_000_000;
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(&scene, building, "", x, y, SE).is_ok())
        .unwrap();
    let mut word = 9u32;
    let mut entropy = || {
        word = word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(word)
    };
    state = state
        .buy_building(&scene, building, x, y, SE, wall, &mut entropy)
        .unwrap()
        .0;
    let uid = state.selected.clone().unwrap();
    if !finish {
        return (scene, state, uid, wall);
    }
    wall += state.entities[&uid]["buildTotalTime"].as_i64().unwrap() + 1;
    if state.construction_pending(&scene, &uid) {
        state = state
            .finish_construction(&scene, &uid, wall, &mut entropy)
            .unwrap()
            .0;
    }
    (scene, state, uid, wall)
}
fn start(scene: &Scene, state: &State, uid: &str, recipe: u32, wall: i64) -> State {
    let command = Command::Start {
        uid: uid.into(),
        recipe,
    };
    let result = match state.entities[uid]["type"].as_u64().unwrap() {
        1019 => state.upgrade_apply(scene, &command, wall),
        1020 => state.research_apply(scene, &command, wall),
        t if scene
            .workshop
            .as_ref()
            .unwrap()
            .buildings
            .contains_key(&(t as u32)) =>
        {
            state.workshop_apply(scene, &command, wall, || Ok(99))
        }
        _ => state.apply(scene, &command, wall, || Ok(99)),
    };
    result.unwrap_or_else(|e| panic!("start {recipe}: {e}")).0
}

#[test]
fn academy_and_research_center_are_permanent_from_placement() {
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    for building in [1019, 1020] {
        let (scene, state, uid, wall) = building_fixture(building, false);
        assert!(state.construction_speedup_quote(&scene, &uid, wall).is_ok());
        assert!(state.process_cancel_quote(&scene, &uid, wall).is_err());
        assert!(state.sale_quote(&scene, &uid).is_err());
        let mut speedup = View::default();
        assert!(warzone_app_client::interface_resources::active_speedup(
            &mut speedup,
            &scene,
            &state,
            &camera,
            &uid,
            wall + scene.economy.as_ref().unwrap().time_shift
        ));
        assert!(
            !speedup
                .hits
                .iter()
                .any(|h| h.action == Action::ProcessCancel)
        );
        let (scene, state, uid, wall) = fixture(building);
        let selected = warzone_app_client::interface::build(
            &scene,
            &state,
            &camera,
            None,
            Some(&uid),
            false,
            0.,
            false,
        )
        .unwrap();
        assert!(!selected.hits.iter().any(|h| h.action == Action::Sell));
        assert!(state.sale_quote(&scene, &uid).is_err());
        assert!(state.demolish(&scene, &uid, wall).is_err());
    }
}

#[test]
fn academy_topup_buys_missing_components_and_starts_the_normal_timer() {
    use warzone_app_client::{online::Operation, pricing::material_price};

    let (scene, mut state, uid, wall) = fixture(1019);
    let recipe = 11034;
    state.inventory.insert("4802".into(), 1);
    state.inventory.insert("4805".into(), 0);
    state.sync_preferences();
    let command = Command::Start {
        uid: uid.clone(),
        recipe,
    };
    let q = state.production_shortfall(&scene, &command).unwrap();
    assert_eq!(q.resources, [("item:4805".into(), 1)].into());
    assert_eq!(q.cash, material_price(&scene, 4805).unwrap());
    assert_eq!(
        state.upgrade_apply(&scene, &command, wall).unwrap_err(),
        "Недостаточно ресурсов или компонентов для улучшения"
    );

    let operation = Operation::StartWithShortfall(command);
    let mut broke = state.clone();
    broke.resources.insert("realMoney".into(), q.cash - 1);
    broke.sync_preferences();
    assert!(
        operation
            .apply(&broke, &scene, wall * 1000, || Ok(99))
            .is_err()
    );

    let (next, _) = operation
        .apply(&state, &scene, wall * 1000, || Ok(99))
        .unwrap()
        .unwrap();
    assert_eq!(
        next.resources["realMoney"],
        state.resources["realMoney"] - q.cash
    );
    assert_eq!(next.inventory["4802"], 0);
    assert_eq!(next.inventory["4805"], 0);
    assert_eq!(next.entities[&uid]["productionType"], recipe);
    assert!(!next.upgrade_ready(recipe));
    let paired = next
        .actions
        .since(next.actions.len() - 2)
        .collect::<Vec<_>>();
    assert_eq!(paired[0].kind, "production_resource_topup");
    assert_eq!(paired[1].kind, "upgrade_start");
    next.validate(&scene).unwrap();
    assert!(
        operation
            .apply(&next, &scene, wall * 1000, || Ok(99))
            .is_err()
    );
}

#[test]
fn mine_gather_counts_actual_iron_once_for_legacy_quests() {
    use warzone_app_client::production_gather::Family;
    let (scene, mut before, uid, mut wall) = fixture(1010);
    before.resources.insert("iron".into(), 0);
    before.systems.as_mut().unwrap().set("QST-115".into(), 1);
    before.sync_preferences();
    // The 140-iron contract needs two real warehouses (75 each).
    let mut word = 37u32;
    let mut entropy = || {
        word = word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(word)
    };
    for _ in 0..2 {
        let [x, y] = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&[x, y]| before.placement_type(&scene, 1016, "", x, y, SE).is_ok())
            .unwrap();
        before = before
            .buy_building(&scene, 1016, x, y, SE, wall, &mut entropy)
            .unwrap()
            .0;
        let storage = before.selected.clone().unwrap();
        wall += before.entities[&storage]["buildTotalTime"]
            .as_i64()
            .unwrap()
            + 1;
        before = before
            .finish_construction(&scene, &storage, wall, &mut entropy)
            .unwrap()
            .0;
    }
    for recipe in warzone_app_client::balance::MINE_RECIPES {
        let active = start(&scene, &before, &uid, recipe, wall);
        let ready = wall + scene.economy.as_ref().unwrap().recipes[&recipe].seconds + 1;
        let cmd = Command::Collect {
            uid: uid.clone(),
            recipe,
            started: active.entities[&uid]["productionStartTime"]
                .as_i64()
                .unwrap(),
        };
        let pending = active
            .begin_production_gather(&scene, &cmd, Family::Resource, ready)
            .unwrap()
            .0;
        assert_eq!(pending.systems.as_ref().unwrap().counter(116, 0), 0);
        let after = pending
            .settle_production_gathers(&scene, ready + 6, || Ok(99))
            .unwrap()
            .unwrap();
        let amount = scene.economy.as_ref().unwrap().recipes[&recipe].outputs["iron"].count;
        assert_eq!(after.systems.as_ref().unwrap().counter(116, 0), amount);
        after.validate(&scene).unwrap();
        assert!(
            after
                .settle_production_gathers(&scene, ready + 7, || panic!("already gathered"))
                .unwrap()
                .is_none()
        );
    }
}
#[test]
fn resource_callbacks_credit_in_click_order_and_publish_only_after_all_succeed() {
    use warzone_app_client::production_gather::Family;
    let (scene, mut state, first, mut wall) = fixture(1007);
    state.resources.insert("fuel".into(), 0);
    state.sync_preferences();

    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(&scene, 1007, "", x, y, SE).is_ok())
        .unwrap();
    let mut word = 301u32;
    let mut entropy = || {
        word = word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(word)
    };
    state = state
        .buy_building(&scene, 1007, x, y, SE, wall, &mut entropy)
        .unwrap()
        .0;
    let second = state.selected.clone().unwrap();
    wall += state.entities[&second]["buildTotalTime"].as_i64().unwrap() + 1;
    state = state
        .finish_construction(&scene, &second, wall, &mut entropy)
        .unwrap()
        .0;
    for uid in [&first, &second] {
        state = start(&scene, &state, uid, 1008, wall);
    }
    wall += scene.economy.as_ref().unwrap().recipes[&1008].seconds + 1;
    let clicked = [&second, &first];
    for uid in clicked {
        let command = state
            .command(scene.economy.as_ref().unwrap(), uid, 0)
            .unwrap();
        let authority =
            warzone_app_client::online::Operation::Gather(command.clone(), Family::Resource)
                .apply_server_observed(&state, &scene, wall * 1_000, || Ok(99), |_| {})
                .unwrap()
                .unwrap()
                .0;
        state = state
            .begin_production_gather_ms(&scene, &command, Family::Resource, wall * 1_000)
            .unwrap()
            .0;
        assert_eq!(
            serde_json::to_value(&state).unwrap(),
            serde_json::to_value(&authority).unwrap()
        );
    }
    let due = wall * 1_000 + 2_000;
    let before = serde_json::to_value(&state).unwrap();
    let mut rolls = 0;
    let error = state
        .settle_production_gathers_ms(&scene, due, || {
            rolls += 1;
            if rolls == 3 {
                Err("entropy unavailable".into())
            } else {
                Ok(99)
            }
        })
        .unwrap_err();
    assert_eq!(error, "entropy unavailable");
    assert_eq!(serde_json::to_value(&state).unwrap(), before);

    let credited = state
        .settle_production_gathers_ms(&scene, due, || Ok(99))
        .unwrap()
        .unwrap();
    let authority = warzone_app_client::online::Operation::Settle(
        warzone_app_client::online::Timer::ProductionGathers,
    )
    .apply_server_observed(&state, &scene, due, || Ok(99), |_| {})
    .unwrap()
    .unwrap()
    .0;
    assert_eq!(
        serde_json::to_value(&credited).unwrap(),
        serde_json::to_value(&authority).unwrap()
    );
    assert_eq!(credited.resources["fuel"], 50);
    assert!(credited.pending_production_gathers().unwrap().is_empty());
    let order: Vec<_> = credited
        .actions
        .iter()
        .filter(|a| a.kind == "collect")
        .map(|a| &a.uid)
        .collect();
    assert_eq!(order, clicked);
    credited.validate(&scene).unwrap();
}

#[test]
fn material_and_research_gathers_keep_their_markers_and_settle_once_online() {
    use warzone_app_client::{
        online::{Operation, Timer},
        production_gather::Family,
        world_markers::Playback,
    };

    for (building, recipe, family) in [
        (1038, 2051, Family::Material),
        (1020, 10000, Family::Research),
    ] {
        let (scene, state, uid, wall) = fixture(building);
        let command = Command::Start {
            uid: uid.clone(),
            recipe,
        };
        let duration = if family == Family::Material {
            scene.workshop.as_ref().unwrap().recipes[&recipe].seconds
        } else {
            scene.research.as_ref().unwrap().items[&recipe].seconds
        };
        let operation = if family == Family::Material {
            Operation::Workshop(command)
        } else {
            Operation::Research(command)
        };
        let server = |op: &Operation, state: &State, now_ms| {
            op.apply_server_observed(state, &scene, now_ms, || Ok(99), |_| {})
        };
        let (active, _) = server(&operation, &state, wall * 1000).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&active).unwrap(),
            serde_json::to_value(start(&scene, &state, &uid, recipe, wall)).unwrap()
        );
        let started = active.entities[&uid]["productionStartTime"]
            .as_i64()
            .unwrap();
        let command = Command::Collect {
            uid: uid.clone(),
            recipe,
            started,
        };
        let gather = Operation::Gather(command.clone(), family);
        let ready = wall + duration + 1;
        assert!(server(&gather, &active, (ready - 1) * 1000).is_err());

        let mut markers = Playback::default();
        markers.update(&scene, &active, started + duration, 1.);
        assert_eq!(markers.offset(&uid, 1.5), 0.);
        markers.update(&scene, &active, started + duration + 1, 2.);
        assert_eq!(markers.offset(&uid, 2.5), 5.);

        let (pending, _) = server(&gather, &active, ready * 1000).unwrap().unwrap();
        assert_eq!(pending.inventory, active.inventory);
        assert!(server(&gather, &pending, ready * 1000 + 1).is_err());
        assert_eq!(
            serde_json::to_value(&pending).unwrap(),
            serde_json::to_value(
                active
                    .begin_production_gather_ms(&scene, &command, family, ready * 1000)
                    .unwrap()
                    .0
            )
            .unwrap()
        );
        markers.update(&scene, &pending, started + duration + 1, 2.5);
        assert_eq!(markers.offset(&uid, 3.), 0.);

        let settle = Operation::Settle(Timer::ProductionGathers);
        let due = ready * 1000 + 2000;
        assert!(server(&settle, &pending, due - 1).unwrap().is_none());
        let (collected, _) = server(&settle, &pending, due).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&collected).unwrap(),
            serde_json::to_value(
                pending
                    .settle_production_gathers_ms(&scene, due, || Ok(99))
                    .unwrap()
                    .unwrap()
            )
            .unwrap()
        );
        assert_eq!(collected.entities[&uid]["productionType"], 0);
        assert!(server(&settle, &collected, due + 1).unwrap().is_none());
        assert!(server(&gather, &collected, due + 1).is_err());
        collected.validate(&scene).unwrap();
    }
}

fn assert_cancel(scene: &Scene, before: &State, active: &State, uid: &str, wall: i64) -> State {
    let quote = active.process_cancel_quote(scene, uid, wall).unwrap();
    let (after, _) = active.cancel_process(scene, &quote.command, wall).unwrap();
    for (key, n) in &before.resources {
        let paid = n - active.resources[key];
        assert_eq!(
            after.resources[key],
            active.resources[key] + paid / 2,
            "refund {key}"
        );
    }
    for (key, n) in &before.inventory {
        let paid = n - active.inventory[key];
        assert_eq!(
            after.inventory[key],
            active.inventory[key] + paid / 2,
            "refund material {key}"
        );
    }
    assert!(after.cancel_process(scene, &quote.command, wall).is_err());
    assert_eq!(after.entities[uid]["productionType"], 0);
    after.validate(scene).unwrap();
    let saved: State = serde_json::from_slice(&serde_json::to_vec(&after).unwrap()).unwrap();
    saved.validate(scene).unwrap();
    // The same authoritative transaction must survive our compact protocol.
    let delta = warzone_app_client::online_delta::StateDelta::between(active, &after).unwrap();
    assert_eq!(
        serde_json::to_value(delta.apply(active).unwrap()).unwrap(),
        serde_json::to_value(&after).unwrap()
    );
    after
}

#[test]
fn cancellation_refunds_each_input_and_allows_same_second_restart_in_every_family() {
    for (building, recipe) in [
        (1010, 1000),
        (1005, 2001),
        (1038, 2051),
        (1020, 10000),
        (1019, 11000),
    ] {
        let (scene, before, uid, wall) = fixture(building);
        let active = start(&scene, &before, &uid, recipe, wall);
        let stale = active
            .process_cancel_quote(&scene, &uid, wall)
            .unwrap()
            .command;
        let after = assert_cancel(&scene, &before, &active, &uid, wall);
        let restarted = start(&scene, &after, &uid, recipe, wall);
        assert!(
            restarted.cancel_process(&scene, &stale, wall).is_err(),
            "stale confirmation {recipe}"
        );
        assert_cancel(&scene, &after, &restarted, &uid, wall);
    }
}

#[test]
fn finished_or_accelerated_process_cannot_be_cancelled_and_refund_cannot_be_forged() {
    let (scene, before, uid, wall) = fixture(1010);
    let active = start(&scene, &before, &uid, 1000, wall);
    let q = active.process_cancel_quote(&scene, &uid, wall).unwrap();
    let seconds = scene.economy.as_ref().unwrap().recipes[&1000].seconds;
    assert!(
        active
            .cancel_process(&scene, &q.command, wall + seconds + 1)
            .is_err()
    );
    let (sped, _) = active.speedup_production(&scene, &uid, wall).unwrap();
    assert!(sped.cancel_process(&scene, &q.command, wall).is_err());
    let (mut after, _) = active.cancel_process(&scene, &q.command, wall).unwrap();
    *after
        .actions
        .last_mut()
        .unwrap()
        .gains
        .get_mut("playMoney")
        .unwrap() += 1;
    assert!(after.validate(&scene).is_err());
    // 125 coins paid -> 62 returned, without XP or output.
    assert_eq!(q.refund["playMoney"], 62);
    assert_eq!(after.resources["iron"], before.resources["iron"]);
    assert_eq!(after.resources["exp"], before.resources["exp"]);
}

#[test]
fn construction_cancellation_frees_the_footprint_and_limit_without_finish_reward() {
    let (scene, mut before, _, wall) = fixture(1038);
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| before.placement_type(&scene, 1038, "", x, y, SE).is_ok())
        .unwrap();
    before.resources.insert("playMoney".into(), 20_000_000);
    before.sync_preferences();
    let mut word = 32u32;
    let mut rng = || {
        word = word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(word)
    };
    let (active, _) = before
        .buy_building(&scene, 1038, x, y, SE, wall, &mut rng)
        .unwrap();
    let uid = active.selected.clone().unwrap();
    let q = active.process_cancel_quote(&scene, &uid, wall).unwrap();
    assert_eq!(q.refund["playMoney"], 500); // Second laboratory costs 1000.
    let (after, _) = active.cancel_process(&scene, &q.command, wall).unwrap();
    assert_eq!(after.entities[&uid]["isDeleted"], true);
    assert!(after.selected.is_none());
    assert_eq!(after.resources["exp"], before.resources["exp"]);
    assert_eq!(after.building_count(1038), 1);
    assert!(
        after
            .finish_construction(&scene, &uid, wall + 1000, || Ok(99))
            .is_err()
    );
    assert!(after.placement_type(&scene, 1038, "", x, y, SE).is_ok());
    let new = after
        .buy_building(&scene, 1038, x, y, SE, wall, &mut rng)
        .unwrap()
        .0;
    new.validate(&scene).unwrap();
}

#[test]
fn active_process_panels_have_separate_cancel_and_speedup_controls() {
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    for (building, recipe) in [
        (1010, 1000),
        (1005, 2001),
        (1038, 2051),
        (1020, 10000),
        (1019, 11000),
    ] {
        let (scene, before, uid, wall) = fixture(building);
        let active = start(&scene, &before, &uid, recipe, wall);
        let mut view = View::default();
        assert!(warzone_app_client::interface_resources::active_speedup(
            &mut view,
            &scene,
            &active,
            &camera,
            &uid,
            wall + scene.economy.as_ref().unwrap().time_shift
        ));
        let speedup = view
            .hits
            .iter()
            .find(|h| h.action == Action::ResourceSpeedup)
            .unwrap();
        let cancel = view
            .hits
            .iter()
            .find(|h| h.action == Action::ProcessCancel)
            .unwrap();
        assert!(cancel.rect[1] > speedup.rect[1] + speedup.rect[3]);
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == "process_cancel_txt" && d.node.text == "Отменить")
        );
    }
}

#[test]
fn active_training_uses_upgraded_infantry_and_factory_portraits() {
    for (building, unit, upgrade, research) in
        [(1005, 2001, 11003, None), (1006, 2009, 11036, Some(10004))]
    {
        let (scene, mut state, uid, wall) = fixture(building);
        let preferences = state.systems.as_mut().unwrap();
        preferences.set(format!("Upgrade-{upgrade}"), 1);
        if let Some(research) = research {
            preferences.set(format!("Research-{research}"), 1);
        }
        let active = start(&scene, &state, &uid, unit, wall);
        let mut view = View::default();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 1280,
            height: 720,
        };
        assert!(warzone_app_client::interface_resources::active_speedup(
            &mut view,
            &scene,
            &active,
            &camera,
            &uid,
            wall + scene.economy.as_ref().unwrap().time_shift,
        ));
        let texture = active.unit_thumbnail(&scene, unit).unwrap();
        assert_ne!(
            texture,
            scene.interface.as_ref().unwrap().unit_thumbs[&unit]
        );
        assert!(
            view.draws
                .iter()
                .any(|draw| draw.node.id == format!("active_work_{unit}")
                    && draw.node.texture == texture)
        );
    }
}

#[test]
fn cancelled_profiles_reload_with_a_reader_that_understands_refunds() {
    use warzone_app_client::save::{Profile, validate_import};
    let (scene, before, uid, wall) = fixture(1010);
    let active = start(&scene, &before, &uid, 1000, wall);
    let after = assert_cancel(&scene, &before, &active, &uid, wall);
    let directory =
        std::env::temp_dir().join(format!("warzone-cancel-save-{}", std::process::id()));
    let mut profile = Profile::open(&directory, &scene, &after.seed_sha256, true).unwrap();
    profile.commit(&scene, after.clone()).unwrap();
    let bytes = std::fs::read(directory.join("state.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["format"],
        "warzone-desktop-save-v9"
    );
    validate_import(&bytes, &scene, &after.seed_sha256).unwrap();
    drop(profile);
    let loaded = Profile::open(&directory, &scene, &after.seed_sha256, true).unwrap();
    assert_eq!(
        serde_json::to_value(&loaded.state).unwrap(),
        serde_json::to_value(after).unwrap()
    );
    drop(loaded);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn mine_legacy_and_new_contracts_collect_their_exact_rewards_after_reload() {
    let (scene, mut base, uid, mut wall) = fixture(1010);
    let mut word = 123u32;
    for _ in 0..2 {
        let [x, y] = (30..65)
            .flat_map(|x| (30..65).map(move |y| [x, y]))
            .find(|p| {
                base.placement_type(&scene, 1016, "", p[0], p[1], SE)
                    .is_ok()
            })
            .unwrap();
        let mut entropy = || {
            word = word.wrapping_mul(1664525).wrapping_add(1013904223);
            Ok(word)
        };
        base = base
            .buy_building(&scene, 1016, x, y, SE, wall, &mut entropy)
            .unwrap()
            .0;
        let store = base.selected.clone().unwrap();
        wall += base.entities[&store]["buildTotalTime"].as_i64().unwrap() + 1;
        if base.construction_pending(&scene, &store) {
            base = base
                .finish_construction(&scene, &store, wall, &mut entropy)
                .unwrap()
                .0;
        }
    }
    base.resources.insert("iron".into(), 0);
    base.sync_preferences();
    for (recipe, count) in [(1001, 20), (1021, 25), (1022, 60), (1023, 140)] {
        let active = start(&scene, &base, &uid, recipe, wall);
        let active: State = serde_json::from_slice(&serde_json::to_vec(&active).unwrap()).unwrap();
        active.validate(&scene).unwrap();
        let started = active.entities[&uid]["productionStartTime"]
            .as_i64()
            .unwrap();
        let seconds = scene.economy.as_ref().unwrap().recipes[&recipe].seconds;
        let (collected, _) = active
            .apply(
                &scene,
                &Command::Collect {
                    uid: uid.clone(),
                    recipe,
                    started,
                },
                wall + seconds + 1,
                || Ok(99),
            )
            .unwrap();
        assert_eq!(collected.resources["iron"] - base.resources["iron"], count);
        collected.validate(&scene).unwrap();
        assert!(
            !warzone_app_client::interface::lang(&scene, &format!("#recipe_{recipe}"), "")
                .is_empty()
        );
    }
}

#[test]
fn mine_contracts_and_active_production_keep_their_original_artwork() {
    use warzone_app_client::{balance::MINE_RECIPES, interface_resources};
    let (scene, before, uid, wall) = fixture(1010);
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut view = View::default();
    assert!(interface_resources::contracts(
        &mut view, &scene, &before, &camera, &uid
    ));
    for (old, new) in (1000..1004).zip(MINE_RECIPES) {
        let texture = &scene.interface.as_ref().unwrap().resource_icons[&old];
        let icon = view
            .draws
            .iter()
            .find(|d| d.node.id == format!("recipe_icon_{new}"))
            .unwrap();
        assert_eq!(&icon.node.texture, texture);
        assert!(scene.textures.contains_key(texture));
        let active = start(&scene, &before, &uid, new, wall);
        let mut production = View::default();
        assert!(interface_resources::active_speedup(
            &mut production,
            &scene,
            &active,
            &camera,
            &uid,
            wall + scene.economy.as_ref().unwrap().time_shift
        ));
        let icon = production
            .draws
            .iter()
            .find(|d| d.node.id == format!("active_recipe_{new}"))
            .unwrap();
        assert_eq!(&icon.node.texture, texture);
    }
}

#[test]
fn harvester_contracts_show_the_original_icons_and_preserve_old_payouts() {
    use warzone_app_client::{balance, construction::HARVESTER, interface_resources};
    let (scene, before, uid, wall) = fixture(HARVESTER);
    let economy = scene.economy.as_ref().unwrap();
    let recipes = balance::HARVESTER_RECIPES;
    assert_eq!(&economy.buildings[&HARVESTER].recipes[..4], &recipes);
    assert_eq!(before.choice(economy, &uid, 4), Some(recipes[0]));
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut view = View::default();
    assert!(interface_resources::contracts(
        &mut view, &scene, &before, &camera, &uid
    ));
    let amounts: Vec<_> = view
        .draws
        .iter()
        .filter(|d| d.node.id == "res0_txt")
        .map(|d| d.node.text.as_str())
        .collect();
    assert_eq!(amounts, ["150", "480", "1800", "4800"]);

    let icons = &scene.interface.as_ref().unwrap().resource_icons;
    for ((old, new), old_amount) in (1016..1020).zip(recipes).zip([125, 400, 1500, 4000]) {
        assert_eq!(balance::source_recipe(new), old);
        let icon = view
            .draws
            .iter()
            .find(|d| d.node.id == format!("recipe_icon_{new}"))
            .unwrap();
        assert_eq!(icon.node.texture, icons[&old]);
        assert!(scene.textures.contains_key(&icon.node.texture));

        let active = start(&scene, &before, &uid, new, wall);
        let mut production = View::default();
        let now = active.clock(economy, wall).unwrap();
        assert!(interface_resources::active_speedup(
            &mut production,
            &scene,
            &active,
            &camera,
            &uid,
            now
        ));
        let icon = production
            .draws
            .iter()
            .find(|d| d.node.id == format!("active_recipe_{new}"))
            .unwrap();
        assert_eq!(icon.node.texture, icons[&old]);

        let legacy = start(&scene, &before, &uid, old, wall);
        let command = legacy.command(economy, &uid, 0).unwrap();
        let (after, _) = legacy
            .apply(
                &scene,
                &command,
                wall + economy.recipes[&old].seconds + 1,
                || Ok(99),
            )
            .unwrap();
        assert_eq!(
            after.resources["playMoney"] - before.resources["playMoney"],
            old_amount
        );
    }
    let mut gated = before;
    gated.resources.insert("level".into(), 5);
    gated
        .systems
        .as_mut()
        .unwrap()
        .set("RecipeUnlock-1017".into(), 1);
    gated.sync_preferences();
    assert!(!gated.needs_recipe_unlock(&scene, recipes[1]));
    assert!(gated.needs_recipe_unlock(&scene, recipes[2]));
    let (unlocked, _) = gated.unlock_recipe(&scene, &uid, recipes[2], wall).unwrap();
    assert!(!unlocked.needs_recipe_unlock(&scene, recipes[2]));
    assert!(!unlocked.needs_recipe_unlock(&scene, 1018));
    assert!(unlocked.needs_recipe_unlock(&scene, recipes[3]));
}

#[test]
fn harvester_pays_once_and_advances_the_current_gold_quest() {
    use warzone_app_client::{
        balance::HARVESTER_RECIPES, construction::HARVESTER, production_gather::Family,
    };
    let (scene, mut state, uid, mut wall) = fixture(HARVESTER);
    let economy = scene.economy.as_ref().unwrap();
    let quests = &scene.progression.as_ref().unwrap().quests;
    let earlier = quests.iter().find(|q| q.id == 114).unwrap();
    let later = quests.iter().find(|q| q.id == 117).unwrap();
    let achievements = scene.achievements.as_ref().unwrap();
    let completed = achievements.get(11).unwrap();
    let unrelated = [2, 7, 8].map(|id| achievements.get(id).unwrap());
    let old_progress = unrelated.map(|d| state.achievement_progress(d).count);
    let old_completed = state.achievement_progress(completed).count;
    let systems = state.systems.as_mut().unwrap();
    systems.set("QST-13".into(), 99);
    systems.set("QST-113".into(), 99);

    let contracts = [
        (480, 150, 0, 150, false),
        (1800, 480, 5, 630, false),
        (7200, 1800, 20, 2430, true),
        (28800, 4800, 60, 4800, false),
        (28800, 4800, 60, 9600, true),
    ];
    for (i, (seconds, coins, fuel, progress, complete)) in contracts.into_iter().enumerate() {
        let recipe = HARVESTER_RECIPES[i.min(3)];
        let quest = if i < 3 { earlier } else { later };
        let before = state.exercise_progress(&scene, quest, 0);
        assert_eq!(economy.recipes[&recipe].seconds, seconds);
        let active = start(&scene, &state, &uid, recipe, wall);
        assert_eq!(active.resources["playMoney"], state.resources["playMoney"]);
        assert_eq!(state.resources["fuel"] - active.resources["fuel"], fuel);
        assert_eq!(active.systems.as_ref().unwrap().counter(26, 1), 1);
        let cmd = active.command(economy, &uid, 0).unwrap();
        assert!(
            active
                .begin_production_gather(&scene, &cmd, Family::Resource, wall + seconds)
                .is_err()
        );
        let ready = wall + seconds + 1;
        let (pending, _) = active
            .begin_production_gather(&scene, &cmd, Family::Resource, ready)
            .unwrap();
        assert_eq!(pending.resources["playMoney"], state.resources["playMoney"]);
        assert_eq!(pending.exercise_progress(&scene, quest, 0), before);
        wall = ready + 6;
        let after = pending
            .settle_production_gathers(&scene, wall, || Ok(99))
            .unwrap()
            .unwrap();
        assert_eq!(
            after.resources["playMoney"] - state.resources["playMoney"],
            coins
        );
        assert_eq!(
            after.exercise_progress(&scene, quest, 0),
            (progress, complete)
        );
        assert!(
            after
                .settle_production_gathers(&scene, wall + 1, || panic!("already gathered"))
                .unwrap()
                .is_none()
        );
        if i < 3 {
            assert_eq!(after.exercise_progress(&scene, later, 0), (0, false));
        } else {
            assert_eq!(after.exercise_progress(&scene, earlier, 0), (2430, true));
        }
        state = after;
        if complete {
            state = state.claim_quest(&scene, quest.id, wall).unwrap().0;
            assert!(state.claim_quest(&scene, quest.id, wall).is_err());
        }
        if i == 2 {
            let systems = state.systems.as_mut().unwrap();
            systems.set("QST-115".into(), 99);
            systems.set("QST-116".into(), 99);
        }
    }
    assert_eq!(
        unrelated.map(|d| state.achievement_progress(d).count),
        old_progress
    );
    assert_eq!(
        state.achievement_progress(completed).count,
        old_completed + 2
    );
    state.validate(&scene).unwrap();
}

#[test]
fn ready_training_markers_match_each_finished_unit() {
    let cases: &[(u32, &[(u32, &str)])] = &[
        (
            1005,
            &[(2001, "unit"), (2005, "commandos"), (2017, "sniper")],
        ),
        (
            1006,
            &[
                (2007, "jeep"),
                (2009, "bmp"),
                (2015, "artillery"),
                (2011, "tank"),
            ],
        ),
    ];
    for &(building, recipes) in cases {
        let (scene, mut before, uid, wall) = fixture(building);
        let symbols = &scene.interface.as_ref().unwrap().symbols;
        let mut rendered = std::collections::BTreeSet::new();
        for &(recipe, marker) in recipes {
            let research = scene.workshop.as_ref().unwrap().recipes[&recipe].research;
            if research != 0 {
                before
                    .systems
                    .as_mut()
                    .unwrap()
                    .set(format!("Research-{research}"), 1);
            }
            let active = start(&scene, &before, &uid, recipe, wall);
            let entity = &active.entities[&uid];
            let [x, y] = scene.projection.project(
                (entity["x"].as_i64().unwrap() - 16) as f64,
                (entity["y"].as_i64().unwrap() - 16) as f64,
            );
            let camera = Camera {
                x,
                y,
                zoom: 0.8,
                width: 1280,
                height: 720,
            };
            let started = entity["productionStartTime"].as_i64().unwrap();
            let seconds = active.workshop_choice(&scene, &uid, 0).unwrap().seconds;
            let view = warzone_app_client::world_markers::build(
                &scene,
                &active,
                &camera,
                started + seconds + 1,
            );
            let expected = &symbols[&format!("world_ready_{marker}")]
                .nodes
                .last()
                .unwrap()
                .texture;
            assert!(
                rendered.insert(expected),
                "Duplicate marker for recipe {recipe}"
            );
            assert!(
                view.draws.iter().any(|d| {
                    d.node.id.starts_with(&format!("world:{uid}:")) && d.node.texture == *expected
                }),
                "Marker {marker} missing after recipe {recipe}"
            );
        }
    }
}

#[test]
fn running_production_timers_remain_visible_without_selecting_the_building() {
    let mut camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 0.8,
        width: 1280,
        height: 720,
    };
    for building in [1010, 1007, 1027, 1005, 1006, 1038] {
        let (scene, mut before, uid, wall) = fixture(building);
        let recipe = scene
            .economy
            .as_ref()
            .unwrap()
            .buildings
            .get(&building)
            .and_then(|b| b.recipes.first())
            .copied()
            .or_else(|| {
                scene
                    .workshop
                    .as_ref()
                    .unwrap()
                    .buildings
                    .get(&building)
                    .and_then(|b| b.first())
                    .copied()
            })
            .unwrap();
        if let Some(r) = scene.workshop.as_ref().unwrap().recipes.get(&recipe)
            && r.research != 0
        {
            before
                .systems
                .as_mut()
                .unwrap()
                .set(format!("Research-{}", r.research), 1);
        }
        let active = start(&scene, &before, &uid, recipe, wall);
        let entity = &active.entities[&uid];
        let anchor = scene.projection.project(
            (entity["x"].as_i64().unwrap() - 16) as f64,
            (entity["y"].as_i64().unwrap() - 16) as f64,
        );
        camera.x = anchor[0];
        camera.y = anchor[1];
        let view = warzone_app_client::world_markers::build_selected(
            &scene,
            &active,
            &camera,
            wall + scene.economy.as_ref().unwrap().time_shift,
            None,
            0.,
            None,
            true,
        );
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id.starts_with(&format!("world:{uid}:"))
                    && d.node.id.contains("timer")
                    && !d.node.text.is_empty()),
            "Missing timer for {building}"
        );
    }
}
