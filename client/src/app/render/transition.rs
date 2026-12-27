//! Presentation at the boundary between a committed battle and the home map.
use super::{Art, Camera, Canvas, Color, Scene, Window};
use crate::{audio::Audio, tactical};
use warzone_app_client::{interface::View, production::State};

pub(crate) fn prepare_battle(
    controller: &mut tactical::Ui,
    scene: &Scene,
    state: &State,
    mut audio: Option<&mut Audio>,
) -> Result<(), String> {
    controller.sync(scene, state)?;
    if let Some(a) = audio.as_deref_mut() {
        a.sync_presentation(state, controller.result_presentation_ready());
    }
    // Drain both queues even when the audio device is unavailable.
    for cue in controller.take_sounds() {
        if let Some(a) = audio.as_deref_mut() {
            a.unit_event(cue.type_id, cue.event);
        }
    }
    for cue in controller.take_reward_sounds() {
        if let Some(a) = audio.as_deref_mut() {
            a.event(cue);
        }
    }
    Ok(())
}

impl Art<'_> {
    pub fn present_loading(
        &mut self,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        camera: &Camera,
        language: u32,
    ) -> Result<bool, String> {
        let Some(view) = loading_view(scene, camera, language) else {
            return Ok(false);
        };
        canvas.set_draw_color(Color::BLACK);
        canvas.clear();
        self.source_interface(canvas, &view)?;
        canvas.present();
        Ok(true)
    }
}

fn loading_view(scene: &Scene, camera: &Camera, language: u32) -> Option<View> {
    let scale = warzone_app_client::hud::scale(camera);
    let key = if camera.width as f64 / scale > 480. {
        "progressScreen_long"
    } else {
        "progressScreen"
    };
    let root = scene.interface.as_ref()?.symbols.get(key)?;
    let origin = [
        (camera.width as f64 / scale - root.size[0]) * 0.5,
        (camera.height as f64 / scale - root.size[1]) * 0.5,
    ];
    let mut v = View::default();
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
            // aspect ratio. Keep the logo and progress indicator at their original size.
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
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn returning_home_keeps_the_loading_art_centred_and_localized() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        for (width, height, symbol) in [
            (960, 640, "progressScreen"),
            (1920, 1080, "progressScreen_long"),
            (844, 390, "progressScreen_long"),
            (390, 844, "progressScreen"),
        ] {
            let camera = Camera {
                width,
                height,
                x: 0.,
                y: 0.,
                zoom: 1.,
            };
            for (language, logo, hidden) in [(1, "logo_ru", "logo_en"), (2, "logo_en", "logo_ru")] {
                let v = loading_view(&scene, &camera, language).unwrap();
                let has = |p: &str| {
                    v.draws
                        .iter()
                        .any(|d| d.node.parents.iter().any(|n| n == p))
                };
                assert!(has(logo) && !has(hidden));
                let source = &scene.interface.as_ref().unwrap().symbols[symbol];
                let bg = &v.draws[0].node;
                assert_eq!(bg.texture, source.nodes[0].texture);
                let [x, y, w, h] = bg.rect;
                assert!(w >= width as f64 - 0.001 && h >= height as f64 - 0.001);
                assert!((x * 2. + w - width as f64).abs() < 0.001);
                assert!((y * 2. + h - height as f64).abs() < 0.001);
                assert!((w / h - source.size[0] / source.size[1]).abs() < 0.001);
                assert!(
                    v.draws
                        .iter()
                        .any(|d| d.node.id == "bar" && d.progress == 0.)
                );
            }
        }
    }
}
