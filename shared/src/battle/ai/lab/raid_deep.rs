const RAID_DEEP_TRANSITIONS: usize = 2_048;
const RAID_DEEP_ROOT_WIDTH: usize = 10;
const RAID_DEEP_WIDTH: usize = 6;

#[derive(Default, Serialize)]
struct RaidDeepStats {
    calls: usize,
    transitions: usize,
    budget_hits: usize,
    complete_depths: [usize; 5],
}

struct RaidDeepNode {
    board: Battle,
    side: SelfPlaySide,
    value: Option<f64>,
    edges: Option<Vec<RaidDeepEdge>>,
    preferred: Option<SelfPlayAction>,
}

struct RaidDeepEdge {
    action: SelfPlayAction,
    child: Option<(SelfPlayPosition, Box<RaidDeepNode>)>,
}

impl RaidDeepNode {
    fn new(board: Battle, side: SelfPlaySide) -> Self {
        Self {
            board,
            side,
            value: None,
            edges: None,
            preferred: None,
        }
    }

    fn set_actions(&mut self, actions: Vec<SelfPlayAction>) {
        self.edges = Some(
            actions
                .into_iter()
                .map(|action| RaidDeepEdge {
                    action,
                    child: None,
                })
                .collect(),
        );
    }
}

fn raid_deep_action_kind(board: &Battle, action: SelfPlayAction) -> (u8, usize) {
    match action {
        SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
            (u8::from(board.units[target].kind != "unit"), target)
        }
        SelfPlayAction::Move { actor, .. } => (2, actor),
        SelfPlayAction::Hold => (3, 0),
        SelfPlayAction::Finish => (4, 0),
    }
}

fn raid_deep_actions(
    board: &Battle,
    edges: &[SelfPlayEdge],
    seeds: impl IntoIterator<Item = usize>,
    width: usize,
) -> Vec<SelfPlayAction> {
    let mut ranked: Vec<_> = (0..edges.len())
        .filter(|&i| edges[i].action != SelfPlayAction::Finish)
        .collect();
    ranked.sort_unstable_by(|&a, &b| {
        edges[b]
            .visits
            .cmp(&edges[a].visits)
            .then(edges[b].prior.total_cmp(&edges[a].prior))
            .then(a.cmp(&b))
    });
    let mut selected = Vec::with_capacity(width);
    for i in seeds {
        if !selected.contains(&edges[i].action) {
            selected.push(edges[i].action);
        }
    }
    for kind in 0..4 {
        if !selected
            .iter()
            .any(|&action| raid_deep_action_kind(board, action).0 == kind)
            && let Some(&i) = ranked
                .iter()
                .find(|&&i| raid_deep_action_kind(board, edges[i].action).0 == kind)
        {
            selected.push(edges[i].action);
        }
    }
    for &i in &ranked {
        if selected.len() >= width {
            break;
        }
        let action = edges[i].action;
        if !selected.iter().any(|&known| {
            raid_deep_action_kind(board, known) == raid_deep_action_kind(board, action)
        }) {
            selected.push(action);
        }
    }
    for i in ranked {
        if selected.len() >= width {
            break;
        }
        if !selected.contains(&edges[i].action) {
            selected.push(edges[i].action);
        }
    }
    selected.truncate(width);
    selected
}

fn raid_deep_in_contact(board: &Battle) -> bool {
    let (guards, guns) = board.attackers();
    let headquarters = lab_headquarters(board);
    board.own().into_iter().any(|actor| {
        let unit = &board.units[actor];
        headquarters.is_some_and(|hq| {
            unit.damage_to(hq) > 0 && unit.attack_gap(unit.distance_to(hq)) <= unit.speed
        }) || guards.iter().chain(&guns).any(|&target| {
            let guard = &board.units[target];
            let gap = unit.distance_to(guard);
            (unit.damage_to(guard) > 0 && unit.attack_at(gap))
                || (guard.damage_to(unit) > 0 && guard.attack_at(gap))
        })
    })
}

