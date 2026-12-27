//! Synchronize pointer coordinates, route viewer input and coalesce motion
//! without reordering button edges.
use super::{audio::Audio, base_visit::Visit, replay::Replay, tactical, ui};
use sdl2::event::Event;
use warzone_app_client::{
    Camera, Scene, browser, hud,
    interface::{Action, View},
    mission::Command,
    production::State,
    reward_effects::Playback,
};

/// Canvas resizes can arrive without SDL SizeChanged. Keep *all* cameras in
/// the same coordinate system before a queued gesture can be replayed.
pub(crate) fn sync_viewport(
    canvas: &mut sdl2::render::WindowCanvas,
    zoom_factor: &mut f64,
    camera: &mut Camera,
    controller: Option<&mut tactical::Ui>,
    visit: Option<&mut Visit>,
    replay: Option<&mut Replay>,
    deferred: &mut Deferred,
) -> Result<(), String> {
    browser::update_display_density();
    let next = browser::zoom_factor();
    #[cfg(target_os = "emscripten")]
    let size = browser::drawing_size();
    #[cfg(not(target_os = "emscripten"))]
    let size = canvas.output_size()?;
    #[cfg(target_os = "emscripten")]
    if canvas.window().size() != size {
        canvas
            .window_mut()
            .set_size(size.0, size.1)
            .map_err(|e| e.to_string())?;
    }
    if (camera.width, camera.height) != size {
        deferred.clear();
    }
    for camera in [
        Some(camera),
        controller.map(|ui| &mut ui.camera),
        visit.map(|visit| &mut visit.camera),
        replay.map(|viewer| &mut viewer.camera),
    ]
    .into_iter()
    .flatten()
    {
        if next != *zoom_factor {
            camera.zoom *= next / *zoom_factor;
        }
        (camera.width, camera.height) = size;
    }
    *zoom_factor = next;
    Ok(())
}

/// A guest map or replay owns physical input, never a pending server reply.
pub(crate) fn route_viewer(
    event: Event,
    scene: &Scene,
    visit: &mut Option<Visit>,
    replay: &mut Option<Replay>,
    ui: &mut ui::Ui,
    audio: &mut Option<Audio>,
) -> Option<Event> {
    if let Some(viewer) = replay {
        match viewer.event(event) {
            Ok(None) => return None,
            Ok(Some(control)) => {
                if let Some(audio) = audio {
                    audio.event("ui/button_click");
                }
                if control != warzone_app_client::online::replay::Control::Exit {
                    return None;
                }
            }
            Err(reason) => ui.notice = Some(reason),
        }
        *replay = None;
        ui.cancel_pointer();
    } else if let Some(guest) = visit {
        if !guest.event(scene, event) {
            return None;
        }
        *visit = None;
    } else {
        return Some(event);
    }
    if let Some(audio) = audio {
        audio.event("ui/window_hide");
    }
    None
}

/// Push shortcuts back into the same queue as physical key presses.
pub(crate) fn key_press(window_id: u32, keycode: sdl2::keyboard::Keycode) -> Event {
    Event::KeyDown {
        timestamp: 0,
        window_id,
        keycode: Some(keycode),
        scancode: None,
        keymod: sdl2::keyboard::Mod::NOMOD,
        repeat: false,
    }
}

/// SDL forwards finger drags as mouse motion. Keep the whole coalesced
/// displacement, including when a map pan owns the gesture.
pub fn sweep_rewards(
    rewards: &mut Playback,
    scene: &Scene,
    camera: &Camera,
    event: &Event,
    view: Option<&View>,
    seconds: f64,
) -> bool {
    let Event::MouseMotion {
        x,
        y,
        xrel,
        yrel,
        which,
        mousestate,
        ..
    } = *event
    else {
        return false;
    };
    // The browser sends a synthetic move before each touch-down to update
    // SDL's pointer position. Two separate taps must never form a swipe.
    if (!mousestate.left() && (which == u32::MAX || warzone_app_client::browser::touch_tap()))
        || hud::blocks_point(scene, camera, x, y)
        || view.is_some_and(|v| {
            v.blocks(x, y)
                || !matches!(
                    v.hit(x, y),
                    None | Some(Action::FallingPickup(..) | Action::BonusPickup(_))
                )
        })
    {
        return false;
    }
    let to = [f64::from(x), f64::from(y)];
    let from = [to[0] - f64::from(xrel), to[1] - f64::from(yrel)];
    rewards.sweep(scene, camera, from, to, seconds)
}

