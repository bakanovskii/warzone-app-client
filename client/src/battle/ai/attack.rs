// Native inference only. The server owns the checkpoint bytes. Each battle
// gets an isolated search config and history, never a copy of the defence AI.
pub struct RaidAttackModel {
    policy: LabSelfPlayPolicy,
    value: LabSelfPlayValue,
    opening: Option<Box<spatial_opening::Opening>>,
}

#[derive(Clone)]
pub struct RaidAttackSession {
    config: Config,
    history: BTreeMap<SelfPlayPosition, u8>,
    plan: RaidAttackPlan,
    two_star_routes: bool,
}

/// Statistics at a regular decision, in the order of the policy input.
/// A missing mean denotes a move that received no simulation.
#[derive(Default)]
pub struct RaidRootReport {
    pub visits: Vec<usize>,
    pub means: Vec<Option<f64>>,
    pub depths: Vec<usize>,
    pub cutoffs: usize,
    /// Tree choice before any repeat or two-star route override.
    pub search_index: Option<usize>,
    /// First maximum of the supplied policy, before search.
    pub proposal: Option<(usize, super::mission::Command)>,
}

impl RaidAttackModel {
    pub fn from_checkpoints(policy: &[u8], value: &[u8]) -> Result<Self, String> {
        let policy = LabSelfPlayPolicy::from_bytes(policy)?;
        let value = LabSelfPlayValue::from_bytes(value)?;
        if policy.format != ARCHIVED_ATTACK_POLICY
            || value.format != "warzone-self-play-value-v5"
            || value.board_teacher.is_some()
        {
            return Err("Expected standalone PvP attack policy v9 and value v5".into());
        }
        Ok(Self {
            policy,
            value,
            opening: None,
        })
    }

    /// Keep the Evo18 controller for placement, free moves, and all later decisions.
    pub fn with_spatial_opening(mut self) -> Result<Self, String> {
        if self.opening.is_some() {
            return Err("Spatial opening already installed".into());
        }
        self.opening = Some(Box::new(spatial_opening::Opening::load()?));
        Ok(self)
    }
}

impl Battle {
    /// Rank legal landing cells in internal coordinates. Aim at the edge of
    /// the rotated footprint, just as a shot from the deployed gun would.
    pub fn raid_landing_key(
        &self,
        id: u32,
        range: i32,
        target: &Unit,
        cell: [i32; 2],
    ) -> (i32, i32) {
        if id != ARTILLERY || !self.artillery_blind {
            return (0, cheb(cell, target.cell()));
        }
        let d = target.distance_from(cell);
        ((ARTILLERY_MIN_DISTANCE - d).max(d - range).max(0), d)
    }
}

impl RaidAttackSession {
    const ROOT_VISITS: usize = 32;

    pub fn new(scene: &crate::Scene) -> Result<Self, String> {
        Ok(Self::from_config(raid_experiment_config(scene)?))
    }

    fn from_config(mut config: Config) -> Self {
        config.raid_siege = None;
        Self {
            config,
            history: BTreeMap::new(),
            plan: RaidAttackPlan::default(),
            two_star_routes: false,
        }
    }

    /// Opt in before combat to compare routes to the last scoring buildings.
    /// Damaging an obstacle changes the repetition key even if no route opens.
    pub fn with_two_star_routes(mut self) -> Result<Self, String> {
        if !self.history.is_empty() {
            return Err("Cannot change route planning during a raid".into());
        }
        self.two_star_routes = true;
        Ok(self)
    }

    /// Optional per-raid policy. Install before the first search so its
    /// projected positions and the actual free decisions always agree.
    pub fn with_hyena_policy(mut self, bytes: &[u8]) -> Result<Self, String> {
        if !self.history.is_empty() || self.config.lab_hyena.is_some() {
            return Err("Cannot replace the movement policy of a running raid".into());
        }
        let policy = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        self.config.lab_hyena = Some(HyenaController::new(
            HyenaTrial {
                policy: Some(policy),
                ..Default::default()
            },
            false,
        )?);
        Ok(self)
    }

    /// One free move or skip for the active IFV. It is still the paid
    /// attacker's turn, so do not update repetition counts or the raid plan.
    pub fn maneuver(
        &self,
        board: &Battle,
        deadline: std::time::Instant,
    ) -> Result<super::mission::Command, String> {
        if std::time::Instant::now() >= deadline {
            return Err("Vehicle maneuver timed out".into());
        }
        if board.mission != crate::online::RAID
            || !self.config.missions.contains_key(&board.mission)
            || board.pvp.is_none()
            || board.pvp_message(&self.config).is_some()
            || board.maneuvering().is_none()
        {
            return Err("Invalid raid maneuver phase".into());
        }
        board.validate_maneuver(&self.config)?;
        let action = self_play_maneuver_action(&self.config, board)?;
        if std::time::Instant::now() >= deadline {
            return Err("Vehicle maneuver timed out".into());
        }
        Ok(Self::command(board, action))
    }

