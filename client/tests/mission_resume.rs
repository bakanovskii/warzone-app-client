use std::{
    path::Path,
    sync::{Arc, OnceLock},
};
use warzone_app_client::{
    Camera, Scene,
    battle::{Mission, SeedEntity},
    interface::{self, Action},
    mission::Command,
    online::{self, Opponent},
    production::State,
};
fn fixture() -> (Scene, State) {
    static BASE: OnceLock<Scene> = OnceLock::new();
    let scene = BASE
        .get_or_init(|| {
            Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
        })
        .clone();
    let mut state = State::seed(&scene, "test".into()).unwrap();
    state.resources.extend([
        ("level".into(), 5),
        ("exp".into(), 340),
        ("playMoney".into(), 8000),
    ]);
    state.sync_preferences();
    (scene, state)
}

#[test]
fn revenge_keeps_the_original_glory_rows_and_marks_the_replay() {
    let (mut scene, state) = fixture();
    let mut mission = raid(&scene, "Counterattack");
    let terms = mission.opponent.as_mut().unwrap();
    terms.resources = [0; 3];
    terms.recovery = Some([100, 25, 4]);
    online::install_raid(&mut scene, mission).unwrap();
    let camera = Camera {
        width: 667,
        height: 375,
        zoom: 1.,
        x: 0.,
        y: 0.,
    };
    let (mut preview, _) = state
        .open_raid_revenge(&scene, 1_800_000_000, || Ok(17))
        .unwrap();
    let controls = online::replay::Controls {
        language: 1,
        turn: 1,
        total: 4,
        paused: true,
        speed: 1,
        result: None,
    };
    let playback = controls.overlay(&scene, &camera, None);
    assert!(
        playback
            .draws
            .iter()
            .any(|d| d.node.text == "Месть · Ход 1/4")
    );
    for (phase, language, title, glory) in [
        ("placement", 1, "Возврат за\nпобеду", "+0"),
        ("battle", 0, "Recover on\nvictory", "+0/0"),
    ] {
        preview
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), language);
        preview.mission.as_mut().unwrap().battle.phase = phase.into();
        let mut view = interface::View::default();
        warzone_app_client::interface_pvp::arena(&mut view, &scene, &preview, &camera).unwrap();
        let node = |id: &str| &view.draws.iter().find(|d| d.node.id == id).unwrap().node;
        assert_eq!(node("loot_txt").text, title);
        assert_eq!(node("raid_honor_amount").text, glory);
        assert_eq!(node("honor_minus").text, "0");
        assert_eq!(
            node("def_txt").text,
            interface::lang(&scene, "#pvp_ui_defeat", "")
        );
        assert_eq!(node("raid_honor_amount").color, 0xffffff);
        assert_eq!(node("honor_minus").color, 0xffffff);
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == "raid_honor_progress" && d.progress == 0.)
        );
        assert!(view.draws.iter().any(|d| d.node.text == "0/100"));
        assert!(
            !view
                .draws
                .iter()
                .any(|d| d.node.id.starts_with("recovery_"))
        );
    }
}

#[test]
fn opponent_level_and_resource_art_are_centred_at_phone_and_desktop_scales() {
    use warzone_app_client::{hud, interface_pvp};
    let (mut scene, state) = fixture();
    let mut mission = raid(&scene, "Portrait");
    mission.opponent.as_mut().unwrap().level = 24;
    online::install_raid(&mut scene, mission).unwrap();
    let (preview, _) = state
        .mission_apply_with_entropy(
            &scene,
            &Command::Open(online::RAID.into()),
            1_800_000_000,
            || Ok(17),
        )
        .unwrap();
    for (width, height) in [
        (667, 375),
        (720, 320),
        (844, 390),
        (1280, 720),
        (1920, 1080),
    ] {
        let camera = Camera {
            width,
            height,
            zoom: 1.,
            x: 0.,
            y: 0.,
        };
        let scale = hud::scale(&camera);
        let mut view = interface::View::default();
        interface_pvp::arena(&mut view, &scene, &preview, &camera).unwrap();
        let index = |id| view.draws.iter().position(|d| d.node.id == id).unwrap();
        let star = index("level_txt") - 1;
        let label = &view.draws[star + 1].node;
        let center = |i: usize| {
            let [x, _, w, _] = view.draws[i].node.rect;
            x + w * 0.5
        };
        assert_eq!(label.text, "24");
        assert_eq!(label.align, "center");
        let card_scale = label.font_size / 11.;
        let optical_center = center(star + 1) + 0.7 * card_scale;
        assert!((center(star) - optical_center).abs() < 1e-6);
        let plate = index("icon_iron");
        assert!((center(plate) - center(index("icon_oil"))).abs() < 1e-6);
        let iron = &view.draws[plate].node;
        assert_eq!(
            iron.texture,
            hud::resource_texture(&scene, "iron_icon").unwrap()
        );
        let loot_scale = iron.rect[2] / 18.;
        assert!(loot_scale <= scale + 1e-6 && loot_scale >= 0.75 * scale);
        assert!((iron.rect[3] - 13.5 * loot_scale).abs() < 1e-6);
        let amount = &view
            .draws
            .iter()
            .filter(|d| d.node.id == "raid_loot_amount")
            .nth(2)
            .unwrap()
            .node;
        assert!(iron.rect[0] + iron.rect[2] < amount.rect[0]);
        let portrait_top = view.blocks[0][1];
        assert!(
            portrait_top + view.blocks[0][3]
                < warzone_app_client::interface_battle::bottom_top(&scene, &camera)
        );
        let loot_top = view.draws[index("loot_txt")].node.rect[1] - 4. * loot_scale;
        #[cfg(ok_hud_preview)]
        {
            let first = view.draws.len();
            interface_pvp::crate_meter(
                &mut view,
                &scene,
                &preview,
                &camera,
                preview.last_action_time,
            );
            let frame = &view.draws[first..];
            let room = warzone_app_client::interface_battle::bottom_top(&scene, &camera) - loot_top;
            if room >= (155. + 31. + 5.) * scale {
                assert!((loot_scale - scale).abs() < 1e-6);
            } else {
                assert!((room - 191. * loot_scale).abs() < 1e-6);
            }
            // On a short panel the top and bottom meet with no centre row.
            // Check the corners and total covered area at every pixel density.
            let parts: Vec<_> = frame
                .iter()
                .filter(|d| d.node.id == "officer_frame")
                .collect();
            for (sx, sy) in [(0, 0), (792, 0), (0, 464), (792, 464)] {
                assert!(
                    parts
                        .iter()
                        .any(|d| d.node.source.is_some_and(|[x, y, _, _]| (x, y) == (sx, sy)))
                );
            }
            let [x, y, _, _] = parts[0].node.rect;
            let [u, v, w, h] = parts.last().unwrap().node.rect;
            let area: f64 = parts.iter().map(|d| d.node.rect[2] * d.node.rect[3]).sum();
            assert_eq!(area, (u + w - x) * (v + h - y));
            assert!((u + w - x - 72. * loot_scale).abs() < 1.);
            assert!((v + h - y - 31. * loot_scale).abs() < 1.);
            assert!(frame.iter().all(|d| d.node.rect[1] + d.node.rect[3]
                < warzone_app_client::interface_battle::bottom_top(&scene, &camera)));
        }
        if let Some(panel) = hud::panel(&camera) {
            let bank = panel.bottom_at(104. * scale);
            let stores = panel.bottom_at(width as f64 - 76. * scale);
            assert!((portrait_top - (60. * scale).max(bank + 4. * scale)).abs() < 1e-6);
            assert!((loot_top - (32. * scale).max(stores + 4. * scale)).abs() < 1e-6);
        } else {
            assert!((portrait_top - 60. * scale).abs() < 1e-6);
            assert!((loot_top - 32. * scale).abs() < 1e-6);
        }
    }
}

