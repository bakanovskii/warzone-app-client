//! BattlePlaceUnitsPanel and BattleUnitItemRender from the OK client.
//! The stage was 760 points wide. Keep its five cells, the separate
//! opponent preview and the original bottom edge anchor. Tutorials use IPA.
use super::*;
use crate::interface::pvp::{draw, label, panel_node, row_button_text, row_text_effect};

const STEP: f64 = 113.;
const COLUMNS: usize = 5;

pub fn png(texture: &str) -> Option<&'static [u8]> {
    macro_rules! layer {
        ($name:literal) => {
            include_bytes!(concat!(env!("WARZONE_PLACEMENT_ART"), "/", $name, ".png")).as_slice()
        };
    }
    Some(match texture.strip_prefix("ok:place:")? {
        "menu" => layer!("77"),
        "ground" => layer!("14"),
        "blank" => layer!("9"),
        "scout" => layer!("scout"),
        "well" => layer!("well"),
        "home" => layer!("49"),
        "reset" => layer!("61"),
        "review" | "medallion" => layer!("review"),
        "officer" => layer!("officer"),
        "visit" => layer!("visit"),
        "crate" => layer!("crate"),
        "victory-star" => layer!("victory-star"),
        "empty-star" => layer!("empty-star"),
        "binocular" => layer!("binocular"),
        "attack_btn" => layer!("65"),
        "previous" => layer!("71"),
        "first" => layer!("74"),
        "next_enemy" => layer!("83"),
        "badge" => layer!("95"),
        "honor" => layer!("honor"),
        "gold" => layer!("playMoney"),
        "oil" => layer!("fuel"),
        "iron" => layer!("iron"),
        "tip" => layer!("stat60"),
        "attack" => layer!("stat16"),
        "health" => layer!("stat78"),
        "range" => layer!("stat82"),
        "speed" => layer!("stat84"),
        _ => return None,
    })
}

pub(super) fn scale(camera: &Camera) -> f64 {
    // Use the display density for HiDPI screens. Physical coordinates
    // are shared between the renderer, scrolling and hit testing.
    (camera.width as f64 / 760.)
        .min(camera.height as f64 / 405.)
        .min(1.7 * crate::browser::display_density())
}

fn image(v: &mut View, id: &str, key: &str, rect: [f64; 4], s: f64) {
    let mut node = panel_node(id, rect, "image");
    node.texture = format!("ok:place:{key}");
    draw(v, node, s, None);
}

fn caption(v: &mut View, id: &str, text: &str, rect: [f64; 4], size: f64, s: f64) {
    let fit = size.min(rect[2] / (text.chars().count().max(1) as f64 * 0.49));
    let n = label(id, text.into(), rect, fit, 0xffffff, "center");
    draw(v, row_button_text(n, 1., 0x302517), s, None);
}

fn population(scene: &Scene, state: &State, id: u32) -> i64 {
    let base = scene
        .workshop
        .as_ref()
        .and_then(|w| w.population.get(&id))
        .copied()
        .unwrap_or(0);
    state.upgraded_stat(scene, id, "population", base)
}

pub(super) fn sort(scene: &Scene, state: &State, ids: &mut [u32]) {
    let b = &state.mission.as_ref().unwrap().battle;
    let Some(c) = scene.combat.as_ref() else {
        return;
    };
    // Sort once by the starting stock. Deploying a unit must not move its
    // slot under the pointer while placing multiple copies.
    ids.sort_by_cached_key(|&id| {
        (
            c.defs.get(&id).is_some_and(|d| d.heavy),
            population(scene, state, id),
            std::cmp::Reverse(b.roster.iter().filter(|u| u.type_id == id).count()),
        )
    });
}

// The two SWF symbols share their menu anchors. Leave the round controls
// separate from the plate so the renderer can light only the pressed one.
struct Dock {
    x: f64,
    bottom: f64,
    scale: f64,
}