    pub fn decide(
        &mut self,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: std::time::Instant,
    ) -> Result<super::mission::Command, String> {
        if let Some(opening) = &model.opening
            && matches!(board.energy, 0 | 1)
            && board.maneuvering().is_none()
        {
            return opening.decide(self, model, board, deadline);
        }
        self.decide_inner(model, board, deadline, None, &[], None)
    }

    /// Native lab only. The callback receives the public board and searched
    /// alternatives. Return a listed menu index or None to keep the tree choice.
    pub fn decide_with_candidates(
        &mut self,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: std::time::Instant,
        review: &mut RaidCandidateReview<'_>,
    ) -> Result<super::mission::Command, String> {
        self.decide_inner(model, board, deadline, Some(review), &[], None)
    }

    /// Lab only. Supply ranked move indices from this board's public phase
    /// menu. Reserve visits for one other destination of a shortlisted unit.
    /// The order is advisory and never overrides the tree's final selection.
    pub fn decide_with_move_proposals(
        &mut self,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: std::time::Instant,
        ranked_moves: &[usize],
        review: &mut RaidCandidateReview<'_>,
    ) -> Result<super::mission::Command, String> {
        self.decide_inner(model, board, deadline, Some(review), ranked_moves, None)
    }

    /// Lab only. Run the unchanged candidate search first, then let the
    /// second policy choose a destination only for the winning mover. Unlike
    /// candidate review, this may select a legal cell with no tree visits.
    /// Returning None keeps the tree's destination. No extra simulations.
    pub fn decide_with_destination(
        &mut self,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: std::time::Instant,
        destination: &mut RaidCandidateReview<'_>,
    ) -> Result<super::mission::Command, String> {
        self.decide_inner(
            model,
            board,
            deadline,
            Some(&mut |_| Ok(None)),
            &[],
            Some(destination),
        )
    }

    fn decide_inner(
        &mut self,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: std::time::Instant,
        review: Option<&mut RaidCandidateReview<'_>>,
        ranked_moves: &[usize],
        destination: Option<&mut RaidCandidateReview<'_>>,
    ) -> Result<super::mission::Command, String> {
        self.decide_with_search(
            model,
            board,
            deadline,
            |session, root, revisited, budget| {
                let early = review.is_some()
                    && !revisited
                    && board.pvp_score().is_some_and(|s| s.stars < 2);
                let baseline = if let Some(review) = review
                    && early
                {
                    session.search_candidates(
                        board,
                        &model.value,
                        root,
                        budget,
                        ranked_moves,
                        review,
                    )?
                } else {
                    raid_search_with_reply(
                        &session.config,
                        board,
                        SelfPlaySide::Attack,
                        root,
                        &mut session.history,
                        (&model.value, None),
                        budget,
                    )?
                };
                let baseline = if let Some(choose) = destination
                    && early
                {
                    session.refine_destination(board, root, baseline, choose)?
                } else {
                    baseline
                };
                Ok(baseline)
            },
        )
    }

    /// Native lab only. Consult the supplied policy on the current legal menu
    /// before the first simulation. None preserves the native root priors.
    /// The returned counts follow menu order. Free actions and forced exits
    /// bypass search and return no counts.
    pub fn decide_with_root_policy(
        &mut self,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: std::time::Instant,
        policy: &mut dyn FnMut(serde_json::Value) -> Result<Option<Vec<f64>>, String>,
    ) -> Result<(super::mission::Command, Vec<usize>), String> {
        let (cmd, report) =
            self.decide_with_root_budget(model, board, deadline, Self::ROOT_VISITS, policy)?;
        Ok((cmd, report.visits))
    }

