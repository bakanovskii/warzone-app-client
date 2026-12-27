//! Cargo inputs shared by the client and API. Directory watches are reserved
//! for catalogs where adding a file can change the set of available records.
use std::{env, fs, path::Path, process::Command};

fn watch(path: impl AsRef<Path>) {
    println!("cargo:rerun-if-changed={}", path.as_ref().display());
}

fn compile(tool: &str, extra: &[&str]) {
    let path = Path::new("../tools").join(tool);
    watch(&path);
    let status = Command::new(env::var_os("PYTHON").unwrap_or_else(|| "python3".into()))
        .arg("-B")
        .arg(path)
        .args(extra)
        .arg("--out")
        .arg(env::var_os("OUT_DIR").unwrap())
        .status()
        .expect("Python 3 is required to validate game configuration");
    assert!(status.success(), "Invalid configuration from {tool}");
}

fn balance(scope: &str) {
    println!("cargo:rerun-if-env-changed=PYTHON");
    watch("build.rs");
    watch("../tools/build/config.rs");
    watch(format!("../config/balance/{scope}"));
    // The catalog compiler imports multiple validators. Track their source
    // and schemas, without making tests or __pycache__ rebuild the game.
    let mut inputs = Vec::new();
    for file in fs::read_dir("../tools/balance").expect("Missing balance compiler") {
        let path = file.expect("Invalid balance source").path();
        let name = path.file_name().unwrap().to_string_lossy();
        if (name.ends_with(".py") || name.ends_with(".json"))
            && !name.starts_with("test_")
            && !matches!(&*name, "compile.py" | "events.py")
        {
            inputs.push(path);
        }
    }
    inputs.sort();
    for path in inputs {
        watch(path);
    }
    compile("balance/compile.py", &["--scope", scope]);
}

fn game_text() {
    // Cargo watches directories recursively. API, Telegram and web text
    // live beside each game directory and have separate compilers.
    for item in [
        "bindings.yml",
        "placeholders.yml",
        "en/game",
        "ru/game",
        "zh/game",
    ] {
        watch(format!("../config/locales/{item}"));
    }
    compile("locales/catalog.py", &[]);
}

// The two binaries consume one shared rules library.
pub fn generate(scope: &str) {
    match scope {
        "shared" => {
            watch("../config/balance/history");
            balance(scope);
            game_text();
            for file in ["home", "tutorial", "pvp_tutorial", "quest_navigation"] {
                watch(format!("../config/maps/{file}.yml"));
            }
            compile("maps/home.py", &[]);
            compile("maps/guides.py", &[]);
            watch("../config/assets/battle.yml");
            if env::var_os("CARGO_FEATURE_UI").is_some() {
                watch("../config/assets/fonts.yml");
                compile("assets/bindings.py", &[]);
            } else {
                compile("assets/bindings.py", &["--motion-only"]);
            }
            watch("../config/identity/public/telegram.yml");
            compile("identity/telegram_links.py", &[]);
            compile("build/compatibility.py", &[]);
        }
        "client" => {
            println!("cargo:rerun-if-env-changed=PYTHON");
            watch("build.rs");
            watch("../tools/build/config.rs");
            watch("../tools/balance/reader.py");
            game_text();
        }
        "server" => {
            balance(scope);
            compile("balance/events.py", &["--cargo"]);
            watch("../config/identity/public/nickname.yml");
            watch("../config/identity/server/bots.yml");
            compile("identity/nickname.py", &[]);
            // Both server dictionaries import the Rust string and key helpers.
            watch("../tools/locales/catalog.py");
            for language in ["ru", "en", "zh"] {
                watch(format!("../config/locales/{language}/telegram.yml"));
            }
            for language in ["ru", "en"] {
                watch(format!("../config/locales/{language}/api.yml"));
            }
            compile("locales/telegram.py", &[]);
            compile("locales/api.py", &[]);
        }
        _ => panic!("Unknown configuration scope: {scope}"),
    }
}
