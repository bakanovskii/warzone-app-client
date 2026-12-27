use std::{path::Path, sync::OnceLock};
use warzone_app_client::{Scene, balance, production::State, pvp};
fn scene() -> &'static Scene {
    static S: OnceLock<Scene> = OnceLock::new();
    S.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    })
}

#[test]
fn first_quest_item_stack_matches_an_empty_or_existing_stack() {
    let scene = scene();
    let mut state = State::seed(scene, "quest-materials".into()).unwrap();
    let quest = scene
        .progression
        .as_ref()
        .unwrap()
        .quests
        .iter()
        .find(|q| q.id == 139)
        .unwrap();
    let systems = state.systems.as_mut().unwrap();
    for parent in &quest.parents {
        systems.set(format!("QST-{parent}"), 99);
    }
    for i in 0..quest.exercises.len() {
        systems.set(format!("Q{}T{i}", quest.id), 99);
    }
    state.sync_preferences();
    let wall = 1_800_000_000;
    for before in [None, Some(0), Some(4)] {
        if let Some(n) = before {
            state.inventory.insert("4801".into(), n);
        }
        let (paid, _) = state.claim_quest(scene, quest.id, wall).unwrap();
        assert_eq!(paid.inventory["4801"], before.unwrap_or(0) + 3);
        assert_eq!(paid.inventory["4804"], 3);
        assert_eq!(paid.actions.last().unwrap().gains["item:4801"], 3);
        assert!(paid.claim_quest(scene, quest.id, wall).is_err());
    }
}

#[test]
fn inventory_rejects_unfunded_debits_and_overflow_without_creating_items() {
    let mut state = State::seed(scene(), "inventory".into()).unwrap();
    assert_eq!(state.add_special_item(4801, 0).unwrap(), 0);
    assert!(state.add_special_item(4801, -1).is_err());
    assert!(!state.inventory.contains_key("4801"));
    assert_eq!(state.add_special_item(4801, 3).unwrap(), 3);
    assert!(state.add_special_item(4801, -4).is_err());
    assert!(state.add_special_item(4801, i64::MAX).is_err());
    assert!(
        state
            .add_special_item(4801, i64::from(i32::MAX) - 3)
            .is_err()
    );
    assert_eq!(state.inventory["4801"], 3);
    assert_eq!(state.add_special_item(4801, -3).unwrap(), -3);
    assert_eq!(state.inventory["4801"], 0);
}

#[test]
fn material_receipts_keep_the_purchase_tariff_after_a_recipe_change() {
    use warzone_app_client::pricing::material_price;
    let mut scene = scene().clone();
    let mut state = State::seed(&scene, "material-price".into()).unwrap();
    state.resources.insert("realMoney".into(), 50_000);
    state.sync_preferences();
    let price = material_price(&scene, 4803).unwrap();
    let (bought, _) = state.buy_material(&scene, 4803, 1_800_000_000).unwrap();
    assert_eq!(bought.resources["realMoney"], 50_000 - price);
    assert_eq!(bought.inventory["4803"], 1);
    assert!(bought.actions.last().unwrap().rules.is_some());
    let recipe = scene
        .workshop
        .as_mut()
        .unwrap()
        .recipes
        .values_mut()
        .find(|r| r.output == 4803)
        .unwrap();
    recipe.seconds += 86400;
    assert_ne!(material_price(&scene, 4803).unwrap(), price);
    for legacy in [false, true] {
        let mut saved = bought.clone();
        if legacy {
            saved.actions.last_mut().unwrap().rules = None;
        }
        let mut loaded: State =
            serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        loaded.validate(&scene).unwrap();
        loaded
            .actions
            .last_mut()
            .unwrap()
            .gains
            .insert("realMoney".into(), -price + 1);
        assert!(loaded.validate(&scene).is_err());
    }
}

