//! Retained original interface geometry shared by rendering and hit testing.
//! Layout nodes come from the application, not native debug panel coordinates.

#[cfg(feature = "ui")]
pub mod achievements;
#[cfg(feature = "ui")]
pub mod bank;
#[cfg(feature = "ui")]
pub mod battle;
pub mod campaign;
#[cfg(feature = "ui")]
pub mod decisions;
#[cfg(feature = "ui")]
pub mod energy;
#[cfg(feature = "ui")]
pub mod friends;
#[cfg(feature = "ui")]
pub mod hospital;
pub mod hud;
#[cfg(feature = "ui")]
pub(crate) mod hud_counter;
#[cfg(feature = "ui")]
pub mod inventory;
#[cfg(feature = "ui")]
pub(crate) mod lab;
#[cfg(feature = "ui")]
pub mod land;
#[cfg(feature = "ui")]
pub mod leagues;
#[cfg(feature = "ui")]
pub mod levelup;
#[cfg(feature = "ui")]
pub mod mid;
pub mod mission_resume;
#[cfg(feature = "ui")]
pub mod motion;
#[cfg(feature = "ui")]
pub mod officer;
pub(crate) mod primitives;
#[cfg(feature = "ui")]
pub mod production_dialogs;
#[cfg(feature = "ui")]
pub mod pvp;
pub mod quest_badges;
#[cfg(feature = "ui")]
pub mod resources;
#[cfg(feature = "ui")]
pub mod result;
#[cfg(feature = "ui")]
pub mod sale;
#[cfg(feature = "ui")]
pub mod scroll_motion;
#[cfg(feature = "ui")]
pub mod shop;
#[cfg(feature = "ui")]
pub mod shortfall;
#[cfg(feature = "ui")]
pub mod story;
#[cfg(feature = "ui")]
pub mod text;
pub mod unit_health;
#[cfg(feature = "ui")]
pub mod upgrades;
#[cfg(feature = "ui")]
pub mod windows;

