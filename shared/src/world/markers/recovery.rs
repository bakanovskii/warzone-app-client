//! Recovery countdowns share the registration, animation and scale of their pins.
use crate::{
    Camera, Scene,
    interface::primitives as ui,
    interface::{Action, Node, View},
};

pub(super) struct Marker<'a> {
    pub uid: &'a str,
    pub index: usize,
    pub icon: Node,
    pub recovering: bool,
    pub remaining: i64,
}

// A newly wounded unit uses a clock even for a full day.
pub(super) fn timer(scene: &Scene, remaining: i64) -> String {
    if remaining == crate::unit_recovery::WINDOW && remaining >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            remaining / 3600,
            remaining / 60 % 60,
            remaining % 60
        )
    } else {
        super::timer(scene, remaining)
    }
}

type Rect = [f64; 4];

fn overlap([x, y, w, h]: Rect, [a, b, c, d]: Rect) -> f64 {
    ((x + w).min(a + c) - x.max(a)).max(0.) * ((y + h).min(b + d) - y.max(b)).max(0.)
}

impl Marker<'_> {
    fn caption(&self, russian: bool) -> &'static str {
        match (self.recovering, russian) {
            (true, true) => msg!(recovery.treatment, ru),
            (false, true) => msg!(recovery.time_until_loss, ru),
            (true, false) => "Healing",
            (false, false) => "Until loss",
        }
    }

    // Open outwards for the usual adjacent pair. Try the other side or the
    // space above the pin when a neighbour or the edge would cover the text.
    fn place(&self, camera: &Camera, occupied: &[Rect]) -> (Rect, f64) {
        let [x, y, w, h] = self.icon.rect;
        let s = h / 29.;
        let cx = x + w / 2.;
        let width = if self.remaining >= 3600 {
            62.
        } else if self.recovering {
            47.
        } else {
            54.
        } * s;
        let height = 28. * s;
        let left = (cx - 6. * s - width, y - s * 0.5, -1.);
        let right = (cx + 6. * s, y - s * 0.5, 1.);
        let above = (cx - width / 2., y - height, 0.);
        let options = if self.recovering {
            [left, right, above]
        } else {
            [right, left, above]
        };
        let mut best = ([0.; 4], 0.);
        let mut cost = f64::INFINITY;
        for (px, py, side) in options {
            let tx = px.clamp(0., (camera.width as f64 - width).max(0.));
            let ty = py.clamp(0., (camera.height as f64 - height).max(0.));
            // Keep the label attached to its pin when entering or leaving the
            // viewport. Penalise clipped candidates without pinning to an edge.
            let rect = [tx, py, width, height];
            let clipped = (tx - px).abs() * height + (ty - py).abs() * width;
            let score = clipped * 2.
                + occupied
                    .iter()
                    .filter(|&&other| other != self.icon.rect)
                    .map(|&other| overlap(rect, other))
                    .sum::<f64>();
            if score < cost {
                cost = score;
                best = (rect, side);
                if score == 0. {
                    break;
                }
            }
        }
        best
    }
}

pub(super) fn draw(
    view: &mut View,
    scene: &Scene,
    camera: &Camera,
    patients: Vec<Marker<'_>>,
    russian: bool,
    rise: f64,
) {
    // All recovery pins use the same scale. Apply one whole-pixel translation
    // after layout: text is rasterised on integer coordinates, fills truncate
    // and textures sample fractional coordinates. Independent rounding makes
    // the two rows move on different frames.
    let dy = -(rise * patients[0].icon.rect[3] / 29.).round();
    let frame = scene
        .interface
        .as_ref()
        .and_then(|ui| ui.symbols.get("world_working"))
        .and_then(|symbol| {
            symbol
                .nodes
                .iter()
                .find(|n| n.kind == "image" && n.parents.is_empty())
        });
    let mut occupied: Vec<_> = patients.iter().map(|p| p.icon.rect).collect();
    for p in &patients {
        let (mut rect, side) = p.place(camera, &occupied);
        occupied.push(rect);
        rect[1] += dy;
        let [x, y, w, h] = rect;
        let s = p.icon.rect[3] / 29.;
        let id = |suffix: &str| format!("world:{}:{suffix}", p.uid);
        let inset = if frame.is_some() { 1.5 * s } else { 0. };
        let fill = [x + inset, y + inset, w - 2. * inset, h - 2. * inset];
        ui::draw(
            view,
            ui::solid(
                &id("recovery_bg"),
                fill,
                if frame.is_some() { 0x796041 } else { 0x3c3020 },
            ),
            1.,
            None,
        );
        if let Some(frame) = frame {
            let mut rim = frame.clone();
            rim.rect = rect;
            rim.id = id("recovery_frame");
            ui::draw(view, rim, 1., None);
        }
        let text = timer(scene, p.remaining);
        let tint = if p.recovering { 0xd8ff58 } else { 0xff9272 };
        for (key, value, top, size, color) in [
            (
                "recovery_caption",
                p.caption(russian).to_owned(),
                1.5,
                9.5,
                tint,
            ),
            ("recovery_timer", text, 11., 12.5, 0xffffff),
        ] {
            let bounds = [
                x + (7.5 + side * 3.5) * s,
                y + top * s,
                w - 15. * s,
                (size + 2.) * s,
            ];
            let mut label = ui::label(&id(key), value, bounds, size * s, color, "center");
            label.font_family = "Franklin Gothic Demi Cond".into();
            label.bold = false;
            label.shadow = Some(ui::row_text_effect(0, 1., 0.35 * s, 0.65 * s));
            ui::draw(view, label, 1., None);
        }
        super::marker_hit(
            view,
            scene,
            camera,
            [x, y, x + w, y + h],
            Action::RecoverUnit(p.index),
        );
    }
    // Draw and hit-test the original pins on top even in a crowded group.
    for mut p in patients {
        p.icon.rect[1] += dy;
        let [x, y, w, h] = p.icon.rect;
        ui::draw(view, p.icon, 1., None);
        super::marker_hit(
            view,
            scene,
            camera,
            [x, y, x + w, y + h],
            Action::RecoverUnit(p.index),
        );
    }
}
