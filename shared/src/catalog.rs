//! Bind the compiled tables to the pack's localized names and art by stable ID.
//! Never serialize the pack or the large sprite and mission trees to apply rules.
use crate::Scene;
use serde::de::DeserializeOwned;
use serde_json::Value;

const COMPILED_BALANCE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/balance.json"));

fn read<T: DeserializeOwned>(source: &Value, key: &str) -> Result<T, String> {
    let value = source
        .get(key)
        .ok_or_else(|| format!("Missing balance field {key}"))?;
    T::deserialize(value).map_err(|e| format!("Invalid balance field {key}: {e}"))
}

// These assignments are checked against the actual game field types.
macro_rules! bind {
    ($dst:ident, $row:expr, $($field:ident),+ $(,)?) => {{
        let row: &Value = $row;
        $($dst.$field = read(row, stringify!($field))?;)+
    }};
}

// Some art-only exports predate the optional PC units. Never create an
// unrenderable object to match a row in the catalog. In the other direction,
// every playable row must use configured rules, including newly imported IDs.
macro_rules! bind_rows {
    ($dst:expr, $table:expr, $($field:ident),+) => {{
        let table = &$table;
        for (id, entry) in $dst.iter_mut() {
            let row = table.get(id.to_string()).ok_or_else(|| {
                format!("Missing configured rules for {} ID {id}", stringify!($dst))
            })?;
            bind!(entry, row, $($field),+);
        }
    }};
}

pub(crate) fn apply(scene: &mut Scene) -> Result<(), String> {
    let tables: Value = serde_json::from_slice(COMPILED_BALANCE).map_err(|e| {
        format!(
            "{} {}: {e}",
            crate::tuning::BALANCE_MARKER,
            crate::tuning::CONTRACT_MARKER
        )
    })?;
    bind!(scene, &tables, resources);
    if let Some(c) = &mut scene.pricing {
        **c = read(&tables, "pricing")?;
    }
    if let Some(c) = &mut scene.obstacles {
        c.types = read(&tables, "obstacles")?;
    }
    if let Some(c) = &mut scene.expansions {
        c.prices = read(&tables, "plots")?;
        bind!(c, &tables, available);
    }
    if let Some(c) = &mut scene.construction {
        bind_rows!(
            c.buildings,
            tables["buildings"],
            min_level,
            cost,
            times,
            limits,
            awards
        );
    }
    if let Some(c) = &mut scene.shop {
        bind_rows!(
            c.items,
            tables["shop"],
            min_level,
            cost,
            limits,
            research,
            unlock_points,
            unlock_price
        );
        for (id, item) in &mut c.items {
            let row = &tables["shop"][id.to_string()];
            if row.get("stats").is_some() {
                bind!(item, row, stats, ability);
            }
        }
    }
    if let Some(c) = &mut scene.lifecycle {
        bind!(c, &tables, sales, repairs, prices);
    }
    if let Some(c) = &mut scene.economy {
        bind!(c, &tables, inventory, recipes);
        c.buildings = read(&tables, "producers")?;
        let levels: Vec<crate::systems::Level> = read(&tables, "levels")?;
        c.level_experience = levels.iter().map(|l| (l.id, l.experience)).collect();
    }
    if let Some(c) = &mut scene.workshop {
        bind!(c, &tables, population);
        c.buildings = read(&tables, "workshops")?;
        bind_rows!(
            c.recipes,
            tables["training"],
            seconds,
            min_level,
            research,
            unlock_price,
            cost,
            items,
            output,
            experience,
            probability
        );
    }
    if let Some(c) = &mut scene.research {
        bind_rows!(
            c.items,
            tables["research"],
            seconds,
            unit,
            min_level,
            parent,
            entity,
            unlock_price,
            cost,
            items
        );
    }
    if let Some(c) = &mut scene.upgrades {
        bind_rows!(
            c.items,
            tables["upgrades"],
            seconds,
            unlock_price,
            parents,
            research,
            cost,
            items,
            modifiers
        );
    }
    if let Some(c) = &mut scene.achievements {
        for entry in &mut c.definitions {
            entry.tiers = read(&tables["achievements"], &entry.id.to_string())?;
        }
    }
    if let Some(c) = &mut scene.progression {
        bind!(c, &tables, levels, energy_recover_seconds);
        for (k, v) in &scene.resources {
            c.seed_preferences.insert(k.clone(), (*v).into());
        }
        bind_rows!(c.special_items, tables["special_items"], cost, outputs);
        for quest in &mut c.quests {
            let row = &tables["quests"][quest.id.to_string()];
            bind!(quest, row, level, parents, awards);
            let exercises = row["exercises"]
                .as_array()
                .ok_or("Missing quest exercises")?;
            if exercises.len() != quest.exercises.len() {
                return Err(format!("Quest {} needs matching exercise labels", quest.id));
            }
            for (exercise, data) in quest.exercises.iter_mut().zip(exercises) {
                bind!(exercise, data, kind, value, item_id, recipes);
            }
        }
    }
    if let Some(c) = &mut scene.combat {
        bind_rows!(
            c.defs,
            tables["stats"],
            health,
            attack,
            distance,
            speed,
            ability,
            heavy
        );
        bind_missions(c, &tables)?;
        c.destroy_bonuses = read(&tables, "campaign_drops")?;
        if let Some(pvp) = &mut c.pvp {
            bind!(pvp, &tables, destroy);
            let loot = &mut pvp.loot;
            bind!(loot, &tables, weights, bonuses);
        }
    }
    Ok(())
}

