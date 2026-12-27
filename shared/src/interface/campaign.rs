//! Original MissionsDialog map and MissionInfoDialog poster. The authored map
//! pivots and source placement constants are independent of the base camera.
use crate::{
    Camera, Scene,
    interface::{self, Action, Hit, Symbol, View},
    production::State,
};

#[derive(serde::Deserialize)]
pub(crate) struct FlashMap {
    tiles: [String; 2],
}

impl FlashMap {
    pub(crate) fn apply(self, scene: &mut Scene) -> Result<(), String> {
        let Some(map) = scene
            .interface
            .as_mut()
            .and_then(|ui| ui.symbols.get_mut("campaign_map"))
        else {
            return Ok(());
        };
        let [template] = map.nodes.as_slice() else {
            return Err("Unexpected campaign map template".into());
        };
        // The SWF's map_objects origin is (1148, 700) in the exported bitmap.
        // Align it at half scale with the IPA mission anchor (453, 343), keeping
        // mission positions, guidance, hit targets and the initial view intact.
        let x = 453. - 1148. / 2.;
        let y = 343. - 700. / 2.;
        let mut nodes = Vec::new();
        for (i, texture) in self.tiles.into_iter().enumerate() {
            if !scene
                .textures
                .get(&texture)
                .is_some_and(|t| (t.width, t.height) == (1336, 1836))
            {
                return Err("Missing or invalid campaign map tile".into());
            }
            let mut tile = template.clone();
            tile.texture = texture;
            tile.source = None;
            // Share one logical pixel to cover rounding of adjacent SDL rects.
            tile.rect = [x + i as f64 * 667., y, 668., 918.];
            nodes.push(tile);
        }
        map.size = [1335., 918.];
        map.frames
            .insert("map".into(), [x, y, map.size[0], map.size[1]]);
        map.nodes = nodes;
        Ok(())
    }
}

fn reset(v: &mut View) {
    v.draws.clear();
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
}
pub fn available(scene: &Scene) -> bool {
    scene
        .interface
        .as_ref()
        .is_some_and(|c| c.symbols.contains_key("campaign_map"))
}
pub fn initial_offset() -> [f64; 2] {
    [790. / 6., 692. * 0.5 - 30.]
}

/// Keep both ends in map points. Resize and rotation change the viewport,
/// so clamp the start and recompute the destination before interpolating.
pub fn pan_offset(
    scene: &Scene,
    camera: &Camera,
    from: [f64; 2],
    selected: usize,
    elapsed: f64,
) -> Option<([f64; 2], bool)> {
    let m = scene.combat.as_ref()?.campaign().nth(selected)?;
    let s = crate::hud::scale(camera);
    let from = clamp_offset(scene, camera, from);
    let to = clamp_offset(
        scene,
        camera,
        [
            453. + (f64::from(m.map_position[0]) - f64::from(camera.width) / s) * 0.5,
            343. + (f64::from(m.map_position[1]) - f64::from(camera.height) / s) * 0.5,
        ],
    );
    if elapsed >= 0.5 || (to[0] - from[0]).hypot(to[1] - from[1]) * s < 1. {
        return Some((to, true));
    }
    let t = (elapsed / 0.5).clamp(0., 1.);
    let eased = t * t * (3. - 2. * t);
    Some((
        std::array::from_fn(|i| from[i] + (to[i] - from[i]) * eased),
        false,
    ))
}

