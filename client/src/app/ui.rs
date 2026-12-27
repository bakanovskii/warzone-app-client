//! Shared desktop overlays. All mutations remain in the native state model.
use crate::render::{PanelView, modal_layout};
use sdl2::{event::Event, keyboard::Keycode, mouse::MouseButton, rect::Point};
use warzone_app_client::{
    Camera, Scene,
    expansions::Payment as LandPayment,
    interface::production_dialogs::{self, Confirmation},
    production::{State, resource_name},
    production_speedup::Quote as SpeedupQuote,
    systems::Exercise,
    unit_recovery,
};
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Achievements,
    // Keep browser pointer trace IDs stable after moving rank out of modal windows.
    Leagues = 2,
    LeaguesHelp,
    Energy,
    Land,
    Quests,
    Daily,
    Inventory,
    Shop,
    Construction,
    Sell,
    Missions,
    Pvp,
    Defences,
    Friends,
    Settings,
    Production,
    ResourceProduction,
    ResourceSpeedup,
    Research,
    Upgrades,
    Mid,
    Hospital,
}

struct CapacityTarget {
    building: u32,
    offer: bool,
    partial: Option<warzone_app_client::capacity::PartialCollection>,
}

struct MissionPan {
    from: [f64; 2],
    started: f64,
    open_briefing: bool,
}

struct Guide {
    started_revision: u64,
    menu_only: bool,
    entry: Option<warzone_app_client::quest_navigation::Entry>,
    aligned_stage: String,
    shop_category_done: bool,
    stage: String,
    shown_game: i64,
    outside_taps: u32,
    outside_press: bool,
    pointer_start: Option<[i32; 2]>,
    motion: Option<warzone_app_client::quest_navigation::CameraMotion>,
    since: f64,
    quest: u32,
    index: usize,
    route: warzone_app_client::quest_navigation::Route,
    uid: Option<String>,
}
#[derive(Default)]
pub struct Ui {
    pub online: bool,
    guide: Option<Guide>,
    land_id: Option<u32>,
    land_shortfall: bool,
    pub kind: Option<Kind>,
    rank_open: bool,
    pub index: usize,
    shop_tab: u32,
    inventory_tab: Option<u8>,
    inventory_page: usize,
    league_index: usize,
    leagues_from_profile: bool,
    pub standings: Vec<warzone_app_client::online::Standing>,
    pub defences: Vec<warzone_app_client::online::Defence>,
    pub friends: warzone_app_client::online::FriendList,
    pressed: Option<u8>,
    pub sell_uid: Option<String>,
    pub selection: Option<String>,
    pub editing: bool,
    #[cfg(not(target_os = "emscripten"))]
    pub preview_drag_geometry: Option<([f64; 2], [f64; 2])>,
    button_taps: u64,
    quest_completion_sounds: u64,
    #[cfg(ok_hud_preview)]
    quest_finish: Option<(u32, f64)>,
    quest_marks: warzone_app_client::interface::quest_badges::Playback,
    observed_level: Option<i64>,
    pending_level: Option<i64>,
    level_up: Option<i64>,
    pending_award: Option<warzone_app_client::online::LeagueNotice>,
    league_award: Option<warzone_app_client::online::LeagueNotice>,
    pub award_error: bool,
    award_sound: bool,
    observed_ready: Option<std::collections::BTreeSet<u32>>,
    pending_completions: std::collections::BTreeSet<u32>,
    pub placement_only: bool,
    training_intro: Option<(warzone_app_client::production::ProductionSource, u32)>,
    training_intro_seen: bool,
    native_press: Option<warzone_app_client::interface::Action>,
    marker_press: Option<[i32; 2]>,
    press_feedback: warzone_app_client::interface::PressFeedback,
    native_pointer: [f64; 2],
    scroll: f64,
    scroll_maximum: Option<f64>,
    scroll_seconds: f64,
    scroll_velocity: f64,
    scroll_page_target: Option<f64>,
    scroll_sample: Option<(std::time::Instant, f64)>,
    scroll_kind: Option<Kind>,
    scroll_drag: Option<(i32, f64)>,
    lang_popup: bool,
    pub notice: Option<String>,
    purchase_receipt: Option<warzone_app_client::interface_shop::Receipt>,
    speedup_payment: Option<(String, SpeedupQuote)>,
    cancel_confirmation: Option<warzone_app_client::production_cancel::Quote>,
    production_prompt_since: f64,
    land_payment: Option<LandConfirmation>,
    capacity_target: Option<CapacityTarget>,
    build_shortfall: Option<u32>,
    pub production_shortfall: Option<warzone_app_client::production::Command>,
    recipe_access: Option<(String, u32)>,
    pub now: i64,
    pub animation_seconds: f64,
    marker_motion: warzone_app_client::world_markers::Playback,
    clearing_motion: warzone_app_client::obstacles::Playback,
    reward_motion: warzone_app_client::reward_effects::Playback,
    story_motion: warzone_app_client::interface_story::Playback,
    animate_bottom: bool,
    bottom_motion: std::cell::RefCell<warzone_app_client::interface_motion::BottomPlayback>,
    research_detail: bool,
    upgrade_unit: Option<u32>,
    upgrade_detail: Option<u32>,
    upgrade_info: bool,
    material_info: Option<u32>,
    material_payment: Option<(u32, i64)>,
    unit_payment: Option<UnitPayment>,
    truce_payment: Option<u32>,
    viewport_scale: f64,
    mission_briefing: bool,
    mission_offset: Option<[f64; 2]>,
    mission_pan: Option<MissionPan>,
    mission_drag: Option<(i32, i32, [f64; 2])>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct LandConfirmation {
    id: u32,
    payment: LandPayment,
    coins: i64,
    cash: i64,
}
enum UnitPayment {
    Recovery(String),
    Shortfall(String, warzone_app_client::construction::Shortfall),
    Discard(String),
}
pub enum EventResult {
    MapDrag([i32; 2]),
    BuildingTopup,
    ProductionTopup(warzone_app_client::production::Command),
    ClaimAchievement(u32, usize),
    QuestStoryOpen(u32),
    QuestStoryNext,
    BonusPickup(u32),
    ClearObstacle(String),
    QuestGuide(u32, usize),
    BuyLand(u32, LandPayment),
    Pass,
    Consumed,
    Claim(u32),
    ReadDaily(i64),
    ClaimDaily(i64),
    Buy(u32),
    RecoverUnit(String, Option<i64>),
    RecoverFromTraining(String),
    DiscardWound(String),
    PlanBuilding(u32),
    Sell(String),
    SaleCancelled,
    OpenMission(String),
    FindOpponent,
    Revenge(i64),
    Replay(i64),
    PvpStatus,
    LeagueStandings,
    VisitBase(String),
    DefenceHistory,
    FriendsList,
    OpenFriendsBot,
    LeagueAwardSeen(i64),
    ToggleAudio(String),
    OpenSupport,
    SetLanguage(u32),
    Key(Keycode),
    Notice(String),
    Production(usize),
    UnlockShop(u32),
    BuyMaterial(u32),
    BankClaim(u32),
    BuyResearch(String, u32),
    ResearchUnlock(String, u32),
    RecipeUnlock(String, u32),
    Truce(u32, bool),
    UseEnergyCan(u32),
    PlaceInventoryUnit(u32),
    ResourceSpeedup(String),
    ProcessCancel(warzone_app_client::production_cancel::Command),
    ObjectPrimary(String),
    ObjectSelect(String),
    ObjectCollect(warzone_app_client::production::Command),
    CollectWithLoss(warzone_app_client::capacity::PartialCollection),
    ObjectFinish(String),
    ObjectRepair(String),
    ObjectResearchCollect(warzone_app_client::production::Command),
    ObjectWorkshopCollect(warzone_app_client::production::Command),
    ObjectTraining(warzone_app_client::production::ProductionSource, u32),
    UpgradeApply(warzone_app_client::production::Command),
    BuyUpgrade(String, u32),
    AcademyResearch(String, u32),
}
/// Keep the patient selected beneath the hospital window. Only the legacy
/// treatment UI needs to select the training facility instead.
pub fn recovery_target<'a>(scene: &Scene, state: &'a State, uid: &'a str) -> Option<&'a str> {
    if !unit_recovery::hospital_enabled(scene) {
        return state.recovery_facility(uid);
    }
    state.unit_recovery_timer(uid).map(|_| uid)
}

impl Ui {
    #[cfg(target_os = "emscripten")]
    pub fn gift_visible(&self) -> bool {
        self.league_award.as_ref().is_some_and(|n| n.new_year)
    }

    pub fn open_hospital(&mut self) {
        self.kind = Some(Kind::Hospital);
        self.reset_dialog_scroll();
    }

    pub fn reset_dialog_scroll(&mut self) {
        self.scroll = 0.;
        self.scroll_velocity = 0.;
        self.scroll_drag = None;
    }

    pub fn select_current_league(&mut self, state: &State) {
        self.league_index = warzone_app_client::interface_leagues::current(state);
    }

    pub fn begin_sale(&mut self, uid: String) {
        self.selection = Some(uid.clone());
        self.sell_uid = Some(uid);
        self.kind = Some(Kind::Sell);
        self.guide = None;
        self.notice = None;
        self.recipe_access = None;
        self.native_press = None;
        self.scroll_drag = None;
        self.pressed = None;
    }
    pub fn begin_wound_discard(&mut self, uid: String) {
        self.unit_payment = Some(UnitPayment::Discard(uid));
        self.notice = None;
    }
    fn cancel_sale(&mut self) -> EventResult {
        self.kind = None;
        self.sell_uid = None;
        self.selection = None;
        self.guide = None;
        self.native_press = None;
        EventResult::SaleCancelled
    }
    fn confirm_sale(&mut self, scene: &Scene, state: &State) -> EventResult {
        let Some(uid) = self.sell_uid.as_deref() else {
            return EventResult::Consumed;
        };
        if let Err(text) = state.sale_quote(scene, uid) {
            return EventResult::Notice(text);
        }
        let uid = self.sell_uid.take().unwrap();
        self.kind = None;
        self.selection = None;
        self.guide = None;
        self.native_press = None;
        EventResult::Sell(uid)
    }
    fn next_mission(scene: &Scene, state: &State) -> usize {
        if state.mission_paused()
            && let Some(index) = state.mission.as_ref().and_then(|m| {
                scene.combat.as_ref().and_then(|c| {
                    c.campaign_names()
                        .position(|name| name == &m.battle.mission)
                })
            })
        {
            return index;
        }
        scene
            .combat
            .as_ref()
            .and_then(|c| {
                c.campaign()
                    .enumerate()
                    .find(|(_, m)| {
                        !state
                            .systems
                            .as_ref()
                            .is_some_and(|p| p.flag(&format!("Mission-{}", m.mission_id)))
                            && state.mission_access(scene, &m.mission).is_ok()
                    })
                    .map(|(index, _)| index)
            })
            .unwrap_or(0)
    }
    fn reset_upgrade_scroll(&mut self) {
        self.scroll = 0.;
        self.scroll_maximum = None;
        self.scroll_velocity = 0.;
        self.scroll_page_target = None;
        self.scroll_sample = None;
        self.scroll_drag = None;
    }
    fn close_upgrades(&mut self) {
        if self.upgrade_detail.take().is_some() {
            self.upgrade_info = false;
        } else if self.upgrade_unit.take().is_some() {
            self.reset_upgrade_scroll();
        } else {
            self.kind = None;
        }
    }
    pub fn upgrade_bought(&mut self) {
        self.upgrade_detail = None;
        self.upgrade_info = false;
    }
    pub fn academy_research(&mut self, scene: &Scene, state: &State, uid: String, unit: u32) {
        // The academy, factory and training ground share this shortcut. Locked
        // units need the overview so the player can see their prerequisites.
        let active = state.entities[&uid]["productionType"].as_u64().unwrap_or(0);
        let choice = warzone_app_client::interface_windows::RESEARCH_ORDER
            .iter()
            .position(|id| {
                scene
                    .research
                    .as_ref()
                    .and_then(|c| c.items.get(id))
                    .is_some_and(|r| {
                        r.unit == unit
                            && (active == u64::from(r.id)
                                || (active == 0 && state.research_access(scene, r).is_ok()))
                    })
            });
        self.selection = Some(uid);
        self.kind = Some(Kind::Research);
        self.research_detail = choice.is_some();
        self.index = choice.unwrap_or(0);
    }
    /// SceneMain.onTouch: a busy building opens immediately; an idle building
    /// first selects, then opens on the next tap. Opening never sends a command.
    pub fn open_selected_window(
        &mut self,
        scene: &Scene,
        state: &State,
        uid: &str,
        busy_only: bool,
    ) -> bool {
        if self.kind.is_some()
            || self.editing
            || self.notice.is_some()
            || state.gathering(uid)
            || state.repair_pending(scene, uid)
        {
            return false;
        }
        let Some(e) = state.entities.get(uid) else {
            return false;
        };
        if matches!(e["type"].as_u64(), Some(1026 | 1028)) {
            return false;
        }
        let hospital = unit_recovery::hospital_enabled(scene);
        let patient = hospital && state.unit_recovery_timer(uid).is_some();
        if patient && state.hospital_uid().is_some() {
            self.selection = Some(uid.to_owned());
            self.open_hospital();
            return true;
        }
        if !patient
            && !scene
                .world
                .as_ref()
                .and_then(|c| c.catalog.get(&(e["type"].as_u64()? as u32)))
                .is_some_and(|e| e.kind == "buildings")
        {
            return false;
        }
        let active = scene
            .economy
            .as_ref()
            .and_then(|c| self.now.checked_sub(c.time_shift))
            .is_some_and(|wall| state.production_speedup_quote(scene, uid, wall).is_ok());
        let kind = if active {
            Kind::ResourceSpeedup
        } else if hospital
            && e["type"] == unit_recovery::HOSPITAL
            && state.hospital_uid() == Some(uid)
        {
            if busy_only && !state.facility_busy(scene, unit_recovery::HOSPITAL, self.now) {
                return false;
            }
            Kind::Hospital
        } else if e["type"] == warzone_app_client::truce::MID && state.mid_uid(scene) == Some(uid) {
            if busy_only && !state.facility_busy(scene, warzone_app_client::truce::MID, self.now) {
                return false;
            }
            Kind::Mid
        } else {
            if busy_only
                || e["productionType"].as_i64() != Some(0)
                || state.construction_pending(scene, uid)
            {
                return false;
            }
            if e["type"] == warzone_app_client::tuning::facility::ACADEMY
                && scene.upgrades.is_some()
            {
                Kind::Upgrades
            } else if e["type"] == warzone_app_client::tuning::facility::RESEARCH_CENTER
                && state.research_command(scene, uid, 0).is_some()
            {
                Kind::Research
            } else if state.workshop_choice(scene, uid, 0).is_some() {
                Kind::Production
            } else if scene
                .economy
                .as_ref()
                .is_some_and(|c| state.command(c, uid, 0).is_some())
            {
                Kind::ResourceProduction
            } else {
                return false;
            }
        };
        self.selection = Some(uid.to_owned());
        self.kind = Some(kind);
        self.scroll = 0.;
        if kind == Kind::Upgrades {
            self.upgrade_unit = None;
            self.upgrade_detail = None;
            self.reset_upgrade_scroll();
        }
        self.index = 0;
        self.research_detail = false;
        true
    }
    pub fn update_time_ms(&mut self, scene: &Scene, state: &State, now_ms: i64) {
        if self.kind.is_some()
            || self.notice.is_some()
            || self.editing
            || self.level_up.is_some()
            || self.league_award.is_some()
            || state.mission.is_some()
        {
            self.rank_open = false;
        }
        let elapsed = (self.animation_seconds - self.scroll_seconds).max(0.);
        self.scroll_seconds = self.animation_seconds;
        if self.scroll_kind != self.kind {
            self.scroll_maximum = None;
            self.scroll_velocity = 0.;
            self.scroll_page_target = None;
            self.scroll_sample = None;
            self.scroll_kind = self.kind;
        }
        // ShopDialog disables UIScrollView scrolling during its item guide.
        // Its explicit centered contentOffset may exceed the normal last page.
        let guided_shop = self.guide.as_ref().is_some_and(|g| {
            g.shop_category_done
                && g.uid.is_none()
                && matches!(
                    g.route,
                    warzone_app_client::quest_navigation::Route::Building { .. }
                )
        }) && matches!(self.kind, Some(Kind::Construction | Kind::Shop));
        if self.kind == Some(Kind::LeaguesHelp) {
            if self.scroll_drag.is_none()
                && let Some(target) = self.scroll_page_target
            {
                self.scroll =
                    target + (self.scroll - target) * (-16. * elapsed.clamp(0., 0.1)).exp();
                if (self.scroll - target).abs() < 0.1 * self.viewport_scale.max(1.) {
                    self.scroll = target;
                    self.scroll_page_target = None;
                }
            }
        } else if self.scroll_drag.is_none()
            && !guided_shop
            && let Some(maximum) = self.scroll_maximum
        {
            self.scroll = warzone_app_client::scroll_motion::coast(
                self.scroll,
                &mut self.scroll_velocity,
                maximum,
                elapsed,
            );
        }
        self.story_motion
            .observe(scene, state, true, self.animation_seconds);
        let now = now_ms / 1000;
        if self.kind == Some(Kind::Daily) && warzone_app_client::daily::current(state).is_none() {
            self.kind = None;
        }
        self.reward_motion
            .update(scene, state, self.animation_seconds);
        let level = warzone_app_client::interface_levelup::level(state);
        if self
            .observed_level
            .replace(level)
            .is_some_and(|old| level > old)
        {
            self.pending_level = Some(level);
        }
        if self.level_up.is_none()
            && self.league_award.is_none()
            && self.pending_level.is_some()
            && state.mission.is_none()
            && !self.editing
            && self.guide.is_none()
            && state.quest_story().ok().flatten().is_none()
        {
            self.level_up = self.pending_level.take();
            self.scroll = 0.;
            self.native_press = None;
        }

        if self.online
            && let Some(award) = warzone_app_client::browser::take_award()
            && self
                .league_award
                .as_ref()
                .is_none_or(|visible| visible.id != award.id)
        {
            self.pending_award = Some(award);
        }
        if self.league_award.is_none()
            && self.pending_award.is_some()
            && self.level_up.is_none()
            && state.mission.is_none()
            && !self.editing
            && self.guide.is_none()
            && state.quest_story().ok().flatten().is_none()
        {
            self.league_award = self.pending_award.take();
            self.award_error = false;
            self.award_sound = true;
            self.scroll_drag = None;
            self.native_press = None;
        }

        let ready: std::collections::BTreeSet<_> = state
            .active_quests(scene)
            .into_iter()
            .filter(|q| state.quest_ready(scene, q))
            .map(|q| q.id)
            .collect();
        if let Some(before) = self.observed_ready.replace(ready.clone()) {
            self.pending_completions
                .extend(ready.difference(&before).copied());
        }
        self.pending_completions.retain(|q| ready.contains(q));
        if self.kind == Some(Kind::Quests)
            && let Some(q) = state.active_quests(scene).get(self.index)
            && self.pending_completions.remove(&q.id)
        {
            self.quest_completion_sounds += 1;
        }
        if state.mission.is_none()
            && state.quest_story().ok().flatten().is_none()
            && !self.editing
            && self.guide.is_none()
            && self.notice.is_none()
            && self.kind.is_none()
            && self.level_up.is_none()
            && self.league_award.is_none()
            && let Some(q) = self.pending_completions.pop_first()
        {
            self.index = state
                .active_quests(scene)
                .iter()
                .position(|v| v.id == q)
                .unwrap_or(0);
            self.kind = Some(Kind::Quests);
            self.quest_completion_sounds += 1;
        }
        if let Some(p) = state.quest_story().ok().flatten() {
            self.kind = Some(Kind::Quests);
            self.index = state
                .active_quests(scene)
                .iter()
                .position(|q| q.id == p.quest)
                .unwrap_or(0);
        }
        #[cfg(ok_hud_preview)]
        {
            // Start the completion artwork on reveal, including a manual
            // reopening. The quest itself still waits for the player's claim.
            let current = if self.kind == Some(Kind::Quests)
                && state.quest_story().ok().flatten().is_none()
                && !ready.is_empty()
            {
                let active = state.active_quests(scene);
                active
                    .get(self.index % active.len().max(1))
                    .map(|q| q.id)
                    .filter(|id| ready.contains(id))
            } else {
                None
            };
            if self.quest_finish.map(|(id, _)| id) != current {
                self.quest_finish = current.map(|id| (id, self.animation_seconds));
            }
        }
        self.now = now;
        if self.kind == Some(Kind::Energy) && state.energy(scene, now) >= state.max_energy(scene) {
            self.kind = None;
            self.native_press = None;
        }
        // A mini-tutorial is one source command path, not the whole objective.
        // Retain the opening revision/UID so an older receipt or another
        // producer cannot finish this particular guidance session.
        if self.guide.as_ref().is_some_and(|g| {
            state.actions.iter().any(|a| {
                a.sequence > g.started_revision
                    && warzone_app_client::quest_navigation::finishes(&g.route, g.uid.as_deref(), a)
            })
        }) {
            self.guide = None;
        }
        if let Some(g) = &mut self.guide {
            let stage = format!(
                "{:?}:{:?}:{}:{:?}:{:?}:{}:{}",
                self.kind,
                self.selection,
                self.editing,
                self.upgrade_unit,
                self.upgrade_detail,
                self.research_detail,
                self.mission_briefing
            );
            if g.stage != stage {
                g.stage = stage;
                g.since = self.animation_seconds;
                g.shown_game = self.now;
                g.outside_taps = 0;
                g.outside_press = false;
                g.pointer_start = None;
            }
            if let Some(route) =
                warzone_app_client::quest_navigation::route(scene, state, g.quest, g.index)
            {
                // Source builds its PrepareTo* step list once at entry. A
                // missing producer becomes a full construction guide; buying
                // its unfinished archive must not silently switch that same
                // guide back to production/research before construction ends.
                let route = if matches!(
                    g.route,
                    warzone_app_client::quest_navigation::Route::Building { .. }
                ) && !matches!(
                    route,
                    warzone_app_client::quest_navigation::Route::Building { .. }
                ) {
                    g.route.clone()
                } else {
                    route
                };
                // Keep the chosen expansion when the source exercise means any
                // area; all producer/object targets are live, including after buy.
                if !matches!(
                    route,
                    warzone_app_client::quest_navigation::Route::Expansion(0)
                        | warzone_app_client::quest_navigation::Route::Speedup
                ) {
                    let (next_route, next_uid) =
                        warzone_app_client::quest_navigation::target(scene, state, route);
                    if next_route != g.route || next_uid != g.uid {
                        g.since = self.animation_seconds;
                    }
                    (g.route, g.uid) = (next_route, next_uid);
                }
            } else {
                self.guide = None;
            }
        }
        let panel_open = self.kind.is_some()
            || self.notice.is_some()
            || self.level_up.is_some()
            || self.league_award.is_some()
            || self.training_intro.is_some()
            || self.speedup_payment.is_some()
            || self.cancel_confirmation.is_some()
            || self.land_payment.is_some()
            || self.material_payment.is_some()
            || self.truce_payment.is_some()
            || self.unit_payment.is_some()
            || self.production_shortfall.is_some()
            || self.recipe_access.is_some()
            || self.build_shortfall.is_some()
            || state.quest_story().ok().flatten().is_some();
        if panel_open {
            self.reward_motion
                .collect_production(self.animation_seconds);
        }
        self.quest_marks.observe(
            scene,
            state,
            self.animation_seconds,
            !panel_open && !self.editing && state.mission.is_none(),
        );
        self.marker_motion
            .update_ms(scene, state, now_ms, self.animation_seconds);
        if self.kind == Some(Kind::ResourceSpeedup) {
            self.refresh_order(scene, state);
        }
    }
    pub fn world_markers(
        &self,
        scene: &Scene,
        state: &State,
        camera: &Camera,
    ) -> warzone_app_client::interface::View {
        // A producer's timer can completely cover a small squad at the
        // centre of the map. Keep the land boundary during squad placement.
        if self.editing && self.placement_only {
            let mut view = Default::default();
            warzone_app_client::interface_land::boundary(&mut view, scene, state, camera);
            return view;
        }
        let inspected = self.selection.as_deref();
        let mut view = warzone_app_client::world_markers::build_selected(
            scene,
            state,
            camera,
            self.now,
            Some(&self.marker_motion),
            self.animation_seconds,
            inspected,
        );
        warzone_app_client::obstacles::effects(
            &mut view,
            scene,
            state,
            camera,
            self.now,
            self.animation_seconds,
            Some(&self.clearing_motion),
        );
        if self.kind.is_none()
            && !self.editing
            && let Some(uid) = inspected
        {
            warzone_app_client::interface_unit_health::base(&mut view, scene, state, camera, uid);
        }
        self.press_feedback
            .highlight(&mut view, self.native_press, self.native_pointer);
        warzone_app_client::interface_land::boundary(&mut view, scene, state, camera);
        self.reward_motion
            .draw(&mut view, scene, state, camera, self.animation_seconds);
        if !self.editing {
            warzone_app_client::interface_land::markers(&mut view, scene, state, camera);
        } else {
            view.hits.clear();
        }
        view
    }
    pub fn initialize_level(&mut self, state: &State) {
        self.observed_level = Some(warzone_app_client::interface_levelup::level(state));
    }
    pub fn initialize_receipts(&mut self, revision: u64) {
        self.reward_motion.initialize(revision);
    }
    pub fn prepare_reward_camera(&mut self, scene: &Scene, camera: &Camera) {
        self.reward_motion.prepare_camera(scene, camera);
    }
    pub fn take_reward_request(&mut self, state: &State) -> Option<u32> {
        self.reward_motion.take_request(state)
    }
    pub fn sweep_rewards(
        &mut self,
        event: &Event,
        scene: &Scene,
        camera: &Camera,
        view: Option<&warzone_app_client::interface::View>,
    ) {
        if self.kind.is_none()
            && !self.editing
            && self.notice.is_none()
            && self.level_up.is_none()
            && self.league_award.is_none()
        {
            crate::input_events::sweep_rewards(
                &mut self.reward_motion,
                scene,
                camera,
                event,
                view,
                self.animation_seconds,
            );
        }
    }
    pub fn take_reward_sounds(&mut self) -> Vec<&'static str> {
        self.reward_motion.take_sounds()
    }
    pub fn story_input_ready(&self) -> bool {
        self.story_motion.input_ready(self.animation_seconds)
    }
    /// Real application enables kinematics; pure layout callers can inspect a
    /// settled source view without constructing a clock or mutating a profile.
    pub fn owns_native_pointer(&self) -> bool {
        self.native_press.is_some() || self.scroll_drag.is_some() || self.mission_drag.is_some()
    }
    pub fn take_button_taps(&mut self) -> u64 {
        std::mem::take(&mut self.button_taps)
    }
    pub fn take_award_sound(&mut self) -> bool {
        std::mem::take(&mut self.award_sound)
    }

    pub fn dismiss_award(&mut self) {
        self.league_award = None;
        self.native_press = None;
        self.scroll_drag = None;
        self.scroll_velocity = 0.;
    }

