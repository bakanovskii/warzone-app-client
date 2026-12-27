use std::{path::Path, path::PathBuf, sync::Arc};
use warzone_app_client::{
    Scene,
    battle::{
        Checkpoint, LabExports, LabObjective, LabRaidAttackFocus, LabRaidAttackGate,
        LabRaidAttackMode, LabRaidControllerMode, LabRaidDefenceLabels, LabRaidDefender,
        LabRaidGoalModel, LabRaidOutcomeModel, LabRaidOutcomeStrategy, LabRaidTeacherJob,
        LabReanalysis, LabSelfPlay, LabSelfPlayPolicy, LabSelfPlayValue, LabSuite, RaidBoardHeads,
        RaidLabCourse, RaidNativeReplayAudit, RaidPlanSearchMode, RaidSiegeExperiment,
        RaidSiegeModel, benchmark_lab, compare_raid_depths, evaluate_raid_attack_plans,
        evaluate_raid_controller, evaluate_raid_starts, export_raid_defence_labels,
        inspect_lab_position, inspect_self_play_positions, reanalyze_self_play,
        replay_native_siege_with_policy, run_lab_self_play,
    },
};

enum TournamentDefender {
    Rules,
    NativeRules,
    NativeSiege(Arc<RaidSiegeModel>),
    Search,
    Budgeted(usize, Option<LabRaidOutcomeModel>),
    Plan(RaidPlanSearchMode),
    OutcomeModel(LabRaidOutcomeModel, LabRaidOutcomeStrategy),
    EndgameTeacher,
    ContactTeacher,
    MatchedTeacher,
    MatchedTactics,
    MatchedPool(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>),
    AnchoredTactics(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>),
    CounterplayTeacher(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>),
    WideTeacher(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>, bool),
    WideVetoTeacher {
        value: Box<LabSelfPlayValue>,
        policy: Box<LabSelfPlayPolicy>,
        objectives: bool,
        focus: Option<LabRaidAttackFocus>,
        one_change: bool,
        verify_first_contact: bool,
        review_new_phases: bool,
        precontact_plans: bool,
        opening_archive_veto: Option<Box<LabSelfPlayPolicy>>,
        guard_followups: bool,
    },
    ThreatTeacher(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>, bool),
    SelectiveThreatTeacher(
        Box<LabSelfPlayValue>,
        Box<LabSelfPlayPolicy>,
        bool,
        Option<LabRaidAttackFocus>,
        bool,
    ),
    StudentPositionsTeacher(
        Box<LabSelfPlayValue>,
        Box<LabSelfPlayPolicy>,
        usize,
        Option<LabRaidOutcomeModel>,
    ),
    Weights(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>),
}

fn load_native_siege(
    value: &Path,
    policy: &Path,
    plan: &Path,
) -> Result<Arc<RaidSiegeModel>, String> {
    let read =
        |path: &Path| std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()));
    Ok(Arc::new(RaidSiegeModel::from_checkpoints(
        &read(value)?,
        &read(policy)?,
        &read(plan)?,
    )?))
}

