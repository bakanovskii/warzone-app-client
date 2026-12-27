const SELF_PLAY_POLICY_INPUTS: usize = 32;
const BLOCKADE_FIELDS: usize = 16;
const ROUTE_POLICY_INPUTS: usize = SELF_PLAY_POLICY_INPUTS + 2;
const ENTITY_SLOTS: usize = 3;
const ENTITY_FIELDS: usize = 12;
const ENTITY_POLICY_INPUTS: usize = SELF_PLAY_POLICY_INPUTS + 2 * ENTITY_SLOTS * ENTITY_FIELDS;
const ENTITY_FINISH_POLICY: &str = "warzone-self-play-policy-v10";
const ENTITY_FINISH_INPUTS: usize = ENTITY_POLICY_INPUTS + 1;
const ENTITY_CONTEXT_POLICY: &str = "warzone-self-play-policy-v11";
const ENTITY_CONTEXT_INPUTS: usize = ENTITY_FINISH_INPUTS + 8;
const SPATIAL_POLICY_INPUTS: usize = ENTITY_POLICY_INPUTS + 5 * 25 + 4;
const ARCHIVED_ATTACK_POLICY_INPUTS: usize = ENTITY_POLICY_INPUTS + 12;
const ARCHIVED_ATTACK_POLICY: &str = "warzone-self-play-policy-v9";
const SELF_PLAY_POLICY_WEIGHT: f64 = 0.5;
const FINISH_POLICY_INPUTS: usize = 6;
const SUSTAINED_FIRE_INPUTS: usize = 4;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabSelfPlayPolicy {
    format: String,
    training_battles: usize,
    hidden: PolicyLayer,
    #[serde(default)]
    finish_head: Option<[f32; FINISH_POLICY_INPUTS]>,
    #[serde(default)]
    sustained_fire_head: Option<[f32; SUSTAINED_FIRE_INPUTS]>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelfPlayPolicyNeuron {
    weights: Vec<f32>,
    bias: f32,
    output: f32,
}

// Pack once on load. Each lane is a different neuron so LLVM can vectorize
// without reassociating either the feature products or the final output sum.
const POLICY_LANES: usize = 16;
type PolicyColumn = [f32; POLICY_LANES];

#[derive(Clone, Debug)]
struct PolicyBlock {
    columns: Vec<PolicyColumn>,
    bias: PolicyColumn,
    output: PolicyColumn,
    count: usize,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(try_from = "Vec<SelfPlayPolicyNeuron>")]
struct PolicyLayer(std::sync::Arc<[PolicyBlock]>);

impl TryFrom<Vec<SelfPlayPolicyNeuron>> for PolicyLayer {
    type Error = &'static str;

    fn try_from(neurons: Vec<SelfPlayPolicyNeuron>) -> Result<Self, Self::Error> {
        let width = neurons.first().map_or(0, |n| n.weights.len());
        let valid = |w: &f32| w.is_finite() && w.abs() <= 100.;
        if !(1..=128).contains(&neurons.len())
            || !(1..=SPATIAL_POLICY_INPUTS).contains(&width)
            || neurons.iter().any(|n| {
                n.weights.len() != width
                    || !valid(&n.bias)
                    || !valid(&n.output)
                    || !n.weights.iter().all(valid)
            })
        {
            return Err("Invalid self-play policy network");
        }
        let blocks = neurons.chunks(POLICY_LANES).map(|group| {
            let mut block = PolicyBlock {
                columns: vec![[0.; POLICY_LANES]; width],
                bias: [0.; POLICY_LANES],
                output: [0.; POLICY_LANES],
                count: group.len(),
            };
            for (lane, neuron) in group.iter().enumerate() {
                block.bias[lane] = neuron.bias;
                block.output[lane] = neuron.output;
                for (column, weight) in block.columns.iter_mut().zip(&neuron.weights) {
                    column[lane] = *weight;
                }
            }
            block
        });
        Ok(Self(blocks.collect()))
    }
}

impl PolicyLayer {
    fn logit(&self, features: &[f32]) -> f64 {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx") {
            // SAFETY: the runtime check includes OS support for AVX registers.
            return unsafe { self.avx_score(features) };
        }
        self.packed_score(features)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx")]
    fn avx_score(&self, features: &[f32]) -> f64 {
        self.packed_score(features)
    }

    #[inline(always)]
    fn packed_score(&self, features: &[f32]) -> f64 {
        let mut score = -0.0_f32;
        for block in self.0.iter() {
            let mut sums = block.bias;
            for (column, &x) in block.columns.iter().zip(features) {
                for lane in 0..POLICY_LANES {
                    sums[lane] += column[lane] * x;
                }
            }
            for (s, w) in sums.iter().zip(block.output).take(block.count) {
                score += s.max(0.) * w;
            }
        }
        f64::from(score)
    }
}

fn self_play_logit(neurons: &[SelfPlayPolicyNeuron], features: &[f32]) -> f64 {
    f64::from(
        neurons
            .iter()
            .map(|n| {
                let activation = n
                    .weights
                    .iter()
                    .zip(features)
                    .fold(n.bias, |sum, (w, x)| sum + w * x)
                    .max(0.);
                activation * n.output
            })
            .sum::<f32>(),
    )
}

impl LabSelfPlayPolicy {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Self::from_bytes(&bytes)
    }

    pub fn load_self_play_seed(path: &std::path::Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Self::parse_network(&bytes, true)
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::parse_network(bytes, false)
    }

    fn parse_network(bytes: &[u8], allow_untrained: bool) -> Result<Self, String> {
        let model: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let valid = |w: &f32| w.is_finite() && w.abs() <= 100.;
        let width = match model.format.as_str() {
            "warzone-self-play-policy-v1" => 28,
            "warzone-self-play-policy-v2" => SELF_PLAY_POLICY_INPUTS,
            "warzone-self-play-policy-v3" => ENTITY_POLICY_INPUTS,
            ENTITY_FINISH_POLICY => ENTITY_FINISH_INPUTS,
            ENTITY_CONTEXT_POLICY => ENTITY_CONTEXT_INPUTS,
            "warzone-self-play-policy-v4" => ROUTE_POLICY_INPUTS,
            "warzone-self-play-policy-v5" => SELF_PLAY_POLICY_INPUTS + BLOCKADE_FIELDS,
            "warzone-self-play-policy-v6" => REPLY_POLICY_INPUTS,
            "warzone-self-play-policy-v7" => COVERAGE_POLICY_INPUTS,
            "warzone-self-play-policy-v8" => SPATIAL_POLICY_INPUTS,
            ARCHIVED_ATTACK_POLICY => ARCHIVED_ATTACK_POLICY_INPUTS,
            _ => return Err("Invalid self-play policy format".into()),
        };
        if (model.training_battles == 0 && !allow_untrained)
            || model
                .hidden
                .0
                .first()
                .is_none_or(|b| b.columns.len() != width)
            || model
                .finish_head
                .as_ref()
                .is_some_and(|head| !head.iter().all(valid))
            || model
                .sustained_fire_head
                .as_ref()
                .is_some_and(|head| !head.iter().all(valid))
        {
            return Err("Invalid self-play policy network".into());
        }
        Ok(model)
    }

    fn apply_priors(
        &self,
        config: &Config,
        battle: &Battle,
        side: SelfPlaySide,
        edges: &mut [SelfPlayEdge],
    ) -> Vec<f64> {
        let probabilities = self.probabilities(config, battle, side, edges);
        for (edge, probability) in edges.iter_mut().zip(&probabilities) {
            edge.prior = Self::mix_prior(edge.prior, *probability);
        }
        probabilities
    }

    fn mix_prior(prior: f64, probability: f64) -> f64 {
        (1. - SELF_PLAY_POLICY_WEIGHT) * prior + SELF_PLAY_POLICY_WEIGHT * probability
    }

    fn archived_reply_priors(
        &self,
        config: &Config,
        battle: &Battle,
        edges: &[SelfPlayEdge],
    ) -> Vec<f64> {
        let members = archived_attack_shortlist(edges);
        let candidates: Vec<_> = members
            .iter()
            .map(|&i| SelfPlayEdge::new(edges[i].action, 0.))
            .collect();
        let mut priors: Vec<_> = edges
            .iter()
            .map(|edge| edge.prior * (1. - SELF_PLAY_POLICY_WEIGHT))
            .collect();
        for (i, probability) in members.into_iter().zip(self.probabilities(
            config,
            battle,
            SelfPlaySide::Attack,
            &candidates,
        )) {
            priors[i] += SELF_PLAY_POLICY_WEIGHT * probability;
        }
        priors
    }

    fn finish_bonus(&self, config: &Config, battle: &Battle) -> f64 {
        self.finish_head
            .and_then(|head| {
                pvp_finish_policy_context(config, battle)
                    .ok()
                    .flatten()
                    .map(|(inputs, _)| {
                        f64::from(head.iter().zip(inputs).map(|(w, x)| w * x).sum::<f32>())
                    })
            })
            .unwrap_or(0.)
    }

    fn probabilities(
        &self,
        config: &Config,
        battle: &Battle,
        side: SelfPlaySide,
        edges: &[SelfPlayEdge],
    ) -> Vec<f64> {
        let position = SelfPlayPolicyPosition::new(battle, side);
        let context = PolicyInputContext::new(&self.format, config, &position);
        let can_finish = side == SelfPlaySide::Attack
            && edges
                .iter()
                .any(|edge| edge.action == SelfPlayAction::Finish);
        let finish_bonus = if can_finish {
            self.finish_bonus(config, battle)
        } else {
            0.
        };
        let sustained_fire = self
            .sustained_fire_head
            .filter(|_| can_finish)
            .and_then(|head| {
                let plan = pvp_sustained_fire(config, battle)?;
                let bonus = head
                    .iter()
                    .zip(plan.features)
                    .map(|(w, x)| w * x)
                    .sum::<f32>();
                Some((plan.action(), f64::from(bonus)))
            });
        let mut logits: Vec<_> = edges
            .iter()
            .map(|edge| {
                let base = context.with_features(&position, edge.action, |x| self.hidden.logit(x));
                match (edge.action, sustained_fire) {
                    (SelfPlayAction::Finish, _) => base + finish_bonus,
                    (action, Some((shot, bonus))) if action == shot => base + bonus,
                    _ => base,
                }
            })
            .collect();
        let max = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        logits
            .iter_mut()
            .for_each(|value| *value = (*value - max).exp());
        let total = logits.iter().sum::<f64>();
        logits.iter_mut().for_each(|value| *value /= total);
        logits
    }
}

