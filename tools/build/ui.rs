//! Compile optional PC artwork only into interactive builds.
pub fn configure(enabled: bool) {
    let package = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let root = package
        .parent()
        .expect("Game package must be inside the repository");
    println!("cargo:rustc-env=WARZONE_REPO_ROOT={}", root.display());
    // The exported PC artwork is local, like the IPA. Older release
    // scripts can still supply an explicit directory from another checkout.
    println!("cargo:rustc-check-cfg=cfg(ok_hud_preview)");
    println!("cargo:rustc-check-cfg=cfg(new_year_art)");
    if !enabled {
        return;
    }
    #[cfg(unix)]
    configure_sdl();
    println!("cargo:rerun-if-changed=../tools/build/ui.rs");
    println!("cargo:rerun-if-env-changed=WARZONE_HUD_PREVIEW");
    let override_dir = std::env::var_os("WARZONE_HUD_PREVIEW");
    let hud = root.join("assets/ok-hud");
    if override_dir.is_some() || hud.try_exists().expect("Cannot inspect assets/ok-hud") {
        let source = override_dir
            .as_deref()
            .map(std::path::Path::new)
            .unwrap_or(&hud);
        let path = source.canonicalize().expect("Missing PC HUD directory");
        // Watch the configured path as well as exporting the resolved path.
        // Removing a symlink can leave its target directory intact.
        println!("cargo:rerun-if-changed={}", source.display());
        let gift = root.join("assets/ok-hud/gift");
        if gift.is_dir() {
            println!("cargo:rerun-if-changed={}", gift.display());
            println!("cargo:rustc-cfg=new_year_art");
        } else if override_dir.is_some() {
            // An external HUD can coexist with a separately installed gift.
            println!(
                "cargo:rerun-if-changed={}",
                if hud.is_dir() {
                    hud
                } else {
                    root.join("assets")
                }
                .display()
            );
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
        // Cargo treats missing input paths as perpetually stale. In an
        // IPA-only checkout watch the existing parent for the first install.
        println!("cargo:rerun-if-changed={}", root.join("assets").display());
    }
    let assets = root.join("assets/pack-inputs");
    if !assets.is_dir() {
        panic!(
            "Place warzone.ipa in the repository root and run python3 -B tools/build/prepare.py before compiling"
        )
    }
    println!("cargo:rustc-env=WARZONE_BUILD_INPUTS={}", assets.display());
}

// Some Linux installations ship SDL's runtime SONAME without the development
// symlink. Create a private linker alias without changing /usr.
#[cfg(unix)]
fn configure_sdl() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS");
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