#[test]
fn existing_warehouses_cover_tank_research_components_at_level_21() {
    let scene = scene();
    let mut state = State::seed(scene, "warehouse-balance".into()).unwrap();
    let economy = scene.economy.as_ref().unwrap();
    let warehouses = &scene.construction.as_ref().unwrap().buildings[&1016];

    let research = &scene.research.as_ref().unwrap().items[&10005];
    let count = warehouses.max_count(research.min_level);
    assert_eq!(count, 11);
    for i in 0..count {
        state.entities.insert(
            format!("warehouse-{i}"),
            serde_json::json!({"type": 1016, "state": 3, "isDeleted": false}),
        );
    }
    assert_eq!(state.capacity(economy, "fuel"), 14_800);
    assert_eq!(state.capacity(economy, "iron"), 990);
    let workshop = scene.workshop.as_ref().unwrap();
    assert!(state.capacity(economy, "fuel") >= workshop.recipes[&2053].cost["fuel"]);
    assert!(state.capacity(economy, "iron") >= workshop.recipes[&2056].cost["iron"]);

    state.entities.get_mut("warehouse-0").unwrap()["state"] = 0.into();
    state.entities.get_mut("warehouse-1").unwrap()["type"] = 1035.into();
    assert_eq!(state.capacity(economy, "fuel"), 13_500);
    assert_eq!(state.capacity(economy, "iron"), 900);
}

#[test]
fn search_prices_use_three_level_steps() {
    for (level, cost) in [
        (0, 0),
        (2, 0),
        (3, 10),
        (5, 10),
        (8, 20),
        (9, 30),
        (10, 30),
        (30, 100),
        (40, 130),
    ] {
        assert_eq!(pvp::match_price(level).unwrap(), cost);
    }
    assert!(pvp::match_price(-1).is_err());
}

#[test]
fn raid_gold_reserves_groups_before_splitting_types_and_instances() {
    let c = scene().combat.as_deref().unwrap();
    let loot = &c.pvp.as_ref().unwrap().loot;
    let battle = warzone_app_client::battle::Battle::new(c, "pvptutorial_1", vec![]).unwrap();
    let building = battle.units.iter().find(|u| u.id == 1000).unwrap();
    let allocate = |ids: &[u32], gold| {
        let units: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let mut u = building.clone();
                u.id = id;
                u.uid = i.to_string();
                u
            })
            .collect();
        let result = loot
            .distribute(
                &units,
                [gold, 0, 0],
                std::num::NonZeroU32::new(10),
                || unreachable!(),
            )
            .unwrap();
        let shares: Vec<_> = result.iter().map(|l| l.contents[0]).collect();
        assert_eq!(shares.iter().sum::<i32>(), gold / 10);
        shares
    };
    // Both harvesters and both warehouses split their own quarter equally.
    let ids = [1000, 1027, 1027, 1016, 1816, 1006, 1021];
    assert_eq!(
        allocate(&ids, 110_000),
        [2750, 1375, 1375, 1375, 1375, 2750, 0]
    );
    assert_eq!(
        allocate(&[1000, 1027, 1016, 1816, 1035, 1006, 1010], 13_200),
        [330, 330, 110, 110, 110, 180, 150]
    );
    assert_eq!(allocate(&[1000, 1016, 1006], 1000), [25, 25, 50]);
    assert_eq!(allocate(&[1000, 1016], 1000), [50, 50]);
    assert_eq!(allocate(&[1000, 1027, 1027], 1000), [50, 25, 25]);
    assert_eq!(allocate(&[1000], 1000), [100]);
    for gold in [0, 10, 70, 905, 1001, i32::MAX] {
        let split = allocate(&ids, gold);
        assert!(split[1].abs_diff(split[2]) <= 1);
        assert!(split[3].abs_diff(split[4]) <= 1);
    }
}

