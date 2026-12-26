use std::{fs, path::Path};
use warzone_app_client::{
    Camera, Scene, hud, interface::View, interface_windows, production::State,
};

fn check_dialog_icons(scene: &Scene) {
    let ui = scene.interface.as_ref().unwrap();
    let check = |name: &str, positions: &[usize]| {
        for &index in positions {
            let node = &ui.symbols[name].nodes[index];
            let image = &scene.textures[&node.texture];
            assert_eq!(
                [image.width as f64, image.height as f64],
                [4. * node.rect[2], 4. * node.rect[3]],
                "{name} icon {index}"
            );
        }
    };
    for symbol in ["quest_complete", "quests_bottom"] {
        check(symbol, &[1, 3, 5, 7, 10]);
    }
    check("battle_result", &[17, 28, 32, 37]);
    check("research_unit", &[57, 58, 59, 60]);
    check("training_item_locked", &[7, 8, 9, 10]);
    check("training_item_normal", &[9, 10, 11, 12]);
    check("training_item_real_money", &[9, 10, 11, 12]);
    check("shop_item_normal", &[17, 18, 19, 20]);
    check("shop_item_locked", &[9, 10, 11, 12]);
}

fn check_lab_cards(scene: &Scene, density: u32) {
    let ui = scene.interface.as_ref().unwrap();
    let mut state = State::seed(scene, "lab-icons".into()).unwrap();
    state
        .entities
        .insert("lab".into(), serde_json::json!({"type": 1038, "state": 3}));
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut view = View::default();
    assert!(interface_windows::workshop(
        &mut view, scene, &state, &camera, "lab", 0., 0,
    ));
    let scale = hud::scale(&camera);
    for id in 4801..=4806 {
        let texture = &ui.resource_icons[&id];
        let image = &scene.textures[texture];
        assert_eq!([image.width, image.height], [100 * density, 75 * density]);
        let draw = view
            .draws
            .iter()
            .find(|draw| draw.node.id == format!("source_lab_thumb:{id}"))
            .unwrap();
        assert_eq!(&draw.node.texture, texture);
        assert_eq!(draw.node.rect[2..], [100. * scale, 75. * scale]);
        assert!(draw.clip.is_some());
    }
}

#[test]
fn flash_icons_keep_their_registration_and_quest_targets_in_english() {
    let pack = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let build: serde_json::Value =
        serde_json::from_slice(&fs::read(pack.join("build.json")).unwrap()).unwrap();
    let mut scene = Scene::load(&pack).unwrap();
    let Some(inputs) = build["flash"].as_object() else {
        check_lab_cards(&scene, 2);
        return;
    };
    let check = |scene: &Scene| {
        let ui = scene.interface.as_ref().unwrap();
        if inputs.contains_key("bc_gui_icons_000_main.swf") {
            check_dialog_icons(scene);
            check_lab_cards(scene, 4);
        } else {
            check_lab_cards(scene, 2);
        }
        if inputs.contains_key("bc_gui_icons_004_ranks.swf")
            || inputs.contains_key("bc_gui_050_rank_icons.swf")
        {
            for i in 1..=19 {
                let badge = &ui.symbols[&format!("pvp_rank_{i}")];
                assert_eq!(badge.nodes.len(), 1);
                let node = &badge.nodes[0];
                assert_eq!(
                    scene.textures[&node.texture].width as f64,
                    4. * node.rect[2]
                );
            }
            assert!(
                ui.symbols["pvp_rank_grade_1"].nodes[0]
                    .texture
                    .ends_with("bc_gui_050_level1.png")
            );
        }
        if inputs.contains_key("bc_gui_icons_011_custom_quest.swf") {
            let research = &ui.quest_symbols[&ui.quest_icons[&21]];
            let upgrade = &ui.quest_symbols[&ui.quest_icons[&131]];
            assert_eq!(research.size, upgrade.size);
            assert_eq!(research.nodes[0].rect, upgrade.nodes[0].rect);
            assert_ne!(research.nodes[0].texture, upgrade.nodes[0].texture);
            assert_ne!(ui.quest_icons[&22], ui.quest_icons[&134]);
        }
        if inputs.contains_key("bc_gui_icons_005_abilities.swf") {
            let knife = &ui.symbols["unit_ability_knife"].nodes[0];
            assert_eq!(knife.rect[3], 17.);
            assert_eq!(scene.textures[&knife.texture].height, 68);
        }
    };
    check(&scene);
    scene.select_language(0).unwrap();
    check(&scene);
}

