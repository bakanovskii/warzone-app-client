use std::{path::Path, sync::OnceLock};
use warzone_app_client::{
    Camera, Scene,
    interface::{Action, View},
    online::{BaseVisit, Operation, Timer},
    production::{Command, ProductionSource, State},
    unit_recovery::{HOSPITAL, WINDOW},
    world::{LayoutEdit, NewPlacement, SE, SW},
};

const WALL: i64 = 1_800_000_000;

fn pack() -> &'static Scene {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    SCENE.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    })
}

fn profile() -> (&'static Scene, State) {
    // Exercise the workshop rules even when CI has built the optional PC pack.
    static LEGACY: OnceLock<Scene> = OnceLock::new();
    let scene = LEGACY.get_or_init(|| {
        let mut scene = pack().clone();
        scene
            .construction
            .as_mut()
            .unwrap()
            .buildings
            .remove(&HOSPITAL);
        scene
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

fn hospital_pack() -> Scene {
    let mut scene = pack().clone();
    // The base pack lacks the optional artwork. Give its test hospital a
    // camp's footprint and price so the same test can buy a real building.
    if !warzone_app_client::unit_recovery::hospital_enabled(&scene) {
        let buildings = &mut scene.construction.as_mut().unwrap().buildings;
        let mut hospital = buildings[&1005].clone();
        hospital.id = HOSPITAL;
        buildings.insert(HOSPITAL, hospital);
        let catalog = &mut scene.world.as_mut().unwrap().catalog;
        catalog.insert(HOSPITAL, catalog[&1005].clone());
        let repairs = &mut scene.lifecycle.as_mut().unwrap().repairs;
        repairs.insert(HOSPITAL, repairs[&1005].clone());
    }
    scene
}

fn build_hospital(
    scene: &Scene,
    state: &State,
    patient: &str,
    wall: i64,
    mut random: impl FnMut() -> Result<u32, String>,
) -> (State, i64) {
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(scene, HOSPITAL, "", x, y, SE).is_ok())
        .unwrap();
    let (state, _) = state
        .buy_building(
            scene,
            NewPlacement::new(HOSPITAL, [x, y], SE),
            wall,
            &mut random,
        )
        .unwrap();
    let uid = state.selected.as_deref().unwrap();
    assert!(compare_recovery_paths(&Operation::Demolish(uid.into()), &state, scene, wall).is_err());
    if state.entities[uid]["state"] == 3 {
        return (state, wall);
    }
    assert!(state.hospital_uid().is_none());
    for operation in [
        Operation::RecoverUnit(patient.into()),
        Operation::RecoverUnitWithShortfall(patient.into(), i64::MAX),
        Operation::RecoverFromTraining(patient.into()),
    ] {
        assert!(compare_recovery_paths(&operation, &state, scene, wall).is_err());
    }
    assert!(state.process_cancel_quote(scene, uid, wall).is_err());
    let cancel = Operation::CancelProcess(warzone_app_client::production_cancel::Command {
        uid: uid.to_owned(),
        recipe: HOSPITAL,
        started: state.entities[uid]["buildStartTime"].as_i64().unwrap(),
        sequence: state.revision,
    });
    assert!(compare_recovery_paths(&cancel, &state, scene, wall).is_err());
    let wall = wall + state.entities[uid]["buildTotalTime"].as_i64().unwrap() + 1;
    (
        state
            .finish_construction(scene, uid, wall, random)
            .unwrap()
            .0,
        wall,
    )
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
        .buy_building(
            scene,
            NewPlacement::new(1005, [x, y], SE),
            WALL,
            &mut random,
        )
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
    assert_no_instant_replacement(&busy, &fallen[1], &camp, ready_at, &mut random);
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
    // A prior substitution must still load after the hospital pack is installed.
    restored.validate(&hospital_pack()).unwrap();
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
    let casualty = paid
        .actions
        .iter()
        .position(|a| a.uid == fallen[0] && a.kind == "pvp_defence_casualty")
        .unwrap();
    for index in [casualty, paid.actions.len() - 1] {
        assert!(paid.actions[index].rules.is_some());
        let mut unknown = paid.clone();
        unknown.actions[index].rules = Some("unknown".into());
        assert!(unknown.validate(scene).is_err());
    }
    // Both the debit and the deadline survive a training rebalance.
    let mut repriced = scene.clone();
    let new_recipe = repriced
        .workshop
        .as_mut()
        .unwrap()
        .recipes
        .get_mut(&2001)
        .unwrap();
    new_recipe.seconds *= 2;
    new_recipe.cost.insert("playMoney".into(), 510);
    paid.validate(&repriced).unwrap();
    let done = compare_recovery_paths(&settle_ready, &paid, &repriced, wall + 1 + recipe.seconds)
        .unwrap()
        .unwrap()
        .0;
    assert!(done.facility_recovery(&camp).is_none());
    // A pre-upgrade treatment neither requires a new hospital nor blocks
    // production, and its original deadline still releases the linked unit.
    let upgraded = hospital_pack();
    paid.validate(&upgraded).unwrap();
    assert!(paid.hospital_uid().is_none());
    assert_eq!(paid.recovery_slots(&upgraded, false), (1, 1));
    let concurrent = compare_recovery_paths(&ordinary, &paid, &upgraded, wall + 1)
        .unwrap()
        .unwrap()
        .0;
    let settled = compare_recovery_paths(
        &settle_ready,
        &concurrent,
        &upgraded,
        wall + 1 + recipe.seconds,
    )
    .unwrap()
    .unwrap()
    .0;
    let mut compacted = settled.clone();
    compacted.fold_profile(&upgraded, 0).unwrap();
    assert!(
        !compacted
            .record_pvp_unit_losses(
                &upgraded,
                [(fallen[0].as_str(), 2001)],
                opened,
                wall + 2 + recipe.seconds
            )
            .unwrap()
    );
    assert_eq!(compacted.entities[&fallen[0]]["isDeleted"], false);
    assert_eq!(settled.entities[&camp]["productionType"], 2001);
    assert!(settled.facility_recovery(&camp).is_none());
    assert!(
        compare_recovery_paths(
            &Operation::RecoverUnit(fallen[1].clone()),
            &settled,
            &upgraded,
            wall + 1 + recipe.seconds
        )
        .is_err()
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
        // Historic hospital grants cleared the wound like a discard, but
        // returned the original unit without a debit or a production award.
        let mut historic = discarded;
        historic.actions.last_mut().unwrap().kind =
            serde_json::from_value("unit_recovery_compensation".into()).unwrap();
        historic.entities.get_mut(uid).unwrap()["isDeleted"] = false.into();
        historic.validate(scene).unwrap();
        historic.fold_profile(scene, 0).unwrap();
        assert_eq!(historic.population(scene), population);
        assert_eq!(historic.resources, paid.resources);
        assert!(
            historic
                .mission_roster(scene)
                .iter()
                .any(|unit| &unit.uid == uid)
        );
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
    receipt.as_object_mut().unwrap().remove("orderRules");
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
        .buy_building(
            scene,
            NewPlacement::new(1019, [x, y], SE),
            second_wall,
            &mut random,
        )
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
    assert!(done.actions.last().unwrap().rules.is_some());
    // Both the instant purchase and a timed upgrade retain their original
    // material count and duration if a later pack changes the Academy price.
    let study = repriced
        .upgrades
        .as_mut()
        .unwrap()
        .items
        .get_mut(&11000)
        .unwrap();
    let duration = study.seconds;
    study.seconds *= 2;
    study.items.insert(4801, 2);
    done.validate(&repriced).unwrap();
    let start = academy.upgrade_command(&uid, 11000).unwrap();
    let (active, _) = academy.upgrade_apply(scene, &start, upgraded_at).unwrap();
    let collect = active.upgrade_command(&uid, 11000).unwrap();
    let (finished, _) = active
        .upgrade_apply(&repriced, &collect, upgraded_at + duration + 1)
        .unwrap();
    assert!(finished.upgrade_ready(11000));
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
        .buy_building(
            scene,
            NewPlacement::new(1005, [x, y], SE),
            WALL,
            &mut random,
        )
        .unwrap();
    let camp = building.selected.as_ref().unwrap();
    let wall = WALL + building.entities[camp]["buildTotalTime"].as_i64().unwrap() + 1;
    let (base, _) = building
        .finish_construction(scene, camp, wall, &mut random)
        .unwrap();
    let now = base.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    for (id, rate, hours) in [
        (2100, 750, 4),
        (2113, 500, 2),
        (2029, 1000, 2),
        (2112, 250, 1),
        (2028, 500, 1),
    ] {
        let [x, y] = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&[x, y]| base.placement_type(scene, id, "", x, y, SE).is_ok())
            .unwrap();
        let (mut wounded, _) = base
            .buy_shop_entity(scene, NewPlacement::new(id, [x, y], SE), wall, &mut random)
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
        let mut previous = paid.clone();
        let receipt = previous.actions.last_mut().unwrap();
        receipt.rules = None;
        if matches!(id, 2100 | 2112 | 2113) {
            assert_eq!(receipt.entropy, [40, 2]);
            receipt.entropy.truncate(1);
            receipt.gains.insert("playMoney".into(), -12 * rate);
            previous.validate(scene).unwrap();
        } else {
            assert_eq!(receipt.entropy, [40]);
            receipt.entropy.push(2);
            assert!(previous.validate(scene).is_err());
        }
        // The v2 rare-unit fallback used a camp timer and ten banknotes.
        let receipt = paid.actions.last_mut().unwrap();
        receipt.rules = None;
        receipt.kind = serde_json::from_value("unit_recovery_start_v2".into()).unwrap();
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
fn academy_times_apply_to_new_training_and_hospital_quotes() {
    let scene = &hospital_pack();
    let (_, mut state) = profile();
    for (uid, id) in [("clinic", HOSPITAL), ("camp", 1005), ("factory", 1006)] {
        state.entities.insert(
            uid.into(),
            serde_json::json!({"type":id,"state":3,"productionType":0}),
        );
    }
    let quote = |state: &State, id: u32, expected: i64| {
        let building = if scene.combat.as_ref().unwrap().defs[&id].heavy {
            1006
        } else {
            1005
        };
        let index = scene.workshop.as_ref().unwrap().buildings[&building]
            .iter()
            .position(|recipe| *recipe == id)
            .unwrap();
        let uid = if building == 1006 { "factory" } else { "camp" };
        let order = state.workshop_choice(scene, uid, index).unwrap();
        assert_eq!(order.seconds, expected);
        let treatment = state.unit_recovery_quote(scene, "patient", WALL).unwrap();
        assert_eq!(treatment.seconds, expected);
    };
    for (id, upgrade, before, after) in [
        (2005, 11010, 600, 420),
        (2017, 11106, 600, 420),
        (2009, 11126, 1800, 1200),
        (2007, 11026, 3600, 2400),
        (2011, 11138, 9000, 7200),
        (2015, 11130, 14400, 10800),
    ] {
        state.entities.insert(
            "patient".into(),
            serde_json::json!({"type":id,"isDeleted":true,"recoveryUntil":WALL+WINDOW}),
        );
        quote(&state, id, before);
        state
            .systems
            .as_mut()
            .unwrap()
            .set(format!("Upgrade-{upgrade}"), 1);
        quote(&state, id, after);
    }
    state.entities.insert(
        "patient".into(),
        serde_json::json!({"type":2001,"isDeleted":true,"recoveryUntil":WALL+WINDOW}),
    );
    quote(&state, 2001, 300);
    let duration = warzone_app_client::interface_resources::training_duration;
    assert_eq!(duration(scene, 9000), "2:30:00");
    assert_eq!(duration(scene, 7200), "2 ч.");
    assert_eq!(duration(scene, 12600), "3:30:00");
    state.systems.as_mut().unwrap().set("langID".into(), 0);
    state.entities.get_mut("clinic").unwrap()["state"] = 0.into();
    assert_eq!(
        state
            .unit_recovery_quote(scene, "patient", WALL)
            .unwrap_err(),
        "Build or repair the hospital to start recovery."
    );
}

#[test]
fn vehicle_academy_cards_use_the_live_savings_in_both_languages() {
    let mut scene = pack().clone();
    for (lang, labels) in [
        (1, ["−10 минут", "−20 минут", "−1 час"]),
        (0, ["−10 minutes", "−20 minutes", "−1 hour"]),
    ] {
        scene.select_language(lang).unwrap();
        for (id, label) in [11126, 11026, 11130].into_iter().zip(labels) {
            let item = &scene.upgrades.as_ref().unwrap().items[&id];
            let text = warzone_app_client::interface_upgrades::description(&scene, item)
                .replace('\u{a0}', " ");
            assert!(text.contains(label), "{id}: {text}");
        }
    }
}

#[test]
fn factory_base_prices_and_academy_bonuses_match_the_live_orders() {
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
        (2009, 1800, [600, 400, 25], 1200, [480, 320, 20]),
        (2007, 3600, [800, 750, 50], 2400, [800, 750, 50]),
        (2011, 9000, [1200, 750, 75], 7200, [960, 600, 60]),
        (2015, 14400, [1600, 1000, 100], 10800, [1280, 800, 80]),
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

fn built_factory(
    mut random: impl FnMut() -> Result<u32, String>,
) -> (&'static Scene, State, String, i64) {
    let (scene, mut state) = profile();
    state
        .systems
        .as_mut()
        .unwrap()
        .set("Research-10003".into(), 1);
    let mut wall = WALL;
    for id in [1003, 1005, 1006] {
        let [x, y] = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&[x, y]| state.placement_type(scene, id, "", x, y, SE).is_ok())
            .unwrap();
        state = state
            .buy_building(scene, NewPlacement::new(id, [x, y], SE), wall, &mut random)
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
    (scene, state, factory, wall)
}

#[test]
fn factory_orders_keep_the_academy_timer_on_both_sides_of_the_cutover() {
    let (scene, base, factory, wall) = built_factory(words());
    for (recipe, upgrade, before, after) in [
        (2009, 11126, 1620, 1200),
        (2007, 11026, 3000, 2400),
        (2011, 11138, 7200, 7200),
        (2015, 11130, 12600, 10800),
    ] {
        let mut state = base.clone();
        let research = scene.workshop.as_ref().unwrap().recipes[&recipe].research;
        let setup = state.systems.as_mut().unwrap();
        setup.set(format!("Research-{research}"), 1);
        setup.set(format!("Upgrade-{upgrade}"), 1);
        let order = Command::Start {
            uid: factory.clone(),
            recipe,
        };
        let (mut active, _) = state.workshop_apply(scene, &order, wall, words()).unwrap();
        assert_eq!(
            active.workshop_choice(scene, &factory, 0).unwrap().seconds,
            after
        );

        // A pre-versioning order may be on either side of the Academy update.
        active.actions.last_mut().unwrap().rules = None;
        assert_eq!(
            active.workshop_choice(scene, &factory, 0).unwrap().seconds,
            after
        );
        active
            .systems
            .as_mut()
            .unwrap()
            .preferences
            .remove("__vehicle_timers_v2_from");
        let saved: State = serde_json::from_slice(&serde_json::to_vec(&active).unwrap()).unwrap();
        saved.validate(scene).unwrap();
        assert_eq!(
            saved.workshop_choice(scene, &factory, 0).unwrap().seconds,
            before
        );
        let quote = saved
            .production_speedup_quote(scene, &factory, wall)
            .unwrap();
        assert_eq!(quote.remaining, before);
        let sped =
            compare_recovery_paths(&Operation::Speedup(factory.clone()), &saved, scene, wall)
                .unwrap()
                .unwrap()
                .0;
        assert_eq!(
            saved.resources["realMoney"] - sped.resources["realMoney"],
            quote.cash
        );
        let cancel = saved.process_cancel_quote(scene, &factory, wall).unwrap();
        let cancelled = compare_recovery_paths(
            &Operation::CancelProcess(cancel.command),
            &saved,
            scene,
            wall,
        )
        .unwrap()
        .unwrap()
        .0;
        assert_eq!(
            cancelled.resources["playMoney"] - saved.resources["playMoney"],
            cancel.refund["playMoney"]
        );
        let (next, _) = cancelled
            .workshop_apply(scene, &order, wall + 1, words())
            .unwrap();
        assert_eq!(
            next.workshop_choice(scene, &factory, 0).unwrap().seconds,
            after
        );
        next.validate(scene).unwrap();
    }
}

#[test]
fn st105_discount_reduces_the_actual_new_factory_order_by_thirty_minutes() {
    let mut random = words();
    let (scene, mut state, factory, wall) = built_factory(&mut random);
    state
        .systems
        .as_mut()
        .unwrap()
        .set("Research-10005".into(), 1);
    let order = Command::Start {
        uid: factory.clone(),
        recipe: 2011,
    };
    for (upgraded, seconds, money) in [(0, 9000, 1200), (1, 7200, 960)] {
        state
            .systems
            .as_mut()
            .unwrap()
            .set("Upgrade-11138".into(), upgraded);
        let (running, _) = state
            .workshop_apply(scene, &order, wall, &mut random)
            .unwrap();
        assert_eq!(
            running
                .production_speedup_quote(scene, &factory, wall)
                .unwrap()
                .remaining,
            seconds
        );
        assert_eq!(
            state.resources["playMoney"] - running.resources["playMoney"],
            money
        );
    }
}

#[test]
fn damaged_vehicle_uses_factory_slot_and_ordinary_paid_speedup() {
    let mut random = words();
    let (scene, mut state, factory, mut wall) = built_factory(&mut random);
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
    let (mut running, _) = state
        .workshop_apply(scene, &train, wall, &mut random)
        .unwrap();
    // Rehydrate an unversioned factory receipt with the original debit.
    let start = running.actions.last_mut().unwrap();
    start.rules = None;
    for (key, price) in &old.cost {
        let debit = start.gains.get_mut(key).unwrap();
        *running.resources.get_mut(key).unwrap() -= *price + *debit;
        *debit = -*price;
    }
    running.sync_preferences();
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
        .place_trained_unit(
            scene,
            &source,
            NewPlacement::new(2007, [x, y], SE),
            wall,
            &mut random,
        )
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
    hospital_treats_infantry_and_vehicles_together(&state, &factory, &unit, wall, &mut random);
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
    let mut repriced = scene.clone();
    let pricing = repriced.pricing.as_mut().unwrap();
    pricing.time_multiplier_bits = (f32::from_bits(pricing.time_multiplier_bits) * 2.).to_bits();
    assert_ne!(pricing.time(q.remaining).unwrap(), q.cash);
    assert_eq!(
        recovered
            .production_speedup_quote(&repriced, &factory, wall)
            .unwrap()
            .cash,
        q.cash
    );
    let mut previous = recovered.clone();
    let receipt = previous.actions.last_mut().unwrap();
    receipt.rules = None;
    receipt.kind = serde_json::from_value("unit_recovery_start_v2".into()).unwrap();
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
        .apply(&recovered, &repriced, wall * 1000, &mut random)
        .unwrap()
        .unwrap()
        .0;
    done.validate(&repriced).unwrap();
    assert_eq!(
        done.resources["realMoney"],
        recovered.resources["realMoney"] - q.cash
    );
    assert!(done.mission_roster(scene).iter().any(|u| u.uid == unit));
    assert!(done.facility_recovery(&factory).is_none());
}

fn assert_no_instant_replacement(
    ready: &State,
    patient: &str,
    camp: &str,
    wall: i64,
    random: impl FnMut() -> Result<u32, String>,
) {
    let scene = &hospital_pack();
    let try_replace = |state: &State, wall: i64| {
        let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
        assert!(state.prepared_replacement(scene, patient, now).is_none());
        let op = Operation::RecoverFromTraining(patient.into());
        assert!(compare_recovery_paths(&op, state, scene, wall).is_err());
    };
    try_replace(ready, wall);
    let op = Operation::RecoverUnit(patient.into());
    assert!(compare_recovery_paths(&op, ready, scene, wall).is_err());
    let (built, wall) = build_hospital(scene, ready, patient, wall, random);
    try_replace(&built, wall);
    let hospital = built.hospital_uid().unwrap();
    assert!(built.sale_quote(scene, hospital).is_err());
    assert!(
        compare_recovery_paths(&Operation::Demolish(hospital.into()), &built, scene, wall).is_err()
    );
    let (paid, _) = compare_recovery_paths(&op, &built, scene, wall)
        .unwrap()
        .unwrap();
    assert_eq!(paid.entities[patient]["isDeleted"], true);
    let (_, start, end) = paid.unit_recovery_timer(patient).unwrap();
    assert!(end > start);
    assert_eq!(paid.entities[camp], ready.entities[camp]);
    assert!(paid.resources["playMoney"] < built.resources["playMoney"]);
}

#[test]
fn recovery_marks_replace_the_unit_clock() {
    use warzone_app_client::world_markers;
    let scene = &hospital_pack();
    let marks = &scene.interface.as_ref().unwrap().ready_marks;
    if marks.is_empty() {
        return;
    }
    // A completed camp supplies the infantry slot before the hospital opens.
    let mut random = words();
    let (_, mut state, _, wall) = built_factory(&mut random);
    let uid = state
        .mission_roster(scene)
        .into_iter()
        .find(|u| u.type_id == 2001)
        .unwrap()
        .uid;
    let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    assert!(
        state
            .record_pvp_unit_losses(scene, [(uid.as_str(), 2001)], now, wall)
            .unwrap()
    );
    let e = &state.entities[&uid];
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
    let at = |state: &State, now, seconds, badge: Option<&str>| {
        let view = world_markers::build_animated(scene, state, &camera, now, None, seconds);
        let index = state.entities.keys().position(|k| k == &uid).unwrap();
        let hit = view
            .hits
            .iter()
            .find(|h| h.action == Action::RecoverUnit(index));
        let mut draws = view
            .draws
            .iter()
            .filter(|d| d.node.id.starts_with(&format!("world:{uid}:")));
        let Some(badge) = badge else {
            assert!(draws.next().is_none() && hit.is_none());
            return 0.;
        };
        let nodes: Vec<_> = draws.map(|draw| &draw.node).collect();
        let find = |suffix: &str| {
            *nodes
                .iter()
                .find(|node| node.id == format!("world:{uid}:{suffix}"))
                .unwrap()
        };
        let node = find(badge);
        let timer = find("recovery_timer");
        let caption = find("recovery_caption");
        let (key, title, tint) = if badge == "heal" {
            ("recoveryReady", "Лечение", 0xd8ff58)
        } else {
            ("recoveryUntil", "До потери", 0xff9272)
        };
        let left = state.entities[&uid][key].as_i64().unwrap() - now;
        let expected = if left == WINDOW {
            "24:00:00".to_owned()
        } else {
            world_markers::timer(scene, left)
        };
        assert_eq!(timer.text, expected);
        assert_eq!(caption.text, title);
        assert_eq!(caption.color, tint);
        for part in [timer, caption, find("recovery_frame")] {
            let [x, y, w, h] = part.rect;
            assert_eq!(
                view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(Action::RecoverUnit(index))
            );
        }
        assert_eq!(node.texture, marks[badge]);
        assert_eq!(node.kind, "image");
        let [x, y, w, h] = node.rect;
        assert_eq!(x + w / 2., 640.);
        assert!(y + h < 360.);
        // At rest and at frame 24, the tip follows the same unit anchor.
        let rise = if seconds == 0. { 0. } else { 10. };
        let expected_bottom = 360. - 8. * camera.zoom - h / 29. - (rise * h / 29.).round();
        assert!(
            (y + h - expected_bottom).abs() < 0.01,
            "badge detached from the unit"
        );
        assert_eq!(
            view.hit(640, (y + h / 2.) as i32),
            Some(Action::RecoverUnit(index))
        );
        y
    };
    let red = at(&state, now, 0., Some("heal_red"));
    assert!(at(&state, now + 1, 1., Some("heal_red")) < red);
    at(&state, now + WINDOW, 0., None);
    let (built, wall) = build_hospital(scene, &state, &uid, wall, random);
    let (mut paid, _) =
        compare_recovery_paths(&Operation::RecoverUnit(uid.clone()), &built, scene, wall)
            .unwrap()
            .unwrap();
    let (_, start, end) = paid.unit_recovery_timer(&uid).unwrap();
    assert_eq!(paid.facility_deadline(scene, HOSPITAL), Some(end));
    assert_eq!(red, at(&paid, start, 0., Some("heal")));
    at(&paid, end - 1, 0., Some("heal"));
    at(&paid, end, 0., Some("heal"));
    paid.systems
        .as_mut()
        .unwrap()
        .preferences
        .insert("hideUnitTimers".into(), true.into());
    at(&paid, start, 0., None);
    assert!(paid.facility_busy(scene, HOSPITAL, start));
}

fn recovery_marker_pair() -> Option<(&'static Scene, State, Camera)> {
    let (scene, mut state) = profile();
    if scene.interface.as_ref().unwrap().ready_marks.is_empty() {
        return None;
    }
    state.systems.as_mut().unwrap().set("langID".into(), 0);
    state.entities.insert(
        "left".into(),
        serde_json::json!({"type":2001,"x":60,"y":62,"isDeleted":true,"recoveryUntil":WALL+WINDOW,"recoveryReady":WALL+290}),
    );
    state.entities.insert(
        "right".into(),
        serde_json::json!({"type":2001,"x":61,"y":62,"isDeleted":true,"recoveryUntil":WALL+7234}),
    );
    let camera = Camera {
        x: -27.,
        y: 2897.,
        zoom: 1.15,
        width: 1120,
        height: 670,
    };
    Some((scene, state, camera))
}

#[test]
fn recovery_animation_moves_every_layer_together_for_a_full_cycle() {
    use warzone_app_client::world_markers;
    let Some((scene, state, mut camera)) = recovery_marker_pair() else {
        return;
    };
    let mut playback = world_markers::Playback::default();
    playback.update(scene, &state, WALL, 0.);
    for near_top in [false, true] {
        if near_top {
            camera.y = 3165.; // The upper label crosses the edge at the peak.
        }
        let at = |tick: u32| {
            world_markers::build_animated(
                scene,
                &state,
                &camera,
                WALL,
                Some(&playback),
                f64::from(tick) / 48.,
            )
        };
        let rest = at(0);
        let parts = |view: &View| {
            view.draws
                .iter()
                .filter(|d| {
                    d.node.id.starts_with("world:left:") || d.node.id.starts_with("world:right:")
                })
                .map(|d| (d.node.id.clone(), d.node.rect))
                .collect::<Vec<_>>()
        };
        let layers = parts(&rest);
        assert_eq!(layers.len(), 10);
        let mut previous = 0_f64;
        for tick in 1..=100 {
            let frame = at(tick);
            let current = parts(&frame);
            assert_eq!(current.len(), layers.len());
            let dy = current[0].1[1] - layers[0].1[1];
            assert!((dy.round() - dy).abs() < 1e-8);
            assert!((dy - previous).abs() < 1.01, "jump at half-frame {tick}");
            if tick == 1 {
                assert_eq!(dy.round(), -1.);
            } // interpolated half-frame
            if tick == 48 {
                assert_eq!(dy.round(), -16.);
            }
            if tick == 100 {
                assert_eq!(dy.round(), 0.);
            }
            previous = dy;
            for ((id, base), (key, rect)) in layers.iter().zip(&current) {
                assert_eq!(key, id);
                assert_eq!(rect[0], base[0], "{id} changed sides at {tick}");
                assert_eq!(rect[2..], base[2..]);
                assert!(
                    (rect[1] - base[1] - dy).abs() < 1e-8,
                    "{id} drifted at {tick}"
                );
                assert_eq!(rect[1].round() - base[1].round(), dy.round());
            }
            if !near_top {
                let hits = |view: &View| {
                    view.hits
                        .iter()
                        .filter(|h| matches!(h.action, Action::RecoverUnit(_)))
                        .map(|h| h.rect)
                        .collect::<Vec<_>>()
                };
                let before = hits(&rest);
                let live = hits(&frame);
                assert_eq!(before.len(), 4);
                assert_eq!(live.len(), before.len());
                for (a, b) in before.iter().zip(live) {
                    assert!((b[1] - a[1] - dy).abs() < 1e-8);
                }
            }
        }
    }
}

#[test]
fn recovery_captions_avoid_neighbours_and_camera_edges() {
    use warzone_app_client::world_markers;
    let Some((scene, state, mut camera)) = recovery_marker_pair() else {
        return;
    };
    let check = |camera: &Camera, uid: &str, title: &str, text: &str| {
        let view = world_markers::build(scene, &state, camera, WALL);
        let find = |suffix: &str| {
            &view
                .draws
                .iter()
                .find(|d| d.node.id == format!("world:{uid}:{suffix}"))
                .unwrap()
                .node
        };
        let timer = find("recovery_timer");
        let frame = find("recovery_frame");
        assert_eq!(find("recovery_caption").text, title);
        assert_eq!(timer.text, text);
        let [x, y, w, h] = frame.rect;
        assert!(x >= 0. && x + w <= camera.width as f64 + 0.01);
        let index = state.entities.keys().position(|k| k == uid).unwrap();
        assert_eq!(
            view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
            Some(Action::RecoverUnit(index))
        );
        (x, x + w, timer.font_size)
    };
    let left = check(&camera, "left", "Healing", "4:50");
    let right = check(&camera, "right", "Until loss", "2:00:34");
    assert!(left.1 < 524.35 && right.0 > 595.65);
    camera.zoom = scene.camera[2] / 2.;
    let small = check(&camera, "left", "Healing", "4:50");
    assert!((small.2 * 2. - left.2).abs() < 0.001);
    camera.zoom = 1.15;
    camera.x = -58. + 540. / camera.zoom;
    check(&camera, "left", "Healing", "4:50");
    camera.x = 4. - 540. / camera.zoom;
    check(&camera, "right", "Until loss", "2:00:34");
}

#[test]
fn camp_and_factory_timers_show_the_unit_name_for_every_recipe() {
    let (scene, mut state) = profile();
    let workshop = scene.workshop.as_ref().unwrap();
    let [x, y] = scene.projection.project(44., 44.);
    let camera = Camera {
        x,
        y,
        zoom: scene.camera[2],
        width: 1280,
        height: 720,
    };
    for building in [1005, 1006] {
        for id in &workshop.buildings[&building] {
            let recipe = &workshop.recipes[id];
            state.entities.insert(
                "training".into(),
                serde_json::json!({
                    "uid":"training", "type":building, "state":3, "x":60, "y":60,
                    "productionType":id, "productionStartTime":WALL
                }),
            );
            let markers =
                warzone_app_client::world_markers::build(scene, &state, &camera, WALL + 1);
            let name = scene.item_name(recipe.output, "");
            assert!(!name.is_empty());
            assert!(
                markers
                    .draws
                    .iter()
                    .any(|d| d.node.id == "world:training:caption_txt" && d.node.text == name),
                "Missing production caption for {name}"
            );
        }
    }
}

fn check_hospital_art(
    scene: &Scene,
    paid: &State,
    one_left: &State,
    uid: &str,
    now: i64,
    wall: i64,
    end: i64,
) {
    use warzone_app_client::world_markers;
    let e = &paid.entities[uid];
    let [x, y] = scene.projection.project(
        e["x"].as_f64().unwrap() - 16.,
        e["y"].as_f64().unwrap() - 16.,
    );
    let camera = Camera {
        x,
        y,
        zoom: 1.,
        width: 1100,
        height: 760,
    };
    let mut playback = world_markers::Playback::default();
    let mut countdown = |state: &State, at: i64| {
        playback.update(scene, state, at, (at - now) as f64);
        let view = world_markers::build_animated(scene, state, &camera, at, Some(&playback), 0.);
        let prefix = format!("world:{uid}:timer");
        let timer = view.draws.iter().find(|d| d.node.id.starts_with(&prefix))?;
        let index = state.entities.keys().position(|k| k == uid).unwrap();
        assert!(
            view.hits
                .iter()
                .any(|h| h.action == Action::ObjectSelect(index))
        );
        Some(timer.node.text.clone())
    };
    // The vehicle takes longer than the infantry. Its speed-up must immediately
    // switch the marker to the remaining soldier, ignoring the unpaid casualty.
    assert!(end < now + 3600);
    assert_eq!(countdown(paid, now).as_deref(), Some("1:00:00"));
    assert_eq!(countdown(paid, now + 1).as_deref(), Some("59:59"));
    assert_eq!(
        countdown(one_left, now),
        Some(world_markers::timer(scene, end - now))
    );
    assert_eq!(countdown(one_left, end), None);
    let Some(work) = scene.world.as_ref().unwrap().working.get(&HOSPITAL) else {
        // The legacy test fixture supplies only a footprint.
        return;
    };
    let active = paid.world_entities_at(scene, Some(now)).unwrap();
    let hospital = active.iter().find(|e| e.uid == uid).unwrap();
    for zoom in [0.5, 1.] {
        let camera = Camera {
            x,
            y,
            zoom,
            width: 1100,
            height: 760,
        };
        let mut view =
            world_markers::build_selected(scene, paid, &camera, now, None, 0., Some(uid));
        let unselected = world_markers::build(scene, paid, &camera, now);
        let prefix = format!("world:{uid}:timer");
        let timer = |v: &warzone_app_client::interface::View| {
            v.draws
                .iter()
                .find(|d| d.node.id.starts_with(&prefix))
                .unwrap()
                .node
                .rect
        };
        assert_eq!(timer(&view), timer(&unselected));
        warzone_app_client::interface::unit_health::base(&mut view, scene, paid, &camera, uid)
            .unwrap();
        assert!(view.base_selection.is_some());
        assert!(!view.draws.iter().any(|d| matches!(
            d.node.id.as_str(),
            "caption_txt" | "health_txt" | "progressbar"
        )));
        let mut view =
            world_markers::build_selected(scene, one_left, &camera, end, None, 0., Some(uid));
        warzone_app_client::interface::unit_health::base(&mut view, scene, one_left, &camera, uid)
            .unwrap();
        for id in ["caption_txt", "health_txt", "progressbar"] {
            let node = &view.draws.iter().find(|d| d.node.id == id).unwrap().node;
            let bottom = node.rect[1] + node.rect[3];
            assert!(bottom < 380. - 30. * zoom && bottom > 380. - 170. * zoom);
            if id != "progressbar" {
                assert!(!node.text.trim().is_empty());
            }
        }
    }
    assert_working_on_visit(scene, paid, uid, wall);
    let remaining = one_left.world_entities_at(scene, Some(now)).unwrap();
    assert!(one_left.world_visuals_changed(scene, &remaining, end - 1, end));
    let idle = one_left.world_entities_at(scene, Some(end)).unwrap();
    let last = remaining.iter().find(|e| e.uid == uid).unwrap();
    let finished = idle.iter().find(|e| e.uid == uid).unwrap();
    let mut playback = warzone_app_client::world::WorkingPlayback::default();
    let texture = &work.normal[&hospital.direction][0].texture;
    let running = hospital
        .tracks
        .iter()
        .find(|t| &t.texture == texture)
        .unwrap();
    assert_eq!(playback.clock(scene, hospital, running, 9.), 0.);
    let flags = hospital
        .tracks
        .iter()
        .find(|t| t.ambient.as_ref().is_some_and(|c| c.overlay_for.is_some()))
        .unwrap();
    assert_eq!(playback.clock(scene, hospital, flags, 9.5), 9.5);
    for building in [hospital, last, finished] {
        assert_eq!(
            building
                .tracks
                .iter()
                .filter(|t| t.texture == flags.texture)
                .count(),
            1
        );
    }
    let still_running = last.tracks.iter().find(|t| &t.texture == texture).unwrap();
    assert_eq!(playback.clock(scene, last, still_running, 10.), 1.);
    assert!(finished.tracks.iter().all(|t| &t.texture != texture));
    for t in &finished.tracks {
        playback.clock(scene, finished, t, 11.);
    }
    assert_eq!(playback.clock(scene, hospital, running, 12.), 0.);
}

fn hospital_treats_infantry_and_vehicles_together(
    wounded: &State,
    factory: &str,
    unit: &str,
    wall: i64,
    random: impl FnMut() -> Result<u32, String>,
) {
    let scene = &hospital_pack();
    let vehicle = Operation::RecoverUnit(unit.into());
    assert!(compare_recovery_paths(&vehicle, wounded, scene, wall).is_err());
    let (mut state, wall) = build_hospital(scene, wounded, unit, wall, random);
    let hospital = state.hospital_uid().unwrap().to_owned();
    let fallen: Vec<_> = state
        .mission_roster(scene)
        .into_iter()
        .filter(|u| u.type_id == 2001)
        .take(2)
        .map(|u| u.uid)
        .collect();
    let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    assert!(
        state
            .record_pvp_unit_losses(
                scene,
                fallen.iter().map(|uid| (uid.as_str(), 2001)),
                now,
                wall
            )
            .unwrap()
    );
    assert_eq!(state.recovery_slots(scene, false), (0, 1));
    assert_eq!(state.recovery_slots(scene, true), (0, 1));
    let apply = |s: &State, op| {
        compare_recovery_paths(&op, s, scene, wall)
            .unwrap()
            .unwrap()
            .0
    };
    let production = Operation::Workshop(Command::Start {
        uid: factory.into(),
        recipe: 2007,
    });
    // A paid job started under 0.7.1 must coexist with a new one in the
    // other facility, regardless of which job started first.
    let mut upgraded = state.clone();
    upgraded
        .systems
        .as_mut()
        .unwrap()
        .set("Upgrade-11026".into(), 1);
    for first_is_repair in [false, true] {
        let (first, second) = if first_is_repair {
            (&vehicle, &production)
        } else {
            (&production, &vehicle)
        };
        let mut running = apply(&upgraded, first.clone());
        running.actions.last_mut().unwrap().rules = None;
        if first_is_repair {
            running.entities.get_mut(unit).unwrap()["recoveryReady"] = (now + 3000).into();
        }
        running
            .systems
            .as_mut()
            .unwrap()
            .preferences
            .remove("__vehicle_timers_v2_from");
        running.validate(scene).unwrap();
        let jobs = apply(&running, second.clone());
        let jobs: State = serde_json::from_slice(&serde_json::to_vec(&jobs).unwrap()).unwrap();
        jobs.validate(scene).unwrap();
        let cancel = jobs.process_cancel_quote(scene, factory, wall).unwrap();
        let cancelled = apply(&jobs, Operation::CancelProcess(cancel.command));
        assert_eq!(cancelled.entities[factory]["productionType"], 0);
        assert_eq!(
            cancelled.unit_recovery_timer(unit),
            jobs.unit_recovery_timer(unit)
        );
        for (uid, expected) in [
            (unit, if first_is_repair { 3000 } else { 2400 }),
            (factory, if first_is_repair { 2400 } else { 3000 }),
        ] {
            assert_eq!(
                jobs.production_speedup_quote(scene, uid, wall)
                    .unwrap()
                    .remaining,
                expected
            );
            apply(&jobs, Operation::Speedup(uid.into()))
                .validate(scene)
                .unwrap();
        }
    }
    let training = apply(&state, production.clone());
    let busy = apply(&training, vehicle.clone());
    let reverse = apply(&apply(&state, vehicle), production);
    for jobs in [&busy, &reverse] {
        assert_eq!(jobs.entities[factory]["productionType"], 2007);
        assert!(jobs.facility_recovery(factory).is_none());
        assert_eq!(
            jobs.unit_recovery_timer(unit),
            Some((2007, now, now + 3600))
        );
        assert_eq!(jobs.recovery_slots(scene, true), (1, 1));
    }
    let paid = apply(&busy, Operation::RecoverUnit(fallen[0].clone()));
    let paid: State = serde_json::from_slice(&serde_json::to_vec(&paid).unwrap()).unwrap();
    paid.validate(scene).unwrap();
    assert_eq!(paid.recovery_slots(scene, false), (1, 1));
    for patient in [fallen[0].as_str(), unit] {
        let mut edit = paid.begin_layout(scene, patient, false).unwrap();
        let original = [edit.x, edit.y];
        let destination = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&cell| {
                [edit.x, edit.y] = cell;
                cell != original && paid.placement(scene, &edit).is_ok()
            })
            .unwrap();
        let moved = apply(&paid, Operation::Layout(edit));
        assert_eq!(moved.entities[patient]["x"], destination[0] + 16);
        assert_eq!(moved.entities[patient]["y"], destination[1] + 16);
        assert_eq!(
            moved.unit_recovery_timer(patient),
            paid.unit_recovery_timer(patient)
        );
    }
    assert!(
        compare_recovery_paths(
            &Operation::RecoverUnit(fallen[1].clone()),
            &paid,
            scene,
            wall
        )
        .is_err()
    );
    let achievement = scene.achievements.as_ref().unwrap().get(14).unwrap();
    assert_eq!(achievement.key, "train_units");
    let progress = |s: &State| s.achievement_progress(achievement).count;
    let baseline = progress(&state);
    assert_eq!(progress(&paid), baseline);
    let sped = apply(&paid, Operation::Speedup(unit.into()));
    assert_eq!(progress(&sped), baseline + 1);
    // Allow the other patient to finish naturally. A delayed poll can also
    // settle both treatments at once without crediting a prior speedup twice.
    let settle = Operation::Settle(Timer::UnitRecoveries);
    for jobs in [&paid, &sped] {
        let (done, _) = compare_recovery_paths(&settle, jobs, scene, wall + 3600)
            .unwrap()
            .unwrap();
        assert_eq!(progress(&done), baseline + 2);
        assert!(
            compare_recovery_paths(&settle, &done, scene, wall + 3601)
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(sped.entities[factory]["productionType"], 2007);
    assert_eq!(sped.recovery_slots(scene, true), (0, 1));
    check_hospital_art(
        scene,
        &paid,
        &sped,
        &hospital,
        now,
        wall,
        sped.unit_recovery_timer(&fallen[0]).unwrap().2,
    );
    let forced = apply(&paid, Operation::Speedup(factory.into()));
    assert_eq!(
        forced.unit_recovery_timer(unit),
        paid.unit_recovery_timer(unit)
    );
    assert_ne!(forced.entities[factory]["productionStartTime"], now);
    let mut damaged = apply(&paid, Operation::DiscardWound(fallen[0].clone()));
    assert_eq!(progress(&damaged), baseline);
    assert_eq!(damaged.recovery_slots(scene, false), (0, 1));
    assert!(
        damaged
            .record_pvp_building_damage(
                scene,
                [(hospital.as_str(), HOSPITAL), (factory, 1006)],
                wall
            )
            .unwrap()
    );
    assert_eq!(damaged.recovery_slots(scene, true), (1, 0));
    assert!(damaged.hospital_uid().is_none());
    assert!(
        compare_recovery_paths(
            &Operation::Demolish(hospital.clone()),
            &damaged,
            scene,
            wall
        )
        .is_err()
    );
    assert!(
        compare_recovery_paths(
            &Operation::RecoverUnit(fallen[1].clone()),
            &damaged,
            scene,
            wall
        )
        .is_err()
    );
    assert!(!damaged.unit_recoveries_due(scene, now + 3599));
    let settled = compare_recovery_paths(
        &Operation::Settle(Timer::UnitRecoveries),
        &damaged,
        scene,
        wall + 3600,
    )
    .unwrap()
    .unwrap()
    .0;
    assert_eq!(progress(&settled), baseline + 1);
    assert_eq!(settled.entities[unit]["isDeleted"], false);
    assert_eq!(settled.entities[factory]["productionType"], 2007);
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

#[test]
fn english_panels_do_not_mix_in_russian_labels() {
    use warzone_app_client::{
        construction::Shortfall, interface::hospital, interface_shop, interface_shortfall,
        interface_upgrades, interface_windows,
    };
    let mut scene = pack().clone();
    scene.select_language(0).unwrap();
    let mut state = State::seed(&scene, "english-panels".into()).unwrap();
    state.systems.as_mut().unwrap().set("langID".into(), 0);
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let check = |view: &View| {
        assert!(!view.draws.is_empty());
        for d in &view.draws {
            assert!(
                !d.node
                    .text
                    .chars()
                    .any(|c| ('\u{400}'..='\u{4ff}').contains(&c)),
                "{}: {}",
                d.node.id,
                d.node.text
            );
        }
    };
    for (uid, id) in [
        ("factory", 1006),
        ("camp", 1005),
        ("lab", 1838),
        ("center", 1020),
    ] {
        state.entities.insert(
            uid.into(),
            serde_json::json!({"uid":uid,"type":id,"state":3,"productionType":0}),
        );
        let mut v = View::default();
        if id == 1020 {
            assert!(interface_windows::research(
                &mut v, &scene, &state, &camera, uid, None, WALL
            ));
        } else {
            assert!(interface_windows::workshop(
                &mut v, &scene, &state, &camera, uid, 0., WALL
            ));
        }
        check(&v);
    }
    for tab in [1, 2, 3, 4, 5, 6] {
        let mut v = View::default();
        assert!(interface_shop::build(
            &mut v, &scene, &state, &camera, tab, 0., true
        ));
        check(&v);
    }
    let mut v = View::default();
    hospital::build(&mut v, &scene, &state, &camera, WALL);
    check(&v);
    let mut v = View::default();
    assert!(interface_upgrades::build(
        &mut v,
        &scene,
        &state,
        &camera,
        Some(2011),
        Some(interface_upgrades::Detail {
            id: 11138,
            info: false
        }),
        0.
    ));
    check(&v);
    let mut v = View::default();
    let q = Shortfall {
        resources: [("playMoney".into(), 50), ("item:4801".into(), 1)].into(),
        cash: 3,
    };
    interface_shortfall::build_quote(&mut v, &scene, &camera, &q).unwrap();
    check(&v);
}

#[test]
fn map_recovery_cards_show_the_actual_price_and_all_controls() {
    let mut scene = hospital_pack();
    let (_, mut state) = profile();
    let now = state.clock(scene.economy.as_ref().unwrap(), WALL).unwrap();
    for (uid, id) in [("clinic", HOSPITAL), ("camp", 1005), ("factory", 1006)] {
        state
            .entities
            .insert(uid.into(), serde_json::json!({"state":3,"type":id}));
    }
    for lang in [0, 1] {
        scene.select_language(lang).unwrap();
        state
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), i64::from(lang));
        for id in [
            2001, 2005, 2017, 2007, 2009, 2011, 2015, 2028, 2029, 2100, 2112, 2113,
        ] {
            if state.unit_thumbnail(&scene, id).is_none() {
                // Some optional portraits are absent from a mobile-only pack.
                continue;
            }
            state.entities.insert(
                "patient".into(),
                serde_json::json!({"type":id,"isDeleted":true,"recoveryUntil":now+3300}),
            );
            let q = state.unit_recovery_quote(&scene, "patient", now).unwrap();
            let price: Vec<_> = ["playMoney", "fuel", "iron", "realMoney"]
                .iter()
                .filter_map(|&k| q.cost.get(k))
                .filter(|&&n| n > 0)
                .map(|n| n.to_string())
                .collect();
            for (width, height) in [(568, 320), (844, 390), (1120, 670), (1920, 1080)] {
                let camera = Camera {
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                    width,
                    height,
                };
                let mut v = View::default();
                warzone_app_client::interface::hospital::confirm_treatment(
                    &mut v, &scene, &state, &camera, id, &q,
                );
                let texts = |key: &str| {
                    v.draws
                        .iter()
                        .filter(|d| d.node.id == key)
                        .map(|d| d.node.text.as_str())
                        .collect::<Vec<_>>()
                };
                assert_eq!(texts("recovery_amount"), price, "unit {id}");
                assert_eq!(texts("recovery_resource").len(), price.len());
                assert_eq!(texts("recovery_preview").len(), 1);
                assert_eq!(texts("recovery_ground").len(), 1);
                assert!(texts("recovery_sky").is_empty());
                assert_eq!(
                    texts("recovery_duration"),
                    [warzone_app_client::interface_resources::training_duration(
                        &scene, q.seconds
                    )]
                );
                assert_eq!(
                    v.hits
                        .iter()
                        .filter(|hit| hit.action == Action::Confirm)
                        .count(),
                    1
                );
                assert_eq!(
                    v.hits
                        .iter()
                        .filter(|hit| hit.action == Action::Dismiss)
                        .count(),
                    2
                );
                for hit in &v.hits {
                    let [x, y, w, h] = hit.rect;
                    assert!(x >= 0. && y >= 0. && x + w <= width as f64 && y + h <= height as f64);
                    assert_eq!(
                        v.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                        Some(hit.action)
                    );
                }
            }
        }
    }
}
