//! A recovery quote opened from a wound on the map. The hospital's direct
//! start button and any subsequent resource shortfall keep their own actions.
use super::{
    Action, Camera, Hit, Quote, Scene, State, View, cost_icons, draw, label, row_button_text,
    texture_node,
};
use crate::interface::{Node, resources::training_duration, windows::message};

pub fn confirm_treatment(
    view: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    unit: u32,
    quote: &Quote,
) {
    if card(view, scene, state, camera, unit, quote).is_some() {
        return;
    }
    // Old packs or an unfamiliar recipe must still show every charge.
    let ru = state.language_id() == 1;
    let name = scene.item_name(unit, msg!(ui.unit, if ru));
    let mut prices = Vec::new();
    for (key, &n) in &quote.cost {
        if n <= 0 {
            continue;
        }
        let (russian, english) = match key.as_str() {
            "playMoney" => (msg!(production.coins, ru), msg!(production.coins, en)),
            "fuel" => (msg!(production.oil, ru), msg!(production.oil, en)),
            "iron" => (msg!(confirmation.iron, ru), msg!(confirmation.iron, en)),
            "realMoney" => (
                msg!(confirmation.banknotes, ru),
                msg!(confirmation.banknotes, en),
            ),
            key => (key, key),
        };
        prices.push(format!("{n} {}", if ru { russian } else { english }));
    }
    for (&id, &n) in &quote.items {
        let item = scene.item_name(id, msg!(ui.component, if ru));
        prices.push(format!("{item} × {n}"));
    }
    let price = prices.join(", ");
    let time = training_duration(scene, quote.seconds);
    let body = if ru {
        format!(
            msg!(confirmation.recover_unit, ru),
            name = name,
            price = price,
            time = time
        )
    } else {
        format!(
            msg!(confirmation.recover_unit, en),
            name = name,
            price = price,
            time = time
        )
    };
    message(view, scene, camera, &body, true);
}

