//! Original league selector and horizontally paged rules. Server rows stay absent offline.
use crate::{
    Camera, Scene,
    interface::{self, Action, Hit, View},
    production::State,
};

pub const LEAGUES: [&str; 4] = ["wooden", "bronze", "silver", "gold"];

pub fn current(state: &State) -> usize {
    let name = state
        .systems
        .as_ref()
        .and_then(|s| s.preferences.get("league"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    LEAGUES.iter().position(|n| *n == name).unwrap_or(0)
}
pub fn button(v: &mut View, scene: &Scene, camera: &Camera) -> Option<()> {
    let root = scene.interface.as_ref()?.symbols.get("leagues_button")?;
    let (o, scale) = interface::sidebar_origin(camera, root.size, 2, false);
    v.add(root, o, scale, |_| true, |_| None, None);
    v.button(root, "leaderboard", o, scale, Action::PvpLeagues);
    Some(())
}
pub fn build(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    selected: usize,
    standings: Option<(&[crate::online::Standing], f64)>,
) -> Option<()> {
    let responsive = interface::wide_panel(
        scene.interface.as_ref()?.symbols.get("leagues")?,
        camera,
        &["close_btn", "help", "help_btn"],
    );
    let root = &responsive;
    let scale = crate::hud::scale(camera);
    let o = [
        (camera.width as f64 / scale - root.size[0]) / 2.,
        camera.height as f64 / scale - root.size[1],
    ];
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    v.add(
        root,
        o,
        scale,
        |n| {
            !LEAGUES.iter().any(|name| {
                n.id == format!("{name}_choosen") && LEAGUES.get(selected).copied() != Some(*name)
            })
        },
        |n| {
            let key = match n.id.as_str() {
                "No_word" => "#league_wooden",
                "bronze_word" => "#league_bronze",
                "Silver" => "#league_silver",
                "Gold_word" => "#league_gold",
                "league_no" => "#league_type_no",
                "league_bronze" | "league_silver" | "league_gold" => "#league_type",
                _ => "",
            };
            Some(if let Some(name) = n.id.strip_prefix("Honor_txt_") {
                let limit = threshold(state, name);
                if limit > 0 {
                    limit.to_string()
                } else {
                    "—".into()
                }
            } else {
                if key.is_empty() {
                    n.text.clone()
                } else {
                    interface::lang(scene, key, "").into()
                }
            })
        },
        None,
    );
    // Match the slightly tracked Russian uppercase titles in the supplied
    // same-size iPhone comparison; leave secondary league labels unchanged.
    for d in &mut v.draws {
        if ["No_word", "bronze_word", "Silver", "Gold_word"].contains(&d.node.id.as_str()) {
            d.node.letter_spacing = 0.3 * scale;
        }
    }
    for (i, name) in LEAGUES.iter().enumerate() {
        v.button(
            root,
            &format!("{name}_choosen_btn"),
            o,
            scale,
            Action::LeagueSelect(i),
        );
    }
    if let Some(standings) = standings {
        let top = o[1] + 84.;
        season_rewards(v, scene, camera, selected, top, state);
        leaderboard(v, scene, state, camera, selected, standings, top + 30.);
    }
    v.button(root, "close_btn", o, scale, Action::Close);
    v.button(root, "help_btn", o, scale, Action::LeaguesHelp);
    Some(())
}
fn threshold(state: &State, name: &str) -> i64 {
    crate::online::profile_limits(state)
        .iter()
        .find(|(league, _)| name == *league)
        .map_or(0, |(_, amount)| *amount)
}

fn top_rank(state: &State) -> usize {
    state
        .systems
        .as_ref()
        .and_then(|p| p.preferences.get("pvpTopPrizeRank")?.as_u64())
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n > 0 && n < usize::MAX)
        .unwrap_or(crate::online::TOP_PRIZE_RANK)
}

fn reward_schedule(state: &State) -> crate::online::SeasonSchedule {
    use serde::Deserialize;
    state
        .systems
        .as_ref()
        .and_then(|p| p.preferences.get("pvpRewardSchedule"))
        .and_then(|value| crate::online::SeasonSchedule::deserialize(value).ok())
        .unwrap_or_else(|| {
            let version = crate::online::league_rule_version(state);
            *crate::online::reward_schedule(version).unwrap_or(&crate::online::WEEKLY_V1)
        })
}

// Each tier offers at most one type of energy can.
pub(super) fn energy_reward(
    scene: &Scene,
    prize: crate::online::SeasonReward,
    ru: bool,
) -> Option<(&String, i64, String)> {
    let (key, count, label) = if prize.full_cans > 0 {
        (
            "energy_full",
            prize.full_cans,
            msg!(inventory.full_energy, if ru).to_owned(),
        )
    } else if prize.small_cans > 0 {
        (
            "energy_small",
            prize.small_cans,
            format!(
                "+{} {}",
                crate::inventory::SMALL_REFILL,
                msg!(inventory.energy, if ru)
            ),
        )
    } else {
        return None;
    };
    Some((super::inventory::energy_texture(scene, key)?, count, label))
}

fn season_rewards(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    league: usize,
    y: f64,
    state: &State,
) {
    use crate::interface_pvp::{draw, label};
    use crate::online::{SCOUT_ZOMBIE, SKALOV, ZOMBIE};
    let s = crate::hud::scale(camera);
    let width = camera.width as f64 / s;
    let x = (width - 362.) / 2.;
    let text = |ru_text, en| {
        if state.language_id() == 1 {
            ru_text
        } else {
            en
        }
    };
    draw(
        v,
        label(
            "league_rewards_caption",
            text(msg!(leagues.rewards, ru), msg!(leagues.rewards, en)).into(),
            [x, y + 4., 59., 18.],
            12.,
            0xe4d6ae,
            "left",
        ),
        s,
        None,
    );
    let banknote = scene.hud.as_ref().and_then(|hud| {
        hud.nodes.windows(2).find_map(|p| {
            (p[0].binding == "realMoney" && p[1].kind == "image").then_some(&p[1].texture)
        })
    });
    let top = top_rank(state);
    let next = top + 1;
    let schedule = reward_schedule(state);
    for (tier, group_x, caption) in [
        (
            0,
            x + 65.,
            format!(
                "{} 1–{top}",
                text(msg!(leagues.places, ru), msg!(leagues.places, en))
            ),
        ),
        (
            1,
            x + 227.,
            text(
                msg!(leagues.place_onward, ru),
                msg!(leagues.place_onward, en),
            )
            .replace('#', &next.to_string()),
        ),
    ] {
        draw(
            v,
            label(
                "league_reward_tier",
                caption,
                [group_x, y, 117., 13.],
                11.,
                0xe4d6ae,
                "left",
            ),
            s,
            None,
        );
        let prize = state.resolve_league_prize(schedule[league][tier]);
        if prize == crate::online::SeasonReward::default() {
            draw(
                v,
                label(
                    "league_prize_empty",
                    text(msg!(leagues.no_reward, ru), msg!(leagues.no_reward, en)).into(),
                    [group_x, y + 12., 117., 14.],
                    11.,
                    0xd1c8a8,
                    "left",
                ),
                s,
                None,
            );
            continue;
        }
        let mut icon = |id: &str, texture: &str, rect| {
            let mut node = label(id, String::new(), rect, 1., 0xffffff, "center");
            node.kind = "image".into();
            node.texture = texture.into();
            draw(v, node, s, None);
        };
        if let Some(banknote) = banknote {
            icon(
                "league_prize_cash_icon",
                banknote,
                [group_x, y + 13., 17., 13.],
            );
        }
        if let Some(c) = &scene.interface {
            let mut offset = 43.;
            for (id, enabled) in [
                (ZOMBIE, prize.zombie),
                (SCOUT_ZOMBIE, prize.scout),
                (SKALOV, prize.skalov),
                (crate::balance::MERCENARY_TROOPER, prize.mercenary),
            ] {
                if enabled && let Some(texture) = c.unit_thumbs.get(&id) {
                    icon(
                        "league_prize_unit",
                        texture,
                        [group_x + offset, y + 9., 19., 21.],
                    );
                    offset += 22.;
                }
            }
            if let Some((texture, n, _)) = energy_reward(scene, prize, state.language_id() == 1) {
                let x = group_x + offset + 2.;
                icon(
                    "league_energy_icon",
                    texture,
                    super::inventory::fit(scene, texture, [x, y + 10., 18., 19.]),
                );
                draw(
                    v,
                    label(
                        "league_energy_count",
                        format!("×{n}"),
                        [x + 18., y + 12., 24., 15.],
                        12.,
                        0xffe489,
                        "left",
                    ),
                    s,
                    None,
                );
            }
        }
        draw(
            v,
            label(
                "league_prize_cash",
                prize.banknotes.to_string(),
                [group_x + 19., y + 12., 26., 14.],
                13.,
                0xffe489,
                "left",
            ),
            s,
            None,
        );
    }
}

fn leaderboard(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    selected: usize,
    (rows, scroll): (&[crate::online::Standing], f64),
    top: f64,
) {
    use crate::interface_pvp::{
        art, draw, label, row_button_text, row_name, row_player_badges, solid,
    };
    let scale = crate::hud::scale(camera);
    let width = camera.width as f64 / scale;
    let w = (width - 16.).clamp(1., 463.);
    let left = (width - w) / 2.;
    let unit = w / 463.;
    let row_step = 49. * unit;
    let clip = [
        left,
        top,
        w,
        (camera.height as f64 / scale - top - 6.).max(1.),
    ];
    let ru = state.language_id() == 1;
    let players = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.league == selected);
    v.scroll_max = (players.clone().count() as f64 * row_step - clip[3]).max(0.) * scale;
    if players.clone().next().is_none() {
        draw(
            v,
            label(
                "league_empty",
                msg!(leagues.no_players_in_this_league_yet, if ru).into(),
                [left, top + 12., w, 22.],
                16.,
                0xf6ecca,
                "center",
            ),
            scale,
            Some(clip),
        );
        return;
    }
    for (i, (index, row)) in players.enumerate() {
        let y = top + row_step * i as f64 - scroll / scale;
        if y + row_step <= top || y >= top + clip[3] {
            continue;
        }
        let rect = |x: f64, dy: f64, width: f64, height: f64| {
            [left + x * unit, y + dy * unit, width * unit, height * unit]
        };
        let skin = |name, rect| art(scene, "pvp_leaderboard", name, rect);
        let backing = if row.own {
            "row_my_child0"
        } else {
            "row_other_child0"
        };
        draw(
            v,
            skin(backing, rect(0., 0., 463., 44.))
                .unwrap_or_else(|| solid("league_player_row", rect(0., 0., 463., 44.), 0x49442e)),
            scale,
            Some(clip),
        );
        row_player_badges(
            v,
            scene,
            rect(47.5, 2., 40., 40.),
            row.level,
            selected,
            scale,
            clip,
        );
        let mut paint = |node| draw(v, node, scale, Some(clip));
        if let Some(node) = skin("row_other_child4", rect(291.675, 14., 27., 17.)) {
            paint(node);
        }
        for (id, value, rect, size, color, align) in [
            (
                "league_rank",
                row.rank.to_string(),
                rect(0., 17., 45., 13.),
                10.,
                0xe4d6ae,
                "center",
            ),
            (
                "league_player",
                row.name.clone(),
                rect(98., 10., 193., 20.5),
                14.,
                0xffffff,
                "left",
            ),
            (
                "league_honor",
                row.honor.to_string(),
                rect(320., 14.525, 54., 14.5),
                11.,
                0xffcf49,
                "left",
            ),
        ] {
            let node = label(id, value, rect, size * unit, color, align);
            paint(if id == "league_player" {
                row_name(node, unit)
            } else {
                node
            });
        }
        if !row.own && !row.base_code.is_empty() {
            let button = rect(374.5, 7., 81., 33.);
            paint(
                skin("row_other_child5_visit_btn", button)
                    .unwrap_or_else(|| solid("visit_button", button, 0x637823)),
            );
            paint(row_button_text(
                label(
                    "visit_label",
                    (msg!(friends.visit, if ru)).into(),
                    rect(375., 13., 80., 18.),
                    14. * unit,
                    0xffffff,
                    "center",
                ),
                unit,
                0x374600,
            ));
            let visible_top = button[1].max(top);
            let bottom = (button[1] + button[3]).min(top + clip[3]);
            if visible_top < bottom {
                v.hits.push(Hit {
                    action: Action::VisitBase(index),
                    rect: [button[0], visible_top, button[2], bottom - visible_top]
                        .map(|x| x * scale),
                });
            }
        }
    }
}

