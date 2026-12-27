//! Replace the local replica only between requests. A recovery can arrive
//! during a mission, while background defence changes wait for an idle base.
use super::{
    base_visit::Visit, editor::Editor, input_events::Deferred, tactical,
    turn::reconcile_deployment_draft, ui,
};
use crate::{Input, energy_notice};
use warzone_app_client::{
    Camera, Scene, browser, mission::Deployment, online::Update, production::State, save::Profile,
};

/// Local interactions and caches tied to the current profile snapshot.
#[derive(Default)]
pub(crate) struct ReplicaView {
    pub visit: Option<Visit>,
    pub deferred: Deferred,
    pub timer_schedule: Option<(u64, Option<i64>)>,
    pub draft: Vec<Deployment>,
    // Older servers acknowledge one deployment edit at a time.
    pub pending_returns: Vec<String>,
    mapped_at: Option<(u64, i64)>,
}

impl ReplicaView {
    /// Keep a selection attached to its object across purchases, timer ticks
    /// and changes in draw order, including a second update before drawing.
    pub fn sync_map(
        &mut self,
        scene: &Scene,
        world: &mut Scene,
        state: &State,
        input: &mut Input,
        now: i64,
    ) -> Result<(), String> {
        if self.mapped_at.is_none_or(|(revision, last)| {
            revision != state.revision
                || (last != now && state.world_visuals_changed(scene, &world.entities, last, now))
        }) {
            let selected = input
                .selected
                .and_then(|i| world.entities.get(i))
                .map(|e| e.uid.clone());
            self.rebuild_map(scene, world, state, input, selected.as_deref(), now)?;
        }
        self.mapped_at = Some((state.revision, now));
        Ok(())
    }

    pub fn rebuild_map(
        &mut self,
        scene: &Scene,
        world: &mut Scene,
        state: &State,
        input: &mut Input,
        selected: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        world.entities = state.world_entities_at(scene, Some(now))?;
        input.selected = selected.and_then(|uid| world.entities.iter().position(|e| e.uid == uid));
        self.mapped_at = Some((state.revision, now));
        Ok(())
    }

    pub fn invalidate_map(&mut self) {
        self.mapped_at = None;
    }

    pub fn change_language(
        &mut self,
        scene: &mut Scene,
        world: &mut Scene,
        previous: u32,
        state: &State,
        input: &mut Input,
        now: i64,
    ) -> Result<(), String> {
        sync_language(scene, world, previous, state.language_id())?;
        *world = scene.clone();
        input.drag = None;
        self.rebuild_map(scene, world, state, input, None, now)
    }
}

/// Startup applies the language before cloning the display world. Its shared
/// catalog is a snapshot of the bindings used for the last translation. A
/// replacement or copy-on-write edit requires reapplying even the same ID.
fn sync_language(
    scene: &mut Scene,
    world: &Scene,
    previous: u32,
    current: u32,
) -> Result<(), String> {
    if previous == current
        && let (Some(source), Some(displayed)) = (&scene.localization, &world.localization)
        && source.same_allocation(displayed)
    {
        return Ok(());
    }
    scene.select_language(current)
}

pub(crate) struct Refresh<'a> {
    pub scene: &'a mut Scene,
    pub world: &'a mut Scene,
    pub profile: &'a mut Profile,
    pub camera: &'a Camera,
    pub input: &'a mut Input,
    pub editor: &'a mut Editor,
    pub ui: &'a mut ui::Ui,
    pub tactical: &'a mut Option<tactical::Ui>,
    pub view: &'a mut ReplicaView,
}

