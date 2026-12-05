# Working in warzone-app-client

This directory is the Git repository. The parent workspace holds research material and older Rust prototypes. The current client and server build from this repository.

- `main` is the authoritative source for the game, PvP API and native AI laboratory. The December release branches retain historical production and rollback builds. Use a clean checkout of `main` for new releases. Archive data, generated resources and experimental runs stay in `.local/`.
- `src/` contains the Rust client and shared game rules. For combat start with `battle.rs`, `battle_ai.rs` and `battle_ai_*.rs`. For hospital behaviour start with `unit_recovery.rs`. The renderer and map markers live in `render.rs` and `world_markers.rs`.
- `server/` is a separate Cargo package. It owns PvP saves, raid settlement, matchmaking, Telegram and leagues. It depends on the root crate for game rules. Changes to shared rules can affect both the server and the browser.
- `web/` contains the browser shell, service worker and Emscripten bridge. Files in `web/dist/` are generated.
- `tools/prepare.py` builds `assets/pack/` from the local IPA and the tracked build inputs. The ignored `tools/unit_palettes/` directory can supply approved recoloured PNGs and their checksum manifest. The builder derives the animation metadata from the IPA and uses the original palettes when the directory is absent. The hash of `assets/pack/scene.json` identifies existing saves.

## Checks

```bash
python3 -B tools/check.py --scripts-only
cargo fmt --manifest-path server/Cargo.toml --all -- --check
cargo clippy --locked --all-targets
cargo test --locked --lib --tests
CARGO_TARGET_DIR=target/server cargo clippy --locked --manifest-path server/Cargo.toml --all-targets
CARGO_TARGET_DIR=target/server cargo test --locked --manifest-path server/Cargo.toml
```

Prepare the pack before native or server tests with `python3 -B tools/prepare.py`. For browser tests use Node 22+, Chromium and a served web build. PvP smoke tests use a separate PostgreSQL database and test accounts. See [the PvP runbook](docs/pvp.md).

Player-visible behaviour belongs in [ORIGINAL-DIFFERENCES.md](ORIGINAL-DIFFERENCES.md) and release summaries in [CHANGELOG.md](CHANGELOG.md). Keep saves, generated packs, private server config and operator scripts in the existing ignored directories.
