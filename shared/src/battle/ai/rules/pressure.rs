// Pressure is a change in a positional objective, never a standing bonus for
// already having a target. With an unchanged enemy, sideways shuffling cannot
// repeatedly collect the same contact reward.
struct Pressure {
    terrain: Vec<CollisionCell>,
    cells: Vec<([i32; 2], i64, i64)>,
    has_building_approaches: bool,
    fields: BTreeMap<usize, Vec<u8>>,
    covered: Vec<usize>,
}

fn defensible_building(u: &Unit) -> bool {
    !u.own && u.kind == "building" && u.hp > 0 && !u.damaged && !matches!(u.id, 1026 | 1028)
}

impl Pressure {
    fn new(planner: &Planner<'_>) -> Self {
        // Friendly traffic must not move the strategic objective every turn.
        // Actual walking, charges and incoming fire still use the full map.
        let mut terrain = planner.map.to_vec();
        for &i in &planner.guards {
            clear_body(&mut terrain, &planner.b.units[i]);
        }
        let buildings: Vec<_> = planner
            .b
            .units
            .iter()
            .filter(|u| defensible_building(u))
            .collect();
        let mut weights = BTreeMap::<usize, (i64, i64)>::new();
        for &t in &planner.threats {
            let enemy = &planner.b.units[t];
            if enemy.attack <= 0 {
                continue;
            }
            let mut scout = enemy.clone();
            scout.speed = (enemy.speed + 2).clamp(2, 10);
            let reach = charge_field(&terrain, &scout);
            let [ex, ey] = enemy.cell();
            let threatened: Vec<_> = buildings
                .iter()
                .copied()
                .filter(|b| enemy.distance_to(b) <= enemy.range() + scout.speed + 3)
                .collect();
            for x in (ex - scout.speed).max(1)..=(ex + scout.speed).min(126) {
                for y in (ey - scout.speed).max(1)..=(ey + scout.speed).min(126) {
                    let q = [x, y];
                    let k = idx(x, y);
                    if i32::from(reach[k]) > scout.speed
                        || !(Battle::free(&terrain, q) || q == enemy.cell())
                    {
                        continue;
                    }
                    let weight = 4 + (scout.speed - cheb(q, enemy.cell())).max(0);
                    // Weight every reachable side of a building. A raider can
                    // skirt its footprint and shoot from a different bearing.
                    let protection = threatened
                        .iter()
                        .map(|b| {
                            let gap = (b.distance_from(q) - enemy.range()).max(0);
                            (4 - gap).max(0) * if b.id == 1000 { 16 } else { 8 }
                        })
                        .max()
                        .unwrap_or(0);
                    let entry = weights.entry(k).or_default();
                    entry.0 += i64::from(weight);
                    entry.1 = entry.1.max(i64::from(protection));
                }
            }
        }
        let cells: Vec<_> = weights
            .into_iter()
            .map(|(k, (w, extra))| ([k as i32 / GRID, k as i32 % GRID], w, extra))
            .collect();
        let has_building_approaches = cells.iter().any(|&(_, _, weight)| weight > 0);
        let allies: Vec<_> = planner
            .guards
            .iter()
            .chain(&planner.turrets)
            .copied()
            .filter(|&i| planner.b.units[i].attack > 0)
            .collect();
        let fields: BTreeMap<_, _> = allies
            .iter()
            .copied()
            .filter(|&i| planner.b.units[i].can_move_and_attack())
            .map(|i| (i, charge_field(&terrain, &planner.b.units[i])))
            .collect();
        let covered = cells
            .iter()
            .map(|&(q, _, _)| {
                allies
                    .iter()
                    .filter(|&&i| {
                        let u = &planner.b.units[i];
                        controls(u, u.cell(), q, fields.get(&i).map(Vec::as_slice), &terrain)
                    })
                    .count()
            })
            .collect();
        Self {
            terrain,
            cells,
            has_building_approaches,
            fields,
            covered,
        }
    }

