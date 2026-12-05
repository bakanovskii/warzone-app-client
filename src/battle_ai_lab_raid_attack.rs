#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct RaidAttackPlan {
    target: Option<usize>,
    visited: BTreeSet<(usize, [i32; 2])>,
    health: i64,
    quiet_turns: usize,
}

#[derive(Clone, Copy)]
struct RaidAttackProposal {
    action: SelfPlayAction,
    target: usize,
    turns: usize,
    priority: f64,
}

impl RaidAttackPlan {
    fn choose(
        &mut self,
        config: &Config,
        board: &Battle,
        edges: &[SelfPlayEdge],
        baseline: usize,
    ) -> Result<usize, String> {
        self.observe(board);
        let score = board.pvp_score().ok_or("Missing raid score")?;
        let proposals = self.proposals(config, board, edges, board.own(), score);
        self.choose_from(config, board, edges, baseline, score, &proposals)
    }

    fn choose_from(
        &mut self,
        config: &Config,
        board: &Battle,
        edges: &[SelfPlayEdge],
        baseline: usize,
        current: crate::pvp::Score,
        proposals: &[RaidAttackProposal],
    ) -> Result<usize, String> {
        let original = edges[baseline].action;
        let mut after = board.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Attack, original)?;
        let finish = edges.iter().position(|edge| edge.action == SelfPlayAction::Finish);
        if original != SelfPlayAction::Finish
            && let Some(exit) = finish
            && (self_play_terminal(&after) == Some(-1.)
                || (after.result.is_none() && pvp_last_raider_kill(config, &after)?.is_some()))
        {
            self.target = None;
            return Ok(exit);
        }
        if original != SelfPlayAction::Finish
            && after
                .pvp_score()
                .is_some_and(|score| score.stars > current.stars)
        {
            self.target = None;
            return Ok(baseline);
        }