impl Refresh<'_> {
    pub fn poll(&self) -> Option<Update> {
        browser::take_online_recovery().or_else(|| {
            if self.tactical.is_none()
                && self.view.visit.is_none()
                && self.ui.kind.is_none()
                && self.ui.notice.is_none()
                && !self.ui.editing
                && self.input.drag.is_none()
                && self.profile.online()
            {
                browser::take_defence_refresh()
            } else {
                None
            }
        })
    }

    pub fn apply(self, mut update: Update, wall: impl Fn() -> i64) -> Result<(), String> {
        let Self {
            scene,
            world,
            profile,
            camera,
            input,
            editor,
            ui,
            tactical,
            view,
        } = self;
        if let Some(raid) = update.raid.take() {
            warzone_app_client::online::install_raid(scene, raid)?;
        }
        let keep_battle_ui = if update.message == warzone_app_client::systems::INSUFFICIENT_ENERGY {
            update.message = energy_notice(scene);
            let now = update
                .state
                .clock(scene.economy.as_ref().unwrap(), wall())?;
            if let Some(controller) = tactical.as_mut() {
                controller.recover_energy_refill(scene, &profile.state, &mut update.state, now)?
            } else {
                false
            }
        } else {
            false
        };
        update.state.camera = camera.saved_pose();
        update.state.restore_base_selection(
            input
                .selected
                .and_then(|i| world.entities.get(i))
                .map(|e| e.uid.clone()),
        );
        reconcile_deployment_draft(scene, &profile.state, &mut update.state, &mut view.draft);
        let battle_notice = tactical.as_mut().and_then(|controller| {
            controller.take_recovery_notice(&profile.state, &update.state, &update.message)
        });
        let previous = profile.state.language_id();
        profile.commit(scene, update.state)?;
        sync_language(scene, world, previous, profile.state.language_id())?;
        *world = scene.clone();
        let now = profile
            .state
            .clock(scene.economy.as_ref().unwrap(), wall())?;
        view.rebuild_map(
            scene,
            world,
            &profile.state,
            input,
            profile.state.selected.as_deref(),
            now,
        )?;
        view.visit = None;
        view.timer_schedule = None;
        view.pending_returns.clear();
        view.deferred.clear();
        input.drag = None;
        editor.cancel();
        ui.cancel_pointer();
        ui.kind = None;
        // The recovered revision may include a level gained during a timed-out raid.
        // Leave the notification pending until the player returns to the base.
        ui.initialize_receipts(profile.state.revision);
        if !keep_battle_ui {
            *tactical = if profile.state.mission.is_some() && !profile.state.mission_paused() {
                let mut controller =
                    tactical::Ui::new(scene, &profile.state, camera.width, camera.height)?;
                ui.notice = None;
                controller.notice = battle_notice;
                Some(controller)
            } else {
                None
            };
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_os = "emscripten")))]
mod tests {
    use super::*;
    use std::{hint::black_box, time::Instant};
    use warzone_app_client::online;

    #[test]
    fn reconnect_reuses_the_same_text_after_raid_install_but_reloads_edited_catalogs() {
        let (mut scene, _, _, _) = tactical::raid_with_enemy_artillery();
        scene.select_language(1).unwrap();
        let world = scene.clone();
        let mut raid = (*scene.combat.as_ref().unwrap().missions[online::RAID]).clone();
        raid.opponent.as_mut().unwrap().name = "Next opponent".into();
        online::install_raid(&mut scene, raid).unwrap();
        let mut translated = scene.clone();
        translated.select_language(1).unwrap();
        sync_language(&mut scene, &world, 1, 1).unwrap();
        assert!(
            scene
                .upgrades
                .as_ref()
                .unwrap()
                .same_allocation(world.upgrades.as_ref().unwrap())
        );
        // Compare all rendered text, including mission titles and item names,
        // with an unconditional application of the same language.
        let bound_text = |scene: &Scene| {
            let raw = serde_json::to_value(scene).unwrap();
            scene
                .localization
                .as_ref()
                .unwrap()
                .bindings
                .iter()
                .map(|b| raw.pointer(&b.path).unwrap().as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(bound_text(&scene), bound_text(&translated));
        let combat = scene.combat.as_ref().unwrap();
        assert_eq!(
            combat.missions[online::RAID]
                .opponent
                .as_ref()
                .unwrap()
                .name,
            "Next opponent"
        );

        scene
            .localization
            .as_mut()
            .unwrap()
            .catalogs
            .get_mut(&1)
            .unwrap()
            .insert("#upgrade_11000".into(), "Edited".into());
        sync_language(&mut scene, &world, 1, 1).unwrap();
        assert_eq!(
            scene.upgrades.as_ref().unwrap().items[&11000].name,
            "Edited"
        );
        assert_eq!(
            world.upgrades.as_ref().unwrap().items[&11000].name,
            "Походная аптечка"
        );
    }

    #[test]
    #[ignore = "local timing of the language step only, run with --nocapture"]
    fn measure_refresh_language() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        scene.select_language(1).unwrap();
        let mut full = Vec::new();
        for _ in 0..5 {
            let world = scene.clone();
            let start = Instant::now();
            scene.select_language(black_box(1)).unwrap();
            full.push(start.elapsed());
            black_box(world);
        }
        full.sort_unstable();
        let world = scene.clone();
        let start = Instant::now();
        for _ in 0..100_000 {
            sync_language(
                black_box(&mut scene),
                black_box(&world),
                black_box(1),
                black_box(1),
            )
            .unwrap();
        }
        eprintln!(
            "Language step: full median {:?}, unchanged mean {:?}",
            full[2],
            start.elapsed() / 100_000
        );
    }
}
