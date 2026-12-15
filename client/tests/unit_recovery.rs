use std::{path::Path, sync::OnceLock};
use warzone_app_client::{
    Camera, Scene,
    interface::{Action, View},
    online::{BaseVisit, Operation, Timer},
    production::{Command, ProductionSource, State},
    unit_recovery::WINDOW,
    world::{LayoutEdit, SE, SW},
};

const WALL: i64 = 1_800_000_000;

fn profile() -> (&'static Scene, State) {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    let scene = SCENE.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    });
    let mut state = State::seed(scene, "recovery-test".into()).unwrap();
    state.resources.extend([
        ("level".into(), 30),
        ("exp".into(), 100_000),
        ("playMoney".into(), 2_000_000),
        ("fuel".into(), 100_000),
        ("iron".into(), 100_000),
        ("realMoney".into(), 1000),
    ]);
    state.sync_preferences();
    (scene, state)
}

fn words() -> impl FnMut() -> Result<u32, String> {
    let mut seed = 27u32;
    move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(seed)
    }
}

fn compare_recovery_paths(
    operation: &Operation,
    state: &State,
    scene: &Scene,
    wall: i64,
) -> Result<Option<(State, String)>, String> {
    let local = operation.apply(state, scene, wall * 1000, || Ok(0));
    let online = operation.apply_server_observed(state, scene, wall * 1000, || Ok(0), |_| {});
    match (&local, &online) {
        (Ok(Some((local, text))), Ok(Some((online, online_text)))) => {
            assert_eq!(text, online_text);
            assert_eq!(
                serde_json::to_value(local).unwrap(),
                serde_json::to_value(online).unwrap()
            );
            online.validate(scene).unwrap();
        }
        (Ok(None), Ok(None)) => (),
        (Err(local), Err(online)) => assert_eq!(local, online),
        _ => panic!("Recovery outcome differs for {operation:?}"),
    }
    online
}

fn assert_working_on_visit(scene: &Scene, state: &State, facility: &str, wall: i64) {
    let base = BaseVisit::snapshot(scene, state, "Defender".into(), wall).unwrap();
    let facility = &state.entities[facility];
    let index = base
        .objects
        .iter()
        .position(|object| {
            facility["type"].as_u64() == Some(u64::from(object.type_id))
                && facility["x"].as_f64() == Some(object.x + 16.)
                && facility["y"].as_f64() == Some(object.y + 16.)
        })
        .unwrap();
    assert_eq!(
        base.objects[index].working,
        Some(warzone_app_client::world::WorkAnimation::Normal)
    );
    let view = base.render_scene(scene).unwrap();
    assert!(view.entities[index].tracks.iter().any(|track| {
        track.fps > 0.
            && track
                .frame(0.)
                .map(|s| (s.src, s.rect))
                .ne(track.frame(1.1 / track.fps).map(|s| (s.src, s.rect)))
    }));
}