/// Gesture thresholds are CSS pixels on the web, not Retina buffer pixels.
pub fn slop(pixels: i32) -> i32 {
    (pixels as f64 * warzone_app_client::browser::display_density()).round() as i32
}
/// SDL reports mouse positions in window units; the renderer can use a larger
/// drawing buffer (DPI, fullscreen, browser canvas resize). Hit targets use it.
#[cfg(any(target_os = "emscripten", test))]
pub fn for_output(mut event: Event, window: (u32, u32), output: (u32, u32)) -> Event {
    let sx = output.0 as f64 / window.0.max(1) as f64;
    let sy = output.1 as f64 / window.1.max(1) as f64;
    let x = |v: i32| (v as f64 * sx).round() as i32;
    let y = |v: i32| (v as f64 * sy).round() as i32;
    match &mut event {
        Event::MouseButtonDown { x: px, y: py, .. } | Event::MouseButtonUp { x: px, y: py, .. } => {
            *px = x(*px);
            *py = y(*py);
        }
        Event::MouseMotion {
            x: px,
            y: py,
            xrel,
            yrel,
            ..
        } => {
            *px = x(*px);
            *py = y(*py);
            *xrel = x(*xrel);
            *yrel = y(*yrel);
        }
        Event::MouseWheel {
            mouse_x, mouse_y, ..
        } => {
            *mouse_x = x(*mouse_x);
            *mouse_y = y(*mouse_y);
        }
        Event::Window {
            win_event: sdl2::event::WindowEvent::SizeChanged(w, h),
            ..
        } => {
            *w = output.0 as i32;
            *h = output.1 as i32;
        }
        _ => {}
    }
    event
}
// A burst of wheel ticks can arrive before a single draw. At the same anchor,
// same-direction zoom factors multiply, so their logarithmic deltas add. Keep
// reversals separate because the first zoom may reach the camera's limit.
fn merge_wheel(last: &mut Event, next: &Event) -> bool {
    let (
        Event::MouseWheel {
            window_id,
            which,
            x: 0,
            y,
            precise_x: 0.,
            precise_y,
            direction,
            mouse_x,
            mouse_y,
            timestamp,
        },
        Event::MouseWheel {
            window_id: w,
            which: source,
            x: 0,
            y: dy,
            precise_x: 0.,
            precise_y: py,
            direction: dir,
            mouse_x: px,
            mouse_y: anchor_y,
            timestamp: time,
        },
    ) = (last, next)
    else {
        return false;
    };
    if *window_id != *w
        || *which != *source
        || *direction != *dir
        || *mouse_x != *px
        || *mouse_y != *anchor_y
        || y.signum() != dy.signum()
        || precise_y.signum() != py.signum()
        || (*precise_y == 0.) != (*py == 0.)
    {
        return false;
    }
    *timestamp = *time;
    *y = y.saturating_add(*dy);
    *precise_y += *py;
    true
}

pub fn coalesce(events: impl Iterator<Item = Event>, cancel_pointer: bool) -> Vec<Event> {
    let mut out = Vec::new();
    let mut run = 0;
    for event in events {
        // A second finger may cancel before the first finger's synthetic down
        // has been drained. Dropping both queued edges prevents an accidental
        // placement/purchase; wheel events still carry the intended pinch.
        if cancel_pointer
            && matches!(
                event,
                Event::MouseButtonDown { .. } | Event::MouseButtonUp { .. }
            )
        {
            continue;
        }
        if let Some(last) = out.last_mut()
            && merge_wheel(last, &event)
        {
            continue;
        }
        if let Event::MouseMotion {
            window_id,
            which,
            x,
            y,
            xrel,
            yrel,
            timestamp,
            mousestate,
        } = event
        {
            if let Some(Event::MouseMotion {
                window_id: previous_window,
                which: previous_mouse,
                ..
            }) = out.last()
            {
                if *previous_window != window_id || *previous_mouse != which {
                    run = 0;
                }
            } else {
                run = 0;
            }
            if run >= 2 {
                if let Some(Event::MouseMotion {
                    x: old_x,
                    y: old_y,
                    xrel: old_dx,
                    yrel: old_dy,
                    timestamp: old_time,
                    mousestate: old_buttons,
                    ..
                }) = out.last_mut()
                {
                    *old_x = x;
                    *old_y = y;
                    *old_dx = old_dx.saturating_add(xrel);
                    *old_dy = old_dy.saturating_add(yrel);
                    *old_time = timestamp;
                    *old_buttons = mousestate;
                }
            } else {
                out.push(Event::MouseMotion {
                    window_id,
                    which,
                    x,
                    y,
                    xrel,
                    yrel,
                    timestamp,
                    mousestate,
                });
                run += 1;
            }
        } else {
            run = 0;
            out.push(event);
        }
    }
    out
}
/// Preserve gestures while a revision-bound request is in flight. Replaying
/// them through the usual hit tests uses the newly acknowledged profile.
#[derive(Default)]
pub struct Deferred {
    events: Vec<Event>,
    overflowed: bool,
}
impl Deferred {
    pub fn pending_battle(
        &mut self,
        event: Event,
        command: &Command,
        controller: &mut tactical::Ui,
        scene: &Scene,
        state: &State,
    ) {
        if !matches!(command, Command::Place(..)) {
            controller.pan_while_waiting(event, scene, state);
            return;
        }
        if self.can_zoom(&event) && controller.zoom_while_placing(&event, scene) {
            return;
        }
        if !self.hold(event) {
            controller.cancel_pointer();
        }
    }

