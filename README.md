# Warzone / Линия Огня

Unofficial Rust recreation of Playkot's Warzone for iOS. Play the campaign locally on Linux or in a browser. The PvP server adds asynchronous raids and Telegram sign-in.

Channel in Telegram: https://t.me/warzone_restoration

![Game preview](third_party/photos/cover.png)

## Play locally

Put the original **Warzone 1.11.2 IPA** next to `Cargo.toml` as `warzone.ipa`. The build verifies it against [the asset manifest](tools/assets.json). Linux builds require current stable Rust, Python 3.11+, FFmpeg and SDL2 2.0.18+ development headers.

```bash
python3 -B run.py
python3 -B run.py --profile new-game
```

The launcher prepares `assets/pack/` and builds a release binary. Native profiles live in `saves/<name>/`. Use `--no-build` to reuse the prepared pack and binary.

For the custom zombie and Skalov colours, copy the palette handoff's `manifest.json` and `units/` into the local `tools/unit_palettes/` directory. Git ignores that directory. A build with the IPA alone uses the original sprites.

## Play in a browser

The web build uses Emscripten 7.0.0 and was tested with Rust `nightly-2026-06-11` and its `rust-src` component.

```bash
source /path/to/emsdk/emsdk_env.sh
rustup toolchain install nightly-2026-06-11 --component rust-src
rustup target add wasm32-unknown-emscripten --toolchain nightly-2026-06-11
WARZONE_WEB_TOOLCHAIN=nightly-2026-06-11 python3 -B tools/build.py --web
python3 -B tools/serve.py
```

Open <http://127.0.0.1:8080>. The PWA works offline after its cache finishes downloading. Browser saves are stored in IndexedDB and can be exported from the start screen. Phones need HTTPS for installation.

## Development

```bash
python3 -m venv .venv
source .venv/bin/activate
pip install -r requirements-dev.txt
npm ci
python3 -B tools/check.py
```

Use `python3 -B tools/check.py --scripts-only` for Python and web checks without the IPA. Browser smoke tests need Node 22+ and Chromium. See [agent and contributor notes](AGENTS.md) for separate server checks.

- [PvP setup and deployment](docs/pvp.md)
- [Differences from the original game](ORIGINAL-DIFFERENCES.md)
- [Release history](CHANGELOG.md)
