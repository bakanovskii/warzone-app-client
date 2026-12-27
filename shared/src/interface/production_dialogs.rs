//! Optional Flash artwork. Quotes, confirmations and actions stay shared with the IPA panels.
use super::{
    Action, Hit, Node, View, hospital,
    pvp::{draw, label, row_button_text, solid, texture_node},
};
use crate::{
    Camera, Scene,
    production::State,
    production_speedup::{Kind, Quote},
    world_markers::timer,
};

mod confirmation;
pub use confirmation::{Confirmation, confirm};

struct Panel {
    origin: [f64; 2],
    scale: f64,
}

impl Panel {
    fn open(view: &mut View, camera: &Camera, size: [f64; 2], replace: bool) -> Self {
        let w = f64::from(camera.width);
        let h = f64::from(camera.height);
        let scale = (crate::hud::scale(camera) * 0.66)
            .min(w / size[0])
            .min(h / size[1]);
        if replace {
            view.draws.clear();
        }
        view.hits.clear();
        view.blocks.clear();
        view.scroll_max = 0.;
        view.modal = true;
        view.popup_shade(&solid("dialog_shade", [0.; 4], 0), camera);
        Self {
            origin: [(w / scale - size[0]) / 2., (h / scale - size[1]) / 2.],
            scale,
        }
    }

    fn at(&self, x: f64, y: f64, w: f64, h: f64) -> [f64; 4] {
        [self.origin[0] + x, self.origin[1] + y, w, h]
    }

    fn hit(&self, view: &mut View, action: Action, rect: [f64; 4]) {
        view.hits.push(Hit {
            action,
            rect: rect.map(|v| v * self.scale),
        });
    }

    fn draw(&self, view: &mut View, node: Node) {
        draw(view, node, self.scale, None);
    }

    fn button(&self, view: &mut View, scene: &Scene, id: &str, action: Action, rect: [f64; 4]) {
        let art = &scene.interface.as_ref().unwrap().production_dialogs;
        let mut node = texture_node(scene, id, art[id].clone(), rect).unwrap();
        node.parents.push("source_button_background".into());
        if id == "speed_buy" {
            node.parents.push("speedup_btn".into());
        } else if id == "speed_yes" {
            node.parents.push(id.into());
        }
        self.draw(view, node);
        // FFDec preserves the transparent gutter around the Flash button faces.
        let [x, y, w, h] = rect;
        self.hit(view, action, [x + 4., y + 5., w - 8., h - 10.]);
    }

    fn frame(&self, view: &mut View, scene: &Scene, bg: Node, title: &str, close: Action) {
        let center = bg.rect[2] * 0.5;
        let loss = bg.id == "capacity_loss";
        // The socket on both 090 panels is centred at (443, 50).
        let (cx, cy) = if close == Action::Dismiss {
            (center + 198., 50.)
        } else {
            (bg.rect[2] - 59., 49.)
        };
        self.draw(view, bg);
        let art = &scene.interface.as_ref().unwrap().production_dialogs;
        self.draw(
            view,
            texture_node(
                scene,
                "dialog_close",
                art["close"].clone(),
                self.at(cx - 12., cy - 12., 24., 24.),
            )
            .unwrap(),
        );
        self.hit(view, close, self.at(cx - 19., cy - 19., 38., 38.));
        let mut text = label(
            "header_txt",
            title.into(),
            self.at(center - 170., 32., 340., 35.),
            24.,
            0xffd400,
            "center",
        );
        text = row_button_text(text, 1.25, 0x271f15);
        if loss {
            text.font_family = "PT Sans".into();
            text.bold = true;
            text.font_size = 21.;
            text.line_height = 23.;
            text.rect[1] += 2.;
        } else if close == Action::Dismiss {
            text.font_family = "a_DomIno BoldItalic".into();
        } else {
            text.font_size = 21.;
            text.font_family = "PT Sans".into();
            text.bold = true;
            text.rect[1] += 4.;
        }
        self.draw(view, text);
    }
}