fn archived_attack_shortlist(edges: &[SelfPlayEdge]) -> Vec<usize> {
    let mut ranked: Vec<_> = (0..edges.len()).collect();
    ranked.sort_unstable_by(|&a, &b| {
        edges[b]
            .prior
            .total_cmp(&edges[a].prior)
            .then_with(|| a.cmp(&b))
    });
    let (mut moves, mut shots) = (0, 0);
    ranked.retain(|&i| match edges[i].action {
        SelfPlayAction::Move { .. } => {
            moves += 1;
            moves <= 32
        }
        SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. } => {
            shots += 1;
            shots <= 24
        }
        SelfPlayAction::Finish | SelfPlayAction::Hold => true,
    });
    ranked
}

fn archived_attack_wide_shortlist(edges: &[SelfPlayEdge]) -> Vec<usize> {
    const LIMIT: usize = 160;
    let mut shortlist = archived_attack_shortlist(edges);
    let mut present: BTreeSet<_> = shortlist.iter().copied().collect();
    let mut additional: Vec<_> = (0..edges.len())
        .filter(|index| !present.contains(index))
        .collect();
    additional.sort_unstable_by(|&a, &b| edges[b].prior.total_cmp(&edges[a].prior).then(a.cmp(&b)));
    let mut selected_per_actor = BTreeMap::<usize, usize>::new();
    for &index in &additional {
        let SelfPlayAction::Move { actor, .. } = edges[index].action else {
            continue;
        };
        let count = selected_per_actor.entry(actor).or_default();
        if *count < 4 && shortlist.len() < LIMIT {
            *count += 1;
            present.insert(index);
            shortlist.push(index);
        }
    }
    for index in additional {
        if shortlist.len() == LIMIT {
            break;
        }
        if present.insert(index) {
            shortlist.push(index);
        }
    }
    shortlist
}

/// Stationary supporting fire can be updated for a single move or kill without replaying it.
struct SelfPlayEntityContext {
    friendly_volley: Vec<i32>,
    hostile_volley: Vec<i32>,
    hold_anchor: [i32; 2],
}

impl SelfPlayEntityContext {
    // The local slots omit fights elsewhere on the board. Reuse the two
    // pre-action volley tables once per position, including for unseen moves.
    fn board_features(&self, position: &SelfPlayPolicyPosition<'_>) -> [f32; 8] {
        let force = |side: &[usize], incoming: &[i32]| {
            let mut hp = 0_f32;
            let mut exposed = 0_f32;
            let mut lethal = 0_f32;
            for &i in side {
                let unit = &position.battle.units[i];
                hp += unit.hp as f32;
                exposed += f32::from(incoming[i] > 0);
                lethal += f32::from(incoming[i] >= unit.hp);
            }
            [hp / 64., exposed / 6., lethal / 6.]
        };
        let mut x = [0.; 8];
        x[..3].copy_from_slice(&force(&position.friends, &self.hostile_volley));
        x[3..6].copy_from_slice(&force(&position.enemies, &self.friendly_volley));
        if let Some(score) = position.battle.pvp_score() {
            x[6] = score.stars as f32 / 3.;
            x[7] = score.destroyed as f32 / score.total.max(1) as f32;
        }
        x
    }

