use std::{collections::BTreeMap, fs, path::Path, sync::OnceLock};
use warzone_app_client::{
    Scene,
    battle::{Battle, Mission, SeedEntity, VisualEvent},
    battle_motion::Playback,
    online,
    production::State,
};

fn scene() -> Scene {
    static BASE: OnceLock<Scene> = OnceLock::new();
    BASE.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    })
    .clone()
}

fn death_tile_scenes() -> (Scene, Scene, Scene) {
    let (scene, b) = battle(2001, true);
    let mut before = b
        .render_scene_with_models(&scene, &BTreeMap::new())
        .unwrap();
    let seed = before
        .entities
        .iter()
        .find(|e| e.uid == "vehicle")
        .unwrap()
        .clone();
    before.entities = [
        ("victim", 36., 36.),
        ("mover", 35., 36.),
        ("shooter", 34., 36.),
        ("independent", 35., 40.),
    ]
    .into_iter()
    .map(|(uid, x, y)| {
        let mut e = seed.clone();
        e.uid = uid.into();
        e.x = x;
        e.y = y;
        e
    })
    .collect();
    let mut after = before.clone();
    after.entities.retain(|e| e.uid != "victim");
    for e in &mut after.entities {
        if e.uid == "mover" || e.uid == "independent" {
            e.x = 36.;
        }
    }
    (scene, before, after)
}

#[test]
fn a_squad_can_enter_a_freed_cell_before_its_death_animation_finishes() {
    let (scene, before, after) = death_tile_scenes();
    let playback = Playback::new(
        &before,
        &after,
        scene.combat.as_ref().unwrap(),
        &[
            VisualEvent::Attack {
                uid: "shooter".into(),
                target: "victim".into(),
                damage: 4,
                facing: "se".into(),
                loot: [0; 3],
                stars: [0; 2],
            },
            VisualEvent::Death {
                uid: "victim".into(),
            },
            VisualEvent::Move {
                uid: "mover".into(),
                route: vec![[51, 52], [52, 52]],
            },
            VisualEvent::Move {
                uid: "independent".into(),
                route: vec![[51, 56], [52, 56]],
            },
        ],
    );
    assert!(!playback.sample("victim", 0.6).unwrap().finished_death);
    assert_eq!(playback.sample("mover", 0.6).unwrap().x, 36.);
    assert!(playback.sample("independent", 0.2).unwrap().x > 35.);
    assert_eq!(playback.sample("mover", playback.duration).unwrap().x, 36.);
}

#[test]
fn a_later_order_does_not_wait_for_a_death_on_its_path() {
    let (scene, before, after) = death_tile_scenes();
    let mut intermediate = before.clone();
    intermediate.entities.retain(|e| e.uid != "victim");
    let c = scene.combat.as_ref().unwrap();
    let mut playback = Playback::new(
        &before,
        &intermediate,
        c,
        &[
            VisualEvent::Attack {
                uid: "shooter".into(),
                target: "victim".into(),
                damage: 4,
                facing: "se".into(),
                loot: [0; 3],
                stars: [0; 2],
            },
            VisualEvent::Death {
                uid: "victim".into(),
            },
        ],
    );
    playback.append(
        &intermediate,
        &after,
        c,
        &[VisualEvent::Move {
            uid: "mover".into(),
            route: vec![[51, 52], [52, 52]],
        }],
        0.1,
    );
    assert!(!playback.sample("victim", 0.8).unwrap().finished_death);
    assert_eq!(playback.sample("mover", 0.8).unwrap().x, 36.);
    assert_eq!(playback.sample("mover", playback.duration).unwrap().x, 36.);
}

fn battle(id: u32, enemy: bool) -> (Scene, Battle) {
    let mut scene = scene();
    let c = scene.combat.as_mut().unwrap();
    let mission = c.missions.get_mut("pvptutorial_1").unwrap();
    mission.entities.push(SeedEntity {
        uid: "vehicle".into(),
        id,
        x: 36.,
        y: 36.,
        d: "w".into(),
        fraction: if enemy { "enemy" } else { "player" }.into(),
    });
    let mut battle = Battle::new(c, "pvptutorial_1", vec![]).unwrap();
    let unit = battle
        .units
        .iter_mut()
        .find(|u| u.uid == "vehicle")
        .unwrap();
    unit.own = !enemy;
    unit.enemy = enemy;
    (scene, battle)
}