impl Dock {
    fn new(camera: &Camera) -> Self {
        let scale = scale(camera);
        Self {
            x: (camera.width as f64 / scale - 760.) * 0.5 + 5.,
            bottom: (camera.height as f64 + 1.) / scale,
            scale,
        }
    }
    fn rect(&self, x: f64, y: f64, w: f64, h: f64) -> [f64; 4] {
        [self.x + x, self.bottom + y, w, h]
    }
    fn hit(&self, v: &mut View, action: Action, rect: [f64; 4]) {
        v.hits.push(Hit {
            action,
            rect: rect.map(|z| z * self.scale),
        });
    }
    fn button(&self, v: &mut View, key: &str, rect: [f64; 4]) {
        image(v, key, key, rect, self.scale);
        v.draws
            .last_mut()
            .unwrap()
            .node
            .parents
            .push("source_button_background".into());
    }
    fn menu(&self, v: &mut View, ru: bool, preview: bool) {
        let rect = |x, y, w, h| self.rect(x, y, w, h);
        let s = self.scale;
        // The circular trim extends two points below the plate in the SWF.
        // Anchor the plate itself at the viewport bottom, as in the client.
        if preview {
            image(v, "scout_menu", "scout", rect(0., -112., 745., 114.), s);
        } else {
            image(v, "placement_menu", "menu", rect(0., -124., 745., 126.), s);
        }
        v.blocks.push(rect(0., -74., 745., 74.).map(|z| z * s));
        v.blocks.push(rect(614., -112., 131., 112.).map(|z| z * s));
        // Both versions place sprite 36 at (613.85, -112) after
        // bottom alignment. Match the centres of its three cutouts.
        self.button(v, "home", rect(691.8, -44.3, 52.5, 36.3));
        self.button(v, "attack_btn", rect(625.85, -78., 68., 68.));
        let attack = match (ru, preview) {
            (true, true) => msg!(placement.attack, ru),
            (false, true) => msg!(placement.attack, en),
            (true, false) => msg!(placement.fight, ru),
            (false, false) => msg!(placement.fight, en),
        };
        caption(
            v,
            "battlestart_txt",
            attack,
            rect(625.85, -54., 68., 24.),
            15.8,
            s,
        );
        self.hit(v, Action::Primary, rect(620., -82., 74., 80.));
        self.hit(v, Action::Close, rect(694., -52., 55., 51.));
    }
}

