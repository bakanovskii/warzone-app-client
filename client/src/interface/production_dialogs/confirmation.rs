//! Shared SWF 029 confirmation for the active order on screen.
use super::{
    Action, Kind, Panel, Quote, Scene, View, hospital, label, row_button_text, texture_node,
};

pub enum Confirmation<'a> {
    Speedup(&'a Quote),
    Cancel,
}

fn question(kind: Kind, ru: bool) -> &'static str {
    match (kind, ru) {
        (Kind::Construction, true) => "Завершить строительство сейчас?",
        (Kind::Construction, false) => "Finish construction now?",
        (Kind::Research, true) => "Завершить исследование сейчас?",
        (Kind::Research, false) => "Finish research now?",
        (Kind::Upgrade, true) => "Завершить улучшение сейчас?",
        (Kind::Upgrade, false) => "Finish the upgrade now?",
        (Kind::Recovery, true) => "Завершить восстановление сейчас?",
        (Kind::Recovery, false) => "Finish recovery now?",
        (_, true) => "Завершить производство сейчас?",
        (_, false) => "Finish production now?",
    }
}

/// Return false when the order used the IPA layout or the pack predates
/// these sprites. In either case the caller still opens a payment prompt.
pub fn confirm(
    view: &mut View,
    scene: &Scene,
    ru: bool,
    choice: Confirmation<'_>,
    elapsed: f64,
) -> bool {
    let Some(ui) = &scene.interface else {
        return false;
    };
    let art = &ui.production_dialogs;
    if !["speed_panel", "speed_yes", "speed_no"]
        .iter()
        .all(|id| art.contains_key(*id))
    {
        return false;
    }
    let Some(buy) = view.draws.iter().find(|d| d.node.id == "speed_buy") else {
        return false;
    };
    // Place the drawer relative to the already rendered order. Its top
    // edge must not move when pressing either of the order's two buttons.
    let [x, y, w, _] = buy.node.rect;
    let scale = w / 158.;
    let panel = Panel {
        origin: [x / scale - 315., y / scale - 246.],
        scale,
    };
    // are_you_sure (18) moves buttons (17) for eight frames at 30 fps.
    // The remaining sixteen frames hold the final pose. The parent starts
    // at -205, the order's exported origin is 197 and the seam is at 334.
    const Y: [f64; 8] = [225., 248., 271., 293.95, 317., 340., 328., 336.];
    let frame = ((elapsed * 30.) as usize).min(Y.len() - 1);
    let clip = panel.at(0., 334., 496., 96.).map(|v| v * scale);
    let p = Panel {
        origin: [panel.origin[0], panel.origin[1] + Y[frame]],
        scale,
    };
    let paid = match choice {
        Confirmation::Speedup(q) => {
            let Some(money) = hospital::button_art(
                scene,
                "realMoney_icon",
                "speed_money",
                p.at(181., 48.5, 31., 23.),
            ) else {
                return false;
            };
            Some((q, money))
        }
        Confirmation::Cancel => None,
    };
    let text = |ru_text, en_text| if ru { ru_text } else { en_text };
    let start = view.draws.len();
    // Keep the other order action available even while the drawer slides.
    let switch = if paid.is_some() {
        Action::ProcessCancel
    } else {
        Action::ResourceSpeedup
    };
    view.hits
        .retain(|h| h.action == Action::Close || h.action == switch);
    let order_hits = view.hits.len();
    p.draw(
        view,
        texture_node(
            scene,
            "speed_panel",
            art["speed_panel"].clone(),
            p.at(27., -5., 442., 84.),
        )
        .unwrap(),
    );
    // The SWF's scaled up-state sprites have 4/5 points of transparent
    // padding. Their 140×40 faces fit the two recesses at x=103 and 253.
    p.button(
        view,
        scene,
        "speed_yes",
        Action::Confirm,
        p.at(99., 35., 148., 50.),
    );
    p.button(
        view,
        scene,
        "speed_no",
        Action::Dismiss,
        p.at(249., 35., 148., 50.),
    );
    let caption = |view: &mut View, id: &str, value: &str, x, cy, width, size, shadow| {
        let n = label(
            id,
            value.into(),
            p.at(x, cy - size * 0.56, width, size + 5.),
            size,
            0xffffff,
            "center",
        );
        p.draw(view, row_button_text(n, 1., shadow));
    };
    let back = if let Some((q, mut money)) = paid {
        caption(
            view,
            "speed_question",
            question(q.kind, ru),
            38.,
            20.,
            420.,
            18.,
            0x302314,
        );
        let price = q.cash.to_string();
        let size = match price.len() {
            1 | 2 => 18.,
            3 => 17.,
            _ => 15.,
        };
        // Use the same measured caption / banknote / price group as the
        // main button, with a separate control path for this instance.
        money.parents = vec!["speed_yes".into(), money.id.clone()];
        p.draw(view, money);
        for (id, value, x, width) in [
            ("speed_caption", text("Ускорить", "Speed up"), 110., 70.),
            ("speed_price", price.as_str(), 212., 31.),
        ] {
            let mut n = label(
                id,
                value.into(),
                p.at(x, 60. - size * 0.56, width, 25.),
                size,
                0xffffff,
                "left",
            );
            n.parents = vec!["speed_yes".into(), id.into()];
            p.draw(view, row_button_text(n, 1., 0x384600));
        }
        text("Назад", "Back")
    } else {
        caption(
            view,
            "cancel_question",
            text("Отменить процесс?", "Cancel this process?"),
            38.,
            11.5,
            420.,
            16.,
            0x302314,
        );
        caption(
            view,
            "cancel_refund",
            text(
                "Вернётся 50% ресурсов и материалов",
                "You will get 50% of resources and materials back",
            ),
            38.,
            28.5,
            420.,
            16.,
            0x302314,
        );
        caption(
            view,
            "cancel_yes",
            text("Да", "Yes"),
            103.,
            60.,
            140.,
            21.,
            0x384600,
        );
        text("Нет", "No")
    };
    caption(view, "speed_back", back, 253., 60., 140., 21., 0x761803);
    for draw in &mut view.draws[start..] {
        draw.clip = Some(clip);
    }
    if frame + 1 < Y.len() {
        // Never allow a tap through the order or a half-visible button.
        view.hits.truncate(order_hits);
        view.draw_direct = true;
    }
    true
}
