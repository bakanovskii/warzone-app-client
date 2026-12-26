//! Original EnergyRefillDialog with the PC NoMoreEnergyPanel inventory actions.
use crate::{
    Camera, Scene,
    interface::{
        self, Action, Hit, View,
        inventory::{energy_texture, fit, use_button},
        pvp::{draw, label, row_text_effect, solid, texture_node},
    },
    inventory::{FULL_ENERGY, SMALL_ENERGY, SMALL_REFILL},
    production::State,
};
pub fn available(scene: &Scene) -> bool {
    scene
        .interface
        .as_ref()
        .is_some_and(|c| c.symbols.contains_key("energy_refill"))
}
pub fn hud(v: &mut View, scene: &Scene, camera: &Camera) {
    let Some(root) = scene
        .interface
        .as_ref()
        .and_then(|c| c.symbols.get("energy_refill"))
    else {
        return;
    };
    if let Some(panel) = crate::hud::panel(camera) {
        for (action, rect) in [
            (Action::Bank, [4., 0., 237., 37.]),
            (Action::Bank, [3., 40., 179., 49.]),
            (Action::Energy, [500., 29., 103., 32.]),
        ] {
            v.hits.push(Hit {
                action,
                rect: panel.rect(rect),
            });
        }
        return;
    }
    let s = crate::hud::resource_scale(camera);
    // CHUDLayer.init0xca...: both currency buttons/tapzones call
    // onIconTouchBank: -> SceneMain.onShopDisplayBank -> itemId1 (bank).
    for (key, action) in [
        ("energy", Action::Energy),
        ("real_money", Action::Bank),
        ("play_money", Action::Bank),
    ] {
        for suffix in ["tapzone", "btn"] {
            if let Some(r) = root.slots.get(&format!("hud_{key}_{suffix}")) {
                v.hits.push(Hit {
                    action,
                    rect: r.map(|n| n * s),
                });
            }
        }
    }
}
pub fn charge_button(v: &mut View, scene: &Scene, camera: &Camera, state: &State, now: i64) {
    if let Some(panel) = crate::hud::panel(camera)
        && state.energy(scene, now) <= 2
    {
        v.hits.push(Hit {
            action: Action::Energy,
            rect: panel.charge_rect(),
        });
    }
}
pub fn price(scene: &Scene) -> i64 {
    scene
        .progression
        .as_ref()
        .and_then(|p| p.special_items.get(&FULL_ENERGY))
        .and_then(|i| i.cost.get("realMoney"))
        .copied()
        .unwrap_or(1)
}
pub fn full_message(scene: &Scene) -> String {
    interface::lang(scene, "#recharge_full_energy", "У тебя полная энергия!").into()
}
pub fn build(v: &mut View, scene: &Scene, state: &State, camera: &Camera, now: i64) -> Option<()> {
    let root = scene.interface.as_ref()?.symbols.get("energy_refill")?;
    let scale = crate::hud::scale(camera);
    let o = [
        (camera.width as f64 / scale - root.size[0]) / 2.,
        (camera.height as f64 / scale - root.size[1]) / 2.,
    ];
    v.hits.clear();
    v.blocks.clear();
    v.modal = true;
    v.popup_shade(root.nodes.first()?, camera);
    let energy = state.energy(scene, now);
    let seconds = state.energy_next_seconds(scene, now);
    let battle = state.mission.is_some() && !state.mission_paused();
    let mut origin = o;
    let mut controls = None;
    if battle {
        // Keep the original frame and button groups. Expand the paper vertically
        // for the two inventory cards, leaving space for the separate cash action.
        let mut panel = root.clone();
        let delta = 72.;
        origin[1] -= (delta + 12.) * 0.5;
        panel.nodes.first_mut()?.rect[3] += delta + 12.;
        for node in &mut panel.nodes {
            let Some(group) = node.parents.first() else {
                continue;
            };
            let dx = match group.as_str() {
                "refill_btn" => -13.,
                "wait_btn" => 0.,
                _ => continue,
            };
            node.rect[0] += dx;
            node.rect[1] += delta;
            if group == "wait_btn" {
                node.rect[2] += 13.;
            }
        }
        let buy = panel.buttons.get_mut("refill_btn")?;
        buy[0] -= 13.;
        buy[1] += delta;
        let wait = panel.buttons.get_mut("wait_btn")?;
        wait[1] += delta;
        wait[2] += 13.;
        controls = Some(panel);
    }
    let root = controls.as_ref().unwrap_or(root);
    let o = origin;
    let first = v.draws.len();
    v.add(
        root,
        o,
        scale,
        |n| !battle || (n.id != "refill_hint_txt" && n.rect[2..] != [57., 102.]),
        |n| {
            Some(match n.id.as_str() {
                "refill_hint_txt" if energy > state.max_energy(scene)/10 => match state.language_id() {
                    1 => "Хочешь восстановить энергию до полного запаса сейчас или подождать, пока она восстановится сама?".into(),
                    2 => "现在恢复全部能量，还是等待自动恢复？".into(),
                    _ => "Restore your energy to full now, or wait for it to recover?".into(),
                },
                "refill_hint_txt" => interface::lang(
                    scene,
                    if energy < 1 {
                        "#refill_hint_txt"
                    } else {
                        "#refill_hint_txt2"
                    },
                    "",
                )
                .into(),
                "refill_text" => interface::lang(scene, "#refill_for", "").into(),
                "refill_value" => price(scene).to_string(),
                "wait_timer_txt" => format!(
                    "{} {}:{:02}",
                    interface::lang(scene, "#wait", ""),
                    seconds / 60,
                    seconds % 60
                ),
                _ => String::new(),
            })
        },
        None,
    );
    // EnergyRefillDialog.init0x17907e/0x17910c: Russian phone hint shifts up10pt.
    if !battle && state.language_id() == 1 {
        for d in &mut v.draws[first..] {
            if d.node.id == "refill_hint_txt" {
                d.node.rect[1] -= 10. * scale;
            }
        }
    }
    let paid = !battle || can_buy(scene, state, now);
    if battle {
        if !paid {
            for d in &mut v.draws[first..] {
                if d.node.parents.first().is_some_and(|id| id == "refill_btn") {
                    d.grayscale = true;
                }
            }
        }
        cards(v, scene, state, now, o, scale);
    }
    if paid {
        v.button(root, "refill_btn", o, scale, Action::EnergyBuy);
    }
    v.button(root, "wait_btn", o, scale, Action::EnergyWait);
    v.button(root, "close_btn", o, scale, Action::EnergyWait);
    Some(())
}

