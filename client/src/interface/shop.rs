//! Recovered ShopDialog root, tabs, cards, clipping and source currency groups.
use crate::{
    Camera, Scene,
    interface::{self, Action, Draw, View},
    production::State,
};
pub fn build(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    tab: u32,
    scroll: f64,
    online: bool,
) -> bool {
    let Some(c) = &scene.interface else {
        return false;
    };
    let Some(root) = c.symbols.get("shop") else {
        return false;
    };
    if scene.shop.is_none() || !(1..=7).contains(&tab) {
        return false;
    }
    v.draws.clear();
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    // Keep the translucent title frame on the same render path during a swipe.
    v.draw_direct = true;
    v.scroll_max = 0.;
    let s = crate::hud::scale(camera);
    let o = [
        (camera.width as f64 / s - root.size[0]) * 0.5,
        (camera.height as f64 / s - root.size[1]) * 0.5,
    ];
    let header = [
        "",
        "#BANK",
        "#ADMINISTRATIVE_PAGE",
        "#INDUSTRIAL_PAGE",
        "#DEFENSIVE_PAGE",
        "#decour_page",
        "#UNITS_PAGE",
        "#ITEMS_PAGE",
    ][tab as usize];
    let offline_cash = !online && tab == 1 && crate::bank::available(scene);
    let (used, max) = state.population(scene);
    v.add(
        root,
        o,
        s,
        |n| {
            if n.parents.iter().any(|p| {
                ["cash_factor", "scroll_side_left", "scroll_side_right"].contains(&p.as_str())
            }) {
                return false;
            }
            if n.parents.iter().any(|p| p == "layerShopBank") {
                return offline_cash;
            }
            for p in &n.parents {
                if let Some(id) = p.strip_prefix("activeTab")
                    && id.parse::<u32>().ok() != Some(tab)
                {
                    return false;
                }
                if let Some(id) = p.strip_prefix("tab") {
                    if let Some(id) = id.strip_suffix("_big") {
                        if id.parse::<u32>().ok() != Some(tab) {
                            return false;
                        }
                    } else if id.parse::<u32>().ok() == Some(tab) {
                        return false;
                    }
                }
            }
            n.id != "no_internet_txt"
        },
        |n| {
            Some(match n.id.as_str() {
                "header_txt" => interface::lang(scene, header, "").into(),
                "hud_capacity_txt" => format!("{used}/{max}"),
                "hud_real_money_txt" => state.resources["realMoney"].to_string(),
                "hud_play_money_txt" => state.resources["playMoney"].to_string(),
                "hud_oil_txt" => state.resources["fuel"].to_string(),
                "hud_iron_txt" => state.resources["iron"].to_string(),
                _ => String::new(),
            })
        },
        None,
    );
    v.button(root, "close_btn", o, s, Action::Close);
    for t in 1..=7 {
        v.button(
            root,
            &format!("tab{t}{}", if t == tab { "_big" } else { "" }),
            o,
            s,
            Action::ShopTab(t),
        );
    }
    let left = root.frames["scroll_side_left"];
    let right = root.frames["scroll_side_right"];
    let clip = [
        (o[0] + left[0]) * s,
        (o[1] + left[1]) * s,
        (right[0] + right[2] - left[0]) * s,
        left[3] * s,
    ];
    let mut items = state.source_shop_items(scene, tab);
    if online {
        items.retain(|item| !crate::zombies::sold_offline(item.id));
    }
    let cash_cards = if offline_cash {
        crate::bank::OFFERS.len()
    } else {
        0
    };
    let stride = 130.;
    let content = (items.len() + cash_cards) as f64 * stride;
    v.scroll_max = ((5. + content) * s - clip[2]).max(0.);
    let first = [o[0] + left[0] + 5. + 62.5 - scroll / s, o[1] + left[1] + 5.];
    if offline_cash {
        crate::interface_bank::build(
            v,
            scene,
            state,
            s,
            [first[0] + items.len() as f64 * stride, first[1]],
            stride,
            clip,
        );
    }
    for (index, item) in items.iter().enumerate() {
        let rare = crate::zombies::sold_offline(item.id);
        let locked = !rare && state.shop_locked(item);
        let maximum = item.max_count(35);
        let count = state.building_count(item.id);
        let access = state.shop_access(item).min(maximum);
        let unlock_price = if locked && count < maximum {
            item.unlock_price(count).ok().filter(|&price| price > 0)
        } else {
            None
        };
        let show_buy = count < maximum && (!locked || unlock_price.is_some());
        let o = [first[0] + index as f64 * stride, first[1]];
        if (o[0] + 62.5) * s < clip[0] || (o[0] - 62.5) * s > clip[0] + clip[2] {
            continue;
        }
        let Some(template) = c.symbols.get(if locked {
            "shop_item_locked"
        } else {
            "shop_item_normal"
        }) else {
            continue;
        };
        let mut name = scene.item_name(item.id, &item.name).to_string();
        if item.kind == "special_items"
            && let Some(i) = scene
                .progression
                .as_ref()
                .and_then(|p| p.special_items.get(&item.id))
        {
            if let Some(a) = i
                .outputs
                .iter()
                .find(|a| ["playMoney", "fuel", "iron"].contains(&a.kind.as_str()))
            {
                let key = match a.kind.as_str() {
                    "playMoney" => "#amount_playmoney",
                    "fuel" => "#amount_fuel",
                    _ => "#amount_iron",
                };
                name = crate::interface_resources::number_text(
                    interface::lang(scene, key, &i.name),
                    a.count.parse().unwrap_or(0),
                );
            } else {
                name = scene.item_name(item.id, &i.name).into()
            }
        }
        let need = item
            .next_level(count)
            .unwrap_or(item.min_level)
            .max(item.min_level);
        let locktext = if count >= maximum {
            interface::lang(scene, "#max_building_limit", "").to_string()
        } else if item.research != 0
            && !state
                .systems
                .as_ref()
                .is_some_and(|p| p.flag(&format!("Research-{}", item.research)))
        {
            interface::lang(scene, &format!("#research_{}", item.research), "").into()
        } else {
            crate::interface_resources::number_text(
                interface::lang(scene, "#NEED_LEVEL", "[1] уровень"),
                need,
            )
        };
        let building = scene
            .construction
            .as_ref()
            .and_then(|c| c.buildings.get(&item.id));
        let seconds = building.map_or(0, |b| b.seconds(count));
        let cost = building.map_or(std::borrow::Cow::Borrowed(&item.cost), |b| {
            b.cost_for(count)
        });
        let stat =
            item.kind == "units" || [1021, 1022, 1036, 3001, 3002, 3010, 3011].contains(&item.id);
        let defense = [1021, 1022, 1036].contains(&item.id);
        let wall = [3001, 3002, 3010, 3011].contains(&item.id);
        let ability = match item.ability {
            11 => "x2damage",
            10 => "knife",
            7 => "armor",
            _ => "",
        };
        let unit_stat = |key| {
            let base = item.stats.get(key).copied().unwrap_or(0);
            let value = if rare || crate::balance::mercenary(item.id) {
                state.upgraded_stat(scene, item.id, key, base)
            } else {
                base
            };
            value.to_string()
        };
        let start = v.draws.len();
        v.add(
            template,
            o,
            s,
            |n| {
                if n.parents.iter().any(|p| p == "ability") {
                    return !ability.is_empty() && n.parents.iter().any(|p| p == ability);
                }
                if n.parents.iter().any(|p| p == "weapon_icons") {
                    if !stat {
                        return false;
                    }
                    if wall {
                        return n.id.starts_with("defence_");
                    }
                    if defense && n.id.starts_with("speed_") {
                        return false;
                    }
                }
                if n.parents.iter().any(|p| p == "symbToken") {
                    return item.kind == "units";
                }
                if ["build_time_icon", "build_time_txt"].contains(&n.id.as_str()) {
                    return tab < 5 && seconds > 0 && access < 65535 && !locked;
                }
                if n.id == "count_txt" {
                    return access < 65535 && (count != 0 || access != 0);
                }
                if n.parents.iter().any(|p| p == "buy_btnLocked") {
                    return locked && !show_buy;
                }
                if n.parents.iter().any(|p| p == "buy_btn") {
                    return show_buy;
                }
                if n.id == "lock_limit_txt" {
                    return locked && count >= maximum;
                }
                if n.id == "lock_txt" {
                    return locked && count < maximum;
                }
                for (prefix, key) in [
                    ("play_money_", "playMoney"),
                    ("real_money_", "realMoney"),
                    ("oil_", "fuel"),
                    ("iron_", "iron"),
                ] {
                    if n.id.starts_with(prefix) {
                        return cost.get(key).is_some_and(|n| *n > 0);
                    }
                }
                true
            },
            |n| {
                Some(match n.id.as_str() {
                    "caption_txt" => name.clone(),
                    "count_txt" => format!("{count}/{access}"),
                    "lock_txt" | "lock_limit_txt" => locktext.clone(),
                    "build_time_txt" => crate::interface_resources::duration(scene, seconds),
                    "button_txt" => {
                        interface::lang(scene, if locked { "#unlock_btn" } else { "#btn_buy" }, "")
                            .into()
                    }
                    "btn_real_money_txt" => unlock_price.map(|price| price.to_string())?,
                    "defence_txt" => unit_stat("health"),
                    "attack_txt" => unit_stat("attack"),
                    "range_txt" => unit_stat("distance"),
                    "speed_txt" => unit_stat("speed"),
                    "token_txt" => unit_stat("population"),
                    "play_money_txt" => cost.get("playMoney").unwrap_or(&0).to_string(),
                    "real_money_txt" => cost.get("realMoney").unwrap_or(&0).to_string(),
                    "oil_txt" => cost.get("fuel").unwrap_or(&0).to_string(),
                    "iron_txt" => cost.get("iron").unwrap_or(&0).to_string(),
                    _ => String::new(),
                })
            },
            Some(clip),
        );
        for d in &mut v.draws[start..] {
            // Repeated template IDs are local to each source UIView instance.
            // Retain that identity for shared label/icon button layout.
            d.node.parents.insert(0, format!("shop_item_{}", item.id));
            if d.node.parents.iter().any(|p| p == "buy_btnLocked") {
                if d.node.kind == "image" {
                    d.grayscale = true;
                }
                if d.node.kind == "text" {
                    // This source button has a nonzero frame pivot. Its bkg
                    // already includes it; textFields are local to that frame.
                    let frame = template.buttons["buy_btnLocked"];
                    let slot = template.slots["buy_btnLocked"];
                    d.node.rect[0] += (frame[0] - slot[0]) * s;
                    d.node.rect[1] += (frame[1] - slot[1]) * s;
                }
            }
            if d.node.parents.iter().any(|p| p == "weapon_icons") {
                d.node.rect[0] += if wall {
                    37. * s
                } else if defense {
                    12. * s
                } else {
                    0.
                };
            }
        }
        // Source dynamically centers only the nonzero currencies over the buy
        // button, in playMoney/fuel/iron/realMoney order (10pxphone spacing group).
        let currencies: Vec<_> = [
            ("play_money", "playMoney"),
            ("oil", "fuel"),
            ("iron", "iron"),
            ("real_money", "realMoney"),
        ]
        .into_iter()
        .filter(|(_, k)| cost.get(*k).is_some_and(|n| *n > 0))
        .collect();
        let step = match currencies.len() {
            2 => 30.,
            3 => 25.,
            _ => 22.,
        };
        for (i, (prefix, key)) in currencies.iter().enumerate() {
            let center = o[0] + 1. - step * (currencies.len().saturating_sub(1)) as f64 * 0.5
                + step * i as f64;
            for d in &mut v.draws[start..] {
                if d.node.id == format!("{prefix}_icon") || d.node.id == format!("{prefix}_txt") {
                    d.node.rect[0] = center * s - d.node.rect[2] * 0.5;
                    if d.node.kind == "text" {
                        d.node.color = if count >= maximum {
                            0x808080
                        } else if state.resources.get(*key).copied().unwrap_or(0) < cost[*key] {
                            interface::SHORTFALL_COLOR
                        } else {
                            d.node.color
                        };
                    }
                }
            }
        }
        // Insert the original UIImage below the source lock overlay/labels.
        let r = if item.id == crate::online::SKALOV {
            [-46., 61., 92., 65.]
        } else if rare {
            [-42., 62., 84., 68.]
        } else {
            template.frames["entity_image"]
        };
        let info = &scene.textures[&item.thumbnail];
        let factor = if rare {
            (r[2] / f64::from(info.width)).min(r[3] / f64::from(info.height))
        } else {
            0.5
        };
        let (w, h) = (
            f64::from(info.width) * factor,
            f64::from(info.height) * factor,
        );
        let mut n = root.nodes[0].clone();
        n.id = format!("shop_thumb_{}", item.id);
        n.texture = item.thumbnail.clone();
        n.parents = vec![format!("shop_item_{}", item.id)];
        n.rect = [
            (o[0] + r[0] + (r[2] - w) * 0.5) * s,
            (o[1]
                + r[1]
                + (r[3] - h) * 0.5
                + if !rare && (defense || item.kind == "units") {
                    10.
                } else {
                    0.
                })
                * s,
            w * s,
            h * s,
        ];
        let at = (start..v.draws.len())
            .find(|i| {
                ["lock_icon", "count_txt", "build_time_icon", "ability"]
                    .contains(&v.draws[*i].node.id.as_str())
            })
            .unwrap_or(v.draws.len());
        v.draws.insert(
            at,
            Draw {
                node: n,
                clip: Some(clip),
                progress: 1.,
                opacity: 255,
                grayscale: locked,
            },
        );
        if crate::zombies::IDS.contains(&item.id)
            && let Some(texture) = crate::zombies::ability_texture(c)
        {
            let mut draw = v.draws[at].clone();
            let [x, y, w, h] = template.frames["ability"];
            let offset = if ability.is_empty() { 0. } else { h };
            draw.node.id = "zombie_ability".into();
            draw.node.texture = texture.into();
            draw.node.rect = [
                (o[0] + x + w / 2. - 9.) * s,
                (o[1] + y + offset) * s,
                18. * s,
                18. * s,
            ];
            v.draws.push(draw);
        }
        if show_buy {
            let begin = v.hits.len();
            v.button(
                template,
                "buy_btn",
                o,
                s,
                if locked {
                    Action::ShopUnlock(item.id)
                } else {
                    Action::ShopBuy(item.id)
                },
            );
            for h in &mut v.hits[begin..] {
                let x = h.rect[0].max(clip[0]);
                let end = (h.rect[0] + h.rect[2]).min(clip[0] + clip[2]);
                h.rect[0] = x;
                h.rect[2] = (end - x).max(0.);
            }
            v.hits.retain(|h| h.rect[2] > 0.);
        }
    }
    true
}
