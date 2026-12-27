//! Explicit upgrades for fixed home geometry. Gameplay receipts always keep
//! the original object UID. Never relocate a player object to make an edit fit.

use super::{BTreeMap, BTreeSet, GRID, OFFSET, Scene, State, footprint, number, position};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObstacleMove {
    start: [i32; 2],
    end: [i32; 2],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TerrainEdit {
    cell: [i32; 2],
    wet: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeMigration {
    version: u32,
    moves: BTreeMap<String, ObstacleMove>,
    water: Vec<TerrainEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnchangedHome {
    version: u32,
    unchanged_home: String,
}

// Keep in sync with tools/maps/compare_scenes.py. Scene loading sorts entities
// by depth, so the digest orders them by UID and uses integral map cells.
fn home_fingerprint(water: &[String], entities: &[crate::Entity]) -> Result<String, String> {
    let mut objects = BTreeMap::new();
    for e in entities {
        let [x, y] = position(&e.archived)?.map(|v| v - OFFSET);
        if e.x != f64::from(x)
            || e.y != f64::from(y)
            || e.archived["uid"] != e.uid
            || e.archived["type"] != e.type_id
            || e.archived["direction"] != e.direction
            || [e.width, e.height]
                .iter()
                .any(|v| !(1.0..=32.0).contains(v) || v.fract() != 0.0)
        {
            return Err(format!("Invalid home geometry for {}", e.uid));
        }
        let shape = (
            &e.kind,
            e.type_id,
            e.direction,
            x,
            y,
            e.width as i32,
            e.height as i32,
        );
        if objects.insert(&e.uid, shape).is_some() {
            return Err(format!("Repeated home UID {}", e.uid));
        }
    }
    let bytes = serde_json::to_vec(&(water, objects)).map_err(|e| e.to_string())?;
    Ok(crate::save::digest(&bytes))
}

fn archive(cell: [i32; 2]) -> Result<[i32; 2], String> {
    if cell.iter().any(|v| !(-OFFSET..GRID - OFFSET).contains(v)) {
        return Err("Invalid migration cell".into());
    }
    Ok(cell.map(|v| v + OFFSET))
}

impl HomeMigration {
    /// An offline installation also has the original pack. Check its actual
    /// geometry before taking the seed-only path, even outside release tooling.
    pub fn from_pack(scene: &Scene, previous: &str, source: &[u8]) -> Result<Option<Self>, String> {
        let plan = Self::from_scene(scene, previous)?;
        if let Some(expected) =
            scene.provenance["home_migrations"][previous]["unchanged_home"].as_str()
        {
            #[derive(Deserialize)]
            struct Source {
                world: Mask,
                entities: Vec<crate::Entity>,
            }
            #[derive(Deserialize)]
            struct Mask {
                water: Vec<String>,
            }
            let old: Source = serde_json::from_slice(source).map_err(|e| e.to_string())?;
            if home_fingerprint(&old.world.water, &old.entities)? != expected {
                return Err("Source home geometry differs from unchanged_home".into());
            }
        }
        Ok(plan)
    }

    pub fn from_scene(scene: &Scene, previous: &str) -> Result<Option<Self>, String> {
        let Some(plans) = scene.provenance.get("home_migrations") else {
            return Ok(None);
        };
        let raw = plans
            .get(previous)
            .ok_or("Missing direct home migration for this seed")?;
        if raw.get("unchanged_home").is_some() {
            let alias: UnchangedHome =
                serde_json::from_value(raw.clone()).map_err(|e| e.to_string())?;
            let world = scene.world.as_ref().ok_or("Missing home geometry")?;
            if alias.version != 1
                || home_fingerprint(&world.water, &scene.entities)? != alias.unchanged_home
            {
                return Err("Target home geometry differs from unchanged_home".into());
            }
            return Ok(None);
        }
        let plan: Self = serde_json::from_value(raw.clone()).map_err(|e| e.to_string())?;
        if plan.version != 1 || (plan.moves.is_empty() && plan.water.is_empty()) {
            return Err("Unsupported or empty home migration".into());
        }
        let world = scene.world.as_ref().ok_or("Missing home geometry")?;
        let mut edited = BTreeSet::new();
        for edit in &plan.water {
            let [x, y] = archive(edit.cell)?;
            let target = world
                .water
                .get(x as usize)
                .and_then(|row| row.as_bytes().get(y as usize));
            if !edited.insert(edit.cell) || target != Some(&if edit.wet { b'1' } else { b'0' }) {
                return Err("Invalid migrated shoreline".into());
            }
        }
        let mut targets = BTreeSet::new();
        for (uid, movement) in &plan.moves {
            let object = scene
                .entities
                .iter()
                .find(|e| &e.uid == uid)
                .ok_or("Missing migrated obstacle")?;
            archive(movement.start)?;
            if movement.start == movement.end
                || !targets.insert(movement.end)
                || object.kind != "obstacles"
                || object.width != 1.
                || object.height != 1.
                || crate::base::home::stacked(uid)
                || position(&object.archived)? != archive(movement.end)?
            {
                return Err(format!("Invalid migrated obstacle {uid}"));
            }
        }
        Ok(Some(plan))
    }

    /// Check every affected footprint before changing this in-memory profile.
    /// The caller validates the result and commits the new seed atomically.
    pub fn apply(&self, scene: &Scene, state: &mut State) -> Result<(), String> {
        if state
            .mission
            .as_ref()
            .is_some_and(|s| s.id == crate::online::RAID)
        {
            return Err("Finish the active raid before changing home geometry".into());
        }
        let world = scene.world.as_ref().ok_or("Missing home geometry")?;
        let pending = state.pending_obstacle_clears()?;
        let mut reserved = BTreeSet::new();
        for edit in self.water.iter().filter(|e| e.wet) {
            reserved.insert(archive(edit.cell)?);
        }
        for (uid, movement) in &self.moves {
            let original = state.entities.get(uid).ok_or("Missing saved obstacle")?;
            if position(original)? != archive(movement.start)? {
                return Err(format!("Unexpected source cell for {uid}"));
            }
            if pending.contains_key(uid) {
                return Err(format!("Obstacle {uid} is still being cleared"));
            }
            if original["isDeleted"] != true && !reserved.insert(archive(movement.end)?) {
                return Err(format!("Occupied migration target for {uid}"));
            }
        }
        for (uid, v) in &state.entities {
            if self.moves.contains_key(uid) || state.hidden_obstacle(uid) {
                continue;
            }
            if v["isDeleted"] == true
                && !crate::unit_recovery::paid(v)
                && !crate::unit_recovery::visible(v, state.last_action_time)
            {
                continue;
            }
            let id = number(v, "type") as u32;
            let def = world.catalog.get(&id).ok_or("Unknown saved object type")?;
            let [x, y, w, h] = footprint(def, position(v)?, number(v, "direction") as u32);
            for a in x..x + w {
                for b in y..y + h {
                    if reserved.contains(&[a, b]) {
                        return Err(format!(
                            "Migration cell ({}, {}) occupied by {uid}",
                            a - OFFSET,
                            b - OFFSET
                        ));
                    }
                }
            }
        }
        for (uid, movement) in &self.moves {
            let v = state
                .entities
                .get_mut(uid)
                .ok_or("Missing saved obstacle")?;
            let [x, y] = archive(movement.end)?;
            v["x"] = x.into();
            v["y"] = y.into();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Same home as tools/maps/test_compare_scenes.py::fixture.
    const HOME: &str = "410f2cb5da348ba3157a1c57c179f3dfc29f875a91f6f43ece3e024acfd453e5";

    #[test]
    fn metadata_release_keeps_earlier_geometry_migration_and_checks_both_packs() {
        let mut scene: Scene = serde_json::from_value(json!({
            "format": "warzone-desktop-scene-v1",
            "projection": {"half_width": 62, "half_height": 32, "offset_x": 66, "offset_y": 46},
            "camera": [0, 0, 1], "textures": {}, "terrain": [],
            "resources": {}, "font": "", "provenance": {"archive_coordinate_offset": 16},
            "world": {"grid_size": 128, "water": vec!["0".repeat(128); 128], "catalog": {}},
            "entities": [{
                "uid": "base", "type_id": 10, "kind": "buildings", "name": "", "tracks": [],
                "x": 12, "y": 20, "direction": 1048576, "width": 4, "height": 4,
                "archived": {"uid": "base", "type": 10, "x": 28, "y": 36, "direction": 1048576}
            }]
        }))
        .unwrap();
        let source = serde_json::to_vec(&scene).unwrap();
        scene.provenance["home_migrations"] = json!({
            "a": {"version":1,"moves":{},"water":[{"cell":[22,67],"wet":false}]},
            "b": {"version":1,"unchanged_home":HOME}
        });
        assert!(HomeMigration::from_scene(&scene, "a").unwrap().is_some());
        assert!(HomeMigration::from_scene(&scene, "b").unwrap().is_none());
        assert!(
            HomeMigration::from_pack(&scene, "b", &source)
                .unwrap()
                .is_none()
        );
        assert!(HomeMigration::from_scene(&scene, "unknown").is_err());
        let mut changed = scene.clone();
        changed.world.as_mut().unwrap().water[0].replace_range(..1, "1");
        let old = serde_json::to_vec(&changed).unwrap();
        assert!(HomeMigration::from_pack(&scene, "b", &old).is_err());
        assert!(HomeMigration::from_scene(&changed, "b").is_err());
        changed = scene.clone();
        changed.entities[0].width = 3.0;
        assert!(HomeMigration::from_scene(&changed, "b").is_err());
        for invalid in [
            json!({"version":1,"moves":{},"water":[]}),
            json!({"version":2,"unchanged_home":HOME}),
            json!({"version":1,"unchanged_home":HOME,"moves":{}}),
        ] {
            scene.provenance["home_migrations"]["b"] = invalid;
            assert!(HomeMigration::from_scene(&scene, "b").is_err());
        }
    }
}
