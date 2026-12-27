//! Original langID (0 English, 1 Russian, 2 Chinese). Presentation projection
//! changes only; archived entities, receipts, timers and gameplay RNG are intact.
use crate::{Scene, production::State};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Binding {
    pub path: String,
    pub key: String,
    pub fallback: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub catalogs: BTreeMap<u32, BTreeMap<String, String>>,
    pub bindings: Vec<Binding>,
}
pub const LOCALE_HASH: &str = include_str!(concat!(env!("OUT_DIR"), "/locale_hash"));

/// Install authored copy before derived aliases and balance-dependent hints.
/// The pack remains immutable so its identity and existing saves stay stable.
pub(crate) fn install(scene: &mut Scene) -> Result<(), String> {
    let Some(c) = &mut scene.localization else {
        return Ok(());
    };
    c.catalogs = serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/catalogs.json")))
        .map_err(|e| e.to_string())?;
    c.validate()?;
    if let Some(p) = &mut scene.progression {
        p.language.clone_from(&c.catalogs[&1]);
        p.language.insert("ID".into(), "Russian".into());
    }
    Ok(())
}

/// Flash additions and offline recruits are installed after the IPA importer
/// creates its localization table. Reuse its translated names when available.
pub(crate) fn configure_extra_items(scene: &mut Scene) {
    use crate::unit_recovery::HOSPITAL;
    let Some(c) = &mut scene.localization else {
        return;
    };
    for id in [HOSPITAL, crate::truce::MID, 1022, 3002, 3004]
        .into_iter()
        .chain(crate::zombies::GRANTABLE_IDS)
    {
        let key = format!("#item_{id}_name");
        let shop = scene
            .shop
            .as_ref()
            .and_then(|s| s.items.get(&id))
            .map(|item| &item.name);
        let world = scene
            .world
            .as_ref()
            .and_then(|w| w.catalog.get(&id))
            .map(|item| &item.name);
        for (group, name) in [("shop/items", shop), ("world/catalog", world)] {
            let Some(name) = name else { continue };
            let path = format!("/{group}/{id}/name");
            if !c.bindings.iter().any(|b| b.path == path) {
                c.bindings.push(Binding {
                    path,
                    key: key.clone(),
                    fallback: name.clone(),
                });
            }
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if self.catalogs.len() != 3
            || !(0..=2).all(|id| self.catalogs.contains_key(&id))
            || self.catalogs.values().any(|c| {
                c.is_empty()
                    || c.len() > 20000
                    || c.iter().any(|(k, v)| k.len() > 512 || v.len() > 32768)
            })
            || self.bindings.len() > 10000
            || self.bindings.iter().any(|b| {
                let p: Vec<_> = b.path.split('/').collect();
                let valid = matches!(
                    p.as_slice(),
                    ["", "entities", _, "name"]
                        | ["", "world", "catalog", _, "name"]
                        | ["", "shop", "items", _, "name"]
                        | ["", "research", "items", _, "name"]
                        | ["", "upgrades", "items", _, "name"]
                        | ["", "workshop", "recipes", _, "name"]
                        | ["", "combat", "missions", _, "title"]
                        | ["", "progression", "special_items", _, "name"]
                        | ["", "progression", "quests", _, "name"]
                        | [
                            "",
                            "progression",
                            "quests",
                            _,
                            "exercises",
                            _,
                            "text" | "hint"
                        ]
                );
                !valid || b.path.len() > 256 || b.key.len() > 512 || b.fallback.len() > 32768
            })
        {
            return Err("Invalid original localization projection".into());
        }
        Ok(())
    }
}
impl State {
    pub fn language_id(&self) -> u32 {
        self.systems
            .as_ref()
            .filter(|s| s.preferences.contains_key("langID"))
            .map(|s| s.integer("langID"))
            .filter(|id| (0..=2).contains(id))
            .unwrap_or(1) as u32
    }
    pub fn set_language(&self, scene: &Scene, id: u32) -> Result<(Self, String), String> {
        self.set_language_checked(scene, id, false)
    }
    pub(crate) fn set_language_checked(
        &self,
        scene: &Scene,
        id: u32,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        if scene
            .localization
            .as_ref()
            .is_none_or(|c| !c.catalogs.contains_key(&id))
        {
            return Err("Language is unavailable in this asset package".into());
        }
        let mut next = self.clone();
        next.systems
            .as_mut()
            .ok_or("Missing preferences")?
            .preferences
            .insert("langID".into(), id.into());
        next.validate_transition(scene, authoritative)?;
        Ok((next, String::new()))
    }
}
impl Scene {
    /// The API and profile validators must apply exactly the same bindings as
    /// the client. The Russian seed dictionary alone does not localize names.
    pub fn localized_scenes(&self) -> Result<[Self; 3], String> {
        let mut scenes = std::array::from_fn(|_| self.clone());
        for (language, scene) in scenes.iter_mut().enumerate() {
            scene.select_language(language as u32)?;
        }
        Ok(scenes)
    }

    pub fn select_language(&mut self, id: u32) -> Result<(), String> {
        let Some(config) = &self.localization else {
            return Ok(());
        };
        config.validate()?;
        let mut strings = config
            .catalogs
            .get(&id)
            .ok_or("Unknown source language")?
            .clone();
        // Original Chinese profiles have a partial catalog. Resolve missing
        // entries using English before installing case-insensitive aliases.
        if id == 2 {
            for (key, text) in &config.catalogs[&0] {
                strings.entry(key.clone()).or_insert_with(|| text.clone());
            }
        }
        for (k, v) in strings.clone() {
            strings.entry(k.to_ascii_lowercase()).or_insert(v);
        }
        let mut raw = serde_json::to_value(&*self).map_err(|e| e.to_string())?;
        for b in &config.bindings {
            let target = raw
                .pointer_mut(&b.path)
                .filter(|v| v.is_string())
                .ok_or("Localization binding is not a text field")?;
            *target = strings
                .get(&b.key)
                .or_else(|| strings.get(&b.key.to_ascii_lowercase()))
                .unwrap_or(&b.fallback)
                .clone()
                .into();
        }
        raw["progression"]["language"] =
            serde_json::to_value(strings).map_err(|e| e.to_string())?;
        // Ambient clips are transient Arc references, deliberately absent from
        // serialized scene/save data. Text localization must retain them too,
        // including the initial language application at game startup.
        let mut translated: Self = serde_json::from_value(raw).map_err(|e| e.to_string())?;
        let mut clips = Vec::new();
        crate::animation::for_each_track(self, |t| clips.push(t.ambient.clone()));
        let mut clips = clips.into_iter();
        let mut missing = false;
        crate::animation::for_each_track(&mut translated, |t| match clips.next() {
            Some(clip) => t.ambient = clip,
            None => missing = true,
        });
        if missing || clips.next().is_some() {
            return Err("Localization changed animation track structure".into());
        }
        // Text replacement preserves the HUD's image-derived layout cache,
        // which is intentionally omitted from serialized scene data.
        #[cfg(feature = "ui")]
        if let (Some(source), Some(target)) = (&self.hud, &mut translated.hud) {
            for (old, new) in source.nodes.iter().zip(&mut target.nodes) {
                new.counter_layout = old.counter_layout.clone();
            }
        }
        if let (Some(source), Some(target)) = (&self.combat, &mut translated.combat) {
            // The Flash impact tracks and campaign ground loaded from
            // battle_art.json are absent from the serialized scene.
            target.hit_clips.clone_from(&source.hit_clips);
            target.campaign_ground.clone_from(&source.campaign_ground);
            #[cfg(not(target_os = "emscripten"))]
            target.retain_lab_settings(source);
        }
        *self = translated;
        // Scene::load sorts instances by map position. Bind their names by
        // type identity, never by the original JSON's array indices.
        if let Some(world) = &self.world {
            for entity in &mut self.entities {
                if let Some(def) = world.catalog.get(&entity.type_id) {
                    entity.name = def.name.clone();
                }
            }
        }
        Ok(())
    }
}

/// Original Russian one-parameter localization syntax, used by this source
/// dialog. Preserve both [1] substitutions and the three plural alternatives.
pub fn number_text(text: &str, n: i64) -> String {
    let text = text.replace("[1]", &n.to_string());
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("[1|") {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 3..];
        let Some(end) = tail.find(']') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let forms: Vec<_> = tail[..end].split('|').collect();
        if forms.len() == 2 {
            let index = usize::from(n.unsigned_abs() != 1);
            out.push_str(&forms[index].replace('#', &n.to_string()));
        } else if forms.len() >= 3 {
            let n = n.unsigned_abs();
            let index = if (11..=14).contains(&(n % 100)) {
                2
            } else {
                match n % 10 {
                    1 => 0,
                    2..=4 => 1,
                    _ => 2,
                }
            };
            out.push_str(&forms[index].replace('#', &n.to_string()));
        } else {
            out.push_str(&rest[start..start + 3 + end + 1]);
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}
impl crate::systems::SpecialItem {
    // Pack names in the original localization contain the old fixed quantity.
    // Format the actual output for the offer, receipt and desktop views.
    pub(crate) fn display_amount(&self, scene: &Scene) -> Option<String> {
        self.outputs.iter().find_map(|output| {
            let key = match output.kind.as_str() {
                "playMoney" => "#amount_playmoney",
                "fuel" => "#amount_fuel",
                "iron" => "#amount_iron",
                "energy" => "#amount_energy",
                _ => return None,
            };
            // A full refill has no fixed delta. Use the actual item name below.
            let count = output.count.parse::<i64>().ok()?;
            let pattern = crate::interface::lang(scene, key, "");
            let text = if let Some(form) = pattern
                .strip_prefix("[1|")
                .and_then(|s| s.strip_suffix(']'))
                && !form.contains('|')
            {
                form.replace('#', &count.to_string())
            } else {
                number_text(pattern, count)
            };
            (!text.is_empty()).then_some(text)
        })
    }
    pub fn display_name(&self, scene: &Scene) -> String {
        self.display_amount(scene)
            .unwrap_or_else(|| scene.item_name(self.id, &self.name).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extra_items_follow_language_changes_on_the_map_and_in_the_shop() {
        let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let mut scene = Scene::load(&pack).unwrap();
        for lang in [0, 1, 0] {
            scene.select_language(lang).unwrap();
            let lines = &scene.progression.as_ref().unwrap().language;
            for (key, phrase) in [
                (
                    "#QUEST_6_DIALOG_3_alice",
                    "Для обучения войск тебе потребуется",
                ),
                (
                    "#QUEST_123_DIALOG_1_nitro_left",
                    "Для дальнейшего улучшения",
                ),
            ] {
                assert_eq!(lines[key].contains(phrase), lang == 1);
                assert_eq!(lines[key], lines[&key.to_ascii_lowercase()]);
            }
            let shop = &scene.shop.as_ref().unwrap().items;
            for id in [
                1022, 1051, 3002, 3004, 1803, 1816, 1838, 2112, 2113, 2100, 1027, 1021,
            ] {
                let Some(item) = shop.get(&id) else { continue };
                let name = scene.item_name(id, "");
                assert!(!name.is_empty());
                assert_eq!(item.name, name, "shop {id}");
                assert_eq!(
                    scene.world.as_ref().unwrap().catalog[&id].name,
                    name,
                    "map {id}"
                );
                assert_eq!(
                    name.chars().any(|c| ('А'..='я').contains(&c)),
                    lang == 1,
                    "{name}"
                );
            }
            for (id, speed) in [(crate::online::ZOMBIE, 3), (crate::online::SCOUT_ZOMBIE, 6)] {
                assert_eq!(scene.combat.as_ref().unwrap().defs[&id].speed, speed);
                assert_eq!(shop[&id].stats["speed"], i64::from(speed));
            }
        }
    }
}
