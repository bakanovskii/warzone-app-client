//! Unit.createTooltipMini / moveTooltip::: (0xc5d49). Source HUD images
//! remain screen-sized; only iconMargin(-20) follows the map zoom.
use crate::{Camera, Scene, interface::View};
pub(crate) fn vehicle_skill(id: u32) -> Option<(&'static str, &'static str, &'static str)> {
    if crate::balance::hyena(id) {
        Some((
            "maneuver",
            "#ability_maneuver",
            msg!(unit_health.maneuver, ru),
        ))
    } else if id == crate::battle::TANK {
        Some((
            "piercing",
            "#ability_piercing",
            msg!(unit_health.piercing_shot, ru),
        ))
    } else {
        None
    }
}

// Explosion art has a wider, flatter silhouette than the movement arrow.
// Keep both centred on the same socket, including the small map tooltip.
fn skill_size(id: u32, nominal: f64) -> f64 {
    if id == crate::battle::TANK {
        nominal + 2.
    } else {
        nominal
    }
}

/// Use local UI coordinates for the icon and the original screen-space
/// scissor for the card. Scaling the scissor twice hid badges at high DPI.
#[cfg(feature = "ui")]
fn vehicle_icon(
    view: &mut View,
    scene: &Scene,
    id: u32,
    center: [f64; 2],
    size: f64,
    scale: f64,
    clip: Option<[f64; 4]>,
) {
    let Some((name, _, _)) = vehicle_skill(id) else {
        return;
    };
    let Some(icon) = scene
        .interface
        .as_ref()
        .and_then(|ui| ui.symbols.get(&format!("unit_ability_{name}")))
        .and_then(|s| s.nodes.first())
    else {
        return;
    };
    let mut node = icon.clone();
    node.id = format!("vehicle_skill_{name}");
    let size = skill_size(id, size);
    node.rect = [center[0] - size / 2., center[1] - size / 2., size, size].map(|x| x * scale);
    crate::interface::primitives::draw(view, node, 1., clip);
}

#[cfg(feature = "ui")]
pub(crate) fn vehicle_badge(
    view: &mut View,
    scene: &Scene,
    id: u32,
    symbol: &crate::interface::Symbol,
    origin: [f64; 2],
    scale: f64,
    clip: [f64; 4],
) {
    let Some(&[x, y, w, h]) = symbol.frames.get("ability") else {
        return;
    };
    let cx = origin[0] + x + w / 2.;
    let cy = origin[1] + y + h / 2.;
    // ST-105 keeps its existing armour in the top slot.
    let offset = if id == crate::battle::TANK { h } else { 0. };
    vehicle_icon(view, scene, id, [cx, cy + offset], 18., scale, Some(clip));
}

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
    animate_loss(
        view,
        index,
        f64::from(damage) / f64::from(target.hp_max),
        elapsed,
    );
    view.draws.push(label);
}

/// One mini bar per distinct victim of the volley. Reuse the primary forecast
/// clock without attaching a second interactive panel or damage label.
pub(crate) fn preview_secondary(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    mark: crate::battle_selection::Ring,
    target: &crate::battle::Unit,
    damage: i32,
    elapsed: f64,
) {
    if damage <= 0 || target.hp_max <= 0 || !available(scene) {
        return;
    }
    let s = scale(camera);
    let structure = target.kind != "unit";
    let height = mark.size as f64 * 28. + if structure { 64. } else { 40. };
    let y =
        mark.center[1] - (height * camera.zoom).max(38. * s) - if structure { 0. } else { 5. * s };
    let width = f64::from(camera.width);
    let edge = (if structure { 28. } else { 17. } * s).min(width / 2.);
    let x = mark.center[0].clamp(edge, width - edge);
    let key = format!("source_unit_uid_{}", target.uid);
    // A wounded target can already have its ordinary mini bar on screen.
    view.draws.retain(|d| {
        !(d.node.parents.contains(&key) && d.node.parents.iter().any(|p| p == "source_mini_health"))
    });
    let start = view.draws.len();
    bar_at(
        view,
        scene,
        camera,
        [x, y.max(58. * s) + 2. * s],
        target.hp.into(),
        target.hp_max.into(),
        structure,
    );
    let mut bar = None;
    for (index, d) in view.draws.iter_mut().enumerate().skip(start) {
        d.node.parents.push(key.clone());
        if d.node.id == "progressbar" {
            bar = Some(index);
        }
    }
    if let Some(index) = bar {
        separate_forecast(view, start, index, width, s);
        animate_loss(
            view,
            index,
            f64::from(damage) / f64::from(target.hp_max),
            elapsed,
        );
    }
}

// A tower right behind a squad can put both bars on the same scanline.
// Test the complete frames, independent of how much HP is currently filled.
fn separate_forecast(view: &mut View, start: usize, index: usize, width: f64, scale: f64) {
    let [x, y, w, h] = view.draws[index].node.rect;
    let (previous, mini) = view.draws.split_at_mut(start);
    let margin = 2. * scale;
    let panels = previous.iter().filter(|d| {
        d.node
            .parents
            .iter()
            .any(|p| p.starts_with("source_unit_uid_"))
    });
    for line in [0., -1., 1., -2., -3., -4.] {
        let dy = line * (h + 2. * margin);
        for dx in [0., w / 3., -w / 3., w / 2., -w / 2.] {
            let (left, top) = (x + dx, y + dy);
            if left < 0. || left + w > width || top < 0. {
                continue;
            }
            if panels.clone().any(|d| {
                let [a, b, c, e] = d.node.rect;
                left < a + c + margin
                    && left + w + margin > a
                    && top < b + e + margin
                    && top + h + margin > b
            }) {
                continue;
            }
            for d in mini {
                d.node.rect[0] += dx;
                d.node.rect[1] += dy;
            }
            return;
        }
    }
}

