//! Missing original combat atlases live beside scene.json so existing profile
//! ancestry and active battles keep the exact same gameplay seed.
use crate::{
    ImageInfo, Scene, Track,
    animation::{Clip, Frame},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::Arc,
};

#[derive(Deserialize)]
struct Pack {
    #[serde(default)]
    icons: Option<Icons>,
    #[serde(default)]
    campaign: Option<crate::interface_campaign::FlashMap>,
    #[serde(default)]
    campaign_ground: BTreeMap<String, Arc<Vec<crate::TerrainSprite>>>,
    #[serde(default)]
    mid: Option<[String; 2]>,
    #[serde(default)]
    quest_marks: Option<crate::interface::quest_badges::Marks>,
    #[serde(default)]
    production_dialogs: BTreeMap<String, String>,
    #[serde(default)]
    ready_marks: BTreeMap<String, String>,
    #[serde(default)]
    inventory_art: BTreeMap<String, String>,
    format: String,
    textures: HashMap<String, ImageInfo>,
    tracks: Vec<Entry>,
    #[serde(default)]
    thumbnails: BTreeMap<u32, String>,
    #[serde(default)]
    shop_thumbnails: BTreeMap<u32, String>,
    #[serde(default)]
    enemy_buildings: BTreeMap<u32, String>,
    #[serde(default)]
    base_ground_dy: i16,
    #[serde(default)]
    selection_rings: Option<crate::battle_selection::RingTextures>,
    #[serde(default)]
    expansion_borders: Option<[String; 12]>,
    #[serde(default)]
    hit_clips: BTreeMap<String, Track>,
}
#[derive(Deserialize)]
struct Entry {
    key: String,
    pose: String,
    frames: usize,
    clip: Arc<Clip>,
    #[serde(default)]
    replace: bool,
}

#[derive(Deserialize)]
struct Icons {
    #[serde(default)]
    vehicles: BTreeMap<String, String>,
    textures: HashMap<String, String>,
    ranks: BTreeMap<String, String>,
    quests: BTreeMap<u32, String>,
    exercises: BTreeMap<String, String>,
}

