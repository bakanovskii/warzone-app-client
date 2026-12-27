"""Compare two prepared scene files or pack directories without changing either."""

import argparse
import hashlib
import json
import math
import sys
from pathlib import Path

# These match the grid used by world placement and battle collisions.
GRID = 128
OFFSET = 16
MAX_BYTES = 32 * 1024 * 1024


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def _number(token):
    value = float(token)
    if not math.isfinite(value):
        raise ValueError(f"non-finite number {token}")
    return value


def _index(rows, key, label):
    if not isinstance(rows, list):
        raise ValueError(f"{label} must be a list")
    result = {}
    for row in rows:
        uid = row[key]
        if not isinstance(uid, str) or not uid or uid in result:
            raise ValueError(f"{label}: missing or duplicate {key} {uid!r}")
        result[uid] = row
    return result


def _integers(values, count, label):
    if (
        not isinstance(values, list)
        or len(values) != count
        or any(type(v) is not int for v in values)
    ):
        raise ValueError(f"{label}: expected {count} integers")
    return values


def _types(table, kind):
    if not isinstance(table, dict) or not table:
        raise ValueError("missing object definitions")
    projected = {}
    for key, row in table.items():
        if not key.isdecimal() or str(int(key)) != key:
            raise ValueError(f"invalid type ID {key!r}")
        dimensions = (row["width"], row["height"])
        if any(type(n) not in (int, float) or not 1 <= n <= 32 or int(n) != n for n in dimensions):
            raise ValueError(f"invalid footprint for type {key}")
        projected[key] = {
            "kind": row[kind],
            "width": int(dimensions[0]),
            "height": int(dimensions[1]),
        }
    return projected


def home_fingerprint(scene):
    """Canonical geometry shared with shared/src/world/migration.rs."""
    objects = {}
    for uid, row in _index(scene["entities"], "uid", "world.entities").items():
        values = [row[k] for k in ("type_id", "direction", "x", "y", "width", "height")]
        if any(type(n) not in (int, float) or int(n) != n for n in values):
            raise ValueError(f"Non-integral home geometry for {uid}")
        objects[uid] = [row["kind"], *map(int, values)]
    data = json.dumps(
        [scene["world"]["water"], objects],
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
    )
    return hashlib.sha256(data.encode()).hexdigest()


def _home(scene, sections, issues):
    world = scene["world"]
    water = world["water"]
    if (
        type(world["grid_size"]) is not int
        or world["grid_size"] != GRID
        or not isinstance(water, list)
        or len(water) != GRID
        or any(
            not isinstance(row, str) or len(row) != GRID or set(row) - {"0", "1"} for row in water
        )
    ):
        raise ValueError("invalid world.water or grid_size")
    sections["world"] = {
        "projection": scene["projection"],
        "visible_rect": world.get("visible_rect"),
        "expansion_fog": _integers(scene["expansions"]["fog"], 4, "expansions.fog"),
        "offset": scene.get("provenance", {}).get("archive_coordinate_offset", OFFSET),
    }
    plots = scene["progression"]["seed_preferences"]["expansionsMap"]
    if not isinstance(plots, dict):
        raise ValueError("invalid expansionsMap")
    sections["world.starting_plots"] = plots
    sections["world.water"] = {
        f"{x - OFFSET},{y - OFFSET}": True
        for x, row in enumerate(water)
        for y, value in enumerate(row)
        if value == "1"
    }
    catalog = sections["world.catalog"] = _types(world["catalog"], "kind")
    rotations = sections["world.flash_rotations"] = {
        str(n): True for n in world.get("flash_rotations", [])
    }
    for key in sorted(rotations.keys() - catalog.keys()):
        issues.append(f"world.flash_rotations: missing object type {key}")
    objects = sections["world.entities"] = {}
    for uid, row in _index(scene["entities"], "uid", "world.entities").items():
        obj = objects[uid] = {
            k: row[k]
            for k in ("type_id", "kind", "width", "height", "x", "y", "direction", "archived")
        }
        shape = {k: obj[k] for k in ("kind", "width", "height")}
        if catalog.get(str(obj["type_id"])) != shape:
            issues.append(
                f"world.entities/{uid}: no matching catalog footprint for {obj['type_id']}"
            )
        expected = {
            "uid": uid,
            "type": obj["type_id"],
            "direction": obj["direction"],
            "x": obj["x"] + OFFSET,
            "y": obj["y"] + OFFSET,
        }
        for key, value in expected.items():
            if obj["archived"].get(key) != value:
                issues.append(f"world.entities/{uid}: archived.{key} should be {value}")


