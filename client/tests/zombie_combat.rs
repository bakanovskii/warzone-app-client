use std::{path::Path, sync::OnceLock};
use warzone_app_client::{
    Camera, Scene,
    battle::{Battle, SeedEntity, motion::Playback},
    interface::View,
    interface_unit_health,
    mission::{Command, Deployment},
    online::{BaseVisit, SCOUT_ZOMBIE, SKALOV, ZOMBIE},
    production::State,
};

const WALL: i64 = 1_800_000_000;
fn seed(uid: &str, id: u32, x: f64, y: f64) -> SeedEntity {
    SeedEntity {
        uid: uid.into(),
        id,
        x,
        y,
        d: "se".into(),
        fraction: "enemy".into(),
    }
}

fn fixture(victim: u32) -> (Scene, State) {
    static BASE: OnceLock<Scene> = OnceLock::new();
    let mut scene = BASE
        .get_or_init(|| {
            Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
        })
        .clone();
    let m = scene
        .combat
        .as_mut()
        .unwrap()
        .missions
        .get_mut("mission_1")
        .unwrap();
    m.entities = vec![
        seed("target", victim, 8., 11.),
        seed("reserve", 2001, 16., 16.),
    ];
    m.triggers.clear();
    m.obstacles.clear();
    m.locked.clear();
    m.map_data.clear();
    m.parent = 0;
    let mut s = State::seed(&scene, "combat".into()).unwrap();
    s.resources.extend([
        ("level".into(), 5),
        ("exp".into(), 340),
        ("playMoney".into(), 8000),
    ]);
    s.sync_preferences();
    (scene, s)
}
fn entropy() -> impl FnMut() -> Result<u32, String> {
    let mut word = 10u32;
    move || {
        word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(word)
    }
}
fn deploy(scene: &Scene, s: State, id: u32) -> State {
    let mut s = s
        .mission_apply(scene, &Command::Open("mission_1".into()), WALL + 1)
        .unwrap()
        .0;
    s.edit_deployment(scene, &[Deployment::Place([8, 12], id)])
        .unwrap();
    s.mission_apply(scene, &Command::Start, WALL + 2).unwrap().0
}

#[test]
fn gifted_skalov_bonus_does_not_change_story_or_legacy_units() {
    let (mut scene, s) = fixture(SKALOV);
    scene
        .combat
        .as_mut()
        .unwrap()
        .missions
        .get_mut("mission_1")
        .unwrap()
        .entities[0]
        .fraction = "player".into();
    let granted = s
        .grant_test_skalov(&scene, WALL, entropy())
        .unwrap()
        .unwrap();
    let base = BaseVisit::snapshot(&scene, &granted, "test".into(), WALL).unwrap();
    let stats = base
        .objects
        .iter()
        .find(|e| e.type_id == SKALOV)
        .unwrap()
        .stats
        .unwrap();
    assert_eq!((stats.attack, stats.distance), (2, 3));
    let mut s = deploy(&scene, granted, SKALOV);
    s.validate(&scene).unwrap();
    let b = &s.mission.as_ref().unwrap().battle;
    let story = &b.units[0];
    let hero = b.units.iter().find(|u| u.profile.is_some()).unwrap();
    assert_eq!((story.attack, story.distance), (1, 2));
    assert_eq!((hero.attack, hero.distance), (2, 3));
    s.mission.as_mut().unwrap().upgrade_classes = Some(2);
    assert!(s.validate(&scene).is_err());
    let hero = s.mission.as_mut().unwrap().battle.units.last_mut().unwrap();
    (hero.attack, hero.distance) = (1, 2);
    s.validate(&scene).unwrap();
}

