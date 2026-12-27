// Native lab only. Forecast the garrison on an isolated board using the ordinary
// search prior. The actual defender's weights, memory and recorded next move are
// deliberately unavailable to the forecaster.
fn raid_forecast_step(
    c: &Config,
    board: &mut Battle,
    side: SelfPlaySide,
    policy: Option<&LabSelfPlayPolicy>,
) -> Result<Option<SelfPlayAction>, String> {
    if board.result.is_some() {
        return Ok(None);
    }
    let (root, _) = self_play_root(
        c,
        board,
        side,
        SelfPlayNode::default(),
        policy,
        false,
        &mut SelfPlayRng(0),
    );
    let action = root
        .edges
        .iter()
        .max_by(|a, b| a.prior.total_cmp(&b.prior))
        .ok_or("Missing forecast action")?
        .action;
    self_play_apply(c, board, side, action)?;
    Ok(Some(action))
}

fn raid_forecast_features(
    c: &Config,
    board: &Battle,
    value: &LabSelfPlayValue,
    turn: SelfPlaySide,
) -> Vec<f64> {
    let score = board.pvp_score().expect("PvP forecast");
    let terminal = self_play_terminal(board);
    let mut features = vec![
        terminal.unwrap_or(0.),
        terminal.unwrap_or_else(|| self_play_estimate(c, board, turn, Some(value))),
        f64::from(score.stars),
        score.destroyed as f64,
        f64::from(score.headquarters),
        lab_headquarters(board).map_or(0., |hq| f64::from(hq.hp.max(0))),
    ];
    features.extend(pvp_withdrawal_features(board));
    let (attack, defence) = self_play_sides(board, SelfPlaySide::Attack);
    for (own, other) in [(&attack, &defence), (&defence, &attack)] {
        let mut hp = 0;
        let mut power = 0;
        let mut reach = 0;
        let mut value = 0.;
        let mut best_damage = 0;
        let mut exposed = 0.;
        let mut vulnerable = 0;
        let mut total_damage = 0;
        for &idx in own {
            let unit = &board.units[idx];
            hp += unit.hp.max(0);
            power += unit.attack;
            reach += unit.attack * unit.distance;
            value += lab_value(unit);
            let damage = other
                .iter()
                .map(|&i| &board.units[i])
                .filter(|enemy| enemy.attack > 0 && enemy.direct_fire_at(enemy.distance_to(unit)))
                .map(|enemy| enemy.damage_to(unit))
                .sum::<i32>()
                .min(unit.hp.max(0));
            total_damage += damage;
            best_damage = best_damage.max(damage);
            if damage > 0 && damage >= unit.hp {
                vulnerable += 1;
                exposed += lab_value(unit);
            }
        }
        features.extend([
            own.len() as f64,
            f64::from(hp),
            f64::from(power),
            f64::from(reach),
            value,
            f64::from(total_damage),
            f64::from(best_damage),
            f64::from(vulnerable),
            exposed,
        ]);
    }
    features
}

impl RaidAttackSession {
    fn public_attack_menu(
        &self,
        board: &Battle,
    ) -> Result<(Vec<SelfPlayEdge>, serde_json::Value), String> {
        let c = &self.config;
        if board.phase != "battle"
            || board.pvp.is_none()
            || board.result.is_some()
            || board.maneuvering().is_some()
            || !c.missions.contains_key(&board.mission)
        {
            return Err("Expected a live regular PvP attack".into());
        }
        let side = SelfPlaySide::Attack;
        let edges = self_play_candidates(c, board, side);
        let x = board_teacher_input(c, board, side, edges.iter().map(|e| e.action));
        let input = phase_teacher_input(c, board, side, &x)?;
        Ok((
            edges,
            serde_json::to_value(input).map_err(|e| e.to_string())?,
        ))
    }

    /// Get legal command indices and public features before spending any
    /// visits. Rank moves on this input and use the exact same board for
    /// decide_with_move_proposals. This never updates the raid history.
    pub fn move_proposal_input(&self, board: &Battle) -> Result<serde_json::Value, String> {
        self.public_attack_menu(board).map(|(_, input)| input)
    }

    /// Project each shortlisted attack, one legal garrison reply and the next
    /// attack under a fixed public policy. These probes are extra work outside
    /// the search budget. Every observation is made before the next order.
    pub fn forecast_candidates(
        &self,
        model: &RaidAttackModel,
        board: &Battle,
        indices: &[usize],
    ) -> Result<serde_json::Value, String> {
        use SelfPlaySide::{Attack, Defence};
        let c = &self.config;
        if indices.is_empty() || indices.len() > 8 {
            return Err("Expected a live PvP attack and one to eight candidates".into());
        }
        let (edges, input) = self.public_attack_menu(board)?;
        let features = |b: &Battle, turn| raid_forecast_features(c, b, &model.value, turn);
        let mut rows = vec![];
        for &i in indices {
            let edge = edges.get(i).ok_or("Unknown attack menu index")?;
            let mut projected = board.clone();
            self_play_apply(c, &mut projected, Attack, edge.action)?;
            let after = features(&projected, Defence);
            let reply = raid_forecast_step(c, &mut projected, Defence, None)?;
            let answered = features(&projected, Attack);
            let follow = raid_forecast_step(c, &mut projected, Attack, Some(&model.policy))?;
            rows.push(serde_json::json!({
                "index": i, "command":Self::command(board,edge.action),
                "after":after, "reply":reply, "answered":answered, "follow":follow,
                "continued":features(&projected,Defence),
            }));
        }
        Ok(serde_json::json!({"input":input,"before":features(board,Attack),"rows":rows}))
    }
}
