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

#[test]
fn flash_shoreline_matches_the_playable_cell_centres() {
    let scene = scene();
    let world = scene.world.as_ref().unwrap();
    if !world.flash_rotations.contains(&1003) {
        return;
    }
    let pack = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let tiles = &scene.terrain[..scene.ground_detail_layer.unwrap()];
    // Sample the rendered atlas at the centre, not the top vertex. Include
    // both sides of the main beach and the inlet further east.
    for (x, y) in [(41, 56), (42, 56), (58, 68), (59, 59)] {
        let [u, v] = scene.projection.project(x as f64 + 0.5, y as f64 + 0.5);
        assert_eq!(scene.projection.cell(u, v), [x, y]);
        let tile = tiles
            .iter()
            .find(|t| {
                let [a, b, w, h] = t.rect;
                (a..a + w).contains(&u) && (b..b + h).contains(&v)
            })
            .unwrap();
        let [a, b, w, h] = tile.rect;
        let [sx, sy, sw, sh] = tile.src;
        let col = sx + ((u - a) * sw as f64 / w) as u32;
        let row = sy + ((v - b) * sh as f64 / h) as u32;
        let png = fs::read(pack.join(&tile.texture)).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        let index = 4 * (row * info.width + col) as usize;
        assert!(pixels[index + 3] >= 128);
        let [i, j] = [x, y].map(|n| (n + warzone_app_client::battle::OFFSET) as usize);
        // Same sea colour threshold as flash_tiles.cpp.
        assert_eq!(
            pixels[index] < 65,
            world.water[i].as_bytes()[j] == b'1',
            "cell {x},{y}"
        );
    }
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
fn scout_voice_is_friendly_only_even_outside_the_viewport() {
    let (scene, mut before, after) = death_tile_scenes();
    let hit = |damage| VisualEvent::Attack {
        uid: "shooter".into(),
        target: "victim".into(),
        damage,
        facing: "se".into(),
        loot: [0; 3],
        stars: [0; 2],
    };
    let events = [
        hit(1),
        hit(0),
        hit(3),
        VisualEvent::Death {
            uid: "victim".into(),
        },
    ];
    for enemy in [false, true] {
        let victim = before
            .entities
            .iter_mut()
            .find(|e| e.uid == "victim")
            .unwrap();
        victim.type_id = 2005;
        victim.archived["hp"] = 4.into();
        victim.archived["enemy"] = enemy.into();
        for camera in [[0., 0., 1.], [8000., 8000., 1.]] {
            before.camera = camera;
            let playback = Playback::new(&before, &after, scene.combat.as_ref().unwrap(), &events);
            let cues: Vec<_> = playback
                .sounds
                .iter()
                .filter(|s| s.type_id == 2005)
                .map(|s| s.event)
                .collect();
            if enemy {
                assert!(cues.is_empty());
            } else {
                assert_eq!(cues, ["damage", "death"]);
            }
        }
    }
}

#[test]
fn damaged_buildings_keep_only_their_static_rubble() {
    let mut scene = scene();
    if !scene
        .combat
        .as_ref()
        .unwrap()
        .sprites
        .contains_key("1051/sw/damaged")
    {
        return;
    }
    scene.select_language(1).unwrap();
    let config = scene.combat.as_ref().unwrap();
    assert_eq!(config.sprites["1051/sw/damaged"][0].frames.len(), 1);
    // Inspect the lightweight render view too. It drops the combat catalogue.
    let mut battle = Battle::new(config, "mission_1", vec![]).unwrap();
    let uid = battle.units[0].uid.clone();
    for (id, w) in [(1022, 1), (1051, 4), (1040, 3), (1026, 5)] {
        let building = &mut battle.units[0];
        building.id = id;
        building.kind = "building".into();
        building.direction = "sw".into();
        building.w = w;
        building.h = w;
        building.damaged = true;
        building.hp = 0;
        let view = battle
            .render_scene_with_models(&scene, &BTreeMap::new())
            .unwrap();
        let ruin = view.entities.iter().find(|e| e.uid == uid).unwrap();
        assert_eq!(ruin.archived["state"], 0);
        assert_eq!(ruin.tracks[0].fps, 0.);
        assert_eq!(ruin.tracks.len(), 1);
    }
}

#[test]
fn hit_effects_keep_the_target_priority_and_ipa_timing() {
    let (scene, mut before, after) = death_tile_scenes();
    let config = scene.combat.as_ref().unwrap();
    let pack = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack/battle_art.json");
    let art: serde_json::Value = serde_json::from_slice(&fs::read(pack).unwrap()).unwrap();
    for (id, name, frames, priority) in [
        (2009, "sfx_001_explosion", 25, 40),
        (2005, "sfx_002_bullet", 21, 20),
        (2017, "sfx_003_sniper_bullet", 13, 10),
        (2112, "sfx_004_zombi_strike", 15, 30),
    ] {
        let clip = &config.hit_clips[name];
        let mobile = &clip.display_tracks(false)[0];
        assert_eq!((mobile.fps, mobile.frames.len()), (12., frames));
        let track = &clip.display_tracks(true)[0];
        let flash = &art["hit_clips"][name];
        if flash.is_null() {
            assert_eq!(track.fps, 12.);
        } else {
            assert_eq!(track.fps, 24.);
            assert_eq!(track.texture, flash["texture"]);
            assert_ne!(track.frames[0][0].src, track.frames[1][0].src);
        }
        let duration = frames as f64 / 12.;
        assert_eq!(track.frames.len() as f64 / track.fps, duration);
        before
            .entities
            .iter_mut()
            .find(|e| e.uid == "shooter")
            .unwrap()
            .type_id = id;
        let attack = VisualEvent::Attack {
            uid: "shooter".into(),
            target: "victim".into(),
            damage: 1,
            facing: "se".into(),
            loot: [0; 3],
            stars: [0; 2],
        };
        let playback = Playback::new(&before, &after, config, &[attack]);
        assert_eq!(playback.hits.len(), 1);
        let hit = &playback.hits[0];
        assert_eq!(hit.clip, name);
        assert_eq!(hit.target, "victim");
        assert_eq!(hit.priority, priority);
        assert_eq!(hit.end, (hit.start + duration).min(hit.attack_end));
    }
}

#[test]
fn crossfire_aligns_the_muzzle_flash_and_shows_only_actual_hp_lost() {
    let (scene, mut before, after) = death_tile_scenes();
    let c = scene.combat.as_ref().unwrap();
    for e in &mut before.entities {
        e.archived["visual_model"] = serde_json::Value::Null;
        match e.uid.as_str() {
            "shooter" => e.type_id = 2017, // Sniper fires on the fourth frame.
            "mover" => e.type_id = 2009,   // BMP fires on the first frame.
            "victim" => {
                e.archived["hp"] = 4.into();
                e.archived["hp_max"] = 8.into();
            }
            _ => {}
        }
    }
    let shot = |uid: &str, damage| VisualEvent::Attack {
        uid: uid.into(),
        target: "victim".into(),
        damage,
        facing: "se".into(),
        loot: [0; 3],
        stars: [0; 2],
    };
    let mut p = Playback::new(&before, &after, c, &[shot("shooter", 1), shot("mover", 8)]);
    let impact = 3. / 8.;
    assert_eq!(p.duration, 7. / 8.);
    assert!(p.sounds.iter().all(|s| s.at == 0.));
    assert_eq!(p.sample("mover", 0.).unwrap().pose, "idle");
    assert!(!p.sample("mover", 0.).unwrap().can_aim);
    assert!(!p.sample("shooter", 0.).unwrap().can_aim);
    assert!(p.sample("shooter", p.duration).unwrap().can_aim);
    assert_eq!(p.sample("shooter", 0.).unwrap().pose, "attack");
    assert_eq!(p.sample("shooter", impact).unwrap().time, impact);
    assert!(!p.sample("shooter", 0.).unwrap().target_dimmed);
    assert!(p.sample("victim", impact / 2.).unwrap().target_dimmed);
    assert!(p.sample("victim", impact).unwrap().target_dimmed);
    assert!(p.sample("victim", p.duration - 0.01).unwrap().target_dimmed);
    assert!(!p.sample("victim", p.duration).unwrap().target_dimmed);
    let bmp = p.sample("mover", impact).unwrap();
    assert_eq!((bmp.pose, bmp.time), ("attack", 0.));
    assert_eq!(p.display_hits(false).last().unwrap().start, 0.);
    assert_eq!(p.display_hits(true).len(), 1);
    let hit = &p.display_hits(true)[0];
    assert_eq!(hit.clip, "sfx_001_explosion");
    assert_eq!(hit.start, impact);
    assert!(hit.end <= p.duration);
    let changes = p.take_health_changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].target, "victim");
    assert_eq!(changes[0].position, [36., 36.]);
    assert!(changes[0].unit);
    assert_eq!((changes[0].delta, changes[0].at), (-4, impact));
    assert!(p.take_health_changes().is_empty());
}

