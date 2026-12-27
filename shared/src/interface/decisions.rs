//! Presentation only. The caller owns the pending quote and rechecks it on Confirm.
//! Build into a temporary view so a missing sprite cannot leave a partial dialog.
use super::{
    Action, Config, Hit, Node, View, lab,
    pvp::{draw, label, row_button_text, texture_node},
};
use crate::{Camera, Scene, production::State};

#[derive(Clone, Copy)]
pub enum Decision {
    Surrender,
    EndTruce,
    Refill,
    Disband(u32),
    Component(u32, i64),
    BuyTruce(u32),
}

type Rect = [f64; 4];
struct Panel<'a> {
    scene: &'a Scene,
    ui: &'a Config,
    view: View,
    origin: [f64; 2],
    scale: f64,
}

impl Panel<'_> {
    fn put(&mut self, mut n: Node) {
        n.rect[0] += self.origin[0];
        n.rect[1] += self.origin[1];
        draw(&mut self.view, n, self.scale, None);
    }
    fn hit(&mut self, action: Action, mut rect: Rect) {
        rect[0] += self.origin[0];
        rect[1] += self.origin[1];
        self.view.hits.push(Hit {
            action,
            rect: rect.map(|d| d * self.scale),
        });
    }
    fn image(&self, symbol: &str, group: &str) -> Option<Node> {
        self.ui
            .symbols
            .get(symbol)?
            .nodes
            .iter()
            .find(|n| n.kind == "image" && n.group == group)
            .cloned()
    }
    fn close(&mut self, x: f64, y: f64) -> Option<()> {
        let mut n = self.image("message", "close_btn")?;
        n.rect = [x, y, 32., 33.];
        n.parents.push("source_button_background".into());
        self.put(n);
        self.hit(Action::Dismiss, [x - 2., y - 2., 36., 37.]);
        Some(())
    }
    fn body_label(id: &str, text: &str, rect: Rect, size: f64) -> Node {
        let mut n = label(id, text.into(), rect, size, 0x684729, "center");
        n.multiline = true;
        n.font_family = "Candara".into();
        n
    }
    fn body(&mut self, id: &str, text: &str, rect: Rect, size: f64) {
        self.put(Self::body_label(id, text, rect, size));
    }
    fn button(&mut self, action: Action, face: &str, caption: &str, rect: Rect) -> Option<()> {
        let [x, y, w, h] = rect;
        // The 090 and 029 sprites have different transparent gutters.
        let (dx, dy, color) = match face {
            "speed_stop" => (w / 37.5, h / 6., 0x50442d),
            "capacity_cancel" => (w / 40., h / 8., 0x72180d),
            _ => (w / 40., h / 8., 0x384600),
        };
        let mut n = texture_node(
            self.scene,
            "decision_button",
            self.ui.production_dialogs.get(face)?.clone(),
            [x - dx, y - dy, w + dx * 2., h + dy * 2.],
        )?;
        n.parents.push("source_button_background".into());
        if caption.is_empty() {
            n.parents.push("item_purchase_btn".into())
        }
        self.put(n);
        self.hit(action, rect);
        if !caption.is_empty() {
            self.put(row_button_text(
                label(
                    "decision_caption",
                    caption.into(),
                    [x + 2., y + 5., w - 4., h - 8.],
                    17.,
                    0xffffff,
                    "center",
                ),
                1.,
                color,
            ));
        }
        Some(())
    }
    fn card(&mut self, title: &str, compact: bool) -> Option<()> {
        let mut frame = self.image("production_speedup", "")?;
        if compact {
            // Keep the original header and corner plates when shortening the card.
            let t = self.scene.textures.get(&frame.texture)?;
            if frame.source.is_some() || t.height != 422 {
                return None;
            }
            // Round shared edges together so a fractional scale cannot
            // expose a line of the shaded panel behind the receipt.
            let edge = |y: f64| ((self.origin[1] + y) * self.scale).round();
            for (sy, y, h) in [(0, 0., 150), (370, 150., 26)] {
                frame.source = Some([0, sy, t.width, h * 2]);
                frame.rect = [
                    (self.origin[0] * self.scale).round(),
                    edge(y),
                    (290. * self.scale).round(),
                    edge(y + f64::from(h)) - edge(y),
                ];
                draw(&mut self.view, frame.clone(), 1., None);
            }
        } else {
            self.put(frame)
        }
        self.close(261., 18.)?;
        let mut n = row_button_text(
            label(
                "decision_header",
                title.into(),
                [26., 1., 238., 27.],
                19.,
                0xffd400,
                "center",
            ),
            1.,
            0x382815,
        );
        n.font_family = "a_DomIno BoldItalic".into();
        self.put(n);
        Some(())
    }
    fn disband(&mut self, state: &State, id: u32, ru: bool) -> Option<()> {
        let text = |r, e| if ru { r } else { e };
        let portrait = state
            .unit_thumbnail(self.scene, id)
            .or_else(|| self.ui.shop_unit_thumbs.get(&id).map(String::as_str))?;
        self.card(
            text(
                msg!(decisions.disband_squad, ru),
                msg!(decisions.disband_squad, en),
            ),
            false,
        )?;
        let name = self
            .scene
            .item_name(id, text(msg!(ui.squad, ru), msg!(ui.squad, en)));
        self.body(
            "disband_name",
            name,
            [26., 37., 238., 23.],
            (400. / name.chars().count().max(1) as f64).min(17.),
        );
        let mut tile = self.image("production_speedup", "bottomTileImg")?;
        tile.rect = [20., 87., 106., 64.];
        self.put(tile);
        // Same baseline and alpha crop as the hospital recovery card.
        let mut n = texture_node(
            self.scene,
            "disband_preview",
            portrait.into(),
            [23., 68., 100., 66.],
        )?;
        n.parents.push("production_preview".into());
        self.put(n);
        self.body(
            "disband_question",
            text(
                msg!(decisions.disband_this_squad, ru),
                msg!(decisions.disband_this_squad, en),
            ),
            [129., 70., 148., 24.],
            14.,
        );
        self.body(
            "disband_warning",
            text(
                msg!(decisions.disband_warning, ru),
                msg!(decisions.disband_warning, en),
            ),
            [129., 97., 148., 40.],
            13.,
        );
        self.button(
            Action::Confirm,
            "capacity_cancel",
            text(msg!(decisions.disband, ru), msg!(decisions.disband, en)),
            [15., 161., 140., 35.],
        )?;
        self.button(
            Action::Dismiss,
            "speed_stop",
            text(msg!(decisions.keep, ru), msg!(decisions.keep, en)),
            [162., 161., 113., 35.],
        )
    }
    fn component(&mut self, id: u32, price: i64, ru: bool) -> Option<()> {
        let text = |r, e| if ru { r } else { e };
        self.card(
            text(
                msg!(decisions.buy_component, ru),
                msg!(decisions.buy_component, en),
            ),
            true,
        )?;
        let mut plate = self
            .ui
            .symbols
            .get("levelup_short")?
            .nodes
            .iter()
            .find(|n| n.rect == [20., 118., 230., 81.])?
            .clone();
        plate.source = Some([0, 42, 460, 120]);
        plate.rect = [19., 55., 252., 61.];
        self.put(plate);
        let mut icon = lab::material_icon(self.ui, id)?
            .nodes
            .iter()
            .find(|n| n.kind == "image")?
            .clone();
        icon.rect = [28., 59., 75., 53.];
        icon.parents.push("production_icon".into());
        self.put(icon);
        let name = self.scene.item_name(
            id,
            text(msg!(decisions.component, ru), msg!(decisions.component, en)),
        );
        self.body("item_purchase_name", name, [104., 55., 161., 61.], 15.);
        self.purchase_buttons(price, ru, "capacity_cancel")
    }
    fn truce(&mut self, item: u32, ru: bool) -> Option<()> {
        let &(_, hours, price) = crate::truce::OFFERS.iter().find(|t| t.0 == item)?;
        self.card(msg!(decisions.buy_a_truce, if ru), true)?;
        let question = if ru {
            format!(msg!(decisions.buy_a_hours_hour_truce, ru), hours = hours)
        } else {
            format!(msg!(decisions.buy_a_hours_hour_truce, en), hours = hours)
        };
        let mut title = label(
            "mid_question",
            question,
            [12., 35., 266., 25.],
            18.,
            0x584123,
            "center",
        );
        title.font_family = "Franklin Gothic Demi Cond".into();
        title.bold = false;
        self.put(title);
        self.put(super::pvp::solid(
            "mid_receipt",
            [19., 63., 252., 55.],
            0xeee7cf,
        ));
        let [_, dove] = self.ui.mid.as_ref()?;
        self.put(texture_node(
            self.scene,
            "mid_confirmation_dove",
            dove.clone(),
            [32., 66., 42., 49.],
        )?);
        self.body(
            "mid_destination",
            msg!(decisions.truce_inventory_hint, if ru),
            [77., 67., 183., 47.],
            15.,
        );
        self.purchase_buttons(price, ru, "speed_stop")
    }
    fn purchase_buttons(&mut self, price: i64, ru: bool, cancel_face: &str) -> Option<()> {
        let text = |r, e| if ru { r } else { e };
        self.button(Action::Confirm, "capacity_get", "", [18., 126., 137., 34.])?;
        let mut cash = self.image("production_speedup", "realMoney_icon")?;
        cash.id = "item_purchase_money".into();
        cash.rect = [87., 132., 30., 22.];
        let mut value = row_button_text(
            label(
                "item_purchase_price",
                price.to_string(),
                [118., 133., 36., 22.],
                17.,
                0xd4ff29,
                "left",
            ),
            1.,
            0x384600,
        );
        let mut buy = row_button_text(
            label(
                "item_purchase_caption",
                text(msg!(decisions.buy, ru), msg!(decisions.buy, en)).into(),
                [20., 133., 70., 22.],
                17.,
                0xffffff,
                "left",
            ),
            1.,
            0x384600,
        );
        for n in [&mut buy, &mut cash, &mut value] {
            n.parents = vec!["item_purchase_btn".into(), n.id.clone()];
            self.put(n.clone());
        }
        self.button(
            Action::Dismiss,
            cancel_face,
            text(msg!(tactical.cancel, ru), msg!(tactical.cancel, en)),
            [163., 126., 109., 34.],
        )
    }
    fn energy(&mut self, state: &State, ru: bool) -> Option<()> {
        self.put(self.image("energy_refill", "")?);
        let jar = self
            .ui
            .symbols
            .get("energy_refill")?
            .nodes
            .iter()
            .find(|n| n.kind == "image" && n.rect[2..] == [57., 102.])?
            .clone();
        self.put(jar);
        self.close(301., 5.5)?;
        let price = super::energy::price(self.scene);
        let before = state.resources["realMoney"];
        let after = before - price;
        let max = state.max_energy(self.scene);
        let title = msg!(decisions.buy_energy, if ru);
        self.body("refill_question", title, [88., 24., 211., 22.], 18.);
        let summary = if ru {
            format!(
                msg!(decisions.fill_to_max_for_price_banknotes, ru),
                max = max,
                price = price
            )
        } else {
            format!(
                msg!(decisions.fill_to_max_for_price_banknotes, en),
                max = max,
                price = price
            )
        };
        self.body("refill_price", &summary, [85., 52., 221., 21.], 15.);
        let mut cash = self.image("energy_refill", "cacheicon_img")?;
        cash.rect = [94., 77., 28., 21.];
        self.put(cash);
        self.body(
            "refill_balance",
            &format!("{before} - {price} = {after}"),
            [125., 76., 175., 23.],
            14.,
        );
        self.button(
            Action::Dismiss,
            "capacity_cancel",
            msg!(tactical.cancel, if ru),
            [39., 112., 124., 33.],
        )?;
        let caption = if ru {
            format!(msg!(decisions.buy_for_price, ru), price = price)
        } else {
            format!(msg!(decisions.buy_for_price, en), price = price)
        };
        self.button(
            Action::Confirm,
            "capacity_get",
            &caption,
            [170., 112., 121., 33.],
        )
    }
    fn fight(&mut self, attack: bool, ru: bool) -> Option<()> {
        self.put(self.image("message", "")?);
        self.close(271., 0.)?;
        let (body, caption) = match (attack, ru) {
            (true, true) => (
                msg!(decisions.attack_ends_truce, ru),
                msg!(decisions.attack, ru),
            ),
            (true, false) => (
                msg!(decisions.attack_ends_truce, en),
                msg!(decisions.attack, en),
            ),
            (false, true) => (
                msg!(tactical.are_you_sure_you_want_to_surrender, ru),
                msg!(tactical.surrender_button, ru),
            ),
            (false, false) => (
                msg!(tactical.are_you_sure_you_want_to_surrender, en),
                msg!(tactical.surrender_button, en),
            ),
        };
        // The white inset begins at y=16 and the buttons start at y=105.
        // Center the actual wrapped lines, including a two-line truce warning.
        let mut question = Self::body_label("battle_question", body, [19., 16., 262., 89.], 14.);
        question.parents.push("source_center_lines".into());
        self.put(question);
        self.button(
            Action::Confirm,
            if attack {
                "capacity_get"
            } else {
                "capacity_cancel"
            },
            caption,
            [31., 105., 116., 34.],
        )?;
        self.button(
            Action::Dismiss,
            "speed_stop",
            msg!(tactical.cancel, if ru),
            [153., 105., 116., 34.],
        )
    }
}

