// Roles and the reply to an interception. A nearby ally is not cover unless
// the squad can actually punish the attacker at its post-charge position.
fn has_ranged_profile(u: &Unit) -> bool {
    u.has_infantry_damage_bonus() || u.distance >= 5
}
fn ranged_unit(u: &Unit) -> bool {
    u.kind == "unit" && u.attack > 0 && has_ranged_profile(u)
}
fn line_infantry(u: &Unit) -> bool {
    !u.heavy && holds_position_against_charges(u)
}
fn holds_position_against_charges(u: &Unit) -> bool {
    u.kind == "unit"
        && !u.can_move_and_attack()
        && (!ranged_unit(u) || (u.heavy && u.resists_infantry()))
}
impl Planner<'_> {
    // A charge only pressures a stationary defender if at least one real
    // landing offers the raider a worthwhile exchange. Point-blank shots
    // remain direct fire and do not ask the attacker to leave its cell.
    fn actionable_fire(&self, i: usize) -> i32 {
        let victim = &self.b.units[i];
        let direct: i32 = self
            .own
            .iter()
            .copied()
            .filter(|&t| self.b.units[t].distance_to(victim) <= self.b.units[t].distance)
            .map(|t| self.b.units[t].damage_to(victim))
            .sum();
        if direct >= victim.hp {
            return direct;
        }
        let charge = self
            .charges
            .keys()
            .copied()
            .filter_map(|t| {
                let enemy = &self.b.units[t];
                let gap = victim.distance_to(enemy);
                let damage = enemy.damage_to(victim);
                if damage <= 0 || gap <= enemy.distance || gap > enemy.range() {
                    return None;
                }
                let gain = hit_value(victim, direct + damage) - hit_value(victim, direct);
                self.interception_landings(i, victim.cell(), t)
                    .into_iter()
                    .any(|q| {
                        let reply = self.interception_reply(i, victim.cell(), t, q);
                        reply == 0 || gain >= hit_value(enemy, reply)
                    })
                    .then_some(damage)
            })
            .max()
            .unwrap_or(0);
        direct + charge
    }

    fn opens_charge_lane(&self, i: usize, p: [i32; 2]) -> bool {
        if self.charges.is_empty() || !self.has_ranged_guards() {
            return false;
        }
        let start = self.b.units[i].cell();
        if start == p {
            return false;
        }
        let key = (i, idx(p[0], p[1]));
        if let Some(&opens) = self.opened_lanes.borrow().get(&key) {
            return opens;
        }
        let mut projected = None;
        let opens = self
            .guards
            .iter()
            .copied()
            .filter(|&g| g != i && ranged_unit(&self.b.units[g]))
            .any(|g| {
                let gun = &self.b.units[g];
                let cell = gun.cell();
                self.charges.iter().any(|(&t, field)| {
                    let enemy = &self.b.units[t];
                    let gap = enemy.distance_to(gun);
                    if gap <= enemy.distance
                        || gap > enemy.range()
                        || cheb(start, enemy.cell()) + cheb(start, cell) > enemy.range()
                        || cheb(start, cell) > 1
                            && self.map[idx(start[0], start[1])].allows_transit(enemy.heavy)
                    {
                        return false;
                    }
                    let (after, map) = projected.get_or_insert_with(|| {
                        self.projected_plan(&Plan::Move(i, vec![start, p]), None)
                    });
                    let new_field = charge_field(map, enemy);
                    WAVE.iter().any(|&(dx, dy)| {
                        let q = [cell[0] + dx, cell[1] + dy];
                        if !inside(q[0], q[1])
                            || !Battle::free(map, q)
                            || i32::from(new_field[idx(q[0], q[1])]) > enemy.speed
                            || Battle::free(self.map, q)
                                && i32::from(field[idx(q[0], q[1])]) <= enemy.speed
                        {
                            return false;
                        }
                        let future = Planner::new(after, map, after.own());
                        let mut attacker = enemy.clone();
                        attacker.x = q[0] as f64;
                        attacker.y = q[1] as f64;
                        let damage = future.interception_fire(gun, t, &attacker);
                        damage > 0
                            && hit_value(gun, damage)
                                >= hit_value(enemy, future.interception_reply(g, cell, t, q))
                    })
                })
            });
        let mut cache = self.opened_lanes.borrow_mut();
        if cache.len() >= 4096 {
            cache.clear();
        }
        cache.insert(key, opens);
        opens
    }

    fn weak_hunter_screen(&self, i: usize, t: usize) -> Option<[i32; 2]> {
        let hunter = &self.b.units[i];
        let enemy = &self.b.units[t];
        if !ranged_unit(enemy) || hunter.range() > enemy.range() {
            return None;
        }
        self.guards
            .iter()
            .copied()
            .filter_map(|j| {
                let gun = &self.b.units[j];
                let distance = hunter.distance_to(gun);
                (ranged_unit(gun)
                    && distance <= hunter.range()
                    && gun.distance_to(enemy) <= enemy.range() + gun.range() + enemy.speed)
                    .then_some((distance, j, gun.cell()))
            })
            .min()
            .map(|(_, _, cell)| cell)
    }

    fn regroups_toward_fire(&self, i: usize, p: [i32; 2]) -> bool {
        !self.losing_interception(i, p)
            && self.guards.iter().chain(&self.turrets).copied().any(|j| {
                let ally = &self.b.units[j];
                j != i
                    && ally.attack > 0
                    && ally.hp > 0
                    && cheb(p, ally.cell()) < self.b.units[i].distance_to(ally)
                    && cheb(p, ally.cell()) <= ally.range().max(2)
                    && self.own.iter().any(|&t| {
                        ally.distance_to(&self.b.units[t]) <= ally.range() + self.b.units[t].speed
                    })
            })
    }
    fn screen_stops(&self, i: usize, p: [i32; 2], t: usize) -> bool {
        let enemy = &self.b.units[t];
        let reachable = self.interception_landings(i, p, t);
        let landings = if !reachable.is_empty() {
            reachable
        } else if enemy.can_move_and_attack() {
            WAVE.iter()
                .filter_map(|&(dx, dy)| {
                    let q = [p[0] + dx, p[1] + dy];
                    (inside(q[0], q[1])
                        && (q == self.b.units[i].cell()
                            || q == enemy.cell()
                            || Battle::free(self.map, q)))
                    .then_some(q)
                })
                .collect::<Vec<_>>()
        } else {
            vec![enemy.cell()]
        };
        !landings.is_empty()
            && landings
                .into_iter()
                .all(|q| self.interception_reply(i, p, t, q) >= enemy.hp)
    }
    fn has_ranged_attackers(&self) -> bool {
        self.own.iter().any(|&t| ranged_unit(&self.b.units[t]))
    }
    fn has_ranged_guards(&self) -> bool {
        self.guards.iter().any(|&i| ranged_unit(&self.b.units[i]))
    }
    fn threatens_gun(&self, t: usize) -> bool {
        if self
            .player_hits
            .iter()
            .any(|&(a, i)| a == t && ranged_unit(&self.b.units[i]))
        {
            return true;
        }
        self.guards.iter().copied().any(|i| {
            let gun = &self.b.units[i];
            ranged_unit(gun) && self.target_can_hit(t, i)
        })
    }
    fn headquarters_threatened(&self) -> bool {
        self.b
            .units
            .iter()
            .filter(|u| u.id == 1000 && u.hp > 0 && !u.damaged)
            .any(|hq| {
                self.own.iter().any(|&t| {
                    let enemy = &self.b.units[t];
                    enemy.attack > 0 && enemy.distance_to(hq) <= enemy.range()
                })
            })
    }
    fn charge_may_target(&self, i: usize, t: usize) -> bool {
        let guard = &self.b.units[i];
        let target = &self.b.units[t];
        if !guard.can_move_and_attack()
            || guard.distance_to(target) <= guard.distance
            || ranged_unit(target)
            || target.can_move_and_attack()
            || self.threatens_gun(t)
            || (!self.has_ranged_attackers()
                && (!self
                    .own
                    .iter()
                    .any(|&j| self.b.units[j].can_move_and_attack())
                    || self.headquarters_threatened()))
        {
            return true;
        }
        // A gun already covering this target can make a charge decisive,
        // even when a separate enemy marksman is still alive elsewhere.
        let mut damage = guard.damage_to(target);
        let mut ranged_support = false;
        for &j in self.guards.iter().chain(&self.turrets) {
            if j != i && self.can_join_volley(j, t) {
                let ally = &self.b.units[j];
                damage += ally.damage_to(target);
                ranged_support |= ranged_unit(ally);
            }
        }
        ranged_support && damage >= target.hp
    }
    /// One enemy activation: every gun already in range can join its volley,
    /// but other chargers cannot also move. Use the actual attack direction.
    fn interception_fire(&self, victim: &Unit, t: usize, target: &Unit) -> i32 {
        self.own
            .iter()
            .map(|&j| {
                let enemy = if j == t { target } else { &self.b.units[j] };
                if enemy.distance_to(victim) <= enemy.distance {
                    enemy.damage_to(victim)
                } else {
                    0
                }
            })
            .sum()
    }
    /// A mobile screen must survive the crossfire at its counterattack tile.
    /// Being able to reach one rifle inside a whole squad is not safe cover.
    fn countercharge_risk(&self, guard: &Unit, killed: usize, map: &[CollisionCell]) -> i32 {
        let mut direct = 0;
        let mut charge = 0;
        for &j in &self.own {
            if j == killed {
                continue;
            }
            let enemy = &self.b.units[j];
            if enemy.distance_to(guard) <= enemy.distance {
                direct += enemy.damage_to(guard);
            } else if enemy.can_move_and_attack() && enemy.distance_to(guard) <= enemy.range() {
                let field = charge_field(map, enemy);
                if WAVE.iter().any(|&(dx, dy)| {
                    let q = [guard.cell()[0] + dx, guard.cell()[1] + dy];
                    inside(q[0], q[1])
                        && (q == enemy.cell() || Battle::free(map, q))
                        && i32::from(field[idx(q[0], q[1])]) <= enemy.speed
                }) {
                    charge = charge.max(enemy.damage_to(guard));
                }
            }
        }
        direct + charge
    }
    /// Exact range/path checks for the return volley after one enemy charge.
    /// Only one allied charger can activate; stationary guns can crossfire.
    fn interception_reply(&self, i: usize, p: [i32; 2], t: usize, landing: [i32; 2]) -> i32 {
        let key = (i, idx(p[0], p[1]), t, idx(landing[0], landing[1]));
        if let Some(&damage) = self.interceptions.borrow().get(&key) {
            return damage;
        }
        let damage = self.calculate_interception_reply(i, p, t, landing);
        let mut cache = self.interceptions.borrow_mut();
        if cache.len() >= 8192 {
            cache.retain(|&(guard, _, _, _), _| guard == i);
            if cache.len() >= 8192 {
                cache.pop_first();
            }
        }
        cache.insert(key, damage);
        damage
    }

    fn calculate_interception_reply(
        &self,
        i: usize,
        p: [i32; 2],
        t: usize,
        landing: [i32; 2],
    ) -> i32 {
        let mut target = self.b.units[t].clone();
        target.x = landing[0] as f64;
        target.y = landing[1] as f64;
        let mut victim = self.b.units[i].clone();
        victim.x = p[0] as f64;
        victim.y = p[1] as f64;
        let dead = self.interception_fire(&victim, t, &target) >= victim.hp;
        let allies: Vec<_> = self
            .guards
            .iter()
            .chain(&self.turrets)
            .copied()
            .filter(|&j| {
                let ally = if j == i { &victim } else { &self.b.units[j] };
                ally.hp > 0
                    && (j != i || !dead)
                    && (self.charge_may_target(j, t)
                        || ranged_unit(&victim) && target.distance_to(&victim) <= target.distance)
            })
            .collect();
        let direct: i32 = allies
            .iter()
            .map(|&j| {
                let gun = if j == i { &victim } else { &self.b.units[j] };
                if gun.distance_to(&target) <= gun.distance {
                    gun.damage_to(&target)
                } else {
                    0
                }
            })
            .sum();
        if direct >= target.hp {
            return direct;
        }
        let mut map = self.map.to_vec();
        clear_body(&mut map, &self.b.units[i]);
        clear_body(&mut map, &self.b.units[t]);
        if !dead {
            map[idx(p[0], p[1])] = victim.collision_body();
        }
        map[idx(landing[0], landing[1])] = target.collision_body();
        let mut chargers: Vec<_> = allies
            .iter()
            .copied()
            .filter(|&j| {
                let guard = if j == i { &victim } else { &self.b.units[j] };
                guard.can_move_and_attack()
                    && guard.distance_to(&target) <= guard.range()
                    && guard.distance_to(&target) > guard.distance
            })
            .collect();
        // One countercharge can activate. The first viable highest-damage
        // squad is the exact maximum; the other routes cannot improve it.
        chargers.sort_by_key(|&j| Reverse(self.b.units[j].damage_to(&target)));
        let static_reply = self.charges.keys().all(|&j| j == t);
        let charge = chargers
            .into_iter()
            .find_map(|j| {
                let guard = if j == i { &victim } else { &self.b.units[j] };
                let field = charge_field(&map, guard);
                WAVE.iter()
                    .any(|&(dx, dy)| {
                        let q = [landing[0] + dx, landing[1] + dy];
                        if !inside(q[0], q[1])
                            || !(q == guard.cell() || Battle::free(&map, q))
                            || i32::from(field[idx(q[0], q[1])]) > guard.speed
                        {
                            return false;
                        }
                        let mut counter = guard.clone();
                        counter.x = q[0] as f64;
                        counter.y = q[1] as f64;
                        // This activation targeted the retreating victim;
                        // the same enemy volley cannot also hit its screen.
                        if j == i {
                            counter.hp -= self.interception_fire(guard, t, &target);
                        }
                        if static_reply {
                            return self.countercharge_risk(&counter, t, &map) < counter.hp;
                        }
                        let mut after = map.clone();
                        clear_body(&mut after, guard);
                        clear_body(&mut after, &target);
                        after[idx(q[0], q[1])] = guard.collision_body();
                        self.countercharge_risk(&counter, t, &after) < counter.hp
                    })
                    .then_some(guard.damage_to(&target))
            })
            .unwrap_or(0);
        direct + charge
    }
    fn interception_landings(&self, i: usize, p: [i32; 2], t: usize) -> Vec<[i32; 2]> {
        let enemy = &self.b.units[t];
        if !enemy.can_move_and_attack() {
            return if cheb(p, enemy.cell()) <= enemy.distance {
                vec![enemy.cell()]
            } else {
                vec![]
            };
        }
        if cheb(p, enemy.cell()) > enemy.range() || !self.charge_can_hit(t, i, p, None) {
            return vec![];
        }
        let mut map = self.map.to_vec();
        clear_body(&mut map, &self.b.units[i]);
        map[idx(p[0], p[1])] = self.b.units[i].collision_body();
        let field = charge_field(&map, enemy);
        WAVE.iter()
            .filter_map(|&(dx, dy)| {
                let q = [p[0] + dx, p[1] + dy];
                (inside(q[0], q[1])
                    && (q == enemy.cell() || Battle::free(&map, q))
                    && i32::from(field[idx(q[0], q[1])]) <= enemy.speed)
                    .then_some(q)
            })
            .collect()
    }
    fn losing_interception(&self, i: usize, p: [i32; 2]) -> bool {
        let guard = &self.b.units[i];
        if !ranged_unit(guard) {
            return false;
        }
        self.own.iter().any(|&t| {
            let enemy = &self.b.units[t];
            self.incoming(i, p, None) >= guard.hp
                && self.interception_landings(i, p, t).into_iter().any(|q| {
                    self.interception_reply(i, p, t, q) < enemy.hp
                        || combat_value(enemy) * 3 < remaining_value(guard) * 2
                })
        })
    }
}
