//! OK inventory tabs and unit cards on the compact shop frame. Quantities are
//! read directly from the profile. A placement click only arms the base tool.
use super::{
    Action, Hit, View,
    pvp::{draw, label, row_button_text, row_name, solid, texture_node},
};
use crate::{
    Camera, Scene,
    inventory::{FULL_ENERGY, SMALL_ENERGY, SMALL_REFILL},
    production::State,
    truce::OFFERS,
};

pub(super) fn energy_texture<'a>(scene: &'a Scene, key: &str) -> Option<&'a String> {
    scene
        .interface
        .as_ref()?
        .inventory_art
        .get(key)
        .or_else(|| {
            // The original mobile pack only ships a single energy can.
            Some(&scene.shop.as_ref()?.items.get(&FULL_ENERGY)?.thumbnail)
        })
}

pub(super) fn use_button(
    v: &mut View,
    scene: &Scene,
    state: &State,
    rect: [f64; 4],
    scale: f64,
    troop: bool,
) {
    let (key, fallback, outline) = if troop {
        ("deploy", 0x677e00, 0x273000)
    } else {
        ("use", 0x006580, 0x063348)
    };
    let face = scene
        .interface
        .as_ref()
        .and_then(|ui| ui.inventory_art.get(key))
        .and_then(|path| texture_node(scene, key, path.clone(), rect))
        .unwrap_or_else(|| solid(key, rect, fallback));
    draw(v, face, scale, None);
    let text = match state.language_id() {
        1 => msg!(inventory.use, ru),
        2 => msg!(inventory.use, zh),
        _ => msg!(inventory.use, en),
    };
    let [x, y, w, h] = rect;
    draw(
        v,
        row_button_text(
            label(
                "inventory_use",
                text.into(),
                [x, y + 4., w, h - 4.],
                16.,
                0xffffff,
                "center",
            ),
            1.,
            outline,
        ),
        scale,
        None,
    );
}

pub fn initial(state: &State) -> u8 {
    if state
        .inventory
        .keys()
        .any(|key| key.parse().is_ok_and(|id| state.has_league_unit(id)))
    {
        0
    } else {
        1
    }
}

pub(super) fn fit(scene: &Scene, texture: &str, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
    let Some(t) = scene.textures.get(texture) else {
        return [x, y, w, h];
    };
    let k = (w / t.width.max(1) as f64).min(h / t.height.max(1) as f64);
    let (a, b) = (t.width as f64 * k, t.height as f64 * k);
    [x + (w - a) * 0.5, y + (h - b) * 0.5, a, b]
}

// InventoryBuildingRender uses the shop's preview and stat strip. Calculate
// from this profile so upgrades and the gifted hero match the placed squad.
fn unit_stats(v: &mut View, scene: &Scene, state: &State, id: u32, rect: [f64; 4], s: f64) {
    let Some(ui) = scene.interface.as_ref() else {
        return;
    };
    let Some(d) = scene.combat.as_ref().and_then(|b| b.defs.get(&id)) else {
        return;
    };
    let at = |x, y, w, h| [rect[0] + x, rect[1] + y, w, h];
    let icon = |v: &mut View, label: &str, texture: &str, bounds: [f64; 4]| {
        if let Some(node) = texture_node(
            scene,
            label,
            texture.to_string(),
            fit(scene, texture, bounds),
        ) {
            draw(v, node, s, Some(rect));
        }
    };
    let strip = ui.inventory_art.get("stats");
    if let Some(t) = strip {
        icon(v, "inventory_stats", t, at(13., 38., 130., 29.));
    }
    let bonus = i64::from(id == crate::online::SKALOV);
    for (x, key, base, extra, source) in [
        (26., "health", d.health, 0, "defence_icon"),
        (
            58.,
            "attack",
            d.attack,
            bonus * i64::from(crate::tuning::SKALOV_ATTACK_BONUS),
            "attack_icon",
        ),
        (
            92.,
            "distance",
            d.distance,
            bonus * i64::from(crate::tuning::SKALOV_RANGE_BONUS),
            "range_icon",
        ),
        (126., "speed", d.speed, 0, "speed_icon"),
    ] {
        if strip.is_none()
            && let Some(n) = ui
                .symbols
                .get("shop_item_normal")
                .and_then(|t| t.nodes.iter().find(|n| n.id == source))
        {
            icon(v, source, &n.texture, at(x - 15., 38., 30., 27.));
        }
        let value = state.upgraded_stat(scene, id, key, i64::from(base)) + extra;
        let mut text = label(
            &format!("{key}_txt"),
            value.to_string(),
            at(x - 17., 64., 34., 20.),
            14.,
            0xffffff,
            "center",
        );
        text.parents.push(format!("inventory_unit_{id}"));
        draw(v, row_button_text(text, 1., 0x302517), s, Some(rect));
    }
    let ability = match d.ability {
        10 => Some("unit_ability_knife"),
        11 => Some("unit_ability_x2damage"),
        7 => Some("unit_ability_armor"),
        _ => None,
    };
    if let Some(key) = ability
        && let Some(n) = ui.symbols.get(key).and_then(|t| t.nodes.first())
    {
        icon(v, key, &n.texture, at(8., 88., 32., 32.));
    }
    if crate::zombies::IDS.contains(&id)
        && let Some(texture) = crate::zombies::ability_texture(ui)
    {
        icon(
            v,
            "unit_ability_zombie",
            texture,
            at(8., if ability.is_some() { 123. } else { 88. }, 32., 32.),
        );
    }
}

