use std::{path::Path, sync::OnceLock};
use warzone_app_client::{
    Camera, Scene,
    interface::{Action, inventory},
    inventory::{FULL_ENERGY, SMALL_ENERGY},
    online::Operation,
    production::State,
};

const NOW: i64 = 1_800_000_000;

fn fixture() -> (&'static Scene, State) {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    let scene = SCENE.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    });
    let mut state = State::seed(scene, "test-energy".into()).unwrap();
    state.resources.insert("level".into(), 20);
    state.resources.insert("exp".into(), 20_337);
    state.inventory.insert(FULL_ENERGY.to_string(), 2);
    state.inventory.insert(SMALL_ENERGY.to_string(), 1);
    state
        .systems
        .as_mut()
        .unwrap()
        .set("energyTime".into(), NOW - 1);
    state.sync_preferences();
    (scene, state)
}

#[test]
fn small_can_keeps_the_partial_recharge_tick_and_consumes_one_on_the_server() {
    let (scene, mut state) = fixture();
    state.spend_energy(scene, NOW, 50).unwrap();
    let at = NOW + 7;
    let operation: Operation = serde_json::from_str(r#"{"UseEnergyCan":4008}"#).unwrap();
    let (next, _) = operation
        .apply_server_observed(&state, scene, at * 1000, || panic!(), |_| {})
        .unwrap()
        .unwrap();
    assert_eq!(next.energy(scene, at), state.energy(scene, at) + 30);
    assert_eq!(
        next.energy_next_seconds(scene, at),
        state.energy_next_seconds(scene, at)
    );
    assert_eq!(next.revision, state.revision + 1);
    assert_eq!(next.resources, state.resources);
    assert_eq!(next.inventory["4008"], 0);
    assert_eq!(next.inventory["4000"], 2);
    assert_eq!(
        next.systems.as_ref().unwrap().preferences["specialItems"]["4008"],
        0
    );
    let receipt = next.actions.last().unwrap();
    assert_eq!(receipt.kind, "energy_can_use");
    assert_eq!(receipt.gains["energy"], 30);
    assert!(
        operation
            .apply(&next, scene, at * 1000, || panic!())
            .is_err()
    );
    let saved: State = serde_json::from_slice(&serde_json::to_vec(&next).unwrap()).unwrap();
    saved.validate(scene).unwrap();
    assert_eq!(saved.energy(scene, at), next.energy(scene, at));
}

#[test]
fn cans_cannot_overfill_or_charge_the_player_and_reject_invalid_items() {
    let (scene, mut state) = fixture();
    for id in [FULL_ENERGY, SMALL_ENERGY] {
        assert!(state.use_energy_can(scene, id, NOW).is_err());
    }
    state.spend_energy(scene, NOW, 7).unwrap();
    state.inventory.insert("4801".into(), 1);
    assert!(state.use_energy_can(scene, 4801, NOW).is_err());
    let (small, _) = state.use_energy_can(scene, SMALL_ENERGY, NOW).unwrap();
    assert_eq!(small.energy(scene, NOW), state.max_energy(scene));
    assert_eq!(small.actions.last().unwrap().gains["energy"], 7);
    state.spend_energy(scene, NOW, 90).unwrap();
    let (mut full, _) = state.use_energy_can(scene, FULL_ENERGY, NOW).unwrap();
    assert_eq!(full.energy(scene, NOW), state.max_energy(scene));
    assert_eq!(full.inventory["4000"], 1);
    assert_eq!(full.resources, state.resources);
    assert!(full.use_energy_can(scene, FULL_ENERGY, NOW).is_err());
    full.spend_energy(scene, NOW, 1).unwrap();
    assert!(full.use_energy_can(scene, FULL_ENERGY, NOW - 1).is_err());
    let (last, _) = full.use_energy_can(scene, FULL_ENERGY, NOW).unwrap();
    assert_eq!(last.inventory["4000"], 0);
}

#[test]
fn inventory_has_distinct_localized_energy_cards_and_room_for_all_other_consumables() {
    let (scene, mut state) = fixture();
    for id in (4801..=4809).chain(4579..=4582) {
        state.inventory.insert(id.to_string(), 1);
    }
    let camera = Camera {
        width: 844,
        height: 390,
        x: 0.,
        y: 0.,
        zoom: 1.,
    };
    for (language, names) in [
        (1, ["Полная энергия", "+30 энергии"]),
        (0, ["Full energy", "+30 energy"]),
    ] {
        state
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), language);
        let view = inventory::build(scene, &state, &camera, 1);
        for name in names {
            assert!(
                view.draws
                    .iter()
                    .any(|d| d.node.id == "name_txt" && d.node.text == name)
            );
        }
        let icons = view
            .draws
            .iter()
            .filter(|d| d.node.id == "inventory_icon")
            .take(2)
            .collect::<Vec<_>>();
        let art = &scene.interface.as_ref().unwrap().inventory_art;
        if art.contains_key("energy_full") {
            assert_eq!(icons[0].node.texture, art["energy_full"]);
            assert_eq!(icons[1].node.texture, art["energy_small"]);
            assert_ne!(icons[0].node.texture, icons[1].node.texture);
        }
        let next = inventory::build_page(scene, &state, &camera, 1, 1);
        for (page, filled) in [(&view, 8), (&next, 7)] {
            let cards: Vec<_> = page
                .draws
                .iter()
                .filter(|d| matches!(d.node.id.as_str(), "inventory_slot" | "empty"))
                .collect();
            assert_eq!(cards.len(), 8);
            assert_eq!(
                cards
                    .iter()
                    .filter(|d| d.node.id == "inventory_slot")
                    .count(),
                filled
            );
            for (i, card) in cards.iter().enumerate() {
                let [x, y, w, h] = card.node.rect;
                assert_eq!(x, cards[i % 4].node.rect[0]);
                assert_eq!(y, cards[i / 4 * 4].node.rect[1]);
                assert!((w / h - 156. / 236.).abs() < 0.001);
            }
            assert_eq!(
                page.hits
                    .iter()
                    .filter(|hit| matches!(hit.action, Action::InventoryPage(_)))
                    .count(),
                1
            );
        }
        for (view, action) in [
            (&view, Action::UseEnergyCan(FULL_ENERGY)),
            (&view, Action::UseEnergyCan(SMALL_ENERGY)),
            (&view, Action::InventoryPage(1)),
            (&next, Action::InventoryPage(0)),
            (&next, Action::Truce(4582, true)),
        ] {
            let [x, y, w, h] = view
                .hits
                .iter()
                .find(|hit| hit.action == action)
                .unwrap()
                .rect;
            assert_eq!(
                view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(action)
            );
        }
    }
}