// GlobalPvpEnemyPreviewPanel populates sprite 120 before opening sprite 77.
pub(super) fn scout(scene: &Scene, state: &State, camera: &Camera) -> Option<View> {
    let session = state.mission.as_ref()?;
    let b = &session.battle;
    let combat = scene.combat.as_ref()?;
    let opponent = combat.missions.get(&b.mission)?.opponent.as_ref()?;
    let [gold, oil, iron] = b.pvp.as_ref()?.totals();
    let honor = b.pvp_honor_terms(combat)?[3].max(0);
    let price = crate::pvp::match_price(state.resources["level"]).unwrap_or_default();
    let ru = state.language_id() == 1;
    let mut v = View::default();
    let dock = Dock::new(camera);
    let s = dock.scale;
    let rect = |x, y, w, h| dock.rect(x, y, w, h);
    dock.menu(&mut v, ru, true);
    let ui = scene.interface.as_ref()?;
    let symbols = &ui.symbols;
    let mut face = panel_node("scout_avatar", rect(15., -61., 50., 50.), "image");
    face.texture = symbols
        .get("pvp_enemy")?
        .nodes
        .iter()
        .find(|n| n.kind == "image")?
        .texture
        .clone();
    face.source = Some([16, 14, 168, 168]);
    draw(&mut v, face, s, None);
    // The star overlaps the lower left of the loaded avatar.
    image(
        &mut v,
        "scout_badge",
        "badge",
        rect(4.37, -26.87, 26.3, 27.8),
        s,
    );
    let mut level = label(
        "level_txt",
        opponent.level.to_string(),
        rect(2.5, -21.6, 26., 19.09),
        13. * 0.8636,
        0x3f3f1f,
        "center",
    );
    // BattlePlaceUnitsPanel, level_txt (96). The renderer starts at the
    // ascender, so include the Flash text field's two-point top inset.
    level.letter_spacing = -0.8636 * s;
    level.glow = Some(row_text_effect(0xffffcc, 10., 1.4 * 0.8636, 0.));
    draw(&mut v, level, s, None);
    // Rank is based on the defender's lifetime glory, never on this raid's stake.
    // Older snapshots omit it. The badge is artwork, not a clickable profile.
    if let Some(glory) = opponent.lifetime_honor {
        let (rank, grade) = interface::friends::military_rank(glory);
        for (symbol, id, bounds) in [
            (
                format!("pvp_rank_{rank}"),
                "scout_rank",
                rect(46., -28.75, 31., 25.5),
            ),
            (
                format!("pvp_rank_grade_{grade}"),
                "scout_grade",
                rect(70., -19.5, 11., 17.5),
            ),
        ] {
            if let Some(badge) = symbols.get(&symbol)
                && let Some(base) = badge.nodes.first()
            {
                let [bx, by, bw, bh] = base.rect;
                let [left, top, width, height] = bounds;
                for piece in &badge.nodes {
                    let [x, y, w, h] = piece.rect;
                    let mut n = piece.clone();
                    n.id = id.into();
                    n.rect = [
                        left + (x - bx) * width / bw,
                        top + (y - by) * height / bh,
                        w * width / bw,
                        h * height / bh,
                    ];
                    draw(&mut v, n, s, None);
                }
            }
        }
    }
    let name = label(
        "user_name",
        opponent.name.clone(),
        rect(78., -50., 190., 25.),
        18.8_f64.min(360. / opponent.name.chars().count().max(1) as f64),
        0xffdc2f,
        "center",
    );
    draw(&mut v, row_button_text(name, 1., 0x302517), s, None);
    // Count fixed experience drops from intact buildings, not random movement
    // bonuses. The two material rolls are decided only on destruction.
    let mut xp = 0i64;
    let mut materials = [false; 2];
    if let Some(raid) = &combat.pvp {
        for u in b.units.iter().filter(|u| u.kind == "building" && u.hp > 0) {
            for drop in raid.destroy.get(&u.id).into_iter().flatten() {
                match (drop.kind.as_str(), drop.item_id) {
                    ("experience", _) if drop.probability == 100 => xp += i64::from(drop.count),
                    ("item", 4807) if drop.probability > 0 => materials[0] = true,
                    ("item", 4808) if drop.probability > 0 => materials[1] = true,
                    _ => {}
                }
            }
        }
    }
    let title = if [gold, oil, iron].iter().any(|&n| n > 0) || xp > 0 || materials.contains(&true) {
        msg!(placement.enemy_resources; state.language_id())
    } else {
        msg!(placement.no_resources; state.language_id())
    };
    let header = label(
        "resources_title",
        title.into(),
        rect(287., -69.25, 319., 18.),
        14.7,
        0xf6e5bb,
        "center",
    );
    draw(&mut v, row_button_text(header, 1., 0x302517), s, None);

    // All seven wells use the same diameter. The sprites have different
    // transparent margins, including a wider left margin on the glory icon.
    let values = [honor, i64::from(gold), xp, i64::from(oil), i64::from(iron)];
    let mut left = 446.5 - (7. * 40. + 6. * 4. + 11.) / 2.;
    for (i, (key, id, w, h)) in [
        ("honor", "honor_icon", 35., 34.),
        ("gold", "money_icon", 28., 25.),
        ("badge", "scout_xp", 28., 29.),
        ("oil", "oil_icon", 22., 29.),
        ("iron", "iron_icon", 34., 34.),
        ("", "scout_iridium", 40., 39.25),
        ("", "scout_technology", 45., 34.14),
    ]
    .into_iter()
    .enumerate()
    {
        let cell = if key == "gold" { 51. } else { 40. };
        let center = left + cell / 2.;
        image(
            &mut v,
            "scout_slot",
            "well",
            rect(center - 20., -50., 40., 40.),
            s,
        );
        let x = center - w / 2. - if key == "honor" { 1.4 } else { 0. };
        let bounds = rect(x, -31.5 - h / 2., w, h);
        let amount = if let Some(&value) = values.get(i) {
            image(&mut v, id, key, bounds, s);
            crate::hud::grouped(value)
        } else {
            let item = i - values.len();
            if let Some(icon) = ui
                .item_icons
                .get(&[4807, 4808][item])
                .and_then(|a| a.nodes.first())
            {
                let mut n = icon.clone();
                n.id = id.into();
                n.rect = bounds;
                draw(&mut v, n, s, None);
            }
            if materials[item] { "?" } else { "0" }.into()
        };
        caption(
            &mut v,
            "scout_amount",
            &amount,
            rect(left, -21., cell, 18.),
            17.,
            s,
        );
        left += cell + 4.;
    }
    dock.button(&mut v, "next_enemy", rect(691.35, -104.5, 45., 45.));
    // Changing the opponent costs coins in this game. Always expose the
    // price before the player taps the original arrow.
    caption(
        &mut v,
        "next_opponentFind",
        msg!(placement.change, if ru),
        rect(682.85, -86., 62., 15.),
        13.,
        s,
    );
    let price = price.to_string();
    let width = 7. * price.len() as f64;
    let start = 713.85 - (16. + width) / 2.;
    image(
        &mut v,
        "scout_cost_icon",
        "gold",
        rect(start, -72., 14., 12.52),
        s,
    );
    caption(
        &mut v,
        "play_moneyPrice",
        &price,
        rect(start + 16., -73., width, 16.),
        13.,
        s,
    );
    dock.hit(&mut v, Action::NextOpponent, rect(684., -112., 60., 60.));
    Some(v)
}

