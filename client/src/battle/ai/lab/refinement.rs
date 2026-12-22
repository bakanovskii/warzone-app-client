#[derive(Clone, Copy, PartialEq, Eq)]
enum LabChargeRisk {
    Trade,
    PreserveInterceptor,
    FinishArtillery,
    ExistingArtilleryTarget,
}

struct LabTacticalRefinement {
    format: u32,
    reply_targets: Vec<usize>,
    moved_guard: Option<usize>,
    bonus: f64,
    hunt_reply: bool,
    charge: Option<usize>,
    charge_risk: LabChargeRisk,
}

impl Planner<'_> {
    fn lab_hq_intercept(&self, format: u32) -> Option<Plan> {
        let hq = lab_headquarters(self.b)?;
        let targets: BTreeSet<_> = self
            .player_hits
            .iter()
            .filter(|&&(i, t)| {
                self.b.units[i].hp > 0 && self.b.units[t].id == 1000 && self.b.units[t].hp > 0
            })
            .map(|&(i, _)| i)
            .collect();
        // A single raider can only shoot or move. With several raiders an
        // interception timed against just one gun can arrive too late.
        let siege = match self.own.as_slice() {
            &[i] if format >= LAB_PROTECT_EXISTING_COUNTER => {
                let raider = &self.b.units[i];
                let damage = raider.damage_to(hq);
                (damage > 0 && raider.direct_fire_at(raider.distance_to(hq)))
                    .then(|| (i, ((hq.hp - 1) / damage + 1) as usize))
            }
            _ => None,
        };
        if targets.is_empty() && siege.is_none() {
            return None;
        }
        let mut best = None;
        for &i in &self.guards {
            let guard = &self.b.units[i];
            let origin = guard.cell();
            let speed = guard.speed.clamp(0, 32);
            if speed == 0 || guard.attack <= 0 {
                continue;
            }
            // Slow artillery has to start moving before the first shot.
            // Keep mobile guards available for existing counterattacks.
            let siege = siege.filter(|_| speed == 1 && !guard.can_move_and_attack());
            if targets.is_empty() && siege.is_none() {
                continue;
            }
            let turns = siege.map_or(3, |(_, deadline)| deadline - 1).min(32) as i32;
            let limit = (speed * turns).min(32);
            if limit == 0 {
                continue;
            }
            let field = Field::new(self.map, origin, guard.heavy, limit as usize, |_| 0);
            let current_risk = self.incoming(i, origin, None);
            let mut risks = BTreeMap::new();
            let new_shooter = siege.map(|(i, _)| i).filter(|i| !targets.contains(i));
            for t in targets.iter().copied().chain(new_shooter) {
                let deadline = siege.filter(|(i, _)| *i == t).map(|(_, deadline)| deadline);
                let attacker = &self.b.units[t];
                let damage = guard.damage_to(attacker);
                if guard.direct_fire_at(guard.distance_to(attacker)) || damage <= 0 {
                    continue;
                }
                if guard.can_move_and_attack()
                    && lab_reachable(self.map, &field, origin, speed)
                        .any(|p| guard.direct_fire_at(attacker.distance_from(p)))
                {
                    continue;
                }
                for destination in lab_reachable(self.map, &field, origin, limit)
                    .filter(|&p| guard.direct_fire_at(attacker.distance_from(p)))
                {
                    if deadline.is_some()
                        && *risks
                            .entry(destination)
                            .or_insert_with(|| self.incoming(i, destination, None))
                            >= guard.hp
                    {
                        continue;
                    }
                    let Some(mut route) = field.route(destination) else {
                        continue;
                    };
                    let steps = route.len() - 1;
                    route.truncate(speed as usize + 1);
                    let mut safe_end = None;
                    while route.len() > 1 {
                        let end = *route.last().unwrap();
                        if Battle::free(self.map, end) {
                            let incoming = *risks
                                .entry(end)
                                .or_insert_with(|| self.incoming(i, end, None));
                            if incoming < guard.hp && incoming <= current_risk.max(guard.hp / 3) {
                                safe_end = Some(incoming);
                                break;
                            }
                        }
                        route.pop();
                    }
                    let Some(incoming) = safe_end else {
                        continue;
                    };
                    // A charge can cover the last segment and fire in the same turn.
                    let remaining = steps - (route.len() - 1);
                    let attacks_in = 1
                        + remaining.div_ceil(speed as usize)
                        + usize::from(!guard.can_move_and_attack());
                    if deadline.is_some_and(|last| attacks_in > last) {
                        continue;
                    }
                    let turns_to_kill = 1 + (attacker.hp - 1) as usize / damage as usize;
                    let finish = deadline.map_or(attacks_in, |_| attacks_in + turns_to_kill - 1);
                    let rank = (
                        finish,
                        attacks_in,
                        incoming,
                        Reverse(attacker.damage_to(hq)),
                        steps,
                    );
                    if best.as_ref().is_none_or(|(old, _)| rank < *old) {
                        best = Some((rank, Plan::Move(i, route)));
                    }
                }
            }
        }
        best.map(|(_, plan)| plan)
    }

    fn lab_refinement(&self, branch: &LabBranch, format: u32) -> LabTacticalRefinement {
        let mut bonus = if branch.hq_intercept { 0.32 } else { 0. };
        let mut reply_targets = Vec::with_capacity(3);
        let moved_guard = match branch.decision.as_ref().map(|d| &d.plan) {
            Some(Plan::Move(i, _) | Plan::Attack(i, _, Some(_))) => Some(*i),
            _ => None,
        };
        if let Some(i) = moved_guard {
            let guard = &self.b.units[i];
            let destination = branch.position.units[i].cell();
            let dropped = match branch.decision.as_ref().map(|d| &d.plan) {
                Some(Plan::Attack(_, t, _)) if branch.position.units[*t].hp <= 0 => Some(*t),
                _ => None,
            };
            let exposure = |incoming: i32| {
                if incoming >= guard.hp {
                    lab_value(guard)
                } else {
                    f64::from(incoming)
                }
            };
            let added_exposure = exposure(self.incoming(i, destination, dropped))
                - exposure(self.incoming(i, guard.cell(), None));
            let immediate_gain = lab_outcome(self.b, &branch.position).max(0.);
            bonus -= (added_exposure / 16. - immediate_gain).max(0.) * 0.8;
            reply_targets.push(i);
        }

        let mut recently_hit: Vec<_> = self
            .player_hits
            .iter()
            .map(|&(_, i)| i)
            .filter(|&i| self.b.units[i].enemy && branch.position.units[i].hp > 0)
            .collect();
        recently_hit.sort_unstable_by_key(|&i| (Reverse(lab_value(&self.b.units[i]) as i32), i));
        recently_hit.dedup();
        reply_targets.extend(recently_hit.into_iter().take(2));

        // Removing a shooter is valuable when it prevents a direct lethal
        // volley. Compare the remaining weapons, including allied fire.
        if self.own.iter().any(|&i| branch.position.units[i].hp <= 0) {
            let mut rescued = 0_f64;
            for &i in &self.guards {
                let guard = &branch.position.units[i];
                let mut damage = 0;
                let mut remaining = 0;
                for &t in &self.own {
                    let raider = &self.b.units[t];
                    if raider.direct_fire_at(raider.distance_to(guard)) {
                        let hit = raider.damage_to(guard);
                        damage += hit;
                        if branch.position.units[t].hp > 0 {
                            remaining += hit;
                        }
                    }
                }
                if damage >= guard.hp && remaining < guard.hp {
                    rescued = rescued.max(lab_value(guard) / 16.);
                }
            }
            bonus += 0.35 * rescued;
        }

        let armor_under_longer_fire = self
            .guards
            .iter()
            .map(|&i| &branch.position.units[i])
            .filter(|unit| unit.heavy && unit.hp > 0)
            .map(|guard| {
                self.own
                    .iter()
                    .map(|&t| &branch.position.units[t])
                    .filter(|raider| {
                        raider.hp > 0 && {
                            let distance = raider.distance_to(guard);
                            raider.direct_fire_at(distance) && !guard.direct_fire_at(distance)
                        }
                    })
                    .map(|raider| raider.damage_to(guard))
                    .sum::<i32>()
                    .min(guard.hp)
            })
            .max()
            .unwrap_or(0);
        bonus -= 0.4 * f64::from(armor_under_longer_fire) / 16.;
        let hunt_reply = format == LAB_COUNTERPLAY;
        // In a raid a one-for-one sacrifice can throw away the only unit
        // able to dispute a later shot at the headquarters.
        let protect_charge =
            hunt_reply || format >= LAB_SELECTIVE_COUNTERPLAY && lab_headquarters(self.b).is_some();
        let charge = branch.decision.as_ref().and_then(|d| match &d.plan {
            Plan::Attack(i, _, Some(_)) if protect_charge => Some(*i),
            _ => None,
        });
        LabTacticalRefinement {
            format,
            reply_targets,
            moved_guard,
            bonus,
            hunt_reply,
            charge,
            charge_risk: match format {
                LAB_PROTECT_INTERCEPTOR => LabChargeRisk::PreserveInterceptor,
                LAB_PROTECT_ARTILLERY_COUNTER => LabChargeRisk::FinishArtillery,
                LAB_PROTECT_EXISTING_COUNTER => LabChargeRisk::ExistingArtilleryTarget,
                _ => LabChargeRisk::Trade,
            },
        }
    }
}

fn lab_repeat_fire(c: &Config, branch: &Battle, reply: &Battle, i: usize) -> Option<Battle> {
    let start = &branch.units[i];
    let now = &reply.units[i];
    if !start.heavy || now.hp <= 0 || now.hp * 2 > start.hp {
        return None;
    }
    let (_, actor) = lab_reply_to(reply, i)?;
    let mut next = reply.clone();
    if next.player_attack(c, actor, i) == Ok(true) && next.units[i].hp <= 0 {
        Some(next)
    } else {
        None
    }
}