#[test]
fn zombie_conversions_are_playable_serializable_and_never_part_of_the_roster() {
    for (attacker, victim, expected) in [
        (ZOMBIE, 2108, ZOMBIE),
        (SCOUT_ZOMBIE, 2017, ZOMBIE),
        (ZOMBIE, 2004, SCOUT_ZOMBIE),
        (ZOMBIE, 2005, SCOUT_ZOMBIE),
        (SCOUT_ZOMBIE, 2029, SCOUT_ZOMBIE),
        (SCOUT_ZOMBIE, 2109, SCOUT_ZOMBIE),
    ] {
        let (scene, s) = fixture(victim);
        let granted = s
            .grant_test_zombies(&scene, WALL, entropy())
            .unwrap()
            .unwrap();
        let deployed = deploy(&scene, granted, attacker);
        let before = deployed.mission_scene(&scene).unwrap();
        let after = deployed
            .mission_apply_with_entropy(
                &scene,
                &Command::Attack("player_1".into(), "target".into()),
                WALL + 3,
                entropy(),
            )
            .unwrap()
            .0;
        let battle = &after.mission.as_ref().unwrap().battle;
        assert_eq!(battle.units[0].hp, 0);
        let ally = battle.units.last().unwrap();
        assert_eq!(ally.id, expected);
        assert!(ally.own && !ally.enemy && ally.profile.is_none());
        assert_eq!(ally.cell(), battle.units[0].cell());
        assert_eq!(ally.hp, ally.hp_max);
        assert_eq!(battle.units.len(), 4);
        let playback = Playback::new(
            &before,
            &after.mission_scene(&scene).unwrap(),
            scene.combat.as_ref().unwrap(),
            &battle.visuals,
        );
        assert!(playback.sample(&ally.uid, 0.).unwrap().hidden());
        assert!(
            !playback
                .sample(&ally.uid, playback.duration)
                .unwrap()
                .hidden()
        );
        let restored: State = serde_json::from_slice(&serde_json::to_vec(&after).unwrap()).unwrap();
        restored.validate(&scene).unwrap();
        let moved = restored
            .mission_apply_with_entropy(
                &scene,
                &Command::Move(ally.uid.clone(), [9, 11]),
                WALL + 4,
                entropy(),
            )
            .unwrap()
            .0;
        let returned = moved
            .mission_apply(&scene, &Command::Retreat, WALL + 5)
            .unwrap()
            .0;
        assert!(returned.mission.is_none());
        assert_eq!(returned.entities.len(), deployed.entities.len());
        assert!(!returned.entities.contains_key(&ally.uid));
        returned.validate(&scene).unwrap();
    }
}

#[test]
fn zombies_and_vehicles_take_regular_damage_and_a_converted_player_is_a_real_casualty() {
    for (attacker, target, damage) in [
        (ZOMBIE, ZOMBIE, 3),
        (ZOMBIE, SCOUT_ZOMBIE, 3),
        (SCOUT_ZOMBIE, ZOMBIE, 5),
        (SCOUT_ZOMBIE, SCOUT_ZOMBIE, 5),
        (ZOMBIE, 2011, 2),
        (ZOMBIE, 2007, 3),
    ] {
        let (scene, s) = fixture(target);
        let granted = s
            .grant_test_zombies(&scene, WALL, entropy())
            .unwrap()
            .unwrap();
        let state = deploy(&scene, granted, attacker);
        let mut b = state.mission.unwrap().battle;
        let actor = b.index("player_1").unwrap();
        let count = b.units.len();
        assert_eq!(b.units[actor].damage_to(&b.units[0]), damage);
        b.units[0].hp = 1;
        assert!(
            b.player_attack(scene.combat.as_ref().unwrap(), actor, 0)
                .unwrap()
        );
        assert!(b.units[0].hp <= 0);
        assert_eq!(b.units.len(), count, "cannot convert {target}");
    }
    let (scene, s) = fixture(ZOMBIE);
    let deployed = deploy(&scene, s, 2001);
    let uid = deployed
        .mission
        .as_ref()
        .unwrap()
        .battle
        .units
        .last()
        .unwrap()
        .profile
        .clone()
        .unwrap();
    let after = deployed
        .mission_apply(&scene, &Command::Skip, WALL + 3)
        .unwrap()
        .0;
    let enemy = after.mission.as_ref().unwrap().battle.units.last().unwrap();
    assert!(enemy.enemy && !enemy.own && enemy.profile.is_none());
    assert_eq!(enemy.id, ZOMBIE);
    assert_eq!(after.entities[&uid]["isDeleted"], true);
    after.validate(&scene).unwrap();
}

