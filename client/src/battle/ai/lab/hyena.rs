// The paid action and all free steps are one search ply. Score each step on
// its real post-shot board. Never collect examples inside a search rollout.
const HYENA_WIDTH: usize = 16;
type HyenaFeatures = [f64; HYENA_WIDTH];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HyenaPolicy {
    format: String,
    weights: HyenaFeatures,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HyenaForce {
    step: usize,
    actor: usize,
    expected: SelfPlayAction,
    action: SelfPlayAction,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct HyenaTrial {
    policy: Option<HyenaPolicy>,
    #[serde(default)]
    collect: bool,
    #[serde(default)]
    branches: bool,
    force: Option<HyenaForce>,
}

#[derive(Debug)]
pub(crate) struct HyenaController {
    trial: HyenaTrial,
    // Set only for a single native laboratory match.
    log: Option<std::sync::Mutex<Vec<serde_json::Value>>>,
}

impl HyenaController {
    fn new(trial: HyenaTrial, observe: bool) -> Result<std::sync::Arc<Self>, String> {
        if trial.branches && !(observe && trial.collect && trial.force.is_none()) {
            return Err("Maneuver branches require an unforced collection run".into());
        }
        if let Some(model) = &trial.policy
            && (model.format != "warzone-hyena-v1" || !model.weights.iter().all(|w| w.abs() <= 16.))
        {
            return Err("Invalid Hyena policy".into());
        }
        Ok(std::sync::Arc::new(Self {
            trial,
            log: observe.then(Default::default),
        }))
    }

    fn result(&self) -> Result<Vec<serde_json::Value>, String> {
        let rows = self
            .log
            .as_ref()
            .ok_or("Missing maneuver log")?
            .lock()
            .map_err(|_| "Maneuver log unavailable")?;
        if self
            .trial
            .force
            .as_ref()
            .is_some_and(|f| f.step >= rows.len())
        {
            return Err("Maneuver intervention was not reached".into());
        }
        Ok(rows.clone())
    }

    fn check_reply(
        &self,
        count: usize,
        board: &Battle,
        reply: Option<SelfPlayAction>,
    ) -> Result<(), String> {
        if !self.trial.branches || count == 0 {
            return Ok(());
        }
        let rows = self
            .log
            .as_ref()
            .ok_or("Missing maneuver log")?
            .lock()
            .map_err(|_| "Maneuver log unavailable")?;
        let first = rows
            .len()
            .checked_sub(count)
            .ok_or("Missing free decisions")?;
        let after = json!(raid_position_key(&self_play_position(
            board,
            SelfPlaySide::Attack
        )));
        for row in &rows[first..] {
            let selected = row["selected"].as_u64().ok_or("Missing maneuver choice")? as usize;
            let branch = &row["branches"][selected];
            if branch["after"] != after
                || branch["reply"] != json!(reply)
                || branch["result"] != json!(board.result)
            {
                return Err("Maneuver branch diverged from the played turn".into());
            }
        }
        Ok(())
    }
}

// Each suffix starts with the same defence memory. Later free decisions are
// recomputed on the new board. Passing no actual target keeps them out of the
// log and prevents recursive collection inside either player's search.
fn maneuver_branches(c: &Config, board: &Battle, edges: &[SelfPlayEdge]) -> Result<Value, String> {
    if c.lab_split_turns || c.lab_rollout || c.raid_siege.is_none() || board.maneuvering().is_none()
    {
        return Err("Maneuver branches require a live native defence turn".into());
    }
    let side = SelfPlaySide::Attack;
    let mut split = c.clone();
    split.lab_objective = Some(LabObjective::Pvp);
    split.lab_rollout = true;
    split.lab_split_turns = true;
    split.raid_siege = None;
    let mut outcomes = Vec::with_capacity(edges.len());
    for edge in edges {
        let mut next = board.clone();
        if !self_play_attacker_command(c, &mut next, edge.action)?
            || next.maneuvers_remaining() >= board.maneuvers_remaining()
        {
            return Err("Rejected free maneuver branch".into());
        }
        let suffix = self_play_resolve_maneuvers(c, &mut next, None)?;
        let report = next.take_raid_defence_report();
        if next.energy != board.energy
            || report
                .as_ref()
                .is_some_and(|r| !r.model || r.memory.is_none())
            || report.is_none() && next.result.is_none()
        {
            return Err("Missing native reply or incorrect maneuver cost".into());
        }
        let losses: Vec<_> = board
            .units
            .iter()
            .zip(&next.units)
            .enumerate()
            .filter_map(|(i, (a, b))| {
                let lost = a.hp.max(0) - b.hp.max(0);
                (lost != 0).then_some((i + 1, lost))
            })
            .collect();
        // Keep one legal witness of maximum immediate damage per target.
        // A charge, support and a group volley must use the real engine.
        let mut followups = BTreeMap::<usize, (i32, SelfPlayAction)>::new();
        if next.result.is_none() {
            for candidate in self_play_action_candidates(&split, &next, side, false) {
                let (SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }) =
                    candidate.action
                else {
                    continue;
                };
                if followups.get(&(target + 1)).is_some_and(|(hp, _)| *hp == 0) {
                    continue;
                }
                let mut hit = next.clone();
                if !self_play_attacker_command(&split, &mut hit, candidate.action)? {
                    return Err("Rejected attack after maneuver reply".into());
                }
                let hp = hit.units[target].hp.max(0);
                if followups
                    .get(&(target + 1))
                    .is_none_or(|(best, _)| hp < *best)
                {
                    followups.insert(target + 1, (hp, candidate.action));
                }
            }
        }
        outcomes.push(json!({
            "suffix": suffix,
            "reply": report.and_then(|r| r.action),
            "after": raid_position_key(&self_play_position(&next, side)),
            "result": next.result,
            "losses": losses,
            "followups": followups,
        }));
    }
    Ok(Value::Array(outcomes))
}

fn archived_maneuver_decision(
    c: &Config,
    board: &Battle,
    command: &crate::mission::Command,
    target: usize,
    step: usize,
) -> Result<Value, String> {
    use crate::mission::Command;
    let uid = board.maneuvering().ok_or("Missing pending maneuver")?;
    let actor = board.index(uid).ok_or("Missing maneuver actor")?;
    let action = match command {
        Command::Skip => SelfPlayAction::Hold,
        Command::Move(unit, to) if unit == uid => SelfPlayAction::Move {
            actor,
            cell: to.map(|n| n + OFFSET),
        },
        _ => return Err("Expected a maneuver by the active vehicle".into()),
    };
    let side = SelfPlaySide::Attack;
    let edges = self_play_candidates(c, board, side);
    let selected = edges
        .iter()
        .position(|e| e.action == action)
        .ok_or("Recorded maneuver is missing from the legal menu")?;
    let stock = self_play_maneuver_action(c, board)?;
    let stock = edges
        .iter()
        .position(|e| e.action == stock)
        .ok_or("Default maneuver is missing from the legal menu")?;
    let actions: Vec<_> = edges.iter().map(|e| e.action).collect();
    let input = board_teacher_input(c, board, side, actions.iter().copied());
    let phase = phase_teacher_input(c, board, side, &input)?;
    let branches = maneuver_branches(c, board, &edges)?;
    Ok(json!({
        "step": step, "actor":actor, "target_slot":target + 1, "stock": stock,
        "remaining":board.maneuvers_remaining(), "action":action,"selected":selected,
        "actions":actions, "phase_input": phase, "branches": branches,
    }))
}

// Features use only the post-volley position and the actual legal menu.
// The first column is the former mobility score, including the skip tie.
fn hyena_features(board: &Battle, i: usize, edges: &[SelfPlayEdge]) -> Vec<HyenaFeatures> {
    let actor = &board.units[i];
    let origin = actor.cell();
    let (friends, enemies) = self_play_sides(board, SelfPlaySide::Attack);
    let mut threats = SelfPlayThreats::default();
    threats.prepare(actor, enemies.iter().map(|&j| &board.units[j]));
    let hq = lab_headquarters(board);
    let targets: Vec<_> = board
        .units
        .iter()
        .filter(|u| u.hp > 0 && !u.damaged && u.player_target())
        .collect();
    let nearby: Vec<_> = friends
        .into_iter()
        .filter(|&j| j != i && cheb(origin, board.units[j].cell()) <= 5)
        .collect();
    edges
        .iter()
        .map(|edge| {
            let p = match edge.action {
                SelfPlayAction::Move { cell, .. } => cell,
                _ => origin,
            };
            let (risk, contact) = threats.evaluate(p);
            let hp = f64::from(actor.hp);
            let mut kills = 0;
            let mut reachable = 0;
            let mut closest = 12;
            let mut guns = 0;
            let mut mobile = 0;
            for &u in &targets {
                let distance = u.distance_from(p);
                closest = closest.min(distance);
                if actor.direct_fire_at(distance) {
                    reachable += 1;
                    if actor.damage_to(u) >= u.hp {
                        kills += 1;
                    }
                }
            }
            for &j in &enemies {
                let u = &board.units[j];
                if u.direct_fire_at(cheb(p, u.cell())) {
                    guns += 1;
                } else if u.can_move_and_attack() && u.attack_gap(cheb(p, u.cell())) <= u.speed {
                    mobile += 1;
                }
            }
            let hq_dist = hq.map_or(0, |u| u.distance_from(p));
            let support = nearby
                .iter()
                .filter(|&&j| cheb(p, board.units[j].cell()) <= 2)
                .count();
            let other = board.maneuvers_remaining() > 1;
            [
                edge.prior.ln(),
                f64::from(cheb(origin, p)) / 2.,
                f64::from(p == origin),
                (f64::from(risk) / hp).min(2.),
                f64::from(risk >= actor.hp),
                contact / 10.,
                f64::from(hq_dist.min(16)) / 8.,
                f64::from(hq.is_some() && actor.direct_fire_at(hq_dist)),
                f64::from(closest) / 8.,
                f64::from(reachable.min(6)) / 3.,
                f64::from(kills.min(3)),
                f64::from(guns.min(6)) / 3.,
                f64::from(mobile.min(6)) / 3.,
                support.min(6) as f64 / 3.,
                f64::from(other && p == origin),
                f64::from((risk > 0) && !other),
            ]
        })
        .collect()
}

fn hyena_select(
    c: &Config,
    board: &Battle,
    uid: &str,
    edges: &[SelfPlayEdge],
    controller: &HyenaController,
    actual_target: Option<usize>,
) -> Result<SelfPlayAction, String> {
    let actor = board.index(uid).ok_or("Missing maneuver actor")?;
    let request = &controller.trial;
    let features = (request.policy.is_some() || (actual_target.is_some() && request.collect))
        .then(|| hyena_features(board, actor, edges));
    let mut scores: Vec<_> = edges.iter().map(|edge| edge.prior).collect();
    if let Some(model) = &request.policy {
        for (score, row) in scores
            .iter_mut()
            .zip(features.as_ref().ok_or("Missing maneuver features")?)
        {
            *score = row.iter().zip(model.weights).map(|(x, w)| x * w).sum();
        }
    }
    let mut chosen = (0..scores.len())
        .min_by(|&a, &b| scores[b].total_cmp(&scores[a]))
        .ok_or("Empty maneuver menu")?;
    if let (Some(target), Some(log)) = (actual_target, &controller.log) {
        let observation = if request.branches {
            let side = SelfPlaySide::Attack;
            let input = board_teacher_input(c, board, side, edges.iter().map(|e| e.action));
            let phase = phase_teacher_input(c, board, side, &input)?;
            Some((json!(phase), maneuver_branches(c, board, edges)?))
        } else {
            None
        };
        let mut rows = log.lock().map_err(|_| "Maneuver log unavailable")?;
        if let Some(f) = &request.force
            && f.step == rows.len()
        {
            if actor != f.actor || edges[chosen].action != f.expected || f.action == f.expected {
                return Err("Changed maneuver intervention context".into());
            }
            chosen = edges
                .iter()
                .position(|e| e.action == f.action)
                .ok_or("Illegal maneuver intervention")?;
        }
        let u = &board.units[target];
        let mut row = json!({"actor":actor,"action":edges[chosen].action,"selected":chosen,
            "remaining":board.maneuvers_remaining(),"unit":u.kind=="unit","survived":u.hp>0 && !u.damaged});
        if request.collect {
            row["actions"] = json!(edges.iter().map(|e| e.action).collect::<Vec<_>>());
            row["features"] = json!(features);
        }
        if let Some((phase, branches)) = observation {
            row["target_slot"] = json!(target + 1);
            row["phase_input"] = phase;
            row["branches"] = branches;
        }
        rows.push(row);
    }
    Ok(edges[chosen].action)
}
