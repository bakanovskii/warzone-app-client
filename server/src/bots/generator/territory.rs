//! Offline land planning. Only occupied, connecting and level-appropriate
//! parcels are bought. The safe first-turn perimeter is independent of them.
use super::*;
use warzone_shared::battle::{GRID, OFFSET, Zone};

type Plots = BTreeSet<[i32; 2]>;

/// Floor by absolute level (5–40), shared by generation and validation.
/// Large garrisons and the harvester can require more space.
pub(super) fn minimum(level: i64, slot: u32) -> usize {
    cfg::BOT_PLOT_FLOOR[(level - 5) as usize] + cfg::BOT_PLOT_BONUS[tier_index(slot)]
}

/// Validation and matchmaking must offer the same approaches to the headquarters.
pub(crate) fn deployment_zones(scene: &Scene, state: &State) -> Result<Vec<Zone>, String> {
    let owned: Plots = state.owned_plots()?.into_iter().collect();
    let mut perimeter = owned.clone();
    let [x, y, w, h] = state
        .world_entities(scene)?
        .into_iter()
        .find(|e| e.type_id == 1000)
        .ok_or("Bot has no headquarters")?
        .footprint()
        .map(|n| n as i32);
    let r = HQ_MIN_LANDING_DISTANCE - 1;
    let water = &scene.world.as_ref().ok_or("No world")?.water;
    let fog = scene.expansions.as_ref().ok_or("No base map bounds")?.fog;
    for a in x - r..x + w + r {
        for b in y - r..y + h + r {
            if (0..GRID).contains(&(a + OFFSET))
                && (0..GRID).contains(&(b + OFFSET))
                && water[(a + OFFSET) as usize].as_bytes()[(b + OFFSET) as usize] != b'1'
            {
                perimeter.insert([a.div_euclid(6), b.div_euclid(6)]);
            }
        }
    }
    let mut zones = crate::raid::deployment_zones(&perimeter, fog);
    if perimeter.len() > owned.len() {
        // The outer approach rounds the HQ buffer up to whole plots. Restore
        // safe cells on the actual border inside those virtual plots, even
        // when water separates a strip of beach from all other landing cells.
        let edge = crate::raid::deployment_zones(&owned, fog);
        for [a, b] in crate::raid::dry_landing_cells(&edge, water) {
            if perimeter.contains(&[a.div_euclid(6), b.div_euclid(6)])
                && outside_hq_buffer([x, y, w, h], [a, b])
            {
                zones.push(Zone {
                    name: format!("landing_{a}_{b}"),
                    x: a,
                    y: b,
                    w: 1,
                    h: 1,
                    kind: 2,
                });
            }
        }
    }
    Ok(zones)
}

fn connected(plots: &Plots) -> bool {
    let Some(&first) = plots.first() else {
        return false;
    };
    let mut seen = Plots::from([first]);
    let mut stack = vec![first];
    while let Some(p) = stack.pop() {
        for q in neighbours(p) {
            if plots.contains(&q) && seen.insert(q) {
                stack.push(q);
            }
        }
    }
    seen.len() == plots.len()
}