    pub fn take_quest_completion_sounds(&mut self) -> u64 {
        std::mem::take(&mut self.quest_completion_sounds)
    }
    pub fn begin_training_instruction(
        &mut self,
        state: &State,
        source: &warzone_app_client::production::ProductionSource,
        id: u32,
    ) -> bool {
        let first = state.systems.as_ref().is_some_and(|s| {
            ["FirstUnitPlacing", "FirstUnitPlacingDialog"]
                .into_iter()
                .all(|k| {
                    s.preferences
                        .get(k)
                        .is_none_or(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0))
                })
        });
        if !self.training_intro_seen
            && first
            && id <= 2020
            && !state.actions.iter().any(|a| a.kind == "unit_train")
        {
            self.training_intro = Some((source.clone(), id));
            self.training_intro_seen = true;
            self.kind = None;
            true
        } else {
            false
        }
    }
    pub fn enable_bottom_motion(&mut self) {
        self.animate_bottom = true;
    }
    pub fn cancel_pointer(&mut self) {
        self.press_feedback.clear();
        self.native_press = None;
        self.marker_press = None;
        self.pressed = None;
        self.scroll_drag = None;
        self.mission_drag = None;
    }
    #[cfg(not(target_os = "emscripten"))]
    pub fn bottom_input_ready(&self) -> bool {
        !self.animate_bottom || !self.bottom_motion.borrow().active(self.animation_seconds)
    }
    pub fn reward_hud_values(
        &self,
        scene: &Scene,
        state: &State,
        wall: i64,
    ) -> warzone_app_client::hud::Values {
        let mut values = self.reward_motion.hud_values(scene, state, wall);
        values.pressed = self
            .press_feedback
            .active(self.native_press, self.native_pointer);
        values
    }

    pub fn source_report(
        &self,
        scene: &Scene,
        state: &State,
        camera: &Camera,
    ) -> Option<serde_json::Value> {
        let v = self.original_view(scene, state, camera)?;
        let markers = self.world_markers(scene, state, camera);
        let mut report = serde_json::json!({"story_key":warzone_app_client::quest_story::current(scene,state).map(|p|p.0),"story_modal":state.quest_story().ok().flatten().is_some(),"screen":format!("{:?}",self.kind),"league_selected":if self.kind==Some(Kind::Leagues){Some(self.league_index)}else{None},"leagues_help_page":if self.kind==Some(Kind::LeaguesHelp){Some(warzone_app_client::interface_leagues::page(scene,camera,self.scroll)+1)}else{None},"draws":v.draws.len(),"hit_targets":v.hits.len(),"scroll":self.scroll,"scroll_max":v.scroll_max,"source_geometry":true,"quest_guide":self.guide.as_ref().map(|g|serde_json::json!({"quest":g.quest,"exercise":g.index,"route":format!("{:?}",g.route),"uid":g.uid,"scrolling":g.motion.is_some(),"outside_taps":g.outside_taps})),"guide_cancel_visible":v.hits.iter().any(|h|h.action==warzone_app_client::interface::Action::TutorialCancel),"guide_focus":v.draws.iter().filter(|d|d.node.id=="source_quest_focus").map(|d|serde_json::json!({"rect":d.node.rect,"kind":d.node.kind})).collect::<Vec<_>>(),"guide_arrows":v.draws.iter().filter(|d|d.node.id=="source_tutorial_arrow").count(),"world_marker_ids":markers.draws.iter().map(|d|&d.node.id).collect::<Vec<_>>(),"world_marker_texts":markers.draws.iter().filter(|d|d.node.kind=="text").map(|d|serde_json::json!({"id":d.node.id,"text":d.node.text})).collect::<Vec<_>>(),"ready_marker_targets":markers.hits.len(),"notice":self.notice.is_some(),"recipe_access_prompt":self.recipe_access.is_some(),"campaign_briefing":self.mission_briefing,"campaign_offset":self.mission_offset,"research_detail":self.research_detail,"upgrade_unit":self.upgrade_unit,"upgrade_detail":self.upgrade_detail,"upgrade_info":self.upgrade_info,"speedup_bindings":v.draws.iter().filter(|d|["timer_txt","buyprice_txt","name_txt","value_txt"].contains(&d.node.id.as_str())).map(|d|serde_json::json!({"id":d.node.id,"text":d.node.text})).collect::<Vec<_>>(),"contract_bindings":v.draws.iter().filter(|d|["name0_txt","time0_txt","res0_txt","produce0_txt","caption_txt"].contains(&d.node.id.as_str())).map(|d|serde_json::json!({"id":d.node.id,"text":d.node.text})).collect::<Vec<_>>(),"purchase_bindings":v.draws.iter().filter(|d|["unlockprice_txt","unlock1_txt","item_price_txt","count_txt"].contains(&d.node.id.as_str())).map(|d|serde_json::json!({"id":d.node.id,"text":d.node.text,"parents":d.node.parents})).collect::<Vec<_>>(),"title_bindings":v.draws.iter().filter(|d|["caption_txt","header_txt"].contains(&d.node.id.as_str())).map(|d|serde_json::json!({"id":d.node.id,"text":d.node.text})).collect::<Vec<_>>()});
        report["bank_bindings"]=serde_json::json!(v.draws.iter().filter(|d|d.node.parents.iter().any(|p|p.starts_with("bank_offer_"))&&d.node.kind=="text").map(|d|serde_json::json!({"id":d.node.id,"text":d.node.text,"rect":d.node.rect,"color":d.node.color,"parents":d.node.parents})).collect::<Vec<_>>());

        report["level_up"] = self.level_up.into();
        report["review104_bindings"]=serde_json::to_value(v.draws.iter().filter(|d|["gcBtn_txt","description_txt","researchtime_txt","startresearch_hint","energy_max_txt"].contains(&d.node.id.as_str())).map(|d|serde_json::json!({"id":d.node.id,"text":d.node.text,"rect":d.node.rect,"font_size":d.node.font_size})).collect::<Vec<_>>()).ok()?;
        report["levelup_texts"] = serde_json::to_value(
            v.draws
                .iter()
                .filter(|d| {
                    [
                        "level_txt",
                        "level_up_txt",
                        "energy_max_txt",
                        "nameItem_txt",
                    ]
                    .contains(&d.node.id.as_str())
                })
                .map(|d| (&d.node.id, &d.node.text))
                .collect::<Vec<_>>(),
        )
        .ok()?;
        Some(report)
    }
    pub fn original_view(
        &self,
        scene: &Scene,
        state: &State,
        camera: &Camera,
    ) -> Option<warzone_app_client::interface::View> {
        self.original_view_with_markers(scene, state, camera, None)
    }
    /// The frame renderer already needs these exact markers for drawing. Reuse
    /// their hit regions instead of building every tooltip a second time.
    pub fn original_view_with_markers(
        &self,
        scene: &Scene,
        state: &State,
        camera: &Camera,
        markers: Option<&warzone_app_client::interface::View>,
    ) -> Option<warzone_app_client::interface::View> {
        use warzone_app_client::interface::Screen;
        let screen = match self.kind {
            Some(Kind::Inventory) => Some(Screen::Inventory),
            Some(Kind::Settings) => Some(Screen::Settings),
            _ => None,
        };
        let mut view = if self.kind == Some(Kind::Inventory) {
            use warzone_app_client::interface::inventory;
            inventory::build_page(
                scene,
                state,
                camera,
                self.inventory_tab
                    .unwrap_or_else(|| inventory::initial(state)),
                self.inventory_page,
            )
        } else {
            warzone_app_client::interface::build(
                scene,
                state,
                camera,
                screen,
                if self.placement_only {
                    None
                } else {
                    self.selection.as_deref()
                },
                self.editing,
                self.lang_popup,
            )?
        };
        if self.kind.is_none() && !view.modal {
            warzone_app_client::interface_energy::charge_button(
                &mut view, scene, camera, state, self.now,
            );
        }
        warzone_app_client::interface_mission_resume::update_countdown(&mut view, state, self.now);
        if self.kind == Some(Kind::Achievements) {
            warzone_app_client::interface_achievements::build(
                &mut view,
                scene,
                state,
                camera,
                self.scroll,
            );
        }
        if self.animate_bottom && self.kind != Some(Kind::Inventory) {
            let scale = warzone_app_client::hud::scale(camera);
            let (key, travel) = if self.kind == Some(Kind::Achievements) {
                (
                    "achievements".to_string(),
                    (scene.interface.as_ref()?.symbols["achievements"].size[1] - 84.) * scale,
                )
            } else {
                match screen {
                    Some(Screen::Settings) => (
                        "settings".to_string(),
                        scene.interface.as_ref()?.symbols["settings"].size[1] * scale,
                    ),
                    Some(Screen::Inventory) => (
                        "inventory".to_string(),
                        scene.interface.as_ref()?.symbols["inventory"].size[1] * scale,
                    ),
                    None => (
                        if self.editing {
                            "edit".into()
                        } else {
                            self.selection
                                .as_ref()
                                .map_or_else(|| "main".into(), |uid| format!("item:{uid}"))
                        },
                        65. * scale,
                    ),
                }
            };
            self.bottom_motion.borrow_mut().apply(
                key,
                travel,
                camera,
                self.animation_seconds,
                &mut view,
            );
        }
        // Paint with the quest row, before transient panels and tutorial masks.
        if self.kind.is_none() {
            self.quest_marks
                .draw(&mut view, scene, camera, self.animation_seconds);
        }
        if self.kind.is_none() && !self.editing {
            if let Some(markers) = markers {
                view.hits.splice(0..0, markers.hits.iter().cloned());
            } else {
                view.hits
                    .splice(0..0, self.world_markers(scene, state, camera).hits);
            }
        }
        if self.kind == Some(Kind::Leagues) {
            warzone_app_client::interface_leagues::build(
                &mut view,
                scene,
                state,
                camera,
                self.league_index,
                self.online
                    .then_some((self.standings.as_slice(), self.scroll)),
            );
        }
        if self.kind == Some(Kind::Friends) {
            warzone_app_client::interface_friends::build(
                &mut view,
                scene,
                camera,
                &self.friends,
                state.language_id() == 1,
                self.scroll,
            );
        }
        if self.kind == Some(Kind::LeaguesHelp) {
            warzone_app_client::interface_leagues::help(
                &mut view,
                scene,
                state,
                camera,
                self.scroll,
            );
        }
        if self.kind == Some(Kind::Energy) {
            warzone_app_client::interface_energy::build(&mut view, scene, state, camera, self.now);
        }
        if self.kind == Some(Kind::Land)
            && let Some(id) = self.land_id
        {
            warzone_app_client::interface_land::build(
                &mut view,
                scene,
                state,
                camera,
                id,
                self.land_shortfall,
            );
        }
        if self.kind == Some(Kind::Missions) {
            view.draw_direct |= self.mission_pan.is_some();
            warzone_app_client::interface_campaign::build(
                &mut view,
                scene,
                state,
                camera,
                self.mission_briefing.then_some(self.index),
                self.mission_offset
                    .unwrap_or_else(warzone_app_client::interface_campaign::initial_offset),
                self.animation_seconds,
            );
        }
        if self.kind == Some(Kind::Pvp) {
            warzone_app_client::interface_pvp::profile(&mut view, scene, state, camera, self.now);
        }
        if self.kind == Some(Kind::Defences) {
            warzone_app_client::interface_pvp::history(
                &mut view,
                scene,
                camera,
                state,
                &self.defences,
                self.scroll,
            );
        }
        if self.kind == Some(Kind::Upgrades) {
            warzone_app_client::interface_upgrades::build(
                &mut view,
                scene,
                state,
                camera,
                self.upgrade_unit,
                self.upgrade_detail
                    .map(|id| warzone_app_client::interface_upgrades::Detail {
                        id,
                        info: self.upgrade_info,
                    }),
                self.scroll,
            );
        }
        if self.kind == Some(Kind::Mid) {
            warzone_app_client::interface::mid::build(&mut view, scene, state, camera, self.now);
        }
        if self.kind == Some(Kind::Hospital) {
            warzone_app_client::interface::hospital::build(
                &mut view, scene, state, camera, self.now,
            );
        }
        if self.kind == Some(Kind::Production)
            && let Some(uid) = self.selection.as_deref()
        {
            warzone_app_client::interface_windows::workshop(
                &mut view,
                scene,
                state,
                camera,
                uid,
                self.scroll,
                self.now,
            );
        }
        if self.kind == Some(Kind::Research)
            && let Some(uid) = self.selection.as_deref()
        {
            warzone_app_client::interface_windows::research(
                &mut view,
                scene,
                state,
                camera,
                uid,
                if self.research_detail {
                    Some(self.index)
                } else {
                    None
                },
                self.now,
            );
        }
        if matches!(self.kind, Some(Kind::Construction | Kind::Shop)) && scene.shop.is_some() {
            warzone_app_client::interface_shop::build(
                &mut view,
                scene,
                state,
                camera,
                if (1..=7).contains(&self.shop_tab) {
                    self.shop_tab
                } else if self.kind == Some(Kind::Shop) {
                    7
                } else {
                    2
                },
                self.scroll,
                self.online,
            );
        }
        if self.kind == Some(Kind::Daily) {
            let at = self
                .now
                .saturating_sub(scene.economy.as_ref().map_or(0, |c| c.time_shift));
            warzone_app_client::interface_windows::daily(&mut view, scene, state, camera, at);
        }
        if self.kind == Some(Kind::Quests) && state.quest_story().ok().flatten().is_none() {
            #[cfg(ok_hud_preview)]
            let elapsed = self
                .quest_finish
                .map_or(0., |(_, t)| self.animation_seconds - t);
            #[cfg(not(ok_hud_preview))]
            let elapsed = f64::INFINITY;
            warzone_app_client::interface_windows::quests_at(
                &mut view,
                scene,
                state,
                camera,
                self.index,
                self.scroll,
                elapsed,
            );
        }
        if self.kind == Some(Kind::ResourceProduction)
            && let Some(uid) = self.selection.as_deref()
        {
            warzone_app_client::interface_resources::contracts(
                &mut view, scene, state, camera, uid,
            );
        }
        if self.kind == Some(Kind::ResourceSpeedup)
            && let Some(uid) = self.selection.as_deref()
        {
            warzone_app_client::interface_resources::active_speedup(
                &mut view, scene, state, camera, uid, self.now,
            );
        }
        if self.kind == Some(Kind::Sell)
            && let Some(uid) = self.sell_uid.as_deref()
        {
            warzone_app_client::interface_sale::build(&mut view, scene, state, camera, uid);
        }
        if let Some((_, id)) = &self.recipe_access
            && let Some(price) = scene
                .economy
                .as_ref()
                .and_then(|c| c.recipes.get(id))
                .map(|r| r.unlock_price.unwrap_or(0))
                .or_else(|| {
                    scene
                        .workshop
                        .as_ref()
                        .and_then(|c| c.recipes.get(id))
                        .map(|r| r.unlock_price)
                })
        {
            let text = warzone_app_client::interface_resources::number_text(
                scene
                    .progression
                    .as_ref()
                    .and_then(|c| c.language.get("#WANT_TO_UNLOCK_RECIPE"))
                    .map(String::as_str)
                    .unwrap_or(msg!(ui.unlock_for_1_banknotes; state.language_id())),
                price,
            );
            warzone_app_client::interface_windows::message(&mut view, scene, camera, &text, true);
        }
        if let Some(cmd) = &self.production_shortfall
            && let Ok(q) = state.production_shortfall(scene, cmd)
        {
            warzone_app_client::interface_shortfall::build_quote(&mut view, scene, camera, &q);
        }
        if let Some(id) = self.build_shortfall {
            warzone_app_client::interface_shortfall::build(&mut view, scene, state, camera, id);
        }
        if let Some(receipt) = self.active_receipt() {
            receipt.draw(&mut view, scene, state, camera, self.animation_seconds);
        } else if let Some(text) = &self.notice {
            let target = self.capacity_target.as_ref();
            let offer = target.is_some_and(|t| t.offer);
            if !target.is_some_and(|t| {
                warzone_app_client::interface::production_dialogs::capacity_with_partial(
                    &mut view,
                    scene,
                    state,
                    camera,
                    t.building,
                    offer,
                    t.partial.as_ref(),
                )
            }) {
                warzone_app_client::interface_windows::message(
                    &mut view, scene, camera, text, offer,
                );
            }
            if target.is_some_and(|t| {
                t.building == warzone_app_client::tuning::facility::RESEARCH_CENTER
            }) {
                for d in &mut view.draws {
                    if d.node.kind == "text" {
                        if d.node.parents.iter().any(|p| p == "ok_btn") {
                            d.node.text = warzone_app_client::interface::lang(
                                scene,
                                "#show_button",
                                msg!(ui.show; state.language_id()),
                            )
                            .into();
                        } else if d.node.parents.iter().any(|p| p == "cancel_btn") {
                            d.node.text = warzone_app_client::interface::lang(
                                scene,
                                "#cancel",
                                msg!(tactical.cancel, ru),
                            )
                            .into();
                        }
                    }
                }
            }
        }
        let elapsed = self.animation_seconds - self.production_prompt_since;
        if let Some((_, quote)) = &self.speedup_payment
            && (self.kind != Some(Kind::ResourceSpeedup)
                || !production_dialogs::confirm(
                    &mut view,
                    scene,
                    state.language_id() == 1,
                    Confirmation::Speedup(quote),
                    elapsed,
                ))
        {
            let text = if self.kind == Some(Kind::Hospital) {
                let name = scene.item_name(quote.recipe, msg!(ui.unit; state.language_id()));
                format_msg!(
                    ui.recovery_confirm,
                    state.language_id(),
                    quote.cash,
                    name = name
                )
            } else if state.language_id() == 1 {
                format!(msg!(ui.speedup_confirm, ru), quote.cash)
            } else {
                format!(msg!(ui.speedup_confirm, en), quote.cash)
            };
            warzone_app_client::interface_windows::message(&mut view, scene, camera, &text, true);
        }
        if let Some(quote) = &self.cancel_confirmation
            && !production_dialogs::confirm(
                &mut view,
                scene,
                state.language_id() == 1,
                Confirmation::Cancel(quote.refund_percent),
                elapsed,
            )
        {
            let refund = quote.refund_percent;
            let text = if state.language_id() == 1 {
                format!(msg!(ui.cancel_refund, ru), refund = refund)
            } else {
                format!(msg!(ui.cancel_refund, en), refund = refund)
            };
            warzone_app_client::interface_windows::message(&mut view, scene, camera, &text, true);
        }
        if let Some(LandConfirmation {
            payment,
            coins,
            cash,
            ..
        }) = self.land_payment
        {
            let text = match (payment, state.language_id() == 1) {
                (LandPayment::Coins, true) => {
                    format!(msg!(ui.buy_this_plot_for_coins_gold, ru), coins = coins)
                }
                (LandPayment::Coins, false) => {
                    format!(msg!(ui.buy_this_plot_for_coins_gold, en), coins = coins)
                }
                (LandPayment::MissingCoins, true) => {
                    format!(msg!(ui.buy_plot_with_cash, ru), coins = coins, cash = cash)
                }
                (LandPayment::MissingCoins, false) => {
                    format!(msg!(ui.buy_plot_with_cash, en), coins = coins, cash = cash)
                }
                (LandPayment::Cash, true) => {
                    format_msg!(ui.expansion_confirm, state.language_id(), cash = cash)
                }
                (LandPayment::Cash, false) => {
                    format!(msg!(ui.expansion_confirm, en), cash = cash)
                }
            };
            warzone_app_client::interface_windows::message(&mut view, scene, camera, &text, true);
        }
        if let Some(id) = self.material_info {
            warzone_app_client::interface_upgrades::material_info(&mut view, scene, camera, id);
        }
        if let Some(item) = self.truce_payment
            && let Some(&(_, hours, price)) = warzone_app_client::truce::OFFERS
                .iter()
                .find(|t| t.0 == item)
            && warzone_app_client::interface::decisions::show(
                &mut view,
                scene,
                state,
                camera,
                warzone_app_client::interface::decisions::Decision::BuyTruce(item),
            )
            .is_none()
        {
            let text = if state.language_id() == 1 {
                format!(msg!(ui.truce_confirm, ru), hours = hours, price = price)
            } else {
                format!(msg!(ui.truce_confirm, en), hours = hours, price = price)
            };
            warzone_app_client::interface_windows::message(&mut view, scene, camera, &text, true);
        }
        if let Some((id, price)) = self.material_payment
            && warzone_app_client::interface::decisions::show(
                &mut view,
                scene,
                state,
                camera,
                warzone_app_client::interface::decisions::Decision::Component(id, price),
            )
            .is_none()
        {
            let russian = state.language_id() == 1;
            let item = scene.item_name(id, msg!(ui.component, if russian));
            let text = if russian {
                format!(
                    msg!(ui.buy_item_ncost_in_banknotes_price, ru),
                    item = item,
                    price = price
                )
            } else {
                format!(
                    msg!(ui.buy_item_ncost_in_banknotes_price, en),
                    item = item,
                    price = price
                )
            };
            warzone_app_client::interface_windows::message(&mut view, scene, camera, &text, true);
        }
        if let Some(payment) = &self.unit_payment {
            use warzone_app_client::{interface_shortfall, interface_windows};
            let russian = state.language_id() == 1;
            let text = |ru, en| if russian { ru } else { en };
            let unit_name = |uid: &str| {
                let id = state
                    .entities
                    .get(uid)
                    .and_then(|e| e["type"].as_u64())
                    .unwrap_or(0);
                scene.item_name(id as u32, text(msg!(ui.unit, ru), msg!(ui.unit, en)))
            };
            let shown = match payment {
                UnitPayment::Recovery(uid) => state
                    .unit_recovery_quote(scene, uid, self.now)
                    .ok()
                    .map(|q| {
                        let id = state.entities[uid]["type"].as_u64().unwrap_or_default() as u32;
                        warzone_app_client::interface::hospital::confirm_treatment(
                            &mut view, scene, state, camera, id, &q,
                        );
                    }),
                UnitPayment::Shortfall(_, q) => {
                    interface_shortfall::build_quote(&mut view, scene, camera, q)
                }
                UnitPayment::Discard(uid) => {
                    use warzone_app_client::interface::decisions::{self, Decision};
                    if state
                        .entities
                        .get(uid)
                        .and_then(|entity| entity["type"].as_u64())
                        .and_then(|id| {
                            decisions::show(
                                &mut view,
                                scene,
                                state,
                                camera,
                                Decision::Disband(id as u32),
                            )
                        })
                        .is_none()
                    {
                        let name = unit_name(uid);
                        let body = if russian {
                            format!(
                                msg!(ui.disband_name_nthe_unit_will_be_removed, ru),
                                name = name
                            )
                        } else {
                            format!(
                                msg!(ui.disband_name_nthe_unit_will_be_removed, en),
                                name = name
                            )
                        };
                        interface_windows::message(&mut view, scene, camera, &body, true);
                    }
                    Some(())
                }
            };
            if shown.is_none() {
                interface_windows::message(
                    &mut view,
                    scene,
                    camera,
                    text(
                        msg!(ui.recovery_is_complete_or_the_recovery_period, ru),
                        msg!(ui.recovery_is_complete_or_the_recovery_period, en),
                    ),
                    false,
                );
            }
        }
        // Capturing a pointer alone has not changed the scroll geometry.
        // Keep the same render path until movement actually starts.
        if self.kind != Some(Kind::Friends) {
            view.draw_direct |= self
                .scroll_drag
                .is_some_and(|(_, start)| self.scroll != start)
                || self.scroll_page_target.is_some()
                || self.scroll_velocity != 0.
                || self
                    .scroll_maximum
                    .is_some_and(|maximum| self.scroll < 0. || self.scroll > maximum);
        }
        if self.speedup_payment.is_none()
            && self.cancel_confirmation.is_none()
            && self.land_payment.is_none()
            && self.material_payment.is_none()
            && self.truce_payment.is_none()
            && self.unit_payment.is_none()
            && self.production_shortfall.is_none()
        {
            self.guide_overlay(&mut view, scene, state, camera);
        }
        if self.kind.is_none()
            && !view.modal
            && !self.editing
            && self.notice.is_none()
            && state.quest_story().ok().flatten().is_none()
        {
            warzone_app_client::interface_windows::quest_notifications(
                &mut view,
                scene,
                state,
                camera,
                self.animation_seconds,
            );
        }
        if self.kind.is_none()
            && !view.modal
            && !self.editing
            && self.notice.is_none()
            && self.guide.is_none()
            && scene.hud.is_some()
            && let Some(panel) = warzone_app_client::hud::panel(camera)
        {
            view.hits.push(warzone_app_client::interface::Hit {
                action: warzone_app_client::interface::Action::ShowRank,
                rect: panel.rank_rect(),
            });
            if self.rank_open {
                warzone_app_client::interface::officer::rank_card(&mut view, scene, camera, state);
            }
        }
        if self.training_intro.is_some() {
            warzone_app_client::interface_story::add_message(
                &mut view,
                scene,
                state,
                camera,
                "#dialog_drag_trained_unit",
                scene
                    .progression
                    .as_ref()?
                    .language
                    .get("#dialog_drag_trained_unit")?,
            );
        }
        if state.quest_story().ok().flatten().is_some() {
            warzone_app_client::interface_story::add(&mut view, scene, state, camera);
            self.story_motion
                .apply(&mut view, camera, self.animation_seconds);
        }
        if let Some(level) = self.level_up {
            warzone_app_client::interface_levelup::build_animated(
                &mut view,
                scene,
                camera,
                level,
                self.scroll,
                self.animation_seconds,
            );
        }
        if let Some(award) = &self.league_award {
            warzone_app_client::interface_levelup::build_league_award(
                &mut view,
                scene,
                camera,
                award,
                state.language_id(),
                self.award_error,
                self.animation_seconds,
            );
        }
        // A full-screen dismissal must leave the shop buttons at normal brightness.
        if self.active_receipt().is_none() {
            self.press_feedback
                .highlight(&mut view, self.native_press, self.native_pointer);
        }
        Some(view)
    }
    #[cfg(not(target_os = "emscripten"))]
    pub fn campaign_briefing(&self) -> bool {
        self.mission_briefing
    }
    fn active_receipt(&self) -> Option<&warzone_app_client::interface_shop::Receipt> {
        self.purchase_receipt.as_ref().filter(|receipt| {
            self.notice.as_ref() == Some(&receipt.message)
                && matches!(self.kind, Some(Kind::Construction | Kind::Shop))
        })
    }

    pub fn special_bought(&mut self, scene: &Scene, _state: &State, id: u32) {
        if matches!(self.kind, Some(Kind::Construction | Kind::Shop))
            && let Some(receipt) =
                warzone_app_client::interface_shop::Receipt::new(scene, id, self.animation_seconds)
        {
            self.cancel_pointer();
            self.notice = Some(receipt.message.clone());
            self.purchase_receipt = Some(receipt);
        }
    }

    fn pan_to_mission(&mut self, open_briefing: bool) {
        self.mission_drag = None;
        self.mission_pan = Some(MissionPan {
            from: self
                .mission_offset
                .unwrap_or_else(warzone_app_client::interface_campaign::initial_offset),
            started: self.animation_seconds,
            open_briefing,
        });
    }

    fn advance_mission_pan(&mut self, scene: &Scene, camera: &Camera) {
        let Some(pan) = self.mission_pan.as_ref() else {
            return;
        };
        if self.kind != Some(Kind::Missions) || self.mission_briefing {
            self.mission_pan = None;
            return;
        }
        let Some((offset, done)) = warzone_app_client::interface_campaign::pan_offset(
            scene,
            camera,
            pan.from,
            self.index,
            self.animation_seconds - pan.started,
        ) else {
            self.mission_pan = None;
            return;
        };
        self.mission_offset = Some(offset);
        if done {
            self.mission_briefing = pan.open_briefing;
            self.mission_pan = None;
        }
    }

    pub fn building_shortfall(&mut self, id: u32) {
        self.build_shortfall = Some(id);
        self.native_press = None;
    }
    fn land_purchase(
        &mut self,
        scene: &Scene,
        state: &State,
        payment: LandPayment,
        confirmed: Option<LandConfirmation>,
    ) -> EventResult {
        self.native_press = None;
        let (Some(Kind::Land), Some(id)) = (self.kind, self.land_id) else {
            return EventResult::Consumed;
        };
        if confirmed.is_some_and(|shown| shown.id != id) {
            return EventResult::Consumed;
        }
        let q = match state.expansion_quote(scene, id) {
            Ok(q) => q,
            Err(text) => return EventResult::Notice(text),
        };
        let (coins, cash) = match payment {
            LandPayment::Coins if q.missing > 0 => {
                self.land_shortfall = true;
                return EventResult::Consumed;
            }
            LandPayment::MissingCoins if q.missing == 0 => {
                self.land_shortfall = false;
                return EventResult::Consumed;
            }
            LandPayment::Coins => (q.coins, 0),
            LandPayment::Cash => (0, q.cash),
            LandPayment::MissingCoins => (q.coins - q.missing, q.topup),
        };
        // A top-up spends the entire gold balance, even if the cash price has not changed.
        let current = LandConfirmation {
            id,
            payment,
            coins,
            cash,
        };
        if confirmed == Some(current) {
            return EventResult::BuyLand(id, payment);
        }
        self.land_payment = Some(current);
        EventResult::Consumed
    }
    pub fn offer_capacity(&mut self, prompt: warzone_app_client::capacity::Prompt, uid: &str) {
        self.kind = None;
        self.native_press = None;
        self.selection = Some(uid.into());
        self.capacity_target = Some(CapacityTarget {
            building: prompt.building,
            offer: prompt.offer,
            partial: prompt.partial,
        });
        self.notice = Some(prompt.text);
    }
    pub fn research_bought(&mut self) {
        self.kind = Some(Kind::Research);
        self.research_detail = false;
    }
    fn speedup_quote(&self, scene: &Scene, state: &State, uid: &str) -> Option<SpeedupQuote> {
        let wall = self.now.checked_sub(scene.economy.as_ref()?.time_shift)?;
        state.production_speedup_quote(scene, uid, wall).ok()
    }

    fn same_order(a: &SpeedupQuote, b: &SpeedupQuote) -> bool {
        a.kind == b.kind && a.recipe == b.recipe && a.started == b.started
    }

    fn refresh_order(&mut self, scene: &Scene, state: &State) {
        let Some((uid, current)) = self
            .selection
            .as_deref()
            .and_then(|uid| self.speedup_quote(scene, state, uid).map(|q| (uid, q)))
        else {
            self.kind = None;
            self.speedup_payment = None;
            self.cancel_confirmation = None;
            self.native_press = None;
            return;
        };
        if let Some((target, shown)) = &mut self.speedup_payment {
            // Both labels follow the same live cost. A new job, a higher
            // price or free completion requires a fresh tap on the order.
            if target.as_str() != uid
                || !Self::same_order(shown, &current)
                || current.cash == 0
                || current.cash > shown.cash
            {
                self.speedup_payment = None;
                self.native_press = None;
            } else if current.cash != shown.cash {
                shown.cash = current.cash;
                self.native_press = None;
            }
        }
        if self.cancel_confirmation.as_ref().is_some_and(|shown| {
            shown.command.uid != uid
                || shown.command.recipe != current.recipe
                || shown.command.started != current.started
                || current.remaining <= 0
        }) {
            self.cancel_confirmation = None;
            self.native_press = None;
        }
    }

    fn request_recovery(&mut self, scene: &Scene, state: &State, uid: String) -> EventResult {
        match state.unit_recovery_shortfall(scene, &uid, self.now) {
            Ok(q) if q.resources.is_empty() => EventResult::RecoverUnit(uid, None),
            Ok(q) => {
                self.unit_payment = Some(UnitPayment::Shortfall(uid, q));
                EventResult::Consumed
            }
            Err(text) => EventResult::Notice(text),
        }
    }

    pub(crate) fn native_action(
        &mut self,
        action: warzone_app_client::interface::Action,
        scene: &Scene,
        state: &State,
    ) -> EventResult {
        use warzone_app_client::interface::Action as A;
        if let Some(item) = self.truce_payment {
            match action {
                A::Confirm => {
                    self.truce_payment = None;
                    if self.kind == Some(Kind::Mid)
                        && state.mid_uid(scene).is_some()
                        && state
                            .inventory
                            .get(&item.to_string())
                            .copied()
                            .unwrap_or_default()
                            <= 0
                    {
                        return EventResult::Truce(item, false);
                    }
                }
                A::Dismiss | A::Cancel | A::Close => self.truce_payment = None,
                _ => {}
            }
            return EventResult::Consumed;
        }
        if self.unit_payment.is_some() {
            if action == A::Confirm {
                return match self.unit_payment.take().unwrap() {
                    UnitPayment::Recovery(uid) => self.request_recovery(scene, state, uid),
                    UnitPayment::Shortfall(uid, q) => EventResult::RecoverUnit(uid, Some(q.cash)),
                    UnitPayment::Discard(uid) => {
                        if state.entities.get(&uid).is_some_and(|v| {
                            warzone_app_client::unit_recovery::visible(v, self.now)
                        }) {
                            EventResult::DiscardWound(uid)
                        } else {
                            EventResult::Notice(
                                msg!(ui.this_unit_can_no_longer_be_disbanded; state.language_id())
                                    .into(),
                            )
                        }
                    }
                };
            }
            if matches!(action, A::Dismiss | A::Cancel | A::Close) {
                self.unit_payment = None;
            }
            return EventResult::Consumed;
        }
        if let Some(award) = &self.league_award {
            return if matches!(action, A::Close | A::Confirm) {
                EventResult::LeagueAwardSeen(award.id)
            } else {
                EventResult::Consumed
            };
        }
        if self.level_up.is_some() {
            if matches!(action, A::Close | A::Confirm) {
                self.level_up = None;
                self.scroll = 0.;
                self.scroll_drag = None;
                self.scroll_velocity = 0.;
                self.native_press = None;
            }
            return EventResult::Consumed;
        }
        if let Some(shown) = self.land_payment {
            if action == A::Confirm {
                self.land_payment = None;
                return self.land_purchase(scene, state, shown.payment, Some(shown));
            } else if matches!(action, A::Dismiss | A::Cancel | A::Close) {
                self.land_payment = None;
            }
            return EventResult::Consumed;
        }
        if self.kind == Some(Kind::ResourceSpeedup) {
            match action {
                A::ResourceSpeedup => self.cancel_confirmation = None,
                A::ProcessCancel => self.speedup_payment = None,
                _ => {}
            }
        }
        if action == A::Close
            && self.kind == Some(Kind::ResourceSpeedup)
            && (self.speedup_payment.is_some() || self.cancel_confirmation.is_some())
        {
            self.cancel_confirmation = None;
            self.speedup_payment = None;
            self.kind = None;
            return EventResult::Consumed;
        }
        if self.cancel_confirmation.is_some() {
            if action == A::Confirm {
                let shown = self.cancel_confirmation.take().unwrap();
                if self.selection.as_ref() == Some(&shown.command.uid)
                    && let Some(ec) = &scene.economy
                    && let Some(wall) = self.now.checked_sub(ec.time_shift)
                    && let Ok(q) = state.process_cancel_quote(scene, &shown.command.uid, wall)
                    && q.command == shown.command
                    && q.refund == shown.refund
                    && q.construction == shown.construction
                {
                    return EventResult::ProcessCancel(shown.command);
                }
            } else if matches!(action, A::Dismiss | A::Cancel | A::Close) {
                self.cancel_confirmation = None;
            }
            return EventResult::Consumed;
        }
        if self.speedup_payment.is_some() {
            if action == A::Confirm {
                let (uid, shown) = self.speedup_payment.take().unwrap();
                let hospital = self.kind == Some(Kind::Hospital);
                if (hospital || self.selection.as_ref() == Some(&uid))
                    && let Some(current) = self.speedup_quote(scene, state, &uid)
                    && Self::same_order(&current, &shown)
                {
                    if current.cash == shown.cash || (hospital && current.cash < shown.cash) {
                        return EventResult::ResourceSpeedup(uid);
                    }
                    if current.cash > 0 {
                        self.speedup_payment = Some((uid, current));
                        self.production_prompt_since = self.animation_seconds;
                    }
                }
            } else if matches!(action, A::Dismiss | A::Cancel | A::Close) {
                self.speedup_payment = None;
            }
            return EventResult::Consumed;
        }
        if state.quest_story().ok().flatten().is_some() {
            return if self.story_input_ready() && matches!(action, A::Confirm | A::Primary) {
                EventResult::QuestStoryNext
            } else {
                EventResult::Consumed
            };
        }
        if self.production_shortfall.is_some() {
            if action == A::Confirm {
                return EventResult::ProductionTopup(self.production_shortfall.take().unwrap());
            }
            if matches!(action, A::Dismiss | A::Cancel | A::Close) {
                self.production_shortfall = None;
            }
            return EventResult::Consumed;
        }
        if self.build_shortfall.is_some() {
            if action == A::Confirm {
                self.build_shortfall = None;
                return EventResult::BuildingTopup;
            }
            if matches!(action, A::Dismiss | A::Cancel | A::Close) {
                self.build_shortfall = None;
            }
            return EventResult::Consumed;
        }
        if self.notice.is_some() && self.capacity_target.is_some() {
            if matches!(
                action,
                A::Confirm | A::Dismiss | A::Cancel | A::Close | A::CollectWithLoss
            ) {
                let target = self.capacity_target.take().unwrap();
                self.notice = None;
                if action == A::CollectWithLoss
                    && let Some(q) = target.partial
                {
                    return EventResult::CollectWithLoss(q);
                }
                if action == A::Confirm && target.offer {
                    self.guide_shop(scene, state, target.building);
                }
            }
            return EventResult::Consumed;
        }
        if let Some(selected) = self.material_info {
            self.material_info = match action {
                A::MaterialInfo(id) if selected != id => Some(id),
                _ => None,
            };
            self.native_press = None;
            return EventResult::Consumed;
        }
        if let Some((id, shown)) = self.material_payment {
            if action == A::Confirm {
                self.material_payment = None;
                self.native_press = None;
                match warzone_app_client::pricing::material_price(scene, id) {
                    Ok(current) if current <= shown => return EventResult::BuyMaterial(id),
                    Ok(current) => self.material_payment = Some((id, current)),
                    Err(text) => return EventResult::Notice(text),
                }
            } else if matches!(action, A::Close | A::Dismiss | A::Cancel) {
                self.material_payment = None;
                self.native_press = None;
            }
            return EventResult::Consumed;
        }
        match action {
            A::ResumeMission => {
                if let Some(session) = state.mission.as_ref().filter(|_| state.mission_paused()) {
                    self.kind = None;
                    self.selection = None;
                    return EventResult::OpenMission(session.battle.mission.clone());
                }
                return EventResult::Consumed;
            }

            A::TutorialCancel => {
                self.guide = None;
                self.native_press = None;
                return EventResult::Consumed;
            }
            A::Achievements => {
                if scene.achievements.is_some() {
                    self.kind = Some(Kind::Achievements);
                    self.scroll = 0.;
                }
            }
            A::ClaimAchievement(id, tier) => {
                if self.kind == Some(Kind::Achievements) {
                    return EventResult::ClaimAchievement(id, tier);
                }
            }
            A::Bank => {
                self.kind = Some(Kind::Construction);
                self.shop_tab = 1;
                self.scroll = 0.;
                self.native_press = None;
            }
            A::Energy => {
                if state.energy(scene, self.now) >= state.max_energy(scene) {
                    return EventResult::Notice(
                        warzone_app_client::interface_energy::full_message(scene),
                    );
                }
                if warzone_app_client::interface_energy::available(scene) {
                    self.kind = Some(Kind::Energy);
                    self.native_press = None;
                }
            }
            A::EnergyBuy => {
                if self.kind == Some(Kind::Energy) {
                    return EventResult::Buy(4000);
                }
            }
            A::EnergyWait => {
                if self.kind == Some(Kind::Energy) {
                    self.kind = None;
                    self.native_press = None;
                }
            }
            A::BonusPickup(id) => return EventResult::BonusPickup(id),
            A::FallingPickup(sequence, id, instance) => {
                self.reward_motion
                    .pickup(sequence, id, instance, self.animation_seconds);
            }
            A::ShowQuest(q, i) => return EventResult::QuestGuide(q, i),
            A::LandOpen(id) => {
                if state.expansion_quote(scene, id).is_ok() {
                    self.kind = Some(Kind::Land);
                    self.land_id = Some(id);
                    self.land_shortfall = false;
                }
            }
            A::LandCoins | A::LandCash | A::LandTopup => {
                let payment = match action {
                    A::LandCoins => LandPayment::Coins,
                    A::LandCash => LandPayment::Cash,
                    _ => LandPayment::MissingCoins,
                };
                return self.land_purchase(scene, state, payment, None);
            }
            A::ShopTab(tab) => {
                if let Some(g) = &mut self.guide
                    && let warzone_app_client::quest_navigation::Route::Building { id, .. } =
                        g.route
                    && scene
                        .shop
                        .as_ref()
                        .and_then(|c| c.items.get(&id))
                        .is_some_and(|i| i.tab == tab)
                {
                    g.shop_category_done = true;
                    g.aligned_stage = "tab_changed".into();
                    g.stage.clear();
                }
                self.shop_tab = tab;
                self.scroll = 0.;
            }
            A::ShopUnlock(id) => return EventResult::UnlockShop(id),
            A::ShopBuy(id) => {
                // PrepareToQuickBuild has only shop + item. Placement belongs
                // to the ordinary editor, without a surviving tutorial lock.
                if self.guide.as_ref().is_some_and(|g| {
                    g.uid.is_none()
                        && g.route
                            == warzone_app_client::quest_navigation::Route::Building {
                                id,
                                quick: true,
                            }
                }) {
                    self.guide = None;
                }
                if scene
                    .shop
                    .as_ref()
                    .and_then(|c| c.items.get(&id))
                    .is_some_and(|i| i.kind == "special_items")
                {
                    return EventResult::Buy(id);
                }
                return EventResult::PlanBuilding(id);
            }
            A::BankClaim(id) => return EventResult::BankClaim(id),
            A::BuyMaterial(id) => {
                match warzone_app_client::pricing::material_price(scene, id) {
                    Ok(price) => self.material_payment = Some((id, price)),
                    Err(text) => return EventResult::Notice(text),
                }
                self.native_press = None;
                return EventResult::Consumed;
            }
            A::MaterialInfo(id) => {
                self.material_info = Some(id);
                self.native_press = None;
            }
            A::BuyResearch(id) => {
                return self.selection.clone().map_or(EventResult::Consumed, |uid| {
                    EventResult::BuyResearch(uid, id)
                });
            }
            A::ResearchAccess(id) => {
                return self.selection.clone().map_or(EventResult::Consumed, |uid| {
                    EventResult::ResearchUnlock(uid, id)
                });
            }
            A::ObjectPrimary(index) => {
                return state
                    .entities
                    .keys()
                    .nth(index)
                    .cloned()
                    .map_or(EventResult::Consumed, EventResult::ObjectPrimary);
            }
            A::RecoverUnit(index) => {
                let Some(uid) = state.entities.keys().nth(index) else {
                    return EventResult::Consumed;
                };
                if let Some(target) = recovery_target(scene, state, uid) {
                    return EventResult::ObjectSelect(target.to_owned());
                }
                if state.prepared_replacement(scene, uid, self.now).is_some() {
                    return EventResult::RecoverFromTraining(uid.clone());
                }
                match state.unit_recovery_quote(scene, uid, self.now) {
                    Ok(_) => self.unit_payment = Some(UnitPayment::Recovery(uid.clone())),
                    Err(text) => self.notice = Some(text),
                }
                return EventResult::ObjectSelect(uid.clone());
            }
            A::ObjectSelect(index) => {
                return state
                    .entities
                    .keys()
                    .nth(index)
                    .cloned()
                    .map_or(EventResult::Consumed, EventResult::ObjectSelect);
            }
            A::ProcessCancel => {
                if let Some(uid) = &self.selection
                    && let Some(ec) = &scene.economy
                {
                    match state.process_cancel_quote(scene, uid, self.now - ec.time_shift) {
                        Ok(quote) => {
                            self.production_prompt_since = self.animation_seconds;
                            self.cancel_confirmation = Some(quote);
                        }
                        Err(error) => self.notice = Some(error),
                    }
                }
                return EventResult::Consumed;
            }
            A::InventoryTab(tab) => {
                if self.kind == Some(Kind::Inventory) && tab <= 2 {
                    self.inventory_tab = Some(tab);
                    self.inventory_page = 0;
                }
            }
            A::InventoryPage(page) => {
                if self.kind == Some(Kind::Inventory) {
                    self.inventory_page = page;
                }
            }
            A::InventoryPlace(id) => {
                if self.kind == Some(Kind::Inventory) && state.has_league_unit(id) {
                    self.kind = None;
                    self.inventory_tab = None;
                    return EventResult::PlaceInventoryUnit(id);
                }
            }
            A::UseEnergyCan(id) => {
                if self.kind != Some(Kind::Inventory) {
                    return EventResult::Consumed;
                }
                if state.energy(scene, self.now) >= state.max_energy(scene) {
                    self.notice = Some(warzone_app_client::interface_energy::full_message(scene));
                    return EventResult::Consumed;
                }
                return EventResult::UseEnergyCan(id);
            }
            A::Truce(item, use_item) => {
                if self.kind == Some(Kind::Inventory)
                    && use_item
                    && warzone_app_client::truce::OFFERS
                        .iter()
                        .any(|offer| offer.0 == item)
                    && state
                        .inventory
                        .get(&item.to_string())
                        .copied()
                        .unwrap_or_default()
                        > 0
                {
                    if state.mid_uid(scene).is_none() {
                        self.notice = Some(if state.language_id() == 1 {
                            msg!(ui.build_the_foreign_ministry_first, ru).into()
                        } else {
                            msg!(ui.build_the_foreign_ministry_first, en).into()
                        });
                        return EventResult::Consumed;
                    }
                    return EventResult::Truce(item, true);
                }
                if self.kind == Some(Kind::Mid)
                    && warzone_app_client::truce::OFFERS
                        .iter()
                        .any(|t| t.0 == item)
                {
                    if use_item {
                        return EventResult::Truce(item, true);
                    }
                    self.truce_payment = Some(item);
                    return EventResult::Consumed;
                }
            }
            A::HospitalStart(index) => {
                if self.kind == Some(Kind::Hospital)
                    && let Some(uid) = state.entities.keys().nth(index)
                {
                    return self.request_recovery(scene, state, uid.clone());
                }
                return EventResult::Consumed;
            }
            A::HospitalSpeedup(_) | A::ResourceSpeedup => {
                let target = match action {
                    A::HospitalSpeedup(index) if self.kind == Some(Kind::Hospital) => state
                        .entities
                        .keys()
                        .nth(index)
                        .filter(|uid| state.unit_recovery_timer(uid).is_some()),
                    A::ResourceSpeedup => self.selection.as_ref(),
                    _ => None,
                };
                if let Some(uid) = target.cloned()
                    && let Some(quote) = self.speedup_quote(scene, state, &uid)
                {
                    if quote.cash == 0 {
                        return EventResult::ResourceSpeedup(uid);
                    }
                    self.production_prompt_since = self.animation_seconds;
                    self.speedup_payment = Some((uid, quote));
                }
                return EventResult::Consumed;
            }
            A::CollectWithLoss => return EventResult::Consumed,
            A::RecipeAccess(id) => {
                if let Some(uid) = self.selection.clone() {
                    self.recipe_access = Some((uid, id));
                }
            }
            A::Daily => {
                if let Some(task) = warzone_app_client::daily::current(state) {
                    self.kind = Some(Kind::Daily);
                    self.scroll = 0.;
                    // A suspended battle allows inspection, but the server
                    // accepts changes to the task only once the battle ends.
                    if task.unread && state.mission.is_none() {
                        return EventResult::ReadDaily(task.day);
                    }
                }
            }
            A::ClaimDaily(day) => return EventResult::ClaimDaily(day),
            A::Quest(index) => return self.open_quest(scene, state, index),
            A::ClaimQuest(id) => {
                self.kind = None;
                return EventResult::Claim(id);
            }
            A::Inventory => {
                self.kind = Some(Kind::Inventory);
                self.inventory_page = 0;
                self.inventory_tab = Some(warzone_app_client::interface::inventory::initial(state));
                self.scroll = 0.;
            }
            A::Settings => {
                self.kind = Some(Kind::Settings);
                self.lang_popup = false;
            }
            A::Construction => {
                self.kind = Some(Kind::Construction);
                self.shop_tab = 2;
                self.scroll = 0.;
                self.index = 0;
                if let Some(Guide {
                    route: warzone_app_client::quest_navigation::Route::Building { id, .. },
                    shop_category_done: true,
                    ..
                }) = &self.guide
                {
                    let id = *id;
                    self.guide_shop(scene, state, id);
                }
            }
            A::Missions => {
                self.kind = Some(Kind::Missions);
                self.index = Self::next_mission(scene, state);
                self.mission_briefing = false;
                self.mission_offset = None;
                self.mission_pan = None;
                if let Some(Guide {
                    route: warzone_app_client::quest_navigation::Route::Mission(id),
                    ..
                }) = &self.guide
                    && let Some(i) = scene
                        .combat
                        .as_ref()
                        .and_then(|c| c.campaign().position(|m| m.mission_id == *id))
                {
                    self.index = i;
                    self.pan_to_mission(false);
                }
            }
            A::MissionSelect(index) => {
                if self.index == index && self.mission_pan.as_ref().is_some_and(|p| p.open_briefing)
                {
                    return EventResult::Consumed;
                }
                self.index = index;
                if state.mission_paused()
                    && scene
                        .combat
                        .as_ref()
                        .and_then(|c| c.campaign().nth(index))
                        .is_some_and(|m| {
                            state
                                .mission
                                .as_ref()
                                .is_some_and(|session| session.battle.mission == m.mission)
                        })
                {
                    return self.action(scene, state);
                }
                if let EventResult::Notice(text) = self.action(scene, state) {
                    return EventResult::Notice(text);
                }
                self.pan_to_mission(true);
            }
            A::Close => {
                if self.kind == Some(Kind::Defences) {
                    self.kind = Some(Kind::Pvp);
                    self.scroll = 0.;
                    return EventResult::Consumed;
                }
                if self.kind == Some(Kind::LeaguesHelp) {
                    self.kind = Some(Kind::Leagues);
                    self.scroll = 0.;
                    return EventResult::Consumed;
                }
                if self.kind == Some(Kind::Leagues) {
                    self.kind = if self.leagues_from_profile {
                        Some(Kind::Pvp)
                    } else {
                        None
                    };
                    return EventResult::Consumed;
                }
                if self.kind == Some(Kind::Land) {
                    self.kind = None;
                    self.land_id = None;
                    self.land_shortfall = false;
                    return EventResult::Consumed;
                }
                if self.kind == Some(Kind::Missions) {
                    self.mission_pan = None;
                }
                if self.kind == Some(Kind::Missions) && self.mission_briefing {
                    self.mission_briefing = false;
                } else if self.kind == Some(Kind::Upgrades) {
                    self.close_upgrades();
                } else if self.kind == Some(Kind::Research) && self.research_detail {
                    self.research_detail = false;
                } else {
                    self.kind = None;
                }
                self.lang_popup = false;
            }
            A::Music => return EventResult::ToggleAudio("playMusic".into()),
            A::Sound => return EventResult::ToggleAudio("playSound".into()),
            A::Move => return EventResult::Key(Keycode::M),
            A::Rotate => return EventResult::Key(Keycode::R),
            A::Sell => {
                if let Some(uid) = self
                    .selection
                    .as_deref()
                    .filter(|uid| state.can_clear_obstacle(scene, uid).is_ok())
                {
                    return EventResult::ClearObstacle(uid.into());
                }
                return EventResult::Key(Keycode::Delete);
            }
            A::UpgradeUnit(unit) => {
                if warzone_app_client::interface_upgrades::researched(scene, state, unit) {
                    self.upgrade_unit = Some(unit);
                    self.upgrade_detail = None;
                    self.reset_upgrade_scroll();
                } else if let Some((uid, _)) = state.entities.iter().find(|(_, e)| {
                    e["type"] == warzone_app_client::tuning::facility::RESEARCH_CENTER
                        && e["state"] == 3
                        && e["isDeleted"] != true
                }) {
                    return EventResult::AcademyResearch(uid.clone(), unit);
                } else {
                    self.capacity_target = Some(CapacityTarget {
                        building: warzone_app_client::tuning::facility::RESEARCH_CENTER,
                        offer: true,
                        partial: None,
                    });
                    self.notice = Some(
                        warzone_app_client::interface::lang(
                            scene,
                            "#no_research_building",
                            msg!(ui.build_a_research_center_to_start_research, ru),
                        )
                        .into(),
                    );
                    return EventResult::Consumed;
                }
            }
            A::UpgradeOpen(id) | A::UpgradeInfo(id) => {
                self.upgrade_detail = Some(id);
                self.upgrade_info = matches!(action, A::UpgradeInfo(_));
                self.scroll_velocity = 0.;
            }
            A::UpgradeStart(id) => {
                if let Some(cmd) = self
                    .selection
                    .as_deref()
                    .and_then(|uid| state.upgrade_command(uid, id))
                {
                    if matches!(cmd, warzone_app_client::production::Command::Start { .. }) {
                        match state.production_shortfall(scene, &cmd) {
                            Ok(q) if !q.resources.is_empty() => {
                                self.production_shortfall = Some(cmd);
                                return EventResult::Consumed;
                            }
                            Err(text) => return EventResult::Notice(text),
                            _ => {}
                        }
                    }
                    return EventResult::UpgradeApply(cmd);
                }
            }
            A::UpgradeBuy(id) => {
                if let Some(uid) = &self.selection {
                    return EventResult::BuyUpgrade(uid.clone(), id);
                }
            }
            A::Primary => {
                if matches!(self.kind, Some(Kind::Missions | Kind::Pvp)) {
                    return self.action(scene, state);
                }
                if self.selection.as_deref().is_some_and(|uid| {
                    scene
                        .interface
                        .as_ref()
                        .is_some_and(|c| c.symbols.contains_key("production_speedup"))
                        && scene.economy.as_ref().is_some_and(|c| {
                            self.now.checked_sub(c.time_shift).is_some_and(|wall| {
                                state.production_speedup_quote(scene, uid, wall).is_ok()
                            })
                        })
                }) {
                    self.kind = Some(Kind::ResourceSpeedup);
                } else if unit_recovery::hospital_enabled(scene)
                    && self
                        .selection
                        .as_deref()
                        .is_some_and(|uid| state.hospital_uid() == Some(uid))
                {
                    self.open_hospital();
                } else if self
                    .selection
                    .as_deref()
                    .is_some_and(|uid| state.mid_uid(scene) == Some(uid))
                {
                    self.kind = Some(Kind::Mid);
                } else if self
                    .selection
                    .as_deref()
                    .and_then(|uid| state.entities.get(uid))
                    .is_some_and(|e| {
                        e["type"] == warzone_app_client::tuning::facility::ACADEMY
                            && e["state"] == 3
                            && e["productionType"] == 0
                    })
                    && scene.upgrades.is_some()
                {
                    self.kind = Some(Kind::Upgrades);
                    self.upgrade_unit = None;
                    self.upgrade_detail = None;
                    self.reset_upgrade_scroll();
                } else if self.selection.as_deref().is_some_and(|uid| {
                    state.research_choice(scene, uid, 0).is_some()
                        && !state.repair_pending(scene, uid)
                        && !state.construction_pending(scene, uid)
                }) {
                    self.kind = Some(Kind::Research);
                    self.research_detail = false;
                    self.index = 0;
                    if let Some(id) = self
                        .selection
                        .as_deref()
                        .and_then(|uid| state.entities.get(uid))
                        .and_then(|e| e["productionType"].as_u64())
                        .filter(|id| *id != 0)
                        && let Some(i) = warzone_app_client::interface_windows::RESEARCH_ORDER
                            .iter()
                            .position(|r| *r == id as u32)
                    {
                        self.index = i;
                        self.research_detail = true;
                    }
                } else if self.selection.as_deref().is_some_and(|uid| {
                    !state.repair_pending(scene, uid)
                        && !state.construction_pending(scene, uid)
                        && state.workshop_choice(scene, uid, 0).is_some()
                }) {
                    self.kind = Some(Kind::Production);
                    self.scroll = 0.;
                } else if self.selection.as_deref().is_some_and(|uid| {
                    scene
                        .interface
                        .as_ref()
                        .is_some_and(|c| c.symbols.contains_key("production_speedup"))
                        && scene.economy.as_ref().is_some_and(|c| {
                            self.now.checked_sub(c.time_shift).is_some_and(|wall| {
                                state.resource_speedup_quote(scene, uid, wall).is_ok()
                            })
                        })
                }) {
                    self.kind = Some(Kind::ResourceSpeedup);
                } else if self.selection.as_deref().is_some_and(|uid| {
                    state
                        .entities
                        .get(uid)
                        .is_some_and(|e| e["productionType"] == 0)
                        && scene
                            .interface
                            .as_ref()
                            .is_some_and(|c| c.symbols.contains_key("resource_production"))
                        && !state.repair_pending(scene, uid)
                        && !state.construction_pending(scene, uid)
                        && scene
                            .economy
                            .as_ref()
                            .and_then(|c| state.command(c, uid, 0))
                            .is_some()
                }) {
                    self.kind = Some(Kind::ResourceProduction);
                } else {
                    return EventResult::Key(Keycode::Return);
                }
                // Generic collect_* with itemId=0 guides to the producer's
                // menu only; the player chooses the contract themselves.
                if matches!(self.kind, Some(Kind::ResourceProduction | Kind::Production))
                    && self
                        .guide
                        .as_ref()
                        .is_some_and(|g| g.menu_only && g.uid == self.selection)
                {
                    self.guide = None;
                }
            }
            A::Produce(index) => {
                self.kind = None;
                return EventResult::Production(index);
            }
            A::Confirm => {
                if self.kind == Some(Kind::Sell) {
                    return self.confirm_sale(scene, state);
                }
                if let Some((uid, id)) = self.recipe_access.take() {
                    return EventResult::RecipeUnlock(uid, id);
                }
                return EventResult::Key(Keycode::Return);
            }
            A::Dismiss => {
                self.notice = None;
                self.purchase_receipt = None;
                self.recipe_access = None;
                if self.kind == Some(Kind::Sell) {
                    return self.cancel_sale();
                }
            }
            A::Previous => {
                self.index = self.index.saturating_sub(1);
            }
            A::Next => {
                self.index = self.index.saturating_add(1);
            }
            A::Choose(index) => {
                // PrepareToResearch ends at the research cell, before the
                // detail's paid Start action (Tutorials 0x13ba29).
                if self.kind == Some(Kind::Research)
                    && self.guide.as_ref().is_some_and(|g| {
                        matches!(g.route,warzone_app_client::quest_navigation::Route::Research(id)
                        if warzone_app_client::interface_windows::RESEARCH_ORDER.get(index)==Some(&id))
                    })
                {
                    self.guide = None;
                }
                self.index = index;
                self.research_detail = true;
            }
            A::Cancel => return EventResult::Key(Keycode::Escape),
            A::Language => self.lang_popup = !self.lang_popup,
            A::Pvp | A::DailyFight => {
                if scene.combat.as_ref().is_some_and(|c| c.pvp.is_some()) {
                    self.kind = Some(Kind::Pvp);
                    self.scroll = 0.;
                    if self.online {
                        return EventResult::PvpStatus;
                    }
                } else {
                    return EventResult::Notice(
                        msg!(ui.battles_are_not_available_yet; state.language_id()).into(),
                    );
                }
            }
            A::ShowRank => self.rank_open = !self.rank_open,
            A::VisitInfo => {}
            A::PvpHistory => {
                return if self.online {
                    EventResult::DefenceHistory
                } else {
                    EventResult::Notice(
                        msg!(ui.no_connection_to_the_server; state.language_id()).into(),
                    )
                };
            }
            A::PvpRevenge(id) => return EventResult::Revenge(id),
            A::PvpReplay(id) => return EventResult::Replay(id),
            A::VisitBase(index) => {
                if let Some(row) = self
                    .standings
                    .get(index)
                    .filter(|r| !r.own && !r.base_code.is_empty())
                {
                    return EventResult::VisitBase(row.base_code.clone());
                }
            }
            A::PvpLeagues => {
                if scene
                    .interface
                    .as_ref()
                    .is_some_and(|c| c.symbols.contains_key("leagues"))
                {
                    self.leagues_from_profile = self.kind == Some(Kind::Pvp);
                    self.kind = Some(Kind::Leagues);
                    self.league_index = warzone_app_client::interface_leagues::current(state);
                    self.scroll = 0.;
                    if self.online {
                        return EventResult::LeagueStandings;
                    }
                } else {
                    return EventResult::Notice(
                        msg!(ui.no_connection_to_the_server; state.language_id()).into(),
                    );
                }
            }
            A::LeagueSelect(index) => {
                if self.kind == Some(Kind::Leagues) && index < 4 {
                    self.league_index = index;
                    self.scroll = 0.;
                    self.scroll_velocity = 0.;
                    self.scroll_drag = None;
                }
            }
            A::LeaguesHelp => {
                if self.kind == Some(Kind::Leagues) {
                    self.kind = Some(Kind::LeaguesHelp);
                    self.scroll = 0.;
                }
            }
            A::Friends => {
                return if self.online {
                    EventResult::FriendsList
                } else {
                    EventResult::Notice(
                        msg!(ui.friends_are_available_in_multiplayer; state.language_id()).into(),
                    )
                };
            }
            A::FriendsBot => return EventResult::OpenFriendsBot,
            A::VisitFriend(index) => {
                if let Some(friend) = self.friends.players.get(index).filter(|f| f.can_visit) {
                    return EventResult::VisitBase(friend.base_code.clone());
                }
            }
            A::Facebook | A::GameCenter => {
                return EventResult::Notice(
                    msg!(ui.no_connection_to_the_service; state.language_id()).into(),
                );
            }
            A::Forum => {
                return EventResult::Notice(
                    msg!(ui.the_game_forum_is_unavailable; state.language_id()).into(),
                );
            }
            A::NextOpponent | A::ScoutOpponent | A::ResetDeployment | A::ScrollDeployment(_) => {}
            A::Support => return EventResult::OpenSupport,
            A::English | A::Russian | A::Chinese => {
                self.lang_popup = false;
                return EventResult::SetLanguage(match action {
                    A::English => 0,
                    A::Russian => 1,
                    _ => 2,
                });
            }
        }
        EventResult::Consumed
    }
    fn open_quest(&mut self, scene: &Scene, state: &State, index: usize) -> EventResult {
        // A web turn can take several frames. Keep the current view intact
        // until BeginQuestStory commits, including when switching badges.
        if let Some(q) = state.active_quests(scene).get(index)
            && state.quest_dialog_needs_commit(scene, q.id)
        {
            return EventResult::QuestStoryOpen(q.id);
        }
        self.show_quest(index);
        EventResult::Consumed
    }

    fn show_quest(&mut self, index: usize) {
        self.kind = Some(Kind::Quests);
        self.index = index;
        self.lang_popup = false;
        self.scroll = 0.;
        self.scroll_velocity = 0.;
        self.scroll_drag = None;
    }

    pub(crate) fn quest_story_committed(&mut self, scene: &Scene, state: &State, id: u32) {
        // The authoritative list can change while the request is in flight.
        if let Some(index) = state.active_quests(scene).iter().position(|q| q.id == id) {
            self.show_quest(index);
        }
    }

    fn count(&self, scene: &Scene, state: &State) -> usize {
        match self.kind {
            Some(Kind::Settings) => 2,
            Some(Kind::Missions) => scene.combat.as_ref().map_or(0, |c| c.campaign().count()),
            Some(Kind::Quests) => state.active_quests(scene).len(),
            Some(Kind::Shop) => state.shop_items(scene).len(),
            Some(Kind::Construction) => state.building_items(scene).len(),
            Some(Kind::Inventory) => state
                .inventory
                .values()
                .filter(|n| **n > 0)
                .count()
                .div_ceil(5)
                .max(1),
            _ => 1,
        }
    }
    fn action(&self, scene: &Scene, state: &State) -> EventResult {
        match self.kind {
            Some(Kind::Pvp)
                if self.online
                    && state.mission_paused()
                    && state
                        .mission
                        .as_ref()
                        .is_some_and(|m| m.battle.mission == warzone_app_client::online::RAID) =>
            {
                EventResult::OpenMission(warzone_app_client::online::RAID.into())
            }
            Some(Kind::Pvp)
                if self.online
                    && state
                        .systems
                        .as_ref()
                        .is_some_and(|p| p.flag("TutorialPVPComplete")) =>
            {
                EventResult::FindOpponent
            }
            Some(Kind::Pvp) => EventResult::OpenMission("pvptutorial_1".into()),
            Some(Kind::Settings) => EventResult::ToggleAudio(
                if self.index.is_multiple_of(2) {
                    "playMusic"
                } else {
                    "playSound"
                }
                .into(),
            ),
            Some(Kind::Missions) => scene
                .combat
                .as_ref()
                .and_then(|c| {
                    c.campaign_names()
                        .nth(self.index % c.campaign().count().max(1))
                })
                .map_or(EventResult::Consumed, |k| {
                    EventResult::OpenMission(k.clone())
                }),
            Some(Kind::Sell) => self
                .sell_uid
                .as_ref()
                .map_or(EventResult::Consumed, |uid| EventResult::Sell(uid.clone())),
            Some(Kind::Construction) => {
                let items = state.building_items(scene);
                items
                    .get(self.index % items.len().max(1))
                    .map_or(EventResult::Consumed, |b| EventResult::PlanBuilding(b.id))
            }
            Some(Kind::Quests) => {
                let ids = state.active_quests(scene);
                ids.get(self.index % ids.len().max(1))
                    .map_or(EventResult::Consumed, |q| EventResult::Claim(q.id))
            }
            Some(Kind::Shop) => {
                let ids = state.shop_items(scene);
                ids.get(self.index % ids.len().max(1))
                    .map_or(EventResult::Consumed, |q| EventResult::Buy(q.id))
            }
            _ => EventResult::Consumed,
        }
    }
    fn event_view(
        &self,
        event: &Event,
        scene: &Scene,
        state: &State,
        camera: &Camera,
    ) -> Option<warzone_app_client::interface::View> {
        // HUD/window hits precede map markers. Do not build hundreds of marker
        // drawings just to discover that the pointer is over Inventory/Settings.
        let empty = warzone_app_client::interface::View::default();
        let mut view = self.original_view_with_markers(scene, state, camera, Some(&empty))?;
        if self.kind.is_none()
            && !self.editing
            && !view.modal
            && let Event::MouseButtonDown { x, y, .. } | Event::MouseButtonUp { x, y, .. } = event
            && matches!(
                view.hit(*x, *y),
                None | Some(warzone_app_client::interface::Action::LandOpen(_))
            )
        {
            view.hits
                .splice(0..0, self.world_markers(scene, state, camera).hits);
        }
        Some(view)
    }
    pub fn event(
        &mut self,
        event: &Event,
        camera: &Camera,
        scene: &Scene,
        state: &State,
    ) -> EventResult {
        // The rank label belongs to the HUD. Dismissing it must not take
        // ownership of the gesture that starts on a building or another button.
        if self.rank_open {
            match event {
                Event::MouseButtonDown { x, y, .. } => {
                    self.rank_open = self
                        .event_view(event, scene, state, camera)
                        .and_then(|view| view.hit(*x, *y))
                        == Some(warzone_app_client::interface::Action::ShowRank);
                }
                Event::KeyDown {
                    keycode: Some(Keycode::Escape),
                    repeat: false,
                    ..
                } if self.kind.is_none() => {
                    self.rank_open = false;
                    return EventResult::Consumed;
                }
                Event::KeyDown { .. } => self.rank_open = false,
                _ => {}
            }
        }
        self.press_feedback.observe(event, self.native_press);
        self.viewport_scale = warzone_app_client::hud::scale(camera);
        match event {
            Event::MouseButtonDown { x, y, .. }
            | Event::MouseButtonUp { x, y, .. }
            | Event::MouseMotion { x, y, .. } => self.native_pointer = [*x as f64, *y as f64],
            _ => {}
        }
        if self.animate_bottom
            && matches!(
                event,
                Event::MouseButtonDown { .. }
                    | Event::MouseButtonUp { .. }
                    | Event::MouseMotion { .. }
            )
            && self
                .bottom_motion
                .borrow()
                .blocks_point(self.animation_seconds, self.native_pointer)
        {
            return EventResult::Consumed;
        }
        self.story_motion
            .observe(scene, state, true, self.animation_seconds);
        if self.level_up.is_some() || self.league_award.is_some() {
            use warzone_app_client::interface::Action as A;
            return match event {
                Event::KeyDown {
                    keycode: Some(Keycode::Return | Keycode::Escape | Keycode::Space),
                    repeat: false,
                    ..
                } => self.native_action(A::Close, scene, state),
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    let v = self.original_view(scene, state, camera);
                    self.scroll_maximum = v.as_ref().map(|v| v.scroll_max);
                    self.native_press = v.and_then(|v| v.hit(*x, *y));
                    if self.native_press.is_none() {
                        self.scroll_drag = Some((*x, self.scroll));
                        self.scroll_velocity = 0.;
                    }
                    EventResult::Consumed
                }
                Event::MouseMotion { x, .. } => {
                    if let Some((start, offset)) = self.scroll_drag {
                        self.scroll = warzone_app_client::scroll_motion::rubber(
                            offset + (start - *x) as f64,
                            self.scroll_maximum.unwrap_or(0.),
                            camera.width as f64,
                        );
                    }
                    EventResult::Consumed
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    if self.scroll_drag.take().is_some() {
                        return EventResult::Consumed;
                    }
                    let hit = self
                        .original_view(scene, state, camera)
                        .and_then(|v| v.hit(*x, *y));
                    let pressed = self.native_press.take();
                    if let Some(action) = hit.filter(|_| hit == pressed) {
                        self.button_taps += 1;
                        self.native_action(action, scene, state)
                    } else {
                        EventResult::Consumed
                    }
                }
                Event::MouseWheel { x, y, .. } => {
                    let maximum = self
                        .original_view(scene, state, camera)
                        .map_or(0., |v| v.scroll_max);
                    self.scroll_maximum = Some(maximum);
                    self.scroll =
                        (self.scroll + ((*x as f64) - (*y as f64)) * 60.).clamp(0., maximum);
                    EventResult::Consumed
                }
                _ => EventResult::Consumed,
            };
        }
        if self.quest_scrolling() {
            if matches!(
                event,
                Event::KeyDown {
                    keycode: Some(Keycode::Escape),
                    repeat: false,
                    ..
                }
            ) {
                self.guide = None;
                return EventResult::Consumed;
            }
            if matches!(
                event,
                Event::MouseButtonDown { .. }
                    | Event::MouseButtonUp { .. }
                    | Event::MouseMotion { .. }
                    | Event::MouseWheel { .. }
                    | Event::KeyDown { .. }
                    | Event::KeyUp { .. }
            ) {
                return EventResult::Consumed;
            }
        }

        if self.training_intro.is_some() {
            return match event {
                Event::KeyDown {
                    keycode: Some(Keycode::Return | Keycode::Space),
                    repeat: false,
                    ..
                }
                | Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    ..
                } => {
                    let (source, id) = self.training_intro.take().unwrap();
                    EventResult::ObjectTraining(source, id)
                }
                _ => EventResult::Consumed,
            };
        }
        if (self.speedup_payment.is_some()
            || self.cancel_confirmation.is_some()
            || self.land_payment.is_some()
            || self.truce_payment.is_some()
            || self.unit_payment.is_some())
            && let Event::KeyDown {
                keycode: Some(key @ (Keycode::Escape | Keycode::Return)),
                repeat: false,
                ..
            } = event
        {
            if *key == Keycode::Return
                && self.kind == Some(Kind::ResourceSpeedup)
                && self
                    .event_view(event, scene, state, camera)
                    .is_none_or(|view| {
                        !view
                            .hits
                            .iter()
                            .any(|h| h.action == warzone_app_client::interface::Action::Confirm)
                    })
            {
                return EventResult::Consumed;
            }
            return self.native_action(
                if *key == Keycode::Return {
                    warzone_app_client::interface::Action::Confirm
                } else {
                    warzone_app_client::interface::Action::Dismiss
                },
                scene,
                state,
            );
        }
        if self.speedup_payment.is_none()
            && self.cancel_confirmation.is_none()
            && self.land_payment.is_none()
            && self.truce_payment.is_none()
            && self.unit_payment.is_none()
            && self.production_shortfall.is_none()
            && self.guide_pointer(event, scene, state, camera)
        {
            return EventResult::Consumed;
        }
        if state.quest_story().ok().flatten().is_some() {
            if !self.story_input_ready() {
                return EventResult::Consumed;
            }
            return match event {
                Event::KeyDown {
                    keycode: Some(Keycode::Return | Keycode::Space),
                    repeat: false,
                    ..
                } => EventResult::QuestStoryNext,
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    ..
                } => {
                    self.native_press = Some(warzone_app_client::interface::Action::Confirm);
                    EventResult::Consumed
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    ..
                } => {
                    if self.native_press.take().is_some() {
                        EventResult::QuestStoryNext
                    } else {
                        EventResult::Consumed
                    }
                }
                _ => EventResult::Consumed,
            };
        }

        if self.material_info.is_some()
            && matches!(
                event,
                Event::KeyDown {
                    keycode: Some(Keycode::Escape | Keycode::Return),
                    repeat: false,
                    ..
                }
            )
        {
            self.material_info = None;
            return EventResult::Consumed;
        }
        if (self.build_shortfall.is_some()
            || self.production_shortfall.is_some()
            || self.material_payment.is_some())
            && matches!(
                event,
                Event::KeyDown {
                    keycode: Some(Keycode::Return | Keycode::Escape),
                    repeat: false,
                    ..
                }
            )
        {
            return self.native_action(
                if matches!(
                    event,
                    Event::KeyDown {
                        keycode: Some(Keycode::Return),
                        ..
                    }
                ) {
                    warzone_app_client::interface::Action::Confirm
                } else {
                    warzone_app_client::interface::Action::Dismiss
                },
                scene,
                state,
            );
        }
        if self.recipe_access.is_some() {
            if matches!(
                event,
                Event::KeyDown {
                    keycode: Some(Keycode::Escape),
                    repeat: false,
                    ..
                }
            ) {
                self.recipe_access = None;
                return EventResult::Consumed;
            }
            if matches!(
                event,
                Event::KeyDown {
                    keycode: Some(Keycode::Return),
                    repeat: false,
                    ..
                }
            ) {
                return self.native_action(
                    warzone_app_client::interface::Action::Confirm,
                    scene,
                    state,
                );
            }
        }
        if self.notice.is_some()
            && matches!(
                event,
                Event::KeyDown {
                    keycode: Some(Keycode::Escape | Keycode::Return),
                    repeat: false,
                    ..
                }
            )
        {
            if let Some(target) = &self.capacity_target {
                let enter = matches!(
                    event,
                    Event::KeyDown {
                        keycode: Some(Keycode::Return),
                        ..
                    }
                );
                // The loss dialog requires an explicit press of Collect.
                // Its normal Enter action would open a hidden shop button.
                if target.partial.is_some() && enter {
                    return EventResult::Consumed;
                }
                return self.native_action(
                    if enter {
                        warzone_app_client::interface::Action::Confirm
                    } else {
                        warzone_app_client::interface::Action::Dismiss
                    },
                    scene,
                    state,
                );
            }
            self.notice = None;
            self.purchase_receipt = None;
            return EventResult::Consumed;
        }
        let requested = if self.notice.is_some()
            || self.speedup_payment.is_some()
            || self.cancel_confirmation.is_some()
            || self.land_payment.is_some()
            || self.recipe_access.is_some()
            || self.build_shortfall.is_some()
            || self.production_shortfall.is_some()
            || self.material_payment.is_some()
            || self.truce_payment.is_some()
            || self.unit_payment.is_some()
        {
            None
        } else {
            match event {
                Event::KeyDown {
                    keycode: Some(Keycode::F2),
                    repeat: false,
                    ..
                } => Some(Kind::Settings),
                Event::KeyDown {
                    keycode: Some(Keycode::F5),
                    repeat: false,
                    ..
                } => Some(Kind::Missions),
                Event::KeyDown {
                    keycode: Some(Keycode::C),
                    repeat: false,
                    ..
                } => Some(Kind::Construction),
                Event::KeyDown {
                    keycode: Some(Keycode::Q),
                    repeat: false,
                    ..
                } => Some(Kind::Quests),
                Event::KeyDown {
                    keycode: Some(Keycode::I),
                    repeat: false,
                    ..
                } => Some(Kind::Inventory),
                Event::KeyDown {
                    keycode: Some(Keycode::B),
                    repeat: false,
                    ..
                } => Some(Kind::Shop),
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } if scene.interface.is_none() => {
                    crate::render::navigation_hit(scene, camera, *x, *y)
                }
                _ => None,
            }
        };
        if let Some(kind) = requested {
            if self.kind == Some(Kind::Sell) {
                return EventResult::Consumed;
            }
            if kind == Kind::Quests && self.kind != Some(kind) {
                self.pressed = None;
                self.native_press = None;
                let index = self.index % state.active_quests(scene).len().max(1);
                return self.open_quest(scene, state, index);
            }
            self.kind = if self.kind == Some(kind) {
                None
            } else {
                Some(kind)
            };
            if kind == Kind::Inventory {
                self.inventory_tab = None;
                self.inventory_page = 0;
            }
            self.shop_tab = if kind == Kind::Shop { 7 } else { 2 };
            if kind == Kind::Missions && self.kind.is_some() {
                self.index = Self::next_mission(scene, state);
                self.mission_briefing = false;
                self.mission_offset = None;
                self.mission_pan = None;
            }
            self.pressed = None;
            self.native_press = None;
            self.scroll = 0.;
            self.lang_popup = false;
            return EventResult::Consumed;
        }
        if scene.interface.is_some()
            && (self.notice.is_some()
                || self.recipe_access.is_some()
                || (self.kind == Some(Kind::Missions)
                    && warzone_app_client::interface_campaign::available(scene))
                || self.kind.is_none()
                || (scene.shop.is_some()
                    && matches!(self.kind, Some(Kind::Construction | Kind::Shop)))
                || (self.kind == Some(Kind::Quests)
                    && scene
                        .interface
                        .as_ref()
                        .is_some_and(|c| c.symbols.contains_key("quests")))
                || matches!(
                    self.kind,
                    Some(
                        Kind::Land
                            | Kind::Sell
                            | Kind::Achievements
                            | Kind::Leagues
                            | Kind::LeaguesHelp
                            | Kind::Energy
                            | Kind::Daily
                            | Kind::Pvp
                            | Kind::Defences
                            | Kind::Friends
                            | Kind::Inventory
                            | Kind::Settings
                            | Kind::Production
                            | Kind::Mid
                            | Kind::Hospital
                            | Kind::Research
                            | Kind::Upgrades
                            | Kind::ResourceProduction
                            | Kind::ResourceSpeedup
                    )
                ))
        {
            if self.kind == Some(Kind::Missions) && self.notice.is_none() {
                match event {
                    Event::KeyDown {
                        keycode: Some(Keycode::Escape),
                        repeat: false,
                        ..
                    } => {
                        return self.native_action(
                            warzone_app_client::interface::Action::Close,
                            scene,
                            state,
                        );
                    }
                    Event::KeyDown {
                        keycode: Some(Keycode::Return),
                        repeat: false,
                        ..
                    } => {
                        // An explicit second Enter still means Start while the
                        // camera is travelling. A repeated pointer tap never does.
                        if self.mission_briefing
                            || self.mission_pan.as_ref().is_some_and(|p| p.open_briefing)
                        {
                            let allowed = scene
                                .combat
                                .as_ref()
                                .and_then(|c| c.campaign().nth(self.index))
                                .is_some_and(|m| state.mission_access(scene, &m.mission).is_ok());
                            return if allowed {
                                self.action(scene, state)
                            } else {
                                EventResult::Consumed
                            };
                        }
                        return self.native_action(
                            warzone_app_client::interface::Action::MissionSelect(self.index),
                            scene,
                            state,
                        );
                    }
                    Event::KeyDown {
                        keycode: Some(key @ (Keycode::Left | Keycode::Right | Keycode::Tab)),
                        repeat: false,
                        ..
                    } => {
                        let n = self.count(scene, state).max(1);
                        self.index =
                            (self.index + if *key == Keycode::Left { n - 1 } else { 1 }) % n;
                        if !self.mission_briefing {
                            self.pan_to_mission(false);
                        }
                        return EventResult::Consumed;
                    }
                    _ => {}
                }
            }
            let view = self.event_view(event, scene, state, camera).unwrap();
            self.sweep_rewards(event, scene, camera, Some(&view));
            if let Some(start) = self.marker_press {
                if self.kind.is_none()
                    && !self.editing
                    && !view.modal
                    && matches!(
                        self.native_press,
                        Some(
                            warzone_app_client::interface::Action::ObjectSelect(_)
                                | warzone_app_client::interface::Action::ObjectPrimary(_)
                                | warzone_app_client::interface::Action::RecoverUnit(_)
                        )
                    )
                {
                    match event {
                        Event::MouseMotion {
                            x, y, mousestate, ..
                        } => {
                            if !mousestate.left() {
                                self.cancel_pointer();
                                return EventResult::Pass;
                            }
                            if (*x - start[0]).abs() + (*y - start[1]).abs()
                                > crate::input_events::slop(5)
                            {
                                // The map takes ownership for the rest of this
                                // gesture, including a release over another HUD item.
                                let locked = self.guide_map_locked();
                                self.cancel_pointer();
                                return if locked {
                                    EventResult::Consumed
                                } else {
                                    EventResult::MapDrag(start)
                                };
                            }
                            return EventResult::Consumed;
                        }
                        Event::MouseButtonUp {
                            mouse_btn: MouseButton::Left,
                            x,
                            y,
                            ..
                        } => {
                            self.marker_press = None;
                            // A displaced release without a motion event is not a tap.
                            if (*x - start[0]).abs() + (*y - start[1]).abs()
                                > crate::input_events::slop(5)
                            {
                                self.cancel_pointer();
                                return EventResult::Consumed;
                            }
                        }
                        _ => {}
                    }
                } else {
                    self.cancel_pointer();
                }
            }
            self.scroll_maximum = Some(view.scroll_max);
            let scroll_allowed = self.notice.is_none()
                && self.material_payment.is_none()
                && !(self.kind == Some(Kind::Upgrades) && self.upgrade_detail.is_some());
            if self.kind == Some(Kind::Sell)
                && matches!(
                    event,
                    Event::KeyDown {
                        keycode: Some(Keycode::Return),
                        repeat: false,
                        ..
                    }
                )
            {
                return self.confirm_sale(scene, state);
            }
            match event {
                Event::Quit { .. } | Event::Window { .. } => return EventResult::Pass,
                Event::KeyDown {
                    keycode: Some(Keycode::Escape),
                    repeat: false,
                    ..
                } if view.modal => {
                    if self.kind == Some(Kind::Sell) {
                        return self.cancel_sale();
                    }
                    if self.kind == Some(Kind::Defences) {
                        self.kind = Some(Kind::Pvp);
                        self.scroll = 0.;
                        return EventResult::Consumed;
                    }
                    if matches!(self.kind, Some(Kind::Leagues | Kind::LeaguesHelp)) {
                        return self.native_action(
                            warzone_app_client::interface::Action::Close,
                            scene,
                            state,
                        );
                    }
                    if self.kind == Some(Kind::Upgrades) {
                        self.close_upgrades();
                    } else if self.kind == Some(Kind::Research) && self.research_detail {
                        self.research_detail = false;
                    } else {
                        self.kind = None;
                    }
                    self.lang_popup = false;
                    return EventResult::Consumed;
                }
                Event::MouseWheel { y, .. }
                    if matches!(
                        self.kind,
                        Some(
                            Kind::Production
                                | Kind::Quests
                                | Kind::LeaguesHelp
                                | Kind::Leagues
                                | Kind::Defences
                                | Kind::Friends
                                | Kind::Achievements
                                | Kind::Construction
                                | Kind::Shop
                                | Kind::Upgrades
                        )
                    ) && scroll_allowed =>
                {
                    let distance = if self.kind == Some(Kind::LeaguesHelp) {
                        warzone_app_client::interface_leagues::page_width(scene, camera)
                            .unwrap_or(50.)
                    } else {
                        50.
                    };
                    if self.kind == Some(Kind::LeaguesHelp) {
                        self.scroll_page_target = Some(
                            (self.scroll_page_target.unwrap_or(self.scroll) - *y as f64 * distance)
                                .clamp(0., view.scroll_max),
                        );
                        self.scroll_velocity = 0.;
                    } else {
                        self.scroll =
                            (self.scroll - *y as f64 * distance).clamp(0., view.scroll_max);
                    }
                    return EventResult::Consumed;
                }
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    self.native_press = view.hit(*x, *y);
                    self.marker_press = None;
                    if let Some(warzone_app_client::interface::Action::FallingPickup(
                        sequence,
                        id,
                        instance,
                    )) = self.native_press
                    {
                        // A moving piece may no longer be under the finger at
                        // release. Keep ownership so the tap never hits the map.
                        self.reward_motion
                            .pickup(sequence, id, instance, self.animation_seconds);
                        return EventResult::Consumed;
                    }
                    if matches!(
                        self.native_press,
                        Some(
                            warzone_app_client::interface::Action::ObjectSelect(_)
                                | warzone_app_client::interface::Action::ObjectPrimary(_)
                                | warzone_app_client::interface::Action::RecoverUnit(_)
                        )
                    ) {
                        // Defer the click: this world overlay can start a map pan.
                        self.marker_press = Some([*x, *y]);
                        return EventResult::Consumed;
                    }
                    if self.native_press.is_some() {
                        self.button_taps += 1;
                    }
                    if matches!(
                        self.kind,
                        Some(
                            Kind::Production
                                | Kind::Quests
                                | Kind::LeaguesHelp
                                | Kind::Leagues
                                | Kind::Defences
                                | Kind::Friends
                                | Kind::Achievements
                                | Kind::Construction
                                | Kind::Shop
                                | Kind::Upgrades
                        )
                    ) && scroll_allowed
                        && (self.kind != Some(Kind::Friends) || view.scroll_max > 0.)
                        && view.draws.iter().filter_map(|d| d.clip).any(|r| {
                            warzone_app_client::interface::contains(r, [*x as f64, *y as f64])
                        })
                        && (self.kind != Some(Kind::LeaguesHelp)
                            || warzone_app_client::interface_leagues::clip(scene, camera)
                                .is_some_and(|r| {
                                    warzone_app_client::interface::contains(
                                        r,
                                        [*x as f64, *y as f64],
                                    )
                                }))
                        && (self.kind != Some(Kind::Achievements)
                            || view
                                .draws
                                .iter()
                                .find(|d| d.node.id == "achiev_title")
                                .and_then(|d| d.clip)
                                .is_some_and(|r| {
                                    warzone_app_client::interface::contains(
                                        r,
                                        [*x as f64, *y as f64],
                                    )
                                }))
                    {
                        self.scroll_drag = Some((
                            if matches!(
                                self.kind,
                                Some(
                                    Kind::Quests
                                        | Kind::Achievements
                                        | Kind::Leagues
                                        | Kind::Defences
                                        | Kind::Friends
                                )
                            ) {
                                *y
                            } else {
                                *x
                            },
                            self.scroll,
                        ));
                        self.scroll_velocity = 0.;
                        self.scroll_page_target = None;
                        self.scroll_sample = Some((std::time::Instant::now(), self.scroll));
                    }
                    if self.kind == Some(Kind::Missions)
                        && !self.mission_briefing
                        && self.notice.is_none()
                    {
                        // Freeze under the pointer before hit testing the release.
                        // A manual drag also cancels a pending mission briefing.
                        self.mission_pan = None;
                        self.mission_drag = Some((
                            *x,
                            *y,
                            warzone_app_client::interface_campaign::clamp_offset(
                                scene,
                                camera,
                                self.mission_offset.unwrap_or_else(
                                    warzone_app_client::interface_campaign::initial_offset,
                                ),
                            ),
                        ));
                    }
                    if self.native_press.is_some()
                        || self.scroll_drag.is_some()
                        || view.blocks(*x, *y)
                    {
                        return EventResult::Consumed;
                    }
                }
                Event::MouseMotion { x, y, .. }
                    if self.kind == Some(Kind::Missions)
                        && !self.mission_briefing
                        && self.notice.is_none() =>
                {
                    if let Some((sx, sy, offset)) = self.mission_drag
                        && (*x - sx).abs() + (*y - sy).abs() > crate::input_events::slop(5)
                    {
                        let scale = warzone_app_client::hud::scale(camera);
                        self.mission_offset =
                            Some(warzone_app_client::interface_campaign::clamp_offset(
                                scene,
                                camera,
                                [
                                    offset[0] + (sx - *x) as f64 / scale,
                                    offset[1] + (sy - *y) as f64 / scale,
                                ],
                            ));
                        self.native_press = None;
                    }
                    return EventResult::Consumed;
                }
                Event::MouseMotion { x, y, .. }
                    if matches!(
                        self.kind,
                        Some(
                            Kind::Production
                                | Kind::Quests
                                | Kind::LeaguesHelp
                                | Kind::Leagues
                                | Kind::Defences
                                | Kind::Friends
                                | Kind::Achievements
                                | Kind::Construction
                                | Kind::Shop
                                | Kind::Upgrades
                        )
                    ) && scroll_allowed =>
                {
                    if let Some((start, scroll)) = self.scroll_drag {
                        let delta = start
                            - if matches!(
                                self.kind,
                                Some(
                                    Kind::Quests
                                        | Kind::Achievements
                                        | Kind::Leagues
                                        | Kind::Defences
                                        | Kind::Friends
                                )
                            ) {
                                *y
                            } else {
                                *x
                            };
                        if delta.abs() > crate::input_events::slop(5) {
                            self.native_press = None;
                            let extent = if matches!(
                                self.kind,
                                Some(
                                    Kind::Quests
                                        | Kind::Achievements
                                        | Kind::Leagues
                                        | Kind::Defences
                                        | Kind::Friends
                                )
                            ) {
                                camera.height
                            } else {
                                camera.width
                            } as f64;
                            self.scroll = warzone_app_client::scroll_motion::rubber(
                                scroll + delta as f64,
                                view.scroll_max,
                                extent,
                            );
                            let now = std::time::Instant::now();
                            if let Some((at, last)) = self.scroll_sample {
                                let dt = now.duration_since(at).as_secs_f64();
                                if dt >= 1. / 240. {
                                    self.scroll_velocity =
                                        ((self.scroll - last) / dt).clamp(-6000., 6000.);
                                    self.scroll_sample = Some((now, self.scroll));
                                }
                            }
                        }
                    }
                    return EventResult::Consumed;
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } => {
                    if self.kind == Some(Kind::LeaguesHelp)
                        && self.scroll_drag.is_some()
                        && let Some(w) =
                            warzone_app_client::interface_leagues::page_width(scene, camera)
                    {
                        self.scroll_page_target = Some((self.scroll / w).round().clamp(0., 4.) * w);
                        self.scroll_velocity = 0.;
                    }
                    self.scroll_drag = None;
                    if self
                        .scroll_sample
                        .is_some_and(|(t, _)| t.elapsed().as_secs_f64() > 0.12)
                    {
                        self.scroll_velocity = 0.;
                    }
                    self.scroll_sample = None;
                    self.mission_drag = None;
                    let pressed = self.native_press.take();
                    if let Some(action) = pressed.filter(|_| pressed == view.hit(*x, *y)) {
                        if matches!(
                            action,
                            warzone_app_client::interface::Action::ObjectSelect(_)
                                | warzone_app_client::interface::Action::ObjectPrimary(_)
                                | warzone_app_client::interface::Action::RecoverUnit(_)
                        ) {
                            self.button_taps += 1;
                        }
                        return self.native_action(action, scene, state);
                    }
                    if pressed.is_some() || view.blocks(*x, *y) {
                        return EventResult::Consumed;
                    }
                }
                _ => {}
            }
            if view.modal {
                return EventResult::Consumed;
            }
            let point = match event {
                Event::MouseButtonDown { x, y, .. }
                | Event::MouseButtonUp { x, y, .. }
                | Event::MouseMotion { x, y, .. } => Some((*x, *y)),
                _ => None,
            };
            if point
                .is_some_and(|(x, y)| warzone_app_client::hud::blocks_point(scene, camera, x, y))
            {
                return EventResult::Consumed;
            }
            return EventResult::Pass;
        }
        if self.kind.is_none() {
            let y = match event {
                Event::MouseButtonDown { y, .. }
                | Event::MouseButtonUp { y, .. }
                | Event::MouseMotion { y, .. } => Some(*y),
                _ => None,
            };
            if y.is_some_and(|y| y >= 0 && y < warzone_app_client::hud::height(scene, camera)) {
                return EventResult::Consumed;
            }
            return EventResult::Pass;
        }
        let n = self.count(scene, state).max(1);
        let l = modal_layout(camera);
        let hit = |x, y| {
            let p = Point::new(x, y);
            if l.close.contains_point(p) {
                Some(0)
            } else if l.previous.contains_point(p) {
                Some(1)
            } else if l.next.contains_point(p) {
                Some(2)
            } else if l.claim.contains_point(p) {
                Some(3)
            } else {
                None
            }
        };
        let mut index = self.index;
        match event {
            Event::Quit { .. } | Event::Window { .. } => return EventResult::Pass,
            Event::KeyDown {
                keycode: Some(Keycode::Escape),
                repeat: false,
                ..
            } => {
                self.kind = None;
            }
            Event::KeyDown {
                keycode: Some(Keycode::Left),
                repeat: false,
                ..
            } => index = (index % n + n - 1) % n,
            Event::KeyDown {
                keycode: Some(Keycode::Right),
                repeat: false,
                ..
            } => index = (index % n + 1) % n,
            Event::KeyDown {
                keycode: Some(Keycode::Return),
                repeat: false,
                ..
            } => return self.action(scene, state),
            Event::MouseButtonDown {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => self.pressed = hit(*x, *y),
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                let pressed = self.pressed.take();
                if pressed.is_some() && pressed == hit(*x, *y) {
                    match pressed {
                        Some(0) => self.kind = None,
                        Some(1) => index = (index % n + n - 1) % n,
                        Some(2) => index = (index % n + 1) % n,
                        Some(3) => return self.action(scene, state),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if self.kind == Some(Kind::Quests) && index != self.index {
            return self.open_quest(scene, state, index);
        }
        self.index = index;
        EventResult::Consumed
    }
    pub fn view(&self, scene: &Scene, state: &State, now: i64) -> Option<PanelView> {
        // A retained MessageBox owns the modal layer. Legacy panels must not
        // be painted over it (campaign panels have not yet been replaced).
        if self.notice.is_some() && scene.interface.is_some() {
            return None;
        }
        let kind = self.kind?;
        if kind == Kind::Missions && warzone_app_client::interface_campaign::available(scene) {
            return None;
        }
        if scene.shop.is_some() && matches!(kind, Kind::Construction | Kind::Shop) {
            return None;
        }
        if kind == Kind::Quests
            && scene
                .interface
                .as_ref()
                .is_some_and(|c| c.symbols.contains_key("quests"))
        {
            return None;
        }
        if scene.interface.is_some()
            && matches!(
                kind,
                Kind::Land
                    | Kind::Sell
                    | Kind::Inventory
                    | Kind::Settings
                    | Kind::Production
                    | Kind::Mid
                    | Kind::Hospital
                    | Kind::Research
                    | Kind::Upgrades
                    | Kind::ResourceProduction
                    | Kind::ResourceSpeedup
            )
        {
            return None;
        }
        let base = PanelView {
            section: String::new(),
            title: String::new(),
            rows: vec![],
            awards: String::new(),
            index: 0,
            total: 0,
            ready: false,
            primary_label: String::new(),
        };
        Some(match kind {
            Kind::Daily
            | Kind::Pvp
            | Kind::Defences
            | Kind::Friends
            | Kind::Energy
            | Kind::Achievements
            | Kind::Leagues
            | Kind::LeaguesHelp => {
                return None;
            }
            Kind::Settings => {
                let music = self.index.is_multiple_of(2);
                let key = if music { "playMusic" } else { "playSound" };
                PanelView {
                    section: msg!(ui.settings; state.language_id()).into(),
                    title: if music {
                        msg!(ui.music; state.language_id())
                    } else {
                        msg!(ui.sound_effects; state.language_id())
                    }
                    .into(),
                    rows: vec![
                        format_msg!(
                            ui.current_setting,
                            state.language_id(),
                            if state.audio_enabled(key) {
                                msg!(ui.enabled; state.language_id())
                            } else {
                                msg!(ui.disabled; state.language_id())
                            }
                        ),
                        msg!(ui.audio_shortcuts; state.language_id()).into(),
                    ],
                    primary_label: if state.audio_enabled(key) {
                        msg!(ui.disable_enter; state.language_id())
                    } else {
                        msg!(ui.enable_enter; state.language_id())
                    }
                    .into(),
                    index: self.index % 2 + 1,
                    total: 2,
                    ready: true,
                    ..base
                }
            }
            Kind::Missions => {
                let mission = scene
                    .combat
                    .as_ref()
                    .and_then(|c| c.campaign().nth(self.index % c.campaign().count().max(1)));
                if let Some(m) = mission {
                    let replay = state
                        .systems
                        .as_ref()
                        .is_some_and(|p| p.flag(&format!("Mission-{}", m.mission_id)));
                    PanelView {
                        section: msg!(ui.missions; state.language_id()).into(),
                        title: m.title.clone(),
                        rows: vec![
                            format_msg!(
                                ui.army_squads_available_required,
                                state.language_id(),
                                state.mission_roster(scene).len(),
                                m.min_descent
                            ),
                            msg!(ui.deployment_hint; state.language_id()).into(),
                            msg!(ui.each_action_costs_energy_lost_squads_stay; state.language_id())
                                .into(),
                            if replay {
                                msg!(ui.mission_replay; state.language_id()).into()
                            } else {
                                m.awards
                                    .iter()
                                    .map(|a| format!("{} {}", a.count, resource_name(&a.kind)))
                                    .collect::<Vec<_>>()
                                    .join(" · ")
                            },
                        ],
                        index: self.index
                            % scene.combat.as_ref().unwrap().campaign().count().max(1)
                            + 1,
                        total: scene.combat.as_ref().unwrap().campaign().count(),
                        awards: state
                            .mission_access(scene, &m.mission)
                            .err()
                            .unwrap_or_default(),
                        ready: state.mission_access(scene, &m.mission).is_ok()
                            && state.mission_roster(scene).len() >= m.min_descent,
                        primary_label: msg!(ui.deploy_enter; state.language_id()).into(),
                    }
                } else {
                    PanelView {
                        section: msg!(ui.missions; state.language_id()).into(),
                        title: msg!(ui.no_missions_available_in_this_pack; state.language_id())
                            .into(),
                        ..base
                    }
                }
            }
            Kind::Sell => {
                let uid = self.sell_uid.as_deref().unwrap_or("");
                let quote = state.sale_quote(scene, uid);
                let name = state
                    .entities
                    .get(uid)
                    .and_then(|v| {
                        scene
                            .world
                            .as_ref()?
                            .catalog
                            .get(&(v["type"].as_u64()? as u32))
                    })
                    .map_or(msg!(ui.object; state.language_id()), |d| d.name.as_str());
                PanelView {
                    section: msg!(ui.sell_object; state.language_id()).into(),
                    title: format_msg!(ui.sell_name, state.language_id(), name = name),
                    rows: vec![
                        msg!(ui.sell_removal_hint; state.language_id()).into(),
                        msg!(ui.current_production_will_be_lost; state.language_id()).into(),
                        msg!(ui.sell_capacity_hint; state.language_id()).into(),
                        msg!(ui.esc_to_cancel_sale; state.language_id()).into(),
                    ],
                    awards: quote.as_ref().map_or_else(
                        |e| e.clone(),
                        |p| format_msg!(ui.refund_p_coins, state.language_id(), p = p),
                    ),
                    ready: quote.is_ok(),
                    primary_label: msg!(ui.sell_enter; state.language_id()).into(),
                    ..base
                }
            }
            Kind::Construction => {
                let items = state.building_items(scene);
                let n = items.len();
                if let Some(b) = items.get(self.index % n.max(1)) {
                    let name = scene.world.as_ref().unwrap().catalog[&b.id].name.clone();
                    let reason = state.building_offer(scene, b.id).err();
                    PanelView {
                        section: msg!(ui.construction; state.language_id()).into(),
                        title: name,
                        index: self.index % n + 1,
                        total: n,
                        rows: vec![
                            format_msg!(
                                ui.level_required,
                                state.language_id(),
                                state.resources["level"],
                                b.min_level
                            ),
                            format_msg!(
                                ui.built_and_in_progress_available,
                                state.language_id(),
                                state.building_count(b.id),
                                state.building_access(b)
                            ),
                            format_msg!(
                                ui.construction_time_sec,
                                state.language_id(),
                                b.seconds(state.building_count(b.id))
                            ),
                            reason.clone().unwrap_or_else(|| {
                                msg!(ui.choose_a_spot_on_your_base_you; state.language_id()).into()
                            }),
                        ],
                        awards: format_msg!(
                            ui.price,
                            state.language_id(),
                            b.cost_for(state.building_count(b.id))
                                .iter()
                                .map(|(k, v)| format!("{v} {}", resource_name(k)))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        ready: reason.is_none(),
                        primary_label: reason.unwrap_or_else(|| {
                            msg!(ui.choose_a_spot_enter; state.language_id()).into()
                        }),
                    }
                } else {
                    PanelView {
                        section: msg!(ui.construction; state.language_id()).into(),
                        title: msg!(ui.no_buildings_available; state.language_id()).into(),
                        ..base
                    }
                }
            }
            Kind::Quests => {
                let active = state.active_quests(scene);
                let n = active.len();
                if let Some(q) = active.get(self.index % n.max(1)) {
                    PanelView {
                        section: msg!(ui.quests; state.language_id()).into(),
                        title: q.name.clone(),
                        index: self.index % n + 1,
                        total: n,
                        ready: state.quest_ready(scene, q),
                        rows: q
                            .exercises
                            .iter()
                            .enumerate()
                            .map(|(i, e)| {
                                let (count, ready) = state.exercise_progress(scene, q, i);
                                format!(
                                    "{} {} · {}/{}",
                                    if ready {
                                        msg!(ui.done; state.language_id())
                                    } else {
                                        msg!(ui.required; state.language_id())
                                    },
                                    exercise_text(scene, e),
                                    count.min(e.value),
                                    e.value
                                )
                            })
                            .collect(),
                        awards: format_msg!(
                            ui.reward,
                            state.language_id(),
                            q.awards
                                .iter()
                                .map(|a| format!(
                                    "{} {}",
                                    a.count,
                                    if a.kind == "item" {
                                        item_name(scene, a.item_id)
                                    } else {
                                        resource_name(if a.kind == "experience" {
                                            "exp"
                                        } else {
                                            &a.kind
                                        })
                                        .into()
                                    }
                                ))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        primary_label: if state.quest_ready(scene, q) {
                            msg!(ui.claim_reward_enter; state.language_id()).into()
                        } else {
                            msg!(ui.quest_incomplete; state.language_id()).into()
                        },
                    }
                } else {
                    PanelView {
                        section: msg!(ui.quests; state.language_id()).into(),
                        title: msg!(ui.all_available_quests_completed; state.language_id()).into(),
                        ..base
                    }
                }
            }
            Kind::Land
            | Kind::Mid
            | Kind::Hospital
            | Kind::Production
            | Kind::Research
            | Kind::Upgrades
            | Kind::ResourceProduction
            | Kind::ResourceSpeedup => base,
            Kind::Inventory => {
                let mut rows: Vec<_> = state
                    .inventory
                    .iter()
                    .filter(|(_, n)| **n > 0)
                    .map(|(id, n)| {
                        format!(
                            "{} · {n}",
                            id.parse()
                                .map(|id| item_name(scene, id))
                                .unwrap_or_else(
                                    |_| msg!(ui.unknown_item; state.language_id()).into()
                                )
                        )
                    })
                    .collect();
                let pages = rows.len().div_ceil(5).max(1);
                let page = self.index % pages;
                rows = rows.into_iter().skip(page * 5).take(5).collect();
                if rows.is_empty() {
                    rows.push(msg!(ui.inventory_empty; state.language_id()).into());
                }
                let capacity = scene
                    .economy
                    .as_ref()
                    .map(|c| {
                        format_msg!(
                            ui.oil_steel,
                            state.language_id(),
                            state.resources["fuel"],
                            state.capacity(c, "fuel"),
                            state.resources["iron"],
                            state.capacity(c, "iron")
                        )
                    })
                    .unwrap_or_default();
                PanelView {
                    section: msg!(ui.inventory, ru).into(),
                    index: page + 1,
                    total: pages,
                    title: capacity,
                    rows,
                    awards: msg!(ui.material_usage; state.language_id()).into(),
                    ..base
                }
            }
            Kind::Shop => {
                let items = state.shop_items(scene);
                let n = items.len();
                if let Some(item) = items.get(self.index % n.max(1)) {
                    let full =
                        item.id == 4000 && state.energy(scene, now) == state.max_energy(scene);
                    let affordable = item
                        .cost
                        .iter()
                        .all(|(k, n)| state.resources.get(k).copied().unwrap_or(0) >= *n);
                    PanelView {
                        section: msg!(ui.resources; state.language_id()).into(),
                        title: item.display_name(scene),
                        index: self.index % n + 1,
                        total: n,
                        ready: !full && affordable,
                        rows: item
                            .outputs
                            .iter()
                            .map(|a| {
                                if a.kind == "energy" {
                                    msg!(ui.fully_restore_energy; state.language_id()).into()
                                } else {
                                    format_msg!(
                                        ui.add_resource,
                                        state.language_id(),
                                        a.count,
                                        resource_name(&a.kind)
                                    )
                                }
                            })
                            .collect(),
                        awards: format_msg!(
                            ui.cost,
                            state.language_id(),
                            item.cost
                                .iter()
                                .map(|(k, n)| format!("{n} {}", resource_name(k)))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        primary_label: if full {
                            msg!(ui.energy_already_restored; state.language_id()).into()
                        } else if !affordable {
                            msg!(ui.not_enough_resources; state.language_id()).into()
                        } else {
                            msg!(ui.buy_enter; state.language_id()).into()
                        },
                    }
                } else {
                    PanelView {
                        section: msg!(ui.resources; state.language_id()).into(),
                        title: msg!(ui.no_offers_available; state.language_id()).into(),
                        ..base
                    }
                }
            }
        })
    }
}
fn item_name(scene: &Scene, id: u32) -> String {
    scene
        .progression
        .as_ref()
        .and_then(|c| {
            c.special_items
                .get(&id)
                .map(|i| i.display_name(scene))
                .or_else(|| c.language.get(&format!("#item_{id}_name")).cloned())
        })
        .unwrap_or_else(|| format!(msg!(ui.item_id, ru), id = id))
}
fn exercise_text(scene: &Scene, e: &Exercise) -> String {
    if !e.text.starts_with('#') && !e.text.is_empty() {
        return e.text.clone();
    }
    let verb = match e.kind.as_str() {
        "start_mission" => msg!(ui.start_mission, ru),
        "complete_mission" => msg!(ui.complete_mission, ru),
        "collect_entity" => msg!(ui.build_or_train, ru),
        "start_recipe" => msg!(ui.start_production, ru),
        "collect_research" => msg!(ui.complete_research, ru),
        "collect_upgrade" => msg!(ui.complete_upgrade, ru),
        "collect_pvp_playmoney" => msg!(ui.collect_coins_in_pvp, ru),
        "collect_pvp_fuel" => msg!(ui.collect_oil_in_pvp, ru),
        "collect_pvp_iron" => msg!(ui.collect_steel_in_pvp, ru),
        "clear_junk" => msg!(ui.clear_obstacles_on_your_base, ru),
        "buy_expansion" => msg!(ui.expand_your_base, ru),
        _ => msg!(ui.meet_the_requirement, ru),
    };
    if e.item_id == 0 {
        return verb.into();
    }
    let name = scene.progression.as_ref().and_then(|c| {
        [
            format!("#MISSION_{}_NAME", e.item_id),
            format!("#mission_{}_name", e.item_id),
            format!("#item_{}_name", e.item_id),
            format!("#recipe_{}", e.item_id),
        ]
        .iter()
        .find_map(|k| c.language.get(k).cloned())
    });
    name.map_or_else(|| verb.into(), |name| format!("{verb}: {name}"))
}

impl Ui {
    fn guide_shop(&mut self, scene: &Scene, state: &State, id: u32) {
        if let Some(item) = scene.shop.as_ref().and_then(|s| s.items.get(&id)) {
            self.kind = Some(Kind::Construction);
            self.shop_tab = item.tab;
            let items = state.source_shop_items(scene, item.tab);
            let width = scene
                .interface
                .as_ref()
                .and_then(|c| c.symbols.get("shop"))
                .and_then(|root| {
                    Some(
                        root.frames.get("scroll_side_right")?[0]
                            + root.frames.get("scroll_side_right")?[2]
                            - root.frames.get("scroll_side_left")?[0],
                    )
                })
                .unwrap_or(465.);
            let index = items.iter().position(|it| it.id == id).unwrap_or(0);
            let scale = self.viewport_scale.max(1.);
            self.scroll = ((5. + 62.5 + index as f64 * 130. - width / 2.) * scale).clamp(
                0.,
                ((5. + items.len() as f64 * 130. - width) * scale).max(0.),
            );
        }
    }
    pub fn begin_quest_guide(
        &mut self,
        scene: &Scene,
        state: &State,
        camera: &mut Camera,
        quest: u32,
        index: usize,
    ) -> Result<(), String> {
        use warzone_app_client::quest_navigation::{self, Route};
        let mut route = quest_navigation::route(scene, state, quest, index)
            .ok_or(msg!(ui.no_hint_available_for_this_quest; state.language_id()))?;
        if !quest_navigation::visible(scene, state, quest, index) {
            return Err(msg!(ui.hint_unavailable; state.language_id()).into());
        }
        let requested = route.clone();
        let (resolved, mut uid) = quest_navigation::target(scene, state, route);
        route = resolved;
        if route == Route::Speedup {
            uid = state
                .entities
                .keys()
                .find(|u| {
                    state
                        .production_speedup_quote(
                            scene,
                            u,
                            self.now - scene.economy.as_ref().map_or(0, |c| c.time_shift),
                        )
                        .is_ok()
                })
                .cloned();
        }
        self.kind = None;
        self.selection = None;
        self.scroll = 0.;
        self.notice = None;
        self.recipe_access = None;
        self.lang_popup = false;
        self.mission_briefing = false;
        if let Some(e) = uid.as_ref().and_then(|u| state.entities.get(u)) {
            let p = scene.projection.project(
                (e["x"].as_i64().unwrap_or(0) - 16) as f64,
                (e["y"].as_i64().unwrap_or(0) - 16) as f64,
            );
            camera.x = p[0];
            camera.y = p[1] - camera.height as f64 * 0.1 / camera.zoom;
        } else if let Route::Building { quick: true, .. } = route {
            self.kind = Some(Kind::Construction);
            self.shop_tab = 2;
        }
        if let Route::Expansion(id) = &mut route {
            if *id == 0 {
                *id = state
                    .available_expansions(scene)
                    .into_iter()
                    .filter(|id| state.expansion_quote(scene, *id).is_ok())
                    .min_by_key(|id| scene.expansions.as_ref().unwrap().prices[id])
                    .ok_or(msg!(ui.no_available_plot; state.language_id()))?;
            }
            let plot = warzone_app_client::world::expansion_position(*id as i32)?;
            let [x, y] = warzone_app_client::world::plot_center(plot).map(f64::from);
            let p = scene.projection.project(x, y);
            camera.x = p[0];
            camera.y = p[1] - camera.height as f64 * 0.1 / camera.zoom;
        }
        self.guide = Some(Guide {
            started_revision: state.revision,
            menu_only: state
                .active_quests(scene)
                .iter()
                .find(|q| q.id == quest)
                .and_then(|q| q.exercises.get(index))
                .is_some_and(|e| {
                    e.item_id == 0
                        && matches!(
                            e.kind.as_str(),
                            "collect_fuel" | "collect_iron" | "collect_playmoney"
                        )
                })
                && uid
                    .as_deref()
                    .and_then(|u| state.entities.get(u))
                    .is_some_and(|e| e["productionType"] == 0 && e["state"] == 3),
            entry: Some(quest_navigation::entry(
                scene,
                state,
                &requested,
                uid.as_deref(),
                self.now,
            )),
            aligned_stage: String::new(),
            shop_category_done: false,
            stage: String::new(),
            shown_game: self.now,
            outside_taps: 0,
            outside_press: false,
            pointer_start: None,
            motion: None,
            since: self.animation_seconds,
            quest,
            index,
            route,
            uid,
        });
        Ok(())
    }
    pub fn begin_quest_guide_animated(
        &mut self,
        scene: &Scene,
        state: &State,
        camera: &mut Camera,
        quest: u32,
        index: usize,
    ) -> Result<(), String> {
        let original = camera.clone();
        self.begin_quest_guide(scene, state, camera, quest, index)?;
        let motion = warzone_app_client::quest_navigation::CameraMotion::new(
            &original,
            [camera.x, camera.y],
        );
        if motion.duration > 0. {
            camera.x = original.x;
            camera.y = original.y;
            self.guide.as_mut().unwrap().motion = Some(motion);
        }
        Ok(())
    }
    /// Keep rendering responsive while the original scroll owns map input.
    pub fn advance_quest_camera(&mut self, camera: &mut Camera) -> bool {
        let Some(g) = &mut self.guide else {
            return false;
        };
        let Some(m) = &g.motion else { return false };
        let (point, done) = m.sample(self.animation_seconds - g.since);
        camera.x = point[0];
        camera.y = point[1];
        if done {
            g.motion = None;
            g.since = self.animation_seconds;
            g.stage.clear();
            g.shown_game = self.now;
            g.outside_taps = 0;
        }
        true
    }
    pub fn quest_focus_active(&self) -> bool {
        self.guide.is_some()
    }
    // Source Step65 (normal building) and Step41 (harvester arrow) unlock
    // the world during placement. A preceding camera scroll still owns it.
    fn guide_placement(&self) -> bool {
        self.editing
            && self.guide.as_ref().is_some_and(|g| {
                g.motion.is_none()
                    && matches!(
                        g.route,
                        warzone_app_client::quest_navigation::Route::Building { .. }
                    )
            })
    }
    pub fn guide_map_locked(&self) -> bool {
        self.quest_focus_active() && !self.guide_placement()
    }
    pub fn quest_scrolling(&self) -> bool {
        self.guide.as_ref().is_some_and(|g| g.motion.is_some())
    }
    fn guide_cancel(
        &self,
        scene: &Scene,
        camera: &Camera,
        hole: [f64; 4],
    ) -> warzone_app_client::quest_navigation::CancelButton {
        use warzone_app_client::quest_navigation::CancelButton;
        let Some(g) = &self.guide else {
            return CancelButton::Hidden;
        };
        if g.quest == 990 {
            return CancelButton::Hidden;
        }
        let Some(button) = scene
            .interface
            .as_ref()
            .and_then(|c| c.symbols.get("tutorial_cancel"))
        else {
            return CancelButton::Hidden;
        };
        let s = warzone_app_client::hud::scale(camera);
        warzone_app_client::quest_navigation::cancel_button(
            hole,
            [button.size[0] * s, button.size[1] * s],
            [camera.width as f64, camera.height as f64],
            g.outside_taps,
            self.now - g.shown_game,
        )
    }
    pub fn update_guide_focus(
        &mut self,
        scene: &Scene,
        state: &State,
        camera: &Camera,
    ) -> Option<String> {
        use warzone_app_client::quest_navigation::{CancelButton, Entry, Route};
        self.advance_mission_pan(scene, camera);
        if self.guide.is_none() || self.quest_scrolling() {
            return None;
        }
        if matches!(self.kind, Some(Kind::ResourceProduction | Kind::Production))
            && self
                .guide
                .as_ref()
                .is_some_and(|g| g.menu_only && g.uid == self.selection)
        {
            self.guide = None;
            return None;
        }
        let mut selected = None;
        if let Some(entry) = self.guide.as_mut().and_then(|g| g.entry.take()) {
            match entry {
                Entry::ScrollOnly => {
                    self.guide = None;
                    return None;
                }
                Entry::OpenBusy => {
                    if let Some(uid) = self.guide.as_ref().and_then(|g| g.uid.clone())
                        && self.open_selected_window(scene, state, &uid, true)
                    {
                        selected = Some(uid);
                    }
                }
                Entry::World => {}
            }
        }
        // ResearchDialog DisplayItem finishes when a prerequisite research
        // or factory is absent. It never forces its paid-access alternative.
        if self.kind == Some(Kind::Research)
            && self.guide.as_ref().is_some_and(|g| {
                if let Route::Research(id) = g.route {
                    scene
                        .research
                        .as_ref()
                        .and_then(|c| c.items.get(&id))
                        .is_some_and(|r| {
                            !state.research_ready(r.parent)
                                || r.entity != 0
                                    && !state.entities.values().any(|e| {
                                        e["type"] == r.entity
                                            && e["isDeleted"] != true
                                            && matches!(e["state"].as_i64(), Some(0 | 3))
                                    })
                        })
                } else {
                    false
                }
            })
        {
            self.guide = None;
            return selected;
        }
        // Source item/tab steps move the scroll view before creating a hole.
        // Use this window's actual native cell metrics, not world coordinates.
        let Some(g) = self.guide.as_ref() else {
            return selected;
        };
        if g.aligned_stage != g.stage {
            let wanted = match (&g.route, self.kind) {
                (Route::Building { id, .. }, Some(Kind::Construction | Kind::Shop))
                    if g.shop_category_done =>
                {
                    scene
                        .shop
                        .as_ref()
                        .and_then(|c| c.items.get(id))
                        .and_then(|item| {
                            let root = scene.interface.as_ref()?.symbols.get("shop")?;
                            let left = root.frames.get("scroll_side_left")?;
                            let right = root.frames.get("scroll_side_right")?;
                            let width = right[0] + right[2] - left[0];
                            state
                                .source_shop_items(scene, item.tab)
                                .iter()
                                .position(|it| it.id == *id)
                                .map(|index| {
                                    (5. + 62.5 + index as f64 * 130. - width / 2.)
                                        * warzone_app_client::hud::scale(camera)
                                })
                        })
                }
                (Route::Production { building, recipe }, Some(Kind::Production)) => scene
                    .workshop
                    .as_ref()
                    .and_then(|w| w.buildings.get(building))
                    .and_then(|ids| ids.iter().position(|id| id == recipe))
                    .map(|index| index as f64 * 127.5 * warzone_app_client::hud::scale(camera)),
                (Route::Upgrade(id), Some(Kind::Upgrades)) if self.upgrade_detail.is_none() => {
                    scene.upgrades.as_ref().and_then(|up| {
                        if let Some(unit) = self.upgrade_unit {
                            up.layers(unit)
                                .ok()?
                                .iter()
                                .position(|layer| layer.contains(id))
                                .map(|column| {
                                    column as f64 * 264. * warzone_app_client::hud::scale(camera)
                                })
                        } else {
                            let u = up.items.get(id)?;
                            let index = up.unit_order.iter().position(|unit| u.affects(*unit))?;
                            let template = scene
                                .interface
                                .as_ref()?
                                .symbols
                                .get("upgrades_bcm_gui_upgradeUnit_template")?;
                            Some(
                                index as f64
                                    * (template.size[0] + 5.)
                                    * warzone_app_client::hud::scale(camera),
                            )
                        }
                    })
                }
                _ => None,
            };
            if let Some(offset) = wanted
                && let Some(view) = self.original_view(scene, state, camera)
            {
                self.scroll = if matches!(self.kind, Some(Kind::Construction | Kind::Shop)) {
                    offset.max(0.)
                } else {
                    offset.clamp(0., view.scroll_max)
                };
            }
            if let Some(g) = &mut self.guide {
                g.aligned_stage = g.stage.clone();
            }
        }
        let hole = self.original_view(scene, state, camera).and_then(|v| {
            v.draws
                .iter()
                .find(|d| d.node.kind == "tutorial_mask")
                .map(|d| d.node.rect)
        });
        if hole.is_some_and(|h| self.guide_cancel(scene, camera, h) == CancelButton::Abandon) {
            self.guide = None;
        }
        selected
    }
    fn guide_pointer(
        &mut self,
        event: &Event,
        scene: &Scene,
        state: &State,
        camera: &Camera,
    ) -> bool {
        use warzone_app_client::{interface::Action as A, quest_navigation::focus_contains};
        if self.guide.is_none() {
            return false;
        }
        let placement = self.guide_placement();
        if matches!(
            event,
            Event::KeyDown {
                keycode: Some(Keycode::Escape),
                repeat: false,
                ..
            }
        ) {
            self.guide = None;
            self.native_press = None;
            return !placement;
        }
        if placement {
            return false;
        }
        let Some(view) = self.original_view(scene, state, camera) else {
            return false;
        };
        let Some(hole) = view
            .draws
            .iter()
            .find(|d| d.node.kind == "tutorial_mask")
            .map(|d| d.node.rect)
        else {
            return false;
        };
        let g = self.guide.as_mut().unwrap();
        match *event {
            Event::MouseWheel { .. } => true,
            Event::KeyDown {
                keycode: Some(Keycode::Return | Keycode::Space),
                ..
            } => {
                // Native source buttons still use the desktop Enter bridge.
                // Admit that bridge only when Primary/Confirm is the actual
                // highlighted target; other shortcuts cannot bypass the mask.
                !view.hits.iter().any(|h| {
                    matches!(h.action, A::Primary | A::Confirm)
                        && focus_contains(
                            hole,
                            [h.rect[0] + h.rect[2] * 0.5, h.rect[1] + h.rect[3] * 0.5],
                        )
                })
            }
            Event::KeyDown {
                keycode: Some(Keycode::Delete),
                ..
            } => !view.hits.iter().any(|h| {
                h.action == A::Sell
                    && focus_contains(
                        hole,
                        [h.rect[0] + h.rect[2] * 0.5, h.rect[1] + h.rect[3] * 0.5],
                    )
            }),
            Event::KeyDown { .. } | Event::KeyUp { .. } => true,
            Event::MouseButtonDown {
                x,
                y,
                mouse_btn: MouseButton::Left,
                ..
            } => {
                if view.hit(x, y) == Some(A::TutorialCancel) {
                    return false;
                }
                let inside = focus_contains(hole, [x as f64, y as f64]);
                g.outside_press = !inside;
                g.pointer_start = inside.then_some([x, y]);
                !inside
            }
            Event::MouseButtonUp {
                x,
                y,
                mouse_btn: MouseButton::Left,
                ..
            } => {
                g.pointer_start = None;
                if std::mem::take(&mut g.outside_press) {
                    g.outside_taps = g.outside_taps.saturating_add(1);
                    return true;
                }
                view.hit(x, y) != Some(A::TutorialCancel)
                    && !focus_contains(hole, [x as f64, y as f64])
            }
            Event::MouseMotion { x, y, .. } => {
                if self.kind.is_some() {
                    return !focus_contains(hole, [x as f64, y as f64]);
                }
                g.pointer_start.is_none_or(|start| {
                    (x - start[0]).abs() + (y - start[1]).abs() > crate::input_events::slop(5)
                })
            }
            _ => false,
        }
    }
    fn guide_action(
        &self,
        view: &warzone_app_client::interface::View,
        scene: &Scene,
        state: &State,
    ) -> Option<warzone_app_client::interface::Action> {
        use warzone_app_client::{interface::Action as A, quest_navigation::Route};
        let g = self.guide.as_ref()?;
        let uid = g.uid.as_deref();
        let mut action = match &g.route {
            Route::Mission(id) => {
                if self.kind == Some(Kind::Missions) {
                    if self.mission_briefing {
                        Some(A::Primary)
                    } else {
                        scene
                            .combat
                            .as_ref()
                            .and_then(|c| c.campaign().position(|m| m.mission_id == *id))
                            .map(A::MissionSelect)
                    }
                } else {
                    Some(A::Missions)
                }
            }
            Route::Expansion(id) => Some(if self.kind == Some(Kind::Land) {
                A::LandCoins
            } else {
                A::LandOpen(*id)
            }),
            // Recovered Tutorials calls the old10040/start_btn. The retained
            // PvpProfileDialog now calls that same action visit_btn; bind the
            // current real hit instead of losing guidance after opening it.
            Route::Pvp => Some(if self.kind == Some(Kind::Pvp) {
                A::Primary
            } else {
                A::Pvp
            }),
            Route::Building { id, .. } if uid.is_none() => {
                if self.editing {
                    Some(A::Confirm)
                } else if matches!(self.kind, Some(Kind::Construction | Kind::Shop)) {
                    if !g.shop_category_done {
                        return scene
                            .shop
                            .as_ref()?
                            .items
                            .get(id)
                            .map(|i| A::ShopTab(i.tab));
                    }
                    Some(if view.hits.iter().any(|h| h.action == A::ShopBuy(*id)) {
                        A::ShopBuy(*id)
                    } else {
                        A::ShopUnlock(*id)
                    })
                } else {
                    Some(A::Construction)
                }
            }
            _ if self.kind == Some(Kind::ResourceSpeedup) => Some(A::ResourceSpeedup),
            Route::Production { recipe, .. } if self.kind.is_some() => {
                let ids = uid
                    .and_then(|u| state.entities.get(u))
                    .and_then(|e| e["type"].as_u64())
                    .and_then(|id| {
                        scene
                            .economy
                            .as_ref()
                            .and_then(|c| c.buildings.get(&(id as u32)).map(|b| b.recipes.clone()))
                            .or_else(|| {
                                scene
                                    .workshop
                                    .as_ref()
                                    .and_then(|c| c.buildings.get(&(id as u32)))
                                    .cloned()
                            })
                    });
                ids.and_then(|rs| {
                    rs.iter()
                        .position(|r| {
                            warzone_app_client::balance::source_recipe(*r)
                                == warzone_app_client::balance::source_recipe(*recipe)
                        })
                        .map(|index| (index, rs[index]))
                })
                .map(|(index, actual)| {
                    if view
                        .hits
                        .iter()
                        .any(|h| h.action == A::RecipeAccess(actual))
                    {
                        A::RecipeAccess(actual)
                    } else {
                        A::Produce(index)
                    }
                })
            }
            Route::Research(id) if self.kind == Some(Kind::Research) => {
                if self.research_detail {
                    Some(A::Primary)
                } else {
                    warzone_app_client::interface_windows::RESEARCH_ORDER
                        .iter()
                        .position(|r| r == id)
                        .map(|index| {
                            if view.hits.iter().any(|h| h.action == A::Choose(index)) {
                                A::Choose(index)
                            } else {
                                A::ResearchAccess(*id)
                            }
                        })
                }
            }
            Route::Upgrade(id) if self.kind == Some(Kind::Upgrades) => {
                if self.upgrade_detail.is_some() {
                    // Tutorials DisplayItem/UpgradeUnitDialog.getNeededItemPosition
                    // guides a missing ingredient before the actual start button.
                    scene
                        .upgrades
                        .as_ref()
                        .and_then(|c| c.items.get(id))
                        .and_then(|u| {
                            u.items
                                .iter()
                                .find(|(id, n)| {
                                    state.inventory.get(&id.to_string()).copied().unwrap_or(0) < **n
                                })
                                .map(|(id, _)| A::BuyMaterial(*id))
                        })
                        .or(Some(A::UpgradeStart(*id)))
                } else if self.upgrade_unit.is_some() {
                    Some(A::UpgradeOpen(*id))
                } else {
                    scene
                        .upgrades
                        .as_ref()
                        .and_then(|c| c.items.get(id))
                        .and_then(|u| {
                            scene
                                .upgrades
                                .as_ref()?
                                .unit_order
                                .iter()
                                .find(|id| u.affects(**id))
                                .copied()
                        })
                        .map(A::UpgradeUnit)
                }
            }
            _ => None,
        };
        if action.is_none()
            && self.selection.as_deref() == uid
            && uid.is_some()
            && !matches!(g.route, Route::Building { .. })
        {
            action = Some(if matches!(g.route, Route::ClearJunk) {
                A::Sell
            } else {
                A::Primary
            });
        }
        action
    }
    fn guide_overlay(
        &self,
        view: &mut warzone_app_client::interface::View,
        scene: &Scene,
        state: &State,
        camera: &Camera,
    ) {
        use warzone_app_client::quest_navigation::Route;
        let Some(g) = &self.guide else {
            return;
        };
        if g.motion.is_some() {
            return;
        } // source completion callback creates the hole
        let placing = self.guide_placement();
        if placing && !matches!(g.route, Route::Building { id: 1027, .. }) {
            return;
        }
        if self.notice.is_some()
            || self.recipe_access.is_some()
            || !state
                .active_quests(scene)
                .iter()
                .any(|q| q.id == g.quest && !state.exercise_progress(scene, q, g.index).1)
        {
            return;
        }
        let Some(symbol) = scene
            .interface
            .as_ref()
            .and_then(|c| c.symbols.get("tutorial_arrow"))
        else {
            return;
        };
        let uid = g.uid.as_deref();
        if uid.is_some_and(|u| state.gathering(u)) {
            return;
        }
        let action = self.guide_action(view, scene, state);
        let point = action
            .and_then(|a| view.hits.iter().find(|h| h.action == a))
            .map(|h| [h.rect[0] + h.rect[2] * 0.5, h.rect[1] + h.rect[3] * 0.5])
            .or_else(|| {
                if self.kind.is_none() {
                    uid.and_then(|u| {
                        warzone_app_client::quest_navigation::world_center(scene, state, camera, u)
                    })
                } else {
                    None
                }
            });
        if let Some(p) = point {
            let s = warzone_app_client::hud::scale(camera);
            let (phase, squash) =
                warzone_app_client::quest_navigation::tap_pose(self.animation_seconds - g.since);
            let amplitude = 20. * s;
            let mut arrow_y = p[1] - 7. * s - amplitude * (1. - phase);
            let speedup = matches!(
                action,
                Some(warzone_app_client::interface::Action::ResourceSpeedup)
            );
            let mission_marker = matches!(g.route, Route::Mission(_))
                && self.kind == Some(Kind::Missions)
                && !self.mission_briefing;

            if let Some(template) = symbol
                .nodes
                .first()
                .filter(|_| !placing && !self.mission_briefing)
            {
                let hole = if mission_marker {
                    // Tutorials.miniTutorialShowStep 0x13bf99: new mission
                    // ring80x104, lifted25pt; the source suppresses its arrow.
                    Some(([100. * s, 104. * s], -25. * s))
                } else if speedup {
                    action
                        .and_then(|a| view.hits.iter().find(|h| h.action == a))
                        .map(|h| ([h.rect[2] + 10. * s, h.rect[3] + 10. * s], 0.))
                } else if matches!(
                    action,
                    Some(
                        warzone_app_client::interface::Action::LandCoins
                            | warzone_app_client::interface::Action::LandCash
                    )
                ) {
                    action
                        .and_then(|a| view.hits.iter().find(|h| h.action == a))
                        .map(|h| ([h.rect[2] + 10. * s, h.rect[3] + 10. * s], 0.))
                } else if matches!(action, Some(warzone_app_client::interface::Action::Sell)) {
                    Some(([65. * s, 50. * s], 0.))
                } else if action.is_none() {
                    let active =
                        uid.and_then(|u| state.entities.get(u))
                            .is_some_and(|e| match g.route {
                                Route::Production { recipe, .. } => {
                                    e["productionType"].as_u64().is_some_and(|id| {
                                        warzone_app_client::balance::source_recipe(id as u32)
                                            == warzone_app_client::balance::source_recipe(recipe)
                                    })
                                }
                                _ => false,
                            });
                    warzone_app_client::quest_navigation::world_hole(&g.route, active).map(
                        |(size, pivot)| ([size[0] * camera.zoom, size[1] * camera.zoom], pivot * s),
                    )
                } else {
                    let size = if matches!(g.route, Route::Pvp) && self.kind == Some(Kind::Pvp) {
                        [180., 80.]
                    } else if matches!(g.route, Route::Mission(_))
                        && self.kind == Some(Kind::Missions)
                        && !self.mission_briefing
                    {
                        [100., 100.]
                    } else {
                        [100., 50.]
                    };
                    Some(([size[0] * s, size[1] * s], 0.))
                };
                if let Some((size, pivot)) = hole {
                    warzone_app_client::quest_navigation::draw_source_focus(
                        view,
                        template,
                        [
                            p[0] - size[0] / 2.,
                            p[1] + pivot - size[1] / 2.,
                            size[0],
                            size[1],
                        ],
                        scene
                            .interface
                            .as_ref()
                            .and_then(|c| c.symbols.get("tutorial_ring")),
                    );
                    if action.is_none() {
                        arrow_y = p[1] + pivot - size[1] / 2. + 15. * s - amplitude * (1. - phase);
                    } else if matches!(g.route, Route::Pvp) && self.kind == Some(Kind::Pvp) {
                        arrow_y -= 8. * s;
                    }
                }
            }
            if let Some(r) = action
                .and_then(|a| view.hits.iter().find(|h| h.action == a))
                .map(|h| h.rect)
                && (self.mission_briefing
                    || matches!(
                        action,
                        Some(
                            warzone_app_client::interface::Action::Primary
                                | warzone_app_client::interface::Action::Produce(_)
                        )
                    ))
            {
                arrow_y = r[1] + 15. * s - amplitude * (1. - phase);
            }
            if !speedup && !mission_marker {
                let begin = view.draws.len();
                warzone_app_client::quest_navigation::draw_arrow(
                    view,
                    symbol,
                    [p[0] / s, arrow_y / s],
                    s,
                );
                for d in &mut view.draws[begin..] {
                    let bottom = d.node.rect[1] + d.node.rect[3];
                    d.node.rect[3] *= 1. - 0.25 * squash;
                    d.node.rect[1] = bottom - d.node.rect[3];
                }
            }
            if let Some(hole) = view
                .draws
                .iter()
                .find(|d| d.node.kind == "tutorial_mask")
                .map(|d| d.node.rect)
                && let (
                    Some(button),
                    warzone_app_client::quest_navigation::CancelButton::Visible(rect),
                ) = (
                    scene
                        .interface
                        .as_ref()
                        .and_then(|c| c.symbols.get("tutorial_cancel")),
                    self.guide_cancel(scene, camera, hole),
                )
            {
                warzone_app_client::quest_navigation::draw_cancel(view, button, rect, s);
            }
        }
    }
}

#[cfg(test)]
mod pointer_view_checks {
    use super::*;

    #[test]
    fn regained_level_waits_for_the_base_and_displays_only_once() {
        use warzone_app_client::{battle::Battle, mission::Session};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let config = scene.combat.as_ref().unwrap();
        let mut state = State::seed(&scene, "level-recovery".into()).unwrap();
        let now = 1_800_000_000;
        state.resources.insert("level".into(), 27);
        state
            .systems
            .as_mut()
            .unwrap()
            .achievement("get_level", 31, true);
        let mut ui = Ui::default();
        ui.initialize_level(&state);
        state.mission = Some(Session {
            id: "timeout".into(),
            opened: now,
            camera: config.views["mission_1"].camera,
            camera_serial: 0,
            upgrade_classes: None,
            reward_eligible: false,
            battle: Battle::new(config, "mission_1", vec![]).unwrap(),
        });
        state.resources.insert("exp".into(), 92_269);
        state
            .update_level(&scene, now, &mut Default::default())
            .unwrap();
        ui.update_time_ms(&scene, &state, now * 1000);
        assert_eq!(ui.pending_level, Some(28));
        assert_eq!(ui.level_up, None);
        state.mission = None;
        ui.initialize_receipts(state.revision);
        ui.update_time_ms(&scene, &state, (now + 300) * 1000);
        assert_eq!(ui.level_up, Some(28));
        ui.level_up = None;
        ui.update_time_ms(&scene, &state, (now + 301) * 1000);
        assert_eq!(ui.level_up, None);
    }

    #[test]
    fn daily_preview_resumes_a_paused_mission_without_marking_the_task_read() {
        use warzone_app_client::{battle::Battle, daily, interface::Action, mission::Session};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let config = scene.combat.as_ref().unwrap();
        let mut state = State::seed(&scene, "daily-preview".into()).unwrap();
        state.resources.insert("level".into(), 5);
        let now = 1_800_000_000;
        daily::roll(&mut state, &scene, now, false, 1).unwrap();
        let camera = Camera {
            width: 960,
            height: 640,
            x: 0.,
            y: 0.,
            zoom: 1.,
        };
        for name in ["mission_1", "pvptutorial_1"] {
            let mut paused = state.clone();
            let mut battle = Battle::new(config, name, vec![]).unwrap();
            battle.phase = "battle".into();
            paused.mission = Some(Session {
                id: "paused".into(),
                opened: now,
                camera: config.views[name].camera,
                camera_serial: 0,
                upgrade_classes: None,
                reward_eligible: false,
                battle,
            });
            paused
                .systems
                .as_mut()
                .unwrap()
                .set("__native_mission_paused".into(), 1);
            let mut ui = Ui {
                online: true,
                ..Ui::default()
            };
            assert!(matches!(
                ui.native_action(Action::Daily, &scene, &paused),
                EventResult::Consumed
            ));
            assert_eq!(ui.kind, Some(Kind::Daily));
            assert!(matches!(
                click_order(&mut ui, &scene, &paused, &camera, Action::ResumeMission),
                EventResult::OpenMission(mission) if mission == name
            ));
            assert_eq!(ui.kind, None);
            assert!(matches!(
                ui.native_action(Action::Daily, &scene, &state),
                EventResult::ReadDaily(day) if day == daily::day(now)
            ));
        }
    }

    #[test]
    fn quest_intro_waits_for_commit_before_showing_the_log() {
        use warzone_app_client::interface::Action;
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        scene.select_language(1).unwrap();
        let state = State::seed(&scene, "quest-intro".into()).unwrap();
        let camera = Camera {
            width: 1120,
            height: 670,
            x: 0.,
            y: 0.,
            zoom: 1.,
        };
        let wall = 1_800_000_000;
        let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
        assert!(state.quest_story_new(&scene, 6));
        let key = Event::KeyDown {
            timestamp: 0,
            window_id: 1,
            keycode: Some(Keycode::Q),
            scancode: None,
            keymod: sdl2::keyboard::Mod::NOMOD,
            repeat: false,
        };
        for online in [false, true] {
            let mut ui = Ui {
                online,
                ..Ui::default()
            };
            ui.update_time_ms(&scene, &state, now * 1000);
            assert!(matches!(
                ui.native_action(Action::Quest(0), &scene, &state),
                EventResult::QuestStoryOpen(6)
            ));
            // A delayed or failed request must not leave the quest log open.
            for frame in [0., 0.1, 0.5] {
                ui.animation_seconds = frame;
                ui.update_time_ms(&scene, &state, now * 1000);
                assert_eq!(ui.kind, None);
                assert!(!ui.original_view(&scene, &state, &camera).unwrap().modal);
            }
            assert!(matches!(
                ui.event(&key, &camera, &scene, &state),
                EventResult::QuestStoryOpen(6)
            ));
            assert_eq!(ui.kind, None);

            let (mut committed, _) = state.begin_quest_story(&scene, 6, wall).unwrap();
            let phrases = warzone_app_client::quest_story::keys(&scene, 6);
            assert!(!phrases.is_empty());
            for (i, _) in phrases.iter().enumerate() {
                ui.quest_story_committed(&scene, &committed, 6);
                ui.update_time_ms(&scene, &committed, now * 1000);
                assert_eq!(committed.quest_story().unwrap().unwrap().phrase, i);
                let view = ui.original_view(&scene, &committed, &camera).unwrap();
                assert!(view.modal);
                // The first speaker slides in with taps locked for 0.66 s.
                assert!(
                    view.draws.iter().any(|d| d
                        .node
                        .parents
                        .iter()
                        .any(|p| p == "source_story_balloon"))
                );
                ui.animation_seconds += 0.7;
                let ready = ui.original_view(&scene, &committed, &camera).unwrap();
                assert!(ready.hits.iter().any(|h| h.action == Action::Confirm));
                assert!(
                    !view
                        .draws
                        .iter()
                        .any(|d| d.node.texture.starts_with("ok:quest:"))
                );
                committed = committed.advance_quest_story(&scene, wall).unwrap().0;
            }
            ui.quest_story_committed(&scene, &committed, 6);
            assert!(committed.quest_story().unwrap().is_none());
            assert_eq!(ui.kind, Some(Kind::Quests));
            let log = ui.original_view(&scene, &committed, &camera).unwrap();
            assert!(log.modal && log.hits.iter().any(|h| h.action == Action::Close));
            // Reopening an acknowledged quest must not queue a fresh turn.
            ui.kind = None;
            assert!(matches!(
                ui.native_action(Action::Quest(0), &scene, &committed),
                EventResult::Consumed
            ));
            assert_eq!(ui.kind, Some(Kind::Quests));

            // A new badge tapped over an existing dialog preserves that
            // dialog's position until the server confirms the new ID.
            ui.index = 7;
            ui.scroll = 28.;
            assert!(matches!(
                ui.native_action(Action::Quest(0), &scene, &state),
                EventResult::QuestStoryOpen(6)
            ));
            assert_eq!((ui.index, ui.scroll), (7, 28.));
            ui.quest_story_committed(&scene, &state, 6);
            assert_eq!((ui.index, ui.scroll), (0, 0.));
        }
    }

    #[test]
    fn shop_receipt_fades_in_and_owns_the_tap_over_the_underlying_shop() {
        use warzone_app_client::interface::Action;
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        for (locale, amount, hint) in [
            (1, "+245 железа", "Нажми для продолжения"),
            (0, "+245 iron", "Tap to continue"),
        ] {
            scene.select_language(locale).unwrap();
            let mut state = State::seed(&scene, "shop-receipt".into()).unwrap();
            state
                .systems
                .as_mut()
                .unwrap()
                .set("langID".into(), i64::from(locale));
            let mut ui = Ui {
                kind: Some(Kind::Shop),
                shop_tab: 7,
                ..Ui::default()
            };
            let shop = ui.original_view(&scene, &state, &camera).unwrap();
            let [x, y, w, h] = shop
                .hits
                .iter()
                .find(|h| h.action == Action::Close)
                .unwrap()
                .rect;
            let (x, y) = ((x + w / 2.) as i32, (y + h / 2.) as i32);
            assert_eq!(shop.hit(x, y), Some(Action::Close));
            ui.special_bought(&scene, &state, 4005);
            let opacity = |ui: &Ui, id: &str| {
                ui.original_view(&scene, &state, &camera)
                    .unwrap()
                    .draws
                    .iter()
                    .find(|d| d.node.id == id)
                    .unwrap()
                    .opacity
            };
            ui.animation_seconds = 0.15;
            assert_eq!(opacity(&ui, "purchase_title"), 255);
            assert_eq!(opacity(&ui, "purchase_icon"), 0);
            ui.animation_seconds = 0.39;
            let notice = ui.original_view(&scene, &state, &camera).unwrap();
            assert_eq!(notice.hits.len(), 1);
            assert_eq!(notice.hit(1, 1), Some(Action::Dismiss));
            assert_eq!(notice.hit(x, y), Some(Action::Dismiss));
            assert!(
                notice
                    .draws
                    .iter()
                    .any(|d| d.node.id == "purchase_amount" && d.node.text == amount)
            );
            assert!(
                notice
                    .draws
                    .iter()
                    .any(|d| d.node.id == "purchase_continue" && d.node.text == hint)
            );
            ui.animation_seconds += 0.8;
            assert!((1..200).contains(&opacity(&ui, "purchase_continue")));
            assert_eq!(opacity(&ui, "purchase_icon"), 255);
            let down = Event::MouseButtonDown {
                timestamp: 0,
                window_id: 1,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            };
            let up = Event::MouseButtonUp {
                timestamp: 1,
                window_id: 1,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            };
            assert!(matches!(
                ui.event(&down, &camera, &scene, &state),
                EventResult::Consumed
            ));
            assert!(ui.notice.is_some());
            assert!(matches!(
                ui.event(&up, &camera, &scene, &state),
                EventResult::Consumed
            ));
            assert!(ui.notice.is_none());
            assert_eq!(ui.kind, Some(Kind::Shop));
            assert_eq!(
                ui.original_view(&scene, &state, &camera).unwrap().hit(x, y),
                Some(Action::Close)
            );
        }
    }

    #[test]
    fn campaign_selection_centres_before_briefing_and_manual_drag_cancels_the_transition() {
        use warzone_app_client::{interface::Action, interface_campaign as map};
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let state = State::seed(&scene, "map-pan".into()).unwrap();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let mut ui = Ui::default();
        ui.native_action(Action::Missions, &scene, &state);
        let start = map::clamp_offset(&scene, &camera, map::initial_offset());
        let index = (0..ui.count(&scene, &state))
            .find(|&i| !map::pan_offset(&scene, &camera, start, i, 0.).unwrap().1)
            .unwrap();
        let (end, _) = map::pan_offset(&scene, &camera, start, index, 0.5).unwrap();
        ui.native_action(Action::MissionSelect(index), &scene, &state);
        ui.animation_seconds = 0.25;
        assert!(ui.update_guide_focus(&scene, &state, &camera).is_none());
        assert!(!ui.mission_briefing);
        for (axis, value) in ui.mission_offset.unwrap().into_iter().enumerate() {
            assert!((value - (start[axis] + end[axis]) * 0.5).abs() < 1e-6);
        }
        let down = Event::MouseButtonDown {
            timestamp: 0,
            window_id: 1,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 400,
            y: 310,
        };
        ui.event(&down, &camera, &scene, &state);
        let drag = Event::MouseMotion {
            timestamp: 1,
            window_id: 1,
            which: 0,
            mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
            x: 460,
            y: 330,
            xrel: 60,
            yrel: 20,
        };
        ui.event(&drag, &camera, &scene, &state);
        let dragged = ui.mission_offset;
        let up = Event::MouseButtonUp {
            timestamp: 2,
            window_id: 1,
            which: 0,
            mouse_btn: MouseButton::Left,
            clicks: 1,
            x: 460,
            y: 330,
        };
        ui.event(&up, &camera, &scene, &state);
        ui.animation_seconds = 1.;
        assert!(ui.update_guide_focus(&scene, &state, &camera).is_none());
        assert_eq!(ui.mission_offset, dragged);
        assert!(ui.mission_pan.is_none() && !ui.mission_briefing);
        ui.native_action(Action::MissionSelect(index), &scene, &state);
        ui.animation_seconds = 1.5;
        assert!(ui.update_guide_focus(&scene, &state, &camera).is_none());
        assert_eq!(ui.mission_offset, Some(end));
        assert!(ui.mission_briefing);
        ui.native_action(Action::Close, &scene, &state);
        assert!(!ui.mission_briefing);
        assert_eq!(ui.mission_offset, Some(end));
        assert_eq!(ui.kind, Some(Kind::Missions));
    }

    #[test]
    fn academy_and_production_research_shortcuts_respect_prerequisites() {
        use warzone_app_client::interface::Action;
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, "research-shortcut".into()).unwrap();
        state
            .entities
            .retain(|_, e| e["type"] != 1020 && e["type"] != 1006);
        state.entities.insert(
            "center".into(),
            serde_json::json!({"type":1020,"state":3,"productionType":0}),
        );
        for id in [10000, 10002, 10004] {
            let systems = state.systems.as_mut().unwrap();
            systems.set(format!("Research-{id}"), 0);
            systems.set(format!("ResearchUnlock-{id}"), 0);
        }
        let check = |state: &State, unit, expected| {
            for kind in [Kind::Upgrades, Kind::Production] {
                let mut ui = Ui {
                    kind: Some(kind),
                    research_detail: true,
                    index: 5,
                    ..Ui::default()
                };
                let EventResult::AcademyResearch(uid, target) =
                    ui.native_action(Action::UpgradeUnit(unit), &scene, state)
                else {
                    panic!("Missing research shortcut for {unit}");
                };
                ui.academy_research(&scene, state, uid, target);
                assert_eq!(ui.kind, Some(Kind::Research));
                assert_eq!(ui.selection.as_deref(), Some("center"));
                assert_eq!(ui.research_detail.then_some(ui.index), expected);
            }
        };
        state.resources.insert("level".into(), 1);
        check(&state, 2005, None);
        state.resources.insert("level".into(), 30);
        check(&state, 2005, Some(0));
        check(&state, 2017, None);
        state
            .systems
            .as_mut()
            .unwrap()
            .set("Research-10000".into(), 1);
        check(&state, 2017, Some(1));
        state
            .systems
            .as_mut()
            .unwrap()
            .set("Research-10002".into(), 1);
        check(&state, 2009, None);
        state
            .entities
            .insert("factory".into(), serde_json::json!({"type":1006,"state":3}));
        check(&state, 2009, Some(2));
    }

    #[test]
    fn inventory_pages_reset_on_tab_change_and_clamp_after_consumption() {
        use warzone_app_client::interface::Action as A;
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "inventory".into()).unwrap();
        state.inventory.clear();
        for id in (4801..=4808).chain([4579]) {
            state.inventory.insert(id.to_string(), 1);
        }
        let camera = Camera {
            width: 844,
            height: 390,
            x: 0.,
            y: 0.,
            zoom: 1.,
        };
        let shown = |ui: &Ui, state: &State, action: A| {
            ui.original_view(&scene, state, &camera)
                .unwrap()
                .hits
                .iter()
                .any(|h| h.action == action)
        };
        let mut ui = Ui::default();
        ui.native_action(A::Inventory, &scene, &state);
        assert!(shown(&ui, &state, A::InventoryPage(1)));
        assert!(!shown(&ui, &state, A::Truce(4579, true)));
        ui.native_action(A::InventoryPage(1), &scene, &state);
        assert!(shown(&ui, &state, A::InventoryPage(0)));
        assert!(shown(&ui, &state, A::Truce(4579, true)));
        ui.native_action(A::InventoryTab(2), &scene, &state);
        ui.native_action(A::InventoryTab(1), &scene, &state);
        assert!(shown(&ui, &state, A::InventoryPage(1)));
        ui.native_action(A::InventoryPage(1), &scene, &state);
        state.inventory.insert("4579".into(), 0);
        assert!(!shown(&ui, &state, A::InventoryPage(0)));
        assert!(shown(&ui, &state, A::MaterialInfo(4808)));
    }

    #[test]
    fn inventory_honors_ministry_and_defers_unit_spending_to_placement() {
        use warzone_app_client::{interface::Action as A, truce::MID};
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "inventory".into()).unwrap();
        state.inventory.insert("4579".into(), 1);
        state.inventory.insert("2112".into(), 2);
        state.entities.retain(|_, v| v["type"] != MID);
        let mut ui = Ui::default();
        ui.native_action(A::Inventory, &scene, &state);
        ui.native_action(A::InventoryTab(1), &scene, &state);
        assert!(matches!(
            ui.native_action(A::Truce(4579, true), &scene, &state),
            EventResult::Consumed
        ));
        assert!(ui.notice.is_some());
        assert_eq!(state.inventory["4579"], 1);
        ui.notice = None;
        state.entities.insert("ministry".into(),
            serde_json::json!({"type":MID,"state":3,"productionType":0,"x":44,"y":44,"direction":warzone_app_client::world::SE}));
        if state.mid_uid(&scene).is_some() {
            assert!(matches!(
                ui.native_action(A::Truce(4579, true), &scene, &state),
                EventResult::Truce(4579, true)
            ));
        }
        ui.native_action(A::InventoryTab(0), &scene, &state);
        assert!(matches!(
            ui.native_action(A::InventoryPlace(2112), &scene, &state),
            EventResult::PlaceInventoryUnit(2112)
        ));
        assert_eq!(ui.kind, None);
        assert_eq!(state.inventory["2112"], 2);
        let camera = Camera {
            x: scene.camera[0],
            y: scene.camera[1],
            zoom: 1.,
            width: 1024,
            height: 640,
        };
        ui.placement_only = true;
        ui.editing = true;
        let markers = ui.world_markers(&scene, &state, &camera);
        assert!(markers.draws.is_empty() && markers.hits.is_empty());
        assert!(!markers.world_boundary.is_empty() || !markers.world_border_parts.is_empty());
        ui.editing = false;
        ui.placement_only = false;
        assert_eq!(ui.kind, None);
        assert!(ui.original_view(&scene, &state, &camera).is_some());
    }

    #[test]
    fn ministry_truce_window_opens_by_hud_and_repeat_tap() {
        use warzone_app_client::{interface::Action as A, truce::MID};
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        if scene.interface.as_ref().unwrap().mid.is_none() {
            return;
        }
        let mut state = State::seed(&scene, "mid-ui".into()).unwrap();
        state.entities.insert(
            "ministry".into(),
            serde_json::json!({"type":MID,"state":3,"productionType":0,"x":44,"y":44,"direction":warzone_app_client::world::SE}),
        );
        let mut ui = Ui {
            now: 1_800_000_000,
            selection: Some("ministry".into()),
            ..Ui::default()
        };
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        assert!(!ui.open_selected_window(&scene, &state, "ministry", true));
        let hud = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(hud.draws.iter().any(|d| d.node.id == "mid_hud"));
        assert!(hud.hits.iter().any(|h| h.action == A::Primary));
        ui.native_action(A::Primary, &scene, &state);
        assert_eq!(ui.kind, Some(Kind::Mid));
        let panel = ui.original_view(&scene, &state, &camera).unwrap();
        let [x, y, w, h] = panel
            .hits
            .iter()
            .find(|h| h.action == A::Truce(4579, false))
            .unwrap()
            .rect;
        let a = panel.hit((x + w / 2.) as i32, (y + h / 2.) as i32).unwrap();
        assert!(matches!(
            ui.native_action(a, &scene, &state),
            EventResult::Consumed
        ));
        let prompt = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(prompt.draws.iter().any(|d| d.node.id == "mid_destination"));
        assert!(
            prompt
                .draws
                .iter()
                .any(|d| d.node.id == "item_purchase_price" && d.node.text == "1")
        );
        assert!(
            prompt
                .hits
                .iter()
                .all(|h| matches!(h.action, A::Confirm | A::Dismiss))
        );
        ui.native_action(A::Dismiss, &scene, &state);
        assert!(ui.truce_payment.is_none());
        assert_eq!(ui.kind, Some(Kind::Mid));
        for (item, _, price) in warzone_app_client::truce::OFFERS {
            assert!(matches!(
                ui.native_action(A::Truce(item, false), &scene, &state),
                EventResult::Consumed
            ));
            let prompt = ui.original_view(&scene, &state, &camera).unwrap();
            assert!(prompt.draws.iter().any(|d| d.node.id == "item_purchase_price" && d.node.text == price.to_string()));
            assert!(
                matches!(ui.native_action(A::Confirm, &scene, &state), EventResult::Truce(i, false) if i == item)
            );
            assert!(ui.truce_payment.is_none());
        }
        ui.native_action(A::Truce(4579, false), &scene, &state);
        state.inventory.insert("4579".into(), 1);
        assert!(matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::Consumed
        ));
        assert!(matches!(
            ui.native_action(A::Truce(4579, true), &scene, &state),
            EventResult::Truce(4579, true)
        ));
        ui.native_action(A::Close, &scene, &state);
        state
            .systems
            .as_mut()
            .unwrap()
            .set("truceUntil".into(), ui.now + 60);
        assert!(ui.open_selected_window(&scene, &state, "ministry", true));
        ui.native_action(A::Close, &scene, &state);
        let busy = ui.world_markers(&scene, &state, &camera);
        assert!(busy.base_selection.is_some());
        assert!(
            busy.draws
                .iter()
                .any(|d| d.node.id.starts_with("world:ministry:timer"))
        );
        assert!(!busy.draws.iter().any(|d| matches!(
            d.node.id.as_str(),
            "health_txt" | "caption_txt" | "progressbar"
        )));
        ui.now += 60;
        let idle = ui.world_markers(&scene, &state, &camera);
        assert!(idle.draws.iter().any(|d| d.node.id == "health_txt"));
        assert!(!ui.open_selected_window(&scene, &state, "ministry", true));
        assert!(ui.open_selected_window(&scene, &state, "ministry", false));
        assert_eq!(ui.kind, Some(Kind::Mid));
    }

    #[test]
    fn hospital_offers_fastest_wounds_in_free_slots_and_checks_payment() {
        use warzone_app_client::interface::Action as A;
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, "hospital-offers".into()).unwrap();
        state.entities.clear();
        let now = 1_800_000_000;
        for (uid, id) in [
            ("clinic", unit_recovery::HOSPITAL),
            ("camp", 1005),
            ("factory", 1006),
        ] {
            state
                .entities
                .insert(uid.into(), serde_json::json!({"type":id,"state":3}));
        }
        for (uid, id) in [
            ("slow", 2005),
            ("expired", 2001),
            ("trooper", 2001),
            ("tank", 2009),
            ("long-repair", 2015),
        ] {
            state.entities.insert(uid.into(),serde_json::json!({"type":id,"isDeleted":true,"recoveryUntil":if uid=="expired" {now} else {now+900}}));
        }
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let mut ui = Ui {
            now,
            kind: Some(Kind::Hospital),
            ..Ui::default()
        };
        state.resources.insert("playMoney".into(), 10000);
        let view = ui.original_view(&scene, &state, &camera).unwrap();
        let mut patients = vec![];
        for h in &view.hits {
            if let A::HospitalStart(i) = h.action {
                let [x, y, w, height] = h.rect;
                assert_eq!(
                    view.hit((x + w / 2.) as i32, (y + height / 2.) as i32),
                    Some(h.action)
                );
                patients.push(state.entities.keys().nth(i).unwrap().as_str());
            }
        }
        assert_eq!(patients, ["trooper", "tank"]);
        for (elapsed, expected) in [(0, "15:00"), (1, "14:59"), (899, "0:01")] {
            ui.now = now + elapsed;
            let tick = ui.original_view(&scene, &state, &camera).unwrap();
            let timers: Vec<_> = tick
                .draws
                .iter()
                .filter(|d| d.node.id == "hospital_timer")
                .collect();
            assert_eq!(timers.len(), 2);
            assert!(
                timers
                    .iter()
                    .all(|d| d.node.text == expected && d.node.color == 0xc42219)
            );
        }
        ui.now = now + 900;
        let expired = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(
            !expired
                .hits
                .iter()
                .any(|h| matches!(h.action, A::HospitalStart(_)))
        );
        ui.now = now;
        assert_eq!(
            view.draws
                .iter()
                .filter(|d| d.node.id == "hospital_patient" && d.grayscale)
                .count(),
            2
        );
        assert_eq!(
            view.draws
                .iter()
                .filter(|d| d.node.id == "hospital_resource")
                .count(),
            4
        );
        assert!(!view.draws.iter().any(|d| d.node.id == "hospital_cash"));
        let i = state.entities.keys().position(|k| k == "trooper").unwrap();
        assert!(
            matches!(ui.native_action(A::HospitalStart(i),&scene,&state),EventResult::RecoverUnit(uid,None) if uid=="trooper")
        );
        state.resources.insert("playMoney".into(), 0);
        assert!(matches!(
            ui.native_action(A::HospitalStart(i), &scene, &state),
            EventResult::Consumed
        ));
        assert!(matches!(ui.unit_payment, Some(UnitPayment::Shortfall(..))));
        ui.native_action(A::Close, &scene, &state);
        assert_eq!(ui.kind, Some(Kind::Hospital));
        state.entities.get_mut("trooper").unwrap()["recoveryUntil"] = now.into();
        assert!(matches!(
            ui.native_action(A::HospitalStart(i), &scene, &state),
            EventResult::Notice(_)
        ));
    }

    #[test]
    fn hospital_opens_on_second_tap_or_hud_and_targets_each_patients_own_timer() {
        use warzone_app_client::{
            interface::Action as A, production::Action, unit_recovery::HOSPITAL,
        };
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        if !unit_recovery::hospital_enabled(&scene) {
            let buildings = &mut scene.construction.as_mut().unwrap().buildings;
            let mut building = buildings[&1005].clone();
            building.id = HOSPITAL;
            buildings.insert(HOSPITAL, building);
            let catalog = &mut scene.world.as_mut().unwrap().catalog;
            catalog.insert(HOSPITAL, catalog[&1005].clone());
        }
        let mut state = State::seed(&scene, "hospital-ui".into()).unwrap();
        let now = 1_800_000_000 + scene.economy.as_ref().unwrap().time_shift;
        let mut ui = Ui {
            now,
            ..Ui::default()
        };
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        for (uid, id) in [("clinic", HOSPITAL), ("camp", 1005), ("factory", 1006)] {
            state.entities.insert(
                uid.into(),
                serde_json::json!({"type":id,"state":3,"productionType":0}),
            );
        }
        ui.selection = Some("clinic".into());
        assert!(!ui.open_selected_window(&scene, &state, "clinic", true));
        assert_eq!(ui.kind, None);
        let hud = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(!hud.hits.iter().any(|h| h.action == A::Sell));
        assert!(hud.draws.iter().any(|d| {
            d.node.id == "hospital_hud"
                && d.node.texture
                    == scene.interface.as_ref().unwrap().symbols["upgrade_large_11000"].nodes[0]
                        .texture
        }));
        let [x, y, w, h] = hud
            .hits
            .iter()
            .find(|h| h.action == A::Primary)
            .unwrap()
            .rect;
        let tap = hud.hit((x + w / 2.) as i32, (y + h / 2.) as i32).unwrap();
        ui.native_action(tap, &scene, &state);
        assert_eq!(ui.kind, Some(Kind::Hospital));
        ui.native_action(A::Close, &scene, &state);
        // Selection alone is enough. A HUD click, a pause, or closing the
        // previous window must not force another pair of taps.
        assert!(ui.open_selected_window(&scene, &state, "clinic", false));
        assert_eq!(ui.kind, Some(Kind::Hospital));
        let empty = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(empty.modal && empty.hits.iter().any(|h| h.action == A::Close));
        assert!(
            !empty
                .hits
                .iter()
                .any(|h| matches!(h.action, A::HospitalSpeedup(_)))
        );
        for (uid, recipe, seconds) in [("soldier", 2001, 3601), ("vehicle", 2009, 1800)] {
            state.entities.insert(
                uid.into(),
                serde_json::json!({"type":recipe,"isDeleted":true,"recoveryReady":now+seconds,
                    "x":60,"y":61,"direction":warzone_app_client::world::SE}),
            );
            state.actions.push(Action {
                rules: None,
                uid: uid.into(),
                recipe,
                at: now - 60,
                at_ms: None,
                sequence: state.actions.len() as u64 + 1,
                kind: warzone_app_client::production::EventKind::UnitRecoveryStartV4.into(),
                source: None,
                shop: None,
                gains: Default::default(),
                entropy: vec![],
                quest_events_pending: vec![],
            });
            assert_eq!(recovery_target(&scene, &state, uid), Some(uid));
        }
        ui.native_action(A::Close, &scene, &state);
        assert!(ui.kind.is_none());
        assert!(ui.open_selected_window(&scene, &state, "clinic", true));
        assert_eq!(ui.kind, Some(Kind::Hospital));
        ui.native_action(A::Close, &scene, &state);
        let index = state
            .entities
            .keys()
            .position(|key| key == "soldier")
            .unwrap();
        let EventResult::ObjectSelect(target) =
            ui.native_action(A::RecoverUnit(index), &scene, &state)
        else {
            panic!("The patient timer must select the wounded unit");
        };
        let mut world = scene.clone();
        let mut clinic = state
            .building_preview(&scene, HOSPITAL, 44, 44, warzone_app_client::world::SE)
            .unwrap();
        clinic.uid = "clinic".into();
        let mut patient = world
            .entities
            .iter()
            .find(|e| e.type_id == 2001)
            .unwrap()
            .clone();
        patient.uid = "soldier".into();
        world.entities = vec![clinic, patient];
        let mut input = crate::Input::default();
        assert!(input.select_marker_object(&mut ui, &scene, &world, &state, &target));
        assert_eq!(ui.kind, Some(Kind::Hospital));
        ui.native_action(A::Close, &scene, &state);
        assert!(ui.kind.is_none());
        assert_eq!(ui.selection.as_deref(), Some("soldier"));
        assert_eq!(input.selected, Some(1));
        let hud = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(hud.hits.iter().any(|hit| hit.action == A::Move));
        let selected = &world.entities[input.selected.unwrap()].uid;
        assert_eq!(
            state.begin_layout(&scene, selected, false).unwrap().uid,
            "soldier"
        );
        assert!(input.select_marker_object(&mut ui, &scene, &world, &state, selected));
        assert_eq!(ui.kind, Some(Kind::Hospital));
        let view = ui.original_view(&scene, &state, &camera).unwrap();
        assert_eq!(
            view.draws
                .iter()
                .filter(|d| d.node.id == "hospital_patient")
                .count(),
            2
        );
        assert_eq!(
            view.draws
                .iter()
                .filter(|d| d.node.id == "hospital_timer")
                .map(|d| d.node.text.as_str())
                .collect::<Vec<_>>(),
            ["1:00:01", "30:00"]
        );
        // The vehicle stays in the first column as the infantry row grows.
        state.entities.insert(
            "second_camp".into(),
            serde_json::json!({"type":1005,"state":3,"productionType":0}),
        );
        ui.update_time_ms(&scene, &state, (now + 1) * 1000);
        let updated = ui.original_view(&scene, &state, &camera).unwrap();
        let columns = updated
            .draws
            .iter()
            .filter(|d| d.node.id == "hospital_card")
            .map(|d| d.node.rect[0])
            .collect::<Vec<_>>();
        assert_eq!(columns.len(), 3);
        assert!(columns[0] < columns[1]);
        assert_eq!(columns[0], columns[2]);
        assert!(
            updated
                .draws
                .iter()
                .any(|d| d.node.id == "hospital_timer" && d.node.text == "29:59")
        );
        let index = state
            .entities
            .keys()
            .position(|key| key == "vehicle")
            .unwrap();
        let action = A::HospitalSpeedup(index);
        let price = ui.speedup_quote(&scene, &state, "vehicle").unwrap().cash;
        assert!(
            updated
                .draws
                .iter()
                .any(|d| d.node.id == "hospital_price" && d.node.text == price.to_string())
        );
        assert_eq!(
            updated
                .draws
                .iter()
                .filter(|d| d.node.id == "hospital_cash")
                .count(),
            2
        );
        let [x, y, w, h] = updated
            .hits
            .iter()
            .find(|h| h.action == action)
            .unwrap()
            .rect;
        assert_eq!(
            updated.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
            Some(action)
        );
        ui.native_action(action, &scene, &state);
        assert!(ui.speedup_payment.is_some());
        assert!(
            matches!(ui.native_action(A::Confirm,&scene,&state),EventResult::ResourceSpeedup(uid) if uid=="vehicle")
        );
        state.entities.remove("vehicle");
        crate::finish_base_action(
            &crate::Op::Speedup("vehicle".into()),
            &scene,
            &state,
            &mut ui,
            &mut input,
        );
        assert_eq!(ui.kind, Some(Kind::Hospital));
        let refreshed = ui.original_view(&scene, &state, &camera).unwrap();
        assert_eq!(
            refreshed
                .draws
                .iter()
                .filter(|d| d.node.id == "hospital_timer")
                .count(),
            1
        );
        assert!(ui.speedup_payment.is_none());

        // Reopening an ordinary production speedup must keep its old behavior.
        ui.kind = Some(Kind::ResourceSpeedup);
        crate::finish_base_action(
            &crate::Op::Speedup("factory".into()),
            &scene,
            &state,
            &mut ui,
            &mut input,
        );
        assert!(ui.kind.is_none());

        state.systems.as_mut().unwrap().set("langID".into(), 0);
        scene.select_language(0).unwrap();
        ui.open_hospital();
        let english = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(english.draws.iter().any(|d| d.node.text == "Infantry"));
        assert!(english.draws.iter().any(|d| d.node.text == "Vehicles"));
        ui.native_action(A::Close, &scene, &state);
        state.entities.insert(
            "vehicle".into(),
            serde_json::json!({"type":2011,"isDeleted":true,"recoveryUntil":now+3600}),
        );
        let index = state
            .entities
            .keys()
            .position(|key| key == "vehicle")
            .unwrap();
        ui.native_action(A::RecoverUnit(index), &scene, &state);
        let payment = ui.original_view(&scene, &state, &camera).unwrap();
        let texts = |id: &str| {
            payment
                .draws
                .iter()
                .filter(|d| d.node.id == id)
                .map(|d| d.node.text.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(texts("recovery_name"), ["ST-105 Tank"]);
        assert_eq!(texts("recovery_duration"), ["2:30:00"]);
        assert_eq!(texts("recovery_action"), ["Recover", "Cancel"]);
        let offer = state.unit_recovery_quote(&scene, "vehicle", now).unwrap();
        let amounts = ["playMoney", "fuel", "iron"].map(|k| offer.cost[k].to_string());
        assert_eq!(texts("recovery_amount"), amounts);
        assert_eq!(texts("recovery_resource").len(), 3);
        assert!(payment.modal);
        // The animated new-quest prompt must not take clicks over this dialog.
        assert!(
            payment
                .hits
                .iter()
                .all(|hit| matches!(hit.action, A::Confirm | A::Dismiss))
        );
        assert_eq!(payment.hits.len(), 3);
        for hit in &payment.hits {
            let [x, y, w, h] = hit.rect;
            assert_eq!(
                payment.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(hit.action)
            );
        }
        ui.native_action(A::Dismiss, &scene, &state);
        assert!(ui.unit_payment.is_none());
        for (resource, amount) in offer.cost {
            state.resources.insert(resource, amount);
        }
        ui.native_action(A::RecoverUnit(index), &scene, &state);
        assert!(
            matches!(ui.native_action(A::Confirm,&scene,&state),EventResult::RecoverUnit(uid,None) if uid=="vehicle")
        );
        state.resources.insert("iron".into(), 0);
        ui.native_action(A::RecoverUnit(index), &scene, &state);
        assert!(matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::Consumed
        ));
        assert!(matches!(ui.unit_payment, Some(UnitPayment::Shortfall(..))));
    }

    #[test]
    fn academy_start_offers_to_buy_missing_components() {
        use warzone_app_client::{interface::Action as A, production::Command};

        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, "academy-shortfall-ui".into()).unwrap();
        let uid = "academy";
        let id = 11000;
        state.entities.insert(
            uid.into(),
            serde_json::json!({"type": 1019, "state": 3, "productionType": 0}),
        );
        state.inventory.insert("4801".into(), 0);
        let mut ui = Ui {
            kind: Some(Kind::Upgrades),
            selection: Some(uid.into()),
            upgrade_detail: Some(id),
            ..Ui::default()
        };
        let start = Command::Start {
            uid: uid.into(),
            recipe: id,
        };
        let q = state.production_shortfall(&scene, &start).unwrap();
        assert_eq!(q.resources, [("item:4801".into(), 1)].into());
        assert!(matches!(
            ui.native_action(A::UpgradeStart(id), &scene, &state),
            EventResult::Consumed
        ));
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let view = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(view.modal);
        assert!(view.hits.iter().any(|h| h.action == A::Confirm));
        assert!(view.hits.iter().any(|h| h.action == A::Dismiss));
        assert!(
            view.draws
                .iter()
                .any(|d| d.node.id == "buyprice_txt" && d.node.text == q.cash.to_string())
        );
        assert!(view.hits.iter().all(|h| h.action != A::UpgradeStart(id)));

        ui.native_action(A::Dismiss, &scene, &state);
        assert!(ui.production_shortfall.is_none());
        assert_eq!(ui.upgrade_detail, Some(id));
        ui.native_action(A::UpgradeStart(id), &scene, &state);
        assert!(matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::ProductionTopup(Command::Start { uid: selected, recipe })
                if selected == uid && recipe == id
        ));
        state.inventory.insert("4801".into(), 1);
        assert!(matches!(
            ui.native_action(A::UpgradeStart(id), &scene, &state),
            EventResult::UpgradeApply(Command::Start { uid: selected, recipe })
                if selected == uid && recipe == id
        ));
        assert!(ui.production_shortfall.is_none());
    }

    #[test]
    fn component_purchase_requires_confirmation_in_academy_and_research() {
        use warzone_app_client::{interface::Action as A, pricing::material_price};

        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let state = State::seed(&scene, "material-confirmation-test".into()).unwrap();
        let id = 4805;
        let price = material_price(&scene, id).unwrap();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        for kind in [Kind::Upgrades, Kind::Research] {
            let mut ui = Ui {
                kind: Some(kind),
                ..Ui::default()
            };
            for _ in 0..2 {
                assert!(matches!(
                    ui.native_action(A::BuyMaterial(id), &scene, &state),
                    EventResult::Consumed
                ));
            }
            assert_eq!(ui.material_payment, Some((id, price)));
            let modal = ui.original_view(&scene, &state, &camera).unwrap();
            assert!(modal.modal);
            assert!(modal.hits.iter().any(|h| h.action == A::Confirm));
            assert!(modal.hits.iter().any(|h| h.action == A::Dismiss));
            assert!(modal.hits.iter().all(|h| h.action != A::BuyMaterial(id)));
            if scene
                .interface
                .as_ref()
                .unwrap()
                .production_dialogs
                .contains_key("capacity_get")
            {
                assert!(modal.draws.iter().any(
                    |d| d.node.id == "item_purchase_price" && d.node.text == price.to_string()
                ));
                assert!(
                    modal.draws.iter().any(|d| d.node.id == "item_purchase_name"
                        && d.node.text == scene.item_name(id, ""))
                );
            } else {
                let cost_text = if state.language_id() == 1 {
                    format!("Стоимость в банкнотах: {price}")
                } else {
                    format!("Cost in banknotes: {price}")
                };
                assert!(modal.draws.iter().any(|d| {
                    d.node.parents.iter().any(|p| p == "source_message_caption")
                        && d.node.text.contains(scene.item_name(id, ""))
                        && d.node.text.lines().any(|line| line == cost_text)
                }));
            }
            assert!(matches!(
                ui.native_action(A::Dismiss, &scene, &state),
                EventResult::Consumed
            ));
            assert!(ui.material_payment.is_none());
            assert_eq!(ui.kind, Some(kind));

            ui.native_action(A::BuyMaterial(id), &scene, &state);
            ui.material_payment = Some((id, price - 1));
            assert!(matches!(
                ui.native_action(A::Confirm, &scene, &state),
                EventResult::Consumed
            ));
            assert_eq!(ui.material_payment, Some((id, price)));
            assert!(matches!(
                ui.native_action(A::Confirm, &scene, &state),
                EventResult::BuyMaterial(target) if target == id
            ));
            assert!(ui.material_payment.is_none());
            assert!(!matches!(
                ui.native_action(A::Confirm, &scene, &state),
                EventResult::BuyMaterial(_)
            ));
            assert_eq!(ui.kind, Some(kind));
        }
    }

    #[test]
    fn land_coins_cash_and_topups_require_confirmation() {
        use warzone_app_client::{expansions::Payment, interface::Action as A};
        let mut scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        scene.select_language(1).unwrap();
        let mut state = State::seed(&scene, "land-confirmation-test".into()).unwrap();
        state.resources.insert("realMoney".into(), 1_000_000);
        state.resources.insert("playMoney".into(), 1_000_000);
        state.sync_preferences();
        let id = state.available_expansions(&scene)[0];
        let mut ui = Ui {
            kind: Some(Kind::Land),
            land_id: Some(id),
            ..Ui::default()
        };
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let original = serde_json::to_value(&state).unwrap();
        let offer = ui.original_view(&scene, &state, &camera).unwrap();
        for action in [A::LandCoins, A::LandCash, A::Close] {
            let [x, y, w, h] = offer
                .hits
                .iter()
                .find(|hit| hit.action == action)
                .unwrap()
                .rect;
            assert_eq!(
                offer.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(action)
            );
        }
        assert!(matches!(
            ui.native_action(A::LandCash, &scene, &state),
            EventResult::Consumed
        ));
        assert!(ui.land_payment.is_some());
        let view = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(view.modal && view.hits.iter().any(|h| h.action == A::Confirm));
        assert!(view.hits.iter().all(|h| h.action != A::LandCash));
        assert!(matches!(
            ui.native_action(A::Dismiss, &scene, &state),
            EventResult::Consumed
        ));
        assert!(ui.land_payment.is_none());
        assert_eq!(serde_json::to_value(&state).unwrap(), original);
        ui.native_action(A::LandCash, &scene, &state);
        assert!(
            matches!(ui.native_action(A::Confirm,&scene,&state),EventResult::BuyLand(i,Payment::Cash) if i==id)
        );
        let price = state.expansion_quote(&scene, id).unwrap().coins;
        for (locale, amount) in [(1, format!("{price} золота")), (0, format!("{price} gold"))]
        {
            state.systems.as_mut().unwrap().set("langID".into(), locale);
            assert!(matches!(
                ui.native_action(A::LandCoins, &scene, &state),
                EventResult::Consumed
            ));
            let view = ui.original_view(&scene, &state, &camera).unwrap();
            assert!(view.modal && view.hits.iter().any(|h| h.action == A::Confirm));
            assert!(view.hits.iter().any(|h| h.action == A::Dismiss));
            assert!(view.hits.iter().all(|h| h.action != A::LandCoins));
            assert!(view.draws.iter().any(|d| {
                d.node.parents.iter().any(|p| p == "source_message_caption")
                    && d.node.text.contains(&amount)
            }));
            assert!(matches!(
                ui.native_action(A::LandCoins, &scene, &state),
                EventResult::Consumed
            ));
            ui.native_action(A::Dismiss, &scene, &state);
            assert!(ui.land_payment.is_none());
            assert_eq!(ui.kind, Some(Kind::Land));
        }
        ui.native_action(A::LandCoins, &scene, &state);
        assert!(matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::BuyLand(i, Payment::Coins) if i == id
        ));
        assert!(!matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::BuyLand(..)
        ));
        ui.native_action(A::LandCoins, &scene, &state);
        state.resources.insert("playMoney".into(), 0);
        state.sync_preferences();
        assert!(matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::Consumed
        ));
        assert!(ui.land_shortfall);
        assert!(ui.land_payment.is_none());
        assert!(matches!(
            ui.native_action(A::LandTopup, &scene, &state),
            EventResult::Consumed
        ));
        state.resources.insert("playMoney".into(), 1);
        state.sync_preferences();
        assert!(matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::Consumed
        ));
        assert_eq!(ui.land_payment.unwrap().coins, 1);
        assert!(
            matches!(ui.native_action(A::Confirm,&scene,&state),EventResult::BuyLand(i,Payment::MissingCoins) if i==id)
        );
    }

    #[test]
    fn a_land_price_increase_requires_a_new_confirmation() {
        use warzone_app_client::interface::Action as A;
        let mut scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "land-price-test".into()).unwrap();
        state.resources.insert("playMoney".into(), 1_000_000);
        state.sync_preferences();
        let id = state.available_expansions(&scene)[0];
        let mut ui = Ui {
            kind: Some(Kind::Land),
            land_id: Some(id),
            ..Ui::default()
        };
        for action in [A::LandCash, A::LandCoins] {
            ui.native_action(action, &scene, &state);
            let shown = ui.land_payment.unwrap();
            *scene
                .expansions
                .as_mut()
                .unwrap()
                .prices
                .get_mut(&id)
                .unwrap() += 20;
            assert!(matches!(
                ui.native_action(A::Confirm, &scene, &state),
                EventResult::Consumed
            ));
            let updated = ui.land_payment.unwrap();
            if action == A::LandCash {
                assert_eq!(updated.cash, shown.cash + 10);
            } else {
                assert!(updated.coins > shown.coins);
                assert_eq!(
                    updated.coins,
                    state.expansion_quote(&scene, id).unwrap().coins
                );
            }
            ui.native_action(A::Dismiss, &scene, &state);
        }
    }
    fn click_order(
        ui: &mut Ui,
        scene: &Scene,
        state: &State,
        camera: &Camera,
        action: warzone_app_client::interface::Action,
    ) -> EventResult {
        let view = ui.original_view(scene, state, camera).unwrap();
        let [left, top, w, h] = view.hits.iter().find(|h| h.action == action).unwrap().rect;
        let (x, y) = ((left + w / 2.) as i32, (top + h / 2.) as i32);
        assert_eq!(view.hit(x, y), Some(action));
        ui.event(
            &Event::MouseButtonDown {
                timestamp: 0,
                window_id: 0,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            },
            camera,
            scene,
            state,
        );
        ui.event(
            &Event::MouseButtonUp {
                timestamp: 1,
                window_id: 0,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            },
            camera,
            scene,
            state,
        )
    }

    #[test]
    #[cfg(ok_hud_preview)]
    fn rank_label_allows_the_same_tap_to_reach_the_map_or_inventory() {
        use warzone_app_client::interface::Action as A;
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let state = State::seed(&scene, "rank-label".into()).unwrap();
        let camera = Camera {
            x: scene.camera[0],
            y: scene.camera[1],
            zoom: 1.,
            width: 844,
            height: 390,
        };
        let mut ui = Ui::default();
        click_order(&mut ui, &scene, &state, &camera, A::ShowRank);
        assert!(ui.rank_open && ui.kind.is_none());
        let view = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(!view.modal);
        let (x, y) = (100..700)
            .step_by(25)
            .map(|x| (x, 210))
            .find(|&(x, y)| view.hit(x, y).is_none() && !view.blocks(x, y))
            .unwrap();
        for event in [
            Event::MouseButtonDown {
                timestamp: 0,
                window_id: 0,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            },
            Event::MouseButtonUp {
                timestamp: 1,
                window_id: 0,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            },
        ] {
            assert!(matches!(
                ui.event(&event, &camera, &scene, &state),
                EventResult::Pass
            ));
        }
        assert!(!ui.rank_open);
        click_order(&mut ui, &scene, &state, &camera, A::ShowRank);
        click_order(&mut ui, &scene, &state, &camera, A::Inventory);
        assert!(!ui.rank_open);
        assert_eq!(ui.kind, Some(Kind::Inventory));
    }

    #[test]
    fn cancellation_requires_confirmation_and_dismissal_preserves_the_process() {
        use warzone_app_client::{
            interface::Action as A,
            production::Command,
            world::{NewPlacement, SE},
        };
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "cancel-ui-test".into()).unwrap();
        state.test_only = true;
        state.resources.extend([
            ("level".into(), 30),
            ("playMoney".into(), 1_000_000),
            ("fuel".into(), 100_000),
            ("iron".into(), 100_000),
        ]);
        state.sync_preferences();
        let [x, y] = (30..60)
            .flat_map(|x| (30..60).map(move |y| [x, y]))
            .find(|&[x, y]| state.placement_type(&scene, 1010, "", x, y, SE).is_ok())
            .unwrap();
        let mut word = 4u32;
        let mut rng = || {
            word = word.wrapping_mul(1664525).wrapping_add(1013904223);
            Ok(word)
        };
        let mut wall = 1_795_000_000;
        state = state
            .buy_building(&scene, NewPlacement::new(1010, [x, y], SE), wall, &mut rng)
            .unwrap()
            .0;
        let uid = state.selected.clone().unwrap();
        wall += state.entities[&uid]["buildTotalTime"].as_i64().unwrap() + 1;
        state = state
            .finish_construction(&scene, &uid, wall, &mut rng)
            .unwrap()
            .0;
        state = state
            .apply(
                &scene,
                &Command::Start {
                    uid: uid.clone(),
                    recipe: 1000,
                },
                wall,
                &mut rng,
            )
            .unwrap()
            .0;
        let expected = state
            .process_cancel_quote(&scene, &uid, wall)
            .unwrap()
            .command;
        let original = serde_json::to_value(&state).unwrap();
        let mut ui = Ui {
            kind: Some(Kind::ResourceSpeedup),
            selection: Some(uid),
            now: wall + scene.economy.as_ref().unwrap().time_shift,
            ..Ui::default()
        };
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 568,
            height: 320,
        };
        click_order(&mut ui, &scene, &state, &camera, A::ProcessCancel);
        assert!(ui.cancel_confirmation.is_some());
        if scene
            .interface
            .as_ref()
            .unwrap()
            .production_dialogs
            .contains_key("speed_panel")
        {
            assert!(matches!(
                click_order(&mut ui, &scene, &state, &camera, A::ResourceSpeedup),
                EventResult::Consumed
            ));
            assert!(ui.cancel_confirmation.is_none() && ui.speedup_payment.is_some());
            ui.animation_seconds += 0.3;
            assert!(matches!(
                click_order(&mut ui, &scene, &state, &camera, A::ProcessCancel),
                EventResult::Consumed
            ));
            assert!(ui.cancel_confirmation.is_some() && ui.speedup_payment.is_none());
            assert!(
                !ui.original_view(&scene, &state, &camera)
                    .unwrap()
                    .hits
                    .iter()
                    .any(|h| h.action == A::Confirm)
            );
        }
        ui.animation_seconds += 0.3;
        click_order(&mut ui, &scene, &state, &camera, A::Dismiss);
        assert!(ui.cancel_confirmation.is_none());
        assert_eq!(serde_json::to_value(&state).unwrap(), original);
        // A receipt for an earlier start cannot cancel a replacement job.
        ui.native_action(A::ProcessCancel, &scene, &state);
        ui.cancel_confirmation.as_mut().unwrap().command.sequence += 1;
        assert!(matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::Consumed
        ));
        click_order(&mut ui, &scene, &state, &camera, A::ProcessCancel);
        ui.animation_seconds += 0.3;
        assert!(
            matches!(click_order(&mut ui, &scene, &state, &camera, A::Confirm), EventResult::ProcessCancel(command) if command == expected)
        );
    }
    #[test]
    fn paid_speedup_waits_for_confirmation_and_free_speedup_does_not() {
        use warzone_app_client::interface::Action as A;
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let seed =
            warzone_app_client::save::digest(&std::fs::read(pack.join("scene.json")).unwrap());
        let mut state = State::seed(&scene, seed).unwrap();
        let (uid, building) = state
            .entities
            .iter_mut()
            .find(|(_, e)| e["type"] == 1003)
            .unwrap();
        let uid = uid.clone();
        let now = 1_795_000_000;
        building["state"] = 1.into();
        building["buildStartTime"] = now.into();
        building["buildTotalTime"] = 3_600.into();
        let mut ui = Ui {
            now,
            ..Ui::default()
        };
        assert!(ui.open_selected_window(&scene, &state, &uid, true));
        assert_eq!(ui.kind, Some(Kind::ResourceSpeedup));
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        click_order(&mut ui, &scene, &state, &camera, A::ResourceSpeedup);
        let art = &scene.interface.as_ref().unwrap().production_dialogs;
        if art.contains_key("speed_panel") {
            let opening = ui.original_view(&scene, &state, &camera).unwrap();
            assert!(
                opening
                    .hits
                    .iter()
                    .all(|h| matches!(h.action, A::Close | A::ProcessCancel))
            );
        }
        ui.animation_seconds += 0.3;
        let view = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(view.modal && view.hits.iter().any(|h| h.action == A::Confirm));
        assert!(view.hits.iter().all(|h| h.action != A::ResourceSpeedup));
        click_order(&mut ui, &scene, &state, &camera, A::Dismiss);
        assert!(ui.speedup_payment.is_none());
        click_order(&mut ui, &scene, &state, &camera, A::ResourceSpeedup);
        let first = ui.speedup_payment.as_ref().unwrap().1.cash;
        ui.now += 600;
        ui.refresh_order(&scene, &state);
        let lower = ui.speedup_payment.as_ref().unwrap().1.cash;
        assert!(lower < first);
        ui.animation_seconds += 0.3;
        if art.contains_key("speed_panel") {
            let repriced = ui.original_view(&scene, &state, &camera).unwrap();
            for id in ["buyprice_txt", "speed_price"] {
                assert!(
                    repriced
                        .draws
                        .iter()
                        .any(|d| d.node.id == id && d.node.text == lower.to_string())
                );
            }
        }
        // A price rise between the last paint and release needs another tap.
        ui.now = now;
        assert!(matches!(
            ui.native_action(A::Confirm, &scene, &state),
            EventResult::Consumed
        ));
        assert_eq!(ui.speedup_payment.as_ref().unwrap().1.cash, first);
        ui.animation_seconds += 0.3;
        assert!(
            matches!(click_order(&mut ui, &scene, &state, &camera, A::Confirm), EventResult::ResourceSpeedup(target) if target == uid)
        );
        ui.now += 3_450;
        if !art.is_empty() {
            let free = ui.original_view(&scene, &state, &camera).unwrap();
            assert!(
                free.draws
                    .iter()
                    .any(|d| d.node.texture == art["speed_object"])
            );
            assert!(free.draws.iter().any(|d| d.node.id == "realMoney_icon"));
            assert!(
                free.draws
                    .iter()
                    .any(|d| d.node.id == "buyprice_txt" && d.node.text == "0")
            );
        }
        assert!(
            matches!(ui.native_action(A::ResourceSpeedup, &scene, &state), EventResult::ResourceSpeedup(target) if target == uid)
        );
        assert!(ui.speedup_payment.is_none());
    }

    #[test]
    fn league_swipe_settles_to_a_page_without_inertial_drift() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let seed =
            warzone_app_client::save::digest(&std::fs::read(pack.join("scene.json")).unwrap());
        let state = State::seed(&scene, seed).unwrap();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 1920,
            height: 1080,
        };
        let width = warzone_app_client::interface_leagues::page_width(&scene, &camera).unwrap();
        let mut ui = Ui {
            kind: Some(Kind::LeaguesHelp),
            scroll_kind: Some(Kind::LeaguesHelp),
            scroll: width * 0.72,
            scroll_velocity: 1200.,
            scroll_drag: Some((1000, 0.)),
            ..Ui::default()
        };
        let before = ui.scroll;
        ui.event(
            &Event::MouseButtonUp {
                timestamp: 0,
                window_id: 1,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x: 600,
                y: 700,
            },
            &camera,
            &scene,
            &state,
        );
        assert_eq!(ui.scroll, before, "Release must not jump to the page");
        assert_eq!(ui.scroll_page_target, Some(width));
        ui.animation_seconds = 1. / 60.;
        ui.update_time_ms(&scene, &state, 0);
        assert!(ui.scroll > before && ui.scroll < width);
        assert!(
            ui.original_view(&scene, &state, &camera)
                .unwrap()
                .draw_direct
        );
        for frame in 2..=120 {
            ui.animation_seconds = frame as f64 / 60.;
            ui.update_time_ms(&scene, &state, 0);
        }
        assert_eq!(ui.scroll, width);
        assert_eq!(ui.scroll_velocity, 0.);
        assert!(
            !ui.original_view(&scene, &state, &camera)
                .unwrap()
                .draw_direct
        );
    }
    #[test]
    fn academy_starts_with_a_full_card_and_completed_cards_open_the_tree() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        scene.select_language(1).unwrap();
        let mut state = State::seed(&scene, "academy-first-card".into()).unwrap();
        state.entities.insert(
            "academy".into(),
            serde_json::json!({"type": 1019, "state": 3, "productionType": 0}),
        );
        let upgrades = scene.upgrades.as_ref().unwrap();
        let first = upgrades.unit_order[0];
        for item in upgrades.items.values().filter(|item| item.affects(first)) {
            state
                .systems
                .as_mut()
                .unwrap()
                .set(format!("Upgrade-{}", item.id), 1);
        }
        let root = format!("upgrades_unit_{first}");
        for [width, height] in [[480, 320], [844, 390], [1420, 800]] {
            let camera = Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width,
                height,
            };
            let mut ui = Ui {
                scroll: 90.,
                scroll_velocity: 60.,
                ..Ui::default()
            };
            assert!(ui.open_selected_window(&scene, &state, "academy", false));
            assert_eq!(ui.scroll, 0.);
            assert_eq!(ui.scroll_velocity, 0.);
            let view = ui.original_view(&scene, &state, &camera).unwrap();
            for id in [
                "defence_txt",
                "attack_txt",
                "range_txt",
                "speed_txt",
                "upgrade_txt",
            ] {
                let draw = view
                    .draws
                    .iter()
                    .find(|d| d.node.id == id && d.node.parents.contains(&root))
                    .unwrap();
                let [x, _, w, _] = draw.node.rect;
                let [left, _, span, _] = draw.clip.unwrap();
                assert!(
                    x >= left && x + w <= left + span,
                    "{id} clipped at {width}x{height}"
                );
                if id == "upgrade_txt" {
                    assert_eq!(draw.node.text, "Дерево улучшений");
                }
            }
            ui.native_action(
                warzone_app_client::interface::Action::UpgradeUnit(first),
                &scene,
                &state,
            );
            assert_eq!(ui.upgrade_unit, Some(first));
            assert_eq!(ui.scroll, 0.);
        }
    }

    #[test]
    fn academy_cards_drag_past_both_edges_and_spring_back() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let mut state = State::seed(&scene, "academy-elastic-scroll".into()).unwrap();
        state.entities.insert(
            "academy".into(),
            serde_json::json!({"type": 1019, "state": 3, "productionType": 0}),
        );
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        let mut ui = Ui::default();
        assert!(ui.open_selected_window(&scene, &state, "academy", false));
        ui.update_time_ms(&scene, &state, 0);
        let view = ui.original_view(&scene, &state, &camera).unwrap();
        let [left, top, width, height] = view.draws.iter().find_map(|d| d.clip).unwrap();
        let maximum = view.scroll_max;
        assert!(maximum > 0.);
        let x = (left + width / 2.) as i32;
        let y = (top + height / 2.) as i32;
        let first = format!(
            "upgrades_unit_{}",
            scene.upgrades.as_ref().unwrap().unit_order[0]
        );
        let first_card_x = |ui: &Ui| {
            ui.original_view(&scene, &state, &camera)
                .unwrap()
                .draws
                .iter()
                .find(|draw| draw.node.id == "itemname_txt" && draw.node.parents.contains(&first))
                .unwrap()
                .node
                .rect[0]
        };
        for (edge, drag) in [(0., 180), (maximum, -180)] {
            ui.scroll = edge;
            let before = first_card_x(&ui);
            ui.event(
                &Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: 1,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x,
                    y,
                },
                &camera,
                &scene,
                &state,
            );
            ui.event(
                &Event::MouseMotion {
                    timestamp: 1,
                    window_id: 1,
                    which: 0,
                    mousestate: sdl2::mouse::MouseState::from_sdl_state(1),
                    x: x + drag,
                    y,
                    xrel: drag,
                    yrel: 0,
                },
                &camera,
                &scene,
                &state,
            );
            let shift = first_card_x(&ui) - before;
            assert!(shift.abs() > 0. && shift.signum() == f64::from(drag).signum());
            ui.event(
                &Event::MouseButtonUp {
                    timestamp: 2,
                    window_id: 1,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x: x + drag,
                    y,
                },
                &camera,
                &scene,
                &state,
            );
            for _ in 0..60 {
                ui.animation_seconds += 1. / 60.;
                ui.update_time_ms(&scene, &state, 0);
            }
            assert_eq!(ui.scroll, edge);
        }
    }

    #[test]
    fn academy_and_shop_keep_the_same_render_path_through_a_swipe() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let state = State::seed(&scene, "academy-scroll".into()).unwrap();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 960,
            height: 640,
        };
        for kind in [Kind::Upgrades, Kind::Shop] {
            let mut ui = Ui {
                kind: Some(kind),
                shop_tab: 2,
                scroll: 60.,
                scroll_maximum: Some(0.),
                animation_seconds: 1. / 60.,
                ..Ui::default()
            };
            ui.update_time_ms(&scene, &state, 0);
            assert_eq!(ui.scroll, 60.);
            let view = ui.original_view(&scene, &state, &camera).unwrap();
            assert!(view.draw_direct, "{kind:?} at rest");
            ui.scroll_maximum = Some(view.scroll_max);
            ui.scroll_drag = Some((400, ui.scroll));
            assert!(
                ui.original_view(&scene, &state, &camera)
                    .unwrap()
                    .draw_direct,
                "{kind:?} on pointer down"
            );
            ui.scroll += 30.;
            assert!(
                ui.original_view(&scene, &state, &camera)
                    .unwrap()
                    .draw_direct,
                "{kind:?} during a swipe"
            );
            ui.scroll_drag = None;
            assert!(
                ui.original_view(&scene, &state, &camera)
                    .unwrap()
                    .draw_direct,
                "{kind:?} after release"
            );
        }
    }
    #[test]
    fn lazy_marker_hits_preserve_the_drawn_hud_and_map_action_order() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let seed =
            warzone_app_client::save::digest(&std::fs::read(pack.join("scene.json")).unwrap());
        let state = State::seed(&scene, seed).unwrap();
        let camera = Camera {
            x: scene.camera[0],
            y: scene.camera[1],
            zoom: 1.,
            width: 1920,
            height: 1080,
        };
        let ui = Ui::default();
        let full = ui.original_view(&scene, &state, &camera).unwrap();
        assert!(full.hits.len() > 5);
        for hit in &full.hits {
            let (x, y) = (
                (hit.rect[0] + hit.rect[2] / 2.) as i32,
                (hit.rect[1] + hit.rect[3] / 2.) as i32,
            );
            let event = Event::MouseButtonDown {
                timestamp: 0,
                window_id: 1,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            };
            let fast = ui.event_view(&event, &scene, &state, &camera).unwrap();
            assert_eq!(fast.hit(x, y), full.hit(x, y));
        }
    }
}
