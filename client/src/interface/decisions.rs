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
    fn body(&mut self, id: &str, text: &str, rect: Rect, size: f64) {
        let mut n = label(id, text.into(), rect, size, 0x684729, "center");
        n.multiline = true;
        n.font_family = "Candara".into();
        self.put(n);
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
            for (sy, y, h) in [(0, 0., 70), (70, 35., 115), (370, 150., 26)] {
                frame.source = Some([0, sy, t.width, h * 2]);
                frame.rect = [0., y, 290., h.into()];
                self.put(frame.clone());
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
        self.card(text("Роспуск отряда", "Disband squad"), false)?;
        let name = self.scene.item_name(id, text("Отряд", "Squad"));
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
            text("Распустить отряд?", "Disband this squad?"),
            [129., 70., 148., 24.],
            14.,
        );
        self.body(
            "disband_warning",
            text(
                "Вернуть его на базу\nбудет нельзя.",
                "This squad will be\npermanently lost.",
            ),
            [129., 97., 148., 40.],
            13.,
        );
        self.button(
            Action::Confirm,
            "capacity_cancel",
            text("Распустить", "Disband"),
            [15., 161., 140., 35.],
        )?;
        self.button(
            Action::Dismiss,
            "speed_stop",
            text("Оставить", "Keep"),
            [162., 161., 113., 35.],
        )
    }
    fn component(&mut self, id: u32, price: i64, ru: bool) -> Option<()> {
        let text = |r, e| if ru { r } else { e };
        self.card(text("Покупка детали", "Buy component"), true)?;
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
        let name = self.scene.item_name(id, text("Деталь", "Component"));
        self.body("item_purchase_name", name, [104., 55., 161., 61.], 15.);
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
                text("Купить", "Buy").into(),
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
            "capacity_cancel",
            text("Отмена", "Cancel"),
            [163., 126., 109., 34.],
        )
    }
    fn energy(&mut self, ru: bool) -> Option<()> {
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
        self.body(
            "refill_question",
            if ru {
                "Восстановить весь запас энергии?"
            } else {
                "Restore all your energy?"
            },
            [88., 36., 219., 33.],
            14.,
        );
        let mut cash = self.image("energy_refill", "cacheicon_img")?;
        cash.rect = [175., 71., 34., 25.];
        self.put(cash);
        self.body(
            "refill_price",
            &super::energy::price(self.scene).to_string(),
            [211., 71., 26., 25.],
            18.,
        );
        self.button(
            Action::Confirm,
            "capacity_get",
            if ru { "Пополнить" } else { "Refill" },
            [39., 112., 124., 33.],
        )?;
        self.button(
            Action::Dismiss,
            "speed_stop",
            if ru { "Назад" } else { "Back" },
            [170., 112., 121., 33.],
        )
    }
    fn fight(&mut self, attack: bool, ru: bool) -> Option<()> {
        self.put(self.image("message", "")?);
        self.close(271., 0.)?;
        let (body, caption) = match (attack, ru) {
            (true, true) => ("Атака завершит перемирие.\nНачать бой?", "Атаковать"),
            (true, false) => ("Attacking will end your truce.\nStart battle?", "Attack"),
            (false, true) => ("Ты действительно хочешь сдаться?", "Сдаться"),
            (false, false) => ("Are you sure you want to surrender?", "Surrender"),
        };
        self.body("battle_question", body, [19., 25., 262., 60.], 14.);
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
            if ru { "Отмена" } else { "Cancel" },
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
        Component(..) => [293., 176.],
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
        Refill => panel.energy(ru)?,
        Disband(id) => panel.disband(state, id, ru)?,
        Component(id, price) => panel.component(id, price, ru)?,
    }
    view.popup_shade(&panel.view.draws.first()?.node, camera);
    view.modal = true;
    view.hits = panel.view.hits;
    view.blocks.clear();
    view.draws.extend(panel.view.draws);
    Some(())
}
