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
    // A local preview may supply the layers from the OK client. No dependency
    // on those private files in a normal desktop, web or server build.
    println!("cargo:rustc-check-cfg=cfg(ok_hud_preview)");
    println!("cargo:rerun-if-env-changed=WARZONE_HUD_PREVIEW");
    if let Some(dir) = std::env::var_os("WARZONE_HUD_PREVIEW") {
        let path = std::path::PathBuf::from(dir)
            .canonicalize()
            .expect("HUD layer directory");
        println!("cargo:rustc-cfg=ok_hud_preview");
        println!("cargo:rustc-env=WARZONE_HUD_PREVIEW={}", path.display());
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