    fn new(position: &SelfPlayPolicyPosition<'_>) -> Self {
        let units = &position.battle.units;
        let volley = |side: &[usize]| {
            units
                .iter()
                .map(|target| {
                    side.iter()
                        .map(|&i| &units[i])
                        .filter(|u| u.direct_fire_at(u.distance_to(target)))
                        .map(|u| u.damage_to(target))
                        .sum()
                })
                .collect()
        };
        let hold_anchor = position.headquarters.map_or_else(
            || {
                let count = position.friends.len().max(1) as i32;
                std::array::from_fn(|axis| {
                    position
                        .friends
                        .iter()
                        .map(|&i| units[i].cell()[axis])
                        .sum::<i32>()
                        / count
                })
            },
            Unit::cell,
        );
        Self {
            friendly_volley: volley(&position.friends),
            hostile_volley: volley(&position.enemies),
            hold_anchor,
        }
    }

    fn features(
        &self,
        position: &SelfPlayPolicyPosition<'_>,
        action: SelfPlayAction,
    ) -> [f32; ENTITY_POLICY_INPUTS] {
        let mut out = [0.; ENTITY_POLICY_INPUTS];
        let secondary = position.piercing_losses(action);
        out[..SELF_PLAY_POLICY_INPUTS]
            .copy_from_slice(&position.features_after_hits(action, &secondary));
        let units = &position.battle.units;
        let (actor, target, anchor) = match action {
            SelfPlayAction::Hold | SelfPlayAction::Finish => (None, None, self.hold_anchor),
            SelfPlayAction::Move { actor, cell } => (Some(actor), None, cell),
            SelfPlayAction::Shot { actor, target } => {
                (Some(actor), Some(target), units[actor].cell())
            }
            SelfPlayAction::Charge {
                actor,
                target,
                cell,
            } => (Some(actor), Some(target), cell),
        };
        let stationary_hit = |shooter: &Unit, victim: &Unit| {
            i32::from(shooter.direct_fire_at(shooter.distance_to(victim)))
                * shooter.damage_to(victim)
        };
        let damage = actor.zip(target).map_or(0, |(a, t)| {
            self.friendly_volley[t] + units[a].damage_to(&units[t])
                - stationary_hit(&units[a], &units[t])
        });
        let killed = target.filter(|&t| damage >= units[t].hp && position.enemies.contains(&t));
        for (team, indices) in [&position.friends, &position.enemies]
            .into_iter()
            .enumerate()
        {
            // Preserve all four sort keys, including the unit index on ties.
            let mut nearest = [(i32::MAX, i32::MAX, i32::MAX, usize::MAX); ENTITY_SLOTS];
            for &i in indices {
                if Some(i) == actor
                    || Some(i) == killed
                    || secondary.iter().any(|&(v, d)| i == v && d == units[i].hp)
                {
                    continue;
                }
                let [x, y] = units[i].cell();
                let candidate = (
                    position.bounds[i].distance_from(anchor),
                    x - anchor[0],
                    y - anchor[1],
                    i,
                );
                let mut slot = ENTITY_SLOTS - 1;
                if candidate < nearest[slot] {
                    while slot > 0 && candidate < nearest[slot - 1] {
                        nearest[slot] = nearest[slot - 1];
                        slot -= 1;
                    }
                    nearest[slot] = candidate;
                }
            }
            for (slot, (gap, dx, dy, i)) in nearest.into_iter().enumerate() {
                if i == usize::MAX {
                    break;
                }
                let unit = &units[i];
                let hp = unit.hp
                    - if target == Some(i) {
                        damage
                    } else {
                        secondary
                            .iter()
                            .find(|(t, _)| *t == i)
                            .map_or(0, |&(_, loss)| loss)
                    };
                let incoming = if team == 0 {
                    self.hostile_volley[i]
                        - killed.map_or(0, |t| stationary_hit(&units[t], unit))
                        - secondary
                            .iter()
                            .filter(|&&(t, d)| d == units[t].hp && position.enemies.contains(&t))
                            .map(|&(t, _)| stationary_hit(&units[t], unit))
                            .sum::<i32>()
                } else {
                    self.friendly_volley[i]
                        + actor.map_or(0, |a| {
                            i32::from(units[a].direct_fire_at(gap)) * units[a].damage_to(unit)
                                - stationary_hit(&units[a], unit)
                        })
                };
                let hq_gap = position.headquarters.map_or(0, |hq| unit.distance_to(hq));
                let start = SELF_PLAY_POLICY_INPUTS + (team * ENTITY_SLOTS + slot) * ENTITY_FIELDS;
                out[start..start + ENTITY_FIELDS].copy_from_slice(&[
                    1.,
                    dx.clamp(-24, 24) as f32 / 24.,
                    dy.clamp(-24, 24) as f32 / 24.,
                    gap.min(24) as f32 / 24.,
                    hp as f32 / 16.,
                    unit.attack as f32 / 8.,
                    unit.distance as f32 / 8.,
                    unit.speed as f32 / 8.,
                    f32::from(unit.heavy),
                    f32::from(unit.can_move_and_attack()),
                    hq_gap.min(24) as f32 / 24.,
                    (incoming as f32 / hp.max(1) as f32).min(2.),
                ]);
            }
        }
        out
    }
}

struct SelfPlayPolicyPosition<'a> {
    battle: &'a Battle,
    bounds: Vec<CellBounds>,
    side: SelfPlaySide,
    friends: Vec<usize>,
    enemies: Vec<usize>,
    headquarters: Option<&'a Unit>,
}

impl<'a> SelfPlayPolicyPosition<'a> {
    fn new(battle: &'a Battle, side: SelfPlaySide) -> Self {
        let (friends, enemies) = self_play_sides(battle, side);
        Self {
            battle,
            bounds: battle.units.iter().map(Unit::distance_bounds).collect(),
            side,
            friends,
            enemies,
            headquarters: lab_headquarters(battle),
        }
    }

