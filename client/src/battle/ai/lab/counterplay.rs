impl Planner<'_> {
    fn lab_safe_reposition(&self) -> Option<Plan> {
        let mut best = None;
        for &i in &self.guards {
            let guard = &self.b.units[i];
            let origin = guard.cell();
            let speed = guard.speed.clamp(0, 32);
            if speed == 0 || guard.attack <= 0 {
                continue;
            }
            let current_risk = self.incoming(i, origin, None);
            let contacts: Vec<_> = self.own.iter().map(|&t| &self.b.units[t]).collect();
            let field = Field::new(self.map, origin, guard.heavy, speed as usize, |_| 0);
            for destination in lab_reachable(self.map, &field, origin, speed) {
                let gain = contacts
                    .iter()
                    .map(|target| {
                        let old_gap = guard.attack_gap(guard.distance_to(target));
                        let new_gap = guard.attack_gap(target.distance_from(destination));
                        if new_gap >= old_gap || new_gap > speed + 1 {
                            return 0;
                        }
                        (old_gap - new_gap) * guard.damage_to(target).min(target.hp) * 8
                            / (new_gap + 1)
                    })
                    .max()
                    .unwrap_or(0);
                if gain <= 0 {
                    continue;
                }
                let incoming = self.incoming(i, destination, None);
                if incoming >= guard.hp || incoming > current_risk {
                    continue;
                }
                let rank = (gain, Reverse(incoming), Reverse(cheb(origin, destination)));
                if best.as_ref().is_none_or(|(old, _)| rank > *old)
                    && let Some(route) = field.route(destination)
                {
                    best = Some((rank, Plan::Move(i, route)));
                }
            }
        }
        best.map(|(_, plan)| plan)
    }
}

fn lab_hunting_steps(c: &Config, battle: &Battle) -> Vec<(usize, [i32; 2])> {
    let (guards, _) = battle.attackers();
    lab_approaches(c, battle, |raider| {
        guards
            .iter()
            .map(|&i| &battle.units[i])
            .filter(|guard| raider.damage_to(guard) > 0)
            .min_by_key(|guard| {
                (
                    raider.attack_gap(raider.distance_to(guard)),
                    Reverse(lab_value(guard) as i32),
                )
            })
    })
}

