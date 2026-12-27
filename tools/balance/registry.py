"""Compatibility contract for table keys referenced by saved games and replays."""

import hashlib
import json
from functools import cache
from pathlib import Path

from names import TABLES, Names, field_set
from reader import read

SHARED = Path(__file__).resolve().parents[2] / "config/balance/shared"


def fingerprint(groups, records):
    # Keep declaration slots stable even when two valid numbers are swapped.
    # Reordering gameplay rows and renaming an alias do not change this digest.
    slots = {key: list(group.values()) for key, group in groups.items()}
    keys = {key: value if key == "missions" else sorted(value) for key, value in records.items()}
    data = json.dumps([slots, keys], sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(data.encode()).hexdigest()


def resolve(path, names, tables):
    """Resolve the contract using the same domain declarations as gameplay rows."""
    if not path.is_file():
        raise ValueError(f"{path}: missing engine ID contract")
    spec = read(path)
    field_set(spec, ("schema", "fingerprint", "missions", "level_count", "keys"), path)
    if type(spec["schema"]) is not int or spec["schema"] != 1:
        raise ValueError(f"{path}: expected schema 1")
    field_set(spec["keys"], ("resources", "exchange", "curve"), f"{path}: keys")
    records = spec["keys"]
    for key, entries in records.items():
        if not isinstance(entries, list) or not all(isinstance(s, str) for s in entries):
            raise ValueError(f"{path}: expected named keys for {key}")
    levels = spec["level_count"]
    if (
        type(levels) is not int
        or not isinstance(tables["levels"], dict)
        or levels != len(tables["levels"])
    ):
        raise ValueError(f"{path}: invalid level_count")
    records["levels"] = [str(n) for n in range(1, levels + 1)]
    if not isinstance(spec["missions"], dict):
        raise ValueError(f"{path}: expected mission keys")
    records["missions"] = {
        key: names.ref("missions", name, path) for key, name in spec["missions"].items()
    }
    for table, groups in TABLES.items():
        # Inventory counts are editable. A mission's runtime key is its saved name.
        if table not in ("inventory", "missions"):
            records[table] = list(names.keys(groups, tables[table], table))
    archived = tables["archived_quests"]
    if not isinstance(archived, list) or not all(type(n) is int for n in archived):
        raise ValueError("archived_quests must list retired IDs")
    records["quests"].extend(map(str, archived))
    actual = fingerprint(names.groups, records)
    if spec["fingerprint"] != actual:
        raise ValueError(
            f"{path}: changed ID declarations or table membership ({actual}). "
            "Review save, replay and asset compatibility before changing the fingerprint"
        )
    return records


@cache
def engine_ids():
    """Load the engine's approved references lazily for standalone archive checks."""
    names = Names()
    tables = {}
    for path in sorted(SHARED.glob("*.yml")):
        if path.name != "ids.yml":
            doc = read(path)
            names.declare(doc.pop("ids", {}), path)
            tables.update(doc)
    return resolve(SHARED / "ids.yml", names, tables)
