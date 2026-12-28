use std::{path::Path, sync::OnceLock};
use warzone_app_client::{
    Camera, Scene,
    interface::{Action, View},
    production::{Command, State},
    world::{NewPlacement, SE},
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
        .buy_building(
            &scene,
            NewPlacement::new(building, [x, y], SE),
            wall,
            &mut entropy,
        )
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

#[test]
fn construction_rolls_once_per_bonus_and_only_pays_the_listed_amount() {
    let (scene, state, uid, wall) = building_fixture(1007, false);
    let finish = wall + state.entities[&uid]["buildTotalTime"].as_i64().unwrap();
    for (roll, coins) in [(49, 100), (50, 0)] {
        let mut words = [roll, 99].into_iter();
        let (done, _) = state
            .finish_construction(&scene, &uid, finish, || Ok(words.next().unwrap()))
            .unwrap();
        assert!(words.next().is_none());
        let receipt = done.actions.last().unwrap();
        assert_eq!(receipt.entropy, [roll, 99]);
        assert_eq!(receipt.gains.get("playMoney").copied().unwrap_or(0), coins);
        assert_eq!(
            done.resources["playMoney"] - state.resources["playMoney"],
            coins
        );
        assert_eq!(done.resources["exp"] - state.resources["exp"], 1);
        assert!(
            done.finish_construction(&scene, &uid, finish, || unreachable!())
                .is_err()
        );
    }
}

#[test]
fn construction_uses_paid_terms_after_price_timer_reward_and_speedup_changes() {
    let (mut scene, state, uid, wall) = building_fixture(1003, false);
    let price = scene.construction.as_ref().unwrap().buildings[&1003].cost["playMoney"];
    let quoted = state.process_cancel_quote(&scene, &uid, wall).unwrap();
    let seconds = state.entities[&uid]["buildTotalTime"].as_i64().unwrap();
    let speed = state
        .construction_speedup_quote(&scene, &uid, wall)
        .unwrap();
    assert_eq!(
        quoted.refund["playMoney"],
        price * quoted.refund_percent / 100
    );
    let cancelled = state
        .cancel_process(&scene, &quoted.command, wall)
        .unwrap()
        .0;
    let finished = state
        .finish_construction(&scene, &uid, wall + seconds, || Ok(0))
        .unwrap()
        .0;
    let building = scene
        .construction
        .as_mut()
        .unwrap()
        .buildings
        .get_mut(&1003)
        .unwrap();
    building.cost.insert("playMoney".into(), price + 50);
    building.times = [(1, seconds + 100)].into_iter().collect();
    building.awards.clear();
    scene.pricing.as_mut().unwrap().time_multiplier_bits = 200.0f32.to_bits();
    // A round trip through ordinary saves and a new scene must preserve the order.
    let bytes = serde_json::to_vec(&state).unwrap();
    let state: State = serde_json::from_slice(&bytes).unwrap();
    state.validate(&scene).unwrap();
    let quote = state.process_cancel_quote(&scene, &uid, wall).unwrap();
    assert_eq!(quote.refund, quoted.refund);
    assert_eq!(quote.command, quoted.command);
    assert_eq!(
        state
            .construction_speedup_quote(&scene, &uid, wall)
            .unwrap()
            .cash,
        speed.cash
    );
    state
        .speedup_construction(&scene, &uid, wall)
        .unwrap()
        .0
        .validate(&scene)
        .unwrap();
    let after = state
        .cancel_process(&scene, &quoted.command, wall)
        .unwrap()
        .0;
    assert_eq!(after.resources, cancelled.resources);
    cancelled.validate(&scene).unwrap();
    let done = state
        .finish_construction(&scene, &uid, wall + seconds, || Ok(0))
        .unwrap()
        .0;
    assert_eq!(done.resources, finished.resources);
    assert_eq!(
        done.resources["playMoney"] - state.resources["playMoney"],
        50
    );
    assert_eq!(done.resources["exp"] - state.resources["exp"], 1);
    done.validate(&scene).unwrap();

    // The active catalog has no bonuses now. Display the paid order's receipt.
    let mut playback = warzone_app_client::reward_effects::Playback::default();
    playback.initialize(state.revision);
    playback.update(&scene, &done, 1.);
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    for id in [1, 2] {
        playback.pickup(done.revision, id, 0, 2.);
    }
    let mut view = View::default();
    playback.draw(&mut view, &scene, &done, &camera, 2.1);
    for (id, amount) in [(1, "+50"), (2, "+1")] {
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == format!("bonus:{id}:count") && d.node.text == amount)
        );
    }
    assert!(playback.take_request(&done).is_none());
}

#[test]
fn construction_rejects_modified_tariff_or_debit_and_reads_legacy_orders() {
    let (scene, state, uid, wall) = building_fixture(1003, false);
    let mut legacy = state.clone();
    let site = legacy
        .entities
        .get_mut(&uid)
        .unwrap()
        .as_object_mut()
        .unwrap();
    site.remove("buildRules");
    site.remove("buildCopy");
    // This is the original pre-versioning tariff, even after future edits.
    site.insert("buildTotalTime".into(), 300.into());
    legacy
        .actions
        .last_mut()
        .unwrap()
        .gains
        .insert("playMoney".into(), -500);
    legacy.validate(&scene).unwrap();
    let quoted = legacy.process_cancel_quote(&scene, &uid, wall).unwrap();
    assert_eq!(quoted.refund["playMoney"], 250);
    assert_eq!(quoted.refund_percent, 50);
    legacy
        .cancel_process(&scene, &quoted.command, wall)
        .unwrap()
        .0
        .validate(&scene)
        .unwrap();
    for (field, invalid) in [
        ("buildRules", serde_json::json!("unknown")),
        ("buildRules", serde_json::Value::Null),
        ("buildCopy", serde_json::json!(0)),
        ("buildTotalTime", serde_json::json!(1)),
    ] {
        let mut bad = state.clone();
        bad.entities.get_mut(&uid).unwrap()[field] = invalid;
        assert!(bad.validate(&scene).is_err(), "{field}");
    }
    let mut bad = state.clone();
    bad.actions
        .last_mut()
        .unwrap()
        .gains
        .insert("playMoney".into(), -999_999);
    assert!(bad.validate(&scene).is_err());
    assert!(bad.process_cancel_quote(&scene, &uid, wall).is_err());
}

#[test]
fn construction_topup_keeps_the_exchange_rate_at_purchase() {
    let (mut scene, mut state, _, wall) = fixture(1003);
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(&scene, 1003, "", x, y, SE).is_ok())
        .unwrap();
    state.resources.insert("playMoney".into(), 0);
    state.sync_preferences();
    let mut entropy = 20;
    let (paid, _) = state
        .buy_building_with_shortfall(&scene, NewPlacement::new(1003, [x, y], SE), wall, || {
            entropy += 1;
            Ok(entropy)
        })
        .unwrap();
    assert!(paid.resources["realMoney"] < state.resources["realMoney"]);
    scene
        .pricing
        .as_mut()
        .unwrap()
        .resources
        .get_mut("playMoney")
        .unwrap()
        .price_real *= 4;
    scene
        .construction
        .as_mut()
        .unwrap()
        .buildings
        .get_mut(&1003)
        .unwrap()
        .cost
        .insert("playMoney".into(), 1);
    paid.validate(&scene).unwrap();
    let uid = paid.selected.as_ref().unwrap();
    let quote = paid.process_cancel_quote(&scene, uid, wall).unwrap();
    paid.cancel_process(&scene, &quote.command, wall)
        .unwrap()
        .0
        .validate(&scene)
        .unwrap();
}

