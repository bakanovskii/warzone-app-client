"""Read the frozen parts of a source scene in their original serialization order."""

import json
import re

from home import CONFIG, fields, read

TEMPLATE = CONFIG / "scene/template.yml"
# The build scripts use only these tables to validate the muzzle timing.
MOTION = ("definitions", "animations", "shared")


def _unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"Duplicate snapshot field {key!r}")
        result[key] = value
    return result


def segment(name, template=TEMPLATE):
    return template.parent / "snapshot" / f"{name}.json"


def fragment(name, template=TEMPLATE):
    path = segment(name, template)
    try:
        return json.loads(path.read_bytes(), object_pairs_hook=_unique)
    except (ValueError, OSError) as exc:
        raise ValueError(f"Invalid scene snapshot {path.name}: {exc}") from exc


def parts(template=TEMPLATE):
    index = read(template)
    fields(index, "schema sections combat", "scene/template.yml")
    if type(index["schema"]) is not int or index["schema"] != 1:
        raise ValueError("Unsupported scene template schema")
    seen = {"shared"}
    for group in ("sections", "combat"):
        names = index[group]
        if not isinstance(names, list) or not names:
            raise ValueError(f"Expected ordered {group} in the scene template")
        for name in names:
            if not isinstance(name, str) or not re.fullmatch("[a-z][a-z_]*", name) or name in seen:
                raise ValueError(f"Invalid or duplicate snapshot name {name!r}")
            seen.add(name)
    if "combat" not in index["sections"]:
        raise ValueError("Missing combat section in the scene template")
    expected = seen - {"combat"}
    if {p.stem for p in (template.parent / "snapshot").glob("*.json")} != expected:
        raise ValueError("Snapshot files must match the scene template")
    return index


def load(template=TEMPLATE):
    index = parts(template)

    def combine(group):
        data = {}
        for name in index[group]:
            piece = {"combat": combine("combat")} if name == "combat" else fragment(name, template)
            if not isinstance(piece, dict) or data.keys() & piece.keys():
                raise ValueError(f"Invalid or overlapping snapshot section {name}")
            data.update(piece)
        return data

    shared = fragment("shared", template)
    if not isinstance(shared, list):
        raise ValueError("Expected an ordered shared reference table")
    return {"root": combine("sections"), "shared": shared}


def resolve(value, shared):
    """Resolve an interned value for consumers of just one part of the archive."""
    if isinstance(value, dict) and set(value) == {"$shared"}:
        index = value["$shared"]
        if type(index) is not int or not 0 <= index < len(shared):
            raise ValueError(f"Invalid scene reference {index!r}")
        return shared[index]
    return value
