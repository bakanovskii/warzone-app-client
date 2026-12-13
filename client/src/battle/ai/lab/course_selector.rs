const RAID_COURSE_FEATURES: usize = 103;
const RAID_PRESSURE_FEATURES: usize = 16;
const RAID_COURSE_OUTCOMES: usize = 12;

fn raid_pressure_target(target: &Unit) -> usize {
    if target.id == 1000 {
        0
    } else if target.kind == "unit" {
        2
    } else {
        1
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct RaidVisiblePressure {
    first: Option<[f64; 3]>,
    distances: [f64; 3],
    movement: [f64; 3],
    orders: [f64; 5],
    spread: f64,
    active: f64,
}

impl RaidVisiblePressure {
    fn observe(&mut self, queued: &Battle, board: &Battle, hits: &[(usize, usize)]) {
        let raiders = board.own();
        let mut distances = [1_f64; 3];
        for &raider in &raiders {
            let unit = &board.units[raider];
            for target in &board.units {
                if target.own || target.hp <= 0 || !target.player_target() {
                    continue;
                }
                let goal = match target.id {
                    1000 => 0,
                    _ if raid_payout_building(target) => 1,
                    _ if target.kind == "unit" => 2,
                    _ => continue,
                };
                let gap = (unit.distance_to(target) - unit.range()).max(0);
                distances[goal] = distances[goal].min(f64::from(gap) / f64::from(GRID));
            }
        }
        let previous = if self.first.is_none() {
            distances
        } else {
            self.distances
        };
        self.first.get_or_insert(distances);
        for (i, &distance) in distances.iter().enumerate() {
            self.movement[i] = 0.6 * self.movement[i] + 0.4 * (previous[i] - distance);
        }
        self.distances = distances;

        let mut active = BTreeSet::new();
        let mut orders = [0_f64; 5];
        for &(actor, victim) in hits {
            active.insert(actor);
            let victim = &queued.units[victim];
            let goal = raid_pressure_target(victim);
            orders[goal] += 1.;
        }
        for item in &queued.queue {
            if let Queued::Move { u, .. } = item
                && queued.units[*u].own
            {
                active.insert(*u);
                orders[3] += 1.;
            }
        }
        orders[4] = f64::from(u8::from(active.is_empty()));
        for (tracked, order) in self.orders.iter_mut().zip(orders) {
            *tracked = 0.6 * *tracked + 0.4 * (order / 4.).min(1.);
        }
        self.active = active.len() as f64 / raiders.len().max(1) as f64;
        if let Some(&first) = raiders.first() {
            let start = board.units[first].cell();
            self.spread = raiders
                .iter()
                .map(|&index| cheb(start, board.units[index].cell()))
                .max()
                .map_or(0., |span| f64::from(span) / f64::from(GRID));
        }
    }

    fn extend(&self, out: &mut Vec<f64>) {
        out.extend(self.orders);
        out.extend(self.distances);
        out.extend(self.movement);
        out.extend(
            self.first
                .unwrap_or(self.distances)
                .into_iter()
                .zip(self.distances)
                .map(|(first, now)| first - now),
        );
        out.extend([self.spread, self.active]);
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidCourseLayer {
    weights: Vec<Vec<f64>>,
    bias: Vec<f64>,
}

impl RaidCourseLayer {
    fn valid(&self, inputs: usize, outputs: usize) -> bool {
        self.weights.len() == outputs
            && self.bias.len() == outputs
            && self.weights.iter().all(|row| row.len() == inputs)
            && self
                .weights
                .iter()
                .flatten()
                .chain(&self.bias)
                .all(|value| value.is_finite() && value.abs() <= 100.)
    }

    fn forward(&self, inputs: &[f64]) -> Vec<f64> {
        self.weights
            .iter()
            .zip(&self.bias)
            .map(|(row, bias)| {
                row.iter()
                    .zip(inputs)
                    .fold(*bias, |sum, (weight, x)| sum + weight * x)
            })
            .collect()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidCourseNetwork {
    hidden: Option<RaidCourseLayer>,
    output: RaidCourseLayer,
}

impl RaidCourseNetwork {
    fn valid(&self, inputs: usize, outputs: usize) -> bool {
        let hidden = self
            .hidden
            .as_ref()
            .map_or(inputs, |layer| layer.bias.len());
        self.hidden
            .as_ref()
            .is_none_or(|layer| (1..=64).contains(&hidden) && layer.valid(inputs, hidden))
            && self.output.valid(hidden, outputs)
    }

    fn forward(&self, inputs: &[f64]) -> Vec<f64> {
        if let Some(hidden) = &self.hidden {
            let mut values = hidden.forward(inputs);
            values.iter_mut().for_each(|value| *value = value.max(0.));
            self.output.forward(&values)
        } else {
            self.output.forward(inputs)
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidCourseExperts {
    intent: RaidCourseNetwork,
    outcomes: RaidCourseLayer,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidCoursePhaseModel {
    phase: RaidLabCoursePhase,
    mean: Vec<f64>,
    scale: Vec<f64>,
    common: RaidCourseNetwork,
    experts: Option<RaidCourseExperts>,
}

impl RaidCoursePhaseModel {
    fn valid(&self, inputs: usize) -> bool {
        self.mean.len() == inputs
            && self.scale.len() == inputs
            && self.mean.iter().all(|value| value.is_finite())
            && self
                .scale
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0001)
            && self.common.valid(inputs, RAID_COURSE_OUTCOMES)
            && self.experts.as_ref().is_none_or(|experts| {
                experts.intent.valid(inputs, 3)
                    && experts.outcomes.valid(inputs, RAID_COURSE_OUTCOMES * 3)
            })
    }

    fn prediction(&self, features: &[f64]) -> (Vec<f64>, Option<f64>) {
        let inputs: Vec<_> = features
            .iter()
            .zip(&self.mean)
            .zip(&self.scale)
            .map(|((x, mean), scale)| ((x - mean) / scale).clamp(-5., 5.))
            .collect();
        let mut outcomes = self.common.forward(&inputs);
        let mut confidence = None;
        if let Some(experts) = &self.experts {
            let mut mixture = experts.intent.forward(&inputs);
            let max = mixture.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            mixture
                .iter_mut()
                .for_each(|value| *value = (*value - max).exp());
            let sum: f64 = mixture.iter().sum();
            confidence = Some(1. / sum);
            let differentiated = experts.outcomes.forward(&inputs);
            for (p, expert) in mixture
                .into_iter()
                .zip(differentiated.chunks_exact(RAID_COURSE_OUTCOMES))
            {
                for (value, offset) in outcomes.iter_mut().zip(expert) {
                    *value += p / sum * offset;
                }
            }
        }
        (outcomes, confidence)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidCourseSelector {
    format: String,
    replies: u8,
    minimum: f64,
    phases: Vec<RaidCoursePhaseModel>,
    #[serde(default)]
    temporal: bool,
    #[serde(default)]
    intent_confidence: Option<f64>,
}

impl RaidCourseSelector {
    fn inputs(&self) -> usize {
        RAID_COURSE_FEATURES
            + if self.temporal {
                RAID_PRESSURE_FEATURES
            } else {
                0
            }
    }

    fn parse(weights: &[u8]) -> Result<Self, String> {
        let selector: Self = serde_json::from_slice(weights).map_err(|error| error.to_string())?;
        let mut mask = 0;
        if selector.format != "warzone-course-selector-v1"
            || selector.replies == 0
            || !selector.minimum.is_finite()
            || !(0. ..=1.).contains(&selector.minimum)
            || selector.phases.is_empty()
            || selector.intent_confidence.is_some_and(|minimum| {
                !((1. / 3.)..=1.).contains(&minimum)
                    || selector.phases.iter().any(|model| model.experts.is_none())
            })
            || !selector.phases.iter().all(|model| {
                let bit = model.phase.mask();
                let unused = mask & bit == 0;
                mask |= bit;
                unused && model.valid(selector.inputs())
            })
        {
            return Err("Invalid native defence course selector".into());
        }
        Ok(selector)
    }

    fn choose(&self, model: &RaidCoursePhaseModel, features: &[f64]) -> Option<RaidLabCourse> {
        let candidates = [
            RaidLabCourseIntent::HoldObjectives,
            RaidLabCourseIntent::Intercept,
            RaidLabCourseIntent::Exchange,
        ];
        let probability = |logit: f64| 1. / (1. + (-logit).exp());
        let (outcomes, confidence) = model.prediction(features);
        if self
            .intent_confidence
            .is_some_and(|minimum| confidence.is_none_or(|value| value < minimum))
        {
            return None;
        }
        let mut best = None;
        for (intent, prediction) in candidates.into_iter().zip(outcomes.chunks_exact(4)) {
            let hq = probability(prediction[2]);
            let collapse = probability(prediction[3]);
            let utility = prediction[0] + 0.12 * prediction[1] - 0.8 * hq - 0.35 * collapse;
            if utility >= self.minimum
                && hq < 0.16
                && collapse < 0.12
                && best.is_none_or(|(_, previous)| utility > previous)
            {
                best = Some((intent, utility));
            }
        }
        best.map(|(intent, _)| RaidLabCourse {
            phase: model.phase,
            intent,
            replies: self.replies,
            temporal: self.temporal,
        })
    }
}
