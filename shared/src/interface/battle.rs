//! PC and phone deployment frames, troop cards and mission-goals dialog.
//! CHUDBattle.createSoldiersListWnd/updateSoldiersList and MissionGoalsDialog.
#[cfg(ok_hud_preview)]
mod placement;
use crate::{
    Camera, Scene,
    interface::{self, Action, Draw, Hit, View},
    production::State,
};
#[cfg(ok_hud_preview)]
pub use placement::png as placement_png;

pub fn available(scene: &Scene) -> bool {
    scene.interface.as_ref().is_some_and(|c| {
        [
            "deployment",
            "deployment_card",
            "battle_goals",
            "battle_goals_button",
            "battle_hud",
        ]
        .iter()
        .all(|k| c.symbols.contains_key(*k))
    })
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;
    #[test]
    fn skalov_deployment_card_and_both_previews_use_the_hero_model_not_the_placeholder() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "hero-card".into()).unwrap();
        let mut word = 7u32;
        state = state
            .grant_test_skalov(&scene, 2_000_000_000, || {
                word = word.wrapping_mul(1664525).wrapping_add(1013904223);
                Ok(word)
            })
            .unwrap()
            .unwrap();
        let battle = crate::battle::Battle::new(
            scene.combat.as_ref().unwrap(),
            "mission_1",
            state.mission_roster(&scene),
        )
        .unwrap();
        state.mission = Some(crate::mission::Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: scene.camera,
            id: "hero".into(),
            opened: 1,
            reward_eligible: false,
            battle,
        });
        let placeholder = &scene.interface.as_ref().unwrap().unit_thumbs[&crate::online::SKALOV];
        let parts = hero_thumbnail(&scene, crate::online::SKALOV).unwrap();
        let left_facing = &scene.world.as_ref().unwrap().catalog[&crate::online::SKALOV].variants
            [&crate::world::SW];
        assert_eq!(parts[1].1.src, left_facing[1].frame(0.).next().unwrap().src);
        let c = scene.combat.as_ref().unwrap();
        let b = &state.mission.as_ref().unwrap().battle;
        let zone = c.missions["mission_1"]
            .zones
            .iter()
            .find(|z| z.kind == 2)
            .unwrap();
        let cell = (zone.x..zone.x + zone.w)
            .flat_map(|x| (zone.y..zone.y + zone.h).map(move |y| [x, y]))
            .find(|&p| b.placement_cell(c, p, crate::online::SKALOV).is_some())
            .unwrap();
        let mut placed = state.clone();
        let battle = &mut placed.mission.as_mut().unwrap().battle;
        assert!(battle.place(c, cell, crate::online::SKALOV).unwrap());
        let uid = battle
            .units
            .iter()
            .find(|u| u.own && u.id == crate::online::SKALOV)
            .unwrap()
            .uid
            .clone();
        let entity = placed.deployment_entity(&scene, &uid).unwrap().unwrap();
        let [x, y] = scene
            .projection
            .project(cell[0] as f64 + 0.5, cell[1] as f64 + 0.5);
        let camera = Camera {
            x,
            y,
            zoom: 1.65,
            width: 1920,
            height: 1080,
        };
        let s = crate::hud::scale(&camera);
        let drag = [
            (960. - 2. * s).round() as i32,
            (540. - 25. * s).round() as i32,
        ];
        for pointer in [
            None,
            Some(DeploymentPointer::Drag(crate::online::SKALOV, drag)),
            Some(DeploymentPointer::Click(crate::online::SKALOV, [960, 540])),
        ] {
            let view = build(&scene, &state, &camera, 0., pointer).unwrap();
            assert_eq!(view.draw_direct, pointer.is_some());
            let hero: Vec<_> = view
                .draws
                .iter()
                .filter(|d| d.node.parents.contains(&"deployment_card_2100".to_string()))
                .collect();
            assert!(!hero.is_empty());
            assert!(hero.iter().all(|d| d.node.texture != *placeholder));
            assert!(
                hero.iter().all(|d| parts
                    .iter()
                    .any(|(texture, part)| d.node.texture == *texture
                        && d.node.source == Some(part.src)))
            );
            assert!(
                hero.iter()
                    .all(|d| d.node.rect[2] > 0. && d.node.rect[3] > 0.)
            );
            let shadow = hero
                .iter()
                .find(|d| d.node.id == "deployment_unit_2100_0")
                .unwrap();
            let centre = [
                shadow.node.rect[0] + shadow.node.rect[2] / 2.,
                shadow.node.rect[1] + shadow.node.rect[3] / 2.,
            ];
            let ground = view
                .draws
                .iter()
                .filter(|d| d.node.id == "thumbnail_place_ground")
                .min_by(|a, b| {
                    (a.node.rect[0] + a.node.rect[2] / 2. - centre[0])
                        .abs()
                        .total_cmp(&(b.node.rect[0] + b.node.rect[2] / 2. - centre[0]).abs())
                })
                .unwrap();
            assert!((centre[0] - ground.node.rect[0] - ground.node.rect[2] / 2.).abs() < 0.01);
            assert!((centre[1] - ground.node.rect[1] - ground.node.rect[3] / 2.).abs() < 0.01);
            assert_eq!(
                hero.iter()
                    .filter(|d| d.node.id.starts_with("deployment_drag_"))
                    .count(),
                if pointer.is_some() { parts.len() } else { 0 }
            );
            assert!(
                !view
                    .draws
                    .iter()
                    .any(|d| d.node.id == "flash_battle_cell" || d.node.kind == "deployment_tile")
            );
            let mut ghost = view
                .draws
                .iter()
                .filter(|d| d.node.id == "deployment_ghost");
            if pointer.is_some() {
                let origin = scene.projection.project(entity.x, entity.y);
                assert!(!entity.tracks.is_empty());
                for track in &entity.tracks {
                    for part in track.frame(0.) {
                        let draw = ghost.next().unwrap();
                        let [x, y, w, h] = part.rect;
                        let p = camera.screen([origin[0] + x, origin[1] + y]);
                        assert_eq!(draw.node.texture, track.texture);
                        assert_eq!(draw.node.source, Some(part.src));
                        assert_eq!(
                            draw.node.rect,
                            [p[0], p[1], w * camera.zoom, h * camera.zoom]
                        );
                        assert_eq!(draw.opacity, 128);
                    }
                }
            }
            assert!(ghost.next().is_none());
        }
    }
}
pub fn types(scene: &Scene, state: &State) -> Vec<u32> {
    let Some(m) = &state.mission else {
        return vec![];
    };
    let ids = crate::battle_selection::types(&m.battle);
    #[cfg(ok_hud_preview)]
    if m.battle.tutorial.is_none() && m.battle.phase == "placement" {
        let mut ids = ids;
        placement::sort(scene, state, &mut ids);
        return ids;
    }
    let _ = scene;
    ids
}

