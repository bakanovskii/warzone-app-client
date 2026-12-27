const RAID_PLAN_FIELDS: usize = 2 * RAID_OBJECTIVE_FIELDS + 18;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RaidIntent {
    Search,
    Building,
    Intercept,
    Garrison,
    Finish,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct RaidPlanMemory {
    // Match-local repeat counts. Keep PUCT's physical position key separate.
    #[serde(skip)]
    controller_visits: BTreeMap<RaidPositionKey, u8>,
    attack: RaidAttackPlan,
    #[serde(default, skip_serializing_if = "RaidAttackHistory::is_empty")]
    attack_history: RaidAttackHistory,
    intercept: Option<usize>,
    #[serde(default)]
    intercept_steps: u8,
    garrison: SelfPlayPlanner,
}

#[derive(Clone, Copy)]
struct RaidOption {
    edge: usize,
    intent: RaidIntent,
    target: Option<usize>,
    turns: usize,
    priority: f64,
}

impl RaidOption {
    fn new(edge: usize, intent: RaidIntent) -> Self {
        Self {
            edge,
            intent,
            target: None,
            turns: 0,
            priority: 0.,
        }
    }

    fn commit(self, memory: &mut RaidPlanMemory, side: SelfPlaySide) {
        match side {
            SelfPlaySide::Attack => memory.attack.target = self.target,
            SelfPlaySide::Defence => {
                memory.intercept_steps = match self.target {
                    Some(target) if memory.intercept == Some(target) => {
                        memory.intercept_steps.saturating_sub(1)
                    }
                    Some(_) => 2,
                    None => 0,
                };
                memory.intercept = self.target;
            }
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidPlanHead {
    hidden: Vec<SelfPlayPolicyNeuron>,
    bias: f64,
    #[serde(default)]
    commitment: bool,
    #[serde(default)]
    defence_commitment: bool,
}

impl RaidPlanHead {
    fn valid(&self) -> bool {
        self.bias.is_finite()
            && (1..=128).contains(&self.hidden.len())
            && self.hidden.iter().all(|n| {
                n.weights.len() == RAID_PLAN_FIELDS
                    && n.weights
                        .iter()
                        .chain([&n.bias, &n.output])
                        .all(|w| w.is_finite() && w.abs() <= 1_000.)
            })
    }

    fn predict(&self, inputs: &[f32]) -> f64 {
        self_play_logit(&self.hidden, inputs) + self.bias
    }
}

fn raid_intercept(
    board: &Battle,
    edges: &[SelfPlayEdge],
    retained: Option<usize>,
) -> Option<RaidOption> {
    raid_intercept_for(board, edges, retained, None)
}

fn raid_intercept_for(
    board: &Battle,
    edges: &[SelfPlayEdge],
    retained: Option<usize>,
    only_target: Option<usize>,
) -> Option<RaidOption> {
    let own = board.own();
    let objectives: Vec<_> = board
        .units
        .iter()
        .filter(|u| u.hp > 0 && !u.damaged && u.player_target() && crate::pvp::eligible(u))
        .collect();
    let threats: Vec<_> = own
        .iter()
        .filter_map(|&i| {
            if only_target.is_some_and(|target| i != target) {
                return None;
            }
            let raider = &board.units[i];
            let urgency = objectives
                .iter()
                .map(|u| {
                    let gap = raider.attack_gap(raider.distance_to(u));
                    let weight = if u.id == 1000 { 2. } else { 1. };
                    weight / (1. + f64::from(gap))
                })
                .fold(0., f64::max);
            (raider.attack > 0 && urgency > 0.).then_some((i, urgency))
        })
        .collect();
    edges
        .iter()
        .enumerate()
        .filter_map(|(edge, action)| {
            let SelfPlayAction::Move { actor, cell } = action.action else {
                return None;
            };
            let guard = &board.units[actor];
            let incoming: i32 = own
                .iter()
                .map(|&i| &board.units[i])
                .filter(|u| u.direct_fire_at(cheb(u.cell(), cell)))
                .map(|u| u.damage_to(guard).max(0))
                .sum();
            if guard.attack <= 0 || incoming >= guard.hp {
                return None;
            }
            threats
                .iter()
                .filter_map(|&(target, urgency)| {
                    let raider = &board.units[target];
                    let gap = guard.attack_gap(guard.distance_to(raider));
                    let next_gap = guard.attack_gap(raider.distance_from(cell));
                    if next_gap >= gap || guard.damage_to(raider) <= 0 {
                        return None;
                    }
                    let turns = (next_gap + guard.speed.max(1) - 1) / guard.speed.max(1);
                    let priority = urgency
                        * if retained == Some(target) { 1.25 } else { 1. }
                        * f64::from(guard.damage_to(raider))
                        / f64::from(raider.hp)
                        / (1. + f64::from(turns) + f64::from(incoming) / f64::from(guard.hp));
                    Some(RaidOption {
                        edge,
                        intent: RaidIntent::Intercept,
                        target: Some(target),
                        turns: turns as usize,
                        priority,
                    })
                })
                .max_by(|a, b| a.priority.total_cmp(&b.priority))
        })
        .max_by(|a, b| a.priority.total_cmp(&b.priority))
}

fn raid_commitment_options(
    config: &Config,
    board: &Battle,
    edges: &[SelfPlayEdge],
    baseline: usize,
    memory: &mut RaidAttackPlan,
    revisited: bool,
) -> Result<Vec<RaidOption>, String> {
    let locate = |action| edges.iter().position(|edge| edge.action == action);
    let score = board.pvp_score().ok_or("Missing raid score")?;
    let side = SelfPlaySide::Attack;
    memory.observe(board);
    let proposals = memory.proposals(config, board, edges, board.own(), score);
    let mut teacher = memory.clone();
    let reference = teacher.choose_from(config, board, edges, baseline, score, &proposals)?;
    let finish =
        locate(SelfPlayAction::Finish).map(|edge| RaidOption::new(edge, RaidIntent::Finish));
    if finish.is_some_and(|exit| exit.edge == reference) {
        return Ok(vec![finish.unwrap()]);
    }

    let route = |edge, proposal: &RaidAttackProposal| RaidOption {
        edge,
        intent: RaidIntent::Building,
        target: Some(proposal.target),
        turns: proposal.turns,
        priority: proposal.priority,
    };
    let default = proposals
        .iter()
        .find(|proposal| {
            proposal.action == edges[reference].action && teacher.target == Some(proposal.target)
        })
        .map_or_else(
            || RaidOption::new(reference, RaidIntent::Search),
            |proposal| route(reference, proposal),
        );

    let mut after = board.clone();
    self_play_apply(config, &mut after, side, edges[reference].action)?;
    if let Some(exit) = finish
        && pvp_guarded_action(config, board, side, edges[reference].action)?
            == SelfPlayAction::Finish
    {
        return Ok(vec![exit]);
    }
    if self_play_terminal(&after) == Some(1.)
        || after
            .pvp_score()
            .is_some_and(|next| next.stars > score.stars)
    {
        return Ok(vec![default]);
    }
    if let Some(exit) = finish.filter(|_| revisited) {
        return Ok(vec![exit]);
    }

    // The ranker can pick a different goal at a planning decision. An existing
    // safe route takes precedence over that decision, including after a shot.
    if let SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } =
        edges[reference].action
        && board.units[target].kind == "unit"
        && after.units[target].hp <= 0
    {
        return Ok(vec![RaidOption {
            target: memory.target,
            ..default
        }]);
    }

    let mut options = vec![default];
    let mut reference_cost = None;
    for proposal in &proposals {
        let retained = memory.target == Some(proposal.target);
        if !retained
            && (options.len() >= 3 || options.iter().any(|o| o.target == Some(proposal.target)))
        {
            continue;
        }
        let edge = locate(proposal.action).ok_or("Raid route has no legal first step")?;
        if edge != reference {
            let mut projected = board.clone();
            self_play_apply(config, &mut projected, side, proposal.action)?;
            let comparison =
                *reference_cost.get_or_insert_with(|| raid_reply_cost(config, board, &after));
            let cost = raid_reply_cost(config, board, &projected);
            if cost > comparison + 0.05
                || finish.is_some()
                    && pvp_guarded_action(config, board, side, proposal.action)?
                        == SelfPlayAction::Finish
            {
                continue;
            }
        }
        let option = route(edge, proposal);
        if retained {
            return Ok(vec![option]);
        }
        if !options.iter().any(|existing| existing.edge == edge) {
            options.push(option);
        }
    }

    if options
        .iter()
        .any(|option| option.intent == RaidIntent::Building)
    {
        // Withdrawal sets the result. The native planner owns that decision;
        // the ranker chooses among reachable goals.
        options.retain(|option| option.intent == RaidIntent::Building);
    }
    Ok(options)
}

fn raid_defence_options(
    config: &Config,
    board: &Battle,
    edges: &[SelfPlayEdge],
    baseline: usize,
    memory: &mut RaidPlanMemory,
    commitment: bool,
) -> Result<Vec<RaidOption>, String> {
    let mut options = vec![RaidOption::new(baseline, RaidIntent::Search)];
    if commitment && let Some(target) = memory.intercept.filter(|_| memory.intercept_steps > 0) {
        // A shot or charge already offered by search can interrupt an interception.
        if matches!(
            edges[baseline].action,
            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
        ) {
            return Ok(options);
        }
        if let Some(intercept) = raid_intercept(board, edges, Some(target))
            .filter(|option| option.target == Some(target))
        {
            return Ok(vec![intercept]);
        }
    }
    let mut preview = board.clone();
    if let Some(pvp) = &board.pvp {
        for uid in &pvp.attackers {
            if !memory.garrison.known.contains(uid) {
                memory.garrison.known.push(uid.clone());
            }
        }
    }
    let action = memory
        .garrison
        .play(config, &mut preview, SelfPlaySide::Defence, None)?;
    if let Some(edge) = edges.iter().position(|edge| edge.action == action) {
        let rule = RaidOption::new(edge, RaidIntent::Garrison);
        if edge == baseline {
            options[0] = rule;
        } else {
            options.push(rule);
        }
    }
    if let Some(intercept) = raid_intercept(board, edges, memory.intercept) {
        if let Some(known) = options
            .iter_mut()
            .find(|known| known.edge == intercept.edge)
        {
            if known.intent == RaidIntent::Search {
                *known = intercept;
            }
        } else {
            options.push(intercept);
        }
    }
    Ok(options)
}

fn raid_plan_features(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    option: RaidOption,
    edge: &SelfPlayEdge,
    memory: &RaidPlanMemory,
) -> Result<(Vec<f32>, Option<RaidPayout>), String> {
    let mut after = board.clone();
    self_play_apply(config, &mut after, side, edge.action)?;
    let (our, their) = self_play_sides(board, side);
    let loss = |units: &[usize]| {
        units
            .iter()
            .map(|&i| (board.units[i].hp - after.units[i].hp.max(0)).max(0))
            .sum::<i32>()
            .min(32) as f32
            / 32.
    };
    let retained = match side {
        SelfPlaySide::Attack => memory.attack.target,
        SelfPlaySide::Defence => memory.intercept,
    };
    let mut inputs = Vec::with_capacity(RAID_PLAN_FIELDS);
    inputs.extend(raid_objective_inputs(config, board, side).map(|x| x as f32));
    inputs.extend(raid_objective_inputs(config, &after, side.other()).map(|x| x as f32));
    inputs.extend([
        f32::from(option.intent == RaidIntent::Search),
        f32::from(option.intent == RaidIntent::Building),
        f32::from(option.intent == RaidIntent::Intercept),
        f32::from(option.intent == RaidIntent::Garrison),
        f32::from(option.intent == RaidIntent::Finish),
        f32::from(matches!(edge.action, SelfPlayAction::Hold)),
        f32::from(matches!(
            edge.action,
            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
        )),
        f32::from(option.target.is_some() && option.target == retained),
        option
            .target
            .map_or(0., |i| f32::from(board.units[i].id == 1000)),
        option.turns.min(16) as f32 / 16.,
        option.priority.clamp(0., 2.) as f32 / 2.,
        loss(&our),
        loss(&their),
        our.len().min(12) as f32 / 12.,
        their.len().min(12) as f32 / 12.,
        edge.prior as f32,
        if edge.visits > 0 {
            (edge.total / edge.visits as f64) as f32
        } else {
            0.
        },
        f32::from(self_play_terminal(&after).is_some()),
    ]);
    Ok((inputs, raid_official_payout(config, &after)))
}

fn raid_rank_options(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    edges: &[SelfPlayEdge],
    options: &[RaidOption],
    memory: &RaidPlanMemory,
    head: &RaidPlanHead,
) -> Result<RaidOption, String> {
    let mut best = None::<(f64, RaidOption)>;
    for &option in options {
        let (inputs, payout) =
            raid_plan_features(config, board, side, option, &edges[option.edge], memory)?;
        let score = if let Some(payout) = payout {
            raid_search_payout(config, board, payout) * side.sign()
        } else {
            head.predict(&inputs).clamp(-1., 1.)
        };
        if best.is_none_or(|(previous, _)| score > previous) {
            best = Some((score, option));
        }
    }
    Ok(best
        .expect("A raid option list contains a native reference action")
        .1)
}

#[derive(Clone, Copy)]
struct RaidWideTeacher<'a> {
    attacker: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    verification: RaidAttackVerification<'a>,
    verify_first_contact: bool,
    one_change: bool,
    review_new_phases: bool,
    precontact_plans: bool,
    opening_archive_veto: Option<&'a LabSelfPlayPolicy>,
    guard_followups: bool,
}

#[derive(Clone, Copy)]
enum RaidTeacherDepth<'a> {
    Fast,
    Matched,
    MatchedTactics,
    MatchedPool(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    AnchoredTactics(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    Counterplay(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    Wide(RaidWideTeacher<'a>),
    Threat(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy, bool),
    SelectiveThreat(
        &'a LabSelfPlayValue,
        &'a LabSelfPlayPolicy,
        RaidAttackVerification<'a>,
        bool,
    ),
    StudentPositions(
        &'a LabSelfPlayValue,
        &'a LabSelfPlayPolicy,
        usize,
        Option<&'a LabRaidOutcomeModel>,
    ),
}

#[derive(Clone, Copy)]
enum RaidPilot<'a> {
    Search,
    Budgeted(usize, Option<&'a LabRaidOutcomeModel>),
    PlanSearch,
    AdaptivePlanSearch,
    SiegePlanSearch {
        shortlist: bool,
    },
    SiegeExperiment(RaidSiegeExperiment),
    OutcomeRanker(&'a LabRaidOutcomeModel, LabRaidOutcomeStrategy),
    EndgameTeacher(&'a LabSelfPlayPolicy),
    ContactTeacher(&'a LabSelfPlayPolicy, RaidTeacherDepth<'a>),
    Routes,
    TacticalRoutes {
        first_ply: usize,
    },
    RoutesValue(&'a LabSelfPlayValue),
    GreedyRoutes,
    Garrison,
    NativeDefence(Option<&'a std::sync::Arc<RaidSiegeModel>>),
    DefencePlan,
    ArchivedAttack(&'a LabSelfPlayPolicy),
    ArchiveHandoff {
        opening: &'a LabSelfPlayPolicy,
        continuation: &'a LabSelfPlayPolicy,
        opening_turns: usize,
    },
    ArchivedGroupedAttack(&'a LabSelfPlayPolicy, RaidVolleyPrior),
    ArchivedAttackSettlement(&'a LabSelfPlayPolicy),
    SwitchAttack {
        archive: &'a LabSelfPlayPolicy,
        first_ply: usize,
        routes_first: bool,
    },
    GreedyArchivedAttack(&'a LabSelfPlayPolicy),
    OpponentAware(&'a LabSelfPlayPolicy),
    Committed(Option<&'a RaidPlanHead>),
    Reference(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    FocusedAttack(
        &'a LabSelfPlayValue,
        &'a LabSelfPlayPolicy,
        &'a LabRaidAttackFocus,
        [f64; 5],
    ),
    StressAttack(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy, usize),
    StrategicAttack(
        &'a LabSelfPlayValue,
        &'a LabSelfPlayPolicy,
        usize,
        RaidAttackStrategy,
    ),
    StagedAttack {
        value: &'a LabSelfPlayValue,
        policy: &'a LabSelfPlayPolicy,
        budget: usize,
        opening: RaidAttackStrategy,
        pressure: RaidAttackStrategy,
    },
    LearnedGoalAttack(
        &'a LabSelfPlayValue,
        &'a LabSelfPlayPolicy,
        usize,
        &'a LabRaidGoalModel,
    ),
    PayoutSearchAttack(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy, usize),
    PursueStars(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy, usize, bool),
    Learned(&'a LabSelfPlayValue),
    CandidatePrefix {
        turns: usize,
        models: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    },
}

#[derive(Clone, Copy)]
enum RaidVolleyPrior {
    Mean,
    Sum,
}

// A stationary player shot fires every ally in range of the target. Choosing
// a different Hyena can change the order of the free moves, even when
// both shots deal the same damage. Keep the initiator in the group key.
fn raid_merge_stationary_volleys(
    board: &Battle,
    edges: &mut Vec<SelfPlayEdge>,
    mode: RaidVolleyPrior,
) -> usize {
    let ordered = board.maneuver_after_shot
        && board
            .units
            .iter()
            .filter(|u| u.own && u.hp > 0 && crate::balance::hyena(u.id))
            .nth(1)
            .is_some();
    let group = |actor: usize, target| {
        let first = (ordered && crate::balance::hyena(board.units[actor].id)).then_some(actor);
        (target, first)
    };
    let mut groups = BTreeMap::<_, (usize, f64, usize)>::new();
    for (index, edge) in edges.iter().enumerate() {
        if let SelfPlayAction::Shot { actor, target } = edge.action {
            let (best, sum, count) = groups.entry(group(actor, target)).or_insert((index, 0., 0));
            *sum += edge.prior;
            *count += 1;
            if edge.prior > edges[*best].prior {
                *best = index;
            }
        }
    }
    let removed = groups.values().map(|(_, _, count)| count - 1).sum();
    if removed == 0 {
        return 0;
    }
    let mut index = 0;
    edges.retain_mut(|edge| {
        let current = index;
        index += 1;
        let SelfPlayAction::Shot { actor, target } = edge.action else {
            return true;
        };
        let (best, sum, count) = groups[&group(actor, target)];
        if current != best {
            return false;
        }
        edge.prior = match mode {
            RaidVolleyPrior::Mean => sum / count as f64,
            RaidVolleyPrior::Sum => sum,
        };
        true
    });
    let total = edges.iter().map(|edge| edge.prior).sum::<f64>();
    for edge in edges {
        edge.prior /= total;
    }
    removed
}

impl<'a> RaidPilot<'a> {
    fn staged_attack(
        label: &str,
        value: &'a LabSelfPlayValue,
        policy: &'a LabSelfPlayPolicy,
        budget: usize,
    ) -> Option<Self> {
        use RaidAttackStrategy::{Buildings, Garrison, Headquarters};
        let (opening, pressure) = match label {
            "garrison_then_hq" => (Garrison, Headquarters),
            "hq_then_buildings" => (Headquarters, Buildings),
            "buildings_then_hq" => (Buildings, Headquarters),
            _ => return None,
        };
        Some(Self::StagedAttack {
            value,
            policy,
            budget,
            opening,
            pressure,
        })
    }

    fn attack_strategy(
        label: &str,
        value: &'a LabSelfPlayValue,
        policy: &'a LabSelfPlayPolicy,
        budget: usize,
    ) -> Option<Self> {
        RaidAttackStrategy::from_label(label)
            .map(|strategy| Self::StrategicAttack(value, policy, budget, strategy))
            .or_else(|| Self::staged_attack(label, value, policy, budget))
    }

    fn after_repetition(self) -> Option<Self> {
        let (value, policy, budget, next) = match self {
            Self::StressAttack(value, policy, budget)
            | Self::LearnedGoalAttack(value, policy, budget, _) => {
                (value, policy, budget, RaidAttackStrategy::Headquarters)
            }
            Self::StagedAttack {
                value,
                policy,
                budget,
                pressure,
                ..
            } => (value, policy, budget, pressure),
            Self::StrategicAttack(value, policy, budget, strategy) => {
                let next = match strategy {
                    RaidAttackStrategy::Headquarters => RaidAttackStrategy::Buildings,
                    RaidAttackStrategy::Buildings => RaidAttackStrategy::Garrison,
                    RaidAttackStrategy::Garrison => RaidAttackStrategy::Headquarters,
                };
                (value, policy, budget, next)
            }
            _ => return None,
        };
        Some(Self::StrategicAttack(value, policy, budget, next))
    }

    fn for_plan(mode: RaidPlanSearchMode, value: &LabSelfPlayValue) -> Result<Self, String> {
        Ok(match mode {
            RaidPlanSearchMode::Fixed => Self::PlanSearch,
            RaidPlanSearchMode::Adaptive => Self::AdaptivePlanSearch,
            RaidPlanSearchMode::SiegeExperiment(experiment) => Self::SiegeExperiment(experiment),
            RaidPlanSearchMode::Siege { shortlist } => {
                if shortlist && value.pvp_siege_head.is_none() {
                    return Err("The siege comparison needs a trained pvp_siege_head".into());
                }
                Self::SiegePlanSearch { shortlist }
            }
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Search => "puct",
            Self::Budgeted(_, None) => "budgeted_puct",
            Self::Budgeted(_, Some(_)) => "plan_policy",
            Self::NativeDefence(None) => "native_rules",
            Self::NativeDefence(Some(_)) => "native_siege",
            Self::PlanSearch => "plan_search",
            Self::AdaptivePlanSearch => "adaptive_plan_search",
            Self::SiegePlanSearch { shortlist: false } => "siege_plan_search",
            Self::SiegePlanSearch { shortlist: true } => "siege_with_model",
            Self::SiegeExperiment(experiment) => experiment.label(),
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::Propose) => "outcome_proposal",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::Rerank) => "outcome_rerank",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::RefinePosition) => "outcome_position",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::VerifyProposal) => "outcome_verified",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::ContactPolicy) => "outcome_contact",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::GuardedContactPolicy) => {
                "outcome_guarded_contact"
            }
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::GuardedExchangePolicy) => {
                "outcome_guarded_exchange"
            }
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::TacticalPolicy) => "outcome_tactical",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::GuardedTacticalPolicy) => {
                "outcome_guarded_tactical"
            }
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::SelectiveTacticalPolicy) => {
                "outcome_selective_tactical"
            }
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::PressureTacticalPolicy) => {
                "outcome_pressure_tactical"
            }
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::WideTacticalPolicy) => {
                "outcome_wide_tactical"
            }
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::GuardedWideTacticalPolicy) => {
                "outcome_guarded_wide_tactical"
            }
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::ThreatTacticalPolicy) => {
                "outcome_threat_tactical"
            }
            Self::EndgameTeacher(_) => "endgame_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::Fast) => "contact_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::Matched) => "matched_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::MatchedTactics) => "matched_tactics",
            Self::ContactTeacher(_, RaidTeacherDepth::MatchedPool(..)) => "matched_pool",
            Self::ContactTeacher(_, RaidTeacherDepth::AnchoredTactics(..)) => "anchored_tactics",
            Self::ContactTeacher(_, RaidTeacherDepth::Counterplay(..)) => "counterplay_teacher",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    verification: RaidAttackVerification::Tactical,
                    ..
                }),
            ) => "wide_adaptive_teacher",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    guard_followups: true,
                    ..
                }),
            ) => "wide_precontact_guarded_followups",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    opening_archive_veto: Some(_),
                    ..
                }),
            ) => "wide_precontact_archive_veto",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    precontact_plans: true,
                    ..
                }),
            ) => "wide_precontact_plans",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    review_new_phases: true,
                    ..
                }),
            ) => "wide_veto_new_phases",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    verify_first_contact: true,
                    ..
                }),
            ) => "wide_veto_first_contact",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    one_change: true,
                    verification: RaidAttackVerification::TacticalVeto,
                    ..
                }),
            ) => "wide_veto_one_change",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    verification: RaidAttackVerification::TacticalVeto,
                    ..
                }),
            ) => "wide_veto_teacher",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    verification: RaidAttackVerification::ObjectiveVeto,
                    ..
                }),
            ) => "wide_objective_teacher",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::Wide(RaidWideTeacher {
                    verification: RaidAttackVerification::FocusVeto(_),
                    ..
                }),
            ) => "wide_focus_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::Wide(..)) => "wide_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::Threat(.., true)) => "threat_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::Threat(.., false)) => "threat_once_teacher",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::SelectiveThreat(_, _, RaidAttackVerification::ObjectiveVeto, _),
            ) => "selective_objective_teacher",
            Self::ContactTeacher(
                _,
                RaidTeacherDepth::SelectiveThreat(_, _, RaidAttackVerification::FocusVeto(_), _),
            ) => "selective_focus_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::SelectiveThreat(..)) => {
                "selective_threat_teacher"
            }
            Self::ContactTeacher(_, RaidTeacherDepth::StudentPositions(..)) => {
                "student_positions_teacher"
            }
            Self::Routes | Self::GreedyRoutes => "routes",
            Self::TacticalRoutes { .. } => "tactical_routes",
            Self::RoutesValue(_) => "routes_value",
            Self::Committed(_) => "committed",
            Self::Reference(_, _) => "reference",
            Self::FocusedAttack(..) => "focused_attack",
            Self::StressAttack(..) => "stress_attack",
            Self::StrategicAttack(_, _, _, strategy) => strategy.label(),
            Self::StagedAttack { .. } => "staged_attack",
            Self::LearnedGoalAttack(..) => "learned_goal_attack",
            Self::PayoutSearchAttack(..) => "payout_search_attack",
            Self::PursueStars(..) => "pursue_stars",
            Self::Garrison => "garrison",
            Self::DefencePlan => "defence_plan",
            Self::ArchivedAttack(_)
            | Self::ArchivedAttackSettlement(_)
            | Self::GreedyArchivedAttack(_) => "archived_attack",
            Self::ArchivedGroupedAttack(_, RaidVolleyPrior::Mean) => "volley_mean",
            Self::ArchivedGroupedAttack(_, RaidVolleyPrior::Sum) => "volley_sum",
            Self::SwitchAttack { .. } => "switch_attack",
            Self::ArchiveHandoff { .. } => "archive_handoff",
            Self::OpponentAware(_) => "opponent_aware",
            Self::Learned(_) => "learned",
            Self::CandidatePrefix { .. } => "candidate_prefix",
        }
    }

    fn at_ply(self, ply: usize) -> Self {
        match self {
            Self::CandidatePrefix { turns, models } if ply / 2 < turns => {
                Self::Reference(models.0, models.1)
            }
            Self::CandidatePrefix { .. } => Self::Search,
            Self::TacticalRoutes { first_ply } if ply != first_ply => Self::Routes,
            Self::ArchiveHandoff {
                opening,
                continuation,
                opening_turns,
            } => Self::ArchivedAttack(if ply / 2 < opening_turns {
                opening
            } else {
                continuation
            }),
            Self::SwitchAttack {
                archive,
                first_ply,
                routes_first,
            } => {
                if (ply == first_ply) == routes_first {
                    Self::Routes
                } else {
                    Self::ArchivedAttack(archive)
                }
            }
            Self::StagedAttack {
                value,
                policy,
                budget,
                opening,
                pressure,
            } => {
                const OPENING_PLIES: usize = 16;
                let strategy = if ply < OPENING_PLIES {
                    opening
                } else {
                    pressure
                };
                Self::StrategicAttack(value, policy, budget, strategy)
            }
            _ => self,
        }
    }

    fn models(
        self,
        fallback: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    ) -> (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy) {
        match self {
            Self::Reference(value, policy)
            | Self::StressAttack(value, policy, _)
            | Self::StrategicAttack(value, policy, ..)
            | Self::LearnedGoalAttack(value, policy, ..)
            | Self::PayoutSearchAttack(value, policy, _)
            | Self::PursueStars(value, policy, ..)
            | Self::FocusedAttack(value, policy, ..) => (value, policy),
            Self::ArchivedAttack(policy)
            | Self::ArchivedGroupedAttack(policy, _)
            | Self::ArchivedAttackSettlement(policy) => (fallback.0, policy),
            Self::Learned(value) | Self::RoutesValue(value) => (value, fallback.1),
            _ => fallback,
        }
    }
}

#[derive(Clone)]
struct RaidGame {
    board: Battle,
    side: SelfPlaySide,
    plies: usize,
    history: BTreeMap<SelfPlayPosition, u8>,
    memory: RaidPlanMemory,
}

/// A read-only position and its evaluator. Each candidate gets a separate branch.
#[derive(Clone, Copy)]
struct RaidSearch<'a> {
    config: &'a Config,
    value: &'a LabSelfPlayValue,
    game: &'a RaidGame,
}

fn raid_paid_attack_continuation(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
) -> Result<Option<RaidOption>, String> {
    let score = game
        .board
        .pvp_score()
        .ok_or("Missing payout for attack continuation")?;
    for candidate in
        game.memory
            .attack
            .proposals(config, &game.board, edges, game.board.own(), score)
    {
        let edge = edges
            .iter()
            .position(|edge| edge.action == candidate.action)
            .ok_or("The pursuit proposal has no legal first step")?;
        let mut after = game.board.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Attack, candidate.action)?;
        if self_play_terminal(&after) == Some(-1.)
            || raid_reply_cost(config, &game.board, &after) > 0.
        {
            continue;
        }
        return Ok(Some(RaidOption {
            edge,
            intent: RaidIntent::Building,
            target: Some(candidate.target),
            turns: candidate.turns,
            priority: candidate.priority,
        }));
    }
    Ok(None)
}

impl RaidGame {
    fn apply(&mut self, c: &Config, action: SelfPlayAction) -> Result<(), String> {
        let target = (self.side == SelfPlaySide::Attack)
            .then(|| raid_attack_target_type(&self.board, action))
            .flatten();
        self_play_apply(c, &mut self.board, self.side, action)?;
        if let Some(target) = target {
            self.memory.attack_history.observe(target);
        }
        self.advance();
        Ok(())
    }

    fn advance(&mut self) {
        if self.side == SelfPlaySide::Attack {
            self.memory.garrison.observe(&self.board);
        }
        self.side = self.side.other();
        self.plies += 1;
        self.board.visuals.clear();
        self.board.log.clear();
    }
}

#[derive(Serialize)]
struct RaidGameResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    attack_contest: Option<RaidContestReport>,
    // Per attack on a fresh native line: actual free commands, queue size
    // before resolving them, and stars after the complete turn. Keep this
    // separate from sparse training frames and the command digest.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    command_costs: Vec<(usize, usize, u32)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reply_choices: Vec<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reply_inputs: Vec<(i32, Vec<f64>)>,
    termination: RaidStop,
    #[serde(skip_serializing_if = "Option::is_none")]
    settled_at_stop: Option<RaidStop>,
    payout: Option<RaidPayout>,
    available_payout: Option<RaidPayout>,
    current_stars: u32,
    #[serde(skip)]
    headquarters_destroyed: bool,
    #[serde(skip)]
    surviving_defenders: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    lab_course: Option<RaidLabCourseState>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lab_elapsed_courses: Vec<RaidLabCourseState>,
    #[serde(skip_serializing_if = "is_zero_shots")]
    repetition_challenges: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    repetition_visits: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_repetition_ply: Option<usize>,
    plies: usize,
    planning_decisions: usize,
    plan_overrides: usize,
    #[serde(skip_serializing_if = "is_zero_shots")]
    pursuit_replacements: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    settlement_attack_path: Vec<SelfPlayAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payout_search_ply: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mined_attack: Option<RaidMinedAttack>,
    #[serde(skip_serializing_if = "is_zero_shots")]
    merged_volleys: usize,
    #[serde(skip_serializing_if = "is_zero_shots")]
    siege_proposals: usize,
    #[serde(skip_serializing_if = "is_zero_shots")]
    siege_overrides: usize,
    #[serde(skip_serializing_if = "is_zero_shots")]
    building_guard_searches: usize,
    #[serde(skip_serializing_if = "is_zero_shots")]
    objective_priors: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_reviews: Option<RaidNativeReviewCounts>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    defence_micros: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deep_search: Option<RaidDeepStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    opening_probe: Option<Vec<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    continuation_search: Option<RaidContinuationStats>,
}

#[derive(Clone, Default, Serialize)]
struct RaidNativeReviewCounts {
    reviews: usize,
    offers: usize,
    applied: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum RaidAttackWindow {
    Opening,
    Contact,
    Building(u32),
    Finish,
}

#[derive(Serialize)]
struct RaidMinedAttack {
    window: RaidAttackWindow,
    ply: usize,
    payout: RaidPayout,
    settled_ply: usize,
    replaced_action: SelfPlayAction,
    prefix: Vec<SelfPlayAction>,
    continuation: Vec<SelfPlayAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preference: Option<RaidAttackPreference>,
}

#[derive(Serialize)]
struct RaidAttackPreference {
    ply: usize,
    baseline: SelfPlayAction,
    alternative: SelfPlayAction,
    inputs: [Vec<f32>; 2],
}

#[derive(Serialize)]
struct RaidAttackTrajectorySample {
    ply: usize,
    // Same order as the full search menu, even when policy features are sampled.
    #[serde(skip_serializing_if = "Option::is_none")]
    phase_input: Option<Value>,
    // Compact samples retain original menu indices, including for chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    ids: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    legal: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actions: Option<Vec<SelfPlayAction>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    visits: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state_digest: Option<String>,
    inputs: Vec<Vec<f32>>,
    chosen: usize,
}

impl RaidAttackTrajectorySample {
    fn attach_phase(
        &mut self,
        config: &Config,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
    ) -> Result<(), String> {
        if self.legal != Some(edges.len())
            || self.ply != game.plies
            || game.side != SelfPlaySide::Attack
        {
            return Err("Phase export requires the original compact attack root".into());
        }
        let board = board_teacher_input(
            config,
            &game.board,
            game.side,
            edges.iter().map(|e| e.action),
        );
        let phase = phase_teacher_input(config, &game.board, game.side, &board)?;
        self.phase_input = Some(serde_json::to_value(phase).map_err(|e| e.to_string())?);
        Ok(())
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum RaidOpponentMode {
    #[default]
    Off,
    Attack,
    Defence,
    Both,
}

impl RaidOpponentMode {
    fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None | Some("off") => Ok(Self::Off),
            Some("attack") => Ok(Self::Attack),
            Some("defence") => Ok(Self::Defence),
            Some("both") => Ok(Self::Both),
            _ => Err("Expected LAB_RAID_OPPONENT=off|attack|defence|both".into()),
        }
    }

    fn enables(self, side: SelfPlaySide) -> bool {
        matches!(
            (self, side),
            (Self::Both, _)
                | (Self::Attack, SelfPlaySide::Attack)
                | (Self::Defence, SelfPlaySide::Defence)
        )
    }
}

include!("attack_contest.rs");

#[derive(Clone, Copy, Default, Deserialize)]
struct RaidAttackOptions {
    attack_contest: Option<RaidAttackContest>,
    #[serde(skip)]
    opponent: RaidOpponentMode,
    #[serde(skip)]
    attack_stars: bool,
    archived_budget: Option<usize>,
    // Controlled by the stress runner, never by a replay or a policy file.
    #[serde(skip)]
    escape_repetition: bool,
    #[serde(default)]
    attack_sample_seed: Option<u64>,
    #[serde(default)]
    attack_phase_input: bool,
    #[serde(default)]
    full_attack_trajectory: bool,
    // Only the second pass over an entirely locked training prefix.
    #[serde(default)]
    replay_targets_only: bool,
    // Continue the same match beyond the lab cutoff without resetting either
    // controller, changing goals, or taking an unrequested finish action.
    repetition_visits: Option<u8>,
}

// Requests and audit probes use one-based plies. Stored samples use zero-based plies.
fn raid_attack_export_plies(plies: &[usize], limit: usize, compact: bool) -> Result<(), String> {
    let max = if compact { 48 } else { 6 };
    if plies.is_empty()
        || plies.len() > max
        || plies.windows(2).any(|p| p[0] >= p[1])
        || plies.iter().any(|&p| p.is_multiple_of(2) || p > limit)
    {
        return Err(format!(
            "Expected 1..{max} increasing odd attack plies within the turn limit"
        ));
    }
    Ok(())
}

impl RaidAttackOptions {
    // Only the first attack after the first threefold visit. Do not retry on
    // subsequent plies, including when an audit replaces this exact command.
    fn escape_action(
        &self,
        game: &RaidGame,
        first: Option<usize>,
        edges: &[SelfPlayEdge],
        chosen: usize,
    ) -> Option<SelfPlayAction> {
        if !self.escape_repetition
            || game.side != SelfPlaySide::Attack
            || first.is_none_or(|ply| ply + ply % 2 != game.plies)
            || !matches!(
                edges[chosen].action,
                SelfPlayAction::Move { .. } | SelfPlayAction::Hold
            )
            || edges
                .iter()
                .any(|edge| edge.action == SelfPlayAction::Finish)
        {
            return None;
        }
        // Match the audited probe exactly, including zero visits and ties
        // resolved by the original legal menu order.
        if let Some(hit) = edges
            .iter()
            .filter(|edge| {
                matches!(
                    edge.action,
                    SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                )
            })
            .min_by_key(|edge| std::cmp::Reverse(edge.visits))
        {
            return Some(hit.action);
        }

        // Native defence plays both halves of a turn in one call. Comparing
        // immediate successor boards to the history would miss the loop.
        // Prefer a new square that closes the gap to a scoring building.
        let objectives: Vec<_> = game
            .board
            .units
            .iter()
            .filter(|u| u.hp > 0 && !u.damaged && u.player_target() && crate::pvp::eligible(u))
            .collect();
        edges
            .iter()
            .filter_map(|edge| {
                let SelfPlayAction::Move { actor, cell } = edge.action else {
                    return None;
                };
                if edge.action == edges[chosen].action
                    || game.history.iter().any(|((_, units), visits)| {
                        *visits > 0
                            && units
                                .get(actor)
                                .is_some_and(|&[x, y, hp]| hp > 0 && [x, y] == cell)
                    })
                {
                    return None;
                }
                let unit = &game.board.units[actor];
                let gap = |at| {
                    objectives
                        .iter()
                        .map(|u| unit.attack_gap(u.distance_from(at)))
                        .min()
                        .unwrap_or(0)
                };
                Some((gap(cell) < gap(unit.cell()), edge))
            })
            .min_by_key(|(progress, edge)| std::cmp::Reverse((*progress, edge.visits)))
            .map(|(_, edge)| edge.action)
    }

    fn validate(&self, settle_at_stop: bool, challenges: usize) -> Result<(), String> {
        if self.archived_budget == Some(0) {
            return Err("Archived attack budget must be positive".into());
        }
        if let Some(visits) = self.repetition_visits {
            if !(3..=12).contains(&visits) {
                return Err("repetition_visits must be between 3 and 12".into());
            }
            if visits > 3 && (settle_at_stop || challenges != 0) {
                return Err("Extended repetition tracking requires unchanged controllers and no forced settlement".into());
            }
        }
        Ok(())
    }
}

// Sample before materializing wide policy inputs. Partial Fisher-Yates uses a
// separate stream so observations cannot change search or the selected move.
fn raid_attack_sample_ids(edges: &[SelfPlayEdge], seed: u64, ply: usize) -> Vec<usize> {
    let mut rng = SelfPlayRng(seed ^ (ply as u64).rotate_left(32));
    let (mut ids, mut zero): (Vec<_>, Vec<_>) =
        (0..edges.len()).partition(|&i| edges[i].visits > 0);
    for _ in 0..zero.len().min(48) {
        let j = (rng.uniform() * zero.len() as f64) as usize;
        ids.push(zero.swap_remove(j));
    }
    ids.sort_unstable();
    ids
}

fn raid_attack_trajectory_sample(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    chosen: usize,
    prefix: Option<&Sha256>,
    sample_seed: Option<u64>,
) -> Option<RaidAttackTrajectorySample> {
    let full = prefix.is_some();
    let candidates = if let Some(seed) = sample_seed {
        raid_attack_sample_ids(edges, seed, game.plies)
    } else if full {
        (0..edges.len()).collect()
    } else {
        archived_attack_shortlist(edges)
    };
    let selected = if sample_seed.is_some() {
        chosen
    } else {
        candidates.iter().position(|&index| index == chosen)?
    };
    let position = SelfPlayPolicyPosition::new(&game.board, SelfPlaySide::Attack);
    let context = PolicyInputContext::new(ARCHIVED_ATTACK_POLICY, config, &position);
    let inputs = candidates
        .iter()
        .map(|&index| {
            context.with_features(&position, edges[index].action, |features| features.to_vec())
        })
        .collect();
    Some(RaidAttackTrajectorySample {
        ply: game.plies,
        phase_input: None,
        inputs,
        chosen: selected,
        actions: (full && sample_seed.is_none())
            .then(|| edges.iter().map(|edge| edge.action).collect()),
        visits: full.then(|| candidates.iter().map(|&i| edges[i].visits).collect()),
        legal: sample_seed.map(|_| edges.len()),
        ids: sample_seed.map(|_| candidates),
        state_digest: prefix.map(|sha| format!("{:x}", sha.clone().finalize())),
    })
}

fn raid_mined_attack_preference(
    config: &Config,
    mut checkpoint: RaidSettlementLine<'_>,
    baseline: &[SelfPlayAction],
    alternative: &[SelfPlayAction],
) -> Result<Option<RaidAttackPreference>, String> {
    for (&baseline, &alternative) in baseline.iter().zip(alternative) {
        if baseline == alternative {
            checkpoint.play(baseline)?;
            continue;
        }
        let position = SelfPlayPolicyPosition::new(&checkpoint.game.board, SelfPlaySide::Attack);
        let context = PolicyInputContext::new(ARCHIVED_ATTACK_POLICY, config, &position);
        let inputs = [baseline, alternative]
            .map(|action| context.with_features(&position, action, |row| row.to_vec()));
        return Ok(Some(RaidAttackPreference {
            ply: checkpoint.game.plies,
            baseline,
            alternative,
            inputs,
        }));
    }
    Ok(None)
}

fn raid_attack_mining_window(
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    action: SelfPlayAction,
) -> Option<RaidAttackWindow> {
    if action == SelfPlayAction::Finish {
        return Some(RaidAttackWindow::Finish);
    }
    if game.plies == 0 {
        return Some(RaidAttackWindow::Opening);
    }
    let score = game.board.pvp_score()?;
    let mut contact = false;
    let one_building_from_star = raid_one_building_from_star(&game.board).is_some()
        || raid_near_first_percentage_star(&game.board, 2);
    for edge in edges {
        let target = match edge.action {
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
                &game.board.units[target]
            }
            _ => continue,
        };
        if raid_payout_building(target) && (target.id == 1000 || one_building_from_star) {
            return Some(RaidAttackWindow::Building(score.stars));
        }
        contact |= target.kind == "unit";
    }
    contact.then_some(RaidAttackWindow::Contact)
}

#[derive(Default, Serialize)]
struct RaidContinuationStats {
    checks: usize,
    rollouts: usize,
    compared: usize,
    replacements: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pressure_checked: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    cached_anchor: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched_honor: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched_fork: Option<RaidMatchedFork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tactical_fork: Option<RaidMatchedFork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    student_proposal: Option<SelfPlayAction>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    counterplay_forks: Vec<RaidMatchedFork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    opening_review: Option<RaidOpeningReview>,
}

#[derive(Serialize)]
struct RaidOpeningReview {
    ply: usize,
    options: usize,
    rollouts: usize,
    replaced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    fork: Option<RaidMatchedFork>,
}

#[derive(Clone, Deserialize, Serialize)]
struct RaidMatchedFork {
    ply: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected: Option<SelfPlayAction>,
    branches: Vec<RaidMatchedBranch>,
}

#[derive(Clone, Deserialize, Serialize)]
struct RaidMatchedBranch {
    action: SelfPlayAction,
    features: Vec<f32>,
    payouts: Vec<RaidPayout>,
}

enum RaidContinuationReplay<'a> {
    Fast,
    Matched {
        course: Option<DefenceCourse>,
        extra_attacker: Option<RaidPilot<'a>>,
        verification: RaidAttackVerification<'a>,
        archive_veto: Option<&'a LabSelfPlayPolicy>,
    },
}

#[derive(Clone, Copy)]
enum RaidAttackVerification<'a> {
    Fixed,
    Switch,
    Tactical,
    TacticalVeto,
    IndependentVeto,
    ObjectiveVeto,
    FocusVeto(&'a LabRaidAttackFocus),
}

fn raid_challenge_verification(
    objectives: bool,
    focus: Option<&LabRaidAttackFocus>,
) -> Result<RaidAttackVerification<'_>, String> {
    match (objectives, focus) {
        (true, Some(_)) => Err("Choose one challenge continuation for the raid teacher".into()),
        (true, None) => Ok(RaidAttackVerification::ObjectiveVeto),
        (false, Some(model)) => Ok(RaidAttackVerification::FocusVeto(model)),
        (false, None) => Ok(RaidAttackVerification::TacticalVeto),
    }
}

struct RaidContinuationRequest<'a> {
    chosen: usize,
    alternatives: Vec<usize>,
    opponent: &'a LabSelfPlayPolicy,
    limit: usize,
    replay: RaidContinuationReplay<'a>,
    record_tactics: bool,
    minimum_improvements: usize,
}

#[derive(Serialize)]
struct RaidDecisionTrace {
    ply: usize,
    side: SelfPlaySide,
    action: SelfPlayAction,
    // Search recommendation before the planner and any controller overrides.
    baseline: SelfPlayAction,
    // Native turns execute both commands before we can stamp either row.
    // In particular, do not treat such an attack row as a pre-reply label.
    after_reply: bool,
    headquarters_hp: Option<i32>,
    stars: u32,
    plans: Vec<RaidPlanPrediction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attack_memory: Option<RaidAttackPlan>,
}

struct RaidRegressionTurn {
    game: RaidGame,
    action: SelfPlayAction,
}

const RAID_OUTCOME_FIELDS: usize = ENTITY_POLICY_INPUTS + RAID_PLAN_FIELDS;
const RAID_PLAN_POLICY_FIELDS: usize = RAID_OUTCOME_FIELDS + 7;
const RAID_GROUNDED_FIELDS: usize = COVERAGE_POLICY_INPUTS - ENTITY_POLICY_INPUTS;
const RAID_RELATION_GROUPS: usize = 3;
const RAID_RELATION_SLOTS: usize = 6;
const RAID_RELATION_FIELDS: usize = 22;
const RAID_RELATION_CHANNELS: usize = 16;
const RAID_GROUNDED_WIDTH: usize = RAID_OUTCOME_FIELDS + RAID_GROUNDED_FIELDS;
const RAID_RELATION_WIDTH: usize = 2 * RAID_RELATION_GROUPS * RAID_RELATION_CHANNELS;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum RaidOutcomeFeatures {
    #[default]
    Compact,
    Grounded,
    Relational,
    ContactTrace,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LabRaidOutcomeStrategy {
    Propose,
    Rerank,
    RefinePosition,
    VerifyProposal,
    ContactPolicy,
    GuardedContactPolicy,
    GuardedExchangePolicy,
    TacticalPolicy,
    GuardedTacticalPolicy,
    SelectiveTacticalPolicy,
    PressureTacticalPolicy,
    WideTacticalPolicy,
    GuardedWideTacticalPolicy,
    ThreatTacticalPolicy,
}

impl LabRaidOutcomeStrategy {
    fn contact_only(self) -> bool {
        matches!(
            self,
            Self::ContactPolicy | Self::GuardedContactPolicy | Self::GuardedExchangePolicy
        ) || self.tactical()
    }

    fn tactical(self) -> bool {
        self == Self::TacticalPolicy || self.guards_payout()
    }

    fn guards_payout(self) -> bool {
        matches!(
            self,
            Self::GuardedTacticalPolicy
                | Self::SelectiveTacticalPolicy
                | Self::PressureTacticalPolicy
                | Self::WideTacticalPolicy
                | Self::GuardedWideTacticalPolicy
                | Self::ThreatTacticalPolicy
        )
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabRaidOutcomeModel {
    format: String,
    hidden: Vec<RaidOutcomeNeuron>,
    output_bias: Vec<f64>,
    #[serde(default)]
    relations: Vec<RaidRelationNeuron>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidOutcomeNeuron {
    weights: Vec<f64>,
    bias: f64,
    output: Vec<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidRelationNeuron {
    weights: [f64; RAID_RELATION_FIELDS],
    bias: f64,
}

impl LabRaidOutcomeModel {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let contents =
            std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Self::from_bytes(&contents).map_err(|error| format!("{}: {error}", path.display()))
    }

    fn from_bytes(contents: &[u8]) -> Result<Self, String> {
        let model: Self = serde_json::from_slice(contents).map_err(|error| error.to_string())?;
        let (inputs, outputs) = match model.format.as_str() {
            "warzone-raid-plan-policy-v1" | "warzone-raid-plan-policy-hq-v2" => {
                (RAID_PLAN_POLICY_FIELDS, 1)
            }
            "warzone-raid-outcome-proposal-v1" => (RAID_OUTCOME_FIELDS, 4),
            "warzone-raid-outcome-comparison-v1" => (2 * RAID_OUTCOME_FIELDS, 1),
            "warzone-raid-outcome-proposal-v2" => (RAID_GROUNDED_WIDTH, 4),
            "warzone-raid-outcome-comparison-v2" => (2 * RAID_GROUNDED_WIDTH, 1),
            "warzone-raid-outcome-proposal-v3" => (RAID_GROUNDED_WIDTH + RAID_RELATION_WIDTH, 4),
            "warzone-raid-outcome-comparison-v3" => {
                (2 * (RAID_GROUNDED_WIDTH + RAID_RELATION_WIDTH), 1)
            }
            "warzone-raid-outcome-comparison-v4" => (
                2 * (RAID_GROUNDED_WIDTH + RAID_RELATION_WIDTH + RAID_CONTACT_TRACE_FIELDS),
                1,
            ),
            _ => return Err("Unknown raid outcome model format".into()),
        };
        let valid = |w: &f64| w.is_finite() && w.abs() <= 1_000.;
        let relation_channels = match model.features() {
            RaidOutcomeFeatures::Relational | RaidOutcomeFeatures::ContactTrace => {
                RAID_RELATION_CHANNELS
            }
            _ => 0,
        };
        if !(1..=192).contains(&model.hidden.len())
            || model.output_bias.len() != outputs
            || !model.output_bias.iter().all(valid)
            || model.relations.len() != relation_channels
            || model
                .relations
                .iter()
                .any(|neuron| !neuron.weights.iter().chain([&neuron.bias]).all(valid))
            || model.hidden.iter().any(|neuron| {
                neuron.weights.len() != inputs
                    || neuron.output.len() != outputs
                    || !neuron
                        .weights
                        .iter()
                        .chain(&neuron.output)
                        .chain([&neuron.bias])
                        .all(valid)
            })
        {
            return Err("Invalid raid outcome model".into());
        }
        Ok(model)
    }

    fn comparative(&self) -> bool {
        self.output_bias.len() == 1
    }

    fn is_plan_policy(&self) -> bool {
        self.format == "warzone-raid-plan-policy-v1" || self.has_hq_shortlist()
    }

    fn has_hq_shortlist(&self) -> bool {
        self.format == "warzone-raid-plan-policy-hq-v2"
    }

    fn features(&self) -> RaidOutcomeFeatures {
        if self.format.ends_with("-v4") {
            RaidOutcomeFeatures::ContactTrace
        } else if self.format.ends_with("-v3") {
            RaidOutcomeFeatures::Relational
        } else if self.format.ends_with("-v2") {
            RaidOutcomeFeatures::Grounded
        } else {
            RaidOutcomeFeatures::Compact
        }
    }

    fn representation<'a>(&self, inputs: &'a [f32]) -> std::borrow::Cow<'a, [f32]> {
        if self.relations.is_empty() {
            return std::borrow::Cow::Borrowed(inputs);
        }
        let (global, rest) = inputs.split_at(RAID_GROUNDED_WIDTH);
        let (entities, trace) =
            rest.split_at(RAID_RELATION_GROUPS * RAID_RELATION_SLOTS * RAID_RELATION_FIELDS);
        let mut encoded = global.to_vec();
        for group in entities.chunks_exact(RAID_RELATION_SLOTS * RAID_RELATION_FIELDS) {
            let mut max = [0f32; RAID_RELATION_CHANNELS];
            let mut sum = [0f32; RAID_RELATION_CHANNELS];
            let mut count = 0;
            for entity in group
                .chunks_exact(RAID_RELATION_FIELDS)
                .filter(|row| row[0] > 0.)
            {
                count += 1;
                for (i, neuron) in self.relations.iter().enumerate() {
                    let value = neuron
                        .weights
                        .iter()
                        .zip(entity)
                        .fold(neuron.bias, |total, (w, &x)| total + w * f64::from(x))
                        .max(0.) as f32;
                    max[i] = max[i].max(value);
                    sum[i] += value;
                }
            }
            encoded.extend(max);
            encoded.extend(sum.into_iter().map(|value| value / count.max(1) as f32));
        }
        encoded.extend_from_slice(trace);
        std::borrow::Cow::Owned(encoded)
    }

    fn logits<'a>(&self, inputs: impl Iterator<Item = &'a f32> + Clone) -> [f64; 4] {
        let mut logits = [0.; 4];
        logits[..self.output_bias.len()].copy_from_slice(&self.output_bias);
        for neuron in &self.hidden {
            let activation = neuron
                .weights
                .iter()
                .zip(inputs.clone())
                .fold(neuron.bias, |sum, (w, &x)| sum + w * f64::from(x))
                .max(0.);
            for (score, weight) in logits.iter_mut().zip(&neuron.output) {
                *score += activation * weight;
            }
        }
        logits
    }

    fn expected_payout(&self, inputs: &[f32], payouts: [f64; 4]) -> f64 {
        let inputs = self.representation(inputs);
        let logits = self.logits(inputs.iter());
        let shift = logits.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let mass = logits.map(|logit| (logit - shift).exp());
        mass.into_iter()
            .zip(payouts)
            .map(|(p, honor)| p * honor)
            .sum::<f64>()
            / mass.into_iter().sum::<f64>()
    }

    fn preference(&self, preferred: &[f32], reference: &[f32]) -> f64 {
        let preferred = self.representation(preferred);
        let reference = self.representation(reference);
        let forward = self.logits(preferred.iter().chain(reference.iter()));
        let reverse = self.logits(reference.iter().chain(preferred.iter()));
        forward[0] - reverse[0]
    }
}

fn raid_outcome_relations(
    before: &Battle,
    after: &Battle,
    action: SelfPlayAction,
    features: &mut Vec<f32>,
) {
    let headquarters = lab_headquarters(before);
    let raiders = before.own();
    let (mut guards, guns) = before.attackers();
    guards.extend(guns);
    let (actor, target) = match action {
        SelfPlayAction::Move { actor, .. } => (Some(actor), None),
        SelfPlayAction::Shot { actor, target } | SelfPlayAction::Charge { actor, target, .. } => {
            (Some(actor), Some(target))
        }
        SelfPlayAction::Hold | SelfPlayAction::Finish => (None, None),
    };
    let anchor = headquarters
        .or_else(|| raiders.first().map(|&i| &before.units[i]))
        .map_or([0, 0], Unit::cell);
    let origin = actor.map_or(anchor, |i| before.units[i].cell());
    let destination = actor.map_or(anchor, |i| after.units[i].cell());
    let objectives = before
        .units
        .iter()
        .enumerate()
        .filter_map(|(i, unit)| {
            (unit.hp > 0 && !unit.damaged && unit.player_target() && crate::pvp::eligible(unit))
                .then_some(i)
        })
        .collect();
    for mut group in [raiders, guards, objectives] {
        group.retain(|&i| Some(i) != actor);
        group.sort_by_key(|&i| {
            let unit = &before.units[i];
            let new_gap = unit.distance_from(destination);
            let old_gap = unit.distance_from(origin);
            let covers_actor =
                unit.attack > 0 && (unit.attack_at(old_gap) || unit.attack_at(new_gap));
            (
                Some(i) != target && unit.id != 1000,
                !covers_actor,
                new_gap.min(old_gap),
                new_gap,
                unit.cell(),
            )
        });
        let length = features.len();
        for i in group.into_iter().take(RAID_RELATION_SLOTS) {
            let unit = &before.units[i];
            let next = &after.units[i];
            let gap = next.distance_from(destination);
            let signed = |n: i32| n.clamp(-24, 24) as f32 / 24.;
            let hp = |u: &Unit| u.hp.clamp(0, 80) as f32 / 16.;
            let attack = actor.map_or(0, |i| unit.damage_to(&before.units[i]));
            let reply = actor.map_or(0, |i| before.units[i].damage_to(unit));
            let [x, y] = next.cell();
            features.extend([
                1.,
                f32::from(Some(i) == target),
                f32::from(unit.id == 1000),
                f32::from(unit.kind != "unit"),
                f32::from(unit.heavy),
                f32::from(unit.can_move_and_attack()),
                f32::from(unit.resists_infantry()),
                hp(unit),
                hp(next),
                unit.attack as f32 / 8.,
                attack as f32 / 8.,
                reply as f32 / 8.,
                unit.range() as f32 / 8.,
                unit.speed as f32 / 8.,
                signed(gap),
                signed(unit.distance_from(origin)),
                signed(x - destination[0]),
                signed(y - destination[1]),
                headquarters.map_or(0., |hq| signed(next.distance_to(hq))),
                headquarters.map_or(0., |hq| unit.damage_to(hq) as f32 / 8.),
                f32::from(next.hp > 0 && unit.attack > 0 && unit.direct_fire_at(gap)),
                f32::from(next.hp > 0 && unit.attack > 0 && unit.attack_at(gap)),
            ]);
        }
        features.resize(length + RAID_RELATION_SLOTS * RAID_RELATION_FIELDS, 0.);
    }
}

fn raid_outcome_features(
    config: &Config,
    game: &RaidGame,
    edge: &SelfPlayEdge,
    schema: RaidOutcomeFeatures,
) -> Result<Vec<f32>, String> {
    let position = SelfPlayPolicyPosition::new(&game.board, game.side);
    let context = PolicyInputContext::new("warzone-self-play-policy-v3", config, &position);
    let mut features = context.with_features(&position, edge.action, <[f32]>::to_vec);
    let (progress, _) = raid_plan_features(
        config,
        &game.board,
        game.side,
        RaidOption::new(0, RaidIntent::Search),
        edge,
        &game.memory,
    )?;
    features.extend(progress);
    if schema != RaidOutcomeFeatures::Compact {
        let context = ReplyPolicyContext::new(config, &position, true);
        let mut after = game.board.clone();
        self_play_apply(config, &mut after, game.side, edge.action)?;
        let mut fields = [0.; RAID_GROUNDED_FIELDS];
        context.after_action_features(&position, &after, &mut fields);
        features.extend(fields);
        if matches!(
            schema,
            RaidOutcomeFeatures::Relational | RaidOutcomeFeatures::ContactTrace
        ) {
            raid_outcome_relations(&game.board, &after, edge.action, &mut features);
        }
        if schema == RaidOutcomeFeatures::ContactTrace {
            raid_contact_trace(config, game, &after, &mut features)?;
        }
    }
    Ok(features)
}

struct RaidOutcomeFork {
    game: RaidGame,
    stage: RaidForkStage,
    options: Vec<(SelfPlayAction, Vec<f32>)>,
}

#[derive(Default)]
struct RaidOutcomeCollection {
    seed: usize,
    sampled: [bool; 3],
    forks: Vec<RaidOutcomeFork>,
    schema: RaidOutcomeFeatures,
}

impl RaidOutcomeCollection {
    fn record(
        &mut self,
        config: &Config,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
        chosen: usize,
        baseline: usize,
    ) -> Result<(), String> {
        let contact = |edge: &SelfPlayEdge| {
            matches!(
                edge.action,
                SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
            )
        };
        let (stage, slot) = if !self.sampled[2] && game.board.pvp_can_finish() {
            (RaidForkStage::Withdrawal, 2)
        } else if !self.sampled[1] && (chosen != baseline || edges.iter().any(contact)) {
            (RaidForkStage::Contact, 1)
        } else if !self.sampled[0] && game.plies > 2 * (self.seed % 4) {
            (RaidForkStage::Opening, 0)
        } else {
            return Ok(());
        };
        let best_of = |included: &[usize], counterattack: bool| {
            edges
                .iter()
                .enumerate()
                .filter(|(index, edge)| {
                    !included.contains(index) && (!counterattack || contact(edge))
                })
                .max_by(|(_, a), (_, b)| a.visits.cmp(&b.visits).then(a.prior.total_cmp(&b.prior)))
                .map(|(index, _)| index)
        };
        let mut indices = vec![chosen];
        if baseline != chosen {
            indices.push(baseline);
        }
        if !contact(&edges[chosen])
            && let Some(index) = best_of(&indices, true)
        {
            indices.push(index);
        }
        if indices.len() < 3
            && let Some(index) = best_of(&indices, false)
        {
            indices.push(index);
        }
        if indices.len() < 2 {
            return Ok(());
        }
        let options = indices
            .into_iter()
            .map(|index| {
                let edge = &edges[index];
                Ok((
                    edge.action,
                    raid_outcome_features(config, game, edge, self.schema)?,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        self.sampled[slot] = true;
        self.forks.push(RaidOutcomeFork {
            game: game.clone(),
            stage,
            options,
        });
        Ok(())
    }
}

struct RaidRegressionCapture<'a> {
    parent: &'a [RaidDecisionTrace],
    parent_stars: u32,
    first: Option<RaidRegressionTurn>,
    recent: VecDeque<RaidRegressionTurn>,
    before_extra_star: Option<VecDeque<RaidRegressionTurn>>,
}

impl RaidRegressionCapture<'_> {
    fn before_action(&mut self, game: &RaidGame, action: SelfPlayAction) {
        if self.first.is_none()
            && self
                .parent
                .get(game.plies)
                .is_some_and(|step| step.action != action)
        {
            self.first = Some(RaidRegressionTurn {
                game: game.clone(),
                action,
            });
        }
        if game.side == SelfPlaySide::Defence && self.before_extra_star.is_none() {
            if self.recent.len() == 2 {
                self.recent.pop_front();
            }
            self.recent.push_back(RaidRegressionTurn {
                game: game.clone(),
                action,
            });
        }
    }

    fn after_action(&mut self, game: &RaidGame) {
        if game.side == SelfPlaySide::Defence
            && self.before_extra_star.is_none()
            && game
                .board
                .pvp_score()
                .is_some_and(|score| score.stars > self.parent_stars)
        {
            self.before_extra_star = Some(std::mem::take(&mut self.recent));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RaidForkStage {
    Opening,
    Contact,
    Withdrawal,
}

impl RaidForkStage {
    fn sample(seed: usize, game: &RaidGame, edges: &[SelfPlayEdge]) -> Option<Self> {
        let role = usize::from(game.side == SelfPlaySide::Defence);
        match (seed % 3 + role) % 3 {
            0 if game.plies >= 2 + 2 * (seed % 5) => Some(Self::Opening),
            1 if edges.iter().any(|edge| {
                matches!(edge.action,
                    SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                    if game.board.units[target].kind == "unit")
            }) =>
            {
                Some(Self::Contact)
            }
            2 if game.board.pvp_can_finish() => Some(Self::Withdrawal),
            _ => None,
        }
    }

    fn contrast(reference: RaidOption, alternative: RaidOption) -> (bool, bool) {
        (
            alternative.intent != reference.intent,
            alternative.target != reference.target,
        )
    }
}

#[derive(Serialize)]
struct RaidForkOption {
    action: SelfPlayAction,
    intent: RaidIntent,
    target: Option<usize>,
    turns: usize,
    features: Vec<f32>,
    result: RaidGameResult,
    utility: Option<f64>,
}

#[derive(Serialize)]
struct RaidPlanFork {
    side: SelfPlaySide,
    ply: usize,
    stage: RaidForkStage,
    alternatives: [RaidForkOption; 2],
}

#[derive(Clone)]
struct RaidMatch<'a> {
    attack_export: RaidAttackOptions,
    config: &'a Config,
    value: &'a LabSelfPlayValue,
    policy: &'a LabSelfPlayPolicy,
    budget: usize,
    limit: usize,
    pilots: [RaidPilot<'a>; 2],
    measure_defence: bool,
    force_defence: Vec<RaidAuditProbe>,
    opening_probe: bool,
}

#[derive(Serialize)]
struct RaidTeacherPosition {
    ply: usize,
    features: Vec<f64>,
    prior: [f64; 4],
    actions: Vec<Vec<f32>>,
    visits: Vec<usize>,
    shallow_choice: SelfPlayAction,
    deep_choice: SelfPlayAction,
}

struct RaidTeacher {
    depth: usize,
    next_ply: usize,
    positions: Vec<RaidTeacherPosition>,
}

#[derive(Serialize)]
struct RaidValuePosition {
    ply: usize,
    side: SelfPlaySide,
    base: Vec<f64>,
    prior: [f64; 4],
    patches: Vec<PvpValuePatch>,
}

impl RaidTeacher {
    fn record(
        &mut self,
        c: &Config,
        game: &RaidGame,
        models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
        root: &SelfPlayNode,
        shallow: usize,
        deep: usize,
    ) -> Result<(), String> {
        let (value, policy) = models;
        let board = &game.board;
        let side = game.side;
        let position = SelfPlayPolicyPosition::new(board, side);
        let context = PolicyInputContext::new(&policy.format, c, &position);
        let mut features = self_play_reply_value_inputs(board, side, value);
        features.extend(raid_objective_inputs(c, board, side));
        self.positions.push(RaidTeacherPosition {
            ply: game.plies,
            features,
            prior: value
                .pvp_probabilities(c, board, side)
                .ok_or("Missing PvP Value head")?,
            actions: root
                .edges
                .iter()
                .map(|edge| context.with_features(&position, edge.action, <[f32]>::to_vec))
                .collect(),
            visits: root.edges.iter().map(|edge| edge.visits).collect(),
            shallow_choice: root.edges[shallow].action,
            deep_choice: root.edges[deep].action,
        });
        self.next_ply = game.plies + 14;
        Ok(())
    }
}

#[derive(Default)]
struct RaidResume {
    subtree: SelfPlayNode,
    defence_course: Option<DefenceCourse>,
    native_memory: Option<SiegeMemory>,
    learned_goal: RaidLearnedGoal,
}

struct RaidNativeHqFork {
    ply: usize,
    anchor: SelfPlayAction,
    original: (RaidGame, SiegeMemory),
    alternatives: Vec<(RaidNativeHqProbe, RaidGame, SiegeMemory)>,
}

fn raid_native_hq_fork(
    checkpoint: (RaidGame, RaidNativeDefence<'_>),
    original: &RaidGame,
    native: &RaidNativeDefence<'_>,
    report: RaidDefenceReport,
    play: impl Fn(&Config, &mut Battle) -> Result<bool, String>,
) -> Result<RaidNativeHqFork, String> {
    let (position, defender) = checkpoint;
    let mut alternatives = Vec::new();
    for probe in report.hq_probes {
        let mut alternative = position.clone();
        let mut defender = defender.clone();
        defender.force(probe.proposal, Some(probe.course))?;
        let applied = defender.turn(&mut alternative.board, &play)?;
        if applied.and_then(|report| report.action) != Some(probe.proposal) {
            return Err("The native turn did not apply the proposed defence".into());
        }
        alternative.advance();
        alternative.advance();
        let memory = defender.memory().ok_or("Missing replacement memory")?;
        alternatives.push((probe, alternative, memory));
    }
    Ok(RaidNativeHqFork {
        ply: original.plies,
        anchor: report.action.ok_or("Missing reference defence reply")?,
        original: (
            original.clone(),
            native.memory().ok_or("Missing reference memory")?,
        ),
        alternatives,
    })
}

fn raid_recorded_native_prefix(
    config: &Config,
    mut game: RaidGame,
    model: &std::sync::Arc<RaidSiegeModel>,
    steps: &[RaidNativeRecordedStep],
    probe: RaidNativeProbeOptions,
) -> Result<(RaidGame, Option<RaidNativeHqFork>), String> {
    let mut defender = RaidNativeDefence::new(config, Some(model))?;
    let mut fork = None;
    for (index, step) in steps.iter().enumerate() {
        let count = game
            .history
            .entry(self_play_position(&game.board, game.side))
            .or_default();
        *count = count.saturating_add(1);
        let play = |config: &Config, board: &mut Battle| {
            replay_archive_attack(config, board, &step.command)
        };
        let checkpoint = if fork.is_none() && game.plies.saturating_add(2) > probe.after_ply {
            let checkpoint = (game.clone(), defender.clone());
            defender.probe(probe)?;
            Some(checkpoint)
        } else {
            None
        };
        let report = defender
            .turn(&mut game.board, play)
            .map_err(|error| format!("Archived command {}: {error}", index + 1))?;
        if !step.matches(&game.board) {
            return Err(format!(
                "Archived command {} did not reproduce the native raid",
                index + 1
            ));
        }
        game.advance();
        if let Some(report) = report {
            game.advance();
            if !report.hq_probes.is_empty() {
                let checkpoint =
                    checkpoint.ok_or("Missing checkpoint for the recorded native reply")?;
                fork = Some(raid_native_hq_fork(
                    checkpoint, &game, &defender, report, play,
                )?);
            }
        }
    }
    Ok((game, fork))
}

fn raid_recorded_followup_turn(
    game: &mut RaidGame,
    defender: &mut RaidNativeDefence<'_>,
    step: &RaidNativeRecordedStep,
) -> Result<bool, String> {
    use crate::mission::Command;
    let has = |uid: &str| game.board.index(uid).is_some();
    let known_units = match &step.command {
        Command::Attack(actor, target) | Command::AttackFrom(actor, target, _) => {
            has(actor) && has(target)
        }
        Command::AttackAll(target) | Command::Move(target, _) => has(target),
        Command::Skip | Command::FinishPvp => true,
        _ => return Err("Expected an archived combat command".into()),
    };
    if !known_units {
        return Ok(false);
    }
    let position = self_play_position(&game.board, game.side);
    if !replay_archive_attack(&defender.config, &mut game.board, &step.command)? {
        return Ok(false);
    }
    let count = game.history.entry(position).or_default();
    *count = count.saturating_add(1);
    let report = defender.finish_turn(&mut game.board)?;
    game.advance();
    if report.is_some() {
        game.advance();
    }
    Ok(true)
}

fn raid_recorded_followup_pair(
    config: &Config,
    defender: &std::sync::Arc<RaidSiegeModel>,
    original: &(RaidGame, SiegeMemory),
    alternative: &(RaidGame, SiegeMemory),
    steps: &[RaidNativeRecordedStep],
) -> Result<(usize, [(RaidGame, SiegeMemory); 2]), String> {
    let mut accepted = 0;
    let mut games = [original.0.clone(), alternative.0.clone()];
    let mut defenders = [
        RaidNativeDefence::new(config, Some(defender))?,
        RaidNativeDefence::new(config, Some(defender))?,
    ];
    defenders[0].resume(original.1.clone())?;
    defenders[1].resume(alternative.1.clone())?;
    for (i, step) in steps.iter().enumerate() {
        if games.iter().any(|game| game.board.result.is_some()) {
            break;
        }
        let mut next = games.clone();
        let mut updated = defenders.clone();
        if !raid_recorded_followup_turn(&mut next[0], &mut updated[0], step)?
            || !step.matches(&next[0].board)
        {
            return Err(format!(
                "The restored native anchor diverged on follow-up command {}",
                i + 1
            ));
        }
        if !raid_recorded_followup_turn(&mut next[1], &mut updated[1], step)? {
            break;
        }
        games = next;
        defenders = updated;
        accepted += 1;
    }
    let [original, alternative] = games;
    let [baseline, proposed] = defenders;
    Ok((
        accepted,
        [
            (
                original,
                baseline.memory().ok_or("Missing restored anchor memory")?,
            ),
            (
                alternative,
                proposed
                    .memory()
                    .ok_or("Missing restored proposal memory")?,
            ),
        ],
    ))
}

fn raid_volley_reply_risk(board: &Battle) -> i64 {
    let (mut defenders, guns) = board.attackers();
    defenders.extend(guns);
    board
        .own()
        .into_iter()
        .map(|actor| {
            let target = &board.units[actor];
            let damage = defenders
                .iter()
                .map(|&index| &board.units[index])
                .filter(|unit| unit.direct_fire_at(unit.distance_to(target)))
                .map(|unit| unit.damage_to(target))
                .sum::<i32>();
            i64::from(damage.min(target.hp))
                + raid_piercing_losses(board, &defenders, actor)
                    .into_iter()
                    .map(|(_, damage)| i64::from(damage))
                    .sum::<i64>()
        })
        .max()
        .unwrap_or_default()
}

// Keep different first targets, and include lines where the two native
// replies have already diverged even if the absolute attack scores are low.
fn raid_volley_shortlist<const N: usize>(ranks: &[([[i64; N]; 2], [usize; 2])]) -> BTreeSet<usize> {
    let order = |score: &dyn Fn([[i64; N]; 2]) -> [i64; N], limit| {
        let mut order: Vec<_> = (0..ranks.len()).collect();
        order.sort_unstable_by_key(|&index| {
            (std::cmp::Reverse(score(ranks[index].0)), ranks[index].1)
        });
        let mut first_targets = BTreeSet::new();
        order
            .into_iter()
            .filter(|&index| first_targets.insert(ranks[index].1[0]))
            .take(limit)
            .collect::<Vec<_>>()
    };
    let change = |scores: [[i64; N]; 2], favoured: usize| {
        std::array::from_fn(|i| scores[favoured][i] - scores[1 - favoured][i])
    };
    order(&|scores| scores[0], 3)
        .into_iter()
        .chain(order(&|scores| scores[1], 3))
        .chain(order(&|scores| change(scores, 0), 2))
        .chain(order(&|scores| change(scores, 1), 2))
        .collect()
}

type RaidSettlementPair<'a> = [RaidSettlementLine<'a>; 2];
type RaidVolleyBranch<'a> = ([usize; 2], RaidSettlementPair<'a>);
type RaidRouteBranch<'a, Steps> = (usize, [Steps; 2], RaidSettlementPair<'a>);

// Both boards get the same legal pair of ordinary volleys. Play the native
// replies between volleys so charge landings and supporting fire stay exact.
fn raid_volley_pair_lines<'a>(
    config: &Config,
    model: &'a std::sync::Arc<RaidSiegeModel>,
    anchor: &(RaidGame, SiegeMemory),
    proposal: &(RaidGame, SiegeMemory),
    limit: usize,
) -> Result<Vec<RaidVolleyBranch<'a>>, String> {
    let start = [
        RaidSettlementLine::restore(config, model, anchor)?,
        RaidSettlementLine::restore(config, model, proposal)?,
    ];
    let next = |pair: &RaidSettlementPair<'a>| -> Result<Vec<_>, String> {
        if pair.iter().any(|line| {
            line.game.board.result.is_some() || line.game.plies.saturating_add(2) >= limit
        }) {
            return Ok(Vec::new());
        }
        let targets = |line: &RaidSettlementLine<'_>| {
            let board = &line.game.board;
            let raiders = board.own();
            board
                .units
                .iter()
                .enumerate()
                .filter(|(_, target)| {
                    crate::pvp::eligible(target)
                        && !target.damaged
                        && target.hp > 0
                        && raiders.iter().any(|&actor| {
                            let unit = &board.units[actor];
                            unit.attack > 0 && unit.direct_fire_at(unit.distance_to(target))
                        })
                })
                .map(|(index, _)| index)
                .collect::<BTreeSet<_>>()
        };
        let mut replies = Vec::new();
        for &target in targets(&pair[0]).intersection(&targets(&pair[1])) {
            let mut replies_to_volley = pair.clone();
            let mut legal = true;
            for line in &mut replies_to_volley {
                if !line
                    .play_command(|config, board| self_play_apply_volley(config, board, target))?
                {
                    legal = false;
                    break;
                }
            }
            if legal {
                replies.push((target, replies_to_volley));
            }
        }
        Ok(replies)
    };
    let mut ranked = Vec::new();
    let mut branches = Vec::new();
    for (first, pair) in next(&start)? {
        for (second, pair) in next(&pair)? {
            let score = |line: &RaidSettlementLine<'_>| -> Result<_, String> {
                let (stars, destroyed, structure_hp, _, raider_hp) = line.ordering(0)?;
                Ok([
                    i64::from(stars),
                    destroyed as i64,
                    raider_hp,
                    -raid_volley_reply_risk(&line.game.board),
                    structure_hp,
                ])
            };
            ranked.push(([score(&pair[0])?, score(&pair[1])?], [first, second]));
            branches.push(pair);
        }
    }
    let selected = raid_volley_shortlist(&ranked);
    Ok(ranked
        .into_iter()
        .zip(branches)
        .enumerate()
        .filter_map(|(index, ((_, targets), pair))| {
            selected.contains(&index).then_some((targets, pair))
        })
        .collect())
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RaidRouteStep {
    Volley(usize),
    Action(SelfPlayAction),
}

fn raid_route_steps(
    config: &Config,
    pair: &RaidSettlementPair<'_>,
    objective: Option<usize>,
    limit: usize,
) -> Vec<(usize, RaidRouteStep)> {
    if pair
        .iter()
        .any(|line| line.game.board.result.is_some() || line.game.plies.saturating_add(2) >= limit)
    {
        return Vec::new();
    }
    let mut steps = Vec::new();
    for line in pair {
        let board = &line.game.board;
        let Some(score) = board.pvp_score() else {
            continue;
        };
        let edges = self_play_action_candidates(config, board, SelfPlaySide::Attack, true);
        let mut plan = line.game.memory.attack.clone();
        plan.observe(board);
        let mut distinct = BTreeSet::new();
        let proposals =
            plan.proposals_toward(config, board, &edges, board.own(), score, |target| {
                objective.is_none_or(|objective| objective == target)
            });
        for route in proposals
            .into_iter()
            .filter(|route| {
                (objective.is_some() || matches!(route.action, SelfPlayAction::Move { .. }))
                    && distinct.insert(route.target)
            })
            .take(3)
        {
            let step = match route.action {
                SelfPlayAction::Shot { target, .. } => RaidRouteStep::Volley(target),
                action => RaidRouteStep::Action(action),
            };
            if !steps.contains(&(route.target, step)) {
                steps.push((route.target, step));
            }
        }
    }
    steps
}

fn raid_apply_route_step<'a>(
    pair: &RaidSettlementPair<'a>,
    objective: usize,
    step: RaidRouteStep,
) -> Result<Option<RaidSettlementPair<'a>>, String> {
    let mut next = pair.clone();
    for line in &mut next {
        line.game.memory.attack.observe(&line.game.board);
        line.game.memory.attack.target = Some(objective);
        if !line.play_command(|config, board| match step {
            RaidRouteStep::Volley(target) => self_play_apply_volley(config, board, target),
            RaidRouteStep::Action(action) => self_play_apply_attacker(config, board, action),
        })? {
            return Ok(None);
        }
    }
    Ok(Some(next))
}

fn raid_route_pair_lines<'a>(
    config: &Config,
    model: &'a std::sync::Arc<RaidSiegeModel>,
    anchor: &(RaidGame, SiegeMemory),
    proposal: &(RaidGame, SiegeMemory),
    limit: usize,
) -> Result<Vec<RaidRouteBranch<'a, RaidRouteStep>>, String> {
    let pair = [
        RaidSettlementLine::restore(config, model, anchor)?,
        RaidSettlementLine::restore(config, model, proposal)?,
    ];
    let mut ranks = Vec::new();
    let mut branches = Vec::new();
    for (objective, first) in raid_route_steps(config, &pair, None, limit) {
        let Some(first_pair) = raid_apply_route_step(&pair, objective, first)? else {
            continue;
        };
        for (_, second) in raid_route_steps(config, &first_pair, Some(objective), limit) {
            let Some(replies) = raid_apply_route_step(&first_pair, objective, second)? else {
                continue;
            };
            let rank = |line: &RaidSettlementLine<'_>| -> Result<_, String> {
                let (stars, destroyed, remaining_hp, _, raider_hp) = line.ordering(0)?;
                let progress = line.game.board.units.get(objective).map_or(0, |target| {
                    let board = &line.game.board;
                    let gap = board
                        .own()
                        .iter()
                        .map(|&actor| {
                            let unit = &board.units[actor];
                            unit.attack_gap(unit.distance_to(target))
                        })
                        .min()
                        .unwrap_or(i32::MAX);
                    -i64::from(gap)
                });
                Ok([
                    i64::from(stars),
                    destroyed as i64,
                    remaining_hp,
                    progress,
                    raider_hp,
                    -raid_volley_reply_risk(&line.game.board),
                ])
            };
            ranks.push((
                [rank(&replies[0])?, rank(&replies[1])?],
                [objective, branches.len()],
            ));
            branches.push((objective, [first, second], replies));
        }
    }
    let selected = raid_volley_shortlist(&ranks);
    Ok(branches
        .into_iter()
        .enumerate()
        .filter_map(|(index, branch)| selected.contains(&index).then_some(branch))
        .collect())
}

fn raid_pressure_goal_lines<'a>(
    config: &Config,
    model: &'a std::sync::Arc<RaidSiegeModel>,
    anchor: &(RaidGame, SiegeMemory),
    proposal: &(RaidGame, SiegeMemory),
    limit: usize,
) -> Result<Vec<RaidRouteBranch<'a, Vec<RaidRouteStep>>>, String> {
    let start = [
        RaidSettlementLine::restore(config, model, anchor)?,
        RaidSettlementLine::restore(config, model, proposal)?,
    ];
    let routes = start
        .each_ref()
        .map(|line| raid_opening_routes(config, &line.game));
    let mut seen = BTreeSet::new();
    let objectives = (0..RAID_OPENING_ROUTE_COUNT)
        .flat_map(|i| routes.iter().filter_map(move |route| route.get(i)))
        .filter_map(|route| seen.insert(route.target).then_some(route.target))
        .take(RAID_OPENING_ROUTE_COUNT);
    let mut branches = Vec::new();
    for objective in objectives {
        let mut pair = start.clone();
        let mut commands = [Vec::new(), Vec::new()];
        for (line, played) in pair.iter_mut().zip(&mut commands) {
            for _ in 0..2 {
                let board = &line.game.board;
                if board.result.is_some() || line.game.plies.saturating_add(2) >= limit {
                    break;
                }
                let score = board
                    .pvp_score()
                    .ok_or("Missing pressure objective score")?;
                let edges = self_play_action_candidates(config, board, SelfPlaySide::Attack, true);
                let plan = &mut line.game.memory.attack;
                plan.observe(board);
                plan.target = Some(objective);
                let Some(choice) = plan
                    .proposals_toward(config, board, &edges, board.own(), score, |target| {
                        target == objective
                    })
                    .first()
                    .copied()
                else {
                    break;
                };
                let step = match choice.action {
                    SelfPlayAction::Shot { target, .. } => RaidRouteStep::Volley(target),
                    action => RaidRouteStep::Action(action),
                };
                if !line.play_command(|config, board| match step {
                    RaidRouteStep::Volley(target) => self_play_apply_volley(config, board, target),
                    RaidRouteStep::Action(action) => {
                        self_play_apply_attacker(config, board, action)
                    }
                })? {
                    return Err("The pressure objective proposed an illegal command".into());
                }
                played.push(step);
            }
        }
        if commands.iter().any(|line| !line.is_empty()) {
            branches.push((objective, commands, pair));
        }
    }
    Ok(branches)
}

#[derive(Clone)]
struct RaidSettlementLine<'a> {
    game: RaidGame,
    defender: RaidNativeDefence<'a>,
    attacks: Vec<SelfPlayAction>,
}

impl<'a> RaidSettlementLine<'a> {
    fn restore(
        config: &Config,
        model: &'a std::sync::Arc<RaidSiegeModel>,
        (game, memory): &(RaidGame, SiegeMemory),
    ) -> Result<Self, String> {
        let mut defender = RaidNativeDefence::new(config, Some(model))?;
        defender.resume(memory.clone())?;
        Ok(Self {
            game: game.clone(),
            defender,
            attacks: Vec::new(),
        })
    }

    fn play_command(
        &mut self,
        command: impl FnOnce(&Config, &mut Battle) -> Result<bool, String>,
    ) -> Result<bool, String> {
        self.play_recorded_command(command, None)
    }

    fn play_recorded_command(
        &mut self,
        command: impl FnOnce(&Config, &mut Battle) -> Result<bool, String>,
        reply: Option<SelfPlayAction>,
    ) -> Result<bool, String> {
        let position = self_play_position(&self.game.board, self.game.side);
        let controller = raid_controller_key(&self.game, Some(&self.defender), &position);
        if !command(&self.defender.config, &mut self.game.board)? {
            return Ok(false);
        }
        let count = self.game.history.entry(position).or_default();
        *count = count.saturating_add(1);
        raid_controller_visits(&mut self.game.memory, controller, *count);
        let report = self.defender.finish_turn(&mut self.game.board)?;
        if reply.is_some() && report.as_ref().and_then(|report| report.action) != reply {
            return Err("The checkpoint did not reproduce the traced defence reply".into());
        }
        self.game.advance();
        if report.is_some() {
            self.game.advance();
        }
        Ok(true)
    }

    fn play(&mut self, action: SelfPlayAction) -> Result<(), String> {
        let report = self.defender.turn(&mut self.game.board, |config, board| {
            self_play_apply_attacker(config, board, action)
        })?;
        self.attacks.push(action);
        self.game.advance();
        if report.is_some() {
            self.game.advance();
        }
        Ok(())
    }

    fn ordering(
        &self,
        turns_to_target: usize,
    ) -> Result<(u32, usize, i64, std::cmp::Reverse<usize>, i64), String> {
        let score = self
            .game
            .board
            .pvp_score()
            .ok_or("Missing PvP score for a settlement candidate")?;
        let remaining_structure_hp = self
            .game
            .board
            .units
            .iter()
            .filter(|unit| crate::pvp::eligible(unit))
            .map(|building| i64::from(building.hp.max(0)))
            .sum::<i64>();
        let raider_hp = self
            .game
            .board
            .units
            .iter()
            .filter(|unit| unit.own)
            .map(|unit| i64::from(unit.hp.max(0)))
            .sum();
        Ok((
            score.stars,
            score.destroyed,
            -remaining_structure_hp,
            std::cmp::Reverse(turns_to_target),
            raider_hp,
        ))
    }
}

fn raid_search_native_settlement<'a>(
    config: &Config,
    original: &RaidGame,
    defender: &RaidNativeDefence<'a>,
    limit: usize,
) -> Result<Option<RaidSettlementLine<'a>>, String> {
    let before = raid_available_payout(config, &original.board, SelfPlaySide::Attack)
        .ok_or("Settlement search requires a legal Finish action")?;
    raid_search_attack_payout(config, original, defender, limit, before.honor, false)
}

fn raid_search_attack_payout<'a>(
    config: &Config,
    original: &RaidGame,
    defender: &RaidNativeDefence<'a>,
    limit: usize,
    mut best: i64,
    distinct_goals: bool,
) -> Result<Option<RaidSettlementLine<'a>>, String> {
    let mut witness = None;
    let mut start = original.clone();
    start.memory.attack.visited.clear();
    let mut beam = vec![RaidSettlementLine {
        game: start,
        defender: defender.clone(),
        attacks: Vec::new(),
    }];
    let mut seen = BTreeSet::from([self_play_position(&original.board, SelfPlaySide::Attack)]);
    for _ in 0..8 {
        let mut next = Vec::new();
        for mut line in beam.drain(..) {
            let board = &line.game.board;
            if line.game.plies.saturating_add(2) >= limit {
                continue;
            }
            let score = board
                .pvp_score()
                .ok_or("Missing PvP score during settlement search")?;
            let edges = self_play_action_candidates(config, board, SelfPlaySide::Attack, true);
            line.game.memory.attack.observe(board);
            let routes =
                line.game
                    .memory
                    .attack
                    .proposals(config, board, &edges, board.own(), score);
            let mut candidates: Vec<_> = routes
                .iter()
                .take(3)
                .map(|route| (route.action, Some(route.target), route.turns))
                .collect();
            if distinct_goals {
                for headquarters in [true, false] {
                    if let Some(route) = routes
                        .iter()
                        .find(|route| (board.units[route.target].id == 1000) == headquarters)
                        && !candidates
                            .iter()
                            .any(|&(action, _, _)| action == route.action)
                    {
                        candidates.push((route.action, Some(route.target), route.turns));
                    }
                }
            }
            if let Some(action) = self_play_attack_reply(config, board, false)?.action
                && !candidates
                    .iter()
                    .any(|&(candidate, _, _)| candidate == action)
            {
                candidates.push((action, None, usize::MAX));
            }
            for (action, target, turns) in candidates {
                let mut child = RaidSettlementLine {
                    game: line.game.clone(),
                    defender: line.defender.clone(),
                    attacks: line.attacks.clone(),
                };
                child.game.memory.attack.target = target;
                child.play(action)?;
                let payout = raid_official_payout(config, &child.game.board);
                let available =
                    raid_available_payout(config, &child.game.board, SelfPlaySide::Attack);
                if let Some(prize) = payout.or(available).filter(|prize| prize.honor > best) {
                    let mut settled = RaidSettlementLine {
                        game: child.game.clone(),
                        defender: child.defender.clone(),
                        attacks: child.attacks.clone(),
                    };
                    if payout.is_none() {
                        settled.play(SelfPlayAction::Finish)?;
                    }
                    let paid = raid_official_payout(config, &settled.game.board)
                        .ok_or("The settlement witness did not end in a real PvP payout")?;
                    if (paid.stars, paid.honor) != (prize.stars, prize.honor) {
                        return Err("The settlement witness did not reproduce its payout".into());
                    }
                    best = paid.honor;
                    if paid.stars == 3 {
                        return Ok(Some(settled));
                    }
                    witness = Some(settled);
                }
                if payout.is_none() {
                    let position = self_play_position(&child.game.board, child.game.side);
                    if original.history.get(&position).copied().unwrap_or(0) < 2
                        && seen.insert(position)
                    {
                        next.push((child.ordering(turns)?, child));
                    }
                }
            }
        }
        next.sort_by(|(left, _), (right, _)| right.cmp(left));
        if distinct_goals {
            let mut goals = BTreeSet::new();
            let mut reserves = Vec::new();
            for (_, line) in next {
                let goal = line
                    .game
                    .memory
                    .attack
                    .target
                    .map(|target| line.game.board.units[target].id == 1000);
                if goals.insert(goal) {
                    beam.push(line);
                } else if reserves.len() < 3 {
                    reserves.push(line);
                }
            }
            beam.extend(reserves.into_iter().take(3 - beam.len()));
        } else {
            beam = next.into_iter().take(3).map(|(_, line)| line).collect();
        }
        if beam.is_empty() {
            break;
        }
    }
    Ok(witness)
}

#[derive(Clone, Copy, Default)]
struct RaidTeacherEvidence {
    improvement: bool,
    regression: bool,
}

impl RaidTeacherEvidence {
    fn observe(&mut self, reference: Option<RaidPayout>, alternative: Option<RaidPayout>) {
        if let Some((a, b)) = reference.zip(alternative) {
            let a = (a.stars, a.honor);
            let b = (b.stars, b.honor);
            self.improvement |= b < a;
            self.regression |= b > a;
        }
    }

    fn warrants_confirmation(self, nominated: bool) -> bool {
        !self.regression && (self.improvement || nominated)
    }
}

/// Named branches fall back to stock when absent. An exact replay instead
/// requires the expected native decision and the recorded resulting board.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum RaidLineStep {
    Replay {
        stock: SelfPlayAction,
        action: SelfPlayAction,
        after: RaidPositionKey,
    },
    // Explore an alternative from the original compact menu. No afterstate
    // exists yet, so the exact stock command and membership must be checked.
    Offer {
        stock: SelfPlayAction,
        action: SelfPlayAction,
    },
    Teacher,
    // Keep the compact menu and add the teacher's choice if it is missing.
    // The branch commits the course of the played offer.
    TeacherOffer,
    Stock,
    // Observe the compact ranker's actual inputs without forcing a command.
    PlanTrace,
    // Lab controls. Both spend 32 visits and never receive a teacher action.
    PlanDeep,
    PlanPair,
    Puct,
    Shot,
    Move,
    Screen,
    Focus,
    Unvisited,
    Explore {
        seed: u32,
    },
}

impl RaidLineStep {
    // At most one defensive reply per two plies in the 960-ply training horizon.
    const MAX_REPLIES: usize = 480;

    fn valid_line(steps: &[Self]) -> bool {
        (1..=Self::MAX_REPLIES).contains(&steps.len())
    }

    fn uses_teacher(self) -> bool {
        matches!(self, Self::Teacher | Self::TeacherOffer)
    }

    fn validate_courses(steps: Option<&[Self]>, follow: bool) -> Result<(), String> {
        if follow && steps.is_none() {
            return Err("Following a planner course requires a defence line".into());
        }
        for step in steps.unwrap_or_default() {
            if matches!(step, Self::TeacherOffer) && !follow {
                return Err("A teacher offer requires line_follow_course".into());
            }
            if let Self::Offer { stock, action } = step
                && (!follow || stock == action)
            {
                return Err("An offer requires line_follow_course and a different action".into());
            }
        }
        Ok(())
    }

    // A continuation can change the attacker only after the recorded fork.
    fn validate_prefix(steps: &[Self], prefix: &[SelfPlayAction]) -> Result<(), String> {
        if !prefix.is_empty()
            && (prefix.len() != steps.len()
                || !matches!(steps.last(), Some(Self::Replay { .. }))
                || !steps[..steps.len() - 1]
                    .iter()
                    .all(|s| matches!(s, Self::Stock)))
        {
            return Err("Expected a complete attack prefix up to one replayed decision".into());
        }
        Ok(())
    }

    fn explore(edges: &[SelfPlayEdge], incumbent: usize, seed: u32) -> Option<usize> {
        // Sample the lower half of unvisited priors, outside the usual visit ordering.
        let mut pool: Vec<_> = edges
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                *i != incumbent
                    && e.visits == 0
                    && !matches!(e.action, SelfPlayAction::Hold | SelfPlayAction::Finish)
            })
            .collect();
        pool.sort_by(|(_, a), (_, b)| a.prior.total_cmp(&b.prior));
        let n = pool.len().div_ceil(2);
        (n > 0).then(|| pool[seed as usize % n].0)
    }

    fn verify_replays(steps: &[Self], frames: &[Value]) -> Result<(), String> {
        for (i, step) in steps.iter().enumerate() {
            let (stock, action, after) = match step {
                Self::Replay {
                    stock,
                    action,
                    after,
                } => (stock, action, Some(after)),
                Self::Offer { stock, action } => (stock, action, None),
                _ => continue,
            };
            let frame = frames
                .get(i)
                .ok_or("Defence replay did not reach requested turn")?;
            if frame["reply"] != i + 1
                || frame["stock"] != json!(stock)
                || frame["played"] != json!(action)
                || match after {
                    Some(key) => frame["after"] != json!(key),
                    None => frame["line_offered"] != true,
                }
            {
                return Err("Defence replay diverged from the recorded transition".into());
            }
        }
        Ok(())
    }

    fn choose(
        self,
        config: &Config,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
        stock: SelfPlayAction,
        baseline: usize,
    ) -> Result<SelfPlayAction, String> {
        let incumbent = edges
            .iter()
            .position(|e| e.action == stock)
            .ok_or("Missing planner action")?;
        if let Self::Replay {
            stock: expected,
            action,
            ..
        }
        | Self::Offer {
            stock: expected,
            action,
        } = self
        {
            if stock != expected
                || !edges.iter().any(|e| e.action == action)
                || (action != stock && pvp_last_raider_kill(config, &game.board)?.is_some())
            {
                return Err(
                    "Defence replay has a different stock reply or illegal alternative".into(),
                );
            }
            return Ok(action);
        }
        if matches!(
            self,
            Self::Stock | Self::PlanTrace | Self::PlanDeep | Self::PlanPair
        ) || edges.len() == 1
            || pvp_last_raider_kill(config, &game.board)?.is_some()
        {
            return Ok(stock);
        }
        let choice = match self {
            Self::Replay { .. } | Self::Offer { .. } => unreachable!("checked above"),
            Self::Teacher | Self::TeacherOffer => {
                return Err("Teacher action requires a separate search".into());
            }
            Self::Stock | Self::PlanTrace | Self::PlanDeep | Self::PlanPair => None,
            Self::Puct => Some(baseline),
            Self::Explore { seed } => Self::explore(edges, incumbent, seed),
            Self::Screen => raid_opening_plan_options_for(
                game,
                edges,
                incumbent,
                &raid_payout_approach_routes(config, game),
            )
            .first()
            .copied(),
            Self::Focus => {
                raid_formation_focus(config, game, edges, incumbent, None, true)?.map(|(_, i)| i)
            }
            Self::Shot | Self::Move | Self::Unvisited => edges
                .iter()
                .enumerate()
                .filter(|(i, e)| {
                    *i != incumbent
                        && match self {
                            Self::Shot => matches!(
                                e.action,
                                SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                            ),
                            Self::Move => matches!(e.action, SelfPlayAction::Move { .. }),
                            _ => {
                                e.visits == 0
                                    && !matches!(
                                        e.action,
                                        SelfPlayAction::Hold | SelfPlayAction::Finish
                                    )
                            }
                        }
                })
                .max_by(|(i, a), (j, b)| a.compare(b).then_with(|| j.cmp(i)))
                .map(|(i, _)| i),
        };
        Ok(choice.map_or(stock, |i| edges[i].action))
    }
}

// A single path in one JSONL arena. Its models, search budget and turn limit
// are fixed by the process. Never accept a board or history from a cache file.
#[derive(Default)]
struct RaidBranchPath {
    key: Option<[u8; 32]>,
    steps: Vec<RaidLineStep>,
    frames: Vec<Value>,
    trace: Vec<RaidDecisionTrace>,
    points: BTreeMap<usize, RaidBranchPoint>,
    reused: usize,
}

struct RaidBranchPoint {
    game: RaidGame,
    memory: SiegeMemory,
    first_repetition_ply: Option<usize>,
    planning_decisions: usize,
    plan_overrides: usize,
    building_guard_searches: usize,
    objective_priors: usize,
    native_reviews: Option<RaidNativeReviewCounts>,
}

impl RaidBranchPath {
    fn begin(
        &mut self,
        line: &str,
        steps: &[RaidLineStep],
        frames: &mut Vec<Value>,
        trace: &mut Vec<RaidDecisionTrace>,
    ) -> Result<(), String> {
        // Include the complete deployment, mission and all other request
        // options. A raid id alone does not identify a training position.
        let mut request: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        request
            .as_object_mut()
            .ok_or("Missing branch options")?
            .remove("defence_line");
        let key = Sha256::digest(serde_json::to_vec(&request).map_err(|e| e.to_string())?).into();
        if self.key != Some(key) {
            self.points.clear();
        }
        self.key = Some(key);
        // PlanTrace observes the stock reply. A stock frame cannot supply
        // the missing menu in the other direction.
        let shared = self
            .steps
            .iter()
            .zip(steps)
            .take_while(|(a, b)| {
                a == b || matches!((a, b), (RaidLineStep::PlanTrace, RaidLineStep::Stock))
            })
            .count();
        self.points.retain(|&n, _| n <= shared);
        self.steps = steps.to_vec();
        self.reused = 0;
        let Some((&n, _)) = self.points.last_key_value() else {
            self.frames.clear();
            self.trace.clear();
            return Ok(());
        };
        if self.frames.len() < n || self.trace.len() < 2 * n {
            return Err("Incomplete saved branch".into());
        }
        self.reused = n;
        self.frames.truncate(n);
        self.trace.truncate(2 * n);
        for (frame, step) in self.frames.iter_mut().zip(steps) {
            if matches!(step, RaidLineStep::Stock) {
                frame
                    .as_object_mut()
                    .ok_or("Missing branch frame")?
                    .remove("plan");
            }
        }
        *frames = std::mem::take(&mut self.frames);
        *trace = std::mem::take(&mut self.trace);
        Ok(())
    }

    fn save_at(&self, n: usize) -> bool {
        // Sparse opening snapshots, then each decision in the five-menu
        // window after an intervention. Bound the number of cloned histories.
        n > 0
            && n <= self.steps.len()
            && self.points.len() < 40
            && (n.is_multiple_of(12)
                || self.steps[n.saturating_sub(6)..n]
                    .iter()
                    .any(|s| !matches!(s, RaidLineStep::PlanTrace | RaidLineStep::Stock)))
    }
}

#[derive(Default)]
struct RaidObservers<'a, 'b> {
    branch: Option<&'a mut RaidBranchPath>,
    samples: Option<(&'a mut Vec<RaidPlanFork>, usize)>,
    teacher: Option<&'a mut RaidTeacher>,
    trace: Option<&'a mut Vec<RaidDecisionTrace>>,
    regression: Option<&'a mut RaidRegressionCapture<'b>>,
    outcomes: Option<&'a mut RaidOutcomeCollection>,
    contact_features: Option<&'a mut RaidContactFeatureProbe>,
    contact_anchor: Option<&'a RaidMatchedFork>,
    distillation: Option<&'a mut Vec<Value>>,
    attack_trajectory: Option<&'a mut Vec<RaidAttackTrajectorySample>>,
    attack_trajectory_plies: Option<&'a [usize]>,
    hq_fork: Option<(RaidNativeProbeOptions, &'a mut Option<RaidNativeHqFork>)>,
    stop_at_hq_fork: bool,
    trajectory_value: Option<&'a mut Vec<RaidValuePosition>>,
    trajectory_value_at: Option<(&'a BTreeSet<usize>, &'b LabSelfPlayValue)>,
    attack_probe: Option<RaidAuditProbe>,
    line_attack_prefix: &'a [SelfPlayAction],
    mine_attack_payouts: bool,
    trace_attack_memory: bool,
    counterplay_followup: Option<&'a mut RaidCounterplayFollowupRun>,
    counterplay_reply_risk: Option<&'a mut Option<RaidCounterplayReplyRisk>>,
    native_audit: Option<&'a mut RaidNativeAudit<'b>>,
    token_frames: Option<(&'a [usize], &'a mut Vec<Value>)>,
    defence_line: Option<(&'a [RaidLineStep], &'a mut Vec<Value>)>,
    line_follow_course: bool,
    line_value: bool,
    line_teacher: Option<&'a RaidLineTeacher>,
    native_handoffs: [Option<(usize, &'b std::sync::Arc<RaidSiegeModel>)>; 2],
    native_handoff_inputs: Option<&'a mut Vec<f64>>,
    native_course: Option<&'a mut RaidNativeCourse<'b>>,
    settle_at_stop: bool,
    repetition_challenges: usize,
}

#[derive(Deserialize)]
struct RaidNativeCourseRequest {
    defender: String,
    donor: String,
    #[serde(default)]
    fixed: bool,
    fixed_window: Option<RaidFixedCourseWindow>,
    #[serde(default)]
    skip_contacts: usize,
    #[serde(default)]
    tactical_veto: bool,
    #[serde(default)]
    observed_attack_context: bool,
    #[serde(default)]
    after_first_star: bool,
    #[serde(default)]
    verify_settlement: bool,
    #[serde(default)]
    review_opening: bool,
}

#[derive(Clone, Copy, Deserialize)]
struct RaidFixedCourseWindow {
    #[serde(default)]
    delay: usize,
    replies: usize,
}

struct RaidNativeCourse<'a> {
    donor: &'a std::sync::Arc<RaidSiegeModel>,
    fixed_window: Option<RaidFixedCourseWindow>,
    skip_contacts: usize,
    tactical_veto: bool,
    observed_attack_context: bool,
    after_first_star: bool,
    verification_archive: Option<&'a LabSelfPlayPolicy>,
    review_opening: bool,
    review: Option<RaidNativeCourseReview>,
}

#[derive(Serialize)]
struct RaidNativeCourseReview {
    ply: usize,
    attack: SelfPlayAction,
    chosen_rounds: usize,
    #[serde(skip_serializing_if = "is_zero_shots")]
    delayed_replies: usize,
    payouts: BTreeMap<usize, Vec<Option<RaidPayout>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_attack_goal: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    available_before_attack: Option<RaidPayout>,
}

#[derive(Deserialize)]
struct RaidContactFeatureProbe {
    ply: usize,
    actions: Vec<SelfPlayAction>,
    #[serde(default)]
    review: bool,
    #[serde(skip)]
    features: Vec<Vec<f32>>,
    #[serde(skip)]
    offered: Vec<RaidContactOffer>,
}

#[derive(Serialize)]
struct RaidContactOffer {
    action: SelfPlayAction,
    gate: RaidContactGate,
    features: Vec<f32>,
}

impl RaidContactFeatureProbe {
    fn capture(
        &mut self,
        config: &Config,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
        [selected, baseline]: [usize; 2],
        review: (&LabSelfPlayValue, DefenceCourse),
    ) -> Result<(), String> {
        if game.plies + 1 != self.ply {
            return Ok(());
        }
        if self.actions.first() != Some(&edges[selected].action) {
            return Err(format!("The reference move changed on ply {}", self.ply));
        }
        for action in &self.actions {
            let edge = edges
                .iter()
                .find(|edge| edge.action == *action)
                .ok_or_else(|| {
                    format!("Archived contact move is unavailable on ply {}", self.ply)
                })?;
            self.features.push(raid_outcome_features(
                config,
                game,
                edge,
                RaidOutcomeFeatures::ContactTrace,
            )?);
        }
        if self.review {
            let (value, course) = review;
            let current = edges[selected].action;
            let available = raid_payable_after_reply(config, game, current)?;
            for index in raid_continuation_options(edges, selected, baseline) {
                let edge = &edges[index];
                let gate = raid_contact_gate(
                    config,
                    game,
                    current,
                    edge.action,
                    available,
                    (LabRaidOutcomeStrategy::GuardedExchangePolicy, value, course),
                )?;
                let features =
                    raid_outcome_features(config, game, edge, RaidOutcomeFeatures::ContactTrace)?;
                self.offered.push(RaidContactOffer {
                    action: edge.action,
                    gate,
                    features,
                });
            }
        }
        Ok(())
    }
}

fn raid_continuation_options(
    edges: &[SelfPlayEdge],
    chosen: usize,
    search_choice: usize,
) -> Vec<usize> {
    let rank = |i: usize, j: usize| {
        edges[i]
            .visits
            .cmp(&edges[j].visits)
            .then(edges[i].prior.total_cmp(&edges[j].prior))
    };
    let mut alternatives = Vec::new();
    if search_choice != chosen {
        alternatives.push(search_choice);
    }
    let counterfire = (0..edges.len())
        .filter(|&i| i != chosen && !alternatives.contains(&i))
        .filter(|&i| {
            matches!(
                edges[i].action,
                SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
            )
        })
        .max_by(|&a, &b| rank(a, b));
    if let Some(i) = counterfire {
        alternatives.push(i);
    }
    if alternatives.len() < 2
        && let Some(i) = (0..edges.len())
            .filter(|&i| i != chosen && edges[i].visits > 0 && !alternatives.contains(&i))
            .max_by(|&a, &b| rank(a, b))
    {
        alternatives.push(i);
    }
    alternatives
}

fn raid_contact_probe(
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    chosen: usize,
    baseline: usize,
    stats: &RaidContinuationStats,
) -> bool {
    stats.checks == 0
        && game.plies >= 5
        && chosen != baseline
        && edges.iter().any(|edge| {
            matches!(
                edge.action,
                SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
            )
        })
}

fn raid_settlement_gain(
    current: &[RaidPayout],
    alternative: &[RaidPayout],
    vetoes: usize,
    minimum_improvements: usize,
) -> Option<i128> {
    let pairs = current.iter().zip(alternative);
    let ranked = current.len().checked_sub(vetoes)?;
    if current.len() != alternative.len() || pairs.clone().any(|(a, b)| b.honor > a.honor) {
        return None;
    }
    // The final continuations can veto a move. Earlier payouts rank the survivors.
    let ranked = pairs.take(ranked);
    if minimum_improvements > 0
        && ranked.clone().filter(|(a, b)| b.honor < a.honor).count() < minimum_improvements
    {
        return None;
    }
    Some(
        ranked
            .map(|(a, b)| i128::from(a.honor) - i128::from(b.honor))
            .sum(),
    )
}

fn raid_reuse_contact_anchor(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    choices: impl Iterator<Item = usize>,
    fork: &RaidMatchedFork,
    slot: Option<usize>,
    stats: &mut RaidContinuationStats,
) -> Result<usize, String> {
    if fork.ply != game.plies + 1 || !(2..=3).contains(&fork.branches.len()) {
        return Err("The cached first contact has a different ply or branch count".into());
    }
    let terms = game
        .board
        .pvp_honor_terms(config)
        .ok_or("Missing contact payout terms")?;
    let mut ranked = Vec::new();
    for (number, index) in choices.enumerate() {
        let edge = &edges[index];
        let Some(branch) = fork
            .branches
            .iter()
            .find(|branch| branch.action == edge.action)
        else {
            continue;
        };
        if number == 0 && branch.action != fork.branches[0].action {
            return Err("The first move of the cached contact has changed".into());
        }
        if branch.payouts.len() != 2
            || branch
                .payouts
                .iter()
                .any(|payout| terms.get(payout.stars as usize) != Some(&payout.honor))
            || branch.features
                != raid_outcome_features(config, game, edge, RaidOutcomeFeatures::Relational)?
        {
            return Err(format!("Cached contact differs on ply {}", fork.ply));
        }
        ranked.push((index, branch));
    }
    if ranked.len() != fork.branches.len() || ranked[0].1.action != fork.branches[0].action {
        return Err("Cached first contact alternatives changed".into());
    }
    let reference = &ranked[0].1.payouts;
    let mut best = (0, ranked[0]);
    for (index, branch) in ranked.iter().skip(1).copied() {
        if let Some(gain) = raid_settlement_gain(reference, &branch.payouts, 0, 0)
            && gain > best.0
        {
            best = (gain, (index, branch));
        }
    }
    let (_, (index, branch)) = best;
    if fork.selected.is_some_and(|action| action != branch.action) {
        return Err("Cached first contact has a different verified decision".into());
    }
    stats.checks += 1;
    stats.cached_anchor = true;
    stats.replacements += usize::from(index != ranked[0].0);
    stats.matched_honor = slot.map(|i| branch.payouts[i].honor);
    stats.matched_fork = Some(RaidMatchedFork {
        selected: Some(branch.action),
        ..fork.clone()
    });
    Ok(index)
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RaidContactGate {
    Allowed,
    PayableStar,
    ChargePlan,
    GuardLoss,
    PayoutPlan,
}

fn raid_contact_gate(
    config: &Config,
    game: &RaidGame,
    current: SelfPlayAction,
    proposed: SelfPlayAction,
    available: u32,
    (strategy, value, course): (LabRaidOutcomeStrategy, &LabSelfPlayValue, DefenceCourse),
) -> Result<RaidContactGate, String> {
    let remaining = raid_payable_after_reply(config, game, proposed)?;
    if remaining > available {
        return Ok(RaidContactGate::PayableStar);
    }
    match (strategy, proposed) {
        (
            LabRaidOutcomeStrategy::GuardedContactPolicy
            | LabRaidOutcomeStrategy::GuardedExchangePolicy
            | LabRaidOutcomeStrategy::TacticalPolicy
            | LabRaidOutcomeStrategy::GuardedTacticalPolicy
            | LabRaidOutcomeStrategy::SelectiveTacticalPolicy
            | LabRaidOutcomeStrategy::PressureTacticalPolicy
            | LabRaidOutcomeStrategy::WideTacticalPolicy
            | LabRaidOutcomeStrategy::GuardedWideTacticalPolicy
            | LabRaidOutcomeStrategy::ThreatTacticalPolicy,
            SelfPlayAction::Charge { .. },
        ) => {
            if !raid_keeps_defence_plan(
                config,
                value,
                game,
                course,
                current,
                proposed,
                RaidPlanSearchMode::Siege { shortlist: false },
            )? {
                return Ok(RaidContactGate::ChargePlan);
            }
        }
        (
            LabRaidOutcomeStrategy::GuardedExchangePolicy
            | LabRaidOutcomeStrategy::TacticalPolicy
            | LabRaidOutcomeStrategy::GuardedTacticalPolicy
            | LabRaidOutcomeStrategy::SelectiveTacticalPolicy
            | LabRaidOutcomeStrategy::PressureTacticalPolicy
            | LabRaidOutcomeStrategy::WideTacticalPolicy
            | LabRaidOutcomeStrategy::GuardedWideTacticalPolicy
            | LabRaidOutcomeStrategy::ThreatTacticalPolicy,
            SelfPlayAction::Shot { .. },
        ) => {
            let loss = raid_immediate_guard_loss(config, &game.board, proposed)?;
            if loss != (false, 0.)
                && loss > raid_immediate_guard_loss(config, &game.board, current)?
            {
                return Ok(RaidContactGate::GuardLoss);
            }
        }
        (LabRaidOutcomeStrategy::GuardedWideTacticalPolicy, SelfPlayAction::Move { actor, .. })
            if remaining == available
                && raid_uncompensated_guard_loss(
                    config,
                    &game.board,
                    current,
                    proposed,
                    actor,
                )? =>
        {
            return Ok(RaidContactGate::GuardLoss);
        }
        _ => {}
    }
    if strategy.guards_payout()
        && game
            .board
            .pvp_score()
            .is_some_and(|score| score.headquarters)
        && (strategy == LabRaidOutcomeStrategy::GuardedTacticalPolicy
            || raid_loses_building_counterfire(config, game, current, proposed)?)
        && !raid_keeps_defence_plan(
            config,
            value,
            game,
            course,
            current,
            proposed,
            RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::Payout),
        )?
    {
        return Ok(RaidContactGate::PayoutPlan);
    }
    Ok(RaidContactGate::Allowed)
}

fn raid_contact_choice(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    chosen: usize,
    alternatives: impl IntoIterator<Item = usize>,
    model: &LabRaidOutcomeModel,
    review: (LabRaidOutcomeStrategy, &LabSelfPlayValue, DefenceCourse),
) -> Result<usize, String> {
    if !model.comparative() {
        return Err("The contact policy needs an outcome comparison model".into());
    }
    let original = raid_outcome_features(config, game, &edges[chosen], model.features())?;
    let available = raid_payable_after_reply(config, game, edges[chosen].action)?;
    let mut best = (0.62, chosen);
    for i in alternatives {
        let candidate = raid_outcome_features(config, game, &edges[i], model.features())?;
        let gain = model.preference(&candidate, &original);
        if !gain.is_finite()
            || gain <= best.0
            || raid_contact_gate(
                config,
                game,
                edges[chosen].action,
                edges[i].action,
                available,
                review,
            )? != RaidContactGate::Allowed
        {
            continue;
        }
        best = (gain, i);
    }
    Ok(best.1)
}

impl RaidMatch<'_> {
    fn play(
        &self,
        game: RaidGame,
        samples: Option<(&mut Vec<RaidPlanFork>, usize)>,
    ) -> Result<RaidGameResult, String> {
        self.play_with_teacher(game, samples, None, None, None, None)
    }

    fn play_with_teacher(
        &self,
        game: RaidGame,
        samples: Option<(&mut Vec<RaidPlanFork>, usize)>,
        teacher: Option<&mut RaidTeacher>,
        trace: Option<&mut Vec<RaidDecisionTrace>>,
        regression: Option<&mut RaidRegressionCapture<'_>>,
        outcomes: Option<&mut RaidOutcomeCollection>,
    ) -> Result<RaidGameResult, String> {
        self.play_resumed(
            game,
            RaidResume::default(),
            RaidObservers {
                samples,
                teacher,
                trace,
                regression,
                outcomes,
                ..Default::default()
            },
        )
    }

    fn play_resumed(
        &self,
        mut game: RaidGame,
        RaidResume {
            mut subtree,
            mut defence_course,
            native_memory,
            mut learned_goal,
        }: RaidResume,
        RaidObservers {
            mut branch,
            mut samples,
            mut teacher,
            mut trace,
            mut regression,
            mut outcomes,
            mut contact_features,
            mut contact_anchor,
            mut distillation,
            mut attack_trajectory,
            attack_trajectory_plies,
            mut hq_fork,
            stop_at_hq_fork,
            mut trajectory_value,
            trajectory_value_at,
            attack_probe,
            line_attack_prefix,
            mine_attack_payouts,
            trace_attack_memory,
            mut counterplay_followup,
            counterplay_reply_risk,
            mut native_audit,
            mut token_frames,
            mut defence_line,
            line_follow_course,
            line_value,
            line_teacher,
            native_handoffs,
            mut native_handoff_inputs,
            mut native_course,
            settle_at_stop,
            repetition_challenges,
        }: RaidObservers<'_, '_>,
    ) -> Result<RaidGameResult, String> {
        let c = self.config;
        let record_costs = game.plies == 0
            && line_value
            && defence_line.as_ref().is_some_and(|(steps, _)| {
                !line_follow_course
                    || (line_teacher.is_some()
                        && steps.iter().all(|s| matches!(s, RaidLineStep::PlanTrace)))
            });
        let mut command_costs = Vec::new();
        let mut contest_report = self
            .attack_export
            .attack_contest
            .map(|_| RaidContestReport::default());
        // Clone the archived weights once per match. A native turn owns its
        // config and is reconstructed after each recorded defensive reply.
        let opponent = self.attack_export.opponent;
        // The probe changes only the fresh teacher tree. Enabling the normal
        // opponent option would also change the played prefix and stock menu.
        let teacher_prior =
            if line_teacher.is_some_and(|t| t.menu_probe == Some(RaidMenuProbe::ActorReplies)) {
                let RaidPilot::ArchivedAttack(actor) = self.pilots[0] else {
                    return Err("Actor reply probe needs archived_attack".into());
                };
                Some(std::sync::Arc::new(actor.clone()))
            } else {
                None
            };
        let attack_prior = if opponent != RaidOpponentMode::Off || self.attack_export.attack_stars {
            let [
                RaidPilot::ArchivedAttack(actor),
                RaidPilot::NativeDefence(Some(_)),
            ] = self.pilots
            else {
                return Err(
                    "Attack search options need archived_attack against native Siege".into(),
                );
            };
            opponent
                .enables(SelfPlaySide::Defence)
                .then(|| std::sync::Arc::new(actor.clone()))
        } else {
            None
        };
        // Change just the attack tree, including its terminal scores. Keep
        // actual payouts, trajectory labels and the native defender unchanged.
        let attack_search = self.attack_export.attack_stars.then(|| {
            let mut cfg = c.clone();
            cfg.lab_pvp_evaluation = RaidEvaluationTerms::Stars;
            cfg
        });
        let mut native = if let RaidPilot::NativeDefence(model) = self.pilots[1] {
            if (game.side != SelfPlaySide::Attack && self_play_terminal(&game.board).is_none())
                || regression.is_some()
                || matches!(
                    self.pilots[0],
                    RaidPilot::GreedyRoutes | RaidPilot::GreedyArchivedAttack(_)
                )
            {
                return Err("Native PvP matches need complete attacker turns".into());
            }
            let mut defence = RaidNativeDefence::new(c, model)?;
            if let Some(memory) = native_memory {
                defence.resume(memory)?;
            }
            Some(defence)
        } else {
            None
        };
        if (mine_attack_payouts || matches!(self.pilots[0], RaidPilot::PayoutSearchAttack(..)))
            && native.is_none()
        {
            return Err("Attack payout search requires a native PvP defender".into());
        }
        let mut rng = SelfPlayRng(0);
        let mut sampled = [false; 2];
        let mut planning_decisions = 0;
        let mut plan_overrides = 0;
        let mut pursuit_replacements = 0;
        let mut settlement_attack_path = Vec::new();
        let mut payout_search_ply = None;
        let mut mined_attack: Option<(RaidMinedAttack, RaidSettlementLine<'_>)> = None;
        let mut reply_choices = Vec::new();
        let mut reply_inputs = Vec::new();
        let mut attack_prefix = Vec::new();
        let mut attack_windows = BTreeSet::new();
        let mut merged_volleys = 0;
        let mut siege_proposals = 0;
        let mut siege_overrides = 0;
        let mut building_guard_searches = 0;
        let mut objective_priors = 0;
        let mut native_reviews = None;
        let mut defence_micros = Vec::new();
        let mut deep_search = RaidDeepStats::default();
        let mut continuation_search = RaidContinuationStats::default();
        let mut last_endgame = None;
        let mut counterplay_tactics_checked = false;
        let mut counterplay_payout_checked = false;
        let mut reviewed_phases = BTreeSet::new();
        let mut active_attacker = self.pilots[0];
        let mut repeated = 0;
        let mut first_repetition_ply = None;
        if let Some(path) = branch.as_ref()
            && let Some(point) = path.points.get(&path.reused)
        {
            first_repetition_ply = point.first_repetition_ply;
            planning_decisions = point.planning_decisions;
            plan_overrides = point.plan_overrides;
            building_guard_searches = point.building_guard_searches;
            objective_priors = point.objective_priors;
            native_reviews = point.native_reviews.clone();
            if self.measure_defence {
                defence_micros.resize(path.reused, 0);
            }
        }
        let mut course_restore = None;
        let mut course_start = None;
        let mut trajectory_prefix =
            if attack_trajectory.is_some() && self.attack_export.full_attack_trajectory {
                let mut sha = Sha256::new();
                sha.update(serde_json::to_vec(&game.board).map_err(|e| e.to_string())?);
                Some(sha)
            } else {
                None
            };
        let mut attack_history = (native.is_some()
            && RAID_SEARCH_REUSE.with(|state| {
                state
                    .borrow()
                    .as_ref()
                    .is_some_and(|cache| cache.share_attack)
            }))
        .then(|| raid_attack_history_fingerprint(&game.history));
        let stop = loop {
            let position = self_play_position(&game.board, game.side);
            let controller = raid_controller_key(&game, native.as_ref(), &position);
            let fingerprint = attack_history
                .as_mut()
                .map(|state| (state, raid_position_key(&position)));
            let count = game.history.entry(position).or_default();
            *count = count.saturating_add(1);
            if let Some((state, position)) = fingerprint {
                let mut sha = Sha256::new();
                sha.update([1]);
                sha.update(*state);
                sha.update(position);
                sha.update([*count]);
                *state = sha.finalize().into();
            }
            let visits = raid_controller_visits(&mut game.memory, controller, *count);
            let stop = RaidStop::at(&game.board, game.plies, self.limit, visits);
            if stop == Some(RaidStop::Repetition)
                && visits < self.attack_export.repetition_visits.unwrap_or(3)
            {
                // Fall through and play this ply. Restarting the loop here
                // would count the unchanged position twice without a command.
                first_repetition_ply.get_or_insert(game.plies);
            } else if let Some(stop) = stop {
                if stop == RaidStop::Repetition
                    && repeated < repetition_challenges
                    && let Some(challenger) = active_attacker.after_repetition()
                {
                    // The defender keeps the history recorded by its live
                    // controller. Only the attacker's search and goal restart.
                    active_attacker = challenger;
                    repeated += 1;
                    game.memory.attack = RaidAttackPlan::default();
                    game.history.clear();
                    game.memory.controller_visits.clear();
                    if let Some(state) = &mut attack_history {
                        *state = raid_attack_history_fingerprint(&game.history);
                    }
                    subtree = SelfPlayNode::default();
                    continue;
                }
                break stop;
            }
            let revisited = *count >= 2;
            let mut plans = Vec::new();
            let role = usize::from(game.side == SelfPlaySide::Defence);
            let pilot = [active_attacker, self.pilots[1]][role].at_ply(game.plies);
            if let Some(samples) = trajectory_value.as_deref_mut()
                && trajectory_value_at
                    .map_or(game.plies < 8 || game.plies % 24 < 2, |(plies, _)| {
                        plies.contains(&game.plies)
                    })
            {
                let value = trajectory_value_at.map_or(self.value, |(_, value)| value);
                let mut base = self_play_reply_value_inputs(&game.board, game.side, value);
                base.extend(raid_objective_inputs(c, &game.board, game.side));
                samples.push(RaidValuePosition {
                    ply: game.plies,
                    side: game.side,
                    base,
                    prior: value
                        .pvp_probabilities(c, &game.board, game.side)
                        .ok_or("PvP trajectories require a value prior")?,
                    patches: if trajectory_value_at.is_some() {
                        Vec::new()
                    } else {
                        pvp_value_patches(c, &game.board)
                    },
                });
            }
            if role == 1
                && let Some(samples) = distillation.as_deref_mut()
                && (game.plies <= 5 || game.plies % 8 == 3)
            {
                let policy = archive_plan_policy(
                    c,
                    game.clone(),
                    (self.value, self.policy),
                    defence_course,
                )?;
                if !policy.is_null() {
                    samples.push(json!({"ply": game.plies + 1, "policy": policy}));
                }
            }
            let decision_started =
                (self.measure_defence && role == 1).then(std::time::Instant::now);
            if matches!(pilot, RaidPilot::Garrison) {
                game.memory
                    .garrison
                    .play(c, &mut game.board, game.side, None)?;
                if let Some(started) = decision_started {
                    defence_micros.push(started.elapsed().as_micros() as u64);
                }
                game.advance();
                subtree = SelfPlayNode::default();
                continue;
            }

            let (model, policy) = pilot.models((self.value, self.policy));
            if matches!(
                pilot,
                RaidPilot::GreedyRoutes | RaidPilot::GreedyArchivedAttack(_)
            ) {
                let mut root = SelfPlayNode::default();
                root.expand(c, &game.board, game.side);
                if let RaidPilot::GreedyArchivedAttack(archived) = pilot {
                    let priors = archived.archived_reply_priors(c, &game.board, &root.edges);
                    for (edge, prior) in root.edges.iter_mut().zip(priors) {
                        edge.prior = prior;
                    }
                }
                let baseline =
                    raid_best_edge(&root.edges, |_| true).ok_or("Missing attack action")?;
                let chosen = if matches!(pilot, RaidPilot::GreedyRoutes) || revisited {
                    game.memory
                        .attack
                        .choose(c, &game.board, &root.edges, baseline)?
                } else {
                    baseline
                };
                game.apply(c, root.edges[chosen].action)?;
                subtree = SelfPlayNode::default();
                continue;
            }
            let (mut root, _) = self_play_root(
                c,
                &game.board,
                game.side,
                subtree,
                Some(policy),
                false,
                &mut rng,
            );
            if let RaidPilot::ArchivedGroupedAttack(_, mode) = pilot {
                merged_volleys += raid_merge_stationary_volleys(&game.board, &mut root.edges, mode);
            }
            if let RaidPilot::FocusedAttack(_, _, focus, history) = pilot {
                focus.reweight(&game.board, &mut root.edges, history);
            }
            let reply_model = if let RaidPilot::OpponentAware(policy) = pilot {
                Some(policy)
            } else if opponent.enables(SelfPlaySide::Attack) {
                let defence = native
                    .as_ref()
                    .and_then(|d| d.model)
                    .ok_or("Missing native opponent")?;
                Some(&defence.policy)
            } else {
                None
            };
            let budget = match pilot {
                RaidPilot::ArchivedAttack(_)
                | RaidPilot::ArchivedGroupedAttack(..)
                | RaidPilot::ArchivedAttackSettlement(_) => self
                    .attack_export
                    .archived_budget
                    .unwrap_or_else(|| self.budget.div_ceil(2)),
                RaidPilot::Budgeted(simulations, _) => simulations,
                RaidPilot::StressAttack(_, _, simulations)
                | RaidPilot::PayoutSearchAttack(_, _, simulations)
                | RaidPilot::StrategicAttack(_, _, simulations, _)
                | RaidPilot::LearnedGoalAttack(_, _, simulations, _)
                | RaidPilot::PursueStars(_, _, simulations, _) => simulations,
                _ => self.budget,
            };
            // The native defender resets the attack subtree after each reply.
            // A plain archived PUCT search backs up only a value on the first
            // visit. Build the leaf's actions if the search returns to it.
            root.defer_leaf_moves = game.side == SelfPlaySide::Attack
                && matches!(pilot, RaidPilot::ArchivedAttack(_))
                && native.is_some()
                && reply_model.is_none()
                && model.teacher_worker.is_none()
                && model.reply_threat.is_none()
                && c.lab_search_repair.is_none();
            // At a locked, unobserved ply we only need the legal edge. The
            // normal application path still checks the board, history and
            // controller memory. Requested targets keep the full search.
            let locked = self.attack_export.replay_targets_only
                && matches!(pilot, RaidPilot::ArchivedAttack(_))
                && native.is_some()
                && attack_trajectory.is_some()
                && attack_trajectory_plies.is_some_and(|p| !p.contains(&(game.plies + 1)));
            let mut baseline = if locked {
                let action = line_attack_prefix
                    .get(game.plies / 2)
                    .ok_or("Missing locked attack action")?;
                root.edges
                    .iter()
                    .position(|edge| edge.action == *action)
                    .ok_or("Illegal locked attack action")?
            } else if budget == 0 {
                raid_best_edge(&root.edges, |_| true).ok_or("Missing defence action")?
            } else if game.side == SelfPlaySide::Attack
                && native.is_some()
                && matches!(
                    pilot,
                    RaidPilot::StressAttack(..)
                        | RaidPilot::StrategicAttack(..)
                        | RaidPilot::LearnedGoalAttack(..)
                )
            {
                raid_native_attack_search(
                    c,
                    &mut game,
                    &mut root,
                    (model, policy),
                    budget,
                    attack_history,
                )?
            } else if let Some(trial) = self.attack_export.attack_contest
                && (game.plies == 0 || trial == RaidAttackContest::Whole)
            {
                if budget != 32
                    || native.is_none()
                    || !matches!(pilot, RaidPilot::ArchivedAttack(_))
                {
                    return Err(
                        "Attack contest requires archived attack against native Siege".into(),
                    );
                }
                raid_contest_search(
                    attack_search.as_ref().unwrap_or(c),
                    &mut game,
                    &mut root,
                    (model, reply_model),
                    trial,
                    contest_report.as_mut().unwrap(),
                )?
            } else {
                raid_search_with_reply(
                    attack_search.as_ref().unwrap_or(c),
                    &game.board,
                    game.side,
                    &mut root,
                    &mut game.history,
                    (model, reply_model),
                    budget,
                )?
            };
            if game.side == SelfPlaySide::Defence
                && let Some(teacher) = teacher.as_deref_mut()
                && game.plies >= teacher.next_ply
                && teacher.positions.len() < 8
                && root.edges.len() > 1
            {
                let deep = raid_search_continue(
                    c,
                    &game.board,
                    game.side,
                    &mut root,
                    &mut game.history,
                    (model, reply_model),
                    teacher.depth - budget,
                )?;
                teacher.record(c, &game, (model, policy), &root, baseline, deep)?;
                baseline = deep;
            }
            let options = match pilot {
                RaidPilot::LearnedGoalAttack(_, _, _, goals)
                    if game.side == SelfPlaySide::Attack =>
                {
                    let strategy = learned_goal.strategy(&game.board, goals);
                    let chosen = strategy.choose(
                        c,
                        &game.board,
                        &root.edges,
                        baseline,
                        &mut game.memory.attack,
                        revisited,
                    )?;
                    planning_decisions += usize::from(chosen.target.is_some());
                    plan_overrides += usize::from(chosen.edge != baseline);
                    Some(vec![chosen])
                }
                RaidPilot::StrategicAttack(_, _, _, strategy)
                    if game.side == SelfPlaySide::Attack =>
                {
                    let chosen = strategy.choose(
                        c,
                        &game.board,
                        &root.edges,
                        baseline,
                        &mut game.memory.attack,
                        revisited,
                    )?;
                    planning_decisions += usize::from(chosen.target.is_some());
                    plan_overrides += usize::from(chosen.edge != baseline);
                    Some(vec![chosen])
                }
                RaidPilot::ArchivedAttack(_)
                | RaidPilot::ArchivedGroupedAttack(..)
                | RaidPilot::ArchivedAttackSettlement(_)
                    if revisited =>
                {
                    Some(raid_commitment_options(
                        c,
                        &game.board,
                        &root.edges,
                        baseline,
                        &mut game.memory.attack,
                        revisited,
                    )?)
                }
                RaidPilot::Committed(_) => Some(raid_commitment_options(
                    c,
                    &game.board,
                    &root.edges,
                    baseline,
                    &mut game.memory.attack,
                    revisited,
                )?),
                RaidPilot::Learned(_)
                | RaidPilot::Reference(_, _)
                | RaidPilot::StressAttack(..)
                | RaidPilot::PayoutSearchAttack(..)
                | RaidPilot::PursueStars(..)
                | RaidPilot::FocusedAttack(..)
                    if game.side == SelfPlaySide::Attack =>
                {
                    Some(raid_commitment_options(
                        c,
                        &game.board,
                        &root.edges,
                        baseline,
                        &mut game.memory.attack,
                        revisited,
                    )?)
                }
                RaidPilot::Learned(_) => Some(raid_defence_options(
                    c,
                    &game.board,
                    &root.edges,
                    baseline,
                    &mut game.memory,
                    model
                        .raid_plan_head
                        .as_ref()
                        .is_some_and(|head| head.defence_commitment),
                )?),
                RaidPilot::DefencePlan => Some(raid_defence_options(
                    c,
                    &game.board,
                    &root.edges,
                    baseline,
                    &mut game.memory,
                    true,
                )?),
                RaidPilot::Search if samples.is_some() && game.side == SelfPlaySide::Defence => {
                    Some(raid_defence_options(
                        c,
                        &game.board,
                        &root.edges,
                        baseline,
                        &mut game.memory,
                        false,
                    )?)
                }
                _ => None,
            };
            let head = match pilot {
                RaidPilot::Committed(head) => head,
                RaidPilot::Learned(model) => model
                    .raid_plan_head
                    .as_ref()
                    .filter(|head| game.side == SelfPlaySide::Defence || head.commitment),
                _ => None,
            };
            let option = if let Some(options) = &options {
                if let Some(head) = head.filter(|_| options.len() > 1) {
                    raid_rank_options(
                        c,
                        &game.board,
                        game.side,
                        &root.edges,
                        options,
                        &game.memory,
                        head,
                    )?
                } else {
                    options[0]
                }
            } else {
                let edge = match pilot {
                    RaidPilot::Budgeted(_, Some(policy)) => {
                        planning_decisions += 1;
                        let index = raid_plan_policy_choice(
                            c,
                            &game,
                            &root.edges,
                            baseline,
                            &mut defence_course,
                            policy,
                        )?;
                        plan_overrides += usize::from(index != baseline);
                        index
                    }
                    RaidPilot::PlanSearch
                    | RaidPilot::AdaptivePlanSearch
                    | RaidPilot::SiegePlanSearch { .. }
                    | RaidPilot::SiegeExperiment(_)
                    | RaidPilot::OutcomeRanker(_, _)
                    | RaidPilot::EndgameTeacher(_)
                    | RaidPilot::ContactTeacher(..) => {
                        planning_decisions += 1;
                        let deep =
                            matches!(pilot, RaidPilot::SiegeExperiment(RaidSiegeExperiment::Deep));
                        let mut choice = raid_plan_choice(
                            c,
                            model,
                            &game,
                            &root.edges,
                            baseline,
                            &mut defence_course,
                            RaidPlanOptions {
                                mode: match pilot {
                                    RaidPilot::AdaptivePlanSearch => RaidPlanSearchMode::Adaptive,
                                    RaidPilot::SiegePlanSearch { shortlist } => {
                                        RaidPlanSearchMode::Siege { shortlist }
                                    }
                                    RaidPilot::SiegeExperiment(RaidSiegeExperiment::Deep) => {
                                        RaidPlanSearchMode::Siege { shortlist: false }
                                    }
                                    RaidPilot::SiegeExperiment(experiment) => {
                                        RaidPlanSearchMode::SiegeExperiment(experiment)
                                    }
                                    RaidPilot::OutcomeRanker(_, _) => {
                                        RaidPlanSearchMode::Siege { shortlist: false }
                                    }
                                    RaidPilot::EndgameTeacher(_)
                                    | RaidPilot::ContactTeacher(..) => {
                                        RaidPlanSearchMode::Siege { shortlist: false }
                                    }
                                    _ => RaidPlanSearchMode::Fixed,
                                },
                                extra_course: None,
                                search_attacker_reply: None,
                                outcome_ranker: match pilot {
                                    RaidPilot::OutcomeRanker(model, strategy)
                                        if !strategy.contact_only() =>
                                    {
                                        Some((model, strategy))
                                    }
                                    _ => None,
                                },
                                trace: trace.is_some().then_some(&mut plans),
                            },
                        )?;
                        if deep {
                            let next = raid_deep_choice(
                                RaidSearch {
                                    config: c,
                                    value: model,
                                    game: &game,
                                },
                                &root.edges,
                                baseline,
                                choice.edge,
                                defence_course,
                                &mut deep_search,
                            )?;
                            if next != choice.edge {
                                defence_course = None;
                                choice.edge = next;
                            }
                        }
                        if let RaidPilot::EndgameTeacher(opponent) = pilot
                            && let [raider] = game.board.own().as_slice()
                            && game.board.pvp_can_finish()
                            && continuation_search.checks < 6
                        {
                            let victim = &game.board.units[*raider];
                            let score = game.board.pvp_score().ok_or("Missing endgame score")?;
                            let stage = (victim.hp, score.destroyed);
                            if last_endgame != Some(stage) {
                                last_endgame = Some(stage);
                                let next = self.verify_continuation(
                                    &game,
                                    &root.edges,
                                    RaidContinuationRequest {
                                        chosen: choice.edge,
                                        opponent,
                                        alternatives: raid_continuation_options(
                                            &root.edges,
                                            choice.edge,
                                            baseline,
                                        ),
                                        limit: (game.plies + 25).min(self.limit),
                                        replay: RaidContinuationReplay::Fast,
                                        record_tactics: false,
                                        minimum_improvements: 0,
                                    },
                                    &mut continuation_search,
                                )?;
                                if next != choice.edge {
                                    defence_course = None;
                                    choice.edge = next;
                                }
                            }
                        }
                        if let RaidPilot::ContactTeacher(opponent, depth) = pilot {
                            let mut searched_opening = false;
                            if let RaidTeacherDepth::Wide(teacher) = depth
                                && teacher.precontact_plans
                                && continuation_search.opening_review.is_none()
                                && continuation_search.checks == 0
                                && game.plies < 10
                                && !raid_contact_probe(
                                    &game,
                                    &root.edges,
                                    choice.edge,
                                    baseline,
                                    &continuation_search,
                                )
                            {
                                let alternatives =
                                    raid_opening_plan_options(c, &game, &root.edges, choice.edge);
                                if !alternatives.is_empty() {
                                    let options = alternatives.len();
                                    let mut opening = RaidContinuationStats::default();
                                    let (value, policy) = teacher.attacker;
                                    let next = self.verify_continuation(
                                        &game,
                                        &root.edges,
                                        RaidContinuationRequest {
                                            chosen: choice.edge,
                                            alternatives,
                                            opponent,
                                            limit: self.limit,
                                            replay: RaidContinuationReplay::Matched {
                                                course: defence_course,
                                                extra_attacker: Some(RaidPilot::Reference(
                                                    value, policy,
                                                )),
                                                verification: RaidAttackVerification::ObjectiveVeto,
                                                archive_veto: teacher.opening_archive_veto,
                                            },
                                            record_tactics: false,
                                            minimum_improvements: 0,
                                        },
                                        &mut opening,
                                    )?;
                                    let replaced = next != choice.edge;
                                    continuation_search.opening_review = Some(RaidOpeningReview {
                                        ply: game.plies + 1,
                                        options,
                                        rollouts: opening.rollouts,
                                        replaced,
                                        fork: opening.matched_fork,
                                    });
                                    searched_opening = true;
                                    if replaced {
                                        choice.edge = next;
                                        defence_course = None;
                                        contact_anchor = None;
                                    }
                                }
                            }
                            let counterplay = matches!(depth, RaidTeacherDepth::Counterplay(..));
                            let selective = matches!(depth, RaidTeacherDepth::SelectiveThreat(..));
                            let student_positions =
                                matches!(depth, RaidTeacherDepth::StudentPositions(..));
                            let threat = matches!(depth, RaidTeacherDepth::Threat(..)) || selective;
                            let wide = matches!(
                                depth,
                                RaidTeacherDepth::Wide(..) | RaidTeacherDepth::Threat(.., true)
                            ) || student_positions;
                            let one_change = matches!(
                                depth,
                                RaidTeacherDepth::Wide(RaidWideTeacher {
                                    one_change: true,
                                    ..
                                })
                            );
                            let opening_replaced = continuation_search
                                .opening_review
                                .as_ref()
                                .is_some_and(|review| review.replaced);
                            let regular_review =
                                !searched_opening && !(one_change && opening_replaced);
                            let review_new_phases = matches!(
                                depth,
                                RaidTeacherDepth::Wide(RaidWideTeacher {
                                    review_new_phases: true,
                                    ..
                                })
                            ) && (!one_change
                                || continuation_search.replacements == 0);
                            let phase = review_new_phases.then(|| {
                                (
                                    game.board.pvp_score().map_or(0, |score| score.stars),
                                    game.board.own().len(),
                                )
                            });
                            let first = regular_review
                                && raid_contact_probe(
                                    &game,
                                    &root.edges,
                                    choice.edge,
                                    baseline,
                                    &continuation_search,
                                );
                            let verify_first = first
                                && matches!(
                                    depth,
                                    RaidTeacherDepth::SelectiveThreat(.., true)
                                        | RaidTeacherDepth::Wide(RaidWideTeacher {
                                            verify_first_contact: true,
                                            ..
                                        })
                                );
                            let before_contact = threat
                                && continuation_search.checks == 0
                                && !first
                                && game.plies >= 5;
                            let can_review_again = continuation_search.checks == 1
                                && (!one_change || continuation_search.replacements == 0)
                                && (wide
                                    || matches!(depth, RaidTeacherDepth::AnchoredTactics(..))
                                    || selective && continuation_search.replacements == 0);
                            let new_phase = (2..4).contains(&continuation_search.checks)
                                && phase.is_some_and(|phase| !reviewed_phases.contains(&phase));
                            let late = regular_review
                                && (before_contact
                                    || can_review_again
                                    || new_phase
                                    || counterplay && continuation_search.checks > 0);
                            let mut alternatives = if first && student_positions {
                                // Preserve the deployed student's first-contact policy when collecting its later positions.
                                continuation_search.checks += 1;
                                Vec::new()
                            } else if first {
                                raid_continuation_options(&root.edges, choice.edge, baseline)
                            } else if late && (wide || threat) {
                                raid_wide_teacher_options(
                                    c,
                                    &game,
                                    &root.edges,
                                    [choice.edge, baseline],
                                    defence_course,
                                )?
                            } else if late {
                                let mut options = if !counterplay || !counterplay_tactics_checked {
                                    raid_late_teacher_options(
                                        c,
                                        &game.board,
                                        &root.edges,
                                        choice.edge,
                                    )?
                                } else {
                                    Vec::new()
                                };
                                counterplay_tactics_checked |= counterplay && !options.is_empty();
                                if counterplay
                                    && !counterplay_payout_checked
                                    && let Some(index) = raid_late_payout_option(
                                        c,
                                        &game,
                                        &root.edges,
                                        [choice.edge, baseline],
                                        defence_course,
                                        &[],
                                    )?
                                {
                                    if !options.contains(&index) {
                                        options.push(index);
                                    }
                                    counterplay_payout_checked = true;
                                }
                                options
                            } else if matches!(depth, RaidTeacherDepth::MatchedTactics)
                                && continuation_search.checks == 1
                            {
                                raid_tactical_window(c, &game.board, &root.edges, choice.edge)?
                                    .map_or_else(Vec::new, |alternative| {
                                        raid_continuation_options(
                                            &root.edges,
                                            choice.edge,
                                            alternative,
                                        )
                                    })
                            } else {
                                Vec::new()
                            };
                            if !alternatives.is_empty()
                                && let RaidTeacherDepth::StudentPositions(.., Some(student)) = depth
                            {
                                let review = (
                                    LabRaidOutcomeStrategy::WideTacticalPolicy,
                                    model,
                                    defence_course.unwrap_or(DefenceCourse::Tactical),
                                );
                                let proposed = raid_contact_choice(
                                    c,
                                    &game,
                                    &root.edges,
                                    choice.edge,
                                    alternatives.iter().copied(),
                                    student,
                                    review,
                                )?;
                                if proposed == choice.edge {
                                    continuation_search.checks += 1;
                                    alternatives.clear();
                                } else {
                                    continuation_search.student_proposal =
                                        Some(root.edges[proposed].action);
                                }
                            }
                            if !alternatives.is_empty() {
                                let already_changed =
                                    opening_replaced || continuation_search.replacements > 0;
                                let guards_followups = matches!(
                                    depth,
                                    RaidTeacherDepth::Wide(RaidWideTeacher {
                                        guard_followups: true,
                                        ..
                                    })
                                );
                                let minimum_improvements = if already_changed && guards_followups {
                                    2
                                } else {
                                    0
                                };
                                if late && let Some(phase) = phase {
                                    reviewed_phases.insert(phase);
                                }
                                if before_contact || verify_first {
                                    // The old two-attacker anchor cannot certify this verification.
                                    contact_anchor = None;
                                }
                                // The original anchor has payouts for just two attackers.
                                let cached = contact_anchor.filter(|_| {
                                    !late && !verify_first && continuation_search.checks == 0
                                });
                                let next = if let Some(fork) = cached {
                                    let slot = match self.pilots[0] {
                                        RaidPilot::Routes => Some(0),
                                        RaidPilot::ArchivedAttack(_) => Some(1),
                                        _ => None,
                                    };
                                    let choices = std::iter::once(choice.edge).chain(alternatives);
                                    raid_reuse_contact_anchor(
                                        c,
                                        &game,
                                        &root.edges,
                                        choices,
                                        fork,
                                        slot,
                                        &mut continuation_search,
                                    )?
                                } else {
                                    self.verify_continuation(
                                        &game,
                                        &root.edges,
                                        RaidContinuationRequest {
                                            chosen: choice.edge,
                                            alternatives,
                                            opponent,
                                            limit: self.limit,
                                            replay: match depth {
                                                RaidTeacherDepth::Fast => {
                                                    RaidContinuationReplay::Fast
                                                }
                                                _ => RaidContinuationReplay::Matched {
                                                    course: defence_course,
                                                    extra_attacker: match depth {
                                                        RaidTeacherDepth::MatchedPool(
                                                            value,
                                                            policy,
                                                        ) => Some(RaidPilot::Reference(
                                                            value, policy,
                                                        )),
                                                        RaidTeacherDepth::AnchoredTactics(
                                                            value,
                                                            policy,
                                                        )
                                                        | RaidTeacherDepth::Counterplay(
                                                            value,
                                                            policy,
                                                        )
                                                        | RaidTeacherDepth::Threat(
                                                            value,
                                                            policy,
                                                            _,
                                                        ) if late => Some(RaidPilot::Reference(
                                                            value, policy,
                                                        )),
                                                        RaidTeacherDepth::Wide(
                                                            RaidWideTeacher {
                                                                attacker: (value, policy),
                                                                ..
                                                            },
                                                        ) if late || verify_first => Some(
                                                            RaidPilot::Reference(value, policy),
                                                        ),
                                                        RaidTeacherDepth::SelectiveThreat(
                                                            value,
                                                            policy,
                                                            _,
                                                            _,
                                                        ) if late || verify_first => Some(
                                                            RaidPilot::Reference(value, policy),
                                                        ),
                                                        RaidTeacherDepth::StudentPositions(
                                                            value,
                                                            policy,
                                                            simulations,
                                                            _,
                                                        ) if late => Some(match self.pilots[0] {
                                                            attack
                                                            @ RaidPilot::StressAttack(..) => attack,
                                                            _ => RaidPilot::StressAttack(
                                                                value,
                                                                policy,
                                                                simulations,
                                                            ),
                                                        }),
                                                        _ => None,
                                                    },
                                                    verification: match depth {
                                                        RaidTeacherDepth::Counterplay(..)
                                                            if late =>
                                                        {
                                                            RaidAttackVerification::Switch
                                                        }
                                                        RaidTeacherDepth::Wide(_)
                                                            if verify_first =>
                                                        {
                                                            RaidAttackVerification::IndependentVeto
                                                        }
                                                        RaidTeacherDepth::Wide(teacher) if late => {
                                                            teacher.verification
                                                        }
                                                        RaidTeacherDepth::SelectiveThreat(..)
                                                            if verify_first =>
                                                        {
                                                            RaidAttackVerification::IndependentVeto
                                                        }
                                                        RaidTeacherDepth::SelectiveThreat(
                                                            _,
                                                            _,
                                                            verification,
                                                            _,
                                                        ) if late && !before_contact => {
                                                            verification
                                                        }
                                                        _ => RaidAttackVerification::Fixed,
                                                    },
                                                    archive_veto: None,
                                                },
                                            },
                                            record_tactics: late,
                                            minimum_improvements,
                                        },
                                        &mut continuation_search,
                                    )?
                                };
                                if (counterplay || threat || review_new_phases)
                                    && late
                                    && let Some(fork) = continuation_search.tactical_fork.take()
                                {
                                    continuation_search.counterplay_forks.push(fork);
                                }
                                if next != choice.edge {
                                    defence_course = None;
                                    choice.edge = next;
                                }
                            }
                        }
                        if let RaidPilot::OutcomeRanker(ranker, strategy) = pilot
                            && strategy.contact_only()
                        {
                            let first = raid_contact_probe(
                                &game,
                                &root.edges,
                                choice.edge,
                                baseline,
                                &continuation_search,
                            );
                            let mut alternatives =
                                if strategy == LabRaidOutcomeStrategy::ThreatTacticalPolicy {
                                    if first {
                                        continuation_search.checks += 1;
                                        Vec::new()
                                    } else if continuation_search.checks == 0 && game.plies >= 5 {
                                        raid_wide_teacher_options(
                                            c,
                                            &game,
                                            &root.edges,
                                            [choice.edge, baseline],
                                            defence_course,
                                        )?
                                    } else {
                                        Vec::new()
                                    }
                                } else if strategy.tactical() {
                                    if first {
                                        continuation_search.checks += 1;
                                        Vec::new()
                                    } else if continuation_search.checks == 1
                                        && matches!(
                                            strategy,
                                            LabRaidOutcomeStrategy::WideTacticalPolicy
                                                | LabRaidOutcomeStrategy::GuardedWideTacticalPolicy
                                        )
                                    {
                                        raid_wide_teacher_options(
                                            c,
                                            &game,
                                            &root.edges,
                                            [choice.edge, baseline],
                                            defence_course,
                                        )?
                                    } else if continuation_search.checks == 1 {
                                        let mut alternatives = raid_late_teacher_options(
                                            c,
                                            &game.board,
                                            &root.edges,
                                            choice.edge,
                                        )?;
                                        if strategy.guards_payout()
                                            && let Some(index) = raid_late_payout_option(
                                                c,
                                                &game,
                                                &root.edges,
                                                [choice.edge, baseline],
                                                defence_course,
                                                &alternatives,
                                            )?
                                        {
                                            alternatives.push(index);
                                        }
                                        alternatives
                                    } else {
                                        Vec::new()
                                    }
                                } else if first {
                                    raid_continuation_options(&root.edges, choice.edge, baseline)
                                } else {
                                    Vec::new()
                                };
                            let alternatives_from_regular_window = !alternatives.is_empty();
                            let pressure = strategy
                                == LabRaidOutcomeStrategy::PressureTacticalPolicy
                                && !continuation_search.pressure_checked;
                            if pressure
                                && let Some(index) = raid_building_pressure_option(
                                    c,
                                    &game,
                                    &root.edges,
                                    choice.edge,
                                    &alternatives,
                                )?
                            {
                                alternatives.push(index);
                                continuation_search.pressure_checked = true;
                            }
                            if !alternatives.is_empty() {
                                let review = (
                                    strategy,
                                    model,
                                    defence_course.unwrap_or(DefenceCourse::Tactical),
                                );
                                let next = raid_contact_choice(
                                    c,
                                    &game,
                                    &root.edges,
                                    choice.edge,
                                    alternatives,
                                    ranker,
                                    review,
                                )?;
                                // The pressure window is separate from the first
                                // contact and its subsequent tactical check.
                                if alternatives_from_regular_window {
                                    continuation_search.checks += 1;
                                }
                                if next != choice.edge {
                                    continuation_search.replacements += 1;
                                    defence_course = None;
                                    choice.edge = next;
                                }
                            }
                        }
                        if let Some(probe) = contact_features.as_deref_mut() {
                            probe.capture(
                                c,
                                &game,
                                &root.edges,
                                [choice.edge, baseline],
                                (model, defence_course.unwrap_or(DefenceCourse::Tactical)),
                            )?;
                        }
                        plan_overrides += usize::from(choice.edge != baseline);
                        if let Some(proposed) = choice.shortlist {
                            siege_proposals += 1;
                            siege_overrides += usize::from(proposed == choice.edge);
                        }
                        choice.edge
                    }
                    RaidPilot::TacticalRoutes { .. } => {
                        if let Some(action) = self_play_attack_reply(c, &game.board, false)?.action
                        {
                            root.edges
                                .iter()
                                .position(|edge| edge.action == action)
                                .ok_or("Tactical reply is absent from the legal attack list")?
                        } else {
                            game.memory
                                .attack
                                .choose(c, &game.board, &root.edges, baseline)?
                        }
                    }
                    RaidPilot::Routes | RaidPilot::RoutesValue(_) => {
                        game.memory
                            .attack
                            .choose(c, &game.board, &root.edges, baseline)?
                    }
                    _ => baseline,
                };
                RaidOption::new(edge, RaidIntent::Search)
            };
            let option = if game.side == SelfPlaySide::Defence
                && let Some(probe) = self
                    .force_defence
                    .iter()
                    .find(|probe| probe.ply == game.plies + 1)
            {
                if probe.history_choice {
                    return Err("History choices require native Siege".into());
                }
                let edge = root
                    .edges
                    .iter()
                    .position(|edge| edge.action == probe.action)
                    .ok_or("Forced defender action is not legal at the recorded ply")?;
                if edge != option.edge || probe.course.is_some() {
                    defence_course = probe.course;
                }
                if edge == option.edge {
                    option
                } else {
                    options
                        .iter()
                        .flatten()
                        .find(|candidate| candidate.edge == edge)
                        .copied()
                        .unwrap_or_else(|| RaidOption::new(edge, RaidIntent::Search))
                }
            } else {
                option
            };
            // Explicit audit commands take precedence. Both paths use the
            // same commitment and tracing code, without changing PUCT visits.
            let attack_override =
                if let Some(probe) = attack_probe.filter(|probe| probe.ply == game.plies + 1) {
                    Some(probe.action)
                } else if !locked && matches!(pilot, RaidPilot::ArchivedAttack(_)) {
                    self.attack_export.escape_action(
                        &game,
                        first_repetition_ply,
                        &root.edges,
                        option.edge,
                    )
                } else {
                    None
                };
            let option = if let Some(action) = attack_override {
                if game.side != SelfPlaySide::Attack {
                    return Err("The audit replacement must be on an attacker ply".into());
                }
                let edge = root
                    .edges
                    .iter()
                    .position(|edge| edge.action == action)
                    .ok_or("The audited attacker action is not legal")?;
                if edge == option.edge {
                    option
                } else {
                    options
                        .iter()
                        .flatten()
                        .find(|candidate| candidate.edge == edge)
                        .copied()
                        .unwrap_or_else(|| RaidOption::new(edge, RaidIntent::Search))
                }
            } else {
                option
            };
            if game.side == SelfPlaySide::Attack
                && matches!(pilot, RaidPilot::PayoutSearchAttack(..))
                && let Some(native) = native.as_ref()
            {
                let available = raid_available_payout(c, &game.board, game.side);
                let floor = if root.edges[option.edge].action == SelfPlayAction::Finish {
                    available.map(|payout| payout.honor)
                } else if game.plies == 0 && available.is_none() {
                    game.board.pvp_honor_terms(c).map(|payouts| payouts[0])
                } else {
                    None
                };
                if let Some(floor) = floor
                    && let Some(witness) =
                        raid_search_attack_payout(c, &game, native, self.limit, floor, true)?
                {
                    payout_search_ply = Some(game.plies);
                    settlement_attack_path = witness.attacks;
                    game = witness.game;
                    break RaidStop::Terminal;
                }
            }
            if game.side == SelfPlaySide::Attack
                && matches!(
                    pilot,
                    RaidPilot::PursueStars(_, _, _, true) | RaidPilot::ArchivedAttackSettlement(_)
                )
                && root.edges[option.edge].action == SelfPlayAction::Finish
                && let Some(native) = native.as_ref()
                && let Some(witness) = raid_search_native_settlement(c, &game, native, self.limit)?
            {
                settlement_attack_path = witness.attacks;
                game = witness.game;
                break RaidStop::Terminal;
            }
            let option = if game.side == SelfPlaySide::Attack
                && !revisited
                && matches!(pilot, RaidPilot::PursueStars(_, _, _, false))
                && root.edges[option.edge].action == SelfPlayAction::Finish
                && let Some(pursuit) = raid_paid_attack_continuation(c, &game, &root.edges)?
            {
                pursuit_replacements += 1;
                pursuit
            } else {
                option
            };
            let option = if game.side == SelfPlaySide::Attack
                && let Some(&action) = line_attack_prefix.get(game.plies / 2)
                && root.edges[option.edge].action != action
            {
                let edge = root
                    .edges
                    .iter()
                    .position(|e| e.action == action)
                    .ok_or("Illegal action in defence line prefix")?;
                RaidOption::new(edge, RaidIntent::Search)
            } else {
                option
            };
            let chosen = option.edge;
            if let Some(report) = &mut contest_report
                && chosen != baseline
                && (game.plies == 0
                    || self.attack_export.attack_contest == Some(RaidAttackContest::Whole))
            {
                report.overrides += 1;
            }
            if game.side == SelfPlaySide::Attack
                && let Some(trajectory) = attack_trajectory.as_deref_mut()
                && attack_trajectory_plies.is_none_or(|plies| plies.contains(&(game.plies + 1)))
                && (trajectory_prefix.is_some()
                    || game.plies < 16
                    || game.plies.is_multiple_of(8)
                    || root.edges[chosen].action == SelfPlayAction::Finish)
                && let Some(mut sample) = raid_attack_trajectory_sample(
                    c,
                    &game,
                    &root.edges,
                    chosen,
                    trajectory_prefix.as_ref(),
                    self.attack_export.attack_sample_seed,
                )
            {
                if self.attack_export.attack_phase_input {
                    sample.attach_phase(c, &game, &root.edges)?;
                }
                trajectory.push(sample);
            }
            if mine_attack_payouts && game.side == SelfPlaySide::Attack {
                let action = root.edges[chosen].action;
                if mined_attack
                    .as_ref()
                    .is_none_or(|(witness, _)| witness.payout.stars < 3)
                    && let Some(window) = raid_attack_mining_window(&game, &root.edges, action)
                    && attack_windows.insert(window)
                    && let Some(native) = native.as_ref()
                {
                    let mut floor =
                        if let Some(payout) = raid_available_payout(c, &game.board, game.side) {
                            payout.honor
                        } else {
                            game.board.pvp_honor_terms(c).ok_or("Missing raid payout")?[0]
                        };
                    if let Some((previous, _)) = &mined_attack {
                        floor = floor.max(previous.payout.honor);
                    }
                    if let Some(witness) =
                        raid_search_attack_payout(c, &game, native, self.limit, floor, true)?
                    {
                        let payout = raid_official_payout(c, &witness.game.board)
                            .ok_or("Mined continuation must settle")?;
                        mined_attack = Some((
                            RaidMinedAttack {
                                window,
                                ply: game.plies,
                                payout,
                                settled_ply: witness.game.plies,
                                replaced_action: action,
                                prefix: attack_prefix.clone(),
                                continuation: witness.attacks,
                                preference: None,
                            },
                            RaidSettlementLine {
                                game: game.clone(),
                                defender: native.clone(),
                                attacks: Vec::new(),
                            },
                        ));
                    }
                }
                attack_prefix.push(action);
            }
            if let Some(started) = decision_started {
                defence_micros.push(started.elapsed().as_micros() as u64);
            }
            if let Some(options) = &options {
                if game.side == SelfPlaySide::Attack && options.len() > 1 {
                    planning_decisions += 1;
                    plan_overrides += usize::from(chosen != options[0].edge);
                }
                if let Some((forks, seed)) = samples.as_mut()
                    && !sampled[role]
                    && options.len() > 1
                    && let Some(stage) = RaidForkStage::sample(*seed, &game, &root.edges)
                {
                    let alternative = options
                        .iter()
                        .copied()
                        .cycle()
                        .skip(*seed % options.len())
                        .take(options.len())
                        .filter(|candidate| candidate.edge != chosen)
                        .max_by_key(|&candidate| RaidForkStage::contrast(option, candidate))
                        .unwrap();
                    forks.push(RaidPlanFork {
                        side: game.side,
                        ply: game.plies,
                        stage,
                        alternatives: [
                            self.fork(&game, &root.edges, &game.memory, option)?,
                            self.fork(&game, &root.edges, &game.memory, alternative)?,
                        ],
                    });
                    sampled[role] = true;
                }
                option.commit(&mut game.memory, game.side);
            }

            let baseline_action = root.edges[baseline].action;
            if game.side == SelfPlaySide::Defence
                && let Some(outcomes) = outcomes.as_deref_mut()
                && root.edges.len() > 1
            {
                outcomes.record(c, &game, &root.edges, chosen, baseline)?;
            }
            let edge = &mut root.edges[chosen];
            let side = game.side;
            if let Some(sha) = &mut trajectory_prefix {
                sha.update(serde_json::to_vec(&(side, edge.action)).map_err(|e| e.to_string())?);
            }
            if side == SelfPlaySide::Attack && matches!(pilot, RaidPilot::LearnedGoalAttack(..)) {
                learned_goal.observe(edge.action);
            }
            if let Some(native) = &mut native {
                let defence_ply = game.plies + 2;
                let mut course_switch = course_start
                    .filter(|(ply, _)| *ply == defence_ply)
                    .or_else(|| course_restore.filter(|(ply, _)| *ply == defence_ply));
                let mut course_micros = 0;
                let attacked = match edge.action {
                    SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
                        Some(&game.board.units[target])
                    }
                    _ => None,
                };
                if let Some(trial) = native_course.as_deref_mut()
                    && trial.review.is_none()
                    && (if trial.review_opening {
                        defence_ply == 2
                    } else if trial.after_first_star {
                        game.board.pvp_can_finish() && attacked.is_some_and(crate::pvp::eligible)
                    } else {
                        attacked.is_some_and(|target| {
                            (target.kind == "unit" && target.enemy) || target.id == 1000
                        })
                    })
                    && let RaidPilot::NativeDefence(Some(original)) = self.pilots[1]
                {
                    if trial.skip_contacts > 0 {
                        trial.skip_contacts -= 1;
                    } else {
                        let mut review = if let Some(window) = trial.fixed_window {
                            RaidNativeCourseReview {
                                ply: defence_ply,
                                attack: edge.action,
                                chosen_rounds: window.replies,
                                delayed_replies: window.delay,
                                payouts: BTreeMap::new(),
                                observed_attack_goal: None,
                                available_before_attack: None,
                            }
                        } else {
                            let started = self.measure_defence.then(std::time::Instant::now);
                            let review = self.verify_native_course(
                                &game,
                                native.memory(),
                                edge.action,
                                original,
                                trial,
                                trial.observed_attack_context.then_some(learned_goal),
                            )?;
                            if let Some(started) = started {
                                course_micros = started.elapsed().as_micros() as u64;
                            }
                            review
                        };
                        if trial.after_first_star {
                            review.available_before_attack =
                                raid_available_payout(c, &game.board, side);
                        }
                        if review.chosen_rounds > 0 {
                            let first = defence_ply + 2 * review.delayed_replies;
                            if first == defence_ply {
                                course_switch = Some((first, trial.donor));
                            } else {
                                course_start = Some((first, trial.donor));
                            }
                            course_restore = Some((first + 2 * review.chosen_rounds, original));
                        }
                        trial.review = Some(review);
                    }
                }
                if let Some((ply, model)) = native_handoffs
                    .into_iter()
                    .flatten()
                    .find(|(ply, _)| defence_ply == *ply)
                    .or(course_switch)
                {
                    if native_handoffs[0].is_some_and(|(first, _)| first == ply)
                        && let Some(inputs) = native_handoff_inputs.as_deref_mut()
                    {
                        let mut projected = game.board.clone();
                        self_play_apply_attacker(c, &mut projected, edge.action)?;
                        inputs.extend(self_play_reply_value_inputs(
                            &projected,
                            SelfPlaySide::Defence,
                            self.value,
                        ));
                        inputs.extend(raid_objective_inputs(c, &projected, SelfPlaySide::Defence));
                    }
                    let mut replacement = RaidNativeDefence::new(c, Some(model))?;
                    if let Some(memory) = native.memory() {
                        replacement.resume(memory)?;
                    }
                    *native = replacement;
                }
                let checkpoint = if let Some((probe, fork)) = hq_fork.as_ref()
                    && fork.is_none()
                    && game.plies.saturating_add(2) > probe.after_ply
                {
                    let checkpoint = (game.clone(), native.clone());
                    native.probe(*probe)?;
                    Some(checkpoint)
                } else {
                    None
                };
                if let Some(audit) = native_audit.as_deref_mut()
                    && audit.plies.contains(&(game.plies + 2))
                {
                    let mut reference = RaidNativeDefence::new(c, Some(audit.reference))?;
                    if let Some(memory) = native.memory() {
                        reference.resume(memory)?;
                    }
                    let mut board = game.board.clone();
                    let reference_reply = reference.turn(&mut board, |config, board| {
                        self_play_apply_attacker(config, board, edge.action)
                    })?;
                    if let Some(action) = reference_reply.and_then(|report| report.action) {
                        audit.proposals.push(RaidAuditProbe {
                            history_choice: false,
                            ply: game.plies + 2,
                            action,
                            course: reference.memory().and_then(|memory| memory.course),
                        });
                    }
                }
                if let Some(probe) = self
                    .force_defence
                    .iter()
                    .find(|probe| probe.ply == game.plies + 2)
                {
                    native.apply_probe(*probe)?;
                }
                let followup = counterplay_followup.as_deref_mut().filter(|followup| {
                    followup.probe.reply.ply == game.plies + 2
                        && followup.probe.attack == edge.action
                });
                if let Some(followup) = followup.as_ref() {
                    let reply = followup.probe.reply;
                    native.apply_probe(reply)?;
                    if followup.collect_inputs {
                        native.probe(RaidNativeProbeOptions {
                            scope: RaidOverrideScope::Tactical,
                            after_ply: 0,
                            all_candidates: true,
                            contact_depth: None,
                            headquarters_proof: false,
                            courses_only: false,
                            comparison: Some((reply.action, reply.course)),
                        })?;
                    }
                }
                // Capture selected roots in a single native trajectory, preserving the
                // controller's history, intervention count and attacker search.
                let reply = game.plies / 2 + 1;
                let line = defence_line
                    .as_mut()
                    .filter(|(steps, _)| reply <= steps.len());
                if let Some((steps, _)) = &line {
                    native.capture_root()?;
                    let siege = native
                        .config
                        .raid_siege
                        .as_mut()
                        .ok_or("Line needs native Siege")?;
                    siege.lab_line_step = Some(steps[reply - 1]);
                    siege.lab_line_follow_course = line_follow_course;
                    siege.lab_line_teacher =
                        line_teacher.filter(|t| t.replies.contains(&reply)).cloned();
                    siege.lab_teacher_prior = teacher_prior.clone();
                    siege.lab_line_visits = line_teacher.is_none()
                        && line_value
                        && matches!(reply, 1 | 4 | 9 | 16 | 23 | 31);
                }
                let capture = token_frames
                    .as_mut()
                    .filter(|(replies, _)| replies.contains(&reply));
                if capture.is_some() {
                    native.capture_root()?;
                    native
                        .config
                        .raid_siege
                        .as_mut()
                        .ok_or("Token frames need native Mini")?
                        .capture_afterstates = true;
                }
                if let Some(policy) = &attack_prior {
                    native
                        .config
                        .raid_siege
                        .as_mut()
                        .ok_or("Missing native turn")?
                        .lab_attack_prior = Some(policy.clone());
                }
                let mut free = 0;
                let mut queued = 0;
                let mut report = native.turn(&mut game.board, |config, board| {
                    let accepted = self_play_attacker_command(config, board, edge.action)?;
                    if accepted && board.maneuvering().is_some() {
                        let target = match edge.action {
                            SelfPlayAction::Shot { target, .. }
                            | SelfPlayAction::Charge { target, .. }
                                if config.lab_hyena.is_some() =>
                            {
                                Some(target)
                            }
                            _ => None,
                        };
                        queued = board.maneuvers_remaining();
                        free = self_play_resolve_maneuvers(config, board, target)?;
                    }
                    Ok(accepted)
                })?;
                if let Some(observer) = &c.lab_hyena {
                    observer.check_reply(
                        free,
                        &game.board,
                        report.as_ref().and_then(|r| r.action),
                    )?;
                }
                if record_costs {
                    let stars = game.board.pvp_score().ok_or("Missing score")?.stars;
                    command_costs.push((free, queued, stars));
                }
                if let Some(sha) = &mut trajectory_prefix
                    && let Some(action) = report.as_ref().and_then(|r| r.action)
                {
                    sha.update(
                        serde_json::to_vec(&(SelfPlaySide::Defence, action))
                            .map_err(|e| e.to_string())?,
                    );
                }
                if let Some((_, frames)) = line
                    && let Some(observed) = &report
                {
                    let root = observed.root.as_ref().ok_or("Missing defence line root")?;
                    let stock = root.line_stock.ok_or("Missing stock command")?;
                    let action = observed.action.ok_or("Missing defence line command")?;
                    let candidate = root
                        .candidates
                        .iter()
                        .find(|e| e.action == action)
                        .ok_or("Invalid line command")?;
                    let mut frame = json!({
                        "reply":reply, "attack":edge.action, "stock":stock, "played":action,
                        "inputs":root.line_inputs, "policy_inputs":root.line_policy_inputs,
                        "visits":candidate.visits, "legal":root.candidates.len(),
                        "after":raid_position_key(&self_play_position(&game.board,SelfPlaySide::Attack)),
                        "stars":game.board.pvp_score().ok_or("Missing score")?.stars,
                        "material":self_play_material(&game.board),
                    });
                    if let Some(target) = &root.line_gumbel {
                        frame["gumbel"] = json!(target);
                    }
                    if let Some(offers) = &root.line_plan {
                        frame["plan"] = json!({"baseline":root.puct_choice,"offers":offers});
                        frame["simulations"] =
                            json!(root.candidates.iter().map(|e| e.visits).sum::<usize>());
                    }
                    if let Some(review) = &root.line_review {
                        frame["review"] = json!(review);
                    }
                    if line_follow_course {
                        frame["line_course"] = json!(root.selected_course);
                        if let Some(offered) = root.line_offered {
                            frame["line_offered"] = json!(offered);
                        }
                    }
                    if let Some(target) = &root.line_search_target {
                        frame["search_target"] = json!(target);
                    }
                    // A native turn applies both commands. The next search leaf
                    // is attack-to-move and must use the defender's encoder.
                    if line_value && self_play_search_terminal(c, &game.board).is_none() {
                        let value = &native.model.ok_or("Missing line model")?.value;
                        frame["attack_inputs"] =
                            json!(raid_afterstate_inputs(c, &game.board, value));
                        frame["attack_prediction"] =
                            json!(value.pvp_probabilities(c, &game.board, SelfPlaySide::Attack));
                    }
                    frames.push(frame);
                }
                if let Some((_, frames)) = capture
                    && let Some(observed) = &report
                    && let Some(action) = observed.action
                {
                    let root = observed.root.as_ref().ok_or("Missing native token root")?;
                    let before = root
                        .before_reply
                        .as_deref()
                        .ok_or("Missing pre-reply board")?;
                    frames.push(json!({
                        "reply": reply, "ply": game.plies + 2, "selected": action,
                        "reference": root.history_reference.map(|(stock, _)| stock),
                        "history": root.history_inputs,
                        "local": history_afterstate::local_inputs(before, action).as_slice(),
                        "tokens": history_afterstate::tokens(before),
                    }));
                }
                if let Some(followup) = followup {
                    let report = report
                        .as_mut()
                        .ok_or("Counterplay follow-up needs a live defensive reply")?;
                    if report.action != Some(followup.probe.reply.action) {
                        return Err(
                            "Counterplay follow-up did not apply the expected defensive reply"
                                .into(),
                        );
                    }
                    followup.applied = true;
                    followup.inputs = report.hq_probes.pop().map(|probe| probe.inputs);
                }
                let after_reply = report.is_some();
                let stamp = |game: &RaidGame, side, action| RaidDecisionTrace {
                    ply: game.plies,
                    after_reply,
                    side,
                    action,
                    baseline: action,
                    headquarters_hp: lab_headquarters(&game.board).map(|hq| hq.hp),
                    stars: game.board.pvp_score().map_or(0, |score| score.stars),
                    plans: Vec::new(),
                    attack_memory: (trace_attack_memory && side == SelfPlaySide::Defence)
                        .then(|| game.memory.attack.clone()),
                };
                game.advance();
                if let Some(trace) = trace.as_deref_mut() {
                    let mut decision = stamp(&game, SelfPlaySide::Attack, edge.action);
                    decision.baseline = baseline_action;
                    trace.push(decision);
                }
                if let Some(mut report) = report {
                    if let Some(router) = native.model.and_then(|m| m.lab_reply_router.as_ref()) {
                        let selected = native
                            .config
                            .raid_siege
                            .as_ref()
                            .and_then(|ai| ai.memory.lab_reply)
                            .ok_or("Missing laboratory reply selection")?;
                        reply_choices.push(selected);
                        if router.rule.capture
                            && let Some(sample) = report.pressure_sample.as_ref()
                            && (sample.energy <= 16 || sample.energy == router.rule.start)
                        {
                            reply_inputs.push((sample.energy, sample.features.clone()));
                        }
                    }
                    building_guard_searches += usize::from(report.searched_building_guard);
                    objective_priors += usize::from(report.prioritized_objective_defence);
                    if let Some(review) = report.native_review {
                        let counts =
                            native_reviews.get_or_insert_with(RaidNativeReviewCounts::default);
                        counts.reviews += 1;
                        counts.offers += review.offers;
                        counts.applied += usize::from(review.applied);
                    }
                    if self.measure_defence {
                        defence_micros.push(report.elapsed_micros.saturating_add(course_micros));
                    }
                    game.advance();
                    if let Some(samples) = distillation.as_deref_mut()
                        && let Some(sample) = &report.plan_sample
                    {
                        samples.push(json!({"ply": game.plies, "policy": sample}));
                    }
                    if let Some(samples) = distillation.as_deref_mut()
                        && let Some(sample) = report.board_sample.take()
                    {
                        samples.push(json!({"ply": game.plies - 1, "board": sample}));
                        if game.board.result.is_none() {
                            let input =
                                board_teacher_input(c, &game.board, SelfPlaySide::Attack, []);
                            samples.push(json!({"ply": game.plies, "board": RaidBoardSample { input, visits: Vec::new() }}));
                        }
                    }
                    if let Some(trace) = trace.as_deref_mut()
                        && let Some(action) = report.action
                    {
                        let mut decision = stamp(&game, SelfPlaySide::Defence, action);
                        decision.baseline = report.puct_choice.unwrap_or(action);
                        decision.plans = std::mem::take(&mut report.plan_predictions);
                        trace.push(decision);
                    }
                    if !report.hq_probes.is_empty() {
                        let checkpoint =
                            checkpoint.ok_or("Missing checkpoint for native HQ probe")?;
                        let fork = raid_native_hq_fork(
                            checkpoint,
                            &game,
                            native,
                            report,
                            |config, board| self_play_apply_attacker(config, board, edge.action),
                        )?;
                        *hq_fork
                            .as_mut()
                            .ok_or("Missing output for native HQ probe")?
                            .1 = Some(fork);
                        if stop_at_hq_fork {
                            break RaidStop::TurnLimit;
                        }
                    }
                }
                // Save after both actions, before counting the next position.
                // The native controller already reloaded its turn memory.
                if let Some(path) = branch.as_deref_mut()
                    && game.side == SelfPlaySide::Attack
                    && after_reply
                    && path.save_at(reply)
                    && trace.as_ref().is_some_and(|t| t.len() == reply * 2)
                {
                    path.points.insert(
                        reply,
                        RaidBranchPoint {
                            game: game.clone(),
                            memory: native.memory().ok_or("Missing compact defender memory")?,
                            first_repetition_ply,
                            planning_decisions,
                            plan_overrides,
                            building_guard_searches,
                            objective_priors,
                            native_reviews: native_reviews.clone(),
                        },
                    );
                }
                subtree = SelfPlayNode::default();
                continue;
            }
            if let Some(regression) = regression.as_deref_mut() {
                regression.before_action(&game, edge.action);
            }
            game.apply(c, edge.action)?;
            if let Some(regression) = regression.as_deref_mut() {
                regression.after_action(&game);
            }
            if let Some(trace) = trace.as_deref_mut() {
                trace.push(RaidDecisionTrace {
                    ply: game.plies,
                    side,
                    action: edge.action,
                    baseline: baseline_action,
                    after_reply: side == SelfPlaySide::Defence,
                    headquarters_hp: lab_headquarters(&game.board).map(|hq| hq.hp),
                    stars: game.board.pvp_score().ok_or("Missing raid score")?.stars,
                    plans,
                    attack_memory: None,
                });
            }
            subtree = match edge.transition.take() {
                Some(SelfPlayTransition::Position(mut child))
                    if self.pilots.iter().all(|pilot| {
                        pilot
                            .at_ply(game.plies)
                            .models((self.value, self.policy))
                            .0
                            .teacher_worker
                            .is_none()
                    }) =>
                {
                    child.node.reset_search();
                    child.node
                }
                _ => SelfPlayNode::default(),
            };
        };
        if contact_anchor.is_some() && !continuation_search.cached_anchor {
            return Err("The match did not reproduce its cached first contact".into());
        }
        if let Some(output) = counterplay_reply_risk {
            *output = Some(raid_counterplay_reply_risk(c, &game)?);
        }
        let settled_at_stop = if settle_at_stop
            && stop != RaidStop::Terminal
            && game.side == SelfPlaySide::Attack
            && game.board.pvp_can_finish()
        {
            game.apply(c, SelfPlayAction::Finish)?;
            Some(stop)
        } else {
            None
        };
        let payout = raid_official_payout(c, &game.board);
        let mined_attack = if let Some((mut witness, checkpoint)) = mined_attack
            && payout.is_some_and(|control| witness.payout.honor > control.honor)
        {
            witness.preference = raid_mined_attack_preference(
                c,
                checkpoint,
                &attack_prefix[witness.prefix.len()..],
                &witness.continuation,
            )?;
            Some(witness)
        } else {
            None
        };
        if self.force_defence.is_empty()
            && let Some(expected) = continuation_search.matched_honor
            && payout.map(|payout| payout.honor) != Some(expected)
        {
            return Err(format!(
                "Matched continuation predicted honor {expected}, got {}",
                payout.map_or_else(
                    || "an unsettled raid".into(),
                    |payout| payout.honor.to_string()
                )
            ));
        }
        Ok(RaidGameResult {
            attack_contest: contest_report,
            command_costs,
            reply_choices,
            reply_inputs,
            termination: settled_at_stop.map_or(stop, |_| RaidStop::Terminal),
            settled_at_stop,
            repetition_challenges: repeated,
            repetition_visits: self.attack_export.repetition_visits,
            first_repetition_ply,
            payout,
            available_payout: raid_available_payout(c, &game.board, game.side),
            current_stars: game.board.pvp_score().ok_or("Missing raid score")?.stars,
            headquarters_destroyed: game
                .board
                .pvp
                .as_ref()
                .is_some_and(|pvp| pvp.headquarters_destroyed),
            surviving_defenders: if distillation.is_some() {
                raid_board_defender_count(&game.board)
            } else {
                0
            },
            lab_course: native
                .as_ref()
                .and_then(|defence| defence.config.raid_siege.as_ref())
                .and_then(|defence| defence.memory.lab_course.clone()),
            lab_elapsed_courses: native
                .as_ref()
                .and_then(|defence| defence.config.raid_siege.as_ref())
                .map_or_else(Vec::new, |defence| {
                    defence.memory.lab_elapsed_courses.clone()
                }),
            plies: game.plies,
            planning_decisions,
            plan_overrides,
            pursuit_replacements,
            settlement_attack_path,
            payout_search_ply,
            mined_attack,
            merged_volleys,
            siege_proposals,
            siege_overrides,
            building_guard_searches,
            objective_priors,
            native_reviews,
            defence_micros,
            deep_search: (deep_search.calls > 0).then_some(deep_search),
            opening_probe: self.opening_probe.then(|| raid_prefix_features(c, &game)),
            continuation_search: (continuation_search.checks > 0
                || continuation_search.pressure_checked
                || continuation_search.opening_review.is_some())
            .then_some(continuation_search),
        })
    }

    fn verify_native_course(
        &self,
        game: &RaidGame,
        memory: Option<SiegeMemory>,
        action: SelfPlayAction,
        original: &std::sync::Arc<RaidSiegeModel>,
        trial: &RaidNativeCourse<'_>,
        observed_attack: Option<RaidLearnedGoal>,
    ) -> Result<RaidNativeCourseReview, String> {
        let mut start = game.clone();
        let current = self_play_position(&start.board, start.side);
        if let Some(visits) = start.history.get_mut(&current) {
            // The verification raid records the active position on entry.
            *visits = visits.saturating_sub(1);
        }
        let ply = game.plies + 2;
        let mut review = RaidNativeCourseReview {
            ply,
            attack: action,
            chosen_rounds: 0,
            delayed_replies: 0,
            payouts: BTreeMap::new(),
            observed_attack_goal: observed_attack.map(|goal| {
                goal.selected
                    .unwrap_or(RaidAttackStrategy::Headquarters)
                    .label()
            }),
            available_before_attack: None,
        };
        let archive = trial.verification_archive;
        let donor = trial.donor;
        let run = |attack, rounds| {
            let (game, resume, handoffs, probe, model) =
                if observed_attack.is_some() || archive.is_some() {
                    let model = if rounds == 0 { original } else { donor };
                    let mut defender = RaidNativeDefence::new(self.config, Some(model))?;
                    if let Some(memory) = &memory {
                        defender.resume(memory.clone())?;
                    }
                    // This command already came from the live attacker and its
                    // position is already counted. A proxy cannot pick a new
                    // target commitment for this turn.
                    let mut line = RaidSettlementLine {
                        game: game.clone(),
                        defender,
                        attacks: Vec::new(),
                    };
                    line.play(action)?;
                    (
                        line.game,
                        RaidResume {
                            native_memory: line.defender.memory(),
                            learned_goal: observed_attack.unwrap_or_default(),
                            ..Default::default()
                        },
                        [None, (rounds > 0).then_some((ply + 2 * rounds, original))],
                        None,
                        model,
                    )
                } else {
                    let handoffs = if rounds > 0 {
                        [Some((ply, donor)), Some((ply + 2 * rounds, original))]
                    } else {
                        [None; 2]
                    };
                    (
                        start.clone(),
                        RaidResume {
                            native_memory: memory.clone(),
                            ..Default::default()
                        },
                        handoffs,
                        Some(RaidAuditProbe {
                            ply: ply - 1,
                            action,
                            course: None,
                            history_choice: false,
                        }),
                        original,
                    )
                };
            let runner = RaidMatch {
                attack_export: Default::default(),
                config: self.config,
                value: self.value,
                policy: self.policy,
                budget: 48,
                limit: self.limit,
                pilots: [attack, RaidPilot::NativeDefence(Some(model))],
                measure_defence: false,
                force_defence: Vec::new(),
                opening_probe: false,
            };
            runner
                .play_resumed(
                    game,
                    resume,
                    RaidObservers {
                        attack_probe: probe,
                        native_handoffs: handoffs,
                        settle_at_stop: archive.is_none(),
                        ..Default::default()
                    },
                )
                .map(|result| result.payout)
        };
        if let Some(archive) = archive {
            let attacks = [
                RaidPilot::ArchivedAttack(archive),
                RaidPilot::StrategicAttack(
                    self.value,
                    self.policy,
                    32,
                    RaidAttackStrategy::Headquarters,
                ),
                RaidPilot::StrategicAttack(
                    self.value,
                    self.policy,
                    32,
                    RaidAttackStrategy::Garrison,
                ),
            ];
            let controls = attacks.map(|attack| run(attack, 0));
            let controls: Vec<_> = controls.into_iter().collect::<Result<_, _>>()?;
            review.payouts.insert(0, controls.clone());
            let Some(controls) = controls.into_iter().collect::<Option<Vec<_>>>() else {
                return Ok(review);
            };
            let mut best = (0, 0);
            for rounds in [2, 4, 8] {
                let mut payouts = Vec::new();
                let mut gain = (0, 0);
                let mut verified = true;
                for (attack, control) in attacks.into_iter().zip(&controls) {
                    let payout = run(attack, rounds)?;
                    payouts.push(payout);
                    let Some(payout) = payout.filter(|payout| {
                        payout.stars <= control.stars && payout.honor <= control.honor
                    }) else {
                        verified = false;
                        break;
                    };
                    gain.0 += control.stars - payout.stars;
                    gain.1 += i128::from(control.honor) - i128::from(payout.honor);
                }
                if verified && gain > best {
                    best = gain;
                    review.chosen_rounds = rounds;
                }
                review.payouts.insert(rounds, payouts);
            }
            return Ok(review);
        }
        let play = |rounds| {
            [
                RaidAttackStrategy::Headquarters,
                RaidAttackStrategy::Garrison,
            ]
            .into_iter()
            .map(|plan| {
                run(
                    RaidPilot::StrategicAttack(self.value, self.policy, 48, plan),
                    rounds,
                )
            })
            .collect::<Result<Vec<_>, _>>()
        };
        let control = play(0)?;
        review.payouts.insert(0, control.clone());
        let Some(control) = control.into_iter().collect::<Option<Vec<_>>>() else {
            return Ok(review);
        };
        let mut best = 0;
        let mut tactical_control = None;
        let tactical = match self.pilots[0] {
            RaidPilot::LearnedGoalAttack(_, _, _, goals) => {
                RaidPilot::LearnedGoalAttack(self.value, self.policy, 96, goals)
            }
            _ => RaidPilot::StressAttack(self.value, self.policy, 96),
        };
        for rounds in [2, 4] {
            let tested = play(rounds)?;
            review.payouts.insert(rounds, tested.clone());
            if let Some(tested) = tested.into_iter().collect::<Option<Vec<_>>>()
                && tested
                    .iter()
                    .zip(&control)
                    .all(|(after, before)| after.stars <= before.stars)
                && let Some(improvement) = raid_settlement_gain(&control, &tested, 0, 1)
                && improvement > best
            {
                if trial.tactical_veto {
                    let baseline = if let Some(result) = tactical_control {
                        result
                    } else {
                        let result = run(tactical, 0)?;
                        review.payouts.get_mut(&0).unwrap().push(result);
                        tactical_control = Some(result);
                        result
                    };
                    let trial = if baseline.is_some() {
                        run(tactical, rounds)?
                    } else {
                        None
                    };
                    review.payouts.get_mut(&rounds).unwrap().push(trial);
                    if !baseline.zip(trial).is_some_and(|(before, after)| {
                        after.stars <= before.stars && after.honor <= before.honor
                    }) {
                        continue;
                    }
                }
                best = improvement;
                review.chosen_rounds = rounds;
            }
        }
        Ok(review)
    }

    fn verify_continuation(
        &self,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
        request: RaidContinuationRequest<'_>,
        stats: &mut RaidContinuationStats,
    ) -> Result<usize, String> {
        let RaidContinuationRequest {
            chosen,
            alternatives,
            opponent,
            limit,
            replay,
            record_tactics,
            minimum_improvements,
        } = request;
        if alternatives.is_empty() {
            return Ok(chosen);
        }
        stats.checks += 1;
        let reference = RaidPilot::SiegePlanSearch { shortlist: false };
        let matched = matches!(replay, RaidContinuationReplay::Matched { .. });
        let (extra, verification, archive_veto) = match replay {
            RaidContinuationReplay::Matched {
                extra_attacker,
                verification,
                archive_veto,
                ..
            } => (extra_attacker, verification, archive_veto),
            RaidContinuationReplay::Fast => (None, RaidAttackVerification::Fixed, None),
        };
        let focused = match verification {
            RaidAttackVerification::FocusVeto(focus) => {
                game.memory.attack_history.features().map(|history| {
                    let (value, policy) = extra
                        .unwrap_or(RaidPilot::Search)
                        .models((self.value, self.policy));
                    RaidPilot::FocusedAttack(value, policy, focus, history)
                })
            }
            _ => None,
        };
        let expected_honor = stats.matched_honor;
        let mut replay = |index: usize| -> Result<Option<Vec<RaidPayout>>, String> {
            let mut start = game.clone();
            start.apply(self.config, edges[index].action)?;
            let switched = [true, false]
                .into_iter()
                .filter(|_| matches!(verification, RaidAttackVerification::Switch))
                .map(|routes_first| RaidPilot::SwitchAttack {
                    archive: opponent,
                    first_ply: start.plies,
                    routes_first,
                });
            let tactical = matches!(
                verification,
                RaidAttackVerification::Tactical | RaidAttackVerification::TacticalVeto
            )
            .then_some(RaidPilot::TacticalRoutes {
                first_ply: start.plies,
            });
            let attacks = [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)]
                .into_iter()
                .chain(extra)
                .chain(switched)
                .chain(tactical)
                .chain(focused);
            let mut settlement = Vec::new();
            let mut rollout = |attack| {
                let runner = RaidMatch {
                    attack_export: Default::default(),
                    config: self.config,
                    value: self.value,
                    policy: self.policy,
                    budget: if matched { self.budget } else { 48 },
                    limit,
                    pilots: [attack, reference],
                    measure_defence: false,
                    force_defence: Vec::new(),
                    opening_probe: false,
                };
                stats.rollouts += 1;
                let resume = if let RaidContinuationReplay::Matched { course, .. } = replay {
                    let mut subtree = match &edges[index].transition {
                        Some(SelfPlayTransition::Position(child))
                            if self.value.teacher_worker.is_none()
                                && attack
                                    .models((self.value, self.policy))
                                    .0
                                    .teacher_worker
                                    .is_none() =>
                        {
                            child.node.clone()
                        }
                        _ => SelfPlayNode::default(),
                    };
                    subtree.reset_search();
                    RaidResume {
                        subtree,
                        defence_course: if index == chosen { course } else { None },
                        ..Default::default()
                    }
                } else {
                    RaidResume::default()
                };
                runner
                    .play_resumed(start.clone(), resume, RaidObservers::default())
                    .map(|result| result.payout)
            };
            for attack in attacks {
                let Some(payout) = rollout(attack)? else {
                    return Ok(None);
                };
                settlement.push(payout);
            }
            let archive_payout = match archive_veto {
                Some(archive) => {
                    let Some(payout) = rollout(RaidPilot::ArchivedAttack(archive))? else {
                        return Ok(None);
                    };
                    Some(payout)
                }
                None => None,
            };
            if matches!(verification, RaidAttackVerification::ObjectiveVeto) {
                let Some(worst) =
                    self.verify_objective_replies(start, limit, settlement[0], stats)?
                else {
                    return Ok(None);
                };
                settlement.push(worst);
            }
            settlement.extend(archive_payout);
            Ok(Some(settlement))
        };
        let Some(current) = replay(chosen)? else {
            return Ok(chosen);
        };
        let matched_slot = if matched {
            match self.pilots[0] {
                RaidPilot::Routes => Some(0),
                RaidPilot::ArchivedAttack(_) => Some(1),
                RaidPilot::StressAttack(value, policy, budget) => match extra {
                    Some(RaidPilot::StressAttack(other_value, other_policy, other_budget))
                        if budget == other_budget
                            && std::ptr::eq(value, other_value)
                            && std::ptr::eq(policy, other_policy) =>
                    {
                        Some(2)
                    }
                    _ => None,
                },
                _ => None,
            }
        } else {
            None
        };
        if self.force_defence.is_empty()
            && let (Some(slot), Some(expected)) = (matched_slot, expected_honor)
            && current[slot].honor != expected
        {
            return Err(format!(
                "Original continuation changed from {expected} to {} on ply {}",
                current[slot].honor,
                game.plies + 1
            ));
        }
        let mut winner = chosen;
        let mut largest_gain = 0i128;
        let mut compared = 0;
        let mut labelled = vec![(chosen, current)];
        for index in alternatives {
            let Some(tested) = replay(index)? else {
                continue;
            };
            compared += 1;
            let current = &labelled[0].1;
            let vetoes = usize::from(archive_veto.is_some())
                + usize::from(
                    focused.is_some()
                        || matches!(
                            verification,
                            RaidAttackVerification::TacticalVeto
                                | RaidAttackVerification::ObjectiveVeto
                                | RaidAttackVerification::IndependentVeto
                        ),
                );
            let gain = raid_settlement_gain(current, &tested, vetoes, minimum_improvements);
            if let Some(gain) = gain
                && gain > largest_gain
            {
                largest_gain = gain;
                winner = index;
            }
            labelled.push((index, tested));
        }
        stats.compared += compared;
        stats.replacements += usize::from(winner != chosen);
        if matched {
            stats.matched_honor = matched_slot.and_then(|slot| {
                labelled
                    .iter()
                    .find(|(i, _)| *i == winner)
                    .map(|(_, payout)| payout[slot].honor)
            });
            if (stats.checks == 1 || record_tactics) && labelled.len() > 1 {
                let branches = labelled
                    .into_iter()
                    .map(|(index, payouts)| {
                        let edge = &edges[index];
                        let features = raid_outcome_features(
                            self.config,
                            game,
                            edge,
                            RaidOutcomeFeatures::Relational,
                        )?;
                        Ok(RaidMatchedBranch {
                            action: edge.action,
                            features,
                            payouts,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                let fork = Some(RaidMatchedFork {
                    ply: game.plies + 1,
                    selected: Some(edges[winner].action),
                    branches,
                });
                if record_tactics {
                    stats.tactical_fork = fork;
                } else {
                    stats.matched_fork = fork;
                }
            }
        }
        Ok(winner)
    }

    fn verify_objective_replies(
        &self,
        mut start: RaidGame,
        limit: usize,
        mut worst: RaidPayout,
        stats: &mut RaidContinuationStats,
    ) -> Result<Option<RaidPayout>, String> {
        let c = self.config;
        // The forced attack takes the place of the first ordinary replay turn.
        let count = start
            .history
            .entry(self_play_position(&start.board, start.side))
            .or_default();
        *count = count.saturating_add(1);
        if RaidStop::at(&start.board, start.plies, limit, *count).is_some() {
            return Ok(Some(worst));
        }
        start.memory.attack.observe(&start.board);
        let score = start
            .board
            .pvp_score()
            .ok_or("Missing objective probe score")?;
        let edges = self_play_action_candidates(c, &start.board, SelfPlaySide::Attack, true);
        let proposals =
            start
                .memory
                .attack
                .proposals(c, &start.board, &edges, start.board.own(), score);
        let runner = RaidMatch {
            attack_export: Default::default(),
            config: c,
            value: self.value,
            policy: self.policy,
            budget: self.budget,
            limit,
            pilots: [
                RaidPilot::Routes,
                RaidPilot::SiegePlanSearch { shortlist: false },
            ],
            measure_defence: false,
            force_defence: Vec::new(),
            opening_probe: false,
        };
        let mut objectives = BTreeSet::new();
        for proposed in proposals
            .into_iter()
            .filter(|p| objectives.insert(p.target))
            .take(2)
        {
            let mut branch = start.clone();
            branch.memory.attack.target = Some(proposed.target);
            branch.apply(c, proposed.action)?;
            stats.rollouts += 1;
            let Some(payout) = runner.play(branch, None)?.payout else {
                return Ok(None);
            };
            if payout.honor > worst.honor {
                worst = payout;
            }
        }
        Ok(Some(worst))
    }

    fn fork(
        &self,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
        memory: &RaidPlanMemory,
        option: RaidOption,
    ) -> Result<RaidForkOption, String> {
        let c = self.config;
        let edge = &edges[option.edge];
        let (features, _) = raid_plan_features(c, &game.board, game.side, option, edge, memory)?;
        let mut branch = game.clone();
        branch.memory = memory.clone();
        option.commit(&mut branch.memory, game.side);
        branch.apply(c, edge.action)?;
        let result = self.play(branch, None)?;
        let utility = result
            .payout
            .map(|payout| raid_search_payout(c, &game.board, payout) * game.side.sign());
        Ok(RaidForkOption {
            action: edge.action,
            intent: option.intent,
            target: option.target,
            turns: option.turns,
            features,
            result,
            utility,
        })
    }
}

#[derive(Serialize)]
struct RaidTrajectorySample {
    ply: usize,
    side: SelfPlaySide,
    features: Vec<f32>,
    aux: Option<[f32; 4]>,
    #[serde(skip)]
    initial: [f32; 4],
}

impl RaidTrajectorySample {
    fn progress(board: &Battle) -> [f32; 4] {
        let score = board
            .pvp_score()
            .expect("Raid progress requires a PvP position");
        let strength = |attacking| {
            let (mut current, mut maximum) = (0., 0.);
            for unit in &board.units {
                // Death clears `own`, while the deployment identity survives.
                if unit.kind == "unit"
                    && if attacking {
                        unit.profile.is_some()
                    } else {
                        unit.enemy
                    }
                {
                    current += unit.hp.max(0) as f32;
                    maximum += unit.hp_max.max(0) as f32;
                }
            }
            1. - current / maximum.max(1.)
        };
        let hq_damage = lab_headquarters(board).map_or(f32::from(score.headquarters), |hq| {
            1. - hq.hp.max(0) as f32 / hq.hp_max.max(1) as f32
        });
        [
            score.destroyed as f32 / score.total.max(1) as f32,
            hq_damage,
            strength(true),
            strength(false),
        ]
    }

    fn observe(&mut self, board: &Battle) {
        let progress = Self::progress(board);
        self.aux = Some(std::array::from_fn(|i| progress[i] - self.initial[i]));
    }
}

fn raid_trajectory_sample(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    ply: usize,
    action: SelfPlayAction,
    memory: &RaidPlanMemory,
) -> Result<RaidTrajectorySample, String> {
    let edges = [SelfPlayEdge::new(action, 0.)];
    let option = match (side, action) {
        (
            SelfPlaySide::Attack,
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. },
        ) if crate::pvp::eligible(&board.units[target]) => RaidOption {
            target: Some(target),
            turns: 1,
            ..RaidOption::new(0, RaidIntent::Building)
        },
        (SelfPlaySide::Attack, SelfPlayAction::Finish) => RaidOption::new(0, RaidIntent::Finish),
        (SelfPlaySide::Defence, SelfPlayAction::Move { .. }) => raid_intercept(board, &edges, None)
            .unwrap_or_else(|| RaidOption::new(0, RaidIntent::Search)),
        _ => RaidOption::new(0, RaidIntent::Search),
    };
    let (mut features, _) = raid_plan_features(config, board, side, option, &edges[0], memory)?;
    // Recorded decisions have no common root prior/Q across checkpoints.
    // Pretraining uses the shared state and plan inputs.
    features[RAID_PLAN_FIELDS - 3] = 0.;
    Ok(RaidTrajectorySample {
        ply,
        side,
        features,
        aux: None,
        initial: RaidTrajectorySample::progress(board),
    })
}

fn raid_replay_plan_fork(
    config: &Config,
    game: &RaidGame,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    [budget, rollout, horizon]: [usize; 3],
    seed: u64,
) -> Result<Option<RaidPlanFork>, String> {
    let board = &game.board;
    let side = game.side;
    let mut memory = game.memory.clone();
    let mut rng = SelfPlayRng(0);
    let (mut root, _) = self_play_root(
        config,
        board,
        side,
        Default::default(),
        Some(models.1),
        false,
        &mut rng,
    );
    let baseline = raid_search_root(
        config,
        board,
        side,
        &mut root,
        &mut game.history.clone(),
        models.0,
        budget,
    )?;
    let options = if side == SelfPlaySide::Attack {
        raid_commitment_options(
            config,
            board,
            &root.edges,
            baseline,
            &mut memory.attack,
            false,
        )?
    } else {
        raid_defence_options(config, board, &root.edges, baseline, &mut memory, true)?
    };
    let [reference, candidates @ ..] = options.as_slice() else {
        return Ok(None);
    };
    if candidates.is_empty() {
        return Ok(None);
    }
    let alternative = candidates[seed as usize % candidates.len()];
    let pilots = if side == SelfPlaySide::Attack {
        [
            RaidPilot::Committed(None),
            if seed & 2 == 0 {
                RaidPilot::Garrison
            } else {
                RaidPilot::Search
            },
        ]
    } else {
        [
            if seed & 2 == 0 {
                RaidPilot::Routes
            } else {
                RaidPilot::Committed(None)
            },
            RaidPilot::DefencePlan,
        ]
    };
    let runner = RaidMatch {
        attack_export: Default::default(),
        config,
        value: models.0,
        policy: models.1,
        budget: rollout,
        limit: game.plies + horizon + 1,
        pilots,
        measure_defence: false,
        force_defence: Vec::new(),
        opening_probe: false,
    };
    let alternatives = [
        runner.fork(game, &root.edges, &memory, *reference)?,
        runner.fork(game, &root.edges, &memory, alternative)?,
    ];
    let stage = if board.pvp_can_finish() {
        RaidForkStage::Withdrawal
    } else if game.plies < 10 {
        RaidForkStage::Opening
    } else {
        RaidForkStage::Contact
    };
    Ok(Some(RaidPlanFork {
        side,
        ply: game.plies,
        stage,
        alternatives,
    }))
}

fn raid_search_root(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    root: &mut SelfPlayNode,
    history: &mut BTreeMap<SelfPlayPosition, u8>,
    value: &LabSelfPlayValue,
    budget: usize,
) -> Result<usize, String> {
    raid_search_with_reply(config, board, side, root, history, (value, None), budget)
}

fn raid_native_attack_search(
    config: &Config,
    game: &mut RaidGame,
    root: &mut SelfPlayNode,
    (value, policy): (&LabSelfPlayValue, &LabSelfPlayPolicy),
    budget: usize,
    history: Option<[u8; 32]>,
) -> Result<usize, String> {
    let key = if let Some(history) = history
        && root.visits == 0
        && value.teacher_worker.is_none()
        && let Ok(board) = serde_json::to_vec(&game.board)
    {
        let mut sha = Sha256::new();
        sha.update((std::ptr::from_ref(value) as usize).to_le_bytes());
        sha.update((std::ptr::from_ref(policy) as usize).to_le_bytes());
        sha.update([match config.lab_pvp_evaluation {
            RaidEvaluationTerms::Honor => 0,
            RaidEvaluationTerms::Stars => 1,
            RaidEvaluationTerms::HonorThenStars => 2,
            RaidEvaluationTerms::ExpectedStars => 3,
            RaidEvaluationTerms::PreventThree => 4,
        }]);
        sha.update(budget.to_le_bytes());
        sha.update(history);
        sha.update(board);
        Some(<[u8; 32]>::from(sha.finalize()))
    } else {
        None
    };
    if let Some(key) = &key
        && let Some(chosen) = RAID_SEARCH_REUSE.with(|state| {
            let mut state = state.borrow_mut();
            let cache = state.as_mut().expect("The raid search cache is active");
            cache.attack_attempts += 1;
            let (cached, chosen) = cache.attacks.get(key)?;
            if !cached.restore(root) {
                return None;
            }
            cache.attack_hits += 1;
            Some(*chosen)
        })
    {
        // Native defence advances the rest of the turn and resets this
        // search tree. The attack planner still receives the edge statistics.
        return Ok(chosen);
    }

    let chosen = raid_search_with_reply(
        config,
        &game.board,
        game.side,
        root,
        &mut game.history,
        (value, None),
        budget,
    )?;
    if let Some(key) = key {
        RAID_SEARCH_REUSE.with(|state| {
            let mut state = state.borrow_mut();
            let cache = state.as_mut().expect("The raid search cache is active");
            if cache.attacks.len() < 4_096 {
                cache
                    .attacks
                    .insert(key, (RaidCachedRoot::capture(root), chosen));
            }
        });
    }
    Ok(chosen)
}

// A repeat in the native match means the same board AND effective controller
// state. Do not include an unconditional turn counter or recursive history.
fn raid_controller_key(
    game: &RaidGame,
    defender: Option<&RaidNativeDefence<'_>>,
    position: &SelfPlayPosition,
) -> Option<RaidPositionKey> {
    let siege = defender?.config.raid_siege.as_ref()?;
    if !siege.model.lab_search_repair?.history {
        return None;
    }
    let memory = &siege.memory;
    let mut attack = game.memory.attack.clone();
    attack.quiet_turns = attack.quiet_turns.min(9);
    let next = game.board.energy.saturating_add(1);
    let window = siege.model.lab_afterstates.iter().find_map(|step| {
        let RaidAfterstateTiming::Window {
            first,
            last,
            max_changes,
            min_gap,
            unlock: releases,
        } = step.timing
        else {
            return None;
        };
        if memory.lab_history_window_used || next > i32::from(last) {
            return None;
        }
        let progress = memory.lab_history_progress;
        let budget = max_changes.saturating_sub(progress.map_or(0, |p| p.changes));
        let unlock = progress.map_or(i32::from(first), |p| {
            i32::from(p.last_reply) + i32::from(min_gap)
        });
        let mut pending = [0; 8];
        for i in usize::from(max_changes - budget)..usize::from(max_changes) {
            pending[i] = (i32::from(releases[i]) - next).max(0);
        }
        Some((
            budget,
            (unlock - next).max(0),
            pending,
            &memory.lab_visible_pressure,
        ))
    });
    let mut sha = Sha256::new();
    sha.update(raid_position_key(position));
    sha.update(
        serde_json::to_vec(&(
            memory.course,
            memory.course_replies,
            window,
            attack,
            game.memory.attack_history,
        ))
        .ok()?,
    );
    Some(sha.finalize()[..16].try_into().unwrap())
}

fn raid_controller_visits(
    memory: &mut RaidPlanMemory,
    key: Option<RaidPositionKey>,
    physical: u8,
) -> u8 {
    let Some(key) = key else {
        return physical;
    };
    let count = memory.controller_visits.entry(key).or_default();
    *count = count.saturating_add(1);
    // Keep an independent ceiling even if pressure or the attack goal drifts.
    if physical >= 6 { physical } else { *count }
}

fn raid_attack_history_fingerprint(history: &BTreeMap<SelfPlayPosition, u8>) -> [u8; 32] {
    // Future keys extend this starting history with the actual positions
    // visited by this raid. MCTS balances its own temporary history visits.
    let mut sha = Sha256::new();
    sha.update([0]);
    sha.update(history.len().to_le_bytes());
    for (position, visits) in history {
        sha.update(raid_position_key(position));
        sha.update([*visits]);
    }
    sha.finalize().into()
}

fn raid_search_with_reply(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    root: &mut SelfPlayNode,
    history: &mut BTreeMap<SelfPlayPosition, u8>,
    (value, reply_policy): (&LabSelfPlayValue, Option<&LabSelfPlayPolicy>),
    budget: usize,
) -> Result<usize, String> {
    self_play_board_teacher(config, board, side, &mut root.edges, Some(value))?;
    raid_search_continue(
        config,
        board,
        side,
        root,
        history,
        (value, reply_policy),
        budget,
    )
}

fn raid_search_continue(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    root: &mut SelfPlayNode,
    history: &mut BTreeMap<SelfPlayPosition, u8>,
    (value, reply_policy): (&LabSelfPlayValue, Option<&LabSelfPlayPolicy>),
    budget: usize,
) -> Result<usize, String> {
    let mut search = raid_search_context(config, history, value);
    search.reply_policy = reply_policy;
    raid_run_simulations(board, side, root, &mut search, budget, None)
}

fn raid_run_simulations(
    board: &Battle,
    side: SelfPlaySide,
    root: &mut SelfPlayNode,
    search: &mut SelfPlaySearch<'_>,
    budget: usize,
    deadline: Option<std::time::Instant>,
) -> Result<usize, String> {
    for _ in 0..budget {
        if deadline.is_some_and(|end| std::time::Instant::now() >= end) {
            return Err("Attack search timed out".into());
        }
        root.search(board, side, search.depth_limit, search)?;
    }
    let choice = root.select(false, &mut SelfPlayRng(0));
    Ok(self_play_tempo_choice(
        search.config,
        side,
        root,
        choice,
        search.value,
    ))
}

fn raid_search_context<'a>(
    config: &'a Config,
    history: &'a mut BTreeMap<SelfPlayPosition, u8>,
    value: &'a LabSelfPlayValue,
) -> SelfPlaySearch<'a> {
    SelfPlaySearch {
        config,
        history,
        value: Some(value),
        reply_policy: None,
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: false,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    }
}

#[derive(Deserialize)]
struct RaidPattern {
    base: String,
    seed: u64,
    radius: i32,
    archived_opponent: bool,
}

impl RaidPattern {
    fn deploy(&self, c: &Config, board: &mut Battle) -> Result<Vec<[i32; 2]>, String> {
        let attackers = board.own();
        if self.radius > 0 {
            if !(1..=8).contains(&self.radius) {
                return Err("Raid pattern deployment radius must be 0–8".into());
            }
            board.phase = "placement".into();
            let mut rng = SelfPlayRng(self.seed);
            let mut shift =
                || (rng.uniform() * f64::from(2 * self.radius + 1)) as i32 - self.radius;
            let [dx, dy] = [shift(), shift()];
            for &i in &attackers {
                let unit = &board.units[i];
                let uid = unit.uid.clone();
                let [x, y] = unit.cell().map(|v| v - OFFSET);
                let offsets = std::iter::once([dx, dy])
                    .chain(std::iter::repeat_with(|| [shift(), shift()]).take(8));
                for [a, b] in offsets {
                    if board.reposition(c, &uid, [x + a, y + b]) {
                        break;
                    }
                }
            }
            // Start activates the idle garrison next to the new landing.
            for unit in &mut board.units {
                if unit.enemy && unit.kind == "unit" && unit.mode == 2 && !unit.by_trigger {
                    unit.mode = 0;
                }
            }
            board.start(c)?;
        }
        Ok(attackers.iter().map(|&i| board.units[i].cell()).collect())
    }
}

#[derive(Clone, Copy)]
pub enum LabRaidDefender<'a> {
    Rules,
    NativeRules,
    NativeSiege(&'a std::sync::Arc<RaidSiegeModel>),
    Search,
    Budgeted(usize, Option<&'a LabRaidOutcomeModel>),
    Plan(RaidPlanSearchMode),
    OutcomeRanker(&'a LabRaidOutcomeModel, LabRaidOutcomeStrategy),
    EndgameTeacher,
    ContactTeacher,
    MatchedTeacher,
    MatchedTactics,
    MatchedPool(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    AnchoredTactics(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    CounterplayTeacher(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    WideTeacher(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy, bool),
    WideVetoTeacher {
        value: &'a LabSelfPlayValue,
        policy: &'a LabSelfPlayPolicy,
        objectives: bool,
        focus: Option<&'a LabRaidAttackFocus>,
        one_change: bool,
        verify_first_contact: bool,
        review_new_phases: bool,
        precontact_plans: bool,
        opening_archive_veto: Option<&'a LabSelfPlayPolicy>,
        guard_followups: bool,
    },
    ThreatTeacher(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy, bool),
    SelectiveThreatTeacher(
        &'a LabSelfPlayValue,
        &'a LabSelfPlayPolicy,
        bool,
        Option<&'a LabRaidAttackFocus>,
        bool,
    ),
    StudentPositionsTeacher(
        &'a LabSelfPlayValue,
        &'a LabSelfPlayPolicy,
        usize,
        Option<&'a LabRaidOutcomeModel>,
    ),
    Weights(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LabRaidTeacherJob {
    Outcomes,
    CrossCheck,
    GroundedFeatures,
    RelationalFeatures,
    ContactFeatures,
}

pub enum LabRaidControllerMode<'a> {
    Collect,
    CollectCommitments,
    OpeningFeatures,
    OpponentLeague {
        opponent: &'a LabSelfPlayPolicy,
        include_forecast: bool,
    },
    DefenceTournament {
        opponent: &'a LabSelfPlayPolicy,
        entrants: &'a [(&'a str, LabRaidDefender<'a>)],
        opening_probe: bool,
        stress_attacker: Option<(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy, usize)>,
        payout_search_attack: bool,
        mine_attack_payouts: bool,
        attack_strategies: bool,
        goal_model: Option<&'a LabRaidGoalModel>,
        archived_volley_test: bool,
    },
    OnPolicyTeacher {
        opponent: &'a LabSelfPlayPolicy,
        job: LabRaidTeacherJob,
    },
    TrajectoryValue {
        opponent: &'a LabSelfPlayPolicy,
        matched: bool,
    },
    NativeHqTeacher {
        opponent: &'a LabSelfPlayPolicy,
        defender: &'a std::sync::Arc<RaidSiegeModel>,
        independent: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
        verifier: Option<(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy, usize)>,
        verify_pursue_stars: bool,
        verify_search_settlement: bool,
        archive_search_settlement: bool,
        shortlist: bool,
        all_candidates: bool,
        contact_depth: Option<usize>,
        independent_budget: usize,
        independent_prefix: bool,
        verifier_prefix: bool,
        recorded_prefix: bool,
        archived_plans: bool,
        archived_coverage: bool,
        recorded_followup: usize,
        verify_volley_pairs: bool,
        verify_route_pairs: bool,
        headquarters_proof: bool,
        course_replies: Option<u8>,
        tactical: bool,
        compact_rollouts: bool,
        early_pressure: bool,
        offers_only: bool,
        approach_probe: bool,
        first_percentage_star: bool,
        first_percentage_pressure: bool,
        precontact_plans: bool,
        precontact_route_context: bool,
        native_distillation: bool,
        board_trajectory: bool,
        decision_labels: bool,
        verify_prefix_improvements: bool,
    },
    PlanDistillation {
        opponent: &'a LabSelfPlayPolicy,
        student: &'a LabRaidOutcomeModel,
    },
    PatternTeacher {
        opponent: &'a LabSelfPlayPolicy,
        depth: usize,
    },
    PatternMatch {
        opponent: &'a LabSelfPlayPolicy,
        candidate: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
        include_parent: bool,
        audit: bool,
    },
    PlanSearch {
        opponent: &'a LabSelfPlayPolicy,
        include_parent: bool,
        search_mode: RaidPlanSearchMode,
        trace: bool,
    },
    Compare(&'a LabSelfPlayValue),
    AttackAudit(&'a LabSelfPlayValue),
    League {
        reference: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
        candidate: Option<&'a LabSelfPlayValue>,
    },
}

fn raid_opening_features(config: &Config, board: &Battle) -> Vec<f64> {
    let side = SelfPlaySide::Defence;
    let headquarters = lab_headquarters(board).and_then(|hq| board.index(&hq.uid));
    let mut features = Vec::new();
    features.extend(self_play_value_features(board, side));
    features.extend(self_play_contact_features(board, side));
    features.extend(raid_objective_inputs(config, board, side));
    features.extend(self_play_mobility_features(config, board, side));
    features.extend(self_play_building_approaches(config, board, headquarters).map(f64::from));
    features
}

fn raid_prefix_features(config: &Config, game: &RaidGame) -> Vec<f64> {
    let board = &game.board;
    let score = board.pvp_score().expect("Raid prefix needs a PvP score");
    let payoff = |payout: RaidPayout| raid_search_payout(config, board, payout);
    let settled = raid_official_payout(config, board);
    let withdrawal = raid_available_payout(config, board, game.side);
    let (own, guards) = self_play_sides(board, SelfPlaySide::Attack);
    let health = |side: &[usize]| {
        side.iter()
            .map(|&i| f64::from(board.units[i].hp) / 32.)
            .sum::<f64>()
    };
    let remaining = |unit: &Unit| f64::from(unit.hp.max(0)) / f64::from(unit.hp_max.max(1));
    let headquarters = lab_headquarters(board);
    let buildings = board.units.iter().filter(|unit| crate::pvp::eligible(unit));
    let structure_health = buildings.map(remaining).sum::<f64>() / score.total.max(1) as f64;
    let progress = pvp_withdrawal_features(board);
    vec![
        f64::from(settled.is_some()),
        settled.map_or(0., payoff),
        f64::from(withdrawal.is_some()),
        withdrawal.map_or(0., payoff),
        f64::from(score.stars) / 3.,
        score.destroyed as f64 / score.total.max(1) as f64,
        headquarters.map_or(0., remaining),
        structure_health,
        own.len() as f64 / 12.,
        guards.len() as f64 / 12.,
        health(&own),
        health(&guards),
        progress[3],
        progress[4],
        progress[5],
        game.plies as f64 / 24.,
    ]
}

fn audit_raid_pattern<'a>(
    runner: &mut RaidMatch<'a>,
    start: &RaidGame,
    attacker: RaidPilot<'a>,
    candidate: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    handoff: bool,
) -> Result<Value, String> {
    runner.pilots = [attacker, RaidPilot::Search];
    let mut parent_trace = Vec::new();
    let parent = runner.play_with_teacher(
        start.clone(),
        None,
        None,
        Some(&mut parent_trace),
        None,
        None,
    )?;
    let mut capture = RaidRegressionCapture {
        parent: &parent_trace,
        parent_stars: parent.payout.as_ref().map_or(0, |payout| payout.stars),
        first: None,
        recent: VecDeque::new(),
        before_extra_star: None,
    };
    runner.pilots[1] = RaidPilot::Reference(candidate.0, candidate.1);
    let mut candidate_trace = Vec::new();
    let learned = runner.play_with_teacher(
        start.clone(),
        None,
        None,
        handoff.then_some(&mut candidate_trace),
        Some(&mut capture),
        None,
    )?;
    let first_divergence = capture.first.as_ref().map(|turn| turn.game.plies + 1);
    let mut forks = Vec::new();
    let before_star = capture.before_extra_star.into_iter().flatten();
    for (first, turn) in capture
        .first
        .into_iter()
        .map(|turn| (true, turn))
        .chain(before_star.map(|turn| (false, turn)))
        .filter(|_| !handoff)
    {
        let board = &turn.game.board;
        if turn.game.side != SelfPlaySide::Defence
            || !first && Some(turn.game.plies + 1) == first_divergence
        {
            continue;
        }
        let alternative = if first {
            parent_trace[turn.game.plies].action
        } else {
            let mut rng = SelfPlayRng(0);
            let (mut root, _) = self_play_root(
                runner.config,
                board,
                SelfPlaySide::Defence,
                Default::default(),
                Some(runner.policy),
                false,
                &mut rng,
            );
            let mut history = turn.game.history.clone();
            let index = raid_search_root(
                runner.config,
                board,
                SelfPlaySide::Defence,
                &mut root,
                &mut history,
                runner.value,
                runner.budget,
            )?;
            root.edges[index].action
        };
        if alternative == turn.action {
            continue;
        }
        let position = SelfPlayPolicyPosition::new(board, SelfPlaySide::Defence);
        let context = PolicyInputContext::new(&runner.policy.format, runner.config, &position);
        let actions = [turn.action, alternative];
        let features =
            actions.map(|action| context.with_features(&position, action, <[f32]>::to_vec));
        let play = |action| {
            let mut branch = turn.game.clone();
            branch.apply(runner.config, action)?;
            runner.play(branch, None)
        };
        forks.push(json!({
            "ply": turn.game.plies + 1,
            "first_divergence": first,
            "position": board,
            "history": turn.game.history.iter().collect::<Vec<_>>(),
            "memory": turn.game.memory,
            "actions": actions,
            "features": features,
            "candidate_action": play(turn.action)?,
            "parent_action": play(alternative)?,
        }));
    }
    let switched = if handoff {
        audit_raid_handoff(
            runner,
            start,
            candidate,
            &parent,
            &learned,
            &candidate_trace,
        )?
    } else {
        None
    };
    Ok(json!({
        "parent": parent,
        "candidate": learned,
        "first_divergence": first_divergence,
        "forks": forks,
        "handoff": switched,
    }))
}

fn audit_raid_handoff<'a>(
    runner: &mut RaidMatch<'a>,
    start: &RaidGame,
    candidate: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    parent: &RaidGameResult,
    learned: &RaidGameResult,
    candidate_trace: &[RaidDecisionTrace],
) -> Result<Option<Value>, String> {
    let (Some(target), Some(regressed)) = (parent.payout, learned.payout) else {
        return Ok(None);
    };
    if regressed.honor <= target.honor {
        return Ok(None);
    }
    // Both endpoints are known. Holding the candidate for one extra move at
    // the boundary isolates that defence action with the same later policy.
    let mut rescued = 0;
    let mut lost = learned.plies / 2;
    let mut late = None;
    let mut unknown = BTreeSet::new();
    let probes = lost.max(1).ilog2() * 2 + 1;
    for _ in 0..probes {
        if lost <= rescued + 1 {
            break;
        }
        let middle = (rescued + lost) / 2;
        let Some(cut) = (rescued + 1..lost)
            .filter(|cut| !unknown.contains(cut))
            .min_by_key(|cut| cut.abs_diff(middle))
        else {
            return Ok(None);
        };
        runner.pilots[1] = RaidPilot::CandidatePrefix {
            turns: cut,
            models: candidate,
        };
        let result = runner.play(start.clone(), None)?;
        match result.payout {
            Some(payout) if payout.honor <= target.honor => rescued = cut,
            Some(_) => {
                lost = cut;
                late = Some(result);
            }
            None => {
                unknown.insert(cut);
            }
        }
    }
    if lost != rescued + 1 {
        return Ok(None);
    }
    let mut capture = RaidRegressionCapture {
        parent: candidate_trace,
        parent_stars: u32::MAX,
        first: None,
        recent: VecDeque::new(),
        before_extra_star: None,
    };
    runner.pilots[1] = RaidPilot::CandidatePrefix {
        turns: rescued,
        models: candidate,
    };
    let early =
        runner.play_with_teacher(start.clone(), None, None, None, Some(&mut capture), None)?;
    if early
        .payout
        .is_none_or(|payout| payout.honor > target.honor)
    {
        return Err("The policy handoff could not reproduce its settled payout".into());
    }
    let Some(turn) = capture
        .first
        .filter(|turn| turn.game.side == SelfPlaySide::Defence && turn.game.plies / 2 == rescued)
    else {
        return Ok(None);
    };
    let late = late.as_ref().unwrap_or(learned);
    let old_action = candidate_trace[turn.game.plies].action;
    let actions = [old_action, turn.action];
    let position = SelfPlayPolicyPosition::new(&turn.game.board, SelfPlaySide::Defence);
    let context = PolicyInputContext::new(&runner.policy.format, runner.config, &position);
    let features = actions.map(|action| context.with_features(&position, action, <[f32]>::to_vec));
    Ok(Some(json!({
        "ply": turn.game.plies + 1,
        "position": turn.game.board,
        "history": turn.game.history.iter().collect::<Vec<_>>(),
        "memory": turn.game.memory,
        "actions": actions,
        "features": features,
        "candidate_action": late,
        "parent_action": early,
    })))
}

#[derive(Deserialize)]
struct RaidTournamentAudit {
    attacker: String,
    reference: String,
    candidate: String,
    #[serde(default)]
    token_replies: Vec<usize>,
    #[serde(default)]
    trace: bool,
    #[serde(default)]
    native_pre_star: bool,
    #[serde(default)]
    native_handoff: Vec<usize>,
    #[serde(default)]
    native_handoff_first: bool,
    /// Replay the discovery attack up to the fork, then let a different
    /// attacker continue both branches with the same native defence memory.
    #[serde(default)]
    native_attack_prefix: Vec<SelfPlayAction>,
    /// Empty for discovery, otherwise a fixed witness prefix.
    #[serde(default)]
    switch_boundary: Option<Vec<SelfPlayAction>>,
    #[serde(default)]
    native_handoff_rounds: usize,
    #[serde(default)]
    native_handoff_durations: Vec<usize>,
    #[serde(default)]
    native_handoff_fingerprints: bool,
    #[serde(default)]
    capture_native_handoff_inputs: bool,
    #[serde(default)]
    capture_native_handoff_leaves: bool,
    #[serde(default)]
    probes: Vec<RaidAuditProbe>,
    #[serde(default)]
    sequence: Vec<RaidAuditProbe>,
    #[serde(default)]
    attack_probes: Vec<RaidAuditProbe>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct RaidAuditProbe {
    ply: usize,
    action: SelfPlayAction,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    history_choice: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    course: Option<DefenceCourse>,
}

#[derive(Clone, Copy)]
struct RaidAuditFinish {
    settle_at_stop: bool,
    repetition_challenges: usize,
}

impl RaidAuditFinish {
    fn observers<'a, 'b>(self) -> RaidObservers<'a, 'b> {
        RaidObservers {
            settle_at_stop: self.settle_at_stop,
            repetition_challenges: self.repetition_challenges,
            ..Default::default()
        }
    }
}

struct RaidNativeAudit<'a> {
    reference: &'a std::sync::Arc<RaidSiegeModel>,
    plies: BTreeSet<usize>,
    proposals: Vec<RaidAuditProbe>,
}

#[derive(Clone, Copy, Deserialize)]
struct RaidCounterplayFollowup {
    attack: SelfPlayAction,
    reply: RaidAuditProbe,
}

struct RaidCounterplayFollowupRun {
    probe: RaidCounterplayFollowup,
    collect_inputs: bool,
    applied: bool,
    inputs: Option<Vec<f32>>,
}

#[derive(Serialize)]
struct RaidCounterplayReplyRisk {
    stars: u32,
    headquarters_hp: i32,
    attacker_material: f64,
    tested_actions: usize,
}

fn raid_counterplay_reply_risk(
    c: &Config,
    game: &RaidGame,
) -> Result<RaidCounterplayReplyRisk, String> {
    raid_counterplay_reply_risk_for_board(c, &game.board, game.side)
}

fn raid_counterplay_reply_risk_for_board(
    c: &Config,
    board: &Battle,
    side: SelfPlaySide,
) -> Result<RaidCounterplayReplyRisk, String> {
    let headquarters_hp = |board: &Battle| lab_headquarters(board).map_or(0, |hq| hq.hp);
    let stars = |board: &Battle| board.pvp_score().map_or(0, |score| score.stars.min(3));
    let mut risk = RaidCounterplayReplyRisk {
        stars: stars(board),
        headquarters_hp: headquarters_hp(board),
        attacker_material: self_play_material(board),
        tested_actions: 0,
    };
    if side != SelfPlaySide::Attack || self_play_terminal(board).is_some() {
        return Ok(risk);
    }
    for edge in self_play_action_candidates(c, board, SelfPlaySide::Attack, false) {
        let mut branch = board.clone();
        if !self_play_apply_attacker(c, &mut branch, edge.action)? {
            continue;
        }
        risk.tested_actions += 1;
        risk.stars = risk.stars.max(stars(&branch));
        risk.headquarters_hp = risk.headquarters_hp.min(headquarters_hp(&branch));
        risk.attacker_material = risk.attacker_material.max(self_play_material(&branch));
    }
    Ok(risk)
}

#[derive(Deserialize)]
struct RaidCounterplayRequest {
    defender: String,
    strategy: Option<String>,
    attack_memory: Option<RaidAttackPlan>,
    attack_prefix: Vec<SelfPlayAction>,
    #[serde(default)]
    defence_prefix: Vec<RaidAuditProbe>,
    original_response: SelfPlayAction,
    replacement: RaidAuditProbe,
    #[serde(default)]
    collect_inputs: bool,
    #[serde(default)]
    preview_reply: bool,
    #[serde(default)]
    reply_risk: bool,
    #[serde(default)]
    alternative_only: bool,
    #[serde(default)]
    settle_at_stop: bool,
    #[serde(default)]
    repetition_challenges: usize,
    observed_next_attack: Option<SelfPlayAction>,
    #[serde(default)]
    retain_first_in_control: bool,
    #[serde(default)]
    digest_commands: bool,
    followup: Option<RaidCounterplayFollowup>,
    // An empty list records what the search considered without rolling out any branches.
    root_alternatives: Option<Vec<RaidAuditProbe>>,
    #[serde(default)]
    export_next_reply: bool,
    #[serde(default)]
    export_afterstates: bool,
    #[serde(default)]
    root_courses: Vec<RaidLabCourse>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidCourseCheckpointRequest {
    defender: String,
    attacker: String,
}

fn raid_course_checkpoint(
    runner: &RaidMatch<'_>,
    start: RaidGame,
    defender: &std::sync::Arc<RaidSiegeModel>,
    attack_budget: usize,
) -> Result<Option<Value>, String> {
    const REPLIES: usize = 4;
    let prefix = RaidMatch {
        limit: REPLIES * 2,
        measure_defence: false,
        ..runner.clone()
    };
    let mut trace = Vec::new();
    prefix.play_resumed(
        start.clone(),
        RaidResume::default(),
        RaidObservers {
            trace: Some(&mut trace),
            ..Default::default()
        },
    )?;
    let mut turns = Vec::new();
    for reply in 1..=REPLIES {
        let attack = trace
            .iter()
            .find(|turn| turn.ply == reply * 2 - 1 && turn.side == SelfPlaySide::Attack);
        let defence = trace
            .iter()
            .find(|turn| turn.ply == reply * 2 && turn.side == SelfPlaySide::Defence);
        let Some((attack, defence)) = attack.zip(defence) else {
            return Ok(None);
        };
        turns.push((attack.action, defence.action));
    }
    let ((attack, reply), played) = turns.split_last().ok_or("Missing checkpoint turn")?;
    let mut line = RaidSettlementLine {
        game: start,
        defender: RaidNativeDefence::new(runner.config, Some(defender))?,
        attacks: Vec::new(),
    };
    for &(attack, reply) in played {
        if !line.play_recorded_command(
            |config, board| self_play_apply_attacker(config, board, attack),
            Some(reply),
        )? {
            return Err("The checkpoint did not reproduce the traced attack".into());
        }
    }
    let memory = line
        .defender
        .memory()
        .ok_or("Missing course checkpoint memory")?;
    raid_course_branches(
        runner,
        defender,
        (line.game, memory),
        |config, board| self_play_apply_attacker(config, board, *attack),
        RaidArchiveCoursePoint {
            command: REPLIES,
            phase: RaidLabCoursePhase::FourthReply,
        },
        Some(*reply),
        attack_budget,
    )
    .map(Some)
}

fn verify_native_raid_counterplay<'a>(
    runner: &mut RaidMatch<'a>,
    start: RaidGame,
    defender: &'a std::sync::Arc<RaidSiegeModel>,
    request: RaidCounterplayRequest,
) -> Result<Value, String> {
    let (last, prefix) = request
        .attack_prefix
        .split_last()
        .ok_or("Missing counterplay attack prefix")?;
    if start.plies + 2 * request.attack_prefix.len() != request.replacement.ply {
        return Err("The attack prefix must end on the turn of the replaced reply".into());
    }
    let mut replies = BTreeMap::new();
    for &probe in &request.defence_prefix {
        if probe.ply <= start.plies
            || probe.ply >= request.replacement.ply
            || !(probe.ply - start.plies).is_multiple_of(2)
            || replies.insert(probe.ply, probe).is_some()
        {
            return Err("Counterplay prefix needs distinct earlier defensive plies".into());
        }
    }
    if request.export_next_reply
        && !request
            .root_alternatives
            .as_ref()
            .is_some_and(|offers| !offers.is_empty())
    {
        return Err("The next reply is exported from completed root branches".into());
    }
    let next_ply = request.replacement.ply + 2;
    if request
        .followup
        .is_some_and(|followup| followup.reply.ply != next_ply)
    {
        return Err("Counterplay follow-up must be the next defensive reply".into());
    }
    if request.retain_first_in_control
        && (request.observed_next_attack.is_none()
            || request.followup.is_none()
            || request.alternative_only
            || request.preview_reply
            || request.collect_inputs)
    {
        return Err(
            "A second-reply comparison needs a shared first reply and observed attack".into(),
        );
    }
    if request
        .observed_next_attack
        .zip(request.followup)
        .is_some_and(|(attack, followup)| attack != followup.attack)
    {
        return Err("The observed attack must trigger the proposed second reply".into());
    }
    if request.reply_risk && !request.preview_reply {
        return Err("Counterplay reply risk needs a preview".into());
    }
    if request.alternative_only
        && (request.preview_reply || request.collect_inputs || request.followup.is_none())
    {
        return Err("An alternative-only rollout needs a complete, uninstrumented sequence".into());
    }
    if request.repetition_challenges > 2 {
        return Err("A counterplay replay accepts at most two new attack goals".into());
    }
    if !request.root_courses.is_empty()
        && (request.root_alternatives.is_none()
            || request.root_courses.len() > 4
            || request
                .root_courses
                .iter()
                .any(|course| course.replies == 0))
    {
        return Err("Root courses require root coverage and up to four nonempty courses".into());
    }
    if let Some(alternatives) = &request.root_alternatives
        && (request.preview_reply
            || request.collect_inputs
            || request.alternative_only
            || request.followup.is_some()
            || request.observed_next_attack.is_some()
            || request.settle_at_stop
            || alternatives
                .iter()
                .any(|probe| probe.ply != request.replacement.ply))
    {
        return Err("Root coverage compares single replies with natural settlement".into());
    }
    if request.export_afterstates
        && (request.root_alternatives.is_none() || !request.root_courses.is_empty())
    {
        return Err("Afterstate export needs single-move root alternatives".into());
    }
    if request.preview_reply {
        runner.limit = runner.limit.min(next_ply);
    }
    let mut line = RaidSettlementLine {
        game: start,
        defender: RaidNativeDefence::new(runner.config, Some(defender))?,
        attacks: Vec::new(),
    };
    for &action in prefix {
        let forced = replies.get(&(line.game.plies + 2));
        if let Some(probe) = forced {
            line.defender.apply_probe(*probe)?;
        }
        if !line.play_recorded_command(
            |config, board| self_play_apply_attacker(config, board, action),
            forced.map(|probe| probe.action),
        )? || self_play_terminal(&line.game.board).is_some()
        {
            return Err("The recorded attack prefix did not reproduce a live raid".into());
        }
    }
    let resume = |mut line: RaidSettlementLine<'_>,
                  replacement: Option<RaidAuditProbe>,
                  expected: Option<SelfPlayAction>,
                  apply_followup| {
        if let Some(probe) = replacement {
            line.defender.apply_probe(probe)?;
        } else if request.collect_inputs {
            line.defender.probe(RaidNativeProbeOptions {
                scope: RaidOverrideScope::Tactical,
                after_ply: 0,
                all_candidates: true,
                contact_depth: None,
                headquarters_proof: false,
                courses_only: false,
                comparison: Some((request.replacement.action, request.replacement.course)),
            })?;
        }
        let position = self_play_position(&line.game.board, line.game.side);
        let controller = raid_controller_key(&line.game, Some(&line.defender), &position);
        let count = line.game.history.entry(position).or_default();
        *count = count.saturating_add(1);
        raid_controller_visits(&mut line.game.memory, controller, *count);
        let report = line.defender.turn(&mut line.game.board, |config, board| {
            self_play_apply_attacker(config, board, *last)
        })?;
        let mut report = report.ok_or("Counterplay replay needs a defensive reply")?;
        if expected.is_some() && report.action != expected {
            return Err("Counterplay replay did not apply the expected defensive reply".into());
        }
        let inputs = report.hq_probes.pop().map(|probe| probe.inputs);
        line.game.advance();
        line.game.advance();
        if let Some(memory) = &request.attack_memory {
            line.game.memory.attack = memory.clone();
        }
        let mut moves = Vec::new();
        let mut risk = None;
        let attack_probe =
            replacement
                .and(request.observed_next_attack)
                .map(|action| RaidAuditProbe {
                    ply: next_ply - 1,
                    action,
                    course: None,
                    history_choice: false,
                });
        let mut followup = replacement
            .filter(|_| apply_followup)
            .and(request.followup)
            .map(|probe| RaidCounterplayFollowupRun {
                probe,
                collect_inputs: request.collect_inputs,
                applied: false,
                inputs: None,
            });
        let game = runner.play_resumed(
            line.game,
            RaidResume {
                native_memory: line.defender.memory(),
                ..Default::default()
            },
            RaidObservers {
                trace: (request.preview_reply
                    || request.digest_commands
                    || request.export_next_reply)
                    .then_some(&mut moves),
                trace_attack_memory: request.export_next_reply,
                attack_probe,
                counterplay_followup: followup.as_mut(),
                counterplay_reply_risk: request.reply_risk.then_some(&mut risk),
                settle_at_stop: request.settle_at_stop && !request.preview_reply,
                repetition_challenges: if request.preview_reply {
                    0
                } else {
                    request.repetition_challenges
                },
                ..Default::default()
            },
        )?;
        Ok::<_, String>((game, inputs, moves, followup, risk))
    };
    if let Some(alternatives) = &request.root_alternatives {
        let mut inspected = line.clone();
        inspected.defender.capture_root()?;
        if request.export_afterstates {
            inspected
                .defender
                .config
                .raid_siege
                .as_mut()
                .ok_or("Afterstates need native Mini")?
                .capture_afterstates = true;
        }
        let report = inspected
            .defender
            .turn(&mut inspected.game.board, |config, board| {
                self_play_apply_attacker(config, board, *last)
            })?
            .ok_or("Root coverage needs a defensive reply")?;
        let root = report.root.ok_or("Missing root coverage")?;
        if report.action != Some(request.original_response) {
            return Err("Root inspection changed the reference reply".into());
        }
        let mut result = json!({
            "ply": request.replacement.ply, "selected": report.action,
            "root": root, "plans": report.plan_predictions,
        });
        if request.export_afterstates {
            let before = root
                .before_reply
                .as_deref()
                .ok_or("Missing defensive root for local inputs")?;
            result["tokens"] = json!(history_afterstate::tokens(before));
            let local = |action| history_afterstate::local_inputs(before, action);
            let sample = |board: &Battle, action| {
                let side = SelfPlaySide::Attack;
                let mut x = self_play_reply_value_inputs(board, side, &defender.value);
                x.extend(raid_objective_inputs(runner.config, board, side));
                json!({"features": x, "local": local(action).as_slice(), "payout": raid_official_payout(runner.config, board)})
            };
            let stock = sample(&inspected.game.board, request.original_response);
            result["eligible"] = json!(root.history_reference.is_some());
            result["selected_course"] = json!(root.selected_course);
            result["menu_order"] = json!(root.menu_order(request.original_response));
            result["stars_before_reply"] =
                json!(before.pvp_score().ok_or("Missing pre-reply score")?.stars);
            result["mix_action"] = json!(root.mix_action);
            result["budget_before"] = json!(root.budget_before);
            result["reference"] = json!(root.history_reference.map(|(action, _)| action));
            result["reference_course"] =
                json!(root.history_reference.and_then(|(_, course)| course));
            result["history"] = json!(root.history_inputs);
            let mut states = vec![stock.clone()];
            let mut offers = Vec::new();
            for (course, action, features, stars) in &root.afterstate_offers {
                if Some(*action) == report.action {
                    if stock["features"] != json!(features)
                        || stock["payout"].get("stars") != stars.map(|v| json!(v)).as_ref()
                    {
                        return Err("The split and native reference afterstates differ".into());
                    }
                    continue;
                }
                let label = root
                    .history_reference
                    .filter(|(reference, _)| reference == action)
                    .map_or(Some(*course), |(_, label)| label);
                offers.push(json!({"probe": RaidAuditProbe { ply: request.replacement.ply, action: *action, course: label, history_choice: false },
                    "features": features, "local": local(*action).as_slice(), "terminal_stars": stars}));
            }
            result["offers"] = json!(offers);
            for probe in alternatives {
                if !root.candidates.iter().any(|e| e.action == probe.action) {
                    return Err("The requested afterstate needs a legal action".into());
                }
                let mut branch = line.clone();
                branch.defender.apply_probe(*probe)?;
                let replay = branch
                    .defender
                    .turn(&mut branch.game.board, |config, board| {
                        self_play_apply_attacker(config, board, *last)
                    })?;
                if replay.and_then(|r| r.action) != Some(probe.action) {
                    return Err("The native engine played a different afterstate action".into());
                }
                states.push(sample(&branch.game.board, probe.action));
            }
            result["afterstates"] = json!(states);
            return Ok(result);
        }
        if !alternatives.is_empty() || !request.root_courses.is_empty() {
            let (original, _, original_moves, _, _) =
                resume(line.clone(), None, Some(request.original_response), false)?;
            let mut branches = Vec::with_capacity(alternatives.len());
            for &probe in alternatives {
                if probe.action == request.original_response
                    || !root
                        .candidates
                        .iter()
                        .any(|edge| edge.action == probe.action)
                {
                    return Err("Root coverage needs a different legal reply".into());
                }
                let (outcome, _, moves, _, _) =
                    resume(line.clone(), Some(probe), Some(probe.action), false)?;
                let mut branch = json!({
                    "probe": probe, "outcome": outcome,
                    "headquarters_destroyed": outcome.headquarters_destroyed,
                });
                if request.digest_commands {
                    branch["suffix_digest"] = json!(raid_command_digest(&moves)?);
                }
                if request.export_next_reply {
                    branch["next_turn"] = json!(moves.get(..2));
                }
                branches.push(branch);
            }
            result["original"] = json!(original);
            result["original_headquarters_destroyed"] = json!(original.headquarters_destroyed);
            result["alternatives"] = json!(branches);
            if request.digest_commands {
                result["original_suffix_digest"] = json!(raid_command_digest(&original_moves)?);
            }
            if !request.root_courses.is_empty() {
                let mut courses = Vec::with_capacity(request.root_courses.len());
                for &course in &request.root_courses {
                    let mut trial = line.clone();
                    trial.defender.inject_course(course)?;
                    let (outcome, _, moves, _, _) = resume(trial, None, None, false)?;
                    let mut branch = json!({"course": course, "outcome": outcome,
                        "headquarters_destroyed": outcome.headquarters_destroyed});
                    if request.digest_commands {
                        branch["suffix_digest"] = json!(raid_command_digest(&moves)?);
                    }
                    courses.push(branch);
                }
                result["course_alternatives"] = json!(courses);
            }
        }
        return Ok(result);
    }
    if request.preview_reply {
        let mut result = json!({"ply": request.replacement.ply});
        if request.collect_inputs {
            let (_, inputs, _, _, risk) =
                resume(line.clone(), None, Some(request.original_response), false)?;
            result["inputs"] = json!(inputs);
            if let Some(risk) = risk {
                result["original_risk"] = json!(risk);
            }
        }
        let (_, _, moves, followup, risk) = resume(
            line,
            Some(request.replacement),
            Some(request.replacement.action),
            true,
        )?;
        result["moves"] = json!(moves);
        if let Some(risk) = risk {
            result["reply_risk"] = json!(risk);
        }
        if let Some(followup) = followup {
            result["followup_applied"] = json!(followup.applied);
            result["followup_inputs"] = json!(followup.inputs);
        }
        return Ok(result);
    }
    if request.alternative_only {
        let (alternative, _, _, followup, _) = resume(
            line,
            Some(request.replacement),
            Some(request.replacement.action),
            true,
        )?;
        return Ok(json!({
            "ply": request.replacement.ply,
            "alternative": alternative,
            "followup_applied": followup.is_some_and(|followup| followup.applied),
        }));
    }
    let (control, expected) = if request.retain_first_in_control {
        (Some(request.replacement), request.replacement.action)
    } else {
        (None, request.original_response)
    };
    let (original, inputs, original_moves, _, _) =
        resume(line.clone(), control, Some(expected), false)?;
    let (alternative, _, alternative_moves, followup, _) = resume(
        line,
        Some(request.replacement),
        Some(request.replacement.action),
        true,
    )?;
    let mut result = json!({
        "ply": request.replacement.ply,
        "original": original,
        "alternative": alternative,
        "original_headquarters_destroyed": original.headquarters_destroyed,
        "alternative_headquarters_destroyed": alternative.headquarters_destroyed,
    });
    if request.digest_commands {
        result["command_digests"] = json!({
            "original": raid_command_digest(&original_moves)?,
            "alternative": raid_command_digest(&alternative_moves)?,
        });
    }
    if let Some(followup) = followup {
        result["followup_applied"] = json!(followup.applied);
        result["followup_inputs"] = json!(followup.inputs);
    }
    if let Some(inputs) = inputs {
        result["inputs"] = json!(inputs);
    }
    Ok(result)
}

fn replay_raid_audit_probe(
    runner: &mut RaidMatch<'_>,
    start: &RaidGame,
    ply: usize,
    action: SelfPlayAction,
    finish: RaidAuditFinish,
) -> Result<RaidGameResult, String> {
    replay_raid_audit_sequence(
        runner,
        start,
        &[RaidAuditProbe {
            ply,
            action,
            course: None,
            history_choice: false,
        }],
        finish,
    )
    .map(|(result, _)| result)
}

fn replay_raid_audit_sequence(
    runner: &mut RaidMatch<'_>,
    start: &RaidGame,
    sequence: &[RaidAuditProbe],
    finish: RaidAuditFinish,
) -> Result<(RaidGameResult, Vec<RaidDecisionTrace>), String> {
    let mut turns = BTreeSet::new();
    for &RaidAuditProbe { ply, .. } in sequence {
        if ply == 0 {
            return Err("Audit plies start at one".into());
        }
        if !turns.insert(ply) {
            return Err(format!("An audit sequence repeats ply {ply}"));
        }
    }
    let mut trace = Vec::new();
    runner.force_defence = sequence.to_vec();
    let replay = runner.play_resumed(
        start.clone(),
        RaidResume::default(),
        RaidObservers {
            trace: Some(&mut trace),
            ..finish.observers()
        },
    );
    runner.force_defence.clear();
    let result = replay?;
    for &RaidAuditProbe { ply, action, .. } in sequence {
        if trace.get(ply - 1).is_none_or(|step| {
            step.action != action || step.ply != ply || step.side != SelfPlaySide::Defence
        }) {
            return Err(format!(
                "Audit replay did not apply the replacement at ply {ply}"
            ));
        }
    }
    Ok((result, trace))
}

fn raid_audit_sequence_report(
    runner: &mut RaidMatch<'_>,
    start: &RaidGame,
    sequence: &[RaidAuditProbe],
    include_trace: bool,
    finish: RaidAuditFinish,
) -> Result<Value, String> {
    let (settlement, moves) = replay_raid_audit_sequence(runner, start, sequence, finish)?;
    let mut report = json!({"actions": sequence, "settlement": settlement});
    if include_trace {
        report["moves"] = json!(moves);
    }
    Ok(report)
}

fn append_raid_audit_probes(
    runner: &mut RaidMatch<'_>,
    start: &RaidGame,
    original: &[RaidDecisionTrace],
    probes: &[RaidAuditProbe],
    forks: &mut Vec<Value>,
    finish: RaidAuditFinish,
) -> Result<(), String> {
    for &probe in probes {
        let RaidAuditProbe {
            ply,
            action,
            course,
            history_choice,
        } = probe;
        if forks.iter().any(|entry| {
            entry["ply"] == ply
                && entry["replacement"] == json!(action)
                && entry["course"] == json!(course)
                && entry["history_choice"].as_bool().unwrap_or(false) == history_choice
        }) {
            continue;
        }
        let turn = original
            .iter()
            .find(|step| step.ply == ply && step.side == SelfPlaySide::Defence)
            .ok_or_else(|| format!("No recorded defender decision on requested ply {ply}"))?;
        let (settlement, _) = replay_raid_audit_sequence(runner, start, &[probe], finish)?;
        let mut fork = json!({"ply": ply, "original": turn.action, "replacement": action, "settlement": settlement});
        if history_choice {
            fork["history_choice"] = json!(true);
        }
        if let Some(course) = course {
            fork["course"] = json!(course);
        }
        forks.push(fork);
    }
    Ok(())
}

fn raid_command_digest(trace: &[RaidDecisionTrace]) -> Result<String, String> {
    let actions: Vec<_> = trace.iter().map(|turn| (turn.side, turn.action)).collect();
    let bytes = serde_json::to_vec(&actions).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// A change in the winner between two prefix lengths implies at least one
/// adjacent change. There need not be a unique or monotone transition.
fn raid_switch_interval(
    end: usize,
    mut outcome: impl FnMut(usize) -> Result<Option<bool>, String>,
) -> Result<Option<usize>, String> {
    let (Some(left), Some(right)) = (outcome(0)?, outcome(end)?) else {
        return Ok(None);
    };
    if left == right || end == 0 {
        return Ok(None);
    }
    let (mut lo, mut hi) = (0, end);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        let Some(win) = outcome(mid)? else {
            // No label across a censored branch.
            return Ok(None);
        };
        if win == left {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(Some(hi))
}

/// Play the first k replies with the student and the suffix with the
/// reference. Preserve memory when transferring control. For a witness
/// replay only the common attack prefix, then let its own attacker play.
fn audit_raid_switch<'a>(
    runner: &RaidMatch<'a>,
    start: &RaidGame,
    reference: &'a std::sync::Arc<RaidSiegeModel>,
    prefix: &[SelfPlayAction],
    finish: RaidAuditFinish,
) -> Result<Value, String> {
    let mut runs = BTreeMap::new();
    let mut play = |k: usize| -> Result<Option<bool>, String> {
        let mut moves = Vec::new();
        let settlement = runner.play_resumed(
            start.clone(),
            RaidResume::default(),
            RaidObservers {
                native_handoffs: [Some((2 * k + 2, reference)), None],
                line_attack_prefix: prefix,
                trace: Some(&mut moves),
                ..finish.observers()
            },
        )?;
        let win = settlement.payout.map(|p| p.stars == 0);
        runs.insert(k, (moves, settlement));
        Ok(win)
    };
    let end = runner.limit / 2;
    let boundary = if prefix.is_empty() {
        raid_switch_interval(end, &mut play)?
    } else {
        play(prefix.len() - 1)?;
        play(prefix.len())?;
        Some(prefix.len())
    };
    let mut results = Vec::new();
    for (&count, (moves, settlement)) in &runs {
        results
            .push(json!({"count":count, "result":settlement,"digest":raid_command_digest(moves)?}));
    }
    let mut report = json!({"runs":results});
    let Some(i) = boundary else { return Ok(report) };
    let ply = 2 * i;
    let (a, b) = (&runs[&(i - 1)].0, &runs[&i].0);
    let common = |moves: &[RaidDecisionTrace]| {
        moves
            .iter()
            .take_while(|t| t.ply < ply)
            .map(|t| (t.ply, t.side, t.action))
            .collect::<Vec<_>>()
    };
    let prior = common(a);
    let attack: Vec<_> = prior
        .iter()
        .filter(|t| t.1 == SelfPlaySide::Attack)
        .map(|t| t.2)
        .collect();
    if prior != common(b) || attack.len() != i || (!prefix.is_empty() && prefix != attack) {
        return Err("Switch audit changed its command prefix".into());
    }
    let reply = |moves: &[RaidDecisionTrace]| {
        moves
            .iter()
            .find(|t| t.ply == ply && t.side == SelfPlaySide::Defence)
            .map(|t| t.action)
            .ok_or("Missing switch decision")
    };
    let (teacher, student) = (reply(a)?, reply(b)?);
    if teacher == student {
        // A change of controller memory alone is not action evidence.
        report["memory_only"] = json!(true);
        return Ok(report);
    }
    report["fork"] = json!({"reply":i,"attacks":attack,"teacher":teacher,"student":student,
        "prefix":raid_command_digest(&a[..prior.len()])?});
    Ok(report)
}

fn audit_native_raid<'a>(
    runner: &mut RaidMatch<'a>,
    start: &RaidGame,
    attacker: RaidPilot<'a>,
    reference: &'a std::sync::Arc<RaidSiegeModel>,
    candidate: RaidPilot<'a>,
    request: &RaidTournamentAudit,
    finish: RaidAuditFinish,
) -> Result<Value, String> {
    runner.measure_defence = false;
    let RaidPilot::NativeDefence(Some(original)) = candidate else {
        return Err("The native audit requires a native Siege candidate".into());
    };
    let durations = if request.native_handoff_durations.is_empty() {
        std::slice::from_ref(&request.native_handoff_rounds)
    } else {
        &request.native_handoff_durations
    };
    let leaf_ply = |ply, duration: usize| ply + 2 * duration.saturating_sub(1);
    let baseline_plies = request
        .native_handoff
        .iter()
        .copied()
        .flat_map(|ply| {
            durations
                .iter()
                .map(move |&duration| leaf_ply(ply, duration))
        })
        .collect::<BTreeSet<_>>();
    let mut baseline_leaves = Vec::new();
    let mut trace = Vec::new();
    runner.pilots = [attacker, RaidPilot::NativeDefence(Some(reference))];
    let parent = runner.play_resumed(
        start.clone(),
        RaidResume::default(),
        RaidObservers {
            line_attack_prefix: &request.native_attack_prefix,
            trace: Some(&mut trace),
            ..finish.observers()
        },
    )?;
    let mut changed = Vec::new();
    runner.pilots[1] = candidate;
    let observed = runner.play_resumed(
        start.clone(),
        RaidResume::default(),
        RaidObservers {
            line_attack_prefix: &request.native_attack_prefix,
            trajectory_value: request
                .capture_native_handoff_leaves
                .then_some(&mut baseline_leaves),
            trajectory_value_at: request
                .capture_native_handoff_leaves
                .then_some((&baseline_plies, &original.value)),
            trace: Some(&mut changed),
            ..finish.observers()
        },
    )?;
    let first = trace
        .iter()
        .zip(&changed)
        .find(|(a, b)| a.action != b.action);
    let mut forks = Vec::new();
    if let Some((a, b)) = first
        && (a.side != SelfPlaySide::Defence || b.side != SelfPlaySide::Defence || a.ply != b.ply)
    {
        return Err("The native attacker changed before the two defenders diverged".into());
    }
    if !request.native_handoff_first
        && let Some((a, b)) = first
        && parent
            .payout
            .zip(observed.payout)
            .is_some_and(|(x, y)| (x.stars, x.honor) < (y.stars, y.honor))
    {
        let result = replay_raid_audit_probe(runner, start, a.ply, a.action, finish)?;
        let actor_id = |action| match action {
            SelfPlayAction::Move { actor, .. }
            | SelfPlayAction::Shot { actor, .. }
            | SelfPlayAction::Charge { actor, .. } => start.board.units.get(actor).map(|u| u.id),
            _ => None,
        };
        forks.push(json!({
            "ply": a.ply, "original": b.action, "replacement": a.action,
            "original_unit": actor_id(b.action), "replacement_unit": actor_id(a.action),
            "settlement": result,
        }));
    }
    append_raid_audit_probes(runner, start, &changed, &request.probes, &mut forks, finish)?;
    let first_divergence = first.map(|(a, _)| a.ply);
    if !request.native_attack_prefix.is_empty()
        && (first_divergence != Some(2 * request.native_attack_prefix.len())
            || !changed
                .iter()
                .filter(|turn| turn.side == SelfPlaySide::Attack)
                .take(request.native_attack_prefix.len())
                .map(|turn| turn.action)
                .eq(request.native_attack_prefix.iter().copied()))
    {
        return Err("The replayed attack did not reach the requested first divergence".into());
    }
    let mut pre_star_forks = Vec::new();
    if request.native_pre_star
        && let Some((before, after)) = parent.payout.zip(observed.payout)
        && before.stars < after.stars
        && let Some(extra) = changed.iter().find(|step| step.stars > before.stars)
    {
        let plies = changed
            .iter()
            .rev()
            .filter(|step| {
                step.side == SelfPlaySide::Defence
                    && first_divergence.is_some_and(|first| step.ply > first)
                    && step.ply < extra.ply
            })
            .take(2)
            .map(|step| step.ply)
            .collect::<BTreeSet<_>>();
        if let Some(&last_probe) = plies.last() {
            let mut capture = RaidNativeAudit {
                reference,
                plies,
                proposals: Vec::new(),
            };
            let mut prefix = Vec::new();
            let limit = runner.limit;
            runner.limit = last_probe;
            let traced = runner.play_resumed(
                start.clone(),
                RaidResume::default(),
                RaidObservers {
                    native_audit: Some(&mut capture),
                    trace: Some(&mut prefix),
                    ..finish.observers()
                },
            );
            runner.limit = limit;
            traced?;
            let expected = changed.iter().take_while(|turn| turn.ply <= last_probe);
            if prefix.len() != expected.clone().count()
                || prefix
                    .iter()
                    .zip(expected)
                    .any(|(a, b)| a.action != b.action || a.ply != b.ply)
            {
                return Err("The pre-star audit changed the raid prefix it was observing".into());
            }
            let candidates: Vec<_> = capture
                .proposals
                .into_iter()
                .filter(|probe| {
                    changed
                        .iter()
                        .any(|step| step.ply == probe.ply && step.action != probe.action)
                })
                .collect();
            append_raid_audit_probes(
                runner,
                start,
                &changed,
                &candidates,
                &mut pre_star_forks,
                finish,
            )?;
        }
    }
    let mut report = json!({
        "reference": parent, "candidate": observed, "first_divergence": first_divergence, "forks": forks,
    });
    if request.native_pre_star {
        report["pre_star_forks"] = json!(pre_star_forks);
    }
    // Select the first disagreement regardless of which side won, including censored games.
    let automatic = first_divergence.into_iter().collect::<Vec<_>>();
    let requested = if request.native_handoff_first {
        report["headquarters_destroyed"] = json!({
            "reference": parent.headquarters_destroyed, "candidate": observed.headquarters_destroyed,
        });
        &automatic
    } else {
        &request.native_handoff
    };
    if !requested.is_empty() {
        let checkpoints: BTreeSet<_> = requested.iter().copied().collect();
        if checkpoints.len() != requested.len()
            || checkpoints.len() > 12
            || checkpoints.iter().any(|&ply| {
                !changed
                    .iter()
                    .any(|turn| turn.side == SelfPlaySide::Defence && turn.ply == ply)
            })
        {
            return Err("Native handoffs need up to twelve distinct recorded defence plies".into());
        }
        let run_window = |ply, duration| -> Result<Value, String> {
            let mut observed_trace = Vec::new();
            let mut inputs = Vec::new();
            let mut leaves = Vec::new();
            let leaf = leaf_ply(ply, duration);
            let leaf_plies = BTreeSet::from([leaf]);
            let restore = (duration > 0).then(|| (ply + 2 * duration, original));
            let settlement = runner.play_resumed(
                start.clone(),
                RaidResume::default(),
                RaidObservers {
                    native_handoffs: [Some((ply, reference)), restore],
                    line_attack_prefix: &request.native_attack_prefix,
                    native_handoff_inputs: request
                        .capture_native_handoff_inputs
                        .then_some(&mut inputs),
                    trajectory_value: request.capture_native_handoff_leaves.then_some(&mut leaves),
                    trajectory_value_at: request
                        .capture_native_handoff_leaves
                        .then_some((&leaf_plies, &original.value)),
                    trace: Some(&mut observed_trace),
                    ..finish.observers()
                },
            )?;
            let before = |turn: &&RaidDecisionTrace| turn.ply < ply;
            if !changed
                .iter()
                .take_while(before)
                .map(|turn| (turn.ply, turn.action))
                .eq(observed_trace
                    .iter()
                    .take_while(before)
                    .map(|turn| (turn.ply, turn.action)))
            {
                return Err("The native handoff changed the preceding raid actions".into());
            }
            let reply = observed_trace
                .iter()
                .find(|turn| turn.ply == ply && turn.side == SelfPlaySide::Defence)
                .ok_or("The native handoff did not produce its planned defensive reply")?;
            let mut result = json!({"ply": ply, "reply": reply.action, "settlement": settlement});
            if request.native_handoff_first {
                if !first.is_some_and(|(turn, _)| turn.action == reply.action) {
                    return Err(
                        "First native handoff did not reproduce the reference action".into(),
                    );
                }
                result["headquarters_destroyed"] = json!(settlement.headquarters_destroyed);
            }
            if request.capture_native_handoff_inputs {
                if inputs.is_empty() {
                    return Err("The native handoff did not capture its decision features".into());
                }
                result["inputs"] = json!(inputs);
            }
            if request.native_handoff_fingerprints {
                result["commands"] = json!(raid_command_digest(&observed_trace)?);
            }
            if request.capture_native_handoff_leaves {
                result["paired_leaf"] = json!({
                    "reference": baseline_leaves.iter().find(|frame| frame.ply == leaf),
                    "candidate": leaves.first(),
                });
            }
            Ok(result)
        };
        let run_duration = |duration| {
            checkpoints
                .iter()
                .map(|&ply| run_window(ply, duration))
                .collect::<Result<Vec<_>, _>>()
        };
        if request.native_handoff_durations.is_empty() {
            report["native_handoff"] = json!(run_duration(request.native_handoff_rounds)?);
        } else {
            let mut series = BTreeMap::new();
            for &duration in &request.native_handoff_durations {
                series.insert(duration, run_duration(duration)?);
            }
            report["native_handoff_series"] = json!(series);
        }
    }
    if request.trace {
        report["moves"] = json!({"reference": trace, "candidate": changed});
    }
    if !request.sequence.is_empty() {
        report["sequence"] =
            raid_audit_sequence_report(runner, start, &request.sequence, request.trace, finish)?;
    }
    Ok(report)
}

fn audit_raid_tournament<'a>(
    runner: &mut RaidMatch<'a>,
    start: &RaidGame,
    attacker: RaidPilot<'a>,
    reference: RaidPilot<'a>,
    candidate: RaidPilot<'a>,
    request: &RaidTournamentAudit,
    finish: RaidAuditFinish,
) -> Result<Value, String> {
    if let Some(prefix) = &request.switch_boundary {
        let (RaidPilot::NativeDefence(Some(model)), RaidPilot::NativeDefence(Some(_))) =
            (reference, candidate)
        else {
            return Err("Switch audit requires two native controllers".into());
        };
        if request.reference == request.candidate
            || start.plies != 0
            || prefix.len() > runner.limit / 2
            || finish.settle_at_stop
            || !request.native_attack_prefix.is_empty()
            || !request.token_replies.is_empty()
            || request.trace
            || request.native_pre_star
            || request.native_handoff_first
            || !request.native_handoff.is_empty()
            || request.native_handoff_rounds != 0
            || !request.native_handoff_durations.is_empty()
            || request.native_handoff_fingerprints
            || request.capture_native_handoff_inputs
            || request.capture_native_handoff_leaves
            || !request.probes.is_empty()
            || !request.attack_probes.is_empty()
            || !request.sequence.is_empty()
        {
            return Err(
                "Switch audit requires an unmodified native raid without other probes".into(),
            );
        }
        runner.measure_defence = false;
        runner.pilots = [attacker, candidate];
        return audit_raid_switch(runner, start, model, prefix, finish);
    }
    if !request.native_attack_prefix.is_empty()
        && (!request.native_handoff_first
            || request.native_attack_prefix.len() > runner.limit / 2
            || request.native_pre_star
            || !request.probes.is_empty()
            || !request.attack_probes.is_empty()
            || !request.sequence.is_empty())
    {
        return Err(
            "An attack prefix requires a first-divergence audit without extra probes".into(),
        );
    }
    if let Some(&last) = request.token_replies.iter().max() {
        let replies = &request.token_replies;
        if request.reference != request.candidate
            || !matches!(candidate, RaidPilot::NativeDefence(Some(_)))
            || last > 24
            || replies.contains(&0)
            || last * 2 > runner.limit
            || replies.iter().collect::<BTreeSet<_>>().len() != replies.len()
            || request.native_handoff_first
            || !request.native_handoff.is_empty()
            || request.native_pre_star
            || !request.native_handoff_durations.is_empty()
            || request.native_handoff_rounds != 0
            || request.capture_native_handoff_inputs
            || request.capture_native_handoff_leaves
            || request.native_handoff_fingerprints
            || !request.probes.is_empty()
            || !request.sequence.is_empty()
            || !request.attack_probes.is_empty()
        {
            return Err("Token export requires one native controller and distinct replies in 1..=24 within the turn limit".into());
        }
        let mut frames = Vec::with_capacity(replies.len());
        let mut moves = Vec::new();
        runner.pilots = [attacker, candidate];
        runner.measure_defence = false;
        runner.limit = 2 * last;
        runner.play_resumed(
            start.clone(),
            RaidResume::default(),
            RaidObservers {
                token_frames: Some((replies, &mut frames)),
                trace: request.trace.then_some(&mut moves),
                ..finish.observers()
            },
        )?;
        let mut result = json!({"frames": frames});
        if request.trace {
            result["moves"] = json!(moves);
        }
        return Ok(result);
    }
    let durations = &request.native_handoff_durations;
    if request.native_handoff_first
        && (!request.native_handoff.is_empty() || request.capture_native_handoff_leaves)
    {
        return Err(
            "A first-divergence handoff cannot use explicit checkpoints or paired leaves".into(),
        );
    }
    if request.native_handoff_rounds > 8
        || (request.native_handoff_rounds > 0 || !durations.is_empty())
            && request.native_handoff.is_empty()
            && !request.native_handoff_first
        || request.native_handoff_rounds > 0 && !durations.is_empty()
        || durations.iter().any(|duration| !(1..=8).contains(duration))
        || durations.iter().copied().collect::<BTreeSet<_>>().len() != durations.len()
    {
        return Err("A finite native handoff needs checkpoints and at most eight replies".into());
    }
    if let RaidPilot::NativeDefence(Some(reference_model)) = reference
        && matches!(candidate, RaidPilot::NativeDefence(Some(_)))
    {
        return audit_native_raid(
            runner,
            start,
            attacker,
            reference_model,
            candidate,
            request,
            finish,
        );
    }
    if request.native_pre_star || request.native_handoff_first || !request.native_handoff.is_empty()
    {
        return Err("Pre-star replays and handoffs require two native Siege defenders".into());
    }
    // The native garrison consumes its action directly. These interventions
    // require controllers that expose the chosen legal action to the replay.
    if [reference, candidate]
        .into_iter()
        .any(|pilot| matches!(pilot, RaidPilot::Garrison | RaidPilot::NativeDefence(_)))
    {
        return Err("A one-move audit needs two search defenders".into());
    }
    runner.measure_defence = false;
    runner.pilots = [attacker, reference];
    let mut trace = Vec::new();
    let parent = runner.play_resumed(
        start.clone(),
        RaidResume::default(),
        RaidObservers {
            trace: Some(&mut trace),
            ..finish.observers()
        },
    )?;

    let mut capture = RaidRegressionCapture {
        parent: &trace,
        parent_stars: parent.payout.map_or(u32::MAX, |payout| payout.stars),
        first: None,
        recent: VecDeque::new(),
        before_extra_star: None,
    };
    runner.pilots[1] = candidate;
    let include_trace = request.trace;
    let probes = &request.probes;
    let sequence = &request.sequence;
    let mut candidate_trace = Vec::new();
    let observed = runner.play_resumed(
        start.clone(),
        RaidResume::default(),
        RaidObservers {
            trace: (include_trace || !probes.is_empty()).then_some(&mut candidate_trace),
            regression: Some(&mut capture),
            ..finish.observers()
        },
    )?;
    let first = capture.first.as_ref().map(|turn| turn.game.plies);
    let mut forks = Vec::new();
    if parent
        .payout
        .zip(observed.payout)
        .is_some_and(|(a, b)| a.honor < b.honor)
    {
        // Check the first changed move and up to two moves just before the
        // attacker gained the extra star. Replay the original trajectory and
        // substitute exactly one legal decision instead of patching the board.
        for turn in capture
            .first
            .into_iter()
            .chain(capture.before_extra_star.into_iter().flatten())
        {
            let ply = turn.game.plies;
            if turn.game.side != SelfPlaySide::Defence
                || forks.iter().any(|entry: &Value| entry["ply"] == ply + 1)
            {
                continue;
            }
            let alternative = if Some(ply) == first {
                trace[ply].action
            } else {
                let mut position = turn.game.clone();
                if let Some(count) = position
                    .history
                    .get_mut(&self_play_position(&position.board, position.side))
                {
                    *count = count.saturating_sub(1);
                }
                let mut reply = Vec::new();
                let limit = runner.limit;
                runner.limit = ply + 1;
                runner.pilots[1] = reference;
                let step = runner.play_resumed(
                    position,
                    RaidResume::default(),
                    RaidObservers {
                        trace: Some(&mut reply),
                        ..finish.observers()
                    },
                );
                runner.limit = limit;
                runner.pilots[1] = candidate;
                step?;
                let Some(step) = reply.first() else {
                    continue;
                };
                step.action
            };
            if alternative == turn.action {
                continue;
            }
            let result = replay_raid_audit_probe(runner, start, ply + 1, alternative, finish)?;
            forks.push(json!({
                "ply": ply + 1,
                "position": turn.game.board,
                "original": turn.action,
                "replacement": alternative,
                "settlement": result,
            }));
        }
    }
    append_raid_audit_probes(runner, start, &candidate_trace, probes, &mut forks, finish)?;
    let mut report = json!({
        "reference": parent,
        "candidate": observed,
        "first_divergence": first.map(|ply| ply + 1),
        "forks": forks,
    });
    if include_trace {
        report["moves"] = json!({"reference": trace, "candidate": candidate_trace});
    }
    if !sequence.is_empty() {
        report["sequence"] =
            raid_audit_sequence_report(runner, start, sequence, include_trace, finish)?;
    }
    Ok(report)
}

pub fn evaluate_raid_controller(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    mode: LabRaidControllerMode<'_>,
    budget: usize,
    limit: usize,
) -> Result<(), String> {
    if budget == 0 || limit < 2 {
        return Err("Raid controller needs a positive search budget and at least two plies".into());
    }
    if let LabRaidControllerMode::PatternTeacher { opponent, depth } = mode
        && (depth <= budget
            || models.0.pvp_head.is_none()
            || models.0.pvp_objective_head.is_some()
            || opponent.format != ARCHIVED_ATTACK_POLICY)
    {
        return Err(
            "Pattern teacher needs a deeper budget, a base PvP Value, and an archived attacker"
                .into(),
        );
    }
    if let LabRaidControllerMode::PatternMatch { opponent, .. }
    | LabRaidControllerMode::PlanSearch { opponent, .. }
    | LabRaidControllerMode::PlanDistillation { opponent, .. } = mode
        && opponent.format != ARCHIVED_ATTACK_POLICY
    {
        return Err("Pattern match needs an archived attacker".into());
    }
    if let LabRaidControllerMode::TrajectoryValue { opponent, .. } = mode
        && (opponent.format != ARCHIVED_ATTACK_POLICY
            || models.0.pvp_head.is_none()
            || models.0.pvp_objective_head.is_some())
    {
        return Err("Trajectory value needs an archived attacker and a base PvP Value".into());
    }
    if matches!(mode, LabRaidControllerMode::PlanDistillation { student, .. }
        if !student.is_plan_policy())
    {
        return Err("Distillation needs a plan policy checkpoint".into());
    }
    if matches!(mode, LabRaidControllerMode::OnPolicyTeacher { opponent, .. } | LabRaidControllerMode::NativeHqTeacher { opponent, .. }
        if opponent.format != ARCHIVED_ATTACK_POLICY)
    {
        return Err("The outcome teacher needs a policy trained on archived attacks".into());
    }
    if matches!(mode, LabRaidControllerMode::NativeHqTeacher { defender, .. }
        if defender.plans.format != "warzone-raid-plan-policy-v1" || defender.hq_override.is_some())
    {
        return Err("The native HQ teacher needs the original Siege checkpoint".into());
    }
    if matches!(mode, LabRaidControllerMode::Compare(model) | LabRaidControllerMode::AttackAudit(model)
        if model.raid_plan_head.is_none())
    {
        return Err("Evaluation needs a trained raid plan head".into());
    }
    if matches!(mode, LabRaidControllerMode::AttackAudit(candidate) if candidate.pvp_objective_head.is_none())
    {
        return Err("Attack audit needs an objective Value head to isolate".into());
    }
    if let LabRaidControllerMode::League {
        candidate: Some(candidate),
        ..
    } = mode
        && candidate
            .raid_plan_head
            .as_ref()
            .is_none_or(|head| !head.commitment)
    {
        return Err("The league expects a plan head trained with commitments".into());
    }
    let entrants = if let LabRaidControllerMode::DefenceTournament {
        entrants, opponent, ..
    } = mode
    {
        if entrants.is_empty() {
            return Err("A defence tournament needs at least one entrant".into());
        }
        let mut pilots = BTreeMap::new();
        for &(name, defender) in entrants {
            let pilot = match defender {
                LabRaidDefender::Rules => RaidPilot::Garrison,
                LabRaidDefender::NativeRules => RaidPilot::NativeDefence(None),
                LabRaidDefender::NativeSiege(model) => RaidPilot::NativeDefence(Some(model)),
                LabRaidDefender::Search => RaidPilot::Search,
                LabRaidDefender::Budgeted(simulations, policy) => {
                    if simulations > 96 || policy.is_some_and(|model| !model.is_plan_policy()) {
                        return Err(
                            "Expected up to 96 simulations and a plan policy checkpoint".into()
                        );
                    }
                    RaidPilot::Budgeted(simulations, policy)
                }
                LabRaidDefender::Plan(plan) => RaidPilot::for_plan(plan, models.0)?,
                LabRaidDefender::OutcomeRanker(model, strategy) => {
                    if model.is_plan_policy() {
                        return Err("A plan policy needs the budgeted defender".into());
                    }
                    if model.features() == RaidOutcomeFeatures::ContactTrace
                        && !strategy.contact_only()
                    {
                        return Err("The contact trace model requires a contact strategy".into());
                    }
                    if model.comparative()
                        && !strategy.contact_only()
                        && !matches!(
                            strategy,
                            LabRaidOutcomeStrategy::Rerank | LabRaidOutcomeStrategy::VerifyProposal
                        )
                    {
                        return Err("A comparison model needs an existing action to rerank".into());
                    }
                    if strategy.contact_only() && !model.comparative() {
                        return Err("The contact policy needs an outcome comparison model".into());
                    }
                    RaidPilot::OutcomeRanker(model, strategy)
                }
                LabRaidDefender::Weights(value, policy) => RaidPilot::Reference(value, policy),
                LabRaidDefender::EndgameTeacher => RaidPilot::EndgameTeacher(opponent),
                LabRaidDefender::ContactTeacher => {
                    RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::Fast)
                }
                LabRaidDefender::MatchedTeacher => {
                    RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::Matched)
                }
                LabRaidDefender::MatchedTactics => {
                    RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::MatchedTactics)
                }
                LabRaidDefender::MatchedPool(value, policy) => RaidPilot::ContactTeacher(
                    opponent,
                    RaidTeacherDepth::MatchedPool(value, policy),
                ),
                LabRaidDefender::AnchoredTactics(value, policy) => RaidPilot::ContactTeacher(
                    opponent,
                    RaidTeacherDepth::AnchoredTactics(value, policy),
                ),
                LabRaidDefender::CounterplayTeacher(value, policy) => RaidPilot::ContactTeacher(
                    opponent,
                    RaidTeacherDepth::Counterplay(value, policy),
                ),
                LabRaidDefender::WideTeacher(value, policy, tactical_reply) => {
                    RaidPilot::ContactTeacher(
                        opponent,
                        RaidTeacherDepth::Wide(RaidWideTeacher {
                            attacker: (value, policy),
                            verification: if tactical_reply {
                                RaidAttackVerification::Tactical
                            } else {
                                RaidAttackVerification::Fixed
                            },
                            verify_first_contact: false,
                            one_change: false,
                            review_new_phases: false,
                            precontact_plans: false,
                            opening_archive_veto: None,
                            guard_followups: false,
                        }),
                    )
                }
                LabRaidDefender::WideVetoTeacher {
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
                } => {
                    if opening_archive_veto.is_some_and(|model| {
                        !precontact_plans || model.format != ARCHIVED_ATTACK_POLICY
                    }) {
                        return Err(
                            "An opening veto needs precontact plans and an archived attacker"
                                .into(),
                        );
                    }
                    RaidPilot::ContactTeacher(
                        opponent,
                        RaidTeacherDepth::Wide(RaidWideTeacher {
                            attacker: (value, policy),
                            verification: raid_challenge_verification(objectives, focus)?,
                            verify_first_contact,
                            one_change,
                            review_new_phases,
                            precontact_plans,
                            opening_archive_veto,
                            guard_followups,
                        }),
                    )
                }
                LabRaidDefender::ThreatTeacher(value, policy, follow_up) => {
                    RaidPilot::ContactTeacher(
                        opponent,
                        RaidTeacherDepth::Threat(value, policy, follow_up),
                    )
                }
                LabRaidDefender::SelectiveThreatTeacher(
                    value,
                    policy,
                    objectives,
                    focus,
                    verify_first,
                ) => RaidPilot::ContactTeacher(
                    opponent,
                    RaidTeacherDepth::SelectiveThreat(
                        value,
                        policy,
                        raid_challenge_verification(objectives, focus)?,
                        verify_first,
                    ),
                ),
                LabRaidDefender::StudentPositionsTeacher(value, policy, simulations, student) => {
                    if student
                        .is_some_and(|ranker| !ranker.comparative() || ranker.is_plan_policy())
                    {
                        return Err(
                            "Student-position probes need an outcome comparison model".into()
                        );
                    }
                    RaidPilot::ContactTeacher(
                        opponent,
                        RaidTeacherDepth::StudentPositions(value, policy, simulations, student),
                    )
                }
            };
            if name.trim().is_empty() || pilots.insert(name, pilot).is_some() {
                return Err(format!("Invalid or duplicate defender name {name:?}"));
            }
        }
        pilots
    } else {
        BTreeMap::new()
    };
    let mut config = raid_experiment_config(scene)?;
    let mut branch_path = RaidBranchPath::default();
    let io = |error: std::io::Error| error.to_string();
    for line in source.lines() {
        let line = line.map_err(io)?;
        let LabRaidStart {
            raid,
            mission,
            position,
        } = serde_json::from_str(&line).map_err(|error| error.to_string())?;
        if mission.mission != position.mission
            || position.phase != "battle"
            || position.energy != 0
            || position.pvp.is_none()
            || position.result.is_some()
            || !position.queue.is_empty()
            || position.own().is_empty()
        {
            return Err(format!(
                "Raid {raid} needs a complete post-Start PvP deployment"
            ));
        }
        install_raid_mission(&mut config, &position.mission, mission);
        let mut game = RaidGame {
            board: position,
            side: SelfPlaySide::Attack,
            plies: 0,
            history: BTreeMap::new(),
            memory: RaidPlanMemory::default(),
        };
        let mut runner = RaidMatch {
            attack_export: Default::default(),
            config: &config,
            value: models.0,
            policy: models.1,
            budget,
            limit,
            pilots: [RaidPilot::Routes, RaidPilot::Search],
            measure_defence: matches!(
                mode,
                LabRaidControllerMode::DefenceTournament { .. }
                    | LabRaidControllerMode::PlanSearch {
                        search_mode: RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::Deep),
                        ..
                    }
            ),
            force_defence: Vec::new(),
            opening_probe: matches!(
                mode,
                LabRaidControllerMode::DefenceTournament {
                    opening_probe: true,
                    ..
                }
            ),
        };
        let row = if matches!(mode, LabRaidControllerMode::OpeningFeatures) {
            json!({"raid": raid, "features": raid_opening_features(&config, &game.board)})
        } else if let LabRaidControllerMode::PatternTeacher { opponent, depth } = mode {
            let pattern: RaidPattern =
                serde_json::from_str(&line).map_err(|error| error.to_string())?;
            if pattern.radius < 0 {
                return Err("Raid pattern deployment radius must be 0–8".into());
            }
            let deployment = pattern.deploy(&config, &mut game.board)?;
            runner.pilots[0] = if pattern.archived_opponent {
                RaidPilot::ArchivedAttack(opponent)
            } else {
                RaidPilot::Routes
            };
            let mut teacher = RaidTeacher {
                depth,
                next_ply: 1 + 2 * (pattern.seed % 7) as usize,
                positions: Vec::new(),
            };
            let outcome =
                runner.play_with_teacher(game, None, Some(&mut teacher), None, None, None)?;
            json!({
                "raid": raid, "base": pattern.base, "seed": pattern.seed,
                "opponent": runner.pilots[0].label(), "deployment": deployment,
                "game": outcome, "positions": teacher.positions,
            })
        } else if let LabRaidControllerMode::TrajectoryValue { opponent, matched } = mode {
            #[derive(Default, Deserialize)]
            struct TrajectoryAnchors {
                #[serde(default)]
                contact_anchors: BTreeMap<String, RaidMatchedFork>,
                #[serde(default)]
                expected_payouts: BTreeMap<String, RaidPayout>,
            }
            let anchors: TrajectoryAnchors =
                serde_json::from_str(&line).map_err(|error| error.to_string())?;
            if !anchors.contact_anchors.is_empty()
                && (!matched
                    || anchors
                        .contact_anchors
                        .keys()
                        .any(|key| !anchors.expected_payouts.contains_key(key)))
            {
                return Err(
                    "Cached trajectories need a matched teacher and expected payouts".into(),
                );
            }
            let defender = if matched {
                RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::Matched)
            } else {
                RaidPilot::SiegePlanSearch { shortlist: false }
            };
            let mut games = BTreeMap::new();
            for attack in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                runner.pilots = [attack, defender];
                let mut positions = Vec::new();
                let contact_anchor = anchors.contact_anchors.get(attack.label());
                let outcome = runner.play_resumed(
                    game.clone(),
                    RaidResume::default(),
                    RaidObservers {
                        trajectory_value: Some(&mut positions),
                        contact_anchor,
                        ..Default::default()
                    },
                )?;
                if let Some(expected) = anchors.expected_payouts.get(attack.label())
                    && (outcome.payout.map(|payout| (payout.stars, payout.honor))
                        != Some((expected.stars, expected.honor))
                        || contact_anchor.is_some()
                            && !outcome
                                .continuation_search
                                .as_ref()
                                .is_some_and(|search| search.cached_anchor))
                {
                    return Err(format!(
                        "Matched trajectory changed its cached result in raid {raid}"
                    ));
                }
                if outcome.payout.is_none() {
                    positions.clear();
                }
                games.insert(
                    attack.label(),
                    json!({"outcome": outcome, "positions": positions}),
                );
            }
            json!({"raid": raid, "matched": matched, "games": games})
        } else if let LabRaidControllerMode::NativeHqTeacher {
            opponent,
            defender,
            independent,
            verifier,
            verify_pursue_stars,
            verify_search_settlement,
            archive_search_settlement,
            shortlist,
            all_candidates,
            contact_depth,
            independent_budget,
            independent_prefix,
            verifier_prefix,
            recorded_prefix,
            archived_plans,
            archived_coverage,
            recorded_followup,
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
        } = mode
        {
            #[derive(Deserialize)]
            struct Layout {
                base: usize,
                #[serde(default)]
                confirm_offers: Vec<SelfPlayAction>,
                #[serde(default)]
                probe_after_ply: usize,
                #[serde(default)]
                recorded_steps: Vec<RaidNativeRecordedStep>,
                #[serde(default)]
                shared_defence_search: bool,
                #[serde(default)]
                shared_attack_search: bool,
                trajectory_attacker: Option<usize>,
            }
            let Layout {
                base,
                confirm_offers,
                probe_after_ply,
                recorded_steps,
                shared_defence_search,
                shared_attack_search,
                trajectory_attacker,
            } = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            if !confirm_offers.is_empty() && course_replies.is_none() && !decision_labels {
                return Err(
                    "Explicit confirmation needs a course duration or decision labels".into(),
                );
            }
            if probe_after_ply > 0 && !tactical {
                return Err("Skipping the initial probe needs the tactical mode".into());
            }
            if recorded_prefix && (!tactical || independent_prefix || recorded_steps.is_empty()) {
                return Err(
                    "A recorded prefix requires archived combat commands and the tactical mode"
                        .into(),
                );
            }
            if !recorded_prefix && !recorded_steps.is_empty() {
                return Err("Recorded combat commands require --recorded-prefix".into());
            }
            let reuse = (shared_defence_search || shared_attack_search)
                .then(|| RaidSearchReuseScope::begin(shared_defence_search, shared_attack_search));
            let archived = if archive_search_settlement {
                RaidPilot::ArchivedAttackSettlement(opponent)
            } else {
                RaidPilot::ArchivedAttack(opponent)
            };
            let attackers = [
                ("routes", RaidPilot::Routes),
                ("archived_attack", archived),
                (
                    "independent",
                    RaidPilot::Reference(independent.0, independent.1),
                ),
            ];
            if native_distillation {
                let &(name, attack) = attackers
                    .get(trajectory_attacker.unwrap_or(raid % attackers.len()))
                    .ok_or("Unknown board trajectory attacker")?;
                runner.pilots = [attack, RaidPilot::NativeDefence(Some(defender))];
                runner.budget = independent_budget;
                let initial_defenders = if board_trajectory {
                    raid_board_defender_count(&game.board)
                } else {
                    0
                };
                let honor_terms = game
                    .board
                    .pvp_honor_terms(&config)
                    .ok_or("Missing raid honor terms")?;
                let mut samples = Vec::new();
                let played = runner.play_resumed(
                    game,
                    RaidResume::default(),
                    RaidObservers {
                        distillation: Some(&mut samples),
                        ..Default::default()
                    },
                )?;
                let mut row = json!({"raid": raid, "base": base, "attacker": name, "played": played, "samples": samples});
                if board_trajectory {
                    row["targets"] = json!(played.payout.map(|payout| raid_board_targets(
                        payout,
                        played.headquarters_destroyed,
                        honor_terms,
                        initial_defenders,
                        played.surviving_defenders,
                    )));
                }
                writeln!(output, "{}", row).map_err(io)?;
                continue;
            }
            let extra = verifier.map(|(value, policy, budget)| {
                let pilot = if verify_pursue_stars || verify_search_settlement {
                    RaidPilot::PursueStars(value, policy, budget, verify_search_settlement)
                } else {
                    RaidPilot::StressAttack(value, policy, budget)
                };
                ("verifier", pilot)
            });
            let (prefix, prefix_attacker) = if verifier_prefix {
                (
                    attackers.len(),
                    extra.ok_or("A verification prefix needs a verifier")?.1,
                )
            } else {
                let index = if independent_prefix { 2 } else { raid % 2 };
                (index, attackers[index].1)
            };
            runner.pilots = [prefix_attacker, RaidPilot::NativeDefence(Some(defender))];
            if independent_prefix {
                runner.budget = independent_budget;
            }
            let mut fork = None;
            let mut trace = Vec::new();
            let mut recorded = None;
            let scope = if compact_rollouts {
                RaidOverrideScope::CompactRollouts
            } else if archived_coverage {
                RaidOverrideScope::ArchivedCoverage
            } else if archived_plans {
                RaidOverrideScope::ArchivedPlans
            } else if precontact_route_context {
                runner.limit = runner.limit.min(12);
                RaidOverrideScope::PrecontactRouteContext
            } else if precontact_plans {
                RaidOverrideScope::PrecontactPlans
            } else if early_pressure {
                RaidOverrideScope::EarlyPressure
            } else if first_percentage_pressure {
                RaidOverrideScope::PercentagePressure
            } else if first_percentage_star {
                RaidOverrideScope::FirstPercentageStar
            } else if approach_probe {
                RaidOverrideScope::ApproachProbe
            } else if tactical {
                RaidOverrideScope::Tactical
            } else if shortlist {
                RaidOverrideScope::Shortlist
            } else {
                RaidOverrideScope::Perimeter
            };
            let probe = RaidNativeProbeOptions {
                scope,
                after_ply: probe_after_ply,
                all_candidates,
                contact_depth,
                headquarters_proof,
                courses_only: course_replies.is_some(),
                comparison: None,
            };
            let played = if recorded_prefix {
                let (finished, sampled) =
                    raid_recorded_native_prefix(&config, game, defender, &recorded_steps, probe)
                        .map_err(|e| format!("Raid {raid}: {e}"))?;
                fork = sampled;
                recorded = Some(json!({
                    "matched": recorded_steps.len(),
                    "plies": finished.plies,
                    "payout": raid_official_payout(&config, &finished.board),
                }));
                None
            } else {
                Some(runner.play_resumed(
                    game,
                    RaidResume::default(),
                    RaidObservers {
                        hq_fork: Some((probe, &mut fork)),
                        stop_at_hq_fork: offers_only,
                        trace: (!decision_labels && !offers_only).then_some(&mut trace),
                        ..Default::default()
                    },
                )?)
            };
            if precontact_route_context || offers_only {
                let row = if let Some(RaidNativeHqFork {
                    ply,
                    anchor,
                    alternatives,
                    ..
                }) = fork
                {
                    let offers = alternatives.into_iter().map(|(offer, _, _)| {
                        json!({"anchor": anchor, "proposal": offer.proposal, "inputs": offer.inputs})
                    }).collect::<Vec<_>>();
                    json!({"raid": raid, "base": base, "ply": ply, "offers": offers})
                } else {
                    json!({"raid": raid, "base": base, "offers": []})
                };
                writeln!(output, "{}", row).map_err(io)?;
                continue;
            }
            let mut skipped_regressions = 0;
            let mut result = if let Some(RaidNativeHqFork {
                ply,
                anchor,
                original,
                mut alternatives,
            }) = fork
            {
                if !confirm_offers.is_empty() {
                    if confirm_offers.iter().any(|action| {
                        !alternatives
                            .iter()
                            .any(|(offer, _, _)| offer.proposal == *action)
                    }) {
                        return Err("Course confirmation changed the offered actions".into());
                    }
                    alternatives.retain(|(offer, _, _)| confirm_offers.contains(&offer.proposal));
                }
                let mut outcomes = vec![Vec::new(); alternatives.len()];
                let mut evidence = vec![RaidTeacherEvidence::default(); alternatives.len()];
                let label_branch = |branch: &RaidGameResult| {
                    let mut label = json!(branch);
                    label["headquarters_destroyed"] = json!(branch.headquarters_destroyed);
                    label
                };
                let mut verification = attackers
                    .into_iter()
                    .chain(extra)
                    .enumerate()
                    .collect::<Vec<_>>();
                if decision_labels && verifier_prefix {
                    // This opponent already supplied the reference result.
                    // A losing reply against it cannot become a positive label.
                    verification.rotate_right(1);
                }
                for (i, (name, attack)) in verification {
                    runner.pilots[0] = attack;
                    runner.budget = if name == "independent" {
                        independent_budget
                    } else {
                        budget
                    };
                    let resume =
                        |game: &RaidGame,
                         memory: &SiegeMemory,
                         trace: Option<&mut Vec<RaidDecisionTrace>>| {
                            runner.play_resumed(
                                game.clone(),
                                RaidResume {
                                    native_memory: Some(memory.clone()),
                                    ..Default::default()
                                },
                                RaidObservers {
                                    trace,
                                    ..Default::default()
                                },
                            )
                        };
                    let mut resumed = Vec::new();
                    let same_prefix = !recorded_prefix && prefix == i;
                    let repeated;
                    let reference = if same_prefix && decision_labels {
                        played.as_ref().ok_or("Missing simulated prefix")?
                    } else {
                        repeated = resume(
                            &original.0,
                            &original.1,
                            same_prefix.then_some(&mut resumed),
                        )?;
                        &repeated
                    };
                    if same_prefix && !decision_labels {
                        let move_at = |turn: &RaidDecisionTrace| {
                            (
                                turn.ply,
                                turn.side,
                                turn.action,
                                turn.headquarters_hp,
                                turn.stars,
                            )
                        };
                        let result = |branch: &RaidGameResult| {
                            (
                                branch.termination,
                                branch.plies,
                                branch.payout.map(|p| (p.stars, p.honor)),
                            )
                        };
                        if !trace
                            .iter()
                            .filter(|turn| turn.ply > ply)
                            .map(move_at)
                            .eq(resumed.iter().map(move_at))
                            || result(reference)
                                != result(played.as_ref().ok_or("Missing simulated prefix")?)
                        {
                            return Err(format!(
                                "Native raid {raid} diverged after restoring memory on ply {ply}"
                            ));
                        }
                    }
                    for (((probe, game, memory), results), evidence) in
                        alternatives.iter().zip(&mut outcomes).zip(&mut evidence)
                    {
                        let confirmed = contact_depth.is_none()
                            || i != 2
                            || !confirm_offers.is_empty()
                            || probe.headquarters_save
                            || evidence.warrants_confirmation(!probe.nominations.is_empty());
                        let proposal = if decision_labels && evidence.regression {
                            skipped_regressions += 1;
                            None
                        } else if confirmed {
                            let mut memory = memory.clone();
                            memory.course_replies = course_replies.unwrap_or_default();
                            let proposal = resume(game, &memory, None)?;
                            if !verifier_prefix || name != "verifier" || verify_prefix_improvements
                            {
                                evidence.observe(reference.payout, proposal.payout);
                            } else if decision_labels {
                                let mut observed = RaidTeacherEvidence::default();
                                observed.observe(reference.payout, proposal.payout);
                                evidence.regression |= observed.regression;
                            }
                            Some(proposal)
                        } else {
                            None
                        };
                        results.push(json!({
                            "attacker": name,
                            "anchor": label_branch(reference),
                            "proposal": proposal.as_ref().map(&label_branch),
                        }));
                    }
                }
                if recorded_followup > 0 || verify_volley_pairs || verify_route_pairs {
                    runner.pilots[0] = attackers[2].1;
                    runner.budget = independent_budget;
                }
                let followup = if recorded_followup > 0 {
                    if ply % 2 != 0 || ply / 2 > recorded_steps.len() {
                        return Err(
                            "The native checkpoint must follow a complete recorded command".into(),
                        );
                    }
                    let start = ply / 2;
                    &recorded_steps[start
                        ..recorded_steps
                            .len()
                            .min(start.saturating_add(recorded_followup))]
                } else {
                    &[]
                };
                let mut volley_anchors = BTreeMap::new();
                let mut pressure_anchors = BTreeMap::new();
                let mut offers = alternatives.into_iter().zip(outcomes).zip(evidence).map(|(((probe, game, memory), outcomes), evidence)| -> Result<Value, String> {
                    let mut row = json!({"inputs": probe.inputs, "anchor": anchor, "proposal": probe.proposal, "outcomes": outcomes});
                    if contact_depth.is_some() {
                        row["nominations"] = json!(probe.nominations);
                    }
                    if headquarters_proof {
                        row["headquarters_save"] = json!(probe.headquarters_save);
                    }
                    let proposal = (game, memory);
                    if recorded_followup > 0 {
                        let (commands, branches) = raid_recorded_followup_pair(
                            &config, defender, &original, &proposal, followup,
                        )?;
                        row["human_followup"] = json!({ "commands": commands });
                        if commands > 0 {
                            let [(baseline, baseline_memory), (replacement, replacement_memory)] = branches;
                            let rollout = |game, memory| runner.play_resumed(game, RaidResume {
                                native_memory: Some(memory), ..Default::default()
                            }, RaidObservers::default());
                            row["human_followup"]["anchor"] = label_branch(&rollout(baseline, baseline_memory)?);
                            row["human_followup"]["proposal"] = label_branch(&rollout(replacement, replacement_memory)?);
                        }
                    }
                    if verify_volley_pairs && evidence.warrants_confirmation(false) {
                        let pairs = raid_volley_pair_lines(&config, defender, &original, &proposal, runner.limit)?;
                        let mut checked = Vec::new();
                        for (targets, [reference, alternative]) in pairs {
                            let rollout = |line: RaidSettlementLine<'_>| {
                                runner.play_resumed(line.game, RaidResume {
                                    native_memory: line.defender.memory(), ..Default::default()
                                }, RaidObservers::default())
                            };
                            let uncached;
                            let reference: &RaidGameResult = if decision_labels {
                                // The original checkpoint and both forced targets are identical.
                                use std::collections::btree_map::Entry;
                                match volley_anchors.entry(targets) {
                                    Entry::Occupied(entry) => entry.into_mut(),
                                    Entry::Vacant(entry) => entry.insert(rollout(reference)?),
                                }
                            } else {
                                uncached = rollout(reference)?;
                                &uncached
                            };
                            checked.push(json!({"targets": targets, "anchor": label_branch(reference),
                                "proposal": label_branch(&rollout(alternative)?)}));
                        }
                        row["volley_pairs"] = json!(checked);
                    }
                    if verify_route_pairs && early_pressure && !evidence.regression {
                        let pairs = raid_pressure_goal_lines(&config, defender, &original, &proposal, runner.limit)?;
                        let mut checked = Vec::new();
                        for (objective, commands, [reference, alternative]) in pairs {
                            let rollout = |line: RaidSettlementLine<'_>| runner.play_resumed(
                                line.game, RaidResume { native_memory: line.defender.memory(), ..Default::default() },
                                RaidObservers::default(),
                            );
                            use std::collections::btree_map::Entry;
                            let reference = match pressure_anchors.entry(objective) {
                                Entry::Occupied(entry) => entry.into_mut(),
                                Entry::Vacant(entry) => entry.insert(rollout(reference)?),
                            };
                            let alternative = rollout(alternative)?;
                            let mut result = RaidTeacherEvidence::default();
                            result.observe(reference.payout, alternative.payout);
                            checked.push(json!({"objective": objective, "commands": commands,
                                "anchor": label_branch(reference), "proposal": label_branch(&alternative)}));
                            if result.regression {
                                break;
                            }
                        }
                        row["route_pairs"] = json!(checked);
                    } else if verify_route_pairs && !evidence.regression {
                        let pairs = raid_route_pair_lines(&config, defender, &original, &proposal, runner.limit)?;
                        let mut checked = Vec::new();
                        // Both branches continue with the same independent attacker after the forced commands.
                        for (objective, commands, branches) in pairs {
                            let [reference, alternative] = branches.map(|line| {
                                runner.play_resumed(line.game, RaidResume {
                                    native_memory: line.defender.memory(), ..Default::default()
                                }, RaidObservers::default())
                            });
                            checked.push(json!({"objective": objective, "commands": commands,
                                "anchor": label_branch(&reference?), "proposal": label_branch(&alternative?)}));
                        }
                        row["route_pairs"] = json!(checked);
                    }
                    Ok(row)
                });
                let mut result = json!({"raid": raid, "base": base, "ply": ply, "offer": offers.next().transpose()?});
                if all_candidates {
                    result["other_offers"] = json!(offers.collect::<Result<Vec<_>, _>>()?);
                }
                if let Some(replies) = course_replies {
                    result["course_replies"] = json!(replies);
                }
                result
            } else if confirm_offers.is_empty() {
                json!({"raid": raid, "base": base, "offer": null})
            } else {
                return Err("Course confirmation did not reproduce the first decision".into());
            };
            if independent_prefix || verifier_prefix {
                result["played"] = serde_json::to_value(played.ok_or("Missing simulated prefix")?)
                    .map_err(|error| error.to_string())?;
            }
            if verifier_prefix {
                result["verifier_prefix"] = json!(true);
            }
            if verify_route_pairs {
                result["verify_route_pairs"] = json!(true);
            }
            if decision_labels {
                result["skipped_regressions"] = json!(skipped_regressions);
            }
            if let Some(recorded) = recorded {
                result["recorded"] = recorded;
            }
            if verify_pursue_stars {
                result["verifier_pursue_stars"] = json!(true);
            }
            if verify_search_settlement {
                result["verifier_search_settlement"] = json!(true);
            }
            if archive_search_settlement {
                result["archive_search_settlement"] = json!(true);
            }
            if tactical {
                let window = match scope {
                    RaidOverrideScope::ApproachProbe => "approach",
                    RaidOverrideScope::FirstPercentageStar => "first-percentage-star",
                    RaidOverrideScope::PercentagePressure => "percentage-pressure",
                    RaidOverrideScope::PrecontactPlans => "precontact-plans",
                    RaidOverrideScope::EarlyPressure => "early-pressure",
                    RaidOverrideScope::ArchivedPlans | RaidOverrideScope::ArchivedCoverage => {
                        "archived-plans"
                    }
                    RaidOverrideScope::CompactRollouts => "compact-rollouts",
                    _ => "tactical",
                };
                result["window"] = json!(window);
                if probe_after_ply > 0 {
                    result["probe_after_ply"] = json!(probe_after_ply);
                }
            }
            if let Some(reuse) = reuse {
                result["search_reuse"] = reuse.result();
            }
            result
        } else if let LabRaidControllerMode::PlanDistillation { opponent, student } = mode {
            #[derive(Deserialize)]
            struct Layout {
                base: usize,
            }
            let Layout { base } = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            let mut games = BTreeMap::new();
            for attack in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                for (name, defender) in [
                    ("siege", RaidPilot::SiegePlanSearch { shortlist: false }),
                    ("student", RaidPilot::Budgeted(24, Some(student))),
                ] {
                    runner.pilots = [attack, defender];
                    let mut samples = Vec::new();
                    let result = runner.play_resumed(
                        game.clone(),
                        RaidResume::default(),
                        RaidObservers {
                            distillation: Some(&mut samples),
                            ..Default::default()
                        },
                    )?;
                    games.insert(
                        format!("{}-{name}", attack.label()),
                        json!({
                            "outcome": result, "samples": samples,
                        }),
                    );
                }
            }
            json!({"raid": raid, "base": base, "distillation": games})
        } else if let LabRaidControllerMode::OnPolicyTeacher {
            opponent,
            job: LabRaidTeacherJob::ContactFeatures,
        } = mode
        {
            #[derive(Deserialize)]
            struct Request {
                contact: BTreeMap<String, RaidContactFeatureProbe>,
            }
            let Request { mut contact } =
                serde_json::from_str(&line).map_err(|error| error.to_string())?;
            let mut games = BTreeMap::new();
            for attack in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                let Some(mut probe) = contact.remove(attack.label()) else {
                    continue;
                };
                if probe.ply == 0 || probe.ply > limit || !(2..=3).contains(&probe.actions.len()) {
                    return Err(format!("Invalid feature probe in raid {raid}"));
                }
                runner.pilots = [attack, RaidPilot::SiegePlanSearch { shortlist: false }];
                runner.limit = probe.ply;
                runner.play_resumed(
                    game.clone(),
                    RaidResume::default(),
                    RaidObservers {
                        contact_features: Some(&mut probe),
                        ..Default::default()
                    },
                )?;
                if probe.features.len() != probe.actions.len() {
                    return Err(format!(
                        "Did not reach contact on ply {} of raid {raid}",
                        probe.ply
                    ));
                }
                games.insert(
                    attack.label(),
                    json!({"ply": probe.ply, "actions": probe.actions,
                    "features": probe.features, "offered": probe.offered}),
                );
            }
            if !contact.is_empty() || games.is_empty() {
                return Err(format!(
                    "Unknown or missing observing attacker in raid {raid}"
                ));
            }
            json!({"raid": raid, "contact": games})
        } else if let LabRaidControllerMode::OnPolicyTeacher { opponent, job } = mode {
            #[derive(Default, Deserialize)]
            struct Probe {
                #[serde(default)]
                verify_plies: BTreeMap<String, BTreeSet<usize>>,
            }
            let cross_check = job == LabRaidTeacherJob::CrossCheck;
            let schema = match job {
                LabRaidTeacherJob::GroundedFeatures => RaidOutcomeFeatures::Grounded,
                LabRaidTeacherJob::RelationalFeatures => RaidOutcomeFeatures::Relational,
                _ => RaidOutcomeFeatures::Compact,
            };
            let features_only = schema != RaidOutcomeFeatures::Compact;
            let probe = if cross_check || features_only {
                serde_json::from_str::<Probe>(&line).map_err(|error| error.to_string())?
            } else {
                Probe::default()
            };
            if cross_check && probe.verify_plies.is_empty() {
                return Err(
                    "Supply the teacher's attacker and sampled plies for each cross-check".into(),
                );
            }
            let restricted = !probe.verify_plies.is_empty();
            let mut games = BTreeMap::new();
            let attacks = [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)];
            for (index, attack) in attacks.into_iter().enumerate() {
                let requested = probe.verify_plies.get(attack.label());
                if restricted && requested.is_none() {
                    continue;
                }
                runner.pilots = [attack, RaidPilot::SiegePlanSearch { shortlist: false }];
                let mut collector = RaidOutcomeCollection {
                    seed: raid,
                    schema,
                    ..Default::default()
                };
                let original = runner.play_with_teacher(
                    game.clone(),
                    None,
                    None,
                    None,
                    None,
                    Some(&mut collector),
                )?;
                let continuation = if cross_check {
                    attacks[1 - index]
                } else {
                    attack
                };
                runner.pilots[0] = continuation;
                let mut forks = Vec::new();
                for fork in collector.forks {
                    let ply = fork.game.plies + 1;
                    if requested.is_some_and(|plies| !plies.contains(&ply)) {
                        continue;
                    }
                    let mut branches = Vec::new();
                    for (action, features) in fork.options {
                        if features_only {
                            branches.push(json!({"action": action, "features": features}));
                            continue;
                        }
                        let mut branch = fork.game.clone();
                        branch.apply(&config, action)?;
                        let outcome = runner.play(branch, None)?;
                        branches.push(
                            json!({"action": action, "features": features, "outcome": outcome}),
                        );
                    }
                    forks.push(json!({"ply": ply, "stage": fork.stage, "branches": branches}));
                }
                if requested.is_some_and(|plies| plies.len() != forks.len()) {
                    return Err(format!(
                        "Cross-check failed to reproduce the sampled plies of raid {raid}"
                    ));
                }
                games.insert(
                    attack.label(),
                    json!({
                        "original": original, "forks": forks, "continuation": continuation.label(),
                    }),
                );
            }
            if restricted && games.len() != probe.verify_plies.len() {
                return Err("Unknown observing attacker in cross-check".into());
            }
            json!({"raid": raid, "teacher": games})
        } else if let LabRaidControllerMode::DefenceTournament {
            opponent,
            stress_attacker,
            payout_search_attack,
            mine_attack_payouts,
            attack_strategies,
            archived_volley_test,
            goal_model,
            ..
        } = mode
        {
            #[derive(Deserialize)]
            struct Options {
                #[serde(default)]
                audit: Option<RaidTournamentAudit>,
                hyena_trial: Option<HyenaTrial>,
                defence_line: Option<Vec<RaidLineStep>>,
                #[serde(default)]
                reuse_branch: bool,
                #[serde(default)]
                line_follow_course: bool,
                #[serde(default)]
                line_attack_prefix: Vec<SelfPlayAction>,
                #[serde(default)]
                line_value: bool,
                line_teacher: Option<RaidLineTeacher>,
                #[serde(default)]
                counterplay: Option<RaidCounterplayRequest>,
                #[serde(default)]
                strategy_trace: Option<(String, String)>,
                archive_opening_turns: Option<usize>,
                #[serde(default)]
                settle_at_stop: bool,
                #[serde(default)]
                repetition_challenges: usize,
                #[serde(default)]
                shared_defence_search: bool,
                #[serde(default)]
                shared_attack_search: bool,
                #[serde(default)]
                digest_commands: bool,
                #[serde(default)]
                report_headquarters: bool,
                #[serde(default)]
                native_courses: Vec<RaidNativeCourseRequest>,
                #[serde(default)]
                contact_anchors: BTreeMap<String, RaidMatchedFork>,
                #[serde(default)]
                defenders: BTreeSet<String>,
                #[serde(default)]
                attackers: BTreeSet<String>,
                intent_reference: Option<String>,
                course_checkpoint: Option<RaidCourseCheckpointRequest>,
                #[serde(default)]
                distill_defenders: BTreeSet<String>,
                #[serde(default)]
                attack_trajectory_reference: Option<String>,
                attack_trajectory_plies: Option<Vec<usize>>,
                #[serde(flatten)]
                attack_export: RaidAttackOptions,
            }
            let options: Options =
                serde_json::from_str(&line).map_err(|error| error.to_string())?;
            if options.attack_export.attack_contest.is_some()
                && (options.attack_export.archived_budget != Some(32)
                    || options.attackers.len() != 1
                    || !options.attackers.contains("archived_attack")
                    || options.defenders.len() != 1
                    || !matches!(
                        entrants.get(options.defenders.first().unwrap().as_str()),
                        Some(RaidPilot::NativeDefence(Some(_)))
                    )
                    || options.hyena_trial.is_some()
                    || options.audit.is_some()
                    || options.defence_line.is_some()
                    || options.counterplay.is_some()
                    || options.course_checkpoint.is_some()
                    || options.strategy_trace.is_some()
                    || options.intent_reference.is_some()
                    || !options.distill_defenders.is_empty()
                    || options.attack_trajectory_reference.is_some()
                    || options.attack_export.full_attack_trajectory
                    || options.reuse_branch
                    || options.shared_attack_search
                    || options.shared_defence_search
                    || !options.native_courses.is_empty()
                    || options.settle_at_stop
                    || options.repetition_challenges != 0)
            {
                return Err(
                    "Attack contest requires one isolated 32-visit game without training labels"
                        .into(),
                );
            }
            let mut experiment;
            if let Some(trial) = options.hyena_trial {
                if !game.board.maneuver_after_shot
                    || options.attackers.len() != 1
                    || !options.attackers.contains("archived_attack")
                    || options.defenders.len() != 1
                    || !matches!(
                        entrants.get(options.defenders.first().unwrap().as_str()),
                        Some(RaidPilot::NativeDefence(Some(_)))
                    )
                    || options.audit.is_some()
                    || options.defence_line.is_some()
                    || options.counterplay.is_some()
                    || options.course_checkpoint.is_some()
                    || options.reuse_branch
                    || options.shared_attack_search
                    || options.shared_defence_search
                    || options.settle_at_stop
                    || options.repetition_challenges != 0
                {
                    return Err("Hyena trials require an isolated native raid".into());
                }
                experiment = config.clone();
                experiment.lab_hyena = Some(HyenaController::new(trial, true)?);
                runner.config = &experiment;
            }
            RaidLineStep::validate_prefix(
                options.defence_line.as_deref().unwrap_or_default(),
                &options.line_attack_prefix,
            )?;
            RaidLineStep::validate_courses(
                options.defence_line.as_deref(),
                options.line_follow_course,
            )?;
            if options.line_follow_course
                && !options.defenders.iter().all(|n| {
                    matches!(
                        entrants.get(n.as_str()),
                        Some(RaidPilot::NativeDefence(Some(model))) if model.supports_line_courses()
                    )
                })
            {
                return Err("Following a course requires the compact planner".into());
            }
            if let Some(teacher) = &options.line_teacher {
                teacher.validate(options.defence_line.as_deref().unwrap_or_default())?;
                if !options.line_value {
                    return Err("Teacher search requires line_value".into());
                }
            }
            if options.defence_line.as_ref().is_some_and(|steps| {
                steps.iter().enumerate().any(|(i, s)| {
                    s.uses_teacher()
                        && options
                            .line_teacher
                            .as_ref()
                            .is_none_or(|t| !t.replies.contains(&(i + 1)))
                })
            }) {
                return Err("Missing teacher budget for requested reply".into());
            }
            if options.line_value && options.defence_line.is_none() {
                return Err("Line value sampling requires a defence line".into());
            }
            if let Some(line) = &options.defence_line
                && (!RaidLineStep::valid_line(line)
                    || options.audit.is_some()
                    || options.counterplay.is_some()
                    || options.strategy_trace.is_some()
                    || options.course_checkpoint.is_some()
                    || options.settle_at_stop
                    || !options.native_courses.is_empty()
                    || options.attackers.len() != 1
                    || options.defenders.len() != 1
                    || !options.defenders.iter().all(|n| {
                        matches!(
                            entrants.get(n.as_str()),
                            Some(RaidPilot::NativeDefence(Some(_)))
                        )
                    }))
            {
                return Err("A defence line needs 1..480 steps, a single attack and native Siege defender, and no competing probes or early settlement".into());
            }
            options
                .attack_export
                .validate(options.settle_at_stop, options.repetition_challenges)?;
            if options.attack_export.repetition_visits.is_some()
                && (options.counterplay.is_some() || options.course_checkpoint.is_some())
            {
                return Err(
                    "repetition_visits is not supported for counterplay or course checkpoints"
                        .into(),
                );
            }
            runner.attack_export = options.attack_export;
            runner.attack_export.opponent =
                RaidOpponentMode::parse(std::env::var("LAB_RAID_OPPONENT").ok().as_deref())?;
            runner.attack_export.attack_stars =
                match std::env::var("LAB_RAID_ATTACK_STARS").ok().as_deref() {
                    None | Some("0") => false,
                    Some("1") => true,
                    _ => return Err("Expected LAB_RAID_ATTACK_STARS=0|1".into()),
                };
            runner.attack_export.escape_repetition =
                std::env::var("LAB_RAID_ESCAPE").as_deref() == Ok("1");
            if options.attack_export.replay_targets_only
                && (options.line_attack_prefix.is_empty()
                    || options.line_attack_prefix.len() * 2 != runner.limit
                    || options.attack_trajectory_plies.is_none()
                    || options.attackers.len() != 1
                    || !options.attackers.contains("archived_attack")
                    || options
                        .attack_trajectory_reference
                        .as_ref()
                        .is_none_or(|name| !options.defenders.contains(name))
                    || options.intent_reference.is_some()
                    || options.line_teacher.is_some()
                    || options.repetition_challenges != 0
                    || options.line_follow_course
                    || options.shared_attack_search
                    || options.shared_defence_search)
            {
                return Err("Target-only search requires a fixed native attack replay".into());
            }
            let compact = options.attack_export.attack_sample_seed.is_some();
            if options.attack_export.attack_phase_input && !compact {
                return Err("Phase input requires compact attack sampling".into());
            }
            if compact
                && (options.attack_trajectory_plies.is_none()
                    || options.attack_export.replay_targets_only
                    || options.attack_export.archived_budget != Some(32)
                    || options.attackers.len() != 1
                    || !options.attackers.contains("archived_attack")
                    || options.defenders.len() != 1
                    || !options
                        .attack_trajectory_reference
                        .as_ref()
                        .is_some_and(|name| options.defenders.contains(name)))
            {
                return Err(
                    "Compact attack samples require one archived 32-visit match and explicit plies"
                        .into(),
                );
            }
            if let Some(plies) = &options.attack_trajectory_plies {
                raid_attack_export_plies(plies, runner.limit, compact)?;
                if !options.attack_export.full_attack_trajectory
                    || options.attack_trajectory_reference.is_none()
                    || options.audit.is_some()
                {
                    return Err("Sparse attack export requires a full trajectory and a selected reference defender".into());
                }
            }
            if opponent.format != ARCHIVED_ATTACK_POLICY
                && (stress_attacker.is_none()
                    || options.attackers.contains("archived_attack")
                    || options
                        .audit
                        .as_ref()
                        .is_some_and(|request| request.attacker == "archived_attack")
                    || !options.native_courses.is_empty()
                    || entrants
                        .values()
                        .any(|pilot| !matches!(pilot, RaidPilot::NativeDefence(_))))
            {
                return Err("Archived attacks and non-native tournament controllers require an archived attacker checkpoint".into());
            }
            if options.intent_reference.as_ref().is_some_and(|name| {
                !entrants.contains_key(name.as_str())
                    || (!options.defenders.is_empty() && !options.defenders.contains(name))
            }) {
                return Err("Attack intent labels need a selected reference defender".into());
            }
            if options.distill_defenders.iter().any(|name| {
                (!options.defenders.is_empty() && !options.defenders.contains(name))
                    || !matches!(entrants.get(name.as_str()), Some(RaidPilot::NativeDefence(Some(model)))
                        if model.lab_sampling.is_some())
            }) {
                return Err("Plan labels need a selected native defender recording trajectories".into());
            }
            if options
                .attack_trajectory_reference
                .as_ref()
                .is_some_and(|name| {
                    !entrants.contains_key(name.as_str())
                        || !options.defenders.is_empty()
                            && !options.defenders.contains(name.as_str())
                })
            {
                return Err("Attack trajectories need a selected reference defender".into());
            }
            if options.repetition_challenges > 2 {
                return Err("A repetition challenge accepts at most two new attack goals".into());
            }
            if options.archive_opening_turns.is_some()
                && !options
                    .strategy_trace
                    .as_ref()
                    .is_some_and(|(name, _)| name == "archive_handoff")
            {
                return Err("Archive opening turns require an archive_handoff trace".into());
            }
            if let Some((strategy, defence)) = options.strategy_trace {
                let (value, policy, budget) =
                    stress_attacker.ok_or("Strategy tracing needs a stress attacker")?;
                let defence = entrants
                    .get(defence.as_str())
                    .copied()
                    .ok_or("Unknown trace defender")?;
                let attacker = match strategy.as_str() {
                    "stress_attack" => RaidPilot::StressAttack(value, policy, budget),
                    "archived_attack" if opponent.format == ARCHIVED_ATTACK_POLICY => {
                        RaidPilot::ArchivedAttack(opponent)
                    }
                    "archive_handoff" => {
                        if opponent.format != ARCHIVED_ATTACK_POLICY
                            || policy.format != ARCHIVED_ATTACK_POLICY
                        {
                            return Err("Archive handoff needs two v9 attack policies".into());
                        }
                        RaidPilot::ArchiveHandoff {
                            opening: opponent,
                            continuation: policy,
                            opening_turns: options
                                .archive_opening_turns
                                .ok_or("Missing archive opening turns")?,
                        }
                    }
                    label => RaidPilot::attack_strategy(label, value, policy, budget)
                        .ok_or("Unknown trace attack strategy")?,
                };
                runner.measure_defence = false;
                runner.pilots = [attacker, defence];
                let mut moves = Vec::new();
                let outcome = runner.play_resumed(
                    game,
                    RaidResume::default(),
                    RaidObservers {
                        trace: Some(&mut moves),
                        trace_attack_memory: true,
                        settle_at_stop: options.settle_at_stop,
                        repetition_challenges: options.repetition_challenges,
                        ..Default::default()
                    },
                )?;
                writeln!(
                    output,
                    "{}",
                    json!({"raid": raid, "outcome": outcome, "moves": moves})
                )
                .map_err(io)?;
                continue;
            }
            if let Some(request) = options.counterplay {
                let (value, policy, budget) =
                    stress_attacker.ok_or("Counterplay needs an independent stress attacker")?;
                let Some(&RaidPilot::NativeDefence(Some(defender))) =
                    entrants.get(request.defender.as_str())
                else {
                    return Err("Counterplay requires a named native Siege defender".into());
                };
                let reuse =
                    (options.shared_defence_search || options.shared_attack_search).then(|| {
                        RaidSearchReuseScope::begin(
                            options.shared_defence_search,
                            options.shared_attack_search,
                        )
                    });
                runner.measure_defence = false;
                let attacker = match request.strategy.as_deref() {
                    None => RaidPilot::StressAttack(value, policy, budget),
                    Some("archived_attack") if opponent.format == ARCHIVED_ATTACK_POLICY => {
                        RaidPilot::ArchivedAttack(opponent)
                    }
                    Some(label) => RaidPilot::attack_strategy(label, value, policy, budget)
                        .ok_or("Unknown counterplay attack strategy")?,
                };
                runner.pilots = [attacker, RaidPilot::NativeDefence(Some(defender))];
                let proof = verify_native_raid_counterplay(&mut runner, game, defender, request)?;
                let mut row = json!({"raid": raid, "counterplay": proof});
                if let Some(reuse) = reuse {
                    row["search_reuse"] = reuse.result();
                }
                writeln!(output, "{row}").map_err(io)?;
                continue;
            }
            let reuse =
                (options.shared_defence_search || options.shared_attack_search).then(|| {
                    RaidSearchReuseScope::begin(
                        options.shared_defence_search,
                        options.shared_attack_search,
                    )
                });
            if let Some(request) = options.course_checkpoint {
                let (value, policy, simulations) =
                    stress_attacker.ok_or("A course checkpoint needs stress attacker models")?;
                let Some(&RaidPilot::NativeDefence(Some(defender))) =
                    entrants.get(request.defender.as_str())
                else {
                    return Err("A course checkpoint needs a named native Siege defender".into());
                };
                if !defender.lab_capture_pressure
                    || defender.lab_course.is_some()
                    || defender.lab_course_selector.is_some()
                    || !defender.lab_course_schedule.is_empty()
                {
                    return Err(
                        "A checkpoint reference must record pressure before choosing a course"
                            .into(),
                    );
                }
                let attack = if request.attacker == "stress_attack" {
                    RaidPilot::StressAttack(value, policy, simulations)
                } else {
                    let plan = RaidAttackStrategy::from_label(&request.attacker)
                        .ok_or("Unknown checkpoint attack strategy")?;
                    RaidPilot::StrategicAttack(value, policy, simulations, plan)
                };
                runner.value = value;
                runner.policy = policy;
                runner.pilots = [attack, RaidPilot::NativeDefence(Some(defender))];
                let branch = raid_course_checkpoint(&runner, game, defender, simulations)?;
                writeln!(
                    output,
                    "{}",
                    json!({"raid": raid, "prefix_attacker": request.attacker,
                        "course_branches": branch.into_iter().collect::<Vec<_>>(),
                    })
                )
                .map_err(io)?;
                continue;
            }
            if let Some(request) = options.audit {
                let attacker = match request.attacker.as_str() {
                    "routes" => RaidPilot::Routes,
                    "archived_attack" => RaidPilot::ArchivedAttack(opponent),
                    "volley_mean" if archived_volley_test => {
                        RaidPilot::ArchivedGroupedAttack(opponent, RaidVolleyPrior::Mean)
                    }
                    "volley_sum" if archived_volley_test => {
                        RaidPilot::ArchivedGroupedAttack(opponent, RaidVolleyPrior::Sum)
                    }
                    "stress_attack" => {
                        let (value, policy, simulations) =
                            stress_attacker.ok_or("Missing stress attacker models")?;
                        RaidPilot::StressAttack(value, policy, simulations)
                    }
                    "learned_goal_attack" => {
                        let (value, policy, simulations) =
                            stress_attacker.ok_or("Missing stress attacker models")?;
                        let goal_model =
                            goal_model.ok_or("Missing learned attack goals checkpoint")?;
                        RaidPilot::LearnedGoalAttack(value, policy, simulations, goal_model)
                    }
                    name if attack_strategies => {
                        let (value, policy, simulations) =
                            stress_attacker.ok_or("Missing strategy attacker models")?;
                        RaidPilot::attack_strategy(name, value, policy, simulations)
                            .ok_or_else(|| format!("Unknown audit attacker {name:?}"))?
                    }
                    name => return Err(format!("Unknown audit attacker {name:?}")),
                };
                let defender = |name: &str| {
                    entrants
                        .get(name)
                        .copied()
                        .ok_or_else(|| format!("Unknown audit defender {name:?}"))
                };
                let tested_defender = defender(&request.candidate)?;
                let finish = RaidAuditFinish {
                    settle_at_stop: options.settle_at_stop,
                    repetition_challenges: options.repetition_challenges,
                };
                let mut audit = audit_raid_tournament(
                    &mut runner,
                    &game,
                    attacker,
                    defender(&request.reference)?,
                    tested_defender,
                    &request,
                    finish,
                )?;
                if !request.attack_probes.is_empty() {
                    runner.pilots = [attacker, tested_defender];
                    let mut replacements = Vec::new();
                    for probe in request.attack_probes {
                        if probe.course.is_some() || probe.history_choice {
                            return Err(
                                "An audited attacker action cannot set the defence course".into()
                            );
                        }
                        let mut trace = Vec::new();
                        let payout = runner.play_resumed(
                            game.clone(),
                            RaidResume::default(),
                            RaidObservers {
                                trace: Some(&mut trace),
                                attack_probe: Some(probe),
                                ..finish.observers()
                            },
                        )?;
                        if !trace.iter().any(|turn| {
                            turn.ply == probe.ply
                                && turn.side == SelfPlaySide::Attack
                                && turn.action == probe.action
                        }) {
                            return Err(format!(
                                "The audited attacker replacement did not run on ply {}",
                                probe.ply
                            ));
                        }
                        replacements
                            .push(json!({"probe": probe, "settlement": payout, "moves": trace}));
                    }
                    audit["attacker_replacements"] = json!(replacements);
                }
                let mut result = json!({"raid": raid, "audit": audit});
                if let Some(reuse) = reuse {
                    result["search_reuse"] = reuse.result();
                }
                writeln!(output, "{result}").map_err(io)?;
                continue;
            }
            let mut games = BTreeMap::new();
            let mut commands = BTreeMap::new();
            let mut headquarters = BTreeMap::new();
            let mut line_frames = Vec::new();
            let mut used_branch = false;
            let mut observed_attack_pressure = BTreeMap::new();
            let mut observed_attack_trajectories = BTreeMap::new();
            let mut observed_plans = BTreeMap::new();
            let mut attacks = vec![
                ("routes", RaidPilot::Routes),
                ("archived_attack", RaidPilot::ArchivedAttack(opponent)),
            ];
            if let Some((value, policy, simulations)) = stress_attacker {
                attacks = vec![(
                    "stress_attack",
                    RaidPilot::StressAttack(value, policy, simulations),
                )];
                if options.attackers.contains("archived_attack") {
                    attacks.push(("archived_attack", RaidPilot::ArchivedAttack(opponent)));
                }
                if payout_search_attack {
                    let pilot = RaidPilot::PayoutSearchAttack(value, policy, simulations);
                    attacks.push((pilot.label(), pilot));
                }
                if let Some(goal_model) = goal_model {
                    let pilot =
                        RaidPilot::LearnedGoalAttack(value, policy, simulations, goal_model);
                    attacks.push((pilot.label(), pilot));
                }
                if attack_strategies {
                    attacks.extend(RaidAttackStrategy::ALL.map(|strategy| {
                        let pilot =
                            RaidPilot::StrategicAttack(value, policy, simulations, strategy);
                        (pilot.label(), pilot)
                    }));
                    for label in ["garrison_then_hq", "hq_then_buildings", "buildings_then_hq"] {
                        if options.attackers.contains(label) {
                            let pilot = RaidPilot::staged_attack(label, value, policy, simulations)
                                .expect("known staged attack");
                            attacks.push((label, pilot));
                        }
                    }
                }
            } else if archived_volley_test {
                attacks.extend([RaidVolleyPrior::Mean, RaidVolleyPrior::Sum].map(|mode| {
                    let pilot = RaidPilot::ArchivedGroupedAttack(opponent, mode);
                    (pilot.label(), pilot)
                }));
            }
            if let Some(name) = options
                .defenders
                .iter()
                .find(|name| !entrants.contains_key(name.as_str()))
            {
                return Err(format!(
                    "Unknown tournament defender {name:?} in raid {raid}"
                ));
            }
            if let Some(name) = options
                .attackers
                .iter()
                .find(|name| !attacks.iter().any(|(label, _)| *label == name.as_str()))
            {
                return Err(format!(
                    "Unknown tournament attacker {name:?} in raid {raid}"
                ));
            }
            let mut course_teachers = BTreeMap::new();
            for course in &options.native_courses {
                if course.fixed_window.is_some_and(|window| {
                    window.delay > 1
                        || !(1..=2).contains(&window.replies)
                        || course.fixed
                        || course.verify_settlement
                        || course.tactical_veto
                }) {
                    return Err(
                        "A fixed window needs one or two replies and at most one reply of delay"
                            .into(),
                    );
                }
                if course.review_opening && (course.after_first_star || course.skip_contacts > 0) {
                    return Err(
                        "Opening verification is mutually exclusive with contact filters".into(),
                    );
                }
                if !matches!(
                    entrants.get(course.defender.as_str()),
                    Some(RaidPilot::NativeDefence(Some(_)))
                ) {
                    return Err("A course teacher requires a native Siege defender".into());
                }
                let Some(&RaidPilot::NativeDefence(Some(donor))) =
                    entrants.get(course.donor.as_str())
                else {
                    return Err("A course teacher requires a native Siege donor".into());
                };
                if course_teachers
                    .insert(course.defender.as_str(), (donor, course))
                    .is_some()
                {
                    return Err("A defender cannot have two course teachers".into());
                }
            }
            attacks.retain(|(label, _)| {
                options.attackers.is_empty() || options.attackers.contains(*label)
            });
            let mut pilots: Vec<_> = entrants
                .iter()
                .filter(|(name, _)| {
                    options.defenders.is_empty() || options.defenders.contains::<str>(name)
                })
                .collect();
            pilots.sort_by_key(|(_, pilot)| {
                matches!(
                    pilot,
                    RaidPilot::ContactTeacher(
                        _,
                        RaidTeacherDepth::AnchoredTactics(..)
                            | RaidTeacherDepth::Counterplay(..)
                            | RaidTeacherDepth::Wide(..)
                            | RaidTeacherDepth::Threat(..)
                            | RaidTeacherDepth::SelectiveThreat(..)
                    )
                )
            });
            let mut course_reviews = BTreeMap::new();
            for (label, attack) in attacks {
                let mut outcomes = BTreeMap::new();
                let mut plans = BTreeMap::new();
                let mut fingerprints = BTreeMap::new();
                let mut losses = BTreeMap::new();
                let mut reference_anchor = None;
                let mut reviews = BTreeMap::new();
                for &(&name, &defence) in &pilots {
                    runner.pilots = [attack, defence];
                    let contact_anchor = match defence {
                        RaidPilot::ContactTeacher(
                            _,
                            RaidTeacherDepth::AnchoredTactics(..)
                            | RaidTeacherDepth::Counterplay(..)
                            | RaidTeacherDepth::Wide(..)
                            | RaidTeacherDepth::Threat(..)
                            | RaidTeacherDepth::SelectiveThreat(..),
                        ) => options
                            .contact_anchors
                            .get(label)
                            .or(reference_anchor.as_ref()),
                        _ => None,
                    };
                    let mut trace = Vec::new();
                    let mut plan_samples = Vec::new();
                    let capture_plans = options.distill_defenders.contains(name);
                    let capture_intent = options.intent_reference.as_deref() == Some(name);
                    let capture_attack =
                        options.attack_trajectory_reference.as_deref() == Some(name);
                    let mut attack_samples = Vec::new();
                    let mut course =
                        course_teachers
                            .get(name)
                            .map(|&(donor, request)| RaidNativeCourse {
                                donor,
                                fixed_window: request.fixed_window.or_else(|| {
                                    request.fixed.then_some(RaidFixedCourseWindow {
                                        delay: 0,
                                        replies: 4,
                                    })
                                }),
                                skip_contacts: request.skip_contacts,
                                tactical_veto: request.tactical_veto,
                                observed_attack_context: request.observed_attack_context,
                                review: None,
                                after_first_star: request.after_first_star,
                                verification_archive: request.verify_settlement.then_some(opponent),
                                review_opening: request.review_opening,
                            });
                    // This is the value-only, single-model branch protocol.
                    // Teachers and other observers need their own earlier inputs.
                    let mut resume = RaidResume::default();
                    let mut initial = &game;
                    if options.reuse_branch
                        && let Some(steps) = options.defence_line.as_deref()
                        && options.line_follow_course
                        && options.line_value
                        && options.digest_commands
                        && options.line_teacher.is_none()
                        && options.line_attack_prefix.is_empty()
                        && !options.shared_defence_search
                        && !options.shared_attack_search
                        && options.repetition_challenges == 0
                        && !mine_attack_payouts
                        && !capture_attack
                        && !capture_intent
                        && !capture_plans
                        && matches!(attack, RaidPilot::ArchivedAttack(_))
                        && let RaidPilot::NativeDefence(Some(model)) = defence
                        && model.lab_gumbel_root.is_none()
                        && model.lab_reply_router.is_none()
                        && steps.iter().all(|s| {
                            matches!(
                                s,
                                RaidLineStep::Stock
                                    | RaidLineStep::PlanTrace
                                    | RaidLineStep::Puct
                                    | RaidLineStep::Offer { .. }
                            )
                        })
                    {
                        branch_path.begin(&line, steps, &mut line_frames, &mut trace)?;
                        used_branch = true;
                        if let Some(point) = branch_path.points.get(&branch_path.reused) {
                            initial = &point.game;
                            resume.native_memory = Some(point.memory.clone());
                        }
                    }
                    let initial = initial.clone();
                    let result = runner.play_resumed(
                        initial,
                        resume,
                        RaidObservers {
                            branch: used_branch.then_some(&mut branch_path),
                            contact_anchor,
                            mine_attack_payouts,
                            settle_at_stop: options.settle_at_stop,
                            repetition_challenges: options.repetition_challenges,
                            native_course: course.as_mut(),
                            line_follow_course: options.line_follow_course,
                            line_value: options.line_value,
                            line_attack_prefix: &options.line_attack_prefix,
                            line_teacher: options.line_teacher.as_ref(),
                            defence_line: options
                                .defence_line
                                .as_deref()
                                .map(|steps| (steps, &mut line_frames)),
                            distillation: capture_plans.then_some(&mut plan_samples),
                            attack_trajectory: capture_attack.then_some(&mut attack_samples),
                            attack_trajectory_plies: options.attack_trajectory_plies.as_deref(),
                            trace: (options.digest_commands || capture_intent)
                                .then_some(&mut trace),
                            ..Default::default()
                        },
                    )?;
                    if options.digest_commands {
                        fingerprints.insert(name, raid_command_digest(&trace)?);
                    }
                    if capture_plans {
                        plans.insert(name, plan_samples);
                    }
                    if capture_attack {
                        observed_attack_trajectories.insert(label, attack_samples);
                    }
                    if capture_intent {
                        let pressure: Vec<_> = trace
                            .iter()
                            .filter(|turn| turn.side == SelfPlaySide::Attack)
                            .map(|turn| {
                                let goal = match turn.action {
                                    SelfPlayAction::Shot { target, .. }
                                    | SelfPlayAction::Charge { target, .. } => {
                                        raid_pressure_target(&game.board.units[target])
                                    }
                                    SelfPlayAction::Finish => 4,
                                    _ => 3,
                                };
                                [turn.ply, goal]
                            })
                            .collect();
                        observed_attack_pressure.insert(label, pressure);
                    }
                    if options.report_headquarters {
                        losses.insert(name, result.headquarters_destroyed);
                    }
                    if used_branch {
                        branch_path.trace = trace;
                    }
                    if matches!(
                        defence,
                        RaidPilot::ContactTeacher(_, RaidTeacherDepth::Matched)
                    ) {
                        reference_anchor = result
                            .continuation_search
                            .as_ref()
                            .and_then(|stats| stats.matched_fork.clone());
                    }
                    if let Some(review) = course.and_then(|course| course.review) {
                        reviews.insert(name, review);
                    }
                    outcomes.insert(name, result);
                }
                games.insert(label, outcomes);
                if !plans.is_empty() {
                    observed_plans.insert(label, plans);
                }
                if options.digest_commands {
                    commands.insert(label, fingerprints);
                }
                if options.report_headquarters {
                    headquarters.insert(label, losses);
                }
                if !reviews.is_empty() {
                    course_reviews.insert(label, reviews);
                }
            }
            let mut result = json!({"raid": raid, "opponents": games});
            if let Some(observer) = &runner.config.lab_hyena {
                result["maneuvers"] = json!(observer.result()?);
            }
            if let Some(steps) = &options.defence_line {
                RaidLineStep::verify_replays(steps, &line_frames)?;
                for (idx, action) in options.line_attack_prefix.iter().enumerate() {
                    if line_frames[idx]["attack"] != json!(action) {
                        return Err("Divergent attack prefix".into());
                    }
                }
                result["defence_line"] = json!(line_frames);
                if used_branch {
                    branch_path.frames = line_frames;
                    result["reused_replies"] = json!(branch_path.reused);
                }
                if options.line_follow_course {
                    result["line_follow_course"] = json!(true);
                }
            }
            if let Some(reuse) = reuse {
                result["search_reuse"] = reuse.result();
            }
            if options.digest_commands {
                result["command_digests"] = json!(commands);
            }
            if options.report_headquarters {
                result["headquarters_destroyed"] = json!(headquarters);
            }
            if !course_reviews.is_empty() {
                result["contact_courses"] = json!(course_reviews);
            }
            if !observed_attack_pressure.is_empty() {
                result["attack_pressure"] = json!(observed_attack_pressure);
            }
            if !observed_attack_trajectories.is_empty() {
                result["attack_trajectories"] = json!(observed_attack_trajectories);
            }
            if !observed_plans.is_empty() {
                result["plan_trajectories"] = json!(observed_plans);
            }
            result
        } else if let LabRaidControllerMode::PlanSearch {
            opponent,
            include_parent,
            search_mode,
            trace,
        } = mode
        {
            let variant = RaidPilot::for_plan(search_mode, models.0)?;
            if trace {
                let mut lines = serde_json::Map::new();
                let pilots = if matches!(
                    search_mode,
                    RaidPlanSearchMode::Siege { shortlist: true }
                        | RaidPlanSearchMode::SiegeExperiment(_)
                ) {
                    &[RaidPilot::SiegePlanSearch { shortlist: false }, variant][..]
                } else {
                    &[RaidPilot::Search, RaidPilot::PlanSearch, variant][..]
                };
                for &pilot in pilots {
                    runner.pilots = [RaidPilot::Routes, pilot];
                    let mut decisions = Vec::new();
                    let outcome = runner.play_with_teacher(
                        game.clone(),
                        None,
                        None,
                        Some(&mut decisions),
                        None,
                        None,
                    )?;
                    lines.insert(
                        pilot.label().into(),
                        json!({"outcome": outcome, "decisions": decisions}),
                    );
                }
                writeln!(output, "{}", json!({"raid": raid, "trace": lines})).map_err(io)?;
                continue;
            }
            let mut matches = serde_json::Map::new();
            for attacker in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                let control = match search_mode {
                    RaidPlanSearchMode::Siege { shortlist: true }
                    | RaidPlanSearchMode::SiegeExperiment(_) => {
                        RaidPilot::SiegePlanSearch { shortlist: false }
                    }
                    RaidPlanSearchMode::Siege { shortlist: false } => RaidPilot::PlanSearch,
                    _ => RaidPilot::Search,
                };
                runner.pilots = [attacker, control];
                let started = std::time::Instant::now();
                let parent = include_parent
                    .then(|| runner.play(game.clone(), None))
                    .transpose()?;
                let control_millis = include_parent.then(|| started.elapsed().as_millis());
                runner.pilots[1] = variant;
                let started = std::time::Instant::now();
                let candidate = runner.play(game.clone(), None)?;
                matches.insert(
                    attacker.label().into(),
                    json!({
                        "parent": parent,
                        "candidate": candidate,
                        "control_millis": control_millis,
                        "elapsed_millis": started.elapsed().as_millis(),
                    }),
                );
            }
            json!({"raid": raid, "matches": matches})
        } else if let LabRaidControllerMode::PatternMatch {
            opponent,
            candidate,
            include_parent,
            audit,
        } = mode
        {
            let mut matches = serde_json::Map::new();
            let settings = if audit {
                serde_json::from_str::<Value>(&line).map_err(|error| error.to_string())?
            } else {
                Value::Null
            };
            let requested_attacker = settings.get("audit_attacker").and_then(Value::as_str);
            let handoff = settings["audit_handoff"] == true;
            for attacker in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                if requested_attacker.is_some_and(|name| name != attacker.label()) {
                    continue;
                }
                if audit {
                    matches.insert(
                        attacker.label().into(),
                        audit_raid_pattern(&mut runner, &game, attacker, candidate, handoff)?,
                    );
                    continue;
                }
                runner.pilots = [attacker, RaidPilot::Search];
                let parent = include_parent
                    .then(|| runner.play(game.clone(), None))
                    .transpose()?;
                runner.pilots[1] = RaidPilot::Reference(candidate.0, candidate.1);
                let learned = runner.play(game.clone(), None)?;
                matches.insert(
                    attacker.label().into(),
                    json!({"parent": parent, "candidate": learned}),
                );
            }
            json!({"raid": raid, "matches": matches})
        } else if let LabRaidControllerMode::OpponentLeague {
            opponent: archive_policy,
            include_forecast,
        } = mode
        {
            if archive_policy.format != ARCHIVED_ATTACK_POLICY {
                return Err(
                    "The opponent league needs a policy trained on archived attacks".into(),
                );
            }
            let mut games = serde_json::Map::new();
            for (name, attack) in [
                ("routes", RaidPilot::Routes),
                ("archived", RaidPilot::ArchivedAttack(archive_policy)),
            ] {
                let mut control = serde_json::Map::new();
                for (name, defence) in
                    [("rules", RaidPilot::Garrison), ("puct", RaidPilot::Search)]
                        .into_iter()
                        .chain(include_forecast.then_some((
                            "opponent_aware",
                            RaidPilot::OpponentAware(archive_policy),
                        )))
                {
                    runner.pilots = [attack, defence];
                    let started = std::time::Instant::now();
                    let outcome = runner.play(game.clone(), None)?;
                    control.insert(name.into(), json!({"outcome": outcome, "elapsed_millis": started.elapsed().as_millis()}));
                }
                games.insert(name.into(), Value::Object(control));
            }
            json!({"raid": raid, "opponents": games})
        } else if let LabRaidControllerMode::League {
            reference,
            candidate,
        } = mode
        {
            let incumbent = RaidPilot::Reference(reference.0, reference.1);
            let mut games = serde_json::Map::new();
            for (name, pilots) in [
                ("parent_attack", [RaidPilot::Committed(None), incumbent]),
                ("parent_defence", [incumbent, RaidPilot::Search]),
                ("rules_defence", [incumbent, RaidPilot::Garrison]),
            ]
            .into_iter()
            .chain(candidate.into_iter().flat_map(|model| {
                [
                    ("candidate_attack", [RaidPilot::Learned(model), incumbent]),
                    ("candidate_defence", [incumbent, RaidPilot::Learned(model)]),
                ]
            })) {
                runner.pilots = pilots;
                games.insert(name.into(), json!(runner.play(game.clone(), None)?));
            }
            json!({ "raid": raid, "league": games })
        } else if let LabRaidControllerMode::AttackAudit(candidate) = mode {
            let head = candidate.raid_plan_head.as_ref().unwrap();
            let mut attacks = Vec::new();
            for opponent in [RaidPilot::Garrison, RaidPilot::Search] {
                runner.pilots[1] = opponent;
                let mut arms = serde_json::Map::new();
                for (name, pilot) in [
                    ("routes", RaidPilot::Routes),
                    ("value_only", RaidPilot::RoutesValue(candidate)),
                    ("commitment_only", RaidPilot::Committed(None)),
                    ("commitment_ranked", RaidPilot::Committed(Some(head))),
                ] {
                    runner.pilots[0] = pilot;
                    arms.insert(name.into(), json!(runner.play(game.clone(), None)?));
                }
                attacks.push(json!({ "opponent": opponent.label(), "arms": arms }));
            }
            json!({ "raid": raid, "attacks": attacks })
        } else if let LabRaidControllerMode::Compare(candidate) = mode {
            let attack_head = candidate
                .raid_plan_head
                .as_ref()
                .filter(|head| head.commitment);
            let attack_reference = if attack_head.is_some() {
                RaidPilot::Committed(None)
            } else {
                RaidPilot::Routes
            };
            let mut matches = Vec::new();
            for (side, opponent) in [
                (SelfPlaySide::Attack, RaidPilot::Search),
                (SelfPlaySide::Attack, RaidPilot::Garrison),
                (SelfPlaySide::Defence, RaidPilot::Search),
                (SelfPlaySide::Defence, RaidPilot::Routes),
            ] {
                runner.pilots = match side {
                    SelfPlaySide::Attack => [attack_reference, opponent],
                    SelfPlaySide::Defence => [opponent, RaidPilot::Search],
                };
                let reference = runner.play(game.clone(), None)?;
                runner.pilots[usize::from(side == SelfPlaySide::Defence)] =
                    if side == SelfPlaySide::Attack && attack_head.is_some() {
                        RaidPilot::Committed(attack_head)
                    } else {
                        RaidPilot::Learned(candidate)
                    };
                let learned = runner.play(game.clone(), None)?;
                matches.push(json!({
                    "side": side, "opponent": opponent.label(), "reference": reference, "learned": learned,
                }));
            }
            json!({ "raid": raid, "matches": matches })
        } else {
            runner.pilots[0] = RaidPilot::Committed(None);
            // Sample defence forks from search positions and let the attack
            // see native garrison replies in a separate fraction of raids.
            if raid % 5 == 0 {
                runner.pilots[1] = RaidPilot::Garrison;
            } else if matches!(mode, LabRaidControllerMode::CollectCommitments) {
                runner.pilots[1] = RaidPilot::DefencePlan;
            }
            let mut forks = Vec::new();
            let game = runner.play(game, Some((&mut forks, raid)))?;
            json!({
                "format": "warzone-raid-commitments-v2",
                "raid": raid, "game": game, "forks": forks,
            })
        };
        writeln!(output, "{row}").map_err(io)?;
    }
    output.flush().map_err(io)
}