#[test]
fn discounted_territory_and_legacy_receipts_keep_their_own_prices() {
    use warzone_app_client::expansions::Payment;

    let scene = scene();
    let mut state = State::seed(scene, "land".into()).unwrap();
    state.resources.insert("playMoney".into(), 1_000_000);
    state.resources.insert("realMoney".into(), 100_000);
    let id = state.available_expansions(scene)[0];
    let historic_cash = scene.expansions.as_ref().unwrap().prices[&id];
    let historic_coins = scene
        .pricing
        .as_ref()
        .unwrap()
        .from_cash("playMoney", historic_cash)
        .unwrap();
    let quote = state.expansion_quote(scene, id).unwrap();
    assert_eq!(quote.cash, (historic_cash + 1) / 2);
    assert_eq!(quote.coins, (historic_coins + 1) / 2);

    let (mut legacy, _) = state
        .buy_expansion(scene, id, Payment::Cash, 1_800_000_000)
        .unwrap();
    let receipt = legacy.actions.last_mut().unwrap();
    receipt.rules = None;
    receipt.kind = serde_json::from_value("land_buy_cash".into()).unwrap();
    assert!(legacy.validate_expansions(scene).is_err());
    legacy
        .actions
        .last_mut()
        .unwrap()
        .gains
        .insert("realMoney".into(), -historic_cash);
    legacy.resources.insert(
        "realMoney".into(),
        state.resources["realMoney"] - historic_cash,
    );
    legacy.sync_preferences();

    let next_id = legacy.available_expansions(scene)[0];
    let next_quote = legacy.expansion_quote(scene, next_id).unwrap();
    let (discounted, _) = legacy
        .buy_expansion(scene, next_id, Payment::Coins, 1_800_000_001)
        .unwrap();
    assert_eq!(
        discounted.resources["playMoney"],
        legacy.resources["playMoney"] - next_quote.coins
    );
    discounted.validate_expansions(scene).unwrap();
}
#[test]
fn recharge_is_twice_as_fast_and_old_partial_energy_is_preserved() {
    let scene = scene();
    let mut s = State::seed(scene, "energy".into()).unwrap();
    let wall = 1_800_000_000;
    let now = s.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    assert_eq!(
        scene.progression.as_ref().unwrap().energy_recover_seconds,
        30
    );
    s.spend_energy(scene, now, 4).unwrap();
    let initial = s.energy(scene, now);
    assert_eq!(s.energy(scene, now + 30), initial + 1);
    let p = s.systems.as_mut().unwrap();
    p.preferences.remove("__energy_recover_seconds");
    p.set("energyTime".into(), now + 210);
    let max = s.max_energy(scene);
    assert!(s.adopt_balance(scene, wall).unwrap());
    assert_eq!(s.energy(scene, now), max - 4);
    assert_eq!(s.energy_next_seconds(scene, now), 15);
    assert_eq!(s.energy(scene, now + 15), max - 3);
    assert!(!s.adopt_balance(scene, wall + 1).unwrap());
}
#[test]
fn new_mine_choices_keep_old_outputs_for_active_jobs_and_receipts() {
    let scene = scene();
    let e = scene.economy.as_ref().unwrap();
    let choices = &e.buildings[&1010].recipes;
    assert_eq!(&choices[..4], &balance::MINE_RECIPES);
    for (index, (seconds, count)) in [(1200, 10), (3600, 25), (10800, 60), (28800, 140)]
        .into_iter()
        .enumerate()
    {
        let r = &e.recipes[&choices[index]];
        assert_eq!(r.seconds, seconds);
        assert_eq!(r.outputs["iron"].count, count);
    }
    assert_eq!(e.recipes[&1001].outputs["iron"].count, 20);
    assert_eq!(e.recipes[&1003].outputs["iron"].count, 80);
    assert!(choices.contains(&1001));
}
#[test]
fn skalov_inherits_combat_upgrades_but_keeps_his_identity_and_free_army_slot() {
    let scene = scene();
    let mut s = State::seed(scene, "hero".into()).unwrap();
    let d = &scene.combat.as_ref().unwrap().defs[&2100];
    let mut added = std::collections::BTreeMap::<String, i64>::new();
    for u in scene
        .upgrades
        .as_ref()
        .unwrap()
        .items
        .values()
        .filter(|u| u.affects(2001))
    {
        s.systems
            .as_mut()
            .unwrap()
            .set(format!("Upgrade-{}", u.id), 1);
        for m in u
            .modifiers
            .iter()
            .filter(|m| m.kind == "item" && m.ids.contains(&2001))
        {
            for (key, value) in &m.values {
                if let Some(n) = value.as_i64() {
                    *added.entry(key.clone()).or_default() += n;
                }
            }
        }
    }
    for (key, base) in [
        ("health", d.health),
        ("attack", d.attack),
        ("speed", d.speed),
        ("distance", d.distance),
    ] {
        assert_eq!(
            s.upgraded_stat(scene, 2100, key, base as i64),
            base as i64 + added.get(key).copied().unwrap_or(0),
            "{key}"
        );
    }
    assert_eq!(s.upgraded_stat(scene, 2100, "population", 0), 0);
    assert!(s.upgraded_model(scene, 2100).is_none());
    assert_eq!(s.upgraded_player_definitions(scene)[&2100].model, d.model);
}

