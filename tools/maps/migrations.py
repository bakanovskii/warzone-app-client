"""Version 1 home map upgrades and explicit sources with unchanged geometry."""

import re
from copy import deepcopy

from compare_scenes import GRID, OFFSET
from home import fields


def coordinate(value, label):
    if type(value) is not int or not -OFFSET <= value < GRID - OFFSET:
        raise ValueError(f"{label}: invalid grid coordinate {value!r}")
    return value


def compile_migrations(doc, terrain, stacks):
    fields(doc, "schema migrations", "migrations.yml")
    if type(doc["schema"]) is not int or doc["schema"] != 1 or type(doc["migrations"]) is not dict:
        raise ValueError("Expected map migration schema 1 and a mapping of upgrades")
    protected = {uid for pair in stacks.values() for uid in pair}
    plans = {}
    for name, row in doc["migrations"].items():
        unchanged = isinstance(row, dict) and "unchanged_home" in row
        fields(
            row, "from_scene unchanged_home" if unchanged else "from_scene obstacles terrain", name
        )
        seed = row["from_scene"]
        if type(seed) is not str or not re.fullmatch("[0-9a-f]{64}", seed) or seed in plans:
            raise ValueError(f"{name}: invalid or duplicate source scene")
        if unchanged:
            fingerprint = row["unchanged_home"]
            if type(fingerprint) is not str or not re.fullmatch("[0-9a-f]{64}", fingerprint):
                raise ValueError(f"{name}: expected the previous home_sha256")
            plans[seed] = {"version": 1, "unchanged_home": fingerprint}
            continue
        if type(row["obstacles"]) is not list or type(row["terrain"]) is not list:
            raise ValueError(f"{name}: expected lists of map edits")
        moves = {}
        water = {}
        for move in row["obstacles"]:
            fields(move, "uid from_x from_y to_x to_y", name)
            uid = move["uid"]
            p = terrain.fixed.get(uid) if type(uid) is str else None
            if p is None or p.kind != "obstacles" or uid in protected or uid in moves:
                raise ValueError(f"{name}: unknown, protected or repeated obstacle {uid}")
            start = [coordinate(move[k], name) for k in ("from_x", "from_y")]
            end = [coordinate(move[k], name) for k in ("to_x", "to_y")]
            if start == end or end != [p.x, p.y]:
                raise ValueError(f"{name}: obstacle move disagrees with fixed.yml at {uid}")
            moves[uid] = {"start": start, "end": end}
        for change in row["terrain"]:
            fields(change, "x y becomes", name)
            x, y = (coordinate(change[k], name) for k in ("x", "y"))
            wet = terrain.water[x + OFFSET][y + OFFSET] == "1"
            if (x, y) in water or change["becomes"] != ("water" if wet else "land"):
                raise ValueError(f"{name}: repeated cell or mismatch with water.yml at {(x, y)}")
            water[x, y] = wet
        if not moves and not water:
            raise ValueError(f"{name}: empty map migration")
        plans[seed] = {
            "version": 1,
            "moves": dict(sorted(moves.items())),
            "water": [{"cell": list(cell), "wet": wet} for cell, wet in sorted(water.items())],
        }
    return dict(sorted(plans.items()))


def previous_geometry(sections, plan):
    """Undo just the declared geometry on a copy for comparison with the last release."""
    objects = deepcopy(sections["world.entities"])
    water = sections["world.water"].copy()
    for uid, move in plan["moves"].items():
        row = objects[uid]
        if row["kind"] != "obstacles" or [row["x"], row["y"]] != move["end"]:
            raise ValueError(f"Unexpected migration target for obstacle {uid}")
        x, y = move["start"]
        row.update(x=x, y=y)
        row["archived"].update(x=x + OFFSET, y=y + OFFSET)
    for change in plan["water"]:
        x, y = change["cell"]
        key = f"{x},{y}"
        if (key in water) != change["wet"]:
            raise ValueError(f"Unexpected migration target for cell {key}")
        if change["wet"]:
            del water[key]
        else:
            water[key] = True
    return {"world.entities": objects, "world.water": water}
