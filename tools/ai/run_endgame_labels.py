#!/usr/bin/env python3
"""Generate matched perfect-play and self-play labels for small elimination duels."""

import argparse
import json
import random
import subprocess
import tempfile
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from functools import partial
from pathlib import Path

from run_self_play import digest

TRAIN = {
    "corridor": ((8, 1), ()),
    "open-two-lanes": ((8, 2), ()),
    "single-gap": ((7, 3), ((3, 0), (3, 1))),
    "offset-walls": ((8, 3), ((2, 0), (2, 1), (5, 1), (5, 2))),
    "blocked": ((7, 2), ((3, 0), (3, 1))),
    "island": ((6, 3), ((2, 1), (3, 1))),
}
TEST = {
    "long-corridor": ((11, 1), ()),
    "side-alcove": ((7, 3), ((0, 0), (1, 0), (2, 0), (4, 2), (5, 2), (6, 2))),
    "double-gap": ((8, 4), ((3, 1), (3, 2), (5, 0), (5, 3))),
    "open-square": ((5, 4), ()),
}
TROOPS = (2001, 2005, 2007, 2009, 2011, 2017)


def boards(layouts, count, seed):
    rng = random.Random(seed)
    produced = set()
    names = list(layouts)
    for number in range(count):
        family = names[number % len(names)]
        (width, height), rocks = layouts[family]
        free = [(x, y) for x in range(width) for y in range(height) if (x, y) not in rocks]
        while True:
            a, d = rng.sample(free, 2)
            stats = {}
            figures = []
            for handle, cell in (("a0", a), ("d0", d)):
                maximum = rng.randint(3, 10)
                figures.append(
                    [rng.choice(TROOPS), *cell, rng.randint((maximum + 1) // 2, maximum)]
                )
                stats[handle] = {
                    "health": maximum,
                    "attack": rng.randint(2, 5),
                    "distance": rng.randint(1, 4),
                    "speed": rng.choices((0, 1, 2, 3), weights=(1, 3, 5, 1))[0],
                    "ability": rng.choices((0, 7, 10, 11), weights=(14, 2, 2, 2))[0],
                    "heavy": rng.choice((False, True)),
                }
            side = rng.choice(("attack", "defence"))
            key = json.dumps([family, figures, stats, side], sort_keys=True)
            if key not in produced:
                produced.add(key)
                break
        yield {
            "id": f"{family}/{number:04}",
            "task": "Уничтожь соперника.",
            "difficulty": "intermediate",
            "family": family,
            "objective": "elimination",
            "size": [width, height],
            "rocks": rocks,
            "side": side,
            "goal": "duel",
            "attack": [figures[0]],
            "defence": [figures[1]],
            "stats": stats,
        }


def solve(command, group):
    source = "".join(json.dumps(board) + "\n" for board in group)
    data = subprocess.check_output(command, input=source, text=True)
    rows = [json.loads(line) for line in data.splitlines()]
    for board, row in zip(group, rows, strict=True):
        if board["id"] != row["id"] or "error" in row:
            raise ValueError(row)
    return data, rows


def generate(name, layouts, count, seed, args, run):
    scenarios = list(boards(layouts, count, seed))
    groups = [scenarios[i : i + 8] for i in range(0, count, 8)]
    (args.out / f"{name}-boards.jsonl").write_text(
        "".join(json.dumps(board) + "\n" for board in scenarios)
    )
    stats = Counter()
    path = args.out / f"{name}.jsonl.zst"
    with tempfile.TemporaryFile() as raw:
        with ProcessPoolExecutor(max_workers=args.jobs) as pool:
            for data, rows in pool.map(run, groups):
                for row in rows:
                    stats["boards"] += 1
                    played = row["teacher_attack_value"]
                    if played is None:
                        stats["turn_limit"] += 1
                        continue
                    for pos in row["positions"]:
                        label = pos["exact"]
                        teacher = played if pos["side"] == "attack" else -played
                        stats[f"exact_{label}"] += 1
                        stats["positions"] += 1
                        stats["label_disagreements"] += label != teacher
                raw.write(data.encode())
                if stats["boards"] % 64 == 0 or stats["boards"] == count:
                    print(name, dict(stats), flush=True)
        raw.seek(0)
        with path.open("xb") as output:
            subprocess.run(["zstd", "-q3c"], stdin=raw, stdout=output, check=True)
    return dict(stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--arena", type=Path, default=Path("target/release/examples/ai_arena"))
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--policy", required=True, type=Path)
    parser.add_argument("--value", required=True, type=Path)
    parser.add_argument("--seed", type=int, default=30112701)
    parser.add_argument("--train-boards", type=int, default=720)
    parser.add_argument("--test-boards", type=int, default=240)
    parser.add_argument("--simulations", type=int, default=48)
    parser.add_argument("--jobs", type=int, default=6)
    args = parser.parse_args()
    if min(args.train_boards, args.test_boards, args.simulations, args.jobs) < 1:
        parser.error("Board counts, simulations and jobs must be positive")
    args.out.mkdir(parents=True)
    command = [
        args.arena,
        "--puzzle-data",
        args.pack,
        args.policy,
        args.value,
        str(args.simulations),
        "endgame-data",
    ]
    run = partial(solve, command)
    report = {
        "seed": args.seed,
        "simulations": args.simulations,
        "sha256": {
            str(path): digest(path)
            for path in (
                args.arena,
                args.pack / "scene.json",
                args.policy,
                args.value,
                Path(__file__),
            )
        },
        "train": generate("train", TRAIN, args.train_boards, args.seed, args, run),
        "test": generate("test", TEST, args.test_boards, args.seed + 1, args, run),
    }
    (args.out / "report.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