#[test]
fn legacy_active_missions_keep_their_hero_stats_and_new_missions_use_inheritance() {
    use warzone_app_client::{battle::Battle, mission::Session, production::Action};
    let scene = scene();
    let mut s = State::seed(scene, "hero-compat".into()).unwrap();
    let u = scene
        .upgrades
        .as_ref()
        .unwrap()
        .items
        .values()
        .find(|u| {
            u.modifiers.iter().any(|m| {
                m.kind == "item" && m.ids.contains(&2001) && m.values.contains_key("health")
            })
        })
        .unwrap();
    s.systems
        .as_mut()
        .unwrap()
        .set(format!("Upgrade-{}", u.id), 1);
    let c = scene.combat.as_ref().unwrap();
    let (name, _) = c
        .missions
        .iter()
        .find(|(_, m)| m.mission_id == 5000)
        .unwrap();
    let battle = Battle::new(c, name, vec![]).unwrap();
    s.actions.push(Action {
        rules: None,
        shop: None,
        source: None,
        sequence: 1,
        at: 100,
        at_ms: None,
        uid: "old".into(),
        recipe: 5000,
        kind: warzone_app_client::production::EventKind::MissionOpen.into(),
        gains: Default::default(),
        entropy: vec![],
        quest_events_pending: vec![],
    });
    s.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: scene.camera,
        id: "old".into(),
        opened: 100,
        reward_eligible: false,
        battle,
    });
    let base = c.defs[&2100].health;
    assert_eq!(s.mission_player_definitions(scene)[&2100].health, base);
    s.mission.as_mut().unwrap().upgrade_classes = Some(1);
    assert!(s.mission_player_definitions(scene)[&2100].health > base);
    s.actions.push(Action {
        rules: None,
        shop: None,
        source: None,
        sequence: 2,
        at: 101,
        at_ms: None,
        uid: "academy".into(),
        recipe: u.id,
        kind: warzone_app_client::production::EventKind::UpgradeFinish.into(),
        gains: Default::default(),
        entropy: vec![],
        quest_events_pending: vec![],
    });
    assert_eq!(
        s.mission_player_definitions(scene)[&2100].health,
        base,
        "An upgrade earned after deployment must wait for return"
    );
}

#[test]
#[ignore = "requires an explicit local WARZONE_BALANCE_CAPTURE"]
fn existing_local_profiles_and_active_raids_survive_the_balance_update() {
    let path = std::env::var("WARZONE_BALANCE_CAPTURE").unwrap();
    let rows: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        let mut scene = scene().clone();
        if row["raid"].is_object() {
            warzone_app_client::online::install_raid(
                &mut scene,
                serde_json::from_value(row["raid"].clone()).unwrap(),
            )
            .unwrap();
        }
        let mut state: State = serde_json::from_value(row["state"].clone()).unwrap();
        state.validate(&scene).unwrap();
        if state.mission.is_some() {
            state.mission_scene(&scene).unwrap();
        }
        let resources = state.resources.clone();
        let entities = state.entities.clone();
        let actions = state.actions.clone();
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
        let mut legacy = scene.clone();
        legacy.progression.as_mut().unwrap().energy_recover_seconds *= 2;
        let previous = state.energy(&legacy, now);
        let old = state
            .systems
            .as_ref()
            .unwrap()
            .integer("__energy_recover_seconds")
            == 0;
        state.adopt_balance(&scene, wall).unwrap();
        state.validate(&scene).unwrap();
        assert_eq!(state.resources, resources);
        assert_eq!(state.entities, entities);
        assert_eq!(state.actions, actions);
        if old {
            assert_eq!(state.energy(&scene, now), previous);
        }
    }
}

#[test]
fn legacy_mine_unlocks_are_reused_even_when_awarded_after_the_balance_update() {
    let scene = scene();
    let mut s = State::seed(scene, "mine-unlock".into()).unwrap();
    s.resources.insert("level".into(), 1);
    assert!(s.needs_recipe_unlock(scene, 1021));
    s.systems
        .as_mut()
        .unwrap()
        .set("RecipeUnlock-1001".into(), 1);
    assert!(!s.needs_recipe_unlock(scene, 1021));
    assert_eq!(warzone_app_client::balance::source_recipe(1021), 1001);
}

