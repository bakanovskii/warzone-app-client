const SELF_PLAY_VALUE_INPUTS: usize = 31;
const MOBILITY_INPUTS: usize = 8;
const VALUE_GEOMETRY_INPUTS: usize = MOBILITY_INPUTS + 4;
const VALUE_OBJECTIVE_INPUTS: usize = 2;
const VALUE_RELATION_INPUTS: usize = 20;
const VALUE_RELATION_WIDTH: usize = 8;
const VALUE_RELATION_FIELDS: usize = 4 * VALUE_RELATION_WIDTH;
const FINISH_ROUTE_INPUTS: usize = 10;
const FINISH_TIME_SCALE: f64 = 40.;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabSelfPlayValue {
    format: String,
    pub training_battles: usize,
    hidden: Vec<SelfPlayValueNeuron>,
    output_bias: [f64; 3],
    #[serde(default)]
    reply_threat: Option<SelfPlayReplyThreat>,
    #[serde(default)]
    unit_encoder: Vec<ValueUnitNeuron>,
    #[serde(default)]
    relation_encoder: Vec<ValueRelationNeuron>,
    #[serde(default)]
    ply_discount: Option<f64>,
    #[serde(default)]
    finish_time: Option<SelfPlayFinishTime>,
    #[serde(default)]
    pvp_head: Option<PvpValueHead>,
    #[serde(default)]
    pvp_withdrawal_head: Option<PvpValueHead>,
    #[serde(default)]
    pvp_objective_head: Option<PvpValueHead>,
    #[serde(default)]
    raid_plan_head: Option<RaidPlanHead>,
    #[serde(default)]
    pvp_siege_head: Option<RaidSiegeHead>,
    #[serde(default)]
    board_teacher: Option<std::path::PathBuf>,
    #[serde(default)]
    board_teacher_value_only: bool,
    #[serde(default)]
    board_teacher_root_policy: bool,
    #[serde(default)]
    board_teacher_policy_residual: bool,
    #[serde(skip)]
    teacher_worker: Option<std::sync::Mutex<BoardTeacherWorker>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelfPlayFinishTime {
    routes: bool,
    hidden: Vec<SelfPlayPolicyNeuron>,
    bias: f64,
}

impl SelfPlayFinishTime {
    fn width(&self) -> usize {
        SELF_PLAY_VALUE_INPUTS + if self.routes { FINISH_ROUTE_INPUTS } else { 0 }
    }

    fn predict(&self, inputs: &[f32]) -> f64 {
        ((self_play_logit(&self.hidden, inputs) + self.bias) * FINISH_TIME_SCALE).clamp(0., 80.)
    }

    fn turns(&self, config: &Config, battle: &Battle, side: SelfPlaySide) -> f64 {
        if self.routes {
            self.predict(&self_play_finish_inputs(config, battle, side))
        } else {
            self.predict(&self_play_value_features(battle, side).map(|x| x as f32))
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelfPlayValueNeuron {
    weights: Vec<f64>,
    bias: f64,
    output: [f64; 3],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ValueRelationNeuron {
    weights: [f64; VALUE_RELATION_INPUTS],
    bias: f64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelfPlayReplyThreat {
    hidden: Vec<SelfPlayPolicyNeuron>,
    threshold: f64,
}

impl SelfPlayReplyThreat {
    fn detects(&self, features: &[f64; SELF_PLAY_VALUE_INPUTS]) -> bool {
        self_play_logit(&self.hidden, &features.map(|x| x as f32)) >= self.threshold
    }
}

impl LabSelfPlayValue {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut value = Self::from_bytes(&bytes)?;
        if let Some(weights) = &value.board_teacher {
            let weights = path
                .parent()
                .unwrap_or(std::path::Path::new("."))
                .join(weights);
            let worker = BoardTeacherWorker::start(&weights)?;
            if worker.protocol == BoardTeacherProtocol::AttackValue
                && !value.board_teacher_value_only
            {
                return Err("Attack value worker requires board_teacher_value_only".into());
            }
            value.teacher_worker = Some(std::sync::Mutex::new(worker));
        }
        Ok(value)
    }

    pub fn load_self_play_seed(path: &std::path::Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Self::parse_network(&bytes, true)
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::parse_network(bytes, false)
    }

    fn parse_network(bytes: &[u8], allow_untrained: bool) -> Result<Self, String> {
        let value: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let valid = |weight: &f64| weight.is_finite() && weight.abs() <= 1_000.;
        let width = match value.format.as_str() {
            "warzone-self-play-value-v1" => 27,
            "warzone-self-play-value-v2" => SELF_PLAY_VALUE_INPUTS,
            "warzone-self-play-value-v3" => SELF_PLAY_VALUE_INPUTS + MOBILITY_INPUTS,
            "warzone-self-play-value-v4" => SELF_PLAY_VALUE_INPUTS + VALUE_CONTACT_INPUTS,
            "warzone-self-play-value-v5" => {
                SELF_PLAY_VALUE_INPUTS + VALUE_CONTACT_INPUTS + VALUE_POOL_FIELDS
            }
            "warzone-self-play-value-v6" => {
                SELF_PLAY_VALUE_INPUTS
                    + VALUE_CONTACT_INPUTS
                    + VALUE_POOL_FIELDS
                    + VALUE_OBJECTIVE_INPUTS
            }
            "warzone-self-play-value-v7" => {
                SELF_PLAY_VALUE_INPUTS
                    + VALUE_CONTACT_INPUTS
                    + VALUE_POOL_FIELDS
                    + VALUE_GEOMETRY_INPUTS
            }
            "warzone-self-play-value-v8" => {
                SELF_PLAY_VALUE_INPUTS
                    + VALUE_CONTACT_INPUTS
                    + VALUE_POOL_FIELDS
                    + VALUE_RELATION_FIELDS
            }
            _ => return Err("Invalid self-play value format".into()),
        };
        let encoder_len = match value.format.as_str() {
            "warzone-self-play-value-v5"
            | "warzone-self-play-value-v6"
            | "warzone-self-play-value-v7"
            | "warzone-self-play-value-v8" => VALUE_EMBEDDING_WIDTH,
            _ => 0,
        };
        let relation_len = if value.format == "warzone-self-play-value-v8" {
            VALUE_RELATION_WIDTH
        } else {
            0
        };
        if ((value.board_teacher_value_only || value.board_teacher_root_policy)
            && value.board_teacher.is_none())
            || (value.board_teacher_value_only && value.board_teacher_root_policy)
            || (value.board_teacher_policy_residual && !value.board_teacher_root_policy)
            || value.unit_encoder.len() != encoder_len
            || value.pvp_head.as_ref().is_some_and(|head| {
                value.format != "warzone-self-play-value-v5"
                    || head.standalone
                    || head.shared_across_turns
                    || !head.valid(PVP_VALUE_BASE)
            })
            || value.pvp_withdrawal_head.as_ref().is_some_and(|head| {
                value.pvp_head.is_none()
                    || head.standalone
                    || head.shared_across_turns
                    || !head.spatial.is_empty()
                    || !head.valid(PVP_VALUE_BASE + PVP_WITHDRAWAL_FIELDS)
            })
            || value.pvp_objective_head.as_ref().is_some_and(|head| {
                value.pvp_head.is_none()
                    || head.shared_across_turns && (head.standalone || head.side.is_none())
                    || !head.valid(PVP_VALUE_BASE + RAID_OBJECTIVE_FIELDS)
            })
            || value
                .raid_plan_head
                .as_ref()
                .is_some_and(|head| value.pvp_head.is_none() || !head.valid())
            || value
                .pvp_siege_head
                .as_ref()
                .is_some_and(|head| value.pvp_head.is_none() || !head.valid())
            || value.relation_encoder.len() != relation_len
            || value
                .relation_encoder
                .iter()
                .any(|n| !valid(&n.bias) || !n.weights.iter().all(valid))
            || value
                .unit_encoder
                .iter()
                .any(|n| !valid(&n.bias) || !n.weights.iter().all(valid))
            || (value.training_battles == 0 && !allow_untrained)
            || !(1..=128).contains(&value.hidden.len())
            || !value.output_bias.iter().all(valid)
            || value.finish_time.as_ref().is_some_and(|head| {
                !valid(&head.bias)
                    || !(1..=128).contains(&head.hidden.len())
                    || head.hidden.iter().any(|n| {
                        n.weights.len() != head.width()
                            || !n
                                .weights
                                .iter()
                                .chain([&n.bias, &n.output])
                                .all(|w| valid(&f64::from(*w)))
                    })
            })
            || value
                .ply_discount
                .is_some_and(|factor| !(0. < factor && factor <= 1.))
            || value.reply_threat.as_ref().is_some_and(|head| {
                !(1..=128).contains(&head.hidden.len())
                    || !valid(&head.threshold)
                    || head.hidden.iter().any(|n| {
                        n.weights.len() != SELF_PLAY_VALUE_INPUTS
                            || !n
                                .weights
                                .iter()
                                .chain([&n.bias, &n.output])
                                .all(|w| valid(&f64::from(*w)))
                    })
            })
            || value.hidden.iter().any(|neuron| {
                neuron.weights.len() != width
                    || !valid(&neuron.bias)
                    || !neuron.weights.iter().all(valid)
                    || !neuron.output.iter().all(valid)
            })
        {
            return Err("Invalid self-play value network".into());
        }
        Ok(value)
    }

    fn value(&self, config: &Config, battle: &Battle, side: SelfPlaySide) -> f64 {
        let features = self_play_value_features(battle, side);
        let mobility = (self.format == "warzone-self-play-value-v3")
            .then(|| self_play_mobility_features(config, battle, side));
        let entities = (!self.unit_encoder.is_empty())
            .then(|| self_play_value_pool(battle, side, &self.unit_encoder));
        let relations = (!self.relation_encoder.is_empty())
            .then(|| self_play_relation_pool(battle, side, &self.relation_encoder));
        let contact = matches!(
            self.format.as_str(),
            "warzone-self-play-value-v4"
                | "warzone-self-play-value-v5"
                | "warzone-self-play-value-v6"
                | "warzone-self-play-value-v7"
                | "warzone-self-play-value-v8"
        )
        .then(|| self_play_contact_features(battle, side));
        let geometry = (self.format == "warzone-self-play-value-v7")
            .then(|| self_play_geometry_features(config, battle, side));
        let objective = (self.format == "warzone-self-play-value-v6").then(|| {
            match config.lab_objective.unwrap_or(LabObjective::Elimination) {
                LabObjective::Raid | LabObjective::Pvp => [1., 0.],
                LabObjective::Headquarters => [0., 1.],
                LabObjective::Elimination => [0., 0.],
            }
        });
        let mut logits = self.output_bias;
        for neuron in &self.hidden {
            let activation = neuron
                .weights
                .iter()
                .zip(
                    features
                        .iter()
                        .chain(mobility.iter().flatten())
                        .chain(contact.iter().flatten())
                        .chain(entities.iter().flatten())
                        .chain(objective.iter().flatten())
                        .chain(geometry.iter().flatten())
                        .chain(relations.iter().flatten()),
                )
                .fold(neuron.bias, |sum, (weight, feature)| sum + weight * feature)
                .max(0.);
            for (logit, weight) in logits.iter_mut().zip(neuron.output) {
                *logit += activation * weight;
            }
        }
        let max = logits.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let [loss, draw, win] = logits.map(|logit| (logit - max).exp());
        side.sign() * (win - loss) / (win + draw + loss)
    }
}

fn finish_route_field(
    map: &[CollisionCell],
    hq: &Unit,
    min: i32,
    range: i32,
    excluded: &[bool],
) -> Vec<u16> {
    let mut steps = vec![u16::MAX; map.len()];
    let open =
        |i: usize| map[i] == CollisionCell::Free && !excluded.get(i).copied().unwrap_or(false);
    let mut cells = std::collections::VecDeque::new();
    let [x, y] = hq.cell();
    let [w, h] = hq.size();
    let (left, top) = (x - w / 2, y - h / 2);
    for px in (left - range).max(1)..=(left + w - 1 + range).min(126) {
        for py in (top - range).max(1)..=(top + h - 1 + range).min(126) {
            let i = idx(px, py);
            if open(i) && (min == 0 || hq.distance_from([px, py]) >= min) {
                steps[i] = 0;
                cells.push_back([px, py]);
            }
        }
    }
    while let Some([x, y]) = cells.pop_front() {
        let next = steps[idx(x, y)] + 1;
        for (dx, dy) in WAVE {
            let cell = [x + dx, y + dy];
            if cell.iter().any(|n| !(1..=126).contains(n)) {
                continue;
            }
            let i = idx(cell[0], cell[1]);
            if steps[i] == u16::MAX && open(i) {
                steps[i] = next;
                cells.push_back(cell);
            }
        }
    }
    steps
}

fn self_play_finish_inputs(
    config: &Config,
    battle: &Battle,
    side: SelfPlaySide,
) -> [f32; SELF_PLAY_VALUE_INPUTS + FINISH_ROUTE_INPUTS] {
    let mut out = [0.; SELF_PLAY_VALUE_INPUTS + FINISH_ROUTE_INPUTS];
    out[..SELF_PLAY_VALUE_INPUTS]
        .copy_from_slice(&self_play_value_features(battle, side).map(|x| x as f32));
    let Some(hq) = lab_headquarters(battle) else {
        return out;
    };
    let (raiders, guards) = self_play_sides(battle, SelfPlaySide::Attack);
    let mut map = battle.collisions(config);
    let mut danger = vec![false; map.len()];
    for &i in &guards {
        let gun = &battle.units[i];
        if gun.attack <= 0 {
            continue;
        }
        let [x, y] = gun.cell();
        let range = gun.distance.clamp(0, 64);
        for px in (x - range).max(1)..=(x + range).min(126) {
            for py in (y - range).max(1)..=(y + range).min(126) {
                if !gun.artillery_blind || gun.direct_fire_at(cheb([x, y], [px, py])) {
                    danger[idx(px, py)] = true;
                }
            }
        }
    }
    for &i in &raiders {
        let [x, y] = battle.units[i].cell();
        if inside(x, y) {
            map[idx(x, y)] = CollisionCell::Free;
        }
    }
    let mut fields = BTreeMap::new();
    let mut fastest = [64.; 4];
    let (mut sum_open, mut sum_safe, mut safe_count, mut active, mut threatened) =
        (0., 0., 0., 0., 0.);
    for i in raiders {
        let actor = &battle.units[i];
        let damage = actor.damage_to(hq);
        let [x, y] = actor.cell();
        if damage <= 0 || !inside(x, y) {
            continue;
        }
        let range = actor.distance.clamp(0, 64);
        let (open, safe) = fields
            .entry((actor.min_distance(), range))
            .or_insert_with(|| {
                (
                    finish_route_field(&map, hq, actor.min_distance(), range, &[]),
                    finish_route_field(&map, hq, actor.min_distance(), range, &danger),
                )
            });
        let key = idx(x, y);
        let movement = |steps: u16| {
            if steps == u16::MAX || (steps > 0 && actor.speed <= 0) {
                64.
            } else {
                (f32::from(steps) / actor.speed.max(1) as f32)
                    .ceil()
                    .min(64.)
            }
        };
        let (a, b) = (movement(open[key]), movement(safe[key]));
        let hits = (hq.hp as f32 / damage as f32).ceil();
        let candidates = [a, b, (a + hits).min(64.), (b + hits).min(64.)];
        for (fast, route) in fastest.iter_mut().zip(candidates) {
            *fast = f32::min(*fast, route);
        }
        sum_open += a;
        sum_safe += b;
        safe_count += f32::from(u8::from(b < 64.));
        active += 1.;
        threatened += f32::from(u8::from(danger[key]));
    }
    out[SELF_PLAY_VALUE_INPUTS..].copy_from_slice(&[
        fastest[0] / 64.,
        fastest[1] / 64.,
        fastest[2] / 64.,
        fastest[3] / 64.,
        sum_open / (64. * f32::max(active, 1.)),
        sum_safe / (64. * f32::max(active, 1.)),
        safe_count / 6.,
        threatened / 6.,
        f32::from(u8::from(
            config.lab_objective == Some(LabObjective::Headquarters),
        )),
        f32::from(u8::from(config.lab_objective == Some(LabObjective::Raid))),
    ]);
    out
}

/// Enumerate stops in one and two moves, keeping the other pieces fixed.
fn value_movement_stops(
    map: &[CollisionCell],
    actor: &Unit,
    heavy: bool,
    mut use_stops: impl FnMut(usize, &[[i32; 2]]),
) {
    let speed = actor.speed.clamp(0, 64);
    let [x, y] = actor.cell();
    let left = (x - 2 * speed).clamp(1, 126);
    let top = (y - 2 * speed).clamp(1, 126);
    let right = (x + 2 * speed).clamp(1, 126);
    let bottom = (y + 2 * speed).clamp(1, 126);
    if !(left..=right).contains(&x) || !(top..=bottom).contains(&y) {
        return;
    }
    let height = (bottom - top + 1) as usize;
    let local = |x, y| (x - left) as usize * height + (y - top) as usize;
    let mut visited = vec![0u8; (right - left + 1) as usize * height];
    let mut stops = vec![[x, y]];
    let mut queue = Vec::new();
    for horizon in 0..2 {
        let stamp = (horizon + 1) as u8;
        queue.clear();
        queue.extend_from_slice(&stops);
        for &[px, py] in &stops {
            visited[local(px, py)] = stamp;
        }
        let mut first = 0;
        for _ in 0..speed {
            let end = queue.len();
            if first == end {
                break;
            }
            for k in first..end {
                let [px, py] = queue[k];
                for (dx, dy) in WAVE {
                    let (qx, qy) = (px + dx, py + dy);
                    if qx < left || qx > right || qy < top || qy > bottom {
                        continue;
                    }
                    let i = local(qx, qy);
                    if visited[i] == stamp {
                        continue;
                    }
                    visited[i] = stamp;
                    let tile = map[idx(qx, qy)];
                    if tile.allows_transit(heavy) {
                        queue.push([qx, qy]);
                        if tile == CollisionCell::Free {
                            stops.push([qx, qy]);
                        }
                    }
                }
            }
            first = end;
        }
        use_stops(horizon, &stops);
    }
}

fn self_play_mobility_features(
    c: &Config,
    b: &Battle,
    side: SelfPlaySide,
) -> [f64; MOBILITY_INPUTS] {
    let (mobility, _) = self_play_spatial_features(c, b, side, false);
    mobility
}

fn self_play_geometry_features(
    c: &Config,
    b: &Battle,
    side: SelfPlaySide,
) -> [f64; VALUE_GEOMETRY_INPUTS] {
    let (mobility, routes) = self_play_spatial_features(c, b, side, true);
    let mut geometry = [0.; VALUE_GEOMETRY_INPUTS];
    geometry[..MOBILITY_INPUTS].copy_from_slice(&mobility);
    geometry[MOBILITY_INPUTS..].copy_from_slice(&routes);
    geometry
}

fn self_play_spatial_features(
    c: &Config,
    b: &Battle,
    side: SelfPlaySide,
    routes: bool,
) -> ([f64; MOBILITY_INPUTS], [f64; 4]) {
    let (us, them) = self_play_sides(b, side);
    let map = std::cell::OnceCell::new();
    let mut escape_features = [0.; MOBILITY_INPUTS];
    let mut route_features = [0.; 4];
    for (team_index, (team, other, side)) in [(&us, &them, side), (&them, &us, side.other())]
        .into_iter()
        .enumerate()
    {
        let escape = &mut escape_features[team_index * 4..][..4];
        let route = &mut route_features[team_index * 2..][..2];
        let guns: Vec<_> = other
            .iter()
            .map(|&i| &b.units[i])
            .filter(|u| u.attack > 0 && !u.can_move_and_attack())
            .collect();
        for actor in team.iter().map(|&i| &b.units[i]) {
            if actor.kind != "unit" || actor.speed <= 0 {
                continue;
            }
            let safe = |p| guns.iter().all(|g| !g.direct_fire_at(cheb(g.cell(), p)));
            let threatened = !safe(actor.cell());
            let mut targets = Vec::new();
            if routes && actor.attack > 0 && actor.distance > 0 {
                targets.extend(other.iter().map(|&i| &b.units[i]));
                if side == SelfPlaySide::Attack {
                    targets.extend(lab_headquarters(b));
                }
                let reach = actor.distance + 2 * actor.speed.clamp(0, 64);
                targets.retain(|target| {
                    actor.distance_to(target) <= reach && actor.damage_to(target) > 0
                });
                if !threatened
                    && targets
                        .iter()
                        .any(|t| actor.direct_fire_at(actor.distance_to(t)))
                {
                    targets.clear();
                }
            }
            if !threatened && targets.is_empty() {
                continue;
            }
            let mut fractions = [0.; 2];
            value_movement_stops(
                map.get_or_init(|| b.collisions(c)).as_slice(),
                actor,
                b.movement_heavy(actor),
                |horizon, stops| {
                    if threatened {
                        fractions[horizon] =
                            stops.iter().filter(|&&p| safe(p)).count() as f64 / stops.len() as f64;
                    }
                    if !targets.is_empty()
                        && stops.iter().any(|&p| {
                            safe(p)
                                && targets
                                    .iter()
                                    .any(|t| actor.direct_fire_at(t.distance_from(p)))
                        })
                    {
                        route[horizon] += 1. / 6.;
                    }
                },
            );
            if threatened {
                let [one, two] = fractions;
                escape[0] += one / 6.;
                escape[1] += two / 6.;
                escape[2] += f64::from(u8::from(one == 0.)) / 6.;
                escape[3] += f64::from(u8::from(two == 0.)) / 6.;
            }
        }
    }
    (escape_features, route_features)
}

fn self_play_value_features(b: &Battle, side: SelfPlaySide) -> [f64; SELF_PLAY_VALUE_INPUTS] {
    let (friendly, hostile) = self_play_sides(b, side);
    let mut features = [0.; SELF_PLAY_VALUE_INPUTS];
    let flag = |value| f64::from(u8::from(value));
    features[0] = flag(side == SelfPlaySide::Attack);
    for (out, (team, other)) in features[1..27]
        .chunks_exact_mut(13)
        .zip([(&friendly, &hostile), (&hostile, &friendly)])
    {
        let mut nearest = 24;
        let mut volley = vec![0; other.len()];
        out[0] = team.len() as f64 / 6.;
        for &i in team {
            let actor = &b.units[i];
            let health = f64::from(actor.hp) / f64::from(actor.hp_max.max(1));
            out[1] += f64::from(actor.hp) / 32.;
            out[2] += health / 6.;
            out[3] += lab_value(actor) * (0.25 + 0.75 * health) / 48.;
            out[4] += f64::from(actor.attack) / 25.;
            out[5] += f64::from(actor.range()) / 24.;
            out[6] += f64::from(actor.speed) / 24.;
            out[7] += flag(actor.heavy) / 6.;
            out[8] += flag(actor.can_move_and_attack()) / 6.;
            let (mut can_shoot, mut can_reach) = (false, false);
            for (damage, &t) in volley.iter_mut().zip(other) {
                let target = &b.units[t];
                let distance = actor.distance_to(target);
                nearest = nearest.min(distance);
                if actor.direct_fire_at(distance) {
                    *damage += actor.damage_to(target);
                    can_shoot = true;
                }
                can_reach |= actor.attack_at(distance);
            }
            out[9] += flag(can_shoot) / 6.;
            out[10] += flag(can_reach) / 6.;
        }
        out[11] = volley
            .into_iter()
            .zip(other)
            .filter(|(damage, i)| *damage >= b.units[**i].hp)
            .count() as f64
            / 6.;
        out[12] = f64::from(nearest) / 24.;
    }
    if let Some(hq) = lab_headquarters(b) {
        let attackers = if side == SelfPlaySide::Attack {
            &friendly
        } else {
            &hostile
        };
        let max_hp = f64::from(hq.hp_max.max(1));
        let mut gap = 24;
        let mut volley = 0;
        for &i in attackers {
            let unit = &b.units[i];
            let distance = unit.distance_to(hq);
            gap = gap.min(distance);
            if unit.direct_fire_at(distance) {
                volley += unit.damage_to(hq);
            }
        }
        features[27..].copy_from_slice(&[
            1.,
            f64::from(hq.hp) / max_hp,
            f64::from(gap) / 24.,
            (f64::from(volley) / max_hp).min(1.),
        ]);
    }
    features
}

const VALUE_CONTACT_INPUTS: usize = 24;

fn self_play_contact_features(battle: &Battle, side: SelfPlaySide) -> [f64; VALUE_CONTACT_INPUTS] {
    let (friends, enemies) = self_play_sides(battle, side);
    let mut inputs = [0f64; VALUE_CONTACT_INPUTS];
    let units = &battle.units;
    let contact = |actor: &Unit, distance| {
        let gap = actor.attack_gap(distance);
        if gap == 0 {
            0
        } else if actor.speed <= 0 {
            8
        } else {
            ((gap + actor.speed - 1) / actor.speed).min(8)
        }
    };
    let unexposed = |actor: &Unit, guards: &[usize]| {
        guards
            .iter()
            .all(|&i| !units[i].attack_at(units[i].distance_to(actor)))
    };
    for (out, (team, other)) in inputs[..20]
        .chunks_exact_mut(10)
        .zip([(&friends, &enemies), (&enemies, &friends)])
    {
        let safe: Vec<_> = team.iter().map(|&i| unexposed(&units[i], other)).collect();
        let mut closest = 8;
        for &j in other {
            let victim = &units[j];
            let bounds = victim.distance_bounds();
            let mut direct = 0;
            let mut extra = 0;
            let mut protected_fire = 0;
            let mut max_solo = 0;
            let mut shooters = 0;
            let mut stay_at_range = false;
            for (&i, &safe) in team.iter().zip(&safe) {
                let actor = &units[i];
                let gap = bounds.distance_from(actor.cell());
                let damage = actor.damage_to(victim);
                if damage == 0 {
                    continue;
                }
                closest = closest.min(contact(actor, gap));
                if actor.direct_fire_at(gap) {
                    direct += damage;
                    max_solo = max_solo.max(damage);
                    shooters += 1;
                    if safe {
                        protected_fire += damage;
                    }
                    stay_at_range |=
                        !victim.attack_at(victim.distance_to(actor)) && actor.speed >= victim.speed;
                } else if actor.can_move_and_attack() && gap <= actor.range() {
                    extra = extra.max(damage);
                }
            }
            let hp = f64::from(victim.hp.max(1));
            out[0] = out[0].max((f64::from(direct) / hp).min(2.));
            out[1] = out[1].max((f64::from(direct + extra) / hp).min(2.));
            out[2] += f64::from(u8::from(direct < victim.hp && direct + extra >= victim.hp)) / 6.;
            out[3] += f64::from(u8::from(shooters >= 2 && direct >= victim.hp)) / 6.;
            out[4] = out[4].max((f64::from(protected_fire) / hp).min(2.));
            out[5] += f64::from(u8::from(protected_fire > 0)) / 6.;
            out[6] += f64::from(u8::from(shooters >= 2)) / 6.;
            out[8] = out[8].max(f64::from((direct - max_solo).min(victim.hp)) / 16.);
            out[9] += f64::from(u8::from(stay_at_range)) / 6.;
        }
        out[7] = f64::from(closest) / 8.;
    }
    if let Some(hq) = lab_headquarters(battle) {
        let (attackers, guards) = if side == SelfPlaySide::Attack {
            (&friends, &enemies)
        } else {
            (&enemies, &friends)
        };
        let mut closest = 8;
        let max_hp = f64::from(hq.hp_max.max(1));
        for &i in attackers {
            let u = &units[i];
            if u.attack == 0 {
                continue;
            }
            let gap = u.distance_to(hq);
            let damage = f64::from(u.damage_to(hq));
            if u.direct_fire_at(gap) && unexposed(u, guards) {
                inputs[20] += damage / max_hp;
            }
            if u.attack_at(gap) {
                inputs[21] += damage / max_hp;
            }
            let steps = contact(u, gap);
            closest = closest.min(steps);
            if steps <= 1 {
                inputs[23] += 1. / 6.;
            }
        }
        inputs[22] = f64::from(closest) / 8.;
    }
    inputs
}

const VALUE_UNIT_FIELDS: usize = 16;
const VALUE_EMBEDDING_WIDTH: usize = 16;
const VALUE_POOL_FIELDS: usize = VALUE_EMBEDDING_WIDTH * 4;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ValueUnitNeuron {
    weights: [f64; VALUE_UNIT_FIELDS],
    bias: f64,
}

fn self_play_value_unit_features(
    battle: &Battle,
    actor: usize,
    allies: &[usize],
    foes: &[usize],
    headquarters: Option<&Unit>,
) -> [f64; VALUE_UNIT_FIELDS] {
    let unit = &battle.units[actor];
    let fraction = |v: bool| f64::from(u8::from(v));
    let bounds = unit.distance_bounds();
    let mut near_enemy = 24;
    let mut incoming = 0;
    let mut charge = 0;
    let mut targets = 0;
    let mut reached = 0;
    for &i in foes {
        let foe = &battle.units[i];
        let outward = unit.distance_to(foe);
        let inbound = bounds.distance_from(foe.cell());
        near_enemy = near_enemy.min(outward);
        let damage = foe.damage_to(unit);
        if foe.direct_fire_at(inbound) {
            incoming += damage;
        } else if foe.can_move_and_attack() && inbound <= foe.range() {
            charge = charge.max(damage);
        }
        targets += i32::from(unit.direct_fire_at(outward));
        reached += i32::from(unit.attack_at(outward));
    }
    let near_ally = allies
        .iter()
        .copied()
        .filter(|&i| i != actor)
        .map(|i| unit.distance_to(&battle.units[i]))
        .min()
        .unwrap_or(24)
        .min(24);
    let hp = f64::from(unit.hp.max(1));
    [
        hp / 16.,
        hp / f64::from(unit.hp_max.max(1)),
        f64::from(unit.attack) / 8.,
        f64::from(unit.distance) / 8.,
        f64::from(unit.speed) / 8.,
        fraction(unit.can_move_and_attack()),
        fraction(unit.has_infantry_damage_bonus()),
        fraction(unit.resists_infantry()),
        fraction(unit.heavy),
        f64::from(near_enemy) / 24.,
        f64::from(near_ally) / 24.,
        (f64::from(incoming) / hp).min(2.),
        (f64::from(charge) / hp).min(2.),
        f64::from(targets) / 6.,
        f64::from(reached) / 6.,
        headquarters.map_or(0., |hq| f64::from(unit.distance_to(hq).min(24)) / 24.),
    ]
}

fn self_play_value_unit_rows(battle: &Battle, side: SelfPlaySide) -> Vec<Vec<f64>> {
    let (friends, enemies) = self_play_sides(battle, side);
    let hq = lab_headquarters(battle);
    [(&friends, &enemies, 1.), (&enemies, &friends, -1.)]
        .into_iter()
        .flat_map(|(allies, foes, sign)| {
            allies.iter().map(move |&i| {
                std::iter::once(sign)
                    .chain(self_play_value_unit_features(battle, i, allies, foes, hq))
                    .collect()
            })
        })
        .collect()
}

fn self_play_value_pool(
    battle: &Battle,
    side: SelfPlaySide,
    encoder: &[ValueUnitNeuron],
) -> [f64; VALUE_POOL_FIELDS] {
    let (friendly, enemy) = self_play_sides(battle, side);
    let headquarters = lab_headquarters(battle);
    let mut pool = [0f64; VALUE_POOL_FIELDS];
    for (chunk, (allies, foes)) in pool
        .chunks_exact_mut(2 * VALUE_EMBEDDING_WIDTH)
        .zip([(&friendly, &enemy), (&enemy, &friendly)])
    {
        let (mean, max) = chunk.split_at_mut(VALUE_EMBEDDING_WIDTH);
        for &i in allies {
            let inputs = self_play_value_unit_features(battle, i, allies, foes, headquarters);
            for ((mean, max), n) in mean.iter_mut().zip(max.iter_mut()).zip(encoder) {
                let output = n
                    .weights
                    .into_iter()
                    .zip(inputs)
                    .fold(n.bias, |sum, (w, x)| sum + w * x)
                    .max(0.);
                *mean += output;
                *max = max.max(output);
            }
        }
        let count = allies.len().max(1) as f64;
        for x in mean {
            *x /= count;
        }
    }
    pool
}

fn self_play_value_relation_rows(
    battle: &Battle,
    side: SelfPlaySide,
) -> [Vec<[f64; VALUE_RELATION_INPUTS]>; 2] {
    let (mut friends, mut foes) = self_play_sides(battle, side);
    let headquarters = lab_headquarters(battle);
    if let Some(index) = headquarters.and_then(|hq| battle.index(&hq.uid)) {
        let defenders = if side == SelfPlaySide::Defence {
            &mut friends
        } else {
            &mut foes
        };
        if !defenders.contains(&index) {
            defenders.push(index);
        }
    }
    let groups = [&friends, &foes];
    let units = &battle.units;
    let volleys: [Vec<i32>; 2] = std::array::from_fn(|i| {
        groups[1 - i]
            .iter()
            .map(|&target| {
                groups[i]
                    .iter()
                    .map(|&actor| &units[actor])
                    .filter(|actor| actor.direct_fire_at(actor.distance_to(&units[target])))
                    .map(|actor| actor.damage_to(&units[target]))
                    .sum()
            })
            .collect()
    });
    std::array::from_fn(|i| {
        let mut edges = Vec::new();
        for (a, &actor) in groups[i].iter().enumerate() {
            let shooter = &units[actor];
            if shooter.attack <= 0 {
                continue;
            }
            for (t, &target) in groups[1 - i].iter().enumerate() {
                let victim = &units[target];
                let gap = shooter.distance_to(victim);
                let back = victim.distance_to(shooter);
                let [ax, ay] = shooter.cell();
                let [tx, ty] = victim.cell();
                let damage = shooter.damage_to(victim);
                let reply = victim.damage_to(shooter);
                let direct = shooter.direct_fire_at(gap);
                let charge = !direct && shooter.can_move_and_attack() && gap <= shooter.range();
                let counter = reply > 0 && victim.direct_fire_at(back);
                let support = volleys[i][t] - if direct { damage } else { 0 };
                let rear_cover = volleys[1 - i][a] - if counter { reply } else { 0 };
                let scaled = |v: i32, max: i32| f64::from(v.min(max)) / f64::from(max);
                let ratio =
                    |power: i32, hp: i32| (f64::from(power) / f64::from(hp.max(1))).min(2.) / 2.;
                let flag = |v| f64::from(u8::from(v));
                edges.push([
                    scaled(gap, 24),
                    scaled((tx - ax).abs(), 24),
                    scaled((ty - ay).abs(), 24),
                    scaled(shooter.hp, 24),
                    scaled(victim.hp, 40),
                    scaled(damage, 16),
                    scaled(reply, 16),
                    scaled(shooter.distance, 8),
                    scaled(victim.range(), 12),
                    f64::from((gap - shooter.distance).clamp(-8, 8)) / 8.,
                    flag(direct),
                    flag(charge),
                    flag(counter),
                    ratio(volleys[i][t], victim.hp),
                    scaled(support, 16),
                    flag((direct || charge) && damage + support >= victim.hp),
                    ratio(volleys[1 - i][a], shooter.hp),
                    scaled(rear_cover, 16),
                    flag(headquarters.is_some_and(|hq| hq.uid == victim.uid)),
                    headquarters.map_or(0., |hq| scaled(shooter.distance_to(hq), 24)),
                ]);
            }
        }
        edges
    })
}

fn self_play_relation_pool(
    battle: &Battle,
    side: SelfPlaySide,
    encoder: &[ValueRelationNeuron],
) -> [f64; VALUE_RELATION_FIELDS] {
    let mut pool = [0f64; VALUE_RELATION_FIELDS];
    let rows = self_play_value_relation_rows(battle, side);
    for (features, edges) in pool.chunks_exact_mut(2 * VALUE_RELATION_WIDTH).zip(rows) {
        let (mean, max) = features.split_at_mut(VALUE_RELATION_WIDTH);
        for inputs in &edges {
            for ((mean, max), neuron) in mean.iter_mut().zip(max.iter_mut()).zip(encoder) {
                let output = neuron
                    .weights
                    .iter()
                    .zip(inputs)
                    .fold(neuron.bias, |sum, (w, x)| sum + w * x)
                    .max(0.);
                *mean += output;
                *max = max.max(output);
            }
        }
        for value in mean {
            *value /= edges.len().max(1) as f64;
        }
    }
    pool
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SelfPlayPlanner {
    known: Vec<String>,
    incoming_hits: Vec<(usize, usize)>,
    rejected_actions: usize,
}

impl SelfPlayPlanner {
    fn observe(&mut self, battle: &Battle) {
        self.incoming_hits = battle
            .visuals
            .iter()
            .filter_map(|event| {
                let VisualEvent::Attack {
                    uid,
                    target,
                    damage,
                    ..
                } = event
                else {
                    return None;
                };
                let attacker = battle.index(uid)?;
                let victim = battle.index(target)?;
                let a = &battle.units[attacker];
                let t = &battle.units[victim];
                // Live PvP reacts to every raider in the queued volley,
                // even if an earlier shot has already destroyed the target.
                let threat = if battle.mission == crate::online::RAID && a.own && !t.own {
                    a.damage_to(t)
                } else {
                    *damage
                };
                (threat > 0).then_some((attacker, victim))
            })
            .collect();
    }

    fn play(
        &mut self,
        c: &Config,
        battle: &mut Battle,
        side: SelfPlaySide,
        checkpoint: Option<&Checkpoint>,
    ) -> Result<SelfPlayAction, String> {
        let objective = c.lab_objective.unwrap_or(LabObjective::Elimination);
        if side == SelfPlaySide::Attack && objective != LabObjective::Elimination {
            // A raid has an attacking goal. The game's garrison planner would
            // defend its own static structures even after swapping troop flags.
            if !LabAttacker::Analyst.act(c, battle, battle.energy.max(0) as usize, objective)? {
                self_play_apply(c, battle, side, SelfPlayAction::Hold)?;
                return Ok(SelfPlayAction::Hold);
            }
            // Read the paid command before a free maneuver replaces its visuals.
            let movement = battle.visuals.iter().find_map(|event| match event {
                VisualEvent::Move { uid, route } => Some((battle.index(uid)?, *route.last()?)),
                _ => None,
            });
            let shot = battle.visuals.iter().find_map(|event| match event {
                VisualEvent::Attack { uid, target, .. } => {
                    Some((battle.index(uid)?, battle.index(target)?))
                }
                _ => None,
            });
            let action = match (movement, shot) {
                (Some((actor, cell)), Some((_, target))) => SelfPlayAction::Charge {
                    actor,
                    target,
                    cell,
                },
                (Some((actor, cell)), None) => SelfPlayAction::Move { actor, cell },
                (None, Some((actor, target))) => SelfPlayAction::Shot {
                    actor: battle
                        .maneuvering()
                        .and_then(|uid| battle.index(uid))
                        .unwrap_or(actor),
                    target,
                },
                (None, None) => SelfPlayAction::Hold,
            };
            self_play_finish_maneuvers(c, battle)?;
            objective.finish(battle)?;
            return Ok(action);
        }
        let mut view = battle.clone();
        if side == SelfPlaySide::Attack {
            for unit in view.units.iter_mut().filter(|u| u.kind == "unit") {
                std::mem::swap(&mut unit.own, &mut unit.enemy);
            }
        }
        if let Some(pvp) = &mut view.pvp {
            pvp.attackers.clone_from(&self.known);
        }
        let map = view.collisions(c);
        let mut planner = Planner::new(&view, &map, view.own());
        planner.player_hits.clone_from(&self.incoming_hits);
        let baseline = planner.choose();
        let decision = if let Some(checkpoint) = checkpoint {
            let mut planning = c.clone();
            // The checkpoint's own forecasts use the normal PvP response.
            // Only the match itself alternates two external controllers.
            planning.lab_split_turns = false;
            planner.choose_checkpoint(&planning, baseline, checkpoint)
        } else {
            baseline
        };
        for &t in &planner.threats {
            if !self.known.contains(&view.units[t].uid) {
                self.known.push(view.units[t].uid.clone());
            }
        }
        let action = match decision.as_ref().map(|d| &d.plan) {
            Some(Plan::Move(actor, route)) => SelfPlayAction::Move {
                actor: *actor,
                cell: *route.last().unwrap(),
            },
            Some(Plan::Attack(actor, target, Some(route))) => SelfPlayAction::Charge {
                actor: *actor,
                target: *target,
                cell: *route.last().unwrap(),
            },
            Some(Plan::Attack(actor, target, None)) => SelfPlayAction::Shot {
                actor: *actor,
                target: *target,
            },
            None => SelfPlayAction::Hold,
        };
        if side == SelfPlaySide::Attack {
            if self_play_apply_attacker(c, battle, action)? {
                objective.finish(battle)?;
                return Ok(action);
            }
            self.rejected_actions += 1;
            self_play_apply(c, battle, side, SelfPlayAction::Hold)?;
            return Ok(SelfPlayAction::Hold);
        }
        let support = match decision.as_ref().map(|d| &d.plan) {
            Some(Plan::Attack(actor, target, _)) => planner.shooters(*actor, *target),
            _ => Vec::new(),
        };
        if let Some(pvp) = &mut battle.pvp {
            pvp.attackers.clone_from(&self.known);
        }
        battle.queue_garrison_action(decision, support);
        battle.execute(c)?;
        objective.finish(battle)?;
        Ok(action)
    }
}
