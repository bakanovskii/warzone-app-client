#!/usr/bin/env python3
"""Build the native client or the Emscripten browser distribution."""

import argparse
import filecmp
import json
import os
import re
import shutil
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

from prepare import ROOT, digest, prepare
from web_cache import BUNDLE, GAME_FILES, version_distribution

RETIRED_SHELL_FILES = (
    "loading-background.png",
    "loading-phone.png",
    "loading-ipad.png",
    "base-poster.jpg",
    "base.mp4",
    "welcome.jpg",
    "button-back.png",
    "welcome-pan.js",
    "storage.js",
    "help-alisa.png",
    "button-help.png",
    "commander.png",
    "accounts.js",
    "vk-bridge.js",
    "vk-bridge-license.txt",
)


def run(*args, env=None):
    subprocess.run(list(map(str, args)), cwd=ROOT, env=env, check=True)


def loading_layout(source, dist):
    """Keep loader rectangles/type in the IPA coordinate system, including pivots."""
    symbols = json.loads((source / "data/ui/progress/progressscreen.json").read_text())["symbols"]
    selectors = {
        "progressscreen_progress_group_child0.png": ".loading-track",
        "progressscreen_child3.png": ".loading-studio",
        "logo_ru": ".loading-logo",
        "bar": "#progress",
        "percents_txt": "#percent",
        "status_txt": "#loading-status",
    }
    css = ["/* Generated from the original IPA progressscreen.json. */"]
    for layout, key, background in [
        ("long", "progressScreen_long", "loading-background.webp"),
        ("phone", "progressScreen", "loading-phone.webp"),
        ("ipad", "progressScreen_iPad", "loading-ipad.webp"),
    ]:
        root = symbols[key]
        prefix = f'#loading[data-layout="{layout}"]'
        css.append(f'{prefix} {{ background-image: url("{background}?v=__WEB_BUILD__"); }}')
        css.append(
            f"{prefix} .loading-stage {{ width: {root['size']['width']}px; "
            f"height: {root['size']['height']}px; }}"
        )

        def visit(node, x=0, y=0, prefix=prefix):
            pos, pivot = node.get("pos", {}), node.get("pivot", {})
            x, y = x + pos.get("x", 0), y + pos.get("y", 0)
            selector = selectors.get(node.get("id")) or selectors.get(node.get("imageFileName"))
            if selector:
                size = node["size"]
                rules = [
                    f"left: {x + pivot.get('x', 0):g}px",
                    f"top: {y + pivot.get('y', 0):g}px",
                    f"width: {size['width']:g}px",
                    f"height: {size['height']:g}px",
                ]
                if "fontSize" in node:
                    rules += [
                        f"font-size: {node['fontSize']}px",
                        f"line-height: {node['lineHeight']}px",
                        f"text-align: {node['align']}",
                    ]
                css.append(f"{prefix} {selector} {{ {'; '.join(rules)}; }}")
            for child in node.get("children", []):
                visit(child, x, y)

        visit(root)
    (dist / "loading-layout.css").write_text("\n".join(css) + "\n")


def web_background(source, output):
    run(
        "ffmpeg",
        "-nostdin",
        "-v",
        "error",
        "-y",
        "-i",
        source,
        "-frames:v",
        "1",
        "-threads",
        "1",
        "-c:v",
        "libwebp",
        "-quality",
        "88",
        "-compression_level",
        "5",
        "-preset",
        "picture",
        output,
    )


def branding_file(name):
    local = ROOT / "web/branding" / name
    if local.is_file() or not (ROOT / ".git").is_file():
        return local
    # Linked worktrees omit the owner's Git-ignored artwork.
    common = Path(
        subprocess.check_output(
            ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=ROOT, text=True
        ).strip()
    )
    if common.name == ".git":
        return common.parent / "web/branding" / name
    return local