fn card(
    view: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    unit: u32,
    quote: &Quote,
) -> Option<()> {
    let ui = scene.interface.as_ref()?;
    let price = cost_icons(ui, quote);
    if price.is_empty()
        || price.len() > 4
        || price.iter().any(|(icon, _)| icon.is_none())
        || price.len() != quote.cost.values().filter(|&&v| v > 0).count() + quote.items.len()
    {
        return None;
    }
    let ru = state.language_id() == 1;
    let text = |r, e| if ru { r } else { e };
    let template = ui.symbols.get("production_speedup")?;
    let image = |group: &str| {
        template
            .nodes
            .iter()
            .find(|n| n.kind == "image" && n.group == group)
    };
    let frame = image("")?;
    let close = image("close_btn")?;
    let tile = image("bottomTileImg")?;
    // The unnamed clock is the only square 40-point image in SpeedupDialog.
    let clock = template
        .nodes
        .iter()
        .find(|n| n.kind == "image" && n.rect[2..] == [40., 40.])?;
    let portrait = state
        .unit_thumbnail(scene, unit)
        .or_else(|| ui.shop_unit_thumbs.get(&unit).map(String::as_str))?;
    let normal = ui
        .symbols
        .get("message")?
        .nodes
        .iter()
        .find(|n| n.kind == "image" && n.group == "ok_btn")?;
    let scale = crate::hud::scale(camera)
        .min(camera.width as f64 / 301.)
        .min(camera.height as f64 / 219.);
    let ox = (camera.width as f64 - 293. * scale).round() * 0.5 / scale;
    let oy = (camera.height as f64 - 211. * scale).round() * 0.5 / scale;
    let at = |x, y, w, h| [ox + x, oy + y, w, h];
    let unit_art = texture_node(
        scene,
        "recovery_preview",
        portrait.into(),
        at(23., 68., 100., 66.),
    )?;
    let put = |view: &mut View, n: Node| draw(view, n, scale, None);
    let sprite = |view: &mut View, src: &Node, id: &str, rect, button: bool| {
        let mut n = src.clone();
        n.id = id.into();
        n.rect = rect;
        if button {
            n.parents.push("source_button_background".into())
        }
        put(view, n);
    };
    let hit = |v: &mut View, action, rect: [f64; 4]| {
        v.hits.push(Hit {
            action,
            rect: rect.map(|d| d * scale),
        })
    };
    view.modal = true;
    view.hits.clear();
    view.blocks.clear();
    view.popup_shade(frame, camera);
    sprite(view, frame, "recovery_frame", at(0., 0., 290., 211.), false);
    sprite(view, close, "recovery_close", at(261., 18., 32., 33.), true);
    hit(view, Action::Dismiss, at(258., 15., 38., 39.));
    let mut title = row_button_text(
        label(
            "recovery_header",
            text(
                msg!(confirmation.recovery, ru),
                msg!(confirmation.recovery, en),
            )
            .into(),
            at(40., 1., 210., 27.),
            19.,
            0xffd400,
            "center",
        ),
        1.,
        0x382815,
    );
    title.font_family = "a_DomIno BoldItalic".into();
    put(view, title);
    let name = scene.item_name(unit, text(msg!(ui.unit, ru), msg!(ui.unit, en)));
    let size = (400. / name.chars().count().max(1) as f64).min(17.);
    put(
        view,
        label(
            "recovery_name",
            name.into(),
            at(26., 37., 238., 23.),
            size,
            0x56391e,
            "center",
        ),
    );
    sprite(
        view,
        tile,
        "recovery_ground",
        at(20., 87., 106., 64.),
        false,
    );
    let mut preview = unit_art;
    preview.parents.push("production_preview".into());
    put(view, preview);

    let time = training_duration(scene, quote.seconds);
    let time_w = (time.chars().count() as f64 * 8.6).clamp(34., 103.);
    let left = 204. - (time_w + 32.) / 2.;
    sprite(
        view,
        clock,
        "recovery_clock",
        at(left, 65., 26., 26.),
        false,
    );
    let mut duration = label(
        "recovery_duration",
        time,
        at(left + 31., 68., 98., 23.),
        17.,
        0x526709,
        "left",
    );
    duration.font_family = "Franklin Gothic Demi Cond".into();
    put(view, duration);
    put(
        view,
        label(
            "recovery_price_label",
            text(msg!(confirmation.cost, ru), msg!(confirmation.cost, en)).into(),
            at(134., 94., 140., 17.),
            12.,
            0x765034,
            "center",
        ),
    );
    let count = price.len() as f64;
    let cell = (140. / count).min(48.);
    for (index, (icon, amount)) in price.into_iter().enumerate() {
        let src = icon.unwrap();
        let cx = 204. + (index as f64 + 0.5 - count / 2.) * cell;
        let f = ((cell - 4.) / src.rect[2]).min(26. / src.rect[3]);
        let (w, h) = (src.rect[2] * f, src.rect[3] * f);
        sprite(
            view,
            src,
            "recovery_resource",
            at(cx - w / 2., 123. - h / 2., w, h),
            false,
        );
        let value = amount.to_string();
        let size = ((cell - 2.) / (value.len() as f64 * 0.63)).min(14.);
        put(
            view,
            label(
                "recovery_amount",
                value,
                at(cx - cell / 2., 137., cell, 19.),
                size,
                0x54351b,
                "center",
            ),
        );
    }

    for (action, key, caption, x, w, shadow) in [
        (
            Action::Confirm,
            "capacity_get",
            text(
                msg!(confirmation.recover, ru),
                msg!(confirmation.recover, en),
            ),
            14.,
            145.,
            0x384600,
        ),
        (
            Action::Dismiss,
            "capacity_cancel",
            text(msg!(tactical.cancel, ru), msg!(tactical.cancel, en)),
            163.,
            113.,
            0x741708,
        ),
    ] {
        let rect = at(x, 160., w, 39.);
        let art = ui
            .production_dialogs
            .get(key)
            .and_then(|t| texture_node(scene, "recovery_button", t.clone(), rect));
        // The Flash textures have a transparent border around the face.
        let (bg, bounds, color) = match art.as_ref() {
            Some(bg) => (bg, at(x - 3., 156., w + 5., 45.), shadow),
            None => (normal, rect, 0x384600),
        };
        sprite(view, bg, "recovery_button", bounds, true);
        put(
            view,
            row_button_text(
                label(
                    "recovery_action",
                    caption.into(),
                    at(x, 168., w, 26.),
                    18.,
                    0xffffff,
                    "center",
                ),
                1.,
                color,
            ),
        );
        hit(view, action, rect);
    }
    Some(())
}
