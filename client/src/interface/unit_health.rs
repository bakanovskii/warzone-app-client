//! Unit.createTooltipMini / moveTooltip::: (0xc5d49). Source HUD images
//! remain screen-sized; only iconMargin(-20) follows the map zoom.
use crate::{Camera, Scene, interface::View};
pub fn scale(camera: &Camera) -> f64 {
    let hud = crate::hud::scale(camera);
    hud * (camera.zoom / (hud * 0.5)).min(1.)
}
pub fn available(scene: &Scene) -> bool {
    scene
        .interface
        .as_ref()
        .is_some_and(|c| c.symbols.contains_key("unit_health"))
}
/// Sampled from bc_gui_007_map_unit_hpChange, sprites 32 (fill) and 33 (pulse).
/// The colour depends on *remaining* HP. Preserve the exact combat fraction
/// instead of quantising the length of the fill to the SWF's 100 frames.
fn preview_colors(progress: f64, elapsed: f64) -> [u32; 2] {
    const STOPS: [(f64, [u32; 2]); 8] = [
        (0., [0xe8fe2b, 0xacc006]),
        (5., [0xffe516, 0xc3ac00]),
        (10., [0xffd10e, 0xd99c00]),
        (20., [0xffb60e, 0xf78600]),
        (30., [0xffa415, 0xff7800]),
        (50., [0xff9222, 0xff6a07]),
        (70., [0xff8b29, 0xff6510]),
        (100., [0xff892c, 0xff6311]),
    ];
    const PULSE: [u8; 12] = [0, 15, 31, 48, 64, 79, 97, 112, 128, 145, 161, 179];
    let frame = (elapsed.max(0.) * 24.) as usize % 23;
    let white = f64::from(PULSE[frame.min(22 - frame)]) / 255.;
    let loss = 100. * (1. - progress.clamp(0., 1.));
    let i = STOPS
        .partition_point(|(x, _)| *x < loss)
        .clamp(1, STOPS.len() - 1);
    let (a, from) = STOPS[i - 1];
    let (b, to) = STOPS[i];
    std::array::from_fn(|row| {
        [0, 8, 16].into_iter().fold(0, |rgb, shift| {
            let channel = |color: u32| f64::from((color >> shift) & 255u32);
            let low = channel(from[row]);
            let value = low + (channel(to[row]) - low) * (loss - a) / (b - a);
            rgb | (((value + (255. - value) * white).round() as u32) << shift)
        })
    })
}

