// The native PvP pilot uses the arena's compact plan policy and PUCT budget.
use sha2::{Digest, Sha256};

type RaidPositionKey = [u8; 16];

fn raid_position_key(position: &SelfPlayPosition) -> RaidPositionKey {
    let mut sha = Sha256::new();
    sha.update([u8::from(position.0 == SelfPlaySide::Defence)]);
    for unit in &position.1 {
        for value in unit {
            sha.update(value.to_le_bytes());
        }
    }
    sha.finalize()[..16].try_into().unwrap()
}

const SIEGE_SIMULATIONS: usize = 24;

#[derive(Debug)]
pub struct RaidSiegeModel {
    value: LabSelfPlayValue,
    policy: LabSelfPlayPolicy,
    plans: LabRaidOutcomeModel,
}

impl RaidSiegeModel {
    pub fn from_checkpoints(value: &[u8], policy: &[u8], plans: &[u8]) -> Result<Self, String> {
        let value = LabSelfPlayValue::from_bytes(value)?;
        let policy = LabSelfPlayPolicy::from_bytes(policy)?;
        let plans = LabRaidOutcomeModel::from_bytes(plans)?;
        if value.board_teacher.is_some()
            || value.pvp_head.is_none()
            || policy.format != "warzone-self-play-policy-v3"
            || plans.format != "warzone-raid-plan-policy-v1"
        {
            return Err("Expected the native compact siege checkpoints".into());
        }
        Ok(Self {
            value,
            policy,
            plans,
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SiegeMemory {
    positions: Vec<(RaidPositionKey, u8)>,
    course: Option<DefenceCourse>,
}

#[derive(Clone, Debug)]
pub(super) struct RaidSiegeTurn {
    model: std::sync::Arc<RaidSiegeModel>,
    memory: SiegeMemory,
}

#[derive(Clone, Debug)]
pub struct RaidDefenceReport {
    pub model: bool,
    pub elapsed_micros: u64,
    pub memory: Option<Value>,
}

pub fn configure_raid_siege(
    combat: &mut Config,
    model: std::sync::Arc<RaidSiegeModel>,
    memory: Option<Value>,
) -> Result<(), String> {
    let memory = memory
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    combat.raid_siege = Some(RaidSiegeTurn { model, memory });
    Ok(())
}

impl Battle {
    pub fn take_raid_defence_report(&mut self) -> Option<RaidDefenceReport> {
        self.raid_defence_report.take()
    }
}

impl RaidSiegeTurn {
    fn defence(
        &self,
        config: &Config,
        queued: &Battle,
        player_hits: &[(usize, usize)],
    ) -> Result<(Option<Decision>, Vec<usize>, Value), String> {
        let mut config = config.clone();
        config.lab_objective = Some(LabObjective::Pvp);
        config.lab_rollout = true;
        config.lab_split_turns = true;
        config.raid_siege = None;
        config.lab_self_play = None;
        let mut board = queued.clone();
        board.execute_queue(&config, false)?;
        board.visuals.clear();
        board.log.clear();
        let side = SelfPlaySide::Defence;
        let mut recorded: BTreeMap<_, _> = self.memory.positions.iter().copied().collect();
        for position in [
            self_play_position(queued, side.other()),
            self_play_position(&board, side),
        ] {
            let visits = recorded.entry(raid_position_key(&position)).or_default();
            *visits = visits.saturating_add(1).min(2);
        }
        let mut game = RaidGame {
            plies: board.energy.max(1) as usize * 2 - 1,
            board,
            side,
            history: BTreeMap::new(),
            memory: RaidPlanMemory::default(),
        };
        game.memory
            .garrison
            .incoming_hits
            .extend_from_slice(player_hits);
        let (mut root, _) = self_play_root(
            &config,
            &game.board,
            side,
            SelfPlayNode::default(),
            Some(&self.model.policy),
            false,
            &mut SelfPlayRng(0),
        );
        let mut search = raid_search_context(&config, &mut game.history, &self.model.value);
        search.recorded_history = Some(&recorded);
        for _ in 0..SIEGE_SIMULATIONS {
            root.search(&game.board, side, SELF_PLAY_DEPTH, &mut search)?;
        }
        let baseline = root.select(false, &mut SelfPlayRng(0));
        let mut course = self.memory.course;
        let chosen = raid_plan_policy_choice(
            &config,
            &game,
            &root.edges,
            baseline,
            &mut course,
            &self.model.plans,
        )?;
        let (action, support) =
            self_play_defence_plan(&config, &game.board, root.edges[chosen].action)?;
        let memory = SiegeMemory {
            positions: recorded.into_iter().collect(),
            course,
        };
        Ok((action, support, json!(memory)))
    }
}
