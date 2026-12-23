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
        rows.push(row);
    }
    Ok(edges[chosen].action)
}