#[test]
fn crossfire_dims_until_the_last_shot_or_the_actual_swap_to_ruins() {
    let (scene, mut before, after) = death_tile_scenes();
    let c = scene.combat.as_ref().unwrap();
    for e in &mut before.entities {
        e.archived["visual_model"] = serde_json::Value::Null;
        match e.uid.as_str() {
            "shooter" => e.type_id = 2009, // BMP, fires on frame one.
            "mover" => e.type_id = 2001,   // Two-second burst.
            "victim" => {
                e.kind = "building".into();
                e.type_id = 1000;
                e.archived["hp"] = 4.into();
                e.archived["hp_max"] = 4.into();
            }
            _ => {}
        }
    }
    let shot = |uid: &str, damage| VisualEvent::Attack {
        uid: uid.into(),
        target: "victim".into(),
        damage,
        facing: "se".into(),
        loot: [0; 3],
        stars: [0; 2],
    };
    let p = Playback::new(&before, &before, c, &[shot("shooter", 1), shot("mover", 1)]);
    assert_eq!(p.duration, 2.);
    assert!(p.sample("victim", 0.).unwrap().target_dimmed);
    assert_eq!(p.sample("shooter", 1.9).unwrap().pose, "idle");
    assert_eq!(p.sample("mover", 1.9).unwrap().pose, "attack");
    assert!(p.sample("victim", 1.9).unwrap().target_dimmed);
    assert!(!p.sample("victim", 2.).unwrap().target_dimmed);

    let p = Playback::new(
        &before,
        &after,
        c,
        &[
            shot("shooter", 4),
            shot("mover", 0),
            VisualEvent::Death {
                uid: "victim".into(),
            },
        ],
    );
    let (death, _) = p.death_at("victim").unwrap();
    assert!(death < p.duration);
    assert!(p.sample("victim", death - 0.01).unwrap().target_dimmed);
    let first = p.sample("victim", death).unwrap();
    assert_eq!(first.pose, "death");
    assert!(!first.finished_death && first.target_dimmed);
    for frame in 0..=(p.duration * 60.).ceil() as usize {
        let t = frame as f64 / 60.;
        let pose = p.sample("victim", t).unwrap();
        assert_eq!(pose.target_dimmed, !pose.finished_death, "frame {frame}");
    }
    assert!(p.sample("victim", p.duration).unwrap().finished_death);
    // Squad death poses have their own tracks and should be lit normally.
    let victim = before
        .entities
        .iter_mut()
        .find(|e| e.uid == "victim")
        .unwrap();
    victim.kind = "unit".into();
    victim.type_id = 2001;
    let p = Playback::new(
        &before,
        &after,
        c,
        &[
            shot("shooter", 4),
            VisualEvent::Death {
                uid: "victim".into(),
            },
        ],
    );
    let (death, _) = p.death_at("victim").unwrap();
    assert!(!p.sample("victim", death).unwrap().target_dimmed);
}

