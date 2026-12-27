//! Shared SWF 029 confirmation for the active order on screen.
use super::{
    Action, Kind, Panel, Quote, Scene, View, hospital, label, row_button_text, texture_node,
};

pub enum Confirmation<'a> {
    Speedup(&'a Quote),
    Cancel(i64),
}

fn question(kind: Kind, ru: bool) -> &'static str {
    match (kind, ru) {
        (Kind::Construction, true) => msg!(confirmation.finish_construction_now, ru),
        (Kind::Construction, false) => msg!(confirmation.finish_construction_now, en),
        (Kind::Research, true) => msg!(confirmation.finish_research_now, ru),
        (Kind::Research, false) => msg!(confirmation.finish_research_now, en),
        (Kind::Upgrade, true) => msg!(confirmation.finish_upgrade_now, ru),
        (Kind::Upgrade, false) => msg!(confirmation.finish_upgrade_now, en),
        (Kind::Recovery, true) => msg!(confirmation.finish_recovery_now, ru),
        (Kind::Recovery, false) => msg!(confirmation.finish_recovery_now, en),
        (_, true) => msg!(confirmation.finish_production_now, ru),
        (_, false) => msg!(confirmation.finish_production_now, en),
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
        Confirmation::Cancel(_) => None,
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
            (
                "speed_caption",
                text(
                    msg!(confirmation.speed_up, ru),
                    msg!(confirmation.speed_up, en),
                ),
                110.,
                70.,
            ),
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
        text(msg!(render.back, ru), msg!(render.back, en))
    } else {
        let Confirmation::Cancel(refund_percent) = choice else {
            unreachable!()
        };
        caption(
            view,
            "cancel_question",
            text(
                msg!(confirmation.cancel_this_process, ru),
                msg!(confirmation.cancel_this_process, en),
            ),
            38.,
            11.5,
            420.,
            16.,
            0x302314,
        );
        caption(
            view,
            "cancel_refund",
            &if ru {
                format!(
                    msg!(confirmation.refund_percent, ru),
                    refund_percent = refund_percent
                )
            } else {
                format!(
                    msg!(confirmation.refund_percent, en),
                    refund_percent = refund_percent
                )
            },
            38.,
            28.5,
            420.,
            16.,
            0x302314,
        );
        caption(
            view,
            "cancel_yes",
            text(msg!(tactical.yes_label, ru), msg!(tactical.yes_label, en)),
            103.,
            60.,
            140.,
            21.,
            0x384600,
        );
        text(msg!(tactical.no_label, ru), msg!(tactical.no_label, en))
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
