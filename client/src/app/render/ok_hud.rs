//! Local OK HUD preview. Each layer retains the Flash registration and filters.
//! Coordinates are measured at double size, labels in original stage points.
use super::*;
use warzone_app_client::{
    hud::{Values, grouped, resource_texture},
    interface::{Action, TextEffect},
    interface_friends, interface_pvp,
};

macro_rules! layer {
    ($name:literal) => {
        include_bytes!(concat!(env!("WARZONE_HUD_PREVIEW"), "/", $name)).as_slice()
    };
}

pub(super) fn grade_image(key: &str) -> Option<&'static [u8]> {
    Some(match key {
        "ok:grade1" => layer!("grade1.png"),
        "ok:grade2" => layer!("grade2.png"),
        "ok:grade3" => layer!("grade3.png"),
        "ok:grade4" => layer!("grade4.png"),
        "ok:grade5" => layer!("grade5.png"),
        _ => return None,
    })
}

pub(super) fn add_fonts(fonts: &mut Vec<Font<'static>>) -> Result<(), String> {
    for bytes in [
        layer!("Medium.ttf"),
        layer!("PT.ttf"),
        layer!("Level.ttf"),
        layer!("Demi.ttf"),
    ] {
        fonts.push(Font::try_from_bytes(bytes).ok_or("Invalid OK HUD font")?);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Face {
    Medium,
    Pt,
    Level,
    Demi,
}

#[derive(Clone, Copy)]
struct LabelStyle {
    face: Face,
    ink: u32,
    rim: u32,
    centered: bool,
}

fn fraction(n: i64, max: i64) -> f64 {
    if max <= 0 {
        return 0.;
    }
    (100. * n as f64 / max as f64).floor().clamp(1., 100.) / 100.
}

// Double-size coordinates. The inner lip of front.png is at x=606 and
// y=100..124. The star starts at x=886 on the centre line of the trough.
fn xp_fill(progress: f64) -> Option<(Rect, [f64; 4])> {
    let p = progress.clamp(0., 1.);
    (p > 0.).then(|| {
        // Reveal the gradient without squeezing its rounded left edge.
        let source = Rect::new(0, 0, (300. * p).ceil() as u32, 20);
        (source, [607., 101., 279. * p, 22.])
    })
}

// Keep the drop in front of the bottom edge of the plate.
const STORE_ICONS: [(&str, [f64; 4]); 2] = [
    ("iron_icon", [1236., 1., 84., 63.]),
    ("oil_icon", [1254., 52., 50., 64.]),
];

// The scout button is exported at 10× the size of the crate medallion.
// Average its fine brass rings in premultiplied colour once, before SDL's
// final linear sample. The original button has a separate cache entry.
fn medallion_pixels(rgba: &mut [u8], side: usize) -> usize {
    let step = (side / 92).max(1);
    if step == 1 || !side.is_multiple_of(step) {
        return side;
    }
    let size = side / step;
    for y in 0..size {
        for x in 0..size {
            let mut rgb = [0; 3];
            let mut alpha = 0;
            for row in y * step..(y + 1) * step {
                let i = (row * side + x * step) * 4;
                for p in rgba[i..i + 4 * step].chunks_exact(4) {
                    let a = usize::from(p[3]);
                    alpha += a;
                    for c in 0..3 {
                        rgb[c] += usize::from(p[c]) * a;
                    }
                }
            }
            let dest = (y * size + x) * 4;
            for c in 0..3 {
                rgba[dest + c] = ((rgb[c] + alpha / 2) / alpha.max(1)) as u8;
            }
            rgba[dest + 3] = ((alpha + step * step / 2) / (step * step)) as u8;
        }
    }
    size
}

impl<'a> Art<'a> {
    // Use the bounded label cache so graphics remain lazy and are evicted
    // normally on small devices. Only the current grade is needed.
    pub(super) fn hud_layer(
        &mut self,
        key: &str,
        data: &'static [u8],
    ) -> Result<&mut Texture<'a>, String> {
        self.label_clock += 1;
        if !self.text.contains_key(key) {
            let mut reader = png::Decoder::new(std::io::Cursor::new(data))
                .read_info()
                .map_err(|e| e.to_string())?;
            let mut buf = vec![0; reader.output_buffer_size().ok_or("HUD layer too large")?];
            let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
            if info.color_type != png::ColorType::Rgba {
                return Err(format!("Invalid layer {key}"));
            }
            if key.starts_with("#deployment_hover:") {
                deployment_hover_pixels(&mut buf);
            } else if key.starts_with("#source_highlight:") {
                source_highlight_pixels(&mut buf);
            } else if key.starts_with("#gray:") {
                source_image_pixels(&mut buf, true, false);
            }
            let (w, h) = if key == "ok:place:medallion" && info.width == info.height {
                let side = medallion_pixels(&mut buf, info.width as usize) as u32;
                (side, side)
            } else {
                (info.width, info.height)
            };
            let mut tex = self
                .creator
                .create_texture_static(PixelFormatEnum::RGBA32, w, h)
                .map_err(|e| e.to_string())?;
            tex.update(None, &buf, w as usize * 4)
                .map_err(|e| e.to_string())?;
            tex.set_scale_mode(sdl2::render::ScaleMode::Linear);
            tex.set_blend_mode(sdl2::render::BlendMode::Blend);
            self.insert_label(key.into(), tex)?;
        }
        self.label_used.insert(key.into(), self.label_clock);
        Ok(self.text.get_mut(key).unwrap())
    }

    fn panel_label(
        &mut self,
        canvas: &mut Canvas<Window>,
        panel: warzone_app_client::hud::Panel,
        text: &str,
        [x, y, width, size]: [f64; 4],
        LabelStyle {
            face,
            ink,
            rim,
            centered,
        }: LabelStyle,
    ) -> Result<(), String> {
        let s = panel.scale;
        if text.is_empty() {
            return Ok(());
        }
        let text = text.replace('\u{a0}', " ");
        let mut idx = self.fonts.len() - 4 + face as usize;
        if text.chars().any(|c| self.fonts[idx].glyph(c).id().0 == 0) {
            idx = CJK_FALLBACK;
        }
        let font = &self.fonts[idx];
        let mut pt = size;
        let spacing = if face == Face::Demi { -0.25 } else { 0. };
        let mut advance = source_advance(font, &text, pt as f32, spacing);
        while pt > 8. && advance > width {
            pt -= 1.;
            advance = source_advance(font, &text, pt as f32, spacing);
        }
        let squeeze = (width / advance.max(1.)).min(1.);
        let scale = if face == Face::Level { 0.8636 } else { 1. };
        let baseline = (size - pt) * 0.56
            + pt * match face {
                Face::Medium => 0.885,
                Face::Pt => 0.938,
                Face::Level => 0.99,
                Face::Demi => 0.9,
            };
        let res = s.ceil().clamp(2., 4.);
        let sz = (pt * res) as f32;
        let ascent = font.v_metrics(source_text_scale(font, sz)).ascent as f64;
        let mut style =
            interface_pvp::label("ok_counter", String::new(), [0.; 4], pt, ink, "center");
        style.letter_spacing = spacing * res;
        let glow = TextEffect {
            color: rim,
            alpha: 1.,
            strength: 1.,
            blur_x: 0.,
            blur_y: 0.,
            offset_x: 0.,
            offset_y: 0.,
        };
        let name = ink == 0xffd200;
        let ink = if name && warzone_app_client::browser::nickname_hovered() {
            0xfff9cb
        } else {
            ink
        };
        style.shadow = Some(TextEffect {
            color: if name { 0x070402 } else { rim },
            alpha: if name { 0.87 } else { 0.58 },
            offset_y: if name { 1.55 * res } else { 0.55 * res },
            blur_x: res * 0.80,
            blur_y: res * 0.80,
            ..glow.clone()
        });
        style.glow = Some(glow);
        let pad = source_label_pad(sz, idx, Some(&style)) as f64;
        let key = self.cache_styled_label(&text, sz, idx, ink, Some(&style))?;
        let tex = self.text.get_mut(&key).unwrap();
        tex.set_scale_mode(sdl2::render::ScaleMode::Linear);
        let q = tex.query();
        let k = scale * s / res;
        let left = panel.left + x * s
            - (advance * res * if centered { 0.5 } else { 1. } + pad) * k * squeeze;
        let top = y * s + (baseline * res - ascent - pad) * k;
        canvas.copy_f(
            tex,
            None,
            FRect::new(
                left as f32,
                top as f32,
                (q.width as f64 * k * squeeze) as f32,
                (q.height as f64 * k) as f32,
            ),
        )
    }

    pub(super) fn ok_hud(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        v: &Values,
        panel: warzone_app_client::hud::Panel,
    ) -> Result<(), String> {
        let s = panel.scale;
        let txt = |key: &str| v.texts.get(key).map_or("", String::as_str);
        let num = |key: &str| txt(key).parse::<i64>().unwrap_or_default();
        let ratio = |key: &str| {
            v.progress
                .get(key)
                .copied()
                .unwrap_or_default()
                .clamp(0., 1.)
        };
        let energy = txt("energy").split('/').next().unwrap_or("0");
        let low_energy = v.low_energy;
        let honor = num("honor").max(0);
        let (rank, grade, next) = interface_friends::rank_progress(honor);
        let rank_fill = next.map_or(1., |target| fraction(honor, target));
        let dest = |x: f64, y: f64, w: f64, h: f64| {
            let k = s * 0.5;
            FRect::new(
                (panel.left + x * k) as f32,
                (y * k) as f32,
                (w * k) as f32,
                (h * k) as f32,
            )
        };
        // Draw the two buttons behind the lip of the top panel.
        if low_energy {
            let key = if panel.charge_pressed(v) {
                "#source_highlight:ok:charge"
            } else {
                "ok:charge"
            };
            let charge = self.hud_layer(key, layer!("102-part.png"))?;
            canvas.copy_f(
                charge,
                Rect::new(8, 80, 188, 64),
                dest(1004., 118., 188., 64.),
            )?;
        }
        let back = self.hud_layer("ok:back", layer!("back.png"))?;
        canvas.copy_f(back, None, dest(-21., -20., 1249., 227.))?;
        if let Some((Action::Bank, [x, y])) = v.pressed {
            let (left, top, w, h) = if y / s > 37. {
                (7, 81, 358, 98)
            } else if (x - panel.left) / s < 127. {
                (208, 19, 42, 42)
            } else {
                (420, 19, 42, 42)
            };
            back.set_blend_mode(sdl2::render::BlendMode::Add);
            back.set_alpha_mod(85);
            let result = canvas.copy_f(
                &*back,
                Rect::new(left + 21, top + 20, w, h),
                dest(left as f64, top as f64, w as f64, h as f64),
            );
            back.set_alpha_mod(255);
            back.set_blend_mode(sdl2::render::BlendMode::Blend);
            result?;
        }
        let blue = self.hud_layer("ok:honor", layer!("rank.png"))?;
        canvas.copy_f(
            blue,
            None,
            dest(538. - 20. * rank_fill, 40., 480. * rank_fill, 72.),
        )?;
        let gold = self.hud_layer("ok:energy", layer!("155-part.png"))?;
        canvas.copy_f(
            gold,
            None,
            dest(1024., 64., 166. * ratio("energy_progress").max(0.01), 36.),
        )?;
        let front = self.hud_layer("ok:front", layer!("front.png"))?;
        canvas.copy_f(front, None, dest(584., 27., 498., 120.))?;
        if let Some((source, [x, y, w, h])) = xp_fill(ratio("exp_progress")) {
            let xp = self.hud_layer("ok:xp", layer!("135-part.png"))?;
            canvas.copy_f(xp, source, dest(x, y, w, h))?;
        }
        // The level medallion overlaps the end of the experience trough.
        let star = self.hud_layer("ok:star", layer!("star.png"))?;
        canvas.copy_f(star, None, dest(858., 48., 117., 121.))?;
        // Use the same verified strap as the friends list for all 19 ranks.
        if let Some(symbol) = scene
            .interface
            .as_ref()
            .and_then(|ui| ui.symbols.get(&format!("pvp_rank_{rank}")))
        {
            // The first piece is the complete badge. Its local origin is
            // the centre of the pin, whereas dest() expects the top left.
            if let Some(first) = symbol.nodes.first() {
                let [left, top, width, height] = first.rect;
                for n in symbol.nodes.iter().filter(|n| n.kind == "image") {
                    self.ensure_texture(&n.texture)?;
                    let [x, y, w, h] = n.rect;
                    let source = n
                        .source
                        .map(|[x, y, w, h]| Rect::new(x as i32, y as i32, w, h));
                    canvas.copy_f(
                        &self.textures[&n.texture],
                        source,
                        dest(
                            489. + (x - left) * 105. / width,
                            27. + (y - top) * 87. / height,
                            w * 105. / width,
                            h * 87. / height,
                        ),
                    )?;
                }
            }
        }
        let key = format!("ok:grade{grade}");
        let chevron = self.hud_layer(&key, grade_image(&key).expect("known military grade"))?;
        canvas.copy_f(chevron, None, dest(542., 34., 76., 96.))?;
        // Keep both stores visible during missions as well as on the base.
        let stores = self.hud_layer("ok:stores", layer!("resources.png"))?;
        canvas.copy_f(stores, None, dest(1198., -20., 328., 164.))?;
        let silver = self.hud_layer("ok:silver", layer!("silver.png"))?;
        for (resource, limit, y) in [("iron", "iron_max", 16.), ("fuel", "fuel_max", 66.)] {
            let fill = fraction(num(resource), num(limit));
            if fill > 0. {
                canvas.copy_f(
                    &*silver,
                    Rect::new(20, 20, 200, 36),
                    dest(1278., y, 200. * fill, 36.),
                )?;
            }
        }
        if let [Some(iron), Some(oil)] = STORE_ICONS.map(|(id, _)| resource_texture(scene, id)) {
            for (texture, (_, [x, y, w, h])) in [iron, oil].into_iter().zip(STORE_ICONS) {
                self.ensure_texture(texture)?;
                let icon = self.textures.get_mut(texture).unwrap();
                icon.set_alpha_mod(255);
                icon.set_color_mod(255, 255, 255);
                canvas.copy_f(icon, None, dest(x, y, w, h))?;
            }
        } else {
            let ores = self.hud_layer("ok:metal", layer!("ores.png"))?;
            canvas.copy_f(ores, None, dest(1213., -29., 132., 165.))?;
        }
        use Face::*;
        let gold_button = LabelStyle {
            face: Demi,
            ink: 0xffffff,
            rim: 0x8c6500,
            centered: true,
        };
        let ru = txt("lang") == "1";
        self.panel_label(
            canvas,
            panel,
            txt("base_name"),
            warzone_app_client::hud::Panel::NAME_LABEL,
            LabelStyle {
                face: Pt,
                ink: 0xffd200,
                rim: 0x140c03,
                centered: true,
            },
        )?;
        self.panel_label(
            canvas,
            panel,
            msg!(ok_hud.federation_bank, if ru),
            [113., 57., 122., 16.],
            gold_button,
        )?;
        let xp_low = num("exp_low");
        let xp_span = num("exp_high") - xp_low;
        let xp = if xp_span > 0 {
            format!(
                "{} / {}",
                grouped((num("exp") - xp_low).clamp(0, xp_span)),
                grouped(xp_span)
            )
        } else {
            grouped(num("exp"))
        };
        let rank_text = if let Some(target) = next {
            format!("{} / {}", grouped(honor), grouped(target))
        } else {
            grouped(honor)
        };
        self.panel_label(
            canvas,
            panel,
            &rank_text,
            [378., 30., 116., 13.],
            LabelStyle {
                face: Medium,
                ink: 0xffffff,
                rim: 0x070810,
                centered: true,
            },
        )?;
        self.panel_label(
            canvas,
            panel,
            &xp,
            [378., 50., 116., 11.],
            LabelStyle {
                face: Medium,
                ink: 0xffffff,
                rim: 0x262317,
                centered: true,
            },
        )?;
        self.panel_label(
            canvas,
            panel,
            txt("level"),
            [455.98, 45.75, 26., 16.],
            LabelStyle {
                face: Level,
                ink: 0x3f3f1f,
                rim: 0xffffcc,
                centered: true,
            },
        )?;
        for (text, rect) in [
            (grouped(num("playMoney")), [102., 10., 57., 15.]),
            (grouped(num("realMoney")), [207., 10., 39., 15.]),
            (txt("army").replace('/', " / "), [589.55, 9., 74.55, 15.]),
            (energy.to_string(), [589.5, 32., 58., 15.]),
            (
                format!("{} / {}", txt("iron"), txt("iron_max")),
                [734., 8.15, 73., 15.],
            ),
            (
                format!("{} / {}", txt("fuel"), txt("fuel_max")),
                [734., 33.3, 76., 15.],
            ),
        ] {
            self.panel_label(
                canvas,
                panel,
                &text,
                rect,
                LabelStyle {
                    face: Medium,
                    ink: 0xffffff,
                    rim: 0x463f2d,
                    centered: false,
                },
            )?;
        }
        self.panel_label(
            canvas,
            panel,
            txt("energy_timer"),
            [553.45, 46.45, 86., 10.],
            LabelStyle {
                face: Pt,
                ink: 0xf8d76f,
                rim: 0x434032,
                centered: true,
            },
        )?;
        if low_energy {
            self.panel_label(
                canvas,
                panel,
                msg!(ok_hud.recharge, if ru),
                [549., 65., 76., 14.],
                gold_button,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_medallion_keeps_brass_at_transparent_edges() {
        let mut pixels = vec![0; 460 * 460 * 4];
        pixels[..4].copy_from_slice(&[234, 195, 106, 255]);
        assert_eq!(medallion_pixels(&mut pixels, 460), 92);
        assert_eq!(&pixels[..4], &[234, 195, 106, 10]);
        assert_eq!(&pixels[4..8], &[0; 4]);
    }

    #[test]
    fn xp_tracks_the_exact_counter_and_keeps_its_cap_in_the_trough() {
        assert!(xp_fill(0.).is_none());
        for p in [0.005, 3244. / 9911., 0.5, 1.] {
            let (src, [x, y, width, height]) = xp_fill(p).unwrap();
            assert_eq!([x, y, y + height], [607., 101., 123.]);
            assert!((width / (886. - x) - p).abs() < 1e-9);
            assert_eq!(src.width(), (300. * p).ceil() as u32);
            assert_eq!(src.height(), 20);
        }
    }

    #[test]
    fn oil_tip_overlaps_the_plate_without_covering_the_counts() {
        let [(plate, [x, y, w, h]), (drop, [dx, dy, dw, dh])] = STORE_ICONS;
        assert_eq!([plate, drop], ["iron_icon", "oil_icon"]);
        assert!(dx > x && dx + dw < x + w);
        assert!(dy < y + h && dy + dh > y + h);
        assert!(x + w <= 2. * (734. - 73.));
        assert!(dx + dw <= 2. * (734. - 76.));
    }
}