#[test]
fn league_cans_stack_from_empty_without_changing_energy_or_old_prizes() {
    use warzone_app_client::online::{reward_schedule, season_reward};
    let (scene, mut state) = fixture();
    state.spend_energy(scene, NOW, 30).unwrap();
    let energy = state.energy(scene, NOW);
    state.inventory.remove("4000");
    state.sync_preferences();
    for version in 1..=9 {
        let week = reward_schedule(version).unwrap();
        for (league, rank, small, full) in [
            (0, 1, 0, 0),
            (1, 50, 1, 0),
            (1, 51, 0, 0),
            (2, 50, 0, 1),
            (2, 51, i64::from(version < 8), i64::from(version >= 8)),
            (2, 100, i64::from(version < 8), i64::from(version >= 8)),
            (3, 50, 0, 3),
            (3, 51, 0, 3),
        ] {
            let prize = season_reward(week, league, rank);
            let cans = (prize.small_cans, prize.full_cans);
            assert_eq!(cans, if version < 6 { (0, 0) } else { (small, full) });
        }
    }
    for (week, expected) in [(6, 3), (7, 6)] {
        let prize = season_reward(reward_schedule(week).unwrap(), 3, 51);
        assert_eq!(state.grant_league_prize(scene, NOW, prize).unwrap(), prize);
        state.sync_preferences();
        assert_eq!(state.inventory["4000"], expected);
        assert_eq!(
            state.systems.as_ref().unwrap().preferences["specialItems"]["4000"],
            expected
        );
        assert_eq!(state.energy(scene, NOW), energy);
        state.validate(scene).unwrap();
    }
}

#[test]
fn league_panels_and_award_show_the_same_gold_can_count() {
    use warzone_app_client::{interface::View, interface_leagues, interface_levelup, online};
    let (scene, mut state) = fixture();
    let version = online::ACTIVE_REWARD_VERSION;
    state
        .systems
        .as_mut()
        .unwrap()
        .set("pvpRewardVersion".into(), version);
    let camera = Camera {
        width: 844,
        height: 390,
        x: 0.,
        y: 0.,
        zoom: 1.,
    };
    let mut tab = View::default();
    interface_leagues::build(&mut tab, scene, &state, &camera, 3, Some((&[], 0.))).unwrap();
    assert_eq!(
        tab.draws
            .iter()
            .filter(|d| d.node.id == "league_energy_count" && d.node.text == "×3")
            .count(),
        2
    );
    let full = &tab
        .draws
        .iter()
        .find(|d| d.node.id == "league_energy_icon")
        .unwrap()
        .node
        .texture;
    let mut silver = View::default();
    interface_leagues::build(&mut silver, scene, &state, &camera, 2, Some((&[], 0.))).unwrap();
    assert_eq!(
        silver
            .draws
            .iter()
            .filter(|d| d.node.id == "league_energy_icon" && &d.node.texture == full)
            .count(),
        2
    );
    assert_eq!(
        silver
            .draws
            .iter()
            .filter(|d| d.node.id == "league_energy_count" && d.node.text == "×1")
            .count(),
        2
    );
    let notice = online::LeagueNotice {
        id: 1,
        league: 3,
        rank: 50,
        reward: online::season_reward(online::reward_schedule(version).unwrap(), 3, 50),
        new_year: false,
        land_compensation: None,
    };
    for language in [0, 1] {
        let mut popup = View::default();
        interface_levelup::build_league_award(
            &mut popup, scene, &camera, &notice, language, false, 3.,
        )
        .unwrap();
        assert!(popup.draws.iter().any(|d| d.node.id == "season_energy"));
        assert!(
            popup
                .draws
                .iter()
                .any(|d| d.node.id == "season_reward_value" && d.node.text.starts_with("×3 "))
        );
    }
}
