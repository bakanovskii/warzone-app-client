//! Counter width follows the bounding span of the bar pixels outside the icon,
//! including the first exposed sliver above/below the model. Rendering cache only.
use crate::{Scene, contained_file};
use std::{
    collections::BTreeMap,
    io::BufReader,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Debug)]
struct Alpha {
    width: usize,
    height: usize,
    values: Vec<u8>,
}
impl Alpha {
    fn load(pack: &Path, name: &str) -> Result<Self, String> {
        let mut decoder = png::Decoder::new(BufReader::new(
            std::fs::File::open(contained_file(pack, name)?).map_err(|e| e.to_string())?,
        ));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let mut bytes = vec![0; reader.output_buffer_size().ok_or("Invalid counter PNG")?];
        let info = reader.next_frame(&mut bytes).map_err(|e| e.to_string())?;
        let channels = info.color_type.samples();
        let has_alpha = matches!(
            info.color_type,
            png::ColorType::Rgba | png::ColorType::GrayscaleAlpha
        );
        let values = bytes[..info.buffer_size()]
            .chunks_exact(channels)
            .map(|p| if has_alpha { p[channels - 1] } else { 255 })
            .collect();
        Ok(Self {
            width: info.width as usize,
            height: info.height as usize,
            values,
        })
    }
    fn sample(&self, rect: [f64; 4], x: i32, y: i32) -> u8 {
        let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
        if px < rect[0] || px >= rect[0] + rect[2] || py < rect[1] || py >= rect[1] + rect[3] {
            return 0;
        }
        let u = (px - rect[0]) * self.width as f64 / rect[2] - 0.5;
        let v = (py - rect[1]) * self.height as f64 / rect[3] - 0.5;
        let (ix, iy) = (u.floor() as i32, v.floor() as i32);
        let at = |x: i32, y: i32| {
            self.values[y.clamp(0, self.height as i32 - 1) as usize * self.width
                + x.clamp(0, self.width as i32 - 1) as usize] as f64
        };
        let (fx, fy) = (u - u.floor(), v - v.floor());
        let a = at(ix, iy) * (1. - fx) + at(ix + 1, iy) * fx;
        let b = at(ix, iy + 1) * (1. - fx) + at(ix + 1, iy + 1) * fx;
        (a * (1. - fy) + b * fy).round() as u8
    }
}
#[derive(Debug)]
struct Counter {
    icon: Alpha,
    icon_rect: [f64; 4],
    bar: Alpha,
    bar_rect: [f64; 4],
}
#[derive(Clone, Copy, Debug)]
struct Placement {
    rect: [f64; 4],
    span: (i32, i32),
}
#[derive(Debug)]
struct Spec {
    icon: String,
    icon_rect: [f64; 4],
    bar: String,
    bar_rect: [f64; 4],
}
#[derive(Debug)]
pub(crate) struct Layout {
    pack: PathBuf,
    specs: Vec<Spec>,
    counters: OnceLock<Result<Vec<Counter>, String>>,
    cache: Mutex<BTreeMap<u64, [Placement; 3]>>,
}
fn index(name: &str) -> Option<usize> {
    match name {
        "fuel" => Some(0),
        "iron" => Some(1),
        "army" => Some(2),
        _ => None,
    }
}
impl Counter {
    fn exposed(&self, scale: f64, rect: [f64; 4]) -> (i32, i32) {
        let icon_rect = self.icon_rect.map(|v| v * scale);
        let first = rect[0].floor() as i32;
        let end = (rect[0] + rect[2]).ceil() as i32;
        let top = rect[1].floor() as i32;
        let bottom = (rect[1] + rect[3]).ceil() as i32;
        let open =
            |x, y| self.bar.sample(rect, x, y) >= 64 && self.icon.sample(icon_rect, x, y) == 0;
        let left = (first..end)
            .find(|&x| (top..bottom).any(|y| open(x, y)))
            .unwrap_or(end);
        let right = (first..end)
            .rev()
            .find(|&x| (top..bottom).any(|y| open(x, y)))
            .unwrap_or(left - 1);
        (left, right)
    }
    fn place(&self, scale: f64, target: i32) -> Placement {
        let mut rect = self.bar_rect.map(|v| v * scale);
        // Only the right edge changes; original left edge, height, icon and
        // overlap remain untouched. Quarter-pixel steps preserve antialiasing.
        let mut lo = (rect[0] * 4.).ceil() as i32 + 1;
        let mut hi =
            ((self.icon_rect[0] + self.icon_rect[2]) * scale * 4.).ceil() as i32 + target * 8 + 128;
        while lo < hi {
            let mid = (lo + hi) / 2;
            rect[2] = mid as f64 / 4. - rect[0];
            let (a, b) = self.exposed(scale, rect);
            if b - a + 1 < target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut best = None;
        for edge in lo.saturating_sub(8)..=lo + 8 {
            rect[2] = edge as f64 / 4. - rect[0];
            let span = self.exposed(scale, rect);
            let error = (span.1 - span.0 + 1 - target).abs();
            if best.as_ref().is_none_or(|(old, _)| error < *old) {
                best = Some((error, Placement { rect, span }));
            }
            if error == 0 {
                break;
            }
        }
        best.unwrap().1
    }
}
impl Layout {
    fn positions(&self, scale: f64) -> Option<[Placement; 3]> {
        // Scene loading on the API never needs image pixels. Decode only on
        // first render; no additional assets are required by a headless server.
        let counters = self
            .counters
            .get_or_init(|| {
                let result = self
                    .specs
                    .iter()
                    .map(|s| {
                        Ok(Counter {
                            icon: Alpha::load(&self.pack, &s.icon)?,
                            icon_rect: s.icon_rect,
                            bar: Alpha::load(&self.pack, &s.bar)?,
                            bar_rect: s.bar_rect,
                        })
                    })
                    .collect();
                if let Err(error) = &result {
                    eprintln!("Resource counter masks: {error}");
                }
                result
            })
            .as_ref()
            .ok()?;
        let mut cache = self.cache.lock().unwrap();
        Some(*cache.entry(scale.to_bits()).or_insert_with(|| {
            let rect = counters[1].bar_rect.map(|v| v * scale);
            let span = counters[1].exposed(scale, rect);
            let target = span.1 - span.0 + 1;
            [
                counters[0].place(scale, target),
                Placement { rect, span },
                {
                    let rect = counters[2].bar_rect.map(|v| v * scale);
                    Placement {
                        rect,
                        span: counters[2].exposed(scale, rect),
                    }
                },
            ]
        }))
    }
    pub(crate) fn rect(&self, name: &str, scale: f64) -> Option<[f64; 4]> {
        Some(self.positions(scale)?[index(name)?].rect)
    }
    pub(crate) fn span(&self, name: &str, scale: f64) -> Option<(i32, i32)> {
        Some(self.positions(scale)?[index(name)?].span)
    }
}
pub(crate) fn attach(scene: &mut Scene, pack: &Path) -> Result<(), String> {
    let Some(hud) = &mut scene.hud else {
        return Ok(());
    };
    let mut counters = Vec::new();
    for (name, icon_x) in [("fuel", 358.825), ("iron", 415.6), ("army", 478.)] {
        let Some(bar) = hud
            .nodes
            .iter()
            .find(|n| n.binding == format!("counter:{name}"))
        else {
            eprintln!("Missing resource counter plate: {name}");
            return Ok(());
        };
        let Some(icon) = hud
            .nodes
            .iter()
            .find(|n| n.kind == "image" && n.rect[0] == icon_x && n.rect[1] != 8.5)
        else {
            eprintln!("Missing resource counter icon: {name}");
            return Ok(());
        };
        let mut bar_rect = bar.rect;
        if name == "iron" {
            bar_rect[2] = 40.;
        }
        counters.push(Spec {
            icon: icon.texture.clone(),
            icon_rect: icon.rect,
            bar: bar.texture.clone(),
            bar_rect,
        });
    }
    let layout = Arc::new(Layout {
        pack: pack.to_path_buf(),
        specs: counters,
        counters: OnceLock::new(),
        cache: Mutex::new(BTreeMap::new()),
    });
    for n in &mut hud.nodes {
        if index(n.binding.strip_prefix("counter:").unwrap_or(&n.binding)).is_some() {
            n.counter_layout = Some(layout.clone());
        }
    }
    Ok(())
}
