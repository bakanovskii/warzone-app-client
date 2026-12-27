#[derive(Clone, Copy, Debug)]
enum RaidObjectiveGuard {
    Immediate,
    ImmediateRescue,
    Counterfire,
    Reply,
    Rescue,
    RescueTrade,
    RescueThreshold,
    EndgameThreshold { verify: bool, small_attack: bool },
    GarrisonOracle { protect_trade: bool },
}

#[derive(Clone, Copy, Debug)]
enum RaidTacticalExchange {
    Immediate,
    Counterfire,
    CounterfireRetainPlan,
    Casualties,
    ImmediateAfterStar,
    ImmediateValueGuard,
    ImmediateChargeScreen,
}

impl RaidTacticalExchange {
    fn immediate(self) -> bool {
        matches!(
            self,
            Self::Immediate
                | Self::ImmediateAfterStar
                | Self::ImmediateValueGuard
                | Self::ImmediateChargeScreen
        )
    }

    fn retains_plan(self) -> bool {
        matches!(self, Self::CounterfireRetainPlan | Self::Casualties)
    }
}

struct RaidObjectiveReview {
    reply: Option<(DefenceCourse, usize)>,
    offers: usize,
}

#[derive(Clone, Debug, Serialize)]
struct RaidObjectiveLabel {
    stars: u32,
    immediate: u32,
    following: u32,
}

#[derive(Debug)]
struct RaidDefenceNetwork {
    center: Vec<f32>,
    scale: Vec<f32>,
    layers: Vec<RaidDefenceLayer>,
    mask: Vec<bool>,
}

#[derive(Debug)]
struct RaidDefenceLayer {
    weights: Vec<Vec<f32>>,
    bias: Vec<f32>,
}

#[derive(Deserialize)]
struct RaidDefenceWeights {
    architecture: Vec<usize>,
    center: Vec<f32>,
    scale: Vec<f32>,
    network: BTreeMap<String, Value>,
    #[serde(default)]
    mask_tail: Vec<usize>,
}

impl RaidDefenceNetwork {
    fn from_weights(
        weights: RaidDefenceWeights,
        width: usize,
        outputs: &[usize],
    ) -> Result<Self, String> {
        let RaidDefenceWeights {
            architecture,
            center,
            scale,
            mut network,
            mask_tail,
        } = weights;
        if !(2..=4).contains(&architecture.len())
            || architecture.first() != Some(&width)
            || !outputs.contains(architecture.last().unwrap_or(&0))
            || center.len() != width
            || scale.len() != center.len()
            || !center.iter().all(|value| value.is_finite())
            || !scale.iter().all(|value| value.is_finite() && *value > 0.)
            || mask_tail
                .iter()
                .any(|offset| !(1..=center.len()).contains(offset))
        {
            return Err("Invalid raid defence model dimensions".into());
        }
        let mut layers = Vec::new();
        for (index, shape) in architecture.windows(2).enumerate() {
            let prefix = 2 * index;
            let weights: Vec<Vec<f32>> = serde_json::from_value(
                network
                    .remove(&format!("{prefix}.weight"))
                    .ok_or("Missing raid defence weights")?,
            )
            .map_err(|error| error.to_string())?;
            let bias: Vec<f32> = serde_json::from_value(
                network
                    .remove(&format!("{prefix}.bias"))
                    .ok_or("Missing raid defence biases")?,
            )
            .map_err(|error| error.to_string())?;
            if !(1..=256).contains(&shape[1])
                || weights.len() != shape[1]
                || bias.len() != shape[1]
                || !weights
                    .iter()
                    .all(|row| row.len() == shape[0] && row.iter().all(|value| value.is_finite()))
                || !bias.iter().all(|value| value.is_finite())
            {
                return Err("Invalid raid defence layer".into());
            }
            layers.push(RaidDefenceLayer { weights, bias });
        }
        if !network.is_empty() {
            return Err("Unexpected raid defence weights".into());
        }
        let mut mask = vec![false; center.len()];
        for offset in mask_tail {
            mask[center.len() - offset] = true;
        }
        Ok(Self {
            center,
            scale,
            layers,
            mask,
        })
    }

    fn logits(&self, inputs: &[f32]) -> Vec<f32> {
        let mut features: Vec<_> = inputs
            .iter()
            .zip(&self.center)
            .zip(&self.scale)
            .zip(&self.mask)
            .map(|(((&value, &center), &scale), &masked)| {
                ((if masked { 0. } else { value }) - center) / scale
            })
            .collect();
        for (index, layer) in self.layers.iter().enumerate() {
            let hidden = index + 1 < self.layers.len();
            features = layer
                .weights
                .iter()
                .zip(&layer.bias)
                .map(|(row, &bias)| {
                    let result = row
                        .iter()
                        .zip(&features)
                        .fold(bias, |sum, (&w, &x)| sum + w * x);
                    if hidden { result.max(0.) } else { result }
                })
                .collect();
        }
        features
    }
}

#[derive(Debug)]
struct RaidObjectiveRisk {
    network: RaidDefenceNetwork,
    margin: f32,
    first: bool,
    split_threshold: bool,
}

