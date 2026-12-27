"""Validate visual bindings and compile the client-only animation and font settings."""

import argparse
import hashlib
import json
import re
import sys
import tomllib
from functools import cache
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parents[1]
ROOT = PROJECT / "config/assets"
sys.path.insert(0, str(HERE.parent / "balance"))
from reader import read  # noqa: E402

sys.path.insert(0, str(HERE.parent / "maps"))
import scene_source  # noqa: E402

FLASH = PROJECT / "pc-cache.toml"
DIRECTIONS = ("se", "sw", "ne", "nw", "n", "s", "e", "w")


def fields(row, names, context):
    if not isinstance(row, dict) or set(row) != set(names.split()):
        raise ValueError(f"{context}: expected fields {names}")


def integer(value, low, high, context):
    if type(value) is not int or not low <= value <= high:
        raise ValueError(f"{context}: expected an integer in {low}..{high}")


def fonts(root=ROOT):
    data = read(root / "fonts.yml")
    fields(data, "schema shared client web", "fonts.yml")
    integer(data["schema"], 1, 1, "fonts.yml schema")
    # These role names are part of the client and CSS contracts.
    fields(data["shared"], "candara candara_bold candara_bold_italic domino", "shared fonts")
    fields(data["client"], "candara_italic pt_bold pt_italic", "client fonts")
    fields(data["web"], "franklin cafeta", "web fonts")
    for group in ("shared", "client", "web"):
        for role, name in data[group].items():
            if not isinstance(name, str) or not re.fullmatch(r"[a-zA-Z0-9_ -]+\.(ttf|TTF)", name):
                raise ValueError(f"{role}: expected a plain IPA font filename")
    return data


def web_fonts(root=ROOT):
    data = fonts(root)
    return {
        role.replace("_", "-") + ".ttf": name
        for role, name in (data["shared"] | data["web"]).items()
    }


def portrait_binding(name, row):
    if isinstance(row, dict) and "squad" in row:
        fields(row, "model extra_palette squad", name)
        if not isinstance(row["squad"], list) or not 1 <= len(row["squad"]) <= 8:
            raise ValueError(f"{name}: expected one to eight portrait layers")
        for slot in row["squad"]:
            fields(slot, "facing x y height", name)
            if slot["facing"] not in DIRECTIONS:
                raise ValueError(f"{name}: invalid facing")
            integer(slot["x"], 0, 223, name)
            integer(slot["y"], 0, 223, name)
            integer(slot["height"], 1, 224 - slot["y"], name)
    else:
        fields(row, "model extra_palette inventory shop", name)
        if row["inventory"] not in DIRECTIONS or row["shop"] not in DIRECTIONS:
            raise ValueError(f"{name}: invalid facing")
    if row["extra_palette"] not in ("black", "yellow"):
        raise ValueError(f"{name}: invalid palette")
    if not isinstance(row["model"], str) or not re.fullmatch(r"bs_units_[a-z0-9_]+", row["model"]):
        raise ValueError(f"{name}: invalid model")


@cache
def attack_catalog():
    """Only keep the model names and animation lengths from the scene blueprint."""
    shared = scene_source.fragment("shared")

    def unpack(ref):
        return scene_source.resolve(ref, shared)

    combat = scene_source.fragment("definitions") | scene_source.fragment("animations")
    models = {
        unpack(d)["model"] for d in unpack(combat["defs"]).values() if unpack(d)["group"] == "units"
    }
    clips = {}
    for key, tracks in unpack(combat["animations"]).items():
        if key.endswith("/attack"):
            # Ignore short static layers such as a building's shadow.
            clips[key] = max((len(unpack(unpack(t)["frames"])) for t in unpack(tracks)), default=0)
    # The cannon and supplemental palettes are imported after the blueprint.
    # Rust validates their actual timelines when it loads the complete pack.
    cannon = tomllib.loads(FLASH.read_text())["cannon"]["id"]
    return models, clips, cannon


def validate_muzzles(data):
    models, clips, cannon = attack_catalog()
    for key in ("unit_muzzles", "building_muzzles"):
        for name, row in data[key].items():
            fields(row, "frames_before_flash", str(name))
            before = row["frames_before_flash"]
            integer(before, 0, 255, str(name))
            if key == "unit_muzzles":
                prefix = name
                if not any(model.startswith(prefix) for model in models):
                    raise ValueError(f"{prefix}: unknown unit model prefix")
            else:
                prefix = f"building/{name}/"
            matches = [clip for clip in clips if clip.startswith(prefix)]
            if not matches and name != cannon:
                raise ValueError(f"{name}: no attack clips")
            for clip in matches:
                if before >= clips[clip]:
                    raise ValueError(f"{clip}: frames_before_flash must be below {clips[clip]}")