    fn piercing_losses(&self, action: SelfPlayAction) -> Vec<(usize, i32)> {
        match action {
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
                raid_piercing_losses(self.battle, &self.friends, target)
            }
            _ => Vec::new(),
        }
    }

    fn features(&self, action: SelfPlayAction) -> [f32; SELF_PLAY_POLICY_INPUTS] {
        self.features_after_hits(action, &self.piercing_losses(action))
    }

    // The feature order is shared with tools/ai/train_self_play_policy.py.
    fn features_after_hits(
        &self,
        action: SelfPlayAction,
        secondary: &[(usize, i32)],
    ) -> [f32; SELF_PLAY_POLICY_INPUTS] {
        let mut out = [0.; SELF_PLAY_POLICY_INPUTS];
        let flag = |value| f32::from(u8::from(value));
        out[0] = flag(self.side == SelfPlaySide::Attack);
        out[5] = self.friends.len() as f32 / 6.;
        out[6] = self.enemies.len() as f32 / 6.;
        if let Some(hq) = self.headquarters {
            out[28] = hq.hp as f32 / hq.hp_max.max(1) as f32;
        }
        let units = &self.battle.units;
        let (actor, target, cell, kind) = match action {
            SelfPlayAction::Hold | SelfPlayAction::Finish => {
                out[1] = 1.;
                return out;
            }
            SelfPlayAction::Move { actor, cell } => (actor, None, cell, 2),
            SelfPlayAction::Shot { actor, target } => (actor, Some(target), units[actor].cell(), 3),
            SelfPlayAction::Charge {
                actor,
                target,
                cell,
            } => (actor, Some(target), cell, 4),
        };
        out[kind] = 1.;
        let unit = &units[actor];
        let origin = unit.cell();
        out[7] = unit.hp as f32 / unit.hp_max.max(1) as f32;
        out[8] = unit.hp as f32 / 16.;
        out[9] = unit.attack as f32 / 8.;
        out[10] = unit.range() as f32 / 8.;
        out[11] = unit.speed as f32 / 8.;
        out[12] = flag(unit.heavy);
        out[13] = cheb(origin, cell) as f32 / 8.;
        if let Some(hq) = self.headquarters {
            out[29] = hq.distance_from(origin).min(24) as f32 / 24.;
            out[30] = hq.distance_from(cell).min(24) as f32 / 24.;
            out[31] = flag(target.is_some_and(|i| units[i].id == 1000));
        }
        let mut killed = None;
        if let Some(t) = target {
            let victim = &units[t];
            let damage = unit.damage_to(victim)
                + self
                    .friends
                    .iter()
                    .copied()
                    .filter(|&friend| friend != actor)
                    .filter(|&friend| {
                        units[friend].direct_fire_at(units[friend].distance_to(victim))
                    })
                    .map(|friend| units[friend].damage_to(victim))
                    .sum::<i32>();
            out[21] = victim.hp as f32 / victim.hp_max.max(1) as f32;
            out[22] = victim.attack as f32 / 8.;
            out[23] = victim.range() as f32 / 8.;
            out[24] = (damage as f32 / victim.hp as f32).min(2.);
            out[25] = flag(damage >= victim.hp);
            killed = (damage >= victim.hp).then_some(t);
        }
        let (mut near_before, mut near_after, mut near_friend) = (24, 24, 24);
        let (mut risk_before, mut risk_after) = (0, 0);
        for &t in &self.enemies {
            let foe = &units[t];
            let before = self.bounds[t].distance_from(origin);
            let after = self.bounds[t].distance_from(cell);
            near_before = near_before.min(before);
            near_after = near_after.min(after);
            if foe.direct_fire_at(cheb(foe.cell(), origin)) {
                risk_before += foe.damage_to(unit);
            }
            if unit.direct_fire_at(after) {
                out[18] += 1.;
            }
            if Some(t) != killed && !secondary.iter().any(|&(v, d)| v == t && d == foe.hp) {
                if foe.direct_fire_at(cheb(foe.cell(), cell)) {
                    risk_after += foe.damage_to(unit);
                    out[26] += 1.;
                }
                if foe.can_move_and_attack() && after <= foe.range() {
                    out[27] += 1.;
                }
            }
        }
        for &friend in &self.friends {
            if friend != actor {
                let gap = self.bounds[friend].distance_from(cell);
                near_friend = near_friend.min(gap);
                out[19] += flag(gap <= 3);
            }
        }
        out[14] = near_before as f32 / 24.;
        out[15] = near_after as f32 / 24.;
        out[16] = (risk_before as f32 / unit.hp as f32).min(2.);
        out[17] = (risk_after as f32 / unit.hp as f32).min(2.);
        out[18] /= 6.;
        out[19] /= 6.;
        out[20] = near_friend as f32 / 24.;
        out[26] /= 6.;
        out[27] /= 6.;
        out
    }
}

const REPLY_POLICY_INPUTS: usize = ENTITY_POLICY_INPUTS + 18;

const COVERAGE_POLICY_INPUTS: usize = REPLY_POLICY_INPUTS + 8;

/// Firing positions the raiders could occupy on their next move. Direct guard
/// volleys use the same damage modifiers as play and distinguish any response
/// from a lethal combined response.
fn self_play_building_approaches(
    c: &Config,
    board: &Battle,
    headquarters: Option<usize>,
) -> [f32; 8] {
    let mut out = [0f32; 8];
    let Some(headquarters) = headquarters else {
        return out;
    };
    let (raiders, guards) = self_play_sides(board, SelfPlaySide::Attack);
    let buildings: Vec<_> = board
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.kind == "building" && u.hp > 0 && !u.damaged && u.player_target())
        .collect();
    let map = std::cell::OnceCell::new();
    let mut counted = [[0; 4]; 2];
    for i in raiders {
        let u = &board.units[i];
        let speed = u.speed.clamp(0, 64);
        if u.attack == 0
            || !buildings
                .iter()
                .any(|(_, b)| u.direct_fire_gap(u.distance_to(b)) <= speed)
        {
            continue;
        }
        let map = map.get_or_init(|| board.collisions(c));
        let Some(routes) = distance_map(map, u.cell(), speed, u.heavy) else {
            continue;
        };
        let [x0, y0] = u.cell();
        for x in (x0 - speed).max(1)..=(x0 + speed).min(126) {
            for y in (y0 - speed).max(1)..=(y0 + speed).min(126) {
                let cell = [x, y];
                if cell != u.cell()
                    && (!Battle::free(map, cell) || !(2..=speed + 1).contains(&routes[idx(x, y)]))
                {
                    continue;
                }
                let mut reaches = [false; 2];
                let mut kills = [false; 2];
                for &(id, target) in &buildings {
                    if u.direct_fire_at(target.distance_from(cell)) {
                        let group = usize::from(id != headquarters);
                        reaches[group] = true;
                        kills[group] |= u.damage_to(target) >= target.hp;
                    }
                }
                if !reaches.into_iter().any(|v| v) {
                    continue;
                }
                let answer: i32 = guards
                    .iter()
                    .map(|&j| &board.units[j])
                    .filter(|guard| guard.direct_fire_at(cheb(guard.cell(), cell)))
                    .map(|guard| guard.damage_to(u))
                    .sum();
                for (i, values) in counted.iter_mut().enumerate().filter(|(j, _)| reaches[*j]) {
                    values[0] += 1;
                    values[1] += i32::from(answer == 0);
                    values[2] += i32::from(answer < u.hp);
                    values[3] += i32::from(kills[i]);
                }
            }
        }
    }
    for (values, dest) in counted.into_iter().zip(out.chunks_exact_mut(4)) {
        dest[0] = values[0].min(32) as f32 / 32.;
        dest[1] = values[1] as f32 / values[0].max(1) as f32;
        dest[2] = values[2] as f32 / values[0].max(1) as f32;
        dest[3] = values[3].min(32) as f32 / 32.;
    }
    out
}