#[test]
fn new_mine_recipe_ids_progress_the_original_resource_and_contract_quests() {
    let scene = scene();
    let mut config = scene.progression.as_ref().unwrap().clone();
    let mut systems = State::seed(scene, "mine-quests".into())
        .unwrap()
        .systems
        .unwrap();
    systems.set("QST-115".into(), 1);
    systems.set("QST-118".into(), 1);
    for (n, id) in balance::MINE_RECIPES.into_iter().enumerate() {
        let mut quest = config.quests.iter().find(|q| q.id == 4).unwrap().clone();
        quest.id = 9000 + n as u32;
        quest.parents = vec![0];
        quest.level = 0;
        let mut exercise = quest.exercises[1].clone();
        exercise.item_id = balance::source_recipe(id);
        quest.exercises = vec![exercise.clone()];
        exercise.kind = "collect_recipe".into();
        quest.exercises.push(exercise);
        config.quests.push(quest);
        systems.event(&config, 30, 3, id).unwrap();
        systems.event(&config, 30, 4, id).unwrap();
        systems
            .production_resource(
                &config,
                id,
                "iron",
                scene.economy.as_ref().unwrap().recipes[&id].outputs["iron"].count,
            )
            .unwrap();
        assert_eq!(systems.counter(9000 + n as u32, 0), 1);
        assert_eq!(systems.counter(9000 + n as u32, 1), 1);
    }
    assert_eq!(systems.counter(116, 0), 235);
    assert_eq!(systems.counter(119, 0), 235);
    systems
        .production_resource(&config, 1004, "iron", 999)
        .unwrap();
    assert_eq!(systems.counter(116, 0), 235);
    systems
        .production_resource(&config, 1001, "iron", 20)
        .unwrap();
    assert_eq!(systems.counter(116, 0), 255);
}

#[test]
fn half_full_energy_can_pay_for_actions_and_refill_text_does_not_claim_it_is_running_out() {
    let scene = scene();
    let mut state = State::seed(scene, "half-energy".into()).unwrap();
    state.resources.insert("level".into(), 12);
    state.systems.as_mut().unwrap().set("langID".into(), 1);
    let now = state
        .clock(scene.economy.as_ref().unwrap(), 1_800_000_000)
        .unwrap();
    let max = state.max_energy(scene);
    state.spend_energy(scene, now, max - 80).unwrap();
    assert_eq!(state.energy(scene, now), 80);
    let camera = warzone_app_client::Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut view = warzone_app_client::interface::View::default();
    warzone_app_client::interface_energy::build(&mut view, scene, &state, &camera, now).unwrap();
    let hint = &view
        .draws
        .iter()
        .find(|d| d.node.id == "refill_hint_txt")
        .unwrap()
        .node
        .text;
    assert!(!hint.contains("законч"));
    assert!(hint.contains("полного запаса"));
    for _ in 0..10 {
        state.spend_energy(scene, now, 1).unwrap();
    }
    assert_eq!(state.energy(scene, now), 70);
}

#[test]
fn mercenary_prices_slots_and_combat_upgrades_start_after_tier_two() {
    let scene = scene();
    let mut s = State::seed(scene, "mercenary".into()).unwrap();
    let workshop = scene.workshop.as_ref().unwrap();
    let shop = scene.shop.as_ref().unwrap();
    for (id, price, tier_two, later, key, base) in [
        (2028, 200, 11003, 11098, "health", 10),
        (2029, 300, 11012, 11112, "health", 4),
    ] {
        assert_eq!(shop.items[&id].cost["realMoney"], price);
        assert_eq!(workshop.population[&id], 0);
        s.systems
            .as_mut()
            .unwrap()
            .set(format!("Upgrade-{tier_two}"), 1);
        assert_eq!(s.upgraded_stat(scene, id, key, base), base);
        s.systems
            .as_mut()
            .unwrap()
            .set(format!("Upgrade-{later}"), 1);
        assert_eq!(s.upgraded_stat(scene, id, key, base), base + 1);
        assert!(s.upgraded_model(scene, id).is_none());
        assert_eq!(s.upgraded_stat(scene, id, "population", 0), 0);
    }

    let trooper = &workshop.recipes[&2001];
    assert_eq!(
        s.upgraded_recipe(scene, trooper, u64::MAX).cost["playMoney"],
        175
    );
    s.systems.as_mut().unwrap().set("Upgrade-11005".into(), 1);
    assert_eq!(
        s.upgraded_recipe(scene, trooper, u64::MAX).cost["playMoney"],
        140
    );
}

