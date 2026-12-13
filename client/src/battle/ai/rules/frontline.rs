// A tank contests the tiles from which a raider can continue toward a
// building. Guns and assassins contribute only where they can return fire.
fn supports_frontline(u: &Unit) -> bool {
    u.can_move_and_attack() || ranged_unit(u) && !holds_position_against_charges(u)
}

struct FrontContact {
    cell: [i32; 2],
    enemy: [i32; 2],
    support: Vec<usize>,
    weight: i64,
}

impl Planner<'_> {
    fn frontline_exchange(
        &self,
        i: usize,
        t: usize,
        p: [i32; 2],
        damage: i32,
        before_shot: i32,
        reply: i32,
    ) -> bool {
        let guard = &self.b.units[i];
        let enemy = &self.b.units[t];
        if damage <= 0 || !holds_position_against_charges(guard) {
            return false;
        }
        let loss = before_shot.saturating_add(reply);
        if loss >= guard.hp {
            return false;
        }
        if hit_value(enemy, damage) > hit_value(guard, loss) {
            return true;
        }
        if damage >= enemy.hp || damage.saturating_mul(2) < enemy.hp {
            return false;
        }
        // If the enemy spends its turn moving out of crossfire, the second
        // volley may disappear, but the tank keeps the contested position.
        let finish_loss = loss.saturating_add(self.incoming(i, p, Some(t)));
        finish_loss < guard.hp && hit_value(enemy, enemy.hp) > hit_value(guard, finish_loss)
    }

    fn frontline_counterfire(&self, guard: usize, shots: &[Shot]) -> Option<Plan> {
        let unit = &self.b.units[guard];
        shots
            .iter()
            .filter(|s| {
                s.actor == guard
                    && self.target_can_hit(s.target, guard)
                    && self
                        .shooters(guard, s.target)
                        .iter()
                        .any(|&j| supports_frontline(&self.b.units[j]))
                    && self.frontline_exchange(guard, s.target, unit.cell(), s.damage, 0, s.risk)
            })
            .max_by_key(|s| (s.rank, -s.risk))
            .map(Shot::plan)
    }

    fn frontline_contacts(&self, buildings: &[&Unit], support: &[usize]) -> Vec<FrontContact> {
        let mut charge_fields = BTreeMap::new();
        let mut contacts = Vec::new();
        for &t in &self.threats {
            let enemy = &self.b.units[t];
            let Some(building) = buildings
                .iter()
                .copied()
                .min_by_key(|b| enemy.distance_to(b))
            else {
                continue;
            };
            let gap = enemy.distance_to(building);
            if enemy.attack <= 0 || gap > enemy.range() + enemy.speed + 3 {
                continue;
            }
            let walking_field;
            let enemy_field = if let Some(field) = self.charges.get(&t) {
                field
            } else {
                walking_field = charge_field(self.map, enemy);
                &walking_field
            };
            let [ex, ey] = enemy.cell();
            let speed = enemy.speed.clamp(0, 64);
            let interest = 80 + self.building_priority(t) / 400;
            for x in (ex - speed).max(1)..=(ex + speed).min(126) {
                for y in (ey - speed).max(1)..=(ey + speed).min(126) {
                    let q = [x, y];
                    if i32::from(enemy_field[idx(x, y)]) > speed
                        || q != enemy.cell() && !Battle::free(self.map, q)
                        || building.distance_from(q) > gap
                    {
                        continue;
                    }
                    let covered_by: Vec<_> = support
                        .iter()
                        .copied()
                        .filter(|&j| {
                            let ally = &self.b.units[j];
                            if ally.damage_to(enemy) <= 0 || cheb(ally.cell(), q) > ally.range() {
                                return false;
                            }
                            let charge = if ally.can_move_and_attack() {
                                Some(
                                    charge_fields
                                        .entry(j)
                                        .or_insert_with(|| charge_field(self.map, ally))
                                        .as_slice(),
                                )
                            } else {
                                None
                            };
                            controls(ally, ally.cell(), q, charge, self.map)
                        })
                        .collect();
                    if !covered_by.is_empty() {
                        contacts.push(FrontContact {
                            cell: q,
                            enemy: enemy.cell(),
                            support: covered_by,
                            weight: if q == enemy.cell() {
                                interest * 4
                            } else {
                                interest
                            },
                        });
                    }
                }
            }
        }
        contacts
    }

    fn frontline_plan(&mut self) -> Option<Plan> {
        let buildings: Vec<_> = self
            .b
            .units
            .iter()
            .filter(|u| defensible_building(u))
            .collect();
        let (tanks, support): (Vec<_>, Vec<_>) = self
            .guards
            .iter()
            .copied()
            .filter(|&i| self.b.units[i].attack > 0)
            .partition(|&i| holds_position_against_charges(&self.b.units[i]));
        if buildings.is_empty() || support.is_empty() || tanks.is_empty() {
            return None;
        }
        let contacts = self.frontline_contacts(&buildings, &support);

        let mut best = None;
        for i in tanks {
            let guard = &self.b.units[i];
            if guard.speed <= 0 {
                continue;
            }
            let speed = guard.speed.clamp(1, 64) as usize;
            let limit = (speed * 2).min(64);
            let nearby: Vec<_> = contacts
                .iter()
                .filter(|c| cheb(guard.cell(), c.cell) <= guard.distance + limit as i32)
                .collect();
            if nearby.is_empty() {
                continue;
            }
            // Score all approaches together, so one tank does not alternate
            // between two sectors that can each be improved in isolation.
            let stance = |p| {
                nearby
                    .iter()
                    .filter(|c| {
                        cheb(p, c.cell) <= guard.distance
                            && c.support.iter().any(|&j| {
                                let ally = &self.b.units[j];
                                cheb(p, c.enemy) < cheb(ally.cell(), c.enemy)
                                    && cheb(p, ally.cell()) <= ally.range()
                            })
                    })
                    .map(|c| c.weight)
                    .sum::<i64>()
            };
            let old_stance = stance(guard.cell());
            let field = Field::new(self.map, guard.cell(), guard.heavy, limit, |_| 0);
            let [gx, gy] = guard.cell();
            let radius = limit as i32;
            for x in (gx - radius).max(1)..=(gx + radius).min(126) {
                for y in (gy - radius).max(1)..=(gy + radius).min(126) {
                    let p = [x, y];
                    let steps = field.steps[idx(x, y)];
                    if steps == 0 || steps > limit || !Battle::free(self.map, p) {
                        continue;
                    }
                    let gain = stance(p) - old_stance;
                    if gain <= 0 || self.abandons_hq(i, p) || self.abandons_screen(i, p) {
                        continue;
                    }
                    let risk = self.danger(i, p);
                    if risk > 0 && !self.covered_frontline_entry(i, p, risk) {
                        continue;
                    }
                    let score = gain - steps as i64 * 20 - i64::from(risk) * 60;
                    if score <= 0 || best.as_ref().is_some_and(|(v, _, _)| score <= *v) {
                        continue;
                    }
                    let Some(mut route) = field.route(p) else {
                        continue;
                    };
                    if steps > speed {
                        let Some(stop) = (steps - speed..=speed).rev().find(|&k| {
                            let end = route[k];
                            Battle::free(self.map, end)
                                && stance(end) >= old_stance
                                && self.danger(i, end) == 0
                                && !self.abandons_hq(i, end)
                                && !self.abandons_screen(i, end)
                        }) else {
                            continue;
                        };
                        route.truncate(stop + 1);
                    }
                    best = Some((score, i, route));
                }
            }
        }
        best.map(|(_, i, route)| Plan::Move(i, route))
    }

    fn covered_frontline_entry(&self, i: usize, p: [i32; 2], risk: i32) -> bool {
        let tank = &self.b.units[i];
        risk < tank.hp
            && self.threats.iter().copied().any(|t| {
                let enemy = &self.b.units[t];
                if enemy.attack <= 0 || cheb(p, enemy.cell()) > tank.distance {
                    return false;
                }
                let shooters = self.shooters(i, t);
                if !shooters
                    .iter()
                    .any(|&j| supports_frontline(&self.b.units[j]))
                {
                    return false;
                }
                let volley = tank.damage_to(enemy)
                    + shooters
                        .iter()
                        .map(|&j| self.b.units[j].damage_to(enemy))
                        .sum::<i32>();
                let killed = (volley >= enemy.hp).then_some(t);
                self.frontline_exchange(i, t, p, volley, risk, self.incoming(i, p, killed))
            })
    }
}