        let mut original_cost = None;
        for proposed in proposals.iter().take(3) {
            if proposed.action == original {
                self.target = Some(proposed.target);
                return Ok(baseline);
            }
            if original == SelfPlayAction::Finish && proposed.turns > 3 {
                continue;
            }
            let mut projected = board.clone();
            self_play_apply(
                config,
                &mut projected,
                SelfPlaySide::Attack,
                proposed.action,
            )?;
            let awarded = projected
                .pvp_score()
                .ok_or("Missing projected raid score")?;
            if self_play_terminal(&projected) == Some(1.)
                || (projected.result.is_none()
                    && awarded.stars == 3
                    && pvp_last_raider_kill(config, &projected)?.is_none())
            {
                self.target = None;
                return Ok(edges
                    .iter()
                    .position(|edge| edge.action == proposed.action)
                    .unwrap());
            }

            let cost = raid_reply_cost(config, board, &projected);
            let comparison =
                *original_cost.get_or_insert_with(|| raid_reply_cost(config, board, &after));
            if cost > comparison + 0.05 || (original == SelfPlayAction::Finish && cost > 0.) {
                continue;
            }
            // Trading the last raider for additional building damage loses all
            // earned stars. A payout already available at the root has priority.
            if board.pvp_can_finish() && projected.own().len() == 1 && cost >= 1. {
                continue;
            }
            self.target = (awarded.stars == current.stars).then_some(proposed.target);
            return Ok(edges
                .iter()
                .position(|edge| edge.action == proposed.action)
                .unwrap());
        }
        if self.quiet_turns >= 5
            && matches!(original, SelfPlayAction::Hold | SelfPlayAction::Move { .. })
            && let Some(exit) = finish
        {
            return Ok(exit);
        }
        self.target = None;
        Ok(baseline)
    }

    fn observe(&mut self, board: &Battle) {
        let health: i64 = board.units.iter().map(|u| i64::from(u.hp.max(0))).sum();
        if self.health != health {
            self.health = health;
            self.visited.clear();
            self.quiet_turns = 0;
        } else {
            self.quiet_turns += 1;
        }
        self.visited
            .extend(board.own().iter().map(|&i| (i, board.units[i].cell())));
    }

    fn proposals(
        &self,
        config: &Config,
        board: &Battle,
        edges: &[SelfPlayEdge],
        raiders: Vec<usize>,
        score: crate::pvp::Score,
    ) -> Vec<RaidAttackProposal> {
        self.proposals_toward(config, board, edges, raiders, score, |_| true)
    }

    fn proposals_toward(
        &self,
        config: &Config,
        board: &Battle,
        edges: &[SelfPlayEdge],
        mut raiders: Vec<usize>,
        score: crate::pvp::Score,
        allow_target: impl Fn(usize) -> bool,
    ) -> Vec<RaidAttackProposal> {
        let threshold = board
            .pvp
            .as_ref()
            .and_then(|arena| arena.destruction_percent)
            .unwrap_or(30);
        let to_threshold = (score.total * threshold as usize)
            .div_ceil(100)
            .saturating_sub(score.destroyed);
        let missing = if to_threshold == 0 {
            score.total - score.destroyed
        } else {
            to_threshold
        };
        let targets: Vec<_> = board
            .units
            .iter()
            .enumerate()
            .filter(|(index, unit)| {
                allow_target(*index)
                    && unit.hp > 0 && !unit.damaged && unit.player_target() && crate::pvp::eligible(unit)
            })
            .collect();
        if targets.is_empty() {
            return Vec::new();
        }
        raiders.retain(|&i| board.units[i].attack > 0);
        raiders.sort_unstable_by_key(|&i| {
            let unit = &board.units[i];
            let gap = targets
                .iter()
                .map(|(_, t)| (unit.distance_to(t) - unit.range()).max(0))
                .min()
                .unwrap();
            (2 * gap - unit.attack, i)
        });
        let (guards, guns) = board.attackers();
        let defenders: Vec<_> = guards
            .into_iter()
            .chain(guns)
            .map(|i| &board.units[i])
            .collect();
        let map = board.collisions(config);
        let mut proposals = Vec::new();
        for actor in raiders.into_iter().take(6) {
            let unit = &board.units[actor];
            let origin = unit.cell();
            let speed = unit.speed.clamp(0, 64) as usize;
            let distance = if unit.can_move_and_attack() {
                1
            } else {
                unit.distance
            }
            .clamp(0, 64);
            let mut risk_cache = vec![None; map.len()];
            let mut danger = |p: [i32; 2]| {
                *risk_cache[idx(p[0], p[1])].get_or_insert_with(|| {
                    let damage: i32 = defenders
                        .iter()
                        .filter(|u| cheb(u.cell(), p) <= u.distance)
                        .map(|u| u.damage_to(unit))
                        .sum();
                    (damage * 4 / unit.hp.max(1)).clamp(0, 12)
                })
            };
            let field = Field::new(
                &map,
                origin,
                board.movement_heavy(unit),
                if speed == 0 { 0 } else { 22 },
                &mut danger,
            );
            for &(target, building) in &targets {
                let volley = board
                    .own()
                    .into_iter()
                    .filter(|&i| {
                        i != actor
                            && board.units[i].distance_to(building) <= board.units[i].distance
                    })
                    .map(|i| board.units[i].damage_to(building))
                    .sum::<i32>()
                    + unit.damage_to(building);
                let shots = ((building.hp - 1) / volley.max(1) + 1) as usize;
                let direct = edges
                    .iter()
                    .filter_map(|edge| match edge.action {
                        SelfPlayAction::Shot {
                            actor: a,
                            target: t,
                        } if (a, t) == (actor, target) => Some((danger(origin), edge.action)),
                        SelfPlayAction::Charge {
                            actor: a,
                            target: t,
                            cell,
                        } if (a, t) == (actor, target) => Some((danger(cell), edge.action)),
                        _ => None,
                    })
                    .min_by_key(|(risk, _)| *risk);

                let (action, turns, risk) = if let Some((risk, action)) = direct {
                    (action, shots, f64::from(risk))
                } else if speed > 0 {
                    let [x, y] = building.cell();
                    let [w, h] = building.size();
                    let start_x = (x - w / 2 - distance).max(1);
                    let end_x = (x - w / 2 + w - 1 + distance).min(126);
                    let start_y = (y - h / 2 - distance).max(1);
                    let end_y = (y - h / 2 + h - 1 + distance).min(126);
                    let firing_cell = (start_x..=end_x)
                        .flat_map(|x| (start_y..=end_y).map(move |y| [x, y]))
                        .filter(|&p| {
                            Battle::free(&map, p) && field.cost[idx(p[0], p[1])] < i64::MAX
                        })
                        .min_by_key(|&p| field.cost[idx(p[0], p[1])]);
                    let Some(cell) = firing_cell else {
                        continue;
                    };
                    let Some(route) = field.route(cell) else {
                        continue;
                    };
                    let first = route
                        .iter()
                        .take(speed + 1)
                        .skip(1)
                        .rev()
                        .find_map(|&cell| {
                            if self.visited.contains(&(actor, cell)) || danger(cell) >= 4 {
                                return None;
                            }
                            let action = SelfPlayAction::Move { actor, cell };
                            edges
                                .iter()
                                .any(|edge| edge.action == action)
                                .then_some(action)
                        });
                    let Some(action) = first else {
                        continue;
                    };
                    let cost = field.cost[idx(cell[0], cell[1])];
                    let steps = route.len() - 1;
                    let travel = steps.div_ceil(speed);
                    (
                        action,
                        shots + travel,
                        (cost as f64 / 10. - steps as f64) / speed as f64,
                    )
                } else {
                    continue;
                };
                let objective = 1. / missing.max(1) as f64
                    + f64::from(building.id == 1000 && !score.headquarters);
                let retained = if self.target == Some(target) {
                    1.35
                } else {
                    1.
                };
                let priority = objective * retained / (1. + turns as f64 + risk * 0.65);
                proposals.push(RaidAttackProposal {
                    action,
                    target,
                    turns,
                    priority,
                });
            }
        }
        proposals.sort_by(|a, b| b.priority.total_cmp(&a.priority));
        let mut actions = Vec::new();
        proposals.retain(|p| {
            if actions.contains(&p.action) {
                false
            } else {
                actions.push(p.action);
                true
            }
        });
        proposals
    }
}

