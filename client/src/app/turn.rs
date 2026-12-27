//! Route the single browser request and apply a battle reply before later input.
use super::{input_events::Deferred, tactical};
use sdl2::event::Event;
use std::time::Instant;
use warzone_app_client::{
    Scene,
    battle::Mission,
    browser::{self, OnlineReply},
    mission::{Command, Deployment},
    online::{self, Operation as Op},
    production::State,
    save::Profile,
};

pub(crate) enum BaseRequest {
    Collect {
        close_panel: bool,
    },
    Settle,
    StartProduction {
        uid: String,
        deselect: bool,
    },
    ProductionTopup,
    Action(Op),
    Layout(warzone_app_client::world::LayoutEdit),
    Keyboard {
        uid: String,
    },
    ClearSelected,
    QuestStory(u32),
    Language,
    Silent,
    Remote(Op),
    #[cfg(target_os = "emscripten")]
    Preferences,
}

// Base operations and battle commands share one browser reply slot. Only
// the matching phase of the frame may consume the pending request.
pub(crate) enum Pending {
    Base(BaseRequest),
    Battle(Command, Instant),
}

type Reply = Result<OnlineReply, String>;

pub(crate) fn poll_base(
    pending: &mut Option<Pending>,
    poll: impl FnOnce() -> Option<Reply>,
) -> Option<(BaseRequest, Reply)> {
    if !matches!(pending, Some(Pending::Base(_))) {
        return None;
    }
    let reply = poll()?;
    let Some(Pending::Base(request)) = pending.take() else {
        unreachable!()
    };
    Some((request, reply))
}

pub(crate) struct Turn {
    pub command: Command,
    pub outcome: Result<Change, String>,
    pub simulation_ms: f64,
}

// The opponent snapshot belongs to exactly one successful turn, even if a
// new command is issued while handling another input event in the same frame.
pub(crate) struct Change {
    state: State,
    message: String,
    incremental: bool,
    raid: Option<Mission>,
}

impl Change {
    pub fn local((state, message): (State, String)) -> Self {
        Self {
            state,
            message,
            incremental: false,
            raid: None,
        }
    }

    fn online(current: &State, mut reply: OnlineReply) -> Result<Self, String> {
        let raid = reply.update.raid.take();
        let (state, message) = Profile::receive_online(current, reply.update)
            .ok_or(msg!(game.action_unavailable, ru))?;
        Ok(Self {
            state,
            message,
            raid,
            incremental: reply.incremental,
        })
    }

    // Only the active controller owns a local placement draft and camera.
    pub fn commit(
        mut self,
        scene: &mut Scene,
        profile: &mut Profile,
        active: Option<(&tactical::Ui, &mut Vec<Deployment>)>,
    ) -> Result<(String, bool), String> {
        if let Some((controller, draft)) = active {
            reconcile_deployment_draft(scene, &profile.state, &mut self.state, draft);
            if self.raid.is_none() {
                controller.save_camera(&mut self.state);
            }
        }
        if let Some(raid) = self.raid {
            online::install_raid(scene, raid)?;
        }
        if self.incremental {
            profile.commit_online_delta(scene, self.state)?;
        } else {
            profile.commit(scene, self.state)?;
        }
        Ok((self.message, self.incremental))
    }
}

pub(crate) enum FrameEvent {
    Reply(Box<Turn>),
    Recovery(Box<online::Update>),
    Input(Event),
}

/// Re-run hit tests against the accepted state. A rejected operation invalidates
/// earlier gestures. Install any recovery after displaying the rejection and
/// before dispatching fresh controls, which already use the recovered revision.
pub(crate) fn frame_events<F, R>(
    pending: &mut Option<Pending>,
    deferred: &mut Deferred,
    current: &State,
    fresh: Vec<Event>,
    poll: F,
    recover: R,
) -> impl Iterator<Item = FrameEvent> + use<F, R>
where
    F: FnOnce() -> Option<Reply>,
    R: FnOnce() -> Option<online::Update>,
{
    let mut recovery = None;
    let reply = if matches!(pending, Some(Pending::Battle(..))) {
        poll().map(|reply| {
            let Some(Pending::Battle(command, started)) = pending.take() else {
                unreachable!()
            };
            let outcome = reply.and_then(|reply| Change::online(current, reply));
            if outcome.is_err() {
                deferred.clear();
                recovery = recover().map(|update| FrameEvent::Recovery(Box::new(update)));
            }
            FrameEvent::Reply(Box::new(Turn {
                command,
                outcome,
                simulation_ms: started.elapsed().as_secs_f64() * 1000.,
            }))
        })
    } else {
        None
    };
    let replay = if pending.is_none() {
        deferred.take()
    } else {
        Vec::new()
    };
    reply
        .into_iter()
        .chain(recovery)
        .chain(replay.into_iter().chain(fresh).map(FrameEvent::Input))
}

