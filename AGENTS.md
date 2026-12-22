# Working in warzone-app-client

This directory is the Git repository. The parent workspace holds research material and older Rust prototypes. The current client and server build from this repository.

- `main` is the authoritative source for the game, PvP API and native AI laboratory. The December release branches retain historical production and rollback builds. Use a clean checkout of `main` for new releases. Archive data, generated resources and experimental runs stay in `.local/`.
- `client/` is the game Cargo package. The root workspace keeps its existing build and test commands. In `client/src/`, start with `battle/` for combat and AI, `base/` for construction, production and recovery, `campaign/` for progression, `interface/` for UI layouts, and `app/` for the runtime and renderer.
- `server/` owns PvP saves, raid settlement, matchmaking, Telegram and leagues. It keeps its own lockfile and deployment build profile. It depends on the library in `client/` for shared game rules, so changes there can affect both the server and the browser.
- In `server/src/`, start with `auth/` for sign-in and Telegram polling, `bots/` for generation and test opponents, `db/` for PostgreSQL, `profile/` for save transactions and journals, and `raid/` for matchmaking, settlement, the defence rollout, and replays.
- `web/` contains the browser shell, service worker and Emscripten bridge. Files in `web/dist/` are generated.
- `web/` also owns the npm lockfile, Biome configuration, and JavaScript tests. Install these tools with `npm --prefix web ci`.
- `tools/build/` prepares assets and launches builds, `tools/web/` serves the browser client, `tools/pvp/` holds API checks and operator queries, and `tools/ai/` and `tools/replay/` cover training and playback. The root `run.py` opens the desktop game.
- `training/` holds tactical puzzles, reference checkpoints, and the reproducible training recipe. The live PvP defender loads its checkpoints from `server/models/`.
- `tools/build/prepare.py` builds `assets/pack/` from the local IPA and the tracked build inputs. The ignored `tools/unit_palettes/` directory can supply approved recoloured PNGs and their checksum manifest. The builder derives the animation metadata from the IPA and uses the original palettes when the directory is absent. The hash of `assets/pack/scene.json` identifies existing saves.
- Write public docs in English. Keep `docs/ai-lab.md` focused on reusable instructions. Summarize related AI experiments in one short entry in `docs/ai-training-summary.md` covering the change, benchmark, result and decision. Update that entry for follow-up runs.
- Keep detailed analyses, run-specific commands, full tables, logs, test notes, replays and release-specific operator notes in `.local/`. Do not add a page or a running log in `docs/` for each experiment.
- For local training queues, use import-safe entry points, check for Python standard library name collisions, and cap memory and worker counts for the whole process tree. Verify one job before scaling up.

## Versions and changelog

- Use one changelog entry per version and a single `Unreleased` section for pending changes. Group related entries by feature and fold draft deployment notes into the release entry.
- Prepare releases by updating both Cargo package versions and lockfiles together, reviewing the changes since the previous release, and checking that the changelog uses the same version. Keep experimental results in the AI summary and local run artifacts.

## User interface copy

- Never use the middle dot (U+00B7, `·`) as a separator in user interfaces, including prototypes, hints, notifications and buttons. Use natural wording, separate lines or spacing. Check all supported languages before shipping.

## Browser updates

- Web releases require an update by default. Keep this mode for changes to gameplay, prices, saves or the API. The server checks `X-Warzone-Build` on game requests and rejects incompatible clients with HTTP 426. The browser blocks controls, counts down five seconds and reloads the signed-in game.
- For compatible presentation changes, use `python3 -B tools/build/build.py --web-shell-only --soft-update` or `--web --soft-update` for a full build. Start from the previous published `web/dist/version.json`. This lets players choose «Позже». Publish the manifest last and keep the API copy identical. See [the release instructions](docs/pvp.md#releases).
- Preview the dialogs on the local stand at `http://127.0.0.1:8083/?update=required`, `/?update=soft` and `/?update=retry`, or choose «Окна обновления» in the test settings or map toolbar. Previews never reload the page. Check initial focus on the title and visible keyboard focus after Tab.

## Checks

When addressing an audit or an earlier proposal, check each finding against the current implementation and verify the affected workflow. Record the evidence for each fix and identify any remaining issues or untested claims explicitly.

```bash
python3 -B tools/check.py --scripts-only
cargo fmt --manifest-path server/Cargo.toml --all -- --check
cargo clippy --locked --all-targets
cargo test --locked --lib --tests
CARGO_TARGET_DIR=target/server cargo clippy --locked --manifest-path server/Cargo.toml --all-targets
CARGO_TARGET_DIR=target/server cargo test --locked --manifest-path server/Cargo.toml
```

Prepare the pack before native or server tests with `python3 -B tools/build/prepare.py`. For browser tests use Node 22+, Chromium and a served web build. PvP smoke tests use a separate PostgreSQL database and test accounts. See [the PvP runbook](docs/pvp.md).

Player-visible behaviour belongs in [ORIGINAL-DIFFERENCES.md](ORIGINAL-DIFFERENCES.md) and release summaries in [CHANGELOG.md](CHANGELOG.md). Keep saves, generated packs, private server config and operator scripts in the existing ignored directories.

## AI behavor

Automatically delegate to subagents whenever it could improve accuracy, quality or speed.