    fn stance(&self, planner: &Planner<'_>, i: usize, p: [i32; 2], charge: Option<&[u8]>) -> i64 {
        let unit = &planner.b.units[i];
        let mut approach = 0;
        let mut contacts = Vec::new();
        for &t in &planner.threats {
            let enemy = &planner.b.units[t];
            if enemy.attack <= 0 {
                continue;
            }
            let damage = unit.damage_to(enemy);
            if damage <= 0 {
                continue;
            }
            let ideal = if unit.can_move_and_attack() {
                enemy.range() + 1
            } else {
                unit.distance
            };
            let gap = (cheb(p, enemy.cell()) - ideal).clamp(0, 24);
            let urgency = planner.building_priority(t);
            let importance = 1
                + (urgency / 8_000).min(6)
                + i64::from(ranged_unit(unit) && !unit.can_move_and_attack() && urgency > 0);
            approach = approach.max(i64::from((24 - gap) * 30 * damage.min(6)) * importance);
            if controls(unit, p, enemy.cell(), charge, &self.terrain) {
                contacts.push(hit_value(enemy, damage));
            }
        }
        contacts.sort_by_key(|v| Reverse(*v));
        // Only one raider can spend its activation escaping. Threatening a
        // second target leaves a shot available if the first one runs away.
        approach
            + contacts.first().copied().unwrap_or(0).min(2_000) / 3
            + contacts.get(1).copied().unwrap_or(0).min(1_200)
            + contacts.len().saturating_sub(2).min(2) as i64 * 120
    }
}

