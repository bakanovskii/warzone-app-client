#[cfg(ok_hud_preview)]
mod ok_hud;
mod outlines;
mod winter;
use rusttype::{Font, Scale, point};
use sdl2::{
    pixels::{Color, PixelFormatEnum},
    rect::{FPoint, FRect, Point, Rect},
    render::{Canvas, Texture, TextureCreator, Vertex},
    video::{Window, WindowContext},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
};
use warzone_app_client::{
    Camera, Entity, Scene, Track,
    battle_selection::{Ring, RingSide, RingTextures},
    contained_file,
};
fn source_quad(
    canvas: &mut Canvas<Window>,
    points: [[f64; 2]; 4],
    color: Color,
) -> Result<(), String> {
    let vertices = points.map(|p| Vertex {
        position: FPoint::new(p[0] as f32, p[1] as f32),
        color,
        tex_coord: FPoint::new(0., 0.),
    });
    canvas.set_blend_mode(sdl2::render::BlendMode::Blend);
    canvas.render_geometry(&vertices, None, &[0, 1, 2, 0, 2, 3])
}
fn source_attack_area(
    canvas: &mut Canvas<Window>,
    points: &[[f64; 2]],
    zoom: f64,
) -> Result<(), String> {
    // Draw.drawDottedLine0xeacd9: six world X units on, six off, thickness3.
    source_dashes(canvas, points, zoom, [6., 6., 3.], Color::RGB(255, 0, 0))
}
fn source_dashes(
    canvas: &mut Canvas<Window>,
    points: &[[f64; 2]],
    zoom: f64,
    [on, off, width]: [f64; 3],
    color: Color,
) -> Result<(), String> {
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for pair in points.windows(2) {
        let (mut a, mut b) = (pair[0], pair[1]);
        if a[0] > b[0] {
            std::mem::swap(&mut a, &mut b)
        }
        let dx = b[0] - a[0];
        if dx <= 0. {
            continue;
        }
        let dy = b[1] - a[1];
        let mut x = 0.;
        while x < dx {
            let e = (x + on * zoom).min(dx);
            if let Some(segment) = segment_vertices(
                [a[0] + x, a[1] + dy * x / dx],
                [a[0] + e, a[1] + dy * e / dx],
                width * zoom,
                color,
            ) {
                let i = vertices.len() as i32;
                vertices.extend(segment);
                indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
            }
            x += (on + off) * zoom;
        }
    }
    if !vertices.is_empty() {
        canvas.render_geometry(&vertices, None, indices.as_slice())?;
    }
    Ok(())
}
// A square measured in cells, including the diagonals. The shadow fades
// inward from the exact corners of the dead zone supplied by firing_area.
// Target selection has its own independent circular sprite.
fn blind_shadow(corners: [[f64; 2]; 4]) -> [Vertex; 12] {
    let cx = (corners[1][0] + corners[3][0]) * 0.5;
    let cy = (corners[0][1] + corners[2][1]) * 0.5;
    std::array::from_fn(|i| {
        let (scale, alpha) = [(0.4, 0), (0.9, 23), (1., 102)][i / 4];
        let [x, y] = corners[i % 4];
        Vertex {
            position: FPoint::new(
                (cx + (x - cx) * scale) as f32,
                (cy + (y - cy) * scale) as f32,
            ),
            color: Color::RGBA(50, 17, 3, alpha),
            tex_coord: FPoint::new(0., 0.),
        }
    })
}

fn blind_dashes(flash: bool) -> [f64; 3] {
    if flash {
        // Each straight fire_area tile has 11 dashes over 62 world X units.
        // Match that cadence on all four sides without tinting the red source.
        [3.3, 62. / 11. - 3.3, 1.8]
    } else {
        [6., 6., 3.]
    }
}

fn blind_zone(
    canvas: &mut Canvas<Window>,
    points: &[[f64; 2]],
    zoom: f64,
    new_markers: bool,
) -> Result<(), String> {
    let &[north, east, south, west, _] = points else {
        return Ok(());
    };
    let vertices = blind_shadow([north, east, south, west]);
    // Two bands of four quads. Each pair of triangles shares an edge.
    let indices: [i32; 48] = std::array::from_fn(|i| {
        let a = (i / 6) as i32;
        let b = if a % 4 == 3 { a - 3 } else { a + 1 };
        [a, b, b + 4, a, b + 4, a + 4][i % 6]
    });
    canvas.set_blend_mode(sdl2::render::BlendMode::Blend);
    canvas.render_geometry(&vertices, None, &indices[..])?;
    let style = blind_dashes(new_markers);
    source_dashes(canvas, points, zoom, style, Color::RGB(255, 222, 23))
}
fn draw_route(
    canvas: &mut Canvas<Window>,
    path: &[[f64; 2]],
    zoom: f64,
    flash: bool,
) -> Result<(), String> {
    if path.len() < 2 {
        return Ok(());
    }
    // PathViewExtender.showPath keeps its 6px lime stroke when drawing the
    // filled 28x14 ellipse. Include the half-stroke around the destination.
    let lime = Color::RGB(191, 255, 0);
    let (line, dot, rx, ry) = if flash {
        (lime, lime, 17., 10.)
    } else {
        (Color::RGBA(255, 255, 255, 128), Color::WHITE, 16., 8.)
    };
    for pair in path.windows(2) {
        source_segment(canvas, pair[0], pair[1], 6. * zoom, line)?;
    }
    let [x, y] = path[path.len() - 1];
    let vertices: [Vertex; 26] = std::array::from_fn(|i| {
        let angle = (i as f64 - 1.) * std::f64::consts::TAU / 24.;
        let (dx, dy) = if i == 0 {
            (0., 0.)
        } else {
            (rx * angle.cos(), ry * angle.sin())
        };
        Vertex {
            position: FPoint::new((x + dx * zoom) as f32, (y + dy * zoom) as f32),
            color: dot,
            tex_coord: FPoint::new(0., 0.),
        }
    });
    let indices: [i32; 72] = std::array::from_fn(|i| {
        let j = (i / 3) as i32;
        [0, j + 1, j + 2][i % 3]
    });
    canvas.render_geometry(&vertices, None, &indices[..])
}

fn source_segment(
    canvas: &mut Canvas<Window>,
    a: [f64; 2],
    b: [f64; 2],
    width: f64,
    color: Color,
) -> Result<(), String> {
    if let Some(vertices) = segment_vertices(a, b, width, color) {
        canvas.render_geometry(&vertices, None, &[0, 1, 2, 0, 2, 3])?;
    }
    Ok(())
}
fn segment_vertices(a: [f64; 2], b: [f64; 2], width: f64, color: Color) -> Option<[Vertex; 4]> {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length = dx.hypot(dy);
    if length < 0.001 {
        return None;
    }
    let n = [-dy / length * width / 2., dx / length * width / 2.];
    Some(
        [
            [a[0] + n[0], a[1] + n[1]],
            [b[0] + n[0], b[1] + n[1]],
            [b[0] - n[0], b[1] - n[1]],
            [a[0] - n[0], a[1] - n[1]],
        ]
        .map(|p| Vertex {
            position: FPoint::new(p[0] as f32, p[1] as f32),
            color,
            tex_coord: FPoint::new(0., 0.),
        }),
    )
}

// SDL's Rust BlendMode enum contains only the standard modes. Declare the two
// C entry points with their unsigned ABI representation so a composed numeric
// mode never becomes an invalid Rust enum discriminant. OpenGL supports this
// blend; software renderers may reject it and retain straight-alpha fallback.
fn source_premultiplied_blend(texture: &mut Texture<'_>) -> bool {
    unsafe extern "C" {
        #[link_name = "SDL_ComposeCustomBlendMode"]
        fn compose(sc: u32, dc: u32, co: u32, sa: u32, da: u32, ao: u32) -> u32;
        #[link_name = "SDL_SetTextureBlendMode"]
        fn set(texture: *mut sdl2::sys::SDL_Texture, mode: u32) -> i32;
    }
    // ONE, ONE_MINUS_SRC_ALPHA, ADD for both source color and alpha.
    unsafe {
        let mode = compose(2, 6, 1, 2, 6, 1);
        set(texture.raw(), mode) == 0
    }
}

// PKUtils.convertToGrayscale0x1dc11 draws into a premultiplied32Little/
// premultipliedLast bitmap, then applies double0.30R+0.59G+0.11B with truncation.
// Transform the premultiplied bytes; alpha and the unfiltered atlas stay intact.
// GraphicsManager.copyImage:withBrightness: (0xd3279), bkg down image +20%.
fn source_highlight_pixels(rgba: &mut [u8]) {
    for p in rgba.chunks_exact_mut(4) {
        for v in &mut p[..3] {
            *v = (*v as f32 + *v as f32 * 0.2).round().clamp(0., 255.) as u8;
        }
    }
}

// BattleUnitItemRender, frame 2. Brighten only the cached portrait variant,
// before premultiplication, so the transparent border stays transparent.
fn deployment_hover_pixels(rgba: &mut [u8]) {
    for p in rgba.chunks_exact_mut(4) {
        for v in &mut p[..3] {
            *v = (*v as f32 * 1.12 + 3.58).round().min(255.) as u8;
        }
    }
}

fn source_highlight_button_fill(rgba: &mut [u8], width: usize, height: usize) {
    // Keep the six-pixel bevel of the original visit button at its idle color.
    for (y, row) in rgba.chunks_exact_mut(width * 4).enumerate() {
        let vertical = y.min(height - 1 - y);
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let edge = x.min(width - 1 - x).min(vertical);
            let light = 1. + edge.saturating_sub(5).min(6) as f32 / 30.;
            for channel in &mut pixel[..3] {
                *channel = (*channel as f32 * light).round().min(255.) as u8;
            }
        }
    }
}
// Keep the panel's original rounded ends, even when the fill changes colour.
// These two small texture variants are cached independently of forecast time.
fn health_pixels(rgba: &mut [u8], width: usize, mask: bool) {
    // The seven visible colour rows of the mobile unit_health fill.
    const LIME: [[u8; 3]; 7] = [
        [232, 254, 43],
        [232, 254, 43],
        [232, 254, 43],
        [196, 217, 23],
        [167, 187, 4],
        [187, 207, 17],
        [213, 234, 36],
    ];
    let height = rgba.len() / (width * 4);
    for (y, row) in rgba.chunks_exact_mut(width * 4).enumerate() {
        let color = if mask {
            [255; 3]
        } else {
            LIME[y * LIME.len() / height]
        };
        for pixel in row.chunks_exact_mut(4) {
            pixel[..3].copy_from_slice(&color);
        }
    }
}

fn source_image_pixels(rgba: &mut [u8], grayscale: bool, premultiplied_output: bool) {
    if grayscale {
        for p in rgba.chunks_exact_mut(4) {
            let a = p[3] as u16;
            let r = (p[0] as u16 * a + 127) / 255;
            let g = (p[1] as u16 * a + 127) / 255;
            let b = (p[2] as u16 * a + 127) / 255;
            let y = (r as f64 * 0.30 + g as f64 * 0.59 + b as f64 * 0.11) as u16;
            let y = if premultiplied_output {
                y
            } else {
                (y * 255 + a / 2).checked_div(a).unwrap_or(0)
            };
            p[..3].fill(y.min(255) as u8);
        }
    } else if premultiplied_output {
        for p in rgba.chunks_exact_mut(4) {
            let a = p[3] as u16;
            for c in &mut p[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }
}

// SPTexture.initWithWidth:height:scale:colorSpace:draw:0x2156d9 packs the
// premultiplied bitmap's upper channel nibbles (0x215836..854), then uploads
// SPGLTexture format9 = GL_UNSIGNED_SHORT_4_4_4_4. Keep UIKit images RGBA8888.
fn source_sparrow_pixels(rgba: &mut [u8], grayscale: bool, premultiplied_output: bool) {
    for p in rgba.chunks_exact_mut(4) {
        // CGContext's image draw truncates these premultiplied channels.
        // Rounding here crosses a nibble boundary (238*17/255=15.86),
        // producing a visible17-level error after RGBA4444 unpacking.
        let a = p[3] as u16;
        for c in &mut p[..3] {
            *c = (*c as u16 * a / 255) as u8;
        }
        if grayscale {
            let y = (p[0] as f64 * 0.30 + p[1] as f64 * 0.59 + p[2] as f64 * 0.11) as u8;
            p[..3].fill(y);
        }
        for byte in p.iter_mut() {
            *byte = (*byte >> 4) * 17;
        }
        if !premultiplied_output {
            let a = p[3] as u16;
            for c in &mut p[..3] {
                *c = (*c as u16 * 255 + a / 2)
                    .checked_div(a)
                    .unwrap_or(0)
                    .min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod source_texture_precision_checks {
    use super::*;

    #[test]
    fn blind_zone_matches_flash_fire_cadence_without_changing_classic() {
        assert_eq!(blind_dashes(false), [6., 6., 3.]);
        let [on, off, width] = blind_dashes(true);
        assert!(((on + off) * 11. - 62.).abs() < 1e-8);
        assert!(on > 0. && off > 0. && width < 3.);
    }

    #[test]
    fn blind_zone_fades_inward_from_all_four_projected_tile_edges() {
        let corners = [[420., 40.], [730., 200.], [420., 360.], [110., 200.]];
        let vertices = blind_shadow(corners);
        for (i, [x, y]) in corners.into_iter().enumerate() {
            assert_eq!(vertices[i].color.a, 0);
            assert!(vertices[i + 4].color.a < vertices[i + 8].color.a);
            assert_eq!(vertices[i + 8].position, FPoint::new(x as f32, y as f32));
        }
    }

    #[test]
    fn visiting_fences_keep_the_green_contour_with_an_ally_ring() {
        use warzone_app_client::online::{BaseVisit, VisitObject};
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let visit = BaseVisit {
            name: "Ally".into(),
            level: 20,
            plots: vec![],
            objects: [3001, 3002]
                .into_iter()
                .enumerate()
                .map(|(i, type_id)| VisitObject {
                    type_id,
                    x: 50. + i as f64,
                    y: 50.,
                    direction: warzone_app_client::world::SE,
                    stage: 3,
                    working: None,
                    stats: None,
                    model: None,
                    fallen: false,
                })
                .collect(),
        };
        let map = visit.render_scene(&scene).unwrap();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 1100,
            height: 800,
        };
        for (i, entity) in map.entities.iter().enumerate() {
            let point = camera.screen(map.projection.project(entity.x, entity.y));
            assert_eq!(map.pick(&camera, point), Some(i));
            let mut view = warzone_app_client::interface::View {
                visiting_base: true,
                ..Default::default()
            };
            warzone_app_client::interface_unit_health::base_object(
                &mut view,
                &scene,
                &camera,
                &entity.uid,
                &entity.archived,
                None,
            );
            let (id, points) = view.base_selection.unwrap();
            let ring = Ring::base(points, scene.projection.half_width, view.visiting_base, id);
            assert_eq!(ring.side, RingSide::Ally);
            assert_eq!(
                barrier_outline(entity.type_id),
                Some(Color::RGB(74, 255, 42))
            );
        }
    }

    #[test]
    fn health_masks_preserve_every_alpha_value_at_the_rounded_ends() {
        let input: Vec<u8> = (0..=255u8).flat_map(|alpha| [0, 0, 0, alpha]).collect();
        for mask in [true, false] {
            let mut pixels = input.clone();
            health_pixels(&mut pixels, 16, mask);
            for (i, p) in pixels.chunks_exact(4).enumerate() {
                assert_eq!(p[3], i as u8);
                if mask {
                    assert_eq!(p[..3], [255; 3]);
                }
            }
        }
    }

    #[test]
    fn damage_motion_fades_above_the_hit_without_leaving_its_tile() {
        assert_eq!(damage_motion(0.), (0., 255));
        assert_eq!(damage_motion(DAMAGE_TIME), (36., 0));
        let (height, alpha) = damage_motion(DAMAGE_TIME * 0.5);
        assert!((20. ..36.).contains(&height));
        assert!((1..255).contains(&alpha));
        for n in 1..=35 {
            let prev = damage_motion((n - 1) as f64 / 25.);
            let next = damage_motion(n as f64 / 25.);
            assert!(next.0 >= prev.0 && next.1 <= prev.1);
        }
    }

    #[test]
    fn placement_tint_matches_translucent_unit_and_building_previews() {
        assert_eq!(placement_tint(true, true), Color::RGBA(255, 255, 255, 128));
        assert_eq!(placement_tint(false, true), Color::RGBA(0, 255, 0, 153));
        for unit in [true, false] {
            assert_eq!(placement_tint(unit, false), Color::RGBA(255, 0, 0, 128));
        }
        assert_eq!(blocked_cell_red(0.), 255);
        assert_eq!(blocked_cell_red(9. / 24.), 117);
        assert_eq!(blocked_cell_red(20. / 24.), 255);
    }

    #[test]
    fn source_premultiplies_before_packing_nibbles_and_preserves_uikit() {
        let source = [90, 150, 230, 100, 255, 255, 255, 0, 70, 141, 250, 255];
        let mut gl = source;
        source_sparrow_pixels(&mut gl, false, true);
        assert_eq!(gl, [34, 51, 85, 102, 0, 0, 0, 0, 68, 136, 255, 255]);
        let mut ui = source;
        source_image_pixels(&mut ui, false, true);
        assert_eq!(&ui[..4], &[35, 59, 90, 100]);
        let mut boundary = [238, 238, 238, 17];
        source_sparrow_pixels(&mut boundary, false, true);
        assert_eq!(boundary, [0, 0, 0, 17]);
        let mut fallback = source;
        source_sparrow_pixels(&mut fallback, false, false);
        assert_eq!(fallback[3], 102);
        assert_eq!(&fallback[4..8], &[0, 0, 0, 0]);
        for i in [0, 1, 2, 8, 9, 10] {
            let alpha = fallback[i / 4 * 4 + 3] as u16;
            assert!(((fallback[i] as u16 * alpha + 127) / 255).abs_diff(gl[i] as u16) <= 1);
        }
    }
}

// CoreText's point size scales the EM square. rusttype::Scale::uniform instead
// specifies ascent-minus-descent pixel height, which made every retained source
// label too small despite loading the correct original font file.
fn source_text_scale(font: &Font<'_>, points: f32) -> Scale {
    let metrics = font.v_metrics_unscaled();
    Scale::uniform(points * (metrics.ascent - metrics.descent) / font.units_per_em() as f32)
}
fn source_label_pad(
    size: f32,
    face: usize,
    style: Option<&warzone_app_client::interface::Node>,
) -> f32 {
    let effect = style.map_or(0., |n| {
        n.shadow.as_ref().map_or(0., |e| {
            e.blur_x.abs() * 2. + e.offset_x.abs().max(e.offset_y.abs())
        }) + if n.glow.is_some() {
            size as f64 * 0.05
        } else {
            0.
        }
    });
    if effect > 0. {
        (effect.ceil() + 2.) as f32
    } else if face == TITLE {
        4.
    } else {
        1.
    }
}
fn source_advance(font: &Font<'_>, text: &str, size: f32, spacing: f64) -> f64 {
    let last = font
        .layout(text, source_text_scale(font, size), point(0., 0.))
        .last();
    last.map_or(0., |g| {
        g.position().x as f64 + g.unpositioned().h_metrics().advance_width as f64
    }) + text.chars().count().saturating_sub(1) as f64 * spacing
}

// Keep the source position and font face for labels that can exceed their
// authored single-line room in a locale or with a large banknote balance.
fn fitting_hud_label(
    n: &warzone_app_client::interface::Node,
    font: &Font<'_>,
) -> Option<warzone_app_client::interface::Node> {
    if n.kind != "text"
        || !matches!(
            n.id.as_str(),
            "realMoney"
                | "fuel"
                | "iron"
                | "army"
                | "hud_real_money_txt"
                | "real_money_txt"
                | "damage_caption_txt"
                | "next_opponentFind"
                | "play_moneyPrice"
                | "defence_player"
                | "defence_level"
                | "revenge_label"
                | "replay_label"
                | "raid_loot_amount"
                | "crate_title"
                | "crate_subtitle"
                | "scout_amount"
                | "raid_honor_amount"
                | "defence_honor"
                | "defence_resource"
                | "league_player"
                | "research_unit_title"
                | "upgrade_txt"
                | "upgrade_modifires_txt"
                | "upgrade_time_txt"
                | "upgradetime_txt"
        )
        || n.text.is_empty()
    {
        return None;
    }
    // Academy cards have two lines of room. Keep each modifier on its own
    // line, including localized durations with a non-breaking space.
    let width = n
        .text
        .lines()
        .map(|line| source_advance(font, line, n.font_size as f32, n.letter_spacing))
        .fold(0., f64::max);
    let available = (n.rect[2] - 2.).max(1.);
    if width <= available {
        return None;
    }
    let factor = available / width;
    let mut fitted = n.clone();
    fitted.font_size *= factor;
    fitted.line_height *= factor;
    fitted.letter_spacing *= factor;
    for e in [&mut fitted.shadow, &mut fitted.glow].into_iter().flatten() {
        e.blur_x *= factor;
        e.blur_y *= factor;
        e.offset_x *= factor;
        e.offset_y *= factor;
    }
    Some(fitted)
}

// GraphicsManager0xd3529/0xd5469 maps JSON `glow` to MTLabel's CoreText
// stroke, not a glow filter. StrokeWidth is fixed at10 percent of the EM.
// Shadow opacity is strength if strength<1, otherwise alpha; multiplying them
// made the imported half-opacity HUD shadows fully opaque at strength2.
fn source_shadow_alpha(effect: &warzone_app_client::interface::TextEffect) -> f64 {
    if effect.strength < 1. {
        effect.strength.clamp(0., 1.)
    } else {
        effect.alpha.clamp(0., 1.)
    }
}
fn mask_sample(mask: &[u8], width: usize, height: usize, x: f64, y: f64) -> f64 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let dx = x - ix as f64;
    let dy = y - iy as f64;
    let at = |x: i32, y: i32| {
        if x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height {
            mask[y as usize * width + x as usize] as f64 / 255.
        } else {
            0.
        }
    };
    at(ix, iy) * (1. - dx) * (1. - dy)
        + at(ix + 1, iy) * dx * (1. - dy)
        + at(ix, iy + 1) * (1. - dx) * dy
        + at(ix + 1, iy + 1) * dx * dy
}
fn source_stroke_mask(mask: &[u8], width: usize, height: usize, points: f64) -> Vec<u8> {
    let radius = (points * 0.05).clamp(0., 32.);
    let offsets: Vec<_> = (0..32)
        .map(|i| {
            let a = i as f64 * std::f64::consts::TAU / 32.;
            [radius * a.cos(), radius * a.sin()]
        })
        .collect();
    (0..mask.len())
        .map(|k| {
            let x = (k % width) as f64;
            let y = (k / width) as f64;
            let coverage = offsets
                .iter()
                .map(|p| mask_sample(mask, width, height, x + p[0], y + p[1]))
                .fold(mask[k] as f64 / 255., f64::max);
            (coverage * 255.).round().clamp(0., 255.) as u8
        })
        .collect()
}
fn source_shadow_mask(
    mask: &[u8],
    width: usize,
    height: usize,
    effect: &warzone_app_client::interface::TextEffect,
) -> Vec<u8> {
    // CoreGraphics' platform-specific raster kernel is not exposed by the
    // original client. Use a bounded separable Gaussian for the native mask;
    // the recovered blurX, offset and opacity semantics are preserved. The
    // resulting glyph-edge pixels remain a platform parity limitation.
    let blur = effect.blur_x.abs().min(16.);
    let radius = (blur * 2.).ceil() as i32;
    let mut kernel: Vec<f64> = (-radius..=radius)
        .map(|i| {
            if blur > 0. {
                (-0.5 * (i as f64 / (blur * 0.5)).powi(2)).exp()
            } else {
                1.
            }
        })
        .collect();
    let sum = kernel.iter().sum::<f64>();
    for v in &mut kernel {
        *v /= sum;
    }
    let mut horizontal = vec![0u8; mask.len()];
    let mut blurred = vec![0u8; mask.len()];
    for y in 0..height {
        for x in 0..width {
            let sample = kernel
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    mask_sample(
                        mask,
                        width,
                        height,
                        x as f64 + i as f64 - radius as f64,
                        y as f64,
                    ) * w
                })
                .sum::<f64>();
            horizontal[y * width + x] = (sample * 255.).round() as u8;
        }
    }
    for y in 0..height {
        for x in 0..width {
            let sample = kernel
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    mask_sample(
                        &horizontal,
                        width,
                        height,
                        x as f64,
                        y as f64 + i as f64 - radius as f64,
                    ) * w
                })
                .sum::<f64>();
            blurred[y * width + x] = (sample * 255.).round() as u8;
        }
    }
    (0..mask.len())
        .map(|k| {
            (mask_sample(
                &blurred,
                width,
                height,
                (k % width) as f64 - effect.offset_x,
                (k / width) as f64 - effect.offset_y,
            ) * 255.)
                .round() as u8
        })
        .collect()
}

