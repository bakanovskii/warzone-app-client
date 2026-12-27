//! Home and PvP map weather. Split solid ground from shore tiles at atlas upload,
//! never by reading the framebuffer (which would stall the WebGL renderer).
use super::{
    Camera, Canvas, Color, FPoint, FRect, HashMap, PixelFormatEnum, Rect, Texture, TextureCreator,
    Vertex, Window, WindowContext,
};
use sdl2::render::{BlendMode, ScaleMode};
use warzone_app_client::TerrainSprite;

// Both the deployment screen and a replay carry the same PvP flag as
// the active raid. Regular campaign maps and social visits stay unchanged.
pub(super) fn on_map(tactical: bool, pvp: bool, visiting: bool) -> bool {
    pvp || (!tactical && !visiting)
}

#[derive(Default)]
pub(super) struct Winter<'a> {
    land: HashMap<String, Land<'a>>,
    drift_pixels: Vec<u8>,
    cover: Option<Texture<'a>>,
    patches: Vec<(Rect, FRect)>,
    flake: Option<Texture<'a>>,
    vertices: Vec<Vertex>,
    indices: Vec<i32>,
}

fn water([r, g, b, _]: [u8; 4]) -> bool {
    g > r.saturating_add(2) && b > r.saturating_add(2)
}

#[derive(Clone, Copy)]
enum Coverage {
    Dry,
    Mixed,
    Empty,
}

#[derive(Default)]
struct Land<'a> {
    coverage: HashMap<[u32; 4], Coverage>,
    // A sprite can occur in many places on the map. Only its mask repeats.
    // The snow colours come from world coordinates, even on clipped corners.
    masks: HashMap<([u32; 4], i32, i32), Mask>,
    pages: Vec<Page<'a>>,
    cursor: [u32; 3],
    draws: Vec<(Mask, FRect)>,
}

#[derive(Clone, Copy)]
struct Mask {
    page: usize,
    src: Rect,
}

#[derive(Default)]
struct Page<'a> {
    pixels: Vec<u8>,
    texture: Option<Texture<'a>>,
}

const ATLAS_WIDTH: u32 = 1024;
// The tutorial needs 12,694 rows as a single texture. Keep each padded
// mask on one page so filtering never samples across a page boundary.
const PAGE_HEIGHT: u32 = 4096;
const SIDE: u32 = PERIOD + BORDER;

fn location(tile: &TerrainSprite) -> ([u32; 4], i32, i32) {
    let area = patch(tile.rect);
    (tile.src, area.x(), area.y())
}

fn snow_field() -> Vec<u8> {
    let mut field = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            field.extend_from_slice(&drift(x, y));
        }
    }
    field
}

impl Land<'_> {
    fn mask(&mut self, tile: &TerrainSprite, width: u32, rgba: &[u8], field: &[u8]) {
        let [x, y, w, h] = tile.src;
        let pos = location(tile);
        if self.masks.contains_key(&pos)
            || w == 0
            || h == 0
            || w + 2 > ATLAS_WIDTH
            || h + 2 > PAGE_HEIGHT
        {
            return;
        }
        let [mut left, mut top, mut row_height] = self.cursor;
        // Duplicate one edge texel on all sides for bilinear filtering.
        if left + w + 2 > ATLAS_WIDTH {
            top += row_height;
            row_height = 0;
            left = 0;
        }
        if self.pages.is_empty() || top + h + 2 > PAGE_HEIGHT {
            self.pages.push(Page::default());
            [left, top, row_height] = [0; 3];
        }
        let page = self.pages.len() - 1;
        let pixels = &mut self.pages[page].pixels;
        self.cursor = [left + w + 2, top, row_height.max(h + 2)];
        let size = (ATLAS_WIDTH * (top + h + 2) * 4) as usize;
        if pixels.len() < size {
            pixels.resize(size, 0);
        }
        let area = patch(tile.rect);
        for j in 0..h + 2 {
            let v = j.saturating_sub(1).min(h - 1);
            let sy = (area.y() as u32 + v * area.height() / h) % PERIOD;
            for i in 0..w + 2 {
                let u = i.saturating_sub(1).min(w - 1);
                let sx = (area.x() as u32 + u * area.width() / w) % PERIOD;
                let src = (((y + v) * width + x + u) * 4) as usize;
                let dst = (((top + j) * ATLAS_WIDTH + left + i) * 4) as usize;
                let idx = ((sy * SIDE + sx) * 4) as usize;
                let pixel = [rgba[src], rgba[src + 1], rgba[src + 2], rgba[src + 3]];
                // Keep the drift RGB even on transparent pixels. Otherwise
                // linear filtering leaves a dark seam along the surf.
                pixels[dst..dst + 4].copy_from_slice(&field[idx..idx + 4]);
                pixels[dst + 3] = if water(pixel) {
                    0
                } else {
                    ((u16::from(pixel[3]) * u16::from(field[idx + 3]) + 127) / 255) as u8
                };
            }
        }
        self.masks.insert(
            pos,
            Mask {
                page,
                src: Rect::new((left + 1) as i32, (top + 1) as i32, w, h),
            },
        );
    }
}

