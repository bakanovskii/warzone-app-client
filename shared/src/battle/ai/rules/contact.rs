// Immediate threats and responses at the current positions, before the
// planner spends a turn advancing the line or looking for a distant target.
struct Withdrawal {
    guard: usize,
    route: Vec<[i32; 2]>,
    useful: bool,
    damage_reduced: i32,
    ranged_damage_reduced: i32,
    staged_escape: bool,
}

impl Planner<'_> {
    fn counter_landing_volley(&self, shots: &[Shot]) -> Option<Plan> {
        // Placement spends no battle energy. Each accepted move, attack or
        // skip spends one before invoking the defender, including after reload.
        if self.b.energy != 1 || self.own.len() < 3 || self.guards.len() < 2 || shots.is_empty() {
            return None;
        }
        let direct_fire = |t: usize, i: usize| {
            let raider = &self.b.units[t];
            let guard = &self.b.units[i];
            if raider.distance_to(guard) <= raider.distance {
                raider.damage_to(guard)
            } else {
                0
            }
        };
        let mut pressure = BTreeSet::new();
        let mut exposed = Vec::new();
        for &i in &self.guards {
            let shooters: Vec<_> = self
                .own
                .iter()
                .copied()
                .filter(|&t| direct_fire(t, i) > 0)
                .collect();
            let damage: i32 = shooters.iter().map(|&t| direct_fire(t, i)).sum();
            if shooters.len() >= 2 && damage >= self.b.units[i].hp {
                exposed.push((i, damage));
                pressure.extend(shooters);
            }
        }
        // Moving a single guard still leaves a lethal target for the landing
        // group. Compare local participants so distant reserves don't hide it.
        if exposed.len() < 2 {
            return None;
        }
        let local_guards = self
            .guards
            .iter()
            .filter(|&&i| {
                pressure
                    .iter()
                    .any(|&t| direct_fire(t, i) > 0 || self.can_join_volley(i, t))
            })
            .count();
        if pressure.len() <= local_guards {
            return None;
        }
        shots
            .iter()
            .filter(|shot| {
                shot.route.is_none()
                    && pressure.contains(&shot.target)
                    && shot.damage >= self.b.units[shot.target].hp
            })
            .max_by_key(|shot| {
                let saved: i64 = exposed
                    .iter()
                    .filter(|&&(i, damage)| {
                        damage - direct_fire(shot.target, i) < self.b.units[i].hp
                    })
                    .map(|&(i, _)| remaining_value(&self.b.units[i]))
                    .sum();
                let fire_removed: i32 = exposed
                    .iter()
                    .map(|&(i, _)| direct_fire(shot.target, i))
                    .sum();
                (saved, fire_removed, shot.rank)
            })
            .map(Shot::plan)
    }

    fn target_can_hit(&self, t: usize, i: usize) -> bool {
        let enemy = &self.b.units[t];
        let guard = &self.b.units[i];
        let distance = enemy.distance_to(guard);
        enemy.attack > 0
            && (distance <= enemy.distance
                || enemy.can_move_and_attack()
                    && distance <= enemy.range()
                    && self.charge_can_hit(t, i, guard.cell(), None))
    }

    fn outranging_fire(&self, i: usize, p: [i32; 2]) -> i32 {
        let guard = &self.b.units[i];
        self.own
            .iter()
            .map(|&t| &self.b.units[t])
            .filter(|enemy| {
                let distance = cheb(p, enemy.cell());
                !enemy.can_move_and_attack()
                    && (ranged_unit(enemy) || assault_armor(guard))
                    && enemy.distance > guard.distance
                    && distance <= enemy.distance
                    && (ranged_unit(guard) || distance > guard.range())
            })
            .map(|enemy| enemy.damage_to(guard))
            .sum()
    }

    fn closes_on_ranged_threat(&self, plan: &Plan) -> bool {
        let Plan::Move(i, route) = plan else {
            return false;
        };
        let guard = &self.b.units[*i];
        let end = *route.last().unwrap();
        self.own.iter().copied().any(|t| {
            let enemy = &self.b.units[t];
            !enemy.can_move_and_attack()
                && enemy.distance > guard.distance
                && guard.distance_to(enemy) > guard.distance
                && cheb(end, enemy.cell()) <= guard.distance
                && self.target_can_hit(t, *i)
        })
    }

    fn covering_guns(&self, t: usize) -> impl Iterator<Item = usize> + '_ {
        // A gun may be safe behind a screen and still be able to fire on the
        // unit threatening it. Use the same range check as volley execution.
        self.guards.iter().copied().filter(move |&g| {
            let gun = &self.b.units[g];
            ranged_unit(gun)
                && self.can_join_volley(g, t)
                && self.guards.iter().copied().any(|i| {
                    let guard = &self.b.units[i];
                    i != g && gun.distance_to(guard) <= gun.distance && self.target_can_hit(t, i)
                })
        })
    }

    fn local_counterfire(&self, shot: &Shot) -> bool {
        let target = &self.b.units[shot.target];
        if target.attack <= 0 || shot.route.is_some() && shot.risk >= self.b.units[shot.actor].hp {
            return false;
        }
        self.player_hits.iter().any(|&(t, i)| {
            t == shot.target && self.guards.contains(&i) && self.can_join_volley(i, t)
        }) || self.covering_guns(shot.target).any(|g| {
            let gun = &self.b.units[g];
            shot.damage >= target.hp || self.incoming(g, gun.cell(), None) < gun.hp
        })
    }

    // An outranged guard should start withdrawing when it can survive an
    // actual route out of the firing radius, even if that takes several moves.
    fn escape_unanswered_fire(&mut self, i: usize, incoming: i32) -> Option<Vec<[i32; 2]>> {
        let guard = &self.b.units[i];
        let speed = guard.speed.clamp(0, 64) as usize;
        if speed == 0 || incoming >= guard.hp {
            return None;
        }
        let moves = ((guard.hp - 1) / incoming.max(1) + 1).clamp(2, 4) as usize;
        let max_steps = speed * moves;
        let field = Field::new(self.map, guard.cell(), guard.heavy, max_steps, |_| 0);
        let ranged_fire = self.ranged_damage_at(guard, guard.cell());
        let mut best = None;
        let radius = max_steps as i32;
        let [x, y] = guard.cell();
        for xx in (x - radius).max(1)..=(x + radius).min(126) {
            'destination: for yy in (y - radius).max(1)..=(y + radius).min(126) {
                let safe = [xx, yy];
                let steps = field.steps[idx(xx, yy)];
                if steps <= speed
                    || steps > max_steps
                    || !Battle::free(self.map, safe)
                    || self.outranging_fire(i, safe) != 0
                    || self.ranged_damage_at(guard, safe) >= ranged_fire
                    || self.abandons_hq(i, safe)
                    || self.opens_charge_lane(i, safe)
                {
                    continue;
                }
                let Some(mut route) = field.route(safe) else {
                    continue;
                };
                let mut stop = 0;
                let mut first = None;
                let mut total_risk = self.danger(i, safe);
                for _ in 1..moves {
                    if steps - stop <= speed {
                        break;
                    }
                    let Some(next) = (stop + 1..=stop + speed).rev().find(|&k| {
                        let tile = route[k];
                        Battle::free(self.map, tile)
                            && !self.abandons_hq(i, tile)
                            && !self.abandons_screen(i, tile)
                            && !self.opens_charge_lane(i, tile)
                    }) else {
                        continue 'destination;
                    };
                    stop = next;
                    let risk = self.danger(i, route[stop]);
                    total_risk += risk;
                    if risk > incoming || total_risk >= guard.hp {
                        continue 'destination;
                    }
                    first.get_or_insert((stop, risk));
                }
                if steps - stop > speed || self.abandons_screen(i, safe) {
                    continue;
                }
                let Some((first, risk)) = first else { continue };
                let key = (risk, total_risk, steps, std::cmp::Reverse(first), safe);
                if best.as_ref().is_none_or(|(old, _)| key < *old) {
                    route.truncate(first + 1);
                    best = Some((key, route));
                }
            }
        }
        best.map(|(_, route)| route)
    }

    fn withdrawals(&mut self, shots: &[Shot], outmatched: bool) -> (Vec<Withdrawal>, bool) {
        let mut escapes = Vec::new();
        let exposed = self
            .guards
            .clone()
            .into_iter()
            .filter(|&i| {
                self.actionable_fire(i)
                    .max(self.breach_risk(i, self.b.units[i].cell()))
                    > 0
            })
            .count();
        let mass_regroup =
            exposed >= 2 && (!outmatched || shots.is_empty() || self.has_ranged_guards());
        for i in self.guards.clone() {
            let u = &self.b.units[i];
            let danger = self.danger(i, u.cell());
            let fire = self.actionable_fire(i).max(self.breach_risk(i, u.cell()));
            let needs_space = self.gun_needs_space(i);
            let outranged = self.outranging_fire(i, u.cell());
            let unanswered = u.speed > 0
                && !shots.iter().any(|s| {
                    s.actor == i
                        || s.risk < self.b.units[s.actor].hp && self.target_can_hit(s.target, i)
                });
            let free_fire = holds_position_against_charges(u)
                && unanswered
                && self.own.iter().any(|&t| {
                    let enemy = &self.b.units[t];
                    !enemy.can_move_and_attack()
                        && enemy.distance > u.distance
                        && enemy.distance_to(u) <= enemy.distance
                        && enemy.damage_to(u) > 0
                });
            if fire == 0 && !needs_space
                || !needs_space
                    && outranged == 0
                    && !unanswered
                    && !mass_regroup
                    && fire < u.hp
                    && u.hp * 3 > u.hp_max
            {
                continue;
            }
            let route = self.retreat(i, danger);
            let staged_escape = if route.is_none() && outranged > 0 {
                self.escape_unanswered_fire(i, danger)
            } else {
                None
            };
            let has_exit = staged_escape.is_some();
            if let Some(route) = route.or(staged_escape) {
                let end = *route.last().unwrap();
                let risk = self.danger(i, end);
                let ranged_damage_reduced = if free_fire {
                    self.ranged_damage_at(u, u.cell()) - self.ranged_damage_at(u, end)
                } else {
                    outranged - self.outranging_fire(i, end)
                };
                let useful = has_exit
                    || ranged_damage_reduced > 0
                    || unanswered && risk < danger
                    || needs_space && !self.gun_needs_space_at(i, end)
                    || self.escape_outlook(i, end)
                    || mass_regroup && risk == 0 && self.regroups_toward_fire(i, end);
                escapes.push(Withdrawal {
                    useful,
                    damage_reduced: danger - risk,
                    ranged_damage_reduced,
                    staged_escape: has_exit,
                    guard: i,
                    route,
                });
            }
        }
        (escapes, mass_regroup)
    }

    fn urgent_response(
        &self,
        escapes: &[Withdrawal],
        shots: &[Shot],
        mass_regroup: bool,
        outmatched: bool,
    ) -> Option<Plan> {
        // Rescue and a real counterattack outrank speculative zoning points.
        let urgent = escapes
            .iter()
            .filter(|w| {
                let i = w.guard;
                let guard = &self.b.units[i];
                let risk = self.incoming(i, *w.route.last().unwrap(), None);
                w.useful
                    && risk < guard.hp
                    && (w.ranged_damage_reduced > 0
                        || self.gun_needs_space(i)
                        || w.staged_escape
                        || (ranged_unit(guard)
                            || self.has_ranged_guards()
                            || !outmatched
                            || shots.is_empty())
                            && self.incoming(i, guard.cell(), None) >= guard.hp
                        || mass_regroup
                            && risk == 0
                            && self.incoming(i, guard.cell(), None).saturating_mul(3) >= guard.hp)
            })
            .max_by_key(|w| self.withdrawal_priority(w));
        let w = urgent?;
        Some(
            self.countershot_for_guard(w.guard, shots)
                .or_else(|| self.frontline_counterfire(w.guard, shots))
                .or_else(|| {
                    (w.ranged_damage_reduced > 0)
                        .then(|| self.sustained_armor_shot(w.guard, shots))
                        .flatten()
                })
                .unwrap_or_else(|| Plan::Move(w.guard, w.route.clone())),
        )
    }

    fn withdrawal_priority(&self, w: &Withdrawal) -> (bool, i64, i32, i32) {
        let guard = &self.b.units[w.guard];
        (
            self.incoming(w.guard, guard.cell(), None) >= guard.hp
                && self.incoming(w.guard, *w.route.last().unwrap(), None) < guard.hp,
            remaining_value(guard),
            w.ranged_damage_reduced,
            w.damage_reduced,
        )
    }

    fn sustained_armor_shot(&self, guard: usize, shots: &[Shot]) -> Option<Plan> {
        let unit = &self.b.units[guard];
        if !unit.heavy || !holds_position_against_charges(unit) {
            return None;
        }
        shots
            .iter()
            .filter(|s| {
                let target = &self.b.units[s.target];
                if s.actor != guard || !self.target_can_hit(s.target, guard) || s.risk >= unit.hp {
                    return false;
                }
                // The first shot is available now. Count the volleys before
                // finishing the target and one more from any surviving raiders.
                let volleys = (target.hp - 1) / s.damage;
                s.risk.saturating_mul(volleys).saturating_add(self.incoming(
                    guard,
                    unit.cell(),
                    Some(s.target),
                )) < unit.hp
            })
            .max_by_key(|s| (s.rank, -s.risk))
            .map(Shot::plan)
    }

    fn countershot_for_guard(&self, guard: usize, shots: &[Shot]) -> Option<Plan> {
        let unit = &self.b.units[guard];
        shots
            .iter()
            .filter(|s| {
                s.risk < self.b.units[s.actor].hp
                    && s.damage >= self.b.units[s.target].hp
                    && self.target_can_hit(s.target, guard)
                    && if s.route.is_none() {
                        self.incoming(guard, unit.cell(), Some(s.target)) < unit.hp
                    } else {
                        let (after, map) = self.projected_plan(&s.plan(), Some(s.damage));
                        let future = Planner::new(&after, &map, after.own());
                        future.incoming(guard, after.units[guard].cell(), None) < unit.hp
                    }
            })
            .max_by_key(|s| s.rank)
            .map(Shot::plan)
    }

    fn rescue_exposed_guard(&mut self, shots: &[Shot], outmatched: bool) -> Option<Plan> {
        let threatened: Vec<_> = self
            .guards
            .iter()
            .copied()
            .filter_map(|i| {
                let guard = &self.b.units[i];
                let danger = self.actionable_fire(i);
                (danger >= guard.hp).then_some((i, danger))
            })
            .collect();
        // Preserve a losing tank line's return volley when there is no
        // exposed backline to save and retreat would dismantle the defence.
        if outmatched
            && !self.has_ranged_guards()
            && threatened
                .iter()
                .all(|&(i, _)| holds_position_against_charges(&self.b.units[i]))
            && shots
                .iter()
                .any(|s| s.route.is_none() && self.b.units[s.target].attack > 0)
        {
            return None;
        }
        let mut best = None;
        for &(i, incoming) in &threatened {
            let guard = &self.b.units[i];
            if threatened.len() == 1
                && (self.charges.is_empty()
                    || !ranged_unit(guard)
                    || guard.can_move_and_attack()
                    || self.ranged_damage_at(guard, guard.cell()) >= guard.hp)
            {
                continue;
            }
            let Some(route) = self.retreat(i, incoming) else {
                continue;
            };
            let risk = self.danger(i, *route.last().unwrap());
            if risk < guard.hp {
                let key = (remaining_value(guard), incoming - risk);
                if best.as_ref().is_none_or(|(old, _, _)| key > *old) {
                    best = Some((key, i, route));
                }
            }
        }
        let (_, i, route) = best?;
        Some(
            self.countershot_for_guard(i, shots)
                .unwrap_or(Plan::Move(i, route)),
        )
    }
}
