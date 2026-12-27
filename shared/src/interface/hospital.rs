//! Show current treatments first, then the fastest eligible patients in free slots.
use super::{
    Action, Hit, View, friends,
    pvp::{draw, label, row_button_text, solid, texture_node},
};
use crate::{
    Camera, Scene,
    production::{State, number},
    unit_recovery::{self, HOSPITAL, Quote},
    world_markers::timer,
};

pub(super) fn button_art(
    scene: &Scene,
    group: &str,
    id: &str,
    rect: [f64; 4],
) -> Option<super::Node> {
    let panel = scene
        .interface
        .as_ref()?
        .symbols
        .get("production_speedup")?;
    let node = panel
        .nodes
        .iter()
        .find(|n| n.group == group && n.kind == "image")?;
    texture_node(scene, id, node.texture.clone(), rect)
}

pub(super) fn button(view: &mut View, scene: &Scene, rect: [f64; 4], scale: f64) {
    let mut node = button_art(scene, "speedup_btn", "hospital_button", rect)
        .unwrap_or_else(|| solid("hospital_button", rect, 0x718614));
    node.parents.push("source_button_background".into());
    draw(view, node, scale, None);
}

pub(super) fn hud_button(view: &mut View, scene: &Scene, rect: [f64; 4], scale: f64) {
    button(view, scene, rect, scale);
    let [x, y, w, h] = rect;
    // The large first-aid upgrade uses the IPA ambulance_box artwork.
    if let Some(icon) = scene
        .interface
        .as_ref()
        .and_then(|ui| ui.symbols.get("upgrade_large_11000"))
        .and_then(|symbol| symbol.nodes.first())
    {
        let side = h * 0.84;
        let mut bag = icon.clone();
        bag.id = "hospital_hud".into();
        bag.rect = [x + (w - side) / 2., y + (h - side) / 2., side, side];
        draw(view, bag, scale, None);
    }
}

fn speedup(view: &mut View, scene: &Scene, rect: [f64; 4], scale: f64, index: usize, price: i64) {
    let [x, y, w, h] = rect;
    button(view, scene, rect, scale);
    let cx = x + w / 2.;
    if let Some(banknote) = button_art(
        scene,
        "realMoney_icon",
        "hospital_cash",
        [cx - 21., y + (h - 15.) / 2., 21., 15.],
    ) {
        draw(view, banknote, scale, None);
    }
    let cost = label(
        "hospital_price",
        price.to_string(),
        [cx, y + (h - 16.) / 2., 22., 16.],
        12.,
        0xffffff,
        "center",
    );
    draw(view, row_button_text(cost, 1., 0x384600), scale, None);
    view.hits.push(Hit {
        action: Action::HospitalSpeedup(index),
        rect: rect.map(|n| n * scale),
    });
}

mod confirmation;
pub use confirmation::confirm_treatment;

/// Keep the prices in the hospital and on the map in the same order.
fn cost_icons<'a>(ui: &'a super::Config, quote: &Quote) -> Vec<(Option<&'a super::Node>, i64)> {
    let mut inputs = Vec::new();
    for (key, group) in [
        ("playMoney", "itemGold"),
        ("fuel", "itemFuel"),
        ("iron", "itemRes"),
        ("realMoney", "money_img"),
    ] {
        if let Some(&n) = quote.cost.get(key).filter(|&&n| n > 0) {
            let icon = ui.symbols.get("building_shortfall").and_then(|s| {
                s.nodes
                    .iter()
                    .find(|node| node.kind == "image" && node.parents.iter().any(|p| p == group))
            });
            inputs.push((icon, n));
        }
    }
    for (&id, &n) in &quote.items {
        let icon = super::lab::material_icon(ui, id)
            .and_then(|s| s.nodes.iter().find(|node| node.kind == "image"));
        inputs.push((icon, n));
    }
    inputs
}

fn start_button(
    view: &mut View,
    scene: &Scene,
    rect: [f64; 4],
    scale: f64,
    index: usize,
    quote: &Quote,
) {
    let ui = scene.interface.as_ref().unwrap();
    let mut inputs = cost_icons(ui, quote);
    if inputs.is_empty() {
        inputs.push((None, 0));
    }
    button(view, scene, rect, scale);
    let [x, y, w, h] = rect;
    let cell = (w - 2.) / inputs.len() as f64;
    let stacked = cell < 44.;
    for (i, (icon, amount)) in inputs.into_iter().enumerate() {
        let cx = x + 1. + cell * (i as f64 + 0.5);
        let side = if stacked { 13. } else { 16. };
        let ix = if stacked { cx - side / 2. } else { cx - 21. };
        let iy = if stacked { y + 1. } else { y + (h - side) / 2. };
        if let Some(icon) = icon {
            let mut n = icon.clone();
            n.id = "hospital_resource".into();
            let fit = (side / n.rect[2]).min(side / n.rect[3]);
            let (iw, ih) = (n.rect[2] * fit, n.rect[3] * fit);
            n.rect = [ix + (side - iw) / 2., iy + (side - ih) / 2., iw, ih];
            draw(view, n, scale, None);
        }
        let bounds = if stacked {
            [cx - cell / 2., y + 13., cell, h - 13.]
        } else {
            [cx - 5., y + (h - 16.) / 2., cell / 2. + 5., 16.]
        };
        let cost = label(
            "hospital_cost",
            amount.to_string(),
            bounds,
            if stacked { (cell * 0.49).min(11.) } else { 12. },
            0xffffff,
            "center",
        );
        draw(view, row_button_text(cost, 0.8, 0x384600), scale, None);
    }
    view.hits.push(Hit {
        action: Action::HospitalStart(index),
        rect: rect.map(|n| n * scale),
    });
}

