//! Draw silhouettes in a second pass so a roof or palm cannot hide them.
//! Keep a one-bit mask alongside the loaded texture, never read the framebuffer.
use super::{
    Camera, Canvas, Color, FRect, HashMap, PixelFormatEnum, Texture, TextureCreator, Window,
    WindowContext,
};

struct Mask {
    width: usize,
    bits: Vec<u64>,
}

impl Mask {
    fn new(width: usize, pixels: &[u8]) -> Self {
        // Ignore soft drop shadows and antialiasing at the edge of a sprite.
        let bits = pixels
            .chunks(64 * 4)
            .map(|row| {
                row.chunks_exact(4)
                    .enumerate()
                    .fold(0, |v, (i, p)| v | (u64::from(p[3] >= 160) << i))
            })
            .collect();
        Self { width, bits }
    }

    fn solid(&self, x: usize, y: usize) -> bool {
        let bit = y * self.width + x;
        self.bits
            .get(bit / 64)
            .is_some_and(|b| b & (1 << (bit % 64)) != 0)
    }
}

#[derive(Clone, Copy, Hash)]
struct Piece<'s> {
    texture: &'s str,
    src: [u32; 4],
    rect: [i32; 4],
}

impl Piece<'_> {
    fn contains(&self, mask: &Mask, x: i32, y: i32) -> bool {
        let [left, top, w, h] = self.rect;
        let (u, v) = (x - left, y - top);
        if u < 0 || v < 0 || u >= w || v >= h {
            return false;
        }
        let [sx, sy, sw, sh] = self.src;
        mask.solid(
            sx as usize + u as usize * sw as usize / w as usize,
            sy as usize + v as usize * sh as usize / h as usize,
        )
    }
}

pub(super) struct Layer<'s> {
    uid: &'s str,
    origin: [f64; 2],
    pieces: Vec<Piece<'s>>,
    bounds: [i32; 4],
    unit: bool,
    pub(super) turret: bool,
    color: Option<Color>,
    selected: bool,
    acid: Option<u8>,
}

impl<'s> Layer<'s> {
    pub fn new(
        uid: &'s str,
        origin: [f64; 2],
        unit: bool,
        color: Option<Color>,
        selected: bool,
    ) -> Self {
        Self {
            uid,
            origin,
            pieces: vec![],
            bounds: [i32::MAX, i32::MAX, i32::MIN, i32::MIN],
            unit,
            turret: false,
            color,
            selected,
            acid: None,
        }
    }
    pub fn show_conversion(&mut self, seconds: f64) {
        let wave = (seconds * std::f64::consts::TAU / 1.2).cos();
        self.acid = Some(((0.89 + 0.09 * wave) * 255.).round() as u8);
    }

    pub fn add(&mut self, texture: &'s str, src: [u32; 4], rect: [f64; 4]) {
        let [x, y, w, h] = rect.map(|n| n.round() as i32);
        if !(1..=8192).contains(&w)
            || !(1..=8192).contains(&h)
            || x.unsigned_abs() > 8192
            || y.unsigned_abs() > 8192
        {
            return;
        }
        let [l, t, r, b] = self.bounds;
        self.bounds = [l.min(x), t.min(y), r.max(x + w), b.max(y + h)];
        self.pieces.push(Piece {
            texture,
            src,
            rect: [x, y, w, h],
        });
    }
    pub fn visible(&self) -> bool {
        !self.pieces.is_empty()
    }