// MTLabel uses CTTypesetterSuggestLineBreak. Preserve explicit hyphens as
// legal opportunities before falling back to a Unicode-scalar split of an
// overlong fragment. Verified against the original RU mercenary card.
use warzone_app_client::interface_text::wrap_source_text;

fn source_clip(
    canvas: &mut Canvas<Window>,
    clip: impl Into<sdl2::render::ClippingRect>,
) -> Result<(), String> {
    let clip = clip.into();
    if canvas.clip_rect() != clip {
        // SDL2's batched OpenGL path on the observed NVIDIA driver loses some
        // glyph draws when successive source controls change clipping. The
        // same commands render correctly with batching0/software. Flush only
        // at source clip changes; world sprite batching remains intact.
        // SAFETY: raw() belongs to this live, exclusively borrowed Canvas.
        if unsafe { sdl2::sys::SDL_RenderFlush(canvas.raw()) } != 0 {
            return Err(sdl2::get_error());
        }
        canvas.set_clip_rect(clip);
    }
    Ok(())
}

// Portraits have different amounts of transparent padding. Measure each once
// during the normal texture upload, and share the crop across colour variants.
fn portrait_bounds(rgba: &[u8], width: u32, height: u32) -> [u32; 4] {
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for (y, row) in rgba.chunks_exact(width as usize * 4).enumerate() {
        let visible = |p: &[u8]| p[3] >= 16;
        if let Some(x) = row.chunks_exact(4).position(visible) {
            left = left.min(x as u32);
            right = right.max(width - row.rchunks_exact(4).position(visible).unwrap() as u32);
            top = top.min(y as u32);
            bottom = y as u32 + 1;
        }
    }
    if bottom == 0 {
        return [0, 0, width, height];
    }
    [left, top, right - left, bottom - top]
}

// Only the centre of the original full-size dialog backgrounds is opaque.
// Verify the alpha once at texture decode, before using that area for culling.
fn opaque_panel(rgba: &[u8], w: usize, h: usize) -> bool {
    matches!((w, h), (960, 640) | (956, 636))
        && rgba.chunks_exact(4 * w).skip(12).take(h - 24).all(|row| {
            row[12 * 4..(w - 12) * 4]
                .chunks_exact(4)
                .all(|pixel| pixel[3] == 255)
        })
}

fn covered_world(
    view: &warzone_app_client::interface::View,
    opaque: &HashSet<String>,
) -> Option<FRect> {
    if !view.modal {
        return None;
    }
    view.draws.iter().find_map(|draw| {
        let n = &draw.node;
        if draw.opacity != 255
            || draw.clip.is_some()
            || draw.progress != 1.0
            || n.source.is_some()
            || n.rotation != 0.
            || n.kind != "image"
            || n.parents.iter().any(|p| p == "battle_underlay")
            || !opaque.contains(&n.texture)
        {
            return None;
        }
        let [x, y, w, h] = n.rect.map(|n| n as f32);
        // Keep a margin larger than 12 source pixels plus filtering at the edges.
        (w >= 240. && h >= 160.)
            .then(|| FRect::new(x + w * 0.025, y + h * 0.03, w * 0.95, h * 0.94))
    })
}

// Round the opaque interior inward. No shared pixels between strips: the
// translucent land borders must blend exactly once, including at the corners.
fn exposed_border_strips(covered: FRect, width: u32, height: u32) -> [Option<Rect>; 4] {
    let (w, h) = (width as i32, height as i32);
    let left = (covered.left().ceil() as i32).clamp(0, w);
    let right = (covered.right().floor() as i32).clamp(left, w);
    let top = (covered.top().ceil() as i32).clamp(0, h);
    let bottom = (covered.bottom().floor() as i32).clamp(top, h);
    let strip =
        |x, y, r, b| (x < r && y < b).then(|| Rect::new(x, y, (r - x) as u32, (b - y) as u32));
    [
        strip(0, 0, left, h),
        strip(right, 0, w, h),
        strip(left, 0, right, top),
        strip(left, bottom, right, h),
    ]
}

fn visible_sprite_rect(camera: &Camera, rect: [f64; 4], origin: [f64; 2]) -> Option<FRect> {
    let [x, y] = camera.screen([rect[0] + origin[0], rect[1] + origin[1]]);
    let w = rect[2] * camera.zoom;
    let h = rect[3] * camera.zoom;
    if x + w < 0. || y + h < 0. || x >= camera.width as f64 || y >= camera.height as f64 {
        return None;
    }
    Some(FRect::new(x as f32, y as f32, w as f32, h as f32))
}

fn visible_ground_rect(camera: &Camera, [x, y, w, h]: [f64; 4], software: bool) -> Option<FRect> {
    let [left, top] = camera.screen([x, y]);
    let [right, bottom] = camera.screen([x + w, y + h]);
    if right <= 0. || bottom <= 0. || left >= camera.width as f64 || top >= camera.height as f64 {
        return None;
    }
    // SDL reconstructs the far edge as f32 start + size. Rounding those
    // independently can leave a black column between adjacent map tiles.
    // Use shared edges on a binary subpixel grid so that sum stays exact.
    // The software backend truncates each component to whole pixels.
    let edge = |v: f64| {
        if software {
            v.round() as f32
        } else {
            (v * 256.).round() as f32 / 256.
        }
    };
    let [left, top, right, bottom] = [left, top, right, bottom].map(edge);
    (right > left && bottom > top).then(|| FRect::new(left, top, right - left, bottom - top))
}

pub fn navigation_hit(scene: &Scene, camera: &Camera, x: i32, y: i32) -> Option<crate::ui::Kind> {
    let kinds = [
        crate::ui::Kind::Construction,
        crate::ui::Kind::Shop,
        crate::ui::Kind::Inventory,
        crate::ui::Kind::Quests,
    ];
    warzone_app_client::hud::navigation(scene, camera)
        .iter()
        .zip(kinds)
        .find_map(|(r, k)| {
            let [rx, ry, w, h] = *r;
            (x >= rx && x < rx + w && y >= ry && y < ry + h).then_some(k)
        })
}
pub struct ModalLayout {
    pub panel: Rect,
    pub close: Rect,
    pub previous: Rect,
    pub next: Rect,
    pub claim: Rect,
}
pub fn modal_layout(camera: &Camera) -> ModalLayout {
    let width = camera.width.saturating_sub(32).min(850);
    let height = camera.height.saturating_sub(70).min(520);
    let x = (camera.width - width) as i32 / 2;
    let y = (camera.height - height) as i32 / 2;
    ModalLayout {
        panel: Rect::new(x, y, width, height),
        close: Rect::new(x + width as i32 - 48, y + 8, 36, 30),
        previous: Rect::new(x + 18, y + height as i32 - 44, 90, 32),
        next: Rect::new(x + 122, y + height as i32 - 44, 90, 32),
        claim: Rect::new(x + 18, y + height as i32 - 82, width.saturating_sub(36), 32),
    }
}
pub struct PanelView {
    pub section: String,
    pub primary_label: String,
    pub title: String,
    pub rows: Vec<String>,
    pub awards: String,
    pub index: usize,
    pub total: usize,
    pub ready: bool,
}
fn energy_group_frames(bg: [f64; 4], left: f64, icon: f64, right: f64) -> [f64; 6] {
    let gap = bg[3] / 33.;
    let icon = icon.min((bg[2] - left - right - 10. * gap).max(icon * 0.6));
    let x = bg[0] + (bg[2] - left - icon - right - 2. * gap) * 0.5;
    [
        x,
        left,
        x + left + gap,
        icon,
        x + left + icon + 2. * gap,
        right,
    ]
}
fn speedup_group_frames(bg: [f64; 4], left: f64, icon: f64, right: f64) -> [f64; 6] {
    let inset = 7. * bg[3] / 40.;
    let available = (bg[2] - 2. * inset).max(0.);
    // Native raster effects add padding beyond UIKit's textWidth. Fit only the
    // action label when needed; preserve the whole numeric price and icon.
    // PKUtils.centerButtonLabelL measures both complete CTLines. It never
    // shortens the action caption to reserve numeric price space.
    let _ = available;
    let x = bg[0] + (bg[2] - left - icon - right) * 0.5;
    // PKUtils pins the outer labels on overflow; the original intentionally
    // permits icon/label overlap, but never truncates the action string.
    let overflow = left + icon + right > available;
    [
        if overflow { bg[0] + inset } else { x },
        left,
        x + left,
        icon,
        if overflow {
            bg[0] + bg[2] - inset - right
        } else {
            x + left + icon
        },
        right,
    ]
}
fn source_control_path(n: &warzone_app_client::interface::Node) -> Vec<&str> {
    n.parents
        .iter()
        .map(String::as_str)
        .filter(|p| {
            !p.starts_with("source_label_scale_")
                && !p.starts_with("source_top_margin_")
                && *p != "source_button_pressed"
        })
        .collect()
}
// HpChangesAnimation uses -100 in Flash model coordinates. A shorter
// displacement keeps the number close to its owner at desktop map zoom.
const DAMAGE_TIME: f64 = 1.35;
fn damage_motion(age: f64) -> (f64, u8) {
    let t = (age / DAMAGE_TIME).clamp(0., 1.);
    let lift = 36. * t * (2. - t);
    let fade = ((t - 0.12) / 0.88).clamp(0., 1.);
    (
        lift,
        (255. * (1. - fade * fade * (3. - 2. * fade))).round() as u8,
    )
}
// The last damage label can outlive the action. It must never hold up a turn.
#[derive(Default)]
pub(crate) struct HealthNumbers(Vec<warzone_app_client::battle_motion::HealthChange>);
impl HealthNumbers {
    pub fn add(
        &mut self,
        changes: Vec<warzone_app_client::battle_motion::HealthChange>,
        start: f64,
    ) {
        self.0.retain(|h| start - h.at < DAMAGE_TIME);
        self.0.extend(changes.into_iter().map(|mut h| {
            h.at += start;
            h
        }));
    }
}

