//! LevelupDialog.updateGUI: presentation of awards already committed by Levels.
use crate::{
    Camera, Scene,
    interface::{self, Action, Draw, Symbol, View},
    production::State,
};

pub fn build(v: &mut View, scene: &Scene, camera: &Camera, level: i64, scroll: f64) -> Option<()> {
    build_animated(v, scene, camera, level, scroll, 0.)
}
pub fn build_animated(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    level: i64,
    scroll: f64,
    seconds: f64,
) -> Option<()> {
    let c = scene.interface.as_ref()?;
    let levels = &scene.progression.as_ref()?.levels;
    let current = levels.iter().find(|l| l.id == level)?;
    // Levels.getNewElementsOnLevel includes only bShopUse items with nNeedLevel.
    let mut items: Vec<_> = scene
        .shop
        .as_ref()?
        .items
        .values()
        .filter(|i| i.min_level == level)
        .collect();
    items.sort_by_key(|i| (i.order, i.id));
    let root = c.symbols.get(if items.is_empty() {
        "levelup_short"
    } else {
        "levelup_full"
    })?;
    let (o, s) = prepare(v, root, camera)?;
    let cash = current
        .awards
        .iter()
        .filter(|a| a.kind == "realMoney")
        .filter_map(|a| a.count.parse::<i64>().ok())
        .sum::<i64>();
    let energy = current.max_energy
        - levels
            .iter()
            .filter(|l| l.id < level)
            .max_by_key(|l| l.id)
            .map_or(0, |l| l.max_energy);
    v.add(
        root,
        o,
        s,
        |_| true,
        |n| {
            Some(match n.id.as_str() {
                "level_txt" => level.to_string(),
                "level_up_txt" => {
                    interface::lang(scene, "#LEVEL_UP_HEADER", msg!(levelup.level_reached, ru))
                        .replace("[1]", &level.to_string())
                }
                "reward_txt" => interface::lang(
                    scene,
                    "#LEVEL_UP_BONUS_HEADER",
                    msg!(levelup.your_reward, ru),
                )
                .into(),
                "available_txt" => interface::lang(
                    scene,
                    "#LEVEL_UP_NEW_GOODIES_HEADER",
                    msg!(levelup.unlocked, ru),
                )
                .into(),
                "energy_max_txt" => format!("{energy} MAX"),
                "count_txt" => cash.to_string(),
                _ => String::new(),
            })
        },
        None,
    );
    // initWithLevel raises the content25pt and adds a white UIScrollView
    // inside its authored gray scroll placeholder.
    for d in &mut v.draws {
        if d.node.id == "scroll" {
            d.node.kind = "solid".into();
            d.node.texture.clear();
            d.node.text.clear();
            d.node.color = 0xffffff;
        }
        // CABasicAnimation transform.rotation.z,2pi over15s, linear/repeating.
        if d.node.id == "glow" {
            d.node.rotation = seconds.rem_euclid(15.) * 24.;
        }
    }
    if !items.is_empty() {
        let template = c.symbols.get("levelup_item")?;
        let area = root.frames.get("scroll")?;
        let clip = [
            (o[0] + area[0]) * s,
            (o[1] + area[1]) * s,
            area[2] * s,
            area[3] * s,
        ];
        v.scroll_max = (items.len() as f64 * template.size[0] - area[2]).max(0.) * s;
        let offset = scroll / s;
        let start = if items.len() == 1 {
            (area[2] - template.size[0]) / 2.
        } else {
            0.
        };
        for (index, item) in items.iter().enumerate() {
            let p = [
                o[0] + area[0] + start + index as f64 * template.size[0] - offset,
                o[1] + area[1] + (area[3] - template.size[1]) / 2.,
            ];
            v.add(
                template,
                p,
                s,
                |_| true,
                |n| {
                    Some(if n.id == "nameItem_txt" {
                        item.name.clone()
                    } else {
                        String::new()
                    })
                },
                Some(clip),
            );
            if let Some(info) = scene.textures.get(&item.thumbnail) {
                let frame = template.frames.get("thumbImage")?;
                let mut n = root.nodes.first()?.clone();
                // UIImage natural point size is half its @2x PNG dimensions.
                let w = info.width as f64 / 2.;
                let h = info.height as f64 / 2.;
                n.id = format!("levelup_thumb_{}", item.id);
                n.kind = "image".into();
                n.texture = item.thumbnail.clone();
                n.text.clear();
                n.parents.clear();
                n.rect = [
                    (p[0] + frame[0] + (frame[2] - w) / 2.) * s,
                    (p[1] + frame[1] + (frame[3] - h) / 2.) * s,
                    w * s,
                    h * s,
                ];
                v.draws.push(Draw {
                    node: n,
                    clip: Some(clip),
                    progress: 1.,
                    opacity: 255,
                    grayscale: false,
                });
            }
        }
    }
    buttons(v, root, o, s);
    Some(())
}