#[test]
fn casualties_expire_or_finish_paid_training_and_preserve_their_identity() {
    let (scene, before) = profile();
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| before.placement_type(scene, 1005, "", x, y, SE).is_ok())
        .unwrap();
    let mut random = words();
    let (mut building, _) = before
        .buy_building(scene, 1005, x, y, SE, WALL, &mut random)
        .unwrap();
    let camp = building.selected.clone().unwrap();
    let fallen: Vec<_> = building
        .mission_roster(scene)
        .into_iter()
        .filter(|u| u.type_id == 2001)
        .take(2)
        .map(|u| u.uid)
        .collect();
    let try_start = |state: &State, index: usize, at: i64| {
        compare_recovery_paths(
            &Operation::RecoverUnit(fallen[index].clone()),
            state,
            scene,
            at,
        )
    };
    let opened = building
        .clock(scene.economy.as_ref().unwrap(), WALL)
        .unwrap();
    let population = building.population(scene);
    assert!(
        building
            .record_pvp_unit_losses(
                scene,
                fallen.iter().map(|s| (s.as_str(), 2001)),
                opened,
                WALL,
            )
            .unwrap()
    );
    assert!(try_start(&building, 0, WALL).is_err());
    let wall = WALL + building.entities[&camp]["buildTotalTime"].as_i64().unwrap() + 1;
    let (mut state, _) = building
        .finish_construction(scene, &camp, wall, &mut random)
        .unwrap();
    let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    assert_eq!(state.population(scene), population);
    assert!(
        state
            .mission_roster(scene)
            .iter()
            .all(|u| !fallen.contains(&u.uid))
    );
    assert!(
        BaseVisit::snapshot(scene, &state, "Defender".into(), wall)
            .unwrap()
            .objects
            .iter()
            .any(|e| e.type_id == 2001 && e.fallen)
    );
    assert!(
        !BaseVisit::snapshot(scene, &state, "Defender".into(), wall + WINDOW)
            .unwrap()
            .objects
            .iter()
            .any(|e| e.fallen)
    );

    let ordinary = Operation::Workshop(Command::Start {
        uid: camp.clone(),
        recipe: 2001,
    });
    let busy = ordinary
        .apply(&state, scene, wall * 1000, &mut random)
        .unwrap()
        .unwrap()
        .0;
    assert!(try_start(&busy, 0, wall).is_err());
    let ready_at = wall + scene.workshop.as_ref().unwrap().recipes[&2001].seconds + 1;
    let settle_ready = Operation::Settle(Timer::UnitRecoveries);
    assert!(
        settle_ready
            .apply(&busy, scene, ready_at * 1000, &mut random)
            .unwrap()
            .is_none()
    );
    let tapped = Operation::RecoverFromTraining(fallen[1].clone());
    assert!(
        tapped
            .apply(&busy, scene, (ready_at - 1) * 1000, &mut random)
            .is_err()
    );
    let restored = compare_recovery_paths(&tapped, &busy, scene, ready_at)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(restored.entities[&camp]["productionType"], 0);
    assert_eq!(restored.entities[&fallen[0]]["isDeleted"], true);
    assert_eq!(restored.entities[&fallen[1]]["isDeleted"], false);
    assert!(
        tapped
            .apply(&restored, scene, ready_at * 1000, &mut random)
            .is_err()
    );
    assert!(
        Operation::RecoverFromTraining(fallen[0].clone())
            .apply(&restored, scene, ready_at * 1000, &mut random)
            .is_err()
    );
    assert_eq!(restored.resources, busy.resources);
    assert!(
        settle_ready
            .apply(&restored, scene, ready_at * 1000, &mut random)
            .unwrap()
            .is_none()
    );
    restored.validate(scene).unwrap();
    let rotate = state.begin_layout(scene, &fallen[0], true).unwrap();
    state = state.apply_layout(scene, &rotate, wall).unwrap().0;
    let mut moved = state.begin_layout(scene, &fallen[0], false).unwrap();
    [moved.x, moved.y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| {
            [x, y] != [moved.x, moved.y]
                && state
                    .placement_type(scene, 2001, &fallen[0], x, y, moved.direction)
                    .is_ok()
        })
        .unwrap();
    state = state.apply_layout(scene, &moved, wall).unwrap().0;
    assert_eq!(state.entities[&fallen[0]]["recoveryUntil"], opened + WINDOW);
    assert_eq!(state.entities[&fallen[0]]["x"], moved.x + 16);
    assert!(try_start(&state, 0, wall + WINDOW).is_err());
    let (paid, _) = try_start(&state, 0, wall + 1).unwrap().unwrap();
    assert_eq!(paid.recovery_facility(&fallen[0]), Some(camp.as_str()));
    assert_eq!(paid.facility_recovery(&camp), Some(fallen[0].as_str()));
    assert_working_on_visit(scene, &paid, &camp, wall + 1);
    assert!(
        ordinary
            .apply(&paid, scene, (wall + 1) * 1000, &mut random)
            .is_err()
    );
    assert!(paid.sale_quote(scene, &camp).is_err());
    assert_eq!(paid.population(scene), population);
    let recipe = &scene.workshop.as_ref().unwrap().recipes[&2001];
    assert_eq!(
        paid.resources["playMoney"],
        state.resources["playMoney"] - 123
    );
    assert!(try_start(&paid, 1, wall + 2).is_err());
    let paid: State = serde_json::from_slice(&serde_json::to_vec(&paid).unwrap()).unwrap();
    paid.validate(scene).unwrap();
    let (compensated, count) = paid
        .compensate_unit_recoveries(scene, wall + 1)
        .unwrap()
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(compensated.resources, paid.resources);
    assert_eq!(compensated.population(scene), population);
    assert_eq!(compensated.facility_recovery(&camp), None);
    for uid in &fallen {
        assert!(
            compensated
                .mission_roster(scene)
                .iter()
                .any(|u| &u.uid == uid)
        );
        assert!(compensated.recovery_facility(uid).is_none());
        assert!(compensated.entities[uid].get("recoveryUntil").is_none());
    }
    assert!(
        compensated
            .compensate_unit_recoveries(scene, wall + 1)
            .unwrap()
            .is_none()
    );
    assert_working_on_visit(scene, &paid, &camp, wall + recipe.seconds + 2);
    for (index, uid) in fallen[..2].iter().enumerate() {
        let discarded = Operation::DiscardWound(uid.clone())
            .apply(&paid, scene, (wall + 1) * 1000, || Ok(0))
            .unwrap()
            .unwrap()
            .0;
        assert!(discarded.entities[uid].get("recoveryUntil").is_none());
        assert_eq!(discarded.population(scene).0, population.0 - 3);
        assert_eq!(discarded.resources, paid.resources);
        if index == 0 {
            assert!(discarded.facility_recovery(&camp).is_none());
            assert!(discarded.workshop_command(scene, &camp, 0).is_some());
        }
    }
    let settle = Operation::Settle(Timer::UnitRecoveries);
    let mut legacy = serde_json::to_value(&paid).unwrap();
    legacy["entities"][&camp]
        .as_object_mut()
        .unwrap()
        .remove("recoveringUnit");
    legacy["entities"][&fallen[0]]
        .as_object_mut()
        .unwrap()
        .remove("recoveryFacility");
    let receipt = legacy["actions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|a| a["kind"] == warzone_app_client::unit_recovery::START)
        .unwrap();
    receipt["kind"] = "unit_recovery_start".into();
    receipt["gains"]["playMoney"] = (-recipe.cost["playMoney"]).into();
    let legacy: State = serde_json::from_value(legacy).unwrap();
    legacy.validate(scene).unwrap();
    let migrated = compare_recovery_paths(&settle, &legacy, scene, wall + 2)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(migrated.recovery_facility(&fallen[0]), Some(camp.as_str()));
    assert_eq!(
        migrated.entities[&fallen[0]]["recoveryReady"],
        paid.entities[&fallen[0]]["recoveryReady"]
    );
    assert_eq!(migrated.resources, paid.resources);
    assert!(
        settle
            .apply(&paid, scene, (wall + recipe.seconds) * 1000, || Ok(0))
            .unwrap()
            .is_none()
    );
    let (mut recovered, _) =
        compare_recovery_paths(&settle, &paid, scene, wall + 1 + recipe.seconds)
            .unwrap()
            .unwrap();
    assert!(recovered.facility_recovery(&camp).is_none());
    assert!(recovered.recovery_facility(&fallen[0]).is_none());
    assert!(
        Operation::DiscardWound(fallen[0].clone())
            .apply(
                &recovered,
                scene,
                (wall + 1 + recipe.seconds) * 1000,
                || Ok(0)
            )
            .is_err()
    );
    assert!(
        recovered
            .mission_roster(scene)
            .iter()
            .any(|u| u.uid == fallen[0])
    );
    assert!(
        !recovered
            .record_pvp_unit_losses(
                scene,
                [(fallen[0].as_str(), 2001)],
                now,
                wall + 2 + recipe.seconds
            )
            .unwrap()
    );
    let second_raid = now + recipe.seconds + 2;
    assert!(
        recovered
            .record_pvp_unit_losses(
                scene,
                [(fallen[0].as_str(), 2001)],
                second_raid,
                wall + 2 + recipe.seconds
            )
            .unwrap()
    );
    recovered.validate(scene).unwrap();

    recovered.resources.insert("playMoney".into(), 0);
    recovered.sync_preferences();
    let quote = recovered
        .unit_recovery_shortfall(scene, &fallen[0], second_raid)
        .unwrap();
    assert_eq!(quote.resources["playMoney"], 123);
    let second_wall = wall + recipe.seconds + 2;
    let start = |cap| {
        compare_recovery_paths(
            &Operation::RecoverUnitWithShortfall(fallen[0].clone(), cap),
            &recovered,
            scene,
            second_wall,
        )
    };
    assert!(start(quote.cash - 1).is_err());
    let (training, _) = start(quote.cash).unwrap().unwrap();
    assert_eq!(
        training.resources["realMoney"],
        recovered.resources["realMoney"] - quote.cash
    );
    assert_eq!(training.resources["playMoney"], 0);
    let rotate = training.begin_layout(scene, &fallen[0], true).unwrap();
    let (training, _) = training.apply_layout(scene, &rotate, second_wall).unwrap();
    let cash = training
        .production_speedup_quote(scene, &camp, second_wall)
        .unwrap()
        .cash;
    assert!(
        Operation::Speedup(fallen[0].clone())
            .apply(&training, scene, second_wall * 1000, || Ok(0))
            .is_err()
    );
    let (mut done, _) = Operation::Speedup(camp.clone())
        .apply(&training, scene, second_wall * 1000, || Ok(0))
        .unwrap()
        .unwrap();
    assert_eq!(done.entities[&fallen[0]]["direction"], rotate.direction);
    assert_eq!(
        done.resources["realMoney"],
        training.resources["realMoney"] - cash
    );
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| done.placement_type(scene, 1019, "", x, y, SE).is_ok())
        .unwrap();
    done.resources.insert("playMoney".into(), 2_000_000);
    done.inventory.insert("4801".into(), 1);
    done.sync_preferences();
    let (academy, _) = done
        .buy_building(scene, 1019, x, y, SE, second_wall, &mut random)
        .unwrap();
    let uid = academy.selected.clone().unwrap();
    let upgraded_at = second_wall + academy.entities[&uid]["buildTotalTime"].as_i64().unwrap() + 1;
    let (academy, _) = academy
        .finish_construction(scene, &uid, upgraded_at, &mut random)
        .unwrap();
    let base_health = academy.upgraded_player_definitions(scene)[&2001].health;
    let (done, _) = academy
        .buy_upgrade(scene, &uid, 11000, upgraded_at)
        .unwrap();
    assert_eq!(
        done.upgraded_player_definitions(scene)[&2001].health,
        base_health + 1
    );
    assert!(
        done.mission_roster(scene)
            .iter()
            .any(|u| u.uid == fallen[0])
    );
    done.validate(scene).unwrap();
    let (expired, _) = settle
        .apply(
            &done,
            scene,
            (WALL + WINDOW).max(upgraded_at) * 1000,
            || Ok(0),
        )
        .unwrap()
        .unwrap();
    assert_eq!(expired.population(scene).0, population.0 - 3);
    assert!(expired.entities[&fallen[1]].get("recoveryUntil").is_none());
}

