impl Planner<'_> {
    fn lab_armored_moves(&self) -> Vec<Plan> {
        let hq = lab_headquarters(self.b);
        let mut firing_position = None;
        let mut screen = None;
        for &i in self
            .guards
            .iter()
            .filter(|&&i| assault_armor(&self.b.units[i]))
            .take(2)
        {
            let guard = &self.b.units[i];
            let speed = guard.speed.clamp(0, 32);
            if speed == 0 || guard.attack <= 0 {
                continue;
            }
            let origin = guard.cell();
            let field = Field::new(self.map, origin, true, speed as usize, |_| 0);
            let current_risk = self.incoming(i, origin, None);
            let contacts: Vec<_> = self.own.iter().map(|&t| &self.b.units[t]).collect();
            let contact = |p| {
                contacts
                    .iter()
                    .map(|target| {
                        let gap = guard.direct_fire_gap(target.distance_from(p));
                        let hit = guard.damage_to(target).min(target.hp);
                        i64::from(hit) * 100 / i64::from(1 + gap * gap)
                    })
                    .max()
                    .unwrap_or(0)
            };
            let threatened_hq = hq.filter(|hq| {
                contacts
                    .iter()
                    .any(|u| u.attack_gap(u.distance_to(hq)) <= u.speed + 1)
            });
            let current_contact = contact(origin);
            let current_hq_gap = threatened_hq.map_or(0, |hq| hq.distance_from(origin));
            for p in lab_reachable(self.map, &field, origin, speed) {
                let incoming = self.incoming(i, p, None);
                if incoming >= guard.hp {
                    continue;
                }
                let new_contact = contact(p);
                let cost = i64::from(incoming) * 60 / i64::from(guard.hp)
                    + field.steps[idx(p[0], p[1])] as i64;
                let attack_rank = new_contact - cost;
                if new_contact > current_contact
                    && firing_position
                        .as_ref()
                        .is_none_or(|(rank, _)| attack_rank > *rank)
                    && let Some(route) = field.route(p)
                {
                    firing_position = Some((attack_rank, Plan::Move(i, route)));
                }
                let hq_gain = threatened_hq.map_or(0, |hq| current_hq_gap - hq.distance_from(p));
                let risk_gain = current_risk.min(guard.hp) - incoming;
                let screen_rank =
                    i64::from(hq_gain) * 45 + i64::from(risk_gain) * 60 + new_contact / 4 - cost;
                if (hq_gain > 0 || current_risk >= guard.hp)
                    && screen.as_ref().is_none_or(|(rank, _)| screen_rank > *rank)
                    && let Some(route) = field.route(p)
                {
                    screen = Some((screen_rank, Plan::Move(i, route)));
                }
            }
        }
        [firing_position, screen]
            .into_iter()
            .flatten()
            .map(|(_, plan)| plan)
            .collect()
    }
}

fn lab_reachable<'a>(
    map: &'a [CollisionCell],
    field: &'a Field,
    [x, y]: [i32; 2],
    speed: i32,
) -> impl Iterator<Item = [i32; 2]> + 'a {
    ((x - speed).max(1)..=(x + speed).min(126))
        .flat_map(move |x| ((y - speed).max(1)..=(y + speed).min(126)).map(move |y| [x, y]))
        .filter(move |&[x, y]| {
            let steps = field.steps[idx(x, y)];
            steps > 0 && steps <= speed as usize && Battle::free(map, [x, y])
        })
}

fn lab_attacker_withdrawals(c: &Config, battle: &Battle) -> Vec<(usize, [i32; 2])> {
    let (guards, turrets) = battle.attackers();
    let defenders: Vec<_> = guards
        .into_iter()
        .chain(turrets)
        .map(|i| &battle.units[i])
        .collect();
    let incoming = |actor: &Unit, p| {
        defenders
            .iter()
            .filter(|u| u.direct_fire_at(u.distance_from(p)))
            .map(|u| u.damage_to(actor))
            .sum::<i32>()
    };
    let mut threatened: Vec<_> = battle
        .own()
        .into_iter()
        .filter(|&i| {
            let actor = &battle.units[i];
            actor.speed > 0 && incoming(actor, actor.cell()) >= actor.hp
        })
        .collect();
    if threatened.is_empty() {
        return vec![];
    }
    threatened.sort_by_key(|&i| Reverse(lab_value(&battle.units[i]) as i32));
    let map = battle.collisions(c);
    let hq = lab_headquarters(battle);
    threatened
        .into_iter()
        .take(2)
        .filter_map(|i| {
            let actor = &battle.units[i];
            let speed = actor.speed.clamp(1, 32);
            let field = Field::new(&map, actor.cell(), actor.heavy, speed as usize, |_| 0);
            let tile = lab_reachable(&map, &field, actor.cell(), speed)
                .filter_map(|p| {
                    let risk = incoming(actor, p);
                    let gap = hq.map_or(0, |hq| hq.distance_from(p));
                    (risk < actor.hp).then_some((risk, gap, field.steps[idx(p[0], p[1])], p))
                })
                .min()?
                .3;
            Some((i, tile.map(|n| n - OFFSET)))
        })
        .collect()
}