#[test]
fn health_changes_keep_queued_turns_separate_and_cap_healing() {
    let (scene, mut before, _) = death_tile_scenes();
    let c = scene.combat.as_ref().unwrap();
    let victim = before
        .entities
        .iter_mut()
        .find(|e| e.uid == "victim")
        .unwrap();
    victim.archived["hp"] = 1.into();
    victim.archived["hp_max"] = 4.into();
    let shot = |damage| VisualEvent::Attack {
        uid: "shooter".into(),
        target: "victim".into(),
        damage,
        facing: "se".into(),
        loot: [0; 3],
        stars: [0; 2],
    };
    let mut p = Playback::new(&before, &before, c, &[shot(0)]);
    assert!(p.take_health_changes().is_empty());
    let queued_at = p.duration;
    p.append(&before, &before, c, &[shot(-10)], 0.1);
    let changes = p.take_health_changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].delta, 3);
    assert!(!p.sample("victim", changes[0].at).unwrap().target_dimmed);
    assert!(changes[0].at >= queued_at && changes[0].at < p.duration);
}

#[test]
fn enemy_shots_keep_the_weapon_effect_without_attack_or_kill_speech() {
    let (scene, mut before, after) = death_tile_scenes();
    let shooter = before
        .entities
        .iter_mut()
        .find(|e| e.uid == "shooter")
        .unwrap();
    shooter.type_id = 2005;
    shooter.archived["enemy"] = true.into();
    let events = [
        VisualEvent::Attack {
            uid: "shooter".into(),
            target: "victim".into(),
            damage: 99,
            facing: "se".into(),
            loot: [0; 3],
            stars: [0; 2],
        },
        VisualEvent::Death {
            uid: "victim".into(),
        },
    ];
    let playback = Playback::new(&before, &after, scene.combat.as_ref().unwrap(), &events);
    let cues: Vec<_> = playback
        .sounds
        .iter()
        .filter(|s| s.type_id == 2005)
        .map(|s| s.event)
        .collect();
    assert_eq!(cues, ["shoot"]);
}