impl Icons {
    fn apply(self, scene: &mut Scene) -> Result<(), String> {
        let Some(ui) = scene.interface.as_deref_mut() else {
            return Err("Missing interface for Flash icons".into());
        };
        // The builder fits each vector into its own IPA canvas at twice the
        // pixel density. The original node rectangles also define hit areas.
        let replace = |old: &mut String, new: &str| -> Result<(), String> {
            let a = scene.textures.get(old).ok_or("Missing IPA icon")?;
            let b = scene.textures.get(new).ok_or("Missing Flash icon")?;
            if a.width.checked_mul(2) != Some(b.width) || a.height.checked_mul(2) != Some(b.height)
            {
                return Err("Invalid Flash icon size".into());
            }
            new.clone_into(old);
            Ok(())
        };
        for symbol in ui
            .symbols
            .values_mut()
            .chain(ui.item_icons.values_mut())
            .chain(ui.work_icons.values_mut())
            .chain(ui.quest_symbols.values_mut())
            .chain(ui.exercise_icons.values_mut())
        {
            for node in &mut symbol.nodes {
                if let Some(key) = self.textures.get(&node.texture) {
                    replace(&mut node.texture, key)?;
                }
            }
        }
        // Only laboratory products have matching Flash thumbnails. Mine,
        // oil and harvester shifts use separate recipe-specific drawings.
        for (_, texture) in ui.resource_icons.range_mut(4801..=4806) {
            if let Some(key) = self.textures.get(texture) {
                replace(texture, key)?;
            }
        }
        if let Some(hud) = &mut scene.hud {
            for node in &mut hud.nodes {
                // Both counters use the IPA plate's exact overlap with its icon.
                // Flash silhouettes would change visible width at phone scales.
                if node.rect == [415.6, 5., 34., 26.] || node.rect == [358.825, 3.5, 19., 28.] {
                    continue;
                }
                if let Some(key) = self.textures.get(&node.texture) {
                    replace(&mut node.texture, key)?;
                }
            }
        }
        for (name, texture) in self.vehicles {
            if !scene.textures.contains_key(&texture) {
                return Err("Missing vehicle skill icon".into());
            }
            let mut icon = ui
                .symbols
                .get("unit_ability_armor")
                .ok_or("Missing skill icon template")?
                .clone();
            icon.nodes.truncate(1);
            icon.nodes
                .first_mut()
                .ok_or("Missing skill icon node")?
                .texture = texture;
            ui.symbols.insert(format!("unit_ability_{name}"), icon);
        }
        let single = |symbol: &mut crate::interface::Symbol, key: &str| {
            let node = symbol.nodes.first_mut().ok_or("Missing icon node")?;
            replace(&mut node.texture, key)?;
            symbol.nodes.truncate(1);
            Ok::<_, String>(())
        };
        for (name, key) in self.ranks {
            // The Flash strap has its insignia baked in. Grade stars are
            // separate symbols and continue to follow the player's honor.
            single(ui.symbols.get_mut(&name).ok_or("Missing rank")?, &key)?;
        }
        for (name, key) in self.exercises {
            single(
                ui.exercise_icons
                    .get_mut(&name)
                    .ok_or("Missing objective")?,
                &key,
            )?;
        }
        for (id, key) in self.quests {
            // A research portrait and several upgrade quests can all refer
            // to one IPA symbol. Only the upgrade gets the blueprint.
            let name = ui.quest_icons.get_mut(&id).ok_or("Missing quest")?;
            let mut symbol = ui
                .quest_symbols
                .get(name)
                .ok_or("Missing quest icon")?
                .clone();
            single(&mut symbol, &key)?;
            *name = format!("upgrade_quest_{id}");
            ui.quest_symbols.insert(name.clone(), symbol);
        }
        Ok(())
    }
}

