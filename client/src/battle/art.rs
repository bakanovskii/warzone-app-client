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
    format: String,
    textures: HashMap<String, ImageInfo>,
    tracks: Vec<Entry>,
    #[serde(default)]
    thumbnails: BTreeMap<u32, String>,
    #[serde(default)]
    shop_thumbnails: BTreeMap<u32, String>,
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
    scene.textures.extend(data.textures);
    if let Some(ui) = &mut scene.interface {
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