pub fn show(
    view: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    decision: Decision,
) -> Option<()> {
    use Decision::*;
    let ui = scene.interface.as_ref()?;
    if state.language_id() == 2 {
        return None;
    }
    let ru = state.language_id() == 1;
    let [w, h] = match decision {
        Surrender | EndTruce => [303., 139.],
        Refill => [333., 145.],
        Disband(_) => [293., 211.],
        Component(..) | BuyTruce(_) => [293., 176.],
    };
    let scale = crate::hud::scale(camera)
        .min(camera.width as f64 / (w + 8.))
        .min(camera.height as f64 / (h + 8.));
    let mut panel = Panel {
        scene,
        ui,
        view: View::default(),
        scale,
        origin: [
            (camera.width as f64 / scale - w) / 2.,
            (camera.height as f64 / scale - h) / 2.,
        ],
    };
    match decision {
        Surrender | EndTruce => panel.fight(matches!(decision, EndTruce), ru)?,
        Refill => panel.energy(state, ru)?,
        Disband(id) => panel.disband(state, id, ru)?,
        Component(id, price) => panel.component(id, price, ru)?,
        BuyTruce(item) => panel.truce(item, ru)?,
    }
    view.popup_shade(&panel.view.draws.first()?.node, camera);
    view.modal = true;
    view.hits = panel.view.hits;
    view.blocks.clear();
    view.draws.extend(panel.view.draws);
    Some(())
}
