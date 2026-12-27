use super::*;
use std::{path::Path, sync::OnceLock};

fn fixture() -> (&'static Scene, State) {
    static PACK: OnceLock<Scene> = OnceLock::new();
    let scene = PACK.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    });
    (scene, State::seed(scene, "quest-progress".into()).unwrap())
}

#[test]
fn saved_raid_progress_at_99_does_not_skip_the_fuel_goal() {
    let (scene, mut state) = fixture();
    let config = scene.progression.as_ref().unwrap();
    let quest = config.quests.iter().find(|q| q.id == 94).unwrap();
    let s = state.systems.as_mut().unwrap();
    for parent in &quest.parents {
        s.set(format!("QST-{parent}"), 1);
    }
    assert!(s.parent_ready(quest));
    s.pvp_resource(config, "playMoney", 30000).unwrap();
    s.pvp_resource(config, "fuel", 98).unwrap();
    assert_eq!(state.exercise_progress(scene, quest, 1), (98, false));
    state
        .systems
        .as_mut()
        .unwrap()
        .pvp_resource(config, "fuel", 1)
        .unwrap();
    let raw = serde_json::to_value(&state).unwrap();
    let mut restored: State = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(restored.exercise_progress(scene, quest, 1), (99, false));
    assert!(!restored.quest_ready(scene, quest));
    assert!(
        restored
            .claim_quest(scene, quest.id, 1_800_000_000)
            .is_err()
    );
    assert_eq!(serde_json::to_value(&restored).unwrap(), raw);
    for (add, total) in [(1, 100), (399, 499), (1, 500)] {
        restored
            .systems
            .as_mut()
            .unwrap()
            .pvp_resource(config, "fuel", add)
            .unwrap();
        assert_eq!(
            restored.exercise_progress(scene, quest, 1),
            (total, total >= 500)
        );
        assert_eq!(restored.quest_ready(scene, quest), total >= 500);
    }

    // Do not reopen an objective that was already paid by a previous build.
    let s = state.systems.as_mut().unwrap();
    s.set("QST-94".into(), 99);
    assert!(!state.active_quests(scene).iter().any(|q| q.id == 94));
    assert!(state.claim_quest(scene, 94, 1_800_000_000).is_err());
}

#[test]
fn production_resources_continue_counting_through_99() {
    let (scene, mut state) = fixture();
    let config = scene.progression.as_ref().unwrap();
    for (id, resource) in [(114, "playMoney"), (116, "iron"), (118, "fuel")] {
        let q = config.quests.iter().find(|q| q.id == id).unwrap();
        let goal = &q.exercises[0];
        let recipe = goal.recipes.as_ref().unwrap()[0];
        let systems = state.systems.as_mut().unwrap();
        systems.set(format!("QST-{}", q.parents[0]), 1);
        systems
            .production_resource(config, recipe, resource, 99)
            .unwrap();
        assert_eq!(
            state.exercise_progress(scene, q, 0),
            (99, false),
            "{resource}"
        );
        state
            .systems
            .as_mut()
            .unwrap()
            .production_resource(config, recipe, resource, goal.value - 99)
            .unwrap();
        assert_eq!(state.exercise_progress(scene, q, 0), (goal.value, true));
    }
}

#[test]
fn mixed_mine_receipts_only_credit_iron_on_collection_and_legacy_replay() {
    let (scene, mut base) = fixture();
    let mut scene = scene.clone();
    let config = scene.progression.as_mut().unwrap();
    for parent in [115, 118] {
        config
            .seed_preferences
            .insert(format!("QST-{parent}"), 1.into());
    }
    base.systems = None;
    let gains = BTreeMap::from([
        ("iron".into(), 10),
        ("playMoney".into(), 50),
        ("fuel".into(), 7),
        ("item:4807".into(), 1),
    ]);
    let check = |state: &State| {
        let systems = state.systems.as_ref().unwrap();
        assert_eq!(
            systems.preferences["achievements"]["produce_items"]["progress"],
            0
        );
        for id in [116, 119] {
            assert_eq!(systems.counter(id, 0), 10, "quest {id}");
        }
    };
    for recipe in [1000, 1020] {
        for kind in ["collect", "gather_collect"] {
            let mut state = base.clone();
            state.initialize_systems(&scene).unwrap();
            state
                .production_progress(&scene, kind, recipe, 30, &gains)
                .unwrap();
            check(&state);
        }
        let mut legacy = base.clone();
        legacy.revision = 1;
        legacy.actions.push(crate::production::Action {
            rules: None,
            shop: None,
            source: None,
            sequence: 1,
            at: 1,
            at_ms: None,
            uid: "mine".into(),
            recipe,
            kind: EventKind::Collect.into(),
            gains: gains.clone(),
            entropy: vec![],
            quest_events_pending: vec![(4, recipe)],
        });
        assert!(legacy.initialize_systems(&scene).unwrap());
        check(&legacy);
        let mut saved: State =
            serde_json::from_slice(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(!saved.initialize_systems(&scene).unwrap());
        check(&saved);
    }
}

#[test]
fn accumulated_quantities_and_original_completion_flags_remain_distinct() {
    let (scene, mut state) = fixture();
    let config = scene.progression.as_ref().unwrap();
    let mut quest = config.quests.iter().find(|q| q.id == 6).unwrap().clone();
    quest.exercises.truncate(1);
    quest.exercises[0].value = 100;
    state.systems.as_mut().unwrap().set("Q6T0".into(), 99);
    for kind in [
        "collect_playmoney",
        "collect_fuel",
        "collect_iron",
        "collect_pvp_playmoney",
        "collect_pvp_fuel",
        "collect_pvp_iron",
        "start_recipe",
        "collect_recipe",
    ] {
        quest.exercises[0].kind = kind.into();
        assert_eq!(
            state.exercise_progress(scene, &quest, 0),
            (99, false),
            "{kind}"
        );
    }
    // A one-shot event writes an explicit flag and does not add to a count.
    let mut config = (**config).clone();
    quest.exercises[0].kind = "collect_upgrade".into();
    quest.exercises[0].item_id = 11000;
    config.quests = vec![quest];
    let s = state.systems.as_mut().unwrap();
    s.set("Q6T0".into(), 0);
    s.event(&config, 1, 23, 11000).unwrap();
    assert_eq!(s.counter(6, 0), 99);
    assert_eq!(
        state.exercise_progress(scene, &config.quests[0], 0),
        (100, true)
    );
}