pub fn visit_overlay(
    scene: &Scene,
    camera: &Camera,
    name: &str,
    level: u32,
    russian: bool,
) -> View {
    use crate::interface_pvp::{draw, label, solid};
    let mut view = View::default();
    let scale = crate::hud::scale(camera);
    let width = camera.width as f64 / scale;
    let height = camera.height as f64 / scale;
    crate::interface_pvp::opponent_portrait(&mut view, scene, camera, name, level);
    let rect = [width - 44., height - 40., 36., 32.];
    let close = scene
        .interface
        .as_ref()
        .and_then(|c| c.symbols.get("leagues"))
        .and_then(|s| {
            s.nodes
                .iter()
                .find(|n| n.kind == "image" && n.parents.iter().any(|p| p == "close_btn"))
        });
    if let Some(close) = close {
        let mut node = close.clone();
        node.rect = rect;
        draw(&mut view, node, scale, None);
    } else {
        draw(&mut view, solid("visit_close", rect, 0x393521), scale, None);
        draw(
            &mut view,
            label(
                "visit_close_label",
                msg!(render.back, if russian).into(),
                rect,
                11.,
                0xffffff,
                "center",
            ),
            scale,
            None,
        );
    }
    view.hits.push(Hit {
        action: Action::Close,
        rect: rect.map(|x| x * scale),
    });
    view
}