def web_shell(dist, *, soft_update=False):
    for name in (
        "index.html",
        "style.css",
        "app.js",
        "telegram.js",
        "audio.js",
        "update.js",
        "pvp.js",
        "assets.js",
        "manifest.webmanifest",
    ):
        shutil.copyfile(ROOT / "web" / name, dist / name)
    source = ROOT / "assets/ipa"
    for name, relative in {
        "loading-logo.png": "data/ui/progress/progressscreen_logo_ru.png",
        "loading-track.png": "data/ui/progress/progressscreen_progress_group_child0.png",
        "loading-studio.png": "data/ui/progress/progressscreen_child3.png",
        "loading-bar.png": "data/ui/progress/progressscreen_progress_group_bar.png",
        "button-green.png": "data/ui/messagebox/bcm_gui_messagebox_ok_btn.png",
        "nickname-frame.png": "data/ui/messagebox/bcm_gui_messagebox_child0.png",
        "button-close.png": "data/ui/messagebox/bcm_gui_messagebox_close_btn.png",
        "button-settings.png": "data/ui/hud_bottom/bc_gui_001_hud_menu_settingsbtn_settings.png",
        "menu-click.mp3": "data/audio/sounds/click1.mp3",
        "offline-check.png": "data/ui/quests/bcm_gui_quests_item_complete_icon.png",
        "candara.ttf": "CANDARA.TTF",
        "candara-bold.ttf": "CANDARAB.TTF",
        "candara-bold-italic.ttf": "CANDARAZ.TTF",
        "franklin.ttf": "FRANKLIN GOTHIC DEMI COND REGULAR.TTF",
        "domino.ttf": "a_DomIno BoldItalic.ttf",
        "cafeta.ttf": "CAFETA_.TTF",
    }.items():
        shutil.copyfile(source / relative, dist / name)
    # Fill just the gear's 30×30 rectangle from the matching background rows.
    # All other pixels, including the frame and transparent padding, stay original.
    run(
        "ffmpeg",
        "-nostdin",
        "-v",
        "error",
        "-y",
        "-i",
        dist / "button-settings.png",
        "-filter_complex_threads",
        "1",
        "-filter_complex",
        "format=rgba,split=2[base][sample];"
        "[sample]crop=1:30:17:18:exact=1,scale=30:30:flags=neighbor[face];"
        "[base][face]overlay=20:18:format=rgb",
        "-frames:v",
        "1",
        "-threads",
        "1",
        dist / "button-settings-blank.png",
    )
    loading_layout(source, dist)
    for name, relative in {
        "loading-background": "data/ui/progress/progressscreen_long_child0.png",
        "loading-phone": "data/ui/progress/progressscreen_child0.png",
        "loading-ipad": "data/ui/progress/progressscreen_ipad_child0.png",
    }.items():
        web_background(source / relative, dist / f"{name}.webp")
    poster = branding_file("base-poster.jpg")
    if not poster.is_file():
        poster = source / "data/ui/progress/progressscreen_long_child0.png"
    web_background(poster, dist / "base-poster.webp")
    favicon = branding_file("favicon.ico")
    if favicon.is_file():
        shutil.copyfile(favicon, dist / "favicon.ico")
    else:
        run(
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-i",
            ROOT / "assets/pack/app-icon.png",
            "-vf",
            "scale=32:32",
            "-frames:v",
            "1",
            "-threads",
            "1",
            dist / "favicon.ico",
        )
    for size in (192, 512):
        run(
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-i",
            ROOT / "assets/pack/app-icon.png",
            "-vf",
            f"scale={size}:{size}",
            "-frames:v",
            "1",
            "-threads",
            "1",
            dist / f"icon-{size}.png",
        )
    version_distribution(dist, (ROOT / "web/sw.js").read_text(), soft_update=soft_update)


def prepare_web_audio(pack, directory):
    directory.mkdir(parents=True, exist_ok=True)
    scene = json.loads((pack / "scene.json").read_text())
    names = set()
    for name, clip in scene["audio"]["clips"].items():
        original = ROOT / "assets/ipa/data" / clip["source"]
        if original.suffix != ".mp3" or digest(original) != clip["source_sha256"]:
            raise ValueError(f"Invalid browser audio source: {original}")
        target = directory / Path(name).with_suffix(".mp3").name
        names.add(target)
        if not target.is_file() or digest(target) != clip["source_sha256"]:
            shutil.copyfile(original, target)
    for stale in directory.glob("*.mp3"):
        if stale not in names:
            stale.unlink()


def replaced_web_textures(pack):
    """Skip superseded IPA art only in the web preload. Keep both packs intact."""
    original = pack.with_name("." + pack.name + "-ipa")
    if not (original / "scene.json").is_file() or "flash" not in json.loads(
        (pack / "build.json").read_bytes()
    ):
        return []
    # Each registered path occurs once in scene.textures. Any further occurrence
    # (including a reference from a sidecar) keeps the PNG in the browser.
    paths = re.compile(rb"assets/[a-f0-9]{64}\.png")

    def occurrences(folder):
        hits = Counter()
        for file in folder.glob("*.json"):
            hits.update(paths.findall(file.read_bytes()))
        return hits

    before, after = occurrences(original), occurrences(pack)
    registered = json.loads((pack / "scene.json").read_bytes())["textures"]
    return sorted(
        name.decode()
        for name, count in after.items()
        if count == 1 and before[name] > 1 and name.decode() in registered
    )