pub(crate) fn load(scene: &mut Scene, pack: &Path) -> Result<(), String> {
    if !pack.join("battle_art.json").exists() {
        return Ok(());
    }
    let raw = std::fs::read(crate::contained_file(pack, "battle_art.json")?)
        .map_err(|e| e.to_string())?;
    if raw.len() > 32 * 1024 * 1024 {
        return Err("Battle artwork pack too large".into());
    }
    let data: Pack = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    if data.format != "warzone-battle-art-v1"
        || data.tracks.len() > 4096
        || data.textures.len() > 512
        || data.thumbnails.len() > crate::zombies::GRANTABLE_IDS.len()
        || data.shop_thumbnails.len() > crate::zombies::GRANTABLE_IDS.len()
    {
        return Err("Invalid battle artwork pack".into());
    }
    // Flash samples the centre of each diamond. Projection::project gives its
    // top vertex. Align only the base tiles, before PvP copies them into a raid.
    if data.base_ground_dy != 0 {
        let dy = f64::from(data.base_ground_dy);
        if dy.abs() > scene.projection.half_height {
            return Err("Base ground offset exceeds half a tile".into());
        }
        let ground = scene
            .ground_detail_layer
            .and_then(|end| scene.terrain.get_mut(..end))
            .ok_or("Missing base terrain boundary")?;
        for tile in ground {
            tile.rect[1] += dy;
        }
    }
    scene.textures.extend(data.textures);
    if let Some(icons) = data.icons {
        icons.apply(scene)?;
    }
    if let Some(combat) = &mut scene.combat {
        combat.campaign_ground = data.campaign_ground;
    }
    if let Some(map) = data.campaign {
        map.apply(scene)?;
    }
    if let Some(ui) = &mut scene.interface {
        ui.quest_marks = data.quest_marks;
        if data
            .ready_marks
            .values()
            .any(|key| !scene.textures.contains_key(key))
        {
            return Err("Missing production readiness artwork".into());
        }
        ui.ready_marks = data.ready_marks;
        if data
            .inventory_art
            .values()
            .any(|key| !scene.textures.contains_key(key))
        {
            return Err("Missing inventory artwork".into());
        }
        ui.inventory_art = data.inventory_art;
        if data
            .production_dialogs
            .values()
            .any(|key| !scene.textures.contains_key(key))
        {
            return Err("Missing production dialog texture".into());
        }
        ui.production_dialogs = data.production_dialogs;
        if let Some(mid) = data.mid {
            if mid.iter().any(|key| !scene.textures.contains_key(key)) {
                return Err("Missing Ministry artwork".into());
            }
            ui.mid = Some(mid);
        }
        if let Some(parts) = data.expansion_borders {
            if parts.iter().any(|key| !scene.textures.contains_key(key)) {
                return Err("Missing expansion border texture".into());
            }
            ui.expansion_borders = Some(parts);
        }
        if let Some(rings) = data.selection_rings {
            for texture in rings
                .green
                .iter()
                .chain(&rings.yellow)
                .chain(&rings.red)
                .chain(&rings.target)
                .chain(rings.blue.iter().flatten())
                .chain(rings.fire_area.iter().flatten())
                .chain(rings.placement.iter().flatten())
            {
                if !scene.textures.contains_key(texture) {
                    return Err("Missing selection ring texture".into());
                }
            }
            ui.selection_rings = Some(rings);
        }
        for (id, texture) in data.enemy_buildings {
            if !(1000..2000).contains(&id) || !scene.textures.contains_key(&texture) {
                return Err("Invalid enemy building portrait".into());
            }
            ui.enemy_building_thumbs.insert(id, texture);
        }
        for (id, texture) in data.thumbnails {
            if !crate::zombies::GRANTABLE_IDS.contains(&id)
                || !scene.textures.contains_key(&texture)
            {
                return Err("Invalid battle artwork thumbnail".into());
            }
            ui.unit_thumbs.insert(id, texture);
        }
        for (id, texture) in data.shop_thumbnails {
            if !crate::zombies::GRANTABLE_IDS.contains(&id)
                || !scene.textures.contains_key(&texture)
            {
                return Err("Invalid shop portrait".into());
            }
            ui.shop_unit_thumbs.insert(id, texture);
        }
    }
    for (name, track) in data.hit_clips {
        let hit = scene
            .combat
            .as_mut()
            .and_then(|c| c.hit_clips.get_mut(&name))
            .ok_or("Unknown hit effect")?;
        // Flash adds intermediate frames. Preserve the IPA priority and the
        // time interval in which the current effect can suppress another hit.
        let [original] = hit.tracks.as_slice() else {
            return Err("Expected one original hit track".into());
        };
        if track.fps != original.fps * 2. || track.frames.len() != original.frames.len() * 2 {
            return Err("Unexpected hit effect timing".into());
        }
        hit.flash_tracks = vec![track];
    }
    for entry in data.tracks {
        if entry.frames == 0
            || entry.frames > 2000
            || !["idle", "run", "attack", "death"].contains(&entry.pose.as_str())
        {
            return Err("Invalid battle artwork track".into());
        }
        entry.clip.validate(scene)?;
        let frames = (0..entry.frames)
            .map(|i| Frame::graph(&entry.clip, (i as f64 + 0.00001) / entry.clip.fps).collect())
            .collect::<Vec<_>>();
        let track = Track {
            texture: entry.clip.texture.clone(),
            fps: entry.clip.fps,
            frames: frames.into(),
            ambient: Some(entry.clip),
        };
        let combat = scene
            .combat
            .as_mut()
            .ok_or("Missing battle artwork rules")?;
        let catalog = if entry.pose == "idle" {
            &mut combat.sprites
        } else {
            &mut combat.animations
        };
        if entry.replace {
            catalog.insert(entry.key, vec![track]);
        } else {
            catalog.entry(entry.key).or_insert_with(|| vec![track]);
        }
    }
    Ok(())
}
