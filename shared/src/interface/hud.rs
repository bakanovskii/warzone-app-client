//! Original top_hud resource artwork and layout. Native dialogs are separate.
use crate::{Camera, Scene, production::State};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(any(test, ok_hud_preview))]
pub mod counters;
/// The same predicate controls the sprite and its hit target.
pub(super) fn low_energy(amount: i64, action_energy: i64) -> bool {
    amount <= crate::tuning::ENERGY_BUTTON_THRESHOLD || amount < action_energy
}
pub fn grouped(n: i64) -> String {
    let v = n.to_string();
    let mut result = String::new();
    for (i, c) in v.chars().enumerate() {
        if i > 0 && (v.len() - i).is_multiple_of(3) {
            result.push(' ');
        }
        result.push(c);
    }
    result
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Node {
    #[cfg(feature = "ui")]
    #[serde(skip)]
    pub(crate) counter_layout: Option<std::sync::Arc<crate::hud_counter::Layout>>,
    #[serde(default)]
    pub font_family: String,
    #[serde(default)]
    pub shadow: Option<crate::interface::TextEffect>,
    #[serde(default)]
    pub glow: Option<crate::interface::TextEffect>,
    pub kind: String,
    pub texture: String,
    pub rect: [f64; 4],
    pub binding: String,
    pub color: u32,
    pub font_size: f64,
    pub bold: bool,
    pub align: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub logical_width: f64,
    pub nodes: Vec<Node>,
    pub bold_font: String,
    pub bold_font_sha256: String,
}
#[derive(Default)]
pub struct Values {
    pub texts: BTreeMap<String, String>,
    pub progress: BTreeMap<String, f64>,
    pub low_energy: bool,
    pub pressed: Option<(crate::interface::Action, [f64; 2])>,
}
/// The reward panel has individual, tightly framed resource icons at full size.
pub fn resource_texture<'a>(scene: &'a Scene, id: &str) -> Option<&'a str> {
    scene
        .interface
        .as_ref()?
        .symbols
        .get("quests_bottom")?
        .nodes
        .iter()
        .find(|n| n.kind == "image" && n.id == id)
        .map(|n| n.texture.as_str())
}
/// Keep the original overlapping layout. Full widths are initial frames;
/// hud_counter fits the visible projection outside each model's alpha mask.
pub fn configure(scene: &mut Scene) {
    let Some(army_texture) = scene
        .interface
        .as_ref()
        .and_then(|c| c.symbols.get("shop"))
        .and_then(|s| s.nodes.iter().find(|n| n.id == "contingent_icon"))
        .map(|n| n.texture.clone())
    else {
        return;
    };
    let Some(hud) = &mut scene.hud else { return };
    let Some(label) = hud.nodes.iter().find(|n| n.binding == "fuel").cloned() else {
        return;
    };
    let image = |rect| {
        hud.nodes
            .iter()
            .find(|n| n.kind == "image" && n.rect == rect)
            .cloned()
    };
    let Some(iron_plate) = image([435.7, 8.5, 42., 16.]) else {
        return;
    };
    let Some(oil_plate) = image([371.25, 8.5, 40., 16.]) else {
        return;
    };
    let Some(oil_icon) = image([358.825, 3.5, 19., 28.]) else {
        return;
    };
    let Some(iron_icon) = image([415.6, 5., 34., 26.]) else {
        return;
    };
    let mut army_icon = iron_plate.clone();
    army_icon.texture = army_texture;
    army_icon.rect = [478., 4.5, 28., 23.];
    hud.nodes.retain(|n| {
        !matches!(n.binding.as_str(), "fuel" | "iron")
            && !(n.kind == "image"
                && [
                    [371.25, 8.5, 40., 16.],
                    [435.7, 8.5, 42., 16.],
                    [358.825, 3.5, 19., 28.],
                    [415.6, 5., 34., 26.],
                ]
                .contains(&n.rect))
    });
    for (resource, icon, mut plate, text_inset) in [
        ("fuel", oil_icon, oil_plate, 18.),
        ("iron", iron_icon, iron_plate.clone(), 32.),
        // Reserve seven characters (999/999) at the common resource font size.
        ("army", army_icon, iron_plate, 27.),
    ] {
        plate.rect[2] = 40.;
        if resource == "army" {
            plate.rect[0] = 492.;
            plate.rect[2] = 61.;
        }
        let right = plate.rect[0] + plate.rect[2];
        plate.binding = format!("counter:{resource}");
        let mut number = label.clone();
        number.binding = resource.into();
        let left = icon.rect[0] + text_inset + 1.5;
        number.rect = [left, 9., right - 1.5 - left, 14.5];
        // A bar extends underneath its icon, so it must be drawn first.
        hud.nodes.extend([plate, icon, number]);
    }
}
/// Keep all resources visible on phone widths; leave the rest of the HUD alone.
pub fn resource_scale(camera: &Camera) -> f64 {
    scale(camera).min(camera.width as f64 / 555.)
}
pub fn node_scale(node: &Node, camera: &Camera) -> f64 {
    if node.rect[1] < 29. {
        resource_scale(camera)
    } else {
        scale(camera)
    }
}
pub fn plus_action(node: &Node) -> Option<crate::interface::Action> {
    use crate::interface::Action;
    if node.kind != "image" || node.rect[2..] != [19., 19.] {
        return None;
    }
    match node.rect[0] {
        147.825 => Some(Action::Energy),
        235.85 | 334.25 => Some(Action::Bank),
        _ => None,
    }
}
pub fn plus_pressed(node: &Node, camera: &Camera, values: &Values) -> bool {
    values.pressed.is_some_and(|(action, point)| {
        plus_action(node) == Some(action)
            && crate::interface::contains(image_rect(node, camera), point)
    })
}
impl Config {
    pub fn validate(&self, scene: &Scene) -> Result<(), String> {
        if self.logical_width != 480.0 || self.nodes.len() > 256 {
            return Err("Invalid HUD layout".into());
        }
        for n in &self.nodes {
            if !n.rect.iter().all(|v| v.is_finite())
                || n.rect[2] <= 0.0
                || n.rect[3] <= 0.0
                || n.color > 0xffffff
                || !["image", "text"].contains(&n.kind.as_str())
            {
                return Err("Invalid HUD node".into());
            }
            if n.kind == "image" && !scene.textures.contains_key(&n.texture) {
                return Err("Missing original HUD texture".into());
            }
            if n.kind == "text"
                && (!(1.0..=40.0).contains(&n.font_size)
                    || !["left", "right", "center"].contains(&n.align.as_str()))
            {
                return Err("Invalid HUD type style".into());
            }
        }
        Ok(())
    }
}
pub fn scale(camera: &Camera) -> f64 {
    scale_at_density(camera, crate::browser::display_density())
}
fn scale_at_density(camera: &Camera, density: f64) -> f64 {
    let desktop_scale = (camera.width as f64 / 1920.).min(camera.height as f64 / 1080.);
    let maximum = (2.5 * desktop_scale).clamp(2.5 * density, 3.5 * density);
    (camera.width as f64 / 480.0)
        .min(camera.height as f64 / 320.0)
        .clamp(0.5 * density, maximum)
}
/// Horizontal span of all bar pixels outside the complete model silhouette.
#[cfg(feature = "ui")]
pub fn counter_visible_span(node: &Node, camera: &Camera) -> Option<(i32, i32)> {
    let resource = node
        .binding
        .strip_prefix("counter:")
        .unwrap_or(&node.binding);
    node.counter_layout
        .as_ref()?
        .span(resource, node_scale(node, camera))
}
/// Only the authored full-width background stretches. Resource artwork, labels
/// and hit targets keep the same scale; tall/ultrawide windows expose more map.
pub fn image_rect(node: &Node, camera: &Camera) -> [f64; 4] {
    let s = node_scale(node, camera);
    let [x, y, w, h] = node.rect;
    #[cfg(feature = "ui")]
    let resource = node
        .binding
        .strip_prefix("counter:")
        .unwrap_or(&node.binding);
    #[cfg(feature = "ui")]
    if let Some(layout) = &node.counter_layout
        && let Some(rect) = layout.rect(resource, s)
    {
        if node.kind == "image" {
            return rect;
        }
        return [x * s, y * s, rect[0] + rect[2] - 1.5 * s - x * s, h * s];
    }
    let width = if node.binding.is_empty() && x <= 0. && y == 0. && w >= 480. && h <= 32. {
        (w * s).max(camera.width as f64 - x * s)
    } else {
        w * s
    };
    [x * s, y * s, width, h * s]
}
/// Logical stage of the optional rebranding HUD. Keep map input, reward
/// destinations and graphics on the same transform, even on ultrawide phones.
#[derive(Clone, Copy, Debug)]
pub struct Panel {
    pub scale: f64,
    pub left: f64,
}
impl Panel {
    // The label uses a centre x and a maximum width, in original HUD units.
    pub const NAME_LABEL: [f64; 4] = [384.75, 5., 189.5, 16.];