pub(super) fn panel(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    scroll: f64,
    pointer: Option<DeploymentPointer>,
) {
    let b = &state.mission.as_ref().unwrap().battle;
    let dock = Dock::new(camera);
    let s = dock.scale;
    let x = dock.x - 5.;
    // The plate bleeds one device pixel below the screen. Card hits stay inside it.
    let y = camera.height as f64 / s - 133.;
    let at = |dx, dy, w, h| [x + dx, y + dy, w, h];
    let ru = state.language_id() == 1;
    dock.menu(v, ru, false);
    dock.button(v, "reset", dock.rect(691.35, -112.2, 44.33, 52.));
    caption(
        v,
        "place_again_top",
        msg!(placement.reset, if ru),
        dock.rect(682., -83., 64., 14.),
        12.,
        s,
    );
    caption(
        v,
        "place_again_bottom",
        msg!(placement.units, if ru),
        dock.rect(682., -72., 64., 14.),
        12.,
        s,
    );
    dock.hit(v, Action::ResetDeployment, dock.rect(684., -112., 60., 60.));
    if b.mission == crate::online::RAID
        && b.tutorial.is_none()
        && scene
            .combat
            .as_ref()
            .and_then(|c| c.missions.get(&b.mission))
            .and_then(|m| m.opponent.as_ref())
            .is_some_and(|o| o.recovery.is_none())
    {
        // Original round socket from the deployment strip and the map binoculars.
        dock.button(v, "review", dock.rect(618., -130., 56., 56.));
        image(
            v,
            "review_icon",
            "binocular",
            dock.rect(630., -117.5, 32., 20.3),
            s,
        );
        caption(
            v,
            "review_label",
            msg!(placement.scout, if ru),
            dock.rect(620., -100.5, 52., 15.),
            11.6,
            s,
        );
        dock.hit(v, Action::ScoutOpponent, dock.rect(618., -130., 56., 56.));
    }
    let ids = types(scene, state);
    let last = ids.len().saturating_sub(COLUMNS);
    v.scroll_max = last as f64 * STEP * s;
    let first = (scroll / (STEP * s)).round().clamp(0., last as f64) as usize;
    for (dir, l, t) in [
        (-1_i32, 18., -47.),
        (-2, 18., -23.),
        (1, 601., -47.),
        (2, 601., -23.),
    ] {
        let enabled = if dir < 0 { first > 0 } else { first < last };
        let key = if dir.abs() == 1 { "previous" } else { "first" };
        dock.button(v, key, dock.rect(l - 10., t - 10., 20., 20.));
        let button = v.draws.last_mut().unwrap();
        button.node.flip_x = dir > 0;
        if enabled {
            dock.hit(
                v,
                Action::ScrollDeployment(dir as i8),
                dock.rect(l - 11.5, t - 11.5, 23., 23.),
            );
        } else {
            button.opacity = 120;
        }
    }
    for i in 0..COLUMNS {
        let left = 32. + STEP * i as f64;
        let index = first + i;
        let Some(&id) = ids.get(index) else {
            image(v, "empty_slot", "blank", at(left, 55., 114., 79.), s);
            continue;
        };
        let count = b.available(id);
        let slot = at(left, 9., 113., 123.);
        let rect = slot.map(|z| z * s);
        v.deployment_slots.push((id, rect));
        v.blocks.push(rect);
        if count > 0 {
            dock.hit(v, Action::Choose(index), slot)
        }
        let start = v.draws.len();
        let mut target = at(left - 2., 5., 117., 104.);
        // Skalov is a stack of world sprites. Align the original shadow
        // anchor to the new platform rather than scaling the phone frame.
        if id == crate::online::SKALOV {
            let frame = &scene.interface.as_ref().unwrap().symbols["deployment_card"].frames;
            let ground = frame["thumbnail_place_ground"];
            let thumb = frame["thumbnail_place"];
            for (axis, center) in [x + left + 56.5, y + 91.].into_iter().enumerate() {
                target[axis] = center
                    - (ground[axis] + ground[axis + 2] * 0.5 - thumb[axis]) * target[2] / thumb[2];
            }
        }
        image(
            v,
            "thumbnail_place_ground",
            "ground",
            at(left, 51.5, 113., 79.),
            s,
        );
        let active = matches!(pointer, Some(DeploymentPointer::Click(k,_)|DeploymentPointer::Drag(k,_)) if k==id);
        thumbnail(
            v,
            scene,
            state,
            id,
            target.map(|z| z * s),
            Thumbnail::Card {
                clip: None,
                opacity: if active { 175 } else { 255 },
            },
        );
        for d in &mut v.draws[start..] {
            d.grayscale = count == 0 || active;
            d.node.parents.push(format!("deployment_slot_{index}"));
        }
        let name = interface::lang(scene, &format!("#item_{id}_name"), "");
        caption(v, "unit_name", name, at(left, 106., 113., 22.), 13., s);
        caption(
            v,
            "unit_counter",
            &count.to_string(),
            at(left + 89., 83., 26., 24.),
            18.,
            s,
        );
    }
}

