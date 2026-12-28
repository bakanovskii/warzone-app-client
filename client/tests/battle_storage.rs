use serde_json::json;
use std::{path::Path, sync::OnceLock};
use warzone_app_client::{
    Camera, Scene,
    battle::{Mission, SeedEntity, Zone},
    interface::View,
    mission::Command,
    online::{self, Opponent},
    production::{self, State},
    production_gather::Family,
    systems::Award,
    world::{NewPlacement, SE},
};

fn build(scene: &Scene, mut state: State, id: u32, wall: &mut i64) -> (State, String) {
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(scene, id, "", x, y, SE).is_ok())
        .unwrap();
    let mut word = state.revision as u32 + 37;
    let mut entropy = || {
        word = word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(word)
    };
    state = state
        .buy_building(
            scene,
            NewPlacement::new(id, [x, y], SE),
            *wall,
            &mut entropy,
        )
        .unwrap()
        .0;
    let uid = state.selected.clone().unwrap();
    *wall += state.entities[&uid]["buildTotalTime"].as_i64().unwrap() + 1;
    state = state
        .finish_construction(scene, &uid, *wall, &mut entropy)
        .unwrap()
        .0;
    (state, uid)
}

fn fixture() -> (Scene, State, i64) {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    let scene = SCENE
        .get_or_init(|| {
            Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
        })
        .clone();
    let mut state = State::seed(&scene, "battle-storage".into()).unwrap();
    state.test_only = true;
    state.resources.extend([
        ("level".into(), 5),
        ("exp".into(), 340),
        ("playMoney".into(), 100_000),
        ("fuel".into(), 500),
        ("iron".into(), 0),
    ]);
    state.sync_preferences();
    let mut wall = 1_800_000_000;
    let (state, _) = build(&scene, state, 1016, &mut wall);
    (scene, state, wall)
}