/// The forecast belongs only to the extended tooltip for the tapped target.
/// Keep the real HP readable throughout the animation and while changing zoom.
pub(crate) fn preview_damage(
    view: &mut View,
    target: &crate::battle::Unit,
    damage: i32,
    elapsed: f64,
) {
    let damage = damage.min(target.hp);
    if damage <= 0 || target.hp_max <= 0 {
        return;
    }
    let belongs = |n: &crate::interface::Node| {
        n.parents
            .iter()
            .any(|p| p.strip_prefix("source_unit_uid_") == Some(target.uid.as_str()))
    };
    let Some(index) = view
        .draws
        .iter()
        .rposition(|d| d.node.id == "progressbar" && belongs(&d.node))
    else {
        return;
    };
    let Some(mut label) = view
        .draws
        .iter()
        .rfind(|d| d.node.id == "health_txt" && belongs(&d.node))
        .cloned()
    else {
        return;
    };
    let unit = target.kind == "unit";
    let scale = label.node.font_size / if unit { 10. } else { 9. };
    let [x, y, w, h] = label.node.rect;
    label.node.id = "preview_hp_loss".into();
    label.node.text = format!("(-{damage})");
    label.node.font_family = "Franklin Gothic Demi Cond".into();
    label.node.color = 0xff3224;
    label.node.align = "left".into();
    label.node.multiline = false;
    label.node.bold = false;
    label.node.font_size = if unit { 9. } else { 8. } * scale;
    let gap = if unit { 0. } else { 5. * scale };
    label.node.rect = [x + w + gap, y, 38. * scale, h];
    label.node.shadow = None;
    label.node.glow = Some(crate::interface::TextEffect {
        color: 0x31170c,
        alpha: 1.,
        strength: 1.,
        blur_x: scale,
        blur_y: scale,
        offset_x: 0.,
        offset_y: 0.,
    });
    // Use the entire IPA sprite as the alpha mask for all three layers.
    // Clip only at the HP boundaries, never stretch an end cap to fit the loss.
    let bar = &mut view.draws[index];
    let mut shadow = bar.clone();
    let t = (elapsed.rem_euclid(1.5) - 0.5).max(0.);
    let loss = f64::from(damage) / f64::from(target.hp_max);
    bar.progress -= loss.min(bar.progress) * t * (2. - t);
    let [bright, dark] = preview_colors(bar.progress, elapsed);
    let [x, y, w, h] = bar.node.rect;
    let left = x.floor();
    let right = |value: f64| (x + w * value).round();
    let top = y.floor();
    let mid = (y + h / 2.).round();
    let bottom = (y + h).ceil();
    let split = right(bar.progress);
    let mut shade = bar.clone();
    // SDL clamps empty rectangles to a single pixel. Suppress those layers.
    let band = |d: &mut crate::interface::Draw, rgb, x0, y0, x1, y1| {
        d.node.kind = "health_mask".into();
        d.node.color = rgb;
        d.clip = Some([x0, y0, x1 - x0, y1 - y0]);
        if x1 <= x0 || y1 <= y0 || d.progress <= 0. {
            d.opacity = 0;
        }
    };
    let old = right(shadow.progress);
    shadow.node.id = "preview_hp_shadow".into();
    shade.node.id = "preview_hp_shade".into();
    band(&mut shadow, 0xbe5235, split, top, old, bottom);
    band(bar, bright, left, top, split, mid);
    band(&mut shade, dark, left, mid, split, bottom);
    view.draws.insert(index, shadow);
    view.draws.insert(index + 2, shade);
    view.draws.push(label);
    if cfg!(target_os = "emscripten") {
        view.draw_direct = true;
    }
}
// Impact bars have no text panel. Inspected buildings use their own IPA frame.
fn health_bar(n: &mut crate::interface::Node, scale: f64, building: bool, center_y: Option<f64>) {
    if n.id != "progressbar" && !(n.id.is_empty() && n.parents.is_empty()) {
        return;
    }
    let frame = f64::from(u8::from(n.id.is_empty()));
    let (width, height) = if building { (54.5, 5.) } else { (32., 4.) };
    let [x, y, w, h] = n.rect;
    n.rect[2] = (width + frame) * scale;
    n.rect[3] = (height + frame) * scale;
    n.rect[0] = x + (w - n.rect[2]) / 2.;
    n.rect[1] = center_y.unwrap_or(y + h / 2.) - n.rect[3] / 2.;
}

/// Anchor in screen pixels. The two mini sprites share the same local origin.
pub fn bar_at(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    position: [f64; 2],
    hp: f64,
    max: f64,
    building: bool,
) -> Option<()> {
    let symbol = scene.interface.as_ref()?.symbols.get("unit_health")?;
    let scale = scale(camera);
    view.retained_unit_health = true;
    let start = view.draws.len();
    view.add(
        symbol,
        [position[0] / scale, position[1] / scale],
        scale,
        |_| true,
        |_| None,
        None,
    );
    let thin = crate::browser::new_interface();
    for d in &mut view.draws[start..] {
        if thin {
            health_bar(&mut d.node, scale, building, None);
        }
        d.node.parents.push("source_mini_health".into());
        if d.node.id == "progressbar" {
            d.progress = if max > 0. {
                (hp / max).clamp(0., 1.)
            } else {
                0.
            };
        }
    }
    if thin {
        add_ticks(view, start, building);
    }
    Some(())
}

