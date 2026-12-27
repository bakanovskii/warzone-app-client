"""Reconstruct the stable scene from reviewed data, without reading a source application."""

import hashlib
import json

import scene_source
from compare_scenes import GRID, OFFSET, project
from home import CONFIG, fields, read

LAYOUT = scene_source.TEMPLATE


def lookup(table, name):
    if not isinstance(name, str):
        raise ValueError(f"Expected a named scene reference, got {name!r}")
    value = table
    for part in name.split("."):
        if not isinstance(value, dict) or part not in value:
            raise ValueError(f"Unknown scene reference {name}")
        value = value[part]
    if type(value) not in (str, int):
        raise ValueError(f"Incomplete scene reference {name}")
    return value


def reference_tables(config):
    balance = config / "balance/shared"
    types = {}
    land = read(balance / "land.yml")["ids"]
    types.update(land["obstacles"])
    for file, group in (
        ("buildings", "buildings"),
        ("combat", "units"),
        ("shop", "decor"),
    ):
        ids = read(balance / f"{file}.yml")["ids"]
        if types.keys() & ids[group].keys():
            raise ValueError(f"Ambiguous {group} aliases")
        types.update(ids[group])
    missions = read(balance / "ids.yml")["missions"]
    codes = read(balance / "missions.yml")["ids"]["missions"]
    if (
        len(set(types.values())) != len(types)
        or len(missions) != len(codes)
        or set(missions.values()) != codes.keys()
    ):
        raise ValueError("Check scene IDs and mission aliases")
    return types, land["plots"], {v: (k, codes[v]) for k, v in missions.items()}


def geometry(config, types, plots):
    data = read(config / "maps/geometry.yml")
    fields(data, "schema projection grid_size fog footprints", "geometry")
    if type(data["schema"]) is not int or data["schema"] != 1 or data["grid_size"] != GRID:
        raise ValueError("Unexpected geometry schema or grid size")
    projection = data["projection"]
    fields(projection, "half_width half_height offset_x offset_y", "projection")
    if (
        any(type(n) is not int for n in projection.values())
        or min(projection["half_width"], projection["half_height"]) <= 0
    ):
        raise ValueError("Invalid tile projection")
    # The archived scene lists every plot in numeric order. Purchase rules
    # can change independently of the scene and its save identity.
    if not plots or any(type(i) is not int or not 1 <= i <= 32768 for i in plots.values()):
        raise ValueError("Invalid plot ID")
    if len(set(plots.values())) != len(plots):
        raise ValueError("Duplicate plot ID")
    data["plots"] = sorted(plots.values())
    for name, dims in data["footprints"].items():
        lookup(types, name)
        fields(dims, "width height", name)
        if not all(type(n) is int and 1 <= n <= 32 for n in dims.values()):
            raise ValueError(f"Invalid footprint for {name}")
    return data


def terrain(runs, name):
    tiles = []
    occupied = set()
    if not isinstance(runs, list):
        raise ValueError(f"{name}: expected terrain runs")
    for run in runs:
        fields(run, "x y tile length", name)
        x, y, tile, length = (run[k] for k in ("x", "y", "tile", "length"))
        if not all(type(n) is int for n in run.values()) or not (
            0 <= x < GRID and 0 <= y < y + length <= GRID and tile > 0
        ):
            raise ValueError(f"{name}: invalid terrain run {run}")
        for n in range(y, y + length):
            if (x, n) in occupied:
                raise ValueError(f"{name}: overlapping terrain at {x},{n}")
            occupied.add((x, n))
            tiles.append([x, n, tile])
    return tiles


