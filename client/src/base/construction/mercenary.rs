//! Bank buildings have their own purchase IDs and limits. Derive their gameplay
//! and artwork from the live building rules after applying balance changes.
use super::{LABORATORY, Limit};
use crate::{Scene, locale::Binding};
use std::collections::BTreeMap;

pub const MERCENARY_TENT: u32 = 1803;
pub const MERCENARY_WAREHOUSE: u32 = 1816;
pub const MERCENARY_LABORATORY: u32 = 1838;

pub fn source_building(id: u32) -> u32 {
    match id {
        MERCENARY_TENT => 1003,
        MERCENARY_WAREHOUSE => 1016,
        MERCENARY_LABORATORY => LABORATORY,
        _ => id,
    }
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
    for (id, count, cash, names) in [
        (
            MERCENARY_TENT,
            5,
            50,
            ["Mercenary Barracks", "Палатка наёмников", "雇佣兵营"],
        ),
        (
            MERCENARY_WAREHOUSE,
            5,
            50,
            ["Mercenary Depot", "Склад наёмников", "雇佣兵仓库"],
        ),
        (
            MERCENARY_LABORATORY,
            1,
            500,
            [
                "Mercenary Laboratory",
                "Лаборатория наёмников",
                "雇佣兵实验室",
            ],
        ),
    ] {
        let source = source_building(id);
        let (Some(mut building), Some(mut item), Some(mut definition)) = (
            construction.buildings.get(&source).cloned(),
            shop.items.get(&source).cloned(),
            world.catalog.get(&source).cloned(),
        ) else {
            continue;
        };
        building.id = id;
        building.min_level = 0;
        building.limits = vec![Limit { level: 0, count }];
        building.cost = BTreeMap::from([("realMoney".into(), cash)]);
        item.id = id;
        item.name = names[1].into();
        item.tab = 1;
        item.min_level = building.min_level;
        item.limits = building.limits.clone();
        item.cost = building.cost.clone();
        item.research = 0;
        item.unlock_points.clear();
        item.unlock_price = 0;
        construction.buildings.insert(id, building);
        shop.items.insert(id, item);
        definition.name = names[1].into();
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
                def.alias = names[1].into();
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
        let key = format!("#item_{id}_name");
        if let Some(c) = &mut scene.progression {
            c.language.insert(key.clone(), names[1].into());
        }
        if let Some(c) = &mut scene.localization {
            for (lang, name) in names.into_iter().enumerate() {
                if let Some(strings) = c.catalogs.get_mut(&(lang as u32)) {
                    strings.insert(key.clone(), name.into());
                }
            }
            for group in ["world/catalog", "shop/items"] {
                c.bindings.push(Binding {
                    path: format!("/{group}/{id}/name"),
                    key: key.clone(),
                    fallback: names[1].into(),
                });
            }
        }
    }
}