#[test]
fn only_solo_shop_exposes_the_three_purchasable_rare_units() {
    let (scene, mut state) = profile();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 900,
        height: 650,
    };
    let mut random = words();
    for (id, cost) in [(2112, 100), (2113, 200), (2100, 250)] {
        assert_eq!(
            scene.shop.as_ref().unwrap().items[&id].cost["realMoney"],
            cost
        );
        let before = state.resources["realMoney"];
        let [x, y] = (30..60)
            .rev()
            .flat_map(|x| (30..60).rev().map(move |y| [x, y]))
            .find(|&[x, y]| state.placement_type(scene, id, "", x, y, SW).is_ok())
            .unwrap();
        let placement = LayoutEdit {
            uid: String::new(),
            x,
            y,
            direction: SW,
            rotation_only: false,
        };
        let (next, _) = Operation::BuyDecoration(id, placement)
            .apply(&state, scene, WALL * 1000, &mut random)
            .unwrap()
            .unwrap();
        assert_eq!(next.resources["realMoney"], before - cost);
        let uid = next.selected.as_ref().unwrap();
        let entry = &next.entities[uid];
        assert_eq!(entry["x"], x + 16);
        assert_eq!(entry["y"], y + 16);
        assert_eq!(entry["direction"], SW);
        assert!(
            next.mission_roster(scene)
                .iter()
                .any(|u| u.type_id == id && &u.uid == uid)
        );
        state = next;
    }
    for online in [false, true] {
        let mut saw_cards = Vec::new();
        for scroll in [0., 350., 700., 1050., 1400.] {
            let mut view = View::default();
            assert!(warzone_app_client::interface_shop::build(
                &mut view, scene, &state, &camera, 6, scroll, online
            ));
            saw_cards.extend(view.hits.iter().filter_map(|h| match h.action {
                Action::ShopBuy(id) if [2112, 2113, 2100].contains(&id) => Some(id),
                _ => None,
            }));
        }
        saw_cards.sort_unstable();
        saw_cards.dedup();
        assert_eq!(
            saw_cards,
            if online {
                vec![]
            } else {
                vec![2100, 2112, 2113]
            }
        );
    }
}

