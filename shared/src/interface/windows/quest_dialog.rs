//! The 009 quest log and 012 completion card for the local OK preview.
//! All objective eligibility, progress, routes and claims stay in the native model.
use super::{
    Action, Camera, Config, Hit, Scene, State, View, award_group, daily_icons, exercise_copy,
    interface,
};
use crate::{
    interface::{Node, pvp},
    systems::Quest,
};
use rusttype::{Font, Scale, point};
use std::sync::OnceLock;

macro_rules! png {
    ($name:literal) => {
        include_bytes!(concat!(
            env!("WARZONE_HUD_PREVIEW"),
            "/quests/",
            $name,
            ".png"
        ))
        .as_slice()
    };
}

/// Only compiled in the local preview. These names never enter the scene or a save.
pub fn quest_png(texture: &str) -> Option<&'static [u8]> {
    Some(match texture.strip_prefix("ok:quest:")? {
        "hq" => include_bytes!(concat!(
            env!("WARZONE_BUILD_INPUTS"),
            "/data/ui/icons/bc_gui_011_custom_quest_icon/exercises_x/bc_gui_011_custom_quest_icon_headquarters_i.png"
        )),
        "cannon" => include_bytes!(concat!(
            env!("WARZONE_BUILD_INPUTS"),
            "/data/ui/icons/bc_gui_011_custom_quest_icon/exercises_x/bc_gui_011_custom_quest_icon_cannon_turret_i.png"
        )),
        "window" => png!("window"),
        "thinking" => png!("thinking"),
        "happy" => png!("happy"),
        "ring" => png!("ring"),
        "rule" => png!("rule"),
        "show" => png!("show"),
        "ok" => png!("ok"),
        "close" => png!("close"),
        "tick" => png!("tick"),
        "reward" => png!("reward"),
        "banner" => png!("win-8"),
        "win-12" => png!("win-12"),
        "win-13" => png!("win-13"),
        "win-14" => png!("win-14"),
        "win-15" => png!("win-15"),
        "win-16" => png!("win-16"),
        "win-17" => png!("win-17"),
        "win-18" => png!("win-18"),
        _ => return None,
    })
}

const PT: &str = "PT Sans";
const DEMI: &str = "Franklin Gothic Demi Cond";
const MEDIUM: &str = "Franklin Gothic Medium Cond";

// Match the renderer's advance, including kerning. Reserve the full paragraph
// before placing the hint or rule, even when a translated mission name wraps.
fn height(text: &str, width: f64, size: f64, italic: bool) -> f64 {
    if text.is_empty() {
        return 0.;
    }
    static FONTS: OnceLock<[Font<'static>; 2]> = OnceLock::new();
    let font = &FONTS.get_or_init(|| {
        [
            include_bytes!(env!("WARZONE_FONT_PT_BOLD")).as_slice(),
            include_bytes!(env!("WARZONE_FONT_PT_ITALIC")).as_slice(),
        ]
        .map(|bytes| Font::try_from_bytes(bytes).expect("PT Sans quest font"))
    })[italic as usize];
    let m = font.v_metrics_unscaled();
    let scale = Scale::uniform(size as f32 * (m.ascent - m.descent) / font.units_per_em() as f32);
    let lines = crate::interface_text::wrap_source_text(text, true, width, |s| {
        if s.chars().any(|c| ('\u{2e80}'..='\u{9fff}').contains(&c)) {
            return s.chars().count() as f64 * size;
        }
        font.layout(s, scale, point(0., 0.)).last().map_or(0., |g| {
            g.position().x as f64 + g.unpositioned().h_metrics().advance_width as f64
        })
    });
    lines.len() as f64 * (size + 2.) + 3.
}

struct Row {
    text: String,
    hint: String,
    progress: i64,
    done: bool,
    show: bool,
    text_h: f64,
    hint_h: f64,
    height: f64,
}

struct Paper<'a> {
    view: &'a mut View,
    origin: [f64; 2],
    scale: f64,
    viewport: [f64; 4],
    w: f64,
    h: f64,
}