fn vehicle_scene() -> Scene {
    let mut scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    // Old IPA-only packs have no vehicle art. Supply a fixture for the layout.
    let symbols = &mut scene.interface.as_mut().unwrap().symbols;
    for name in ["maneuver", "piercing"] {
        let template = symbols["unit_ability_armor"].clone();
        symbols
            .entry(format!("unit_ability_{name}"))
            .or_insert(template);
    }
    scene
}

#[test]
fn vehicle_skills_share_card_clips_at_desktop_and_phone_scales() {
    let scene = vehicle_scene();
    let mut state = State::seed(&scene, "ability-cards".into()).unwrap();
    for (name, id) in [("factory", 1006), ("research", 1020)] {
        state
            .entities
            .insert(name.into(), serde_json::json!({"type":id, "state":3}));
    }
    for (width, height) in [(844, 390), (1920, 1080)] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height,
        };
        let scale = hud::scale(&camera);
        for screen in ["factory", "academy"] {
            let mut view = View::default();
            assert!(match screen {
                "factory" => interface_windows::workshop(
                    &mut view, &scene, &state, &camera, "factory", 0., 0
                ),
                _ => warzone_app_client::interface_upgrades::build(
                    &mut view, &scene, &state, &camera, None, None, false, 0.
                ),
            });
            let expected_clip = view
                .draws
                .iter()
                .find(|d| d.node.id == "unit_2009" || d.node.id == "source_upgrade_thumbnail")
                .expect(screen)
                .clip;
            assert!(expected_clip.is_some());
            for (name, side) in [("maneuver", 18.), ("piercing", 20.)] {
                let badge = view
                    .draws
                    .iter()
                    .find(|d| d.node.id == format!("vehicle_skill_{name}"))
                    .expect(screen);
                let size = side * scale;
                assert_eq!(badge.node.rect[2..], [size, size]);
                assert_eq!(badge.clip, expected_clip, "{screen} at {scale}x");
            }
        }
        let choices = interface_windows::RESEARCH_ORDER
            .iter()
            .enumerate()
            .filter(|(_, key)| {
                matches!(
                    scene.research.as_ref().unwrap().items[*key].unit,
                    2009 | 2011
                )
            })
            .map(|(index, _)| Some(index))
            .collect::<Vec<_>>();
        assert_eq!(choices.len(), 2);
        for choice in [None].into_iter().chain(choices) {
            let mut view = View::default();
            assert!(interface_windows::research(
                &mut view, &scene, &state, &camera, "research", choice, 0
            ));
            assert!(
                !view
                    .draws
                    .iter()
                    .any(|d| d.node.id.starts_with("vehicle_skill_"))
            );
        }
    }
}

#[test]
fn replay_tooltips_show_the_saved_skills_and_preserve_tank_armour() {
    use warzone_app_client::{battle::Battle, interface_unit_health::full_for_battle};
    let scene = vehicle_scene();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let battle = Battle::new(scene.combat.as_ref().unwrap(), "mission_1", vec![]).unwrap();
    let mut wire = serde_json::to_value(&battle).unwrap();
    wire.as_object_mut().unwrap().remove("vehicle_skills");
    let old: Battle = serde_json::from_value(wire).unwrap();
    for (id, ability, base_rows) in [(2009, 0, 0), (2011, 7, 1)] {
        let mut unit = battle.units[0].clone();
        unit.kind = "unit".into();
        unit.id = id;
        unit.ability = ability;
        for (b, rows) in [(&old, base_rows), (&battle, base_rows + 1)] {
            let mut view = View::default();
            full_for_battle(&mut view, &scene, &camera, [500., 380.], &unit, 8., b).unwrap();
            assert_eq!(
                view.draws
                    .iter()
                    .filter(|d| d.node.id == "icon_ability")
                    .count(),
                rows
            );
        }
    }
}