def locked_columns(rectangles, fog, name):
    """Encode inclusive map rectangles as the battle engine's half-open Y runs."""
    if not isinstance(rectangles, list):
        raise ValueError(f"{name}.locked: expected a list of rectangles")
    if not isinstance(fog, list) or len(fog) != 4 or any(type(n) is not int for n in fog):
        raise ValueError(f"{name}.fog: expected four integers")
    fx, fy, width, height = fog
    columns = {}
    for i, rect in enumerate(rectangles):
        label = f"{name}.locked[{i}]"
        fields(rect, "x_from x_to y_from y_to", label)
        if any(type(n) is not int for n in rect.values()):
            raise ValueError(f"{label}: expected integer cells")
        x0, x1 = rect["x_from"], rect["x_to"]
        y0, y1 = rect["y_from"], rect["y_to"]
        # Column indices start at zero. Only fog and terrain have archive padding.
        if not (
            0 <= x0 <= x1 < GRID - OFFSET
            and -OFFSET <= y0 <= y1 < GRID - OFFSET
            and fx <= x0 + OFFSET <= x1 + OFFSET < fx + width
            and fy <= y0 + OFFSET <= y1 + OFFSET < fy + height
        ):
            raise ValueError(f"{label}: reversed bounds or cells outside the mission")
        for x in range(x0, x1 + 1):
            columns.setdefault(x, []).append((y0, y1 + 1))

    # Gaps were serialized as null. Preserve them and the order of the runs
    # even if the source rectangles are reordered or divided into adjacent parts.
    result = [None] * (max(columns, default=-1) + 1)
    for x, intervals in columns.items():
        runs = []
        for start, end in sorted(intervals):
            if runs and start < runs[-1]:
                raise ValueError(f"{name}.locked: overlapping rectangles at ({x}, {start})")
            if runs and start == runs[-1]:
                runs[-1] = end
            else:
                runs.extend((start, end))
        result[x] = runs
    return result


def actors(rows, types, *, obstacles):
    result = []
    if not isinstance(rows, list):
        raise ValueError("Expected a sequence of mission objects")
    for row in rows:
        keys = "type uid x y" if obstacles else "type uid x y facing faction"
        fields(row, keys, "mission object")
        if not all(type(row[k]) in (int, float) and -16 <= row[k] < GRID - 16 for k in ("x", "y")):
            raise ValueError(f"Invalid cell for {row['uid']}")
        if not obstacles and not all(type(row[k]) is int for k in ("x", "y")):
            raise ValueError(f"Expected whole cells for {row['uid']}")
        obj = dict(uid=row["uid"], id=lookup(types, row["type"]), x=row["x"], y=row["y"])
        if not obstacles:
            if row["facing"] not in ("e", "se", "s", "sw", "w", "nw", "n", "ne"):
                raise ValueError(f"Unknown direction on {obj['uid']}")
            obj.update(d=row["facing"], fraction=row["faction"])
        result.append(obj)
    return result


def script(value, bindings, legacy, types):
    if isinstance(value, list):
        return [script(v, bindings, legacy, types) for v in value]
    if isinstance(value, dict):
        if set(value) == {"text_key"}:
            return lookup(bindings, value["text_key"])
        if set(value) == {"source_text"}:
            return lookup(legacy, value["source_text"])
        return {
            k: lookup(types, v)
            if k == "mItemId" and v != "{ANY}"
            else script(v, bindings, legacy, types)
            for k, v in value.items()
        }
    return value


def validate_script(name, rows):
    # A typo in the original event stream could silently skip a goal in battle.
    supported = {
        "actions": {
            "MessageBoxAction",
            "SetTargetForIA",
            "Complete_Objective",
            "MoveCameraAction",
            "ShowEntityAction",
            "SpawnEntityAction",
            "CloseMissionAction",
            "TutorialScenario",
            "ActiveTriggerAction",
        },
        "events": {
            "DestroyEntity",
            "UnitEnterOrLeaveZone",
            "DestroyAllEntity",
            "EndPlaceUnits",
            "BeginPlaceUnits",
            "EndBattle",
            "BattleInitialize",
        },
        "conditions": set(),
    }
    if not isinstance(rows, list):
        raise ValueError(f"{name}: expected trigger list")
    for row in rows:
        fields(row, "id name actions events conditions", name)
        for group, names in supported.items():
            if not isinstance(row[group], list):
                raise ValueError(f"{name}: expected a list of {group}")
            for item in row[group]:
                fields(item, "name data", name)
                if not isinstance(item["name"], str) or item["name"] not in names:
                    raise ValueError(f"{name}: unsupported {group} entry {item['name']!r}")