#[test]
fn resource_pack_labels_and_purchase_follow_the_live_amount() {
    let (mut scene, state, _, wall) = building_fixture(1003, false);
    let item = scene
        .progression
        .as_mut()
        .unwrap()
        .special_items
        .get_mut(&4001)
        .unwrap();
    item.outputs
        .iter_mut()
        .find(|a| a.kind == "playMoney")
        .unwrap()
        .count = "7319".into();
    let pack = &scene.progression.as_ref().unwrap().special_items[&4001];
    let label = pack.display_name(&scene);
    assert!(label.contains("7319"), "{label}");
    let (paid, message) = state.buy_special(&scene, 4001, wall).unwrap();
    assert!(message.contains("7319"));
    assert_eq!(
        paid.resources["playMoney"] - state.resources["playMoney"],
        7319
    );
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

fn assert_speedup_center(view: &View, texture: &str, construction: bool) {
    let portrait = &view
        .draws
        .iter()
        .find(|d| d.node.texture == texture)
        .unwrap()
        .node;
    let centre = |r: [f64; 4]| r[0] + r[2] * 0.5;
    for id in ["name_txt", "speed_buy"] {
        let control = &view.draws.iter().find(|d| d.node.id == id).unwrap().node;
        assert!(
            (centre(control.rect) - centre(portrait.rect)).abs() < 0.01,
            "{id}"
        );
    }
    assert_eq!(
        portrait.parents.iter().any(|p| p == "production_building"),
        construction
    );
}

#[test]
fn construction_dialog_uses_each_live_building_portrait_and_price() {
    let (mut scene, mut state, uid, wall) = building_fixture(1005, false);
    if scene
        .interface
        .as_ref()
        .unwrap()
        .production_dialogs
        .is_empty()
    {
        return;
    }
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 568,
        height: 320,
    };
    let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    // Use one site to cover every timed building, including mercenary variants,
    // without coupling the preview test to shop limits and land requirements.
    for lang in [1, 0] {
        scene.select_language(lang).unwrap();
        state
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), lang.into());
        let ui = scene.interface.as_ref().unwrap();
        for (&id, spec) in &scene.construction.as_ref().unwrap().buildings {
            let Some(seconds) = spec.times.values().copied().find(|&n| n > 0) else {
                continue;
            };
            let site = state.entities.get_mut(&uid).unwrap();
            site["type"] = id.into();
            site["buildTotalTime"] = seconds.into();
            let q = state
                .construction_speedup_quote(&scene, &uid, wall)
                .unwrap();
            let mut view = View::default();
            assert!(warzone_app_client::interface_resources::active_speedup(
                &mut view, &scene, &state, &camera, &uid, now
            ));
            for texture in [
                &ui.production_dialogs["speed_object"],
                &scene.shop.as_ref().unwrap().items[&id].thumbnail,
            ] {
                assert!(
                    view.draws.iter().any(|d| d.node.texture == *texture),
                    "building {id} missing {texture}"
                );
            }
            assert_speedup_center(
                &view,
                &scene.shop.as_ref().unwrap().items[&id].thumbnail,
                true,
            );
            let name = scene.item_name(id, "");
            assert!(!name.trim().is_empty(), "building {id} lang {lang}");
            assert!(
                view.draws
                    .iter()
                    .any(|d| d.node.id == "name_txt" && d.node.text == name),
                "building {id} lang {lang}"
            );
            assert!(
                view.draws
                    .iter()
                    .any(|d| d.node.id == "buyprice_txt" && d.node.text == q.cash.to_string())
            );
            assert!(view.draws.iter().any(|d| d.node.id == "realMoney_icon"));
            assert!(
                view.hits
                    .iter()
                    .any(|h| h.action == Action::ResourceSpeedup)
            );
            assert_eq!(
                view.hits.iter().any(|h| h.action == Action::ProcessCancel),
                state.process_cancel_quote(&scene, &uid, wall).is_ok()
            );
            assert_order_prompts(&view, &scene, &q, lang == 1);
        }
    }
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
            false,
        )
        .unwrap();
        assert!(!selected.hits.iter().any(|h| h.action == Action::Sell));
        assert!(state.sale_quote(&scene, &uid).is_err());
        assert!(state.demolish(&scene, &uid, wall).is_err());
    }
}

#[test]
fn resource_labels_follow_the_selected_language_in_production() {
    let (mut scene, state, uid, wall) = fixture(1010);
    for (language, iron, cash) in [(0, "iron", "banknotes"), (1, "железа", "банкнот")]
    {
        scene.select_language(language).unwrap();
        let (localized, _) = state.set_language(&scene, language).unwrap();
        assert_eq!(localized.resource_name("iron"), iron);
        assert_eq!(localized.resource_name("realMoney"), cash);
        let panel = localized.panel(&scene, &uid, 0, wall).0;
        assert!(panel.contains(iron), "{panel}");
    }
}

#[test]
fn localized_upgrade_notices_agree_for_client_and_server_in_every_language() {
    use warzone_app_client::online::Operation;

    let (mut client, state, uid, wall) = fixture(1019);
    let server = client.localized_scenes().unwrap();
    for (language, name) in [(0, "Medi-Kit"), (1, "Походная аптечка"), (2, "医疗箱")]
    {
        let api = &server[language as usize];
        client.select_language(language).unwrap();
        let (state, _) = state.set_language(&client, language).unwrap();
        let start = state.upgrade_command(&uid, 11000).unwrap();
        let (active, started) = state.upgrade_apply(&client, &start, wall).unwrap();
        let (_, notice) = Operation::Upgrade(start)
            .apply_server_observed(&state, api, wall * 1000, || Ok(0), |_| {})
            .unwrap()
            .unwrap();
        assert_eq!(notice, started);
        assert!(notice.ends_with(name), "{language}: {notice}");

        let collect = active.upgrade_command(&uid, 11000).unwrap();
        let ready = wall + client.upgrades.as_ref().unwrap().items[&11000].seconds + 1;
        let (_, completed) = active.upgrade_apply(&client, &collect, ready).unwrap();
        let (_, notice) = active.upgrade_apply(api, &collect, ready).unwrap();
        assert_eq!(notice, completed);
        assert!(notice.ends_with(name), "{language}: {notice}");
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
            .buy_building(
                &scene,
                NewPlacement::new(1016, [x, y], SE),
                wall,
                &mut entropy,
            )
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
        let mut pending = active
            .begin_production_gather(&scene, &cmd, Family::Resource, ready)
            .unwrap()
            .0;
        assert_eq!(pending.systems.as_ref().unwrap().counter(116, 0), 0);
        pending.fold_profile(&scene, 0).unwrap();
        let mut after = pending
            .settle_production_gathers(&scene, ready + 6, || Ok(99))
            .unwrap()
            .unwrap();
        let amount = scene.economy.as_ref().unwrap().recipes[&recipe].outputs["iron"].count;
        assert_eq!(after.systems.as_ref().unwrap().counter(116, 0), amount);
        after.validate(&scene).unwrap();
        let wallet = after.resources.clone();
        after.fold_profile(&scene, 0).unwrap();
        assert_eq!(after.resources, wallet);
        assert!(
            after
                .settle_production_gathers(&scene, ready + 7, || panic!("already gathered"))
                .unwrap()
                .is_none()
        );
    }
}