/// A grounded root input. The move is applied by the battle engine first, so
/// vacated cells, charge paths and support fire are evaluated on the new board.
struct ReplyPolicyContext<'a> {
    entities: SelfPlayEntityContext,
    config: &'a Config,
    friends: Vec<usize>,
    enemies: Vec<usize>,
    headquarters: Option<usize>,
    movement_probe: Option<Box<std::cell::RefCell<Battle>>>,
    coverage: bool,
}

impl<'a> ReplyPolicyContext<'a> {
    fn new(config: &'a Config, position: &SelfPlayPolicyPosition<'_>, coverage: bool) -> Self {
        Self {
            entities: SelfPlayEntityContext::new(position),
            config,
            coverage,
            friends: position.friends.clone(),
            enemies: position.enemies.clone(),
            // The lab missions have no move-triggered effects. Projecting a
            // legal 1×1 movement needs only its final cell for these inputs.
            movement_probe: config
                .missions
                .get(&position.battle.mission)
                .filter(|m| m.triggers.is_empty())
                .map(|_| Box::new(std::cell::RefCell::new(position.battle.clone()))),
            headquarters: position
                .headquarters
                .and_then(|u| position.battle.index(&u.uid)),
        }
    }

    fn pressure(&self, board: &Battle, side: SelfPlaySide) -> [f32; 6] {
        let (forces, opponents) = self_play_sides(board, side);
        let mut full = vec![0; board.units.len()];
        let mut direct = vec![0; board.units.len()];
        let mut free_headquarters_shot = false;
        let mut pairs = BTreeSet::new();
        for edge in self_play_action_candidates(self.config, board, side, false) {
            let (actor, target, cell) = match edge.action {
                SelfPlayAction::Shot { actor, target } => {
                    (actor, target, board.units[actor].cell())
                }
                SelfPlayAction::Charge {
                    actor,
                    target,
                    cell,
                } => (actor, target, cell),
                _ => continue,
            };
            let victim = &board.units[target];
            let mut attacks_hq = Some(target) == self.headquarters;
            if board.units[actor].id == TANK {
                for (other, damage) in raid_piercing_losses(board, &forces, target) {
                    full[other] = full[other].max(damage);
                    direct[other] = direct[other].max(damage);
                    attacks_hq |= Some(other) == self.headquarters;
                }
            }
            if !attacks_hq && !opponents.contains(&target) {
                continue;
            }
            if pairs.insert((actor, target)) {
                let damage = forces
                    .iter()
                    .copied()
                    .filter(|&i| {
                        i == actor
                            || board.units[i].direct_fire_at(board.units[i].distance_to(victim))
                    })
                    .map(|i| board.units[i].damage_to(victim))
                    .sum::<i32>();
                full[target] = full[target].max(damage);
                if board.units[actor].direct_fire_at(board.units[actor].distance_to(victim)) {
                    direct[target] = direct[target].max(damage);
                }
            }
            if attacks_hq && !free_headquarters_shot {
                free_headquarters_shot = !opponents
                    .iter()
                    .any(|&i| board.units[i].direct_fire_at(cheb(board.units[i].cell(), cell)));
            }
        }
        let mut out = [0.0f32; 6];
        for i in opponents {
            let u = &board.units[i];
            let full = full[i];
            out[0] = out[0].max(i32::min(full, u.hp) as f32 / 16.);
            if full >= u.hp {
                out[1] += 1. / 6.;
                out[2] = out[2].max((u.attack + u.range() + u.speed) as f32 / 24.);
            }
            if direct[i] >= u.hp {
                out[3] += 1. / 6.;
            }
        }
        if let Some(hq) = self.headquarters.filter(|&i| board.units[i].hp > 0) {
            out[4] = (full[hq] as f32 / board.units[hq].hp as f32).min(2.);
            out[5] = f32::from(u8::from(free_headquarters_shot));
        }
        out
    }

    fn features(
        &self,
        position: &SelfPlayPolicyPosition<'_>,
        action: SelfPlayAction,
    ) -> [f32; COVERAGE_POLICY_INPUTS] {
        let mut out = [0.; COVERAGE_POLICY_INPUTS];
        out[..ENTITY_POLICY_INPUTS].copy_from_slice(&self.entities.features(position, action));
        let extra = &mut out[ENTITY_POLICY_INPUTS..];
        if let SelfPlayAction::Move { actor, cell } = action
            && position.battle.units[actor].size() == [1, 1]
            && let Some(probe) = &self.movement_probe
        {
            let mut board = probe.borrow_mut();
            [board.units[actor].x, board.units[actor].y] = cell.map(f64::from);
            self.after_action_features(position, &board, extra);
            board.units[actor].x = position.battle.units[actor].x;
            board.units[actor].y = position.battle.units[actor].y;
        } else {
            let mut after = position.battle.clone();
            if self_play_apply(self.config, &mut after, position.side, action).is_ok() {
                self.after_action_features(position, &after, extra);
            }
        }
        out
    }

    fn after_action_features(
        &self,
        position: &SelfPlayPolicyPosition<'_>,
        after: &Battle,
        extra: &mut [f32],
    ) {
        for (index, forces) in [&self.friends, &self.enemies].into_iter().enumerate() {
            for &i in forces {
                extra[index * 2] += f32::from((after.units[i].hp <= 0) as u8) / 6.;
                extra[index * 2 + 1] +=
                    (position.battle.units[i].hp - after.units[i].hp.max(0)) as f32 / 24.;
            }
        }
        if let Some(hq) = self.headquarters {
            extra[4] = (position.battle.units[hq].hp - after.units[hq].hp.max(0)) as f32
                / position.battle.units[hq].hp_max.max(1) as f32;
        }
        if let Some(winner) = self_play_terminal(after) {
            extra[5] = (winner * position.side.sign()) as f32;
            return;
        }
        extra[6..12].copy_from_slice(&self.pressure(after, position.side));
        extra[12..18].copy_from_slice(&self.pressure(after, position.side.other()));
        if self.coverage {
            extra[18..].copy_from_slice(&self_play_building_approaches(
                self.config,
                after,
                self.headquarters,
            ));
        }
    }
}

