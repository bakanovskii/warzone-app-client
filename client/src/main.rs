use warzone_app_client::online::{Operation as Op, Timer};
mod app;
#[cfg(not(target_os = "emscripten"))]
mod attack_demo;
#[cfg(target_os = "emscripten")]
use app::browser_audio;
use app::{audio, base_visit, editor, frame_metrics, input_events, render, tactical, ui};
use sdl2::{
    event::{Event, WindowEvent},
    keyboard::{Keycode, Mod},
    mouse::{MouseButton, MouseState, MouseWheelDirection},
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use warzone_app_client::{
    Camera, Scene, browser,
    mission::{Command as BattleCommand, Deployment, MAX_DEPLOYMENT_EDITS},
    save::{self, Profile},
};

enum BaseRequest {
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
    Language(u32),
    Silent,
    Remote(Op),
    #[cfg(target_os = "emscripten")]
    Preferences,
}

// Background base requests can finish while the player is in a battle.
// Pause automatic commands on the same notice the player can dismiss.
fn active_notice<'a>(
    ui: &'a mut ui::Ui,
    tactical: &'a mut Option<tactical::Ui>,
) -> &'a mut Option<String> {
    tactical.as_mut().map_or(&mut ui.notice, |c| &mut c.notice)
}

// The online replica holds the server board without local placements. Every
// replacement (including audio/timer settings) must rebuild the same preview
// and rebind sessionStorage to the newly acknowledged revision.
fn reconcile_deployment_draft(
    scene: &Scene,
    previous: &warzone_app_client::production::State,
    next: &mut warzone_app_client::production::State,
    draft: &mut Vec<Deployment>,
) {
    if draft.is_empty() {
        return;
    }
    let same_session = previous
        .mission
        .as_ref()
        .zip(next.mission.as_ref())
        .is_some_and(|(old, new)| old.id == new.id && old.opened == new.opened);
    if !same_session || next.edit_deployment(scene, draft).is_err() {
        draft.clear();
    }
    browser::save_deployment_draft(next.mission.as_ref().map(|m| m.id.as_str()), draft);
}