    /// Native lab budget sweep. Keep the rollout depth, leaf value and
    /// opponent policy fixed. A bypassed search returns an empty report.
    pub fn decide_with_root_budget(
        &mut self,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: std::time::Instant,
        budget: usize,
        policy: &mut dyn FnMut(serde_json::Value) -> Result<Option<Vec<f64>>, String>,
    ) -> Result<(super::mission::Command, RaidRootReport), String> {
        if budget == 0 {
            return Err("Expected a positive raid search budget".into());
        }
        let mut report = RaidRootReport::default();
        let history = self.history.clone();
        let cmd = self.decide_with_search(model, board, deadline, |session, root, _, _| {
            let c = &session.config;
            let side = SelfPlaySide::Attack;
            let input = board_teacher_input(c, board, side, root.edges.iter().map(|e| e.action));
            let phase = phase_teacher_input(c, board, side, &input)?;
            if let Some(weights) = policy(serde_json::to_value(phase).map_err(|e| e.to_string())?)?
            {
                let total: f64 = weights.iter().sum();
                if weights.len() != root.edges.len()
                    || !total.is_finite()
                    || total <= 0.0
                    || weights.iter().any(|&v| v < 0.0)
                {
                    return Err("Invalid raid root policy weights".into());
                }
                let peak = weights.iter().copied().fold(0.0, f64::max);
                let top = weights.iter().position(|&w| w == peak).unwrap();
                report.proposal = Some((top, Self::command(board, root.edges[top].action)));
                for (edge, w) in root.edges.iter_mut().zip(weights) {
                    edge.prior = w / total;
                }
            }
            let mut trace = SelfPlayDepthTrace::new(SELF_PLAY_DEPTH);
            let mut search = raid_search_context(c, &mut session.history, &model.value);
            search.depth_trace = Some(&mut trace);
            let winner =
                raid_run_simulations(board, side, root, &mut search, budget, Some(deadline))?;
            report.search_index = Some(winner);
            report.depths = trace.simulation_depths;
            report.cutoffs = trace.cutoff_evaluations;
            report.visits.extend(root.edges.iter().map(|e| e.visits));
            report.means.extend(
                root.edges
                    .iter()
                    .map(|e| (e.visits > 0).then(|| e.average())),
            );
            Ok(winner)
        });
        if cmd.is_err() {
            self.history = history;
        }
        cmd.map(|c| (c, report))
    }

    fn decide_with_search(
        &mut self,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: std::time::Instant,
        search: impl FnOnce(&mut Self, &mut SelfPlayNode, bool, usize) -> Result<usize, String>,
    ) -> Result<super::mission::Command, String> {
        use super::mission::Command;
        let c = &self.config;
        let side = SelfPlaySide::Attack;
        if board.phase != "battle" || board.pvp.is_none() || board.result.is_some() {
            return Err("Invalid raid decision phase".into());
        }
        if board.maneuvering().is_some() {
            return self.maneuver(board, deadline);
        }
        let count = self
            .history
            .entry(self_play_position(board, side))
            .or_default();
        *count = count.saturating_add(1);
        // Arena repetition stops have to become legal commands in a live raid.
        if *count >= 3 {
            return Ok(if board.pvp_can_finish() {
                Command::FinishPvp
            } else {
                Command::Surrender
            });
        }
        let revisited = *count == 2;
        let (mut root, _) = self_play_root(
            c,
            board,
            side,
            SelfPlayNode::default(),
            Some(&model.policy),
            false,
            &mut SelfPlayRng(0),
        );
        if root.edges.is_empty() {
            return Err("Empty PvP attack root".into());
        }
        let baseline = search(self, &mut root, revisited, Self::ROOT_VISITS)?;
        if std::time::Instant::now() >= deadline {
            return Err("Attack search timed out".into());
        }
        // Free maneuvers and the third-visit exit have already returned above.
        let selected = if revisited
            || (self.two_star_routes
                && board.pvp_score().is_some_and(|score| score.stars == 2)
                && board.pvp_can_finish())
        {
            self.plan
                .choose(&self.config, board, &root.edges, baseline)?
        } else {
            baseline
        };
        Ok(Self::command(board, root.edges[selected].action))
    }

    fn command(board: &Battle, action: SelfPlayAction) -> super::mission::Command {
        use super::mission::Command;
        let uid = |i: usize| board.units[i].uid.clone();
        let tile = |cell: [i32; 2]| cell.map(|n| n - OFFSET);
        match action {
            SelfPlayAction::Move { actor, cell } => Command::Move(uid(actor), tile(cell)),
            SelfPlayAction::Shot { actor, target } => Command::Attack(uid(actor), uid(target)),
            SelfPlayAction::Charge {
                actor,
                target,
                cell,
            } => Command::AttackFrom(uid(actor), uid(target), tile(cell)),
            SelfPlayAction::Hold => Command::Skip,
            SelfPlayAction::Finish => Command::FinishPvp,
        }
    }
}

include!("lab/raid_candidates.rs");
