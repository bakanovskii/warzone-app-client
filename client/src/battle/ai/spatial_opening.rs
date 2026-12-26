//! Two paid attack decisions. The policy sees the public menu and predicts a
//! fixed Mini response on private copies. It never consults the pinned defender.
use super::{spatial707::Spatial707, *};
use crate::mission::Command;
use std::{sync::Arc, time::Instant};

pub(super) struct Opening {
    net: Spatial707,
    opponent: Arc<RaidSiegeModel>,
}

enum Forecast {
    Settled(bool),
    Position(serde_json::Value),
}

fn exit(command: &Command) -> bool {
    matches!(command, Command::FinishPvp | Command::Surrender)
}

fn check_time(deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        return Err("Spatial opening timed out".into());
    }
    Ok(())
}

impl Opening {
    pub(super) fn load() -> Result<Self, String> {
        let value = include_bytes!("../../../../server/models/siege-mini-v2/value.json");
        let policy = include_bytes!("../../../../server/models/siege-mini-v2/policy.json");
        let plan = include_bytes!("../../../../server/models/siege-mini-v2/plan.json");
        if crate::save::digest(value)
            != "08115e16be778479af01bc5b34f17b451029de3968f93b6bf71d0101f78b2de6"
            || crate::save::digest(policy)
                != "bfd8ddb51bda253181aebdfd9fecf3af7a425464f904414c280da0003750f182"
            || crate::save::digest(plan)
                != "2242e1fb61fe39bec6e8e9c62aec0ac7ae45164234bc39d433f3f7d5102528eb"
        {
            return Err("Unexpected spatial opening opponent weights".into());
        }
        Ok(Self {
            net: Spatial707::load()?,
            opponent: Arc::new(RaidSiegeModel::from_checkpoints(value, policy, plan)?),
        })
    }

    pub(super) fn decide(
        &self,
        session: &mut RaidAttackSession,
        model: &RaidAttackModel,
        board: &Battle,
        deadline: Instant,
    ) -> Result<Command, String> {
        check_time(deadline)?;
        // Preserve the history and repeat handling of the continuation policy.
        // Search on a separate copy, so neither the probe nor a rejected branch
        // ever consumes an extra visit in the real session.
        let mut probe = session.clone();
        let fallback = session.decide_inner(model, board, deadline, None, &[], None)?;
        if exit(&fallback)
            || session
                .history
                .get(&self_play_position(board, SelfPlaySide::Attack))
                .is_some_and(|&n| n > 1)
        {
            return Ok(fallback);
        }
        let (search, report) = probe.decide_with_root_budget(
            model,
            board,
            deadline,
            if board.energy == 0 { 32 } else { 256 },
            &mut |input| self.net.predict(&input).map(|(priors, _)| Some(priors)),
        )?;
        if board.energy == 0 || exit(&search) {
            return Ok(search);
        }
        let Some((index, direct)) = report.proposal else {
            return Err("Missing spatial root proposal".into());
        };
        if report.search_index == Some(index) || exit(&direct) {
            return Ok(search);
        }
        let left = self.forecast(session, model, board, &direct, deadline)?;
        let right = self.forecast(session, model, board, &search, deadline)?;
        let score = |leaf: &Forecast| -> Result<f64, String> {
            match leaf {
                Forecast::Settled(win) => Ok(f64::from(*win)),
                Forecast::Position(input) => self.net.predict(input).map(|(_, p)| 1. - p[0]),
            }
        };
        // A shared input is a tie. Avoid ordering it by numerical noise.
        let same = matches!((&left,&right), (Forecast::Position(a),Forecast::Position(b)) if a==b);
        let choose_search = !same && score(&right)? > score(&left)?;
        check_time(deadline)?;
        Ok(if choose_search { search } else { direct })
    }

    fn forecast(
        &self,
        session: &RaidAttackSession,
        model: &RaidAttackModel,
        start: &Battle,
        command: &Command,
        deadline: Instant,
    ) -> Result<Forecast, String> {
        check_time(deadline)?;
        let mut board = start.clone();
        let mut config = session.config.clone();
        // Undo the arena-only switches applied by raid_experiment_config. The
        // real command path must run exactly one reply after the final maneuver.
        config.lab_split_turns = false;
        config.lab_rollout = false;
        config.lab_objective = None;
        config.lab_hyena = None;
        configure_raid_siege(&mut config, self.opponent.clone(), None)?;
        board.take_raid_defence_report();
        advance(&mut board, &config, command)?;
        while board.maneuvering().is_some() && board.result.is_none() {
            let n = board.maneuvers_remaining();
            let free = session.maneuver(&board, deadline)?;
            advance(&mut board, &config, &free)?;
            if board.maneuvers_remaining() >= n {
                return Err("Unresolved forecast maneuver".into());
            }
        }
        check_time(deadline)?;
        if board.energy != start.energy + 1 {
            return Err("Unexpected energy cost of spatial forecast".into());
        }
        if let Some(result) = board.result.as_deref() {
            return Ok(Forecast::Settled(result == "win"));
        }
        if !board.take_raid_defence_report().is_some_and(|r| r.model) {
            return Err("Missing simulated garrison reply".into());
        }
        let side = SelfPlaySide::Attack;
        if session
            .history
            .get(&self_play_position(&board, side))
            .is_some_and(|&n| n >= 2)
        {
            return Ok(Forecast::Settled(board.pvp_can_finish()));
        }
        // Only the legal root menu is needed for the value projection.
        let (root, _) = self_play_root(
            &session.config,
            &board,
            side,
            SelfPlayNode::default(),
            Some(&model.policy),
            false,
            &mut SelfPlayRng(0),
        );
        if root.edges.is_empty() {
            return Err("Empty spatial forecast menu".into());
        }
        let input = board_teacher_input(
            &session.config,
            &board,
            side,
            root.edges.iter().map(|e| e.action),
        );
        let phase = phase_teacher_input(&session.config, &board, side, &input)?;
        serde_json::to_value(phase)
            .map(Forecast::Position)
            .map_err(|e| e.to_string())
    }
}

fn advance(board: &mut Battle, c: &Config, command: &Command) -> Result<(), String> {
    let index = |uid: &str| board.index(uid).ok_or("Unknown spatial forecast unit");
    let accepted = match command {
        Command::Attack(u, t) => board.player_attack(c, index(u)?, index(t)?),
        Command::AttackFrom(u, t, cell) => board.player_attack_at(c, index(u)?, index(t)?, *cell),
        Command::AttackAll(t) => board.player_attack_all(c, index(t)?),
        Command::Move(u, cell) => board.player_move(c, index(u)?, *cell),
        Command::Skip => board.skip(c),
        _ => return Err("Unexpected spatial forecast command".into()),
    }?;
    if !accepted {
        return Err("Rejected spatial forecast command".into());
    }
    Ok(())
}