#[test]
fn live_honor_and_result_use_the_same_opponent_terms_as_settlement() {
    use warzone_app_client::{interface_pvp, interface_result};
    let (mut scene, mut state) = fixture();
    let mut mission = raid(&scene, "Honor target");
    mission.opponent.as_mut().unwrap().honor = [-285, 15, 30, 45];
    online::install_raid(&mut scene, mission).unwrap();
    state = start(&scene, state, online::RAID);
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let targets: Vec<_> = state
        .mission
        .as_ref()
        .unwrap()
        .battle
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.kind == "building" && !matches!(u.id, 1026 | 1028))
        .map(|(i, _)| i)
        .collect();
    assert!(targets.len() > 2);
    for (stars, reward) in [(0, 0), (1, 15), (2, 30), (3, 45)] {
        let b = &mut state.mission.as_mut().unwrap().battle;
        b.result = None;
        b.pvp.as_mut().unwrap().headquarters_destroyed = stars > 0;
        for &i in &targets {
            b.units[i].hp = b.units[i].hp_max;
            b.units[i].damaged = false;
        }
        if stars >= 2 {
            for &i in targets.iter().take(if stars == 3 {
                targets.len()
            } else {
                targets.len().div_ceil(2)
            }) {
                b.units[i].hp = 0;
                b.units[i].damaged = true;
            }
        }
        assert_eq!(b.pvp_score().unwrap().stars, stars);
        let mut view = interface::View::default();
        interface_pvp::arena(&mut view, &scene, &state, &camera).unwrap();
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.text == format!("+{reward}/45"))
        );
        let bar = view
            .draws
            .iter()
            .rfind(|d| d.node.id == "raid_honor_progress")
            .unwrap();
        assert!((bar.progress - reward as f64 / 45.).abs() < 1e-9);
        if stars > 0 {
            state.mission.as_mut().unwrap().battle.result = Some("win".into());
            let mut result = interface::View::default();
            interface_result::add(&mut result, &scene, &state, &camera, [0.; 3]).unwrap();
            assert!(
                result
                    .draws
                    .iter()
                    .any(|d| d.node.id == "honor_win_txt" && d.node.text == reward.to_string())
            );
            assert_eq!(
                state
                    .mission
                    .as_ref()
                    .unwrap()
                    .battle
                    .pvp_honor_reward(scene.combat.as_ref().unwrap()),
                Some(reward)
            );
        }
    }
    state.mission.as_mut().unwrap().battle.result = Some("lose".into());
    let mut result = interface::View::default();
    interface_result::add(&mut result, &scene, &state, &camera, [0.; 3]).unwrap();
    assert!(
        result
            .draws
            .iter()
            .any(|d| d.node.id == "honor_loose_txt" && d.node.text == "285")
    );
}
fn raid(scene: &Scene, name: &str) -> Mission {
    let mut m = (**scene
        .combat
        .as_ref()
        .unwrap()
        .missions
        .get("pvptutorial_1")
        .unwrap())
    .clone();
    m.mission = online::RAID.into();
    m.mission_id = online::RAID_ID;
    m.opponent = Some(Opponent {
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name: name.into(),
        level: 5,
        resources: [1000, 100, 10],
        recovery: None,
        loot_divisor: std::num::NonZeroU32::new(10),
        honor: [0; 4],
        upgraded_guards: Default::default(),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    m.triggers.clear();
    m.locked.clear();
    m.obstacles = vec![SeedEntity {
        uid: "tree".into(),
        id: 8001,
        x: 40.,
        y: 40.,
        d: "se".into(),
        fraction: "neutral".into(),
    }];
    m
}
fn start(scene: &Scene, state: State, name: &str) -> State {
    start_after_preview(scene, state, name, 2)
}
fn dismiss_campaign_dialogue(scene: &Scene, mut state: State, wall: i64) -> State {
    for _ in 0..100 {
        if state
            .mission
            .as_ref()
            .and_then(|session| session.battle.story.as_ref())
            .is_none_or(|story| story.message.is_none())
        {
            return state;
        }
        state = checked_server_turn(scene, &state, Command::AdvanceDialogue, wall);
    }
    panic!("Campaign dialogue did not finish")
}
fn start_after_preview(scene: &Scene, mut state: State, name: &str, delay: i64) -> State {
    let wall = 1_800_000_000;
    state = state
        .mission_apply_with_entropy(scene, &Command::Open(name.into()), wall, || Ok(17))
        .unwrap()
        .0;
    state = dismiss_campaign_dialogue(scene, state, wall);
    let b = &state.mission.as_ref().unwrap().battle;
    let c = scene.combat.as_ref().unwrap();
    let id = b.roster[0].type_id;
    let m = &c.missions[name];
    let cell = m
        .zones
        .iter()
        .filter(|z| z.kind == 2)
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .find(|&p| b.placement_cell(c, p, id).is_some())
        .unwrap();
    state = state
        .mission_apply_with_entropy(scene, &Command::Place(cell, id), wall + 1, || Ok(17))
        .unwrap()
        .0;
    let active = state
        .mission_apply_with_entropy(scene, &Command::Start, wall + delay, || Ok(17))
        .unwrap()
        .0;
    dismiss_campaign_dialogue(scene, active, wall + delay)
}

#[test]
fn last_raider_death_settles_the_earned_stars_and_records_the_casualty() {
    let (mut scene, mut state) = fixture();
    let mut mission = raid(&scene, "Final volley");
    let terms = [-90, 15, 30, 45];
    mission.opponent.as_mut().unwrap().honor = terms;
    mission.fog = [38, 38, 60, 60];
    mission.map_data.clear();
    mission.obstacles.clear();
    mission.entities = [
        ("guard", 2001, 27., 29.),
        ("hq", 1000, 30., 30.),
        ("tent", 1003, 37., 30.),
        ("store", 1016, 37., 36.),
        ("barracks", 1005, 30., 36.),
    ]
    .map(|(uid, id, x, y)| SeedEntity {
        uid: uid.into(),
        id,
        x,
        y,
        d: "se".into(),
        fraction: "enemy".into(),
    })
    .into();
    mission.zones = vec![warzone_app_client::battle::Zone {
        name: "landing".into(),
        x: 27,
        y: 30,
        w: 1,
        h: 1,
        kind: 2,
    }];
    online::install_raid(&mut scene, mission).unwrap();
    state.systems.as_mut().unwrap().set("honor".into(), 100);
    let active = start(&scene, state, online::RAID);
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    for (destroyed, attack, stars) in [
        (0, false, 0),
        (0, true, 1),
        (2, false, 1),
        (1, true, 2),
        (3, true, 3),
    ] {
        let mut state = active.clone();
        let b = &mut state.mission.as_mut().unwrap().battle;
        for uid in ["tent", "store", "barracks"].into_iter().take(destroyed) {
            let i = b.index(uid).unwrap();
            let u = &mut b.units[i];
            u.hp = 0;
            u.damaged = true;
        }
        let hq = b.index("hq").unwrap();
        b.units[hq].hp = 1;
        let raider = b.units.iter_mut().find(|u| u.own).unwrap();
        raider.hp = 1;
        let profile = raider.profile.clone().unwrap();
        let command = if attack {
            Command::Attack(raider.uid.clone(), "hq".into())
        } else {
            Command::Skip
        };
        let (after, _) = state
            .mission_apply_with_entropy(&scene, &command, 1_800_000_003, || Ok(99))
            .unwrap();
        let saved: State = serde_json::from_slice(&serde_json::to_vec(&after).unwrap()).unwrap();
        saved.validate(&scene).unwrap();
        let battle = &saved.mission.as_ref().unwrap().battle;
        assert_eq!(battle.pvp_score().unwrap().stars, stars as u32);
        assert_eq!(saved.entities[&profile]["isDeleted"], true);
        let win = stars > 0;
        assert_eq!(
            battle.result.as_deref(),
            Some(if win { "win" } else { "lose" })
        );
        let prefs = saved.systems.as_ref().unwrap();
        assert_eq!(prefs.integer("honor"), 100 + terms[stars]);
        assert_eq!(prefs.integer("pvpActiveWins"), i64::from(win));
        assert_eq!(prefs.integer("pvpActiveLost"), i64::from(!win));
        let mut view = interface::View::default();
        warzone_app_client::interface_result::add(&mut view, &scene, &saved, &camera, [0.; 3])
            .unwrap();
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == if win { "win_text" } else { "defeat_text" })
        );
        assert!(view.draws.iter().any(|d| d.node.id
            == if win {
                "honor_win_txt"
            } else {
                "honor_loose_txt"
            }
            && d.node.text == terms[stars].abs().to_string()));
    }
}

#[test]
fn surrender_in_the_pvp_tutorial_shows_defeat_and_leaves_the_tutorial_retryable() {
    let (mut scene, mut state) = fixture();
    scene
        .combat
        .as_mut()
        .unwrap()
        .pvp
        .as_mut()
        .unwrap()
        .steps
        .clear();
    let prefs = state.systems.as_mut().unwrap();
    prefs.set("TutorialPVPComplete".into(), 0);
    prefs.set("honor".into(), 250);
    let state = start(&scene, state, "pvptutorial_1");
    let mut legacy = serde_json::to_value(&state).unwrap();
    let arena = legacy["mission"]["battle"]["pvp"].as_object_mut().unwrap();
    arena.remove("rules");
    arena.remove("destruction_percent");
    let legacy: State = serde_json::from_value(legacy).unwrap();
    for lang in [0, 1, 2] {
        let mut localized = scene.clone();
        localized.select_language(lang).unwrap();
        for (saved, percent) in [(&state, "50%"), (&legacy, "30%")] {
            let (_, text) = warzone_app_client::story::current(&localized, saved).unwrap();
            assert!(text.contains(percent), "{text}");
        }
    }
    let state = state
        .mission_apply(&scene, &Command::PvpDialogue, 1_800_000_003)
        .unwrap()
        .0;
    let state = state
        .mission_apply(&scene, &Command::Surrender, 1_800_000_004)
        .unwrap()
        .0;
    let state: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    state.validate(&scene).unwrap();
    assert_eq!(
        state.mission.as_ref().unwrap().battle.result.as_deref(),
        Some("lose")
    );
    let prefs = state.systems.as_ref().unwrap();
    assert_eq!(prefs.integer("honor"), 250);
    assert!(!prefs.flag("TutorialPVPComplete"));

    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut result = interface::View::default();
    warzone_app_client::interface_result::add(&mut result, &scene, &state, &camera, [0.; 3])
        .unwrap();
    assert!(result.hits.iter().any(|hit| hit.action == Action::Primary));
    let mut arena = interface::View::default();
    warzone_app_client::interface_pvp::arena(&mut arena, &scene, &state, &camera).unwrap();
    assert!(
        arena
            .draws
            .iter()
            .any(|draw| draw.node.id == "honor_minus" && draw.node.text == "0")
    );
    assert!(
        !result
            .draws
            .iter()
            .any(|draw| draw.node.id == "honor_loose_txt")
    );
    let base = state
        .mission_apply(&scene, &Command::Return, 1_800_000_005)
        .unwrap()
        .0;
    assert!(base.mission.is_none());
    assert!(base.mission_access(&scene, "pvptutorial_1").is_ok());
}

#[test]
fn pvp_countdown_starts_with_the_battle_and_survives_a_long_preview_and_reload() {
    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Timer test");
    online::install_raid(&mut scene, mission).unwrap();
    let wall = 1_800_000_000;
    let preview = state
        .mission_apply_with_entropy(&scene, &Command::Open(online::RAID.into()), wall, || Ok(17))
        .unwrap()
        .0;
    assert_eq!(preview.pvp_remaining(preview.last_action_time + 7200), None);
    assert!(
        preview
            .mission_apply(&scene, &Command::PvpTimeout, wall + 7200)
            .is_err()
    );
    let active = start_after_preview(&scene, state, online::RAID, 7200);
    let started = active.last_action_time;
    assert_eq!(active.pvp_battle_started_at(), Some(started));
    assert_eq!(active.pvp_remaining(started), Some(2700));
    let loaded: State = serde_json::from_value(serde_json::to_value(&active).unwrap()).unwrap();
    loaded.validate(&scene).unwrap();
    assert_eq!(loaded.pvp_remaining(started + 90), Some(2610));
    assert!(
        loaded
            .mission_apply(&scene, &Command::PvpTimeout, wall + 7200 + 2699)
            .is_err()
    );
    let finished = loaded
        .mission_apply(&scene, &Command::PvpTimeout, wall + 7200 + 2700)
        .unwrap()
        .0;
    assert!(finished.mission.as_ref().unwrap().battle.result.is_some());
}