pub fn clip(scene: &Scene, camera: &Camera) -> Option<[f64; 4]> {
    let responsive = help_panel(scene, camera)?;
    let root = &responsive;
    let s = crate::hud::scale(camera);
    let r = root.frames.get("picture_frame")?;
    Some([
        ((camera.width as f64 / s - root.size[0]) / 2. + r[0]) * s,
        (camera.height as f64 / s - root.size[1] + r[1]) * s,
        r[2] * s,
        r[3] * s,
    ])
}
fn help_panel(scene: &Scene, camera: &Camera) -> Option<interface::Symbol> {
    let source = scene.interface.as_ref()?.symbols.get("leagues_help")?;
    let mut panel = interface::wide_panel(source, camera, &["close_btn"]);
    let extra = panel.size[0] - source.size[0];
    // Only the outer shade spans the window. The authored picture backing and
    // pages stay centred at their original size, alongside their clipping frame.
    for (node, original) in panel.nodes.iter_mut().zip(&source.nodes) {
        if original.kind == "image"
            && original.parents.is_empty()
            && original.rect[2] >= 450.
            && original.rect[2] < source.size[0] - 1.
        {
            node.rect = original.rect;
            node.rect[0] += extra / 2.;
        }
    }
    Some(panel)
}
pub fn page_width(scene: &Scene, camera: &Camera) -> Option<f64> {
    Some(
        scene
            .interface
            .as_ref()?
            .symbols
            .get("leagues_help")?
            .frames
            .get("picture_frame")?[2]
            * crate::hud::scale(camera),
    )
}
pub fn page(scene: &Scene, camera: &Camera, scroll: f64) -> usize {
    page_width(scene, camera).map_or(0, |w| (scroll / w).round().clamp(0., 4.) as usize)
}
pub fn help(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    scroll: f64,
) -> Option<()> {
    let c = scene.interface.as_ref()?;
    let responsive = help_panel(scene, camera)?;
    let root = &responsive;
    let scale = crate::hud::scale(camera);
    let o = [
        (camera.width as f64 / scale - root.size[0]) / 2.,
        camera.height as f64 / scale - root.size[1],
    ];
    let frame = root.frames.get("picture_frame")?;
    let clip = [
        (o[0] + frame[0]) * scale,
        (o[1] + frame[1]) * scale,
        frame[2] * scale,
        frame[3] * scale,
    ];
    let selected = page(scene, camera, scroll);
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    v.scroll_max = frame[2] * 4. * scale;
    v.add(
        root,
        o,
        scale,
        |n| {
            n.id.strip_prefix("choose")
                .and_then(|s| s.parse::<usize>().ok())
                .is_none_or(|i| i == selected + 1)
        },
        |n| {
            Some(if n.id == "Header" {
                interface::lang(scene, "#leaguerules_title", "").into()
            } else {
                String::new()
            })
        },
        None,
    );
    for i in 0..5 {
        // A swipe needs only the page(s) intersecting this frame. Don't clone
        // and serialize all five sheets on every pointer motion and frame.
        let left = i as f64 * frame[2] * scale - scroll;
        if left >= clip[2] || left + frame[2] * scale <= 0. {
            continue;
        }
        let row = c.symbols.get(&format!("leagues_help_img{}", i + 1))?;
        let pos = [
            o[0] + frame[0] + i as f64 * frame[2] + (frame[2] - row.size[0]) / 2. - scroll / scale,
            o[1] + frame[1] + (frame[3] - row.size[1]) / 2.,
        ];
        v.add(
            row,
            pos,
            scale,
            |_| true,
            |n| {
                let ru = state.language_id() == 1;
                Some(if let Some(name) = n.id.strip_suffix("_honor") {
                    threshold(state, name).to_string()
                } else if let Some(name) = n.id.strip_prefix("cash_") {
                    let league = LEAGUES.iter().position(|n| *n == name).unwrap_or(0);
                    state
                        .resolve_league_prize(reward_schedule(state)[league][0])
                        .banknotes
                        .to_string()
                } else if n.id == "text4" {
                    let days = crate::online::SEASON_SECONDS / 86400;
                    if ru {
                        format!(
                            msg!(leagues.each_season_lasts_days_days_the_server, ru),
                            days = days
                        )
                    } else {
                        format!(
                            msg!(leagues.each_season_lasts_days_days_the_server, en),
                            days = days
                        )
                    }
                } else if n.id == "text5" {
                    let top = top_rank(state);
                    let next = top + 1;
                    if ru {
                        format!(msg!(leagues.prize_tiers, ru), top = top, next = next)
                    } else {
                        format!(msg!(leagues.prize_tiers, en), top = top, next = next)
                    }
                } else if n.id == format!("text{}", i + 1) {
                    interface::lang(scene, &format!("#leaguerules_page_{}", i + 1), "").into()
                } else {
                    n.text.clone()
                })
            },
            Some(clip),
        );
    }
    v.button(root, "close_btn", o, scale, Action::Close);
    Some(())
}