#[test]
fn original_vehicle_palettes_have_all_eight_idle_and_action_facings() {
    for id in [2007, 2009, 2011, 2015] {
        for enemy in [false, true] {
            let (scene, mut battle) = battle(id, enemy);
            let index = battle
                .units
                .iter()
                .position(|u| u.uid == "vehicle")
                .unwrap();
            for direction in ["se", "sw", "ne", "nw", "n", "s", "e", "w"] {
                battle.units[index].direction = direction.into();
                let view = battle
                    .render_scene_with_models(&scene, &BTreeMap::new())
                    .unwrap();
                let entity = view.entities.iter().find(|e| e.uid == "vehicle").unwrap();
                assert!(
                    entity.tracks.iter().any(|t| t.frame(0.).count() > 0),
                    "{id} enemy={enemy} {direction}"
                );
                for pose in ["run", "attack", "death"] {
                    let event = match pose {
                        "run" => VisualEvent::Move {
                            uid: "vehicle".into(),
                            route: vec![[52, 52], [51, 53]],
                        },
                        "attack" => VisualEvent::Attack {
                            uid: "vehicle".into(),
                            target: "vehicle".into(),
                            damage: 0,
                            facing: direction.into(),
                            loot: [0; 3],
                            stars: [0; 2],
                        },
                        _ => VisualEvent::Death {
                            uid: "vehicle".into(),
                        },
                    };
                    let playback =
                        Playback::new(&view, &view, scene.combat.as_ref().unwrap(), &[event]);
                    let mut sample = playback.sample("vehicle", 0.02).unwrap();
                    sample.facing = direction.into();
                    sample.pose = pose;
                    let tracks = Playback::tracks(scene.combat.as_ref().unwrap(), &sample, entity);
                    assert!(
                        tracks.iter().any(|t| t.frames.len() > 1),
                        "Missing {id} enemy={enemy} {direction} {pose}"
                    );
                    assert_ne!(
                        tracks[0].texture, entity.tracks[0].texture,
                        "Action fell back to idle"
                    );
                }
            }
        }
    }
}

#[test]
fn taking_damage_keeps_the_current_idle_art_and_facing_until_playback_ends() {
    for enemy in [false, true] {
        for id in [
            2001, 2004, 2005, 2006, 2007, 2009, 2011, 2015, 2017, 2100, 2112, 2113,
        ] {
            let (scene, mut b) = battle(id, enemy);
            for facing in ["se", "sw", "ne", "nw", "n", "s", "e", "w"] {
                b.units
                    .iter_mut()
                    .find(|u| u.uid == "vehicle")
                    .unwrap()
                    .direction = facing.into();
                let mut before = b
                    .render_scene_with_models(&scene, &BTreeMap::new())
                    .unwrap();
                let target = before
                    .entities
                    .iter_mut()
                    .find(|e| e.uid == "vehicle")
                    .unwrap();
                target.archived["hp"] = 10.into();
                let mut attacker = target.clone();
                attacker.uid = "hit-source".into();
                before.entities.push(attacker);
                let mut after = before.clone();
                after
                    .entities
                    .iter_mut()
                    .find(|e| e.uid == "vehicle")
                    .unwrap()
                    .archived["hp"] = 9.into();
                let c = scene.combat.as_ref().unwrap();
                let playback = Playback::new(
                    &before,
                    &after,
                    c,
                    &[VisualEvent::Attack {
                        uid: "hit-source".into(),
                        target: "vehicle".into(),
                        damage: 1,
                        facing: "se".into(),
                        loot: [0; 3],
                        stars: [0; 2],
                    }],
                );
                let current = after.entities.iter().find(|e| e.uid == "vehicle").unwrap();
                for time in [0., 0.1, 0.8, playback.duration, playback.duration + 0.1] {
                    let pose = playback.sample("vehicle", time).unwrap();
                    assert_eq!(pose.facing, facing, "{id} enemy={enemy} at {time}");
                    assert_eq!(
                        serde_json::to_value(Playback::tracks(c, &pose, current)).unwrap(),
                        serde_json::to_value(&current.tracks).unwrap(),
                        "Idle art changed while taking damage: {id}/{facing}"
                    );
                }
            }
        }
    }
}