#[test]
fn rare_recovery_prices_use_started_level_and_keep_old_banknote_receipts() {
    let (scene, base) = profile();
    let mut random = words();
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| base.placement_type(scene, 1005, "", x, y, SE).is_ok())
        .unwrap();
    let (building, _) = base
        .buy_building(scene, 1005, x, y, SE, WALL, &mut random)
        .unwrap();
    let camp = building.selected.as_ref().unwrap();
    let wall = WALL + building.entities[camp]["buildTotalTime"].as_i64().unwrap() + 1;
    let (base, _) = building
        .finish_construction(scene, camp, wall, &mut random)
        .unwrap();
    let now = base.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    for (id, rate, hours) in [
        (2100, 1500, 4),
        (2113, 1000, 2),
        (2029, 1000, 2),
        (2112, 500, 1),
        (2028, 500, 1),
    ] {
        let [x, y] = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&[x, y]| base.placement_type(scene, id, "", x, y, SE).is_ok())
            .unwrap();
        let (mut wounded, _) = base
            .buy_shop_entity(scene, id, x, y, SE, wall, &mut random)
            .unwrap();
        let uid = wounded.selected.clone().unwrap();
        assert!(
            wounded
                .record_pvp_unit_losses(scene, [(&*uid, id)], now, wall)
                .unwrap()
        );
        for (level, multiplier) in [
            (1, 3),
            (9, 3),
            (10, 3),
            (11, 4),
            (20, 4),
            (21, 5),
            (30, 5),
            (31, 6),
            (40, 6),
        ] {
            wounded.resources.insert("level".into(), level);
            wounded.sync_preferences();
            let quote = wounded.unit_recovery_quote(scene, &uid, now).unwrap();
            assert_eq!(quote.cost, [("playMoney".into(), multiplier * rate)].into());
            assert_eq!(quote.seconds, hours * 3600);
            assert!(quote.items.is_empty());
        }
        let (mut paid, _) =
            compare_recovery_paths(&Operation::RecoverUnit(uid.clone()), &wounded, scene, wall)
                .unwrap()
                .unwrap();
        assert_eq!(
            paid.resources["playMoney"],
            wounded.resources["playMoney"] - 6 * rate
        );
        assert_eq!(paid.resources["realMoney"], wounded.resources["realMoney"]);
        assert_eq!(paid.entities[&uid]["recoveryReady"], now + hours * 3600);
        paid.resources.insert("level".into(), 9);
        paid.sync_preferences();
        paid.validate(scene).unwrap();
        let mut forged = paid.clone();
        forged
            .actions
            .last_mut()
            .unwrap()
            .gains
            .insert("playMoney".into(), -rate);
        assert!(forged.validate(scene).is_err());
        // The v2 rare-unit fallback used a camp timer and ten banknotes.
        let receipt = paid.actions.last_mut().unwrap();
        receipt.kind = "unit_recovery_start_v2".into();
        receipt.entropy.clear();
        receipt.gains = [("realMoney".into(), -10)].into();
        let fallback = if scene.combat.as_ref().unwrap().defs[&id].ability == 10 {
            2005
        } else {
            2001
        };
        paid.entities.get_mut(&uid).unwrap()["recoveryReady"] =
            (now + scene.workshop.as_ref().unwrap().recipes[&fallback].seconds).into();
        paid.validate(scene).unwrap();
    }
}

