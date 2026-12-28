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

fn prize_texture(scene: &Scene, id: u32) -> Option<&str> {
    let ui = scene.interface.as_ref()?;
    match id {
        0 if cfg!(new_year_art) => Some("ok:gift:notes"),
        0 => ui
            .symbols
            .get("battle_result")?
            .nodes
            .iter()
            .find(|n| n.id == "realMoney_icon")
            .map(|n| n.texture.as_str()),
        FULL_ENERGY => energy_texture(scene, "energy_full").map(String::as_str),
        SMALL_ENERGY => energy_texture(scene, "energy_small").map(String::as_str),
        _ => Some(&ui.item_icons.get(&id)?.nodes.first()?.texture),
    }
}

// Long side and displacement of the visible ink from the sprite's midpoint.
// Keep even the furthest tip of a can inside the 34-point opening.
fn prize_rect(scene: &Scene, id: u32, texture: &str, cx: f64, cy: f64) -> [f64; 4] {
    let (size, dx, dy) = match id {
        0 if texture == "ok:gift:notes" => return [cx - 14.3, cy - 9., 28., 19.8],
        0 => (40., 0.55, -0.25),
        FULL_ENERGY => (28., 0.64, 1.03),
        SMALL_ENERGY => (31., 0.04, 0.02),
        4801..=4803 => (32., 0.47, 0.96),
        4804..=4806 => (30.5, 1.86, 0.52),
        _ => (30., 0., 0.),
    };
    fit(
        scene,
        texture,
        [cx - dx - size / 2., cy - dy - size / 2., size, size],
    )
}

fn draw_receipt(
    v: &mut View,
    scene: &Scene,
    ([x, y], s): ([f64; 2], f64),
    reward: raid_crate::Reward,
    texture: &str,
    title: &str,
) {
    let image = |v: &mut View, id: &str, texture: &str, rect| {
        let mut node = panel_node(id, rect, "image");
        node.texture = texture.into();
        draw(v, node, s, None);
    };
    image(
        v,
        "crate_icon",
        "ok:place:crate",
        [x + 13., y + 8., 46., 47.],
    );
    let mut name = label(
        "crate_title",
        title.replacen(' ', "\n", 1),
        [x + 68., y + 7., 105., 43.],
        19.,
        0xffdc2f,
        "center",
    );
    name.multiline = true;
    name.line_height = 19.;
    name.parents.push("source_center_lines".into());
    draw(v, row_button_text(name, 1., 0x302517), s, None);
    let cy = y + 27.5;
    let item = x + 211.;
    let gold = x + 270.;
    for (cx, id, amount) in [
        (item, "crate_count", format!("×{}", reward.count)),
        (gold, "crate_gold", crate::hud::grouped(reward.coins)),
    ] {
        image(
            v,
            "crate_medallion",
            "ok:place:medallion",
            [cx - 23., cy - 23., 46., 46.],
        );
        let text = label(
            id,
            amount,
            [cx - 28., y + 38.5, 56., 23.],
            17.5,
            0xffffff,
            "center",
        );
        draw(v, row_button_text(text, 1., 0x302517), s, None);
    }
    image(
        v,
        "crate_item",
        texture,
        prize_rect(scene, reward.item_id, texture, item, cy),
    );
    image(
        v,
        "crate_coin",
        "ok:place:gold",
        [gold - 14.8, cy - 13., 29.4, 26.3],
    );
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
    // Imported profiles can select Chinese even in a pack without a CJK font.
    let language = match state.language_id() {
        2 if scene
            .presentation
            .as_ref()
            .is_none_or(|p| !p.fonts.contains_key("cjk_fallback")) =>
        {
            0
        }
        id => id,
    };
    let tr = |ru: &str, en: &str, zh: &str| {
        match language {
            1 => ru,
            2 => zh,
            _ => en,
        }
        .to_owned()
    };
    let prize = raid_crate::reward(state);
    let shown = prize.filter(|_| opened);
    let texture = shown.and_then(|r| prize_texture(scene, r.item_id));
    if cfg!(ok_hud_preview) {
        interface::officer::panel(v, at(0., 0., 318., 63.), s);
        if texture.is_some() {
            // Keep the bevel of the scout nameplate, excluding its portrait slot.
            let mut sand = panel_node("crate_sand", at(2.5, 2.5, 313., 58.), "image");
            sand.texture = "ok:place:scout".into();
            sand.source = Some([214, 138, 594, 180]);
            draw(v, sand, s, None);
        }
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
    if cfg!(ok_hud_preview)
        && let (Some(reward), Some(texture)) = (shown, texture)
    {
        draw_receipt(v, scene, ([x, y], s), reward, texture, &title);
        return;
    }
    let subtitle = if let Some(reward) = shown {
        // The mobile-only art pack has no PC medallions. Preserve its text receipt.
        let name = match reward.item_id {
            0 => msg!(bank.banknotes; language),
            FULL_ENERGY => msg!(supply.full_energy_can; language),
            SMALL_ENERGY => msg!(supply.small_energy_can; language),
            id => scene.item_name(id, "Material"),
        };
        title = if reward.count > 1 {
            format!("{name} ×{}", reward.count)
        } else {
            name.to_owned()
        };
        if let Some(t) = texture {
            icon.texture = t.into();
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
    let (title_rect, subtitle_rect, subtitle_size) = if shown.is_some() {
        (at(70., 7., 236., 21.), at(70., 31., 236., 26.), 18.5)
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
    if shown.is_none() {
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