fn hash(x: u32, y: u32) -> f32 {
    let mut v = x.wrapping_mul(9193859) ^ y.wrapping_mul(198491317);
    v = (v ^ (v >> 16)).wrapping_mul(0x7feb352d);
    v = (v ^ (v >> 15)).wrapping_mul(0x846ca68b);
    (v ^ (v >> 16)) as f32 * (1. / 4294967296.)
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn noise(u: f32, v: f32, n: u32) -> f32 {
    let x = u * n as f32;
    let y = v * n as f32;
    let (a, b) = (smooth(x.fract()), smooth(y.fract()));
    let (i, j) = (x as u32 % n, y as u32 % n);
    let row = |j| hash(i, j) * (1. - a) + hash((i + 1) % n, j) * a;
    row(j) * (1. - b) + row((j + 1) % n) * b
}

// A 1024-world-pixel repeating field at half resolution, with a duplicated
// border for sprites crossing a repeat. The largest terrain cell is 128px.
const PERIOD: u32 = 512;
const BORDER: u32 = 64;
fn drift(x: u32, y: u32) -> [u8; 4] {
    let (x, y) = (x % PERIOD, y % PERIOD);
    let u = (x + y) as f32 / PERIOD as f32;
    let v = (2 * y + PERIOD - x) as f32 / PERIOD as f32;
    let broad = noise(u, v, 5);
    let medium = noise(u, v, 14);
    let fine = noise(u, v, 43);
    let grain = hash(x, y) - 0.5;
    let depth =
        0.50 * broad + 0.265 * medium + 0.139 * fine + 0.096 * noise(u, v, 127) + 0.051 * grain
            - 0.24;
    let edge = smooth((depth + 0.042) / 0.101);
    let thick = smooth((depth - 0.018) / 0.159);
    let light = 16. * (broad - 0.5) + 9. * (medium - 0.5) + 7. * (fine - 0.5) + 7. * grain;
    [
        (201. + light + 31. * thick) as u8,
        (221. + light * 0.9 + 21. * thick) as u8,
        (240. + light * 0.53 + 13. * thick) as u8,
        (28. + 220. * edge) as u8,
    ]
}

fn patch([x, y, w, h]: [f64; 4]) -> Rect {
    // The projected 31×32 tiles share precisely the same sampling edges.
    let u = (x * 16. / 31.).round() as i32;
    let v = (y * 0.5).round() as i32;
    Rect::new(
        u.rem_euclid(PERIOD as i32),
        v.rem_euclid(PERIOD as i32),
        (w * 16. / 31.).round() as u32,
        (h * 0.5).round() as u32,
    )
}

fn texture(
    creator: &TextureCreator<WindowContext>,
    side: u32,
    pixel: impl Fn(u32, u32) -> [u8; 4],
) -> Result<Texture<'_>, String> {
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            rgba.extend_from_slice(&pixel(x, y));
        }
    }
    upload(creator, side, &rgba)
}

fn upload<'a>(
    creator: &'a TextureCreator<WindowContext>,
    side: u32,
    rgba: &[u8],
) -> Result<Texture<'a>, String> {
    let mut image = creator
        .create_texture_static(
            PixelFormatEnum::RGBA32,
            side,
            (rgba.len() / 4 / side as usize) as u32,
        )
        .map_err(|e| e.to_string())?;
    image
        .update(None, rgba, side as usize * 4)
        .map_err(|e| e.to_string())?;
    image.set_blend_mode(BlendMode::Blend);
    image.set_scale_mode(ScaleMode::Linear);
    Ok(image)
}

impl<'a> Winter<'a> {
    pub(super) fn evict(&mut self, key: &str) {
        self.land.remove(key);
    }