impl Paper<'_> {
    fn draw(&mut self, mut node: Node) {
        node.rect[0] += self.origin[0];
        node.rect[1] += self.origin[1];
        let clip = (self.view.scroll_max > 0.).then_some(self.viewport);
        pvp::draw(self.view, node, self.scale, clip);
    }

    fn image(&mut self, name: &str, rect: [f64; 4], source: Option<[u32; 4]>) {
        let mut node = pvp::panel_node(name, rect, "image");
        node.texture = format!("ok:quest:{name}");
        node.source = source;
        if matches!(name, "close" | "show" | "ok") {
            node.parents.push("source_button_background".into());
        }
        self.draw(node);
    }

    fn hit(&mut self, action: Action, [x, y, w, h]: [f64; 4]) {
        let x = x + self.origin[0];
        let y = y + self.origin[1];
        let bottom = (y + h).min(self.viewport[3]);
        let top = y.max(0.);
        if bottom > top {
            self.view.hits.push(Hit {
                rect: [x, top, w, bottom - top].map(|v| v * self.scale),
                action,
            });
        }
    }

    fn icon(&mut self, node: &Node, cx: f64, cy: f64, size: f64) {
        let mut icon = node.clone();
        let k = size / icon.rect[2].max(icon.rect[3]).max(1.);
        let w = icon.rect[2] * k;
        let h = icon.rect[3] * k;
        icon.rect = [cx - w / 2., cy - h / 2., w, h];
        self.draw(icon);
    }

    fn copy(&mut self, id: &str, text: String, rect: [f64; 4], size: f64, color: u32) {
        if text.is_empty() {
            return;
        }
        let mut rect = rect;
        // PT Sans has room above its capitals in addition to the line gap.
        rect[1] -= 1.5 + 1. / self.scale;
        let mut node = pvp::label(id, text, rect, size, color, "left");
        node.multiline = true;
        node.italic = id == "hinttext_txt";
        node.bold = !node.italic;
        self.draw(node);
    }

    fn label(
        &mut self,
        id: &str,
        text: &str,
        [cx, cy, width]: [f64; 3],
        size: f64,
        color: u32,
        face: &str,
    ) {
        // Ink midlines in em, measured on the shipped faces. The renderer
        // adds half a physical pixel in X and one in Y to centered labels.
        let midline = match face {
            PT => 0.75,
            DEMI => 0.585,
            MEDIUM => 0.667,
            _ => 0.68,
        };
        let rect = [
            cx - width / 2. - 0.5 / self.scale,
            cy - size * midline - 1. / self.scale,
            width,
            size * 1.5 + 2.,
        ];
        let mut n = pvp::label(id, text.into(), rect, size, color, "center");
        n.font_family = face.into();
        n.bold = face == PT;
        n.shadow = Some(pvp::row_text_effect(0x261604, 1., 1., 1.));
        if face != MEDIUM {
            n.glow = Some(pvp::row_text_effect(0x342507, 1., 0., 0.));
        }
        self.draw(n);
    }

    fn frame(&mut self, tail: f64) {
        // Preserve the header and camouflage. Only the empty white panel extends.
        for (y, h, sy, sh) in [
            (0., 75., 0, 150),
            (75., self.h - 75. - tail, 150, 494),
            (self.h - tail, tail, 644, 376),
        ] {
            if self.w == 620. {
                self.image("window", [0., y, self.w, h], Some([0, sy, 1240, sh]));
            } else {
                // Preserve both end caps, including the 28 × 27 close recess.
                for (x, w, sx, sw) in [
                    (0., 60., 0, 120),
                    (60., self.w - 120., 120, 1000),
                    (self.w - 60., 60., 1120, 120),
                ] {
                    self.image("window", [x, y, w, h], Some([sx, sy, sw, sh]));
                }
            }
        }
    }

    fn awards(&mut self, c: &Config, q: &Quest, title: &str, compact: bool) {
        let unit = (self.w / q.awards.len().max(1) as f64).min(if compact { 67. } else { 80. });
        let cy = self.h - if compact { 74. } else { 82. };
        let row = &c.symbols["quests_bottom"];
        self.label(
            "rewards_caption_txt",
            title,
            [self.w / 2., cy - unit / 2. - 12., self.w - 24.],
            16.,
            0xffda25,
            MEDIUM,
        );
        for (i, award) in q.awards.iter().enumerate() {
            let cx = self.w / 2. + (i as f64 + 0.5 - q.awards.len() as f64 / 2.) * unit;
            let size = unit * 1.05;
            self.image("reward", [cx - size / 2., cy - size / 2., size, size], None);
            let art = if award.kind == "item" {
                c.item_icons
                    .get(&award.item_id)
                    .and_then(|s| s.nodes.first())
            } else {
                row.nodes.iter().find(|n| {
                    n.kind == "image"
                        && n.parents
                            .iter()
                            .any(|p| award_group(p) == Some(award.kind.as_str()))
                })
            };
            if let Some(node) = art {
                // Long side and displacement from the PNG midpoint to its
                // alpha centroid at unit 80. The inner rim is at (84, 84) in
                // reward.png; ignore the shadow below it. Steel is item 4804.
                let (side, dx, dy) = match (award.kind.as_str(), award.item_id) {
                    ("playMoney", _) => (48., 0.25, -0.51),
                    ("realMoney", _) => (58., 0.83, -1.75),
                    ("experience", _) => (56., -3.28, 0.75),
                    ("fuel", _) => (46., -0.40, 2.88),
                    ("iron", _) => (54., -1.15, -0.87),
                    ("item", 4801) => (52., 0.71, 1.58),
                    ("item", 4802) => (52., 0.78, 1.46),
                    ("item", 4803) => (52., 0.86, 1.67),
                    ("item", 4804) => (52., 3.17, 0.84),
                    ("item", 4805) => (52., 3.11, 0.96),
                    ("item", 4806) => (52., 3.20, 0.73),
                    ("item", 4807) => (52., 0.54, 4.30),
                    ("item", 4808) => (52., -3.97, 0.53),
                    _ => (52., 0., 0.),
                };
                let k = unit / 80.;
                self.icon(node, cx - dx * k, cy - dy * k, side * k);
            }
            self.label(
                "quest_reward_value",
                &award.count,
                [cx, cy + unit * 0.4, unit],
                (unit * 0.265).max(15.),
                0xffffff,
                DEMI,
            );
        }
    }

    fn banner(&mut self, caption: &str, cy: f64, seconds: f64) {
        // SWF 012 holds frame 21 through 33. The first four frames are blank.
        let frame = ((seconds * 24.).max(0.) as usize).min(32) + 1;
        if frame < 5 {
            return;
        }
        let k = ((self.w - 18.) / 500.).min(1.);
        let local = caption == msg!(quest_dialog.completed, ru);
        let dx = match frame {
            5 => 0.4,
            6 => 0.6,
            7 => 0.8,
            9 | 11 => 0.96,
            10 => 0.92,
            13 | 15 if !local => 0.98,
            14 if !local => 0.96,
            _ => 1.,
        };
        let name = match frame {
            12 if local => "win-12",
            13 if local => "win-13",
            14 if local => "win-14",
            15 if local => "win-15",
            16 | 19 if local => "win-16",
            18 | 20 if local => "win-18",
            17.. if local => "win-17",
            _ => "banner",
        };
        let w = 500. * dx * k;
        self.image(
            name,
            [(self.w - w) / 2., cy - 22. * k, w, 46. * k],
            Some([184, 122, 1000, 92]),
        );
        if !local && frame >= 12 {
            let bounce = match frame {
                12 => 0.2,
                13 => 0.53,
                14 => 0.87,
                15 => 1.2,
                16 | 19 => 1.1,
                18 | 20 => 1.05,
                _ => 1.,
            };
            self.label(
                "quest_completed_txt",
                caption,
                [self.w / 2., cy, self.w - 24.],
                36. * k * bounce,
                0xffd200,
                "Franklin Gothic Heavy",
            );
        }
    }
}