pub(super) fn compact(
    scene: &Scene,
    state: &mut State,
    level: i64,
    slot: u32,
) -> Result<(), String> {
    let mut keep: Plots = state.owned_plots()?.into_iter().collect();
    let seed = scene.progression.as_ref().unwrap().seed_preferences["expansionsMap"]
        .as_object()
        .unwrap();
    let mut fixed = Plots::new();
    for id in seed.keys() {
        fixed.insert(expansion_position(
            id.parse().map_err(|_| "Invalid seed plot")?,
        )?);
    }
    let mut troops = Plots::new();
    for e in state.world_entities(scene)? {
        if !(1000..4000).contains(&e.type_id) || matches!(e.type_id, 1026 | 1028) {
            continue;
        }
        let [x, y, w, h] = e.footprint().map(|n| n as i32);
        let pos = [e.x as i32, e.y as i32];
        if (2000..3000).contains(&e.type_id) {
            troops.insert(pos);
        }
        if e.type_id == HARVESTER && level >= HARVESTER_DEFENCE_LEVEL {
            for id in harvester_buffer_plots(scene, pos) {
                fixed.insert(expansion_position(id as i32)?);
            }
        }
        for a in x..x + w {
            for b in y..y + h {
                fixed.insert([a.div_euclid(6), b.div_euclid(6)]);
            }
        }
        if slot < STANDARD_SLOTS && troop_role(e.type_id) == 0 {
            for a in -3i32..=3 {
                for b in -3i32..=3 {
                    if a.abs() + b.abs() <= 3 {
                        fixed.insert([(pos[0] + a).div_euclid(6), (pos[1] + b).div_euclid(6)]);
                    }
                }
            }
        }
    }
    let mut removed = vec![];
    while keep.len() > minimum(level, slot) {
        let mut candidates: Vec<_> = keep
            .difference(&fixed)
            .copied()
            .filter_map(|p| {
                let n = neighbours(p).iter().filter(|q| keep.contains(*q)).count();
                (n < 4).then_some((n, p))
            })
            .collect();
        candidates.sort_unstable();
        let Some((_, p)) = candidates.into_iter().find(|&(_, p)| {
            keep.remove(&p);
            if connected(&keep) {
                true
            } else {
                keep.insert(p);
                false
            }
        }) else {
            break;
        };
        removed.push(p);
    }
    // Keep a route for every squad when restoring the original vegetation.
    while !removed.is_empty() {
        let mut copy = state.clone();
        apply(scene, &mut copy, &keep)?;
        let reachable = reachable(scene, &copy, &[]);
        if reachable.is_ok_and(|cells| troops.is_subset(&cells)) {
            *state = copy;
            break;
        }
        keep.insert(removed.pop().unwrap());
    }
    Ok(())
}

fn apply(scene: &Scene, state: &mut State, keep: &Plots) -> Result<(), String> {
    let mut owned = scene.progression.as_ref().unwrap().seed_preferences["expansionsMap"].clone();
    let mut restored = BTreeSet::new();
    for e in scene.entities.iter().filter(|e| e.kind == "obstacles") {
        if !keep.contains(&[(e.x as i32).div_euclid(6), (e.y as i32).div_euclid(6)]) {
            state.entities.insert(e.uid.clone(), e.archived.clone());
            restored.insert(e.uid.clone());
        }
    }
    let mut wanted: BTreeSet<_> = BTreeSet::new();
    for a in state
        .actions
        .iter()
        .filter(|a| a.kind.starts_with("land_buy_"))
    {
        if keep.contains(&expansion_position(a.recipe as i32)?) {
            wanted.insert(a.recipe);
        }
    }
    let old = std::mem::take(&mut state.actions);
    let systems = state.systems.as_mut().unwrap();
    let seed_count = owned.as_object().unwrap().len();
    let mut acquired = Plots::new();
    for id in owned.as_object().unwrap().keys() {
        acquired.insert(expansion_position(id.parse().map_err(|_| "Invalid land")?)?);
    }
    // Reuse the exact purchase receipts in connected order. A shorter path to
    // a retained parcel can become necessary when a former bridge was removed.
    let mut purchases = vec![];
    while !wanted.is_empty() {
        let a = old
            .iter()
            .find(|a| {
                a.kind.starts_with("land_buy_")
                    && wanted.contains(&a.recipe)
                    && expansion_position(a.recipe as i32)
                        .is_ok_and(|p| neighbours(p).iter().any(|q| acquired.contains(q)))
            })
            .ok_or("Disconnected bot territory")?;
        acquired.insert(expansion_position(a.recipe as i32)?);
        owned[a.recipe.to_string()] = 1.into();
        wanted.remove(&a.recipe);
        purchases.push(a);
    }
    let mut purchases = purchases.into_iter();
    for a in &old {
        if restored.contains(&a.uid) && a.kind.starts_with("obstacle_") {
            continue;
        }
        // Preserve every retained sequence number. Training orders use the
        // original sequence to select historical Academy time bonuses.
        let mut entry = if a.kind.starts_with("land_buy_") {
            let Some(receipt) = purchases.next() else {
                continue;
            };
            let mut r = receipt.clone();
            r.at = a.at;
            r.at_ms = a.at_ms;
            r
        } else {
            a.clone()
        };
        entry.sequence = a.sequence;
        state.actions.push(entry);
    }
    systems.preferences.insert("expansionsMap".into(), owned);
    systems.achievement("buy_expansions", (keep.len() - seed_count) as i64, true);
    state.validate(scene)
}