fn lab_combat_position(battle: &Battle) -> f64 {
    let (guards, turrets) = battle.attackers();
    let attackers = battle.own();
    let hq = lab_headquarters(battle);
    let defenders: Vec<_> = guards
        .into_iter()
        .chain(turrets)
        .map(|j| {
            let guard = &battle.units[j];
            let damage: i32 = attackers
                .iter()
                .map(|&a| &battle.units[a])
                .filter(|a| a.direct_fire_at(a.distance_to(guard)))
                .map(|a| a.damage_to(guard))
                .sum();
            let survival = if damage >= guard.hp { 0.18 } else { 1. };
            (guard, damage, survival)
        })
        .collect();
    let mut counter = 0_f64;
    let mut hq_pressure = 0_f64;
    for &i in &attackers {
        let raider = &battle.units[i];
        let mut contest = 0_f64;
        for &(guard, incoming, survival) in &defenders {
            let hit = guard.damage_to(raider);
            if hit <= 0 {
                continue;
            }
            let gap = guard.direct_fire_gap(guard.distance_to(raider));
            if gap > guard.speed.max(0) + 1 {
                continue;
            }
            let fraction = f64::from(hit.min(raider.hp)) / f64::from(raider.hp);
            let reach = if gap == 0 { 1. } else { 0.35 / f64::from(gap) };
            // An armoured guard can contest a duel when it can endure the
            // first volley and still finish the raider before it falls.
            let favorable_duel = gap == 0
                && assault_armor(guard)
                && assault_armor(raider)
                && (raider.hp - 1) / hit < (guard.hp - 1) / incoming.max(1);
            let duel = if favorable_duel { 0.25 } else { 0. };
            contest = contest.max((survival * fraction * reach + duel).min(1.));
        }
        counter = counter.max(contest * 0.55);
        if let Some(hq) = hq {
            let gap = raider.attack_gap(raider.distance_to(hq));
            let pressure = f64::from(raider.damage_to(hq)) / (6. * f64::from(1 + gap));
            hq_pressure = hq_pressure.max(pressure * (1. - contest * 0.75));
        }
    }
    counter - hq_pressure
}

fn lab_supported_charge_replies(battle: &Battle) -> Vec<(usize, usize)> {
    let raiders = battle.own();
    let (guards, _) = battle.attackers();
    let mut replies = Vec::new();
    for target_index in guards {
        let target = &battle.units[target_index];
        let support: i32 = raiders
            .iter()
            .map(|&i| &battle.units[i])
            .filter(|unit| unit.direct_fire_at(unit.distance_to(target)))
            .map(|unit| unit.damage_to(target))
            .sum();
        if support == 0 || support >= target.hp {
            continue;
        }
        for &i in &raiders {
            let actor = &battle.units[i];
            let distance = actor.distance_to(target);
            if actor.can_move_and_attack()
                && distance > actor.distance
                && distance <= actor.range()
                && actor.damage_to(target) >= target.hp - support
            {
                replies.push((i, target_index));
            }
        }
    }
    replies
}