def cargo_target_dir():
    # Cargo runs from ROOT even when the launcher was invoked elsewhere.
    return ROOT / (os.getenv("CARGO_TARGET_DIR") or os.getenv("CARGO_BUILD_TARGET_DIR") or "target")


def build(web=False, *, soft_update=False):
    pack = prepare(ROOT / "warzone.ipa", ROOT / "assets/pack")
    env = os.environ.copy()
    env.setdefault("CARGO_BUILD_JOBS", "1")
    # Pin the same directory for Cargo and for the subsequent artifact lookup.
    target = cargo_target_dir()
    env["CARGO_TARGET_DIR"] = str(target)
    if not web:
        run("cargo", "build", "--release", "--locked", env=env)
        return target / "release/warzone-app-client"
    sdk = Path(env.get("EMSDK", ROOT / ".tools/emsdk"))
    emdir = sdk / "upstream/emscripten"
    if not (emdir / "emcc").is_file():
        raise SystemExit(
            "Install/activate emsdk, source emsdk_env.sh and rustup target add wasm32-unknown-emscripten"
        )
    env.update(EMSDK=str(sdk), EMCC_CORES="1", BINARYEN_CORES="1")
    env["PATH"] = str(emdir) + os.pathsep + env["PATH"]
    node = sorted((sdk / "node").glob("*/bin/node"))
    if node:
        env["EMSDK_NODE"] = str(node[-1])
    obj = ROOT / ".local/bridge.o"
    obj.parent.mkdir(exist_ok=True)
    web_audio = obj.parent / "web-audio"
    prepare_web_audio(pack, web_audio)
    run(emdir / "emcc", "-O2", "-c", ROOT / "web/bridge.c", "-o", obj, env=env)
    flags = [
        "-Cpanic=abort",
        "-Ctarget-feature=-exception-handling",
        "-Clink-arg=" + str(obj),
        "-Clink-arg=-O1",
        "-Clink-arg=-fno-exceptions",
    ]
    # Rust embeds source locations in panic messages, including those from
    # build-std. Keep the crate and line number without the builder's home.
    for path, alias in (
        (Path.home(), "/build"),
        (env.get("CARGO_HOME"), "/cargo"),
        (env.get("RUSTUP_HOME"), "/rustup"),
        (ROOT, "/game"),
    ):
        if path:
            flags.append(f"--remap-path-prefix={path}={alias}")
    # Only the direct online and frame bridge calls suspend. Rust's indirect
    # entry/backtrace wrappers must still be explicitly instrumented below.
    # SDL's internal
    # swap sleep is disabled and audio is Web Audio, not an indirect callback.
    # Avoid instrumenting every font/render/serde vtable as potentially async.
    settings = [
        "USE_SDL=2",
        "ASYNCIFY=1",
        "ASYNCIFY_IGNORE_INDIRECT=1",
        "ASYNCIFY_ADD=['*lang_start*','*__rust_begin_short_backtrace*','*call_once*','*do_call*','*main*']",
        "ALLOW_MEMORY_GROWTH=1",
        "INITIAL_MEMORY=134217728",
        "MAXIMUM_MEMORY=1073741824",
        "STACK_SIZE=8388608",
        "ASYNCIFY_STACK_SIZE=131072",
        "MODULARIZE=1",
        "EXPORT_NAME=createWarzone",
        "ENVIRONMENT=web",
        "FORCE_FILESYSTEM=1",
        "LZ4=1",
        "EXPORTED_FUNCTIONS=['_main','_wz_cancel_pointer']",
        "EXPORTED_RUNTIME_METHODS=['FS','callMain','setCanvasSize']",
    ]
    flags += ["-Clink-arg=-s" + s for s in settings]
    flags += [
        "-Clink-arg=--preload-file",
        "-Clink-arg=" + str(pack) + "@/assets",
        "-Clink-arg=--exclude-file",
        "-Clink-arg=*.pcm",
        "-Clink-arg=--preload-file",
        "-Clink-arg=" + str(web_audio) + "@/assets/assets",
    ]
    for texture in replaced_web_textures(pack):
        flags.extend(["-Clink-arg=--exclude-file", "-Clink-arg=*/" + texture])
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    # Rebuild std with this SDK's ABI and panic=abort; prebuilt std can pull in
    # legacy WASM exceptions, which Asyncify explicitly cannot instrument.
    run(
        "cargo",
        "+" + env.get("WARZONE_WEB_TOOLCHAIN", "nightly"),
        "build",
        "-Zbuild-std=std,panic_abort",
        "--profile",
        "web",
        "--locked",
        "--target",
        "wasm32-unknown-emscripten",
        "--bin",
        "warzone-app-client",
        env=env,
    )
    return publish(rebuild=True, soft_update=soft_update)