// The pack owns mission geometry and triggers. Applying the reward row of
// another mission can corrupt completion and bonus receipts under its ID.
// Runtime raid previews are installed later, outside this static catalog.
fn bind_missions(c: &mut crate::battle::Config, tables: &Value) -> Result<(), String> {
    let ids: std::collections::BTreeMap<String, u32> = read(tables, "mission_ids")?;
    for (name, mission) in c.missions.iter_mut() {
        let expected = ids
            .get(name)
            .ok_or_else(|| format!("Unknown mission in scene: {name}"))?;
        if mission.mission != *name || mission.mission_id != *expected {
            return Err(format!(
                "Mission {name} expects ID {expected}, scene contains {} ({})",
                mission.mission, mission.mission_id
            ));
        }
        let row = &tables["missions"][name.as_str()];
        bind!(
            mission,
            row,
            no_bonuses,
            unlock_price,
            parent,
            awards,
            min_descent
        );
    }
    if let Some(name) = ids.keys().find(|k| !c.missions.contains_key(*k)) {
        return Err(format!("Missing catalog mission in scene: {name}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_catalog_row_matches_the_prepared_scene() {
        // Binding skips unsupported assets in older packs. The current pack must
        // cover every editable row, and cannot introduce an unpriced extra type.
        use crate::online::{SCOUT_ZOMBIE, SKALOV, ZOMBIE};
        use serde_json::to_value;
        use std::collections::BTreeSet;

        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let tables: Value = serde_json::from_slice(COMPILED_BALANCE).unwrap();
        let mut shop = to_value(&scene.shop.as_ref().unwrap().items).unwrap();
        // These three offline-only offers are added from separate price parameters.
        for id in [SKALOV, ZOMBIE, SCOUT_ZOMBIE] {
            let row = shop
                .as_object_mut()
                .unwrap()
                .remove(&id.to_string())
                .unwrap();
            assert_eq!(
                row["cost"]["realMoney"],
                crate::zombies::shop_price(id).unwrap()
            );
        }
        for (name, bound) in [
            (
                "buildings",
                to_value(&scene.construction.as_ref().unwrap().buildings).unwrap(),
            ),
            ("shop", shop),
            (
                "training",
                to_value(&scene.workshop.as_ref().unwrap().recipes).unwrap(),
            ),
            (
                "research",
                to_value(&scene.research.as_ref().unwrap().items).unwrap(),
            ),
            (
                "upgrades",
                to_value(&scene.upgrades.as_ref().unwrap().items).unwrap(),
            ),
            (
                "special_items",
                to_value(&scene.progression.as_ref().unwrap().special_items).unwrap(),
            ),
            (
                "stats",
                to_value(&scene.combat.as_ref().unwrap().defs).unwrap(),
            ),
            (
                "missions",
                to_value(&scene.combat.as_ref().unwrap().missions).unwrap(),
            ),
        ] {
            let expected = tables[name].as_object().unwrap();
            let actual = bound.as_object().unwrap();
            assert_eq!(
                expected.keys().collect::<BTreeSet<_>>(),
                actual.keys().collect::<BTreeSet<_>>(),
                "{name}"
            );
            for (id, fields) in expected {
                for (field, value) in fields.as_object().unwrap() {
                    // These building fields belong to the derived shop card checked above.
                    if name == "buildings"
                        && matches!(
                            field.as_str(),
                            "research" | "unlock_price" | "unlock_points"
                        )
                    {
                        continue;
                    }
                    assert_eq!(actual[id].get(field), Some(value), "{name}.{id}.{field}");
                }
            }
        }
    }

    #[test]
    fn imported_items_cannot_silently_use_unconfigured_prices() {
        // Validate the imported catalog before configure_art adds the separate
        // offline rare-unit offers to the runtime shop.
        let path = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack/scene.json");
        let mut scene: Scene = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let shop = scene.shop.as_mut().unwrap();
        let mut imported = shop.items.values().next().unwrap().clone();
        imported.id = 999_999;
        shop.items.insert(imported.id, imported);
        let error = apply(&mut scene).unwrap_err();
        assert!(error.contains("999999"), "{error}");
    }

    #[test]
    fn rejects_missing_or_renumbered_mission_before_play() {
        let mut scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let c = scene.combat.as_mut().unwrap();
        let tables = serde_json::from_slice(COMPILED_BALANCE).unwrap();
        c.missions.get_mut("mission_3_1").unwrap().mission_id += 1;
        assert!(
            bind_missions(c, &tables)
                .unwrap_err()
                .contains("mission_3_1")
        );
        c.missions.remove("mission_3_1");
        assert!(
            bind_missions(c, &tables)
                .unwrap_err()
                .contains("mission_3_1")
        );
    }
}