#[test]
fn squad_death_fade_keeps_the_last_frame_without_blocking_a_turn() {
    let (scene, before, after) = death_tile_scenes();
    let c = scene.combat.as_ref().unwrap();
    let death = [VisualEvent::Death {
        uid: "victim".into(),
    }];
    let mut playback = Playback::new(&before, &after, c, &death);
    let length = playback.duration;
    assert!(length > 1. && length < 2.);
    assert_eq!(playback.visual_duration(), 4.);
    let last = playback.sample("victim", length).unwrap();
    assert!(last.finished_death && last.hidden());
    assert!(
        Playback::tracks(c, &last, last.original)
            .iter()
            .any(|t| t.frame(last.time).next().is_some())
    );
    for (time, alpha) in [(2., 255), (3., 128), (3.5, 64), (4., 0)] {
        let pose = playback.sample("victim", time).unwrap();
        assert_eq!(pose.time, last.time);
        assert_eq!(pose.opacity, alpha);
        assert!(pose.hidden() && !pose.can_aim);
    }

    playback.append(
        &after,
        &after,
        c,
        &[VisualEvent::Move {
            uid: "mover".into(),
            route: vec![[52, 52], [53, 52]],
        }],
        2.25,
    );
    assert!(playback.duration < 3.);
    assert!(playback.sample("mover", 2.5).unwrap().x > 36.);
    assert_eq!(playback.sample("victim", 3.).unwrap().opacity, 128);

    let mut next = Playback::new(&after, &after, c, &[]);
    next.inherit_fades(playback, 3., &after);
    assert_eq!(next.visual_duration(), 1.);
    assert!(next.sounds.is_empty() && next.hits.is_empty());
    assert_eq!(next.sample("victim", 0.5).unwrap().opacity, 64);
    next.append(&after, &before, c, &[], 0.6);
    assert!(next.sample("victim", 0.6).is_none());
    assert!(next.ghosts.is_empty());

    // A replacement must appear on the tile without a second body below it.
    let mut raised = after.clone();
    let mut zombie = before.entities[0].clone();
    zombie.uid = "infected_victim".into();
    raised.entities.push(zombie);
    let converted = Playback::new(&before, &raised, c, &death);
    assert_eq!(converted.visual_duration(), converted.duration);
    assert_eq!(converted.sample("victim", 2.).unwrap().opacity, 0);
    assert_eq!(converted.sample("infected_victim", 0.).unwrap().opacity, 0);
    assert_eq!(
        converted.sample("infected_victim", 2.).unwrap().opacity,
        255
    );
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
            owned_plots: Default::default(),
            relocated_fields: Default::default(),
            lifetime_honor: None,
            name: "Upgraded defender".into(),
            level: 40,
            resources: [0; 3],
            recovery: None,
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
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name: "Defender".into(),
        level: 40,
        resources: [0; 3],
        recovery: None,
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
            new_year: false,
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
        let battle_state = &state.mission.as_ref().unwrap().battle;
        let zone = c.missions["mission_1"]
            .zones
            .iter()
            .find(|z| z.kind == 2)
            .unwrap();
        let cell = (zone.x..zone.x + zone.w)
            .flat_map(|x| (zone.y..zone.y + zone.h).map(move |y| [x, y]))
            .find(|&p| battle_state.placement_cell(c, p, id).is_some())
            .unwrap();
        let [x, y] = scene
            .projection
            .project(cell[0] as f64 + 0.5, cell[1] as f64 + 0.5);
        let landing = Camera { x, y, ..camera };
        let direction = battle_state.landing_direction(c, cell);
        let idle = c
            .sprites
            .get(&format!("{id}/yellow/{direction}"))
            .or_else(|| c.sprites.get(&format!("{id}/black/{direction}")))
            .unwrap();
        let scale = warzone_app_client::hud::scale(&landing);
        let drag = [
            (640. - 2. * scale).round() as i32,
            (360. - 25. * scale).round() as i32,
        ];
        for pointer in [
            interface_battle::DeploymentPointer::Click(id, [640, 360]),
            interface_battle::DeploymentPointer::Drag(id, drag),
        ] {
            let view =
                interface_battle::build(&scene, &state, &landing, 0., Some(pointer)).unwrap();
            let preview = view
                .draws
                .iter()
                .find(|draw| draw.node.id == "deployment_ghost")
                .unwrap();
            assert_eq!(preview.opacity, 128);
            assert_eq!(preview.node.texture, idle[0].texture);
            assert_ne!(preview.node.texture, texture);
            let portrait = view
                .draws
                .iter()
                .find(|draw| draw.node.id == "deployment_drag")
                .unwrap();
            assert_eq!(portrait.node.texture, texture);
            assert_eq!(portrait.opacity, 255);
            assert!(portrait.node.rect[2] <= 36. * scale);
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
fn results_use_enemy_models_for_recovered_and_mercenary_buildings() {
    use warzone_app_client::{
        Camera, interface::View, interface_result, mission::Session, truce::MID,
    };
    let (scene, mut battle) = battle(2005, true);
    let ui = scene.interface.as_ref().unwrap();
    if !ui.building_thumbs.contains_key(&1022) {
        return;
    }
    let ids = [
        (1006, 1006),
        (1022, 1022),
        (1026, 1026),
        (1028, 1026),
        (1038, 1038),
        (MID, MID),
        (1051, 1051),
        (1501, 1038),
        (1502, 1006),
        (1838, 1038),
    ];
    battle.tutorial = None;
    let mut target = battle
        .units
        .iter()
        .find(|u| u.uid == "vehicle")
        .unwrap()
        .clone();
    target.hp = 0;
    target.kind = "building".into();
    battle.units.clear();
    for (id, _) in ids {
        target.id = id;
        target.uid = id.to_string();
        battle.units.push(target.clone());
    }
    // Both outcomes count destroyed enemy buildings only. A friendly Ministry
    // should neither add a second entry nor inflate the enemy's loss count.
    let mut friendly = target.clone();
    friendly.id = MID;
    friendly.uid = "friendly-mid".into();
    friendly.fraction = "player".into();
    friendly.enemy = false;
    friendly.own = true;
    battle.units.push(friendly);
    target.id = 3004;
    target.kind = "decor".into();
    battle.units.push(target);
    let mut state = State::seed(&scene, "result-buildings".into()).unwrap();
    state.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: scene.camera,
        id: "results".into(),
        opened: 0,
        reward_eligible: false,
        battle,
    });
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let rows = interface_result::rows(&scene, &state);
    assert_eq!(rows[0].len(), ids.len());
    assert_eq!(rows[0][&(MID, "")], 1);
    assert!(rows[2].is_empty());
    for result in ["win", "defeat"] {
        state.mission.as_mut().unwrap().battle.result = Some(result.into());
        let mut view = View::default();
        interface_result::add(&mut view, &scene, &state, &camera, [0.; 3]).unwrap();
        let portraits = view
            .draws
            .iter()
            .filter(|d| d.node.id == "battle_result_enemy_building")
            .collect::<Vec<_>>();
        assert_eq!(portraits.len(), ids.len());
        for ((id, key), draw) in ids.into_iter().zip(portraits) {
            assert_eq!(draw.node.texture, ui.enemy_building_thumbs[&key]);
            assert!(!draw.grayscale && draw.clip.is_some());
            assert_ne!(Some(&draw.node.texture), ui.building_thumbs.get(&id));
            let size = &scene.textures[&draw.node.texture];
            let [_, _, w, h] = draw.node.rect;
            assert!((w / h - f64::from(size.width) / f64::from(size.height)).abs() < 1e-6);
        }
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
    profile.set("pvpRewardVersion".into(), online::ACTIVE_REWARD_VERSION);
    profile.set("pvpWeeklyHonor".into(), 2100);
    online::update_league(&mut state);
    let profile = state.systems.as_ref().unwrap();
    assert_eq!(profile.preferences["league"], "bronze");
    assert_eq!(profile.integer("honorLvL"), 6000);

    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    let mut leagues = View::default();
    interface_leagues::build(&mut leagues, &scene, &state, &camera, 3, Some((&[], 0.))).unwrap();
    for (league, threshold) in [("bronze", "2000"), ("silver", "6000"), ("gold", "10000")] {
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
            new_year: false,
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

#[test]
fn defence_replay_and_recovery_only_hit_the_visible_recorded_row() {
    use warzone_app_client::{
        Camera,
        interface::{Action, View},
        interface_pvp,
    };
    let scene = scene();
    let mut state = State::seed(&scene, "defence-rows".into()).unwrap();
    let old: online::Defence = serde_json::from_value(serde_json::json!({
        "id":1, "name":"legacy", "stars":0, "can_revenge":false, "won":true,
        "honor":1, "resources":[0,0,0], "level":3, "league":1
    }))
    .unwrap();
    let row = online::Defence {
        id: 2,
        can_replay: true,
        can_recover: true,
        can_revenge: true,
        resources: [500, 25, 30],
        ..old.clone()
    };
    let defended = online::Defence {
        id: 3,
        can_replay: true,
        ..old.clone()
    };
    assert!(!old.recovery && old.revenge_replay.is_none());
    for (width, height, language, title, scroll) in [
        (1280, 720, 1, "Повтор", 0.),
        (667, 375, 0, "Replay", 16.),
        (1280, 720, 1, "Повтор", 34.),
    ] {
        state
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), language);
        let camera = Camera {
            width,
            height,
            x: 0.,
            y: 0.,
            zoom: 1.,
        };
        let mut v = View::default();
        let scale = warzone_app_client::hud::scale(&camera);
        interface_pvp::history(
            &mut v,
            &scene,
            &camera,
            &state,
            &[row.clone(), old.clone(), defended.clone()],
            scroll * scale,
        );
        let label = v
            .draws
            .iter()
            .find(|d| d.node.id == "replay_label")
            .unwrap();
        assert_eq!(label.node.text, title);
        assert!(
            v.draws
                .iter()
                .any(|d| d.node.id == "recovery_hint" && d.node.text.contains("16"))
        );
        let revenge = v
            .draws
            .iter()
            .find(|d| d.node.id == "revenge_label")
            .unwrap();
        assert_eq!(
            revenge.node.text,
            if language == 1 {
                "Месть"
            } else {
                "Revenge"
            }
        );
        let name = v
            .draws
            .iter()
            .find(|d| d.node.id == "defence_player")
            .unwrap();
        let mut last = name.node.rect[0] + name.node.rect[2];
        for action in [Action::PvpReplay(2), Action::PvpRevenge(2)] {
            let [x, y, w, h] = v.hits.iter().find(|a| a.action == action).unwrap().rect;
            assert!(x >= last && x + w <= width as f64 && y >= label.clip.unwrap()[1] && h > 0.);
            assert_eq!(
                v.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(action)
            );
            let mut pressed = v.clone();
            pressed.highlight_pressed(Some(action), [x + w / 2., y + h / 2.]);
            let highlights: Vec<_> = pressed
                .draws
                .iter()
                .filter(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
                .map(|d| d.node.id.as_str())
                .collect();
            let expected = if action == Action::PvpReplay(2) {
                "replay_button"
            } else {
                "row_attacker_child17_revenge_btn"
            };
            assert_eq!(highlights, [expected]);
            last = x + w;
        }
        let disabled: Vec<_> = v
            .draws
            .iter()
            .filter(|d| d.node.id == "row_attacker_child17_revenge_btn" && d.grayscale)
            .collect();
        assert_eq!(disabled.len(), 2);
        assert_eq!(
            v.draws
                .iter()
                .filter(|d| d.node.id == "revenge_label" && d.node.text == revenge.node.text)
                .count(),
            3
        );
        for button in disabled {
            let [x, y, w, h] = button.node.rect;
            assert!(button.opacity > 0);
            assert_eq!(v.hit((x + w / 2.) as i32, (y + h / 2.) as i32), None);
        }
        assert!(v.hits.iter().any(|a| a.action == Action::PvpReplay(3)));
        assert!(
            !v.hits
                .iter()
                .any(|a| matches!(a.action, Action::PvpReplay(1) | Action::PvpRevenge(1 | 3)))
        );
        let answered = online::Defence {
            revenge_replay: Some(4),
            ..defended.clone()
        };
        let incoming = online::Defence {
            id: 5,
            recovery: true,
            ..defended.clone()
        };
        let mut history = View::default();
        interface_pvp::history(
            &mut history,
            &scene,
            &camera,
            &state,
            &[answered, incoming],
            0.,
        );
        for id in [3, 4, 5] {
            let [x, y, w, h] = history
                .hits
                .iter()
                .find(|h| h.action == Action::PvpReplay(id))
                .unwrap()
                .rect;
            assert_eq!(
                history.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(Action::PvpReplay(id))
            );
        }
        assert!(
            !history
                .hits
                .iter()
                .any(|h| matches!(h.action, Action::PvpRevenge(_)))
        );
        assert!(history.draws.iter().any(|d| d.node.id == "defence_no_loss"));
        assert_eq!(
            history
                .draws
                .iter()
                .filter(|d| d.node.id == "defence_honor")
                .map(|d| d.node.text.as_str())
                .collect::<Vec<_>>(),
            ["+1"]
        );
        assert!(history.draws.iter().any(|d| d.node.text
            == if language == 1 {
                "Повтор мести"
            } else {
                "My revenge"
            }));
    }
}

#[test]
fn new_league_cutoff_keeps_the_two_existing_prize_tiers() {
    for version in [4, 5] {
        let prizes = online::reward_schedule(version).unwrap();
        for league in 1..=3 {
            for rank in [1, 10, 11, 50, 51, 100] {
                assert_eq!(
                    online::season_reward(prizes, league, rank),
                    prizes[league][usize::from(rank > 50)]
                );
            }
        }
    }
}

#[test]
fn campaign_ground_keeps_the_mission_grid_and_survives_language_changes() {
    let mut scene = scene();
    let config = scene.combat.as_ref().unwrap();
    if config.campaign_ground.is_empty() {
        return;
    }
    let old = &config.views["tutorial_mission"];
    let details = old.ground_details.clone();
    let terrain = old.terrain.clone();
    scene.select_language(1).unwrap();
    let config = scene.combat.as_ref().unwrap();
    assert!(!config.campaign_ground.contains_key("pvptutorial_1"));
    let view = &config.views["tutorial_mission"];
    assert_eq!(view.terrain, terrain);
    assert_eq!(view.ground_details, details);
    let flash = &config.campaign_ground["tutorial_mission"];
    assert!([details.len(), details.len() + 4].contains(&flash.len()));
    for (a, b) in details.iter().zip(flash.iter()) {
        for i in [0, 1] {
            assert!((a.rect[i] - b.rect[i]).abs() <= 2.);
        }
    }
}

#[test]
fn placement_conflicts_mark_the_single_blocker_and_ignore_the_moving_entity() {
    let scene = scene();
    let mut state = State::seed(&scene, "placement".into()).unwrap();
    let direction = warzone_app_client::world::SE;
    let (x, y) = (0..100)
        .flat_map(|x| (0..100).map(move |y| (x, y)))
        .find(|&(x, y)| {
            state
                .placement_type(&scene, 1007, "", x, y, direction)
                .is_ok()
        })
        .expect("free area for an oil well");
    let mut preview = state
        .building_preview(&scene, 1007, x, y, direction)
        .unwrap();
    let [a, b, w, h] = preview.footprint();
    assert!(w * h > 1.);
    assert!(state.placement_conflicts(&scene, &preview).is_empty());
    let cell = [a as i32, b as i32];
    let mut blocker = state
        .building_preview(&scene, 3001, cell[0], cell[1], direction)
        .unwrap();
    blocker.archived["uid"] = "post".into();
    state.entities.insert("post".into(), blocker.archived);
    assert_eq!(state.placement_conflicts(&scene, &preview), vec![cell]);
    assert!(
        state
            .placement_type(&scene, 1007, "", x, y, direction)
            .is_err()
    );
    preview.uid = "post".into();
    assert!(state.placement_conflicts(&scene, &preview).is_empty());
}

#[test]
#[cfg(new_year_art)]
fn test_postcard_uses_the_notice_amount_and_both_buttons_acknowledge() {
    use warzone_app_client::{
        Camera,
        interface::{Action, View},
        interface_levelup,
    };
    let scene = scene();
    let mut notice = online::LeagueNotice {
        id: 1,
        league: 0,
        rank: 0,
        land_compensation: None,
        new_year: true,
        reward: online::SeasonReward {
            banknotes: 100,
            ..Default::default()
        },
    };
    for (width, height, language, failed, amount, button) in [
        (1920, 1080, 1, false, "100 банкнот", "Забрать"),
        (844, 390, 2, true, "100 banknotes", "Retry"),
    ] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height,
        };
        let mut v = View::default();
        interface_levelup::build_league_award(
            &mut v, &scene, &camera, &notice, language, failed, 0.,
        )
        .unwrap();
        assert!(v.modal);
        assert!(v.draws.iter().any(|d| d.node.text == amount));
        assert!(v.draws.iter().any(|d| d.node.text == button));
        assert!(v.draws.iter().any(|d| d.node.texture == "ok:gift:photo"));
        let mut later = View::default();
        interface_levelup::build_league_award(
            &mut later, &scene, &camera, &notice, language, failed, 1.,
        )
        .unwrap();
        let rotation = |view: &View, texture: &str| {
            view.draws
                .iter()
                .find(|d| d.node.texture == texture)
                .unwrap()
                .node
                .rotation
        };
        assert_ne!(
            rotation(&v, "ok:gift:rays"),
            rotation(&later, "ok:gift:rays")
        );
        for texture in ["ok:gift:medal", "ok:gift:notes", "ok:gift:take"] {
            assert_eq!(rotation(&later, texture), 0.);
        }
        assert_eq!(v.hits.len(), 2);
        for hit in &v.hits {
            let [x, y, w, h] = hit.rect;
            assert!(x >= 0. && y >= 0. && x + w <= width as f64 && y + h <= height as f64);
            assert_eq!(
                v.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(Action::Close)
            );
        }
    }
    notice.new_year = false;
    let mut v = View::default();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 1280,
        height: 720,
    };
    interface_levelup::build_league_award(&mut v, &scene, &camera, &notice, 1, false, 0.).unwrap();
    assert!(
        v.draws
            .iter()
            .all(|d| !d.node.texture.starts_with("ok:gift:"))
    );
}