#[test]
fn hammer_movement_really_changes_position_and_animates_wheels() {
    let (scene, battle) = battle(2007, true);
    let before = battle
        .render_scene_with_models(&scene, &BTreeMap::new())
        .unwrap();
    let entity = before.entities.iter().find(|e| e.uid == "vehicle").unwrap();
    let playback = Playback::new(
        &before,
        &before,
        scene.combat.as_ref().unwrap(),
        &[VisualEvent::Move {
            uid: "vehicle".into(),
            route: vec![[52, 52], [51, 53], [50, 54]],
        }],
    );
    let first = playback.sample("vehicle", 0.01).unwrap();
    let later = playback.sample("vehicle", 0.21).unwrap();
    assert_ne!([first.x, first.y], [later.x, later.y]);
    assert_eq!(later.facing, "w");
    let tracks = Playback::tracks(scene.combat.as_ref().unwrap(), &later, entity);
    let frame = |time| {
        tracks
            .iter()
            .flat_map(|t| t.frame(time))
            .map(|s| (s.src, s.rect.map(f64::to_bits)))
            .collect::<Vec<_>>()
    };
    let first = frame(0.);
    assert!(
        (1..5).any(|i| frame(i as f64 / tracks[0].fps) != first),
        "Hammer run is a frozen idle frame"
    );
}

#[test]
fn south_facing_trooper_attacks_draw_three_shadows_before_the_squad() {
    let scene = scene();
    let combat = scene.combat.as_ref().unwrap();
    for level in 1..=3 {
        for side in ["yellow", "black"] {
            let key = format!("bs_units_051_newtrooper_{level:02}/{side}/s/attack");
            let track = &combat.animations[&key][0];
            assert_eq!(track.frames.len(), 7, "{key}");
            for frame in track.frames.iter() {
                assert_eq!(frame.len(), 6, "{key}");
                assert!(frame[..3].iter().all(|s| s.src[2..] == [32, 14]), "{key}");
                assert!(frame[3..].iter().all(|s| s.src[3] > 14), "{key}");
            }
        }
    }
}

#[test]
fn hammer_action_lengths_keep_original_nested_death_and_playback_rates() {
    let scene = scene();
    let c = scene.combat.as_ref().unwrap();
    for (pose, frames, fps) in [("run", 5, 22.5), ("attack", 8, 15.), ("death", 14, 8.)] {
        let tracks = &c.animations[&format!("bs_units_012_jeep_01/black/se/{pose}")];
        assert_eq!(tracks[0].frames.len(), frames, "{pose}");
        assert_eq!(tracks[0].fps, fps, "{pose}");
        assert!(tracks[0].ambient.is_some());
    }
}

#[test]
fn an_older_pack_without_an_enemy_palette_keeps_complete_canonical_playback() {
    let (mut scene, battle) = battle(2007, true);
    let c = scene.combat.as_mut().unwrap();
    c.sprites.retain(|key, _| !key.starts_with("2007/black/"));
    c.animations
        .retain(|key, _| !key.starts_with("bs_units_012_jeep_01/black/"));
    let view = battle
        .render_scene_with_models(&scene, &BTreeMap::new())
        .unwrap();
    let entity = view.entities.iter().find(|e| e.uid == "vehicle").unwrap();
    let playback = Playback::new(
        &view,
        &view,
        scene.combat.as_ref().unwrap(),
        &[VisualEvent::Move {
            uid: "vehicle".into(),
            route: vec![[52, 52], [51, 53]],
        }],
    );
    let pose = playback.sample("vehicle", 0.1).unwrap();
    assert_eq!(pose.facing, "w");
    assert!(
        Playback::tracks(scene.combat.as_ref().unwrap(), &pose, entity)
            .iter()
            .any(|t| t.frames.len() > 1)
    );
}

