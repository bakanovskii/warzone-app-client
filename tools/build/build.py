#!/usr/bin/env python3
"""Build the native client or the Emscripten browser distribution."""

import argparse
import ctypes
import filecmp
import glob
import json
import os
import re
import shutil
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

from compatibility import wasm_identity
from prepare import ROOT, digest, pack_inputs, prepare, ui_layouts, verify
from web_cache import (
    BUNDLE,
    GAME_FILES,
    inherited_runtime,
    verify_distribution,
    version_distribution,
)
from web_events import prepare_web_events
from web_locales import prepare_web_locales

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


def loading_layout(dist):
    """Emit the responsive loader CSS from the reviewed layout in logical pixels."""
    layouts = ui_layouts.loading()
    selectors = {
        "track": ".loading-track",
        "studio": ".loading-studio",
        "logo": ".loading-logo",
        "bar": "#progress",
        "percent": "#percent",
        "status": "#loading-status",
    }
    # Keep the original provenance comment byte-identical for published shells.
    css = ["/* Generated from the original IPA progressscreen.json. */"]
    for layout, background in [
        ("long", "loading-background.webp"),
        ("phone", "loading-phone.webp"),
        ("ipad", "loading-ipad.webp"),
    ]:
        root = layouts[layout]
        prefix = f'#loading[data-layout="{layout}"]'
        css.append(f'{prefix} {{ background-image: url("{background}?v=__WEB_BUILD__"); }}')
        css.append(
            f"{prefix} .loading-stage {{ width: {root['width']}px; height: {root['height']}px; }}"
        )
        for name, node in root["elements"].items():
            rules = [
                f"left: {node['x']:g}px",
                f"top: {node['y']:g}px",
                f"width: {node['width']:g}px",
                f"height: {node['height']:g}px",
            ]
            if "fontSize" in node:
                rules += [
                    f"font-size: {node['fontSize']}px",
                    f"line-height: {node['lineHeight']}px",
                    f"text-align: {node['align']}",
                ]
            css.append(f"{prefix} {selectors[name]} {{ {'; '.join(rules)}; }}")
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
    prepare_web_events(ROOT, dist)
    prepare_web_locales(ROOT, dist)
    source = pack_inputs.directory(ROOT / "assets/pack")
    for name, relative in pack_inputs.web_files().items():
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
    loading_layout(dist)
    for name, relative in pack_inputs.BACKGROUNDS.items():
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
    version_distribution(
        dist,
        (ROOT / "web/sw.js").read_text(),
        soft_update=soft_update,
        identity=wasm_identity(dist / "game.wasm"),
    )


def prepare_web_audio(pack, directory):
    if directory.is_symlink():
        raise ValueError(f"Unexpected audio directory symlink: {directory}")
    directory.mkdir(parents=True, exist_ok=True)
    scene = json.loads((pack / "scene.json").read_text())
    names = set()
    for name, clip in scene["audio"]["clips"].items():
        original = pack_inputs.directory(pack) / "data" / clip["source"]
        if original.suffix != ".mp3" or digest(original) != clip["source_sha256"]:
            raise ValueError(f"Invalid browser audio source: {original}")
        target = directory / Path(name).with_suffix(".mp3").name
        if target.is_symlink() or target.name in names:
            raise ValueError(f"Invalid or duplicate browser audio target: {target}")
        names.add(target.name)
        if not target.is_file() or digest(target) != clip["source_sha256"]:
            shutil.copyfile(original, target)
    return names


def replaced_web_textures(pack):
    """Omit superseded textures from the web preload. Keep both packs intact."""
    if "flash" not in json.loads((pack / "build.json").read_bytes()):
        return []
    # The tracked blueprint lists the original texture references. Never rely
    # on the optional intermediate IPA pack when distributing prepared assets.
    hashed = re.compile(rb"assets/[a-f0-9]{64}\.png")
    before = Counter()
    for part in (ROOT / "config/scene/snapshot").glob("*.json"):
        before.update(hashed.findall(part.read_bytes()))
    after = Counter()
    for stem in ("scene", "ambient", "pvp_art", "mission_ui", "battle_art"):
        after.update(hashed.findall((pack / (stem + ".json")).read_bytes()))
    registered = json.loads((pack / "scene.json").read_bytes())["textures"]
    return sorted(
        name.decode()
        for name, count in after.items()
        if count == 1 and before[name] > 1 and name.decode() in registered
    )


def preload_args(directory, registered):
    """Translate the verified file set into Emscripten source path filters."""
    excluded = []

    def scan(folder):
        for path in folder.iterdir():
            if path.is_symlink():
                raise ValueError(f"Unexpected preload symlink: {path}")
            if path.is_dir():
                scan(path)
            elif path.relative_to(directory).as_posix() not in registered:
                # The packager matches the full source path with fnmatch. A
                # wildcard in a backup's name must never hide a real asset.
                excluded.append(glob.escape(str(path)))

    scan(directory)
    for path in sorted(excluded):
        yield "--exclude-file"
        yield path


def cargo_target_dir():
    # Cargo runs from ROOT even when the launcher was invoked elsewhere.
    return ROOT / (os.getenv("CARGO_TARGET_DIR") or os.getenv("CARGO_BUILD_TARGET_DIR") or "target")


