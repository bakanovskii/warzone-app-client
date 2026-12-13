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

## Play in a browser

The web build uses Emscripten 7.0.0 and was tested with Rust `nightly-2026-06-11` and its `rust-src` component.

```bash
source /path/to/emsdk/emsdk_env.sh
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
