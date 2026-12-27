"""Compile the shared home layout without reading or rewriting the asset pack."""

import argparse
import re
import sys
from dataclasses import dataclass
from pathlib import Path

HERE = Path(__file__).resolve().parent
CONFIG = HERE.parents[1] / "config"
sys.path.insert(0, str(HERE.parent / "balance"))
from reader import read  # noqa: E402


def fields(row, keys, label):
    if type(row) is not dict or set(row) != set(keys.split()):
        raise ValueError(f"{label}: expected exactly {keys}")


@dataclass(frozen=True)
class Starter:
    kind: str
    type_id: int
    x: int
    y: int
    facing: str


def parse_home(doc):
    fields(doc, "schema camera buildings units stacked_obstacles", "home")
    if type(doc["schema"]) is not int or doc["schema"] != 1:
        raise ValueError("home: expected schema 1")
    camera = doc["camera"]
    fields(camera, "x y zoom", "camera")
    if any(type(camera[k]) is not int or abs(camera[k]) > 2**31 - 1 for k in ("x", "y")):
        raise ValueError("camera: expected integer world coordinates")
    if type(camera["zoom"]) not in (int, float) or not 0.12 <= camera["zoom"] <= 2:
        raise ValueError("camera: zoom out of range")

    used = set()
    cells = set()

    def uid(value):
        if type(value) is not str or not re.fullmatch("[0-9A-F]{20}", value) or value in used:
            raise ValueError(f"Unknown or repeated archive UID: {value!r}")
        used.add(value)
        return value

    def position(row, label):
        cell = (row["x"], row["y"])
        if any(type(v) is not int or not -16 <= v < 112 for v in cell) or cell in cells:
            raise ValueError(f"{label}: invalid or repeated map cell {cell}")
        cells.add(cell)
        return cell

    view = [float(camera[k]) for k in ("x", "y", "zoom")]
    placements = {}
    for group, source in (("buildings", "buildings.yml"), ("units", "combat.yml")):
        names = read(CONFIG / "balance" / "shared" / source)["ids"][group]
        if type(doc[group]) is not dict or not doc[group]:
            raise ValueError(f"{group}: expected named placements")
        for label, row in doc[group].items():
            fields(row, "uid type x y facing", label)
            ident = uid(row["uid"])
            x, y = position(row, label)
            kind, facing = row["type"], row["facing"]
            if type(kind) is not str or kind not in names or type(names[kind]) is not int:
                raise ValueError(f"{label}: unknown {group} type {kind!r}")
            if facing not in ("se", "sw", "ne", "nw"):
                raise ValueError(f"{label}: invalid facing {facing!r}")
            placements[ident] = Starter(group, names[kind], x, y, facing)
    stacks = {}
    if type(doc["stacked_obstacles"]) is not dict:
        raise ValueError("stacked_obstacles: expected named pairs")
    for label, row in doc["stacked_obstacles"].items():
        fields(row, "x y visible hidden", label)
        x, y = position(row, label)
        visible = uid(row["visible"])
        hidden = uid(row["hidden"])
        stacks[x, y] = (visible, hidden)
    return view, placements, stacks


def compile_home(doc):
    view, placements, stacks = parse_home(doc)
    lines = [f"pub(super) const CAMERA: [f64; 3] = {view};", "const INITIAL: &[Placement] = &["]
    for ident, p in placements.items():
        lines.append(
            f'    Placement {{ uid: "{ident}", type_id: {p.type_id}, '
            f"x: {p.x}, y: {p.y}, direction: crate::world::{p.facing.upper()} }},"
        )
    lines.extend(["];", "pub(super) const STACKED: &[Stack] = &["])
    for (x, y), (visible, hidden) in stacks.items():
        lines.append(f'    Stack {{ cell: [{x}, {y}], visible: "{visible}", hidden: "{hidden}" }},')
    return "\n".join([*lines, "];", ""])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    content = compile_home(read(CONFIG / "maps/home.yml"))
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
        (args.out / "home.rs").write_text(content, encoding="utf-8")