fn two_ready_rigs() -> (Scene, State, String, String, i64) {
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
        .buy_building(
            &scene,
            NewPlacement::new(1007, [x, y], SE),
            wall,
            &mut entropy,
        )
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
    (scene, state, first, second, wall)
}

#[test]
fn partial_collection_respects_a_different_rigs_pending_delivery() {
    use warzone_app_client::{online::Operation, production_gather::Family};
    let (scene, mut state, first, second, wall) = two_ready_rigs();
    let c = scene.economy.as_ref().unwrap();
    let cap = state.capacity(c, "fuel");
    let amount = c.recipes[&1008].outputs["fuel"].count;
    state.resources.insert("fuel".into(), cap - amount - 3);
    state.sync_preferences();
    let pending = state
        .begin_production_gather_ms(
            &scene,
            &state.command(c, &first, 0).unwrap(),
            Family::Resource,
            wall * 1000,
        )
        .unwrap()
        .0;
    let q = pending
        .collection_capacity_prompt(&scene, &second, wall + c.time_shift)
        .unwrap()
        .partial
        .unwrap();
    assert_eq!(q.amount, 3);
    check_ready_mark(&scene, &state, &second, wall + c.time_shift, "fuel");
    check_ready_mark(&scene, &pending, &second, wall + c.time_shift, "fuel_red");
    let cmd = pending.command(c, &second, 0).unwrap();
    assert!(pending.apply(&scene, &cmd, wall, || Ok(0)).is_err());
    let credited = Operation::CollectWithLoss(q)
        .apply_server_observed(&pending, &scene, wall * 1000, || Ok(99), |_| {})
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(credited.resources["fuel"], cap - amount);
    assert_eq!(
        credited.reserved_gather_resources(&scene).unwrap()["fuel"],
        amount
    );
    let settled = credited
        .settle_production_gathers_ms(&scene, (wall + 2) * 1000, || Ok(99))
        .unwrap()
        .unwrap();
    assert_eq!(settled.resources["fuel"], cap);
    settled.validate(&scene).unwrap();
}

#[test]
fn resource_callbacks_credit_in_click_order_and_publish_only_after_all_succeed() {
    use warzone_app_client::production_gather::Family;
    let (scene, mut state, first, second, wall) = two_ready_rigs();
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

fn chemist_progress(state: &State) -> i64 {
    state.systems.as_ref().unwrap().preferences["achievements"]["produce_items"]["progress"]
        .as_i64()
        .unwrap()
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
        assert_eq!(chemist_progress(&pending), chemist_progress(&state));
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
            chemist_progress(&collected),
            chemist_progress(&state) + i64::from(family == Family::Material)
        );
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

#[test]
fn swept_academy_and_research_drops_settle_once_locally_and_online() {
    use warzone_app_client::{
        online::{Operation, Timer},
        production_gather::Family,
        reward_effects::Playback,
    };
    for (building, recipe, timer, kind) in [
        (1019, 11000, Timer::UpgradeFlights, "flight_upgrade"),
        (1020, 10000, Timer::ResearchFlights, "flight_research"),
    ] {
        let (scene, state, uid, wall) = fixture(building);
        let active = start(&scene, &state, &uid, recipe, wall);
        let collect = Command::Collect {
            uid: uid.clone(),
            recipe,
            started: active.entities[&uid]["productionStartTime"]
                .as_i64()
                .unwrap(),
        };
        let ready = (wall + 86_400) * 1000;
        let pending = if building == 1019 {
            active
                .upgrade_ui_apply_ms(&scene, &collect, ready)
                .unwrap()
                .0
        } else {
            active
                .begin_production_gather_ms(&scene, &collect, Family::Research, ready)
                .unwrap()
                .0
        };
        let now = ready + 6000;
        let done = if building == 1019 {
            pending
                .settle_upgrade_gathers_ms(&scene, now)
                .unwrap()
                .unwrap()
        } else {
            pending
                .settle_production_gathers_ms(&scene, now, || Ok(99))
                .unwrap()
                .unwrap()
        };
        for state in [&pending, &done] {
            let bytes = serde_json::to_vec(state).unwrap();
            let mut restored: State = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                restored.actions.last().unwrap().rules.as_deref(),
                Some(warzone_app_client::tuning::CALLBACKS_RULESET)
            );
            restored.validate(&scene).unwrap();
            restored.actions.last_mut().unwrap().rules = Some("unknown".into());
            assert!(restored.validate(&scene).is_err());
            restored.actions.last_mut().unwrap().rules = None;
            restored.validate(&scene).unwrap();
        }
        let mut old = done.clone();
        old.actions.last_mut().unwrap().rules = None;
        for (elapsed, due) in [(3749, false), (3750, true)] {
            let actual = if building == 1019 {
                old.upgrade_flights_due_ms(&scene, now + elapsed)
            } else {
                old.research_flights_due_ms(&scene, now + elapsed)
            };
            assert_eq!(actual.unwrap(), due);
        }
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 1280,
            height: 720,
        };
        let mut drops = Playback::default();
        drops.initialize(pending.revision);
        drops.update(&scene, &done, 0.);
        let mut view = View::default();
        drops.draw(&mut view, &scene, &done, &camera, 1.);
        let [x, y, w, h] = view
            .hits
            .iter()
            .find(|h| h.action == Action::BonusPickup(recipe))
            .unwrap()
            .rect;
        for _ in 0..2 {
            assert!(drops.sweep(
                &scene,
                &camera,
                [x - w, y + h / 2.],
                [x + w * 2., y + h / 2.],
                1.
            ));
        }
        assert_eq!(drops.take_request(&done), Some(recipe));
        assert_eq!(drops.take_request(&done), None);
        let pickup = Operation::PickupBonus(recipe);
        let local = done
            .pickup_reward_bonus_ms(&scene, recipe, now + 1000)
            .unwrap()
            .0;
        let online = pickup
            .apply_server_observed(&done, &scene, now + 1000, || Ok(99), |_| {})
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(
            serde_json::to_value(&local).unwrap(),
            serde_json::to_value(&online).unwrap()
        );
        assert_eq!(
            local.actions.last().unwrap().kind.as_str(),
            format!("{kind}_touch")
        );
        assert!(
            local
                .pickup_reward_bonus_ms(&scene, recipe, now + 1001)
                .is_err()
        );
        drops.update(&scene, &online, 1.);
        assert!(!drops.sweep(&scene, &camera, [x, y], [x + w, y + h], 1.));
        let auto = Operation::Settle(timer)
            .apply_server_observed(&done, &scene, now + 4000, || Ok(99), |_| {})
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(auto.actions.last().unwrap().kind.as_str(), kind);
        auto.validate(&scene).unwrap();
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
        .buy_building(&scene, NewPlacement::new(1038, [x, y], SE), wall, &mut rng)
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
        .buy_building(&scene, NewPlacement::new(1038, [x, y], SE), wall, &mut rng)
        .unwrap()
        .0;
    new.validate(&scene).unwrap();
}