const COLUMNS: usize = 4;
const PAGE_SIZE: usize = 2 * COLUMNS;

pub fn build(scene: &Scene, state: &State, camera: &Camera, tab: u8) -> View {
    build_page(scene, state, camera, tab, 0)
}

pub fn build_page(
    scene: &Scene,
    state: &State,
    camera: &Camera,
    tab: u8,
    requested: usize,
) -> View {
    let mut v = View::default();
    let Some(ui) = &scene.interface else { return v };
    let ru = state.language_id() == 1;
    let (width, height) = (camera.width as f64, camera.height as f64);
    let s = (height / 768.)
        .max(1.)
        .min(height / 608.)
        .min(width / 710.)
        .max(0.01);
    let left = (width / s - 694.) * 0.5;
    let top = (height / s - 575.) * 0.5;
    let at = |x, y, w, h| [left + x, top + y, w, h];
    let button = |v: &mut View, action, rect: [f64; 4]| {
        v.hits.push(Hit {
            action,
            rect: rect.map(|a| a * s),
        })
    };
    let paint = |v: &mut View, key: &str, rect: [f64; 4], fallback| {
        let n = ui
            .inventory_art
            .get(key)
            .and_then(|path| texture_node(scene, key, path.clone(), rect))
            .unwrap_or_else(|| solid(key, rect, fallback));
        draw(v, n, s, None);
    };
    v.modal = true;
    v.popup_shade(&solid("inventory_shade", [0.; 4], 0), camera);
    paint(&mut v, "panel", at(0., 0., 694., 575.), 0x584d33);
    let troop = tab == 0;
    let mut items = state
        .inventory
        .iter()
        .filter_map(|(key, n)| {
            let id = key.parse().ok()?;
            (*n > 0 && tab < 2 && state.has_league_unit(id) == troop).then_some((id, *n))
        })
        .collect::<Vec<_>>();
    items.sort_by_key(|(id, _)| (OFFERS.iter().any(|t| t.0 == *id), *id));
    // Consuming the final item on the last page must reveal the previous page.
    let last = items.len().saturating_sub(1) / PAGE_SIZE;
    let page = requested.min(last);
    let items = &items[page * PAGE_SIZE..];
    // The exported shop control contains both arrows and a transparent centre.
    // Split it so only the available side responds to a tap or lights up.
    for (right, enabled) in [(false, page > 0), (true, page < last)] {
        let x = if right { 664. } else { 0. };
        let rect = at(x, 246., 30., 80.);
        if let Some(texture) = ui.inventory_art.get("arrows")
            && let Some(t) = scene.textures.get(texture)
            && let Some(mut arrow) = texture_node(scene, "arrows", texture.clone(), rect)
        {
            let width = ((t.width as f64 * 30. / 694.).round() as u32).max(1);
            arrow.source = Some([if right { t.width - width } else { 0 }, 0, width, t.height]);
            if enabled {
                arrow.id = "inventory_page_active".into();
                arrow.color = 0xffdf8f;
            }
            draw(&mut v, arrow, s, None);
        }
        if enabled {
            let target = if right { page + 1 } else { page - 1 };
            button(&mut v, Action::InventoryPage(target), rect);
        }
    }
    button(&mut v, Action::Close, at(631., 0., 39., 37.));
    if ui.inventory_art.contains_key("close") {
        paint(&mut v, "close", at(639., 7., 24., 24.), 0x9a2112);
    } else if !ui.inventory_art.contains_key("panel") {
        draw(
            &mut v,
            label(
                "close_btn",
                "×".into(),
                at(633., 0., 35., 34.),
                28.,
                0xffffff,
                "center",
            ),
            s,
            None,
        );
    }
    let title = msg!(ui.inventory, if ru);
    draw(
        &mut v,
        row_name(
            label(
                "inventory_title",
                title.into(),
                at(39., 4., 295., 31.),
                20.,
                0xffd200,
                "left",
            ),
            1.,
        ),
        s,
        None,
    );
    // Closed tabs meet the top edge of the frame. Only the active tab
    // overlaps the gold bevel, joining it to the shelf without a black seam.
    for (i, (icon, w, h)) in [("army", 74., 54.), ("goods", 64., 49.), ("base", 74., 50.)]
        .into_iter()
        .enumerate()
    {
        let x = 365. + 86. * i as f64;
        let active = tab == i as u8;
        paint(
            &mut v,
            if active { "tab2" } else { "tab0" },
            at(x, -8., 80., if active { 49. } else { 46. }),
            if active { 0xb8a675 } else { 0x756951 },
        );
        if let Some(texture) = ui.inventory_art.get(icon) {
            let rect = at(x + (80. - w) / 2., 18. - h / 2., w, h);
            if let Some(node) =
                texture_node(scene, icon, texture.clone(), fit(scene, texture, rect))
            {
                draw(&mut v, node, s, None);
            }
        } else {
            let names = if ru {
                [
                    msg!(inventory.troops; state.language_id()),
                    msg!(inventory.items, ru),
                    msg!(inventory.buildings, ru),
                ]
            } else {
                [
                    "Units",
                    msg!(inventory.items, en),
                    msg!(inventory.buildings, en),
                ]
            };
            draw(
                &mut v,
                label(
                    "tab",
                    names[i].into(),
                    at(x, 1., 80., 30.),
                    13.,
                    0xffffff,
                    "center",
                ),
                s,
                None,
            );
        }
        button(&mut v, Action::InventoryTab(i as u8), at(x, -8., 80., 48.));
    }
    let mut counters = Vec::new();
    let (w, h) = (156., 236.);
    for i in 0..PAGE_SIZE {
        let x = 32. + (i % COLUMNS) as f64 * (w + 2.);
        let y = 50. + (i / COLUMNS) as f64 * (h + 2.);
        let rect = at(x, y, w, h);
        let Some(&(id, n)) = items.get(i) else {
            paint(&mut v, "empty", rect, 0x897d5c);
            continue;
        };
        let truce = OFFERS.iter().find(|t| t.0 == id);
        let energy = match id {
            FULL_ENERGY => Some("energy_full"),
            SMALL_ENERGY => Some("energy_small"),
            _ => None,
        };
        if troop {
            paint(&mut v, "card0", rect, 0xefe9d8);
        } else if let Some(mut card) = ui
            .symbols
            .get("inventory_item_template")
            .and_then(|a| a.nodes.first())
            .and_then(|node| texture_node(scene, "inventory_slot", node.texture.clone(), rect))
        {
            if truce.is_none() && energy.is_none() {
                card.parents.push("source_button_background".into());
            }
            draw(&mut v, card, s, None);
        }
        let name = if id == FULL_ENERGY {
            msg!(inventory.full_energy, if ru).into()
        } else if id == SMALL_ENERGY {
            format!("+{SMALL_REFILL} {}", msg!(inventory.energy, if ru))
        } else if let Some((_, hours, _)) = truce {
            if ru {
                format!(msg!(inventory.truce_hours_h, ru), hours = hours)
            } else {
                format!(msg!(inventory.truce_hours_h, en), hours = hours)
            }
        } else {
            scene.item_name(id, msg!(ui.unit, if ru)).to_string()
        };
        let mut caption = label(
            "name_txt",
            name,
            if troop {
                at(x + 4., y + 3., w - 8., 26.)
            } else {
                at(x + 6., y + 7., w - 12., 36.)
            },
            if troop { 11. } else { 14. },
            if troop { 0x463d26 } else { 0x69614d },
            "center",
        );
        caption.multiline = true;
        caption.bold = true;
        caption.letter_spacing = if troop { -0.25 } else { 0. };
        caption.line_height = if troop { 12. } else { 16. };
        draw(&mut v, caption, s, Some(rect));
        let icon = if troop {
            ui.shop_unit_thumbs
                .get(&id)
                .or_else(|| ui.unit_thumbs.get(&id))
        } else if let Some(key) = energy {
            energy_texture(scene, key)
        } else if truce.is_some() {
            ui.mid.as_ref().map(|m| &m[1])
        } else if matches!(id, 4807 | 4808) {
            // Use the same ore and map players see when collecting a reward.
            ui.item_icons
                .get(&id)
                .and_then(|s| s.nodes.first())
                .map(|n| &n.texture)
        } else {
            ui.symbols
                .get(&format!("speedup_item_{id}"))
                .or_else(|| ui.item_icons.get(&id))
                .and_then(|t| t.nodes.first())
                .map(|n| &n.texture)
        };
        if let Some(texture) = icon {
            let bounds = if troop {
                if crate::zombies::IDS.contains(&id) {
                    at(x + 38., y + 81., 106., 97.)
                } else if id == crate::balance::MERCENARY_TROOPER {
                    // The 120×140 portrait has a 93×122 visible squad.
                    // Keep its displayed height when trimming the padding.
                    at(x + 24., y + 87., 108., 82.)
                } else {
                    at(x + 24., y + 81., 108., 94.)
                }
            } else {
                let top = if truce.is_some() || energy.is_some() {
                    47.
                } else {
                    62.
                };
                at(x + 16., y + top, w - 32., 116.)
            };
            if let Some(mut node) = texture_node(
                scene,
                "inventory_icon",
                texture.clone(),
                fit(scene, texture, bounds),
            ) {
                if troop && !crate::zombies::IDS.contains(&id) {
                    // Share the renderer's cached alpha bounds with production.
                    // Zombies reserve a separate column for their abilities.
                    node.parents.push("production_icon".into());
                }
                draw(&mut v, node, s, Some(rect));
            }
        }
        if troop {
            unit_stats(&mut v, scene, state, id, rect, s);
        }
        let action = if troop {
            Some(Action::InventoryPlace(id))
        } else if energy.is_some() {
            Some(Action::UseEnergyCan(id))
        } else {
            truce.map(|_| Action::Truce(id, true))
        };
        let count = label(
            "number_txt",
            format!("x{n}"),
            at(
                x + 6.,
                y + if action.is_some() { 168. } else { 187. },
                w - 12.,
                24.,
            ),
            18.,
            0xffffff,
            "center",
        );
        counters.push((row_button_text(count, 1., 0x302517), rect));
        if let Some(action) = action {
            let r = at(x + 6., y + 198., w - 12., 30.);
            use_button(&mut v, scene, state, r, s, troop);
            button(&mut v, action, at(x + 2., y + h - 40., w - 4., 40.));
        } else if super::lab::material_icon(ui, id).is_some() {
            button(&mut v, Action::MaterialInfo(id), rect);
        }
    }
    for (count, rect) in counters {
        draw(&mut v, count, s, Some(rect));
    }
    v
}
