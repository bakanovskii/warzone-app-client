//! Quest links and tutorial sequences use the same compiled data in the game and API.
use crate::{Scene, battle::TutorialStep, pvp, quest_navigation};
use serde::Deserialize;

#[derive(Deserialize)]
struct Guides {
    navigation: quest_navigation::Config,
    tutorial: Vec<TutorialStep>,
    pvp: Vec<pvp::Step>,
}

pub(crate) fn apply(scene: &mut Scene) -> Result<(), String> {
    let guides: Guides =
        serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/guides.json")))
            .map_err(|e| format!("Invalid compiled guides: {e}"))?;
    if scene.progression.is_some() {
        scene.quest_navigation = Some(guides.navigation.into());
    }
    if let Some(combat) = &mut scene.combat {
        // The text stays as a locale key. The story UI resolves it after the
        // player has selected a language. Unit targets belong to this mission.
        let mission = combat
            .missions
            .get("tutorial_mission")
            .ok_or("Missing tutorial mission")?;
        for step in &guides.tutorial {
            if !step.unit.is_empty()
                && !mission
                    .entities
                    .iter()
                    .any(|e| e.uid == step.unit && e.fraction == "enemy")
            {
                return Err(format!("Unknown enemy for tutorial step {}", step.id));
            }
        }
        combat.tutorial_steps = guides.tutorial;
        if let Some(pvp) = &mut combat.pvp {
            pvp.steps = guides.pvp;
        }
    }
    Ok(())
}