#[test]
fn factory_costs_and_timers_are_halved_with_or_without_academy_upgrades() {
    let (scene, mut state) = profile();
    let catalog = &scene.workshop.as_ref().unwrap().recipes;
    for upgrade in [11026, 11035, 11126, 11138, 11044, 11130] {
        state
            .systems
            .as_mut()
            .unwrap()
            .set(format!("Upgrade-{upgrade}"), 1);
    }
    for (id, seconds, prices, improved_seconds, improved_prices) in [
        (2009, 1800, [600, 400, 25], 1620, [480, 320, 20]),
        (2007, 3600, [800, 750, 50], 3000, [800, 750, 50]),
        (2011, 9000, [1200, 750, 75], 7200, [960, 600, 60]),
        (2015, 14400, [1600, 1000, 100], 12600, [1280, 800, 80]),
    ] {
        let expected = |amounts| {
            ["playMoney", "fuel", "iron"]
                .map(str::to_string)
                .into_iter()
                .zip(amounts)
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        assert_eq!(catalog[&id].seconds, seconds);
        assert_eq!(catalog[&id].cost, expected(prices));
        let upgraded = state.upgraded_recipe(scene, &catalog[&id], u64::MAX);
        assert_eq!(upgraded.seconds, improved_seconds);
        assert_eq!(upgraded.cost, expected(improved_prices));
    }
}

#[test]
fn damaged_vehicle_uses_factory_slot_and_ordinary_paid_speedup() {
    let (scene, mut state) = profile();
    state
        .systems
        .as_mut()
        .unwrap()
        .set("Research-10003".into(), 1);
    let mut random = words();
    let mut wall = WALL;
    for id in [1003, 1005, 1006] {
        let [x, y] = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&[x, y]| state.placement_type(scene, id, "", x, y, SE).is_ok())
            .unwrap();
        state = state
            .buy_building(scene, id, x, y, SE, wall, &mut random)
            .unwrap()
            .0;
        let uid = state.selected.clone().unwrap();
        wall += state.entities[&uid]["buildTotalTime"].as_i64().unwrap() + 1;
        state = state
            .finish_construction(scene, &uid, wall, &mut random)
            .unwrap()
            .0;
    }
    let factory = state.selected.clone().unwrap();
    let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    let train = Command::Start {
        uid: factory.clone(),
        recipe: 2007,
    };
    let before = state.resources.clone();
    let mut legacy = scene.clone();
    let old = legacy
        .workshop
        .as_mut()
        .unwrap()
        .recipes
        .get_mut(&2007)
        .unwrap();
    old.seconds = 7200;
    old.cost = [
        ("playMoney".into(), 1600),
        ("fuel".into(), 1500),
        ("iron".into(), 100),
    ]
    .into();
    let (running, _) = state
        .workshop_apply(&legacy, &train, wall, &mut random)
        .unwrap();
    running.validate(scene).unwrap();
    let later = wall + 4000;
    let q = running
        .production_speedup_quote(scene, &factory, later)
        .unwrap();
    assert_eq!(q.remaining, 3200);
    let cancel = running
        .process_cancel_quote(scene, &factory, later)
        .unwrap();
    assert_eq!(cancel.refund["playMoney"], 800);
    let (cancelled, _) = running
        .cancel_process(scene, &cancel.command, later)
        .unwrap();
    cancelled.validate(scene).unwrap();
    let (forced, _) = Operation::Speedup(factory.clone())
        .apply(&running, scene, later * 1000, &mut random)
        .unwrap()
        .unwrap();
    forced.validate(scene).unwrap();
    state = Operation::Workshop(train)
        .apply(&state, scene, wall * 1000, &mut random)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(state.resources["playMoney"], before["playMoney"] - 800);
    assert_eq!(state.resources["fuel"], before["fuel"] - 750);
    assert_eq!(state.resources["iron"], before["iron"] - 50);
    assert_eq!(
        state
            .production_speedup_quote(scene, &factory, wall)
            .unwrap()
            .remaining,
        3600
    );
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(scene, 2007, "", x, y, SE).is_ok())
        .unwrap();
    wall += scene.workshop.as_ref().unwrap().recipes[&2007].seconds + 1;
    let source = ProductionSource {
        uid: factory.clone(),
        started: now,
    };
    state = state
        .place_trained_unit(scene, &source, 2007, x, y, SE, wall, &mut random)
        .unwrap()
        .0;
    let unit = state
        .mission_roster(scene)
        .into_iter()
        .find(|u| u.type_id == 2007)
        .unwrap()
        .uid;
    assert!(
        state
            .record_pvp_unit_losses(scene, [(&*unit, 2007)], now, wall)
            .unwrap()
    );
    let recovered = Operation::RecoverUnit(unit.clone())
        .apply(&state, scene, wall * 1000, &mut random)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(
        recovered.resources["playMoney"],
        state.resources["playMoney"] - 560
    );
    assert_eq!(recovered.resources["fuel"], state.resources["fuel"] - 525);
    assert_eq!(recovered.resources["iron"], state.resources["iron"] - 35);
    assert_eq!(recovered.recovery_facility(&unit), Some(factory.as_str()));
    assert_working_on_visit(scene, &recovered, &factory, wall);
    let q = recovered
        .production_speedup_quote(scene, &factory, wall)
        .unwrap();
    assert_eq!(q.remaining, 3600);
    assert!(q.cash > 0);
    let mut previous = recovered.clone();
    let receipt = previous.actions.last_mut().unwrap();
    receipt.kind = "unit_recovery_start_v2".into();
    receipt.gains = legacy.workshop.as_ref().unwrap().recipes[&2007]
        .cost
        .iter()
        .map(|(key, price)| (key.clone(), -price))
        .collect();
    previous.entities.get_mut(&unit).unwrap()["recoveryReady"] = (receipt.at + 7200).into();
    previous.validate(scene).unwrap();
    assert_eq!(
        previous
            .production_speedup_quote(scene, &factory, wall + 4000)
            .unwrap()
            .remaining,
        3200
    );
    let done = Operation::Speedup(factory.clone())
        .apply(&recovered, scene, wall * 1000, &mut random)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(
        done.resources["realMoney"],
        recovered.resources["realMoney"] - q.cash
    );
    assert!(done.mission_roster(scene).iter().any(|u| u.uid == unit));
    assert!(done.facility_recovery(&factory).is_none());
}