fn mission(scene: &mut Scene, pvp: bool) -> Mission {
    let c = scene.combat.as_mut().unwrap();
    let mut m = (**c.missions.get("pvptutorial_1").unwrap()).clone();
    m.mission = if pvp { online::RAID } else { "mission_1" }.into();
    m.mission_id = if pvp {
        online::RAID_ID
    } else {
        c.missions["mission_1"].mission_id
    };
    m.parent = 0;
    m.no_bonuses = !pvp;
    m.opponent = pvp.then(|| Opponent {
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name: "Storage test".into(),
        level: 5,
        resources: [50_000, 50_000, 50_000],
        recovery: None,
        loot_divisor: std::num::NonZeroU32::new(10),
        honor: [0; 4],
        upgraded_guards: Default::default(),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    m.fog = [38, 38, 50, 50];
    m.map_data.clear();
    m.obstacles.clear();
    m.triggers.clear();
    m.locked.clear();
    m.entities = [
        ("hq", 1000, 30., 30.),
        ("mine", 1010, 45., 45.),
        ("oil", 1007, 51., 45.),
    ]
    .into_iter()
    .map(|(uid, id, x, y)| SeedEntity {
        uid: uid.into(),
        id,
        x,
        y,
        d: "se".into(),
        fraction: "enemy".into(),
    })
    .collect();
    m.zones = vec![Zone {
        name: "landing".into(),
        x: 27,
        y: 30,
        w: 1,
        h: 1,
        kind: 2,
    }];
    c.defs.get_mut(&1000).unwrap().health = 1;
    m
}

fn begin(scene: &Scene, mut state: State, name: &str, wall: i64) -> State {
    for (offset, command) in [
        Command::Open(name.into()),
        Command::Place([27, 30], 2001),
        Command::Start,
    ]
    .into_iter()
    .enumerate()
    {
        state = state
            .mission_apply_with_entropy(scene, &command, wall + offset as i64, || Ok(0))
            .unwrap()
            .0;
    }
    state
}

fn attack(scene: &Scene, state: &State, wall: i64) -> State {
    let uid = state
        .mission
        .as_ref()
        .unwrap()
        .battle
        .units
        .iter()
        .find(|u| u.own)
        .unwrap()
        .uid
        .clone();
    state
        .mission_apply_with_entropy(scene, &Command::Attack(uid, "hq".into()), wall, || Ok(0))
        .unwrap()
        .0
}

fn restored(scene: &Scene, before: &State, after: &State) {
    let decoded: State = serde_json::from_slice(&serde_json::to_vec(after).unwrap()).unwrap();
    decoded.validate(scene).unwrap();
    let delta = warzone_app_client::online_delta::StateDelta::between(before, after).unwrap();
    delta.apply(before).unwrap().validate(scene).unwrap();
}

#[test]
fn each_buildable_structure_has_one_pvp_experience_drop() {
    let (scene, _, _) = fixture();
    let pvp = scene.combat.as_ref().unwrap().pvp.as_ref().unwrap();
    for id in scene.construction.as_ref().unwrap().buildings.keys() {
        let xp = pvp
            .destroy
            .get(id)
            .into_iter()
            .flatten()
            .filter(|drop| drop.kind == "experience")
            .collect::<Vec<_>>();
        assert_eq!(xp.len(), 1, "PvP experience for building {id}");
        assert!(xp[0].count > 0 && xp[0].probability == 100);
    }
}

#[test]
fn campaign_destruction_grants_xp_without_changing_league_honor() {
    use warzone_app_client::{truce::MID, unit_recovery::HOSPITAL};

    for (id, xp) in [(1022, 4), (MID, 15), (HOSPITAL, 15)] {
        let (mut scene, mut state, wall) = fixture();
        let mut m = mission(&mut scene, false);
        let c = scene.combat.as_mut().unwrap();
        let Some(def) = c.defs.get_mut(&id) else {
            assert!(scene.interface.as_ref().unwrap().selection_rings.is_none());
            continue;
        };
        def.health = 1;
        m.no_bonuses = false;
        m.awards.clear();
        m.entities[0].id = id;
        if id == 1022 {
            m.entities[0].x = 29.;
        }
        m.entities[2].id = 1000;
        state
            .systems
            .as_mut()
            .unwrap()
            .preferences
            .remove(&format!("Mission-{}", m.mission_id));
        c.missions.insert("mission_1".into(), m.into());
        state.sync_preferences();
        let before = begin(&scene, state, "mission_1", wall);
        let after = attack(&scene, &before, wall + 3);
        assert_eq!(after.resources["exp"] - before.resources["exp"], xp, "{id}");
        assert_eq!(
            after.systems.as_ref().unwrap().integer("honor"),
            before.systems.as_ref().unwrap().integer("honor")
        );
        assert_eq!(after.inventory, before.inventory);
        restored(&scene, &before, &after);
    }
}

#[test]
fn flash_buildings_award_only_their_pvp_counterparts_xp() {
    use warzone_app_client::{reward_effects::Playback, truce::MID, unit_recovery::HOSPITAL};

    for (id, xp) in [(MID, 15), (HOSPITAL, 15), (1022, 4)] {
        let (mut scene, state, wall) = fixture();
        let mut m = mission(&mut scene, true);
        let c = scene.combat.as_mut().unwrap();
        let Some(def) = c.defs.get_mut(&id) else {
            assert!(scene.interface.as_ref().unwrap().selection_rings.is_none());
            continue;
        };
        def.health = 1;
        // The helper attacks the first object by uid. Keep a real HQ elsewhere.
        m.entities[0].id = id;
        if id == 1022 {
            m.entities[0].x = 29.;
        }
        m.entities[2].id = 1000;
        online::install_raid(&mut scene, m).unwrap();
        let before = begin(&scene, state, online::RAID, wall);
        let after = attack(&scene, &before, wall + 3);
        assert_eq!(after.resources["exp"] - before.resources["exp"], xp, "{id}");
        assert_eq!(after.inventory, before.inventory);
        let arena = after.mission.as_ref().unwrap().battle.pvp.as_ref().unwrap();
        assert_eq!(arena.stolen(), [0; 3]);
        restored(&scene, &before, &after);

        // A running raid saved before this fix has no XP receipt for the
        // destroyed building. Reloading it must not recalculate the reward.
        let mut legacy = scene.clone();
        let combat = legacy.combat.as_mut().unwrap();
        combat.pvp.as_mut().unwrap().destroy.remove(&id);
        let old = attack(&legacy, &before, wall + 3);
        assert_eq!(old.resources["exp"], before.resources["exp"]);
        restored(&scene, &before, &old);

        let mut playback = Playback::default();
        playback.initialize(before.revision);
        playback.update(&scene, &after, 1.);
        let mut view = View::default();
        let camera = Camera {
            x: 66.,
            y: 1966.,
            zoom: 0.8,
            width: 960,
            height: 640,
        };
        playback.draw(&mut view, &scene, &after, &camera, 1.3);
        assert_eq!(
            view.draws
                .iter()
                .filter(|d| d.node.id.starts_with("bonus:2:"))
                .count(),
            1
        );
    }
}

#[test]
fn pvp_loot_fits_storage_and_preserves_wallet_arena_and_reward_totals() {
    for room in [0, 2, 5, -20, 50] {
        let (mut scene, mut state, wall) = fixture();
        let mut m = mission(&mut scene, true);
        m.opponent.as_mut().unwrap().resources = [50_000, 900, 600];
        online::install_raid(&mut scene, m).unwrap();
        let economy = scene.economy.as_ref().unwrap();
        let caps = [
            state.capacity(economy, "fuel"),
            state.capacity(economy, "iron"),
        ];
        state.resources.insert("fuel".into(), caps[0] - room);
        state.resources.insert("iron".into(), caps[1] - room);
        state.sync_preferences();
        let before = begin(&scene, state, online::RAID, wall);
        let initial = before
            .mission
            .as_ref()
            .unwrap()
            .battle
            .pvp
            .as_ref()
            .unwrap();
        let target = initial.loot.iter().find(|l| l.uid == "hq").unwrap();
        let headquarters_reward = initial.totals().map(|total| total / 3);
        assert_eq!(target.contents[0], 1250);
        assert!(target.contents[2] < headquarters_reward[2]);
        let after = attack(&scene, &before, wall + 3);
        let arena = after.mission.as_ref().unwrap().battle.pvp.as_ref().unwrap();
        for (i, key) in ["fuel", "iron"].into_iter().enumerate() {
            let expected = room.max(0).min(i64::from(headquarters_reward[i + 1]));
            assert_eq!(after.resources[key] - before.resources[key], expected);
            assert_eq!(i64::from(arena.stolen()[i + 1]), expected);
        }
        assert_eq!(arena.stolen()[0], target.contents[0]);
        assert!(arena.loot.iter().all(|l| l.uid == "hq" || l.stolen[0] == 0));
        assert_eq!(
            after.resources["playMoney"] - before.resources["playMoney"],
            i64::from(arena.stolen()[0])
        );
        assert_eq!(arena.totals(), initial.totals());
        restored(&scene, &before, &after);
        let finished = after
            .mission_apply_with_entropy(&scene, &Command::FinishPvp, wall + 4, || Ok(0))
            .unwrap()
            .0;
        let mut view = View::default();
        warzone_app_client::interface_result::add(
            &mut view,
            &scene,
            &finished,
            &Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width: 1280,
                height: 720,
            },
            [0.; 3],
        )
        .unwrap();
        for (i, id) in ["oil_txt", "iron_txt"].into_iter().enumerate() {
            let expected = room.max(0).min(i64::from(headquarters_reward[i + 1]));
            assert_eq!(
                view.draws
                    .iter()
                    .any(|d| d.node.id == id && d.node.text.contains(&expected.to_string())),
                expected > 0
            );
        }
    }
}

#[test]
fn saved_raid_without_new_loot_flag_retains_the_original_distribution_and_card_roll() {
    let (mut scene, state, wall) = fixture();
    let m = mission(&mut scene, true);
    online::install_raid(&mut scene, m).unwrap();
    let before = begin(&scene, state, online::RAID, wall);
    // Reconstruct a 0.7.4 raid with 15% for HQ and no harvester.
    let mut saved = serde_json::to_value(&before).unwrap();
    let pvp = &mut saved["mission"]["battle"]["pvp"];
    assert_eq!(
        pvp.as_object_mut().unwrap().remove("warehouse_gold"),
        Some(json!(true))
    );
    for (l, old) in pvp["loot"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip([750, 2125, 2125])
    {
        l["contents"][0] = json!(old);
    }
    let previous: State = serde_json::from_value(saved.clone()).unwrap();
    previous.validate(&scene).unwrap();
    // The original 0.7.3 distribution had no reserved shares.
    let pvp = &mut saved["mission"]["battle"]["pvp"];
    assert_eq!(
        pvp.as_object_mut().unwrap().remove("raid_loot_v2"),
        Some(json!(true))
    );
    for (l, old) in pvp["loot"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip([3334, 834, 832])
    {
        l["contents"][0] = json!(old);
    }
    let legacy: State = serde_json::from_value(saved).unwrap();
    legacy.validate(&scene).unwrap();
    let attack = |state: &State| {
        let unit = state
            .mission
            .as_ref()
            .unwrap()
            .battle
            .units
            .iter()
            .find(|u| u.own)
            .unwrap()
            .uid
            .clone();
        let next = state
            .mission_apply_with_entropy(
                &scene,
                &Command::Attack(unit, "hq".into()),
                wall + 3,
                || Ok(3),
            )
            .unwrap()
            .0;
        restored(&scene, state, &next);
        let cards = |s: &State| s.inventory.get("4808").copied().unwrap_or_default();
        (
            next.resources["playMoney"] - state.resources["playMoney"],
            cards(&next) - cards(state),
        )
    };
    assert_eq!(attack(&legacy), (5000 / 3, 1));
    assert_eq!(attack(&previous), (750, 1));
    assert_eq!(attack(&before), (1250, 1));
}

#[test]
fn pending_mine_collection_keeps_its_reserved_storage_during_a_raid() {
    let (mut scene, state, mut wall) = fixture();
    let (mut state, mine) = build(&scene, state, 1010, &mut wall);
    let economy = scene.economy.as_ref().unwrap();
    let recipe = 1020;
    let capacity = state.capacity(economy, "iron");
    let reserved = economy.recipes[&recipe].outputs["iron"].count;
    let initial = capacity - reserved;
    state.resources.insert("iron".into(), initial);
    state.sync_preferences();
    state = state
        .apply(
            &scene,
            &production::Command::Start {
                uid: mine.clone(),
                recipe,
            },
            wall,
            || Ok(99),
        )
        .unwrap()
        .0;
    let started = state.entities[&mine]["productionStartTime"]
        .as_i64()
        .unwrap();
    wall += economy.recipes[&recipe].seconds + 1;
    state = state
        .begin_production_gather(
            &scene,
            &production::Command::Collect {
                uid: mine,
                recipe,
                started,
            },
            Family::Resource,
            wall,
        )
        .unwrap()
        .0;
    let m = mission(&mut scene, true);
    online::install_raid(&mut scene, m).unwrap();
    let before = begin(&scene, state, online::RAID, wall);
    let after = attack(&scene, &before, wall + 3);
    assert_eq!(after.resources["iron"], initial);
    assert_eq!(
        after
            .mission
            .as_ref()
            .unwrap()
            .battle
            .pvp
            .as_ref()
            .unwrap()
            .stolen()[2],
        0
    );
    let settled = after
        .settle_production_gathers(&scene, wall + 6, || Ok(99))
        .unwrap()
        .unwrap();
    assert_eq!(settled.resources["iron"], capacity);
    settled.validate(&scene).unwrap();
}

#[test]
fn campaign_completion_and_destruction_share_storage_and_display_actual_rewards() {
    for (destruction, at_cap) in [(false, false), (true, false), (false, true)] {
        let (mut scene, mut state, wall) = fixture();
        let mut m = mission(&mut scene, false);
        m.no_bonuses = !destruction;
        m.awards = [
            ("fuel", 50),
            ("iron", 50),
            ("playMoney", 123),
            ("experience", 25),
        ]
        .into_iter()
        .map(|(kind, count)| Award {
            kind: kind.into(),
            count: count.to_string(),
            item_id: 0,
        })
        .collect();
        m.triggers.push(json!({"name":"win", "events":[{"name":"DestroyEntity", "data":{"mUnitFilter":{"mFraction":"{ANY}","mItemId":"{ANY}","mSceneId":"hq","mType":"{ANY}"}}}], "conditions":[], "actions":[{"name":"CloseMissionAction","data":"complete"}]}));
        let id = m.mission_id;
        if destruction {
            scene.combat.as_mut().unwrap().destroy_bonuses.insert(
                1000,
                [("fuel", 50), ("iron", 50)]
                    .into_iter()
                    .map(|(kind, count)| warzone_app_client::pvp::Drop {
                        kind: kind.into(),
                        count,
                        probability: 100,
                        item_id: 0,
                    })
                    .collect(),
            );
        }
        scene
            .combat
            .as_mut()
            .unwrap()
            .missions
            .insert("mission_1".into(), m.into());
        state
            .systems
            .as_mut()
            .unwrap()
            .preferences
            .remove(&format!("Mission-{id}"));
        let fuel_cap = state.capacity(scene.economy.as_ref().unwrap(), "fuel");
        let iron_cap = state.capacity(scene.economy.as_ref().unwrap(), "iron");
        state.resources.insert("fuel".into(), fuel_cap - 2);
        state.resources.insert("iron".into(), iron_cap - 2);
        if !destruction {
            // Both victories end at the XP cap. Only one earns the last 25 XP.
            let levels = scene.progression.as_ref().unwrap();
            let exp = levels.levels.last().unwrap().experience - if at_cap { 0 } else { 25 };
            state.resources.insert("exp".into(), exp);
            state.resources.insert("level".into(), levels.level_at(exp));
        }
        state.sync_preferences();
        let before = begin(&scene, state, "mission_1", wall);
        let after = attack(&scene, &before, wall + 3);
        assert_eq!(
            after.mission.as_ref().unwrap().battle.result.as_deref(),
            Some("win")
        );
        assert_eq!(after.resources["fuel"], fuel_cap);
        assert_eq!(after.resources["iron"], iron_cap);
        assert_eq!(
            after.resources["playMoney"] - before.resources["playMoney"],
            123
        );
        restored(&scene, &before, &after);
        let mut view = View::default();
        warzone_app_client::interface_result::add(
            &mut view,
            &scene,
            &after,
            &Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width: 1280,
                height: 720,
            },
            [0.; 3],
        )
        .unwrap();
        for resource in ["fuel", "iron"] {
            let win = after
                .actions
                .iter()
                .find(|a| a.kind == "mission_win" && a.uid == after.mission.as_ref().unwrap().id)
                .unwrap();
            assert_eq!(
                win.gains.get(resource).copied().unwrap_or(0),
                if destruction { 0 } else { 2 }
            );
        }
        if destruction {
            let mut forged = after.clone();
            let bonus_index = forged
                .actions
                .iter()
                .position(|a| {
                    matches!(
                        a.kind.as_str(),
                        "mission_destroy_bonus" | "mission_destroy_bonus_v2"
                    )
                })
                .unwrap();
            forged.actions[bonus_index].gains.insert("iron".into(), 51);
            assert!(forged.validate(&scene).is_err());
        } else {
            let exp = after.resources["exp"] - before.resources["exp"];
            assert_eq!(exp, if at_cap { 0 } else { 25 });
            let shown = view.draws.iter().find(|d| d.node.id == "exp_txt");
            if at_cap {
                assert!(shown.is_none());
            } else {
                assert!(shown.unwrap().node.text.contains("25"));
            }
            for id in ["oil_txt", "iron_txt"] {
                assert!(
                    view.draws
                        .iter()
                        .any(|d| d.node.id == id && d.node.text.contains('2'))
                );
            }
        }
    }
}
