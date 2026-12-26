//! The result strip reveals a receipt. It never writes to the wallet.
use super::*;
use crate::{
    interface::{
        inventory::{energy_texture, fit},
        pvp::{draw, label, panel_node, row_button_text},
    },
    inventory::{FULL_ENERGY, SMALL_ENERGY},
    raid_crate,
};

pub(super) const HEIGHT: f64 = 70.;

pub(super) fn progress(state: &State) -> Option<u8> {
    let battle = &state.mission.as_ref()?.battle;
    if battle.mission != crate::online::RAID || battle.result.as_deref() != Some("win") {
        return None;
    }
    // A one- or two-star victory shows the unchanged count and the requirement.
    raid_crate::result_progress(state).or_else(|| {
        (battle.pvp_score()?.stars < 3).then(|| raid_crate::progress(state, state.last_action_time))
    })
}

pub(super) fn draw_strip(
    v: &mut View,
    scene: &Scene,
    state: &State,
    [x, y]: [f64; 2],
    s: f64,
    count: u8,
    seconds: f64,
    opened: bool,
) {
    let stars = state
        .mission
        .as_ref()
        .and_then(|m| m.battle.pvp_score())
        .map_or(0, |p| p.stars);
    if cfg!(ok_hud_preview) {
        for i in 0..3 {
            let size = if i == 1 { 15. } else { 13. };
            let mut star = panel_node(
                "crate_star",
                [
                    x + 166. + 16. * f64::from(i) - size / 2.,
                    y + 86. - size / 2.,
                    size,
                    size,
                ],
                "image",
            );
            star.texture = if i < stars {
                "ok:place:victory-star"
            } else {
                "ok:place:empty-star"
            }
            .into();
            draw(v, star, s, None);
        }
    }
    let (x, y) = (x + 22., y + 271.);
    let at = |dx, dy, w, h| [x + dx, y + dy, w, h];
    let tr = |ru: &str, en: &str, zh: &str| {
        match state.language_id() {
            1 => ru,
            2 => zh,
            _ => en,
        }
        .to_owned()
    };
    let prize = raid_crate::reward(state);
    let shown = prize.filter(|_| opened);
    if cfg!(ok_hud_preview) {
        interface::officer::panel(v, at(0., 0., 318., 63.), s);
    } else {
        draw(
            v,
            interface::pvp::solid("crate_bar", at(0., 0., 318., 63.), 0x50442f),
            s,
            None,
        );
    }
    if cfg!(new_year_art) && prize.is_some() {
        let mut rays = panel_node("crate_rays", at(0., -5., 73., 73.), "image");
        rays.texture = "ok:gift:rays".into();
        rays.rotation = seconds.rem_euclid(18.) * 20.;
        draw(v, rays, s, None);
    }
    let mut icon = panel_node("crate_icon", at(11., 8., 50., 47.), "image");
    let mut title = tr("Ящик снабжения", "Supply crate", "补给箱");
    let subtitle = if let Some(reward) = shown {
        let (name, texture) = match reward.item_id {
            0 => (
                tr("Банкноты", "Banknotes", "钞票"),
                scene
                    .interface
                    .as_ref()
                    .and_then(|c| {
                        c.symbols["battle_result"]
                            .nodes
                            .iter()
                            .find(|n| n.id == "realMoney_icon")
                    })
                    .map(|n| &n.texture),
            ),
            FULL_ENERGY => (
                tr("Большая банка", "Full energy can", "大能量罐"),
                energy_texture(scene, "energy_full"),
            ),
            SMALL_ENERGY => (
                tr("Малая банка", "Small energy can", "小能量罐"),
                energy_texture(scene, "energy_small"),
            ),
            id => (
                scene.item_name(id, "Material").into(),
                scene
                    .interface
                    .as_ref()
                    .and_then(|c| c.item_icons.get(&id)?.nodes.first())
                    .map(|n| &n.texture),
            ),
        };
        title = name;
        if let Some(t) = texture {
            icon.texture.clone_from(t);
            icon.rect = fit(scene, t, icon.rect);
        }
        let gold = crate::hud::grouped(reward.coins);
        tr(
            &format!("+{gold} монет"),
            &format!("+{gold} coins"),
            &format!("+{gold} 金币"),
        )
    } else if prize.is_some() {
        tr(
            "Три полные зачистки!",
            "Three perfect wins!",
            "三场三星胜利！",
        )
    } else if count == 3 {
        tr("Сегодня уже получен", "Claimed today", "今日已领取")
    } else if stars < 3 {
        tr("Нужны три звезды", "Three stars needed", "需要三星")
    } else {
        tr("Победы на три звезды", "Three-star wins", "三星胜利")
    };
    if icon.texture.is_empty() && cfg!(ok_hud_preview) {
        icon.texture = "ok:place:crate".into();
    }
    if !icon.texture.is_empty() {
        draw(v, icon, s, None);
    }
    let (title_rect, subtitle_rect, subtitle_size) = if let Some(reward) = shown {
        let width = if reward.count > 1 { 180. } else { 236. };
        let inset = if cfg!(ok_hud_preview) {
            let mut coin = panel_node("crate_coin", at(70., 32., 24., 21.), "image");
            coin.texture = "ok:place:gold".into();
            draw(v, coin, s, None);
            28.
        } else {
            0.
        };
        (
            at(70., 7., width, 21.),
            at(70. + inset, 31., width - inset, 26.),
            18.5,
        )
    } else {
        (at(70., 10., 142., 21.), at(70., 32., 142., 21.), 14.)
    };
    for (id, value, rect, size, color) in [
        ("crate_title", title, title_rect, 17., 0xffdc2f),
        (
            "crate_subtitle",
            subtitle,
            subtitle_rect,
            subtitle_size,
            0xfff4d6,
        ),
    ] {
        let node = label(id, value, rect, size, color, "left");
        draw(v, row_button_text(node, 1., 0x392508), s, None);
    }
    if let Some(reward) = shown {
        if reward.count == 1 {
            return;
        }
        let qty = label(
            "crate_count",
            format!("×{}", reward.count),
            at(250., 14., 56., 35.),
            24.,
            0xffdc2f,
            "center",
        );
        draw(v, row_button_text(qty, 1., 0x392508), s, None);
    } else {
        for i in 0..3 {
            let size = if i == 1 { 32. } else { 29. };
            let rect = at(
                230. + 31. * f64::from(i) - size / 2.,
                32. - size / 2.,
                size,
                size,
            );
            let mut mark = panel_node("crate_progress", rect, "image");
            if cfg!(ok_hud_preview) {
                mark.texture = "ok:place:honor".into();
            } else if let Some(t) = scene.interface.as_ref().and_then(|c| {
                c.symbols["battle_result"].nodes.iter().find(|n| {
                    n.kind == "image" && n.parents.iter().any(|a| a.starts_with("honor_win"))
                })
            }) {
                mark.texture.clone_from(&t.texture);
            } else {
                continue;
            }
            draw(v, mark, s, None);
            if i >= count
                && let Some(d) = v.draws.last_mut()
            {
                d.grayscale = true;
                d.opacity = 88;
            }
        }
    }
}