#[test]
fn upgraded_owned_vehicle_models_keep_eight_way_action_playback() {
    for (id, models) in [
        (2007, vec!["bs_units_012_jeep_02", "bs_units_012_jeep_03"]),
        (2009, vec!["bs_units_004_bmp_02", "bs_units_004_bmp_03"]),
    ] {
        for model in models {
            let (scene, mut battle) = battle(id, false);
            assert!(scene.upgrades.as_ref().unwrap().models.contains_key(model));
            let i = battle
                .units
                .iter()
                .position(|u| u.uid == "vehicle")
                .unwrap();
            battle.units[i].profile = Some("owned-profile-unit".into());
            for direction in ["se", "sw", "ne", "nw", "n", "s", "e", "w"] {
                battle.units[i].direction = direction.into();
                let view = battle
                    .render_scene_with_models(&scene, &BTreeMap::from([(id, model.to_owned())]))
                    .unwrap();
                let entity = view.entities.iter().find(|e| e.uid == "vehicle").unwrap();
                assert_eq!(entity.archived["visual_model"], model);
                let playback = Playback::new(
                    &view,
                    &view,
                    scene.combat.as_ref().unwrap(),
                    &[VisualEvent::Move {
                        uid: "vehicle".into(),
                        route: vec![[52, 52], [51, 53]],
                    }],
                );
                let mut pose = playback.sample("vehicle", 0.1).unwrap();
                pose.facing = direction.into();
                let tracks = Playback::tracks(scene.combat.as_ref().unwrap(), &pose, entity);
                assert!(tracks.iter().any(|t| t.frames.len() > 1));
                assert_ne!(tracks[0].texture, entity.tracks[0].texture);
            }
        }
    }
}

#[test]
fn upgraded_enemy_models_use_the_defender_snapshot_for_every_facing_and_pose() {
    let base = scene();
    for (model, art) in &base.upgrades.as_ref().unwrap().models {
        let id = art.unit;
        let (mut scene, mut battle) = battle(id, true);
        let mut guard = scene.combat.as_ref().unwrap().defs[&id].clone();
        guard.model = model.clone();
        scene
            .combat
            .as_mut()
            .unwrap()
            .missions
            .get_mut("pvptutorial_1")
            .unwrap()
            .opponent = Some(online::Opponent {
            name: "Upgraded defender".into(),
            level: 40,
            resources: [0; 3],
            loot_divisor: None,
            honor: [0; 4],
            upgraded_guards: BTreeMap::from([(id, guard)]),
            inactive_buildings: vec![],
            unfinished_buildings: Default::default(),
            construction_stages: Default::default(),
        });
        let index = battle
            .units
            .iter()
            .position(|u| u.uid == "vehicle")
            .unwrap();
        for direction in ["se", "sw", "ne", "nw", "n", "s", "e", "w"] {
            battle.units[index].direction = direction.into();
            let before = battle
                .render_scene_with_models(&scene, &BTreeMap::new())
                .unwrap();
            let entity = before.entities.iter().find(|e| e.uid == "vehicle").unwrap();
            assert_eq!(entity.archived["visual_model"], model.as_str());
            let c = scene.combat.as_ref().unwrap();
            assert_eq!(
                entity.tracks[0].texture,
                c.sprites[&format!("{model}/black/{direction}")][0].texture
            );
            for pose_name in ["run", "attack", "death"] {
                let event = match pose_name {
                    "run" => VisualEvent::Move {
                        uid: "vehicle".into(),
                        route: vec![[52, 52], [51, 53]],
                    },
                    "attack" => VisualEvent::Attack {
                        uid: "vehicle".into(),
                        target: "vehicle".into(),
                        damage: 0,
                        facing: direction.into(),
                        loot: [0; 3],
                        stars: [0; 2],
                    },
                    _ => VisualEvent::Death {
                        uid: "vehicle".into(),
                    },
                };
                let playback = Playback::new(&before, &before, c, &[event]);
                let mut pose = playback.sample("vehicle", 0.01).unwrap();
                pose.facing = direction.into();
                let tracks = Playback::tracks(c, &pose, entity);
                let expected = &c.animations[&format!("{model}/black/{direction}/{pose_name}")];
                assert_eq!(
                    tracks[0].texture, expected[0].texture,
                    "{model}/{direction}/{pose_name}"
                );
                assert_eq!(tracks[0].frames.len(), expected[0].frames.len());
            }
        }
    }
}

