use std::{collections::BTreeMap, path::Path, sync::OnceLock};
use warzone_app_client::{Scene, production::State};

fn scene() -> &'static Scene {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    SCENE.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    })
}

#[test]
fn experience_scales_each_transition_and_keeps_the_first_ten_levels() {
    let scene = scene();
    let config = scene.progression.as_ref().unwrap();
    let economy = scene.economy.as_ref().unwrap();
    let original = [0, 25, 100, 240, 340, 590, 719, 850, 1000, 1300];
    assert_eq!(config.levels.len(), 40);
    for level in &config.levels {
        let n = level.id;
        let xp = level.experience;
        assert_eq!(config.level_at(xp), n);
        if n > 1 {
            assert_eq!(config.level_at(xp - 1), n - 1);
        }
        if n <= 10 {
            assert_eq!(xp, original[(n - 1) as usize]);
        }
        assert_eq!(economy.level_experience[&n], xp);
    }
    assert_eq!(economy.level_experience[&20], 20_337);
    assert_eq!(economy.level_experience[&30], 127_979);
    assert_eq!(economy.level_experience[&39], 522_536);
    assert_eq!(economy.level_experience[&40], 602_536);
    assert_eq!(config.level_at(174_000), 31);
    assert_eq!(config.level_at(i64::MAX), 40);
}

#[test]
fn existing_base_keeps_its_xp_rewards_and_buildings_without_a_second_payout() {
    let scene = scene();
    let mut s = State::seed(scene, "test".into()).unwrap();
    let wall = 1_800_000_000;
    assert!(!s.adopt_balance(scene, wall).unwrap());
    s.resources.extend([
        ("level".into(), 20),
        ("exp".into(), 14_000),
        ("realMoney".into(), 123),
    ]);
    s.sync_preferences();
    let p = s.systems.as_mut().unwrap();
    p.preferences.remove("__level_before_xp_curve");
    p.achievement("get_level", 20, true);
    let entities = s.entities.clone();
    let max = s.max_energy(scene);
    assert!(s.adopt_balance(scene, wall).unwrap());
    assert_eq!(s.resources["exp"], 14_000);
    assert_eq!(s.resources["level"], 19);
    assert_eq!(s.systems.as_ref().unwrap().integer("level"), 19);
    assert_eq!(s.max_energy(scene), max);
    assert_eq!(s.entities, entities);
    assert_eq!(s.resources["realMoney"], 123);
    s.validate(scene).unwrap();
    let mut s: State = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
    assert!(!s.adopt_balance(scene, wall).unwrap());
    let mut gains = BTreeMap::new();
    s.resources.insert("exp".into(), 20_337);
    assert_eq!(s.update_level(scene, wall, &mut gains).unwrap(), Some(20));
    assert!(gains.is_empty());
    assert_eq!(s.resources["realMoney"], 123);
    s.resources.insert("exp".into(), 27_554);
    assert_eq!(s.update_level(scene, wall, &mut gains).unwrap(), Some(21));
    assert!(s.resources["realMoney"] > 123);
    assert_eq!(s.update_level(scene, wall, &mut gains).unwrap(), None);
}