fn raid_deep_unsettled(board: &Battle) -> bool {
    self_play_under_pressure(board, SelfPlaySide::Attack)
        || self_play_under_pressure(board, SelfPlaySide::Defence)
        || board.pvp_score().is_some_and(|score| {
            let threshold = board
                .pvp
                .as_ref()
                .and_then(|pvp| pvp.destruction_percent)
                .unwrap_or(30);
            let raiders = board.own();
            board.units.iter().any(|building| {
                if building.hp <= 0 || !building.player_target() || !crate::pvp::eligible(building)
                {
                    return false;
                }
                let mut next = score;
                next.record_destroyed(building, threshold);
                next.stars > score.stars
                    && raiders
                        .iter()
                        .map(|&i| &board.units[i])
                        .filter(|unit| unit.direct_fire_at(unit.distance_to(building)))
                        .map(|unit| unit.damage_to(building))
                        .sum::<i32>()
                        >= building.hp
            })
        })
}

#[derive(Clone, Copy)]
struct RaidDeepDepth {
    plies: usize,
    can_extend: bool,
    extension: bool,
}

struct RaidDeepSearch<'a> {
    config: &'a Config,
    value: Option<&'a LabSelfPlayValue>,
    history: &'a BTreeMap<SelfPlayPosition, u8>,
    remaining: usize,
    opening: bool,
}

impl RaidDeepSearch<'_> {
    fn estimate(&self, node: &mut RaidDeepNode) -> f64 {
        *node.value.get_or_insert_with(|| {
            let stock = self_play_estimate(self.config, &node.board, node.side, self.value);
            if self.opening {
                raid_opening_estimate(self.config, &node.board, node.side, stock)
            } else {
                stock
            }
        })
    }

    fn visit(
        &mut self,
        node: &mut RaidDeepNode,
        mut depth: RaidDeepDepth,
        (mut alpha, mut beta): (f64, f64),
        path: &mut Vec<SelfPlayPosition>,
    ) -> Result<Option<f64>, String> {
        if let Some(terminal) = self_play_search_terminal(self.config, &node.board) {
            return Ok(Some(terminal));
        }
        if depth.plies == 0 {
            if !(depth.can_extend && raid_deep_unsettled(&node.board)) {
                return Ok(Some(self.estimate(node)));
            }
            depth = RaidDeepDepth {
                plies: 2,
                can_extend: false,
                extension: true,
            };
        }

        let maximize = node.side == SelfPlaySide::Attack;
        let mut best = if maximize {
            raid_available_payout(self.config, &node.board, node.side)
                .map_or(f64::NEG_INFINITY, |payout| {
                    raid_search_payout(self.config, &node.board, payout)
                })
        } else {
            f64::INFINITY
        };
        if maximize {
            alpha = alpha.max(best);
            if alpha >= beta {
                return Ok(Some(best));
            }
        }
        if node.edges.is_none() {
            let edges = self_play_candidates(self.config, &node.board, node.side);
            let seeds = if self.opening && maximize {
                raid_opening_attack_seeds(&node.board, &edges)
            } else {
                Vec::new()
            };
            node.set_actions(raid_deep_actions(
                &node.board,
                &edges,
                seeds,
                RAID_DEEP_WIDTH,
            ));
        }
        let edges = node.edges.as_mut().unwrap();
        let width = if depth.extension {
            edges.len().min(4)
        } else {
            edges.len()
        };
        let mut order: Vec<_> = (0..width).collect();
        if let Some(index) = edges[..width]
            .iter()
            .position(|edge| Some(edge.action) == node.preferred)
        {
            order.swap(0, index);
        }
        depth.plies -= 1;
        let mut preferred = None;
        for index in order {
            let edge = &mut edges[index];
            if edge.child.is_none() {
                if self.remaining == 0 {
                    return Ok(None);
                }
                self.remaining -= 1;
                let mut board = node.board.clone();
                self_play_apply(self.config, &mut board, node.side, edge.action)?;
                board.visuals.clear();
                board.log.clear();
                let side = node.side.other();
                let key = self_play_position(&board, side);
                edge.child = Some((key, Box::new(RaidDeepNode::new(board, side))));
            }
            let (key, child) = edge.child.as_mut().unwrap();
            let occurrences = usize::from(self.history.get(key).copied().unwrap_or(0))
                + path.iter().filter(|&earlier| earlier == key).count();
            let score = if occurrences >= 2 && self_play_terminal(&child.board).is_none() {
                self.estimate(child)
            } else {
                path.push(key.clone());
                let score = self.visit(child, depth, (alpha, beta), path)?;
                path.pop();
                let Some(score) = score else { return Ok(None) };
                score
            };
            if (maximize && score > best) || (!maximize && score < best) {
                preferred = Some(edge.action);
                best = score;
            }
            if maximize {
                alpha = alpha.max(best);
            } else {
                beta = beta.min(best);
            }
            if alpha >= beta {
                break;
            }
        }
        node.preferred = preferred;
        Ok(Some(best))
    }
}

