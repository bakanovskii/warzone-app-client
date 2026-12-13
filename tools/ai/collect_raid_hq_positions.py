#!/usr/bin/env python3
"""Freeze recorded PvP command windows for headquarters-defence training."""

import argparse
import hashlib
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "pvp"))
from pvp_delta_smoke import patch
from train_raid_patterns import (
    archived_rows,
    digest,
    json_line,
    layout_key,
    load_starts,
    write_json,
)

COMBAT = {"Move", "Attack", "AttackAll", "AttackFrom", "Skip"}


def windows(raid):
    before = raid["position"]
    hq_uid = next((unit["uid"] for unit in before["units"] if unit["id"] == 1000), None)
    if hq_uid is None:
        return []
    preceding = []
    for step, (command, delta) in enumerate(raid["steps"], 1):
        after = patch(before, delta, preserve=True) if delta is not None else before
        kind = command if isinstance(command, str) else next(iter(command))
        if (
            kind in COMBAT
            and before["phase"] == "battle"
            and before["result"] is None
            and not before["queue"]
            and after["energy"] == before["energy"] + 1
            and after["result"] is None
            and len(after["units"]) == len(before["units"])
        ):
            hq = next(u for u in before["units"] if u["uid"] == hq_uid)
            end_hp = next(u["hp"] for u in after["units"] if u["uid"] == hq_uid)
            row = (step, before, command, after)
            if end_hp < hq["hp"]:
                return [
                    (phase, preceding[-n])
                    for phase, n in (("prepare", 5), ("approach", 2))
                    if len(preceding) >= n
                ] + [("contact", row)]
            preceding.append(row)
        before = after
    return []


def select_by_layout(candidates, limit):
    by_layout = defaultdict(list)
    phases = ("prepare", "approach", "contact")
    for row in candidates:
        by_layout[row["layout"]].append(row)
    ordered = []
    for rank, (layout, rows) in enumerate(sorted(by_layout.items())):
        offset = rank % len(phases)
        order = phases[offset:] + phases[:offset]
        by_phase = {phase: [r for r in rows if r["window"] == phase] for phase in order}
        cycle = (
            r
            for index in range(max(map(len, by_phase.values())))
            for phase in order
            for r in by_phase[phase][index : index + 1]
        )
        ordered.append((layout, list(cycle)[:9]))
    # Give each layout its first decision before taking repeats.
    return [rows[index] for index in range(9) for _, rows in ordered if index < len(rows)][:limit]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archives", nargs="+", required=True, type=Path)
    parser.add_argument("--sealed", nargs="+", required=True, type=Path)
    parser.add_argument("--validation", nargs="+", required=True, type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--train-size", type=int, default=540)
    parser.add_argument("--valid-size", type=int, default=132)
    args = parser.parse_args()
    sealed = {layout_key(r["position"]) for path in args.sealed for r in load_starts(path)}
    validation = {layout_key(r["position"]) for path in args.validation for r in load_starts(path)}
    validation -= sealed
    groups = {"train": [], "valid": []}
    seen = set()
    for archive_index, archive in enumerate(args.archives, 1):
        for raid in archived_rows(archive):
            if not raid.get("consistent", True) or raid["format"] != "warzone-anonymized-raid-v1":
                continue
            layout = layout_key(raid["position"])
            if layout in sealed or not raid.get("steps"):
                continue
            # Multiple historical captures of the same replay may use different local IDs.
            identity = hashlib.sha256(
                json_line([raid["position"], raid["steps"][0], len(raid["steps"])]).encode()
            ).digest()
            if identity in seen:
                continue
            seen.add(identity)
            group = "valid" if layout in validation else "train"
            number = archive_index * 1_000_000 + raid["raid"]
            for name, (step, before, command, after) in windows(raid):
                groups[group].append(
                    dict(
                        raid=number,
                        step=step,
                        layout=layout,
                        bot=raid["bot"],
                        window=name,
                        validation=group == "valid",
                        mission=raid["mission"],
                        position=before,
                        command=command,
                        observed=[
                            [u["uid"], int(u["x"]), int(u["y"]), u["hp"]] for u in after["units"]
                        ],
                    )
                )
    args.out.mkdir(parents=True, exist_ok=True)
    bases = {
        layout: index
        for index, layout in enumerate(
            sorted({row["layout"] for group in groups.values() for row in group})
        )
    }
    report = {"inputs": {str(p): digest(p) for p in args.archives + args.sealed + args.validation}}
    for kind, size in (("train", args.train_size), ("valid", args.valid_size)):
        selected = select_by_layout(groups[kind], size)
        if not selected:
            raise ValueError(f"No {kind} positions after layout separation")
        # Keep player layouts on the workstation. Use the other CPU for most bot layouts.
        local, remote = [], []
        bots = 0
        for row in selected:
            row["base"] = bases[row["layout"]]
            (remote if row["bot"] and bots % 12 < 8 else local).append(row)
            bots += row["bot"]
        report[kind] = {
            "layouts": len({r["base"] for r in selected}),
            "windows": Counter(r["window"] for r in selected),
        }
        for side, rows in (("local", local), ("remote", remote)):
            path = args.out / f"{kind}-{side}.jsonl"
            path.write_text("".join(map(json_line, rows)))
            report[kind][side] = {
                "positions": len(rows),
                "player": sum(not r["bot"] for r in rows),
                "sha256": digest(path),
            }
    write_json(args.out / "positions.json", report)
    print(json_line(report))


if __name__ == "__main__":
    main()