fn assert_order_prompts(
    order: &View,
    scene: &Scene,
    price: &warzone_app_client::production_speedup::Quote,
    ru: bool,
) {
    use warzone_app_client::interface::production_dialogs::{Confirmation, confirm};
    let art = &scene.interface.as_ref().unwrap().production_dialogs;
    if !art.contains_key("speed_panel") {
        return;
    }
    let original = order.draws.len();
    let can_cancel = order.hits.iter().any(|h| h.action == Action::ProcessCancel);
    for speed in [false, true] {
        if (speed && price.cash == 0) || (!speed && !can_cancel) {
            continue;
        }
        let mut v = order.clone();
        let choice = if speed {
            Confirmation::Speedup(price)
        } else {
            Confirmation::Cancel(37)
        };
        assert!(confirm(&mut v, scene, ru, choice, 0.3));
        assert!(v.modal);
        assert_eq!(v.hits.len(), 3 + usize::from(can_cancel));
        assert_eq!(
            v.hits.iter().any(|h| h.action == Action::ProcessCancel),
            speed && can_cancel
        );
        assert_eq!(
            v.hits.iter().any(|h| h.action == Action::ResourceSpeedup),
            !speed
        );
        assert!(v.hits.iter().any(|h| h.action == Action::Close));
        assert!(v.draws[original..].iter().all(|d| d.clip.is_some()));
        for (old, new) in order.draws.iter().zip(&v.draws) {
            assert_eq!(old.node.rect, new.node.rect);
        }
        let has = |id: &str, text: &str| {
            v.draws
                .iter()
                .any(|d| d.node.id == id && d.node.text == text)
        };
        if speed {
            assert!(has(
                "speed_caption",
                if ru { "Ускорить" } else { "Speed up" }
            ));
            assert!(has("speed_price", &price.cash.to_string()));
            assert!(v.draws.iter().any(|d| d.node.id == "speed_money"));
        } else {
            assert!(has("cancel_yes", if ru { "Да" } else { "Yes" }));
            assert!(
                v.draws
                    .iter()
                    .any(|d| d.node.id == "cancel_refund" && d.node.text.contains("37%"))
            );
        }
        for (action, name) in [
            (Action::Confirm, "speed_yes"),
            (Action::Dismiss, "speed_no"),
        ] {
            let [x, y, w, h] = v.hits.iter().find(|h| h.action == action).unwrap().rect;
            let face = v
                .draws
                .iter()
                .find(|d| d.node.texture == art[name])
                .unwrap();
            let [bx, by, bw, bh] = face.node.rect;
            // Both complete bevels have visible padding above the hit target.
            assert!((x - bx - bw * 4. / 148.).abs() < 1e-6);
            assert!((y - by - bh * 5. / 50.).abs() < 1e-6);
            assert!(v.hit((x + w / 2.) as i32, (y + h / 2.) as i32) == Some(action));
        }
    }
}

#[test]
fn oil_order_uses_the_eight_bottom_drawer_frames_and_supports_old_packs() {
    use warzone_app_client::interface::production_dialogs::{Confirmation, confirm};
    let (mut scene, state, uid, wall) = fixture(1007);
    let active = start(&scene, &state, &uid, 1008, wall);
    let q = active.production_speedup_quote(&scene, &uid, wall).unwrap();
    assert!(q.cash > 0);
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 568,
        height: 320,
    };
    let mut order = View::default();
    assert!(warzone_app_client::interface_resources::active_speedup(
        &mut order,
        &scene,
        &active,
        &camera,
        &uid,
        wall + scene.economy.as_ref().unwrap().time_shift,
    ));
    if scene
        .interface
        .as_ref()
        .unwrap()
        .production_dialogs
        .contains_key("speed_panel")
    {
        assert_order_prompts(&order, &scene, &q, true);
        let bg = &order
            .draws
            .iter()
            .find(|d| d.node.id == "speed_oil")
            .unwrap()
            .node;
        let scale = bg.rect[2] / 496.;
        let positions = [225., 248., 271., 293.95, 317., 340., 328., 336.];
        for (frame, y) in positions.into_iter().enumerate() {
            let mut view = order.clone();
            assert!(confirm(
                &mut view,
                &scene,
                true,
                Confirmation::Speedup(&q),
                (frame as f64 + 0.1) / 30.
            ));
            let panel = &view.draws[order.draws.len()];
            assert_eq!(panel.node.id, "speed_panel");
            let seam = bg.rect[1] + 334. * scale;
            assert!((panel.clip.unwrap()[1] - seam).abs() < 1e-6);
            assert!((panel.node.rect[1] - bg.rect[1] - (y - 5.) * scale).abs() < 1e-6);
            assert_eq!(
                view.hits.iter().any(|h| h.action == Action::Confirm),
                frame == 7
            );
            assert!(view.hits.iter().all(|h| h.rect[1] + h.rect[3] <= 320.));
        }
    }
    scene
        .interface
        .as_mut()
        .unwrap()
        .production_dialogs
        .remove("speed_no");
    let count = order.draws.len();
    assert!(!confirm(
        &mut order,
        &scene,
        true,
        Confirmation::Cancel(37),
        1.
    ));
    assert_eq!(order.draws.len(), count);
    assert!(order.hits.iter().any(|h| h.action == Action::ProcessCancel));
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
        let ui = scene.interface.as_ref().unwrap();
        if !ui.production_dialogs.is_empty() {
            let (background, portrait) = match building {
                1010 => ("speed_iron", ui.resource_icons[&recipe].as_str()),
                1005 => (
                    "speed_object",
                    active.unit_thumbnail(&scene, recipe).unwrap(),
                ),
                1038 => (
                    "speed_factory",
                    ui.symbols["speedup_item_4801"].nodes[0].texture.as_str(),
                ),
                1020 => ("speed_object", active.unit_thumbnail(&scene, 2005).unwrap()),
                1019 => (
                    "speed_factory",
                    ui.symbols["upgrade_large_11000"].nodes[0].texture.as_str(),
                ),
                _ => unreachable!(),
            };
            assert!(
                view.draws
                    .iter()
                    .any(|d| d.node.texture == ui.production_dialogs[background])
            );
            assert_speedup_center(&view, portrait, false);
            let q = active.production_speedup_quote(&scene, &uid, wall).unwrap();
            for ru in [true, false] {
                assert_order_prompts(&view, &scene, &q, ru);
            }
            assert!(
                view.draws
                    .iter()
                    .any(|d| d.node.id == "buyprice_txt" && d.node.text == q.cash.to_string())
            );
            assert!(view.draws.iter().any(|d| d.node.id == "realMoney_icon"));
            assert!(
                view.draws
                    .iter()
                    .any(|d| d.node.id == "header_txt" && d.node.text == "В работе")
            );
            assert!(
                view.draws
                    .iter()
                    .any(|d| d.node.id == "name_txt" && !d.node.text.trim().is_empty())
            );
        }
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

fn mine_with_storage() -> (Scene, State, String, i64) {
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
            .buy_building(
                &scene,
                NewPlacement::new(1016, [x, y], SE),
                wall,
                &mut entropy,
            )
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
    (scene, base, uid, wall)
}

#[test]
fn production_percentages_include_zero_and_one_hundred() {
    use warzone_app_client::production::probability;
    for chance in 0..=100 {
        let wins = (0..100).filter(|&word| probability(word, chance)).count();
        assert_eq!(wins, chance as usize);
    }
}