def publish(*, rebuild, soft_update=False):
    # Local servers can be running during a build. Never expose the raw JS
    # placeholders while FFmpeg is still preparing the loading screens.
    dist = ROOT / "web/dist"
    dist.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dist.parent) as tmp:
        staged = Path(tmp)
        # A stray file from an old release would change the build ID and
        # become a mandatory download for every new service worker.
        if soft_update:
            shutil.copyfile(dist / "version.json", staged / "version.json")
        if (dist / BUNDLE).is_file():
            (staged / BUNDLE).hardlink_to(dist / BUNDLE)
        if rebuild:
            copy_runtime(staged)
        else:
            for name in GAME_FILES:
                (staged / name).hardlink_to(dist / name)
        web_shell(staged, soft_update=soft_update)
        # Keep the release probe on the previous build until all files are ready.
        last = ("index.html", "sw.js", "version.json")
        files = list(staged.iterdir())
        for path in files:
            target = dist / path.name
            if path.name not in last and not (target.exists() and path.samefile(target)):
                path.replace(target)
        for name in last:
            (staged / name).replace(dist / name)
        for name in RETIRED_SHELL_FILES:
            if (dist / name).is_file():
                (dist / name).unlink(missing_ok=True)
    return dist


def copy_runtime(dist):
    source = cargo_target_dir() / "wasm32-unknown-emscripten/web"
    for suffix in ("js", "wasm", "data"):
        # Cargo renames the JS entry point; emcc sidecars keep the Rust stem
        # and its .data package remains in deps/ on this target.
        candidates = [
            directory / (stem + "." + suffix)
            for directory in (source, source / "deps")
            for stem in ("warzone-app-client", "warzone_app_client")
        ]
        found = [p for p in candidates if p.is_file()]
        if not found:
            raise FileNotFoundError("Missing Emscripten output: " + suffix)
        # Cargo can hard-link the same artifact in both directories. A
        # different copy may be left over from a previous SDK or build.
        src = found[0]
        for other in found[1:]:
            if not src.samefile(other) and not filecmp.cmp(src, other, shallow=False):
                raise RuntimeError(f"Conflicting Emscripten outputs: {src} and {other}")
        if suffix == "js":
            script = src.read_text()
            # The preload package name also appears in both dependency IDs.
            # Normalize all three together before publishing the loader.
            for directory in (source / "deps", source):
                script = script.replace(directory.as_posix() + "/", "")
            for stem in ("warzone-app-client", "warzone_app_client"):
                script = script.replace(stem + ".wasm", "game.wasm").replace(
                    stem + ".data", "game.data"
                )
            script = re.sub(r"(?m)^// (?:end )?include: /[^\n]*\.js$", "", script)
            (dist / "game.js").write_text(script)
        else:
            shutil.copyfile(src, dist / ("game." + suffix))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--web", action="store_true")
    parser.add_argument(
        "--web-shell-only",
        action="store_true",
        help="Repackage web HTML/art without rebuilding WASM",
    )
    parser.add_argument(
        "--soft-update",
        action="store_true",
        help="Keep clients compatible with the previous web/dist/version.json (web only)",
    )
    args = parser.parse_args()
    if args.soft_update and not (args.web or args.web_shell_only):
        parser.error("--soft-update requires --web or --web-shell-only")
    if args.soft_update and not (ROOT / "web/dist/version.json").is_file():
        parser.error("--soft-update requires the previous web/dist/version.json")
    if args.web_shell_only:
        dist = ROOT / "web/dist"
        if not (dist / "game.wasm").is_file():
            parser.error("Build --web first")
        print(publish(rebuild=False, soft_update=args.soft_update))
    else:
        print(build(args.web, soft_update=args.soft_update))