pub fn scroll_step(camera: &Camera) -> f64 {
    #[cfg(ok_hud_preview)]
    {
        113. * placement::scale(camera)
    }
    #[cfg(not(ok_hud_preview))]
    {
        let _ = camera;
        60.
    }
}

pub fn bottom_top(scene: &Scene, camera: &Camera) -> f64 {
    #[cfg(ok_hud_preview)]
    if crate::hud::panel(camera).is_some() {
        return camera.height as f64 - 124. * placement::scale(camera);
    }
    let s = crate::hud::scale(camera);
    let h = scene
        .interface
        .as_ref()
        .and_then(|c| c.symbols.get("deployment"))
        .map_or(96.075, |s| s.size[1]);
    camera.height as f64 - (h - 13.) * s
}
// The IPA's file named skalov_yellow_thumb actually contains an outhouse.
// Draw the hero from his original idle sprites instead, including its shadow.
// This also keeps the deployment card and cursor preview consistent.
pub(crate) fn hero_thumbnail(scene: &Scene, id: u32) -> Option<Vec<(&str, crate::Sprite)>> {
    if id != crate::online::SKALOV {
        return None;
    }
    let tracks = scene
        .world
        .as_ref()?
        .catalog
        .get(&id)?
        .variants
        .get(&crate::world::SW)?;
    Some(
        tracks
            .iter()
            .flat_map(|track| {
                track
                    .frame(0.)
                    .map(move |sprite| (track.texture.as_str(), sprite))
            })
            .collect(),
    )
}
pub(crate) fn hero_bounds(parts: &[(&str, crate::Sprite)]) -> [f64; 4] {
    let left = parts
        .iter()
        .map(|(_, p)| p.rect[0])
        .fold(f64::INFINITY, f64::min);
    let top = parts
        .iter()
        .map(|(_, p)| p.rect[1])
        .fold(f64::INFINITY, f64::min);
    let right = parts
        .iter()
        .map(|(_, p)| p.rect[0] + p.rect[2])
        .fold(f64::NEG_INFINITY, f64::max);
    let bottom = parts
        .iter()
        .map(|(_, p)| p.rect[1] + p.rect[3])
        .fold(f64::NEG_INFINITY, f64::max);
    [left, top, right - left, bottom - top]
}
enum Thumbnail {
    Drag,
    Card { clip: Option<[f64; 4]>, opacity: u8 },
}

