// Compare fighting and movement as squad outcomes. All forecasts use the
// actual battle stats and at most one opposing activation, then one reply.
#[derive(Clone)]
struct Shot {
    actor: usize,
    target: usize,
    route: Option<Vec<[i32; 2]>>,
    damage: i32,
    risk: i32,
    rank: i64,
}

impl Shot {
    fn plan(&self) -> Plan {
        Plan::Attack(self.actor, self.target, self.route.clone())
    }
}

fn remaining_value(u: &Unit) -> i64 {
    combat_value(u) - i64::from(u.hp_max.max(1)) * 4 + i64::from(u.hp.max(0)) * 4
}
fn hit_value(target: &Unit, damage: i32) -> i64 {
    let dealt = damage.max(0).min(target.hp.max(0));
    let value = combat_value(target);
    let score = i64::from(dealt) * 120
        + value * i64::from(dealt) * 8 / i64::from(target.hp_max.max(1))
        + if dealt >= target.hp {
            1800 + remaining_value(target) * 8
        } else {
            0
        };
    if target.attack == 0 { score / 4 } else { score }
}
fn clear_body(map: &mut [CollisionCell], u: &Unit) {
    let [w, h] = u.size();
    let [x, y] = u.cell();
    for a in x - w / 2..x - w / 2 + w {
        for b in y - h / 2..y - h / 2 + h {
            if inside(a, b) && map[idx(a, b)].id() == u.id {
                map[idx(a, b)] = CollisionCell::Free;
            }
        }
    }
}