struct SpatialPolicyContext {
    entities: SelfPlayEntityContext,
    cells: Vec<[f32; 5]>,
    objective: [f32; 2],
}

impl SpatialPolicyContext {
    fn new(config: &Config, position: &SelfPlayPolicyPosition<'_>) -> Self {
        let battle = position.battle;
        let mut cells: Vec<_> = battle
            .collisions(config)
            .into_iter()
            .map(|tile| {
                let obstruction = match tile {
                    CollisionCell::Free => 0.,
                    CollisionCell::LightUnit(_) => 0.5,
                    CollisionCell::Blocked(_) => 1.,
                };
                [obstruction, 0., 0., 0., 0.]
            })
            .collect();
        for (team, indices) in [(&position.friends), (&position.enemies)]
            .into_iter()
            .enumerate()
        {
            for &i in indices {
                let unit = &battle.units[i];
                let [x, y] = unit.cell();
                if inside(x, y) {
                    cells[idx(x, y)][1 + team] = 1.;
                }
                if unit.attack <= 0 {
                    continue;
                }
                let range = unit.distance.clamp(0, 64);
                for px in (x - range).max(1)..=(x + range).min(126) {
                    for py in (y - range).max(1)..=(y + range).min(126) {
                        if !unit.artillery_blind || unit.direct_fire_at(cheb([x, y], [px, py])) {
                            cells[idx(px, py)][3 + team] += 1. / 6.;
                        }
                    }
                }
            }
        }
        let objective = match config.lab_objective {
            Some(LabObjective::Headquarters) => [0., 1.],
            Some(LabObjective::Raid | LabObjective::Pvp) => [1., 0.],
            _ => [0., 0.],
        };
        Self {
            entities: SelfPlayEntityContext::new(position),
            cells,
            objective,
        }
    }

    fn features(
        &self,
        position: &SelfPlayPolicyPosition<'_>,
        action: SelfPlayAction,
    ) -> [f32; SPATIAL_POLICY_INPUTS] {
        let mut out = [0.; SPATIAL_POLICY_INPUTS];
        out[..ENTITY_POLICY_INPUTS].copy_from_slice(&self.entities.features(position, action));
        let [x, y] = match action {
            SelfPlayAction::Move { cell, .. } | SelfPlayAction::Charge { cell, .. } => cell,
            SelfPlayAction::Shot { target, .. } => position.battle.units[target].cell(),
            SelfPlayAction::Hold | SelfPlayAction::Finish => self.entities.hold_anchor,
        };
        let (patch, tail) = out[ENTITY_POLICY_INPUTS..].split_at_mut(125);
        for (i, tile) in patch.chunks_exact_mut(5).enumerate() {
            let (px, py) = (x + i as i32 / 5 - 2, y + i as i32 % 5 - 2);
            if inside(px, py) {
                tile.copy_from_slice(&self.cells[idx(px, py)]);
            } else {
                tile[0] = 1.;
            }
        }
        tail[..2].copy_from_slice(&self.objective);
        if let Some(hq) = position.headquarters {
            let [hx, hy] = hq.cell();
            tail[2] = (hx - x).clamp(-24, 24) as f32 / 24.;
            tail[3] = (hy - y).clamp(-24, 24) as f32 / 24.;
        }
        out
    }
}

enum PolicyInputContext<'a> {
    Replies(ReplyPolicyContext<'a>),
    Basic(usize),
    Blockade(Option<HeadquartersBlockade>),
    Entities(SelfPlayEntityContext),
    EntitiesWithFinish(SelfPlayEntityContext, Option<[f32; 8]>),
    ArchivedAttack(ArchivedAttackContext),
    Spatial(SpatialPolicyContext),
    Routes(Vec<Option<Vec<u8>>>),
}

impl<'a> PolicyInputContext<'a> {
    fn new(format: &str, config: &'a Config, position: &SelfPlayPolicyPosition<'_>) -> Self {
        match format {
            ARCHIVED_ATTACK_POLICY => Self::ArchivedAttack(ArchivedAttackContext::new(position)),
            "warzone-self-play-policy-v6" => {
                Self::Replies(ReplyPolicyContext::new(config, position, false))
            }
            "warzone-self-play-policy-v7" => {
                Self::Replies(ReplyPolicyContext::new(config, position, true))
            }
            "warzone-self-play-policy-v8" => {
                Self::Spatial(SpatialPolicyContext::new(config, position))
            }
            "warzone-self-play-policy-v5" => {
                Self::Blockade(HeadquartersBlockade::new(config, position))
            }
            "warzone-self-play-policy-v3" => Self::Entities(SelfPlayEntityContext::new(position)),
            ENTITY_FINISH_POLICY | ENTITY_CONTEXT_POLICY => {
                let entities = SelfPlayEntityContext::new(position);
                let board =
                    (format == ENTITY_CONTEXT_POLICY).then(|| entities.board_features(position));
                Self::EntitiesWithFinish(entities, board)
            }
            "warzone-self-play-policy-v4" => Self::Routes(firing_routes(config, position)),
            "warzone-self-play-policy-v1" => Self::Basic(28),
            _ => Self::Basic(SELF_PLAY_POLICY_INPUTS),
        }
    }

