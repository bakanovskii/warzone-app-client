//! Offline land planning. Only occupied, connecting and level-appropriate
//! parcels are bought. The safe first-turn perimeter is independent of them.
use super::*;

type Plots = BTreeSet<[i32; 2]>;

/// Starter players cluster around six plots, with rapid expansion through
/// the early twenties. Smooth that curve, then add a plot every two levels
/// beyond 20. Large garrisons and the harvester can require more space.
pub(super) fn minimum(level: i64, slot: u32) -> usize {
    let n = level as usize;
    let base = match n {
        5..=9 => 6 + (n - 5) / 2,
        10..=20 => n - 1,
        _ => 19 + (n - 20) / 2,
    };
    base + tier_index(slot)
}

/// The same virtual perimeter must be used for validation and matchmaking.
/// Expand around the complete footprint, including diagonal approach squares.
pub(crate) fn protected_plots(scene: &Scene, state: &State) -> Result<Plots, String> {
    let mut plots: Plots = state.owned_plots()?.into_iter().collect();
    let [x, y, w, h] = state
        .world_entities(scene)?
        .into_iter()
        .find(|e| e.type_id == 1000)
        .ok_or("Bot has no headquarters")?
        .footprint()
        .map(|n| n as i32);
    let r = HQ_MIN_LANDING_DISTANCE - 1;
    let water = &scene.world.as_ref().ok_or("No world")?.water;
    for a in x - r..x + w + r {
        for b in y - r..y + h + r {
            if (0..128).contains(&(a + 16))
                && (0..128).contains(&(b + 16))
                && water[(a + 16) as usize].as_bytes()[(b + 16) as usize] != b'1'
            {
                plots.insert([a.div_euclid(6), b.div_euclid(6)]);
            }
        }
    }
    Ok(plots)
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