#[test]
fn iridium_roll_uses_the_paid_shift_after_reload_and_speedup() {
    use warzone_app_client::tuning::{LEGACY_PRODUCTION_RULESET, PRODUCTION_RULESET};
    let (scene, base, uid, wall) = mine_with_storage();
    for (recipe, percent) in [(1000, 2), (1022, 3)] {
        let active = start(&scene, &base, &uid, recipe, wall);
        let terms = &scene.economy.as_ref().unwrap().recipes[&recipe];
        assert_eq!(terms.special_probability, percent);
        assert_eq!(
            active.actions.last().unwrap().rules.as_deref(),
            Some(PRODUCTION_RULESET)
        );
        for rules in [
            None,
            Some(LEGACY_PRODUCTION_RULESET),
            Some(PRODUCTION_RULESET),
        ] {
            let mut paid = active.clone();
            paid.actions.last_mut().unwrap().rules = rules.map(str::to_owned);
            let saved: State = serde_json::from_slice(&serde_json::to_vec(&paid).unwrap()).unwrap();
            saved.validate(&scene).unwrap();
            let fast = saved.speedup_production(&scene, &uid, wall).unwrap().0;
            let current = rules == Some(PRODUCTION_RULESET);
            for (ready, now) in [(&saved, wall + terms.seconds + 1), (&fast, wall + 1)] {
                let cmd = ready
                    .command(scene.economy.as_ref().unwrap(), &uid, 0)
                    .unwrap();
                // At 100 the new roll wraps to zero. At 102 or 103 only
                // the older inclusive threshold awards the item.
                for (word, win) in [(100, current), (100 + percent as u32, !current)] {
                    let mut words = [99, word].into_iter();
                    let (paid, _) = ready
                        .apply(&scene, &cmd, now, || Ok(words.next().unwrap()))
                        .unwrap();
                    let action = paid.actions.last().unwrap();
                    assert_eq!(action.entropy, [99, word]);
                    assert_eq!(action.gains.contains_key("item:4807"), win);
                    assert_eq!(chemist_progress(&paid), chemist_progress(ready));
                    assert_eq!(
                        paid.inventory["4807"] - ready.inventory["4807"],
                        i64::from(win)
                    );
                    paid.validate(&scene).unwrap();
                }
            }
        }
    }
}

#[test]
fn mine_legacy_and_new_contracts_collect_their_exact_rewards_after_reload() {
    let (scene, base, uid, wall) = mine_with_storage();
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
fn resource_unlocks_share_both_saved_keys_without_rewriting_orders_or_charging_twice() {
    use warzone_app_client::{
        balance, construction::HARVESTER, interface_resources, online::Operation,
    };
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    for (building, original, current) in [(1010, 1002, 1022), (HARVESTER, 1018, 1006)] {
        let (scene, mut base, uid, wall) = fixture(building);
        base.resources.insert("level".into(), 5);
        base.sync_preferences();
        let run = |op: Operation, state: &State| {
            op.apply_server_observed(state, &scene, wall * 1000, || Ok(99), |_| {})
                .map(|out| out.unwrap().0)
        };
        let buy = |recipe| Operation::UnlockRecipe(uid.clone(), recipe);
        let start = |recipe| {
            Operation::Production(Command::Start {
                uid: uid.clone(),
                recipe,
            })
        };
        for id in [original, current] {
            assert_eq!(balance::source_recipe(id), original);
            assert!(base.needs_recipe_unlock(&scene, id));
            assert!(run(start(id), &base).is_err());
        }
        let paid = run(buy(current), &base).unwrap();
        assert_eq!(paid.actions.last().unwrap().recipe, current);
        let old_key = format!("RecipeUnlock-{original}");
        let new_key = format!("RecipeUnlock-{current}");
        assert!(paid.systems.as_ref().unwrap().flag(&old_key));
        for (keep, missing) in [(&old_key, &new_key), (&new_key, &old_key)] {
            let mut state: State =
                serde_json::from_slice(&serde_json::to_vec(&paid).unwrap()).unwrap();
            let s = state.systems.as_mut().unwrap();
            s.preferences.remove(missing);
            s.set(keep.clone(), 1);
            s.preferences.remove("__energy_recover_seconds");
            assert!(state.adopt_balance(&scene, wall).unwrap());
            assert!(state.systems.as_ref().unwrap().flag(keep));
            assert!(
                !state
                    .systems
                    .as_ref()
                    .unwrap()
                    .preferences
                    .contains_key(missing)
            );
            state.validate(&scene).unwrap();

            let mut panel = View::default();
            assert!(interface_resources::contracts(
                &mut panel, &scene, &state, &camera, &uid
            ));
            assert!(panel.hits.iter().any(|h| h.action == Action::Produce(2)));
            assert!(
                !panel
                    .hits
                    .iter()
                    .any(|h| h.action == Action::RecipeAccess(current))
            );
            for id in [original, current] {
                assert!(!state.needs_recipe_unlock(&scene, id));
                assert!(run(buy(id), &state).is_err());
                let active = run(start(id), &state).unwrap();
                assert_eq!(active.entities[&uid]["productionType"], id);
                assert_eq!(active.actions.last().unwrap().recipe, id);
                active.validate(&scene).unwrap();
            }
            state.systems.as_mut().unwrap().preferences.remove(keep);
            assert!(state.validate(&scene).is_err());
        }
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
    for (old, new) in [1000, 1001, 1002, 1003].into_iter().zip(MINE_RECIPES) {
        assert_eq!(warzone_app_client::balance::source_recipe(new), old);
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

        let art = &scene.interface.as_ref().unwrap().production_dialogs;
        if !art.is_empty() {
            assert!(
                production
                    .draws
                    .iter()
                    .any(|d| d.node.texture == art["speed_factory"])
            );
            assert!(production.draws.iter().any(|d| d.node.id == "money_icon"));
            assert!(production.draws.iter().any(|d| d.node.id == "value_txt"
                && d.node.text == economy.recipes[&new].outputs["playMoney"].count.to_string()));
        }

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
    let mut forged = unlocked;
    let receipt = forged.actions.last_mut().unwrap();
    assert!(receipt.rules.is_some());
    *receipt.gains.get_mut("realMoney").unwrap() -= 1;
    assert!(forged.validate(&scene).is_err());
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

#[test]
fn flash_capacity_and_speedup_controls_fit_small_screens_and_keep_the_ipa_fallback() {
    use warzone_app_client::interface::{production_dialogs, resources};
    let (mut scene, state, uid, wall) = fixture(1007);
    let active = start(&scene, &state, &uid, 1008, wall);
    let now = active.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 568,
        height: 320,
    };
    let mut view = View::default();
    // Startup translates the scene after the Flash overlay is installed.
    let original = scene.interface.as_ref().unwrap().production_dialogs.clone();
    for lang in [1, 0, 1] {
        scene.select_language(lang).unwrap();
        assert_eq!(
            scene.interface.as_ref().unwrap().production_dialogs,
            original
        );
    }
    let art = &scene.interface.as_ref().unwrap().production_dialogs;
    if !art.is_empty() {
        for (building, key) in [(1003, "house"), (1016, "storage")] {
            for offer in [true, false] {
                assert!(production_dialogs::capacity(
                    &mut view, &scene, &state, &camera, building, offer
                ));
                assert!(view.modal && view.draws.iter().any(|d| d.node.texture == art[key]));
                assert_eq!(view.hits.len(), 2);
                assert_eq!(
                    view.hits[1].action,
                    if offer {
                        Action::Confirm
                    } else {
                        Action::Dismiss
                    }
                );
                assert_eq!(view.hits[0].action, Action::Dismiss);
            }
        }
        assert!(resources::active_speedup(
            &mut view, &scene, &active, &camera, &uid, now
        ));
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.texture == art["speed_oil"])
        );
        // The text renderer centres the whole price using the original control paths.
        for id in ["buybtn_txt", "realMoney_icon", "buyprice_txt"] {
            let n = &view.draws.iter().find(|d| d.node.id == id).unwrap().node;
            assert!(n.parents.iter().any(|parent| parent == id));
        }
        let buy = view
            .draws
            .iter()
            .find(|d| d.node.id == "speed_buy")
            .unwrap();
        assert!(buy.node.parents.iter().any(|p| p == "speedup_btn"));
        let hit = view
            .hits
            .iter()
            .find(|h| h.action == Action::ResourceSpeedup)
            .unwrap();
        let [x, y, w, h] = hit.rect;
        view.highlight_pressed(Some(Action::ResourceSpeedup), [x + w / 2., y + h / 2.]);
        let pressed: Vec<_> = view
            .draws
            .iter()
            .filter(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
            .map(|d| d.node.id.as_str())
            .collect();
        assert_eq!(pressed, ["speed_buy"]);
        for h in &view.hits {
            let [x, y, w, hgt] = h.rect;
            assert!(x >= 0. && y >= 0. && x + w <= 568. && y + hgt <= 320.);
            assert_eq!(
                view.hit((x + w / 2.) as i32, (y + hgt / 2.) as i32),
                Some(h.action)
            );
        }
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == "value_txt" && d.node.text == "25")
        );
        let shown = |v: &View| {
            v.draws
                .iter()
                .find(|d| d.node.id == "timer_txt")
                .unwrap()
                .node
                .text
                .clone()
        };
        let initial = shown(&view);
        assert!(resources::active_speedup(
            &mut view,
            &scene,
            &active,
            &camera,
            &uid,
            now + 1
        ));
        assert_ne!(shown(&view), initial);
    }
    scene.interface.as_mut().unwrap().production_dialogs.clear();
    assert!(!production_dialogs::capacity(
        &mut view, &scene, &state, &camera, 1016, true
    ));
    assert!(resources::active_speedup(
        &mut view, &scene, &active, &camera, &uid, now
    ));
    assert!(
        view.hits
            .iter()
            .any(|h| h.action == Action::ResourceSpeedup)
    );
    assert!(!view.draws.iter().any(|d| d.node.id == "speed_oil"));
}

