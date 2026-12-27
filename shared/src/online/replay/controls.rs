use crate::{
    Camera, Scene,
    interface::View,
    interface_pvp::{draw, label, raid_button, row_button_text, texture_node},
};
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Previous,
    Play,
    Next,
    Speed,
    Exit,
}

pub struct Controls {
    pub turn: usize,
    pub total: usize,
    pub paused: bool,
    pub speed: u8,
    pub result: Option<bool>,
    pub language: u32,
}

impl Controls {
    fn layout(camera: &Camera) -> (f64, f64, f64) {
        let scale = crate::hud::scale(camera).min(camera.width as f64 / 310.);
        (
            scale,
            camera.width as f64 / scale / 2.,
            camera.height as f64 / scale,
        )
    }

    fn buttons(camera: &Camera) -> [(Control, [f64; 4]); 5] {
        let (_, center, height) = Self::layout(camera);
        [
            (Control::Previous, [center - 147., height - 43., 34., 34.]),
            (Control::Play, [center - 108., height - 43., 78., 34.]),
            (Control::Next, [center - 25., height - 43., 34., 34.]),
            (Control::Speed, [center + 14., height - 43., 50., 34.]),
            (Control::Exit, [center + 69., height - 43., 78., 34.]),
        ]
    }

    pub fn hit(camera: &Camera, x: i32, y: i32) -> Option<Control> {
        let (s, _, _) = Self::layout(camera);
        Self::buttons(camera)
            .into_iter()
            .find_map(|(button, [left, top, w, h])| {
                ((left..left + w).contains(&(x as f64 / s))
                    && (top..top + h).contains(&(y as f64 / s)))
                .then_some(button)
            })
    }

    pub fn overlay(&self, scene: &Scene, camera: &Camera, pressed: Option<Control>) -> View {
        let mut v = View::default();
        let (s, c, _) = Self::layout(camera);
        let text = |ru, en, zh| match self.language {
            0 => en,
            2 => zh,
            _ => ru,
        };
        let mut caption = format!(
            "{} {}/{}",
            text(
                msg!(replay.turn, ru),
                msg!(replay.turn, en),
                msg!(replay.turn, zh)
            ),
            self.turn,
            self.total
        );
        if scene
            .combat
            .as_ref()
            .and_then(|combat| combat.missions.get(crate::online::RAID))
            .and_then(|mission| mission.opponent.as_ref()?.recovery)
            .is_some()
        {
            caption = format!(
                "{} · {caption}",
                text(
                    msg!(pvp.revenge, ru),
                    msg!(pvp.revenge, en),
                    msg!(pvp.revenge, zh)
                )
            );
        }
        let mut header = label(
            "replay_status",
            caption,
            [c - 168., 7., 336., 22.],
            15.,
            0xffffff,
            "center",
        );
        header = crate::interface_pvp::row_name(header, 1.);
        draw(&mut v, header, s, None);
        let speed = format!("{}x", self.speed);
        for (button, [x, top, w, _]) in Self::buttons(camera) {
            let caption = match button {
                Control::Exit => text(
                    msg!(replay.exit, ru),
                    msg!(replay.exit, en),
                    msg!(replay.exit, zh),
                ),
                Control::Previous => text(
                    msg!(render.back, ru),
                    msg!(render.back, en),
                    msg!(render.back, zh),
                ),
                Control::Next => text(
                    msg!(replay.next, ru),
                    msg!(replay.next, en),
                    msg!(replay.next, zh),
                ),
                Control::Speed => &speed,
                Control::Play if self.result.is_some() => text(
                    msg!(replay.restart, ru),
                    msg!(replay.restart, en),
                    msg!(replay.restart, zh),
                ),
                Control::Play if self.paused => text(
                    msg!(replay.play, ru),
                    msg!(replay.play, en),
                    msg!(replay.play, zh),
                ),
                Control::Play => text(
                    msg!(replay.pause, ru),
                    msg!(replay.pause, en),
                    msg!(replay.pause, zh),
                ),
            };
            // Keep the 34-point tap target even on the compact arrows.
            let (y, h) = (top + 2., 30.);
            let exit = button == Control::Exit;
            let border = if exit { 0x6a1e10 } else { 0x374200 };
            let mut bg = raid_button(scene, exit, [x, y, w, h]);
            if pressed == Some(button) {
                bg.parents.push("source_button_pressed".into());
            }
            // Shorten the flat middle, preserving both rounded ends at
            // exactly the same scale on every button.
            for (dx, width, sx, sw) in [
                (0., 7., 0, 15),
                (7., w - 14., 15, 132),
                (w - 7., 7., 147, 15),
            ] {
                bg.rect = [x + dx, y, width, h];
                bg.source = Some([sx, 0, sw, 66]);
                draw(&mut v, bg.clone(), s, None);
            }
            // Reuse the mission goals arrow at its original aspect ratio.
            if matches!(button, Control::Previous | Control::Next)
                && let Some(mut arrow) = texture_node(
                    scene,
                    "replay_control",
                    "assets/bcm_gui_missiongoal_arrowleft.png".into(),
                    [x + (w - 7.) / 2., y + (h - 15.4) / 2., 7., 15.4],
                )
            {
                arrow.flip_x = button == Control::Next;
                draw(&mut v, arrow, s, None);
                continue;
            }
            let name = label(
                "replay_control",
                caption.into(),
                [x, y + (h - 21.) / 2., w, 21.],
                14.,
                0xffffff,
                "center",
            );
            draw(&mut v, row_button_text(name, 1., border), s, None);
        }
        v
    }
}

#[test]
fn replay_controls_use_mission_art_and_tint_only_the_pressed_button() {
    let scene =
        Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let camera = Camera {
        width: 844,
        height: 390,
        x: 0.,
        y: 0.,
        zoom: 1.,
    };
    let mut controls = Controls {
        turn: 1,
        total: 4,
        paused: false,
        speed: 1,
        result: None,
        language: 1,
    };
    for (paused, text) in [(false, "Пауза"), (true, "Играть")] {
        controls.paused = paused;
        for (button, _) in Controls::buttons(&camera) {
            let view = controls.overlay(&scene, &camera, Some(button));
            let pressed: Vec<_> = view
                .draws
                .iter()
                .filter(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
                .collect();
            assert_eq!(pressed.len(), 3);
            assert_eq!(pressed[0].node.source, Some([0, 0, 15, 66]));
            assert_eq!(pressed[2].node.source, Some([147, 0, 15, 66]));
            for part in pressed {
                let [x, y, w, h] = part.node.rect;
                assert!(
                    Controls::hit(&camera, (x + w / 2.) as i32, (y + h / 2.) as i32)
                        == Some(button)
                );
            }
            assert!(view.draws.iter().any(|d| d.node.text == text));
            let arrows: Vec<_> = view
                .draws
                .iter()
                .filter(|d| {
                    d.node
                        .texture
                        .ends_with("bcm_gui_missiongoal_arrowleft.png")
                })
                .map(|d| d.node.flip_x)
                .collect();
            assert_eq!(arrows, [false, true]);
        }
    }
}
