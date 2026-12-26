// Some Linux installations ship SDL's runtime SONAME without the development
// symlink. Create a private linker alias without changing /usr.
fn main() {
    // Cargo tracks Rust sources separately from the external build inputs below.
    println!("cargo:rerun-if-changed=build.rs");
    let package = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = package
        .parent()
        .expect("Client package must be inside the repository");
    println!("cargo:rustc-env=WARZONE_REPO_ROOT={}", root.display());
    // The exported PC artwork is local, like the IPA. Older release
    // scripts can still supply an explicit directory from another checkout.
    println!("cargo:rustc-check-cfg=cfg(ok_hud_preview)");
    println!("cargo:rerun-if-env-changed=WARZONE_HUD_PREVIEW");
    println!("cargo:rustc-check-cfg=cfg(new_year_art)");
    let override_dir = std::env::var_os("WARZONE_HUD_PREVIEW");
    let hud = root.join("assets/ok-hud");
    if override_dir.is_some() || hud.try_exists().expect("Cannot inspect assets/ok-hud") {
        let path = override_dir
            .map(std::path::PathBuf::from)
            .unwrap_or(hud)
            .canonicalize()
            .expect("Missing PC HUD directory");
        println!("cargo:rerun-if-changed={}", path.display());
        let gift = root.join("assets/ok-hud/gift");
        println!("cargo:rerun-if-changed={}", gift.display());
        if gift.is_dir() {
            println!("cargo:rustc-cfg=new_year_art");
        }
        // Old overrides provide the top bar and quests only.
        let mut placement = path.join("deployment");
        if !placement.exists() {
            placement = root.join("assets/ok-hud/deployment");
        }
        assert!(
            placement.is_dir(),
            "Install the PC deployment export in assets/ok-hud/deployment"
        );
        println!("cargo:rerun-if-changed={}", placement.display());
        println!(
            "cargo:rustc-env=WARZONE_PLACEMENT_ART={}",
            placement.display()
        );
        println!("cargo:rustc-cfg=ok_hud_preview");
        println!("cargo:rustc-env=WARZONE_HUD_PREVIEW={}", path.display());
    } else {
        // Notice installation after an IPA-only build without watching
        // every generated file in the asset pack.
        println!(
            "cargo:rerun-if-changed={}",
            root.join("assets/ok-hud").display()
        );
    }
    let assets = root.join("assets/ipa");
    if !assets.join("CANDARA.TTF").is_file() {
        panic!(
            "Place warzone.ipa in the repository root and run python3 -B tools/build/prepare.py before compiling"
        )
    }
    println!("cargo:rustc-env=WARZONE_IPA_ASSETS={}", assets.display());
    for file in [
        "CANDARA.TTF",
        "CANDARAB.TTF",
        "CANDARAI.TTF",
        "CANDARAZ.TTF",
        "a_DomIno BoldItalic.ttf",
    ] {
        println!("cargo:rerun-if-changed={}", assets.join(file).display());
    }

    let target_os = std::env::var("CARGO_CFG_TARGET_OS");
    if target_os.as_deref() == Ok("emscripten") {
        // emcc writes the bridge to a fixed object path, so the linker flags
        // alone cannot tell Cargo when the C implementation has changed.
        println!(
            "cargo:rerun-if-changed={}",
            root.join("web/bridge.c").display()
        );
        println!(
            "cargo:rerun-if-changed={}",
            root.join("assets/pack/build.json").display()
        );
        println!(
            "cargo:rerun-if-changed={}",
            root.join(".local/web-audio").display()
        );
    }
    if target_os.as_deref() != Ok("linux") {
        return;
    }
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let triplet = match arch.as_str() {
        "x86_64" => "x86_64-linux-gnu",
        "aarch64" => "aarch64-linux-gnu",
        _ => return,
    };
    for base in ["/lib", "/usr/lib"] {
        let source = std::path::PathBuf::from(base)
            .join(triplet)
            .join("libSDL2-2.0.so.0");
        if source.is_file() {
            let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
            let link = out.join("libSDL2.so");
            if !link.exists() {
                std::os::unix::fs::symlink(&source, &link).unwrap();
            }
            println!("cargo:rustc-link-search=native={}", out.display());
            break;
        }
    }
}