#[test]
fn factory_vehicles_use_the_same_slot_cost_on_the_base_and_after_academy_upgrades() {
    let scene = scene();
    for (id, cost, upgrade, discounted) in [(2009, 8, 11127, 6), (2011, 13, 11139, 10)] {
        let mut state = State::seed(scene, "vehicle-slots".into()).unwrap();
        let used = state.population(scene).0;
        let base = scene.workshop.as_ref().unwrap().population[&id];
        assert_eq!(base, cost);
        state
            .entities
            .insert("vehicle".into(), serde_json::json!({"type": id}));
        for expected in [cost, discounted] {
            assert_eq!(state.population(scene).0 - used, expected);
            assert_eq!(state.upgraded_stat(scene, id, "population", base), expected);
            let (panel, _) = state.workshop_panel(scene, "vehicle", 0, 0).unwrap();
            assert!(panel.contains(&format!("Занимает {expected} мест")));
            state
                .systems
                .as_mut()
                .unwrap()
                .set(format!("Upgrade-{upgrade}"), 1);
        }
    }
}

#[test]
fn population_discounts_cannot_free_extra_slots_from_zero_cost_units() {
    let mut scene = scene().clone();
    let ids = [2028, 2029, warzone_app_client::online::SKALOV];
    let discount = scene
        .upgrades
        .as_mut()
        .unwrap()
        .items
        .get_mut(&11102)
        .unwrap()
        .modifiers
        .iter_mut()
        .find(|m| m.values.contains_key("population"))
        .unwrap();
    discount.ids.extend(ids);

    let mut state = State::seed(&scene, "army-slots".into()).unwrap();
    state
        .systems
        .as_mut()
        .unwrap()
        .set("Upgrade-11102".into(), 1);
    assert_eq!(state.upgraded_stat(&scene, 2001, "population", 3), 2);
    let population = state.population(&scene);
    for id in ids {
        assert_eq!(scene.workshop.as_ref().unwrap().population[&id], 0);
        let uid = format!("zero-slot-{id}");
        state
            .entities
            .insert(uid.clone(), serde_json::json!({"type": id}));
        let (panel, _) = state.workshop_panel(&scene, &uid, 0, 0).unwrap();
        assert!(panel.contains("Занимает 0 мест"));
        assert_eq!(state.population(&scene), population);
    }
}

#[test]
fn raid_metal_objective_counts_only_credited_metal_and_checks_the_threshold() {
    let scene = scene();
    let mut s = State::seed(scene, "raid-metal".into()).unwrap();
    let config = scene.progression.as_ref().unwrap();
    let quest = config.quests.iter().find(|q| q.id == 84).unwrap();
    let index = quest
        .exercises
        .iter()
        .position(|e| e.kind == "collect_pvp_iron")
        .unwrap();
    let systems = s.systems.as_mut().unwrap();
    for parent in &quest.parents {
        systems.set(format!("QST-{parent}"), 1);
    }
    assert!(systems.parent_ready(quest));
    systems.pvp_resource(config, "playMoney", 300).unwrap();
    systems.pvp_resource(config, "fuel", 200).unwrap();
    systems.pvp_resource(config, "iron", 7).unwrap();
    assert_eq!(s.exercise_progress(scene, quest, index), (7, false));
    s.systems
        .as_mut()
        .unwrap()
        .pvp_resource(config, "iron", 93)
        .unwrap();
    assert_eq!(s.exercise_progress(scene, quest, index), (100, true));
}