    /// Keep the tap area clear of the separate web nickname editor.
    pub fn rank_rect(self) -> [f64; 4] {
        self.rect([243., 9., 45., 57.])
    }
    pub fn nickname_rect(self) -> [f64; 4] {
        // Flash change_name_btn (144) contains only a hit-test shape.
        // Its parent starts at x=248, the button at (40,3), width 193.88.
        self.rect([288., 3., 193.88, 26.])
    }

    fn fit(width: f64, height: f64, density: f64, multiplier: f64) -> Self {
        // Keep the text readable on phones, but leave the sides of a wide map free.
        // Grow more slowly past laptop widths. Keep the original stage
        // proportions and cap at 1.5x in CSS pixels, independent of DPR.
        let ceiling = (700. * density + 0.24 * width).min(1140. * density);
        let preferred = (width * 0.86).max(760. * density).min(ceiling);
        let available = (width - 16. * density).max(width * 0.90);
        let auto = (preferred.min(available) / 760.).min(height / 365.);
        // The slider scales the same panel used for input and reward destinations.
        // Don't crop its ends or cover more than the top third of a short screen.
        let scale = (auto * multiplier).min(available / 760.).min(height / 320.);
        Self {
            scale,
            left: ((width - 760. * scale) * 0.5).round(),
        }
    }
    pub fn point(self, [x, y]: [f64; 2]) -> [f64; 2] {
        [self.left + x * self.scale, y * self.scale]
    }
    pub fn rect(self, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
        let [x, y] = self.point([x, y]);
        [x, y, w * self.scale, h * self.scale]
    }
    pub fn charge_rect(self) -> [f64; 4] {
        self.rect([502., 61., 94., 30.])
    }
    pub fn charge_pressed(self, values: &Values) -> bool {
        values.pressed.is_some_and(|(action, point)| {
            action == crate::interface::Action::Energy
                && crate::interface::contains(self.charge_rect(), point)
        })
    }
    /// Reserve the whole span of a floating marker. Keep it stationary when
    /// the low-energy button appears or disappears.
    pub(crate) fn marker_clearance(self, left: f64, right: f64) -> f64 {
        let [x, y, width, height] = self.charge_rect();
        if left < x + width && right > x {
            return y + height;
        }
        self.bottom_in(left, right)
    }
    pub fn bottom_at(self, x: f64) -> f64 {
        self.bottom_in(x, x)
    }
    fn bottom_in(self, left: f64, right: f64) -> f64 {
        let left = (left - self.left) / self.scale;
        let right = (right - self.left) / self.scale;
        let bottom = if right < 0. || left >= 760. {
            0.
        } else if left < 188. {
            91.
        } else if right < 245. {
            39.
        } else if left < 498. {
            76.
        } else {
            63.
        };
        self.scale * bottom
    }
}
pub fn panel(camera: &Camera) -> Option<Panel> {
    cfg!(ok_hud_preview).then(|| {
        Panel::fit(
            camera.width as f64,
            camera.height as f64,
            crate::browser::display_density(),
            crate::browser::top_panel_scale(),
        )
    })
}
pub fn height(scene: &Scene, camera: &Camera) -> i32 {
    if scene.hud.is_some()
        && let Some(panel) = panel(camera)
    {
        return (94. * panel.scale).ceil() as i32;
    }
    if scene.hud.is_some() {
        (62.0 * scale(camera)).ceil() as i32
    } else {
        78
    }
}
pub fn blocks_point(scene: &Scene, camera: &Camera, x: i32, y: i32) -> bool {
    if scene.hud.is_some()
        && let Some(panel) = panel(camera)
    {
        return y >= 0 && (y as f64) < panel.bottom_at(x as f64);
    }
    if scene.interface.is_some() {
        let s = scale(camera);
        y >= 0 && ((y as f64) < 32. * s || ((x as f64) < 85. * s && (y as f64) < 60. * s))
    } else {
        y >= 0 && y < height(scene, camera)
    }
}
pub fn bottom_reserved(scene: &Scene) -> i32 {
    if scene.interface.is_some() { 0 } else { 138 }
}
/// x,y,width,height for the four native navigation actions in the spare second row.
pub fn navigation(scene: &Scene, camera: &Camera) -> Vec<[i32; 4]> {
    if scene.hud.is_none() {
        return vec![
            [12, 40, 148, 38],
            [camera.width as i32 - 450, 40, 150, 38],
            [camera.width as i32 - 300, 40, 155, 38],
            [camera.width as i32 - 145, 40, 145, 38],
        ];
    }
    let s = scale(camera);
    let x = (86.0 * s).ceil() as i32;
    let y = (32.0 * s).ceil() as i32;
    let w = (camera.width as i32 - x) / 4;
    (0..4)
        .map(|i| [x + i * w, y, w, (25.0 * s).ceil() as i32])
        .collect()
}
impl State {
    pub fn hud_values(&self, scene: &Scene, wall: i64) -> Values {
        let mut v = Values::default();
        let (used, max) = self.population(scene);
        v.texts.insert("army".into(), format!("{used}/{max}"));
        for k in ["level", "exp", "playMoney", "realMoney", "fuel", "iron"] {
            v.texts.insert(
                k.into(),
                self.resources.get(k).copied().unwrap_or(0).to_string(),
            );
        }
        let now = scene
            .economy
            .as_ref()
            .and_then(|c| self.clock(c, wall).ok())
            .unwrap_or(wall);
        let energy = self.energy(scene, now);
        let max = self.max_energy(scene);
        v.low_energy = low_energy(energy, self.displayed_action_energy(scene));
        v.texts.insert("energy".into(), format!("{energy}/{max}"));
        v.progress.insert(
            "energy_progress".into(),
            if max > 0 {
                (energy as f64 / max as f64).clamp(0.0, 1.0)
            } else {
                0.0
            },
        );
        let timer = if energy < max {
            let left = self.energy_next_seconds(scene, now);
            format!("{}:{:02}", left / 60, left % 60)
        } else {
            String::new()
        };
        v.texts.insert("energy_timer".into(), timer);
        let honor = self.systems.as_ref().map_or(0, |s| s.integer("honor"));
        v.texts.insert("honor".into(), honor.to_string());
        // CHUDLayer: (exp-getMinExperience)/(getMaxExperience-getMinExperience).
        let (min, max) = scene
            .progression
            .as_ref()
            .map(|c| {
                let level = self.resources["level"];
                let low = c
                    .levels
                    .iter()
                    .find(|l| l.id == level)
                    .map_or(0, |l| l.experience);
                let high = c
                    .levels
                    .iter()
                    .find(|l| l.id == level + 1)
                    .map_or(low, |l| l.experience);
                (low, high)
            })
            .unwrap_or((0, 0));
        v.progress.insert(
            "exp_progress".into(),
            if max == min {
                1.0
            } else {
                ((self.resources["exp"] - min) as f64 / (max - min) as f64).clamp(0.0, 1.0)
            },
        );
        // CHUDLayer.updateGUI leaves its authored full bar unchanged when
        // the rank has no next threshold (including the initial no-league rank).
        v.progress.insert("honor_progress".into(), 1.0);
        if cfg!(ok_hud_preview) {
            let name = self
                .systems
                .as_ref()
                .and_then(|s| s.preferences.get("playerName"))
                .and_then(|n| n.as_str())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(msg!(hud.my_base; self.language_id()));
            v.texts.insert(
                "base_name".into(),
                crate::browser::hud_nickname().unwrap_or_else(|| name.into()),
            );
            v.texts
                .insert("lang".into(), self.language_id().to_string());
            v.texts.insert("exp_low".into(), min.to_string());
            v.texts.insert("exp_high".into(), max.to_string());
            for key in ["fuel", "iron"] {
                let cap = scene.economy.as_ref().map_or(0, |c| self.capacity(c, key));
                v.texts.insert(format!("{key}_max"), cap.to_string());
            }
        }
        v
    }
}

