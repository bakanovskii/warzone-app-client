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