#[test]
fn zombie_warning_uses_the_planned_volley_and_clears_on_deselection() {
    use warzone_app_client::battle_selection::{self, Selection};
    let (scene, state) = fixture(2001);
    let granted = state
        .grant_test_zombies(&scene, WALL, entropy())
        .unwrap()
        .unwrap();
    let mut battle = deploy(&scene, granted, ZOMBIE).mission.unwrap().battle;
    let camera = Camera {
        x: 0.,
        y: 0.,
        width: 1280,
        height: 720,
        zoom: 1.,
    };
    let check = |battle: &Battle, selected: Option<&str>, target: Option<&str>, warns: bool| {
        let mut selection = Selection::default();
        selection.unit = selected.map(str::to_owned);
        selection.target = target.map(str::to_owned);
        for now in [3., 3.5] {
            let mut view = View::default();
            battle_selection::markers(&mut view, &scene, battle, &camera, &selection, now, None)
                .unwrap();
            assert_eq!(view.conversion_preview.as_deref(), target.filter(|_| warns));
            let conversions = view
                .battle_rings
                .iter()
                .filter(|r| r.converts)
                .collect::<Vec<_>>();
            assert_eq!(conversions.len(), usize::from(warns));
            assert!(
                conversions
                    .iter()
                    .all(|r| r.targeted && r.side == battle_selection::RingSide::Enemy)
            );
            assert_eq!(
                selection.converts_target(battle.index("target").unwrap()),
                warns
            );
            if now == 3.5 {
                selection.clear_pending();
                assert!(!selection.converts_target(battle.index("target").unwrap()));
            }
        }
    };
    check(&battle, Some("player_1"), Some("target"), true);
    check(&battle, None, None, false);
    check(&battle, None, Some("target"), true);
    check(&battle, None, Some("reserve"), false);
    let z = battle.index("player_1").unwrap();
    let mut rifle = battle.units[z].clone();
    rifle.id = 2001;
    rifle.uid = "rifle".into();
    rifle.x += 1.;
    rifle.distance = 4;
    rifle.attack = 50;
    battle.units.insert(0, rifle);
    check(&battle, Some("rifle"), Some("target"), true);
    // Lethal ordinary fire alone must not show the conversion signal.
    battle.units[z + 1].hp = 0;
    check(&battle, Some("rifle"), Some("target"), false);
    battle.units[z + 1].hp = 1;
    for (kind, id, heavy) in [
        ("unit", SCOUT_ZOMBIE, false),
        ("unit", 2011, true),
        ("building", 1021, false),
    ] {
        let t = &mut battle.units[1];
        t.kind = kind.into();
        t.id = id;
        t.heavy = heavy;
        check(&battle, None, Some("target"), false);
    }
}

#[test]
fn both_zombie_tooltips_name_the_ability_and_the_scout_keeps_its_charge() {
    let camera = Camera {
        x: 0.,
        y: 0.,
        width: 1280,
        height: 720,
        zoom: 1.,
    };
    for id in [ZOMBIE, SCOUT_ZOMBIE] {
        let (scene, _) = fixture(id);
        let b = Battle::new(scene.combat.as_ref().unwrap(), "mission_1", vec![]).unwrap();
        let unit = &b.units[0];
        let mut view = View::default();
        interface_unit_health::full(
            &mut view,
            &scene,
            &camera,
            [500., 500.],
            unit,
            unit.hp as f64,
        )
        .unwrap();
        let labels = view
            .draws
            .iter()
            .filter(|d| d.node.id == "ability_txt")
            .map(|d| d.node.text.as_str())
            .collect::<Vec<_>>();
        let icons = view
            .draws
            .iter()
            .filter(|d| d.node.id == "icon_ability")
            .map(|d| d.node.texture.as_str())
            .collect::<Vec<_>>();
        assert_eq!(icons.len(), labels.len());
        if id == SCOUT_ZOMBIE {
            assert_eq!(unit.range(), unit.speed + 1);
            assert_eq!(labels, ["Двигается\nи атакует", "Зомби"]);
            assert_ne!(icons[0], icons[1]);
        } else {
            assert_eq!(labels, ["Зомби"]);
        }
    }
}