    fn with_features<T>(
        &self,
        position: &SelfPlayPolicyPosition<'_>,
        action: SelfPlayAction,
        use_inputs: impl FnOnce(&[f32]) -> T,
    ) -> T {
        match self {
            Self::Blockade(context) => {
                let mut x = [0.; SELF_PLAY_POLICY_INPUTS + BLOCKADE_FIELDS];
                x[..SELF_PLAY_POLICY_INPUTS].copy_from_slice(&position.features(action));
                if let Some(context) = context {
                    x[SELF_PLAY_POLICY_INPUTS..]
                        .copy_from_slice(&context.features(position, action));
                }
                use_inputs(&x)
            }
            Self::Replies(context) => {
                let width = if context.coverage {
                    COVERAGE_POLICY_INPUTS
                } else {
                    REPLY_POLICY_INPUTS
                };
                use_inputs(&context.features(position, action)[..width])
            }
            Self::Basic(width) => use_inputs(&position.features(action)[..*width]),
            Self::Entities(entities) => use_inputs(&entities.features(position, action)),
            Self::EntitiesWithFinish(entities, board) => {
                let mut x = [0.; ENTITY_CONTEXT_INPUTS];
                x[..ENTITY_POLICY_INPUTS].copy_from_slice(&entities.features(position, action));
                x[ENTITY_POLICY_INPUTS] = f32::from(action == SelfPlayAction::Finish);
                if let Some(board) = board {
                    x[ENTITY_FINISH_INPUTS..].copy_from_slice(board);
                    use_inputs(&x)
                } else {
                    use_inputs(&x[..ENTITY_FINISH_INPUTS])
                }
            }
            Self::ArchivedAttack(context) => use_inputs(&context.features(position, action)),
            Self::Spatial(spatial) => use_inputs(&spatial.features(position, action)),
            Self::Routes(routes) => {
                let mut features = [0.; ROUTE_POLICY_INPUTS];
                features[..SELF_PLAY_POLICY_INPUTS].copy_from_slice(&position.features(action));
                if let SelfPlayAction::Move {
                    actor,
                    cell: [x, y],
                } = action
                    && let Some(field) = &routes[actor]
                {
                    let [ox, oy] = position.battle.units[actor].cell();
                    features[32] = f32::from(field[idx(ox, oy)]) / f32::from(ROUTE_FAR);
                    features[33] = f32::from(field[idx(x, y)]) / f32::from(ROUTE_FAR);
                }
                use_inputs(&features)
            }
        }
    }
}

struct ArchivedAttackContext {
    entities: SelfPlayEntityContext,
    structures: Vec<CellBounds>,
    origin_gap: Vec<std::cell::OnceCell<f32>>,
    can_finish: bool,
    progress: [f32; 5],
}

impl ArchivedAttackContext {
    fn new(position: &SelfPlayPolicyPosition<'_>) -> Self {
        let board = position.battle;
        let score = board.pvp_score();
        let threshold = board
            .pvp
            .as_ref()
            .and_then(|arena| arena.destruction_percent)
            .unwrap_or(30);
        let progress = score.map_or([0.; 5], |score| {
            let total = score.total.max(1);
            let missing = (total * threshold as usize)
                .div_ceil(100)
                .saturating_sub(score.destroyed);
            [
                score.stars as f32 / 3.,
                score.destroyed as f32 / total as f32,
                missing as f32 / total as f32,
                f32::from(score.headquarters),
                board.energy.min(200) as f32 / 200.,
            ]
        });
        Self {
            entities: SelfPlayEntityContext::new(position),
            origin_gap: vec![std::cell::OnceCell::new(); board.units.len()],
            can_finish: board.pvp_can_finish(),
            structures: board
                .units
                .iter()
                .enumerate()
                .filter_map(|(i, u)| {
                    (u.hp > 0 && !u.damaged && u.player_target() && crate::pvp::eligible(u))
                        .then_some(position.bounds[i])
                })
                .collect(),
            progress,
        }
    }

    fn features(
        &self,
        position: &SelfPlayPolicyPosition<'_>,
        action: SelfPlayAction,
    ) -> [f32; ARCHIVED_ATTACK_POLICY_INPUTS] {
        let mut features = [0.; ARCHIVED_ATTACK_POLICY_INPUTS];
        let (shared, objective) = features.split_at_mut(ENTITY_POLICY_INPUTS);
        shared.copy_from_slice(&self.entities.features(position, action));
        objective[..5].copy_from_slice(&self.progress);
        objective[5] = f32::from(action == SelfPlayAction::Finish);
        objective[6] = f32::from(self.can_finish);
        let units = &position.battle.units;
        let (actor, destination, target) = match action {
            SelfPlayAction::Move { actor, cell } => (actor, cell, None),
            SelfPlayAction::Shot { actor, target } => (actor, units[actor].cell(), Some(target)),
            SelfPlayAction::Charge {
                actor,
                target,
                cell,
            } => (actor, cell, Some(target)),
            SelfPlayAction::Finish | SelfPlayAction::Hold => return features,
        };
        objective[7] = f32::from(target.is_some_and(|target| crate::pvp::eligible(&units[target])));
        let unit = &units[actor];
        objective[8] = *self.origin_gap[actor].get_or_init(|| {
            self.structures
                .iter()
                .map(|bounds| unit.attack_gap(bounds.distance_from(unit.cell())).min(24))
                .min()
                .unwrap_or(24) as f32
                / 24.
        });
        let mut nearest = 24;
        let mut in_range = 0;
        for bounds in &self.structures {
            let gap = unit.attack_gap(bounds.distance_from(destination));
            nearest = nearest.min(gap);
            in_range += usize::from(gap == 0);
        }
        objective[9] = nearest as f32 / 24.;
        objective[10] = in_range.min(12) as f32 / 12.;
        objective[11] = target.map_or(0., |i| units[i].hp.min(80) as f32 / 80.);
        features
    }
}

