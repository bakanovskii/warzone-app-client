//! Deterministic PvP garrison tactics. No new persistent battle fields: the
//! server and local client plan from the same projected turn and collision map.
use super::*;
use std::{cmp::Reverse, collections::BinaryHeap};

impl Battle {
    pub(super) fn tactical_pvp_turn(&mut self, c: &Config) {
        #[cfg(not(target_os = "emscripten"))]
        let started = (!c.lab_rollout).then(std::time::Instant::now);
        // Player movement and damage have been queued, not executed yet.
        // Defenders must react to the arriving unit and its surviving HP.
        let mut projected = self.clone();
        projected.queue.clear();
        projected.visuals.clear();
        projected.pending_deaths.clear();
        let mut player_hits = Vec::new();
        for q in &self.queue {
            match q {
                Queued::Move { u, end, .. } if projected.units[*u].hp > 0 => {
                    projected.units[*u].x = end[0] as f64;
                    projected.units[*u].y = end[1] as f64;
                    projected.units[*u].pending = false;
                }
                Queued::Attack(a, t) if projected.units[*a].hp > 0 => {
                    let damage = projected.units[*a].damage_to(&projected.units[*t]);
                    if damage > 0 && projected.units[*a].own && !self.units[*t].own {
                        player_hits.push((*a, *t));
                    }
                    projected.units[*t].hp -= damage;
                    if projected.units[*t].hp <= 0 && projected.units[*t].kind != "unit" {
                        projected.units[*t].damaged = true;
                    }
                }
                Queued::Death(t, _) => {
                    projected.units[*t].hp = 0;
                    if projected.units[*t].kind != "unit" {
                        projected.units[*t].damaged = true;
                    }
                }
                _ => {}
            }
        }
        let own = projected.own();
        if own.is_empty() {
            return;
        }
        #[cfg(not(target_os = "emscripten"))]
        if let Some(pilot) = &c.raid_siege {
            match pilot.defence(c, self, &player_hits) {
                Ok(RaidSiegeDecision {
                    action,
                    support,
                    memory,
                    selected,
                    puct_choice,
                    hq_probes,
                    searched_building_guard,
                    prioritized_objective_defence,
                    native_review,
                    plan_sample,
                    board_sample,
                    pressure_sample,
                    plan_predictions,
                    root,
                }) => {
                    self.queue_garrison_action(action, support);
                    self.raid_defence_report = Some(RaidDefenceReport {
                        model: true,
                        elapsed_micros: started.map_or(0, |time| time.elapsed().as_micros() as u64),
                        memory: Some(memory),
                        action: Some(selected),
                        puct_choice: Some(puct_choice),
                        hq_probes,
                        searched_building_guard,
                        prioritized_objective_defence,
                        native_review,
                        plan_sample,
                        board_sample,
                        pressure_sample,
                        plan_predictions,
                        root,
                    });
                    return;
                }
                Err(error) => eprintln!("Compact siege fallback on turn {}: {error}", self.energy),
            }
        }
        #[cfg(not(target_os = "emscripten"))]
        if let Some(controller) = &c.lab_self_play {
            let played = self.lab_played.get_or_insert_with(Default::default);
            match controller.defence(c, &projected, played, &player_hits) {
                Ok((decision, support)) => {
                    self.queue_garrison_action(decision, support);
                    return;
                }
                Err(error) => eprintln!("AI lab search failed on turn {}: {error}", self.energy),
            }
        }
        let map = projected.collisions(c);
        let mut planner = Planner::new(&projected, &map, own);
        planner.player_hits = player_hits;
        let action = planner.choose();
        #[cfg(not(target_os = "emscripten"))]
        let action = match &c.lab_checkpoint {
            Some(checkpoint) => planner.choose_checkpoint(c, action, checkpoint),
            None => action,
        };
        // A detected raider remains a threat after leaving a building's range.
        if let Some(pvp) = &mut self.pvp {
            for &t in &planner.threats {
                let uid = &projected.units[t].uid;
                if !pvp.attackers.contains(uid) {
                    pvp.attackers.push(uid.clone());
                }
            }
        }
        let supporting_fire = match action.as_ref() {
            Some(Decision {
                plan: Plan::Attack(i, t, _),
                ..
            }) => planner.shooters(*i, *t),
            _ => Vec::new(),
        };
        #[cfg(not(target_os = "emscripten"))]
        if !c.lab_rollout {
            trace_decision(&projected, action.as_ref(), supporting_fire.len());
        }
        self.queue_garrison_action(action, supporting_fire);
        #[cfg(not(target_os = "emscripten"))]
        if let Some(started) = started {
            self.raid_defence_report = Some(RaidDefenceReport {
                model: false,
                elapsed_micros: started.elapsed().as_micros() as u64,
                memory: None,
                action: None,
                puct_choice: None,
                hq_probes: Vec::new(),
                searched_building_guard: false,
                prioritized_objective_defence: false,
                native_review: None,
                plan_sample: None,
                board_sample: None,
                pressure_sample: None,
                plan_predictions: Vec::new(),
                root: None,
            });
        }
    }

    fn queue_garrison_action(&mut self, action: Option<Decision>, supporting_fire: Vec<usize>) {
        match action.map(
            |Decision {
                 plan,
                 reason: _reason,
             }| plan,
        ) {
            Some(Plan::Move(i, route)) => {
                self.units[i].target = None;
                self.queue.push_back(Queued::Move {
                    u: i,
                    end: *route.last().unwrap(),
                    start: None,
                    route: Some(route),
                });
            }
            Some(Plan::Attack(i, t, charge)) => {
                if let Some(route) = charge {
                    self.queue.push_back(Queued::Move {
                        u: i,
                        end: *route.last().unwrap(),
                        start: None,
                        route: Some(route),
                    });
                }
                self.units[i].target = Some(self.units[t].uid.clone());
                self.queue.push_back(Queued::Attack(i, t));
                for j in supporting_fire {
                    self.units[j].target = Some(self.units[t].uid.clone());
                    self.queue.push_back(Queued::Attack(j, t));
                }
                if self.will_die(t) {
                    self.queue_death(t, i);
                }
            }
            None => {}
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "emscripten"), derive(Serialize, Deserialize))]
enum Plan {
    Move(usize, Vec<[i32; 2]>),
    Attack(usize, usize, Option<Vec<[i32; 2]>>),
}

#[derive(Clone, Copy, Debug)]
enum DecisionReason {
    CounterLandingVolley,
    ArmoredAssault,
    EngageLastRaider,
    SafeCounterattack,
    InfantryKillsSniper,
    ChargeKillsRangedUnit,
    SafeKillOnRangedUnit,
    Counterpressure,
    PursueOutranger,
    InterceptMobileCounter,
    ProtectThreatenedUnit,
    LocalCounterfire,
    ChargeDefendsHeadquarters,
    InterceptAtHeadquarters,
    EstablishFrontline,
    RegroupRangedUnits,
    ReinforceGuns,
    AdvanceRangedFront,
    PrepareCrossfire,
    ControlUnopposedTerritory,
    HuntCounter,
    ControlTerritory,
    Advance,
    RankedAttack,
    RankedWithdrawal,
}