// Only player placements carry a profile ID. Scripted allies and defenders
// must stay on the board when the deployment is reset.
fn deployment_returns(state: &warzone_app_client::production::State) -> Vec<String> {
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

fn reset_deployment_draft(
    scene: &Scene,
    state: &mut warzone_app_client::production::State,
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

fn finish_base_action(
    operation: &Op,
    scene: &Scene,
    state: &warzone_app_client::production::State,
    ui: &mut ui::Ui,
    input: &mut Input,
) -> Option<u32> {
    let keep_panel = matches!(
        operation,
        Op::ClaimAchievement(..)
            | Op::ReadDaily(_)
            | Op::ToggleAudio(_)
            | Op::BuyMaterial(_)
            | Op::BuyResearch(..)
            | Op::UnlockResearch(..)
            | Op::UnlockRecipe(..)
            | Op::Truce { .. }
            | Op::UseEnergyCan(_)
            | Op::BuyUpgrade(..)
    ) || (matches!(
        operation,
        Op::Speedup(_) | Op::RecoverUnit(_) | Op::RecoverUnitWithShortfall(..)
    ) && ui.kind == Some(ui::Kind::Hospital))
        || scene.shop.is_some()
            && matches!(
                operation,
                Op::BuySpecial(_) | Op::UnlockShop(_) | Op::Bank(_)
            );
    if matches!(
        operation,
        Op::Gather(..)
            | Op::CollectWithLoss(_)
            | Op::Upgrade(warzone_app_client::production::Command::Collect { .. })
    ) {
        input.selected = None;
        ui.selection = None;
    }
    if !keep_panel {
        ui.kind = None;
    }
    match operation {
        Op::BuySpecial(id) => ui.special_bought(scene, state, *id),
        Op::BuyResearch(..) => ui.research_bought(),
        Op::BuyUpgrade(..) => ui.upgrade_bought(),
        Op::UnlockShop(id) => return Some(*id),
        _ => {}
    }
    None
}

fn plan_unlocked_building(
    scene: &Scene,
    state: &warzone_app_client::production::State,
    ui: &mut ui::Ui,
    editor: &mut editor::Editor,
    camera: &mut Camera,
    message: &mut String,
    id: u32,
) {
    match editor.plan_building(scene, state, camera, id) {
        Ok(()) => {
            if id == 1027
                && let Some(e) = &editor.edit
            {
                let p = scene.projection.project(e.x as f64, e.y as f64);
                camera.x = p[0];
                camera.y = p[1] - camera.height as f64 * 0.1 / camera.zoom;
            }
            ui.kind = None;
            *message = "Выбери свободное место · Enter: купить · Esc: отменить".into();
        }
        Err(text) => ui.notice = Some(text),
    }
}

#[derive(Default)]
struct Input {
    drag: Option<(i32, i32, bool)>,
    selected: Option<usize>,
    pans: usize,
    zooms: usize,
    picks: usize,
    resizes: usize,
    panel_press: Option<u8>,
}
impl Input {
    fn begin_base_request(
        &mut self,
        ui: &mut ui::Ui,
        operation: &Op,
        request: BaseRequest,
    ) -> Option<BaseRequest> {
        self.drag = None;
        match browser::begin_online_turn(operation) {
            Ok(()) => {
                if matches!(request, BaseRequest::Collect { close_panel: false }) {
                    // Avoid showing the selection quad while collection is pending.
                    self.selected = None;
                    ui.selection = None;
                }
                Some(request)
            }
            Err(error) => {
                ui.notice = Some(error);
                None
            }
        }
    }
    fn handoff_marker_drag(&mut self, action: &mut ui::EventResult) {
        if let ui::EventResult::MapDrag(start) = action {
            self.drag = Some((start[0], start[1], false));
            *action = ui::EventResult::Pass;
        }
    }
    fn select_marker_object(
        &mut self,
        ui: &mut ui::Ui,
        scene: &Scene,
        view: &Scene,
        state: &warzone_app_client::production::State,
        uid: &str,
    ) -> bool {
        let Some(index) = view.entities.iter().position(|e| e.uid == uid) else {
            return false;
        };
        if state.gathering(uid) {
            return false;
        }
        self.selected = Some(index);
        self.drag = None;
        ui.selection = Some(uid.to_owned());
        // A tap on the production bubble explicitly asks for its dialog.
        // A tap on the unselected building itself still only selects it.
        ui.open_selected_window(scene, state, uid, false);
        true
    }
    fn show_collection_capacity(
        &mut self,
        ui: &mut ui::Ui,
        scene: &Scene,
        view: &Scene,
        state: &warzone_app_client::production::State,
        uid: &str,
        now: i64,
    ) -> bool {
        let Some(prompt) = state.collection_capacity_prompt(scene, uid, now) else {
            return false;
        };
        // A ready marker can be tapped without selecting the building first.
        // Keep its selection after dismissal so layout controls remain usable.
        self.selected = view.entities.iter().position(|e| e.uid == uid);
        self.drag = None;
        ui.offer_capacity(prompt, uid);
        true
    }
    fn event(&mut self, event: Event, camera: &mut Camera, scene: &Scene) -> bool {
        match event {
            Event::Quit { .. } => return false,
            Event::Window {
                win_event: WindowEvent::SizeChanged(w, h),
                ..
            } if w > 0 && h > 0 => {
                camera.width = w as u32;
                camera.height = h as u32;
                self.resizes += 1;
            }
            Event::MouseWheel {
                y,
                precise_y,
                mouse_x,
                mouse_y,
                direction,
                ..
            } => {
                let delta = if precise_y.is_finite() && precise_y != 0. {
                    f64::from(precise_y)
                } else {
                    f64::from(y)
                };
                let dy = if direction == MouseWheelDirection::Flipped {
                    -delta
                } else {
                    delta
                };
                camera.zoom_at((dy * 0.15).exp(), [mouse_x as f64, mouse_y as f64]);
                self.zooms += 1;
            }
            Event::MouseButtonDown {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => self.drag = Some((x, y, false)),
            Event::MouseMotion {
                x,
                y,
                xrel,
                yrel,
                mousestate,
                ..
            } => {
                if !mousestate.left() {
                    self.drag = None;
                }
                if let Some((sx, sy, moved)) = &mut self.drag {
                    if (x - *sx).abs() + (y - *sy).abs() > crate::input_events::slop(5) {
                        *moved = true;
                    }
                    if *moved {
                        camera.pan(xrel as f64, yrel as f64);
                        self.pans += 1;
                    }
                }
            }
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                if self.drag.take().is_some_and(|(_, _, m)| !m)
                    && y >= 40
                    && y < camera.height as i32 - warzone_app_client::hud::bottom_reserved(scene)
                {
                    self.selected = scene.pick(camera, [x as f64, y as f64]);
                    self.picks += 1;
                }
            }
            Event::KeyDown {
                keycode: Some(Keycode::Escape),
                ..
            } => self.selected = None,
            Event::KeyDown {
                keycode: Some(Keycode::Home),
                ..
            } => {
                camera.x = scene.camera[0];
                camera.y = scene.camera[1];
                camera.zoom = warzone_app_client::browser::base_opening_zoom(scene.camera[2])
                    * warzone_app_client::browser::zoom_factor();
            }
            Event::KeyDown {
                keycode: Some(Keycode::Left),
                ..
            } => camera.pan(40., 0.),
            Event::KeyDown {
                keycode: Some(Keycode::Right),
                ..
            } => camera.pan(-40., 0.),
            Event::KeyDown {
                keycode: Some(Keycode::Up),
                ..
            } => camera.pan(0., 40.),
            Event::KeyDown {
                keycode: Some(Keycode::Down),
                ..
            } => camera.pan(0., -40.),
            _ => {}
        }
        camera.constrain(scene);
        true
    }
}
fn panel_button(x: i32, y: i32, camera: &Camera) -> Option<u8> {
    if y < camera.height as i32 - 44 || y >= camera.height as i32 - 8 {
        return None;
    }
    if (16..186).contains(&x) {
        Some(0)
    } else if (200..430).contains(&x) {
        Some(1)
    } else {
        None
    }
}
#[cfg_attr(target_os = "emscripten", allow(unused_mut))]
fn run() -> Result<(), String> {
    #[cfg(not(target_os = "emscripten"))]
    if let Some(path) = std::env::var_os("WARZONE_AI_PUZZLE_FILE") {
        warzone_app_client::battle::load_lab_puzzle_file(std::path::Path::new(&path))?;
    }
    let mut pack = None;
    let mut profile_path = None;
    let mut production_check: Option<String> = None;
    let mut systems_check: Option<String> = None;
    let mut world_check: Option<String> = None;
    let mut construction_check: Option<String> = None;
    let mut lifecycle_check: Option<String> = None;
    let mut workshop_check: Option<String> = None;
    let mut mission_script: Option<serde_json::Value> = None;
    #[cfg(not(target_os = "emscripten"))]
    let mut manual_puzzle_defence = false;
    #[cfg(not(target_os = "emscripten"))]
    let mut puzzle_exam = None::<String>;
    #[cfg(not(target_os = "emscripten"))]
    let mut ai_training = None::<PathBuf>;
    #[cfg(not(target_os = "emscripten"))]
    let mut ai_checkpoint = None::<String>;
    #[cfg(not(target_os = "emscripten"))]
    let mut ai_value = None::<PathBuf>;
    #[cfg(not(target_os = "emscripten"))]
    let mut ai_simulations = None::<usize>;
    #[cfg(not(target_os = "emscripten"))]
    let mut demo_path = None::<PathBuf>;
    #[cfg(not(target_os = "emscripten"))]
    let mut ai_scenario = None::<warzone_app_client::battle::LabScenario>;
    #[cfg(not(target_os = "emscripten"))]
    let mut ai_mode = None::<warzone_app_client::battle::LabObjective>;
    let mut test_now: Option<i64> = None;
    let mut test_now_ms: Option<i64> = None;
    let mut test_entropy: Option<u32> = None;
    let mut frames = 0u64;
    let mut window_size = (1100, 760);
    let mut screen: Option<PathBuf> = None;
    let mut report: Option<PathBuf> = None;
    let mut software = false;
    let mut hidden = false;
    let mut check = false;
    let mut uncapped_diagnostic = false;
    let mut no_ui_cache = false;
    let mut no_ground_cache = false;
    let mut args = std::env::args().skip(1);
    #[cfg(not(target_os = "emscripten"))]
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pack" => pack = Some(PathBuf::from(args.next().ok_or("Missing pack directory")?)),
            "--profile" => {
                profile_path = Some(PathBuf::from(
                    args.next().ok_or("Missing native profile directory")?,
                ))
            }
            "--production-check" => {
                production_check = Some(args.next().ok_or("Missing production check kind")?)
            }
            "--systems-check" => systems_check = Some(args.next().ok_or("Missing systems check")?),
            "--world-check" => world_check = Some(args.next().ok_or("Missing world check")?),
            "--construction-check" => {
                construction_check = Some(args.next().ok_or("Missing construction check")?)
            }
            "--lifecycle-check" => {
                lifecycle_check = Some(args.next().ok_or("Missing lifecycle check")?);
            }
            "--workshop-check" => {
                workshop_check = Some(args.next().ok_or("Missing workshop check")?);
            }
            "--mission-script" => {
                let path = args.next().ok_or("Missing mission script path")?;
                let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                if bytes.len() > 1024 * 1024 {
                    return Err("Mission script limit".into());
                }
                let value: serde_json::Value =
                    serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                if value["format"] != "warzone-desktop-mission-script-v1"
                    || value["steps"].as_array().is_none_or(|a| a.len() > 2048)
                {
                    return Err("Invalid mission script".into());
                }
                mission_script = Some(value);
            }
            "--ai-puzzle-defence" => manual_puzzle_defence = true,
            "--ai-puzzle-exam" => {
                puzzle_exam = Some(args.next().ok_or("Missing puzzle id or all")?);
            }
            "--ai-train" => {
                ai_training = Some(PathBuf::from(
                    args.next().ok_or("Missing checkpoint directory")?,
                ));
            }
            "--ai-lab" => {
                ai_checkpoint = Some(args.next().ok_or("Use baseline or a checkpoint JSON")?);
            }
            "--ai-demo-log" => {
                demo_path = Some(args.next().ok_or("Missing demonstration log path")?.into());
            }
            "--ai-value" => {
                ai_value = Some(PathBuf::from(
                    args.next().ok_or("Missing self-play value JSON")?,
                ));
            }
            "--ai-simulations" => {
                ai_simulations = Some(
                    args.next()
                        .ok_or("Missing simulation budget")?
                        .parse()
                        .map_err(|_| "Invalid simulation budget")?,
                );
            }
            "--ai-scenario" => {
                ai_scenario = Some(args.next().ok_or("Missing AI scenario")?.parse()?);
            }
            "--ai-mode" => {
                ai_mode = Some(args.next().ok_or("Missing AI mode")?.parse()?);
            }
            "--test-now-ms" => {
                test_now_ms = Some(
                    args.next()
                        .ok_or("Missing test millisecond timestamp")?
                        .parse::<i64>()
                        .map_err(|_| "Invalid test millisecond time")?,
                );
            }
            "--test-now" => {
                test_now = Some(
                    args.next()
                        .ok_or("Missing test timestamp")?
                        .parse::<i64>()
                        .map_err(|_| "Invalid test time")?,
                )
            }
            "--test-entropy" => {
                test_entropy = Some(
                    args.next()
                        .ok_or("Missing entropy word")?
                        .parse::<u32>()
                        .map_err(|_| "Invalid entropy word")?,
                )
            }
            "--frames" => {
                frames = args
                    .next()
                    .ok_or("Missing frame count")?
                    .parse()
                    .map_err(|_| "Invalid frame count")?
            }
            "--window-size" => {
                let size = args.next().ok_or("Missing window size")?;
                let (w, h) = size.split_once('x').ok_or("Use WIDTHxHEIGHT")?;
                let w = w.parse::<u32>().map_err(|_| "Invalid window width")?;
                let h = h.parse::<u32>().map_err(|_| "Invalid window height")?;
                let minimum = if cfg!(target_os = "emscripten") {
                    (1, 1)
                } else {
                    (640, 480)
                };
                if !(minimum.0..=3840).contains(&w) || !(minimum.1..=2160).contains(&h) {
                    return Err("Window size outside supported bounds".into());
                }
                window_size = (w, h);
            }
            "--screenshot" => {
                screen = Some(PathBuf::from(args.next().ok_or("Missing screenshot path")?))
            }
            "--report" => report = Some(PathBuf::from(args.next().ok_or("Missing report path")?)),
            "--software" => software = true,
            "--hidden" => hidden = true,
            "--uncapped-diagnostic" => uncapped_diagnostic = true,
            "--no-ui-cache" => no_ui_cache = true,
            "--no-ground-cache" => no_ground_cache = true,
            "--self-check" => check = true,
            "--help" => {
                println!(
                    "warzone-app-client --pack DIR --profile DIR [--frames N] [--screenshot PNG] [--report JSON] [--self-check] [--software] [--hidden]"
                );
                println!(
                    "AI experiment: --ai-train DIR or --ai-lab baseline|CHECKPOINT [--ai-value VALUE.json [--ai-simulations N]] [--ai-scenario standard|crossfire|headquarters|flank|duel|switchback|breach|salient|screen|strongpoint] [--ai-mode headquarters|raid|elimination|pvp] [--ai-demo-log FILE]"
                );
                return Ok(());
            }
            _ => return Err(format!("Unknown option {arg}")),
        }
    }
    // Browser builds expose the real game only. Keeping replay/report switches
    // constant removes the large native diagnostic branch from the hot loop,
    // which otherwise exhausts memory in Chromium's optimizing WASM compiler.
    #[cfg(target_os = "emscripten")]
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pack" => pack = Some(PathBuf::from(args.next().ok_or("Missing pack")?)),
            "--profile" => {
                profile_path = Some(PathBuf::from(args.next().ok_or("Missing profile")?))
            }
            "--window-size" => {
                let size = args.next().ok_or("Missing window size")?;
                let (w, h) = size.split_once('x').ok_or("Invalid window size")?;
                let w = w.parse::<u32>().map_err(|_| "Invalid width")?;
                let h = h.parse::<u32>().map_err(|_| "Invalid height")?;
                let minimum = if cfg!(target_os = "emscripten") {
                    (1, 1)
                } else {
                    (640, 480)
                };
                if !(minimum.0..=3840).contains(&w) || !(minimum.1..=2160).contains(&h) {
                    return Err("Window size outside supported bounds".into());
                }
                window_size = (w, h);
            }
            _ => return Err(format!("Unsupported browser option {arg}")),
        }
    }
    if check && frames < 90 {
        return Err("Self-check needs --frames 90 or more".into());
    }
    let pack = pack.ok_or("Use --pack to select a standalone scene package")?;
    let mut scene = Scene::load(&pack)?;
    #[cfg(not(target_os = "emscripten"))]
    if let Some(id) = puzzle_exam {
        use warzone_app_client::battle::{LabSelfPlayPolicy, LabSelfPlayValue, exam_lab_puzzles};
        let policy = LabSelfPlayPolicy::load(Path::new(
            ai_checkpoint.as_deref().ok_or("Missing puzzle policy")?,
        ))?;
        let value =
            LabSelfPlayValue::load(ai_value.as_deref().ok_or("Missing puzzle value network")?)?;
        let results = exam_lab_puzzles(&scene, &id, &policy, &value, ai_simulations.unwrap_or(64))?;
        println!(
            "{}",
            serde_json::to_string(&results).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    #[cfg(not(target_os = "emscripten"))]
    if ai_value.is_some()
        && ai_checkpoint
            .as_deref()
            .is_none_or(|name| name == "baseline")
        || ai_simulations.is_some() && ai_value.is_none()
    {
        return Err(
            "Use --ai-lab POLICY.json --ai-value VALUE.json [--ai-simulations N] for self-play"
                .into(),
        );
    }
    #[cfg(not(target_os = "emscripten"))]
    if (ai_scenario.is_some() || ai_mode.is_some()) && ai_checkpoint.is_none() {
        return Err("--ai-scenario and --ai-mode require --ai-lab".into());
    }
    #[cfg(not(target_os = "emscripten"))]
    if let Some(directory) = ai_training {
        if ai_checkpoint.is_some() {
            return Err("Choose either --ai-train or --ai-lab".into());
        }
        let report = warzone_app_client::battle::train_lab(&scene, &directory)?;
        println!("{report:#}");
        return Ok(());
    }
    #[cfg(not(target_os = "emscripten"))]
    if demo_path.is_some()
        && (ai_checkpoint.is_none()
            || ai_value.is_none()
            || ai_mode != Some(warzone_app_client::battle::LabObjective::Pvp)
            || matches!(
                ai_scenario,
                Some(warzone_app_client::battle::LabScenario::Puzzle(_))
            )
            || manual_puzzle_defence)
    {
        return Err("Attack recording requires a disposable PvP self-play lab".into());
    }
    #[cfg(not(target_os = "emscripten"))]
    let ai_lab = ai_checkpoint
        .map(|selection| {
            if let Some(value) = ai_value {
                return warzone_app_client::battle::configure_self_play_lab(
                    &mut scene,
                    Path::new(&selection),
                    &value,
                    ai_simulations.unwrap_or(32),
                    ai_scenario.unwrap_or_default(),
                    ai_mode,
                );
            }
            let checkpoint = if selection == "baseline" {
                None
            } else {
                Some(warzone_app_client::battle::Checkpoint::load(Path::new(
                    &selection,
                ))?)
            };
            warzone_app_client::battle::configure_lab(
                &mut scene,
                checkpoint,
                ai_scenario.unwrap_or_default(),
                ai_mode,
            )
        })
        .transpose()?;
    #[cfg(not(target_os = "emscripten"))]
    if manual_puzzle_defence {
        scene
            .combat
            .as_mut()
            .ok_or("Missing combat")?
            .enable_puzzle_defence()?;
    }
    #[cfg(target_os = "emscripten")]
    let ai_lab: Option<String> = None;
    let diagnostic = production_check.is_some()
        || systems_check.is_some()
        || world_check.is_some()
        || construction_check.is_some()
        || lifecycle_check.is_some()
        || workshop_check.is_some()
        || mission_script.is_some()
        || ai_lab.is_some();
    if (no_ui_cache || no_ground_cache) && !diagnostic {
        return Err("Render cache comparison requires a separate diagnostic profile".into());
    }
    if uncapped_diagnostic && (!diagnostic || !(60..=2000).contains(&frames)) {
        return Err(
            "Uncapped timing requires separate diagnostic profile and60..2000frames".into(),
        );
    }
    if mission_script.is_some() && (!(20..=4096).contains(&frames) || scene.combat.is_none()) {
        return Err("Mission replay requires combat pack and20..4096frames".into());
    }
    if workshop_check.is_some()
        && (frames < 60
            || scene.workshop.is_none()
            || !matches!(
                workshop_check.as_deref(),
                Some(
                    "train-start"
                        | "train-wait"
                        | "train-cancel"
                        | "train-place"
                        | "lab-buy"
                        | "lab-finish"
                        | "craft-start"
                        | "craft-wait"
                        | "craft-collect"
                        | "steel-start"
                        | "steel-collect"
                        | "research-start"
                        | "research-wait"
                        | "research-collect"
                        | "train-commando"
                        | "view"
                )
            ))
    {
        return Err("Invalid workshop check or frame count".into());
    }
    if lifecycle_check.is_some()
        && (frames < 60
            || scene.lifecycle.is_none()
            || !matches!(
                lifecycle_check.as_deref(),
                Some("sell" | "cancel" | "repair" | "view")
            ))
    {
        return Err(
            "Lifecycle check needs --frames>=60, lifecycle pack, sell|cancel|repair|view".into(),
        );
    }
    if construction_check.is_some()
        && (frames < 80
            || scene.construction.is_none()
            || !matches!(
                construction_check.as_deref(),
                Some("place" | "cancel" | "wait" | "half" | "finish" | "view" | "produce")
            ))
    {
        return Err("Construction check needs --frames>=80, construction pack, place|cancel|wait|half|finish|view|produce".into());
    }
    if world_check.is_some()
        && (frames < 60
            || scene.world.is_none()
            || !matches!(
                world_check.as_deref(),
                Some("move" | "rotate" | "cancel" | "view")
            ))
    {
        return Err(
            "World check needs --frames >=60, world pack, and move|rotate|cancel|view".into(),
        );
    }
    if (test_now.is_some() || test_now_ms.is_some() || test_entropy.is_some()) && !diagnostic {
        return Err(
            "Test clock/entropy require --production-check and a separate diagnostic profile"
                .into(),
        );
    }
    if production_check.is_some()
        && (frames < 40
            || !matches!(
                production_check.as_deref(),
                Some("start" | "wait" | "collect" | "idle")
            ))
    {
        return Err("Production check requires --frames >=40 and start|wait|collect|idle".into());
    }
    if systems_check.is_some()
        && (frames < 60
            || !matches!(
                systems_check.as_deref(),
                Some("claim" | "view" | "shop" | "inventory" | "unlock")
            ))
    {
        return Err(
            "Systems check needs --frames >=60 and claim|view|shop|inventory|unlock".into(),
        );
    }
    #[cfg(not(target_os = "emscripten"))]
    let profile_path = profile_path.ok_or("Use --profile for a separate native save directory")?;
    #[cfg(target_os = "emscripten")]
    let profile_path = profile_path
        .filter(|path| path == Path::new("/online"))
        .ok_or("Для игры требуется серверный профиль")?;
    if ai_lab.is_some()
        && profile_path.exists()
        && std::fs::read_dir(&profile_path)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err("AI lab requires an empty, disposable profile directory".into());
    }
    let pack_dir = pack.canonicalize().map_err(|e| e.to_string())?;
    // Assets and the copied source profile are immutable. The launcher also
    // guards its source-save path; the binary rejects any existing entity archive.
    if profile_path.join("Documents/Entities2.dat").exists() {
        return Err("Cannot use an original application save as a native profile".into());
    }
    std::fs::create_dir_all(&profile_path).map_err(|e| e.to_string())?;
    if profile_path
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(pack_dir)
    {
        return Err("Native profile must be outside the asset pack".into());
    }
    let seed = save::digest(&std::fs::read(pack.join("scene.json")).map_err(|e| e.to_string())?);
    #[cfg(target_os = "emscripten")]
    {
        let online: warzone_app_client::online::Update = serde_json::from_slice(
            &std::fs::read(profile_path.join("profile.json")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        if let Some(raid) = online.raid {
            warzone_app_client::online::install_raid(&mut scene, raid)?;
        }
    }
    let mut profile = Profile::open(&profile_path, &scene, &seed, diagnostic)?;
    let mut deployment_draft = Vec::new();
    // Older servers acknowledge one deployment edit at a time.
    let mut pending_returns = Vec::new();
    if profile.online()
        && let Some(session) = profile.state.mission.as_ref().filter(|session| {
            session.battle.phase == "placement" && browser::deployment_draft_available(session)
        })
    {
        let restored = browser::restore_deployment_draft(&session.id);
        if !restored.is_empty() && profile.state.edit_deployment(&scene, &restored).is_ok() {
            deployment_draft = restored;
        }
    }
    scene.select_language(profile.state.language_id())?;
    let mut world = scene.clone();
    world.entities = profile.state.world_entities(&scene)?;
    if test_now.is_some() && test_now_ms.is_some() {
        return Err("Choose one diagnostic clock".into());
    }
    let fixed_ms = match test_now {
        Some(t) => Some(t.checked_mul(1000).ok_or("Invalid test time")?),
        None => test_now_ms,
    };
    let wall_ms = || {
        fixed_ms
            .or_else(warzone_app_client::browser::server_time_ms)
            .unwrap_or_else(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64
            })
    };
    let wall = || wall_ms() / 1000;
    #[allow(unused_mut)]
    let mut puzzle_instruction: Option<String> = None;
    #[allow(unused_mut)]
    let mut puzzle_before_opening = None;
    #[cfg(not(target_os = "emscripten"))]
    if ai_lab.is_some() {
        let mut state = profile.state.clone();
        state.resources.insert("level".into(), 5);
        state.sync_preferences();
        let now = wall();
        let (mut state, _) = state.open_raid_revenge(&scene, now, || Ok(13))?;
        if let Some(scenario) = ai_scenario
            && let Some(start) = scenario.start_puzzle(&scene, &mut state, now)?
        {
            puzzle_instruction = Some(start.instruction);
            puzzle_before_opening = start.before_opening;
        }
        profile.commit(&scene, state)?;
    }
    #[cfg(not(target_os = "emscripten"))]
    let mut demo = demo_path.and_then(|path| {
        attack_demo::Recorder::open(
            &path,
            &scene,
            profile.state.mission.as_ref()?,
            ai_scenario.unwrap_or_default(),
            ai_simulations.unwrap_or(32),
            mission_script.is_some(),
        )
    });
    if profile.state.mission.is_none()
        && scene
            .combat
            .as_ref()
            .is_some_and(|c| c.tutorial_steps.len() == 27)
        && profile.state.systems.as_ref().is_some_and(|p| {
            !p.flag("TutorialComplete") && !p.flag("tutorialCompleted") && !p.flag("Mission-5000")
        })
    {
        let (next, _) = profile.evaluate(
            &scene,
            Op::Mission(warzone_app_client::mission::Command::Open(
                "tutorial_mission".into(),
            )),
            wall_ms(),
            save::entropy,
        )?;
        profile.commit(&scene, next)?;
    }
    if systems_check.as_deref() == Some("claim") {
        if !profile.state.actions.is_empty() {
            return Err("Systems claim check requires a NEW diagnostic profile".into());
        }
        let mut fixture = profile.state.clone();
        fixture.resources.insert("exp".into(), 570);
        fixture.sync_preferences();
        profile.commit(&scene, fixture)?;
    }
    #[cfg(not(target_os = "emscripten"))]
    // SAFETY: Startup is still single-threaded, before SDL/video/audio workers
    // are initialized. SDL2 reads these values during video initialization.
    unsafe {
        std::env::set_var("SDL_VIDEO_X11_WMCLASS", "warzone-client");
        std::env::set_var("SDL_VIDEO_WAYLAND_WMCLASS", "warzone-client");
    }
    let sdl = sdl2::init()?;
    #[cfg(target_os = "emscripten")]
    sdl2::hint::set("SDL_EMSCRIPTEN_ASYNCIFY", "0"); // one explicit rAF yield per frame
    let video = sdl.video()?;
    let window_title = ai_lab.as_deref().unwrap_or("Warzone");
    let mut wb = video.window(window_title, window_size.0, window_size.1);
    // SDL's Emscripten resizable-window path replaces the backing buffer with
    // getBoundingClientRect(), losing Retina pixels and swapping axes for the
    // portrait fallback. The web shell owns canvas sizing; native windows keep
    // the usual OS resize behaviour.
    #[cfg(not(target_os = "emscripten"))]
    wb.resizable();
    wb.position_centered();
    if hidden {
        wb.hidden();
    }
    let mut window = wb.build().map_err(|e| e.to_string())?;
    window
        .set_minimum_size(640, 480)
        .map_err(|e| e.to_string())?;
    let builder = window.into_canvas();
    let mut canvas = if software {
        // An explicit driver index wins over an inherited SDL_RENDER_DRIVER.
        let index = sdl2::render::drivers()
            .position(|d| d.name == "software")
            .ok_or("SDL software renderer is unavailable")?;
        builder.index(index as u32).software().build()
    } else {
        if uncapped_diagnostic {
            builder.accelerated().build()
        } else {
            builder.accelerated().present_vsync().build()
        }
    }
    .map_err(|e| e.to_string())?;
    let vsync_active = !software
        && !uncapped_diagnostic
        && canvas.info().flags & sdl2::sys::SDL_RendererFlags::SDL_RENDERER_PRESENTVSYNC as u32
            != 0;
    println!(
        "Native renderer: {}; entities: {}; terrain sprites: {}",
        canvas.info().name,
        world.entities.len(),
        scene.terrain.len()
    );
    if let Ok(raw) = std::fs::read(pack.join("app-icon.png")) {
        let decoder = png::Decoder::new(std::io::Cursor::new(raw));
        if let Ok(mut reader) = decoder.read_info()
            && let Some(size) = reader.output_buffer_size()
        {
            let mut pixels = vec![0; size];
            if let Ok(info) = reader.next_frame(&mut pixels) {
                let rgba = match info.color_type {
                    png::ColorType::Rgba => pixels[..info.buffer_size()].to_vec(),
                    png::ColorType::Rgb => pixels[..info.buffer_size()]
                        .chunks_exact(3)
                        .flat_map(|p| [p[0], p[1], p[2], 255])
                        .collect(),
                    _ => vec![],
                };
                if !rgba.is_empty() {
                    let mut rgba = rgba;
                    if let Ok(surface) = sdl2::surface::Surface::from_data(
                        &mut rgba,
                        info.width,
                        info.height,
                        info.width * 4,
                        sdl2::pixels::PixelFormatEnum::RGBA32,
                    ) {
                        canvas.window_mut().set_icon(surface);
                    };
                }
            }
        }
    }
    let creator = canvas.texture_creator();
    let mut art = render::Art::load(&creator, &scene, &pack)?;
    art.trace_source_buttons = report.is_some();
    art.cache_source_views = !software && !no_ui_cache;
    art.cache_ground = !no_ground_cache;
    let mut audio_error = None;
    let mut audio = match audio::Audio::open(&sdl, &scene, &pack) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Звук недоступен: {e}");
            audio_error = Some(e);
            None
        }
    };
    if let Some(a) = &mut audio {
        a.sync(&profile.state);
    }
    warzone_app_client::browser::update_display_density();
    let mut zoom_factor = warzone_app_client::browser::zoom_factor();
    let (w, h) = canvas.output_size()?;
    let mut camera = Camera {
        x: profile.state.camera[0],
        y: profile.state.camera[1],
        zoom: browser::base_opening_zoom(profile.state.camera[2]) * zoom_factor,
        width: w,
        height: h,
    };
    #[cfg(target_os = "emscripten")]
    art.warm_menus(&mut canvas, &scene, &profile.state, &camera)?;
    let mut input = Input {
        selected: profile
            .state
            .selected
            .as_ref()
            .and_then(|uid| world.entities.iter().position(|e| &e.uid == uid)),
        ..Input::default()
    };
    let mut view_revision = u64::MAX;
    let mut view_time = 0;
    let mut recipe_index = 0usize;
    let mut ui = ui::Ui::default();
    ui.online = profile.online();
    ui.initialize_level(&profile.state);
    ui.enable_bottom_motion();
    ui.initialize_receipts(profile.state.revision);
    let mut tactical = if profile.state.mission.is_some() && !profile.state.mission_paused() {
        // Sync the first frame through the same animation path as a normal half-turn.
        let first = puzzle_before_opening.take();
        match tactical::Ui::new(&scene, first.as_ref().unwrap_or(&profile.state), w, h) {
            Ok(controller) => Some(controller),
            Err(error) => {
                ui.notice = Some(format!("Не удалось открыть сохранённый бой: {error}"));
                None
            }
        }
    } else {
        None
    };
    let mut editor = editor::Editor::default();
    let mut base_visit: Option<base_visit::Visit> = None;
    let mut raid_replay: Option<app::replay::Replay> = None;
    #[cfg(target_os = "emscripten")]
    let mut map_toolbar = (false, 0, 0);
    #[cfg(target_os = "emscripten")]
    let mut nickname_rect = None;
    let mut message = if let Some(instruction) = &puzzle_instruction {
        instruction.as_str()
    } else if ai_lab.is_some() {
        "Тренировочный рейд · Размести отряды в зоне высадки"
    } else if tactical.is_some() {
        "Бой восстановлен · Q — цели · Закрытие окна сохраняет бой"
    } else {
        "H — харвестер · U — казарма · N — исследования · F5 — миссия"
    }
    .to_string();
    let mut action_results = Vec::new();
    let mut mission_action_trace = Vec::new();
    let mut script_camera_wait_frames = 0;
    let mut layout_results = Vec::new();
    let mut layout_previews = Vec::new();
    let mut events = sdl.event_pump()?;
    let push = sdl.event()?;
    #[cfg(target_os = "emscripten")]
    let mut saved_pose = (profile.state.camera, input.selected);
    #[cfg(target_os = "emscripten")]
    let mut observed_pose = saved_pose;
    #[cfg(target_os = "emscripten")]
    let mut pose_changed = Instant::now();
    let started = Instant::now();
    let mut period = Instant::now();
    let mut last_frames = 0;
    let mut count = 0;
    let mut draws = 0;
    let mut fps_samples = Vec::new();
    let mut frame_metrics = frame_metrics::FrameMetrics::default();
    let mut screenshots = Vec::new();
    let mut motion_samples = Vec::new();
    let mut quest_camera_samples = Vec::new();
    let mut loading_frames = 0u64;
    let mut pending_turn: Option<(BattleCommand, Instant)> = None;
    let mut pvp_frame = None;
    let mut pending_base: Option<BaseRequest> = None;
    let mut next_daily_check = 0_i64;
    let mut timer_schedule: Option<(u64, Option<i64>)> = None;
    let mut deferred_input = input_events::Deferred::default();
    'app: loop {
        // Canvas resizing/fullscreen need not produce SDL SizeChanged on the
        // web. Both base and battle must use the actual drawing-buffer size
        // before building hit targets or consuming the next pointer event.
        warzone_app_client::browser::update_display_density();
        let next_zoom_factor = warzone_app_client::browser::zoom_factor();
        if next_zoom_factor != zoom_factor {
            camera.zoom *= next_zoom_factor / zoom_factor;
            if let Some(controller) = &mut tactical {
                controller.camera.zoom *= next_zoom_factor / zoom_factor;
            }
            if let Some(visit) = &mut base_visit {
                visit.camera.zoom *= next_zoom_factor / zoom_factor;
            }
            if let Some(viewer) = &mut raid_replay {
                viewer.camera.zoom *= next_zoom_factor / zoom_factor;
            }
            zoom_factor = next_zoom_factor;
        }
        #[cfg(target_os = "emscripten")]
        let (output_width, output_height) = warzone_app_client::browser::drawing_size();
        #[cfg(not(target_os = "emscripten"))]
        let (output_width, output_height) = canvas.output_size()?;
        #[cfg(target_os = "emscripten")]
        if canvas.window().size() != (output_width, output_height) {
            canvas
                .window_mut()
                .set_size(output_width, output_height)
                .map_err(|e| e.to_string())?;
        }
        if (camera.width, camera.height) != (output_width, output_height) {
            deferred_input.clear();
        }
        camera.width = output_width;
        camera.height = output_height;
        if let Some(controller) = &mut tactical {
            controller.camera.width = output_width;
            controller.camera.height = output_height;
        }
        if let Some(visit) = &mut base_visit {
            visit.camera.width = output_width;
            visit.camera.height = output_height;
        }
        if let Some(viewer) = &mut raid_replay {
            viewer.camera.width = output_width;
            viewer.camera.height = output_height;
        }
        let pointer_cancelled = warzone_app_client::browser::take_pointer_cancel();
        if pointer_cancelled {
            deferred_input.clear();
            input.drag = None;
            ui.cancel_pointer();
            editor.cancel_pointer();
            if let Some(controller) = &mut tactical {
                controller.cancel_pointer();
            }
            if let Some(visit) = &mut base_visit {
                visit.cancel_pointer();
            }
            if let Some(viewer) = &mut raid_replay {
                viewer.cancel_pointer();
            }
        }

        if pending_base.is_some()
            && let Some(reply) = browser::poll_online_turn()
        {
            let request = pending_base.take().unwrap();
            let result = reply.and_then(|mut reply| {
                let update = &mut reply.update;
                if let BaseRequest::Remote(op) = &request {
                    match op {
                        Op::Replay(_) => {
                            let recording = update.replay.take().ok_or("Повтор боя недоступен")?;
                            raid_replay = Some(app::replay::Replay::new(
                                &scene,
                                recording,
                                &camera,
                                profile.state.language_id(),
                            )?);
                            ui.cancel_pointer();
                            if let Some(a) = &mut audio {
                                a.event("ui/window_show");
                            }
                            return Ok(None);
                        }
                        Op::VisitBase(code) => {
                            let base = update.visit.take().ok_or("База игрока недоступна")?;
                            base_visit = Some(
                                base_visit::Visit::new(
                                    &scene,
                                    base,
                                    &camera,
                                    profile.state.language_id() == 1,
                                )?
                                .with_profile(
                                    code,
                                    &ui.friends,
                                    &ui.standings,
                                ),
                            );
                            ui.cancel_pointer();
                            if let Some(a) = &mut audio {
                                a.event("ui/window_show");
                            }
                            return Ok(None);
                        }
                        Op::FindOpponent | Op::Revenge(_) => {
                            let raid = update
                                .raid
                                .take()
                                .ok_or("Сервер не вернул базу противника")?;
                            warzone_app_client::online::install_raid(&mut scene, raid)?;
                        }
                        Op::AcknowledgeAward(_) => {
                            ui.dismiss_award();
                            if let Some(a) = &mut audio {
                                a.event("ui/window_hide");
                            }
                        }
                        _ => {
                            match op {
                                Op::FriendsList => {
                                    if let Some(friends) = update.friends.take() {
                                        ui.friends = friends;
                                        ui.kind = Some(ui::Kind::Friends);
                                        ui.reset_dialog_scroll();
                                    } else {
                                        ui.notice = Some("Список друзей недоступен".into());
                                    }
                                }
                                Op::DefenceHistory => {
                                    ui.defences = std::mem::take(&mut update.defences);
                                    ui.kind = Some(ui::Kind::Defences);
                                }
                                Op::LeagueStandings => {
                                    ui.standings = std::mem::take(&mut update.standings);
                                    ui.select_current_league(&update.state);
                                }
                                _ => {}
                            }
                            update.changed = true;
                            if let Some(a) = &mut audio {
                                a.event("ui/window_show");
                            }
                            editor.cancel();
                        }
                    }
                }
                let value = Profile::receive_online(&profile.state, reply.update);
                if value.is_none() {
                    let missing = match &request {
                        BaseRequest::Settle | BaseRequest::Remote(_) => None,
                        BaseRequest::Layout(_) => Some("Размещение недоступно"),
                        BaseRequest::StartProduction { .. }
                        | BaseRequest::ProductionTopup
                        | BaseRequest::Keyboard { .. } => Some("Производство пока недоступно"),
                        _ => Some("Действие пока недоступно"),
                    };
                    if let Some(error) = missing {
                        return Err(error.into());
                    }
                }
                Ok(value.map(|(state, message)| (state, message, reply.incremental)))
            });
            match result {
                Ok(Some((mut next, text, incremental))) => {
                    if let BaseRequest::StartProduction { uid, .. } = &request {
                        next.camera = camera.saved_pose();
                        next.restore_base_selection(Some(uid.clone()));
                    }
                    if matches!(
                        request,
                        BaseRequest::Layout(_) | BaseRequest::Keyboard { .. }
                    ) {
                        next.camera = camera.saved_pose();
                    }
                    reconcile_deployment_draft(
                        &scene,
                        &profile.state,
                        &mut next,
                        &mut deployment_draft,
                    );
                    if incremental {
                        profile.commit_online_delta(&scene, next)?;
                    } else {
                        profile.commit(&scene, next)?;
                    }
                    if !matches!(
                        request,
                        BaseRequest::Settle | BaseRequest::Silent | BaseRequest::Remote(_)
                    ) || matches!(
                        request,
                        BaseRequest::Remote(Op::FindOpponent | Op::Revenge(_))
                    ) {
                        message = text;
                    }
                    match &request {
                        BaseRequest::Collect { close_panel } => {
                            input.selected = None;
                            ui.selection = None;
                            if *close_panel {
                                ui.kind = None;
                            }
                        }
                        BaseRequest::StartProduction { deselect, .. } => {
                            if *deselect {
                                input.selected = None;
                                ui.selection = None;
                            }
                            action_results.push(true);
                        }
                        BaseRequest::ProductionTopup => {
                            input.selected = None;
                            ui.selection = None;
                            ui.kind = None;
                        }
                        BaseRequest::Action(operation) => {
                            if let Some(id) = finish_base_action(
                                operation,
                                &scene,
                                &profile.state,
                                &mut ui,
                                &mut input,
                            ) {
                                plan_unlocked_building(
                                    &scene,
                                    &profile.state,
                                    &mut ui,
                                    &mut editor,
                                    &mut camera,
                                    &mut message,
                                    id,
                                );
                            }
                        }
                        BaseRequest::Layout(edit) => {
                            let now = profile
                                .state
                                .clock(scene.economy.as_ref().unwrap(), wall())?;
                            world.entities = profile.state.world_entities_at(&scene, Some(now))?;
                            view_revision = profile.state.revision;
                            view_time = now;
                            input.selected =
                                profile.state.selected.as_ref().and_then(|uid| {
                                    world.entities.iter().position(|e| &e.uid == uid)
                                });
                            if editor.continue_purchase(&scene, &profile.state, &camera, edit) {
                                input.selected = None;
                            }
                            layout_results.push(true);
                        }
                        BaseRequest::Keyboard { uid } => {
                            if profile.state.gathering(uid) {
                                input.selected = None;
                                ui.selection = None;
                            }
                            action_results.push(true);
                        }
                        BaseRequest::ClearSelected => {
                            input.selected = None;
                            editor.cancel();
                        }
                        BaseRequest::QuestStory(id) => {
                            ui.quest_story_committed(&scene, &profile.state, *id);
                        }
                        BaseRequest::Language(id) => {
                            scene.select_language(*id)?;
                            world = scene.clone();
                            ui.kind = None;
                            input.selected = None;
                            view_revision = u64::MAX;
                        }
                        BaseRequest::Remote(Op::FindOpponent | Op::Revenge(_)) => {
                            tactical = Some(tactical::Ui::new(
                                &scene,
                                &profile.state,
                                camera.width,
                                camera.height,
                            )?);
                            ui.kind = None;
                            editor.cancel();
                        }
                        _ => {}
                    }
                }
                Ok(None) => {}
                Err(text) => {
                    deferred_input.clear();
                    ui.cancel_pointer();
                    input.drag = None;
                    match request {
                        BaseRequest::Remote(Op::AcknowledgeAward(_)) => ui.award_error = true,
                        BaseRequest::Layout(_) => {
                            message = text;
                            layout_results.push(false);
                        }
                        BaseRequest::QuestStory(_) | BaseRequest::ClearSelected => message = text,
                        _ => {
                            *active_notice(&mut ui, &mut tactical) = Some(text.clone());
                            message = text;
                            if matches!(
                                request,
                                BaseRequest::StartProduction { .. } | BaseRequest::Keyboard { .. }
                            ) {
                                action_results.push(false);
                            }
                        }
                    }
                }
            }
            #[cfg(target_os = "emscripten")]
            if matches!(request, BaseRequest::Preferences) {
                browser::finish_preferences();
            }
        }

        if pending_turn.is_none()
            && pending_base.is_none()
            && raid_replay.is_none()
            && let Some(mut update) = browser::take_online_recovery().or_else(|| {
                if tactical.is_none()
                    && base_visit.is_none()
                    && ui.kind.is_none()
                    && ui.notice.is_none()
                    && !ui.editing
                    && input.drag.is_none()
                    && profile.online()
                {
                    browser::take_defence_refresh()
                } else {
                    None
                }
            })
        {
            timer_schedule = None;
            deferred_input.clear();
            if let Some(raid) = update.raid.take() {
                warzone_app_client::online::install_raid(&mut scene, raid)?;
            }
            let keep_battle_ui = if update.message == "Недостаточно энергии" {
                let now = update
                    .state
                    .clock(scene.economy.as_ref().unwrap(), wall())?;
                if let Some(controller) = &mut tactical {
                    controller.recover_energy_refill(
                        &scene,
                        &profile.state,
                        &mut update.state,
                        now,
                    )?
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
            reconcile_deployment_draft(
                &scene,
                &profile.state,
                &mut update.state,
                &mut deployment_draft,
            );
            let battle_notice = tactical.as_mut().and_then(|controller| {
                controller.take_recovery_notice(&profile.state, &update.state, &update.message)
            });
            profile.commit(&scene, update.state)?;
            scene.select_language(profile.state.language_id())?;
            world = scene.clone();
            world.entities = profile.state.world_entities_at(
                &scene,
                Some(
                    profile
                        .state
                        .clock(scene.economy.as_ref().unwrap(), wall())?,
                ),
            )?;
            view_revision = u64::MAX;
            input.selected = profile
                .state
                .selected
                .as_ref()
                .and_then(|uid| world.entities.iter().position(|e| &e.uid == uid));
            input.drag = None;
            editor.cancel();
            base_visit = None;
            ui.cancel_pointer();
            ui.kind = None;
            // Recovery can include a level gained during a timed-out raid.
            // Keep the notification pending until the base is visible.
            ui.initialize_receipts(profile.state.revision);
            if !keep_battle_ui {
                tactical = if profile.state.mission.is_some() && !profile.state.mission_paused() {
                    let mut controller =
                        tactical::Ui::new(&scene, &profile.state, camera.width, camera.height)?;
                    ui.notice = None;
                    controller.notice = battle_notice;
                    Some(controller)
                } else {
                    None
                };
            }
        }
        #[cfg(target_os = "emscripten")]
        {
            let ready = pending_turn.is_none() && pending_base.is_none() && raid_replay.is_none();
            if let Some(operation) = browser::poll_preferences(&profile.state, ready) {
                match browser::begin_online_turn(&operation) {
                    Ok(()) => pending_base = Some(BaseRequest::Preferences),
                    Err(error) => {
                        *active_notice(&mut ui, &mut tactical) = Some(error);
                        browser::finish_preferences();
                    }
                }
            }
        }

        let tick = Instant::now();
        ui.animation_seconds = started.elapsed().as_secs_f64();
        if tactical.is_none()
            && ui.advance_quest_camera(&mut camera)
            && mission_script.is_some()
            && quest_camera_samples.len() < 2048
        {
            quest_camera_samples.push(serde_json::json!({"frame":count,"seconds":ui.animation_seconds,"x":camera.x,"y":camera.y,"scrolling":ui.quest_scrolling()}));
        }

        let now = profile
            .state
            .clock(scene.economy.as_ref().unwrap(), wall())?;
        editor.now = now;
        // An open base may cross midnight without another player action.
        // The server owns the roll. Throttle retries for a skewed local clock.
        if profile.online()
            && tactical.is_none()
            && pending_turn.is_none()
            && pending_base.is_none()
            && raid_replay.is_none()
            && profile.state.mission.is_none()
            && now >= next_daily_check
        {
            next_daily_check = now + 1;
            if profile
                .state
                .resources
                .get("level")
                .copied()
                .unwrap_or_default()
                >= 5
                && warzone_app_client::daily::due(&profile.state, wall())
            {
                next_daily_check = now + 60;
                pending_base = input.begin_base_request(
                    &mut ui,
                    &Op::PvpStatus,
                    BaseRequest::Remote(Op::PvpStatus),
                );
            }
        }
        if let Some(controller) = &mut tactical
            && pending_turn.is_none()
            && pending_base.is_none()
            && controller.pvp_timeout_due(&profile.state, now)
        {
            let command = BattleCommand::PvpTimeout;
            let operation = Op::Mission(command.clone());
            if profile.online() {
                match browser::begin_online_turn(&operation) {
                    Ok(()) => pending_turn = Some((command, Instant::now())),
                    Err(error) => controller.notice = Some(error),
                }
            } else {
                match profile.evaluate(&scene, operation, wall_ms(), || {
                    test_entropy.map(Ok).unwrap_or_else(save::entropy)
                }) {
                    Ok((next, text)) => {
                        profile.commit(&scene, next)?;
                        message = text;
                    }
                    Err(error) => controller.notice = Some(error),
                }
            }
        }
        if let Some(controller) = &mut tactical {
            controller.update_clock(&scene, &profile.state, now);
        }
        // A sweep can cross several Academy and research drops. Process each
        // against the latest acknowledged profile without cancelling the drag.
        if tactical.is_none()
            && pending_turn.is_none()
            && pending_base.is_none()
            && raid_replay.is_none()
            && base_visit.is_none()
            && ui.notice.is_none()
            && let Some(id) = ui.take_reward_request(&profile.state)
        {
            let operation = Op::PickupBonus(id);
            if profile.online() {
                match browser::begin_online_turn(&operation) {
                    Ok(()) => pending_base = Some(BaseRequest::Silent),
                    Err(error) => ui.notice = Some(error),
                }
            } else {
                match profile.evaluate(&scene, operation, wall_ms(), save::entropy) {
                    Ok((next, _)) => profile.commit(&scene, next)?,
                    Err(error) => ui.notice = Some(error),
                }
            }
        }
        if pending_turn.is_none()
            && pending_base.is_none()
            && raid_replay.is_none()
            && (!profile.online() || active_notice(&mut ui, &mut tactical).is_none())
        {
            let frame_wall_ms = wall_ms();
            let game_ms = profile.state.callback_game_ms(&scene, frame_wall_ms)?;
            if timer_schedule.is_none_or(|(revision, next)| {
                revision != profile.state.revision || next.is_some_and(|next| game_ms >= next)
            }) {
                let revision = profile.state.revision;
                let mut next_deadline: Option<i64> = None;
                for timer in Timer::ORDER {
                    let Some(deadline) = timer.deadline_ms(&profile.state, &scene, now)? else {
                        continue;
                    };
                    let deadline = if deadline <= game_ms {
                        if profile.online() {
                            match browser::begin_online_turn(&Op::Settle(timer)) {
                                Ok(()) => pending_base = Some(BaseRequest::Settle),
                                Err(error) => *active_notice(&mut ui, &mut tactical) = Some(error),
                            }
                            next_deadline = Some(game_ms + 50);
                            break;
                        }
                        match profile.evaluate_from(
                            &scene,
                            &profile.state,
                            Op::Settle(timer),
                            frame_wall_ms,
                            || test_entropy.map(Ok).unwrap_or_else(save::entropy),
                        ) {
                            Ok(Some((next, _))) => profile.commit(&scene, next)?,
                            Ok(None) => {}
                            Err(error) => {
                                *active_notice(&mut ui, &mut tactical) = Some(error);
                                next_deadline = Some(game_ms + 50);
                                break;
                            }
                        }
                        game_ms + 50
                    } else {
                        deadline
                    };
                    next_deadline =
                        Some(next_deadline.map_or(deadline, |other| other.min(deadline)));
                }
                timer_schedule = Some((revision, next_deadline));
            }
        }
        if tactical.is_none() {
            if profile.state.revision != view_revision
                || profile
                    .state
                    .world_visuals_changed(&scene, &world.entities, view_time, now)
            {
                let selected = input
                    .selected
                    .and_then(|i| world.entities.get(i))
                    .map(|e| e.uid.clone());
                world.entities = profile.state.world_entities_at(&scene, Some(now))?;
                input.selected =
                    selected.and_then(|uid| world.entities.iter().position(|e| e.uid == uid));
                view_revision = profile.state.revision;
            }
            view_time = now;
        }

        if let Some(script) = &mission_script {
            // Admit pending presentation/camera/story state before consulting
            // input readiness. A motion can finish between rendered frames;
            // otherwise its first story key sees a stale empty animation group
            // and is consumed by the newly initialized source text lock.
            if let Some(controller) = &mut tactical {
                controller.sync(&scene, &profile.state)?;
            } else {
                ui.update_time_ms(
                    &scene,
                    &profile.state,
                    profile.state.callback_game_ms(&scene, wall_ms())?,
                );
            }
            // Real pointer input is locked while an original scripted camera
            // pan runs. A fixed-frame diagnostic must wait for that same UI,
            // not silently drop a paid shot and execute the remaining trace
            // against a different battle. The ordinary game clock, animation
            // and all source rules keep running; only the test-script cursor
            // is delayed, bounded by the4096frame diagnostic limit.
            ui.preview_drag_geometry =
                editor.drag_geometry(&scene, &world, &profile.state, &camera);
            let script_frame = count - script_camera_wait_frames;
            let waiting = script["steps"].as_array().is_some_and(|steps| {
                steps.iter().any(|step| {
                    if step["frame"].as_u64() != Some(script_frame) {
                        return false;
                    }
                    let action = &step["action"];
                    let pointer = action[0].as_str().is_some_and(|kind| kind != "key");
                    let advance = action[0] == "key"
                        && (action[1] == "Enter" || action[1] == "Space")
                        || pointer && (action[0] == "battle_ui" || action[0] == "ui");
                    tactical.as_ref().map_or_else(
                        || !ui.bottom_input_ready() || advance && !ui.story_input_ready(),
                        |u| {
                            !u.result_presentation_ready()
                                || pointer
                                    && (u.script_pointer_blocked(&scene, &profile.state)
                                        || u.script_bonus_obstructs(&scene, &profile.state, action))
                                || advance && !u.story_input_ready(&scene, &profile.state)
                        },
                    )
                })
            });
            if waiting {
                script_camera_wait_frames += 1;
            } else {
                tactical::script(
                    script_frame,
                    script,
                    &push,
                    canvas.window().id(),
                    tactical.as_ref(),
                    &scene,
                    &camera,
                    &profile.state,
                    &ui,
                )
                .map_err(|e| {
                    format!(
                        "Diagnostic script frame {script_frame}: {e}; recent commands={:?}",
                        mission_action_trace
                            .iter()
                            .rev()
                            .take(3)
                            .collect::<Vec<_>>()
                    )
                })?;
            }
        }
        if let Some(mode) = world_check.as_deref() {
            let grab = editor.drag_geometry(&scene, &world, &profile.state, &camera);
            layout_script(
                count,
                mode,
                &push,
                canvas.window().id(),
                &mut camera,
                &world,
                grab,
            )?;
        }
        if let Some(mode) = construction_check.as_deref() {
            construction_script(
                count,
                mode,
                &push,
                canvas.window().id(),
                &mut camera,
                &world,
                &scene,
                &profile.state,
            )?;
        }
        if let Some(mode) = lifecycle_check.as_deref() {
            lifecycle_script(
                count,
                mode,
                &push,
                canvas.window().id(),
                &mut camera,
                &world,
                &ui,
                &profile.state,
            )?;
        }
        if let Some(mode) = workshop_check.as_deref() {
            workshop_script(
                count,
                mode,
                &push,
                canvas.window().id(),
                &mut camera,
                &world,
                &scene,
                &profile.state,
            )?;
        }
        if check {
            if count == 40 {
                canvas
                    .window_mut()
                    .set_size(960, 680)
                    .map_err(|e| e.to_string())?;
            }
            script(count, &push, canvas.window().id(), &camera, &world)?;
        }
        if let Some(mode) = systems_check.as_deref() {
            if count == 5 && matches!(mode, "claim" | "unlock") {
                let type_id = if mode == "claim" { 1010 } else { 1007 };
                let i = world
                    .entities
                    .iter()
                    .position(|e| e.type_id == type_id)
                    .ok_or("Missing diagnostic building")?;
                input.selected = Some(i);
                let e = &world.entities[i];
                let p = scene.projection.project(e.x, e.y);
                camera.x = p[0];
                camera.y = p[1];
                if mode == "unlock" {
                    let c = scene.economy.as_ref().unwrap();
                    recipe_index = c.buildings[&type_id]
                        .recipes
                        .iter()
                        .position(|id| profile.state.needs_recipe_unlock(&scene, *id))
                        .ok_or("No locked recipe available")?;
                }
            }
            let click_frame = if mode == "claim" { 30 } else { 15 };
            if matches!(mode, "claim" | "shop")
                && (count == click_frame || count == click_frame + 1)
            {
                let r = render::modal_layout(&camera).claim;
                let x = r.x() + 30;
                let y = r.y() + 12;
                let event = if count == click_frame {
                    Event::MouseButtonDown {
                        timestamp: 0,
                        window_id: canvas.window().id(),
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    }
                } else {
                    Event::MouseButtonUp {
                        timestamp: 0,
                        window_id: canvas.window().id(),
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    }
                };
                push.push_event(event)?;
            }
            let key = match mode {
                "claim" => {
                    if count == 20 {
                        ui.index = profile
                            .state
                            .active_quests(&scene)
                            .iter()
                            .position(|q| q.id == 4)
                            .ok_or("Quest4 missing")?;
                    }
                    match count {
                        10 => Some(Keycode::Return),
                        20 => Some(Keycode::Q),
                        _ => None,
                    }
                }
                "unlock" => {
                    if count == 10 || count == 20 {
                        Some(Keycode::Return)
                    } else {
                        None
                    }
                }
                "shop" => {
                    if count == 5 {
                        ui.index = profile
                            .state
                            .shop_items(&scene)
                            .iter()
                            .position(|i| i.id == 4001)
                            .ok_or("Pack4001 missing")?;
                        Some(Keycode::B)
                    } else {
                        None
                    }
                }
                "inventory" => {
                    if count == 5 {
                        Some(Keycode::I)
                    } else {
                        None
                    }
                }
                _ => {
                    if count == 5 {
                        Some(Keycode::Q)
                    } else {
                        None
                    }
                }
            };
            if let Some(keycode) = key {
                push.push_event(Event::KeyDown {
                    timestamp: 0,
                    window_id: canvas.window().id(),
                    keycode: Some(keycode),
                    scancode: None,
                    keymod: Mod::NOMOD,
                    repeat: false,
                })?;
            }
        }
        if production_check.is_some() {
            if count == 5 {
                let i = world
                    .entities
                    .iter()
                    .position(|e| e.type_id == 1027)
                    .ok_or("Production check needs harvester")?;
                input.selected = Some(i);
                let e = &world.entities[i];
                let p = scene.projection.project(e.x, e.y);
                camera.x = p[0];
                camera.y = p[1];
            }
            if production_check.as_deref() == Some("collect") && (count == 10 || count == 11) {
                let (x, y) = (70, camera.height as i32 - 25);
                let event = if count == 10 {
                    Event::MouseButtonDown {
                        timestamp: 0,
                        window_id: canvas.window().id(),
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    }
                } else {
                    Event::MouseButtonUp {
                        timestamp: 0,
                        window_id: canvas.window().id(),
                        which: 0,
                        mouse_btn: MouseButton::Left,
                        clicks: 1,
                        x,
                        y,
                    }
                };
                push.push_event(event)?;
            }
            if count == 10 && !matches!(production_check.as_deref(), Some("idle" | "collect")) {
                // Real SDL event goes through the same control and transaction
                // as a user's Enter key. Test profiles cannot open as real games.
                push.push_event(Event::KeyDown {
                    timestamp: 0,
                    window_id: canvas.window().id(),
                    keycode: Some(Keycode::Return),
                    scancode: None,
                    keymod: Mod::NOMOD,
                    repeat: false,
                })?;
            }
        }
        let mut training_opened_this_frame = false;
        let frame_events = input_events::coalesce(events.poll_iter(), pointer_cancelled);
        #[cfg(target_os = "emscripten")]
        let frame_events = {
            let window = canvas.window().size();
            let output = canvas.output_size()?;
            warzone_app_client::browser::viewport(window, output);
            frame_events
                .into_iter()
                .map(|e| input_events::for_output(e, window, output))
                .collect::<Vec<_>>()
        };
        let mut replacement_raid = None;
        let mut completed_turn = if pending_turn.is_some() {
            browser::poll_online_turn().map(|reply| {
                let (command, started) = pending_turn.take().unwrap();
                (
                    command,
                    reply.and_then(|mut reply| {
                        replacement_raid = reply.update.raid.take();
                        Profile::receive_online(&profile.state, reply.update)
                            .map(|(state, text)| (Some(state), text, reply.incremental))
                            .ok_or_else(|| "Действие пока недоступно".into())
                    }),
                    started.elapsed().as_secs_f64() * 1000.,
                )
            })
        } else {
            None
        };
        if completed_turn
            .as_ref()
            .is_some_and(|(_, result, _)| result.is_err())
        {
            deferred_input.clear();
        }
        let replay = if pending_turn.is_none() && pending_base.is_none() {
            deferred_input.take()
        } else {
            Vec::new()
        };
        let frame_events = completed_turn
            .is_some()
            .then_some(None)
            .into_iter()
            .chain(replay.into_iter().chain(frame_events).map(Some));
        for event in frame_events {
            if let Some(viewer) = &mut raid_replay {
                match event {
                    Some(Event::Quit { .. }) => break 'app,
                    Some(event) => {
                        match viewer.event(event) {
                            Ok(None) => continue,
                            Ok(Some(control)) => {
                                if let Some(a) = &mut audio {
                                    a.event("ui/button_click");
                                }
                                if control != warzone_app_client::online::replay::Control::Exit {
                                    continue;
                                }
                            }
                            Err(reason) => ui.notice = Some(reason),
                        }
                        raid_replay = None;
                        ui.cancel_pointer();
                        if let Some(a) = &mut audio {
                            a.event("ui/window_hide");
                        }
                    }
                    None => {}
                }
                continue;
            }
            if let Some(visit) = &mut base_visit {
                match event {
                    Some(Event::Quit { .. }) => break 'app,
                    Some(event) => {
                        if visit.event(&scene, event) {
                            base_visit = None;
                            if let Some(a) = &mut audio {
                                a.event("ui/window_hide");
                            }
                        }
                    }
                    None => {}
                }
                continue;
            }
            if training_opened_this_frame
                && matches!(
                    event,
                    Some(Event::MouseButtonDown { .. } | Event::MouseButtonUp { .. })
                )
            {
                continue;
            }
            if pending_base.is_some() {
                if let Some(Event::Quit { .. }) = event {
                    break 'app;
                }
                if let Some(event) = event {
                    if deferred_input.can_zoom(&event)
                        && input.drag.is_none()
                        && !editor.owns_pointer()
                    {
                        if matches!(
                            ui.event(&event, &camera, &scene, &profile.state),
                            ui::EventResult::Pass
                        ) {
                            input.event(event, &mut camera, &world);
                        }
                        continue;
                    }
                    if !deferred_input.hold(event) {
                        ui.cancel_pointer();
                        input.drag = None;
                    }
                }
                continue;
            }
            if let Some(Event::KeyDown {
                keycode: Some(k @ (Keycode::F6 | Keycode::F7)),
                repeat: false,
                ..
            }) = event
            {
                if pending_turn.is_some() {
                    continue;
                }
                let key = if k == Keycode::F6 {
                    "playMusic"
                } else {
                    "playSound"
                };
                if profile.online() {
                    let operation = Op::ToggleAudio(key.into());
                    input.drag = None;
                    match browser::begin_online_turn(&operation) {
                        Ok(()) => pending_base = Some(BaseRequest::Action(operation)),
                        Err(error) => *active_notice(&mut ui, &mut tactical) = Some(error),
                    }
                    continue;
                }
                match profile.evaluate(
                    &scene,
                    Op::ToggleAudio(key.into()),
                    wall_ms(),
                    save::entropy,
                ) {
                    Ok((next, text)) => {
                        profile.commit(&scene, next)?;
                        message = text;
                    }
                    Err(error) => *active_notice(&mut ui, &mut tactical) = Some(error),
                }
                if let Some(a) = &mut audio {
                    a.sync(&profile.state);
                }
                continue;
            }
            if let Some(controller) = &mut tactical {
                if matches!(event, Some(Event::Quit { .. })) {
                    break 'app;
                }
                if let Some(Event::Window {
                    win_event: WindowEvent::SizeChanged(w, h),
                    ..
                }) = event
                    && w > 0
                    && h > 0
                {
                    camera.width = w as u32;
                    camera.height = h as u32;
                }
                let turn = if let Some(event) = event {
                    if let Some((command, _)) = &pending_turn {
                        if matches!(command, BattleCommand::Place(..)) {
                            if deferred_input.can_zoom(&event)
                                && controller.zoom_while_placing(&event, &scene)
                            {
                                continue;
                            }
                            if !deferred_input.hold(event) {
                                controller.cancel_pointer();
                            }
                        } else {
                            controller.pan_while_waiting(event, &scene, &profile.state);
                        }
                        continue;
                    }
                    if let Event::MouseButtonDown {
                        mouse_btn: MouseButton::Left,
                        x,
                        y,
                        ..
                    } = event
                        && controller
                            .source_view(&scene, &profile.state)
                            .and_then(|v| v.hit(x, y))
                            .is_some_and(|a| {
                                !matches!(
                                    a,
                                    warzone_app_client::interface::Action::FallingPickup(..)
                                        | warzone_app_client::interface::Action::Choose(_)
                                )
                            })
                        && let Some(a) = &mut audio
                    {
                        a.event("ui/button_click");
                    }
                    let previous_selection = controller.selected_type();
                    let mut command = controller.event(event, &scene, &profile.state)?;
                    if controller.take_deployment_reset() {
                        if profile.online()
                            && profile
                                .state
                                .mission
                                .as_ref()
                                .is_some_and(|s| !browser::deployment_draft_available(s))
                        {
                            pending_returns = deployment_returns(&profile.state);
                            command = pending_returns.pop().map(BattleCommand::Unplace);
                        } else {
                            let mut next = profile.state.clone();
                            match reset_deployment_draft(&scene, &mut next, &mut deployment_draft) {
                                Ok(()) => {
                                    if profile.online() {
                                        profile.state = next;
                                    } else {
                                        controller.save_camera(&mut next);
                                        profile.commit(&scene, next)?;
                                    }
                                    controller.reject_deployment_change(&scene, &profile.state)?;
                                }
                                Err(error) => controller.notice = Some(error),
                            }
                            continue;
                        }
                    }
                    if previous_selection != controller.selected_type()
                        && profile
                            .state
                            .mission
                            .as_ref()
                            .is_some_and(|m| m.battle.phase == "battle")
                        && let (Some(a), Some(id)) = (&mut audio, controller.selected_type())
                    {
                        a.unit_event(id, "click");
                    }
                    if let Some(command) = command {
                        let command_started = Instant::now();
                        let placement = profile.state.mission.as_ref().filter(|session| {
                            profile.online()
                                && session.battle.phase == "placement"
                                && browser::deployment_draft_available(session)
                        });
                        if placement.is_some()
                            && let Some(edit) = Deployment::from_command(&command)
                        {
                            if deployment_draft.len() >= MAX_DEPLOYMENT_EDITS {
                                controller.notice = Some("Начни бой или сбрось расстановку".into());
                                controller.reject_deployment_change(&scene, &profile.state)?;
                            } else {
                                match profile
                                    .state
                                    .edit_deployment(&scene, std::slice::from_ref(&edit))
                                {
                                    Ok(()) => {
                                        deployment_draft.push(edit);
                                        browser::save_deployment_draft(
                                            profile
                                                .state
                                                .mission
                                                .as_ref()
                                                .map(|session| session.id.as_str()),
                                            &deployment_draft,
                                        );
                                        pvp_frame = Some((command_started, 0., true));
                                        controller.refresh_deployment(
                                            &scene,
                                            &profile.state,
                                            &command,
                                        )?;
                                        if controller.animate_landing(&profile.state, &command)
                                            && let Some(a) = &mut audio
                                        {
                                            a.event("ui/unit_put");
                                        }
                                    }
                                    Err(error) => {
                                        controller
                                            .reject_deployment_change(&scene, &profile.state)?;
                                        controller.notice = Some(error);
                                    }
                                }
                            }
                            continue;
                        }
                        let operation = if let Some(session) = placement
                            && matches!(command, BattleCommand::Start)
                        {
                            if session.battle.mission == warzone_app_client::online::RAID {
                                Op::StartRaid(deployment_draft.clone())
                            } else {
                                Op::StartMission(deployment_draft.clone())
                            }
                        } else {
                            Op::Mission(command.clone())
                        };
                        if profile.online() {
                            match browser::begin_online_turn(&operation) {
                                Ok(()) => {
                                    pending_turn = Some((command, command_started));
                                    continue;
                                }
                                Err(error) => Some((command, Err(error), 0.)),
                            }
                        } else {
                            let outcome = profile.evaluate(&scene, operation, wall_ms(), || {
                                test_entropy.map(Ok).unwrap_or_else(save::entropy)
                            });
                            Some((
                                command,
                                outcome.map(|(state, text)| (Some(state), text, false)),
                                command_started.elapsed().as_secs_f64() * 1000.,
                            ))
                        }
                    } else {
                        None
                    }
                } else {
                    completed_turn.take()
                };
                if let Some((command, outcome, simulation_ms)) = turn {
                    match outcome {
                        Ok((next, text, incremental)) => {
                            // Desktop placements are committed separately. At Start
                            // this board already contains the final deployment.
                            #[cfg(not(target_os = "emscripten"))]
                            let before_order = demo
                                .as_ref()
                                .and_then(|log| log.snapshot(profile.state.mission.as_ref()?));
                            if matches!(
                                command,
                                BattleCommand::Start
                                    | BattleCommand::NextOpponent
                                    | BattleCommand::CancelPlacement
                            ) {
                                deployment_draft.clear();
                                browser::save_deployment_draft(None, &[]);
                            }
                            let commit_started = Instant::now();
                            if let Some(mut next) = next {
                                reconcile_deployment_draft(
                                    &scene,
                                    &profile.state,
                                    &mut next,
                                    &mut deployment_draft,
                                );
                                if let Some(raid) = replacement_raid.take() {
                                    warzone_app_client::online::install_raid(&mut scene, raid)?;
                                } else {
                                    controller.save_camera(&mut next);
                                }
                                if incremental {
                                    profile.commit_online_delta(&scene, next)?;
                                } else {
                                    profile.commit(&scene, next)?;
                                }
                                #[cfg(not(target_os = "emscripten"))]
                                if let (Some(log), Some(before)) = (&mut demo, before_order) {
                                    log.committed(before, &command, profile.state.mission.as_ref());
                                }
                                controller.finish_unit_action(&profile.state, &command);
                            }
                            if incremental {
                                pvp_frame = Some((commit_started, simulation_ms, false));
                            }
                            if matches!(command, BattleCommand::Unplace(_))
                                && let Some(uid) = pending_returns.pop()
                            {
                                let next = BattleCommand::Unplace(uid);
                                match browser::begin_online_turn(&Op::Mission(next.clone())) {
                                    Ok(()) => pending_turn = Some((next, Instant::now())),
                                    Err(error) => {
                                        pending_returns.clear();
                                        controller.notice = Some(error);
                                    }
                                }
                            }
                            if controller.animate_landing(&profile.state, &command)
                                && let Some(a) = &mut audio
                            {
                                a.event("ui/unit_put");
                            }
                            if matches!(command, BattleCommand::NextOpponent) {
                                tactical = Some(tactical::Ui::new(
                                    &scene,
                                    &profile.state,
                                    camera.width,
                                    camera.height,
                                )?);
                            }
                            if mission_script.is_some() && mission_action_trace.len() < 4096 {
                                mission_action_trace.push(serde_json::json!({"frame":count,"command":format!("{command:?}"),"simulation_ms":simulation_ms,"commit_ms":commit_started.elapsed().as_secs_f64()*1000.,"energy":profile.state.mission.as_ref().map(|m|m.battle.energy),"pvp_message":warzone_app_client::story::current(&scene,&profile.state).map(|p|p.0)}));
                            }
                            message = text;
                            action_results.push(true);
                            // Show the source loader before preparing the base
                            // objects/textures; cached returns need no fake delay.
                            if profile.state.mission.is_none()
                                && art.loading(
                                    &mut canvas,
                                    &scene,
                                    &camera,
                                    profile.state.language_id(),
                                )?
                            {
                                canvas.present();
                                loading_frames += 1;
                            }
                            if profile.state.mission.is_none()
                                || matches!(command, warzone_app_client::mission::Command::Suspend)
                            {
                                tactical = None;
                                if profile.state.mission.is_none() {
                                    ui.kind = None;
                                    ui.selection = None;
                                    input.selected = None;
                                }
                                input.drag = None;
                                view_revision = u64::MAX;
                            }
                        }
                        Err(text) => {
                            if matches!(
                                command,
                                BattleCommand::Reposition(..) | BattleCommand::Unplace(_)
                            ) {
                                pending_returns.clear();
                                controller.reject_deployment_change(&scene, &profile.state)?;
                            }
                            if text == "Недостаточно энергии"
                                && controller.show_energy_refill(&scene, &profile.state)
                            {
                                // Reject the whole attempted turn; show the source refill dialog.
                            } else if matches!(command, BattleCommand::PvpTimeout)
                                || warzone_app_client::interface_battle::available(&scene)
                                    && profile
                                        .state
                                        .mission
                                        .as_ref()
                                        .is_none_or(|s| s.battle.tutorial.is_none())
                            {
                                controller.notice = Some(text.clone());
                            }
                            message = text;
                            action_results.push(false);
                        }
                    }
                }
                continue;
            }
            // Opening/resuming starts on the base, so there is no tactical
            // controller to consume the completed transaction above. Publish
            // the saved result before creating a new battle UI. In particular,
            // don't suspend/re-enter WASM from inside the marker's click stack.
            if let Some((command, outcome, _)) = completed_turn.take() {
                debug_assert!(matches!(
                    command,
                    BattleCommand::Open(_) | BattleCommand::Resume(_)
                ));
                match outcome {
                    Ok((next, text, incremental)) => {
                        if let Some(next) = next {
                            if let Some(raid) = replacement_raid.take() {
                                warzone_app_client::online::install_raid(&mut scene, raid)?;
                            }
                            if incremental {
                                profile.commit_online_delta(&scene, next)?;
                            } else {
                                profile.commit(&scene, next)?;
                            }
                        }
                        match tactical::Ui::new(&scene, &profile.state, camera.width, camera.height)
                        {
                            Ok(controller) => {
                                tactical = Some(controller);
                                ui.kind = None;
                                ui.cancel_pointer();
                                editor.cancel();
                                input.drag = None;
                                message = text;
                            }
                            Err(error) => {
                                ui.notice = Some(format!("Не удалось открыть бой: {error}"))
                            }
                        }
                    }
                    Err(error) => {
                        ui.notice = Some(error.clone());
                        message = error;
                    }
                }
                continue;
            }
            // While an opening request/save is pending, keep rendering the
            // base but don't admit another action against the old profile.
            if pending_turn.is_some() {
                match event {
                    Some(Event::Quit { .. }) => break 'app,
                    Some(Event::Window {
                        win_event: WindowEvent::SizeChanged(w, h),
                        ..
                    }) if w > 0 && h > 0 => {
                        camera.width = w as u32;
                        camera.height = h as u32;
                    }
                    _ => {}
                }
                continue;
            }
            let Some(event) = event else { continue };
            let mut activate = false;
            ui.selection = input
                .selected
                .and_then(|i| world.entities.get(i))
                .map(|e| e.uid.clone());
            if let Some(error) = editor.cancel_if_unavailable(&scene, &profile.state) {
                input.drag = None;
                message = error;
            }
            ui.editing = editor.edit.is_some();
            ui.placement_only = editor.training.is_some() || editor.inventory_unit.is_some();
            ui.update_time_ms(
                &scene,
                &profile.state,
                profile.state.callback_game_ms(&scene, wall_ms())?,
            );
            for _ in 0..ui.take_quest_completion_sounds() {
                if let Some(a) = &mut audio {
                    a.event("ui/quest_dialog");
                }
            }
            if let Some(uid) = ui.update_guide_focus(&scene, &profile.state, &camera) {
                input.selected = world.entities.iter().position(|e| e.uid == uid);
            }
            ui.prepare_reward_camera(&scene, &camera);
            let previous_panel = ui.kind;
            // A gesture begun on the map owns its motion/release. Otherwise
            // crossing the HUD cancels the camera drag and can open a quest
            // on release, even though the press never belonged to that button.
            let map_gesture = !ui.owns_native_pointer()
                && !ui.guide_map_locked()
                && (input.drag.is_some() || editor.owns_pointer())
                && matches!(
                    event,
                    Event::MouseMotion { .. }
                        | Event::MouseButtonUp {
                            mouse_btn: MouseButton::Left,
                            ..
                        }
                );
            let mut ui_action = if map_gesture {
                ui.sweep_rewards(&event, &scene, &camera, None);
                ui::EventResult::Pass
            } else {
                ui.event(&event, &camera, &scene, &profile.state)
            };
            input.handoff_marker_drag(&mut ui_action);
            // A coalesced release may be the first event beyond the tap
            // threshold. Neither that nor a zoom while held is a click.
            if let Some((sx, sy, moved)) = &mut input.drag {
                match event {
                    Event::MouseWheel { .. } => *moved = true,
                    Event::MouseButtonUp {
                        x,
                        y,
                        mouse_btn: MouseButton::Left,
                        ..
                    } if !*moved && (x - *sx).abs() + (y - *sy).abs() > input_events::slop(5) => {
                        *moved = true;
                        camera.pan(f64::from(x - *sx), f64::from(y - *sy));
                        input.pans += 1;
                    }
                    _ => {}
                }
            }
            #[cfg(target_os = "emscripten")]
            warzone_app_client::browser::trace_pointer(
                &event,
                !matches!(ui_action, ui::EventResult::Pass),
                ui.kind.map_or(-1, |k| k as i32),
            );
            for _ in 0..ui.take_button_taps() {
                if let Some(a) = &mut audio {
                    a.event("ui/button_click");
                }
            }
            let mut map_input_applied = false;
            if matches!(ui_action, ui::EventResult::Pass)
                && editor.edit.is_none()
                && matches!(
                    event,
                    Event::MouseButtonUp {
                        mouse_btn: MouseButton::Left,
                        ..
                    }
                )
            {
                let previous_selected = input.selected;
                let picks = input.picks;
                if !input.event(event.clone(), &mut camera, &world) {
                    break 'app;
                }
                map_input_applied = true;
                if input.picks != picks {
                    if let Event::MouseButtonUp { x, y, .. } = event {
                        let point = [f64::from(x), f64::from(y)];
                        let legacy = input.selected;
                        input.selected = art
                            .base_pick(&world, &camera, point, ui.animation_seconds)
                            .or_else(|| {
                                legacy.filter(|&i| {
                                    let e = &world.entities[i];
                                    // Transparent spaces between the soldiers of a squad
                                    // still belong to its original elliptical hit area.
                                    matches!(e.kind.as_str(), "unit" | "units")
                                        || browser::touch_tap()
                                        || e.archived["fallen"] == true
                                        || e.tracks.is_empty()
                                })
                            });
                    }
                    if input.selected.is_none()
                        && let Event::MouseButtonUp { x, y, .. } = event
                        && let Some(id) =
                            profile
                                .state
                                .expansion_at(&scene, &camera, [x as f64, y as f64])
                    {
                        ui_action = ui.native_action(
                            warzone_app_client::interface::Action::LandOpen(id),
                            &scene,
                            &profile.state,
                        );
                    }
                    if let Some(e) = input.selected.and_then(|i| world.entities.get(i)) {
                        let uid = &e.uid;
                        if profile.state.gathering(uid) {
                            // SceneMain ignores touches on bBuildingBusy.
                            input.selected = previous_selected;
                            continue;
                        }
                        ui.selection = Some(uid.clone());
                        if let Some(a) = &mut audio {
                            a.unit_event(e.type_id, "click");
                        }
                        if let Some(target) = ui::recovery_target(&scene, &profile.state, uid) {
                            ui_action = ui::EventResult::ObjectSelect(target.to_owned());
                        } else if warzone_app_client::world_markers::is_ready(
                            &scene,
                            &profile.state,
                            uid,
                            now,
                        ) {
                            ui_action = ui::EventResult::ObjectPrimary(uid.clone());
                        } else if ui.open_selected_window(
                            &scene,
                            &profile.state,
                            uid,
                            previous_selected != input.selected,
                        ) {
                            ui_action = ui::EventResult::Consumed;
                        }
                    }
                }
            }
            if let ui::EventResult::ObjectSelect(uid) = &ui_action {
                if input.select_marker_object(&mut ui, &scene, &world, &profile.state, uid)
                    && let Some(a) = &mut audio
                    && let Some(e) = input.selected.and_then(|i| world.entities.get(i))
                {
                    a.unit_event(e.type_id, "click");
                }
                ui_action = ui::EventResult::Consumed;
            }
            if let ui::EventResult::ObjectPrimary(uid) = &ui_action
                && input.show_collection_capacity(&mut ui, &scene, &world, &profile.state, uid, now)
            {
                continue;
            }
            if let ui::EventResult::ObjectPrimary(uid) = ui_action {
                input.selected = world.entities.iter().position(|e| e.uid == uid);
                ui.selection = Some(uid.clone());
                // Execute the captured collect command directly. Queuing a
                // generic Enter lets a second click start a fresh contract.
                ui_action = if profile.state.repair_pending(&scene, &uid) {
                    ui::EventResult::ObjectRepair(uid)
                } else if profile.state.construction_pending(&scene, &uid) {
                    ui::EventResult::ObjectFinish(uid)
                } else if let Some(cmd @ warzone_app_client::production::Command::Collect { .. }) =
                    profile.state.upgrade_command(&uid, 0)
                {
                    ui::EventResult::UpgradeApply(cmd)
                } else if let Some(cmd @ warzone_app_client::production::Command::Collect { .. }) =
                    profile.state.research_command(&scene, &uid, 0)
                {
                    ui::EventResult::ObjectResearchCollect(cmd)
                } else if let Some(cmd @ warzone_app_client::production::Command::Collect { .. }) =
                    profile.state.workshop_command(&scene, &uid, 0)
                {
                    if let warzone_app_client::production::Command::Collect {
                        recipe,
                        started,
                        ..
                    } = &cmd
                    {
                        if scene.workshop.as_ref().unwrap().recipes[recipe].unit() {
                            ui::EventResult::ObjectTraining(
                                warzone_app_client::production::ProductionSource {
                                    uid: uid.clone(),
                                    started: *started,
                                },
                                *recipe,
                            )
                        } else {
                            ui::EventResult::ObjectWorkshopCollect(cmd)
                        }
                    } else {
                        unreachable!()
                    }
                } else if let Some(cmd @ warzone_app_client::production::Command::Collect { .. }) =
                    profile
                        .state
                        .command(scene.economy.as_ref().unwrap(), &uid, 0)
                {
                    ui::EventResult::ObjectCollect(cmd)
                } else {
                    ui::EventResult::Consumed
                };
            }
            match ui_action {
                ui::EventResult::QuestGuide(q, i) => {
                    match ui.begin_quest_guide_animated(&scene, &profile.state, &mut camera, q, i) {
                        Ok(()) => {
                            input.selected = None;
                            input.drag = None;
                        }
                        Err(text) => ui.notice = Some(text),
                    }
                    continue;
                }
                ui::EventResult::Pass => {}
                ui::EventResult::AcademyResearch(uid, unit) => {
                    input.selected = world.entities.iter().position(|e| e.uid == uid);
                    ui.academy_research(&scene, &profile.state, uid, unit);
                    input.drag = None;
                    continue;
                }
                ui::EventResult::ProductionTopup(command) => {
                    let operation = Op::StartWithShortfall(command);
                    if profile.online() {
                        pending_base = input.begin_base_request(
                            &mut ui,
                            &operation,
                            BaseRequest::ProductionTopup,
                        );
                        continue;
                    }
                    match profile.evaluate(&scene, operation, wall_ms(), || {
                        test_entropy.map(Ok).unwrap_or_else(save::entropy)
                    }) {
                        Ok((next, text)) => {
                            profile.commit(&scene, next)?;
                            message = text;
                            world.entities = profile.state.world_entities_at(&scene, Some(now))?;
                            input.selected = None;
                            ui.kind = None;
                        }
                        Err(text) => {
                            message = text.clone();
                            ui.notice = Some(text);
                        }
                    }
                    input.drag = None;
                    continue;
                }
                ui::EventResult::BuildingTopup => {
                    editor.pay_shortfall = true;
                    push.push_event(Event::KeyDown {
                        timestamp: 0,
                        window_id: canvas.window().id(),
                        keycode: Some(Keycode::Return),
                        scancode: None,
                        keymod: Mod::NOMOD,
                        repeat: false,
                    })?;
                    input.drag = None;
                    continue;
                }
                ui::EventResult::Key(k) => {
                    push.push_event(Event::KeyDown {
                        timestamp: 0,
                        window_id: canvas.window().id(),
                        keycode: Some(k),
                        scancode: None,
                        keymod: Mod::NOMOD,
                        repeat: false,
                    })?;
                    input.drag = None;
                    continue;
                }
                ui::EventResult::PlaceInventoryUnit(id) => {
                    if profile.state.has_league_unit(id) {
                        ui.kind = None;
                        editor.plan_inventory_unit(&scene, &camera, id);
                        training_opened_this_frame = true;
                        message = if profile.state.language_id() == 1 {
                            "Выбери место для отряда"
                        } else {
                            "Choose a spot for the squad"
                        }
                        .into();
                    }
                    input.drag = None;
                    continue;
                }
                ui::EventResult::ObjectTraining(source, recipe) => {
                    if ui.begin_training_instruction(&profile.state, &source, recipe) {
                        if profile.online() {
                            pending_base = input.begin_base_request(
                                &mut ui,
                                &Op::AcknowledgeTraining,
                                BaseRequest::Silent,
                            );
                            continue;
                        }
                        match profile.evaluate(
                            &scene,
                            Op::AcknowledgeTraining,
                            wall_ms(),
                            save::entropy,
                        ) {
                            Ok((next, _)) => profile.commit(&scene, next)?,
                            Err(error) => ui.notice = Some(error),
                        }
                        input.drag = None;
                        continue;
                    }
                    match editor.plan_training(
                        &scene,
                        &profile.state,
                        &camera,
                        source,
                        recipe,
                        wall(),
                    ) {
                        Ok(()) => {
                            ui.kind = None;
                            training_opened_this_frame = true;
                            message = "Выбери место для отряда · Enter: разместить · Esc: отменить"
                                .into();
                        }
                        Err(text) => {
                            ui.notice = Some(text.clone());
                            message = text;
                        }
                    }
                    input.drag = None;
                    continue;
                }
                ui::EventResult::Production(index) => {
                    recipe_index = index;
                    push.push_event(Event::KeyDown {
                        timestamp: 0,
                        window_id: canvas.window().id(),
                        keycode: Some(Keycode::Return),
                        scancode: None,
                        keymod: Mod::NOMOD,
                        repeat: false,
                    })?;
                    input.drag = None;
                    continue;
                }
                ui::EventResult::Notice(text) => {
                    ui.notice = Some(text.clone());
                    message = text;
                    input.drag = None;
                    continue;
                }
                ui::EventResult::OpenSupport | ui::EventResult::OpenFriendsBot => {
                    let url = if matches!(ui_action, ui::EventResult::OpenFriendsBot) {
                        "https://t.me/warzone_login_bot?start=friends"
                    } else {
                        "https://t.me/warzone_restoration"
                    };
                    if sdl2::url::open_url(url).is_err() {
                        ui.notice = Some(format!("Чат игры в Telegram: {url}"));
                    }
                    input.drag = None;
                    continue;
                }
                ui::EventResult::FindOpponent
                | ui::EventResult::Revenge(_)
                | ui::EventResult::LeagueAwardSeen(_)
                | ui::EventResult::Replay(_)
                | ui::EventResult::VisitBase(_)
                | ui::EventResult::PvpStatus
                | ui::EventResult::LeagueStandings
                | ui::EventResult::FriendsList
                | ui::EventResult::DefenceHistory => {
                    let operation = match ui_action {
                        ui::EventResult::Revenge(id) => Op::Revenge(id),
                        ui::EventResult::FindOpponent => Op::FindOpponent,
                        ui::EventResult::LeagueAwardSeen(id) => Op::AcknowledgeAward(id),
                        ui::EventResult::Replay(id) => Op::Replay(id),
                        ui::EventResult::VisitBase(code) => Op::VisitBase(code),
                        ui::EventResult::DefenceHistory => Op::DefenceHistory,
                        ui::EventResult::FriendsList => Op::FriendsList,
                        ui::EventResult::LeagueStandings => Op::LeagueStandings,
                        _ => Op::PvpStatus,
                    };
                    pending_base = input.begin_base_request(
                        &mut ui,
                        &operation,
                        BaseRequest::Remote(operation.clone()),
                    );
                    continue;
                }
                ui::EventResult::Consumed => {
                    if let Some(a) = &mut audio
                        && previous_panel != ui.kind
                    {
                        a.event(if ui.kind.is_some() {
                            "ui/window_show"
                        } else {
                            "ui/window_hide"
                        });
                    }
                    if ui.kind.is_some() {
                        editor.cancel();
                    }
                    input.drag = None;
                    continue;
                }
                ui::EventResult::SaleCancelled => {
                    input.selected = None;
                    input.drag = None;
                    editor.cancel();
                    if let Some(a) = &mut audio {
                        a.event("ui/window_hide");
                    }
                    continue;
                }
                ui::EventResult::OpenMission(name) => {
                    let same_mission = profile
                        .state
                        .mission
                        .as_ref()
                        .is_some_and(|m| m.battle.mission == name);
                    #[cfg(target_os = "emscripten")]
                    if !same_mission || profile.state.mission_paused() {
                        let command = if same_mission {
                            BattleCommand::Resume(name)
                        } else {
                            BattleCommand::Open(name)
                        };
                        let started = Instant::now();
                        let operation = Op::Mission(command.clone());
                        let queued = browser::begin_online_turn(&operation).map(|()| {
                            pending_turn = Some((command, started));
                        });
                        if let Err(error) = queued {
                            ui.notice = Some(error.clone());
                            message = error;
                        }
                        ui.cancel_pointer();
                        input.drag = None;
                        continue;
                    }
                    let opening = if same_mission && !profile.state.mission_paused() {
                        Ok((None, "Бой восстановлен".to_string()))
                    } else {
                        let command = if same_mission {
                            BattleCommand::Resume(name)
                        } else {
                            BattleCommand::Open(name)
                        };
                        profile
                            .evaluate(&scene, Op::Mission(command), wall_ms(), || {
                                test_entropy.map(Ok).unwrap_or_else(save::entropy)
                            })
                            .map(|(next, text)| (Some(next), text))
                    };
                    match opening {
                        Ok((next, text)) => {
                            let controller = tactical::Ui::new(
                                &scene,
                                next.as_ref().unwrap_or(&profile.state),
                                camera.width,
                                camera.height,
                            );
                            // Online commands have already been committed on the server.
                            if let Some(next) =
                                next.filter(|_| controller.is_ok() || profile.online())
                            {
                                profile.commit(&scene, next)?;
                            }
                            match controller {
                                Ok(controller) => {
                                    tactical = Some(controller);
                                    ui.kind = None;
                                    editor.cancel();
                                    input.drag = None;
                                    message = text;
                                }
                                Err(error) => {
                                    ui.notice = Some(format!("Не удалось открыть бой: {error}"))
                                }
                            }
                        }
                        Err(text) => {
                            ui.notice = Some(text.clone());
                            message = text;
                        }
                    }
                    continue;
                }
                ui::EventResult::QuestStoryOpen(_) | ui::EventResult::QuestStoryNext => {
                    let (operation, id) = match ui_action {
                        ui::EventResult::QuestStoryOpen(id) => (Op::BeginQuestStory(id), id),
                        _ => {
                            let Some(story) = profile.state.quest_story()? else {
                                continue;
                            };
                            (Op::AdvanceQuestStory, story.quest)
                        }
                    };
                    if profile.online() {
                        pending_base = input.begin_base_request(
                            &mut ui,
                            &operation,
                            BaseRequest::QuestStory(id),
                        );
                        continue;
                    }
                    let result = profile.evaluate(&scene, operation, wall_ms(), save::entropy);
                    match result {
                        Ok((next, text)) => {
                            profile.commit(&scene, next)?;
                            ui.quest_story_committed(&scene, &profile.state, id);
                            message = text;
                        }
                        Err(text) => message = text,
                    }
                    input.drag = None;
                    continue;
                }
                ui::EventResult::PlanBuilding(id) => {
                    match editor.plan_building(&scene, &profile.state, &camera, id) {
                        Ok(()) => {
                            if id == 1027
                                && let Some(e) = &editor.edit
                            {
                                let p = scene.projection.project(e.x as f64, e.y as f64);
                                camera.x = p[0];
                                camera.y = p[1] - camera.height as f64 * 0.1 / camera.zoom;
                            }
                            ui.kind = None;
                            message =
                                "Выбери свободное место · Enter: купить · Esc: отменить".into();
                        }
                        Err(text) => ui.notice = Some(text),
                    }
                    input.drag = None;
                    continue;
                }
                ui::EventResult::SetLanguage(id) => {
                    if profile.online() {
                        pending_base = input.begin_base_request(
                            &mut ui,
                            &Op::Language(id),
                            BaseRequest::Language(id),
                        );
                        continue;
                    }
                    match profile.evaluate(&scene, Op::Language(id), wall_ms(), save::entropy) {
                        Ok((next, text)) => {
                            profile.commit(&scene, next)?;
                            scene.select_language(id)?;
                            world = scene.clone();
                            world.entities = profile.state.world_entities_at(&scene, Some(now))?;
                            ui.kind = None;
                            input.selected = None;
                            input.drag = None;
                            view_revision = u64::MAX;
                            message = text;
                        }
                        Err(text) => ui.notice = Some(text),
                    }
                    continue;
                }
                action => {
                    use warzone_app_client::production_gather::Family;
                    let operation = match action {
                        ui::EventResult::BonusPickup(id) => Op::PickupBonus(id),
                        ui::EventResult::ClearObstacle(uid) => Op::ClearObstacle(uid),
                        ui::EventResult::BuyLand(id, payment) => Op::BuyLand(id, payment),
                        ui::EventResult::UpgradeApply(command) => Op::Upgrade(command),
                        ui::EventResult::BuyUpgrade(uid, id) => Op::BuyUpgrade(uid, id),
                        ui::EventResult::ObjectRepair(uid) => Op::Repair(uid),
                        ui::EventResult::ObjectResearchCollect(cmd) => {
                            Op::Gather(cmd, Family::Research)
                        }
                        ui::EventResult::ObjectWorkshopCollect(cmd) => {
                            Op::Gather(cmd, Family::Material)
                        }
                        ui::EventResult::ObjectCollect(cmd) => Op::Gather(cmd, Family::Resource),
                        ui::EventResult::CollectWithLoss(q) => Op::CollectWithLoss(q),
                        ui::EventResult::ObjectFinish(uid) => Op::FinishConstruction(uid),
                        ui::EventResult::ResourceSpeedup(uid) => Op::Speedup(uid),
                        ui::EventResult::ProcessCancel(command) => Op::CancelProcess(command),
                        ui::EventResult::RecipeUnlock(uid, id) => Op::UnlockRecipe(uid, id),
                        ui::EventResult::UnlockShop(id) => Op::UnlockShop(id),
                        ui::EventResult::BankClaim(id) => Op::Bank(id),
                        ui::EventResult::BuyMaterial(id) => Op::BuyMaterial(id),
                        ui::EventResult::BuyResearch(uid, id) => Op::BuyResearch(uid, id),
                        ui::EventResult::ResearchUnlock(uid, id) => Op::UnlockResearch(uid, id),
                        ui::EventResult::Claim(id) => Op::ClaimQuest(id),
                        ui::EventResult::ReadDaily(day) => Op::ReadDaily(day),
                        ui::EventResult::ClaimDaily(day) => Op::ClaimDaily(day),
                        ui::EventResult::ClaimAchievement(id, tier) => {
                            Op::ClaimAchievement(id, tier)
                        }
                        ui::EventResult::Truce(item, use_item) => Op::Truce { item, use_item },
                        ui::EventResult::UseEnergyCan(id) => Op::UseEnergyCan(id),
                        ui::EventResult::Buy(id) => Op::BuySpecial(id),
                        ui::EventResult::RecoverUnit(uid, Some(price)) => {
                            Op::RecoverUnitWithShortfall(uid, price)
                        }
                        ui::EventResult::RecoverFromTraining(uid) => Op::RecoverFromTraining(uid),
                        ui::EventResult::RecoverUnit(uid, None) => Op::RecoverUnit(uid),
                        ui::EventResult::DiscardWound(uid) => Op::DiscardWound(uid),
                        ui::EventResult::Sell(uid) => Op::Demolish(uid),
                        ui::EventResult::ToggleAudio(key) => Op::ToggleAudio(key),
                        _ => unreachable!(),
                    };
                    if profile.online()
                        && let Op::Gather(_, family) = &operation
                    {
                        pending_base = input.begin_base_request(
                            &mut ui,
                            &operation,
                            BaseRequest::Collect {
                                close_panel: *family != Family::Resource,
                            },
                        );
                        continue;
                    }
                    if profile.online() {
                        pending_base = input.begin_base_request(
                            &mut ui,
                            &operation,
                            BaseRequest::Action(operation.clone()),
                        );
                        continue;
                    }
                    let result = profile.evaluate(&scene, operation.clone(), wall_ms(), || {
                        test_entropy.map(Ok).unwrap_or_else(save::entropy)
                    });
                    match result {
                        Ok((next, text)) => {
                            profile.commit(&scene, next)?;
                            message = text;
                            if let Some(id) = finish_base_action(
                                &operation,
                                &scene,
                                &profile.state,
                                &mut ui,
                                &mut input,
                            ) {
                                plan_unlocked_building(
                                    &scene,
                                    &profile.state,
                                    &mut ui,
                                    &mut editor,
                                    &mut camera,
                                    &mut message,
                                    id,
                                );
                            }
                            let selected = input
                                .selected
                                .and_then(|i| world.entities.get(i))
                                .map(|e| e.uid.clone());
                            world.entities = profile.state.world_entities_at(&scene, Some(now))?;
                            input.selected = selected
                                .and_then(|uid| world.entities.iter().position(|e| e.uid == uid));
                        }
                        Err(text) => {
                            ui.notice = Some(text.clone());
                            message = text;
                        }
                    }
                    input.drag = None;
                    continue;
                }
            }
            match editor.event(
                &event,
                &camera,
                &scene,
                &world,
                &profile.state,
                input.selected,
                &mut message,
            ) {
                editor::ResultEvent::Pass => {}
                editor::ResultEvent::Consumed => {
                    input.drag = None;
                    continue;
                }
                editor::ResultEvent::Commit(edit) => {
                    let mut candidate = profile.state.clone();
                    candidate.camera = camera.saved_pose();
                    let operation = if let Some(id) = editor.inventory_unit {
                        Op::PlaceInventoryUnit(id, edit.clone())
                    } else if let Some((source, id)) = &editor.training {
                        Op::PlaceTrained(source.clone(), *id, edit.clone())
                    } else if let Some(id) = editor.purchase {
                        let building = scene
                            .construction
                            .as_ref()
                            .is_some_and(|c| c.buildings.contains_key(&id));
                        let quote = if building {
                            candidate.building_shortfall(&scene, id)
                        } else {
                            candidate.shop_entity_shortfall(&scene, id)
                        };
                        if !editor.pay_shortfall
                            && quote.as_ref().is_ok_and(|q| !q.resources.is_empty())
                            && candidate
                                .placement_type(&scene, id, "", edit.x, edit.y, edit.direction)
                                .is_ok()
                        {
                            ui.building_shortfall(id);
                            input.drag = None;
                            continue;
                        }
                        editor.pay_shortfall = false;
                        if building {
                            Op::BuyBuilding(id, edit.clone())
                        } else {
                            Op::BuyDecoration(id, edit.clone())
                        }
                    } else {
                        Op::Layout(edit.clone())
                    };
                    if profile.online() {
                        pending_base = input.begin_base_request(
                            &mut ui,
                            &operation,
                            BaseRequest::Layout(edit),
                        );
                        continue;
                    }
                    let result = profile
                        .evaluate_from(&scene, &candidate, operation, wall_ms(), || {
                            test_entropy.map(Ok).unwrap_or_else(save::entropy)
                        })
                        .and_then(|value| value.ok_or_else(|| "Размещение недоступно".into()));
                    match result {
                        Ok((next, text)) => {
                            profile.commit(&scene, next)?;
                            world.entities = profile.state.world_entities(&scene)?;
                            input.selected =
                                profile.state.selected.as_ref().and_then(|uid| {
                                    world.entities.iter().position(|e| &e.uid == uid)
                                });
                            message = text;
                            if editor.continue_purchase(&scene, &profile.state, &camera, &edit) {
                                input.selected = None;
                            }
                            layout_results.push(true);
                        }
                        Err(text) => {
                            message = text;
                            layout_results.push(false);
                        }
                    }
                    input.drag = None;
                    continue;
                }
            }
            match &event {
                Event::KeyDown {
                    keycode: Some(k @ (Keycode::U | Keycode::L | Keycode::N)),
                    repeat: false,
                    ..
                } => {
                    let id = if *k == Keycode::U {
                        1005
                    } else if *k == Keycode::N {
                        1020
                    } else {
                        1038
                    };
                    input.selected = world.entities.iter().position(|e| {
                        warzone_app_client::construction::source_building(e.type_id) == id
                            && e.archived["state"] == 3
                    });
                    if let Some(i) = input.selected {
                        let e = &world.entities[i];
                        let p = scene.projection.project(e.x, e.y);
                        camera.x = p[0];
                        camera.y = p[1];
                    } else {
                        message = "Сначала построй нужное здание через C".into();
                    }
                    recipe_index = 0;
                }
                Event::KeyDown {
                    keycode: Some(Keycode::Delete),
                    repeat: false,
                    ..
                } => {
                    if let Some(e) = input.selected.and_then(|i| world.entities.get(i)) {
                        if profile.state.can_clear_obstacle(&scene, &e.uid).is_ok() {
                            if profile.online() {
                                pending_base = input.begin_base_request(
                                    &mut ui,
                                    &Op::ClearObstacle(e.uid.clone()),
                                    BaseRequest::ClearSelected,
                                );
                                continue;
                            }
                            match profile.evaluate(
                                &scene,
                                Op::ClearObstacle(e.uid.clone()),
                                wall_ms(),
                                save::entropy,
                            ) {
                                Ok((next, text)) => {
                                    profile.commit(&scene, next)?;
                                    message = text;
                                    input.selected = None;
                                    editor.cancel();
                                }
                                Err(text) => message = text,
                            }
                            input.drag = None;
                            continue;
                        }
                        if profile
                            .state
                            .entities
                            .get(&e.uid)
                            .is_some_and(|v| warzone_app_client::unit_recovery::visible(v, now))
                        {
                            ui.begin_wound_discard(e.uid.clone());
                            editor.cancel();
                        } else {
                            match profile.state.sale_quote(&scene, &e.uid) {
                                Ok(_) => {
                                    ui.begin_sale(e.uid.clone());
                                    editor.cancel();
                                }
                                Err(text) => message = text,
                            }
                        }
                    }
                    input.drag = None;
                    continue;
                }
                Event::KeyDown {
                    keycode: Some(Keycode::H),
                    repeat: false,
                    ..
                } => {
                    input.selected = world.entities.iter().position(|e| e.type_id == 1027);
                    if let Some(i) = input.selected {
                        let e = &world.entities[i];
                        let p = scene.projection.project(e.x, e.y);
                        camera.x = p[0];
                        camera.y = p[1];
                    }
                    recipe_index = 0;
                }
                Event::KeyDown {
                    keycode: Some(Keycode::Tab),
                    repeat: false,
                    ..
                } => {
                    recipe_index = recipe_index.wrapping_add(1);
                }
                Event::KeyDown {
                    keycode: Some(Keycode::Return),
                    repeat: false,
                    ..
                } => {
                    activate = true;
                }
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } if scene.interface.is_none() && *y >= camera.height as i32 - 138 => {
                    input.panel_press = panel_button(*x, *y, &camera);
                    input.drag = None;
                    continue;
                }
                Event::MouseButtonUp {
                    mouse_btn: MouseButton::Left,
                    x,
                    y,
                    ..
                } if scene.interface.is_none() && *y >= camera.height as i32 - 138 => {
                    let pressed = input.panel_press.take();
                    input.drag = None;
                    if pressed.is_some() && pressed == panel_button(*x, *y, &camera) {
                        if pressed == Some(0) {
                            activate = true;
                        }
                        if pressed == Some(1) {
                            recipe_index = recipe_index.wrapping_add(1);
                        }
                    }
                    if !activate {
                        continue;
                    }
                }
                _ => {}
            }
            if activate {
                if let Some(i) = input.selected {
                    let uid = &world.entities[i].uid;
                    if input.show_collection_capacity(
                        &mut ui,
                        &scene,
                        &world,
                        &profile.state,
                        uid,
                        now,
                    ) {
                        continue;
                    }
                    let state = &profile.state;
                    let candidate = || {
                        let mut candidate = state.clone();
                        candidate.camera = camera.saved_pose();
                        candidate.selected = Some(uid.clone());
                        candidate
                    };
                    let command = scene
                        .economy
                        .as_ref()
                        .and_then(|c| state.command(c, uid, recipe_index));
                    // ProductionDialog asks for the missing inputs before it
                    // starts. Do not let a negative balance reach adjust().
                    if scene.interface.is_some() {
                        let start = state
                            .research_command(&scene, uid, recipe_index)
                            .or_else(|| state.workshop_command(&scene, uid, recipe_index))
                            .or_else(|| command.clone());
                        if let Some(cmd @ warzone_app_client::production::Command::Start { .. }) =
                            start
                            && state
                                .production_shortfall(&scene, &cmd)
                                .is_ok_and(|q| !q.resources.is_empty())
                        {
                            ui.kind = Some(
                                if state.research_command(&scene, uid, recipe_index).is_some() {
                                    ui::Kind::Research
                                } else if state
                                    .workshop_command(&scene, uid, recipe_index)
                                    .is_some()
                                {
                                    ui::Kind::Production
                                } else {
                                    ui::Kind::ResourceProduction
                                },
                            );
                            ui.production_shortfall = Some(cmd);
                            input.drag = None;
                            continue;
                        }
                    }
                    use warzone_app_client::production::Command;
                    use warzone_app_client::production_gather::Family;
                    let operation = if state.repair_pending(&scene, uid) {
                        Some(Op::Repair(uid.clone()))
                    } else if state.construction_pending(&scene, uid) {
                        Some(Op::FinishConstruction(uid.clone()))
                    } else if let Some(research) = state.research_command(&scene, uid, recipe_index)
                    {
                        Some(
                            if scene.interface.is_some()
                                && matches!(research, Command::Collect { .. })
                            {
                                Op::Gather(research, Family::Research)
                            } else {
                                Op::Research(research)
                            },
                        )
                    } else if let Some(work) = state.workshop_command(&scene, uid, recipe_index) {
                        if let Command::Collect {
                            recipe, started, ..
                        } = &work
                            && scene.workshop.as_ref().unwrap().recipes[recipe].unit()
                        {
                            let source = warzone_app_client::production::ProductionSource {
                                uid: uid.clone(),
                                started: *started,
                            };
                            let candidate = candidate();
                            if ui.begin_training_instruction(&candidate, &source, *recipe) {
                                if profile.online() {
                                    pending_base = input.begin_base_request(
                                        &mut ui,
                                        &Op::AcknowledgeTraining,
                                        BaseRequest::Silent,
                                    );
                                    continue;
                                }
                                let (next, _) = profile
                                    .evaluate_from(
                                        &scene,
                                        &candidate,
                                        Op::AcknowledgeTraining,
                                        wall_ms(),
                                        save::entropy,
                                    )?
                                    .ok_or("Отряд недоступен")?;
                                profile.commit(&scene, next)?;
                                input.drag = None;
                                continue;
                            }
                            match editor.plan_training(
                                &scene,
                                &candidate,
                                &camera,
                                source,
                                *recipe,
                                wall(),
                            ) {
                                Ok(()) => message =
                                    "Выбери место для отряда · Enter: разместить · Esc: отменить"
                                        .into(),
                                Err(text) => {
                                    message = text;
                                    action_results.push(false);
                                }
                            }
                            continue;
                        }
                        Some(
                            if scene.interface.is_some() && matches!(work, Command::Collect { .. })
                            {
                                Op::Gather(work, Family::Material)
                            } else {
                                Op::Workshop(work)
                            },
                        )
                    } else {
                        command.map(|command| match &command {
                            Command::Start { uid, recipe }
                                if state.needs_recipe_unlock(&scene, *recipe) =>
                            {
                                Op::UnlockRecipe(uid.clone(), *recipe)
                            }
                            Command::Collect { .. } if scene.interface.is_some() => {
                                Op::Gather(command, Family::Resource)
                            }
                            _ => Op::Production(command),
                        })
                    };
                    if let Some(operation) = operation {
                        if profile.online() {
                            let request = match &operation {
                                Op::Gather(_, _) => BaseRequest::Collect { close_panel: false },
                                Op::Production(Command::Start { .. })
                                | Op::Workshop(Command::Start { .. })
                                | Op::Research(Command::Start { .. }) => {
                                    BaseRequest::StartProduction {
                                        uid: uid.clone(),
                                        deselect: !matches!(&operation, Op::Research(_)),
                                    }
                                }
                                _ => BaseRequest::Keyboard { uid: uid.clone() },
                            };
                            pending_base = input.begin_base_request(&mut ui, &operation, request);
                            continue;
                        }
                        let result = profile
                            .evaluate_from(&scene, &candidate(), operation, wall_ms(), || {
                                test_entropy.map(Ok).unwrap_or_else(save::entropy)
                            })
                            .and_then(|value| {
                                value.ok_or_else(|| "Производство пока недоступно".into())
                            });
                        match result {
                            Ok((next, text)) => {
                                let gathering = next.gathering(uid);
                                profile.commit(&scene, next)?;
                                if gathering
                                    || profile.state.actions.last().is_some_and(|a| {
                                        matches!(a.kind.as_str(), "start" | "workshop_start")
                                    })
                                {
                                    input.selected = None;
                                    ui.selection = None;
                                }
                                message = text;
                                action_results.push(true);
                            }
                            Err(text) => {
                                ui.notice = Some(text.clone());
                                message = text;
                                action_results.push(false);
                            }
                        }
                    }
                }
                continue;
            }
            if !map_input_applied && !input.event(event, &mut camera, &world) {
                break 'app;
            }
        }
        // Read actual output dimensions as well as resize events: high DPI and
        // synthetic event tests must never leave the camera with a stale viewport.
        let (w, h) = canvas.output_size()?;
        camera.width = w;
        camera.height = h;
        #[cfg(target_os = "emscripten")]
        {
            let visible =
                ui.kind == Some(ui::Kind::Friends) && base_visit.is_none() && tactical.is_none();
            // The movable gear can otherwise cover the close button on a narrow screen.
            let hidden = visible
                || ((ui.notice.is_some() || ui.gift_visible())
                    && base_visit.is_none()
                    && tactical.is_none());
            let raid = raid_replay.is_some()
                || tactical.is_some()
                    && profile
                        .state
                        .mission
                        .as_ref()
                        .is_some_and(|s| s.battle.pvp.is_some());
            let inset = if raid {
                (warzone_app_client::interface_pvp::LOOT_INSET
                    * warzone_app_client::hud::scale(&camera))
                .ceil() as u32
            } else {
                0
            };
            let layout = (hidden, inset, w);
            if layout != map_toolbar {
                map_toolbar = layout;
                warzone_app_client::browser::set_map_toolbar(
                    hidden,
                    inset as f64 / w.max(1) as f64,
                );
            }
        }
        let (detail, action) = input
            .selected
            .filter(|_| scene.interface.is_none() && tactical.is_none())
            .map(|i| {
                profile
                    .state
                    .research_panel(&scene, &world.entities[i].uid, recipe_index, wall())
                    .or_else(|| {
                        profile.state.workshop_panel(
                            &scene,
                            &world.entities[i].uid,
                            recipe_index,
                            wall(),
                        )
                    })
                    .unwrap_or_else(|| {
                        profile
                            .state
                            .panel(&scene, &world.entities[i].uid, recipe_index, wall())
                    })
            })
            .unwrap_or_default();
        // Refresh after transactions too: new objects are visible/pickable in
        // the same frame as their atomic purchase/finish, with selection by UID.
        if tactical.is_none() && profile.state.revision != view_revision {
            let selected = input
                .selected
                .and_then(|i| world.entities.get(i))
                .map(|e| e.uid.clone());
            world.entities = profile.state.world_entities_at(&scene, Some(now))?;
            input.selected =
                selected.and_then(|uid| world.entities.iter().position(|e| e.uid == uid));
            view_revision = profile.state.revision;
        }
        let (detail, action) = if input
            .selected
            .map(|i| &world.entities[i].uid)
            .is_some_and(|uid| profile.state.repair_pending(&scene, uid))
        {
            (
                "Здание повреждено · производство недоступно".into(),
                "Ремонт".into(),
            )
        } else if let Some(uid) = input
            .selected
            .map(|i| &world.entities[i].uid)
            .filter(|uid| profile.state.construction_pending(&scene, uid))
        {
            let v = &profile.state.entities[uid];
            let left = (v["buildStartTime"].as_i64().unwrap()
                + v["buildTotalTime"].as_i64().unwrap()
                - now)
                .max(0);
            (
                if left == 0 {
                    "Постройка готова: заверши строительство".into()
                } else {
                    format!(
                        "Строительство · осталось {}",
                        warzone_app_client::world_markers::timer(&scene, left)
                    )
                },
                if left == 0 {
                    "Завершить".into()
                } else {
                    String::new()
                },
            )
        } else {
            (detail, action)
        };
        let preview = editor.preview(&scene, &world, &profile.state);
        if world_check.is_some()
            && [15, 25, 40].contains(&count)
            && let Some((e, valid, _)) = &preview
        {
            layout_previews.push(serde_json::json!({"frame":count,"uid":e.uid,"x":e.x,"y":e.y,"direction":e.direction,"valid":valid}));
        }
        let (detail, action) = if let Some((_, _, hint)) = &preview {
            (hint.clone(), "Сохранить".into())
        } else {
            (detail, action)
        };
        let prepare_started = Instant::now();
        let prepare_ms;
        let draw_ms;
        #[cfg(target_os = "emscripten")]
        let mut nickname_target = None;
        if let Some(viewer) = &mut raid_replay {
            match viewer.tick() {
                Ok(sounds) => {
                    if let Some(a) = &mut audio {
                        for cue in sounds {
                            a.unit_event(cue.type_id, cue.event);
                        }
                    }
                }
                Err(reason) => {
                    raid_replay = None;
                    ui.notice = Some(reason);
                }
            }
        }
        if let Some(viewer) = &raid_replay {
            prepare_ms = prepare_started.elapsed().as_secs_f64() * 1000.;
            let draw_started = Instant::now();
            draws = viewer.draw(&mut art, &mut canvas)?;
            draw_ms = draw_started.elapsed().as_secs_f64() * 1000.;
        } else if let Some(controller) = &mut tactical {
            controller.sync(&scene, &profile.state)?;
            if let Some(a) = &mut audio {
                a.sync_presentation(&profile.state, controller.result_presentation_ready());
            }
            for cue in controller.take_sounds() {
                if let Some(a) = &mut audio {
                    a.unit_event(cue.type_id, cue.event);
                }
            }
            for cue in controller.take_reward_sounds() {
                if let Some(a) = &mut audio {
                    a.event(cue);
                }
            }
            prepare_ms = prepare_started.elapsed().as_secs_f64() * 1000.;
            let draw_started = Instant::now();
            draws = controller.draw(
                &mut art,
                &mut canvas,
                &scene,
                &profile.state,
                wall(),
                started.elapsed().as_secs_f64(),
                &message,
            )?;
            draw_ms = draw_started.elapsed().as_secs_f64() * 1000.;
        } else if let Some(visit) = &base_visit {
            prepare_ms = prepare_started.elapsed().as_secs_f64() * 1000.;
            let draw_started = Instant::now();
            draws = visit.draw(
                &mut art,
                &mut canvas,
                &scene,
                started.elapsed().as_secs_f64(),
            )?;
            draw_ms = draw_started.elapsed().as_secs_f64() * 1000.;
        } else {
            if let Some(a) = &mut audio {
                a.sync(&profile.state);
            }
            ui.selection = input
                .selected
                .and_then(|i| world.entities.get(i))
                .map(|e| e.uid.clone());
            ui.editing = editor.edit.is_some();
            ui.placement_only = editor.training.is_some() || editor.inventory_unit.is_some();
            ui.update_time_ms(
                &scene,
                &profile.state,
                profile.state.callback_game_ms(&scene, wall_ms())?,
            );
            if let Some(uid) = ui.update_guide_focus(&scene, &profile.state, &camera) {
                input.selected = world.entities.iter().position(|e| e.uid == uid);
            }
            ui.prepare_reward_camera(&scene, &camera);
            let mut markers = ui.world_markers(&scene, &profile.state, &camera);
            if let Some((entity, false, _)) = &preview {
                markers.blocked_placement = profile.state.placement_conflicts(&scene, entity);
            }
            if let Some(edit) = &editor.edit {
                warzone_app_client::world_markers::follow_layout(
                    &mut markers,
                    &scene,
                    &profile.state,
                    &camera,
                    edit,
                );
            }
            let original =
                ui.original_view_with_markers(&scene, &profile.state, &camera, Some(&markers));
            // Only the home view owns the DOM nickname controls. A guest,
            // replay, battle or modal must not leave a clickable area above it.
            #[cfg(target_os = "emscripten")]
            if profile.online() && ui.notice.is_none() {
                if ui.kind.is_none()
                    && !ui.editing
                    && !ui.quest_focus_active()
                    && original.as_ref().is_some_and(|v| !v.modal)
                    && scene.hud.is_some()
                    && let Some(panel) = warzone_app_client::hud::panel(&camera)
                {
                    nickname_target = Some(panel.nickname_rect());
                }
            }
            if ui.take_award_sound()
                && let Some(a) = &mut audio
            {
                a.event("ui/quest_dialog");
            }
            // Cosmetic flight admission is independent of save commits and
            // cannot award anything. Drain even if no audio device is present.
            for cue in ui.take_reward_sounds() {
                if let Some(a) = &mut audio {
                    a.event(cue);
                }
            }
            prepare_ms = prepare_started.elapsed().as_secs_f64() * 1000.;
            let draw_started = Instant::now();
            draws = art.draw(
                &mut canvas,
                &world,
                &camera,
                started.elapsed().as_secs_f64(),
                input.selected,
                render::Hud {
                    health_numbers: None,
                    inspected: ui.selection.as_deref(),
                    original: original.as_ref(),
                    world_markers: Some(&markers),
                    motion: None,
                    landing_effects: None,
                    dragged_uid: None,
                    tactical: false,
                    pvp: false,
                    navigation: None,
                    zones: None,
                    values: Some(ui.reward_hud_values(&scene, &profile.state, wall())),
                    preview: preview.as_ref().map(|(e, valid, _)| (e, *valid)),
                    editing: editor.edit.is_some(),
                    energy: format!(
                        "{}/{}",
                        profile.state.energy(
                            &scene,
                            profile
                                .state
                                .clock(scene.economy.as_ref().unwrap(), wall())?
                        ),
                        profile.state.max_energy(&scene)
                    ),
                    quests: ui.view(
                        &scene,
                        &profile.state,
                        profile
                            .state
                            .clock(scene.economy.as_ref().unwrap(), wall())?,
                    ),
                    resources: &profile.state.resources,
                    detail: &detail,
                    action: &action,
                    message: if preview.is_some() {
                        "ЛКМ или Enter: сохранить · R: поворот · Esc: отмена"
                    } else {
                        &message
                    },
                },
            )?;
            draw_ms = draw_started.elapsed().as_secs_f64() * 1000.;
        }
        #[cfg(target_os = "emscripten")]
        if nickname_rect != Some((nickname_target, w, h)) {
            nickname_rect = Some((nickname_target, w, h));
            browser::set_nickname_rect(nickname_target, (w, h));
        }
        let screenshot_started = Instant::now();
        if let Some(path) = &screen
            && (count == 0
                || (check && [16, 36, 70].contains(&count))
                || (world_check.is_some() && [15, 25, 40].contains(&count))
                || (construction_check.is_some() && [12, 28, 52, 68].contains(&count))
                || (lifecycle_check.is_some() && [8, 16, 26, 52].contains(&count))
                || (workshop_check.is_some() && [20, 32, 40, 52].contains(&count))
                || mission_script.as_ref().is_some_and(|s| {
                    s["screenshots"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v.as_u64() == Some(count)))
                })
                || (frames > 0 && count + 1 == frames))
        {
            let path = if frames > 0 && count + 1 == frames {
                path.clone()
            } else {
                path.with_file_name(format!(
                    "{}-{count:03}.png",
                    path.file_stem().unwrap().to_string_lossy()
                ))
            };
            render::screenshot(&canvas, &path)?;
            if mission_script.is_some() {
                motion_samples.push(serde_json::json!({"frame":count,"image":path,
                        "motion":tactical.as_ref().and_then(|u|u.motion_report())}));
            }
            screenshots.push(path);
        }
        let screenshot_ms = screenshot_started.elapsed().as_secs_f64() * 1000.;
        let present_started = Instant::now();
        canvas.present();
        if let Some((started, previous_ms, draft)) = pvp_frame.take() {
            browser::pvp_frame(previous_ms + started.elapsed().as_secs_f64() * 1000., draft);
        }
        let present_ms = present_started.elapsed().as_secs_f64() * 1000.;
        let phase = if tactical.is_some() {
            match profile
                .state
                .mission
                .as_ref()
                .map(|m| m.battle.phase.as_str())
            {
                Some("placement") => "deployment",
                Some("win" | "defeat" | "finished") => "battle_result",
                _ => "battle",
            }
        } else {
            match ui.kind {
                None => {
                    if ui.quest_focus_active() {
                        "base_tutorial"
                    } else {
                        "base"
                    }
                }
                Some(ui::Kind::Construction | ui::Kind::Shop) => "shop",
                Some(
                    ui::Kind::Production | ui::Kind::ResourceProduction | ui::Kind::ResourceSpeedup,
                ) => "production",
                Some(ui::Kind::Research | ui::Kind::Upgrades) => "research_upgrades",
                Some(ui::Kind::Missions) => "campaign_map",
                Some(ui::Kind::Quests | ui::Kind::Daily) => "quests",
                Some(ui::Kind::Achievements | ui::Kind::Leagues | ui::Kind::LeaguesHelp) => {
                    "achievements_leagues"
                }
                _ => "other_dialogs",
            }
        };
        frame_metrics.observe_parts(
            phase,
            tick.elapsed().as_secs_f64() * 1000.,
            &[
                (
                    "update",
                    prepare_started.duration_since(tick).as_secs_f64() * 1000.,
                ),
                ("presentation", prepare_ms),
                ("draw", draw_ms),
                ("capture", screenshot_ms),
                ("present", present_ms),
            ],
        );
        count += 1;
        if period.elapsed() >= Duration::from_secs(1) {
            let fps = (count - last_frames) as f64 / period.elapsed().as_secs_f64();
            fps_samples.push(fps);
            canvas
                .window_mut()
                .set_title(&format!("{window_title} | {fps:.1} FPS"))
                .map_err(|e| e.to_string())?;
            period = Instant::now();
            last_frames = count;
        }
        let script_finished = mission_script.as_ref().is_some_and(|script| {
            let Some(tail) = script["end_after_steps"]
                .as_u64()
                .filter(|n| (1..=600).contains(n))
            else {
                return false;
            };
            let Some(last) = script["steps"]
                .as_array()
                .and_then(|steps| steps.iter().filter_map(|s| s["frame"].as_u64()).max())
            else {
                return false;
            };
            count.saturating_sub(script_camera_wait_frames) >= last.saturating_add(tail)
                && tactical
                    .as_ref()
                    .is_none_or(|u| !u.script_visuals_pending())
        });
        // Keep the settled map pose in memory for incoming server updates.
        #[cfg(target_os = "emscripten")]
        {
            let pose = (camera.saved_pose(), input.selected);
            if pose != observed_pose {
                observed_pose = pose;
                pose_changed = Instant::now();
            }
            if pending_turn.is_none()
                && pending_base.is_none()
                && pose != saved_pose
                && pose_changed.elapsed() >= Duration::from_millis(500)
            {
                profile.state.camera = pose.0;
                profile.state.selected = pose
                    .1
                    .and_then(|i| world.entities.get(i))
                    .map(|e| e.uid.clone());
                saved_pose = pose;
            }
        }
        if frames > 0 && (count >= frames || script_finished) {
            if script_finished
                && count < frames
                && let Some(path) = &screen
            {
                render::screenshot(&canvas, path)?;
                screenshots.push(path.clone());
            }
            break;
        }
        #[cfg(target_os = "emscripten")]
        warzone_app_client::browser::yield_frame(
            Duration::from_secs_f64(1. / 60.)
                .checked_sub(tick.elapsed())
                .unwrap_or(Duration::from_millis(1)),
        );
        #[cfg(not(target_os = "emscripten"))]
        if !uncapped_diagnostic
            && !vsync_active
            && let Some(rest) = Duration::from_secs_f64(1. / 60.).checked_sub(tick.elapsed())
        {
            warzone_app_client::browser::yield_frame(rest);
        }
    }
    if check
        && (input.pans == 0
            || input.zooms == 0
            || input.picks == 0
            || input.selected.is_none()
            || input.resizes == 0)
    {
        return Err("Native event self-check did not complete".into());
    }
    let mut final_state = profile.state.clone();
    if let Some(controller) = &tactical {
        controller.save_camera(&mut final_state);
    }
    final_state.camera = camera.saved_pose();
    final_state.selected = input.selected.map(|i| world.entities[i].uid.clone());
    if serde_json::to_value(&final_state).map_err(|e| e.to_string())?
        != serde_json::to_value(&profile.state).map_err(|e| e.to_string())?
    {
        profile.commit(&scene, final_state)?;
    }
    if let Some(kind) = production_check.as_deref() {
        let expected = match kind {
            "start" | "collect" => vec![true],
            "wait" => vec![false],
            _ => Vec::new(),
        };
        if action_results != expected {
            return Err(format!("Production check {kind} failed: {message}"));
        }
    }
    if let Some(mode) = world_check.as_deref() {
        let expected = match mode {
            "move" => vec![false, true],
            "rotate" => vec![true],
            _ => vec![],
        };
        if layout_results != expected {
            return Err(format!("World check failed: {message}; {layout_results:?}"));
        }
    }
    if let Some(mode) = construction_check.as_deref() {
        let expected = match mode {
            "place" => vec![false, true],
            _ => vec![],
        };
        let actions = match mode {
            "wait" => vec![false],
            "finish" | "produce" => vec![true],
            _ => vec![],
        };
        if layout_results != expected || action_results != actions {
            return Err(format!(
                "Construction SDL check failed: {message}; layout={layout_results:?},actions={action_results:?}"
            ));
        }
    }
    if systems_check.as_deref() == Some("claim")
        && (profile.state.resources["level"] != 6
            || profile.state.systems.as_ref().unwrap().status(4) != 99)
    {
        return Err(format!("Systems GUI check failed: {message}"));
    }
    let mut result = serde_json::json!({"format":"warzone-desktop-run-v1","frames":count,"mission":profile.state.mission,
        "wall_seconds":started.elapsed().as_secs_f64(),"fps_samples":fps_samples,"renderer":canvas.info().name,"motion_samples":motion_samples,"audio":audio.as_mut().map(|a|a.report()),"audio_error":audio_error,"tactical_interface":tactical.as_ref().and_then(|u|u.source_report(&scene,&profile.state)),"source_interface":ui.source_report(&scene,&profile.state,&camera),"source_button_layout":art.source_button_report(ui.original_view(&scene,&profile.state,&camera).as_ref())?,
        "entities":world.entities.len(),"textures":scene.textures.len(),"texture_cache":art.texture_report(),"visible_draws_last_frame":draws,
        "selected":input.selected.map(|i|&world.entities[i].uid),"camera":[camera.x,camera.y,camera.zoom],
        "input":{"pans":input.pans,"zooms":input.zooms,"picks":input.picks,"resizes":input.resizes},
        "self_check":check,"screenshots":screenshots,"guest_cpu":false,"mach_o_loader":false,
        "production_check":production_check,"systems_check":systems_check,"action_results":action_results,"message":message,
        "world_check":world_check,"layout_results":layout_results,"layout_previews":layout_previews,
        "layout_edit_active":editor.edit.is_some(),"training_placement_active":editor.training.is_some(),
        "construction_check":construction_check,
        "lifecycle_check":lifecycle_check,
        "workshop_check":workshop_check,
        "energy":profile.state.energy(&scene,profile.state.clock(scene.economy.as_ref().unwrap(),wall())?),
        "active_quests":profile.state.active_quests(&scene).iter().map(|q|q.id).collect::<Vec<_>>(),
        "resources":profile.state.resources,"inventory":profile.state.inventory,"revision":profile.state.revision,
        "note":"Native resources, levels, energy and quests; full game and visual parity pending"});
    result["script_camera_wait_frames"] = script_camera_wait_frames.into();
    result["frame_timings"] = frame_metrics.report();
    result["uncapped_diagnostic"] = uncapped_diagnostic.into();
    result["vsync_active"] = vsync_active.into();
    result["manual_frame_pacing"] = (!uncapped_diagnostic && !vsync_active).into();
    result["quest_camera_samples"] =
        serde_json::to_value(&quest_camera_samples).map_err(|e| e.to_string())?;
    result["loading_frames"] = loading_frames.into();
    result["reward_hud_texts"] = serde_json::to_value(
        tactical
            .as_ref()
            .map_or_else(
                || ui.reward_hud_values(&scene, &profile.state, wall()),
                |t| t.reward_hud_values(&scene, &profile.state, wall()),
            )
            .texts,
    )
    .map_err(|e| e.to_string())?;
    result["mission_action_trace"] =
        serde_json::to_value(&mission_action_trace).map_err(|e| e.to_string())?;
    if let Some(path) = report {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(&result).unwrap())
            .map_err(|e| e.to_string())?;
    }
    println!("{result}");
    Ok(())
}
fn script(
    frame: u64,
    events: &sdl2::EventSubsystem,
    id: u32,
    camera: &Camera,
    scene: &Scene,
) -> Result<(), String> {
    let button = |down, x, y| {
        if down {
            Event::MouseButtonDown {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        } else {
            Event::MouseButtonUp {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        }
    };
    match frame {
        10 => events.push_event(Event::MouseWheel {
            timestamp: 0,
            window_id: id,
            which: 0,
            x: 0,
            y: 1,
            direction: MouseWheelDirection::Normal,
            precise_x: 0.,
            precise_y: 1.,
            mouse_x: 300,
            mouse_y: 250,
        })?,
        20 => events.push_event(button(true, 300, 300))?,
        21 => events.push_event(Event::MouseMotion {
            timestamp: 0,
            window_id: id,
            which: 0,
            mousestate: MouseState::from_sdl_state(1),
            x: 380,
            y: 340,
            xrel: 80,
            yrel: 40,
        })?,
        22 => events.push_event(button(false, 380, 340))?,
        50 => events.push_event(Event::KeyDown {
            timestamp: 0,
            window_id: id,
            keycode: Some(Keycode::Home),
            scancode: None,
            keymod: Mod::NOMOD,
            repeat: false,
        })?,
        60 | 61 => {
            let e = scene
                .entities
                .iter()
                .find(|e| e.type_id == 1000)
                .ok_or("Self-check requires headquarters")?;
            let p = camera.screen(scene.projection.project(e.x, e.y));
            events.push_event(button(
                frame == 60,
                p[0].round() as i32,
                p[1].round() as i32,
            ))?;
        }
        _ => {}
    }
    Ok(())
}
fn main() {
    #[cfg(target_os = "emscripten")]
    std::panic::set_hook(Box::new(|info| eprintln!("warzone-app-client: {info}")));
    if let Err(e) = run() {
        eprintln!("warzone-app-client: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
#[path = "app/collection_ui_tests.rs"]
mod collection_ui_tests;

// Private deterministic SDL scenario; only --world-check diagnostics call this.
fn layout_script(
    frame: u64,
    mode: &str,
    events: &sdl2::EventSubsystem,
    id: u32,
    camera: &mut Camera,
    view: &Scene,
    grab: Option<([f64; 2], [f64; 2])>,
) -> Result<(), String> {
    let uid = "28A3D7B66192873A6BFE";
    let e = view
        .entities
        .iter()
        .find(|e| e.uid == uid)
        .ok_or("World check needs saved tent")?;
    if frame == 0 {
        let p = view.projection.project(43.0, 48.0);
        camera.x = p[0];
        camera.y = p[1];
        camera.zoom = 0.85;
    }
    let point = |x: f64, y: f64| {
        let p = camera.screen(view.projection.project(x, y));
        (p[0].round() as i32, p[1].round() as i32)
    };
    let key = |keycode| Event::KeyDown {
        timestamp: 0,
        window_id: id,
        keycode: Some(keycode),
        scancode: None,
        keymod: Mod::NOMOD,
        repeat: false,
    };
    let mouse = |down: bool, x: i32, y: i32| {
        if down {
            Event::MouseButtonDown {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        } else {
            Event::MouseButtonUp {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        }
    };
    if frame == 5 || frame == 6 {
        let (x, y) = point(e.x, e.y);
        events.push_event(mouse(frame == 5, x, y))?;
    }
    if mode == "view" {
        return Ok(());
    }
    if frame == 10 {
        events.push_event(key(if mode == "rotate" {
            Keycode::R
        } else {
            Keycode::M
        }))?;
    }
    if mode != "rotate" && (frame == 20 || frame == 35) {
        let (x, y) = if frame == 20 && mode == "move" {
            point(47.0, 44.0)
        } else {
            point(43.0, 52.0)
        };
        let (from, anchor) = grab.ok_or("World diagnostic has no editable preview")?;
        let to = [
            x as f64 + from[0] - anchor[0],
            y as f64 + from[1] - anchor[1],
        ];
        events.push_event(mouse(true, from[0].round() as i32, from[1].round() as i32))?;
        events.push_event(Event::MouseMotion {
            timestamp: 0,
            window_id: id,
            which: 0,
            mousestate: MouseState::from_sdl_state(1),
            x: to[0].round() as i32,
            y: to[1].round() as i32,
            xrel: (to[0] - from[0]).round() as i32,
            yrel: (to[1] - from[1]).round() as i32,
        })?;
        events.push_event(mouse(false, to[0].round() as i32, to[1].round() as i32))?;
    }
    if mode == "move" && frame == 28 {
        events.push_event(key(Keycode::Return))?;
    }
    if frame == 45 {
        match mode {
            "cancel" => events.push_event(key(Keycode::Escape))?,
            "rotate" => events.push_event(key(Keycode::Return))?,
            _ => events.push_event(mouse(true, 70, camera.height as i32 - 25))?,
        }
    }
    if mode == "move" && frame == 46 {
        events.push_event(mouse(false, 70, camera.height as i32 - 25))?;
    }
    Ok(())
}

fn construction_script(
    frame: u64,
    mode: &str,
    events: &sdl2::EventSubsystem,
    id: u32,
    camera: &mut Camera,
    view: &Scene,
    seed: &Scene,
    state: &warzone_app_client::production::State,
) -> Result<(), String> {
    if frame == 0 {
        let p = view.projection.project(43.0, 48.0);
        camera.x = p[0];
        camera.y = p[1];
        camera.zoom = 0.85;
    }
    let key = |k| Event::KeyDown {
        timestamp: 0,
        window_id: id,
        keycode: Some(k),
        scancode: None,
        keymod: Mod::NOMOD,
        repeat: false,
    };
    let mouse = |down: bool, x: i32, y: i32| {
        if down {
            Event::MouseButtonDown {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        } else {
            Event::MouseButtonUp {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        }
    };
    let point = |x: f64, y: f64| {
        let p = camera.screen(view.projection.project(x, y));
        (p[0].round() as i32, p[1].round() as i32)
    };
    if matches!(mode, "place" | "cancel") {
        if frame == 5 {
            events.push_event(key(Keycode::C))?;
        }
        if frame == 8 {
            let n = state
                .building_items(seed)
                .iter()
                .position(|b| b.id == 1007)
                .ok_or("Missing oil shop item")?;
            for _ in 0..n {
                events.push_event(key(Keycode::Right))?;
            }
        }
        if frame == 15 {
            events.push_event(key(Keycode::Return))?;
        }
        if frame == 22 || frame == 40 {
            let (x, y) = if frame == 22 {
                point(47.0, 44.0)
            } else {
                point(43.0, 52.0)
            };
            events.push_event(Event::MouseMotion {
                timestamp: 0,
                window_id: id,
                which: 0,
                mousestate: MouseState::from_sdl_state(0),
                x,
                y,
                xrel: 0,
                yrel: 0,
            })?;
        }
        if mode == "place" && frame == 30 {
            events.push_event(key(Keycode::Return))?;
        }
        if frame == 60 {
            if mode == "cancel" {
                events.push_event(key(Keycode::Escape))?;
            } else {
                events.push_event(mouse(true, 70, camera.height as i32 - 25))?;
            }
        }
        if frame == 61 && mode == "place" {
            events.push_event(mouse(false, 70, camera.height as i32 - 25))?;
        }
    } else {
        if frame == 5 || frame == 6 {
            let uid = state
                .actions
                .iter()
                .find(|a| a.kind == "building_buy")
                .ok_or("Needs purchased building")?
                .uid
                .as_str();
            let e = view
                .entities
                .iter()
                .find(|e| e.uid == uid)
                .ok_or("Purchased building not drawn")?;
            let (x, y) = point(e.x, e.y);
            events.push_event(mouse(frame == 5, x, y))?;
        }
        if frame == 30 && matches!(mode, "wait" | "finish" | "produce") {
            events.push_event(key(Keycode::Return))?;
        }
    }
    Ok(())
}

fn lifecycle_script(
    frame: u64,
    mode: &str,
    events: &sdl2::EventSubsystem,
    id: u32,
    camera: &mut Camera,
    view: &Scene,
    source_ui: &ui::Ui,
    state: &warzone_app_client::production::State,
) -> Result<(), String> {
    let key = |keycode| Event::KeyDown {
        timestamp: 0,
        window_id: id,
        keycode: Some(keycode),
        scancode: None,
        keymod: Mod::NOMOD,
        repeat: false,
    };
    let mouse = |down: bool, x, y| {
        if down {
            Event::MouseButtonDown {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        } else {
            Event::MouseButtonUp {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        }
    };
    if mode != "view" {
        let e = if mode == "repair" {
            view.entities
                .iter()
                .find(|e| state.repair_pending(view, &e.uid))
        } else {
            view.entities.iter().find(|e| e.uid == "389788198448260844")
        };
        if frame == 0 {
            let e = e.ok_or("Missing lifecycle fixture")?;
            let p = view.projection.project(e.x, e.y);
            camera.x = p[0];
            camera.y = p[1];
        }
        if frame == 4 || frame == 5 {
            events.push_event(mouse(
                frame == 4,
                (camera.width / 2) as i32,
                (camera.height / 2) as i32,
            ))?;
        }
        if frame == 10 && mode != "repair" {
            events.push_event(key(Keycode::Delete))?;
        }
        if mode == "cancel" && frame == 22 {
            events.push_event(key(Keycode::Escape))?;
        }
        if mode == "sell" && matches!(frame, 12 | 13 | 22 | 23) {
            let point = if view
                .interface
                .as_ref()
                .is_some_and(|c| c.symbols.contains_key("message"))
            {
                let v = source_ui
                    .original_view(view, state, camera)
                    .ok_or("Missing sale view")?;
                let h = v
                    .hits
                    .iter()
                    .find(|h| h.action == warzone_app_client::interface::Action::Confirm)
                    .ok_or("Missing source sale confirmation")?;
                [
                    (h.rect[0] + h.rect[2] / 2.).round() as i32,
                    (h.rect[1] + h.rect[3] / 2.).round() as i32,
                ]
            } else {
                let r = render::modal_layout(camera).claim;
                [r.x() + 30, r.y() + 12]
            };
            // A press elsewhere followed by release on Sell must never confirm.
            if frame == 12 {
                events.push_event(mouse(true, 1, 1))?;
            }
            if frame == 13 {
                events.push_event(mouse(false, point[0], point[1]))?;
            }
            if frame == 22 || frame == 23 {
                events.push_event(mouse(frame == 22, point[0], point[1]))?;
            }
        }
    }
    Ok(())
}

fn workshop_script(
    frame: u64,
    mode: &str,
    events: &sdl2::EventSubsystem,
    id: u32,
    camera: &mut Camera,
    view: &Scene,
    seed: &Scene,
    state: &warzone_app_client::production::State,
) -> Result<(), String> {
    let key = |keycode| Event::KeyDown {
        timestamp: 0,
        window_id: id,
        keycode: Some(keycode),
        scancode: None,
        keymod: Mod::NOMOD,
        repeat: false,
    };
    let mouse = |down: bool, x, y| {
        if down {
            Event::MouseButtonDown {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        } else {
            Event::MouseButtonUp {
                timestamp: 0,
                window_id: id,
                which: 0,
                mouse_btn: MouseButton::Left,
                clicks: 1,
                x,
                y,
            }
        }
    };
    if mode == "view" {
        return Ok(());
    }
    if frame == 0 {
        let p = if mode == "lab-buy" {
            view.projection.project(49.0, 50.0)
        } else {
            let e = if mode.starts_with("train-") {
                view.entities.iter().find(|e| e.uid == "335977976794178293")
            } else if mode.starts_with("research-") {
                view.entities.iter().find(|e| e.type_id == 1020)
            } else {
                view.entities.iter().find(|e| e.type_id == 1038)
            }
            .ok_or("Missing workshop check building")?;
            view.projection.project(e.x, e.y)
        };
        camera.x = p[0];
        camera.y = p[1];
    }
    if mode == "lab-buy" {
        if frame == 5 {
            events.push_event(key(Keycode::C))?;
        }
        if frame == 8 {
            let n = state
                .building_items(seed)
                .iter()
                .position(|b| b.id == 1038)
                .ok_or("Missing lab offer")?;
            for _ in 0..n {
                events.push_event(key(Keycode::Right))?;
            }
        }
    } else if frame == 4 || frame == 5 {
        events.push_event(mouse(
            frame == 4,
            (camera.width / 2) as i32,
            (camera.height / 2) as i32,
        ))?;
    }
    if (mode.starts_with("steel-") || mode == "train-commando") && frame == 12 {
        events.push_event(key(Keycode::Tab))?;
    }
    if frame == 15 {
        events.push_event(key(Keycode::Return))?;
    }
    let placement = matches!(mode, "lab-buy" | "train-cancel" | "train-place");
    if mode == "train-place" && (frame == 20 || frame == 21) {
        events.push_event(key(Keycode::R))?;
    }
    if placement && (frame == 25 || frame == 36) {
        let (x, y) = if mode == "lab-buy" {
            (49.0, 53.0)
        } else if frame == 25 {
            (47.0, 44.0)
        } else {
            (43.0, 52.0)
        };
        let p = camera.screen(view.projection.project(x, y));
        events.push_event(Event::MouseMotion {
            timestamp: 0,
            window_id: id,
            which: 0,
            mousestate: MouseState::from_sdl_state(0),
            x: p[0].round() as i32,
            y: p[1].round() as i32,
            xrel: 0,
            yrel: 0,
        })?;
    }
    if mode == "train-place" && frame == 30 {
        events.push_event(key(Keycode::Return))?;
    }
    if placement && frame == 45 {
        if mode == "train-cancel" {
            events.push_event(key(Keycode::Escape))?;
        } else {
            events.push_event(mouse(true, 70, camera.height as i32 - 25))?;
        }
    }
    if matches!(mode, "lab-buy" | "train-place") && frame == 46 {
        events.push_event(mouse(false, 70, camera.height as i32 - 25))?;
    }
    Ok(())
}