def _blockers(mission, label):
    # map_data is already padded. Locked runs use local x and half-open y intervals.
    water, locked = {}, {}
    if not isinstance(mission["map_data"], list) or not isinstance(mission["locked"], list):
        raise ValueError(f"{label}: malformed map_data or locked rows")
    for tile in mission["map_data"]:
        x, y, kind = _integers(tile, 3, label + ".map_data")
        if kind == 7000:
            water[f"{x - OFFSET},{y - OFFSET}"] = True
    for x, row in enumerate(mission["locked"]):
        if row is None:
            continue
        if not isinstance(row, list) or len(row) % 2:
            raise ValueError(f"{label}.locked[{x}]: expected pairs")
        for i in range(0, len(row), 2):
            start, end = _integers(row[i : i + 2], 2, label + ".locked")
            if end < start or not -OFFSET <= start <= end <= GRID - OFFSET or x >= GRID - OFFSET:
                raise ValueError(f"{label}.locked[{x}]: invalid bounds")
            for y in range(start, end):
                locked[f"{x},{y}"] = True
    return water, locked


def _references(value, keys):
    if isinstance(value, dict):
        for key, child in value.items():
            if key in keys and child not in (None, "{ANY}"):
                yield key, str(child)
            yield from _references(child, keys)
    elif isinstance(value, list):
        for child in value:
            yield from _references(child, keys)


def _mission(key, mission, sections, issues):
    if not key or mission["mission"] != key or type(mission["mission_id"]) is not int:
        raise ValueError(f"{key}: invalid mission name or ID")
    name = "missions." + key
    sections["missions"][key] = {
        "id": mission["mission_id"],
        "fog": _integers(mission["fog"], 4, name + ".fog"),
        "fractions": mission["fractions"],
        "map_position": mission.get("map_position", [0, 0]),
        "map_marker": mission.get("map_marker", ""),
    }
    sections[name + ".water"], sections[name + ".locked"] = _blockers(mission, name)
    order = sections[name + ".order"] = {}
    definitions = sections["combat.defs"]
    uids = set()
    for kind in ("entities", "obstacles"):
        label = f"{name}.{kind}"
        rows = _index(mission[kind], "uid", label)
        order[kind] = list(rows)
        objects = sections[label] = {}
        for uid, row in rows.items():
            if uid in uids:
                raise ValueError(f"{name}: duplicate entity/obstacle UID {uid}")
            uids.add(uid)
            if str(row["id"]) not in definitions:
                issues.append(f"{label}/{uid}: unknown type {row['id']}")
            objects[uid] = {
                "id": row["id"],
                "x": row["x"],
                "y": row["y"],
                "d": row.get("d", "se"),
                "fraction": row.get("fraction", "neutral"),
            }
    zones = _index(mission["zones"], "name", name + ".zones")
    order["zones"] = list(zones)
    sections[name + ".zones"] = {
        key: {"x": z["x"], "y": z["y"], "w": z["w"], "h": z["h"], "type": z.get("type", 0)}
        for key, z in zones.items()
    }
    triggers = _index(mission["triggers"], "id", name + ".triggers")
    order["triggers"] = list(triggers)
    sections[name + ".triggers"] = triggers
    objectives = sections[name + ".objectives"] = {}
    # In the zombie mission, ShowEntityAction introduces targets absent from the initial army.
    for uid, trigger in triggers.items():
        if not isinstance(trigger["name"], str) or any(
            not isinstance(trigger[field], list) for field in ("actions", "events", "conditions")
        ):
            raise ValueError(f"{name}.triggers/{uid}: invalid trigger")
        for i, action in enumerate(trigger["actions"]):
            if action["name"] == "Complete_Objective":
                objectives[f"{uid}/{i}"] = action["data"]
            if (
                action["name"] in ("ShowEntityAction", "SpawnEntityAction")
                and "mEid" in action["data"]
            ):
                uids.add(action["data"]["mEid"])
    targets = {"mSceneId": uids, "mZoneId": zones, "mItemId": definitions}
    for uid, trigger in triggers.items():
        for key, target in _references(trigger, targets):
            if target not in targets[key]:
                issues.append(f"{name}.triggers/{uid}: unknown {key} {target}")


def project(scene):
    """Keep structural data only so both full scene trees never need to coexist."""
    if scene["format"] != "warzone-desktop-scene-v1":
        raise ValueError("unsupported scene format")
    sections, issues = {}, []
    _home(scene, sections, issues)
    combat = scene["combat"]
    sections["combat.defs"] = _types(combat["defs"], "group")
    sections["missions"] = {}
    for name, mission in combat["missions"].items():
        _mission(name, mission, sections, issues)
    ids = [row["id"] for row in sections["missions"].values()]
    if not ids or len(ids) != len(set(ids)):
        raise ValueError("missing or duplicate mission IDs")
    return sections, issues