#[derive(Clone)]
struct Decision {
    reason: DecisionReason,
    plan: Plan,
}

impl DecisionReason {
    fn select(self, plan: Plan) -> Decision {
        Decision { reason: self, plan }
    }
}

#[cfg(not(target_os = "emscripten"))]
fn trace_decision(battle: &Battle, decision: Option<&Decision>, support: usize) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !ENABLED.get_or_init(|| std::env::var("WARZONE_AI_TRACE").as_deref() == Ok("1")) {
        return;
    }
    match decision {
        Some(Decision {
            reason,
            plan: Plan::Move(i, route),
        }) => {
            let actor = &battle.units[*i];
            eprintln!(
                "pvp_ai reason={reason:?} action=move actor={} from={:?} to={:?} energy={}",
                actor.id,
                actor.cell(),
                route.last().unwrap(),
                battle.energy,
            );
        }
        Some(Decision {
            reason,
            plan: Plan::Attack(i, t, route),
        }) => {
            let actor = &battle.units[*i];
            let target = &battle.units[*t];
            let landing = route.as_ref().and_then(|path| path.last());
            eprintln!(
                "pvp_ai reason={reason:?} action=attack actor={} from={:?} target={} at={:?} landing={landing:?} support={support} energy={}",
                actor.id,
                actor.cell(),
                target.id,
                target.cell(),
                battle.energy,
            );
        }
        None => eprintln!("pvp_ai action=hold energy={}", battle.energy),
    }
}

/// One flood per moving unit, instead of tracing separately for every tile.
/// Positive risk weights prefer safer routes; buildings remain impassable.
struct Field {
    start: usize,
    cost: Vec<i64>,
    steps: Vec<usize>,
    parent: Vec<usize>,
}
impl Field {
    fn new(
        map: &[CollisionCell],
        start: [i32; 2],
        heavy: bool,
        limit: usize,
        mut risk: impl FnMut([i32; 2]) -> i32,
    ) -> Self {
        let start = idx(start[0], start[1]);
        let mut f = Self {
            start,
            cost: vec![i64::MAX; 16384],
            steps: vec![usize::MAX; 16384],
            parent: vec![usize::MAX; 16384],
        };
        f.cost[start] = 0;
        f.steps[start] = 0;
        let mut pending = BinaryHeap::from([Reverse((0, 0, start))]);
        while let Some(Reverse((cost, steps, k))) = pending.pop() {
            if cost != f.cost[k] || steps != f.steps[k] || steps >= limit {
                continue;
            }
            for (dx, dy) in WAVE {
                let p = [k as i32 / GRID + dx, k as i32 % GRID + dy];
                if !p.iter().all(|v| (1..=126).contains(v)) {
                    continue;
                }
                let n = idx(p[0], p[1]);
                if !map[n].allows_transit(heavy) {
                    continue;
                }
                let next = cost + 10 + 12 * i64::from(risk(p));
                if (next, steps + 1) < (f.cost[n], f.steps[n]) {
                    f.cost[n] = next;
                    f.steps[n] = steps + 1;
                    f.parent[n] = k;
                    pending.push(Reverse((next, steps + 1, n)));
                }
            }
        }
        f
    }
    fn route(&self, p: [i32; 2]) -> Option<Vec<[i32; 2]>> {
        if !inside(p[0], p[1]) {
            return None;
        }
        let mut k = idx(p[0], p[1]);
        if self.cost[k] == i64::MAX {
            return None;
        }
        let mut route = vec![p];
        while k != self.start {
            k = self.parent[k];
            if k == usize::MAX || route.len() > 128 {
                return None;
            }
            route.push([k as i32 / GRID, k as i32 % GRID]);
        }
        route.reverse();
        Some(route)
    }
}

type VacatedChargeKey = (usize, usize, Option<usize>, bool);