#[test]
fn missing_upgraded_enemy_palette_prefers_base_enemy_art_over_yellow() {
    let model = "bs_units_012_jeep_03";
    let (mut scene, mut battle) = battle(2007, true);
    let mut guard = scene.combat.as_ref().unwrap().defs[&2007].clone();
    guard.model = model.into();
    let c = scene.combat.as_mut().unwrap();
    c.missions.get_mut("pvptutorial_1").unwrap().opponent = Some(online::Opponent {
        name: "Defender".into(),
        level: 40,
        resources: [0; 3],
        loot_divisor: None,
        honor: [0; 4],
        upgraded_guards: BTreeMap::from([(2007, guard)]),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    c.sprites
        .retain(|key, _| !key.starts_with(&format!("{model}/black/")));
    c.animations
        .retain(|key, _| !key.starts_with(&format!("{model}/black/")));
    battle
        .units
        .iter_mut()
        .find(|u| u.uid == "vehicle")
        .unwrap()
        .direction = "w".into();
    let before = battle
        .render_scene_with_models(&scene, &BTreeMap::new())
        .unwrap();
    let entity = before.entities.iter().find(|e| e.uid == "vehicle").unwrap();
    let c = scene.combat.as_ref().unwrap();
    assert_eq!(
        entity.tracks[0].texture,
        c.sprites["2007/black/w"][0].texture
    );
    let playback = Playback::new(
        &before,
        &before,
        c,
        &[VisualEvent::Move {
            uid: "vehicle".into(),
            route: vec![[52, 52], [51, 53]],
        }],
    );
    let pose = playback.sample("vehicle", 0.01).unwrap();
    assert_eq!(
        Playback::tracks(c, &pose, entity)[0].texture,
        c.animations["bs_units_012_jeep_01/black/w/run"][0].texture
    );
}

#[test]
#[ignore = "requires WARZONE_BATTLE_CAPTURE with an explicit local saved-battle copy"]
fn saved_local_battle_resumes_without_changing_any_progress() {
    let path = std::env::var("WARZONE_BATTLE_CAPTURE").unwrap();
    let capture: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let mut scene = scene();
    let mission: Mission = serde_json::from_value(capture["raid"].clone()).unwrap();
    online::install_raid(&mut scene, mission).unwrap();
    let state: State = serde_json::from_value(capture["state"].clone()).unwrap();
    let before = serde_json::to_value(&state).unwrap();
    state.validate(&scene).unwrap();
    state.mission_scene(&scene).unwrap();
    assert_eq!(before, serde_json::to_value(&state).unwrap());
    // Every surviving original hammer can face west, not only the saved one.
    let mut battle = state.mission.as_ref().unwrap().battle.clone();
    for unit in battle.units.iter_mut().filter(|u| u.id == 2007) {
        unit.direction = "w".into();
    }
    battle
        .render_scene_with_models(&scene, &BTreeMap::new())
        .unwrap();
}

#[test]
fn the_killer_can_move_while_its_victims_death_is_still_playing() {
    let (scene, before, mut after) = death_tile_scenes();
    let c = scene.combat.as_ref().unwrap();
    let mut intermediate = before.clone();
    intermediate.entities.retain(|e| e.uid != "victim");
    let mut playback = Playback::new(
        &before,
        &intermediate,
        c,
        &[
            VisualEvent::Attack {
                uid: "shooter".into(),
                target: "victim".into(),
                damage: 4,
                facing: "se".into(),
                loot: [0; 3],
                stars: [0; 2],
            },
            VisualEvent::Death {
                uid: "victim".into(),
            },
        ],
    );
    let shooter = after
        .entities
        .iter_mut()
        .find(|e| e.uid == "shooter")
        .unwrap();
    shooter.x = 35.;
    playback.append(
        &intermediate,
        &after,
        c,
        &[VisualEvent::Move {
            uid: "shooter".into(),
            route: vec![[50, 52], [51, 52]],
        }],
        0.1,
    );
    assert!(!playback.sample("victim", 2.05).unwrap().finished_death);
    assert!(playback.sample("shooter", 2.05).unwrap().x > 34.);
}
#[test]
fn canonical_only_enemy_heroes_receive_the_enemy_tint() {
    let (mut scene, b) = battle(2100, true);
    let c = scene.combat.as_mut().unwrap();
    c.sprites.retain(|key, _| !key.starts_with("2100/black/"));
    c.animations
        .retain(|key, _| !key.starts_with("bs_units_49_skalov/black/"));
    let c = scene.combat.as_ref().unwrap();
    for f in ["se", "sw", "ne", "nw", "n", "s", "e", "w"] {
        assert!(c.needs_enemy_tint(2100, None, f, "idle"));
        assert!(!c.needs_enemy_tint(2007, None, f, "idle"));
        assert!(!c.needs_enemy_tint(2009, None, f, "run"));
    }
    b.render_scene_with_models(&scene, &BTreeMap::new())
        .unwrap();
}

#[test]
fn unit_palettes_draw_in_every_direction() {
    let root = Path::new(env!("WARZONE_REPO_ROOT"));
    let build: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("assets/pack/build.json")).unwrap()).unwrap();
    let manifest: Option<serde_json::Value> =
        build["inputs"].get("approved-unit-palettes").map(|_| {
            serde_json::from_slice(
                &fs::read(root.join("tools/unit_palettes/manifest.json")).unwrap(),
            )
            .unwrap()
        });
    for (id, original, recoloured) in [
        (online::ZOMBIE, "black", "yellow"),
        (online::SCOUT_ZOMBIE, "black", "yellow"),
        (online::SKALOV, "yellow", "black"),
    ] {
        let scene = scene();
        let c = scene.combat.as_ref().unwrap();
        let model = &c.defs[&id].model;
        for pose in ["idle", "run", "attack", "death"] {
            let (side, hash) = if let Some(manifest) = &manifest {
                let atlas = manifest["atlases"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|atlas| atlas["unit_id"] == id && atlas["pose"] == pose)
                    .unwrap();
                (recoloured, atlas["files"]["png"]["sha256"].as_str())
            } else {
                (original, None)
            };
            for facing in ["se", "sw", "ne", "nw", "n", "s", "e", "w"] {
                let tracks = if pose == "idle" {
                    &c.sprites[&format!("{id}/{side}/{facing}")]
                } else {
                    &c.animations[&format!("{model}/{side}/{facing}/{pose}")]
                };
                if let Some(hash) = hash {
                    assert_eq!(scene.textures[&tracks[0].texture].sha256, hash);
                }
                assert!(scene.textures[&tracks[0].texture].sparrow_rgba4444);
                assert!(tracks[0].frame(0.).count() > 1, "{model}/{facing}/{pose}");
                assert_eq!(
                    c.needs_enemy_tint(id, None, facing, pose),
                    id == online::SKALOV && manifest.is_none()
                );
            }
        }
    }
}