fn raid_attack_target_type(board: &Battle, action: SelfPlayAction) -> Option<usize> {
    let target = match action {
        SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
            &board.units[target]
        }
        _ => return None,
    };
    if target.player_target() && crate::pvp::eligible(target) {
        Some(1)
    } else if target.player_target() && target.kind == "unit" && target.attack > 0 {
        Some(0)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct RaidAttackHistory {
    recent: u8,
    shots: u32,
    buildings: u32,
}

impl RaidAttackHistory {
    fn is_empty(&self) -> bool {
        self.shots == 0
    }

    fn observe(&mut self, target: usize) {
        self.recent = (self.recent << 1 | target as u8) & 63;
        self.shots += 1;
        self.buildings += target as u32;
    }

    fn features(self) -> Option<[f64; 5]> {
        (!self.is_empty()).then(|| {
            [
                f64::from(self.recent & 1),
                f64::from((self.recent & 7).count_ones()) / f64::from(self.shots.min(3)),
                f64::from(self.recent.count_ones()) / f64::from(self.shots.min(6)),
                f64::from(self.buildings) / f64::from(self.shots),
                f64::from(self.shots.min(20)) / 20.,
            ]
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidAttackFocusLogit<const N: usize> {
    coefficients: Vec<f64>,
    intercept: f64,
}

impl<const N: usize> RaidAttackFocusLogit<N> {
    fn valid(&self) -> bool {
        self.coefficients.len() == N
            && self
                .coefficients
                .iter()
                .chain([&self.intercept])
                .all(|w| w.is_finite() && w.abs() <= 1_000.)
    }

    fn score(&self, inputs: impl IntoIterator<Item = f64>) -> f64 {
        inputs
            .into_iter()
            .zip(&self.coefficients)
            .fold(self.intercept, |value, (x, w)| value + x * w)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabRaidAttackFocus {
    format: String,
    board: RaidAttackFocusLogit<18>,
    extended: RaidAttackFocusLogit<23>,
}

#[derive(Default)]
struct RaidAttackFocusOptions {
    count: u32,
    charges: u32,
    damage: f32,
    lethal: f32,
    risk: Option<f32>,
}

impl RaidAttackFocusOptions {
    fn observe(&mut self, features: &[f32]) {
        self.count += 1;
        self.charges += u32::from(features[4] > 0.);
        self.damage = self.damage.max(features[24]);
        self.lethal = self.lethal.max(features[25]);
        self.risk = Some(
            self.risk
                .map_or(features[17], |risk| risk.min(features[17])),
        );
    }

    fn features(&self) -> [f64; 5] {
        [
            f64::from(self.count.min(20)) / 20.,
            f64::from(self.damage),
            f64::from(self.lethal),
            f64::from(self.risk.unwrap_or_default()),
            f64::from(self.charges) / f64::from(self.count.max(1)),
        ]
    }
}

impl LabRaidAttackFocus {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let contents =
            std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let model: Self = serde_json::from_slice(&contents)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if model.format != "warzone-raid-attack-focus-v1"
            || !model.board.valid()
            || !model.extended.valid()
        {
            return Err(format!("{}: invalid attack focus model", path.display()));
        }
        Ok(model)
    }

    fn reweight(&self, board: &Battle, edges: &mut [SelfPlayEdge], history: [f64; 5]) {
        let position = SelfPlayPolicyPosition::new(board, SelfPlaySide::Attack);
        let context = ArchivedAttackContext::new(&position);
        let mut options = [
            RaidAttackFocusOptions::default(),
            RaidAttackFocusOptions::default(),
        ];
        for i in archived_attack_shortlist(edges) {
            if let Some(group) = raid_attack_target_type(board, edges[i].action) {
                options[group].observe(&context.features(&position, edges[i].action));
            }
        }
        if options.iter().any(|group| group.count == 0) {
            return;
        }
        let headquarters = position.headquarters.map_or(0., |unit| {
            f64::from(unit.hp) / f64::from(unit.hp_max.max(1))
        });
        let counts = [
            position.friends.len() as f64 / 6.,
            position.enemies.len() as f64 / 6.,
            headquarters,
        ];
        let features = counts
            .into_iter()
            .chain(context.progress.map(f64::from))
            .chain(options.map(|group| group.features()).into_iter().flatten());
        let adjustment =
            self.extended.score(features.clone().chain(history)) - self.board.score(features);
        let mut mass = [0.; 2];
        for edge in edges.iter() {
            if let Some(group) = raid_attack_target_type(board, edge.action) {
                mass[group] += edge.prior;
            }
        }
        if mass.iter().any(|p| *p <= 0.) {
            return;
        }
        let log_odds = (mass[1] / mass[0]).ln() + adjustment;
        let building = 1. / (1. + (-log_odds).exp());
        let total = mass.iter().sum::<f64>();
        let scale = [
            total * (1. - building) / mass[0],
            total * building / mass[1],
        ];
        for edge in edges {
            if let Some(group) = raid_attack_target_type(board, edge.action) {
                edge.prior *= scale[group];
            }
        }
    }
}

// Turns required before a stationary shot is legal, assuming other pieces stay put.
// Seven encodes both an unreachable cell and a route longer than six moves.
const ROUTE_FAR: u8 = 7;

fn firing_routes(config: &Config, position: &SelfPlayPolicyPosition<'_>) -> Vec<Option<Vec<u8>>> {
    let battle = position.battle;
    let mut fields = vec![None; battle.units.len()];
    let mut targets: Vec<_> = position.enemies.iter().map(|&i| &battle.units[i]).collect();
    if let Some(hq) = position.headquarters {
        if position.side == SelfPlaySide::Attack {
            targets.push(hq);
        } else if targets
            .iter()
            .any(|u| u.attack > 0 && u.direct_fire_at(u.distance_to(hq)))
        {
            targets.retain(|u| u.attack > 0 && u.direct_fire_at(u.distance_to(hq)));
        }
    }
    if targets.is_empty() {
        return fields;
    }
    for &i in &position.friends {
        let unit = &battle.units[i];
        if unit.kind != "unit" || unit.speed <= 0 || unit.attack <= 0 || unit.can_move_and_attack()
        {
            continue;
        }
        let map = battle.collisions_ignoring(config, Some(&unit.uid));
        let heavy = if position.side == SelfPlaySide::Attack {
            battle.movement_heavy(unit)
        } else {
            unit.heavy
        };
        fields[i] = Some(turns_to_firing_range(
            &map,
            &targets,
            unit.distance,
            unit.speed.clamp(1, 64),
            heavy,
        ));
    }
    fields
}

fn turns_to_firing_range(
    map: &[CollisionCell],
    targets: &[&Unit],
    range: i32,
    speed: i32,
    heavy: bool,
) -> Vec<u8> {
    let mut turns = vec![ROUTE_FAR; map.len()];
    let mut frontier = Vec::new();
    for target in targets {
        let [x, y] = target.cell();
        let [w, h] = if target.kind == "unit" {
            [1, 1]
        } else {
            target.size()
        };
        let left = x - w / 2;
        let top = y - h / 2;
        for x in (left - range).max(1)..=(left + w - 1 + range).min(126) {
            for y in (top - range).max(1)..=(top + h - 1 + range).min(126) {
                let k = idx(x, y);
                if map[k] == CollisionCell::Free && turns[k] != 0 {
                    turns[k] = 0;
                    frontier.push([x, y]);
                }
            }
        }
    }
    // Traverse backwards from valid firing squares. Light units can cross
    // friendly or hostile infantry, but must end each movement turn on a free square.
    let mut seen = vec![0_u8; map.len()];
    let mut next_turn = Vec::new();
    let mut next_step = Vec::new();
    for turn in 1..ROUTE_FAR {
        for _ in 0..speed {
            if frontier.is_empty() {
                break;
            }
            for [x, y] in frontier.drain(..) {
                for (dx, dy) in WAVE {
                    let p = [x + dx, y + dy];
                    if !(1..=126).contains(&p[0]) || !(1..=126).contains(&p[1]) {
                        continue;
                    }
                    let k = idx(p[0], p[1]);
                    if turns[k] < turn || seen[k] == turn || !map[k].allows_transit(heavy) {
                        continue;
                    }
                    seen[k] = turn;
                    next_step.push(p);
                    if map[k] == CollisionCell::Free {
                        turns[k] = turn;
                        next_turn.push(p);
                    }
                }
            }
            std::mem::swap(&mut frontier, &mut next_step);
        }
        frontier.clear();
        if next_turn.is_empty() {
            break;
        }
        std::mem::swap(&mut frontier, &mut next_turn);
    }
    turns
}
