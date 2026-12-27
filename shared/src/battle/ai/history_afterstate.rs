//! Offline evaluation of a defence action with the orders seen before the reply.
use super::*;

const INPUTS: usize = PVP_VALUE_BASE + RAID_OBJECTIVE_FIELDS + RAID_PRESSURE_FEATURES;
const _: () = assert!(INPUTS == 151);
const LOCAL_INPUTS: usize = 56;

// These channels are computed on the position immediately before the defensive
// reply. Never use actor indices, persistent IDs, or the result of a rollout.
fn describe_unit(unit: &Unit) -> [f64; 12] {
    let [x, y] = unit.cell();
    [
        f64::from(x) / 128.,
        f64::from(y) / 128.,
        f64::from(unit.hp) / 32.,
        f64::from(unit.hp) / f64::from(unit.hp_max.max(1)),
        f64::from(unit.attack) / 8.,
        f64::from(unit.distance) / 8.,
        f64::from(unit.speed) / 8.,
        f64::from(unit.heavy),
        f64::from(unit.can_move_and_attack()),
        f64::from(unit.has_infantry_damage_bonus()),
        f64::from(unit.resists_infantry()),
        f64::from(unit.kind != "unit"),
    ]
}

fn neighbour(unit: &Unit, origin: [i32; 2]) -> [f64; 5] {
    let [x, y] = unit.cell();
    [
        f64::from(x - origin[0]) / 16.,
        f64::from(y - origin[1]) / 16.,
        f64::from(unit.hp) / 32.,
        f64::from(unit.attack) / 8.,
        f64::from(unit.range()) / 8.,
    ]
}

/// The same encoder serves the training export and the native v2 scorer.
/// Legal actions refer to the unmodified root, including the original actor
/// position for a charge and the target's HP before any support fire.
pub(super) fn local_inputs(before: &Battle, action: SelfPlayAction) -> [f64; LOCAL_INPUTS] {
    let mut x = [0.; LOCAL_INPUTS];
    let (kind, index, victim, destination) = match action {
        SelfPlayAction::Move { actor, cell } => (0, actor, None, Some(cell)),
        SelfPlayAction::Shot { actor, target } => (1, actor, Some(target), None),
        SelfPlayAction::Charge {
            actor,
            target,
            cell,
        } => (2, actor, Some(target), Some(cell)),
        SelfPlayAction::Hold | SelfPlayAction::Finish => {
            x[3] = 1.;
            return x;
        }
    };
    x[kind] = 1.;
    let actor = &before.units[index];
    let start = actor.cell();
    let end = destination.unwrap_or(start);
    x[4..16].copy_from_slice(&describe_unit(actor));
    let hq = lab_headquarters(before);
    let hq_distance = |p| hq.map_or(0., |u| f64::from(u.distance_from(p)) / 32.);
    x[28..34].copy_from_slice(&[
        f64::from(end[0]) / 128.,
        f64::from(end[1]) / 128.,
        f64::from(end[0] - start[0]) / 8.,
        f64::from(end[1] - start[1]) / 8.,
        hq_distance(start),
        hq_distance(end),
    ]);

    let (mut guards, towers) = before.attackers();
    guards.extend(towers);
    let secondary = victim.map_or_else(Vec::new, |t| raid_piercing_losses(before, &guards, t));
    let allies = guards.iter().copied().filter(|&i| i != index);
    let killed = victim.filter(|&target| {
        let t = &before.units[target];
        x[16..28].copy_from_slice(&describe_unit(t));
        x[34] = hq_distance(t.cell());
        x[35] = f64::from(actor.distance_to(t)) / 32.;
        // Match self_play_defence_plan. Only the acting unit may charge.
        let damage = actor.damage_to(t);
        let volley = damage
            + allies
                .clone()
                .map(|i| &before.units[i])
                .filter(|u| u.attack > 0 && u.direct_fire_at(u.distance_to(t)))
                .map(|u| u.damage_to(t))
                .sum::<i32>();
        x[36] = f64::from(damage) / 16.;
        x[37] = (f64::from(volley) / f64::from(t.hp.max(1))).min(3.);
        x[38] = f64::from(volley >= t.hp);
        x[39] = f64::from(hq.is_some_and(|u| t.attack_at(t.distance_to(u))));
        volley >= t.hp
    });

    // Compare direct threats at the origin and destination. The latter
    // excludes a raider eliminated by this action. Ranges do not imply paths.
    let mut nearest = None;
    for i in before.own() {
        let u = &before.units[i];
        let risk = f64::from(u.damage_to(actor)) / f64::from(actor.hp.max(1));
        if u.direct_fire_at(u.distance_to(actor)) {
            x[40] += risk;
        }
        if Some(i) == killed || secondary.iter().any(|&(v, d)| v == i && d == u.hp) {
            continue;
        }
        let d = if destination.is_none() {
            u.distance_to(actor)
        } else {
            cheb(end, u.cell())
        };
        if u.direct_fire_at(d) {
            x[41] += risk;
        }
        x[42] += f64::from(actor.direct_fire_at(u.distance_from(end))) / 6.;
        x[43] += f64::from(d <= 3) / 6.;
        let key = (d, u.cell());
        if nearest.is_none_or(|(best, _)| key < best) {
            nearest = Some((key, u));
        }
    }
    let distance = |u: &Unit| u.distance_from(end);
    let closest = allies
        .map(|i| &before.units[i])
        .min_by_key(|u| (distance(u), u.cell()));
    x[44] = f64::from(closest.is_some_and(|u| distance(u) <= 3));
    x[45] = before
        .units
        .iter()
        .filter(|u| u.id != 1000 && u.hp > 0 && !u.damaged && crate::pvp::eligible(u))
        .map(distance)
        .min()
        .map_or(0., |d| f64::from(d) / 32.);
    if let Some(u) = closest {
        x[46..51].copy_from_slice(&neighbour(u, end));
    }
    if let Some((_, u)) = nearest {
        x[51..56].copy_from_slice(&neighbour(u, end));
    }
    x
}