pub fn capacity_with_partial(
    view: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    building: u32,
    offer: bool,
    partial: Option<&crate::capacity::PartialCollection>,
) -> bool {
    let Some(q) = partial.filter(|_| building == 1016) else {
        return capacity(view, scene, state, camera, building, offer);
    };
    let Some(ui) = &scene.interface else {
        return false;
    };
    let art = &ui.production_dialogs;
    let icon = if q.fuel {
        "capacity_fuel"
    } else {
        "capacity_iron"
    };
    if ![
        "capacity_loss",
        "capacity_get",
        "capacity_cancel",
        "close",
        icon,
    ]
    .iter()
    .all(|k| art.contains_key(*k))
    {
        // Old packs can still open the depot shop. Never map their normal
        // confirmation button to an operation that discards resources.
        return capacity(view, scene, state, camera, building, offer);
    }
    let ru = state.language_id() == 1;
    let text = |ru_text, en_text| if ru { ru_text } else { en_text };
    // Centre the visible content (y = 30..362), including the button bevels.
    // The exported sprite has different top and bottom padding.
    let p = Panel::open(view, camera, [490., 392.], false);
    let mut bg = texture_node(
        scene,
        "capacity_loss",
        art["capacity_loss"].clone(),
        p.at(0., 0., 490., 380.),
    )
    .unwrap();
    // Clip the transparent right margin of sprite 56. Its local origin
    // is (245, 196), not the centre of FFDec's 1285 × 760 export.
    bg.source = Some([0, 0, 980, 760]);
    p.frame(
        view,
        scene,
        bg,
        text(
            msg!(production_dialogs.not_enough_space, ru),
            msg!(production_dialogs.not_enough_space, en),
        ),
        Action::Dismiss,
    );
    let mut desc = label(
        "desc_txt",
        text(
            msg!(production_dialogs.storage_shortfall, ru),
            msg!(production_dialogs.storage_shortfall, en),
        )
        .into(),
        p.at(28., 200., 434., 40.),
        15.,
        0xd4cbb9,
        "center",
    );
    desc.multiline = true;
    desc.bold = false;
    desc.line_height = 17.;
    desc.shadow = Some(super::pvp::row_text_effect(0x302211, 0.8, 1., 1.));
    p.draw(view, desc);
    for (x, caption, id, n) in [
        (
            186.5,
            text(
                msg!(production_dialogs.receive, ru),
                msg!(production_dialogs.receive, en),
            ),
            "value_gain_txt",
            q.amount,
        ),
        (
            303.5,
            text(
                msg!(production_dialogs.lose, ru),
                msg!(production_dialogs.lose, en),
            ),
            "value_loss_txt",
            q.total - q.amount,
        ),
    ] {
        let mut caption = label(
            "resource_caption",
            caption.into(),
            p.at(x - 56., 239., 112., 20.),
            14.,
            0xffd333,
            "center",
        );
        caption.font_family = "Franklin Gothic Medium Cond".into();
        caption.bold = false;
        caption.shadow = Some(super::pvp::row_text_effect(0x412c0b, 1., 1., 0.5));
        p.draw(view, caption);
        let rect = if q.fuel {
            p.at(x - 14., 267., 28., 37.)
        } else {
            p.at(x - 24.5, 266., 55., 39.)
        };
        p.draw(
            view,
            texture_node(scene, icon, art[icon].clone(), rect).unwrap(),
        );
        p.draw(
            view,
            row_button_text(
                label(
                    id,
                    n.to_string(),
                    p.at(x - 40., 294., 80., 22.),
                    18.,
                    0xffffff,
                    "center",
                ),
                1.,
                0x241e15,
            ),
        );
    }
    for (x, id, action, caption, shadow) in [
        (
            58.,
            "capacity_get",
            Action::CollectWithLoss,
            text(
                msg!(production_dialogs.collect, ru),
                msg!(production_dialogs.collect, en),
            ),
            0x293d00,
        ),
        (
            264.,
            "capacity_cancel",
            Action::Cancel,
            text(
                msg!(production_dialogs.cancel, ru),
                msg!(production_dialogs.cancel, en),
            ),
            0x6a0900,
        ),
    ] {
        p.button(view, scene, id, action, p.at(x, 317., 168., 50.));
        p.draw(
            view,
            row_button_text(
                label(
                    "capacity_label",
                    caption.into(),
                    p.at(x + 7., 326., 154., 30.),
                    22.,
                    0xffffff,
                    "center",
                ),
                1.,
                shadow,
            ),
        );
    }
    true
}