#[test]
fn friendly_zombies_fall_back_to_canonical_battle_art() {
    for id in [online::ZOMBIE, online::SCOUT_ZOMBIE] {
        let (mut scene, battle) = battle(id, false);
        let key = format!("{id}/yellow/w");
        let before = battle
            .render_scene_with_models(&scene, &BTreeMap::new())
            .unwrap();
        let image = |view: &Scene| {
            view.entities
                .iter()
                .find(|e| e.uid == "vehicle")
                .unwrap()
                .tracks[0]
                .texture
                .clone()
        };
        let sprites = &scene.combat.as_ref().unwrap().sprites;
        let original = format!("{id}/black/w");
        assert_eq!(
            image(&before),
            sprites.get(&key).unwrap_or(&sprites[&original])[0].texture
        );
        scene.combat.as_mut().unwrap().sprites.remove(&key);
        let fallback = battle
            .render_scene_with_models(&scene, &BTreeMap::new())
            .unwrap();
        assert_eq!(
            image(&fallback),
            scene.combat.as_ref().unwrap().sprites[&original][0].texture
        );
    }
}

#[test]
fn friendly_zombie_thumbnails_are_shared_by_deployment_rewards_and_losses() {
    use warzone_app_client::{
        Camera, interface::View, interface_battle, interface_leagues, interface_levelup,
        interface_result, mission::Session,
    };
    let scene = scene();
    let mut state = State::seed(&scene, "approved-previews".into()).unwrap();
    let mut word = 1u32;
    state = state
        .grant_test_zombies(&scene, 2_000_000_000, || {
            word = word.wrapping_mul(1664525).wrapping_add(1013904223);
            Ok(word)
        })
        .unwrap()
        .unwrap();
    let deployment_battle = Battle::new(
        scene.combat.as_ref().unwrap(),
        "mission_1",
        state.mission_roster(&scene),
    )
    .unwrap();
    state.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: scene.camera,
        id: "preview".into(),
        opened: 0,
        reward_eligible: false,
        battle: deployment_battle,
    });
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut leagues = View::default();
    interface_leagues::build(&mut leagues, &scene, &state, &camera, 3, Some((&[], 0.))).unwrap();
    let mut reward = View::default();
    interface_levelup::build_league_award(
        &mut reward,
        &scene,
        &camera,
        &online::LeagueNotice {
            id: 1,
            league: 3,
            rank: 1,
            reward: online::WEEKLY_V1[3][0],
            land_compensation: None,
        },
        1,
        false,
        0.,
    )
    .unwrap();
    let deployment = interface_battle::build(&scene, &state, &camera, 0., None).unwrap();
    let c = scene.combat.as_ref().unwrap();
    for (id, icon) in [
        (online::ZOMBIE, "zombie_01"),
        (online::SCOUT_ZOMBIE, "zombie_02"),
    ] {
        let texture = state.unit_thumbnail(&scene, id).unwrap();
        let enemy = scene.interface.as_ref().unwrap().symbols["battle_result_enemyItems"]
            .nodes
            .iter()
            .find(|n| n.id == icon)
            .unwrap();
        assert_ne!(texture, enemy.texture);
        let meta = &scene.textures[texture];
        assert_eq!((meta.width, meta.height), (224, 224));
        for view in [&leagues, &reward, &deployment] {
            assert!(
                view.draws.iter().any(|draw| draw.node.texture == texture),
                "{id}"
            );
        }
        for pointer in [
            interface_battle::DeploymentPointer::Click(id, [600, 400]),
            interface_battle::DeploymentPointer::Drag(id, [600, 400]),
        ] {
            let view = interface_battle::build(&scene, &state, &camera, 0., Some(pointer)).unwrap();
            let preview = view
                .draws
                .iter()
                .find(|draw| draw.node.id == "deployment_drag" && draw.node.texture == texture)
                .unwrap();
            assert!(preview.node.rect[2] <= 42. * warzone_app_client::hud::scale(&camera));
        }
        let track =
            &scene.world.as_ref().unwrap().catalog[&id].variants[&warzone_app_client::world::SE][0];
        let sprite = c
            .sprites
            .get(&format!("{id}/yellow/se"))
            .unwrap_or(&c.sprites[&format!("{id}/black/se")]);
        assert_eq!(track.texture, sprite[0].texture);

        let end = &mut state.mission.as_mut().unwrap().battle;
        end.result = Some("win".into());
        for enemy in [true, false] {
            let mut casualty = battle(id, enemy)
                .1
                .units
                .into_iter()
                .find(|unit| unit.uid == "vehicle")
                .unwrap();
            casualty.hp = 0;
            end.units.push(casualty);
        }
        let mut results = View::default();
        interface_result::add(&mut results, &scene, &state, &camera, [0.; 3]).unwrap();
        assert!(results.draws.iter().any(|draw| {
            draw.node.texture == texture
                && draw.grayscale
                && draw.node.source == Some([0, 0, meta.width, meta.height])
        }));
        assert!(
            results
                .draws
                .iter()
                .any(|draw| { draw.node.texture == enemy.texture && !draw.grayscale })
        );
        state.mission.as_mut().unwrap().battle.result = None;
    }
}