// Use the native legal charge cells and the same stationary support as the
// defence transition. All shooters in a reply hit a single raider.
fn raid_reply_cost(config: &Config, before: &Battle, projected: &Battle) -> f64 {
    if self_play_terminal(projected) == Some(1.) {
        return 0.;
    }
    let (guards, guns) = projected.attackers();
    let defenders: Vec<_> = guards.into_iter().chain(guns).collect();
    let mut volleys = vec![0; projected.units.len()];
    for target in projected.own() {
        let victim = &projected.units[target];
        volleys[target] = defenders
            .iter()
            .map(|&i| &projected.units[i])
            .filter(|u| u.distance_to(victim) <= u.distance)
            .map(|u| u.damage_to(victim))
            .sum();
    }
    let best = self_play_action_candidates(config, projected, SelfPlaySide::Defence, false)
        .into_iter()
        .filter_map(|edge| {
            let (SelfPlayAction::Shot { actor, target }
            | SelfPlayAction::Charge { actor, target, .. }) = edge.action
            else {
                return None;
            };
            let guard = &projected.units[actor];
            let unit = &projected.units[target];
            let damage = volleys[target]
                + if guard.distance_to(unit) > guard.distance {
                    guard.damage_to(unit)
                } else {
                    0
                };
            Some(if damage >= unit.hp {
                1. + lab_value(unit) / 16.
            } else {
                f64::from(damage) / 16.
            })
        })
        .fold(0., f64::max);
    let enemy_loss: f64 = defenders
        .iter()
        .map(|&i| (lab_value(&before.units[i]) - lab_value(&projected.units[i])).max(0.))
        .sum::<f64>()
        + before
            .attackers()
            .0
            .into_iter()
            .filter(|&i| projected.units[i].hp <= 0)
            .map(|i| lab_value(&before.units[i]))
            .sum::<f64>();
    best - 0.5 * enemy_loss / 16.
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabRaidAttackGate {
    format: String,
    weights: Vec<f64>,
    bias: f64,
}

impl LabRaidAttackGate {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        let gate: Self = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if gate.format != "warzone-raid-attack-gate-v1"
            || gate.weights.len() != PVP_VALUE_BASE
            || !gate
                .weights
                .iter()
                .chain([&gate.bias])
                .all(|w| w.is_finite())
        {
            return Err("Invalid raid attack gate".into());
        }
        Ok(gate)
    }

    fn use_plan(&self, board: &Battle, value: &LabSelfPlayValue) -> bool {
        let inputs = self_play_reply_value_inputs(board, SelfPlaySide::Attack, value);
        self.weights
            .iter()
            .zip(inputs)
            .fold(self.bias, |sum, (w, x)| sum + w * x)
            > 0.
    }
}

