impl Planner<'_> {
    // Removing an approaching assassin is part of screening our guns, even
    // before it can reach them in a single activation. A trade must leave a
    // living mobile reserve and cannot uncover another immediate charge.
    fn counter_intercept_ok(&self, shot: &Shot) -> bool {
        let actor = &self.b.units[shot.actor];
        let target = &self.b.units[shot.target];
        if !actor.can_move_and_attack() || !target.can_move_and_attack() || shot.damage < target.hp
        {
            return false;
        }
        let plan = Plan::Attack(shot.actor, shot.target, shot.route.clone());
        let (mut after, mut map) = self.projected_plan(&plan, Some(shot.damage));
        after.units[shot.actor].hp -= shot.risk;
        if after.units[shot.actor].hp <= 0 {
            clear_body(&mut map, &after.units[shot.actor]);
        }
        let future = Planner::new(&after, &map, after.own());
        let guns: Vec<_> = future
            .guards
            .iter()
            .copied()
            .filter(|&i| ranged_unit(&after.units[i]))
            .collect();
        let enemy_counters = future
            .own
            .iter()
            .any(|&t| after.units[t].can_move_and_attack());
        let keep = if enemy_counters {
            self.screen_reserves().len()
        } else {
            0
        }
        .max(usize::from(shot.risk >= actor.hp));
        let reserve = future
            .guards
            .iter()
            .filter(|&&i| {
                after.units[i].can_move_and_attack()
                    && future.incoming(i, after.units[i].cell(), None) < after.units[i].hp
            })
            .count();
        if reserve < keep {
            return false;
        }
        guns.into_iter()
            .all(|i| !future.losing_interception(i, after.units[i].cell()))
    }
}
