#[path = "../tools/build/config.rs"]
mod config;

fn main() {
    config::generate("server");
}
