"""Reproduce the original scene and rank icon slots without game configuration XML."""

import hashlib
import json
import re

from bindings import ROOT, fields, integer, read

# These are the exact inputs used by prepared packs that predate these files.
ORIGINAL_ATLASES = "fc2c9a0923045c927924fa9ad2980f91b1c29b455b765fa6a1fdc1244bf1bfcc"
ORIGINAL_TIMELINES = "3d478e5b3f314cd0afcca8072fb47c219743fbfe17bbc94b9a100f4a730deafa"
ORIGINAL_MISSION_UI = "76d9e1de8b74478a13e417af56d1805c0f45dda09dff7b78f1010577669c7623"
ORIGINAL_BACKGROUND = "599942574ea0d87e88bb75173fe95efc1be18c5992252583ef42ba55353ceb5a"
ORIGINAL_RANKS = "ed360b0aa638eac4d827a294bf2ca7b51010417a1625af9121a176985c409bf3"
ORIGINAL_SCENE = "d3de25714746c09734f5ea20d0aabf7dcff58eb0c453d15dc5ff8c7ca9853f50"


def fingerprint(data):
    # Preserve object order because it determines the serialized scene hash.
    raw = json.dumps(data, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(raw.encode()).hexdigest()


def rank_icons(root=ROOT):
    data = read(root / "rank_icons.yml")
    fields(data, "schema titles grades", "rank_icons.yml")
    integer(data["schema"], 1, 1, "rank_icons.yml schema")
    for group, count in (("titles", 19), ("grades", 5)):
        rows = data[group]
        if type(rows) is not list or len(rows) != count:
            raise ValueError(f"rank_icons.yml: expected {count} {group}")
        used = set()
        for slot, item in enumerate(rows, 1):
            fields(item, "slot symbol", f"{group} {slot}")
            integer(item["slot"], slot, slot, f"{group} slot")
            symbol = item["symbol"]
            if (
                type(symbol) is not str
                or not re.fullmatch("bc_gui_050_[a-zA-Z0-9_]+", symbol)
                or symbol in used
            ):
                raise ValueError(f"rank_icons.yml: invalid or duplicate {group} symbol {symbol!r}")
            used.add(symbol)
    return data


def rank_nodes(config, atlas):
    nodes = {}
    for group, prefix in (("titles", "pvp_rank_"), ("grades", "pvp_rank_grade_")):
        for item in config[group]:
            symbol = item["symbol"]
            node = atlas.get(symbol)
            if group == "grades" and isinstance(node, dict):
                node = node.get("bkg")
            if not isinstance(node, dict):
                raise ValueError(f"rank_icons.yml: missing atlas node for {symbol}")
            nodes[prefix + str(item["slot"])] = node
    return nodes


def legacy_scene(root=ROOT):
    data = read(root / "legacy_scene.yml")
    # The frozen PC overlay is part of the save seed. Even an otherwise valid
    # price or field order change must not silently produce a new identity.
    if fingerprint(data) != ORIGINAL_SCENE:
        raise ValueError(
            "Restore config/assets/legacy_scene.yml. Edit live rules in config/balance"
        )
    return data


def check_inputs(inputs, flash):
    if flash is not None:
        fallback = ORIGINAL_BACKGROUND if "template.yml" not in inputs else None
        if flash.get("backgrounds.yml", fallback) != fingerprint(backgrounds()):
            raise ValueError("Missing or stale config/assets/backgrounds.yml fingerprint")
    legacy = "scene_bindings.py" not in inputs
    if inputs.get("rank_icons.yml", ORIGINAL_RANKS if legacy else None) != fingerprint(
        rank_icons()
    ):
        raise ValueError("Missing or stale config/assets/rank_icons.yml fingerprint")
    if flash is not None and flash.get(
        "legacy_scene.yml", ORIGINAL_SCENE if legacy else None
    ) != fingerprint(legacy_scene()):
        raise ValueError("Missing or stale config/assets/legacy_scene.yml fingerprint")


def backgrounds(root=ROOT):
    data = read(root / "backgrounds.yml")
    fields(data, "schema atlas width height details", "backgrounds.yml")
    integer(data["schema"], 1, 1, "backgrounds schema")
    if not isinstance(data["atlas"], str) or not re.fullmatch(
        r"assets/[a-f0-9]{64}\.png", data["atlas"]
    ):
        raise ValueError("Invalid source atlas")
    for key in ("width", "height"):
        integer(data[key], 1, 4096, key)
    fields(
        data["details"],
        "grass_01_se grass_01_sw ground_01_se ground_01_sw flowers_01_se",
        "details",
    )
    regions = {"output": [], "source": []}
    for name, row in data["details"].items():
        keys = "output tutorial" if name == "flowers_01_se" else "source output tutorial"
        fields(row, keys, name)
        for side, occupied in regions.items():
            if side not in row:
                continue
            rect = row[side]
            fields(
                rect, "x y width height" + (" pivot_x pivot_y" if side == "source" else ""), name
            )
            for field in ("x", "y", "width", "height"):
                integer(rect[field], int(field in ("width", "height")), 4096, f"{name}.{field}")
            if side == "source":
                for axis in ("pivot_x", "pivot_y"):
                    integer(rect[axis], -4096, 4096, axis)
            x, y = rect["x"], rect["y"]
            r, b = x + rect["width"], y + rect["height"]
            if side == "output" and (r > data["width"] or b > data["height"]):
                raise ValueError(f"{name} outside output sheet")
            if any(
                x < right and left < r and y < bottom and top < b
                for left, top, right, bottom in occupied
            ):
                raise ValueError(f"Overlapping {side} regions for {name}")
            occupied.append((x, y, r, b))
        if not isinstance(row["tutorial"], list):
            raise ValueError(f"Invalid tutorial anchors for {name}")
        seen = set()
        for cell in row["tutorial"]:
            fields(cell, "x y", name)
            for k in ("x", "y"):
                integer(cell[k], 0, 127, k)
            anchor = (cell["x"], cell["y"])
            if anchor in seen:
                raise ValueError(f"Duplicate tutorial anchor for {name}")
            seen.add(anchor)
    return data
