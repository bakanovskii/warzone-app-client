//! Friends from the online profile with the same base visit used by the leagues.
use crate::{
    Camera, Scene,
    interface::{Action, Hit, View, lang},
    interface_pvp::{
        art, draw, label, row_button_text, row_name, row_text_effect, solid, texture_node,
    },
    online::FriendList,
};

const SIZE: [f64; 2] = [480., 320.];

fn layout(camera: &Camera) -> ([f64; 2], f64) {
    let [width, height] = SIZE;
    let scale = crate::hud::scale(camera)
        .min(f64::from(camera.width) / (width + 12.))
        .min(f64::from(camera.height) / (height + 12.));
    (
        [
            (f64::from(camera.width) / scale - width) / 2.,
            (f64::from(camera.height) / scale - height) / 2.,
        ],
        scale,
    )
}

fn asset(scene: &Scene, suffix: &str, rect: [f64; 4]) -> Option<super::Node> {
    texture_node(
        scene,
        suffix,
        format!("assets/bcm_gui_friendlist_{suffix}.png"),
        rect,
    )
}

/// The field hospital uses the same framed panel as the friend list.
pub(crate) fn panel(v: &mut View, scene: &Scene, camera: &Camera, title: &str) -> ([f64; 2], f64) {
    let ([x, y], scale) = layout(camera);
    let at = |dx, dy, w, h| [x + dx, y + dy, w, h];
    let close = at(448., 0., 32., 33.);
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    v.scroll_max = 0.;
    v.popup_shade(&solid("friends_shade", [0.; 4], 0), camera);
    draw(
        v,
        solid("friends_backing", at(4., 4., 472., 312.), 0x6e6247),
        scale,
        None,
    );
    for (suffix, rect, fallback) in [
        ("child0_child0", at(6., 5., 468., 309.), 0xbdae87),
        ("child0_child16", at(1., 0., 478., 319.), 0x8e7949),
        ("child1", at(11., 37., 458., 272.), 0xf2e9cf),
        ("scroll", at(16., 41.5, 448., 262.), 0xded8c1),
        ("child3", at(10., 5., 460., 27.), 0x5e5540),
        ("child5", at(0., 0., 18., 18.), 0x8e7949),
        ("child6", at(0., 302., 18., 18.), 0x8e7949),
        ("child7", at(462., 302., 18., 18.), 0x8e7949),
        ("close_btn", close, 0x972e20),
    ] {
        draw(
            v,
            asset(scene, suffix, rect).unwrap_or_else(|| solid(suffix, rect, fallback)),
            scale,
            None,
        );
    }
    let mut title = label(
        "friends_title",
        title.into(),
        at(44., 6., 392., 24.),
        19.,
        0xffd623,
        "center",
    );
    title.font_family = "a_DomIno".into();
    draw(v, row_name(title, 1.), scale, None);
    v.hits.push(Hit {
        action: Action::Close,
        rect: close.map(|n| n * scale),
    });
    ([x, y], scale)
}

