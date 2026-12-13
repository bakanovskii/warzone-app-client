const PVP_PATCH_RADIUS: i32 = 4;
const PVP_PATCH_SIZE: usize = (2 * PVP_PATCH_RADIUS + 1) as usize;
const PVP_PATCH_CHANNELS: usize = 6;
const PVP_PATCH_INPUTS: usize = PVP_PATCH_SIZE * PVP_PATCH_SIZE * PVP_PATCH_CHANNELS + 8;
const PVP_VALUE_BASE: usize = SELF_PLAY_VALUE_INPUTS + VALUE_CONTACT_INPUTS + VALUE_POOL_FIELDS;
const PVP_WITHDRAWAL_FIELDS: usize = 6;
const PVP_PATCH_GROUPS: usize = 3;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PvpValuePatchNeuron {
    weights: Vec<f32>,
    bias: f32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PvpValueNeuron {
    weights: Vec<f32>,
    bias: f32,
    output: [f32; 4],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PvpValueHead {
    hidden: Vec<PvpValueNeuron>,
    output_bias: [f32; 4],
    #[serde(default)]
    spatial: Vec<PvpValuePatchNeuron>,
    #[serde(default)]
    side: Option<SelfPlaySide>,
    #[serde(default)]
    standalone: bool,
    #[serde(default)]
    shared_across_turns: bool,
}

#[derive(Serialize)]
struct PvpValuePatch {
    group: usize,
    data: Vec<u8>,
}

fn pvp_value_fraction(hp: i32, maximum: i32) -> u8 {
    (16 * i64::from(hp) / i64::from(maximum.max(1))).clamp(1, 16) as u8
}

fn pvp_value_patches(config: &Config, battle: &Battle) -> Vec<PvpValuePatch> {
    let map = battle.collisions(config);
    let (raiders, guards) = self_play_sides(battle, SelfPlaySide::Attack);
    let mut occupants = vec![[0u8; 4]; map.len()];
    for (i, unit) in battle.units.iter().enumerate() {
        if unit.hp <= 0 || unit.pending {
            continue;
        }
        let [x, y] = unit.cell();
        let [w, h] = unit.size();
        let (left, top) = (x - w / 2, y - h / 2);
        let hp = pvp_value_fraction(unit.hp, unit.hp_max);
        let content = [
            if raiders.contains(&i) { hp } else { 0 },
            if guards.contains(&i) { hp } else { 0 },
            if crate::pvp::eligible(unit) { hp } else { 0 },
            if unit.id == 1000 { hp } else { 0 },
        ];
        for px in left..left + w {
            for py in top..top + h {
                if inside(px, py) {
                    for (current, value) in occupants[idx(px, py)].iter_mut().zip(content) {
                        *current = (*current).max(value);
                    }
                }
            }
        }
    }

    raiders
        .iter()
        .map(|&i| (0, &battle.units[i]))
        .chain(guards.iter().map(|&i| (1, &battle.units[i])))
        .chain(lab_headquarters(battle).map(|hq| (2, hq)))
        .map(|(group, unit)| {
            let [x, y] = unit.cell();
            let mut data = Vec::with_capacity(PVP_PATCH_INPUTS);
            for px in x - PVP_PATCH_RADIUS..=x + PVP_PATCH_RADIUS {
                for py in y - PVP_PATCH_RADIUS..=y + PVP_PATCH_RADIUS {
                    let cell = if inside(px, py) {
                        let at = idx(px, py);
                        let hard = matches!(map[at], CollisionCell::Blocked(_));
                        let light = matches!(map[at], CollisionCell::LightUnit(_));
                        let [own, enemy, building, hq] = occupants[at];
                        [
                            16 * u8::from(hard),
                            16 * u8::from(light),
                            own,
                            enemy,
                            building,
                            hq,
                        ]
                    } else {
                        [16, 0, 0, 0, 0, 0]
                    };
                    data.extend(cell);
                }
            }
            data.extend([
                unit.hp.clamp(0, 32) as u8,
                pvp_value_fraction(unit.hp, unit.hp_max),
                unit.attack.clamp(0, 16) as u8 * 2,
                unit.distance.clamp(0, 16) as u8 * 2,
                unit.speed.clamp(0, 16) as u8 * 2,
                16 * u8::from(unit.heavy),
                16 * u8::from(unit.can_move_and_attack()),
                unit.ability.clamp(0, 32) as u8,
            ]);
            PvpValuePatch { group, data }
        })
        .collect()
}

impl PvpValueHead {
    fn valid(&self, base: usize) -> bool {
        let finite = |x: &f32| x.is_finite() && x.abs() <= 1_000.;
        let width = base + 2 * PVP_PATCH_GROUPS * self.spatial.len();
        self.spatial.len() <= 32
            && (1..=128).contains(&self.hidden.len())
            && self.output_bias.iter().all(finite)
            && self.spatial.iter().all(|n| {
                n.weights.len() == PVP_PATCH_INPUTS && n.weights.iter().chain([&n.bias]).all(finite)
            })
            && self.hidden.iter().all(|n| {
                n.weights.len() == width
                    && n.weights
                        .iter()
                        .chain([&n.bias])
                        .chain(&n.output)
                        .all(finite)
            })
    }

    fn probabilities(&self, base: &[f64], patches: &[PvpValuePatch]) -> [f64; 4] {
        let width = self.spatial.len();
        let mut pooled = vec![0f32; 2 * PVP_PATCH_GROUPS * width];
        let mut counts = [0usize; PVP_PATCH_GROUPS];
        if width > 0 {
            for patch in patches {
                counts[patch.group] += 1;
                let at = 2 * width * patch.group;
                let mut inputs = [0.; PVP_PATCH_INPUTS];
                for (input, &value) in inputs.iter_mut().zip(&patch.data) {
                    *input = f32::from(value) / 16.;
                }
                for (i, neuron) in self.spatial.iter().enumerate() {
                    let x = neuron
                        .weights
                        .iter()
                        .zip(&inputs)
                        .fold(neuron.bias, |sum, (w, v)| sum + w * v)
                        .max(0.);
                    pooled[at + i] += x;
                    pooled[at + width + i] = pooled[at + width + i].max(x);
                }
            }
            for (group, count) in counts.into_iter().enumerate() {
                let start = 2 * width * group;
                for mean in &mut pooled[start..start + width] {
                    *mean /= count.max(1) as f32;
                }
            }
        }
        let mut logits = self.output_bias;
        for neuron in &self.hidden {
            let hidden = neuron
                .weights
                .iter()
                .zip(base.iter().map(|&v| v as f32).chain(pooled.iter().copied()))
                .fold(neuron.bias, |sum, (&weight, x)| sum + weight * x)
                .max(0.);
            for (logit, weight) in logits.iter_mut().zip(neuron.output) {
                *logit += hidden * weight;
            }
        }
        let max = logits.into_iter().fold(f32::NEG_INFINITY, f32::max);
        let probabilities = logits.map(|logit| f64::from(logit - max).exp());
        let total: f64 = probabilities.iter().sum();
        probabilities.map(|p| p / total)
    }

    fn predict(&self, config: &Config, battle: &Battle, base: &[f64]) -> [f64; 4] {
        if self.spatial.is_empty() {
            self.probabilities(base, &[])
        } else {
            self.probabilities(base, &pvp_value_patches(config, battle))
        }
    }
}

fn pvp_withdrawal_features(battle: &Battle) -> [f64; PVP_WITHDRAWAL_FIELDS] {
    let score = battle.pvp_score().expect("Withdrawal needs a PvP score");
    let threshold = battle
        .pvp
        .as_ref()
        .and_then(|arena| arena.destruction_percent)
        .unwrap_or(30);
    let raiders = battle.own();
    let mut reachable = 0;
    let mut closest = 16;
    let mut best_volley = 0.0_f64;
    for building in battle.units.iter().filter(|unit| {
        unit.hp > 0 && !unit.damaged && unit.player_target() && crate::pvp::eligible(unit)
    }) {
        let mut volley = 0;
        for &i in &raiders {
            let unit = &battle.units[i];
            let gap = unit.distance_to(building) - unit.range();
            closest = closest.min(gap.max(0));
            if gap <= 0 {
                volley += unit.damage_to(building).max(0);
            }
        }
        if volley > 0 {
            reachable += 1;
            best_volley = best_volley.max(f64::from(volley) / f64::from(building.hp));
        }
    }
    let remaining = score.total.saturating_sub(score.destroyed);
    let missing = (score.total * threshold as usize)
        .div_ceil(100)
        .saturating_sub(score.destroyed);
    [
        f64::from(score.stars) / 3.,
        score.destroyed as f64 / score.total.max(1) as f64,
        missing.min(12) as f64 / 12.,
        f64::from(reachable) / remaining.max(1) as f64,
        f64::from(closest) / 16.,
        best_volley.min(1.),
    ]
}

const RAID_OBJECTIVE_FIELDS: usize = PVP_WITHDRAWAL_FIELDS + 10;

fn raid_objective_inputs(
    c: &Config,
    battle: &Battle,
    side: SelfPlaySide,
) -> [f64; RAID_OBJECTIVE_FIELDS] {
    let progress = pvp_withdrawal_features(battle);
    let payout = battle.pvp_honor_terms(c).unwrap_or([-100, 33, 67, 100]);
    let scale = payout
        .into_iter()
        .map(i64::unsigned_abs)
        .max()
        .unwrap_or(1)
        .max(1) as f64;
    let score = battle
        .pvp_score()
        .expect("Raid objective needs a PvP score");
    let headquarters = lab_headquarters(battle);
    let hq_gap = headquarters.map_or(0., |hq| {
        battle
            .own()
            .iter()
            .map(|&i| {
                let unit = &battle.units[i];
                ((unit.distance_to(hq) - unit.range()).max(0) as u32)
                    .div_ceil(unit.speed.max(1) as u32)
            })
            .min()
            .unwrap_or(16)
            .min(16) as f64
            / 16.
    });
    let terms = payout.map(|honor| honor as f64 / scale);
    [
        progress[0],
        progress[1],
        progress[2],
        progress[3],
        progress[4],
        progress[5],
        terms[0],
        terms[1],
        terms[2],
        terms[3],
        f64::from(side == SelfPlaySide::Attack),
        f64::from(side == SelfPlaySide::Attack && battle.pvp_can_finish()),
        f64::from(score.headquarters),
        headquarters.map_or(0., |hq| {
            f64::from(hq.hp.max(0)) / f64::from(hq.hp_max.max(1))
        }),
        hq_gap,
        score.total.min(48) as f64 / 48.,
    ]
}

impl LabSelfPlayValue {
    fn pvp_probabilities(
        &self,
        config: &Config,
        battle: &Battle,
        side: SelfPlaySide,
    ) -> Option<[f64; 4]> {
        let prior_head = self.pvp_head.as_ref()?;
        let mut base = self_play_reply_value_inputs(battle, side, self);
        let objective_head = self.pvp_objective_head.as_ref().filter(|head| {
            head.shared_across_turns || head.side.is_none_or(|trained_side| trained_side == side)
        });
        if let Some(head) = objective_head.filter(|head| head.standalone) {
            base.extend(raid_objective_inputs(config, battle, side));
            return Some(head.predict(config, battle, &base));
        }
        let prior = if let Some(withdrawal) = &self.pvp_withdrawal_head
            && side == SelfPlaySide::Defence
            && battle.pvp_can_finish()
        {
            base.extend(pvp_withdrawal_features(battle));
            let distribution = withdrawal.probabilities(&base, &[]);
            base.truncate(PVP_VALUE_BASE);
            distribution
        } else {
            prior_head.predict(config, battle, &base)
        };
        let Some(head) = objective_head else {
            return Some(prior);
        };
        let objective_side = head.side.unwrap_or(side);
        if objective_side != side {
            base = self_play_reply_value_inputs(battle, objective_side, self);
        }
        base.extend(raid_objective_inputs(config, battle, objective_side));
        let residual = head.predict(config, battle, &base);
        let combined = std::array::from_fn::<_, 4, _>(|i| prior[i].max(1e-12) * residual[i]);
        let sum = combined.iter().sum::<f64>();
        Some(combined.map(|p| p / sum))
    }
}