impl RaidObjectiveRisk {
    fn from_bytes(bytes: &[u8], first: bool) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Checkpoint {
            format: String,
            #[serde(flatten)]
            weights: RaidDefenceWeights,
            fit: Fit,
            #[serde(default)]
            split_threshold: bool,
        }
        #[derive(Deserialize)]
        struct Fit {
            strict_threshold: Option<Threshold>,
        }
        #[derive(Deserialize)]
        struct Threshold {
            margin: f32,
        }
        let Checkpoint {
            format,
            weights,
            fit,
            split_threshold,
        } = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let margin = fit
            .strict_threshold
            .ok_or("The objective risk model has no calibrated margin")?
            .margin;
        if format != "warzone-objective-tactical-risk-v1"
            || !margin.is_finite()
            || !(0. ..=3.).contains(&margin)
        {
            return Err("Invalid objective risk model".into());
        }
        let network = RaidDefenceNetwork::from_weights(weights, RAID_PLAN_POLICY_FIELDS, &[6, 10])?;
        Ok(Self {
            network,
            margin,
            first,
            split_threshold,
        })
    }

    fn works_before_search(&self) -> bool {
        let mask = &self.network.mask;
        [10, 9, 7, 6, 5, 4, 3, 2, 1]
            .into_iter()
            .all(|offset| mask[mask.len() - offset])
    }

    fn scores(&self, inputs: &[f32]) -> (f32, f32) {
        let features = self.network.logits(inputs);
        let risk = features[3..6]
            .iter()
            .map(|value| 1. / (1. + (-value).exp()))
            .sum();
        let payout = if features.len() == 10 {
            let peak = features[6..]
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max);
            let weights = features[6..].iter().map(|value| (value - peak).exp());
            weights
                .clone()
                .enumerate()
                .map(|(stars, weight)| stars as f32 * weight)
                .sum::<f32>()
                / weights.sum::<f32>()
        } else {
            0.
        };
        (risk, payout)
    }
}

#[derive(Debug)]
enum RaidTacticalRanker {
    Learned {
        network: RaidDefenceNetwork,
        margin: f32,
        imitation: bool,
    },
    Fixed,
}

impl RaidTacticalRanker {
    fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Checkpoint {
            format: String,
            #[serde(flatten)]
            weights: RaidDefenceWeights,
            imitation: bool,
            fit: Fit,
        }
        #[derive(Deserialize)]
        struct Fit {
            threshold: Threshold,
        }
        #[derive(Deserialize)]
        struct Threshold {
            margin: f32,
        }
        let Checkpoint {
            format,
            weights,
            imitation,
            fit,
        } = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let margin = fit.threshold.margin;
        if format != "warzone-raid-exchange-ranker-v1" || !margin.is_finite() || margin < 0. {
            return Err("Invalid tactical exchange ranker".into());
        }
        let network = RaidDefenceNetwork::from_weights(weights, RAID_PLAN_POLICY_FIELDS, &[2])?;
        Ok(Self::Learned {
            network,
            margin,
            imitation,
        })
    }

    fn offers(
        &self,
        config: &Config,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
        [chosen, baseline]: [usize; 2],
        course: Option<DefenceCourse>,
        wide_hq: bool,
    ) -> Result<Vec<(DefenceCourse, usize)>, String> {
        let mut candidates =
            raid_plan_policy_inputs(config, game, edges, baseline, course, wide_hq)?;
        let known = candidates.iter().map(|(_, index, _)| *index).collect();
        let extra = raid_objective_rescue_moves(&game.board, edges, &known, 12);
        candidates.extend(raid_plan_policy_features(
            config, game, edges, baseline, course, extra,
        )?);
        if let Self::Learned {
            network,
            margin,
            imitation,
        } = self
        {
            let score = |feature: &[f32]| {
                let logits = network.logits(feature);
                logits[0] - if *imitation { 0.08 * logits[1] } else { 0. }
            };
            let Some(reference) = candidates.iter().find(|(_, index, _)| *index == chosen) else {
                return Ok(Vec::new());
            };
            let limit = score(&reference.2) - margin;
            let mut ranked: Vec<_> = candidates
                .into_iter()
                .filter_map(|(course, index, features)| {
                    let score = score(&features);
                    (index != chosen && score <= limit).then_some((score, course, index))
                })
                .collect();
            ranked.sort_by(|left, right| left.0.total_cmp(&right.0));
            Ok(ranked
                .into_iter()
                .take(2)
                .map(|(_, course, index)| (course, index))
                .collect())
        } else {
            Ok(candidates
                .into_iter()
                .filter(|(_, index, _)| *index != chosen)
                .take(2)
                .map(|(course, index, _)| (course, index))
                .collect())
        }
    }
}

fn raid_prioritize_objective_defence(
    config: &Config,
    game: &RaidGame,
    edges: &mut [SelfPlayEdge],
    (baseline, retained): (usize, Option<DefenceCourse>),
    plans: &LabRaidOutcomeModel,
    (model, budget_only): (&RaidObjectiveRisk, bool),
) -> Result<bool, String> {
    if edges.len() < 2 {
        return Ok(false);
    }
    let mut candidates = raid_plan_policy_inputs(
        config,
        game,
        edges,
        baseline,
        retained,
        plans.has_hq_shortlist(),
    )?;
    let (_, _, reference) = candidates
        .iter()
        .reduce(|old, new| {
            if plans.logits(new.2.iter())[0] > plans.logits(old.2.iter())[0] {
                new
            } else {
                old
            }
        })
        .ok_or("Missing compact objective prior reference")?;
    let (reference_risk, _) = model.scores(reference);
    let known = candidates.iter().map(|(_, index, _)| *index).collect();
    let proposals = raid_objective_rescue_moves(&game.board, edges, &known, 24);
    candidates.extend(raid_plan_policy_features(
        config, game, edges, baseline, retained, proposals,
    )?);
    let mut applied = false;
    for (_, index, feature) in candidates {
        let (risk, _) = model.scores(&feature);
        let gain = reference_risk - risk;
        if gain >= model.margin {
            if !budget_only {
                edges[index].prior *= 1. + f64::from(gain.min(1.));
            }
            applied = true;
        }
    }
    if applied && !budget_only {
        let total: f64 = edges.iter().map(|edge| edge.prior).sum();
        for edge in edges {
            edge.prior /= total;
        }
    }
    Ok(applied)
}