/// A single pre-command board, shared by every action in the exported menu.
/// Keep all living objects, even obstacles and buildings with no active attack.
pub(super) fn tokens(before: &Battle) -> Vec<[f64; 24]> {
    let hq = lab_headquarters(before);
    before
        .units
        .iter()
        .filter(|u| u.hp > 0)
        .map(|u| {
            let mut token = [0.; 24];
            token[..12].copy_from_slice(&describe_unit(u));
            let [w, h] = u.size();
            token[12..].copy_from_slice(&[
                f64::from(u.own),
                f64::from(u.enemy),
                f64::from(u.kind == "building"),
                f64::from(u.kind == "decor"),
                f64::from(u.id == 1000),
                f64::from(crate::pvp::eligible(u)),
                f64::from(u.appropriate),
                f64::from(u.damaged),
                f64::from(w) / 8.,
                f64::from(h) / 8.,
                f64::from(u.range()) / 8.,
                hq.map_or(0., |base| f64::from(u.distance_to(base)) / 32.),
            ]);
            token
        })
        .collect()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attention {
    query: RaidCourseLayer,
    key: RaidCourseLayer,
    value: RaidCourseLayer,
    out: RaidCourseLayer,
}

impl Attention {
    fn valid(&self) -> bool {
        self.query.valid(LOCAL_INPUTS, 16)
            && self.key.valid(32, 16)
            && self.value.valid(32, 16)
            && self.out.valid(16, 4)
    }

    fn relative(token: &[f64; 24], local: &[f64; LOCAL_INPUTS]) -> [f64; 8] {
        let dx = (token[0] - local[28]) * 8.;
        let dy = (token[1] - local[29]) * 8.;
        let d = dx.abs().max(dy.abs());
        [
            dx,
            dy,
            dx.abs(),
            dy.abs(),
            d,
            1. / (1. + d * 16.),
            f64::from(d <= 3. / 16.),
            f64::from(d == 0.),
        ]
    }

    // One query per command. Use online softmax, independently rescaling
    // both heads when a larger logit arrives, without allocating per unit.
    fn residual(
        &self,
        local: &[f64; LOCAL_INPUTS],
        objects: &[[f64; 24]],
    ) -> Result<Vec<f64>, String> {
        if objects.is_empty() {
            return Err("Missing history attention objects".into());
        }
        let query = self.query.forward(local);
        let mut peak = [f64::NEG_INFINITY; 2];
        let mut mass = [0.; 2];
        let mut context = [0.; 16];
        for token in objects {
            let mut input = [0.; 32];
            input[..24].copy_from_slice(token);
            input[24..].copy_from_slice(&Self::relative(token, local));
            let project = |layer: &RaidCourseLayer, i: usize| {
                layer.weights[i]
                    .iter()
                    .zip(&input)
                    .fold(layer.bias[i], |acc, (w, x)| acc + w * x)
            };
            for h in 0..2 {
                let indices = h * 8..h * 8 + 8;
                let score = indices
                    .clone()
                    .map(|j| query[j] * project(&self.key, j))
                    .sum::<f64>()
                    / 8_f64.sqrt();
                let next = peak[h].max(score);
                let old = (peak[h] - next).exp();
                let weight = (score - next).exp();
                mass[h] = mass[h] * old + weight;
                peak[h] = next;
                for j in indices {
                    context[j] = context[j] * old + weight * project(&self.value, j);
                }
            }
        }
        for (i, x) in context.iter_mut().enumerate() {
            *x /= mass[i / 8];
        }
        Ok(self.out.forward(&context))
    }
}

const PAIR_WIDTH: usize = INPUTS + LOCAL_INPUTS;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PairNetwork {
    #[serde(default)]
    context: bool,
    center: Vec<f64>,
    scale: Vec<f64>,
    hidden: RaidCourseLayer,
    middle: RaidCourseLayer,
    out: RaidCourseLayer,
    threshold: f64,
    risk: f64,
}

struct PairOption {
    action: SelfPlayAction,
    terminal: Option<u32>,
    cost: f64,
    x: Vec<f64>,
}

impl PairNetwork {
    fn valid(&self) -> bool {
        self.center.len() == PAIR_WIDTH
            && self.scale.len() == PAIR_WIDTH
            && self.center.iter().all(|n| n.is_finite())
            && self.scale.iter().all(|&n| n.is_finite() && n > 0.)
            && self
                .hidden
                .valid(3 * PAIR_WIDTH + 3 + 2 * usize::from(self.context), 64)
            && self.middle.valid(64, 32)
            && self.out.valid(32, 2)
            && (-100. ..=1.).contains(&self.threshold)
            && (0. ..=100.).contains(&self.risk)
    }

    fn score(
        &self,
        alt: &PairOption,
        mix: &PairOption,
        stock: SelfPlayAction,
        margin: f64,
        context: [f64; 2],
    ) -> f64 {
        let mut x = Vec::with_capacity(3 * PAIR_WIDTH + 3 + 2 * usize::from(self.context));
        x.extend_from_slice(&alt.x);
        x.extend_from_slice(&mix.x);
        x.extend(alt.x.iter().zip(&mix.x).map(|(a, b)| a - b));
        let a = f64::from(alt.action == stock);
        let b = f64::from(mix.action == stock);
        x.extend([a, b, (alt.cost - margin * a) - (mix.cost - margin * b)]);
        if self.context {
            x.extend(context);
        }
        let relu = |mut v: Vec<f64>| {
            for x in &mut v {
                *x = x.max(0.);
            }
            v
        };
        let hidden = relu(self.hidden.forward(&x));
        let middle = relu(self.middle.forward(&hidden));
        let logits = self.out.forward(&middle);
        let sigmoid = |v: f64| 1. / (1. + (-v).exp());
        sigmoid(logits[0]) - self.risk * sigmoid(logits[1])
    }
}

/// Capture the ordinary selector's afterstates once. It visits the stock
/// command first, followed by the candidate courses in their native order.
pub(super) struct PairMenu<'a> {
    parent: &'a HistoryValue,
    net: &'a PairNetwork,
    rows: Vec<PairOption>,
    context: [f64; 2],
}