#[test]
fn movement_xp_has_a_quarter_chance_and_committed_rewards_survive_reload() {
    let (mut scene, state) = fixture();
    let mut mission = raid(&scene, "Movement XP");
    mission.entities.retain(|e| e.id == 1000);
    online::install_raid(&mut scene, mission).unwrap();
    let state = start(&scene, state, online::RAID);
    let b = &state.mission.as_ref().unwrap().battle;
    let c = scene.combat.as_ref().unwrap();
    let i = b.units.iter().position(|u| u.own).unwrap();
    let u = &b.units[i];
    let cell = u.cell();
    let destination = (-1..=1)
        .flat_map(|dx| (-1..=1).map(move |dy| [cell[0] + dx - 16, cell[1] + dy - 16]))
        .find(|&p| b.clone().player_move(c, i, p).unwrap_or(false))
        .unwrap();
    let command = Command::Move(u.uid.clone(), destination);
    let before = state.resources["exp"];
    let mut successes = 0;
    for word in 0..16 {
        let mut rolls = 0;
        let after = state
            .mission_apply_with_entropy(&scene, &command, 1_800_000_003, || {
                rolls += 1;
                Ok(word)
            })
            .unwrap()
            .0;
        assert_eq!(rolls, 1);
        let awarded = word & 3 == 0;
        assert_eq!(after.resources["exp"] - before, i64::from(awarded));
        let receipt = after
            .actions
            .iter()
            .find(|a| a.sequence > state.revision && a.kind == "mission_move_bonus");
        assert_eq!(receipt.is_some(), awarded);
        let restored: State = serde_json::from_slice(&serde_json::to_vec(&after).unwrap()).unwrap();
        restored.validate(&scene).unwrap();
        assert_eq!(restored.resources["exp"], after.resources["exp"]);
        if let Some(receipt) = receipt {
            successes += 1;
            assert!(
                receipt.entropy.is_empty(),
                "Keep the original movement receipt wire format"
            );
            let sequence = receipt.sequence;
            let mut forged = after.clone();
            let receipt_index = forged
                .actions
                .iter()
                .position(|a| a.sequence == sequence)
                .unwrap();
            forged.actions[receipt_index].entropy = vec![word + 1];
            assert!(forged.validate(&scene).is_err());
            // A movement bonus needs a later turn for the same raid and second.
            // Other turns for that raid cannot prove this reward.
            let mut missing_turn = after.clone();
            let turn_index = missing_turn
                .actions
                .iter()
                .position(|action| action.sequence > sequence && action.kind == "mission_action")
                .unwrap();
            missing_turn.actions[turn_index].at -= 1;
            assert_eq!(
                missing_turn.validate_mission(&scene).unwrap_err(),
                "Invalid battle movement XP receipt"
            );
            let delta =
                warzone_app_client::online_delta::StateDelta::between(&state, &after).unwrap();
            let received = delta.apply(&state).unwrap();
            received.validate(&scene).unwrap();
            assert_eq!(received.resources, after.resources);
        }
    }
    assert_eq!(successes, 4);
    assert_eq!(state.resources["exp"], before);
}
#[test]
fn request_catalogues_share_rules_but_never_share_raid_mutations() {
    let (base, _) = fixture();
    let base = Arc::new(base);
    let mut handles = vec![];
    for i in 0..12 {
        let base = base.clone();
        handles.push(std::thread::spawn(move || {
            let mut local = (*base).clone();
            let expected = format!("Opponent {i}");
            assert!(std::ptr::eq(
                &**base.combat.as_ref().unwrap(),
                &**local.combat.as_ref().unwrap()
            ));
            online::install_raid(&mut local, raid(&base, &expected)).unwrap();
            let a = base.combat.as_ref().unwrap();
            let b = local.combat.as_ref().unwrap();
            assert!(std::ptr::eq(&*a.defs, &*b.defs));
            assert!(std::ptr::eq(&*a.sprites, &*b.sprites));
            assert!(!a.missions.contains_key(online::RAID));
            assert_eq!(
                b.missions[online::RAID].opponent.as_ref().unwrap().name,
                expected
            );
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
}
#[test]
fn active_pvp_roundtrips_into_a_fresh_client_with_obstacles_and_each_language() {
    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Reload");
    online::install_raid(&mut scene, mission.clone()).unwrap();
    let state = start(&scene, state, online::RAID);
    let saved = serde_json::to_vec(&state).unwrap();
    let snapshot = serde_json::to_vec(&mission).unwrap();
    for language in 0..=2 {
        let (mut fresh, _) = fixture();
        online::install_raid(&mut fresh, serde_json::from_slice(&snapshot).unwrap()).unwrap();
        let restored: State = serde_json::from_slice(&saved).unwrap();
        restored.validate(&fresh).unwrap();
        fresh.select_language(language).unwrap();
        restored.validate(&fresh).unwrap();
        assert_eq!(
            restored
                .mission
                .as_ref()
                .unwrap()
                .battle
                .pvp
                .as_ref()
                .unwrap()
                .loot
                .len(),
            mission.entities.len()
        );
    }
}
#[test]
fn base_visits_show_live_campaign_and_raid_squads_at_their_home_positions() {
    for name in ["mission_1", online::RAID] {
        let (mut scene, state) = fixture();
        if name == online::RAID {
            let mission = raid(&scene, "Raid target");
            online::install_raid(&mut scene, mission).unwrap();
        }
        let mut rules = scene.clone();
        if name != online::RAID {
            rules.interface = None;
        }
        let mut state = start(&rules, state, name);
        let deployed = state
            .mission
            .as_ref()
            .unwrap()
            .battle
            .units
            .iter()
            .find_map(|u| u.profile.clone())
            .unwrap();
        assert!(state.unit_in_mission(&deployed));
        assert!(
            state
                .world_entities(&scene)
                .unwrap()
                .iter()
                .all(|e| e.uid != deployed)
        );

        let saved = &state.entities[&deployed];
        let [x, y] = ["x", "y"].map(|axis| saved[axis].as_i64().unwrap() as f64 - 16.);
        let type_id = saved["type"].as_u64().unwrap() as u32;
        let snapshot =
            online::BaseVisit::snapshot(&scene, &state, "Defender".into(), 1_800_000_003).unwrap();
        let view = snapshot.render_scene(&scene).unwrap();
        let belongs_to_squad =
            |e: &warzone_app_client::Entity| e.type_id == type_id && e.x == x && e.y == y;
        let squad = view.entities.iter().find(|e| belongs_to_squad(e)).unwrap();
        assert!(squad.archived.get("isInBattle").is_none());
        assert!(!squad.tracks.is_empty());

        state.entities.get_mut(&deployed).unwrap()["isDeleted"] = true.into();
        let after = online::BaseVisit::snapshot(&scene, &state, "Defender".into(), 1_800_000_004)
            .unwrap()
            .render_scene(&scene)
            .unwrap();
        assert!(after.entities.iter().all(|e| !belongs_to_squad(e)));
    }
}

#[test]
fn paused_pvp_shows_reserved_troops_original_markers_and_direct_return_button() {
    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Resume");
    online::install_raid(&mut scene, mission).unwrap();
    let state = start(&scene, state, online::RAID);
    let paused = state
        .mission_apply(&scene, &Command::Suspend, 1_800_000_003)
        .unwrap()
        .0;
    paused.validate(&scene).unwrap();
    let uid = paused
        .mission
        .as_ref()
        .unwrap()
        .battle
        .units
        .iter()
        .find_map(|u| u.profile.clone())
        .unwrap();
    assert!(
        paused
            .world_entities(&scene)
            .unwrap()
            .iter()
            .any(|e| e.uid == uid)
    );
    assert!(paused.can_edit_world(&scene, &uid, false).is_ok());
    let camera = Camera {
        x: 190.,
        y: 3054.,
        zoom: 0.85,
        width: 1920,
        height: 1080,
    };
    let markers = warzone_app_client::world_markers::build_animated(
        &scene,
        &paused,
        &camera,
        1_800_000_003,
        None,
        1.,
    );
    assert!(
        markers
            .draws
            .iter()
            .any(|d| d.node.id == format!("world:{uid}:in_battle"))
    );
    assert!(
        markers
            .hits
            .iter()
            .any(|h| h.action == Action::ResumeMission)
    );
    let view = interface::build(&scene, &paused, &camera, None, None, false, false).unwrap();
    assert!(
        view.draws
            .iter()
            .any(|d| d.node.texture.ends_with("_pvp_marker_button.png"))
    );
    assert!(view.hits.iter().any(|h| h.action == Action::ResumeMission));
    let resumed = paused
        .mission_apply(&scene, &Command::Resume(online::RAID.into()), 1_800_000_004)
        .unwrap()
        .0;
    assert!(!resumed.mission_paused());
    assert_eq!(
        resumed.mission.as_ref().unwrap().id,
        state.mission.as_ref().unwrap().id
    );
}
fn academy_fixture() -> (Scene, State, String) {
    use warzone_app_client::world::{NewPlacement, SE};
    let (scene, mut state) = fixture();
    state.resources.insert("realMoney".into(), 100_000);
    state.inventory.insert("4801".into(), 10);
    state.sync_preferences();
    let (x, y) = (36..54)
        .flat_map(|x| (42..54).map(move |y| (x, y)))
        .find(|&(x, y)| state.placement_type(&scene, 1019, "", x, y, SE).is_ok())
        .unwrap();
    let (state, _) = state
        .buy_building(
            &scene,
            NewPlacement::new(1019, [x, y], SE),
            1_799_999_000,
            || Ok(17),
        )
        .unwrap();
    let uid = state.selected.clone().unwrap();
    let (state, _) = state
        .finish_construction(&scene, &uid, 1_799_999_301, || Ok(17))
        .unwrap();
    (scene, state, uid)
}
#[test]
fn upgrades_complete_during_battle_without_rewriting_deployed_stats() {
    use warzone_app_client::production::Command as UpgradeCommand;
    for timed in [false, true] {
        let (mut scene, state, academy) = academy_fixture();
        let mission = raid(&scene, "Upgrade");
        online::install_raid(&mut scene, mission).unwrap();
        let state = start(&scene, state, online::RAID)
            .mission_apply(&scene, &Command::Suspend, 1_800_000_003)
            .unwrap()
            .0;
        let before = state.mission.as_ref().unwrap().battle.clone();
        let mut now = 1_800_000_004;
        let completed = if timed {
            let running = state
                .upgrade_apply(
                    &scene,
                    &UpgradeCommand::Start {
                        uid: academy.clone(),
                        recipe: 11000,
                    },
                    now,
                )
                .unwrap()
                .0;
            let started = running.entities[&academy]["productionStartTime"]
                .as_i64()
                .unwrap();
            now += scene.upgrades.as_ref().unwrap().items[&11000].seconds + 1;
            let collecting = running
                .upgrade_ui_apply(
                    &scene,
                    &UpgradeCommand::Collect {
                        uid: academy.clone(),
                        recipe: 11000,
                        started,
                    },
                    now,
                )
                .unwrap()
                .0;
            now += warzone_app_client::upgrade_gather::SECONDS + 1;
            collecting
                .settle_upgrade_gathers(&scene, now)
                .unwrap()
                .unwrap()
        } else {
            state.buy_upgrade(&scene, &academy, 11000, now).unwrap().0
        };
        assert!(completed.upgrade_ready(11000));
        completed.validate(&scene).unwrap();
        assert_eq!(
            completed
                .mission
                .as_ref()
                .unwrap()
                .battle
                .units
                .iter()
                .map(|u| (u.hp, u.hp_max, u.attack))
                .collect::<Vec<_>>(),
            before
                .units
                .iter()
                .map(|u| (u.hp, u.hp_max, u.attack))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            completed.upgraded_player_definitions(&scene)[&2001].health,
            completed.mission_player_definitions(&scene)[&2001].health + 1
        );
        let saved = serde_json::to_vec(&completed).unwrap();
        let restored: State = serde_json::from_slice(&saved).unwrap();
        restored.validate(&scene).unwrap();
        let resumed = restored
            .mission_apply(&scene, &Command::Resume(online::RAID.into()), now + 1)
            .unwrap()
            .0;
        let after_turn = resumed
            .mission_apply(&scene, &Command::Skip, now + 2)
            .unwrap()
            .0;
        after_turn.validate(&scene).unwrap();
        let ended = after_turn
            .mission_apply(&scene, &Command::Surrender, now + 3)
            .unwrap()
            .0;
        let base = ended
            .mission_apply(&scene, &Command::Return, now + 4)
            .unwrap()
            .0;
        assert!(base.mission.is_none());
        assert_eq!(
            base.upgraded_player_definitions(&scene)[&2001].health,
            base.mission_player_definitions(&scene)[&2001].health
        );
    }
}
#[test]
fn battle_roster_can_move_and_rotate_without_changing_the_battle_but_cannot_be_sold() {
    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Movable");
    online::install_raid(&mut scene, mission).unwrap();
    let active = start(&scene, state, online::RAID);
    for mut state in [
        active.clone(),
        active
            .mission_apply(&scene, &Command::Suspend, 1_800_000_003)
            .unwrap()
            .0,
    ] {
        let battle = serde_json::to_value(&state.mission.as_ref().unwrap().battle).unwrap();
        let roster = state.mission.as_ref().unwrap().battle.roster.clone();
        let mut at = 1_800_000_003;
        for r in &roster {
            assert!(state.sale_quote(&scene, &r.uid).is_err());
            let mut edit = state.begin_layout(&scene, &r.uid, false).unwrap();
            let old = [edit.x, edit.y];
            let destination = (-16..80)
                .flat_map(|x| (-16..80).map(move |y| [x, y]))
                .find(|p| {
                    edit.x = p[0];
                    edit.y = p[1];
                    *p != old && state.placement(&scene, &edit).is_ok()
                })
                .unwrap();
            edit.x = destination[0];
            edit.y = destination[1];
            at += 1;
            state = state.apply_layout(&scene, &edit, at).unwrap().0;
            let rotate = state.begin_layout(&scene, &r.uid, true).unwrap();
            state = state
                .apply_layout(&scene, &rotate, 1_800_000_005)
                .unwrap()
                .0;
            assert!(state.sale_quote(&scene, &r.uid).is_err());
            state.validate(&scene).unwrap();
        }
        assert_eq!(
            serde_json::to_value(&state.mission.as_ref().unwrap().battle).unwrap(),
            battle
        );
        let restored: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        restored.validate(&scene).unwrap();
    }
}
fn check_resume_clearance(scene: &Scene, state: &State) {
    use warzone_app_client::{hud, interface_mission_resume};
    for (width, height) in [(390, 844), (568, 320), (844, 390), (960, 640), (1920, 1080)] {
        let camera = Camera {
            width,
            height,
            zoom: 1.,
            x: 0.,
            y: 0.,
        };
        let mut view = interface::View::default();
        interface_mission_resume::button(&mut view, scene, state, &camera).unwrap();
        let [x, y, w, h] = view
            .draws
            .iter()
            .find(|d| d.node.id == "resume_mission_button")
            .unwrap()
            .node
            .rect;
        for px in (x.floor() as i32)..((x + w).ceil() as i32) {
            assert!(!hud::blocks_point(scene, &camera, px, y.floor() as i32));
        }
        if let Some(panel) = hud::panel(&camera) {
            let [left, top, cw, ch] = panel.charge_rect();
            assert!(left >= x + w || x >= left + cw || y >= top + ch);
        }
        assert_eq!(
            view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
            Some(Action::ResumeMission)
        );
    }
}

#[test]
fn pvp_return_widget_has_original_top_geometry_clock_and_live_countdown() {
    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Timer");
    online::install_raid(&mut scene, mission).unwrap();
    let state = start(&scene, state, online::RAID)
        .mission_apply(&scene, &Command::Suspend, 1_800_000_003)
        .unwrap()
        .0;
    check_resume_clearance(&scene, &state);
    for (w, h) in [(960, 640), (1920, 1080)] {
        let camera = Camera {
            x: 190.,
            y: 3054.,
            zoom: 0.85,
            width: w,
            height: h,
        };
        let scale = warzone_app_client::hud::scale(&camera);
        let mut view = interface::build(&scene, &state, &camera, None, None, false, false).unwrap();
        let icon = view
            .draws
            .iter()
            .find(|d| d.node.id == "resume_mission_button")
            .unwrap();
        assert!((icon.node.rect[1] / scale - 41.).abs() < 0.01);
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == "resume_mission_clock")
        );
        warzone_app_client::interface_mission_resume::update_countdown(
            &mut view,
            &state,
            1_800_000_065,
        );
        assert_eq!(
            view.draws
                .iter()
                .find(|d| d.node.id == "resume_mission_countdown")
                .unwrap()
                .node
                .text,
            "43:57"
        );
        let markers =
            warzone_app_client::world_markers::build(&scene, &state, &camera, 1_800_000_065);
        let ui = scene.interface.as_ref().unwrap();
        let texture = ui
            .ready_marks
            .get("busy")
            .unwrap_or(&ui.symbols["world_in_battle"].nodes[0].texture);
        assert!(markers.draws.iter().any(|d| d.node.texture == *texture));
    }
}

#[test]
fn paused_campaign_uses_campaign_return_art_and_keeps_its_units_on_the_base() {
    let (scene, state) = fixture();
    let mut rules = scene.clone();
    rules.interface = None;
    let state = start(&rules, state, "mission_1")
        .mission_apply(&rules, &Command::Suspend, 1_800_000_003)
        .unwrap()
        .0;
    state.validate(&scene).unwrap();
    check_resume_clearance(&scene, &state);
    let uid = state
        .mission
        .as_ref()
        .unwrap()
        .battle
        .units
        .iter()
        .find_map(|u| u.profile.clone())
        .unwrap();
    assert!(
        state
            .world_entities(&scene)
            .unwrap()
            .iter()
            .any(|e| e.uid == uid)
    );
    let camera = Camera {
        x: 190.,
        y: 3054.,
        zoom: 0.85,
        width: 1920,
        height: 1080,
    };
    let view = interface::build(&scene, &state, &camera, None, None, false, false).unwrap();
    assert!(
        view.draws
            .iter()
            .any(|d| d.node.texture.ends_with("_pve_marker_button.png"))
    );
    let markers = warzone_app_client::world_markers::build(&scene, &state, &camera, 1_800_000_003);
    assert!(
        markers
            .draws
            .iter()
            .any(|d| d.node.id == format!("world:{uid}:in_battle"))
    );
}

#[test]
fn icon_controls_lighten_without_background_tags_and_quick_clicks_remain_visible() {
    use warzone_app_client::interface::PressFeedback;
    let (scene, state) = fixture();
    let camera = Camera {
        x: 190.,
        y: 3054.,
        zoom: 0.85,
        width: 960,
        height: 640,
    };
    let original = interface::build(&scene, &state, &camera, None, None, false, false).unwrap();
    let hit = original
        .hits
        .iter()
        .find(|h| h.action == Action::Pvp)
        .unwrap();
    let point = [
        hit.rect[0] + hit.rect[2] * 0.5,
        hit.rect[1] + hit.rect[3] * 0.5,
    ];
    let mut view = original.clone();
    for d in &mut view.draws {
        d.node.parents.retain(|p| p != "source_button_background");
    }
    view.highlight_pressed(Some(Action::Pvp), point);
    assert!(
        view.draws
            .iter()
            .any(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
    );
    assert!(
        view.draws
            .iter()
            .filter(|d| d.node.kind == "text")
            .all(|d| !d.node.parents.iter().any(|p| p == "source_button_pressed"))
    );
    let mut outside = original.clone();
    outside.highlight_pressed(Some(Action::Pvp), [0., 0.]);
    assert!(
        outside
            .draws
            .iter()
            .all(|d| !d.node.parents.iter().any(|p| p == "source_button_pressed"))
    );
    let mut feedback = PressFeedback::default();
    feedback.observe(
        &sdl2::event::Event::MouseButtonUp {
            timestamp: 0,
            window_id: 1,
            which: 0,
            mouse_btn: sdl2::mouse::MouseButton::Left,
            clicks: 1,
            x: point[0] as i32,
            y: point[1] as i32,
        },
        Some(Action::Pvp),
    );
    let mut quick = original.clone();
    feedback.highlight(&mut quick, None, [0., 0.]);
    assert!(
        quick
            .draws
            .iter()
            .any(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
    );
    feedback.clear();
    let mut canceled = original;
    feedback.highlight(&mut canceled, None, point);
    assert!(
        canceled
            .draws
            .iter()
            .all(|d| !d.node.parents.iter().any(|p| p == "source_button_pressed"))
    );
}

#[test]
fn model_upgrade_changes_base_art_only_after_the_battle_finishes() {
    fn ancestors(scene: &Scene, id: u32, out: &mut Vec<u32>) {
        for parent in &scene.upgrades.as_ref().unwrap().items[&id].parents {
            if !out.contains(parent) {
                ancestors(scene, *parent, out);
                out.push(*parent);
            }
        }
    }
    let (mut scene, mut state, academy) = academy_fixture();
    let mut order = vec![];
    ancestors(&scene, 11003, &mut order);
    for (wall, id) in (1_799_999_400..).zip(order) {
        state = state.buy_upgrade(&scene, &academy, id, wall).unwrap().0;
    }
    let mission = raid(&scene, "Model");
    online::install_raid(&mut scene, mission).unwrap();
    let state = start(&scene, state, online::RAID)
        .mission_apply(&scene, &Command::Suspend, 1_800_000_003)
        .unwrap()
        .0;
    let unit = state
        .mission
        .as_ref()
        .unwrap()
        .battle
        .units
        .iter()
        .find(|u| u.profile.is_some())
        .unwrap();
    let profile = unit.profile.clone().unwrap();
    let battle_uid = unit.uid.clone();
    let before = state
        .world_entities(&scene)
        .unwrap()
        .into_iter()
        .find(|e| e.uid == profile)
        .unwrap();
    let before_battle = state
        .mission_scene(&scene)
        .unwrap()
        .entities
        .into_iter()
        .find(|e| e.uid == battle_uid)
        .unwrap();
    let upgraded = state
        .buy_upgrade(&scene, &academy, 11003, 1_800_000_004)
        .unwrap()
        .0;
    upgraded.validate(&scene).unwrap();
    assert_ne!(
        upgraded.upgraded_model(&scene, 2001),
        upgraded.mission_upgraded_model(&scene, 2001)
    );
    let after = upgraded
        .world_entities(&scene)
        .unwrap()
        .into_iter()
        .find(|e| e.uid == profile)
        .unwrap();
    let after_battle = upgraded
        .mission_scene(&scene)
        .unwrap()
        .entities
        .into_iter()
        .find(|e| e.uid == battle_uid)
        .unwrap();
    assert_eq!(
        before.tracks.iter().map(|t| &t.texture).collect::<Vec<_>>(),
        after.tracks.iter().map(|t| &t.texture).collect::<Vec<_>>()
    );
    assert_eq!(
        before_battle
            .tracks
            .iter()
            .map(|t| &t.texture)
            .collect::<Vec<_>>(),
        after_battle
            .tracks
            .iter()
            .map(|t| &t.texture)
            .collect::<Vec<_>>()
    );
    let fresh = upgraded
        .upgraded_tracks(&scene, 2001, before.direction)
        .unwrap();
    assert_ne!(
        fresh.iter().map(|t| &t.texture).collect::<Vec<_>>(),
        after.tracks.iter().map(|t| &t.texture).collect::<Vec<_>>()
    );
}

#[test]
fn battle_map_bubbles_shrink_with_the_world_when_zooming_out() {
    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Zoom");
    online::install_raid(&mut scene, mission).unwrap();
    let state = start(&scene, state, online::RAID)
        .mission_apply(&scene, &Command::Suspend, 1_800_000_003)
        .unwrap()
        .0;
    let ui = scene.interface.as_ref().unwrap();
    let texture = ui
        .ready_marks
        .get("busy")
        .unwrap_or(&ui.symbols["world_in_battle"].nodes[1].texture);
    let mut widths = Vec::new();
    for ratio in [1., 0.5, 0.25, 2.] {
        let camera = Camera {
            x: 190.,
            y: 3054.,
            zoom: scene.camera[2] * ratio,
            width: 1920,
            height: 1080,
        };
        let mut view = interface::View::default();
        warzone_app_client::interface_mission_resume::units(&mut view, &scene, &state, &camera, 0.);
        widths.push(
            view.draws
                .iter()
                .find(|d| d.node.texture == *texture)
                .unwrap()
                .node
                .rect[2],
        );
        for hit in view.hits {
            assert!(hit.rect[2] > 0.);
        }
    }
    assert_eq!(widths[1], widths[0] * 0.5);
    assert_eq!(widths[2], widths[0] * 0.25);
    assert_eq!(widths[3], widths[0]);
}

#[test]
fn busy_marks_resume_both_missions() {
    use warzone_app_client::interface_mission_resume;
    for name in ["mission_1", online::RAID] {
        let (mut scene, state) = fixture();
        if scene.interface.as_ref().unwrap().ready_marks.is_empty() {
            return;
        }
        if name == online::RAID {
            let mission = raid(&scene, "Busy");
            online::install_raid(&mut scene, mission).unwrap();
        }
        let mut rules = scene.clone();
        if name != online::RAID {
            rules.interface = None;
        }
        let mut paused = start(&rules, state, name)
            .mission_apply(&rules, &Command::Suspend, 1_800_000_003)
            .unwrap()
            .0;
        let (uid, e) = paused
            .entities
            .iter()
            .find(|(uid, _)| paused.unit_in_mission(uid))
            .unwrap();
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
        let at = |t| {
            let mut view = interface::View::default();
            interface_mission_resume::units(&mut view, &scene, &paused, &camera, t);
            assert_eq!(view.draws.len(), 1);
            let node = &view.draws[0].node;
            assert_eq!(node.id, format!("world:{uid}:in_battle"));
            assert_eq!(
                node.texture,
                scene.interface.as_ref().unwrap().ready_marks["busy"]
            );
            let [x, y, w, h] = node.rect;
            assert_eq!(x + w / 2., 640.);
            assert!(y + h < 360.);
            assert_eq!(
                view.hit(640, (y + h / 2.) as i32),
                Some(Action::ResumeMission)
            );
            y
        };
        assert!(at(1.) < at(0.));
        assert_eq!(at(0.), at(49. / 24.));
        paused
            .systems
            .as_mut()
            .unwrap()
            .preferences
            .insert("hideUnitTimers".into(), true.into());
        let mut view = interface::View::default();
        interface_mission_resume::units(&mut view, &scene, &paused, &camera, 0.);
        assert!(view.draws.is_empty() && view.hits.is_empty());
        interface_mission_resume::button(&mut view, &scene, &paused, &camera).unwrap();
        assert!(view.hits.iter().any(|h| h.action == Action::ResumeMission));
    }
}
#[test]
fn resource_strip_fits_phones_shows_population_and_highlights_only_the_pressed_plus() {
    use warzone_app_client::hud;
    let (mut scene, state) = fixture();
    scene.select_language(0).unwrap();
    let hud = scene.hud.as_ref().unwrap();
    let (used, max) = state.population(&scene);
    let mut values = state.hud_values(&scene, 1_800_000_003);
    assert_eq!(values.texts["army"], format!("{used}/{max}"));
    assert_eq!(
        hud.nodes
            .iter()
            .filter(|n| n.kind == "image" && n.rect[1] == 8.5 && n.rect[0] >= 350.)
            .count(),
        3
    );
    for (width, height) in [(960, 640), (1920, 1080), (390, 844)] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 0.85,
            width,
            height,
        };
        let counter_widths = ["fuel", "iron", "army"].map(|key| {
            let plate = hud
                .nodes
                .iter()
                .find(|n| n.binding == format!("counter:{key}"))
                .unwrap();
            let (left, right) = hud::counter_visible_span(plate, &camera).unwrap();
            right - left + 1
        });
        assert_eq!(counter_widths[0], counter_widths[1]);
        assert!(counter_widths[2] > counter_widths[1]);
        if width == 1920 {
            assert_eq!(counter_widths[1], 93);
        }
        if width == 960 {
            assert!((63..=66).contains(&counter_widths[1]));
        }
        let army = hud.nodes.iter().find(|n| n.binding == "army").unwrap();
        let s = hud::node_scale(army, &camera);
        assert!((army.rect[0] + army.rect[2]) * s <= width as f64);
        let mut hits = interface::View::default();
        warzone_app_client::interface_energy::hud(&mut hits, &scene, &camera);
        let panel = hud::panel(&camera);
        if let Some(panel) = panel {
            // The OK panel draws the two pluses and bank button in a single
            // centered sprite. Sample the artwork, independent of the hit rects.
            for (point, action) in [
                ([114.5, 20.], Action::Bank),
                ([220.5, 20.], Action::Bank),
                ([93., 65.], Action::Bank),
                ([550., 46.], Action::Energy),
            ] {
                let [x, y] = panel.point(point);
                assert_eq!(hits.hit(x as i32, y as i32), Some(action));
            }
        }
        for n in hud.nodes.iter().filter(|n| hud::plus_action(n).is_some()) {
            let r = hud::image_rect(n, &camera);
            let point = [r[0] + r[2] / 2., r[1] + r[3] / 2.];
            let action = hud::plus_action(n).unwrap();
            values.pressed = Some((action, point));
            assert_eq!(
                hud.nodes
                    .iter()
                    .filter(|n| hud::plus_pressed(n, &camera, &values))
                    .count(),
                1
            );
            if panel.is_none() {
                assert_eq!(hits.hit(point[0] as i32, point[1] as i32), Some(action));
            }
        }
    }
}
#[test]
fn npc_portrait_and_speech_bubble_never_brighten_on_tap() {
    let (scene, _) = fixture();
    let mut view = interface::View::default();
    let mut node = scene.interface.as_ref().unwrap().symbols["main"]
        .nodes
        .iter()
        .find(|n| n.kind == "image")
        .unwrap()
        .clone();
    node.rect = [100., 100., 100., 100.];
    node.parents.push("source_story_balloon".into());
    view.draws.push(interface::Draw {
        node,
        clip: None,
        progress: 1.,
        opacity: 255,
        grayscale: false,
    });
    view.hits.push(interface::Hit {
        action: Action::Confirm,
        rect: [0., 0., 960., 640.],
    });
    view.highlight_pressed(Some(Action::Confirm), [150., 150.]);
    assert!(
        !view
            .draws
            .iter()
            .any(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
    );
}
#[test]
fn destruction_star_starts_at_fifty_percent_with_or_without_the_hq_star() {
    use warzone_app_client::{battle::Battle, pvp};
    let (scene, _) = fixture();
    let battle = Battle::new(scene.combat.as_ref().unwrap(), "pvptutorial_1", vec![]).unwrap();
    let prototype = battle
        .units
        .iter()
        .find(|u| u.kind == "building" && u.id == 1000)
        .unwrap();
    for hq in [false, true] {
        assert_eq!(pvp::score(&[], hq).stars, u32::from(hq));
        for (dead, stars) in [(29, 0), (30, 0), (49, 0), (50, 1), (99, 1), (100, 2)] {
            let mut units = (0..100)
                .map(|i| {
                    let mut u = prototype.clone();
                    u.id = 1005;
                    u.hp = if i < dead { 0 } else { 1 };
                    u
                })
                .collect::<Vec<_>>();
            for id in [3001, 3005, 3006, 3009] {
                for hp in [0, 1] {
                    let mut decor = prototype.clone();
                    decor.kind = "decor".into();
                    decor.id = id;
                    decor.hp = hp;
                    decor.damaged = hp == 0;
                    units.push(decor);
                }
            }
            let score = pvp::score(&units, hq);
            assert_eq!((score.total, score.destroyed), (100, dead));
            assert_eq!(score.stars, stars + u32::from(hq));
        }
    }
}

#[test]
fn new_raids_use_fifty_percent_and_old_saved_raids_keep_their_rule_and_wire_shape() {
    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Rule version");
    online::install_raid(&mut scene, mission).unwrap();
    let state = start(&scene, state, online::RAID);
    assert_eq!(
        state
            .mission
            .as_ref()
            .unwrap()
            .battle
            .pvp
            .as_ref()
            .unwrap()
            .destruction_percent,
        Some(50)
    );
    let mut old = serde_json::to_value(&state).unwrap();
    let arena = old["mission"]["battle"]["pvp"].as_object_mut().unwrap();
    arena.remove("rules");
    arena.remove("destruction_percent");
    let restored: State = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(&restored).unwrap(), old);
    restored.validate(&scene).unwrap();
    let mut battle = restored.mission.unwrap().battle;
    let prototype = battle
        .units
        .iter()
        .find(|u| u.id == 1000 && u.kind == "building")
        .unwrap()
        .clone();
    battle.units = (0..10)
        .map(|i| {
            let mut u = prototype.clone();
            u.id = 1005;
            u.hp = if i < 3 { 0 } else { 1 };
            u
        })
        .collect();
    assert_eq!(battle.pvp_score().unwrap().stars, 1);
    battle.pvp.as_mut().unwrap().destruction_percent = Some(50);
    assert_eq!(battle.pvp_score().unwrap().stars, 0);
}

#[test]
fn hyena_maneuver_keeps_the_firing_outline_without_a_second_shot() {
    use warzone_app_client::battle::OFFSET;
    use warzone_app_client::battle_selection::{Intent, Selection, markers};
    let (mut scene, state) = fixture();
    let mut mission = raid(&scene, "Maneuver");
    for unit in &mut mission.entities {
        if (2000..3000).contains(&unit.id) {
            unit.id = 2015;
        }
    }
    online::install_raid(&mut scene, mission).unwrap();
    let mut b = start(&scene, state, online::RAID).mission.unwrap().battle;
    let c = scene.combat.as_ref().unwrap();
    let shooter = b.units.iter().position(|u| u.own).unwrap();
    let target = b
        .units
        .iter()
        .position(|u| u.enemy && u.kind == "unit")
        .unwrap();
    let u = &mut b.units[shooter];
    u.id = 2009;
    u.attack = 1;
    u.distance = 4;
    u.ability = 0;
    u.heavy = true;
    let (x, y) = (u.x, u.y);
    let uid = u.uid.clone();
    let t = &mut b.units[target];
    t.x = x + 3.;
    t.y = y;
    t.hp = 5;
    let victim = t.uid.clone();
    let cell = [t.x as i32 - OFFSET, t.y as i32 - OFFSET];
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut selection = Selection::default();
    selection.unit = Some(uid.clone());
    let mut normal = interface::View::default();
    markers(&mut normal, &scene, &b, &camera, &selection, 0., None).unwrap();
    assert_eq!(normal.battle_attack_area.len(), 5);
    assert!(b.player_attack(c, shooter, target).unwrap());
    assert_eq!(b.maneuvering(), Some(uid.as_str()));
    selection.reconcile(&b);
    let mut moving = interface::View::default();
    markers(&mut moving, &scene, &b, &camera, &selection, 0., None).unwrap();
    assert_eq!(moving.battle_attack_area, normal.battle_attack_area);
    assert!(moving.battle_aim.is_none());
    for _ in 0..2 {
        assert_eq!(selection.click(&b, c, Some(&victim), cell), Intent::None);
        assert_eq!(selection.unit.as_ref(), Some(&uid));
        assert_eq!(selection.target.as_ref(), Some(&victim));
        let mut enemy = interface::View::default();
        markers(&mut enemy, &scene, &b, &camera, &selection, 0., None).unwrap();
        assert_eq!(enemy.battle_attack_area.len(), 5);
        assert_ne!(enemy.battle_attack_area, normal.battle_attack_area);
        assert_eq!(enemy.battle_blind_area.len(), 5);
        assert!(enemy.battle_aim.is_none());
        assert!(enemy.battle_rings.iter().all(|r| !r.targeted));
    }
    let [x, y] = b.units[shooter].cell().map(|n| n - OFFSET);
    let step = (-1..=1)
        .flat_map(|dx| (-1..=1).map(move |dy| [x + dx, y + dy]))
        .find(|&p| warzone_app_client::battle_selection::route(&b, c, &uid, p).is_some())
        .unwrap();
    // A building can overlap the proposed landing cell. Inspect it instead
    // of confirming a movement. Multiple clicks must never attack it.
    let hq = b.units.iter().find(|u| u.id == 1000).unwrap();
    assert_eq!(selection.click(&b, c, None, step), Intent::None);
    assert!(!selection.route.is_empty());
    for _ in 0..2 {
        assert_eq!(selection.click(&b, c, Some(&hq.uid), step), Intent::None);
        assert!(selection.route.is_empty());
        assert_eq!(selection.unit.as_ref(), Some(&uid));
        assert_eq!(selection.target.as_ref(), Some(&hq.uid));
        let mut building = interface::View::default();
        markers(&mut building, &scene, &b, &camera, &selection, 0., None).unwrap();
        assert!(building.battle_footprint.is_some());
        assert!(building.battle_attack_area.is_empty());
        assert!(building.battle_aim.is_none());
        assert!(building.battle_rings.iter().all(|r| !r.targeted));
    }
    let mut other = b.units[shooter].clone();
    other.uid = "ally".into();
    other.x += 5.;
    b.units.push(other);
    assert_eq!(selection.click(&b, c, Some("ally"), step), Intent::None);
    assert_eq!(selection.unit.as_ref(), Some(&uid));
    assert_eq!(selection.target.as_deref(), Some("ally"));
    let mut ally = interface::View::default();
    markers(&mut ally, &scene, &b, &camera, &selection, 0., None).unwrap();
    assert_eq!(ally.battle_attack_area.len(), 5);
    assert_ne!(ally.battle_attack_area, normal.battle_attack_area);
    assert!(ally.battle_aim.is_none());
    assert_eq!(selection.click(&b, c, None, step), Intent::None);
    assert!(selection.target.is_none());
    let mut back = interface::View::default();
    markers(&mut back, &scene, &b, &camera, &selection, 0., None).unwrap();
    assert_eq!(back.battle_attack_area, normal.battle_attack_area);
    assert!(back.battle_blind_area.is_empty());
    assert_eq!(selection.click(&b, c, None, step), Intent::Move(uid, step));
}

#[test]
fn blind_zone_matches_battle_on_the_base_and_visits_and_respects_saved_rules() {
    use warzone_app_client::{battle_selection, interface_unit_health};

    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Artillery");
    online::install_raid(&mut scene, mission).unwrap();
    let mut paused = start(&scene, state, online::RAID)
        .mission_apply(&scene, &Command::Suspend, 1_800_000_003)
        .unwrap()
        .0;
    let camera = Camera {
        x: 190.,
        y: 3054.,
        zoom: 0.85,
        width: 1920,
        height: 1080,
    };
    let battle = &paused.mission.as_ref().unwrap().battle;
    let i = battle
        .units
        .iter()
        .position(|u| u.profile.is_some() && u.hp > 0)
        .unwrap();
    let mut saved = serde_json::to_value(&battle.units[i]).unwrap();
    let uid = battle.units[i].profile.clone().unwrap();
    let e = paused.entities.get_mut(&uid).unwrap();
    e["type"] = 2015.into();
    let [x, y] = ["x", "y"].map(|k| e[k].as_f64().unwrap() - 16.);
    let square = [[-2., -2.], [3., -2.], [3., 3.], [-2., 3.], [-2., -2.]]
        .map(|[dx, dy]| camera.screen(scene.projection.project(x + dx, y + dy)));
    let mut home = paused.clone();
    home.mission = None;
    home.entities.get_mut(&uid).unwrap()["isInBattle"] = false.into();
    let mut owner = interface::View::default();
    interface_unit_health::base(&mut owner, &scene, &home, &camera, &uid).unwrap();
    let def = &scene.combat.as_ref().unwrap().defs[&2015];
    let stats = online::VisitStats {
        health: def.health,
        attack: def.attack,
        distance: def.distance,
        speed: def.speed,
    };
    let mut visit = interface::View {
        visiting_base: true,
        ..Default::default()
    };
    interface_unit_health::base_object(
        &mut visit,
        &scene,
        &camera,
        &uid,
        &home.entities[&uid],
        Some(stats),
    )
    .unwrap();
    assert!(!owner.battle_attack_area.is_empty());
    assert_eq!(owner.battle_blind_area, square);
    assert_eq!(visit.battle_attack_area, owner.battle_attack_area);
    assert_eq!(visit.battle_blind_area, owner.battle_blind_area);

    // Both old and new saves must still show the same cells as their battle,
    // regardless of the current client's default for non-deployed units.
    saved["id"] = 2015.into();
    saved["distance"] = stats.distance.into();
    for blind in [false, true] {
        saved["artillery_blind"] = blind.into();
        let unit = &mut paused.mission.as_mut().unwrap().battle.units[i];
        *unit = serde_json::from_value(saved.clone()).unwrap();
        let mut combat = interface::View::default();
        battle_selection::inspect(&mut combat, &scene, &camera, unit, [x, y], 0.).unwrap();
        let mut deployed = interface::View::default();
        interface_unit_health::base(&mut deployed, &scene, &paused, &camera, &uid).unwrap();
        assert_eq!(deployed.battle_blind_area, combat.battle_blind_area);
        assert_eq!(deployed.battle_attack_area, combat.battle_attack_area);
        if blind {
            assert_eq!(combat.battle_blind_area, square);
        } else {
            assert!(combat.battle_blind_area.is_empty());
        }
    }
}

#[test]
fn paused_fighting_unit_has_normal_base_selection_with_frozen_stats_and_current_health() {
    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Unit stats");
    online::install_raid(&mut scene, mission).unwrap();
    let mut state = start(&scene, state, online::RAID)
        .mission_apply(&scene, &Command::Suspend, 1_800_000_003)
        .unwrap()
        .0;
    let unit = state
        .mission
        .as_mut()
        .unwrap()
        .battle
        .units
        .iter_mut()
        .find(|u| u.profile.is_some() && u.hp > 1)
        .unwrap();
    unit.hp -= 1;
    let (uid, hp, attack) = (unit.profile.clone().unwrap(), unit.hp, unit.attack);
    let camera = Camera {
        x: 190.,
        y: 3054.,
        zoom: 0.85,
        width: 1920,
        height: 1080,
    };
    let mut view = interface::View::default();
    warzone_app_client::interface_unit_health::base(&mut view, &scene, &state, &camera, &uid)
        .unwrap();
    assert!(view.base_selection.is_some());
    assert!(view.retained_unit_health);
    assert_eq!(
        view.draws
            .iter()
            .find(|d| d.node.id == "health_txt")
            .unwrap()
            .node
            .text,
        hp.to_string()
    );
    assert_eq!(
        view.draws
            .iter()
            .find(|d| d.node.id == "attack_txt")
            .unwrap()
            .node
            .text,
        attack.to_string()
    );
    assert!(
        view.draws
            .iter()
            .find(|d| d.node.id == "progressbar")
            .unwrap()
            .progress
            < 1.
    );
    let buttons =
        interface::build(&scene, &state, &camera, None, Some(&uid), false, false).unwrap();
    assert!(buttons.hits.iter().any(|h| h.action == Action::Move));
    assert!(buttons.hits.iter().any(|h| h.action == Action::Rotate));
    assert!(!buttons.hits.iter().any(|h| h.action == Action::Sell));
}

fn win_counterattack(scene: &mut Scene, state: State) -> State {
    use serde_json::json;
    use warzone_app_client::systems::Award;
    scene.interface = None;
    let mission = scene
        .combat
        .as_mut()
        .unwrap()
        .missions
        .get_mut("mission_1")
        .unwrap();
    mission.triggers = vec![
        json!({"name":"test completion","events":[{"name":"StartBattle","data":{}}],"actions":[{"name":"CloseMissionAction","data":"complete"}],"conditions":[]}),
    ];
    mission.awards.push(Award {
        kind: "realMoney".into(),
        count: "7".into(),
        item_id: 0,
    });
    let initial_cash = state.resources["realMoney"];
    let first = start(scene, state, "mission_1");
    assert_eq!(
        first.mission.as_ref().unwrap().battle.result.as_deref(),
        Some("win")
    );
    assert_eq!(first.resources["realMoney"], initial_cash + 7);
    first
        .mission_apply(scene, &Command::Return, 1_800_000_003)
        .unwrap()
        .0
}

#[test]
fn campaign_history_restores_access_map_and_quests_after_a_missing_completion_flag() {
    use warzone_app_client::interface_campaign::next_mission;

    let (mut scene, state) = fixture();
    let next = "mission_2_1";
    assert!(state.mission_access(&scene, next).is_err());
    let mut unlocked = state.clone();
    let next_id = scene.combat.as_ref().unwrap().missions[next].mission_id;
    unlocked
        .systems
        .as_mut()
        .unwrap()
        .set(format!("MissionUnlock-{next_id}"), 1);
    unlocked.mission_access(&scene, next).unwrap();
    assert!(!unlocked.campaign_completed(next_id));

    let mut base = win_counterattack(&mut scene, state);
    let combat = scene.combat.as_ref().unwrap();
    let id = combat.missions["mission_1"].mission_id;
    let selected = next_mission(&scene, &base).unwrap();
    assert_ne!(combat.campaign().nth(selected).unwrap().mission_id, id);
    let quest = scene
        .progression
        .as_ref()
        .unwrap()
        .quests
        .iter()
        .find(|q| q.id == 13)
        .unwrap();
    let prefs = &mut base.systems.as_mut().unwrap().preferences;
    prefs.remove(&format!("Mission-{id}"));
    for i in 0..quest.exercises.len() {
        prefs.remove(&format!("Q{}T{i}", quest.id));
    }

    for compacted in [false, true] {
        if compacted {
            base.fold_profile(&scene, 0).unwrap();
        }
        let saved: State = serde_json::from_slice(&serde_json::to_vec(&base).unwrap()).unwrap();
        saved.validate(&scene).unwrap();
        assert_eq!(
            saved.actions.iter().any(|a| a.kind == "mission_win"),
            !compacted
        );
        assert!(saved.campaign_completed(id));
        saved.mission_access(&scene, next).unwrap();
        assert_eq!(next_mission(&scene, &saved), Some(selected));
        assert!(saved.quest_ready(&scene, quest));
        let replay = saved
            .mission_apply(&scene, &Command::Open("mission_1".into()), 1_800_000_004)
            .unwrap()
            .0;
        assert!(!replay.mission.as_ref().unwrap().reward_eligible);
    }
}

#[test]
fn campaign_replays_never_repay_cash_even_if_completion_flag_or_legacy_eligibility_is_wrong() {
    let (mut scene, state) = fixture();
    let initial_cash = state.resources["realMoney"];
    let mut base = win_counterattack(&mut scene, state);
    let mission_id = scene.combat.as_ref().unwrap().missions["mission_1"].mission_id;
    base.systems
        .as_mut()
        .unwrap()
        .set(format!("Mission-{mission_id}"), 0);
    assert!(base.campaign_completed(mission_id));
    let mut replay = base
        .mission_apply(&scene, &Command::Open("mission_1".into()), 1_800_000_004)
        .unwrap()
        .0;
    assert!(!replay.mission.as_ref().unwrap().reward_eligible);
    replay.mission.as_mut().unwrap().reward_eligible = true; // older saved session
    let b = &replay.mission.as_ref().unwrap().battle;
    let config = scene.combat.as_ref().unwrap();
    let id = b.roster[0].type_id;
    let cell = config.missions["mission_1"]
        .zones
        .iter()
        .filter(|z| z.kind == 2)
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .find(|&p| b.placement_cell(config, p, id).is_some())
        .unwrap();
    replay = replay
        .mission_apply(&scene, &Command::Place(cell, id), 1_800_000_005)
        .unwrap()
        .0;
    replay = replay
        .mission_apply(&scene, &Command::Start, 1_800_000_006)
        .unwrap()
        .0;
    assert_eq!(
        replay.mission.as_ref().unwrap().battle.result.as_deref(),
        Some("win")
    );
    assert_eq!(replay.resources["realMoney"], initial_cash + 7);
    assert!(
        !replay
            .actions
            .last()
            .unwrap()
            .gains
            .contains_key("realMoney")
    );
    replay.validate(&scene).unwrap();
}

#[test]
fn raid_and_campaign_losses_get_a_full_recovery_window_when_the_battle_ends() {
    for name in [online::RAID, "mission_1"] {
        let (mut scene, state) = fixture();
        if name == online::RAID {
            let mission = raid(&scene, "Recovery target");
            online::install_raid(&mut scene, mission).unwrap();
        } else {
            scene.interface = None;
            scene
                .combat
                .as_mut()
                .unwrap()
                .missions
                .get_mut(name)
                .unwrap()
                .triggers
                .clear();
        }
        let state = start(&scene, state, name);
        let uid = state
            .mission
            .as_ref()
            .unwrap()
            .battle
            .units
            .iter()
            .find_map(|u| u.own.then_some(u.profile.as_ref()).flatten())
            .unwrap()
            .clone();
        let wall = 1_800_000_060;
        let ended = state
            .mission_apply(&scene, &Command::Surrender, wall)
            .unwrap()
            .0;
        let base = ended
            .mission_apply(&scene, &Command::Return, wall + 1)
            .unwrap()
            .0;
        let time = base.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
        assert_eq!(
            base.entities[&uid]["recoveryUntil"],
            time + warzone_app_client::unit_recovery::WINDOW
        );
        assert!(base.mission_roster(&scene).iter().all(|u| u.uid != uid));
        let world = base.world_entities_at(&scene, Some(time)).unwrap();
        assert!(
            world
                .iter()
                .any(|e| e.uid == uid && e.archived["fallen"] == true)
        );
    }
}

#[test]
fn a_casualty_is_visible_and_keeps_a_slot_before_the_raid_finishes() {
    let (mut scene, mut state) = fixture();
    let mission = raid(&scene, "Wounded squad test");
    online::install_raid(&mut scene, mission).unwrap();
    let wall = 1_800_000_000;
    state = state
        .mission_apply_with_entropy(&scene, &Command::Open(online::RAID.into()), wall, || Ok(17))
        .unwrap()
        .0;
    let config = scene.combat.as_ref().unwrap();
    for _ in 0..2 {
        let battle = &state.mission.as_ref().unwrap().battle;
        let id = battle.roster[0].type_id;
        let cell = config.missions[online::RAID]
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .find(|&p| battle.placement_cell(config, p, id).is_some())
            .unwrap();
        state = state
            .mission_apply_with_entropy(&scene, &Command::Place(cell, id), wall + 1, || Ok(17))
            .unwrap()
            .0;
    }
    state = state
        .mission_apply_with_entropy(&scene, &Command::Start, wall + 2, || Ok(17))
        .unwrap()
        .0;
    let capacity = state.population(&scene);
    // Supply the casualty that the turn must reconcile back to the home base.
    let victim = state
        .mission
        .as_mut()
        .unwrap()
        .battle
        .units
        .iter_mut()
        .find(|u| u.own)
        .unwrap();
    victim.hp = 0;
    victim.own = false;
    let uid = victim.profile.clone().unwrap();
    state = state
        .mission_apply(&scene, &Command::Skip, wall + 3)
        .unwrap()
        .0;
    assert!(state.mission.as_ref().unwrap().battle.result.is_none());
    assert!(state.entities[&uid]["recoveryUntil"].is_number());
    state = state
        .mission_apply(&scene, &Command::Suspend, wall + 4)
        .unwrap()
        .0;
    assert_eq!(state.population(&scene), capacity);
    assert!(
        state
            .world_entities(&scene)
            .unwrap()
            .iter()
            .any(|e| e.uid == uid && e.archived["fallen"] == true)
    );
    assert!(state.begin_layout(&scene, &uid, true).is_ok());
    state.validate_mission(&scene).unwrap();
    let loss = state
        .actions
        .iter()
        .position(|a| a.uid == uid && a.kind == "mission_casualty")
        .unwrap();
    let deployment = state
        .actions
        .iter()
        .find(|a| a.uid == uid && a.kind == "mission_deploy")
        .unwrap();
    let mut duplicate = state.clone();
    duplicate.actions.push(state.actions[loss].clone());
    let mut early = state.clone();
    early.actions[loss].sequence = deployment.sequence;
    let mut other_opening = state.clone();
    other_opening.actions[loss].source.as_mut().unwrap().started += 1;
    for invalid in [duplicate, early, other_opening] {
        assert_eq!(
            invalid.validate_mission(&scene).unwrap_err(),
            "Invalid casualty receipt"
        );
    }
    let mut legacy = state.clone();
    legacy
        .entities
        .get_mut(&uid)
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("recoveryUntil");
    legacy.validate(&scene).unwrap();
    let migrated = online::Operation::Settle(online::Timer::UnitRecoveries)
        .apply(&legacy, &scene, (wall + 5) * 1000, || Ok(0))
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(
        migrated.entities[&uid]["recoveryUntil"],
        state.entities[&uid]["recoveryUntil"]
    );
}

fn checked_server_turn(scene: &Scene, source: &State, command: Command, wall: i64) -> State {
    let op = online::Operation::Mission(command);
    let (next, message) = op
        .apply_server_observed(source, scene, wall * 1000, || Ok(17), |_| {})
        .unwrap()
        .unwrap();
    let (full, expected) = op
        .apply(source, scene, wall * 1000, || Ok(17))
        .unwrap()
        .unwrap();
    assert_eq!(message, expected);
    assert_eq!(
        serde_json::to_value(&next).unwrap(),
        serde_json::to_value(full).unwrap()
    );
    assert_eq!(
        source.actions.common_prefix(&next.actions),
        source.actions.len()
    );
    next
}

#[test]
fn server_reports_mission_stages_in_commit_order_and_keeps_failures_unpublished() {
    use warzone_app_client::mission::TurnStage;

    let (mut scene, state) = fixture();
    let mission = raid(&scene, "Stages");
    online::install_raid(&mut scene, mission).unwrap();
    let observe = |source: &State, command, expected: &[&str]| {
        let mut stages = Vec::new();
        let result = online::Operation::Mission(command).apply_server_observed(
            source,
            &scene,
            1_800_000_004_000,
            || Ok(17),
            |stage| {
                stages.push(match stage {
                    TurnStage::Prepared => "prepared",
                    TurnStage::Applied => "applied",
                    TurnStage::Validated => "validated",
                })
            },
        );
        assert_eq!(stages, expected);
        result
    };
    let preview = observe(
        &state,
        Command::Open(online::RAID.into()),
        &["prepared", "applied", "validated"],
    )
    .unwrap()
    .unwrap()
    .0;
    let before = serde_json::to_value(&preview).unwrap();
    assert!(observe(&preview, Command::Start, &["prepared"]).is_err());
    assert_eq!(serde_json::to_value(&preview).unwrap(), before);
    let home = observe(&preview, Command::CancelPlacement, &["prepared"])
        .unwrap()
        .unwrap()
        .0;
    assert!(home.mission.is_none());
    assert_eq!(home.actions.last().unwrap().kind, "mission_cancel");

    let active = start(&scene, state, online::RAID);
    let paused = observe(&active, Command::Suspend, &["prepared"])
        .unwrap()
        .unwrap()
        .0;
    assert!(paused.mission_paused());
    let resumed = observe(&paused, Command::Resume(online::RAID.into()), &[])
        .unwrap()
        .unwrap()
        .0;
    assert!(!resumed.mission_paused());
    assert_eq!(resumed.actions.last().unwrap().kind, "mission_resume");
}

#[test]
fn battle_cans_consume_one_item_without_charging_or_advancing_a_turn() {
    use warzone_app_client::inventory::{FULL_ENERGY, SMALL_ENERGY, SMALL_REFILL};
    for name in [online::RAID, "mission_1"] {
        let (mut scene, mut state) = fixture();
        if name == online::RAID {
            let mission = raid(&scene, "Energy");
            online::install_raid(&mut scene, mission).unwrap();
        } else {
            // Skip campaign introductory dialogue.
            scene.interface = None;
            scene
                .combat
                .as_mut()
                .unwrap()
                .missions
                .get_mut(name)
                .unwrap()
                .triggers
                .clear();
        }
        state.inventory.insert(SMALL_ENERGY.to_string(), 1);
        state.inventory.insert(FULL_ENERGY.to_string(), 2);
        state.sync_preferences();
        let mut state = start(&scene, state, name);
        let now = state.last_action_time;
        let energy = state.energy(&scene, now);
        state.spend_energy(&scene, now, energy).unwrap();
        assert_eq!(state.energy(&scene, now), 0);
        assert!(state.use_energy_can(&scene, SMALL_ENERGY, now).is_err());
        let before = serde_json::to_value(&state.mission).unwrap();
        for (item, expected) in [
            (SMALL_ENERGY, SMALL_REFILL.min(state.max_energy(&scene))),
            (FULL_ENERGY, state.max_energy(&scene)),
        ] {
            let next = checked_server_turn(&scene, &state, Command::UseEnergyCan(item), now);
            assert_eq!(next.energy(&scene, now), expected);
            assert_eq!(next.resources, state.resources);
            assert_eq!(
                next.inventory[&item.to_string()],
                state.inventory[&item.to_string()] - 1
            );
            assert_eq!(next.actions.last().unwrap().kind, "energy_can_use");
            assert_eq!(serde_json::to_value(&next.mission).unwrap(), before);
            assert!(
                next.mission_apply(&scene, &Command::UseEnergyCan(item), now)
                    .is_err()
            );
            next.validate(&scene).unwrap();
        }
        let can = Command::UseEnergyCan(SMALL_ENERGY);
        let paused = state
            .mission_apply(&scene, &Command::Suspend, now + 1)
            .unwrap()
            .0;
        assert!(paused.mission_apply(&scene, &can, now + 2).is_err());
        if name == online::RAID {
            assert!(state.mission_apply(&scene, &can, now + 2700).is_err());
        }
    }
}

#[test]
fn server_mission_setup_matches_full_validation_on_every_map() {
    use warzone_app_client::mission::Deployment;
    let (mut scene, mut state) = fixture();
    let mission = raid(&scene, "Deployment checks");
    online::install_raid(&mut scene, mission).unwrap();
    let config = scene.combat.as_ref().unwrap();
    let wall = 1_800_000_000;
    for (name, mission) in &config.missions {
        if name == "tutorial_mission" {
            continue; // Scripted landings are checked separately below.
        }
        state
            .systems
            .as_mut()
            .unwrap()
            .set(format!("MissionUnlock-{}", mission.mission_id), 1);
        let mut board = checked_server_turn(&scene, &state, Command::Open(name.clone()), wall);
        let dialogue = |mut board: State| {
            for _ in 0..100 {
                let b = &board.mission.as_ref().unwrap().battle;
                let command = if b.story.as_ref().is_some_and(|s| s.message.is_some()) {
                    Command::AdvanceDialogue
                } else if b.pvp_message(config).is_some() {
                    Command::PvpDialogue
                } else {
                    return board;
                };
                board = checked_server_turn(&scene, &board, command, wall);
            }
            panic!("Dialogue did not finish in {name}")
        };
        board = dialogue(board);
        let b = &board.mission.as_ref().unwrap().battle;
        let id = b.roster[0].type_id;
        let cell = mission
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .find(|&p| b.placement_cell(config, p, id).is_some())
            .unwrap_or_else(|| panic!("No landing in {name}"));
        board
            .edit_deployment(&scene, &[Deployment::Place(cell, id)])
            .unwrap();
        let battle = checked_server_turn(&scene, &board, Command::Start, wall);
        dialogue(battle).validate(&scene).unwrap();
    }
}

#[test]
fn campaign_draft_is_atomic_and_replays_against_the_unedited_online_board() {
    use warzone_app_client::{
        mission::{Deployment, MAX_DEPLOYMENT_EDITS},
        online::Operation,
        online_delta::StateDelta,
    };
    let (scene, state) = fixture();
    let now = 1_800_000_000;
    let turn = |source: &State, command, wall| checked_server_turn(&scene, source, command, wall);
    let dialogue = |mut state: State| {
        while state
            .mission
            .as_ref()
            .unwrap()
            .battle
            .story
            .as_ref()
            .is_some_and(|s| s.message.is_some())
        {
            state = turn(&state, Command::AdvanceDialogue, now + 1);
        }
        state
    };
    let original = turn(&state, Command::Open("mission_1".into()), now);
    let mut invalid = original.clone();
    invalid.actions.last_mut().unwrap().recipe += 1;
    assert!(
        Operation::Mission(Command::AdvanceDialogue)
            .apply_server_observed(&invalid, &scene, (now + 1) * 1000, || Ok(17), |_| {})
            .unwrap_err()
            .contains("Invalid mission start receipt")
    );
    let original = dialogue(original);
    let b = &original.mission.as_ref().unwrap().battle;
    let id = b.roster[0].type_id;
    let config = scene.combat.as_ref().unwrap();
    let mut cells = config.missions["mission_1"]
        .zones
        .iter()
        .filter(|z| z.kind == 2)
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .filter(|&p| b.placement_cell(config, p, id).is_some());
    let first = cells.next().unwrap();
    let last = cells.next().unwrap();
    let mut preview = original.clone();
    let place = Deployment::Place(first, id);
    assert!(
        preview
            .edit_deployment(&scene, &[place.clone(), place.clone()])
            .is_err()
    );
    assert!(
        preview
            .edit_deployment(&scene, &vec![place.clone(); MAX_DEPLOYMENT_EDITS + 1])
            .is_err()
    );
    assert_eq!(
        preview.mission.as_ref().unwrap().battle.available(id),
        b.available(id)
    );
    let edits = [
        place,
        Deployment::Reposition("player_1".into(), last),
        Deployment::Unplace("player_1".into()),
        Deployment::Place(last, id),
    ];
    for edit in &edits {
        preview
            .edit_deployment(&scene, std::slice::from_ref(edit))
            .unwrap();
    }
    assert_eq!(preview.revision, original.revision);
    assert_eq!(preview.actions.len(), original.actions.len());
    let mut server = original.clone();
    server.edit_deployment(&scene, &edits).unwrap();
    assert_eq!(
        serde_json::to_value(&server.mission).unwrap(),
        serde_json::to_value(&preview.mission).unwrap()
    );
    let started = turn(&server, Command::Start, now + 1);
    let reservation = started
        .actions
        .iter()
        .find(|a| a.kind == "mission_deploy")
        .unwrap();
    let mut reused = server.clone();
    reused.actions.push(reservation.clone());
    reused.revision = reservation.sequence;
    assert!(
        Operation::Mission(Command::Start)
            .apply_server_observed(&reused, &scene, (now + 1) * 1000, || Ok(17), |_| {})
            .unwrap_err()
            .contains("Invalid native mission reservation receipt")
    );
    let mut wounded = server.clone();
    wounded.entities.get_mut(&reservation.uid).unwrap()["isDeleted"] = true.into();
    assert!(
        Operation::Mission(Command::Start)
            .apply_server_observed(&wounded, &scene, (now + 1) * 1000, || Ok(17), |_| {})
            .unwrap_err()
            .contains("Отряд уже недоступен")
    );
    let mut replica = StateDelta::between(&original, &started)
        .unwrap()
        .apply(&original)
        .unwrap();
    assert_eq!(
        replica
            .actions
            .iter()
            .filter(|a| a.kind == "mission_deploy")
            .count(),
        1
    );
    assert!(replica.edit_deployment(&scene, &edits).is_err());
    assert_eq!(replica.mission.as_ref().unwrap().battle.phase, "battle");
    replica.validate(&scene).unwrap();
    let replica = dialogue(replica);
    let before = replica.mission.as_ref().unwrap().battle.units.clone();
    let view = replica.mission_scene(&scene).unwrap();
    let after = turn(&replica, Command::Skip, now + 1);
    after.validate(&scene).unwrap();
    let incremental = after.update_mission_scene(&scene, &view, &before).unwrap();
    let full = after.mission_scene(&scene).unwrap();
    assert_eq!(
        serde_json::to_value(&incremental.entities).unwrap(),
        serde_json::to_value(&full.entities).unwrap()
    );
}

#[test]
fn tutorial_draft_advances_both_scripted_landings_before_start() {
    use warzone_app_client::{battle::TutorialCommand, mission::Deployment};
    let (scene, state) = fixture();
    let now = 1_800_000_000;
    let mut board = checked_server_turn(
        &scene,
        &state,
        Command::Open("tutorial_mission".into()),
        now,
    );
    let c = scene.combat.as_ref().unwrap();
    while board.mission.as_ref().unwrap().battle.tutorial_id(c) != 2 {
        board = checked_server_turn(
            &scene,
            &board,
            Command::Tutorial(TutorialCommand::Okay),
            now,
        );
    }
    let edits = [2, 3].map(|step| {
        Deployment::Place(
            c.tutorial_steps
                .iter()
                .find(|s| s.id == step)
                .unwrap()
                .point(),
            2001,
        )
    });
    board.edit_deployment(&scene, &edits).unwrap();
    assert_eq!(board.mission.as_ref().unwrap().battle.tutorial_id(c), 4);
    let battle = checked_server_turn(&scene, &board, Command::Start, now);
    assert_eq!(
        battle
            .actions
            .iter()
            .filter(|a| a.kind == "mission_deploy")
            .count(),
        2
    );
    battle.validate(&scene).unwrap();
}

#[test]
fn mission_dialogue_draws_directly_until_dismissed_and_keeps_input_timing() {
    use warzone_app_client::{interface_story, story};
    let (scene, state) = fixture();
    let now = 1_800_000_000;
    let state = state
        .mission_apply(&scene, &Command::Open("mission_1".into()), now)
        .unwrap()
        .0;
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut playback = interface_story::Playback::default();
    playback.observe(&scene, &state, true, 0.);
    let (key, text) = story::current(&scene, &state).unwrap();
    assert!(
        key.to_ascii_lowercase()
            .starts_with("#mission_5004_landing")
    );
    let mut opacity = Vec::new();
    for seconds in [0.1, 0.7, 1.65] {
        let mut view = interface::View::default();
        interface_story::add(&mut view, &scene, &state, &camera).unwrap();
        playback.apply(&mut view, &camera, seconds);
        assert!(view.draw_direct);
        assert_eq!(playback.input_ready(seconds), seconds >= 0.66);
        assert_eq!(!view.hits.is_empty(), seconds >= 0.66);
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == "hint_txt" && d.node.text == text)
        );
        opacity.push(
            view.draws
                .iter()
                .find(|d| d.node.id == "tap_txt")
                .unwrap()
                .opacity,
        );
    }
    assert_eq!(opacity[0], 0);
    assert!(opacity[1] > opacity[2] && opacity[2] > 0);
    let next = state
        .mission_apply(&scene, &Command::AdvanceDialogue, now + 2)
        .unwrap()
        .0;
    playback.observe(&scene, &next, true, 2.);
    let mut view = interface::View::default();
    playback.apply(&mut view, &camera, 2.);
    assert!(!view.draw_direct);
}