fn add_ticks(view: &mut View, start: usize, building: bool) {
    if let Some(mut ticks) = view.draws[start..]
        .iter()
        .find(|d| d.node.id == "progressbar")
        .cloned()
    {
        ticks.node.id = if building {
            "building_health_ticks"
        } else {
            "unit_health_ticks"
        }
        .into();
        ticks.node.kind = "health_ticks".into();
        ticks.progress = 1.;
        ticks.opacity = 144;
        view.draws.push(ticks);
    }
}
/// createTooltipMini:NO retains the original extended symbol. Statistics are
/// live upgraded unit fields; a damaged building/obstacle is never offered here.
pub fn full(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    position: [f64; 2],
    u: &crate::battle::Unit,
    hp: f64,
) -> Option<()> {
    if matches!(u.kind.as_str(), "building" | "decor") {
        return building(view, scene, camera, position, u, hp);
    }
    let c = scene.interface.as_ref()?;
    let symbol = c.symbols.get("unit_info")?;
    let zombie = crate::zombies::IDS.contains(&u.id);
    let ability = match u.ability {
        10 => Some(("knife", "#ability_10")),
        11 => Some(("x2damage", "#ability_2")),
        7 => Some(("armor", "#ability_7")),
        _ => None,
    };
    let scale = scale(camera);
    let start = view.draws.len();
    // Unit.updateTooltipForZoom uses0.5 on the low-performance phone profile
    // (literal0xc5c5c), versus0.3 on high-performance devices. Clamp only for
    // the desktop's extra zoom range, which extends below the original minimum.
    let zoom = camera.zoom * 0.5;
    let t = ((zoom - 0.5)
        / (if view.retained_battle_selection {
            0.75
        } else {
            0.7
        } - 0.5))
        .clamp(0., 1.);
    let health = symbol
        .frames
        .get("health_ext")
        .copied()
        .unwrap_or([-41., -17., 0., 0.]);
    let attack = symbol
        .frames
        .get("attack_ext")
        .copied()
        .unwrap_or([-57.5, 13., 0., 0.]);
    let ability_rect = symbol
        .frames
        .get("ability_ext")
        .copied()
        .unwrap_or([-39.5, 42., 0., 0.]);
    let attack_at = [
        ((health[0] - 5. - 10. * t) * 2.).round() / 2.,
        ((health[1] + 32.5 * (0.7 + 0.3 * t)) * 2.).round() / 2.,
    ];
    let ability_y = ((health[1] + 65. * (0.7 + 0.3 * t)) * 2.).round() / 2.;
    let anchor_y = position[1] - 20. * camera.zoom;
    view.retained_unit_health = true;
    view.add(
        symbol,
        [position[0] / scale, anchor_y / scale],
        scale,
        |n| {
            !(u.attack == 0 && n.parents.iter().any(|p| p == "attack_ext")
                || !zombie && ability.is_none() && n.parents.iter().any(|p| p == "ability_ext"))
        },
        |n| match n.id.as_str() {
            "health_txt" => Some(u.hp.to_string()),
            "attack_txt" => Some(u.attack.to_string()),
            "caption_txt" => Some(scene.item_name(u.id, "").into()),
            "ability_txt" => Some(crate::interface::lang(scene, ability?.1, "").into()),
            _ => None,
        },
        None,
    );
    // Both IPA discs are 22 points wide and high. The exported group bounds
    // also include their labels, so use the disc itself to centre the bar.
    let badge_center = anchor_y + (health[1] + 11.) * scale;
    let attack_text = symbol.frames.get("attack_txt");
    let thin = crate::browser::new_interface();
    for d in &mut view.draws[start..] {
        if thin {
            health_bar(&mut d.node, scale, false, Some(badge_center));
            match d.node.id.as_str() {
                // Match the right edge and baseline of the attack number.
                // Use the source frame even when attack is hidden. Keep the
                // wider HP field so 3 digits still fit on one line.
                "health_txt" => {
                    if let Some(&[x, y, w, h]) = attack_text {
                        let right = health[0] + (x - attack[0]) + w;
                        d.node.rect[0] = position[0] + right * scale - d.node.rect[2];
                        d.node.rect[1] = anchor_y + (health[1] + (y - attack[1])) * scale;
                        d.node.rect[3] = h * scale;
                    }
                }
                "caption_txt" => d.node.rect[1] -= 4.5 * scale,
                _ => {}
            }
        }
        d.node.parents.push("source_unit_health".into());
        if d.node.parents.iter().any(|p| p == "attack_ext") {
            d.node.rect[0] += (attack_at[0] - attack[0]) * scale;
            d.node.rect[1] += (attack_at[1] - attack[1]) * scale;
        }
        if d.node.parents.iter().any(|p| p == "ability_ext") {
            d.node.rect[1] += (ability_y - ability_rect[1]) * scale;
        }
        if d.node.id == "progressbar" {
            d.progress = if u.hp_max > 0 {
                (hp / u.hp_max as f64).clamp(0., 1.)
            } else {
                0.
            };
        }
        if d.node.id == "icon_ability"
            && let Some((name, _)) = ability
            && let Some(icon) = c
                .symbols
                .get(&format!("unit_ability_{name}"))
                .and_then(|s| s.nodes.first())
        {
            let center = [
                d.node.rect[0] + d.node.rect[2] / 2.,
                d.node.rect[1] + d.node.rect[3] / 2.,
            ];
            d.node.texture = icon.texture.clone();
            d.node.rect = [
                center[0] - icon.rect[2] * scale / 2.,
                center[1] - icon.rect[3] * scale / 2.,
                icon.rect[2] * scale,
                icon.rect[3] * scale,
            ];
        }
    }
    if thin {
        view.health_tooltip = Some(u.uid.clone());
        add_ticks(view, start, false);
    }
    if zombie {
        // Keep the scout's charge explanation and reuse the art and typography
        // of the existing ability row for the second effect.
        let end = view.draws.len();
        for index in start..end {
            if !view.draws[index]
                .node
                .parents
                .iter()
                .any(|p| p == "ability_ext")
            {
                continue;
            }
            let node = if ability.is_some() {
                let mut row = view.draws[index].clone();
                row.node.rect[1] += 27. * scale;
                view.draws.push(row);
                &mut view.draws.last_mut()?.node
            } else {
                &mut view.draws[index].node
            };
            match node.id.as_str() {
                "icon_ability" => {
                    let [x, y, w, h] = node.rect;
                    node.rect = [
                        x + w / 2. - 8. * scale,
                        y + h / 2. - 8. * scale,
                        16. * scale,
                        16. * scale,
                    ];
                    node.texture = crate::zombies::ability_texture(c)?.into();
                }
                "ability_txt" => {
                    node.text =
                        crate::interface::lang(scene, "#ability_zombie", crate::zombies::ABILITY)
                            .into();
                }
                _ => {}
            }
        }
    }
    Some(())
}
pub fn building(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    position: [f64; 2],
    u: &crate::battle::Unit,
    hp: f64,
) -> Option<()> {
    let c = scene.interface.as_ref()?;
    let key = if u.attack == 0 {
        "battle_building_info_building"
    } else {
        "battle_building_info_unit"
    };
    let symbol = c.symbols.get(key)?;
    let scale = scale(camera);
    // Anchor the caption over the centre of the tents, independently of the flag.
    let (margin, fallback) = if u.id == crate::unit_recovery::HOSPITAL {
        let name = scene
            .shop
            .as_ref()
            .and_then(|shop| shop.items.get(&u.id))
            .map_or("Госпиталь", |item| item.name.as_str());
        ([0., crate::world_markers::HOSPITAL_Y], name)
    } else {
        (crate::world_markers::margin(u.id), "")
    };
    let start = view.draws.len();
    let center = [
        position[0] + margin[0] * scale,
        position[1] + margin[1] * camera.zoom,
    ];
    // Both IPA frames contain the slot, its rim and the space for the HP count.
    let lime = crate::browser::new_interface();
    view.retained_unit_health = true;
    view.add(
        symbol,
        [center[0] / scale, center[1] / scale],
        scale,
        |_| true,
        |n| match n.id.as_str() {
            "caption_txt" => Some(scene.item_name(u.id, fallback).into()),
            "health_txt" => Some(u.hp.to_string()),
            "attack_txt" => Some(u.attack.to_string()),
            "attack_caption_txt" => {
                Some(crate::interface::lang(scene, "#tooltip_attack", "").into())
            }
            _ => None,
        },
        None,
    );
    for d in &mut view.draws[start..] {
        if lime && d.node.id == "progressbar" {
            d.node.kind = "health_lime".into();
        }
        d.node.parents.push("source_building_health".into());
        if d.node.id == "progressbar" {
            d.progress = if u.hp_max > 0 {
                (hp / u.hp_max as f64).clamp(0., 1.)
            } else {
                0.
            };
        }
    }
    if lime {
        view.health_tooltip = Some(u.uid.clone());
        add_ticks(view, start, true);
    }
    Some(())
}

