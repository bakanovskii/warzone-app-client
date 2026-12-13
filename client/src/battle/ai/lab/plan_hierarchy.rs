// Laboratory-only second stage. The first search and the compact model nominate
// plans. Keep the tree so that their actual moves can receive a reply search.
#[derive(Clone, Copy, Debug)]
struct RaidPlanHierarchy {
    visits: usize,
    width: usize,
    through: i32,
    margin: f64,
}

impl RaidSiegeModel {
    pub fn use_lab_plan_hierarchy(
        &mut self,
        visits: usize,
        width: usize,
        through: i32,
        margin: f64,
    ) -> Result<(), String> {
        if !(6..=128).contains(&visits)
            || !visits.is_multiple_of(2)
            || !(1..=8).contains(&width)
            || !(1..=640).contains(&through)
            || !(0.0..=2.0).contains(&margin)
        {
            return Err("Plan hierarchy needs an even budget 6–128, width 1–8, horizon 1–640 and margin 0–2".into());
        }
        self.lab_plan_hierarchy = Some(RaidPlanHierarchy {
            visits,
            width,
            through,
            margin,
        });
        Ok(())
    }
}

struct RaidPlanBranch {
    course: DefenceCourse,
    prior: f64,
    moves: Vec<usize>,
    pairs: usize,
    total: f64,
}

// Nearby destinations keep the actor and route. Stationary shots keep
// the target and let the search choose who fires.
fn raid_same_plan(a: SelfPlayAction, b: SelfPlayAction) -> bool {
    use SelfPlayAction::*;
    match (a, b) {
        (
            Move { actor, cell },
            Move {
                actor: other,
                cell: to,
            },
        ) => actor == other && cheb(cell, to) == 1,
        (
            Charge {
                actor,
                cell,
                target,
            },
            Charge {
                actor: other,
                cell: to,
                target: victim,
            },
        ) => actor == other && victim == target && cheb(cell, to) == 1,
        (Shot { target, .. }, Shot { target: victim, .. }) => target == victim,
        _ => false,
    }
}

impl RaidPlanBranch {
    fn next(&self, edges: &[SelfPlayEdge]) -> usize {
        // Visit the nominated move first. Open one more choice after 1, 4,
        // 9, ... pairs of simulations in this plan.
        let width = 1 + self.pairs.isqrt();
        let available = &self.moves[..width.min(self.moves.len())];
        let mass = available.iter().map(|&i| edges[i].prior).sum::<f64>();
        let score = |i: usize| {
            let edge = &edges[i];
            if edge.visits == 0 {
                return f64::INFINITY;
            }
            edge.average()
                + (1. + self.pairs as f64).sqrt() * edge.prior / (mass * (edge.visits + 1) as f64)
        };
        *available
            .iter()
            .max_by(|&&i, &&j| score(i).total_cmp(&score(j)))
            .unwrap()
    }
}

impl RaidPlanHierarchy {
    fn branches(
        &self,
        edges: &[SelfPlayEdge],
        mut plans: Vec<(DefenceCourse, usize, f64)>,
        baseline: usize,
    ) -> Vec<RaidPlanBranch> {
        plans.sort_by(|a, b| b.2.total_cmp(&a.2));
        // Retain the top learned choice, the PUCT winner, and one challenger.
        if let Some(i) = plans.iter().position(|v| v.1 == baseline)
            && i >= 3
        {
            plans.swap(i, 2);
        }
        plans.truncate(3);
        let max = plans[0].2;
        let mass: f64 = plans.iter().map(|p| (p.2 - max).exp()).sum();
        let mut used: BTreeSet<_> = plans.iter().map(|p| p.1).collect();
        let mut branches = Vec::new();
        for (course, anchor, logit) in plans {
            let mut moves = vec![anchor];
            if self.width > 1 {
                let mut variants: Vec<_> = edges
                    .iter()
                    .enumerate()
                    .filter(|(i, e)| {
                        !used.contains(i) && raid_same_plan(edges[anchor].action, e.action)
                    })
                    .map(|(i, _)| i)
                    .collect();
                variants.sort_by(|&a, &b| edges[b].prior.total_cmp(&edges[a].prior));
                moves.extend(variants.into_iter().take(self.width - 1));
                used.extend(moves.iter().copied());
            }
            branches.push(RaidPlanBranch {
                course,
                prior: (logit - max).exp() / mass,
                moves,
                pairs: 0,
                total: 0.,
            });
        }
        branches
    }

