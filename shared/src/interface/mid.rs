//! Original Ministry frame, localized controls and the player's live truce.
use super::{
    Action, Hit, View, hospital,
    pvp::{draw, label, row_button_text, solid, texture_node},
};
use crate::{
    Camera, Scene,
    interface_resources::number_text,
    production::State,
    truce::OFFERS,
    world_markers::{CLOCK_TEXTURE, timer},
};

pub(super) fn hud_button(view: &mut View, scene: &Scene, rect: [f64; 4], scale: f64) {
    hospital::button(view, scene, rect, scale);
    let [x, y, w, h] = rect;
    if let Some([_, dove]) = scene.interface.as_ref().and_then(|ui| ui.mid.as_ref())
        && let Some(n) = texture_node(
            scene,
            "mid_hud",
            dove.clone(),
            [x + (w - h * 0.74) / 2., y + h * 0.06, h * 0.74, h * 0.88],
        )
    {
        draw(view, n, scale, None);
    }
}

pub fn build(view: &mut View, scene: &Scene, state: &State, camera: &Camera, now: i64) {
    let Some([panel, dove]) = scene.interface.as_ref().and_then(|ui| ui.mid.as_ref()) else {
        return;
    };
    let text = |ru, en| if state.language_id() == 1 { ru } else { en };
    let scale = crate::hud::scale(camera)
        .min(f64::from(camera.width) / 628.)
        .min(f64::from(camera.height) / 446.);
    let x = (f64::from(camera.width) / scale - 616.) / 2.;
    let y = (f64::from(camera.height) / scale - 434.) / 2.;
    let at = |dx, dy, w, h| [x + dx, y + dy, w, h];
    let hit = |rect: [f64; 4], action| Hit {
        action,
        rect: rect.map(|n| n * scale),
    };
    view.hits.clear();
    view.blocks.clear();
    view.modal = true;
    view.scroll_max = 0.;
    view.popup_shade(&solid("mid_shade", [0.; 4], 0), camera);
    if let Some(n) = texture_node(scene, "mid_panel", panel.clone(), at(0., 0., 616., 434.)) {
        draw(view, n, scale, None);
    }
    view.hits.push(hit(at(577., 58., 39., 42.), Action::Close));
    let title = label(
        "mid_title",
        text(
            msg!(mid.foreign_ministry, ru),
            msg!(mid.foreign_ministry, en),
        )
        .into(),
        at(146., 47., 350., 30.),
        21.,
        0xffde55,
        "center",
    );
    draw(view, row_button_text(title, 1.5, 0x493014), scale, None);
    let caption = |id, value, rect, size, color| {
        let mut node = label(id, value, rect, size, color, "center");
        node.font_family = "Candara".into();
        node.multiline = true;
        node.parents.push("source_center_lines".into());
        node
    };
    const OLIVE: u32 = 0x758044;
    let hint = text(
        msg!(mid.protection_duration, ru),
        msg!(mid.protection_duration, en),
    )
    .replace(
        '#',
        &(crate::tuning::DEFENCE_TRUCE_SECONDS / 3600).to_string(),
    );
    draw(
        view,
        caption("mid_hint", hint, at(153., 89., 433., 51.), 15.8, OLIVE),
        scale,
        None,
    );
    for (i, (item, hours, price)) in OFFERS.into_iter().enumerate() {
        let dx = 49. + i as f64 * 136.;
        let owned = state.inventory.get(&item.to_string()).copied().unwrap_or(0) > 0;
        // The friend list uses the original white card with rounded corners.
        let card = at(dx, 155., 129., 135.);
        let background = texture_node(
            scene,
            "mid_card",
            "assets/bcm_gui_friendlist_item_friend0_child0.png".into(),
            card,
        )
        .unwrap_or_else(|| solid("mid_card", card, 0xffffff));
        draw(view, background, scale, None);
        if let Some(n) = texture_node(scene, "mid_dove", dove.clone(), at(dx + 4., 158., 72., 85.))
        {
            draw(view, n, scale, None);
        }
        if let Some(clock) = texture_node(
            scene,
            "mid_clock",
            CLOCK_TEXTURE.into(),
            at(dx + 31., 220., 24., 24.),
        ) {
            draw(view, clock, scale, None);
        }
        let pattern = super::lang(scene, "#hours", "");
        let duration = if pattern.is_empty() {
            format!("{hours} {}", text(msg!(mid.h, ru), msg!(mid.h, en)))
        } else {
            number_text(pattern, hours)
        };
        let mut duration = label(
            "mid_hours",
            duration,
            at(dx + 59., 221., 68., 22.),
            18.,
            0x554d3e,
            "left",
        );
        duration.font_family = "Franklin Gothic Demi Cond".into();
        duration.bold = false;
        draw(view, duration, scale, None);
        let rect = at(dx + 6., 250., 117., 34.);
        hospital::button(view, scene, rect, scale);
        let mut button_text = |name, value, offset, width| {
            let l = label(
                name,
                value,
                at(dx + offset, 255., width, 23.),
                16.,
                if name == "mid_price" {
                    0xebff78
                } else {
                    0xffffff
                },
                "center",
            );
            draw(view, row_button_text(l, 1., 0x384600), scale, None);
        };
        if owned {
            button_text(
                "mid_apply",
                text(msg!(mid.apply, ru), msg!(mid.apply, en)).into(),
                6.,
                117.,
            );
        } else {
            button_text(
                "mid_buy",
                text(msg!(ui.buy_for, ru), msg!(ui.buy_for, en)).into(),
                8.,
                64.,
            );
            button_text("mid_price", price.to_string(), 98., 22.);
            if let Some(n) = hospital::button_art(
                scene,
                "realMoney_icon",
                "mid_cash",
                at(dx + 73., 258., 25., 18.),
            ) {
                draw(view, n, scale, None);
            }
        }
        view.hits.push(hit(rect, Action::Truce(item, owned)));
    }
    let left = state.truce_until().saturating_sub(now);
    let status = if left > 0 {
        format!(
            "{}  {}",
            text(
                msg!(mid.protection_remaining, ru),
                msg!(mid.protection_remaining, en)
            ),
            timer(scene, left)
        )
    } else {
        text(
            msg!(mid.no_truce_is_active, ru),
            msg!(mid.no_truce_is_active, en),
        )
        .into()
    };
    draw(
        view,
        caption("mid_timer", status, at(48., 319., 538., 35.), 20., 0x584123),
        scale,
        None,
    );
    draw(
        view,
        caption(
            "mid_warning",
            text(
                msg!(mid.protection_rules, ru),
                msg!(mid.protection_rules, en),
            )
            .into(),
            at(47., 386., 539., 28.),
            15.8,
            OLIVE,
        ),
        scale,
        None,
    );
}