def battle(root=ROOT):
    data = read(root / "battle.yml")
    fields(
        data,
        "schema unit_offset_y run_speed tiles_per_second unit_muzzles building_muzzles portraits zombie_icon",
        "battle.yml",
    )
    integer(data["schema"], 1, 1, "battle.yml schema")
    integer(data["unit_offset_y"], -4096, 4096, "unit_offset_y")
    for key in ("run_speed", "tiles_per_second"):
        if type(data[key]) not in (int, float) or not 0 < data[key] <= 16:
            raise ValueError(f"{key}: expected a positive playback rate up to 16")
    shared = root.parent / "balance/shared"
    units = read(shared / "combat.yml")["ids"]["units"]
    buildings = read(shared / "buildings.yml")["ids"]["buildings"]
    for key in ("unit_muzzles", "building_muzzles"):
        if not isinstance(data[key], dict):
            raise ValueError(f"{key}: expected a mapping")
    for prefix in data["unit_muzzles"]:
        if not re.fullmatch("bs_units_[0-9]+_", prefix):
            raise ValueError(f"{prefix}: expected a model family prefix")
    unknown = data["building_muzzles"].keys() - buildings.keys()
    if unknown:
        raise ValueError(f"Unknown buildings in battle.yml: {sorted(unknown)}")
    data["building_muzzles"] = {
        buildings[name]: row for name, row in data["building_muzzles"].items()
    }
    validate_muzzles(data)
    # The native thumbnail loader accepts only these three reward units.
    portraits = data["portraits"]
    fields(portraits, "skalov zombie fast_zombie", "portraits")
    for name, row in portraits.items():
        portrait_binding(name, row)
    if len({row["model"] for row in portraits.values()}) != len(portraits):
        raise ValueError("Duplicate portrait model")
    icon = data["zombie_icon"]
    fields(icon, "portrait x y size", "zombie_icon")
    for coord in ("x", "y"):
        integer(icon[coord], 0, 65535, "zombie_icon")
    integer(icon["size"], 1, 4096, "zombie_icon")
    if not isinstance(icon["portrait"], str) or icon["portrait"] not in portraits:
        raise ValueError("Unknown portrait in zombie_icon")
    icon["model"] = portraits[icon.pop("portrait")]["model"]
    data["portraits"] = {str(units[name]): row for name, row in portraits.items()}
    return data


def pack_digest(data):
    # Timing-only changes rebuild the client without forcing a Flash re-export.
    keys = ("schema", "unit_offset_y", "run_speed", "portraits", "zombie_icon")
    raw = json.dumps({key: data[key] for key in keys}, sort_keys=True)
    return hashlib.sha256(raw.encode()).hexdigest()


def rust_motion(data):
    speed = float(data["run_speed"])
    tiles = float(data["tiles_per_second"])
    lines = [f"const TILE_SECONDS: f64 = 1.0 / ({speed} * {tiles});"]
    for key, kind in (("unit_muzzles", "&str"), ("building_muzzles", "u32")):
        lines.append(f"const {key.upper()}: &[({kind}, usize)] = &[")
        for name, row in data[key].items():
            lines.append(f"    ({json.dumps(name)}, {row['frames_before_flash']}),")
        lines.append("];")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--motion-only", action="store_true")
    args = parser.parse_args()
    data = battle()
    if not args.motion_only:
        files = fonts()
    if args.out:
        for path in (
            Path(scene_source.__file__),
            *(scene_source.segment(name) for name in scene_source.MOTION),
            FLASH,
        ):
            print(f"cargo:rerun-if-changed={path}")
        args.out.mkdir(exist_ok=True, parents=True)
        (args.out / "asset_motion.rs").write_text(rust_motion(data), encoding="utf-8")
        if args.motion_only:
            return
        for role, name in (files["shared"] | files["client"]).items():
            path = PROJECT / "assets/pack-inputs" / name
            print(f"cargo:rerun-if-changed={path}")
            print(f"cargo:rustc-env=WARZONE_FONT_{role.upper()}={path}")


if __name__ == "__main__":
    main()