#[test]
fn explicit_zombie_grants_repeat_without_duplicating_the_automatic_grant() {
    let (scene, initial) = fixture(2001);
    let population = initial.population(&scene);
    let mut random = entropy();
    let mut state = initial
        .grant_test_zombies(&scene, WALL, &mut random)
        .unwrap()
        .unwrap();
    for count in 2..=3 {
        state = state
            .grant_test_zombie_pair(&scene, WALL, &mut random)
            .unwrap()
            .unwrap();
        state.validate(&scene).unwrap();
        for id in [ZOMBIE, SCOUT_ZOMBIE] {
            assert_eq!(state.building_count(id), count);
        }
        assert_eq!(state.population(&scene), population);
        assert!(
            state
                .grant_test_zombies(&scene, WALL, &mut random)
                .unwrap()
                .is_none()
        );
    }
    let deployed = deploy(&scene, state, ZOMBIE);
    assert!(
        deployed
            .grant_test_zombie_pair(&scene, WALL + 3, &mut random)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_single_free_cell_cannot_receive_half_a_zombie_pair() {
    let (mut scene, state) = fixture(2001);
    let [x, y] = state
        .owned_plots()
        .unwrap()
        .into_iter()
        .flat_map(|[a, b]| {
            (a * 6..a * 6 + 6).flat_map(move |x| (b * 6..b * 6 + 6).map(move |y| [x, y]))
        })
        .find(|&[x, y]| {
            state
                .placement_type(&scene, ZOMBIE, "", x, y, warzone_app_client::world::SE)
                .is_ok()
        })
        .unwrap();
    let water = &mut scene.world.as_mut().unwrap().water;
    water.fill("1".repeat(128));
    let col = (y + 16) as usize;
    water[(x + 16) as usize].replace_range(col..col + 1, "0");
    let mut draws = 0;
    let mut random = entropy();
    let result = state
        .grant_test_zombie_pair(&scene, WALL, || {
            draws += 1;
            random()
        })
        .unwrap();
    assert_eq!(draws, 6, "only the first unit had room for a new ID");
    assert!(result.is_none());
    assert_eq!(state.building_count(ZOMBIE), 0);
}

fn raid_fixture(victim: u32, defenders: Vec<SeedEntity>) -> (Scene, State) {
    use warzone_app_client::online::{self, Opponent};
    let (mut scene, state) = fixture(victim);
    let mut mission = (*scene.combat.as_ref().unwrap().missions["mission_1"]).clone();
    mission.entities.extend(defenders);
    mission.entities.push(seed("hq", 1000, 14., 5.));
    mission.mission = online::RAID.into();
    mission.mission_id = online::RAID_ID;
    mission.opponent = Some(Opponent {
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name: "test".into(),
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
    online::install_raid(&mut scene, mission).unwrap();
    let s = state
        .grant_test_zombies(&scene, WALL, entropy())
        .unwrap()
        .unwrap()
        .mission_apply_with_entropy(
            &scene,
            &Command::Open(online::RAID.into()),
            WALL + 1,
            entropy(),
        )
        .unwrap()
        .0;
    (scene, s)
}

#[test]
fn raid_plays_the_new_zombie_even_when_the_immediate_response_kills_it() {
    for (victim, expected) in [(2001, ZOMBIE), (2005, SCOUT_ZOMBIE)] {
        let (scene, mut s) = raid_fixture(
            victim,
            vec![seed("first", 2011, 8., 8.), seed("second", 2011, 9., 8.)],
        );
        s.edit_deployment(&scene, &[Deployment::Place([8, 12], ZOMBIE)])
            .unwrap();
        let before = s
            .mission_apply(&scene, &Command::Start, WALL + 2)
            .unwrap()
            .0;
        let after = before
            .mission_apply_with_entropy(
                &scene,
                &Command::Attack("player_1".into(), "target".into()),
                WALL + 3,
                entropy(),
            )
            .unwrap()
            .0;
        let battle = &after.mission.as_ref().unwrap().battle;
        let ally = battle.units.last().unwrap();
        assert_eq!(ally.id, expected);
        assert!(ally.hp <= 0, "{:?}", battle.visuals);
        let before = before.mission_scene(&scene).unwrap();
        let after = after.mission_scene(&scene).unwrap();
        assert!(
            !before
                .entities
                .iter()
                .chain(&after.entities)
                .any(|e| e.uid == ally.uid)
        );
        let c = scene.combat.as_ref().unwrap();
        let motion = Playback::new(&before, &after, c, &battle.visuals);
        let zombie = motion
            .ghosts
            .iter()
            .find(|e| e.uid == ally.uid)
            .unwrap_or_else(|| panic!("missing replacement for {:?}", battle.visuals));
        assert_eq!(zombie.type_id, expected);
        assert_eq!(zombie.archived["enemy"], false);
        assert!(motion.sample(&ally.uid, 0.).unwrap().hidden());
        let shot = motion
            .sounds
            .iter()
            .find(|cue| cue.type_id == 2011 && cue.event == "shoot")
            .unwrap()
            .at;
        let appeared = motion.sample(&ally.uid, shot - 0.1).unwrap();
        assert!(motion.sample("target", shot - 0.1).unwrap().finished_death);
        assert!(!appeared.hidden());
        assert_eq!(appeared.hp, ally.hp_max as f64);
        assert_eq!(appeared.pose, "idle");
        let death = motion
            .sounds
            .iter()
            .find(|cue| cue.type_id == expected && cue.event == "death")
            .unwrap()
            .at;
        assert!(death > shot);
        let dying = motion.sample(&ally.uid, death + 0.01).unwrap();
        assert!(!dying.hidden());
        assert_eq!(dying.pose, "death");
        assert!(
            Playback::tracks(c, &dying, zombie)
                .iter()
                .any(|t| t.frames.len() > 1)
        );
        assert!(
            motion
                .sample(&ally.uid, motion.duration + 0.01)
                .unwrap()
                .hidden()
        );
    }
}

#[test]
fn raid_crossfire_converts_only_once_even_if_an_ordinary_shot_is_first() {
    use warzone_app_client::online_delta::StateDelta;
    let (scene, mut s) = raid_fixture(2018, vec![]);
    s.edit_deployment(
        &scene,
        &[
            Deployment::Place([7, 12], 2001),
            Deployment::Place([8, 12], ZOMBIE),
            Deployment::Place([9, 12], SCOUT_ZOMBIE),
        ],
    )
    .unwrap();
    let before = s
        .mission_apply(&scene, &Command::Start, WALL + 2)
        .unwrap()
        .0;
    let after = before
        .mission_apply_with_entropy(
            &scene,
            &Command::AttackAll("target".into()),
            WALL + 3,
            entropy(),
        )
        .unwrap()
        .0;
    let restored = StateDelta::between(&before, &after)
        .unwrap()
        .apply(&before)
        .unwrap();
    restored.validate(&scene).unwrap();
    let battle = &restored.mission.as_ref().unwrap().battle;
    assert_eq!(battle.units.len(), 7);
    let ally = &battle.units[6];
    assert!(ally.own && ally.profile.is_none());
    assert_eq!(ally.id, ZOMBIE);
    assert_eq!(battle.energy, before.mission.unwrap().battle.energy + 1);
}

#[test]
fn offline_shop_skalov_does_not_receive_a_gift_bonus() {
    use warzone_app_client::world::{NewPlacement, SE};
    let (scene, mut s) = fixture(2001);
    s.resources.insert("realMoney".into(), 500);
    s.sync_preferences();
    let [x, y] = (30..63)
        .flat_map(|x| (30..63).map(move |y| [x, y]))
        .find(|&[x, y]| s.placement_type(&scene, SKALOV, "", x, y, SE).is_ok())
        .unwrap();
    let purchased = s
        .buy_shop_entity(
            &scene,
            NewPlacement::new(SKALOV, [x, y], SE),
            WALL,
            entropy(),
        )
        .unwrap()
        .0;
    let active = deploy(&scene, purchased, SKALOV);
    active.validate(&scene).unwrap();
    let unit = active
        .mission
        .as_ref()
        .unwrap()
        .battle
        .units
        .last()
        .unwrap();
    assert_eq!((unit.attack, unit.distance), (1, 2));
}

#[test]
fn old_battles_keep_two_cell_zombies_without_weakening_new_ones() {
    let (scene, _) = fixture(ZOMBIE);
    let config = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(config, "mission_1", vec![]).unwrap();
    assert_eq!(battle.units[0].speed, 3);
    battle.units[0].speed = 2;
    assert!(battle.validate(config).is_err());
    let mut raw = serde_json::to_value(&battle).unwrap();
    raw.as_object_mut().unwrap().remove("unit_balance_v4");
    let old: Battle = serde_json::from_value(raw).unwrap();
    old.validate(config).unwrap();
    assert_eq!(old.units[0].speed, 2);
}