fn prepare(v: &mut View, root: &Symbol, camera: &Camera) -> Option<([f64; 2], f64)> {
    let s = crate::hud::scale(camera);
    let o = [
        (camera.width as f64 / s - root.size[0]) / 2.,
        (camera.height as f64 / s - root.size[1]) / 2. - 25.,
    ];
    v.draws.clear();
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    v.popup_shade(root.nodes.first()?, camera);
    v.scroll_max = 0.;
    Some((o, s))
}

fn buttons(v: &mut View, root: &Symbol, origin: [f64; 2], scale: f64) {
    v.button(root, "ok_btn", origin, scale, Action::Close);
    v.button(root, "close_btn", origin, scale, Action::Close);
}

#[cfg(new_year_art)]
mod gift;
#[cfg(new_year_art)]
pub use gift::png as gift_png;

pub fn build_league_award(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    notice: &crate::online::LeagueNotice,
    language: u32,
    failed: bool,
    seconds: f64,
) -> Option<()> {
    #[cfg(new_year_art)]
    if notice.new_year {
        return gift::show(
            v,
            scene,
            camera,
            notice.reward.banknotes,
            language == 1,
            failed,
            seconds,
        );
    }
    if notice.land_compensation.is_none()
        && season_award(v, scene, camera, notice, language == 1, failed, seconds).is_some()
    {
        return Some(());
    }
    let c = scene.interface.as_ref()?;
    let root = c.symbols.get("levelup_short")?;
    let (o, s) = prepare(v, root, camera)?;
    let russian = language == 1;
    let local = |ru, en| if russian { ru } else { en };
    let league = [
        ("", ""),
        (
            msg!(levelup.bronze_league, ru),
            msg!(levelup.bronze_league, en),
        ),
        (
            msg!(levelup.silver_league, ru),
            msg!(levelup.silver_league, en),
        ),
        (msg!(levelup.gold_league, ru), msg!(levelup.gold_league, en)),
    ]
    .get(notice.league)
    .copied()
    .unwrap_or_default();
    let land = notice.land_compensation;
    let headline = if land.is_some() {
        local(
            msg!(levelup.territory_compensation, ru),
            msg!(levelup.territory_compensation, en),
        )
    } else if notice.rank > 0 {
        local(
            msg!(levelup.season_reward, ru),
            msg!(levelup.season_reward, en),
        )
    } else {
        local(
            msg!(levelup.reward_title, ru),
            msg!(levelup.reward_title, en),
        )
    };
    let caption = if failed {
        local(
            msg!(levelup.could_not_confirm_press_ok_to_retry, ru),
            msg!(levelup.could_not_confirm_press_ok_to_retry, en),
        )
        .into()
    } else if let Some(land) = land {
        format!(
            "{} · {}",
            local(
                msg!(levelup.eligible_plots, ru),
                msg!(levelup.eligible_plots, en)
            ),
            land.plots
        )
    } else if notice.rank > 0 {
        if russian {
            format!(msg!(levelup.league_rank, ru), league.0, notice.rank)
        } else {
            format!(msg!(levelup.league_rank, en), league.1, notice.rank)
        }
    } else {
        local(msg!(levelup.received, ru), msg!(levelup.received, en)).into()
    };

    v.add(
        root,
        o,
        s,
        |n| {
            matches!(n.id.as_str(), "glow" | "level_up_txt" | "reward_txt")
                || n.parents.iter().any(|p| p == "ok_btn" || p == "close_btn")
                || (n.kind == "image" && n.rect[0] == 0.)
                || n.rect == [20., 118., 230., 81.]
                || (n.kind == "image" && n.rect[2..] == [59., 64.])
        },
        |n| {
            Some(match n.id.as_str() {
                "level_up_txt" => headline.into(),
                "reward_txt" => caption.clone(),
                _ => String::new(),
            })
        },
        None,
    );

    let coin = c
        .symbols
        .get("resource_production_slot1")
        .and_then(|slot| slot.nodes.iter().find(|n| n.id == "res_money0"));
    let trophy = ["", "bronze_goblet", "silver_goblet", "gold_goblet"]
        .get(notice.league)
        .and_then(|id| {
            c.symbols
                .get("leagues_help_img1")?
                .nodes
                .iter()
                .find(|n| n.id == *id)
        });
    let glow = root.nodes.iter().find(|n| n.id == "glow")?;
    let glow_center_x = o[0] + glow.rect[0] + glow.rect[2] / 2.;
    for draw in &mut v.draws {
        let n = &mut draw.node;
        if n.id == "glow" {
            n.rotation = seconds.rem_euclid(15.) * 24.;
        } else if land.is_some() && n.id == "level_up_txt" {
            n.font_size *= 0.8;
            n.line_height *= 0.8;
        } else if n.kind == "image"
            && n.rect[2] == 59. * s
            && n.rect[3] == 64. * s
            && let Some(badge) = if land.is_some() { coin } else { trophy }
        {
            n.texture.clone_from(&badge.texture);
            let width = 48.;
            let height = if land.is_some() {
                width * badge.rect[3] / badge.rect[2]
            } else {
                58.
            };
            n.rect = [
                (glow_center_x - width / 2.) * s,
                (o[1] + 63. - height / 2.) * s,
                width * s,
                height * s,
            ];
        }
    }
    let banknotes = root
        .nodes
        .iter()
        .find(|n| n.kind == "image" && n.rect[2..] == [43., 31.]);
    let short = c.symbols.get("battle_result_enemyItems");
    let unit = |id, name| {
        let mut node = short?.nodes.iter().find(|n| n.id == name)?.clone();
        if let Some(texture) = c.unit_thumbs.get(&id) {
            node.texture.clone_from(texture);
            node.source = None;
        }
        Some(node)
    };
    let reward = notice.reward;
    let can = super::leagues::energy_reward(scene, reward, russian);
    let energy = can
        .as_ref()
        .map(|(texture, n, label)| (*texture, *n, label.as_str()));
    let entries = [
        (
            land.is_some(),
            coin.cloned(),
            land.map(|grant| format!("+{}", grant.coins()))
                .unwrap_or_default(),
            local(msg!(levelup.coins, ru), msg!(levelup.coins, en)),
        ),
        (
            reward.banknotes > 0,
            banknotes.cloned(),
            if reward.banknotes > 0 {
                format!("+{}", reward.banknotes)
            } else {
                String::new()
            },
            local(msg!(bank.banknotes, ru), msg!(bank.banknotes, en)),
        ),
        (
            reward.zombie,
            unit(crate::online::ZOMBIE, "zombie_01"),
            "×1".into(),
            local(msg!(zombies.zombie, ru), msg!(zombies.zombie, en)),
        ),
        (
            reward.scout,
            unit(crate::online::SCOUT_ZOMBIE, "zombie_02"),
            "×1".into(),
            local(msg!(levelup.fast_zombie, ru), msg!(levelup.fast_zombie, en)),
        ),
        (
            reward.skalov,
            unit(crate::online::SKALOV, "zombie_02"),
            "×1".into(),
            local(msg!(zombies.skalov, ru), msg!(zombies.skalov, en)),
        ),
        (
            reward.mercenary,
            unit(crate::balance::MERCENARY_TROOPER, "unit2"),
            "×1".into(),
            local(msg!(levelup.mercenary, ru), msg!(levelup.mercenary, en)),
        ),
        (
            energy.is_some(),
            energy.and_then(|(texture, _, _)| {
                crate::interface_pvp::texture_node(
                    scene,
                    "league_energy",
                    texture.clone(),
                    super::inventory::fit(scene, texture, [0., 0., 32., 35.]),
                )
            }),
            energy.map_or_else(String::new, |(_, n, _)| format!("×{n}")),
            energy.map_or("", |(_, _, name)| name),
        ),
    ];
    let count = entries.iter().filter(|(show, ..)| *show).count();
    let stride = (240. / count.max(1) as f64).min(70.);
    let row = o[0] + 135. - stride * count as f64 / 2.;
    let style = root.nodes.iter().find(|n| n.id == "reward_txt")?;
    for (i, (_, icon, quantity, title)) in
        entries.into_iter().filter(|(show, ..)| *show).enumerate()
    {
        let x = row + i as f64 * stride;
        if let Some(mut n) = icon {
            let w = n.rect[2];
            let h = n.rect[3];
            n.rect = [
                (x + (stride - w) / 2.) * s,
                (o[1] + 141. + (37. - h) / 2.) * s,
                w * s,
                h * s,
            ];
            n.id = "league_reward_icon".into();
            n.parents.clear();
            v.draws.push(Draw {
                node: n,
                clip: None,
                progress: 1.,
                opacity: 255,
                grayscale: false,
            });
        }
        for (text, y, font) in [(quantity, 176., 12.), (title.into(), 188., 10.)] {
            let mut n = style.clone();
            n.id = "league_reward_label".into();
            n.rect = [x * s, (o[1] + y) * s, stride * s, 15. * s];
            n.text = text;
            n.font_size = font * s;
            n.line_height = font * s;
            v.draws.push(Draw {
                node: n,
                clip: None,
                progress: 1.,
                opacity: 255,
                grayscale: false,
            });
        }
    }
    buttons(v, root, o, s);
    Some(())
}

