#[path = "../tools/build/config.rs"]
mod config;
#[path = "../tools/build/ui.rs"]
mod ui;

fn main() {
    config::generate("shared");
    ui::configure(cfg!(feature = "ui"));
}