#[cfg(test)]
mod density_checks {
    use super::*;

    #[test]
    fn nickname_hit_area_tracks_the_panel_and_stops_before_the_rank_bar() {
        for density in [1., 2., 3.] {
            for factor in [0.75, 1., 1.3] {
                let panel = Panel::fit(844. * density, 390. * density, density, factor);
                let hit = |p| crate::interface::contains(panel.nickname_rect(), panel.point(p));
                assert!(hit([384.75, 13.]));
                assert!(hit([291., 15.]));
                assert!(hit([479., 17.]));
                assert!(!hit([384., 30.]));
                assert!(!hit([252., 10.]));
                assert!(!hit([499., 10.]));
            }
        }
    }

    #[test]
    fn recharge_only_highlights_its_own_hit_area_and_reserves_marker_space() {
        use crate::interface::Action;
        for density in [1., 2., 3.] {
            for factor in [0.75, 1., 1.3] {
                let panel = Panel::fit(844. * density, 390. * density, density, factor);
                let pressed = |action, point| {
                    panel.charge_pressed(&Values {
                        pressed: Some((action, panel.point(point))),
                        ..Values::default()
                    })
                };
                assert!(pressed(Action::Energy, [549., 75.]));
                assert!(!pressed(Action::Energy, [549., 45.]));
                assert!(!pressed(Action::Energy, [599., 75.]));
                assert!(!pressed(Action::Bank, [549., 75.]));
                let bottom = |x, end| {
                    panel.marker_clearance(panel.point([x, 0.])[0], panel.point([end, 0.])[0])
                        / panel.scale
                };
                assert!((bottom(594., 675.) - 91.).abs() < 1e-6);
                assert!((bottom(610., 770.) - 63.).abs() < 1e-6);
                assert_eq!(bottom(765., 810.), 0.);
            }
        }
    }

