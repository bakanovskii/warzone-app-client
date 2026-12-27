"""Compile checked-in animation frames against their named sprite atlases."""

import hashlib
import json
import re
from dataclasses import dataclass

import atlas_regions

ROOT = atlas_regions.ROOT.parent / "timelines"


@dataclass(frozen=True)
class Timeline:
    atlas: atlas_regions.Atlas
    source_sha256: str
    palette_sha256: str | None
    symbols: dict


def with_offset(clip, y):
    """Place the same source graph at a unit or building anchor."""
    return dict(clip, offset=[0, y])


def graph(symbol, regions):
    """Keep ordered frames and nested clips. A change reuses an earlier instance."""
    if not isinstance(symbol, dict) or set(symbol) != {"fps", "frames"}:
        raise ValueError("Expected fps and frames")
    fps = symbol["fps"]
    if type(fps) not in (int, float) or not 0 < fps <= 240:
        raise ValueError("Invalid animation rate")
    nodes = []
    active = set()

    def point(values):
        if any(type(n) not in (int, float) or not -50000 <= n <= 50000 for n in values):
            raise ValueError("Invalid animation coordinates")
        return [float(n) * 2 for n in values]

    def visit(row, depth):
        if depth > 24 or len(nodes) >= 12000:
            raise ValueError("Animation graph exceeds supported size")
        if not isinstance(row, list) or len(row) not in (4, 6):
            raise ValueError("Invalid animation node")
        kind, x, y, value, *pivot = row
        index = len(nodes)
        node = {"pos": point([x, y]), "kind": kind}
        nodes.append(node)
        if kind == "clip" and not pivot:
            if not isinstance(value, list) or not value:
                raise ValueError("Missing clip frames")
            active.add(index)
            frames = []
            for frame in value:
                if not isinstance(frame, list):
                    raise ValueError("Invalid animation frame")
                frames.append([visit(child, depth + 1) for child in frame])
            active.remove(index)
            node["frames"] = frames
        elif kind == "image" and type(value) is int:
            region = regions.get(str(value))
            if region is None:
                raise ValueError(f"Unknown atlas sprite ID {value}")
            px, py = point(pivot or [0, 0])
            node["sprite"] = {
                "src": [region[k] for k in ("x", "y", "width", "height")],
                "rect": [
                    px - region["frameX"],
                    py - region["frameY"],
                    region["width"],
                    region["height"],
                ],
            }
        elif kind == "change" and not pivot and type(value) is int:
            if not 0 <= value < index or value in active or nodes[value]["kind"] == "change":
                raise ValueError(f"Invalid animation target {value}")
            node["target"] = value
        else:
            raise ValueError(f"Invalid animation operation {kind!r}")
        return index

    visit(["clip", 0, 0, symbol["frames"]], 0)
    nodes[0]["pos"] = [0, 0]
    return {"fps": float(fps), "offset": [0, 0], "roots": [0], "nodes": nodes}


def _read(root, catalog, *, keep):
    if {p.stem for p in root.glob("*.json")} != set(atlas_regions.GROUPS):
        raise ValueError(f"Missing or unexpected timeline groups in {root}")
    exported = {}
    digest = hashlib.sha256()
    for group in atlas_regions.GROUPS:
        raw = (root / f"{group}.json").read_bytes()
        data = json.loads(raw, object_pairs_hook=atlas_regions.unique_fields)
        if (
            not isinstance(data, dict)
            or set(data) != {"schema", "timelines"}
            or type(data["schema"]) is not int
            or data["schema"] != 1
            or not isinstance(data["timelines"], list)
        ):
            raise ValueError(f"{group}: invalid timeline schema")
        for item in data["timelines"]:
            if not isinstance(item, dict) or atlas_regions.group_for(item.get("path")) != group:
                raise ValueError(f"{group}: misplaced timeline")
            key = atlas_regions.PREFIX + item["path"]
            if key not in catalog or key in exported:
                raise ValueError(f"Unknown or duplicate timeline {key}")
            atlas = catalog[key]
            checksums = ["source_sha256"]
            if atlas.palette_xml_sha256:
                checksums.append("palette_sha256")
            if set(item) != {"path", "symbols", *checksums} or any(
                not isinstance(item[k], str) or not re.fullmatch("[0-9a-f]{64}", item[k])
                for k in checksums
            ):
                raise ValueError(f"{key}: invalid timeline source checksums")
            if not isinstance(item["symbols"], dict) or not item["symbols"]:
                raise ValueError(f"{key}: no animation symbols")
            compiled = {}
            for name, symbol in item["symbols"].items():
                if not name or len(name) > 256:
                    raise ValueError(f"{key}: invalid animation symbol")
                try:
                    clip = graph(symbol, atlas.regions)
                except ValueError as exc:
                    raise ValueError(f"{key}/{name}: {exc}") from exc
                if keep:
                    compiled[name] = clip
            exported[key] = Timeline(
                atlas, item["source_sha256"], item.get("palette_sha256"), compiled
            )
        digest.update(group.encode() + b"\0" + hashlib.sha256(raw).digest())
    if missing := catalog.keys() - exported.keys():
        raise ValueError(f"Missing animation timeline for {min(missing)}")
    return exported, digest.hexdigest()


def load(root=ROOT, catalog=None):
    return _read(root, catalog if catalog is not None else atlas_regions.load(), keep=True)


def fingerprint(root=ROOT):
    return _read(root, atlas_regions.load(), keep=False)[1]
