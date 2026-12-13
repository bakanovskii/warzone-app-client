"""Merge labels from repeated rollouts of the same defence decision."""

import argparse
import gzip
import json
import math
from pathlib import Path


def merge_decisions(rows):
    """Require one ordered, complete menu per prefix and fixed continuation policy."""
    result = {}
    splits = {}
    for row in rows:
        key = tuple(row[k] for k in ("family", "placement", "attack", "reply"))
        family, placement, attack, reply = key
        split = row["split"]
        if (
            not all(isinstance(s, str) and s.strip() for s in (family, placement, attack))
            or type(reply) is not int
            or reply < 1
            or split not in ("train", "valid")
            or splits.setdefault(family, split) != split
        ):
            raise ValueError(f"Invalid decision key or overlapping split at {key}")
        actions = row["actions"]
        if (
            not actions
            or any(a is None for a in actions)
            or len({json.dumps(a, sort_keys=True) for a in actions}) != len(actions)
        ):
            raise ValueError(f"Expected distinct commands at {key}")
        if row["stock"] not in actions:
            raise ValueError(f"Missing original command at {key}")
        # Several legal commands can have identical feature vectors.
        index = actions.index(row["stock"])
        if row.get("stock_index", index) != index:
            raise ValueError(f"Original command index disagrees with command at {key}")
        if (
            len(row["history"]) != 16
            or len(row["x"]) != len(actions)
            or any(len(x) != 135 for x in row["x"])
        ):
            raise ValueError(f"Inconsistent input dimensions at {key}")
        local = row.get("local")
        if local is not None and (
            not isinstance(local, list)
            or len(local) != len(actions)
            or any(
                not isinstance(vec, list)
                or len(vec) != 56
                or any(type(v) not in (int, float) or not math.isfinite(v) for v in vec)
                for vec in local
            )
        ):
            raise ValueError(f"Invalid local command features at {key}")
        old = result.setdefault(key, dict(row, stock_index=index, y=[None] * len(actions)))
        if old.get("local") != local:
            raise ValueError(f"Different local command features at {key}")
        for field in (
            "continuation",
            "match_parent",
            "attack_sha256",
            "layout_digest",
            "budget_before",
            "already_conceded",
            "prefix",
            "mix_action",
            "played_index",
            "courses",
            "stops",
        ):
            if old.get(field) != row.get(field):
                raise ValueError(f"Different {field} at {key}")
        for field in ("actions", "stock", "history", "x", "terminal"):
            if old[field] != row[field]:
                raise ValueError(f"Different {field} at {key}")
        for i, (previous, current, terminal) in enumerate(
            zip(old["y"], row["y"], row["terminal"], strict=True)
        ):
            for stars in (current, terminal):
                if stars is None:
                    continue
                if type(stars) is not int or stars not in range(4) or previous not in (None, stars):
                    raise ValueError(f"Conflicting or invalid outcome at {key}, command {i}")
                old["y"][i] = previous = stars
    return list(result.values())


def records(files):
    for path in files:
        with gzip.open(path, "rt") as source:
            yield from map(json.loads, source)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path, nargs="+")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    rows = merge_decisions(records(args.inputs))
    if not rows:
        parser.error("No decisions supplied")
    with gzip.open(args.out, "xt") as out:
        for row in rows:
            out.write(json.dumps(row, allow_nan=False, separators=(",", ":")) + "\n")
    print(f"{len(rows)} distinct decisions")


if __name__ == "__main__":
    main()