#[test]
fn infantry_and_vehicles_have_death_art_on_all_base_facings() {
    let (scene, state) = profile();
    for id in [2001, 2005, 2007, 2009, 2011, 2015, 2017, 2100, 2112, 2113] {
        for facing in [
            SE,
            warzone_app_client::world::SW,
            warzone_app_client::world::NE,
            warzone_app_client::world::NW,
        ] {
            let mut e = state.building_preview(scene, id, 45, 45, facing).unwrap();
            warzone_app_client::unit_recovery::wreck_tracks(
                scene,
                &mut e,
                state.upgraded_model(scene, id),
            );
            assert_eq!(e.archived["fallen"], true, "{id}/{facing}");
            assert!(
                e.tracks
                    .iter()
                    .any(|t| t.frames.len() > 1 && t.frames.iter().any(|f| !f.is_empty()))
            );
            let track = e
                .tracks
                .iter()
                .find(|t| t.fps > 0. && t.frames.len() > 1)
                .unwrap();
            let at = (track.frames.len() as f64 - 0.5) / track.fps;
            let (last, first, blend) = warzone_app_client::unit_recovery::loop_frames(track, at);
            assert!(std::ptr::eq(last, track.frames.last().unwrap().as_slice()));
            assert!(std::ptr::eq(first, track.frames[0].as_slice()));
            assert!((blend - 0.5).abs() < 1e-9);
        }
    }
}

