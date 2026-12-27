//! Original BattleEndDialog mission outcomes, award strip and three loss lists.
use crate::{
    Camera, Scene,
    interface::{self, Action, View},
    production::State,
};
use std::collections::BTreeMap;
mod supply;
type Losses<'a> = BTreeMap<(u32, &'a str), usize>;

pub fn rows<'a>(scene: &'a Scene, state: &State) -> [Losses<'a>; 3] {
    let mut rows: [Losses; 3] = Default::default();
    let Some((combat, session)) = scene.combat.as_ref().zip(state.mission.as_ref()) else {
        return rows;
    };
    let battle = &session.battle;
    for u in &battle.units {
        if u.hp > 0 {
            continue;
        }
        let row = if u.kind == "building" && u.fraction != "player" && (1000..2000).contains(&u.id)
        {
            0
        } else if u.kind == "unit" && u.enemy {
            1
        } else if u.kind == "unit" && u.fraction == "player" {
            2
        } else {
            continue;
        };
        let model = if row == 0 {
            ""
        } else {
            battle
                .visual_unit_model(combat, u, |id| state.mission_upgraded_model(scene, id))
                .or_else(|| combat.defs.get(&u.id).map(|d| d.model.as_str()))
                .unwrap_or_default()
        };
        *rows[row].entry((u.id, model)).or_default() += 1;
    }
    rows
}

fn building_icon(id: u32) -> Option<&'static str> {
    Some(match crate::construction::source_building(id) {
        1000 => "headquaters",
        1003 | 1034 | 1500 => "barracks",
        1006 | 1502 => "factory",
        1005 => "training",
        1007 => "fuel",
        1010 => "mine_iron",
        1021 | 1036 => "turrel",
        1016 | 1035 => "warehouse",
        1027 => "harvester",
        crate::tuning::facility::ACADEMY => "academy",
        crate::tuning::facility::RESEARCH_CENTER => "research",
        1999 => "heliport",
        1038 | 1501 => "laboratory",
        _ => return None,
    })
}

fn unit_icon(model: &str) -> Option<(&'static str, bool)> {
    // Use the authored result icon where available. Other upgraded models
    // have a portrait in the upgrade catalog for the same model.
    [
        ("newtrooper_00", "unit0", false),
        ("newtrooper_01", "unit1", false),
        ("newtrooper_02", "unit2", false),
        ("newtrooper_03", "unit2", true),
        ("scout_01", "scout1", false),
        ("scout_02", "scout2", false),
        ("scout_03", "scout1", true),
        ("newsniper_01", "sniper", false),
        ("newsniper_02", "sniper", true),
        ("newsniper_03", "sniper", true),
        ("jeep_01", "jeep", false),
        ("jeep_02", "jeep", true),
        ("jeep_03", "jeep", true),
        ("bmp_01", "bmp", false),
        ("bmp_02", "bmp", true),
        ("bmp_03", "bmp", true),
        ("tank", "tank", false),
        ("tank_02", "tank2", false),
        ("tank_03", "tank3", false),
        ("artillery", "artillery", false),
        ("artillery_02", "artillery2", false),
        ("artillery_03", "artillery3", false),
        ("zombie_01", "zombie_01", false),
        ("zombie_02", "zombie_02", false),
        ("skalov", "unit0", false),
    ]
    .into_iter()
    .find(|(suffix, _, _)| model.ends_with(suffix))
    .map(|(_, icon, thumbnail)| (icon, thumbnail))
}

fn battle_portrait<'a>(
    scene: &'a Scene,
    id: u32,
    model: &str,
    enemy: bool,
) -> Option<Vec<(&'a str, crate::Sprite)>> {
    let combat = scene.combat.as_ref()?;
    let side = crate::zombies::sprite_side(enemy);
    let tracks = combat
        .sprites
        .get(&format!("{model}/{side}/sw"))
        .or_else(|| {
            let base = combat.defs.get(&id)?;
            // Numeric entries describe the base model. An upgraded unit must use
            // its own palette, or the authored same-side result icon.
            (base.model == model)
                .then(|| combat.sprites.get(&format!("{id}/{side}/sw")))
                .flatten()
        })?;
    let parts: Vec<_> = tracks
        .iter()
        .flat_map(|track| {
            track
                .frame(0.)
                .map(move |part| (track.texture.as_str(), part))
        })
        .collect();
    (!parts.is_empty()).then_some(parts)
}

fn fit_portrait(rect: [f64; 4], width: f64, height: f64) -> ([f64; 4], f64) {
    let [x, y, w, h] = rect;
    let scale = (w / width).min(h / height);
    let (width, height) = (width * scale, height * scale);
    (
        [x + (w - width) / 2., y + (h - height) / 2., width, height],
        scale,
    )
}