fn thumbnail(
    v: &mut View,
    scene: &Scene,
    state: &State,
    id: u32,
    rect: [f64; 4],
    style: Thumbnail,
) {
    let (clip, opacity, drag) = match style {
        Thumbnail::Drag => (None, 255, true),
        Thumbnail::Card { clip, opacity } => (clip, opacity, false),
    };
    if let Some(parts) = hero_thumbnail(scene, id).filter(|p| !p.is_empty()) {
        let bounds = hero_bounds(&parts);
        let mut ratio = (rect[2] / bounds[2]).min(rect[3] / bounds[3]);
        let mut origin = [
            rect[0] + (rect[2] - bounds[2] * ratio) / 2.,
            rect[1] + (rect[3] - bounds[3] * ratio) / 2.,
        ];
        let card = &scene.interface.as_ref().unwrap().symbols["deployment_card"];
        if !drag {
            let frame = card.frames["thumbnail_place"];
            let ground = card.frames["thumbnail_place_ground"];
            let scale = rect[2] / frame[2];
            let anchor = [
                rect[0] + (ground[0] + ground[2] / 2. - frame[0]) * scale,
                rect[1] + (ground[1] + ground[3] / 2. - frame[1]) * scale,
            ];
            // World tracks put the shadow first. Align its centre to the
            // grass platform, and fit the model above that point rather than
            // centring the whole sprite in the card's image rectangle.
            let shadow = parts[0].1.rect;
            let foot = [shadow[0] + shadow[2] / 2., shadow[1] + shadow[3] / 2.];
            ratio = ratio.min((anchor[1] - rect[1]) / (foot[1] - bounds[1]));
            origin = [
                anchor[0] - (foot[0] - bounds[0]) * ratio,
                anchor[1] - (foot[1] - bounds[1]) * ratio,
            ];
        }
        let template = card.nodes.iter().find(|n| n.kind == "image").unwrap();
        for (index, (texture, part)) in parts.into_iter().enumerate() {
            let mut node = template.clone();
            node.id = if drag {
                format!("deployment_drag_{index}")
            } else {
                format!("deployment_unit_{id}_{index}")
            };
            node.parents = vec![format!("deployment_card_{id}")];
            node.texture = texture.into();
            node.source = Some(part.src);
            node.rect = [
                origin[0] + (part.rect[0] - bounds[0]) * ratio,
                origin[1] + (part.rect[1] - bounds[1]) * ratio,
                part.rect[2] * ratio,
                part.rect[3] * ratio,
            ];
            v.draws.push(Draw {
                node,
                clip,
                progress: 1.,
                opacity,
                grayscale: false,
            });
        }
        return;
    }
    let Some(texture) = state.mission_unit_thumbnail(scene, id) else {
        return;
    };
    let c = scene.interface.as_ref().unwrap();
    let meta = &scene.textures[texture];
    let ratio = (rect[2] / meta.width as f64).min(rect[3] / meta.height as f64);
    let (w, h) = (meta.width as f64 * ratio, meta.height as f64 * ratio);
    let mut node = c.symbols["deployment_card"]
        .nodes
        .iter()
        .find(|n| n.kind == "image")
        .unwrap()
        .clone();
    node.texture = texture.into();
    node.source = None;
    node.id = if drag {
        "deployment_drag".into()
    } else {
        format!("deployment_unit_{id}")
    };
    node.parents = vec![format!("deployment_card_{id}")];
    node.rect = [
        rect[0] + (rect[2] - w) * 0.5,
        rect[1] + (rect[3] - h) * 0.5,
        w,
        h,
    ];
    v.draws.push(Draw {
        node,
        clip,
        progress: 1.,
        opacity,
        grayscale: false,
    });
}
/// The historical drop point is below the finger, not the thumbnail center.
/// CHUDBattle.onButtonSoldierDragFinish uses (+2,+25) logical points.
pub fn drop_cell(scene: &Scene, camera: &Camera, point: [i32; 2]) -> [i32; 2] {
    let s = crate::hud::scale(camera);
    placement_cell(
        scene,
        camera,
        [point[0] as f64 + 2. * s, point[1] as f64 + 25. * s],
    )
}
pub fn placement_cell(scene: &Scene, camera: &Camera, point: [f64; 2]) -> [i32; 2] {
    let w = camera.world(point);
    let p = scene.projection.inverse(w[0], w[1]);
    [(p[0] + 1e-9).floor() as i32, (p[1] + 1e-9).floor() as i32]
}
#[derive(Clone, Copy)]
pub enum DeploymentPointer {
    Drag(u32, [i32; 2]),
    Click(u32, [i32; 2]),
}
/// Preview the same friendly idle pose that will be installed by place or
/// reposition. The caller has already validated and snapped the cell.
pub fn deployment_model(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    id: u32,
    cell: [i32; 2],
) -> Option<()> {
    let c = scene.combat.as_ref()?;
    let b = &state.mission.as_ref()?.battle;
    let facing = if b.tutorial.is_some() {
        "se"
    } else {
        b.landing_direction(c, cell)
    };
    let model = state.mission_upgraded_model(scene, id);
    let tracks = c.unit_tracks(id, model, false, facing, "idle")?;
    let position = scene.projection.project(cell[0] as f64, cell[1] as f64);
    let first = v.draws.len();
    for track in tracks {
        crate::battle_selection::sprite(
            v,
            scene,
            camera,
            track,
            position,
            0.,
            crate::battle_selection::MarkerLayer::Overlay(128),
        )?;
    }
    for draw in &mut v.draws[first..] {
        draw.node.id = "deployment_ghost".into();
    }
    // Draw above terrain and units but behind the roster, HUD and dialogs.
    let count = v.draws.len() - first;
    if count == 0 {
        return None;
    }
    v.draws.rotate_right(count);
    v.deployment_ghost_cell = Some(cell);
    v.draw_direct = true;
    Some(())
}
pub fn return_thumbnail(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    id: u32,
    p: [i32; 2],
) {
    v.draw_direct = true;
    let size = placement_thumbnail_size(camera);
    thumbnail(
        v,
        scene,
        state,
        id,
        [p[0] as f64 - size / 2., p[1] as f64 - size / 2., size, size],
        Thumbnail::Drag,
    );
}
fn placement_thumbnail_size(camera: &Camera) -> f64 {
    36. * crate::hud::scale(camera)
}