pub fn build(view: &mut View, scene: &Scene, state: &State, camera: &Camera, now: i64) {
    let Some(ui) = &scene.interface else { return };
    let russian = state.language_id() == 1;
    let text = |ru, en| if russian { ru } else { en };
    let ([x, y], scale) = friends::panel(
        view,
        scene,
        camera,
        text(
            msg!(hospital.field_hospital, ru),
            msg!(hospital.field_hospital, en),
        ),
    );
    let at = |dx, dy, w, h| [x + dx, y + dy, w, h];
    let caption = |id, value, rect, size| label(id, value, rect, size, 0x594127, "center");
    if let Some(texture) = ui.building_thumbs.get(&HOSPITAL)
        && let Some(icon) = texture_node(
            scene,
            "hospital_badge",
            texture.clone(),
            at(-4., -4., 81., 84.),
        )
    {
        draw(view, icon, scale, None);
    }
    let slots = [false, true].map(|heavy| state.recovery_slots(scene, heavy));
    let hint = if slots.iter().any(|&(occupied, _)| occupied > 0) {
        text(
            msg!(hospital.speedup_hint, ru),
            msg!(hospital.speedup_hint, en),
        )
    } else {
        text(msg!(hospital.slots_hint, ru), msg!(hospital.slots_hint, en))
    };
    for (dy, value) in [
        (
            45.,
            text(
                msg!(hospital.expiry_hint, ru),
                msg!(hospital.expiry_hint, en),
            ),
        ),
        (62., hint),
    ] {
        draw(
            view,
            caption("hospital_hint", value.into(), at(79., dy, 379., 17.), 12.),
            scale,
            None,
        );
    }

    // Five across fits the shop limits (ten camps and five factories). Keep
    // paid jobs visible even if a damaged building temporarily removes a slot.
    let rows = slots.map(|(used, total)| used.max(total).div_ceil(5).max(1));
    let step = 215. / (rows[0] + rows[1]) as f64;
    let columns = slots
        .iter()
        .map(|&(used, total)| used.max(total))
        .max()
        .unwrap_or(1)
        .clamp(1, 5);
    let size = (step - 4.).min(92.);
    let width = (330. / columns as f64 - 4.).min(size * 1.15);
    // Center the grid once so shorter rows start in the same column.
    let grid_left = 126. + (330. - (width + 4.) * columns as f64) / 2.;
    let mut top = 84.;
    for (group, (used, total)) in slots.into_iter().enumerate() {
        let heavy = group == 1;
        let height = step * rows[group] as f64;
        let middle = top + height / 2.;
        let name = if heavy {
            text(msg!(hospital.vehicles, ru), msg!(hospital.vehicles, en))
        } else {
            text(msg!(hospital.infantry, ru), msg!(hospital.infantry, en))
        };
        draw(
            view,
            solid("hospital_divider", at(23., top - 2., 434., 1.), 0xbeb18f),
            scale,
            None,
        );
        draw(
            view,
            caption(
                "hospital_group",
                name.into(),
                at(22., middle - 23., 100., 22.),
                17.,
            ),
            scale,
            None,
        );
        let occupied = text(msg!(hospital.in_use, ru), msg!(hospital.in_use, en));
        draw(
            view,
            caption(
                "hospital_slots",
                format!("{occupied} {used}/{total}"),
                at(22., middle + 1., 100., 18.),
                13.,
            ),
            scale,
            None,
        );
        let slots = used.max(total);
        if slots == 0 {
            let needed = if heavy {
                text(
                    msg!(hospital.build_a_factory_to_repair_vehicles, ru),
                    msg!(hospital.build_a_factory_to_repair_vehicles, en),
                )
            } else {
                text(
                    msg!(hospital.training_ground_required, ru),
                    msg!(hospital.training_ground_required, en),
                )
            };
            draw(
                view,
                caption(
                    "hospital_needed",
                    needed.into(),
                    at(128., middle - 11., 326., 22.),
                    13.,
                ),
                scale,
                None,
            );
        }
        let mut jobs = Vec::new();
        let show_wounded = used < total && state.hospital_uid().is_some();
        for (index, (uid, unit)) in state.entities.iter().enumerate() {
            if !unit_recovery::visible(unit, now) {
                continue;
            }
            let id = unit["type"].as_u64().unwrap_or_default() as u32;
            if !scene
                .combat
                .as_ref()
                .and_then(|c| c.defs.get(&id))
                .is_some_and(|d| d.heavy == heavy)
            {
                continue;
            }
            if let Some((_, start, end)) = state.unit_recovery_timer(uid) {
                jobs.push((
                    index,
                    uid,
                    id,
                    end.saturating_sub(now).max(0),
                    end.saturating_sub(start),
                    None,
                ));
            } else if show_wounded
                && !unit_recovery::paid(unit)
                && let Some(q) = state.current_recovery_price(scene, id)
            {
                let until = number(unit, "recoveryUntil");
                jobs.push((
                    index,
                    uid,
                    id,
                    until.saturating_sub(now),
                    q.seconds,
                    Some(q),
                ));
            }
        }
        // Never displace a paid timer when a faster casualty arrives.
        // Urgency breaks ties without changing the fastest-treatment ordering.
        jobs.sort_by_key(|(index, _, _, remaining, duration, quote)| {
            (
                quote.is_some(),
                if quote.is_some() {
                    *duration
                } else {
                    *remaining
                },
                *remaining,
                *index,
            )
        });
        let mut jobs = jobs.into_iter();
        for i in 0..slots {
            let left = grid_left + (i % 5) as f64 * (width + 4.);
            let dy = top + (i / 5) as f64 * step + (step - size) / 2.;
            let rect = at(left, dy, width, size);
            let job = jobs.next();
            let background = ui
                .symbols
                .get("production_speedup")
                .and_then(|s| s.nodes.get(1))
                .and_then(|n| texture_node(scene, "hospital_card", n.texture.clone(), rect))
                .unwrap_or_else(|| solid("hospital_card", rect, 0xfffcf4));
            draw(view, background, scale, None);
            let Some((index, uid, id, remaining, duration, quote)) = job else {
                view.draws.last_mut().unwrap().opacity = 128;
                let cx = left + width / 2.;
                let cy = dy + size / 2. - 8.;
                for r in [
                    at(cx - 3., cy - 10., 6., 20.),
                    at(cx - 10., cy - 3., 20., 6.),
                ] {
                    draw(view, solid("hospital_cross", r, 0xb5b493), scale, None);
                }
                draw(
                    view,
                    label(
                        "hospital_vacant",
                        text(msg!(hospital.free, ru), msg!(hospital.free, en)).into(),
                        at(left, cy + 12., width, 15.),
                        11.,
                        0x807854,
                        "center",
                    ),
                    scale,
                    None,
                );
                continue;
            };
            let footer = 45.;
            let portrait = state
                .unit_thumbnail(scene, id)
                .or_else(|| ui.shop_unit_thumbs.get(&id).map(String::as_str));
            let bounds = at(left + 3., dy + 3., width - 6., size - footer - 3.);
            if let Some(node) =
                portrait.and_then(|t| texture_node(scene, "hospital_patient", t.into(), bounds))
            {
                draw(view, node, scale, None);
                view.draws.last_mut().unwrap().grayscale = quote.is_some();
            } else {
                draw(
                    view,
                    caption(
                        "hospital_patient_name",
                        scene.item_name(id, name).into(),
                        at(left + 2., dy + 3., width - 4., size - footer - 2.),
                        11.,
                    ),
                    scale,
                    None,
                );
            }
            let mut countdown = caption(
                "hospital_timer",
                timer(scene, remaining),
                at(left, dy + size - footer, width, 15.),
                12.,
            );
            if quote.is_some() {
                countdown.color = 0xc42219;
            }
            draw(view, countdown, scale, None);
            let button_rect = at(left + 2., dy + size - 28., width - 4., 26.);
            if let Some(q) = quote {
                start_button(view, scene, button_rect, scale, index, &q);
                continue;
            }
            let fraction = 1. - (remaining as f64 / duration.max(1) as f64).min(1.);
            let bar = |progress| at(left + 5., dy + size - 30.5, (width - 10.) * progress, 2.);
            draw(
                view,
                solid("hospital_track", bar(1.), 0xe1dfd3),
                scale,
                None,
            );
            draw(
                view,
                solid("hospital_progress", bar(fraction), 0x849f25),
                scale,
                None,
            );
            if remaining > 0
                && let Some(wall) = scene
                    .economy
                    .as_ref()
                    .and_then(|e| now.checked_sub(e.time_shift))
                && let Ok(q) = state.production_speedup_quote(scene, uid, wall)
            {
                speedup(view, scene, button_rect, scale, index, q.cash);
            }
        }
        top += height;
    }
}
