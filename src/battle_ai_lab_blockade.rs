/// Extra inputs for a direct-fire duel around a live headquarters. All inputs are
/// zero outside the exercise so a bias-free specialist cannot affect other positions.
struct HeadquartersBlockade {
    guard: usize,
    raider: usize,
    entries: Vec<[i32; 2]>,
}

impl HeadquartersBlockade {
    fn new(config: &Config, pos: &SelfPlayPolicyPosition<'_>) -> Option<Self> {
        if config.lab_objective == Some(LabObjective::Elimination) {
            return None;
        }
        let hq = pos.headquarters?;
        let (&[guard], &[raider]) = (pos.friends.as_slice(), pos.enemies.as_slice()) else {
            return None;
        };
        let (g, a) = (&pos.battle.units[guard], &pos.battle.units[raider]);
        if pos.side != SelfPlaySide::Defence
            || [g, a].iter().any(|u| {
                u.kind != "unit" || u.speed <= 0 || u.attack <= 0 || u.can_move_and_attack()
            })
        {
            return None;
        }
        // The guard may vacate its square. This shared field estimates approaches;
        // the curriculum enumerates exact moves with the guard at each destination.
        let map = pos.battle.collisions_ignoring(config, Some(&g.uid));
        let speed = a.speed.clamp(0, 64);
        let field = distance_map(&map, a.cell(), speed, pos.battle.movement_heavy(a))?;
        let [ax, ay] = a.cell();
        let mut entries = Vec::new();
        for x in (ax - speed).max(1)..=(ax + speed).min(126) {
            for y in (ay - speed).max(1)..=(ay + speed).min(126) {
                let p = [x, y];
                let k = idx(x, y);
                if hq.distance_from(p) <= a.distance
                    && (p == a.cell()
                        || (map[k] == CollisionCell::Free && (2..=speed + 1).contains(&field[k])))
                {
                    entries.push(p);
                }
            }
        }
        Some(Self {
            guard,
            raider,
            entries,
        })
    }

    fn features(
        &self,
        pos: &SelfPlayPolicyPosition<'_>,
        action: SelfPlayAction,
    ) -> [f32; BLOCKADE_FIELDS] {
        let (g, a) = (
            &pos.battle.units[self.guard],
            &pos.battle.units[self.raider],
        );
        let hq = pos.headquarters.expect("blockade requires a headquarters");
        let cell = if let SelfPlayAction::Move { cell, .. } = action {
            cell
        } else {
            g.cell()
        };
        let shot = matches!(action, SelfPlayAction::Shot { .. });
        let gap = cheb(cell, a.cell());
        let mut open = 0;
        let mut worst = 0;
        let mut sum = 0;
        for &entry in &self.entries {
            let missing = (cheb(cell, entry) - g.distance).max(0);
            open += usize::from(missing > 0);
            worst = worst.max(missing);
            sum += missing;
        }
        let den = self.entries.len().max(1) as f32;
        let hits =
            |hp: i32, damage: i32| (hp.max(1) as f32 / damage.max(1) as f32).ceil().min(10.) / 10.;
        [
            1.,
            f32::from(shot),
            f32::from(matches!(action, SelfPlayAction::Hold)),
            hits(hq.hp, a.damage_to(hq)),
            hits(g.hp, a.damage_to(g)),
            hits(a.hp, g.damage_to(a)),
            a.distance_to(hq).min(24) as f32 / 24.,
            hq.distance_from(cell).min(24) as f32 / 24.,
            gap.min(24) as f32 / 24.,
            f32::from(gap <= g.distance),
            f32::from(gap <= a.distance),
            self.entries.len().min(64) as f32 / 64.,
            open as f32 / den,
            worst.min(16) as f32 / 16.,
            sum as f32 / (den * 16.),
            f32::from(open == 0 && !self.entries.is_empty()),
        ]
    }
}

/// Legal single-turn moves on compact training maps. Other units are fixed and
/// a nearby opponent is put back on the grid before computing each move field.
fn blockade_training_graph(config: &Config, battle: &Battle) -> Result<Value, String> {
    let pos = SelfPlayPolicyPosition::new(battle, SelfPlaySide::Defence);
    let duel = HeadquartersBlockade::new(config, &pos)
        .ok_or("Expected one mobile shooter per side and a headquarters")?;
    let mut empty = battle.clone();
    for i in [duel.guard, duel.raider] {
        empty.units[i].hp = 0;
    }
    let mut map = empty.collisions(config);
    let cells: Vec<_> = (1..=126)
        .flat_map(|x| (1..=126).map(move |y| [x, y]))
        .filter(|&[x, y]| map[idx(x, y)] == CollisionCell::Free)
        .collect();
    if cells.len() > 1024 || cells.is_empty() {
        return Err(
            "Blockade analysis requires a board of at most 1024 free squares".into(),
        );
    }
    let mut indices = vec![usize::MAX; map.len()];
    for (i, &[x, y]) in cells.iter().enumerate() {
        indices[idx(x, y)] = i;
    }
    let mut teams = Vec::new();
    for (actor, opponent) in [(duel.guard, duel.raider), (duel.raider, duel.guard)] {
        let mut u = battle.units[actor].clone();
        let block = battle.movement_body(&battle.units[opponent]);
        let speed = u.speed.clamp(0, 64);
        let mut team = Vec::new();
        for (i, &p) in cells.iter().enumerate() {
            u.x = f64::from(p[0]);
            u.y = f64::from(p[1]);
            let nearby: Vec<_> = ((p[0] - speed).max(1)..=(p[0] + speed).min(126))
                .flat_map(|x| {
                    ((p[1] - speed).max(1)..=(p[1] + speed).min(126)).map(move |y| idx(x, y))
                })
                .filter(|&k| indices[k] != usize::MAX && indices[k] != i)
                .collect();
            let legal = |map: &[CollisionCell]| -> Vec<usize> {
                let mut dest = vec![i]; // hold
                if actor == duel.guard {
                    let field = charge_field(map, &u);
                    dest.extend(
                        nearby
                            .iter()
                            .filter(|&&k| map[k] == CollisionCell::Free && field[k] != u8::MAX)
                            .map(|&k| indices[k]),
                    );
                } else {
                    let field = distance_map(map, p, speed, battle.movement_heavy(&u)).unwrap();
                    dest.extend(
                        nearby
                            .iter()
                            .filter(|&&k| {
                                map[k] == CollisionCell::Free && (2..=speed + 1).contains(&field[k])
                            })
                            .map(|&k| indices[k]),
                    );
                }
                dest
            };
            let base = legal(&map);
            let mut exceptions = Vec::new();
            for &k in &nearby {
                map[k] = block;
                let moves = legal(&map);
                map[k] = CollisionCell::Free;
                if moves != base {
                    exceptions.push((indices[k], moves));
                }
            }
            team.push((base, exceptions));
        }
        teams.push(team);
    }
    let hq = pos.headquarters.unwrap();
    Ok(
        json!({"cells":cells,"teams":teams,"hq_distance":cells.iter().map(|&p|hq.distance_from(p)).collect::<Vec<_>>() }),
    )
}