pub fn capacity(
    view: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    building: u32,
    offer: bool,
) -> bool {
    let Some(ui) = &scene.interface else {
        return false;
    };
    let art = &ui.production_dialogs;
    let key = match building {
        1016 => "storage",
        1003 => "house",
        _ => return false,
    };
    if ![key, "capacity_ok", "close"]
        .iter()
        .all(|k| art.contains_key(*k))
    {
        return false;
    }
    let ru = state.language_id() == 1;
    let text = |ru_text, en_text| if ru { ru_text } else { en_text };
    let description = match (building, offer) {
        (1003, true) => text(
            msg!(production_dialogs.need_tent, ru),
            msg!(production_dialogs.need_tent, en),
        ),
        (1003, false) => text(
            msg!(production_dialogs.tent_limit, ru),
            msg!(production_dialogs.tent_limit, en),
        ),
        (_, true) => text(
            msg!(production_dialogs.need_depot, ru),
            msg!(production_dialogs.need_depot, en),
        ),
        (_, false) => text(
            msg!(production_dialogs.depot_limit, ru),
            msg!(production_dialogs.depot_limit, en),
        ),
    };
    let p = Panel::open(view, camera, [490., 318.], false);
    let bg = texture_node(scene, key, art[key].clone(), p.at(0., 0., 490., 318.)).unwrap();
    p.frame(
        view,
        scene,
        bg,
        text(
            msg!(production_dialogs.not_enough_space, ru),
            msg!(production_dialogs.not_enough_space, en),
        ),
        Action::Dismiss,
    );
    let mut desc = label(
        "caption_txt",
        description.into(),
        p.at(33., 203., 424., 51.),
        18.,
        0xffffff,
        "center",
    );
    desc.multiline = true;
    desc.font_family = "Candara".into();
    desc.line_height = 21.;
    p.draw(view, desc);
    let (action, caption) = if offer {
        (
            Action::Confirm,
            text(
                msg!(production_dialogs.shop, ru),
                msg!(production_dialogs.shop, en),
            ),
        )
    } else {
        (Action::Dismiss, "OK")
    };
    p.button(
        view,
        scene,
        "capacity_ok",
        action,
        p.at(161., 249., 168., 50.),
    );
    p.draw(
        view,
        row_button_text(
            label(
                "capacity_label",
                caption.into(),
                p.at(168., 258.5, 154., 30.),
                23.,
                0xffffff,
                "center",
            ),
            1.,
            0x384600,
        ),
    );
    true
}

// The original material and upgrade symbols are single images. Preserve the
// IPA renderer for composite icons or atlas fragments in other asset packs.
fn portrait_texture(symbol: &super::Symbol) -> Option<&str> {
    let [image] = symbol.nodes.as_slice() else {
        return None;
    };
    (image.kind == "image" && image.source.is_none() && !image.texture.is_empty())
        .then_some(image.texture.as_str())
}