fn lab_tactical_value(
    c: &Config,
    before: &Battle,
    branch: &Battle,
    headquarters_under_fire: bool,
    refinement: Option<&LabTacticalRefinement>,
) -> f64 {
    let immediate = lab_outcome(before, branch);
    let position = lab_combat_position(branch);
    let mut worst: Option<f64> = None;
    let mut uncovered = 0_f64;
    let active_hq = headquarters_under_fire
        .then(|| lab_headquarters(branch))
        .flatten();
    let mut confirmed_shot = branch.visuals.iter().find_map(|event| {
        let VisualEvent::Attack {
            uid,
            target,
            damage,
            ..
        } = event
        else {
            return None;
        };
        let i = branch.index(uid)?;
        let t = branch.index(target)?;
        let guard = &branch.units[i];
        let raider = &branch.units[t];
        if *damage <= 0
            || !guard.enemy
            || !before.units[t].own
            || guard.cell() != before.units[i].cell()
            || before.units[t].hp <= 0
        {
            return None;
        }
        let bonus = if raider.hp <= 0 {
            lab_value(&before.units[t]) * 0.55 / 16.
        } else if raider.hp <= guard.damage_to(raider)
            && before.units[t].hp > guard.damage_to(raider)
        {
            // A shot that turns an armoured raider into a one-shot target
            // makes continued pressure on the headquarters more expensive.
            f64::from(guard.damage_to(raider)) * 0.75 / 16.
        } else {
            0.
        };
        (bonus > 0.).then_some((i, bonus))
    });
    let mut consider = |reply: &Battle| {
        // A legal unanswered snipe remains a liability even when a
        // different reply gives the attacker a larger material swing.
        uncovered = uncovered.max(lab_unanswered_gun_loss(branch, reply));
        if refinement.is_some()
            && !branch
                .units
                .iter()
                .zip(&reply.units)
                .any(|(old, new)| old.own && new.hp < old.hp)
        {
            let armor_loss: f64 = branch
                .units
                .iter()
                .zip(&reply.units)
                .filter(|(old, new)| {
                    old.enemy && old.heavy && !ranged_unit(old) && old.hp > 0 && new.hp <= 0
                })
                .map(|(old, _)| lab_value(old) / 16.)
                .sum();
            uncovered = uncovered.max(armor_loss);
        }
        if let Some(refinement) = refinement
            && refinement.format >= LAB_PROTECT_EXISTING_COUNTER
        {
            // A free shot that takes most of a stationary heavy interceptor's
            // HP can take away its charge, even if we can hit a different raider.
            for event in &reply.visuals {
                let VisualEvent::Attack { uid, target, .. } = event else {
                    continue;
                };
                let (Some(i), Some(t)) = (branch.index(uid), branch.index(target)) else {
                    continue;
                };
                let guard = &branch.units[t];
                let hp = reply.units[t].hp;
                if branch.units[i].own
                    && reply.units[i].hp >= branch.units[i].hp
                    && Some(t) != refinement.moved_guard
                    && guard.enemy
                    && guard.heavy
                    && guard.can_move_and_attack()
                    && guard.hp > 0
                    && hp * 2 <= guard.hp
                {
                    uncovered =
                        uncovered.max((lab_value(guard) - lab_value(&reply.units[t])) / 16.);
                }
            }
        }
        // A raider that remains alive after hitting an already besieged HQ
        // can repeat the shot. Charge the branch for allowing that tempo.
        let unpunished_damage = active_hq.map_or(0, |hq| {
            reply
                .visuals
                .iter()
                .filter_map(|event| {
                    let VisualEvent::Attack {
                        uid,
                        target,
                        damage,
                        ..
                    } = event
                    else {
                        return None;
                    };
                    (*damage > 0
                        && target == &hq.uid
                        && reply
                            .index(uid)
                            .is_some_and(|i| branch.units[i].own && reply.units[i].hp > 0))
                    .then_some(*damage)
                })
                .sum::<i32>()
                .min(hq.hp)
        });
        let mut score = lab_outcome(before, reply) + lab_combat_position(reply)
            - f64::from(unpunished_damage) / 8.;
        if let Some(refinement) = refinement
            && let Some(i) = refinement.charge
        {
            score -= lab_charge_cost(before, branch, reply, i, immediate, refinement.charge_risk);
        }
        if let Some(i) = refinement.and_then(|r| r.moved_guard)
            && let Some(next) = lab_repeat_fire(c, branch, reply, i)
        {
            score = score.min(lab_outcome(before, &next) + lab_combat_position(&next));
        }
        worst = Some(worst.map_or(score, |old| old.min(score)));
        if confirmed_shot.is_some_and(|(i, _)| reply.units[i].hp <= 0) {
            confirmed_shot = None;
        }
    };
    let mut attacks = lab_replies(branch, true);
    if let Some(refinement) = refinement {
        let hq = active_hq.and_then(|hq| branch.index(&hq.uid));
        for t in refinement.reply_targets.iter().copied().chain(hq) {
            if !attacks.iter().any(|&(_, target)| target == t)
                && let Some((_, i)) = lab_reply_to(branch, t)
            {
                attacks.push((i, t));
            }
        }
        if refinement.format >= LAB_PROTECT_EXISTING_COUNTER {
            // The strongest single shot may leave a guard alive, while a
            // mobile attacker can finish the same volley with its charge.
            for reply in lab_supported_charge_replies(branch) {
                if !attacks.contains(&reply) {
                    attacks.push(reply);
                }
            }
        }
    }
    for (i, t) in attacks {
        let mut reply = branch.clone();
        if reply.player_attack(c, i, t) == Ok(true) {
            consider(&reply);
        }
    }
    let approaches = if branch.units.iter().any(|unit| unit.id == 1000) {
        lab_headquarters_approaches(c, branch)
    } else {
        lab_garrison_approaches(c, branch)
    };
    let hunt_reply = refinement.is_some_and(|r| r.hunt_reply);
    let hunting = if hunt_reply {
        lab_hunting_steps(c, branch)
    } else {
        vec![]
    };
    let mut checked_moves = BTreeSet::new();
    for (i, destination) in approaches
        .into_iter()
        .chain(lab_attacker_withdrawals(c, branch))
        .chain(hunting)
    {
        if hunt_reply && !checked_moves.insert((i, destination)) {
            continue;
        }
        let mut reply = branch.clone();
        if reply.player_move(c, i, destination) == Ok(true) {
            consider(&reply);
        }
    }
    let mut reply = branch.clone();
    if reply.skip(c) == Ok(true) {
        consider(&reply);
    }
    let immediate_weight = if refinement.is_some() { 0.5 } else { 0.3 };
    worst.unwrap_or(immediate + position) + immediate_weight * immediate + 0.4 * position
        - 0.8 * uncovered
        + confirmed_shot.map_or(0., |(_, bonus)| bonus)
        + refinement.map_or(0., |r| r.bonus)
}