def load(path, *, previous_seed=None, check_scene=None):
    if path.is_dir():
        path /= "scene.json"
    try:
        with path.open("rb") as source:
            data = source.read(MAX_BYTES + 1)
        if len(data) > MAX_BYTES:
            raise ValueError("scene exceeds the runtime limit of 32 MiB")
        digest = hashlib.sha256(data).hexdigest()
        scene = json.loads(
            data, object_pairs_hook=_object, parse_float=_number, parse_constant=_number
        )
        del data
        if check_scene is not None:
            check_scene(scene)
        sections, issues = project(scene)
        if previous_seed and previous_seed != digest:
            seeds = scene.get("provenance", {}).get("compatible_native_seeds", [])
            if not isinstance(seeds, list) or previous_seed not in seeds:
                issues.append("the installer does not accept the previous scene seed")
        counts = {
            "home objects": len(sections["world.entities"]),
            "home types": len(sections["world.catalog"]),
            "combat types": len(sections["combat.defs"]),
            "missions": len(sections["missions"]),
            "triggers": sum(len(m["triggers"]) for m in scene["combat"]["missions"].values()),
            "objectives": sum(len(v) for k, v in sections.items() if k.endswith(".objectives")),
        }
        return {
            "sha256": digest,
            "home_sha256": home_fingerprint(scene),
            "counts": counts,
            "issues": issues,
        }, sections
    except (
        ValueError,
        KeyError,
        TypeError,
        AttributeError,
        RecursionError,
        OverflowError,
    ) as error:
        raise ValueError(f"{path}: invalid scene data ({error})") from error


def same_json(before, after):
    # Saved triggers contain untyped JSON. A boolean and a number compare equal in Python.
    if type(before) is not type(after):
        return False
    if isinstance(before, dict):
        return before.keys() == after.keys() and all(
            same_json(v, after[k]) for k, v in before.items()
        )
    if isinstance(before, list):
        return len(before) == len(after) and all(
            same_json(a, b) for a, b in zip(before, after, strict=True)
        )
    return before == after


def _first_change(before, after, path=""):
    """Give one concrete field per changed record, including nested trigger actions."""
    if isinstance(before, dict) and isinstance(after, dict):
        for key in sorted(before.keys() | after.keys()):
            if key not in before or key not in after or not same_json(before[key], after[key]):
                return _first_change(
                    before.get(key, "<absent>"), after.get(key, "<absent>"), f"{path}.{key}"
                )
    if isinstance(before, list) and isinstance(after, list):
        for i, (left, right) in enumerate(zip(before, after, strict=False)):
            if not same_json(left, right):
                return _first_change(left, right, f"{path}[{i}]")
        return _first_change(len(before), len(after), f"{path}.length")
    return {"field": path.lstrip("."), "before": before, "after": after}


def differences(base, candidate, limit):
    result = {}
    for label in sorted(base.keys() | candidate.keys()):
        old, new = base.get(label, {}), candidate.get(label, {})
        changes = {}
        for kind, keys in (
            ("removed", old.keys() - new.keys()),
            ("added", new.keys() - old.keys()),
            ("changed", {k for k in old.keys() & new.keys() if not same_json(old[k], new[k])}),
        ):
            if keys:
                sample = sorted(keys)[:limit]
                examples = (
                    [{"key": k, **_first_change(old[k], new[k])} for k in sample]
                    if kind == "changed"
                    else sample
                )
                changes[kind] = {"count": len(keys), "examples": examples}
        if changes:
            result[label] = changes
    return result


def compare(base, candidate, limit=4):
    baseline, old = load(base)
    proposed, new = load(candidate)
    return {
        "base": baseline,
        "candidate": proposed,
        "same_seed": baseline["sha256"] == proposed["sha256"],
        "map_changes": differences(old, new, limit),
    }


def display(report):
    for role in ("base", "candidate"):
        info = report[role]
        print(f"{role}  {info['sha256']}")
        print(f"  home_sha256  {info['home_sha256']}")
        print("  " + ", ".join(f"{n} {k}" for k, n in info["counts"].items()))
        for issue in info["issues"]:
            print(f"  ERROR  {issue}")
    if not report["same_seed"]:
        print("Different scene SHA-256. Review save migration before replacing the pack.")
    if not report["map_changes"]:
        print("No changes in the compared map fields.")
    for section, changes in report["map_changes"].items():
        for kind, details in changes.items():
            examples = json.dumps(details["examples"], ensure_ascii=False)
            print(f"{section}  {kind} {details['count']}  {examples}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--json", action="store_true", help="emit a JSON report to stdout")
    parser.add_argument("--limit", type=int, default=4, help="sample size per group of changes")
    args = parser.parse_args(argv)
    if args.limit < 0:
        parser.error("--limit must be nonnegative")
    try:
        report = compare(args.base, args.candidate, args.limit)
    except (ValueError, OSError) as error:
        print(f"Cannot compare scenes: {error}", file=sys.stderr)
        return 2
    if args.json:
        print(json.dumps(report, sort_keys=True, ensure_ascii=False, indent=2))
    else:
        display(report)
    if report["base"]["issues"] or report["candidate"]["issues"]:
        return 2
    return int(not report["same_seed"] or bool(report["map_changes"]))


if __name__ == "__main__":
    sys.exit(main())