fn raid_deep_choice(
    RaidSearch {
        config,
        value,
        game,
    }: RaidSearch<'_>,
    edges: &[SelfPlayEdge],
    puct: usize,
    incumbent: usize,
    retained: Option<DefenceCourse>,
    stats: &mut RaidDeepStats,
) -> Result<usize, String> {
    if edges.len() <= 1
        || !raid_deep_in_contact(&game.board)
        || (game.board.own().len() == 1 && pvp_last_raider_kill(config, &game.board)?.is_some())
    {
        return Ok(incumbent);
    }

    let courses = raid_defence_courses(config, game, edges, puct, retained)?;
    let seeds = [incumbent, puct]
        .into_iter()
        .chain(courses.into_iter().map(|(_, i)| i));
    let mut root = RaidDeepNode::new(game.board.clone(), SelfPlaySide::Defence);
    root.set_actions(raid_deep_actions(
        &game.board,
        edges,
        seeds,
        RAID_DEEP_ROOT_WIDTH,
    ));
    let mut search = RaidDeepSearch {
        config,
        value: Some(value),
        history: &game.history,
        remaining: RAID_DEEP_TRANSITIONS,
        opening: false,
    };
    let mut action = edges[incumbent].action;
    let mut completed = 0;
    for plies in [2, 4, 6, 8] {
        let depth = RaidDeepDepth {
            plies,
            can_extend: plies >= 4,
            extension: false,
        };
        if search
            .visit(
                &mut root,
                depth,
                (f64::NEG_INFINITY, f64::INFINITY),
                &mut Vec::new(),
            )?
            .is_none()
        {
            stats.budget_hits += 1;
            break;
        }
        completed = plies;
        if let Some(preferred) = root.preferred {
            action = preferred;
        }
    }
    stats.calls += 1;
    stats.transitions += RAID_DEEP_TRANSITIONS - search.remaining;
    stats.complete_depths[completed / 2] += 1;
    Ok(edges
        .iter()
        .position(|edge| edge.action == action)
        .expect("Deep search uses the supplied root actions"))
}

// Keep separate reply lines for taking the headquarters, destroying other
// buildings, and fighting the garrison. Stock priors may rank one far below
// the others even when it changes the official payout.
fn raid_opening_attack_seeds(board: &Battle, edges: &[SelfPlayEdge]) -> Vec<usize> {
    [0, 1, 2]
        .into_iter()
        .filter_map(|kind| {
            raid_best_edge(edges, |action| {
                let target = match action {
                    SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
                        &board.units[target]
                    }
                    _ => return false,
                };
                match kind {
                    0 => target.id == 1000,
                    1 => target.id != 1000 && crate::pvp::eligible(target),
                    _ => target.kind == "unit",
                }
            })
        })
        .collect()
}