// The online replica holds the server board without local placements. Every
// replacement (including audio/timer settings) must rebuild the same preview
// and rebind sessionStorage to the newly acknowledged revision.
pub(crate) fn reconcile_deployment_draft(
    scene: &Scene,
    previous: &State,
    next: &mut State,
    draft: &mut Vec<Deployment>,
) {
    if draft.is_empty() {
        return;
    }
    let same_session = previous
        .mission
        .as_ref()
        .zip(next.mission.as_ref())
        .is_some_and(|(old, new)| old.same_attempt(new));
    if !same_session || next.edit_deployment(scene, draft).is_err() {
        draft.clear();
    }
    browser::save_deployment_draft(next.mission.as_ref().map(|m| m.id.as_str()), draft);
}

// Only player placements carry a profile ID. Scripted allies and defenders
// must stay on the board when the deployment is reset.
pub(crate) fn deployment_returns(state: &State) -> Vec<String> {
    state
        .mission
        .iter()
        .filter(|s| {
            s.battle.phase == "placement"
                && s.battle.tutorial.is_none()
                && s.battle.result.is_none()
        })
        .flat_map(|s| &s.battle.units)
        .filter(|u| u.own && u.profile.is_some())
        .map(|u| u.uid.clone())
        .collect()
}

pub(crate) fn reset_deployment_draft(
    scene: &Scene,
    state: &mut State,
    draft: &mut Vec<Deployment>,
) -> Result<(), String> {
    // Replace the draft even at MAX_DEPLOYMENT_EDITS. Appending undo entries
    // would leave the player unable to place another squad.
    let edits = deployment_returns(state)
        .into_iter()
        .map(Deployment::Unplace)
        .collect::<Vec<_>>();
    state.edit_deployment(scene, &edits)?;
    draft.clear();
    browser::save_deployment_draft(None, &[]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn state() -> State {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        State::seed(&scene, "turn".into()).unwrap()
    }

    fn reply(state: State, changed: bool) -> OnlineReply {
        OnlineReply {
            incremental: true,
            update: online::Update {
                revision: 12,
                now_ms: 0,
                changed,
                state,
                message: String::from("accepted"),
                visuals: vec![],
                raid: None,
                defences: vec![],
                standings: vec![],
                friends: None,
                visit: None,
                replay: None,
                award: None,
            },
        }
    }

    fn press(x: i32) -> Event {
        Event::MouseButtonDown {
            timestamp: 0,
            window_id: 0,
            which: 0,
            mouse_btn: sdl2::mouse::MouseButton::Left,
            clicks: 1,
            x,
            y: 1,
        }
    }

    #[test]
    fn only_the_owner_polls_a_reply_and_a_wait_keeps_the_gesture() {
        let current = state();
        let mut pending = Some(Pending::Base(BaseRequest::Settle));
        let mut held = Deferred::default();
        assert!(held.hold(press(1)));
        assert!(poll_base(&mut pending, || None).is_none());
        let events = frame_events(
            &mut pending,
            &mut held,
            &current,
            vec![],
            || panic!("wrong poller"),
            || panic!("unexpected recovery"),
        );
        assert_eq!(events.count(), 0);
        let (request, _) =
            poll_base(&mut pending, || Some(Ok(reply(current.clone(), false)))).unwrap();
        assert!(matches!(request, BaseRequest::Settle));
        assert!(pending.is_none());
        let mut events = frame_events(
            &mut pending,
            &mut held,
            &current,
            vec![],
            || panic!("duplicate poll"),
            || panic!("unexpected recovery"),
        );
        assert!(matches!(
            events.next(),
            Some(FrameEvent::Input(Event::MouseButtonDown { x: 1, .. }))
        ));
        assert!(events.next().is_none());
    }

    #[test]
    fn battle_reply_precedes_queued_gestures_then_new_input() {
        let mut current = state();
        let reply = reply(current.clone(), true);
        current.camera = [12., 15., 0.75];
        let mut pending = Some(Pending::Battle(
            Command::Place([1, 2], 2001),
            Instant::now(),
        ));
        let mut held = Deferred::default();
        assert!(held.hold(press(1)));
        assert!(poll_base(&mut pending, || panic!("wrong poller")).is_none());
        assert_eq!(
            frame_events(&mut pending, &mut held, &current, vec![], || None, || None).count(),
            0
        );
        let mut events = frame_events(
            &mut pending,
            &mut held,
            &current,
            vec![press(2)],
            || Some(Ok(reply)),
            || panic!("unexpected recovery"),
        );
        assert!(pending.is_none());
        let Some(FrameEvent::Reply(turn)) = events.next() else {
            panic!("missing reply")
        };
        assert!(matches!(turn.command, Command::Place([1, 2], 2001)));
        let change = turn.outcome.unwrap();
        assert!(change.incremental);
        assert_eq!(change.state.camera, current.camera);
        assert_eq!(change.message, "accepted");
        for x in [1, 2] {
            assert!(
                matches!(events.next(), Some(FrameEvent::Input(Event::MouseButtonDown {x: px, ..})) if px == x)
            );
        }
        assert!(events.next().is_none());
        assert!(held.take().is_empty());
    }

    #[test]
    fn error_or_missing_change_discards_stale_input_but_keeps_current_events() {
        let current = state();
        for reply in [Err("rejected".into()), Ok(reply(current.clone(), false))] {
            let mut pending = Some(Pending::Battle(Command::Start, Instant::now()));
            let mut held = Deferred::default();
            assert!(held.hold(press(1)));
            let mut events = frame_events(
                &mut pending,
                &mut held,
                &current,
                vec![press(2)],
                || Some(reply),
                || None,
            );
            assert!(
                matches!(events.next(), Some(FrameEvent::Reply(turn)) if turn.outcome.is_err())
            );
            assert!(matches!(
                events.next(),
                Some(FrameEvent::Input(Event::MouseButtonDown { x: 2, .. }))
            ));
            assert!(events.next().is_none());
            assert!(held.take().is_empty());
            assert!(pending.is_none());
        }
    }

    #[cfg(not(target_os = "emscripten"))]
    #[test]
    fn lost_raid_exit_reconciles_the_profile_before_audio_and_its_reply() {
        use crate::{Input, app::refresh::Refresh, editor::Editor, ui};
        use sdl2::keyboard::{Keycode, Mod};
        use warzone_app_client::{Camera, save::digest};

        let (mut scene, raid, cell, _) = tactical::raid_with_enemy_artillery();
        let pack = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let seed = digest(&std::fs::read(pack.join("scene.json")).unwrap());
        let root = std::env::temp_dir().join(format!("warzone-turn-exit-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut profile = Profile::open(&root, &scene, &seed, true).unwrap();
        scene.select_language(profile.state.language_id()).unwrap();
        let camera = Camera {
            x: profile.state.camera[0],
            y: profile.state.camera[1],
            zoom: profile.state.camera[2],
            width: 960,
            height: 640,
        };
        let mut world = scene.clone();
        for command in [Command::Return, Command::CancelPlacement] {
            let home = profile.state.clone();
            profile.state.mission.clone_from(&raid.mission);
            let mut controller = Some(tactical::Ui::new(&scene, &profile.state, 960, 640).unwrap());
            let mut view = crate::app::refresh::ReplicaView::default();
            view.draft.push(Deployment::Place(cell, 2001));
            view.pending_returns.push("stale".into());
            view.timer_schedule = Some((0, None));
            let mut pending = Some(Pending::Battle(command, Instant::now()));
            assert!(view.deferred.hold(press(1)));
            let shortcut = Event::KeyDown {
                timestamp: 0,
                window_id: 0,
                keycode: Some(Keycode::F6),
                scancode: None,
                keymod: Mod::NOMOD,
                repeat: false,
            };
            let mut events = frame_events(
                &mut pending,
                &mut view.deferred,
                &profile.state,
                vec![shortcut, press(2)],
                || Some(Err("lost reply".into())),
                || Some(reply(home, true).update),
            );
            assert!(
                matches!(events.next(), Some(FrameEvent::Reply(turn)) if turn.outcome.is_err())
            );
            let Some(FrameEvent::Recovery(update)) = events.next() else {
                panic!("recovery must precede the next input");
            };
            Refresh {
                scene: &mut scene,
                world: &mut world,
                profile: &mut profile,
                camera: &camera,
                input: &mut Input::default(),
                editor: &mut Editor::default(),
                ui: &mut ui::Ui::default(),
                tactical: &mut controller,
                view: &mut view,
            }
            .apply(*update, || 1_800_000_000)
            .unwrap();
            assert!(
                controller.is_none() && profile.state.mission.is_none() && view.draft.is_empty()
            );
            assert!(view.pending_returns.is_empty() && view.timer_schedule.is_none());
            assert!(view.deferred.take().is_empty());
            assert!(matches!(
                events.next(),
                Some(FrameEvent::Input(Event::KeyDown {
                    keycode: Some(Keycode::F6),
                    ..
                }))
            ));
            let before = profile.state.audio_enabled("playMusic");
            let (audio, _) = profile.state.toggle_audio(&scene, "playMusic").unwrap();
            Change::online(&profile.state, reply(audio, true))
                .unwrap()
                .commit(
                    &mut scene,
                    &mut profile,
                    controller.as_ref().map(|ui| (ui, &mut view.draft)),
                )
                .unwrap();
            assert_ne!(before, profile.state.audio_enabled("playMusic"));
            assert!(
                controller.is_none() && profile.state.mission.is_none() && view.draft.is_empty()
            );
            assert!(matches!(
                events.next(),
                Some(FrameEvent::Input(Event::MouseButtonDown { x: 2, .. }))
            ));
            assert!(events.next().is_none() && pending.is_none());
        }
        drop(profile);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(not(target_os = "emscripten"))]
    #[test]
    fn profile_refresh_rebinds_selection_and_drops_stale_gestures() {
        use crate::{Input, app::refresh::Refresh, editor::Editor, ui};
        use warzone_app_client::{Camera, save::digest};

        let pack = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let seed = digest(&std::fs::read(pack.join("scene.json")).unwrap());
        let root =
            std::env::temp_dir().join(format!("warzone-turn-refresh-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut profile = Profile::open(&root, &scene, &seed, true).unwrap();
        scene.select_language(profile.state.language_id()).unwrap();
        let upgrades = scene.upgrades.as_ref().unwrap().clone();
        let update = reply(profile.state.clone(), true).update;
        // Refresh reads wall-clock seconds. A saved action already includes
        // the game's epoch offset, which State::clock applies on input.
        let wall = 1_800_000_000;
        let camera = Camera {
            x: profile.state.camera[0] + 1.,
            y: profile.state.camera[1],
            zoom: profile.state.camera[2],
            width: 960,
            height: 640,
        };
        let mut world = scene.clone();
        world.entities = profile.state.world_entities(&scene).unwrap();
        let original = world
            .entities
            .iter()
            .position(|e| e.type_id == 1000)
            .unwrap();
        let uid = world.entities[original].uid.clone();
        let selected = (original + 1) % world.entities.len();
        world.entities.swap(selected, original);
        let mut input = Input {
            selected: Some(selected),
            drag: Some((20, 30, true)),
            ..Default::default()
        };
        let mut ui = ui::Ui::default();
        ui.kind = Some(ui::Kind::Inventory);
        let mut editor = Editor::default();
        editor.inventory_unit = Some(2001);
        let mut tactical = None;
        let mut view = crate::app::refresh::ReplicaView::default();
        view.draft.push(Deployment::Place([1, 1], 2001));
        view.pending_returns.push("stale".into());
        view.timer_schedule = Some((0, None));
        assert!(view.deferred.hold(press(3)));
        let base =
            online::BaseVisit::snapshot(&scene, &profile.state, "Guest".into(), wall).unwrap();
        view.visit = Some(crate::app::base_visit::Visit::new(&scene, base, &camera, true).unwrap());
        let route =
            |view: &mut crate::app::refresh::ReplicaView, scene: &Scene, ui: &mut ui::Ui| {
                crate::app::input_events::route_viewer(
                    press(2),
                    scene,
                    &mut view.visit,
                    &mut None,
                    ui,
                    &mut None,
                )
            };
        assert!(route(&mut view, &scene, &mut ui).is_none());
        assert!(view.visit.is_some());
        Refresh {
            scene: &mut scene,
            world: &mut world,
            profile: &mut profile,
            camera: &camera,
            input: &mut input,
            editor: &mut editor,
            ui: &mut ui,
            tactical: &mut tactical,
            view: &mut view,
        }
        .apply(update, || wall)
        .unwrap();
        assert_eq!(profile.state.camera, camera.saved_pose());
        assert_eq!(profile.state.selected.as_ref(), Some(&uid));
        assert_eq!(world.entities[input.selected.unwrap()].uid, uid);
        assert!(view.draft.is_empty() && input.drag.is_none());
        assert!(view.visit.is_none() && view.pending_returns.is_empty());
        assert!(route(&mut view, &scene, &mut ui).is_some());
        assert!(view.timer_schedule.is_none() && view.deferred.take().is_empty());
        assert!(editor.inventory_unit.is_none() && ui.kind.is_none() && tactical.is_none());
        assert!(upgrades.same_allocation(world.upgrades.as_ref().unwrap()));
        for (language, name) in [(0, "Medi-Kit"), (2, "医疗箱"), (1, "Походная аптечка")]
        {
            let (changed, _) = profile.state.set_language(&scene, language).unwrap();
            Refresh {
                scene: &mut scene,
                world: &mut world,
                profile: &mut profile,
                camera: &camera,
                input: &mut input,
                editor: &mut editor,
                ui: &mut ui,
                tactical: &mut tactical,
                view: &mut view,
            }
            .apply(reply(changed, true).update, || wall)
            .unwrap();
            assert_eq!(profile.state.language_id(), language);
            assert_eq!(world.upgrades.as_ref().unwrap().items[&11000].name, name);
            assert_eq!(world.entities[input.selected.unwrap()].uid, uid);
        }
        drop(profile);
        std::fs::remove_dir_all(root).unwrap();
    }
}
