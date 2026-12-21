//! Daily task using the base game's bundled quest artwork.
use super::{Action, Camera, Scene, State, View};
use crate::interface::{Node, pvp};

#[path = "daily_icons.rs"]
mod daily_icons;

fn fit(mut node: Node, x: f64, y: f64, side: f64) -> Node {
    let k = side / node.rect[2].max(node.rect[3]).max(1.);
    let (w, h) = (node.rect[2] * k, node.rect[3] * k);
    node.rect = [x - w / 2., y - h / 2., w, h];
    node
}

pub(crate) fn daily(v: &mut View, scene: &Scene, state: &State, camera: &Camera, now: i64) -> bool {
    let (Some(c), Some(task)) = (scene.interface.as_ref(), crate::daily::current(state)) else {
        return false;
    };
    let english = state.language_id() == 0;
    let q = task.quest(english);
    let ready = task.ready();
    let tr = |ru, en| if english { en } else { ru };
    let root = &c.symbols["quests"];
    super::modal(v);
    v.draw_direct = true;
    v.scroll_max = 0.;
    v.popup_shade(&root.nodes[0], camera);
    let (o, s) = super::centered(camera, root.size);
    v.add(
        root,
        o,
        s,
        |n| {
            !matches!(
                n.id.as_str(),
                "pointer" | "bottom_gradient" | "top_gradient"
            )
        },
        |n| {
            Some(match n.id.as_str() {
                "header_txt" => q.name.clone(),
                "ok_btn_txt" => if ready {
                    tr("Забрать", "Claim")
                } else {
                    tr("В бой", "Attack")
                }
                .into(),
                _ => String::new(),
            })
        },
        None,
    );
    v.button(root, "close_btn", o, s, Action::Close);
    v.button(
        root,
        "ok_btn",
        o,
        s,
        if ready {
            Action::ClaimDaily(task.day)
        } else {
            Action::DailyFight
        },
    );

    let mut draw = |mut n: Node| {
        n.rect[0] += o[0];
        n.rect[1] += o[1];
        pvp::draw(v, n, s, None);
    };
    if let Some(badge) = daily_icons::objective(c, "badge") {
        draw(fit(badge, 35., 63., 50.));
    }
    let intro = if ready {
        tr("Задание выполнено", "Mission complete")
    } else {
        tr(
            "Выполни любые 2 цели из 3",
            "Complete any 2 of 3 objectives",
        )
    };
    draw(pvp::label(
        "daily_goal",
        format!("{intro}  ·  {}", daily_icons::clock(now)),
        [75., 41., 386., 23.],
        15.,
        0x503b1a,
        "center",
    ));
    let completed = task.complete();
    for (i, goal) in q.exercises.iter().enumerate() {
        let cy = 88. + i as f64 * 47.;
        draw(pvp::solid("divider", [80., cy - 24., 376., 1.], 0xe8e5dc));
        if let Some(icon) = daily_icons::objective(c, &goal.icon) {
            draw(fit(icon, 104., cy, 38.));
        }
        let color = if completed[i] {
            0x538005
        } else if ready {
            0x897c6a
        } else {
            0x564226
        };
        let mut copy = pvp::label(
            "description_txt",
            goal.text.clone(),
            [132., cy - 16., 235., 37.],
            14.,
            color,
            "left",
        );
        copy.multiline = true;
        copy.bold = true;
        draw(copy);
        if completed[i]
            && let Some(n) = c.symbols["quests_item"]
                .nodes
                .iter()
                .find(|n| n.id == "complete_icon")
        {
            draw(fit(n.clone(), 410., cy, 28.));
        } else {
            let value = if ready && !completed[i] {
                tr("Не требуется", "Optional").into()
            } else {
                format!("{}/{}", task.counts[i], goal.value)
            };
            draw(pvp::label(
                "counter_txt",
                value,
                [365., cy - 11., 90., 22.],
                if ready { 12. } else { 15. },
                color,
                "center",
            ));
        }
    }
    draw(pvp::label(
        "rewards_caption_txt",
        tr("Твоя награда", "Your reward").into(),
        [75., 201., 386., 23.],
        14.,
        0x503b1a,
        "center",
    ));
    for (i, a) in q.awards.iter().enumerate() {
        let x = 268. + (i as f64 + 0.5 - q.awards.len() as f64 / 2.) * 65.;
        let art = if a.kind == "item" {
            c.item_icons.get(&a.item_id).and_then(|s| s.nodes.first())
        } else {
            c.symbols["quests_bottom"].nodes.iter().find(|n| {
                n.kind == "image"
                    && n.parents
                        .iter()
                        .any(|p| super::award_group(p) == Some(a.kind.as_str()))
            })
        };
        if let Some(n) = art {
            draw(fit(n.clone(), x, 240., 32.));
        }
        draw(pvp::label(
            "quest_reward_value",
            a.count.clone(),
            [x - 32., 257., 64., 22.],
            15.,
            0x503b1a,
            "center",
        ));
    }
    true
}