pub fn build(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    list: &FriendList,
    russian: bool,
    scroll: f64,
) {
    let text = |ru, en| if russian { ru } else { en };
    let ([x, y], scale) = panel(
        v,
        scene,
        camera,
        text(
            msg!(friends.your_friends, ru),
            msg!(friends.your_friends, en),
        ),
    );
    let at = |dx, dy, w, h| [x + dx, y + dy, w, h];
    let hit = |action, rect: [f64; 4]| Hit {
        action,
        rect: rect.map(|n| n * scale),
    };
    let bot_button = at(309., 273., 147., 26.);
    draw(
        v,
        asset(scene, "item_friend0_btn_visit", bot_button)
            .unwrap_or_else(|| solid("friends_telegram_bg", bot_button, 0x637823)),
        scale,
        None,
    );
    draw(
        v,
        row_button_text(
            label(
                "friends_telegram",
                text(
                    msg!(friends.open_bot_in_telegram, ru),
                    msg!(friends.open_bot_in_telegram, en),
                )
                .into(),
                at(312., 278., 141., 16.),
                13.,
                0xffffff,
                "center",
            ),
            1.,
            0x374600,
        ),
        scale,
        None,
    );
    v.hits.push(hit(Action::FriendsBot, bot_button));
    {
        draw(
            v,
            solid("friends_code_border", at(22., 275., 221., 23.), 0x968458),
            scale,
            None,
        );
        draw(
            v,
            solid("friends_code_bg", at(23., 276., 219., 21.), 0x554930),
            scale,
            None,
        );
        draw(
            v,
            row_name(
                label(
                    "friends_code",
                    format!(
                        "{}  {}",
                        text(
                            msg!(friends.your_base_code, ru),
                            msg!(friends.your_base_code, en)
                        ),
                        list.own_code
                    ),
                    at(26., 279., 213., 16.),
                    11.,
                    0xffefbf,
                    "center",
                ),
                0.65,
            ),
            scale,
            None,
        );
    }

    let clip = at(16., 43., 448., 225.);
    if list.players.is_empty() {
        draw(
            v,
            label(
                "friends_empty",
                text(
                    msg!(friends.no_friends_yet, ru),
                    msg!(friends.no_friends_yet, en),
                )
                .into(),
                at(44., 129., 392., 20.),
                16.,
                0x4a3929,
                "center",
            ),
            scale,
            Some(clip),
        );
        draw(
            v,
            label(
                "friends_hint",
                text(
                    msg!(friends.open_the_bot_and_tap_add_friend, ru),
                    msg!(friends.open_the_bot_and_tap_add_friend, en),
                )
                .into(),
                at(44., 153., 392., 18.),
                11.,
                0x5d4f37,
                "center",
            ),
            scale,
            Some(clip),
        );
        return;
    }
    let rows = list.players.len().div_ceil(4);
    let step = 136.;
    v.scroll_max = (rows as f64 * step - clip[3]).max(0.) * scale;
    let scroll = scroll.clamp(0., v.scroll_max) / scale;
    for (index, friend) in list.players.iter().enumerate() {
        let left = clip[0] + 7. + (index % 4) as f64 * 110.5;
        let top = clip[1] + 3. + (index / 4) as f64 * step - scroll;
        if top + step <= clip[1] || top >= clip[1] + clip[3] {
            continue;
        }
        let rect = |dx, dy, w, h| [left + dx, top + dy, w, h];
        let portrait = rect(32., 31., 36., 36.);
        let button = rect(9.5, 106., 81., 24.);
        for (suffix, r, fallback) in [
            ("item_friend0_child0", rect(-2.5, 0., 105., 126.), 0xfdf9ec),
            (
                "item_friend0_child2_child0",
                rect(29., 28., 42., 42.),
                0x514031,
            ),
            ("item_friend0_item_icon", portrait, 0x9a8268),
            (
                "item_friend0_level_icon_child0",
                rect(58., 46., 28., 28.),
                0x9ca747,
            ),
            ("item_friend0_btn_visit", button, 0x637823),
        ] {
            let mut node = asset(scene, suffix, r).unwrap_or_else(|| solid(suffix, r, fallback));
            if suffix == "item_friend0_btn_visit" {
                node.id = "friend_visit_button".into();
                node.parents.push("source_button_background".into());
            }
            draw(v, node, scale, Some(clip));
        }
        if !friend.can_visit {
            v.draws.last_mut().unwrap().opacity = 100;
        }
        if let Some(icon) = art(
            scene,
            "pvp_leaderboard",
            "row_other_child4",
            rect(20., 72., 19., 12.),
        ) {
            draw(v, icon, scale, Some(clip));
        }
        let mut level = label(
            "friend_level",
            friend.level.to_string(),
            rect(58., 50.5, 24., 19.),
            12.,
            0x3f3f1f,
            "center",
        );
        level.font_family = "AGAalenBold Roman".into();
        level.glow = Some(row_text_effect(0xffffcc, 10., 0.9, 0.));
        draw(v, level, scale, Some(clip));

        let (rank, grade) = military_rank(friend.honor);
        if let Some(ui) = &scene.interface {
            for (symbol, x, y) in [
                (format!("pvp_rank_{rank}"), 28.5, 93.),
                (format!("pvp_rank_grade_{grade}"), 29.5, 91.),
            ] {
                if let Some(badge) = ui.symbols.get(&symbol) {
                    for piece in &badge.nodes {
                        let mut node = piece.clone();
                        let [dx, dy, w, h] = node.rect.map(|n| n * 0.52);
                        node.rect = rect(x + dx, y + dy, w, h);
                        draw(v, node, scale, Some(clip));
                    }
                }
            }
        }
        for (id, value, r, size, color, align) in [
            (
                "friend_name",
                friend.name.clone(),
                rect(5., 3.5, 90., 23.),
                10.,
                0x4a2500,
                "center",
            ),
            (
                "friend_honor",
                friend.honor.to_string(),
                rect(41., 71., 57., 13.),
                9.,
                0x353029,
                "left",
            ),
            (
                "friend_rank",
                lang(scene, &format!("#rank_base_{rank}"), "").into(),
                rect(41., 81., 59., 17.),
                9.,
                0x353029,
                "left",
            ),
            (
                "friend_rank_grade",
                lang(scene, &format!("#rank_add_{grade}"), "").into(),
                rect(41., 89., 59., 10.),
                8.,
                0x5d5140,
                "left",
            ),
        ] {
            let mut node = label(id, value, r, size, color, align);
            node.font_family = if id == "friend_rank_grade" {
                "Franklin Gothic Medium Cond"
            } else {
                "Franklin Gothic Demi Cond"
            }
            .into();
            node.bold = false;
            node.multiline = matches!(id, "friend_name" | "friend_rank");
            node.line_height = if id == "friend_name" { 9. } else { 7.5 };
            draw(v, node, scale, Some(clip));
        }
        let caption = if friend.can_visit {
            text(msg!(friends.visit, ru), msg!(friends.visit, en))
        } else {
            text(msg!(friends.no_base, ru), msg!(friends.no_base, en))
        };
        draw(
            v,
            row_button_text(
                label(
                    "friend_visit",
                    caption.into(),
                    rect(9.5, 110.5, 81., 15.),
                    12.,
                    0xffffff,
                    "center",
                ),
                1.,
                0x374600,
            ),
            scale,
            Some(clip),
        );
        let first = button[1].max(clip[1]);
        let last = (button[1] + button[3]).min(clip[1] + clip[3]);
        if friend.can_visit && first < last {
            v.hits.push(hit(
                Action::VisitFriend(index),
                [button[0], first, button[2], last - first],
            ));
        }
    }
}