fn load_raid_tournament(path: &Path) -> Result<Vec<(String, TournamentDefender)>, String> {
    #[derive(serde::Deserialize)]
    struct ReplyDonor {
        value: PathBuf,
        policy: PathBuf,
        plan: PathBuf,
        search_utility: Option<String>,
        afterstate_schedule: Option<Vec<ScheduledAfterstate>>,
    }
    #[derive(serde::Deserialize)]
    struct ReplyRouter {
        checkpoint: PathBuf,
        donors: Vec<ReplyDonor>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct SpatialChoice {
        checkpoint: PathBuf,
        start: i32,
        through: i32,
        #[serde(default)]
        margin: f64,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PlanHierarchy {
        visits: usize,
        width: usize,
        through: i32,
        #[serde(default)]
        margin: f64,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ReplyForecast {
        width: usize,
        #[serde(default)]
        counter_width: usize,
        policy: Option<PathBuf>,
        #[serde(default)]
        margin: f64,
    }
    #[derive(serde::Deserialize)]
    struct BoardModel {
        checkpoint: PathBuf,
        heads: RaidBoardHeads,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct HistoryAfterstate {
        checkpoint: PathBuf,
        reply: u16,
        #[serde(default)]
        margin: f64,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct HistoryReview {
        fallback: Option<PathBuf>,
        #[serde(default)]
        ties_only: bool,
        policies: Vec<PathBuf>,
        width: usize,
        #[serde(default)]
        counter_width: usize,
        #[serde(default)]
        margin: f64,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct HistoryWindow {
        checkpoint: PathBuf,
        review: Option<HistoryReview>,
        first: u16,
        last: u16,
        #[serde(default)]
        win_bonus: f64,
        #[serde(default)]
        extra_actions: u8,
        #[serde(default)]
        diverse_targets: bool,
        #[serde(default)]
        margin: f64,
        #[serde(default = "one_change")]
        max_changes: u8,
        #[serde(default = "one_reply")]
        min_gap: u16,
        unlock_replies: Option<Vec<u16>>,
    }

    fn one_change() -> u8 {
        1
    }

    fn one_reply() -> u16 {
        1
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ScheduledAfterstate {
        reply: u16,
        value: PathBuf,
        #[serde(default)]
        margin: f64,
    }

    fn install_schedule(
        model: &mut Arc<RaidSiegeModel>,
        dir: &Path,
        schedule: Vec<ScheduledAfterstate>,
    ) -> Result<(), String> {
        if schedule.is_empty() {
            return Err("An afterstate schedule cannot be empty".into());
        }
        let defence = Arc::get_mut(model).ok_or("The native tournament model is already shared")?;
        for step in schedule {
            let head = LabSelfPlayValue::load(&dir.join(step.value))?;
            defence.add_lab_afterstate_reply(step.reply, head, step.margin)?;
        }
        Ok(())
    }

    #[derive(serde::Deserialize)]
    struct Entrant {
        name: String,
        #[serde(flatten)]
        controller: Controller,
    }

    #[derive(serde::Deserialize)]
    struct NativeSiegeConfig {
        value: PathBuf,
        policy: PathBuf,
        plan: PathBuf,
        #[serde(default)]
        guard_building_plan: bool,
        #[serde(default)]
        guard_building_objectives: bool,
        #[serde(default)]
        guard_building_trades: bool,
        #[serde(default)]
        guard_building_search: bool,
        simulations: Option<usize>,
        contact_simulations: Option<usize>,
        plan_reply_visits: Option<usize>,
        early_teacher_replies: Option<u16>,
        #[serde(default)]
        resolved_history: bool,
        search_repair: Option<warzone_app_client::battle::RaidSearchRepair>,
        gumbel_root: Option<warzone_app_client::battle::RaidGumbelRoot>,
        plan_reply_policy: Option<PathBuf>,
        plan_hierarchy: Option<PlanHierarchy>,
        spatial_choice: Option<SpatialChoice>,
        reply_forecast: Option<ReplyForecast>,
        history_afterstate: Option<HistoryAfterstate>,
        history_window: Option<HistoryWindow>,
        afterstate_value: Option<PathBuf>,
        afterstate_margin: Option<f64>,
        afterstate_reply: Option<u16>,
        afterstate_schedule: Option<Vec<ScheduledAfterstate>>,
        #[serde(default)]
        analytical_plan: bool,
        analytical_when: Option<String>,
        compact_opening_replies: Option<u16>,
        pressure_opening_replies: Option<u16>,
        #[serde(default)]
        analytical_nominate_compact: bool,
        #[serde(default)]
        analytical_trace: bool,
        deployment_attacker_reply_simulations: Option<usize>,
        objective_guard: Option<String>,
        tactical_exchange: Option<String>,
        grouped_root: Option<String>,
        rule_nomination: Option<String>,
        tactical_ranker: Option<PathBuf>,
        #[serde(default)]
        tactical_ranker_fixed: bool,
        analytical_replies: Option<String>,
        objective_risk: Option<PathBuf>,
        #[serde(default)]
        objective_risk_first: bool,
        objective_prior: Option<PathBuf>,
        #[serde(default)]
        objective_prior_budget_only: bool,
        search_utility: Option<String>,
        board_model: Option<BoardModel>,
        defence_course: Option<RaidLabCourse>,
        course_selector: Option<PathBuf>,
        reply_router: Option<ReplyRouter>,
        paired_teacher: Option<PathBuf>,
        course_schedule: Option<Vec<RaidLabCourse>>,
        #[serde(default)]
        capture_course_history: bool,
        capture_plan_trajectory: Option<String>,
    }

    #[derive(serde::Deserialize)]
    #[serde(tag = "controller", rename_all = "snake_case")]
    enum Controller {
        Rules,
        NativeRules,
        NativeSiege(Box<NativeSiegeConfig>),
        Search,
        Budgeted {
            simulations: usize,
            model: Option<PathBuf>,
        },
        Siege,
        Experiment {
            variant: String,
        },
        OutcomeModel {
            model: PathBuf,
            #[serde(default)]
            rerank: bool,
        },
        OutcomePosition {
            model: PathBuf,
        },
        VerifiedProposal {
            model: PathBuf,
        },
        OutcomeContact {
            model: PathBuf,
        },
        GuardedContact {
            model: PathBuf,
        },
        GuardedExchange {
            model: PathBuf,
        },
        TacticalOutcome {
            model: PathBuf,
        },
        GuardedTacticalOutcome {
            model: PathBuf,
        },
        SelectiveTacticalOutcome {
            model: PathBuf,
        },
        PressureTacticalOutcome {
            model: PathBuf,
        },
        WideTacticalOutcome {
            model: PathBuf,
        },
        GuardedWideTacticalOutcome {
            model: PathBuf,
        },
        ThreatTacticalOutcome {
            model: PathBuf,
        },
        EndgameTeacher,
        ContactTeacher,
        MatchedTeacher,
        MatchedTactics,
        MatchedPool {
            value: PathBuf,
            policy: PathBuf,
        },
        AnchoredTactics {
            value: PathBuf,
            policy: PathBuf,
        },
        CounterplayTeacher {
            value: PathBuf,
            policy: PathBuf,
        },
        WideTeacher {
            value: PathBuf,
            policy: PathBuf,
            #[serde(default)]
            tactical_reply: bool,
        },
        WideVetoTeacher {
            value: PathBuf,
            policy: PathBuf,
            #[serde(default)]
            objective_reply: bool,
            focus_reply: Option<PathBuf>,
            #[serde(default)]
            one_change: bool,
            #[serde(default)]
            verify_first_contact: bool,
            #[serde(default)]
            review_new_phases: bool,
            #[serde(default)]
            precontact_plans: bool,
            opening_archive_veto: Option<PathBuf>,
            #[serde(default)]
            guard_followups: bool,
        },
        ThreatTeacher {
            value: PathBuf,
            policy: PathBuf,
        },
        ThreatOnceTeacher {
            value: PathBuf,
            policy: PathBuf,
        },
        SelectiveThreatTeacher {
            value: PathBuf,
            policy: PathBuf,
            #[serde(default)]
            objective_reply: bool,
            focus_reply: Option<PathBuf>,
            #[serde(default)]
            verify_first_contact: bool,
        },
        StudentPositionsTeacher {
            value: PathBuf,
            policy: PathBuf,
            simulations: usize,
            student_model: Option<PathBuf>,
        },
        Weights {
            value: PathBuf,
            policy: PathBuf,
        },
    }

    let data = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let lineup: Vec<Entrant> =
        serde_json::from_slice(&data).map_err(|error| format!("{}: {error}", path.display()))?;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    lineup
        .into_iter()
        .map(|entrant| {
            let defender = match entrant.controller {
                Controller::Rules => TournamentDefender::Rules,
                Controller::NativeRules => TournamentDefender::NativeRules,
                Controller::NativeSiege(settings) => {
                    let NativeSiegeConfig {
                        value,
                        policy,
                        plan,
                        guard_building_plan,
                        guard_building_objectives,
                        guard_building_trades,
                        guard_building_search,
                        simulations,
                        contact_simulations,
                        plan_reply_visits,
                        early_teacher_replies,
                        resolved_history,
                        search_repair,
                        gumbel_root,
                        plan_reply_policy,
                        plan_hierarchy,
                        spatial_choice,
                        reply_forecast,
                        history_afterstate,
                        history_window,
                        afterstate_value,
                        afterstate_margin,
                        afterstate_reply,
                        afterstate_schedule,
                        analytical_plan,
                        analytical_when,
                        compact_opening_replies,
                        pressure_opening_replies,
                        analytical_nominate_compact,
                        analytical_trace,
                        deployment_attacker_reply_simulations,
                        objective_guard,
                        tactical_exchange,
                        grouped_root,
                        rule_nomination,
                        tactical_ranker,
                        tactical_ranker_fixed,
                        analytical_replies,
                        objective_risk,
                        objective_risk_first,
                        objective_prior,
                        objective_prior_budget_only,
                        search_utility,
                        board_model,
                        defence_course,
                        course_selector,
                        reply_router,
                        paired_teacher,
                        course_schedule,
                        capture_course_history,
                        capture_plan_trajectory,
                    } = *settings;
                    let value = dir.join(value);
                    let policy = dir.join(policy);
                    let plan = dir.join(plan);
                    let mut model = load_native_siege(&value, &policy, &plan)?;
                    if let Some(board) = board_model {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_board_teacher(&dir.join(board.checkpoint), board.heads)?;
                    }
                    if let Some(course) = defence_course {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_defence_course(course)?;
                    }
                    if let Some(path) = course_selector {
                        let weights =
                            std::fs::read(dir.join(path)).map_err(|error| error.to_string())?;
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_course_selector(&weights)?;
                    }
                    if let Some(schedule) = course_schedule {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_course_schedule(schedule)?;
                    }
                    if capture_course_history {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .record_lab_pressure_history();
                    }
                    if let Some(trajectory) = capture_plan_trajectory {
                        let stock = match trajectory.as_str() {
                            "teacher" => false,
                            "stock" => true,
                            _ => return Err("Plan trajectory must be teacher or stock".into()),
                        };
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .record_lab_plan_samples(false, stock);
                    }
                    if analytical_plan || analytical_when.is_some() {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_analytical_plan(analytical_when.as_deref())?;
                    }
                    if let Some(replies) = compact_opening_replies {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .delay_lab_analytical_plan(replies)?;
                    }
                    if let Some(replies) = pressure_opening_replies {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .limit_lab_pressure_opening(replies)?;
                    }
                    if analytical_nominate_compact {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .nominate_lab_compact_plan()?;
                    }
                    if analytical_trace {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .trace_lab_analytical_plan()?;
                    }
                    if let Some(simulations) = deployment_attacker_reply_simulations {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .search_lab_deployment_reply(simulations)?;
                    }
                    if let Some(mode) = objective_guard {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_objective_guard(&mode)?;
                    }
                    if let Some(prior) = grouped_root {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_grouped_root(&prior)?;
                    }
                    if let Some(mode) = rule_nomination {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_rule_nomination(&mode)?;
                    }
                    if let Some(mode) = tactical_exchange {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_tactical_exchange(&mode)?;
                    }
                    if let Some(mode) = analytical_replies {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_analytical_replies(&mode)?;
                    }
                    if let Some(path) = objective_risk {
                        let weights =
                            std::fs::read(dir.join(path)).map_err(|error| error.to_string())?;
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_objective_risk(&weights, objective_risk_first)?;
                    } else if objective_risk_first {
                        return Err("Prioritizing objective risk needs a model".into());
                    }
                    if let Some(path) = objective_prior {
                        let weights =
                            std::fs::read(dir.join(path)).map_err(|error| error.to_string())?;
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_objective_prior(&weights, objective_prior_budget_only)?;
                    } else if objective_prior_budget_only {
                        return Err("An objective search budget needs a risk model".into());
                    }
                    if let Some(mode) = search_utility {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_search_utility(&mode)?;
                    }
                    if history_afterstate.is_some() || history_window.is_some() {
                        if afterstate_value.is_some()
                            || afterstate_margin.is_some()
                            || afterstate_reply.is_some()
                            || afterstate_schedule.is_some()
                            || history_afterstate.is_some() && history_window.is_some()
                        {
                            return Err(
                                "History scoring cannot be combined with other afterstate fields"
                                    .into(),
                            );
                        }
                        let load = |file: PathBuf| {
                            let path = dir.join(file);
                            std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
                        };
                        let defence = Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?;
                        if let Some(window) = history_window {
                            if window.max_changes > 1
                                && (paired_teacher.is_some() || reply_router.is_some())
                            {
                                return Err(
                                    "Repeated history changes require a single active controller"
                                        .into(),
                                );
                            }
                            defence.use_lab_budgeted_history_window(
                                &load(window.checkpoint)?,
                                window.first,
                                window.last,
                                window.margin,
                                window.max_changes,
                                window.min_gap,
                            )?;
                            if let Some(replies) = window.unlock_replies {
                                defence.set_lab_history_unlocks(&replies)?;
                            }
                            defence.set_lab_history_win_bonus(window.win_bonus)?;
                            defence.set_lab_history_extra_actions(window.extra_actions)?;
                            if window.diverse_targets {
                                defence.enable_lab_history_target_diversity()?;
                            }
                            if let Some(review) = window.review {
                                let policies = review
                                    .policies
                                    .into_iter()
                                    .map(|path| LabSelfPlayPolicy::load(&dir.join(path)))
                                    .collect::<Result<Vec<_>, _>>()?;
                                let fallback = review.fallback.map(load).transpose()?;
                                defence.review_lab_history_choices(
                                    fallback.as_deref(),
                                    policies,
                                    review.width,
                                    review.counter_width,
                                    review.margin,
                                )?;
                                if review.ties_only {
                                    defence.limit_lab_history_review_to_ties()?;
                                }
                            }
                        } else if let Some(history) = history_afterstate {
                            defence.use_lab_history_afterstate(
                                &load(history.checkpoint)?,
                                history.reply,
                                history.margin,
                            )?;
                        }
                    } else if let Some(schedule) = afterstate_schedule {
                        if afterstate_value.is_some()
                            || afterstate_margin.is_some()
                            || afterstate_reply.is_some()
                        {
                            return Err(
                                "Use an afterstate schedule without single-model fields".into()
                            );
                        }
                        install_schedule(&mut model, dir, schedule)?;
                    } else if let Some(path) = afterstate_value {
                        let head = LabSelfPlayValue::load(&dir.join(path))?;
                        let defence = Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?;
                        defence.use_lab_afterstate(head, afterstate_margin.unwrap_or(0.))?;
                        if let Some(reply) = afterstate_reply {
                            defence.limit_lab_afterstate_to_reply(reply)?;
                        }
                    } else if afterstate_margin.is_some() || afterstate_reply.is_some() {
                        return Err("An afterstate margin or reply needs a value checkpoint".into());
                    }
                    if let Some(replies) = early_teacher_replies {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_early_teacher(replies)?;
                    }
                    if resolved_history {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_resolved_history();
                    }
                    if let Some(spatial) = spatial_choice {
                        let file = dir.join(spatial.checkpoint);
                        let data =
                            std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_spatial_choice(
                                &data,
                                spatial.start,
                                spatial.through,
                                spatial.margin,
                            )?;
                    }
                    if let Some(plan) = plan_hierarchy {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_plan_hierarchy(
                                plan.visits,
                                plan.width,
                                plan.through,
                                plan.margin,
                            )?;
                    }
                    if let Some(forecast) = reply_forecast {
                        let policy = forecast
                            .policy
                            .map(|path| LabSelfPlayPolicy::load(&dir.join(path)))
                            .transpose()?;
                        let model = Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?;
                        model.use_lab_reply_forecast(forecast.width, policy, forecast.margin)?;
                        model.use_lab_forecast_counters(forecast.counter_width)?;
                    }
                    if let Some(visits) = plan_reply_visits {
                        let replies = plan_reply_policy
                            .map(|path| LabSelfPlayPolicy::load(&dir.join(path)))
                            .transpose()?;
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .verify_lab_plan_replies(visits, replies)?;
                    } else if plan_reply_policy.is_some() {
                        return Err("A plan reply policy needs a verification budget".into());
                    }
                    if let Some(simulations) = simulations {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .set_lab_search_budget(simulations, contact_simulations)?;
                    } else if contact_simulations.is_some() {
                        return Err("The native contact experiment needs a normal budget".into());
                    }
                    if tactical_ranker_fixed || tactical_ranker.is_some() {
                        if tactical_ranker_fixed && tactical_ranker.is_some() {
                            return Err(
                                "Choose either the fixed tactical candidates or a learned ranker"
                                    .into(),
                            );
                        }
                        let weights = tactical_ranker
                            .map(|path| {
                                std::fs::read(dir.join(path)).map_err(|error| error.to_string())
                            })
                            .transpose()?;
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_tactical_ranker(weights.as_deref())?;
                    }
                    if guard_building_trades || guard_building_search {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .guard_building_plan_with_exchange_check(guard_building_search);
                    } else if guard_building_plan || guard_building_objectives {
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .guard_building_plan(guard_building_objectives);
                    }
                    if let Some(path) = paired_teacher {
                        let weights =
                            std::fs::read(dir.join(path)).map_err(|error| error.to_string())?;
                        let teacher = load_native_siege(&value, &policy, &plan)?;
                        Arc::get_mut(&mut model)
                            .ok_or("The native tournament model is already shared")?
                            .use_lab_paired_teacher(teacher, &weights)?;
                    }
                    if let Some(router) = reply_router {
                        let weights = std::fs::read(dir.join(router.checkpoint))
                            .map_err(|e| e.to_string())?;
                        let mut donors = Vec::new();
                        for donor in router.donors {
                            let mut expert = load_native_siege(
                                &dir.join(donor.value),
                                &dir.join(donor.policy),
                                &dir.join(donor.plan),
                            )?;
                            if let Some(mode) = donor.search_utility {
                                Arc::get_mut(&mut expert)
                                    .ok_or("Shared reply donor")?
                                    .use_lab_search_utility(&mode)?;
                            }
                            if let Some(schedule) = donor.afterstate_schedule {
                                install_schedule(&mut expert, dir, schedule)?;
                            }
                            donors.push(expert);
                        }
                        Arc::get_mut(&mut model)
                            .ok_or("Shared reply router")?
                            .use_lab_reply_router(&weights, donors)?;
                    }
                    if let Some(repair) = search_repair {
                        Arc::get_mut(&mut model)
                            .ok_or("Shared search repair model")?
                            .use_lab_search_repair(repair)?;
                    }
                    if let Some(settings) = gumbel_root {
                        Arc::get_mut(&mut model)
                            .ok_or("Shared Gumbel model")?
                            .use_lab_gumbel_root(settings)?;
                    }
                    TournamentDefender::NativeSiege(model)
                }
                Controller::Search => TournamentDefender::Search,
                Controller::Budgeted { simulations, model } => TournamentDefender::Budgeted(
                    simulations,
                    model
                        .map(|path| LabRaidOutcomeModel::load(&dir.join(path)))
                        .transpose()?,
                ),
                Controller::Siege => {
                    TournamentDefender::Plan(RaidPlanSearchMode::Siege { shortlist: false })
                }
                Controller::Experiment { variant } => {
                    TournamentDefender::Plan(RaidPlanSearchMode::SiegeExperiment(
                        RaidSiegeExperiment::parse(&variant)
                            .ok_or_else(|| format!("Unknown siege experiment {variant:?}"))?,
                    ))
                }
                Controller::OutcomeModel { model, rerank } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    if rerank {
                        LabRaidOutcomeStrategy::Rerank
                    } else {
                        LabRaidOutcomeStrategy::Propose
                    },
                ),
                Controller::OutcomePosition { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::RefinePosition,
                ),
                Controller::VerifiedProposal { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::VerifyProposal,
                ),
                Controller::OutcomeContact { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::ContactPolicy,
                ),
                Controller::GuardedContact { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::GuardedContactPolicy,
                ),
                Controller::GuardedExchange { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::GuardedExchangePolicy,
                ),
                Controller::TacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::TacticalPolicy,
                ),
                Controller::GuardedTacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::GuardedTacticalPolicy,
                ),
                Controller::SelectiveTacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::SelectiveTacticalPolicy,
                ),
                Controller::PressureTacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::PressureTacticalPolicy,
                ),
                Controller::WideTacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::WideTacticalPolicy,
                ),
                Controller::GuardedWideTacticalOutcome { model } => {
                    TournamentDefender::OutcomeModel(
                        LabRaidOutcomeModel::load(&dir.join(model))?,
                        LabRaidOutcomeStrategy::GuardedWideTacticalPolicy,
                    )
                }
                Controller::ThreatTacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::ThreatTacticalPolicy,
                ),
                Controller::EndgameTeacher => TournamentDefender::EndgameTeacher,
                Controller::ContactTeacher => TournamentDefender::ContactTeacher,
                Controller::MatchedTeacher => TournamentDefender::MatchedTeacher,
                Controller::MatchedTactics => TournamentDefender::MatchedTactics,
                Controller::MatchedPool { value, policy } => TournamentDefender::MatchedPool(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                ),
                Controller::AnchoredTactics { value, policy } => {
                    TournamentDefender::AnchoredTactics(
                        Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                        Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                    )
                }
                Controller::CounterplayTeacher { value, policy } => {
                    TournamentDefender::CounterplayTeacher(
                        Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                        Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                    )
                }
                Controller::WideTeacher {
                    value,
                    policy,
                    tactical_reply,
                } => TournamentDefender::WideTeacher(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                    tactical_reply,
                ),
                Controller::WideVetoTeacher {
                    value,
                    policy,
                    objective_reply,
                    focus_reply,
                    one_change,
                    verify_first_contact,
                    review_new_phases,
                    precontact_plans,
                    opening_archive_veto,
                    guard_followups,
                } => TournamentDefender::WideVetoTeacher {
                    value: Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    policy: Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                    objectives: objective_reply,
                    focus: focus_reply
                        .map(|path| LabRaidAttackFocus::load(&dir.join(path)))
                        .transpose()?,
                    one_change,
                    verify_first_contact,
                    review_new_phases,
                    precontact_plans,
                    opening_archive_veto: opening_archive_veto
                        .map(|path| LabSelfPlayPolicy::load(&dir.join(path)).map(Box::new))
                        .transpose()?,
                    guard_followups,
                },
                Controller::ThreatTeacher { value, policy } => TournamentDefender::ThreatTeacher(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                    true,
                ),
                Controller::ThreatOnceTeacher { value, policy } => {
                    TournamentDefender::ThreatTeacher(
                        Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                        Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                        false,
                    )
                }
                Controller::SelectiveThreatTeacher {
                    value,
                    policy,
                    objective_reply,
                    focus_reply,
                    verify_first_contact,
                } => TournamentDefender::SelectiveThreatTeacher(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                    objective_reply,
                    focus_reply
                        .map(|path| LabRaidAttackFocus::load(&dir.join(path)))
                        .transpose()?,
                    verify_first_contact,
                ),
                Controller::StudentPositionsTeacher {
                    value,
                    policy,
                    simulations,
                    student_model,
                } => TournamentDefender::StudentPositionsTeacher(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                    simulations,
                    student_model
                        .map(|path| LabRaidOutcomeModel::load(&dir.join(path)))
                        .transpose()?,
                ),
                Controller::Weights { value, policy } => TournamentDefender::Weights(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                ),
            };
            Ok((entrant.name, defender))
        })
        .collect()
}

