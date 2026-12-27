#[path = "../tools/build/config.rs"]
mod config;
#[path = "../tools/build/ui.rs"]
mod ui;

fn main() {
    config::generate("client");
    ui::configure(true);
    let target_os = std::env::var("CARGO_CFG_TARGET_OS");
    if target_os.as_deref() == Ok("emscripten") {
        let root = std::path::Path::new("..");
        // emcc writes the bridge to a fixed object path, so the linker flags
        // alone cannot tell Cargo when the C implementation has changed.
        println!(
            "cargo:rerun-if-changed={}",
            root.join("web/bridge.c").display()
        );
        println!(
            "cargo:rerun-if-changed={}",
            root.join("tools/build/asyncify_link.py").display()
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
}