    pub fn can_zoom(&self, event: &Event) -> bool {
        matches!(event, Event::MouseWheel { .. })
            && !self.overflowed
            // A zoom changes which tile is under a queued click or drag.
            && self.events.iter().all(|event| {
                matches!(event, Event::MouseMotion { mousestate, .. } if !mousestate.left())
            })
    }

    pub fn hold(&mut self, event: Event) -> bool {
        if !matches!(
            event,
            Event::MouseButtonDown { .. }
                | Event::MouseButtonUp { .. }
                | Event::MouseMotion { .. }
                | Event::MouseWheel { .. }
                | Event::KeyDown { repeat: false, .. }
        ) {
            return true;
        }
        if self.overflowed {
            return false;
        }
        if self.events.len() >= 256 {
            self.events.clear();
            self.overflowed = true;
            return false;
        }
        self.events.push(event);
        true
    }

    pub fn take(&mut self) -> Vec<Event> {
        self.overflowed = false;
        coalesce(std::mem::take(&mut self.events).into_iter(), false)
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.overflowed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl2::mouse::{MouseButton, MouseState};
    #[test]
    fn shortcut_delivers_one_unmodified_press_to_the_correct_window() {
        use sdl2::keyboard::{Keycode, Mod};
        let Event::KeyDown {
            window_id,
            keycode,
            keymod,
            repeat,
            scancode,
            ..
        } = key_press(7, Keycode::Return)
        else {
            panic!("expected a key press")
        };
        assert_eq!((window_id, keycode), (7, Some(Keycode::Return)));
        assert_eq!(keymod, Mod::NOMOD);
        assert!(scancode.is_none() && !repeat);
    }

    #[test]
    fn browser_mouse_units_match_the_rendered_button_after_fullscreen() {
        let event = Event::MouseButtonUp {
            timestamp: 1,
            window_id: 1,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 980,
            y: 720,
        };
        let Event::MouseButtonUp { x, y, .. } = for_output(event, (1100, 760), (1920, 1080)) else {
            panic!()
        };
        assert_eq!((x, y), (1711, 1023));
        assert!(warzone_app_client::interface::contains(
            [1646., 972., 125., 103.],
            [x as f64, y as f64]
        ));
    }
    #[test]
    fn mouse_flood_preserves_total_pan_button_edges_and_final_pointer() {
        let down = Event::MouseButtonDown {
            timestamp: 0,
            window_id: 1,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 0,
            y: 0,
        };
        let up = Event::MouseButtonUp {
            timestamp: 1001,
            window_id: 1,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 1000,
            y: 2000,
        };
        let motions = (1..=1000).map(|i| Event::MouseMotion {
            timestamp: i as u32,
            window_id: 1,
            which: 0,
            mousestate: MouseState::from_sdl_state(1),
            x: i,
            y: 2 * i,
            xrel: 1,
            yrel: 2,
        });
        let reduced = coalesce(
            std::iter::once(down.clone())
                .chain(motions)
                .chain(std::iter::once(up.clone())),
            false,
        );
        assert_eq!(reduced.len(), 4);
        assert_eq!(reduced[0], down);
        assert_eq!(reduced[3], up);
        let total = reduced.iter().fold([0, 0], |mut sum, e| {
            if let Event::MouseMotion { xrel, yrel, .. } = e {
                sum[0] += xrel;
                sum[1] += yrel;
            }
            sum
        });
        assert_eq!(total, [1000, 2000]);
        assert!(matches!(
            reduced[2],
            Event::MouseMotion {
                x: 1000,
                y: 2000,
                ..
            }
        ));
    }

    #[test]
    fn wheel_bursts_keep_anchors_reversals_and_precise_deltas() {
        let wheel = |mouse_x, y: i32| Event::MouseWheel {
            timestamp: 1,
            window_id: 1,
            which: 0,
            x: 0,
            y,
            direction: sdl2::mouse::MouseWheelDirection::Normal,
            precise_x: 0.,
            precise_y: y as f32 * 0.125,
            mouse_x,
            mouse_y: 120,
        };
        let burst = [
            wheel(5, 1),
            wheel(5, 1),
            wheel(5, -1),
            wheel(6, -1),
            wheel(6, -1),
        ];
        assert_eq!(
            coalesce(burst.into_iter(), false),
            vec![wheel(5, 2), wheel(5, -1), wheel(6, -2)]
        );
    }

    #[test]
    fn pinch_discards_a_queued_tap_but_preserves_zoom() {
        let down = Event::MouseButtonDown {
            timestamp: 0,
            window_id: 1,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 50,
            y: 50,
        };
        let up = Event::MouseButtonUp {
            timestamp: 1,
            window_id: 1,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 50,
            y: 50,
        };
        let wheel = Event::MouseWheel {
            timestamp: 1,
            window_id: 1,
            which: 0,
            x: 0,
            y: 1,
            direction: sdl2::mouse::MouseWheelDirection::Normal,
            precise_x: 0.,
            precise_y: 1.,
            mouse_x: 50,
            mouse_y: 50,
        };
        let events = coalesce([down, wheel.clone(), up].into_iter(), true);
        assert_eq!(events, vec![wheel]);
    }
}
