# Warzone

Unofficial Rust recreation of Playkot's Warzone for iOS. Play locally on Linux or sign in with Telegram to play in a browser. The online game includes the campaign and asynchronous raids.

Channel in Telegram: https://t.me/warzone_restoration

![Game preview](third_party/photos/cover.png)

## Play locally

The [source scene](config/scene/README.md), campaign maps, triggers, stable identifiers and historical text are part of the checkout. A fresh media import needs the original files. The map checks run without them.

Put the original **Warzone 1.11.2 IPA** in the repository root as `warzone.ipa`. The build verifies it against [the asset manifest](tools/build/assets.json). Linux builds require current stable Rust, Python 3.11+, FFmpeg and SDL2 2.0.18+ development headers.

```bash
python3 -B run.py
python3 -B run.py --profile new-game
```

The launcher prepares `assets/pack/` and builds a release binary. The preparer also creates `assets/pack-inputs/` with selected compiler and web assets. After the first import, `python3 -B tools/build/build.py --web --prepared` reuses [the prepared directories](config/assets/README.md#import-and-reuse) without access to the original archive or raw Flash exports. Native profiles live in `saves/<name>/`. Use `--no-build` to reuse the prepared pack and binary.

For the custom zombie and Skalov colours, copy the palette handoff's `manifest.json` and `units/` into the local `tools/unit_palettes/` directory. Git ignores that directory. A build with the IPA alone uses the original sprites.

### Optional Flash resources

[pc-cache.toml](pc-cache.toml) maps the recovered Flash libraries to selection rings, quest markers, base and campaign maps, the obstacle clearing tractor, harvesters, cannon, machine gun towers, the hospital and Foreign Ministry with their windows, medical crates, oil barrels, fences, tents, warehouses, headquarters, training grounds, vehicle factories, oil derricks and mines. Place the SWF files listed under `[sha256]` in `assets/flash/`. The importer skips the four historical XML and JSON entries. The [scene template](config/scene/README.md), [atlas regions](config/assets/atlases/README.md), [animation timelines](config/assets/timelines/README.md), [UI layouts](config/assets/layouts/README.md) and [background settings](config/assets/README.md#import-and-reuse) are checked in. Normal preparation reads only images, fonts and audio from the IPA. Keep the IPA in the repository root. A fresh checkout without that directory builds the IPA version.

For the first import, install JDK 17+, FFDec (tested with 26.5.0), ImageMagick with `convert` and `montage`, a C++17 compiler, libjpeg-turbo, libpng and zlib development headers. Set `FFDEC_LIB` if FFDec's JARs are outside `/usr/share/java/ffdec/lib`.

```bash
# Skip this line if the verified files are already in assets/flash.
python3 -B tools/build/import_flash.py /path/to/recovered-collection
python3 -B tools/build/prepare.py
```

The desktop and web build commands run the same preparation step. It checks every source digest, caches the extracted images under `assets/flash-cache/` and composes `assets/pack/` from the verified IPA base. A missing required file or an incorrect digest stops the build. Files under `[optional_sha256]` can be omitted. When present, their digests must match as well. When adding a library, record its digest and mapping in the table and add its scene conversion in [flash.py](tools/build/flash.py). For existing buildings, each `[[buildings]]` rule lists the IDs sharing a model and the one-based construction, ready and ruin frames. Supply all four directions in both palettes. Use `ambient` for loops visible at rest and `production` for the working layer. A `stride` samples every nth frame at a proportionally lower frame rate. The atlas builder trims transparent margins and records offsets per frame. When a working clip contains part of the idle building, use `working_offsets` to align shared features by facing. For retained mobile clips, `ipa_working_offsets` applies to the combined pack only. The client and API read the allowed rotations from the generated scene. Check the new scene hash before deploying. The API and browser must share the same pack. Migrating existing online profiles requires a separate database update, including completed migration markers.

For the PC HUD, placement panel and 2014 quest windows, put the exported layers, fonts and the `deployment/` and `quests/` subdirectories in `assets/ok-hud/`. Desktop and web builds pick them up automatically. The legacy `WARZONE_HUD_PREVIEW` environment variable can override the directory with an absolute path. Incomplete exports fail compilation. An IPA-only build without either source uses the mobile HUD and quest windows. Both builds support Combat Missions.

For `deployment/`, use the original 005 battle HUD v4 sprites 9, 14, 30 and 77 as RGBA PNGs named by sprite ID. Export 77 with its editable captions cleared so the runtime can localize them. From 007 map tooltips, use sprites 16, 60, 78, 82 and 84 with a `stat` filename prefix. The tactical interface reads these layers directly and keeps them out of the save identity.

## Play in a browser

The web build uses Emscripten 7.0.0 and was tested with Rust `nightly-2026-06-11` and its `rust-src` component. The [game linker](tools/build/asyncify_link.py) handles the final Asyncify link with aborting panics. It removes rustc's implicit WebAssembly exceptions flag and uses the SDK's default BigInt support. When changing the toolchain, check the module with `wasm-opt web/dist/game.wasm --all-features --disable-exception-handling --vacuum -o /dev/null` and exercise browser startup, resume, audio and a raid.

```bash
source /path/to/emsdk/emsdk_env.sh
npm --prefix web ci
rustup toolchain install nightly-2026-06-11 --component rust-src
rustup target add wasm32-unknown-emscripten --toolchain nightly-2026-06-11
WARZONE_WEB_TOOLCHAIN=nightly-2026-06-11 python3 -B tools/build/build.py --web
python3 -B tools/web/serve.py --pvp-port 8091
```

Start the [game API](docs/pvp.md#local-testing) on port 8091 and open <http://127.0.0.1:8080>. Select **Играть** to sign in with Telegram. Browser play needs a connection, and the server stores progress. You can download game files ahead of time from Settings. Phones need HTTPS for web app installation.

## Development

[Game configuration](config/README.md) groups the [balance catalog](config/balance/README.md), [translations](config/locales/README.md), [events](config/events/README.md), [map](config/maps/README.md), [visual bindings](config/assets/README.md) and [nicknames](config/identity/README.md). Run `python3 -B tools/balance/compile.py --check-release` and `python3 -B tools/locales/catalog.py` independently of the asset pack. Review [construction history](config/balance/HISTORY.md) before publishing a new tariff.

The [root Cargo workspace](Cargo.toml) builds two packages. The [shared library](shared/src/lib.rs) contains combat, progression, the economy, the scene, commands and save formats. The [client](client/Cargo.toml) enables the library's `ui` feature for the desktop and WebAssembly builds. Its [main loop](client/src/main.rs) and [renderer](client/src/app/render.rs) run the game. The [browser shell](web/) handles sign-in, downloads and updates.

The [PvP API](server/Cargo.toml) builds separately with its own lockfile. It uses the same game rules with `ui` disabled, so building the API skips SDL, font rendering and the optional HUD artwork. Changes to shared rules affect both builds.

Run the following commands from the repository root.

```bash
python3 -m venv .venv
source .venv/bin/activate
pip install -r requirements-dev.txt
npm --prefix web ci
python3 -B tools/check.py
```

The default checks include formatting, Clippy and tests for the workspace and API. A separate Clippy pass checks the shared library and its tests without the client UI feature. Run `python3 -B tools/check.py --scripts-only` for Python and web checks without local art. Add `--prepared` to validate an existing pack and compiler inputs. For full native checks without the source archive, use `python3 -B tools/check.py --prepared`. Browser smoke tests need Node 22+ and Chromium.

After building the desktop game, run `python3 -B tools/build/native_smoke.py --binary target/debug/warzone-app-client` to exercise SDL input, camera movement, rotation, production across restarts and the opening tutorial. The check uses the prepared pack, software rendering and isolated temporary profiles.

The native checks include `python3 -B tools/build/check_config_inputs.py`. It runs the real build scripts in four temporary Cargo packages with empty libraries. They cover the client, the server and the shared library with and without `ui`. This offline check requires the prepared fonts. It verifies which rules, [language files](config/locales/README.md) and compiler edits trigger each build. It also checks HUD installation, removal and external overrides, then repeats each build to catch unnecessary recompilation.

Run `python3 -B tools/check.py --prepared --postgres` to include optimized database tests on a disposable PostgreSQL cluster. For those tests alone, use `python3 -B tools/pvp/check_postgres.py`. To compare a running local test server with its web build, use `python3 -B tools/web/check_stand.py --port 8080 --web web/dist`. Adjust the port and build directory to match your setup. See [local PvP testing](docs/pvp.md#local-testing) for prerequisites.

- [PvP setup and deployment](docs/pvp.md)
- [AI lab and experiment results](docs/ai-lab.md). Self-play requires zstd, training uses NumPy and PyTorch, and the puzzle editor uses Tkinter.
- [Differences from the original game](ORIGINAL-DIFFERENCES.md)
- [Release history](CHANGELOG.md)