#[test]
fn dialogue_keys_keep_numeric_order_legacy_aliases_and_unicode() {
    use warzone_app_client::{battle::StoryMessage, story};
    let (mut scene, _) = fixture();
    let language = &mut scene.progression.as_mut().unwrap().language;
    for key in ["#Test_10", "#test_2", "#TEST_2", "#Test", "#Совет_5"] {
        language.insert(key.into(), key.into());
    }
    let message: StoryMessage =
        serde_json::from_value(serde_json::json!({"mask":"#teSt","phrase":0,"trigger":0})).unwrap();
    assert_eq!(
        story::message_keys(&scene, &message),
        ["#TEST_2", "#test_2", "#Test_10"]
    );
    assert_eq!(story::phrase_keys(&scene, "#TEST"), ["#TEST_2", "#Test_10"]);
    assert_eq!(story::phrase_keys(&scene, "#совет"), ["#Совет_5"]);
    assert_eq!(
        story::phrase_keys(&scene, "#missing_mask"),
        ["#missing_mask"]
    );
}

#[test]
fn gameplay_only_pack_matches_full_client_through_deployment_turn_and_reload() {
    let source = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let (mut client, state) = fixture();
    let dir = std::env::temp_dir().join(format!(
        "warzone-rules-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let bytes = std::fs::read(source.join("scene.json")).unwrap();
    std::fs::write(dir.join("scene.json"), &bytes).unwrap();
    std::fs::write(dir.join("ambient.json"), b"broken").unwrap();
    let result = Scene::load_gameplay(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    let (mut api, seed) = result.unwrap();
    assert_eq!(seed, warzone_app_client::save::digest(&bytes));
    assert!(api.hud.is_none() && api.audio.is_none() && api.interface.is_none());
    assert!(api.textures.is_empty() && api.combat.as_ref().unwrap().animations.is_empty());
    let full_size = serde_json::to_vec(&client).unwrap().len();
    let api_size = serde_json::to_vec(&api).unwrap().len();
    eprintln!("serialized full scene {full_size} bytes, gameplay scene {api_size} bytes");
    assert!(api_size < full_size);
    let initial = State::seed(&api, seed.clone()).unwrap();
    let original = State::seed(&client, seed).unwrap();
    assert_eq!(
        serde_json::to_value(&initial).unwrap(),
        serde_json::to_value(&original).unwrap()
    );
    client.select_language(1).unwrap();
    api.select_language(1).unwrap();
    // BeginPlaceUnits runs both scripted enemy orders and dialogue. Removing
    // graphics from the API must not skip the triggers or block deployment.
    let open = |scene: &Scene| {
        checked_server_turn(
            scene,
            &state,
            Command::Open("mission_1".into()),
            1_800_000_000,
        )
    };
    let preview = open(&client);
    let remote = open(&api);
    let dialogue = warzone_app_client::story::current(&client, &preview).unwrap();
    assert_eq!(
        warzone_app_client::story::current(&api, &remote),
        Some(dialogue)
    );
    assert_eq!(
        serde_json::to_value(preview).unwrap(),
        serde_json::to_value(remote).unwrap()
    );
    let campaign = start(&api, state.clone(), "mission_1");
    let original = start(&client, state.clone(), "mission_1");
    assert_eq!(
        serde_json::to_value(&campaign).unwrap(),
        serde_json::to_value(original).unwrap()
    );
    let mut legacy = campaign;
    legacy.mission.as_mut().unwrap().battle.story = None;
    let saved = checked_server_turn(&api, &legacy, Command::Suspend, 1_800_000_003);
    let resumed = checked_server_turn(
        &client,
        &saved,
        Command::Resume("mission_1".into()),
        1_800_000_004,
    );
    assert!(resumed.mission.unwrap().battle.story.is_none());

    let mut random = 0u32;
    let granted = state
        .grant_test_zombie_pair(&api, 1_800_000_000, || {
            random += 1;
            Ok(random)
        })
        .unwrap()
        .unwrap();
    granted.validate(&client).unwrap();
    let visit = |scene: &Scene| {
        serde_json::to_value(
            online::BaseVisit::snapshot(scene, &granted, "Parity".into(), 1_800_000_001).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(visit(&client), visit(&api));
    assert_eq!(
        client.world.as_ref().unwrap().working.len(),
        api.world.as_ref().unwrap().working.len()
    );
    let mission = raid(&client, "Parity");
    online::install_raid(&mut client, mission.clone()).unwrap();
    online::install_raid(&mut api, mission).unwrap();
    for scene in [&client, &api] {
        assert!(
            scene
                .shop
                .as_ref()
                .unwrap()
                .items
                .contains_key(&online::ZOMBIE)
        );
    }
    let mut first = start(&client, state.clone(), online::RAID);
    let mut second = start(&api, state, online::RAID);
    for cmd in [Command::Skip, Command::Surrender] {
        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            serde_json::to_value(&second).unwrap()
        );
        second.validate(&client).unwrap();
        first.validate(&api).unwrap();
        if first.mission.as_ref().unwrap().battle.result.is_some() {
            break;
        }
        let apply = |s: &State, scene: &Scene| {
            s.mission_apply_with_entropy(scene, &cmd, 1_800_000_004, || Ok(23))
                .unwrap()
                .0
        };
        first = apply(&first, &client);
        second = apply(&second, &api);
    }
    let loaded: State = serde_json::from_slice(&serde_json::to_vec(&second).unwrap()).unwrap();
    loaded.validate(&client).unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        serde_json::to_value(loaded).unwrap()
    );
}