#[test]
fn older_mercenary_purchases_and_trooper_training_receipts_keep_their_paid_price() {
    use warzone_app_client::{
        production::Command,
        world::{NewPlacement, SE},
    };
    let scene = scene();
    // Reconstruct a pre-versioning journal. The live game always stamps
    // new orders with its compiled catalog, even in a test scene.
    fn legacy_charge(s: &mut State, key: &str, price: i64) {
        let receipt = s.actions.last_mut().unwrap();
        let actual = receipt.gains.insert(key.into(), -price).unwrap();
        receipt.rules = None;
        *s.resources.get_mut(key).unwrap() -= price + actual;
        s.sync_preferences();
    }
    let mut s = State::seed(scene, "legacy-unit-costs".into()).unwrap();
    s.resources.extend([
        ("level".into(), 35),
        ("realMoney".into(), 1000),
        ("playMoney".into(), 100_000),
        ("fuel".into(), 1000),
        ("iron".into(), 1000),
    ]);
    s.sync_preferences();
    let wall = 1_800_000_000;
    let mut word = 83u32;
    let mut entropy = || {
        word = word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(word)
    };
    let [x, y] = (30..63)
        .flat_map(|x| (30..63).map(move |y| [x, y]))
        .find(|&[x, y]| s.placement_type(scene, 2028, "", x, y, SE).is_ok())
        .unwrap();
    let before = s.resources["realMoney"];
    let (mut s, _) = s
        .buy_shop_entity(
            scene,
            NewPlacement::new(2028, [x, y], SE),
            wall,
            &mut entropy,
        )
        .unwrap();
    legacy_charge(&mut s, "realMoney", 500);
    assert_eq!(s.resources["realMoney"], before - 500);
    s.validate(scene).unwrap();
    let [x, y] = (30..63)
        .flat_map(|x| (30..63).map(move |y| [x, y]))
        .find(|&[x, y]| s.placement_type(scene, 1005, "", x, y, SE).is_ok())
        .unwrap();
    let (mut s, _) = s
        .buy_building(
            scene,
            NewPlacement::new(1005, [x, y], SE),
            wall,
            &mut entropy,
        )
        .unwrap();
    let uid = s.selected.clone().unwrap();
    let wall = wall + s.entities[&uid]["buildTotalTime"].as_i64().unwrap_or(0) + 1;
    if s.construction_pending(scene, &uid) {
        s = s
            .finish_construction(scene, &uid, wall, &mut entropy)
            .unwrap()
            .0;
    }
    let command = Command::Start {
        uid: uid.clone(),
        recipe: 2001,
    };
    let (mut s, _) = s
        .workshop_apply(scene, &command, wall, &mut entropy)
        .unwrap();
    legacy_charge(&mut s, "playMoney", 150);
    let quote = s.process_cancel_quote(scene, &uid, wall + 1).unwrap();
    assert_eq!(quote.refund["playMoney"], 75);
    let (s, _) = s.cancel_process(scene, &quote.command, wall + 1).unwrap();
    s.validate(scene).unwrap();
}

#[test]
fn historical_plot_prices_and_topups_survive_exchange_changes() {
    use warzone_app_client::expansions::Payment;

    let scene = scene();
    let mut state = State::seed(scene, "plot-prices".into()).unwrap();
    let id = state.available_expansions(scene)[0];
    let mut changed = scene.clone();
    *changed
        .expansions
        .as_mut()
        .unwrap()
        .prices
        .get_mut(&id)
        .unwrap() += 10;
    let rate = changed
        .pricing
        .as_mut()
        .unwrap()
        .resources
        .get_mut("playMoney")
        .unwrap();
    rate.quantity *= 3;
    rate.price_real *= 2;
    for payment in [Payment::Cash, Payment::Coins, Payment::MissingCoins] {
        let coins = if payment == Payment::MissingCoins {
            5
        } else {
            1_000_000
        };
        state.resources.insert("playMoney".into(), coins);
        state.resources.insert("realMoney".into(), 100_000);
        assert_ne!(
            state.expansion_quote(scene, id).unwrap(),
            state.expansion_quote(&changed, id).unwrap()
        );
        let (purchased, _) = state
            .buy_expansion(scene, id, payment, 1_800_000_000)
            .unwrap();
        let mut loaded: State =
            serde_json::from_slice(&serde_json::to_vec(&purchased).unwrap()).unwrap();
        assert!(loaded.actions.last().unwrap().rules.is_some());
        loaded.validate_expansions(&changed).unwrap();
        loaded.actions.last_mut().unwrap().rules = Some("unknown".into());
        assert!(loaded.validate_expansions(&changed).is_err());
        loaded.actions.last_mut().unwrap().rules = None;
        loaded.validate_expansions(&changed).unwrap();
        // A one-coin change can leave the rounded shortfall unchanged.
        // Alter the quoted amount in the currency actually calculated.
        let currency = if payment == Payment::Coins {
            "playMoney"
        } else {
            "realMoney"
        };
        *loaded
            .actions
            .last_mut()
            .unwrap()
            .gains
            .get_mut(currency)
            .unwrap() -= 1;
        assert!(loaded.validate_expansions(&changed).is_err(), "{payment:?}");
    }
}