struct Planner<'a> {
    b: &'a Battle,
    map: &'a [CollisionCell],
    own: Vec<usize>,
    guards: Vec<usize>,
    turrets: Vec<usize>,
    threats: Vec<usize>,
    balance: std::cell::OnceCell<(i64, i64)>,
    // Damage depends on armour/anti-infantry resistance, not on current HP.
    // Share lazy threat grids across every guard of the same armour class.
    damage: BTreeMap<(bool, bool, usize), Vec<i32>>,
    charges: BTreeMap<usize, Vec<u8>>,
    vacated_charges: std::cell::RefCell<BTreeMap<VacatedChargeKey, Vec<u8>>>,
    player_hits: Vec<(usize, usize)>,
    breach_walls: std::cell::OnceCell<Vec<usize>>,
    breach_fields: std::cell::RefCell<BTreeMap<(usize, usize, usize), Vec<u8>>>,
    covers: std::cell::RefCell<BTreeMap<(usize, usize), i32>>,
    interceptions: std::cell::RefCell<BTreeMap<(usize, usize, usize, usize), i32>>,
    opened_lanes: std::cell::RefCell<BTreeMap<(usize, usize), bool>>,
    pressure: std::cell::OnceCell<std::rc::Rc<Pressure>>,
    remaining_mobile_counters: usize,
}
fn charge_field(map: &[CollisionCell], unit: &Unit) -> Vec<u8> {
    let mut steps = vec![u8::MAX; 16384];
    let start = unit.cell();
    steps[idx(start[0], start[1])] = 0;
    let mut pending = VecDeque::from([start]);
    while let Some(p) = pending.pop_front() {
        let distance = steps[idx(p[0], p[1])];
        if i32::from(distance) >= unit.speed.clamp(0, 64) {
            continue;
        }
        for (dx, dy) in WAVE {
            let q = [p[0] + dx, p[1] + dy];
            if !q.iter().all(|v| (1..=126).contains(v)) {
                continue;
            }
            let k = idx(q[0], q[1]);
            if steps[k] == u8::MAX && map[k].allows_transit(unit.heavy) {
                steps[k] = distance + 1;
                pending.push_back(q);
            }
        }
    }
    steps
}
impl<'a> Planner<'a> {
    fn new(b: &'a Battle, map: &'a [CollisionCell], own: Vec<usize>) -> Self {
        let (guards, turrets) = b.attackers();
        let threats = own
            .iter()
            .copied()
            .filter(|&t| {
                b.pvp
                    .as_ref()
                    .is_some_and(|p| p.attackers.contains(&b.units[t].uid))
                    || guards.iter().any(|&i| {
                        cheb(b.units[i].cell(), b.units[t].cell())
                            <= b.units[t].range().max(b.units[i].range())
                                + b.units[t].speed
                                + b.units[i].speed
                                + 2
                    })
                    || b.units.iter().any(|u| {
                        u.kind == "building"
                            && u.hp > 0
                            && !matches!(u.id, 1026 | 1028)
                            && b.units[t].distance_to(u)
                                <= b.units[t].range()
                                    + b.units[t].speed
                                    + if u.id == 1000 { 5 } else { 1 }
                    })
            })
            .collect();
        let charges: BTreeMap<usize, Vec<u8>> = own
            .iter()
            .copied()
            .filter(|&t| b.units[t].can_move_and_attack())
            .map(|t| (t, charge_field(map, &b.units[t])))
            .collect();
        let remaining_mobile_counters = charges.len();
        Self {
            b,
            map,
            own,
            guards,
            turrets,
            threats,
            balance: Default::default(),
            damage: BTreeMap::new(),
            charges,
            vacated_charges: Default::default(),
            player_hits: Vec::new(),
            breach_walls: Default::default(),
            breach_fields: Default::default(),
            covers: Default::default(),
            interceptions: Default::default(),
            opened_lanes: Default::default(),
            pressure: Default::default(),
            remaining_mobile_counters,
        }
    }
    fn danger(&mut self, i: usize, p: [i32; 2]) -> i32 {
        let u = &self.b.units[i];
        // Countercharge paths can change when this particular guard vacates
        // its tile. Without chargers, armour classes still share the grid.
        let key = (
            u.heavy,
            u.resists_infantry(),
            if self.charges.is_empty() {
                usize::MAX
            } else {
                i
            },
        );
        let k = idx(p[0], p[1]);
        if let Some(grid) = self.damage.get(&key)
            && grid[k] >= 0
        {
            return grid[k];
        }
        let result = self.incoming(i, p, None).max(self.breach_risk(i, p));
        self.damage.entry(key).or_insert_with(|| vec![-1; 16384])[k] = result;
        result
    }
    fn incoming(&self, i: usize, p: [i32; 2], excluded: Option<usize>) -> i32 {
        let u = &self.b.units[i];
        let mut victim = u.clone();
        victim.x = p[0] as f64;
        victim.y = p[1] as f64;
        let mut direct = 0;
        let mut charge = 0;
        for &t in &self.own {
            if excluded == Some(t) {
                continue;
            }
            let a = &self.b.units[t];
            if a.direct_fire_at(a.distance_to(&victim)) {
                direct += a.damage_to(&victim);
            } else if a.can_move_and_attack()
                && cheb(a.cell(), p) <= a.range()
                && self.charge_can_hit(t, i, p, excluded)
            {
                // Only the selected raider can make a charge; do not count
                // every commando's full movement range as passive crossfire.
                charge = charge.max(a.damage_to(&victim));
            }
        }
        direct + charge
    }
    fn charge_can_hit(
        &self,
        attacker: usize,
        victim: usize,
        p: [i32; 2],
        killed: Option<usize>,
    ) -> bool {
        let a = &self.b.units[attacker];
        let reachable = |field: &[u8], cleared: &[Option<[i32; 2]>]| {
            WAVE.iter().any(|&(dx, dy)| {
                let q = [p[0] + dx, p[1] + dy];
                inside(q[0], q[1])
                    && (q == a.cell() || cleared.contains(&Some(q)) || Battle::free(self.map, q))
                    && usize::from(field[idx(q[0], q[1])]) <= a.speed.max(0) as usize
            })
        };
        if self
            .charges
            .get(&attacker)
            .is_some_and(|f| reachable(f, &[]))
        {
            return true;
        }
        let unit = &self.b.units[victim];
        let old = unit.cell();
        let cleared = [
            (old != p && self.map[idx(old[0], old[1])].id() == unit.id).then_some(old),
            killed.and_then(|t| {
                let u = &self.b.units[t];
                let cell = u.cell();
                (self.map[idx(cell[0], cell[1])].id() == u.id).then_some(cell)
            }),
        ];
        if cleared.iter().all(Option::is_none) {
            return false;
        }
        // Keep other troops and every building in place, but remove the
        // advancing guard and any victim of its proposed lethal shot before
        // forecasting the response. Killing an enemy can open a charge lane.
        let mut cache = self.vacated_charges.borrow_mut();
        let key = (attacker, victim, killed, old != p);
        if let Some(field) = cache.get(&key) {
            return reachable(field, &cleared);
        }
        let mut map = self.map.to_vec();
        for cell in cleared.iter().flatten() {
            map[idx(cell[0], cell[1])] = CollisionCell::Free;
        }
        let field = charge_field(&map, a);
        let result = reachable(&field, &cleared);
        // Keep the working guard hot rather than repeatedly rebuilding every
        // field after earlier guards have filled the bounded cache.
        if cache.len() >= 64 {
            cache.retain(|&(_, guard, _, _), _| guard == victim);
            if cache.len() >= 64 {
                cache.pop_first();
            }
        }
        cache.insert(key, field);
        result
    }
    fn specialty(&self, i: usize, t: usize) -> bool {
        self.b.units[i].can_move_and_attack() && has_ranged_profile(&self.b.units[t])
    }
    fn priority(&self, i: usize, t: usize) -> i64 {
        let a = &self.b.units[i];
        let enemy = &self.b.units[t];
        let gap = (a.distance_to(enemy) - enemy.range()).max(0);
        let turns = (gap + enemy.speed.max(1) - 1) / enemy.speed.max(1);
        self.building_priority(t)
            + self.counter_threat(t)
            + i64::from(self.specialty(i, t)) * 30_000
            + if self.threatens_gun(t) { 40_000 } else { 0 }
            + if a.can_move_and_attack()
                && !self.has_ranged_attackers()
                && enemy.can_move_and_attack()
            {
                24_000
            } else {
                0
            }
            + if a.can_move_and_attack()
                && !self.has_ranged_attackers()
                && line_infantry(enemy)
                && !self
                    .own
                    .iter()
                    .any(|&j| self.b.units[j].can_move_and_attack())
            {
                12_000
            } else {
                0
            }
            + if a.range() > enemy.range() && enemy.attack > 0 {
                12_000 / i64::from(turns + 1)
            } else {
                0
            }
            + i64::from(enemy.damage_to(a).min(100)) * 10
    }
    fn can_join_volley(&self, i: usize, t: usize) -> bool {
        let a = &self.b.units[i];
        a.attack > 0 && self.b.alive(i) && a.direct_fire_at(a.distance_to(&self.b.units[t]))
    }
    fn shooters(&self, primary: usize, t: usize) -> Vec<usize> {
        self.guards
            .iter()
            .chain(&self.turrets)
            .copied()
            .filter(|&i| i != primary && self.can_join_volley(i, t))
            .collect()
    }
    fn support(&self, i: usize, p: [i32; 2]) -> i32 {
        self.guards
            .iter()
            .copied()
            .filter(|&j| j != i && self.b.alive(j) && self.b.units[j].hp > self.b.units[i].hp)
            .map(|j| {
                let a = &self.b.units[j];
                if cheb(a.cell(), p) > a.distance + a.speed + 2 {
                    return 0;
                }
                self.threats
                    .iter()
                    .filter(|&&t| {
                        a.distance_to(&self.b.units[t]) < cheb(p, self.b.units[t].cell())
                            && a.distance_to(&self.b.units[t]) <= a.range() + a.speed
                    })
                    .count() as i32
            })
            .sum()
    }
    fn ranged_damage_at(&self, guard: &Unit, p: [i32; 2]) -> i32 {
        self.own
            .iter()
            .map(|&t| &self.b.units[t])
            .filter(|enemy| {
                !enemy.can_move_and_attack() && enemy.direct_fire_at(cheb(enemy.cell(), p))
            })
            .map(|enemy| enemy.damage_to(guard))
            .sum()
    }
    fn retreat(&mut self, i: usize, incoming: i32) -> Option<Vec<[i32; 2]>> {
        let a = &self.b.units[i];
        if a.speed <= 0 {
            return None;
        }
        // Surviving frontline units hold against chargers. A lethal charge
        // still warrants an escape if the landing is survivable.
        let frontline_under_chargers =
            !self.charges.is_empty() && holds_position_against_charges(a);
        let current_ranged = (frontline_under_chargers && incoming < a.hp)
            .then(|| self.ranged_damage_at(a, a.cell()));
        if current_ranged == Some(0) {
            return None;
        }
        let f = Field::new(self.map, a.cell(), a.heavy, a.speed as usize, |_| 0);
        let current_support = self.support(i, a.cell());
        let needs_space = self.gun_needs_space(i);
        let outranged = self.outranging_fire(i, a.cell()) > 0;
        let mut best = None;
        for x in (a.cell()[0] - a.speed).max(1)..=(a.cell()[0] + a.speed).min(126) {
            for y in (a.cell()[1] - a.speed).max(1)..=(a.cell()[1] + a.speed).min(126) {
                let p = [x, y];
                let steps = f.steps[idx(x, y)];
                if steps == 0 || steps > a.speed as usize || !Battle::free(self.map, p) {
                    continue;
                }
                let ranged = current_ranged.map_or(0, |_| self.ranged_damage_at(a, p));
                if current_ranged.is_some_and(|damage| ranged >= damage) {
                    continue;
                }
                let risk = self.danger(i, p);
                let support = self.support(i, p);
                if self.abandons_hq(i, p)
                    || self.opens_charge_lane(i, p)
                    || self.losing_interception(i, p)
                {
                    continue;
                }
                if risk > incoming
                    || risk == incoming
                        && current_ranged.is_none()
                        && support <= current_support
                        && !(needs_space && !self.gun_needs_space_at(i, p))
                {
                    continue;
                }
                // Stop one or two cells outside hostile fire when possible;
                // among equally safe cells prefer the healthy allied line.
                let margin = self
                    .threats
                    .iter()
                    .filter(|&&t| {
                        !frontline_under_chargers || !self.b.units[t].can_move_and_attack()
                    })
                    .map(|&t| (cheb(p, self.b.units[t].cell()) - self.b.units[t].range() - 2).abs())
                    .min()
                    .unwrap_or(0);
                let cover = self.screen_cover(i, p);
                let key = (
                    risk >= a.hp,
                    if outranged {
                        self.outranging_fire(i, p)
                    } else {
                        0
                    },
                    ranged,
                    cover == 0,
                    risk,
                    -cover,
                    !self.escape_outlook(i, p),
                    self.regroup_support(i, p).unwrap_or(0),
                    -support,
                    margin,
                    steps,
                    p,
                );
                if best.as_ref().is_none_or(|(old, _)| key < *old) {
                    best = Some((key, p));
                }
            }
        }
        f.route(best?.1)
    }
    fn choose(&mut self) -> Option<Decision> {
        if let Some(decision) = self.combat_decision() {
            return Some(decision);
        }
        if self.threats.is_empty() || self.holds_base_line() {
            return None;
        }

        // Keep the first viable positional tactic. Against an unopposed
        // ranged front, territory temporarily outranks hunting.
        use DecisionReason::*;
        type PositionalTactic<'a> = (DecisionReason, fn(&mut Planner<'a>) -> Option<Plan>);
        let priorities: [PositionalTactic<'_>; 9] = [
            (InterceptAtHeadquarters, Self::headquarters_intercept),
            (Counterpressure, Self::counterpressure),
            (RegroupRangedUnits, Self::regroup_ranged),
            (ReinforceGuns, Self::reinforce_guns),
            (AdvanceRangedFront, |p| {
                p.ranged_front().map(|(plan, _)| plan)
            }),
            (ControlUnopposedTerritory, |p| {
                if p.has_ranged_guards() && !p.has_ranged_attackers() {
                    return p.territory();
                }
                None
            }),
            (HuntCounter, Self::hunt_counter),
            (ControlTerritory, Self::territory),
            (Advance, |p| p.advance(false)),
        ];
        priorities
            .into_iter()
            .find_map(|(reason, select)| select(self).map(|plan| reason.select(plan)))
    }

    fn advance(&mut self, ranged_only: bool) -> Option<Plan> {
        let superiority = self.has_superiority();
        let mut advance = None;
        let outmatched = self.outmatched();
        let held = self.screen_reserves();
        for i in self.guards.clone() {
            let a = &self.b.units[i];
            if a.hp <= 0 || a.speed <= 0 || a.attack <= 0 {
                continue;
            }
            if ranged_only && !self.needs_firing_position(i) {
                continue;
            }
            // Hunters already follow real charge routes in hunt_plan. A
            // second route policy must not undo their final-phase staging.
            if a.can_move_and_attack() {
                continue;
            }
            let map = self.map;
            let current = self.danger(i, a.cell());
            let f = Field::new(map, a.cell(), a.heavy, 64, |p| self.danger(i, p));
            let mut targets = self.threats.clone();
            targets.sort_by_key(|&t| {
                (
                    Reverse(self.priority(i, t)),
                    a.distance_to(&self.b.units[t]),
                    t,
                )
            });
            for t in targets.into_iter().take(8) {
                let victim = &self.b.units[t];
                let radius = a.distance;
                let mut goals = Vec::new();
                for x in (victim.cell()[0] - radius).max(1)..=(victim.cell()[0] + radius).min(126) {
                    for y in
                        (victim.cell()[1] - radius).max(1)..=(victim.cell()[1] + radius).min(126)
                    {
                        let p = [x, y];
                        let k = idx(x, y);
                        if !Battle::free(map, p) || f.cost[k] == i64::MAX || f.steps[k] == 0 {
                            continue;
                        }
                        goals.push((f.cost[k], f.steps[k], p));
                    }
                }
                goals.sort();
                for (_, _, p) in goals.into_iter().take(8) {
                    let Some(route) = f.route(p) else { continue };
                    let mut loss = 0;
                    let mut previous_risk = current;
                    let mut endpoint = None;
                    for step in (1..route.len()).step_by(a.speed as usize) {
                        let end = (step + a.speed as usize - 1).min(route.len() - 1);
                        // Passing infantry is allowed, ending on it is not.
                        let stop = (step..=end).rev().find(|&s| Battle::free(map, route[s]));
                        let Some(stop) = stop else {
                            loss = a.hp;
                            break;
                        };
                        let risk = self.danger(i, route[stop]);
                        // Every later stop must be admissible too. Otherwise
                        // this safe first sideways step advertises a firing
                        // position that the next turn will refuse to enter,
                        // and local coverage sends the unit straight back.
                        if risk >= a.hp - loss
                            || self.abandons_screen(i, route[stop])
                            || risk > previous_risk
                                && risk.saturating_mul(if outmatched { 3 } else { 2 })
                                    >= a.hp - loss
                        {
                            loss = a.hp;
                            break;
                        }
                        loss += risk;
                        previous_risk = risk;
                        endpoint.get_or_insert(stop);
                    }
                    if loss >= a.hp {
                        continue;
                    }
                    let urgent = self.b.units.iter().any(|u| {
                        u.kind == "building"
                            && u.hp > 0
                            && !matches!(u.id, 1026 | 1028)
                            && victim.distance_to(u) <= victim.range()
                    });
                    if !urgent
                        && a.range() == victim.range()
                        && loss > 0
                        && a.damage_to(victim) <= victim.damage_to(a)
                        && self.shooters(i, t).is_empty()
                    {
                        continue;
                    }
                    let Some(end) = endpoint else { continue };
                    if self.abandons_hq(i, route[end])
                        || (!superiority || ranged_unit(a))
                            && if ranged_unit(a) {
                                !self.local_containment(i, route[end])
                            } else {
                                // A weak army may still bring its line into a
                                // real firing position along a survivable route.
                                // This does not authorize a general encirclement.
                                loss.saturating_mul(2) >= a.hp || a.damage_to(victim) <= 0
                            }
                        || self.leaves_gun_support(i, route[end])
                        || held.contains(&i) && !self.near_own_gun(route[end])
                    {
                        continue;
                    }
                    let score =
                        self.priority(i, t) - i64::from(loss) * 100 - route.len() as i64 * 10;
                    if advance.as_ref().is_none_or(|(old, _)| score > *old) {
                        advance = Some((score, Plan::Move(i, route[..=end].to_vec())));
                    }
                }
            }
        }
        advance.map(|(_, p)| p)
    }
}