// The casualty lists use the same transform for painting, dragging and inertia.
pub fn layout(scene: &Scene, state: &State, camera: &Camera) -> ([f64; 2], f64) {
    let [width, height] = scene
        .interface
        .as_ref()
        .and_then(|c| c.symbols.get("battle_result"))
        .map_or([364., 314.], |r| r.size);
    let extra = if supply::progress(state).is_some() {
        supply::HEIGHT
    } else {
        0.
    };
    let s = crate::hud::scale(camera).min(camera.height as f64 / (height + extra + 6.));
    (
        [
            (camera.width as f64 / s - width) / 2.,
            (camera.height as f64 / s - height - extra) / 2. + 2.,
        ],
        s,
    )
}

pub fn add(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    scroll: [f64; 3],
) -> Option<()> {
    present(v, scene, state, camera, scroll, false, 0.)
}

pub fn present(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    scroll: [f64; 3],
    opened: bool,
    seconds: f64,
) -> Option<()> {
    let session = state.mission.as_ref()?;
    if session
        .battle
        .tutorial
        .as_ref()
        .is_some_and(|t| t.index >= 26)
    {
        return None;
    }
    let result = session.battle.result.as_deref()?;
    let c = scene.interface.as_ref()?;
    let root = c.symbols.get("battle_result")?;
    let layout = layout(scene, state, camera);
    let (o, s) = layout;
    let progress = supply::progress(state);
    let reveal = !opened && crate::raid_crate::reward(state).is_some();
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    v.popup_shade(root.nodes.first()?, camera);
    let win = result == "win";
    let mission = &scene.combat.as_ref()?.missions[&session.battle.mission];
    let recovery = mission
        .opponent
        .as_ref()
        .and_then(|opponent| opponent.recovery);
    let show_honor =
        session.battle.pvp.is_some() && recovery.is_none() && !state.surrendered_pvp_tutorial();
    let pvp_awards: Vec<_> = session
        .battle
        .pvp
        .as_ref()
        .map(|p| match recovery {
            Some(refund) if win => refund,
            Some(_) => [0; 3],
            None => p.stolen(),
        })
        .into_iter()
        .flat_map(|counts| crate::pvp::RESOURCES.into_iter().zip(counts))
        .filter(|(_, n)| *n > 0)
        .map(|(kind, n)| crate::systems::Award {
            kind: kind.into(),
            count: n.to_string(),
            item_id: 0,
        })
        .collect();
    let receipt = state
        .actions
        .of_kind("mission_win")
        .rev()
        .find(|a| a.uid == session.id);
    let original_awards = if session.battle.pvp.is_none() && win && session.reward_eligible {
        state
            .mission_rewards(scene.combat.as_ref()?, session)
            .ok()?
            .awards
    } else {
        &[]
    };
    let campaign_awards: Vec<_> = original_awards
        .iter()
        .filter_map(|award| {
            let mut award = award.clone();
            // Storage and XP caps apply at settlement. Reaching the cap on
            // this very win can still leave a positive amount on the receipt.
            if let Some(receipt) = receipt {
                let key = match award.kind.as_str() {
                    "experience" => "exp",
                    "fuel" | "iron" => &award.kind,
                    _ => return Some(award),
                };
                let actual = receipt.gains.get(key).filter(|n| **n > 0)?;
                award.count = actual.to_string();
            }
            Some(award)
        })
        .collect();
    let awards = if session.battle.pvp.is_some() {
        pvp_awards.as_slice()
    } else if win && session.reward_eligible {
        campaign_awards.as_slice()
    } else {
        &[]
    };
    let kinds = [
        ("playMoney", "play_money_txt", "playMoney"),
        ("experience", "exp_txt", "exp"),
        ("fuel", "oil_txt", "fuel"),
        ("iron", "iron_txt", "iron"),
        ("realMoney", "realMoney_txt", "realMoney"),
        ("energy", "max_txt", "energyMax"),
    ];
    let active: Vec<_> = kinds
        .iter()
        .filter_map(|(kind, text, group)| {
            awards
                .iter()
                .find(|a| a.kind == *kind)
                .map(|a| (*text, *group, a))
        })
        .collect();
    let visible = |n: &crate::interface::Node| {
        if ["fadeLeft", "fadeRight", "listBackground"].contains(&n.id.as_str()) {
            return false;
        }
        if n.id.starts_with("honor_") || n.parents.iter().any(|p| p.starts_with("honor_")) {
            return show_honor
                && (if win {
                    n.id.starts_with("honor_win")
                        || n.parents.iter().any(|p| p.starts_with("honor_win"))
                } else {
                    n.id.starts_with("honor_loose")
                        || n.parents.iter().any(|p| p.starts_with("honor_loose"))
                });
        }
        if n.parents
            .iter()
            .any(|p| p == if win { "logoDefeat" } else { "logoWin" })
            || n.id == if win { "imageDef" } else { "imageWin" }
        {
            return false;
        }
        if n.id == "award_txt"
            && (active.is_empty() || (cfg!(ok_hud_preview) && progress.is_some()))
        {
            return false;
        }
        for (_, _, group) in kinds {
            if n.parents.iter().any(|p| p == group) && !active.iter().any(|(_, g, _)| *g == group) {
                return false;
            }
        }
        true
    };
    let start = v.draws.len();
    v.add(
        root,
        o,
        s,
        visible,
        |n| {
            Some(match n.id.as_str() {
                "win_text" => interface::lang(scene, "#victory", "").to_uppercase(),
                "defeat_text" => interface::lang(scene, "#defeat", "").to_uppercase(),
                "award_txt" if recovery.is_some() => {
                    msg!(result.recovered; state.language_id()).into()
                }
                "award_txt" => interface::lang(scene, "#quest_reward", "").into(),
                "honor_win_txt" | "honor_loose_txt" => session
                    .battle
                    .pvp_honor_reward(scene.combat.as_ref().unwrap())
                    .unwrap_or(0)
                    .unsigned_abs()
                    .to_string(),
                "enemies_txt" => interface::lang(scene, "#enemies_destroyed", "").into(),
                "buildings_txt" => interface::lang(scene, "#buildings_destroyed", "").into(),
                "lost_txt" => interface::lang(scene, "#units_lost", "").into(),
                "ok_txt" | "btn_txt" if reveal => match state.language_id() {
                    1 => msg!(result.open_crate, ru),
                    2 => msg!(result.open_crate, zh),
                    _ => msg!(result.open_crate, en),
                }
                .into(),
                "ok_txt" | "btn_txt" => interface::lang(scene, "#OK", "").into(),
                id => active
                    .iter()
                    .find(|(text, _, _)| *text == id)
                    .map(|(_, _, a)| {
                        if a.count == "max" {
                            "MAX".into()
                        } else {
                            format!("+{}", a.count)
                        }
                    })
                    .unwrap_or_else(|| n.text.clone()),
            })
        },
        None,
    );
    if progress.is_some() {
        // Extend only the dialog background. Keep the hero, rewards and
        // casualties at their authored positions and move the OK button.
        v.draws.get_mut(start)?.node.rect[3] += supply::HEIGHT * s;
        for d in &mut v.draws[start..] {
            if d.node.parents.iter().any(|id| id == "ok_btn") {
                d.node.rect[1] += (supply::HEIGHT - 8.) * s;
                if reveal {
                    d.node.rect[0] -= 18. * s;
                    d.node.rect[2] += 36. * s;
                }
            }
        }
    }
    for d in &mut v.draws[start..] {
        if let Some((i, (_, group, _))) = active
            .iter()
            .enumerate()
            .find(|(_, (_, g, _))| d.node.parents.iter().any(|p| p == *g))
        {
            let source = root.frames[*group];
            let target = 182. - active.len() as f64 * 15. + i as f64 * 30. + 15.;
            d.node.rect[0] += (target - source[0] - source[2] / 2.) * s;
        }
    }
    let data = rows(scene, state);
    for (row, counts) in data.iter().enumerate() {
        let template = &c.symbols[if row == 2 {
            "battle_result_lostItems"
        } else {
            "battle_result_enemyItems"
        }];
        let y = 151. + row as f64 * 49.;
        let clip = [(o[0] + 92.) * s, (o[1] + y - 26.) * s, 238. * s, 49. * s];
        v.scroll_max = v
            .scroll_max
            .max((counts.len() as f64 * 44. + 30. - 238.).max(0.) * s);
        for (i, (&(id, model), count)) in counts.iter().enumerate() {
            let (preferred, needs_model) = unit_icon(model).unwrap_or(("unit1", true));
            let original = template.nodes.iter().any(|n| n.id == preferred);
            // These are enemy losses even on defeat. The shop and hospital
            // medallions belong to the player's side.
            let building_thumb = (row == 0)
                .then(|| {
                    let key = match crate::construction::source_building(id) {
                        1501 => 1038,
                        1502 => 1006,
                        1028 => 1026,
                        other => other,
                    };
                    c.enemy_building_thumbs.get(&key)
                })
                .flatten();
            let chosen = if building_thumb.is_some() {
                Some("turrel")
            } else if row == 0 {
                building_icon(id)
            } else {
                Some(if original { preferred } else { "unit1" })
            };
            let hero = model.ends_with("skalov");
            let zombie = crate::zombies::IDS.contains(&id);
            // The upgrade and deployment portraits are the friendly palette.
            // Use them only for friendly losses.
            let thumbnail = if row == 2 && !hero && (needs_model || zombie || !original) {
                scene
                    .upgrades
                    .as_ref()
                    .and_then(|upgrades| upgrades.models.get(model))
                    .map(|item| item.thumbnail.as_str())
                    .or_else(|| c.unit_thumbs.get(&id).map(String::as_str))
                    .filter(|texture| {
                        !c.symbols["battle_result_enemyItems"]
                            .nodes
                            .iter()
                            .any(|node| node.texture == *texture)
                    })
            } else {
                None
            };

            let model_parts =
                if row != 0 && thumbnail.is_none() && (needs_model || hero || !original) {
                    battle_portrait(scene, id, model, row == 1)
                } else {
                    None
                };
            let start = v.draws.len();
            v.add(
                template,
                [o[0] + 92. + i as f64 * 44. - scroll[row] / s, o[1] + y],
                s,
                |n| n.id == "bg" || n.id == "count_txt" || Some(n.id.as_str()) == chosen,
                |n| {
                    if n.id == "count_txt" {
                        Some(count.to_string())
                    } else {
                        None
                    }
                },
                Some(clip),
            );
            if row == 2 {
                for draw in &mut v.draws[start..] {
                    draw.grayscale = draw.node.kind == "image";
                }
            }
            let Some(icon) = v.draws[start..]
                .iter()
                .position(|d| d.node.kind == "image" && Some(d.node.id.as_str()) == chosen)
                .map(|index| start + index)
            else {
                continue;
            };
            if let Some(texture) = building_thumb {
                let size = &scene.textures[texture];
                let bg = v.draws[start..]
                    .iter()
                    .find(|d| d.node.id == "bg")?
                    .node
                    .rect;
                let d = &mut v.draws[icon];
                d.node.id = "battle_result_enemy_building".into();
                d.node.texture.clone_from(texture);
                d.node.source = None;
                // Centre the trimmed body over the medal, leaving room for the count.
                d.node.rect = fit_portrait(
                    [bg[0], bg[1] - 3. * s, bg[2], bg[3]],
                    size.width.into(),
                    size.height.into(),
                )
                .0;
            } else if let Some(parts) = model_parts {
                let portrait = v.draws[icon].clone();
                let [left, top, w, h] = crate::interface_battle::hero_bounds(&parts);
                let ([x, y, _, _], scale) = fit_portrait(portrait.node.rect, w, h);
                let portraits = parts.into_iter().map(|(texture, part)| {
                    let mut draw = portrait.clone();
                    draw.node.id = "battle_result_unit_model".into();
                    draw.node.texture = texture.into();
                    draw.node.source = Some(part.src);
                    draw.node.rect = [
                        x + (part.rect[0] - left) * scale,
                        y + (part.rect[1] - top) * scale,
                        part.rect[2] * scale,
                        part.rect[3] * scale,
                    ];
                    draw
                });
                v.draws.splice(icon..=icon, portraits);
            } else if let Some(texture) = thumbnail {
                let d = &mut v.draws[icon];
                let size = &scene.textures[texture];
                // Scout artwork includes padding for the deployment card.
                let (left, top) = if model.ends_with("scout_03") {
                    (size.width / 5, size.height / 10)
                } else {
                    (0, 0)
                };
                let source = [left, top, size.width - 2 * left, size.height - 2 * top];
                d.node.rect =
                    fit_portrait(d.node.rect, f64::from(source[2]), f64::from(source[3])).0;
                d.node.texture = texture.into();
                d.node.source = Some(source);
            }
        }
    }
    let fade_start = v.draws.len();
    v.add(
        root,
        o,
        s,
        |n| n.id == "fadeLeft" || n.id == "fadeRight",
        |_| None,
        None,
    );
    // BattleEndDialog.initWithMode:0x12571d hides listBackground after
    // deriving three scroll frames, then reattaches fades to the dialog.
    // Their authored positions are placeholders, not their runtime frames.
    let list = root.frames["listBackground"];
    for d in &mut v.draws[fade_start..] {
        let width = d.node.rect[2] / s;
        d.node.rect[0] = (o[0]
            + if d.node.id == "fadeLeft" {
                list[0] - 13.
            } else {
                list[0] + list[2] - width + 10.
            })
            * s;
        d.node.rect[1] = (o[1] + list[1] + 20.) * s;
    }
    v.button(root, "close_btn", o, s, Action::Close);
    if let Some(count) = progress {
        supply::draw_strip(v, scene, state, layout, count, seconds, opened);
        let y = o[1] + supply::HEIGHT - 8.;
        v.button(root, "ok_btn", [o[0], y], s, Action::Primary);
        if reveal {
            let hit = v.hits.last_mut()?;
            hit.rect[0] -= 18. * s;
            hit.rect[2] += 36. * s;
        }
    } else {
        v.button(root, "ok_btn", o, s, Action::Primary);
    }
    Some(())
}
