fn assault_armor(unit: &Unit) -> bool {
    unit.heavy && !unit.can_move_and_attack() && (crate::balance::hyena(unit.id) || unit.id == 2011)
}

impl Planner<'_> {
    fn armored_assault(&mut self, shots: &[Shot], only_guard: Option<usize>) -> Option<Plan> {
        let mut best = None;
        for i in self.guards.clone() {
            let guard = &self.b.units[i];
            if only_guard.is_some_and(|j| j != i) || !assault_armor(guard) {
                continue;
            }
            let priority_target = |t: usize| {
                let target = &self.b.units[t];
                target.attack > 0
                    && (ranged_unit(target)
                        || assault_armor(target)
                        || target.can_move_and_attack())
            };
            for shot in shots
                .iter()
                .filter(|s| s.actor == i && priority_target(s.target))
            {
                if let Some(value) =
                    self.armor_trade(i, shot.target, guard.cell(), shot.damage, 0, shot.risk)
                {
                    let score = shot.rank + value;
                    if best.as_ref().is_none_or(|(old, _)| score > *old) {
                        best = Some((score, shot.plan()));
                    }
                }
            }

            let speed = guard.speed.clamp(0, 64);
            if speed == 0 {
                continue;
            }
            let mut targets: Vec<_> = self
                .threats
                .iter()
                .copied()
                .filter(|&t| {
                    priority_target(t) && {
                        let gap = guard.distance_to(&self.b.units[t]) - guard.distance;
                        (1..=speed).contains(&gap)
                    }
                })
                .collect();
            if targets.is_empty() {
                continue;
            }
            targets.sort_by_key(|&t| {
                (
                    Reverse(self.priority(i, t)),
                    guard.distance_to(&self.b.units[t]),
                    t,
                )
            });
            let field = Field::new(self.map, guard.cell(), true, speed as usize, |_| 0);
            for t in targets.into_iter().take(4) {
                let enemy = &self.b.units[t];
                let volley = guard.damage_to(enemy)
                    + self
                        .shooters(i, t)
                        .iter()
                        .map(|&j| self.b.units[j].damage_to(enemy))
                        .sum::<i32>();
                if volley <= 0 || (enemy.hp - 1) / volley > 2 {
                    continue;
                }
                let priority = self.priority(i, t) / 30 + hit_value(enemy, volley);
                let [gx, gy] = guard.cell();
                for x in (gx - speed).max(1)..=(gx + speed).min(126) {
                    for y in (gy - speed).max(1)..=(gy + speed).min(126) {
                        let p = [x, y];
                        let steps = field.steps[idx(x, y)];
                        let reach = guard.distance - cheb(p, enemy.cell());
                        if reach < 0
                            || steps == 0
                            || steps > speed as usize
                            || !Battle::free(self.map, p)
                        {
                            continue;
                        }
                        let risk = self.danger(i, p);
                        let reply = if volley >= enemy.hp {
                            self.incoming(i, p, Some(t))
                        } else {
                            risk
                        };
                        let Some(value) = self.armor_trade(i, t, p, volley, risk, reply) else {
                            continue;
                        };
                        // Use a deep firing position when it costs little. It
                        // lets the armor answer a small step back by the raider.
                        let score = priority + value + i64::from(reach) * 40 - steps as i64 * 10;
                        if best.as_ref().is_some_and(|(old, _)| score <= *old)
                            || self.abandons_hq(i, p)
                            || self.abandons_screen(i, p)
                            || self.opens_charge_lane(i, p)
                        {
                            continue;
                        }
                        if let Some(route) = field.route(p) {
                            best = Some((score, Plan::Move(i, route)));
                        }
                    }
                }
            }
        }
        best.map(|(_, plan)| plan)
    }

    fn armor_trade(
        &self,
        i: usize,
        t: usize,
        cell: [i32; 2],
        damage: i32,
        entry: i32,
        reply: i32,
    ) -> Option<i64> {
        let guard = &self.b.units[i];
        let target = &self.b.units[t];
        let volleys_before_kill = (target.hp - 1) / damage;
        let after_kill = if volleys_before_kill == 0 {
            reply
        } else {
            self.incoming(i, cell, Some(t))
        };
        let loss = entry
            .saturating_add(reply.saturating_mul(volleys_before_kill))
            .saturating_add(after_kill);
        if loss >= guard.hp {
            return None;
        }
        let wound = combat_value(guard) * i64::from(loss) / i64::from(guard.hp_max.max(1));
        let gain = remaining_value(target) - wound;
        (gain > 0).then_some(gain * 8 - i64::from(loss) * 100)
    }

    /// Prefer closing far enough to punish a one-cell withdrawal. Armour
    /// can also take a position at the edge of its range if it can survive
    /// the crossfire while finishing the target.
    fn pursue_outranger(&mut self, shots: &[Shot]) -> Option<Plan> {
        let mut best = None;
        for i in self.guards.clone() {
            let guard = &self.b.units[i];
            if !holds_position_against_charges(guard) || guard.speed <= 0 || guard.attack <= 0 {
                continue;
            }
            if !shots.is_empty() && (!guard.heavy || shots.iter().any(|s| s.actor == i)) {
                continue;
            }
            let speed = guard.speed.min(64) as usize;
            let targets: Vec<_> = self
                .threats
                .iter()
                .copied()
                .filter_map(|t| {
                    let enemy = &self.b.units[t];
                    let distance = guard.distance_to(enemy);
                    if enemy.can_move_and_attack()
                        || enemy.range() <= guard.distance
                        || enemy.attack <= 0
                        || distance <= guard.distance
                        || !shots.is_empty()
                            && (!self.target_can_hit(t, i) || shots.iter().any(|s| s.target == t))
                    {
                        return None;
                    }
                    let pinning_ally = shots.is_empty()
                        && self.guards.iter().copied().any(|j| {
                            j != i
                                && self.b.units[j].distance < enemy.distance
                                && enemy.distance_to(&self.b.units[j])
                                    <= enemy.distance + enemy.speed
                        });
                    let limit = if pinning_ally {
                        (speed * 3).min(64)
                    } else {
                        speed
                    };
                    (distance <= guard.distance.saturating_add(limit as i32)).then_some((t, limit))
                })
                .collect();
            let Some(limit) = targets.iter().map(|&(_, limit)| limit).max() else {
                continue;
            };
            let field = Field::new(self.map, guard.cell(), guard.heavy, limit, |_| 0);
            for (t, limit) in targets {
                let enemy = &self.b.units[t];
                let support: i32 = self
                    .guards
                    .iter()
                    .chain(&self.turrets)
                    .copied()
                    .filter(|&j| {
                        j != i
                            && !self.b.units[j].can_move_and_attack()
                            && self.b.units[j].distance_to(enemy) < self.b.units[j].distance
                    })
                    .map(|j| self.b.units[j].damage_to(enemy))
                    .sum();
                let volley = guard.damage_to(enemy) + support;
                if volley <= 0 {
                    continue;
                }
                let turns = (enemy.hp + volley - 1) / volley;
                for x in (enemy.cell()[0] - guard.distance).max(1)
                    ..=(enemy.cell()[0] + guard.distance).min(126)
                {
                    for y in (enemy.cell()[1] - guard.distance).max(1)
                        ..=(enemy.cell()[1] + guard.distance).min(126)
                    {
                        let p = [x, y];
                        let steps = field.steps[idx(x, y)];
                        let reach = guard.distance - cheb(p, enemy.cell());
                        if steps == 0
                            || steps > limit
                            || !Battle::free(self.map, p)
                            || reach == 0 && !guard.heavy
                            || self.abandons_hq(i, p)
                            || self.abandons_screen(i, p)
                        {
                            continue;
                        }
                        let Some(mut route) = field.route(p) else {
                            continue;
                        };
                        let Some(first) = (1..=speed.min(steps))
                            .rev()
                            .find(|&k| Battle::free(self.map, route[k]))
                        else {
                            continue;
                        };
                        let risk = self.danger(i, p);
                        let mut total_risk = risk.saturating_mul(turns);
                        if guard.heavy && self.own.len() > 1 && total_risk < guard.hp {
                            // Survive the remaining guns after the target falls.
                            total_risk = total_risk.saturating_add(self.incoming(i, p, Some(t)));
                        }
                        let mut previous_stop = 0;
                        for _ in 0..2 {
                            if previous_stop + speed >= steps {
                                break;
                            }
                            let Some(stop) = (previous_stop + 1..=previous_stop + speed)
                                .rev()
                                .find(|&k| Battle::free(self.map, route[k]))
                            else {
                                total_risk = guard.hp;
                                break;
                            };
                            let tile = route[stop];
                            if self.abandons_hq(i, tile) || self.abandons_screen(i, tile) {
                                total_risk = guard.hp;
                                break;
                            }
                            total_risk = total_risk.saturating_add(self.danger(i, tile));
                            previous_stop = stop;
                        }
                        if previous_stop + speed < steps
                            || total_risk >= guard.hp
                            || cheb(route[first], enemy.cell()) >= guard.distance_to(enemy)
                        {
                            continue;
                        }
                        let score = self.priority(i, t) + i64::from(reach) * 120
                            - i64::from(total_risk) * 100
                            - steps as i64 * 10;
                        if best.as_ref().is_none_or(|(old, _, _)| score > *old) {
                            route.truncate(first + 1);
                            best = Some((score, i, route));
                        }
                    }
                }
            }
        }
        let (_, i, route) = best?;
        Some(Plan::Move(i, route))
    }
}