    #[test]
    fn preview_panel_limits_width_and_translates_hits_and_rewards() {
        for (w, h, goal) in [
            (844., 390., 760.),
            (1120., 670., 963.2),
            (1366., 768., 1027.84),
            (1920., 1080., 1140.),
        ] {
            for d in [1., 1.25, 2., 3.] {
                let p = Panel::fit(w * d, h * d, d, 1.);
                assert!((760. * p.scale / d - goal).abs() < 0.01);
            }
        }
        for (w, h) in [
            (844., 390.),
            (1120., 670.),
            (1920., 1080.),
            (390., 844.),
            (2400., 560.),
        ] {
            for d in [1., 2., 3.] {
                let p = Panel::fit(w * d, h * d, d, 1.);
                assert!(p.left > 0. && 760. * p.scale <= 1140. * d);
                assert!((p.point([380., 0.])[0] - w * d * 0.5).abs() <= 0.5);
                assert_eq!(p.bottom_at(p.left - 1.), 0.);
                assert_eq!(p.bottom_at(w * d - 1.), 0.);
                let [x, y, width, height] = p.rect([4., 0., 237., 37.]);
                let [gold, top] = p.point([25., 19.]);
                assert!((x..x + width).contains(&gold) && (y..y + height).contains(&top));
                assert!(p.bottom_at(gold) > top);
                assert_eq!(p.bottom_at(p.point([550., 30.])[0]), 63. * p.scale);
            }
        }
    }