pub(super) fn tooltip(v: &mut View, scene: &Scene, state: &State, camera: &Camera, index: usize) {
    let Some(&id) = types(scene, state).get(index) else {
        return;
    };
    let Some(def) = state.mission_player_definition(scene, id) else {
        return;
    };
    let Some(h) = v.hits.iter().find(|h| h.action == Action::Choose(index)) else {
        return;
    };
    // SpawnTooltipPanel requests 205 stage points. Give the tooltip its
    // own scale on short landscape screens: a finger rests on the unit.
    let s = scale(camera)
        .max(1.05 * crate::browser::display_density())
        .min(camera.width as f64 / 213.)
        .min(h.rect[1] / 137.);
    let x = ((h.rect[0] + h.rect[2] / 2.) / s - 102.5).clamp(3., camera.width as f64 / s - 208.);
    let ui = scene.interface.as_ref().unwrap();
    // A unit's base ability and its additional skill are independent.
    // In particular, piercing shot does not replace the ST-105's armour.
    let base = match def.ability {
        10 => Some(("knife", "#ability_10", "")),
        11 => Some(("x2damage", "#ability_2", "")),
        7 => Some(("armor", "#ability_7", "")),
        _ => None,
    };
    let vehicle = crate::interface_unit_health::vehicle_skill(id).filter(|_| {
        state
            .mission
            .as_ref()
            .is_some_and(|m| m.battle.vehicle_skills)
    });
    let mut skills = Vec::with_capacity(2);
    for (name, key, fallback) in base.into_iter().chain(vehicle) {
        if let Some(icon) = ui
            .symbols
            .get(&format!("unit_ability_{name}"))
            .and_then(|symbol| symbol.nodes.first())
        {
            skills.push((icon.texture.as_str(), interface::lang(scene, key, fallback)));
        }
    }
    if crate::zombies::IDS.contains(&id)
        && let Some(texture) = crate::zombies::ability_texture(ui)
    {
        skills.push((
            texture,
            interface::lang(scene, "#ability_zombie", crate::zombies::ABILITY),
        ));
    }
    let height = 82. + 24. * skills.len() as f64;
    let y = h.rect[1] / s - height - 4.;
    // The exported tooltip contains an empty title margin above the rim.
    // Preserve the height of the top border and arrow by slicing vertically.
    let bytes = png("ok:place:tip").unwrap();
    let density = u32::from_be_bytes(bytes[16..20].try_into().unwrap()) / 304;
    for (sy, sh, dy, dh) in [
        (19, 12, 0., 12.),
        (31, 275, 12., height - 33.),
        (306, 21, height - 21., 21.),
    ] {
        // Snap shared edges once. SDL truncates position and height
        // independently and would otherwise leave a one-pixel seam.
        let top = ((y + dy) * s).round();
        let bottom = ((y + dy + dh) * s).round();
        image(
            v,
            "placement_tip",
            "tip",
            [(x * s).round(), top, (205. * s).round(), bottom - top],
            1.,
        );
        v.draws.last_mut().unwrap().node.source =
            Some([0, sy * density, 304 * density, sh * density]);
    }
    for (row, (texture, text)) in skills.iter().enumerate() {
        let top = y + 67. + 24. * row as f64;
        if let Some(icon) = crate::interface_pvp::texture_node(
            scene,
            "placement_skill",
            (*texture).into(),
            [x + 12., top, 22., 22.],
        ) {
            draw(v, icon, s, None);
        }
        let desc = label(
            "placement_skill_text",
            text.split_whitespace().collect::<Vec<_>>().join(" "),
            [x + 38., top, 158., 22.],
            13.,
            0xffecbd,
            "center",
        );
        draw(v, desc, s, None);
    }
    let name = interface::lang(scene, &format!("#item_{id}_name"), "");
    let title = label(
        "placement_tip_name",
        name.into(),
        [x + 4., y + 4., 197., 23.],
        17.,
        0xffdf36,
        "center",
    );
    draw(v, row_button_text(title, 1., 0x453921), s, None);
    // Visual order in 007 (sprite 91 in 2013, sprite 90 in 2014).
    // The ActionScript assignment order differs from the left-to-right order.
    for (i, (key, val, w, height)) in [
        ("health", def.health, 25., 26.),
        ("attack", def.attack, 27., 26.),
        ("range", def.distance, 40., 26.),
        ("speed", def.speed, 35., 30.),
    ]
    .into_iter()
    .enumerate()
    {
        let center = x + 27. + 47. * i as f64;
        image(
            v,
            "placement_stat",
            key,
            [center - w / 2., y + 41. - height / 2., w, height],
            s,
        );
        caption(
            v,
            "placement_value",
            &val.to_string(),
            [center - 9., y + 44., 42., 22.],
            17.,
            s,
        );
    }
}