fn main() -> Result<(), String> {
    const USAGE: &str = "Usage: ai_arena PACK BATTLES [baseline|CHECKPOINT.json] [REPLAY_DIR] [--suite legacy|train|curriculum|validation|pressure|blind|stress] [--objective headquarters|raid|elimination] [--branches COUNT] [--results FILE] [--dataset FILE [--sample-outcomes]]\n       ai_arena --position PACK PLAYTEST.jsonl TURN [CHECKPOINT.json] [--rollout TURNS [--recorded-reply]]\n       ai_arena --self-play-position PACK VALUE.json POLICY.json < playtest-positions.jsonl\n       ai_arena --self-play PACK BATTLES OUTPUT_DIR [--objective raid|headquarters|elimination] [--start-at NUMBER] [--random-deployment] [--compact [--policy-openings]] [--simulations COUNT] [--adaptive-simulations CAP] [--tactical-root] [--defence-hybrid] [--policy-replies] [--verify-replies] [--solve-terminal] [--gumbel-actions COUNT [--gumbel-interior] [--gumbel-noise SCALE]] [--value-model FILE|--candidate-checkpoint FILE] [--policy-model FILE] [--opponent-rules|--opponent-checkpoint FILE|--opponent-value-model FILE] [--opponent-simulations COUNT] [--opponent-policy-model FILE] [--suite curriculum|expanded|matchups|varied|validation|blind|mixed|arena|arena_mixed|dense|garrison|full_garrison] [--seed NUMBER]";
    let mut args = std::env::args().skip(1);
    let pack = args.next().ok_or(USAGE)?;
    if pack == "--raid-native-replay" {
        const HELP: &str = "Usage: ai_arena --raid-native-replay PACK VALUE POLICY PLAN [--compare-cold | --audit-split-threshold | --audit-split-replies | --audit-split-approach | --audit-garrison-replies | --audit-garrison-oracle | --capture-attrition | --capture-attrition-both-sides | --capture-board-trajectory | --capture-attack-pressure | --capture-withdrawal-decisions | --capture-maneuvers | --course-branches | --audit-search-coverage [ATTACK_POLICY]] < raids.jsonl";
        let scene = Scene::load(Path::new(&args.next().ok_or(HELP)?))?;
        let value = args.next().ok_or(HELP)?;
        let policy = args.next().ok_or(HELP)?;
        let plan = args.next().ok_or(HELP)?;
        let mut reply_policy = None;
        let audit = match args.next().as_deref() {
            None => RaidNativeReplayAudit::None,
            Some("--compare-cold") if args.next().is_none() => RaidNativeReplayAudit::Cold,
            Some("--audit-split-threshold") if args.next().is_none() => {
                RaidNativeReplayAudit::SplitThreshold
            }
            Some("--audit-split-replies") if args.next().is_none() => {
                RaidNativeReplayAudit::SplitReplies
            }
            Some("--audit-split-approach") if args.next().is_none() => {
                RaidNativeReplayAudit::SplitApproach
            }
            Some("--audit-garrison-replies") if args.next().is_none() => {
                RaidNativeReplayAudit::GarrisonReplies
            }
            Some("--audit-garrison-oracle") if args.next().is_none() => {
                RaidNativeReplayAudit::GarrisonOracle
            }
            Some("--capture-attrition") if args.next().is_none() => {
                RaidNativeReplayAudit::Attrition
            }
            Some("--capture-attrition-both-sides") if args.next().is_none() => {
                RaidNativeReplayAudit::AttritionBothSides
            }
            Some("--capture-board-trajectory") if args.next().is_none() => {
                RaidNativeReplayAudit::BoardTrajectory
            }
            Some("--audit-search-coverage") => {
                if let Some(path) = args.next() {
                    reply_policy = Some(LabSelfPlayPolicy::load(Path::new(&path))?);
                    if args.next().is_some() {
                        return Err(HELP.into());
                    }
                }
                RaidNativeReplayAudit::SearchCoverage
            }
            Some("--capture-withdrawal-decisions") if args.next().is_none() => {
                RaidNativeReplayAudit::WithdrawalDecisions
            }
            Some("--capture-maneuvers") if args.next().is_none() => {
                RaidNativeReplayAudit::ManeuverDecisions
            }
            Some("--capture-attack-pressure") if args.next().is_none() => {
                RaidNativeReplayAudit::AttackPressure
            }
            Some("--course-branches") if args.next().is_none() => {
                RaidNativeReplayAudit::CourseBranches
            }
            _ => return Err(HELP.into()),
        };
        let mut model = load_native_siege(Path::new(&value), Path::new(&policy), Path::new(&plan))?;
        if audit == RaidNativeReplayAudit::BoardTrajectory {
            Arc::get_mut(&mut model)
                .ok_or("The replay model is already shared")?
                .record_lab_board_samples();
        } else if matches!(
            audit,
            RaidNativeReplayAudit::AttackPressure | RaidNativeReplayAudit::CourseBranches
        ) {
            Arc::get_mut(&mut model)
                .ok_or("The replay model is already shared")?
                .record_lab_pressure_history();
        }
        return replay_native_siege_with_policy(
            &scene,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            &model,
            audit,
            reply_policy.as_ref(),
        );
    }
    if pack == "--puzzle-definitions" {
        let path = args.next().ok_or("Missing asset pack")?;
        let scene = Scene::load(Path::new(&path))?;
        println!(
            "{}",
            warzone_app_client::battle::lab_puzzle_definitions(&scene)?
        );
        return Ok(());
    }
    if pack == "--puzzle-data" {
        const HELP: &str = "ai_arena --puzzle-data PACK POLICY.json VALUE.json SIMULATIONS INPUT_FORMAT < positions.jsonl";
        let scene = Scene::load(Path::new(&args.next().ok_or(HELP)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(HELP)?))?;
        let simulations = args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?;
        let format = args.next().ok_or(HELP)?;
        let operation = matches!(
            format.as_str(),
            "prediction" | "pair-followups" | "endgame-data" | "endgame-policy"
        );
        if (!operation
            && !matches!(
                format.strip_prefix("project:").unwrap_or(&format),
                "warzone-self-play-policy-v2"
                    | "warzone-self-play-policy-v3"
                    | "warzone-self-play-policy-v6"
                    | "warzone-self-play-policy-v7"
                    | "warzone-self-play-policy-v8"
            ))
            || args.next().is_some()
        {
            return Err(HELP.into());
        }
        return warzone_app_client::battle::stream_lab_puzzles(
            &scene,
            &policy,
            &value,
            simulations,
            &format,
            std::io::stdin().lock(),
            std::io::BufWriter::new(std::io::stdout().lock()),
        );
    }
    if pack == "--reanalyze" {
        const REANALYZE: &str = "Usage: ai_arena --reanalyze PACK SEED SIMULATIONS VALUE.json POLICY.json [--opening-replies|--value-mobility|--value-mobility-check|--value-geometry|--value-relations|--reply-value|--reply-value-screen|--value-forks [ROLLOUT_SIMULATIONS]|--policy-branches SHALLOW_SIMULATIONS ROLLOUT_SIMULATIONS|--pvp-value|--board-teacher|--board-teacher-solved|--board-teacher-baseline|--board-teacher-policy|--pvp-branches ROLLOUT_SIMULATIONS|--pvp-depth-forks DEEP_SIMULATIONS ROLLOUT_SIMULATIONS CONFIRM_SIMULATIONS|--pvp-attack-forks DEEP_SIMULATIONS ROLLOUT_SIMULATIONS DEFENDER.json] < games.jsonl";
        let pack = args.next().ok_or(REANALYZE)?;
        let seed = args
            .next()
            .ok_or(REANALYZE)?
            .parse()
            .map_err(|_| "Invalid seed")?;
        let simulations = args
            .next()
            .ok_or(REANALYZE)?
            .parse()
            .map_err(|_| "Invalid simulation budget")?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(REANALYZE)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(REANALYZE)?))?;
        let mut alternate_defender = None;
        let mode = match args.next().as_deref() {
            None => LabReanalysis::Visits,
            Some("--value-mobility") => LabReanalysis::ValueMobility {
                check_finish: false,
            },
            Some("--value-mobility-check") => LabReanalysis::ValueMobility { check_finish: true },
            Some("--opening-replies") => LabReanalysis::OpeningReplies,
            Some("--policy-inputs") => LabReanalysis::PolicyInputs { coverage: false },
            Some("--coverage-inputs") => LabReanalysis::PolicyInputs { coverage: true },
            Some("--spatial-policy") => LabReanalysis::SpatialPolicy { proof_plies: 5 },
            Some("--finish-time-samples") => LabReanalysis::FinishTimeSamples,
            Some("--reply-value") => LabReanalysis::ReplyValue { screen: false },
            Some("--reply-value-screen") => LabReanalysis::ReplyValue { screen: true },
            Some("--value-contact") => LabReanalysis::ValueContact,
            Some("--value-entities") => LabReanalysis::ValueEntities,
            Some("--value-geometry") => LabReanalysis::ValueGeometry,
            Some("--value-relations") => LabReanalysis::ValueRelations,
            Some("--pvp-value") => LabReanalysis::PvpValue,
            Some("--pvp-finish-proofs") => LabReanalysis::PvpFinishProofs,
            Some("--pvp-settlement-policy") => LabReanalysis::PvpSettlementPolicy,
            Some("--pvp-sustained-fire") => LabReanalysis::PvpSustainedFire,
            Some("--pvp-withdrawal-forks") => LabReanalysis::PvpWithdrawalForks {
                rollout: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
            },
            Some("--pvp-replay-decisions") => LabReanalysis::PvpReplayDecisions,
            Some("--raid-plan-replay") => LabReanalysis::RaidPlanReplay {
                rollout: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
                horizon: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
            },
            Some("--board-teacher") => LabReanalysis::BoardTeacher {
                solved: false,
                baseline: false,
            },
            Some("--board-teacher-solved") => LabReanalysis::BoardTeacher {
                solved: true,
                baseline: false,
            },
            Some("--board-teacher-baseline") => LabReanalysis::BoardTeacher {
                solved: false,
                baseline: true,
            },
            Some("--board-teacher-policy") => LabReanalysis::BoardTeacherPolicy,
            Some("--pvp-branches") => LabReanalysis::PvpBranches {
                rollout_simulations: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
            },
            Some("--pvp-depth-forks") => {
                let mut budget = || {
                    args.next()
                        .ok_or(REANALYZE)?
                        .parse::<usize>()
                        .map_err(|_| REANALYZE)
                };
                LabReanalysis::PvpDepthForks {
                    deep_simulations: budget()?,
                    rollout_simulations: budget()?,
                    confirm_simulations: budget()?,
                }
            }
            Some(flag @ ("--pvp-attack-forks" | "--pvp-attack-tactical-forks")) => {
                let deep_simulations = args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?;
                let rollout_simulations = args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?;
                let defender = args.next().ok_or(REANALYZE)?;
                alternate_defender = Some(LabSelfPlayValue::load(Path::new(&defender))?);
                LabReanalysis::PvpAttackForks {
                    deep_simulations,
                    rollout_simulations,
                    tactical: flag == "--pvp-attack-tactical-forks",
                }
            }
            Some("--value-forks") => LabReanalysis::ValueForks {
                rollout_simulations: args.next().map_or(Ok(simulations), |n| {
                    n.parse::<usize>().map_err(|_| REANALYZE)
                })?,
            },
            Some("--policy-branches") => LabReanalysis::PolicyBranches {
                shallow_simulations: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
                rollout_simulations: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
            },
            _ => return Err(REANALYZE.into()),
        };
        if args.next().is_some() {
            return Err(REANALYZE.into());
        }
        let scene = Scene::load(Path::new(&pack))?;
        return reanalyze_self_play(
            &scene,
            std::io::stdin().lock(),
            std::io::BufWriter::new(std::io::stdout().lock()),
            seed,
            simulations,
            (&value, &policy, alternate_defender.as_ref()),
            mode,
        );
    }
    if pack == "--self-play-position" {
        let pack = args.next().ok_or(USAGE)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(USAGE)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(USAGE)?))?;
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        return inspect_self_play_positions(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            &value,
            &policy,
        );
    }
    if pack == "--raid-star-self-play" {
        const HELP: &str = "Usage: ai_arena --raid-star-self-play PACK VALUE POLICY SIMULATIONS PLY_LIMIT SEED [--withdrawal-policy MODEL] [--continue-stalled] [--fast-budget N] < starts.jsonl";
        let directory = args.next().ok_or(HELP)?;
        let value = LabSelfPlayValue::load_self_play_seed(Path::new(&args.next().ok_or(HELP)?))?;
        let policy = LabSelfPlayPolicy::load_self_play_seed(Path::new(&args.next().ok_or(HELP)?))?;
        let budget = args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?;
        let limit = args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?;
        let seed = args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?;
        let mut withdrawal = None;
        let mut fast_budget = None;
        let mut continue_stalled = false;
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--fast-budget" if fast_budget.is_none() => {
                    fast_budget = Some(args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?);
                }
                "--withdrawal-policy" if withdrawal.is_none() => {
                    withdrawal = Some(args.next().ok_or(HELP)?)
                }
                "--continue-stalled" if !continue_stalled => continue_stalled = true,
                _ => return Err(HELP.into()),
            }
        }
        return warzone_app_client::battle::raid_star_training_schedule(
            &Scene::load(Path::new(&directory))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            warzone_app_client::battle::RaidTrainingSchedule {
                budget,
                limit,
                seed,
                withdrawal_path: withdrawal.as_deref().map(Path::new),
                continue_stalled,
                fast_budget,
            },
        );
    }
    if pack == "--raid-depths" {
        const RAID_DEPTHS: &str = "Usage: ai_arena --raid-depths PACK ATTACK_SIMULATIONS VALUE.json POLICY.json DEFENCE_SIMULATIONS... < starts.jsonl";
        let pack = args.next().ok_or(RAID_DEPTHS)?;
        let attack_budget = args
            .next()
            .ok_or(RAID_DEPTHS)?
            .parse()
            .map_err(|_| RAID_DEPTHS)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_DEPTHS)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_DEPTHS)?))?;
        let budgets = args
            .map(|arg| arg.parse().map_err(|_| RAID_DEPTHS))
            .collect::<Result<Vec<_>, _>>()?;
        return compare_raid_depths(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            attack_budget,
            &budgets,
        );
    }
    if matches!(
        pack.as_str(),
        "--raid-pattern-teacher"
            | "--raid-pattern-match"
            | "--raid-pattern-defender"
            | "--raid-pattern-audit"
            | "--raid-defence-tournament"
            | "--raid-defence-stress"
            | "--raid-opening-probe"
            | "--raid-on-policy-teacher"
            | "--raid-trajectory-value"
            | "--raid-native-hq-teacher"
            | "--raid-plan-policy-rollout"
            | "--raid-cross-check-teacher"
            | "--raid-outcome-features"
            | "--raid-relational-features"
            | "--raid-contact-features"
            | "--raid-plan-search"
            | "--raid-plan-search-with-control"
            | "--raid-adaptive-plans"
            | "--raid-adaptive-plans-with-control"
            | "--raid-plan-trace"
            | "--raid-siege-plans"
            | "--raid-siege-plans-with-control"
            | "--raid-siege-trace"
            | "--raid-siege-model"
            | "--raid-siege-model-with-control"
            | "--raid-siege-model-trace"
            | "--raid-siege-experiment"
            | "--raid-siege-experiment-with-control"
            | "--raid-siege-experiment-trace"
    ) {
        const USAGE: &str = "Usage: ai_arena --raid-pattern-teacher PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY DEPTH < variants.jsonl\n       ai_arena --raid-pattern-match|--raid-pattern-defender PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY CANDIDATE_VALUE CANDIDATE_POLICY < starts.jsonl\n       ai_arena --raid-defence-tournament PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY ENTRANTS.json [--archive-volley-test] < starts.jsonl\n       ai_arena --raid-defence-stress PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY ENTRANTS.json ATTACK_VALUE ATTACK_POLICY [--attack-budget N] [--attack-payout-search|--mine-attack-payouts|--attack-strategies] < starts.jsonl\n       ai_arena --raid-on-policy-teacher|--raid-cross-check-teacher|--raid-outcome-features|--raid-relational-features|--raid-contact-features PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl\n       ai_arena --raid-plan-search|--raid-plan-search-with-control PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl\n       ai_arena --raid-adaptive-plans|--raid-adaptive-plans-with-control|--raid-plan-trace PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl\n       ai_arena --raid-siege-plans|--raid-siege-plans-with-control|--raid-siege-trace PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl";
        let command = pack;
        let pack = args.next().ok_or(USAGE)?;
        let budget = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
        let limit = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
        let value_path = args.next().ok_or(USAGE)?;
        let policy_path = args.next().ok_or(USAGE)?;
        let value = LabSelfPlayValue::load(Path::new(&value_path))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&policy_path))?;
        let opponent = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(USAGE)?))?;
        let candidate;
        let lineup;
        let entrants;
        let stress_models;
        let goal_model;
        let student;
        let native;
        let native_opponent;
        let native_verifier;
        let mode = if command == "--raid-pattern-teacher" {
            let depth = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
            LabRaidControllerMode::PatternTeacher {
                opponent: &opponent,
                depth,
            }
        } else if command == "--raid-trajectory-value" {
            let matched = match args.next().as_deref() {
                None => false,
                Some("--matched") => true,
                _ => return Err("Usage: ai_arena --raid-trajectory-value PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY [--matched] < starts.jsonl".into()),
            };
            LabRaidControllerMode::TrajectoryValue {
                opponent: &opponent,
                matched,
            }
        } else if command == "--raid-native-hq-teacher" {
            const HELP: &str = "Usage: ai_arena --raid-native-hq-teacher PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY PLAN INDEPENDENT_VALUE INDEPENDENT_POLICY [--native-distillation [--verify-native-distillation | --stock-distillation-trajectory] | --objective-distillation | --exchange-distillation | --shortlist [--all-candidates [--contact-depth N]] | --tactical [--offers-only] [--compact-rollouts | --approach-probe | --first-percentage-star | --first-percentage-pressure | --archived-plans [--archived-coverage] | --early-pressure [--verify-route-pairs] | --precontact-plans [--verify-route-pairs] | --precontact-route-context] [--archive-search-settlement] [--decision-labels [--verify-prefix-improvements]] [--verify-volley-pairs] [--verify-with VALUE POLICY N [--verify-pursue-stars | --verify-search-settlement]]] [--independent-budget N] [--independent-prefix | --verifier-prefix | --recorded-prefix [--recorded-followup COMMANDS]] [--headquarters-proof | --course-replies 0..2] < starts.jsonl";
            let plan_path = args.next().ok_or(HELP)?;
            let mut native_model = load_native_siege(
                Path::new(&value_path),
                Path::new(&policy_path),
                Path::new(&plan_path),
            )?;
            native_opponent = (
                LabSelfPlayValue::load(Path::new(&args.next().ok_or(HELP)?))?,
                LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?,
            );
            let mut shortlist = false;
            let mut all_candidates = false;
            let mut contact_depth = None;
            let mut independent_prefix = false;
            let mut verifier_prefix = false;
            let mut recorded_prefix = false;
            let mut archived_plans = false;
            let mut archived_coverage = false;
            let mut recorded_followup = None;
            let mut verify_volley_pairs = false;
            let mut verify_route_pairs = false;
            let mut headquarters_proof = false;
            let mut course_replies = None;
            let mut independent_budget = None;
            let mut tactical = false;
            let mut compact_rollouts = false;
            let mut early_pressure = false;
            let mut offers_only = false;
            let mut approach_probe = false;
            let mut first_percentage_star = false;
            let mut first_percentage_pressure = false;
            let mut precontact_plans = false;
            let mut precontact_route_context = false;
            let mut native_distillation = false;
            let mut board_trajectory = false;
            let mut objective_distillation = false;
            let mut exchange_distillation = false;
            let mut verify_native_distillation = false;
            let mut stock_distillation_trajectory = false;
            let mut verifier = None;
            let mut verify_pursue_stars = false;
            let mut verify_search_settlement = false;
            let mut archive_search_settlement = false;
            let mut decision_labels = false;
            let mut verify_prefix_improvements = false;
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--shortlist" if !shortlist => shortlist = true,
                    "--tactical" if !tactical => tactical = true,
                    "--compact-rollouts" if !compact_rollouts => compact_rollouts = true,
                    "--early-pressure" if !early_pressure => early_pressure = true,
                    "--offers-only" if !offers_only => offers_only = true,
                    "--archived-plans" if !archived_plans => archived_plans = true,
                    "--archived-coverage" if !archived_coverage => archived_coverage = true,
                    "--approach-probe" if !approach_probe => approach_probe = true,
                    "--first-percentage-star" if !first_percentage_star => {
                        first_percentage_star = true
                    }
                    "--first-percentage-pressure" if !first_percentage_pressure => {
                        first_percentage_pressure = true
                    }
                    "--precontact-plans" if !precontact_plans => precontact_plans = true,
                    "--precontact-route-context" if !precontact_route_context => {
                        precontact_route_context = true
                    }
                    "--native-distillation" if !native_distillation => native_distillation = true,
                    "--board-trajectory" if !native_distillation => {
                        native_distillation = true;
                        board_trajectory = true;
                    }
                    "--objective-distillation" if !native_distillation => {
                        native_distillation = true;
                        objective_distillation = true;
                    }
                    "--exchange-distillation" if !native_distillation => {
                        native_distillation = true;
                        exchange_distillation = true;
                    }
                    "--verify-native-distillation" if !verify_native_distillation => {
                        verify_native_distillation = true
                    }
                    "--stock-distillation-trajectory" if !stock_distillation_trajectory => {
                        stock_distillation_trajectory = true
                    }
                    "--verify-pursue-stars" if !verify_pursue_stars => verify_pursue_stars = true,
                    "--verify-search-settlement" if !verify_search_settlement => {
                        verify_search_settlement = true
                    }
                    "--archive-search-settlement" if !archive_search_settlement => {
                        archive_search_settlement = true
                    }
                    "--decision-labels" if !decision_labels => decision_labels = true,
                    "--verify-prefix-improvements" if !verify_prefix_improvements => {
                        verify_prefix_improvements = true
                    }
                    "--all-candidates" if !all_candidates => all_candidates = true,
                    "--contact-depth" if contact_depth.is_none() => {
                        contact_depth = Some(args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?);
                    }
                    "--independent-prefix" if !independent_prefix => independent_prefix = true,
                    "--verifier-prefix" if !verifier_prefix => verifier_prefix = true,
                    "--recorded-prefix" if !recorded_prefix => recorded_prefix = true,
                    "--recorded-followup" if recorded_followup.is_none() => {
                        recorded_followup =
                            Some(args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?);
                    }
                    "--verify-volley-pairs" if !verify_volley_pairs => verify_volley_pairs = true,
                    "--verify-route-pairs" if !verify_route_pairs => verify_route_pairs = true,
                    "--headquarters-proof" if !headquarters_proof => headquarters_proof = true,
                    "--course-replies" if course_replies.is_none() => {
                        course_replies = Some(args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?);
                    }
                    "--independent-budget" if independent_budget.is_none() => {
                        independent_budget =
                            Some(args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?);
                    }
                    "--verify-with" if verifier.is_none() => {
                        verifier = Some((
                            LabSelfPlayValue::load(Path::new(&args.next().ok_or(HELP)?))?,
                            LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?,
                            args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?,
                        ));
                    }
                    _ => return Err(HELP.into()),
                }
            }
            let independent_budget = independent_budget.unwrap_or(budget);
            let windows = [
                compact_rollouts,
                early_pressure,
                approach_probe,
                first_percentage_star,
                first_percentage_pressure,
                precontact_plans,
                precontact_route_context,
            ]
            .into_iter()
            .filter(|&enabled| enabled)
            .count();
            if independent_budget == 0
                || decision_labels && (!tactical || native_distillation || precontact_route_context)
                || offers_only && (!tactical || verify_volley_pairs || verify_route_pairs)
                || verify_prefix_improvements
                    && !(decision_labels
                        && verifier_prefix
                        && (verify_volley_pairs || verify_route_pairs))
                || (verify_native_distillation || stock_distillation_trajectory)
                    && !native_distillation
                || verify_native_distillation && stock_distillation_trajectory
                || (objective_distillation || exchange_distillation || board_trajectory)
                    && (verify_native_distillation || stock_distillation_trajectory)
                || native_distillation
                    && (shortlist || tactical || headquarters_proof || course_replies.is_some())
                || all_candidates && !shortlist && !tactical
                || contact_depth.is_some_and(|depth| !all_candidates || depth < 96)
                || independent_prefix && contact_depth.is_none() && !tactical
                || recorded_prefix && (independent_prefix || !tactical)
                || archived_plans && (!recorded_prefix || windows != 0)
                || archived_coverage && (!archived_plans || !offers_only)
                || verifier_prefix
                    && (independent_prefix || recorded_prefix || !tactical || verifier.is_none())
                || recorded_followup.is_some_and(|count| !recorded_prefix || count == 0)
                || headquarters_proof && contact_depth.is_none()
                || course_replies.is_some_and(|replies| {
                    replies > 2 || contact_depth.is_none() || headquarters_proof
                })
                || tactical && (shortlist || contact_depth.is_some())
                || windows > 0 && !tactical
                || windows > 1
                || compact_rollouts && (archived_plans || headquarters_proof)
                || verifier
                    .as_ref()
                    .is_some_and(|(_, _, budget)| !tactical || *budget == 0)
                || (verify_pursue_stars || verify_search_settlement) && verifier.is_none()
                || verify_pursue_stars && verify_search_settlement
                || (archive_search_settlement || verify_volley_pairs) && !tactical
                || verify_route_pairs && !(precontact_plans || early_pressure)
                || precontact_route_context
                    && (recorded_prefix || verify_volley_pairs || verifier.is_some())
            {
                return Err(HELP.into());
            }
            if native_distillation {
                let model =
                    Arc::get_mut(&mut native_model).ok_or("Expected an unshared native model")?;
                if board_trajectory {
                    model.use_lab_analytical_plan(Some("pressure"))?;
                    model.set_lab_search_budget(24, Some(96))?;
                    model.record_lab_board_samples();
                } else if objective_distillation || exchange_distillation {
                    model.use_lab_analytical_plan(Some("pressure"))?;
                    model.set_lab_search_budget(24, Some(96))?;
                    if exchange_distillation {
                        model.record_lab_exchange_labels();
                    } else {
                        model.record_lab_objective_labels();
                    }
                } else {
                    model.use_lab_analytical_plan(None)?;
                    model.set_lab_search_budget(96, None)?;
                    model.record_lab_plan_samples(
                        verify_native_distillation,
                        stock_distillation_trajectory,
                    );
                }
            }
            native = native_model;
            native_verifier = verifier;
            LabRaidControllerMode::NativeHqTeacher {
                opponent: &opponent,
                defender: &native,
                independent: (&native_opponent.0, &native_opponent.1),
                verifier: native_verifier
                    .as_ref()
                    .map(|(value, policy, budget)| (value, policy, *budget)),
                verify_pursue_stars,
                verify_search_settlement,
                archive_search_settlement,
                shortlist,
                all_candidates: all_candidates || tactical,
                contact_depth,
                independent_budget,
                independent_prefix,
                verifier_prefix,
                recorded_prefix,
                archived_plans,
                archived_coverage,
                recorded_followup: recorded_followup.unwrap_or_default(),
                verify_volley_pairs,
                verify_route_pairs,
                headquarters_proof,
                course_replies,
                tactical,
                compact_rollouts,
                early_pressure,
                offers_only,
                approach_probe,
                first_percentage_star,
                first_percentage_pressure,
                precontact_plans,
                precontact_route_context,
                native_distillation,
                board_trajectory,
                decision_labels,
                verify_prefix_improvements,
            }
        } else if command == "--raid-plan-policy-rollout" {
            let path = args.next().ok_or("Usage: ai_arena --raid-plan-policy-rollout PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY STUDENT < starts.jsonl")?;
            student = LabRaidOutcomeModel::load(Path::new(&path))?;
            LabRaidControllerMode::PlanDistillation {
                opponent: &opponent,
                student: &student,
            }
        } else if matches!(
            command.as_str(),
            "--raid-on-policy-teacher"
                | "--raid-cross-check-teacher"
                | "--raid-outcome-features"
                | "--raid-relational-features"
                | "--raid-contact-features"
        ) {
            LabRaidControllerMode::OnPolicyTeacher {
                opponent: &opponent,
                job: match command.as_str() {
                    "--raid-cross-check-teacher" => LabRaidTeacherJob::CrossCheck,
                    "--raid-outcome-features" => LabRaidTeacherJob::GroundedFeatures,
                    "--raid-relational-features" => LabRaidTeacherJob::RelationalFeatures,
                    "--raid-contact-features" => LabRaidTeacherJob::ContactFeatures,
                    _ => LabRaidTeacherJob::Outcomes,
                },
            }
        } else if matches!(
            command.as_str(),
            "--raid-defence-tournament" | "--raid-defence-stress" | "--raid-opening-probe"
        ) {
            lineup = load_raid_tournament(Path::new(&args.next().ok_or(USAGE)?))?;
            entrants = lineup
                .iter()
                .map(|(name, defender)| {
                    (
                        name.as_str(),
                        match defender {
                            TournamentDefender::Rules => LabRaidDefender::Rules,
                            TournamentDefender::NativeRules => LabRaidDefender::NativeRules,
                            TournamentDefender::NativeSiege(model) => {
                                LabRaidDefender::NativeSiege(model)
                            }
                            TournamentDefender::Search => LabRaidDefender::Search,
                            TournamentDefender::Budgeted(simulations, model) => {
                                LabRaidDefender::Budgeted(*simulations, model.as_ref())
                            }
                            TournamentDefender::Plan(plan) => LabRaidDefender::Plan(*plan),
                            TournamentDefender::OutcomeModel(model, strategy) => {
                                LabRaidDefender::OutcomeRanker(model, *strategy)
                            }
                            TournamentDefender::EndgameTeacher => LabRaidDefender::EndgameTeacher,
                            TournamentDefender::ContactTeacher => LabRaidDefender::ContactTeacher,
                            TournamentDefender::MatchedTeacher => LabRaidDefender::MatchedTeacher,
                            TournamentDefender::MatchedTactics => LabRaidDefender::MatchedTactics,
                            TournamentDefender::MatchedPool(value, policy) => {
                                LabRaidDefender::MatchedPool(value, policy)
                            }
                            TournamentDefender::AnchoredTactics(value, policy) => {
                                LabRaidDefender::AnchoredTactics(value, policy)
                            }
                            TournamentDefender::CounterplayTeacher(value, policy) => {
                                LabRaidDefender::CounterplayTeacher(value, policy)
                            }
                            TournamentDefender::WideTeacher(value, policy, tactical_reply) => {
                                LabRaidDefender::WideTeacher(value, policy, *tactical_reply)
                            }
                            TournamentDefender::WideVetoTeacher {
                                value,
                                policy,
                                objectives,
                                focus,
                                one_change,
                                verify_first_contact,
                                review_new_phases,
                                precontact_plans,
                                opening_archive_veto,
                                guard_followups,
                            } => LabRaidDefender::WideVetoTeacher {
                                value,
                                policy,
                                objectives: *objectives,
                                focus: focus.as_ref(),
                                one_change: *one_change,
                                verify_first_contact: *verify_first_contact,
                                review_new_phases: *review_new_phases,
                                precontact_plans: *precontact_plans,
                                opening_archive_veto: opening_archive_veto.as_deref(),
                                guard_followups: *guard_followups,
                            },
                            TournamentDefender::ThreatTeacher(value, policy, follow_up) => {
                                LabRaidDefender::ThreatTeacher(value, policy, *follow_up)
                            }
                            TournamentDefender::SelectiveThreatTeacher(
                                value,
                                policy,
                                objectives,
                                focus,
                                verify_first,
                            ) => LabRaidDefender::SelectiveThreatTeacher(
                                value,
                                policy,
                                *objectives,
                                focus.as_ref(),
                                *verify_first,
                            ),
                            TournamentDefender::StudentPositionsTeacher(
                                value,
                                policy,
                                simulations,
                                student,
                            ) => LabRaidDefender::StudentPositionsTeacher(
                                value,
                                policy,
                                *simulations,
                                student.as_ref(),
                            ),
                            TournamentDefender::Weights(value, policy) => {
                                LabRaidDefender::Weights(value, policy)
                            }
                        },
                    )
                })
                .collect::<Vec<_>>();
            let mut payout_search_attack = false;
            let mut mine_attack_payouts = false;
            let mut attack_strategies = false;
            let mut goals = None;
            stress_models = if command == "--raid-defence-stress" {
                let value = args.next().ok_or("Missing stress attacker value model")?;
                let policy = args.next().ok_or("Missing stress attacker policy model")?;
                let mut stress_budget = None;
                while let Some(flag) = args.next() {
                    match flag.as_str() {
                        "--attack-budget" if stress_budget.is_none() => {
                            stress_budget = Some(
                                args.next()
                                    .and_then(|n| n.parse().ok())
                                    .filter(|&n| n > 0)
                                    .ok_or("The stress attack budget must be positive")?,
                            );
                        }
                        "--attack-payout-search" if !payout_search_attack => {
                            payout_search_attack = true
                        }
                        "--mine-attack-payouts" if !mine_attack_payouts => {
                            mine_attack_payouts = true
                        }
                        "--attack-strategies" if !attack_strategies => attack_strategies = true,
                        "--attack-goal-model" if goals.is_none() => {
                            let path = args
                                .next()
                                .ok_or("Missing learned attack goals checkpoint")?;
                            goals = Some(LabRaidGoalModel::load(Path::new(&path))?);
                        }
                        _ => return Err(USAGE.into()),
                    }
                }
                if [payout_search_attack, mine_attack_payouts, attack_strategies]
                    .into_iter()
                    .filter(|enabled| *enabled)
                    .count()
                    > 1
                {
                    return Err("Choose one attack payout experiment".into());
                }
                Some((
                    LabSelfPlayValue::load(Path::new(&value))?,
                    LabSelfPlayPolicy::load(Path::new(&policy))?,
                    stress_budget.unwrap_or(budget),
                ))
            } else {
                None
            };
            let archived_volley_test = if command == "--raid-defence-tournament" {
                match args.next().as_deref() {
                    None => false,
                    Some("--archive-volley-test") => true,
                    _ => return Err(USAGE.into()),
                }
            } else {
                false
            };
            if goals.is_some() && !attack_strategies {
                return Err("Learned attack goals require --attack-strategies".into());
            }
            goal_model = goals;
            LabRaidControllerMode::DefenceTournament {
                opponent: &opponent,
                goal_model: goal_model.as_ref(),
                entrants: &entrants,
                opening_probe: command == "--raid-opening-probe",
                stress_attacker: stress_models
                    .as_ref()
                    .map(|(value, policy, budget)| (value, policy, *budget)),
                payout_search_attack,
                mine_attack_payouts,
                attack_strategies,
                archived_volley_test,
            }
        } else if matches!(
            command.as_str(),
            "--raid-plan-search"
                | "--raid-plan-search-with-control"
                | "--raid-adaptive-plans"
                | "--raid-adaptive-plans-with-control"
                | "--raid-plan-trace"
                | "--raid-siege-plans"
                | "--raid-siege-plans-with-control"
                | "--raid-siege-trace"
                | "--raid-siege-model"
                | "--raid-siege-model-with-control"
                | "--raid-siege-model-trace"
                | "--raid-siege-experiment"
                | "--raid-siege-experiment-with-control"
                | "--raid-siege-experiment-trace"
        ) {
            LabRaidControllerMode::PlanSearch {
                opponent: &opponent,
                include_parent: command.ends_with("-with-control"),
                search_mode: if command.starts_with("--raid-siege-experiment") {
                    let name = args.next().ok_or("Expected siege experiment name")?;
                    RaidPlanSearchMode::SiegeExperiment(
                        RaidSiegeExperiment::parse(&name).ok_or("Unknown siege experiment")?,
                    )
                } else if command.starts_with("--raid-siege") {
                    RaidPlanSearchMode::Siege {
                        shortlist: command.starts_with("--raid-siege-model"),
                    }
                } else if command.starts_with("--raid-adaptive-plans")
                    || command == "--raid-plan-trace"
                {
                    RaidPlanSearchMode::Adaptive
                } else {
                    RaidPlanSearchMode::Fixed
                },
                trace: command.ends_with("-trace"),
            }
        } else {
            candidate = (
                LabSelfPlayValue::load(Path::new(&args.next().ok_or(USAGE)?))?,
                LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(USAGE)?))?,
            );
            LabRaidControllerMode::PatternMatch {
                opponent: &opponent,
                candidate: (&candidate.0, &candidate.1),
                include_parent: command == "--raid-pattern-match",
                audit: command == "--raid-pattern-audit",
            }
        };
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        return evaluate_raid_controller(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            mode,
            budget,
            limit,
        );
    }
    if matches!(
        pack.as_str(),
        "--raid-controller"
            | "--raid-plan-teacher"
            | "--raid-attack-audit"
            | "--raid-league"
            | "--raid-opponent-league"
            | "--raid-rules-benchmark"
    ) {
        const RAID_CONTROLLER: &str = "Usage: ai_arena --raid-controller PACK BUDGET PLY_LIMIT VALUE POLICY [CANDIDATE_VALUE] < starts.jsonl
       ai_arena --raid-attack-audit PACK BUDGET PLY_LIMIT VALUE POLICY CANDIDATE_VALUE < starts.jsonl
       ai_arena --raid-opponent-league PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl
       ai_arena --raid-rules-benchmark PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl
       ai_arena --raid-league PACK BUDGET PLY_LIMIT PARENT_VALUE PARENT_POLICY GEN001_VALUE GEN001_POLICY [CANDIDATE_VALUE] < starts.jsonl";
        let command = pack;
        let pack = args.next().ok_or(RAID_CONTROLLER)?;
        let budget = args
            .next()
            .ok_or(RAID_CONTROLLER)?
            .parse()
            .map_err(|_| RAID_CONTROLLER)?;
        let limit = args
            .next()
            .ok_or(RAID_CONTROLLER)?
            .parse()
            .map_err(|_| RAID_CONTROLLER)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?;
        let reference = if command == "--raid-league" {
            let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?;
            let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?;
            Some((value, policy))
        } else {
            None
        };
        let opponent = if matches!(
            command.as_str(),
            "--raid-opponent-league" | "--raid-rules-benchmark"
        ) {
            Some(LabSelfPlayPolicy::load(Path::new(
                &args.next().ok_or(RAID_CONTROLLER)?,
            ))?)
        } else {
            None
        };
        let candidate = args
            .next()
            .map(|path| LabSelfPlayValue::load(Path::new(&path)))
            .transpose()?;
        if args.next().is_some() {
            return Err(RAID_CONTROLLER.into());
        }
        let mode = match (command.as_str(), candidate.as_ref(), reference.as_ref()) {
            ("--raid-league", candidate, Some((value, policy))) => LabRaidControllerMode::League {
                reference: (value, policy),
                candidate,
            },
            ("--raid-attack-audit", Some(candidate), _) => {
                LabRaidControllerMode::AttackAudit(candidate)
            }
            ("--raid-controller", Some(candidate), _) => LabRaidControllerMode::Compare(candidate),
            ("--raid-controller", None, _) => LabRaidControllerMode::Collect,
            ("--raid-plan-teacher", None, _) => LabRaidControllerMode::CollectCommitments,
            ("--raid-opponent-league" | "--raid-rules-benchmark", None, _) => {
                LabRaidControllerMode::OpponentLeague {
                    opponent: opponent.as_ref().unwrap(),
                    include_forecast: command == "--raid-opponent-league",
                }
            }
            _ => return Err(RAID_CONTROLLER.into()),
        };
        return evaluate_raid_controller(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            mode,
            budget,
            limit,
        );
    }
    if matches!(
        pack.as_str(),
        "--raid-attack-plans" | "--raid-attack-openings" | "--raid-attack-gate"
    ) {
        const RAID_PLANS: &str = "Usage: ai_arena --raid-attack-plans PACK VALUE.json POLICY.json [STUDENT_POLICY.json] < starts.jsonl\n       ai_arena --raid-attack-openings PACK VALUE.json POLICY.json < starts.jsonl\n       ai_arena --raid-attack-gate PACK VALUE.json POLICY.json GATE.json < starts.jsonl";
        let command = pack;
        let pack = args.next().ok_or(RAID_PLANS)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_PLANS)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_PLANS)?))?;
        let gate;
        let student;
        let mode = match command.as_str() {
            "--raid-attack-openings" => LabRaidAttackMode::Openings,
            "--raid-attack-gate" => {
                gate = LabRaidAttackGate::load(Path::new(&args.next().ok_or(RAID_PLANS)?))?;
                LabRaidAttackMode::Gate(&gate)
            }
            _ => match args.next() {
                Some(path) => {
                    student = LabSelfPlayPolicy::load(Path::new(&path))?;
                    LabRaidAttackMode::Student(&student)
                }
                None => LabRaidAttackMode::Teacher,
            },
        };
        if args.next().is_some() {
            return Err(RAID_PLANS.into());
        }
        return evaluate_raid_attack_plans(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            mode,
        );
    }
    if pack == "--raid-opening-features" {
        const OPENING: &str =
            "Usage: ai_arena --raid-opening-features PACK VALUE.json POLICY.json < starts.jsonl";
        let pack = args.next().ok_or(OPENING)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(OPENING)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(OPENING)?))?;
        if args.next().is_some() {
            return Err(OPENING.into());
        }
        return evaluate_raid_controller(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            LabRaidControllerMode::OpeningFeatures,
            1,
            2,
        );
    }
    if pack == "--raid-starts" {
        const RAID_STARTS: &str = "Usage: ai_arena --raid-starts PACK SIMULATIONS ATTACK_VALUE.json POLICY.json DEFENCE_VALUE.json... < starts.jsonl";
        let pack = args.next().ok_or(RAID_STARTS)?;
        let budget = args
            .next()
            .ok_or(RAID_STARTS)?
            .parse()
            .map_err(|_| RAID_STARTS)?;
        let attacker = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_STARTS)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_STARTS)?))?;
        let defenders = args
            .map(|path| LabSelfPlayValue::load(Path::new(&path)))
            .collect::<Result<Vec<_>, _>>()?;
        return evaluate_raid_starts(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&attacker, &policy),
            &defenders,
            budget,
        );
    }
    if matches!(
        pack.as_str(),
        "--raid-defence-labels"
            | "--raid-defence-forks"
            | "--raid-defence-hq"
            | "--raid-defence-replies"
            | "--raid-defence-timing"
            | "--raid-verified-replies"
            | "--raid-verified-outcomes"
            | "--raid-outcome-teacher"
            | "--raid-outcome-teacher-fast"
            | "--raid-tactical-outcomes"
            | "--raid-plan-policy-labels"
            | "--raid-verified-plan-policy"
            | "--raid-verified-native-plan-policy"
            | "--raid-confirm-plan-policy"
            | "--raid-confirm-native-plan-policy"
            | "--raid-hq-override-labels"
            | "--raid-plan-policy-timing"
            | "--raid-siege-teacher"
            | "--raid-action-parity"
            | "--raid-archived-attack"
            | "--raid-archived-attack-wide"
            | "--raid-archived-attack-wide-groups"
            | "--raid-defence-coverage"
            | "--raid-defence-plans"
    ) {
        const RAID_LABELS: &str = "Usage: ai_arena --raid-defence-labels|--raid-defence-forks|--raid-defence-hq|--raid-defence-replies|--raid-archived-attack PACK VALUE.json POLICY.json < positions.jsonl\n       ai_arena --raid-defence-plans PACK VALUE.json POLICY.json ATTACKER_VALUE.json ATTACKER_POLICY.json < positions.jsonl\n       ai_arena --raid-defence-coverage PACK VALUE.json POLICY.json [ATTACKER_VALUE.json ATTACKER_POLICY.json] < positions.jsonl\n       ai_arena --raid-verified-replies PACK VALUE.json POLICY.json [CANDIDATE_VALUE.json CANDIDATE_POLICY.json] < positions.jsonl\n       ai_arena --raid-verified-outcomes PACK VALUE.json POLICY.json ARCHIVED_ATTACK_POLICY.json < positions.jsonl\n       ai_arena --raid-defence-timing PACK VALUE.json POLICY.json OTHER_VALUE.json OTHER_POLICY.json < positions.jsonl";
        let mode = pack;
        let pack = args.next().ok_or(RAID_LABELS)?;
        let value_path = args.next().ok_or(RAID_LABELS)?;
        let policy_path = args.next().ok_or(RAID_LABELS)?;
        let value = LabSelfPlayValue::load(Path::new(&value_path))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&policy_path))?;
        let attacker_value;
        let attacker_policy;
        let archived_policy;
        let plan_policies;
        let student;
        let native;
        let mode = match mode.as_str() {
            "--raid-defence-hq" => LabRaidDefenceLabels::Headquarters,
            "--raid-defence-replies" => LabRaidDefenceLabels::Replies,
            "--raid-siege-teacher" => LabRaidDefenceLabels::SiegeTeacher,
            "--raid-plan-policy-labels" => LabRaidDefenceLabels::PlanPolicy,
            "--raid-verified-plan-policy" | "--raid-verified-native-plan-policy" => {
                const HELP: &str = "Usage: ai_arena --raid-verified-plan-policy PACK VALUE POLICY ARCHIVED_ATTACK_POLICY STUDENT < positions.jsonl";
                archived_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
                let path = args.next().ok_or(HELP)?;
                student = LabRaidOutcomeModel::load(Path::new(&path))?;
                native = mode
                    .contains("-native-")
                    .then(|| {
                        load_native_siege(
                            Path::new(&value_path),
                            Path::new(&policy_path),
                            Path::new(&path),
                        )
                    })
                    .transpose()?;
                LabRaidDefenceLabels::VerifiedPlanPolicy {
                    opponent: &archived_policy,
                    student: &student,
                    native: native.as_ref(),
                }
            }
            "--raid-confirm-plan-policy" | "--raid-confirm-native-plan-policy" => {
                const HELP: &str = "Usage: ai_arena --raid-confirm-plan-policy PACK VALUE POLICY ATTACKER_VALUE ATTACKER_POLICY STUDENT < positions.jsonl";
                attacker_value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(HELP)?))?;
                attacker_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
                let path = args.next().ok_or(HELP)?;
                student = LabRaidOutcomeModel::load(Path::new(&path))?;
                native = mode
                    .contains("-native-")
                    .then(|| {
                        load_native_siege(
                            Path::new(&value_path),
                            Path::new(&policy_path),
                            Path::new(&path),
                        )
                    })
                    .transpose()?;
                LabRaidDefenceLabels::ConfirmPlanPolicy {
                    attacker: (&attacker_value, &attacker_policy),
                    student: &student,
                    native: native.as_ref(),
                }
            }
            "--raid-hq-override-labels" => {
                const HELP: &str = "Usage: ai_arena --raid-hq-override-labels PACK VALUE POLICY ARCHIVED_ATTACK_POLICY THIRD_VALUE THIRD_POLICY PLAN < positions.jsonl";
                archived_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
                attacker_value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(HELP)?))?;
                attacker_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
                let path = args.next().ok_or(HELP)?;
                native = Some(load_native_siege(
                    Path::new(&value_path),
                    Path::new(&policy_path),
                    Path::new(&path),
                )?);
                LabRaidDefenceLabels::HeadquartersOverride {
                    opponent: &archived_policy,
                    third: (&attacker_value, &attacker_policy),
                    native: native.as_ref().expect("loaded the original native model"),
                }
            }
            "--raid-plan-policy-timing" => {
                const HELP: &str = "Usage: ai_arena --raid-plan-policy-timing PACK VALUE POLICY PLAN0 PLAN24 PLAN48 < positions.jsonl";
                let mut load = || LabRaidOutcomeModel::load(Path::new(&args.next().ok_or(HELP)?));
                plan_policies = [load()?, load()?, load()?];
                LabRaidDefenceLabels::PlanPolicyTiming(plan_policies.each_ref())
            }
            "--raid-defence-timing" => {
                attacker_value =
                    LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                attacker_policy =
                    LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                LabRaidDefenceLabels::Timing {
                    challenger: (&attacker_value, &attacker_policy),
                }
            }
            "--raid-verified-replies" => {
                let challenger = if let Some(path) = args.next() {
                    attacker_value = LabSelfPlayValue::load(Path::new(&path))?;
                    attacker_policy =
                        LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                    Some((&attacker_value, &attacker_policy))
                } else {
                    None
                };
                LabRaidDefenceLabels::VerifiedReplies { challenger }
            }
            "--raid-tactical-outcomes" => {
                const HELP: &str = "Usage: ai_arena --raid-tactical-outcomes PACK VALUE POLICY ARCHIVED_ATTACK_POLICY THIRD_VALUE THIRD_POLICY [--pressure] < positions.jsonl";
                archived_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
                attacker_value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(HELP)?))?;
                attacker_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
                let pressure = match args.next().as_deref() {
                    None => false,
                    Some("--pressure") if args.next().is_none() => true,
                    _ => return Err(HELP.into()),
                };
                LabRaidDefenceLabels::TacticalOutcomes {
                    opponent: &archived_policy,
                    alternate: (&attacker_value, &attacker_policy),
                    pressure,
                }
            }
            "--raid-verified-outcomes"
            | "--raid-outcome-teacher"
            | "--raid-outcome-teacher-fast" => {
                attacker_policy =
                    LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                if mode != "--raid-verified-outcomes" {
                    LabRaidDefenceLabels::OutcomeTeacher {
                        opponent: &attacker_policy,
                        fast: mode == "--raid-outcome-teacher-fast",
                    }
                } else {
                    LabRaidDefenceLabels::VerifiedOutcomes {
                        opponent: &attacker_policy,
                    }
                }
            }
            "--raid-action-parity" => LabRaidDefenceLabels::ActionParity,
            "--raid-archived-attack"
            | "--raid-archived-attack-wide"
            | "--raid-archived-attack-wide-groups" => LabRaidDefenceLabels::ArchivedAttack {
                wide: mode != "--raid-archived-attack",
                groups: mode == "--raid-archived-attack-wide-groups",
            },
            "--raid-defence-coverage" => {
                let reference = if let Some(path) = args.next() {
                    attacker_value = LabSelfPlayValue::load(Path::new(&path))?;
                    attacker_policy =
                        LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                    Some((&attacker_value, &attacker_policy))
                } else {
                    None
                };
                LabRaidDefenceLabels::Coverage { reference }
            }
            "--raid-defence-forks" => LabRaidDefenceLabels::TacticalForks,
            "--raid-defence-plans" => {
                attacker_value =
                    LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                attacker_policy =
                    LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                LabRaidDefenceLabels::Plans {
                    attacker: (&attacker_value, &attacker_policy),
                }
            }
            _ => LabRaidDefenceLabels::Outcomes,
        };
        if args.next().is_some() {
            return Err(RAID_LABELS.into());
        }
        return export_raid_defence_labels(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            mode,
        );
    }
    if pack == "--self-play" {
        let pack = args.next().ok_or(USAGE)?;
        let battles = args
            .next()
            .ok_or(USAGE)?
            .parse()
            .map_err(|_| "Invalid battle count")?;
        let directory = PathBuf::from(args.next().ok_or(USAGE)?);
        let mut settings = LabSelfPlay {
            battles,
            start_at: 1,
            seed: 0,
            random_deployment: false,
            compact: false,
            policy_openings: false,
            simulations: 32,
            search_depth: None,
            opponent_depth: None,
            search_audit: false,
            short_refutations: false,
            alpha_beta_nodes: None,
            alpha_beta_width: 12,
            adaptive_simulations: None,
            tactical_root: false,
            finish_guard: false,
            defence_hybrid: false,
            policy_replies: false,
            verify_replies: false,
            solve_terminal: false,
            gumbel_actions: None,
            gumbel_interior: false,
            gumbel_noise: 0.,
            opponent_simulations: None,
            opponent_rules: false,
            opponent_checkpoint: None,
            candidate_checkpoint: None,
            value_model: None,
            opponent_value_model: None,
            policy_model: None,
            opponent_policy_model: None,
            suite: LabSuite::Curriculum,
            objective: LabObjective::Elimination,
            directory: &directory,
        };
        let mut value_model = None;
        let mut opponent_value_model = None;
        let mut policy_model = None;
        let mut opponent_policy_model = None;
        let mut opponent_checkpoint = None;
        let mut candidate_checkpoint = None;
        while let Some(flag) = args.next() {
            let mut number = || {
                args.next()
                    .ok_or_else(|| format!("Missing value for {flag}"))?
                    .parse()
                    .map_err(|_| format!("Invalid value for {flag}"))
            };
            match flag.as_str() {
                "--start-at" => settings.start_at = number()?,
                "--seed" => settings.seed = number()?,
                "--random-deployment" => settings.random_deployment = true,
                "--compact" => settings.compact = true,
                "--policy-openings" => settings.policy_openings = true,
                "--simulations" => settings.simulations = number()?,
                "--search-depth" => settings.search_depth = Some(number()?),
                "--opponent-depth" => settings.opponent_depth = Some(number()?),
                "--search-audit" => settings.search_audit = true,
                "--short-refutations" => settings.short_refutations = true,
                "--alpha-beta-nodes" => settings.alpha_beta_nodes = Some(number()?),
                "--alpha-beta-width" => settings.alpha_beta_width = number()?,
                "--adaptive-simulations" => settings.adaptive_simulations = Some(number()?),
                "--tactical-root" => settings.tactical_root = true,
                "--finish-guard" => settings.finish_guard = true,
                "--defence-hybrid" => settings.defence_hybrid = true,
                "--policy-replies" => settings.policy_replies = true,
                "--verify-replies" => settings.verify_replies = true,
                "--solve-terminal" => settings.solve_terminal = true,
                "--gumbel-actions" => settings.gumbel_actions = Some(number()?),
                "--gumbel-interior" => settings.gumbel_interior = true,
                "--gumbel-noise" => {
                    settings.gumbel_noise = args
                        .next()
                        .ok_or("Missing Gumbel noise scale")?
                        .parse()
                        .map_err(|_| "Invalid Gumbel noise scale")?;
                }
                "--opponent-rules" => settings.opponent_rules = true,
                "--candidate-checkpoint" => {
                    let path = args.next().ok_or("Missing candidate checkpoint path")?;
                    candidate_checkpoint = Some(Checkpoint::load(Path::new(&path))?);
                }
                "--opponent-checkpoint" => {
                    let path = args.next().ok_or("Missing opponent checkpoint path")?;
                    opponent_checkpoint = Some(Checkpoint::load(Path::new(&path))?);
                }
                "--value-model" => {
                    let path = args
                        .next()
                        .ok_or("Missing self-play value checkpoint path")?;
                    value_model = Some(LabSelfPlayValue::load(Path::new(&path))?);
                }
                "--policy-model" => {
                    let path = args
                        .next()
                        .ok_or("Missing self-play policy checkpoint path")?;
                    policy_model = Some(LabSelfPlayPolicy::load(Path::new(&path))?);
                }
                "--opponent-policy-model" => {
                    let path = args
                        .next()
                        .ok_or("Missing opponent policy checkpoint path")?;
                    opponent_policy_model = Some(LabSelfPlayPolicy::load(Path::new(&path))?);
                }
                "--opponent-value-model" => {
                    let path = args
                        .next()
                        .ok_or("Missing opponent value checkpoint path")?;
                    opponent_value_model = Some(LabSelfPlayValue::load(Path::new(&path))?);
                }
                "--opponent-simulations" => settings.opponent_simulations = Some(number()?),
                "--objective" => {
                    settings.objective =
                        args.next().ok_or("Missing self-play objective")?.parse()?;
                }
                "--suite" => {
                    settings.suite = match args.next().as_deref() {
                        Some("curriculum") => LabSuite::Curriculum,
                        Some("expanded") => LabSuite::Expanded,
                        Some("matchups") => LabSuite::Matchups,
                        Some("mixed") => LabSuite::Mixed,
                        Some("varied") => LabSuite::Varied,
                        Some("arena") => LabSuite::Arena,
                        Some("arena_mixed") => LabSuite::ArenaMixed,
                        Some("dense") => LabSuite::Dense,
                        Some("garrison") => LabSuite::Garrison,
                        Some("full_garrison") => LabSuite::FullGarrison,
                        Some("validation") => LabSuite::Validation,
                        Some("blind") => LabSuite::Blind,
                        _ => {
                            return Err(
                                "Choose curriculum, expanded, matchups, varied, validation, blind, mixed, arena, arena_mixed, dense, garrison or full_garrison for self-play"
                                    .into(),
                            );
                        }
                    }
                }
                _ => return Err(format!("Unknown self-play option {flag}")),
            }
        }
        let scene = Scene::load(Path::new(&pack))?;
        settings.value_model = value_model.as_ref();
        settings.opponent_value_model = opponent_value_model.as_ref();
        settings.policy_model = policy_model.as_ref();
        settings.opponent_policy_model = opponent_policy_model.as_ref();
        settings.opponent_checkpoint = opponent_checkpoint.as_ref();
        settings.candidate_checkpoint = candidate_checkpoint.as_ref();
        println!("{:#}", run_lab_self_play(&scene, settings)?);
        return Ok(());
    }
    if pack == "--position" {
        let pack = args.next().ok_or(USAGE)?;
        let playtest = args.next().ok_or(USAGE)?;
        let turn = args
            .next()
            .ok_or(USAGE)?
            .parse()
            .map_err(|_| "Invalid turn number")?;
        let mut checkpoint = None;
        let mut rollout = 0usize;
        let mut recorded_reply = false;
        while let Some(value) = args.next() {
            if value == "--rollout" {
                rollout = args
                    .next()
                    .ok_or("Missing rollout length")?
                    .parse()
                    .map_err(|_| "Invalid rollout length")?;
            } else if value == "--recorded-reply" {
                recorded_reply = true;
            } else if checkpoint.is_none() && !value.starts_with("--") {
                checkpoint = Some(Checkpoint::load(Path::new(&value))?);
            } else {
                return Err(USAGE.into());
            }
        }
        let scene = Scene::load(Path::new(&pack))?;
        let report = inspect_lab_position(
            &scene,
            Path::new(&playtest),
            turn,
            checkpoint.as_ref(),
            rollout,
            recorded_reply,
        )?;
        println!("{report:#}");
        return Ok(());
    }
    let matches = args
        .next()
        .ok_or(USAGE)?
        .parse()
        .map_err(|_| "Invalid battle count")?;
    let mut suite = LabSuite::Legacy;
    let mut objective = LabObjective::Headquarters;
    let mut branches = None;
    let mut dataset = None;
    let mut results = None;
    let mut sample_outcomes = false;
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--suite" => {
                suite = match args.next().as_deref() {
                    Some("legacy") => LabSuite::Legacy,
                    Some("train") => LabSuite::Train,
                    Some("curriculum") => LabSuite::Curriculum,
                    Some("validation") => LabSuite::Validation,
                    Some("pressure") => LabSuite::Pressure,
                    Some("blind") => LabSuite::Blind,
                    Some("stress") => LabSuite::Stress,
                    _ => {
                        return Err(
                            "Choose legacy, train, curriculum, validation, pressure, blind or stress for --suite"
                                .into(),
                        );
                    }
                };
            }
            "--dataset" => {
                dataset = Some(PathBuf::from(args.next().ok_or("Missing dataset path")?))
            }
            "--results" => {
                results = Some(PathBuf::from(args.next().ok_or("Missing results path")?))
            }
            "--sample-outcomes" => sample_outcomes = true,
            "--branches" => {
                branches = Some(
                    args.next()
                        .ok_or("Missing search branch count")?
                        .parse()
                        .map_err(|_| "Invalid search branch count")?,
                );
            }
            "--objective" => {
                objective = args.next().ok_or("Missing battle objective")?.parse()?;
            }
            value if value.starts_with("--") => return Err(format!("Unknown option {value}")),
            _ if positional.len() < 2 => positional.push(arg),
            _ => return Err(USAGE.into()),
        }
    }
    let mut checkpoint = positional
        .first()
        .filter(|name| name.as_str() != "baseline")
        .map(|path| Checkpoint::load(Path::new(path)))
        .transpose()?;
    if let Some(limit) = branches {
        checkpoint
            .as_mut()
            .ok_or("--branches requires a checkpoint")?
            .set_branch_limit(limit)?;
    }
    let replay_dir = positional.get(1).map(Path::new);
    if sample_outcomes && dataset.is_none() {
        return Err("--sample-outcomes requires --dataset".into());
    }
    let scene = Scene::load(Path::new(&pack))?;
    let report = benchmark_lab(
        &scene,
        matches,
        checkpoint.as_ref(),
        suite,
        objective,
        LabExports {
            replays: replay_dir,
            dataset: dataset.as_deref(),
            results: results.as_deref(),
            sample_outcomes,
        },
    )?;
    println!("{report:#}");
    Ok(())
}