def campaign(config, order, types, missions, legacy):
    root = config / "maps/missions"
    baseline = read(config / "scene/legacy/campaign.yml")
    bindings = read(config / "locales/bindings.yml")
    if (
        len(order) != len(missions)
        or set(order) != missions.keys()
        or baseline.keys() != missions.keys()
        or {p.stem for p in root.glob("*.yml")} != missions.keys()
    ):
        raise ValueError("Mission files must match the approved campaign")
    results = {}
    for alias in order:
        name, code = missions[alias]
        data = read(root / f"{alias}.yml")
        fields(
            data,
            "schema map_position map_marker fog factions locked zones triggers entities obstacles terrain",
            alias,
        )
        if type(data["schema"]) is not int or data["schema"] != 1:
            raise ValueError(f"{alias}: invalid mission schema")
        validate_script(alias, data["triggers"])
        old = script(baseline[alias], bindings, legacy, types)
        fields(old, "title parent min_descent unlock_price awards no_bonuses", alias)
        # Preserve the fields and order of the scene used by existing saves.
        results[name] = dict(
            mission=name,
            mission_id=code,
            title=old["title"],
            entities=actors(data["entities"], types, obstacles=False),
            obstacles=actors(data["obstacles"], types, obstacles=True),
            zones=data["zones"],
            triggers=script(data["triggers"], bindings, legacy, types),
            fractions=data["factions"],
            locked=locked_columns(data["locked"], data["fog"], alias),
            fog=data["fog"],
            map_data=terrain(data["terrain"], alias),
            parent=old["parent"],
            min_descent=old["min_descent"],
            map_position=data["map_position"],
            map_marker=data["map_marker"],
            unlock_price=old["unlock_price"],
            awards=old["awards"],
            no_bonuses=old["no_bonuses"],
        )
    return results


def load(layout=LAYOUT, config=CONFIG):
    """Expand authored maps and the deduplicated visual graph in the original field order."""
    doc = scene_source.load(layout)
    types, plots, missions = reference_tables(config)
    geo = geometry(config, types, plots)
    legacy = {key: read(config / f"scene/legacy/{key}.yml") for key in ("ru", "en", "zh")}
    decoded = {}
    visiting = set()

    def expand(v):
        if isinstance(v, list):
            return [expand(i) for i in v]
        if not isinstance(v, dict):
            return v
        if len(v) == 1:
            key, value = next(iter(v.items()))
            if key == "$shared":
                node = scene_source.resolve(v, doc["shared"])
                if value in visiting:
                    raise ValueError(f"Cycle in scene reference {value}")
                if value not in decoded:
                    visiting.add(value)
                    decoded[value] = expand(node)
                    visiting.remove(value)
                return decoded[value]
            if key == "$legacy":
                return lookup(legacy, value)
            if key == "$missions":
                return campaign(config, value, types, missions, legacy)
            if key == "$geometry":
                return geo[value]
            if key == "$footprint":
                name, axis, group = value
                size = lookup(geo["footprints"], f"{name}.{axis}")
                return float(size) if group == "world" else size
            if key.startswith("$"):
                raise ValueError(f"Unknown scene reference {key}")
        return {k: expand(item) for k, item in v.items()}

    scene = expand(doc["root"])
    if len(decoded) != len(doc["shared"]):
        raise ValueError("Unused entries in the shared scene table")
    if {types[name] for name in geo["footprints"]} != {int(k) for k in scene["world"]["catalog"]}:
        raise ValueError("Footprint catalog differs from scene types")
    _, issues = project(scene)
    if issues:
        raise ValueError(f"Invalid source map: {issues[:3]}")
    return scene


def digest(scene):
    data = json.dumps(scene, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()
    return hashlib.sha256(data).hexdigest()


def verify_map(authored, prepared):
    # Flash can add definitions and sprites. Existing mission logic and dimensions
    # are part of the save contract and must come from the reviewed inputs.
    for domain, key in (
        ("world", "grid_size"),
        ("expansions", "available"),
        ("expansions", "fog"),
        ("combat", "missions"),
    ):
        if authored[domain][key] != prepared[domain][key]:
            raise ValueError(f"Stale {domain}.{key} in pack. Rebuild the scene")
    if authored["projection"] != prepared["projection"]:
        raise ValueError("Stale projection in pack. Rebuild the scene")
    for section, group in (("world", "catalog"), ("combat", "defs")):
        for key, row in authored[section][group].items():
            live = prepared[section][group].get(key)
            if live is None or any(row[k] != live.get(k) for k in ("width", "height")):
                raise ValueError(f"Stale {section} footprint for {key}")


def compatible(inputs, current):
    """Allow an old prepared pack only with the exact scene that generated it."""
    if "template.yml" in inputs:
        return (
            inputs["template.yml"] == current["template.yml"]
            and inputs.get("scene_source") == current["scene_source"]
        )
    original = read(CONFIG / "scene/legacy/source.yml")
    if inputs.get("layout.json") == original["assembled_layout"]:
        return inputs.get("scene_source") == current["scene_source"]
    return (
        "scene_source" not in inputs
        and inputs.get("layout.json") == original["layout"]
        and current["scene_source"] == original["resolved"]
    )


if __name__ == "__main__":
    scene = load()
    print("Source scene", digest(scene))