fn active(scene: &Scene, state: &State, now: i64) -> bool {
    state
        .mission
        .as_ref()
        .is_some_and(|m| m.battle.result.is_none() && m.battle.tutorial.is_none())
        && !state.mission_paused()
        && crate::story::current(scene, state).is_none()
        && crate::interface_mission_resume::remaining(state, now) != Some(0)
        && state.energy(scene, now) < state.max_energy(scene)
}

pub fn can_buy(scene: &Scene, state: &State, now: i64) -> bool {
    active(scene, state, now)
        && scene
            .progression
            .as_ref()
            .and_then(|p| p.special_items.get(&FULL_ENERGY))
            .is_some_and(|i| {
                !i.outputs.is_empty()
                    && i.cost.len() == 1
                    && i.cost
                        .get("realMoney")
                        .is_some_and(|&n| n >= 0 && n <= state.resources["realMoney"])
            })
}

pub fn can_use(scene: &Scene, state: &State, now: i64, item: u32) -> bool {
    matches!(item, SMALL_ENERGY | FULL_ENERGY)
        && state
            .inventory
            .get(&item.to_string())
            .is_some_and(|&n| n > 0)
        && active(scene, state, now)
}

fn cards(v: &mut View, scene: &Scene, state: &State, now: i64, [left, top]: [f64; 2], scale: f64) {
    let lang = state.language_id();
    let text = |ru, en, zh| match lang {
        1 => ru,
        2 => zh,
        _ => en,
    };
    let title = text("Пополнить энергию", "Refill energy", "补充能量");
    let mut header = label(
        "refill_title",
        title.into(),
        [left + 32., top + 22., 266., 25.],
        21.,
        0x63502a,
        "center",
    );
    header.font_family = "a_DomIno BoldItalic".into();
    header.shadow = Some(row_text_effect(0xffffff, 1., 0.5, 1.));
    draw(v, header, scale, None);
    let line = |v: &mut View, id: &str, value: String, rect, size, color| {
        let mut node = label(id, value, rect, size, color, "center");
        node.font_family = "Candara".into();
        draw(v, node, scale, None);
    };
    let cans: Vec<_> = [SMALL_ENERGY, FULL_ENERGY]
        .into_iter()
        .filter(|&id| can_use(scene, state, now, id))
        .collect();
    if cans.is_empty() {
        if let Some(texture) = energy_texture(scene, "energy_full")
            && let Some(n) = texture_node(
                scene,
                "refill_jar",
                texture.clone(),
                fit(scene, texture, [left + 39., top + 53., 58., 84.]),
            )
        {
            draw(v, n, scale, None);
        }
        let empty = if active(scene, state, now) {
            text("Банки закончились", "No energy cans left", "没有能量罐")
        } else {
            text(
                "Пополнение недоступно",
                "Refill unavailable",
                "无法补充能量",
            )
        };
        line(
            v,
            "empty_cans",
            empty.into(),
            [left + 97., top + 68., 209., 22.],
            16.,
            0x684729,
        );
        line(
            v,
            "energy_level",
            format!("{} / {}", state.energy(scene, now), state.max_energy(scene)),
            [left + 97., top + 98., 209., 21.],
            17.,
            0x546802,
        );
    }
    let missing = state.max_energy(scene) - state.energy(scene, now);
    let bolt = scene.hud.as_ref().and_then(|hud| {
        hud.nodes
            .iter()
            .find(|n| n.kind == "image" && n.rect[2..] == [21., 27.])
    });
    for (i, &id) in cans.iter().enumerate() {
        let x = left
            + if cans.len() == 1 {
                93.
            } else {
                17. + 152. * i as f64
            };
        let y = top + 48.;
        let small = id == SMALL_ENERGY;
        let key = if small { "energy_small" } else { "energy_full" };
        let gain = if small {
            missing.min(SMALL_REFILL)
        } else {
            missing
        };
        for (inset, color) in [(0., 0xbcab84), (1., 0xf7efd9)] {
            draw(
                v,
                solid(
                    "can_card",
                    [x + inset, y + inset, 144. - 2. * inset, 98. - 2. * inset],
                    color,
                ),
                scale,
                None,
            );
        }
        if let Some(t) = energy_texture(scene, key)
            && let Some(n) = texture_node(
                scene,
                key,
                t.clone(),
                fit(scene, t, [x + 6., y + 4., 46., 55.]),
            )
        {
            draw(v, n, scale, None);
        }
        line(
            v,
            "can_effect",
            format!("+{gain}"),
            [x + 53., y + 9., 64., 22.],
            18.,
            0x546802,
        );
        if let Some(icon) = bolt
            && let Some(n) = texture_node(
                scene,
                "can_bolt",
                icon.texture.clone(),
                [x + 105., y + 5., 23., 29.],
            )
        {
            draw(v, n, scale, None);
        }
        let count = state.inventory[&id.to_string()];
        let stock = text("В запасе", "In stock", "库存");
        line(
            v,
            "can_count",
            format!("{stock} ×{count}"),
            [x + 48., y + 33., 92., 19.],
            13.,
            0x705834,
        );
        let rect = [x + 7., y + 60., 130., 33.];
        use_button(v, scene, state, rect, scale, false);
        v.hits.push(Hit {
            action: Action::UseEnergyCan(id),
            rect: rect.map(|d| d * scale),
        });
    }
    let cost = price(scene);
    let shortage = cost - state.resources["realMoney"];
    let caption = if shortage > 0 {
        match lang {
            1 => format!("Не хватает банкнот — {shortage}"),
            2 => format!("还差 {shortage} 钞票"),
            _ => format!("Banknotes needed: {shortage}"),
        }
    } else {
        match lang {
            1 => format!("Полный запас за {cost} банкнот или +1 бесплатно"),
            2 => format!("花费 {cost} 钞票补满能量，或免费恢复 +1"),
            _ => format!("Full energy for {cost} banknotes or +1 for free"),
        }
    };
    line(
        v,
        "refill_hint_txt",
        caption,
        [left + 13., top + 154., 304., 21.],
        13.,
        if shortage > 0 { 0xa52e13 } else { 0x765c32 },
    );
}