#[test]
fn battle_result_uses_each_sides_original_art_for_mixed_casualties() {
    use warzone_app_client::{Camera, interface::View, interface_result, mission::Session};

    let (mut scene, mut result) = battle(2005, true);
    result.tutorial = None;
    let enemy = result
        .units
        .iter_mut()
        .find(|u| u.uid == "vehicle")
        .unwrap();
    enemy.hp = 0;
    let mut ally = enemy.clone();
    ally.uid = "friendly-scout".into();
    ally.own = true;
    ally.enemy = false;
    ally.fraction = "player".into();
    result.units.push(ally);
    let mut building = result.units.last().unwrap().clone();
    building.uid = "enemy-headquarters".into();
    building.id = 1000;
    building.kind = "building".into();
    building.fraction = "enemy".into();
    result.units.push(building);

    let model = "bs_units_010_scout_03";
    scene
        .combat
        .as_mut()
        .unwrap()
        .defs
        .get_mut(&2005)
        .unwrap()
        .model = model.into();
    let enemy_atlas =
        &scene.combat.as_ref().unwrap().sprites[&format!("{model}/black/sw")][0].texture;
    let friendly_portrait = &scene.upgrades.as_ref().unwrap().models[model].thumbnail;
    let enemy_building = &scene.interface.as_ref().unwrap().symbols["battle_result_enemyItems"]
        .nodes
        .iter()
        .find(|n| n.id == "headquaters")
        .unwrap()
        .texture;
    let mut state = State::seed(&scene, "battle-end-palettes".into()).unwrap();
    state.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: scene.camera,
        id: "palettes".into(),
        opened: 0,
        reward_eligible: false,
        battle: result,
    });
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    for outcome in ["win", "lose"] {
        state.mission.as_mut().unwrap().battle.result = Some(outcome.into());
        let mut view = View::default();
        interface_result::add(&mut view, &scene, &state, &camera, [0.; 3]).unwrap();
        let row = |texture: &str, grayscale: bool| {
            let draw = view
                .draws
                .iter()
                .find(|draw| draw.node.texture == texture)
                .unwrap();
            assert_eq!(draw.grayscale, grayscale);
            draw.clip.unwrap()[1]
        };
        let lost_row = row(friendly_portrait, true);
        assert!(row(enemy_building, false) < row(enemy_atlas, false));
        assert!(row(enemy_atlas, false) < lost_row);
        let backgrounds: Vec<_> = view
            .draws
            .iter()
            .filter(|draw| draw.node.id == "bg" && draw.clip.is_some())
            .collect();
        assert_eq!(backgrounds.len(), 3);
        for draw in backgrounds {
            assert_eq!(draw.grayscale, draw.clip.unwrap()[1] == lost_row);
        }
    }
}