    fn obscured(&self, front: &Self, masks: &HashMap<String, Mask>) -> bool {
        let dx = (front.origin[0] - self.origin[0]).round() as i32;
        let dy = (front.origin[1] - self.origin[1]).round() as i32;
        let [x, y, r, b] = self.bounds;
        let [u, v, s, t] = front.bounds;
        if x >= s + dx || y >= t + dy || r <= u + dx || b <= v + dy {
            return false;
        }
        // Require actual opaque overlap, not just intersecting atlas rectangles.
        for back in &self.pieces {
            let Some(a) = masks.get(back.texture) else {
                continue;
            };
            let [x, y, w, h] = back.rect;
            for cover in &front.pieces {
                let [u, v, c, d] = cover.rect;
                let (x0, y0) = (x.max(u + dx), y.max(v + dy));
                let (x1, y1) = ((x + w).min(u + dx + c), (y + h).min(v + dy + d));
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                let Some(b) = masks.get(cover.texture) else {
                    continue;
                };
                let mut count = 0;
                for py in (y0..y1).step_by(2) {
                    for px in (x0..x1).step_by(2) {
                        if back.contains(a, px, py) && cover.contains(b, px - dx, py - dy) {
                            count += 1;
                            if count >= 3 {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        false
    }

    fn silhouette(&self, masks: &HashMap<String, Mask>, width: usize, height: usize) -> Vec<bool> {
        let mut fill = vec![false; width * height];
        let [left, top, _, _] = self.bounds;
        for piece in &self.pieces {
            let Some(mask) = masks.get(piece.texture) else {
                continue;
            };
            let [x, y, w, h] = piece.rect;
            for v in y..y + h {
                for u in x..x + w {
                    if piece.contains(mask, u, v) {
                        fill[(v - top + PAD) as usize * width + (u - left + PAD) as usize] = true;
                    }
                }
            }
        }
        fill
    }

    fn raster(
        &self,
        masks: &HashMap<String, Mask>,
        width: usize,
        height: usize,
        inner: bool,
    ) -> Vec<u8> {
        let fill = self.silhouette(masks, width, height);
        // Form a single outer edge after compositing all parts of the squad.
        let mut rgba = vec![0; width * height * 4];
        for i in 0..fill.len() {
            if !fill[i] || (fill[i - 1] && fill[i + 1] && fill[i - width] && fill[i + width]) {
                continue;
            }
            for dy in -PAD..=PAD {
                for dx in -PAD..=PAD {
                    let distance = dx * dx + dy * dy;
                    let a = if inner {
                        // Acid preset 02. Use a short falloff into the opaque body.
                        match distance {
                            0 => 255,
                            1 => 158,
                            2 => 98,
                            4 => 49,
                            5 => 31,
                            8 => 8,
                            _ => continue,
                        }
                    } else {
                        match distance {
                            1 | 2 => 255,
                            4 => 205,
                            5 => 130,
                            _ => continue,
                        }
                    };
                    let j = (i as i32 + dy * width as i32 + dx) as usize;
                    if fill[j] == inner && rgba[4 * j + 3] < a {
                        rgba[4 * j..4 * j + 4].copy_from_slice(&[255, 255, 255, a]);
                    }
                }
            }
        }
        rgba
    }
}

const PAD: i32 = 2;
const BUDGET: usize = 8 * 1024 * 1024;
type FrameKey = Vec<(String, [u32; 4], [i32; 4])>;
// A squad may be hidden in only some idle frames. Keep the outline tied to
// the squad (not its current sprite) and fade out after the last overlap.
#[derive(Default)]
struct Occlusion {
    last: HashMap<String, f64>,
    tower_cover: HashMap<u64, bool>,
}
impl Occlusion {
    fn tower_hidden(
        &mut self,
        tower: &Layer<'_>,
        front: &[Layer<'_>],
        masks: &HashMap<String, Mask>,
    ) -> bool {
        use std::hash::{DefaultHasher, Hash, Hasher};

        let [l, t, r, b] = tower.bounds;
        let mut cover = Vec::new();
        for other in front.iter().filter(|f| !f.unit) {
            let dx = (other.origin[0] - tower.origin[0]).round() as i32;
            let dy = (other.origin[1] - tower.origin[1]).round() as i32;
            let [x, y, right, bottom] = other.bounds;
            if x + dx >= r || y + dy >= b || right + dx <= l || bottom + dy <= t {
                continue;
            }
            for mut piece in other.pieces.iter().copied() {
                piece.rect[0] += dx;
                piece.rect[1] += dy;
                let [x, y, w, h] = piece.rect;
                if x < r && y < b && x + w > l && y + h > t {
                    cover.push(piece);
                }
            }
        }
        if cover.is_empty() {
            return false;
        }
        // Relative frame geometry stays the same while panning and zooming.
        let mut hash = DefaultHasher::new();
        tower.pieces.hash(&mut hash);
        cover.hash(&mut hash);
        let key = hash.finish();
        if let Some(&hidden) = self.tower_cover.get(&key) {
            return hidden;
        }
        let width = (r - l + 2 * PAD) as usize;
        let height = (b - t + 2 * PAD) as usize;
        let mut body = tower.silhouette(masks, width, height);
        let total = body.iter().filter(|&&pixel| pixel).count();
        let mut covered = 0;
        // Count each solid body pixel only once, including under overlapping roofs.
        'pieces: for piece in cover {
            let Some(mask) = masks.get(piece.texture) else {
                continue;
            };
            let [x, y, w, h] = piece.rect;
            for v in y.max(t)..(y + h).min(b) {
                for u in x.max(l)..(x + w).min(r) {
                    let i = (v - t + PAD) as usize * width + (u - l + PAD) as usize;
                    if body[i] && piece.contains(mask, u, v) {
                        body[i] = false;
                        covered += 1;
                        if covered * 2 > total {
                            break 'pieces;
                        }
                    }
                }
            }
        }
        let hidden = covered * 2 > total;
        if self.tower_cover.len() >= 256 {
            self.tower_cover.clear();
        }
        self.tower_cover.insert(key, hidden);
        hidden
    }

    fn outline_alpha(
        &mut self,
        layer: &Layer<'_>,
        front: &[Layer<'_>],
        masks: &HashMap<String, Mask>,
        now: f64,
    ) -> u8 {
        if layer.turret {
            return if self.tower_hidden(layer, front, masks) {
                255
            } else {
                0
            };
        }
        if layer.selected || layer.acid.is_some() {
            return 255;
        }
        // A turret remains solid cover for squads behind it.
        let covered = front.iter().any(|f| !f.unit && layer.obscured(f, masks));
        self.alpha(layer.uid, covered, now)
    }

    fn alpha(&mut self, uid: &str, covered: bool, now: f64) -> u8 {
        if covered {
            if let Some(t) = self.last.get_mut(uid) {
                *t = now;
            } else {
                self.last.insert(uid.to_owned(), now);
            }
            return 255;
        }
        let Some(&last) = self.last.get(uid) else {
            return 0;
        };
        let age = now - last;
        if !(0.0..0.48).contains(&age) {
            return 0;
        }
        (255. * ((0.48 - age) / 0.18).min(1.)).round() as u8
    }
}
#[derive(Default)]
pub(super) struct Cache<'a> {
    occlusion: Occlusion,
    masks: HashMap<String, Mask>,
    edges: HashMap<(FrameKey, bool), (Texture<'a>, u64, usize)>,
    bytes: usize,
}

impl<'a> Cache<'a> {
    pub fn capture(&mut self, key: &str, w: u32, rgba: &[u8]) {
        self.occlusion.tower_cover.clear();
        self.masks
            .insert(key.to_owned(), Mask::new(w as usize, rgba));
    }
    pub fn evict(&mut self, key: &str) {
        self.occlusion.tower_cover.clear();
        self.masks.remove(key);
    }

    pub fn draw(
        &mut self,
        layers: &[Layer<'_>],
        canvas: &mut Canvas<Window>,
        creator: &'a TextureCreator<WindowContext>,
        camera: &Camera,
        frame: u64,
        seconds: f64,
    ) -> Result<usize, String> {
        self.occlusion
            .last
            .retain(|_, t| (0.0..0.48).contains(&(seconds - *t)));
        let mut draws = 0;
        for (i, layer) in layers.iter().enumerate() {
            let Some(color) = layer.color else { continue };
            let [left, top, right, bottom] = layer.bounds;
            let (w, h) = (right - left + 2 * PAD, bottom - top + 2 * PAD);
            if w > 640 || h > 640 {
                continue;
            }
            let alpha = self
                .occlusion
                .outline_alpha(layer, &layers[i + 1..], &self.masks, seconds);
            if alpha == 0 {
                continue;
            }
            let key: FrameKey = layer
                .pieces
                .iter()
                .map(|p| (p.texture.to_owned(), p.src, p.rect))
                .collect();
            // The common case still allocates only the usual outer texture.
            let passes = std::iter::once((false, color, alpha)).chain(
                layer
                    .acid
                    .map(|alpha| (true, Color::RGB(202, 255, 45), alpha)),
            );
            let mut key = (key, false);
            for (inside, tint, alpha) in passes {
                key.1 = inside;
                if !self.edges.contains_key(&key) {
                    let size = (w * h * 4) as usize;
                    while self.bytes + size > BUDGET || self.edges.len() >= 256 {
                        let Some(old) = self
                            .edges
                            .iter()
                            .min_by_key(|(_, (_, at, _))| at)
                            .map(|(k, _)| k.clone())
                        else {
                            break;
                        };
                        self.bytes -= self.edges.remove(&old).unwrap().2;
                    }
                    let rgba = layer.raster(&self.masks, w as usize, h as usize, inside);
                    let mut tex = creator
                        .create_texture_static(PixelFormatEnum::RGBA32, w as u32, h as u32)
                        .map_err(|e| e.to_string())?;
                    tex.set_blend_mode(sdl2::render::BlendMode::Blend);
                    tex.set_scale_mode(sdl2::render::ScaleMode::Linear);
                    tex.update(None, &rgba, w as usize * 4)
                        .map_err(|e| e.to_string())?;
                    self.edges.insert(key.clone(), (tex, frame, size));
                    self.bytes += size;
                }
                let (tex, at, _) = self.edges.get_mut(&key).unwrap();
                *at = frame;
                tex.set_color_mod(tint.r, tint.g, tint.b);
                tex.set_alpha_mod(alpha);
                let [x, y] = camera.screen([
                    layer.origin[0] + (left - PAD) as f64,
                    layer.origin[1] + (top - PAD) as f64,
                ]);
                canvas.copy_f(
                    tex,
                    None,
                    Some(FRect::new(
                        x as f32,
                        y as f32,
                        (w as f64 * camera.zoom) as f32,
                        (h as f64 * camera.zoom) as f32,
                    )),
                )?;
                draws += 1;
            }
        }
        Ok(draws)
    }
}

impl super::Art<'_> {
    /// Hit the actual frame, including roofs above the footprint. In particular
    /// neither a soft shadow nor a hole between two tracks owns the pointer.
    pub(crate) fn base_pick(
        &mut self,
        scene: &super::Scene,
        camera: &Camera,
        screen: [f64; 2],
        seconds: f64,
    ) -> Option<usize> {
        let point = camera.world(screen);
        // Home and visiting bases already keep entities in stable depth order.
        let (index, hit) = scene.entities.iter().enumerate().rev().find(|(_, e)| {
            if !scene.entity_in_visible_world(e) {
                return false;
            }
            let p = scene.projection.project(e.x, e.y);
            let x = (point[0] - p[0]).floor() as i32;
            let y = (point[1] - p[1]).floor() as i32;
            let clock = warzone_app_client::animation::idle_time(&e.uid, seconds);
            e.tracks.iter().any(|t| {
                let covers = |s: &warzone_app_client::Sprite| {
                    let piece = Piece {
                        texture: &t.texture,
                        src: s.src,
                        rect: s.rect.map(|v| v.round() as i32),
                    };
                    let [l, top, w, h] = piece.rect;
                    x >= l
                        && x < l + w
                        && y >= top
                        && y < top + h
                        && self
                            .outlines
                            .masks
                            .get(piece.texture)
                            .is_some_and(|mask| piece.contains(mask, x, y))
                };
                if e.archived["fallen"] == true {
                    let (a, b, mix) = warzone_app_client::unit_recovery::loop_frames(t, clock);
                    return (if mix < 0.5 { a } else { b }).iter().any(covers);
                }
                let clock = self.working_playback.clock(scene, e, t, clock);
                t.frame(clock).any(|s| covers(&s))
            })
        })?;
        if hit.is_crystal_field()
            && let Some(harvester) = scene
                .entities
                .iter()
                .position(|e| e.type_id == 1027 && e.x == hit.x && e.y == hit.y)
        {
            return Some(harvester);
        }
        Some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turret_is_revealed_by_roofs_and_still_obscures_squads() {
        let masks = HashMap::from([("sprite".to_string(), Mask::new(8, &[255; 256]))]);
        let mut state = Occlusion::default();
        let mut tower = Layer::new("gun", [0., 0.], false, Some(Color::RED), false);
        tower.turret = true;
        tower.add("sprite", [0, 0, 8, 8], [0., 0., 8., 8.]);
        let mut unit = Layer::new("unit", [0., 0.], true, Some(Color::GREEN), false);
        unit.add("sprite", [0, 0, 8, 8], [0., 0., 8., 8.]);
        assert_eq!(state.outline_alpha(&tower, &[], &masks, 0.), 0);
        assert_eq!(
            state.outline_alpha(&tower, std::slice::from_ref(&unit), &masks, 0.),
            0
        );
        assert_eq!(
            state.outline_alpha(&unit, std::slice::from_ref(&tower), &masks, 0.),
            255
        );
        let mut roof = Layer::new("roof", [0., -2.], false, None, false);
        roof.add("sprite", [0, 0, 8, 8], [0., 0., 8., 8.]);
        assert_eq!(state.outline_alpha(&tower, &[roof], &masks, 0.), 255);
        assert_eq!(state.outline_alpha(&tower, &[], &masks, 0.5), 0);
        tower.selected = true;
        assert_eq!(state.outline_alpha(&tower, &[], &masks, 1.), 0);
    }

    #[test]
    fn turret_requires_strict_majority_of_opaque_body_even_when_selected() {
        let mut pixels = [255; 256];
        for i in 0..8 {
            pixels[i * 32 + 3] = 0;
            pixels[i * 32 + 7 * 4 + 3] = 80;
        }
        let masks = HashMap::from([
            ("tower".to_string(), Mask::new(8, &pixels)),
            ("roof".to_string(), Mask::new(8, &[255; 256])),
            ("shadow".to_string(), Mask::new(8, &[70; 256])),
        ]);
        let mut state = Occlusion::default();
        let mut tower = Layer::new("gun", [5., 8.], false, Some(Color::RED), true);
        tower.turret = true;
        tower.add("tower", [0, 0, 8, 8], [0., 0., 8., 8.]);
        tower.add("tower", [0, 0, 8, 8], [0., 0., 8., 8.]);
        let roof = |x: f64, texture: &'static str| {
            let mut l = Layer::new("roof", [5. + x, 8.], false, None, false);
            l.add(texture, [0, 0, 8, 8], [0., 0., 8., 8.]);
            l
        };
        // Six solid columns. The two left roofs overlap the same three.
        let mut front = [roof(-4., "roof"), roof(-5., "roof"), roof(0., "shadow")];
        assert_eq!(state.outline_alpha(&tower, &front, &masks, 0.), 0);
        front[1] = roof(6., "roof");
        assert_eq!(state.outline_alpha(&tower, &front, &masks, 0.1), 255);
        front[1].origin[0] += 1.;
        assert_eq!(state.outline_alpha(&tower, &front, &masks, 0.2), 0);
        assert_eq!(state.outline_alpha(&tower, &front, &masks, 0.3), 0);
    }

    #[test]
    fn idle_frame_gaps_hold_then_fade_only_the_obscured_squad() {
        let mut state = Occlusion::default();
        assert_eq!(state.alpha("a", true, 4.), 255);
        assert_eq!(state.alpha("b", false, 4.1), 0);
        assert_eq!(state.alpha("a", false, 4.22), 255);
        assert_eq!(state.alpha("a", true, 4.25), 255);
        assert!((120..=135).contains(&state.alpha("a", false, 4.64)));
        assert_eq!(state.alpha("a", false, 4.8), 0);
        assert_eq!(state.alpha("a", false, 0.), 0);
    }
    #[test]
    fn base_hover_hits_scaled_roofs_but_skips_transparent_holes_and_shadows() {
        let mut pixels = [0; 8 * 8 * 4];
        pixels[(2 * 8 + 4) * 4 + 3] = 255;
        pixels[(2 * 8 + 5) * 4 + 3] = 80;
        let mask = Mask::new(8, &pixels);
        let roof = Piece {
            texture: "roof",
            src: [4, 2, 4, 4],
            rect: [-4, -150, 8, 8],
        };
        assert!(roof.contains(&mask, -3, -149));
        assert!(!roof.contains(&mask, -2, -149));
        assert!(!roof.contains(&mask, -4, -148));
        assert!(!roof.contains(&mask, -5, -149));
    }

    #[test]
    fn outlines_follow_visible_pixels_without_shadows_or_internal_edges() {
        let mut pixels = [255; 8 * 8 * 4];
        for px in pixels.chunks_exact_mut(4).take(16) {
            px[3] = 90;
        }
        let mut masks = HashMap::from([("sprite".to_string(), Mask::new(8, &pixels))]);
        let mut unit = Layer::new("unit", [2., 3.], true, None, false);
        for x in [0., 4.] {
            unit.add("sprite", [0, 0, 8, 8], [x, 0., 8., 8.]);
        }
        let mut roof = Layer::new("roof", [3., 3.], false, None, false);
        roof.add("roof", [0, 0, 8, 8], [0., 0., 8., 8.]);
        masks.insert("roof".into(), Mask::new(8, &[0; 256]));
        assert!(!unit.obscured(&roof, &masks));
        masks.insert("roof".into(), Mask::new(8, &pixels));
        assert!(unit.obscured(&roof, &masks));
        roof.origin[0] += 30.;
        assert!(!unit.obscured(&roof, &masks));
        let rgba = unit.raster(&masks, 16, 12, false);
        let alpha = |x: usize, y: usize| rgba[(y * 16 + x) * 4 + 3];
        assert_eq!(alpha(4, 0), 0);
        assert_eq!(alpha(4, 3), 255);
        assert_eq!(alpha(5, 6), 0);
        assert_eq!(alpha(10, 6), 0);
        assert_eq!(alpha(14, 6), 255);
        let acid = unit.raster(&masks, 16, 12, true);
        let glow = |x: usize, y: usize| acid[(y * 16 + x) * 4 + 3];
        assert_eq!(glow(14, 6), 0);
        assert_eq!(glow(4, 3), 0);
        assert_eq!(glow(4, 4), 255);
        assert!(glow(4, 5) > glow(4, 6));
        for (outer, inner) in rgba.chunks_exact(4).zip(acid.chunks_exact(4)) {
            assert!(outer[3] == 0 || inner[3] == 0);
        }
    }
}