include!("rules/strategy.rs");
include!("rules/roles.rs");
include!("rules/resolve.rs");
include!("rules/contact.rs");
include!("rules/pressure.rs");
include!("rules/coordination.rs");
include!("rules/intercept.rs");
include!("rules/pursuit.rs");
include!("rules/frontline.rs");
#[cfg(not(target_os = "emscripten"))]
include!("lab/mod.rs");
#[cfg(not(target_os = "emscripten"))]
include!("siege.rs");
#[cfg(not(target_os = "emscripten"))]
mod spatial707;
#[cfg(not(target_os = "emscripten"))]
mod spatial_opening;
#[cfg(not(target_os = "emscripten"))]
include!("attack.rs");

#[cfg(test)]
mod tests {
    use super::*;
    include!("tests/strategy.rs");
    include!("tests/resolve.rs");
    include!("tests/pressure.rs");
    include!("tests/retreat.rs");
    include!("tests/roles.rs");
    include!("tests/coordination.rs");
    include!("tests/progress.rs");
    include!("tests/aggression.rs");
    include!("tests/endgame.rs");
    include!("tests/safety.rs");
    include!("tests/intercept.rs");
    include!("tests/pursuit.rs");
    include!("tests/contact.rs");
    include!("tests/landing.rs");
    #[cfg(not(target_os = "emscripten"))]
    include!("tests/lab.rs");
    include!("tests/occupancy.rs");