/// Base selection uses the same original Unit/Building tooltip factories as a
/// mission. Read upgraded source statistics without constructing a battle/save.
pub fn base(
    view: &mut View,
    scene: &Scene,
    state: &crate::production::State,
    camera: &Camera,
    uid: &str,
) -> Option<()> {
    let e = state.entities.get(uid)?;
    if crate::unit_recovery::visible(e, state.last_action_time) {
        base_footprint(view, scene, camera, e)?;
        return Some(());
    }
    if state.gathering(uid)
        || e["isDeleted"] == true
        || (e["isInBattle"] == true && !(state.mission_paused() && state.unit_in_mission(uid)))
    {
        return None;
    }
    let id = e["type"].as_u64()? as u32;
    // The timer already labels a busy facility. Keep its selection ring
    // without adding an idle building tooltip when its window closes.
    if view.selected_facility_busy {
        return base_footprint(view, scene, camera, e);
    }
    if state.mission_paused() && state.unit_in_mission(uid) {
        // Display this deployed squad's frozen stats, including current health,
        // at its home-base position. Reuse the ordinary selection and tooltip.
        let unit = state
            .mission
            .as_ref()?
            .battle
            .units
            .iter()
            .find(|u| u.profile.as_deref() == Some(uid) && u.hp > 0)?;
        let stats = crate::online::VisitStats {
            health: unit.hp_max,
            attack: unit.attack,
            distance: unit.distance,
            speed: unit.speed,
        };
        let start = view.draws.len();
        base_object(view, scene, camera, uid, e, Some(stats))?;
        for draw in &mut view.draws[start..] {
            if draw.node.id == "health_txt" {
                draw.node.text = unit.hp.to_string();
            }
            if draw.node.id == "progressbar" {
                draw.progress = if unit.hp_max > 0 {
                    (unit.hp as f64 / unit.hp_max as f64).clamp(0., 1.)
                } else {
                    0.
                };
            }
        }
        return Some(());
    }
    let stats = crate::online::VisitStats::for_entity(scene, state, uid, id);
    base_object(view, scene, camera, uid, e, stats)
}