/// BattleUnitItemRender changes the whole card on mouse-over. Resolve the
/// visible hit *after* scrolling and overlays, including partially clipped slots.
pub fn hover_card(
    view: &mut View,
    pointer: [f64; 2],
    _scene: &Scene,
    _state: &State,
    _camera: &Camera,
) {
    if view.modal || view.deployment_slots.is_empty() {
        return;
    }
    let Some(Action::Choose(index)) = view.hit(pointer[0] as i32, pointer[1] as i32) else {
        return;
    };
    let card = format!("deployment_slot_{index}");
    for d in &mut view.draws {
        if d.node.parents.contains(&card) {
            d.node.parents.push("source_deployment_hover".into());
        }
    }
    #[cfg(ok_hud_preview)]
    if view.draws.iter().any(|d| d.node.id == "placement_menu") {
        placement::tooltip(view, _scene, _state, _camera, index);
    }
}

/// Only ordinary campaign missions have a MissionGoalsDialog.
pub fn has_goals(state: &State) -> bool {
    state
        .mission
        .as_ref()
        .is_some_and(|s| s.battle.is_campaign() && s.battle.result.is_none())
}

/// Scouting is a view of the current draft. It never submits or resets it.
pub fn scout(scene: &Scene, state: &State, camera: &Camera) -> Option<View> {
    let b = &state.mission.as_ref()?.battle;
    if !cfg!(ok_hud_preview)
        || b.phase != "placement"
        || b.result.is_some()
        || b.tutorial.is_some()
        || b.mission != crate::online::RAID
        || !available(scene)
        || scene
            .combat
            .as_ref()?
            .missions
            .get(&b.mission)?
            .opponent
            .as_ref()?
            .recovery
            .is_some()
    {
        return None;
    }
    #[cfg(ok_hud_preview)]
    {
        placement::scout(scene, state, camera)
    }
    #[cfg(not(ok_hud_preview))]
    {
        let _ = camera;
        None
    }
}

