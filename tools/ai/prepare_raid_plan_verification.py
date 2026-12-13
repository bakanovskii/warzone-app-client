#!/usr/bin/env python3
"""Verify several settled alternatives per position against an independent attacker."""

import argparse
from pathlib import Path

from train_raid_patterns import compressed_rows, digest, json_line, load_starts, write_json


def alternatives(policy):
    results = {
        row["index"]: tuple((leg["payout"]["stars"], leg["payout"]["honor"]) for leg in row["legs"])
        for row in policy["branches"]
        if all(leg["payout"] is not None for leg in row["legs"])
    }
    incumbent = policy["incumbent"]
    reference = results[incumbent]
    candidates = [
        i
        for i in policy["group"]["indices"]
        if i in results
        and results[i] != reference
        and all(a <= b for a, b in zip(results[i], reference, strict=True))
    ]
    candidates.sort(
        key=lambda i: (
            sum(stars for stars, _ in results[i]),
            sum(honor for _, honor in results[i]),
            i,
        )
    )
    by_index = {row["index"]: row["action"] for row in policy["branches"]}
    return [by_index[i] for i in [incumbent, *candidates[:3]]]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--positions", type=Path, nargs="+", required=True)
    parser.add_argument("--labels", type=Path, nargs="+", required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    positions = {(r["raid"], r["step"]): r for path in args.positions for r in load_starts(path)}
    confirmed = {}
    hosts = {"local": [], "remote": []}
    for path in sorted(p for directory in args.labels for p in directory.glob("*.jsonl.gz")):
        for row in compressed_rows(path):
            policy = row.get("policy")
            if not policy or policy["incumbent"] == policy["compact_target"]:
                continue
            key = row["raid"], row["step"]
            if key in confirmed:
                raise ValueError(f"Duplicate position {key}")
            confirmed[key] = dict(positions[key], verify_actions=alternatives(policy))
    for position in sorted(confirmed.values(), key=lambda r: (r["raid"], r["step"])):
        host = "remote" if position["bot"] else "local"
        hosts[host].append(position)
    args.out.mkdir(parents=True, exist_ok=True)
    summary = {}
    for name, rows in (
        ("all", sorted(confirmed.values(), key=lambda r: (r["raid"], r["step"]))),
        *hosts.items(),
    ):
        file = args.out / f"confirm-{name}.jsonl"
        file.write_text("".join(map(json_line, rows)))
        summary[name] = dict(
            positions=len(rows),
            actions=sum(len(row["verify_actions"]) for row in rows),
            sha256=digest(file),
        )
    write_json(args.out / "confirmations.json", summary)
    print(json_line(summary), end="")


if __name__ == "__main__":
    main()