    #[test]
    #[ignore = "manual timing for a 20-versus-20 garrison behind buildings"]
    fn tactical_turn_timing() {
        for mixed in [false, true] {
            let mut units = Vec::new();
            for n in 0..20 {
                units.push(troop(
                    &format!("guard-{n}"),
                    false,
                    [15 + n % 5, 15 + n / 5 * 3],
                    30,
                    2,
                    3,
                    2,
                    0,
                ));
                units.push(troop(
                    &format!("raider-{n}"),
                    true,
                    [40 + n % 5, 15 + n / 5 * 3],
                    10,
                    2,
                    if mixed && n % 2 == 0 { 1 } else { 5 },
                    if mixed && n % 2 == 0 { 6 } else { 2 },
                    if mixed && n % 2 == 0 { 10 } else { 11 },
                ));
            }
            for y in (12..46).step_by(6) {
                units.push(building(&format!("cover-{y}"), [30, y], 3, 3));
            }
            let (c, mut b) = fixture(units);
            b.pvp.as_mut().unwrap().attackers = (0..20).map(|n| format!("raider-{n}")).collect();
            let mut times = Vec::new();
            for _ in 0..20 {
                let mut run = b.clone();
                let start = std::time::Instant::now();
                run.tactical_pvp_turn(&c);
                times.push(start.elapsed().as_secs_f64() * 1000.);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "PvP AI 20v20 mixed={mixed}: median={:.2}ms max={:.2}ms",
                times[10], times[19]
            );
        }
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the shared test fixture in the same column order as the unit tables"
    )]
    fn troop(
        uid: &str,
        own: bool,
        p: [i32; 2],
        hp: i32,
        attack: i32,
        range: i32,
        speed: i32,
        ability: i32,
    ) -> Unit {
        Unit {
            uid: uid.into(),
            id: if ability == 10 { 2005 } else { 2001 },
            kind: "unit".into(),
            x: p[0] as f64,
            y: p[1] as f64,
            direction: "se".into(),
            fraction: if own { "player" } else { "enemy" }.into(),
            w: 1,
            h: 1,
            hp,
            hp_max: hp,
            attack,
            distance: range,
            artillery_blind: false,
            speed,
            ability,
            heavy: false,
            enemy: !own,
            own,
            mode: 2,
            zone: [0; 4],
            target: None,
            appropriate: true,
            damaged: false,
            profile: None,
            pending: false,
            by_trigger: false,
        }
    }
    fn fixture(units: Vec<Unit>) -> (Config, Battle) {
        let mut c: Config = serde_json::from_value(json!({"defs":{},"missions":{
            "online_raid":{"mission":"online_raid","mission_id":5991,"title":"Tactics",
            "entities":[],"obstacles":[],"zones":[],"triggers":[],"fractions":[],"locked":[],
            "fog":[10,10,40,40],"map_data":[]}},"sprites":{},"animations":{}}))
        .unwrap();
        let mut b = Battle::new(&c, crate::online::RAID, vec![]).unwrap();
        for u in &units {
            c.defs.insert(
                u.id,
                Definition {
                    group: if u.kind == "unit" {
                        "units"
                    } else {
                        "buildings"
                    }
                    .into(),
                    alias: u.uid.clone(),
                    model: "test".into(),
                    width: u.w,
                    height: u.h,
                    health: u.hp_max,
                    attack: u.attack,
                    distance: u.distance,
                    speed: u.speed,
                    ability: u.ability,
                    heavy: u.heavy,
                },
            );
        }
        b.units = units;
        b.phase = "battle".into();
        let mut arena = crate::pvp::Arena::empty();
        arena.first_star_shown = true;
        arena.finish_hint_acknowledged = true;
        b.pvp = Some(arena);
        (c, b)
    }
    fn building(uid: &str, p: [i32; 2], w: i32, h: i32) -> Unit {
        let mut u = troop(uid, false, p, 100, 0, 0, 0, 0);
        u.id = 1001;
        u.kind = "building".into();
        u.w = w;
        u.h = h;
        u
    }
    #[test]
    fn a_last_commando_can_trade_for_a_sniper_despite_a_lethal_hammer_countercharge() {
        let mut hammer = troop("hammer", true, [25, 20], 6, 5, 1, 6, 10);
        hammer.id = 2007;
        hammer.heavy = true;
        let (c, mut b) = fixture(vec![
            troop("commando_guard", false, [20, 20], 2, 2, 1, 5, 10),
            troop("sniper", true, [24, 20], 1, 2, 5, 2, 11),
            hammer,
            building("top_wall", [30, 19], 40, 1),
            building("bottom_wall", [30, 21], 40, 1),
        ]);
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        assert_eq!(planner.incoming(0, [23, 20], Some(1)), 5);
        assert!(planner.outmatched());
        b.tactical_pvp_turn(&c);
        assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
        b.execute(&c).unwrap();
        assert!(b.units[1].hp <= 0);
    }

    #[test]
    fn outgunned_guard_declines_a_lethal_approach_but_a_survivor_advances() {
        for hp in [1, 30] {
            let (c, mut b) = fixture(vec![
                troop("guard", false, [20, 20], hp, 2, 2, 2, 0),
                troop("sniper", true, [27, 20], 5, 2, 5, 2, 11),
            ]);
            b.tactical_pvp_turn(&c);
            if hp == 1 {
                assert!(
                    b.queue.is_empty(),
                    "A weaker guard should hold defensive space"
                );
            } else {
                assert!(matches!(b.queue.front(), Some(Queued::Move { u: 0, .. })));
            }
        }
    }
    #[test]
    fn sniper_prioritizes_an_approaching_assault_over_an_easy_harmless_kill() {
        let (c, mut b) = fixture(vec![
            troop("sniper", false, [20, 20], 2, 2, 5, 2, 11),
            troop("assault", true, [24, 20], 10, 1, 2, 2, 0),
            troop("harmless", true, [20, 25], 1, 0, 5, 1, 0),
        ]);
        b.tactical_pvp_turn(&c);
        assert!(matches!(b.queue.front(), Some(Queued::Attack(0, 1))));
    }
    #[test]
    fn threatened_sniper_and_wounded_assault_withdraw_behind_healthy_allies() {
        for range in [2, 5] {
            let mut guard = troop("wounded", false, [20, 20], 1, 1, range, 2, 0);
            guard.hp_max = 10;
            let (c, mut b) = fixture(vec![
                guard,
                troop("raider", true, [18, 20], 20, 1, 2, 2, 0),
                troop("ally", false, [19, 23], 10, 1, 3, 2, 0),
            ]);
            b.tactical_pvp_turn(&c);
            let Some(Queued::Move {
                u: 0,
                end,
                route: Some(route),
                ..
            }) = b.queue.front()
            else {
                panic!("Wounded unit did not withdraw")
            };
            assert!(cheb(*end, b.units[1].cell()) > b.units[1].range());
            assert!(cheb(*end, b.units[1].cell()) > b.units[2].distance_to(&b.units[1]));
            assert!(route.len() <= 3);
        }
    }
    #[test]
    fn equal_forces_hold_position_and_fire_when_the_enemy_enters_range() {
        let (c, mut b) = fixture(vec![
            troop("guard", false, [20, 20], 10, 1, 2, 2, 0),
            troop("raider", true, [24, 20], 10, 1, 2, 2, 0),
        ]);
        b.tactical_pvp_turn(&c);
        assert!(b.queue.is_empty());
        b.units[1].x = 22.;
        b.tactical_pvp_turn(&c);
        assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
    }
    #[test]
    fn commandos_and_hammers_charge_a_sniper_before_a_nearby_assault() {
        for heavy in [false, true] {
            let mut unit = troop("specialist", false, [20, 20], 10, 5, 1, 6, 10);
            unit.heavy = heavy;
            if heavy {
                unit.id = 2007;
            }
            let (c, mut b) = fixture(vec![
                unit,
                troop("assault", true, [21, 20], 10, 1, 2, 2, 0),
                troop("sniper", true, [25, 20], 1, 2, 5, 2, 11),
            ]);
            b.tactical_pvp_turn(&c);
            assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 2))));
            assert!(!b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
        }
    }
    #[test]
    fn a_last_commando_inflicts_a_casualty_instead_of_avoiding_all_crossfire() {
        let (c, mut b) = fixture(vec![
            troop("commando", false, [20, 20], 1, 2, 1, 5, 10),
            troop("sniper", true, [25, 20], 1, 2, 5, 2, 11),
            troop("cover", true, [24, 21], 10, 5, 3, 2, 0),
        ]);
        b.tactical_pvp_turn(&c);
        assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
        b.execute(&c).unwrap();
        assert!(b.units[1].hp <= 0);
    }

    #[test]
    fn fragile_commando_takes_a_safe_lethal_charge_instead_of_retreating() {
        let (c, mut b) = fixture(vec![
            troop("commando", false, [20, 20], 1, 2, 1, 5, 10),
            troop("sniper", true, [25, 20], 1, 2, 5, 2, 11),
        ]);
        b.tactical_pvp_turn(&c);
        assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
    }

    #[test]
    fn planned_retreat_commits_its_endpoint_and_does_not_snap_back_after_playback() {
        let (c, mut b) = fixture(vec![
            troop("guard", false, [20, 20], 1, 1, 5, 3, 0),
            troop("raider", true, [18, 20], 20, 1, 2, 2, 0),
        ]);
        let before = b.units[0].cell();
        b.tactical_pvp_turn(&c);
        let Some(Queued::Move { u: 0, end, .. }) = b.queue.front() else {
            panic!("Expected retreat")
        };
        let end = *end;
        b.execute(&c).unwrap();
        assert_ne!(end, before);
        assert_eq!(b.units[0].cell(), end);
        let route = b
            .visuals
            .iter()
            .find_map(|v| match v {
                VisualEvent::Move { uid, route } if uid == "guard" => Some(route),
                _ => None,
            })
            .unwrap();
        assert_eq!(route.first(), Some(&before));
        assert_eq!(route.last(), Some(&b.units[0].cell()));
        let loaded: Battle = serde_json::from_value(serde_json::to_value(&b).unwrap()).unwrap();
        assert_eq!(loaded.units[0].cell(), end);
        assert!(!loaded.units[0].pending);
    }

    #[test]
    fn planned_charge_commits_its_endpoint_before_attacking() {
        let (mut c, mut b) = fixture(vec![
            troop("commando", false, [20, 20], 1, 2, 1, 5, 10),
            troop("sniper", true, [25, 20], 1, 2, 5, 2, 11),
        ]);
        for u in &b.units {
            c.defs.insert(
                u.id,
                Definition {
                    group: "units".into(),
                    alias: u.uid.clone(),
                    model: "test".into(),
                    width: 1,
                    height: 1,
                    health: u.hp_max,
                    attack: u.attack,
                    distance: u.distance,
                    speed: u.speed,
                    ability: u.ability,
                    heavy: u.heavy,
                },
            );
        }
        b.tactical_pvp_turn(&c);
        let end = b
            .queue
            .iter()
            .find_map(|q| match q {
                Queued::Move { u: 0, end, .. } => Some(*end),
                _ => None,
            })
            .unwrap();
        b.execute(&c).unwrap();
        assert_eq!(b.units[0].cell(), end);
        assert!(b.units[1].hp <= 0);
        assert!(!b.units[0].pending);
    }
    fn artillery(own: bool, cell: [i32; 2]) -> Unit {
        let mut gun = troop("sa1000", own, cell, 9, 5, 6, 1, 0);
        gun.artillery_blind = true;
        gun.id = ARTILLERY;
        gun.heavy = true;
        gun
    }

    #[test]
    fn blind_zone_blocks_close_targets_but_never_charges_energy_for_an_invalid_volley() {
        for d in 1..=7 {
            let (c, mut b) = fixture(vec![
                artillery(true, [20, 20]),
                troop("enemy", false, [20 + d, 20 - d], 10, 0, 0, 0, 0),
            ]);
            let valid = (3..=6).contains(&d);
            assert_eq!(b.preview_volley(&c, Some(0), 1).is_some(), valid);
            assert_eq!(b.player_attack_all(&c, 1).unwrap(), valid);
            assert_eq!(b.units[1].hp, if valid { 5 } else { 10 });
            assert_eq!(b.energy, i32::from(valid));
        }
    }

    #[test]
    fn blind_zone_uses_nearest_building_edge_and_keeps_other_shooters() {
        let (c, mut b) = fixture(vec![
            artillery(true, [20, 20]),
            troop("guard", true, [20, 21], 10, 2, 4, 1, 0),
            building("warehouse", [23, 20], 3, 3),
        ]);
        assert_eq!(b.units[0].distance_to(&b.units[2]), 2);
        for selected in [None, Some(0), Some(1)] {
            assert_eq!(b.preview_volley(&c, selected, 2), Some((2, vec![1])));
        }
        b.units[2].x += 1.;
        assert_eq!(b.preview_volley(&c, None, 2), Some((7, vec![0, 1])));
    }

    #[test]
    fn blind_zone_saved_units_and_active_sessions_keep_their_own_rules() {
        let (c, b) = fixture(vec![
            artillery(true, [20, 20]),
            troop("enemy", false, [22, 20], 10, 0, 0, 0, 0),
        ]);
        assert!(b.artillery_blind);
        let mut data = serde_json::to_value(&b).unwrap();
        let new: Battle = serde_json::from_value(data.clone()).unwrap();
        assert!(new.preview_volley(&c, None, 1).is_none());
        data.as_object_mut().unwrap().remove("artillery_blind");
        data["units"][0]
            .as_object_mut()
            .unwrap()
            .remove("artillery_blind");
        let old: Battle = serde_json::from_value(data.clone()).unwrap();
        assert_eq!(old.preview_volley(&c, None, 1), Some((5, vec![0])));
        assert_eq!(serde_json::to_value(&old).unwrap(), data);
    }

    #[test]
    fn blind_zone_campaign_checks_arrival_before_the_response() {
        let (c, mut b) = fixture(vec![
            artillery(false, [20, 20]),
            troop("player", true, [23, 20], 10, 1, 3, 2, 0),
        ]);
        b.pvp = None;
        assert!(b.enemy_can_attack(&c));
        b.queue.push_back(Queued::Move {
            u: 1,
            end: [22, 20],
            start: None,
            route: None,
        });
        assert!(!b.enemy_can_attack(&c));
    }

    #[cfg(not(target_os = "emscripten"))]
    #[test]
    fn blind_zone_applies_to_both_raid_ai_masks_and_support_fire() {
        for side in [SelfPlaySide::Attack, SelfPlaySide::Defence] {
            let own = side == SelfPlaySide::Attack;
            for d in [2, 3] {
                let (c, b) = fixture(vec![
                    artillery(own, [20, 20]),
                    troop("raider", !own, [20 + d, 20], 10, 3, 4, 1, 0),
                    troop("other", own, [20, 21], 10, 2, 4, 1, 0),
                ]);
                let edges = self_play_candidates(&c, &b, side);
                assert_eq!(
                    edges.iter().any(|e| e.action
                        == SelfPlayAction::Shot {
                            actor: 0,
                            target: 1
                        }),
                    d == 3
                );
                if !own {
                    let (_, support) = self_play_defence_plan(
                        &c,
                        &b,
                        SelfPlayAction::Shot {
                            actor: 2,
                            target: 1,
                        },
                    )
                    .unwrap();
                    assert_eq!(support.contains(&0), d == 3);
                    let map = b.collisions(&c);
                    let planner = Planner::new(&b, &map, b.own());
                    assert_eq!(planner.can_join_volley(0, 1), d == 3);
                    assert_eq!(
                        planner.attack_options(true).iter().any(|s| s.actor == 0),
                        d == 3
                    );
                }
            }
        }
    }

    #[test]
    fn sniper_can_shoot_every_target_in_range_through_buildings() {
        for cell in [[20, 20], [20, 21], [19, 19]] {
            let (c, mut b) = fixture(vec![
                troop("guard", false, cell, 10, 0, 0, 0, 0),
                troop("sniper", true, [25, 20], 1, 2, 6, 2, 11),
                building("wall", [22, 20], 2, 5),
            ]);
            assert!(
                b.player_attack(&c, 1, 0).unwrap(),
                "Blocked in-range target at {cell:?}"
            );
            assert_eq!(b.units[0].hp, 6);
        }
        let (c, mut b) = fixture(vec![
            troop("guard", false, [18, 20], 10, 0, 0, 0, 0),
            troop("sniper", true, [25, 20], 1, 2, 6, 2, 11),
        ]);
        assert!(
            !b.player_attack(&c, 1, 0).unwrap(),
            "Range still has its original limit"
        );
    }

    #[test]
    fn defender_with_five_hp_closes_on_a_sniper_survives_four_damage_and_kills_it() {
        let (c, mut b) = fixture(vec![
            troop("assault", false, [20, 20], 5, 1, 2, 2, 0),
            troop("sniper", true, [24, 20], 1, 2, 5, 2, 11),
        ]);
        assert_eq!(b.units[1].damage_to(&b.units[0]), 4);
        b.tactical_pvp_turn(&c);
        assert!(matches!(b.queue.front(), Some(Queued::Move { u: 0, .. })));
        b.execute(&c).unwrap();
        assert!(b.units[0].distance_to(&b.units[1]) <= b.units[0].range());
        b.queue.push_back(Queued::Attack(1, 0));
        b.tactical_pvp_turn(&c);
        assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
        b.execute(&c).unwrap();
        assert_eq!(b.units[0].hp, 1);
        assert!(b.units[1].hp <= 0);
    }

    #[test]
    fn pressure_does_not_enter_a_lethal_sniper_volley_or_charge_crossfire() {
        for support in [0, 1, 2] {
            let mut units = vec![
                troop("assault", false, [20, 20], 5, 1, 2, 2, 0),
                troop("sniper", true, [24, 20], 1, 2, 5, 2, 11),
            ];
            units.push(match support {
                0 => troop("weak_support", true, [24, 21], 5, 1, 8, 2, 0),
                1 => troop("commando", true, [24, 21], 2, 2, 1, 5, 10),
                _ => {
                    let mut hammer = troop("hammer", true, [24, 21], 6, 5, 1, 6, 10);
                    hammer.id = 2007;
                    hammer.heavy = true;
                    hammer
                }
            });
            let (c, mut b) = fixture(units);
            b.tactical_pvp_turn(&c);
            b.execute(&c).unwrap();
            assert!(
                b.units[0].distance_to(&b.units[1]) > b.units[0].range(),
                "Suicidal approach with support {support}"
            );
        }
    }

    #[test]
    fn pressure_can_survive_small_crossfire_and_keeps_its_countershot_when_escape_is_lethal() {
        let (c, mut b) = fixture(vec![
            troop("assault", false, [20, 20], 6, 1, 2, 2, 0),
            troop("sniper", true, [24, 20], 1, 2, 5, 2, 11),
            troop("weak_support", true, [24, 21], 5, 1, 8, 2, 0),
        ]);
        b.tactical_pvp_turn(&c);
        b.execute(&c).unwrap();
        assert!(b.units[0].distance_to(&b.units[1]) <= 2);
        b.queue.push_back(Queued::Attack(1, 0));
        b.queue.push_back(Queued::Attack(2, 0));
        b.tactical_pvp_turn(&c);
        b.execute(&c).unwrap();
        assert_eq!(b.units[0].hp, 1);
        assert!(
            b.units[1].hp <= 0,
            "A doomed withdrawal must not replace the available sniper kill"
        );
    }

    #[test]
    fn building_blocks_charge_support_but_not_the_snipers_shot_during_pressure() {
        let (c, mut b) = fixture(vec![
            troop("assault", false, [20, 20], 5, 1, 2, 2, 0),
            troop("sniper", true, [24, 20], 1, 2, 5, 2, 11),
            troop("commando", true, [24, 21], 2, 2, 1, 5, 10),
            building("wall", [23, 20], 1, 15),
        ]);
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        assert_eq!(planner.incoming(0, [22, 20], None), 4);
        b.tactical_pvp_turn(&c);
        b.execute(&c).unwrap();
        assert!(b.units[0].distance_to(&b.units[1]) <= 2);
        assert!(b.player_attack(&c, 1, 0).unwrap());
        assert_eq!(b.units[0].hp, 1);
        assert!(b.units[1].hp <= 0);
    }

    #[test]
    fn commandos_and_hammers_cannot_charge_through_a_building() {
        for heavy_unit in [false, true] {
            let mut attacker = troop("attacker", true, [20, 20], 6, 2, 1, 5, 10);
            if heavy_unit {
                attacker.id = 2007;
                attacker.heavy = true;
            }
            let (c, mut b) = fixture(vec![
                attacker,
                troop("guard", false, [25, 20], 10, 0, 0, 0, 0),
                building("wall", [22, 20], 2, 15),
            ]);
            assert!(!b.player_attack(&c, 0, 1).unwrap());
            assert_eq!(b.units[1].hp, 10);
        }
    }

    #[test]
    fn hammer_countercharge_uses_the_cell_vacated_by_the_advancing_defender() {
        let mut hammer = troop("hammer", true, [18, 20], 6, 5, 1, 6, 10);
        hammer.id = 2007;
        hammer.heavy = true;
        let (c, mut b) = fixture(vec![
            troop("assault", false, [20, 20], 5, 1, 2, 2, 0),
            troop("sniper", true, [24, 20], 1, 2, 5, 2, 11),
            hammer,
            building("top_wall", [30, 19], 40, 1),
            building("bottom_wall", [30, 21], 40, 1),
        ]);
        let map = b.collisions(&c);
        let planner = Planner::new(&b, &map, b.own());
        assert_eq!(
            planner.incoming(0, [22, 20], None),
            9,
            "Advancing vacates the narrow passage: 4 sniper damage plus 5 from the Hammer"
        );
        b.tactical_pvp_turn(&c);
        assert!(
            !b.queue
                .iter()
                .any(|q| matches!(q,Queued::Move{u:0,end,..} if *end==[22,20]))
        );
    }

    #[test]
    fn approach_routes_around_a_building_instead_of_crossing_its_footprint() {
        let (c, mut b) = fixture(vec![
            troop("guard", false, [20, 20], 100, 1, 2, 2, 0),
            troop("raider", true, [26, 20], 10, 1, 5, 2, 0),
            building("wall", [23, 20], 2, 7),
        ]);
        let before = b.clone();
        b.tactical_pvp_turn(&c);
        let Some(Queued::Move {
            route: Some(route), ..
        }) = b.queue.front()
        else {
            panic!("No route around cover")
        };
        let map = before.collisions(&c);
        assert!(
            route
                .iter()
                .skip(1)
                .all(|p| map[idx(p[0], p[1])] == CollisionCell::Free)
        );
        let f = Field::new(&map, [20, 20], false, 64, |_| 0);
        let route = f.route([25, 20]).unwrap();
        assert!(route.len() - 1 > cheb([20, 20], [25, 20]) as usize);
    }
    #[test]
    fn defenders_react_to_the_queued_arrival_and_never_retaliate_after_being_killed() {
        let (c, mut b) = fixture(vec![
            troop("guard", false, [20, 20], 5, 2, 2, 2, 0),
            troop("raider", true, [28, 20], 1, 1, 2, 6, 0),
        ]);
        b.queue.push_back(Queued::Move {
            u: 1,
            end: [22, 20],
            start: None,
            route: None,
        });
        b.tactical_pvp_turn(&c);
        assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 1))));
        let (c, mut b) = fixture(vec![
            troop("guard", false, [20, 20], 1, 2, 2, 2, 0),
            troop("raider", true, [22, 20], 5, 2, 2, 2, 0),
        ]);
        b.queue.push_back(Queued::Attack(1, 0));
        b.tactical_pvp_turn(&c);
        assert_eq!(b.queue.len(), 1);
    }
    #[test]
    fn focus_fire_and_planning_survive_a_save_roundtrip_deterministically() {
        let (c, mut b) = fixture(vec![
            troop("guard", false, [20, 20], 10, 1, 3, 2, 0),
            troop("ally", false, [20, 21], 10, 1, 3, 2, 0),
            troop("raider", true, [22, 20], 2, 1, 2, 2, 0),
        ]);
        let mut copy: Battle = serde_json::from_value(serde_json::to_value(&b).unwrap()).unwrap();
        b.tactical_pvp_turn(&c);
        copy.tactical_pvp_turn(&c);
        assert_eq!(
            serde_json::to_value(&b.queue).unwrap(),
            serde_json::to_value(&copy.queue).unwrap()
        );
        assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(0, 2))));
        assert!(b.queue.iter().any(|q| matches!(q, Queued::Attack(1, 2))));
    }
}
