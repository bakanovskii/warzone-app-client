use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use warzone_app_client::{
    Scene,
    save::{Profile, digest, entropy},
};

fn main() -> Result<(), String> {
    let directory = std::env::args()
        .nth(1)
        .ok_or("Usage: profile_zombies NATIVE_PROFILE_DIR [PACK_DIR]")?;
    let directory = Path::new(&directory);
    if !directory.join("state.json").is_file() {
        return Err("Existing native profile required".into());
    }
    let pack_arg = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "assets/pack".into());
    let pack = Path::new(&pack_arg);
    let scene = Scene::load(pack)?;
    let seed = digest(&std::fs::read(pack.join("scene.json")).map_err(|e| e.to_string())?);
    let mut profile = Profile::open(directory, &scene, &seed, false)?;
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs() as i64;
    if let Some(next) = profile.state.grant_test_zombies(&scene, wall, entropy)? {
        profile.commit(&scene, next)?;
        println!("Test squads placed in {}", directory.display());
    } else {
        println!(
            "Test squads were already granted to {}",
            directory.display()
        );
    }
    Ok(())
}