    pub(super) fn prepare(&mut self, key: &str, tiles: &[TerrainSprite], width: u32, rgba: &[u8]) {
        let land = self.land.entry(key.to_owned()).or_default();
        for tile in tiles {
            let [x, y, w, h] = tile.src;
            if x.saturating_add(w) > width
                || y.saturating_add(h) as u64 * u64::from(width) > (rgba.len() / 4) as u64
            {
                continue;
            }
            let coverage = *land.coverage.entry(tile.src).or_insert_with(|| {
                let mut dry = true;
                let mut empty = true;
                for j in y..y + h {
                    let start = ((j * width + x) * 4) as usize;
                    for p in rgba[start..start + w as usize * 4].chunks_exact(4) {
                        let ground = p[3] != 0 && !water([p[0], p[1], p[2], p[3]]);
                        dry &= ground && p[3] == 255;
                        empty &= !ground;
                        if !dry && !empty {
                            return Coverage::Mixed;
                        }
                    }
                }
                if empty {
                    Coverage::Empty
                } else {
                    Coverage::Dry
                }
            });
            if matches!(coverage, Coverage::Mixed) {
                if self.drift_pixels.is_empty() {
                    self.drift_pixels = snow_field();
                }
                land.mask(tile, width, rgba, &self.drift_pixels);
            }
        }
    }

    pub(super) fn queue(&mut self, key: &str, tile: &TerrainSprite, target: FRect) {
        let Some(land) = self.land.get_mut(key) else {
            return;
        };
        match land.coverage.get(&tile.src) {
            Some(Coverage::Dry) => self.patches.push((patch(tile.rect), target)),
            Some(Coverage::Mixed) => {
                if let Some(&src) = land.masks.get(&location(tile)) {
                    land.draws.push((src, target));
                }
            }
            _ => {}
        }
    }

    pub(super) fn ground(
        &mut self,
        canvas: &mut Canvas<Window>,
        creator: &'a TextureCreator<WindowContext>,
    ) -> Result<usize, String> {
        let mut n = self.patches.len();
        if !self.patches.is_empty() {
            if self.drift_pixels.is_empty() {
                self.drift_pixels = snow_field();
            }
            let cover = match self.cover.as_ref() {
                Some(t) => t,
                None => self
                    .cover
                    .insert(upload(creator, SIDE, &self.drift_pixels)?),
            };
            for (src, dest) in self.patches.drain(..) {
                canvas.copy_f(cover, Some(src), Some(dest))?;
            }
        }
        for land in self.land.values_mut() {
            // Keep the original draw order even when overlapping tiles use
            // different pages. Upload a page only once it becomes visible.
            n += land.draws.len();
            for (mask, dest) in land.draws.drain(..) {
                let page = &mut land.pages[mask.page];
                let texture = match &page.texture {
                    Some(texture) => texture,
                    None => {
                        let texture = upload(creator, ATLAS_WIDTH, &page.pixels)?;
                        page.pixels = Vec::new();
                        page.texture.insert(texture)
                    }
                };
                canvas.copy_f(texture, Some(mask.src), Some(dest))?;
            }
        }
        Ok(n)
    }