pub fn clamp_offset(scene: &Scene, camera: &Camera, offset: [f64; 2]) -> [f64; 2] {
    let [x, y, w, h] = scene
        .interface
        .as_ref()
        .and_then(|ui| ui.symbols.get("campaign_map"))
        .and_then(|map| map.frames.get("map"))
        .copied()
        .unwrap_or([0., 0., 790., 692.]);
    let s = crate::hud::scale(camera);
    [
        offset[0].clamp(x, x + (w - camera.width as f64 / s).max(0.)),
        offset[1].clamp(y, y + (h - camera.height as f64 / s).max(0.)),
    ]
}
fn marker_origin(symbol: &Symbol, center: [f64; 2], pivot: [f64; 2], offset: [f64; 2]) -> [f64; 2] {
    [
        center[0] - symbol.size[0] * 0.5 - pivot[0] - offset[0],
        center[1] - symbol.size[1] * 0.5 - pivot[1] - offset[1],
    ]
}
pub fn build(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    briefing: Option<usize>,
    offset: [f64; 2],
    seconds: f64,
) -> bool {
    let Some(c) = &scene.interface else {
        return false;
    };
    let Some(combat) = &scene.combat else {
        return false;
    };
    let Some(root) = c.symbols.get("campaign_map") else {
        return false;
    };
    let s = crate::hud::scale(camera);
    reset(v);
    let offset = clamp_offset(scene, camera, offset);
    v.add(root, [-offset[0], -offset[1]], s, |_| true, |_| None, None);
    let next = state
        .mission
        .as_ref()
        .filter(|_| state.mission_paused())
        .and_then(|session| {
            combat
                .campaign_names()
                .position(|name| name == &session.battle.mission)
        })
        .or_else(|| {
            combat.campaign().position(|m| {
                state.mission_access(scene, &m.mission).is_ok()
                    && !state
                        .systems
                        .as_ref()
                        .is_some_and(|p| p.flag(&format!("Mission-{}", m.mission_id)))
            })
        });
    let mut callout = None;
    for (index, m) in combat.campaign().enumerate() {
        let (key, pivot, raise) = match m.map_marker.as_str() {
            "bc_gui_020_map_marker_big" => ("campaign_missionBigItem", [-17., -64.], 30.),
            "bc_gui_020_map_marker_zombie" => ("campaign_missionZombieItem", [-26., -56.], 30.),
            _ => ("campaign_missionItem", [-19.5, -18.5], 3.),
        };
        let t = &c.symbols[key];
        let center = [
            453. + m.map_position[0] as f64 * 0.5,
            343. + m.map_position[1] as f64 * 0.5 - raise,
        ];
        let o = marker_origin(t, center, pivot, offset);
        let complete = state
            .systems
            .as_ref()
            .is_some_and(|p| p.flag(&format!("Mission-{}", m.mission_id)));
        let button = if complete {
            "buttonBlue"
        } else if state.mission_access(scene, &m.mission).is_ok() {
            "buttonRed"
        } else {
            "buttonBlack"
        };
        let start = v.draws.len();
        v.add(
            t,
            o,
            s,
            |n| n.parents.iter().any(|p| p == button),
            |_| None,
            None,
        );
        let marker = format!("source_mission_marker_{index}");
        for draw in &mut v.draws[start..] {
            draw.node.parents.push(marker.clone());
        }
        v.button(t, button, o, s, Action::MissionSelect(index));
        if next == Some(index) {
            callout = Some((index, center));
        }
    }
    // MissionsDialog appends nextMission only after every marker. Its drawing
    // and tap recognizer must both win overlaps with adjacent locked markers.
    if let Some((index, center)) = callout {
        let resuming = state.mission_paused()
            && combat.campaign().nth(index).is_some_and(|m| {
                state
                    .mission
                    .as_ref()
                    .is_some_and(|session| session.battle.mission == m.mission)
            });
        let t = if resuming {
            c.symbols
                .get("campaign_resumeMission")
                .unwrap_or(&c.symbols["campaign_nextMission"])
        } else {
            &c.symbols["campaign_nextMission"]
        };
        let bob = (seconds.rem_euclid(2.) - 1.).abs() * 10.;
        let o = marker_origin(
            t,
            [center[0], center[1] - 45. - bob],
            [-41.8375, -48.4375],
            offset,
        );
        v.add(
            t,
            o,
            s,
            |_| true,
            |n| {
                Some(
                    if n.id == "nextmission_txt" || n.id == "resumemission_txt" {
                        if resuming {
                            interface::lang(
                                scene,
                                "#resume_mission",
                                msg!(campaign.resume_mission, ru),
                            )
                            .into()
                        } else {
                            interface::lang(scene, "#next_mission", msg!(campaign.new_mission, ru))
                                .into()
                        }
                    } else {
                        String::new()
                    },
                )
            },
            None,
        );
        // Bind the recognizer to the same artwork that moves with the callout.
        if let Some(context) = t.nodes.iter().find(|n| n.id == "context") {
            let [x, y, w, h] = context.rect;
            v.hits.push(Hit {
                action: Action::MissionSelect(index),
                rect: [(o[0] + x) * s, (o[1] + y) * s, w * s, h * s],
            });
        }
    }
    let menu = &c.symbols["campaign_menu"];
    let o = [camera.width as f64 / s, camera.height as f64 / s];
    v.add(menu, o, s, |_| true, |_| None, None);
    v.button(menu, "mainmenu_btn", o, s, Action::Close);
    if let Some(selected) = briefing {
        // The info dialog belongs to MissionsDialog. Keep the same campaign
        // offset underneath it, but prevent taps from reaching its markers/menu.
        v.hits.clear();
        v.blocks.clear();
        return build_briefing(v, scene, state, camera, selected);
    }
    true
}