impl Planner<'_> {
    fn abandons_hq(&self, i: usize, p: [i32; 2]) -> bool {
        let unit = &self.b.units[i];
        for hq in self
            .b
            .units
            .iter()
            .filter(|u| u.id == 1000 && u.hp > 0 && !u.damaged)
        {
            for &t in &self.threats {
                let enemy = &self.b.units[t];
                if enemy.distance_to(hq) > enemy.range() + enemy.speed {
                    continue;
                }
                let old = unit.distance_to(enemy) <= unit.range() + unit.speed;
                let new = cheb(p, enemy.cell()) <= unit.range() + unit.speed;
                if old
                    && !new
                    && !self.guards.iter().chain(&self.turrets).any(|&j| {
                        j != i
                            && self.b.units[j].hp > 0
                            && self.b.units[j].distance_to(enemy)
                                <= self.b.units[j].range() + self.b.units[j].speed
                    })
                {
                    return true;
                }
            }
        }
        false
    }

    fn force_balance(&self) -> (i64, i64) {
        *self.balance.get_or_init(|| self.calculate_force_balance())
    }
    fn calculate_force_balance(&self) -> (i64, i64) {
        let friends: Vec<_> = self
            .guards
            .iter()
            .chain(&self.turrets)
            .copied()
            .filter(|&i| {
                let u = &self.b.units[i];
                u.hp > 0
                    && u.attack > 0
                    && (u.kind == "unit"
                        || self.own.iter().any(|&t| {
                            u.distance_to(&self.b.units[t]) <= u.range() + self.b.units[t].speed
                        }))
            })
            .collect();
        let power = |side: &[usize], opposing: &[usize]| -> i64 {
            side.iter()
                .map(|&i| {
                    let a = &self.b.units[i];
                    let matchups: i64 = opposing
                        .iter()
                        .map(|&t| {
                            let enemy = &self.b.units[t];
                            let gap = a.range() - enemy.range();
                            let advantage = gap
                                .max(0)
                                .min((a.distance_to(enemy) - enemy.range()).max(0));
                            let reply_turns =
                                (advantage + enemy.speed.max(1) - 1) / enemy.speed.max(1);
                            let lethal_intercept =
                                a.damage_to(enemy).saturating_mul(reply_turns) >= enemy.hp;
                            let reach = if a.can_move_and_attack() {
                                let guns = opposing
                                    .iter()
                                    .filter(|&&j| {
                                        let gun = &self.b.units[j];
                                        gun.attack > 0 && gun.distance_to(enemy) <= gun.range() + 2
                                    })
                                    .count()
                                    .max(1) as i32;
                                (14000 / (100 + 35 * (guns - 1))).max(50)
                            } else {
                                (100 + advantage * if lethal_intercept { 35 } else { 8 }).min(250)
                            };
                            // Estimate the approach using upgraded HP and actual damage
                            // bonuses. Numerous rifles which die before reaching a
                            // sniper are not equivalent to numerous charging counters.
                            let closing = if a.can_move_and_attack() || enemy.can_move_and_attack()
                            {
                                0
                            } else {
                                ((-gap).max(0).min((a.distance_to(enemy) - a.range()).max(0))
                                    + a.speed.max(1)
                                    - 1)
                                    / a.speed.max(1)
                            };
                            let exposure = enemy.damage_to(a).max(0).saturating_mul(closing);
                            let survival = if closing == 0 {
                                100
                            } else {
                                ((a.hp - exposure).max(0) * 100 / a.hp.max(1)).clamp(15, 100)
                            };
                            i64::from(a.hp.max(0))
                                * i64::from(a.damage_to(enemy).max(0))
                                * i64::from(reach)
                                * i64::from(survival)
                                / 100
                        })
                        .sum();
                    matchups / opposing.len().max(1) as i64
                })
                .sum()
        };
        (power(&friends, &self.own), power(&self.own, &friends))
    }
    fn outmatched(&self) -> bool {
        let (friends, enemies) = self.force_balance();
        enemies > 0 && friends * 10 < enemies * 6
    }
    fn has_superiority(&self) -> bool {
        let (friends, enemies) = self.force_balance();
        // Leave a margin for this approximate estimate. Equality is not a
        // reason to leave defensive positions and start an encirclement.
        !self.own.is_empty() && friends > 0 && friends * 5 > enemies * 6
    }

    fn attack_options(&self, risk_aware: bool) -> Vec<Shot> {
        let mut result = Vec::new();
        for i in self.guards.iter().chain(&self.turrets).copied() {
            let actor = &self.b.units[i];
            if actor.hp <= 0 || actor.attack <= 0 {
                continue;
            }
            let field = (actor.can_move_and_attack()).then(|| {
                Field::new(
                    self.map,
                    actor.cell(),
                    actor.heavy,
                    actor.speed.max(0) as usize,
                    |_| 0,
                )
            });
            for &t in &self.own {
                let target = &self.b.units[t];
                if !actor.attack_at(actor.distance_to(target)) || !self.charge_may_target(i, t) {
                    continue;
                }
                let damage = actor.damage_to(target)
                    + self
                        .shooters(i, t)
                        .iter()
                        .map(|&j| self.b.units[j].damage_to(target))
                        .sum::<i32>();
                if damage <= 0 {
                    continue;
                }
                let killed = (damage >= target.hp).then_some(t);
                let mut endpoints = Vec::new();
                if let Some(field) = &field {
                    for (dx, dy) in WAVE {
                        let p = [target.cell()[0] + dx, target.cell()[1] + dy];
                        if !inside(p[0], p[1]) || !(p == actor.cell() || Battle::free(self.map, p))
                        {
                            continue;
                        }
                        let steps = field.steps[idx(p[0], p[1])];
                        if steps > actor.speed.max(0) as usize {
                            continue;
                        }
                        let risk = if risk_aware {
                            self.incoming(i, p, killed)
                        } else {
                            0
                        };
                        endpoints.push((risk >= actor.hp, risk, steps, p));
                    }
                    endpoints.sort();
                    // Keep a safe approach and the shortest alternative for
                    // full squad evaluation; do not blindly pick the first tile.
                    let nearest = endpoints
                        .iter()
                        .min_by_key(|(_, _, steps, p)| (*steps, *p))
                        .copied();
                    endpoints.truncate(1);
                    if risk_aware
                        && let Some(p) = nearest
                        && !endpoints.contains(&p)
                    {
                        endpoints.push(p);
                    }
                } else {
                    endpoints.push((
                        false,
                        if risk_aware {
                            self.incoming(i, actor.cell(), killed)
                        } else {
                            0
                        },
                        0,
                        actor.cell(),
                    ));
                }
                for (_, risk, _, p) in endpoints {
                    if actor.can_move_and_attack()
                        && !ranged_unit(target)
                        && risk >= actor.hp
                        && damage < target.hp
                        && !self.outmatched()
                    {
                        continue;
                    }
                    let route = if p == actor.cell() {
                        None
                    } else {
                        field.as_ref().and_then(|f| f.route(p))
                    };
                    let rank = self.priority(i, t) / 30 + hit_value(target, damage);
                    result.push(Shot {
                        actor: i,
                        target: t,
                        route,
                        damage,
                        risk,
                        rank,
                    });
                }
            }
        }
        result
    }

    fn escape_outlook(&self, i: usize, p: [i32; 2]) -> bool {
        if self.losing_interception(i, p) {
            return false;
        }
        let guard = &self.b.units[i];
        if ranged_unit(guard)
            && self.gun_needs_space(i)
            && !self.gun_needs_space_at(i, p)
            && self.incoming(i, p, None) < guard.hp
        {
            return true;
        }
        if ranged_unit(guard)
            && self.incoming(i, p, None).max(self.breach_risk(i, p)) < guard.hp
            && self
                .incoming(i, guard.cell(), None)
                .max(self.breach_risk(i, guard.cell()))
                >= guard.hp
        {
            return true;
        }
        // Cover belongs to this position, not to each enemy being inspected.
        // Resolving the same allied countercharge for every raider multiplies
        // the most expensive part of a retreat without changing the answer.
        if self.screen_cover(i, p) > 0 {
            return true;
        }
        self.own.iter().any(|&t| {
            let enemy = &self.b.units[t];
            let distance = cheb(p, enemy.cell());
            // Enough separation for a real firing activation after pursuit,
            // or a lethal interception of a shorter-ranged approaching unit.
            let kite = distance <= guard.distance && distance - enemy.speed > enemy.range();
            let intercept = !enemy.can_move_and_attack()
                && enemy.range() <= guard.distance
                && distance > enemy.range()
                && guard.damage_to(enemy) >= enemy.hp;
            let screen = !enemy.can_move_and_attack()
                && self.guards.iter().chain(&self.turrets).copied().any(|j| {
                    let ally = &self.b.units[j];
                    j != i
                        && ally.hp > guard.hp
                        && ally.attack > 0
                        && ally.distance_to(enemy) <= ally.distance
                        && ally.distance_to(enemy) < distance
                });
            kite || intercept || screen
        }) || self.regroup_support(i, p).is_some()
    }

    /// A ranged guard may need two withdrawals before the pursuer reaches
    /// the allied line. Requiring that ally to fire already discards exactly
    /// the regroup that makes its future crossfire possible.
    fn regroup_support(&self, i: usize, p: [i32; 2]) -> Option<i32> {
        let guard = &self.b.units[i];
        if guard.can_move_and_attack() || guard.distance <= 1 || guard.speed <= 0 {
            return None;
        }
        let mut future_route = None;
        let mut best = None;
        for &t in &self.own {
            let enemy = &self.b.units[t];
            if guard.distance <= enemy.distance
                || enemy.damage_to(guard) <= 0
                || guard.distance_to(enemy) > enemy.range()
                || cheb(p, enemy.cell()) <= guard.distance_to(enemy)
            {
                continue;
            }
            for &j in self.guards.iter().chain(&self.turrets) {
                let ally = &self.b.units[j];
                let near = cheb(p, ally.cell());
                if j == i
                    || ally.hp <= guard.hp
                    || ally.damage_to(enemy) <= 0
                    || near > ally.distance.max(1) + guard.speed
                    || near > guard.distance_to(ally)
                    || ally.distance_to(enemy) > ally.range() + enemy.speed * 2
                {
                    continue;
                }
                let extra = if enemy.distance_to(ally) > enemy.range() {
                    enemy.damage_to(ally)
                } else {
                    0
                };
                if self.incoming(j, ally.cell(), None) + extra >= ally.hp {
                    continue;
                }
                let field = future_route.get_or_insert_with(|| {
                    Field::new(self.map, p, guard.heavy, guard.speed as usize, |_| 0)
                });
                for x in (p[0] - guard.speed).max(1)..=(p[0] + guard.speed).min(126) {
                    for y in (p[1] - guard.speed).max(1)..=(p[1] + guard.speed).min(126) {
                        let q = [x, y];
                        if field.steps[idx(x, y)] <= guard.speed as usize
                            && (q == p || Battle::free(self.map, q))
                            && cheb(q, ally.cell()) <= ally.distance.max(1)
                            && cheb(q, enemy.cell()) >= ally.distance_to(enemy)
                            && self.incoming(i, q, Some(t)) < guard.hp
                        {
                            let distance =
                                (p[0] - ally.cell()[0]).abs() + (p[1] - ally.cell()[1]).abs();
                            best = Some(best.map_or(distance, |old: i32| old.min(distance)));
                            break;
                        }
                    }
                }
            }
        }
        best
    }

    fn projected_plan(&self, plan: &Plan, damage: Option<i32>) -> (Battle, Vec<CollisionCell>) {
        let mut after = self.b.clone();
        let mut map = self.map.to_vec();
        let (i, route) = match plan {
            Plan::Move(i, r) => (*i, Some(r)),
            Plan::Attack(i, _, r) => (*i, r.as_ref()),
        };
        if let Some(end) = route.and_then(|r| r.last()).copied() {
            clear_body(&mut map, &after.units[i]);
            after.units[i].x = end[0] as f64;
            after.units[i].y = end[1] as f64;
            Battle::occupy(
                &mut map,
                end,
                after.units[i].size(),
                after.units[i].collision_body(),
            );
        }
        if let Plan::Attack(_, t, _) = plan {
            after.units[*t].hp -= damage.unwrap_or(0);
            if after.units[*t].hp <= 0 {
                clear_body(&mut map, &after.units[*t]);
                if after.units[*t].kind != "unit" {
                    after.units[*t].damaged = true;
                }
            }
        }
        (after, map)
    }

    fn opposing_reply(&self) -> (i64, Option<(usize, i32)>) {
        let mut worst = 0;
        let mut reply = None;
        for i in self.guards.iter().chain(&self.turrets).copied() {
            let u = &self.b.units[i];
            let damage = self.incoming(i, u.cell(), None);
            let lost = damage.min(u.hp).max(0);
            let cost = combat_value(u) * i64::from(lost) * 10 / i64::from(u.hp_max.max(1))
                + if damage >= u.hp {
                    700 + remaining_value(u) * 10
                } else {
                    0
                };
            if cost > worst {
                worst = cost;
                reply = Some((i, damage));
            }
        }
        for (i, hq) in self
            .b
            .units
            .iter()
            .enumerate()
            .filter(|(_, u)| u.id == 1000 && u.hp > 0 && !u.damaged)
        {
            let mut direct = 0;
            let mut charge = 0;
            for &t in &self.own {
                let a = &self.b.units[t];
                if a.distance_to(hq) <= a.distance {
                    direct += a.damage_to(hq);
                } else if a.can_move_and_attack() && a.distance_to(hq) <= a.range() {
                    let [w, h] = hq.size();
                    let [x, y] = hq.cell();
                    if self.charges.get(&t).is_some_and(|field| {
                        (x - w / 2 - 1..=x - w / 2 + w).any(|xx| {
                            (y - h / 2 - 1..=y - h / 2 + h).any(|yy| {
                                inside(xx, yy)
                                    && Battle::free(self.map, [xx, yy])
                                    && i32::from(field[idx(xx, yy)]) <= a.speed
                            })
                        })
                    }) {
                        charge = charge.max(a.damage_to(hq));
                    }
                }
            }
            let damage = direct + charge;
            let cost =
                i64::from(damage.min(hq.hp)) * 100 + if damage >= hq.hp { 20_000 } else { 0 };
            if cost > worst {
                worst = cost;
                reply = Some((i, damage));
            }
        }
        (worst, reply)
    }

    fn followup_value(
        after: &mut Battle,
        map: &mut [CollisionCell],
        reply: Option<(usize, i32)>,
    ) -> i64 {
        if let Some((i, damage)) = reply {
            after.units[i].hp -= damage;
            if after.units[i].hp <= 0 {
                clear_body(map, &after.units[i]);
                if after.units[i].kind != "unit" {
                    after.units[i].damaged = true;
                }
            }
        }
        let planner = Planner::new(after, map, after.own());
        planner.followup_hit() / 3
    }

    fn consider_plan(
        &self,
        best: &mut Option<(i64, Decision)>,
        decision: Decision,
        damage: Option<i32>,
        immediate_value: i64,
        loss_weight: i32,
    ) {
        let (mut after, mut map) = self.projected_plan(&decision.plan, damage);
        let (loss, reply) = Planner::new(&after, &map, after.own()).opposing_reply();
        let future = Self::followup_value(&mut after, &mut map, reply);
        let score = immediate_value + future - loss * i64::from(loss_weight) / 10;
        if best.as_ref().is_none_or(|(value, _)| score > *value) {
            *best = Some((score, decision));
        }
    }

    /// The reply needs a damage bound, not every charge route and priority.
    /// Passive guns share one volley and only one additional squad can charge.
    fn followup_hit(&self) -> i64 {
        let mut fields = BTreeMap::new();
        self.own
            .iter()
            .map(|&t| {
                let target = &self.b.units[t];
                let mut passive = 0;
                let mut charge = 0;
                for &i in self.guards.iter().chain(&self.turrets) {
                    let actor = &self.b.units[i];
                    if actor.hp <= 0 || actor.attack <= 0 || !self.charge_may_target(i, t) {
                        continue;
                    }
                    if actor.distance_to(target) <= actor.distance {
                        passive += actor.damage_to(target);
                    } else if actor.can_move_and_attack()
                        && actor.distance_to(target) <= actor.range()
                    {
                        let field = fields
                            .entry(i)
                            .or_insert_with(|| charge_field(self.map, actor));
                        if WAVE.iter().any(|&(dx, dy)| {
                            let p = [target.cell()[0] + dx, target.cell()[1] + dy];
                            inside(p[0], p[1])
                                && (p == actor.cell() || Battle::free(self.map, p))
                                && i32::from(field[idx(p[0], p[1])]) <= actor.speed
                        }) {
                            charge = charge.max(actor.damage_to(target));
                        }
                    }
                }
                if passive + charge > 0 {
                    hit_value(target, passive + charge)
                } else {
                    0
                }
            })
            .max()
            .unwrap_or(0)
    }

    fn position_progress(&self, i: usize, end: [i32; 2]) -> i64 {
        let u = &self.b.units[i];
        self.threats
            .iter()
            .map(|&t| {
                let enemy = &self.b.units[t];
                let old = (u.distance_to(enemy) - u.range()).max(0);
                let new = (cheb(end, enemy.cell()) - u.range()).max(0);
                if old == 0 || new >= old {
                    return 0;
                }
                let turns = |gap| (gap + u.speed.max(1) - 1) / u.speed.max(1);
                i64::from((turns(old) - turns(new)) * 160 + (old - new) * 20)
                    * i64::from(u.damage_to(enemy))
            })
            .max()
            .unwrap_or(0)
            .min(650)
    }

    fn combat_decision(&mut self) -> Option<Decision> {
        use DecisionReason::*;
        let outmatched = self.outmatched();
        let mut shots = self.attack_options(true);
        self.retain_preferred_shots(&mut shots);
        if let Some(plan) = self.counter_landing_volley(&shots) {
            return Some(CounterLandingVolley.select(plan));
        }
        if let Some(plan) = self.rescue_exposed_guard(&shots, outmatched) {
            return Some(ProtectThreatenedUnit.select(plan));
        }
        if let Some(shot) = shots
            .iter()
            .filter(|s| {
                s.damage >= self.b.units[s.target].hp
                    && s.risk < self.b.units[s.actor].hp
                    && (self.threatens_gun(s.target) || self.local_counterfire(s))
            })
            .max_by_key(|s| {
                (
                    !self.b.units[s.actor].can_move_and_attack(),
                    s.rank,
                    -s.risk,
                )
            })
        {
            return Some(SafeCounterattack.select(shot.plan()));
        }
        // A trooper with a survivable sniper kill should take it instead
        // of backing away from a threat that will be removed by that shot.
        if let Some(shot) = shots
            .iter()
            .filter(|s| {
                let actor = &self.b.units[s.actor];
                let target = &self.b.units[s.target];
                line_infantry(actor)
                    && target.has_infantry_damage_bonus()
                    && s.damage >= target.hp
                    && s.risk < actor.hp
            })
            .max_by_key(|s| (s.rank, -s.risk))
        {
            return Some(InfantryKillsSniper.select(shot.plan()));
        }
        self.reserve_screens(&mut shots);
        if let Some(shot) = shots
            .iter()
            .filter(|s| {
                self.b.units[s.actor].can_move_and_attack()
                    && ranged_unit(&self.b.units[s.target])
                    && s.damage >= self.b.units[s.target].hp
            })
            .max_by_key(|s| (s.risk < self.b.units[s.actor].hp, s.rank, -s.risk))
        {
            return Some(ChargeKillsRangedUnit.select(shot.plan()));
        }
        if let Some(shot) = shots
            .iter()
            .filter(|s| {
                ranged_unit(&self.b.units[s.target])
                    && s.damage >= self.b.units[s.target].hp
                    && s.risk < self.b.units[s.actor].hp
            })
            .max_by_key(|s| s.rank)
        {
            return Some(SafeKillOnRangedUnit.select(shot.plan()));
        }
        let advance = shots
            .is_empty()
            .then(|| {
                self.counterpressure()
                    .map(|plan| Counterpressure.select(plan))
            })
            .flatten()
            .or_else(|| {
                self.pursue_outranger(&shots)
                    .map(|plan| PursueOutranger.select(plan))
            });
        if advance
            .as_ref()
            .is_some_and(|decision| self.closes_on_ranged_threat(&decision.plan))
        {
            return advance;
        }
        if let Some(plan) = self.intercept_mobile_counters(&mut shots) {
            return Some(InterceptMobileCounter.select(plan));
        }
        let (mut escapes, mass_regroup) = self.withdrawals(&shots, outmatched);
        if let Some(plan) = self.urgent_response(&escapes, &shots, mass_regroup, outmatched) {
            if let Plan::Move(guard, _) = &plan
                && assault_armor(&self.b.units[*guard])
                && let Some(assault) = self.armored_assault(&shots, Some(*guard))
            {
                return Some(ArmoredAssault.select(assault));
            }
            return Some(ProtectThreatenedUnit.select(plan));
        }
        if let Some(shot) = shots
            .iter()
            .filter(|s| self.local_counterfire(s))
            .max_by_key(|s| (s.risk < self.b.units[s.actor].hp, s.route.is_none(), s.rank))
        {
            return Some(LocalCounterfire.select(shot.plan()));
        }
        if advance.is_some() {
            return advance;
        }
        if let Some(plan) = self.armored_assault(&shots, None) {
            return Some(ArmoredAssault.select(plan));
        }
        // Fire from an established position before spending another turn
        // arranging crossfire around the raid's last squad. Emergency
        // withdrawals above still take precedence.
        if self.own.len() == 1
            && let Some(shot) = shots
                .iter()
                .filter(|s| {
                    let actor = &self.b.units[s.actor];
                    let target = &self.b.units[s.target];
                    s.risk < actor.hp
                        && (s.damage >= target.hp
                            || s.route.is_none()
                                && actor.range() > target.range()
                                && !self.gun_needs_space(s.actor))
                })
                .max_by_key(|s| (s.damage >= self.b.units[s.target].hp, s.rank, -s.risk))
        {
            return Some(EngageLastRaider.select(shot.plan()));
        }
        if let Some(shot) = shots
            .iter()
            .filter(|s| {
                self.b.units[s.actor].can_move_and_attack()
                    && ranged_unit(&self.b.units[s.target])
                    && s.risk < self.b.units[s.actor].hp
                    && self.b.units.iter().any(|hq| {
                        hq.id == 1000
                            && hq.hp > 0
                            && !hq.damaged
                            && self.b.units[s.target].distance_to(hq)
                                <= self.b.units[s.target].range()
                    })
            })
            .max_by_key(|s| s.rank)
        {
            return Some(ChargeDefendsHeadquarters.select(shot.plan()));
        }
        if let Some(plan) = self.headquarters_intercept() {
            return Some(InterceptAtHeadquarters.select(plan));
        }
        if !self.holds_base_line()
            && !shots.iter().any(|s| {
                self.b.units[s.target].attack > 0
                    && s.damage >= self.b.units[s.target].hp
                    && s.risk < self.b.units[s.actor].hp
            })
        {
            if let Some(plan) = self.frontline_plan() {
                return Some(EstablishFrontline.select(plan));
            }
            if let Some(plan) = self.prepare_crossfire() {
                return Some(PrepareCrossfire.select(plan));
            }
        }
        if shots.iter().all(|s| self.b.units[s.target].attack == 0)
            && let Some(plan) = self.reinforce_guns()
        {
            return Some(ReinforceGuns.select(plan));
        }
        if shots.is_empty() {
            // Let counterpressure/territory find a useful position first when
            // the only withdrawal available merely delays an unchanged defeat.
            escapes.retain(|w| w.useful);
        }
        if shots.is_empty() && escapes.is_empty() {
            return None;
        }
        self.rank_combat_options(shots, escapes, mass_regroup, outmatched)
    }

    fn retain_preferred_shots(&self, shots: &mut Vec<Shot>) {
        let mut safe = BTreeMap::<usize, i32>::new();
        for s in shots.iter() {
            if s.risk < self.b.units[s.actor].hp {
                safe.entry(s.target)
                    .and_modify(|d| *d = (*d).max(s.damage))
                    .or_insert(s.damage);
            }
        }
        shots.retain(|s| {
            s.risk < self.b.units[s.actor].hp
                || !safe.get(&s.target).is_some_and(|&damage| {
                    damage.min(self.b.units[s.target].hp) >= s.damage.min(self.b.units[s.target].hp)
                })
        });
    }

    fn reserve_screens(&self, shots: &mut Vec<Shot>) {
        let held = self.screen_reserves();
        shots.retain(|s| {
            !held.contains(&s.actor)
                || ranged_unit(&self.b.units[s.target])
                || self.b.units[s.target].can_move_and_attack() && self.counter_intercept_ok(s)
                || self.threatens_gun(s.target)
                || s.route
                    .as_ref()
                    .is_none_or(|r| self.near_own_gun(*r.last().unwrap()))
        });
        // Cash in an available ranged-unit kill before another spatial move.
        // Against many guns keep a small, genuinely surviving mobile reserve;
        // numerical superiority of hunters is a reason to commit immediately.
        let hunters = self
            .guards
            .iter()
            .filter(|&&i| self.b.units[i].can_move_and_attack())
            .count();
        let guns = self
            .own
            .iter()
            .filter(|&&t| ranged_unit(&self.b.units[t]))
            .count();
        let reserve = if hunters > guns || guns <= 1 {
            0
        } else {
            hunters.div_ceil(4).clamp(1, 3)
        };
        shots.retain(|s| {
            if reserve == 0
                || !self.b.units[s.actor].can_move_and_attack()
                || !ranged_unit(&self.b.units[s.target])
                || s.risk < self.b.units[s.actor].hp
            {
                return true;
            }
            self.hunter_reserves(s) >= reserve
        });
    }

    fn intercept_mobile_counters(&self, shots: &mut Vec<Shot>) -> Option<Plan> {
        if self.has_ranged_guards() {
            shots.retain(|s| {
                !self.b.units[s.actor].can_move_and_attack()
                    || !self.b.units[s.target].can_move_and_attack()
                    || s.damage < self.b.units[s.target].hp
                    || self.counter_intercept_ok(s)
            });
            if let Some(shot) = shots
                .iter()
                .filter(|s| {
                    self.b.units[s.actor].can_move_and_attack()
                        && self.b.units[s.target].can_move_and_attack()
                        && s.damage >= self.b.units[s.target].hp
                })
                .max_by_key(|s| (s.risk < self.b.units[s.actor].hp, s.rank, -s.risk))
            {
                return Some(shot.plan());
            }
        }
        None
    }

    fn rank_combat_options(
        &mut self,
        mut shots: Vec<Shot>,
        mut escapes: Vec<Withdrawal>,
        mass_regroup: bool,
        outmatched: bool,
    ) -> Option<Decision> {
        use DecisionReason::*;
        let loss_weight = if outmatched { 2 } else { 8 };
        shots.sort_by_key(|s| {
            let u = &self.b.units[s.actor];
            let loss = combat_value(u) * i64::from(s.risk.min(u.hp)) / i64::from(u.hp_max.max(1))
                + if s.risk >= u.hp {
                    70 + remaining_value(u)
                } else {
                    0
                };
            std::cmp::Reverse(s.rank - loss * i64::from(loss_weight))
        });
        let mut shortlist: Vec<_> = (0..shots.len().min(4)).collect();
        let mut actors: BTreeSet<_> = shortlist.iter().map(|&k| shots[k].actor).collect();
        for (k, s) in shots.iter().enumerate() {
            if shortlist.len() >= 8 {
                break;
            }
            if actors.insert(s.actor) {
                shortlist.push(k);
            }
        }
        let mut best = None;
        for k in shortlist {
            let shot = &shots[k];
            let target = &self.b.units[shot.target];
            let plan = shot.plan();
            let proof = if !outmatched
                && shot.risk >= self.b.units[shot.actor].hp
                && shot.damage < target.hp
                && self.exchange(
                    shot.actor,
                    shot.target,
                    shot.route
                        .as_ref()
                        .and_then(|r| r.last())
                        .copied()
                        .unwrap_or_else(|| self.b.units[shot.actor].cell()),
                    shot.damage,
                ) {
                300
            } else {
                0
            };
            self.consider_plan(
                &mut best,
                RankedAttack.select(plan),
                Some(shot.damage),
                shot.rank + proof,
                loss_weight,
            );
        }
        escapes.sort_by_key(|w| {
            (
                std::cmp::Reverse(w.useful),
                std::cmp::Reverse(self.withdrawal_priority(w)),
                w.guard,
            )
        });
        for Withdrawal {
            guard: i,
            route,
            useful,
            ..
        } in escapes.into_iter().take(3)
        {
            let end = *route.last().unwrap();
            // Preserve a valuable gun when the move creates an actual kiting
            // or screened firing opportunity, even in an outmatched army.
            let tempo = if useful {
                100 + remaining_value(&self.b.units[i]) * 8
                    + if ranged_unit(&self.b.units[i])
                        && self.danger(i, self.b.units[i].cell()) >= self.b.units[i].hp
                        && self.danger(i, end) < self.b.units[i].hp
                    {
                        4_000
                    } else {
                        0
                    }
                    + i64::from(self.screen_cover(i, end)) * 5
                    + if mass_regroup && self.danger(i, end) == 0 {
                        250
                    } else {
                        0
                    }
            } else {
                -900
            };
            let immediate = tempo - route.len() as i64 * 8;
            self.consider_plan(
                &mut best,
                RankedWithdrawal.select(Plan::Move(i, route)),
                None,
                immediate,
                loss_weight,
            );
        }
        // A low-value shot can yield a turn to a genuine advance, but a
        // spatial move must improve contact/coverage and survive the response.
        if !shots.is_empty()
            && let Some(plan) = self.territory()
        {
            let (i, end) = match &plan {
                Plan::Move(i, r) => (*i, *r.last().unwrap()),
                _ => unreachable!(),
            };
            // Space selects where to advance; it cannot repeatedly displace
            // an available shot just because the front has room to expand.
            self.consider_plan(
                &mut best,
                ControlTerritory.select(plan),
                None,
                self.position_progress(i, end),
                loss_weight,
            );
        }
        if !self.holds_base_line()
            && let Some((plan, investment)) = self.ranged_front()
        {
            self.consider_plan(
                &mut best,
                AdvanceRangedFront.select(plan),
                None,
                investment,
                loss_weight,
            );
        }
        if !self.holds_base_line()
            && let Some((plan, investment)) = self.hunt_plan()
        {
            let (i, end) = match &plan {
                Plan::Move(i, r) => (*i, *r.last().unwrap()),
                _ => unreachable!(),
            };
            let counter = self
                .threats
                .iter()
                .map(|&t| {
                    let target = &self.b.units[t];
                    if cheb(end, target.cell()) <= self.b.units[i].range() {
                        self.counter_threat(t) / 10
                    } else {
                        self.counter_threat(t) / 30
                    }
                })
                .max()
                .unwrap_or(0);
            let immediate = counter + self.position_progress(i, end).min(investment);
            self.consider_plan(
                &mut best,
                HuntCounter.select(plan),
                None,
                immediate,
                loss_weight,
            );
        }
        if let Some(plan) = self.reinforce_guns() {
            let (i, end) = match &plan {
                Plan::Move(i, r) => (*i, *r.last().unwrap()),
                _ => unreachable!(),
            };
            self.consider_plan(
                &mut best,
                ReinforceGuns.select(plan),
                None,
                350 + self.position_progress(i, end),
                loss_weight,
            );
        }
        best.map(|(_, decision)| decision)
    }

    fn hunter_reserves(&self, shot: &Shot) -> usize {
        let plan = shot.plan();
        let (after, map) = self.projected_plan(&plan, Some(shot.damage));
        let future = Planner::new(&after, &map, after.own());
        self.guards
            .iter()
            .filter(|&&j| {
                let ally = &after.units[j];
                j != shot.actor
                    && ally.can_move_and_attack()
                    && future.incoming(j, ally.cell(), None) < ally.hp
            })
            .count()
    }
}
