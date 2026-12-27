//! Bank buildings have their own purchase IDs and limits. Derive their gameplay
//! and artwork from the live building rules after applying balance changes.
use crate::tuning::facility::MERCENARY_SOURCES;
use crate::{Scene, locale::Binding};
use std::collections::BTreeMap;

pub use crate::tuning::facility::{MERCENARY_LABORATORY, MERCENARY_TENT, MERCENARY_WAREHOUSE};

pub fn source_building(id: u32) -> u32 {
    MERCENARY_SOURCES
        .iter()
        .find(|&&(variant, _)| variant == id)
        .map_or(id, |&(_, source)| source)
}

fn inherit<T: Clone>(map: &mut BTreeMap<u32, T>, id: u32) {
    if let Some(value) = map.get(&source_building(id)).cloned() {
        map.insert(id, value);
    }
}

pub(crate) fn configure_mercenaries(scene: &mut Scene) {
    let (Some(construction), Some(shop), Some(world)) =
        (&mut scene.construction, &mut scene.shop, &mut scene.world)
    else {
        return;
    };
    for &(id, source) in MERCENARY_SOURCES {
        let key = format!("#item_{id}_name");
        let name = scene
            .localization
            .as_ref()
            .and_then(|c| c.catalogs.get(&1))
            .and_then(|strings| strings.get(&key))
            .cloned()
            .unwrap_or_else(|| key.clone());
        let (Some(mut building), Some(mut item), Some(mut definition)) = (
            construction.buildings.get(&source).cloned(),
            shop.items.get(&source).cloned(),
            world.catalog.get(&source).cloned(),
        ) else {
            continue;
        };
        building.id = id;
        item.id = id;
        item.name = name.clone();
        item.tab = 1;
        construction.buildings.insert(id, building);
        shop.items.insert(id, item);
        definition.name = name.clone();
        world.catalog.insert(id, definition);
        inherit(&mut world.hit_areas, id);
        inherit(&mut world.working, id);
        if let Some(c) = &mut scene.workshop {
            inherit(&mut c.population, id);
            inherit(&mut c.buildings, id);
        }
        if let Some(c) = &mut scene.economy {
            inherit(&mut c.buildings, id);
        }
        if let Some(c) = &mut scene.lifecycle {
            inherit(&mut c.sales, id);
            inherit(&mut c.prices, id);
            inherit(&mut c.repairs, id);
        }
        if let Some(c) = &mut scene.combat {
            if let Some(mut def) = c.defs.get(&source).cloned() {
                def.alias = name.clone();
                c.defs.insert(id, def);
            }
            inherit(&mut c.destroy_bonuses, id);
            if let Some(pvp) = &mut c.pvp {
                inherit(&mut pvp.destroy, id);
            }
        }
        if let Some(c) = &mut scene.audio {
            inherit(&mut c.units, id);
        }
        if let Some(c) = &mut scene.interface {
            inherit(&mut c.building_thumbs, id);
        }
        if let Some(c) = &mut scene.localization {
            for group in ["world/catalog", "shop/items"] {
                c.bindings.push(Binding {
                    path: format!("/{group}/{id}/name"),
                    key: key.clone(),
                    fallback: name.clone(),
                });
            }
        }
    }
}