impl Planner<'_> {
    fn holds_base_line(&self) -> bool {
        let mut buildings = self
            .b
            .units
            .iter()
            .filter(|u| defensible_building(u))
            .peekable();
        buildings.peek().is_some()
            && self.has_superiority()
            && !buildings.any(|b| {
                self.threats.iter().any(|&t| {
                    let raider = &self.b.units[t];
                    raider.attack > 0
                        && raider.distance_to(b) <= raider.range() + 2 * raider.speed + 6
                })
            })
    }

    fn pressure_exposure(
        &self,
        i: usize,
        p: [i32; 2],
        current: i32,
        risk: i32,
        outmatched: bool,
        map: &[CollisionCell],
    ) -> bool {
        let u = &self.b.units[i];
        if self.abandons_screen(i, p) {
            return false;
        }
        if risk >= u.hp {
            return false;
        }
        if risk <= current {
            return true;
        }
        // A unit that already got to safety must not spend most of its health
        // walking back into the same volley. A small survivable exchange is OK.
        if risk * if outmatched { 3 } else { 2 } >= u.hp {
            return false;
        }
        let mut moved = u.clone();
        moved.x = p[0] as f64;
        moved.y = p[1] as f64;
        let charge = (u.can_move_and_attack()).then(|| charge_field(map, &moved));
        self.threats.iter().any(|&t| {
            let enemy = &self.b.units[t];
            controls(u, p, enemy.cell(), charge.as_deref(), map)
                && u.damage_to(enemy)
                    + self
                        .shooters(i, t)
                        .iter()
                        .map(|&j| self.b.units[j].damage_to(enemy))
                        .sum::<i32>()
                    >= risk
        })
    }

    fn territory(&mut self) -> Option<Plan> {
        self.territory_for(false)
    }

    fn territory_for(&mut self, ranged_only: bool) -> Option<Plan> {
        if self.threats.is_empty() || self.holds_base_line() {
            return None;
        }
        let superiority = self.has_superiority();
        let held = self.screen_reserves();
        let pressure = self
            .pressure
            .get_or_init(|| std::rc::Rc::new(Pressure::new(self)))
            .clone();
        let outmatched = self.outmatched();
        let mut best = None;
        for i in self.guards.clone() {
            let u = &self.b.units[i];
            if u.hp <= 0 || u.speed <= 0 || u.attack <= 0 {
                continue;
            }
            if ranged_only && !self.needs_firing_position(i) {
                continue;
            }
            let current = self.danger(i, u.cell());
            let field = Field::new(self.map, u.cell(), u.heavy, u.speed as usize, |_| 0);
            let old_charge = pressure.fields.get(&i).map(Vec::as_slice);
            let old_stance = pressure.stance(self, i, u.cell(), old_charge);
            let old: Vec<_> = pressure
                .cells
                .iter()
                .map(|&(q, _, _)| controls(u, u.cell(), q, old_charge, &pressure.terrain))
                .collect();
            let mut actual_map = self.map.to_vec();
            clear_body(&mut actual_map, u);
            for x in (u.cell()[0] - u.speed).max(1)..=(u.cell()[0] + u.speed).min(126) {
                for y in (u.cell()[1] - u.speed).max(1)..=(u.cell()[1] + u.speed).min(126) {
                    let p = [x, y];
                    let steps = field.steps[idx(x, y)];
                    if steps == 0 || steps > u.speed as usize || !Battle::free(self.map, p) {
                        continue;
                    }
                    let risk = self.danger(i, p);
                    if u.can_move_and_attack()
                        && !self.has_ranged_attackers()
                        && !self
                            .own
                            .iter()
                            .any(|&t| self.b.units[t].can_move_and_attack())
                        && risk >= current
                    {
                        let old = self
                            .threats
                            .iter()
                            .map(|&t| u.distance_to(&self.b.units[t]))
                            .min()
                            .unwrap_or(i32::MAX);
                        let new = self
                            .threats
                            .iter()
                            .map(|&t| cheb(p, self.b.units[t].cell()))
                            .min()
                            .unwrap_or(i32::MAX);
                        if new >= old {
                            continue;
                        }
                    }
                    if ((!superiority || ranged_unit(u) && !u.can_move_and_attack())
                        && !self.local_containment(i, p)
                        && !self.safe_ranged_approach(i, p))
                        || self.leaves_gun_support(i, p)
                        || held.contains(&i) && !self.near_own_gun(p)
                        || self.abandons_hq(i, p)
                        || !self.pressure_exposure(i, p, current, risk, outmatched, &actual_map)
                    {
                        continue;
                    }
                    let mut moved = u.clone();
                    moved.x = x as f64;
                    moved.y = y as f64;
                    let charge =
                        (u.can_move_and_attack()).then(|| charge_field(&pressure.terrain, &moved));
                    let (control, protection) = pressure.cells.iter().enumerate().fold(
                        (0, 0),
                        |(control, protection), (k, &(q, w, approach))| {
                            let others = pressure.covered[k] - usize::from(old[k]);
                            let weight = w * 4 / ((others + 1) * (others + 1)).min(4) as i64;
                            let change =
                                i64::from(controls(u, p, q, charge.as_deref(), &pressure.terrain))
                                    - i64::from(old[k]);
                            (
                                control + weight * change,
                                protection + if others == 0 { approach * change } else { 0 },
                            )
                        },
                    );
                    let gain = pressure.stance(self, i, p, charge.as_deref()) - old_stance;
                    if pressure.has_building_approaches
                        && (protection < 0 || protection == 0 && gain <= 0)
                    {
                        continue;
                    }
                    let gain = gain + control + protection * 4;
                    let score = gain.saturating_mul(self.ranged_pressure_percent(i)) / 100
                        - steps as i64 * 10
                        - i64::from(risk) * if outmatched { 80 } else { 35 };
                    if gain > 0
                        && score > 0
                        && best.as_ref().is_none_or(|(value, _, _)| score > *value)
                    {
                        best = Some((score, i, p));
                    }
                }
            }
        }
        let (_, i, p) = best?;
        let u = &self.b.units[i];
        let field = Field::new(self.map, u.cell(), u.heavy, u.speed as usize, |_| 0);
        Some(Plan::Move(i, field.route(p)?))
    }
}