def check_prepared(pack):
    """Validate packed data and source fingerprints without reading the IPA or SWFs."""
    try:
        registered = verify(pack, prepared=True)
        pack_inputs.verify(pack)
        return registered
    except (ValueError, KeyError, TypeError, AttributeError, OSError) as exc:
        raise SystemExit(
            f"Cannot reuse prepared pack: {exc}. Run python3 -B tools/build/prepare.py"
        ) from exc


def build(web=False, *, soft_update=False, prepared=False):
    pack = ROOT / "assets/pack"
    if prepared:
        registered = check_prepared(pack)
    else:
        pack = prepare(ROOT / "warzone.ipa", pack)
        if web:
            registered = verify(pack, prepared=True)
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
    audio_files = prepare_web_audio(pack, web_audio)
    run(emdir / "emcc", "-O2", "-c", ROOT / "web/bridge.c", "-o", obj, env=env)
    # Keep application-only linker inputs out of the compiler flags shared
    # by build-std, SDL and other dependencies. Changing the list of preloaded
    # textures should only relink the final game.
    flags = ["-Cpanic=abort"]
    link_args = [str(obj), "-O1", "-fno-exceptions"]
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
        "ASYNCIFY_ADD=['*lang_start*','*__rust_begin_short_backtrace*','*call_once*','*main*']",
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
    link_args.extend("-s" + setting for setting in settings)
    link_args.extend(
        [
            "--preload-file",
            str(pack).replace("@", "@@") + "@/assets",
            "--exclude-file",
            "*.pcm",
            "--preload-file",
            str(web_audio).replace("@", "@@") + "@/assets/assets",
        ]
    )
    link_args.extend(preload_args(pack, registered - set(replaced_web_textures(pack))))
    link_args.extend(preload_args(web_audio, audio_files))
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    # Rebuild std with this SDK's ABI and panic=abort; prebuilt std can pull in
    # legacy WASM exceptions, which Asyncify explicitly cannot instrument.
    run(
        "cargo",
        "+" + env.get("WARZONE_WEB_TOOLCHAIN", "nightly"),
        "rustc",
        "--package",
        "warzone-app-client",
        "-Zbuild-std=std,panic_abort",
        "--profile",
        "web",
        "--locked",
        "--target",
        "wasm32-unknown-emscripten",
        "--bin",
        "warzone-app-client",
        "--",
        "-Clinker=" + str(ROOT / "tools/build/asyncify_link.py"),
        *("-Clink-arg=" + arg for arg in link_args),
        env=env,
    )
    return publish(rebuild=True, soft_update=soft_update)


def publish(*, rebuild, soft_update=False):
    # Local servers can be running during a build. Never expose the raw JS
    # placeholders while FFmpeg is still preparing the loading screens.
    dist = ROOT / "web/dist"
    dist.mkdir(parents=True, exist_ok=True)
    if dist.is_symlink():
        raise ValueError(f"Expected a local distribution directory: {dist}")
    inherited = None if rebuild else inherited_runtime(dist)
    with tempfile.TemporaryDirectory(dir=dist.parent) as tmp:
        staged = Path(tmp)
        # A stray file from an old release would change the build ID and
        # become a mandatory download for every new service worker.
        if soft_update:
            shutil.copyfile(dist / "version.json", staged / "version.json")
        if (dist / BUNDLE).is_file() and not (dist / BUNDLE).is_symlink():
            (staged / BUNDLE).hardlink_to(dist / BUNDLE)
        if rebuild:
            copy_runtime(staged)
        else:
            for name in GAME_FILES:
                (staged / name).hardlink_to(dist / name)
        web_shell(staged, soft_update=soft_update)
        release = json.loads((staged / "version.json").read_bytes())
        if rebuild and release["scene"] != digest(ROOT / "assets/pack/scene.json"):
            raise ValueError("The scene changed during the web build. Rebuild the runtime")
        versions = verify_distribution(staged, (ROOT / "web/sw.js").read_text(), release)
        if inherited and any(versions[name] != old for name, old in inherited.items()):
            raise ValueError("The runtime changed during the shell update. Rebuild the runtime")
        # Preserve local files separately from the service worker's download list.
        for path in dist.iterdir():
            if path.is_symlink() or not path.is_file():
                raise ValueError(f"Unexpected distribution entry: {path}")
            target = staged / path.name
            if not target.exists() and path.name not in RETIRED_SHELL_FILES:
                target.hardlink_to(path)
        shutil.copymode(dist, staged)
        exchange_directories(staged, dist)
    return dist


def exchange_directories(staged, dist):
    """Linux renameat2 switches the complete release at one filesystem boundary."""
    libc = ctypes.CDLL(None, use_errno=True)
    if not hasattr(libc, "renameat2"):
        raise OSError("Atomic web publication requires Linux renameat2 with RENAME_EXCHANGE")
    rename = libc.renameat2
    rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    at_fdcwd, rename_exchange = -100, 2
    if rename(at_fdcwd, os.fsencode(staged), at_fdcwd, os.fsencode(dist), rename_exchange):
        error = ctypes.get_errno()
        raise OSError(error, f"Cannot atomically publish {dist}: {os.strerror(error)}")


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
    parser.add_argument(
        "--prepared", action="store_true", help="Reuse prepared assets without reading warzone.ipa"
    )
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
        check_prepared(ROOT / "assets/pack")
        print(publish(rebuild=False, soft_update=args.soft_update))
    else:
        print(build(args.web, soft_update=args.soft_update, prepared=args.prepared))
