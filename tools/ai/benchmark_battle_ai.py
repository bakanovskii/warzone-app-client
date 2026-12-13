#!/usr/bin/env python3
"""Freeze disputed positions before comparing battle AI checkpoints."""

import argparse
import json
import random
import subprocess
import sys
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from itertools import islice
from pathlib import Path
from types import SimpleNamespace

from run_self_play import digest
from train_outcome_policy import arena_rows, solved_raid
from train_self_play_policy import write_json
from train_spatial_policy import source_rows

RAID_MAPS = tuple(range(93001, 93009))
TROOPS = (2001, 2005, 2007, 2009, 2011, 2015, 2017)


def tactical_candidates(seed, count):
    rng = random.Random(seed)
    for number in range(count * 20):
        side = "attack" if number % 2 == 0 else "defence"
        width, height = rng.choice(((7, 5), (8, 5), (8, 6)))
        cells = [(x, y) for x in range(1, width - 1) for y in range(height)]
        left = [p for p in cells if p[0] <= width // 2]
        right = [p for p in cells if p[0] > width // 2]
        a, d = rng.sample(left, 2), rng.sample(right, 2)
        rocks = rng.sample([p for p in cells if p not in a + d], rng.randrange(5))
        stats, troops = {}, {}
        for team, positions in (("a", a), ("d", d)):
            troops[team] = []
            for i, cell in enumerate(positions):
                hp = rng.randint(3, 10)
                stats[f"{team}{i}"] = {
                    "health": hp,
                    "attack": rng.randint(2, 5),
                    "distance": rng.randint(2, 4),
                    "speed": rng.choice((0, 1, 1, 2)),
                    "ability": rng.choice((0, 0, 0, 7, 11)),
                    "heavy": rng.choice((True, False)),
                }
                troops[team].append([rng.choice(TROOPS), *cell, rng.randint(max(2, hp - 3), hp)])
        own, enemy = ("a", "d") if side == "attack" else ("d", "a")
        yield {
            "id": f"contest-trade-{number:04}",
            "family": "contested-trade",
            "difficulty": "hard",
            "task": "Уничтожь отмеченного противника за два своих хода, сохранив оба отряда.",
            "side": side,
            "objective": "elimination",
            "plies": 3,
            "goal": {"kill_and_keep": [f"{enemy}0", f"{own}0", f"{own}1"]},
            "size": [width, height],
            "attack": troops["a"],
            "defence": troops["d"],
            "rocks": rocks,
            "stats": stats,
        }


def tactic_rows(args):
    # The old reference only rates the difficulty. The verifier determines inclusion.
    command = [
        args.arena,
        "--puzzle-data",
        args.pack,
        args.policy,
        args.value,
        "16",
        "warzone-self-play-policy-v2",
    ]
    cases = []
    counts = Counter()
    boards = iter(tactical_candidates(args.seed, args.tactics_per_side))
    with ThreadPoolExecutor(args.jobs) as pool:
        while batch := list(islice(boards, args.jobs * 8)):
            chunks = [batch[i : i + 8] for i in range(0, len(batch), 8)]
            rows = [
                r for group in pool.map(partial(arena_rows, args, command), chunks) for r in group
            ]
            for board, row in zip(batch, rows, strict=True):
                if row["id"] != board["id"] or row["side"] != board["side"]:
                    raise ValueError("A tactical proof does not match its board")
                side = board["side"]
                proof = row["correct"]
                if (
                    counts[side] == args.tactics_per_side
                    or row["legal"] < 4
                    or not 0 < len(proof) <= row["legal"] // 2
                    or len(row["solution_line"]) < 3
                ):
                    continue
                cases.append(
                    {
                        "board": board,
                        "correct": proof,
                        "units": row["units"],
                        "legal": row["legal"],
                        "old_policy_missed": row["selected"] not in proof,
                    }
                )
                counts[side] += 1
            if sum(counts.values()) == 2 * args.tactics_per_side:
                break
    if sum(counts.values()) != 2 * args.tactics_per_side:
        raise ValueError(f"Insufficient tactical proofs: {counts}")
    return cases


def compress_rows(path, rows):
    with path.open("xb") as output:
        data = "".join(json.dumps(row, separators=(",", ":")) + "\n" for row in rows)
        subprocess.run(["zstd", "-q3c"], input=data.encode(), stdout=output, check=True)


def prepare(args):
    args.out.mkdir(parents=True)
    source_hash = digest(args.archive)
    with tempfile.TemporaryDirectory(prefix="warzone-exam-") as work:
        work = Path(work)
        archive = work / "source"
        archive.mkdir()
        subprocess.run(["tar", "--zstd", "-xf", args.archive, "-C", archive], check=True)
        sys.path.insert(0, str(archive))
        from labels import training_board

        solver = work / "solve"
        subprocess.run(["g++", "-O3", "-std=c++20", archive / "full.cpp", "-o", solver], check=True)
        settings = SimpleNamespace(**vars(args), tablebase=archive)
        settings.out = work
        with ThreadPoolExecutor(args.jobs) as pool:
            solved = list(
                pool.map(
                    partial(
                        solved_raid,
                        args=settings,
                        template=training_board,
                        solver=solver,
                        exam=True,
                    ),
                    RAID_MAPS,
                )
            )
        raid = [
            {**row, "id": f"raid-{seed}-{i:03}", "map": seed}
            for seed, (rows, _) in zip(RAID_MAPS, solved, strict=True)
            for i, row in enumerate(rows)
        ]
        tactics = tactic_rows(args)
        compress_rows(args.out / "raid.jsonl.zst", raid)
        compress_rows(args.out / "tactics.jsonl.zst", tactics)
        write_json(
            args.out / "manifest.json",
            {
                "format": "warzone-contested-benchmark-v1",
                "seed": args.seed,
                "maps": RAID_MAPS,
                "pack_sha256": digest(args.pack / "scene.json"),
                "arena_sha256": digest(args.arena),
                "proof_archive_sha256": source_hash,
                "template_sha256": digest(archive / "labels.py"),
                "source_playtest_sha256": digest(
                    Path(".local/ai-lab/playtests/raid-ueuwl7nt.jsonl")
                ),
                "generator_sha256": {
                    path.name: digest(path)
                    for path in (
                        Path(__file__),
                        Path(__file__).with_name("train_outcome_policy.py"),
                    )
                },
                "calibration": {
                    "budget": 16,
                    "policy_sha256": digest(args.policy),
                    "value_sha256": digest(args.value),
                },
                "raid": {
                    "cases": len(raid),
                    "per_side_per_map": args.positions_per_side,
                    "sha256": digest(args.out / "raid.jsonl.zst"),
                    "tables": {
                        str(seed): hashes
                        for seed, (_, hashes) in zip(RAID_MAPS, solved, strict=True)
                    },
                },
                "tactics": {
                    "cases": len(tactics),
                    "per_side": args.tactics_per_side,
                    "sha256": digest(args.out / "tactics.jsonl.zst"),
                },
            },
        )
    print("Frozen suite", len(raid), "raid positions and", len(tactics), "tactical positions")


def evaluate(model, args, raid, tactics):
    name, policy, value = model
    raid_stats, tactic_stats = Counter(), Counter()
    maps = {}
    choices = []
    command = [args.arena, "--self-play-position", args.pack, value, policy]
    for offset in range(0, len(raid), 64):
        cases = raid[offset : offset + 64]
        requests = [
            dict(item["query"], line_simulations=args.budget, root_actions=True) for item in cases
        ]
        for item, row in zip(cases, arena_rows(args, command, requests), strict=True):
            if (
                row["legal_actions"] != item["actions"]
                or row["side"] != item["query"]["review_side"]
                or [edge["action"] for edge in row["root_actions"]] != item["actions"]
            ):
                raise ValueError(f"Game rules changed on {item['id']}")
            idx = item["actions"].index(row["selected"])
            labels = item["outcomes"]
            best, played = max(labels), labels[idx]
            side = row["side"]
            options = [i for i, verdict in enumerate(labels) if verdict == best]
            hit = played == best
            is_fastest = hit and item["turns"][idx] == min(item["turns"][i] for i in options)
            for counter in (raid_stats, maps.setdefault(str(item["map"]), Counter())):
                counter[f"{side}_positions"] += 1
                counter[f"{side}_preserved"] += hit
                counter[f"{side}_best_available_wins"] += best == 1
                counter[f"{side}_wins_preserved"] += best == 1 and hit
                counter[f"{side}_draws_preserved"] += best == 0 and hit
                counter[f"{side}_best_available_draws"] += best == 0
                counter[f"{side}_shortest_wins"] += best == 1 and is_fastest
                counter[f"{side}_unvisited_best"] += not any(
                    row["root_actions"][i]["visits"] for i in options
                )
            choices.append((hit, row["selected"]))
    command = [
        args.arena,
        "--puzzle-data",
        args.pack,
        policy,
        value,
        str(args.budget),
        "prediction",
    ]
    for offset in range(0, len(tactics), 16):
        cases = tactics[offset : offset + 16]
        boards = [case["board"] for case in cases]
        for item, row in zip(cases, arena_rows(args, command, boards), strict=True):
            if (
                row["id"] != item["board"]["id"]
                or row["units"] != item["units"]
                or row["legal"] != item["legal"]
            ):
                raise ValueError(f"Game rules changed on {item['board']['id']}")
            side = row["side"]
            hit = row["selected"] in item["correct"]
            tactic_stats[f"{side}_positions"] += 1
            tactic_stats[f"{side}_passed"] += hit
            if item["old_policy_missed"]:
                tactic_stats["old_policy_missed"] += 1
                tactic_stats["passed_when_old_missed"] += hit
            choices.append((hit, row["selected"]))
    result = {
        "policy_sha256": digest(Path(policy)),
        "value_sha256": digest(Path(value)),
        "raid": raid_stats,
        "raid_by_map": maps,
        "tactics": tactic_stats,
    }
    print(name, json.dumps({"raid": raid_stats, "tactics": tactic_stats}), flush=True)
    return name, result, choices


def run(args):
    suite = json.loads((args.suite / "manifest.json").read_text())
    if (
        suite["format"] != "warzone-contested-benchmark-v1"
        or digest(args.pack / "scene.json") != suite["pack_sha256"]
    ):
        raise ValueError("The frozen suite uses a different game pack")
    data = {}
    for group in ("raid", "tactics"):
        path = args.suite / f"{group}.jsonl.zst"
        if digest(path) != suite[group]["sha256"]:
            raise ValueError("The frozen suite contents have changed")
        count = suite[group]["cases"]
        data[group] = [json.loads(line) for line in source_rows(path, count + 1)]
        if len(data[group]) != count:
            raise ValueError("Unexpected suite size")
    names = [item[0] for item in args.model]
    if len(names) != len(set(names)):
        raise ValueError("Use distinct model names")
    with ThreadPoolExecutor(args.jobs) as pool:
        outputs = list(pool.map(partial(evaluate, args=args, **data), args.model))
    reference = outputs[0][2]
    landmarks = [item["id"] for item in data["raid"]] + [
        item["board"]["id"] for item in data["tactics"]
    ]
    reports = {}
    for name, result, choices in outputs:
        diffs = []
        paired = Counter()
        for i, (before, after) in enumerate(zip(reference, choices, strict=True)):
            group = "raid" if i < len(data["raid"]) else "tactics"
            key = (
                "gain"
                if after[0] and not before[0]
                else "regression"
                if before[0] and not after[0]
                else "same"
            )
            paired[f"{group}_{key}"] += 1
            if key != "same" and sum(d["change"] == key and d["group"] == group for d in diffs) < 3:
                diffs.append(
                    {
                        "id": landmarks[i],
                        "change": key,
                        "group": group,
                        "reference_move": before[1],
                        "model_move": after[1],
                    }
                )
        reports[name] = {**result, "paired_vs_reference": paired, "examples": diffs}
    write_json(
        args.out,
        {
            "format": "warzone-contested-benchmark-results-v1",
            "manifest_sha256": digest(args.suite / "manifest.json"),
            "arena_sha256": digest(args.arena),
            "budget": args.budget,
            "reference": names[0],
            "models": reports,
        },
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    freeze = commands.add_parser("prepare")
    bench = commands.add_parser("run")
    for command in (freeze, bench):
        command.add_argument("--arena", type=Path, required=True)
        command.add_argument("--pack", type=Path, default=Path("assets/pack"))
        command.add_argument("--out", type=Path, required=True)
        command.add_argument("--jobs", type=int, default=4)
    freeze.add_argument("--archive", type=Path, required=True)
    freeze.add_argument("--policy", type=Path, default=Path("training/matchups/policy.json"))
    freeze.add_argument("--value", type=Path, default=Path("training/matchups/value.json"))
    freeze.add_argument("--seed", type=int, default=30112761)
    freeze.add_argument("--positions-per-side", type=int, default=160)
    freeze.add_argument("--tactics-per-side", type=int, default=96)
    bench.add_argument("--suite", type=Path, required=True)
    bench.add_argument("--budget", type=int, default=96)
    bench.add_argument(
        "--model", nargs=3, action="append", required=True, metavar=("NAME", "POLICY", "VALUE")
    )
    args = parser.parse_args()
    if (
        min(
            args.jobs,
            getattr(args, "budget", 1),
            getattr(args, "positions_per_side", 1),
            getattr(args, "tactics_per_side", 1),
        )
        < 1
    ):
        parser.error("Use positive budgets and counts")
    (prepare if args.command == "prepare" else run)(args)


if __name__ == "__main__":
    main()
