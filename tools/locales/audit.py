"""Read-only comparison of an imported scene against the authored game vocabulary."""

import argparse
import json
import re
from collections import Counter
from pathlib import Path

from catalog import LANGUAGES, ROOT, compile_scene


def audit(scene, root=ROOT):
    source = scene["localization"]
    target = compile_scene(root)
    report = {}
    unknown = []
    for lang_id, original in source["catalogs"].items():
        index = int(lang_id)
        if index not in target:
            raise ValueError(f"Unregistered language {lang_id}")
        catalog = target[index]
        new = sorted(original.keys() - catalog.keys())
        name = LANGUAGES[index]
        report[name] = {
            "source": len(original),
            "configured": len(catalog),
            "unmapped": new,
            "overrides": sorted(
                k for k in original.keys() & catalog.keys() if original[k] != catalog[k]
            ),
        }
        unknown.extend(new)
    keys = {key.lower() for key in target[0]}
    counts = Counter()
    unresolved = []
    special = scene.get("progression", {}).get("special_items", {})
    for row in source["bindings"]:
        key, fallback = row["key"].lower(), row["fallback"]
        if key in keys:
            counts["translated"] += 1
        elif not fallback:
            counts["empty"] += 1
        elif fallback == "УДАЛЕНО" and re.fullmatch(r"#quest_\d+_name", key):
            counts["removed_quests"] += 1
        elif (item := re.fullmatch(r"#item_(\d+)_name", key)) and any(
            x.get("kind") in {"playMoney", "fuel", "iron", "energy"}
            for x in special.get(item[1], {}).get("outputs", [])
        ):
            # SpecialItem::display_name formats the live quantity at presentation time.
            counts["resource_packs"] += 1
        else:
            unresolved.append({"key": row["key"], "path": row["path"]})
    report["bindings"] = dict(counts)
    report["unresolved"] = unresolved
    return report, not (unresolved or unknown)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    args = parser.parse_args()
    result, ok = audit(json.loads(args.scene.read_bytes()))
    print(json.dumps(result, indent=2))
    raise SystemExit(0 if ok else 1)