fn lab_charge_cost(
    before: &Battle,
    branch: &Battle,
    reply: &Battle,
    actor: usize,
    gained: f64,
    risk: LabChargeRisk,
) -> f64 {
    if reply.units[actor].hp > 0 {
        return 0.;
    }
    let actor_value = lab_value(&branch.units[actor]) / 16.;
    let other_mobile_guard = reply
        .units
        .iter()
        .any(|u| u.enemy && u.hp > 0 && u.can_move_and_attack());
    let charger = &before.units[actor];
    let outranged = lab_headquarters(before).is_some()
        && !other_mobile_guard
        && reply.units.iter().enumerate().any(|(index, raider)| {
            // In the latest format preserving a finishing attack means the
            // artillery was already vulnerable before choosing this branch.
            let artillery = if risk == LabChargeRisk::ExistingArtilleryTarget {
                &before.units[index]
            } else {
                raider
            };
            raider.own
                && raider.hp > 0
                && !raider.can_move_and_attack()
                && raider.attack > 0
                && (!matches!(
                    risk,
                    LabChargeRisk::FinishArtillery | LabChargeRisk::ExistingArtilleryTarget
                ) || artillery.heavy
                    && artillery.speed <= 1
                    && charger.damage_to(artillery) >= artillery.hp
                    && charger.distance_to(artillery) <= charger.range() + artillery.speed)
                && reply
                    .units
                    .iter()
                    .any(|guard| guard.enemy && guard.hp > 0 && guard.attack > 0)
                && reply
                    .units
                    .iter()
                    .filter(|guard| guard.enemy && guard.hp > 0 && guard.attack > 0)
                    .all(|guard| raider.distance > guard.distance)
        });
    if risk != LabChargeRisk::Trade {
        // The reply preserves a long-range raider and removes our only
        // charge unit. Reserve a premium for exchanging away that option.
        return if outranged && gained <= actor_value {
            0.32 + actor_value
        } else {
            0.
        };
    }
    let trade = (actor_value - gained.max(0.)).max(0.);
    trade * 0.85 + if outranged { 0.32 } else { 0. }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LabRaiderAction {
    Attack(usize, usize),
    Move(usize, [i32; 2]),
}

impl LabRaiderAction {
    fn apply(self, c: &Config, battle: &mut Battle) -> Result<bool, String> {
        match self {
            Self::Attack(i, t) => battle.player_attack(c, i, t),
            Self::Move(i, end) => battle.player_move(c, i, end),
        }
    }
}

fn lab_analysis_attack(c: &Config, battle: &mut Battle, variation: usize) -> Result<bool, String> {
    let mut simulation = c.clone();
    simulation.lab_checkpoint = None;
    simulation.lab_rollout = true;
    simulation.lab_decisions = None;
    let mut shots: Vec<_> = battle
        .units
        .iter()
        .enumerate()
        .filter_map(|(t, target)| {
            let (damage, i) = lab_reply_to(battle, t)?;
            let lethal = damage >= target.hp;
            Some((
                Reverse((
                    target.id == 1000 && lethal,
                    lethal && target.kind == "unit",
                    damage + if target.id == 1000 { 3 } else { 0 },
                )),
                i,
                t,
            ))
        })
        .collect();
    shots.sort_unstable();
    let approaches = if lab_headquarters(battle).is_some() {
        lab_headquarters_approaches(c, battle)
    } else {
        lab_garrison_approaches(c, battle)
    };
    // Periodic pressure prevents a pure best-immediate-reply policy from
    // waiting forever behind stronger guns or repeating a safe withdrawal.
    if variation.is_multiple_of(4)
        && let Some(&(i, tile)) = approaches.first()
        && battle.player_move(c, i, tile)?
    {
        return Ok(true);
    }
    let mut actions = Vec::new();
    for (_, i, t) in shots.into_iter().take(6) {
        actions.push(LabRaiderAction::Attack(i, t));
    }
    for (i, p) in approaches
        .into_iter()
        .chain(lab_hunting_steps(c, battle))
        .chain(lab_attacker_withdrawals(c, battle))
    {
        let action = LabRaiderAction::Move(i, p);
        if !actions.contains(&action) {
            actions.push(action);
        }
    }
    let mut best = None;
    for action in actions {
        let mut contender = battle.clone();
        contender.visuals.clear();
        if !action.apply(&simulation, &mut contender)? {
            continue;
        }
        self_play_finish_maneuvers(&simulation, &mut contender)?;
        let score = lab_outcome(battle, &contender) + 0.6 * lab_combat_position(&contender);
        if best.is_none_or(|(value, _)| score < value) {
            best = Some((score, action));
        }
    }
    match best {
        Some((_, action)) => action.apply(c, battle),
        None => Ok(false),
    }
}

fn lab_apply_review_plan(
    c: &Config,
    initial: &Battle,
    plan: Option<Plan>,
) -> Result<Battle, String> {
    let valid_actor = |i: usize| initial.units.get(i).is_some_and(|u| u.hp > 0 && !u.own);
    let valid_route =
        |route: &[[i32; 2]]| !route.is_empty() && route.iter().all(|p| inside(p[0], p[1]));
    let support = match &plan {
        Some(Plan::Attack(i, t, route))
            if valid_actor(*i)
                && initial.units.get(*t).is_some_and(|u| u.own && u.hp > 0)
                && route.as_ref().is_none_or(|r| valid_route(r)) =>
        {
            let map = initial.collisions(c);
            Planner::new(initial, &map, initial.own()).shooters(*i, *t)
        }
        Some(Plan::Move(i, route)) if valid_actor(*i) && valid_route(route) => vec![],
        None => vec![],
        _ => return Err("Invalid recorded plan for continuation".into()),
    };
    let mut branch = initial.clone();
    branch.visuals.clear();
    branch.queue_garrison_action(
        plan.map(|plan| DecisionReason::RankedAttack.select(plan)),
        support,
    );
    branch.execute(c)?;
    Ok(branch)
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum LabRecordedReply {
    Attack {
        target: usize,
    },
    Charge {
        actor: usize,
        target: usize,
        cell: [i32; 2],
    },
    Move {
        actor: usize,
        cell: [i32; 2],
    },
    Hold,
}

impl LabRecordedReply {
    fn apply(self, c: &Config, battle: &mut Battle) -> Result<bool, String> {
        match self {
            Self::Attack { target } => battle.player_attack_all(c, target),
            Self::Charge {
                actor,
                target,
                cell,
            } => battle.player_attack_at(c, actor, target, cell),
            Self::Move { actor, cell } => battle.player_move(c, actor, cell),
            Self::Hold => battle.skip(c),
        }
    }
}

fn lab_recorded_reply(
    c: &Config,
    after: &Battle,
    next: &Value,
    checkpoint: &Checkpoint,
) -> Result<Option<LabRecordedReply>, String> {
    let expected: Battle =
        serde_json::from_value(next["position"].clone()).map_err(|error| error.to_string())?;
    let hits: Vec<(usize, usize)> =
        serde_json::from_value(next["player_hits"].clone()).map_err(|error| error.to_string())?;
    if expected.units.len() != after.units.len() || expected.mission != after.mission {
        return Ok(None);
    }
    let moved = after
        .units
        .iter()
        .zip(&expected.units)
        .enumerate()
        .filter(|(_, (old, new))| old.own && old.hp > 0 && old.cell() != new.cell())
        .map(|(i, (_, new))| (i, new.cell().map(|value| value - OFFSET)))
        .collect::<Vec<_>>();
    let reply = match (hits.first(), moved.as_slice()) {
        (Some(&(_, target)), &[(actor, cell)]) => LabRecordedReply::Charge {
            actor,
            target,
            cell,
        },
        (Some(&(_, target)), []) => LabRecordedReply::Attack { target },
        (None, &[(actor, cell)]) => LabRecordedReply::Move { actor, cell },
        (None, []) => LabRecordedReply::Hold,
        _ => return Ok(None),
    };
    let log = std::sync::Arc::new(LabDecisionLog::default());
    let mut verification = c.clone();
    verification.lab_checkpoint = Some(checkpoint.clone());
    verification.lab_decisions = Some(log.clone());
    let mut trial = after.clone();
    if !reply.apply(&verification, &mut trial)? {
        return Ok(None);
    }
    let captured = log.rows.lock().map_err(|error| error.to_string())?;
    let Some(row) = captured.first() else {
        return Ok(None);
    };
    let units: Vec<Unit> =
        serde_json::from_value(row["units"].clone()).map_err(|error| error.to_string())?;
    let identical = row["turn"] == expected.energy
        && row["player_hits"] == next["player_hits"]
        && units.len() == expected.units.len()
        && units.iter().zip(&expected.units).all(|(a, b)| {
            a.uid == b.uid
                && a.hp == b.hp
                && a.cell() == b.cell()
                && a.own == b.own
                && a.damaged == b.damaged
        });
    Ok(identical.then_some(reply))
}

fn lab_compare_continuations(
    c: &Config,
    initial: &Battle,
    checkpoint: &Checkpoint,
    plans: Vec<Option<Plan>>,
    turns: usize,
    recorded_reply: Option<LabRecordedReply>,
) -> Result<Vec<Value>, String> {
    let mut config = c.clone();
    config.lab_checkpoint = Some(checkpoint.clone());
    config.lab_decisions = None;
    let objective = c.lab_objective.unwrap_or_else(|| {
        if initial.units.iter().any(|u| u.id == 1000) {
            LabObjective::Raid
        } else {
            LabObjective::Elimination
        }
    });
    let headquarters_hp = |battle: &Battle| {
        battle
            .units
            .iter()
            .find(|unit| unit.id == 1000)
            .map(|unit| unit.hp.max(0))
    };
    let mut distinct = Vec::new();
    for plan in plans {
        if !distinct.contains(&plan) {
            distinct.push(plan);
        }
    }
    let mut outcomes = Vec::new();
    for plan in distinct {
        let branch = lab_apply_review_plan(&config, initial, plan.clone())?;
        let mut responses = Vec::new();
        let policies = [(LabAttacker::Analyst, None), (LabAttacker::FocusFire, None)]
            .into_iter()
            .chain(recorded_reply.map(|reply| (LabAttacker::FocusFire, Some(reply))));
        for (attacker, forced) in policies {
            let mut battle = branch.clone();
            let mut trace = Vec::new();
            let mut reply_applied = false;
            for turn in 0..turns {
                objective.finish(&mut battle)?;
                if battle.result.is_some() {
                    break;
                }
                battle.visuals.clear();
                if let Some(reply) = forced.filter(|_| turn == 0) {
                    if !reply.apply(&config, &mut battle)? {
                        break;
                    }
                    reply_applied = true;
                } else if !attacker.act(&config, &mut battle, turn, objective)? {
                    battle.skip(&config)?;
                }
                objective.finish(&mut battle)?;
                trace.push(json!({
                    "energy": battle.energy,
                    "events": battle.visuals,
                    "headquarters_hp": headquarters_hp(&battle),
                }));
            }
            let mut response = json!({
                "attacker": if forced.is_some() { json!("recorded_reply") } else { json!(attacker) },
                "result": battle.result,
                "headquarters_hp": headquarters_hp(&battle),
                "defenders_alive": battle.units.iter().filter(|u| u.enemy && u.hp > 0).count(),
                "attackers_alive": battle.own().len(),
                "material": lab_outcome(initial, &battle),
                "trace": trace,
            });
            if forced.is_some() {
                response["applied"] = json!(reply_applied);
            }
            responses.push(response);
        }
        outcomes.push(json!({"plan": plan, "responses": responses}));
    }
    Ok(outcomes)
}