pub fn build(
    scene: &Scene,
    state: &State,
    camera: &Camera,
    scroll: f64,
    pointer: Option<DeploymentPointer>,
) -> Option<View> {
    if !available(scene) {
        return None;
    };
    let session = state.mission.as_ref()?;
    let b = &session.battle;
    let c = scene.interface.as_ref()?;
    let s = crate::hud::scale(camera);
    let mut v = View::default();
    if b.pvp.is_some() {
        crate::interface_pvp::arena(&mut v, scene, state, camera);
    }
    if b.pvp_intro_active(scene.combat.as_ref()?) {
        return Some(v);
    }
    // Tutorials.showTutorial first reveals deployment at ID100 (index4).
    // Its introductory portrait owns the screen before that; ordinary mission
    // goals / pause affordances are unavailable during the scripted lesson.
    if b.tutorial.as_ref().is_some_and(|t| t.index < 4) {
        return Some(v);
    }
    if has_goals(state) {
        let flag = &c.symbols["battle_goals_button"];
        v.add(flag, [33., 85.], s, |_| true, |_| None, None);
        v.button(flag, "goals_button", [33., 85.], s, Action::Quest(0));
    }
    if b.phase != "placement" || b.result.is_some() {
        let finish_button = b.result.is_some() || b.pvp_score().is_some_and(|s| s.stars > 0);
        let root = &c.symbols["battle_hud"];
        let o = [
            camera.width as f64 / s - root.size[0] - 5.,
            camera.height as f64 / s - root.size[1],
        ];
        v.add(
            root,
            o,
            s,
            |n| {
                !n.parents.iter().any(|p| {
                    if finish_button {
                        p == "defeat_btn"
                    } else {
                        p == "endbattle_btn"
                    }
                })
            },
            |_| Some(String::new()),
            None,
        );
        let remaining = b.maneuvers_remaining();
        if remaining > 0 {
            let width = camera.width as f64 / s;
            let height = camera.height as f64 / s;
            let tiles = crate::tuning::HYENA_MANEUVER_TILES;
            let text = match (state.language_id(), remaining) {
                (1, 1) if tiles % 10 == 1 && tiles != 11 => {
                    format_msg!(
                        battle.move_up_to_tiles_tile_after_firing,
                        state.language_id(),
                        tiles = tiles
                    )
                }
                (1, 1) => format!(
                    msg!(battle.move_up_to_tiles_tiles_after_firing, ru),
                    tiles = tiles
                ),
                (_, 1) if tiles == 1 => format!(
                    msg!(battle.move_up_to_tiles_tile_after_firing, en),
                    tiles = tiles
                ),
                (_, 1) => format!(
                    msg!(battle.move_up_to_tiles_tiles_after_firing, en),
                    tiles = tiles
                ),
                (1, n) => format!(msg!(battle.maneuvers_left_n, ru), n = n),
                (_, n) => format!(msg!(battle.maneuvers_left_n, en), n = n),
            };
            let mut hint = crate::interface_pvp::label(
                "maneuver_hint",
                text,
                [4., height - root.size[1] - 23., width - 8., 20.],
                13.,
                0xfff9d5,
                "center",
            );
            hint.font_family = "Franklin Gothic Demi Cond".into();
            hint.glow = Some(crate::interface_pvp::row_text_effect(0x201900, 6., 2., 0.));
            crate::interface_pvp::draw(&mut v, hint, s, None);
        }
        v.button(root, "skipmove_btn", o, s, Action::Primary);
        v.button(root, "tobase_btn", o, s, Action::Close);
        v.button(
            root,
            if finish_button {
                "endbattle_btn"
            } else {
                "defeat_btn"
            },
            o,
            s,
            Action::Cancel,
        );
        v.blocks
            .push([o[0] * s, o[1] * s, root.size[0] * s, root.size[1] * s]);
        return Some(v);
    };
    let pvp_confirm = (b.mission == crate::online::RAID
        && scene
            .combat
            .as_ref()?
            .missions
            .get(&b.mission)?
            .opponent
            .as_ref()
            .is_none_or(|o| o.recovery.is_none()))
    .then(|| c.symbols.get("pvp_confirm"))
    .flatten();
    let pc = cfg!(ok_hud_preview) && b.tutorial.is_none();
    if pc {
        #[cfg(ok_hud_preview)]
        placement::panel(&mut v, scene, state, camera, scroll, pointer);
    } else {
        phone_placement(&mut v, scene, state, camera, scroll, pointer, pvp_confirm)?;
    }
    if let Some(pointer) = pointer {
        // Use the exact same anchors as the two release paths.
        let (id, point, cell) = match pointer {
            DeploymentPointer::Drag(id, p) => (id, p.map(f64::from), drop_cell(scene, camera, p)),
            DeploymentPointer::Click(id, p) => {
                let point = p.map(f64::from);
                (id, point, placement_cell(scene, camera, point))
            }
        };
        let click = matches!(pointer, DeploymentPointer::Click(..));
        let allowed = b.placement_cell(scene.combat.as_ref()?, cell, id);
        {
            let [x, y] = point.map(|p| p as i32);
            if b.available(id) == 0
                || !(0..camera.width as i32).contains(&x)
                || !(0..camera.height as i32).contains(&y)
            {
                return Some(v);
            }
            if let Some(preview) = allowed
                && (!click
                    || !v.blocks(x, y)
                        && v.hit(x, y).is_none()
                        && !crate::hud::blocks_point(scene, camera, x, y))
            {
                deployment_model(&mut v, scene, state, camera, id, preview);
            }
        }
        // The portrait follows the pointer even outside the landing zone.
        // Only the translucent model is snapped to a valid deployment cell.
        v.draw_direct = true;
        if click {
            let size = placement_thumbnail_size(camera);
            let left = if point[0] + 10. * s + size <= f64::from(camera.width) {
                point[0] + 10. * s
            } else {
                (point[0] - 10. * s - size).max(0.)
            };
            thumbnail(
                &mut v,
                scene,
                state,
                id,
                [left, (point[1] - size).max(0.), size, size],
                Thumbnail::Drag,
            );
        } else {
            return_thumbnail(&mut v, scene, state, camera, id, point.map(|p| p as i32));
        }
    }
    Some(v)
}
pub fn goals(v: &mut View, scene: &Scene, state: &State, camera: &Camera) {
    let Some(session) = &state.mission else {
        return;
    };
    let Some(c) = &scene.interface else { return };
    let Some(root) = c.symbols.get("battle_goals") else {
        return;
    };
    let m = &scene.combat.as_ref().unwrap().missions[&session.battle.mission];
    let objectives: Vec<_> = session
        .battle
        .triggers
        .iter()
        .filter_map(|t| {
            t.actions
                .iter()
                .find(|a| a["name"] == "Complete_Objective")
                .map(|a| {
                    (
                        a["data"]["lang"].as_str().unwrap_or(""),
                        t.done.iter().all(|d| *d),
                    )
                })
        })
        .take(3)
        .collect();
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    v.popup_shade(&root.nodes[0], camera);
    let s = crate::hud::scale(camera);
    let o = [
        (camera.width as f64 / s - root.size[0]) * 0.5,
        (camera.height as f64 / s - root.size[1]) * 0.5,
    ];
    let mut root = root.clone();
    for n in &mut root.nodes {
        if n.id == "hint_txt" {
            n.parents.push("source_center_lines".into());
        }
    }
    v.add(
        &root,
        o,
        s,
        |n| {
            if n.id == "arrowLeft" {
                return false;
            };
            for i in 1..=3 {
                if n.parents
                    .iter()
                    .any(|p| p == &format!("goal{i}_circle") || p == &format!("goal{i}_txt"))
                {
                    return i <= objectives.len();
                };
                if n.parents.iter().any(|p| p == &format!("goal{i}_ico")) {
                    return objectives.get(i - 1).is_some_and(|(_, done)| *done);
                };
            }
            true
        },
        |n| {
            Some(match n.id.as_str() {
                "header_txt" => {
                    interface::lang(scene, &format!("#item_{}_name", m.mission_id), &m.title).into()
                }
                "hint_txt" => {
                    interface::lang(scene, &format!("#item_{}_DESCRIPTION", m.mission_id), "")
                        .into()
                }
                "goals_txt" => interface::lang(scene, "#mission_goals", "").into(),
                id => (1..=3)
                    .find(|i| id == format!("goal{i}_txt"))
                    .and_then(|i| objectives.get(i - 1))
                    .map(|(key, _)| interface::lang(scene, key, key).into())
                    .unwrap_or_default(),
            })
        },
        None,
    );
    v.button(&root, "close_btn", o, s, Action::Close);
}