fn animate_loss(view: &mut View, index: usize, loss: f64, elapsed: f64) {
    // Use the entire IPA sprite as the alpha mask for all three layers.
    // Clip only at the HP boundaries, never stretch an end cap to fit the loss.
    let bar = &mut view.draws[index];
    let mut shadow = bar.clone();
    let t = (elapsed.rem_euclid(1.5) - 0.5).max(0.);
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
    for d in &mut view.draws[start..] {
        health_bar(&mut d.node, scale, building, None);
        d.node.parents.push("source_mini_health".into());
        if d.node.id == "progressbar" {
            d.progress = if max > 0. {
                (hp / max).clamp(0., 1.)
            } else {
                0.
            };
        }
    }
    add_ticks(view, start, building);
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
    full_inner(view, scene, camera, position, u, hp, true)
}

/// Saved battles retain their original rules, including tutorials and replays
/// recorded before the two new vehicle abilities became available.
pub fn full_for_battle(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    position: [f64; 2],
    u: &crate::battle::Unit,
    hp: f64,
    battle: &crate::battle::Battle,
) -> Option<()> {
    full_inner(view, scene, camera, position, u, hp, battle.vehicle_skills)
}

fn full_inner(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    position: [f64; 2],
    u: &crate::battle::Unit,
    hp: f64,
    vehicle_skills: bool,
) -> Option<()> {
    if matches!(u.kind.as_str(), "building" | "decor") {
        return building(view, scene, camera, position, u, hp);
    }
    let c = scene.interface.as_ref()?;
    let symbol = c.symbols.get("unit_info")?;
    let zombie = crate::zombies::IDS.contains(&u.id);
    let skill = vehicle_skill(u.id).filter(|(name, _, _)| {
        vehicle_skills
            && c.symbols
                .get(&format!("unit_ability_{name}"))
                .is_some_and(|s| !s.nodes.is_empty())
    });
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
                || !zombie
                    && skill.is_none()
                    && ability.is_none()
                    && n.parents.iter().any(|p| p == "ability_ext"))
        },
        |n| match n.id.as_str() {
            "health_txt" => Some(u.hp.to_string()),
            "attack_txt" => Some(u.attack.to_string()),
            "caption_txt" => Some(scene.item_name(u.id, "").into()),
            "ability_txt" => Some(ability.map_or_else(String::new, |a| {
                crate::interface::lang(scene, a.1, "").into()
            })),
            _ => None,
        },
        None,
    );
    // Both IPA discs are 22 points wide and high. The exported group bounds
    // also include their labels, so use the disc itself to centre the bar.
    let badge_center = anchor_y + (health[1] + 11.) * scale;
    let attack_text = symbol.frames.get("attack_txt");
    for d in &mut view.draws[start..] {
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
    view.health_tooltip = Some(u.uid.clone());
    add_ticks(view, start, false);
    if zombie || skill.is_some() {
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
                    let size = skill_size(u.id, 16.) * scale;
                    node.rect = [x + (w - size) / 2., y + (h - size) / 2., size, size];
                    if let Some((name, _, _)) = skill {
                        if let Some(icon) = c
                            .symbols
                            .get(&format!("unit_ability_{name}"))
                            .and_then(|s| s.nodes.first())
                        {
                            node.texture = icon.texture.clone();
                        }
                    } else {
                        node.texture = crate::zombies::ability_texture(c)?.into();
                    }
                }
                "ability_txt" => {
                    let (_, key, source) =
                        skill.unwrap_or(("", "#ability_zombie", crate::zombies::ABILITY));
                    node.text = crate::interface::lang(scene, key, source).into();
                    if skill.is_some() {
                        node.rect[2] = node.rect[2].max(128. * scale);
                    }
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
            .map_or(msg!(unit_health.hospital, ru), |item| item.name.as_str());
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
        if d.node.id == "progressbar" {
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
    view.health_tooltip = Some(u.uid.clone());
    add_ticks(view, start, true);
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
        return base_footprint(view, scene, camera, e).map(|_| ());
    }
    if state.mission_paused() && state.unit_in_mission(uid) {
        // Use the saved unit's range rules and health, even if the build
        // setting has changed. Only the unit's location comes from the base.
        let battle = &state.mission.as_ref()?.battle;
        let unit = battle
            .units
            .iter()
            .find(|u| u.profile.as_deref() == Some(uid) && u.hp > 0)?;
        let [x, y] = base_footprint(view, scene, camera, e)?;
        crate::battle::selection::firing_area(view, scene, camera, unit, [x, y]);
        return full_for_battle(
            view,
            scene,
            camera,
            camera.screen(scene.projection.project(x, y)),
            unit,
            f64::from(unit.hp),
            battle,
        );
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
) -> Option<[f64; 2]> {
    let id = e["type"].as_u64()? as u32;
    let object = scene.world.as_ref()?.catalog.get(&id)?;
    let x = e["x"].as_f64()? - f64::from(crate::battle::OFFSET);
    let y = e["y"].as_f64()? - f64::from(crate::battle::OFFSET);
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
    Some([x, y])
}

pub fn base_object(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    uid: &str,
    e: &serde_json::Value,
    stats: Option<crate::online::VisitStats>,
) -> Option<()> {
    let [x, y] = base_footprint(view, scene, camera, e)?;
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
        artillery_blind: id == crate::battle::ARTILLERY,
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
    crate::battle::selection::firing_area(view, scene, camera, &u, [x, y]);
    full(
        view,
        scene,
        camera,
        camera.screen(scene.projection.project(x, y)),
        &u,
        hp as f64,
    )
}
