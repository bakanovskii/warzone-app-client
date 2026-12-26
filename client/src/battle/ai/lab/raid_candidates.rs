type RaidCandidateReview<'a> = dyn FnMut(serde_json::Value) -> Result<Option<usize>, String> + 'a;

// Different firing units can start the very same volley. Keep their legal
// actions in PUCT but spend the reserved visits on distinct tactical choices.
fn raid_candidate_group(action: SelfPlayAction) -> (u8, usize) {
    match action {
        SelfPlayAction::Move { actor, .. } => (0, actor),
        SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. } => (1, target),
        SelfPlayAction::Hold => (2, 0),
        SelfPlayAction::Finish => (3, 0),
    }
}

impl RaidAttackSession {
    fn refine_destination(
        &self,
        board: &Battle,
        root: &SelfPlayNode,
        winner: usize,
        choose: &mut RaidCandidateReview<'_>,
    ) -> Result<usize, String> {
        let edges = &root.edges;
        let SelfPlayAction::Move { actor, .. } = edges[winner].action else {
            return Ok(winner);
        };
        let same_mover = |i: usize| {
            matches!(edges.get(i).map(|e| e.action),
                Some(SelfPlayAction::Move { actor: other, .. }) if actor == other)
        };
        if !(0..edges.len()).any(|i| i != winner && same_mover(i)) {
            return Ok(winner);
        }
        let c = &self.config;
        let side = SelfPlaySide::Attack;
        let input = board_teacher_input(c, board, side, edges.iter().map(|e| e.action));
        let phase = phase_teacher_input(c, board, side, &input)?;
        let selected = choose(serde_json::json!({
            "input": phase, "winner": winner, "budget": root.visits,
            "visits": edges.iter().enumerate()
                .filter(|(i,e)| e.visits > 0 && same_mover(*i))
                .map(|(i,e)| [i,e.visits]).collect::<Vec<_>>(),
        }))?
        .unwrap_or(winner);
        if !same_mover(selected) {
            return Err("Destination must belong to the selected mover".into());
        }
        Ok(selected)
    }

    fn search_candidates(
        &mut self,
        board: &Battle,
        value: &LabSelfPlayValue,
        root: &mut SelfPlayNode,
        budget: usize,
        ranked_moves: &[usize],
        review: &mut RaidCandidateReview<'_>,
    ) -> Result<usize, String> {
        let c = &self.config;
        let side = SelfPlaySide::Attack;
        const PREFIX: usize = 6;
        const MAX_CHOICES: usize = 4;
        const FLOOR: usize = 2;
        let slots = MAX_CHOICES + usize::from(!ranked_moves.is_empty());
        if budget < PREFIX + slots * FLOOR {
            return Err("Insufficient candidate search budget".into());
        }
        if ranked_moves.iter().any(|&i| {
            !matches!(
                root.edges.get(i).map(|e| e.action),
                Some(SelfPlayAction::Move { .. })
            )
        }) {
            return Err("Expected move indices from the current attack menu".into());
        }
        let first = raid_search_with_reply(
            c,
            board,
            side,
            root,
            &mut self.history,
            (value, None),
            PREFIX,
        )?;
        let edges = &root.edges;
        let group = |i: usize| raid_candidate_group(edges[i].action);
        let passive = |i| {
            let (kind, t) = group(i);
            kind == 1 && board.units[t].kind == "decor" && board.units[t].attack <= 0
        };
        let mut choices = vec![first];
        let mut route = None;
        // Include openings without selecting positions by their eventual outcome.
        // Repeated boards and the cash-out phase retain their normal controllers.
        if group(first).0 < 2 && (passive(first) || board.energy % 8 == 0) {
            let mut add = |i| {
                if choices.len() < MAX_CHOICES && !choices.iter().any(|&j| group(j) == group(i)) {
                    choices.push(i);
                    true
                } else {
                    false
                }
            };
            if passive(first) {
                // This probe must not commit a plan to either continuation.
                let i = self.plan.clone().choose(c, board, edges, first)?;
                if group(i).0 < 2 && add(i) {
                    route = Some(i);
                }
            }
            let best = |kind: u8| {
                (0..edges.len())
                    .filter(|&i| {
                        if group(i) == group(first) || Some(i) == route {
                            return false;
                        }
                        let (g, t) = group(i);
                        match kind {
                            0 => g == 1 && board.units[t].attack > 0,
                            1 => g == 1 && crate::pvp::eligible(&board.units[t]),
                            _ => g == 0,
                        }
                    })
                    .max_by(|&i, &j| edges[i].prior.total_cmp(&edges[j].prior))
            };
            for kind in 0..3 {
                if let Some(i) = best(kind) {
                    add(i);
                }
            }
        }
        // Keep the six-visit prefix, route and all original target groups.
        // A second cell has its own continuation even for the same actor.
        let proposal = if choices.len() >= 2 {
            ranked_moves
                .iter()
                .copied()
                .find(|&i| choices.iter().any(|&j| i != j && group(i) == group(j)))
        } else {
            None
        };
        choices.extend(proposal);
        let mut forced = Vec::new();
        if choices.len() >= 2 {
            let mut context = raid_search_context(c, &mut self.history, value);
            for &i in &choices {
                while root.edges[i].visits < FLOOR {
                    root.visit(i, board, side, SELF_PLAY_DEPTH, &mut context)?;
                    forced.push(i);
                }
            }
            // A small residual prior lets PUCT return to a good low-prior
            // proposal. All other legal actions remain in the search.
            for e in &mut root.edges {
                e.prior *= 0.6;
            }
            for &i in &choices {
                root.edges[i].prior += 0.4 / choices.len() as f64;
            }
        }
        let remaining = budget - root.visits;
        let winner = raid_search_continue(
            c,
            board,
            side,
            root,
            &mut self.history,
            (value, None),
            remaining,
        )?;
        if root.visits != budget {
            return Err("Candidate search visit count mismatch".into());
        }
        let edges = &root.edges;
        if choices.len() < 2 || raid_candidate_group(edges[winner].action).0 >= 2 {
            return Ok(winner);
        }
        // Preserve the full-search winner when it overtakes the representative
        // of the same volley. Its initiator or charge cell might matter.
        let winning_group = raid_candidate_group(edges[winner].action);
        let split =
            proposal.is_some_and(|p| raid_candidate_group(edges[p].action) == winning_group);
        choices.retain(|&i| {
            i != winner && (split || raid_candidate_group(edges[i].action) != winning_group)
        });
        choices.insert(0, winner);
        let input = board_teacher_input(c, board, side, edges.iter().map(|e| e.action));
        let phase = phase_teacher_input(c, board, side, &input)?;
        let rows: Vec<_> = choices
            .iter()
            .map(|&i| {
                let e = &edges[i];
                serde_json::json!({
                    "index":i, "command":Self::command(board,e.action), "visits":e.visits,
                    "forced":forced.iter().filter(|&&j| i==j).count(), "q":e.average(),
                })
            })
            .collect();
        let mut event = serde_json::json!({
            "input":phase, "choices":rows, "first":first, "route":route,
            "visits":edges.iter().enumerate().filter(|(_,e)|e.visits>0)
                .map(|(i,e)| [i,e.visits]).collect::<Vec<_>>(),
            "forced":forced
        });
        if let Some(i) = proposal {
            event["proposal"] = i.into();
        }
        let selected = review(event)?.unwrap_or(winner);
        if !choices.contains(&selected) {
            return Err("Selected command is outside the examined candidates".into());
        }
        Ok(selected)
    }
}
