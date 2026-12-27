//! Extra local-only opponents. Invoked only for a new recognised fixture when
//! both WARZONE_TEST and WARZONE_TEST_RAIDS are enabled; never resets a save.
use warzone_shared::{
    Scene,
    expansions::Payment,
    production::{Command, ProductionSource, State},
    world::{NewPlacement, SE, SW},
};

pub fn army(name: &str) -> Option<&'static [u32]> {
    Some(match name {
        "ai-rifles" => &[2001, 2001, 2001, 2001, 2001, 2001, 2001, 2001],
        "ai-snipers" => &[2017, 2017, 2017, 2001, 2001, 2001, 2001],
        "ai-rush" => &[2005, 2005, 2005, 2007, 2007, 2001, 2001],
        "ai-armor" => &[2015, 2009, 2009, 2011, 2001],
        "ai-hq" => &[2017, 2017, 2005, 2005, 2001, 2001, 2001, 2001, 2007],
        "ai-gambit" => &[2005, 2005, 2007, 2007, 2001, 2001, 2017],
        "ai-tester" => &[
            2001, 2001, 2001, 2001, 2005, 2005, 2017, 2017, 2015, 2007, 2011,
        ],
        _ => return None,
    })
}

fn position(
    state: &State,
    scene: &Scene,
    id: u32,
    preferred: [i32; 2],
) -> Result<[i32; 2], String> {
    let mut cells: Vec<_> = state
        .owned_plots()?
        .into_iter()
        .flat_map(|[x, y]| {
            (6 * x..6 * x + 6).flat_map(move |a| (6 * y..6 * y + 6).map(move |b| [a, b]))
        })
        .collect();
    cells.sort_by_key(|&[x, y]| ((x - preferred[0]).abs() + (y - preferred[1]).abs(), x, y));
    cells
        .into_iter()
        .find(|&[x, y]| state.placement_type(scene, id, "", x, y, SE).is_ok())
        .ok_or_else(|| format!("No room for local test object {id}"))
}

pub(crate) fn build(
    state: &mut State,
    scene: &Scene,
    id: u32,
    wall: &mut i64,
    entropy: &mut impl FnMut() -> Result<u32, String>,
) -> Result<String, String> {
    let [x, y] = position(state, scene, id, [62, 61])?;
    *state = state
        .buy_building(
            scene,
            NewPlacement::new(id, [x, y], SE),
            *wall,
            &mut *entropy,
        )?
        .0;
    let uid = state
        .selected
        .clone()
        .ok_or("New fixture building not selected")?;
    *wall += state.entities[&uid]["buildTotalTime"].as_i64().unwrap_or(0) + 1;
    if state.construction_pending(scene, &uid) {
        *state = state.finish_construction(scene, &uid, *wall, entropy)?.0;
    }
    Ok(uid)
}