#[test]
fn untreated_casualty_reserves_its_tile_for_purchases_and_moves_until_expiry() {
    let (scene, mut state) = profile();
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(scene, 1005, "", x, y, SE).is_ok())
        .unwrap();
    let squad = state
        .mission_roster(scene)
        .into_iter()
        .find(|u| u.type_id == 2001)
        .unwrap();
    let mut edit = state.begin_layout(scene, &squad.uid, false).unwrap();
    edit.x = x + 1;
    edit.y = y;
    state = state.apply_layout(scene, &edit, WALL).unwrap().0;
    let now = state.clock(scene.economy.as_ref().unwrap(), WALL).unwrap();
    state
        .record_pvp_unit_losses(scene, [(squad.uid.as_str(), 2001)], now, WALL)
        .unwrap();
    let purchase = Operation::BuyBuilding(
        1005,
        LayoutEdit {
            uid: String::new(),
            x,
            y,
            direction: SE,
            rotation_only: false,
        },
    );
    let tent = state
        .entities
        .iter()
        .find(|(_, v)| v["type"] == 1003 && v["isDeleted"] != true)
        .unwrap()
        .0;
    let mut moved = state.begin_layout(scene, tent, false).unwrap();
    moved.x = edit.x;
    moved.y = edit.y;
    for op in [purchase, Operation::Layout(moved)] {
        assert_eq!(
            compare_recovery_paths(&op, &state, scene, WALL)
                .err()
                .as_deref(),
            Some("Место занято другим объектом")
        );
    }
    let expired = compare_recovery_paths(
        &Operation::Settle(Timer::UnitRecoveries),
        &state,
        scene,
        WALL + WINDOW,
    )
    .unwrap()
    .unwrap()
    .0;
    expired.placement_type(scene, 1005, "", x, y, SE).unwrap();
}
