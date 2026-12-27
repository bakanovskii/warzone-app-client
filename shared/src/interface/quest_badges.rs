//! QuestIconRender marks over the existing IPA buttons. Playback stays local to
//! the base HUD and never changes the quest log, save or button hit rectangles.
use super::{Action, Draw, View};
use crate::{Camera, Scene, Track, production::State};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Marks {
    #[serde(rename = "new")]
    unread: Track,
    progress: Track,
}

impl Marks {
    pub(super) fn validate(&self, scene: &Scene) -> Result<(), String> {
        for (track, count) in [(&self.unread, 60), (&self.progress, 24)] {
            let atlas = scene
                .textures
                .get(&track.texture)
                .ok_or("Missing quest mark texture")?;
            if track.fps != 24.
                || track.frames.len() != count
                || track.frames.iter().any(|frame| {
                    let [part] = frame.as_slice() else {
                        return true;
                    };
                    let [x, y, w, h] = part.src;
                    w == 0
                        || h == 0
                        || x.checked_add(w).is_none_or(|r| r > atlas.width)
                        || y.checked_add(h).is_none_or(|b| b > atlas.height)
                        || !part.rect.iter().all(|v| v.is_finite())
                        // Original packs use 1x bitmaps. New packs sample the
                        // vector artwork at 3x with the same logical bounds.
                        || ![1., 3.].iter().any(|density| {
                            part.rect[2..] == [w as f64 / density, h as f64 / density]
                        })
                })
            {
                return Err("Invalid quest mark timeline".into());
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Badge {
    action: Option<Action>,
    ready: bool,
    unread: bool,
    completed: Vec<bool>,
    pending: bool,
    started: Option<f64>,
}

impl Badge {
    fn update(&mut self, completed: Vec<bool>) {
        // QuestManager sets progress on EXERCISE_COMPLETE. Loading a profile
        // or revealing a new quest sets a baseline, never a synthetic event.
        self.pending |= self
            .completed
            .iter()
            .zip(&completed)
            .any(|(&old, &new)| new && !old);
        self.completed = completed;
    }

    fn show(&mut self, seconds: f64) {
        if std::mem::take(&mut self.pending) {
            self.started = Some(seconds);
        }
    }

    fn check_age(&self, seconds: f64) -> Option<f64> {
        let age = seconds - self.started?;
        (0. ..1.).contains(&age).then_some(age)
    }
}

#[derive(Default)]
pub struct Playback {
    revision: Option<(u64, Option<i64>)>,
    badges: BTreeMap<BadgeKey, Badge>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BadgeKey {
    Story(u32),
    Daily(i64),
}

// The Flash mark settles on a long hold. Ease back to the first
// squash over the final two held frames, preserving the 2.5s period.
fn unread_frame(index: usize) -> usize {
    match index {
        58 => 2,
        59 => 1,
        _ => index,
    }
}

impl Playback {
    pub fn observe(&mut self, scene: &Scene, state: &State, seconds: f64, visible: bool) {
        if scene
            .interface
            .as_ref()
            .is_none_or(|c| c.quest_marks.is_none())
        {
            *self = Self::default();
            return;
        }
        // A midnight rollover can replace the active mission without a receipt.
        let key = (state.revision, crate::daily::active_day(state));
        if self.revision.replace(key) != Some(key) {
            let mut old = std::mem::take(&mut self.badges);
            if let Some(task) = crate::daily::current(state) {
                let key = BadgeKey::Daily(task.day);
                let mut badge = old.remove(&key).unwrap_or_default();
                badge.action = Some(Action::Daily);
                badge.unread = crate::daily::show_new(state);
                badge.ready = task.ready();
                badge.update(task.complete().to_vec());
                self.badges.insert(key, badge);
            }
            for (index, q) in state.active_quests(scene).into_iter().enumerate() {
                let key = BadgeKey::Story(q.id);
                let mut badge = old.remove(&key).unwrap_or_default();
                badge.action = Some(Action::Quest(index));
                badge.unread = state.quest_story_new(scene, q.id);
                badge.update(
                    (0..q.exercises.len())
                        .map(|i| state.exercise_progress(scene, q, i).1)
                        .collect(),
                );
                self.badges.insert(key, badge);
            }
        }
        if visible {
            for badge in self.badges.values_mut() {
                badge.show(seconds);
            }
        }
    }

    pub fn draw(&self, view: &mut View, scene: &Scene, camera: &Camera, seconds: f64) {
        if view.modal || self.badges.is_empty() {
            return;
        }
        let Some(marks) = scene
            .interface
            .as_ref()
            .and_then(|c| c.quest_marks.as_ref())
        else {
            return;
        };
        let scale = crate::hud::scale(camera);
        for badge in self.badges.values() {
            let (id, track, time, offset) = if let Some(age) = badge.check_age(seconds) {
                ("quest_progress_mark", &marks.progress, age, 12.)
            } else if badge.ready {
                ("quest_progress_mark", &marks.progress, 23. / 24., 12.)
            } else if badge.unread {
                ("quest_unread_mark", &marks.unread, seconds, 5.)
            } else {
                continue;
            };
            let Some(&(_, [x, y])) = view
                .quest_icons
                .iter()
                .find(|(action, _)| Some(*action) == badge.action)
            else {
                continue;
            };
            // Keep the 70px Flash icon's registration near the lower right
            // while fitting both timelines into the 52px mobile row spacing.
            let size = scale * 0.72;
            let cx = x + 15. * scale;
            let cy = y + offset * scale;
            let frame = (time.max(0.) * track.fps).floor() as usize % track.frames.len();
            let frame = if id == "quest_unread_mark" {
                unread_frame(frame)
            } else {
                frame
            };
            for part in &track.frames[frame] {
                let [dx, dy, width, height] = part.rect;
                let rect = [cx + dx * size, cy + dy * size, width * size, height * size];
                let Some(mut node) =
                    super::primitives::texture_node(scene, id, track.texture.clone(), rect)
                else {
                    continue;
                };
                node.source = Some(part.src);
                view.draws.push(Draw {
                    node,
                    clip: None,
                    progress: 1.,
                    opacity: 255,
                    grayscale: false,
                });
                if cfg!(target_os = "emscripten") {
                    view.draw_direct = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quest_badges_ease_into_the_next_cycle() {
        assert_eq!(
            (57..=61).map(|i| unread_frame(i % 60)).collect::<Vec<_>>(),
            [57, 2, 1, 0, 1]
        );
    }

    #[cfg(feature = "ui")]
    #[test]
    fn daily_badge_preserves_story_actions_and_clears_the_mark_on_read() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, "0".repeat(64)).unwrap();
        state.resources.insert("level".into(), 5);
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 640,
            height: 360,
        };
        let draw = |state: &State| {
            let mut view = View::default();
            crate::interface_windows::quest_badges(&mut view, &scene, state, &camera, true);
            view.hits.into_iter().map(|h| h.action).collect::<Vec<_>>()
        };
        let original = draw(&state);
        let mut badges = Playback::default();
        badges.observe(&scene, &state, 0., true);
        let before = state.revision;
        assert!(crate::daily::roll(&mut state, &scene, 1_900_000_000, true, 1).unwrap());
        let buttons = draw(&state);
        assert_eq!(buttons[0], Action::Daily);
        assert_eq!(&buttons[1..], original);
        assert_eq!(before, state.revision);
        badges.observe(&scene, &state, 0., true);
        let day = crate::daily::current(&state).unwrap().day;
        if scene.interface.as_ref().unwrap().quest_marks.is_some() {
            assert!(badges.badges[&BadgeKey::Daily(day)].unread);
            // During a bottom-panel transition even a disabled quest button
            // must keep its mark in the same frame as the undisturbed HUD.
            let mut reference = View::default();
            crate::interface_windows::quest_badges(&mut reference, &scene, &state, &camera, true);
            let start = reference.draws.len();
            let mut motion = crate::interface_motion::BottomPlayback::default();
            motion.apply("main".into(), 65., &camera, 0., &mut reference);
            for (i, key) in ["item:building", "item:obstacle", "main"]
                .iter()
                .enumerate()
            {
                for tick in 0..24 {
                    let seconds = i as f64 + tick as f64 / 24.;
                    let mut view = reference.clone();
                    motion.apply(key.to_string(), 65., &camera, seconds, &mut view);
                    view.hits.clear();
                    badges.draw(&mut view, &scene, &camera, seconds);
                    let mut control = reference.clone();
                    badges.draw(&mut control, &scene, &camera, seconds);
                    let mark = &view.draws[start].node;
                    assert_eq!(mark.id, "quest_unread_mark");
                    assert_eq!(mark.source, control.draws[start].node.source);
                    assert_eq!(mark.rect, control.draws[start].node.rect);
                }
            }
        }
        let (after, _) = crate::daily::read(&state, day).unwrap();
        assert_eq!(draw(&after), buttons);
        assert!(!crate::daily::show_new(&after));
        badges.observe(&scene, &after, 1., true);
        if !badges.badges.is_empty() {
            assert!(!badges.badges[&BadgeKey::Daily(day)].unread);
        }
    }

    #[cfg(feature = "ui")]
    #[test]
    fn quest_badges_follow_the_localized_button_without_stealing_its_hit() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        if scene.interface.as_ref().unwrap().quest_marks.is_none() {
            return;
        }
        scene.select_language(1).unwrap();
        let mut state = State::seed(&scene, "0".repeat(64)).unwrap();
        let mut badges = Playback::default();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 640,
            height: 360,
        };
        let frame = |badges: &Playback, state: &State, seconds| {
            let mut view = View::default();
            crate::interface_windows::quest_badges(&mut view, &scene, state, &camera, true);
            let hits = view.hits.len();
            let start = view.draws.len();
            badges.draw(&mut view, &scene, &camera, seconds);
            assert_eq!(hits, view.hits.len());
            assert_eq!(view.hits[0].action, Action::Quest(0));
            view.draws.get(start).map(|d| d.node.id.clone())
        };
        badges.observe(&scene, &state, 0., true);
        assert_eq!(
            frame(&badges, &state, 0.).as_deref(),
            Some("quest_unread_mark")
        );
        let prefs = state.systems.as_mut().unwrap();
        prefs.set("QSTMSGNEW-6".into(), 0);
        prefs.set("Q6T1".into(), 99);
        state.revision += 1;
        badges.observe(&scene, &state, 1., true);
        assert_eq!(
            frame(&badges, &state, 1.5).as_deref(),
            Some("quest_progress_mark")
        );
        assert!(frame(&badges, &state, 2.).is_none());
    }

    #[test]
    fn quest_badges_check_only_newly_completed_exercises_once() {
        let mut badge = Badge::default();
        badge.update(vec![true, false, false]);
        badge.show(1.);
        assert_eq!(badge.check_age(1.), None);
        badge.update(vec![true, true, false]);
        // A covering dialog can delay the first frame.
        assert_eq!(badge.check_age(3.), None);
        badge.show(5.);
        assert_eq!(badge.check_age(5.), Some(0.));
        badge.update(vec![true, true, false]);
        badge.show(5.5);
        assert_eq!(badge.check_age(5.5), Some(0.5));
        assert_eq!(badge.check_age(6.), None);
        badge.show(8.);
        assert_eq!(badge.check_age(8.), None);
        badge.update(vec![true, true, true]);
        badge.show(9.);
        assert_eq!(badge.check_age(9.), Some(0.));
    }
}