struct RaidObjectiveRanking<'a> {
    model: &'a RaidObjectiveRisk,
    baseline: usize,
    retained: Option<DefenceCourse>,
    search: Vec<(usize, f64)>,
}

impl RaidObjectiveRanking<'_> {
    fn nominate(
        &self,
        config: &Config,
        game: &RaidGame,
        edges: &[SelfPlayEdge],
        anchor: (DefenceCourse, usize),
        original: &[(DefenceCourse, usize)],
        tried: &BTreeSet<usize>,
    ) -> Result<Vec<(DefenceCourse, usize)>, String> {
        // The fit receives visit counts and values from the first 24
        // simulations, before the deeper analytical search is run.
        let shallow: Vec<_> = edges
            .iter()
            .zip(&self.search)
            .map(|(edge, &(visits, total))| SelfPlayEdge {
                action: edge.action,
                prior: edge.prior,
                visits,
                total,
                transition: None,
                solved: None,
            })
            .collect();
        let mut known = tried.clone();
        let mut candidates = vec![anchor];
        candidates.extend(
            original
                .iter()
                .copied()
                .filter(|&(_, index)| known.insert(index)),
        );
        candidates.extend(raid_objective_rescue_moves(
            &game.board,
            &shallow,
            &known,
            64,
        ));
        let mut inputs = raid_plan_policy_features(
            config,
            game,
            &shallow,
            self.baseline,
            self.retained,
            candidates,
        )?
        .into_iter();
        let (_, _, reference) = inputs
            .next()
            .expect("Objective nominations contain the reference action");
        let (reference_risk, _) = self.model.scores(&reference);
        let mut alternatives: Vec<_> = inputs
            .filter_map(|(course, index, input)| {
                let (risk, payout) = self.model.scores(&input);
                (reference_risk - risk >= self.model.margin)
                    .then_some((course, index, risk, payout))
            })
            .collect();
        alternatives.sort_by(|a, b| {
            a.2.total_cmp(&b.2)
                .then(a.3.total_cmp(&b.3))
                .then(a.1.cmp(&b.1))
        });
        Ok(alternatives
            .into_iter()
            .take(12)
            .map(|(course, index, _, _)| (course, index))
            .collect())
    }
}

fn raid_objective_targets(board: &Battle) -> Vec<usize> {
    let Some(score) = board.pvp_score() else {
        return Vec::new();
    };
    let threshold = board
        .pvp
        .as_ref()
        .and_then(|pvp| pvp.destruction_percent)
        .unwrap_or(30);
    board
        .units
        .iter()
        .enumerate()
        .filter_map(|(index, building)| {
            if !raid_payout_building(building) {
                return None;
            }
            let mut next = score;
            next.record_destroyed(building, threshold);
            (next.stars > score.stars).then_some(index)
        })
        .collect()
}

fn raid_objective_split_targets(board: &Battle) -> BTreeSet<usize> {
    let Some(score) = board.pvp_score() else {
        return BTreeSet::new();
    };
    let mut buildings = board
        .units
        .iter()
        .enumerate()
        .filter(|(_, unit)| unit.id != 1000 && raid_payout_building(unit));
    let (Some(first), Some(second)) = (buildings.next(), buildings.next()) else {
        return BTreeSet::new();
    };
    let threshold = board
        .pvp
        .as_ref()
        .and_then(|pvp| pvp.destruction_percent)
        .unwrap_or(30);
    let mut next = score;
    next.record_destroyed(first.1, threshold);
    if next.stars > score.stars {
        return BTreeSet::new();
    }
    next.record_destroyed(second.1, threshold);
    if next.stars <= score.stars {
        return BTreeSet::new();
    }

    let raiders = board.own();
    [first, second]
        .into_iter()
        .chain(buildings)
        .filter_map(|(index, building)| {
            let damage: i64 = raiders
                .iter()
                .map(|&actor| &board.units[actor])
                .filter(|unit| unit.volley_gap(unit.distance_to(building)) == 0)
                .map(|unit| i64::from(unit.damage_to(building).max(0)))
                .sum();
            (damage >= i64::from(building.hp)).then_some(index)
        })
        .collect()
}

fn raid_objective_in_reach(board: &Battle, targets: &[usize]) -> bool {
    let raiders = board.own();
    targets.iter().any(|&target| {
        let building = &board.units[target];
        let mut in_range = 0i64;
        let mut approaching = 0i64;
        for &actor in &raiders {
            let unit = &board.units[actor];
            let distance = unit.distance_to(building);
            let gap = unit.volley_gap(distance);
            let damage = i64::from(unit.damage_to(building).max(0));
            if gap == 0 {
                in_range += damage;
            } else if gap <= unit.speed.max(0) {
                approaching = approaching.max(damage);
            }
        }
        2 * in_range >= i64::from(building.hp) || in_range + approaching >= i64::from(building.hp)
    })
}

fn raid_project_objective_action(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    action: SelfPlayAction,
) -> Result<Battle, String> {
    let mut branch = board.clone();
    branch.log.clear();
    branch.visuals.clear();
    self_play_apply(config, &mut branch, side, action)?;
    Ok(branch)
}