pub(super) fn speedup(
    view: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    uid: &str,
    q: &Quote,
    wall: i64,
) -> bool {
    let Some(ui) = &scene.interface else {
        return false;
    };
    let art = &ui.production_dialogs;
    if art.is_empty() {
        return false;
    }
    let ru = state.language_id() == 1;
    let text = |ru_text, en_text| if ru { ru_text } else { en_text };
    // SpeedUpPanel._show selects the mine only for iron. Gold uses frame 3,
    // the same industrial scene as manufacturing. The turf is a separate layer.
    let upgrade_caption;
    let (key, title, portrait, portrait_id, output) = match q.kind {
        Kind::Resource => {
            let recipe = &scene.economy.as_ref().unwrap().recipes[&q.recipe];
            let (key, icon, count) = if let Some(o) = recipe.outputs.get("fuel") {
                ("speed_oil", "oil_icon", o.count)
            } else if let Some(o) = recipe.outputs.get("iron") {
                ("speed_iron", "iron_icon", o.count)
            } else if let Some(o) = recipe.outputs.get("playMoney") {
                ("speed_factory", "money_icon", o.count)
            } else {
                return false;
            };
            let Some(tex) = ui.resource_icons.get(&q.recipe) else {
                return false;
            };
            let name = super::lang(
                scene,
                &format!("#recipe_{}", q.recipe),
                text(
                    msg!(production_dialogs.production, ru),
                    msg!(production_dialogs.production, en),
                ),
            );
            (
                key,
                name,
                tex.as_str(),
                format!("active_recipe_{}", q.recipe),
                Some((icon, count)),
            )
        }
        Kind::Workshop => {
            let r = &scene.workshop.as_ref().unwrap().recipes[&q.recipe];
            let (title, portrait) = if r.unit() {
                (
                    scene.item_name(r.output, &r.name),
                    state.unit_thumbnail(scene, r.output),
                )
            } else {
                (
                    super::lang(scene, &format!("#recipe_{}", q.recipe), &r.name),
                    ui.symbols
                        .get(&format!("speedup_item_{}", r.output))
                        .or_else(|| ui.item_icons.get(&r.output))
                        .and_then(portrait_texture),
                )
            };
            let Some(tex) = portrait else {
                return false;
            };
            (
                if r.unit() {
                    "speed_object"
                } else {
                    "speed_factory"
                },
                title,
                tex,
                format!("active_work_{}", q.recipe),
                None,
            )
        }
        Kind::Research => {
            let r = &scene.research.as_ref().unwrap().items[&q.recipe];
            let Some(tex) = state.unit_thumbnail(scene, r.unit) else {
                return false;
            };
            (
                "speed_object",
                scene.item_name(r.unit, &r.name),
                tex,
                format!("active_work_{}", q.recipe),
                None,
            )
        }
        Kind::Upgrade => {
            let r = &scene.upgrades.as_ref().unwrap().items[&q.recipe];
            let effect = crate::interface_upgrades::description(scene, r).replace(": ", " ");
            upgrade_caption = if effect.is_empty() {
                super::lang(scene, &format!("#upgrade_{}", q.recipe), &r.name).to_owned()
            } else {
                effect
            };
            let Some(tex) = ui
                .symbols
                .get(&format!("upgrade_large_{}", q.recipe))
                .and_then(portrait_texture)
            else {
                return false;
            };
            (
                "speed_factory",
                upgrade_caption.as_str(),
                tex,
                format!("active_work_{}", q.recipe),
                None,
            )
        }
        Kind::Construction | Kind::Recovery => {
            let id = q.recipe;
            let (portrait, fallback) = if q.kind == Kind::Construction {
                (
                    // Battle result badges can have a white ring or an outline.
                    // Use the unframed shop artwork for construction.
                    scene
                        .shop
                        .as_ref()
                        .and_then(|shop| shop.items.get(&id))
                        .map(|item| item.thumbnail.as_str())
                        .filter(|key| scene.textures.contains_key(*key))
                        .or_else(|| ui.building_thumbs.get(&id).map(String::as_str)),
                    text(
                        msg!(production_dialogs.building, ru),
                        msg!(production_dialogs.building, en),
                    ),
                )
            } else {
                let special = (id == crate::online::SKALOV)
                    .then(|| ui.shop_unit_thumbs.get(&id))
                    .flatten();
                (
                    special
                        .map(String::as_str)
                        .or_else(|| state.unit_thumbnail(scene, id)),
                    text(msg!(ui.squad, ru), msg!(ui.squad, en)),
                )
            };
            let Some(tex) = portrait else {
                return false;
            };
            (
                "speed_object",
                scene.item_name(id, fallback),
                tex,
                format!("active_work_{id}"),
                None,
            )
        }
    };
    if ![key, "speed_buy", "speed_stop", "close"]
        .iter()
        .all(|k| art.contains_key(*k))
    {
        return false;
    }
    // Reserve room for the bottom confirmation even when it is hidden.
    // Keep the 394-point order centred unless the drawer would be clipped.
    let mut p = Panel::open(view, camera, [496., 430.], true);
    let height = f64::from(camera.height) / p.scale;
    p.origin[1] = (height * 0.5 - 197.).min(height - 430.);
    let bg = texture_node(scene, key, art[key].clone(), p.at(0., 0., 496., 394.)).unwrap();
    p.frame(
        view,
        scene,
        bg,
        text(
            msg!(production_dialogs.in_progress, ru),
            msg!(production_dialogs.in_progress, en),
        ),
        Action::Close,
    );
    const CENTER: f64 = 394.; // Centre of the action buttons and the turf.
    // Keep the live name above the sprite. Some upgrades have both a cost
    // and a time effect and some localised names take a second line.
    let mut name = label(
        "name_txt",
        title.replace("\n", " "),
        p.at(CENTER - 76., 77., 152., 30.),
        13.5,
        0x332c23,
        "center",
    );
    name.multiline = true;
    name.font_family = "Candara".into();
    name.line_height = 14.;
    let lines = loop {
        let height = crate::interface_text::candara_height(&name, &name.text);
        let lines = (height / name.line_height).round() as usize;
        if lines <= 1
            || (lines == 2 && (key != "speed_object" || name.font_size <= 12.))
            || name.font_size <= 10.
        {
            break lines;
        }
        name.font_size -= 0.5;
        name.line_height -= 0.5;
    };
    name.rect[1] += if lines > 1 { -4. } else { 2. };
    p.draw(view, name);
    let (slot, anchor) = if q.kind == Kind::Construction {
        // Anchor the centre of the foundation at the turf centre (y=173).
        (p.at(CENTER - 56., 95., 112., 78.), "production_building")
    } else if key == "speed_object" {
        (p.at(CENTER - 56., 105., 112., 78.), "production_preview")
    } else {
        let side = if q.kind == Kind::Upgrade { 66. } else { 50. };
        (
            p.at(CENTER - side * 0.5, 140. - side * 0.5, side, side),
            "production_icon",
        )
    };
    let mut preview = texture_node(scene, &portrait_id, portrait.into(), slot).unwrap();
    preview.parents.push(anchor.into());
    p.draw(view, preview);
    if let Some((icon, count)) = output {
        let w = match icon {
            "oil_icon" => 18.,
            "money_icon" => 25.5,
            _ => 30.,
        };
        let digits = count.to_string();
        let x = CENTER - (w + 5. + 11. * digits.len() as f64) / 2.;
        if let Some(node) = hospital::button_art(scene, icon, icon, p.at(x, 182., w, 23.)) {
            p.draw(view, node);
        }
        p.draw(
            view,
            row_button_text(
                label(
                    "value_txt",
                    digits,
                    p.at(x + w + 5., 181., 70., 28.),
                    21.,
                    0xffffff,
                    "left",
                ),
                1.,
                0x493014,
            ),
        );
    }
    // The clock is part of the background. Anchor the timer at its right
    // edge, so short values stay next to it as the countdown changes.
    let remaining = timer(scene, q.remaining);
    let remaining = if q.remaining < 3600 {
        format!("0:{:02}:{:02}", q.remaining / 60, q.remaining % 60)
    } else {
        remaining
    };
    let size = if remaining.chars().count() > 8 {
        16.
    } else {
        20.
    };
    let time = label(
        "timer_txt",
        remaining,
        p.at(374., 226. - size * 0.56, 90., 29.),
        size,
        0xffffff,
        "left",
    );
    p.draw(view, row_button_text(time, 1.1, 0x30291f));
    p.button(
        view,
        scene,
        "speed_buy",
        Action::ResourceSpeedup,
        p.at(CENTER - 79., 246., 158., 50.),
    );
    let caption = text(
        msg!(confirmation.speed_up, ru),
        msg!(confirmation.speed_up, en),
    );
    // Use the same control paths as the IPA. The renderer measures the
    // actual glyphs and centres caption, banknote and price together.
    let size = match q.cash {
        0..=99 => 18.,
        100..=999 => 17.,
        _ => 16.,
    };
    let y = 269. - size * 0.56;
    let mut title = row_button_text(
        label(
            "buybtn_txt",
            caption.into(),
            p.at(319., y, 80., 30.),
            size,
            0xffffff,
            "left",
        ),
        1.,
        0x003850,
    );
    title.parents.push(title.id.clone());
    p.draw(view, title);
    if let Some(mut money) = hospital::button_art(
        scene,
        "realMoney_icon",
        "realMoney_icon",
        p.at(399., 257., 38.5, 28.),
    ) {
        money.parents.push(money.id.clone());
        p.draw(view, money);
    }
    let mut price = row_button_text(
        label(
            "buyprice_txt",
            q.cash.to_string(),
            p.at(438., y, 31., 30.),
            size,
            0xfafafa,
            "left",
        ),
        1.,
        0x003850,
    );
    price.parents.push(price.id.clone());
    p.draw(view, price);
    if state.process_cancel_quote(scene, uid, wall).is_ok() {
        p.button(
            view,
            scene,
            "speed_stop",
            Action::ProcessCancel,
            p.at(315., 292., 158., 40.),
        );
        let cancel = label(
            "process_cancel_txt",
            text(
                msg!(production_dialogs.cancel, ru),
                msg!(production_dialogs.cancel, en),
            )
            .into(),
            p.at(323., 301., 142., 25.),
            16.,
            0xffffff,
            "center",
        );
        p.draw(view, row_button_text(cancel, 1.1, 0x50442d));
    }
    true
}