pub enum LabRaidAttackMode<'a> {
    Teacher,
    Student(&'a LabSelfPlayPolicy),
    Gate(&'a LabRaidAttackGate),
    Openings,
}

pub fn evaluate_raid_attack_plans(
    scene: &crate::Scene,
    source: impl std::io::BufRead,
    mut output: impl std::io::Write,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    mode: LabRaidAttackMode<'_>,
) -> Result<(), String> {
    let mut config = raid_experiment_config(scene)?;
    let io_error = |error: std::io::Error| error.to_string();
    for line in source.lines() {
        let LabRaidStart {
            raid,
            mission,
            position,
        } = serde_json::from_str(&line.map_err(io_error)?).map_err(|error| error.to_string())?;
        if mission.mission != position.mission
            || position.phase != "battle"
            || position.energy != 0
            || position.pvp.is_none()
            || position.result.is_some()
            || !position.queue.is_empty()
            || position.own().is_empty()
        {
            return Err(format!(
                "Raid {raid} needs a complete post-Start PvP deployment"
            ));
        }
        if matches!(mode, LabRaidAttackMode::Openings) {
            let features = self_play_reply_value_inputs(&position, SelfPlaySide::Attack, models.0);
            writeln!(output, "{}", json!({ "raid": raid, "features": features }))
                .map_err(io_error)?;
            continue;
        }
        config
            .missions
            .insert(position.mission.clone(), mission.into());
        let baseline = play_raid_attack(&config, position.clone(), models, models.1, false)?;
        let (name, policy, planning) = match mode {
            LabRaidAttackMode::Teacher => ("teacher", models.1, true),
            LabRaidAttackMode::Student(policy) => ("student", policy, false),
            LabRaidAttackMode::Gate(gate) => ("gate", models.1, gate.use_plan(&position, models.0)),
            LabRaidAttackMode::Openings => unreachable!(),
        };
        let candidate = if name == "gate" && !planning {
            baseline.clone()
        } else {
            play_raid_attack(&config, position, models, policy, planning)?
        };
        writeln!(
            output,
            "{}",
            json!({ "raid": raid, "baseline": baseline, name: candidate })
        )
        .map_err(io_error)?;
    }
    output.flush().map_err(io_error)
}

fn play_raid_attack(
    config: &Config,
    mut board: Battle,
    models: (&LabSelfPlayValue, &LabSelfPlayPolicy),
    attack_policy: &LabSelfPlayPolicy,
    planning: bool,
) -> Result<Value, String> {
    let mut planner = RaidAttackPlan::default();
    let mut history = BTreeMap::<SelfPlayPosition, u8>::new();
    let mut subtree = SelfPlayNode::default();
    let mut rng = SelfPlayRng(0);
    let mut labels = Vec::new();
    let mut plies = 0;
    let mut side = SelfPlaySide::Attack;
    let end = loop {
        let count = history.entry(self_play_position(&board, side)).or_default();
        *count += 1;
        if let Some(stop) = RaidStop::at(&board, plies, 200, *count) {
            break stop;
        }
        let policy = if side == SelfPlaySide::Attack {
            attack_policy
        } else {
            models.1
        };
        let (mut root, _) =
            self_play_root(config, &board, side, subtree, Some(policy), false, &mut rng);
        self_play_board_teacher(config, &board, side, &mut root.edges, Some(models.0))?;
        let mut search = SelfPlaySearch {
            config,
            history: &mut history,
            value: Some(models.0),
            reply_policy: None,
            gumbel_interior: false,
            verify_replies: false,
            solve_terminal: false,
            depth_limit: SELF_PLAY_DEPTH,
            depth_trace: None,
            recorded_history: None,
        };
        for _ in 0..96 {
            root.search(&board, side, SELF_PLAY_DEPTH, &mut search)?;
        }
        let baseline = self_play_tempo_choice(
            config,
            side,
            &root,
            root.select(false, &mut rng),
            Some(models.0),
        );
        let chosen = if planning && side == SelfPlaySide::Attack {
            planner.choose(config, &board, &root.edges, baseline)?
        } else {
            baseline
        };
        let action = root.edges[chosen].action;
        if chosen != baseline {
            let position = SelfPlayPolicyPosition::new(&board, side);
            let inputs = PolicyInputContext::new(&attack_policy.format, config, &position);
            let actions = [action, root.edges[baseline].action];
            labels.push(json!({
                "ply": plies, "actions": actions, "goal": planner.target,
                "features": actions.map(|a| inputs.with_features(&position, a, |x| x.to_vec())),
            }));
        }
        self_play_apply(config, &mut board, side, action)?;
        board.visuals.clear();
        board.log.clear();
        subtree = match root.edges[chosen].transition.take() {
            Some(SelfPlayTransition::Position(mut child)) if models.0.teacher_worker.is_none() => {
                child.node.reset_search();
                child.node
            }
            _ => SelfPlayNode::default(),
        };
        side = side.other();
        plies += 1;
    };
    let (stars, honor) =
        self_play_pvp_settlement(config, &board).ok_or("Missing final raid score")?;
    Ok(
        json!({ "stars": stars, "honor": honor, "termination": end.label(), "plies": plies, "decisions": labels,
            "payout": raid_official_payout(config, &board),
            "available_payout": raid_available_payout(config, &board, side) }),
    )
}