pub fn seed(state: &mut State, scene: &Scene, name: &str) -> Result<(), String> {
    let roster = army(name).ok_or("Unknown AI test base")?;
    let level = 14;
    let exp = scene
        .progression
        .as_ref()
        .and_then(|c| c.levels.iter().find(|v| v.id == level))
        .ok_or("Missing fixture level")?
        .experience;
    state.resources.extend([
        ("level".into(), level),
        ("exp".into(), exp),
        ("playMoney".into(), 20_000_000),
        ("realMoney".into(), 100_000),
        ("fuel".into(), 100_000),
        ("iron".into(), 100_000),
    ]);
    for key in [
        "TutorialComplete",
        "tutorialCompleted",
        "Mission-5000",
        "TutorialPVPComplete",
    ] {
        state
            .systems
            .as_mut()
            .ok_or("Missing fixture preferences")?
            .set(key.into(), 1);
    }
    for v in state
        .entities
        .values_mut()
        .filter(|v| v["isInBattle"] == true)
    {
        v["isInBattle"] = false.into();
    }
    state.sync_preferences();
    let mut wall = crate::profile::clock() / 1000 - 30 * 86400;
    let mut word = name
        .bytes()
        .fold(71u32, |a, b| a.wrapping_mul(31).wrapping_add(u32::from(b)));
    let mut entropy = || {
        word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Ok(word)
    };
    // Expand near the HQ, keeping normal land purchases and placement rules.
    while state.owned_plots()?.len() < 16 {
        let id = state
            .available_expansions(scene)
            .into_iter()
            .min_by_key(|&id| {
                warzone_shared::world::expansion_position(id as i32)
                    .map(|[x, y]| (x - 8).abs() + (y - 8).abs())
                    .unwrap_or(i32::MAX)
            })
            .ok_or("No expansion for fixture base")?;
        *state = state.buy_expansion(scene, id, Payment::Coins, wall)?.0;
    }
    let existing: Vec<_> = state
        .entities
        .iter()
        .filter(|(_, v)| {
            v["isDeleted"] != true
                && v["type"]
                    .as_u64()
                    .is_some_and(|id| (2000..3000).contains(&id))
        })
        .map(|(uid, _)| uid.clone())
        .collect();
    for uid in existing {
        *state = state.demolish(scene, &uid, wall)?.0;
    }
    for _ in 0..6 {
        build(state, scene, 1003, &mut wall, &mut entropy)?;
    }
    let barracks = build(state, scene, 1005, &mut wall, &mut entropy)?;
    let factory = build(state, scene, 1006, &mut wall, &mut entropy)?;
    let research = build(state, scene, 1020, &mut wall, &mut entropy)?;
    if matches!(name, "ai-armor" | "ai-hq" | "ai-gambit") {
        for id in [1007, 1010] {
            build(state, scene, id, &mut wall, &mut entropy)?;
        }
    }
    // Research and training use the real receipt-producing APIs as well.
    for id in [10000, 10002, 10004, 10003, 10005, 10006] {
        if state.research_ready(id) {
            continue;
        }
        let r = &scene.research.as_ref().ok_or("Missing research")?.items[&id];
        if level < r.min_level {
            *state = state.unlock_research(scene, &research, id, wall)?.0;
        }
        *state = state.buy_research(scene, &research, id, wall)?.0;
    }
    for (n, &id) in roster.iter().enumerate() {
        let uid = if matches!(id, 2001 | 2005 | 2017) {
            &barracks
        } else {
            &factory
        };
        *state = state
            .workshop_apply(
                scene,
                &Command::Start {
                    uid: uid.clone(),
                    recipe: id,
                },
                wall,
                &mut entropy,
            )?
            .0;
        let started = state.entities[uid]["productionStartTime"]
            .as_i64()
            .ok_or("Missing training start")?;
        wall += scene.workshop.as_ref().ok_or("Missing workshop")?.recipes[&id].seconds + 1;
        let preferred = match name {
            "ai-snipers" if id == 2017 => [48 + (n % 3) as i32 * 2, 46],
            "ai-hq" => [46 + (n % 4) as i32 * 2, 44 + (n / 4) as i32 * 2],
            "ai-armor" => [43 + (n % 3) as i32 * 3, 42 + (n / 3) as i32 * 3],
            "ai-gambit" => [42 + (n % 3) as i32 * 3, 43 + (n / 3) as i32 * 2],
            _ => [42 + (n % 4) as i32 * 2, 42 + (n / 4) as i32 * 3],
        };
        let [x, y] = position(state, scene, id, preferred)?;
        *state = state
            .place_trained_unit(
                scene,
                &ProductionSource {
                    uid: uid.clone(),
                    started,
                },
                NewPlacement::new(id, [x, y], SW),
                wall,
                &mut entropy,
            )?
            .0;
    }
    if wall > crate::profile::clock() / 1000 {
        return Err("Fixture clock advanced into the future".into());
    }
    state.resources.extend([
        ("playMoney".into(), 250_000),
        ("fuel".into(), 2000),
        ("iron".into(), 300),
        ("realMoney".into(), 1000),
    ]);
    state.selected = None;
    state.sync_preferences();
    state.validate(scene)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_ai_bases_have_valid_receipts_and_distinct_complete_armies() {
        let scene =
            Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
                .unwrap();
        for name in crate::auth::FIXTURES
            .iter()
            .filter(|n| n.starts_with("ai-"))
        {
            let mut state = State::seed(&scene, "fixture".into()).unwrap();
            seed(&mut state, &scene, name).unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut expected = army(name).unwrap().to_vec();
            expected.sort();
            let mut actual: Vec<_> = state
                .entities
                .values()
                .filter(|v| v["isDeleted"] != true)
                .filter_map(|v| v["type"].as_u64())
                .filter(|id| (2000..3000).contains(id))
                .map(|id| id as u32)
                .collect();
            actual.sort();
            assert_eq!(actual, expected, "{name}");
            assert!(state.mission.is_none());
            assert!(state.population(&scene).0 <= state.population(&scene).1);
            let restored: State =
                serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
            restored.validate(&scene).unwrap();
        }
    }
}