#[test]
fn partial_collection_credits_only_the_confirmed_amount_and_finishes_once() {
    use warzone_app_client::{online::Operation, production_gather::Family, save::Profile};
    for (building, recipe, key) in [
        (1007, 1008, "fuel"),
        (1010, warzone_app_client::balance::MINE_RECIPES[0], "iron"),
    ] {
        let (scene, mut state, uid, mut wall) = fixture(building);
        let c = scene.economy.as_ref().unwrap();
        let total = c.recipes[&recipe].outputs[key].count;
        if state.capacity(c, key) < total {
            let [x, y] = (30..60)
                .flat_map(|x| (30..60).map(move |y| [x, y]))
                .find(|&[x, y]| state.placement_type(&scene, 1016, "", x, y, SE).is_ok())
                .unwrap();
            let mut word = 37u32;
            let mut entropy = || {
                word = word.wrapping_mul(1664525).wrapping_add(1013904223);
                Ok(word)
            };
            state = state
                .buy_building(
                    &scene,
                    NewPlacement::new(1016, [x, y], SE),
                    wall,
                    &mut entropy,
                )
                .unwrap()
                .0;
            let depot = state.selected.clone().unwrap();
            wall += state.entities[&depot]["buildTotalTime"].as_i64().unwrap() + 1;
            state = state
                .finish_construction(&scene, &depot, wall, &mut entropy)
                .unwrap()
                .0;
        }
        let capacity = state.capacity(c, key);
        assert!(capacity >= total);
        let (parent, quest) = if key == "fuel" { (19, 113) } else { (115, 116) };
        let systems = state.systems.as_mut().unwrap();
        systems.set(format!("QST-{parent}"), 1);
        systems.set(format!("QST-{quest}"), 0);
        let before = systems.counter(quest, 0);
        state.resources.insert(key.into(), capacity - 3);
        state.sync_preferences();
        let active = start(&scene, &state, &uid, recipe, wall);
        let ready = wall + c.recipes[&recipe].seconds + 1;
        let quote = |s: &State| {
            s.collection_capacity_prompt(&scene, &uid, ready + c.time_shift)
                .unwrap()
                .partial
        };
        let q = quote(&active).unwrap();
        assert_eq!((q.amount, q.total), (3, total));
        let red = format!("{key}_red");
        check_ready_mark(&scene, &active, &uid, ready + c.time_shift, &red);
        let op = Operation::CollectWithLoss(q.clone());
        let cmd = active.command(c, &uid, 0).unwrap();
        let apply = |s: &State| op.apply_server_observed(s, &scene, ready * 1000, || Ok(0), |_| {});
        // Old clients may request a full collection. It must not turn
        // into a destructive confirmation or circumvent the storage cap.
        assert!(active.apply(&scene, &cmd, ready, || Ok(0)).is_err());
        assert!(
            active
                .begin_production_gather(&scene, &cmd, Family::Resource, ready)
                .is_err()
        );
        assert!(
            op.apply(&active, &scene, (ready - 1) * 1000, || Ok(0))
                .is_err()
        );
        let mut forged = q.clone();
        forged.amount += 1;
        assert!(
            Operation::CollectWithLoss(forged)
                .apply_server_observed(&active, &scene, ready * 1000, || panic!(), |_| {})
                .is_err()
        );
        let mut changed = active.clone();
        changed.resources.insert(key.into(), capacity - 1);
        changed.sync_preferences();
        assert!(apply(&changed).is_err());
        changed.resources.insert(key.into(), capacity);
        changed.sync_preferences();
        assert!(quote(&changed).is_none());
        check_ready_mark(&scene, &changed, &uid, ready + c.time_shift, &red);
        assert!(apply(&changed).is_err());
        changed.resources.insert(key.into(), capacity - total);
        changed.sync_preferences();
        check_ready_mark(&scene, &changed, &uid, ready + c.time_shift, key);
        assert!(
            changed
                .collection_capacity_prompt(&scene, &uid, ready + c.time_shift)
                .is_none()
        );
        assert!(apply(&changed).is_err());

        let full = changed
            .begin_production_gather(&scene, &cmd, Family::Resource, ready)
            .unwrap()
            .0
            .settle_production_gathers(&scene, ready + 6, || Ok(0))
            .unwrap()
            .unwrap();
        let original = serde_json::to_value(&active).unwrap();
        assert!(
            op.apply(&active, &scene, ready * 1000, || Err(
                "rolls unavailable".into()
            ))
            .is_err()
        );
        assert_eq!(serde_json::to_value(&active).unwrap(), original);
        let local = op
            .apply(&active, &scene, ready * 1000, || Ok(0))
            .unwrap()
            .unwrap()
            .0;
        let finished = apply(&active).unwrap().unwrap().0;
        assert_eq!(
            serde_json::to_value(local).unwrap(),
            serde_json::to_value(&finished).unwrap()
        );
        assert_eq!(finished.resources[key], capacity);
        assert_eq!(
            finished.systems.as_ref().unwrap().counter(quest, 0),
            before + 3
        );
        assert_eq!(finished.entities[&uid]["productionType"], 0);
        assert_eq!(finished.entities[&uid]["productionStartTime"], 0);
        assert!(!finished.gathering(&uid));
        let receipt = finished.actions.last().unwrap();
        assert_eq!(receipt.kind, "collect");
        assert_eq!(receipt.gains[key], 3);
        assert_eq!(receipt.entropy, full.actions.last().unwrap().entropy);
        assert_eq!(finished.resources["exp"], full.resources["exp"]);
        assert_eq!(finished.inventory, full.inventory);
        assert_eq!(finished.inventory["4807"], active.inventory["4807"] + 1);
        assert!(apply(&finished).is_err());
        assert!(finished.apply(&scene, &cmd, ready, || Ok(0)).is_err());
        assert!(
            finished
                .settle_production_gathers(&scene, ready + 6, || panic!())
                .unwrap()
                .is_none()
        );
        finished.validate(&scene).unwrap();

        let directory =
            std::env::temp_dir().join(format!("warzone-loss-{building}-{}", std::process::id()));
        let mut profile = Profile::open(&directory, &scene, &finished.seed_sha256, true).unwrap();
        profile.commit(&scene, finished.clone()).unwrap();
        drop(profile);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(directory.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved["format"], "warzone-desktop-save-v7");
        let profile = Profile::open(&directory, &scene, &finished.seed_sha256, true).unwrap();
        assert!(apply(&profile.state).is_err());
        assert_eq!(profile.state.inventory, finished.inventory);
        drop(profile);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}

#[test]
fn partial_collection_dialog_preserves_the_cancel_action_in_both_languages() {
    use warzone_app_client::{capacity::PartialCollection, interface::production_dialogs};
    let (mut scene, mut state, uid, wall) = fixture(1007);
    let art = &scene.interface.as_ref().unwrap().production_dialogs;
    if !art.contains_key("capacity_loss") {
        return;
    }
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 568,
        height: 320,
    };
    let mut q = PartialCollection {
        uid,
        recipe: 1008,
        started: wall,
        total: 112,
        amount: 31,
        fuel: false,
    };
    for (lang, labels) in [
        (1, ["Получим", "Потеряем", "Получить", "Отменить"]),
        (0, ["Receive", "Lose", "Collect", "Cancel"]),
    ] {
        state.systems.as_mut().unwrap().set("langID".into(), lang);
        for (fuel, icon) in [(true, "capacity_fuel"), (false, "capacity_iron")] {
            q.fuel = fuel;
            let mut view = View::default();
            assert!(production_dialogs::capacity_with_partial(
                &mut view,
                &scene,
                &state,
                &camera,
                1016,
                true,
                Some(&q)
            ));
            assert_eq!(
                view.draws
                    .iter()
                    .filter(|d| d.node.texture == art[icon])
                    .count(),
                2
            );
            for text in labels.into_iter().chain(["31", "81"]) {
                assert!(view.draws.iter().any(|d| d.node.text == text), "{text}");
            }
            let rect = |name| {
                view.draws
                    .iter()
                    .find(|d| d.node.id == name)
                    .unwrap()
                    .node
                    .rect
            };
            let [x, y, w, _] = rect("capacity_loss");
            let scale = w / 490.;
            let center = |[x, y, w, h]: [f64; 4]| [x + w / 2., y + h / 2.];
            let [close_x, close_y] = center(rect("dialog_close"));
            assert!((close_x - x - 443. * scale).abs() < 0.01);
            assert!((close_y - y - 50. * scale).abs() < 0.01);
            for (a, b) in [
                ("capacity_get", "capacity_cancel"),
                ("value_gain_txt", "value_loss_txt"),
            ] {
                let [ax, ay] = center(rect(a));
                let [bx, by] = center(rect(b));
                assert!((ax + bx - f64::from(camera.width)).abs() < 0.01);
                assert_eq!(ay, by);
            }
            assert_eq!(view.hits.len(), 3);
            for action in [Action::CollectWithLoss, Action::Cancel, Action::Dismiss] {
                let [x, y, w, h] = view.hits.iter().find(|h| h.action == action).unwrap().rect;
                assert!(x >= 0. && y >= 0. && x + w <= 568. && y + h <= 320.);
                assert_eq!(
                    view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                    Some(action)
                );
            }
        }
    }
    scene
        .interface
        .as_mut()
        .unwrap()
        .production_dialogs
        .remove("capacity_loss");
    let mut fallback = View::default();
    assert!(production_dialogs::capacity_with_partial(
        &mut fallback,
        &scene,
        &state,
        &camera,
        1016,
        true,
        Some(&q)
    ));
    assert!(
        fallback
            .hits
            .iter()
            .all(|h| h.action != Action::CollectWithLoss)
    );
}