#[cfg(feature = "ui")]
use crate::production::State;
use crate::{Camera, Scene};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(feature = "ui")]
pub(crate) const SHORTFALL_COLOR: u32 = 0xff0000;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Node {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<[u32; 4]>,
    pub id: String,
    pub group: String,
    pub kind: String,
    pub rect: [f64; 4],
    #[serde(default)]
    pub rotation: f64,
    pub texture: String,
    pub text: String,
    pub font_family: String,
    pub font_size: f64,
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip_x: bool,
    pub align: String,
    pub line_height: f64,
    pub multiline: bool,
    pub color: u32,
    #[serde(default)]
    pub parents: Vec<String>,
    #[serde(default)]
    pub letter_spacing: f64,
    #[serde(default)]
    pub shadow: Option<TextEffect>,
    #[serde(default)]
    pub glow: Option<TextEffect>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TextEffect {
    pub color: u32,
    pub alpha: f64,
    pub strength: f64,
    #[serde(rename = "blurX")]
    pub blur_x: f64,
    #[serde(rename = "blurY")]
    pub blur_y: f64,
    #[serde(default, rename = "offsetX")]
    pub offset_x: f64,
    #[serde(default, rename = "offsetY")]
    pub offset_y: f64,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Symbol {
    pub size: [f64; 2],
    pub nodes: Vec<Node>,
    pub buttons: BTreeMap<String, [f64; 4]>,
    #[serde(default)]
    pub slots: BTreeMap<String, [f64; 4]>,
    #[serde(default)]
    pub frames: BTreeMap<String, [f64; 4]>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub mid: Option<[String; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quest_marks: Option<quest_badges::Marks>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub production_dialogs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ready_marks: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inventory_art: BTreeMap<String, String>,
    pub symbols: BTreeMap<String, Symbol>,
    pub item_icons: BTreeMap<u32, Symbol>,
    #[serde(default)]
    pub unit_thumbs: BTreeMap<u32, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shop_unit_thumbs: BTreeMap<u32, String>,
    #[serde(default)]
    pub building_thumbs: BTreeMap<u32, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub enemy_building_thumbs: BTreeMap<u32, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_rings: Option<crate::battle_selection::RingTextures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expansion_borders: Option<[String; 12]>,
    #[serde(default)]
    pub resource_icons: BTreeMap<u32, String>,
    #[serde(default)]
    pub work_icons: BTreeMap<u32, Symbol>,
    #[serde(default)]
    pub quest_icons: BTreeMap<u32, String>,
    #[serde(default)]
    pub quest_symbols: BTreeMap<String, Symbol>,
    #[serde(default)]
    pub exercise_icons: BTreeMap<String, Symbol>,
}
impl Config {
    pub fn validate(&self, scene: &Scene) -> Result<(), String> {
        if let Some(marks) = &self.quest_marks {
            marks.validate(scene)?;
        }
        for name in [
            "main",
            "settings",
            "settings_button",
            "inventory",
            "inventory_item_template",
            "building",
            "confirm",
            "rotate_new",
        ] {
            if !self.symbols.contains_key(name) {
                return Err(format!("Missing original interface symbol {name}"));
            }
        }
        for symbol in self
            .symbols
            .values()
            .chain(self.item_icons.values())
            .chain(self.quest_symbols.values())
            .chain(self.exercise_icons.values())
            .chain(self.work_icons.values())
        {
            if symbol.nodes.len() > 2048 || !symbol.size.iter().all(|x| x.is_finite() && *x > 0.) {
                return Err("Invalid original UI symbol bounds".into());
            }
            for node in &symbol.nodes {
                if !node.rect.iter().all(|x| x.is_finite())
                    || !node.rotation.is_finite()
                    || node.rotation.abs() > 360.
                    || node.rect[2] <= 0.
                    || node.rect[3] <= 0.
                    || node.color > 0xffffff
                {
                    return Err("Invalid original UI node geometry".into());
                }
                if !node.letter_spacing.is_finite()
                    || node.letter_spacing.abs() > 20.
                    || node.parents.len() > 32
                    || [node.shadow.as_ref(), node.glow.as_ref()]
                        .into_iter()
                        .flatten()
                        .any(|e| {
                            e.color > 0xffffff
                                || ![
                                    e.alpha, e.strength, e.blur_x, e.blur_y, e.offset_x, e.offset_y,
                                ]
                                .iter()
                                .all(|x| x.is_finite())
                                || !(0. ..=1.).contains(&e.alpha)
                                || !(0. ..=64.).contains(&e.strength)
                                || e.blur_x.abs() > 16.
                                || e.blur_y.abs() > 16.
                                || e.offset_x.abs() > 16.
                                || e.offset_y.abs() > 16.
                        })
                {
                    return Err("Invalid original UI text effect".into());
                }
                if node.kind == "image" {
                    if node.source.is_some_and(|r| {
                        scene.textures.get(&node.texture).is_none_or(|t| {
                            r[2] == 0
                                || r[3] == 0
                                || r[0].checked_add(r[2]).is_none_or(|n| n > t.width)
                                || r[1].checked_add(r[3]).is_none_or(|n| n > t.height)
                        })
                    }) {
                        return Err("Invalid original UI crop".into());
                    }
                    if !scene.textures.contains_key(&node.texture) {
                        return Err("Missing original UI image".into());
                    }
                } else if node.kind != "text"
                    || !node.font_size.is_finite()
                    || !(1. ..=80.).contains(&node.font_size)
                {
                    return Err("Invalid original UI text style".into());
                }
            }
        }
        if self
            .unit_thumbs
            .values()
            .chain(self.shop_unit_thumbs.values())
            .chain(self.resource_icons.values())
            .chain(self.building_thumbs.values())
            .chain(self.enemy_building_thumbs.values())
            .any(|t| !scene.textures.contains_key(t))
        {
            return Err("Missing original unit thumbnail".into());
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Inventory,
    Settings,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Achievements,
    ClaimAchievement(u32, usize),
    Energy,
    Bank,
    BankClaim(u32),
    EnergyBuy,
    EnergyWait,
    BonusPickup(u32),
    FallingPickup(u64, u32, usize),
    ShowQuest(u32, usize),
    TutorialCancel,
    LandOpen(u32),
    LandCoins,
    LandCash,
    LandTopup,
    Inventory,
    InventoryTab(u8),
    InventoryPage(usize),
    InventoryPlace(u32),
    UseEnergyCan(u32),
    Settings,
    Construction,
    Missions,
    MissionSelect(usize),
    ResumeMission,
    Pvp,
    NextOpponent,
    ScoutOpponent,
    PvpHistory,
    PvpRevenge(i64),
    PvpReplay(i64),
    PvpLeagues,
    LeagueSelect(usize),
    VisitBase(usize),
    LeaguesHelp,
    Close,
    Music,
    Sound,
    Move,
    Rotate,
    Sell,
    Primary,
    Confirm,
    Cancel,
    Language,
    English,
    Russian,
    Chinese,
    Facebook,
    GameCenter,
    Friends,
    FriendsBot,
    VisitFriend(usize),
    ShowRank,
    VisitInfo,
    Forum,
    Support,
    Previous,
    Next,
    Choose(usize),
    ScrollDeployment(i8),
    ResetDeployment,
    Produce(usize),
    ShopTab(u32),
    ShopBuy(u32),
    RecoverUnit(usize),
    Truce(u32, bool),
    HospitalStart(usize),
    HospitalSpeedup(usize),
    ShopUnlock(u32),
    UpgradeUnit(u32),
    UpgradeOpen(u32),
    UpgradeInfo(u32),
    UpgradeStart(u32),
    UpgradeBuy(u32),
    BuyMaterial(u32),
    MaterialInfo(u32),
    BuyResearch(u32),
    ResearchAccess(u32),
    RecipeAccess(u32),
    ResourceSpeedup,
    ProcessCancel,
    CollectWithLoss,
    ObjectPrimary(usize),
    ObjectSelect(usize),
    Dismiss,
    Quest(usize),
    Daily,
    DailyFight,
    ClaimDaily(i64),
    ClaimQuest(u32),
}
#[derive(Clone, Serialize)]
pub struct Draw {
    pub node: Node,
    pub clip: Option<[f64; 4]>,
    pub progress: f64,
    pub opacity: u8,
    pub grayscale: bool,
}
#[derive(Clone)]
pub struct Hit {
    pub action: Action,
    pub rect: [f64; 4],
}
#[derive(Clone, Default)]
pub struct View {
    /// Origins of the visible quest icons survive disabled input during a HUD slide.
    pub quest_icons: Vec<(Action, [f64; 2])>,
    /// Draw straight to the output for moving panels and text that needs
    /// pixel alignment without a second pass through a full-window texture.
    pub draw_direct: bool,
    pub deployment_preview: Option<([[f64; 2]; 4], bool)>,
    /// Live placement preview in map coordinates, before the release command.
    pub deployment_ghost_cell: Option<[i32; 2]>,
    pub deployment_slots: Vec<(u32, [f64; 4])>,
    pub battle_footprint: Option<[[f64; 2]; 4]>,
    /// Additional clear ellipses in the original UIViewWithHole overlay.
    pub extra_tutorial_holes: Vec<[f64; 4]>,
    /// Ephemeral SceneMain sale selection; never stored in the game profile.
    pub sale_tint_uid: Option<String>,
    pub retained_unit_health: bool,
    /// Full inspection only. Wounded/impact gauges have no reveal animation.
    pub health_tooltip: Option<String>,
    pub retained_battle_selection: bool,
    pub battle_route: Vec<[f64; 2]>,
    pub world_boundary: Vec<[[f64; 2]; 2]>,
    #[cfg(feature = "ui")]
    pub world_border_parts: Vec<land::BorderPart>,
    /// An active facility already has a timer instead of an idle tooltip.
    pub selected_facility_busy: bool,
    pub base_selection: Option<(u32, [[f64; 2]; 4])>,
    pub visiting_base: bool,
    pub battle_rings: Vec<crate::battle_selection::Ring>,
    /// Temporary idle facings shared with the selected volley preview.
    pub battle_aim: Option<std::sync::Arc<BTreeMap<String, String>>>,
    /// Unavailable cells in an otherwise valid building footprint.
    pub blocked_placement: Vec<[i32; 2]>,
    /// UID of the infantry squad that the pending volley would convert.
    pub conversion_preview: Option<String>,
    /// Secondary victims use the same silhouette as the selected target.
    pub piercing_focus: Vec<String>,
    /// Screen-space ring and remaining scale of the confirmed attack marker.
    pub shrinking_target: Option<(crate::battle_selection::Ring, f64)>,
    pub battle_attack_area: Vec<[f64; 2]>,
    pub battle_blind_area: Vec<[f64; 2]>,
    pub draws: Vec<Draw>,
    pub hits: Vec<Hit>,
    pub blocks: Vec<[f64; 4]>,
    pub modal: bool,
    pub scroll_max: f64,
}
/// Fonts.getTopMarginForFontName:size:isBold:isItalic:0xd25f5.
/// Exact source family comparison; bold/italic flags do not affect the margin.
/// Retained original960x640 source capture:65px column centers. The35-point
/// bitmap has transparent margins; its visible artwork is53px, not its70px quad.
pub fn sidebar_origin(
    camera: &Camera,
    _size: [f64; 2],
    column: u32,
    settings: bool,
) -> ([f64; 2], f64) {
    let s = crate::hud::scale(camera);
    let w = camera.width as f64 / s;
    let h = camera.height as f64 / s;
    (
        [
            w - 31.5 - column as f64 * 32.5,
            h - if settings { 126. } else { 94.5 },
        ],
        s,
    )
}
pub fn source_font_top_margin(family: &str, points: f64) -> f64 {
    if family != "Candara" {
        0.
    } else if points >= 15. {
        3.5
    } else if points >= 11. {
        2.5
    } else if points >= 9. {
        1.5
    } else {
        0.
    }
}
/// Extend phone-wide panels without stretching their type, icons or cards.
/// Keep centred content centred, and keep right-side controls at the right.
pub fn wide_panel(symbol: &Symbol, camera: &Camera, right: &[&str]) -> Symbol {
    let mut result = symbol.clone();
    let extra = (camera.width as f64 / crate::hud::scale(camera) - 568.).max(0.);
    result.size[0] += extra;
    for node in &mut result.nodes {
        if node.kind == "image" && node.parents.is_empty() && node.rect[2] >= 450. {
            node.rect[2] += extra;
        } else {
            node.rect[0] += if node.parents.iter().any(|p| right.contains(&p.as_str()))
                || right.contains(&node.id.as_str())
            {
                extra
            } else {
                extra / 2.
            };
        }
    }
    for table in [&mut result.frames, &mut result.slots, &mut result.buttons] {
        for (id, rect) in table {
            rect[0] += if right.contains(&id.as_str()) {
                extra
            } else {
                extra / 2.
            };
        }
    }
    result
}
pub fn contains(r: [f64; 4], p: [f64; 2]) -> bool {
    p[0] >= r[0] && p[0] < r[0] + r[2] && p[1] >= r[1] && p[1] < r[1] + r[3]
}
/// Keep a quick physical click visible even if down/up arrive between rendered frames.
#[derive(Default)]
pub struct PressFeedback {
    released: Option<(Action, [f64; 2], std::time::Instant)>,
}
impl PressFeedback {
    #[cfg(feature = "ui")]
    pub fn observe(&mut self, event: &sdl2::event::Event, pressed: Option<Action>) {
        use sdl2::{event::Event, mouse::MouseButton};
        match event {
            Event::MouseButtonDown {
                mouse_btn: MouseButton::Left,
                ..
            } => self.released = None,
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                self.released = pressed
                    .map(|action| (action, [*x as f64, *y as f64], std::time::Instant::now()));
            }
            _ => {}
        }
    }
    pub fn clear(&mut self) {
        self.released = None;
    }
    pub fn highlight(&self, view: &mut View, pressed: Option<Action>, pointer: [f64; 2]) {
        if let Some((action, point)) = self.active(pressed, pointer) {
            view.highlight_pressed(Some(action), point);
        }
    }
    pub fn active(&self, pressed: Option<Action>, pointer: [f64; 2]) -> Option<(Action, [f64; 2])> {
        pressed.map(|action| (action, pointer)).or_else(|| {
            self.released
                .filter(|(_, _, at)| at.elapsed() < std::time::Duration::from_millis(120))
                .map(|(action, point, _)| (action, point))
        })
    }
}

impl View {
    pub fn aim_direction(&self, uid: &str) -> Option<&str> {
        self.battle_aim.as_ref()?.get(uid).map(String::as_str)
    }

    #[cfg(feature = "ui")]
    pub(crate) fn popup_shade(&mut self, template: &Node, camera: &Camera) {
        // Dialogs.createDialog:useGrayBackground:useCenter: loads 0x3f19999a
        // (0.6f), verified in Thumb at0x117db0. This layer precedes the popup.
        let mut node = template.clone();
        node.id = "source_popup_shade".into();
        node.kind = "shade".into();
        node.texture.clear();
        node.text.clear();
        node.parents.clear();
        node.color = 0;
        node.rect = [0., 0., camera.width as f64, camera.height as f64];
        self.draws.push(Draw {
            node,
            clip: None,
            progress: 1.,
            opacity: 153,
            grayscale: false,
        });
    }
    /// Source-style press feedback, also for icon/card controls without a UIButton background tag.
    pub fn highlight_pressed(&mut self, action: Option<Action>, point: [f64; 2]) {
        let Some(action) = action else {
            return;
        };
        // The entire screen dismisses a material tooltip. The controls
        // behind it must keep their normal brightness during that tap.
        if action == Action::Dismiss && self.draws.iter().any(|d| d.node.kind == "material_tip") {
            return;
        }
        let Some(hit) = self
            .hits
            .iter()
            .rev()
            .find(|h| h.action == action && contains(h.rect, point))
        else {
            return;
        };
        if let Action::MissionSelect(index) = action {
            let marker = format!("source_mission_marker_{index}");
            for draw in &mut self.draws {
                if draw.node.kind == "image"
                    && draw.node.parents.contains(&marker)
                    && !draw
                        .node
                        .parents
                        .iter()
                        .any(|p| p == "source_button_pressed")
                {
                    draw.node.parents.push("source_button_pressed".into());
                }
            }
            return;
        }
        let rect = hit.rect;
        // PersonageDialog consumes a tap anywhere; its portrait and speech
        // balloon are not buttons. Keep their original colours on every tap.
        if self
            .draws
            .iter()
            .any(|d| d.node.parents.iter().any(|p| p == "source_story_balloon"))
        {
            return;
        }
        let candidate = |d: &Draw| {
            if d.node.kind != "image"
                || d.opacity == 0
                || d.clip.is_some_and(|c| !contains(c, point))
            {
                return false;
            }
            let r = d.node.rect;
            // Scrolling can clip a button's hit area to a thin slice.
            if d.clip.is_some()
                && contains(r, point)
                && d.node
                    .parents
                    .iter()
                    .any(|p| p == "source_button_background")
            {
                return true;
            }
            r[2] * r[3] <= rect[2] * rect[3] * 4.
                && (contains(rect, [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5])
                    || contains(r, [rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5]))
        };
        let has_background = self.draws.iter().any(|d| {
            candidate(d)
                && d.node
                    .parents
                    .iter()
                    .any(|p| p == "source_button_background")
        });
        for draw in &mut self.draws {
            if candidate(draw)
                && (!has_background
                    || draw
                        .node
                        .parents
                        .iter()
                        .any(|p| p == "source_button_background"))
                && !draw
                    .node
                    .parents
                    .iter()
                    .any(|p| p == "source_button_pressed")
            {
                draw.node.parents.push("source_button_pressed".into());
            }
        }
    }
    pub fn hit(&self, x: i32, y: i32) -> Option<Action> {
        let point = [x as f64, y as f64];
        let mut hits = self.hits.iter().rev().filter(|h| contains(h.rect, point));
        let action = hits.next()?.action;
        if matches!(action, Action::LandOpen(_))
            && let Some(wound) = hits.find(|h| matches!(h.action, Action::RecoverUnit(_)))
        {
            return Some(wound.action);
        }
        Some(action)
    }
    pub fn blocks(&self, x: i32, y: i32) -> bool {
        self.modal
            || self
                .blocks
                .iter()
                .any(|r| contains(*r, [x as f64, y as f64]))
    }
    pub fn add(
        &mut self,
        symbol: &Symbol,
        origin: [f64; 2],
        scale: f64,
        visible: impl Fn(&Node) -> bool,
        text: impl Fn(&Node) -> Option<String>,
        clip: Option<[f64; 4]>,
    ) {
        for n in &symbol.nodes {
            if !visible(n) {
                continue;
            }
            let mut node = n.clone();
            node.rect = [
                (n.rect[0] + origin[0]) * scale,
                (n.rect[1] + origin[1]) * scale,
                n.rect[2] * scale,
                n.rect[3] * scale,
            ];
            let margin = source_font_top_margin(&n.font_family, n.font_size) * scale;
            if margin != 0. {
                node.parents.push(format!("source_top_margin_{margin}"));
            }
            if node.kind == "text" {
                node.parents.push(format!("source_label_scale_{scale}"));
            }
            node.font_size *= scale;
            node.line_height *= scale;
            node.letter_spacing *= scale;
            for e in [&mut node.shadow, &mut node.glow].into_iter().flatten() {
                e.blur_x *= scale;
                e.blur_y *= scale;
                e.offset_x *= scale;
                e.offset_y *= scale;
            }
            if let Some(value) = text(n) {
                node.text = value;
            }
            self.draws.push(Draw {
                node,
                clip,
                progress: 1.,
                opacity: 255,
                grayscale: false,
            });
        }
    }
    pub(crate) fn button(
        &mut self,
        symbol: &Symbol,
        id: &str,
        origin: [f64; 2],
        s: f64,
        action: Action,
    ) {
        if let Some(r) = symbol.buttons.get(id) {
            let rect = [
                (r[0] + origin[0]) * s,
                (r[1] + origin[1]) * s,
                r[2] * s,
                r[3] * s,
            ];
            self.hits.push(Hit { action, rect });
            self.blocks.push(rect);
        }
    }
}
/// Original localization lookup shared by retained views and desktop modal flow.
pub fn lang<'a>(scene: &'a Scene, key: &str, fallback: &'a str) -> &'a str {
    scene
        .progression
        .as_ref()
        // Localizations.getLocalizedStr:defaultValue:param: (0x23d35)
        // lowercases the lookup key; source callers also pass #BUY_FOR/#OK.
        .and_then(|p| {
            p.language
                .get(key)
                .or_else(|| p.language.get(&key.to_lowercase()))
                // Existing packs retain XML spelling; the original dictionary
                // normalizes it while loading. Keep those packs compatible too.
                .or_else(|| {
                    p.language
                        .iter()
                        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
                        .map(|(_, value)| value)
                })
        })
        .map(String::as_str)
        .unwrap_or(fallback)
}
#[cfg(feature = "ui")]
pub fn build(
    scene: &Scene,
    state: &State,
    camera: &Camera,
    screen: Option<Screen>,
    selected: Option<&str>,
    editing: bool,
    lang_popup: bool,
) -> Option<View> {
    let c = scene.interface.as_ref()?;
    let mut v = View::default();
    let s = crate::hud::scale(camera);
    let w = camera.width as f64 / s;
    let h = camera.height as f64 / s;
    let sym = &c.symbols["main"];
    let origin = [w - sym.size[0] - 5., h - 45.];
    v.add(
        sym,
        origin,
        s,
        |n| {
            if n.parents.iter().any(|p| p == "attacksNumber") {
                crate::online::unread_defences(state) > 0
            } else {
                n.kind != "text"
            }
        },
        |n| (n.id == "attacks_txt").then(|| crate::interface_pvp::badge_text(state)),
        None,
    );
    let mut bottom_range = 0..v.draws.len();
    for (id, a) in [
        ("shop_btn", Action::Construction),
        ("inventory_btn", Action::Inventory),
        ("missions_btn", Action::Missions),
        ("battle_btn", Action::Pvp),
    ] {
        v.button(sym, id, origin, s, a);
    }
    let main_draw_end = v.draws.len();
    let main_hit_end = v.hits.len();
    let settings = &c.symbols["settings_button"];
    let (origin, button_scale) = sidebar_origin(camera, settings.size, 0, true);
    v.add(settings, origin, button_scale, |_| true, |_| None, None);
    v.button(settings, "settings", origin, button_scale, Action::Settings);
    crate::interface_achievements::button(&mut v, scene, state, camera);
    crate::interface_leagues::button(&mut v, scene, camera);
    if let Some(friends) = c.symbols.get("friends_button") {
        let (o, z) = sidebar_origin(camera, friends.size, 0, false);
        v.add(friends, o, z, |_| true, |_| None, None);
        v.button(friends, "friends", o, z, Action::Friends);
    }
    crate::interface_energy::hud(&mut v, scene, camera);
    crate::interface_mission_resume::button(&mut v, scene, state, camera);
    if let Some(uid) = selected {
        let id = state
            .entities
            .get(uid)
            .and_then(|e| e["type"].as_u64())
            .unwrap_or(0) as u32;
        let selected = &c.symbols["building"];
        let o = [w - selected.size[0] - 5., h - 45.];
        let ministry = id == crate::truce::MID && state.mid_uid(scene) == Some(uid);
        let clinic = id == crate::unit_recovery::HOSPITAL
            && crate::unit_recovery::hospital_enabled(scene)
            && state.hospital_uid() == Some(uid);
        let production = match crate::construction::source_building(id) {
            // Reuse the training button's placement, with the first-aid kit.
            _ if clinic || ministry => "troops",
            1005 => "troops",
            1006 => "jeep",
            crate::tuning::facility::ACADEMY | crate::tuning::facility::RESEARCH_CENTER => {
                "research_btn"
            }
            1027 => "harvester",
            1016 | 1035 => "inventory",
            1038 => "laboratory",
            1007..=1009 => "oil",
            1010..=1012 => "iron",
            _ => "",
        };
        v.draws.drain(..main_draw_end);
        v.hits.drain(..main_hit_end);
        bottom_range = v.draws.len()..v.draws.len();
        v.add(
            selected,
            o,
            s,
            |n| {
                [
                    if production.is_empty() {
                        "bkg3"
                    } else {
                        "bkg4"
                    },
                    "move_btn",
                    "rotate_btn",
                    "destroy_btn",
                    if clinic || ministry {
                        "custom_production"
                    } else {
                        production
                    },
                ]
                .contains(&n.group.as_str())
            },
            |_| None,
            None,
        );
        if ministry {
            let [x, y, width, height] = selected.buttons[production];
            mid::hud_button(&mut v, scene, [o[0] + x, o[1] + y, width, height], s);
        }
        if clinic {
            let [x, y, width, height] = selected.buttons[production];
            hospital::hud_button(&mut v, scene, [o[0] + x, o[1] + y, width, height], s);
        }
        for (id, a) in [
            ("move_btn", Action::Move),
            ("rotate_btn", Action::Rotate),
            ("destroy_btn", Action::Sell),
            (
                production,
                if production == "inventory" {
                    Action::Inventory
                } else {
                    Action::Primary
                },
            ),
        ] {
            let enabled = match a {
                Action::Primary => !state.gathering(uid),
                Action::Move => state.can_edit_world(scene, uid, false).is_ok(),
                Action::Rotate => state.can_edit_world(scene, uid, true).is_ok(),
                Action::Sell => {
                    state.sale_quote(scene, uid).is_ok()
                        || state.can_clear_obstacle(scene, uid).is_ok()
                        || state.entities.get(uid).is_some_and(|v| {
                            crate::unit_recovery::visible(v, state.last_action_time)
                        })
                }
                _ => true,
            };
            if enabled {
                v.button(selected, id, o, s, a);
            } else {
                for draw in &mut v.draws {
                    if draw.node.group == id {
                        draw.opacity = 128;
                    }
                }
                if let Some(r) = selected.buttons.get(id) {
                    v.blocks
                        .push([(r[0] + o[0]) * s, (r[1] + o[1]) * s, r[2] * s, r[3] * s]);
                }
            }
        }
    }
    if editing {
        if selected.is_none() {
            v.draws.drain(..main_draw_end);
            v.hits.drain(..main_hit_end);
            bottom_range = v.draws.len()..v.draws.len();
        }
        let confirm = &c.symbols["confirm"];
        // CHUDBottom.showConfirmDialog0x115291: confirm goes LEFT OF the
        // current item strip (currentWidth=bkg3/bkg4), preserving that strip.
        let width = if selected.is_some() {
            if v.draws.iter().any(|d| d.node.id == "bkg4") {
                211.
            } else {
                160.
            }
        } else {
            0.
        };
        let origin = [
            w - confirm.size[0] - if selected.is_some() { 10. + width } else { 5. },
            h - 45.,
        ];
        v.add(confirm, origin, s, |_| true, |_| None, None);
        v.button(confirm, "ok_btn", origin, s, Action::Confirm);
        v.button(confirm, "cancel_btn", origin, s, Action::Cancel);
        if selected.is_none() {
            let rotate = &c.symbols["rotate_new"];
            let o = [origin[0] - rotate.size[0] - 10., origin[1]];
            v.add(rotate, o, s, |_| true, |_| None, None);
            v.button(rotate, "rotate_new_item_btn", o, s, Action::Rotate);
        }
    }
    if editing || selected.is_some() {
        bottom_range.end = v.draws.len();
    }
    crate::interface_windows::quest_badges(&mut v, scene, state, camera, true);
    match screen {
        None => {}
        Some(Screen::Settings) => {
            v.draws.clear();
            v.blocks.clear();
            v.modal = true;
            v.hits.clear();
            crate::interface_windows::quest_badges(&mut v, scene, state, camera, false);
            bottom_range = v.draws.len()..v.draws.len();
            let responsive = wide_panel(&c.symbols["settings"], camera, &["cancel_btn"]);
            let sym = &responsive;
            let o = [(w - sym.size[0]) * 0.5, h - sym.size[1] + 4.];
            let language = state.language_id();
            v.add(
                sym,
                o,
                s,
                |n| match n.group.as_str() {
                    "musicon_btn" => state.audio_enabled("playMusic"),
                    "musicoff_btn" => !state.audio_enabled("playMusic"),
                    "soundon_btn" => state.audio_enabled("playSound"),
                    "soundoff_btn" => !state.audio_enabled("playSound"),
                    "langRu_btn" => language == 1,
                    "langEn_btn" => language == 0,
                    "langChi_btn" => language == 2,
                    "popupEn_btn" => lang_popup && language != 0,
                    "popupRu_btn" => lang_popup && language != 1,
                    "popupChi_btn" => false,
                    "Language_txt" if lang_popup => false,
                    "fbConnect_txt" => false,
                    _ => true,
                },
                |n| {
                    Some(
                        match n.id.as_str() {
                            "header_txt" => lang(scene, "#settings", msg!(ui.settings, ru)),
                            "music_txt" => lang(scene, "#settings_music", msg!(ui.music, ru)),
                            "sound_txt" => {
                                lang(scene, "#settings_sound", msg!(ui.sound_effects, ru))
                            }
                            "Language_txt" => {
                                lang(scene, "#settings_lang", msg!(interface.language, ru))
                            }
                            "FaceBook_txt" => "Facebook",
                            "Forum_txt" => {
                                lang(scene, "#settings_forum", msg!(interface.forum, ru))
                            }
                            "GameCentre_txt" => "Game Center",
                            "bugReport_txt" => {
                                lang(scene, "#settings_bugreport", msg!(interface.contact_us, ru))
                            }
                            "playerid_txt" => {
                                #[cfg(target_os = "emscripten")]
                                let id = crate::browser::player_code();
                                #[cfg(not(target_os = "emscripten"))]
                                let id = state.local_player_id();
                                return Some(format!(
                                    "{}: {}",
                                    lang(scene, "#player_id", msg!(interface.player_id, ru)),
                                    id
                                ));
                            }
                            "fbDisconnect_txt" => lang(
                                scene,
                                "#facebook_disconnected",
                                msg!(interface.disconnected, ru),
                            ),
                            _ => &n.text,
                        }
                        .into(),
                    )
                },
                None,
            );
            for (id, a) in [
                ("cancel_btn", Action::Close),
                ("musicon_btn", Action::Music),
                ("soundon_btn", Action::Sound),
                ("langRu_btn", Action::Language),
                ("langEn_btn", Action::Language),
                ("langChi_btn", Action::Language),
                ("facebook_btn", Action::Facebook),
                ("gameCentre_btn", Action::GameCenter),
                ("forum_btn", Action::Forum),
                ("bugReport_btn", Action::Support),
            ] {
                if id != "langRu_btn" && id != "langEn_btn" && id != "langChi_btn"
                    || (id == "langRu_btn" && language == 1)
                    || (id == "langEn_btn" && language == 0)
                    || (id == "langChi_btn" && language == 2)
                {
                    v.button(sym, id, o, s, a);
                }
            }
            if lang_popup {
                // CHUDBottom.onButtonLanguage0x115e..: hide current language,
                // position alternatives after the flag, and explicitly hide
                // Chinese last. Chinese imported profiles remain supported.
                let flag = sym.buttons.get("langEn_btn")?;
                let mut x = flag[0] + flag[2] + 5.;
                for (id, a, show) in [
                    ("popupEn_btn", Action::English, language != 0),
                    ("popupRu_btn", Action::Russian, language != 1),
                ] {
                    if !show {
                        continue;
                    }
                    let r = sym.buttons.get(id)?;
                    let dx = (x - r[0]) * s;
                    for d in &mut v.draws {
                        if d.node.parents.iter().any(|p| p == id) {
                            d.node.rect[0] += dx;
                        }
                    }
                    let count = v.hits.len();
                    v.button(sym, id, o, s, a);
                    if let Some(hit) = v.hits.get_mut(count) {
                        hit.rect[0] += dx;
                    }
                    x += r[2] + 5.;
                }
            }
        }
        Some(Screen::Inventory) => {
            return Some(inventory::build(
                scene,
                state,
                camera,
                inventory::initial(state),
            ));
        }
    }
    if screen.is_some() {
        bottom_range.end = v.draws.len();
    }
    for draw in &mut v.draws[bottom_range] {
        draw.node.parents.push("source_bottom_slide".into());
    }
    Some(v)
}

#[cfg(all(test, feature = "ui"))]
#[test]
fn wound_marker_over_land_uses_the_visible_action_and_respects_the_hud() {
    let point = [20., 20., 15., 8.];
    let mut view = View::default();
    for action in [Action::RecoverUnit(0), Action::LandOpen(1)] {
        view.hits.push(Hit {
            action,
            rect: point,
        });
    }
    assert_eq!(view.hit(22, 23), Some(Action::RecoverUnit(0)));
    view.hits.push(Hit {
        action: Action::Close,
        rect: point,
    });
    assert_eq!(view.hit(22, 23), Some(Action::Close));
}
