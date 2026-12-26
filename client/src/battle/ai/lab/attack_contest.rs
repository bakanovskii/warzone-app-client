// Isolated teacher experiment. The 4/4/12/12 counts describe allocation,
// never policy labels. Only the tournament runner may request this search.
#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum RaidAttackContest {
    Opening,
    RunnerUp,
    Third,
    Fourth,
    Whole,
}

impl RaidAttackContest {
    fn rank(self) -> usize {
        match self {
            Self::Opening | Self::Whole => 0,
            Self::RunnerUp => 1,
            Self::Third => 2,
            Self::Fourth => 3,
        }
    }
}

#[derive(Serialize, Default)]
struct RaidContestReport {
    decisions: usize,
    overrides: usize,
    opening: Vec<RaidContestEntry>,
}

#[derive(Serialize)]
struct RaidContestEntry {
    id: usize,
    action: SelfPlayAction,
    prior: f64,
    average: f64,
    visits: usize,
    reply_visits: usize,
    terminal: bool,
    inputs: Vec<f32>,
}

// Keep the highest prior for each target or moving actor. Shots from
// different actors remain distinct in the legal menu and the search tree.
fn raid_contest_candidates(board: &Battle, edges: &[SelfPlayEdge]) -> Option<[usize; 4]> {
    let n = board.units.len();
    let mut representatives = vec![None; 2 * n];
    let mut groups = [None; 4];
    let mut best = None;
    let prefer = |previous: &mut Option<usize>, i: usize| {
        if previous.is_none_or(|j| edges[i].prior >= edges[j].prior) {
            *previous = Some(i);
        }
    };
    for (i, edge) in edges.iter().enumerate() {
        prefer(&mut best, i);
        let (key, group) = match edge.action {
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => {
                let unit = &board.units[target];
                (
                    target,
                    if unit.id == 1000 {
                        0
                    } else if raid_payout_building(unit) {
                        1
                    } else {
                        2
                    },
                )
            }
            SelfPlayAction::Move { actor, .. } => (n + actor, 3),
            // Preserve ordinary cash-out decisions and quiet positions.
            SelfPlayAction::Finish => return None,
            SelfPlayAction::Hold => continue,
        };
        prefer(&mut representatives[key], i);
        prefer(&mut groups[group], i);
    }
    if groups[..3].iter().all(Option::is_none) {
        return None;
    }
    let mut selected = Vec::with_capacity(4);
    for i in best.into_iter().chain(groups.into_iter().flatten()) {
        if !selected.contains(&i) && selected.len() < 4 {
            selected.push(i);
        }
    }
    while selected.len() < 4 {
        let i = representatives
            .iter()
            .flatten()
            .copied()
            .filter(|i| !selected.contains(i))
            .max_by(|&a, &b| edges[a].prior.total_cmp(&edges[b].prior))?;
        selected.push(i);
    }
    selected.try_into().ok()
}

fn raid_contest_search(
    config: &Config,
    game: &mut RaidGame,
    root: &mut SelfPlayNode,
    models: (&LabSelfPlayValue, Option<&LabSelfPlayPolicy>),
    trial: RaidAttackContest,
    report: &mut RaidContestReport,
) -> Result<usize, String> {
    let side = SelfPlaySide::Attack;
    if root.visits != 0 || !root.ready || game.side != side {
        return Err("Attack contest requires a fresh attack root".into());
    }
    let board = &game.board;
    self_play_board_teacher(config, board, side, &mut root.edges, Some(models.0))?;
    let Some(mut order) = raid_contest_candidates(board, &root.edges) else {
        return raid_search_continue(config, board, side, root, &mut game.history, models, 32);
    };
    let mut search = raid_search_context(config, &mut game.history, models.0);
    search.reply_policy = models.1;
    for (count, extra) in [(4, 4), (2, 8)] {
        for &index in &order[..count] {
            for _ in 0..extra {
                root.visit(index, board, side, SELF_PLAY_DEPTH, &mut search)?;
            }
        }
        // Never promote an eliminated action based on a shorter sample.
        order[..count].sort_by(|&a, &b| {
            let (x, y) = (&root.edges[a], &root.edges[b]);
            y.average()
                .total_cmp(&x.average())
                .then(y.prior.total_cmp(&x.prior))
        });
    }
    report.decisions += 1;
    if game.plies == 0 {
        let position = SelfPlayPolicyPosition::new(board, side);
        let context = PolicyInputContext::new(ARCHIVED_ATTACK_POLICY, config, &position);
        for id in order {
            let edge = &root.edges[id];
            let (terminal, reply_visits) = match &edge.transition {
                Some(SelfPlayTransition::Terminal(_)) => (true, 0),
                Some(SelfPlayTransition::Position(child)) => (false, child.node.visits),
                None => return Err("Missing opening transition".into()),
            };
            report.opening.push(RaidContestEntry {
                id,
                action: edge.action,
                prior: edge.prior,
                average: edge.average(),
                visits: edge.visits,
                reply_visits,
                terminal,
                inputs: context.with_features(&position, edge.action, |f| f.to_vec()),
            });
        }
    }
    Ok(order[trial.rank()])
}
