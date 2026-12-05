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
    attack: RaidAttackPlan,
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
                    let gap = (raider.distance_to(u) - raider.range()).max(0);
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
                .filter(|u| cheb(u.cell(), cell) <= u.distance)
                .map(|u| u.damage_to(guard).max(0))
                .sum();
            if guard.attack <= 0 || incoming >= guard.hp {
                return None;
            }
            threats
                .iter()
                .filter_map(|&(target, urgency)| {
                    let raider = &board.units[target];
                    let gap = (guard.distance_to(raider) - guard.range()).max(0);
                    let next_gap = (raider.distance_from(cell) - guard.range()).max(0);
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
            raid_normalized_honor(config, board, payout.honor) * side.sign()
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
enum RaidTeacherDepth<'a> {
    Fast,
    Matched,
    MatchedTactics,
    MatchedPool(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    AnchoredTactics(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
}

#[derive(Clone, Copy)]
enum RaidPilot<'a> {
    Search,
    Budgeted(usize, Option<&'a LabRaidOutcomeModel>),
    PlanSearch,
    AdaptivePlanSearch,
    SiegePlanSearch { shortlist: bool },
    SiegeExperiment(RaidSiegeExperiment),
    OutcomeRanker(&'a LabRaidOutcomeModel, LabRaidOutcomeStrategy),
    EndgameTeacher(&'a LabSelfPlayPolicy),
    ContactTeacher(&'a LabSelfPlayPolicy, RaidTeacherDepth<'a>),
    Routes,
    RoutesValue(&'a LabSelfPlayValue),
    GreedyRoutes,
    Garrison,
    DefencePlan,
    ArchivedAttack(&'a LabSelfPlayPolicy),
    GreedyArchivedAttack(&'a LabSelfPlayPolicy),
    OpponentAware(&'a LabSelfPlayPolicy),
    Committed(Option<&'a RaidPlanHead>),
    Reference(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    Learned(&'a LabSelfPlayValue),
    CandidatePrefix {
        turns: usize,
        models: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    },
}

impl<'a> RaidPilot<'a> {
    fn for_plan(
        mode: RaidPlanSearchMode,
        value: &LabSelfPlayValue,
    ) -> Result<Self, String> {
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
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::GuardedContactPolicy) => "outcome_guarded_contact",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::GuardedExchangePolicy) => "outcome_guarded_exchange",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::TacticalPolicy) => "outcome_tactical",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::GuardedTacticalPolicy) => "outcome_guarded_tactical",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::SelectiveTacticalPolicy) => "outcome_selective_tactical",
            Self::OutcomeRanker(_, LabRaidOutcomeStrategy::PressureTacticalPolicy) => "outcome_pressure_tactical",
            Self::EndgameTeacher(_) => "endgame_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::Fast) => "contact_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::Matched) => "matched_teacher",
            Self::ContactTeacher(_, RaidTeacherDepth::MatchedTactics) => "matched_tactics",
            Self::ContactTeacher(_, RaidTeacherDepth::MatchedPool(..)) => "matched_pool",
            Self::ContactTeacher(_, RaidTeacherDepth::AnchoredTactics(..)) => "anchored_tactics",
            Self::Routes | Self::GreedyRoutes => "routes",
            Self::RoutesValue(_) => "routes_value",
            Self::Committed(_) => "committed",
            Self::Reference(_, _) => "reference",
            Self::Garrison => "garrison",
            Self::DefencePlan => "defence_plan",
            Self::ArchivedAttack(_) | Self::GreedyArchivedAttack(_) => "archived_attack",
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
            _ => self,
        }
    }

    fn models(
        self,
        fallback: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    ) -> (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy) {
        match self {
            Self::Reference(value, policy) => (value, policy),
            Self::ArchivedAttack(policy) => (fallback.0, policy),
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

impl RaidGame {
    fn apply(&mut self, c: &Config, action: SelfPlayAction) -> Result<(), String> {
        self_play_apply(c, &mut self.board, self.side, action)?;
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
    termination: RaidStop,
    payout: Option<RaidPayout>,
    available_payout: Option<RaidPayout>,
    current_stars: u32,
    plies: usize,
    planning_decisions: usize,
    plan_overrides: usize,
    #[serde(skip_serializing_if = "is_zero_shots")]
    siege_proposals: usize,
    #[serde(skip_serializing_if = "is_zero_shots")]
    siege_overrides: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    defence_micros: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deep_search: Option<RaidDeepStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    opening_probe: Option<Vec<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    continuation_search: Option<RaidContinuationStats>,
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
    Matched { course: Option<DefenceCourse>, extra_attacker: Option<RaidPilot<'a>> },
}

struct RaidContinuationRequest<'a> {
    chosen: usize,
    alternatives: Vec<usize>,
    opponent: &'a LabSelfPlayPolicy,
    limit: usize,
    replay: RaidContinuationReplay<'a>,
    record_tactics: bool,
}

#[derive(Serialize)]
struct RaidDecisionTrace {
    ply: usize,
    side: SelfPlaySide,
    action: SelfPlayAction,
    baseline: SelfPlayAction,
    headquarters_hp: Option<i32>,
    stars: u32,
    plans: Vec<RaidPlanPrediction>,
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
}

impl LabRaidOutcomeStrategy {
    fn contact_only(self) -> bool {
        matches!(self, Self::ContactPolicy | Self::GuardedContactPolicy | Self::GuardedExchangePolicy)
            || self.tactical()
    }

    fn tactical(self) -> bool {
        self == Self::TacticalPolicy || self.guards_payout()
    }

    fn guards_payout(self) -> bool {
        matches!(self, Self::GuardedTacticalPolicy | Self::SelectiveTacticalPolicy | Self::PressureTacticalPolicy)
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
        let contents = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Self::from_bytes(&contents).map_err(|error| format!("{}: {error}", path.display()))
    }

    fn from_bytes(contents: &[u8]) -> Result<Self, String> {
        let model: Self = serde_json::from_slice(contents).map_err(|error| error.to_string())?;
        let (inputs, outputs) = match model.format.as_str() {
            "warzone-raid-plan-policy-v1" => (RAID_PLAN_POLICY_FIELDS, 1),
            "warzone-raid-outcome-proposal-v1" => (RAID_OUTCOME_FIELDS, 4),
            "warzone-raid-outcome-comparison-v1" => (2 * RAID_OUTCOME_FIELDS, 1),
            "warzone-raid-outcome-proposal-v2" => (RAID_GROUNDED_WIDTH, 4),
            "warzone-raid-outcome-comparison-v2" => (2 * RAID_GROUNDED_WIDTH, 1),
            "warzone-raid-outcome-proposal-v3" => (RAID_GROUNDED_WIDTH + RAID_RELATION_WIDTH, 4),
            "warzone-raid-outcome-comparison-v3" => (2 * (RAID_GROUNDED_WIDTH + RAID_RELATION_WIDTH), 1),
            "warzone-raid-outcome-comparison-v4" => (2 * (RAID_GROUNDED_WIDTH + RAID_RELATION_WIDTH + RAID_CONTACT_TRACE_FIELDS), 1),
            _ => return Err("Unknown raid outcome model format".into()),
        };
        let valid = |w: &f64| w.is_finite() && w.abs() <= 1_000.;
        let relation_channels = match model.features() {
            RaidOutcomeFeatures::Relational | RaidOutcomeFeatures::ContactTrace => RAID_RELATION_CHANNELS,
            _ => 0,
        };
        if !(1..=192).contains(&model.hidden.len())
            || model.output_bias.len() != outputs
            || !model.output_bias.iter().all(valid)
            || model.relations.len() != relation_channels
            || model.relations.iter().any(|neuron| !neuron.weights.iter().chain([&neuron.bias]).all(valid))
            || model.hidden.iter().any(|neuron| {
                neuron.weights.len() != inputs || neuron.output.len() != outputs
                    || !neuron.weights.iter().chain(&neuron.output).chain([&neuron.bias]).all(valid)
            })
        {
            return Err("Invalid raid outcome model".into());
        }
        Ok(model)
    }

    fn comparative(&self) -> bool {
        self.output_bias.len() == 1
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
        let (entities, trace) = rest.split_at(RAID_RELATION_GROUPS * RAID_RELATION_SLOTS * RAID_RELATION_FIELDS);
        let mut encoded = global.to_vec();
        for group in entities.chunks_exact(RAID_RELATION_SLOTS * RAID_RELATION_FIELDS) {
            let mut max = [0f32; RAID_RELATION_CHANNELS];
            let mut sum = [0f32; RAID_RELATION_CHANNELS];
            let mut count = 0;
            for entity in group.chunks_exact(RAID_RELATION_FIELDS).filter(|row| row[0] > 0.) {
                count += 1;
                for (i, neuron) in self.relations.iter().enumerate() {
                    let value = neuron.weights.iter().zip(entity)
                        .fold(neuron.bias, |total, (w, &x)| total + w * f64::from(x)).max(0.) as f32;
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
            let activation = neuron.weights.iter().zip(inputs.clone())
                .fold(neuron.bias, |sum, (w, &x)| sum + w * f64::from(x)).max(0.);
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
        mass.into_iter().zip(payouts).map(|(p, honor)| p * honor).sum::<f64>()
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
    let anchor = headquarters.or_else(|| raiders.first().map(|&i| &before.units[i]))
        .map_or([0, 0], Unit::cell);
    let origin = actor.map_or(anchor, |i| before.units[i].cell());
    let destination = actor.map_or(anchor, |i| after.units[i].cell());
    let objectives = before.units.iter().enumerate().filter_map(|(i, unit)| {
        (unit.hp > 0 && !unit.damaged && unit.player_target() && crate::pvp::eligible(unit))
            .then_some(i)
    }).collect();
    for mut group in [raiders, guards, objectives] {
        group.retain(|&i| Some(i) != actor);
        group.sort_by_key(|&i| {
            let unit = &before.units[i];
            let new_gap = unit.distance_from(destination);
            let old_gap = unit.distance_from(origin);
            let covers_actor = unit.attack > 0 && old_gap.min(new_gap) <= unit.range();
            (Some(i) != target && unit.id != 1000, !covers_actor,
             new_gap.min(old_gap), new_gap, unit.cell())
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
                1., f32::from(Some(i) == target), f32::from(unit.id == 1000),
                f32::from(unit.kind != "unit"), f32::from(unit.heavy),
                f32::from(unit.can_move_and_attack()), f32::from(unit.resists_infantry()),
                hp(unit), hp(next), unit.attack as f32 / 8., attack as f32 / 8., reply as f32 / 8.,
                unit.range() as f32 / 8., unit.speed as f32 / 8., signed(gap),
                signed(unit.distance_from(origin)), signed(x - destination[0]), signed(y - destination[1]),
                headquarters.map_or(0., |hq| signed(next.distance_to(hq))),
                headquarters.map_or(0., |hq| unit.damage_to(hq) as f32 / 8.),
                f32::from(next.hp > 0 && unit.attack > 0 && gap <= unit.distance),
                f32::from(next.hp > 0 && unit.attack > 0 && gap <= unit.range()),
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
        config, &game.board, game.side, RaidOption::new(0, RaidIntent::Search), edge, &game.memory,
    )?;
    features.extend(progress);
    if schema != RaidOutcomeFeatures::Compact {
        let context = ReplyPolicyContext::new(config, &position, true);
        let mut after = game.board.clone();
        self_play_apply(config, &mut after, game.side, edge.action)?;
        let mut fields = [0.; RAID_GROUNDED_FIELDS];
        context.after_action_features(&position, &after, &mut fields);
        features.extend(fields);
        if matches!(schema, RaidOutcomeFeatures::Relational | RaidOutcomeFeatures::ContactTrace) {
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
        let contact = |edge: &SelfPlayEdge| matches!(
            edge.action, SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
        );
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
            edges.iter().enumerate()
                .filter(|(index, edge)| !included.contains(index) && (!counterattack || contact(edge)))
                .max_by(|(_, a), (_, b)| a.visits.cmp(&b.visits).then(a.prior.total_cmp(&b.prior)))
                .map(|(index, _)| index)
        };
        let mut indices = vec![chosen];
        if baseline != chosen {
            indices.push(baseline);
        }
        if !contact(&edges[chosen]) && let Some(index) = best_of(&indices, true) {
            indices.push(index);
        }
        if indices.len() < 3 && let Some(index) = best_of(&indices, false) {
            indices.push(index);
        }
        if indices.len() < 2 {
            return Ok(());
        }
        let options = indices.into_iter().map(|index| {
            let edge = &edges[index];
            Ok((edge.action, raid_outcome_features(config, game, edge, self.schema)?))
        }).collect::<Result<Vec<_>, String>>()?;
        self.sampled[slot] = true;
        self.forks.push(RaidOutcomeFork { game: game.clone(), stage, options });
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
            && self.parent.get(game.plies).is_some_and(|step| step.action != action)
        {
            self.first = Some(RaidRegressionTurn { game: game.clone(), action });
        }
        if game.side == SelfPlaySide::Defence && self.before_extra_star.is_none() {
            if self.recent.len() == 2 {
                self.recent.pop_front();
            }
            self.recent.push_back(RaidRegressionTurn { game: game.clone(), action });
        }
    }

    fn after_action(&mut self, game: &RaidGame) {
        if game.side == SelfPlaySide::Defence && self.before_extra_star.is_none()
            && game.board.pvp_score().is_some_and(|score| score.stars > self.parent_stars)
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

struct RaidMatch<'a> {
    config: &'a Config,
    value: &'a LabSelfPlayValue,
    policy: &'a LabSelfPlayPolicy,
    budget: usize,
    limit: usize,
    pilots: [RaidPilot<'a>; 2],
    measure_defence: bool,
    force_defence: Option<(usize, SelfPlayAction)>,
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
            prior: value.pvp_probabilities(c, board, side).ok_or("Missing PvP Value head")?,
            actions: root.edges.iter().map(|edge| {
                context.with_features(&position, edge.action, <[f32]>::to_vec)
            }).collect(),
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
}

#[derive(Default)]
struct RaidObservers<'a, 'b> {
    samples: Option<(&'a mut Vec<RaidPlanFork>, usize)>,
    teacher: Option<&'a mut RaidTeacher>,
    trace: Option<&'a mut Vec<RaidDecisionTrace>>,
    regression: Option<&'a mut RaidRegressionCapture<'b>>,
    outcomes: Option<&'a mut RaidOutcomeCollection>,
    contact_features: Option<&'a mut RaidContactFeatureProbe>,
    contact_anchor: Option<&'a RaidMatchedFork>,
    distillation: Option<&'a mut Vec<Value>>,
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
            let edge = edges.iter().find(|edge| edge.action == *action)
                .ok_or_else(|| format!("Archived contact move is unavailable on ply {}", self.ply))?;
            self.features.push(raid_outcome_features(config, game, edge, RaidOutcomeFeatures::ContactTrace)?);
        }
        if self.review {
            let (value, course) = review;
            let current = edges[selected].action;
            let available = raid_payable_after_reply(config, game, current)?;
            for index in raid_continuation_options(edges, selected, baseline) {
                let edge = &edges[index];
                let gate = raid_contact_gate(config, game, current, edge.action, available,
                    (LabRaidOutcomeStrategy::GuardedExchangePolicy, value, course))?;
                let features = raid_outcome_features(config, game, edge, RaidOutcomeFeatures::ContactTrace)?;
                self.offered.push(RaidContactOffer { action: edge.action, gate, features });
            }
        }
        Ok(())
    }
}

fn raid_continuation_options(edges: &[SelfPlayEdge], chosen: usize, search_choice: usize) -> Vec<usize> {
    let rank = |i: usize, j: usize| {
        edges[i].visits.cmp(&edges[j].visits).then(edges[i].prior.total_cmp(&edges[j].prior))
    };
    let mut alternatives = Vec::new();
    if search_choice != chosen {
        alternatives.push(search_choice);
    }
    let counterfire = (0..edges.len()).filter(|&i| i != chosen && !alternatives.contains(&i))
        .filter(|&i| matches!(edges[i].action, SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }))
        .max_by(|&a, &b| rank(a, b));
    if let Some(i) = counterfire {
        alternatives.push(i);
    }
    if alternatives.len() < 2
        && let Some(i) = (0..edges.len()).filter(|&i| i != chosen && edges[i].visits > 0 && !alternatives.contains(&i))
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
    stats.checks == 0 && game.plies >= 5 && chosen != baseline
        && edges.iter().any(|edge| matches!(edge.action, SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }))
}

fn raid_settlement_gain(current: &[RaidPayout], alternative: &[RaidPayout]) -> Option<i128> {
    let pairs = current.iter().zip(alternative);
    if current.len() != alternative.len() || pairs.clone().any(|(a, b)| b.honor > a.honor) {
        return None;
    }
    Some(pairs.map(|(a, b)| i128::from(a.honor) - i128::from(b.honor)).sum())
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
    let terms = game.board.pvp_honor_terms(config).ok_or("Missing contact payout terms")?;
    let mut ranked = Vec::new();
    for (number, index) in choices.enumerate() {
        let edge = &edges[index];
        let Some(branch) = fork.branches.iter().find(|branch| branch.action == edge.action) else { continue };
        if number == 0 && branch.action != fork.branches[0].action {
            return Err("The first move of the cached contact has changed".into());
        }
        if branch.payouts.len() != 2 || branch.payouts.iter().any(|payout| {
            terms.get(payout.stars as usize) != Some(&payout.honor)
        }) || branch.features != raid_outcome_features(config, game, edge, RaidOutcomeFeatures::Relational)? {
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
        if let Some(gain) = raid_settlement_gain(reference, &branch.payouts) && gain > best.0 {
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
    stats.matched_fork = Some(RaidMatchedFork { selected: Some(branch.action), ..fork.clone() });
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
    if raid_payable_after_reply(config, game, proposed)? > available {
        return Ok(RaidContactGate::PayableStar);
    }
    match (strategy, proposed) {
        (LabRaidOutcomeStrategy::GuardedContactPolicy | LabRaidOutcomeStrategy::GuardedExchangePolicy
            | LabRaidOutcomeStrategy::TacticalPolicy | LabRaidOutcomeStrategy::GuardedTacticalPolicy
            | LabRaidOutcomeStrategy::SelectiveTacticalPolicy
            | LabRaidOutcomeStrategy::PressureTacticalPolicy,
            SelfPlayAction::Charge { .. }) => {
            if !raid_keeps_defence_plan(config, value, game, course, current, proposed,
                RaidPlanSearchMode::Siege { shortlist: false },
            )? {
                return Ok(RaidContactGate::ChargePlan);
            }
        }
        (LabRaidOutcomeStrategy::GuardedExchangePolicy | LabRaidOutcomeStrategy::TacticalPolicy
            | LabRaidOutcomeStrategy::GuardedTacticalPolicy
            | LabRaidOutcomeStrategy::SelectiveTacticalPolicy
            | LabRaidOutcomeStrategy::PressureTacticalPolicy, SelfPlayAction::Shot { .. }) => {
            let loss = raid_immediate_guard_loss(config, &game.board, proposed)?;
            if loss != (false, 0.) && loss > raid_immediate_guard_loss(config, &game.board, current)? {
                return Ok(RaidContactGate::GuardLoss);
            }
        }
        _ => {}
    }
    if strategy.guards_payout()
        && game.board.pvp_score().is_some_and(|score| score.headquarters)
        && (strategy == LabRaidOutcomeStrategy::GuardedTacticalPolicy
            || raid_loses_building_counterfire(config, game, current, proposed)?)
        && !raid_keeps_defence_plan(
            config, value, game, course, current, proposed,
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
    alternatives: Vec<usize>,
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
        if !gain.is_finite() || gain <= best.0 || raid_contact_gate(
            config, game, edges[chosen].action, edges[i].action, available, review,
        )? != RaidContactGate::Allowed {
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
        self.play_resumed(game, RaidResume::default(), RaidObservers {
            samples, teacher, trace, regression, outcomes, ..Default::default()
        })
    }

    fn play_resumed(
        &self,
        mut game: RaidGame,
        RaidResume { mut subtree, mut defence_course }: RaidResume,
        RaidObservers { mut samples, mut teacher, mut trace, mut regression, mut outcomes, mut contact_features, contact_anchor, mut distillation }: RaidObservers<'_, '_>,
    ) -> Result<RaidGameResult, String> {
        let c = self.config;
        let mut rng = SelfPlayRng(0);
        let mut sampled = [false; 2];
        let mut planning_decisions = 0;
        let mut plan_overrides = 0;
        let mut siege_proposals = 0;
        let mut siege_overrides = 0;
        let mut defence_micros = Vec::new();
        let mut deep_search = RaidDeepStats::default();
        let mut continuation_search = RaidContinuationStats::default();
        let mut last_endgame = None;
        let stop = loop {
            let count = game
                .history
                .entry(self_play_position(&game.board, game.side))
                .or_default();
            *count = count.saturating_add(1);
            if let Some(stop) = RaidStop::at(&game.board, game.plies, self.limit, *count) {
                break stop;
            }
            let revisited = *count >= 2;
            let mut plans = Vec::new();
            let role = usize::from(game.side == SelfPlaySide::Defence);
            let pilot = self.pilots[role].at_ply(game.plies);
            if role == 1
                && let Some(samples) = distillation.as_deref_mut()
                && (game.plies <= 5 || game.plies % 8 == 3)
            {
                let policy = archive_plan_policy(c, game.clone(), (self.value, self.policy), defence_course)?;
                if !policy.is_null() {
                    samples.push(json!({"ply": game.plies + 1, "policy": policy}));
                }
            }
            let decision_started = (self.measure_defence && role == 1).then(std::time::Instant::now);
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
            if matches!(pilot, RaidPilot::GreedyRoutes | RaidPilot::GreedyArchivedAttack(_)) {
                let mut root = SelfPlayNode::default();
                root.expand(c, &game.board, game.side);
                if let RaidPilot::GreedyArchivedAttack(archived) = pilot {
                    let priors = archived.archived_reply_priors(c, &game.board, &root.edges);
                    for (edge, prior) in root.edges.iter_mut().zip(priors) {
                        edge.prior = prior;
                    }
                }
                let baseline = raid_best_edge(&root.edges, |_| true).ok_or("Missing attack action")?;
                let chosen = if matches!(pilot, RaidPilot::GreedyRoutes) || revisited {
                    game.memory.attack.choose(c, &game.board, &root.edges, baseline)?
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
            let reply_model = if let RaidPilot::OpponentAware(policy) = pilot { Some(policy) } else { None };
            let budget = match pilot {
                RaidPilot::ArchivedAttack(_) => self.budget.div_ceil(2),
                RaidPilot::Budgeted(simulations, _) => simulations,
                _ => self.budget,
            };
            let mut baseline = if budget == 0 {
                raid_best_edge(&root.edges, |_| true).ok_or("Missing defence action")?
            } else {
                raid_search_with_reply(
                    c,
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
                    c, &game.board, game.side, &mut root, &mut game.history,
                    (model, reply_model), teacher.depth - budget,
                )?;
                teacher.record(c, &game, (model, policy), &root, baseline, deep)?;
                baseline = deep;
            }
            let options = match pilot {
                RaidPilot::ArchivedAttack(_) if revisited => Some(raid_commitment_options(
                    c, &game.board, &root.edges, baseline, &mut game.memory.attack, revisited,
                )?),
                RaidPilot::Committed(_) => Some(raid_commitment_options(
                    c,
                    &game.board,
                    &root.edges,
                    baseline,
                    &mut game.memory.attack,
                    revisited,
                )?),
                RaidPilot::Learned(_) | RaidPilot::Reference(_, _)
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
                    model.raid_plan_head.as_ref().is_some_and(|head| head.defence_commitment),
                )?),
                RaidPilot::DefencePlan => Some(raid_defence_options(
                    c, &game.board, &root.edges, baseline, &mut game.memory, true,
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
                        let index = raid_plan_policy_choice(c, &game, &root.edges, baseline, &mut defence_course, policy)?;
                        plan_overrides += usize::from(index != baseline);
                        index
                    }
                    RaidPilot::PlanSearch | RaidPilot::AdaptivePlanSearch | RaidPilot::SiegePlanSearch { .. }
                    | RaidPilot::SiegeExperiment(_) | RaidPilot::OutcomeRanker(_, _)
                    | RaidPilot::EndgameTeacher(_) | RaidPilot::ContactTeacher(..) => {
                        planning_decisions += 1;
                        let deep = matches!(pilot, RaidPilot::SiegeExperiment(RaidSiegeExperiment::Deep));
                        let mut choice = raid_plan_choice(
                            c, model, &game, &root.edges, baseline, &mut defence_course,
                            RaidPlanOptions {
                              mode: match pilot {
                                RaidPilot::AdaptivePlanSearch => RaidPlanSearchMode::Adaptive,
                                RaidPilot::SiegePlanSearch { shortlist } => RaidPlanSearchMode::Siege { shortlist },
                                RaidPilot::SiegeExperiment(RaidSiegeExperiment::Deep) => RaidPlanSearchMode::Siege { shortlist: false },
                                RaidPilot::SiegeExperiment(experiment) => RaidPlanSearchMode::SiegeExperiment(experiment),
                                RaidPilot::OutcomeRanker(_, _) => RaidPlanSearchMode::Siege { shortlist: false },
                                RaidPilot::EndgameTeacher(_) | RaidPilot::ContactTeacher(..) =>
                                    RaidPlanSearchMode::Siege { shortlist: false },
                                _ => RaidPlanSearchMode::Fixed,
                              },
                              outcome_ranker: match pilot {
                                RaidPilot::OutcomeRanker(model, strategy)
                                    if !strategy.contact_only() => Some((model, strategy)),
                                _ => None,
                              },
                              trace: trace.is_some().then_some(&mut plans),
                            },
                        )?;
                        if deep {
                            let next = raid_deep_choice(
                                c, model, &game, &root.edges, baseline, choice.edge, defence_course, &mut deep_search,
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
                                    &game, &root.edges,
                                    RaidContinuationRequest {
                                        chosen: choice.edge, opponent,
                                        alternatives: raid_continuation_options(&root.edges, choice.edge, baseline),
                                        limit: (game.plies + 25).min(self.limit),
                                        replay: RaidContinuationReplay::Fast,
                                        record_tactics: false,
                                    }, &mut continuation_search,
                                )?;
                                if next != choice.edge {
                                    defence_course = None;
                                    choice.edge = next;
                                }
                            }
                        }
                        if let RaidPilot::ContactTeacher(opponent, depth) = pilot {
                            let late = matches!(depth, RaidTeacherDepth::AnchoredTactics(..)) && continuation_search.checks == 1;
                            let alternatives = if raid_contact_probe(&game, &root.edges, choice.edge, baseline, &continuation_search) {
                                raid_continuation_options(&root.edges, choice.edge, baseline)
                            } else if late {
                                raid_late_teacher_options(c, &game.board, &root.edges, choice.edge)?
                            } else if matches!(depth, RaidTeacherDepth::MatchedTactics) && continuation_search.checks == 1 {
                                raid_tactical_window(c, &game.board, &root.edges, choice.edge)?
                                    .map_or_else(Vec::new, |alternative| raid_continuation_options(&root.edges, choice.edge, alternative))
                            } else {
                                Vec::new()
                            };
                            if !alternatives.is_empty() {
                                let cached = contact_anchor.filter(|_| !late && continuation_search.checks == 0);
                                let next = if let Some(fork) = cached {
                                    let slot = match self.pilots[0] {
                                        RaidPilot::Routes => Some(0),
                                        RaidPilot::ArchivedAttack(_) => Some(1),
                                        _ => None,
                                    };
                                    let choices = std::iter::once(choice.edge).chain(alternatives);
                                    raid_reuse_contact_anchor(c, &game, &root.edges, choices, fork, slot, &mut continuation_search)?
                                } else { self.verify_continuation(
                                    &game, &root.edges,
                                    RaidContinuationRequest {
                                        chosen: choice.edge, alternatives, opponent, limit: self.limit,
                                        replay: match depth {
                                            RaidTeacherDepth::Fast => RaidContinuationReplay::Fast,
                                            _ => RaidContinuationReplay::Matched {
                                                course: defence_course,
                                                extra_attacker: match depth {
                                                    RaidTeacherDepth::MatchedPool(value, policy) => Some(RaidPilot::Reference(value, policy)),
                                                    RaidTeacherDepth::AnchoredTactics(value, policy) if late => Some(RaidPilot::Reference(value, policy)),
                                                    _ => None,
                                                },
                                            },
                                        },
                                        record_tactics: late,
                                    }, &mut continuation_search,
                                )? };
                                if next != choice.edge {
                                    defence_course = None;
                                    choice.edge = next;
                                }
                            }
                        }
                        if let RaidPilot::OutcomeRanker(ranker, strategy) = pilot && strategy.contact_only() {
                            let first = raid_contact_probe(&game, &root.edges, choice.edge, baseline, &continuation_search);
                            let mut alternatives = if strategy.tactical() {
                                if first {
                                    continuation_search.checks += 1;
                                    Vec::new()
                                } else if continuation_search.checks == 1 {
                                    let mut alternatives = raid_late_teacher_options(c, &game.board, &root.edges, choice.edge)?;
                                    if strategy.guards_payout()
                                        && let Some(index) = raid_late_payout_option(
                                            c, &game, &root.edges, [choice.edge, baseline], defence_course, &alternatives,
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
                            let pressure = strategy == LabRaidOutcomeStrategy::PressureTacticalPolicy
                                && !continuation_search.pressure_checked;
                            if pressure
                                && let Some(index) = raid_building_pressure_option(
                                    c, &game, &root.edges, choice.edge, &alternatives,
                                )?
                            {
                                alternatives.push(index);
                                continuation_search.pressure_checked = true;
                            }
                            if !alternatives.is_empty() {
                                let review = (strategy, model, defence_course.unwrap_or(DefenceCourse::Tactical));
                                let next = raid_contact_choice(c, &game, &root.edges, choice.edge, alternatives, ranker, review)?;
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
                            probe.capture(c, &game, &root.edges, [choice.edge, baseline],
                                (model, defence_course.unwrap_or(DefenceCourse::Tactical)))?;
                        }
                        plan_overrides += usize::from(choice.edge != baseline);
                        if let Some(proposed) = choice.shortlist {
                            siege_proposals += 1;
                            siege_overrides += usize::from(proposed == choice.edge);
                        }
                        choice.edge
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
            let option = if let Some((ply, action)) = self.force_defence
                && game.side == SelfPlaySide::Defence && game.plies == ply
            {
                let edge = root.edges.iter().position(|edge| edge.action == action)
                    .ok_or("Forced defender action is not legal at the recorded ply")?;
                if edge == option.edge {
                    option
                } else {
                    defence_course = None;
                    options.iter().flatten().find(|candidate| candidate.edge == edge).copied()
                        .unwrap_or_else(|| RaidOption::new(edge, RaidIntent::Search))
                }
            } else {
                option
            };
            let chosen = option.edge;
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
                    headquarters_hp: lab_headquarters(&game.board).map(|hq| hq.hp),
                    stars: game.board.pvp_score().ok_or("Missing raid score")?.stars,
                    plans,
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
        let payout = raid_official_payout(c, &game.board);
        if self.force_defence.is_none()
            && let Some(expected) = continuation_search.matched_honor
            && payout.map(|payout| payout.honor) != Some(expected)
        {
            return Err(format!("Matched continuation predicted honor {expected}, got {}",
                payout.map_or_else(|| "an unsettled raid".into(), |payout| payout.honor.to_string())));
        }
        Ok(RaidGameResult {
            termination: stop,
            payout,
            available_payout: raid_available_payout(c, &game.board, game.side),
            current_stars: game.board.pvp_score().ok_or("Missing raid score")?.stars,
            plies: game.plies,
            planning_decisions,
            plan_overrides,
            siege_proposals,
            siege_overrides,
            defence_micros,
            deep_search: (deep_search.calls > 0).then_some(deep_search),
            opening_probe: self.opening_probe.then(|| raid_prefix_features(c, &game)),
            continuation_search: (continuation_search.checks > 0 || continuation_search.pressure_checked)
                .then_some(continuation_search),
        })
    }

    fn verify_continuation(
        &self,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
        request: RaidContinuationRequest<'_>,
        stats: &mut RaidContinuationStats,
    ) -> Result<usize, String> {
        let RaidContinuationRequest { chosen, alternatives, opponent, limit, replay, record_tactics } = request;
        if alternatives.is_empty() {
            return Ok(chosen);
        }
        stats.checks += 1;
        let reference = RaidPilot::SiegePlanSearch { shortlist: false };
        let matched = matches!(replay, RaidContinuationReplay::Matched { .. });
        let extra = match replay {
            RaidContinuationReplay::Matched { extra_attacker, .. } => extra_attacker,
            RaidContinuationReplay::Fast => None,
        };
        let mut replay = |index: usize| -> Result<Option<Vec<RaidPayout>>, String> {
            let mut start = game.clone();
            start.apply(self.config, edges[index].action)?;
            let mut settlement = Vec::with_capacity(2 + usize::from(extra.is_some()));
            for attack in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)].into_iter().chain(extra) {
                let runner = RaidMatch {
                    config: self.config, value: self.value, policy: self.policy,
                    budget: if matched { self.budget } else { 48 }, limit,
                    pilots: [attack, reference], measure_defence: false,
                    force_defence: None, opening_probe: false,
                };
                stats.rollouts += 1;
                let resume = if let RaidContinuationReplay::Matched { course, .. } = replay {
                    let mut subtree = match &edges[index].transition {
                        Some(SelfPlayTransition::Position(child))
                            if self.value.teacher_worker.is_none()
                                && attack.models((self.value, self.policy)).0.teacher_worker.is_none() => child.node.clone(),
                        _ => SelfPlayNode::default(),
                    };
                    subtree.reset_search();
                    RaidResume { subtree, defence_course: if index == chosen { course } else { None } }
                } else {
                    RaidResume::default()
                };
                let Some(payout) = runner.play_resumed(start.clone(), resume, RaidObservers::default())?.payout else {
                    return Ok(None);
                };
                settlement.push(payout);
            }
            Ok(Some(settlement))
        };
        let Some(current) = replay(chosen)? else {
            return Ok(chosen);
        };
        let matched_slot = if matched {
            match self.pilots[0] {
                RaidPilot::Routes => Some(0),
                RaidPilot::ArchivedAttack(_) => Some(1),
                _ => None,
            }
        } else {
            None
        };
        if self.force_defence.is_none()
            && let (Some(slot), Some(expected)) = (matched_slot, stats.matched_honor)
            && current[slot].honor != expected
        {
            return Err(format!("Original continuation changed from {expected} to {} on ply {}",
                current[slot].honor, game.plies + 1));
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
            if let Some(gain) = raid_settlement_gain(&labelled[0].1, &tested) && gain > largest_gain {
                largest_gain = gain;
                winner = index;
            }
            labelled.push((index, tested));
        }
        stats.compared += compared;
        stats.replacements += usize::from(winner != chosen);
        if matched {
            stats.matched_honor = matched_slot.and_then(|slot| labelled.iter()
                .find(|(i, _)| *i == winner).map(|(_, payout)| payout[slot].honor));
            if (stats.checks == 1 || record_tactics) && labelled.len() > 1 {
                let branches = labelled.into_iter().map(|(index, payouts)| {
                    let edge = &edges[index];
                    let features = raid_outcome_features(self.config, game, edge, RaidOutcomeFeatures::Relational)?;
                    Ok(RaidMatchedBranch { action: edge.action, features, payouts })
                }).collect::<Result<Vec<_>, String>>()?;
                let fork = Some(RaidMatchedFork { ply: game.plies + 1, selected: Some(edges[winner].action), branches });
                if record_tactics {
                    stats.tactical_fork = fork;
                } else {
                    stats.matched_fork = fork;
                }
            }
        }
        Ok(winner)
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
            .map(|payout| raid_normalized_honor(c, &game.board, payout.honor) * game.side.sign());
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
        config,
        value: models.0,
        policy: models.1,
        budget: rollout,
        limit: game.plies + horizon + 1,
        pilots,
        measure_defence: false,
        force_defence: None,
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
    raid_search_continue(config, board, side, root, history, (value, reply_policy), budget)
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
    for _ in 0..budget {
        root.search(board, side, SELF_PLAY_DEPTH, &mut search)?;
    }
    let choice = root.select(false, &mut SelfPlayRng(0));
    Ok(self_play_tempo_choice(
        config,
        side,
        root,
        choice,
        Some(value),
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
            let mut shift = || (rng.uniform() * f64::from(2 * self.radius + 1)) as i32 - self.radius;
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
        stress_attacker: Option<(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy)>,
    },
    OnPolicyTeacher {
        opponent: &'a LabSelfPlayPolicy,
        job: LabRaidTeacherJob,
    },
    PlanDistillation { opponent: &'a LabSelfPlayPolicy, student: &'a LabRaidOutcomeModel },
    PatternTeacher { opponent: &'a LabSelfPlayPolicy, depth: usize },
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
    let payoff = |payout: RaidPayout| raid_normalized_honor(config, board, payout.honor);
    let settled = raid_official_payout(config, board);
    let withdrawal = raid_available_payout(config, board, game.side);
    let (own, guards) = self_play_sides(board, SelfPlaySide::Attack);
    let health = |side: &[usize]| {
        side.iter().map(|&i| f64::from(board.units[i].hp) / 32.).sum::<f64>()
    };
    let remaining = |unit: &Unit| f64::from(unit.hp.max(0)) / f64::from(unit.hp_max.max(1));
    let headquarters = lab_headquarters(board);
    let buildings = board.units.iter().filter(|unit| crate::pvp::eligible(unit));
    let structure_health = buildings.map(remaining).sum::<f64>() / score.total.max(1) as f64;
    let progress = pvp_withdrawal_features(board);
    vec![
        f64::from(settled.is_some()), settled.map_or(0., payoff),
        f64::from(withdrawal.is_some()), withdrawal.map_or(0., payoff),
        f64::from(score.stars) / 3.,
        score.destroyed as f64 / score.total.max(1) as f64,
        headquarters.map_or(0., remaining),
        structure_health,
        own.len() as f64 / 12., guards.len() as f64 / 12.,
        health(&own), health(&guards),
        progress[3], progress[4], progress[5],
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
    let parent = runner.play_with_teacher(start.clone(), None, None, Some(&mut parent_trace), None, None)?;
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
        start.clone(), None, None, handoff.then_some(&mut candidate_trace), Some(&mut capture), None,
    )?;
    let first_divergence = capture.first.as_ref().map(|turn| turn.game.plies + 1);
    let mut forks = Vec::new();
    let before_star = capture.before_extra_star.into_iter().flatten();
    for (first, turn) in capture.first.into_iter().map(|turn| (true, turn))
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
                runner.config, board, SelfPlaySide::Defence, Default::default(),
                Some(runner.policy), false, &mut rng,
            );
            let mut history = turn.game.history.clone();
            let index = raid_search_root(
                runner.config, board, SelfPlaySide::Defence, &mut root, &mut history,
                runner.value, runner.budget,
            )?;
            root.edges[index].action
        };
        if alternative == turn.action {
            continue;
        }
        let position = SelfPlayPolicyPosition::new(board, SelfPlaySide::Defence);
        let context = PolicyInputContext::new(&runner.policy.format, runner.config, &position);
        let actions = [turn.action, alternative];
        let features = actions.map(|action| {
            context.with_features(&position, action, <[f32]>::to_vec)
        });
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
        audit_raid_handoff(runner, start, candidate, &parent, &learned, &candidate_trace)?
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
        runner.pilots[1] = RaidPilot::CandidatePrefix { turns: cut, models: candidate };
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
    runner.pilots[1] = RaidPilot::CandidatePrefix { turns: rescued, models: candidate };
    let early = runner.play_with_teacher(start.clone(), None, None, None, Some(&mut capture), None)?;
    if early.payout.is_none_or(|payout| payout.honor > target.honor) {
        return Err("The policy handoff could not reproduce its settled payout".into());
    }
    let Some(turn) = capture.first.filter(|turn| {
        turn.game.side == SelfPlaySide::Defence && turn.game.plies / 2 == rescued
    }) else {
        return Ok(None);
    };
    let late = late.as_ref().unwrap_or(learned);
    let old_action = candidate_trace[turn.game.plies].action;
    let actions = [old_action, turn.action];
    let position = SelfPlayPolicyPosition::new(&turn.game.board, SelfPlaySide::Defence);
    let context = PolicyInputContext::new(&runner.policy.format, runner.config, &position);
    let features = actions.map(|action| {
        context.with_features(&position, action, <[f32]>::to_vec)
    });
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
}

fn audit_raid_tournament<'a>(
    runner: &mut RaidMatch<'a>,
    start: &RaidGame,
    attacker: RaidPilot<'a>,
    reference: RaidPilot<'a>,
    candidate: RaidPilot<'a>,
) -> Result<Value, String> {
    // The native garrison consumes its action directly. These interventions
    // require controllers that expose the chosen legal action to the replay.
    if matches!(reference, RaidPilot::Garrison) || matches!(candidate, RaidPilot::Garrison) {
        return Err("A one-move audit needs two search defenders".into());
    }
    runner.measure_defence = false;
    runner.pilots = [attacker, reference];
    let mut trace = Vec::new();
    let parent = runner.play_with_teacher(start.clone(), None, None, Some(&mut trace), None, None)?;

    let mut capture = RaidRegressionCapture {
        parent: &trace,
        parent_stars: parent.payout.map_or(u32::MAX, |payout| payout.stars),
        first: None,
        recent: VecDeque::new(),
        before_extra_star: None,
    };
    runner.pilots[1] = candidate;
    let observed = runner.play_with_teacher(start.clone(), None, None, None, Some(&mut capture), None)?;
    let first = capture.first.as_ref().map(|turn| turn.game.plies);
    let mut forks = Vec::new();
    if parent.payout.zip(observed.payout).is_some_and(|(a, b)| a.honor < b.honor) {
        // Check the first changed move and up to two moves just before the
        // attacker gained the extra star. Replay the original trajectory and
        // substitute exactly one legal decision instead of patching the board.
        for turn in capture.first.into_iter().chain(capture.before_extra_star.into_iter().flatten()) {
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
                if let Some(count) = position.history.get_mut(&self_play_position(&position.board, position.side)) {
                    *count = count.saturating_sub(1);
                }
                let mut reply = Vec::new();
                let limit = runner.limit;
                runner.limit = ply + 1;
                runner.pilots[1] = reference;
                let step = runner.play_with_teacher(position, None, None, Some(&mut reply), None, None);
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
            let result = {
                let mut observed_trace = Vec::new();
                runner.force_defence = Some((ply, alternative));
                let result = runner.play_with_teacher(
                    start.clone(), None, None, Some(&mut observed_trace), None, None,
                );
                runner.force_defence = None;
                if observed_trace.get(ply).is_none_or(|step| step.action != alternative) {
                    return Err(format!("One-move replay did not apply the replacement at ply {}", ply + 1));
                }
                result?
            };
            forks.push(json!({
                "ply": ply + 1,
                "position": turn.game.board,
                "original": turn.action,
                "replacement": alternative,
                "settlement": result,
            }));
        }
    }
    Ok(json!({
        "reference": parent,
        "candidate": observed,
        "first_divergence": first.map(|ply| ply + 1),
        "forks": forks,
    }))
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
        && (depth <= budget || models.0.pvp_head.is_none()
            || models.0.pvp_objective_head.is_some() || opponent.format != ARCHIVED_ATTACK_POLICY)
    {
        return Err("Pattern teacher needs a deeper budget, a base PvP Value, and an archived attacker".into());
    }
    if let LabRaidControllerMode::PatternMatch { opponent, .. }
    | LabRaidControllerMode::PlanSearch { opponent, .. }
    | LabRaidControllerMode::PlanDistillation { opponent, .. }
    | LabRaidControllerMode::DefenceTournament { opponent, .. } = mode
        && opponent.format != ARCHIVED_ATTACK_POLICY
    {
        return Err("Pattern match needs an archived attacker".into());
    }
    if matches!(mode, LabRaidControllerMode::PlanDistillation { student, .. }
        if student.format != "warzone-raid-plan-policy-v1")
    {
        return Err("Distillation needs a plan policy checkpoint".into());
    }
    if matches!(mode, LabRaidControllerMode::OnPolicyTeacher { opponent, .. }
        if opponent.format != ARCHIVED_ATTACK_POLICY)
    {
        return Err("The outcome teacher needs a policy trained on archived attacks".into());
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
    let entrants = if let LabRaidControllerMode::DefenceTournament { entrants, opponent, .. } = mode {
        if entrants.is_empty() {
            return Err("A defence tournament needs at least one entrant".into());
        }
        let mut pilots = BTreeMap::new();
        for &(name, defender) in entrants {
            let pilot = match defender {
                LabRaidDefender::Rules => RaidPilot::Garrison,
                LabRaidDefender::Search => RaidPilot::Search,
                LabRaidDefender::Budgeted(simulations, policy) => {
                    if simulations > 96
                        || policy.is_some_and(|model| model.format != "warzone-raid-plan-policy-v1")
                    {
                        return Err("Expected up to 96 simulations and a plan policy checkpoint".into());
                    }
                    RaidPilot::Budgeted(simulations, policy)
                }
                LabRaidDefender::Plan(plan) => RaidPilot::for_plan(plan, models.0)?,
                LabRaidDefender::OutcomeRanker(model, strategy) => {
                    if model.format == "warzone-raid-plan-policy-v1" {
                        return Err("A plan policy needs the budgeted defender".into());
                    }
                    if model.features() == RaidOutcomeFeatures::ContactTrace && !strategy.contact_only() {
                        return Err("The contact trace model requires a contact strategy".into());
                    }
                    if model.comparative()
                        && !strategy.contact_only()
                        && !matches!(strategy, LabRaidOutcomeStrategy::Rerank | LabRaidOutcomeStrategy::VerifyProposal)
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
                LabRaidDefender::ContactTeacher => RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::Fast),
                LabRaidDefender::MatchedTeacher => RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::Matched),
                LabRaidDefender::MatchedTactics => RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::MatchedTactics),
                LabRaidDefender::MatchedPool(value, policy) => RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::MatchedPool(value, policy)),
                LabRaidDefender::AnchoredTactics(value, policy) => RaidPilot::ContactTeacher(opponent, RaidTeacherDepth::AnchoredTactics(value, policy)),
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
        config
            .missions
            .insert(position.mission.clone(), mission.into());
        let mut game = RaidGame {
            board: position,
            side: SelfPlaySide::Attack,
            plies: 0,
            history: BTreeMap::new(),
            memory: RaidPlanMemory::default(),
        };
        let mut runner = RaidMatch {
            config: &config,
            value: models.0,
            policy: models.1,
            budget,
            limit,
            pilots: [RaidPilot::Routes, RaidPilot::Search],
            measure_defence: matches!(mode, LabRaidControllerMode::DefenceTournament { .. } | LabRaidControllerMode::PlanSearch {
                search_mode: RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::Deep), ..
            }),
            force_defence: None,
            opening_probe: matches!(mode, LabRaidControllerMode::DefenceTournament { opening_probe: true, .. }),
        };
        let row = if matches!(mode, LabRaidControllerMode::OpeningFeatures) {
            json!({"raid": raid, "features": raid_opening_features(&config, &game.board)})
        } else if let LabRaidControllerMode::PatternTeacher { opponent, depth } = mode {
            let pattern: RaidPattern = serde_json::from_str(&line).map_err(|error| error.to_string())?;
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
            let outcome = runner.play_with_teacher(game, None, Some(&mut teacher), None, None, None)?;
            json!({
                "raid": raid, "base": pattern.base, "seed": pattern.seed,
                "opponent": runner.pilots[0].label(), "deployment": deployment,
                "game": outcome, "positions": teacher.positions,
            })
        } else if let LabRaidControllerMode::PlanDistillation { opponent, student } = mode {
            #[derive(Deserialize)]
            struct Layout { base: usize }
            let Layout { base } = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            let mut games = BTreeMap::new();
            for attack in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                for (name, defender) in [
                    ("siege", RaidPilot::SiegePlanSearch { shortlist: false }),
                    ("student", RaidPilot::Budgeted(24, Some(student))),
                ] {
                    runner.pilots = [attack, defender];
                    let mut samples = Vec::new();
                    let result = runner.play_resumed(game.clone(), RaidResume::default(), RaidObservers {
                        distillation: Some(&mut samples), ..Default::default()
                    })?;
                    games.insert(format!("{}-{name}", attack.label()), json!({
                        "outcome": result, "samples": samples,
                    }));
                }
            }
            json!({"raid": raid, "base": base, "distillation": games})
        } else if let LabRaidControllerMode::OnPolicyTeacher { opponent, job: LabRaidTeacherJob::ContactFeatures } = mode {
            #[derive(Deserialize)]
            struct Request {
                contact: BTreeMap<String, RaidContactFeatureProbe>,
            }
            let Request { mut contact } = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            let mut games = BTreeMap::new();
            for attack in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                let Some(mut probe) = contact.remove(attack.label()) else { continue };
                if probe.ply == 0 || probe.ply > limit || !(2..=3).contains(&probe.actions.len()) {
                    return Err(format!("Invalid feature probe in raid {raid}"));
                }
                runner.pilots = [attack, RaidPilot::SiegePlanSearch { shortlist: false }];
                runner.limit = probe.ply;
                runner.play_resumed(game.clone(), RaidResume::default(), RaidObservers {
                    contact_features: Some(&mut probe), ..Default::default()
                })?;
                if probe.features.len() != probe.actions.len() {
                    return Err(format!("Did not reach contact on ply {} of raid {raid}", probe.ply));
                }
                games.insert(attack.label(), json!({"ply": probe.ply, "actions": probe.actions,
                    "features": probe.features, "offered": probe.offered}));
            }
            if !contact.is_empty() || games.is_empty() {
                return Err(format!("Unknown or missing observing attacker in raid {raid}"));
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
                return Err("Supply the teacher's attacker and sampled plies for each cross-check".into());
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
                let mut collector = RaidOutcomeCollection { seed: raid, schema, ..Default::default() };
                let original = runner.play_with_teacher(
                    game.clone(), None, None, None, None, Some(&mut collector),
                )?;
                let continuation = if cross_check { attacks[1 - index] } else { attack };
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
                        branches.push(json!({"action": action, "features": features, "outcome": outcome}));
                    }
                    forks.push(json!({"ply": ply, "stage": fork.stage, "branches": branches}));
                }
                if requested.is_some_and(|plies| plies.len() != forks.len()) {
                    return Err(format!("Cross-check failed to reproduce the sampled plies of raid {raid}"));
                }
                games.insert(attack.label(), json!({
                    "original": original, "forks": forks, "continuation": continuation.label(),
                }));
            }
            if restricted && games.len() != probe.verify_plies.len() {
                return Err("Unknown observing attacker in cross-check".into());
            }
            json!({"raid": raid, "teacher": games})
        } else if let LabRaidControllerMode::DefenceTournament { opponent, stress_attacker, .. } = mode {
            #[derive(Deserialize)]
            struct Options {
                #[serde(default)]
                audit: Option<RaidTournamentAudit>,
                #[serde(default)]
                contact_anchors: BTreeMap<String, RaidMatchedFork>,
            }
            let options: Options = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            if let Some(request) = options.audit {
                let attacker = match request.attacker.as_str() {
                    "routes" => RaidPilot::Routes,
                    "archived_attack" => RaidPilot::ArchivedAttack(opponent),
                    "stress_attack" => {
                        let (value, policy) = stress_attacker.ok_or("Missing stress attacker models")?;
                        RaidPilot::Reference(value, policy)
                    }
                    name => return Err(format!("Unknown audit attacker {name:?}")),
                };
                let defender = |name: &str| {
                    entrants.get(name).copied().ok_or_else(|| format!("Unknown audit defender {name:?}"))
                };
                let audit = audit_raid_tournament(
                    &mut runner, &game, attacker, defender(&request.reference)?, defender(&request.candidate)?,
                )?;
                writeln!(output, "{}", json!({"raid": raid, "audit": audit})).map_err(io)?;
                continue;
            }
            let mut games = BTreeMap::new();
            let standard = [
                ("routes", RaidPilot::Routes),
                ("archived_attack", RaidPilot::ArchivedAttack(opponent)),
            ];
            let extra = stress_attacker.map(|(value, policy)| ("stress_attack", RaidPilot::Reference(value, policy)));
            let attacks = extra.as_ref().map_or(standard.as_slice(), std::slice::from_ref);
            let mut pilots: Vec<_> = entrants.iter().collect();
            pilots.sort_by_key(|(_, pilot)| matches!(pilot, RaidPilot::ContactTeacher(_, RaidTeacherDepth::AnchoredTactics(..))));
            for &(label, attack) in attacks {
                let mut outcomes = BTreeMap::new();
                let mut reference_anchor = None;
                for &(&name, &defence) in &pilots {
                    runner.pilots = [attack, defence];
                    let contact_anchor = match defence {
                        RaidPilot::ContactTeacher(_, RaidTeacherDepth::AnchoredTactics(..)) => {
                            options.contact_anchors.get(label).or(reference_anchor.as_ref())
                        }
                        _ => None,
                    };
                    let result = runner.play_resumed(game.clone(), RaidResume::default(), RaidObservers {
                        contact_anchor, ..Default::default()
                    })?;
                    if matches!(defence, RaidPilot::ContactTeacher(_, RaidTeacherDepth::Matched)) {
                        reference_anchor = result.continuation_search.as_ref().and_then(|stats| stats.matched_fork.clone());
                    }
                    outcomes.insert(name, result);
                }
                games.insert(label, outcomes);
            }
            json!({"raid": raid, "opponents": games})
        } else if let LabRaidControllerMode::PlanSearch { opponent, include_parent, search_mode, trace } = mode {
            let variant = RaidPilot::for_plan(search_mode, models.0)?;
            if trace {
                let mut lines = serde_json::Map::new();
                let pilots = if matches!(search_mode, RaidPlanSearchMode::Siege { shortlist: true } | RaidPlanSearchMode::SiegeExperiment(_)) {
                    &[RaidPilot::SiegePlanSearch { shortlist: false }, variant][..]
                } else {
                    &[RaidPilot::Search, RaidPilot::PlanSearch, variant][..]
                };
                for &pilot in pilots {
                    runner.pilots = [RaidPilot::Routes, pilot];
                    let mut decisions = Vec::new();
                    let outcome = runner.play_with_teacher(game.clone(), None, None, Some(&mut decisions), None, None)?;
                    lines.insert(pilot.label().into(), json!({"outcome": outcome, "decisions": decisions}));
                }
                writeln!(output, "{}", json!({"raid": raid, "trace": lines})).map_err(io)?;
                continue;
            }
            let mut matches = serde_json::Map::new();
            for attacker in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                let control = match search_mode {
                    RaidPlanSearchMode::Siege { shortlist: true } | RaidPlanSearchMode::SiegeExperiment(_) => {
                        RaidPilot::SiegePlanSearch { shortlist: false }
                    }
                    RaidPlanSearchMode::Siege { shortlist: false } => RaidPilot::PlanSearch,
                    _ => RaidPilot::Search,
                };
                runner.pilots = [attacker, control];
                let started = std::time::Instant::now();
                let parent = include_parent.then(|| runner.play(game.clone(), None)).transpose()?;
                let control_millis = include_parent.then(|| started.elapsed().as_millis());
                runner.pilots[1] = variant;
                let started = std::time::Instant::now();
                let candidate = runner.play(game.clone(), None)?;
                matches.insert(attacker.label().into(), json!({
                    "parent": parent,
                    "candidate": candidate,
                    "control_millis": control_millis,
                    "elapsed_millis": started.elapsed().as_millis(),
                }));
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
                    matches.insert(attacker.label().into(), audit_raid_pattern(&mut runner, &game, attacker, candidate, handoff)?);
                    continue;
                }
                runner.pilots = [attacker, RaidPilot::Search];
                let parent = include_parent.then(|| runner.play(game.clone(), None)).transpose()?;
                runner.pilots[1] = RaidPilot::Reference(candidate.0, candidate.1);
                let learned = runner.play(game.clone(), None)?;
                matches.insert(attacker.label().into(), json!({"parent": parent, "candidate": learned}));
            }
            json!({"raid": raid, "matches": matches})
        } else if let LabRaidControllerMode::OpponentLeague {
            opponent: archive_policy,
            include_forecast,
        } = mode
        {
            if archive_policy.format != ARCHIVED_ATTACK_POLICY {
                return Err("The opponent league needs a policy trained on archived attacks".into());
            }
            let mut games = serde_json::Map::new();
            for (name, attack) in [("routes", RaidPilot::Routes), ("archived", RaidPilot::ArchivedAttack(archive_policy))] {
                let mut control = serde_json::Map::new();
                for (name, defence) in [("rules", RaidPilot::Garrison), ("puct", RaidPilot::Search)]
                    .into_iter()
                    .chain(include_forecast.then_some(("opponent_aware", RaidPilot::OpponentAware(archive_policy))))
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
