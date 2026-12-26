include!("search_board.rs");

const SELF_PLAY_DEPTH: usize = 12;
const SELF_PLAY_PLY_LIMIT: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SelfPlaySide {
    Attack,
    Defence,
}

impl SelfPlaySide {
    fn other(self) -> Self {
        match self {
            Self::Attack => Self::Defence,
            Self::Defence => Self::Attack,
        }
    }

    fn sign(self) -> f64 {
        if self == Self::Attack { 1. } else { -1. }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SelfPlayAction {
    Move {
        actor: usize,
        cell: [i32; 2],
    },
    Shot {
        actor: usize,
        target: usize,
    },
    Charge {
        actor: usize,
        target: usize,
        cell: [i32; 2],
    },
    Hold,
    Finish,
}

fn self_play_sides(battle: &Battle, side: SelfPlaySide) -> (Vec<usize>, Vec<usize>) {
    let attackers = battle.own();
    let (mut defenders, guns) = battle.attackers();
    defenders.extend(guns);
    if side == SelfPlaySide::Attack {
        (attackers, defenders)
    } else {
        (defenders, attackers)
    }
}

// Use the battle engine's ray even for a supporting tank. All shots are
// simultaneous, so combine converging rays before checking casualties.
fn raid_piercing_losses(board: &Battle, friends: &[usize], target: usize) -> Vec<(usize, i32)> {
    let mut hits = Vec::<(usize, i32)>::new();
    if board.vehicle_skills {
        for &i in friends {
            let gun = &board.units[i];
            if gun.id != TANK || !gun.direct_fire_at(gun.distance_to(&board.units[target])) {
                continue;
            }
            if let Some((victim, damage)) = board.penetration(i, target) {
                let hp = board.units[victim].hp;
                if let Some((_, total)) = hits.iter_mut().find(|(t, _)| *t == victim) {
                    *total = total.saturating_add(damage).min(hp);
                } else {
                    hits.push((victim, damage.min(hp)));
                }
            }
        }
    }
    hits
}

fn self_play_under_pressure(battle: &Battle, side: SelfPlaySide) -> bool {
    let (friends, enemies) = self_play_sides(battle, side);
    let volley = |target: &Unit, shooters: &[usize]| {
        shooters
            .iter()
            .map(|&i| &battle.units[i])
            .filter(|unit| unit.direct_fire_at(unit.distance_to(target)))
            .map(|unit| unit.damage_to(target))
            .sum::<i32>()
    };
    let raiders = if side == SelfPlaySide::Attack {
        &friends
    } else {
        &enemies
    };
    if let Some(hq) = lab_headquarters(battle)
        && hq.hp <= 4 * volley(hq, raiders)
    {
        return true;
    }
    friends.iter().any(|&i| {
        let unit = &battle.units[i];
        unit.kind == "unit"
            && (unit.heavy || ranged_unit(unit))
            && volley(unit, &enemies) >= unit.hp
    })
}

fn self_play_candidates(c: &Config, battle: &Battle, side: SelfPlaySide) -> Vec<SelfPlayEdge> {
    self_play_action_candidates(c, battle, side, true)
}

type TransitRows = [u16; 15];

// Adjacent search nodes usually move just one unit. For an interior square
// the sweep depends only on its size and transit bits. The fringe is written
// but never swept, and destination occupancy is checked separately.
fn self_play_reachable_mask(
    map: &[CollisionCell],
    origin: [i32; 2],
    speed: i32,
    heavy: bool,
) -> TransitRows {
    thread_local! {
        static WINDOWS: [std::cell::Cell<(TransitRows, TransitRows)>; 512] =
            const { [const { std::cell::Cell::new(([0; 15], [0; 15])) }; 512] };
    }
    let span = 2 * speed + 1;
    let [left, top] = origin.map(|v| v - speed);
    // The leading one distinguishes different spans and the empty cache.
    // The slot is only a hint. Every bit of every row must match.
    let mut key = [0; 15];
    let mut index = 0_u32;
    for (x, row) in key.iter_mut().take(span as usize).enumerate() {
        let start = idx(left + x as i32, top);
        *row = 1;
        for cell in &map[start..start + span as usize] {
            *row = (*row << 1) | u16::from(cell.allows_transit(heavy));
        }
        index = (index ^ u32::from(*row)).wrapping_mul(0x9e37_79b9);
    }
    WINDOWS.with(|windows| {
        let slot = (index >> 23) as usize;
        let (previous, mask) = windows[slot].get();
        if key == previous {
            return mask;
        }
        let width = span + 2;
        let offset = |x, y| ((x - left + 1) * width + y - top + 1) as usize;
        let field = distance_sweeps(map, origin, speed, heavy, (width * width) as usize, offset);
        let mut reached = [0; 15];
        for x in 0..span {
            for y in 0..span {
                if (2..=speed + 1).contains(&field[offset(left + x, top + y)]) {
                    reached[x as usize] |= 1 << y;
                }
            }
        }
        windows[slot].set((key, reached));
        reached
    })
}

fn self_play_distances(
    map: &[CollisionCell],
    origin: [i32; 2],
    speed: i32,
    heavy: bool,
) -> Option<impl Fn([i32; 2]) -> bool + use<>> {
    if map.len() != 16384 || !inside(origin[0], origin[1]) || !(0..=64).contains(&speed) {
        return None;
    }
    let span = 2 * speed + 3;
    let [left, top] = origin.map(|v| v - speed - 1);
    let offset = move |x, y| ((x - left) * span + y - top) as usize;
    enum Field {
        Mask(TransitRows),
        Sweep(Vec<i32>),
    }
    let compact = speed <= 7 && origin.iter().all(|&v| v > speed && v + speed < GRID - 1);
    let field = if compact {
        Field::Mask(self_play_reachable_mask(map, origin, speed, heavy))
    } else {
        Field::Sweep(distance_sweeps(
            map,
            origin,
            speed,
            heavy,
            (span * span) as usize,
            offset,
        ))
    };
    Some(move |p: [i32; 2]| {
        if cheb(p, origin) > speed {
            return false;
        }
        match &field {
            Field::Mask(rows) => rows[(p[0] - left - 1) as usize] & (1 << (p[1] - top - 1)) != 0,
            Field::Sweep(full) => (2..=speed + 1).contains(&full[offset(p[0], p[1])]),
        }
    })
}

// Defence only needs membership in the charge field. For speeds up to five
// the whole square fits in 121 bits. Before the last step no occupied bit
// touches the square's outer ring, so the shifts cannot wrap between rows.
fn self_play_charge_field(map: &[CollisionCell], unit: &Unit) -> impl Fn([i32; 2]) -> bool + use<> {
    let origin = unit.cell();
    let speed = unit.speed.clamp(0, 64);
    let span = 2 * speed + 1;
    let [left, top] = origin.map(|v| v - speed);
    let bit = move |[x, y]: [i32; 2]| 1_u128 << ((x - left) * span + y - top);
    let mut reached = 0;
    let full = if speed <= 5 {
        let mut passable = 0;
        for x in left.max(1)..=(origin[0] + speed).min(126) {
            for y in top.max(1)..=(origin[1] + speed).min(126) {
                if map[idx(x, y)].allows_transit(unit.heavy) {
                    passable |= bit([x, y]);
                }
            }
        }
        reached = bit(origin);
        for _ in 0..speed {
            let rows = reached | (reached << span) | (reached >> span);
            reached |= (rows | (rows << 1) | (rows >> 1)) & passable;
        }
        None
    } else {
        Some(charge_field(map, unit))
    };
    move |p: [i32; 2]| match &full {
        Some(field) => field[idx(p[0], p[1])] != u8::MAX,
        None => cheb(origin, p) <= speed && reached & bit(p) != 0,
    }
}

#[derive(Default)]
struct SelfPlayThreats {
    incoming: Vec<([i32; 2], i32, i32, i32)>,
    min_range: i32,
    outgoing: Vec<(CellBounds, f64)>,
    range: i32,
}

impl SelfPlayThreats {
    fn contact(damage: f64, gap: i32) -> f64 {
        damage / (1. + f64::from(gap.max(0)) * 0.7)
    }

    fn prepare<'a>(&mut self, actor: &Unit, enemies: impl Iterator<Item = &'a Unit>) {
        self.incoming.clear();
        self.outgoing.clear();
        let origin = actor.cell();
        let speed = actor.speed.clamp(0, 64);
        self.range = actor.range();
        self.min_range = actor.min_distance();
        let mut floor = 0_f64;
        for enemy in enemies {
            let centre = enemy.cell();
            if cheb(centre, origin) - speed <= enemy.distance {
                self.incoming.push((
                    centre,
                    enemy.min_distance(),
                    enemy.distance,
                    enemy.damage_to(actor),
                ));
            }
            let damage = f64::from(actor.damage_to(enemy).min(enemy.hp));
            let bounds = enemy.distance_bounds();
            let gap = actor.attack_gap(bounds.distance_from(origin));
            floor = floor.max(Self::contact(damage, gap + speed));
            self.outgoing.push((bounds, damage));
        }
        // Distance to a footprint changes by at most one per step. Even at
        // the worst destination one target guarantees at least "floor".
        self.outgoing.retain(|&(bounds, damage)| {
            Self::contact(damage, bounds.distance_from(origin) - self.range - speed) >= floor
        });
    }

    fn evaluate(&self, p: [i32; 2]) -> (i32, f64) {
        let mut risk = 0;
        for &(centre, min, reach, incoming) in &self.incoming {
            if (min..=reach).contains(&cheb(centre, p)) {
                risk += incoming;
            }
        }
        let mut contact = 0_f64;
        for &(bounds, damage) in &self.outgoing {
            let d = bounds.distance_from(p);
            contact = contact.max(Self::contact(
                damage,
                (d - self.range).max(self.min_range - d),
            ));
        }
        (risk, contact)
    }
}

// Across all destinations the nearest building can get at most speed
// farther away. A building more than two speeds behind can never catch up.
fn nearby_objectives(
    buildings: &[CellBounds],
    origin: [i32; 2],
    speed: i32,
    range: i32,
    nearby: &mut Vec<CellBounds>,
) -> i32 {
    nearby.clear();
    let Some(nearest) = buildings.iter().map(|b| b.distance_from(origin)).min() else {
        return 0;
    };
    if nearest + speed > range {
        nearby.extend(
            buildings
                .iter()
                .copied()
                .filter(|b| b.distance_from(origin) <= nearest + 2 * speed),
        );
    }
    (nearest - range).max(0)
}

fn self_play_action_candidates(
    c: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    include_movement: bool,
) -> Vec<SelfPlayEdge> {
    let maneuver = battle.maneuvering();
    if maneuver.is_some() && (side != SelfPlaySide::Attack || !include_movement) {
        return Vec::new();
    }
    let (friends, enemies) = self_play_sides(battle, side);
    let map = std::cell::OnceCell::new();
    let headquarters = lab_headquarters(battle);
    // The full native defender clears lab_objective. Keep its free move
    // identical to the split search even after the headquarters is lost.
    let pvp =
        c.lab_objective == Some(LabObjective::Pvp) || (maneuver.is_some() && battle.pvp.is_some());
    let mut targets = enemies.clone();
    if side == SelfPlaySide::Attack
        && (pvp || headquarters.is_some() || c.lab_objective == Some(LabObjective::Raid))
    {
        targets.extend(battle.units.iter().enumerate().filter_map(|(i, u)| {
            (u.hp > 0 && !u.damaged && u.player_target() && !enemies.contains(&i)).then_some(i)
        }));
    }
    let mut edges = Vec::new();
    if maneuver.is_some() {
        // Declining the free step does not waste a paid turn.
        edges.push(SelfPlayEdge::new(SelfPlayAction::Hold, 0.));
    } else if include_movement {
        edges.push(SelfPlayEdge::new(SelfPlayAction::Hold, -1.25));
    }
    if maneuver.is_none() && pvp && side == SelfPlaySide::Attack && battle.pvp_can_finish() {
        edges.push(SelfPlayEdge::new(SelfPlayAction::Finish, 1.));
    }
    let buildings: Vec<_> = if let Some(hq) = headquarters {
        vec![hq.distance_bounds()]
    } else if pvp && side == SelfPlaySide::Attack {
        targets
            .iter()
            .map(|&i| &battle.units[i])
            .filter(|u| crate::pvp::eligible(u))
            .map(Unit::distance_bounds)
            .collect()
    } else {
        Vec::new()
    };
    let mut threats = SelfPlayThreats::default();
    let mut nearby = Vec::new();
    let bounds: Vec<_> = targets
        .iter()
        .map(|&j| {
            (
                battle.units[j].distance_bounds(),
                std::cell::OnceCell::new(),
            )
        })
        .collect();
    for &i in &friends {
        let actor = &battle.units[i];
        if maneuver.is_some_and(|uid| actor.uid != uid) {
            continue;
        }
        let origin = actor.cell();
        let speed = battle.travel_limit(actor).clamp(0, 64);
        let heavy = battle.movement_heavy(actor);
        let routes = (include_movement
            || actor.can_move_and_attack()
                && actor.attack > 0
                && bounds
                    .iter()
                    .any(|(b, _)| b.distance_from(origin) <= actor.range()))
        .then(|| &map.get_or_init(|| battle.movement_map(c))[..]);
        let attack_field = routes
            .filter(|_| side == SelfPlaySide::Attack)
            .and_then(|map| self_play_distances(map, origin, speed, heavy));
        let defence_field = routes
            .filter(|_| side == SelfPlaySide::Defence)
            .map(|map| self_play_charge_field(map, actor));
        let reachable = |p: [i32; 2]| {
            p == origin
                || (p.iter().all(|n| (1..=126).contains(n))
                    && routes.is_some_and(|map| Battle::free(map, p))
                    && (attack_field.as_ref().is_some_and(|f| f(p))
                        || defence_field.as_ref().is_some_and(|f| f(p))))
        };
        if include_movement && speed > 0 {
            // Only the destination changes between quiet moves. Incoming fire
            // uses the centre cell, outgoing shots use the entire footprint.
            threats.prepare(actor, enemies.iter().map(|&t| &battle.units[t]));
            let range = actor.range();
            // Inside the blind zone the nearest objective need not be the best.
            let start_gap = if actor.artillery_blind {
                nearby.clone_from(&buildings);
                nearby
                    .iter()
                    .map(|b| actor.attack_gap(b.distance_from(origin)))
                    .min()
                    .unwrap_or(0)
            } else {
                nearby_objectives(&buildings, origin, speed, range, &mut nearby)
            };
            let objective_gap = |p| {
                nearby
                    .iter()
                    .map(|building| actor.attack_gap(building.distance_from(p)))
                    .min()
                    .unwrap_or(0)
            };
            let (old_risk, old_contact) = threats.evaluate(origin);
            let old_risk = old_risk.min(actor.hp);
            for x in (origin[0] - speed).max(1)..=(origin[0] + speed).min(126) {
                for y in (origin[1] - speed).max(1)..=(origin[1] + speed).min(126) {
                    let cell = [x, y];
                    if cell == origin || !reachable(cell) {
                        continue;
                    }
                    let (risk, contact) = threats.evaluate(cell);
                    let objective = if side == SelfPlaySide::Attack {
                        0.22 * f64::from(start_gap - objective_gap(cell))
                    } else {
                        0.
                    };
                    let score = objective
                        + 0.7 * (contact - old_contact)
                        + 1.15 * f64::from(old_risk - risk.min(actor.hp)) / f64::from(actor.hp)
                        - if risk >= actor.hp && old_risk < actor.hp {
                            0.85
                        } else {
                            0.
                        };
                    edges.push(SelfPlayEdge::new(
                        SelfPlayAction::Move { actor: i, cell },
                        score,
                    ));
                }
            }
        }
        if maneuver.is_some() {
            continue;
        }
        for (&t, (footprint, volley)) in targets.iter().zip(&bounds) {
            let target = &battle.units[t];
            let gap = footprint.distance_from(origin);
            if actor.attack <= 0 || !actor.attack_at(gap) {
                continue;
            }
            // Only the selected unit may charge. All direct fire and the
            // supporting tanks' rays are common to every shot at this target.
            let (direct, secondary) = volley.get_or_init(|| {
                let damage = friends
                    .iter()
                    .map(|&j| &battle.units[j])
                    .filter(|gun| gun.direct_fire_at(footprint.distance_from(gun.cell())))
                    .map(|gun| gun.damage_to(target))
                    .sum::<i32>();
                (damage, raid_piercing_losses(battle, &friends, t))
            });
            let damage = if actor.direct_fire_at(gap) {
                *direct
            } else {
                *direct + actor.damage_to(target)
            };
            let killed = damage >= target.hp;
            let mut score =
                0.6 * f64::from(damage.min(target.hp)).sqrt() + if killed { 1.3 } else { 0. };
            if target.id == 1000 {
                score += 0.8;
            } else if !enemies.contains(&t) {
                // Utility buildings and obstructions remain legal targets.
                score -= 1.;
            }
            for &(j, loss) in secondary {
                score += 0.6 * f64::from(loss).sqrt();
                if loss == battle.units[j].hp {
                    score += 1.3;
                }
                if battle.units[j].id == 1000 {
                    score += 0.8;
                }
            }
            if actor.can_move_and_attack() {
                let [x, y] = target.cell();
                let [w, h] = target.size();
                let cells = if [w, h] == [1, 1] {
                    WAVE.map(|(dx, dy)| [x + dx, y + dy]).to_vec()
                } else {
                    let (left, top) = (x - w / 2 - 1, y - h / 2 - 1);
                    (left..=left + w + 1)
                        .flat_map(|x| (top..=top + h + 1).map(move |y| [x, y]))
                        .filter(|&[x, y]| {
                            x == left || x == left + w + 1 || y == top || y == top + h + 1
                        })
                        .collect()
                };
                for cell in cells {
                    if reachable(cell) {
                        let risk = enemies
                            .iter()
                            .filter(|&&j| !killed || j != t)
                            .filter(|&&j| {
                                !secondary
                                    .iter()
                                    .any(|&(v, d)| j == v && d == battle.units[j].hp)
                            })
                            .map(|&j| &battle.units[j])
                            .filter(|enemy| enemy.direct_fire_at(cheb(enemy.cell(), cell)))
                            .map(|enemy| enemy.damage_to(actor))
                            .sum::<i32>();
                        let score =
                            score - 1.3 * f64::from(risk.min(actor.hp)) / f64::from(actor.hp);
                        edges.push(SelfPlayEdge::new(
                            SelfPlayAction::Charge {
                                actor: i,
                                target: t,
                                cell,
                            },
                            score,
                        ));
                    }
                }
            } else {
                edges.push(SelfPlayEdge::new(
                    SelfPlayAction::Shot {
                        actor: i,
                        target: t,
                    },
                    score,
                ));
            }
        }
    }
    edges
}

fn self_play_attacker_command(
    c: &Config,
    battle: &mut Battle,
    action: SelfPlayAction,
) -> Result<bool, String> {
    match action {
        SelfPlayAction::Move { actor, cell } => {
            battle.player_move(c, actor, cell.map(|n| n - OFFSET))
        }
        SelfPlayAction::Shot { actor, target } => battle.player_attack(c, actor, target),
        SelfPlayAction::Charge {
            actor,
            target,
            cell,
        } => battle.player_attack_at(c, actor, target, cell.map(|n| n - OFFSET)),
        SelfPlayAction::Hold => battle.skip(c),
        SelfPlayAction::Finish => battle.finish_pvp(),
    }
}

fn self_play_maneuver_action(c: &Config, battle: &Battle) -> Result<SelfPlayAction, String> {
    self_play_choose_maneuver(c, battle, None)
}

fn self_play_choose_maneuver(
    c: &Config,
    battle: &Battle,
    actual_target: Option<usize>,
) -> Result<SelfPlayAction, String> {
    let uid = battle.maneuvering().ok_or("No pending vehicle maneuver")?;
    let edges = self_play_candidates(c, battle, SelfPlaySide::Attack);
    if battle.maneuver_after_shot
        && let Some(controller) = &c.lab_hyena
        && (controller.trial.policy.is_some() || actual_target.is_some())
    {
        return hyena_select(c, battle, uid, &edges, controller, actual_target);
    }
    match edges
        .iter()
        .min_by(|a, b| b.prior.total_cmp(&a.prior))
        .map(|edge| edge.action)
    {
        Some(action @ SelfPlayAction::Move { actor, .. }) if battle.units[actor].uid == uid => {
            Ok(action)
        }
        Some(SelfPlayAction::Hold) => Ok(SelfPlayAction::Hold),
        _ => Err("Invalid vehicle maneuver candidate".into()),
    }
}

// Search nodes, attack trajectories and native defence labels all count one
// paid volley followed by one garrison reply. Choose free moves on the actual
// post-volley board. Each moved shooter can open a route for the next one.
fn self_play_finish_maneuvers(c: &Config, battle: &mut Battle) -> Result<(), String> {
    self_play_resolve_maneuvers(c, battle, None).map(|_| ())
}

fn self_play_resolve_maneuvers(
    c: &Config,
    battle: &mut Battle,
    actual_target: Option<usize>,
) -> Result<usize, String> {
    let mut commands = 0;
    while battle.maneuvering().is_some() {
        let remaining = battle.maneuvers_remaining();
        let energy = battle.energy;
        let action = self_play_choose_maneuver(c, battle, actual_target)?;
        if !self_play_attacker_command(c, battle, action)?
            || battle.energy != energy
            || battle.maneuvers_remaining() >= remaining
        {
            return Err("Invalid free vehicle move in raid simulation".into());
        }
        commands += 1;
    }
    Ok(commands)
}

fn self_play_apply_attacker(
    c: &Config,
    battle: &mut Battle,
    action: SelfPlayAction,
) -> Result<bool, String> {
    let accepted = self_play_attacker_command(c, battle, action)?;
    if accepted && battle.maneuvering().is_some() {
        self_play_finish_maneuvers(c, battle)?;
    }
    Ok(accepted)
}

fn self_play_apply_volley(c: &Config, battle: &mut Battle, target: usize) -> Result<bool, String> {
    let accepted = battle.player_attack_all(c, target)?;
    if accepted {
        self_play_finish_maneuvers(c, battle)?;
    }
    Ok(accepted)
}

fn self_play_defence_route(
    map: &[CollisionCell],
    unit: &Unit,
    mut cell: [i32; 2],
) -> Option<Vec<[i32; 2]>> {
    if !inside(cell[0], cell[1]) {
        return None;
    }
    let field = charge_field(map, unit);
    let distance = field[idx(cell[0], cell[1])];
    if distance == u8::MAX {
        return None;
    }
    let mut route = Vec::with_capacity(usize::from(distance) + 1);
    route.push(cell);
    for step in (0..distance).rev() {
        // With zero risk, Field visits cells by (distance, grid index).
        // The first reachable predecessor at each step preserves its route.
        cell = WAVE
            .iter()
            .map(|&(dx, dy)| [cell[0] + dx, cell[1] + dy])
            .filter(|&[x, y]| inside(x, y) && field[idx(x, y)] == step)
            .min()?;
        route.push(cell);
    }
    route.reverse();
    Some(route)
}

fn self_play_defence_plan(
    c: &Config,
    battle: &Battle,
    action: SelfPlayAction,
) -> Result<(Option<Decision>, Vec<usize>), String> {
    let route = |actor: usize, cell| {
        let map = battle.movement_map(c);
        self_play_defence_route(&map, &battle.units[actor], cell)
            .ok_or_else(|| format!("Generated invalid defence route {action:?}"))
    };
    let plan = match action {
        SelfPlayAction::Move { actor, cell } => Some(Plan::Move(actor, route(actor, cell)?)),
        SelfPlayAction::Shot { actor, target } => {
            let gun = &battle.units[actor];
            if gun.artillery_blind && !gun.direct_fire_at(gun.distance_to(&battle.units[target])) {
                return Err("Artillery target outside firing range".into());
            }
            Some(Plan::Attack(actor, target, None))
        }
        SelfPlayAction::Charge {
            actor,
            target,
            cell,
        } => {
            let charge = (cell != battle.units[actor].cell())
                .then(|| route(actor, cell))
                .transpose()?;
            Some(Plan::Attack(actor, target, charge))
        }
        SelfPlayAction::Hold => None,
        SelfPlayAction::Finish => return Err("Only the attacker can finish a PvP battle".into()),
    };
    let support = match &plan {
        Some(Plan::Attack(actor, target, _)) => {
            let (guards, guns) = battle.attackers();
            guards
                .into_iter()
                .chain(guns)
                .filter(|&i| {
                    let unit = &battle.units[i];
                    i != *actor
                        && unit.attack > 0
                        && unit.direct_fire_at(unit.distance_to(&battle.units[*target]))
                })
                .collect()
        }
        _ => vec![],
    };
    Ok((
        plan.map(|plan| DecisionReason::RankedAttack.select(plan)),
        support,
    ))
}

fn self_play_apply(
    c: &Config,
    battle: &mut Battle,
    side: SelfPlaySide,
    action: SelfPlayAction,
) -> Result<(), String> {
    if side == SelfPlaySide::Defence && battle.maneuvering().is_some() {
        return Err("The garrison cannot reply during a vehicle maneuver".into());
    }
    if side == SelfPlaySide::Attack {
        if !self_play_apply_attacker(c, battle, action)? {
            return Err(format!("Generated invalid attack action {action:?}"));
        }
    } else {
        let (plan, support) = self_play_defence_plan(c, battle, action)?;
        battle.queue_garrison_action(plan, support);
        battle.execute(c)?;
    }
    c.lab_objective
        .unwrap_or(LabObjective::Elimination)
        .finish(battle)?;
    Ok(())
}

fn self_play_terminal(battle: &Battle) -> Option<f64> {
    match battle.result.as_deref() {
        Some("win") => Some(1.),
        Some("lose") => Some(-1.),
        _ => None,
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct RaidPayout {
    stars: u32,
    honor: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RaidStop {
    Terminal,
    Repetition,
    TurnLimit,
}

impl RaidStop {
    fn at(battle: &Battle, plies: usize, limit: usize, visits: u8) -> Option<Self> {
        if self_play_terminal(battle).is_some() {
            Some(Self::Terminal)
        } else if plies >= limit {
            Some(Self::TurnLimit)
        } else if visits >= 3 {
            Some(Self::Repetition)
        } else {
            None
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Repetition => "repetition",
            Self::TurnLimit => "turn_limit",
        }
    }
}

fn raid_official_payout(c: &Config, battle: &Battle) -> Option<RaidPayout> {
    let win = self_play_terminal(battle)? > 0.;
    let stars = if win {
        battle.pvp_score()?.stars.min(3)
    } else {
        0
    };
    Some(RaidPayout {
        stars,
        honor: battle.pvp_honor_reward(c)?,
    })
}

fn raid_available_payout(c: &Config, battle: &Battle, side: SelfPlaySide) -> Option<RaidPayout> {
    if side != SelfPlaySide::Attack || !battle.pvp_can_finish() {
        return None;
    }
    Some(RaidPayout {
        stars: battle.pvp_score()?.stars.min(3),
        honor: battle.pvp_honor_reward(c)?,
    })
}

// Older diagnostic exports and tactical probes compare the payout of cashing
// out after the reply. Actual settlements must use raid_official_payout.
fn self_play_pvp_settlement(c: &Config, battle: &Battle) -> Option<(u32, i64)> {
    raid_official_payout(c, battle)
        .or_else(|| raid_available_payout(c, battle, SelfPlaySide::Attack))
        .map(|payout| (payout.stars, payout.honor))
        .or_else(|| Some((0, battle.pvp_honor_terms(c)?[0])))
}

fn raid_normalized_honor(c: &Config, battle: &Battle, honor: i64) -> f64 {
    let scale = battle
        .pvp_honor_terms(c)
        .and_then(|terms| terms.into_iter().map(i64::unsigned_abs).max())
        .unwrap_or(1)
        .max(1);
    honor as f64 / scale as f64
}

const RAID_STAR_UTILITY: [i64; 4] = [-100, 33, 67, 100];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RaidEvaluationTerms {
    #[default]
    Honor,
    Stars,
    HonorThenStars,
    ExpectedStars,
    PreventThree,
}

fn raid_search_terms(c: &Config, battle: &Battle) -> Option<[i128; 4]> {
    let official = battle.pvp_honor_terms(c)?;
    Some(match c.lab_pvp_evaluation {
        RaidEvaluationTerms::Honor => official.map(i128::from),
        RaidEvaluationTerms::Stars => RAID_STAR_UTILITY.map(i128::from),
        RaidEvaluationTerms::ExpectedStars => [-3, -1, 1, 3],
        // Keep a small preference among lower payouts, but put almost all
        // of the utility gap on the attacker's third star.
        RaidEvaluationTerms::PreventThree => [-20, -19, -18, 20],
        RaidEvaluationTerms::HonorThenStars => {
            // A star contributes a quarter of one honor point. Even the full
            // range of the secondary preference cannot exchange a real point
            // of honor for stars in a single settled outcome.
            std::array::from_fn(|stars| 4 * i128::from(official[stars]) + stars as i128)
        }
    })
}

fn raid_search_payout(c: &Config, battle: &Battle, payout: RaidPayout) -> f64 {
    if c.lab_pvp_evaluation != RaidEvaluationTerms::Honor
        && let Some(terms) = raid_search_terms(c, battle)
    {
        return terms[payout.stars.min(3) as usize] as f64 / raid_terms_scale(terms);
    }
    raid_normalized_honor(c, battle, payout.honor)
}

fn self_play_search_terminal(c: &Config, battle: &Battle) -> Option<f64> {
    if c.lab_objective == Some(LabObjective::Pvp) {
        if c.lab_pvp_evaluation != RaidEvaluationTerms::Honor {
            let payout = raid_official_payout(c, battle)?;
            return Some(raid_search_payout(c, battle, payout));
        }
        self_play_terminal(battle)?;
        return battle
            .pvp_honor_reward(c)
            .map(|honor| raid_normalized_honor(c, battle, honor));
    }
    self_play_terminal(battle)
}

fn self_play_repetition_reward(
    c: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    model: Option<&LabSelfPlayValue>,
) -> f64 {
    if c.lab_objective == Some(LabObjective::Pvp) {
        self_play_estimate(c, battle, side, model)
    } else {
        0.
    }
}

fn self_play_material(battle: &Battle) -> f64 {
    let (attack, defence) = self_play_sides(battle, SelfPlaySide::Attack);
    let material = |army: &[usize]| {
        army.iter()
            .map(|&i| {
                let unit = &battle.units[i];
                lab_value(unit) * (0.25 + 0.75 * f64::from(unit.hp) / f64::from(unit.hp_max))
            })
            .sum::<f64>()
    };
    let (attack, defence) = (material(&attack), material(&defence));
    0.9 * (attack - defence) / (attack + defence).max(1.)
}

fn raid_leaf_value(config: &Config, battle: &Battle, side: SelfPlaySide, estimate: f64) -> f64 {
    if let Some(exit) = raid_available_payout(config, battle, side) {
        return estimate.max(raid_search_payout(config, battle, exit));
    }
    // Destroyed objectives stay destroyed, even when the last raider dies.
    // Before the next opportunity to finish, only the least valuable reachable
    // settlement is guaranteed. Custom honor tables need not be increasing.
    if config.lab_search_repair.is_some_and(|r| r.finish_floor)
        && let Some(score) = battle.pvp_score()
        && score.stars > 0
        && let Some(terms) = raid_search_terms(config, battle)
        && let Some(&minimum) = terms[score.stars as usize..].iter().min()
    {
        return estimate.max(minimum as f64 / raid_terms_scale(terms));
    }
    estimate
}

fn self_play_estimate(
    config: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    model: Option<&LabSelfPlayValue>,
) -> f64 {
    if config.lab_objective == Some(LabObjective::Pvp)
        && let Some(probabilities) =
            model.and_then(|network| network.pvp_probabilities(config, battle, side))
        && let Some(terms) = raid_search_terms(config, battle)
    {
        let estimate = self_play_expected_honor(probabilities, terms);
        return raid_leaf_value(config, battle, side, estimate);
    }
    let value = model.map_or_else(
        || self_play_material(battle),
        |network| network.value(config, battle, side),
    );
    let value = lab_headquarters(battle).map_or(value, |hq| {
        let damage = 1. - f64::from(hq.hp) / f64::from(hq.hp_max.max(1));
        (value + 0.25 * damage).clamp(-0.99, 0.99)
    });
    if config.lab_objective == Some(LabObjective::Pvp) {
        raid_leaf_value(config, battle, side, value)
    } else {
        value
    }
}

fn raid_terms_scale(payouts: [i128; 4]) -> f64 {
    payouts
        .into_iter()
        .map(i128::unsigned_abs)
        .max()
        .unwrap_or(1)
        .max(1) as f64
}

fn self_play_expected_honor(probabilities: [f64; 4], payouts: [i128; 4]) -> f64 {
    let scale = raid_terms_scale(payouts);
    probabilities
        .into_iter()
        .zip(payouts)
        .map(|(p, h)| p * h as f64 / scale)
        .sum()
}

#[derive(Clone)]
struct SelfPlayEdge {
    action: SelfPlayAction,
    prior: f64,
    visits: usize,
    total: f64,
    transition: Option<SelfPlayTransition>,
    solved: Option<i8>,
}

#[derive(Clone)]
enum SelfPlayTransition {
    Terminal(f64),
    Position(Box<SelfPlayChild>),
}

#[derive(Clone)]
struct SelfPlayChild {
    battle: SearchBoard,
    key: SelfPlayPosition,
    node: SelfPlayNode,
}

impl SelfPlayEdge {
    fn new(action: SelfPlayAction, score: f64) -> Self {
        Self {
            action,
            prior: score.clamp(-4., 6.).exp(),
            visits: 0,
            total: 0.,
            transition: None,
            solved: None,
        }
    }

    fn average(&self) -> f64 {
        self.total / self.visits.max(1) as f64
    }

    fn compare(&self, other: &Self) -> std::cmp::Ordering {
        self.visits
            .cmp(&other.visits)
            .then(self.average().total_cmp(&other.average()))
    }
}

#[derive(Clone, Default)]
struct SelfPlayNode {
    edges: Vec<SelfPlayEdge>,
    visits: usize,
    total: f64,
    ready: bool,
    defer_leaf_moves: bool,
    widening_divisor: u8,
    opened: usize,
    raw_value: Option<f64>,
    reply_priors: Option<Vec<f64>>,
    solved: Option<i8>,
}

struct SelfPlaySearch<'a> {
    config: &'a Config,
    history: &'a mut BTreeMap<SelfPlayPosition, u8>,
    recorded_history: Option<&'a BTreeMap<RaidPositionKey, u8>>,
    value: Option<&'a LabSelfPlayValue>,
    reply_policy: Option<&'a LabSelfPlayPolicy>,
    gumbel_interior: bool,
    solve_terminal: bool,
    verify_replies: bool,
    depth_limit: usize,
    depth_trace: Option<&'a mut SelfPlayDepthTrace>,
}

#[derive(Serialize)]
struct SelfPlayDepthTrace {
    cutoff_evaluations: usize,
    simulation_depths: Vec<usize>,
}

impl SelfPlayDepthTrace {
    fn new(limit: usize) -> Self {
        Self {
            cutoff_evaluations: 0,
            simulation_depths: vec![0; limit + 1],
        }
    }
}

#[derive(Default, Serialize)]
struct SelfPlayDepthStats {
    decisions: usize,
    decisions_at_limit: usize,
    cutoff_evaluations: usize,
    root_actions: usize,
    root_actions_visited: usize,
    simulation_depths: Vec<usize>,
}

impl SelfPlayDepthStats {
    fn record(&mut self, trace: &SelfPlayDepthTrace, root: &SelfPlayNode) {
        self.decisions += 1;
        self.decisions_at_limit += usize::from(trace.cutoff_evaluations > 0);
        self.cutoff_evaluations += trace.cutoff_evaluations;
        self.root_actions += root.edges.len();
        self.root_actions_visited += root.edges.iter().filter(|edge| edge.visits > 0).count();
        self.simulation_depths
            .resize(trace.simulation_depths.len(), 0);
        for (total, count) in self
            .simulation_depths
            .iter_mut()
            .zip(&trace.simulation_depths)
        {
            *total += count;
        }
    }
}

impl SelfPlaySearch<'_> {
    fn record_depth(&mut self, remaining: usize, cutoff: bool) {
        if let Some(trace) = &mut self.depth_trace {
            trace.simulation_depths[self.depth_limit - remaining] += 1;
            trace.cutoff_evaluations += usize::from(cutoff);
        }
    }
}

#[derive(Default, Serialize)]
struct SelfPlayAlphaBetaStats {
    decisions: usize,
    nodes: usize,
    completed_depths: BTreeMap<usize, usize>,
}

struct SelfPlayAlphaBeta<'search, 'battle> {
    search: &'search mut SelfPlaySearch<'battle>,
    remaining: usize,
    width: usize,
    // Repetitions depend on the played line. Use cached moves for ordering only.
    preferred: BTreeMap<SelfPlayPosition, SelfPlayAction>,
}

impl SelfPlayAlphaBeta<'_, '_> {
    fn order(&self, edges: &[SelfPlayEdge], preferred: Option<SelfPlayAction>) -> Vec<usize> {
        let mut order: Vec<_> = (0..edges.len()).collect();
        order.sort_unstable_by(|&a, &b| {
            let a = &edges[a];
            let b = &edges[b];
            let priority = |edge: &SelfPlayEdge| {
                (
                    edge.action == SelfPlayAction::Finish,
                    Some(edge.action) == preferred,
                )
            };
            priority(b)
                .cmp(&priority(a))
                .then(b.prior.total_cmp(&a.prior))
        });
        order.truncate(self.width);
        order
    }

    fn after_move(
        &mut self,
        board: &Battle,
        side: SelfPlaySide,
        action: SelfPlayAction,
        depth: usize,
        window: (f64, f64),
    ) -> Result<Option<f64>, String> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        let config = self.search.config;
        let mut next = board.clone();
        self_play_apply(config, &mut next, side, action)?;
        let reply = side.other();
        if let Some(value) = self_play_search_terminal(config, &next) {
            return Ok(Some(side.sign() * value));
        }
        next.visuals.clear();
        next.log.clear();
        let key = self_play_position(&next, reply);
        let prior = self.search.history.get(&key).copied().unwrap_or_default();
        if prior >= 2 {
            return Ok(Some(
                side.sign() * self_play_repetition_reward(config, &next, reply, self.search.value),
            ));
        }
        self.search.history.insert(key.clone(), prior + 1);
        let (alpha, beta) = window;
        let value = self.search_position(&next, reply, &key, depth - 1, (-beta, -alpha));
        if prior == 0 {
            self.search.history.remove(&key);
        } else {
            self.search.history.insert(key, prior);
        }
        value.map(|value| value.map(|value| -value))
    }

    fn search_position(
        &mut self,
        board: &Battle,
        side: SelfPlaySide,
        key: &SelfPlayPosition,
        depth: usize,
        (mut alpha, beta): (f64, f64),
    ) -> Result<Option<f64>, String> {
        let config = self.search.config;
        if depth == 0 {
            return Ok(Some(
                side.sign() * self_play_estimate(config, board, side, self.search.value),
            ));
        }
        if self.remaining == 0 {
            return Ok(None);
        }
        let edges = self_play_candidates(config, board, side);
        let mut best = f64::NEG_INFINITY;
        for i in self.order(&edges, self.preferred.get(key).copied()) {
            let action = edges[i].action;
            let Some(score) = self.after_move(board, side, action, depth, (alpha, beta))? else {
                return Ok(None);
            };
            if score > best {
                best = score;
                self.preferred.insert(key.clone(), action);
            }
            alpha = alpha.max(best);
            if alpha >= beta {
                break;
            }
        }
        Ok(Some(best))
    }
}

fn self_play_alpha_beta(
    board: &Battle,
    side: SelfPlaySide,
    root: &mut SelfPlayNode,
    search: &mut SelfPlaySearch<'_>,
    nodes: usize,
    width: usize,
    stats: &mut SelfPlayAlphaBetaStats,
) -> Result<usize, String> {
    let depth_limit = search.depth_limit;
    let mut alpha_beta = SelfPlayAlphaBeta {
        search,
        remaining: nodes,
        width,
        preferred: BTreeMap::new(),
    };
    let mut selected = alpha_beta.order(&root.edges, None)[0];
    let mut completed_depth = 0;
    for depth in 1..=depth_limit {
        let mut best = f64::NEG_INFINITY;
        let mut choice = selected;
        let order = alpha_beta.order(&root.edges, Some(root.edges[selected].action));
        for i in order {
            let window = (best, f64::INFINITY);
            let Some(score) =
                alpha_beta.after_move(board, side, root.edges[i].action, depth, window)?
            else {
                best = f64::NEG_INFINITY;
                break;
            };
            root.edges[i].visits += 1;
            if score > best {
                best = score;
                choice = i;
            }
        }
        if !best.is_finite() {
            break;
        }
        completed_depth = depth;
        selected = choice;
        if best == 1. {
            break;
        }
    }
    stats.decisions += 1;
    stats.nodes += nodes - alpha_beta.remaining;
    *stats.completed_depths.entry(completed_depth).or_default() += 1;
    Ok(selected)
}

fn self_play_gumbel_schedule(budget: usize, mut actions: usize) -> Vec<usize> {
    if actions <= 1 {
        return (0..budget).collect();
    }
    let rounds = (actions - 1).ilog2() as usize + 1;
    let mut schedule = Vec::with_capacity(budget);
    let mut visits = 0;
    while schedule.len() < budget {
        let batches = (budget / rounds.saturating_mul(actions)).max(1);
        for _ in 0..batches {
            schedule.resize(budget.min(schedule.len() + actions), visits);
            visits += 1;
            if schedule.len() == budget {
                break;
            }
        }
        actions = (actions / 2).max(2);
    }
    schedule
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SelfPlayRootGroup {
    Attack(usize),
    Withdrawal,
    Headquarters,
    Move(usize),
    Hold,
}

fn self_play_root_representatives(
    battle: &Battle,
    side: SelfPlaySide,
    edges: &[SelfPlayEdge],
    limit: usize,
) -> Vec<usize> {
    use SelfPlayRootGroup::{Attack, Headquarters, Hold, Move, Withdrawal};

    let (_, enemies) = self_play_sides(battle, side);
    let headquarters = lab_headquarters(battle);
    let hq_threats: Vec<_> = enemies
        .iter()
        .copied()
        .filter(|&i| {
            let enemy = &battle.units[i];
            side == SelfPlaySide::Defence
                && headquarters.is_some_and(|hq| {
                    enemy.attack > 0 && enemy.direct_fire_gap(enemy.distance_to(hq)) <= enemy.speed
                })
        })
        .collect();
    let incoming = |unit: &Unit, cell: [i32; 2]| {
        enemies
            .iter()
            .map(|&i| &battle.units[i])
            .filter(|enemy| enemy.direct_fire_at(cheb(enemy.cell(), cell)))
            .map(|enemy| enemy.damage_to(unit))
            .sum::<i32>()
    };
    let mut origin_risk = vec![None; battle.units.len()];
    let mut groups = BTreeMap::new();
    for (i, edge) in edges.iter().enumerate() {
        let group = match edge.action {
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
                Attack(target)
            }
            SelfPlayAction::Hold | SelfPlayAction::Finish => Hold,
            SelfPlayAction::Move { actor, cell } => {
                let unit = &battle.units[actor];
                let origin = unit.cell();
                let risk = incoming(unit, cell);
                let before = *origin_risk[actor].get_or_insert_with(|| incoming(unit, origin));
                if risk < unit.hp
                    && risk < before
                    && (before >= unit.hp || unit.heavy || ranged_unit(unit))
                {
                    Withdrawal
                } else if risk < unit.hp
                    && hq_threats.iter().any(|&t| {
                        let target = &battle.units[t];
                        unit.direct_fire_gap(target.distance_from(cell))
                            < unit.direct_fire_gap(target.distance_from(origin))
                    })
                {
                    Headquarters
                } else {
                    Move(actor)
                }
            }
        };
        let best = groups.entry(group).or_insert(i);
        if edge.prior >= edges[*best].prior {
            *best = i;
        }
    }

    let mut by_prior: Vec<_> = groups.into_iter().collect();
    by_prior.sort_by(|(_, a), (_, b)| edges[*b].prior.total_cmp(&edges[*a].prior));
    let mut chosen = Vec::with_capacity(limit);
    // Sample the highest prior and one of each tactical purpose before
    // filling vacant slots with other representatives.
    for &(_, index) in [
        by_prior.first(),
        by_prior
            .iter()
            .find(|(group, _)| matches!(group, Attack(_))),
        by_prior.iter().find(|(group, _)| *group == Withdrawal),
        by_prior.iter().find(|(group, _)| *group == Headquarters),
    ]
    .into_iter()
    .flatten()
    .chain(&by_prior)
    {
        if chosen.len() >= limit {
            break;
        }
        if !chosen.contains(&index) {
            chosen.push(index);
        }
    }
    chosen
}

fn self_play_check_charge_replies(
    c: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    edges: &mut [SelfPlayEdge],
) {
    let (_, enemies) = self_play_sides(battle, side);
    let enemies: Vec<_> = enemies.iter().map(|&i| &battle.units[i]).collect();
    if !enemies.iter().any(|enemy| enemy.can_move_and_attack()) {
        return;
    }
    let mut map = battle.collisions(c);
    let mut exposed = Vec::new();
    let mut safe_move = vec![false; battle.units.len()];
    for (i, edge) in edges.iter().enumerate() {
        let SelfPlayAction::Move { actor, cell } = edge.action else {
            continue;
        };
        let victim = &battle.units[actor];
        let direct = enemies
            .iter()
            .filter(|enemy| enemy.direct_fire_at(cheb(enemy.cell(), cell)))
            .map(|enemy| enemy.damage_to(victim))
            .sum::<i32>();
        if direct >= victim.hp {
            continue;
        }
        let mut charges = enemies
            .iter()
            .filter(|enemy| {
                let distance = cheb(enemy.cell(), cell);
                enemy.can_move_and_attack()
                    && distance > enemy.distance
                    && distance <= enemy.range()
                    && direct + enemy.damage_to(victim) >= victim.hp
            })
            .peekable();
        if charges.peek().is_none() {
            safe_move[actor] = true;
            continue;
        }

        // Moving the victim frees its old square and may block the charge path.
        let [x, y] = victim.cell();
        let origin = idx(x, y);
        let destination = idx(cell[0], cell[1]);
        let body = std::mem::replace(&mut map[origin], CollisionCell::Free);
        let previous = std::mem::replace(&mut map[destination], body);
        let lethal = charges.any(|enemy| {
            let speed = enemy.speed.clamp(0, 64);
            let attack = (side == SelfPlaySide::Defence)
                .then(|| self_play_distances(&map, enemy.cell(), speed, enemy.heavy))
                .flatten();
            let defence =
                (side == SelfPlaySide::Attack).then(|| self_play_charge_field(&map, enemy));
            WAVE.iter().any(|&(dx, dy)| {
                let [x, y] = [cell[0] + dx, cell[1] + dy];
                if ![x, y].iter().all(|n| (1..=126).contains(n)) || !Battle::free(&map, [x, y]) {
                    return false;
                }
                attack.as_ref().is_some_and(|field| field([x, y]))
                    || defence.as_ref().is_some_and(|field| field([x, y]))
            })
        });
        map[origin] = body;
        map[destination] = previous;
        if lethal {
            exposed.push((i, actor));
        } else {
            safe_move[actor] = true;
        }
    }

    // Keep the moves legal and give the tree room to find compensation.
    // Shots and charges can already earn material on this turn.
    exposed.retain(|&(_, actor)| safe_move[actor]);
    if exposed.is_empty() {
        return;
    }
    for (i, _) in exposed {
        edges[i].prior *= 0.1;
    }
    let sum: f64 = edges.iter().map(|edge| edge.prior).sum();
    for edge in edges {
        edge.prior /= sum;
    }
}

impl SelfPlayNode {
    fn reset_search(&mut self) {
        // Preserve deterministic transitions and base priors. A new root
        // still earns every visit using its own depth limit and history.
        if !self.ready {
            return;
        }
        self.ready = false;
        self.visits = 0;
        self.opened = 0;
        self.total = 0.;
        self.raw_value = None;
        self.reply_priors = None;
        self.solved = None;
        for edge in &mut self.edges {
            edge.visits = 0;
            edge.total = 0.;
            edge.solved = None;
            if let Some(SelfPlayTransition::Position(child)) = &mut edge.transition {
                child.node.reset_search();
            }
        }
    }

    fn expand(&mut self, c: &Config, battle: &Battle, side: SelfPlaySide) {
        if self.edges.is_empty() {
            self.edges = self_play_candidates(c, battle, side);
            let prior_sum = self.edges.iter().map(|edge| edge.prior).sum::<f64>();
            for edge in &mut self.edges {
                edge.prior /= prior_sum;
            }
        }
        self.ready = true;
    }

    fn explore_root(&mut self, rng: &mut SelfPlayRng) {
        let noise: Vec<_> = (0..self.edges.len()).map(|_| -rng.uniform().ln()).collect();
        let sum = noise.iter().sum::<f64>();
        for (edge, noise) in self.edges.iter_mut().zip(noise) {
            edge.prior = 0.80 * edge.prior + 0.20 * noise / sum;
        }
    }

    fn proven_win(&self) -> Option<usize> {
        self.edges.iter().position(|e| e.solved == Some(1))
    }

    // With one squad on the losing side, a legal lethal attack can prove
    // the outcome without computing the other continuations.
    fn immediate_winner(
        &mut self,
        c: &Config,
        battle: &Battle,
        side: SelfPlaySide,
    ) -> Result<Option<usize>, String> {
        let objective = c.lab_objective.unwrap_or(LabObjective::Elimination);
        let (troops, guns) = battle.attackers();
        let last = if side == SelfPlaySide::Defence {
            let own = battle.own();
            (own.len() == 1).then(|| own[0])
        } else if objective != LabObjective::Headquarters {
            let mut targets = troops;
            if objective == LabObjective::Raid {
                targets.extend(guns);
            }
            (targets.len() == 1).then(|| targets[0])
        } else {
            None
        };
        let headquarters = if side == SelfPlaySide::Attack && objective != LabObjective::Elimination
        {
            lab_headquarters(battle).and_then(|unit| battle.index(&unit.uid))
        } else {
            None
        };
        if last.is_none() && headquarters.is_none() {
            return Ok(None);
        }
        let (supporters, _) = self_play_sides(battle, side);
        for (i, edge) in self.edges.iter_mut().enumerate() {
            let (SelfPlayAction::Shot { actor, target }
            | SelfPlayAction::Charge { actor, target, .. }) = edge.action
            else {
                continue;
            };
            if last != Some(target) && headquarters != Some(target) {
                continue;
            }
            let victim = &battle.units[target];
            let volley = supporters
                .iter()
                .copied()
                .filter(|&j| {
                    j == actor
                        || battle.units[j].direct_fire_at(battle.units[j].distance_to(victim))
                })
                .map(|j| battle.units[j].damage_to(victim))
                .sum::<i32>();
            if volley < victim.hp {
                continue;
            }
            let mut next = battle.clone();
            self_play_apply(c, &mut next, side, edge.action)?;
            if self_play_terminal(&next) == Some(side.sign()) {
                edge.transition = Some(SelfPlayTransition::Terminal(side.sign()));
                return Ok(Some(i));
            }
        }
        Ok(None)
    }

    fn search(
        &mut self,
        battle: &Battle,
        side: SelfPlaySide,
        depth: usize,
        context: &mut SelfPlaySearch<'_>,
    ) -> Result<f64, String> {
        if !self.ready || depth == 0 {
            // In a value-only leaf the first visit backs up the position estimate.
            // Mark it visited, but build its legal moves only if PUCT returns here.
            if self.defer_leaf_moves && depth != 0 && self.edges.is_empty() {
                self.ready = true;
            } else if depth != 0 {
                self.expand(context.config, battle, side);
                if context.solve_terminal
                    && let Some(i) = self.immediate_winner(context.config, battle, side)?
                {
                    return self.visit(i, battle, side, depth, context);
                }
                // The auxiliary head only requests verification. The value backed up
                // for a capture comes from playing the legal reply on this board.
                if depth == context.depth_limit - 1
                    && side == SelfPlaySide::Attack
                    && (context.verify_replies
                        || context
                            .value
                            .and_then(|model| model.reply_threat.as_ref())
                            .is_some_and(|head| {
                                head.detects(&self_play_value_features(battle, side))
                            }))
                    && self.edges.iter().any(|e| {
                        matches!(
                            e.action,
                            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                        )
                    })
                {
                    let reply = self_play_immediate_reply(context.config, battle)?;
                    if (context.verify_replies || reply.costs_guard())
                        && let Some(action) = reply.action
                    {
                        let i = self
                            .edges
                            .iter()
                            .position(|e| e.action == action)
                            .ok_or("Verified reply missing from the legal actions")?;
                        return self.visit(i, battle, side, depth, context);
                    }
                }
            }
            context.record_depth(depth, depth == 0);
            let edges = if depth == 0 {
                &mut [][..]
            } else {
                &mut self.edges[..]
            };
            let teacher = context
                .value
                .filter(|model| !model.board_teacher_root_policy);
            let value = self_play_board_teacher(context.config, battle, side, edges, teacher)?
                .map(|estimate| {
                    if context.config.lab_objective == Some(LabObjective::Pvp)
                        && context
                            .config
                            .lab_search_repair
                            .is_some_and(|r| r.finish_floor)
                    {
                        raid_leaf_value(context.config, battle, side, estimate)
                    } else {
                        estimate
                    }
                })
                .unwrap_or_else(|| self_play_estimate(context.config, battle, side, context.value));
            if depth != 0 && context.gumbel_interior {
                self.raw_value = Some(side.sign() * value);
            }
            return Ok(value);
        }
        if self.defer_leaf_moves && self.edges.is_empty() {
            self.expand(context.config, battle, side);
        }
        let index = if let Some(index) = self.solved.and_then(|_| self.proven_win()) {
            index
        } else if context.gumbel_interior {
            let raw_value = *self.raw_value.get_or_insert_with(|| {
                side.sign() * self_play_estimate(context.config, battle, side, context.value)
            });
            self.gumbel_interior_action(raw_value)
        } else {
            let scale = (2.0 * (self.visits + 1) as f64).sqrt();
            // Start unvisited moves near the node's estimate so a material lead
            // does not suppress exploration across the whole tree.
            let unvisited = self.total / self.visits.max(1) as f64 - 0.05;
            let reply_priors = context
                .reply_policy
                .filter(|policy| {
                    (depth == context.depth_limit - 1
                        || context
                            .config
                            .lab_search_repair
                            .is_some_and(|r| r.deep_policy)
                            && depth < context.depth_limit
                        || matches!(
                            context.config.lab_pvp_evaluation,
                            RaidEvaluationTerms::ExpectedStars | RaidEvaluationTerms::PreventThree
                        ) && depth < context.depth_limit)
                        && (policy.format != ARCHIVED_ATTACK_POLICY || side == SelfPlaySide::Attack)
                })
                .map(|policy| {
                    // Keep the base priors for reuse when this node becomes a root.
                    self.reply_priors.get_or_insert_with(|| {
                        if policy.format == ARCHIVED_ATTACK_POLICY {
                            return policy.archived_reply_priors(
                                context.config,
                                battle,
                                &self.edges,
                            );
                        }
                        self.edges
                            .iter()
                            .zip(policy.probabilities(context.config, battle, side, &self.edges))
                            .map(|(edge, probability)| {
                                LabSelfPlayPolicy::mix_prior(edge.prior, probability)
                            })
                            .collect()
                    })
                });
            // Admit new edges in prior order as the visit count grows. Existing
            // edges still compete by PUCT. Zero keeps ordinary search unrestricted.
            let widen = self.widening_divisor == 0
                || self.opened <= (self.visits / usize::from(self.widening_divisor)).isqrt();
            self.edges
                .iter()
                .enumerate()
                .filter(|(_, edge)| widen || edge.visits > 0)
                .filter(|(_, edge)| self.solved.is_some() || edge.solved != Some(-1))
                .max_by(|(i, a), (j, b)| {
                    let rank = |index: usize, e: &SelfPlayEdge| {
                        let value = if e.visits == 0 {
                            unvisited
                        } else {
                            e.average()
                        };
                        let prior = reply_priors.as_ref().map_or(e.prior, |p| p[index]);
                        value + prior * scale / (1 + e.visits) as f64
                    };
                    rank(*i, a).total_cmp(&rank(*j, b))
                })
                .unwrap()
                .0
        };
        self.visit(index, battle, side, depth, context)
    }

    fn gumbel_logits(&self, raw_value: f64) -> impl Iterator<Item = f64> + '_ {
        // Complete missing Q with the raw value mixed with the prior-weighted
        // estimates from tried moves, then use the mctx Q-transform defaults.
        let (mut visited_prior, mut weighted_q, mut max_visits) = (0., 0., 0);
        for edge in self.edges.iter().filter(|edge| edge.visits > 0) {
            visited_prior += edge.prior;
            weighted_q += edge.prior * edge.average();
            max_visits = max_visits.max(edge.visits);
        }
        let visited = self.visits as f64;
        let mixed = (raw_value + visited * weighted_q / visited_prior.max(f64::MIN_POSITIVE))
            / (visited + 1.);
        let completed = move |edge: &SelfPlayEdge| {
            if edge.visits == 0 {
                mixed
            } else {
                edge.average()
            }
        };
        let (min_q, max_q) = self
            .edges
            .iter()
            .map(completed)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), value| {
                (min.min(value), max.max(value))
            });
        let scale = 0.1 * (50. + max_visits as f64) / (max_q - min_q).max(1e-8);
        self.edges
            .iter()
            .map(move |edge| edge.prior.ln() + scale * (completed(edge) - min_q))
    }

    fn gumbel_interior_action(&self, raw_value: f64) -> usize {
        let logits: Vec<_> = self.gumbel_logits(raw_value).collect();
        let maximum = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let probabilities = logits.iter().map(|score| (score - maximum).exp());
        let sum = probabilities.clone().sum::<f64>();
        let total_visits = (self.visits + 1) as f64;
        probabilities
            .zip(&self.edges)
            .map(|(p, edge)| p / sum - edge.visits as f64 / total_visits)
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap()
            .0
    }

    fn gumbel_root_search(
        &mut self,
        battle: &Battle,
        side: SelfPlaySide,
        schedule: &[usize],
        noise: &[f64],
        context: &mut SelfPlaySearch<'_>,
    ) -> Result<usize, String> {
        let raw_value =
            side.sign() * self_play_estimate(context.config, battle, side, context.value);
        for &considered in schedule {
            let index = self.gumbel_root_action(raw_value, noise, considered);
            self.visit(index, battle, side, context.depth_limit, context)?;
        }
        let most_visited = self.edges.iter().map(|edge| edge.visits).max().unwrap();
        Ok(self.gumbel_root_action(raw_value, noise, most_visited))
    }

    fn gumbel_root_action(&self, raw_value: f64, noise: &[f64], visits: usize) -> usize {
        self.gumbel_logits(raw_value)
            .zip(noise)
            .zip(&self.edges)
            .enumerate()
            .filter(|(_, (_, edge))| edge.visits == visits)
            .map(|(i, ((logit, noise), _))| (i, logit + noise))
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .expect("Sequential halving always schedules an eligible action")
            .0
    }

    fn visit(
        &mut self,
        index: usize,
        battle: &Battle,
        side: SelfPlaySide,
        depth: usize,
        context: &mut SelfPlaySearch<'_>,
    ) -> Result<f64, String> {
        let edge = &mut self.edges[index];
        let next = side.other();
        if edge.transition.is_none() {
            // Every visit to this edge starts from the same position. Execute
            // it once, then keep the state that the rest of the tree sees.
            let mut after = SearchBoard::copy(context.config, battle);
            self_play_apply(context.config, &mut after, side, edge.action)?;
            edge.transition = Some(
                if let Some(value) = self_play_search_terminal(context.config, &after) {
                    SelfPlayTransition::Terminal(value)
                } else {
                    after.visuals.clear();
                    after.log.clear();
                    SelfPlayTransition::Position(Box::new(SelfPlayChild {
                        key: self_play_position(&after, next),
                        battle: after,
                        node: SelfPlayNode {
                            defer_leaf_moves: self.defer_leaf_moves,
                            widening_divisor: self.widening_divisor,
                            ..Default::default()
                        },
                    }))
                },
            );
        }
        let value = if let Some(outcome) = edge.solved {
            context.record_depth(depth - 1, false);
            f64::from(outcome) * side.sign()
        } else {
            match edge.transition.as_mut().unwrap() {
                SelfPlayTransition::Terminal(value) => {
                    context.record_depth(depth - 1, false);
                    if context.solve_terminal
                        && context.config.lab_objective != Some(LabObjective::Pvp)
                    {
                        edge.solved = Some((*value * side.sign()) as i8);
                    }
                    *value
                }
                SelfPlayTransition::Position(child) => {
                    let repeats = context.history.entry(child.key.clone()).or_default();
                    let previous = *repeats;
                    *repeats = previous.saturating_add(1);
                    let recorded = context.recorded_history.map_or(0, |history| {
                        history
                            .get(
                                child
                                    .battle
                                    .recorded
                                    .get_or_init(|| raid_position_key(&child.key)),
                            )
                            .copied()
                            .unwrap_or(0)
                    });
                    // A tournament may continue past a third physical visit.
                    // Search still cuts the cycle on every subsequent visit.
                    let repetition = repeats.saturating_add(recorded) >= 3;
                    let result = if repetition {
                        context.record_depth(depth - 1, false);
                        Ok(self_play_repetition_reward(
                            context.config,
                            &child.battle,
                            next,
                            context.value,
                        ))
                    } else {
                        child.node.search(&child.battle, next, depth - 1, context)
                    };
                    let repeats = context.history.get_mut(&child.key).unwrap();
                    *repeats = previous;
                    if *repeats == 0 {
                        context.history.remove(&child.key);
                    }
                    if context.solve_terminal && !repetition {
                        // A path-dependent repetition is scored in search but
                        // cannot certify a terminal outcome for the parent.
                        edge.solved = child.node.solved.map(|v| -v);
                    }
                    // An attacker can cash out before making the sampled move.
                    // Bound only the value returned to its parent, never the
                    // estimate of an individual losing continuation.
                    let value = result?;
                    if context
                        .config
                        .lab_search_repair
                        .is_some_and(|r| r.finish_floor)
                        && let Some(exit) =
                            raid_available_payout(context.config, &child.battle, next)
                    {
                        value.max(raid_search_payout(context.config, &child.battle, exit))
                    } else {
                        value
                    }
                }
            }
        };
        // A discounted checkpoint estimates future results from its own ply.
        // Back up once for the action just taken at this edge.
        let discount = context
            .value
            .and_then(|value| value.ply_discount)
            .unwrap_or(1.);
        let value = discount * value;
        let edge_proof = edge.solved;
        edge.total += side.sign() * value;
        if self.widening_divisor != 0 && edge.visits == 0 {
            self.opened += 1;
        }
        edge.visits += 1;
        self.visits += 1;
        self.total += side.sign() * value;
        if self.solved.is_none() {
            if edge_proof == Some(1) {
                self.solved = Some(1);
            } else if edge_proof == Some(-1) && self.edges.iter().all(|e| e.solved == Some(-1)) {
                self.solved = Some(-1);
            }
        }
        Ok(value)
    }

    fn select(&self, explore: bool, rng: &mut SelfPlayRng) -> usize {
        if self.solved == Some(1)
            && let Some(index) = self.proven_win()
        {
            return index;
        }
        if explore {
            let mut sample = (rng.uniform() * self.visits as f64) as usize;
            for (i, edge) in self.edges.iter().enumerate() {
                if sample < edge.visits {
                    return i;
                }
                sample -= edge.visits;
            }
        }
        self.edges
            .iter()
            .enumerate()
            .filter(|(_, edge)| self.solved.is_some() || edge.solved != Some(-1))
            .max_by(|(_, a), (_, b)| a.compare(b))
            .unwrap()
            .0
    }

    fn needs_more_search(&self, side: SelfPlaySide, critical: bool, initial: bool) -> bool {
        let mut leaders: [Option<&SelfPlayEdge>; 2] = [None, None];
        for edge in &self.edges {
            if leaders[0].is_none_or(|leader| edge.compare(leader).is_ge()) {
                leaders[1] = leaders[0];
                leaders[0] = Some(edge);
            } else if leaders[1].is_none_or(|runner| edge.compare(runner).is_ge()) {
                leaders[1] = Some(edge);
            }
        }
        let [Some(best), Some(runner)] = leaders else {
            return false;
        };
        if matches!(best.transition, Some(SelfPlayTransition::Terminal(v)) if v * side.sign() == 1.)
        {
            return false;
        }
        // A split vote can mean the search is spending visits on several
        // competing plans. Give immediate threats at least one extra round.
        best.visits < self.visits / 3
            || (runner.visits >= best.visits.div_ceil(2)
                && best.average() - runner.average() <= 0.12)
            || (critical && (initial || self.visits - best.visits >= self.visits / 3))
    }
}

struct SelfPlayRng(u64);

impl SelfPlayRng {
    fn uniform(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut n = self.0;
        n = (n ^ (n >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        n = (n ^ (n >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (f64::from((n ^ (n >> 31)) as u32) + 0.5) / 4_294_967_296.
    }
}

#[derive(Serialize)]
struct SelfPlayDecision {
    side: SelfPlaySide,
    units: Vec<[i32; 3]>,
    actions: Vec<SelfPlayAction>,
    visits: Vec<usize>,
    selected: usize,
}

#[derive(Serialize)]
#[serde(untagged)]
enum SelfPlayRecordedDecisions<'a> {
    Full(&'a [SelfPlayDecision]),
    Compact(Vec<SelfPlayCompactDecision<'a>>),
}

#[derive(Serialize)]
#[serde(untagged)]
enum SelfPlayCompactDecision<'a> {
    Policy(&'a SelfPlayDecision),
    Played {
        side: SelfPlaySide,
        action: SelfPlayAction,
        #[serde(skip_serializing_if = "Option::is_none")]
        units: Option<&'a [[i32; 3]]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        root_actions: Option<usize>,
    },
}

#[derive(Serialize)]
struct SelfPlayUnit<'a> {
    ability: i32,
    attack: i32,
    attacker: bool,
    defender: bool,
    distance: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    footprint: Option<[i32; 2]>,
    heavy: bool,
    hp_max: i32,
    id: u32,
    kind: &'a str,
    speed: i32,
}

impl<'a> From<&'a Unit> for SelfPlayUnit<'a> {
    fn from(unit: &'a Unit) -> Self {
        let size = unit.size();
        Self {
            ability: unit.ability,
            attack: unit.attack,
            attacker: unit.profile.is_some(),
            defender: unit.enemy && unit.kind == "unit"
                || (["building", "decor"].contains(&unit.kind.as_str())
                    && unit.attack > 0
                    && unit.appropriate),
            distance: unit.distance,
            footprint: (unit.kind != "unit" && size != [1, 1]).then_some(size),
            heavy: unit.heavy,
            hp_max: unit.hp_max,
            id: unit.id,
            kind: &unit.kind,
            speed: unit.speed,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SelfPlayBudgets {
    attack: usize,
    defence: usize,
}

#[derive(Serialize, Deserialize)]
struct SelfPlayPvpScore {
    stars: u32,
    destroyed: usize,
    eligible: usize,
    headquarters: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    honor: Option<i64>,
}

#[derive(Serialize)]
struct SelfPlayGame<'a> {
    attacker_value: Option<f64>,
    battle_number: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_simulation_cap: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tactical_root: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    finish_guard_changes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_policy_replies: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_verified_replies: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_gumbel: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_side: Option<SelfPlaySide>,
    #[serde(skip_serializing_if = "Option::is_none")]
    controllers: Option<&'a Value>,
    coordinate_offset: i32,
    decisions: SelfPlayRecordedDecisions<'a>,
    fog: [i32; 4],
    format: &'static str,
    layout: LabLayout,
    objective: LabObjective,
    obstacles: &'a [SeedEntity],
    #[serde(skip_serializing_if = "Option::is_none")]
    opening_value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    opponent_value_training_battles: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pvp_score: Option<SelfPlayPvpScore>,
    result: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rules_rejected_actions: Option<usize>,
    simulation_budgets: SelfPlayBudgets,
    suite: LabSuite,
    termination: &'a str,
    terrain: &'a [[i32; 3]],
    units: Vec<SelfPlayUnit<'a>>,
    variation: usize,
}

type SelfPlayPosition = (SelfPlaySide, Vec<[i32; 3]>);

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(from = "StoredLabHistory")]
pub(super) struct LabPlayedPositions {
    positions: Vec<SelfPlayPosition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raid: Option<RaidPlanMemory>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredLabHistory {
    Legacy(Vec<SelfPlayPosition>),
    Current {
        positions: Vec<SelfPlayPosition>,
        raid: Option<RaidPlanMemory>,
    },
}

impl From<StoredLabHistory> for LabPlayedPositions {
    fn from(history: StoredLabHistory) -> Self {
        match history {
            StoredLabHistory::Legacy(positions) => Self {
                positions,
                raid: None,
            },
            StoredLabHistory::Current { positions, raid } => Self { positions, raid },
        }
    }
}

impl LabPlayedPositions {
    fn record(&mut self, key: SelfPlayPosition) {
        if let Some(last) = self.positions.last_mut()
            && last.0 == key.0
        {
            *last = key;
        } else {
            self.positions.push(key);
        }
    }

    fn counts(&self) -> BTreeMap<SelfPlayPosition, u8> {
        let mut counts = BTreeMap::new();
        for position in &self.positions {
            let repeats = counts.entry(position.clone()).or_insert(0u8);
            // The desktop player can continue after a threefold repetition.
            *repeats = (*repeats + 1).min(2);
        }
        counts
    }
}

#[derive(Debug)]
pub(super) struct LabSelfPlayController {
    puzzle: Option<&'static str>,
    policy: LabSelfPlayPolicy,
    value: LabSelfPlayValue,
    simulations: usize,
    policy_path: std::path::PathBuf,
    value_path: std::path::PathBuf,
}

impl Battle {
    pub fn clear_pvp_playtest_history(&mut self) {
        self.lab_played = None;
    }

    pub(super) fn lab_record_attack_turn(&mut self, c: &Config) {
        if c.lab_self_play.is_some()
            && self.mission == crate::online::RAID
            && !c.lab_rollout
            && !c.lab_split_turns
            && self.phase == "battle"
            && self.result.is_none()
        {
            let key = self_play_position(self, SelfPlaySide::Attack);
            self.lab_played
                .get_or_insert_with(Default::default)
                .record(key);
        }
    }
}

impl LabSelfPlayController {
    fn load(
        policy_path: &std::path::Path,
        value_path: &std::path::Path,
        simulations: usize,
    ) -> Result<Self, String> {
        if simulations == 0 {
            return Err("Use at least one simulation per turn".into());
        }
        Ok(Self {
            puzzle: None,
            policy: LabSelfPlayPolicy::load(policy_path)?,
            value: LabSelfPlayValue::load(value_path)?,
            simulations,
            policy_path: policy_path.to_owned(),
            value_path: value_path.to_owned(),
        })
    }

    fn select(
        &self,
        config: &Config,
        board: &Battle,
        side: SelfPlaySide,
        played: &mut LabPlayedPositions,
    ) -> Result<(SelfPlayAction, usize), String> {
        played.record(self_play_position(board, side));
        let mut history = played.counts();
        let Some(head) = self
            .value
            .raid_plan_head
            .as_ref()
            .filter(|_| config.lab_objective == Some(LabObjective::Pvp))
        else {
            return self_play_model_choice(
                config,
                board,
                side,
                &mut history,
                &self.policy,
                &self.value,
                self.simulations,
            );
        };
        let memory = played.raid.get_or_insert_with(Default::default);
        let mut rng = SelfPlayRng(0);
        let (mut root, _) = self_play_root(
            config,
            board,
            side,
            Default::default(),
            Some(&self.policy),
            false,
            &mut rng,
        );
        let baseline = raid_search_root(
            config,
            board,
            side,
            &mut root,
            &mut history,
            &self.value,
            self.simulations,
        )?;
        let options = match side {
            SelfPlaySide::Attack => {
                let revisited = history
                    .get(&self_play_position(board, side))
                    .copied()
                    .unwrap_or(0)
                    >= 2;
                raid_commitment_options(
                    config,
                    board,
                    &root.edges,
                    baseline,
                    &mut memory.attack,
                    revisited,
                )?
            }
            SelfPlaySide::Defence => raid_defence_options(
                config,
                board,
                &root.edges,
                baseline,
                memory,
                head.defence_commitment,
            )?,
        };
        let option = if options.len() == 1 || side == SelfPlaySide::Attack && !head.commitment {
            options[0]
        } else {
            raid_rank_options(config, board, side, &root.edges, &options, memory, head)?
        };
        option.commit(memory, side);
        Ok((
            root.edges[option.edge].action,
            root.edges[option.edge].visits,
        ))
    }

    fn defence(
        &self,
        c: &Config,
        b: &Battle,
        played: &mut LabPlayedPositions,
        player_hits: &[(usize, usize)],
    ) -> Result<(Option<Decision>, Vec<usize>), String> {
        let mut config = c.clone();
        config.lab_rollout = true;
        config.lab_split_turns = true;
        let mut board = b.clone();
        board.lab_played = None;
        config
            .lab_objective
            .unwrap_or(LabObjective::Raid)
            .finish(&mut board)?;
        if self_play_terminal(&board).is_some() {
            return Ok((None, Vec::new()));
        }
        let side = SelfPlaySide::Defence;
        if self.value.raid_plan_head.is_some() && config.lab_objective == Some(LabObjective::Pvp) {
            let memory = played.raid.get_or_insert_with(Default::default);
            memory.garrison.incoming_hits.clear();
            memory.garrison.incoming_hits.extend_from_slice(player_hits);
        }
        let (action, visits) = self.select(&config, &board, side, played)?;
        if std::env::var("WARZONE_AI_TRACE").as_deref() == Ok("1") {
            eprintln!(
                "ai_lab puct={} turn={} action={:?} visits={}",
                self.simulations, b.energy, action, visits
            );
        }
        if let Some(path) = std::env::var_os("WARZONE_AI_RECORD") {
            let record = json!({
                "format": "warzone-self-play-playtest-v1", "turn": b.energy, "position": board,
                "mission": config.missions.get(&b.mission), "objective": config.lab_objective,
                "simulations": self.simulations, "policy_format": self.policy.format,
                "policy_path": self.policy_path, "value_path": self.value_path,
                "history": played, "selected": action, "visits": visits, "puzzle": self.puzzle,
            });
            if let Err(error) = lab_append_playtest(std::path::Path::new(&path), &record) {
                eprintln!("AI playtest position could not be saved: {error}");
            }
        }
        self_play_defence_plan(&config, &board, action)
    }
}

fn self_play_model_choice(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    history: &mut BTreeMap<SelfPlayPosition, u8>,
    policy: &LabSelfPlayPolicy,
    value: &LabSelfPlayValue,
    budget: usize,
) -> Result<(SelfPlayAction, usize), String> {
    let mut rng = SelfPlayRng(0);
    let (mut root, _) = self_play_root(
        config,
        board,
        side,
        Default::default(),
        Some(policy),
        false,
        &mut rng,
    );
    self_play_board_teacher(config, board, side, &mut root.edges, Some(value))?;
    let mut search = SelfPlaySearch {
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
    };
    for _ in 0..budget {
        root.search(board, side, SELF_PLAY_DEPTH, &mut search)?;
    }
    let selected = self_play_tempo_choice(
        config,
        side,
        &root,
        root.select(false, &mut rng),
        Some(value),
    );
    let choice = &root.edges[selected];
    Ok((choice.action, choice.visits))
}

// MCTS stays responsible for the outcome. Compare remaining attack turns only
// among well-explored root choices of similar value. This avoids copying the
// tempo estimate into every leaf or discounting every possible future win.
fn self_play_tempo_choice(
    config: &Config,
    side: SelfPlaySide,
    root: &SelfPlayNode,
    selected: usize,
    model: Option<&LabSelfPlayValue>,
) -> usize {
    let Some(head) = model.and_then(|m| m.finish_time.as_ref()) else {
        return selected;
    };
    let originally = &root.edges[selected];
    if side != SelfPlaySide::Attack
        || originally.average() <= 0.
        || originally.visits < 2
        || config.lab_objective == Some(LabObjective::Elimination)
    {
        return selected;
    }
    let Some(SelfPlayTransition::Position(child)) = &originally.transition else {
        return selected;
    };
    if lab_headquarters(&child.battle).is_none() {
        return selected;
    }
    let min_outcome = originally.average() - 0.08;
    let mut options: Vec<_> = root
        .edges
        .iter()
        .enumerate()
        .filter(|(_, e)| e.visits >= 2 && e.average() >= min_outcome)
        .collect();
    options.sort_by(|(_, a), (_, b)| b.compare(a));
    let mut options = options
        .into_iter()
        .take(6)
        .filter(|(i, _)| *i != selected)
        .peekable();
    if options.peek().is_none() {
        return selected;
    }
    let child_side = side.other();
    let initial_time = head.turns(config, &child.battle, child_side);
    let mut best = (selected, initial_time);
    for (i, edge) in options {
        match &edge.transition {
            Some(SelfPlayTransition::Terminal(v)) if *v == 1. => return i,
            Some(SelfPlayTransition::Position(child))
                if lab_headquarters(&child.battle).is_some() =>
            {
                let remaining = head.turns(config, &child.battle, child_side);
                if remaining <= initial_time - 0.75 && remaining < best.1 {
                    best = (i, remaining);
                }
            }
            _ => (),
        }
    }
    best.0
}

fn self_play_position(battle: &Battle, side: SelfPlaySide) -> SelfPlayPosition {
    (
        side,
        battle
            .units
            .iter()
            .map(|unit| {
                let [x, y] = unit.cell();
                if unit.hp > 0 { [x, y, unit.hp] } else { [0; 3] }
            })
            .collect(),
    )
}

fn self_play_root(
    c: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    mut root: SelfPlayNode,
    policy: Option<&LabSelfPlayPolicy>,
    explore: bool,
    rng: &mut SelfPlayRng,
) -> (SelfPlayNode, Option<Vec<f64>>) {
    root.expand(c, battle, side);
    let probabilities = policy.map(|policy| policy.apply_priors(c, battle, side, &mut root.edges));
    if explore {
        root.explore_root(rng);
    }
    self_play_check_charge_replies(c, battle, side, &mut root.edges);
    (root, probabilities)
}

#[derive(Clone, Default, Serialize)]
struct SelfPlayImmediateReply {
    action: Option<SelfPlayAction>,
    attacker_wins: bool,
    lost_guards: Vec<usize>,
    headquarters_damage: i32,
    guard_damage: i32,
}

impl SelfPlayImmediateReply {
    fn costs_guard(&self) -> bool {
        self.attacker_wins || !self.lost_guards.is_empty()
    }
}

#[derive(Clone, Serialize)]
struct SelfPlayReviewedAction {
    action: SelfPlayAction,
    visits_at_32: usize,
    visits_at_64: usize,
    visits_at_256: usize,
    prior: f64,
    defender_value_after_move: f64,
    defender_value_after_damage_reply: f64,
    defender_q_at_256: Option<f64>,
    eliminated_raiders: Vec<usize>,
    raider_damage: i32,
    reply: SelfPlayImmediateReply,
}

fn self_play_immediate_reply(
    config: &Config,
    battle: &Battle,
) -> Result<SelfPlayImmediateReply, String> {
    self_play_attack_reply(config, battle, true)
}

fn self_play_attack_reply(
    config: &Config,
    battle: &Battle,
    include_finish: bool,
) -> Result<SelfPlayImmediateReply, String> {
    self_play_attack_reply_observed(config, battle, include_finish, |_| {})
}

fn self_play_attack_reply_observed(
    config: &Config,
    battle: &Battle,
    include_finish: bool,
    mut observe: impl FnMut(&SelfPlayImmediateReply),
) -> Result<SelfPlayImmediateReply, String> {
    let mut worst = SelfPlayImmediateReply::default();
    if let Some(result) = self_play_terminal(battle) {
        worst.attacker_wins = result == 1.;
        return Ok(worst);
    }
    let (guards, _) = battle.attackers();
    let headquarters = lab_headquarters(battle).and_then(|hq| battle.index(&hq.uid));
    let can_clear_base = config.lab_objective == Some(LabObjective::Pvp)
        && battle.pvp_score().is_some_and(|score| score.stars < 3);
    let severity = |reply: &SelfPlayImmediateReply| {
        (
            reply.attacker_wins,
            reply.lost_guards.len(),
            reply.headquarters_damage,
            reply.guard_damage,
        )
    };
    for edge in self_play_action_candidates(config, battle, SelfPlaySide::Attack, false) {
        if !include_finish && edge.action == SelfPlayAction::Finish {
            continue;
        }
        let mut after = battle.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Attack, edge.action)?;
        let attacker_wins = self_play_terminal(&after) == Some(1.)
            || (can_clear_base
                && after.result.is_none()
                && after.pvp_score().is_some_and(|score| score.stars == 3));
        let damage = |i: usize| battle.units[i].hp - after.units[i].hp.max(0);
        let reply = SelfPlayImmediateReply {
            action: Some(edge.action),
            attacker_wins,
            lost_guards: guards
                .iter()
                .copied()
                .filter(|&i| after.units[i].hp <= 0)
                .collect(),
            headquarters_damage: headquarters.map_or(0, damage),
            guard_damage: guards.iter().copied().map(damage).sum(),
        };
        observe(&reply);
        if severity(&reply) > severity(&worst) {
            worst = reply;
        }
    }
    Ok(worst)
}

const HQ_PROBE_LIMIT: &str = "Headquarters proof transition limit reached";

fn hq_proof_step(fuel: &mut usize) -> Result<(), String> {
    *fuel = fuel.checked_sub(1).ok_or(HQ_PROBE_LIMIT)?;
    Ok(())
}

fn raid_piercing_primaries<'a>(
    battle: &'a Battle,
    actor: usize,
    victim: &'a Unit,
) -> impl Iterator<Item = usize> + 'a {
    let gun = &battle.units[actor];
    battle
        .units
        .iter()
        .enumerate()
        .filter_map(move |(t, first)| {
            (first.hp > 0
                && !first.damaged
                && first.player_target()
                && gun.direct_fire_at(gun.distance_to(first))
                && battle
                    .penetration(actor, t)
                    .is_some_and(|(v, _)| battle.units[v].uid == victim.uid))
            .then_some(t)
        })
}

fn hq_attackers(battle: &Battle, target: &Unit) -> Vec<usize> {
    battle
        .own()
        .into_iter()
        .filter(|&i| {
            let unit = &battle.units[i];
            unit.attack_at(unit.distance_to(target))
                || unit.direct_fire_at(unit.distance_to(target))
                || (battle.vehicle_skills
                    && unit.id == TANK
                    && raid_piercing_primaries(battle, i, target).next().is_some())
        })
        .collect()
}

// Use the player commands, including the default charge route and any chosen landing cell.
fn hq_attack_exists(
    config: &Config,
    battle: &Battle,
    hq: usize,
    actors: &[usize],
    fuel: &mut usize,
    mut accept: impl FnMut(&Battle, &mut usize) -> Result<bool, String>,
) -> Result<bool, String> {
    let target = &battle.units[hq];
    let mut play = |actor, cell: Option<[i32; 2]>| {
        hq_proof_step(fuel)?;
        let mut after = battle.clone();
        let legal = match (actor, cell) {
            (Some(i), Some(cell)) => {
                after.player_attack_at(config, i, hq, cell.map(|n| n - OFFSET))
            }
            (Some(i), None) => after.player_attack(config, i, hq),
            (None, _) => after.player_attack_all(config, hq),
        }?;
        if legal && (after.units[hq].hp < target.hp || after.units[hq].damaged) {
            LabObjective::Pvp.finish(&mut after)?;
            accept(&after, fuel)
        } else {
            Ok(false)
        }
    };
    if play(None, None)? {
        return Ok(true);
    }
    let [x, y] = target.cell();
    let [w, h] = target.size();
    let (left, top) = (x - w / 2 - 1, y - h / 2 - 1);
    let (right, bottom) = (left + w + 1, top + h + 1);
    for &i in actors {
        let unit = &battle.units[i];
        if !unit.attack_at(unit.distance_to(target)) {
            continue;
        }
        if play(Some(i), None)? {
            return Ok(true);
        }
        if !unit.can_move_and_attack() {
            continue;
        }
        for x in left..=right {
            for y in top..=bottom {
                if x != left && x != right && y != top && y != bottom {
                    continue;
                }
                if play(Some(i), Some([x, y]))? {
                    return Ok(true);
                }
            }
        }
    }
    // A volley aimed at a screening squad or building can be lethal even
    // when the HQ itself is outside direct range. Resolve the real command.
    if battle.vehicle_skills {
        for &actor in actors {
            if battle.units[actor].id == TANK {
                for primary in raid_piercing_primaries(battle, actor, target) {
                    hq_proof_step(fuel)?;
                    let mut after = battle.clone();
                    self_play_apply(
                        config,
                        &mut after,
                        SelfPlaySide::Attack,
                        SelfPlayAction::Shot {
                            actor,
                            target: primary,
                        },
                    )?;
                    if (after.units[hq].hp < target.hp || after.units[hq].damaged)
                        && accept(&after, fuel)?
                    {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn hq_can_fall(
    config: &Config,
    battle: &Battle,
    hq: usize,
    strikes: i32,
    fuel: &mut usize,
) -> Result<bool, String> {
    let target = &battle.units[hq];
    if target.hp <= 0 || target.damaged {
        return Ok(true);
    }
    if self_play_terminal(battle).is_some() {
        return Ok(false);
    }
    let actors = hq_attackers(battle, target);
    let damage: i32 = actors
        .iter()
        .map(|&i| battle.units[i].damage_to(target))
        .sum();
    // Direct damage is an upper bound for any tank's secondary hit. The
    // actual number of hits and their power are verified on the live board.
    if damage * strikes < target.hp {
        return Ok(false);
    }
    let side = SelfPlaySide::Defence;
    let mut seen = BTreeSet::new();
    hq_attack_exists(config, battle, hq, &actors, fuel, |after, fuel| {
        if after.units[hq].hp <= 0 || after.units[hq].damaged {
            return Ok(true);
        }
        if strikes == 1
            || self_play_terminal(after).is_some()
            || !seen.insert(self_play_position(after, side))
        {
            return Ok(false);
        }
        for edge in self_play_candidates(config, after, side) {
            hq_proof_step(fuel)?;
            let mut defended = after.clone();
            self_play_apply(config, &mut defended, side, edge.action)?;
            if !hq_can_fall(config, &defended, hq, 1, fuel)? {
                return Ok(false);
            }
        }
        Ok(true)
    })
}

fn hq_root_audit(
    config: &Config,
    board: &Battle,
    history: &BTreeMap<SelfPlayPosition, u8>,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
) -> Result<Value, String> {
    match hq_root_audit_inner(config, board, history, models) {
        Err(error) if error == HQ_PROBE_LIMIT => Ok(json!({"status": "proof_limit"})),
        result => result,
    }
}

fn hq_root_audit_inner(
    config: &Config,
    board: &Battle,
    history: &BTreeMap<SelfPlayPosition, u8>,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
) -> Result<Value, String> {
    const BUDGET: usize = 96;
    const RESERVED: usize = 16;
    let side = SelfPlaySide::Defence;
    let Some(hq) = lab_headquarters(board).and_then(|hq| board.index(&hq.uid)) else {
        return Ok(json!({"status": "no_headquarters"}));
    };
    let mut fuel = 30_000;
    let safe_after = |action, strikes, fuel: &mut usize| {
        hq_proof_step(fuel)?;
        let mut after = board.clone();
        self_play_apply(config, &mut after, side, action)?;
        hq_can_fall(config, &after, hq, strikes, fuel).map(|falls| !falls)
    };
    let strikes = if !safe_after(SelfPlayAction::Hold, 1, &mut fuel)? {
        1
    } else if !safe_after(SelfPlayAction::Hold, 2, &mut fuel)? {
        2
    } else {
        return Ok(json!({"status": "no_lethal_reply"}));
    };
    let setup = |rng: &mut SelfPlayRng| -> Result<SelfPlayNode, String> {
        let (mut root, _) = self_play_root(
            config,
            board,
            side,
            Default::default(),
            Some(models.1),
            false,
            rng,
        );
        self_play_board_teacher(config, board, side, &mut root.edges, Some(models.0))?;
        Ok(root)
    };
    let run = |budget: usize, first: Option<usize>| -> Result<(SelfPlayNode, usize), String> {
        let mut rng = SelfPlayRng(0);
        let mut root = setup(&mut rng)?;
        let mut history = history.clone();
        let mut search = SelfPlaySearch {
            config,
            history: &mut history,
            value: Some(models.0),
            reply_policy: None,
            gumbel_interior: false,
            verify_replies: false,
            solve_terminal: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
            recorded_history: None,
        };
        let reserved = first.map_or(0, |_| RESERVED);
        if let Some(index) = first {
            for _ in 0..reserved {
                root.visit(index, board, side, SELF_PLAY_DEPTH, &mut search)?;
            }
        }
        for _ in reserved..budget {
            root.search(board, side, SELF_PLAY_DEPTH, &mut search)?;
        }
        if root.visits != budget {
            return Err("The HQ audit did not use its exact simulation budget".into());
        }
        let selected = root.select(false, &mut rng);
        Ok((root, selected))
    };
    let (root, selected) = run(BUDGET, None)?;
    let mut checked = vec![None; root.edges.len()];
    let mut check = |i: usize| {
        if let Some(safe) = checked[i] {
            return Ok::<_, String>(safe);
        }
        let safe = safe_after(root.edges[i].action, strikes, &mut fuel)?;
        checked[i] = Some(safe);
        Ok(safe)
    };
    let describe = |root: &SelfPlayNode, i: usize, safe: bool| {
        let edge = &root.edges[i];
        json!({
            "action": edge.action, "visits": edge.visits, "safe": safe,
            "defence_q": (edge.visits > 0).then(|| edge.average())
        })
    };
    let baseline_safe = check(selected)?;
    let mut result = json!({
        "status": "verified", "strikes": strikes, "hp": board.units[hq].hp, "actions": root.edges.len(),
        "baseline": describe(&root, selected, baseline_safe),
    });
    if !baseline_safe {
        let mut ordered: Vec<_> = (0..root.edges.len()).filter(|&i| i != selected).collect();
        ordered.sort_by(|&a, &b| {
            root.edges[b]
                .prior
                .total_cmp(&root.edges[a].prior)
                .then(a.cmp(&b))
        });
        let mut candidate = None;
        let mut visited_save = false;
        for index in ordered {
            if candidate.is_some() && root.edges[index].visits == 0 {
                continue;
            }
            if check(index)? {
                candidate.get_or_insert(index);
                visited_save |= root.edges[index].visits > 0;
                if visited_save {
                    break;
                }
            }
        }
        let Some(candidate) = candidate else {
            result["status"] = json!("no_defence");
            return Ok(result);
        };
        let (assisted, pick) = run(BUDGET, Some(candidate))?;
        let (safe_probe, _) = run(RESERVED, Some(candidate))?;
        let (unsafe_probe, _) = run(RESERVED, Some(selected))?;
        result["visited_save"] = json!(visited_save);
        result["offer"] = describe(&root, candidate, true);
        result["assisted"] = describe(&assisted, pick, check(pick)?);
        result["assisted_offer"] = describe(&assisted, candidate, true);
        result["matched_branch_probes"] = json!({
            "safe": describe(&safe_probe, candidate, true),
            "unsafe": describe(&unsafe_probe, selected, false)
        });
    }
    Ok(result)
}

fn self_play_hybrid_defence(
    config: &Config,
    board: &Battle,
    root: &SelfPlayNode,
    selected: usize,
    planner: &mut SelfPlayPlanner,
    model: Option<&LabSelfPlayValue>,
) -> Result<(usize, bool), String> {
    let side = SelfPlaySide::Defence;
    let mut after = board.clone();
    self_play_apply(config, &mut after, side, root.edges[selected].action)?;
    if board.own().iter().any(|&i| after.units[i].hp <= 0) {
        return Ok((selected, false));
    }
    let reply = self_play_immediate_reply(config, &after)?;
    if !reply.costs_guard() {
        return Ok((selected, false));
    }
    let threat = match reply.action {
        Some(SelfPlayAction::Shot { actor, .. } | SelfPlayAction::Charge { actor, .. }) => {
            Some(actor)
        }
        _ => None,
    };
    let follow_up = |mut after: Battle, reply: &SelfPlayImmediateReply| -> Result<f64, String> {
        if self_play_terminal(&after).is_none() {
            self_play_apply(
                config,
                &mut after,
                side.other(),
                reply.action.unwrap_or(SelfPlayAction::Hold),
            )?;
        }
        Ok(self_play_search_terminal(config, &after)
            .unwrap_or_else(|| self_play_estimate(config, &after, side, model)))
    };
    let current = follow_up(after, &reply)?;
    let mut best = (selected, current - 0.06);
    let mut rules_board = board.clone();
    let proposed = planner.play(config, &mut rules_board, side, None)?;
    let rank = |a: &&SelfPlayEdge, b: &&SelfPlayEdge| {
        a.compare(b).then_with(|| a.prior.total_cmp(&b.prior))
    };
    let retreat = root.edges.iter()
        .filter(|e| matches!(e.action, SelfPlayAction::Move { actor, .. } if reply.lost_guards.contains(&actor)))
        .max_by(rank)
        .map(|e| e.action);
    let volley = root
        .edges
        .iter()
        .filter(|e| {
            matches!(e.action,
                SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                    if Some(target) == threat
            )
        })
        .max_by(rank)
        .map(|e| e.action);
    let mut considered = vec![root.edges[selected].action];
    for action in [Some(proposed), retreat, volley].into_iter().flatten() {
        if considered.contains(&action) {
            continue;
        }
        considered.push(action);
        let Some(index) = root.edges.iter().position(|edge| edge.action == action) else {
            continue;
        };
        let mut after = board.clone();
        self_play_apply(config, &mut after, side, action)?;
        let alternative = self_play_immediate_reply(config, &after)?;
        if alternative.attacker_wins
            || (!reply.attacker_wins && alternative.lost_guards.len() >= reply.lost_guards.len())
        {
            continue;
        }
        let forecast = follow_up(after, &alternative)?;
        if forecast < best.1 {
            best = (index, forecast);
        }
    }
    Ok((best.0, true))
}

/// Follow a proposed variation with the rules of the recorded game. Used for
/// comparing a player's suggested moves against a specific attacker reply.
struct SelfPlayLineSearch<'a> {
    value: &'a LabSelfPlayValue,
    policy: &'a LabSelfPlayPolicy,
    budget: usize,
    depth_limit: usize,
    audit_depth: bool,
    verify_replies: bool,
    show_root: bool,
}

fn self_play_review_line(
    config: &Config,
    mut board: Battle,
    mut side: SelfPlaySide,
    mut history: BTreeMap<SelfPlayPosition, u8>,
    actions: &[SelfPlayAction],
    input_format: Option<&str>,
    search: Option<SelfPlayLineSearch<'_>>,
) -> Result<Value, String> {
    let mut ply = usize::try_from(board.energy)
        .ok()
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_sub(usize::from(side == SelfPlaySide::Defence)))
        .ok_or("Invalid turn for the side to move")?;
    let pvp = config.lab_objective == Some(LabObjective::Pvp);
    let stopped = |board: &Battle, repeated, ply| {
        self_play_terminal(board).is_some() || !pvp && (repeated || ply >= SELF_PLAY_PLY_LIMIT)
    };
    let mut repeated = history
        .get(&self_play_position(&board, side))
        .is_some_and(|&n| n >= 3);
    for action in actions {
        if stopped(&board, repeated, ply) {
            return Err("Variation continues beyond the end of the battle".into());
        }
        if !self_play_candidates(config, &board, side)
            .iter()
            .any(|e| e.action == *action)
        {
            return Err(format!("Illegal action at ply {ply}: {action:?}"));
        }
        self_play_apply(config, &mut board, side, *action)?;
        side = side.other();
        ply += 1;
        let n = history.entry(self_play_position(&board, side)).or_default();
        *n += 1;
        repeated = *n >= 3;
    }
    let terminal = self_play_terminal(&board);
    let legal: Vec<_> = if stopped(&board, repeated, ply) {
        Vec::new()
    } else {
        self_play_candidates(config, &board, side)
            .into_iter()
            .map(|e| e.action)
            .collect()
    };
    let mut result = json!({"side": side, "units": self_play_position(&board, side).1,
        "attacker_value": terminal.or((repeated && !pvp).then_some(0.)), "legal_actions": legal});
    if pvp {
        result["third_repetition"] = json!(repeated);
        result["payout"] = json!(raid_official_payout(config, &board));
        result["available_payout"] = json!(raid_available_payout(config, &board, side));
    }
    if let Some(format) = input_format {
        let position = SelfPlayPolicyPosition::new(&board, side);
        let context = PolicyInputContext::new(format, config, &position);
        result["policy_inputs"] = json!(
            legal
                .iter()
                .map(|&a| context.with_features(&position, a, |x| x.to_vec()))
                .collect::<Vec<_>>()
        );
    }
    if let Some(SelfPlayLineSearch {
        value,
        policy,
        budget,
        depth_limit,
        audit_depth,
        verify_replies,
        show_root,
    }) = search
        && !legal.is_empty()
    {
        let mut rng = SelfPlayRng(0);
        let (mut root, _) = self_play_root(
            config,
            &board,
            side,
            Default::default(),
            Some(policy),
            false,
            &mut rng,
        );
        self_play_board_teacher(config, &board, side, &mut root.edges, Some(value))?;
        let mut trace = audit_depth.then(|| SelfPlayDepthTrace::new(depth_limit));
        let mut context = SelfPlaySearch {
            config,
            history: &mut history,
            value: Some(value),
            reply_policy: None,
            gumbel_interior: false,
            verify_replies,
            solve_terminal: false,
            depth_limit,
            depth_trace: trace.as_mut(),
            recorded_history: None,
        };
        for _ in 0..budget {
            root.search(&board, side, depth_limit, &mut context)?;
        }
        let selected = self_play_tempo_choice(
            config,
            side,
            &root,
            root.select(false, &mut rng),
            Some(value),
        );
        let chosen = &root.edges[selected];
        result["selected"] = json!(chosen.action);
        result["visits"] = json!(chosen.visits);
        if let Some(trace) = trace {
            result["depth_audit"] = json!(trace);
            result["depth_audit"]["root_actions_visited"] =
                json!(root.edges.iter().filter(|edge| edge.visits > 0).count());
        }
        if show_root {
            result["root_actions"] = json!(
                root.edges
                    .iter()
                    .map(|edge| json!({
                        "action": edge.action, "prior": edge.prior, "visits": edge.visits,
                        "value": (edge.visits > 0).then(|| edge.average()),
                    }))
                    .collect::<Vec<_>>()
            );
        }
    }
    Ok(result)
}

fn self_play_compare_search_budgets(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    history: &BTreeMap<SelfPlayPosition, u8>,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    budgets: &[usize],
    continuation: usize,
) -> Result<Value, String> {
    let ply = i64::from(board.energy) * 2 - i64::from(side == SelfPlaySide::Defence);
    if config.lab_objective != Some(LabObjective::Pvp)
        || self_play_terminal(board).is_some()
        || history
            .get(&self_play_position(board, side))
            .is_some_and(|&n| n >= 3)
        || ply < 0
    {
        return Err("Budget comparison needs a live PvP position".into());
    }
    let mut branches = Vec::new();
    let mut choices = Vec::new();
    let mut actions = Vec::new();
    for &budget in budgets {
        let (action, visits) = self_play_model_choice(
            config,
            board,
            side,
            &mut history.clone(),
            models.1,
            models.0,
            budget,
        )?;
        let branch = if let Some(index) = actions.iter().position(|&a| a == action) {
            index
        } else {
            let mut after = board.clone();
            self_play_apply(config, &mut after, side, action)?;
            let result = raid_review_continuation(
                config,
                after,
                history,
                SelfPlayFork {
                    action,
                    side,
                    ply: ply as usize,
                    simulations: continuation,
                    force_reply: false,
                    defender: None,
                },
                models,
            )?;
            let index = branches.len();
            actions.push(action);
            branches.push(json!({
                "action": action,
                "payout": result["payout"],
                "available_payout": result["available_payout"],
                "stars": result["stars"],
                "honor": result["honor"],
                "termination": result["termination"],
                "continuation_plies": result["continuation_plies"],
            }));
            index
        };
        choices.push(json!({"simulations": budget, "visits": visits, "branch": branch}));
    }
    Ok(json!({"side": side, "choices": choices, "branches": branches}))
}

// Reconstruct the preceding player volley only when all matching actions
// agree on its shooters. The old playtest records stored the two positions,
// rather than the incoming hit list consumed by the rules planner.
fn self_play_recorded_hits(
    config: &Config,
    board: &Battle,
    played: &LabPlayedPositions,
) -> Option<Vec<(usize, usize)>> {
    let (side, previous) = played.positions.iter().rev().nth(1)?;
    if *side != SelfPlaySide::Attack || previous.len() != board.units.len() {
        return None;
    }
    let projected = self_play_position(board, SelfPlaySide::Defence);
    let damaged: Vec<_> = previous
        .iter()
        .zip(&projected.1)
        .enumerate()
        .filter_map(|(i, (old, new))| (old[2] > new[2]).then_some(i))
        .collect();
    if damaged.is_empty() {
        return Some(Vec::new());
    }
    let mut before = board.clone();
    before.energy = before.energy.checked_sub(1)?;
    for (unit, &[x, y, hp]) in before.units.iter_mut().zip(previous) {
        if hp > 0 {
            unit.x = f64::from(x);
            unit.y = f64::from(y);
            if unit.hp <= 0 {
                unit.damaged = false;
            }
        }
        unit.hp = hp;
    }
    let mut matching = None;
    let mut actions = self_play_action_candidates(config, &before, SelfPlaySide::Attack, false)
        .into_iter()
        .map(|edge| Some(edge.action))
        .collect::<Vec<_>>();
    // The all-fire command can produce the same projection as a selected shot.
    actions.push(None);
    for action in actions {
        let target = match action {
            Some(SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }) => {
                target
            }
            None if damaged.len() == 1 => damaged[0],
            _ => continue,
        };
        if !damaged.contains(&target) {
            continue;
        }
        let mut after = before.clone();
        after.visuals.clear();
        let applied = match action {
            Some(action) => self_play_apply_attacker(config, &mut after, action),
            None => self_play_apply_volley(config, &mut after, target),
        };
        if applied != Ok(true) || self_play_position(&after, SelfPlaySide::Defence) != projected {
            continue;
        }
        let mut planner = SelfPlayPlanner::default();
        planner.observe(&after);
        let mut hits = planner.incoming_hits;
        hits.sort_unstable();
        hits.dedup();
        if matching.as_ref().is_some_and(|previous| previous != &hits) {
            return None;
        }
        matching = Some(hits);
    }
    matching
}

fn self_play_audit_defence(
    config: &Config,
    board: &Battle,
    played: &LabPlayedPositions,
    recorded: SelfPlayAction,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    budgets: (usize, Option<usize>),
) -> Result<Value, String> {
    let side = SelfPlaySide::Defence;
    let (budget, continuation_budget) = budgets;
    let hits = self_play_recorded_hits(config, board, played);
    let mut rules = SelfPlayPlanner {
        known: board
            .pvp
            .as_ref()
            .map_or_else(Vec::new, |pvp| pvp.attackers.clone()),
        incoming_hits: hits.clone().unwrap_or_default(),
        ..Default::default()
    };
    let mut rules_board = board.clone();
    let rules_action = rules.play(config, &mut rules_board, side, None)?;
    let describe = |action, after: &Battle, reply: &SelfPlayImmediateReply| {
        let raiders = board.own();
        let damage = |i: usize| board.units[i].hp - after.units[i].hp.max(0);
        json!({
            "action": action,
            "raider_damage": raiders.iter().copied().map(damage).sum::<i32>(),
            "eliminated_raiders": raiders.iter().copied().filter(|&i| after.units[i].hp <= 0).collect::<Vec<_>>(),
            "reply": reply,
        })
    };
    let history = played.counts();
    let (current, _) = self_play_model_choice(
        config,
        board,
        side,
        &mut history.clone(),
        models.1,
        models.0,
        budget,
    )?;
    let (deeper, _) = self_play_model_choice(
        config,
        board,
        side,
        &mut history.clone(),
        models.1,
        models.0,
        256,
    )?;
    let mut recorded_board = board.clone();
    self_play_apply(config, &mut recorded_board, side, recorded)?;
    let mut deeper_board = board.clone();
    self_play_apply(config, &mut deeper_board, side, deeper)?;
    let recorded_reply = self_play_immediate_reply(config, &recorded_board)?;
    let deeper_reply = self_play_immediate_reply(config, &deeper_board)?;
    let rules_reply = self_play_immediate_reply(config, &rules_board)?;
    let mut continuations = None;
    if let Some(simulations) = continuation_budget.filter(|_| {
        hits.is_some()
            && current == recorded
            && recorded_reply.costs_guard()
            && !rules_reply.costs_guard()
            && board.own().iter().all(|&i| recorded_board.units[i].hp > 0)
    }) {
        let ply = i64::from(board.energy) * 2 - 1;
        if ply >= 0 {
            let finish = |action, after| {
                raid_review_continuation(
                    config,
                    after,
                    &history,
                    SelfPlayFork {
                        action,
                        side,
                        ply: ply as usize,
                        simulations,
                        force_reply: false,
                        defender: None,
                    },
                    models,
                )
            };
            continuations = Some(json!({
                "recorded": finish(recorded, recorded_board.clone())?,
                "rules": finish(rules_action, rules_board.clone())?,
            }));
        }
    }
    Ok(json!({
        "incoming_hits": hits,
        "log_matches_search": current == recorded,
        "recorded": describe(recorded, &recorded_board, &recorded_reply),
        "puct256": describe(deeper, &deeper_board, &deeper_reply),
        "rules": describe(rules_action, &rules_board, &rules_reply),
        "continuations": continuations,
    }))
}

/// Compare search budgets on the same projected defender turns from manual playtests.
pub fn inspect_self_play_positions(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    value: &LabSelfPlayValue,
    policy: &LabSelfPlayPolicy,
) -> Result<(), String> {
    let mut config = scene
        .combat
        .as_deref()
        .ok_or("Missing combat data")?
        .clone();
    config.lab_rollout = true;
    config.lab_split_turns = true;
    for line in source.lines() {
        let record: Value =
            serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let decode_error = |e: serde_json::Error| e.to_string();
        let battle: Battle =
            serde_json::from_value(record["position"].clone()).map_err(decode_error)?;
        let mission: Mission =
            serde_json::from_value(record["mission"].clone()).map_err(decode_error)?;
        let manual_puzzle = matches!(
            record["format"].as_str(),
            Some("warzone-puzzle-manual-defence-v1" | "warzone-puzzle-manual-attack-v1")
        );
        let self_play_log = record["format"] == "warzone-self-play-playtest-v1" || manual_puzzle;
        if (!self_play_log && record["format"] != "warzone-lab-playtest-v1")
            || record["turn"] != battle.energy
            || mission.mission != battle.mission
            || battle.pvp.is_none()
            || !battle.queue.is_empty()
            || battle.phase != "battle"
            || battle.own().is_empty()
        {
            return Err("Expected a projected PvP playtest position".into());
        }
        config.lab_objective =
            Some(serde_json::from_value(record["objective"].clone()).map_err(decode_error)?);
        config
            .missions
            .insert(battle.mission.clone(), mission.into());
        if record["blockade_graph"] == true {
            let graph = blockade_training_graph(&config, &battle)?;
            serde_json::to_writer(&mut output, &graph).map_err(|e| e.to_string())?;
            writeln!(output).map_err(|e| e.to_string())?;
            continue;
        }
        let side = match record.get("review_side") {
            Some(s) if record.get("review_line").is_some() => {
                serde_json::from_value(s.clone()).map_err(decode_error)?
            }
            Some(_) => return Err("review_side requires review_line".into()),
            None if manual_puzzle => {
                serde_json::from_value(record["side"].clone()).map_err(decode_error)?
            }
            None => SelfPlaySide::Defence,
        };
        let mut history = if self_play_log {
            let played: LabPlayedPositions =
                serde_json::from_value(record["history"].clone()).map_err(decode_error)?;
            if played.positions.last() != Some(&self_play_position(&battle, side)) {
                return Err("History does not end at the recorded side to move".into());
            }
            played.counts()
        } else {
            BTreeMap::from([(self_play_position(&battle, side), 1)])
        };
        if record["hq_root_audit"] == true {
            if side != SelfPlaySide::Defence || config.lab_objective != Some(LabObjective::Pvp) {
                return Err("The HQ audit expects a PvP defender turn".into());
            }
            let result = hq_root_audit(&config, &battle, &history, (value, policy))?;
            writeln!(output, "{result}").map_err(|error| error.to_string())?;
            continue;
        }
        if let Some(budgets) = record.get("compare_budgets") {
            let budgets: Vec<usize> =
                serde_json::from_value(budgets.clone()).map_err(decode_error)?;
            let continuation =
                serde_json::from_value::<usize>(record["continuation_simulations"].clone())
                    .map_err(decode_error)?;
            let line: Vec<SelfPlayAction> =
                serde_json::from_value(record["review_line"].clone()).map_err(decode_error)?;
            if line.len() > 1
                || budgets.is_empty()
                || budgets.len() > 8
                || budgets.contains(&0)
                || continuation == 0
            {
                return Err(
                    "Budget comparison needs at most one setup move and positive search budgets"
                        .into(),
                );
            }
            let (mut battle, mut side) = (battle, side);
            if let Some(&action) = line.first() {
                if self_play_terminal(&battle).is_some()
                    || !self_play_candidates(&config, &battle, side)
                        .iter()
                        .any(|e| e.action == action)
                {
                    return Err("Illegal setup move for budget comparison".into());
                }
                self_play_apply(&config, &mut battle, side, action)?;
                side = side.other();
                *history
                    .entry(self_play_position(&battle, side))
                    .or_default() += 1;
            }
            let compared = self_play_compare_search_budgets(
                &config,
                &battle,
                side,
                &history,
                (value, policy),
                &budgets,
                continuation,
            )?;
            writeln!(output, "{compared}").map_err(|e| e.to_string())?;
            continue;
        }
        if record["audit_defence"] == true {
            if record["format"] != "warzone-self-play-playtest-v1"
                || side != SelfPlaySide::Defence
                || config.lab_objective != Some(LabObjective::Pvp)
            {
                return Err("Defence audit needs a recorded PvP model turn".into());
            }
            let played = serde_json::from_value(record["history"].clone()).map_err(decode_error)?;
            let action =
                serde_json::from_value(record["selected"].clone()).map_err(decode_error)?;
            let budget = record["simulations"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n > 0)
                .ok_or("Missing playtest search budget")?;
            let continuation = record["continuation_simulations"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n > 0);
            let audit = self_play_audit_defence(
                &config,
                &battle,
                &played,
                action,
                (value, policy),
                (budget, continuation),
            )?;
            serde_json::to_writer(&mut output, &audit).map_err(|e| e.to_string())?;
            writeln!(output).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(line) = record.get("review_line") {
            let actions: Vec<SelfPlayAction> =
                serde_json::from_value(line.clone()).map_err(decode_error)?;
            if record["finish_inputs"] == true {
                if !actions.is_empty() {
                    return Err("Finish-time diagnostics require an empty review line".into());
                }
                let inputs = self_play_finish_inputs(&config, &battle, side);
                let prediction = value
                    .finish_time
                    .as_ref()
                    .map(|h| h.predict(&inputs[..h.width()]));
                writeln!(
                    output,
                    "{}",
                    json!({"inputs":inputs.to_vec(), "attack_turns":prediction})
                )
                .map_err(|e| e.to_string())?;
                continue;
            }
            if record["value_inputs"] == true {
                if !actions.is_empty() {
                    return Err("Value diagnostics require an empty review line".into());
                }
                let inputs = self_play_value_features(&battle, side);
                let mobility = self_play_mobility_features(&config, &battle, side);
                let mut inputs = json!({
                    "base": inputs, "mobility": mobility,
                    "estimate": side.sign() * value.value(&config, &battle, side)
                });
                if record["geometry_inputs"] == true {
                    inputs["geometry"] = json!(self_play_geometry_features(&config, &battle, side));
                }
                if record["relation_inputs"] == true {
                    inputs["relation_base"] =
                        json!(self_play_reply_value_inputs(&battle, side, value));
                    inputs["relations"] = json!(self_play_value_relation_rows(&battle, side));
                }
                serde_json::to_writer(&mut output, &inputs).map_err(|e| e.to_string())?;
                writeln!(output).map_err(|e| e.to_string())?;
                continue;
            }
            let depth_limit = record.get("line_depth").map_or(Ok(SELF_PLAY_DEPTH), |n| {
                n.as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| (1..=SELF_PLAY_PLY_LIMIT).contains(n))
                    .ok_or("Invalid line_depth")
            })?;
            let search = record
                .get("line_simulations")
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .filter(|&n| n > 0)
                        .map(|budget| SelfPlayLineSearch {
                            value,
                            policy,
                            budget,
                            depth_limit,
                            audit_depth: record["line_depth_audit"] == true,
                            verify_replies: record["verify_replies"] == true,
                            show_root: record["root_actions"] == true,
                        })
                        .ok_or("Expected positive line_simulations")
                })
                .transpose()?;
            let reviewed = self_play_review_line(
                &config,
                battle,
                side,
                history,
                &actions,
                (record["policy_inputs"] == true).then_some(policy.format.as_str()),
                search,
            )?;
            serde_json::to_writer(&mut output, &reviewed).map_err(|e| e.to_string())?;
            output.write_all(b"\n").map_err(|e| e.to_string())?;
            continue;
        }
        let mut rng = SelfPlayRng(0);
        let (mut root, _) = self_play_root(
            &config,
            &battle,
            side,
            SelfPlayNode::default(),
            Some(policy),
            false,
            &mut rng,
        );
        let mut context = SelfPlaySearch {
            config: &config,
            history: &mut history,
            value: Some(value),
            reply_policy: None,
            gumbel_interior: false,
            verify_replies: false,
            solve_terminal: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
            recorded_history: None,
        };
        for _ in 0..32 {
            root.search(&battle, side, SELF_PLAY_DEPTH, &mut context)?;
        }
        let shallow = root.select(false, &mut rng);
        let shallow_visits: Vec<_> = root.edges.iter().map(|edge| edge.visits).collect();
        for _ in 32..64 {
            root.search(&battle, side, SELF_PLAY_DEPTH, &mut context)?;
        }
        let medium = root.select(false, &mut rng);
        let medium_visits: Vec<_> = root.edges.iter().map(|edge| edge.visits).collect();
        for _ in 64..256 {
            root.search(&battle, side, SELF_PLAY_DEPTH, &mut context)?;
        }
        let deep = root.select(false, &mut rng);
        let raiders = battle.own();
        let describe = |index: usize| -> Result<SelfPlayReviewedAction, String> {
            let edge = &root.edges[index];
            let action = edge.action;
            let mut after = battle.clone();
            self_play_apply(&config, &mut after, side, action)?;
            let reply = self_play_immediate_reply(&config, &after)?;
            let defender_value = |b: &Battle, turn| {
                -self_play_terminal(b)
                    .unwrap_or_else(|| self_play_estimate(&config, b, turn, Some(value)))
            };
            let after_move = defender_value(&after, side.other());
            let mut answered = after.clone();
            if self_play_terminal(&answered).is_none() {
                self_play_apply(
                    &config,
                    &mut answered,
                    side.other(),
                    reply.action.unwrap_or(SelfPlayAction::Hold),
                )?;
            }
            Ok(SelfPlayReviewedAction {
                action,
                visits_at_32: shallow_visits[index],
                visits_at_64: medium_visits[index],
                visits_at_256: edge.visits,
                prior: edge.prior,
                defender_value_after_move: after_move,
                defender_value_after_damage_reply: defender_value(&answered, side),
                defender_q_at_256: (edge.visits > 0).then(|| edge.average()),
                eliminated_raiders: raiders
                    .iter()
                    .copied()
                    .filter(|&i| after.units[i].hp <= 0)
                    .collect(),
                raider_damage: raiders
                    .iter()
                    .map(|&i| battle.units[i].hp - after.units[i].hp.max(0))
                    .sum(),
                reply,
            })
        };
        let shallow_action = describe(shallow)?;
        let deep_action = if shallow == deep {
            shallow_action.clone()
        } else {
            describe(deep)?
        };
        let position = SelfPlayPolicyPosition::new(&battle, side);
        let inputs = PolicyInputContext::new(&policy.format, &config, &position);
        let features = |a| inputs.with_features(&position, a, |x| x.to_vec());
        let equal_policy_inputs = features(shallow_action.action) == features(deep_action.action);
        let mut safer = None;
        if shallow_action.reply.costs_guard() && deep_action.reply.costs_guard() {
            let kills = shallow_action
                .eliminated_raiders
                .len()
                .max(deep_action.eliminated_raiders.len());
            let damage = shallow_action.raider_damage.max(deep_action.raider_damage);
            let mut alternatives: Vec<_> = (0..root.edges.len())
                .filter(|&index| index != shallow && index != deep)
                .filter(|&index| {
                    damage == 0
                        || matches!(
                            root.edges[index].action,
                            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                        )
                })
                .collect();
            alternatives.sort_unstable_by(|&a, &b| {
                let (a, b) = (&root.edges[a], &root.edges[b]);
                b.compare(a).then(b.prior.total_cmp(&a.prior))
            });
            for index in alternatives {
                let option = describe(index)?;
                if !option.reply.costs_guard()
                    && option.eliminated_raiders.len() >= kills
                    && option.raider_damage >= damage
                {
                    safer = Some(option);
                    break;
                }
            }
        }
        let medium_action = if medium == shallow {
            shallow_action.clone()
        } else if medium == deep {
            deep_action.clone()
        } else {
            describe(medium)?
        };
        let mut result = json!({
            "turn": battle.energy,
            "objective": config.lab_objective,
            "legal_actions": root.edges.len(),
            "visited_at_32": shallow_visits.iter().filter(|&&visits| visits > 0).count(),
            "visited_at_256": root.edges.iter().filter(|edge| edge.visits > 0).count(),
            "equal_policy_inputs": equal_policy_inputs,
            "puct32": shallow_action,
            "puct64": medium_action,
            "puct256": deep_action,
            "safer_alternative": safer,
        });
        if let Some(actions) = record.get("value_fork_actions") {
            let actions: [SelfPlayAction; 2] =
                serde_json::from_value(actions.clone()).map_err(decode_error)?;
            let budget = match record.get("value_fork_simulations") {
                None => 32,
                Some(raw) => raw
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n > 0)
                    .ok_or("Expected a positive value_fork_simulations budget")?,
            };
            let ply = usize::try_from(battle.energy)
                .ok()
                .and_then(|n| n.checked_mul(2))
                .and_then(|n| n.checked_sub(1))
                .filter(|&n| n < SELF_PLAY_PLY_LIMIT)
                .ok_or("Recorded fork is outside the arena turn limit")?;
            if actions[0] == actions[1]
                || actions
                    .iter()
                    .any(|&a| !root.edges.iter().any(|e| e.action == a))
            {
                return Err("Expected two distinct legal moves for the recorded fork".into());
            }
            let rollout = |a| {
                self_play_value_fork(
                    &config,
                    battle.clone(),
                    &history,
                    SelfPlayFork {
                        action: a,
                        side: SelfPlaySide::Defence,
                        ply,
                        simulations: budget,
                        force_reply: true,
                        defender: None,
                    },
                    (value, policy),
                )
            };
            result["value_fork_simulations"] = json!(budget);
            result["value_forks"] = json!([rollout(actions[0])?, rollout(actions[1])?]);
        }
        serde_json::to_writer(&mut output, &result).map_err(|e| e.to_string())?;
        output.write_all(b"\n").map_err(|e| e.to_string())?;
    }
    output.flush().map_err(|e| e.to_string())
}

fn self_play_opening_pair(
    config: &Config,
    battle: &Battle,
    root: &SelfPlayNode,
    selected: usize,
) -> Result<(bool, Option<[usize; 2]>), String> {
    let raiders = battle.own();
    let apply = |index: usize| {
        let mut after = battle.clone();
        self_play_apply(
            config,
            &mut after,
            SelfPlaySide::Defence,
            root.edges[index].action,
        )?;
        Ok::<_, String>(after)
    };
    let trade = |after: &Battle| {
        let kills = raiders.iter().filter(|&&i| after.units[i].hp <= 0).count();
        let damage: i32 = raiders
            .iter()
            .map(|&i| battle.units[i].hp - after.units[i].hp.max(0))
            .sum();
        (kills, damage)
    };
    let chosen = apply(selected)?;
    let immediate = self_play_immediate_reply(config, &chosen)?;
    if !immediate.costs_guard() {
        return Ok((false, None));
    }
    let (kills, damage) = trade(&chosen);
    let mut alternatives: Vec<_> = (0..root.edges.len())
        .filter(|&i| i != selected)
        .filter(|&i| {
            damage == 0
                || matches!(
                    root.edges[i].action,
                    SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                )
        })
        .collect();
    alternatives.sort_unstable_by(|&a, &b| {
        let (a, b) = (&root.edges[a], &root.edges[b]);
        b.compare(a).then(b.prior.total_cmp(&a.prior))
    });
    for index in alternatives {
        let after = apply(index)?;
        let (candidate_kills, candidate_damage) = trade(&after);
        if candidate_kills < kills || candidate_damage < damage {
            continue;
        }
        let reply = self_play_immediate_reply(config, &after)?;
        // Require the alternative to preserve the local trade and headquarters.
        if !reply.costs_guard() && reply.headquarters_damage <= immediate.headquarters_damage {
            return Ok((true, Some([index, selected])));
        }
    }
    Ok((true, None))
}

#[derive(Deserialize)]
struct RecordedSelfPlay {
    format: String,
    attacker_value: Option<f64>,
    battle_number: usize,
    variation: usize,
    suite: LabSuite,
    layout: LabLayout,
    objective: LabObjective,
    coordinate_offset: i32,
    simulation_budgets: SelfPlayBudgets,
    pvp_score: Option<SelfPlayPvpScore>,
    #[serde(default)]
    probe_plies: BTreeSet<usize>,
    decisions: Vec<RecordedSelfPlayDecision>,
}

#[derive(Deserialize)]
struct RecordedSelfPlayDecision {
    side: SelfPlaySide,
    units: Option<Vec<[i32; 3]>>,
    actions: Option<Vec<SelfPlayAction>>,
    selected: Option<usize>,
    action: Option<SelfPlayAction>,
    root_actions: Option<usize>,
    visits: Option<Vec<usize>>,
}

fn self_play_policy_samples(turns: usize) -> BTreeSet<usize> {
    (0..2)
        .flat_map(|side| {
            let count = (turns + 1 - side) / 2;
            [count / 4, count * 3 / 4]
                .into_iter()
                .filter(move |&i| i < count)
                .map(move |i| i * 2 + side)
        })
        .collect()
}

fn self_play_compact_decisions(
    decisions: &[SelfPlayDecision],
    policy_openings: bool,
) -> SelfPlayRecordedDecisions<'_> {
    let mut policy = self_play_policy_samples(decisions.len());
    if policy_openings {
        policy.extend(0..decisions.len().min(2));
    }
    let value = self_play_value_samples(decisions.len());
    SelfPlayRecordedDecisions::Compact(
        decisions
            .iter()
            .enumerate()
            .map(|(ply, decision)| {
                if policy.contains(&ply) {
                    return SelfPlayCompactDecision::Policy(decision);
                }
                SelfPlayCompactDecision::Played {
                    side: decision.side,
                    action: decision.actions[decision.selected],
                    units: value.contains(&ply).then_some(decision.units.as_slice()),
                    root_actions: (ply < 10).then_some(decision.actions.len()),
                }
            })
            .collect(),
    )
}

fn self_play_value_samples(turns: usize) -> BTreeSet<usize> {
    let count = turns.min(6);
    (0..count)
        .map(|i| i * (turns - 1) / count.saturating_sub(1).max(1))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LabReanalysis {
    Visits,
    PolicyBranches {
        shallow_simulations: usize,
        rollout_simulations: usize,
    },
    OpeningReplies,
    PolicyInputs {
        coverage: bool,
    },
    SpatialPolicy {
        proof_plies: usize,
    },
    ValueMobility {
        check_finish: bool,
    },
    ValueContact,
    ValueEntities,
    ValueGeometry,
    ValueRelations,
    PvpValue,
    PvpFinishProofs,
    PvpSettlementPolicy,
    PvpSustainedFire,
    PvpWithdrawalForks {
        rollout: usize,
    },
    PvpReplayDecisions,
    RaidPlanReplay {
        rollout: usize,
        horizon: usize,
    },
    BoardTeacher {
        solved: bool,
        baseline: bool,
    },
    BoardTeacherPolicy,
    PvpBranches {
        rollout_simulations: usize,
    },
    PvpDepthForks {
        deep_simulations: usize,
        rollout_simulations: usize,
        confirm_simulations: usize,
    },
    PvpAttackForks {
        deep_simulations: usize,
        rollout_simulations: usize,
        tactical: bool,
    },
    FinishTimeSamples,
    ReplyValue {
        screen: bool,
    },
    ValueForks {
        rollout_simulations: usize,
    },
}

// Killing the last raider ends the attack even when its stars secure a win.
fn pvp_last_raider_kill(config: &Config, board: &Battle) -> Result<Option<SelfPlayAction>, String> {
    let active = board.own();
    let [last] = active.as_slice() else {
        return Ok(None);
    };
    let target = &board.units[*last];
    let (guards, guns) = board.attackers();
    let maximum: i32 = guards
        .into_iter()
        .chain(guns)
        .map(|index| &board.units[index])
        .filter(|unit| {
            unit.attack_at(unit.distance_to(target))
                || unit.direct_fire_at(unit.distance_to(target))
        })
        .map(|unit| unit.damage_to(target))
        .sum();
    if maximum < target.hp {
        return Ok(None);
    }
    let side = SelfPlaySide::Defence;
    for edge in self_play_action_candidates(config, board, side, false) {
        let mut after = board.clone();
        self_play_apply(config, &mut after, side, edge.action)?;
        if after.units[*last].hp <= 0 {
            return Ok(Some(edge.action));
        }
    }
    Ok(None)
}

type FinishPolicyContext = ([f32; FINISH_POLICY_INPUTS], Option<(SelfPlayAction, i64)>);

// A successful attack can lock in the higher amount immediately, or leave
// a higher withdrawal available after every possible garrison reply.
fn pvp_finish_policy_context(
    config: &Config,
    board: &Battle,
) -> Result<Option<FinishPolicyContext>, String> {
    let active = board.own();
    let [last] = active.as_slice() else {
        return Ok(None);
    };
    if !board.pvp_can_finish() {
        return Ok(None);
    }
    let raider = &board.units[*last];
    let (_, current) =
        self_play_pvp_settlement(config, board).ok_or("Missing withdrawal payout")?;
    let payouts = board
        .pvp_honor_terms(config)
        .ok_or("Missing PvP payout table")?;
    let scale = payouts
        .iter()
        .map(|h| h.unsigned_abs())
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let (guards, guns) = board.attackers();
    let direct_damage: i32 = guards
        .into_iter()
        .chain(guns)
        .map(|index| &board.units[index])
        .filter(|unit| unit.direct_fire_at(unit.distance_to(raider)))
        .map(|unit| unit.damage_to(raider))
        .sum();
    let candidate = board.units.iter().any(|target| {
        target.hp > 0
            && !target.damaged
            && (target.id == 1000 || crate::pvp::eligible(target))
            && raider.attack_at(raider.distance_to(target))
            && raider.damage_to(target) >= target.hp
    });
    let side = SelfPlaySide::Attack;
    let mut improvement = None;
    if candidate {
        for edge in self_play_action_candidates(config, board, side, false) {
            let (SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }) =
                edge.action
            else {
                continue;
            };
            let building = &board.units[target];
            if (building.id != 1000 && !crate::pvp::eligible(building))
                || raider.damage_to(building) < building.hp
            {
                continue;
            }
            let mut after = board.clone();
            if !self_play_apply_attacker(config, &mut after, edge.action)? {
                continue;
            }
            let (_, honor) =
                self_play_pvp_settlement(config, &after).ok_or("Missing improvement payout")?;
            if honor <= improvement.map_or(current, |(_, best)| best) {
                continue;
            }
            if self_play_terminal(&after) == Some(1.) || after.pvp_can_finish() {
                improvement = Some((edge.action, honor));
            }
        }
    }
    let features = [
        1.,
        (current - payouts[0]) as f32 / scale,
        (payouts[3] - current) as f32 / scale,
        raider.hp as f32 / raider.hp_max.max(1) as f32,
        (direct_damage as f32 / raider.hp.max(1) as f32).min(2.),
        improvement.map_or(0., |(_, honor)| (honor - current) as f32 / scale),
    ];
    Ok(Some((features, improvement)))
}

const SUSTAINED_FIRE_LIMIT: usize = 12;

struct SustainedFire {
    actor: usize,
    targets: Vec<(usize, usize)>,
    features: [f32; SUSTAINED_FIRE_INPUTS],
    honor: i64,
    certain: bool,
}

impl SustainedFire {
    fn action(&self) -> SelfPlayAction {
        SelfPlayAction::Shot {
            actor: self.actor,
            target: self.targets[0].0,
        }
    }

    fn shots(&self) -> usize {
        self.targets.iter().map(|&(_, shots)| shots).sum()
    }
}

fn sustained_fire_approach(
    map: &[CollisionCell],
    from: [i32; 2],
    target: [i32; 2],
    reach: std::ops::RangeInclusive<i32>,
    max_steps: i32,
) -> Option<i32> {
    let mut visited = vec![false; map.len()];
    let mut pending = VecDeque::from([(from, 0)]);
    visited[idx(from[0], from[1])] = true;
    while let Some((cell, steps)) = pending.pop_front() {
        if reach.contains(&cheb(cell, target)) {
            return Some(steps);
        }
        if steps == max_steps {
            continue;
        }
        for (dx, dy) in WAVE {
            let [x, y] = [cell[0] + dx, cell[1] + dy];
            if !(1..=126).contains(&x) || !(1..=126).contains(&y) {
                continue;
            }
            let index = idx(x, y);
            if !visited[index] && map[index] == CollisionCell::Free {
                visited[index] = true;
                pending.push_back(([x, y], steps + 1));
            }
        }
    }
    None
}

fn sustained_fire_incoming(
    config: &Config,
    board: &Battle,
    raider: &Unit,
    targets: &[(usize, usize)],
    shots: usize,
) -> (i64, i64) {
    let (guards, guns) = board.attackers();
    let attackers: Vec<_> = guards
        .into_iter()
        .chain(guns)
        .filter_map(|i| {
            let unit = &board.units[i];
            let damage = unit.damage_to(raider);
            let reach = unit.distance.max(unit.range());
            let distance = unit.volley_gap(unit.distance_to(raider));
            let speed = unit.speed.clamp(0, 64);
            let max_steps = (shots as i32 - 1) * speed;
            (damage > 0 && distance <= max_steps).then_some((unit, damage, reach, distance, speed))
        })
        .collect();
    let damage_over_time = |damage, distance, speed: i32| {
        let approach = (distance + speed.max(1) - 1) / speed.max(1);
        (shots as i64 - i64::from(approach)) * i64::from(damage)
    };
    // Let every guard move on every reply and shoot as soon as it can help.
    let direct: i64 = attackers
        .iter()
        .map(|&(_, damage, _, distance, speed)| damage_over_time(damage, distance, speed))
        .sum();
    let first_reply = attackers
        .iter()
        .filter(|&&(_, _, _, distance, _)| distance == 0)
        .map(|&(_, damage, _, _, _)| i64::from(damage))
        .sum();
    if direct < i64::from(raider.hp) {
        return (first_reply, direct);
    }
    let map = std::cell::OnceCell::new();
    let mut incoming = 0;
    for (unit, damage, reach, distance, speed) in attackers {
        if distance == 0 {
            incoming += damage_over_time(damage, 0, speed);
        } else {
            let map = map.get_or_init(|| {
                // Open all mobile units and buildings that we plan to destroy
                // from the start. Only permanent obstacles constrain this bound.
                let mut open = board.clone();
                for &(target, _) in targets {
                    open.units[target].damaged = true;
                }
                for unit in &mut open.units {
                    if unit.speed > 0 || unit.kind == "unit" {
                        unit.pending = true;
                    }
                }
                open.collisions(config)
            });
            let max_steps = (shots as i32 - 1) * speed;
            if let Some(distance) = sustained_fire_approach(
                map,
                unit.cell(),
                raider.cell(),
                unit.min_distance()..=reach,
                max_steps,
            ) {
                incoming += damage_over_time(damage, distance, speed);
            }
        }
        if incoming >= i64::from(raider.hp) {
            break;
        }
    }
    (first_reply, incoming)
}

fn pvp_sustained_fire(config: &Config, board: &Battle) -> Option<SustainedFire> {
    let active = board.own();
    let [actor] = active.as_slice() else {
        return None;
    };
    if !board.pvp_can_finish() {
        return None;
    }
    let raider = &board.units[*actor];
    if raider.can_move_and_attack() || raider.attack <= 0 {
        return None;
    }
    let score = board.pvp_score()?;
    let threshold = board.pvp.as_ref()?.destruction_percent.unwrap_or(30);
    let payouts = board.pvp_honor_terms(config)?;
    let current = payouts[score.stars.min(3) as usize];
    if payouts[score.stars.min(3) as usize..]
        .iter()
        .all(|&honor| honor <= current)
    {
        return None;
    }
    let mut buildings: Vec<_> = board
        .units
        .iter()
        .enumerate()
        .filter_map(|(i, unit)| {
            if unit.hp <= 0
                || unit.damaged
                || !unit.player_target()
                || !crate::pvp::eligible(unit)
                || !raider.direct_fire_at(raider.distance_to(unit))
            {
                return None;
            }
            let damage = raider.damage_to(unit);
            (damage > 0).then(|| (i, ((unit.hp - 1) / damage + 1) as usize))
        })
        .collect();
    buildings.sort_unstable_by_key(|&(i, shots)| (shots, i));
    let headquarters = buildings
        .iter()
        .copied()
        .find(|&(i, _)| board.units[i].id == 1000);
    // At a fixed shot cost the cheapest ordinary buildings maximize destruction.
    // Try both choices for the headquarters because it grants a separate star.
    let mut plan = None;
    for headquarters in std::iter::once(None).chain(headquarters.map(Some)) {
        let mut next = score;
        let mut shots = 0;
        let mut targets = Vec::new();
        for (i, cost) in headquarters.into_iter().chain(
            buildings
                .iter()
                .copied()
                .filter(|&(i, _)| board.units[i].id != 1000),
        ) {
            shots += cost;
            if shots > SUSTAINED_FIRE_LIMIT {
                break;
            }
            targets.push((i, cost));
            next.record_destroyed(&board.units[i], threshold);
            let honor = payouts[next.stars.min(3) as usize];
            if honor > current {
                if plan.as_ref().is_none_or(|(best_cost, best_honor, _)| {
                    shots < *best_cost || (shots == *best_cost && honor > *best_honor)
                }) {
                    plan = Some((shots, honor, targets));
                }
                break;
            }
        }
    }
    let (shots, honor, targets) = plan?;
    if shots < 2 {
        return None;
    }
    let (first_reply, incoming) = sustained_fire_incoming(config, board, raider, &targets, shots);
    let certain = incoming < i64::from(raider.hp);
    // A free shot can improve the position even if a later approach prevents
    // completing the series. Withdrawal remains available after the reply.
    if !certain && first_reply != 0 {
        return None;
    }
    let scale = payouts.iter().map(|h| h.unsigned_abs()).max()?.max(1) as f32;
    Some(SustainedFire {
        actor: *actor,
        targets,
        honor,
        certain,
        features: [
            1.,
            (honor - current) as f32 / scale,
            1. / shots as f32,
            (1. - incoming as f32 / raider.hp as f32).clamp(0., 1.),
        ],
    })
}

fn pvp_sustained_fire_row(
    config: &Config,
    board: &Battle,
    policy: &LabSelfPlayPolicy,
    plan: SustainedFire,
    ply: usize,
) -> Result<Value, String> {
    let mut after = board.clone();
    let side = SelfPlaySide::Attack;
    let current = self_play_pvp_settlement(config, board)
        .ok_or("Missing current honor")?
        .1;
    if !plan.certain {
        self_play_apply(config, &mut after, side, plan.action())?;
        self_play_apply(config, &mut after, side.other(), SelfPlayAction::Hold)?;
        if !after.pvp_can_finish()
            || self_play_pvp_settlement(config, &after).is_none_or(|(_, honor)| honor != current)
        {
            return Err("The opening shot did not preserve the current withdrawal".into());
        }
        after = board.clone();
    }
    for &(target, shots) in &plan.targets {
        for _ in 0..shots {
            self_play_apply(
                config,
                &mut after,
                side,
                SelfPlayAction::Shot {
                    actor: plan.actor,
                    target,
                },
            )?;
            if self_play_terminal(&after).is_none() {
                self_play_apply(config, &mut after, side.other(), SelfPlayAction::Hold)?;
            }
        }
    }
    if self_play_terminal(&after).is_none() {
        self_play_apply(config, &mut after, side, SelfPlayAction::Finish)?;
    }
    if self_play_pvp_settlement(config, &after).is_none_or(|(_, honor)| honor != plan.honor) {
        return Err("The sustained fire plan did not gain the predicted honor".into());
    }
    let position = SelfPlayPolicyPosition::new(board, side);
    let inputs = PolicyInputContext::new(&policy.format, config, &position);
    let logit = |action| inputs.with_features(&position, action, |x| policy.hidden.logit(x));
    let finish = logit(SelfPlayAction::Finish) + policy.finish_bonus(config, board);
    Ok(json!({
        "ply": ply, "features": plan.features, "action": plan.action(), "shots": plan.shots(),
        "finish_honor": current, "certain": plan.certain, "plan_honor": plan.honor,
        "base_gap": logit(plan.action()) - finish,
    }))
}

fn pvp_settlement_training_row(
    config: &Config,
    board: &Battle,
    recorded: SelfPlayAction,
    ply: usize,
    last_turn: bool,
    policy: &LabSelfPlayPolicy,
) -> Result<Option<Value>, String> {
    if !board.pvp_can_finish() {
        return Ok(None);
    }
    let remaining = board.own();
    let derived;
    let (board, synthetic) = if remaining.len() == 1 {
        (board, false)
    } else {
        let (SelfPlayAction::Shot { actor, .. } | SelfPlayAction::Charge { actor, .. }) = recorded
        else {
            return Ok(None);
        };
        if !last_turn {
            return Ok(None);
        }
        let mut variant = board.clone();
        for i in remaining.into_iter().filter(|&i| i != actor) {
            variant.units[i].hp = 0;
        }
        derived = variant;
        (&derived, true)
    };
    let Some((features, improvement)) = pvp_finish_policy_context(config, board)? else {
        return Ok(None);
    };
    let (_, current) = self_play_pvp_settlement(config, board).ok_or("Missing reference payout")?;
    let side = SelfPlaySide::Attack;
    let (prefer_finish, other, other_honor) = if let Some((action, honor)) = improvement {
        (false, action, honor)
    } else if synthetic {
        return Ok(None);
    } else {
        let mut rng = SelfPlayRng(0);
        let (root, _) = self_play_root(
            config,
            board,
            side,
            Default::default(),
            Some(policy),
            false,
            &mut rng,
        );
        let mut alternatives: Vec<_> = root
            .edges
            .iter()
            .filter(|e| e.action != SelfPlayAction::Finish)
            .collect();
        alternatives.sort_by(|a, b| b.prior.total_cmp(&a.prior));
        let mut risky = None;
        for action in
            std::iter::once(recorded).chain(alternatives.into_iter().take(6).map(|e| e.action))
        {
            if action != SelfPlayAction::Finish
                && let Some((_, honor, _)) =
                    pvp_finish_refutation(config, board, side, action, current)?
            {
                risky = Some((action, honor));
                break;
            }
        }
        let Some((action, honor)) = risky else {
            return Ok(None);
        };
        (true, action, honor)
    };
    let position = SelfPlayPolicyPosition::new(board, side);
    let inputs = PolicyInputContext::new(&policy.format, config, &position);
    let logit = |action| inputs.with_features(&position, action, |x| policy.hidden.logit(x));
    Ok(Some(json!({
        "ply": ply, "features": features, "synthetic": synthetic, "prefer_finish": prefer_finish,
        "finish_honor": current, "other_honor": other_honor, "other_action": other,
        "base_gap": logit(SelfPlayAction::Finish) - logit(other),
    })))
}

fn pvp_finish_refutation(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    action: SelfPlayAction,
    reference_honor: i64,
) -> Result<Option<(u32, i64, Option<SelfPlayAction>)>, String> {
    let mut after = board.clone();
    self_play_apply(config, &mut after, side, action)?;
    let mut reply = None;
    if self_play_terminal(&after).is_none() {
        reply = match side.other() {
            SelfPlaySide::Attack => after.pvp_can_finish().then_some(SelfPlayAction::Finish),
            SelfPlaySide::Defence => pvp_last_raider_kill(config, &after)?,
        };
        let Some(action) = reply else {
            return Ok(None);
        };
        self_play_apply(config, &mut after, side.other(), action)?;
    }
    if self_play_terminal(&after).is_none() {
        return Err("A PvP witness must settle the raid under normal rules".into());
    }
    let (stars, honor) =
        self_play_pvp_settlement(config, &after).ok_or("Missing witnessed PvP payout")?;
    let worse = if side == SelfPlaySide::Attack {
        honor < reference_honor
    } else {
        honor > reference_honor
    };
    Ok(worse.then_some((stars, honor, reply)))
}

fn pvp_guarded_action(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    selected: SelfPlayAction,
) -> Result<SelfPlayAction, String> {
    if side != SelfPlaySide::Attack
        || selected == SelfPlayAction::Finish
        || board.own().len() != 1
        || !board.pvp_can_finish()
    {
        return Ok(selected);
    }
    let (_, honor) = self_play_pvp_settlement(config, board).ok_or("Missing withdrawal payout")?;
    if pvp_finish_refutation(config, board, side, selected, honor)?.is_some() {
        return Ok(SelfPlayAction::Finish);
    }
    Ok(selected)
}

fn pvp_finish_proof(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    ply: usize,
    recorded: SelfPlayAction,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    search: &mut SelfPlaySearch<'_>,
) -> Result<Option<Value>, String> {
    if board.own().len() != 1 || !board.pvp_can_finish() {
        return Ok(None);
    }
    let good = match side {
        SelfPlaySide::Attack => SelfPlayAction::Finish,
        SelfPlaySide::Defence => {
            let Some(action) = pvp_last_raider_kill(config, board)? else {
                return Ok(None);
            };
            action
        }
    };
    let mut settled = board.clone();
    self_play_apply(config, &mut settled, side, good)?;
    let (stars, honor) =
        self_play_pvp_settlement(config, &settled).ok_or("Missing terminal payout")?;
    if self_play_terminal(&settled).is_none() {
        return Err("The reference PvP action must settle the raid".into());
    }
    let worse = |action| {
        if action == good {
            return Ok(None);
        }
        pvp_finish_refutation(config, board, side, action, honor)
    };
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
    let mut considered: Vec<_> = (0..root.edges.len()).collect();
    considered.sort_by(|&a, &b| {
        root.edges[b]
            .prior
            .total_cmp(&root.edges[a].prior)
            .then(a.cmp(&b))
    });
    let mut candidate = None;
    for action in std::iter::once(recorded)
        .chain(considered.into_iter().take(6).map(|i| root.edges[i].action))
    {
        if let Some(proof) = worse(action)? {
            candidate = Some((action, proof));
            break;
        }
    }
    let Some((mut bad, mut proof)) = candidate else {
        return Ok(None);
    };
    self_play_board_teacher(config, board, side, &mut root.edges, Some(models.0))?;
    for _ in 0..96 {
        root.search(board, side, SELF_PLAY_DEPTH, search)?;
    }
    let i = self_play_tempo_choice(
        config,
        side,
        &root,
        root.select(false, &mut rng),
        Some(models.0),
    );
    let baseline = root.edges[i].action;
    let guarded = pvp_guarded_action(config, board, side, baseline)?;
    let baseline_worse = if let Some(baseline_proof) = worse(baseline)? {
        bad = baseline;
        proof = baseline_proof;
        true
    } else {
        false
    };
    let (bad_stars, bad_honor, reply) = proof;
    let position = SelfPlayPolicyPosition::new(board, side);
    let inputs = PolicyInputContext::new(&models.1.format, config, &position);
    let features = |action| inputs.with_features(&position, action, |x| x.to_vec());
    let visits = |action| {
        root.edges
            .iter()
            .find(|edge| edge.action == action)
            .map_or(0, |e| e.visits)
    };
    Ok(Some(json!({
        "ply": ply, "side": side, "actions": root.edges.len(),
        "baseline": baseline, "baseline_worse": baseline_worse, "guarded": guarded,
        "good": {"action": good, "stars": stars, "honor": honor, "visits": visits(good), "inputs": features(good)},
        "bad": {"action": bad, "stars": bad_stars, "honor": bad_honor, "reply": reply, "visits": visits(bad), "inputs": features(bad)},
    })))
}

struct FinishProof<'a> {
    config: &'a Config,
    winner: SelfPlaySide,
    seen: &'a mut BTreeMap<SelfPlayPosition, u8>,
    steps: usize,
}

impl FinishProof<'_> {
    fn after_move(
        &mut self,
        board: &Battle,
        side: SelfPlaySide,
        action: SelfPlayAction,
        left: usize,
    ) -> Result<bool, String> {
        if self.steps == 0 {
            return Ok(false);
        }
        self.steps -= 1;
        let mut next = board.clone();
        self_play_apply(self.config, &mut next, side, action)?;
        if let Some(result) = self_play_terminal(&next) {
            return Ok(result == self.winner.sign());
        }
        if left == 1 {
            return Ok(false);
        }
        next.log.clear();
        next.visuals.clear();
        let reply = side.other();
        let key = self_play_position(&next, reply);
        let prior = self.seen.get(&key).copied().unwrap_or(0);
        if prior >= 2 {
            return Ok(false);
        }
        self.seen.insert(key.clone(), prior + 1);
        let result = self.prove(&next, reply, left - 1);
        if prior == 0 {
            self.seen.remove(&key);
        } else {
            self.seen.insert(key, prior);
        }
        result
    }

    fn prove(&mut self, board: &Battle, side: SelfPlaySide, left: usize) -> Result<bool, String> {
        let our_move = side == self.winner;
        let mut options =
            self_play_action_candidates(self.config, board, side, left > 1 || !our_move);
        // On the winning side, try contact before movement; every legal reply
        // on the opposing side must still be covered by the proof.
        if our_move {
            options.sort_by(|a, b| b.prior.total_cmp(&a.prior));
        }
        for option in options {
            if self.after_move(board, side, option.action, left)? == our_move {
                return Ok(our_move);
            }
            if self.steps == 0 {
                return Ok(false);
            }
        }
        Ok(!our_move)
    }
}

fn self_play_proven_actions(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    root: &SelfPlayNode,
    seen: &mut BTreeMap<SelfPlayPosition, u8>,
    horizon: usize,
) -> Result<Option<(usize, Vec<usize>)>, String> {
    let mut probe = FinishProof {
        config,
        winner: side,
        seen,
        steps: 1500,
    };
    let mut actions: Vec<_> = (0..root.edges.len()).collect();
    actions.sort_by(|&a, &b| root.edges[b].compare(&root.edges[a]));
    for depth in (1..=horizon).step_by(2) {
        let mut proved = Vec::new();
        for &i in &actions {
            let a = root.edges[i].action;
            if depth == 1 && matches!(a, SelfPlayAction::Move { .. } | SelfPlayAction::Hold) {
                continue;
            }
            if probe.after_move(board, side, a, depth)? {
                proved.push(i);
            }
            if probe.steps == 0 {
                break;
            }
        }
        if !proved.is_empty() {
            return Ok(Some((depth, proved)));
        }
        if probe.steps == 0 {
            break;
        }
    }
    Ok(None)
}

#[derive(Default, Serialize)]
struct SelfPlayRefutations {
    checked: usize,
    refuted: usize,
    replaced: usize,
    nodes: usize,
}

fn self_play_check_refutation(
    board: &Battle,
    side: SelfPlaySide,
    root: &SelfPlayNode,
    selected: usize,
    search: &mut SelfPlaySearch<'_>,
    stats: &mut SelfPlayRefutations,
) -> Result<usize, String> {
    const NODE_LIMIT: usize = 192;
    const HORIZON: usize = 4;
    let (own, enemy) = self_play_sides(board, side);
    if (own.len() > 2 || enemy.len() > 2) && !self_play_under_pressure(board, side) {
        return Ok(selected);
    }
    stats.checked += 1;
    let mut probe = FinishProof {
        config: search.config,
        winner: side.other(),
        seen: search.history,
        steps: NODE_LIMIT,
    };
    let mut best = selected;
    if probe.after_move(board, side, root.edges[selected].action, HORIZON)? {
        stats.refuted += 1;
        let mut alternatives: Vec<_> = (0..root.edges.len())
            .filter(|&i| i != selected && root.edges[i].visits > 0)
            .collect();
        alternatives.sort_unstable_by(|&a, &b| root.edges[b].compare(&root.edges[a]));
        for i in alternatives.into_iter().take(3) {
            let refuted = probe.after_move(board, side, root.edges[i].action, HORIZON)?;
            if probe.steps == 0 {
                break;
            }
            if !refuted {
                best = i;
                stats.replaced += 1;
                break;
            }
        }
    }
    stats.nodes += NODE_LIMIT - probe.steps;
    Ok(best)
}

fn spatial_policy_row(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    ply: usize,
    root: &SelfPlayNode,
    proof: Option<&(usize, Vec<usize>)>,
) -> Value {
    let position = SelfPlayPolicyPosition::new(board, side);
    let context = SpatialPolicyContext::new(config, &position);
    json!({"ply": ply, "side": side,
        "visits": root.edges.iter().map(|edge| edge.visits).collect::<Vec<_>>(),
        "inputs": root.edges.iter().map(|edge| context.features(&position, edge.action).to_vec()).collect::<Vec<_>>(),
        "proof": proof.map(|(plies, actions)| json!({"plies":plies, "actions":actions}))})
}

/// Certificates for held-out positions only. A win has a legal finishing attack.
/// A loss requires that every legal action ends the game or allows a finishing reply.
fn self_play_proven_finish(
    c: &Config,
    b: &Battle,
    side: SelfPlaySide,
    ply: usize,
    seen: &BTreeMap<SelfPlayPosition, u8>,
) -> Result<Option<i32>, String> {
    let wins_now = |board: &Battle, team: SelfPlaySide| -> Result<bool, String> {
        for edge in self_play_action_candidates(c, board, team, false) {
            let mut after = board.clone();
            self_play_apply(c, &mut after, team, edge.action)?;
            if self_play_terminal(&after) == Some(team.sign()) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    if wins_now(b, side)? {
        return Ok(Some(1));
    }
    for edge in self_play_candidates(c, b, side) {
        let mut after = b.clone();
        self_play_apply(c, &mut after, side, edge.action)?;
        if let Some(v) = self_play_terminal(&after) {
            if v == side.sign() {
                return Ok(Some(1));
            }
            continue;
        }
        let reply = side.other();
        if ply + 1 >= SELF_PLAY_PLY_LIMIT
            || seen
                .get(&self_play_position(&after, reply))
                .copied()
                .unwrap_or(0)
                >= 2
            || !wins_now(&after, reply)?
        {
            return Ok(None);
        }
    }
    Ok(Some(-1))
}

struct SelfPlayFork<'a> {
    action: SelfPlayAction,
    side: SelfPlaySide,
    ply: usize,
    simulations: usize,
    force_reply: bool,
    defender: Option<&'a LabSelfPlayValue>,
}

// Evaluate the result of a fixed first action with frozen continuation models.
fn self_play_value_fork(
    config: &Config,
    mut board: Battle,
    history: &BTreeMap<SelfPlayPosition, u8>,
    fork: SelfPlayFork<'_>,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
) -> Result<Value, String> {
    self_play_apply(config, &mut board, fork.side, fork.action)?;
    self_play_continue_fork(config, board, history, fork, models, false)
}

fn self_play_continue_fork(
    config: &Config,
    board: Battle,
    history: &BTreeMap<SelfPlayPosition, u8>,
    fork: SelfPlayFork<'_>,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    settle_truncated: bool,
) -> Result<Value, String> {
    self_play_continue_fork_with_depth(config, board, history, fork, models, settle_truncated, None)
}

fn pvp_withdrawal_input(
    config: &Config,
    board: &Battle,
    value: &LabSelfPlayValue,
    action: SelfPlayAction,
    ply: usize,
    exit: (u32, i64),
) -> Option<Value> {
    let side = SelfPlaySide::Defence;
    board.pvp_can_finish().then(|| {
        let mut base = self_play_reply_value_inputs(board, side, value);
        base.extend(pvp_withdrawal_features(board));
        json!({
            "ply": ply, "action": action, "exit_stars": exit.0, "exit_honor": exit.1,
            "base": base, "native_prediction": value.pvp_probabilities(config, board, side),
        })
    })
}

fn pvp_withdrawal_alternative(
    board: &Battle,
    ply: usize,
    exit: (u32, i64),
    budgets: (usize, usize),
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    search: &mut SelfPlaySearch<'_>,
) -> Result<Option<Value>, String> {
    let config = search.config;
    let side = SelfPlaySide::Attack;
    let (root_budget, rollout) = budgets;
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
    for _ in 0..root_budget {
        root.search(board, side, SELF_PLAY_DEPTH, search)?;
    }
    let Some(edge) = root
        .edges
        .iter()
        .filter(|edge| !matches!(edge.action, SelfPlayAction::Finish | SelfPlayAction::Hold))
        .max_by(|a, b| a.compare(b).then_with(|| a.prior.total_cmp(&b.prior)))
    else {
        return Ok(None);
    };
    let action = edge.action;
    let mut after = board.clone();
    self_play_apply(config, &mut after, side, action)?;
    let Some(mut row) = pvp_withdrawal_input(config, &after, models.0, action, ply, exit) else {
        return Ok(None);
    };
    let play = |simulations| {
        let branch = self_play_continue_fork(
            config,
            after.clone(),
            search.history,
            SelfPlayFork {
                action,
                side,
                ply,
                simulations,
                force_reply: false,
                defender: None,
            },
            models,
            true,
        )?;
        Ok::<_, String>(json!({
            "stars": branch["stars"], "honor": branch["honor"],
            "termination": branch["termination"], "plies": branch["continuation_plies"],
        }))
    };
    let first = play(rollout)?;
    let mut checks = vec![first];
    if checks[0]["honor"] != exit.1 {
        checks.push(play(rollout * 2)?);
    }
    row["source"] = json!("rollout");
    row["checks"] = json!(checks);
    Ok(Some(row))
}

struct RaidContinuation<'a> {
    simulations: usize,
    planning_us: Vec<u64>,
    defence_policy: Option<&'a LabSelfPlayPolicy>,
    ply_limit: usize,
}

fn self_play_continue_fork_with_depth(
    config: &Config,
    mut board: Battle,
    history: &BTreeMap<SelfPlayPosition, u8>,
    fork: SelfPlayFork<'_>,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    settle_truncated: bool,
    mut continuation: Option<&mut RaidContinuation<'_>>,
) -> Result<Value, String> {
    let SelfPlayFork {
        action,
        side,
        ply,
        simulations,
        force_reply,
        defender,
    } = fork;
    let mut side = side.other();
    let features = self_play_value_features(&board, side);
    let pvp_features = (config.lab_objective == Some(LabObjective::Pvp))
        .then(|| self_play_reply_value_inputs(&board, side, models.0));
    let terminal_at_fork = self_play_terminal(&board).is_some();
    let mut played = history.clone();
    let mut subtree = SelfPlayNode::default();
    let reuse_tree = [Some(models.0), defender]
        .into_iter()
        .flatten()
        .all(|model| model.teacher_worker.is_none());
    let mut rng = SelfPlayRng(0); // Greedy selection and noise-free priors.
    let mut forced_reply = None;
    let mut next_ply = ply + 1;
    let ply_limit = continuation
        .as_ref()
        .map_or(SELF_PLAY_PLY_LIMIT, |run| run.ply_limit);
    let stop = loop {
        let count = played.entry(self_play_position(&board, side)).or_default();
        *count = count.saturating_add(1);
        if let Some(stop) = RaidStop::at(&board, next_ply, ply_limit, *count) {
            break stop;
        }
        if force_reply && next_ply == ply + 1 {
            let reply = self_play_immediate_reply(config, &board)?;
            if reply.costs_guard() {
                forced_reply = reply.action;
            }
        }
        let action = if let Some(reply) = forced_reply.filter(|_| next_ply == ply + 1) {
            reply
        } else {
            let timed_defence = continuation
                .as_deref_mut()
                .filter(|_| side == SelfPlaySide::Defence);
            let simulations = timed_defence
                .as_ref()
                .map_or(simulations, |depth| depth.simulations);
            let policy = timed_defence
                .as_ref()
                .and_then(|run| run.defence_policy)
                .unwrap_or(models.1);
            let started = timed_defence.is_some().then(std::time::Instant::now);
            let value = match side {
                SelfPlaySide::Attack => models.0,
                SelfPlaySide::Defence => defender.unwrap_or(models.0),
            };
            let (mut root, _) = self_play_root(
                config,
                &board,
                side,
                std::mem::take(&mut subtree),
                Some(policy),
                false,
                &mut rng,
            );
            self_play_board_teacher(config, &board, side, &mut root.edges, Some(value))?;
            let mut search = SelfPlaySearch {
                config,
                history: &mut played,
                value: Some(value),
                reply_policy: None,
                gumbel_interior: false,
                verify_replies: false,
                solve_terminal: false,
                depth_limit: SELF_PLAY_DEPTH,
                depth_trace: None,
                recorded_history: None,
            };
            for _ in 0..simulations {
                root.search(&board, side, SELF_PLAY_DEPTH, &mut search)?;
            }
            let selection = root.select(false, &mut rng);
            let selection = if force_reply {
                selection
            } else {
                self_play_tempo_choice(config, side, &root, selection, Some(value))
            };
            let edge = &mut root.edges[selection];
            if reuse_tree
                && let Some(SelfPlayTransition::Position(mut child)) = edge.transition.take()
            {
                child.node.reset_search();
                subtree = child.node;
            }
            if let Some((depth, started)) = timed_defence.zip(started) {
                depth.planning_us.push(started.elapsed().as_micros() as u64);
            }
            edge.action
        };
        self_play_apply(config, &mut board, side, action)?;
        board.visuals.clear();
        board.log.clear();
        side = side.other();
        next_ply += 1;
    };
    let outcome = self_play_terminal(&board)
        .or_else(|| (pvp_features.is_none() && stop == RaidStop::Repetition).then_some(0.));
    let mut row = json!({ "action": action, "features": features, "attacker_value": outcome,
        "termination": stop.label(), "terminal_at_fork": terminal_at_fork,
        "forced_reply": forced_reply, "continuation_plies": next_ply - ply - 1 });
    if let Some(base) = pvp_features {
        row["base"] = json!(base);
        row["payout"] = json!(raid_official_payout(config, &board));
        row["available_payout"] = json!(raid_available_payout(config, &board, side));
        if stop == RaidStop::Terminal || settle_truncated {
            let (stars, honor) =
                self_play_pvp_settlement(config, &board).ok_or("Missing final PvP branch score")?;
            row["stars"] = json!(stars);
            row["honor"] = json!(honor);
        }
    }
    Ok(row)
}

fn raid_review_continuation(
    config: &Config,
    board: Battle,
    history: &BTreeMap<SelfPlayPosition, u8>,
    fork: SelfPlayFork<'_>,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
) -> Result<Value, String> {
    let mut continuation = RaidContinuation {
        simulations: fork.simulations,
        planning_us: Vec::new(),
        defence_policy: None,
        ply_limit: fork.ply.saturating_add(SELF_PLAY_PLY_LIMIT + 1),
    };
    self_play_continue_fork_with_depth(
        config,
        board,
        history,
        fork,
        models,
        true,
        Some(&mut continuation),
    )
}

#[derive(Deserialize)]
struct LabRaidStart {
    raid: usize,
    mission: Mission,
    position: Battle,
}

fn raid_experiment_config(scene: &crate::Scene) -> Result<Config, String> {
    let mut config = scene
        .combat
        .as_deref()
        .ok_or("Missing combat data")?
        .clone();
    config.lab_objective = Some(LabObjective::Pvp);
    config.lab_rollout = true;
    config.lab_split_turns = true;
    Ok(config)
}

const WITHDRAWAL_INPUTS: usize = 20;

/// State available to the attacker before deciding whether to collect the payout.
fn raid_withdrawal_inputs(c: &Config, board: &Battle) -> Option<[f64; WITHDRAWAL_INPUTS]> {
    if !board.pvp_can_finish() {
        return None;
    }
    let (stars, honor) = self_play_pvp_settlement(c, board)?;
    let mut inputs = [0.; WITHDRAWAL_INPUTS];
    inputs[..16].copy_from_slice(&raid_objective_inputs(c, board, SelfPlaySide::Attack));
    inputs[16] = raid_normalized_honor(c, board, honor);
    inputs[17] = board.own().len().min(20) as f64 / 20.;
    inputs[18] = f64::from(board.energy.clamp(0, 100)) / 100.;
    inputs[19] = f64::from(stars == 2);
    Some(inputs)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidWithdrawalPolicy {
    format: String,
    bias: f64,
    weights: [f64; WITHDRAWAL_INPUTS],
}

impl RaidWithdrawalPolicy {
    fn choose(&self, inputs: &[f64; WITHDRAWAL_INPUTS], rng: &mut SelfPlayRng) -> bool {
        let logit = self
            .weights
            .iter()
            .zip(inputs)
            .fold(self.bias, |sum, (w, x)| sum + w * x);
        rng.uniform() < 1. / (1. + (-logit).exp())
    }
}

/// Generate two-sided PUCT targets from a real post-deployment PvP board.
/// Unsettled runs have no value target. Keep their policy rows identifiable by raid.
pub fn raid_star_self_play(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    budget: usize,
    limit: usize,
    seed: u64,
) -> Result<(), String> {
    raid_star_self_play_with_withdrawal(scene, source, output, models, budget, limit, seed, None)
}

pub fn raid_star_self_play_with_withdrawal(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    budget: usize,
    limit: usize,
    seed: u64,
    withdrawal_path: Option<&std::path::Path>,
) -> Result<(), String> {
    raid_star_training_games(
        scene,
        source,
        &mut output,
        models,
        budget,
        limit,
        seed,
        withdrawal_path,
        false,
    )
}

/// Retain the original samples and outcome. When a game stalls, report a
/// separately labelled continuation with a goal-directed attacker.
pub fn raid_star_training_games(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    budget: usize,
    limit: usize,
    seed: u64,
    withdrawal_path: Option<&std::path::Path>,
    continue_stalled: bool,
) -> Result<(), String> {
    raid_star_training_schedule(
        scene,
        source,
        output,
        models,
        budget,
        limit,
        seed,
        withdrawal_path,
        continue_stalled,
        None,
    )
}

// A scripted opponent is only a source of positions and terminal rewards.
// Its overridden actions must never become policy targets.
#[derive(Deserialize)]
struct StarTrainingStart {
    raid: usize,
    mission: Mission,
    position: Battle,
    training_attack: Option<String>,
    teacher: Option<StarTeacher>,
}

// A replay prefix only supplies the starting board. Recorded human commands
// and rule replies must never be treated as policy visits or outcome labels.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StarTeacher {
    depth: usize,
    #[serde(default)]
    prioritize_win: bool,
    #[serde(default)]
    rule_prefix: Vec<RaidNativeRecordedStep>,
    #[serde(default)]
    widening_divisor: u8,
    #[serde(default)]
    avoid_repetition: bool,
    #[serde(default)]
    repetition_probes: u8,
    #[serde(default)]
    objective_inputs: bool,
    #[serde(default)]
    strategic_cleanup: bool,
}

fn star_continuation_limit(
    plies: usize,
    limit: usize,
    cleanup: bool,
    continue_stalled: bool,
) -> usize {
    // Cleanup consumes the remaining game budget before any optional extension.
    let end = if cleanup { limit } else { plies };
    if continue_stalled {
        end.saturating_add(256)
    } else {
        end
    }
}

// Once the HQ and all active defenders are gone, the remaining task is
// routing the raiders to scoring buildings. No score is implied by this gate.
fn star_cleanup_ready(board: &Battle, side: SelfPlaySide) -> bool {
    side == SelfPlaySide::Attack
        && board.pvp.is_some()
        && board.result.is_none()
        && lab_headquarters(board).is_none()
        && !board.own().is_empty()
        && {
            let (guards, guns) = board.attackers();
            guards.is_empty() && guns.is_empty()
        }
}

#[derive(Default, Serialize)]
struct StarRepetitions {
    attempted: usize,
    attack_redirects: usize,
    defence_redirects: usize,
    full_stalls: usize,
    fast_stalls: usize,
    unvisited: usize,
    probes: usize,
    exits: usize,
    full_rescues: usize,
    fast_rescues: usize,
    attack_rescues: usize,
    defence_rescues: usize,
}

impl StarRepetitions {
    // Change the played trajectory only. The policy target remains the full
    // search distribution, as when sampling a non-greedy opening move.
    fn choose(
        &mut self,
        root: &SelfPlayNode,
        selected: usize,
        side: SelfPlaySide,
        history: &BTreeMap<SelfPlayPosition, u8>,
    ) -> Option<usize> {
        let repeats = |edge: &SelfPlayEdge| {
            matches!(&edge.transition, Some(SelfPlayTransition::Position(child))
                if history.get(&child.key).copied().unwrap_or_default() >= 2)
        };
        if !repeats(&root.edges[selected]) {
            return Some(selected);
        }
        self.attempted += 1;
        let alternative = root
            .edges
            .iter()
            .enumerate()
            .filter(|(_, edge)| {
                edge.visits > 0 && edge.action != SelfPlayAction::Finish && !repeats(edge)
            })
            .max_by(|(_, a), (_, b)| a.compare(b));
        let (index, _) = alternative?;
        self.redirect(side);
        Some(index)
    }

    fn redirect(&mut self, side: SelfPlaySide) {
        match side {
            SelfPlaySide::Attack => self.attack_redirects += 1,
            SelfPlaySide::Defence => self.defence_redirects += 1,
        }
    }

    // Only reached when every visited continuation would repeat or cash out.
    // Probe the next legal moves in prior order without mutating the search
    // tree, visit targets, RNG streams or history. Scores are attacker-relative.
    fn probe(
        &mut self,
        root: &SelfPlayNode,
        board: &Battle,
        side: SelfPlaySide,
        search: &SelfPlaySearch<'_>,
        limit: u8,
        full: bool,
    ) -> Result<Option<usize>, String> {
        if full {
            self.full_stalls += 1;
        } else {
            self.fast_stalls += 1;
        }
        let mut candidates: Vec<_> = root
            .edges
            .iter()
            .enumerate()
            .filter(|(_, edge)| edge.visits == 0 && edge.action != SelfPlayAction::Finish)
            .collect();
        self.unvisited += candidates.len();
        if limit == 0 {
            return Ok(None);
        }
        candidates.sort_by(|(_, a), (_, b)| b.prior.total_cmp(&a.prior));
        let next = side.other();
        let mut best = None;
        for (index, edge) in candidates.into_iter().take(usize::from(limit)) {
            let mut after = board.clone();
            self_play_apply(search.config, &mut after, side, edge.action)?;
            self.probes += 1;
            let value = if let Some(value) = self_play_search_terminal(search.config, &after) {
                value
            } else {
                if search
                    .history
                    .get(&self_play_position(&after, next))
                    .copied()
                    .unwrap_or(0)
                    >= 2
                {
                    continue;
                }
                self_play_estimate(search.config, &after, next, search.value)
            };
            self.exits += 1;
            let score = side.sign() * value;
            if best.is_none_or(|(_, previous)| score > previous) {
                best = Some((index, score));
            }
        }
        if best.is_some() {
            self.redirect(side);
            match side {
                SelfPlaySide::Attack => self.attack_rescues += 1,
                SelfPlaySide::Defence => self.defence_rescues += 1,
            }
            if full {
                self.full_rescues += 1;
            } else {
                self.fast_rescues += 1;
            }
        }
        Ok(best.map(|(index, _)| index))
    }
}

impl StarTeacher {
    fn configure(config: &mut Config, teacher: Option<&Self>) {
        // ExpectedStars already evaluates the policy at every depth. Preserve
        // this when changing utility, otherwise deeper nodes fall back to rules.
        config.lab_search_repair = teacher.map(|_| RaidSearchRepair {
            deep_policy: true,
            ..Default::default()
        });
        config.lab_pvp_evaluation = if teacher.is_some_and(|t| t.prioritize_win) {
            RaidEvaluationTerms::Stars
        } else {
            RaidEvaluationTerms::ExpectedStars
        };
    }

    fn prepare(
        &self,
        config: &Config,
        position: &mut Battle,
        history: &mut BTreeMap<SelfPlayPosition, u8>,
    ) -> Result<(), String> {
        if !(1..=32).contains(&self.depth) {
            return Err("Teacher depth must be 1 to 32 plies".into());
        }
        if self.repetition_probes > 64 || (self.repetition_probes != 0 && !self.avoid_repetition) {
            return Err("Use at most 64 repetition probes and enable avoid_repetition".into());
        }
        let mut rules = RaidNativeDefence::new(config, None)?;
        for (index, step) in self.rule_prefix.iter().enumerate() {
            let count = history
                .entry(self_play_position(position, SelfPlaySide::Attack))
                .or_default();
            // The archive may continue through a third visit. Search checks
            // for exactly three, so preserve at most two previous visits.
            *count = count.saturating_add(1).min(2);
            let reply = rules.turn(position, |c, board| {
                replay_archive_attack(c, board, &step.command)
            })?;
            if !step.matches(position) || reply.is_none() || position.result.is_some() {
                return Err(format!(
                    "Invalid or terminal rules prefix at command {}",
                    index + 1
                ));
            }
        }
        position.visuals.clear();
        position.log.clear();
        Ok(())
    }
}

fn training_opponent(
    label: Option<&str>,
    withdrawal: bool,
) -> Result<Option<RaidAttackStrategy>, String> {
    let Some(label) = label else { return Ok(None) };
    if withdrawal {
        return Err("Choose either training_attack or a withdrawal policy".into());
    }
    RaidAttackStrategy::from_label(label)
        .map(Some)
        .ok_or_else(|| format!("Unknown training_attack: {label}"))
}

/// With a fast budget, draw one full-search round per four rounds from
/// the opening onwards. Only the full searches produce training targets.
pub fn raid_star_training_schedule(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    budget: usize,
    limit: usize,
    seed: u64,
    withdrawal_path: Option<&std::path::Path>,
    continue_stalled: bool,
    fast_budget: Option<usize>,
) -> Result<(), String> {
    if fast_budget.is_some_and(|fast| fast < 2 || fast >= budget) {
        return Err("Fast budget must be at least 2 and below the full budget".into());
    }
    let withdrawal: Option<RaidWithdrawalPolicy> = withdrawal_path
        .map(|path| {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let model: RaidWithdrawalPolicy =
                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if model.format != "warzone-raid-withdrawal-v1"
                || !model.bias.is_finite()
                || !model.weights.iter().all(|w| w.is_finite())
            {
                return Err("Invalid withdrawal policy".to_string());
            }
            Ok(model)
        })
        .transpose()?;
    let (value, policy) = models;
    if budget < 2
        || limit == 0
        || !value
            .pvp_head
            .as_ref()
            .is_some_and(|head| head.spatial.is_empty())
        || value
            .pvp_objective_head
            .as_ref()
            .is_some_and(|head| !head.standalone || !head.spatial.is_empty() || head.side.is_some())
        || value.pvp_withdrawal_head.is_some()
        || !matches!(
            policy.format.as_str(),
            "warzone-self-play-policy-v3" | ENTITY_FINISH_POLICY | ENTITY_CONTEXT_POLICY
        )
    {
        return Err("Star self-play needs the compact four-class value and entity policy".into());
    }
    let mut config = raid_experiment_config(scene)?;
    for line in source.lines() {
        let StarTrainingStart {
            raid,
            mission,
            mut position,
            training_attack,
            teacher,
        } = serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if mission.mission != position.mission
            || position.phase != "battle"
            || position.energy != 0
            || position.pvp.is_none()
            || position.result.is_some()
            || !position.queue.is_empty()
            || position.own().is_empty()
        {
            return Err(format!("Invalid post-deployment board for {raid}"));
        }
        let opponent = training_opponent(training_attack.as_deref(), withdrawal.is_some())?;
        let cleanup = teacher.as_ref().is_some_and(|t| t.strategic_cleanup);
        let objectives = teacher.as_ref().is_some_and(|t| t.objective_inputs);
        if cleanup && (opponent.is_some() || withdrawal.is_some()) {
            return Err("Strategic cleanup needs two-sided star self-play".into());
        }
        let mut plan = RaidAttackPlan::default();
        let mut overrides = 0usize;
        let mut opponent_visits = 0usize;
        let mut repeated_exits = 0usize;
        config
            .missions
            .insert(position.mission.clone(), mission.into());
        let mut history = BTreeMap::new();
        StarTeacher::configure(&mut config, teacher.as_ref());
        let depth = teacher.as_ref().map_or(SELF_PLAY_DEPTH, |t| t.depth);
        if let Some(t) = &teacher {
            t.prepare(&config, &mut position, &mut history)
                .map_err(|error| format!("Raid {raid}: {error}"))?;
        }
        let mut stats = SelfPlayDepthStats::default();
        let mut repetitions = StarRepetitions::default();
        let mut side = SelfPlaySide::Attack;
        let mut rng = SelfPlayRng(seed ^ raid as u64);
        let mut sampling = SelfPlayRng(seed.wrapping_add(1) ^ raid as u64);
        let mut withdrawal_rng = SelfPlayRng(seed.wrapping_add(2) ^ raid as u64);
        let mut sample_rng = SelfPlayRng(seed.wrapping_add(3) ^ raid as u64);
        let mut sample_pair = 0;
        let mut full_plies = 0usize;
        let mut withdrawal_decisions = 0;
        let mut withdrawals = 0;
        let mut samples = Vec::new();
        let mut plies = 0;
        let stop = loop {
            let count = history
                .entry(self_play_position(&position, side))
                .or_insert(0);
            *count += 1;
            if let Some(reason) = RaidStop::at(&position, plies, limit, *count) {
                break Some(reason);
            }
            if cleanup && star_cleanup_ready(&position, side) {
                break None;
            }
            let revisited = *count > 1;
            // The sampling stream is independent of root noise and action sampling.
            let keep_opening = fast_budget.is_none() && plies < 8;
            if !keep_opening && plies % 8 == 0 {
                sample_pair = (sample_rng.uniform() * 4.) as usize;
            }
            let keep = keep_opening || plies % 8 / 2 == sample_pair;
            let full = keep || fast_budget.is_none();
            let scripted = opponent.is_some() && side == SelfPlaySide::Attack;
            full_plies += usize::from(full && !scripted);
            let simulations = if scripted {
                budget.min(24)
            } else if full {
                budget
            } else {
                fast_budget.unwrap_or(budget)
            };
            let explore = !scripted && full && plies < 16;
            let (mut root, _) = self_play_root(
                &config,
                &position,
                side,
                SelfPlayNode::default(),
                Some(policy),
                explore,
                &mut rng,
            );
            root.widening_divisor = teacher.as_ref().map_or(0, |t| t.widening_divisor);
            let mut search = raid_search_context(&config, &mut history, value);
            search.reply_policy = Some(policy);
            search.depth_limit = depth;
            let record =
                keep && !scripted && (withdrawal.is_none() || side == SelfPlaySide::Defence);
            let mut trace = (teacher.is_some() && record).then(|| SelfPlayDepthTrace::new(depth));
            search.depth_trace = trace.as_mut();
            for _ in 0..simulations {
                root.search(&position, side, depth, &mut search)?;
            }
            if let Some(trace) = trace {
                stats.record(&trace, &root);
            }
            let mut selected = root.select(explore, &mut rng);
            if side == SelfPlaySide::Attack
                && let Some(strategy) = opponent
            {
                opponent_visits += simulations;
                let proposed =
                    strategy.choose(&config, &position, &root.edges, selected, &mut plan, false)?;
                plan.target = proposed.target;
                let mut action = proposed.edge;
                // The attacker can bank a real payout after a loop or a long
                // quiet spell. Never synthesize one at the search cutoff.
                if (revisited || plan.quiet_turns >= 10)
                    && matches!(
                        root.edges[action].action,
                        SelfPlayAction::Hold | SelfPlayAction::Move { .. }
                    )
                    && let Some(exit) = root
                        .edges
                        .iter()
                        .position(|e| e.action == SelfPlayAction::Finish)
                {
                    action = exit;
                    repeated_exits += 1;
                }
                overrides += usize::from(action != selected);
                selected = action;
            }
            if side == SelfPlaySide::Attack
                && let Some(model) = &withdrawal
                && let Some(inputs) = raid_withdrawal_inputs(&config, &position)
            {
                withdrawal_decisions += 1;
                if model.choose(&inputs, &mut withdrawal_rng) {
                    selected = root
                        .edges
                        .iter()
                        .position(|e| e.action == SelfPlayAction::Finish)
                        .ok_or("Legal withdrawal absent from root")?;
                    withdrawals += 1;
                } else if root.edges[selected].action == SelfPlayAction::Finish {
                    let alternatives = root
                        .edges
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| e.action != SelfPlayAction::Finish);
                    let total: usize = alternatives.clone().map(|(_, e)| e.visits).sum();
                    let mut draw = if explore && total > 0 {
                        Some((rng.uniform() * total as f64) as usize)
                    } else {
                        None
                    };
                    selected = alternatives
                        .clone()
                        .find_map(|(i, e)| {
                            let n = draw.as_mut()?;
                            if *n < e.visits {
                                Some(i)
                            } else {
                                *n -= e.visits;
                                None
                            }
                        })
                        .or_else(|| {
                            alternatives
                                .max_by(|(_, a), (_, b)| a.compare(b))
                                .map(|(i, _)| i)
                        })
                        .ok_or("Missing legal continuation")?;
                }
            }
            let mut rescued = false;
            if let Some(t) = teacher.as_ref().filter(|t| t.avoid_repetition)
                && !scripted
                && (side == SelfPlaySide::Defence || withdrawal.is_none())
            {
                if let Some(index) = repetitions.choose(&root, selected, side, &history) {
                    selected = index;
                } else if let Some(index) = repetitions.probe(
                    &root,
                    &position,
                    side,
                    &raid_search_context(&config, &mut history, value),
                    t.repetition_probes,
                    full,
                )? {
                    selected = index;
                    rescued = true;
                }
            }
            if record {
                let board = SelfPlayPolicyPosition::new(&position, side);
                let features = PolicyInputContext::new(&policy.format, &config, &board);
                let zero = root.edges.iter().filter(|e| e.visits == 0).count();
                let inclusion = (16. / zero.max(1) as f64).min(1.);
                let mut actions = Vec::new();
                let mut finish_index = None;
                for edge in &root.edges {
                    if edge.visits > 0 || sampling.uniform() < inclusion {
                        if edge.action == SelfPlayAction::Finish {
                            finish_index = Some(actions.len());
                        }
                        actions.push(
                            features
                                .with_features(&board, edge.action, |x| json!([edge.visits, x])),
                        );
                    }
                }
                let mut sample = json!({"ply": plies, "side": side, "actions": actions, "zero_inclusion": inclusion,
                    "finish_index": finish_index,
                    "value": self_play_reply_value_inputs(&position, side, value)});
                if objectives {
                    sample["objective"] = json!(raid_objective_inputs(&config, &position, side));
                }
                if rescued {
                    sample["repetition_rescue"] = json!(true);
                }
                samples.push(sample);
            }
            self_play_apply(&config, &mut position, side, root.edges[selected].action)?;
            position.visuals.clear();
            position.log.clear();
            side = side.other();
            plies += 1;
        };
        let mut row = json!({"raid": raid, "plies": plies, "termination": stop.map_or("cleanup", RaidStop::label),
            "payout": raid_official_payout(&config, &position), "samples": samples});
        if let Some(t) = teacher {
            row["teacher"] = json!({"depth": depth, "prioritize_win": t.prioritize_win,
                "prefix_commands": t.rule_prefix.len(), "deep_policy": true, "search": stats,
                "widening_divisor": t.widening_divisor, "avoid_repetition": t.avoid_repetition,
                "repetition_probes": t.repetition_probes, "repetitions": repetitions});
            if cleanup || objectives {
                row["teacher"]["strategic_cleanup"] = json!(cleanup);
                row["teacher"]["objective_inputs"] = json!(objectives);
            }
        }
        let scheduled_plies = if let Some(strategy) = opponent {
            row["opponent"] = json!({"strategy":strategy.label(), "overrides":overrides,
                "quiet_exits":repeated_exits, "visits":opponent_visits, "plies":plies.div_ceil(2)});
            plies / 2
        } else {
            plies
        };
        if let Some(fast) = fast_budget {
            row["search_schedule"] = json!({
                "full": budget, "fast": fast, "full_plies": full_plies, "fast_plies": scheduled_plies - full_plies,
            });
        }
        if stop.is_none() || (continue_stalled && stop != Some(RaidStop::Terminal)) {
            // Restart the search history only. Keep the actual board, side
            // and ply. Never substitute an available reward for a settlement.
            let game = RaidGame {
                board: position,
                side,
                plies,
                history: BTreeMap::new(),
                memory: RaidPlanMemory::default(),
            };
            let runner = RaidMatch {
                attack_export: Default::default(),
                config: &config,
                value,
                policy,
                budget: budget.min(24),
                limit: star_continuation_limit(plies, limit, stop.is_none(), continue_stalled),
                pilots: [
                    RaidPilot::StrategicAttack(
                        value,
                        policy,
                        budget.min(24),
                        RaidAttackStrategy::Headquarters,
                    ),
                    RaidPilot::Search,
                ],
                measure_defence: false,
                force_defence: Vec::new(),
                opening_probe: false,
            };
            let end = runner.play_resumed(
                game,
                RaidResume::default(),
                RaidObservers {
                    repetition_challenges: 2,
                    ..Default::default()
                },
            )?;
            row["continuation"] = json!({"termination": end.termination, "plies": end.plies,
                "payout": end.payout, "repetition_challenges": end.repetition_challenges});
        }
        if withdrawal.is_some() {
            row["withdrawal_decisions"] = json!(withdrawal_decisions);
            row["withdrawals"] = json!(withdrawals);
        }
        serde_json::to_writer(&mut output, &row).map_err(|e| e.to_string())?;
        writeln!(output).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Compare frozen defences from archived deployments against one shared attacker.
pub fn evaluate_raid_starts(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    defenders: &[LabSelfPlayValue],
    simulations: usize,
) -> Result<(), String> {
    if defenders.is_empty() {
        return Err("Provide a positive search budget and at least one candidate defender".into());
    }
    let arms = std::iter::once(models.0)
        .chain(defenders)
        .map(|value| (value, None));
    evaluate_archive_raids(scene, source, output, models, simulations, arms)
}

/// Compare defence search budgets with shared weights and a fixed-budget attacker.
pub fn compare_raid_depths(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    attack_budget: usize,
    defence_budgets: &[usize],
) -> Result<(), String> {
    if defence_budgets.len() < 2 || defence_budgets.contains(&0) {
        return Err("Provide at least two positive defence search budgets".into());
    }
    let arms = defence_budgets.iter().map(|&depth| (models.0, Some(depth)));
    evaluate_archive_raids(scene, source, output, models, attack_budget, arms)
}

fn evaluate_archive_raids<'a>(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    simulations: usize,
    arms: impl Iterator<Item = (&'a LabSelfPlayValue, Option<usize>)> + Clone,
) -> Result<(), String> {
    if simulations == 0 {
        return Err("Provide a positive attack search budget".into());
    }
    let mut config = raid_experiment_config(scene)?;
    let io_error = |error: std::io::Error| error.to_string();
    let side = SelfPlaySide::Attack;
    for line in source.lines() {
        let LabRaidStart {
            raid,
            mission,
            mut position,
        } = serde_json::from_str(&line.map_err(io_error)?).map_err(|error| error.to_string())?;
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
        let mut history = BTreeMap::from([(self_play_position(&position, side), 1)]);
        let (action, _) = self_play_model_choice(
            &config,
            &position,
            side,
            &mut history,
            models.1,
            models.0,
            simulations,
        )?;
        self_play_apply(&config, &mut position, side, action)?;
        position.visuals.clear();
        position.log.clear();
        let results = arms
            .clone()
            .map(|(defender, depth)| {
                let mut defence_depth = depth.map(|simulations| RaidContinuation {
                    simulations,
                    planning_us: Vec::new(),
                    defence_policy: None,
                    ply_limit: SELF_PLAY_PLY_LIMIT,
                });
                let result = self_play_continue_fork_with_depth(
                    &config,
                    position.clone(),
                    &history,
                    SelfPlayFork {
                        action,
                        side,
                        ply: 0,
                        simulations,
                        force_reply: false,
                        defender: Some(defender),
                    },
                    models,
                    true,
                    defence_depth.as_mut(),
                )
                .map_err(|error| format!("Raid {raid}: {error}"))?;
                let mut score = json!({
                    "payout": result["payout"], "available_payout": result["available_payout"],
                    "stars": result["stars"], "honor": result["honor"],
                    "termination": result["termination"], "plies": result["continuation_plies"],
                });
                if let Some(depth) = defence_depth {
                    score["defence_simulations"] = json!(depth.simulations);
                    score["defence_planning_us"] = json!(depth.planning_us);
                }
                Ok(score)
            })
            .collect::<Result<Vec<_>, String>>()?;
        writeln!(output, "{}", json!({ "raid": raid, "results": results })).map_err(io_error)?;
    }
    output.flush().map_err(io_error)
}

#[derive(Deserialize)]
struct LabRaidTurn {
    raid: usize,
    step: usize,
    base: usize,
    validation: bool,
    mission: Mission,
    position: Battle,
    command: crate::mission::Command,
    observed: Vec<(String, i32, i32, i32)>,
    defence_fork: Option<[SelfPlayAction; 2]>,
    #[serde(default)]
    verify_actions: Vec<SelfPlayAction>,
}

fn archive_action_parity(
    config: &Config,
    position: &Battle,
    command: &crate::mission::Command,
    observed: &[(String, i32, i32, i32)],
) -> Result<Value, String> {
    use crate::mission::Command;
    let target = match command {
        Command::Attack(_, target)
        | Command::AttackAll(target)
        | Command::AttackFrom(_, target, _) => Some(
            position
                .index(target)
                .ok_or("Archived attack target is missing")?,
        ),
        _ => None,
    };
    let mut projected = position.clone();
    if !replay_archive_attack(config, &mut projected, command)? {
        return Ok(json!({"accepted": false}));
    }
    let same =
        |other: &Battle| {
            projected.units.iter().zip(&other.units).all(|(a, b)| {
                a.uid == b.uid && a.hp == b.hp && a.cell() == b.cell() && a.own == b.own
            }) && projected.units.len() == other.units.len()
                && projected.result == other.result
                && projected.maneuver == other.maneuver
                && projected.maneuver_queue == other.maneuver_queue
        };
    let mut available = false;
    let mut equivalent = None;
    let include_movement = matches!(command, Command::Move(..) | Command::Skip);
    for edge in
        self_play_action_candidates(config, position, SelfPlaySide::Attack, include_movement)
    {
        let matches = match (command, edge.action) {
            (
                _,
                SelfPlayAction::Shot { target: t, .. } | SelfPlayAction::Charge { target: t, .. },
            ) => Some(t) == target,
            (Command::Skip, SelfPlayAction::Hold) => true,
            (Command::FinishPvp, SelfPlayAction::Finish) => true,
            (
                Command::Move(uid, cell),
                SelfPlayAction::Move {
                    actor,
                    cell: destination,
                },
            ) => position.units[actor].uid == *uid && cell.map(|n| n + OFFSET) == destination,
            _ => false,
        };
        if matches {
            available = true;
            let mut candidate = position.clone();
            if self_play_attacker_command(config, &mut candidate, edge.action)? && same(&candidate)
            {
                equivalent = Some(edge.action);
                break;
            }
        }
    }
    let matches_recording = |battle: &Battle| {
        battle.units.len() == observed.len()
            && battle
                .units
                .iter()
                .zip(observed)
                .all(|(u, (uid, x, y, hp))| {
                    u.uid == *uid && u.cell() == [*x, *y] && u.hp.max(0) == (*hp).max(0)
                })
    };
    let mut native_config = config.clone();
    native_config.lab_split_turns = false;
    native_config.lab_rollout = false;
    let mut native = position.clone();
    let native_match =
        replay_archive_attack(&native_config, &mut native, command)? && matches_recording(&native);
    if self_play_terminal(&projected).is_none() && projected.maneuvering().is_none() {
        let mut planner = SelfPlayPlanner {
            known: position.pvp.as_ref().unwrap().attackers.clone(),
            ..Default::default()
        };
        planner.observe(&projected);
        planner.play(config, &mut projected, SelfPlaySide::Defence, None)?;
    }
    Ok(
        json!({"accepted": true, "available": available, "equivalent": equivalent,
        "native_match": native_match, "split_match": matches_recording(&projected),
        "native_payout": raid_official_payout(&native_config, &native),
        "split_payout": raid_official_payout(config, &projected),
        "native_score_stars": native.pvp_score().map(|score| score.stars),
        "split_score_stars": projected.pvp_score().map(|score| score.stars)}),
    )
}

fn replay_archive_attack(
    config: &Config,
    board: &mut Battle,
    command: &crate::mission::Command,
) -> Result<bool, String> {
    use crate::mission::Command;
    let index = |uid: &str| board.index(uid).ok_or("Archived unit is missing");
    match command {
        Command::Attack(uid, target) => board.player_attack(config, index(uid)?, index(target)?),
        Command::AttackAll(target) => board.player_attack_all(config, index(target)?),
        Command::AttackFrom(uid, target, cell) => {
            board.player_attack_at(config, index(uid)?, index(target)?, *cell)
        }
        Command::Move(uid, cell) => board.player_move(config, index(uid)?, *cell),
        Command::Skip => board.skip(config),
        Command::FinishPvp => board.finish_pvp(),
        Command::Surrender => board.surrender(),
        _ => Err("Expected an archived combat command".into()),
    }
}

fn archived_attack_training_position(
    config: &Config,
    position: &Battle,
    command: &crate::mission::Command,
    wide: bool,
    groups: bool,
) -> Result<Value, String> {
    use crate::mission::Command;
    let side = SelfPlaySide::Attack;
    let target_uid = match command {
        Command::Attack(_, target)
        | Command::AttackAll(target)
        | Command::AttackFrom(_, target, _) => Some(target),
        _ => None,
    };
    let mut after = position.clone();
    if !replay_archive_attack(config, &mut after, command)? {
        return Ok(json!({"status": "rejected"}));
    }
    let state = self_play_position(&after, side);
    let mut root = SelfPlayNode::default();
    root.expand(config, position, side);
    let mut members = if wide {
        archived_attack_wide_shortlist(&root.edges)
    } else {
        archived_attack_shortlist(&root.edges)
    };
    let mut accepted = Vec::new();
    for (i, edge) in root.edges.iter().enumerate() {
        let possible = match edge.action {
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
                target_uid.is_some_and(|uid| *uid == position.units[target].uid)
            }
            SelfPlayAction::Move { actor, cell } => matches!(command, Command::Move(uid, target)
                if *uid == position.units[actor].uid && target.map(|p| p + OFFSET) == cell),
            SelfPlayAction::Hold => matches!(command, Command::Skip),
            SelfPlayAction::Finish => matches!(command, Command::FinishPvp),
        };
        if possible {
            let mut projected = position.clone();
            // A replay contains each free move separately. Compare the raw
            // command and its resulting queue, not the simulated full ply.
            if self_play_attacker_command(config, &mut projected, edge.action)?
                && projected.result == after.result
                && projected.maneuver == after.maneuver
                && projected.maneuver_queue == after.maneuver_queue
                && self_play_position(&projected, side) == state
            {
                accepted.push(i);
            }
        }
    }
    if accepted.is_empty() {
        return Ok(json!({"status": "no_equivalent"}));
    }
    let shortlist = members.len();
    if !members.iter().any(|i| accepted.contains(i)) {
        members.push(accepted[0]);
    }
    let board = SelfPlayPolicyPosition::new(position, side);
    let context = ArchivedAttackContext::new(&board);
    let inputs: Vec<_> = members
        .iter()
        .map(|&i| context.features(&board, root.edges[i].action).to_vec())
        .collect();
    let equivalent: Vec<_> = members
        .iter()
        .enumerate()
        .filter_map(|(i, original)| accepted.contains(original).then_some(i))
        .collect();
    let mut result = json!({"status": "labelled", "inputs": inputs, "equivalent": equivalent,
        "shortlist": shortlist, "legal_actions": root.edges.len()});
    if groups {
        let mut volleys = BTreeMap::new();
        // Selecting another IFV can reverse the order of free steps. Derive
        // the classes from legal actions, independently of the recorded one.
        let multi = position.vehicle_skills
            && position
                .units
                .iter()
                .filter(|u| u.own && u.hp > 0 && crate::balance::hyena(u.id))
                .nth(1)
                .is_some();
        let mut classes = Vec::with_capacity(members.len());
        for (index, &edge) in members.iter().enumerate() {
            let action = root.edges[edge].action;
            let class = if let SelfPlayAction::Shot { target, .. } = action {
                let mut order = None;
                if multi && (position.maneuver_after_shot || position.units[target].kind == "unit")
                {
                    let mut trial = position.clone();
                    if !self_play_attacker_command(config, &mut trial, action)? {
                        return Err("Invalid candidate in archived volley".into());
                    }
                    order = Some((trial.maneuver, trial.maneuver_queue));
                }
                *volleys.entry((target, order)).or_insert(index)
            } else {
                index
            };
            classes.push(class);
        }
        result["groups"] = json!(classes);
    }
    Ok(result)
}

fn archive_defence_alternative(
    config: &Config,
    position: &Battle,
    root: &SelfPlayNode,
    [first, deeper]: [SelfPlayAction; 2],
    planner: &mut SelfPlayPlanner,
) -> Result<Option<SelfPlayAction>, String> {
    let side = SelfPlaySide::Defence;
    let best = |attack| {
        root.edges
            .iter()
            .filter(|edge| {
                let comparable = if attack {
                    matches!(
                        edge.action,
                        SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                    )
                } else {
                    matches!(edge.action, SelfPlayAction::Move { .. })
                };
                edge.action != first && edge.visits >= 2 && comparable
            })
            .max_by(|a, b| a.compare(b))
            .map(|edge| edge.action)
    };
    let rules = planner.play(config, &mut position.clone(), side, None)?;
    let raiders = position.own();
    let grade = |action| {
        let mut after = position.clone();
        self_play_apply(config, &mut after, side, action)?;
        let reply = self_play_attack_reply(config, &after, false)?;
        Ok::<_, String>((
            !reply.attacker_wins,
            std::cmp::Reverse(reply.lost_guards.len()),
            -reply.headquarters_damage,
            -reply.guard_damage,
            raiders.iter().filter(|&&i| after.units[i].hp <= 0).count(),
            raiders
                .iter()
                .map(|&i| position.units[i].hp - after.units[i].hp.max(0))
                .sum::<i32>(),
        ))
    };
    let original = grade(first)?;
    let mut seen = vec![first];
    let mut alternative = None;
    for action in [Some(deeper), Some(rules), best(true), best(false)]
        .into_iter()
        .flatten()
    {
        if seen.contains(&action) || !root.edges.iter().any(|edge| edge.action == action) {
            continue;
        }
        seen.push(action);
        let effect = grade(action)?;
        if effect != original && alternative.as_ref().is_none_or(|(best, _)| effect > *best) {
            alternative = Some((effect, action));
        }
    }
    Ok(alternative.map(|(_, action)| action))
}

fn archive_defence_plans(
    position: &Battle,
    ply: usize,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    alternate_attacker: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    search: &mut SelfPlaySearch<'_>,
    planner: &mut SelfPlayPlanner,
) -> Result<Value, String> {
    let config = search.config;
    let side = SelfPlaySide::Defence;
    let (root, [baseline, deep]) =
        self_play_pvp_budget_choices(position, side, [96, 512], models, search)?;
    let rules = planner.play(config, &mut position.clone(), side, None)?;
    let mut plans = Vec::new();
    let mut push = |source, action| {
        if let Some(action) = action
            && !plans.iter().any(|&(_, existing)| existing == action)
            && root.edges.iter().any(|edge| edge.action == action)
        {
            plans.push((source, action));
        }
    };
    push("baseline", Some(baseline));
    push("deep", Some(deep));
    push("rules", Some(rules));
    let ranked = |is_attack| {
        root.edges
            .iter()
            .filter(|edge| {
                edge.action != baseline
                    && if is_attack {
                        matches!(
                            edge.action,
                            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                        )
                    } else {
                        matches!(edge.action, SelfPlayAction::Move { .. })
                    }
            })
            .max_by(|a, b| a.compare(b).then_with(|| a.prior.total_cmp(&b.prior)))
            .map(|edge| edge.action)
    };
    push("attack", ranked(true));
    push("move", ranked(false));

    let mut branches = Vec::new();
    for (source, action) in plans {
        let mut after = position.clone();
        self_play_apply(config, &mut after, side, action)?;
        let mut scores = Vec::new();
        for (attacker, simulations) in [(models, 64), (alternate_attacker, 96)] {
            let mut continuation = RaidContinuation {
                simulations: 64,
                planning_us: Vec::new(),
                defence_policy: Some(models.1),
                ply_limit: ply.saturating_add(241),
            };
            let outcome = self_play_continue_fork_with_depth(
                config,
                after.clone(),
                search.history,
                SelfPlayFork {
                    action,
                    side,
                    ply,
                    simulations,
                    force_reply: false,
                    defender: Some(models.0),
                },
                attacker,
                true,
                Some(&mut continuation),
            )?;
            scores.push(json!({
                "payout": outcome["payout"], "available_payout": outcome["available_payout"],
                "stars": outcome["stars"], "honor": outcome["honor"],
                "termination": outcome["termination"], "plies": outcome["continuation_plies"],
            }));
        }
        let clear_win = source == "baseline"
            && scores
                .iter()
                .all(|score| score["stars"] == 0 && score["termination"] == "terminal");
        branches.push(json!({ "source": source, "action": action, "outcomes": scores }));
        if clear_win {
            break;
        }
    }
    Ok(json!(branches))
}

fn archive_defence_reply_audit(
    config: &Config,
    position: &Battle,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    history: &mut BTreeMap<SelfPlayPosition, u8>,
    planner: &mut SelfPlayPlanner,
) -> Result<Value, String> {
    let side = SelfPlaySide::Defence;
    let mut rng = SelfPlayRng(0);
    let (mut root, _) = self_play_root(
        config,
        position,
        side,
        Default::default(),
        Some(models.1),
        false,
        &mut rng,
    );
    let selected = raid_search_root(config, position, side, &mut root, history, models.0, 96)?;
    let choice = root.edges[selected].action;
    let mut searched = position.clone();
    self_play_apply(config, &mut searched, side, choice)?;
    let mut rules = position.clone();
    let rules_action = planner.play(config, &mut rules, side, None)?;
    let describe = |after: &Battle, action: SelfPlayAction| -> Result<Value, String> {
        let reply = self_play_attack_reply(config, after, false)?;
        let raiders = position.own();
        let killed = raiders.iter().filter(|&&i| after.units[i].hp <= 0).count();
        let damage: i32 = raiders
            .iter()
            .map(|&i| (position.units[i].hp - after.units[i].hp.max(0)).max(0))
            .sum();
        Ok(json!({
            "action": action, "reply": reply, "raiders_killed": killed, "raider_hp_lost": damage,
            "visits": root.edges.iter().find(|e| e.action == action).map(|e| e.visits),
            "terminal_payout": raid_official_payout(config, after),
            "available_payout": raid_available_payout(config, after, SelfPlaySide::Attack),
        }))
    };
    Ok(json!({
        "search": describe(&searched, choice)?,
        "rules": describe(&rules, rules_action)?,
        "legal_actions": root.edges.len(),
        "visited_actions": root.edges.iter().filter(|e| e.visits > 0).count(),
    }))
}

#[derive(Serialize)]
struct RaidDefenceResponse {
    action: SelfPlayAction,
    reply: SelfPlayImmediateReply,
    kills: usize,
    damage: i32,
}

impl RaidDefenceResponse {
    fn check(config: &Config, board: &Battle, action: SelfPlayAction) -> Result<Self, String> {
        let mut next = board.clone();
        self_play_apply(config, &mut next, SelfPlaySide::Defence, action)?;
        let raiders = board.own();
        Ok(Self {
            action,
            reply: self_play_attack_reply(config, &next, false)?,
            kills: raiders.iter().filter(|&&i| next.units[i].hp <= 0).count(),
            damage: raiders
                .iter()
                .map(|&i| (board.units[i].hp - next.units[i].hp.max(0)).max(0))
                .sum(),
        })
    }

    fn rank(&self) -> (bool, std::cmp::Reverse<usize>, i32, usize, i32, i32) {
        (
            !self.reply.attacker_wins,
            std::cmp::Reverse(self.reply.lost_guards.len()),
            -self.reply.headquarters_damage,
            self.kills,
            self.damage,
            -self.reply.guard_damage,
        )
    }

    fn avoids_loss(&self, before: &Self) -> bool {
        ((!self.reply.attacker_wins && before.reply.attacker_wins)
            || self.reply.lost_guards.len() < before.reply.lost_guards.len())
            && (!self.reply.attacker_wins || before.reply.attacker_wins)
            && self.reply.headquarters_damage <= before.reply.headquarters_damage
            && self.reply.lost_guards.len() <= before.reply.lost_guards.len()
            && (self.kills, self.damage) >= (before.kills, before.damage)
    }
}

#[derive(Serialize)]
struct VerifiedRaidMove {
    response: RaidDefenceResponse,
    offers_headquarters: bool,
}

impl VerifiedRaidMove {
    fn check(config: &Config, board: &Battle, action: SelfPlayAction) -> Result<Self, String> {
        let response = RaidDefenceResponse::check(config, board, action)?;
        let mut after = board.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Defence, action)?;
        let offers_headquarters =
            match lab_headquarters(board).filter(|hq| hq.hp > 0 && !hq.damaged) {
                Some(hq) => {
                    let i = board.index(&hq.uid).ok_or("Missing headquarters")?;
                    hq_can_fall(config, &after, i, 1, &mut 2048)?
                }
                None => false,
            };
        Ok(Self {
            response,
            offers_headquarters,
        })
    }

    fn exposed(&self) -> bool {
        self.offers_headquarters || self.response.reply.costs_guard()
    }

    fn improvement(&self, before: &Self) -> Option<&'static str> {
        let a = &self.response;
        let b = &before.response;
        if !a.reply.attacker_wins && b.reply.attacker_wins {
            return Some("forced_payout");
        }
        if a.reply.attacker_wins
            || (self.offers_headquarters && !before.offers_headquarters)
            || a.reply.lost_guards.len() > b.reply.lost_guards.len()
            || (a.kills, a.damage) < (b.kills, b.damage)
        {
            return None;
        }
        if !self.offers_headquarters && before.offers_headquarters {
            Some("headquarters")
        } else if a.reply.lost_guards.len() < b.reply.lost_guards.len()
            && a.reply.headquarters_damage <= b.reply.headquarters_damage
        {
            Some("guard")
        } else {
            None
        }
    }
}

fn archive_verified_replies(
    config: &Config,
    board: &Battle,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    challenger: Option<(&LabSelfPlayValue, &LabSelfPlayPolicy)>,
    history: &mut BTreeMap<SelfPlayPosition, u8>,
    planner: &mut SelfPlayPlanner,
) -> Result<Value, String> {
    let side = SelfPlaySide::Defence;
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
    let selected = raid_search_root(config, board, side, &mut root, history, models.0, 96)?;
    let first = VerifiedRaidMove::check(config, board, root.edges[selected].action)?;
    if let Some((value, policy)) = challenger {
        let (mut other, _) = self_play_root(
            config,
            board,
            side,
            Default::default(),
            Some(policy),
            false,
            &mut rng,
        );
        let choice = raid_search_root(config, board, side, &mut other, history, value, 96)?;
        let action = other.edges[choice].action;
        if first.response.action == action {
            return Ok(json!({"status": "same_move", "reference": first}));
        }
        let second = VerifiedRaidMove::check(config, board, action)?;
        return Ok(json!({
            "status": "compared", "better": second.improvement(&first),
            "worse": first.improvement(&second), "reference": first, "candidate": second,
        }));
    }
    if !first.exposed() {
        return Ok(json!({"status": "no_immediate_loss", "reference": first}));
    }

    let deep = raid_search_continue(
        config,
        board,
        side,
        &mut root,
        history,
        (models.0, None),
        416,
    )?;
    let rules = planner.play(config, &mut board.clone(), side, None)?;
    let mut ranked: Vec<_> = root.edges.iter().collect();
    ranked.sort_by(|a, b| b.compare(a).then_with(|| b.prior.total_cmp(&a.prior)));
    let shot = |edge: &&SelfPlayEdge| {
        matches!(
            edge.action,
            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
        )
    };
    let escape = |edge: &&SelfPlayEdge| {
        matches!(edge.action, SelfPlayAction::Move { actor, .. }
        if first.response.reply.lost_guards.contains(&actor))
    };
    let options = [root.edges[deep].action, rules]
        .into_iter()
        .chain(
            ranked
                .iter()
                .copied()
                .filter(shot)
                .take(3)
                .map(|e| e.action),
        )
        .chain(
            ranked
                .iter()
                .copied()
                .filter(escape)
                .take(5)
                .map(|e| e.action),
        )
        .chain(
            ranked
                .iter()
                .filter(|e| matches!(e.action, SelfPlayAction::Move { .. }))
                .take(3)
                .map(|e| e.action),
        );
    let mut seen = vec![first.response.action];
    let mut preferred = None;
    for action in options {
        if seen.contains(&action) || !root.edges.iter().any(|edge| edge.action == action) {
            continue;
        }
        seen.push(action);
        let checked = VerifiedRaidMove::check(config, board, action)?;
        if let Some(reason) = checked.improvement(&first)
            && preferred
                .as_ref()
                .is_none_or(|(best, _): &(VerifiedRaidMove, &str)| {
                    (!checked.offers_headquarters, checked.response.rank())
                        > (!best.offers_headquarters, best.response.rank())
                })
        {
            preferred = Some((checked, reason));
        }
    }
    let Some((second, reason)) = preferred else {
        return Ok(
            json!({"status": "no_verified_alternative", "reference": first, "tried": seen.len()}),
        );
    };
    let position = SelfPlayPolicyPosition::new(board, side);
    let context = PolicyInputContext::new(&models.1.format, config, &position);
    let features = |action| context.with_features(&position, action, <[f32]>::to_vec);
    Ok(json!({
        "status": "verified", "reason": reason, "tried": seen.len(),
        "preferred": features(second.response.action),
        "rejected": features(first.response.action),
        "reference": first, "candidate": second,
    }))
}

fn archive_outcome_teacher(
    config: &Config,
    mut game: RaidGame,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    opponent: &LabSelfPlayPolicy,
    fast: bool,
) -> Result<Value, String> {
    let board = &game.board;
    let side = game.side;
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
        &mut game.history,
        models.0,
        96,
    )?;
    let deep = raid_search_continue(
        config,
        board,
        side,
        &mut root,
        &mut game.history,
        (models.0, None),
        416,
    )?;
    let options = raid_defence_options(
        config,
        board,
        &root.edges,
        baseline,
        &mut game.memory,
        false,
    )?;
    let counterattack = root
        .edges
        .iter()
        .enumerate()
        .filter(|(index, edge)| {
            *index != baseline
                && matches!(
                    edge.action,
                    SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                )
        })
        .max_by(|(_, a), (_, b)| a.compare(b).then_with(|| a.prior.total_cmp(&b.prior)))
        .map(|(index, _)| index);
    let intercept = raid_intercept(board, &root.edges, None).map(|option| option.edge);
    let proposed = [
        (Some(baseline), "baseline"),
        (counterattack, "counterattack"),
        (intercept, "intercept"),
        (Some(deep), "deep"),
    ]
    .into_iter()
    .chain(options.iter().map(|option| (Some(option.edge), "garrison")));
    let position = SelfPlayPolicyPosition::new(board, side);
    let context = PolicyInputContext::new(&models.1.format, config, &position);
    let mut branches = Vec::new();
    let mut seen = Vec::new();
    for (index, source) in proposed.filter_map(|(index, source)| index.map(|i| (i, source))) {
        let action = root.edges[index].action;
        if seen.contains(&action) {
            continue;
        }
        seen.push(action);
        let features = context.with_features(&position, action, <[f32]>::to_vec);
        let attackers = if fast {
            [
                RaidPilot::GreedyRoutes,
                RaidPilot::GreedyArchivedAttack(opponent),
            ]
        } else {
            [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)]
        };
        let outcomes = attackers
            .into_iter()
            .map(|pilot| {
                let result = archive_defence_branch(config, &game, models, pilot, action, fast)?;
                Ok((pilot.label(), result))
            })
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        branches.push(
            json!({"source": source, "action": action, "features": features, "games": outcomes}),
        );
        if branches.len() == 4 {
            break;
        }
    }
    Ok(json!(branches))
}

fn archive_defence_branch(
    config: &Config,
    game: &RaidGame,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    attacker: RaidPilot<'_>,
    action: SelfPlayAction,
    fast: bool,
) -> Result<RaidGameResult, String> {
    let runner = RaidMatch {
        attack_export: Default::default(),
        config,
        value: models.0,
        policy: models.1,
        budget: 96,
        limit: game.plies + 480,
        pilots: [
            attacker,
            if fast {
                RaidPilot::Garrison
            } else {
                RaidPilot::Search
            },
        ],
        measure_defence: false,
        force_defence: Vec::new(),
        opening_probe: false,
    };
    let mut branch = game.clone();
    branch.apply(config, action)?;
    runner.play(branch, None)
}

fn archive_tactical_outcomes(
    config: &Config,
    mut game: RaidGame,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    opponent: &LabSelfPlayPolicy,
    alternate: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    pressure: bool,
) -> Result<RaidContinuationStats, String> {
    let mut rng = SelfPlayRng(0);
    let (mut root, _) = self_play_root(
        config,
        &game.board,
        game.side,
        Default::default(),
        Some(models.1),
        false,
        &mut rng,
    );
    let baseline = raid_search_root(
        config,
        &game.board,
        game.side,
        &mut root,
        &mut game.history,
        models.0,
        96,
    )?;
    let mut course = None;
    let choice = raid_plan_choice(
        config,
        models.0,
        &game,
        &root.edges,
        baseline,
        &mut course,
        RaidPlanOptions {
            mode: RaidPlanSearchMode::Siege { shortlist: false },
            extra_course: None,
            search_attacker_reply: None,
            outcome_ranker: None,
            trace: None,
        },
    )?
    .edge;
    let mut alternatives = raid_late_teacher_options(config, &game.board, &root.edges, choice)?;
    if let Some(index) = raid_late_payout_option(
        config,
        &game,
        &root.edges,
        [choice, baseline],
        course,
        &alternatives,
    )? {
        alternatives.push(index);
    }
    if pressure
        && let Some(index) =
            raid_building_pressure_option(config, &game, &root.edges, choice, &alternatives)?
    {
        alternatives.push(index);
    }

    let alternate = RaidPilot::Reference(alternate.0, alternate.1);
    let runner = RaidMatch {
        attack_export: Default::default(),
        config,
        value: models.0,
        policy: models.1,
        budget: 96,
        limit: game.plies + 480,
        pilots: [alternate, RaidPilot::SiegePlanSearch { shortlist: false }],
        measure_defence: false,
        force_defence: Vec::new(),
        opening_probe: false,
    };
    let mut stats = RaidContinuationStats::default();
    runner.verify_continuation(
        &game,
        &root.edges,
        RaidContinuationRequest {
            chosen: choice,
            alternatives,
            opponent,
            limit: runner.limit,
            replay: RaidContinuationReplay::Matched {
                course,
                extra_attacker: Some(alternate),
                verification: RaidAttackVerification::Fixed,
                archive_veto: None,
            },
            record_tactics: true,
            minimum_improvements: 0,
        },
        &mut stats,
    )?;
    Ok(stats)
}

fn archive_plan_policy(
    config: &Config,
    mut game: RaidGame,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    mut retained: Option<DefenceCourse>,
) -> Result<Value, String> {
    let (mut root, _) = self_play_root(
        config,
        &game.board,
        game.side,
        Default::default(),
        Some(models.1),
        false,
        &mut SelfPlayRng(0),
    );
    if root.edges.len() == 1 || pvp_last_raider_kill(config, &game.board)?.is_some() {
        return Ok(Value::Null);
    }
    let initial = raid_best_edge(&root.edges, |_| true).ok_or("Missing defence action")?;
    let collect = |game: &RaidGame, edges: &[SelfPlayEdge], baseline| {
        raid_plan_policy_inputs(config, game, edges, baseline, retained, false)
    };
    let direct = collect(&game, &root.edges, initial)?;
    let early = raid_search_root(
        config,
        &game.board,
        game.side,
        &mut root,
        &mut game.history,
        models.0,
        24,
    )?;
    let at_24 = collect(&game, &root.edges, early)?;
    let middle = raid_search_continue(
        config,
        &game.board,
        game.side,
        &mut root,
        &mut game.history,
        (models.0, None),
        24,
    )?;
    let at_48 = collect(&game, &root.edges, middle)?;
    let baseline = raid_search_continue(
        config,
        &game.board,
        game.side,
        &mut root,
        &mut game.history,
        (models.0, None),
        48,
    )?;
    let teacher = raid_plan_choice(
        config,
        models.0,
        &game,
        &root.edges,
        baseline,
        &mut retained,
        RaidPlanOptions {
            mode: RaidPlanSearchMode::Siege { shortlist: false },
            extra_course: None,
            search_attacker_reply: None,
            outcome_ranker: None,
            trace: None,
        },
    )?
    .edge;
    let groups: Vec<_> = [(0, direct), (24, at_24), (48, at_48)]
        .into_iter()
        .map(|(budget, options)| {
            json!({
                "budget": budget,
                "label": options.iter().position(|&(_, index, _)| index == teacher),
                "features": options.iter().map(|(_, _, input)| input).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({
        "teacher": root.edges[teacher].action,
        "puct96": root.edges[baseline].action,
        "groups": groups,
    }))
}

fn archive_compact_plan_branch(
    config: &Config,
    game: &RaidGame,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    defender: RaidPilot<'_>,
    attack: RaidPilot<'_>,
    action: SelfPlayAction,
) -> Result<RaidGameResult, String> {
    let mut branch = game.clone();
    branch.apply(config, action)?;
    let runner = RaidMatch {
        attack_export: Default::default(),
        config,
        value: models.0,
        policy: models.1,
        budget: 96,
        limit: game.plies + 480,
        pilots: [attack, defender],
        measure_defence: false,
        force_defence: Vec::new(),
        opening_probe: false,
    };
    runner.play(branch, None)
}

fn archive_hq_override_labels(
    config: &Config,
    mut game: RaidGame,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    opponent: &LabSelfPlayPolicy,
    third: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    native: &std::sync::Arc<RaidSiegeModel>,
) -> Result<Value, String> {
    let (mut root, _) = self_play_root(
        config,
        &game.board,
        game.side,
        Default::default(),
        Some(models.1),
        false,
        &mut SelfPlayRng(0),
    );
    let baseline = raid_search_root(
        config,
        &game.board,
        game.side,
        &mut root,
        &mut game.history,
        models.0,
        24,
    )?;
    let Some(offer) = raid_hq_offer(config, &game, &root.edges, baseline, None, &native.plans)?
    else {
        return Ok(Value::Null);
    };
    let anchor = root.edges[offer.anchor.1].action;
    let proposal = root.edges[offer.proposal.1].action;
    let mut outcomes = Vec::new();
    for (name, attack) in [
        ("routes", RaidPilot::Routes),
        ("archived_attack", RaidPilot::ArchivedAttack(opponent)),
        ("independent", RaidPilot::Reference(third.0, third.1)),
    ] {
        let play = |action| {
            archive_compact_plan_branch(
                config,
                &game,
                models,
                RaidPilot::NativeDefence(Some(native)),
                attack,
                action,
            )
        };
        outcomes
            .push(json!({"attacker": name, "anchor": play(anchor)?, "proposal": play(proposal)?}));
    }
    Ok(
        json!({"inputs": offer.inputs, "anchor": anchor, "proposal": proposal, "outcomes": outcomes}),
    )
}

fn archive_headquarters_save(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    current: usize,
    known: &BTreeSet<usize>,
) -> Result<Option<usize>, String> {
    let Some(hq) = lab_headquarters(&game.board).and_then(|unit| game.board.index(&unit.uid))
    else {
        return Ok(None);
    };
    let target = &game.board.units[hq];
    let ready_damage: i32 = hq_attackers(&game.board, target)
        .iter()
        .map(|&i| game.board.units[i].damage_to(target))
        .sum();
    if 2 * ready_damage < target.hp {
        return Ok(None);
    }

    let mut fuel = 30_000;
    let mut safe = |index: usize, attacks: i32| {
        hq_proof_step(&mut fuel)?;
        let mut branch = game.clone();
        branch.apply(config, edges[index].action)?;
        hq_can_fall(config, &branch.board, hq, attacks, &mut fuel).map(|falls| !falls)
    };
    let search = (|| {
        let strikes = if !safe(current, 1)? {
            1
        } else if !safe(current, 2)? {
            2
        } else {
            return Ok(None);
        };
        let mut order: Vec<_> = (0..edges.len())
            .filter(|index| !known.contains(index))
            .collect();
        order.sort_by(|&a, &b| edges[b].prior.total_cmp(&edges[a].prior).then(a.cmp(&b)));
        for index in order {
            if safe(index, strikes)? {
                return Ok(Some(index));
            }
        }
        Ok(None)
    })();
    match search {
        Err(error) if error == HQ_PROBE_LIMIT => Ok(None),
        result => result,
    }
}

fn archive_verified_plan_policy(
    config: &Config,
    mut game: RaidGame,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    opponent: &LabSelfPlayPolicy,
    student: &LabRaidOutcomeModel,
    continuation: RaidPilot<'_>,
) -> Result<Value, String> {
    let (mut root, _) = self_play_root(
        config,
        &game.board,
        game.side,
        Default::default(),
        Some(models.1),
        false,
        &mut SelfPlayRng(0),
    );
    if root.edges.len() == 1 || pvp_last_raider_kill(config, &game.board)?.is_some() {
        return Ok(Value::Null);
    }
    let early = raid_search_root(
        config,
        &game.board,
        game.side,
        &mut root,
        &mut game.history,
        models.0,
        24,
    )?;
    let options = raid_plan_policy_inputs(
        config,
        &game,
        &root.edges,
        early,
        None,
        student.has_hq_shortlist(),
    )?;
    let incumbent = raid_plan_policy_choice(config, &game, &root.edges, early, &mut None, student)?;
    let baseline = raid_search_continue(
        config,
        &game.board,
        game.side,
        &mut root,
        &mut game.history,
        (models.0, None),
        72,
    )?;
    let teacher = raid_plan_choice(
        config,
        models.0,
        &game,
        &root.edges,
        baseline,
        &mut None,
        RaidPlanOptions {
            mode: RaidPlanSearchMode::Siege { shortlist: false },
            extra_course: None,
            search_attacker_reply: None,
            outcome_ranker: None,
            trace: None,
        },
    )?
    .edge;
    let known: Vec<_> = options
        .iter()
        .map(|(course, index, _)| (*course, *index))
        .collect();
    let perimeter = lab_headquarters(&game.board)
        .and_then(|hq| raid_perimeter_move(config, &game.board, hq, &root.edges, &known, false))
        .map(|(_, index)| index);
    let mut indices: BTreeSet<_> = options
        .iter()
        .map(|(_, index, _)| *index)
        .chain([incumbent, teacher])
        .chain(perimeter)
        .collect();
    let hq_save = if matches!(continuation, RaidPilot::NativeDefence(_)) {
        archive_headquarters_save(config, &game, &root.edges, incumbent, &indices)?
    } else {
        None
    };
    indices.extend(hq_save);
    let mut branches = BTreeMap::new();
    for index in indices {
        let action = root.edges[index].action;
        let mut legs = Vec::new();
        for attack in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
            legs.push(archive_compact_plan_branch(
                config,
                &game,
                models,
                continuation,
                attack,
                action,
            )?);
        }
        branches.insert(index, legs);
    }
    let settled = |index: usize| {
        branches[&index]
            .iter()
            .map(|leg| leg.payout.map(|p| (p.stars, p.honor)))
            .collect::<Option<Vec<_>>>()
    };
    // Keep ties with the reference and ignore any comparison without both settlements.
    let choose = |reference: usize, candidates: &[usize]| {
        let Some(payouts) = settled(reference) else {
            return reference;
        };
        candidates
            .iter()
            .copied()
            .filter_map(|index| {
                let candidate = settled(index)?;
                (candidate.iter().zip(&payouts).all(|(a, b)| a <= b) && candidate != payouts)
                    .then_some((
                        index,
                        candidate.iter().map(|p| p.0).sum::<u32>(),
                        candidate.iter().map(|p| p.1).sum::<i64>(),
                    ))
            })
            .min_by_key(|&(index, stars, honor)| (stars, honor, index))
            .map_or(reference, |(index, _, _)| index)
    };
    let available: Vec<_> = options.iter().map(|(_, index, _)| *index).collect();
    let verified = choose(teacher, &branches.keys().copied().collect::<Vec<_>>());
    let compact_target = choose(incumbent, &available);
    Ok(json!({
        "teacher": teacher, "verified_teacher": verified, "incumbent": incumbent,
        "compact_target": compact_target, "perimeter": perimeter, "headquarters_save": hq_save,
        "branches": branches.iter().map(|(&index, legs)| json!({
            "index": index, "action": root.edges[index].action, "legs": legs,
        })).collect::<Vec<_>>(),
        "group": {
            "budget": 24, "indices": available,
            "features": options.iter().map(|(_, _, input)| input).collect::<Vec<_>>(),
        },
    }))
}

fn archive_defence_coverage(
    game: &RaidGame,
    config: &Config,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    reference: Option<(&LabSelfPlayValue, &LabSelfPlayPolicy)>,
) -> Result<Value, String> {
    const BUDGET: usize = 96;
    const INITIAL_VISITS: usize = 32;
    const RESERVED_VISITS: usize = 16;
    let board = &game.board;
    let side = game.side;
    let mut history = game.history.clone();
    let mut rng = SelfPlayRng(0);
    let mut new_root = || {
        self_play_root(
            config,
            board,
            side,
            Default::default(),
            Some(models.1),
            false,
            &mut rng,
        )
        .0
    };
    let started = std::time::Instant::now();
    let mut control = new_root();
    let index = raid_search_root(
        config,
        board,
        side,
        &mut control,
        &mut history,
        models.0,
        BUDGET,
    )?;
    let control_us = started.elapsed().as_micros() as u64;
    let baseline = RaidDefenceResponse::check(config, board, control.edges[index].action)?;

    let started = std::time::Instant::now();
    let mut root = new_root();
    let mut used = INITIAL_VISITS;
    let index = raid_search_root(config, board, side, &mut root, &mut history, models.0, used)?;
    let first = RaidDefenceResponse::check(config, board, root.edges[index].action)?;
    let mut candidates = Vec::new();
    if first.reply.costs_guard() {
        let rules = game
            .memory
            .garrison
            .clone()
            .play(config, &mut board.clone(), side, None)?;
        let mut moves: Vec<_> = root
            .edges
            .iter()
            .filter(|edge| {
                matches!(edge.action, SelfPlayAction::Move { actor, .. }
                if first.reply.lost_guards.contains(&actor))
            })
            .collect();
        moves.sort_by(|a, b| b.prior.total_cmp(&a.prior));
        let shot = root
            .edges
            .iter()
            .filter(|edge| {
                matches!(
                    edge.action,
                    SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                )
            })
            .max_by(|a, b| a.prior.total_cmp(&b.prior));
        for action in std::iter::once(rules)
            .chain(moves.into_iter().take(3).map(|e| e.action))
            .chain(shot.map(|e| e.action))
        {
            if action != first.action
                && !candidates
                    .iter()
                    .any(|(_, checked): &(usize, RaidDefenceResponse)| checked.action == action)
                && let Some(i) = root.edges.iter().position(|edge| edge.action == action)
            {
                let checked = RaidDefenceResponse::check(config, board, action)?;
                if checked.avoids_loss(&first) {
                    candidates.push((i, checked));
                }
            }
        }
    }
    let mut search = raid_search_context(config, &mut history, models.0);
    for (i, _) in candidates.iter().take(2) {
        let additional = RESERVED_VISITS.saturating_sub(root.edges[*i].visits);
        for _ in 0..additional {
            root.visit(*i, board, side, SELF_PLAY_DEPTH, &mut search)?;
        }
        used += additional;
    }
    for _ in used..BUDGET {
        root.search(board, side, SELF_PLAY_DEPTH, &mut search)?;
    }
    assert_eq!(root.visits, BUDGET);
    let selected = root.select(false, &mut rng);
    let covered_us = started.elapsed().as_micros() as u64;
    let covered = RaidDefenceResponse::check(config, board, root.edges[selected].action)?;
    let oracle = candidates
        .iter()
        .map(|(_, response)| response)
        .filter(|response| response.avoids_loss(&baseline))
        .max_by_key(|response| response.rank());
    let mut continuations = serde_json::Map::new();
    // Both branches use the same controller after the tested defensive action.
    // Skip identical actions since the continuation is deterministic.
    if let Some((value, policy)) = reference
        && (covered.action != baseline.action || oracle.is_some())
    {
        let mut results = Vec::new();
        for (role, response) in [
            ("baseline", Some(&baseline)),
            ("covered", Some(&covered)),
            ("oracle", oracle),
        ] {
            let Some(response) = response else { continue };
            let outcome = if let Some((_, outcome)) = results
                .iter()
                .find(|(action, _)| *action == response.action)
            {
                Value::clone(outcome)
            } else {
                let mut branch = game.clone();
                branch.apply(config, response.action)?;
                let mut fights = serde_json::Map::new();
                for (name, attacker) in [
                    ("routes", RaidPilot::Routes),
                    ("gen001", RaidPilot::Reference(value, policy)),
                ] {
                    let duel = RaidMatch {
                        attack_export: Default::default(),
                        config,
                        value: models.0,
                        policy: models.1,
                        budget: BUDGET,
                        limit: game.plies + 241,
                        pilots: [attacker, RaidPilot::Search],
                        measure_defence: false,
                        force_defence: Vec::new(),
                        opening_probe: false,
                    };
                    fights.insert(name.into(), json!(duel.play(branch.clone(), None)?));
                }
                let outcome = Value::Object(fights);
                results.push((response.action, outcome.clone()));
                outcome
            };
            continuations.insert(role.into(), outcome);
        }
    }
    Ok(json!({
        "baseline": baseline, "covered": covered, "oracle": oracle, "continuations": continuations,
        "baseline_visits": control.visits, "covered_visits": root.visits,
        "reserved": used - INITIAL_VISITS, "baseline_us": control_us, "covered_us": covered_us,
        "baseline_better": baseline.avoids_loss(&covered), "covered_better": covered.avoids_loss(&baseline),
    }))
}

/// Reproduce the human command with the garrison turn split off for relabelling.
pub fn export_raid_defence_labels(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    mode: LabRaidDefenceLabels<'_>,
) -> Result<(), String> {
    if let LabRaidDefenceLabels::PlanPolicyTiming(students) = mode
        && students.iter().any(|model| !model.is_plan_policy())
    {
        return Err("Defence timing needs three plan policy checkpoints".into());
    }
    if let LabRaidDefenceLabels::VerifiedOutcomes { opponent }
    | LabRaidDefenceLabels::OutcomeTeacher { opponent, .. }
    | LabRaidDefenceLabels::TacticalOutcomes { opponent, .. } = mode
        && opponent.format != ARCHIVED_ATTACK_POLICY
    {
        return Err("Verified outcomes need a policy trained on archived attacks".into());
    }
    if let LabRaidDefenceLabels::VerifiedPlanPolicy {
        opponent, student, ..
    } = mode
        && (opponent.format != ARCHIVED_ATTACK_POLICY || !student.is_plan_policy())
    {
        return Err(
            "Verified plan labels need an archived attack policy and compact plan policy".into(),
        );
    }
    if let LabRaidDefenceLabels::ConfirmPlanPolicy { student, .. } = mode
        && !student.is_plan_policy()
    {
        return Err("Confirming plan labels requires a compact plan policy".into());
    }
    if let LabRaidDefenceLabels::HeadquartersOverride {
        opponent, native, ..
    } = mode
        && (opponent.format != ARCHIVED_ATTACK_POLICY
            || native.plans.format != "warzone-raid-plan-policy-v1"
            || native.hq_override.is_some())
    {
        return Err("Headquarters override labels need an archived attack policy and the original compact defender".into());
    }
    let mut config = raid_experiment_config(scene)?;
    let io_error = |error: std::io::Error| error.to_string();
    let side = SelfPlaySide::Defence;
    let tactical_forks = matches!(
        mode,
        LabRaidDefenceLabels::TacticalForks
            | LabRaidDefenceLabels::Plans { .. }
            | LabRaidDefenceLabels::Replies
            | LabRaidDefenceLabels::VerifiedReplies { .. }
            | LabRaidDefenceLabels::VerifiedOutcomes { .. }
            | LabRaidDefenceLabels::OutcomeTeacher { .. }
            | LabRaidDefenceLabels::TacticalOutcomes { .. }
            | LabRaidDefenceLabels::PlanPolicy
            | LabRaidDefenceLabels::VerifiedPlanPolicy { .. }
            | LabRaidDefenceLabels::ConfirmPlanPolicy { .. }
            | LabRaidDefenceLabels::HeadquartersOverride { .. }
            | LabRaidDefenceLabels::PlanPolicyTiming(_)
            | LabRaidDefenceLabels::SiegeTeacher
            | LabRaidDefenceLabels::Coverage { .. }
    );
    for line in source.lines() {
        let LabRaidTurn {
            raid,
            step,
            base,
            validation,
            mission,
            mut position,
            command,
            observed,
            defence_fork,
            verify_actions,
        } = serde_json::from_str(&line.map_err(io_error)?).map_err(|error| error.to_string())?;
        if mission.mission != position.mission
            || position.phase != "battle"
            || position.pvp.is_none()
            || position.result.is_some()
            || !position.queue.is_empty()
            || position.own().is_empty()
            || position.energy < 0
        {
            return Err(format!(
                "Raid {raid}, step {step}: expected a live archived position"
            ));
        }
        config
            .missions
            .insert(position.mission.clone(), mission.into());
        if matches!(mode, LabRaidDefenceLabels::ActionParity) {
            let result = archive_action_parity(&config, &position, &command, &observed)?;
            writeln!(
                output,
                "{}",
                json!({"raid": raid, "step": step, "base": base, "result": result})
            )
            .map_err(io_error)?;
            continue;
        }
        if let LabRaidDefenceLabels::ArchivedAttack { wide, groups } = mode {
            let result =
                archived_attack_training_position(&config, &position, &command, wide, groups)?;
            writeln!(
                output,
                "{}",
                json!({"raid": raid, "step": step, "base": base, "result": result})
            )
            .map_err(io_error)?;
            continue;
        }
        let previous = self_play_position(&position, side.other());
        if tactical_forks {
            position.visuals.clear();
        }
        let mut row = json!({ "raid": raid, "step": step, "base": base, "validation": validation });
        if !replay_archive_attack(&config, &mut position, &command)? {
            row["status"] = json!("command_rejected");
        } else if position.maneuvering().is_some() {
            // The archive will supply another player command before defence.
            row["status"] = json!("pending_maneuver");
        } else if position.units.len() != observed.len()
            || !position
                .units
                .iter()
                .zip(&observed)
                .all(|(unit, (uid, x, y, hp))| {
                    unit.uid == *uid
                        && if unit.profile.is_some() {
                            unit.cell() == [*x, *y] && unit.hp.max(0) >= (*hp).max(0)
                        } else {
                            unit.hp.max(0) == (*hp).max(0)
                        }
                })
        {
            // The old reply can move its own troops and damage the attacker.
            // Its effect must be absent in the projected defender position.
            row["status"] = json!("projection_mismatch");
        } else if self_play_terminal(&position).is_some() {
            row["status"] = json!("finished_by_player");
        } else {
            let mut planner = SelfPlayPlanner::default();
            if tactical_forks {
                planner.known = position.pvp.as_ref().unwrap().attackers.clone();
                planner.observe(&position);
            }
            position.visuals.clear();
            position.log.clear();
            let ply = (2 * i64::from(position.energy) - 1) as usize;
            let mut history =
                BTreeMap::from([(previous, 1), (self_play_position(&position, side), 1)]);
            if let LabRaidDefenceLabels::HeadquartersOverride {
                opponent,
                third,
                native,
            } = mode
            {
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                row["offer"] =
                    archive_hq_override_labels(&config, game, models, opponent, third, native)?;
                row["status"] = json!(if row["offer"].is_null() {
                    "no_offer"
                } else {
                    "verified"
                });
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::ConfirmPlanPolicy {
                attacker,
                student,
                native,
            } = mode
            {
                let multiple = !verify_actions.is_empty();
                let actions = if multiple {
                    verify_actions
                } else {
                    defence_fork.ok_or("Missing plan policy fork")?.to_vec()
                };
                let legal = self_play_candidates(&config, &position, side);
                if !(2..=4).contains(&actions.len())
                    || actions
                        .iter()
                        .enumerate()
                        .any(|(i, action)| actions[..i].contains(action))
                    || !actions
                        .iter()
                        .all(|action| legal.iter().any(|edge| edge.action == *action))
                {
                    return Err(format!(
                        "Raid {raid}, step {step}: invalid plan policy fork"
                    ));
                }
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                let pilot = RaidPilot::Reference(attacker.0, attacker.1);
                let defender = native.map_or(RaidPilot::Budgeted(24, Some(student)), |model| {
                    RaidPilot::NativeDefence(Some(model))
                });
                let play = |action| {
                    archive_compact_plan_branch(&config, &game, models, defender, pilot, action)
                };
                row["status"] = json!("played");
                if multiple {
                    row["checked"] = json!(
                        actions
                            .into_iter()
                            .map(|action| {
                                Ok::<_, String>(json!({"action": action, "game": play(action)?}))
                            })
                            .collect::<Result<Vec<_>, _>>()?
                    );
                } else {
                    row["reference"] = json!(play(actions[0])?);
                    row["candidate"] = json!(play(actions[1])?);
                }
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::VerifiedPlanPolicy {
                opponent,
                student,
                native,
            } = mode
            {
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                let continuation = native.map_or(RaidPilot::Budgeted(24, Some(student)), |model| {
                    RaidPilot::NativeDefence(Some(model))
                });
                row["policy"] = archive_verified_plan_policy(
                    &config,
                    game,
                    models,
                    opponent,
                    student,
                    continuation,
                )?;
                row["status"] = json!(if row["policy"].is_null() {
                    "forced"
                } else {
                    "verified"
                });
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::PlanPolicyTiming(students) = mode {
                let mut history = history;
                // RaidMatch records the starting position before deciding.
                history.remove(&self_play_position(&position, side));
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                let mut runner = RaidMatch {
                    attack_export: Default::default(),
                    config: &config,
                    value: models.0,
                    policy: models.1,
                    budget: 96,
                    limit: ply + 1,
                    pilots: [RaidPilot::Routes, RaidPilot::Search],
                    measure_defence: true,
                    force_defence: Vec::new(),
                    opening_probe: false,
                };
                let candidates = [
                    ("rule-based", RaidPilot::Garrison),
                    ("siege", RaidPilot::SiegePlanSearch { shortlist: false }),
                    ("PUCT96", RaidPilot::Search),
                    ("PUCT24", RaidPilot::Budgeted(24, None)),
                    ("PUCT48", RaidPilot::Budgeted(48, None)),
                    ("plan0", RaidPilot::Budgeted(0, Some(students[0]))),
                    ("plan24", RaidPilot::Budgeted(24, Some(students[1]))),
                    ("plan48", RaidPilot::Budgeted(48, Some(students[2]))),
                ];
                let mut micros = BTreeMap::new();
                let rotation = (raid + step) % candidates.len();
                for (name, pilot) in candidates
                    .into_iter()
                    .cycle()
                    .skip(rotation)
                    .take(candidates.len())
                {
                    runner.pilots[1] = pilot;
                    let result = runner.play(game.clone(), None)?;
                    let [elapsed] = result.defence_micros.as_slice() else {
                        return Err("Expected exactly one timed defence action".into());
                    };
                    micros.insert(name, *elapsed);
                }
                row["status"] = json!("timed");
                row["decision_us"] = json!(micros);
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if matches!(mode, LabRaidDefenceLabels::PlanPolicy) {
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                row["policy"] = archive_plan_policy(&config, game, models, None)?;
                row["status"] = json!(if row["policy"].is_null() {
                    "forced"
                } else {
                    "labelled"
                });
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if matches!(mode, LabRaidDefenceLabels::SiegeTeacher) {
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                row["samples"] = json!(raid_siege_training_rows(&config, &game)?);
                row["status"] = json!("screened");
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::Timing { challenger } = mode {
                let mut elapsed = [Vec::new(), Vec::new()];
                let mut actions = [None, None];
                let first = (raid + step) % 2;
                for i in [first, 1 - first, 1 - first, first] {
                    let (value, policy) = [models, challenger][i];
                    let mut played = history.clone();
                    let started = std::time::Instant::now();
                    let (action, _) = self_play_model_choice(
                        &config,
                        &position,
                        side,
                        &mut played,
                        policy,
                        value,
                        96,
                    )?;
                    elapsed[i].push(started.elapsed().as_micros() as u64);
                    if actions[i]
                        .replace(action)
                        .is_some_and(|earlier| earlier != action)
                    {
                        return Err("Defence timing changed a deterministic move".into());
                    }
                }
                row["status"] = json!("timed");
                row["decision_us"] = json!(elapsed);
                row["actions"] = json!(actions);
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::Coverage { reference } = mode {
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                row["coverage"] = archive_defence_coverage(&game, &config, models, reference)?;
                row["status"] = json!("screened");
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if matches!(mode, LabRaidDefenceLabels::Headquarters) {
                row["audit"] = hq_root_audit(&config, &position, &history, models)?;
                row["status"] = json!("screened");
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if matches!(mode, LabRaidDefenceLabels::Replies) {
                row["audit"] = archive_defence_reply_audit(
                    &config,
                    &position,
                    models,
                    &mut history,
                    &mut planner,
                )?;
                row["status"] = json!("screened");
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::VerifiedReplies { challenger } = mode {
                row["result"] = archive_verified_replies(
                    &config,
                    &position,
                    models,
                    challenger,
                    &mut history,
                    &mut planner,
                )?;
                row["status"] = row["result"]["status"].clone();
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::VerifiedOutcomes { opponent } = mode {
                let [reference, candidate] = defence_fork.ok_or("Missing verified defence fork")?;
                let legal = self_play_candidates(&config, &position, side);
                if reference == candidate
                    || ![reference, candidate]
                        .iter()
                        .all(|action| legal.iter().any(|edge| edge.action == *action))
                {
                    return Err(format!(
                        "Raid {raid}, step {step}: invalid verified defence fork"
                    ));
                }
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                let mut outcomes = serde_json::Map::new();
                for attacker in [RaidPilot::Routes, RaidPilot::ArchivedAttack(opponent)] {
                    let play = |action| {
                        archive_defence_branch(&config, &game, models, attacker, action, false)
                    };
                    outcomes.insert(
                        attacker.label().into(),
                        json!({
                            "reference": play(reference)?, "candidate": play(candidate)?,
                        }),
                    );
                }
                row["status"] = json!("played");
                row["actions"] = json!([reference, candidate]);
                row["outcomes"] = Value::Object(outcomes);
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::OutcomeTeacher { opponent, fast } = mode {
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                row["status"] = json!("played");
                row["branches"] = archive_outcome_teacher(&config, game, models, opponent, fast)?;
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            if let LabRaidDefenceLabels::TacticalOutcomes {
                opponent,
                alternate,
                pressure,
            } = mode
            {
                let game = RaidGame {
                    board: position,
                    side,
                    plies: ply,
                    history,
                    memory: RaidPlanMemory {
                        garrison: planner,
                        ..Default::default()
                    },
                };
                let report = archive_tactical_outcomes(
                    &config, game, models, opponent, alternate, pressure,
                )?;
                row["status"] = json!(if report.tactical_fork.is_some() {
                    "labelled"
                } else {
                    "no_settled_fork"
                });
                row["continuation_search"] = json!(report);
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            let mut search = SelfPlaySearch {
                config: &config,
                history: &mut history,
                value: Some(models.0),
                reply_policy: None,
                gumbel_interior: false,
                verify_replies: false,
                solve_terminal: false,
                depth_limit: SELF_PLAY_DEPTH,
                depth_trace: None,
                recorded_history: None,
            };
            if let LabRaidDefenceLabels::Plans { attacker } = mode {
                row["status"] = json!("labelled");
                row["plans"] = archive_defence_plans(
                    &position,
                    ply,
                    models,
                    attacker,
                    &mut search,
                    &mut planner,
                )?;
                writeln!(output, "{row}").map_err(io_error)?;
                continue;
            }
            let (root, [first, second]) =
                self_play_pvp_budget_choices(&position, side, [96, 512], models, &mut search)?;
            let second = if tactical_forks {
                let Some(action) = archive_defence_alternative(
                    &config,
                    &position,
                    &root,
                    [first, second],
                    &mut planner,
                )?
                else {
                    row["status"] = json!("no_tactical_fork");
                    writeln!(output, "{row}").map_err(io_error)?;
                    continue;
                };
                action
            } else {
                second
            };
            let actions = if first == second {
                vec![second]
            } else {
                vec![first, second]
            };
            let rollout = |simulations| {
                actions
                    .iter()
                    .map(|&action| {
                        let mut after = position.clone();
                        self_play_apply(&config, &mut after, side, action)?;
                        raid_review_continuation(
                            &config,
                            after,
                            &history,
                            SelfPlayFork {
                                action,
                                side,
                                ply,
                                simulations,
                                force_reply: false,
                                defender: None,
                            },
                            models,
                        )
                    })
                    .collect::<Result<Vec<_>, String>>()
            };
            let primary = rollout(96)?;
            let confirm = if primary.len() == 2 && primary[0]["honor"] != primary[1]["honor"] {
                Some(rollout(192)?)
            } else {
                None
            };
            row["status"] = json!("labelled");
            row["payouts"] = json!(position.pvp_honor_terms(&config));
            row["anchor"] = json!(self_play_reply_value_inputs(&position, side, models.0));
            row["primary"] = json!(primary);
            row["confirm"] = json!(confirm);
        }
        writeln!(output, "{row}").map_err(io_error)?;
    }
    output.flush().map_err(io_error)
}

#[derive(Clone, Copy)]
pub enum LabRaidDefenceLabels<'a> {
    Outcomes,
    TacticalForks,
    Headquarters,
    Replies,
    Timing {
        challenger: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    },
    VerifiedReplies {
        challenger: Option<(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy)>,
    },
    VerifiedOutcomes {
        opponent: &'a LabSelfPlayPolicy,
    },
    OutcomeTeacher {
        opponent: &'a LabSelfPlayPolicy,
        fast: bool,
    },
    TacticalOutcomes {
        opponent: &'a LabSelfPlayPolicy,
        alternate: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
        pressure: bool,
    },
    PlanPolicy,
    VerifiedPlanPolicy {
        opponent: &'a LabSelfPlayPolicy,
        student: &'a LabRaidOutcomeModel,
        native: Option<&'a std::sync::Arc<RaidSiegeModel>>,
    },
    ConfirmPlanPolicy {
        attacker: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
        student: &'a LabRaidOutcomeModel,
        native: Option<&'a std::sync::Arc<RaidSiegeModel>>,
    },
    HeadquartersOverride {
        opponent: &'a LabSelfPlayPolicy,
        third: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
        native: &'a std::sync::Arc<RaidSiegeModel>,
    },
    PlanPolicyTiming([&'a LabRaidOutcomeModel; 3]),
    SiegeTeacher,
    ActionParity,
    ArchivedAttack {
        wide: bool,
        groups: bool,
    },
    Coverage {
        reference: Option<(&'a LabSelfPlayValue, &'a LabSelfPlayPolicy)>,
    },
    Plans {
        attacker: (&'a LabSelfPlayValue, &'a LabSelfPlayPolicy),
    },
}

fn self_play_pvp_branches(
    board: &Battle,
    side: SelfPlaySide,
    ply: usize,
    budgets: (usize, usize),
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    search: &mut SelfPlaySearch<'_>,
) -> Result<Value, String> {
    let (simulations, rollout) = budgets;
    let config = search.config;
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
    for _ in 0..simulations {
        root.search(board, side, SELF_PLAY_DEPTH, search)?;
    }
    let selected = self_play_tempo_choice(
        config,
        side,
        &root,
        root.select(false, &mut rng),
        Some(models.0),
    );
    let mut alternatives: Vec<_> = root
        .edges
        .iter()
        .enumerate()
        .filter(|&(i, edge)| i != selected && edge.visits >= 2)
        .collect();
    alternatives.sort_by(|(_, a), (_, b)| b.compare(a));
    let mut branches = Vec::new();
    if !alternatives.is_empty() {
        let actions = std::iter::once(&root.edges[selected])
            .chain(alternatives.into_iter().take(2).map(|(_, edge)| edge));
        for edge in actions {
            branches.push(self_play_value_fork(
                config,
                board.clone(),
                search.history,
                SelfPlayFork {
                    action: edge.action,
                    side,
                    ply,
                    simulations: rollout,
                    force_reply: false,
                    defender: None,
                },
                models,
            )?);
        }
    }
    Ok(json!({ "ply": ply, "side": side, "branches": branches }))
}

fn self_play_pvp_budget_choices(
    board: &Battle,
    side: SelfPlaySide,
    budgets: [usize; 2],
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    search: &mut SelfPlaySearch<'_>,
) -> Result<(SelfPlayNode, [SelfPlayAction; 2]), String> {
    let [shallow, deep] = budgets;
    let config = search.config;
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
    let mut selected = [SelfPlayAction::Hold; 2];
    for (range, action) in [0..shallow, shallow..deep].into_iter().zip(&mut selected) {
        for _ in range {
            root.search(board, side, SELF_PLAY_DEPTH, search)?;
        }
        let best = root.select(false, &mut rng);
        let best = self_play_tempo_choice(config, side, &root, best, Some(models.0));
        *action = root.edges[best].action;
    }
    Ok((root, selected))
}

fn self_play_pvp_depth_forks(
    board: &Battle,
    side: SelfPlaySide,
    ply: usize,
    root_budgets: [usize; 2],
    rollout_budgets: [usize; 2],
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    search: &mut SelfPlaySearch<'_>,
) -> Result<Value, String> {
    let (_, selected) = self_play_pvp_budget_choices(board, side, root_budgets, models, search)?;
    let config = search.config;
    let mut checks = Vec::new();
    if selected[0] != selected[1] {
        for simulations in rollout_budgets {
            let [first, second] = selected.map(|action| {
                let mut after = board.clone();
                self_play_apply(config, &mut after, side, action)?;
                self_play_continue_fork(
                    config,
                    after,
                    search.history,
                    SelfPlayFork {
                        action,
                        side,
                        ply,
                        simulations,
                        force_reply: false,
                        defender: None,
                    },
                    models,
                    true,
                )
            });
            let pair = [first?, second?];
            let different = pair[0]["honor"]
                .as_i64()
                .zip(pair[1]["honor"].as_i64())
                .is_some_and(|(first, second)| first != second);
            checks.push(pair);
            if !different {
                break;
            }
        }
    }
    Ok(json!({
        "ply": ply, "side": side, "selected": selected, "checks": checks,
        "anchor": self_play_reply_value_inputs(board, side, models.0),
    }))
}

fn self_play_pvp_attack_forks(
    board: &Battle,
    ply: usize,
    budgets: (usize, usize, usize, bool),
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    alternate_defender: &LabSelfPlayValue,
    search: &mut SelfPlaySearch<'_>,
) -> Result<Value, String> {
    let (shallow, deep, rollout, tactical) = budgets;
    let side = SelfPlaySide::Attack;
    let (root, mut selected) =
        self_play_pvp_budget_choices(board, side, [shallow, deep], models, search)?;
    let config = search.config;
    if tactical {
        let intent = |action| match action {
            SelfPlayAction::Move { .. } | SelfPlayAction::Hold => 0,
            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. } => 1,
            SelfPlayAction::Finish => 2,
        };
        let original = intent(selected[0]);
        selected[1] = root
            .edges
            .iter()
            .filter(|edge| intent(edge.action) != original && edge.visits >= 2)
            .max_by(|a, b| a.compare(b))
            .map_or(selected[0], |edge| edge.action);
    }

    let mut checks = Vec::new();
    if selected[0] != selected[1] {
        let do_rollouts = |defender| {
            selected.map(|action| {
                self_play_value_fork(
                    config,
                    board.clone(),
                    search.history,
                    SelfPlayFork {
                        action,
                        side,
                        ply,
                        simulations: rollout,
                        force_reply: false,
                        defender,
                    },
                    models,
                )
            })
        };
        let [first, second] = do_rollouts(None);
        let primary = [first?, second?];
        let different = primary[0]["honor"]
            .as_i64()
            .zip(primary[1]["honor"].as_i64())
            .is_some_and(|(a, b)| a != b);
        checks.push(primary);
        if different {
            let [first, second] = do_rollouts(Some(alternate_defender));
            checks.push([first?, second?]);
        }
    }
    Ok(json!({ "ply": ply, "side": side, "selected": selected, "defender_checks": checks }))
}

fn self_play_policy_branches(
    board: &Battle,
    side: SelfPlaySide,
    ply: usize,
    budgets: (usize, usize, usize),
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    search: &mut SelfPlaySearch<'_>,
) -> Result<Value, String> {
    let (shallow, deep, rollout) = budgets;
    let mut rng = SelfPlayRng(0);
    let config = search.config;
    let (mut root, _) = self_play_root(
        config,
        board,
        side,
        Default::default(),
        Some(models.1),
        false,
        &mut rng,
    );
    for _ in 0..shallow {
        root.search(board, side, SELF_PLAY_DEPTH, search)?;
    }
    let visits: Vec<_> = root.edges.iter().map(|edge| edge.visits).collect();
    let first = root.select(false, &mut rng);
    for _ in shallow..deep {
        root.search(board, side, SELF_PLAY_DEPTH, search)?;
    }
    let second = root.select(false, &mut rng);
    let mut row = json!({"ply": ply, "side": side, "visits": visits});
    if visits[second] < visits[first] && root.edges[first].visits < root.edges[second].visits {
        let run_branch = |index: usize| {
            self_play_value_fork(
                config,
                board.clone(),
                search.history,
                SelfPlayFork {
                    action: root.edges[index].action,
                    side,
                    ply,
                    simulations: rollout,
                    force_reply: false,
                    defender: None,
                },
                models,
            )
        };
        let a = run_branch(first)?;
        let b = run_branch(second)?;
        let better = a["attacker_value"]
            .as_f64()
            .zip(b["attacker_value"].as_f64())
            .is_some_and(|(a, b)| (b - a) * side.sign() > 0.);
        row["branches"] = json!([a, b]);
        if better {
            row["verified_visits"] = json!(
                root.edges
                    .iter()
                    .map(|edge| edge.visits)
                    .collect::<Vec<_>>()
            );
        }
    }
    Ok(row)
}

fn self_play_reply_value_inputs(
    board: &Battle,
    side: SelfPlaySide,
    value: &LabSelfPlayValue,
) -> Vec<f64> {
    self_play_joint_value_inputs(board, side, &value.unit_encoder)
}

// All three feature blocks use the same directed pairs. Accumulate integer
// facts once, then reduce each block in its original floating-point order.
fn self_play_joint_value_inputs(
    battle: &Battle,
    side: SelfPlaySide,
    encoder: &[ValueUnitNeuron],
) -> Vec<f64> {
    struct Actor<'a> {
        id: usize,
        unit: &'a Unit,
        cell: [i32; 2],
        bounds: CellBounds,
        nearest: i32,
        targets: i32,
        reached: i32,
        safe: bool,
        direct: i32,
        extra: i32,
        protected_fire: i32,
        max_solo: i32,
        shooters: i32,
        stay_at_range: bool,
        closest: i32,
    }
    let (friends, enemies) = self_play_sides(battle, side);
    let headquarters = lab_headquarters(battle);
    let team = |ids: &[usize]| {
        ids.iter()
            .map(|&id| {
                let unit = &battle.units[id];
                Actor {
                    id,
                    unit,
                    cell: unit.cell(),
                    bounds: unit.distance_bounds(),
                    nearest: 24,
                    targets: 0,
                    reached: 0,
                    safe: true,
                    direct: 0,
                    extra: 0,
                    protected_fire: 0,
                    max_solo: 0,
                    shooters: 0,
                    stay_at_range: false,
                    closest: 8,
                }
            })
            .collect::<Vec<_>>()
    };
    let mut left = team(&friends);
    let mut right = team(&enemies);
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

    let shot = |gun: &mut Actor<'_>, victim: &mut Actor<'_>, gap: i32, back: i32| {
        let actor = gun.unit;
        let direct = actor.direct_fire_at(gap);
        let reached = actor.attack_at(gap);
        gun.nearest = gun.nearest.min(gap);
        gun.targets += i32::from(direct);
        gun.reached += i32::from(reached);
        victim.safe &= !reached;
        let damage = actor.damage_to(victim.unit);
        if damage == 0 {
            return;
        }
        victim.closest = victim.closest.min(contact(actor, gap));
        if direct {
            victim.direct += damage;
            victim.max_solo = victim.max_solo.max(damage);
            victim.shooters += 1;
            victim.stay_at_range |=
                !victim.unit.attack_at(back) && actor.speed >= victim.unit.speed;
        } else if actor.can_move_and_attack() && gap <= actor.range() {
            victim.extra = victim.extra.max(damage);
        }
    };
    for a in &mut left {
        for b in &mut right {
            let ab = b.bounds.distance_from(a.cell);
            let ba = a.bounds.distance_from(b.cell);
            shot(a, b, ab, ba);
            shot(b, a, ba, ab);
        }
    }
    // A shooter's protection depends on every member of the other side.
    // Revisit only unexposed shooters able to contribute direct damage.
    let protected = |team: &[Actor<'_>], other: &mut [Actor<'_>]| {
        for gun in team.iter().filter(|g| g.safe && g.targets > 0) {
            for victim in &mut *other {
                if gun
                    .unit
                    .direct_fire_at(victim.bounds.distance_from(gun.cell))
                {
                    victim.protected_fire += gun.unit.damage_to(victim.unit);
                }
            }
        }
    };
    protected(&left, &mut right);
    protected(&right, &mut left);

    let mut features = [0.; SELF_PLAY_VALUE_INPUTS];
    let flag = |value| f64::from(u8::from(value));
    features[0] = flag(side == SelfPlaySide::Attack);
    let mut inputs = [0f64; VALUE_CONTACT_INPUTS];
    let mut pool = [0f64; VALUE_POOL_FIELDS];
    for (index, (team, other)) in [(&left, &right), (&right, &left)].into_iter().enumerate() {
        let out = &mut features[1 + 13 * index..1 + 13 * (index + 1)];
        let mut nearest = 24;
        out[0] = team.len() as f64 / 6.;
        for gun in team {
            let actor = gun.unit;
            let health = f64::from(actor.hp) / f64::from(actor.hp_max.max(1));
            out[1] += f64::from(actor.hp) / 32.;
            out[2] += health / 6.;
            out[3] += lab_value(actor) * (0.25 + 0.75 * health) / 48.;
            out[4] += f64::from(actor.attack) / 25.;
            out[5] += f64::from(actor.range()) / 24.;
            out[6] += f64::from(actor.speed) / 24.;
            out[7] += flag(actor.heavy) / 6.;
            out[8] += flag(actor.can_move_and_attack()) / 6.;

            nearest = nearest.min(gun.nearest);
            out[9] += flag(gun.targets > 0) / 6.;
            out[10] += flag(gun.reached > 0) / 6.;
        }
        out[11] = other.iter().filter(|v| v.direct >= v.unit.hp).count() as f64 / 6.;
        out[12] = f64::from(nearest) / 24.;

        let out = &mut inputs[10 * index..10 * (index + 1)];
        let mut closest = 8;
        for v in other {
            let victim = v.unit;
            let (direct, extra, protected_fire, max_solo, shooters, stay_at_range) = (
                v.direct,
                v.extra,
                v.protected_fire,
                v.max_solo,
                v.shooters,
                v.stay_at_range,
            );
            closest = closest.min(v.closest);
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

        let offset = index * 2 * VALUE_EMBEDDING_WIDTH;
        let chunk = &mut pool[offset..offset + 2 * VALUE_EMBEDDING_WIDTH];
        let (mean, max) = chunk.split_at_mut(VALUE_EMBEDDING_WIDTH);
        for actor in team {
            let unit = actor.unit;
            let fraction = flag;
            let (near_enemy, incoming, charge, targets, reached) = (
                actor.nearest,
                actor.direct,
                actor.extra,
                actor.targets,
                actor.reached,
            );
            let near_ally = team
                .iter()
                .filter(|v| v.id != actor.id)
                .map(|v| v.bounds.distance_from(actor.cell))
                .min()
                .unwrap_or(24)
                .min(24);
            let hp = f64::from(unit.hp.max(1));
            let inputs = [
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
            ];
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
        let count = team.len().max(1) as f64;
        for x in mean {
            *x /= count;
        }
    }

    if let Some(hq) = headquarters {
        let attackers = if side == SelfPlaySide::Attack {
            &left
        } else {
            &right
        };
        let max_hp = f64::from(hq.hp_max.max(1));
        let mut gap = 24;
        let mut volley = 0;
        let mut closest = 8;
        let bounds = hq.distance_bounds();
        for gun in attackers {
            let u = gun.unit;
            let distance = bounds.distance_from(gun.cell);
            gap = gap.min(distance);
            if u.direct_fire_at(distance) {
                volley += u.damage_to(hq);
            }
            if u.attack == 0 {
                continue;
            }
            let damage = f64::from(u.damage_to(hq));
            if u.direct_fire_at(distance) && gun.safe {
                inputs[20] += damage / max_hp;
            }
            if u.attack_at(distance) {
                inputs[21] += damage / max_hp;
            }
            let steps = contact(u, distance);
            closest = closest.min(steps);
            if steps <= 1 {
                inputs[23] += 1. / 6.;
            }
        }
        inputs[22] = f64::from(closest) / 8.;
        features[27..].copy_from_slice(&[
            1.,
            f64::from(hq.hp) / max_hp,
            f64::from(gap) / 24.,
            (f64::from(volley) / max_hp).min(1.),
        ]);
    }

    features.into_iter().chain(inputs).chain(pool).collect()
}

fn self_play_reply_value_row(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    history: &mut BTreeMap<SelfPlayPosition, u8>,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    budget: usize,
    screen: bool,
) -> Result<Option<Value>, String> {
    let (value, policy) = models;
    let (allies, opponents) = self_play_sides(board, side);
    if allies.is_empty() || opponents.is_empty() || allies.len() + opponents.len() < 3 {
        return Ok(None);
    }
    let mut rng = SelfPlayRng(0);
    let mut search = SelfPlaySearch {
        config,
        history,
        value: Some(value),
        reply_policy: None,
        gumbel_interior: false,
        verify_replies: false,
        solve_terminal: true,
        depth_limit: SELF_PLAY_DEPTH,
        depth_trace: None,
        recorded_history: None,
    };
    let (mut root, _) = self_play_root(
        config,
        board,
        side,
        Default::default(),
        Some(policy),
        false,
        &mut rng,
    );
    for _ in 0..budget {
        root.search(board, side, SELF_PLAY_DEPTH, &mut search)?;
    }
    let mut choices: Vec<_> = root.edges.iter().filter(|e| e.visits >= 2).collect();
    choices.sort_by(|a, b| b.compare(a));
    let reply = side.other();
    let mut arms = Vec::new();
    let examine = |child: &SelfPlayChild,
                   branch: &mut SelfPlayNode,
                   limit: usize,
                   rng: &mut SelfPlayRng|
     -> Result<(f64, Value), String> {
        let mut history = search.history.clone();
        *history.entry(child.key.clone()).or_default() += 1;
        let mut counter = SelfPlaySearch {
            history: &mut history,
            depth_trace: None,
            recorded_history: None,
            ..search
        };
        for _ in branch.visits..limit {
            if branch.solved.is_some() {
                break;
            }
            branch.search(&child.battle, reply, SELF_PLAY_DEPTH, &mut counter)?;
        }
        let best = &branch.edges[branch.select(false, rng)];
        let score = branch.solved.map_or_else(|| best.average(), f64::from);
        Ok((
            score,
            json!({"value": score, "reply": best.action,
            "visits": best.visits, "proof": branch.solved}),
        ))
    };
    for edge in choices.into_iter().take(3) {
        let Some(SelfPlayTransition::Position(child)) = &edge.transition else {
            continue;
        };
        if search.history.get(&child.key).is_some_and(|&n| n >= 2) {
            continue;
        }
        let (mut branch, _) = self_play_root(
            config,
            &child.battle,
            reply,
            Default::default(),
            Some(policy),
            false,
            &mut rng,
        );
        let (score, evaluation) = examine(child, &mut branch, budget, &mut rng)?;
        arms.push((edge, child, branch, score, evaluation));
    }
    if arms.len() < 2 {
        return Ok(None);
    }
    if screen {
        let (low, high) = arms
            .iter()
            .map(|arm| arm.3)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), score| {
                (low.min(score), high.max(score))
            });
        if high - low < 0.03 {
            return Ok(None);
        }
    }
    let mut results = Vec::new();
    for (edge, child, mut branch, _, first) in arms {
        let (_, second) = examine(child, &mut branch, budget * 4, &mut rng)?;
        results.push(json!({"action": edge.action, "visits": edge.visits,
            "inputs": self_play_reply_value_inputs(&child.battle, reply, value),
            "estimate": value.value(config, &child.battle, reply) * reply.sign(),
            "evaluations": [first, second]}));
    }
    Ok(Some(json!(results)))
}

/// Replay recorded actions with the original deployment and exploration seed.
pub fn reanalyze_self_play(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    seed: usize,
    simulations: usize,
    controllers: (
        &LabSelfPlayValue,
        &LabSelfPlayPolicy,
        Option<&LabSelfPlayValue>,
    ),
    mode: LabReanalysis,
) -> Result<(), String> {
    if simulations == 0
        || matches!(
            mode,
            LabReanalysis::ValueForks {
                rollout_simulations: 0
            }
        )
    {
        return Err("Use a positive search budget".into());
    }
    let policy_branches = match mode {
        LabReanalysis::PolicyBranches {
            shallow_simulations,
            rollout_simulations,
        } => {
            if shallow_simulations == 0
                || shallow_simulations >= simulations
                || rollout_simulations == 0
            {
                return Err(
                    "Use positive rollout and shallow budgets and a greater deep budget".into(),
                );
            }
            Some((shallow_simulations, simulations, rollout_simulations))
        }
        _ => None,
    };
    let (value, policy, alternate_defender) = controllers;
    let models = (value, policy);
    let pvp_branches = match mode {
        LabReanalysis::PvpBranches {
            rollout_simulations,
        } => Some(rollout_simulations),
        _ => None,
    };
    if pvp_branches == Some(0) {
        return Err("Use a positive PvP continuation budget".into());
    }
    if mode == LabReanalysis::ValueRelations && value.format != "warzone-self-play-value-v5" {
        return Err("Relation export needs the parent v5 value checkpoint".into());
    }
    let attack_forks = match mode {
        LabReanalysis::PvpAttackForks {
            deep_simulations,
            rollout_simulations,
            tactical,
        } => {
            if deep_simulations <= simulations || rollout_simulations == 0 {
                return Err("Use a deeper PvP budget and a positive continuation budget".into());
            }
            Some((
                (simulations, deep_simulations, rollout_simulations, tactical),
                alternate_defender.ok_or("Missing alternate defender")?,
            ))
        }
        _ => None,
    };
    let depth_forks = match mode {
        LabReanalysis::PvpDepthForks {
            deep_simulations,
            rollout_simulations,
            confirm_simulations,
        } => {
            if deep_simulations <= simulations
                || rollout_simulations == 0
                || confirm_simulations <= rollout_simulations
            {
                return Err("Use increasing root and PvP continuation budgets".into());
            }
            Some((
                [simulations, deep_simulations],
                [rollout_simulations, confirm_simulations],
            ))
        }
        _ => None,
    };
    let pvp_rollouts = pvp_branches.is_some() || attack_forks.is_some() || depth_forks.is_some();
    let board_teacher = match mode {
        LabReanalysis::BoardTeacher { solved, baseline } => Some((solved, baseline)),
        LabReanalysis::BoardTeacherPolicy => Some((false, false)),
        _ => None,
    };
    let refresh_board_policy = mode == LabReanalysis::BoardTeacherPolicy;
    let finish_proofs = mode == LabReanalysis::PvpFinishProofs;
    let settlement_policy = mode == LabReanalysis::PvpSettlementPolicy;
    let sustained_fire = mode == LabReanalysis::PvpSustainedFire;
    let withdrawal_rollout = match mode {
        LabReanalysis::PvpWithdrawalForks { rollout } => {
            if rollout == 0 || rollout > usize::MAX / 2 {
                return Err("Invalid withdrawal continuation budget".into());
            }
            Some(rollout)
        }
        _ => None,
    };
    let decision_probes = mode == LabReanalysis::PvpReplayDecisions;
    let plan_replay = match mode {
        LabReanalysis::RaidPlanReplay { rollout, horizon } if rollout > 0 && horizon >= 10 => {
            Some((rollout, horizon))
        }
        LabReanalysis::RaidPlanReplay { .. } => {
            return Err("Invalid raid plan continuation budget".into());
        }
        _ => None,
    };
    if finish_proofs && simulations != 96 {
        return Err("The finish proof audit uses the standard PUCT96 budget".into());
    }
    let pvp_export = mode == LabReanalysis::PvpValue
        || finish_proofs
        || settlement_policy
        || sustained_fire
        || withdrawal_rollout.is_some()
        || decision_probes
        || pvp_rollouts
        || board_teacher.is_some()
        || plan_replay.is_some();
    if pvp_export && value.format != "warzone-self-play-value-v5" {
        return Err("PvP value export needs a v5 value checkpoint".into());
    }
    let reply_value = matches!(mode, LabReanalysis::ReplyValue { .. });
    let screen = matches!(mode, LabReanalysis::ReplyValue { screen: true });
    if reply_value && (value.format != "warzone-self-play-value-v5" || simulations > usize::MAX / 4)
    {
        return Err(
            "Reply value export needs a v5 value checkpoint and a valid search budget".into(),
        );
    }
    let opening_replies = !pvp_export
        && !reply_value
        && !matches!(
            mode,
            LabReanalysis::Visits
                | LabReanalysis::PolicyInputs { .. }
                | LabReanalysis::SpatialPolicy { .. }
                | LabReanalysis::PolicyBranches { .. }
        );
    let spatial = match mode {
        LabReanalysis::SpatialPolicy { proof_plies } => Some(proof_plies),
        _ => None,
    };
    for line in source.lines() {
        let game: RecordedSelfPlay =
            serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if !matches!(
            game.format.as_str(),
            "warzone-self-play-v1" | "warzone-self-play-v2"
        ) || game.coordinate_offset != OFFSET
            || game.battle_number == 0
            || game.decisions.is_empty()
            || game.simulation_budgets.attack != game.simulation_budgets.defence
        {
            return Err("Expected symmetric self-play with recorded decisions".into());
        }
        if decision_probes
            && (game.probe_plies.is_empty()
                || game
                    .probe_plies
                    .last()
                    .is_some_and(|&ply| ply >= game.decisions.len()))
        {
            return Err("The decision audit expects legal replay ply indices".into());
        }
        let game_seed = (seed as u64).rotate_left(29) ^ (game.battle_number - 1) as u64;
        let (mut config, mut battle) = lab_start(
            scene,
            game.variation,
            None,
            game.layout,
            game.objective,
            game.suite,
            Some(game_seed ^ 0xd1b5_4a32_d192_ed03),
        )?;
        config.lab_split_turns = true;
        config.lab_objective = Some(game.objective);
        if pvp_export && game.objective != LabObjective::Pvp {
            return Err("PvP value export needs settled PvP games".into());
        }
        let mobility = matches!(
            mode,
            LabReanalysis::ValueMobility { .. }
                | LabReanalysis::ValueContact
                | LabReanalysis::ValueEntities
                | LabReanalysis::ValueGeometry
                | LabReanalysis::ValueRelations
                | LabReanalysis::PvpValue
                | LabReanalysis::FinishTimeSamples
        );
        let check_finish = matches!(mode, LabReanalysis::ValueMobility { check_finish: true });
        let initial_troops = [battle.own().len(), battle.attackers().0.len()];
        let mut samples = if let Some((solved, _)) = board_teacher {
            if solved {
                BTreeSet::from([game.decisions.len() - 1])
            } else {
                game.decisions
                    .iter()
                    .enumerate()
                    .filter_map(|(i, turn)| turn.visits.is_some().then_some(i))
                    .collect()
            }
        } else if matches!(mode, LabReanalysis::PvpAttackForks { tactical: true, .. }) {
            let attacks: Vec<_> = game
                .decisions
                .iter()
                .enumerate()
                .step_by(2)
                .filter_map(|(ply, turn)| {
                    let action = turn
                        .action
                        .or_else(|| turn.actions.as_ref()?.get(turn.selected?).copied());
                    matches!(
                        action,
                        Some(
                            SelfPlayAction::Shot { .. }
                                | SelfPlayAction::Charge { .. }
                                | SelfPlayAction::Finish
                        )
                    )
                    .then_some(ply)
                })
                .collect();
            let count = attacks.len().min(4);
            (0..count)
                .map(|i| attacks[i * (attacks.len() - 1) / count.saturating_sub(1).max(1)])
                .collect()
        } else if attack_forks.is_some() {
            let turns = game.decisions.len().div_ceil(2);
            (0..4).map(|phase| 2 * (turns * phase / 4)).collect()
        } else if pvp_branches.is_some() {
            (0..2)
                .filter_map(|side| {
                    let turns = (game.decisions.len() + 1 - side) / 2;
                    let phase = 1 + 2 * ((game_seed as usize >> side) & 1);
                    (turns > 0).then_some((turns * phase / 4) * 2 + side)
                })
                .collect()
        } else if plan_replay.is_some() {
            (0..2)
                .flat_map(|side| {
                    let turns = (game.decisions.len() + 1 - side) / 2;
                    (0..4).filter_map(move |phase| {
                        (turns > 0).then_some((turns * phase / 4) * 2 + side)
                    })
                })
                .collect()
        } else if mobility {
            self_play_value_samples(game.decisions.len())
        } else if opening_replies {
            [1, 3]
                .into_iter()
                .filter(|&ply| ply < game.decisions.len())
                .collect()
        } else {
            self_play_policy_samples(game.decisions.len())
        };
        if policy_branches.is_some() {
            samples.extend(0..game.decisions.len().min(2));
        }
        if spatial.is_some() {
            let end = game.decisions.len();
            samples.extend(0..2.min(end));
            samples.extend(end.saturating_sub(8)..end);
        }
        if reply_value {
            samples = self_play_value_samples(game.decisions.len());
        }
        let mut rng = SelfPlayRng(game_seed);
        let mut seen = BTreeMap::<SelfPlayPosition, u8>::new();
        let mut positions = Vec::with_capacity(samples.len());
        let mut saved_replies = false;
        let mut finish_samples = [[false; 2]; 2];
        let mut settlement_samples = [false; 2];
        let mut sustained_samples = [false; 6];
        let mut withdrawal_samples = [[false; 2]; 2];
        let mut withdrawal_counts = [0; 5];
        let mut plan_samples = Vec::<RaidTrajectorySample>::new();
        let mut plan_forks = Vec::<RaidPlanFork>::new();
        let mut plan_memory = RaidPlanMemory::default();
        for (ply, turn) in game.decisions.iter().enumerate() {
            if !mobility && opening_replies && ply > 3 {
                break;
            }
            let side = if ply % 2 == 0 {
                SelfPlaySide::Attack
            } else {
                SelfPlaySide::Defence
            };
            let position = self_play_position(&battle, side);
            let inconsistent = || {
                format!(
                    "Replay mismatch in battle {}, ply {}",
                    game.battle_number,
                    ply + 1
                )
            };
            let action = match (&turn.actions, turn.selected, turn.action) {
                (Some(actions), Some(selected), None) if turn.units.is_some() => {
                    *actions.get(selected).ok_or_else(inconsistent)?
                }
                (None, None, Some(action)) if game.format == "warzone-self-play-v2" => action,
                _ => return Err(inconsistent()),
            };
            if side != turn.side
                || turn
                    .units
                    .as_ref()
                    .is_some_and(|units| position.1 != *units)
            {
                return Err(inconsistent());
            }
            let sampled = samples.contains(&ply);
            if let Some((rollout, horizon)) = plan_replay {
                *seen.entry(position).or_default() += 1;
                for sample in plan_samples
                    .iter_mut()
                    .filter(|sample| sample.ply + 8 == ply)
                {
                    sample.observe(&battle);
                }
                if sampled {
                    plan_samples.push(raid_trajectory_sample(
                        &config,
                        &battle,
                        side,
                        ply,
                        action,
                        &plan_memory,
                    )?);
                }
                if game.probe_plies.contains(&ply) {
                    let state = RaidGame {
                        board: battle.clone(),
                        side,
                        plies: ply,
                        history: seen.clone(),
                        memory: plan_memory.clone(),
                    };
                    if let Some(fork) = raid_replay_plan_fork(
                        &config,
                        &state,
                        models,
                        [simulations, rollout, horizon],
                        game_seed,
                    )? {
                        plan_forks.push(fork);
                    }
                }
                self_play_apply(&config, &mut battle, side, action)?;
                if side == SelfPlaySide::Attack {
                    plan_memory.garrison.observe(&battle);
                }
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if let Some(rollout) = withdrawal_rollout {
                *seen.entry(position).or_default() += 1;
                let exit = if side == SelfPlaySide::Attack {
                    withdrawal_counts[0] += 1;
                    if battle.pvp_can_finish() {
                        withdrawal_counts[1] += 1;
                        withdrawal_counts[2] += usize::from(battle.own().len() == 1);
                        self_play_pvp_settlement(&config, &battle)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(exit) = exit
                    && action == SelfPlayAction::Finish
                {
                    withdrawal_counts[3] += 1;
                    if game_seed & 1 == 0 {
                        withdrawal_counts[4] += 1;
                        let mut search = SelfPlaySearch {
                            config: &config,
                            history: &mut seen,
                            value: Some(value),
                            reply_policy: None,
                            gumbel_interior: false,
                            verify_replies: false,
                            solve_terminal: false,
                            depth_limit: SELF_PLAY_DEPTH,
                            depth_trace: None,
                            recorded_history: None,
                        };
                        if let Some(row) = pvp_withdrawal_alternative(
                            &battle,
                            ply,
                            exit,
                            (simulations, rollout),
                            models,
                            &mut search,
                        )? {
                            positions.push(row);
                        }
                    }
                }
                self_play_apply(&config, &mut battle, side, action)?;
                if let Some(exit @ (1..=2, _)) = exit {
                    let attack = usize::from(matches!(
                        action,
                        SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                    ));
                    let covered = &mut withdrawal_samples[exit.0 as usize - 1][attack];
                    if !*covered
                        && let Some(mut row) =
                            pvp_withdrawal_input(&config, &battle, value, action, ply, exit)
                    {
                        *covered = true;
                        row["source"] = json!("recorded");
                        positions.push(row);
                    }
                }
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if decision_probes {
                *seen.entry(position).or_default() += 1;
                if game.probe_plies.contains(&ply) {
                    let (choice, visits) = self_play_model_choice(
                        &config,
                        &battle,
                        side,
                        &mut seen,
                        policy,
                        value,
                        simulations,
                    )?;
                    let guarded = pvp_guarded_action(&config, &battle, side, choice)?;
                    let plan = if side == SelfPlaySide::Attack {
                        pvp_sustained_fire(&config, &battle).map(|p| {
                            json!({"action": p.action(), "shots": p.shots(), "honor": p.honor, "certain": p.certain})
                        })
                    } else {
                        None
                    };
                    positions.push(json!({"ply": ply, "choice": choice, "visits": visits, "guarded": guarded, "sustained_fire": plan}));
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if sustained_fire {
                if side == SelfPlaySide::Attack
                    && ply + 32 >= game.decisions.len()
                    && !sustained_samples.iter().all(|&sampled| sampled)
                    && let Some(plan) = pvp_sustained_fire(&config, &battle)
                    && ply + 2 * plan.shots() < SELF_PLAY_PLY_LIMIT
                {
                    let bucket = (plan.shots() - 1) / 4 + 3 * usize::from(plan.certain);
                    if !sustained_samples[bucket] {
                        sustained_samples[bucket] = true;
                        positions
                            .push(pvp_sustained_fire_row(&config, &battle, policy, plan, ply)?);
                    }
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if settlement_policy {
                if side == SelfPlaySide::Attack
                    && ply + 16 >= game.decisions.len()
                    && !settlement_samples.iter().all(|&sampled| sampled)
                    && let Some(row) = pvp_settlement_training_row(
                        &config,
                        &battle,
                        action,
                        ply,
                        ply + 1 == game.decisions.len(),
                        policy,
                    )?
                {
                    let label = usize::from(row["prefer_finish"] == true);
                    if !settlement_samples[label] {
                        settlement_samples[label] = true;
                        positions.push(row);
                    }
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if finish_proofs {
                let count = seen.entry(position).or_default();
                *count += 1;
                let sampled = &mut finish_samples[ply % 2];
                if *count == 1 && ply + 16 >= game.decisions.len() && !sampled[1] {
                    let mut search = SelfPlaySearch {
                        config: &config,
                        history: &mut seen,
                        value: Some(value),
                        reply_policy: None,
                        gumbel_interior: false,
                        verify_replies: false,
                        solve_terminal: false,
                        depth_limit: SELF_PLAY_DEPTH,
                        depth_trace: None,
                        recorded_history: None,
                    };
                    if let Some(proof) =
                        pvp_finish_proof(&config, &battle, side, ply, action, models, &mut search)?
                    {
                        let miss = usize::from(proof["baseline_worse"] == true);
                        if !sampled[miss] {
                            sampled[miss] = true;
                            positions.push(proof);
                        }
                    }
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if let Some((solved, baseline)) = board_teacher {
                if refresh_board_policy {
                    *seen.entry(position).or_default() += 1;
                }
                if sampled {
                    if solved {
                        let edges = self_play_candidates(&config, &battle, side);
                        let required = if side == SelfPlaySide::Attack { 3 } else { 0 };
                        let mut visits = vec![0; edges.len()];
                        for (i, e) in edges.iter().enumerate() {
                            if !matches!(
                                e.action,
                                SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                            ) {
                                continue;
                            }
                            let mut after = battle.clone();
                            self_play_apply(&config, &mut after, side, e.action)?;
                            if self_play_terminal(&after) == Some(side.sign())
                                && self_play_pvp_settlement(&config, &after)
                                    .is_some_and(|(stars, _)| stars == required)
                            {
                                visits[i] = 1;
                            }
                        }
                        if visits.iter().any(|&v| v != 0) {
                            positions.push(json!({
                                "input": board_teacher_input(&config, &battle, side, edges.iter().map(|e| e.action)),
                                "visits": visits, "solved_stars": required, "ply": ply,
                            }));
                        }
                    } else {
                        let actions = turn.actions.as_ref().ok_or_else(inconsistent)?;
                        let visits = turn.visits.as_ref().ok_or_else(inconsistent)?;
                        let legal = self_play_candidates(&config, &battle, side);
                        if actions.len() != visits.len()
                            || visits.iter().all(|&n| n == 0)
                            || !legal.iter().map(|e| e.action).eq(actions.iter().copied())
                        {
                            return Err(inconsistent());
                        }
                        if baseline {
                            positions.push(json!({
                                "policy": policy.probabilities(&config, &battle, side, &legal),
                                "value": value.pvp_probabilities(&config, &battle, side),
                                "visits": visits, "ply": ply,
                            }));
                        } else {
                            let refreshed;
                            let mut recorded_preferred = None;
                            let mut root_prior = None;
                            let target_visits = if refresh_board_policy {
                                let (mut root, _) = self_play_root(
                                    &config,
                                    &battle,
                                    side,
                                    SelfPlayNode::default(),
                                    Some(policy),
                                    false,
                                    &mut rng,
                                );
                                self_play_board_teacher(
                                    &config,
                                    &battle,
                                    side,
                                    &mut root.edges,
                                    Some(value),
                                )?;
                                root_prior = Some(
                                    root.edges.iter().map(|edge| edge.prior).collect::<Vec<_>>(),
                                );
                                let mut search = SelfPlaySearch {
                                    config: &config,
                                    history: &mut seen,
                                    value: Some(value),
                                    reply_policy: None,
                                    gumbel_interior: false,
                                    verify_replies: false,
                                    solve_terminal: false,
                                    depth_limit: SELF_PLAY_DEPTH,
                                    depth_trace: None,
                                    recorded_history: None,
                                };
                                for _ in 0..simulations {
                                    root.search(&battle, side, SELF_PLAY_DEPTH, &mut search)?;
                                }
                                refreshed = root
                                    .edges
                                    .iter()
                                    .map(|edge| edge.visits)
                                    .collect::<Vec<_>>();
                                recorded_preferred = visits
                                    .iter()
                                    .enumerate()
                                    .max_by_key(|&(i, n)| (n, std::cmp::Reverse(i)))
                                    .map(|(i, _)| i);
                                &refreshed
                            } else {
                                visits
                            };
                            let mut position = json!({
                                "input": board_teacher_input(&config, &battle, side, actions.iter().copied()),
                                "visits": target_visits, "ply": ply,
                            });
                            if let Some(preferred) = recorded_preferred {
                                position["recorded_preferred"] = json!(preferred);
                            }
                            if let Some(prior) = root_prior {
                                position["root_prior"] = json!(prior);
                            }
                            positions.push(position);
                        }
                    }
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if pvp_rollouts {
                *seen.entry(position).or_default() += 1;
                if sampled {
                    let mut search = SelfPlaySearch {
                        config: &config,
                        history: &mut seen,
                        value: Some(value),
                        reply_policy: None,
                        gumbel_interior: false,
                        verify_replies: false,
                        solve_terminal: false,
                        depth_limit: SELF_PLAY_DEPTH,
                        depth_trace: None,
                        recorded_history: None,
                    };
                    if let Some((budgets, defender)) = attack_forks {
                        positions.push(self_play_pvp_attack_forks(
                            &battle,
                            ply,
                            budgets,
                            models,
                            defender,
                            &mut search,
                        )?);
                    } else if let Some((root, rollout)) = depth_forks {
                        positions.push(self_play_pvp_depth_forks(
                            &battle,
                            side,
                            ply,
                            root,
                            rollout,
                            models,
                            &mut search,
                        )?);
                    } else if let Some(rollout) = pvp_branches {
                        positions.push(self_play_pvp_branches(
                            &battle,
                            side,
                            ply,
                            (simulations, rollout),
                            models,
                            &mut search,
                        )?);
                    }
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if mode == LabReanalysis::PvpValue {
                if sampled {
                    positions.push(json!({
                        "base": self_play_reply_value_inputs(&battle, side, value),
                        "patches": pvp_value_patches(&config, &battle),
                        "native_prediction": value.pvp_probabilities(&config, &battle, side),
                    }));
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.log.clear();
                battle.visuals.clear();
                continue;
            }
            if reply_value {
                *seen.entry(position).or_default() += 1;
                if sampled {
                    // Keep one in eight positions eligible even when the cheap
                    // pass considers their branches tied.
                    let allow_screen =
                        screen && !game_seed.wrapping_add(ply as u64).is_multiple_of(8);
                    let arms = if ply + SELF_PLAY_DEPTH + 2 < SELF_PLAY_PLY_LIMIT {
                        self_play_reply_value_row(
                            &config,
                            &battle,
                            side,
                            &mut seen,
                            models,
                            simulations,
                            allow_screen,
                        )?
                    } else {
                        None
                    };
                    positions.push(json!({"ply": ply, "side": side, "branches": arms,
                        "inputs": self_play_reply_value_inputs(&battle, side, value),
                        "target": game.attacker_value.map(|v| side.sign() * v)}));
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.log.clear();
                battle.visuals.clear();
                continue;
            }
            if mode == LabReanalysis::FinishTimeSamples {
                if sampled && game.attacker_value == Some(1.) && lab_headquarters(&battle).is_some()
                {
                    positions.push(json!({"ply":ply,
                        "attack_turns":game.decisions.len().div_ceil(2) - ply.div_ceil(2),
                        "inputs":self_play_finish_inputs(&config, &battle, side).to_vec()}));
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.log.clear();
                battle.visuals.clear();
                continue;
            }
            if mobility {
                if check_finish {
                    *seen.entry(position).or_default() += 1;
                }
                if let Some(target) = game.attacker_value
                    && sampled
                {
                    if turn.units.is_none() {
                        return Err(inconsistent());
                    }
                    if mode == LabReanalysis::ValueRelations {
                        positions.push(json!({
                            "ply": ply, "target": side.sign() * target,
                            "base": self_play_reply_value_inputs(&battle, side, value),
                            "relations": self_play_value_relation_rows(&battle, side),
                        }));
                        self_play_apply(&config, &mut battle, side, action)?;
                        battle.visuals.clear();
                        battle.log.clear();
                        continue;
                    }
                    if mode == LabReanalysis::ValueGeometry {
                        positions.push(json!({
                            "ply": ply, "target": side.sign() * target,
                            "geometry": self_play_geometry_features(&config, &battle, side),
                        }));
                        self_play_apply(&config, &mut battle, side, action)?;
                        battle.visuals.clear();
                        battle.log.clear();
                        continue;
                    }
                    let base = self_play_value_features(&battle, side);
                    let extras = if matches!(
                        mode,
                        LabReanalysis::ValueContact | LabReanalysis::ValueEntities
                    ) {
                        self_play_contact_features(&battle, side).to_vec()
                    } else {
                        self_play_mobility_features(&config, &battle, side).to_vec()
                    };
                    let mut row = json!({
                        "features": base.into_iter().chain(extras).collect::<Vec<_>>(),
                        "target": side.sign() * target,
                    });
                    if matches!(
                        mode,
                        LabReanalysis::ValueContact | LabReanalysis::ValueEntities
                    ) {
                        row["prediction"] =
                            json!(side.sign() * value.value(&config, &battle, side));
                    }
                    if mode == LabReanalysis::ValueEntities {
                        row["units"] = json!(self_play_value_unit_rows(&battle, side));
                    }
                    if check_finish {
                        row["proven"] =
                            json!(self_play_proven_finish(&config, &battle, side, ply, &seen)?);
                    }
                    positions.push(row);
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            if let LabReanalysis::PolicyInputs { coverage } = mode {
                if sampled {
                    let legal = self_play_candidates(&config, &battle, side);
                    let actions = turn.actions.as_ref().ok_or_else(inconsistent)?;
                    if !legal
                        .iter()
                        .map(|edge| edge.action)
                        .eq(actions.iter().copied())
                    {
                        return Err(inconsistent());
                    }
                    let position = SelfPlayPolicyPosition::new(&battle, side);
                    let format = if coverage {
                        "warzone-self-play-policy-v7"
                    } else {
                        "warzone-self-play-policy-v6"
                    };
                    let context = PolicyInputContext::new(format, &config, &position);
                    positions.push(json!({"ply": ply, "visits": turn.visits, "inputs": actions.iter().map(|&a| {
                        context.with_features(&position, a, |x| x.to_vec())
                    }).collect::<Vec<_>>() }));
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            let opening_units = (opening_replies && sampled).then(|| position.1.clone());
            *seen.entry(position).or_default() += 1;
            if let Some(budgets) = policy_branches {
                if sampled {
                    let actions = turn.actions.as_ref().ok_or_else(inconsistent)?;
                    if !self_play_candidates(&config, &battle, side)
                        .iter()
                        .map(|edge| edge.action)
                        .eq(actions.iter().copied())
                    {
                        return Err(inconsistent());
                    }
                    let mut search = SelfPlaySearch {
                        config: &config,
                        history: &mut seen,
                        value: Some(value),
                        reply_policy: None,
                        gumbel_interior: false,
                        verify_replies: false,
                        solve_terminal: false,
                        depth_limit: SELF_PLAY_DEPTH,
                        depth_trace: None,
                        recorded_history: None,
                    };
                    positions.push(self_play_policy_branches(
                        &battle,
                        side,
                        ply,
                        budgets,
                        models,
                        &mut search,
                    )?);
                }
                self_play_apply(&config, &mut battle, side, action)?;
                battle.visuals.clear();
                battle.log.clear();
                continue;
            }
            let explore = spatial.is_none() && !opening_replies && ply < 10;
            if sampled {
                let (mut root, _) = self_play_root(
                    &config,
                    &battle,
                    side,
                    SelfPlayNode::default(),
                    Some(policy),
                    explore,
                    &mut rng,
                );
                if let Some(actions) = &turn.actions {
                    if !root
                        .edges
                        .iter()
                        .map(|edge| edge.action)
                        .eq(actions.iter().copied())
                    {
                        return Err(inconsistent());
                    }
                } else if !opening_replies && spatial.is_none() {
                    return Err(inconsistent());
                }
                let mut search = SelfPlaySearch {
                    config: &config,
                    history: &mut seen,
                    value: Some(value),
                    reply_policy: None,
                    gumbel_interior: false,
                    verify_replies: false,
                    solve_terminal: false,
                    depth_limit: SELF_PLAY_DEPTH,
                    depth_trace: None,
                    recorded_history: None,
                };
                for _ in 0..simulations {
                    root.search(&battle, side, SELF_PLAY_DEPTH, &mut search)?;
                }
                let visits: Vec<_> = root.edges.iter().map(|edge| edge.visits).collect();
                if let Some(units) = opening_units {
                    let selected = root.select(false, &mut rng);
                    let (exposed, tactical_pair) =
                        self_play_opening_pair(&config, &battle, &root, selected)?;
                    if let LabReanalysis::ValueForks {
                        rollout_simulations,
                    } = mode
                    {
                        if let Some([safe, chosen]) = tactical_pair {
                            let rollout = |i: usize| {
                                self_play_value_fork(
                                    &config,
                                    battle.clone(),
                                    &seen,
                                    SelfPlayFork {
                                        action: root.edges[i].action,
                                        side: SelfPlaySide::Defence,
                                        ply,
                                        simulations: rollout_simulations,
                                        force_reply: true,
                                        defender: None,
                                    },
                                    models,
                                )
                            };
                            positions.push(json!({ "ply": ply, "chosen": rollout(chosen)?, "safe": rollout(safe)? }));
                        }
                    } else {
                        let actions: Vec<_> = root.edges.iter().map(|edge| edge.action).collect();
                        positions.push(json!({
                        "ply": ply, "units": units, "side": side, "actions": actions,
                        "visits": visits, "selected": selected, "immediate_loss": exposed,
                        "tactical_pair": tactical_pair,
                        }));
                    }
                } else if let Some(horizon) = spatial {
                    let end = game.decisions.len();
                    let depth = if game.attacker_value.is_some_and(|v| v == side.sign())
                        && ply >= end.saturating_sub(8)
                    {
                        horizon.min(SELF_PLAY_PLY_LIMIT - ply)
                    } else {
                        1
                    };
                    let proof =
                        self_play_proven_actions(&config, &battle, side, &root, &mut seen, depth)?;
                    positions.push(spatial_policy_row(
                        &config,
                        &battle,
                        side,
                        ply,
                        &root,
                        proof.as_ref(),
                    ));
                    if !saved_replies && let Some((remaining @ 3.., ref actions)) = proof {
                        let first = root.edges[actions[0]].action;
                        let mut defended = battle.clone();
                        self_play_apply(&config, &mut defended, side, first)?;
                        let mut replies = self_play_candidates(&config, &defended, side.other());
                        replies.sort_by(|a, b| b.prior.total_cmp(&a.prior));
                        let mut branch_history = seen.clone();
                        *branch_history
                            .entry(self_play_position(&defended, side.other()))
                            .or_default() += 1;
                        for reply in replies.into_iter().take(2) {
                            let mut after = defended.clone();
                            self_play_apply(&config, &mut after, side.other(), reply.action)?;
                            if self_play_terminal(&after).is_some() {
                                continue;
                            }
                            let mut history = branch_history.clone();
                            *history.entry(self_play_position(&after, side)).or_default() += 1;
                            let (mut branch, _) = self_play_root(
                                &config,
                                &after,
                                side,
                                SelfPlayNode::default(),
                                Some(policy),
                                false,
                                &mut rng,
                            );
                            let mut search = SelfPlaySearch {
                                config: &config,
                                history: &mut history,
                                value: Some(value),
                                reply_policy: None,
                                gumbel_interior: false,
                                verify_replies: false,
                                solve_terminal: false,
                                depth_limit: SELF_PLAY_DEPTH,
                                depth_trace: None,
                                recorded_history: None,
                            };
                            for _ in 0..simulations {
                                branch.search(&after, side, SELF_PLAY_DEPTH, &mut search)?;
                            }
                            let continuation = self_play_proven_actions(
                                &config,
                                &after,
                                side,
                                &branch,
                                &mut history,
                                remaining - 2,
                            )?;
                            if let Some(proof) = &continuation {
                                let mut row = spatial_policy_row(
                                    &config,
                                    &after,
                                    side,
                                    ply + 2,
                                    &branch,
                                    Some(proof),
                                );
                                row["reply"] = json!([first, reply.action]);
                                positions.push(row);
                            }
                        }
                        saved_replies = true;
                    }
                } else {
                    positions.push(json!({"ply": ply, "visits": visits}));
                }
            } else if explore {
                let count = turn
                    .actions
                    .as_ref()
                    .map(Vec::len)
                    .or(turn.root_actions)
                    .ok_or_else(inconsistent)?;
                for _ in 0..count {
                    rng.uniform();
                }
            }
            if explore {
                rng.uniform(); // The recorded move was sampled once from the original visits.
            }
            self_play_apply(&config, &mut battle, side, action)?;
            battle.visuals.clear();
            battle.log.clear();
        }
        let mut result = json!({
            "battle_number": game.battle_number,
            "variation": game.variation,
            "objective": game.objective,
            "simulations": simulations,
            "positions": positions,
        });
        if mobility {
            result["layout"] = json!(game.layout);
        }
        if pvp_export {
            let payout = raid_official_payout(&config, &battle);
            if let Some(payout) = payout {
                if game.pvp_score.as_ref().is_none_or(|score| {
                    score.stars != payout.stars || score.honor != Some(payout.honor)
                }) {
                    return Err(format!(
                        "PvP settlement mismatch in battle {}",
                        game.battle_number
                    ));
                }
                result["stars"] = json!(payout.stars);
                result["honor"] = json!(payout.honor);
            } else if mode == LabReanalysis::PvpValue {
                // Keep archive counts while withholding labels from incomplete games.
                result["positions"] = json!([]);
            }
            result["payout"] = json!(payout);
        }
        if plan_replay.is_some() {
            for sample in &mut plan_samples {
                if sample.aux.is_none() && self_play_terminal(&battle).is_some() {
                    sample.observe(&battle);
                }
            }
            result["format"] = json!("warzone-raid-plan-replay-v1");
            result["layout"] = json!(game.layout);
            result["trajectory"] = json!(plan_samples);
            result["forks"] = json!(plan_forks);
        }
        if board_teacher.is_some() {
            result["layout"] = json!(game.layout);
            result["aux"] = json!([
                lab_headquarters(&battle)
                    .map_or(0., |u| f64::from(u.hp) / f64::from(u.hp_max.max(1))),
                1. - battle.own().len() as f64 / initial_troops[0].max(1) as f64,
                1. - battle.attackers().0.len() as f64 / initial_troops[1].max(1) as f64,
            ]);
        }
        if finish_proofs {
            result["format"] = json!("warzone-pvp-finish-proofs-v1");
            result["layout"] = json!(game.layout);
        }
        if settlement_policy {
            result["format"] = json!("warzone-pvp-settlement-policy-v1");
            result["layout"] = json!(game.layout);
        }
        if sustained_fire {
            result["format"] = json!("warzone-pvp-sustained-fire-v2");
            result["layout"] = json!(game.layout);
        }
        if let Some(rollout) = withdrawal_rollout {
            result["format"] = json!("warzone-pvp-withdrawal-forks-v1");
            result["layout"] = json!(game.layout);
            result["rollout_simulations"] = json!(rollout);
            result["terminal"] = json!(self_play_terminal(&battle).is_some());
            result["counts"] = json!({
                "attacking_turns": withdrawal_counts[0],
                "legal_exit": withdrawal_counts[1],
                "lone_raider_exit": withdrawal_counts[2],
                "recorded_exits": withdrawal_counts[3],
                "alternative_attempts": withdrawal_counts[4],
            });
        }
        if let Some(rollout) = pvp_branches {
            result["format"] = json!("warzone-pvp-branches-v1");
            result["layout"] = json!(game.layout);
            result["rollout_simulations"] = json!(rollout);
        }
        if let Some(((_, deep, rollout, tactical), _)) = attack_forks {
            result["format"] = json!("warzone-pvp-attack-forks-v1");
            result["layout"] = json!(game.layout);
            result["deep_simulations"] = json!(deep);
            result["rollout_simulations"] = json!(rollout);
            result["tactical"] = json!(tactical);
        }
        if let Some(([_, deep], [rollout, confirm])) = depth_forks {
            result["format"] = json!("warzone-pvp-depth-forks-v2");
            result["layout"] = json!(game.layout);
            result["deep_simulations"] = json!(deep);
            result["rollout_simulations"] = json!(rollout);
            result["confirm_simulations"] = json!(confirm);
        }
        if spatial.is_some() {
            result["layout"] = json!(game.layout);
            result["format"] = json!("warzone-spatial-policy-positions-v1");
        }
        if reply_value {
            result["layout"] = json!(game.layout);
            result["format"] = json!("warzone-reply-value-v1");
        }
        if let LabReanalysis::ValueForks {
            rollout_simulations,
        } = mode
        {
            result["format"] = json!("warzone-value-forks-v1");
            result["rollout_simulations"] = json!(rollout_simulations);
            result["suite"] = json!(game.suite);
            result["layout"] = json!(game.layout);
            result["seed"] = json!(seed);
        }
        serde_json::to_writer(&mut output, &result).map_err(|e| e.to_string())?;
        output.write_all(b"\n").map_err(|e| e.to_string())?;
    }
    output.flush().map_err(|e| e.to_string())
}

pub struct LabSelfPlay<'a> {
    pub battles: usize,
    pub start_at: usize,
    pub seed: usize,
    pub random_deployment: bool,
    pub compact: bool,
    pub policy_openings: bool,
    pub simulations: usize,
    pub search_depth: Option<usize>,
    pub opponent_depth: Option<usize>,
    pub search_audit: bool,
    pub short_refutations: bool,
    pub alpha_beta_nodes: Option<usize>,
    pub alpha_beta_width: usize,
    pub adaptive_simulations: Option<usize>,
    pub tactical_root: bool,
    pub finish_guard: bool,
    pub defence_hybrid: bool,
    pub policy_replies: bool,
    pub verify_replies: bool,
    pub solve_terminal: bool,
    pub gumbel_actions: Option<usize>,
    pub gumbel_interior: bool,
    pub gumbel_noise: f64,
    pub opponent_simulations: Option<usize>,
    pub opponent_rules: bool,
    pub opponent_checkpoint: Option<&'a Checkpoint>,
    pub candidate_checkpoint: Option<&'a Checkpoint>,
    pub value_model: Option<&'a LabSelfPlayValue>,
    pub opponent_value_model: Option<&'a LabSelfPlayValue>,
    pub policy_model: Option<&'a LabSelfPlayPolicy>,
    pub opponent_policy_model: Option<&'a LabSelfPlayPolicy>,
    pub suite: LabSuite,
    pub objective: LabObjective,
    pub directory: &'a std::path::Path,
}

pub fn run_lab_self_play(scene: &crate::Scene, settings: LabSelfPlay<'_>) -> Result<Value, String> {
    use std::io::Write;

    let LabSelfPlay {
        battles,
        start_at,
        seed,
        random_deployment,
        compact,
        policy_openings,
        simulations,
        search_depth,
        opponent_depth,
        search_audit,
        short_refutations,
        alpha_beta_nodes,
        alpha_beta_width,
        adaptive_simulations,
        tactical_root,
        finish_guard,
        defence_hybrid,
        policy_replies,
        verify_replies,
        solve_terminal,
        gumbel_actions,
        gumbel_interior,
        gumbel_noise,
        opponent_simulations,
        opponent_rules,
        opponent_checkpoint,
        candidate_checkpoint,
        value_model,
        opponent_value_model,
        policy_model,
        opponent_policy_model,
        suite,
        objective,
        directory,
    } = settings;
    let last_battle = start_at
        .checked_add(battles.saturating_sub(1))
        .ok_or("Self-play battle numbers are out of range")?;
    if battles == 0
        || start_at == 0
        || simulations == 0
        || opponent_simulations == Some(0)
        || seed.checked_add(last_battle).is_none()
    {
        return Err(
            "Use a positive battle count and simulation budget, and a seed in range".into(),
        );
    }
    let planned_opponent = opponent_rules || opponent_checkpoint.is_some();
    if [search_depth, opponent_depth]
        .into_iter()
        .flatten()
        .any(|depth| !(1..=SELF_PLAY_PLY_LIMIT).contains(&depth))
    {
        return Err("Use a search depth between 1 and the battle ply limit".into());
    }
    if candidate_checkpoint.is_some()
        && (!opponent_rules || value_model.is_some() || policy_model.is_some())
    {
        return Err("A candidate checkpoint needs a rules opponent and no MCTS models".into());
    }
    if (opponent_rules && opponent_checkpoint.is_some())
        || (planned_opponent
            && (opponent_simulations.is_some()
                || opponent_value_model.is_some()
                || opponent_policy_model.is_some()
                || opponent_depth.is_some()))
    {
        return Err("Choose one opponent, rules, a checkpoint or a search budget".into());
    }
    let paired = planned_opponent
        || opponent_simulations.is_some()
        || opponent_value_model.is_some()
        || opponent_policy_model.is_some()
        || opponent_depth.is_some();
    let board_teacher_match = [value_model, opponent_value_model]
        .into_iter()
        .flatten()
        .any(|model| model.teacher_worker.is_some());
    if board_teacher_match
        && (objective != LabObjective::Pvp
            || alpha_beta_nodes.is_some()
            || gumbel_actions.is_some()
            || verify_replies
            || solve_terminal
            || policy_replies)
    {
        return Err("The board teacher uses PvP PUCT".into());
    }
    if defence_hybrid && (!paired || objective != LabObjective::Pvp || value_model.is_none()) {
        return Err("The defence hybrid needs a paired PvP match with a Value model".into());
    }
    if finish_guard && (!paired || objective != LabObjective::Pvp || candidate_checkpoint.is_some())
    {
        return Err("The finish guard needs a paired PvP search match".into());
    }
    if alpha_beta_nodes.is_some_and(|nodes| {
        !paired
            || candidate_checkpoint.is_some()
            || nodes < alpha_beta_width
            || !(1..=64).contains(&alpha_beta_width)
            || tactical_root
            || short_refutations
            || solve_terminal
            || verify_replies
            || gumbel_actions.is_some()
            || adaptive_simulations.is_some()
            || policy_replies
    }) {
        return Err(
            "Alpha-Beta needs a paired match, width 1–64 and enough nodes for the first iteration"
                .into(),
        );
    }
    if solve_terminal && (!paired || gumbel_actions.is_some() || candidate_checkpoint.is_some()) {
        return Err("Terminal proofs require a paired PUCT match".into());
    }
    if adaptive_simulations
        .is_some_and(|cap| cap <= simulations || !paired || candidate_checkpoint.is_some())
    {
        return Err(
            "Adaptive simulations require an MCTS candidate in a paired match and a cap above the base budget".into(),
        );
    }
    if verify_replies && (!paired || candidate_checkpoint.is_some() || gumbel_actions.is_some()) {
        return Err("Verified replies require a paired PUCT match".into());
    }
    if short_refutations && (!paired || candidate_checkpoint.is_some() || gumbel_actions.is_some())
    {
        return Err("Short refutations require a paired PUCT match".into());
    }
    if objective == LabObjective::Pvp && (solve_terminal || short_refutations || verify_replies) {
        return Err("Binary win probes are unavailable with graded PvP rewards".into());
    }
    if tactical_root && (!paired || candidate_checkpoint.is_some()) {
        return Err("The tactical root requires an MCTS candidate in a paired match".into());
    }
    if policy_replies && (!paired || policy_model.is_none() || gumbel_interior) {
        return Err(
            "Policy replies require a candidate policy and PUCT inside a paired match".into(),
        );
    }
    if gumbel_actions.is_some_and(|count| {
        count == 0
            || !paired
            || candidate_checkpoint.is_some()
            || tactical_root
            || adaptive_simulations.is_some()
    }) {
        return Err(
            "Gumbel search requires an MCTS candidate with a fixed budget in a paired match".into(),
        );
    }
    if !gumbel_noise.is_finite()
        || gumbel_noise < 0.
        || (gumbel_actions.is_none() && (gumbel_interior || gumbel_noise != 0.))
    {
        return Err(
            "Use a nonnegative noise scale and enable --gumbel-actions for Gumbel options".into(),
        );
    }
    let gumbel = gumbel_actions.map(|actions| {
        json!({
            "actions": actions, "interior": gumbel_interior, "noise": gumbel_noise,
        })
    });
    if compact && !random_deployment {
        return Err("Compact self-play needs reproducible random deployment".into());
    }
    if compact && paired {
        return Err("Compact output is available for self-play training games".into());
    }
    if paired && (start_at.is_multiple_of(2) || !battles.is_multiple_of(2)) {
        return Err(
            "A paired comparison needs an odd starting battle and an even battle count".into(),
        );
    }
    let layouts: &[_] = match suite {
        LabSuite::Curriculum => &[LabLayout::Open, LabLayout::Gate, LabLayout::TwoLanes],
        LabSuite::Expanded | LabSuite::Matchups | LabSuite::Varied | LabSuite::Arena => &[
            LabLayout::Open,
            LabLayout::Gate,
            LabLayout::TwoLanes,
            LabLayout::Breach,
            LabLayout::Salient,
        ],
        LabSuite::Validation => &[LabLayout::Courtyard, LabLayout::Coast],
        LabSuite::Blind => &[LabLayout::Switchback, LabLayout::Wide],
        LabSuite::Mixed | LabSuite::ArenaMixed | LabSuite::Dense | LabSuite::Garrison | LabSuite::FullGarrison => &[
            LabLayout::Courtyard,
            LabLayout::Coast,
            LabLayout::Switchback,
            LabLayout::Wide,
        ],
        _ => return Err(
            "Self-play supports curriculum, expanded, matchups, varied, validation, blind, mixed, arena, arena_mixed, dense, garrison and full_garrison"
                .into(),
        ),
    };
    let mut writer = lab_export_file(&directory.join("games.jsonl")).map_err(|e| e.to_string())?;
    let mut outcomes = BTreeMap::new();
    let mut terminations = BTreeMap::new();
    let mut positions = 0;
    let mut completed_positions = 0;
    let mut search_visits = 0;
    let mut comparison = BTreeMap::new();
    let mut comparison_by_side = BTreeMap::<SelfPlaySide, BTreeMap<&str, usize>>::new();
    let mut rules_rejections = 0;
    let mut hybrid_checks = 0;
    let mut hybrid_changes = 0;
    let mut search_times = [Vec::new(), Vec::new(), Vec::new()];
    let mut depth_stats = BTreeMap::<&str, SelfPlayDepthStats>::new();
    let mut refutations = BTreeMap::<SelfPlaySide, SelfPlayRefutations>::new();
    let mut alpha_beta = BTreeMap::<SelfPlaySide, SelfPlayAlphaBetaStats>::new();
    let mut adaptive_counts = BTreeMap::<usize, usize>::new();
    let started = std::time::Instant::now();
    for number in start_at..=last_battle {
        let offset = number - 1;
        // Use the same opening for both assignments of controllers.
        let game = if paired { offset / 2 } else { offset };
        let layout = layouts[game % layouts.len()];
        let variation = seed + game / layouts.len();
        let game_seed = (seed as u64).rotate_left(29) ^ game as u64;
        let (mut config, mut battle) = lab_start(
            scene,
            variation,
            None,
            layout,
            objective,
            suite,
            random_deployment.then_some(game_seed ^ 0xd1b5_4a32_d192_ed03),
        )?;
        config.lab_split_turns = true;
        config.lab_objective = Some(objective);
        let mission = &config.missions[crate::online::RAID];
        let mut rng = SelfPlayRng(game_seed);
        let mut decisions = Vec::new();
        let mut finish_guard_changes = 0;
        let mut seen = BTreeMap::<SelfPlayPosition, u8>::new();
        let mut side = SelfPlaySide::Attack;
        let mut repeated = false;
        let mut next_root = SelfPlayNode::default();
        let mut candidate_planner = SelfPlayPlanner::default();
        let mut opponent_planner = SelfPlayPlanner::default();
        let mut replay = ([1, 100, 1_000, 10_000, 100_000, 1_000_000].contains(&number)
            || (paired && number - start_at < 2))
            .then(|| {
                json!({
                    "format": "warzone-native-raid-replay-v1",
                    "battle_number": number,
                    "suite": suite,
                    "objective": objective,
                    "layout": layout,
                    "coordinate_offset": OFFSET,
                    "projection": scene.projection,
                    "asset_provenance": scene.provenance,
                    "mission": mission,
                    "initial": battle,
                    "turns": [],
                })
            });
        let candidate_side = if offset % 2 == 0 {
            SelfPlaySide::Attack
        } else {
            SelfPlaySide::Defence
        };
        let budget_for = |side| {
            if side == candidate_side {
                if candidate_checkpoint.is_some() {
                    0
                } else {
                    simulations
                }
            } else if planned_opponent {
                0
            } else {
                opponent_simulations.unwrap_or(simulations)
            }
        };
        let opening_value =
            value_model.map(|model| model.value(&config, &battle, SelfPlaySide::Attack));
        let duel = planned_opponent
            || adaptive_simulations.is_some()
            || tactical_root
            || gumbel.is_some()
            || paired && (value_model.is_some() || policy_model.is_some())
            || opponent_value_model.is_some()
            || opponent_policy_model.is_some();
        let controllers = duel.then(|| {
            let candidate = if candidate_checkpoint.is_some() {
                "checkpoint"
            } else if alpha_beta_nodes.is_some() {
                "alpha_beta"
            } else if policy_model.is_some() {
                "policy_mcts"
            } else if value_model.is_some() {
                "value_mcts"
            } else {
                "material_mcts"
            };
            let opponent = if opponent_checkpoint.is_some() {
                "checkpoint"
            } else if opponent_rules {
                "rules"
            } else if opponent_policy_model.is_some() {
                "policy_mcts"
            } else if opponent_value_model.is_some() {
                "value_mcts"
            } else {
                "material_mcts"
            };
            let (attack, defence) = if candidate_side == SelfPlaySide::Attack {
                (candidate, opponent)
            } else {
                (opponent, candidate)
            };
            let attack = if objective != LabObjective::Elimination
                && matches!(attack, "checkpoint" | "rules")
            {
                "raid_script"
            } else {
                attack
            };
            json!({"attack": attack, "defence": defence})
        });
        for ply in 0..SELF_PLAY_PLY_LIMIT {
            let position = self_play_position(&battle, side);
            let count = seen.entry(position.clone()).or_default();
            *count += 1;
            if *count == 3 {
                repeated = true;
                break;
            }
            let budget = budget_for(side);
            let (action, actions, visits, selected) = if budget == 0 {
                next_root = SelfPlayNode::default();
                let (planner, checkpoint) = if side == candidate_side {
                    (&mut candidate_planner, candidate_checkpoint)
                } else {
                    (&mut opponent_planner, opponent_checkpoint)
                };
                let action = planner.play(&config, &mut battle, side, checkpoint)?;
                (action, vec![action], vec![0], 0)
            } else {
                let explore = !paired && ply < 10;
                let planning_started = (policy_model.is_some() || opponent_policy_model.is_some())
                    .then(std::time::Instant::now);
                let model = if !paired || side == candidate_side {
                    value_model
                } else {
                    opponent_value_model
                };
                let candidate = !paired || side == candidate_side;
                let depth_limit = (if candidate {
                    search_depth
                } else {
                    opponent_depth
                })
                .unwrap_or(SELF_PLAY_DEPTH);
                let alpha_beta_budget = alpha_beta_nodes.filter(|_| candidate);
                let mut trace = (search_audit && alpha_beta_budget.is_none())
                    .then(|| SelfPlayDepthTrace::new(depth_limit));
                let policy = if candidate {
                    policy_model
                } else {
                    opponent_policy_model
                };
                let (mut root, probabilities) = self_play_root(
                    &config,
                    &battle,
                    side,
                    std::mem::take(&mut next_root),
                    policy,
                    explore,
                    &mut rng,
                );
                self_play_board_teacher(&config, &battle, side, &mut root.edges, model)?;
                if let (Some(policy), Some(probabilities), Some(replay)) =
                    (policy, probabilities, &mut replay)
                    && replay.get("first_policy").is_none()
                {
                    replay["first_policy"] = json!({"ply": ply, "probabilities": probabilities, "training_battles": policy.training_battles});
                }
                let gumbel_candidate = gumbel_actions.filter(|_| candidate);
                let mut search = SelfPlaySearch {
                    config: &config,
                    history: &mut seen,
                    value: model,
                    reply_policy: policy.filter(|_| policy_replies && candidate),
                    gumbel_interior: gumbel_candidate.is_some() && gumbel_interior,
                    verify_replies: verify_replies && candidate,
                    solve_terminal: solve_terminal && candidate,
                    depth_limit,
                    depth_trace: trace.as_mut(),
                    recorded_history: None,
                };
                let selected = if let Some(nodes) = alpha_beta_budget {
                    self_play_alpha_beta(
                        &battle,
                        side,
                        &mut root,
                        &mut search,
                        nodes,
                        alpha_beta_width,
                        alpha_beta.entry(side).or_default(),
                    )?
                } else if let Some(actions) = gumbel_candidate {
                    let schedule = self_play_gumbel_schedule(budget, actions.min(root.edges.len()));
                    let noise = if gumbel_noise == 0. {
                        vec![0.; root.edges.len()]
                    } else {
                        root.edges
                            .iter()
                            .map(|_| -gumbel_noise * (-rng.uniform().ln()).ln())
                            .collect()
                    };
                    root.gumbel_root_search(&battle, side, &schedule, &noise, &mut search)?
                } else {
                    if search.solve_terminal
                        && let Some(index) = root.immediate_winner(&config, &battle, side)?
                    {
                        root.visit(index, &battle, side, depth_limit, &mut search)?;
                    } else if tactical_root && candidate && budget >= 8 {
                        let choices = self_play_root_representatives(
                            &battle,
                            side,
                            &root.edges,
                            (budget / 8).min(4),
                        );
                        for index in choices {
                            // The first visit applies our action. The second
                            // evaluates the opponent's highest-prior reply.
                            root.visit(index, &battle, side, depth_limit, &mut search)?;
                            root.visit(index, &battle, side, depth_limit, &mut search)?;
                        }
                    }
                    for _ in root.visits..budget {
                        root.search(&battle, side, depth_limit, &mut search)?;
                    }
                    if let Some(cap) = adaptive_simulations.filter(|_| candidate) {
                        let critical = self_play_under_pressure(&battle, side);
                        while root.visits < cap
                            && root.needs_more_search(side, critical, root.visits == budget)
                        {
                            let next = root.visits.saturating_mul(2).min(cap);
                            for _ in root.visits..next {
                                root.search(&battle, side, depth_limit, &mut search)?;
                            }
                        }
                        *adaptive_counts.entry(root.visits).or_default() += 1;
                    }
                    let choice = root.select(explore, &mut rng);
                    if explore {
                        choice
                    } else {
                        self_play_tempo_choice(&config, side, &root, choice, model)
                    }
                };
                let selected = if short_refutations && candidate && ply + 4 <= SELF_PLAY_PLY_LIMIT {
                    self_play_check_refutation(
                        &battle,
                        side,
                        &root,
                        selected,
                        &mut search,
                        refutations.entry(side).or_default(),
                    )?
                } else {
                    selected
                };
                let selected = if defence_hybrid && candidate && side == SelfPlaySide::Defence {
                    let (choice, checked) = self_play_hybrid_defence(
                        &config,
                        &battle,
                        &root,
                        selected,
                        &mut candidate_planner,
                        model,
                    )?;
                    hybrid_checks += usize::from(checked);
                    hybrid_changes += usize::from(choice != selected);
                    choice
                } else {
                    selected
                };
                let selected = if finish_guard && candidate {
                    let original = root.edges[selected].action;
                    let guarded = pvp_guarded_action(&config, &battle, side, original)?;
                    if guarded != original {
                        finish_guard_changes += 1;
                        root.edges
                            .iter()
                            .position(|edge| edge.action == guarded)
                            .ok_or("The legal withdrawal is missing from the search root")?
                    } else {
                        selected
                    }
                } else {
                    selected
                };
                let action = root.edges[selected].action;
                if let Some(started) = planning_started {
                    let label = if policy.is_none() {
                        0
                    } else if candidate {
                        1
                    } else {
                        2
                    };
                    search_times[label].push(started.elapsed().as_secs_f64() * 1_000.);
                }
                if let Some(trace) = trace {
                    let label = match (candidate, side) {
                        (true, SelfPlaySide::Attack) => "candidate_attack",
                        (true, SelfPlaySide::Defence) => "candidate_defence",
                        (false, SelfPlaySide::Attack) => "opponent_attack",
                        (false, SelfPlaySide::Defence) => "opponent_defence",
                    };
                    depth_stats.entry(label).or_default().record(&trace, &root);
                }
                search_visits += root.visits;
                self_play_apply(&config, &mut battle, side, action)?;
                if !board_teacher_match
                    && let Some(SelfPlayTransition::Position(mut child)) =
                        root.edges[selected].transition.take()
                {
                    child.node.reset_search();
                    next_root = child.node;
                }
                (
                    action,
                    root.edges.iter().map(|edge| edge.action).collect(),
                    root.edges.iter().map(|edge| edge.visits).collect(),
                    selected,
                )
            };
            decisions.push(SelfPlayDecision {
                side,
                units: position.1,
                actions,
                visits,
                selected,
            });
            if side == candidate_side && planned_opponent {
                opponent_planner.observe(&battle);
            } else if side != candidate_side && (candidate_checkpoint.is_some() || defence_hybrid) {
                candidate_planner.observe(&battle);
            }
            if let Some(replay) = &mut replay {
                replay["turns"].as_array_mut().unwrap().push(json!({
                    "side": side, "action": action, "state": battle, "events": battle.visuals,
                }));
            }
            battle.visuals.clear();
            battle.log.clear();
            if battle.result.is_some() {
                break;
            }
            side = side.other();
        }
        let terminal = self_play_terminal(&battle);
        let value = terminal.or((repeated && objective != LabObjective::Pvp).then_some(0.));
        let result = match battle.result.as_deref() {
            Some(result) => result,
            None if repeated => "repetition",
            None => "turn_limit",
        };
        let termination = match terminal {
            Some(_) if objective == LabObjective::Elimination => "elimination",
            Some(1.) if objective == LabObjective::Pvp => {
                if decisions
                    .last()
                    .is_some_and(|turn| turn.actions[turn.selected] == SelfPlayAction::Finish)
                {
                    "pvp_withdrawal"
                } else {
                    "three_stars"
                }
            }
            Some(1.) if battle.pvp_score().is_some_and(|score| score.headquarters) => {
                "headquarters"
            }
            Some(1.) => "garrison",
            Some(_) => "attackers_defeated",
            None => result,
        };
        *outcomes.entry(result.to_owned()).or_insert(0usize) += 1;
        *terminations.entry(termination.to_owned()).or_insert(0usize) += 1;
        positions += decisions.len();
        if value.is_some() {
            completed_positions += decisions.len();
        }
        if paired {
            let score = terminal.map(|value| value * candidate_side.sign());
            let label = match score {
                Some(value) if value > 0. => "wins",
                Some(_) => "losses",
                None if repeated => "draws",
                None => "turn_limit",
            };
            *comparison.entry(label).or_insert(0usize) += 1;
            *comparison_by_side
                .entry(candidate_side)
                .or_default()
                .entry(label)
                .or_default() += 1;
        }
        let rejected = candidate_planner.rejected_actions + opponent_planner.rejected_actions;
        rules_rejections += rejected;
        let settlement = if objective == LabObjective::Pvp {
            raid_official_payout(&config, &battle)
        } else {
            None
        };
        let compact_game = compact && replay.is_none();
        let game = SelfPlayGame {
            attacker_value: value,
            battle_number: number,
            candidate_simulation_cap: adaptive_simulations,
            tactical_root: tactical_root.then_some(true),
            finish_guard_changes: finish_guard.then_some(finish_guard_changes),
            candidate_policy_replies: policy_replies.then_some(true),
            candidate_verified_replies: verify_replies.then_some(true),
            candidate_gumbel: gumbel.as_ref(),
            candidate_side: duel.then_some(candidate_side),
            controllers: controllers.as_ref(),
            coordinate_offset: OFFSET,
            decisions: if compact_game {
                self_play_compact_decisions(&decisions, policy_openings)
            } else {
                SelfPlayRecordedDecisions::Full(&decisions)
            },
            fog: mission.fog,
            format: if duel {
                "warzone-self-play-duel-v1"
            } else if compact_game {
                "warzone-self-play-v2"
            } else {
                "warzone-self-play-v1"
            },
            layout,
            objective,
            obstacles: &mission.obstacles,
            opening_value,
            opponent_value_training_battles: opponent_value_model
                .map(|opponent| opponent.training_battles),
            pvp_score: if objective == LabObjective::Pvp
                || (search_audit && objective != LabObjective::Elimination)
            {
                battle.pvp_score().map(|score| SelfPlayPvpScore {
                    stars: settlement.map_or(score.stars, |payout| payout.stars),
                    destroyed: score.destroyed,
                    eligible: score.total,
                    headquarters: score.headquarters,
                    honor: settlement.map(|payout| payout.honor),
                })
            } else {
                None
            },
            result,
            rules_rejected_actions: duel.then_some(rejected),
            simulation_budgets: SelfPlayBudgets {
                attack: budget_for(SelfPlaySide::Attack),
                defence: budget_for(SelfPlaySide::Defence),
            },
            suite,
            termination,
            terrain: &mission.map_data,
            units: battle.units.iter().map(SelfPlayUnit::from).collect(),
            variation,
        };
        serde_json::to_writer(&mut writer, &game).map_err(|e| e.to_string())?;
        writer.write_all(b"\n").map_err(|e| e.to_string())?;
        if let Some(mut replay) = replay {
            replay["result"] = result.into();
            replay["attacker_value"] = json!(value);
            if let Some(cap) = adaptive_simulations {
                replay["candidate_simulation_cap"] = json!(cap);
            }
            if tactical_root {
                replay["tactical_root"] = json!(true);
            }
            if policy_replies {
                replay["candidate_policy_replies"] = json!(true);
            }
            if verify_replies {
                replay["candidate_verified_replies"] = json!(true);
            }
            if let Some(settings) = &gumbel {
                replay["candidate_gumbel"] = settings.clone();
            }
            if objective != LabObjective::Elimination {
                replay["termination"] = termination.into();
            }
            if duel {
                replay["controllers"] = json!(controllers);
            }
            if let Some(opponent) = opponent_value_model {
                let candidate = value_model.map(|model| model.training_battles);
                let (attack, defence) = if candidate_side == SelfPlaySide::Attack {
                    (candidate, Some(opponent.training_battles))
                } else {
                    (Some(opponent.training_battles), candidate)
                };
                replay["value_training_battles"] = json!({"attack": attack, "defence": defence});
            }
            let file = directory.join(format!("raid-{number:06}.json"));
            serde_json::to_writer(lab_export_file(&file).map_err(|e| e.to_string())?, &replay)
                .map_err(|e| e.to_string())?;
        }
        if number % 100 == 0 {
            writer.flush().map_err(|e| e.to_string())?;
            eprintln!("self_play {number}/{last_battle}: {outcomes:?}");
        }
    }
    writer.flush().map_err(|e| e.to_string())?;
    let elapsed = started.elapsed().as_secs_f64();
    let mut planning_time = BTreeMap::new();
    for (label, samples) in ["heuristic", "policy", "opponent_policy"]
        .into_iter()
        .zip(&mut search_times)
    {
        if !samples.is_empty() {
            samples.sort_by(f64::total_cmp);
            planning_time.insert(
                label,
                json!({
                    "decisions": samples.len(),
                    "mean_ms": samples.iter().sum::<f64>() / samples.len() as f64,
                    "p95_ms": samples[(samples.len() - 1) * 95 / 100],
                }),
            );
        }
    }
    let mut report = json!({
        "suite": suite, "objective": objective, "seed": seed, "battles": battles,
        "first_battle": start_at, "last_battle": last_battle, "random_deployment": random_deployment,
        "asset_provenance": scene.provenance,
        "simulations_per_decision": simulations, "opponent_simulations": opponent_simulations,
        "adaptive_search": adaptive_simulations.map(|cap| json!({
            "cap": cap, "decisions_by_visits": adaptive_counts,
        })),
        "tactical_root": tactical_root,
        "candidate_policy_replies": policy_replies,
        "candidate_verified_replies": verify_replies,
        "candidate_solve_terminal": solve_terminal,
        "candidate_gumbel": gumbel,
        "outcomes": outcomes, "terminations": terminations,
        "positions": positions, "value_positions": completed_positions,
        "search_visits": search_visits, "ply_limit": SELF_PLAY_PLY_LIMIT,
        "elapsed_seconds": elapsed, "battles_per_second": battles as f64 / elapsed,
        "comparison": comparison,
        "comparison_by_side": comparison_by_side,
        "opponent_rules": opponent_rules,
        "rules_rejected_actions": rules_rejections,
        "opponent_checkpoint": opponent_checkpoint.map(|checkpoint| json!({
            "format": checkpoint.format, "epoch": checkpoint.epoch, "branches": checkpoint.search_limit(),
        })),
        "candidate_checkpoint": candidate_checkpoint.map(|checkpoint| json!({
            "format": checkpoint.format, "epoch": checkpoint.epoch, "branches": checkpoint.search_limit(),
        })),
        "value_training_battles": value_model.map(|model| model.training_battles),
        "opponent_value_training_battles": opponent_value_model.map(|model| model.training_battles),
        "policy_training_battles": policy_model.map(|model| model.training_battles),
        "opponent_policy_training_battles": opponent_policy_model.map(|model| model.training_battles),
        "policy_prior_weight": policy_model.map(|_| SELF_PLAY_POLICY_WEIGHT),
        "planning_time": planning_time,
    });
    if search_audit || search_depth.is_some() || opponent_depth.is_some() {
        report["search_depth"] = json!(search_depth.unwrap_or(SELF_PLAY_DEPTH));
        report["opponent_depth"] = json!(opponent_depth.unwrap_or(SELF_PLAY_DEPTH));
    }
    if defence_hybrid {
        report["defence_hybrid"] = json!({"checks": hybrid_checks, "changes": hybrid_changes});
    }
    if board_teacher_match {
        report["board_teacher"] = json!({"tree_reused_between_turns": false});
        if value_model.is_some_and(|model| model.board_teacher_root_policy)
            || opponent_value_model.is_some_and(|model| model.board_teacher_root_policy)
        {
            report["board_teacher"]["root_policy"] = json!({
                "candidate": value_model.is_some_and(|model| model.board_teacher_root_policy),
                "opponent": opponent_value_model.is_some_and(|model| model.board_teacher_root_policy),
            });
        }
    }
    if search_audit {
        report["search_depth_by_controller"] = json!(depth_stats);
    }
    if short_refutations {
        report["short_refutations"] = json!(refutations);
    }
    if let Some(nodes) = alpha_beta_nodes {
        report["alpha_beta"] =
            json!({"node_budget": nodes, "width": alpha_beta_width, "by_side": alpha_beta});
    }
    let mut report_file =
        lab_export_file(&directory.join("report.json")).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut report_file, &report).map_err(|e| e.to_string())?;
    report_file.flush().map_err(|e| e.to_string())?;
    Ok(report)
}