#[test]
fn new_season_shows_new_thresholds_and_skalov_in_gold() {
    use warzone_app_client::{Camera, interface::View, interface_leagues, interface_levelup};

    let scene = scene();
    let mut state = State::seed(&scene, "season-rules".into()).unwrap();
    let profile = state.systems.as_mut().unwrap();
    profile.set("pvpRewardVersion".into(), 2);
    profile.set("pvpWeeklyHonor".into(), 2100);
    online::update_league(&mut state);
    let profile = state.systems.as_ref().unwrap();
    assert_eq!(profile.preferences["league"], "bronze");
    assert_eq!(profile.integer("honorLvL"), 3000);

    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut leagues = View::default();
    interface_leagues::build(&mut leagues, &scene, &state, &camera, 3, Some((&[], 0.))).unwrap();
    for (league, threshold) in [("bronze", "1000"), ("silver", "3000"), ("gold", "6000")] {
        assert!(leagues.draws.iter().any(|draw| {
            draw.node.id == format!("Honor_txt_{league}") && draw.node.text == threshold
        }));
    }

    let mut award = View::default();
    interface_levelup::build_league_award(
        &mut award,
        &scene,
        &camera,
        &online::LeagueNotice {
            id: 1,
            league: 3,
            rank: 1,
            reward: online::reward_schedule(2).unwrap()[3][0],
            land_compensation: None,
        },
        1,
        false,
        0.,
    )
    .unwrap();
    let thumbs = &scene.interface.as_ref().unwrap().unit_thumbs;
    for view in [&leagues, &award] {
        for id in [online::SKALOV, online::ZOMBIE] {
            assert!(
                view.draws
                    .iter()
                    .any(|draw| draw.node.texture == thumbs[&id])
            );
        }
        assert!(
            !view
                .draws
                .iter()
                .any(|draw| draw.node.texture == thumbs[&online::SCOUT_ZOMBIE])
        );
    }
    assert!(award.draws.iter().any(|draw| draw.node.text == "×1 Скалов"));
}
