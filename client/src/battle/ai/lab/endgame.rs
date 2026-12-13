fn lab_continuation_value(c: &Config, before: &Battle, candidate: &Battle) -> Option<f64> {
    let objective = c.lab_objective.unwrap_or_else(|| {
        if before.units.iter().any(|unit| unit.id == 1000) {
            LabObjective::Headquarters
        } else {
            LabObjective::Elimination
        }
    });
    let rushing = if objective == LabObjective::Elimination {
        LabAttacker::FrontlineRush
    } else {
        LabAttacker::HeadquartersRush
    };
    let mut values = [0.; 3];
    for (attacker, value) in [rushing, LabAttacker::FocusFire, LabAttacker::Skirmish]
        .into_iter()
        .zip(&mut values)
    {
        let mut battle = candidate.clone();
        objective.finish(&mut battle).ok()?;
        for turn in 0..3 {
            if battle.result.is_some() {
                break;
            }
            battle.visuals.clear();
            if !attacker.act(c, &mut battle, turn, objective).ok()? && !battle.skip(c).ok()? {
                break;
            }
            objective.finish(&mut battle).ok()?;
        }
        let terminal = match battle.result.as_deref() {
            Some("win") => -2.5,
            Some("lose") => 2.5,
            _ => 0.,
        };
        *value = terminal + lab_outcome(before, &battle) + 0.25 * lab_combat_position(&battle);
    }
    values.sort_by(f64::total_cmp);
    Some(0.7 * values[0] + 0.3 * values[1])
}