impl PairMenu<'_> {
    pub(super) fn record(
        &mut self,
        action: SelfPlayAction,
        terminal: Option<u32>,
        mut x: Vec<f64>,
        local: [f64; LOCAL_INPUTS],
    ) -> Result<f64, String> {
        if let Some(row) = self.rows.iter().find(|row| row.action == action) {
            return Ok(row.cost);
        }
        let cost = match terminal {
            Some(stars) => self.parent.cost(stars),
            None => self.parent.expected_with_objects(x.clone(), &[])?,
        };
        x.extend(local);
        if x.len() != PAIR_WIDTH || !x.iter().all(|v| v.is_finite()) {
            return Err("Invalid pair inputs".into());
        }
        for ((v, mean), scale) in x.iter_mut().zip(&self.net.center).zip(&self.net.scale) {
            *v = ((*v - mean) / scale).clamp(-5., 5.);
        }
        self.rows.push(PairOption {
            action,
            terminal,
            cost,
            x,
        });
        Ok(cost)
    }

    pub(super) fn choose(
        &self,
        selected: SelfPlayAction,
        margin: f64,
    ) -> Result<SelfPlayAction, String> {
        let mix = self
            .rows
            .iter()
            .find(|row| row.action == selected)
            .ok_or("Missing parent action in pair menu")?;
        if mix.terminal == Some(0) {
            return Ok(selected);
        }
        let stock = self.rows[0].action;
        let mut choice = selected;
        let mut cutoff = self.net.threshold;
        for alt in &self.rows {
            if alt.action == selected || alt.terminal.is_some_and(|stars| stars > 0) {
                continue;
            }
            let score = self.net.score(alt, mix, stock, margin, self.context);
            if score > cutoff {
                cutoff = score;
                choice = alt.action;
            }
        }
        Ok(choice)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HistoryValue {
    format: String,
    center: Vec<f64>,
    scale: Vec<f64>,
    hidden: RaidCourseLayer,
    weights: [Vec<f64>; 4],
    bias: [f64; 4],
    attention: Option<Box<Attention>>,
    pair: Option<Box<PairNetwork>>,
    #[serde(skip)]
    win_bonus: f64,
    #[serde(skip)]
    extra_actions: u8,
    #[serde(skip)]
    diverse_targets: bool,
    #[serde(skip)]
    pub(super) review: Option<Box<HistoryReview>>,
}

#[derive(Debug)]
pub(super) struct HistoryReview {
    pub(super) fallback: Option<HistoryValue>,
    pub(super) ties_only: bool,
    forecasts: Vec<RaidReplyForecast>,
}

impl HistoryReview {
    // Both actions face the same fixed opponents, regardless of who is playing.
    // Only the executed action can change the course or consume the window.
    pub(super) fn accepts(
        &self,
        config: &Config,
        board: &Battle,
        value: &LabSelfPlayValue,
        proposed: SelfPlayAction,
        fallback: SelfPlayAction,
    ) -> Result<bool, String> {
        if proposed == fallback {
            return Ok(true);
        }
        let mut scoring = config.clone();
        scoring.lab_pvp_evaluation = RaidEvaluationTerms::Stars;
        for forecast in &self.forecasts {
            let cost = |action| forecast.attack_value(&scoring, board, action, value);
            if cost(proposed)? + forecast.margin >= cost(fallback)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl HistoryValue {
    pub(super) fn pair_menu(&self, energy: i32, budget: u8) -> Option<PairMenu<'_>> {
        self.pair.as_deref().map(|net| PairMenu {
            parent: self,
            net,
            rows: Vec::new(),
            context: [f64::from(energy) / 24., f64::from(budget) / 8.],
        })
    }

    /// Normally alternate the strongest action and an unrepresented target
    /// or mover. Optionally spend the same slots on distinct targets first.
    /// Both modes preserve the planner, its courses and all search statistics.
    pub(super) fn extend_courses(
        &self,
        edges: &[SelfPlayEdge],
        reference: usize,
        courses: &mut Vec<(DefenceCourse, usize)>,
    ) {
        if self.extra_actions == 0 {
            return;
        }
        let group = |action| match action {
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
                Some((true, target))
            }
            SelfPlayAction::Move { actor, .. } => Some((false, actor)),
            SelfPlayAction::Hold | SelfPlayAction::Finish => None,
        };
        let mut seen = vec![edges[reference].action];
        seen.extend(courses.iter().map(|&(_, i)| edges[i].action));
        let mut groups: BTreeSet<_> = seen.iter().copied().filter_map(group).collect();
        let mut ranked: Vec<_> = (0..edges.len())
            .filter(|&i| {
                edges[i].action != SelfPlayAction::Finish && !seen.contains(&edges[i].action)
            })
            .collect();
        ranked.sort_unstable_by(|&a, &b| {
            edges[b]
                .compare(&edges[a])
                .then_with(|| edges[b].prior.total_cmp(&edges[a].prior))
                .then(a.cmp(&b))
        });
        for n in 0..self.extra_actions {
            if ranked.is_empty() {
                break;
            }
            // Shots and charges aimed at one unit share a target even if
            // different actors can execute them. The first is highest ranked.
            let new_target = if self.diverse_targets {
                ranked.iter().position(|&i| matches!(
                    group(edges[i].action), Some((true, target)) if !groups.contains(&(true, target))
                ))
            } else {
                None
            };
            let slot = new_target.unwrap_or_else(|| {
                if n % 2 == 0 {
                    return 0;
                }
                ranked
                    .iter()
                    .position(|&i| group(edges[i].action).is_some_and(|key| !groups.contains(&key)))
                    .unwrap_or(0)
            });
            let index = ranked[slot];
            let action = edges[index].action;
            ranked.retain(|&i| edges[i].action != action);
            groups.extend(group(action));
            courses.push((DefenceCourse::Tactical, index));
        }
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let model: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        let width = model.hidden.bias.len();
        let inputs = match (
            model.format.as_str(),
            model.attention.as_deref(),
            model.pair.as_deref(),
        ) {
            ("warzone-history-value-v1", None, None) => INPUTS,
            ("warzone-history-value-v2", None, None) => INPUTS + LOCAL_INPUTS,
            ("warzone-history-value-v3", Some(net), None) if net.valid() => INPUTS + LOCAL_INPUTS,
            ("warzone-history-value-v4", None, Some(net)) if net.valid() => INPUTS,
            _ => return Err("Unknown history afterstate checkpoint format".into()),
        };
        if model.center.len() != inputs
            || model.scale.len() != inputs
            || !model.center.iter().all(|n| n.is_finite())
            || !model.scale.iter().all(|&n| n.is_finite() && n > 0.)
            || !(1..=128).contains(&width)
            || model.hidden.weights.len() != width
            || model.hidden.weights.iter().any(|w| w.len() != inputs)
            || model.weights.iter().any(|w| w.len() != width)
            || !model
                .hidden
                .weights
                .iter()
                .flatten()
                .chain(&model.hidden.bias)
                .chain(model.weights.iter().flatten())
                .chain(&model.bias)
                .all(|n| n.is_finite())
        {
            return Err("Invalid history afterstate checkpoint".into());
        }
        Ok(model)
    }

    // Keep the 0..3 scale for both predictions and official terminal payouts.
    pub(super) fn cost(&self, stars: u32) -> f64 {
        if self.win_bonus == 0. || stars == 0 || stars == 3 {
            return f64::from(stars);
        }
        (f64::from(stars) + self.win_bonus) * 3. / (3. + self.win_bonus)
    }

    #[cfg(test)]
    fn expected(&self, x: Vec<f64>) -> Result<f64, String> {
        self.expected_with_objects(x, &[])
    }

    fn expected_with_objects(&self, mut x: Vec<f64>, objects: &[[f64; 24]]) -> Result<f64, String> {
        if x.len() != self.center.len() || !x.iter().all(|n| n.is_finite()) {
            return Err("Invalid history afterstate inputs".into());
        }
        let mut logits = self.bias;
        if let Some(attention) = &self.attention {
            // The query and geometry use raw local values, before normalization.
            let local = x[INPUTS..].try_into().map_err(|_| "Missing local inputs")?;
            for (logit, delta) in logits.iter_mut().zip(attention.residual(local, objects)?) {
                *logit += delta;
            }
        }
        for ((value, center), scale) in x.iter_mut().zip(&self.center).zip(&self.scale) {
            *value = ((*value - center) / scale).clamp(-5., 5.);
        }
        let hidden = self.hidden.forward(&x);
        for (logit, row) in logits.iter_mut().zip(&self.weights) {
            for (weight, value) in row.iter().zip(&hidden) {
                *logit += weight * value.max(0.);
            }
        }
        if !logits.iter().chain(&hidden).all(|n| n.is_finite()) {
            return Err("Non-finite history afterstate prediction".into());
        }
        let peak = logits.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let p = logits.map(|v| (v - peak).exp());
        Ok(
            (self.cost(1) * p[1] + self.cost(2) * p[2] + self.cost(3) * p[3])
                / p.iter().sum::<f64>(),
        )
    }

    pub(super) fn score(
        &self,
        config: &Config,
        before: &Battle,
        action: SelfPlayAction,
        after: &Battle,
        encoder: &LabSelfPlayValue,
        pressure: &RaidVisiblePressure,
    ) -> Result<f64, String> {
        let mut inputs = raid_afterstate_inputs(config, after, encoder);
        pressure.extend(&mut inputs);
        if self.center.len() == INPUTS + LOCAL_INPUTS {
            inputs.extend(local_inputs(before, action));
        }
        let objects = self.attention.as_ref().map(|_| tokens(before));
        self.expected_with_objects(inputs, objects.as_deref().unwrap_or_default())
    }
}

impl RaidSiegeModel {
    /// Compare a proposed history choice with the stock action or a frozen
    /// fallback on the same shortlist. Negative margins allow limited regret.
    pub fn review_lab_history_choices(
        &mut self,
        fallback: Option<&[u8]>,
        policies: Vec<LabSelfPlayPolicy>,
        width: usize,
        counter_width: usize,
        margin: f64,
    ) -> Result<(), String> {
        if !(1..=4).contains(&policies.len())
            || policies.iter().any(|p| p.format != ARCHIVED_ATTACK_POLICY)
            || !(1..=16).contains(&width)
            || counter_width > 4
            || !(-2. ..=2.).contains(&margin)
        {
            return Err("History review needs 1..=4 archived policies, width 1..=16, counter width 0..=4 and margin in [-2,2]".into());
        }
        let model = self.history_window_mut()?;
        let mut fallback = fallback.map(HistoryValue::parse).transpose()?;
        if model.pair.is_some() || fallback.as_ref().is_some_and(|other| other.pair.is_some()) {
            return Err("History pair selection and review cannot be combined".into());
        }
        if let Some(other) = &mut fallback {
            other.win_bonus = model.win_bonus;
        }
        let forecasts = policies
            .into_iter()
            .map(|policy| RaidReplyForecast {
                width,
                policy: Some(policy),
                margin,
                counter_width,
            })
            .collect();
        model.review = Some(Box::new(HistoryReview {
            fallback,
            forecasts,
            ties_only: false,
        }));
        Ok(())
    }

    /// Keep the original threshold and review only joint winners of the window.
    pub fn limit_lab_history_review_to_ties(&mut self) -> Result<(), String> {
        let review = self
            .history_window_mut()?
            .review
            .as_mut()
            .ok_or("Missing history review")?;
        if review.fallback.is_some() || review.forecasts.iter().any(|f| f.margin < 0.) {
            return Err("Tied choices require a nonnegative review margin and no fallback".into());
        }
        review.ties_only = true;
        Ok(())
    }

    fn history_window_mut(&mut self) -> Result<&mut HistoryValue, String> {
        let [
            RaidAfterstate {
                timing: RaidAfterstateTiming::Window { .. },
                value: RaidAfterstateValue::History(model),
                ..
            },
        ] = self.lab_afterstates.as_mut_slice()
        else {
            return Err("This option requires a history window".into());
        };
        Ok(model)
    }

    pub fn set_lab_history_extra_actions(&mut self, count: u8) -> Result<(), String> {
        if count > 32 {
            return Err("History extra_actions must be in [0,32]".into());
        }
        let model = self.history_window_mut()?;
        if count == 0 && model.diverse_targets {
            return Err("History diverse_targets requires positive extra_actions".into());
        }
        model.extra_actions = count;
        Ok(())
    }

    pub fn enable_lab_history_target_diversity(&mut self) -> Result<(), String> {
        let model = self.history_window_mut()?;
        if model.extra_actions == 0 {
            return Err("History diverse_targets requires positive extra_actions".into());
        }
        model.diverse_targets = true;
        Ok(())
    }

    /// Add a cost for conceding the first star in a laboratory history window.
    pub fn set_lab_history_win_bonus(&mut self, bonus: f64) -> Result<(), String> {
        if !(0. ..=100.).contains(&bonus) {
            return Err("History win_bonus must be in [0,100]".into());
        }
        let model = self.history_window_mut()?;
        model.win_bonus = bonus;
        if let Some(other) = model.review.as_mut().and_then(|r| r.fallback.as_mut()) {
            other.win_bonus = bonus;
        }
        Ok(())
    }

    pub fn use_lab_history_afterstate(
        &mut self,
        bytes: &[u8],
        reply: u16,
        margin: f64,
    ) -> Result<(), String> {
        if reply == 0 || !(0. ..=3.).contains(&margin) {
            return Err("History scoring needs a positive reply and a margin in [0,3]".into());
        }
        if !self.lab_afterstates.is_empty() {
            return Err("History scoring needs a single afterstate intervention".into());
        }
        self.lab_afterstates.push(RaidAfterstate {
            value: RaidAfterstateValue::History(Box::new(HistoryValue::parse(bytes)?)),
            timing: RaidAfterstateTiming::Reply(reply),
            margin,
        });
        Ok(())
    }

    /// Use the first reply with a sufficient gain, considering only visible orders.
    pub fn use_lab_history_window(
        &mut self,
        bytes: &[u8],
        first: u16,
        last: u16,
        margin: f64,
    ) -> Result<(), String> {
        self.use_lab_budgeted_history_window(bytes, first, last, margin, 1, 1)
    }

    /// Count only executed replacements. Gap is the difference of reply numbers.
    pub fn use_lab_budgeted_history_window(
        &mut self,
        bytes: &[u8],
        first: u16,
        last: u16,
        margin: f64,
        max_changes: u8,
        min_gap: u16,
    ) -> Result<(), String> {
        if first == 0 || first > last {
            return Err("A history window needs 1 <= first <= last".into());
        }
        if !(1..=8).contains(&max_changes) || !(1..=320).contains(&min_gap) {
            return Err("A history window needs 1..=8 changes and a gap in 1..=320".into());
        }
        self.use_lab_history_afterstate(bytes, last, margin)?;
        self.lab_afterstates[0].timing = RaidAfterstateTiming::Window {
            first,
            last,
            max_changes,
            min_gap,
            unlock: [first; 8],
        };
        Ok(())
    }

    /// The nth intervention cannot be spent before its release. Unused slots carry over.
    pub fn set_lab_history_unlocks(&mut self, replies: &[u16]) -> Result<(), String> {
        let [
            RaidAfterstate {
                timing:
                    RaidAfterstateTiming::Window {
                        first,
                        last,
                        max_changes,
                        unlock,
                        ..
                    },
                ..
            },
        ] = self.lab_afterstates.as_mut_slice()
        else {
            return Err("Intervention release times require one history window".into());
        };
        if replies.len() != usize::from(*max_changes)
            || !replies.is_sorted()
            || replies.iter().any(|r| r < first || r > last)
        {
            return Err("Expected one ordered release reply per change within the window".into());
        }
        unlock[..replies.len()].copy_from_slice(replies);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint(width: usize) -> Value {
        json!({
            "format": "warzone-history-value-v1",
            "center": vec![0.; INPUTS], "scale": vec![1.; INPUTS],
            "hidden": {"weights": vec![vec![0.; INPUTS]; width], "bias": vec![0.; width]},
            "weights": vec![vec![0.; width]; 4], "bias": vec![0.; 4],
        })
    }

    #[test]
    fn history_v2_requires_the_full_local_block_and_uses_its_last_value() {
        let parse = |v: &Value| HistoryValue::parse(&serde_json::to_vec(v).unwrap());
        let mut v = checkpoint(1);
        let width = INPUTS + LOCAL_INPUTS;
        v["format"] = json!("warzone-history-value-v2");
        assert!(parse(&v).is_err());
        v["center"] = json!(vec![0.; width]);
        v["scale"] = json!(vec![1.; width]);
        assert!(parse(&v).is_err());
        let mut weights = vec![0.; width];
        weights[width - 1] = 4.;
        v["hidden"]["weights"] = json!([weights]);
        v["weights"][0][0] = json!(1.);
        let model = parse(&v).unwrap();
        assert!(model.expected(vec![0.; INPUTS]).is_err());
        let mut inputs = vec![0.; width];
        assert!((model.expected(inputs.clone()).unwrap() - 1.5).abs() < 1e-12);
        inputs[width - 1] = 1.;
        assert!(model.expected(inputs).unwrap() < 0.2);
        v["format"] = json!("warzone-history-value-v1");
        assert!(parse(&v).is_err());
    }

    fn attention_checkpoint() -> Value {
        let mut v = checkpoint(1);
        let width = INPUTS + LOCAL_INPUTS;
        v["format"] = json!("warzone-history-value-v3");
        v["center"] = json!(vec![0.; width]);
        v["scale"] = json!(vec![1.; width]);
        v["hidden"]["weights"] = json!([vec![0.; width]]);
        let layer =
            |n: usize, m: usize| json!({"weights": vec![vec![0.; n]; m], "bias": vec![0.; m]});
        v["attention"] = json!({
            "query": layer(56, 16), "key": layer(32, 16),
            "value": layer(32, 16), "out": layer(16, 4)
        });
        v
    }

    #[test]
    fn history_v3_requires_exact_attention_shapes_and_a_board() {
        let parse = |v: &Value| HistoryValue::parse(&serde_json::to_vec(v).unwrap());
        let v = attention_checkpoint();
        let model = parse(&v).unwrap();
        let x = vec![0.; INPUTS + LOCAL_INPUTS];
        assert!(model.expected(x.clone()).is_err());
        assert_eq!(model.expected_with_objects(x, &[[0.; 24]]).unwrap(), 1.5);
        for (path, replacement) in [
            ("/format", json!("warzone-history-value-v2")),
            ("/attention", Value::Null),
            ("/attention/query/weights/0", json!(vec![0.; 55])),
            ("/attention/key/bias", json!(vec![0.; 8])),
            ("/attention/value/weights", json!(vec![vec![0.; 32]; 15])),
            ("/attention/out/bias", json!(vec![0.; 3])),
            ("/attention/out/weights/3/15", json!(101.)),
        ] {
            let mut malformed = v.clone();
            *malformed.pointer_mut(path).unwrap() = replacement;
            assert!(parse(&malformed).is_err(), "accepted invalid {path}");
        }
    }

    #[test]
    fn history_v3_decodes_two_independent_heads_using_raw_coordinates() {
        let mut v = attention_checkpoint();
        // Force normalized x to zero. The query still sees the raw 0.5.
        v["center"][INPUTS + 28] = json!(0.5);
        v["bias"][0] = json!(2_f64.ln());
        let attn = &mut v["attention"];
        let q = 2. * 8_f64.sqrt() * 2_f64.ln();
        for (i, sign) in [(0, 1.), (15, -1.)] {
            attn["query"]["weights"][i][28] = json!(q * sign);
            attn["key"]["weights"][i][31] = json!(1.);
            attn["value"]["weights"][i][2] = json!(1.);
        }
        attn["out"]["weights"][0][0] = json!(1.);
        attn["out"]["weights"][3][15] = json!(1.);
        let mut near = [0.; 24];
        near[0] = 0.5;
        near[2] = 1.;
        let mut far = [0.; 24];
        far[0] = 0.5 - 2. / 128.;
        far[1] = 3. / 128.;
        let mut local = [0.; LOCAL_INPUTS];
        local[28] = 0.5;
        assert_eq!(
            Attention::relative(&far, &local),
            [-0.125, 0.1875, 0.125, 0.1875, 0.1875, 0.25, 1., 0.]
        );
        let model = HistoryValue::parse(&serde_json::to_vec(&v).unwrap()).unwrap();
        let mut x = vec![0.; INPUTS];
        x.extend(local);
        // Each head weights the near object by 2/3 and 1/3 respectively.
        let lo = (1_f64 / 3.).exp();
        let hi = (2_f64 / 3.).exp();
        let expected = (3. + 3. * lo) / (2. * hi + 2. + lo);
        for objects in [[near, far], [far, near]] {
            let score = model.expected_with_objects(x.clone(), &objects).unwrap();
            assert!((score - expected).abs() < 1e-12);
        }
    }

    fn pair_checkpoint() -> Value {
        let mut v = checkpoint(1);
        let layer =
            |n: usize, m: usize| json!({"weights": vec![vec![0.; n]; m], "bias": vec![0.; m]});
        v["format"] = json!("warzone-history-value-v4");
        v["pair"] = json!({
            "center": vec![0.; 207], "scale": vec![1.; 207],
            "hidden": layer(624, 64), "middle": layer(64, 32), "out": layer(32, 2),
            "threshold": 0., "risk": 1.,
        });
        v
    }

    #[test]
    fn history_v4_rejects_malformed_pairs_and_mixed_formats() {
        let valid = |v: &Value| HistoryValue::parse(&serde_json::to_vec(v).unwrap()).is_ok();
        let v = pair_checkpoint();
        assert!(valid(&v));
        for (path, replacement) in [
            ("/format", json!("warzone-history-value-v1")),
            ("/pair", Value::Null),
            ("/pair/center", json!(vec![0.; 206])),
            ("/pair/scale/206", json!(0.)),
            ("/pair/hidden/weights/63", json!(vec![0.; 623])),
            ("/pair/middle/bias", json!(vec![0.; 31])),
            ("/pair/out/weights/1/31", json!(101.)),
            ("/pair/risk", json!(-0.01)),
            ("/pair/threshold", json!(1.001)),
        ] {
            let mut malformed = v.clone();
            *malformed.pointer_mut(path).unwrap() = replacement;
            assert!(!valid(&malformed), "accepted malformed pair field {path}");
        }
        let mut mixed = v;
        mixed["attention"] = attention_checkpoint()["attention"].take();
        assert!(!valid(&mixed));
    }

    #[test]
    fn history_v4_context_requires_exact_width_and_appends_reply_and_remaining_budget() {
        let parse = |v: &Value| HistoryValue::parse(&serde_json::to_vec(v).unwrap());
        let mut v = pair_checkpoint();
        v["pair"]["context"] = json!(true);
        assert!(parse(&v).is_err());
        v["pair"]["hidden"]["weights"] = json!(vec![vec![0.; 626]; 64]);
        v["pair"]["context"] = json!(false);
        assert!(parse(&v).is_err());
        v["pair"]["context"] = json!(true);
        v["pair"]["hidden"]["weights"][0][624] = json!(1.);
        v["pair"]["hidden"]["weights"][0][625] = json!(2.);
        v["pair"]["middle"]["weights"][0][0] = json!(1.);
        v["pair"]["out"]["weights"][0][0] = json!(1.);
        v["pair"]["threshold"] = json!(0.30);
        let model = parse(&v).unwrap();
        let mix = SelfPlayAction::Hold;
        let alt = SelfPlayAction::Move {
            actor: 0,
            cell: [12, 12],
        };
        for (energy, budget, expected) in [(12, 4, alt), (6, 4, mix), (12, 3, mix)] {
            let mut menu = model.pair_menu(energy, budget).unwrap();
            assert_eq!(menu.context, [energy as f64 / 24., f64::from(budget) / 8.]);
            for action in [mix, alt] {
                menu.record(action, None, vec![0.; INPUTS], [0.; LOCAL_INPUTS])
                    .unwrap();
            }
            assert_eq!(menu.choose(mix, 0.).unwrap(), expected);
        }
    }

    #[test]
    fn history_v4_uses_normalized_difference_stock_flags_and_margin() {
        let mut v = pair_checkpoint();
        let pair = &mut v["pair"];
        pair["scale"][0] = json!(2.);
        pair["center"][206] = json!(1.);
        pair["risk"] = json!(0.5);
        for (j, w) in [
            (0, 0.1),
            (207, 0.2),
            (620, 0.3),
            (621, 0.4),
            (622, 0.5),
            (623, 1.),
        ] {
            pair["hidden"]["weights"][0][j] = json!(w);
        }
        pair["middle"]["weights"][0][0] = json!(1.);
        pair["out"]["weights"][0][0] = json!(1.);
        pair["out"]["bias"][1] = json!(3_f64.ln());
        let model = HistoryValue::parse(&serde_json::to_vec(&v).unwrap()).unwrap();
        let mut menu = model.pair_menu(0, 0).unwrap();
        let alt = SelfPlayAction::Hold;
        let mix = SelfPlayAction::Move {
            actor: 0,
            cell: [12, 12],
        };
        let mut x = vec![0.; INPUTS];
        x[0] = 100.;
        let mut local = [0.; LOCAL_INPUTS];
        local[55] = 3.;
        assert_eq!(menu.record(alt, None, x.clone(), local).unwrap(), 1.5);
        x[0] = 4.;
        local[55] = 2.;
        assert_eq!(menu.record(mix, None, x, local).unwrap(), 1.5);
        assert_eq!(menu.rows[0].x[206], 2.);
        for (stock, adjustment) in [(alt, 0.4 - 0.15), (mix, 0.5 + 0.15)] {
            let logit: f64 = 0.5 + 0.4 + 0.3 + adjustment;
            let expected = 1. / (1. + (-logit).exp()) - 0.5 * 0.75;
            let score = menu
                .net
                .score(&menu.rows[0], &menu.rows[1], stock, 0.15, menu.context);
            assert!((score - expected).abs() < 1e-12);
        }
    }

    #[test]
    fn history_v4_respects_terminal_outcomes_strict_threshold_and_stock_order() {
        let mut v = pair_checkpoint();
        let stock = SelfPlayAction::Hold;
        let mix = SelfPlayAction::Move {
            actor: 0,
            cell: [12, 12],
        };
        let third = SelfPlayAction::Move {
            actor: 0,
            cell: [13, 12],
        };
        for (threshold, stock_stars, mix_stars, expected) in [
            (0., None, None, mix),
            (-0.01, None, None, stock),
            (-0.01, Some(1), None, third),
            (-0.01, Some(3), Some(0), mix),
        ] {
            v["pair"]["threshold"] = json!(threshold);
            let model = HistoryValue::parse(&serde_json::to_vec(&v).unwrap()).unwrap();
            let mut menu = model.pair_menu(0, 0).unwrap();
            for (action, terminal) in [
                (stock, stock_stars),
                (mix, mix_stars),
                (third, None),
                (mix, mix_stars),
            ] {
                menu.record(action, terminal, vec![0.; INPUTS], [0.; LOCAL_INPUTS])
                    .unwrap();
            }
            assert_eq!(menu.rows.len(), 3);
            assert_eq!(menu.choose(mix, 0.1).unwrap(), expected);
        }
    }

    #[test]
    fn history_extra_actions_rank_root_edges_and_diversify_without_duplicates() {
        use SelfPlayAction::{Finish, Move, Shot};
        let edge = |action, visits, total, prior| SelfPlayEdge {
            visits,
            total,
            prior,
            ..SelfPlayEdge::new(action, 0.)
        };
        let movement = |x| Move {
            actor: 0,
            cell: [x, 1],
        };
        let edges = vec![
            edge(movement(1), 20, 10., 0.1),
            edge(movement(2), 10, 4., 0.1),
            edge(movement(3), 9, 3., 0.1),
            edge(movement(4), 9, 4., 0.01),
            edge(movement(4), 2, 1., 0.1),
            edge(
                Shot {
                    actor: 0,
                    target: 3,
                },
                0,
                0.,
                0.05,
            ),
            edge(
                Shot {
                    actor: 0,
                    target: 2,
                },
                0,
                0.,
                0.2,
            ),
            edge(Finish, 30, 20., 0.1),
        ];
        let data = serde_json::to_vec(&checkpoint(1)).unwrap();
        let mut net = HistoryValue::parse(&data).unwrap();
        let offers = |net: &HistoryValue| {
            let mut candidates = vec![(DefenceCourse::Garrison, 1)];
            net.extend_courses(&edges, 0, &mut candidates);
            assert_eq!(candidates[0], (DefenceCourse::Garrison, 1));
            candidates
                .into_iter()
                .skip(1)
                .map(|(course, i)| {
                    assert_eq!(course, DefenceCourse::Tactical);
                    i
                })
                .collect::<Vec<_>>()
        };
        assert!(offers(&net).is_empty());
        net.extra_actions = 2;
        assert_eq!(offers(&net), [3, 6]);
        net.extra_actions = 32;
        assert_eq!(offers(&net), [3, 6, 2, 5]);
    }

    #[test]
    fn diverse_targets_spends_fixed_slots_on_unrepresented_units_then_falls_back() {
        use SelfPlayAction::{Charge, Finish, Hold, Move, Shot};
        let edge = |action, visits| SelfPlayEdge {
            visits,
            ..SelfPlayEdge::new(action, 0.)
        };
        let edges = vec![
            edge(
                Shot {
                    actor: 0,
                    target: 3,
                },
                5,
            ), // stock
            edge(
                Shot {
                    actor: 1,
                    target: 4,
                },
                8,
            ), // planner
            edge(
                Move {
                    actor: 2,
                    cell: [3, 5],
                },
                15,
            ),
            edge(
                Charge {
                    actor: 2,
                    target: 3,
                    cell: [3, 5],
                },
                14,
            ),
            edge(
                Shot {
                    actor: 2,
                    target: 4,
                },
                13,
            ),
            edge(
                Charge {
                    actor: 0,
                    target: 5,
                    cell: [2, 1],
                },
                11,
            ),
            edge(
                Shot {
                    actor: 2,
                    target: 5,
                },
                10,
            ),
            edge(
                Shot {
                    actor: 1,
                    target: 6,
                },
                0,
            ),
            edge(
                Shot {
                    actor: 0,
                    target: 7,
                },
                0,
            ),
            edge(Hold, 1),
            edge(Finish, 50),
        ];
        let mut net = HistoryValue::parse(&serde_json::to_vec(&checkpoint(1)).unwrap()).unwrap();
        let offers = |net: &HistoryValue| {
            let mut candidates = vec![(DefenceCourse::Garrison, 1)];
            net.extend_courses(&edges, 0, &mut candidates);
            assert_eq!(candidates[0], (DefenceCourse::Garrison, 1));
            candidates
                .into_iter()
                .skip(1)
                .map(|(_, i)| i)
                .collect::<Vec<_>>()
        };
        net.extra_actions = 2;
        assert_eq!(offers(&net), [2, 5]);
        net.diverse_targets = true;
        assert_eq!(offers(&net), [5, 7]); // stable tie between the unvisited targets
        for slots in 1..=12 {
            net.extra_actions = slots;
            let ids = offers(&net);
            assert_eq!(ids.len(), usize::from(slots.min(8)));
            assert_eq!(ids[..ids.len().min(3)], [5, 7, 8][..ids.len().min(3)]);
            assert_eq!(
                ids.iter().copied().collect::<BTreeSet<_>>().len(),
                ids.len()
            );
            assert!(!ids.contains(&10));
        }
        assert_eq!(offers(&net)[3], 2); // unrepresented mover once targets run out
    }

    #[test]
    fn diverse_targets_requires_a_history_window_and_positive_width() {
        let mut model = RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap();
        assert!(model.enable_lab_history_target_diversity().is_err());
        let data = serde_json::to_vec(&checkpoint(1)).unwrap();
        model.use_lab_history_window(&data, 2, 24, 0.1).unwrap();
        assert!(model.enable_lab_history_target_diversity().is_err());
        model.set_lab_history_extra_actions(12).unwrap();
        model.enable_lab_history_target_diversity().unwrap();
        assert!(model.set_lab_history_extra_actions(0).is_err());
        assert_eq!(model.history_window_mut().unwrap().extra_actions, 12);
    }

    #[test]
    fn history_window_win_bonus_matches_normalized_terminal_costs() {
        let mut model = RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap();
        let mut data = checkpoint(1);
        // P(0,1,2,3) = (4,2,1,1)/8, E[stars] = 7/8, P(win) = 1/2.
        data["bias"] = json!([4_f64.ln(), 2_f64.ln(), 0., 0.]);
        let data = serde_json::to_vec(&data).unwrap();
        assert!(model.set_lab_history_win_bonus(1.).is_err());
        model.use_lab_history_window(&data, 2, 24, 0.25).unwrap();
        for invalid in [-0.01, 100.01, f64::NAN, f64::INFINITY] {
            assert!(model.set_lab_history_win_bonus(invalid).is_err());
        }
        for bonus in [None, Some(3.), Some(100.), Some(0.)] {
            if let Some(b) = bonus {
                model.set_lab_history_win_bonus(b).unwrap();
            }
            let b = bonus.unwrap_or(0.);
            let RaidAfterstateValue::History(net) = &model.lab_afterstates[0].value else {
                unreachable!()
            };
            assert_eq!(net.cost(0), 0.);
            assert_eq!(net.cost(1), (1. + b) * 3. / (3. + b));
            assert_eq!(net.cost(2), (2. + b) * 3. / (3. + b));
            assert_eq!(net.cost(3), 3.);
            let score = net.expected(vec![0.; INPUTS]).unwrap();
            assert!((score - (0.875 + b * 0.5) * 3. / (3. + b)).abs() < 1e-12);
        }
    }

    #[test]
    fn history_window_is_inclusive_and_excludes_other_afterstate_modes() {
        let value = include_bytes!("../../../../server/models/siege-mini-v2/value.json");
        let mut model = RaidSiegeModel::from_checkpoints(
            value,
            include_bytes!("../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap();
        let data = serde_json::to_vec(&checkpoint(1)).unwrap();
        for (first, last, margin) in [(0, 3, 0.), (4, 3, 0.), (1, 2, f64::NAN), (1, 1, 3.1)] {
            assert!(
                model
                    .use_lab_history_window(&data, first, last, margin)
                    .is_err()
            );
        }
        model.use_lab_history_window(&data, 2, 4, 0.).unwrap();
        let scorer = &model.lab_afterstates[0];
        assert_eq!(
            [1, 2, 3, 4, 5].map(|i| scorer.active(i)),
            [false, true, true, true, false]
        );
        assert!(scorer.tracks_history(1, false));
        assert!(!scorer.tracks_history(3, true));
        assert!(!scorer.tracks_history(5, false));
        assert!(model.use_lab_history_afterstate(&data, 1, 0.).is_err());
        assert!(model.limit_lab_afterstate_to_reply(1).is_err());
        assert!(
            model
                .add_lab_afterstate_reply(5, LabSelfPlayValue::from_bytes(value).unwrap(), 0.)
                .is_err()
        );
        assert!(
            model
                .use_lab_afterstate(LabSelfPlayValue::from_bytes(value).unwrap(), 0.)
                .is_err()
        );
    }

    #[test]
    fn history_window_validates_budget_and_gap_and_keeps_old_memory() {
        let mut model = RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap();
        let data = serde_json::to_vec(&checkpoint(1)).unwrap();
        for (changes, gap) in [(0, 1), (9, 1), (1, 0), (1, 321)] {
            assert!(
                model
                    .use_lab_budgeted_history_window(&data, 1, 500, 0., changes, gap)
                    .is_err()
            );
        }
        model
            .use_lab_budgeted_history_window(&data, 1, 500, 0., 8, 320)
            .unwrap();
        let step = &model.lab_afterstates[0];
        let mut memory = SiegeMemory::default();
        assert!(step.ready(1, &memory));
        memory.lab_history_progress = Some(RaidWindowProgress {
            changes: 7,
            last_reply: 4,
        });
        assert!(!step.ready(323, &memory));
        assert!(step.ready(324, &memory));
        assert!(!step.ready(501, &memory));
        let old: SiegeMemory =
            serde_json::from_value(json!({"lab_history_window_used":true})).unwrap();
        assert!(!step.ready(324, &old));
        assert!(json!(old).get("lab_history_progress").is_none());
    }

    #[test]
    fn history_window_reserves_later_changes_and_keeps_unused_slots() {
        let mut model = RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap();
        let data = serde_json::to_vec(&checkpoint(1)).unwrap();
        model
            .use_lab_budgeted_history_window(&data, 2, 24, 0.1, 3, 2)
            .unwrap();
        for bad in [&[2, 6][..], &[2, 13, 6], &[1, 6, 13], &[2, 6, 25]] {
            assert!(model.set_lab_history_unlocks(bad).is_err());
        }
        model.set_lab_history_unlocks(&[2, 6, 13]).unwrap();
        let step = &model.lab_afterstates[0];
        let mut memory = SiegeMemory::default();
        assert!(step.ready(2, &memory) && step.ready(13, &memory));
        memory.lab_history_progress = Some(RaidWindowProgress {
            changes: 1,
            last_reply: 2,
        });
        assert!(!step.ready(5, &memory) && step.ready(6, &memory));
        memory.lab_history_progress = Some(RaidWindowProgress {
            changes: 2,
            last_reply: 12,
        });
        assert!(!step.ready(13, &memory) && step.ready(14, &memory));
        memory.lab_history_progress = Some(RaidWindowProgress {
            changes: 3,
            last_reply: 14,
        });
        assert!(!step.ready(18, &memory));
    }

    #[test]
    fn history_checkpoint_validates_both_layers_and_normalization() {
        let valid = |v: &Value| HistoryValue::parse(&serde_json::to_vec(v).unwrap()).is_ok();
        assert!(valid(&checkpoint(128)));
        assert!(!valid(&checkpoint(129)));
        assert!(!valid(&checkpoint(0)));
        for (path, replacement) in [
            ("/format", json!("warzone-history-value-v0")),
            ("/center", json!(vec![0.; INPUTS - 1])),
            ("/scale", json!(vec![1.; INPUTS + 1])),
            ("/scale/0", json!(0.)),
            ("/scale/1", json!(-1.)),
            ("/hidden/weights/0", json!(vec![0.; INPUTS - 1])),
            ("/hidden/bias", json!([0., 0.])),
            ("/weights/1", json!([0., 0.])),
            ("/weights", json!(vec![vec![0.]; 3])),
            ("/bias", json!([0., 0., 0.])),
        ] {
            let mut v = checkpoint(1);
            *v.pointer_mut(path).unwrap() = replacement;
            assert!(!valid(&v), "accepted malformed field {path}");
        }
    }

    #[test]
    fn history_score_clamps_normalized_inputs_and_uses_stable_softmax() {
        let mut v = checkpoint(2);
        v["center"][150] = json!(2.);
        v["scale"][150] = json!(0.5);
        v["hidden"]["weights"][0][150] = json!(1.);
        v["hidden"]["weights"][1][0] = json!(1.);
        v["weights"][3] = json!([1., 1.]);
        v["bias"] = json!([1000., 1000., 1000., 1000.]);
        let model = HistoryValue::parse(&serde_json::to_vec(&v).unwrap()).unwrap();
        let mut x = vec![0.; INPUTS];
        x[0] = -3.;
        assert_eq!(model.expected(x.clone()).unwrap(), 1.5);
        for (input, logit) in [(2.5, 1_f64), (100., 5.)] {
            x[150] = input;
            let expected = (3. + 3. * logit.exp()) / (3. + logit.exp());
            assert!((model.expected(x.clone()).unwrap() - expected).abs() < 1e-12);
        }
        x[0] = f64::NAN;
        assert!(model.expected(x).is_err());
        assert!(model.expected(vec![0.; 135]).is_err());
    }
}
