//! Original offline PvP profile and NPC arena widgets. No fabricated opponents.
use crate::{
    Camera, Scene,
    interface::{self, Action, Draw, Hit, Node, View},
    production::State,
};

pub fn profile(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    now: i64,
) -> Option<()> {
    let responsive = interface::wide_panel(
        scene.interface.as_ref()?.symbols.get("pvp_profile")?,
        camera,
        &["close_btn"],
    );
    let root = &responsive;
    let scale = crate::hud::scale(camera);
    // PvpProfileDialog.init: phone frame is bottom aligned, +4 logical points.
    let o = [
        (camera.width as f64 / scale).min(568.) / 2. - 240.,
        camera.height as f64 / scale - root.size[1] + 4.,
    ];
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    let integer = |key: &str| state.systems.as_ref().map_or(0, |p| p.integer(key));
    let league = state
        .systems
        .as_ref()
        .and_then(|p| p.preferences.get("league"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("wooden");
    let honor = crate::online::league_honor(state);
    let limit = integer("honorLvL");
    let remaining = integer("remainingMatches");
    let deadline = integer("pvpSeasonEnd");
    let resume = state.mission_paused()
        && state
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.mission == crate::online::RAID);
    let lang = |key: &str| interface::lang(scene, key, "").replace("\\n", "\n");
    let start = v.draws.len();
    v.add(
        root,
        o,
        scale,
        |n| {
            let id = n.id.as_str();
            if n.parents.iter().any(|p| p == "attacksNumber") {
                return crate::online::unread_defences(state) > 0;
            }
            if id == "league_name_en" {
                return false;
            }
            if id.ends_with("_trophy") {
                let trophy = if league == "gold" { "golden" } else { league };
                return id == format!("{trophy}_trophy");
            }
            if resume && ["multiplayer_match", "play_money_text"].contains(&id) {
                return false;
            }
            if id == "in_gold_league" {
                return league == "gold" && remaining <= 0;
            }
            if id == "games_ramaining" {
                return remaining > 0;
            }
            if ["combat_points", "golden_league"].contains(&id) {
                return league != "gold" && remaining <= 0 && limit > 0;
            }
            true
        },
        |n| {
            Some(match n.id.as_str() {
                "multiplayer" => lang("#profile_title"),
                "name_text" => state
                    .systems
                    .as_ref()
                    .and_then(|p| p.preferences.get("playerName"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("Local player")
                    .into(),
                "attacks_txt" => badge_text(state),
                "attack_text" => lang("#profile_button_defence_history"),
                "top_text" => lang("#profile_button_leagues"),
                "Find_match" if resume => {
                    if state.language_id() == 1 {
                        "Продолжить".into()
                    } else {
                        "Continue".into()
                    }
                }
                "Find_match" => lang("#profile_button_find"),
                "multiplayer_match" => lang("#profile_match_cost"),
                "play_money_text" => {
                    crate::pvp::match_price(state.resources.get("level").copied().unwrap_or(0))
                        .unwrap_or(0)
                        .to_string()
                }
                "honor_number" => honor.to_string(),
                "attacks_won" => lang("#profile_attacks_won"),
                "attacks_lost" => lang("#profile_attacks_lost"),
                "defences_won" => lang("#profile_defenses_won"),
                "defences_lost" => lang("#profile_defenses_lost"),
                "attacks_won_score" => integer("pvpActiveWins").to_string(),
                "attacks_lost_score" => integer("pvpActiveLost").to_string(),
                "defences_won_score" => integer("pvpPassiveWins").to_string(),
                "defences_lost_score" => integer("pvpPassiveLosts").to_string(),
                "league_name_ru" => lang(&format!("#league_{league}")),
                "league_text" => lang(if league == "wooden" {
                    "#league_type_no"
                } else {
                    "#league_type"
                }),
                "combat_points" => crate::interface_resources::number_text(
                    &lang("#profile_need_honor"),
                    (limit - honor).max(0),
                ),
                "golden_league" => lang(&format!(
                    "#profile_need_for_{}_league",
                    match league {
                        "wooden" => "bronze",
                        "bronze" => "silver",
                        _ => "gold",
                    }
                )),
                "in_gold_league" => lang("#profile_you_are_in_best_league"),
                "games_ramaining" => crate::interface_resources::number_text(
                    &lang("#pvp_qualifiers_left"),
                    remaining,
                ),
                "time_to_end" => {
                    season_time(scene, state.language_id(), deadline.saturating_sub(now))
                }
                _ => String::new(),
            })
        },
        None,
    );
    // The backdrop leaves about a tenth of its extra width outside the card.
    let side_offset = (camera.width as f64 / scale - 568.).max(0.) * 0.4 * scale;
    for d in &mut v.draws[start..] {
        let id = d.node.id.as_str();
        // The flattened source leaves the portrait, frame and trophy backing unnamed.
        let portrait_art = id.is_empty()
            && d.node.parents.is_empty()
            && d.node.kind == "image"
            && [[29., 28.], [122., 137.], [90., 105.]]
                .iter()
                .any(|&[w, h]| d.node.rect[2..] == [w * scale, h * scale]);
        if matches!(
            id,
            "name_text"
                | "league_name_ru"
                | "league_text"
                | "bar_progress"
                | "honor_bar"
                | "honor_icon"
                | "honor_number"
                | "in_gold_league"
                | "combat_points"
                | "golden_league"
                | "games_ramaining"
        ) || id.ends_with("_trophy")
            || portrait_art
        {
            d.node.rect[0] -= side_offset;
        } else if id.starts_with("attacks_won")
            || id.starts_with("attacks_lost")
            || id.starts_with("defences_")
            || id == "time_to_end"
        {
            d.node.rect[0] += side_offset;
        }
        // Keep the left end pinned to the player card and the right end
        // a constant distance from the attacks column on wide viewports.
        match id {
            "honor_bar" | "bar_progress" => d.node.rect[2] += 2. * side_offset,
            "honor_number" | "in_gold_league" | "combat_points" | "golden_league"
            | "games_ramaining" => {
                d.node.rect[0] += side_offset;
            }
            _ => {}
        }
        if d.node.id == "bar_progress" {
            d.progress = if limit > 0 {
                (honor as f64 / limit as f64).clamp(0., 1.)
            } else if league == "gold" {
                1.
            } else {
                0.
            };
        }
    }
    v.button(root, "close_btn", o, scale, Action::Close);
    v.button(root, "visit_btn", o, scale, Action::Primary);
    v.button(root, "attack_history", o, scale, Action::PvpHistory);
    v.button(root, "top_players", o, scale, Action::PvpLeagues);
    Some(())
}

fn season_time(scene: &Scene, language: u32, remaining: i64) -> String {
    let chinese = language == 2;
    if remaining <= 0 {
        let fallback = if chinese {
            "等待赛季结果"
        } else {
            "Awaiting season results"
        };
        return interface::lang(scene, "#profile_time_expired", fallback).into();
    }
    let days = remaining / 86_400;
    let hours = remaining / 3_600 % 24;
    let minutes = remaining / 60 % 60;
    let seconds = remaining % 60;
    let duration = if days > 0 {
        let day = interface::lang(scene, "#days_short2", if chinese { "天" } else { "d" });
        format!("{days} {day} {hours:02}:{minutes:02}:{seconds:02}")
    } else if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    };
    let fallback = if chinese {
        "赛季剩余时间：[1]"
    } else {
        "To end of season: [1]"
    };
    interface::lang(scene, "#profile_time_left", fallback).replace("[1]", &duration)
}

/// The original opponent card shared by deployment and league visits.
pub fn opponent_portrait(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    name: &str,
    level: u32,
) -> Option<()> {
    // League visits have no top panel.
    portrait_at(v, scene, camera, name, level, None)
}

fn portrait_at(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    name: &str,
    level: u32,
    arena_top: Option<f64>,
) -> Option<()> {
    let portrait = scene.interface.as_ref()?.symbols.get("pvp_enemy")?;
    let scale = crate::hud::scale(camera);
    // At a large HUD setting the remaining space can be shorter than
    // the portrait. Fit the whole card above the deployment strip.
    let (top, scale) = if let Some(y) = arena_top {
        let room = crate::interface_battle::bottom_top(scene, camera) - (y + 2.) * scale;
        let fit = (room / portrait.size[1]).clamp(0.5 * scale, scale);
        (y * scale / fit, fit)
    } else {
        (60., scale)
    };
    let first = v.draws.len();
    v.add(
        portrait,
        [4., top],
        scale,
        |n| !n.id.ends_with("_trophy"),
        |n| {
            Some(match n.id.as_str() {
                "level_txt" => level.to_string(),
                "user_name" => name.into(),
                _ => String::new(),
            })
        },
        None,
    );
    // The portrait keeps its original badge anchor, using the same art
    // and number styling as the player's level in the HUD.
    if let Some([star, level]) = scene.hud.as_ref().and_then(|hud| {
        hud.nodes
            .windows(2)
            .find(|pair| pair[0].kind == "image" && pair[1].binding == "level")
    }) {
        let drawn = &mut v.draws[first..];
        if let Some(star_index) = drawn
            .iter()
            .position(|d| d.node.id == "level_txt")
            .and_then(|i| i.checked_sub(1))
        {
            let icon = &mut drawn[star_index].node;
            let [x, y, width, _] = icon.rect;
            icon.texture.clone_from(&star.texture);
            icon.source = None;
            let label = &mut drawn[star_index + 1].node;
            // The embossed level number carries a highlight on its right edge.
            // Centre the visible digits on the star at each HUD scale.
            label.rect = [
                x + (width - level.rect[2] * scale) * 0.5 - 0.7 * scale,
                y + (level.rect[1] - star.rect[1]) * scale,
                level.rect[2] * scale,
                level.rect[3] * scale,
            ];
            label.font_family.clone_from(&level.font_family);
            label.font_size = level.font_size * scale;
            label.line_height = label.font_size * 1.2;
            label.bold = level.bold;
            label.align.clone_from(&level.align);
            label.color = level.color;
            label.letter_spacing = 0.;
            label
                .parents
                .retain(|p| !p.starts_with("source_top_margin_"));
            label.shadow.clone_from(&level.shadow);
            label.glow.clone_from(&level.glow);
            for fx in [&mut label.shadow, &mut label.glow].into_iter().flatten() {
                fx.blur_x *= scale;
                fx.blur_y *= scale;
                fx.offset_x *= scale;
                fx.offset_y *= scale;
            }
        }
    }
    v.blocks.push([
        4. * scale,
        top * scale,
        portrait.size[0] * scale,
        portrait.size[1] * scale,
    ]);
    Some(())
}

/// Distance from the right edge to the left edge of the raid loot panel.
pub const LOOT_INSET: f64 = 76.;

const CRATE_TOP: f64 = 155.;
const CRATE_HEIGHT: f64 = 31.;

fn loot_layout(scene: &Scene, camera: &Camera, b: &crate::battle::Battle) -> ([f64; 2], f64) {
    let base = crate::hud::scale(camera);
    let left = camera.width as f64 - LOOT_INSET * base;
    let right = left + 72. * base;
    let top = crate::hud::panel(camera).map_or(32. * base, |p| {
        (32. * base).max(p.marker_clearance(left, right) + 4. * base)
    });
    // The deployment dock and top HUD scale independently. Fit the entire
    // stack above Reset without squeezing the crate or moving it on a click.
    let scale = if cfg!(ok_hud_preview)
        && b.phase == "placement"
        && b.mission == crate::online::RAID
        && b.tutorial.is_none()
    {
        let room = crate::interface_battle::bottom_top(scene, camera) - top;
        (room / (CRATE_TOP + CRATE_HEIGHT + 5.)).clamp(base * 0.5, base)
    } else {
        base
    };
    ([(right - 72. * scale) / scale, top / scale], scale)
}

#[cfg(ok_hud_preview)]
pub fn crate_meter(v: &mut View, scene: &Scene, state: &State, camera: &Camera, now: i64) {
    let Some(b) = state.mission.as_ref().map(|m| &m.battle) else {
        return;
    };
    if b.mission != crate::online::RAID
        || b.pvp.is_none()
        || b.tutorial.is_some()
        || b.result.is_some()
    {
        return;
    }
    let count = crate::raid_crate::progress(state, now);
    let ([x, top], s) = loot_layout(scene, camera, b);
    let y = top + CRATE_TOP;
    interface::officer::panel(v, [x, y, 72., CRATE_HEIGHT], s);
    let mut image = |id: &str, key: &str, rect, dim| {
        let mut node = panel_node(id, rect, "image");
        node.texture = format!("ok:place:{key}");
        draw(v, node, s, None);
        if dim && let Some(d) = v.draws.last_mut() {
            d.grayscale = true;
            d.opacity = 88;
        }
    };
    let center = y + CRATE_HEIGHT / 2.;
    image(
        "raid_crate",
        "crate",
        [x + 2.5, center - 10.5, 20.625, 21.],
        false,
    );
    let mut left = x + 23.;
    for i in 0..3 {
        let size = if i == 1 { 16. } else { 15. };
        image(
            "raid_crate_mark",
            "honor",
            [left, center - size * 0.48, size, size * 0.96],
            i >= count,
        );
        left += size + 0.4;
    }
}

pub fn arena(v: &mut View, scene: &Scene, state: &State, camera: &Camera) -> Option<()> {
    let b = &state.mission.as_ref()?.battle;
    let p = b.pvp.as_ref()?;
    let c = scene.interface.as_ref()?;
    let scale = crate::hud::scale(camera);
    // The top panel and the arena use different scales. Keep the original
    // anchors on wide screens where the side panels clear the HUD.
    let panel = crate::hud::panel(camera);
    let side_top = |left: f64, right: f64, anchor: f64| {
        panel.map_or(anchor, |p| {
            anchor.max(p.marker_clearance(left * scale, right * scale) / scale + 4.)
        })
    };
    let opponent = scene
        .combat
        .as_ref()?
        .missions
        .get(&b.mission)?
        .opponent
        .as_ref();
    if b.phase == "placement" {
        let name = opponent.map_or_else(
            || interface::lang(scene, "#pvptutorial_user", ""),
            |o| o.name.as_str(),
        );
        portrait_at(
            v,
            scene,
            camera,
            name,
            opponent.map_or(5, |o| o.level as u32),
            Some(side_top(4., 104., 60.)),
        )?;
    }
    let loot = c.symbols.get("pvp_state")?;
    let recovery = opponent.and_then(|o| o.recovery);
    let total = recovery.unwrap_or_else(|| p.totals());
    let collected = if recovery.is_some() && b.pvp_score()?.stars > 0 {
        total
    } else {
        p.stolen()
    };
    let honor_limit = b.pvp_honor_terms(scene.combat.as_ref()?)?[3].max(0);
    let honor_loss = if state.surrendered_pvp_tutorial() {
        0
    } else {
        opponent.map_or(-100, |o| o.honor[0])
    };
    let honor_earned = if b.phase == "placement" || b.pvp_score()?.stars == 0 {
        0
    } else {
        b.pvp_honor_reward(scene.combat.as_ref()?)?.max(0)
    };
    let first = v.draws.len();
    let (origin, scale) = loot_layout(scene, camera, b);
    v.add(
        loot,
        origin,
        scale,
        |_| true,
        |n| {
            Some(match n.id.as_str() {
                "loot_txt" if recovery.is_some() => if state.language_id() == 1 {
                    "Возврат за\nпобеду"
                } else {
                    "Recover on\nvictory"
                }
                .into(),
                "loot_txt" => {
                    interface::lang(scene, "#pvp_available_loot", "").replace("\\n", "\n")
                }
                "def_txt" => interface::lang(scene, "#pvp_ui_defeat", "").into(),
                "play_money_txt" => format!("{}/{}", collected[0], total[0]),
                "fuel_txt" => format!("{}/{}", collected[1], total[1]),
                "iron_txt" => format!("{}/{}", collected[2], total[2]),
                "honor_plus" => {
                    if b.phase == "placement" {
                        format!("+{honor_limit}")
                    } else {
                        format!("+{honor_earned}/{honor_limit}")
                    }
                }
                "honor_minus" => {
                    if honor_loss == 0 {
                        "0".into()
                    } else {
                        format!("{honor_loss:+}")
                    }
                }
                _ => String::new(),
            })
        },
        None,
    );
    // The small PvP plate has substantial transparent padding. Use the
    // full-size reward art and centre it on the oil column and iron track.
    if let Some(plate) = v.draws[first..]
        .iter_mut()
        .find(|d| d.node.id == "icon_iron")
        && let Some(texture) = crate::hud::resource_texture(scene, "iron_icon")
    {
        texture.clone_into(&mut plate.node.texture);
        plate.node.source = None;
        plate.node.rect = [
            (origin[0] + 3.5) * scale,
            (origin[1] + 63.25) * scale,
            18. * scale,
            13.5 * scale,
        ];
    }
    let inventory = c.symbols.get("inventory");
    let gold = scene
        .hud
        .as_ref()
        .and_then(|hud| hud.nodes.iter().find(|n| n.binding == "honor_progress"));
    for (i, (id, track, fill)) in [
        (
            "play_money_txt",
            [13., 32.5, 50., 13.],
            gold.map(|n| n.texture.as_str()),
        ),
        (
            "fuel_txt",
            [12., 48.5, 52., 13.],
            inventory
                .and_then(|s| s.nodes.iter().find(|n| n.id == "fuel_progress"))
                .map(|n| n.texture.as_str()),
        ),
        (
            "iron_txt",
            [13., 63.5, 50., 13.],
            inventory
                .and_then(|s| s.nodes.iter().find(|n| n.id == "metal_progress"))
                .map(|n| n.texture.as_str()),
        ),
        (
            "honor_plus",
            [12., 78.5, 51., 13.],
            gold.map(|n| n.texture.as_str()),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let [x, y, w, h] = track;
        if let Some(text) = v.draws[first..].iter_mut().find(|d| d.node.id == id) {
            text.node.rect[0] = (origin[0] + x + 9.) * scale;
            text.node.rect[2] = (w - 11.) * scale;
            text.node.id = if i == 3 {
                "raid_honor_amount"
            } else {
                "raid_loot_amount"
            }
            .into();
        }
        let Some(texture) = fill else { continue };
        let track = [
            (origin[0] + x) * scale,
            (origin[1] + y) * scale,
            w * scale,
            h * scale,
        ];
        let Some(index) = v.draws[first..]
            .iter()
            .position(|d| d.node.kind == "image" && d.node.rect == track)
        else {
            continue;
        };
        let mut node = panel_node(
            if i == 3 {
                "raid_honor_progress"
            } else {
                "raid_loot_progress"
            },
            [
                track[0] + scale,
                track[1] + scale,
                (w - 2.) * scale,
                (h - 2.) * scale,
            ],
            "image",
        );
        node.texture = texture.into();
        v.draws.insert(
            first + index + 1,
            Draw {
                node,
                clip: None,
                opacity: 210,
                grayscale: false,
                progress: if i == 3 {
                    if honor_limit > 0 {
                        honor_earned as f64 / honor_limit as f64
                    } else {
                        0.
                    }
                } else if total[i] > 0 {
                    f64::from(collected[i]) / f64::from(total[i])
                } else {
                    0.
                },
            },
        );
    }
    if b.phase == "battle"
        && let Some(stars) = c.symbols.get("pvp_stars")
    {
        let score = b.pvp_score()?;
        v.add(
            stars,
            [6., side_top(5.5, 93.5, 60.)],
            crate::hud::scale(camera),
            |n| {
                n.id.strip_prefix("start")
                    .and_then(|s| s.parse::<u32>().ok())
                    .is_none_or(|i| i <= score.stars)
            },
            |n| {
                Some(match n.id.as_str() {
                    "damage_txt" => format!(
                        "{}%",
                        if score.total == 0 {
                            0
                        } else {
                            (score.destroyed as f32 * 100. / score.total as f32) as i32
                        }
                    ),
                    "damage_caption_txt" => interface::lang(scene, "#pvp_damage", "").into(),
                    _ => String::new(),
                })
            },
            None,
        );
    }
    Some(())
}
pub fn timer(v: &mut View, scene: &Scene, state: &State, camera: &Camera, now: i64) -> Option<()> {
    let session = state.mission.as_ref()?;
    if session.battle.pvp.is_none()
        || session.battle.phase != "battle"
        || session.battle.result.is_some()
    {
        return None;
    }
    let root = scene.interface.as_ref()?.symbols.get("pvp_time")?;
    let scale = crate::hud::scale(camera);
    let seconds = crate::interface_mission_resume::remaining(state, now)?;
    v.add(
        root,
        [
            (camera.width as f64 / scale - root.size[0]) / 2.,
            crate::hud::panel(camera).map_or(32., |p| 76. * p.scale / scale),
        ],
        scale,
        |_| true,
        |n| {
            Some(match n.id.as_str() {
                "time_txt" => format!("{}:{:02}", seconds / 60, seconds % 60),
                "time_caption_txt" => interface::lang(scene, "#pvp_battle_endsin", "").into(),
                _ => String::new(),
            })
        },
        None,
    );
    Some(())
}

pub fn badge_text(state: &State) -> String {
    let count = crate::online::unread_defences(state);
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

pub(crate) fn panel_node(id: &str, rect: [f64; 4], kind: &str) -> Node {
    Node {
        source: None,
        id: id.into(),
        group: String::new(),
        kind: kind.into(),
        rect,
        rotation: 0.,
        texture: String::new(),
        text: String::new(),
        font_family: "PT Sans".into(),
        font_size: 14.,
        bold: true,
        italic: false,
        flip_x: false,
        align: "center".into(),
        line_height: 16.,
        multiline: false,
        color: 0xffffff,
        parents: vec![],
        letter_spacing: 0.,
        shadow: None,
        glow: None,
    }
}

fn image(scene: &Scene, suffix: &str, rect: [f64; 4]) -> Option<Node> {
    art(scene, "pvp_history", suffix, rect)
}

pub(crate) fn art(scene: &Scene, group: &str, suffix: &str, rect: [f64; 4]) -> Option<Node> {
    let texture = format!("assets/bcm_ui_{group}_{suffix}.png");
    texture_node(scene, suffix, texture, rect)
}

// The rounded corners extend through the translucent shadow on rows 60–63.
// Use the entire IPA texture, including its transparent padding.
pub(crate) fn raid_button(scene: &Scene, red: bool, rect: [f64; 4]) -> Node {
    let (group, asset, id, color) = if red {
        (
            "pvp_history",
            "row_attacker_child17_revenge_btn",
            "row_attacker_child17_revenge_btn",
            0x972e20,
        )
    } else {
        (
            "pvp_leaderboard",
            "row_other_child5_visit_btn",
            "replay_button",
            0x618706,
        )
    };
    let mut node = art(scene, group, asset, rect).unwrap_or_else(|| solid(id, rect, color));
    node.id = id.into();
    node.parents.push("source_button_background".into());
    node
}

pub(crate) fn texture_node(
    scene: &Scene,
    id: &str,
    texture: String,
    rect: [f64; 4],
) -> Option<Node> {
    scene.textures.contains_key(&texture).then(|| {
        let mut node = panel_node(id, rect, "image");
        node.texture = texture;
        node
    })
}

pub fn label(
    id: &str,
    text: String,
    rect: [f64; 4],
    font_size: f64,
    color: u32,
    align: &str,
) -> Node {
    let mut node = panel_node(id, rect, "text");
    node.text = text;
    node.font_size = font_size;
    node.line_height = font_size + 2.;
    node.color = color;
    node.align = align.into();
    node
}

pub(crate) fn solid(id: &str, rect: [f64; 4], color: u32) -> Node {
    let mut node = panel_node(id, rect, "solid");
    node.color = color;
    node
}

/// Preserve the corner art and snap each shared edge just once. The source
/// grid uses texture pixels and the destination uses logical HUD points.
pub(crate) fn scaled_panel(
    v: &mut View,
    plate: &Node,
    sx: [u32; 4],
    sy: [u32; 4],
    edge: f64,
    scale: f64,
) {
    let [x, y, w, h] = plate.rect;
    let axis = |src: [u32; 4], length: f64, start: f64| {
        let near = f64::from(src[1] - src[0]) * edge;
        let far = f64::from(src[3] - src[2]) * edge;
        [0., near, length - far, length].map(|d| ((start + d) * scale).round())
    };
    let dx = axis(sx, w, x);
    let dy = axis(sy, h, y);
    for r in 0..3 {
        for c in 0..3 {
            let rect = [dx[c], dy[r], dx[c + 1] - dx[c], dy[r + 1] - dy[r]];
            if rect[2] <= 0. || rect[3] <= 0. {
                continue;
            }
            let mut part = plate.clone();
            part.rect = rect;
            part.source = Some([sx[c], sy[r], sx[c + 1] - sx[c], sy[r + 1] - sy[r]]);
            draw(v, part, 1., None);
        }
    }
}

pub(crate) fn draw(v: &mut View, mut node: Node, scale: f64, clip: Option<[f64; 4]>) {
    node.rect = node.rect.map(|x| x * scale);
    node.font_size *= scale;
    node.line_height *= scale;
    for effect in [&mut node.shadow, &mut node.glow].into_iter().flatten() {
        effect.blur_x *= scale;
        effect.blur_y *= scale;
        effect.offset_x *= scale;
        effect.offset_y *= scale;
    }
    v.draws.push(Draw {
        node,
        clip: clip.map(|r| r.map(|x| x * scale)),
        progress: 1.,
        opacity: 255,
        grayscale: false,
    });
}

const TROPHIES: [&str; 4] = [
    "row_attacker_wooden_trophy",
    "row_attacker_bronze_trophy",
    "row_attacker_child23",
    "row_attacker_gold_trophy",
];

pub(crate) fn row_text_effect(
    color: u32,
    strength: f64,
    blur: f64,
    y: f64,
) -> crate::interface::TextEffect {
    crate::interface::TextEffect {
        color,
        alpha: 1.,
        strength,
        blur_x: blur,
        blur_y: blur,
        offset_x: 0.,
        offset_y: y,
    }
}

pub(crate) fn row_name(mut node: Node, unit: f64) -> Node {
    node.glow = Some(row_text_effect(0x333333, 20., 0.6 * unit, 0.));
    node.shadow = Some(row_text_effect(0x2b2b2b, 0.75, unit, unit));
    node
}

pub(crate) fn row_button_text(mut node: Node, unit: f64, color: u32) -> Node {
    node.font_family = "Franklin Gothic Demi Cond".into();
    node.bold = false;
    node.glow = Some(row_text_effect(color, 30., 0.9 * unit, 0.));
    node.shadow = Some(row_text_effect(color, 1., unit, 0.5 * unit));
    node
}

/// Both original row templates use the same 40pt portrait and its badges.
pub(crate) fn row_player_badges(
    v: &mut View,
    scene: &Scene,
    [x, y, width, _]: [f64; 4],
    level: i64,
    league: usize,
    scale: f64,
    clip: [f64; 4],
) {
    let unit = width / 40.;
    let rect =
        |dx: f64, dy: f64, w: f64, h: f64| [x + dx * unit, y + dy * unit, w * unit, h * unit];
    let trophy = TROPHIES.get(league).unwrap_or(&TROPHIES[0]);
    for (asset, rect) in [
        ("row_attacker_child20", rect(0., 0., 40., 40.)),
        ("row_attacker_child21", rect(-11.5, 21.5, 24., 27.)),
        (*trophy, rect(33.5, 22.5, 18., 23.)),
    ] {
        if let Some(node) = image(scene, asset, rect) {
            draw(v, node, scale, Some(clip));
        }
    }
    if level > 0 {
        let mut level = label(
            "pvp_row_level",
            level.to_string(),
            rect(-13.45, 25., 23.95, 14.025),
            11. * unit,
            0x3f3f1f,
            "center",
        );
        level.glow = Some(row_text_effect(0xffffcc, 10., 0.8 * unit, 0.));
        draw(v, level, scale, Some(clip));
    }
}

fn defence_stars(
    v: &mut View,
    scene: &Scene,
    rect: [f64; 4],
    scale: f64,
    clip: [f64; 4],
    stars: u32,
) {
    let [x, y, w, _] = rect;
    let unit = w / 44.;
    if let Some(outline) = image(scene, "row_attacker_child12", rect) {
        draw(v, outline, scale, Some(clip));
    }
    for i in 0..stars.min(3) {
        if let Some(star) = image(
            scene,
            "row_attacker_star_1",
            [
                x + (2.85 + f64::from(i) * 13.125) * unit,
                y + 3.25 * unit,
                12. * unit,
                12. * unit,
            ],
        ) {
            draw(v, star, scale, Some(clip));
        }
    }
}

pub fn history(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    state: &State,
    rows: &[crate::online::Defence],
    scroll: f64,
) {
    let scale = crate::hud::scale(camera);
    let width = camera.width as f64 / scale;
    let height = camera.height as f64 / scale;
    let top = (height - 278.).max(20.);
    let w = (width - 16.).clamp(1., 550.);
    let left = (width - w) / 2.;
    let unit = w / 550.;
    let clip = [left, top + 37., w, (height - top - 43.).max(1.)];
    let row_height = 44. * unit;
    let stride = 49. * unit;
    let text = |ru_text, en| {
        if state.language_id() == 1 {
            ru_text
        } else {
            en
        }
    };
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    v.scroll_max = (rows.len() as f64 * stride - clip[3]).max(0.) * scale;

    let panel = [0., top, width + 1. / scale, height - top + 1. / scale];
    let background = image(scene, "child0", panel)
        .map(|mut node| {
            let texture = &scene.textures[&node.texture];
            node.source = Some([0, 0, texture.width - 2, texture.height - 2]);
            node
        })
        .unwrap_or_else(|| solid("defences_panel", panel, 0x393521));
    draw(v, background, scale, None);
    let mut title = label(
        "defences_title",
        text("Обороны", "Defences").into(),
        [left + 40., top - 8., w - 80., 28.],
        20.,
        0xffd623,
        "center",
    );
    title.glow = Some(row_text_effect(0x271f15, 20., 0.8, 0.));
    title.shadow = Some(row_text_effect(0x271f15, 1., 1., 1.));
    draw(v, title, scale, None);
    if rows.iter().any(|row| row.can_recover) {
        let hint = text(
            "Отомсти и верни ресурсы. Одна попытка в течение 16 часов.",
            "Win a counterattack to recover losses. One attempt within 16 hours.",
        );
        draw(
            v,
            label(
                "recovery_hint",
                hint.into(),
                [left + 36., top + 18., w - 80., 16.],
                11. * unit,
                0xffedb5,
                "center",
            ),
            scale,
            None,
        );
    }

    let close_rect = [width - 42., top - 5., 36., 32.];
    let close = image(scene, "close_btn", close_rect).or_else(|| {
        let mut node = scene
            .interface
            .as_ref()?
            .symbols
            .get("pvp_profile")?
            .nodes
            .iter()
            .find(|n| n.kind == "image" && n.parents.iter().any(|p| p == "close_btn"))?
            .clone();
        node.rect = close_rect;
        Some(node)
    });
    if let Some(node) = close {
        draw(v, node, scale, None);
    }
    v.hits.push(Hit {
        action: Action::Close,
        rect: close_rect.map(|x| x * scale),
    });

    if rows.is_empty() {
        draw(
            v,
            label(
                "defences_empty",
                interface::lang(
                    scene,
                    "#pvp_no_defences",
                    text(
                        "На твою базу ещё ни разу не нападали",
                        "Your base hasn't been attacked yet",
                    ),
                )
                .into(),
                [left, top + 110., w, 22.],
                17.,
                0xf6ecca,
                "center",
            ),
            scale,
            Some(clip),
        );
        return;
    }

    for (index, row) in rows.iter().enumerate() {
        let y = clip[1] + index as f64 * stride - scroll / scale;
        if y + stride <= clip[1] || y >= clip[1] + clip[3] {
            continue;
        }
        let background = [left, y, w, row_height];
        // Preserve the portrait recess and right corner. Stretch only
        // the plain centre of the row to fit the two adjacent buttons.
        if let Some(skin) = image(scene, "row_attacker_child0", background) {
            let texture = &scene.textures[&skin.texture];
            let tw = texture.width;
            let cut = tw / 2;
            for (dx, width, sx, sw) in [
                (0., 231.5, 0, cut),
                (231.5, 87., cut, 1),
                (318.5, 231.5, cut, tw - cut),
            ] {
                let mut part = skin.clone();
                part.rect = [left + dx * unit, y, width * unit, row_height];
                part.source = Some([sx, 0, sw, texture.height]);
                draw(v, part, scale, Some(clip));
            }
        } else {
            draw(
                v,
                solid("defence_row", background, 0x555037),
                scale,
                Some(clip),
            );
        }
        let rect = |x: f64, dy: f64, width: f64, height: f64| {
            [left + x * unit, y + dy * unit, width * unit, height * unit]
        };
        row_player_badges(
            v,
            scene,
            rect(15.5, 2., 40., 40.),
            row.level,
            row.league,
            scale,
            clip,
        );
        draw(
            v,
            row_name(
                label(
                    "defence_player",
                    row.name.clone(),
                    rect(69.5, 8., 126., 20.5),
                    14. * unit,
                    0xffffff,
                    "left",
                ),
                unit,
            ),
            scale,
            Some(clip),
        );

        if row.recovery {
            for (id, caption, top, size, color) in [
                (
                    "defence_recovery",
                    text("Месть", "Revenge"),
                    5.,
                    13.,
                    0xffd623,
                ),
                (
                    "defence_no_loss",
                    text("Ресурсы и слава сохранены", "Resources and glory kept"),
                    23.,
                    10.,
                    0xffedb5,
                ),
            ] {
                draw(
                    v,
                    row_name(
                        label(
                            id,
                            caption.into(),
                            rect(198., top, 153., 16.),
                            size * unit,
                            color,
                            "center",
                        ),
                        unit,
                    ),
                    scale,
                    Some(clip),
                );
            }
        } else {
            for (i, (suffix, [iw, ih])) in [
                ("row_attacker_child4", [22., 20.]),
                ("row_attacker_child7", [16., 22.]),
                ("row_attacker_child10", [32., 23.]),
            ]
            .into_iter()
            .enumerate()
            {
                let center = 218.5 + i as f64 * 37.;
                for (asset, icon) in [
                    ("row_attacker_child3", rect(center - 15., 6., 30., 30.)),
                    (suffix, rect(center - iw / 2., 21. - ih / 2., iw, ih)),
                ] {
                    if let Some(node) = image(scene, asset, icon) {
                        draw(v, node, scale, Some(clip));
                    }
                }
                let node = row_name(
                    label(
                        "defence_resource",
                        row.resources[i].unsigned_abs().to_string(),
                        rect(center - 19., 30.5, 38., 12.05),
                        9. * unit,
                        0xffffff,
                        "center",
                    ),
                    unit,
                );
                draw(v, node, scale, Some(clip));
            }

            defence_stars(
                v,
                scene,
                rect(319., 2., 44., 17.),
                scale,
                clip,
                row.stars.unwrap_or(0),
            );
        }
        let medal_x = if row.recovery { 399. } else { 327. };
        let (medal, medal_rect) = if row.won {
            ("row_attacker_win_symbol", rect(medal_x, 13., 30., 18.))
        } else {
            (
                "row_attacker_lose_symbol",
                rect(medal_x + 4., 13.5, 25., 19.),
            )
        };
        if let Some(node) = image(scene, medal, medal_rect) {
            draw(v, node, scale, Some(clip));
        }
        if !row.recovery {
            let honor = if row.honor < 0 {
                format!("−{}", row.honor.unsigned_abs())
            } else if row.honor > 0 {
                format!("+{}", row.honor)
            } else {
                row.honor.to_string()
            };
            draw(
                v,
                row_name(
                    label(
                        "defence_honor",
                        honor,
                        rect(321.475, 30.5, 38., 12.05),
                        9. * unit,
                        0xffcd25,
                        "center",
                    ),
                    unit,
                ),
                scale,
                Some(clip),
            );
        }
        let reply = match row.revenge_replay {
            Some(id) => (
                true,
                Action::PvpReplay(id),
                true,
                text("Повтор мести", "My revenge"),
                461.5,
            ),
            None => (
                false,
                Action::PvpRevenge(row.id),
                row.can_revenge,
                text("Месть", "Revenge"),
                461.5,
            ),
        };
        for (replay, action, enabled, caption, x) in [
            (
                true,
                Action::PvpReplay(row.id),
                row.can_replay,
                text("Повтор", "Replay"),
                if row.recovery { 461.5 } else { 374.5 },
            ),
            reply,
        ]
        .into_iter()
        .take(if row.recovery { 1 } else { 2 })
        {
            if replay && !enabled {
                continue;
            }
            let button = rect(x, 6., 81., 33.);
            let node = raid_button(scene, !replay, button);
            let start = v.draws.len();
            draw(v, node, scale, Some(clip));
            draw(
                v,
                row_button_text(
                    label(
                        if replay {
                            "replay_label"
                        } else {
                            "revenge_label"
                        },
                        caption.into(),
                        rect(x + 2., 12., 77., 18.),
                        14. * unit,
                        if enabled { 0xffffff } else { 0xcccccc },
                        "center",
                    ),
                    unit,
                    0x271f15,
                ),
                scale,
                Some(clip),
            );
            if !enabled {
                v.draws[start].grayscale = true;
                v.draws[start].opacity = 185;
                continue;
            }
            let [bx, by, bw, bh] = button;
            let visible_top = by.max(clip[1]);
            let bottom = (by + bh).min(clip[1] + clip[3]);
            if bottom > visible_top {
                v.hits.push(Hit {
                    action,
                    rect: [bx, visible_top, bw, bottom - visible_top].map(|n| n * scale),
                });
            }
        }
    }
}
