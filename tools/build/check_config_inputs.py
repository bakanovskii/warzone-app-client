"""Exercise the actual Cargo build scripts without compiling SDL or the game."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SHARED = {"shared", "shared_ui"}
INTERACTIVE = {"client", "shared_ui"}
SCOPES = SHARED | {"client", "server"}


def fixture(root):
    shutil.copytree(ROOT / "config", root / "config")
    for folder in ("balance", "maps", "locales", "identity"):
        shutil.copytree(
            ROOT / "tools" / folder,
            root / "tools" / folder,
            ignore=shutil.ignore_patterns("__pycache__"),
        )
    for name in (
        "pc-cache.toml",
        "tools/assets/bindings.py",
        "tools/build/compatibility.py",
        *(path.relative_to(ROOT) for path in (ROOT / "tools/build").glob("*.rs")),
    ):
        dest = root / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / name, dest)
    # Watch the real font files without copying or editing the prepared pack.
    (root / "assets").mkdir()
    (root / "assets/pack-inputs").symlink_to(ROOT / "assets/pack-inputs", target_is_directory=True)
    (root / "Cargo.toml").write_text(
        f'[workspace]\nresolver = "3"\nmembers = {json.dumps(sorted(SCOPES))}\n'
    )
    # Independent probe packages make both feature selections observable in
    # one Cargo invocation, without unifying the API and client dependencies.
    for scope in sorted(SCOPES):
        package = root / scope
        (package / "src").mkdir(parents=True)
        default = '["ui"]' if scope == "shared_ui" else "[]"
        (package / "Cargo.toml").write_text(
            f'[package]\nname = "{scope}"\nversion = "0.1.0"\nedition = "2024"\n'
            f"[features]\nui = []\ndefault = {default}\n"
        )
        source = "shared" if scope == "shared_ui" else scope
        shutil.copyfile(ROOT / source / "build.rs", package / "build.rs")
        (package / "src/lib.rs").write_text("")


def check_ui(root, name, script, override):
    local = root / "assets/ok-hud"
    hud = override or local
    expected = {}
    flags = set()
    if name in INTERACTIVE:
        expected["WARZONE_BUILD_INPUTS"] = str(root / "assets/pack-inputs")
        if hud.is_dir():
            flags.add("ok_hud_preview")
            if (local / "gift").is_dir():
                flags.add("new_year_art")
            placement = hud.resolve() / "deployment"
            if not placement.is_dir():
                placement = local / "deployment"
            expected["WARZONE_HUD_PREVIEW"] = str(hud.resolve())
            expected["WARZONE_PLACEMENT_ART"] = str(placement)
    observed_flags = set(script["cfgs"]) & {"ok_hud_preview", "new_year_art"}
    keys = {"WARZONE_BUILD_INPUTS", "WARZONE_HUD_PREVIEW", "WARZONE_PLACEMENT_ART"}
    observed = {key: value for key, value in script["env"] if key in keys}
    if observed != expected or observed_flags != flags:
        raise ValueError(f"{name}: expected {expected} {flags}, got {observed} {observed_flags}")


def check(root, changed, expected, *, override=None, step="baseline"):
    if changed:
        # Change the timestamp without changing any rules, including JSON inputs.
        with (root / changed).open("a") as source:
            source.write("\n")
    env = {**os.environ, "CARGO_TARGET_DIR": str(root / "target"), "PYTHON": sys.executable}
    env.pop("WARZONE_HUD_PREVIEW", None)
    if override is not None:
        env["WARZONE_HUD_PREVIEW"] = str(override)
    output = subprocess.check_output(
        ["cargo", "check", "--workspace", "--offline", "--jobs=1", "--message-format=json"],
        cwd=root,
        env=env,
        text=True,
    )
    scripts = {}
    artifacts = {}
    sdl_packages = set()
    for line in output.splitlines():
        event = json.loads(line)
        if event["reason"] == "build-script-executed":
            scripts[event["package_id"]] = event
        elif event["reason"] == "compiler-artifact" and event["target"]["kind"] == ["lib"]:
            name = event["target"]["name"]
            artifacts[name] = event["fresh"]
            script = scripts[event["package_id"]]
            check_ui(root, name, script, override)
            # Linux runtime installations may lack the SDL development symlink.
            # Both interactive test targets need to resolve the same library.
            paths = [Path(p.removeprefix("native=")) for p in script["linked_paths"]]
            if any((path / "libSDL2.so").is_file() for path in paths):
                sdl_packages.add(name)
    if sdl_packages and sdl_packages != INTERACTIVE:
        raise ValueError(f"Inconsistent SDL linker paths for {sdl_packages}")
    dirty = {name for name, fresh in artifacts.items() if not fresh}
    if artifacts.keys() != SCOPES or dirty != expected:
        raise ValueError(f"{changed or step}: expected {expected} to rebuild, got {artifacts}")


def check_hud(root):
    def transition(step, override=None):
        check(root, None, INTERACTIVE, override=override, step=step)
        check(root, None, set(), override=override, step=f"{step} (warm)")

    hud = root / "assets/ok-hud"
    (hud / "deployment").mkdir(parents=True)
    transition("install local HUD")
    (hud / "gift").mkdir()
    transition("install optional gift")
    (hud / "gift").rmdir()
    transition("remove optional gift")
    (hud / "deployment").rmdir()
    hud.rmdir()
    transition("remove local HUD")
    (hud / "deployment").mkdir(parents=True)
    transition("reinstall local HUD")
    external = root / "external HUD"
    external.mkdir()
    transition("use legacy override with local deployment", external)
    (external / "deployment").mkdir()
    transition("install external deployment", external)
    (hud / "deployment").rmdir()
    hud.rmdir()
    transition("remove local HUD while override is active", external)
    transition("clear override with no local HUD")
    hud.symlink_to(external, target_is_directory=True)
    transition("link external HUD to local path")
    hud.unlink()
    transition("remove link while original export still exists")


def main():
    if not (ROOT / "assets/pack-inputs").is_dir():
        raise SystemExit("Prepare the game assets before running this check")
    with tempfile.TemporaryDirectory(prefix="wz-config-") as directory:
        root = Path(directory)
        fixture(root)
        check(root, None, SCOPES)
        check(root, None, set())
        check(root, "tools/balance/test_balance.py", set())
        check(root, "config/maps/README.md", set())
        check(root, "config/events/public/winter_map.yml", set())
        check(root, "config/events/manifest.yml", set())
        check(root, "config/events/new_year_2027.yml", {"server"})
        # Terrain is baked into scene.json by the preparer. Reusing an
        # incompatible pack is rejected before Cargo or during release review.
        check(root, "config/maps/water.yml", set())
        check(root, "config/maps/fixed.yml", set())
        check(root, "config/maps/migrations.yml", set())
        check(root, "tools/maps/home_map.py", set())
        check(root, "tools/maps/migrations.py", set())
        check(root, "tools/maps/compare_scenes.py", set())
        check(root, "config/locales/en/web.yml", set())
        check(root, "config/locales/ru/telegram.yml", {"server"})
        check(root, "config/locales/en/api.yml", {"server"})
        check(root, "config/locales/ru/game/units.yml", SHARED | {"client"})
        check(root, "config/locales/zh/game/native.yml", SHARED | {"client"})
        check(root, "config/assets/fonts.yml", {"shared_ui"})
        # The Rust motion table depends on the attack clips. Region and terrain
        # changes invalidate prepared media separately, without compiling Rust.
        check(root, "tools/maps/scene_source.py", SHARED)
        for part in ("definitions", "animations", "shared"):
            check(root, f"config/scene/snapshot/{part}.json", SHARED)
        check(root, "config/scene/snapshot/world.json", set())
        check(root, "config/assets/atlases/units_attack.json", set())
        check(root, "config/assets/timelines/units_attack.json", set())
        check(root, "config/assets/layouts/mission_markers.yml", set())
        check(root, "config/assets/layouts/loading.yml", set())
        check(root, "config/assets/backgrounds.yml", set())
        check(root, "config/maps/home.yml", SHARED)
        check(root, "tools/maps/guides.py", SHARED)
        check(root, "tools/build/compatibility.py", SHARED)
        check(root, "config/identity/server/bots.yml", {"server"})
        check(root, "config/identity/public/telegram.yml", SHARED)
        check(root, "tools/identity/telegram_links.py", SHARED)
        check(root, "tools/balance/reader.py", SCOPES)
        check_hud(root)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    main()
