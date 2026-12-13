// Spatial planning and bounded exchange analysis for the ordinary PvP garrison.
// These are transient evaluations, not additional persisted orders or RNG.

fn combat_value(u: &Unit) -> i64 {
    i64::from(u.hp_max.max(1)) * 4
        + i64::from(u.attack.max(0)) * 6
        + i64::from(u.distance.max(0)) * 3
        + i64::from(u.speed.max(0))
        + if u.can_move_and_attack() { 12 } else { 0 }
        + if u.has_infantry_damage_bonus() { 8 } else { 0 }
        + if u.heavy { 8 } else { 0 }
}

fn controls(
    u: &Unit,
    p: [i32; 2],
    q: [i32; 2],
    charge: Option<&[u8]>,
    map: &[CollisionCell],
) -> bool {
    if cheb(p, q) <= u.distance {
        return true;
    }
    u.can_move_and_attack()
        && cheb(p, q) <= u.range()
        && charge.is_some_and(|field| {
            WAVE.iter().any(|&(dx, dy)| {
                let end = [q[0] + dx, q[1] + dy];
                inside(end[0], end[1])
                    && (end == p || Battle::free(map, end))
                    && i32::from(field[idx(end[0], end[1])]) <= u.speed
            })
        })
}

impl Planner<'_> {
    /// A nearby enemy must answer a survivable lethal countershot
    /// before unrelated guards spend the turn extending the rear perimeter.
    /// This is one move, not a speculative multi-turn charge through fire.
    fn counterpressure(&mut self) -> Option<Plan> {
        let mut best = None;
        for i in self.guards.clone() {
            let guard = &self.b.units[i];
            if guard.hp <= 0 || guard.speed <= 0 || guard.attack <= 0 || guard.can_move_and_attack()
            {
                continue;
            }
            let field = Field::new(
                self.map,
                guard.cell(),
                guard.heavy,
                guard.speed as usize,
                |_| 0,
            );
            for t in self.threats.clone() {
                let enemy = &self.b.units[t];
                let distance = guard.distance_to(enemy);
                if enemy.attack <= 0
                    || enemy.range() < guard.range()
                    || (enemy.range() > guard.range() && distance > enemy.range())
                    || distance > guard.range() + guard.speed
                    || distance <= guard.range()
                {
                    continue;
                }
                let volley = guard.damage_to(enemy)
                    + self
                        .shooters(i, t)
                        .iter()
                        .map(|&j| self.b.units[j].damage_to(enemy))
                        .sum::<i32>();
                if volley < enemy.hp {
                    continue;
                }
                for x in (enemy.cell()[0] - guard.distance).max(1)
                    ..=(enemy.cell()[0] + guard.distance).min(126)
                {
                    for y in (enemy.cell()[1] - guard.distance).max(1)
                        ..=(enemy.cell()[1] + guard.distance).min(126)
                    {
                        let p = [x, y];
                        let steps = field.steps[idx(x, y)];
                        if steps == 0 || steps > guard.speed as usize || !Battle::free(self.map, p)
                        {
                            continue;
                        }
                        let incoming = self.danger(i, p);
                        if incoming >= guard.hp {
                            continue;
                        }
                        let score = self.priority(i, t) + combat_value(enemy) * 10
                            - i64::from(incoming) * 100
                            + i64::from((guard.distance - cheb(p, enemy.cell())).max(0)) * 80
                            - steps as i64 * 10;
                        if best.as_ref().is_none_or(|(old, _, _)| score > *old) {
                            best = Some((score, i, p));
                        }
                    }
                }
            }
        }
        let (_, i, p) = best?;
        let guard = &self.b.units[i];
        let field = Field::new(
            self.map,
            guard.cell(),
            guard.heavy,
            guard.speed as usize,
            |_| 0,
        );
        Some(Plan::Move(i, field.route(p)?))
    }

    fn building_priority(&self, t: usize) -> i64 {
        let enemy = &self.b.units[t];
        self.b
            .units
            .iter()
            .filter(|u| u.kind == "building" && u.hp > 0 && !u.damaged)
            .filter(|u| !matches!(u.id, 1026 | 1028))
            .map(|u| {
                let distance = enemy.distance_to(u);
                let reach = enemy.range() + enemy.speed.max(0) + 3;
                if distance > reach {
                    return 0;
                }
                let weight = if u.id == 1000 { 60_000 } else { 800 };
                weight / i64::from((distance - enemy.range()).max(0) + 1)
            })
            .max()
            .unwrap_or(0)
    }

    /// A sacrifice needs a valuable kill, or a kill next turn even if the
    /// wounded elite retreats. Merely dealing some damage never qualifies.
    fn exchange(&self, i: usize, t: usize, p: [i32; 2], damage: i32) -> bool {
        let actor = &self.b.units[i];
        let target = &self.b.units[t];
        if !has_ranged_profile(target) || target.can_move_and_attack() {
            return false;
        }
        let elites = self
            .own
            .iter()
            .filter(|&&j| has_ranged_profile(&self.b.units[j]))
            .count();
        if elites > 3 {
            return false;
        }
        let reserves: Vec<_> = self
            .guards
            .iter()
            .chain(&self.turrets)
            .copied()
            .filter(|&j| j != i && self.b.alive(j) && self.b.units[j].attack > 0)
            .collect();
        if reserves.is_empty() {
            return false;
        }
        let benefit = combat_value(target);
        let cost = combat_value(actor);
        if benefit * 2 < cost * 3 + 16 {
            return false;
        }
        let mut after = self.b.clone();
        after.units[i].x = p[0] as f64;
        after.units[i].y = p[1] as f64;
        after.units[i].hp = 0; // Pessimistic: the offered unit is lost.
        after.units[t].hp -= damage;
        let mut map = self.map.to_vec();
        for j in [i, t] {
            let u = &self.b.units[j];
            let q = u.cell();
            if map[idx(q[0], q[1])].id() == u.id {
                map[idx(q[0], q[1])] = CollisionCell::Free;
            }
        }
        if after.units[t].hp <= 0 {
            return self.exchange_reserves(&after, &map, &reserves, cost, benefit, None);
        }
        // A one-turn proof only. Large, uncertain chases are refused.
        let enemy = &after.units[t];
        if enemy.speed > 6 {
            return false;
        }
        let mut standing_map = map.clone();
        let old_target = enemy.cell();
        standing_map[idx(old_target[0], old_target[1])] = target.collision_body();
        let standing = Planner::new(&after, &standing_map, after.own());
        let stable: Vec<_> = reserves
            .iter()
            .copied()
            .filter(|&j| standing.incoming(j, after.units[j].cell(), None) < after.units[j].hp)
            .collect();
        let cost = cost
            + reserves
                .iter()
                .filter(|j| !stable.contains(j))
                .map(|&j| combat_value(&after.units[j]))
                .sum::<i64>();
        if stable.is_empty() || benefit * 2 < cost * 3 + 16 {
            return false;
        }
        let escape = charge_field(&map, enemy);
        let mut cells = vec![enemy.cell()];
        for x in (enemy.cell()[0] - enemy.speed).max(1)..=(enemy.cell()[0] + enemy.speed).min(126) {
            for y in
                (enemy.cell()[1] - enemy.speed).max(1)..=(enemy.cell()[1] + enemy.speed).min(126)
            {
                if [x, y] != enemy.cell()
                    && Battle::free(&map, [x, y])
                    && i32::from(escape[idx(x, y)]) <= enemy.speed
                {
                    cells.push([x, y]);
                }
            }
        }
        // Compute possible reply routes with the old target cell cleared.
        // Each actual route below must also avoid its new occupied cell.
        let routes: BTreeMap<_, _> = stable
            .iter()
            .copied()
            .filter(|&j| after.units[j].can_move_and_attack())
            .map(|j| {
                let a = &after.units[j];
                (
                    j,
                    Field::new(&map, a.cell(), a.heavy, a.speed.max(0) as usize, |_| 0),
                )
            })
            .collect();
        for q in cells {
            after.units[t].x = q[0] as f64;
            after.units[t].y = q[1] as f64;
            map[idx(q[0], q[1])] = target.collision_body();
            let future = Planner::new(&after, &map, after.own());
            let passive: i32 = stable
                .iter()
                .map(|&j| {
                    let a = &after.units[j];
                    if a.distance_to(&after.units[t]) <= a.distance {
                        a.damage_to(&after.units[t])
                    } else {
                        0
                    }
                })
                .sum();
            let captured = stable.iter().any(|&j| {
                let a = &after.units[j];
                let (total, end) = if a.distance_to(&after.units[t]) <= a.distance {
                    (passive, a.cell())
                } else if let Some(field) = routes.get(&j) {
                    let end = WAVE
                        .iter()
                        .filter_map(|&(dx, dy)| {
                            let end = [q[0] + dx, q[1] + dy];
                            if !inside(end[0], end[1])
                                || !(end == a.cell() || Battle::free(&map, end))
                                || field.steps[idx(end[0], end[1])] > a.speed.max(0) as usize
                            {
                                return None;
                            }
                            let route = field.route(end)?;
                            (!route.iter().skip(1).any(|&step| step == q))
                                .then_some((route.len(), end))
                        })
                        .min()
                        .map(|(_, end)| end);
                    let Some(end) = end else {
                        return false;
                    };
                    (passive + a.damage_to(&after.units[t]), end)
                } else {
                    return false;
                };
                if total < after.units[t].hp {
                    return false;
                }
                // The stable set survives a volley from the initial position.
                // This non-charging elite can move OR shoot in its activation;
                // do not invent a free shot after its retreat before our reply.
                let extra = if future.incoming(j, end, Some(t)) >= a.hp {
                    combat_value(a)
                } else {
                    0
                };
                cost + extra <= benefit * 2 / 3
                    && self.exchange_reserves(
                        &after,
                        &map,
                        &reserves,
                        cost + extra,
                        benefit,
                        Some(t),
                    )
            });
            map[idx(q[0], q[1])] = CollisionCell::Free;
            if !captured {
                return false;
            }
        }
        true
    }

    fn exchange_reserves(
        &self,
        after: &Battle,
        map: &[CollisionCell],
        reserves: &[usize],
        cost: i64,
        benefit: i64,
        killed: Option<usize>,
    ) -> bool {
        let future = Planner::new(after, map, after.own());
        let mut losses = cost;
        let mut survivors = Vec::new();
        for &j in reserves {
            let a = &after.units[j];
            if future.incoming(j, a.cell(), killed) >= a.hp {
                losses += combat_value(a);
            } else {
                survivors.push(j);
            }
        }
        // Do not empty the defence or expose it to a cascade of losing trades.
        if survivors.is_empty() || benefit * 2 < losses * 3 + 16 {
            return false;
        }
        // An intact remote reserve is insufficient if the trade removes the
        // only screen between another attacker and the headquarters.
        for hq in after
            .units
            .iter()
            .filter(|u| u.id == 1000 && u.hp > 0 && !u.damaged)
        {
            for &t in &future.own {
                if killed == Some(t) {
                    continue;
                }
                let enemy = &after.units[t];
                if enemy.distance_to(hq) <= enemy.range() + enemy.speed
                    && !survivors.iter().any(|&j| {
                        let a = &after.units[j];
                        a.distance_to(hq) <= a.range() + a.speed + 2
                            && a.distance_to(enemy) <= a.range() + a.speed + 2
                    })
                {
                    return false;
                }
            }
        }
        true
    }
}