pub(super) fn build(
    v: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    q: &Quest,
    scroll: f64,
    elapsed: f64,
) {
    let c = scene.interface.as_ref().unwrap();
    let done = state.quest_ready(scene, q);
    let density = crate::browser::display_density();
    let width = f64::from(camera.width);
    let screen = f64::from(camera.height);
    let narrow = width < 560. * density && screen > width;
    let compact = !narrow && screen < 500. * density;
    let w = if narrow {
        (width / density - 12.).clamp(320., 540.)
    } else {
        620.
    };
    let small_head = narrow || compact;
    let desc_x = if small_head { 114. } else { 208. };
    let desc_w = w - desc_x - 20.;
    let copy_x = if narrow { 86. } else { 114. };
    let copy_w = w - copy_x - if narrow { 17. } else { 174. };
    let key = format!("#QUEST_{}_{}", q.id, if done { "COMPLETE" } else { "TEXT" });
    let desc = interface::lang(scene, &key, "");
    let silent = done && desc.is_empty();
    let desc_text_h = height(desc, desc_w, 16., false);
    let desc_h = if silent {
        0.
    } else {
        (desc_text_h + 14.).max(if small_head { 70. } else { 112. })
    };
    let mut rows = Vec::new();
    if !done {
        for (i, goal) in q.exercises.iter().enumerate() {
            let text = if goal.text.starts_with('#') {
                String::new()
            } else {
                exercise_copy(scene, goal, &goal.text)
            };
            let hint = exercise_copy(scene, goal, &goal.hint);
            let text_h = height(&text, copy_w, 17., false);
            let hint_h = height(&hint, copy_w, 15., true);
            let (progress, ready) = state.exercise_progress(scene, q, i);
            let show = crate::quest_navigation::visible(scene, state, q.id, i);
            let row_h = (text_h + hint_h + 13.).max(if small_head { 80. } else { 94. });
            rows.push(Row {
                text,
                hint,
                progress,
                done: ready,
                show,
                text_h,
                hint_h,
                height: row_h + if narrow && (show || ready) { 40. } else { 0. },
            });
        }
    }

    let tail = if compact { 160. } else { 188. };
    let banner_h = if silent {
        72.
    } else if done {
        52.
    } else {
        0.
    };
    let content = 40. + desc_h + rows.iter().map(|r| r.height).sum::<f64>() + banner_h;
    let h = content + tail - 18.;
    let top = if silent {
        6.
    } else if small_head {
        49.
    } else {
        78.
    };
    let total = h + top + 29.;
    // Let the two standard rows fit a 640 × 360 canvas including the OK
    // button. Very long translations can still scroll without shrinking type.
    let minimum = if compact { 0.72 } else { 0.76 };
    let scale = (width / (w + if narrow { 12. } else { 56. }))
        .min((screen / total).max(minimum * density))
        .min(if narrow { density } else { density * 1.16 });
    v.draw_direct = true;
    v.scroll_max = (total * scale - screen).floor().max(0.);
    let origin = [
        (width / scale - w) / 2.,
        (screen / scale - total).max(0.) / 2. + top - scroll.clamp(0., v.scroll_max) / scale,
    ];
    v.popup_shade(&c.symbols["quests"].nodes[0], camera);
    // Keep the original target list only when there is room beside the card.
    if !done && origin[0] * scale > crate::hud::scale(camera) * 70. + 24. * scale {
        super::quest_badges(v, scene, state, camera, true);
    }
    let mut paper = Paper {
        view: v,
        origin,
        scale,
        viewport: [0., 0., width / scale, screen / scale],
        w,
        h,
    };
    paper.frame(tail);
    if !silent {
        let portrait = if small_head {
            [-20., -47., 128., 131.]
        } else {
            [-26., -74., 220., 225.]
        };
        paper.image(if done { "happy" } else { "thinking" }, portrait, None);
    }
    let inset = if silent {
        60.
    } else if small_head {
        96.
    } else {
        126.
    };
    let header_w = w - 2. * inset;
    let mut title_size = if narrow { 17. } else { 20. };
    while title_size > 10. && height(&q.name, header_w, title_size, false) > 40. {
        title_size -= 1.;
    }
    let title_h = height(&q.name, header_w, title_size, false);
    paper.label(
        "header_txt",
        &q.name,
        [w / 2., 19.5, header_w],
        title_size,
        0xffd200,
        PT,
    );
    if title_h > title_size + 5. {
        let title = &mut paper.view.draws.last_mut().unwrap().node;
        title.rect[1] -= (title_h - title_size - 5.) * scale / 2.;
        title.rect[3] = title_h * scale;
        title.multiline = true;
    }
    // Socket bounds in the 1240 px artwork are [1136,1192) × [12,66).
    let close_x = w - 38.;
    paper.image("close", [close_x - 12., 7.5, 24., 24.], None);
    paper.hit(Action::Close, [close_x - 20., -0.5, 40., 40.]);
    paper.copy(
        "captiontop_txt",
        desc.to_owned(),
        [
            desc_x,
            40. + (desc_h - desc_text_h) / 2.,
            desc_w,
            desc_text_h,
        ],
        16.,
        0x54513d,
    );
    let mut y = 40. + desc_h;
    let badge = if small_head { 64. } else { 80. };
    for (i, row) in rows.into_iter().enumerate() {
        let goal = &q.exercises[i];
        let body = row.height
            - if narrow && (row.show || row.done) {
                40.
            } else {
                0.
            };
        let cy = y + body / 2. + 1.;
        let cx = if narrow { 45. } else { 58. };
        paper.image("rule", [copy_x, y, copy_w, 1.], Some([0, 10, 1208, 2]));
        paper.image(
            "ring",
            [cx - badge / 2., cy - badge / 2., badge, badge],
            None,
        );
        if let Some(node) = c
            .exercise_icons
            .get(&goal.icon)
            .and_then(|s| s.nodes.first())
        {
            let side = if goal.icon.contains("_iron_") {
                49.
            } else {
                58.
            };
            paper.icon(node, cx, cy - 1., side * badge / 80.);
        }
        if !row.done {
            let value = format!("{}/{}", row.progress.min(goal.value), goal.value);
            let size = (badge * 1.8 / value.len() as f64).min(16.);
            paper.label(
                "counter_txt",
                &value,
                [cx, cy + badge * 0.4, badge + 14.],
                size,
                0xffd200,
                DEMI,
            );
        }
        let text_y = cy - (row.text_h + row.hint_h + 2.) / 2.;
        paper.copy(
            "description_txt",
            row.text,
            [copy_x, text_y, copy_w, row.text_h],
            17.,
            0x483919,
        );
        paper.copy(
            "hinttext_txt",
            row.hint,
            [copy_x, text_y + row.text_h + 2., copy_w, row.hint_h],
            15.,
            0x796e53,
        );
        let x = w - 89.;
        let action_y = if narrow { y + row.height - 23. } else { cy };
        if row.done {
            paper.image("tick", [x - 21., action_y - 19., 42., 38.], None);
        } else if row.show {
            let button = [x - 79., action_y - 20., 158., 40.];
            paper.image("show", button, None);
            paper.label(
                "show_btn_txt",
                interface::lang(scene, "#show_button", "Show"),
                [x, action_y, 139.],
                16.,
                0xffffff,
                DEMI,
            );
            paper.hit(Action::ShowQuest(q.id, i), button);
        }
        y += row.height;
    }
    if done {
        // Without dialogue the lower bevel extends beyond the logical
        // banner slot. Centre the ribbon on the visible white panel.
        let cy = y + banner_h / 2. + if silent { 4.5 } else { 0. };
        paper.banner(
            interface::lang(scene, "#QUEST_COMPLETED", "Completed"),
            cy,
            elapsed,
        );
    }
    paper.awards(
        c,
        q,
        interface::lang(scene, "#YOUR_REWARD_IS", msg!(quest_dialog.reward, en)),
        compact,
    );
    let ok = [w / 2. - 74., h - 31., 148., 50.];
    paper.image("ok", ok, None);
    paper.label(
        "ok_btn_txt",
        interface::lang(scene, "#ok", "OK"),
        [w / 2., h - 6., 125.],
        22.,
        0xffffff,
        DEMI,
    );
    paper.hit(
        if done {
            Action::ClaimQuest(q.id)
        } else {
            Action::Close
        },
        ok,
    );
}