fn check_ready_mark(scene: &Scene, state: &State, uid: &str, now: i64, key: &str) {
    let marks = &scene.interface.as_ref().unwrap().ready_marks;
    if marks.is_empty() {
        return;
    }
    let e = &state.entities[uid];
    let [x, y] = scene.projection.project(
        e["x"].as_f64().unwrap() - 16.,
        e["y"].as_f64().unwrap() - 16.,
    );
    let camera = Camera {
        x,
        y,
        zoom: scene.camera[2],
        width: 1280,
        height: 720,
    };
    let view = warzone_app_client::world_markers::build(scene, state, &camera, now);
    let index = state.entities.keys().position(|k| k == uid).unwrap();
    let frame = &view
        .draws
        .iter()
        .find(|d| d.node.id.starts_with(&format!("world:{uid}:")))
        .unwrap()
        .node;
    assert_eq!(frame.texture, marks[key], "{key}");
    let [x, y, w, h] = frame.rect;
    assert!(view.hits.iter().any(|hit| {
        let [a, b, width, height] = hit.rect;
        hit.action == Action::ObjectPrimary(index)
            && (a..a + width).contains(&(x + w / 2.))
            && (b..b + height).contains(&(y + h / 2.))
    }));
}

#[test]
fn ready_marks_follow_collection_capacity() {
    let (scene, state, uid, wall) = fixture(1005);
    let active = start(&scene, &state, &uid, 2001, wall);
    let started = active.entities[&uid]["productionStartTime"]
        .as_i64()
        .unwrap();
    let now = started + active.workshop_choice(&scene, &uid, 0).unwrap().seconds + 1;
    assert!(
        active
            .collection_capacity_prompt(&scene, &uid, now)
            .is_none()
    );
    check_ready_mark(&scene, &active, &uid, now, "unit");
    let mut crowded = active.clone();
    for v in crowded.entities.values_mut().filter(|v| v["type"] == 1003) {
        v["state"] = 1.into();
    }
    assert_eq!(
        crowded
            .collection_capacity_prompt(&scene, &uid, now)
            .unwrap()
            .building,
        1003
    );
    check_ready_mark(&scene, &crowded, &uid, now, "unit_red");
    let mut no_land = active.clone();
    no_land
        .systems
        .as_mut()
        .unwrap()
        .preferences
        .insert("expansionsMap".into(), serde_json::json!({}));
    assert!(
        no_land
            .collection_capacity_prompt(&scene, &uid, now)
            .is_none()
    );
    check_ready_mark(&scene, &no_land, &uid, now, "unit_red");
}

