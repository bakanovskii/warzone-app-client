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
        let uid = |i: usize| board.units[i].uid.clone();
        let tile = |cell: [i32; 2]| cell.map(|n| n - OFFSET);
        Ok(match root.edges[selected].action {
            SelfPlayAction::Move { actor, cell } => Command::Move(uid(actor), tile(cell)),
            SelfPlayAction::Shot { actor, target } => Command::Attack(uid(actor), uid(target)),
            SelfPlayAction::Charge {
                actor,
                target,
                cell,
            } => Command::AttackFrom(uid(actor), uid(target), tile(cell)),
            SelfPlayAction::Hold => Command::Skip,
            SelfPlayAction::Finish => Command::FinishPvp,
        })
    }
}