impl Planner<'_> {
    /// Threat is relative to the surviving composition, not a fixed unit name.
    fn counter_threat(&self, target: usize) -> i64 {
        let enemy = &self.b.units[target];
        self.guards
            .iter()
            .map(|&i| {
                let ally = &self.b.units[i];
                let hit = enemy.damage_to(ally);
                let counters = hit >= ally.hp
                    || (enemy.range() > ally.range() && !enemy.can_move_and_attack())
                    || (ally.distance >= 5 && enemy.can_move_and_attack())
                    || (ally.heavy && hit > enemy.attack);
                if counters { combat_value(ally) * 12 } else { 0 }
            })
            .sum::<i64>()
            .min(15_000)
    }
    fn screen_cover(&self, i: usize, p: [i32; 2]) -> i32 {
        let key = (i, idx(p[0], p[1]));
        if let Some(&cover) = self.covers.borrow().get(&key) {
            return cover;
        }
        let guard = &self.b.units[i];
        let cover = self
            .threats
            .iter()
            .map(|&t| {
                let enemy = &self.b.units[t];
                let cover = self
                    .guards
                    .iter()
                    .chain(&self.turrets)
                    .copied()
                    .filter_map(|j| {
                        let ally = &self.b.units[j];
                        let near = cheb(p, ally.cell());
                        let enemy_gap = ally.distance_to(enemy);
                        (j != i
                            && ally.hp > 0
                            && ally.attack > 0
                            && near <= ally.range().clamp(2, 4)
                            && enemy_gap < cheb(p, enemy.cell())
                            && enemy_gap <= ally.range() + enemy.speed.max(0)
                            && ally.damage_to(enemy) > 0
                            && (ally.hp > enemy.damage_to(ally)
                                || ally.damage_to(enemy) >= enemy.hp)
                            && (guard.distance > ally.distance
                                || ally.can_move_and_attack()
                                || ally.heavy
                                || ranged_unit(ally)))
                        .then_some(ally.damage_to(enemy) * 20 + ally.hp.min(20))
                    })
                    .max()
                    .unwrap_or(0);
                // Interception evaluates the whole squad, independently of
                // which ally contributed this cover score. Do it once.
                if cover > 0 && self.screen_stops(i, p, t) {
                    cover
                } else {
                    0
                }
            })
            .max()
            .unwrap_or(0);
        let mut cache = self.covers.borrow_mut();
        if cache.len() >= 4096 {
            cache.retain(|&(guard, _), _| guard == i);
            if cache.len() >= 4096 {
                cache.pop_first();
            }
        }
        cache.insert(key, cover);
        cover
    }
    fn abandons_screen(&self, i: usize, p: [i32; 2]) -> bool {
        let guard = &self.b.units[i];
        if !guard.can_move_and_attack() && !guard.heavy {
            return false;
        }
        self.guards.iter().copied().any(|j| {
            let gun = &self.b.units[j];
            j != i
                && gun.distance >= 5
                && guard.distance_to(gun) <= 4
                && cheb(p, gun.cell()) > 4
                && self.own.iter().any(|&t| {
                    let enemy = &self.b.units[t];
                    (enemy.can_move_and_attack() || enemy.damage_to(gun) >= gun.hp)
                        && enemy.distance_to(gun) <= enemy.range() + enemy.speed
                })
                && !self.guards.iter().any(|&k| {
                    k != i
                        && k != j
                        && self.b.units[k].distance_to(gun) <= 4
                        && (self.b.units[k].can_move_and_attack() || self.b.units[k].heavy)
                })
        })
    }
    /// A weaker defence can still threaten its counters. Approach the edge of
    /// their range safely; enter fire only for a survivable next-turn threat.
    fn hunt_counter(&mut self) -> Option<Plan> {
        self.hunt_plan().map(|(plan, _)| plan)
    }

    fn hunt_plan(&mut self) -> Option<(Plan, i64)> {
        let elites = self.has_ranged_attackers();
        let mobiles = self
            .own
            .iter()
            .any(|&t| self.b.units[t].can_move_and_attack());
        let held = self.screen_reserves();
        let targets: Vec<_> = self
            .threats
            .iter()
            .copied()
            .filter(|&t| {
                let enemy = &self.b.units[t];
                if elites {
                    ranged_unit(enemy)
                } else if mobiles {
                    enemy.can_move_and_attack()
                } else {
                    line_infantry(enemy) || enemy.heavy
                }
            })
            .collect();
        if targets.is_empty() {
            return None;
        }
        let mut best = None;
        for i in self.guards.clone() {
            let guard = &self.b.units[i];
            if guard.speed <= 0 || guard.attack <= 0 || !guard.can_move_and_attack() {
                continue;
            }
            // Follow a real route to an attack tile. Geometric distance gives
            // false threats behind buildings and can send a hunter in circles.
            let field = Field::new(self.map, guard.cell(), guard.heavy, 64, |_| 0);
            let nearest_contact = targets
                .iter()
                .map(|&t| {
                    let enemy = &self.b.units[t];
                    WAVE.iter()
                        .filter_map(|&(dx, dy)| {
                            let p = [enemy.cell()[0] + dx, enemy.cell()[1] + dy];
                            (inside(p[0], p[1]) && (p == guard.cell() || Battle::free(self.map, p)))
                                .then(|| field.steps[idx(p[0], p[1])])
                        })
                        .min()
                        .unwrap_or(usize::MAX)
                })
                .min()
                .unwrap_or(usize::MAX);
            for &t in &targets {
                let enemy = &self.b.units[t];
                let mut goals: Vec<_> = WAVE
                    .iter()
                    .filter_map(|&(dx, dy)| {
                        let p = [enemy.cell()[0] + dx, enemy.cell()[1] + dy];
                        (inside(p[0], p[1]) && (p == guard.cell() || Battle::free(self.map, p)))
                            .then(|| (field.steps[idx(p[0], p[1])], p))
                    })
                    .filter(|&(steps, _)| steps <= 64)
                    .collect();
                goals.sort();
                let Some(&(old_steps, _)) = goals.first() else {
                    continue;
                };
                let old_gap = old_steps.saturating_sub(guard.speed as usize);
                let current_risk = self.danger(i, guard.cell());
                let ideal = enemy.range() + 1;
                let old_margin = (guard.distance_to(enemy) - ideal).abs();
                let screen = self.weak_hunter_screen(i, t);
                let volley = guard.damage_to(enemy)
                    + self
                        .shooters(i, t)
                        .iter()
                        .map(|&j| self.b.units[j].damage_to(enemy))
                        .sum::<i32>();
                for (_, goal) in goals {
                    let Some(route) = field.route(goal) else {
                        continue;
                    };
                    for step in 1..=route.len().saturating_sub(1).min(guard.speed as usize) {
                        let p = route[step];
                        if !Battle::free(self.map, p)
                            || self.abandons_hq(i, p)
                            || self.abandons_screen(i, p)
                            || self.leaves_gun_support(i, p)
                            || held.contains(&i) && !self.near_own_gun(p) && !self.threatens_gun(t)
                        {
                            continue;
                        }
                        let remaining = route.len() - 1 - step;
                        let can_answer = remaining <= guard.speed as usize;
                        let risk = self.danger(i, p);
                        if screen.is_some_and(|gun| cheb(p, gun) > 4.max(cheb(guard.cell(), gun)))
                            && !(can_answer && volley >= enemy.hp && risk == 0)
                        {
                            continue;
                        }
                        if ranged_unit(enemy)
                            && guard.range() == enemy.range()
                            && !can_answer
                            && remaining >= old_steps
                            && risk >= current_risk
                        {
                            continue;
                        }
                        // In the final infantry phase, changing prey must
                        // shorten actual contact, not restart a standoff at
                        // another stack while the rest of the garrison waits.
                        if !elites
                            && !mobiles
                            && remaining >= nearest_contact
                            && risk >= current_risk
                        {
                            continue;
                        }
                        if risk >= guard.hp || risk > 0 && !can_answer {
                            continue;
                        }
                        if risk > 0
                            && volley < enemy.hp
                            && risk.saturating_mul(2) >= guard.hp
                            && !self.outmatched()
                        {
                            continue;
                        }
                        let new_gap = remaining.saturating_sub(guard.speed as usize);
                        let gain = (old_gap as i64 - new_gap as i64) * 20
                            + (i64::from(can_answer)
                                - i64::from(old_steps <= guard.speed as usize))
                                * combat_value(enemy)
                                * 6
                            + i64::from(current_risk - risk) * 100
                            + i64::from(old_margin - (cheb(p, enemy.cell()) - ideal).abs()) * 2;
                        if gain <= step as i64 {
                            continue;
                        }
                        let screen_gain = screen.map_or(0, |gun| {
                            i64::from(cheb(guard.cell(), gun) - cheb(p, gun)) * 120
                        });
                        let value = self.priority(i, t) / 20 + gain + screen_gain - step as i64;
                        if best.as_ref().is_none_or(|(score, _, _, _)| value > *score) {
                            let turns = new_gap.div_ceil(guard.speed as usize);
                            let investment = hit_value(enemy, volley) * 4 / (turns as i64 + 4);
                            best = Some((value, i, route[..=step].to_vec(), investment));
                        }
                    }
                }
            }
        }
        best.map(|(_, i, route, investment)| (Plan::Move(i, route), investment))
    }
}