    // One geometry batch, with three depths of soft, translucent flakes.
    // Motion uses elapsed time so a hidden tab never needs catch-up steps.
    pub(super) fn snowfall(
        &mut self,
        canvas: &mut Canvas<Window>,
        creator: &'a TextureCreator<WindowContext>,
        camera: &Camera,
        seconds: f64,
    ) -> Result<usize, String> {
        let sprite = match self.flake.as_ref() {
            Some(t) => t,
            None => self.flake.insert(texture(creator, 16, |x, y| {
                let r = ((x as f32 - 7.5).powi(2) + (y as f32 - 7.5).powi(2)).sqrt();
                [251, 254, 255, (255. * smooth((8. - r) / 5.)) as u8]
            })?),
        };
        let (w, h) = (camera.width as f32, camera.height as f32);
        let density = warzone_app_client::browser::display_density() as f32;
        let count = (w * h / (4200. * density * density)).clamp(60., 540.) as u32;
        let t = seconds as f32;
        let wind = 28. * t + 12. * (t * 0.72).sin() + 4. * (t * 1.35).sin();
        self.vertices.clear();
        self.indices.clear();
        for i in 0..count {
            let z = hash(i, 1);
            let (size, alpha) = if z < 0.56 {
                (1.6, 82.)
            } else if z < 0.91 {
                (2.4, 142.)
            } else {
                (4.2, 167.)
            };
            let size = density * size * (1. + hash(i, 2) * 0.85);
            let phase = hash(i, 3) * std::f32::consts::TAU;
            let drift = (0.38 + z * 0.96) * wind
                + (t * (0.56 + hash(i, 4) * 0.93) + phase).sin() * (7. + z * 12.);
            let speed = (24. + z * 80.) * (0.8 + hash(i, 5) * 0.51);
            let x = (w * hash(i, 6) + density * drift).rem_euclid(w + size) - size;
            let y =
                (h * hash(i, 7) + density * speed * t).rem_euclid(h + 1.12 * size) - 1.12 * size;
            let a = alpha * (0.63 + hash(i, 8) * 0.51) * (0.87 + 0.13 * (1.2 * t + phase).cos());
            let j = self.vertices.len() as i32;
            for (u, v) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)] {
                self.vertices.push(Vertex {
                    position: FPoint::new(x + u * size, y + v * size * 1.12),
                    color: Color::RGBA(255, 255, 255, a as u8),
                    tex_coord: FPoint::new(u, v),
                });
            }
            self.indices
                .extend_from_slice(&[j, j + 1, j + 2, j, j + 2, j + 3]);
        }
        canvas.render_geometry(&self.vertices, Some(sprite), self.indices.as_slice())?;
        Ok(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winter_covers_home_and_pvp_including_deployment_and_replay() {
        assert!(on_map(false, false, false)); // home
        assert!(on_map(true, true, false)); // deployment, active raid, replay
        assert!(on_map(false, true, true)); // PvP preview
        assert!(!on_map(true, false, false)); // campaign
        assert!(!on_map(false, false, true)); // regular visit
    }

    #[test]
    fn snow_is_continuous_across_world_tiles_and_texture_wraps() {
        let left = patch([-27., 30., 31., 32.]);
        let right = patch([4., 30., 62., 64.]);
        assert_eq!(left.right().rem_euclid(PERIOD as i32), right.left());
        assert_eq!(left.top(), right.top());
        let next = patch([4., 94., 31., 32.]);
        assert_eq!(right.bottom(), next.top());
        for x in 0..BORDER {
            assert_eq!(drift(x, 13), drift(PERIOD + x, 13));
            assert_eq!(drift(43, x), drift(43, PERIOD + x));
        }
    }

    #[test]
    fn tutorial_snow_keeps_padded_masks_and_draw_order_across_pages() {
        let mut winter = Winter::default();
        let tile = |x| TerrainSprite {
            texture: "shore".into(),
            src: [0, 0, 2, 1],
            rect: [x, 0., 31., 32.],
        };
        let pixels = [255, 224, 145, 255, 20, 190, 221, 255];
        winter.prepare("shore", &[tile(0.)], 2, &pixels);
        // Simulate the last full row with only two rows left. The next
        // mask is one pixel high but needs three rows with its two borders.
        winter.land.get_mut("shore").unwrap().cursor = [ATLAS_WIDTH, PAGE_HEIGHT - 5, 3];
        winter.prepare("shore", &[tile(31.), tile(0.)], 2, &pixels);
        for x in [0., 31., 0.] {
            winter.queue("shore", &tile(x), FRect::new(0., 0., 31., 32.));
        }
        let land = &winter.land["shore"];
        assert_eq!(land.pages.len(), 2);
        assert_eq!(land.masks.len(), 2);
        let order: Vec<_> = land.draws.iter().map(|(mask, _)| mask.page).collect();
        assert_eq!(order, [0, 1, 0]);
        for (page, x) in land.pages.iter().zip([0, 16]) {
            assert_eq!(page.pixels.len(), 3 * ATLAS_WIDTH as usize * 4);
            for row in page.pixels.chunks_exact(ATLAS_WIDTH as usize * 4) {
                assert_eq!(&row[..4], &drift(x, 0));
                assert_eq!(&row[..4], &row[4..8]);
                assert_eq!(row[11], 0);
                assert_eq!(&row[8..12], &row[12..16]);
            }
        }
    }

    #[test]
    fn snow_covers_sand_but_keeps_water_and_transparency_on_mixed_tiles() {
        let mut winter = Winter::default();
        let tile = |x| TerrainSprite {
            texture: "shore".into(),
            src: [x, 0, 2, 1],
            rect: [0., 0., 31., 32.],
        };
        let pixels = [
            162, 191, 35, 255, 158, 190, 30, 255, 255, 224, 145, 255, 20, 190, 221, 255, 204, 176,
            112, 0, 11, 190, 204, 120,
        ];
        let raw = pixels;
        winter.prepare("#winter:shore", &[tile(0), tile(2), tile(4)], 6, &pixels);
        assert_eq!(pixels, raw);
        let layer = &winter.land["#winter:shore"];
        let Mask { page, src: area } = layer.masks[&location(&tile(2))];
        let first = ((area.y() as u32 * ATLAS_WIDTH + area.x() as u32) * 4) as usize;
        assert_eq!(&layer.pages[page].pixels[first..first + 4], &drift(0, 0));
        assert_eq!(layer.pages[page].pixels[first + 7], 0);
        assert_eq!(layer.masks.len(), 1);
        for x in [0, 2, 4] {
            winter.queue("#winter:shore", &tile(x), FRect::new(0., 0., 31., 32.));
        }
        assert_eq!(winter.patches.len(), 1);
        winter.evict("#winter:shore");
        assert!(winter.land.is_empty());
    }
}