fn raid_objective_reply_holds(config: &Config, after: &Battle, stars: u32) -> Result<bool, String> {
    if let Some(payout) = raid_official_payout(config, after) {
        return Ok(payout.stars <= stars);
    }

    // Abandon an attacking line as soon as one legal counter saves the star.
    // Test the shots and charges before constructing the movement candidates.
    for moves in [false, true] {
        let mut replies = self_play_action_candidates(config, after, SelfPlaySide::Defence, moves);
        replies.retain(|edge| {
            moves
                == matches!(
                    edge.action,
                    SelfPlayAction::Move { .. } | SelfPlayAction::Hold
                )
        });
        replies.sort_by(|a, b| b.prior.total_cmp(&a.prior));
        for reply in replies {
            let defended =
                raid_project_objective_action(config, after, SelfPlaySide::Defence, reply.action)?;
            if raid_immediate_payable_stars(config, &defended)? <= stars {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn raid_objective_after_hold(config: &Config, after: &Battle) -> Result<u32, String> {
    if let Some(payout) = raid_official_payout(config, after) {
        return Ok(payout.stars);
    }
    let held =
        raid_project_objective_action(config, after, SelfPlaySide::Defence, SelfPlayAction::Hold)?;
    raid_immediate_payable_stars(config, &held)
}

fn raid_objective_forced_payout(
    config: &Config,
    after: &Battle,
    mut payable: u32,
    best: u32,
) -> Result<u32, String> {
    // Holding is legal, so a line that fails against Hold is not forced.
    while payable > best {
        if !raid_objective_reply_holds(config, after, payable - 1)? {
            return Ok(payable);
        }
        payable -= 1;
    }
    Ok(best)
}

fn raid_objective_second_strike(config: &Config, after: &Battle, best: u32) -> Result<u32, String> {
    raid_objective_forced_payout(
        config,
        after,
        raid_objective_after_hold(config, after)?,
        best,
    )
}

fn raid_objective_attack_ceiling(
    config: &Config,
    board: &Battle,
    stars: u32,
    horizon: RaidObjectiveGuard,
) -> Result<u32, String> {
    let immediate = raid_immediate_payable_stars(config, board)?;
    if immediate > stars
        || matches!(
            horizon,
            RaidObjectiveGuard::Immediate
                | RaidObjectiveGuard::ImmediateRescue
                | RaidObjectiveGuard::Counterfire
        )
    {
        return Ok(immediate);
    }
    let targets = raid_objective_targets(board);
    let ordinary_threat = raid_objective_in_reach(board, &targets);
    let split_targets = if matches!(
        horizon,
        RaidObjectiveGuard::RescueThreshold
            | RaidObjectiveGuard::EndgameThreshold { .. }
            | RaidObjectiveGuard::GarrisonOracle { .. }
    ) {
        raid_objective_split_targets(board)
    } else {
        BTreeSet::new()
    };
    if !ordinary_threat && split_targets.is_empty() {
        return Ok(immediate);
    }

    // The shortlist finds witnesses. Its largest payout is a lower bound
    // on what the attacker can force across all its legal moves.
    let candidates =
        self_play_action_candidates(config, board, SelfPlaySide::Attack, ordinary_threat);
    let priority = |action| match action {
        SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
            if targets.contains(&target) =>
        {
            2
        }
        SelfPlayAction::Move { actor, cell }
            if targets.iter().any(|&target| {
                let unit = &board.units[actor];
                let building = &board.units[target];
                let distance = building.distance_from(cell);
                unit.attack_at(distance)
                    && (distance < unit.distance_to(building)
                        || unit.can_move_and_attack()
                        || !unit.attack_at(unit.distance_to(building)))
                    && unit.damage_to(building) > 0
            }) =>
        {
            1
        }
        _ => 0,
    };
    let mut approaches: Vec<_> = candidates
        .iter()
        .filter(|edge| ordinary_threat && priority(edge.action) > 0)
        .collect();
    approaches.sort_by(|a, b| {
        priority(b.action)
            .cmp(&priority(a.action))
            .then(b.prior.total_cmp(&a.prior))
    });
    let mut groups = BTreeMap::new();
    let mut best = immediate;
    for edge in approaches
        .into_iter()
        .filter(|edge| {
            let group = match edge.action {
                SelfPlayAction::Shot { actor, target }
                | SelfPlayAction::Charge { actor, target, .. } => (Some(target), actor),
                SelfPlayAction::Move { actor, .. } => (None, actor),
                _ => unreachable!(),
            };
            let count = groups.entry(group).or_insert(0);
            *count += 1;
            *count <= 2
        })
        .take(8)
    {
        let after =
            raid_project_objective_action(config, board, SelfPlaySide::Attack, edge.action)?;
        best = raid_objective_second_strike(config, &after, best)?;
        if best == 3 {
            break;
        }
    }

    if best <= stars && !split_targets.is_empty() {
        let mut first_strikes: Vec<_> = candidates
            .iter()
            .filter_map(|edge| match edge.action {
                SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                    if split_targets.contains(&target) =>
                {
                    Some((target, edge))
                }
                _ => None,
            })
            .collect();
        first_strikes.sort_by(|(_, a), (_, b)| b.prior.total_cmp(&a.prior));
        let mut per_building = BTreeMap::new();
        for (target, edge) in first_strikes
            .into_iter()
            .filter(|(target, _)| {
                let count = per_building.entry(*target).or_insert(0);
                *count += 1;
                *count <= 2
            })
            .take(8)
        {
            let after =
                raid_project_objective_action(config, board, SelfPlaySide::Attack, edge.action)?;
            if after.units[target].hp <= 0 {
                best = raid_objective_second_strike(config, &after, best)?;
                if best > stars {
                    break;
                }
            }
        }
    }
    Ok(best)
}

fn raid_certified_objective_payout(
    config: &Config,
    board: &Battle,
    limit: u32,
    small_attack: bool,
) -> Result<Option<u32>, String> {
    // Reaching the limit refutes the proposed improvement. A smaller
    // result requires checking every first attack and its counterplay.
    let mut best = raid_immediate_payable_stars(config, board)?;
    if best >= limit || raid_official_payout(config, board).is_some() {
        return Ok(Some(best));
    }
    let attacks = self_play_action_candidates(config, board, SelfPlaySide::Attack, true);
    let action_limit = if small_attack { 128 } else { 768 };
    if attacks.len() > action_limit {
        return Ok(None);
    }
    let mut checks = 0;
    for edge in attacks {
        let next = raid_project_objective_action(config, board, SelfPlaySide::Attack, edge.action)?;
        let payable = raid_objective_after_hold(config, &next)?;
        if payable <= best {
            continue;
        }
        checks += 1;
        if checks > 128 {
            return Ok(None);
        }
        best = raid_objective_forced_payout(config, &next, payable, best)?;
        if best >= limit {
            break;
        }
    }
    Ok(Some(best))
}

fn raid_objective_guard_choice(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    [chosen, baseline]: [usize; 2],
    course: Option<DefenceCourse>,
    horizon: RaidObjectiveGuard,
    ranking: Option<&RaidObjectiveRanking<'_>>,
) -> Result<Option<RaidObjectiveReview>, String> {
    let Some(score) = game.board.pvp_score() else {
        return Ok(None);
    };
    let (verify, broad_moves, protect_trade) = match horizon {
        RaidObjectiveGuard::EndgameThreshold {
            verify,
            small_attack,
        } => {
            if score.stars == 0
                || (small_attack && game.board.own().len() > 2)
                || game.board.attackers().0.len() > 2
            {
                return Ok(None);
            }
            (verify.then_some(small_attack), false, true)
        }
        RaidObjectiveGuard::GarrisonOracle { protect_trade } => {
            if score.stars == 0 || game.board.attackers().0.len() > 2 {
                return Ok(None);
            }
            (Some(false), true, protect_trade)
        }
        _ => (None, false, true),
    };
    if !raid_objective_in_reach(&game.board, &raid_objective_targets(&game.board))
        && (!matches!(
            horizon,
            RaidObjectiveGuard::RescueThreshold
                | RaidObjectiveGuard::EndgameThreshold { .. }
                | RaidObjectiveGuard::GarrisonOracle { .. }
        ) || raid_objective_split_targets(&game.board).is_empty())
    {
        return Ok(None);
    }

    let original = raid_project_objective_action(
        config,
        &game.board,
        SelfPlaySide::Defence,
        edges[chosen].action,
    )?;
    let mut best = raid_objective_attack_ceiling(config, &original, score.stars, horizon)?;
    if best <= score.stars {
        return Ok(None);
    }

    let mut choices = raid_defence_courses(config, game, edges, baseline, course)?;
    if matches!(
        horizon,
        RaidObjectiveGuard::Rescue
            | RaidObjectiveGuard::RescueTrade
            | RaidObjectiveGuard::RescueThreshold
            | RaidObjectiveGuard::EndgameThreshold { .. }
            | RaidObjectiveGuard::GarrisonOracle { .. }
            | RaidObjectiveGuard::ImmediateRescue
            | RaidObjectiveGuard::Counterfire
    ) {
        let known = choices
            .iter()
            .map(|&(_, index)| index)
            .chain([chosen])
            .collect();
        choices.extend(raid_objective_rescue_moves(&game.board, edges, &known, 12));
    }
    if matches!(horizon, RaidObjectiveGuard::Counterfire) {
        let known = choices
            .iter()
            .map(|&(_, index)| index)
            .chain([chosen])
            .collect();
        choices.extend(raid_objective_counterfire_moves(
            config,
            &game.board,
            &original,
            edges,
            &known,
        ));
    }
    let original_loss = raid_immediate_guard_loss(config, &game.board, edges[chosen].action)?;
    let check_trade = protect_trade
        && matches!(
            horizon,
            RaidObjectiveGuard::RescueTrade
                | RaidObjectiveGuard::RescueThreshold
                | RaidObjectiveGuard::EndgameThreshold { .. }
                | RaidObjectiveGuard::GarrisonOracle { .. }
        )
        && raid_immediate_payable_stars(config, &original)? <= score.stars;
    let mut original_material = None;
    let mut selected = None;
    let mut offers = 0;
    let anchor = (course.unwrap_or(DefenceCourse::Tactical), chosen);
    let mut tried = BTreeSet::from([chosen]);
    let mut check = |options: Vec<(DefenceCourse, usize)>,
                     tried: &mut BTreeSet<usize>,
                     best: &mut u32|
     -> Result<(), String> {
        for (course, index) in options {
            if !tried.insert(index) {
                continue;
            }
            offers += 1;
            let branch = raid_project_objective_action(
                config,
                &game.board,
                SelfPlaySide::Defence,
                edges[index].action,
            )?;
            let payable = if let Some(small_attack) = verify {
                let Some(payable) =
                    raid_certified_objective_payout(config, &branch, *best, small_attack)?
                else {
                    continue;
                };
                payable
            } else {
                raid_objective_attack_ceiling(config, &branch, score.stars, horizon)?
            };
            if payable >= *best
                || protect_trade
                    && raid_immediate_guard_loss(config, &game.board, edges[index].action)?
                        > original_loss
            {
                continue;
            }
            if check_trade {
                let reference = if let Some(material) = original_material {
                    material
                } else {
                    let risk = raid_counterplay_reply_risk_for_board(
                        config,
                        &original,
                        SelfPlaySide::Attack,
                    )?;
                    original_material = Some(risk.attacker_material);
                    risk.attacker_material
                };
                let after =
                    raid_counterplay_reply_risk_for_board(config, &branch, SelfPlaySide::Attack)?;
                if after.attacker_material > reference + 1e-8 {
                    continue;
                }
            }
            *best = payable;
            selected = Some((course, index));
            if *best <= score.stars {
                break;
            }
        }
        Ok(())
    };
    if let Some(ranking) = ranking.filter(|ranking| ranking.model.first) {
        let candidates = ranking.nominate(config, game, edges, anchor, &choices, &tried)?;
        check(candidates, &mut tried, &mut best)?;
    }
    if best > score.stars {
        check(choices, &mut tried, &mut best)?;
    }
    if best > score.stars && broad_moves {
        let mut remaining: Vec<_> = (0..edges.len())
            .filter(|index| !tried.contains(index))
            .collect();
        remaining.sort_by(|&a, &b| edges[b].compare(&edges[a]).then(b.cmp(&a)));
        check(
            remaining
                .into_iter()
                .map(|index| (DefenceCourse::Tactical, index))
                .collect(),
            &mut tried,
            &mut best,
        )?;
    }
    if best > score.stars
        && let Some(ranking) = ranking.filter(|ranking| !ranking.model.first)
    {
        let candidates = ranking.nominate(config, game, edges, anchor, &[], &tried)?;
        check(candidates, &mut tried, &mut best)?;
    }
    Ok(Some(RaidObjectiveReview {
        reply: selected,
        offers,
    }))
}

fn raid_objective_rescue_moves(
    board: &Battle,
    edges: &[SelfPlayEdge],
    known: &BTreeSet<usize>,
    limit: usize,
) -> Vec<(DefenceCourse, usize)> {
    let mut extras: Vec<_> = (0..edges.len())
        .filter(|index| !known.contains(index))
        .collect();
    extras.sort_by(|&a, &b| {
        edges[b]
            .visits
            .cmp(&edges[a].visits)
            .then(edges[b].prior.total_cmp(&edges[a].prior))
    });
    let mut kinds = BTreeMap::new();
    extras
        .into_iter()
        .filter(|&index| {
            let count = kinds
                .entry(raid_deep_action_kind(board, edges[index].action))
                .or_insert(0);
            *count += 1;
            *count <= 2
        })
        .take(limit)
        .map(|index| (DefenceCourse::Tactical, index))
        .collect()
}

// Keep a target across replies and move additional guards into firing range.
// Both variants score the existing move with the same engagement model.
fn raid_formation_focus(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    incumbent: usize,
    retained: Option<DefenceCourse>,
    guard_objectives: bool,
) -> Result<Option<(DefenceCourse, usize)>, String> {
    let board = &game.board;
    let raiders = board.own();
    let (mut defenders, guns) = board.attackers();
    defenders.extend(guns);
    if raiders.is_empty() || defenders.is_empty() {
        return Ok(None);
    }

    let objectives = raid_objective_targets(board);
    let targets: Vec<_> = raiders
        .iter()
        .map(|&i| {
            let raider = &board.units[i];
            let mut danger: f64 = 0.;
            for &objective in &objectives {
                let building = &board.units[objective];
                let gap = raider.attack_gap(raider.distance_to(building));
                let moves = f64::from(gap) / f64::from(raider.speed.max(1));
                let damage = f64::from(raider.damage_to(building)) / f64::from(building.hp.max(1));
                danger = danger.max(damage.min(1.) / (1. + moves));
            }
            let retained_bonus = if retained == Some(DefenceCourse::Intercept(i)) {
                0.3
            } else {
                0.
            };
            let volley = defenders
                .iter()
                .copied()
                .filter(|&j| board.units[j].direct_fire_at(board.units[j].distance_to(raider)))
                .map(|j| board.units[j].damage_to(raider))
                .sum::<i32>();
            (
                i,
                1. + danger * if guard_objectives { 1.5 } else { 0.5 } + retained_bonus,
                volley,
            )
        })
        .collect();

    let project = |action| {
        let (actor, cell, attacked) = match action {
            SelfPlayAction::Move { actor, cell } => (actor, cell, None),
            SelfPlayAction::Charge {
                actor,
                cell,
                target,
            } => (actor, cell, Some(target)),
            SelfPlayAction::Shot { actor, target } => {
                (actor, board.units[actor].cell(), Some(target))
            }
            _ => return (0., raiders[0]),
        };
        let unit = &board.units[actor];
        let readiness = |target: &Unit, origin| {
            let gap = unit.attack_gap(target.distance_from(origin));
            1. / (1. + f64::from(gap) / f64::from(unit.speed.max(1)))
        };
        let damage_at = |origin| raid_volley_at(board, &raiders, unit, origin);
        let old_risk = damage_at(unit.cell()).min(unit.hp);
        let new_risk = damage_at(cell);
        let mut best = (f64::NEG_INFINITY, raiders[0]);
        for &(index, priority, volley) in &targets {
            if attacked.is_some_and(|target| target != index) {
                continue;
            }
            let target = &board.units[index];
            let support = volley
                - if unit.direct_fire_at(unit.distance_to(target)) {
                    unit.damage_to(target)
                } else {
                    0
                };
            let damage = if attacked == Some(index) {
                unit.damage_to(target) + support
            } else {
                0
            };
            let killed = damage >= target.hp;
            let cleared_risk = if killed && target.direct_fire_at(target.distance_from(cell)) {
                target.damage_to(unit)
            } else {
                0
            };
            let hp = f64::from(unit.hp.max(1));
            let risk_difference = f64::from((new_risk - cleared_risk).min(unit.hp) - old_risk) / hp;
            let strength = f64::from(target.hp.max(1));
            let pressure = (readiness(target, cell) - readiness(target, unit.cell()))
                * (f64::from(unit.damage_to(target) + support) / strength).min(1.0);
            let gain =
                1.8 * (f64::from(damage) / strength).min(1.) + f64::from(killed) * 1.2 + pressure;
            let value =
                priority * gain - (if guard_objectives { 1.8 } else { 1. }) * risk_difference;
            if value > best.0 {
                best = (value, index);
            }
        }
        best
    };

    let current = project(edges[incumbent].action).0;
    let Some((index, (score, target))) = edges
        .iter()
        .enumerate()
        .map(|(i, edge)| (i, project(edge.action)))
        .max_by(|(i, a), (j, b)| {
            a.0.total_cmp(&b.0)
                .then(edges[*i].compare(&edges[*j]))
                .then(j.cmp(i))
        })
    else {
        return Ok(None);
    };
    if index == incumbent || score <= current + 0.02 {
        return Ok(None);
    }
    if guard_objectives && !objectives.is_empty() {
        let score = board
            .pvp_score()
            .ok_or("Guard focus needs a PvP position")?
            .stars;
        let payable = |index: usize| {
            let next = raid_project_objective_action(
                config,
                board,
                SelfPlaySide::Defence,
                edges[index].action,
            )?;
            raid_objective_attack_ceiling(config, &next, score, RaidObjectiveGuard::Reply)
        };
        if payable(index)? > payable(incumbent)? {
            return Ok(None);
        }
    }
    Ok(Some((DefenceCourse::Intercept(target), index)))
}

fn raid_objective_counterfire_moves(
    config: &Config,
    before: &Battle,
    projected: &Battle,
    edges: &[SelfPlayEdge],
    known: &BTreeSet<usize>,
) -> Vec<(DefenceCourse, usize)> {
    let targets = raid_objective_targets(projected);
    let attackers = projected.own();
    let mut threats = BTreeSet::new();
    for edge in self_play_action_candidates(config, projected, SelfPlaySide::Attack, false) {
        if let SelfPlayAction::Shot { actor, target } | SelfPlayAction::Charge { actor, target, .. } =
            edge.action
            && targets.contains(&target)
        {
            threats.insert(actor);
            threats.extend(attackers.iter().copied().filter(|&support| {
                let unit = &projected.units[support];
                unit.direct_fire_at(unit.distance_to(&projected.units[target]))
                    && unit.damage_to(&projected.units[target]) > 0
            }));
        }
    }

    let mut counters: Vec<_> = edges
        .iter()
        .enumerate()
        .filter_map(|(index, edge)| {
            if known.contains(&index) {
                return None;
            }
            let (actor, target) = match edge.action {
                SelfPlayAction::Shot { actor, target }
                | SelfPlayAction::Charge { actor, target, .. } => (actor, target),
                _ => return None,
            };
            if !threats.contains(&target) {
                return None;
            }
            let victim = &before.units[target];
            let damage = before.units[actor].damage_to(victim);
            Some((
                index,
                actor,
                target,
                damage >= victim.hp,
                damage.min(victim.hp),
            ))
        })
        .collect();
    counters.sort_by(
        |&(a, _, _, lethal_a, damage_a), &(b, _, _, lethal_b, damage_b)| {
            lethal_b
                .cmp(&lethal_a)
                .then(damage_b.cmp(&damage_a))
                .then(edges[b].prior.total_cmp(&edges[a].prior))
        },
    );
    // Keep distinct shooters. Multiple good landing cells of a single
    // charger must not displace a different counterattack on the same raider.
    let mut attacks = BTreeMap::new();
    counters
        .into_iter()
        .filter(|&(_, actor, target, _, _)| {
            let count = attacks.entry((actor, target)).or_insert(0);
            *count += 1;
            *count <= 2
        })
        .take(24)
        .map(|(index, _, _, _, _)| (DefenceCourse::Tactical, index))
        .collect()
}

fn raid_objective_labels(
    config: &Config,
    game: &RaidGame,
    moves: &[(SelfPlayAction, Vec<f32>)],
    horizon: RaidObjectiveGuard,
) -> Result<Vec<RaidObjectiveLabel>, String> {
    let stars = game
        .board
        .pvp_score()
        .ok_or("Missing PvP score for objective labels")?
        .stars;
    moves
        .iter()
        .map(|(action, _)| {
            let board =
                raid_project_objective_action(config, &game.board, SelfPlaySide::Defence, *action)?;
            let immediate = raid_immediate_payable_stars(config, &board)?;
            let following = if immediate > stars {
                immediate
            } else {
                raid_objective_attack_ceiling(config, &board, stars, horizon)?
            };
            Ok(RaidObjectiveLabel {
                stars,
                immediate,
                following,
            })
        })
        .collect()
}

fn raid_tactical_strikes(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    fuel: &mut usize,
) -> Result<Option<Vec<Battle>>, String> {
    let mut unique = BTreeSet::new();
    let mut positions = Vec::new();
    for action in std::iter::once(SelfPlayAction::Hold).chain(
        self_play_action_candidates(config, board, side, false)
            .into_iter()
            .map(|edge| edge.action)
            .filter(|action| *action != SelfPlayAction::Finish),
    ) {
        let Some(next_fuel) = fuel.checked_sub(1) else {
            return Ok(None);
        };
        *fuel = next_fuel;
        let after = raid_project_objective_action(config, board, side, action)?;
        if unique.insert(self_play_position(&after, side.other())) {
            positions.push(after);
        }
    }
    Ok(Some(positions))
}

fn raid_tactical_exchange_score(
    config: &Config,
    board: &Battle,
    material_before_choice: &Battle,
    mode: RaidTacticalExchange,
    fuel: &mut usize,
) -> Result<Option<f64>, String> {
    let casualty_basis = matches!(mode, RaidTacticalExchange::Casualties)
        .then(|| self_play_sides(material_before_choice, SelfPlaySide::Attack));
    let score = |after: &Battle| {
        if let Some(result) = self_play_terminal(after) {
            return f64::INFINITY.copysign(result);
        }
        if let Some((raiders, guards)) = &casualty_basis {
            let lost = |ids: &[usize]| {
                ids.iter()
                    .copied()
                    .filter(|&index| after.units[index].hp <= 0)
                    .map(|index| lab_value(&material_before_choice.units[index]))
                    .sum::<f64>()
            };
            lost(guards) - lost(raiders)
        } else {
            self_play_material(after)
        }
    };
    if self_play_terminal(board).is_some() {
        return Ok(Some(score(board)));
    }
    let Some(mut replies) = raid_tactical_strikes(config, board, SelfPlaySide::Attack, fuel)?
    else {
        return Ok(None);
    };
    replies.sort_by(|a, b| score(b).total_cmp(&score(a)));
    if mode.immediate() {
        return Ok(replies.first().map(score));
    }
    let mut worst = f64::NEG_INFINITY;
    for reply in replies {
        let after_exchange = if self_play_terminal(&reply).is_some() {
            score(&reply)
        } else {
            let Some(counters) =
                raid_tactical_strikes(config, &reply, SelfPlaySide::Defence, fuel)?
            else {
                return Ok(None);
            };
            counters.iter().map(&score).fold(f64::INFINITY, f64::min)
        };
        worst = worst.max(after_exchange);
        if worst == f64::INFINITY {
            break;
        }
    }
    Ok(Some(worst))
}

fn raid_tactical_exchange_choice(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    [chosen, baseline]: [usize; 2],
    course: Option<DefenceCourse>,
    mode: RaidTacticalExchange,
    model: &RaidSiegeModel,
) -> Result<Option<RaidObjectiveReview>, String> {
    // At quiet positions let the strategic plan decide where to move.
    if !edges.iter().any(|edge| {
        matches!(
            edge.action,
            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
        )
    }) && !self_play_under_pressure(&game.board, SelfPlaySide::Defence)
    {
        return Ok(None);
    }
    let Some(score) = game.board.pvp_score() else {
        return Ok(None);
    };
    if matches!(mode, RaidTacticalExchange::ImmediateAfterStar) && score.stars == 0 {
        return Ok(None);
    }
    let choices = if let Some(ranker) = &model.tactical_ranker {
        ranker.offers(
            config,
            game,
            edges,
            [chosen, baseline],
            course,
            model.plans.has_hq_shortlist(),
        )?
    } else {
        let mut choices = raid_defence_courses(config, game, edges, baseline, course)?;
        let mut known = BTreeSet::from([chosen]);
        choices.retain(|&(_, index)| known.insert(index));
        choices.extend(raid_objective_rescue_moves(&game.board, edges, &known, 8));
        choices
    };
    if choices.is_empty() {
        return Ok(None);
    }
    let original = raid_project_objective_action(
        config,
        &game.board,
        SelfPlaySide::Defence,
        edges[chosen].action,
    )?;
    let expected_stars = |board: &Battle| {
        model
            .value
            .pvp_probabilities(config, board, SelfPlaySide::Attack)
            .map(|probabilities| {
                probabilities
                    .iter()
                    .enumerate()
                    .map(|(stars, p)| stars as f64 * p)
                    .sum::<f64>()
            })
    };
    let value_limit = matches!(mode, RaidTacticalExchange::ImmediateValueGuard)
        .then(|| expected_stars(&original))
        .flatten();
    let mut fuel = 1_800;
    let Some(mut best) =
        raid_tactical_exchange_score(config, &original, &game.board, mode, &mut fuel)?
    else {
        return Ok(None);
    };
    if best == f64::NEG_INFINITY {
        return Ok(None);
    }
    let mut reference_stars = None;
    let mut reply = None;
    let mut offers = 0;
    for (course, index) in choices {
        offers += 1;
        let branch = raid_project_objective_action(
            config,
            &game.board,
            SelfPlaySide::Defence,
            edges[index].action,
        )?;
        let Some(value) =
            raid_tactical_exchange_score(config, &branch, &game.board, mode, &mut fuel)?
        else {
            break;
        };
        if value + 1e-8 >= best
            || value_limit
                .is_some_and(|limit| expected_stars(&branch).is_none_or(|value| value > limit))
        {
            continue;
        }
        let reference = if let Some(stars) = reference_stars {
            stars
        } else {
            let stars = raid_objective_attack_ceiling(
                config,
                &original,
                score.stars,
                RaidObjectiveGuard::RescueThreshold,
            )?;
            reference_stars = Some(stars);
            stars
        };
        if raid_objective_attack_ceiling(
            config,
            &branch,
            score.stars,
            RaidObjectiveGuard::RescueThreshold,
        )? > reference
        {
            continue;
        }
        let proposal = edges[index].action;
        if matches!(mode, RaidTacticalExchange::ImmediateChargeScreen)
            && let SelfPlayAction::Charge { actor, target, .. } = proposal
            && branch.units[target].hp > 0
            && raid_uncompensated_guard_loss(
                config,
                &game.board,
                edges[chosen].action,
                proposal,
                actor,
            )?
        {
            continue;
        }
        best = value;
        reply = Some((course, index));
        if best == f64::NEG_INFINITY {
            break;
        }
    }
    Ok(Some(RaidObjectiveReview { reply, offers }))
}
