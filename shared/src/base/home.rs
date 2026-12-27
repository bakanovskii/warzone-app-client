//! Home map bindings. Never patch Scene entities or reapply positions to a save.
use crate::{Scene, battle::OFFSET, production::Entities};
use std::collections::BTreeMap;

struct Placement {
    uid: &'static str,
    type_id: u32,
    x: i32,
    y: i32,
    direction: u32,
}

pub(super) struct Stack {
    cell: [i32; 2],
    pub(super) visible: &'static str,
    pub(super) hidden: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/home.rs"));

pub(crate) fn stacked(uid: &str) -> bool {
    STACKED
        .iter()
        .any(|pair| pair.visible == uid || pair.hidden == uid)
}

pub(super) fn place(entities: &mut Entities) -> Result<(), String> {
    for p in INITIAL {
        let v = entities
            .get_mut(p.uid)
            .ok_or_else(|| format!("Missing home placement UID {}", p.uid))?;
        // The archive stores positions in the padded 128-cell grid.
        v["x"] = (p.x + OFFSET).into();
        v["y"] = (p.y + OFFSET).into();
        v["direction"] = p.direction.into();
    }
    Ok(())
}

// Check the source archive once, before the AI lab can replace the starter army.
pub(crate) fn validate(scene: &Scene) -> Result<(), String> {
    let mut movable: BTreeMap<_, _> = scene
        .entities
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "buildings" | "units") && !e.is_crystal_field())
        .map(|e| (e.uid.as_str(), e.type_id))
        .collect();
    for p in INITIAL {
        if movable.remove(p.uid) != Some(p.type_id) {
            return Err(format!(
                "Home placement does not match archive UID {}",
                p.uid
            ));
        }
    }
    if let Some(uid) = movable.keys().next() {
        return Err(format!("Missing home placement for archive UID {uid}"));
    }
    let mut cells = BTreeMap::<_, Vec<_>>::new();
    for e in scene.entities.iter().filter(|e| e.kind == "obstacles") {
        cells
            .entry([e.x as i32, e.y as i32])
            .or_default()
            .push(e.uid.as_str());
    }
    for pair in STACKED {
        let Some(ids) = cells.remove(&pair.cell) else {
            return Err(format!("Missing obstacle pair at {:?}", pair.cell));
        };
        if ids.len() != 2 || !ids.contains(&pair.visible) || !ids.contains(&pair.hidden) {
            return Err(format!("Unexpected obstacles at {:?}", pair.cell));
        }
    }
    if cells.values().any(|ids| ids.len() > 1) {
        return Err("Undeclared overlapping obstacles in home map".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::production::State;
    use std::path::Path;

    #[test]
    fn new_profiles_use_the_layout_and_imported_positions_still_validate() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let mut state = State::seed(&scene, "home".into()).unwrap();
        assert_eq!(state.camera, CAMERA);
        for p in INITIAL {
            let v = &state.entities[p.uid];
            assert_eq!(v["x"], p.x + OFFSET);
            assert_eq!(v["y"], p.y + OFFSET);
            assert_eq!(v["direction"], p.direction);
        }
        // Recreate a profile from before the layout was configurable.
        state.camera = scene.camera;
        state.entities = scene
            .entities
            .iter()
            .map(|e| (e.uid.clone(), e.archived.clone()))
            .collect();
        state.validate(&scene).unwrap();
    }

    #[test]
    fn wrong_starter_type_and_missing_obstacle_are_rejected() {
        let mut scene =
            Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let slot = scene
            .entities
            .iter()
            .position(|e| e.uid == INITIAL[0].uid)
            .unwrap();
        scene.entities[slot].type_id = 0;
        assert!(validate(&scene).is_err());
        scene.entities[slot].type_id = INITIAL[0].type_id;
        scene.entities.retain(|e| e.uid != STACKED[0].hidden);
        assert!(validate(&scene).is_err());
    }
}