#[test]
fn ready_marks_keep_the_product_hit_and_play_the_ok_timeline_in_both_languages() {
    use warzone_app_client::world_markers::{Playback, build_animated};
    for (building, recipe, key) in [
        // The fixture starts with both resources above storage capacity.
        (1007, 1008, "fuel_red"),
        (
            1010,
            warzone_app_client::balance::MINE_RECIPES[0],
            "iron_red",
        ),
    ] {
        let (mut scene, state, uid, wall) = fixture(building);
        if scene.interface.as_ref().unwrap().ready_marks.is_empty() {
            return;
        }
        let active = start(&scene, &state, &uid, recipe, wall);
        let entity = &active.entities[&uid];
        let now = entity["productionStartTime"].as_i64().unwrap()
            + scene.economy.as_ref().unwrap().recipes[&recipe].seconds
            + 1;
        let [x, y] = scene.projection.project(
            (entity["x"].as_i64().unwrap() - 16) as f64,
            (entity["y"].as_i64().unwrap() - 16) as f64,
        );
        let camera = Camera {
            x,
            y,
            zoom: scene.camera[2],
            width: 1280,
            height: 720,
        };
        let index = active.entities.keys().position(|k| k == &uid).unwrap();
        for language in [0, 1] {
            scene.select_language(language).unwrap();
            let ui = scene.interface.as_ref().unwrap();
            let mut playback = Playback::default();
            playback.update(&scene, &active, now, 0.);
            let at = |t| {
                let v = build_animated(&scene, &active, &camera, now, Some(&playback), t);
                let mut draws = v
                    .draws
                    .iter()
                    .filter(|d| d.node.id.starts_with(&format!("world:{uid}:")));
                let frame = &draws.next().unwrap().node;
                assert_eq!(frame.texture, ui.ready_marks[key]);
                assert!(draws.next().is_none());
                let hit = v
                    .hits
                    .iter()
                    .find(|h| matches!(h.action,Action::ObjectPrimary(i) if i==index))
                    .unwrap();
                assert_eq!(hit.rect[1], frame.rect[1]);
                frame.rect[1]
            };
            assert!(at(1.) < at(0.));
            assert_eq!(at(0.), at(49. / 24.));
        }
    }
}

#[test]
fn checkpoint_preserves_order_identity_and_refunds() {
    let (scene, base, uid, wall) = fixture(1010);
    let active = start(&scene, &base, &uid, 1000, wall);
    let old = active.process_cancel_quote(&scene, &uid, wall).unwrap();
    let (cancelled, _) = active.cancel_process(&scene, &old.command, wall).unwrap();
    let mut restarted = start(&scene, &cancelled, &uid, 1000, wall);
    restarted.fold_profile(&scene, 0).unwrap();
    assert!(
        restarted
            .cancel_process(&scene, &old.command, wall)
            .is_err()
    );
    let quote = restarted.process_cancel_quote(&scene, &uid, wall).unwrap();
    assert_eq!(quote.refund, old.refund);
    assert_ne!(quote.command.sequence, old.command.sequence);
}

#[test]
fn old_contract_keeps_timer_refund_and_yield_after_a_balance_change() {
    let (mut scene, state, uid, wall) = mine_with_storage();
    let active = start(&scene, &state, &uid, 1000, wall);
    let cancel = active.process_cancel_quote(&scene, &uid, wall).unwrap();
    let fast = active.production_speedup_quote(&scene, &uid, wall).unwrap();
    let r = scene
        .economy
        .as_mut()
        .unwrap()
        .recipes
        .get_mut(&1000)
        .unwrap();
    let duration = r.seconds;
    let output = r.outputs["iron"].count;
    r.seconds += 3600;
    r.cost.insert("playMoney".into(), 900);
    r.outputs.get_mut("iron").unwrap().count += 15;
    scene.pricing.as_mut().unwrap().time_multiplier_bits = 200f32.to_bits();
    let bytes = serde_json::to_vec(&active).unwrap();
    let mut saved: State = serde_json::from_slice(&bytes).unwrap();
    saved.validate(&scene).unwrap();
    assert!(saved.actions.last().unwrap().rules.is_some());
    let quote = saved.production_speedup_quote(&scene, &uid, wall).unwrap();
    assert_eq!((quote.remaining, quote.cash), (fast.remaining, fast.cash));
    assert_eq!(
        saved
            .process_cancel_quote(&scene, &uid, wall)
            .unwrap()
            .refund,
        cancel.refund
    );
    saved
        .cancel_process(&scene, &cancel.command, wall)
        .unwrap()
        .0
        .validate(&scene)
        .unwrap();
    let accelerated = saved.speedup_production(&scene, &uid, wall).unwrap().0;
    for (ready, t) in [(&saved, wall + duration + 1), (&accelerated, wall + 1)] {
        let cmd = ready
            .command(scene.economy.as_ref().unwrap(), &uid, 0)
            .unwrap();
        let collected = ready.apply(&scene, &cmd, t, || Ok(0)).unwrap().0;
        assert_eq!(collected.resources["iron"], output);
    }
    saved.actions.last_mut().unwrap().rules = Some("unknown".into());
    assert!(saved.validate(&scene).is_err());
    saved.actions.last_mut().unwrap().rules = None;
    saved.validate(&scene).unwrap();
    assert_eq!(
        saved
            .process_cancel_quote(&scene, &uid, wall)
            .unwrap()
            .refund,
        cancel.refund
    );
}

#[test]
fn training_receipt_cannot_claim_a_legacy_price_after_versioning() {
    let (mut scene, before, uid, wall) = fixture(1005);
    let mut active = start(&scene, &before, &uid, 2001, wall);
    let refund = active.process_cancel_quote(&scene, &uid, wall).unwrap();
    let paid = active.workshop_choice(&scene, &uid, 0).unwrap();
    let r = scene
        .workshop
        .as_mut()
        .unwrap()
        .recipes
        .get_mut(&2001)
        .unwrap();
    r.seconds += 3600;
    r.cost.insert("playMoney".into(), 12345);
    let selected = active.workshop_choice(&scene, &uid, 0).unwrap();
    assert_eq!((selected.seconds, selected.cost), (paid.seconds, paid.cost));
    assert_eq!(
        active
            .process_cancel_quote(&scene, &uid, wall)
            .unwrap()
            .refund,
        refund.refund
    );
    active.validate(&scene).unwrap();
    let start = active.actions.last_mut().unwrap();
    assert!(start.rules.is_some());
    *start.gains.get_mut("playMoney").unwrap() *= 2;
    assert!(active.validate(&scene).is_err());
}

#[test]
fn sale_receipt_uses_its_own_price_table() {
    let (mut scene, state, uid, wall) = fixture(1003);
    let mut sold = state.demolish(&scene, &uid, wall).unwrap().0;
    let receipt = sold.actions.last().unwrap();
    assert!(receipt.rules.is_some());
    let new_price = receipt.gains.get("playMoney").copied().unwrap_or(0) + 19;
    let c = scene.lifecycle.as_mut().unwrap();
    c.prices.remove(&1003);
    c.sales.insert(1003, new_price);
    assert_eq!(state.sale_quote(&scene, &uid).unwrap(), new_price);
    sold.validate(&scene).unwrap();
    sold.actions
        .last_mut()
        .unwrap()
        .gains
        .insert("playMoney".into(), new_price);
    assert!(sold.validate(&scene).is_err());
}