struct SeasonAwardTheme {
    trophy: &'static str,
    russian: &'static str,
    english: &'static str,
    color: u32,
    outline: u32,
}
impl SeasonAwardTheme {
    fn for_league(league: usize) -> Option<Self> {
        let (trophy, russian, english, color, outline) = match league {
            1 => (
                "bronze_goblet",
                msg!(levelup.bronze_destination, ru),
                msg!(levelup.bronze_destination, en),
                0xffa76e,
                0x422300,
            ),
            2 => (
                "silver_goblet",
                msg!(levelup.silver_destination, ru),
                msg!(levelup.silver_destination, en),
                0xcce8f5,
                0x202526,
            ),
            3 => (
                "gold_goblet",
                msg!(levelup.gold_destination, ru),
                msg!(levelup.gold_destination, en),
                0xffda63,
                0x422300,
            ),
            _ => return None,
        };
        Some(Self {
            trophy,
            russian,
            english,
            color,
            outline,
        })
    }
}

fn season_award(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    notice: &crate::online::LeagueNotice,
    russian: bool,
    failed: bool,
    seconds: f64,
) -> Option<()> {
    use crate::interface_pvp::{art, draw, label, row_button_text, row_text_effect, texture_node};
    let theme = SeasonAwardTheme::for_league(notice.league)?;
    let s = crate::hud::scale(camera)
        .min(f64::from(camera.width) / 400.)
        .min(f64::from(camera.height) / 320.);
    let w = f64::from(camera.width) / s;
    let h = f64::from(camera.height) / s;
    let center = w / 2.;
    let y = h - 320.;
    let at = |dx, dy, width, height| [center + dx, y + dy, width, height];
    let text = |ru, en| if russian { ru } else { en };
    let asset = |suffix, rect| art(scene, "pvp_reward", suffix, rect);
    let panel_top = (y * s).round();
    let mut backdrop = asset(
        "child0",
        [
            0.,
            panel_top,
            f64::from(camera.width),
            f64::from(camera.height) - panel_top,
        ],
    )?;
    // The left edge contains the original gradient without the baked-in rays
    // and inner panel. Leave one dark texel before the transparent edge so
    // linear filtering does not brighten the last row of the screen.
    backdrop.source = Some([8, 0, 1, scene.textures[&backdrop.texture].height - 2]);

    let angle = seconds.rem_euclid(24.) * 15.;
    let (sin, cos) = angle.to_radians().sin_cos();
    let glow_scale = 408. / 459.;
    // The original Clip pivot sits at the light source, above the image center.
    let dx = (221.5 - 459. / 2.) * glow_scale;
    let dy = (108.5 - 251. / 2.) * glow_scale;
    let glow_height = 251. * glow_scale;
    let mut glow = asset(
        "child1",
        at(
            -204. - (cos * dx - sin * dy),
            111. - glow_height / 2. - (sin * dx + cos * dy),
            408.,
            glow_height,
        ),
    )?;
    glow.rotation = angle;
    let trophy = asset(theme.trophy, at(-30.5, 68., 61., 86.))?;
    let okay = at(-50., 284., 100., 33.);
    let okay_art = asset("child15_ok_btn", okay)?;
    v.draws.clear();
    v.hits.clear();
    v.blocks.clear();
    v.scroll_max = 0.;
    v.modal = true;
    draw(v, backdrop, 1., None);
    draw(v, glow, s, None);
    draw(v, trophy, s, None);

    let reward = notice.reward;
    let subheading = if failed {
        text(
            msg!(levelup.could_not_confirm_press_ok_to_retry, ru),
            msg!(levelup.could_not_confirm_press_ok_to_retry, en),
        )
        .into()
    } else {
        text(
            msg!(levelup.reward_title, ru),
            msg!(levelup.reward_title, en),
        )
        .into()
    };
    for (id, value, rect, size, color, outline) in [
        (
            "season_intro",
            text(
                msg!(levelup.season_result, ru),
                msg!(levelup.season_result, en),
            )
            .into(),
            at(-175., 148., 350., 17.),
            13.,
            0xffffff,
            theme.outline,
        ),
        (
            "season_league",
            text(theme.russian, theme.english).into(),
            at(-181., 163., 362., 42.),
            34.,
            theme.color,
            theme.outline,
        ),
        (
            "season_reward",
            subheading,
            at(-175., 209., 350., 18.),
            13.,
            0xffffff,
            0x272421,
        ),
    ] {
        let mut node = label(id, value, rect, size, color, "center");
        node.glow = Some(row_text_effect(outline, 20., 0.8, 0.));
        node.shadow = Some(row_text_effect(outline, 1., 1., 1.));
        draw(v, node, s, None);
    }
    let thumbs = &scene.interface.as_ref()?.unit_thumbs;
    let can = super::leagues::energy_reward(scene, reward, russian);
    let energy = can
        .as_ref()
        .map(|(texture, n, label)| (*texture, *n, label.as_str()));
    let prizes: Vec<_> = [
        (
            reward.banknotes > 0,
            None,
            reward.banknotes.to_string(),
            text(
                msg!(confirmation.banknotes, ru),
                msg!(confirmation.banknotes, en),
            ),
        ),
        (
            reward.zombie,
            thumbs.get(&crate::online::ZOMBIE),
            "×1".into(),
            text(msg!(levelup.zombie, ru), msg!(levelup.zombie, en)),
        ),
        (
            reward.scout,
            thumbs.get(&crate::online::SCOUT_ZOMBIE),
            "×1".into(),
            text(msg!(levelup.fast_zombie, ru), msg!(levelup.fast_zombie, en)),
        ),
        (
            reward.skalov,
            thumbs.get(&crate::online::SKALOV),
            "×1".into(),
            text(msg!(zombies.skalov, ru), msg!(zombies.skalov, en)),
        ),
        (
            reward.mercenary,
            thumbs.get(&crate::balance::MERCENARY_TROOPER),
            "×1".into(),
            text(msg!(levelup.mercenaries, ru), msg!(levelup.mercenaries, en)),
        ),
        (
            energy.is_some(),
            energy.map(|(texture, _, _)| texture),
            energy.map_or_else(String::new, |(_, n, _)| format!("×{n}")),
            energy.map_or("", |(_, _, name)| name),
        ),
    ]
    .into_iter()
    .filter(|item| item.0)
    .collect();
    for (i, (_, texture, amount, name)) in prizes.iter().enumerate() {
        let stride = (384. / prizes.len() as f64).min(96.);
        let x = (i as f64 - (prizes.len() - 1) as f64 / 2.) * stride;
        if let Some(back) = asset("child11", at(x - 20., 228., 40., 40.)) {
            draw(v, back, s, None);
        }
        let icon = if let Some((texture, _, _)) = energy.filter(|_| i + 1 == prizes.len()) {
            texture_node(
                scene,
                "season_energy",
                texture.clone(),
                super::inventory::fit(scene, texture, at(x - 17., 228., 34., 38.)),
            )
        } else if let Some(texture) = texture {
            texture_node(
                scene,
                "season_unit",
                (*texture).clone(),
                at(x - 20., 224., 40., 40.),
            )
        } else if i == 0 && reward.banknotes > 0 {
            asset("child12", at(x - 23., 230., 46., 33.))
        } else {
            None
        };
        if let Some(icon) = icon {
            draw(v, icon, s, None);
        }
        let value = if prizes.len() == 1 {
            amount.clone()
        } else {
            format!("{amount} {name}")
        };
        let node = crate::interface_pvp::row_name(
            label(
                "season_reward_value",
                value,
                at(x - stride / 2., 266., stride, 15.),
                11.,
                0xffffff,
                "center",
            ),
            1.,
        );
        draw(v, node, s, None);
    }
    draw(v, okay_art, s, None);
    draw(
        v,
        row_button_text(
            label(
                "season_acknowledge",
                "OK".into(),
                at(-50., 292., 100., 18.),
                14.,
                0xffffff,
                "center",
            ),
            1.,
            0x374600,
        ),
        s,
        None,
    );
    v.hits.push(interface::Hit {
        action: Action::Close,
        rect: okay.map(|n| n * s),
    });
    Some(())
}

pub fn level(state: &State) -> i64 {
    state.resources.get("level").copied().unwrap_or(1)
}
