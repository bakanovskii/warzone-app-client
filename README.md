# Warzone

Unofficial Rust recreation of Playkot's Warzone for iOS. Play locally on Linux or sign in with Telegram to play in a browser. The online game includes the campaign and asynchronous raids.

Channel in Telegram: https://t.me/warzone_restoration

![Game preview](third_party/photos/cover.png)

## Play locally

Put the original **Warzone 1.11.2 IPA** in the repository root as `warzone.ipa`. The build verifies it against [the asset manifest](tools/build/assets.json). Linux builds require current stable Rust, Python 3.11+, FFmpeg and SDL2 2.0.18+ development headers.

```bash
python3 -B run.py
python3 -B run.py --profile new-game
```

The launcher prepares `assets/pack/` and builds a release binary. Native profiles live in `saves/<name>/`. Use `--no-build` to reuse the prepared pack and binary.

For the custom zombie and Skalov colours, copy the palette handoff's `manifest.json` and `units/` into the local `tools/unit_palettes/` directory. Git ignores that directory. A build with the IPA alone uses the original sprites.

### Optional Flash resources

[pc-cache.toml](pc-cache.toml) maps the recovered Flash libraries to selection rings, quest markers, base and campaign maps, the obstacle clearing tractor, harvesters, cannon, machine gun towers, the hospital and Foreign Ministry with their windows, medical crates, oil barrels, fences, tents, warehouses, headquarters, training grounds, vehicle factories, oil derricks and mines. Place the original files listed under `[sha256]` together in `assets/flash/`. Keep the IPA in the repository root. A fresh checkout without that directory builds the IPA version.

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

The web build uses Emscripten 7.0.0 and was tested with Rust `nightly-2026-06-11` and its `rust-src` component.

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

The Rust client and shared game rules live in `client/`, the PvP API in `server/`, and the browser shell in `web/`. Run the following commands from the repository root.

```bash
python3 -m venv .venv
source .venv/bin/activate
pip install -r requirements-dev.txt
npm --prefix web ci
python3 -B tools/check.py
```

Use `python3 -B tools/check.py --scripts-only` for Python and web checks without the IPA. Browser smoke tests need Node 22+ and Chromium. See [agent and contributor notes](AGENTS.md) for separate server checks.

- [PvP setup and deployment](docs/pvp.md)
- [AI lab and experiment results](docs/ai-lab.md). Self-play requires zstd, training uses NumPy and PyTorch, and the puzzle editor uses Tkinter.
- [Differences from the original game](ORIGINAL-DIFFERENCES.md)
- [Release history](CHANGELOG.md)
