"""Check map and tutorial positions retained by saved profiles across releases."""

import hashlib
import json

from compare_scenes import load
from migrations import previous_geometry


def tutorial_targets(guides):
    # Saved raids store an index. A new valid target at that index can still
    # invalidate a pending movement, selection or camera request.
    return {
        "guides.tutorial": [
            [
                step["iD"],
                step.get("placeX", 0),
                step.get("placeY", 0),
                step.get("unitID", ""),
                step.get("andAction", 0),
                step.get("screen", False),
                bool(step.get("text")),
                bool(step.get("btnText")),
            ]
            for step in guides["tutorial"]
        ],
        "guides.pvp": [
            [
                step["iD"],
                step.get("actionID", 0),
                step["txtAction"] if step.get("actionID") else "",
            ]
            for step in guides["pvp"]
        ],
    }


CATALOGS = {"world.catalog", "combat.defs", "missions"}


def digest(values):
    data = json.dumps(values, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(data.encode()).hexdigest()


def fingerprints(sections):
    # A new type or independent mission has no references in old saves. An
    # extra fixed obstacle in an existing map can still displace a player.
    return {
        name: {key: digest(value) for key, value in rows.items()}
        if name in CATALOGS
        else digest(rows)
        for name, rows in sections.items()
    }


def layout_changes(before, layout):
    if not isinstance(before, dict) or not all(isinstance(before.get(k), dict) for k in CATALOGS):
        raise ValueError("Restore the map baseline from the deployed revision")
    for name in sorted(before.keys() | layout.keys()):
        if name in CATALOGS:
            for key, value in before[name].items():
                if layout[name].get(key) != value:
                    yield f"{name}/{key}"
        elif name not in before and name.startswith("missions."):
            mission = name[len("missions.") :].rsplit(".", 1)[0]
            if mission in before["missions"]:
                yield name
        elif before.get(name) != layout.get(name):
            yield name


def review(scene, guides, previous=None, *, terrain=None, authored=None):
    previous_seed = previous["scene"] if previous else None

    def check_scene(current):
        if terrain is not None:
            terrain.verify(current)
        if authored is not None:
            from blueprint import verify_map

            verify_map(authored, current)

    info, sections = load(scene, previous_seed=previous_seed, check_scene=check_scene)
    if info["issues"]:
        raise ValueError(f"Invalid candidate map: {info['issues'][0]}")
    sections.update(tutorial_targets(guides))
    layout = fingerprints(sections)
    if previous:
        reference = layout
        plan = terrain.migrations.get(previous_seed) if terrain else None
        if plan is not None and "unchanged_home" not in plan:
            prior = previous_geometry(sections, plan)
            reference = {**layout, **fingerprints(prior)}
        changed = list(layout_changes(previous.get("saved_layout"), reference))
        if changed:
            raise ValueError(
                "Saved map layout changed in "
                + ", ".join(changed[:8])
                + ". Compare the packs and migrate affected saves before publication."
            )
    return info["sha256"], layout