    #[test]
    fn manual_size_is_relative_to_auto_and_keeps_actions_in_view() {
        for d in [1., 1.5, 2., 3.] {
            for (w, h) in [(640., 320.), (844., 390.), (1120., 670.), (1920., 1080.)] {
                let panel = |factor| Panel::fit(w * d, h * d, d, factor);
                let auto = panel(1.);
                assert_eq!(panel(0.75).scale, auto.scale * 0.75);
                let big = panel(1.3);
                assert!(big.scale >= auto.scale);
                assert!(big.point([760., 0.])[0] <= (w - 7.) * d);
                assert!(big.bottom_at(big.left) <= h * d / 3.);
                if w == 1920. {
                    assert_eq!(big.scale, auto.scale * 1.3);
                }
                for p in [panel(0.75), auto, big] {
                    assert!((p.point([380., 0.])[0] - w * d / 2.).abs() <= 0.5);
                    assert_eq!(p.bottom_at(p.point([580., 20.])[0]), 63. * p.scale);
                }
            }
        }
    }

    #[test]
    fn retina_keeps_controls_the_same_size_in_css_pixels() {
        for (width, height) in [(844, 390), (1920, 1080), (2560, 1440), (390, 844)] {
            let css_scale = scale_at_density(
                &Camera {
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                    width,
                    height,
                },
                1.,
            );
            for density in [1.5, 2., 3.] {
                let camera = Camera {
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                    width: (width as f64 * density) as u32,
                    height: (height as f64 * density) as u32,
                };
                assert!((scale_at_density(&camera, density) / density - css_scale).abs() < 1e-9);
            }
        }
    }
}
