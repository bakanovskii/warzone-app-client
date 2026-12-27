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
    ([x, y], s): ([f64; 2], f64),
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
    let mut title = tr(
        msg!(supply.supply_crate, ru),
        msg!(supply.supply_crate, en),
        msg!(supply.supply_crate, zh),
    );
    let subtitle = if let Some(reward) = shown {
        let (name, texture) = match reward.item_id {
            0 => (
                tr(
                    msg!(bank.banknotes, ru),
                    msg!(bank.banknotes, en),
                    msg!(bank.banknotes, zh),
                ),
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
                tr(
                    msg!(supply.full_energy_can, ru),
                    msg!(supply.full_energy_can, en),
                    msg!(supply.full_energy_can, zh),
                ),
                energy_texture(scene, "energy_full"),
            ),
            SMALL_ENERGY => (
                tr(
                    msg!(supply.small_energy_can, ru),
                    msg!(supply.small_energy_can, en),
                    msg!(supply.small_energy_can, zh),
                ),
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
            &format!(msg!(supply.gold_coins, ru), gold = gold),
            &format!(msg!(supply.gold_coins, en), gold = gold),
            &format!(msg!(supply.gold_coins, zh), gold = gold),
        )
    } else if prize.is_some() && raid_crate::REQUIRED_WINS != 3 {
        tr(
            msg!(supply.crate_earned, ru),
            msg!(supply.crate_earned, en),
            msg!(supply.crate_earned, zh),
        )
    } else if prize.is_some() {
        tr(
            msg!(supply.three_perfect_wins, ru),
            msg!(supply.three_perfect_wins, en),
            msg!(supply.three_perfect_wins, zh),
        )
    } else if count == raid_crate::REQUIRED_WINS {
        tr(
            msg!(supply.claimed_today, ru),
            msg!(supply.claimed_today, en),
            msg!(supply.claimed_today, zh),
        )
    } else if stars < 3 {
        tr(
            msg!(supply.three_stars_needed, ru),
            msg!(supply.three_stars_needed, en),
            msg!(supply.three_stars_needed, zh),
        )
    } else {
        tr(
            msg!(supply.three_star_wins, ru),
            msg!(supply.three_star_wins, en),
            msg!(supply.three_star_wins, zh),
        )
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
        let wins = raid_crate::REQUIRED_WINS;
        let spacing = 93. / f64::from(wins.max(3));
        for i in 0..wins {
            let size = if wins == 3 && i == 1 {
                32.
            } else {
                spacing - 2.
            };
            let rect = at(
                261. + spacing * (f64::from(i) - f64::from(wins - 1) / 2.) - size / 2.,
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
