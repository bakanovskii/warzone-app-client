use super::*;
use crate::{online::delta::StateDelta, production_gather::Family};
use std::{path::Path, sync::OnceLock};

const WALL: i64 = 1_800_000_000;

fn construction() -> (&'static Scene, State, String) {
    static SCENE: OnceLock<Scene> = OnceLock::new();
    let scene = SCENE.get_or_init(|| {
        Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap()
    });
    let mut state = State::seed(scene, "harvester".into()).unwrap();
    state.resources.insert("playMoney".into(), 500);
    state.sync_preferences();
    let field = state.harvester_site(scene).unwrap();
    let (built, _) = state
        .buy_building(scene, NewPlacement::new(HARVESTER, field, SW), WALL, || {
            Ok(42)
        })
        .unwrap();
    let uid = built.selected.clone().unwrap();
    (scene, built, uid)
}

fn destination(state: &State, scene: &Scene, uid: &str) -> LayoutEdit {
    let mut edit = state.begin_layout(scene, uid, false).unwrap();
    let placement = PlacementCheck::new(state, scene);
    [edit.x, edit.y] = state
        .owned_plots()
        .unwrap()
        .into_iter()
        .flat_map(plot_cells)
        .find(|&[x, y]| {
            ((x - edit.x).abs() >= 5 || (y - edit.y).abs() >= 5)
                && placement
                    .check(HARVESTER, uid, x, y, edit.direction)
                    .is_ok()
        })
        .unwrap();
    edit
}

#[test]
fn harvester_move_preserves_production_and_round_trips_as_one_online_edit() {
    let (scene, state, uid) = construction();
    let time = WALL + number(&state.entities[&uid], "buildTotalTime");
    let (built, _) = state
        .finish_construction(scene, &uid, time, || Ok(99))
        .unwrap();
    let economy = scene.economy.as_ref().unwrap();
    let start = built.command(economy, &uid, 0).unwrap();
    let (active, _) = built.apply(scene, &start, time, || Ok(99)).unwrap();
    let collect = active.command(economy, &uid, 0).unwrap();
    let field = active.harvester_field(&uid).unwrap();
    let original = active.begin_layout(scene, &uid, false).unwrap();
    let edit = destination(&active, scene, &uid);
    let (moved, _) = active.apply_online_layout(scene, &edit, time + 1).unwrap();
    assert_eq!(moved.revision, active.revision + 1);
    assert_eq!(moved.resources, active.resources);
    assert_eq!(moved.harvester_field(&uid), Some(field));
    assert!(
        moved
            .placement_type(scene, 2001, "", original.x, original.y, SW)
            .is_ok()
    );
    assert!(moved.harvester_site(scene).is_none());
    for key in [uid.as_str(), field] {
        let mut expected = active.entities[key].clone();
        expected["x"] = (edit.x + OFFSET).into();
        expected["y"] = (edit.y + OFFSET).into();
        assert_eq!(moved.entities[key], expected);
    }
    let delta = StateDelta::between(&active, &moved).unwrap();
    let updated = delta.apply(&active).unwrap();
    assert_eq!(updated.entities, moved.entities);
    let reloaded: State = serde_json::from_slice(&serde_json::to_vec(&updated).unwrap()).unwrap();
    reloaded.validate(scene).unwrap();
    let seconds = economy.recipes[&crate::balance::HARVESTER_RECIPES[0]].seconds;
    let (pending, _) = reloaded
        .begin_production_gather(scene, &collect, Family::Resource, time + seconds + 1)
        .unwrap();
    assert!(pending.begin_layout(scene, &uid, false).is_err());
    let paid = pending
        .settle_production_gathers(scene, time + seconds + 7, || Ok(99))
        .unwrap()
        .unwrap();
    assert!(paid.resources["playMoney"] > active.resources["playMoney"]);
    let (mut restored, _) = paid
        .apply_layout(scene, &original, time + seconds + 8)
        .unwrap();
    assert_eq!(restored.entities[field], active.entities[field]);
    restored = restored
        .apply_layout(scene, &edit, time + seconds + 9)
        .unwrap()
        .0;
    assert!(
        restored
            .record_pvp_building_damage(scene, [(uid.as_str(), HARVESTER)], time + seconds + 10)
            .unwrap()
    );
    restored.validate(scene).unwrap();
    assert!(restored.begin_layout(scene, &uid, false).is_err());
}

#[test]
fn field_cannot_be_moved_alone_or_replaced_by_another_deposit() {
    let (scene, unfinished, uid) = construction();
    let field = unfinished.harvester_field(&uid).unwrap();
    let (built, _) = unfinished
        .finish_construction(scene, &uid, WALL + 1_000, || Ok(99))
        .unwrap();
    let edit = destination(&built, scene, &uid);
    let [x, y] = [edit.x, edit.y];
    assert!(
        unfinished
            .apply_online_layout(scene, &edit, WALL + 1)
            .is_err()
    );
    assert!(
        built
            .placement_type(scene, HARVESTER, "", x, y, SW)
            .is_err()
    );
    assert!(built.begin_layout(scene, field, false).is_err());
    let mut invalid = edit.clone();
    invalid.uid = field.into();
    assert!(
        built
            .apply_online_layout(scene, &invalid, WALL + 1_001)
            .is_err()
    );
    invalid.uid = uid.clone();
    invalid.rotation_only = true;
    assert!(
        built
            .apply_online_layout(scene, &invalid, WALL + 1_001)
            .is_err()
    );
    invalid.rotation_only = false;
    invalid.x = -OFFSET;
    assert!(built.placement(scene, &invalid).is_err());
    let mut preview = built
        .world_entities(scene)
        .unwrap()
        .into_iter()
        .find(|e| e.uid == uid)
        .unwrap();
    preview.x = x.into();
    preview.y = y.into();
    assert!(built.placement_conflicts(scene, &preview).is_empty());
    let mut blocked = built.clone();
    let other = blocked
        .entities
        .values_mut()
        .find(|v| v["type"] == 1028)
        .unwrap();
    other["x"] = (x + OFFSET).into();
    other["y"] = (y + OFFSET).into();
    assert!(blocked.validate_world(scene).is_err());
    assert!(
        blocked
            .placement_type(scene, HARVESTER, "", x, y, SW)
            .is_ok()
    );
    assert_eq!(blocked.placement_conflicts(scene, &preview).len(), 25);
    assert!(
        blocked
            .apply_online_layout(scene, &edit, WALL + 1_001)
            .is_err()
    );
    let mut detached = built;
    detached.entities.get_mut(&uid).unwrap()["x"] = (x + OFFSET).into();
    detached.entities.get_mut(&uid).unwrap()["y"] = (y + OFFSET).into();
    assert!(detached.validate(scene).is_err());
}