fn phone_placement(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    scroll: f64,
    pointer: Option<DeploymentPointer>,
    pvp_confirm: Option<&interface::Symbol>,
) -> Option<()> {
    let b = &state.mission.as_ref()?.battle;
    let c = scene.interface.as_ref()?;
    let s = crate::hud::scale(camera);
    let responsive = interface::wide_panel(
        &c.symbols["deployment"],
        camera,
        &["battlestart_btn", "battlestart_txt", "battlereturn_btn"],
    );
    let root = &responsive;
    let o = [
        camera.width as f64 / s - root.size[0],
        camera.height as f64 / s - root.size[1],
    ];
    v.add(
        root,
        o,
        s,
        |n| {
            !n.parents.iter().any(|p| {
                p == "dragHintArea"
                    || pvp_confirm.is_some()
                        && ["battlestart_btn", "battlereturn_btn"].contains(&p.as_str())
            })
        },
        |n| {
            Some(match n.id.as_str() {
                "battlestart_txt" => {
                    interface::lang(scene, "#battle_place_ready_btn", msg!(battle.fight, ru)).into()
                }
                "battlereturn_txt" => interface::lang(scene, "#battle_place_home_btn", "").into(),
                _ => String::new(),
            })
        },
        None,
    );
    let pvp_button_inset = 9.;
    if let Some(confirm) = pvp_confirm {
        let width = camera.width as f64 / s;
        let start = root.buttons["battlestart_btn"];
        let attack = confirm.buttons["button_attack"];
        let own = [
            width - 401. - pvp_button_inset,
            o[1] + start[1] + start[3] - attack[1] - attack[3] - 5.,
        ];
        let price = crate::pvp::match_price(state.resources["level"])
            .ok()?
            .to_string();
        let first = v.draws.len();
        v.add(
            confirm,
            own,
            s,
            |n| !n.parents.is_empty() && !n.parents.iter().any(|p| p == "close_btn"),
            |n| {
                Some(match n.id.as_str() {
                    "Attack" => {
                        interface::lang(scene, "#battle_place_ready_btn", msg!(battle.fight, ru))
                            .into()
                    }
                    "next_opponentFind" => {
                        interface::lang(scene, "#pvp_get_next", msg!(battle.next_opponent, en))
                            .into()
                    }
                    "play_moneyPrice" => price.clone(),
                    _ => String::new(),
                })
            },
            None,
        );
        // The blue button has the coin baked into its texture. Reserve its
        // left edge even when a localized label needs nearly the whole line.
        if let Some(title) = v.draws[first..]
            .iter_mut()
            .find(|d| d.node.id == "next_opponentFind")
        {
            title.node.rect[2] = 88. * s;
        }
        v.button(confirm, "button_attack", own, s, Action::Primary);
        v.button(confirm, "button_findNext", own, s, Action::NextOpponent);
        let back = root.buttons["battlereturn_btn"];
        let close = confirm.buttons["close_btn"];
        let edge = [o[0] + back[0] - close[0], o[1] + back[1] - close[1]];
        v.add(
            confirm,
            edge,
            s,
            |n| n.parents.iter().any(|p| p == "close_btn"),
            |_| None,
            None,
        );
        v.button(confirm, "close_btn", edge, s, Action::Close);
    } else {
        v.button(root, "battlestart_btn", o, s, Action::Primary);
        v.button(root, "battlereturn_btn", o, s, Action::Close);
    }
    v.blocks.push([
        0.,
        bottom_top(scene, camera),
        camera.width as f64,
        camera.height as f64 - bottom_top(scene, camera),
    ]);
    let ids = types(scene, state);
    // Keep the first card about 45 points from the visible left edge. The
    // authored panel is right-aligned and can extend past that edge.
    let first = 45. - o[0];
    let width = root.size[0]
        - if pvp_confirm.is_some() {
            322. + pvp_button_inset
        } else {
            130.
        };
    v.scroll_max = ((first + ids.len() as f64 * 74. - width).max(0.)) * s;
    let shift = scroll / s;
    let clip = [o[0] * s, o[1] * s, width * s, root.size[1] * s];
    let template = &c.symbols["deployment_card"];
    let active_id = pointer.map(|p| match p {
        DeploymentPointer::Drag(id, _) | DeploymentPointer::Click(id, _) => id,
    });
    for (index, id) in ids.iter().enumerate() {
        let count = b.available(*id);
        let center = [
            first + index as f64 * 74. - shift,
            (root.size[1] - 34.).trunc(),
        ];
        let origin = [
            o[0] + center[0] - template.size[0] * 0.5,
            o[1] + center[1] - template.size[1] * 0.5 - 5.,
        ];
        let name = interface::lang(scene, &format!("#item_{id}_name"), "");
        let card_start = v.draws.len();
        let mut t = template.clone();
        if name.encode_utf16().count() > 10 {
            for n in &mut t.nodes {
                if n.id == "unit_name" {
                    n.rect[1] -= 2.;
                    n.rect[3] += 10.;
                }
            }
        }
        v.add(
            &t,
            origin,
            s,
            |_| true,
            |n| {
                Some(match n.id.as_str() {
                    "unit_name" => name.into(),
                    "unit_counter" => count.to_string(),
                    _ => String::new(),
                })
            },
            Some(clip),
        );
        let r = t.frames["thumbnail_place"];
        let rect = [
            (origin[0] + r[0]) * s,
            (origin[1] + r[1]) * s,
            r[2] * s,
            r[3] * s,
        ];
        let x0 = (origin[0] * s).max(clip[0]).max(0.);
        let x1 = ((origin[0] + template.size[0]) * s)
            .min(clip[0] + clip[2])
            .min(camera.width as f64);
        let y0 = (origin[1] * s).max(bottom_top(scene, camera));
        if x1 > x0 {
            let slot = [x0, y0, x1 - x0, camera.height as f64 - y0];
            v.deployment_slots.push((*id, slot));
            if count > 0 {
                v.hits.push(Hit {
                    action: Action::Choose(index),
                    rect: slot,
                });
            }
        }
        let current_click =
            matches!(pointer, Some(DeploymentPointer::Click(kind, _)) if kind == *id);
        let thumbnail_index = v.draws.len();
        thumbnail(
            v,
            scene,
            state,
            *id,
            rect,
            Thumbnail::Card {
                clip: Some(clip),
                opacity: match (count > 0, active_id == Some(*id), current_click) {
                    (true, false, _) => 255,
                    (true, true, true) => 175,
                    _ => 102,
                },
            },
        );
        if current_click {
            for draw in &mut v.draws[thumbnail_index..] {
                draw.grayscale = true;
            }
        } else if count > 0 && x1 > x0 {
            // Text is already white. Include the ground and all model parts,
            // never the separate pointer portrait or the translucent world unit.
            for d in &mut v.draws[card_start..] {
                if d.node.kind == "image" {
                    d.node.parents.push(format!("deployment_slot_{index}"));
                }
            }
        }
    }
    Some(())
}
