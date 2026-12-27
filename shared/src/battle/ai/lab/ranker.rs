const LAB_RANK_INPUTS: usize = LAB_FEATURES + 7;
const LAB_CONTEXT_INPUTS: usize = LAB_RANK_INPUTS + 8;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LabNetwork {
    branches: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    keep_baseline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value_mix: Option<f64>,
    center: Vec<f64>,
    scale: Vec<f64>,
    hidden: Vec<LabNeuron>,
    bias: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LabNeuron {
    weights: Vec<f64>,
    bias: f64,
    output: f64,
}

impl LabNetwork {
    fn valid(&self) -> bool {
        let valid_number = |value: &f64| value.is_finite() && value.abs() <= 10_000.;
        (1..=64).contains(&self.branches)
            && self.value_mix.is_none_or(|mix| (0. ..=0.5).contains(&mix))
            && matches!(self.center.len(), LAB_RANK_INPUTS | LAB_CONTEXT_INPUTS)
            && self.scale.len() == self.center.len()
            && (1..=64).contains(&self.hidden.len())
            && valid_number(&self.bias)
            && self.center.iter().all(valid_number)
            && self
                .scale
                .iter()
                .all(|value| *value > 0. && valid_number(value))
            && self.hidden.iter().all(|neuron| {
                neuron.weights.len() == self.center.len()
                    && valid_number(&neuron.bias)
                    && valid_number(&neuron.output)
                    && neuron.weights.iter().all(valid_number)
            })
    }

    fn predict(&self, inputs: &[f64]) -> f64 {
        let mut normalized = [0.; LAB_CONTEXT_INPUTS];
        for i in 0..self.center.len() {
            normalized[i] = (inputs[i] - self.center[i]) * self.scale[i];
        }
        self.hidden.iter().fold(self.bias, |score, neuron| {
            let activated = neuron
                .weights
                .iter()
                .zip(normalized)
                .fold(neuron.bias, |sum, (weight, value)| sum + weight * value)
                .tanh();
            score + neuron.output * activated
        })
    }

    fn rank(&self, battle: &Battle, branch: &LabBranch) -> f64 {
        if self.center.len() == LAB_CONTEXT_INPUTS {
            self.predict(&lab_rank_context(battle, branch))
        } else {
            self.predict(&lab_rank_inputs(battle, branch))
        }
    }

    fn outcome_adjustment(&self, battle: &Battle, branch: &LabBranch, tactical: f64) -> f64 {
        self.value_mix.map_or(0., |mix| {
            mix * (self.rank(battle, branch) - tactical).clamp(-0.50, 0.50)
        })
    }
}

fn lab_rank_inputs(battle: &Battle, branch: &LabBranch) -> [f64; LAB_RANK_INPUTS] {
    // Kept in the same order as the JSONL reader in tools/ai/train_battle_ranker.py.
    let mut inputs = [0.; LAB_RANK_INPUTS];
    inputs[..LAB_FEATURES].copy_from_slice(&branch.features);
    let health = |unit: &Unit| f64::from(unit.hp) / f64::from(unit.hp_max.max(1));
    let actor = match branch.decision.as_ref().map(|decision| &decision.plan) {
        Some(Plan::Move(i, _)) => {
            inputs[7] = 1.;
            &battle.units[*i]
        }
        Some(Plan::Attack(i, t, _)) => {
            let target = &battle.units[*t];
            inputs[8] = 1.;
            inputs[12] = health(target);
            inputs[13] = f64::from(target.attack) / 8.;
            &battle.units[*i]
        }
        None => return inputs,
    };
    inputs[9] = health(actor);
    inputs[10] = f64::from(actor.attack) / 8.;
    inputs[11] = f64::from(actor.distance) / 8.;
    inputs
}

fn lab_rank_context(battle: &Battle, branch: &LabBranch) -> [f64; LAB_CONTEXT_INPUTS] {
    let mut inputs = [0.; LAB_CONTEXT_INPUTS];
    inputs[..LAB_RANK_INPUTS].copy_from_slice(&lab_rank_inputs(battle, branch));
    let incoming = |state: &Battle, guard: &Unit| {
        let damage: i32 = state
            .units
            .iter()
            .filter(|u| u.own && u.hp > 0 && u.direct_fire_at(u.distance_to(guard)))
            .map(|u| u.damage_to(guard))
            .sum();
        f64::from(damage) / f64::from(guard.hp.max(1))
    };
    let current = &branch.position;
    inputs[16] = current
        .units
        .iter()
        .filter(|u| u.enemy && u.hp > 0)
        .map(|u| incoming(current, u))
        .fold(0., f64::max);
    inputs[17] = lab_headquarters(current).map_or(0., |hq| incoming(current, hq));
    inputs[20] = f64::from(u8::from(branch.hq_intercept));
    inputs[21] = current
        .units
        .iter()
        .filter(|u| u.enemy && u.hp > 0 && u.can_move_and_attack())
        .count() as f64
        / 4.;
    if let Some(plan) = branch.decision.as_ref().map(|d| &d.plan) {
        let (i, charged) = match plan {
            Plan::Move(i, _) => (*i, false),
            Plan::Attack(i, _, route) => (*i, route.is_some()),
        };
        inputs[14] = incoming(current, &current.units[i]);
        inputs[15] = incoming(battle, &battle.units[i]);
        inputs[18] = f64::from(u8::from(current.units[i].heavy));
        inputs[19] = f64::from(u8::from(charged));
    }
    inputs
}

impl Checkpoint {
    fn shortlist(&self, battle: &Battle, candidates: Vec<LabBranch>) -> Vec<LabBranch> {
        let Some(limit) = self
            .search_limit()
            .filter(|&limit| limit < candidates.len())
        else {
            return candidates;
        };
        let mut ranked: Vec<_> = candidates
            .into_iter()
            .enumerate()
            .map(|(index, branch)| {
                let score = match &self.network {
                    Some(model) if index == 0 && model.keep_baseline => f64::INFINITY,
                    Some(model) => model.rank(battle, &branch),
                    None => self.score(&branch.features),
                };
                (index, score, branch)
            })
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked.truncate(limit);
        // Preserve the candidate generator's tie order during tactical scoring.
        ranked.sort_unstable_by_key(|(index, _, _)| *index);
        ranked.into_iter().map(|(_, _, branch)| branch).collect()
    }
}