fn raid_opening_fire_pressure(board: &Battle, shooters: &[usize], target: &Unit) -> f64 {
    let damage = shooters
        .iter()
        .map(|&index| {
            let shooter = &board.units[index];
            let gap = shooter.direct_fire_gap(shooter.distance_to(target));
            let approach_turns = f64::from(gap) / f64::from(shooter.speed.max(1));
            f64::from(shooter.damage_to(target)) / (1. + approach_turns).powi(2)
        })
        .sum::<f64>();
    (damage / f64::from(target.hp.max(1))).clamp(0., 1.)
}

fn raid_opening_estimate(config: &Config, board: &Battle, side: SelfPlaySide, stock: f64) -> f64 {
    let raiders = board.own();
    let (mut defenders, guns) = board.attackers();
    defenders.extend(guns);
    let pressure = |shooters: &[usize], targets: &[usize]| {
        targets
            .iter()
            .map(|&i| raid_opening_fire_pressure(board, shooters, &board.units[i]))
            .fold(0., f64::max)
    };
    let hq = lab_headquarters(board).map_or(1., |hq| {
        let damage = 1. - f64::from(hq.hp) / f64::from(hq.hp_max.max(1));
        damage + (1. - damage) * raid_opening_fire_pressure(board, &raiders, hq)
    });
    let estimate = (0.78 * stock
        + 0.10 * self_play_material(board)
        + 0.12 * (pressure(&raiders, &defenders) - pressure(&defenders, &raiders))
        + 0.10 * hq
        - 0.05)
        .clamp(-0.99, 0.99);
    raid_available_payout(config, board, side).map_or(estimate, |payout| {
        estimate.max(raid_search_payout(config, board, payout))
    })
}

fn raid_early_teacher_choice(
    config: &Config,
    value: &LabSelfPlayValue,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    incumbent: usize,
    puct: usize,
) -> Result<usize, String> {
    if edges.len() <= 1 || pvp_last_raider_kill(config, &game.board)?.is_some() {
        return Ok(incumbent);
    }

    // Measure every offered root move, including zero-visit moves. Keep both
    // existing decisions and retain diverse moving units and shot targets.
    let mut ranked = Vec::with_capacity(edges.len());
    for (index, edge) in edges.iter().enumerate() {
        let mut after = game.board.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Defence, edge.action)?;
        let attack = SelfPlaySide::Attack;
        let cost = self_play_search_terminal(config, &after).unwrap_or_else(|| {
            let stock = self_play_estimate(config, &after, attack, Some(value));
            raid_opening_estimate(config, &after, attack, stock)
        });
        ranked.push((index, cost));
    }
    ranked.sort_by(|&(a, cost_a), &(b, cost_b)| {
        cost_a
            .total_cmp(&cost_b)
            .then(edges[b].compare(&edges[a]))
            .then(a.cmp(&b))
    });
    let mut seeds = vec![incumbent, puct];
    let mut used = BTreeSet::new();
    for &(index, _) in &ranked {
        if used.insert(raid_deep_action_kind(&game.board, edges[index].action)) {
            seeds.push(index);
        }
        if used.len() == 8 {
            break;
        }
    }
    seeds.extend(ranked.iter().map(|&(index, _)| index));
    let mut root = RaidDeepNode::new(game.board.clone(), SelfPlaySide::Defence);
    root.set_actions(raid_deep_actions(&game.board, edges, seeds, 12));
    let mut search = RaidDeepSearch {
        config,
        value: Some(value),
        history: &game.history,
        remaining: 1_024,
        opening: true,
    };
    let mut action = edges[incumbent].action;
    let mut path = vec![self_play_position(&game.board, SelfPlaySide::Defence)];
    for plies in [2, 4, 6] {
        let depth = RaidDeepDepth {
            plies,
            can_extend: plies >= 4,
            extension: false,
        };
        if search
            .visit(
                &mut root,
                depth,
                (f64::NEG_INFINITY, f64::INFINITY),
                &mut path,
            )?
            .is_none()
        {
            break;
        }
        action = root.preferred.unwrap_or(action);
    }
    edges
        .iter()
        .position(|edge| edge.action == action)
        .ok_or("Opening teacher returned an unknown root action".into())
}
