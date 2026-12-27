//! Only geometry crosses the boundary from an offline, anonymised export.
//! All ownership, item limits, research, currency and troops are newly generated.
use super::*;

#[derive(Clone, Debug, serde::Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub level: i64,
    pub plots: BTreeSet<u32>,
    // Archive type, x, y, facing. The archive has a 16-cell offset.
    pub entities: Vec<(u32, i32, i32, u32)>,
}

impl Layout {
    pub(super) fn poses(&self, id: u32) -> impl Iterator<Item = ([i32; 2], u32)> + '_ {
        self.entities
            .iter()
            .filter(move |e| e.0 == id)
            .map(|&(_, x, y, d)| ([x - 16, y - 16], d))
    }
    fn validate(&self) -> Result<(), String> {
        if !(MIN_LEVEL..=MAX_LEVEL).contains(&self.level)
            || self.plots.is_empty()
            || self.plots.len() > 225
            || self
                .plots
                .iter()
                .any(|&p| p > 4096 || expansion_position(p as i32).is_err())
            || self.poses(1000).count() != 1
            || self.entities.len() > 2048
            || self.entities.iter().any(|&(id, x, y, d)| {
                !(1000..4000).contains(&id)
                    || !(0..128).contains(&x)
                    || !(0..128).contains(&y)
                    || ![SE, SW, NE, NW].contains(&d)
            })
        {
            return Err(
                "Expected anonymised building and squad geometry in archive coordinates".into(),
            );
        }
        Ok(())
    }
    pub(super) fn digest(&self) -> String {
        warzone_shared::save::digest(&serde_json::to_vec(self).expect("serializable layout"))
    }
}

/// Assign exactly one layout to each extra difficulty slot. Do this for the
/// whole pool before selecting requested levels, so partitioned runs agree.
/// Reserve exact levels before filling sparse higher levels with nearby bases.
pub fn assign(layouts: &[Layout]) -> Result<BTreeMap<(i64, u32), usize>, String> {
    let mut available = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for (i, p) in layouts.iter().enumerate() {
        p.validate()?;
        let mut positions: Vec<_> = p
            .entities
            .iter()
            .filter(|e| e.0 < 3000)
            .map(|e| (e.0, e.1, e.2))
            .collect();
        positions.sort_unstable();
        if seen.insert(positions) && p.entities.iter().any(|e| (2000..3000).contains(&e.0)) {
            available.insert(i);
        }
    }
    let mut selected = BTreeMap::new();
    for exact in [true, false] {
        for level in MIN_LEVEL..=MAX_LEVEL {
            let ids = selected.entry(level).or_insert_with(Vec::new);
            while ids.len() < REPLICA_SLOTS as usize {
                let Some(i) = available
                    .iter()
                    .copied()
                    .filter(|&i| !exact || layouts[i].level == level)
                    .min_by_key(|&i| {
                        let layout = &layouts[i];
                        let units = layout
                            .entities
                            .iter()
                            .filter(|e| (2000..3000).contains(&e.0))
                            .count();
                        let target = (level as usize + 4).min(36);
                        (level.abs_diff(layout.level), target.abs_diff(units), i)
                    })
                else {
                    break;
                };
                available.remove(&i);
                ids.push(i);
            }
        }
    }
    let mut result = BTreeMap::new();
    for (level, mut indices) in selected {
        if indices.len() != REPLICA_SLOTS as usize {
            return Err(format!(
                "Need {} distinct layouts with a headquarters and garrison",
                (MAX_LEVEL - MIN_LEVEL + 1) * i64::from(REPLICA_SLOTS)
            ));
        }
        // Prioritise richer source garrisons for the higher difficulty slots.
        indices.sort_by_key(|&i| {
            layouts[i]
                .entities
                .iter()
                .map(|e| match e.0 {
                    2000..=2999 => 4,
                    1000..=1999 => 1,
                    _ => 0,
                })
                .sum::<i32>()
        });
        for (tier, i) in indices.into_iter().enumerate() {
            result.insert((level, STANDARD_SLOTS + tier as u32), i);
        }
    }
    Ok(result)
}

impl Generator<'_> {
    pub(super) fn acquire_layout_plots(&mut self, layout: &Layout) -> Result<(), String> {
        while let Some(id) = self
            .state
            .available_expansions(self.scene)
            .into_iter()
            .find(|id| layout.plots.contains(id))
        {
            self.state = self
                .state
                .buy_expansion(self.scene, id, Payment::Coins, self.wall)?
                .0;
        }
        Ok(())
    }
    pub(super) fn clean_land(&mut self, percent: u32) -> Result<(), String> {
        let clear: Vec<_> = self
            .state
            .entities
            .keys()
            .filter(|uid| {
                self.state.can_clear_obstacle(self.scene, uid).is_ok()
                    && self.rng.range(100) < percent
            })
            .cloned()
            .collect();
        for uid in clear {
            self.state = self.state.clear_obstacle(self.scene, &uid, self.wall)?.0;
        }
        self.wall += OBSTACLE_CLEAR_SECONDS + 1;
        if let Some(next) = self
            .state
            .settle_obstacles(self.scene, self.wall, || Ok(self.rng.next()))?
        {
            self.state = next;
        }
        Ok(())
    }

    pub(super) fn place_decor(
        &mut self,
        layout: &Layout,
        open: &BTreeSet<[i32; 2]>,
    ) -> Result<(), String> {
        let troops: BTreeSet<_> = self
            .state
            .world_entities(self.scene)?
            .into_iter()
            .filter(|e| (2000..3000).contains(&e.type_id))
            .map(|e| [e.x as i32, e.y as i32])
            .collect();
        for &(id, x, y, d) in &layout.entities {
            if !matches!(id, WIRE | FENCE | MEDICINE | 3005 | 3006 | 3009) {
                continue;
            }
            let p = [x - 16, y - 16];
            if !open.contains(&p)
                || troops.contains(&p)
                || self.state.shop_placement_offer(self.scene, id).is_err()
                || self
                    .state
                    .placement_type(self.scene, id, "", p[0], p[1], d)
                    .is_err()
            {
                continue;
            }
            let Ok(component) = reachable(self.scene, &self.state, &[p]) else {
                continue;
            };
            if !troops.is_subset(&component) {
                continue;
            }
            self.state = self
                .state
                .buy_shop_entity(self.scene, NewPlacement::new(id, p, d), self.wall, || {
                    Ok(self.rng.next())
                })?
                .0;
        }
        Ok(())
    }
}
