// Native inference only. The server owns the checkpoint bytes. Each battle
// gets an isolated search config and history, never a copy of the defence AI.
pub struct RaidAttackModel {
    policy: LabSelfPlayPolicy,
    value: LabSelfPlayValue,
}

pub struct RaidAttackSession {
    config: Config,
    history: BTreeMap<SelfPlayPosition, u8>,
    plan: RaidAttackPlan,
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
        Ok(Self { policy, value })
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
    pub fn new(scene: &crate::Scene) -> Result<Self, String> {
        let mut config = raid_experiment_config(scene)?;
        config.raid_siege = None;
        Ok(Self {
            config,
            history: BTreeMap::new(),
            plan: RaidAttackPlan::default(),
        })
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
        use super::mission::Command;
        const BUDGET: usize = 32;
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
        let baseline = raid_search_with_reply(
            c,
            board,
            side,
            &mut root,
            &mut self.history,
            (&model.value, None),
            BUDGET,
        )?;
        if std::time::Instant::now() >= deadline {
            return Err("Attack search timed out".into());
        }
        let selected = if revisited {
            self.plan.choose(c, board, &root.edges, baseline)?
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