pub struct Hud<'a> {
    pub(crate) health_numbers: Option<(&'a HealthNumbers, f64)>,
    pub inspected: Option<&'a str>,
    pub original: Option<&'a warzone_app_client::interface::View>,
    pub world_markers: Option<&'a warzone_app_client::interface::View>,
    pub motion: Option<(&'a warzone_app_client::battle_motion::Playback, f64)>,
    pub landing_effects: Option<&'a BTreeMap<String, std::time::Instant>>,
    pub dragged_uid: Option<&'a str>,
    pub tactical: bool,
    pub pvp: bool,
    pub navigation: Option<[String; 4]>,
    pub zones: Option<(&'a [[f64; 4]], Color)>,
    pub preview: Option<(&'a Entity, bool)>,
    pub editing: bool,
    pub resources: &'a BTreeMap<String, i64>,
    pub energy: String,
    pub values: Option<warzone_app_client::hud::Values>,
    pub quests: Option<PanelView>,
    pub detail: &'a str,
    pub action: &'a str,
    pub message: &'a str,
}

pub(crate) const LANDING_TIME: std::time::Duration = std::time::Duration::from_millis(180);

fn is_turret(e: &Entity) -> bool {
    matches!(e.type_id, 1021 | 1022 | 1036) && matches!(e.kind.as_str(), "building" | "buildings")
}

fn turret_layers<'a>(e: &Entity, tracks: &'a [Track]) -> Option<(&'a Track, &'a [Track])> {
    if !is_turret(e) {
        return None;
    }
    // Both idle art and cannon recoil start with the shadow. A single
    // flattened track must remain intact in the normal depth pass.
    tracks.split_first().filter(|(_, body)| !body.is_empty())
}

fn silhouette_color(e: &Entity, tactical: bool, pvp: bool) -> Option<Color> {
    let squad = tactical && e.kind == "unit" && e.archived["fallen"] != true;
    let turret = tactical && pvp && is_turret(e) && e.archived["state"] == 3;
    (squad || turret).then(|| {
        // Battle::attackers treats live turrets as defenders. The enemy
        // flag is only set on troops, even on an opposing PvP base.
        if turret || e.archived["enemy"] == true {
            Color::RGB(255, 45, 33)
        } else {
            Color::RGB(87, 255, 37)
        }
    })
}

fn blocked_cell_red(seconds: f64) -> u8 {
    // Red channel of can_not_exist, sprite 18. The adjacent static cells
    // use sprite 17, the same shape with no colour transform.
    const RED: [u8; 20] = [
        255, 254, 248, 240, 228, 213, 194, 172, 147, 117, 133, 145, 161, 173, 189, 201, 214, 230,
        242, 255,
    ];
    RED[(seconds * 24.) as usize % RED.len()]
}

fn placement_tint(unit: bool, valid: bool) -> Color {
    match (unit, valid) {
        (_, false) => Color::RGBA(255, 0, 0, 128),
        (true, true) => Color::RGBA(255, 255, 255, 128),
        (false, true) => Color::RGBA(0, 255, 0, 153),
    }
}

// BarrierExtender keeps its green glow in friend mode. Only the ground
// selection ring changes to the ally colour.
fn barrier_outline(type_id: u32) -> Option<Color> {
    matches!(type_id, 3001 | 3002 | 3010 | 3011).then_some(Color::RGB(74, 255, 42))
}

const ARIAL: usize = 0;
const ARIAL_BOLD: usize = 1;
const BODY: usize = 2;
const BUTTON: usize = 3;
const TITLE: usize = 4;
const LEVEL: usize = 5;
const PT: usize = 6;
const PT_BOLD: usize = 7;
const BODY_BOLD: usize = 8;
const IMPACT: usize = 9;
const BODY_ITALIC: usize = 10;
const BODY_BOLD_ITALIC: usize = 11;
const CJK_FALLBACK: usize = 12;
const BUTTON_MEDIUM: usize = 13;
const HEAVY: usize = 14;
const HEAVY_ITALIC: usize = 15;
const PT_ITALIC: usize = 16;
const PT_BOLD_ITALIC: usize = 17;
fn source_face(n: &warzone_app_client::interface::Node) -> usize {
    if n.text
        .chars()
        .any(|c| (0x2e80..=0x9fff).contains(&(c as u32)) || (0xf900..=0xfaff).contains(&(c as u32)))
    {
        return CJK_FALLBACK;
    }
    if n.font_family.contains("AGAalen") {
        LEVEL
    } else if n.font_family == "Impact" {
        IMPACT
    } else if n.font_family.contains("PT Sans") {
        if n.italic {
            if n.bold { PT_BOLD_ITALIC } else { PT_ITALIC }
        } else if n.bold {
            PT_BOLD
        } else {
            PT
        }
    } else if n.font_family.contains("a_DomIno") {
        TITLE
    } else if n.font_family == "Franklin Gothic Medium Cond" {
        BUTTON_MEDIUM
    } else if n.font_family == "Franklin Gothic Heavy" {
        // Fonts.getFontInternalName::: keeps Heavy when bold is requested,
        // even when the source text also has its italic flag set.
        if n.italic && !n.bold {
            HEAVY_ITALIC
        } else {
            HEAVY
        }
    } else if n.font_family.contains("Franklin") {
        BUTTON
    } else if n.font_family.contains("Candara") {
        if n.italic {
            return if n.bold {
                BODY_BOLD_ITALIC
            } else {
                BODY_ITALIC
            };
        }
        if n.bold || n.font_family.contains("Bold") {
            BODY_BOLD
        } else {
            BODY
        }
    } else if n.bold {
        ARIAL_BOLD
    } else {
        ARIAL
    }
}
struct SourceViewCache<'a> {
    key: Vec<u8>,
    size: (u32, u32),
    texture: Texture<'a>,
    trace: Vec<serde_json::Value>,
}
fn ground_details(scene: &Scene) -> &Vec<warzone_app_client::TerrainSprite> {
    if let Some(details) = &scene.campaign_ground {
        return details;
    }
    &scene.ground_details
}

struct GroundCache<'a> {
    winter: bool,
    size: (u32, u32),
    camera: [u64; 3],
    texture: Texture<'a>,
    terrain: Vec<warzone_app_client::TerrainSprite>,
    details: Vec<warzone_app_client::TerrainSprite>,
    detail_layer: Option<usize>,
    draws: usize,
}
#[derive(Default)]
struct GroundCamera {
    last: Option<([u64; 3], (u32, u32))>,
}
impl GroundCamera {
    fn stationary(&mut self, pose: [u64; 3], size: (u32, u32)) -> bool {
        let current = (pose, size);
        self.last.replace(current) == Some(current)
    }
}
/// OK UnitTooltip / BuildingTooltip. Use real UI time so a paused replay
/// can still be inspected. Moving the camera must not restart this tween.
#[derive(Default)]
struct TooltipReveal {
    current: Option<(String, std::time::Instant)>,
}
impl TooltipReveal {
    fn update(&mut self, uid: Option<&str>, now: std::time::Instant) -> u8 {
        let Some(uid) = uid else {
            self.current = None;
            return 255;
        };
        if let Some((target, start)) = &self.current
            && target == uid
        {
            let t = (now.duration_since(*start).as_secs_f64() / 0.2).min(1.);
            return (255. * t * (2. - t)).round() as u8;
        }
        self.current = Some((uid.to_owned(), now));
        0
    }
}
pub struct Art<'a> {
    #[cfg(ok_hud_preview)]
    counters: warzone_app_client::hud::counters::Counters,
    tooltip: TooltipReveal,
    tooltip_alpha: u8,
    pub cache_ground: bool,
    ground: Option<GroundCache<'a>>,
    winter: winter::Winter<'a>,
    ground_camera: GroundCamera,
    ground_hits: u64,
    ground_misses: u64,
    pub cache_source_views: bool,
    source_view: Option<SourceViewCache<'a>>,
    source_view_key: Vec<u8>,
    source_view_hits: u64,
    source_view_misses: u64,
    line_layouts: std::cell::RefCell<HashMap<String, Vec<String>>>,
    premultiplied: HashSet<String>,
    opaque_panels: HashSet<String>,
    portrait_bounds: HashMap<String, Option<[u32; 4]>>,
    pub trace_source_buttons: bool,
    source_button_trace: Vec<serde_json::Value>,
    working_playback: warzone_app_client::world::WorkingPlayback,
    outlines: outlines::Cache<'a>,
    textures: HashMap<String, Texture<'a>>,
    image_info: HashMap<String, warzone_app_client::ImageInfo>,
    pack: PathBuf,
    texture_used: HashMap<String, u64>,
    warm_ui: std::collections::HashSet<String>,
    texture_bytes: u64,
    texture_budget: u64,
    texture_limit: usize,
    texture_hits: u64,
    texture_decodes: u64,
    texture_evictions: u64,
    frame: u64,
    fonts: Vec<Font<'static>>,
    ink: u32,
    styled: bool,
    text: HashMap<String, Texture<'a>>,
    label_used: HashMap<String, u64>,
    label_clock: u64,
    label_bytes: u64,
    label_hits: u64,
    label_rasters: u64,
    label_evictions: u64,
    creator: &'a TextureCreator<WindowContext>,
}
impl<'a> Art<'a> {
    pub fn load(
        creator: &'a TextureCreator<WindowContext>,
        scene: &Scene,
        pack: &Path,
    ) -> Result<Self, String> {
        let bytes = std::fs::read(contained_file(pack, &scene.font)?).map_err(|e| e.to_string())?;
        let font = Font::try_from_vec(bytes).ok_or("Invalid font")?;
        let bold_font = if let Some(hud) = &scene.hud {
            let bytes =
                std::fs::read(contained_file(pack, &hud.bold_font)?).map_err(|e| e.to_string())?;
            Font::try_from_vec(bytes).ok_or("Invalid HUD bold font")?
        } else {
            font.clone()
        };
        let mut fonts = vec![
            font.clone(),
            bold_font,
            font.clone(),
            font.clone(),
            font.clone(),
            font,
        ];
        fonts.resize(18, fonts[BODY].clone());
        if let Some(p) = &scene.presentation {
            for (index, role) in [
                (CJK_FALLBACK, "cjk_fallback"),
                (BODY, "body"),
                (BUTTON, "button"),
                (TITLE, "title"),
                (LEVEL, "level"),
                (PT, "pt"),
                (PT_BOLD, "pt_bold"),
                (BODY_BOLD, "body_bold"),
                (IMPACT, "impact"),
                (BODY_ITALIC, "body_italic"),
                (BODY_BOLD_ITALIC, "body_bold_italic"),
                (BUTTON_MEDIUM, "button_medium"),
                (HEAVY, "heavy"),
                (HEAVY_ITALIC, "heavy_italic"),
                (PT_ITALIC, "pt_italic"),
                (PT_BOLD_ITALIC, "pt_bold_italic"),
            ] {
                let Some(face) = p.fonts.get(role) else {
                    // Older published packs remain usable with their previous
                    // fallback. Current packs carry the exact original faces.
                    let fallback = match index {
                        BUTTON_MEDIUM | HEAVY | HEAVY_ITALIC => BUTTON,
                        PT_ITALIC => PT,
                        PT_BOLD_ITALIC => PT_BOLD,
                        _ => index,
                    };
                    fonts[index] = fonts[fallback].clone();
                    continue;
                };
                let bytes =
                    std::fs::read(contained_file(pack, &face.path)?).map_err(|e| e.to_string())?;
                fonts[index] =
                    Font::try_from_vec(bytes).ok_or("Invalid original interface font")?;
            }
        }
        #[cfg(ok_hud_preview)]
        ok_hud::add_fonts(&mut fonts)?;
        Ok(Self {
            #[cfg(ok_hud_preview)]
            counters: Default::default(),
            cache_ground: true,
            ground: None,
            winter: Default::default(),
            ground_camera: GroundCamera::default(),
            ground_hits: 0,
            ground_misses: 0,
            tooltip: TooltipReveal::default(),
            tooltip_alpha: 255,
            cache_source_views: true,
            source_view: None,
            source_view_key: Vec::new(),
            source_view_hits: 0,
            source_view_misses: 0,
            line_layouts: std::cell::RefCell::new(HashMap::new()),
            premultiplied: HashSet::new(),
            opaque_panels: HashSet::new(),
            portrait_bounds: scene
                .interface
                .iter()
                .flat_map(|ui| {
                    ui.unit_thumbs
                        .values()
                        .chain(ui.shop_unit_thumbs.values())
                        .chain(ui.resource_icons.values())
                        .chain(ui.building_thumbs.values())
                        .chain(
                            ui.symbols
                                .iter()
                                .filter(|(k, _)| {
                                    k.starts_with("upgrade_large_")
                                        || k.starts_with("speedup_item_")
                                })
                                .map(|(_, symbol)| symbol)
                                .chain(ui.item_icons.values())
                                .filter_map(|symbol| match symbol.nodes.as_slice() {
                                    [n] if n.kind == "image" && n.source.is_none() => {
                                        Some(&n.texture)
                                    }
                                    _ => None,
                                }),
                        )
                })
                .chain(scene.shop.iter().flat_map(|shop| {
                    shop.items
                        .values()
                        .filter(|item| {
                            scene
                                .construction
                                .as_ref()
                                .is_some_and(|c| c.buildings.contains_key(&item.id))
                                || item.kind == "special_items"
                        })
                        .map(|item| &item.thumbnail)
                }))
                .chain(
                    scene
                        .upgrades
                        .iter()
                        .flat_map(|u| u.models.values().map(|m| &m.thumbnail)),
                )
                .map(|texture| (texture.clone(), None))
                .collect(),
            trace_source_buttons: false,
            source_button_trace: Vec::new(),
            working_playback: Default::default(),
            outlines: Default::default(),
            textures: HashMap::new(),
            image_info: scene.textures.clone(),
            pack: pack.to_owned(),
            texture_used: HashMap::new(),
            warm_ui: Default::default(),
            texture_bytes: 0,
            // Flash adds separate direction, rubble and activity atlases. Start
            // with the mobile cache and expand only for a dense visible frame.
            texture_budget: 96 * 1024 * 1024,
            texture_limit: 192,
            texture_hits: 0,
            texture_decodes: 0,
            texture_evictions: 0,
            frame: 0,
            fonts,
            ink: 0xf5f0d5,
            styled: scene.presentation.is_some(),
            text: HashMap::new(),
            label_used: HashMap::new(),
            label_clock: 0,
            label_bytes: 0,
            label_hits: 0,
            label_rasters: 0,
            label_evictions: 0,
            creator,
        })
    }
    // Keep the lazy loader, with bounded warm residency across window changes.
    // Two-frame eviction forced every returning dialog to decode/upload again.
    fn evict_texture(&mut self, key: &str) {
        if let Some(texture) = self.textures.remove(key) {
            let q = texture.query();
            self.texture_bytes -= q.width as u64 * q.height as u64 * 4;
            self.texture_evictions += 1;
        }
        self.texture_used.remove(key);
        self.premultiplied.remove(key);
        self.outlines.evict(key);
        self.winter.evict(key);
    }
    fn reserve_texture(&mut self, bytes: u64) -> Result<(), String> {
        const MAX_ATLAS: u64 = 96 * 1024 * 1024;
        if bytes > MAX_ATLAS {
            return Err("Source atlas exceeds 96 MiB".into());
        }
        while self.texture_bytes + bytes > self.texture_budget
            || self.textures.len() >= self.texture_limit
        {
            // Never destroy an atlas already queued for this frame's draw.
            let victim = self
                .textures
                .keys()
                .filter(|k| self.texture_used.get(*k).copied().unwrap_or(0) < self.frame)
                .min_by_key(|k| self.texture_used.get(*k).copied().unwrap_or(0))
                .cloned();
            let Some(key) = victim else {
                // All remaining textures are queued for this frame. Evicting
                // them here would also force decoding them on the next draw.
                if self.texture_bytes + bytes > 192 * 1024 * 1024 || self.textures.len() >= 384 {
                    return Err("Visible textures exceed 192 MiB or 384 atlases".into());
                }
                if self.texture_bytes + bytes > self.texture_budget {
                    self.texture_budget =
                        (self.texture_bytes + bytes).next_multiple_of(16 * 1024 * 1024);
                }
                if self.textures.len() >= self.texture_limit {
                    self.texture_limit += 32;
                }
                break;
            };
            self.evict_texture(&key);
        }
        Ok(())
    }
    fn ensure_texture(&mut self, key: &str) -> Result<(), String> {
        self.ensure_texture_pixels(key, key, false, None)
    }
    fn ensure_texture_pixels(
        &mut self,
        key: &str,
        source: &str,
        grayscale: bool,
        terrain: Option<&[warzone_app_client::TerrainSprite]>,
    ) -> Result<(), String> {
        if let Some(used) = self.texture_used.get_mut(key) {
            *used = self.frame;
        } else {
            self.texture_used.insert(key.to_owned(), self.frame);
        }
        if self.textures.contains_key(key) {
            self.texture_hits += 1;
            return Ok(());
        }
        let expected = self
            .image_info
            .get(source)
            .ok_or("Unknown texture")?
            .clone();
        let atlas_bytes = expected.width as u64 * expected.height as u64 * 4;
        self.reserve_texture(atlas_bytes)?;
        let path = contained_file(&self.pack, source)?;
        let mut decoder =
            png::Decoder::new(BufReader::new(File::open(path).map_err(|e| e.to_string())?));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let mut pixels = vec![0; reader.output_buffer_size().ok_or("PNG is too large")?];
        let info = reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
        if (info.width, info.height) != (expected.width, expected.height) {
            return Err("PNG metadata mismatch".into());
        }
        let mut rgba = Vec::with_capacity(info.width as usize * info.height as usize * 4);
        let bytes = &pixels[..info.buffer_size()];
        match info.color_type {
            png::ColorType::Rgba => rgba.extend_from_slice(bytes),
            png::ColorType::Rgb => {
                for p in bytes.chunks_exact(3) {
                    rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
            }
            png::ColorType::Grayscale => {
                for &v in bytes {
                    rgba.extend_from_slice(&[v, v, v, 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for p in bytes.chunks_exact(2) {
                    rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
                }
            }
            _ => return Err("PNG palette was not expanded".into()),
        }
        let mut texture = self
            .creator
            .create_texture_static(PixelFormatEnum::RGBA32, info.width, info.height)
            .map_err(|e| e.to_string())?;
        let premultiplied = source_premultiplied_blend(&mut texture);
        if premultiplied {
            self.premultiplied.insert(key.to_owned());
        } else {
            texture.set_blend_mode(sdl2::render::BlendMode::Blend);
        }
        if key.starts_with("#health_mask:") || key.starts_with("#health_lime:") {
            health_pixels(
                &mut rgba,
                info.width as usize,
                key.starts_with("#health_mask:"),
            );
        } else if key.starts_with("#deployment_hover:") {
            deployment_hover_pixels(&mut rgba);
        } else if key.starts_with("#source_highlight_fill:") {
            source_highlight_button_fill(&mut rgba, info.width as usize, info.height as usize);
        } else if key.starts_with("#source_highlight:") {
            source_highlight_pixels(&mut rgba);
        }
        if let Some(tiles) = terrain {
            self.winter.prepare(key, tiles, info.width, &rgba);
        }
        if expected.sparrow_rgba4444 {
            source_sparrow_pixels(&mut rgba, grayscale, premultiplied);
        } else {
            source_image_pixels(&mut rgba, grayscale, premultiplied);
        }
        if key == source {
            self.outlines.capture(key, info.width, &rgba);
        }
        if let Some(crop) = self.portrait_bounds.get_mut(source) {
            crop.get_or_insert_with(|| portrait_bounds(&rgba, info.width, info.height));
        }
        if key == source && opaque_panel(&rgba, info.width as usize, info.height as usize) {
            self.opaque_panels.insert(key.to_owned());
        }
        texture
            .update(None, &rgba, info.width as usize * 4)
            .map_err(|e| e.to_string())?;
        // SPGLTexture.init explicitly calls setFilter:1. That chooses GL_LINEAR
        // for magnification and linear sampling for minification (0x2166b5),
        // whereas SDL's default nearest sampling pixelated the recovered art.
        texture.set_scale_mode(if premultiplied {
            sdl2::render::ScaleMode::Linear
        } else {
            sdl2::render::ScaleMode::Nearest
        });
        self.textures.insert(key.to_owned(), texture);
        self.texture_bytes += atlas_bytes;
        self.texture_decodes += 1;
        Ok(())
    }
    pub fn texture_report(&self) -> serde_json::Value {
        let bytes = self.texture_bytes;
        serde_json::json!({"ground_cache_hits":self.ground_hits,"ground_cache_misses":self.ground_misses,"ground_cache_rgba_bytes":self.ground.as_ref().map_or(0,|c|c.size.0 as u64*c.size.1 as u64*4),"ground_cache_budget_bytes":32*1024*1024,"loaded":self.textures.len(),"catalog":self.image_info.len(),"rgba_bytes":bytes,"texture_budget_bytes":self.texture_budget,"texture_limit":self.texture_limit,"texture_hits":self.texture_hits,"texture_decodes":self.texture_decodes,"texture_evictions":self.texture_evictions,"premultiplied_alpha_textures":self.textures.keys().filter(|k|self.premultiplied.contains(*k)).count(),"lazy":true,"stale_frame_eviction":true,"stale_frame_ttl":1800,"label_cache_entries":self.text.len(),"label_entries":self.label_used.len(),"label_rgba_bytes":self.label_bytes,"label_budget_bytes":24*1024*1024,"label_limit":512,"label_hits":self.label_hits,"label_rasters":self.label_rasters,"label_evictions":self.label_evictions,"tutorial_mask_entries":self.text.keys().filter(|k|k.starts_with("source_tutorial_mask:")).count(),"source_view_cache_hits":self.source_view_hits,"source_view_cache_misses":self.source_view_misses,"source_view_cache_rgba_bytes":self.source_view.as_ref().map_or(0,|c|c.size.0 as u64*c.size.1 as u64*4)})
    }
    /// Evict individual cold labels. Clearing the whole map at256 entries
    /// repeatedly rasterized still-visible HUD and dialog text during browsing.
    /// Source masks remain in their separately bounded one-current-mask slot.
    fn insert_label(&mut self, key: String, texture: Texture<'a>) -> Result<(), String> {
        const BUDGET: u64 = 24 * 1024 * 1024;
        let q = texture.query();
        let bytes = q.width as u64 * q.height as u64 * 4;
        if bytes > BUDGET {
            return Err("Label raster exceeds bounded24MiB cache budget".into());
        }
        while self.label_used.len() >= 512 || self.label_bytes + bytes > BUDGET {
            let Some(old) = self
                .label_used
                .iter()
                .min_by_key(|(_, used)| **used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(texture) = self.text.remove(&old) {
                let q = texture.query();
                self.label_bytes -= q.width as u64 * q.height as u64 * 4;
            }
            self.label_used.remove(&old);
            self.label_evictions += 1;
        }
        self.label_bytes += bytes;
        self.text.insert(key.clone(), texture);
        self.label_used.insert(key, self.label_clock);
        self.label_rasters += 1;
        Ok(())
    }
    fn health_changes(
        &mut self,
        canvas: &mut Canvas<Window>,
        assets: &Scene,
        camera: &Camera,
        numbers: &HealthNumbers,
        now: f64,
    ) -> Result<usize, String> {
        let mut draws = 0;
        for change in &numbers.0 {
            let age = now - change.at;
            if !(0. ..DAMAGE_TIME).contains(&age) {
                continue;
            }
            let damage = change.delta < 0;
            let mut style = assets
                .interface
                .as_ref()
                .and_then(|cfg| cfg.symbols.get("unit_health"))
                .and_then(|s| s.nodes.first())
                .cloned();
            if let Some(n) = &mut style {
                n.shadow = damage.then_some(warzone_app_client::interface::TextEffect {
                    color: 0x38150e,
                    alpha: 0.9,
                    strength: 1.,
                    blur_x: 1.5,
                    blur_y: 1.5,
                    offset_x: 0.,
                    offset_y: 0.,
                });
                n.letter_spacing = 0.;
                n.glow = Some(warzone_app_client::interface::TextEffect {
                    color: if damage { 0x401010 } else { 0xffffff },
                    alpha: 1.,
                    strength: 2.,
                    blur_x: 4.,
                    blur_y: 4.,
                    offset_x: 0.,
                    offset_y: 0.,
                });
            }
            let (rise, alpha) = damage_motion(age);
            let [x, y] = change.position;
            let [u, v] = assets.projection.project(x, y);
            // Start near the sprite origin. In Flash this was a child of the
            // model, so high initial offsets put it above the entire tooltip.
            let lift = if change.unit { 0. } else { 24. };
            let [cx, cy] = camera.screen([u, v - lift - rise]);
            let key = self.cache_styled_label(
                &format!("{:+}", change.delta),
                if damage { 17. } else { 16. },
                if damage { BUTTON } else { ARIAL },
                if damage { 0xff7850 } else { 0x00ff00 },
                style.as_ref(),
            )?;
            let tex = self.text.get_mut(&key).unwrap();
            let q = tex.query();
            let zoom = camera.zoom.clamp(0.75, 1.25);
            let (w, h) = (q.width as f64 * zoom, q.height as f64 * zoom);
            tex.set_alpha_mod(alpha);
            let result = canvas.copy_f(
                tex,
                None,
                Some(FRect::new(
                    (cx - w / 2.) as f32,
                    (cy - h / 2.) as f32,
                    w as f32,
                    h as f32,
                )),
            );
            tex.set_alpha_mod(255);
            result?;
            draws += 1;
        }
        Ok(draws)
    }

    fn cache_label(
        &mut self,
        text: &str,
        size: f32,
        face: usize,
        color: u32,
    ) -> Result<String, String> {
        self.cache_styled_label(text, size, face, color, None)
    }
    fn cache_styled_label(
        &mut self,
        text: &str,
        size: f32,
        face: usize,
        color: u32,
        style: Option<&warzone_app_client::interface::Node>,
    ) -> Result<String, String> {
        let key = format!(
            "{size:.1}:{face}:{color}:{text}:{:?}",
            style.map(|n| (n.letter_spacing, &n.shadow, &n.glow))
        );
        self.label_clock = self.label_clock.saturating_add(1);
        if self.text.contains_key(&key) {
            self.label_used.insert(key.clone(), self.label_clock);
            self.label_hits += 1;
            return Ok(key);
        }
        if !self.text.contains_key(&key) {
            let font = &self.fonts[face];
            let scale = if style.is_some() {
                source_text_scale(font, size)
            } else {
                Scale::uniform(size)
            };
            let vm = font.v_metrics(scale);
            let pad = source_label_pad(size, face, style);
            let mut glyphs: Vec<_> = font
                .layout(text, scale, point(pad, vm.ascent + pad))
                .collect();
            if let Some(n) = style {
                for (i, g) in glyphs.iter_mut().enumerate() {
                    let p = g.position();
                    g.set_position(point(p.x + i as f32 * n.letter_spacing as f32, p.y));
                }
            }
            let width = (glyphs
                .iter()
                .filter_map(|g| g.pixel_bounding_box())
                .map(|b| b.max.x)
                .max()
                .unwrap_or(1)
                + pad as i32
                + 1)
            .max(1) as u32;
            let height = (vm.ascent - vm.descent + pad * 2. + 2.).ceil() as u32;
            let pixels = (width as u64)
                .checked_mul(height as u64)
                .filter(|n| *n <= 24 * 1024 * 1024 / 4)
                .ok_or("Label raster exceeds bounded24MiB cache budget")?;
            let mut mask = vec![0u8; pixels as usize];
            for g in glyphs {
                if let Some(bb) = g.pixel_bounding_box() {
                    g.draw(|x, y, v| {
                        let xx = x as i32 + bb.min.x;
                        let yy = y as i32 + bb.min.y;
                        if xx >= 0 && yy >= 0 && (xx as u32) < width && (yy as u32) < height {
                            let k = yy as usize * width as usize + xx as usize;
                            mask[k] = mask[k].max((v * 255.) as u8);
                        }
                    });
                }
            }
            let stroke = style
                .filter(|n| n.glow.is_some())
                .map(|_| source_stroke_mask(&mask, width as usize, height as usize, size as f64));
            let shadow = style.and_then(|n| n.shadow.as_ref()).map(|e| {
                source_shadow_mask(
                    stroke.as_deref().unwrap_or(&mask),
                    width as usize,
                    height as usize,
                    e,
                )
            });
            let fill_shadow = style
                .filter(|n| n.glow.is_some())
                .and_then(|n| n.shadow.as_ref())
                .map(|e| source_shadow_mask(&mask, width as usize, height as usize, e));
            let mut rgba = vec![0u8; mask.len() * 4];
            for y in 0..height as i32 {
                for x in 0..width as i32 {
                    let k = (y as u32 * width + x as u32) as usize;
                    let mut alpha = mask[k];
                    let mut rgb = color;
                    if face == TITLE && style.is_none_or(|n| n.shadow.is_none() && n.glow.is_none())
                    {
                        let mut edge = 0;
                        for dy in -2..=2 {
                            for dx in -2..=2 {
                                let (px, py) = (x + dx, y + dy);
                                if px >= 0 && py >= 0 && px < width as i32 && py < height as i32 {
                                    edge = edge.max(mask[(py as u32 * width + px as u32) as usize]);
                                }
                            }
                        }
                        if alpha == 0 {
                            alpha = edge;
                            rgb = 0x271f15;
                        }
                    }
                    let mut out = [0f64; 4];
                    let mut over = |rgb: u32, a: f64| {
                        let remain = 1. - a;
                        for (i, shift) in [16, 8, 0].into_iter().enumerate() {
                            out[i] = ((rgb >> shift) & 255) as f64 * a + out[i] * remain;
                        }
                        out[3] = a + out[3] * remain;
                    };
                    if let Some(n) = style {
                        if let (Some(e), Some(mask)) = (&n.shadow, &shadow) {
                            over(e.color, mask[k] as f64 / 255. * source_shadow_alpha(e));
                        }
                        if let (Some(e), Some(mask)) = (&n.glow, &stroke) {
                            over(e.color, mask[k] as f64 / 255.);
                            // MTLabel draws the stroked+filled line, then the
                            // ordinary filled line, both with CGContext shadow.
                            over(rgb, alpha as f64 / 255.);
                            if let (Some(e), Some(mask)) = (&n.shadow, &fill_shadow) {
                                over(e.color, mask[k] as f64 / 255. * source_shadow_alpha(e));
                            }
                        }
                    }
                    over(rgb, alpha as f64 / 255.);
                    let a = out[3];
                    rgba[k * 4..k * 4 + 4].copy_from_slice(&[
                        if a > 0. { (out[0] / a) as u8 } else { 0 },
                        if a > 0. { (out[1] / a) as u8 } else { 0 },
                        if a > 0. { (out[2] / a) as u8 } else { 0 },
                        (a * 255.) as u8,
                    ]);
                }
            }
            let mut texture = self
                .creator
                .create_texture_static(PixelFormatEnum::RGBA32, width, height)
                .map_err(|e| e.to_string())?;
            texture
                .update(None, &rgba, width as usize * 4)
                .map_err(|e| e.to_string())?;
            texture.set_blend_mode(sdl2::render::BlendMode::Blend);
            self.insert_label(key.clone(), texture)?;
        }
        Ok(key)
    }
    fn label(
        &mut self,
        canvas: &mut Canvas<Window>,
        text: &str,
        x: i32,
        y: i32,
    ) -> Result<(), String> {
        let key = self.cache_label(text, 20., BODY, self.ink)?;
        let t = &self.text[&key];
        let q = t.query();
        canvas.copy(t, None, Some(Rect::new(x, y, q.width, q.height)))
    }
    fn fit_label(
        &mut self,
        canvas: &mut Canvas<Window>,
        text: &str,
        area: Rect,
    ) -> Result<(), String> {
        self.fit_text(canvas, text, area, 20., BODY, self.ink)
    }
    fn fit_text(
        &mut self,
        canvas: &mut Canvas<Window>,
        text: &str,
        area: Rect,
        size: f32,
        face: usize,
        color: u32,
    ) -> Result<(), String> {
        let key = self.cache_label(text, size, face, color)?;
        let t = &self.text[&key];
        let q = t.query();
        let fit = (area.width() as f64 / q.width as f64)
            .min(area.height() as f64 / q.height as f64)
            .min(1.0);
        canvas.copy(
            t,
            None,
            Some(Rect::new(
                area.x(),
                area.y(),
                (q.width as f64 * fit).max(1.) as u32,
                (q.height as f64 * fit).max(1.) as u32,
            )),
        )
    }
    fn skin(
        &mut self,
        canvas: &mut Canvas<Window>,
        key: &str,
        area: Rect,
        border: u32,
    ) -> Result<(), String> {
        self.ensure_texture(key)?;
        let t = &self.textures[key];
        let q = t.query();
        let b = border
            .min(q.width / 2)
            .min(q.height / 2)
            .min(area.width() / 2)
            .min(area.height() / 2);
        let xs = [0, b, q.width - b, q.width];
        let ys = [0, b, q.height - b, q.height];
        let dx = [
            area.x(),
            area.x() + b as i32,
            area.right() - b as i32,
            area.right(),
        ];
        let dy = [
            area.y(),
            area.y() + b as i32,
            area.bottom() - b as i32,
            area.bottom(),
        ];
        for y in 0..3 {
            for x in 0..3 {
                let (w, h) = (dx[x + 1] - dx[x], dy[y + 1] - dy[y]);
                if w > 0 && h > 0 {
                    canvas.copy(
                        t,
                        Some(Rect::new(
                            xs[x] as i32,
                            ys[y] as i32,
                            xs[x + 1] - xs[x],
                            ys[y + 1] - ys[y],
                        )),
                        Some(Rect::new(dx[x], dy[y], w as u32, h as u32)),
                    )?;
                }
            }
        }
        Ok(())
    }
    fn button(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        area: Rect,
        text: &str,
        ready: bool,
    ) -> Result<(), String> {
        if let Some(p) = &scene.presentation {
            self.skin(canvas, &p.button, area, 8)?;
            if !ready {
                canvas.set_draw_color(Color::RGBA(0, 0, 0, 150));
                canvas.fill_rect(area)?;
            }
        } else {
            canvas.set_draw_color(if ready {
                Color::RGB(79, 110, 30)
            } else {
                Color::RGB(55, 61, 46)
            });
            canvas.fill_rect(area)?;
        }
        self.fit_text(
            canvas,
            text,
            Rect::new(
                area.x() + 8,
                area.y() + 3,
                area.width().saturating_sub(16),
                area.height().saturating_sub(6),
            ),
            20.,
            BUTTON,
            if self.styled { 0xffffff } else { self.ink },
        )
    }
    fn original_hud(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        camera: &Camera,
        values: &warzone_app_client::hud::Values,
    ) -> Result<(), String> {
        #[cfg(ok_hud_preview)]
        if let Some(panel) = warzone_app_client::hud::panel(camera) {
            return self.ok_hud(canvas, scene, values, panel);
        }
        let Some(hud) = &scene.hud else { return Ok(()) };
        let old_clip = canvas.clip_rect();
        canvas.set_clip_rect(Rect::new(
            0,
            0,
            camera.width,
            warzone_app_client::hud::height(scene, camera) as u32,
        ));
        for n in &hud.nodes {
            let s = warzone_app_client::hud::node_scale(n, camera);
            if n.kind == "image" {
                let pressed = warzone_app_client::hud::plus_pressed(n, camera, values);
                let key = if pressed {
                    format!("#source_highlight:{}", n.texture)
                } else {
                    n.texture.clone()
                };
                self.ensure_texture_pixels(&key, &n.texture, false, None)?;
                let t = &self.textures[&key];
                let q = t.query();
                let r = warzone_app_client::hud::image_rect(n, camera);
                let p = if n.binding.is_empty() || n.binding.starts_with("counter:") {
                    1.0
                } else {
                    values.progress.get(&n.binding).copied().unwrap_or(0.0)
                };
                if p > 0.0 {
                    canvas.copy_f(
                        t,
                        Some(Rect::new(
                            0,
                            0,
                            ((q.width as f64 * p).round() as u32).max(1),
                            q.height,
                        )),
                        Some(FRect::new(
                            r[0] as f32,
                            r[1] as f32,
                            (r[2] * p) as f32,
                            r[3] as f32,
                        )),
                    )?;
                }
            } else if let Some(text) = values.texts.get(&n.binding).filter(|t| !t.is_empty()) {
                // MTLabel consumes an EM point size. The legacy HUD path used
                // rusttype's ascent/descent size and shrank it again to the box.
                let mut node = warzone_app_client::interface::Node {
                    source: None,
                    id: n.binding.clone(),
                    group: String::new(),
                    kind: "text".into(),
                    rect: warzone_app_client::hud::image_rect(n, camera),
                    rotation: 0.,
                    texture: String::new(),
                    text: text.clone(),
                    font_family: n.font_family.clone(),
                    font_size: n.font_size * s,
                    bold: n.bold,
                    italic: false,
                    flip_x: false,
                    align: n.align.clone(),
                    line_height: n.font_size * 1.2 * s,
                    multiline: false,
                    color: n.color,
                    parents: vec![format!("source_label_scale_{s}")],
                    letter_spacing: 0.,
                    shadow: n.shadow.clone(),
                    glow: n.glow.clone(),
                };
                for e in [&mut node.shadow, &mut node.glow].into_iter().flatten() {
                    e.blur_x *= s;
                    e.blur_y *= s;
                    e.offset_x *= s;
                    e.offset_y *= s;
                }
                let mut labels = warzone_app_client::interface::View::default();
                labels.draws.push(warzone_app_client::interface::Draw {
                    node,
                    clip: None,
                    progress: 1.,
                    opacity: 255,
                    grayscale: false,
                });
                self.source_interface(canvas, &labels)?;
            }
        }
        canvas.set_clip_rect(old_clip);
        Ok(())
    }
    // Both outlines use one marker setting on the home map, visits and in battle.
    fn fire_perimeter(
        &mut self,
        canvas: &mut Canvas<Window>,
        textures: Option<&RingTextures>,
        view: &warzone_app_client::interface::View,
        projection: &warzone_app_client::Projection,
        zoom: f64,
        new_markers: bool,
    ) -> Result<(), String> {
        let points = &view.battle_attack_area;
        if points.is_empty() {
            return Ok(());
        }
        if let Some(art) = textures
            .filter(|_| new_markers)
            .and_then(|t| t.fire_area.as_ref())
        {
            let size = [2. * projection.half_width, 2. * projection.half_height];
            warzone_app_client::battle_selection::fire_area(
                points,
                projection.half_width * zoom,
                |i, p| self.centered_ring(canvas, &art[i], p, zoom, size),
            )?;
        } else {
            source_attack_area(canvas, points, zoom)?;
        }
        blind_zone(canvas, &view.battle_blind_area, zoom, new_markers)
    }

    fn placement_tile(
        &mut self,
        canvas: &mut Canvas<Window>,
        textures: Option<&RingTextures>,
        quad: [[f64; 2]; 4],
        valid: bool,
        alpha: u8,
    ) -> Result<(), String> {
        if let Some(cells) = textures.and_then(|t| t.placement.as_ref()) {
            let key = &cells[usize::from(!valid)];
            self.ensure_texture(key)?;
            // Map the diamond corners to the actual footprint, including
            // rectangular buildings and rotated plots. Alpha is in the SWF.
            let uv = [[0.5, 0.], [1., 0.5], [0.5, 1.], [0., 0.5]];
            let vertices = [0, 1, 2, 3].map(|i| Vertex {
                position: FPoint::new(quad[i][0] as f32, quad[i][1] as f32),
                color: Color::WHITE,
                tex_coord: FPoint::new(uv[i][0], uv[i][1]),
            });
            return canvas.render_geometry(
                &vertices,
                Some(&self.textures[key]),
                &[0, 1, 2, 0, 2, 3],
            );
        }
        let color = if valid {
            Color::RGBA(0, 255, 0, alpha)
        } else {
            Color::RGBA(255, 0, 0, alpha)
        };
        source_quad(canvas, quad, color)
    }

    fn selection_ring(
        &mut self,
        canvas: &mut Canvas<Window>,
        textures: &RingTextures,
        ring: Ring,
        zoom: f64,
        seconds: f64,
    ) -> Result<(), String> {
        let i = ring.size.clamp(1, 4) - 1;
        let key = &match ring.side {
            RingSide::Own => &textures.green,
            RingSide::Ally => textures.blue.as_ref().unwrap_or(&textures.yellow),
            RingSide::Enemy => &textures.red,
        }[i];
        // The 60-frame Flash tween peaks halfway through its 1.5 s loop.
        // Frame 1 still includes the transparent margin for the largest frame.
        let pulse = 1. - (seconds.rem_euclid(1.5) / 0.75 - 1.).abs();
        let pad = ring.padding();
        let scale = zoom * pad * (1. + pulse * [0.06, 0.06 / 1.30, 0.05, 0.04][i]);
        // Logical Flash canvases stay the same for 1x and high-resolution packs.
        let size = [[111., 56.], [245., 124.], [370., 186.], [491., 246.]][i];
        self.centered_ring(canvas, key, ring.center, scale, size)?;
        if ring.targeted
            && let Some(target) = &textures.target
        {
            // Sprite 85 is a single frame. Give both rims the same pulse.
            self.target_cursor(canvas, target, ring, scale)?;
        }
        Ok(())
    }

    fn target_cursor(
        &mut self,
        canvas: &mut Canvas<Window>,
        target: &str,
        ring: Ring,
        scale: f64,
    ) -> Result<(), String> {
        if ring.converts {
            // Conversion has its own silhouette cue, including on confirmation.
            return Ok(());
        }
        self.centered_ring(
            canvas,
            target,
            ring.center,
            scale * ring.target_factor(),
            [92., 46.],
        )
    }

    fn centered_ring(
        &mut self,
        canvas: &mut Canvas<Window>,
        key: &str,
        [x, y]: [f64; 2],
        scale: f64,
        [width, height]: [f64; 2],
    ) -> Result<(), String> {
        self.ensure_texture(key)?;
        let w = width * scale;
        let h = height * scale;
        canvas.copy_f(
            &self.textures[key],
            None,
            Some(FRect::new(
                (x - w * 0.5) as f32,
                (y - h * 0.5) as f32,
                w as f32,
                h as f32,
            )),
        )
    }

    fn sprite(
        &mut self,
        canvas: &mut Canvas<Window>,
        camera: &Camera,
        texture: &str,
        src: [u32; 4],
        r: [f64; 4],
        origin: [f64; 2],
    ) -> Result<bool, String> {
        let Some(target) = visible_sprite_rect(camera, r, origin) else {
            return Ok(false);
        };
        self.ensure_texture(texture)?;
        canvas.copy_f(
            &self.textures[texture],
            Some(Rect::new(src[0] as i32, src[1] as i32, src[2], src[3])),
            Some(target),
        )?;
        Ok(true)
    }
    fn modulated_sprite(
        &mut self,
        canvas: &mut Canvas<Window>,
        camera: &Camera,
        texture: &str,
        src: [u32; 4],
        rect: [f64; 4],
        origin: [f64; 2],
        tint: Color,
    ) -> Result<bool, String> {
        if tint == Color::WHITE {
            return self.sprite(canvas, camera, texture, src, rect, origin);
        }
        let Some(target) = visible_sprite_rect(camera, rect, origin) else {
            return Ok(false);
        };
        self.ensure_texture(texture)?;
        let premultiplied = self.premultiplied.contains(texture);
        let channel = |v: u8| {
            if premultiplied {
                ((u16::from(v) * u16::from(tint.a) + 127) / 255) as u8
            } else {
                v
            }
        };
        let atlas = self.textures.get_mut(texture).unwrap();
        atlas.set_color_mod(channel(tint.r), channel(tint.g), channel(tint.b));
        atlas.set_alpha_mod(tint.a);
        let result = canvas.copy_f(
            atlas,
            Some(Rect::new(src[0] as i32, src[1] as i32, src[2], src[3])),
            Some(target),
        );
        // Atlases are shared by other entities. Restore even if SDL rejects a copy.
        let atlas = self.textures.get_mut(texture).unwrap();
        atlas.set_color_mod(255, 255, 255);
        atlas.set_alpha_mod(255);
        result.map(|()| true)
    }
    fn wreck_track(
        &mut self,
        canvas: &mut Canvas<Window>,
        camera: &Camera,
        track: &warzone_app_client::Track,
        origin: [f64; 2],
        seconds: f64,
        modulation: Color,
        vehicle: bool,
    ) -> Result<usize, String> {
        let (before, after, mix) = warzone_app_client::unit_recovery::loop_frames(track, seconds);
        let mut draws = 0;
        let mut draw =
            |sprite: &warzone_app_client::Sprite, rect, opacity: f64| -> Result<(), String> {
                let alpha = (f64::from(modulation.a) * opacity).round() as u8;
                if alpha > 0 {
                    draws += self.modulated_sprite(
                        canvas,
                        camera,
                        &track.texture,
                        sprite.src,
                        rect,
                        origin,
                        Color {
                            a: alpha,
                            ..modulation
                        },
                    )? as usize;
                }
                Ok(())
            };
        if before.len() != after.len() {
            // Some source clips change their layer stack. Keep its original order.
            for sprite in if mix < 0.5 { before } else { after } {
                draw(sprite, sprite.rect, 1.)?;
            }
            return Ok(draws);
        }
        for (a, b) in before.iter().zip(after) {
            if a.src == b.src {
                let rect = std::array::from_fn(|i| a.rect[i] + (b.rect[i] - a.rect[i]) * mix);
                draw(a, rect, 1.)?;
            } else {
                // The moving layer on a wrecked vehicle is translucent smoke.
                // Keep an opaque base under infantry poses to avoid flashing
                // the terrain through the soldier between atlas frames.
                draw(a, a.rect, if vehicle { 1. - mix } else { 1. })?;
                draw(b, b.rect, mix)?;
            }
        }
        Ok(draws)
    }
    fn direct_ground(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        camera: &Camera,
        winter: bool,
    ) -> Result<usize, String> {
        // SDL window-resize notification and drawable resize can arrive in
        // adjacent frames. Ground always occupies the whole current target.
        canvas.set_viewport(None);
        canvas.set_draw_color(Color::BLACK);
        canvas.clear();
        let software = canvas.info().name == "software";
        let mut draws = 0;
        // A zoom can expose more than 6,000 consecutive tiles from one
        // atlas. Pin and look up its texture once per visible run, retaining
        // authored layer order and laziness for fully off-screen runs.
        let (below, details, above) = match scene.ground_detail_layer {
            Some(i) if i <= scene.terrain.len() => (
                &scene.terrain[..i],
                &ground_details(scene)[..],
                &scene.terrain[i..],
            ),
            _ => (&scene.terrain[..], &[][..], &[][..]),
        };
        for (layer, snow) in [(below, winter), (details, false), (above, false)] {
            for run in layer.chunk_by(|a, b| a.texture == b.texture) {
                let mut visible = run
                    .iter()
                    .filter_map(|tile| {
                        visible_ground_rect(camera, tile.rect, software)
                            .map(|target| (tile, target))
                    })
                    .peekable();
                if visible.peek().is_none() {
                    continue;
                }
                let source = &run[0].texture;
                let seasonal;
                let key = if snow {
                    seasonal = format!("#winter:{source}");
                    self.ensure_texture_pixels(&seasonal, source, false, Some(run))?;
                    &seasonal
                } else {
                    self.ensure_texture(source)?;
                    source
                };
                let atlas = &self.textures[key];
                for (tile, target) in visible {
                    if snow {
                        self.winter.queue(key, tile, target);
                    }
                    let [x, y, w, h] = tile.src;
                    canvas.copy_f(
                        atlas,
                        Some(Rect::new(x as i32, y as i32, w, h)),
                        Some(target),
                    )?;
                    draws += 1;
                }
            }
            if snow {
                draws += self.winter.ground(canvas, self.creator)?;
            }
        }
        Ok(draws)
    }
    fn cached_ground(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        camera: &Camera,
        tactical: bool,
        winter: bool,
    ) -> Result<usize, String> {
        const BUDGET: u64 = 32 * 1024 * 1024;
        canvas.set_viewport(None);
        let size = canvas.output_size()?;
        let renderer = canvas.info().name;
        // Winter adds a second terrain pass. Cache only the static map;
        // the snow particles are drawn later, even on a cache hit.
        let web_cache =
            cfg!(target_os = "emscripten") && (tactical || winter) && renderer == "opengles2";
        // Software's window and RGBA target round blending differently.
        if !self.cache_ground
            || !(renderer == "opengl" || web_cache)
            || size.0 as u64 * size.1 as u64 * 4 > BUDGET
        {
            self.ground = None;
            self.ground_camera = GroundCamera::default();
            return self.direct_ground(canvas, scene, camera, winter);
        }
        let pose = [
            camera.x.to_bits(),
            camera.y.to_bits(),
            camera.zoom.to_bits(),
        ];
        // SDL checks framebuffer completeness synchronously on WebGL target
        // switches. Never switch every frame during scripted pans or zooms.
        if web_cache && !self.ground_camera.stationary(pose, size) {
            return self.direct_ground(canvas, scene, camera, winter);
        }
        let mut cached = self
            .ground
            .take()
            .filter(|old| old.size == size && old.winter == winter);
        let same_layers = cached.as_ref().is_some_and(|old| {
            old.terrain == scene.terrain
                && old.details == *ground_details(scene)
                && old.detail_layer == scene.ground_detail_layer
        });
        if same_layers && cached.as_ref().is_some_and(|old| old.camera == pose) {
            let old = cached.as_ref().unwrap();
            canvas.copy(&old.texture, None, None)?;
            let draws = old.draws;
            self.ground_hits += 1;
            self.ground = cached;
            return Ok(draws);
        }
        if cached.is_none() {
            let Ok(mut texture) =
                self.creator
                    .create_texture_target(PixelFormatEnum::RGBA32, size.0, size.1)
            else {
                return self.direct_ground(canvas, scene, camera, winter);
            };
            // Ground includes the opaque background, so a 1:1 replacement copy
            // introduces neither another alpha blend nor a resampling pass.
            texture.set_blend_mode(sdl2::render::BlendMode::None);
            texture.set_scale_mode(sdl2::render::ScaleMode::Nearest);
            cached = Some(GroundCache {
                winter,
                size,
                camera: pose,
                texture,
                terrain: Vec::new(),
                details: Vec::new(),
                detail_layer: None,
                draws: 0,
            });
        }
        let mut cached = cached.unwrap();
        let mut rendered = Ok(0);
        let clip = canvas.clip_rect();
        source_clip(canvas, None)?;
        canvas
            .with_texture_canvas(&mut cached.texture, |target| {
                rendered = self.direct_ground(target, scene, camera, winter);
            })
            .map_err(|e| e.to_string())?;
        source_clip(canvas, clip)?;
        let draws = rendered?;
        if !same_layers {
            cached.terrain.clone_from(&scene.terrain);
            cached.details.clone_from(ground_details(scene));
            cached.detail_layer = scene.ground_detail_layer;
        }
        cached.camera = pose;
        cached.draws = draws;
        self.ground_misses += 1;
        canvas.copy(&cached.texture, None, None)?;
        self.ground = Some(cached);
        Ok(draws)
    }
    pub fn draw(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        camera: &Camera,
        seconds: f64,
        selected: Option<usize>,
        hud_state: Hud<'_>,
    ) -> Result<usize, String> {
        self.draw_with_assets(canvas, scene, scene, camera, seconds, selected, hud_state)
    }
    pub fn draw_with_assets(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        assets: &Scene,
        camera: &Camera,
        seconds: f64,
        selected: Option<usize>,
        hud_state: Hud<'_>,
    ) -> Result<usize, String> {
        self.frame = self.frame.saturating_add(1);
        let frame = self.frame;
        let stale: Vec<_> = self
            .textures
            .keys()
            .filter(|key| {
                !self.warm_ui.contains(key.as_str())
                    && self
                        .texture_used
                        .get(*key)
                        .is_none_or(|used| used.saturating_add(1800) < frame)
            })
            .cloned()
            .collect();
        for key in stale {
            self.evict_texture(&key);
        }

        let tooltip = hud_state
            .world_markers
            .into_iter()
            .chain(hud_state.original)
            .find_map(|v| v.health_tooltip.as_deref());
        self.tooltip_alpha = self.tooltip.update(tooltip, std::time::Instant::now());
        let background_capture = warzone_app_client::browser::background_capture();
        let covered = hud_state
            .original
            .filter(|_| !background_capture && !hud_state.tactical)
            .and_then(|view| covered_world(view, &self.opaque_panels));
        let winter = winter::on_map(
            hud_state.tactical,
            hud_state.pvp,
            hud_state.world_markers.is_some_and(|v| v.visiting_base),
        ) && warzone_app_client::browser::winter();
        let mut draws = self.cached_ground(canvas, scene, camera, hud_state.tactical, winter)?;
        // SceneBattle leaves destroyed Building artwork in its ground layer.
        // Living actors and the movement overlay must both cover those ruins.
        let ground_ruin = |e: &warzone_app_client::Entity| {
            hud_state.tactical
                && e.kind == "building"
                && e.archived["state"] == 0
                && hud_state
                    .motion
                    .and_then(|(p, t)| p.sample(&e.uid, t))
                    .is_none_or(|p| p.finished_death)
        };
        for e in scene.entities.iter().filter(|e| ground_ruin(e)) {
            let p = scene.projection.project(e.x, e.y);
            for track in &e.tracks {
                for part in track.frame(seconds) {
                    draws += self.sprite(canvas, camera, &track.texture, part.src, part.rect, p)?
                        as usize;
                }
            }
        }
        canvas.set_blend_mode(sdl2::render::BlendMode::Blend);
        if let Some((zones, fill)) = hud_state.zones {
            canvas.set_draw_color(Color::RGBA(80, 200, 255, 190));
            for [x, y, w, h] in zones {
                if hud_state.tactical && hud_state.original.is_some() {
                    let points = [[*x, *y], [x + w, *y], [x + w, y + h], [*x, y + h]];
                    source_quad(
                        canvas,
                        points.map(|p| camera.screen(scene.projection.project(p[0], p[1]))),
                        fill,
                    )?;
                    continue;
                }
                for dx in 0..*w as i32 {
                    for dy in 0..*h as i32 {
                        let x = x + dx as f64;
                        let y = y + dy as f64;
                        let points = [[x, y], [x + 1., y], [x + 1., y + 1.], [x, y + 1.], [x, y]]
                            .map(|p| {
                                let s = camera.screen(scene.projection.project(p[0], p[1]));
                                Point::new(s[0].round() as i32, s[1].round() as i32)
                            });
                        canvas.draw_lines(points.as_slice())?;
                    }
                }
            }
        }
        if let Some(v) = hud_state.world_markers {
            if let Some(parts) = assets
                .interface
                .as_ref()
                .and_then(|ui| ui.expansion_borders.as_ref())
                && !v.world_border_parts.is_empty()
            {
                let mut draw_borders = |canvas: &mut Canvas<Window>, clip: Option<Rect>| {
                    for part in &v.world_border_parts {
                        let [x, y, w, h] = part.rect.map(|c| c as f32);
                        if clip.is_some_and(|r| {
                            x >= r.right() as f32
                                || y >= r.bottom() as f32
                                || x + w <= r.left() as f32
                                || y + h <= r.top() as f32
                        }) {
                            continue;
                        }
                        let key = &parts[part.index];
                        self.ensure_texture(key)?;
                        canvas.copy_f(&self.textures[key], None, Some(FRect::new(x, y, w, h)))?;
                    }
                    Ok::<_, String>(())
                };
                if let Some(area) = covered
                    && hud_state.original.is_some_and(|view| {
                        view.hits.iter().any(|hit| {
                            matches!(
                                hit.action,
                                warzone_app_client::interface::Action::ShopTab(_)
                            )
                        })
                    })
                    && canvas.clip_rect() == sdl2::render::ClippingRect::None
                {
                    // Keep the full destination rectangles for the same texture
                    // sampling at every zoom. Batch clip changes by strip.
                    let result = exposed_border_strips(area, camera.width, camera.height)
                        .into_iter()
                        .flatten()
                        .try_for_each(|clip| {
                            source_clip(canvas, clip)?;
                            draw_borders(canvas, Some(clip))
                        });
                    source_clip(canvas, None)?;
                    result?;
                } else {
                    draw_borders(canvas, None)?;
                }
            }
            for edge in &v.world_boundary {
                source_segment(
                    canvas,
                    edge[0],
                    edge[1],
                    3. * camera.zoom,
                    Color::RGBA(32, 144, 16, 128),
                )?;
            }
        }
        let ghosts = hud_state
            .motion
            .map_or(&[][..], |(p, _)| p.ghosts.as_slice());
        let mut entities: Vec<_> = scene
            .entities
            .iter()
            .chain(ghosts)
            .map(|e| (e, hud_state.motion.and_then(|(p, t)| p.sample(&e.uid, t))))
            .filter(|(e, p)| {
                if !hud_state.tactical && !scene.entity_in_visible_world(e) {
                    return false;
                }
                // Ruins were drawn on the ground layer above. Fences have no
                // ruins, so their temporary sprite must also leave at death.
                !p.as_ref().is_some_and(|p| p.opacity == 0)
            })
            .map(|(e, pose)| {
                let tracks = if let Some(c) = &assets.combat
                    && pose.as_ref().is_none_or(|p| p.can_aim)
                    && let Some(facing) = hud_state.original.and_then(|v| v.aim_direction(&e.uid))
                {
                    warzone_app_client::battle_motion::Playback::aim_tracks(c, e, facing)
                } else if let (Some(c), Some(p)) = (&assets.combat, &pose) {
                    warzone_app_client::battle_motion::Playback::tracks(c, p, e)
                } else {
                    &e.tracks
                };
                (e, pose, tracks)
            })
            .collect();
        let hidden_entity = |e: &Entity| {
            ground_ruin(e)
                || hud_state.dragged_uid == Some(e.uid.as_str())
                || hud_state.preview.is_some_and(|(p, _)| p.uid == e.uid)
        };
        let sprite_params =
            |e: &Entity, pose: Option<&warzone_app_client::battle_motion::Pose<'_>>| {
                let (x, y) = pose.map_or((e.x, e.y), |p| (p.x, p.y));
                let p = scene.projection.project(x, y);
                let clock = match pose {
                    Some(p) if p.pose != "idle" => p.time,
                    _ => warzone_app_client::animation::idle_time(&e.uid, seconds),
                };
                let opacity = hud_state
                    .landing_effects
                    .and_then(|effects| effects.get(&e.uid))
                    .map_or(255, |started| {
                        let t =
                            (started.elapsed().as_secs_f64() / LANDING_TIME.as_secs_f64()).min(1.);
                        (128. + 127. * warzone_app_client::interface_story::ease(t)).round() as u8
                    });
                let opacity = opacity.min(pose.map_or(255, |p| p.opacity));
                // Approximate Flash's -50 RGB transform with modulation. Reuse
                // the atlas, preserving alpha, hit effects and health overlays.
                let light = if hud_state.tactical && pose.is_some_and(|p| p.target_dimmed) {
                    190
                } else {
                    255
                };
                (p, clock, light, opacity)
            };

        let rings = warzone_app_client::battle_selection::active_rings(assets);
        let new_markers = warzone_app_client::browser::new_battle_markers();
        let mut sand_drawn = false;
        if let Some(v) = hud_state.original.filter(|v| v.retained_battle_selection) {
            self.source_interface_layer(canvas, v, true)?;
            if let Some(textures) = rings.filter(|_| new_markers) {
                // The turrets' sand is a ground decal. Keep the pulsing and
                // shrinking cursors between it and the moving turret body.
                if hud_state.tactical
                    && (!v.battle_rings.is_empty() || v.shrinking_target.is_some())
                {
                    sand_drawn = true;
                    for (e, pose, tracks) in &entities {
                        if let Some((sand, _)) = turret_layers(e, tracks)
                            && !hidden_entity(e)
                        {
                            let (p, clock, light, opacity) = sprite_params(e, pose.as_ref());
                            let tint = Color::RGBA(light, light, light, opacity);
                            for part in sand.frame(clock) {
                                draws += self.modulated_sprite(
                                    canvas,
                                    camera,
                                    &sand.texture,
                                    part.src,
                                    part.rect,
                                    p,
                                    tint,
                                )? as usize;
                            }
                        }
                    }
                }
                for &ring in &v.battle_rings {
                    self.selection_ring(canvas, textures, ring, camera.zoom, seconds)?;
                }
                if let (Some((ring, remaining)), Some(target)) =
                    (v.shrinking_target, &textures.target)
                {
                    self.target_cursor(
                        canvas,
                        target,
                        ring,
                        camera.zoom * ring.padding() * remaining,
                    )?;
                }
            } else if let Some([a, b, c, d]) = v.battle_footprint {
                source_dashes(
                    canvas,
                    &[a, b, c, d, a],
                    camera.zoom,
                    [8., 5., 4.],
                    Color::WHITE,
                )?;
            }
            if let Some((quad, valid)) = v.deployment_preview {
                self.placement_tile(canvas, rings, quad, valid, 178)?;
            }
            draw_route(canvas, &v.battle_route, camera.zoom, rings.is_some())?;
        }
        if let Some(v) = hud_state.world_markers {
            if let (Some(textures), Some((type_id, points))) = (rings, v.base_selection) {
                let ring = Ring::base(
                    points,
                    scene.projection.half_width * camera.zoom,
                    v.visiting_base,
                    type_id,
                );
                self.selection_ring(canvas, textures, ring, camera.zoom, seconds)?;
            } else if let Some((_, mut points)) = v.base_selection {
                // SceneMain.showSelectionBackground: linear width+20 tween,
                // .3s reverse loop; SPQuadEx expands all four vertices.
                let phase = seconds.rem_euclid(0.6) / 0.3;
                let phase = if phase <= 1. { phase } else { 2. - phase };
                let left = points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
                let right = points
                    .iter()
                    .map(|p| p[0])
                    .fold(f64::NEG_INFINITY, f64::max);
                let center = (left + right) / 2.;
                let ratio = 1. + 20. * camera.zoom * phase / (right - left).max(1.);
                let cy = points.iter().map(|p| p[1]).sum::<f64>() / 4.;
                // SPQuadEx.setWidth also adjusts its top/bottom vertices.
                for p in &mut points {
                    p[0] = center + (p[0] - center) * ratio;
                    p[1] = cy + (p[1] - cy) * ratio;
                }
                source_quad(canvas, points, Color::RGBA(255, 255, 255, 128))?;
            }
        }
        entities.sort_by(|(a, pa, _), (b, pb, _)| {
            if !hud_state.tactical {
                return warzone_app_client::world::depth_compare(a, b, &scene.projection);
            }
            let (ax, ay) = pa.as_ref().map_or((a.x, a.y), |p| (p.x, p.y));
            let (bx, by) = pb.as_ref().map_or((b.x, b.y), |p| (p.x, p.y));
            let ka = warzone_app_client::world::depth_key_at(a, &scene.projection, ax, ay);
            let kb = warzone_app_client::world::depth_key_at(b, &scene.projection, bx, by);
            ka[0]
                .total_cmp(&kb[0])
                .then_with(|| ka[1].total_cmp(&kb[1]))
                .then_with(|| ka[2].total_cmp(&kb[2]))
                .then_with(|| {
                    pb.as_ref()
                        .is_some_and(|p| p.finished_death)
                        .cmp(&pa.as_ref().is_some_and(|p| p.finished_death))
                })
        });
        let wrecked_vehicle = |id| {
            assets
                .combat
                .as_ref()
                .and_then(|combat| combat.defs.get(&id))
                .is_some_and(|unit| unit.heavy)
        };
        let mut layers = Vec::new();
        let focus = selected.and_then(|i| scene.entities.get(i));
        for (e, pose, tracks) in &entities {
            if hidden_entity(e) {
                continue;
            }
            if hud_state.tactical
                && warzone_app_client::battle::passable_decoration(&e.kind, e.type_id)
                && entities.iter().any(|(squad, pose, _)| {
                    if squad.kind != "unit"
                        || squad.archived["fallen"] == true
                        || hud_state.dragged_uid == Some(squad.uid.as_str())
                    {
                        return false;
                    }
                    // Restore the old tile on departure and hide only the
                    // destination on arrival. Running over a tile never blinks.
                    let (x, y) = match pose {
                        Some(p) if p.pose == "run" || p.pose == "death" || p.hp <= 0. => {
                            return false;
                        }
                        Some(p) => (p.x, p.y),
                        None => (squad.x, squad.y),
                    };
                    e.x == x && e.y == y
                })
            {
                continue;
            }
            let (p, clock, light, opacity) = sprite_params(e, pose.as_ref());
            let focused = hud_state.inspected == Some(e.uid.as_str())
                || focus.is_some_and(|s| s.uid == e.uid)
                || (hud_state.tactical
                    && hud_state
                        .original
                        .is_some_and(|v| v.piercing_focus.contains(&e.uid)));
            let selected_base = !hud_state.tactical && focused && !hud_state.editing;
            let barrier = barrier_outline(e.type_id);
            let brighten = selected_base
                && e.kind == "buildings"
                && barrier.is_none()
                && hud_state
                    .world_markers
                    .is_some_and(|v| !v.visiting_base && v.base_selection.is_some());
            let unit = e.kind == "unit";
            // During a hit the scene may already contain the ruin, while the
            // playback still displays the intact building from before the hit.
            let silhouette = silhouette_color(
                pose.as_ref().map_or(*e, |p| p.original),
                hud_state.tactical,
                hud_state.pvp,
            )
            .filter(|_| {
                pose.as_ref()
                    .is_none_or(|p| !p.finished_death && p.pose != "death")
            });
            let color = if silhouette.is_some() {
                silhouette
            } else if selected_base && barrier.is_some() {
                barrier
            } else if selected_base && e.kind == "obstacles" {
                Some(Color::WHITE)
            } else if selected_base && e.kind == "buildings" && e.archived["state"] != 3 {
                Some(Color::RGB(0, 153, 255))
            } else {
                None
            };
            let mut layer = ((hud_state.tactical || color.is_some())
                && !pose.as_ref().is_some_and(|p| p.finished_death))
            .then(|| {
                let mut layer = outlines::Layer::new(
                    &e.uid,
                    p,
                    unit,
                    color,
                    focused && !pose.as_ref().is_some_and(|p| p.pose == "attack"),
                );
                layer.turret = !unit && silhouette.is_some();
                if unit
                    && hud_state.tactical
                    && color.is_some()
                    && (hud_state.original.is_some_and(|view| {
                        view.conversion_preview.as_deref() == Some(e.uid.as_str())
                    }) || pose.as_ref().is_some_and(|p| p.converts))
                {
                    layer.show_conversion(seconds);
                }
                layer
            });
            let sale_red = hud_state.tactical
                && e.kind == "unit"
                && e.archived["enemy"] == true
                && assets.combat.as_ref().is_some_and(|c| {
                    c.needs_enemy_tint(
                        e.type_id,
                        e.archived["visual_model"].as_str(),
                        pose.as_ref().map_or(
                            warzone_app_client::entity_state::direction_name(e.direction as i32),
                            |p| p.facing.as_str(),
                        ),
                        pose.as_ref().map_or("idle", |p| p.pose),
                    )
                })
                || !hud_state.tactical
                    && hud_state
                        .original
                        .as_ref()
                        .and_then(|v| v.sale_tint_uid.as_deref())
                        == Some(e.uid.as_str());
            let tint = if sale_red {
                Color::RGBA(light, 0, 0, opacity)
            } else {
                Color::RGBA(light, light, light, opacity)
            };
            // Keep the full track list through both passes. Sand is drawn
            // once, but never contributes to a turret silhouette or overlap.
            let split_ground = turret_layers(e, tracks).is_some();
            for (index, t) in tracks.iter().enumerate() {
                let sand = split_ground && index == 0;
                if sand && sand_drawn {
                    continue;
                }
                if e.archived["fallen"] == true {
                    draws += self.wreck_track(
                        canvas,
                        camera,
                        t,
                        p,
                        clock,
                        tint,
                        wrecked_vehicle(e.type_id),
                    )?;
                    continue;
                }
                let clock = if !hud_state.tactical {
                    self.working_playback.clock(scene, e, t, clock)
                } else {
                    clock
                };
                for s in t.frame(clock) {
                    // Advance all animation clocks, including while the shop scrolls.
                    // Partly visible sprites and the timers above them remain live.
                    if let Some(area) = covered
                        && visible_sprite_rect(camera, s.rect, p)
                            .is_none_or(|r| area.contains_rect(r))
                    {
                        continue;
                    }
                    let key;
                    let texture = if brighten
                        && !sale_red
                        && visible_sprite_rect(camera, s.rect, p).is_some()
                    {
                        key = format!("#source_highlight:{}", t.texture);
                        self.ensure_texture_pixels(&key, &t.texture, false, None)?;
                        &key
                    } else {
                        &t.texture
                    };
                    if self.modulated_sprite(canvas, camera, texture, s.src, s.rect, p, tint)? {
                        draws += 1;
                        if let Some(layer) = &mut layer
                            && !sand
                        {
                            layer.add(&t.texture, s.src, s.rect);
                        }
                    }
                }
            }
            if let Some(layer) = layer.filter(|l| l.visible()) {
                layers.push(layer);
            }
            if let (Some(c), Some(pose)) = (&assets.combat, pose)
                && e.kind != "unit"
                // The cannon's complete attack clip replaces the idle art in Playback::tracks.
                && e.type_id != 1022
                && pose.pose == "attack"
                && let Some(tracks) = c
                    .animations
                    .get(&format!("building/{}/{}/attack", e.type_id, pose.facing))
            {
                for track in tracks {
                    for sprite in track.frame(pose.time).filter_map(|sprite| {
                        warzone_app_client::battle_motion::building_attack_sprite(
                            e.type_id,
                            &pose.facing,
                            sprite,
                        )
                    }) {
                        draws += self.sprite(
                            canvas,
                            camera,
                            &track.texture,
                            sprite.src,
                            sprite.rect,
                            p,
                        )? as usize;
                    }
                }
            }
            if let (Some(c), Some((motion, elapsed))) = (&assets.combat, hud_state.motion) {
                for hit in motion
                    .display_hits(true)
                    .iter()
                    .filter(|h| h.target == e.uid && h.start <= elapsed && elapsed < h.end)
                {
                    if let Some(clip) = c.hit_clips.get(&hit.clip) {
                        // Unit.animationCreate uses pivotY=-36; buildings attach
                        // the clip directly to pSprite without that unit offset.
                        let origin = [p[0], p[1] + if e.kind == "unit" { 36. } else { 0. }];
                        for track in clip.display_tracks(true) {
                            for sprite in track.frame(elapsed - hit.start) {
                                draws += self.sprite(
                                    canvas,
                                    camera,
                                    &track.texture,
                                    sprite.src,
                                    sprite.rect,
                                    origin,
                                )? as usize;
                            }
                        }
                    }
                }
            }
        }
        if !layers.is_empty() {
            draws += self
                .outlines
                .draw(&layers, canvas, self.creator, camera, frame, seconds)?;
        }
        if winter {
            draws += self
                .winter
                .snowfall(canvas, self.creator, camera, seconds)?;
        }
        // Flash used LAYER_WORLD_LOW and roofs obscured parts of the range.
        // Keep both perimeters above the world, below health labels and HUD.
        for v in hud_state
            .original
            .filter(|v| v.retained_battle_selection)
            .into_iter()
            .chain(hud_state.world_markers)
        {
            self.fire_perimeter(
                canvas,
                rings,
                v,
                &scene.projection,
                camera.zoom,
                new_markers,
            )?;
        }
        if let Some((e, valid)) = hud_state.preview {
            let [x, y, w, h] = e.footprint();
            let cells = hud_state
                .world_markers
                .map_or(&[][..], |v| v.blocked_placement.as_slice());
            let tile = |x: f64, y: f64, w: f64, h: f64| {
                [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
                    .map(|p| camera.screen(scene.projection.project(p[0], p[1])))
            };
            let unit = matches!(e.kind.as_str(), "unit" | "units");
            let footprint = tile(x, y, w, h);
            if !unit {
                // In CollisionBoxView the static and animated invalid tiles share
                // the same red fill. Draw adjacent faces without internal strokes.
                if !valid {
                    let red = blocked_cell_red(seconds);
                    if cells.is_empty() || cells.len() as f64 == w * h {
                        source_quad(canvas, footprint, Color::RGBA(red, 0, 0, 89))?;
                    } else {
                        for a in x as i32..(x + w) as i32 {
                            for b in y as i32..(y + h) as i32 {
                                let intensity = if cells.contains(&[a, b]) { red } else { 255 };
                                source_quad(
                                    canvas,
                                    tile(a.into(), b.into(), 1., 1.),
                                    Color::RGBA(intensity, 0, 0, 89),
                                )?;
                            }
                        }
                    }
                }
                let outline = if valid {
                    Color::RGBA(0, 255, 0, 180)
                } else {
                    Color::RGBA(255, 0, 0, 128)
                };
                for i in 0..4 {
                    source_segment(
                        canvas,
                        footprint[i],
                        footprint[(i + 1) % 4],
                        2. * camera.zoom,
                        outline,
                    )?;
                }
            }
            let tint = placement_tint(unit, valid);
            let p = scene.projection.project(e.x, e.y);
            let clock = warzone_app_client::animation::idle_time(&e.uid, seconds);
            for t in &e.tracks {
                if e.archived["fallen"] == true {
                    draws += self.wreck_track(
                        canvas,
                        camera,
                        t,
                        p,
                        clock,
                        tint,
                        wrecked_vehicle(e.type_id),
                    )?;
                    continue;
                }
                for s in t.frame(clock) {
                    draws += self
                        .modulated_sprite(canvas, camera, &t.texture, s.src, s.rect, p, tint)?
                        as usize;
                }
            }
        }
        if hud_state.tactical {
            for (e, pose, _) in &entities {
                if e.kind != "unit" && e.type_id != 1500 {
                    continue;
                }
                if hud_state.original.is_some_and(|v| v.retained_unit_health) {
                    continue;
                }
                if hud_state.original.is_some() {
                    // SceneBattle.showUnitHealth on a hit, hideUnitHealth in
                    // onUnitFireFinished unless the victim remains selected.
                    // Idle full-health enemies do not expose debug bars.
                    let selected_unit = selected
                        .and_then(|i| scene.entities.get(i))
                        .is_some_and(|s| s.uid == e.uid);
                    let during_damage = pose
                        .as_ref()
                        .is_some_and(|p| p.hp != e.archived["hp"].as_f64().unwrap_or(0.));
                    if !selected_unit && !during_damage {
                        continue;
                    }
                }
                let hp = pose
                    .as_ref()
                    .map_or_else(|| e.archived["hp"].as_f64().unwrap_or(0.), |p| p.hp);
                let max = e.archived["hp_max"].as_f64().unwrap_or(1.);
                if hp <= 0. {
                    continue;
                }
                let (x, y) = pose.as_ref().map_or((e.x, e.y), |p| (p.x, p.y));
                let p = camera.screen(scene.projection.project(x, y));
                let x = p[0] as i32 - 20;
                let y = (p[1] - 35. * camera.zoom) as i32;
                canvas.set_draw_color(Color::RGB(15, 20, 15));
                canvas.fill_rect(Rect::new(x - 1, y - 1, 42, 7))?;
                canvas.set_draw_color(if e.archived["enemy"] == true {
                    Color::RGB(210, 70, 45)
                } else {
                    Color::RGB(115, 205, 40)
                });
                canvas.fill_rect(Rect::new(
                    x,
                    y,
                    (40. * (hp / max).clamp(0., 1.)).max(1.) as u32,
                    5,
                ))?;
            }
        }
        // Rising damage numbers cross the HP bars, beneath the resource HUD,
        // battle controls, replay transport and dialogs.
        if !background_capture && let Some(markers) = hud_state.world_markers {
            self.source_interface(canvas, markers)?;
        }
        if let Some((numbers, now)) = hud_state.health_numbers {
            draws += self.health_changes(canvas, assets, camera, numbers, now)?;
        }
        if background_capture {
            return Ok(draws);
        }
        canvas.set_blend_mode(sdl2::render::BlendMode::Blend);
        #[cfg(ok_hud_preview)]
        let hud_state = {
            let mut hud = hud_state;
            if let Some(v) = hud.values.as_mut() {
                self.counters.update(v, seconds);
            } else {
                self.counters = Default::default();
            }
            hud
        };
        if let Some(values) = hud_state.values.as_ref().filter(|_| scene.hud.is_some()) {
            // A tactical frame has only world data. The asset scene owns
            // the shared interface symbols, including rank insignia.
            self.original_hud(canvas, assets, camera, values)?;
        } else if hud_state.values.is_some() {
            canvas.set_draw_color(Color::RGBA(25, 32, 20, 230));
            canvas.fill_rect(Rect::new(0, 0, camera.width, 40))?;
            let r = hud_state.resources;
            self.fit_label(
                canvas,
                &format!(
                    "Ур. {}   Энергия {}   Монеты {}   Кэш {}   Нефть {}   Сталь {}",
                    r.get("level").unwrap_or(&0),
                    hud_state.energy,
                    r.get("playMoney").unwrap_or(&0),
                    r.get("realMoney").unwrap_or(&0),
                    r.get("fuel").unwrap_or(&0),
                    r.get("iron").unwrap_or(&0)
                ),
                Rect::new(16, 7, camera.width.saturating_sub(32), 28),
            )?;
        }
        if let Some(original) = hud_state.original {
            self.cached_source_interface(canvas, original)?;
        } else {
            let labels = hud_state.navigation.unwrap_or_else(|| {
                ["Строить · C", "Ресурсы · B", "Инвентарь · I", "Задания · Q"].map(String::from)
            });
            for (rect, label) in warzone_app_client::hud::navigation(scene, camera)
                .iter()
                .zip(labels)
                .filter(|(_, label)| !label.is_empty())
            {
                let [x, y, w, h] = *rect;
                canvas.set_draw_color(Color::RGBA(25, 32, 20, 210));
                canvas.fill_rect(Rect::new(x + 2, y, w.saturating_sub(4) as u32, h as u32))?;
                self.fit_label(
                    canvas,
                    &label,
                    Rect::new(
                        x + 6,
                        y + 4,
                        w.saturating_sub(12) as u32,
                        h.saturating_sub(8) as u32,
                    ),
                )?;
            }
            let panel = if let Some(e) = hud_state
                .preview
                .map(|(e, _)| e)
                .or_else(|| selected.map(|i| &scene.entities[i]))
            {
                format!(
                    "{}   ·   ({}, {})",
                    scene.item_name(e.type_id, e.name.trim()),
                    e.x,
                    e.y
                )
            } else {
                if hud_state.tactical {
                    "ЛКМ: выбрать отряд · Перетаскивание: камера · Колесо: масштаб"
                } else {
                    "ЛКМ: выбрать · Перетаскивание: камера · Колесо: масштаб · Home: база"
                }
                .into()
            };
            canvas.set_draw_color(Color::RGBA(25, 32, 20, 230));
            canvas.fill_rect(Rect::new(0, camera.height as i32 - 138, camera.width, 138))?;
            self.label(canvas, &panel, 16, camera.height as i32 - 132)?;
            self.fit_label(
                canvas,
                hud_state.detail,
                Rect::new(
                    16,
                    camera.height as i32 - 104,
                    camera.width.saturating_sub(32),
                    28,
                ),
            )?;
            self.label(canvas, hud_state.message, 16, camera.height as i32 - 76)?;
            if !hud_state.action.is_empty() {
                self.button(
                    canvas,
                    scene,
                    Rect::new(16, camera.height as i32 - 44, 170, 36),
                    &format!("{} · Enter", hud_state.action),
                    true,
                )?;
                self.button(
                    canvas,
                    scene,
                    Rect::new(200, camera.height as i32 - 44, 230, 36),
                    if hud_state.editing {
                        "Отменить · Esc"
                    } else if hud_state.tactical {
                        "Отряды · Tab"
                    } else {
                        "Другой рецепт · Tab"
                    },
                    true,
                )?;
            }
            if selected.is_some() && !hud_state.editing && !hud_state.tactical {
                let x = camera.width as i32 - 320;
                let y = camera.height as i32 - 132;
                canvas.set_draw_color(Color::RGB(60, 70, 42));
                canvas.fill_rect(Rect::new(x, y, 150, 26))?;
                canvas.fill_rect(Rect::new(x + 156, y, 150, 26))?;
                self.label(canvas, "Перенести · M", x + 5, y + 2)?;
                self.label(canvas, "Повернуть · R", x + 161, y + 2)?;
                self.label(canvas, "Продать · Delete", x + 5, y + 30)?;
            }
        }
        if let Some(q) = hud_state.quests {
            canvas.set_draw_color(Color::RGBA(0, 0, 0, 175));
            canvas.fill_rect(Rect::new(
                0,
                40,
                camera.width,
                camera.height.saturating_sub(40),
            ))?;
            let layout = modal_layout(camera);
            let width = layout.panel.width();
            let height = layout.panel.height();
            let x = layout.panel.x();
            let y = layout.panel.y();
            if let Some(p) = &scene.presentation {
                self.skin(canvas, &p.panel, layout.panel, 10)?;
                self.ink = 0x483919;
            } else {
                canvas.set_draw_color(Color::RGB(35, 45, 28));
                canvas.fill_rect(layout.panel)?;
            }
            let heading = if q.total > 1 {
                format!("{} · {}/{}", q.section, q.index, q.total)
            } else {
                q.section.clone()
            };
            if self.styled {
                self.fit_text(
                    canvas,
                    &heading,
                    Rect::new(x + 16, y + 5, width.saturating_sub(80), 38),
                    28.,
                    TITLE,
                    0xffd400,
                )?;
            } else {
                self.label(canvas, &heading, x + 20, y + 14)?;
            }
            self.label(canvas, &q.title, x + 20, y + 47)?;
            let mut row_y = y + 88;
            for row in q.rows {
                row_y =
                    self.wrapped_label(canvas, &row, x + 20, row_y, width.saturating_sub(40))? + 14;
            }
            self.wrapped_label(
                canvas,
                &q.awards,
                x + 20,
                y + height as i32 - 112,
                width.saturating_sub(40),
            )?;
            if let Some(p) = &scene.presentation {
                self.ensure_texture(&p.close)?;
                canvas.copy(&self.textures[&p.close], None, Some(layout.close))?;
            } else {
                canvas.set_draw_color(Color::RGB(65, 83, 43));
                canvas.fill_rect(layout.close)?;
                self.label(canvas, "×", layout.close.x() + 10, layout.close.y() + 2)?;
            }
            if !q.primary_label.is_empty() {
                self.button(canvas, scene, layout.claim, &q.primary_label, q.ready)?;
            }
            if q.total > 1 {
                self.button(canvas, scene, layout.previous, "Назад", true)?;
                self.button(canvas, scene, layout.next, "Далее", true)?;
            }
            self.ink = 0xf5f0d5;
        }
        Ok(draws)
    }
    fn source_button_layout(
        &mut self,
        view: &warzone_app_client::interface::View,
    ) -> Result<BTreeMap<usize, [f64; 4]>, String> {
        let mut frames = BTreeMap::new();
        if view.draw_direct
            && view.modal
            && view
                .draws
                .iter()
                .rev()
                .any(|d| d.node.id == "purchase_amount")
        {
            let mut icon = None;
            if let Some(i) = view
                .draws
                .iter()
                .rposition(|d| d.node.id == "purchase_icon")
            {
                let key = &view.draws[i].node.texture;
                self.ensure_texture(key)?;
                icon = self
                    .portrait_bounds
                    .get(key)
                    .copied()
                    .flatten()
                    .map(|b| (i, b));
            }
            warzone_app_client::interface_shop::receipt_frames(view, &mut frames, icon, |n| {
                &self.fonts[source_face(n)]
            });
        }
        // MTLabel.changeFontSize performs calcSize before setCenter. The
        // Russian challenge caption is a single complete line; an arbitrary
        // template width wraps "другом" below its eighteen-point frame.
        for (i, d) in view
            .draws
            .iter()
            .enumerate()
            .filter(|(_, d)| d.node.id == "gcBtn_txt")
        {
            let n = &d.node;
            let width = source_advance(
                &self.fonts[source_face(n)],
                &n.text,
                n.font_size as f32,
                n.letter_spacing,
            ) + 4.;
            let mut r = n.rect;
            r[0] += (r[2] - width) * 0.5;
            r[2] = width;
            frames.insert(i, r);
        }
        for (index, labels) in view.draws.windows(2).enumerate().filter(|(_, labels)| {
            labels[0].node.id == "friend_rank" && labels[1].node.id == "friend_rank_grade"
        }) {
            let rank = &labels[0].node;
            let mut grade = labels[1].node.rect;
            let extra_lines = self
                .source_lines(rank, rank.rect[2])
                .len()
                .saturating_sub(1);
            grade[1] += extra_lines as f64 * rank.line_height;
            frames.insert(index + 1, grade);
        }
        for (left_id, icon_id, right_id) in [
            ("refill_text", "cacheicon_img", "refill_value"),
            ("speed_caption", "speed_money", "speed_price"),
            (
                "item_purchase_caption",
                "item_purchase_money",
                "item_purchase_price",
            ),
            ("buy_for_txt", "money_image", "money_txt"),
            ("buy_for2_txt", "iconPlayMoney", "pricemoney_txt"),
            ("ok_txt", "money_img", "buyprice_txt"),
            ("unlockbuy_txt", "unlockicon_img", "unlockprice_txt"),
            (
                "researchlabel_txt",
                "researchclock_Image",
                "researchtime_txt",
            ),
            ("item_buy_txt", "cache_img2", "item_price_txt"),
            ("accesslabel1_txt", "cache_img", "unlock1_txt"),
            ("buybtn_txt", "realMoney_icon", "buyprice_txt"),
            ("button_txt", "unlock_cache_img", "btn_real_money_txt"),
            ("unlockname_txt", "money_img", "unlockprice_txt"),
            ("upgradelabel_txt", "clock_image", "upgradetime_txt"),
            ("item_buy_txt", "item_cache2_img", "item_price_txt"),
        ] {
            for (li, left) in view
                .draws
                .iter()
                .enumerate()
                .filter(|(_, d)| d.node.id == left_id)
            {
                let left_path = source_control_path(&left.node);
                let prefix = &left_path[..left_path.len().saturating_sub(1)];
                let same = |n: &warzone_app_client::interface::Node| {
                    let path = source_control_path(n);
                    path.len() == prefix.len() + 1 && path.starts_with(prefix)
                };
                let Some((ri, right)) = view
                    .draws
                    .iter()
                    .enumerate()
                    .find(|(_, d)| d.node.id == right_id && same(&d.node))
                else {
                    continue;
                };
                let Some((ii, icon)) = view
                    .draws
                    .iter()
                    .enumerate()
                    .find(|(_, d)| d.node.id == icon_id && same(&d.node))
                else {
                    continue;
                };
                let Some(bg) = view.draws.iter().find(|d| {
                    let ancestry = source_control_path(&d.node);
                    let path = ancestry.into_iter().filter(|p| {
                        !matches!(*p, "source_button_background" | "source_button_pressed")
                    });
                    d.node.kind == "image"
                        && if left_id == "ok_txt" {
                            path.eq(["ok_btn"])
                        } else if left_id == "buybtn_txt" {
                            path.eq(["speedup_btn"])
                        } else {
                            path.eq(prefix.iter().copied())
                        }
                }) else {
                    continue;
                };
                // PKUtils measures CTLine advance, excluding the offscreen
                // raster's shadow/glow padding. Padding is never layout width.
                let width = |n: &warzone_app_client::interface::Node| -> Result<f64, String> {
                    Ok(source_advance(
                        &self.fonts[source_face(n)],
                        &n.text,
                        n.font_size as f32,
                        n.letter_spacing,
                    ))
                };
                let lw = width(&left.node)?;
                let rw = width(&right.node)?;
                let iw = icon.node.rect[2];
                if matches!(
                    left_id,
                    "refill_text" | "speed_caption" | "item_purchase_caption"
                ) {
                    let [x, _, ix, iw, rx, _] = energy_group_frames(bg.node.rect, lw, iw, rw);
                    let mut l = left.node.rect;
                    l[0] = x;
                    l[2] = lw + 0.5;
                    frames.insert(li, l);
                    let mut i = icon.node.rect;
                    i[0] = ix;
                    let ratio = iw / i[2];
                    i[1] += (i[3] - i[3] * ratio) * 0.5;
                    i[2] = iw;
                    i[3] *= ratio;
                    frames.insert(ii, i);
                    let mut r = right.node.rect;
                    r[0] = rx;
                    r[2] = rw + 0.5;
                    frames.insert(ri, r);
                    continue;
                }
                if left_id == "buybtn_txt" {
                    // The Flash button uses left-aligned text with no internal
                    // label padding. Reserve a small gap before the banknote.
                    let gap = if bg.node.id == "speed_buy" {
                        (bg.node.rect[2] - lw - iw - rw).clamp(0., bg.node.rect[3] * 0.07)
                    } else {
                        0.
                    };
                    let [lx, lw, ix, _, rx, rw] =
                        speedup_group_frames(bg.node.rect, lw, iw + gap, rw);
                    let mut l = left.node.rect;
                    l[0] = lx;
                    // PKUtils.setPos moves the UILabel without shrinking its
                    // authored frame. Its centred ink retains that padding.
                    l[2] = l[2].max(lw + 0.5);
                    frames.insert(li, l);
                    let mut r = right.node.rect;
                    r[0] = rx;
                    r[2] = r[2].max(rw + 0.5);
                    frames.insert(ri, r);
                    let mut i = icon.node.rect;
                    i[0] = ix + gap;
                    frames.insert(ii, i);
                    continue;
                }
                let mut lx = (bg.node.rect[0] + (bg.node.rect[2] - lw - iw - rw) * 0.5).trunc();
                let ix = lx + lw;
                let mut rx = ix + iw;
                // UIButton2's default outer margin is2 source points. Its
                // overflow branch pins text to the inset rectangle edges.
                let scale = bg.node.rect[3]
                    / match left_id {
                        "item_buy_txt" => 28.,
                        "accesslabel1_txt" => 30.,
                        _ => 40.,
                    };
                if lw + iw + rw > bg.node.rect[2] - 14. * scale {
                    lx = bg.node.rect[0] + 7. * scale;
                    rx = bg.node.rect[0] + bg.node.rect[2] - 7. * scale - rw;
                }
                let mut l = left.node.rect;
                l[0] = lx;
                l[2] = if left_id == "button_txt" {
                    l[2].max(lw + 0.5)
                } else {
                    lw + 0.5
                };
                frames.insert(li, l);
                let mut r = right.node.rect;
                r[0] = rx;
                r[2] = if left_id == "button_txt" {
                    r[2].max(rw + 0.5)
                } else {
                    rw + 0.5
                };
                frames.insert(ri, r);
                let mut image = icon.node.rect;
                image[0] = ix;
                frames.insert(ii, image);
            }
        }
        Ok(frames)
    }
    pub fn source_button_report(
        &mut self,
        view: Option<&warzone_app_client::interface::View>,
    ) -> Result<serde_json::Value, String> {
        let Some(view) = view else {
            return Ok(serde_json::Value::Null);
        };
        let frames = self.source_button_layout(view)?;
        Ok(
            serde_json::json!({"drawn":self.source_button_trace,"layout":view.draws.iter().enumerate().filter(|(_,d)|["button_txt","btn_real_money_txt","play_money_txt"].contains(&d.node.id.as_str())).map(|(i,d)|serde_json::json!({"id":d.node.id,"text":d.node.text,"parents":d.node.parents,"source_rect":d.node.rect,"render_rect":frames.get(&i).copied().unwrap_or(d.node.rect),"clip":d.clip})).collect::<Vec<_>>()}),
        )
    }
    fn source_lines(&self, n: &warzone_app_client::interface::Node, w: f64) -> Vec<String> {
        let face = source_face(n);
        if n.parents.iter().any(|p| p == "source_falling_count")
            || matches!(
                n.id.as_str(),
                "buybtn_txt" | "gcBtn_txt" | "research_unit_title"
            )
        {
            return vec![n.text.clone()];
        }
        let key = format!(
            "{face}:{}:{}:{}:{}",
            n.font_size.to_bits(),
            w.to_bits(),
            n.letter_spacing.to_bits(),
            n.text
        );
        if let Some(lines) = self.line_layouts.borrow().get(&key) {
            return lines.clone();
        }
        // Advance and wrapping must share the same arithmetic. Previously a
        // float32/float64 disagreement wrapped the final price digit by <1px.
        let lines = wrap_source_text(&n.text, true, w + 0.25, |text| {
            source_advance(
                &self.fonts[face],
                text,
                n.font_size as f32,
                n.letter_spacing,
            )
        });
        let mut cache = self.line_layouts.borrow_mut();
        if cache.len() >= 1024 {
            cache.clear();
        }
        cache.insert(key, lines.clone());
        lines
    }
    fn source_story_frames(
        &self,
        view: &warzone_app_client::interface::View,
        frames: &mut BTreeMap<usize, [f64; 4]>,
    ) {
        // Unit.createTooltipMini uses the actual caption font's textHeight.
        // Candara metrics can spuriously wrap this Franklin caption and push
        // it much too far above the health bar.
        for (i, d) in view.draws.iter().enumerate().filter(|(_, d)| {
            d.node.id == "caption_txt" && d.node.parents.iter().any(|p| p == "source_unit_health")
        }) {
            let n = &d.node;
            let scale = n
                .parents
                .iter()
                .find_map(|p| p.strip_prefix("source_label_scale_")?.parse::<f64>().ok())
                .unwrap_or(1.);
            let height =
                self.source_lines(n, n.rect[2]).len().max(1) as f64 * n.line_height + 6. * scale;
            let mut rect = n.rect;
            rect[1] -= height - rect[3];
            rect[3] = height;
            frames.insert(i, rect);
        }
        let Some(hint) = view.draws.iter().find(|d| {
            d.node.id == "hint_txt" && d.node.parents.iter().any(|p| p == "source_story_balloon")
        }) else {
            return;
        };
        let n = &hint.node;
        let scale = n.font_size / 14.;
        let count = self.source_lines(n, n.rect[2]).len().max(1) as f64;
        let text_h = count * n.line_height;
        let tap_h = view
            .draws
            .iter()
            .find(|d| {
                d.node.id == "tap_txt" && d.node.parents.iter().any(|p| p == "source_story_balloon")
            })
            .map_or(0., |d| {
                d.node.line_height.max(d.node.font_size * 1.2) + 4. * scale
            });
        let height = view
            .draws
            .iter()
            .find(|d| d.node.kind == "shade")
            .map_or_else(
                || {
                    n.parents
                        .iter()
                        .find_map(|p| p.strip_prefix("story_height_")?.parse::<f64>().ok())
                        .unwrap_or(640.)
                },
                |d| d.node.rect[3],
            );
        let head = n
            .parents
            .iter()
            .find_map(|p| p.strip_prefix("story_head_")?.parse::<f64>().ok())
            .unwrap_or(0.);
        let base = n.rect[1] - 13.5 * scale;
        let top = base + height - (270. - head) * scale;
        let total = if tap_h == 0. {
            26. * scale + text_h
        } else {
            13.5 * scale + text_h + tap_h + 21. * scale
        };
        for (i, d) in view
            .draws
            .iter()
            .enumerate()
            .filter(|(_, d)| d.node.parents.iter().any(|p| p == "source_story_balloon"))
        {
            let mut r = d.node.rect;
            match d.node.id.as_str() {
                "bubble_top" => r[1] = top,
                "bubble_mdl" => {
                    r[1] = top + 10. * scale;
                    r[3] = total - 16. * scale;
                }
                "bubble_btm" => r[1] = top + total - 10. * scale,
                "hint_txt" => {
                    r[1] = top + 13.5 * scale;
                    r[3] = text_h;
                }
                "tap_txt" => {
                    r[1] = top + total - 12.5 * scale - tap_h;
                    r[3] = tap_h;
                }
                "arrowLeft" | "arrowRight" => r[1] = top + 25. * scale - r[3] / 2.,
                _ => continue,
            }
            frames.insert(i, r);
        }
    }
    pub fn loading(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        camera: &Camera,
        language: u32,
    ) -> Result<bool, String> {
        let Some(c) = &scene.interface else {
            return Ok(false);
        };
        let scale = warzone_app_client::hud::scale(camera);
        let key = if camera.width as f64 / scale > 480. {
            "progressScreen_long"
        } else {
            "progressScreen"
        };
        let Some(root) = c.symbols.get(key) else {
            return Ok(false);
        };
        let origin = [
            (camera.width as f64 / scale - root.size[0]) * 0.5,
            (camera.height as f64 / scale - root.size[1]) * 0.5,
        ];
        let mut v = warzone_app_client::interface::View::default();
        v.add(
            root,
            origin,
            scale,
            |n| {
                !n.parents
                    .iter()
                    .any(|p| p == if language == 1 { "logo_en" } else { "logo_ru" })
            },
            |n| match n.id.as_str() {
                "status_txt" => scene
                    .progression
                    .as_ref()
                    .and_then(|c| c.language.get("#loading_map"))
                    .cloned(),
                "percents_txt" => Some("0%".into()),
                _ => None,
            },
            None,
        );
        for d in &mut v.draws {
            if d.node.kind == "image"
                && d.node.parents.is_empty()
                && d.node.rect[2] >= root.size[0] * scale
            {
                // Fill the viewport with the source artwork, preserving its
                // aspect ratio; the logo/progress retain their readable size.
                let cover =
                    (camera.width as f64 / root.size[0]).max(camera.height as f64 / root.size[1]);
                d.node.rect = [
                    (camera.width as f64 - root.size[0] * cover) / 2.,
                    (camera.height as f64 - root.size[1] * cover) / 2.,
                    root.size[0] * cover,
                    root.size[1] * cover,
                ];
            }
            if d.node.id == "bar" {
                d.progress = 0.;
            }
        }
        canvas.set_draw_color(Color::BLACK);
        canvas.clear();
        self.source_interface(canvas, &v)?;
        Ok(true)
    }
    /// Decode/rasterize the common sheets while the HTML loading screen still
    /// covers the canvas. Opening them must not compile/rasterize every label
    /// in response to the click. LRU byte/count budgets continue to apply.
    #[cfg(target_os = "emscripten")]
    pub fn warm_menus(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        state: &warzone_app_client::production::State,
        camera: &Camera,
    ) -> Result<(), String> {
        use warzone_app_client::interface::{self, Screen, View};
        for screen in [Screen::Inventory, Screen::Settings] {
            if let Some(view) =
                interface::build(scene, state, camera, Some(screen), None, false, 0., false)
            {
                self.source_interface(canvas, &view)?;
            }
        }
        for panel in ["achievements", "leagues", "pvp"] {
            let mut view = View::default();
            if panel == "achievements" {
                warzone_app_client::interface_achievements::build(
                    &mut view, scene, state, camera, 0.,
                );
            } else if panel == "leagues" {
                warzone_app_client::interface_leagues::build(
                    &mut view, scene, state, camera, 0, None,
                );
            } else {
                warzone_app_client::interface_pvp::profile(&mut view, scene, state, camera, 0);
            }
            self.source_interface(canvas, &view)?;
        }
        // Page artwork and localized labels are stable during a swipe. Prepare
        // them once under the loader instead of decoding on the first gesture.
        if let Some(width) = warzone_app_client::interface_leagues::page_width(scene, camera) {
            for page in 0..5 {
                let mut view = View::default();
                warzone_app_client::interface_leagues::help(
                    &mut view,
                    scene,
                    state,
                    camera,
                    page as f64 * width,
                );
                self.source_interface(canvas, &view)?;
            }
        }
        self.warm_ui.extend(self.textures.keys().cloned());
        canvas.set_clip_rect(None);
        Ok(())
    }
    fn source_interface(
        &mut self,
        canvas: &mut Canvas<Window>,
        view: &warzone_app_client::interface::View,
    ) -> Result<(), String> {
        self.source_interface_layer(canvas, view, false)
    }
    fn cached_source_interface(
        &mut self,
        canvas: &mut Canvas<Window>,
        view: &warzone_app_client::interface::View,
    ) -> Result<(), String> {
        let size = canvas.output_size()?;
        if !self.cache_source_views
            || view.draw_direct
            || (self.tooltip_alpha < 255 && view.health_tooltip.is_some())
            || size.0 as u64 * size.1 as u64 * 4 > 32 * 1024 * 1024
            || view
                .draws
                .iter()
                .any(|d| d.node.id == "source_tutorial_arrow")
        {
            return self.source_interface(canvas, view);
        }
        // Serialize the exact rendered inputs, not revision/time alone: clips,
        // tween geometry, progress, opacity, live labels and locale all matter.
        self.source_view_key.clear();
        serde_json::to_writer(
            &mut self.source_view_key,
            &(&view.draws, &view.extra_tutorial_holes),
        )
        .map_err(|e| e.to_string())?;
        let mut cached = self.source_view.take().filter(|old| old.size == size);
        if let Some(old) = &cached
            && old.key == self.source_view_key
        {
            self.source_view_hits += 1;
            if self.trace_source_buttons {
                self.source_button_trace = old.trace.clone();
            }
            canvas.copy(&old.texture, None, None)?;
            self.source_view = cached;
            return Ok(());
        }
        if cached.is_none() {
            let Ok(mut texture) =
                self.creator
                    .create_texture_target(PixelFormatEnum::RGBA32, size.0, size.1)
            else {
                return self.source_interface(canvas, view);
            };
            // An RGBA render target holds premultiplied accumulated colors.
            // Software's straight-alpha fallback therefore keeps direct draws.
            if !source_premultiplied_blend(&mut texture) {
                return self.source_interface(canvas, view);
            }
            texture.set_scale_mode(sdl2::render::ScaleMode::Nearest);
            cached = Some(SourceViewCache {
                key: Vec::new(),
                size,
                texture,
                trace: Vec::new(),
            });
        }
        let mut cached = cached.unwrap();
        let mut rendered = Ok(());
        let previous = canvas.clip_rect();
        source_clip(canvas, None)?;
        canvas
            .with_texture_canvas(&mut cached.texture, |target| {
                target.set_draw_color(Color::RGBA(0, 0, 0, 0));
                target.clear();
                rendered = self.source_interface_layer(target, view, false);
            })
            .map_err(|e| e.to_string())?;
        source_clip(canvas, previous)?;
        rendered?;
        cached.key.clone_from(&self.source_view_key);
        cached.trace = self.source_button_trace.clone();
        self.source_view_misses += 1;
        canvas.copy(&cached.texture, None, None)?;
        self.source_view = Some(cached);
        Ok(())
    }
    fn source_interface_layer(
        &mut self,
        canvas: &mut Canvas<Window>,
        view: &warzone_app_client::interface::View,
        under: bool,
    ) -> Result<(), String> {
        self.source_button_trace.clear();
        let previous = canvas.clip_rect();
        let size = canvas.output_size()?;
        let viewport = Rect::new(0, 0, size.0, size.1);
        let button_frames = if under {
            Default::default()
        } else {
            let mut frames = self.source_button_layout(view)?;
            self.source_story_frames(view, &mut frames);
            frames
        };
        for (index, draw) in view.draws.iter().enumerate() {
            if draw.node.parents.iter().any(|p| p == "battle_underlay") != under {
                continue;
            }
            let opacity =
                if self.tooltip_alpha < 255
                    && view.health_tooltip.is_some()
                    && draw.node.parents.iter().any(|p| {
                        matches!(p.as_str(), "source_unit_health" | "source_building_health")
                    })
                {
                    ((u16::from(draw.opacity) * u16::from(self.tooltip_alpha) + 127) / 255) as u8
                } else {
                    draw.opacity
                };
            let fitted = if draw.node.kind == "text" {
                fitting_hud_label(&draw.node, &self.fonts[source_face(&draw.node)])
            } else {
                None
            };
            let n = fitted.as_ref().unwrap_or(&draw.node);
            let [x, y, w, h] = button_frames.get(&index).copied().unwrap_or(n.rect);
            let clip = draw.clip.map(|[x, y, w, h]| {
                Rect::new(
                    x.floor() as i32,
                    y.floor() as i32,
                    w.ceil().max(1.) as u32,
                    h.ceil().max(1.) as u32,
                )
            });
            if clip.is_some_and(|c| c.intersection(viewport).is_none()) {
                continue;
            }
            if matches!(n.kind.as_str(), "text" | "image")
                && clip.is_some_and(|c| {
                    c.intersection(Rect::new(
                        x.floor() as i32,
                        y.floor() as i32,
                        w.ceil().max(1.) as u32,
                        h.ceil().max(1.) as u32,
                    ))
                    .is_none()
                })
            {
                continue;
            }
            if n.kind == "deployment_tile" {
                source_clip(canvas, clip)?;
                source_quad(
                    canvas,
                    [
                        [x + w / 2., y],
                        [x + w, y + h / 2.],
                        [x + w / 2., y + h],
                        [x, y + h / 2.],
                    ],
                    Color::RGBA(
                        (n.color >> 16) as u8,
                        (n.color >> 8) as u8,
                        n.color as u8,
                        draw.opacity,
                    ),
                )?;
                continue;
            }
            if n.kind == "material_tip" {
                source_clip(canvas, clip)?;
                // One cached, antialiased panel at twice the design resolution.
                // Position and monitor density do not create new textures.
                let outline = n.id == "material_edge";
                let sw = if outline { 176u32 } else { 548u32 };
                let sh = (h * f64::from(sw) / w).round().max(32.) as u32;
                let key = format!("material_tip:{sw}:{sh}");
                if !self.text.contains_key(&key) {
                    let mut rgba = Vec::with_capacity((sw * sh * 4) as usize);
                    for row in 0..sh {
                        for col in 0..sw {
                            let dx = (col.min(sw - 1 - col) as f64 - 14.5).min(0.);
                            let dy = (row.min(sh - 1 - row) as f64 - 14.5).min(0.);
                            let inside = 15. - dx.hypot(dy);
                            let fraction = (inside - 1.5).clamp(0., 1.);
                            for (shift, edge) in [(16, 57.), (8, 46.), (0, 28.)] {
                                let color = ((n.color >> shift) & 255) as f64;
                                rgba.push(if outline {
                                    color as u8
                                } else {
                                    (edge + (color - edge) * fraction).round() as u8
                                });
                            }
                            let alpha = if outline {
                                255. * (1. - fraction)
                            } else {
                                245.
                            };
                            rgba.push(((inside + 0.5).clamp(0., 1.) * alpha).round() as u8);
                        }
                    }
                    let mut t = self
                        .creator
                        .create_texture_static(PixelFormatEnum::RGBA32, sw, sh)
                        .map_err(|e| e.to_string())?;
                    t.update(None, &rgba, sw as usize * 4)
                        .map_err(|e| e.to_string())?;
                    t.set_blend_mode(sdl2::render::BlendMode::Blend);
                    t.set_scale_mode(sdl2::render::ScaleMode::Linear);
                    self.text.insert(key.clone(), t);
                }
                canvas.copy_f(
                    &self.text[&key],
                    None,
                    Some(FRect::new(x as f32, y as f32, w as f32, h as f32)),
                )?;
                continue;
            }
            if n.kind == "tutorial_mask" {
                source_clip(canvas, clip)?;
                let (sw, sh) = canvas.output_size()?;
                let key = format!(
                    "source_tutorial_mask:{sw}:{sh}:{x:.2}:{y:.2}:{w:.2}:{h:.2}:{}:{:?}",
                    draw.opacity, view.extra_tutorial_holes
                );
                if !self.text.contains_key(&key) {
                    // A moving hole used to leave one full-window RGBA texture
                    // per position in the label cache. Keep only the current
                    // mask; source text and unrelated small glyphs stay cached.
                    self.text
                        .retain(|k, _| !k.starts_with("source_tutorial_mask:"));
                    let mut rgba = vec![0u8; sw as usize * sh as usize * 4];
                    for py in 0..sh {
                        for px in 0..sw {
                            let coverage = |[x, y, w, h]: [f64; 4]| {
                                let d = (((px as f64 + 0.5 - x - w / 2.) / (w / 2.)).powi(2)
                                    + ((py as f64 + 0.5 - y - h / 2.) / (h / 2.)).powi(2))
                                .sqrt();
                                ((d - 1.) * h / 2. + 0.5).clamp(0., 1.)
                            };
                            let alpha = view
                                .extra_tutorial_holes
                                .iter()
                                .fold(coverage([x, y, w, h]), |a, r| a.min(coverage(*r)));
                            rgba[((py * sw + px) * 4 + 3) as usize] =
                                (alpha * draw.opacity as f64).round() as u8;
                        }
                    }
                    let mut t = self
                        .creator
                        .create_texture_static(PixelFormatEnum::RGBA32, sw, sh)
                        .map_err(|e| e.to_string())?;
                    t.update(None, &rgba, sw as usize * 4)
                        .map_err(|e| e.to_string())?;
                    t.set_blend_mode(sdl2::render::BlendMode::Blend);
                    self.text.insert(key.clone(), t);
                }
                canvas.copy(&self.text[&key], None, None)?;
                continue;
            }
            if n.kind == "tutorial_ring" {
                source_clip(canvas, clip)?;
                let sw = w.ceil().max(1.) as u32;
                let sh = h.ceil().max(1.) as u32;
                let key = format!("source_tutorial_ring:{sw}:{sh}");
                if !self.text.contains_key(&key) {
                    let mut rgba = vec![0u8; sw as usize * sh as usize * 4];
                    let rx = w / 2.;
                    let ry = h / 2.;
                    for py in 0..sh {
                        for px in 0..sw {
                            let dx = px as f64 + 0.5 - rx;
                            let dy = py as f64 + 0.5 - ry;
                            let implicit = (dx / rx).powi(2) + (dy / ry).powi(2) - 1.;
                            let grad =
                                2. * ((dx / rx.powi(2)).powi(2) + (dy / ry.powi(2)).powi(2)).sqrt();
                            let distance = implicit / grad.max(1e-9);
                            let alpha = ((distance + 6.5).clamp(0., 1.)
                                * (0.5 - distance).clamp(0., 1.)
                                * 255.)
                                .round() as u8;
                            let i = ((py * sw + px) * 4) as usize;
                            rgba[i] = 255;
                            rgba[i + 3] = alpha;
                        }
                    }
                    let mut t = self
                        .creator
                        .create_texture_static(PixelFormatEnum::RGBA32, sw, sh)
                        .map_err(|e| e.to_string())?;
                    t.update(None, &rgba, sw as usize * 4)
                        .map_err(|e| e.to_string())?;
                    t.set_blend_mode(sdl2::render::BlendMode::Blend);
                    t.set_scale_mode(sdl2::render::ScaleMode::Linear);
                    self.text.insert(key.clone(), t);
                }
                canvas.copy_f(
                    &self.text[&key],
                    None,
                    Some(FRect::new(x as f32, y as f32, w as f32, h as f32)),
                )?;
                continue;
            }
            if n.kind == "health_ticks" {
                // A single batch of separators above both the real and forecast fill.
                source_clip(canvas, clip)?;
                let width = (w / 109.).round().max(1.);
                let h = h * 0.46;
                let marks: [Rect; 11] = std::array::from_fn(|i| {
                    let px = x + w * (i + 1) as f64 / 12. - width * 0.5;
                    Rect::new(
                        px.round() as i32,
                        y.round() as i32,
                        width as u32,
                        h.round().max(1.) as u32,
                    )
                });
                canvas.set_draw_color(Color::RGBA(55, 46, 32, opacity));
                canvas.fill_rects(&marks)?;
                continue;
            }
            if n.kind == "solid" {
                source_clip(canvas, clip)?;
                canvas.set_draw_color(Color::RGBA(
                    (n.color >> 16) as u8,
                    (n.color >> 8) as u8,
                    n.color as u8,
                    opacity,
                ));
                canvas.fill_rect(Rect::new(x as i32, y as i32, w as u32, h as u32))?;
                continue;
            } else if n.kind == "shade" {
                source_clip(canvas, clip)?;
                canvas.set_draw_color(Color::RGBA(0, 0, 0, opacity));
                canvas.fill_rect(Rect::new(x as i32, y as i32, w as u32, h as u32))?;
                continue;
            }
            if matches!(n.kind.as_str(), "image" | "health_mask" | "health_lime") {
                if opacity == 0 || draw.progress <= 0. {
                    continue;
                }
                // The forecast clip already specifies the visible region of
                // the full gauge. Scaling the mask again would move its ends.
                let masked = n.kind == "health_mask";
                let p = if masked { 1. } else { draw.progress };
                let rw = (w * p).max(0.);
                let (sin, cos) = n.rotation.to_radians().sin_cos();
                let hx = cos.abs() * rw / 2. + sin.abs() * h / 2. + 1.;
                let hy = sin.abs() * rw / 2. + cos.abs() * h / 2. + 1.;
                let cx = x + rw / 2.;
                let cy = y + h / 2.;
                if cx + hx < 0.
                    || cy + hy < 0.
                    || cx - hx >= size.0 as f64
                    || cy - hy >= size.1 as f64
                {
                    continue;
                }
                source_clip(canvas, clip)?;
                let key = if masked || n.kind == "health_lime" {
                    format!("#{}:{}", n.kind, n.texture)
                } else if !draw.grayscale
                    && n.parents.iter().any(|p| p == "source_deployment_hover")
                {
                    format!("#deployment_hover:{}", n.texture)
                } else if !draw.grayscale && n.parents.iter().any(|p| p == "source_button_pressed")
                {
                    let style = if n.id == "friend_visit_button" {
                        "#source_highlight_fill"
                    } else {
                        "#source_highlight"
                    };
                    format!("{style}:{}", n.texture)
                } else if draw.grayscale {
                    format!("#gray:{}", n.texture)
                } else {
                    n.texture.clone()
                };
                #[cfg(ok_hud_preview)]
                if n.texture.starts_with("ok:quest:")
                    || n.texture.starts_with("ok:place:")
                    || n.texture.starts_with("ok:grade")
                    || n.texture.starts_with("ok:gift:")
                {
                    let bytes = ok_hud::grade_image(&n.texture)
                        .or_else(|| warzone_app_client::interface_windows::quest_png(&n.texture))
                        .or_else(|| {
                            warzone_app_client::interface_battle::placement_png(&n.texture)
                        });
                    #[cfg(new_year_art)]
                    let bytes = bytes
                        .or_else(|| warzone_app_client::interface_levelup::gift_png(&n.texture));
                    let bytes = bytes.ok_or_else(|| format!("Unknown PC layer {}", n.texture))?;
                    let tex = self.hud_layer(&key, bytes)?;
                    tex.set_alpha_mod(opacity);
                    let src = n
                        .source
                        .map(|[sx, sy, sw, sh]| Rect::new(sx as i32, sy as i32, sw, sh));
                    canvas.copy_ex_f(
                        tex,
                        src,
                        Some(FRect::new(x as f32, y as f32, rw as f32, h as f32)),
                        n.rotation,
                        None,
                        n.flip_x,
                        false,
                    )?;
                    continue;
                }
                self.ensure_texture_pixels(&key, &n.texture, draw.grayscale, None)?;
                let t = &self.textures[&key];
                let q = t.query();
                let source = n.source.unwrap_or([0, 0, q.width, q.height]);
                let building = n.parents.iter().any(|id| id == "production_building");
                let preview = n.parents.iter().any(|id| id == "production_preview");
                let (source, [x, y, w, h]) = if n.id == "hospital_patient"
                    || building
                    || preview
                    || n.parents.iter().any(|id| id == "production_icon")
                {
                    let crop = self
                        .portrait_bounds
                        .get(&n.texture)
                        .copied()
                        .flatten()
                        .unwrap_or(source);
                    let (pw, ph) = (f64::from(crop[2]), f64::from(crop[3]));
                    let fit = (w / pw).min(h / ph);
                    let top = if building {
                        // A 2:1 isometric foundation extends a quarter of its
                        // visible width below its centre, regardless of roof height.
                        y + h - ph * fit + pw * fit * 0.25
                    } else if preview {
                        y + h - ph * fit
                    } else {
                        y + (h - ph * fit) * 0.5
                    };
                    (crop, [x + (w - pw * fit) / 2., top, pw * fit, ph * fit])
                } else {
                    (source, [x, y, w, h])
                };
                let t = self.textures.get_mut(&key).unwrap();
                t.set_alpha_mod(opacity);
                let alpha = if self.premultiplied.contains(&key) {
                    opacity
                } else {
                    255
                };
                if masked || n.id == "inventory_page_active" {
                    let channel =
                        |shift: u32| (((n.color >> shift) & 255) * u32::from(alpha) / 255) as u8;
                    t.set_color_mod(channel(16), channel(8), channel(0));
                } else {
                    t.set_color_mod(alpha, alpha, alpha);
                }
                if p > 0. {
                    canvas.copy_ex_f(
                        t,
                        Some(Rect::new(
                            source[0] as i32,
                            source[1] as i32,
                            (source[2] as f64 * p).round().max(1.) as u32,
                            source[3],
                        )),
                        Some(FRect::new(x as f32, y as f32, (w * p) as f32, h as f32)),
                        n.rotation,
                        None,
                        n.flip_x,
                        false,
                    )?;
                }
                t.set_alpha_mod(255);
                t.set_color_mod(255, 255, 255);
                continue;
            }
            let face = source_face(n);
            let lines = self.source_lines(n, w);
            let message_shift = n
                .parents
                .iter()
                .any(|p| p == "source_message_caption")
                .then(|| {
                    let scale = n.font_size / 14.;
                    ((h / scale - 14. - lines.len() as f64 * n.line_height / scale) * 0.5).round()
                        * scale
                });
            let text_clip = Rect::new(
                (x - 2.).floor() as i32,
                (y + message_shift.unwrap_or(0.)).floor() as i32,
                (w + 4.).ceil().max(1.) as u32,
                if message_shift.is_some() {
                    h.max(lines.len() as f64 * n.line_height)
                } else {
                    h
                }
                .ceil()
                .max(1.) as u32,
            );
            // FallingItem text is a separate world child, not a scroll-field.
            // Allow long quantities and their authored glow outside its template.
            let text_clip = if n.parents.iter().any(|p| p == "source_falling_count") {
                viewport
            } else {
                text_clip
            };
            let text_clip = if let Some(clip) = clip {
                let Some(r) = clip.intersection(text_clip) else {
                    continue;
                };
                r
            } else {
                text_clip
            };
            if text_clip.intersection(viewport).is_none() {
                continue;
            }
            // These labels are copied 1:1. Crop source and destination together
            // so pulsing dialogue captions don't flush the WebGL batch.
            let crop_label = n.id.starts_with("world:")
                || n.id == "expand_txt"
                || n.parents.iter().any(|p| p == "source_story_balloon");
            source_clip(canvas, (!crop_label).then_some(text_clip))?;
            // ShopDialog.showSelection moves one-line captions by+5 phone
            // points, and two-line troop captions by-2.
            let shop_caption =
                n.id == "caption_txt" && n.parents.iter().any(|p| p.starts_with("shop_item_"));
            // Use the rendered line count for the laboratory's title inset.
            let lab_caption = n.id == "caption_txt"
                && n.parents
                    .iter()
                    .any(|p| p.starts_with("source_lab_recipe_"));
            let shop_unit = shop_caption
                && n.parents.iter().any(|p| {
                    p.strip_prefix("shop_item_")
                        .and_then(|p| p.parse::<u32>().ok())
                        .is_some_and(|id| (2000..3000).contains(&id))
                });
            let caption_shift = if let Some(shift) = message_shift {
                // MessageBoxDialog.updateText: round((frame.height - 14 -
                // MTLabel._textHeight)/2); MTLabel accumulates its lineHeight.
                // Negative offsets are intentional. Clamping to0 clipped the
                // last line of the original first-star PvP explanation.
                shift
            } else if n.parents.iter().any(|p| p == "source_goals_hint") {
                // MissionGoalsDialog centers MTLabel._textHeight inside its
                // saved hintFrame after calcSize, without changing line height.
                ((h - lines.len() as f64 * n.line_height) * 0.5).round()
            } else if (shop_caption || lab_caption) && lines.len() == 1 {
                5. * n.font_size / 14.
            } else if shop_unit && lines.len() == 2 {
                -2. * n.font_size / 14.
            } else {
                0.
            };
            for (i, line) in lines.iter().enumerate() {
                let margin = n
                    .parents
                    .iter()
                    .find_map(|p| p.strip_prefix("source_top_margin_")?.parse::<f64>().ok())
                    .unwrap_or(0.);
                let yy = y + caption_shift + margin + i as f64 * n.line_height;
                if yy >= y + h {
                    break;
                }
                let key =
                    self.cache_styled_label(line, n.font_size as f32, face, n.color, Some(n))?;
                let t = self.text.get_mut(&key).unwrap();
                let q = t.query();
                let advance = source_advance(
                    &self.fonts[face],
                    line,
                    n.font_size as f32,
                    n.letter_spacing,
                );
                let pad = source_label_pad(n.font_size as f32, face, Some(n)) as f64;
                let xx = x + match n.align.as_str() {
                    "center" => (w - advance) * 0.5,
                    "right" => w - advance,
                    _ => 0.,
                } - pad
                    + n.parents
                        .iter()
                        .find_map(|p| p.strip_prefix("source_label_scale_")?.parse::<f64>().ok())
                        .unwrap_or(1.)
                        * match n.align.as_str() {
                            "center" => 0.5,
                            "right" => -1.,
                            _ => 1.,
                        };
                // MTLabel draws its baseline at1+UIFont.ascender. The raster
                // reserves effect padding around that glyph, not inside its frame.
                let yy = yy + 1. - pad;
                // Copy the raster 1:1 on whole output pixels. SDL's inverted
                // OpenGL render target can sample different glyph rows at a
                // half-pixel origin than the direct draw during scrolling.
                let target = Rect::new(xx.round() as i32, yy.round() as i32, q.width, q.height);
                if self.trace_source_buttons && n.id == "button_txt" {
                    self.source_button_trace.push(serde_json::json!({"parents":n.parents,"text":line,"target":[target.x(),target.y(),target.width() as i32,target.height() as i32],"clip":[text_clip.x(),text_clip.y(),text_clip.width(),text_clip.height()],"raster":[q.width,q.height],"color":n.color}));
                }
                let (source, target) = if crop_label {
                    let Some(visible) = text_clip.intersection(target) else {
                        continue;
                    };
                    let source = Rect::new(
                        visible.x() - target.x(),
                        visible.y() - target.y(),
                        visible.width(),
                        visible.height(),
                    );
                    (Some(source), visible)
                } else {
                    (None, target)
                };
                t.set_alpha_mod(opacity);
                let result = canvas.copy(t, source, Some(target));
                t.set_alpha_mod(255);
                result?;
            }
        }
        source_clip(canvas, previous)?;
        Ok(())
    }
    fn wrapped_label(
        &mut self,
        canvas: &mut Canvas<Window>,
        text: &str,
        x: i32,
        mut y: i32,
        width: u32,
    ) -> Result<i32, String> {
        let mut line = String::new();
        for word in text.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            // Measure with the same rasterization scale as label(), avoiding
            // split UTF-8 characters and hardcoded ASCII column widths.
            let advance: f32 = self.fonts[BODY]
                .layout(&candidate, Scale::uniform(20.), point(0., 0.))
                .map(|g| g.unpositioned().h_metrics().advance_width)
                .sum();
            if advance > width as f32 && !line.is_empty() {
                self.label(canvas, &line, x, y)?;
                y += 26;
                line = word.into();
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            self.label(canvas, &line, x, y)?;
            y += 26;
        }
        Ok(y)
    }
}

fn read_rgba(canvas: &Canvas<Window>) -> Result<Vec<u8>, String> {
    let (w, h) = canvas.output_size()?;
    let len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|n| *n <= 256 * 1024 * 1024)
        .ok_or("Readback exceeds256MiB budget")?;
    // SDL may clip a readback while an X11 drawable is being resized. The
    // pinned Rust binding allocates uninitialized memory and then sets its full
    // length even if SDL wrote only the old rectangle. Keep every byte defined.
    let mut pixels = vec![0; len];
    let ret = unsafe {
        sdl2::sys::SDL_RenderReadPixels(
            canvas.raw(),
            std::ptr::null(),
            PixelFormatEnum::RGBA32 as u32,
            pixels.as_mut_ptr().cast(),
            (w * 4) as i32,
        )
    };
    if ret != 0 {
        return Err(sdl2::get_error());
    }
    Ok(pixels)
}

pub fn screenshot(canvas: &Canvas<Window>, path: &Path) -> Result<(), String> {
    let (w, h) = canvas.output_size()?;
    let rgba = read_rgba(canvas)?;
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let mut encoder = png::Encoder::new(
        BufWriter::new(File::create(path).map_err(|e| e.to_string())?),
        w,
        h,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .map_err(|e| e.to_string())?
        .write_image_data(&rgba)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod source_wrap_checks {
    use super::*;

    #[test]
    fn turret_silhouettes_only_mark_active_pvp_defenders() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let mut e = scene.entities[0].clone();
        for id in [1021, 1022, 1036] {
            e.type_id = id;
            e.kind = "buildings".into();
            e.archived = serde_json::json!({"state":3});
            assert_eq!(silhouette_color(&e, false, true), None);
            assert_eq!(silhouette_color(&e, false, false), None);
            for tracks in scene.world.as_ref().unwrap().catalog[&id].variants.values() {
                let (sand, body) = turret_layers(&e, tracks).unwrap();
                assert!(body.iter().all(|track| track.texture != sand.texture));
            }
            e.kind = "building".into();
            e.archived["enemy"] = false.into();
            assert_eq!(
                silhouette_color(&e, true, true),
                Some(Color::RGB(255, 45, 33))
            );
            assert_eq!(silhouette_color(&e, true, false), None);
            for stage in 0..3 {
                e.archived["state"] = stage.into();
                assert_eq!(silhouette_color(&e, true, true), None);
            }
        }
        e.kind = "unit".into();
        e.archived["enemy"] = true.into();
        assert_eq!(
            silhouette_color(&e, true, false),
            Some(Color::RGB(255, 45, 33))
        );
    }

    #[test]
    fn turret_ground_stays_below_the_cursor_during_recoil_and_rotation() {
        let pack = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        if warzone_app_client::battle_selection::active_rings(&scene).is_none() {
            return;
        }
        let combat = scene.combat.as_ref().unwrap();
        let mut tower = scene.entities[0].clone();
        tower.kind = "building".into();
        for (id, model) in [(1021, 1021), (1036, 1021), (1022, 1022)] {
            tower.type_id = id;
            for side in ["", "black/"] {
                for facing in ["nw", "ne", "sw", "se"] {
                    let tracks = &combat.sprites[&format!("{model}/{side}{facing}/done")];
                    let (sand, body) = turret_layers(&tower, tracks).unwrap();
                    assert_eq!(sand.frames.len(), 1);
                    assert_eq!(body.len(), tracks.len() - 1);
                    assert!(turret_layers(&tower, &tracks[..1]).is_none());
                    if id == 1022 {
                        let recoil =
                            &combat.animations[&format!("building/1022/{side}{facing}/attack")];
                        let (ground, moving) = turret_layers(&tower, recoil).unwrap();
                        assert_eq!(ground.texture, sand.texture);
                        assert!(moving.iter().any(|t| t.frames.len() > 1));
                    }
                }
            }
        }
        tower.type_id = 1051;
        assert!(turret_layers(&tower, &combat.sprites["1021/sw/done"]).is_none());
    }

    #[test]
    fn purchase_receipts_centre_visible_ink_and_crop_in_every_locale() {
        use warzone_app_client::{
            interface::View,
            interface_shop::{Receipt, receipt_frames},
            production::State,
        };
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let fonts = [
            (IMPACT, "impact"),
            (TITLE, "title"),
            (BUTTON, "button"),
            (CJK_FALLBACK, "cjk_fallback"),
        ]
        .map(|(key, role)| {
            // Match Renderer::load when an older pack has no CJK face.
            let faces = &scene.presentation.as_ref().unwrap().fonts;
            let path = match faces.get(role) {
                Some(face) => &face.path,
                None if key == CJK_FALLBACK => &scene.font,
                None => panic!("missing font {role}"),
            };
            (
                key,
                Font::try_from_vec(std::fs::read(pack.join(path)).unwrap()).unwrap(),
            )
        });
        let fonts = BTreeMap::from(fonts);
        let mut crops = BTreeMap::new();
        for item in scene
            .shop
            .as_ref()
            .unwrap()
            .items
            .values()
            .filter(|item| item.kind == "special_items")
        {
            let decoder = png::Decoder::new(BufReader::new(
                File::open(pack.join(&item.thumbnail)).unwrap(),
            ));
            let mut reader = decoder.read_info().unwrap();
            let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut rgba).unwrap();
            assert_eq!(info.color_type, png::ColorType::Rgba);
            crops.insert(item.id, portrait_bounds(&rgba, info.width, info.height));
        }
        assert!(crops.len() >= 10 && crops.contains_key(&4000));
        for locale in [1, 0, 2] {
            scene.select_language(locale).unwrap();
            let mut state = State::seed(&scene, "purchase-layout".into()).unwrap();
            state
                .systems
                .as_mut()
                .unwrap()
                .set("langID".into(), i64::from(locale));
            for (&id, &crop) in &crops {
                let receipt = Receipt::new(&scene, id, 0.).unwrap();
                for (width, height) in [(390, 844), (960, 640), (1920, 1080)] {
                    let camera = Camera {
                        x: 0.,
                        y: 0.,
                        zoom: 1.,
                        width,
                        height,
                    };
                    let mut view = View::default();
                    receipt.draw(&mut view, &scene, &state, &camera, 1.);
                    let j = view
                        .draws
                        .iter()
                        .position(|d| d.node.id == "purchase_icon")
                        .unwrap();
                    assert!(
                        view.draws[j]
                            .node
                            .parents
                            .iter()
                            .any(|p| p == "production_icon")
                    );
                    let mut frames = BTreeMap::new();
                    receipt_frames(&view, &mut frames, Some((j, crop)), |n| {
                        &fonts[&source_face(n)]
                    });
                    let [ix, iy, iw, ih] = frames[&j];
                    assert_eq!(frames.len(), 4);
                    let mut previous_bottom = 0.;
                    for (i, d) in view
                        .draws
                        .iter()
                        .enumerate()
                        .filter(|(_, d)| d.node.kind == "text")
                    {
                        let n = &d.node;
                        let font = &fonts[&source_face(n)];
                        let size = n.font_size as f32;
                        let [x, y, w, h] = frames[&i];
                        let measure = |s: &str| source_advance(font, s, size, n.letter_spacing);
                        let lines = wrap_source_text(&n.text, true, w + 0.25, measure);
                        assert_eq!(lines, [n.text.clone()], "{id} {locale}");
                        // Reconstruct the one-pixel MTLabel inset and integer raster origin.
                        let scale = source_text_scale(font, size);
                        let origin = point(
                            (x + (w - measure(&n.text)) * 0.5 + 0.5).round() as f32,
                            (y + 1.).round() as f32 + font.v_metrics(scale).ascent,
                        );
                        let boxes: Vec<_> = font
                            .layout(&n.text, scale, origin)
                            .filter_map(|g| g.pixel_bounding_box())
                            .collect();
                        let left = f64::from(boxes.iter().map(|b| b.min.x).min().unwrap());
                        let right = f64::from(boxes.iter().map(|b| b.max.x).max().unwrap());
                        let top = f64::from(boxes.iter().map(|b| b.min.y).min().unwrap());
                        let bottom = f64::from(boxes.iter().map(|b| b.max.y).max().unwrap());
                        assert!(left >= 0. && right <= f64::from(width) && bottom <= y + h + 1.);
                        assert!(top > previous_bottom, "{id} {locale}");
                        previous_bottom = bottom;
                        if n.id == "purchase_amount" {
                            assert!(left > ix + iw && ix >= 0.);
                            assert!(((ix + right - f64::from(width)) * 0.5).abs() <= 1.);
                            assert!(((top + bottom - 2. * iy - ih) * 0.5).abs() <= 1.);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn health_tooltip_reveals_once_per_selection_even_in_paused_replays() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut reveal = TooltipReveal::default();
        let mut at = |t, uid| reveal.update(uid, start + Duration::from_millis(t));
        assert_eq!(at(0, None), 255);
        assert_eq!(at(10, Some("squad")), 0);
        assert_eq!(at(110, Some("squad")), 191);
        assert_eq!(at(210, Some("squad")), 255);
        assert_eq!(at(840, Some("squad")), 255);
        assert_eq!(at(840, Some("building")), 0);
        assert_eq!(at(950, None), 255);
        assert_eq!(at(960, Some("building")), 0);
    }

    #[test]
    fn deployment_hover_brightens_color_without_changing_alpha() {
        let mut pixels = [0, 100, 240, 32, 255, 255, 255, 0];
        deployment_hover_pixels(&mut pixels);
        assert_eq!(pixels, [4, 116, 255, 32, 255, 255, 255, 0]);
    }

    #[test]
    fn shop_border_strips_leave_every_visible_pixel_once() {
        assert_eq!(
            exposed_border_strips(FRect::new(56., 19.2, 912., 601.6), 1024, 640),
            [
                Some(Rect::new(0, 0, 56, 640)),
                Some(Rect::new(968, 0, 56, 640)),
                Some(Rect::new(56, 0, 912, 20)),
                Some(Rect::new(56, 620, 912, 20)),
            ]
        );
        for area in [
            FRect::new(1.2, 2.5, 6.4, 5.),
            FRect::new(-1., 2.5, 6.4, 10.),
            FRect::new(15., 2., 4., 7.),
            FRect::new(-5., -4., 20., 16.),
        ] {
            let strips = exposed_border_strips(area, 10, 8);
            for y in 0..8 {
                for x in 0..10 {
                    let pixel = FRect::new(x as f32, y as f32, 1., 1.);
                    let count = strips
                        .iter()
                        .flatten()
                        .filter(|r| r.contains_point((x, y)))
                        .count();
                    assert_eq!(count, usize::from(!area.contains_rect(pixel)));
                }
            }
        }
    }

    #[test]
    fn only_opaque_dialog_interiors_hide_base_sprites() {
        let mut rgba = vec![255; 960 * 640 * 4];
        rgba[3] = 0;
        assert!(opaque_panel(&rgba, 960, 640));
        rgba[4 * (320 * 960 + 480) + 3] = 254;
        assert!(!opaque_panel(&rgba, 960, 640));
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let shop = &scene.interface.as_ref().unwrap().symbols["shop"];
        let mut view = warzone_app_client::interface::View::default();
        view.add(shop, [20., 0.], 2., |_| true, |_| None, None);
        let opaque = HashSet::from([view.draws[0].node.texture.clone()]);
        assert!(covered_world(&view, &opaque).is_none());
        view.modal = true;
        let area = covered_world(&view, &opaque).unwrap();
        assert!(area.contains_rect(FRect::new(300., 300., 120., 160.)));
        assert!(!area.contains_rect(FRect::new(21., 300., 120., 160.)));
        view.draws[0].opacity = 200;
        assert!(covered_world(&view, &opaque).is_none());
        view.draws[0].opacity = 255;
        view.draws[0].clip = Some([0., 0., 10., 10.]);
        assert!(covered_world(&view, &opaque).is_none());
    }

    #[test]
    fn academy_tank_discount_fits_tree_and_detail_without_clipping_minutes() {
        use warzone_app_client::{interface::View, interface_upgrades, production::State};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        scene.select_language(1).unwrap();
        let state = State::seed(&scene, "academy-discount".into()).unwrap();
        let load =
            |name: &str| Font::try_from_vec(std::fs::read(pack.join(name)).unwrap()).unwrap();
        let arial = load(&scene.hud.as_ref().unwrap().bold_font);
        let franklin = load(&scene.presentation.as_ref().unwrap().fonts["button"].path);
        for (width, height) in [(960, 640), (1920, 1080)] {
            let camera = Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width,
                height,
            };
            let mut view = View::default();
            assert!(interface_upgrades::build(
                &mut view,
                &scene,
                &state,
                &camera,
                Some(2011),
                Some(11138),
                false,
                0.,
            ));
            for (id, font) in [
                ("upgrade_modifires_txt", &arial),
                ("upgradeslist_txt", &franklin),
            ] {
                let node = view
                    .draws
                    .iter()
                    .map(|d| &d.node)
                    .find(|n| n.id == id && n.text.contains("20%"))
                    .unwrap();
                let fitted = fitting_hud_label(node, font);
                let label = fitted.as_ref().unwrap_or(node);
                let lines = wrap_source_text(&label.text, true, label.rect[2] + 0.25, |line| {
                    source_advance(font, line, label.font_size as f32, label.letter_spacing)
                });
                assert!(lines.last().unwrap().ends_with("−30\u{a0}минут"));
                assert!(lines.len() as f64 * label.line_height + 1. <= label.rect[3]);
            }
        }
    }

    #[test]
    fn adjacent_ground_tiles_share_exact_edges_at_fractional_zoom() {
        // On GLES2, the first pose used to expose the clear colour at x=1632.
        for zoom in [0.68 * f64::from(2.7544_f32), 0.68, 0.52, 0.12] {
            let camera = Camera {
                x: 190.,
                y: 3054.,
                zoom,
                width: 2336,
                height: 1080,
            };
            for software in [false, true] {
                let tile =
                    |x, y, w, h| visible_ground_rect(&camera, [x, y, w, h], software).unwrap();
                let a = tile(407., 2974., 31., 32.);
                let right = tile(438., 2974., 62., 64.);
                let below = tile(407., 3006., 31., 32.);
                assert_eq!(a.x() + a.width(), right.x());
                assert_eq!(a.y() + a.height(), below.y());
                if software {
                    assert_eq!((a.x() as i32) + a.width() as i32, right.x() as i32);
                    assert_eq!((a.y() as i32) + a.height() as i32, below.y() as i32);
                }
            }
        }
    }

    #[test]
    fn web_ground_requires_two_equal_camera_frames_after_pan_zoom_or_resize() {
        let mut camera = GroundCamera::default();
        let size = (1280, 720);
        assert!(!camera.stationary([1, 2, 3], size));
        assert!(camera.stationary([1, 2, 3], size));
        assert!(!camera.stationary([2, 2, 3], size));
        assert!(!camera.stationary([2, 3, 3], size));
        assert!(!camera.stationary([2, 3, 4], size));
        assert!(camera.stationary([2, 3, 4], size));
        assert!(!camera.stationary([2, 3, 4], (1920, 1080)));
        assert!(camera.stationary([2, 3, 4], (1920, 1080)));
    }

    #[test]
    fn pvp_profile_season_countdown_fits_the_original_font_at_both_widths() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let font_path = &scene.hud.as_ref().unwrap().bold_font;
        let font = Font::try_from_vec(std::fs::read(pack.join(font_path)).unwrap()).unwrap();
        let mut state =
            warzone_app_client::production::State::seed(&scene, "countdown".into()).unwrap();
        let deadline = 1_800_000_000;
        state
            .systems
            .as_mut()
            .unwrap()
            .set("pvpSeasonEnd".into(), deadline);
        let durations = [
            (604_799, "23:59:59"),
            (3_645, "01:00:45"),
            (59, "00:59"),
            (1, "00:01"),
        ];

        for (locale, finished) in [
            (1, "Ожидание результатов сезона"),
            (0, "Awaiting season results"),
        ] {
            scene.select_language(locale).unwrap();
            state
                .systems
                .as_mut()
                .unwrap()
                .set("langID".into(), i64::from(locale));
            let template = scene.interface.as_ref().unwrap().symbols["pvp_profile"]
                .nodes
                .iter()
                .find(|node| node.id == "time_to_end")
                .unwrap();
            for (width, height) in [(640, 480), (1920, 1080)] {
                let camera = Camera {
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                    width,
                    height,
                };
                let mut previous_rect = None;
                for (seconds, expected) in durations.into_iter().chain([(0, finished)]) {
                    let mut view = warzone_app_client::interface::View::default();
                    warzone_app_client::interface_pvp::profile(
                        &mut view,
                        &scene,
                        &state,
                        &camera,
                        deadline - seconds,
                    )
                    .unwrap();
                    let node = &view
                        .draws
                        .iter()
                        .find(|draw| draw.node.id == "time_to_end")
                        .unwrap()
                        .node;
                    assert!(node.text.ends_with(expected), "{}", node.text);
                    assert_eq!(source_face(node), ARIAL_BOLD);
                    assert_eq!(node.align, "right");
                    assert_eq!(
                        node.font_size,
                        template.font_size * warzone_app_client::hud::scale(&camera)
                    );
                    assert!(
                        source_advance(
                            &font,
                            &node.text,
                            node.font_size as f32,
                            node.letter_spacing
                        ) <= node.rect[2],
                        "The label wraps at {width}×{height}: {}",
                        node.text
                    );
                    assert_eq!(*previous_rect.get_or_insert(node.rect), node.rect);
                }
            }
        }
    }

    #[test]
    fn four_digit_iron_fits_factory_plate_at_phone_and_qhd_sizes() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let font = Font::try_from_vec(
            std::fs::read(pack.join(&scene.hud.as_ref().unwrap().bold_font)).unwrap(),
        )
        .unwrap();
        let mut state =
            warzone_app_client::production::State::seed(&scene, "shop-iron".into()).unwrap();
        state.resources.insert("iron".into(), 1310);
        state
            .entities
            .insert("factory".into(), serde_json::json!({"type":1006,"state":3}));
        for (width, height) in [(844, 390), (2560, 1440)] {
            let camera = Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width,
                height,
            };
            let mut view = warzone_app_client::interface::View::default();
            assert!(warzone_app_client::interface_windows::workshop(
                &mut view, &scene, &state, &camera, "factory", 0., 0
            ));
            let i = view
                .draws
                .iter()
                .position(|d| d.node.id == "hud_iron_txt")
                .unwrap();
            let field = &view.draws[i].node;
            let plate = &view.draws[i - 1].node;
            assert_eq!(field.text, "1310");
            let right = field.rect[0] + field.rect[2];
            let measured =
                source_advance(&font, "9999", field.font_size as f32, field.letter_spacing);
            assert!(right <= plate.rect[0] + plate.rect[2] && right <= width as f64);
            let icon = &view.draws[i + 1].node;
            assert!(right - measured > icon.rect[0] + icon.rect[2]);
        }
    }

    #[test]
    fn energy_purchase_price_has_an_inset_at_phone_and_desktop_scales() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let font = Font::try_from_vec(
            std::fs::read(pack.join(&scene.presentation.as_ref().unwrap().fonts["button"].path))
                .unwrap(),
        )
        .unwrap();
        for scale in [1., 2., 2.5, 3.] {
            for label in ["Купить за", "Refill for"] {
                let left = source_advance(&font, label, (19. * scale) as f32, 0.);
                let right = source_advance(&font, "30", (19. * scale) as f32, 0.);
                let bg = [39. * scale, 111.5 * scale, 130. * scale, 33. * scale];
                let [lx, _, ix, iw, rx, rw] = energy_group_frames(bg, left, 29. * scale, right);
                assert!(lx >= bg[0] + 3.5 * scale);
                assert!(ix >= lx + left && rx >= ix + iw);
                assert!(
                    rx + rw <= bg[0] + bg[2] - 3.5 * scale,
                    "Price touches the edge for {label}"
                );
            }
        }
    }
    #[test]
    fn hud_resource_values_fit_fields_without_overlapping_icons() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let hud = scene.hud.as_ref().unwrap();
        let font = Font::try_from_vec(std::fs::read(pack.join(&hud.bold_font)).unwrap()).unwrap();
        let backgrounds = hud
            .nodes
            .iter()
            .filter(|n| n.kind == "image" && n.rect[1] == 8.5 && n.rect[0] >= 350.)
            .collect::<Vec<_>>();
        assert_eq!(backgrounds.len(), 3);
        let template = &scene.interface.as_ref().unwrap().symbols["main"].nodes[0];
        for (binding, icon_x, contour_right, ink_right) in [
            ("fuel", 358.825, 376.825, 376.825),
            ("iron", 415.6, 447.6, 447.6),
            ("army", 478., 505., 505.),
        ] {
            let field = hud.nodes.iter().find(|n| n.binding == binding).unwrap();
            let plate = backgrounds
                .iter()
                .find(|n| n.rect[0] > icon_x && n.rect[0] < contour_right)
                .unwrap();

            assert!(plate.rect[0] < contour_right); // expected hidden underlap
            if binding != "army" {
                assert!(field.rect[0] >= ink_right + 1.49);
            }
            let plate_at = hud
                .nodes
                .iter()
                .position(|n| std::ptr::eq(n, *plate))
                .unwrap();
            let icon_at = hud
                .nodes
                .iter()
                .position(|n| {
                    n.kind == "image" && (n.rect[0] - icon_x).abs() < 1e-8 && n.rect[1] != 8.5
                })
                .unwrap();
            assert!(plate_at < icon_at); // oil must never be covered by its bar
            for scale in [0.75, 1., 2.5, 5.] {
                for text in ["1480", "88", "9/45", "12/21", "999/999", "2147483647"] {
                    let mut node = template.clone();
                    node.id = binding.into();
                    node.kind = "text".into();
                    node.text = text.into();
                    node.rect = field.rect.map(|v| v * scale);
                    node.font_size = field.font_size * scale;
                    let fitted = fitting_hud_label(&node, &font);
                    if binding == "army" && matches!(text, "9/45" | "12/21" | "999/999") {
                        assert!(
                            fitted.is_none(),
                            "Army count must keep the common HUD font size"
                        );
                    }
                    let fitted = fitted.unwrap_or(node);
                    assert!(
                        source_advance(&font, text, fitted.font_size as f32, fitted.letter_spacing)
                            <= fitted.rect[2] + 0.01,
                        "{binding} {text}"
                    );
                    if binding != "army" {
                        assert!(fitted.rect[0] >= ink_right * scale);
                    }
                }
            }
        }
    }

    #[test]
    fn pressing_purchase_buttons_keeps_their_currency_and_label_group_paths() {
        use warzone_app_client::interface::{Action, Draw, Hit, View};
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut checked = 0;
        for symbol in scene
            .interface
            .as_ref()
            .unwrap()
            .symbols
            .values()
            .filter(|s| {
                s.nodes.iter().any(|n| {
                    matches!(
                        n.id.as_str(),
                        "buy_for_txt"
                            | "researchlabel_txt"
                            | "upgradelabel_txt"
                            | "item_buy_txt"
                            | "buybtn_txt"
                    )
                })
            })
        {
            for rect in symbol.buttons.values() {
                let mut view = View {
                    draws: symbol
                        .nodes
                        .iter()
                        .cloned()
                        .map(|node| Draw {
                            node,
                            clip: None,
                            progress: 1.,
                            opacity: 255,
                            grayscale: false,
                        })
                        .collect(),
                    ..View::default()
                };
                let before = view.clone();
                view.hits.push(Hit {
                    action: Action::Confirm,
                    rect: *rect,
                });
                view.highlight_pressed(
                    Some(Action::Confirm),
                    [rect[0] + rect[2] / 2., rect[1] + rect[3] / 2.],
                );
                if view
                    .draws
                    .iter()
                    .any(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
                {
                    checked += 1;
                    for (old, new) in before.draws.iter().zip(&view.draws) {
                        assert_eq!(
                            source_control_path(&old.node),
                            source_control_path(&new.node),
                            "{}",
                            old.node.id
                        );
                    }
                }
            }
        }
        assert!(checked >= 10, "Only {checked} purchase controls checked");
    }
    fn lines(text: &str, w: f64) -> Vec<String> {
        wrap_source_text(text, true, w, |s| s.chars().count() as f64)
    }
    #[test]
    fn source_mercenary_hyphen_break_is_preferred_to_a_trailing_two_letter_orphan() {
        assert_eq!(
            lines("Штурмовики-наёмники", 16.),
            ["Штурмовики-", "наёмники"]
        );
        assert_eq!(
            lines("a long-word suffix", 7.),
            ["a long-", "word", "suffix"]
        );
        assert_eq!(lines("long‐word", 5.), ["long‐", "word"]);
    }
    #[test]
    fn explicit_paragraphs_nonbreaking_space_and_unbroken_unicode_remain_intact() {
        assert_eq!(lines("Первый\n\nВторой", 30.), ["Первый", "", "Второй"]);
        assert_eq!(lines("Цена: 10\u{a0}руб.", 7.), ["Цена:", "10\u{a0}руб."]);
        assert_eq!(lines("Абвгдежз", 3.), ["Абв", "где", "жз"]);
        assert_eq!(
            wrap_source_text("Штурмовики-наёмники", false, 3., |s| s.len()
                as f64),
            ["Штурмовики-наёмники"]
        );
    }
}