fn build_briefing(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    selected: usize,
) -> bool {
    let c = scene.interface.as_ref().unwrap();
    let combat = scene.combat.as_ref().unwrap();
    let s = crate::hud::scale(camera);
    let Some(m) = combat.campaign().nth(selected) else {
        return false;
    };
    let root = &c.symbols["campaign_briefing"];
    let o = [
        (camera.width as f64 / s - root.size[0]) * 0.5,
        (camera.height as f64 / s - root.size[1]) * 0.5,
    ];
    let locked = state.mission_access(scene, &m.mission).is_err();
    // Current original normal missions have no purchase rows. Source hides
    // all empty resource/equipment areas, keeps the soldiers poster, and
    // disables Start (hides access button) for an unmet predecessor.
    v.add(
        root,
        o,
        s,
        |n| {
            !(n.id == "needed_txt"
                && state
                    .systems
                    .as_ref()
                    .is_some_and(|p| p.flag(&format!("MissionStarted-{}", m.mission_id))))
                && !n.parents.iter().any(|id| {
                    matches!(
                        id.as_str(),
                        "play_money"
                            | "oil"
                            | "iron"
                            | "button_access"
                            | "equipmentrequired_txt"
                            | "itemsArea1"
                            | "itemsArea2"
                            | "itemsArea3"
                    )
                })
                && (locked
                    || !matches!(
                        n.id.as_str(),
                        "completefirst_txt" | "completefirst_headertxt"
                    ))
        },
        |n| {
            Some(match n.id.as_str() {
                "caption_txt" => {
                    interface::lang(scene, &format!("#item_{}_name", m.mission_id), &m.title).into()
                }
                "description_txt" => {
                    interface::lang(scene, &format!("#item_{}_DESCRIPTION", m.mission_id), "")
                        .into()
                }
                "startmissionbtn_txt" | "play_txt" => {
                    if state
                        .systems
                        .as_ref()
                        .is_some_and(|p| p.flag(&format!("Mission-{}", m.mission_id)))
                    {
                        match state.language_id() {
                            0 => msg!(campaign.replay, en),
                            2 => msg!(campaign.replay, zh),
                            _ => msg!(campaign.replay, ru),
                        }
                        .into()
                    } else {
                        interface::lang(scene, "#start_mission", msg!(ui.start_mission, ru)).into()
                    }
                }
                "needed_txt" => interface::lang(scene, "#mission_required_1", &n.text).into(),
                "completefirst_headertxt" => {
                    interface::lang(scene, "#complete_this_mission_first", "").into()
                }
                "completefirst_txt" => combat
                    .campaign()
                    .find(|p| p.mission_id == m.parent)
                    .map(|p| {
                        interface::lang(scene, &format!("#item_{}_name", p.mission_id), &p.title)
                            .to_owned()
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            })
        },
        None,
    );
    if !locked {
        v.button(root, "button_play", o, s, Action::Primary);
    } else {
        for d in &mut v.draws {
            if d.node.parents.iter().any(|p| p == "button_play") {
                d.grayscale = true;
            }
        }
    }
    v.button(root, "close_btn", o, s, Action::Close);
    true
}

#[test]
fn campaign_pan_keeps_every_mission_hit_on_its_map_position() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let state = State::seed(
        &scene,
        crate::save::digest(&std::fs::read(pack.join("scene.json")).unwrap()),
    )
    .unwrap();
    let camera = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    let map = &scene.interface.as_ref().unwrap().symbols["campaign_map"];
    let anchor = match map.nodes.len() {
        1 => [906., 686.],  // IPA-only pack
        2 => [1148., 700.], // Flash pack
        _ => panic!("Unexpected campaign terrain"),
    };
    for edge in [-10000., 10000.] {
        let mut v = View::default();
        assert!(build(&mut v, &scene, &state, &camera, None, [edge; 2], 0.));
        let [x, y, _, _] = v.draws[0].node.rect;
        let [rx, ry, rw, rh] = v.draws[map.nodes.len() - 1].node.rect;
        assert!(x <= 0. && y <= 0. && rx + rw >= 960. && ry + rh >= 640.);
        for (i, mission) in scene.combat.as_ref().unwrap().campaign().enumerate() {
            let px = x + anchor[0] + f64::from(mission.map_position[0]);
            let py = y + anchor[1] + f64::from(mission.map_position[1]);
            assert!(
                v.hits.iter().any(|hit| {
                    let [left, top, width, height] = hit.rect;
                    matches!(hit.action, Action::MissionSelect(index) if index == i)
                        && (left..=left + width).contains(&px)
                        && (top..=top + height).contains(&py)
                }),
                "mission {}",
                mission.mission_id
            );
        }
    }
}
