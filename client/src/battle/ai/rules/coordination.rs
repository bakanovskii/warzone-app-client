// Squad roles and the one-turn loss of a physical barrier. These forecasts
// never turn buildings into cover against ordinary ranged fire.
impl Planner<'_> {
    fn gun_needs_space(&self, i: usize) -> bool {
        self.gun_needs_space_at(i, self.b.units[i].cell())
    }

    fn gun_needs_space_at(&self, i: usize, p: [i32; 2]) -> bool {
        let gun = &self.b.units[i];
        if !ranged_unit(gun) || gun.can_move_and_attack() {
            return false;
        }
        self.own.iter().any(|&t| {
            let enemy = &self.b.units[t];
            let gap = cheb(p, enemy.cell());
            if gun.has_infantry_damage_bonus()
                && enemy.has_infantry_damage_bonus()
                && enemy.distance > gun.distance
            {
                return gap <= enemy.distance
                    && (gap > gun.distance || gun.damage_to(enemy) < enemy.hp);
            }
            if enemy.can_move_and_attack()
                || enemy.attack <= 0
                || enemy.damage_to(gun) < gun.hp
                || enemy.range() >= gun.distance
                || gap > enemy.range() + enemy.speed.max(0)
            {
                return false;
            }
            let volley = gun.damage_to(enemy)
                + self
                    .shooters(i, t)
                    .iter()
                    .map(|&j| self.b.units[j].damage_to(enemy))
                    .sum::<i32>();
            if volley.saturating_mul(if gap > enemy.range() && gap <= gun.distance {
                2
            } else {
                1
            }) >= enemy.hp
            {
                return false;
            }
            if gap <= enemy.range() {
                return true;
            }
            let reach = charge_field(self.map, enemy);
            let [x, y] = p;
            ((x - enemy.range()).max(1)..=(x + enemy.range()).min(126)).any(|xx| {
                ((y - enemy.range()).max(1)..=(y + enemy.range()).min(126)).any(|yy| {
                    let q = [xx, yy];
                    q != p
                        && (Battle::free(self.map, q)
                            || q == enemy.cell()
                            || q == gun.cell() && p != gun.cell())
                        && i32::from(reach[idx(xx, yy)]) <= enemy.speed
                })
            })
        })
    }

    fn headquarters_intercept(&mut self) -> Option<Plan> {
        let attackers: Vec<_> = self
            .own
            .iter()
            .copied()
            .filter(|&t| {
                let enemy = &self.b.units[t];
                ranged_unit(enemy)
                    && self.b.units.iter().any(|hq| {
                        hq.id == 1000
                            && hq.hp > 0
                            && !hq.damaged
                            && enemy.distance_to(hq) <= enemy.range()
                    })
            })
            .collect();
        if attackers.is_empty() {
            return None;
        }
        let plan = self.hunt_plan()?.0;
        let Plan::Move(i, route) = &plan else {
            return None;
        };
        let end = *route.last()?;
        let guard = &self.b.units[*i];
        attackers
            .iter()
            .any(|&t| {
                let enemy = &self.b.units[t];
                cheb(end, enemy.cell()) < guard.distance_to(enemy)
                    && cheb(end, enemy.cell()) <= guard.range() + guard.speed
                    && self.incoming(*i, end, None) < guard.hp
            })
            .then_some(plan)
    }

    // Count a neighbour only when its range covers every direction from
    // which this enemy could fire at the advancing gun. Mere proximity is
    // not protection, and a mobile countercharge is not a free extra shot.
    fn ranged_cover(&self, i: usize, p: [i32; 2], t: usize) -> (i32, i32) {
        let gun = &self.b.units[i];
        let enemy = &self.b.units[t];
        if self.remaining_mobile_counters != 0 || enemy.can_move_and_attack() {
            return (0, 0);
        }
        let mut intercept = 0;
        let mut volley = 0;
        for &j in self.guards.iter().chain(&self.turrets) {
            let ally = &self.b.units[j];
            if j == i || ally.attack <= 0 || ally.can_move_and_attack() {
                continue;
            }
            let radius = ally.distance - cheb(ally.cell(), p);
            if radius < enemy.range() || self.incoming(j, ally.cell(), None) >= ally.hp {
                continue;
            }
            let damage = ally.damage_to(enemy).max(0);
            let reach = radius.min(gun.distance).min(cheb(p, enemy.cell()));
            let shots =
                ((reach - enemy.range()).max(1) + enemy.speed.max(1) - 1) / enemy.speed.max(1);
            intercept += damage.saturating_mul(shots);
            volley += damage;
        }
        (intercept, volley)
    }

    fn regroup_ranged(&mut self) -> Option<Plan> {
        if self.remaining_mobile_counters != 0 || self.has_ranged_attackers() {
            return None;
        }
        let guns: Vec<_> = self
            .guards
            .iter()
            .copied()
            .filter(|&i| {
                let u = &self.b.units[i];
                ranged_unit(u) && !u.can_move_and_attack() && u.speed > 0
            })
            .collect();
        if guns.len() < 2 || self.threats.is_empty() {
            return None;
        }
        let anchor = guns.iter().copied().min_by_key(|&i| {
            (
                self.threats
                    .iter()
                    .map(|&t| {
                        (self.b.units[i].distance_to(&self.b.units[t]) - self.b.units[i].distance)
                            .max(0)
                    })
                    .min()
                    .unwrap_or(i32::MAX),
                i,
            )
        })?;
        let lead = &self.b.units[anchor];
        let enemy_range = self
            .threats
            .iter()
            .map(|&t| self.b.units[t].range())
            .max()?;
        let mut best = None;
        for i in guns {
            let gun = &self.b.units[i];
            if i == anchor
                || !self.needs_firing_position(i)
                || self.local_containment(i, gun.cell())
            {
                continue;
            }
            let radius = (gun.distance.min(lead.distance) - enemy_range).min(4);
            if radius < 1 || gun.distance_to(lead) <= radius {
                continue;
            }
            let current = self.danger(i, gun.cell());
            let field = Field::new(self.map, gun.cell(), gun.heavy, 64, |p| self.danger(i, p));
            for x in (lead.cell()[0] - radius).max(1)..=(lead.cell()[0] + radius).min(126) {
                for y in (lead.cell()[1] - radius).max(1)..=(lead.cell()[1] + radius).min(126) {
                    let p = [x, y];
                    if !Battle::free(self.map, p) {
                        continue;
                    }
                    let Some(route) = field.route(p) else {
                        continue;
                    };
                    let mut loss = 0;
                    let mut stop = None;
                    for start in (1..route.len()).step_by(gun.speed as usize) {
                        let end = (start + gun.speed as usize - 1).min(route.len() - 1);
                        let Some(k) = (start..=end)
                            .rev()
                            .find(|&k| Battle::free(self.map, route[k]))
                        else {
                            loss = gun.hp;
                            break;
                        };
                        let risk = self.danger(i, route[k]);
                        if risk > current || risk >= gun.hp - loss || self.abandons_hq(i, route[k])
                        {
                            loss = gun.hp;
                            break;
                        }
                        loss += risk;
                        stop.get_or_insert(k);
                    }
                    let Some(stop) = stop else {
                        continue;
                    };
                    let end = route[stop];
                    let gain = gun.distance_to(lead) - cheb(end, lead.cell());
                    if loss >= gun.hp || gain <= 0 {
                        continue;
                    }
                    let score =
                        i64::from(gain) * 100 - route.len() as i64 * 4 - i64::from(loss) * 80;
                    if best.as_ref().is_none_or(|(v, _, _)| score > *v) {
                        best = Some((score, i, route[..=stop].to_vec()));
                    }
                }
            }
        }
        best.map(|(_, i, route)| Plan::Move(i, route))
    }

    fn ranged_pressure_percent(&self, i: usize) -> i64 {
        if !ranged_unit(&self.b.units[i]) || self.b.units[i].can_move_and_attack() {
            return 100;
        }
        if self.remaining_mobile_counters == 0 {
            500
        } else {
            100 + 300 / (self.remaining_mobile_counters as i64 + 1)
        }
    }

    fn safe_ranged_approach(&self, i: usize, p: [i32; 2]) -> bool {
        let gun = &self.b.units[i];
        // Reaching the front is a separate decision from holding a firing
        // position. A healthy rear gun need not win an unsupported future
        // duel while it remains beyond every enemy's next move and shot.
        if !ranged_unit(gun)
            || gun.can_move_and_attack()
            || gun.hp * 3 <= gun.hp_max
            || self.threats.is_empty()
        {
            return false;
        }
        let mut hostile = false;
        for &t in &self.own {
            let enemy = &self.b.units[t];
            if enemy.attack <= 0 {
                continue;
            }
            let gap = cheb(p, enemy.cell());
            if gap <= gun.distance {
                return false;
            }
            if gap <= enemy.range() + enemy.speed.max(0)
                && !(enemy.can_move_and_attack()
                    && enemy.range() < gun.distance
                    && gun.damage_to(enemy) >= enemy.hp
                    && !self.charge_can_hit(t, i, p, None))
            {
                return false;
            }
            hostile = true;
        }
        // Only the territorial objective uses this permission. Its positive
        // coverage gain prevents sideways steps toward an unsafe firing goal.
        hostile
    }

    fn defensive_hit_value(&self, t: usize, damage: i32) -> i64 {
        let urgency = self.building_priority(t);
        let weight = if urgency >= 8_000 {
            1 + (urgency / 12_000).min(3)
        } else if urgency > 0 {
            2
        } else {
            1
        };
        hit_value(&self.b.units[t], damage) * weight
    }

    fn needs_firing_position(&self, i: usize) -> bool {
        let gun = &self.b.units[i];
        if !ranged_unit(gun) || gun.can_move_and_attack() || gun.speed <= 0 {
            return false;
        }
        let mut can_fire = false;
        let mut covered = 0;
        let mut uncovered = 0;
        for &t in &self.own {
            let target = &self.b.units[t];
            if gun.damage_to(target) <= 0 {
                continue;
            }
            let urgency = self.building_priority(t);
            if gun.distance_to(target) <= gun.distance {
                can_fire = true;
                covered = covered.max(urgency);
            } else if target.attack > 0 {
                uncovered = uncovered.max(urgency);
            }
        }
        !can_fire || uncovered > covered
    }

    /// Gain a firing sector without accepting immediate fire. Verify the
    /// best positions with the same volleys and collision map as a real turn.
    fn prepare_crossfire(&mut self) -> Option<Plan> {
        if self.guards.len() < 2 || self.threats.len() < 2 {
            return None;
        }
        let mut candidates = Vec::new();
        for i in self.guards.clone() {
            let gun = &self.b.units[i];
            if !ranged_unit(gun) || gun.can_move_and_attack() || gun.speed <= 0 {
                continue;
            }
            let targets: Vec<_> = self
                .threats
                .iter()
                .copied()
                .filter(|&t| {
                    let enemy = &self.b.units[t];
                    line_infantry(enemy)
                        && enemy.attack > 0
                        && enemy.range() < gun.distance
                        && gun.distance_to(enemy) > gun.distance
                        && gun.distance_to(enemy) <= gun.distance + gun.speed
                })
                .collect();
            if targets.len() < 2 {
                continue;
            }
            let speed = gun.speed.min(64);
            let field = Field::new(self.map, gun.cell(), gun.heavy, speed as usize, |_| 0);
            let [x, y] = gun.cell();
            for xx in (x - speed).max(1)..=(x + speed).min(126) {
                for yy in (y - speed).max(1)..=(y + speed).min(126) {
                    let p = [xx, yy];
                    let steps = field.steps[idx(xx, yy)];
                    if steps == 0 || steps > speed as usize || !Battle::free(self.map, p) {
                        continue;
                    }
                    let covered: Vec<_> = targets
                        .iter()
                        .copied()
                        .filter(|&t| cheb(p, self.b.units[t].cell()) <= gun.distance)
                        .collect();
                    if covered.len() < 2 || self.danger(i, p) != 0 || self.abandons_hq(i, p) {
                        continue;
                    }
                    let order = (Reverse(covered.len()), steps, i, p);
                    let Some(route) = field.route(p) else {
                        continue;
                    };
                    candidates.push((order, Plan::Move(i, route), covered));
                }
            }
        }
        candidates.sort_unstable_by_key(|(order, _, _)| *order);
        candidates
            .into_iter()
            .take(4)
            .find_map(|((_, _, i, _), plan, covered)| {
                let (after, map) = self.projected_plan(&plan, None);
                let future = Planner::new(&after, &map, after.own());
                future
                    .attack_options(true)
                    .into_iter()
                    .any(|shot| {
                        shot.actor != i
                            && covered.contains(&shot.target)
                            && shot.risk < after.units[shot.actor].hp
                            && shot.damage >= after.units[shot.target].hp
                            && future.can_join_volley(i, shot.target)
                    })
                    .then_some(plan)
            })
    }

    fn ranged_front(&mut self) -> Option<(Plan, i64)> {
        if !self.guards.iter().any(|&i| self.needs_firing_position(i)) {
            return None;
        }
        let plan = self.territory_for(true).or_else(|| self.advance(true))?;
        let Plan::Move(i, route) = &plan else {
            return None;
        };
        let gun = &self.b.units[*i];
        let end = *route.last()?;
        // Discount the gun's real volley by the remaining approach. Giving
        // every spatial order a fixed bonus can starve this investment forever.
        let value = self
            .own
            .iter()
            .map(|&t| {
                let enemy = &self.b.units[t];
                let gap = (cheb(end, enemy.cell()) - gun.distance).max(0);
                let turns = (gap + gun.speed.max(1) - 1) / gun.speed.max(1);
                self.defensive_hit_value(t, gun.damage_to(enemy)) * 4 / i64::from(turns + 4)
            })
            .max()
            .unwrap_or(0);
        let available_shot = self
            .own
            .iter()
            .filter(|&&t| gun.distance_to(&self.b.units[t]) <= gun.distance)
            .map(|&t| self.defensive_hit_value(t, gun.damage_to(&self.b.units[t])))
            .max()
            .unwrap_or(0);
        let investment = (value - available_shot).max(0) * self.ranged_pressure_percent(*i) / 100;
        Some((plan, investment))
    }

    fn vulnerable_walls(&self) -> &[usize] {
        self.breach_walls.get_or_init(|| {
            if self.charges.is_empty() {
                return vec![];
            }
            let reach = self
                .charges
                .keys()
                .map(|&t| self.b.units[t].range())
                .max()
                .unwrap_or(0);
            self.b
                .units
                .iter()
                .enumerate()
                .filter_map(|(i, wall)| {
                    if wall.kind != "building"
                        || wall.hp <= 0
                        || wall.damaged
                        || !self.guards.iter().any(|&j| {
                            let gun = &self.b.units[j];
                            ranged_unit(gun) && gun.distance_to(wall) <= reach + gun.speed.max(0)
                        })
                    {
                        return None;
                    }
                    let mut direct = 0;
                    let mut charge = 0;
                    for &t in &self.own {
                        let enemy = &self.b.units[t];
                        if enemy.distance_to(wall) <= enemy.distance {
                            direct += enemy.damage_to(wall);
                        } else if enemy.can_move_and_attack()
                            && enemy.distance_to(wall) <= enemy.range()
                        {
                            let [w, h] = wall.size();
                            let [x, y] = wall.cell();
                            if self.charges.get(&t).is_some_and(|f| {
                                (x - w / 2 - 1..=x - w / 2 + w).any(|xx| {
                                    (y - h / 2 - 1..=y - h / 2 + h).any(|yy| {
                                        inside(xx, yy)
                                            && Battle::free(self.map, [xx, yy])
                                            && i32::from(f[idx(xx, yy)]) <= enemy.speed
                                    })
                                })
                            }) {
                                charge = charge.max(enemy.damage_to(wall));
                            }
                        }
                    }
                    (direct + charge >= wall.hp).then_some(i)
                })
                .collect()
        })
    }

    fn breach_risk(&self, i: usize, p: [i32; 2]) -> i32 {
        let gun = &self.b.units[i];
        if !ranged_unit(gun) || self.charges.is_empty() {
            return 0;
        }
        let mut victim = gun.clone();
        victim.x = p[0] as f64;
        victim.y = p[1] as f64;
        let direct: i32 = self
            .own
            .iter()
            .map(|&t| {
                let enemy = &self.b.units[t];
                if enemy.distance_to(&victim) <= enemy.distance {
                    enemy.damage_to(&victim)
                } else {
                    0
                }
            })
            .sum();
        let mut charge = 0;
        for &wall in self.vulnerable_walls() {
            for &t in self.charges.keys() {
                let enemy = &self.b.units[t];
                if cheb(p, enemy.cell()) > enemy.range()
                    || enemy.distance_to(&victim) <= enemy.distance
                    || enemy.damage_to(gun) <= charge
                {
                    continue;
                }
                let key = (wall, t, i);
                let mut fields = self.breach_fields.borrow_mut();
                if !fields.contains_key(&key) && fields.len() >= 64 {
                    fields.retain(|&(_, _, guard), _| guard == i);
                    if fields.len() >= 64 {
                        fields.pop_first();
                    }
                }
                let field = fields.entry(key).or_insert_with(|| {
                    let mut map = self.map.to_vec();
                    clear_body(&mut map, &self.b.units[wall]);
                    clear_body(&mut map, gun);
                    charge_field(&map, enemy)
                });
                let reachable = WAVE.iter().any(|&(dx, dy)| {
                    let q = [p[0] + dx, p[1] + dy];
                    inside(q[0], q[1])
                        && i32::from(field[idx(q[0], q[1])]) <= enemy.speed
                        && (Battle::free(self.map, q)
                            || q == enemy.cell()
                            || q == gun.cell()
                            || self.map[idx(q[0], q[1])].id() == self.b.units[wall].id)
                });
                if reachable {
                    charge = charge.max(enemy.damage_to(gun));
                }
            }
        }
        direct + charge
    }

    /// Ranged counters can contain an approaching line without sending the
    /// whole garrison into an encirclement based on raw unit counts.
    fn local_containment(&self, i: usize, p: [i32; 2]) -> bool {
        let gun = &self.b.units[i];
        if !ranged_unit(gun)
            || gun.can_move_and_attack()
            || self.losing_interception(i, p)
            || self.incoming(i, p, None).max(self.breach_risk(i, p)) >= gun.hp
        {
            return false;
        }
        let nearest = self
            .threats
            .iter()
            .map(|&t| cheb(p, self.b.units[t].cell()))
            .min()
            .unwrap_or(i32::MAX);
        let mut counters = 0;
        let mut screened_from_mobile_counters = None;
        for &t in &self.threats {
            let enemy = &self.b.units[t];
            let gap = cheb(p, enemy.cell());
            if gap > gun.distance + enemy.speed.max(0) * 2 && gap > nearest + 2 {
                continue;
            }
            if enemy.can_move_and_attack() {
                if gap <= enemy.range() && !self.screen_stops(i, p, t) {
                    return false;
                }
                if enemy.range() < gun.distance
                    && gap > enemy.range()
                    && gun.damage_to(enemy) >= enemy.hp
                {
                    counters += 1;
                }
                continue;
            }
            if enemy.range() >= gun.distance {
                return false;
            }
            // Space outside our firing range does not buy free shots: the
            // approaching enemy spends those moves before we can shoot.
            let turns = ((gap.min(gun.distance) - enemy.range()).max(1) + enemy.speed.max(1) - 1)
                / enemy.speed.max(1);
            let can_kite = gun.hp * 3 > gun.hp_max
                && gun.speed > enemy.speed
                && gap > enemy.range() + enemy.speed.max(0)
                && gun.distance > enemy.range() + enemy.speed.max(0);
            // An outranging gun can finish an infantry approach after a
            // survivable hit. Nearby allies allow a second such volley,
            // but their hypothetical damage is not added.
            let damage = gun.damage_to(enemy).max(0);
            let (cover, volley) = self.ranged_cover(i, p, t);
            let intercepted = damage.saturating_mul(turns).saturating_add(cover);
            let remaining = enemy.hp.saturating_sub(intercepted);
            let support = self.guards.iter().any(|&j| {
                j != i && self.b.units[j].attack > 0 && cheb(p, self.b.units[j].cell()) <= 4
            });
            let combined = damage.saturating_add(volley);
            let extra = if combined > 0 {
                (remaining.max(0) + combined - 1) / combined
            } else {
                i32::MAX
            };
            let safe_finish = gun.distance > enemy.range()
                && extra <= 1 + i32::from(support)
                && self
                    .incoming(i, p, None)
                    .saturating_add(enemy.damage_to(gun).saturating_mul(extra))
                    < gun.hp
                && *screened_from_mobile_counters.get_or_insert_with(|| {
                    self.charges.keys().all(|&counter| {
                        let mobile = &self.b.units[counter];
                        cheb(p, mobile.cell()) > mobile.range() + mobile.speed.max(0)
                            || self.screen_stops(i, p, counter)
                    })
                });
            if intercepted < enemy.hp && !can_kite && !safe_finish {
                return false;
            }
            counters += 1;
        }
        counters > 0
    }

    fn near_own_gun(&self, p: [i32; 2]) -> bool {
        self.guards
            .iter()
            .any(|&i| ranged_unit(&self.b.units[i]) && cheb(p, self.b.units[i].cell()) <= 4)
    }

    fn leaves_gun_support(&self, i: usize, p: [i32; 2]) -> bool {
        self.b.units[i].can_move_and_attack()
            && self.has_ranged_guards()
            && !self.has_ranged_attackers()
            && !self
                .own
                .iter()
                .any(|&t| self.b.units[t].can_move_and_attack())
            && !self.headquarters_threatened()
            && !self.near_own_gun(p)
    }

    fn screen_reserves(&self) -> BTreeSet<usize> {
        if !self.has_ranged_guards()
            || !self
                .own
                .iter()
                .any(|&t| self.b.units[t].can_move_and_attack())
        {
            return BTreeSet::new();
        }
        let mut hunters: Vec<_> = self
            .guards
            .iter()
            .copied()
            .filter(|&i| self.b.units[i].can_move_and_attack())
            .collect();
        hunters.sort_by_key(|&i| {
            (
                self.guards
                    .iter()
                    .filter(|&&j| ranged_unit(&self.b.units[j]))
                    .map(|&j| self.b.units[i].distance_to(&self.b.units[j]))
                    .min()
                    .unwrap_or(i32::MAX),
                i,
            )
        });
        let keep = hunters
            .len()
            .saturating_sub(1)
            .min(if hunters.len() >= 8 { 3 } else { 2 });
        hunters.into_iter().take(keep).collect()
    }

    fn reinforce_guns(&mut self) -> Option<Plan> {
        let mut best = None;
        let mut fields = BTreeMap::new();
        let held = self.screen_reserves();
        let hunters_needed_at_front = self.has_ranged_attackers()
            || self
                .own
                .iter()
                .any(|&t| self.b.units[t].can_move_and_attack())
            || self.headquarters_threatened();
        let mobile: Vec<_> = self
            .guards
            .iter()
            .copied()
            .filter(|&i| {
                let u = &self.b.units[i];
                u.speed > 0 && u.attack > 0 && !ranged_unit(u)
            })
            .collect();
        let guns: Vec<_> = self
            .guards
            .iter()
            .copied()
            .filter(|&i| {
                let gun = &self.b.units[i];
                ranged_unit(gun)
                    && self.threats.iter().any(|&t| {
                        let enemy = &self.b.units[t];
                        enemy.distance_to(gun) <= gun.distance + enemy.speed * 2
                    })
            })
            .collect();
        for &gun_index in &guns {
            let gun = &self.b.units[gun_index];
            let Some(enemy) = self
                .threats
                .iter()
                .map(|&t| &self.b.units[t])
                .filter(|u| u.distance_to(gun) <= gun.distance + u.speed * 2)
                .min_by_key(|u| u.distance_to(gun))
            else {
                continue;
            };
            // Each supporter belongs to its nearest active gun. Otherwise
            // two distant guns can keep calling the same squad back and forth.
            let mut friends: Vec<_> = mobile
                .iter()
                .copied()
                .filter(|&i| {
                    guns.iter()
                        .copied()
                        .min_by_key(|&j| (self.b.units[i].distance_to(&self.b.units[j]), j))
                        == Some(gun_index)
                })
                .collect();
            friends.sort_by_key(|&i| {
                (
                    !self.b.units[i].can_move_and_attack(),
                    self.b.units[i].distance_to(gun),
                    i,
                )
            });
            let needed = friends
                .iter()
                .filter(|&&i| self.b.units[i].can_move_and_attack())
                .count()
                .clamp(1, 3);
            for &i in friends.iter().take(needed) {
                let guard = &self.b.units[i];
                let escort_radius = if self.remaining_mobile_counters == 0
                    && !self.has_ranged_attackers()
                    && !self.own.iter().any(|&t| {
                        self.b.units[t].attack > 0
                            && gun.distance_to(&self.b.units[t]) <= gun.distance
                    }) {
                    3
                } else {
                    4
                };
                if guard.distance_to(gun) <= escort_radius
                    || guard.can_move_and_attack() && hunters_needed_at_front && !held.contains(&i)
                {
                    continue;
                }
                let field = fields.entry(i).or_insert_with(|| {
                    Field::new(self.map, guard.cell(), guard.heavy, 64, |p| {
                        self.danger(i, p)
                    })
                });
                for x in gun.cell()[0] - 3..=gun.cell()[0] + 3 {
                    for y in gun.cell()[1] - 3..=gun.cell()[1] + 3 {
                        let p = [x, y];
                        if !inside(x, y) || !Battle::free(self.map, p) {
                            continue;
                        }
                        let Some(route) = field.route(p) else {
                            continue;
                        };
                        if route.len() < 2 {
                            continue;
                        }
                        let Some(end_index) = (1..=(guard.speed as usize).min(route.len() - 1))
                            .rev()
                            .find(|&k| Battle::free(self.map, route[k]))
                        else {
                            continue;
                        };
                        let end = route[end_index];
                        let risk = self.danger(i, end);
                        if risk >= guard.hp
                            || self.abandons_hq(i, end)
                            || self.abandons_screen(i, end)
                            || cheb(end, gun.cell()) >= guard.distance_to(gun)
                        {
                            continue;
                        }
                        let front = cheb(p, enemy.cell()) <= gun.distance_to(enemy);
                        let value =
                            i64::from((guard.distance_to(gun) - cheb(end, gun.cell())) * 100)
                                + i64::from(front) * 100
                                - i64::from(risk) * 80
                                - route.len() as i64 * 4
                                + if guard.can_move_and_attack() { 80 } else { 0 };
                        if value > 0 && best.as_ref().is_none_or(|(score, _, _)| value > *score) {
                            best = Some((value, i, route[..=end_index].to_vec()));
                        }
                    }
                }
            }
        }
        let (_, i, route) = best?;
        Some(Plan::Move(i, route))
    }
}