const LAST_STEP: i64 = 19 * 5 - 1;

fn honor_threshold(step: i64) -> i64 {
    use crate::tuning::{RANK_HONOR_OFFSET, RANK_HONOR_SCALE};
    RANK_HONOR_SCALE * step * (step + RANK_HONOR_OFFSET)
}

/// Rank and grade correspond to the 19 portrait icons and five chevrons.
/// At the last grade the HUD shows lifetime honor without a denominator.
pub fn rank_progress(honor: i64) -> (i64, i64, Option<i64>) {
    let step = (1..=LAST_STEP)
        .rev()
        .find(|&step| honor_threshold(step) <= honor)
        .unwrap_or(0);
    let next = (step < LAST_STEP).then(|| honor_threshold(step + 1));
    (step / 5 + 1, step % 5 + 1, next)
}

pub fn military_rank(honor: i64) -> (i64, i64) {
    let (rank, grade, _) = rank_progress(honor);
    (rank, grade)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_and_hud_follow_every_grade_boundary() {
        assert_eq!(rank_progress(0), (1, 1, Some(honor_threshold(1))));
        for step in 1..=LAST_STEP {
            let threshold = honor_threshold(step);
            assert_eq!(rank_progress(threshold - 1).2, Some(threshold));
            assert_eq!(military_rank(threshold), (step / 5 + 1, step % 5 + 1));
        }
        assert_eq!(rank_progress(i64::MAX), (19, 5, None));
    }
}