    fn search(
        &self,
        game: &RaidGame,
        root: &mut SelfPlayNode,
        search: &mut SelfPlaySearch<'_>,
        model: &LabRaidOutcomeModel,
        baseline: usize,
        retained: Option<DefenceCourse>,
    ) -> Result<(DefenceCourse, usize), String> {
        let plans = raid_plan_policy_inputs(
            search.config,
            game,
            &root.edges,
            baseline,
            retained,
            model.has_hq_shortlist(),
        )?
        .into_iter()
        .map(|(course, index, input)| (course, index, model.logits(input.iter())[0]))
        .collect();
        let mut branches = self.branches(&root.edges, plans, baseline);
        let mut best = (branches[0].course, branches[0].moves[0]);
        for round in 0..self.visits / 2 {
            let score = |branch: &RaidPlanBranch| {
                branch.total / branch.pairs.max(1) as f64
                    + branch.prior * (round as f64).sqrt() / (1 + branch.pairs) as f64
            };
            let index = if round < branches.len() {
                round
            } else {
                branches
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| score(a).total_cmp(&score(b)))
                    .unwrap()
                    .0
            };
            let branch = &mut branches[index];
            let edge = branch.next(&root.edges);
            // The first expansion can end at the afterstate. A second visit
            // lets the attacker answer unless the branch has already ended.
            for _ in 0..2 {
                let result = root.visit(edge, &game.board, game.side, SELF_PLAY_DEPTH, search)?;
                branch.total += 0.5 * game.side.sign() * result;
            }
            branch.pairs += 1;
        }
        let mut cutoff = root.edges[best.1].average() + self.margin;
        for branch in branches {
            for index in branch.moves {
                let edge = &root.edges[index];
                if edge.visits >= 2 && edge.average() > cutoff {
                    best = (branch.course, index);
                    cutoff = edge.average();
                }
            }
        }
        Ok(best)
    }
}

#[cfg(test)]
mod plan_hierarchy_tests {
    use super::*;
    use SelfPlayAction::{Charge, Move, Shot};

    #[test]
    fn disabled_by_default_and_rejects_unpaired_budgets() {
        let mut model = RaidSiegeModel::from_checkpoints(
            include_bytes!("../../../../../server/models/siege-mini-v2/value.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/policy.json"),
            include_bytes!("../../../../../server/models/siege-mini-v2/plan.json"),
        )
        .unwrap();
        assert!(model.lab_plan_hierarchy.is_none());
        for (n, w, t, m) in [
            (4, 2, 16, 0.),
            (7, 1, 16, 0.),
            (8, 0, 16, 0.),
            (8, 2, 0, 0.),
            (8, 2, 16, f64::NAN),
        ] {
            assert!(model.use_lab_plan_hierarchy(n, w, t, m).is_err());
        }
        model.use_lab_plan_hierarchy(12, 2, 16, 0.03).unwrap();
    }

    #[test]
    fn widening_keeps_targets_and_actor_routes() {
        let charge = |actor, target, x| Charge {
            actor,
            target,
            cell: [x, 30],
        };
        let a = charge(0, 4, 30);
        assert!(raid_same_plan(a, charge(0, 4, 31)));
        assert!(!raid_same_plan(a, charge(1, 4, 31)));
        assert!(!raid_same_plan(a, charge(0, 5, 31)));
        assert!(!raid_same_plan(a, charge(0, 4, 32)));
        assert!(raid_same_plan(
            Shot {
                actor: 0,
                target: 4
            },
            Shot {
                actor: 1,
                target: 4
            }
        ));
        assert!(!raid_same_plan(
            a,
            Shot {
                actor: 0,
                target: 4
            }
        ));
    }

    #[test]
    fn preserve_puct_and_explore_the_plan_before_its_neighbours() {
        let settings = RaidPlanHierarchy {
            width: 3,
            visits: 12,
            through: 16,
            margin: 0.,
        };
        let mut edges = [30, 31, 37, 42, 29].map(|x| {
            SelfPlayEdge::new(
                Move {
                    actor: 1,
                    cell: [x, 20],
                },
                0.,
            )
        });
        let plans = (0..4)
            .map(|i| (DefenceCourse::Tactical, i, 1000. - i as f64))
            .collect();
        let mut branches = settings.branches(&edges, plans, 3);
        assert_eq!(branches.len(), 3);
        assert_eq!(branches[0].moves, [0, 4]);
        assert_eq!(branches[1].moves, [1]);
        assert_eq!(branches[2].moves, [3]);
        assert!((branches.iter().map(|b| b.prior).sum::<f64>() - 1.).abs() < 1e-10);
        assert_eq!(branches[0].next(&edges), 0);
        edges[0].visits = 2;
        branches[0].pairs = 1;
        assert_eq!(branches[0].next(&edges), 4);
    }
}