/// The owner and visitors share selection, range and the original Unit/Building
/// tooltip. A visit supplies only the public object fields and upgraded stats.
fn base_footprint(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    e: &serde_json::Value,
) -> Option<()> {
    let id = e["type"].as_u64()? as u32;
    let object = scene.world.as_ref()?.catalog.get(&id)?;
    let x = e["x"].as_f64()? - 16.;
    let y = e["y"].as_f64()? - 16.;
    let (w, h) = if matches!(
        e["direction"].as_u64().unwrap_or(0) as u32,
        crate::world::SW | crate::world::NE
    ) {
        (object.height, object.width)
    } else {
        (object.width, object.height)
    };
    let (a, b) = (x - (w / 2.).trunc(), y - (h / 2.).trunc());
    view.base_selection = Some((
        id,
        [[a, b], [a + w, b], [a + w, b + h], [a, b + h]]
            .map(|p| camera.screen(scene.projection.project(p[0], p[1]))),
    ));
    Some(())
}

pub fn base_object(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    uid: &str,
    e: &serde_json::Value,
    stats: Option<crate::online::VisitStats>,
) -> Option<()> {
    base_footprint(view, scene, camera, e)?;
    if e["fallen"] == true {
        return Some(());
    }
    let id = e["type"].as_u64()? as u32;
    let d = scene.combat.as_ref()?.defs.get(&id)?;
    let unit = d.group == "units";
    if !unit
        && !(d.group == "decor" && d.health > 0)
        && (d.group != "buildings"
            || e["state"].as_i64() != Some(3)
            || (!crate::unit_recovery::hospital_enabled(scene) && e["recoveringUnit"].is_string())
            || e["productionType"].as_i64().unwrap_or(0) != 0)
    {
        return None;
    }
    let stats = stats?;
    let hp = stats.health;
    let attack = stats.attack;
    let x = e["x"].as_f64()? - 16.;
    let y = e["y"].as_f64()? - 16.;
    let u = crate::battle::Unit {
        uid: uid.into(),
        id,
        kind: if unit {
            "unit"
        } else if d.group == "decor" {
            "decor"
        } else {
            "building"
        }
        .into(),
        x,
        y,
        direction: crate::entity_state::direction_name(e["direction"].as_i64()? as i32).into(),
        fraction: "player".into(),
        w: d.width,
        h: d.height,
        hp,
        hp_max: hp,
        attack,
        distance: stats.distance,
        speed: stats.speed,
        ability: d.ability,
        heavy: d.heavy,
        enemy: false,
        own: true,
        mode: 0,
        zone: [0; 4],
        target: None,
        appropriate: true,
        damaged: false,
        profile: None,
        pending: false,
        by_trigger: false,
    };
    // SceneMain.showSelectionBackground uses integer realWidth/realHeight;
    // the anchor denotes the top vertex of a 1x1 tile, not its centre.
    let (w, h) = if matches!(u.direction.as_str(), "se" | "nw") {
        (u.w as f64, u.h as f64)
    } else {
        (u.h as f64, u.w as f64)
    };
    let (a, b) = (x - (w / 2.).trunc(), y - (h / 2.).trunc());
    view.base_selection = Some((
        id,
        [[a, b], [a + w, b], [a + w, b + h], [a, b + h]]
            .map(|p| camera.screen(scene.projection.project(p[0], p[1]))),
    ));
    let radius = if unit { u.range() } else { u.distance };
    if radius > 0 {
        let r = radius as f64;
        let n = 2. * r + 1.;
        view.battle_attack_area = [
            [x - r, y - r],
            [x - r + n, y - r],
            [x - r + n, y - r + n],
            [x - r, y - r + n],
            [x - r, y - r],
        ]
        .map(|p| camera.screen(scene.projection.project(p[0], p[1])))
        .to_vec();
    }
    full(
        view,
        scene,
        camera,
        camera.screen(scene.projection.project(x, y)),
        &u,
        hp as f64,
    )
}
