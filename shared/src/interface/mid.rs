//! Original Ministry frame, localized controls and the player's live truce.
use super::{
    Action, Hit, View, hospital,
    pvp::{draw, label, row_button_text, solid, texture_node},
};
use crate::{Camera, Scene, production::State, truce::OFFERS, world_markers::timer};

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
    let caption = |id, value, rect, size| label(id, value, rect, size, 0x584123, "center");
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
        caption("mid_hint", hint, at(156., 91., 429., 51.), 15.),
        scale,
        None,
    );
    for (i, (item, hours, price)) in OFFERS.into_iter().enumerate() {
        let dx = 51. + i as f64 * 135.;
        let owned = state.inventory.get(&item.to_string()).copied().unwrap_or(0) > 0;
        draw(
            view,
            solid("mid_card", at(dx, 156., 127., 132.), 0xfffef7),
            scale,
            None,
        );
        draw(
            view,
            caption(
                "mid_hours",
                format!("{hours} {}", text(msg!(mid.h, ru), msg!(mid.h, en))),
                at(dx, 159., 127., 23.),
                17.,
            ),
            scale,
            None,
        );
        if let Some(n) = texture_node(
            scene,
            "mid_dove",
            dove.clone(),
            at(dx + 35., 181., 57., 66.),
        ) {
            draw(view, n, scale, None);
        }
        let rect = at(dx + 5., 249., 117., 34.);
        hospital::button(view, scene, rect, scale);
        let mut button_text = |name, value, offset, width| {
            let l = label(
                name,
                value,
                at(dx + offset, 255., width, 23.),
                16.,
                0xffffff,
                "center",
            );
            draw(view, row_button_text(l, 1., 0x384600), scale, None);
        };
        if owned {
            button_text(
                "mid_apply",
                text(msg!(mid.apply, ru), msg!(mid.apply, en)).into(),
                5.,
                117.,
            );
        } else {
            button_text(
                "mid_buy",
                text(msg!(decisions.buy, ru), msg!(decisions.buy, en)).into(),
                7.,
                59.,
            );
            button_text("mid_price", price.to_string(), 92., 27.);
            if let Some(n) = hospital::button_art(
                scene,
                "realMoney_icon",
                "mid_cash",
                at(dx + 66., 257., 26., 18.),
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
        caption("mid_timer", status, at(48., 319., 538., 35.), 20.),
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
            14.,
        ),
        scale,
        None,
    );
}
