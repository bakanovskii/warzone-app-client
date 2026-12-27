// The native PvP pilot uses the arena's compact plan policy and PUCT budget.
use sha2::{Digest, Sha256};

mod history_afterstate;
mod spatial_choice;
mod spatial_guard;

type RaidPositionKey = [u8; 16];

fn raid_position_key(position: &SelfPlayPosition) -> RaidPositionKey {
    let mut sha = Sha256::new();
    sha.update([u8::from(position.0 == SelfPlaySide::Defence)]);
    for unit in &position.1 {
        for value in unit {
            sha.update(value.to_le_bytes());
        }
    }
    sha.finalize()[..16].try_into().unwrap()
}

const SIEGE_SIMULATIONS: usize = 24;
const SIEGE_GUARD_SIMULATIONS: usize = 96;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RaidBoardHeads {
    Value,
    Policy,
    Both,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RaidLabCoursePhase {
    Deployment,
    Contact,
    FirstStar,
    FourthReply,
    ObjectiveApproach,
    RoutePressure,
}

impl RaidLabCoursePhase {
    fn mask(self) -> u8 {
        1 << (self as u8)
    }

    fn reached(self, config: &Config, game: &RaidGame, energy: i32, contact: bool) -> bool {
        let board = &game.board;
        match self {
            Self::Deployment => energy == 1,
            Self::Contact => contact,
            Self::FirstStar => board.pvp_score().is_some_and(|score| score.stars > 0),
            Self::FourthReply => energy == 4,
            Self::ObjectiveApproach => {
                energy >= 3
                    && board.pvp_score().is_some_and(|score| score.stars == 0)
                    && raid_objective_in_reach(board, &raid_objective_targets(board))
            }
            Self::RoutePressure => {
                matches!(energy, 4 | 8 | 12)
                    && board.pvp_score().is_some_and(|score| score.stars == 0)
                    && !raid_payout_approach_routes(config, game).is_empty()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum RaidLabCourseIntent {
    HoldObjectives,
    Intercept,
    Exchange,
    ScreenRoutes,
    GuardScreenRoutes,
    ResumeSearch,
    FocusFire,
    GuardFocus,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RaidLabCourse {
    phase: RaidLabCoursePhase,
    intent: RaidLabCourseIntent,
    replies: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    temporal: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct RaidLabCourseState {
    entry: RaidPositionKey,
    energy: i32,
    features: Vec<f64>,
    replies: u8,
    changed: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_plan: Option<RaidLabCourse>,
}

#[derive(Clone, Debug, Serialize)]
struct RaidPressureSample {
    energy: i32,
    entry: RaidPositionKey,
    phases: Vec<RaidLabCoursePhase>,
    features: Vec<f64>,
}

fn raid_course_features(
    config: &Config,
    game: &RaidGame,
    history: Option<&RaidVisiblePressure>,
) -> Vec<f64> {
    let mut features = raid_prefix_features(config, game);
    features.extend(raid_opening_features(config, &game.board));
    if let Some(history) = history {
        history.extend(&mut features);
    }
    features
}

#[derive(Clone, Copy, Debug, Default)]
enum RaidBuildingGuardRefinement {
    #[default]
    Direct,
    Exchange,
    Search,
}

#[derive(Clone, Copy, Debug, Default)]
enum RaidAnalyticalPlan {
    #[default]
    Compact,
    Always,
    Contact,
    Pressure,
}

#[derive(Clone, Copy, Debug, Default)]
enum RaidSearchUtility {
    #[default]
    Honor,
    DistinctStars,
    DistinctAfterStar,
    HonorTieBreak,
    ExpectedStarsPuct,
    CoveredStarsPuct,
    PreventThreePuct,
    Stars,
}

impl RaidSearchUtility {
    fn evaluation(self, terms: Option<[i64; 4]>, stars: u32) -> RaidEvaluationTerms {
        let tied = terms.is_some_and(|terms| terms[1..].windows(2).any(|pair| pair[0] >= pair[1]));
        match self {
            Self::DistinctStars if tied => RaidEvaluationTerms::Stars,
            Self::DistinctAfterStar if tied && stars > 0 => RaidEvaluationTerms::Stars,
            Self::HonorTieBreak if tied => RaidEvaluationTerms::HonorThenStars,
            Self::Stars => RaidEvaluationTerms::Stars,
            Self::ExpectedStarsPuct | Self::CoveredStarsPuct => RaidEvaluationTerms::ExpectedStars,
            Self::PreventThreePuct => RaidEvaluationTerms::PreventThree,
            _ => RaidEvaluationTerms::Honor,
        }
    }

    fn plays_search_choice(self) -> bool {
        matches!(
            self,
            Self::ExpectedStarsPuct | Self::CoveredStarsPuct | Self::PreventThreePuct
        )
    }
}

#[derive(Debug)]
enum RaidAfterstateValue {
    Standard(Box<LabSelfPlayValue>),
    History(Box<history_afterstate::HistoryValue>),
}

fn raid_afterstate_inputs(config: &Config, after: &Battle, encoder: &LabSelfPlayValue) -> Vec<f64> {
    let side = SelfPlaySide::Attack;
    let mut x = self_play_reply_value_inputs(after, side, encoder);
    x.extend(raid_objective_inputs(config, after, side));
    x
}

#[derive(Debug)]
struct RaidAfterstate {
    value: RaidAfterstateValue,
    margin: f64,
    timing: RaidAfterstateTiming,
}

#[derive(Clone, Copy, Debug)]
enum RaidAfterstateTiming {
    Always,
    Reply(u16),
    Window {
        first: u16,
        last: u16,
        max_changes: u8,
        min_gap: u16,
        unlock: [u16; 8],
    },
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidWindowProgress {
    changes: u8,
    last_reply: u16,
}

impl RaidAfterstate {
    fn active(&self, energy: i32) -> bool {
        match self.timing {
            RaidAfterstateTiming::Always => true,
            RaidAfterstateTiming::Reply(reply) => energy == i32::from(reply),
            RaidAfterstateTiming::Window { first, last, .. } => {
                (i32::from(first)..=i32::from(last)).contains(&energy)
            }
        }
    }

    fn ready(&self, energy: i32, memory: &SiegeMemory) -> bool {
        if !self.active(energy) {
            return false;
        }
        let RaidAfterstateTiming::Window {
            max_changes,
            min_gap,
            unlock,
            ..
        } = self.timing
        else {
            return true;
        };
        let used = memory.lab_history_progress.map_or(0, |p| p.changes);
        !memory.lab_history_window_used
            && used < max_changes
            && energy >= i32::from(unlock[usize::from(used)])
            && memory
                .lab_history_progress
                .is_none_or(|p| energy >= i32::from(p.last_reply) + i32::from(min_gap))
    }

    fn is_window(&self) -> bool {
        matches!(self.timing, RaidAfterstateTiming::Window { .. })
    }

    fn tracks_history(&self, energy: i32, used: bool) -> bool {
        if !matches!(self.value, RaidAfterstateValue::History(_)) {
            return false;
        }
        match self.timing {
            RaidAfterstateTiming::Always => false,
            RaidAfterstateTiming::Reply(reply) => energy <= i32::from(reply),
            RaidAfterstateTiming::Window { last, .. } => !used && energy <= i32::from(last),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RaidPlanSampling {
    verify_counterplay: bool,
    stock_trajectory: bool,
    objective_labels: Option<RaidObjectiveGuard>,
    exchange_labels: bool,
}

#[derive(Clone, Copy, Debug)]
enum RaidRootPrior {
    Sum,
    Peak,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RaidRuleNomination {
    Search,
    Course,
}

fn raid_rule_nomination(
    config: &Config,
    board: &Battle,
    hits: &[(usize, usize)],
) -> Option<SelfPlayAction> {
    let own = board.own();
    if own.is_empty() {
        return None;
    }
    let collisions = board.collisions(config);
    let mut planner = Planner::new(board, &collisions, own);
    planner.player_hits.extend_from_slice(hits);
    match planner.choose()?.plan {
        Plan::Move(actor, route) => route
            .last()
            .copied()
            .map(|cell| SelfPlayAction::Move { actor, cell }),
        Plan::Attack(actor, target, Some(route)) => {
            route.last().copied().map(|cell| SelfPlayAction::Charge {
                actor,
                target,
                cell,
            })
        }
        Plan::Attack(actor, target, None) => Some(SelfPlayAction::Shot { actor, target }),
    }
}

include!("lab/plan_hierarchy.rs");

struct RaidRootGroup {
    edges: Vec<usize>,
    prior: f64,
    member_mass: f64,
    visits: usize,
    total: f64,
}

struct RaidGroupedRoot {
    groups: Vec<RaidRootGroup>,
}

impl RaidGroupedRoot {
    fn new(root: &SelfPlayNode, mode: RaidRootPrior) -> Self {
        let mut actions = BTreeMap::<_, Vec<usize>>::new();
        for (index, edge) in root.edges.iter().enumerate() {
            let group = match edge.action {
                SelfPlayAction::Move { actor, .. } => (0, actor, 0),
                SelfPlayAction::Shot { target, .. } => (1, target, 0),
                SelfPlayAction::Charge { actor, target, .. } => (2, actor, target),
                SelfPlayAction::Hold => (3, 0, 0),
                SelfPlayAction::Finish => (4, 0, 0),
            };
            actions.entry(group).or_default().push(index);
        }
        let mut groups: Vec<_> = actions
            .into_values()
            .map(|edges| {
                let member_mass: f64 = edges.iter().map(|&i| root.edges[i].prior).sum();
                let prior = match mode {
                    RaidRootPrior::Sum => member_mass,
                    RaidRootPrior::Peak => edges
                        .iter()
                        .map(|&i| root.edges[i].prior)
                        .fold(0., f64::max),
                };
                RaidRootGroup {
                    edges,
                    prior,
                    member_mass,
                    visits: 0,
                    total: 0.,
                }
            })
            .collect();
        let mass: f64 = groups.iter().map(|group| group.prior).sum();
        for group in &mut groups {
            group.prior /= mass.max(f64::MIN_POSITIVE);
        }
        Self { groups }
    }

    fn search(
        &mut self,
        root: &mut SelfPlayNode,
        board: &Battle,
        search: &mut SelfPlaySearch<'_>,
    ) -> Result<(), String> {
        let eligible = |edge: &SelfPlayEdge| root.solved.is_some() || edge.solved != Some(-1);
        let unvisited = root.total / root.visits.max(1) as f64 - 0.05;
        let scale = (2. * (root.visits + 1) as f64).sqrt();
        let group = self
            .groups
            .iter_mut()
            .filter(|group| group.edges.iter().any(|&i| eligible(&root.edges[i])))
            .max_by(|a, b| {
                let score = |group: &RaidRootGroup| {
                    let visits = group.visits;
                    let value = if visits == 0 {
                        unvisited
                    } else {
                        group.total / visits as f64
                    };
                    value + scale * group.prior / (1 + visits) as f64
                };
                score(a).total_cmp(&score(b))
            })
            .ok_or("Grouped defence needs a legal action")?;
        let scale =
            (2. * (group.visits + 1) as f64).sqrt() / group.member_mass.max(f64::MIN_POSITIVE);
        let unvisited = if group.visits == 0 {
            unvisited
        } else {
            group.total / group.visits as f64 - 0.05
        };
        let within_group = |edge: &SelfPlayEdge| {
            let value = if edge.visits == 0 {
                unvisited
            } else {
                edge.average()
            };
            value + edge.prior * scale / (1 + edge.visits) as f64
        };
        let index = group
            .edges
            .iter()
            .copied()
            .filter(|&i| eligible(&root.edges[i]))
            .max_by(|&a, &b| within_group(&root.edges[a]).total_cmp(&within_group(&root.edges[b])))
            .expect("A selected group has an eligible action");
        // The root is chosen in two steps. Deeper turns use the ordinary PUCT tree.
        let value = root.visit(index, board, SelfPlaySide::Defence, SELF_PLAY_DEPTH, search)?;
        group.visits += 1;
        group.total -= value;
        Ok(())
    }

    fn select(&self, root: &SelfPlayNode) -> usize {
        if root.solved == Some(1)
            && let Some(index) = root.proven_win()
        {
            return index;
        }
        self.groups
            .iter()
            .filter(|group| group.visits > 0)
            .filter_map(|group| {
                let best = group
                    .edges
                    .iter()
                    .copied()
                    .filter(|&i| root.solved.is_some() || root.edges[i].solved != Some(-1))
                    .max_by(|&a, &b| root.edges[a].compare(&root.edges[b]))?;
                Some((group, best))
            })
            .max_by(|(a, _), (b, _)| {
                a.visits
                    .cmp(&b.visits)
                    .then((a.total / a.visits as f64).total_cmp(&(b.total / b.visits as f64)))
            })
            .map_or_else(
                || root.select(false, &mut SelfPlayRng(0)),
                |(_, index)| index,
            )
    }
}

/// Native defence experiment. Exploration is sampled once per position, not
/// once per visit or per worker. The planner does not replace the survivor.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RaidGumbelRoot {
    k: usize,
    seed: u64,
    noise: f64,
}

impl RaidGumbelRoot {
    // Spend complete, equal sweeps before each elimination. With a tiny
    // residual or in the last round, give extra visits in current rank order.
    fn stage(remaining: usize, active: usize) -> usize {
        if active <= 2 || remaining < active {
            return remaining;
        }
        let rounds = (active - 1).ilog2() as usize + 1;
        active * (remaining / active / rounds).max(1)
    }

    fn search(
        self,
        root: &mut SelfPlayNode,
        board: &Battle,
        budget: usize,
        search: &mut SelfPlaySearch<'_>,
        capture_format: Option<&str>,
    ) -> Result<(usize, Option<Box<serde_json::Value>>), String> {
        let side = SelfPlaySide::Defence;
        let legal = root.edges.len();
        let k = self.k.min(legal).min(budget);
        if k == 0 || root.visits != 0 {
            return Err("Gumbel needs a fresh nonempty root and a positive budget".into());
        }
        let key = raid_position_key(&self_play_position(board, side));
        let mut rng = SelfPlayRng(self.seed ^ u64::from_le_bytes(key[..8].try_into().unwrap()));
        let noise: Vec<_> = (0..legal)
            .map(|_| -self.noise * (-rng.uniform().ln()).ln())
            .collect();
        let rank = |indices: &mut [usize], logits: &[f64]| {
            indices.sort_unstable_by(|&a, &b| {
                (logits[b] + noise[b])
                    .total_cmp(&(logits[a] + noise[a]))
                    .then(a.cmp(&b))
            });
        };
        let mut active: Vec<_> = (0..legal).collect();
        let mut logits: Vec<_> = root
            .edges
            .iter()
            .map(|e| e.prior.max(f64::MIN_POSITIVE).ln())
            .collect();
        rank(&mut active, &logits);
        active.truncate(k);
        // Keep the ordinary planner's proven last-unit kill. Such a position
        // is not a choice to distill and has a single visited command.
        let forced = pvp_last_raider_kill(search.config, board)?
            .and_then(|action| root.edges.iter().position(|e| e.action == action));
        if let Some(index) = forced {
            active.clear();
            active.push(index);
        }
        let initial = capture_format.map(|format| (format, active.clone()));
        let raw = side.sign() * self_play_estimate(search.config, board, side, search.value);
        let mut remaining = budget;
        while remaining != 0 {
            let count = Self::stage(remaining, active.len());
            for &index in active.iter().cycle().take(count) {
                root.visit(index, board, side, search.depth_limit, search)?;
            }
            remaining -= count;
            logits.clear();
            logits.extend(
                root.gumbel_logits(raw)
                    .map(|score| score.max(f64::MIN_POSITIVE.ln())),
            );
            rank(&mut active, &logits);
            active.truncate(active.len().div_ceil(2));
        }
        let selected = active[0];
        let trace = initial.map(|(format, ids)| {
            let position = SelfPlayPolicyPosition::new(board, side);
            let context = PolicyInputContext::new(format, search.config, &position);
            let edges: Vec<_> = ids.iter().map(|&i| &root.edges[i]).collect();
            let inputs: Vec<_> = edges
                .iter()
                .map(|e| context.with_features(&position, e.action, <[f32]>::to_vec))
                .collect();
            // The teacher distribution excludes exploration noise and is
            // conditional on the visited subset, not the entire legal set.
            let scores: Vec<_> = ids.iter().map(|&i| logits[i]).collect();
            let max = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let mut target: Vec<_> = scores.iter().map(|s| (s - max).exp()).collect();
            let sum = target.iter().sum::<f64>();
            for p in &mut target {
                *p /= sum;
            }
            Box::new(json!({
                "budget":budget, "legal":legal, "forced":forced.is_some(),
                "selected_index":ids.iter().position(|&i| i == selected).unwrap(),
                "actions":edges.iter().map(|e| e.action).collect::<Vec<_>>(),
                "source_indices":ids, "inputs":inputs,
                "visits":edges.iter().map(|e| e.visits).collect::<Vec<_>>(),
                "priors":edges.iter().map(|e| e.prior).collect::<Vec<_>>(),
                "q":edges.iter().map(|e| e.average()).collect::<Vec<_>>(),
                "logits":scores, "noise":ids.iter().map(|&i| noise[i]).collect::<Vec<_>>(),
                "target":target,
            }))
        });
        Ok((selected, trace))
    }
}

/// Opt-in, lab-only search settings. A missing object retains the serving path.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RaidSearchRepair {
    coverage: usize,
    verify: usize,
    finish_floor: bool,
    deep_policy: bool,
    history: bool,
}

impl RaidSearchRepair {
    fn validate(self, budget: usize) -> Result<(), String> {
        if self.verify == 1
            || self.verify > 8
            || self.coverage > 32
            || self.coverage.max(1) + 3 * self.verify > budget
        {
            return Err("Search repair needs coverage 0–32 and 0 or 2–8 verification visits fitting the root budget".into());
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct RaidSiegeModel {
    search_checkpoint: [u8; 32],
    grouped_root: Option<RaidRootPrior>,
    rule_nomination: Option<RaidRuleNomination>,
    value: LabSelfPlayValue,
    policy: LabSelfPlayPolicy,
    plans: LabRaidOutcomeModel,
    hq_override: Option<RaidHqOverride>,
    early_override: Option<RaidHqOverride>,
    guard_building_plan: Option<RaidBuildingGuardScope>,
    building_guard_refinement: RaidBuildingGuardRefinement,
    search_simulations: usize,
    lab_plan_hierarchy: Option<RaidPlanHierarchy>,
    lab_plan_reply_visits: usize,
    lab_reply_forecast: Option<RaidReplyForecast>,
    lab_early_teacher_replies: Option<u16>,
    lab_resolved_history: bool,
    lab_search_repair: Option<RaidSearchRepair>,
    lab_gumbel_root: Option<RaidGumbelRoot>,
    lab_afterstates: Vec<RaidAfterstate>,
    lab_spatial_choice: Option<spatial_choice::SpatialChoice>,
    opening_guard: Option<spatial_guard::Policy>,
    lab_plan_reply_policy: Option<LabSelfPlayPolicy>,
    contact_simulations: Option<usize>,
    analytical_plan: RaidAnalyticalPlan,
    compact_opening_replies: u16,
    pressure_opening_replies: Option<u16>,
    nominate_compact_plan: bool,
    lab_sampling: Option<RaidPlanSampling>,
    lab_board_samples: bool,
    lab_board_root_policy: bool,
    lab_course: Option<RaidLabCourse>,
    lab_course_selector: Option<RaidCourseSelector>,
    lab_paired_teacher: Option<RaidLabPairedTeacher>,
    lab_capture_pressure: bool,
    lab_reply_router: Option<RaidReplyRouter>,
    lab_course_schedule: Vec<RaidLabCourse>,
    trace_analytical_plan: bool,
    deployment_attacker_reply_simulations: Option<usize>,
    objective_guard: Option<RaidObjectiveGuard>,
    tactical_exchange: Option<RaidTacticalExchange>,
    tactical_ranker: Option<RaidTacticalRanker>,
    analytical_replies: RaidPlanSearchMode,
    objective_risk: Option<RaidObjectiveRisk>,
    objective_prior: Option<(RaidObjectiveRisk, bool)>,
    search_utility: RaidSearchUtility,
}

#[derive(Debug)]
struct RaidLabPairedTeacher {
    teacher: std::sync::Arc<RaidSiegeModel>,
    gate: RaidLabPairedTeacherGate,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidLabPairedTeacherGate {
    opening_replies: u8,
    handoff_replies: Option<u8>,
    comparison: RaidHqOverride,
}

#[derive(Debug, Deserialize)]
struct RaidHqOverride {
    hidden: Vec<RaidOutcomeNeuron>,
    output_bias: f64,
    threshold: f64,
    #[serde(default)]
    scope: RaidOverrideScope,
    #[serde(default)]
    course_replies: Option<u8>,
    #[serde(default)]
    protect_buildings: bool,
    #[serde(default)]
    reset_opening_course: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RaidOverrideScope {
    #[default]
    Perimeter,
    Shortlist,
    Tactical,
    EarlyPressure,
    AnalyticalCounterplay,
    #[serde(skip)]
    ApproachProbe,
    #[serde(skip)]
    FirstPercentageStar,
    #[serde(skip)]
    PercentagePressure,
    #[serde(skip)]
    ArchivedPlans,
    #[serde(skip)]
    ArchivedCoverage,
    #[serde(skip)]
    CompactRollouts,
    PrecontactPlans,
    PrecontactRouteContext,
}

impl RaidOverrideScope {
    fn precontact(self) -> bool {
        matches!(self, Self::PrecontactPlans | Self::PrecontactRouteContext)
    }

    fn single_review(self) -> bool {
        matches!(self, Self::Tactical | Self::EarlyPressure) || self.precontact()
    }
}

impl RaidHqOverride {
    fn valid(&self) -> bool {
        let valid = |x: &f64| x.is_finite() && x.abs() <= 1000.;
        let context_fields = if matches!(
            self.scope,
            RaidOverrideScope::PrecontactRouteContext | RaidOverrideScope::EarlyPressure
        ) {
            RAID_OPENING_ROUTE_FIELDS
        } else {
            0
        };
        valid(&self.threshold)
            && valid(&self.output_bias)
            && (!self.reset_opening_course || self.scope.precontact())
            && self
                .course_replies
                .is_none_or(|replies| replies <= 2 && self.scope == RaidOverrideScope::Shortlist)
            && (1..=64).contains(&self.hidden.len())
            && self.hidden.iter().all(|n| {
                n.weights.len() == 2 * (RAID_PLAN_POLICY_FIELDS + context_fields)
                    && n.output.len() == 1
                    && n.weights
                        .iter()
                        .chain(&n.output)
                        .chain([&n.bias])
                        .all(valid)
            })
    }

    fn score(&self, inputs: &[f32]) -> f64 {
        self.hidden.iter().fold(self.output_bias, |score, n| {
            let activation = n
                .weights
                .iter()
                .zip(inputs)
                .fold(n.bias, |sum, (w, &value)| sum + w * f64::from(value));
            score + activation.max(0.) * n.output[0]
        })
    }
}

impl RaidSiegeModel {
    /// Frozen G15 defender. Replays use the same compact plan and weights.
    pub fn g15_171226() -> Result<Self, String> {
        Self::from_checkpoints(
            include_bytes!("../../../../server/models/siege-g15-171226/value.json"),
            include_bytes!("../../../../server/models/siege-g15-171226/policy.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/plan.json"),
        )
    }

    /// G15 with a frozen graph policy on the first four defence roots.
    pub fn spatial_g15_v1() -> Result<Self, String> {
        const WEIGHTS: &[u8] =
            include_bytes!("../../../../server/models/siege-spatial-g15-v1/policy.json");
        let hash = Sha256::digest(WEIGHTS);
        if format!("{hash:x}") != "a073cb521de57b70523b6e42e5548f9abc51acb019f16ce37f0744e9dd8fe395"
        {
            return Err("Spatial defence checkpoint mismatch".into());
        }
        let mut model = Self::g15_171226()?;
        model.opening_guard = Some(spatial_guard::Policy::load(WEIGHTS)?);
        let mut digest = Sha256::new();
        digest.update(model.search_checkpoint);
        digest.update(b"siege-spatial-g15-v1");
        digest.update(hash);
        model.search_checkpoint = digest.finalize().into();
        Ok(model)
    }

    /// Frozen second-generation self-play weights with the compact Mini plan.
    pub fn g2_131226() -> Result<Self, String> {
        Self::from_checkpoints(
            include_bytes!("../../../../server/models/siege-g2-131226/value.json"),
            include_bytes!("../../../../server/models/siege-g2-131226/policy.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/plan.json"),
        )
    }

    /// Frozen PvP defender shared by live turns and replay verification.
    pub fn mix_v4_131226() -> Result<Self, String> {
        let mut model = Self::from_checkpoints(
            include_bytes!("../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/plan.json"),
        )?;
        model.use_lab_analytical_plan(Some("pressure"))?;
        model.use_lab_budgeted_history_window(
            include_bytes!("../../../../server/models/siege-mix-v4-131226/value.json"),
            2,
            96,
            0.1,
            3,
            1,
        )?;
        model.set_lab_history_unlocks(&[2, 25, 49])?;
        model.set_lab_history_win_bonus(6.)?;
        model.set_lab_history_extra_actions(12)?;
        model.set_lab_search_budget(24, Some(96))?;
        Ok(model)
    }

    pub fn from_checkpoints(value: &[u8], policy: &[u8], plans: &[u8]) -> Result<Self, String> {
        let mut checkpoint = Sha256::new();
        checkpoint.update(Sha256::digest(value));
        checkpoint.update(Sha256::digest(policy));
        let search_checkpoint = checkpoint.finalize().into();
        let value = LabSelfPlayValue::from_bytes(value)?;
        let policy = LabSelfPlayPolicy::from_bytes(policy)?;
        let spec: Value = serde_json::from_slice(plans).map_err(|error| error.to_string())?;
        let (plans, hq_override) = if spec["format"] == "warzone-raid-plan-hq-override-v1" {
            let base = serde_json::to_vec(&spec["base"]).map_err(|error| error.to_string())?;
            let policy = LabRaidOutcomeModel::from_bytes(&base)?;
            let overlay: RaidHqOverride = serde_json::from_value(spec["override"].clone())
                .map_err(|error| error.to_string())?;
            if policy.format != "warzone-raid-plan-policy-v1" || !overlay.valid() {
                return Err("Invalid headquarters override checkpoint".into());
            }
            (policy, Some(overlay))
        } else {
            (LabRaidOutcomeModel::from_bytes(plans)?, None)
        };
        let early_override = spec
            .get("early_override")
            .map(|overlay| serde_json::from_value::<RaidHqOverride>(overlay.clone()))
            .transpose()
            .map_err(|error| error.to_string())?;
        if early_override.as_ref().is_some_and(|overlay| {
            !overlay.valid()
                || overlay.scope != RaidOverrideScope::EarlyPressure
                || !hq_override
                    .as_ref()
                    .is_some_and(|main| main.scope == RaidOverrideScope::Tactical)
        }) {
            return Err("An early pressure checkpoint requires a tactical fallback".into());
        }
        if value.board_teacher.is_some()
            || value.pvp_head.is_none()
            || !matches!(
                policy.format.as_str(),
                "warzone-self-play-policy-v3" | ENTITY_FINISH_POLICY | ENTITY_CONTEXT_POLICY
            )
            || !plans.is_plan_policy()
        {
            return Err("Expected the native compact siege checkpoints".into());
        }
        Ok(Self {
            search_checkpoint,
            grouped_root: None,
            rule_nomination: None,
            value,
            policy,
            plans,
            hq_override,
            early_override,
            guard_building_plan: None,
            building_guard_refinement: RaidBuildingGuardRefinement::Direct,
            search_simulations: SIEGE_SIMULATIONS,
            lab_plan_hierarchy: None,
            lab_plan_reply_visits: 0,
            lab_reply_forecast: None,
            lab_early_teacher_replies: None,
            lab_resolved_history: false,
            lab_search_repair: None,
            lab_gumbel_root: None,
            lab_afterstates: Vec::new(),
            lab_spatial_choice: None,
            opening_guard: None,
            lab_plan_reply_policy: None,
            contact_simulations: None,
            analytical_plan: RaidAnalyticalPlan::Compact,
            compact_opening_replies: 0,
            pressure_opening_replies: None,
            nominate_compact_plan: false,
            lab_sampling: None,
            lab_board_samples: false,
            lab_board_root_policy: false,
            lab_course: None,
            lab_course_selector: None,
            lab_paired_teacher: None,
            lab_capture_pressure: false,
            lab_reply_router: None,
            lab_course_schedule: Vec::new(),
            trace_analytical_plan: false,
            deployment_attacker_reply_simulations: None,
            objective_guard: None,
            tactical_exchange: None,
            tactical_ranker: None,
            analytical_replies: RaidPlanSearchMode::Siege { shortlist: false },
            objective_risk: None,
            objective_prior: None,
            search_utility: RaidSearchUtility::Honor,
        })
    }

    pub fn use_lab_board_teacher(
        &mut self,
        checkpoint: &Path,
        heads: RaidBoardHeads,
    ) -> Result<(), String> {
        let weights = std::fs::read(checkpoint).map_err(|error| error.to_string())?;
        let mut digest = Sha256::new();
        digest.update(self.search_checkpoint);
        digest.update(Sha256::digest(weights));
        digest.update([match heads {
            RaidBoardHeads::Value => 0,
            RaidBoardHeads::Policy => 1,
            RaidBoardHeads::Both => 2,
        }]);
        self.value.teacher_worker = Some(std::sync::Mutex::new(BoardTeacherWorker::start(
            checkpoint,
        )?));
        self.value.board_teacher_value_only = true;
        self.value.board_teacher_root_policy = matches!(heads, RaidBoardHeads::Policy);
        self.lab_board_root_policy = matches!(heads, RaidBoardHeads::Policy | RaidBoardHeads::Both);
        self.search_checkpoint = digest.finalize().into();
        Ok(())
    }

    pub fn record_lab_board_samples(&mut self) {
        self.lab_board_samples = true;
    }

    pub fn use_lab_defence_course(&mut self, course: RaidLabCourse) -> Result<(), String> {
        if course.replies == 0
            || self.lab_course_selector.is_some()
            || !self.lab_course_schedule.is_empty()
        {
            return Err(
                "A fixed defence course needs a positive duration and no learned selector".into(),
            );
        }
        self.lab_course = Some(course);
        Ok(())
    }

    pub fn use_lab_course_selector(&mut self, weights: &[u8]) -> Result<(), String> {
        if self.lab_course.is_some() || !self.lab_course_schedule.is_empty() {
            return Err("A defence course selector cannot be combined with a fixed course".into());
        }
        self.lab_course_selector = Some(RaidCourseSelector::parse(weights)?);
        Ok(())
    }

    pub fn use_lab_course_schedule(&mut self, schedule: Vec<RaidLabCourse>) -> Result<(), String> {
        let mut phases = 0;
        if self.lab_course.is_some()
            || self.lab_course_selector.is_some()
            || schedule.len() < 2
            || !schedule.iter().all(|plan| {
                let bit = plan.phase.mask();
                let distinct = phases & bit == 0;
                phases |= bit;
                distinct && plan.replies > 0 && !plan.temporal
            })
        {
            return Err("A course schedule needs distinct phases and positive durations".into());
        }
        self.lab_course_schedule = schedule;
        Ok(())
    }

    pub fn record_lab_pressure_history(&mut self) {
        self.lab_capture_pressure = true;
    }

    pub fn use_lab_paired_teacher(
        &mut self,
        mut teacher: std::sync::Arc<RaidSiegeModel>,
        weights: &[u8],
    ) -> Result<(), String> {
        let gate: RaidLabPairedTeacherGate =
            serde_json::from_slice(weights).map_err(|error| error.to_string())?;
        if gate.opening_replies == 0
            || gate.handoff_replies == Some(0)
            || !gate.comparison.valid()
            || gate.comparison.scope != RaidOverrideScope::Tactical
        {
            return Err("The paired teacher needs valid opening comparison weights".into());
        }
        if !matches!(self.analytical_plan, RaidAnalyticalPlan::Compact)
            || self.search_simulations != SIEGE_SIMULATIONS
            || self.hq_override.is_some()
            || self.early_override.is_some()
            || self.lab_course.is_some()
            || self.lab_course_selector.is_some()
            || !self.lab_course_schedule.is_empty()
            || self.lab_sampling.is_some()
            || self.lab_paired_teacher.is_some()
        {
            return Err("The paired teacher requires an unmodified compact defence".into());
        }
        let pressure = std::sync::Arc::get_mut(&mut teacher)
            .ok_or("The pressure teacher is already shared")?;
        pressure.use_lab_analytical_plan(Some("pressure"))?;
        pressure.set_lab_search_budget(SIEGE_SIMULATIONS, Some(96))?;
        self.lab_paired_teacher = Some(RaidLabPairedTeacher { teacher, gate });
        Ok(())
    }

    pub fn use_lab_afterstate(
        &mut self,
        model: LabSelfPlayValue,
        margin: f64,
    ) -> Result<(), String> {
        if !(0. ..=3.).contains(&margin) || model.pvp_head.is_none() {
            return Err(
                "Afterstate scoring needs a four-class value and a star margin in [0,3]".into(),
            );
        }
        if self.lab_afterstates.iter().any(RaidAfterstate::is_window) {
            return Err("Cannot combine an afterstate window with other scorers".into());
        }
        self.lab_afterstates = vec![RaidAfterstate {
            value: RaidAfterstateValue::Standard(Box::new(model)),
            margin,
            timing: RaidAfterstateTiming::Always,
        }];
        Ok(())
    }

    pub fn limit_lab_afterstate_to_reply(&mut self, reply: u16) -> Result<(), String> {
        if reply == 0 {
            return Err("The first defensive reply is numbered one".into());
        }
        let [scorer] = self.lab_afterstates.as_mut_slice() else {
            return Err("An afterstate reply needs one value checkpoint".into());
        };
        if scorer.is_window() {
            return Err("Cannot reschedule an afterstate window".into());
        }
        scorer.timing = RaidAfterstateTiming::Reply(reply);
        Ok(())
    }

    pub fn add_lab_afterstate_reply(
        &mut self,
        reply: u16,
        model: LabSelfPlayValue,
        margin: f64,
    ) -> Result<(), String> {
        if reply == 0
            || self
                .lab_afterstates
                .iter()
                .any(|entry| entry.is_window() || entry.active(i32::from(reply)))
        {
            return Err("Scheduled afterstate replies must be positive and distinct".into());
        }
        if !(0. ..=3.).contains(&margin) || model.pvp_head.is_none() {
            return Err(
                "Afterstate scoring needs a four-class value and a star margin in [0,3]".into(),
            );
        }
        self.lab_afterstates.push(RaidAfterstate {
            value: RaidAfterstateValue::Standard(Box::new(model)),
            margin,
            timing: RaidAfterstateTiming::Reply(reply),
        });
        Ok(())
    }

    pub fn use_lab_reply_forecast(
        &mut self,
        width: usize,
        policy: Option<LabSelfPlayPolicy>,
        margin: f64,
    ) -> Result<(), String> {
        if !(1..=16).contains(&width) || !margin.is_finite() || !(0.0..=2.0).contains(&margin) {
            return Err("Reply forecast requires 1 to 16 replies and a margin in [0, 2]".into());
        }
        if policy
            .as_ref()
            .is_some_and(|p| p.format != ARCHIVED_ATTACK_POLICY)
        {
            return Err("Reply forecast needs an archived attacker policy".into());
        }
        self.lab_reply_forecast = Some(RaidReplyForecast {
            width,
            policy,
            margin,
            counter_width: 0,
        });
        Ok(())
    }

    pub fn use_lab_forecast_counters(&mut self, width: usize) -> Result<(), String> {
        if width > 4 {
            return Err("Forecast counter width must be in [0, 4]".into());
        }
        let forecast = self
            .lab_reply_forecast
            .as_mut()
            .ok_or("Configure a reply forecast first")?;
        forecast.counter_width = width;
        Ok(())
    }

    pub fn verify_lab_plan_replies(
        &mut self,
        visits_per_move: usize,
        reply_policy: Option<LabSelfPlayPolicy>,
    ) -> Result<(), String> {
        if !(1..=256).contains(&visits_per_move) {
            return Err("Plan verification requires 1 to 256 additional visits per move".into());
        }
        if reply_policy
            .as_ref()
            .is_some_and(|policy| policy.format != ARCHIVED_ATTACK_POLICY)
        {
            return Err("Plan verification requires an archived attacker policy".into());
        }
        self.lab_plan_reply_policy = reply_policy;
        self.lab_plan_reply_visits = visits_per_move;
        Ok(())
    }

    pub fn use_lab_early_teacher(&mut self, replies: u16) -> Result<(), String> {
        if !(1..=16).contains(&replies) {
            return Err("The opening teacher needs 1 to 16 defensive replies".into());
        }
        self.lab_early_teacher_replies = Some(replies);
        Ok(())
    }

    pub fn set_lab_search_budget(
        &mut self,
        normal: usize,
        contact: Option<usize>,
    ) -> Result<(), String> {
        if normal == 0 || contact.is_some_and(|budget| budget < normal) {
            return Err(
                "The native search budget must be positive and cannot decrease at contact".into(),
            );
        }
        self.search_simulations = normal;
        self.contact_simulations = contact;
        Ok(())
    }

    pub fn use_lab_analytical_plan(&mut self, gate: Option<&str>) -> Result<(), String> {
        self.analytical_plan = match gate {
            None => RaidAnalyticalPlan::Always,
            Some("contact") => RaidAnalyticalPlan::Contact,
            Some("pressure") => RaidAnalyticalPlan::Pressure,
            Some(name) => return Err(format!("Unknown analytical defence trigger {name:?}")),
        };
        Ok(())
    }

    pub fn delay_lab_analytical_plan(&mut self, replies: u16) -> Result<(), String> {
        if matches!(self.analytical_plan, RaidAnalyticalPlan::Compact) {
            return Err("A compact opening requires an analytical planner".into());
        }
        self.compact_opening_replies = replies;
        Ok(())
    }

    pub fn limit_lab_pressure_opening(&mut self, replies: u16) -> Result<(), String> {
        if !matches!(self.analytical_plan, RaidAnalyticalPlan::Pressure) {
            return Err("A pressure opening requires the pressure planner".into());
        }
        self.pressure_opening_replies = Some(replies);
        Ok(())
    }

    pub fn record_lab_plan_samples(&mut self, verify_counterplay: bool, stock_trajectory: bool) {
        self.lab_sampling = Some(RaidPlanSampling {
            verify_counterplay,
            stock_trajectory,
            objective_labels: None,
            exchange_labels: false,
        });
    }

    pub fn record_lab_objective_labels(&mut self) {
        self.lab_sampling = Some(RaidPlanSampling {
            verify_counterplay: false,
            stock_trajectory: false,
            objective_labels: Some(RaidObjectiveGuard::Reply),
            exchange_labels: false,
        });
    }

    pub fn record_lab_exchange_labels(&mut self) {
        self.lab_sampling = Some(RaidPlanSampling {
            verify_counterplay: true,
            stock_trajectory: true,
            objective_labels: None,
            exchange_labels: true,
        });
        self.tactical_exchange = Some(RaidTacticalExchange::Immediate);
    }

    pub fn nominate_lab_compact_plan(&mut self) -> Result<(), String> {
        if matches!(self.analytical_plan, RaidAnalyticalPlan::Compact) {
            return Err("The compact nomination needs an analytical planner".into());
        }
        self.nominate_compact_plan = true;
        Ok(())
    }

    pub fn trace_lab_analytical_plan(&mut self) -> Result<(), String> {
        if matches!(self.analytical_plan, RaidAnalyticalPlan::Compact) {
            return Err("Tracing an analytical plan requires an analytical planner".into());
        }
        self.trace_analytical_plan = true;
        Ok(())
    }

    pub fn search_lab_deployment_reply(&mut self, simulations: usize) -> Result<(), String> {
        if simulations == 0 || matches!(self.analytical_plan, RaidAnalyticalPlan::Compact) {
            return Err(
                "The deployment reply search needs an analytical planner and a positive budget"
                    .into(),
            );
        }
        self.deployment_attacker_reply_simulations = Some(simulations);
        Ok(())
    }

    pub fn use_lab_objective_guard(&mut self, mode: &str) -> Result<(), String> {
        self.objective_guard = Some(match mode {
            "immediate" => RaidObjectiveGuard::Immediate,
            "immediate-rescue" => RaidObjectiveGuard::ImmediateRescue,
            "counterfire" => RaidObjectiveGuard::Counterfire,
            "reply" => RaidObjectiveGuard::Reply,
            "rescue" => RaidObjectiveGuard::Rescue,
            "rescue-trade" => RaidObjectiveGuard::RescueTrade,
            "rescue-threshold" => RaidObjectiveGuard::RescueThreshold,
            "endgame-threshold" => RaidObjectiveGuard::EndgameThreshold {
                verify: false,
                small_attack: true,
            },
            "certified-threshold" => RaidObjectiveGuard::EndgameThreshold {
                verify: true,
                small_attack: true,
            },
            "garrison-threshold" => RaidObjectiveGuard::EndgameThreshold {
                verify: false,
                small_attack: false,
            },
            "certified-garrison-threshold" => RaidObjectiveGuard::EndgameThreshold {
                verify: true,
                small_attack: false,
            },
            _ => return Err(format!("Unknown objective guard mode {mode:?}")),
        });
        Ok(())
    }

    pub fn use_lab_tactical_exchange(&mut self, mode: &str) -> Result<(), String> {
        self.tactical_exchange = Some(match mode {
            "immediate" => RaidTacticalExchange::Immediate,
            "counterfire" => RaidTacticalExchange::Counterfire,
            "counterfire-retain-plan" => RaidTacticalExchange::CounterfireRetainPlan,
            "casualties" => RaidTacticalExchange::Casualties,
            "immediate-after-star" => RaidTacticalExchange::ImmediateAfterStar,
            "immediate-value-guard" => RaidTacticalExchange::ImmediateValueGuard,
            "immediate-charge-screen" => RaidTacticalExchange::ImmediateChargeScreen,
            _ => return Err(format!("Unknown tactical exchange search {mode:?}")),
        });
        Ok(())
    }

    pub fn use_lab_rule_nomination(&mut self, mode: &str) -> Result<(), String> {
        self.rule_nomination = Some(match mode {
            "search" => RaidRuleNomination::Search,
            "course" => RaidRuleNomination::Course,
            _ => return Err(format!("Unknown rule nomination mode {mode:?}")),
        });
        Ok(())
    }

    pub fn use_lab_grouped_root(&mut self, prior: &str) -> Result<(), String> {
        self.grouped_root = Some(match prior {
            "sum" => RaidRootPrior::Sum,
            "peak" => RaidRootPrior::Peak,
            _ => return Err(format!("Unknown grouped root prior {prior:?}")),
        });
        Ok(())
    }

    pub fn use_lab_tactical_ranker(&mut self, weights: Option<&[u8]>) -> Result<(), String> {
        if !matches!(self.analytical_plan, RaidAnalyticalPlan::Compact)
            || self.search_simulations != SIEGE_SIMULATIONS
            || self.contact_simulations.is_some()
        {
            return Err("The tactical ranker uses the stock compact search budget".into());
        }
        self.tactical_ranker = Some(match weights {
            Some(data) => RaidTacticalRanker::from_bytes(data)?,
            None => RaidTacticalRanker::Fixed,
        });
        self.tactical_exchange = Some(RaidTacticalExchange::Immediate);
        Ok(())
    }

    pub fn use_lab_analytical_replies(&mut self, mode: &str) -> Result<(), String> {
        if matches!(self.analytical_plan, RaidAnalyticalPlan::Compact) {
            return Err("The reply search requires the analytical planner".into());
        }
        self.analytical_replies = RaidPlanSearchMode::SiegeExperiment(match mode {
            "search" => RaidSiegeExperiment::ReplySearch,
            "strategic" => RaidSiegeExperiment::StrategicReplies,
            "goal-branches" => RaidSiegeExperiment::GoalBranches,
            "guarded-goal-branches" => RaidSiegeExperiment::GuardedGoalBranches,
            _ => return Err(format!("Unknown analytical reply search {mode:?}")),
        });
        Ok(())
    }

    pub fn use_lab_objective_risk(&mut self, weights: &[u8], first: bool) -> Result<(), String> {
        if self.objective_guard.is_none() {
            return Err("The objective risk model needs exact verification".into());
        }
        self.objective_risk = Some(RaidObjectiveRisk::from_bytes(weights, first)?);
        Ok(())
    }

    pub fn use_lab_objective_prior(
        &mut self,
        weights: &[u8],
        budget_only: bool,
    ) -> Result<(), String> {
        let model = RaidObjectiveRisk::from_bytes(weights, false)?;
        if !model.works_before_search() {
            return Err("The objective prior cannot depend on search statistics".into());
        }
        self.objective_prior = Some((model, budget_only));
        Ok(())
    }

    pub fn use_lab_search_utility(&mut self, mode: &str) -> Result<(), String> {
        self.search_utility = match mode {
            "distinct-stars" => RaidSearchUtility::DistinctStars,
            "distinct-after-star" => RaidSearchUtility::DistinctAfterStar,
            "honor-tie-break" => RaidSearchUtility::HonorTieBreak,
            "stars" => RaidSearchUtility::Stars,
            "expected-stars-puct" => RaidSearchUtility::ExpectedStarsPuct,
            "covered-stars-puct" => RaidSearchUtility::CoveredStarsPuct,
            "prevent-three-puct" => RaidSearchUtility::PreventThreePuct,
            _ => return Err(format!("Unknown raid search utility {mode:?}")),
        };
        Ok(())
    }

    fn has_competing_controller(&self) -> bool {
        self.grouped_root.is_some()
            || self.rule_nomination.is_some()
            || self.search_utility.plays_search_choice()
            || self.lab_plan_reply_visits > 0
            || self.lab_plan_hierarchy.is_some()
            || self.lab_reply_forecast.is_some()
            || self.hq_override.is_some()
            || self.early_override.is_some()
            || self.guard_building_plan.is_some()
            || self.lab_early_teacher_replies.is_some()
            || self.lab_spatial_choice.is_some()
            || self.lab_sampling.is_some()
            || self.lab_paired_teacher.is_some()
            || self.lab_course.is_some()
            || self.lab_course_selector.is_some()
            || !self.lab_course_schedule.is_empty()
            || self.lab_reply_router.is_some()
            || self.objective_guard.is_some()
            || self.objective_prior.is_some()
            || self.objective_risk.is_some()
            || self.tactical_ranker.is_some()
            || self.tactical_exchange.is_some()
            || self.nominate_compact_plan
    }

    fn supports_line_courses(&self) -> bool {
        matches!(self.analytical_plan, RaidAnalyticalPlan::Compact)
            && !self.has_competing_controller()
            && self.lab_gumbel_root.is_none()
            && self.lab_afterstates.is_empty()
    }

    pub fn use_lab_search_repair(&mut self, repair: RaidSearchRepair) -> Result<(), String> {
        repair.validate(self.search_simulations)?;
        if self.lab_gumbel_root.is_some() && (repair.coverage > 0 || repair.verify > 0) {
            return Err("Gumbel uses the entire root search budget".into());
        }
        if self.has_competing_controller() {
            return Err("Search repair requires an ordinary planner without competing search or veto controllers".into());
        }
        self.lab_search_repair = Some(repair);
        self.lab_resolved_history |= repair.history;
        Ok(())
    }

    pub fn use_lab_gumbel_root(&mut self, settings: RaidGumbelRoot) -> Result<(), String> {
        let repair = self.lab_search_repair.unwrap_or_default();
        if !(1..=32).contains(&settings.k) || !(0.0..=100.0).contains(&settings.noise) {
            return Err("Gumbel needs k in 1..32 and noise in 0..100".into());
        }
        if repair.coverage > 0
            || repair.verify > 0
            || !self.lab_afterstates.is_empty()
            || !matches!(
                self.policy.format.as_str(),
                ENTITY_FINISH_POLICY | ENTITY_CONTEXT_POLICY
            )
            || self.lab_board_root_policy
        {
            return Err("Gumbel requires v10 or v11, no overrides, coverage=0 and verify=0".into());
        }
        // Also disable ordinary PUCT cache reuse and reject competing controllers.
        self.use_lab_search_repair(repair)?;
        self.lab_gumbel_root = Some(settings);
        Ok(())
    }

    pub fn use_lab_resolved_history(&mut self) {
        self.lab_resolved_history = true;
    }

    pub fn guard_building_plan(&mut self, objectives_only: bool) {
        self.guard_building_plan = Some(if objectives_only {
            RaidBuildingGuardScope::Objectives
        } else {
            RaidBuildingGuardScope::All
        });
    }

    pub fn guard_building_plan_with_exchange_check(&mut self, deeper_search: bool) {
        self.guard_building_plan(true);
        self.building_guard_refinement = if deeper_search {
            RaidBuildingGuardRefinement::Search
        } else {
            RaidBuildingGuardRefinement::Exchange
        };
    }
}

#[test]
fn g2_131226_matches_the_frozen_compact_search() {
    let model = RaidSiegeModel::g2_131226().unwrap();
    // SHA-256 of the concatenated value and policy digests in the G2 tournament.
    assert_eq!(
        model.search_checkpoint,
        [
            175, 140, 104, 71, 163, 53, 66, 77, 246, 227, 64, 39, 27, 163, 110, 203, 35, 17, 241,
            74, 227, 10, 101, 11, 10, 165, 245, 169, 99, 252, 123, 39
        ]
    );
    assert_eq!(model.search_simulations, 24);
    assert_eq!(model.contact_simulations, None);
    assert!(matches!(model.analytical_plan, RaidAnalyticalPlan::Compact));
    assert!(model.lab_afterstates.is_empty());
    assert!(model.lab_search_repair.is_none());
}

#[test]
fn mix_v4_131226_uses_the_frozen_pair_window() {
    let model = RaidSiegeModel::mix_v4_131226().unwrap();
    assert_eq!(model.search_simulations, 24);
    assert_eq!(model.contact_simulations, Some(96));
    assert!(matches!(
        model.analytical_plan,
        RaidAnalyticalPlan::Pressure
    ));
    let [window] = model.lab_afterstates.as_slice() else {
        panic!("Expected one history window")
    };
    let RaidAfterstateValue::History(history) = &window.value else {
        panic!("Expected history scoring")
    };
    assert!(history.pair_menu(2, 3).is_some());
    assert_eq!(window.margin, 0.1);
    let mut memory = SiegeMemory::default();
    for (changes, reply) in [(0, 2), (1, 25), (2, 49)] {
        assert!(!window.ready(reply - 1, &memory));
        assert!(window.ready(reply, &memory));
        assert!(window.ready(96, &memory));
        assert!(!window.ready(97, &memory));
        memory.lab_history_progress = Some(RaidWindowProgress {
            changes: changes + 1,
            last_reply: reply as u16,
        });
    }
    assert!(!window.ready(96, &memory));
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SiegeMemory {
    positions: Vec<(RaidPositionKey, u8)>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    resolved_history: bool,
    course: Option<DefenceCourse>,
    #[serde(skip_serializing_if = "raid_no_course_replies")]
    course_replies: u8,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    course_reviewed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    early_reviewed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    lab_course: Option<RaidLabCourseState>,
    #[serde(skip_serializing_if = "raid_no_course_replies")]
    lab_reviewed_phases: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    lab_visible_pressure: Option<RaidVisiblePressure>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    lab_history_window_used: bool,
    // Absent for the original one-shot window and after exhaustion.
    #[serde(skip_serializing_if = "Option::is_none")]
    lab_history_progress: Option<RaidWindowProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lab_reply: Option<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lab_elapsed_courses: Vec<RaidLabCourseState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lab_teacher_review: Option<RaidLabTeacherReview>,
}

fn raid_record_position(
    history: &mut BTreeMap<RaidPositionKey, u8>,
    board: &Battle,
    side: SelfPlaySide,
) {
    let visits = history
        .entry(raid_position_key(&self_play_position(board, side)))
        .or_default();
    *visits = visits.saturating_add(1).min(2);
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RaidLabTeacherReview {
    Matching(Box<SiegeMemory>),
    Handoff(u8),
    Compared,
}

fn raid_no_course_replies(replies: &u8) -> bool {
    *replies == 0
}

fn raid_lab_course_choice(
    config: &Config,
    game: &RaidGame,
    root: &SelfPlayNode,
    choice: [usize; 2],
    course: Option<DefenceCourse>,
    intent: RaidLabCourseIntent,
    model: &RaidSiegeModel,
) -> Result<Option<(DefenceCourse, usize)>, String> {
    let edges = &root.edges;
    match intent {
        RaidLabCourseIntent::HoldObjectives => {
            if let Some(reply) = raid_objective_guard_choice(
                config,
                game,
                edges,
                choice,
                course,
                RaidObjectiveGuard::RescueThreshold,
                None,
            )?
            .and_then(|review| review.reply)
            {
                return Ok(Some(reply));
            }
            let garrison = DefenceCourse::Garrison;
            Ok(
                raid_course_action(config, &game.board, &game.memory.garrison, edges, garrison)?
                    .map(|index| (garrison, index)),
            )
        }
        RaidLabCourseIntent::Intercept => {
            if let Some(retained @ DefenceCourse::Intercept(_)) = course
                && let Some(index) =
                    raid_course_action(config, &game.board, &game.memory.garrison, edges, retained)?
            {
                return Ok(Some((retained, index)));
            }
            Ok(raid_intercept(&game.board, edges, None).and_then(|option| {
                option
                    .target
                    .map(|target| (DefenceCourse::Intercept(target), option.edge))
            }))
        }
        RaidLabCourseIntent::Exchange => Ok(raid_tactical_exchange_choice(
            config,
            game,
            edges,
            choice,
            course,
            RaidTacticalExchange::Casualties,
            model,
        )?
        .and_then(|review| review.reply)),
        RaidLabCourseIntent::ResumeSearch => Ok(None),
        RaidLabCourseIntent::ScreenRoutes | RaidLabCourseIntent::GuardScreenRoutes => {
            let routes = raid_payout_approach_routes(config, game);
            Ok(
                raid_opening_plan_options_for(game, edges, choice[0], &routes)
                    .first()
                    .copied()
                    .map(|index| (DefenceCourse::Garrison, index)),
            )
        }
        RaidLabCourseIntent::FocusFire | RaidLabCourseIntent::GuardFocus => raid_formation_focus(
            config,
            game,
            edges,
            choice[0],
            course,
            matches!(intent, RaidLabCourseIntent::GuardFocus),
        ),
    }
}

#[derive(Clone, Debug)]
pub(super) struct RaidSiegeTurn {
    model: std::sync::Arc<RaidSiegeModel>,
    memory: SiegeMemory,
    live_search: bool,
    forced: Option<(SelfPlayAction, Option<DefenceCourse>)>,
    history_choice: Option<(SelfPlayAction, Option<DefenceCourse>)>,
    probe_hq: Option<RaidNativeProbeOptions>,
    probe_objective: Option<RaidObjectiveGuard>,
    capture_root: bool,
    capture_afterstates: bool,
    injected_course: Option<RaidLabCourse>,
    lab_line_step: Option<RaidLineStep>,
    lab_line_follow_course: bool,
    lab_line_visits: bool,
    lab_line_teacher: Option<RaidLineTeacher>,
    lab_teacher_prior: Option<std::sync::Arc<LabSelfPlayPolicy>>,
    lab_attack_prior: Option<std::sync::Arc<LabSelfPlayPolicy>>,
}

#[derive(Clone, Copy, Debug)]
struct RaidNativeProbeOptions {
    scope: RaidOverrideScope,
    after_ply: usize,
    all_candidates: bool,
    contact_depth: Option<usize>,
    headquarters_proof: bool,
    courses_only: bool,
    comparison: Option<(SelfPlayAction, Option<DefenceCourse>)>,
}

#[derive(Clone, Debug)]
pub struct RaidDefenceReport {
    pub model: bool,
    pub elapsed_micros: u64,
    pub memory: Option<Value>,
    puct_choice: Option<SelfPlayAction>,
    action: Option<SelfPlayAction>,
    hq_probes: Vec<RaidNativeHqProbe>,
    searched_building_guard: bool,
    prioritized_objective_defence: bool,
    native_review: Option<RaidNativeReview>,
    plan_sample: Option<RaidNativePlanSample>,
    board_sample: Option<RaidBoardSample>,
    pressure_sample: Option<RaidPressureSample>,
    plan_predictions: Vec<RaidPlanPrediction>,
    root: Option<RaidRootCoverage>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidLineTeacher {
    budget: usize,
    // Export only. This never changes the search budget or move selection.
    negative_limit: Option<usize>,
    replies: Vec<usize>,
    proposal_weights: Option<Vec<f32>>,
    // Diagnostic only. Zero records the control seeds without changing search.
    menu_visits: Option<usize>,
    menu_probe: Option<RaidMenuProbe>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum RaidMenuProbe {
    Trace,
    EqualPriors,
    ActorReplies,
}

impl RaidLineTeacher {
    fn validate(&self, steps: &[RaidLineStep]) -> Result<(), String> {
        if !(24..=512).contains(&self.budget)
            || self.negative_limit.is_some_and(|n| !matches!(n, 3 | 32))
            || !(1..=6).contains(&self.replies.len())
            || self.replies.iter().any(|&r| r == 0 || r > steps.len())
            || self.replies.windows(2).any(|p| p[0] >= p[1])
            || (self.menu_probe.is_some() && self.menu_visits.is_none())
            || self
                .menu_visits
                .is_some_and(|n| n > 4 || self.proposal_weights.is_some())
            || self.proposal_weights.as_ref().is_some_and(|v| {
                !matches!(v.len(), ENTITY_FINISH_INPUTS | ENTITY_CONTEXT_INPUTS)
                    || v.iter().any(|w| !w.is_finite())
            })
        {
            return Err("Invalid defence teacher budget, replies or seed settings".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
struct RaidLineSearchTarget {
    inputs: Vec<Vec<f32>>,
    visits: Vec<usize>,
    // Original action indices for every retained row, in ascending order.
    source_indices: Vec<usize>,
    legal: usize,
    #[serde(flatten)]
    teacher: Option<RaidTeacherIndices>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
struct RaidTeacherIndices {
    budget: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    negative_limit: Option<usize>,
    stock_index: usize,
    baseline_index: usize,
    selected_index: usize,
    proposals: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    menu_seeds: Option<RaidMenuSeeds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inspection: Option<RaidMenuInspection>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
struct RaidMenuInspection {
    probe: RaidMenuProbe,
    // Recorded in search order, including the forced prefix.
    simulations: Vec<(usize, f64)>,
    edges: Vec<RaidInspectedEdge>,
    contenders: Vec<RaidPlanOffer>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
struct RaidInspectedEdge {
    index: usize,
    prior: f64,
    native_visits: usize,
    replies: Vec<(SelfPlayAction, usize)>,
}

fn raid_equal_menu_priors(edges: &mut [SelfPlayEdge], menu: &[RaidPlanOffer]) {
    if menu.is_empty() {
        return;
    }
    let mean = menu
        .iter()
        .map(|o| edges[o.source_index].prior)
        .sum::<f64>()
        / menu.len() as f64;
    for offer in menu {
        edges[offer.source_index].prior = mean;
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
struct RaidMenuSeeds {
    minimum: usize,
    // Full root indices in execution order. Repetitions cost one simulation each.
    source_indices: Vec<usize>,
    added: usize,
}

// Retain the played reply and all visited edges. Give every remaining command
// the same chance of inclusion, independently of the move generator's order.
fn raid_line_sample_indices(
    key: RaidPositionKey,
    edges: &[SelfPlayEdge],
    stock: SelfPlayAction,
    mut slots: usize,
) -> Vec<usize> {
    let mut ids = Vec::new();
    let mut negatives = Vec::new();
    for (i, edge) in edges.iter().enumerate() {
        if edge.visits > 0 || edge.action == stock {
            ids.push(i);
            if edge.visits == 0 {
                slots -= 1;
            }
        } else {
            let mut sha = Sha256::new();
            sha.update(key);
            sha.update(serde_json::to_vec(&edge.action).expect("serializable raid action"));
            negatives.push((sha.finalize(), i));
        }
    }
    negatives.sort_unstable();
    ids.extend(negatives.into_iter().take(slots).map(|(_, i)| i));
    ids.sort_unstable();
    ids
}

// Capture the actual search before planner overrides.
fn raid_line_search_target(
    config: &Config,
    board: &Battle,
    format: &str,
    edges: &[SelfPlayEdge],
    stock: SelfPlayAction,
    negative_limit: usize,
) -> Option<Box<RaidLineSearchTarget>> {
    if edges.len() < 2 || !edges.iter().any(|e| e.visits > 0) {
        return None;
    }
    let position = SelfPlayPolicyPosition::new(board, SelfPlaySide::Defence);
    let context = PolicyInputContext::new(format, config, &position);
    let key = raid_position_key(&self_play_position(board, SelfPlaySide::Defence));
    let source_indices = raid_line_sample_indices(key, edges, stock, negative_limit);
    let mut inputs = Vec::new();
    let mut visits = Vec::new();
    for &i in &source_indices {
        let edge = &edges[i];
        inputs.push(context.with_features(&position, edge.action, <[f32]>::to_vec));
        visits.push(edge.visits);
    }
    Some(Box::new(RaidLineSearchTarget {
        inputs,
        visits,
        source_indices,
        legal: edges.len(),
        teacher: None,
    }))
}

// A fresh tree leaves the native planner, its memory and its visit counts intact.
// Seed visits are real simulations charged to the teacher budget. No pseudo-counts.
struct RaidTeacherRoot<'a> {
    config: &'a Config,
    board: &'a Battle,
    model: &'a RaidSiegeModel,
    attack_prior: Option<&'a LabSelfPlayPolicy>,
    recorded: &'a BTreeMap<RaidPositionKey, u8>,
    stock: SelfPlayAction,
    baseline: SelfPlayAction,
    menu: Option<&'a [RaidPlanOffer]>,
    native: &'a [SelfPlayEdge],
}

impl RaidTeacherRoot<'_> {
    fn search(
        &self,
        request: &RaidLineTeacher,
    ) -> Result<(SelfPlayAction, Option<Box<RaidLineSearchTarget>>), String> {
        let side = SelfPlaySide::Defence;
        let (c, b) = (self.config, self.board);
        let format = self.model.policy.format.as_str();
        if !matches!(format, ENTITY_FINISH_POLICY | ENTITY_CONTEXT_POLICY) {
            return Err("Defence teacher needs v10 or v11 policy".into());
        }
        if format == ENTITY_FINISH_POLICY
            && request
                .proposal_weights
                .as_ref()
                .is_some_and(|v| v.len() != ENTITY_FINISH_INPUTS)
        {
            return Err("Context proposals require v11 policy".into());
        }
        let (mut tree, _) = self_play_root(
            c,
            b,
            side,
            SelfPlayNode::default(),
            Some(&self.model.policy),
            false,
            &mut SelfPlayRng(0),
        );
        let index = |action| {
            tree.edges
                .iter()
                .position(|e| e.action == action)
                .ok_or("Missing nominated defence action")
        };
        let stock = index(self.stock)?;
        let baseline = index(self.baseline)?;
        if tree.edges.len() < 2 {
            return Ok((self.stock, None));
        }
        let mut seeds = vec![stock];
        if stock != baseline {
            seeds.push(baseline);
        }
        // Give distinct tactical groups some coverage even before the first fit.
        for i in self_play_root_representatives(b, side, &tree.edges, 4) {
            if !seeds.contains(&i) {
                seeds.push(i);
            }
        }
        let before = seeds.len();
        if let Some(weights) = &request.proposal_weights {
            let position = SelfPlayPolicyPosition::new(b, side);
            let encoder = PolicyInputContext::new(format, c, &position);
            let mut ranked = tree
                .edges
                .iter()
                .enumerate()
                .filter(|(i, _)| !seeds.contains(i))
                .map(|(i, e)| {
                    let score = encoder.with_features(&position, e.action, |x| {
                        x.iter()
                            .zip(weights)
                            .map(|(&a, &w)| f64::from(a) * f64::from(w))
                            .sum::<f64>()
                    });
                    (i, score)
                })
                .collect::<Vec<_>>();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            seeds.extend(ranked.iter().take(4).map(|&(i, _)| i));
        }
        let proposals = seeds.len() - before;
        let menu_seeds = if let Some(minimum) = request.menu_visits {
            let menu = self.menu.ok_or("Missing compact teacher menu")?;
            let original = seeds.len();
            let mut missed = Vec::new();
            for offer in menu.iter().filter(|o| o.visits == 0) {
                let i = index(offer.action)?;
                if i != offer.source_index || missed.contains(&i) {
                    return Err("Inconsistent teacher menu index".into());
                }
                missed.push(i);
            }
            // Count stock, baseline and representatives toward the same floor.
            // A second visit normally explores the first attacking response.
            for round in 1..=minimum {
                for &i in &missed {
                    if seeds.iter().filter(|&&j| j == i).count() < round {
                        seeds.push(i);
                    }
                }
            }
            if seeds.len() > request.budget {
                return Err("Teacher seeds exceed the search budget".into());
            }
            Some(RaidMenuSeeds {
                minimum,
                source_indices: seeds.clone(),
                added: seeds.len() - original,
            })
        } else {
            None
        };
        let mut history = BTreeMap::new();
        let mut search = raid_search_context(c, &mut history, &self.model.value);
        search.recorded_history = Some(self.recorded);
        if self.attack_prior.is_some() {
            search.reply_policy = self.attack_prior;
        } else if self.model.search_utility.plays_search_choice()
            || c.lab_search_repair.is_some_and(|r| r.deep_policy)
        {
            search.reply_policy = Some(&self.model.policy);
        }
        let mut inspection = request.menu_probe.map(|probe| RaidMenuInspection {
            probe,
            simulations: Vec::with_capacity(request.budget),
            edges: Vec::new(),
            contenders: Vec::new(),
        });
        if inspection.is_some() {
            let menu = self.menu.ok_or("Missing inspection menu")?;
            if self.native.len() != tree.edges.len()
                || self
                    .native
                    .iter()
                    .zip(&tree.edges)
                    .any(|(x, y)| x.action != y.action)
                || menu.iter().any(|o| {
                    tree.edges
                        .get(o.source_index)
                        .is_none_or(|e| e.action != o.action)
                })
            {
                return Err("Teacher and native action identities differ".into());
            }
            if request.menu_probe == Some(RaidMenuProbe::EqualPriors) {
                raid_equal_menu_priors(&mut tree.edges, menu);
            }
        }
        let mut counts = inspection.as_ref().map(|_| vec![0usize; tree.edges.len()]);
        for step in 0..request.budget {
            let value = if let Some(&i) = seeds.get(step) {
                tree.visit(i, b, side, SELF_PLAY_DEPTH, &mut search)?
            } else {
                tree.search(b, side, SELF_PLAY_DEPTH, &mut search)?
            };
            if let (Some(trace), Some(counts)) = (&mut inspection, &mut counts) {
                let i = tree
                    .edges
                    .iter()
                    .zip(counts.iter())
                    .position(|(edge, n)| edge.visits != *n)
                    .ok_or("Teacher simulation did not visit a root action")?;
                counts[i] += 1;
                trace.simulations.push((i, side.sign() * value));
            }
        }
        if let Some(trace) = &mut inspection {
            for (i, edge) in tree.edges.iter().enumerate().filter(|(_, e)| e.visits > 0) {
                let replies = match &edge.transition {
                    Some(SelfPlayTransition::Position(child)) => child
                        .node
                        .edges
                        .iter()
                        .filter(|reply| reply.visits > 0)
                        .map(|reply| (reply.action, reply.visits))
                        .collect(),
                    _ => Vec::new(),
                };
                trace.edges.push(RaidInspectedEdge {
                    index: i,
                    prior: edge.prior,
                    native_visits: self.native[i].visits,
                    replies,
                });
            }
        }
        let selected = tree.select(false, &mut SelfPlayRng(0));
        let mut target = raid_line_search_target(
            c,
            b,
            format,
            &tree.edges,
            self.stock,
            request.negative_limit.unwrap_or(3),
        )
        .ok_or("Empty teacher target")?;
        let compressed = |idx| {
            target
                .source_indices
                .binary_search(&idx)
                .map_err(|_| "Missing teacher command in sampled root")
        };
        target.teacher = Some(RaidTeacherIndices {
            budget: request.budget,
            negative_limit: request.negative_limit,
            stock_index: compressed(stock)?,
            baseline_index: compressed(baseline)?,
            selected_index: compressed(selected)?,
            proposals,
            menu_seeds,
            inspection,
        });
        Ok((tree.edges[selected].action, Some(target)))
    }
}

#[derive(Clone, Debug, Serialize)]
struct RaidRootCoverage {
    #[serde(skip)]
    line_plan: Option<Vec<RaidPlanOffer>>,
    #[serde(skip)]
    line_review: Option<RaidPairReview>,
    #[serde(skip)]
    line_gumbel: Option<Box<serde_json::Value>>,
    #[serde(skip)]
    line_search_target: Option<Box<RaidLineSearchTarget>>,
    #[serde(skip)]
    line_stock: Option<SelfPlayAction>,
    #[serde(skip)]
    line_offered: Option<bool>,
    #[serde(skip)]
    line_inputs: Option<Vec<f64>>,
    #[serde(skip)]
    line_policy_inputs: Option<Vec<f32>>,
    #[serde(skip)]
    history_reference: Option<(SelfPlayAction, Option<DefenceCourse>)>,
    #[serde(skip)]
    mix_action: Option<SelfPlayAction>,
    #[serde(skip)]
    selected_course: Option<DefenceCourse>,
    #[serde(skip)]
    budget_before: Option<u8>,
    #[serde(skip)]
    history_inputs: Option<Vec<f64>>,
    // Export-only snapshot for encoding even probes outside the scoring shortlist.
    #[serde(skip)]
    before_reply: Option<Box<Battle>>,
    #[serde(skip)]
    afterstate_offers: Vec<(DefenceCourse, SelfPlayAction, Vec<f64>, Option<u32>)>,
    puct_choice: SelfPlayAction,
    simulation_depths: Vec<usize>,
    visited_replies_to_selected: Vec<SelfPlayAction>,
    candidates: Vec<RaidRootCandidate>,
}

impl RaidRootCoverage {
    /// The pair selector visits the stock command first, then the original
    /// courses. Keep this order even when the executed action is exported
    /// separately as afterstates[0].
    fn menu_order(&self, selected: SelfPlayAction) -> Vec<SelfPlayAction> {
        let mut order = vec![
            self.history_reference
                .map_or(selected, |(action, _)| action),
        ];
        for &(_, action, _, _) in &self.afterstate_offers {
            if !order.contains(&action) {
                order.push(action);
            }
        }
        if !order.contains(&selected) {
            order.push(selected);
        }
        order
    }
}

// Each visit either stops at this edge or continues into exactly one child edge.
fn raid_leaf_depths(node: &SelfPlayNode, depth: usize, counts: &mut Vec<usize>) {
    for edge in node.edges.iter().filter(|edge| edge.visits > 0) {
        if counts.len() <= depth {
            counts.resize(depth + 1, 0);
        }
        let continued = if let Some(SelfPlayTransition::Position(child)) = &edge.transition {
            raid_leaf_depths(&child.node, depth + 1, counts);
            child.node.edges.iter().map(|reply| reply.visits).sum()
        } else {
            0
        };
        counts[depth] += edge.visits - continued;
    }
}

fn raid_visited_replies(edge: &SelfPlayEdge) -> impl Iterator<Item = &SelfPlayEdge> {
    let replies = match &edge.transition {
        Some(SelfPlayTransition::Position(child)) => child.node.edges.as_slice(),
        _ => &[],
    };
    replies.iter().filter(|reply| reply.visits > 0)
}

// Root values favour the defender. One ply later a higher value favours the attacker.
fn raid_verified_defence_value(edge: &SelfPlayEdge) -> f64 {
    raid_visited_replies(edge)
        .map(|reply| -reply.average())
        .reduce(f64::min)
        .unwrap_or_else(|| edge.average())
}

#[derive(Debug, Clone, Serialize)]
struct RaidPairReview {
    planner: SelfPlayAction,
    runner_up: Option<SelfPlayAction>,
    values: [f64; 2],
    extra: [usize; 2],
}

// Keep the planner's original menu. Spend the same extra visits as the
// deeper PUCT control, even on forced moves. The attacker is modelled by
// the normal search, with no access to its checkpoint or future commands.
fn raid_review_pair(
    root: &mut SelfPlayNode,
    board: &Battle,
    search: &mut SelfPlaySearch<'_>,
    offers: &[RaidPlanOffer],
    chosen: &mut usize,
    course: &mut Option<DefenceCourse>,
) -> Result<RaidPairReview, String> {
    let first = *chosen;
    let mut second: Option<&RaidPlanOffer> = None;
    for offer in offers {
        if offer.source_index != first && second.is_none_or(|o| offer.logit > o.logit) {
            second = Some(offer);
        }
    }
    let next = second.map_or(first, |o| o.source_index);
    for _ in 0..4 {
        for i in [first, next] {
            root.visit(i, board, SelfPlaySide::Defence, SELF_PLAY_DEPTH, search)?;
        }
    }
    let values = [first, next].map(|i| raid_verified_defence_value(&root.edges[i]));
    // Same veto margin as raid_verify_finalists. Preserve the course on ties.
    if let Some(alternative) = second
        && values[1] > values[0] + 0.05
    {
        *chosen = next;
        *course = Some(alternative.course);
    }
    Ok(RaidPairReview {
        planner: root.edges[first].action,
        runner_up: second.map(|o| o.action),
        values,
        extra: if second.is_some() { [4, 4] } else { [8, 0] },
    })
}

// Preserve the course associated with a repeated command. In particular,
// a forced replay of the planner command must keep its original course.
fn raid_verify_finalists(
    root: &mut SelfPlayNode,
    board: &Battle,
    search: &mut SelfPlaySearch<'_>,
    options: [(usize, Option<DefenceCourse>); 3],
    repair: RaidSearchRepair,
) -> Result<(usize, Option<DefenceCourse>), String> {
    let mut finalists = Vec::new();
    for (index, course) in options {
        if !finalists
            .iter()
            .any(|&(i, _): &(usize, _)| root.edges[i].action == root.edges[index].action)
        {
            finalists.push((index, course));
        }
    }
    for i in 0..3 * repair.verify {
        root.visit(
            finalists[i % finalists.len()].0,
            board,
            SelfPlaySide::Defence,
            SELF_PLAY_DEPTH,
            search,
        )?;
    }
    let score = |index: usize| {
        let edge = &root.edges[index];
        let value = raid_verified_defence_value(edge);
        if repair.finish_floor
            && let Some(SelfPlayTransition::Position(child)) = &edge.transition
            && let Some(exit) =
                raid_available_payout(search.config, &child.battle, SelfPlaySide::Attack)
        {
            return value.min(-raid_search_payout(search.config, &child.battle, exit));
        }
        value
    };
    let mut best = finalists[0];
    for other in finalists.into_iter().skip(1) {
        if score(other.0) > score(best.0) {
            best = other;
        }
    }
    // A small difference in a few sampled replies is insufficient to veto the planner.
    Ok(if score(best.0) > score(options[0].0) + 0.05 {
        best
    } else {
        options[0]
    })
}

// This comparison runs on independent copies after the normal root search.
// It also evaluates compact plan actions with no visits in the search tree.
#[derive(Debug)]
struct RaidReplyForecast {
    width: usize,
    counter_width: usize,
    policy: Option<LabSelfPlayPolicy>,
    margin: f64,
}

impl RaidReplyForecast {
    fn attack_value(
        &self,
        config: &Config,
        board: &Battle,
        defence: SelfPlayAction,
        value: &LabSelfPlayValue,
    ) -> Result<f64, String> {
        let after = raid_project_objective_action(config, board, SelfPlaySide::Defence, defence)?;
        self.player_turn(config, &after, value, self.width, self.counter_width)
    }

    // One bounded extra round. Each possible player action gets its own best
    // defence, selected before averaging over the player's second response.
    fn defence_turn(
        &self,
        config: &Config,
        board: &Battle,
        value: &LabSelfPlayValue,
        width: usize,
    ) -> Result<f64, String> {
        if let Some(result) = self_play_search_terminal(config, board) {
            return Ok(result);
        }
        let side = SelfPlaySide::Defence;
        if width == 0 {
            return Ok(self_play_estimate(config, board, side, Some(value)));
        }
        let mut node = SelfPlayNode::default();
        node.expand(config, board, side);
        node.edges.sort_by(|a, b| b.prior.total_cmp(&a.prior));
        let mut best: Option<f64> = None;
        for edge in node.edges.iter().take(width) {
            let next = raid_project_objective_action(config, board, side, edge.action)?;
            let score = self.player_turn(config, &next, value, width, 0)?;
            best = Some(best.map_or(score, |old| old.min(score)));
        }
        Ok(best.unwrap_or_else(|| self_play_estimate(config, board, side, Some(value))))
    }

    fn player_turn(
        &self,
        config: &Config,
        after: &Battle,
        value: &LabSelfPlayValue,
        width: usize,
        counter_width: usize,
    ) -> Result<f64, String> {
        if let Some(result) = self_play_search_terminal(config, after) {
            return Ok(result);
        }
        let mut node = SelfPlayNode::default();
        node.expand(config, after, SelfPlaySide::Attack);
        let edges = &node.edges;
        let weights = self.policy.as_ref().map_or_else(
            || edges.iter().map(|edge| edge.prior).collect(),
            |policy| policy.archived_reply_priors(config, after, edges),
        );
        let mut order: Vec<_> = (0..edges.len()).collect();
        order.sort_by(|&a, &b| weights[b].total_cmp(&weights[a]));
        let mut total = 0.;
        let mut mass = 0.;
        for &i in order.iter().take(width) {
            let leaf = raid_project_objective_action(
                config,
                after,
                SelfPlaySide::Attack,
                edges[i].action,
            )?;
            let estimate = self.defence_turn(config, &leaf, value, counter_width)?;
            total += weights[i] * estimate;
            mass += weights[i];
        }
        let expected = if mass > 0. {
            total / mass
        } else {
            self_play_estimate(config, after, SelfPlaySide::Attack, Some(value))
        };
        // The player can always take an available payout instead of continuing.
        Ok(
            raid_available_payout(config, after, SelfPlaySide::Attack).map_or(expected, |payout| {
                expected.max(raid_search_payout(config, after, payout))
            }),
        )
    }
}

#[derive(Clone, Debug, Serialize)]
struct RaidRootCandidate {
    action: SelfPlayAction,
    visits: usize,
    prior: f64,
}

struct RaidSiegeDecision {
    action: Option<Decision>,
    support: Vec<usize>,
    memory: Value,
    selected: SelfPlayAction,
    puct_choice: SelfPlayAction,
    hq_probes: Vec<RaidNativeHqProbe>,
    searched_building_guard: bool,
    prioritized_objective_defence: bool,
    native_review: Option<RaidNativeReview>,
    plan_sample: Option<RaidNativePlanSample>,
    board_sample: Option<RaidBoardSample>,
    pressure_sample: Option<RaidPressureSample>,
    plan_predictions: Vec<RaidPlanPrediction>,
    root: Option<RaidRootCoverage>,
}

impl RaidSiegeDecision {
    fn with_teacher_handoff(mut self, remaining: u8) -> Result<Self, String> {
        let mut memory: SiegeMemory =
            serde_json::from_value(self.memory).map_err(|error| error.to_string())?;
        memory.lab_teacher_review = Some(if remaining == 0 {
            RaidLabTeacherReview::Compared
        } else {
            RaidLabTeacherReview::Handoff(remaining)
        });
        self.memory = json!(memory);
        Ok(self)
    }
}

#[derive(Clone, Debug, Serialize)]
struct RaidBoardSample {
    input: BoardTeacherInput,
    visits: Vec<usize>,
}

fn raid_board_defender_count(board: &Battle) -> usize {
    board
        .units
        .iter()
        .filter(|u| !u.own && u.kind == "unit" && u.hp > 0)
        .count()
}

fn raid_board_targets(
    payout: RaidPayout,
    headquarters_destroyed: bool,
    honor_terms: [i64; 4],
    initial_defenders: usize,
    surviving_defenders: usize,
) -> Value {
    let scale = honor_terms
        .iter()
        .map(|term| term.unsigned_abs())
        .max()
        .unwrap_or(1)
        .max(1);
    let honor = 0.5 * (1. + payout.honor as f64 / scale as f64);
    let defender_losses = initial_defenders.saturating_sub(surviving_defenders) as f64
        / initial_defenders.max(1) as f64;
    json!({
        "stars": payout.stars,
        "aux": [f64::from(u8::from(!headquarters_destroyed)), honor, defender_losses],
    })
}

#[derive(Clone, Copy, Debug)]
struct RaidNativeReview {
    offers: usize,
    applied: bool,
}

#[derive(Clone, Debug, Serialize)]
struct RaidNativePlanSample {
    features: Vec<Vec<f32>>,
    teacher: Option<usize>,
    stock: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    counterplay: Option<RaidNativePlanCounterplay>,
    #[serde(skip_serializing_if = "Option::is_none")]
    objectives: Option<Vec<RaidObjectiveLabel>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exchanges: Option<Vec<Option<f64>>>,
}

#[derive(Clone, Debug, Serialize)]
struct RaidNativePlanCounterplay {
    stock: RaidNativePlanReply,
    teacher: RaidNativePlanReply,
}

#[derive(Clone, Debug, Serialize)]
struct RaidNativePlanReply {
    payable_stars: u32,
    attacker_wins: bool,
    guard_loss: f64,
}

#[derive(Clone, Debug)]
struct RaidNativeHqProbe {
    proposal: SelfPlayAction,
    course: DefenceCourse,
    inputs: Vec<f32>,
    nominations: Vec<usize>,
    headquarters_save: bool,
}

pub fn configure_raid_siege(
    combat: &mut Config,
    model: std::sync::Arc<RaidSiegeModel>,
    memory: Option<Value>,
) -> Result<(), String> {
    configure_siege_turn(combat, model, memory, true)
}

fn configure_siege_turn(
    combat: &mut Config,
    model: std::sync::Arc<RaidSiegeModel>,
    memory: Option<Value>,
    live_search: bool,
) -> Result<(), String> {
    let memory = memory
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    combat.raid_siege = Some(RaidSiegeTurn {
        model,
        memory,
        live_search,
        forced: None,
        history_choice: None,
        probe_hq: None,
        probe_objective: None,
        capture_root: false,
        capture_afterstates: false,
        injected_course: None,
        lab_line_step: None,
        lab_line_follow_course: false,
        lab_line_visits: false,
        lab_line_teacher: None,
        lab_teacher_prior: None,
        lab_attack_prior: None,
    });
    Ok(())
}

impl Battle {
    pub fn take_raid_defence_report(&mut self) -> Option<RaidDefenceReport> {
        self.raid_defence_report.take()
    }
}

fn raid_analytical_pressure(board: &Battle) -> bool {
    let headquarters = lab_headquarters(board);
    let (guards, _) = board.attackers();
    board.own().iter().any(|&index| {
        let raider = &board.units[index];
        headquarters.is_some_and(|hq| {
            raider.damage_to(hq) > 0 && raider.attack_gap(raider.distance_to(hq)) <= raider.speed
        }) || guards.iter().any(|&guard| {
            let guard = &board.units[guard];
            raider.damage_to(guard) > 0 && raider.attack_at(raider.distance_to(guard))
        })
    })
}

// A fixed tournament compares post-search policies on many identical
// positions. Reuse completed root statistics only within one raid request.
#[derive(Default)]
struct RaidSearchReuse {
    share_defence: bool,
    share_attack: bool,
    attempts: usize,
    hits: usize,
    roots: BTreeMap<[u8; 32], RaidCachedRoot>,
    plan_attempts: usize,
    plan_hits: usize,
    plans: BTreeMap<[u8; 32], (usize, Option<DefenceCourse>)>,
    attack_attempts: usize,
    attack_hits: usize,
    attacks: BTreeMap<[u8; 32], (RaidCachedRoot, usize)>,
}

struct RaidCachedRoot {
    edges: Vec<(usize, SelfPlayAction, usize, f64, Option<i8>)>,
    edge_count: usize,
    visits: usize,
    total: f64,
    solved: Option<i8>,
}

impl RaidCachedRoot {
    fn capture(root: &SelfPlayNode) -> Self {
        Self {
            edge_count: root.edges.len(),
            edges: root
                .edges
                .iter()
                .enumerate()
                .filter(|(_, edge)| edge.visits > 0 || edge.solved.is_some())
                .map(|(index, edge)| (index, edge.action, edge.visits, edge.total, edge.solved))
                .collect(),
            visits: root.visits,
            total: root.total,
            solved: root.solved,
        }
    }

    fn restore(&self, root: &mut SelfPlayNode) -> bool {
        if root.edges.len() != self.edge_count
            || self
                .edges
                .iter()
                .any(|&(index, action, ..)| root.edges[index].action != action)
        {
            return false;
        }
        root.visits = self.visits;
        root.total = self.total;
        root.solved = self.solved;
        for &(index, _, visits, total, solved) in &self.edges {
            let edge = &mut root.edges[index];
            edge.visits = visits;
            edge.total = total;
            edge.solved = solved;
        }
        true
    }
}

thread_local! {
    static RAID_SEARCH_REUSE: std::cell::RefCell<Option<RaidSearchReuse>> =
        const { std::cell::RefCell::new(None) };
}

struct RaidSearchReuseScope;

impl RaidSearchReuseScope {
    fn begin(share_defence: bool, share_attack: bool) -> Self {
        RAID_SEARCH_REUSE.with(|state| {
            assert!(
                state.borrow().is_none(),
                "Tournament search scopes cannot nest"
            );
            state.replace(Some(RaidSearchReuse {
                share_defence,
                share_attack,
                ..Default::default()
            }));
        });
        Self
    }

    fn result(&self) -> Value {
        RAID_SEARCH_REUSE.with(|state| {
            let state = state.borrow();
            let state = state.as_ref().expect("The tournament search scope is active");
            let mut stats = json!({"attempts": state.attempts, "hits": state.hits, "cached_roots": state.roots.len(),
                                   "plan_attempts": state.plan_attempts, "plan_hits": state.plan_hits});
            if state.share_attack {
                stats["attack"] = json!({"attempts": state.attack_attempts, "hits": state.attack_hits,
                                         "cached_roots": state.attacks.len()});
            }
            stats
        })
    }
}

impl Drop for RaidSearchReuseScope {
    fn drop(&mut self) {
        RAID_SEARCH_REUSE.with(|state| {
            state.replace(None);
        });
    }
}

fn raid_search_cache_key(
    model: &RaidSiegeModel,
    board: &Battle,
    terms: RaidEvaluationTerms,
    budget: usize,
    history: &BTreeMap<RaidPositionKey, u8>,
) -> Option<[u8; 32]> {
    if !RAID_SEARCH_REUSE.with(|state| {
        state
            .borrow()
            .as_ref()
            .is_some_and(|cache| cache.share_defence)
    }) {
        return None;
    }
    let mut sha = Sha256::new();
    sha.update(model.search_checkpoint);
    sha.update([match terms {
        RaidEvaluationTerms::Honor => 0,
        RaidEvaluationTerms::Stars => 1,
        RaidEvaluationTerms::HonorThenStars => 2,
        RaidEvaluationTerms::ExpectedStars => 3,
        RaidEvaluationTerms::PreventThree => 4,
    }]);
    sha.update(budget.to_le_bytes());
    sha.update(history.len().to_le_bytes());
    for (key, visits) in history {
        sha.update(key);
        sha.update([*visits]);
    }
    sha.update(serde_json::to_vec(board).ok()?);
    Some(sha.finalize().into())
}

fn raid_restore_root(key: &[u8; 32], root: &mut SelfPlayNode) -> bool {
    RAID_SEARCH_REUSE.with(|state| {
        let mut state = state.borrow_mut();
        let state = state
            .as_mut()
            .expect("A cache key requires an active tournament");
        state.attempts += 1;
        let Some(cached) = state.roots.get(key) else {
            return false;
        };
        if !cached.restore(root) {
            return false;
        }
        state.hits += 1;
        true
    })
}

fn raid_save_root(key: [u8; 32], root: &SelfPlayNode) {
    RAID_SEARCH_REUSE.with(|state| {
        let mut state = state.borrow_mut();
        let state = state
            .as_mut()
            .expect("A cache key requires an active tournament");
        if state.roots.len() >= 4_096 {
            return;
        }
        state.roots.insert(key, RaidCachedRoot::capture(root));
    });
}

fn raid_plan_cache_key(
    root: [u8; 32],
    retained: Option<DefenceCourse>,
    incoming: &[(usize, usize)],
) -> [u8; 32] {
    let (course, target) = match retained {
        None => (0, 0),
        Some(DefenceCourse::Tactical) => (1, 0),
        Some(DefenceCourse::Garrison) => (2, 0),
        Some(DefenceCourse::Intercept(index)) => (3, index),
        Some(DefenceCourse::Cover(index)) => (4, index),
    };
    let mut sha = Sha256::new();
    sha.update(root);
    sha.update([course]);
    sha.update(target.to_le_bytes());
    for &(attacker, victim) in incoming {
        sha.update(attacker.to_le_bytes());
        sha.update(victim.to_le_bytes());
    }
    sha.finalize().into()
}

fn raid_read_plan(key: &[u8; 32]) -> Option<(usize, Option<DefenceCourse>)> {
    RAID_SEARCH_REUSE.with(|state| {
        let mut state = state.borrow_mut();
        let state = state
            .as_mut()
            .expect("A plan cache key requires an active tournament");
        state.plan_attempts += 1;
        let result = state.plans.get(key).copied();
        state.plan_hits += usize::from(result.is_some());
        result
    })
}

fn raid_save_plan(key: [u8; 32], edge: usize, course: Option<DefenceCourse>) {
    RAID_SEARCH_REUSE.with(|state| {
        let mut state = state.borrow_mut();
        let state = state
            .as_mut()
            .expect("A plan cache key requires an active tournament");
        if state.plans.len() < 4_096 {
            state.plans.insert(key, (edge, course));
        }
    });
}

// A compact planner commits a course together with the command. Reuse its
// original menu, including target IDs, before the stock choice changes memory.
// An off-menu intervention has no corresponding planner state to imitate.
fn raid_line_follow_course(
    step: RaidLineStep,
    stock: SelfPlayAction,
    played: SelfPlayAction,
    offers: &[RaidPlanOffer],
    retained: &mut Option<DefenceCourse>,
) -> Result<Option<bool>, String> {
    let strict = matches!(
        step,
        RaidLineStep::Offer { .. } | RaidLineStep::TeacherOffer
    );
    if let RaidLineStep::Offer {
        stock: expected,
        action,
    } = step
        && (expected != stock || action != played || action == stock)
    {
        return Err("Defence offer did not change the expected stock action".into());
    }
    if stock == played {
        return Ok(None);
    }
    if !offers
        .iter()
        .any(|o| o.action == stock && Some(o.course) == *retained)
    {
        return Err("Stock command does not match the compact planner".into());
    }
    let mut matching = offers.iter().filter(|o| o.action == played);
    let proposed = matching.next().map(|o| o.course);
    if matching.next().is_some() {
        return Err("Ambiguous course for a defence reply".into());
    }
    if strict && proposed.is_none() {
        return Err("Requested action outside the compact planner menu".into());
    }
    *retained = proposed;
    Ok(Some(proposed.is_some()))
}

impl RaidSiegeTurn {
    fn pressure_reply(
        teacher: &RaidLabPairedTeacher,
        mut memory: SiegeMemory,
        config: &Config,
        queued: &Battle,
        player_hits: &[(usize, usize)],
    ) -> Result<RaidSiegeDecision, String> {
        memory.lab_teacher_review = None;
        RaidSiegeTurn {
            model: teacher.teacher.clone(),
            memory,
            live_search: false,
            forced: None,
            history_choice: None,
            probe_hq: None,
            probe_objective: None,
            capture_root: false,
            capture_afterstates: false,
            injected_course: None,
            lab_line_step: None,
            lab_line_follow_course: false,
            lab_line_visits: false,
            lab_line_teacher: None,
            lab_teacher_prior: None,
            lab_attack_prior: None,
        }
        .defence(config, queued, player_hits)
    }

    fn defence(
        &self,
        config: &Config,
        queued: &Battle,
        player_hits: &[(usize, usize)],
    ) -> Result<RaidSiegeDecision, String> {
        if let Some(review) = &self.model.lab_paired_teacher
            && let Some(RaidLabTeacherReview::Handoff(remaining)) = &self.memory.lab_teacher_review
            && self.forced.is_none()
        {
            let reply =
                Self::pressure_reply(review, self.memory.clone(), config, queued, player_hits)?;
            return reply.with_teacher_handoff(remaining.saturating_sub(1));
        }
        let config_for_reply = config;
        let mut config = config.clone();
        config.lab_objective = Some(LabObjective::Pvp);
        config.lab_rollout = true;
        config.lab_split_turns = true;
        config.raid_siege = None;
        config.lab_self_play = None;
        let mut board = queued.clone();
        board.execute_queue(&config, false)?;
        config.lab_search_repair = self.model.lab_search_repair;
        let repair = self.model.lab_search_repair.unwrap_or_default();
        config.lab_pvp_evaluation = match self.model.search_utility {
            RaidSearchUtility::Honor => RaidEvaluationTerms::Honor,
            RaidSearchUtility::Stars => RaidEvaluationTerms::Stars,
            mode => {
                let stars = if matches!(mode, RaidSearchUtility::DistinctAfterStar) {
                    board.pvp_score().map_or(0, |score| score.stars)
                } else {
                    0
                };
                mode.evaluation(board.pvp_honor_terms(&config), stars)
            }
        };
        board.visuals.clear();
        board.log.clear();
        let side = SelfPlaySide::Defence;
        let resolved_history = self.model.lab_resolved_history;
        let mut recorded: BTreeMap<_, _> = if self.memory.resolved_history == resolved_history {
            self.memory.positions.iter().copied().collect()
        } else {
            BTreeMap::new()
        };
        if !resolved_history {
            raid_record_position(&mut recorded, queued, side.other());
        }
        raid_record_position(&mut recorded, &board, side);
        let mut game = RaidGame {
            plies: board.energy.max(1) as usize * 2 - 1,
            board,
            side,
            history: BTreeMap::new(),
            memory: RaidPlanMemory::default(),
        };
        game.memory
            .garrison
            .incoming_hits
            .extend_from_slice(player_hits);
        let mut lab_reply = None;
        if let Some(router) = &self.model.lab_reply_router {
            let mut selected = self.memory.lab_reply.unwrap_or(0);
            if router.rule.review(queued.energy) {
                // Observe a copy. Only the active controller advances the saved history.
                let mut visible = self.memory.lab_visible_pressure.clone().unwrap_or_default();
                visible.observe(queued, &game.board, player_hits);
                selected =
                    router
                        .rule
                        .choose(&raid_course_features(&config, &game, Some(&visible)))?;
            }
            lab_reply = Some(selected);
            if selected > 0 {
                let donor = router
                    .donors
                    .get(selected - 1)
                    .ok_or("Unknown reply donor")?;
                let mut reply = Self {
                    model: donor.clone(),
                    ..self.clone()
                }
                .defence(config_for_reply, queued, player_hits)?;
                reply.memory["lab_reply"] = json!(selected);
                return Ok(reply);
            }
        }
        let (mut root, _) = self_play_root(
            &config,
            &game.board,
            side,
            SelfPlayNode::default(),
            Some(&self.model.policy),
            false,
            &mut SelfPlayRng(0),
        );
        // A vehicle maneuver does not advance energy. Resolve the real queue
        // before scoring the existing legal menu, once per paid reply.
        if let Some(policy) = &self.model.opening_guard
            && (1..=4).contains(&queued.energy)
            && root.edges.len() > 1
        {
            let input = board_teacher_input(
                &config,
                &game.board,
                side,
                root.edges.iter().map(|edge| edge.action),
            );
            for (edge, prior) in root.edges.iter_mut().zip(policy.priors(&input)?) {
                edge.prior = LabSelfPlayPolicy::mix_prior(edge.prior, prior);
            }
        }
        if self.model.lab_board_root_policy {
            board_teacher_evaluate(
                &config,
                &game.board,
                side,
                &mut root.edges,
                Some(&self.model.value),
                true,
            )?;
        }
        let contact = || {
            !player_hits.is_empty()
                || lab_headquarters(&game.board)
                    .is_some_and(|hq| !hq_attackers(&game.board, hq).is_empty())
        };
        let sampling = if matches!(
            self.probe_objective,
            Some(RaidObjectiveGuard::RescueThreshold)
        ) {
            Some(RaidPlanSampling {
                verify_counterplay: false,
                stock_trajectory: false,
                objective_labels: self.probe_objective,
                exchange_labels: false,
            })
        } else {
            self.model.lab_sampling
        };
        let objective_labels = sampling.and_then(|sampling| sampling.objective_labels);
        let exchange_labels = sampling.is_some_and(|sampling| sampling.exchange_labels);
        let sample = sampling.is_some()
            && (match objective_labels {
                Some(RaidObjectiveGuard::RescueThreshold) => true,
                Some(_) => {
                    queued.energy % 2 == 0
                        && raid_objective_in_reach(
                            &game.board,
                            &raid_objective_targets(&game.board),
                        )
                }
                None if exchange_labels => {
                    queued.energy % 3 == 1
                        && (contact() || self_play_under_pressure(&game.board, side))
                }
                None => queued.energy <= 4 || queued.energy % 4 == 0,
            })
            && pvp_last_raider_kill(&config, &game.board)?.is_none();
        let play_stock = sampling.is_some_and(|sampling| sampling.stock_trajectory);
        let analytical = (!play_stock || sample)
            && (self.model.compact_opening_replies == 0
                || queued.energy > i32::from(self.model.compact_opening_replies))
            && match self.model.analytical_plan {
                RaidAnalyticalPlan::Compact => false,
                RaidAnalyticalPlan::Always => true,
                RaidAnalyticalPlan::Contact => contact(),
                RaidAnalyticalPlan::Pressure => {
                    contact()
                        || (self
                            .model
                            .pressure_opening_replies
                            .is_none_or(|replies| queued.energy <= i32::from(replies))
                            && raid_analytical_pressure(&game.board))
                }
            };
        let mut budget = if play_stock && !sample {
            SIEGE_SIMULATIONS
        } else {
            self.model
                .contact_simulations
                .filter(|_| match self.model.analytical_plan {
                    RaidAnalyticalPlan::Contact | RaidAnalyticalPlan::Pressure => analytical,
                    _ => contact(),
                })
                .unwrap_or(self.model.search_simulations)
        };
        let pair_review = self.lab_line_step == Some(RaidLineStep::PlanPair);
        let deeper = self.lab_line_step == Some(RaidLineStep::PlanDeep);
        if pair_review || deeper {
            if budget != 24
                || !self.model.supports_line_courses()
                || self.model.lab_search_repair.is_some()
                || self.lab_line_teacher.is_some()
                || self.lab_attack_prior.is_some()
                || self.forced.is_some()
                || !self.capture_root
            {
                return Err("Planner comparison needs an unassisted compact 24-visit root".into());
            }
            if deeper {
                budget += 8;
            }
        }
        // The verification reserve belongs to this root, not an extra budget.
        // Nominate distinct tactical groups and planner courses before PUCT.
        budget = budget
            .checked_sub(3 * repair.verify)
            .filter(|&b| b > 0)
            .ok_or("Verification exceeds root budget")?;
        let seeds = if repair.coverage > 0 {
            raid_repair_seeds(
                &config,
                &game,
                &root.edges,
                self.memory.course,
                repair.coverage.min(budget),
            )?
        } else {
            Vec::new()
        };
        let mut search = raid_search_context(&config, &mut game.history, &self.model.value);
        search.recorded_history = Some(&recorded);
        if let Some(policy) = self.lab_attack_prior.as_deref() {
            search.reply_policy = Some(policy);
        } else if repair.deep_policy || self.model.search_utility.plays_search_choice() {
            search.reply_policy = Some(&self.model.policy);
        }
        let nominate = analytical && self.model.nominate_compact_plan;
        let objective_model_active = |model: &RaidObjectiveRisk| {
            self.forced.is_none()
                && if model.split_threshold {
                    matches!(
                        self.model.objective_guard,
                        Some(RaidObjectiveGuard::RescueThreshold)
                    ) && !raid_objective_split_targets(&game.board).is_empty()
                } else {
                    raid_objective_in_reach(&game.board, &raid_objective_targets(&game.board))
                }
        };
        let objective_ranker = self
            .model
            .objective_risk
            .as_ref()
            .filter(|model| objective_model_active(model));
        let objective_prior = self
            .model
            .objective_prior
            .as_ref()
            .filter(|(model, _)| objective_model_active(model));
        let first = if sample || nominate || objective_ranker.is_some() || objective_prior.is_some()
        {
            budget.min(SIEGE_SIMULATIONS)
        } else {
            budget
        };
        // A caller that can extend the search still needs the actual tree.
        let fixed_search = first == budget
            && !sample
            && self.probe_hq.is_none()
            && objective_prior.is_none()
            && !matches!(
                self.model.building_guard_refinement,
                RaidBuildingGuardRefinement::Search
            );
        let coverage = fixed_search
            && matches!(
                self.model.search_utility,
                RaidSearchUtility::CoveredStarsPuct
            );
        let mut grouped = self
            .model
            .grouped_root
            .filter(|_| fixed_search && !coverage && objective_ranker.is_none() && !nominate)
            .map(|mode| RaidGroupedRoot::new(&root, mode));
        let rule_mode = self.model.rule_nomination.filter(|mode| {
            self.forced.is_none()
                && !sample
                && grouped.is_none()
                && !coverage
                && (*mode == RaidRuleNomination::Search || analytical && !nominate)
        });
        let rule = rule_mode
            .and_then(|_| raid_rule_nomination(&config, &game.board, player_hits))
            .and_then(|action| root.edges.iter().position(|edge| edge.action == action));
        let seeded = rule.filter(|_| rule_mode == Some(RaidRuleNomination::Search));
        let rule_course = rule.filter(|_| rule_mode == Some(RaidRuleNomination::Course));
        let hierarchy = self
            .model
            .lab_plan_hierarchy
            .filter(|mode| queued.energy <= mode.through);
        // The shared cache does not include the opponent checkpoint.
        let cache_key = if self.lab_attack_prior.is_none()
            && self.model.lab_search_repair.is_none()
            && hierarchy.is_none()
            && fixed_search
            && !coverage
            && grouped.is_none()
            && seeded.is_none()
            && !self.capture_root
            && self.model.lab_plan_reply_visits == 0
        {
            raid_search_cache_key(
                self.model.as_ref(),
                &game.board,
                config.lab_pvp_evaluation,
                budget,
                &recorded,
            )
        } else {
            None
        };
        // A training line exports root moves and visited replies only. A
        // reply policy first runs on the second visit, after expansion.
        let line_search = self.lab_line_step.is_some() && self.lab_line_teacher.is_none();
        let live_search = self.live_search && !self.capture_root && search.reply_policy.is_none();
        // A fixed offline duel also consumes only visited replies. The
        // arena sets up board storage when it installs a rollout mission.
        let offline_search = !self.live_search && !self.capture_root && config.lab_boards.is_some();
        root.defer_leaf_moves = (live_search || line_search || offline_search)
            && fixed_search
            && cache_key.is_none()
            && self.forced.is_none()
            && self.model.lab_search_repair.is_none()
            && self.model.lab_plan_reply_visits == 0
            && !search.solve_terminal
            && !search.verify_replies
            && !search.gumbel_interior
            && self.model.value.reply_threat.is_none()
            && self.model.value.teacher_worker.is_none();
        let mut covered_choice = None;
        let mut line_gumbel = None;
        if !cache_key
            .as_ref()
            .is_some_and(|key| raid_restore_root(key, &mut root))
        {
            // A legal rule proposal spends one of the existing simulations.
            // The search and planner still decide the move.
            if let Some(index) = seeded {
                root.visit(index, &game.board, side, SELF_PLAY_DEPTH, &mut search)?;
            }
            if let Some(mode) = self.model.lab_gumbel_root {
                if !fixed_search || sample || seeded.is_some() || self.lab_line_teacher.is_some() {
                    return Err("Gumbel requires one fixed root budget without other probes".into());
                }
                let capture = matches!(self.lab_line_step, Some(RaidLineStep::PlanTrace))
                    .then_some(self.model.policy.format.as_str());
                let (index, trace) =
                    mode.search(&mut root, &game.board, budget, &mut search, capture)?;
                covered_choice = Some(index);
                line_gumbel = trace;
            } else if coverage {
                let representatives =
                    self_play_root_representatives(&game.board, side, &root.edges, first.min(8));
                let mut eligibility = vec![f64::NEG_INFINITY; root.edges.len()];
                for &index in &representatives {
                    eligibility[index] = 0.;
                }
                let schedule = self_play_gumbel_schedule(first, representatives.len());
                covered_choice = Some(root.gumbel_root_search(
                    &game.board,
                    side,
                    &schedule,
                    &eligibility,
                    &mut search,
                )?);
            } else {
                for &index in &seeds {
                    root.visit(index, &game.board, side, SELF_PLAY_DEPTH, &mut search)?;
                }
                for _ in seeds.len() + usize::from(seeded.is_some())..first {
                    if let Some(grouped) = &mut grouped {
                        grouped.search(&mut root, &game.board, &mut search)?;
                    } else {
                        root.search(&game.board, side, SELF_PLAY_DEPTH, &mut search)?;
                    }
                }
            }
            if let Some(key) = cache_key {
                raid_save_root(key, &root);
            }
        }
        let objective_ranking = objective_ranker.map(|model| RaidObjectiveRanking {
            model,
            baseline: root.select(false, &mut SelfPlayRng(0)),
            retained: self.memory.course,
            search: root
                .edges
                .iter()
                .map(|edge| (edge.visits, edge.total))
                .collect(),
        });
        let shallow = if sample {
            let baseline = root.select(false, &mut SelfPlayRng(0));
            let mut candidates = raid_plan_policy_inputs(
                &config,
                &game,
                &root.edges,
                baseline,
                self.memory.course,
                self.model.plans.has_hq_shortlist(),
            )?;
            let compact = candidates.len();
            if objective_labels.is_some() || exchange_labels {
                let known = candidates.iter().map(|(_, index, _)| *index).collect();
                let extra = raid_objective_rescue_moves(&game.board, &root.edges, &known, 12);
                candidates.extend(raid_plan_policy_features(
                    &config,
                    &game,
                    &root.edges,
                    baseline,
                    self.memory.course,
                    extra,
                )?);
            }
            let moves = candidates
                .into_iter()
                .map(|(_, index, inputs)| (root.edges[index].action, inputs))
                .collect::<Vec<_>>();
            Some((moves, compact))
        } else {
            None
        };
        let compact_decision = if nominate || play_stock && sample {
            let baseline = root.select(false, &mut SelfPlayRng(0));
            let mut course = self.memory.course;
            let edge = raid_plan_policy_choice(
                &config,
                &game,
                &root.edges,
                baseline,
                &mut course,
                &self.model.plans,
            )?;
            Some((edge, course))
        } else {
            None
        };
        let prioritized_objective_defence = if let Some((model, budget_only)) = objective_prior {
            let baseline = root.select(false, &mut SelfPlayRng(0));
            let applied = raid_prioritize_objective_defence(
                &config,
                &game,
                &mut root.edges,
                (baseline, self.memory.course),
                &self.model.plans,
                (model, *budget_only),
            )?;
            if applied {
                budget = budget.max(SIEGE_GUARD_SIMULATIONS);
            }
            applied
        } else {
            false
        };
        if first < budget {
            let mut search = raid_search_context(&config, &mut game.history, &self.model.value);
            search.recorded_history = Some(&recorded);
            if let Some(policy) = self.lab_attack_prior.as_deref() {
                search.reply_policy = Some(policy);
            } else if self.model.search_utility.plays_search_choice() {
                search.reply_policy = Some(&self.model.policy);
            }
            for _ in first..budget {
                root.search(&game.board, side, SELF_PLAY_DEPTH, &mut search)?;
            }
        }
        let baseline = covered_choice.unwrap_or_else(|| {
            grouped.as_ref().map_or_else(
                || root.select(false, &mut SelfPlayRng(0)),
                |grouped| grouped.select(&root),
            )
        });
        let mut course = self.memory.course;
        let mut course_replies = 0;
        let mut course_reviewed = self.memory.course_reviewed;
        let mut early_reviewed = self.memory.early_reviewed;
        let overlay = (if game.plies < RAID_EARLY_PRESSURE_LIMIT {
            self.model
                .early_override
                .as_ref()
                .or(self.model.hq_override.as_ref())
        } else {
            self.model.hq_override.as_ref()
        })
        .filter(|overlay| overlay.scope != RaidOverrideScope::AnalyticalCounterplay);
        let continued = if self.memory.course_replies > 0
            && let Some(previous) = course
            && root.edges.len() > 1
            && pvp_last_raider_kill(&config, &game.board)?.is_none()
        {
            raid_course_action(
                &config,
                &game.board,
                &game.memory.garrison,
                &root.edges,
                previous,
            )?
        } else {
            None
        };
        let mut plan_predictions = Vec::new();
        let mut native_choice = None;
        let trace_plan =
            matches!(self.lab_line_step, Some(RaidLineStep::PlanTrace)) || pair_review || deeper;
        let teacher_offer = matches!(self.lab_line_step, Some(RaidLineStep::TeacherOffer));
        let probe_menu = self
            .lab_line_teacher
            .as_ref()
            .is_some_and(|t| t.menu_visits.is_some());
        if probe_menu && !self.model.supports_line_courses() {
            return Err("Menu visits require the compact planner".into());
        }
        if teacher_offer && (!self.lab_line_follow_course || !self.model.supports_line_courses()) {
            return Err("A teacher offer requires a course-aware compact planner".into());
        }
        let follow_course = self.lab_line_follow_course
            && !trace_plan
            && !matches!(
                self.lab_line_step,
                None | Some(RaidLineStep::Stock | RaidLineStep::PlanTrace)
            );
        let mut line_plan = (self.model.lab_gumbel_root.is_none()
            && (trace_plan || follow_course || probe_menu))
            .then(Vec::new);
        let mut chosen = if self.model.lab_gumbel_root.is_some() {
            course = Some(DefenceCourse::Tactical);
            baseline
        } else if let Some(mode) = hierarchy
            && self.forced.is_none()
            && root.edges.len() > 1
            && pvp_last_raider_kill(&config, &game.board)?.is_none()
        {
            let mut history = std::mem::take(&mut game.history);
            let mut stage = raid_search_context(&config, &mut history, &self.model.value);
            stage.recorded_history = Some(&recorded);
            if let Some(policy) = self.lab_attack_prior.as_deref() {
                stage.reply_policy = Some(policy);
            } else if self.model.search_utility.plays_search_choice() {
                stage.reply_policy = Some(&self.model.policy);
            }
            let (selected_course, index) = mode.search(
                &game,
                &mut root,
                &mut stage,
                &self.model.plans,
                baseline,
                course,
            )?;
            game.history = history;
            course = Some(selected_course);
            index
        } else if self.model.search_utility.plays_search_choice() {
            baseline
        } else if let Some(index) = continued {
            course_replies = self.memory.course_replies - 1;
            index
        } else if let Some(override_model) = overlay
            && (override_model.course_replies.is_none() || !course_reviewed && contact())
            && (!override_model.scope.single_review() || !course_reviewed)
            && (override_model.scope != RaidOverrideScope::EarlyPressure || !early_reviewed)
            && let Some(candidates) = raid_override_offers(
                &config,
                &game,
                &root.edges,
                baseline,
                course,
                &self.model.plans,
                override_model.scope,
            )?
        {
            let mut selected = candidates.anchor;
            let mut best = override_model.threshold;
            let offers = candidates.alternatives.len();
            if override_model.scope == RaidOverrideScope::EarlyPressure {
                early_reviewed = true;
            } else {
                course_reviewed |= override_model.scope.single_review();
            }
            for (proposal, inputs) in candidates.alternatives {
                if override_model.course_replies.is_some() {
                    if proposal.0 == DefenceCourse::Tactical {
                        continue;
                    }
                    course_reviewed = true;
                }
                let score = override_model.score(&inputs);
                if score > best {
                    best = score;
                    selected = proposal;
                }
            }
            if selected != candidates.anchor
                && override_model.protect_buildings
                && raid_opens_unanswered_building_attack(
                    &config,
                    &game.board,
                    root.edges[candidates.anchor.1].action,
                    root.edges[selected.1].action,
                    RaidBuildingGuardScope::All,
                )?
            {
                selected = candidates.anchor;
            }
            let changed = selected != candidates.anchor;
            // An accepted opening move changes the later tactical trajectory.
            course_reviewed |= changed && override_model.scope == RaidOverrideScope::EarlyPressure;
            native_choice = Some((offers, changed.then_some(root.edges[selected.1].action)));
            if changed {
                course_replies = override_model.course_replies.unwrap_or_default();
            }
            course = (!changed || !override_model.reset_opening_course).then_some(selected.0);
            selected.1
        } else if analytical {
            let plan_key = cache_key
                .filter(|_| {
                    !nominate
                        && rule_course.is_none()
                        && !self.model.trace_analytical_plan
                        && !self.capture_root
                        && self.model.deployment_attacker_reply_simulations.is_none()
                        && matches!(
                            self.model.analytical_replies,
                            RaidPlanSearchMode::Siege { shortlist: false }
                        )
                })
                .map(|key| raid_plan_cache_key(key, course, player_hits));
            if let Some((edge, retained)) = plan_key.as_ref().and_then(raid_read_plan) {
                course = retained;
                edge
            } else {
                let edge = raid_plan_choice(
                    &config,
                    &self.model.value,
                    &game,
                    &root.edges,
                    baseline,
                    &mut course,
                    RaidPlanOptions {
                        mode: self.model.analytical_replies,
                        extra_course: compact_decision
                            .filter(|_| nominate)
                            .map(|(edge, course)| (course.unwrap_or(DefenceCourse::Tactical), edge))
                            .or_else(|| rule_course.map(|edge| (DefenceCourse::Tactical, edge))),
                        search_attacker_reply: self
                            .model
                            .deployment_attacker_reply_simulations
                            .filter(|_| queued.energy == 1)
                            .map(|budget| (&self.model.policy, budget)),
                        outcome_ranker: None,
                        trace: (self.model.trace_analytical_plan || self.capture_root)
                            .then_some(&mut plan_predictions),
                    },
                )?
                .edge;
                if let Some(key) = plan_key {
                    raid_save_plan(key, edge, course);
                }
                edge
            }
        } else {
            raid_plan_policy_observed(
                &config,
                &game,
                &root.edges,
                baseline,
                &mut course,
                &self.model.plans,
                line_plan.as_mut(),
            )?
        };
        let line_review = if pair_review {
            let mut verify = raid_search_context(&config, &mut game.history, &self.model.value);
            verify.recorded_history = Some(&recorded);
            Some(raid_review_pair(
                &mut root,
                &game.board,
                &mut verify,
                line_plan
                    .as_deref()
                    .ok_or("Missing planner comparison menu")?,
                &mut chosen,
                &mut course,
            )?)
        } else {
            None
        };
        if (pair_review || deeper) && root.visits != 32 {
            return Err("Unexpected planner comparison visit count".into());
        }
        if self.model.lab_plan_reply_visits > 0
            && chosen != baseline
            && pvp_last_raider_kill(&config, &game.board)?.is_none()
        {
            let mut verify = raid_search_context(&config, &mut game.history, &self.model.value);
            verify.recorded_history = Some(&recorded);
            verify.reply_policy = self.model.lab_plan_reply_policy.as_ref();
            for _ in 0..self.model.lab_plan_reply_visits {
                for index in [chosen, baseline] {
                    root.visit(index, &game.board, side, SELF_PLAY_DEPTH, &mut verify)?;
                }
            }
            if raid_verified_defence_value(&root.edges[baseline])
                > raid_verified_defence_value(&root.edges[chosen])
            {
                chosen = baseline;
                course = Some(DefenceCourse::Tactical);
            }
        }
        let mut lab_course = self.memory.lab_course.clone();
        let mut lab_reviewed_phases = self.memory.lab_reviewed_phases;
        let mut lab_visible_pressure = self.memory.lab_visible_pressure.clone();
        // Per-raid memory is copied on a fork. The shared search and plan caches
        // contain only the stock decisions, never this intervention.
        let mut window_used = self.memory.lab_history_window_used;
        let mut lab_history_progress = self.memory.lab_history_progress;
        let mut window_action = None;
        let mut captured_history_courses = None;
        let mut history_reference = None;
        let mut window_limit = None;
        let mut mix_action = None;
        let planner = (chosen, course);
        let budget_before = self
            .model
            .lab_afterstates
            .iter()
            .find_map(|step| match step.timing {
                RaidAfterstateTiming::Window { max_changes, .. } => Some(if window_used {
                    0
                } else {
                    max_changes.saturating_sub(lab_history_progress.map_or(0, |p| p.changes))
                }),
                _ => None,
            });
        let mut lab_elapsed_courses = self.memory.lab_elapsed_courses.clone();
        // Observe the attack once. All candidate actions share this pre-reply history.
        if self.model.lab_capture_pressure
            || self
                .model
                .lab_afterstates
                .iter()
                .any(|step| step.tracks_history(queued.energy, window_used))
            || lab_course.is_none()
                && (self.model.lab_course.is_some_and(|course| course.temporal)
                    || self
                        .model
                        .lab_course_selector
                        .as_ref()
                        .is_some_and(|selector| selector.temporal)
                    || self.injected_course.is_some_and(|course| course.temporal))
        {
            lab_visible_pressure
                .get_or_insert_with(RaidVisiblePressure::default)
                .observe(queued, &game.board, player_hits);
        }
        if let Some(scorer) = self
            .model
            .lab_afterstates
            .iter()
            .find(|entry| entry.ready(queued.energy, &self.memory))
            && self.forced.is_none()
            && root.edges.len() > 1
            && pvp_last_raider_kill(&config, &game.board)?.is_none()
        {
            let mut pair = match &scorer.value {
                RaidAfterstateValue::History(model) if self.history_choice.is_none() => {
                    model.pair_menu(queued.energy, budget_before.unwrap_or(0))
                }
                _ => None,
            };
            let mut cost = |index: usize,
                            fallback: Option<&history_afterstate::HistoryValue>|
             -> Result<f64, String> {
                let mut after = game.board.clone();
                self_play_apply(&config, &mut after, side, root.edges[index].action)?;
                let payout = raid_official_payout(&config, &after);
                if let Some(menu) = &mut pair {
                    let action = root.edges[index].action;
                    let mut x = raid_afterstate_inputs(&config, &after, &self.model.value);
                    lab_visible_pressure
                        .as_ref()
                        .ok_or("Missing observed attack history")?
                        .extend(&mut x);
                    return menu.record(
                        action,
                        payout.map(|p| p.stars),
                        x,
                        history_afterstate::local_inputs(&game.board, action),
                    );
                }
                if let Some(payout) = payout {
                    return Ok(match &scorer.value {
                        RaidAfterstateValue::History(model) => model.cost(payout.stars),
                        RaidAfterstateValue::Standard(_) => f64::from(payout.stars),
                    });
                }
                match &scorer.value {
                    RaidAfterstateValue::Standard(model) => {
                        let probabilities = model
                            .pvp_probabilities(&config, &after, SelfPlaySide::Attack)
                            .ok_or("Missing afterstate distribution")?;
                        Ok(probabilities[1] + 2. * probabilities[2] + 3. * probabilities[3])
                    }
                    RaidAfterstateValue::History(model) => fallback.unwrap_or(model).score(
                        &config,
                        &game.board,
                        root.edges[index].action,
                        &after,
                        &self.model.value,
                        lab_visible_pressure
                            .as_ref()
                            .ok_or("Missing observed attack history")?,
                    ),
                }
            };
            let reference = chosen;
            let mut candidates = raid_plan_policy_courses(
                &config,
                &game,
                &root.edges,
                baseline,
                self.memory.course,
            )?;
            if let RaidAfterstateValue::History(model) = &scorer.value {
                model.extend_courses(&root.edges, reference, &mut candidates);
                if scorer.is_window() {
                    history_reference = Some((root.edges[reference].action, course));
                }
                if self.capture_afterstates {
                    captured_history_courses = Some(candidates.clone());
                }
            }
            if let Some((action, requested_course)) = self.history_choice {
                if action != root.edges[reference].action {
                    let &(label, index) = candidates
                        .iter()
                        .find(|&&(_, i)| root.edges[i].action == action)
                        .ok_or("History choice is outside the window shortlist")?;
                    chosen = index;
                    course = Some(label);
                }
                if requested_course.is_some() && requested_course != course {
                    return Err("History choice has the wrong course".into());
                }
            } else {
                let review = match &scorer.value {
                    RaidAfterstateValue::History(model) => model.review.as_deref(),
                    _ => None,
                };
                let mut select =
                    |fallback: Option<&history_afterstate::HistoryValue>| -> Result<_, String> {
                        let mut best = (reference, course);
                        let mut ties = Vec::new();
                        let mut cutoff = cost(reference, fallback)? - scorer.margin;
                        for &(next_course, index) in &candidates {
                            if index == reference {
                                continue;
                            }
                            let score = cost(index, fallback)?;
                            if score < cutoff {
                                best = (index, Some(next_course));
                                cutoff = score;
                                ties.clear();
                            } else if score == cutoff
                                && best.0 != reference
                                && review.is_some_and(|r| r.ties_only)
                            {
                                ties.push((index, Some(next_course)));
                            }
                        }
                        // A tie with the stock threshold never qualifies. Compare
                        // actual commands only after the final minimum is known.
                        if let Some(review) = review {
                            for next in ties {
                                let action = root.edges[next.0].action;
                                let previous = root.edges[best.0].action;
                                if action != previous
                                    && review.accepts(
                                        &config,
                                        &game.board,
                                        &self.model.value,
                                        action,
                                        previous,
                                    )?
                                {
                                    best = next;
                                }
                            }
                        }
                        Ok(best)
                    };
                let mut proposed = select(None)?;
                mix_action = Some(root.edges[proposed.0].action);
                if let Some(review) = review.filter(|r| !r.ties_only) {
                    let alternative = match &review.fallback {
                        Some(other) => select(Some(other))?,
                        None => (reference, course),
                    };
                    if !review.accepts(
                        &config,
                        &game.board,
                        &self.model.value,
                        root.edges[proposed.0].action,
                        root.edges[alternative.0].action,
                    )? {
                        proposed = alternative;
                    }
                }
                if let Some(menu) = pair {
                    let mix = root.edges[proposed.0].action;
                    let action = menu.choose(mix, scorer.margin)?;
                    if action == root.edges[reference].action {
                        proposed = (reference, course);
                    } else if action != mix {
                        let &(label, index) = candidates
                            .iter()
                            .find(|&&(_, i)| root.edges[i].action == action)
                            .ok_or("Pair selection left the candidate menu")?;
                        proposed = (index, Some(label));
                    }
                }
                (chosen, course) = proposed;
            }
            if let RaidAfterstateTiming::Window { max_changes, .. } = scorer.timing {
                window_limit = Some(max_changes);
            }
        }
        if repair.verify > 0 && self.forced.is_none() && self.history_choice.is_none() {
            let mut verify = raid_search_context(&config, &mut game.history, &self.model.value);
            verify.recorded_history = Some(&recorded);
            if repair.deep_policy {
                verify.reply_policy = Some(&self.model.policy);
            }
            let options = [
                (chosen, course),
                planner,
                (baseline, Some(DefenceCourse::Tactical)),
            ];
            let checked =
                raid_verify_finalists(&mut root, &game.board, &mut verify, options, repair)?;
            if pvp_last_raider_kill(&config, &game.board)?.is_none() {
                (chosen, course) = checked;
            }
        }
        if let Some(max_changes) = window_limit
            && root.edges[chosen].action != root.edges[planner.0].action
        {
            window_action = Some((root.edges[chosen].action, max_changes));
        }
        if self.history_choice.is_some() && history_reference.is_none() {
            return Err("History choice requires an eligible window reply".into());
        }
        if let Some(spatial) = &self.model.lab_spatial_choice
            && spatial.active(queued.energy)
            && self.forced.is_none()
            && root.edges.len() > 1
            && pvp_last_raider_kill(&config, &game.board)?.is_none()
        {
            let score = |index: usize| -> Result<f64, String> {
                let after = raid_project_objective_action(
                    &config,
                    &game.board,
                    side,
                    root.edges[index].action,
                )?;
                spatial.score(&config, &after)
            };
            let original = score(chosen)?;
            let mut best = original;
            let mut seen = BTreeSet::from([chosen]);
            for (next_course, index) in
                raid_plan_policy_courses(&config, &game, &root.edges, baseline, self.memory.course)?
            {
                if !seen.insert(index) {
                    continue;
                }
                let candidate = score(index)?;
                if candidate < best && spatial.improves(candidate, original) {
                    best = candidate;
                    chosen = index;
                    course = Some(next_course);
                    course_replies = 0;
                }
            }
        }
        let mut searched_building_guard = false;
        if let Some(scope) = self.model.guard_building_plan
            && chosen != baseline
            && matches!(
                root.edges[chosen].action,
                SelfPlayAction::Move { .. } | SelfPlayAction::Charge { .. }
            )
            && raid_opens_unanswered_building_attack(
                &config,
                &game.board,
                root.edges[baseline].action,
                root.edges[chosen].action,
                scope,
            )?
        {
            let planned = root.edges[chosen].action;
            let baseline_action = root.edges[baseline].action;
            let affordable = |action| match action {
                SelfPlayAction::Move { actor, .. } | SelfPlayAction::Charge { actor, .. } => {
                    raid_uncompensated_guard_loss(&config, &game.board, planned, action, actor)
                        .map(|loses_guard| !loses_guard)
                }
                _ => Ok(true),
            };
            let refinement = self.model.building_guard_refinement;
            let fallback = if matches!(refinement, RaidBuildingGuardRefinement::Direct)
                || affordable(baseline_action)?
            {
                Some(baseline)
            } else if matches!(refinement, RaidBuildingGuardRefinement::Search) {
                searched_building_guard = true;
                let mut search = raid_search_context(&config, &mut game.history, &self.model.value);
                search.recorded_history = Some(&recorded);
                for _ in budget..SIEGE_GUARD_SIMULATIONS {
                    root.search(&game.board, side, SELF_PLAY_DEPTH, &mut search)?;
                }
                let deeper = root.select(false, &mut SelfPlayRng(0));
                let action = root.edges[deeper].action;
                if deeper != chosen
                    && affordable(action)?
                    && !raid_opens_unanswered_building_attack(
                        &config,
                        &game.board,
                        baseline_action,
                        action,
                        scope,
                    )?
                {
                    Some(deeper)
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(fallback) = fallback {
                chosen = fallback;
                course = None;
                course_replies = 0;
            }
        }
        if analytical
            && !course_reviewed
            && let Some(overlay) = self
                .model
                .hq_override
                .as_ref()
                .filter(|overlay| overlay.scope == RaidOverrideScope::AnalyticalCounterplay)
            && pvp_last_raider_kill(&config, &game.board)?.is_none()
        {
            let anchor = (course.unwrap_or(DefenceCourse::Tactical), chosen);
            let mut seen = BTreeSet::from([chosen]);
            let mut candidates = vec![anchor];
            candidates.extend(
                raid_defence_courses(&config, &game, &root.edges, baseline, self.memory.course)?
                    .into_iter()
                    .filter(|(_, index)| seen.insert(*index)),
            );
            let mut inputs = raid_plan_policy_features(
                &config,
                &game,
                &root.edges,
                baseline,
                self.memory.course,
                candidates,
            )?
            .into_iter();
            let (_, _, reference) = inputs
                .next()
                .ok_or("Missing analytical counterplay reference")?;
            let mut best = overlay.threshold;
            let mut offers = 0;
            for (proposal_course, index, features) in inputs {
                offers += 1;
                let pair = [reference.as_slice(), features.as_slice()].concat();
                let score = overlay.score(&pair);
                if score > best {
                    best = score;
                    chosen = index;
                    course = Some(proposal_course);
                }
            }
            course_reviewed = chosen != anchor.1;
            native_choice = Some((offers, course_reviewed.then_some(root.edges[chosen].action)));
        }
        if self.forced.is_none()
            && (!play_stock || sample)
            && let Some(mode) = self.model.tactical_exchange
            && let Some(review) = raid_tactical_exchange_choice(
                &config,
                &game,
                &root.edges,
                [chosen, baseline],
                if self.model.tactical_ranker.is_some() {
                    self.memory.course
                } else {
                    course
                },
                mode,
                &self.model,
            )?
        {
            if let Some((defence_course, reply)) = review.reply {
                chosen = reply;
                if !mode.retains_plan() {
                    course = Some(defence_course);
                    course_replies = 0;
                }
            }
            native_choice = Some((
                review.offers,
                review.reply.map(|(_, index)| root.edges[index].action),
            ));
        }
        let mut objective_reply = false;
        if self.forced.is_none()
            && let Some(horizon) = self.probe_objective.or(self.model.objective_guard)
            && let Some(review) = raid_objective_guard_choice(
                &config,
                &game,
                &root.edges,
                [chosen, baseline],
                course,
                horizon,
                objective_ranking.as_ref(),
            )?
        {
            if let Some((defence_course, reply)) = review.reply {
                objective_reply = true;
                chosen = reply;
                course = Some(defence_course);
                course_replies = 0;
            }
            native_choice = Some((
                review.offers,
                review.reply.map(|(_, index)| root.edges[index].action),
            ));
        }
        if !self.model.lab_course_schedule.is_empty() && self.forced.is_none() {
            let mut upcoming = None;
            let current = lab_course
                .as_ref()
                .and_then(|state| state.selected_plan)
                .and_then(|plan| {
                    self.model
                        .lab_course_schedule
                        .iter()
                        .position(|option| option.phase == plan.phase)
                });
            for (index, &plan) in self.model.lab_course_schedule.iter().enumerate() {
                let bit = plan.phase.mask();
                if lab_reviewed_phases & bit == 0
                    && plan.phase.reached(&config, &game, queued.energy, contact())
                {
                    lab_reviewed_phases |= bit;
                    if current.is_none_or(|active| index > active) {
                        upcoming = Some(plan);
                    }
                }
            }
            if let Some(plan) = upcoming {
                lab_elapsed_courses.extend(lab_course.take());
                lab_course = Some(RaidLabCourseState {
                    entry: raid_position_key(&self_play_position(&game.board, side)),
                    energy: queued.energy,
                    features: Vec::new(),
                    replies: 0,
                    changed: 0,
                    selected_plan: Some(plan),
                });
            }
        }
        if let Some(plan) = self.injected_course
            && self.forced.is_none()
            && lab_course.is_none()
        {
            lab_course = Some(RaidLabCourseState {
                entry: raid_position_key(&self_play_position(&game.board, side)),
                energy: queued.energy,
                features: raid_course_features(&config, &game, lab_visible_pressure.as_ref()),
                replies: 0,
                changed: 0,
                selected_plan: Some(plan),
            });
        }
        if lab_course.is_none()
            && self.forced.is_none()
            && let Some(selector) = &self.model.lab_course_selector
        {
            let mut features = None;
            for model in &selector.phases {
                let bit = model.phase.mask();
                if lab_reviewed_phases & bit != 0
                    || !model
                        .phase
                        .reached(&config, &game, queued.energy, contact())
                {
                    continue;
                }
                lab_reviewed_phases |= bit;
                let inputs = features.get_or_insert_with(|| {
                    raid_course_features(&config, &game, lab_visible_pressure.as_ref())
                });
                if inputs.len() != selector.inputs() {
                    return Err("Native defence course feature width changed".into());
                }
                if let Some(plan) = selector.choose(model, inputs) {
                    lab_course = Some(RaidLabCourseState {
                        entry: raid_position_key(&self_play_position(&game.board, side)),
                        energy: queued.energy,
                        features: inputs.clone(),
                        replies: 0,
                        changed: 0,
                        selected_plan: Some(plan),
                    });
                    break;
                }
            }
        }
        if let Some(plan) = self
            .model
            .lab_course
            .or_else(|| lab_course.as_ref().and_then(|state| state.selected_plan))
            && self.forced.is_none()
        {
            if lab_course.is_none() && plan.phase.reached(&config, &game, queued.energy, contact())
            {
                lab_course = Some(RaidLabCourseState {
                    entry: raid_position_key(&self_play_position(&game.board, side)),
                    energy: queued.energy,
                    features: raid_course_features(&config, &game, lab_visible_pressure.as_ref()),
                    replies: 0,
                    changed: 0,
                    selected_plan: None,
                });
            }
            if let Some(state) = &mut lab_course
                && state.replies < plan.replies
            {
                state.replies += 1;
                let retained = (state.replies > 1).then_some(self.memory.course).flatten();
                if !(objective_reply
                    && matches!(plan.intent, RaidLabCourseIntent::GuardScreenRoutes))
                    && pvp_last_raider_kill(&config, &game.board)?.is_none()
                    && let Some((intent, index)) = raid_lab_course_choice(
                        &config,
                        &game,
                        &root,
                        [chosen, baseline],
                        retained,
                        plan.intent,
                        &self.model,
                    )?
                {
                    state.changed += u8::from(chosen != index);
                    chosen = index;
                    course = Some(intent);
                    course_replies = 0;
                }
            }
        }
        let mut selected = root.edges[chosen].action;
        let headquarters_save = if self.probe_hq.is_some_and(|probe| probe.headquarters_proof) {
            archive_headquarters_save(
                &config,
                &game,
                &root.edges,
                chosen,
                &BTreeSet::from([chosen]),
            )?
        } else {
            None
        };
        let hq_probes = if let Some((proposal, proposed_course)) =
            self.probe_hq.and_then(|probe| probe.comparison)
        {
            let index = root
                .edges
                .iter()
                .position(|edge| edge.action == proposal)
                .ok_or("Counterplay comparison requires a legal defensive action")?;
            let proposed_course = proposed_course.unwrap_or(DefenceCourse::Tactical);
            let candidates = vec![
                (course.unwrap_or(DefenceCourse::Tactical), chosen),
                (proposed_course, index),
            ];
            let inputs = raid_plan_policy_features(
                &config,
                &game,
                &root.edges,
                baseline,
                self.memory.course,
                candidates,
            )?
            .into_iter()
            .flat_map(|(_, _, inputs)| inputs)
            .collect();
            vec![RaidNativeHqProbe {
                proposal,
                course: proposed_course,
                inputs,
                nominations: Vec::new(),
                headquarters_save: false,
            }]
        } else if let Some(probe) = self.probe_hq
            && (if probe.headquarters_proof {
                headquarters_save.is_some()
            } else {
                probe.contact_depth.is_none() || contact()
            })
            && let Some(mut offers) = raid_override_offers(
                &config,
                &game,
                &root.edges,
                baseline,
                self.memory.course,
                &self.model.plans,
                probe.scope,
            )?
        {
            if root.edges[offers.anchor.1].action != selected {
                return Err(
                    "The native teacher and live Siege disagree on the reference action".into(),
                );
            }
            if probe.courses_only {
                offers
                    .alternatives
                    .retain(|&((course, _), _)| course != DefenceCourse::Tactical);
            }
            if let Some(save) = headquarters_save
                && !offers
                    .alternatives
                    .iter()
                    .any(|&((_, index), _)| index == save)
            {
                let save_course = DefenceCourse::Tactical;
                let mut features = raid_plan_policy_features(
                    &config,
                    &game,
                    &root.edges,
                    baseline,
                    self.memory.course,
                    vec![offers.anchor, (save_course, save)],
                )?
                .into_iter();
                let (_, _, mut inputs) = features
                    .next()
                    .ok_or("Missing headquarters reference features")?;
                let (_, _, proposal) = features
                    .next()
                    .ok_or("Missing headquarters save features")?;
                inputs.extend(proposal);
                offers.alternatives.push(((save_course, save), inputs));
            }
            let mut nominations = Vec::new();
            if probe.scope == RaidOverrideScope::Shortlist && !offers.alternatives.is_empty() {
                let mut spent = budget;
                for depth in [96, probe.contact_depth.unwrap_or(96)] {
                    if depth <= spent {
                        continue;
                    }
                    let mut search =
                        raid_search_context(&config, &mut game.history, &self.model.value);
                    search.recorded_history = Some(&recorded);
                    for _ in spent..depth {
                        root.search(&game.board, side, SELF_PLAY_DEPTH, &mut search)?;
                    }
                    let deeper = root.select(false, &mut SelfPlayRng(0));
                    let mut teacher_course = self.memory.course;
                    let choice = raid_plan_choice(
                        &config,
                        &self.model.value,
                        &game,
                        &root.edges,
                        deeper,
                        &mut teacher_course,
                        RaidPlanOptions {
                            mode: RaidPlanSearchMode::Siege { shortlist: false },
                            extra_course: None,
                            search_attacker_reply: None,
                            outcome_ranker: None,
                            trace: None,
                        },
                    )?
                    .edge;
                    nominations.push((depth, choice));
                    spent = depth;
                }
                if probe.contact_depth.is_none() {
                    // The original experiment starts at the first replacement
                    // PUCT96 proposes from within the shortlist.
                    if let Some(&(_, choice)) = nominations.first()
                        && let Some(index) = offers
                            .alternatives
                            .iter()
                            .position(|((_, edge), _)| *edge == choice)
                    {
                        offers.alternatives.swap(0, index);
                    } else {
                        offers.alternatives.clear();
                    }
                }
            }
            if !probe.all_candidates {
                offers.alternatives.truncate(1);
            }
            offers
                .alternatives
                .into_iter()
                .map(|((course, index), inputs)| RaidNativeHqProbe {
                    proposal: root.edges[index].action,
                    course,
                    inputs,
                    nominations: nominations
                        .iter()
                        .filter_map(|&(depth, pick)| (pick == index).then_some(depth))
                        .collect(),
                    headquarters_save: headquarters_save == Some(index),
                })
                .collect()
        } else {
            Vec::new()
        };
        if let Some((forced, next_course)) = self.forced
            && (forced != selected || next_course.is_some())
        {
            if !root.edges.iter().any(|edge| edge.action == forced) {
                return Err("Forced native defender action is illegal at the recorded turn".into());
            }
            selected = forced;
            course = next_course;
            course_replies = 0;
        }
        let plan_sample =
            if let Some((moves, compact)) = shallow.filter(|(moves, _)| moves.len() > 1) {
                let teacher = moves.iter().position(|(action, _)| *action == selected);
                let stock = moves
                    .iter()
                    .take(compact)
                    .enumerate()
                    .map(|(i, (_, inputs))| (i, self.model.plans.logits(inputs.iter())[0]))
                    .reduce(|old, new| if new.1 > old.1 { new } else { old })
                    .expect("A sampled defence has multiple choices")
                    .0;
                let counterplay = if sampling.is_some_and(|sampling| sampling.verify_counterplay)
                    && teacher.is_some_and(|choice| choice != stock)
                {
                    let review = |action| -> Result<_, String> {
                        let payable_stars = raid_payable_after_reply(&config, &game, action)?;
                        let (attacker_wins, guard_loss) =
                            raid_immediate_guard_loss(&config, &game.board, action)?;
                        Ok(RaidNativePlanReply {
                            payable_stars,
                            attacker_wins,
                            guard_loss,
                        })
                    };
                    Some(RaidNativePlanCounterplay {
                        stock: review(moves[stock].0)?,
                        teacher: review(selected)?,
                    })
                } else {
                    None
                };
                Some(RaidNativePlanSample {
                    objectives: objective_labels
                        .map(|horizon| raid_objective_labels(&config, &game, &moves, horizon))
                        .transpose()?,
                    exchanges: exchange_labels
                        .then(|| {
                            moves
                                .iter()
                                .map(|(action, _)| {
                                    let after = raid_project_objective_action(
                                        &config,
                                        &game.board,
                                        side,
                                        *action,
                                    )?;
                                    raid_tactical_exchange_score(
                                        &config,
                                        &after,
                                        &game.board,
                                        RaidTacticalExchange::Immediate,
                                        &mut 1_800,
                                    )
                                    .map(|score| score.map(|value| value.clamp(-1., 1.)))
                                })
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .transpose()?,
                    features: moves.into_iter().map(|(_, inputs)| inputs).collect(),
                    teacher,
                    stock,
                    counterplay,
                })
            } else {
                None
            };
        if play_stock && let Some((edge, compact_course)) = compact_decision {
            selected = root.edges[edge].action;
            course = compact_course;
        }
        if let Some(replies) = self.model.lab_early_teacher_replies
            && self.forced.is_none()
            && queued.energy <= i32::from(replies)
        {
            let incumbent = root
                .edges
                .iter()
                .position(|edge| edge.action == selected)
                .ok_or("The opening teacher needs the Mini reply in its root")?;
            let teacher = raid_early_teacher_choice(
                &config,
                &self.model.value,
                &game,
                &root.edges,
                incumbent,
                baseline,
            )?;
            if teacher != incumbent {
                selected = root.edges[teacher].action;
                course = None;
                course_replies = 0;
            }
        }
        let mut lab_teacher_review = self.memory.lab_teacher_review.clone();
        if let Some(review) = &self.model.lab_paired_teacher
            && self.forced.is_none()
            && queued.energy <= i32::from(review.gate.opening_replies)
            && !matches!(lab_teacher_review, Some(RaidLabTeacherReview::Compared))
        {
            let teacher_memory = match lab_teacher_review.take() {
                Some(RaidLabTeacherReview::Matching(memory)) => *memory,
                _ => SiegeMemory::default(),
            };
            let teacher =
                Self::pressure_reply(review, teacher_memory, &config, queued, player_hits)?;
            if selected == teacher.selected {
                let memory =
                    serde_json::from_value(teacher.memory).map_err(|error| error.to_string())?;
                lab_teacher_review = Some(RaidLabTeacherReview::Matching(memory));
            } else {
                lab_teacher_review = Some(RaidLabTeacherReview::Compared);
                let position = |action| root.edges.iter().position(|edge| edge.action == action);
                let current =
                    position(selected).ok_or("The compact reply is missing from its root")?;
                let proposal = position(teacher.selected)
                    .ok_or("The pressure reply is missing from the shared position")?;
                let candidates = vec![
                    (course.unwrap_or(DefenceCourse::Tactical), current),
                    (DefenceCourse::Tactical, proposal),
                ];
                let inputs = raid_plan_policy_features(
                    &config,
                    &game,
                    &root.edges,
                    baseline,
                    self.memory.course,
                    candidates,
                )?
                .into_iter()
                .flat_map(|(_, _, input)| input)
                .collect::<Vec<_>>();
                if review.gate.comparison.score(&inputs) > review.gate.comparison.threshold {
                    if let Some(replies) =
                        review.gate.handoff_replies.filter(|&replies| replies > 1)
                    {
                        return teacher.with_teacher_handoff(replies - 1);
                    }
                    selected = teacher.selected;
                    course = None;
                    course_replies = 0;
                }
            }
        }
        if let Some(forecast) = &self.model.lab_reply_forecast
            && self.forced.is_none()
            && game.board.pvp_score().is_some_and(|s| s.stars == 0)
            && pvp_last_raider_kill(&config, &game.board)?.is_none()
        {
            // Search statistics are read-only here, including when a cached root was restored.
            let alternative = root.edges[baseline].action;
            if selected != alternative {
                let mut scoring = config.clone();
                scoring.lab_pvp_evaluation = RaidEvaluationTerms::Stars;
                let cost = |action| {
                    forecast.attack_value(&scoring, &game.board, action, &self.model.value)
                };
                if cost(alternative)? + forecast.margin < cost(selected)? {
                    selected = alternative;
                    course = Some(DefenceCourse::Tactical);
                    course_replies = 0;
                }
            }
        }
        let board_sample = (self.model.lab_board_samples
            && (queued.energy < 5 || queued.energy % 3 == 0)
            && root.edges.iter().any(|edge| edge.visits > 0))
        .then(|| RaidBoardSample {
            input: board_teacher_input(
                &config,
                &game.board,
                side,
                root.edges.iter().map(|edge| edge.action),
            ),
            visits: root.edges.iter().map(|edge| edge.visits).collect(),
        });
        let pressure_sample = self.model.lab_capture_pressure.then(|| RaidPressureSample {
            energy: queued.energy,
            entry: raid_position_key(&self_play_position(&game.board, side)),
            phases: [
                RaidLabCoursePhase::FourthReply,
                RaidLabCoursePhase::ObjectiveApproach,
                RaidLabCoursePhase::FirstStar,
            ]
            .into_iter()
            .filter(|phase| phase.reached(&config, &game, queued.energy, false))
            .collect(),
            features: raid_course_features(&config, &game, lab_visible_pressure.as_ref()),
        });
        let mut afterstate_offers = Vec::new();
        if self.capture_afterstates {
            let mut offers = match captured_history_courses {
                Some(courses) => courses,
                None => raid_plan_policy_courses(
                    &config,
                    &game,
                    &root.edges,
                    baseline,
                    self.memory.course,
                )?,
            };
            // An analytical reference can lie outside the compact plan shortlist.
            if let Some((action, label)) = history_reference
                && !offers.iter().any(|&(_, i)| root.edges[i].action == action)
            {
                let i = root
                    .edges
                    .iter()
                    .position(|edge| edge.action == action)
                    .ok_or("History reference is missing from its root")?;
                offers.push((label.unwrap_or(DefenceCourse::Tactical), i));
            }
            for (label, index) in offers {
                let action = root.edges[index].action;
                let mut after = game.board.clone();
                self_play_apply(&config, &mut after, side, action)?;
                let x = raid_afterstate_inputs(&config, &after, &self.model.value);
                afterstate_offers.push((
                    label,
                    action,
                    x,
                    raid_official_payout(&config, &after).map(|p| p.stars),
                ));
            }
        }
        if self
            .history_choice
            .is_some_and(|(requested, _)| requested != selected)
        {
            return Err("A subsequent controller replaced the history choice".into());
        }
        let history_inputs = self
            .capture_afterstates
            .then(|| {
                lab_visible_pressure.as_ref().map(|pressure| {
                    let mut inputs = Vec::with_capacity(RAID_PRESSURE_FEATURES);
                    pressure.extend(&mut inputs);
                    inputs
                })
            })
            .flatten();
        // Legacy branches replace only the command. Course-aware probes also
        // reproduce the memory the compact ranker would commit for its choice.
        let line_stock = self.lab_line_step.map(|_| selected);
        let mut teacher_target = None;
        if let Some(teacher) = &self.lab_line_teacher {
            let probe = RaidTeacherRoot {
                config: &config,
                board: &game.board,
                model: &self.model,
                attack_prior: self
                    .lab_teacher_prior
                    .as_deref()
                    .or(self.lab_attack_prior.as_deref()),
                recorded: &recorded,
                stock: selected,
                baseline: root.edges[baseline].action,
                menu: line_plan.as_deref(),
                native: &root.edges,
            };
            let (action, target) = probe.search(teacher)?;
            teacher_target = target;
            if let Some(inspection) = teacher_target
                .as_mut()
                .and_then(|t| t.teacher.as_mut())
                .and_then(|t| t.inspection.as_mut())
            {
                let menu = line_plan.as_mut().ok_or("Missing compact planner trace")?;
                inspection.contenders = raid_plan_tactical_offers(
                    &config,
                    &game,
                    &root.edges,
                    baseline,
                    self.memory.course,
                    &self.model.plans,
                    raid_plan_contender_indices(&root.edges, menu),
                )?;
                // Only explicit offers may select diagnostic contenders.
                if matches!(self.lab_line_step, Some(RaidLineStep::Offer { .. })) {
                    menu.extend_from_slice(&inspection.contenders);
                }
            }
            if self.lab_line_step.is_some_and(RaidLineStep::uses_teacher)
                && pvp_last_raider_kill(&config, &game.board)?.is_none()
            {
                if teacher_offer && action != selected {
                    let menu = line_plan.as_mut().ok_or("Missing compact planner trace")?;
                    if !menu.iter().any(|o| o.action == action) {
                        let index = root
                            .edges
                            .iter()
                            .position(|edge| edge.action == action)
                            .ok_or("Teacher action missing from native root")?;
                        menu.extend(raid_plan_tactical_offers(
                            &config,
                            &game,
                            &root.edges,
                            baseline,
                            self.memory.course,
                            &self.model.plans,
                            [index],
                        )?);
                    }
                }
                selected = action;
            }
        }
        if let Some(step) = self.lab_line_step {
            if !step.uses_teacher() {
                selected = step.choose(&config, &game, &root.edges, selected, baseline)?;
            } else if self.lab_line_teacher.is_none() {
                return Err("Teacher action without search".into());
            }
        }
        let line_offered = if follow_course {
            let offers = line_plan.as_deref().ok_or("Missing planner menu")?;
            raid_line_follow_course(
                self.lab_line_step.ok_or("Missing defence line step")?,
                line_stock.ok_or("Missing stock reply")?,
                selected,
                offers,
                &mut course,
            )?
        } else {
            None
        };
        let (action, support) = self_play_defence_plan(&config, &game.board, selected)?;
        if resolved_history {
            // Only a fully executed answer produces an attacker-to-move state.
            let mut after = game.board.clone();
            self_play_apply(&config, &mut after, side, selected)?;
            if self_play_terminal(&after).is_none() {
                raid_record_position(&mut recorded, &after, side.other());
            }
        }
        // A later teacher, forced action or veto must not spend an unused change.
        if let Some((action, max_changes)) = window_action
            && action == selected
        {
            let changes = lab_history_progress.map_or(1, |p| p.changes + 1);
            window_used = changes >= max_changes;
            lab_history_progress = (!window_used).then_some(RaidWindowProgress {
                changes,
                last_reply: queued.energy as u16, // Eligible replies are within a u16 window.
            });
        }
        let memory = SiegeMemory {
            positions: recorded.into_iter().collect(),
            resolved_history,
            course,
            course_replies,
            course_reviewed,
            early_reviewed,
            lab_course,
            lab_reviewed_phases,
            lab_visible_pressure,
            lab_history_window_used: window_used,
            lab_history_progress,
            lab_reply,
            lab_elapsed_courses,
            lab_teacher_review,
        };
        Ok(RaidSiegeDecision {
            action,
            support,
            memory: json!(memory),
            selected,
            puct_choice: root.edges[baseline].action,
            hq_probes,
            searched_building_guard,
            prioritized_objective_defence,
            native_review: native_choice.map(|(offers, replacement)| RaidNativeReview {
                offers,
                applied: replacement == Some(selected),
            }),
            plan_sample,
            board_sample,
            pressure_sample,
            plan_predictions,
            root: self.capture_root.then(|| RaidRootCoverage {
                line_plan: line_plan.filter(|_| !follow_course || teacher_offer),
                line_review,
                line_gumbel,
                line_stock,
                line_offered,
                line_search_target: if self.lab_line_teacher.is_some() {
                    teacher_target
                } else {
                    line_stock
                        .filter(|_| {
                            self.lab_line_visits
                                && matches!(
                                    self.model.policy.format.as_str(),
                                    ENTITY_FINISH_POLICY | ENTITY_CONTEXT_POLICY
                                )
                        })
                        .and_then(|stock| {
                            raid_line_search_target(
                                &config,
                                &game.board,
                                &self.model.policy.format,
                                &root.edges,
                                stock,
                                3,
                            )
                        })
                },
                // Recreate the policy's input on the pre-command board, even
                // for final planner actions that the search never visited.
                line_policy_inputs: line_stock.map(|_| {
                    let position = SelfPlayPolicyPosition::new(&game.board, side);
                    PolicyInputContext::new(&self.model.policy.format, &config, &position)
                        .with_features(&position, selected, <[f32]>::to_vec)
                }),
                line_inputs: line_stock.map(|_| {
                    let mut inputs =
                        self_play_reply_value_inputs(&game.board, side, &self.model.value);
                    inputs.extend(raid_objective_inputs(&config, &game.board, side));
                    inputs
                }),
                history_reference,
                mix_action,
                selected_course: course,
                budget_before,
                history_inputs,
                before_reply: self.capture_afterstates.then(|| Box::new(game.board)),
                afterstate_offers,
                puct_choice: root.edges[baseline].action,
                simulation_depths: {
                    let mut counts = Vec::new();
                    raid_leaf_depths(&root, 1, &mut counts);
                    counts
                },
                visited_replies_to_selected: root
                    .edges
                    .iter()
                    .find(|edge| edge.action == selected)
                    .into_iter()
                    .flat_map(raid_visited_replies)
                    .map(|reply| reply.action)
                    .collect(),
                candidates: root
                    .edges
                    .iter()
                    .map(|edge| RaidRootCandidate {
                        action: edge.action,
                        visits: edge.visits,
                        prior: edge.prior,
                    })
                    .collect(),
            }),
        })
    }
}

/// Run an archived player command through the same complete turn as the PvP server.
/// The experiment stores and reloads the defender's memory after each reply.
#[derive(Clone)]
struct RaidNativeDefence<'a> {
    config: Config,
    model: Option<&'a std::sync::Arc<RaidSiegeModel>>,
}

impl<'a> RaidNativeDefence<'a> {
    fn new(
        base: &Config,
        model: Option<&'a std::sync::Arc<RaidSiegeModel>>,
    ) -> Result<Self, String> {
        let mut config = base.clone();
        config.lab_objective = None;
        config.lab_split_turns = false;
        config.lab_rollout = false;
        config.lab_self_play = None;
        config.raid_siege = None;
        if let Some(model) = model {
            configure_siege_turn(&mut config, model.clone(), None, false)?;
        }
        Ok(Self { config, model })
    }

    fn force(
        &mut self,
        action: SelfPlayAction,
        course: Option<DefenceCourse>,
    ) -> Result<(), String> {
        let ai = self
            .config
            .raid_siege
            .as_mut()
            .ok_or("Forced replies need a native compact defender")?;
        ai.forced = Some((action, course));
        Ok(())
    }

    fn apply_probe(&mut self, probe: RaidAuditProbe) -> Result<(), String> {
        if !probe.history_choice {
            return self.force(probe.action, probe.course);
        }
        let ai = self
            .config
            .raid_siege
            .as_mut()
            .ok_or("History choice needs native Siege")?;
        if !ai
            .model
            .lab_afterstates
            .iter()
            .any(RaidAfterstate::is_window)
            || ai.model.lab_paired_teacher.is_some()
            || ai.model.lab_reply_router.is_some()
            || ai.forced.is_some()
        {
            return Err("History choice needs a single history window controller".into());
        }
        ai.history_choice = Some((probe.action, probe.course));
        Ok(())
    }

    fn probe(&mut self, options: RaidNativeProbeOptions) -> Result<(), String> {
        let ai = self
            .config
            .raid_siege
            .as_mut()
            .ok_or("HQ probes need Siege")?;
        ai.probe_hq = Some(options);
        Ok(())
    }

    fn probe_objective(&mut self, guard: RaidObjectiveGuard) -> Result<(), String> {
        let ai = self
            .config
            .raid_siege
            .as_mut()
            .ok_or("Objective probes need Siege")?;
        ai.probe_objective = Some(guard);
        Ok(())
    }

    fn capture_root(&mut self) -> Result<(), String> {
        let ai = self
            .config
            .raid_siege
            .as_mut()
            .ok_or("Root coverage needs Siege")?;
        ai.capture_root = true;
        Ok(())
    }

    fn inject_course(&mut self, plan: RaidLabCourse) -> Result<(), String> {
        let ai = self
            .config
            .raid_siege
            .as_mut()
            .ok_or("Archive courses need Siege")?;
        if ai.memory.lab_course.is_some() || plan.replies == 0 {
            return Err("An archive branch needs a new, nonempty defence course".into());
        }
        ai.injected_course = Some(plan);
        Ok(())
    }

    fn memory(&self) -> Option<SiegeMemory> {
        self.config
            .raid_siege
            .as_ref()
            .map(|turn| turn.memory.clone())
    }

    fn resume(&mut self, memory: SiegeMemory) -> Result<(), String> {
        let ai = self
            .config
            .raid_siege
            .as_mut()
            .ok_or("Resuming memory needs Siege")?;
        ai.memory = memory;
        Ok(())
    }

    fn turn(
        &mut self,
        board: &mut Battle,
        play: impl FnOnce(&Config, &mut Battle) -> Result<bool, String>,
    ) -> Result<Option<RaidDefenceReport>, String> {
        if !play(&self.config, board)? {
            return Err("The native PvP engine rejected the attacker command".into());
        }
        self.finish_turn(board)
    }

    // Archive lines are individual orders. Keep the same defence memory
    // across a volley and its free moves until the garrison actually plays.
    fn replay_order(
        &mut self,
        board: &mut Battle,
        command: &crate::mission::Command,
    ) -> Result<Option<RaidDefenceReport>, String> {
        let free = board.maneuvering().is_some();
        let energy = board.energy;
        if !replay_archive_attack(&self.config, board, command)? {
            return Err("The native PvP engine rejected the attacker command".into());
        }
        if free && board.energy != energy {
            return Err("A free maneuver changed the energy cost".into());
        }
        if board.maneuvering().is_some() {
            if board.take_raid_defence_report().is_some() {
                return Err("Garrison replied before the end of the maneuver queue".into());
            }
            return Ok(None);
        }
        self.finish_turn(board)
    }

    fn finish_turn(&mut self, board: &mut Battle) -> Result<Option<RaidDefenceReport>, String> {
        let mut report = board.take_raid_defence_report();
        if let Some(report) = &mut report
            && let Some(model) = self.model
        {
            if !report.model || report.memory.is_none() {
                return Err("Native compact defence fell back to the rule-based defender".into());
            }
            configure_siege_turn(&mut self.config, model.clone(), report.memory.take(), false)?;
        }
        if report.is_none() && board.result.is_none() {
            return Err("A nonterminal native PvP turn did not record a defensive reply".into());
        }
        Ok(report)
    }
}

#[derive(Deserialize)]
struct RaidNativeRecordedStep {
    command: crate::mission::Command,
    energy: i32,
    result: Option<String>,
    observed: Vec<(String, i32, i32, i32)>,
}

impl RaidNativeRecordedStep {
    fn matches(&self, board: &Battle) -> bool {
        board.energy == self.energy
            && board.result == self.result
            && board.units.len() == self.observed.len()
            && board
                .units
                .iter()
                .zip(&self.observed)
                .all(|(u, (uid, x, y, hp))| u.uid == *uid && u.cell() == [*x, *y] && u.hp == *hp)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RaidNativeReplayAudit {
    None,
    Cold,
    SplitThreshold,
    SplitReplies,
    SplitApproach,
    GarrisonReplies,
    GarrisonOracle,
    Attrition,
    AttritionBothSides,
    BoardTrajectory,
    AttackPressure,
    WithdrawalDecisions,
    ManeuverDecisions,
    SearchCoverage,
    CourseBranches,
}

#[derive(Serialize)]
struct RaidArchiveForce {
    stars: u32,
    mobile_units: usize,
    mobile_attack: i64,
    attack_mobile_units: usize,
}

impl RaidArchiveForce {
    fn capture(board: &Battle) -> Result<Self, String> {
        let score = board
            .pvp_score()
            .ok_or("Archive attrition requires a PvP position")?;
        let mut force = Self {
            stars: score.stars,
            mobile_units: 0,
            mobile_attack: 0,
            attack_mobile_units: 0,
        };
        for unit in &board.units {
            if unit.kind != "unit"
                || unit.hp <= 0
                || unit.pending
                || unit.speed <= 0
                || unit.attack <= 0
            {
                continue;
            }
            if unit.own {
                force.attack_mobile_units += 1;
            } else if unit.enemy {
                force.mobile_units += 1;
                force.mobile_attack += i64::from(unit.attack);
            }
        }
        Ok(force)
    }
}

#[derive(Serialize)]
struct RaidArchiveAttritionFrame {
    #[serde(flatten)]
    force: RaidArchiveForce,
    features: Vec<f64>,
    prior: [f64; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<usize>,
}

impl RaidArchiveAttritionFrame {
    fn capture(
        config: &Config,
        board: &Battle,
        value: &LabSelfPlayValue,
        side: SelfPlaySide,
        command: Option<usize>,
    ) -> Result<Self, String> {
        let mut features = self_play_reply_value_inputs(board, side, value);
        features.extend(raid_objective_inputs(config, board, side));
        let prior = value
            .pvp_probabilities(config, board, side)
            .ok_or("Archive attrition requires a PvP value distribution")?;
        Ok(Self {
            force: RaidArchiveForce::capture(board)?,
            features,
            prior,
            command,
        })
    }
}

fn raid_audit_split_approach(
    config: &Config,
    model: &std::sync::Arc<RaidSiegeModel>,
    before: &Battle,
    memory: Option<&SiegeMemory>,
    original: SelfPlayAction,
    commands: [&crate::mission::Command; 2],
    current: u32,
) -> Result<Value, String> {
    let mut intermediate = before.clone();
    if !replay_archive_attack(config, &mut intermediate, commands[0])? {
        return Err("Archived approach could not replay its first attack".into());
    }
    let edges = self_play_action_candidates(config, &intermediate, SelfPlaySide::Defence, true);
    let anchor = edges
        .iter()
        .position(|edge| edge.action == original)
        .ok_or("Archived approach is missing its original defence action")?;
    let choices = raid_objective_rescue_moves(&intermediate, &edges, &BTreeSet::from([anchor]), 12);
    let mut observations = Vec::new();
    for (course, index) in choices {
        let action = edges[index].action;
        let mut branch = before.clone();
        let mut defender = RaidNativeDefence::new(config, Some(model))?;
        if let Some(memory) = memory {
            defender.resume(memory.clone())?;
        }
        defender.force(action, Some(course))?;
        defender.turn(&mut branch, |config, board| {
            replay_archive_attack(config, board, commands[0])
        })?;
        if let Some(payout) = raid_official_payout(config, &branch) {
            observations.push(json!({"action": action, "course": course, "payout": payout}));
            continue;
        }
        if !replay_archive_attack(&defender.config, &mut branch, commands[1])? {
            observations
                .push(json!({"action": action, "course": course, "archived_attack_blocked": true}));
            continue;
        }
        defender.finish_turn(&mut branch)?;
        let ceiling = raid_objective_attack_ceiling(
            config,
            &branch,
            current,
            RaidObjectiveGuard::RescueThreshold,
        )?;
        let material =
            raid_counterplay_reply_risk_for_board(config, &branch, SelfPlaySide::Attack)?;
        observations.push(json!({"action": action, "course": course, "stars": ceiling,
                                 "material": material.attacker_material}));
    }
    Ok(json!({"original": original, "alternatives": observations}))
}

#[derive(Deserialize)]
struct RaidNativeReplayFork {
    command: usize,
    action: SelfPlayAction,
    course: Option<DefenceCourse>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidArchiveCoursePoint {
    command: usize,
    phase: RaidLabCoursePhase,
}

fn raid_course_branches(
    runner: &RaidMatch<'_>,
    model: &std::sync::Arc<RaidSiegeModel>,
    checkpoint: (RaidGame, SiegeMemory),
    play: impl Fn(&Config, &mut Battle) -> Result<bool, String>,
    point: RaidArchiveCoursePoint,
    traced_reply: Option<SelfPlayAction>,
    attack_budget: usize,
) -> Result<Value, String> {
    let mut branches = Vec::new();
    for (name, intent) in [
        ("mini", None),
        ("hold_objectives", Some(RaidLabCourseIntent::HoldObjectives)),
        ("intercept", Some(RaidLabCourseIntent::Intercept)),
        ("exchange", Some(RaidLabCourseIntent::Exchange)),
    ] {
        let mut line = RaidSettlementLine::restore(runner.config, model, &checkpoint)?;
        if let Some(intent) = intent {
            line.defender.inject_course(RaidLabCourse {
                phase: point.phase,
                intent,
                replies: 8,
                temporal: true,
            })?;
        }
        if !line.play_recorded_command(&play, traced_reply.filter(|_| intent.is_none()))? {
            return Err("A course rejected the shared attack command".into());
        }
        let native_memory = line
            .defender
            .memory()
            .ok_or("Missing defensive course memory")?;
        if intent.is_some() && native_memory.lab_course.is_none() {
            return Err("A course requires a nonterminal defensive reply".into());
        }
        branches.push((name, line.game, native_memory));
    }
    let value = runner.value;
    let policy = runner.policy;
    let attackers = std::iter::once((
        "stress_attack",
        RaidPilot::StressAttack(value, policy, attack_budget),
    ))
    .chain(RaidAttackStrategy::ALL.into_iter().map(|plan| {
        (
            plan.label(),
            RaidPilot::StrategicAttack(value, policy, attack_budget, plan),
        )
    }));
    let mut profiles = BTreeMap::new();
    for (style, attack) in attackers {
        let runner = RaidMatch {
            pilots: [attack, RaidPilot::NativeDefence(Some(model))],
            measure_defence: false,
            ..runner.clone()
        };
        let mut matches = BTreeMap::new();
        for (name, game, memory) in &branches {
            let result = runner.play_resumed(
                game.clone(),
                RaidResume {
                    native_memory: Some(memory.clone()),
                    ..Default::default()
                },
                RaidObservers {
                    repetition_challenges: 1,
                    ..Default::default()
                },
            )?;
            matches.insert(
                *name,
                json!({"played": result, "headquarters_destroyed": result.headquarters_destroyed}),
            );
        }
        profiles.insert(style, matches);
    }
    Ok(json!({"command": point.command, "phase": point.phase, "outcomes": profiles}))
}

fn raid_audit_split_settlement(
    config: &Config,
    model: &std::sync::Arc<RaidSiegeModel>,
    branches: [(&Battle, Option<SiegeMemory>); 2],
) -> Result<Value, String> {
    let (value, policy) = (&model.value, &model.policy);
    let mut scores = serde_json::Map::new();
    let attackers = std::iter::once(("stress_attack", RaidPilot::StressAttack(value, policy, 96)))
        .chain(RaidAttackStrategy::ALL.into_iter().map(|plan| {
            (
                plan.label(),
                RaidPilot::StrategicAttack(value, policy, 96, plan),
            )
        }));
    for (name, attacker) in attackers {
        let mut outcomes = Vec::new();
        for (board, memory) in &branches {
            let plies = usize::try_from(board.energy).map_err(|error| error.to_string())? * 2;
            let runner = RaidMatch {
                attack_export: Default::default(),
                config,
                value,
                policy,
                budget: 96,
                limit: 640.max(plies + 320),
                pilots: [attacker, RaidPilot::NativeDefence(Some(model))],
                measure_defence: false,
                force_defence: Vec::new(),
                opening_probe: false,
            };
            let game = RaidGame {
                board: (*board).clone(),
                side: SelfPlaySide::Attack,
                plies,
                history: BTreeMap::new(),
                memory: RaidPlanMemory::default(),
            };
            outcomes.push(runner.play_resumed(
                game,
                RaidResume {
                    native_memory: memory.clone(),
                    ..Default::default()
                },
                RaidObservers {
                    settle_at_stop: true,
                    ..Default::default()
                },
            )?);
        }
        scores.insert(
            name.into(),
            json!({"reference": outcomes[0], "candidate": outcomes[1]}),
        );
    }
    Ok(Value::Object(scores))
}

fn raid_audit_garrison_replies(
    config: &Config,
    model: &std::sync::Arc<RaidSiegeModel>,
    before: &Battle,
    memory: Option<&SiegeMemory>,
    command: &crate::mission::Command,
    audit: RaidNativeReplayAudit,
) -> Result<Value, String> {
    let mut replies = serde_json::Map::new();
    let modes = if audit == RaidNativeReplayAudit::GarrisonOracle {
        [
            (
                "protected",
                RaidObjectiveGuard::GarrisonOracle {
                    protect_trade: true,
                },
            ),
            (
                "unrestricted",
                RaidObjectiveGuard::GarrisonOracle {
                    protect_trade: false,
                },
            ),
        ]
    } else {
        [
            (
                "shortlist",
                RaidObjectiveGuard::EndgameThreshold {
                    verify: false,
                    small_attack: false,
                },
            ),
            (
                "certified",
                RaidObjectiveGuard::EndgameThreshold {
                    verify: true,
                    small_attack: false,
                },
            ),
        ]
    };
    for (name, mode) in modes {
        let mut branch = before.clone();
        let mut defence = RaidNativeDefence::new(config, Some(model))?;
        if let Some(memory) = memory {
            defence.resume(memory.clone())?;
        }
        defence.probe_objective(mode)?;
        let reply = defence
            .turn(&mut branch, |config, board| {
                replay_archive_attack(config, board, command)
            })?
            .ok_or("The archived garrison check needs a defensive response")?;
        replies.insert(
            name.into(),
            json!({
                "action": reply.action,
                "course": defence.memory().and_then(|memory| memory.course),
                "offers": reply.native_review.map_or(0, |review| review.offers),
                "applied": reply.native_review.is_some_and(|review| review.applied),
            }),
        );
    }
    Ok(Value::Object(replies))
}

// Compare equivalent commands by their board effects. In particular, AttackAll
// can have the same effect as selecting one of several individual shooters.
fn raid_recorded_reply_coverage(
    config: &Config,
    board: &Battle,
    command: &crate::mission::Command,
    root: &RaidRootCoverage,
    reply_policy: Option<&LabSelfPlayPolicy>,
) -> Result<Value, String> {
    use crate::mission::Command;
    let target = match command {
        Command::Attack(_, uid) | Command::AttackFrom(_, uid, _) | Command::AttackAll(uid) => {
            board.index(uid)
        }
        _ => None,
    };
    let mut observed = board.clone();
    if !replay_archive_attack(config, &mut observed, command)? {
        return Err("Archived attacker command rejected on the split board".into());
    }
    let equivalent = |action| -> Result<bool, String> {
        let possible = match action {
            SelfPlayAction::Shot { target: t, .. } | SelfPlayAction::Charge { target: t, .. } => {
                Some(t) == target
            }
            SelfPlayAction::Move { actor, cell } => matches!(command, Command::Move(uid, to)
                if board.units[actor].uid == *uid && to.map(|n| n + OFFSET) == cell),
            SelfPlayAction::Hold => matches!(command, Command::Skip),
            SelfPlayAction::Finish => matches!(command, Command::FinishPvp),
        };
        if !possible {
            return Ok(false);
        }
        let mut after = board.clone();
        Ok(self_play_apply_attacker(config, &mut after, action)?
            && after.result == observed.result
            && after.energy == observed.energy
            && after.units.len() == observed.units.len()
            && after.units.iter().zip(&observed.units).all(|(a, b)| {
                a.uid == b.uid
                    && a.hp == b.hp
                    && a.cell() == b.cell()
                    && a.own == b.own
                    && a.damaged == b.damaged
            }))
    };
    let mut visited = false;
    for &action in &root.visited_replies_to_selected {
        if equivalent(action)? {
            visited = true;
            break;
        }
    }
    let mut generated = visited;
    if !visited && !matches!(command, Command::Surrender) {
        let moves = matches!(command, Command::Move(..) | Command::Skip);
        for edge in self_play_action_candidates(config, board, SelfPlaySide::Attack, moves) {
            if equivalent(edge.action)? {
                generated = true;
                break;
            }
        }
    }
    let mut report = json!({"visited": visited, "generated": generated, "surrender": matches!(command, Command::Surrender),
        "targets_hq": target.is_some_and(|t| board.units[t].id == 1000), "depths": root.simulation_depths,
        "root_actions": root.candidates.len(),
        "visited_root_actions": root.candidates.iter().filter(|e| e.visits>0).count()});
    if let Some(policy) = reply_policy {
        // Generate the same complete list regardless of the recorded command.
        // Match equivalent commands only after the ranks are fixed.
        let mut node = SelfPlayNode::default();
        node.expand(config, board, SelfPlaySide::Attack);
        let edges = &node.edges;
        let priors = policy.archived_reply_priors(config, board, edges);
        let rank = |scores: &[f64], prefer_hq: bool| -> Result<Option<usize>, String> {
            let priority = |i: usize| {
                prefer_hq
                    && match edges[i].action {
                        SelfPlayAction::Shot { target, .. }
                        | SelfPlayAction::Charge { target, .. } => board.units[target].id == 1000,
                        _ => false,
                    }
            };
            let mut order: Vec<_> = (0..edges.len()).collect();
            order.sort_by(|&a, &b| {
                priority(b)
                    .cmp(&priority(a))
                    .then_with(|| scores[b].total_cmp(&scores[a]))
            });
            for (i, index) in order.into_iter().enumerate() {
                if equivalent(edges[index].action)? {
                    return Ok(Some(i + 1));
                }
            }
            Ok(None)
        };
        let raw: Vec<_> = edges.iter().map(|edge| edge.prior).collect();
        report["reply_ranks"] = json!({
            "actions": edges.len(),
            "heuristic": rank(&raw, false)?,
            "archive": rank(&priors, false)?,
            "hq_first": rank(&priors, true)?,
        });
    }
    Ok(report)
}

// Fork the real turn, including simultaneous fire and support. A negative result
// covers every move offered to this defender and every direct one-command HQ strike.
fn raid_immediate_hq_escape(
    config: &Config,
    before: &Battle,
    defender: &RaidNativeDefence<'_>,
    step: &RaidNativeRecordedStep,
    stock: &Battle,
    root: &RaidRootCoverage,
    lethal: bool,
) -> Result<Value, String> {
    let hq = lab_headquarters(stock)
        .and_then(|u| stock.index(&u.uid))
        .ok_or("Missing headquarters")?;
    let mut fuel = 1_000_000;
    let threatened = |board: &Battle, fuel: &mut usize| {
        if lethal {
            hq_can_fall(config, board, hq, 1, fuel)
        } else if board.units[hq].hp <= 0 || board.units[hq].damaged {
            Ok(true)
        } else if board.result.is_some() {
            Ok(false)
        } else {
            let actors = hq_attackers(board, &board.units[hq]);
            hq_attack_exists(config, board, hq, &actors, fuel, |_, _| Ok(true))
        }
    };
    if !threatened(stock, &mut fuel)? {
        return Ok(json!({"status":"stock_not_threatened"}));
    }
    for (i, candidate) in root.candidates.iter().enumerate() {
        let mut branch = before.clone();
        let mut variant = defender.clone();
        variant.force(candidate.action, None)?;
        let report = variant.turn(&mut branch, |c, b| {
            replay_archive_attack(c, b, &step.command)
        })?;
        if report.and_then(|r| r.action) != Some(candidate.action) {
            return Ok(json!({"status":"unverified_action","checked":i}));
        }
        match threatened(&branch, &mut fuel) {
            Ok(false) => {
                return Ok(json!({"status":"escape","action":candidate.action,"checked":i+1}));
            }
            Ok(true) => {}
            Err(e) if e == HQ_PROBE_LIMIT => {
                return Ok(json!({"status":"proof_limit","checked":i}));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(json!({"status":"forced_next_shot","checked":root.candidates.len()}))
}

/// Verify that the lab can reproduce a sequence of live PvP responses.
pub fn replay_native_siege(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    output: impl std::io::Write,
    model: &std::sync::Arc<RaidSiegeModel>,
    audit: RaidNativeReplayAudit,
) -> Result<(), String> {
    replay_native_siege_with_policy(scene, source, output, model, audit, None)
}

/// Rank archived attacker replies without changing the defender or its search.
pub fn replay_native_siege_with_policy(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    model: &std::sync::Arc<RaidSiegeModel>,
    audit: RaidNativeReplayAudit,
    reply_policy: Option<&LabSelfPlayPolicy>,
) -> Result<(), String> {
    if reply_policy.is_some() && audit != RaidNativeReplayAudit::SearchCoverage {
        return Err("Reply ranking requires a search coverage audit".into());
    }
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "kebab-case")]
    enum RecordedDefender {
        #[default]
        #[serde(rename = "siege-mini-v2-puct24")]
        MiniSiege,
        #[serde(rename = "siege-mix-v4-131226")]
        MixV4,
        #[serde(rename = "siege-g2-131226")]
        G2,
        #[serde(rename = "siege-g15-171226")]
        G15,
        #[serde(rename = "siege-spatial-g15-v1")]
        SpatialG15,
        RuleBased,
    }

    #[derive(Deserialize)]
    struct Request {
        raid: usize,
        mission: Mission,
        start: Battle,
        steps: Vec<RaidNativeRecordedStep>,
        fork: Option<RaidNativeReplayFork>,
        #[serde(default)]
        recorded_defender: RecordedDefender,
        #[serde(default)]
        garrison_commands: BTreeSet<usize>,
        #[serde(default)]
        hq_escape_commands: BTreeSet<usize>,
        #[serde(default)]
        hq_hit_escape_commands: BTreeSet<usize>,
        #[serde(default)]
        course_points: Vec<RaidArchiveCoursePoint>,
    }

    let mut config = raid_experiment_config(scene)?;
    let compare_cold = audit == RaidNativeReplayAudit::Cold;
    let audit_split_threshold = matches!(
        audit,
        RaidNativeReplayAudit::SplitThreshold
            | RaidNativeReplayAudit::SplitReplies
            | RaidNativeReplayAudit::SplitApproach
    );
    let audit_split_replies = audit == RaidNativeReplayAudit::SplitReplies;
    let audit_split_approach = audit == RaidNativeReplayAudit::SplitApproach;
    let audit_garrison = matches!(
        audit,
        RaidNativeReplayAudit::GarrisonReplies | RaidNativeReplayAudit::GarrisonOracle
    );
    let capture_both = audit == RaidNativeReplayAudit::AttritionBothSides;
    let capture_attrition = capture_both || audit == RaidNativeReplayAudit::Attrition;
    let capture_board = audit == RaidNativeReplayAudit::BoardTrajectory;
    let capture_pressure = audit == RaidNativeReplayAudit::AttackPressure;
    let capture_maneuvers = audit == RaidNativeReplayAudit::ManeuverDecisions;
    let course_branches = audit == RaidNativeReplayAudit::CourseBranches;
    let io_error = |error: std::io::Error| error.to_string();
    let mut mix_v4 = None;
    let mut g2 = None;
    let mut g15 = None;
    let mut spatial_g15 = None;
    for line in source.lines() {
        let Request {
            raid,
            mission,
            mut start,
            steps,
            fork,
            recorded_defender,
            garrison_commands,
            hq_escape_commands,
            hq_hit_escape_commands,
            course_points,
        } = serde_json::from_str(&line.map_err(io_error)?).map_err(|error| error.to_string())?;
        if mission.mission != start.mission
            || start.energy != 0
            || start.phase != "battle"
            || start.pvp.is_none()
            || start.result.is_some()
            || !start.queue.is_empty()
            || fork
                .as_ref()
                .is_some_and(|fork| !(1..=steps.len()).contains(&fork.command))
            || (audit_garrison
                && (garrison_commands.len() > 4
                    || garrison_commands
                        .iter()
                        .any(|command| !(1..=steps.len()).contains(command))))
            || (hq_escape_commands.union(&hq_hit_escape_commands).any(|i| {
                audit != RaidNativeReplayAudit::SearchCoverage || !(1..steps.len()).contains(i)
            }))
            || (capture_maneuvers && fork.is_some())
            || (!course_branches && !course_points.is_empty())
            || (course_branches
                && (course_points.is_empty()
                    || course_points.len() > 3
                    || course_points
                        .iter()
                        .any(|point| !(1..=steps.len()).contains(&point.command))))
        {
            return Err(format!(
                "Raid {raid}: expected the recorded position after deployment"
            ));
        }
        config
            .missions
            .insert(start.mission.clone(), mission.into());
        let recorded_model = match recorded_defender {
            RecordedDefender::MiniSiege => Some(model),
            RecordedDefender::MixV4 => {
                if mix_v4.is_none() {
                    mix_v4 = Some(std::sync::Arc::new(RaidSiegeModel::mix_v4_131226()?));
                }
                mix_v4.as_ref()
            }
            RecordedDefender::G2 => {
                if g2.is_none() {
                    g2 = Some(std::sync::Arc::new(RaidSiegeModel::g2_131226()?));
                }
                g2.as_ref()
            }
            RecordedDefender::G15 => {
                if g15.is_none() {
                    g15 = Some(std::sync::Arc::new(RaidSiegeModel::g15_171226()?));
                }
                g15.as_ref()
            }
            RecordedDefender::SpatialG15 => {
                if spatial_g15.is_none() {
                    spatial_g15 = Some(std::sync::Arc::new(RaidSiegeModel::spatial_g15_v1()?));
                }
                spatial_g15.as_ref()
            }
            RecordedDefender::RuleBased => {
                if !matches!(
                    audit,
                    RaidNativeReplayAudit::None | RaidNativeReplayAudit::WithdrawalDecisions
                ) || fork.is_some()
                {
                    return Err("This audit needs a recorded Siege defender".into());
                }
                None
            }
        };
        let mut defender = RaidNativeDefence::new(&config, recorded_model)?;
        // Forks, cold controls and feature extraction follow this raid's defender.
        let model = recorded_model.unwrap_or(model);
        let mut replies = 0;
        let mut cold_changes = Vec::new();
        let mut split_checks = 0;
        let mut split_threats = Vec::new();
        let mut garrison_checks = Vec::new();
        let mut previous: Option<(Battle, Option<SiegeMemory>, SelfPlayAction)> = None;
        let mut settlement = None;
        let deployment = capture_attrition
            .then(|| RaidArchiveForce::capture(&start))
            .transpose()?;
        let mut defence_frames = Vec::new();
        let mut attack_frames = Vec::new();
        let mut board_frames = Vec::new();
        let mut pressure_frames = Vec::new();
        let mut pressure_commands = Vec::new();
        let mut withdrawal_decisions = Vec::new();
        let mut maneuvers = Vec::new();
        let mut volley_target = None;
        let mut search_coverage = Vec::new();
        let mut history = BTreeMap::new();
        let mut queued_branches = Vec::new();
        let initial_defenders = if capture_board {
            raid_board_defender_count(&start)
        } else {
            0
        };
        if capture_both {
            attack_frames.push(RaidArchiveAttritionFrame::capture(
                &config,
                &start,
                &model.value,
                SelfPlaySide::Attack,
                Some(0),
            )?);
        }
        for (index, step) in steps.iter().enumerate() {
            if capture_maneuvers {
                use crate::mission::Command;
                if start.maneuvering().is_none() {
                    volley_target = match &step.command {
                        Command::Attack(_, uid)
                        | Command::AttackAll(uid)
                        | Command::AttackFrom(_, uid, _) => start.index(uid),
                        _ => None,
                    };
                } else if matches!(step.command, Command::Skip | Command::Move(..)) {
                    let row = archived_maneuver_decision(
                        &defender.config,
                        &start,
                        &step.command,
                        volley_target.ok_or("Missing recorded volley target")?,
                        index + 1,
                    )
                    .map_err(|error| format!("Raid {raid}, command {}: {error}", index + 1))?;
                    maneuvers.push(row);
                }
            }
            if course_branches {
                for &point in course_points
                    .iter()
                    .filter(|point| point.command == index + 1)
                {
                    let plies =
                        usize::try_from(start.energy).map_err(|error| error.to_string())? * 2;
                    let game = RaidGame {
                        board: start.clone(),
                        side: SelfPlaySide::Attack,
                        plies,
                        history: history.clone(),
                        memory: RaidPlanMemory::default(),
                    };
                    let memory = defender
                        .memory()
                        .ok_or("Missing production prefix memory")?;
                    queued_branches.push((point, game, memory));
                }
                let position = self_play_position(&start, SelfPlaySide::Attack);
                let count = history.entry(position).or_insert(0_u8);
                *count = count.saturating_add(1);
            }
            if audit == RaidNativeReplayAudit::WithdrawalDecisions
                && !matches!(step.command, crate::mission::Command::Surrender)
                && let Some(inputs) = raid_withdrawal_inputs(&config, &start)
            {
                withdrawal_decisions.push(json!({"step": index + 1, "inputs": inputs,
                    "finish": matches!(step.command, crate::mission::Command::FinishPvp)}));
            }
            if capture_pressure {
                let goal = match &step.command {
                    crate::mission::Command::Attack(_, target)
                    | crate::mission::Command::AttackAll(target)
                    | crate::mission::Command::AttackFrom(_, target, _) => {
                        let target = start
                            .index(target)
                            .ok_or("Missing recorded attack target")?;
                        raid_pressure_target(&start.units[target])
                    }
                    crate::mission::Command::FinishPvp | crate::mission::Command::Surrender => 4,
                    _ => 3,
                };
                pressure_commands.push([index + 1, goal]);
            }
            let lethal = hq_escape_commands.contains(&(index + 1));
            let escape_start = (lethal || hq_hit_escape_commands.contains(&(index + 1)))
                .then(|| (start.clone(), defender.clone()));
            let fork_here = fork.as_ref().filter(|fork| fork.command == index + 1);
            let check_garrison = audit_garrison && garrison_commands.contains(&(index + 1));
            let checkpoint = (audit_split_replies
                || audit_split_approach
                || fork_here.is_some()
                || check_garrison)
                .then(|| (start.clone(), defender.memory()));
            let cold = if compare_cold {
                let mut board = start.clone();
                let mut defender = RaidNativeDefence::new(&config, Some(model))?;
                defender
                    .turn(&mut board, |config, board| {
                        replay_archive_attack(config, board, &step.command)
                    })
                    .map_err(|error| {
                        format!(
                            "Raid {raid}, cold control for command {}: {error}",
                            index + 1
                        )
                    })?
                    .and_then(|report| report.action)
            } else {
                None
            };
            let mut frame = None;
            if audit == RaidNativeReplayAudit::SearchCoverage && defender.model.is_some() {
                defender.capture_root()?;
            }
            let individual_orders =
                (audit == RaidNativeReplayAudit::None || capture_maneuvers) && fork.is_none();
            if individual_orders && let Some(turn) = defender.config.raid_siege.as_mut() {
                turn.live_search = true;
            }
            let report = if individual_orders {
                defender.replay_order(&mut start, &step.command)
            } else {
                defender.turn(&mut start, |config, board| {
                    let accepted = replay_archive_attack(config, board, &step.command)?;
                    if capture_attrition && accepted && board.result.is_none() {
                        frame = Some(RaidArchiveAttritionFrame::capture(
                            config,
                            board,
                            &model.value,
                            SelfPlaySide::Defence,
                            capture_both.then_some(index + 1),
                        )?);
                    }
                    Ok(accepted)
                })
            }
            .map_err(|error| format!("Raid {raid}, command {}: {error}", index + 1))?;
            if let Some(row) = maneuvers.last()
                && row["step"] == index + 1
                && row["remaining"] == 1
            {
                // Earlier decisions use a simulated suffix. Only the last
                // one is guaranteed to have the recorded continuation.
                let i = row["selected"].as_u64().ok_or("Missing recorded choice")? as usize;
                let branch = &row["branches"][i];
                if branch["after"]
                    != json!(raid_position_key(&self_play_position(
                        &start,
                        SelfPlaySide::Attack
                    )))
                    || branch["reply"] != json!(report.as_ref().and_then(|r| r.action))
                    || branch["result"] != json!(start.result)
                {
                    return Err(format!(
                        "Raid {raid}, command {}: recorded maneuver branch diverged",
                        index + 1
                    ));
                }
            }
            if audit == RaidNativeReplayAudit::SearchCoverage
                && let Some(root) = report.as_ref().and_then(|r| r.root.as_ref())
                && let Some(next) = steps.get(index + 1)
            {
                let mut row = raid_recorded_reply_coverage(
                    &config,
                    &start,
                    &next.command,
                    root,
                    reply_policy,
                )?;
                if let Some((before, defence)) = &escape_start {
                    row["immediate_hq"] = raid_immediate_hq_escape(
                        &config, before, defence, step, &start, root, lethal,
                    )?;
                }
                row["next_command"] = json!(index + 2);
                row["selected_visits"] = json!(
                    root.candidates
                        .iter()
                        .find(|e| Some(e.action) == report.as_ref().and_then(|r| r.action))
                        .map(|e| e.visits)
                );
                search_coverage.push(row);
            }
            replies += usize::from(report.is_some());
            if let Some(frame) = frame.filter(|_| report.is_some()) {
                defence_frames.push(frame);
            }
            if compare_cold {
                let warm = report.as_ref().and_then(|report| report.action);
                if warm != cold {
                    cold_changes.push(json!({"command": index + 1, "warm": warm, "cold": cold}));
                }
            }
            if let Some(fork) = fork_here
                && let Some((before, memory)) = &checkpoint
            {
                let mut branch = before.clone();
                let mut alternative = RaidNativeDefence::new(&config, Some(model))?;
                if let Some(memory) = memory {
                    alternative.resume(memory.clone())?;
                }
                alternative.force(fork.action, fork.course)?;
                alternative.turn(&mut branch, |config, board| {
                    replay_archive_attack(config, board, &step.command)
                })?;
                settlement = Some(raid_audit_split_settlement(
                    &config,
                    model,
                    [(&start, defender.memory()), (&branch, alternative.memory())],
                )?);
            }
            if !step.matches(&start) {
                return Err(format!(
                    "Raid {raid}, command {}: native defence response differs from the archive",
                    index + 1
                ));
            }
            if capture_board
                && let Some(sample) = report
                    .as_ref()
                    .and_then(|report| report.board_sample.as_ref())
            {
                board_frames.push(json!({"command": index + 1, "board": sample}));
                if start.result.is_none() {
                    let input = board_teacher_input(&config, &start, SelfPlaySide::Attack, []);
                    board_frames.push(json!({
                        "command": index + 1,
                        "board": RaidBoardSample { input, visits: Vec::new() },
                    }));
                }
            }
            if capture_pressure
                && let Some(sample) = report
                    .as_ref()
                    .and_then(|reply| reply.pressure_sample.as_ref())
            {
                pressure_frames.push(
                    json!({"command": index + 1, "energy": sample.energy, "entry": sample.entry,
                    "phases": sample.phases, "features": sample.features}),
                );
            }
            if check_garrison && let Some((before, memory)) = &checkpoint {
                let alternatives = raid_audit_garrison_replies(
                    &config,
                    model,
                    before,
                    memory.as_ref(),
                    &step.command,
                    audit,
                )?;
                garrison_checks.push(json!({
                    "command": index + 1,
                    "stock": report.as_ref().and_then(|reply| reply.action),
                    "alternatives": alternatives,
                }));
            }
            if capture_both && start.result.is_none() && report.is_some() {
                attack_frames.push(RaidArchiveAttritionFrame::capture(
                    &config,
                    &start,
                    &model.value,
                    SelfPlaySide::Attack,
                    Some(index + 1),
                )?);
            }
            if audit_split_threshold
                && start.result.is_none()
                && !raid_objective_split_targets(&start).is_empty()
            {
                split_checks += 1;
                let score = start.pvp_score().ok_or("Missing archived PvP score")?;
                let old = raid_objective_attack_ceiling(
                    &config,
                    &start,
                    score.stars,
                    RaidObjectiveGuard::RescueTrade,
                )?;
                let split = raid_objective_attack_ceiling(
                    &config,
                    &start,
                    score.stars,
                    RaidObjectiveGuard::RescueThreshold,
                )?;
                if split > old {
                    let mut observation = json!({
                        "command": index + 1, "current": score.stars, "single": old, "split": split
                    });
                    if audit_split_replies && let Some((before, memory)) = &checkpoint {
                        let stock = report.as_ref().and_then(|report| report.action);
                        let mut replies = serde_json::Map::new();
                        for (name, guard) in [
                            ("trade", RaidObjectiveGuard::RescueTrade),
                            ("threshold", RaidObjectiveGuard::RescueThreshold),
                        ] {
                            let mut defended = before.clone();
                            let mut alternative = RaidNativeDefence::new(&config, Some(model))?;
                            if let Some(memory) = &memory {
                                alternative.resume(memory.clone())?;
                            }
                            alternative.probe_objective(guard)?;
                            let turn = alternative.turn(&mut defended, |config, board| {
                                replay_archive_attack(config, board, &step.command)
                            })?;
                            let action = turn.as_ref().and_then(|report| report.action);
                            let stars = raid_objective_attack_ceiling(
                                &config,
                                &defended,
                                score.stars,
                                RaidObjectiveGuard::RescueThreshold,
                            )?;
                            let mut result = json!({"action": action, "stars": stars});
                            if let Some(sample) = turn.and_then(|report| report.plan_sample) {
                                result["sample"] = json!(sample);
                            }
                            replies.insert(name.into(), result);
                        }
                        observation["stock"] = json!(stock);
                        observation["alternatives"] = json!(replies);
                    }
                    if audit_split_approach
                        && split_threats.is_empty()
                        && let Some((board, memory, action)) = &previous
                    {
                        observation["preceding_turn"] = raid_audit_split_approach(
                            &config,
                            model,
                            board,
                            memory.as_ref(),
                            *action,
                            [&steps[index - 1].command, &step.command],
                            score.stars,
                        )?;
                        observation["attacker_material"] = json!(
                            raid_counterplay_reply_risk_for_board(
                                &config,
                                &start,
                                SelfPlaySide::Attack
                            )?
                            .attacker_material
                        );
                    }
                    split_threats.push(observation);
                }
            }
            if audit_split_approach {
                previous = checkpoint
                    .zip(report.and_then(|report| report.action))
                    .map(|((board, memory), action)| (board, memory, action));
            }
        }
        let mut result = json!({
            "raid": raid, "matched": steps.len(), "replies": replies,
            "payout": raid_official_payout(&config, &start),
        });
        if let Some(deployment) = deployment {
            result["deployment_frame"] = json!(deployment);
            result["defence_frames"] = json!(defence_frames);
            result["terminal_frame"] = json!(RaidArchiveForce::capture(&start)?);
        }
        if capture_both {
            result["attack_frames"] = json!(attack_frames);
        }
        if capture_board {
            let honor_terms = start
                .pvp_honor_terms(&config)
                .ok_or("Missing archive honor terms")?;
            let hq_destroyed = start
                .pvp
                .as_ref()
                .is_some_and(|pvp| pvp.headquarters_destroyed);
            result["targets"] =
                json!(
                    raid_official_payout(&config, &start).map(|payout| raid_board_targets(
                        payout,
                        hq_destroyed,
                        honor_terms,
                        initial_defenders,
                        raid_board_defender_count(&start),
                    ))
                );
            result["samples"] = json!(board_frames);
        }
        if audit == RaidNativeReplayAudit::SearchCoverage {
            result["search_coverage"] = json!(search_coverage);
        }
        if audit == RaidNativeReplayAudit::WithdrawalDecisions {
            result["withdrawal_decisions"] = json!(withdrawal_decisions);
        }
        if capture_maneuvers {
            result["maneuvers"] = Value::Array(maneuvers);
            result["pending"] = json!(start.maneuvers_remaining());
        }
        if capture_pressure {
            result["pressure_frames"] = json!(pressure_frames);
            result["attack_pressure"] = json!(pressure_commands);
        }
        if course_branches {
            if raid_official_payout(&config, &start).is_none() {
                return Err(
                    "Archive course branches require a complete reference recording".into(),
                );
            }
            let runner = RaidMatch {
                attack_export: Default::default(),
                config: &config,
                value: &model.value,
                policy: &model.policy,
                budget: 64,
                limit: 480,
                pilots: [RaidPilot::Routes, RaidPilot::NativeDefence(Some(model))],
                measure_defence: false,
                force_defence: Vec::new(),
                opening_probe: false,
            };
            let trials = queued_branches
                .into_iter()
                .map(|(point, game, memory)| {
                    let command = &steps[point.command - 1].command;
                    raid_course_branches(
                        &runner,
                        model,
                        (game, memory),
                        |config, board| replay_archive_attack(config, board, command),
                        point,
                        None,
                        48,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            result["course_branches"] = json!(trials);
        }
        if compare_cold {
            result["cold_changes"] = json!(cold_changes);
        }
        if audit_split_threshold {
            result["split_threshold"] = json!({"checks": split_checks, "missed": split_threats});
        }
        if audit_garrison {
            result["garrison_checks"] = json!(garrison_checks);
        }
        if let Some(settlement) = settlement {
            result["fork_settlements"] = settlement;
        }
        writeln!(output, "{result}").map_err(io_error)?;
    }
    output.flush().map_err(io_error)
}