impl Paper<'_> {
    // The white body uses the original PT Sans ink without the header's dark shadow.
    fn daily_label(
        &mut self,
        id: &str,
        text: &str,
        pos: [f64; 3],
        size: f64,
        color: u32,
        face: &str,
    ) {
        self.label(id, text, pos, size, color, face);
        if let Some(draw) = self.view.draws.last_mut() {
            draw.node.shadow = None;
            draw.node.glow = None;
        }
    }
}

pub(crate) fn daily(v: &mut View, scene: &Scene, state: &State, camera: &Camera, now: i64) -> bool {
    let (Some(c), Some(task)) = (scene.interface.as_ref(), crate::daily::current(state)) else {
        return false;
    };
    let english = state.language_id() == 0;
    let q = task.quest(english);
    let ready = task.ready();
    let tr = |ru, en| if english { en } else { ru };
    let width = f64::from(camera.width);
    let screen = f64::from(camera.height);
    let density = crate::browser::display_density();
    let narrow = width < 560. * density && screen > width;
    let compact = !narrow && screen < 500. * density;
    // Keep the entire claim strip in the viewport, including on landscape phones.
    let (w, h, top, tail, rows_top, row_h) = if narrow {
        (
            (width / density - 12.).clamp(340., 540.),
            536.,
            35.,
            188.,
            113.,
            81.,
        )
    } else if compact {
        (620., 448., 33., 153., 94., 65.)
    } else {
        (620., 556., 62., 188., 126., 248. / 3.)
    };
    let total = h + top + 23.;
    let scale = (width / (w + if narrow { 12. } else { 46. }))
        .min(screen / total)
        .min(1.16 * density);
    let origin = [
        (width / scale - w) / 2.,
        (screen / scale - total) / 2. + top,
    ];
    super::modal(v);
    v.scroll_max = 0.;
    v.draw_direct = true;
    v.popup_shade(&c.symbols["quests"].nodes[0], camera);
    let mut p = Paper {
        view: v,
        origin,
        scale,
        viewport: [0., 0., width / scale, screen / scale],
        w,
        h,
    };
    p.frame(tail);
    let small = narrow || compact;
    let portrait = if small {
        [-8., -30., 108., 110.45]
    } else {
        [-18., -59., 189., 193.3]
    };
    p.image(if ready { "happy" } else { "thinking" }, portrait, None);
    p.label(
        "header_txt",
        &q.name,
        [
            w / 2. + if narrow { 18. } else { 0. },
            19.5,
            w - if narrow { 155. } else { 280. },
        ],
        if narrow { 18. } else { 21. },
        0xffd200,
        PT,
    );
    let close = w - 38.;
    p.image("close", [close - 12., 7.5, 24., 24.], None);
    p.hit(Action::Close, [close - 20., -0.5, 40., 40.]);
    let x = if small { 97. } else { 155. };
    let center = (w + x - 12.) / 2.;
    let title = if ready {
        tr(
            msg!(daily_fallback.mission_complete, ru),
            msg!(daily_fallback.mission_complete, en),
        )
    } else {
        task.instruction(english)
    };
    let size = if narrow {
        16.
    } else if compact {
        20.
    } else {
        23.
    };
    let intro_y = if compact {
        54.
    } else {
        (rows_top + 40.) / 2. - 13.
    };
    p.daily_label(
        "daily_goal",
        title,
        [center, intro_y, w - x - 12.],
        size,
        0x503b1a,
        PT,
    );
    let timer_y = rows_top - if compact { 16. } else { 26. };
    let half = if narrow { 102. } else { 122. };
    if let Some(clock) = daily_icons::objective(c, "clock") {
        p.icon(
            &clock,
            center - half + 10.,
            timer_y,
            if narrow { 17. } else { 20. },
        );
    }
    let time_label = format!(
        "{}  {}",
        tr(
            msg!(quest_dialog.refresh_countdown, ru),
            msg!(quest_dialog.refresh_countdown, en)
        ),
        daily_icons::clock(now)
    );
    p.daily_label(
        "daily_timer",
        &time_label,
        [center + 12., timer_y, half * 2. - 20.],
        if narrow { 14. } else { 16. },
        0x795b35,
        PT,
    );
    let pad = if narrow { 13. } else { 35. };
    let badge = if small { 57. } else { 70. };
    let copy_x = pad + badge + if narrow { 6. } else { 18. };
    let counter = if narrow { 68. } else { 97. };
    let counter_x = w - pad - counter / 2.;
    let copy_w = w - pad - counter - copy_x - 5.;
    for (i, goal) in q.exercises.iter().enumerate() {
        let y = rows_top + i as f64 * row_h;
        let cy = y + row_h / 2.;
        let left = if i == 0 && !small { 143. } else { pad };
        p.image(
            "rule",
            [left, y, w - left - pad, 1.],
            Some([0, 10, 1208, 2]),
        );
        p.image("ring", [pad, cy - badge / 2., badge, badge], None);
        if let Some(icon) = daily_icons::objective(c, &goal.icon) {
            // Centre the painted silhouette, including art with asymmetric transparent margins.
            // Values are alpha centroids in percent of the source image, as in the mockup.
            let (ax, ay) = match goal
                .icon
                .trim_start_matches("bc_gui_011_custom_quest_icon_")
            {
                "headquarters" => (47.84, 50.46),
                "minition_factory" => (40.74, 57.47),
                "academy" => (53.06, 56.21),
                "cannon_turret" => (47.21, 51.42),
                "minigun_turret" => (50.31, 51.98),
                "oil_derricksL1" => (43.97, 58.82),
                "mineL1" => (50.06, 55.70),
                "scoutL1" => (42.53, 48.49),
                "trooperL1" => (40.71, 49.47),
                "sniperL1" => (41.94, 50.87),
                "bmp" => (47.86, 50.21),
                "tank" => (43.45, 57.59),
                "badge" => (50.65, 52.13),
                "golden" => (49.51, 46.51),
                "star" => (49.42, 54.49),
                "fuel" => (48.9, 56.25),
                "iron" => (47.87, 47.88),
                _ => (50., 50.),
            };
            let size = badge * if goal.icon == "star" { 0.67 } else { 0.74 };
            let k = size / icon.rect[2].max(icon.rect[3]).max(1.) / 100.;
            p.icon(
                &icon,
                pad + badge / 2. + (50. - ax) * icon.rect[2] * k,
                cy + (50. - ay) * icon.rect[3] * k,
                size,
            );
        }
        let count = task.counts[i].min(goal.value);
        let done = count >= goal.value;
        let color = if done {
            0x538005
        } else if ready {
            0x897c6a
        } else {
            0x564226
        };
        let font = if narrow { 17. } else { 20. };
        let text_h = height(&goal.text, copy_w, font, false);
        p.copy(
            "description_txt",
            goal.text.clone(),
            [copy_x, cy - text_h / 2., copy_w, text_h],
            font,
            color,
        );
        if done {
            let size = if narrow { 34. } else { 42. };
            p.image(
                "tick",
                [counter_x - size / 2., cy - size * 0.45, size, size * 0.90],
                None,
            );
        } else if ready {
            p.daily_label(
                "optional_txt",
                tr(
                    msg!(daily_fallback.optional, ru),
                    msg!(daily_fallback.optional, en),
                ),
                [counter_x, cy, counter],
                if narrow { 11. } else { 14. },
                0x796e60,
                PT,
            );
        } else {
            // The mockup gives the current count more emphasis, aligned on a single baseline.
            let value = count.to_string();
            let target = format!("/{}", goal.value);
            let left = 0.512 * value.len() as f64;
            let right = (0.512 * (target.len() - 1) as f64 + 0.53) * 0.75;
            let size = ((counter - 3.) / (left + right)).min(if narrow { 21. } else { 28. });
            p.daily_label(
                "counter_txt",
                &value,
                [counter_x - (size * right + 1.) / 2., cy, size * left + 2.],
                size,
                0x513e1c,
                DEMI,
            );
            p.daily_label(
                "target_txt",
                &target,
                [
                    counter_x + (size * left + 1.) / 2.,
                    cy + size * 0.085,
                    size * right + 2.,
                ],
                size * 0.75,
                0x988768,
                DEMI,
            );
        }
    }
    p.awards(
        c,
        &q,
        tr(
            msg!(levelup.reward_title, ru),
            msg!(levelup.reward_title, en),
        ),
        compact,
    );
    let button = [w / 2. - 74., h - 31., 148., 50.];
    let (label, action) = super::daily_button(state, &task);
    p.image("ok", button, None);
    p.label(
        "ok_btn_txt",
        label,
        [w / 2., h - 6., 125.],
        22.,
        0xffffff,
        DEMI,
    );
    p.hit(action, button);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn intersects([x, y, w, h]: [f64; 4], [a, b, c, d]: [f64; 4]) -> bool {
        x < a + c && a < x + w && y < b + d && b < y + h
    }

    fn midpoint([x, y, w, h]: [f64; 4]) -> [f64; 2] {
        [x + w / 2., y + h / 2.]
    }

    // Measure the actual Flash replacement, not the IPA rectangle alone.
    fn alpha_center(pack: &Path, node: &Node) -> [f64; 2] {
        let data = std::fs::read(pack.join(&node.texture)).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(data))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        let mut mass = 0.;
        let mut sum = [0., 0.];
        let width = info.width as usize;
        for (i, p) in buf[..info.buffer_size()].chunks_exact(4).enumerate() {
            let a = f64::from(p[3]);
            mass += a;
            sum[0] += a * ((i % width) as f64 + 0.5);
            sum[1] += a * ((i / width) as f64 + 0.5);
        }
        let [x, y, w, h] = node.rect;
        [
            x + w * sum[0] / (mass * f64::from(info.width)),
            y + h * sum[1] / (mass * f64::from(info.height)),
        ]
    }

    #[test]
    fn quest_rewards_align_ink_and_quantities_with_the_inner_rim() {
        let path = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&path).unwrap();
        let state = State::seed(&scene, "quest-window".into()).unwrap();
        let mut q = (*state.active_quests(&scene)[0]).clone();
        let c = scene.interface.as_ref().unwrap();
        let rewards = ["playMoney", "realMoney", "experience", "fuel", "iron"]
            .into_iter()
            .map(|kind| (kind, 0))
            .chain((4801..=4808).map(|id| ("item", id)));
        q.awards = rewards
            .map(|(kind, item_id)| crate::systems::Award {
                kind: kind.into(),
                item_id,
                count: "15".into(),
            })
            .collect();
        for (unit, scale) in [(80., 1.), (67., 0.8)] {
            let mut view = View::default();
            let mut paper = Paper {
                view: &mut view,
                origin: [0., 0.],
                scale,
                viewport: [0., 0., 1200., 500.],
                w: 1200.,
                h: 500.,
            };
            paper.awards(c, &q, "Reward", unit < 80.);
            assert_eq!(view.draws.len(), 1 + 3 * q.awards.len());
            for (draws, award) in view.draws[1..].chunks_exact(3).zip(&q.awards) {
                let [cx, cy] = midpoint(draws[0].node.rect);
                let icon = &draws[1].node;
                let [x, y] = alpha_center(&path, icon);
                assert!((x - cx).abs() < 0.02 && (y - cy).abs() < 0.02, "{award:?}");
                assert!((midpoint(draws[2].node.rect)[0] + 0.5 - cx).abs() < 0.01);
                if matches!(award.kind.as_str(), "item" | "iron") {
                    let size = if award.kind == "item" { 52. } else { 54. };
                    assert!(
                        (icon.rect[2].max(icon.rect[3]) - size * unit * scale / 80.).abs() < 0.01
                    );
                }
            }
        }
    }

    #[test]
    fn silent_quest_completion_centres_the_ribbon_without_shrinking_rewards() {
        let path = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&path).unwrap();
        scene.select_language(1).unwrap();
        let mut state = State::seed(&scene, "quest-window".into()).unwrap();
        for id in [6, 4] {
            let q = scene
                .progression
                .as_ref()
                .unwrap()
                .quests
                .iter()
                .find(|q| q.id == id)
                .unwrap();
            for i in 0..q.exercises.len() {
                state
                    .systems
                    .as_mut()
                    .unwrap()
                    .set(format!("Q{id}T{i}"), 99);
            }
            let silent = id == 6;
            for (width, height) in [(1120, 670), (640, 360), (390, 844)] {
                let camera = Camera {
                    width,
                    height,
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                };
                let mut v = View::default();
                build(&mut v, &scene, &state, &camera, q, 0., 1.4);
                let rect = |name: &str| {
                    v.draws
                        .iter()
                        .find(|d| d.node.id == name)
                        .unwrap()
                        .node
                        .rect
                };
                let scale = rect("close")[2] / 24.;
                let top = rect("window")[1];
                let ribbon = rect("win-17");
                let center = (ribbon[1] - top + ribbon[3] * 22. / 46.) / scale;
                assert_eq!(v.draws.iter().any(|d| d.node.id == "happy"), !silent);
                assert_eq!(
                    v.draws.iter().filter(|d| d.node.id == "reward").count(),
                    q.awards.len()
                );
                assert!(!intersects(ribbon, rect("reward")));
                let unit = if height < 500 { 67. } else { 80. };
                assert!((rect("reward")[2] / scale - 1.05 * unit).abs() < 0.01);
                assert!(v.hits.iter().any(|h| h.action == Action::ClaimQuest(id)));
                let tail = v
                    .draws
                    .iter()
                    .rev()
                    .find(|d| d.node.id == "window")
                    .unwrap();
                let tail_y = (tail.node.rect[1] - top) / scale;
                if silent {
                    assert!((tail_y - 94.).abs() < 0.01);
                    assert!((center - 80.5).abs() < 0.01);
                } else {
                    assert!((tail_y - center - 8.).abs() < 0.01);
                }
            }
        }
    }

    #[test]
    fn quest_log_routes_and_claims_are_localized() {
        let path = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&path).unwrap();
        for (locale, show) in [(1, "Показать"), (0, "Show")] {
            scene.select_language(locale).unwrap();
            let mut state = State::seed(&scene, "quest-window".into()).unwrap();
            let q = state.active_quests(&scene)[0];
            assert_eq!(q.id, 6);
            for (width, height) in [(1366, 768), (640, 360), (390, 844)] {
                let camera = Camera {
                    width,
                    height,
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                };
                let mut v = View::default();
                assert!(super::super::quests(&mut v, &scene, &state, &camera, 0, 0.));
                assert!(v.modal && v.draw_direct);
                assert!(v.draws.iter().any(|d| d.node.text == show));
                let find = |id: &str| &v.draws.iter().find(|d| d.node.id == id).unwrap().node;
                let title = find("header_txt");
                let close = find("close");
                let scale = close.rect[2] / 24.;
                let [x, y] = midpoint(close.rect);
                let center = f64::from(width) / 2.;
                assert!((midpoint(title.rect)[0] + 0.5 - center).abs() < 0.01);
                assert!((midpoint(find("ok_btn_txt").rect)[0] + 0.5 - center).abs() < 0.01);
                let top = find("window").rect;
                assert!((x - (2. * center - top[0] - 38. * scale)).abs() < 0.01);
                assert!((y - top[1] - 19.5 * scale).abs() < 0.01);
                assert!(v.hits.iter().any(|hit| {
                    let [hx, hy] = midpoint(hit.rect);
                    hit.action == Action::Close && (hx - x).abs() < 0.01 && (hy - y).abs() < 0.01
                }));
                assert_eq!(
                    v.draws.iter().filter(|d| d.node.id == "reward").count(),
                    q.awards.len()
                );
                for i in 0..q.exercises.len() {
                    let action = Action::ShowQuest(q.id, i);
                    assert_eq!(
                        v.hits.iter().any(|hit| hit.action == action),
                        crate::quest_navigation::visible(&scene, &state, q.id, i)
                    );
                }
                for d in &v.draws {
                    let n = &d.node;
                    if n.texture.starts_with("ok:quest:") {
                        assert!(quest_png(&n.texture).is_some());
                    }
                    if n.id == "rule" {
                        assert!(!v.draws.iter().any(|other| other.node.kind == "text"
                            && intersects(n.rect, other.node.rect)));
                    }
                }
                assert!(
                    !v.hits
                        .iter()
                        .any(|hit| matches!(hit.action, Action::ClaimQuest(_)))
                );
            }
            let camera = Camera {
                width: 1280,
                height: 720,
                x: 0.,
                y: 0.,
                zoom: 1.,
            };
            for i in 0..q.exercises.len() {
                state.systems.as_mut().unwrap().set(format!("Q6T{i}"), 99);
            }
            assert!(state.quest_ready(&scene, q));
            let mut v = View::default();
            assert!(super::super::quests_at(
                &mut v, &scene, &state, &camera, 0, 0., 1.4
            ));
            assert!(v.hits.iter().any(|h| h.action == Action::ClaimQuest(6)));
            assert!(
                !v.hits
                    .iter()
                    .any(|h| matches!(h.action, Action::ShowQuest(..)))
            );
            if locale == 0 {
                assert!(v.draws.iter().any(|d| d.node.text == "Completed"));
            } else {
                assert!(v.draws.iter().any(|d| d.node.texture == "ok:quest:win-17"));
            }
        }
    }
}
