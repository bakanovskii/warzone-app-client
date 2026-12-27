//! Static terrain draws and the full-size ground texture. Particle effects
//! still run after this pass, including on a cache hit.
use super::*;
use warzone_app_client::TerrainLayer;

pub(super) const BUDGET: u64 = 32 * 1024 * 1024;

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

fn ground_details(scene: &Scene) -> &TerrainLayer {
    if let Some(details) = &scene.campaign_ground {
        return details;
    }
    &scene.ground_details
}

struct Layers {
    terrain: TerrainLayer,
    details: TerrainLayer,
    split: Option<usize>,
}
impl Layers {
    fn capture(scene: &Scene) -> Self {
        Self {
            terrain: scene.terrain.clone(),
            details: ground_details(scene).clone(),
            split: scene.ground_detail_layer,
        }
    }

    fn matches(&self, scene: &Scene) -> bool {
        self.split == scene.ground_detail_layer
            && self.terrain.same_allocation(&scene.terrain)
            && self.details.same_allocation(ground_details(scene))
    }
}

pub(super) struct GroundCache<'a> {
    winter: bool,
    size: (u32, u32),
    camera: [u64; 3],
    texture: Texture<'a>,
    layers: Layers,
    draws: usize,
}

impl GroundCache<'_> {
    pub(super) fn bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * 4
    }
}
#[derive(Default)]
pub(super) struct GroundCamera {
    last: Option<([u64; 3], (u32, u32))>,
}
impl GroundCamera {
    fn stationary(&mut self, pose: [u64; 3], size: (u32, u32)) -> bool {
        let current = (pose, size);
        self.last.replace(current) == Some(current)
    }
}

impl Art<'_> {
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
    pub(super) fn cached_ground(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        camera: &Camera,
        tactical: bool,
        winter: bool,
    ) -> Result<usize, String> {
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
        let cached = self
            .ground
            .take()
            .filter(|old| old.size == size && old.winter == winter);
        let mut cached = if let Some(mut old) = cached {
            if old.layers.matches(scene) {
                if old.camera == pose {
                    canvas.copy(&old.texture, None, None)?;
                    let draws = old.draws;
                    self.ground_hits += 1;
                    self.ground = Some(old);
                    return Ok(draws);
                }
            } else {
                old.layers = Layers::capture(scene);
            }
            old
        } else {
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
            GroundCache {
                winter,
                size,
                camera: pose,
                texture,
                layers: Layers::capture(scene),
                draws: 0,
            }
        };
        let mut rendered = Ok(0);
        let clip = canvas.clip_rect();
        source_clip(canvas, None)?;
        let draw = canvas.with_texture_canvas(&mut cached.texture, |target| {
            rendered = self.direct_ground(target, scene, camera, winter);
        });
        source_clip(canvas, clip)?;
        draw.map_err(|e| e.to_string())?;
        let draws = rendered?;
        cached.camera = pose;
        cached.draws = draws;
        self.ground_misses += 1;
        canvas.copy(&cached.texture, None, None)?;
        self.ground = Some(cached);
        Ok(draws)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn retained_tiles_detach_on_edits_and_track_the_active_detail_layer() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let layers = Layers::capture(&scene);
        let mut view = scene.clone();
        assert!(layers.matches(&view));
        let original = scene.terrain[0].rect;
        view.terrain[0].rect[1] += 1.0;
        assert!(!layers.matches(&view));
        assert_eq!(scene.terrain[0].rect, original);
        view.terrain = scene.terrain.clone();
        assert!(layers.matches(&view));
        view.ground_detail_layer = None;
        assert!(!layers.matches(&view));
        view.ground_detail_layer = scene.ground_detail_layer;
        view.campaign_ground = Some(TerrainLayer::default());
        assert!(!layers.matches(&view));
        let campaign = Layers::capture(&view);
        view.ground_details.clear();
        assert!(campaign.matches(&view));
        view.campaign_ground
            .as_mut()
            .unwrap()
            .push(scene.terrain[0].clone());
        assert!(!campaign.matches(&view));
        assert!(layers.matches(&scene));
    }

    #[test]
    fn terrain_still_serializes_as_a_plain_sprite_array() {
        let json = r#"[{"texture":"tile","src":[0,1,7,9],"rect":[1.0,2.0,3.0,4.0]}]"#;
        let layer: TerrainLayer = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&layer).unwrap(), json);
    }
}
