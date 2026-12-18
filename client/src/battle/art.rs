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
    campaign: Option<crate::interface_campaign::FlashMap>,
    #[serde(default)]
    mid: Option<[String; 2]>,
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
    melee_cursors: Option<BTreeMap<String, Track>>,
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
    if let Some(map) = data.campaign {
        map.apply(scene)?;
    }
    if let Some(ui) = &mut scene.interface {
        if let Some(mid) = data.mid {
            if mid.iter().any(|key| !scene.textures.contains_key(key)) {
                return Err("Missing Ministry artwork".into());
            }
            ui.mid = Some(mid);
        }
        if let Some(rings) = data.selection_rings {
            for texture in rings.green.iter().chain(&rings.yellow).chain(&rings.red) {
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
    if let Some(cursors) = data.melee_cursors {
        scene
            .combat
            .as_mut()
            .and_then(|c| c.selection.as_mut())
            .ok_or("Missing battle selection for melee cursors")?
            .directions = cursors;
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
