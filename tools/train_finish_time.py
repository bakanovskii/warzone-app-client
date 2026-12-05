#!/usr/bin/env python3
"""Learn remaining attacking turns from solved routes and completed raids."""

import argparse
import copy
import json
import random
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from pathlib import Path

import numpy as np
import torch
from run_self_play import digest
from train_self_play_policy import write_json
from train_spatial_policy import snapshot_source, source_rows

BASE_INPUTS = 31
ROUTE_INPUTS = 41
TIME_SCALE = 40
TRAIN_MAPS = tuple(range(31001, 31007))
HELD_OUT_MAPS = (82001, 82002)


def read_graph(path, *, all_teams=False):
    raw = np.fromfile(path, dtype="<i4")
    count = int(raw[0])
    cells = raw[1 : 1 + 3 * count].reshape(-1, 3).copy()
    cursor = 1 + 3 * count
    teams = []
    for _ in range(2):
        team = []
        for _ in range(count):
            length = raw[cursor]
            cursor += 1
            base = raw[cursor : cursor + length]
            cursor += length
            exceptions = {}
            length = raw[cursor]
            cursor += 1
            for _ in range(length):
                blocker, destinations = raw[cursor : cursor + 2]
                cursor += 2
                exceptions[int(blocker)] = raw[cursor : cursor + destinations]
                cursor += destinations
            team.append((base, exceptions))
        teams.append(team)
    if cursor != len(raw):
        raise ValueError(f"Unexpected tablebase graph format in {path}")
    return cells, teams if all_teams else teams[1]


def exact_examples(seed, *, args, template):
    directory = args.tablebase / str(seed)
    cells, moves = read_graph(directory / "board0.bin")
    n = len(cells)
    attack = np.memmap(directory / "raid00.a", dtype="u1", mode="r").reshape(3, 10, 2, n, n)
    defence = np.memmap(directory / "raid00.d", dtype="u1", mode="r").reshape(3, 10, 2, n, n)
    root = template(seed)
    rng = random.Random(args.seed + seed)
    requests, targets, seen = [], [], set()
    for _ in range(args.pairs_per_map * 60):
        g, a = rng.sample(range(n), 2)
        gh, hh, ah = rng.randrange(3), rng.randrange(10), rng.randrange(2)
        if rng.random() < 0.25:
            gh, hh, ah = 2, 9, 1
        key = (g, a, gh, hh, ah)
        win = int(attack[gh, hh, ah, a, g])
        if key in seen or win < 2:
            continue
        base, exceptions = moves[a]
        shorter, longer = [], []
        for dest in [a, *exceptions.get(g, base)]:
            turns = int(defence[gh, hh, ah, g, dest])
            if turns == win - 1:
                shorter.append((int(dest), gh, hh, turns))
            elif win <= turns <= win + 7:
                longer.append((int(dest), gh, hh, turns))
        # A legal shot can be the correct alternative to an expensive detour.
        shots = []
        if hh > 0 and cells[a, 2] <= 4:
            shots.append((gh, hh - 1))
        if gh > 0 and np.abs(cells[g, :2] - cells[a, :2]).max() <= 4:
            shots.append((gh - 1, hh))
        for new_gh, new_hh in shots:
            turns = int(defence[new_gh, new_hh, ah, g, a])
            if turns == win - 1:
                shorter.append((a, new_gh, new_hh, turns))
            elif win <= turns <= win + 7:
                longer.append((a, new_gh, new_hh, turns))
        if not shorter or not longer:
            continue
        seen.add(key)
        for dest, new_gh, new_hh, turns in (rng.choice(shorter), rng.choice(longer)):
            query = copy.deepcopy(root)
            hq, guard, raider = query["position"]["units"]
            hq["hp"] = 4 * (new_hh + 1)
            guard.update(x=int(cells[g, 0]), y=int(cells[g, 1]), hp=(2, 6, 10)[new_gh])
            raider.update(x=int(cells[dest, 0]), y=int(cells[dest, 1]), hp=(4, 9)[ah])
            query.update(review_side="defence", review_line=[], finish_inputs=True)
            requests.append(json.dumps(query))
            targets.append(turns)
        if len(seen) == args.pairs_per_map:
            break
    if len(seen) != args.pairs_per_map:
        raise ValueError(f"Too few distinct solved sibling pairs on map {seed}")
    argv = [args.arena, "--self-play-position", args.pack, args.value, args.policy]
    raw = subprocess.check_output(argv, input="\n".join(requests) + "\n", text=True)
    features = np.asarray([json.loads(row)["inputs"] for row in raw.splitlines()], dtype=np.float32)
    if features.shape != (2 * len(seen), ROUTE_INPUTS) or not np.isfinite(features).all():
        raise ValueError(f"Invalid extracted inputs on map {seed}")
    print("solved", seed, len(seen), flush=True)
    return features, np.asarray(targets, dtype=np.float32)


def ordinary_samples(task, *, args):
    seed, games = task
    command = [
        args.arena,
        "--reanalyze",
        args.pack,
        str(seed),
        "1",
        args.value,
        args.policy,
        "--finish-time-samples",
    ]
    raw = subprocess.check_output(command, input=b"".join(games))
    features, targets = [], []
    for line, source in zip(raw.splitlines(), games, strict=True):
        row, origin = json.loads(line), json.loads(source)
        if any(row[k] != origin[k] for k in ("battle_number", "variation", "objective", "layout")):
            raise ValueError("Replayed samples differ from the recorded battles")
        for p in row["positions"]:
            features.append(p["inputs"])
            targets.append(p["attack_turns"])
    return features, targets


def metrics(model, x, target, width, paired=False):
    with torch.no_grad():
        pred = (model(torch.from_numpy(x[:, :width])).flatten().numpy() * TIME_SCALE).clip(0, 80)
    result = {"positions": len(target), "mae_turns": float(np.abs(pred - target).mean())}
    if paired:
        result["pairs"] = len(pred) // 2
        result["picks_shorter"] = int((pred[::2] < pred[1::2]).sum())
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--tablebase", required=True, type=Path, help="Extracted exact raid archive"
    )
    parser.add_argument(
        "--snapshot", required=True, action="append", nargs=2, metavar=("MANIFEST", "GAMES")
    )
    parser.add_argument(
        "--validation", required=True, nargs=3, metavar=("GAMES_JSONL", "SEED", "COUNT")
    )
    parser.add_argument("--policy", required=True, type=Path)
    parser.add_argument("--value", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--arena", type=Path, default=Path("target/release/examples/ai_arena"))
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--pairs-per-map", type=int, default=480)
    parser.add_argument("--epochs", type=int, default=28)
    parser.add_argument("--seed", type=int, default=30112721)
    parser.add_argument("--jobs", type=int, default=6)
    args = parser.parse_args()
    if min(args.epochs, args.pairs_per_map, args.jobs) < 1:
        parser.error("Epoch, pair and worker counts must be positive")
    sys.path.insert(0, str(args.tablebase.resolve()))
    from labels import training_board

    def ordinary(sources):
        jobs = [
            (seed, games[i : i + 32]) for seed, games in sources for i in range(0, len(games), 32)
        ]
        x, y = [], []
        with ThreadPoolExecutor(args.jobs) as pool:
            for xx, yy in pool.map(partial(ordinary_samples, args=args), jobs):
                x.extend(xx)
                y.extend(yy)
        data = np.asarray(x, dtype=np.float32), np.asarray(y, dtype=np.float32)
        if data[0].shape != (len(y), ROUTE_INPUTS) or not len(y) or not np.isfinite(data[0]).all():
            raise ValueError("Invalid ordinary finish-time samples")
        return data

    pack_hash = digest(args.pack / "scene.json")
    train_sources = [snapshot_source(Path(p), int(count), pack_hash) for p, count in args.snapshot]
    filename, seed, count = args.validation
    test_sources = [(int(seed), list(source_rows(Path(filename), int(count))))]
    args.out.mkdir(parents=True)
    with ThreadPoolExecutor(args.jobs) as pool:
        exact = list(
            pool.map(
                partial(exact_examples, args=args, template=training_board),
                TRAIN_MAPS + HELD_OUT_MAPS,
            )
        )
    x, y = (np.concatenate(column) for column in zip(*exact[: len(TRAIN_MAPS)], strict=True))
    xt, yt = (np.concatenate(column) for column in zip(*exact[len(TRAIN_MAPS) :], strict=True))
    ordinary_x, ordinary_y = ordinary(train_sources)
    validation_x, validation_y = ordinary(test_sources)
    print("training", len(x), len(ordinary_x), "validation", len(xt), len(validation_x), flush=True)
    torch.set_num_threads(2)
    parent = json.loads(args.value.read_text())
    report = {
        "seed": args.seed,
        "pairs_per_map": args.pairs_per_map,
        "epochs": args.epochs,
        "train_maps": TRAIN_MAPS,
        "held_out_maps": HELD_OUT_MAPS,
        "train_exact_pairs": len(x) // 2,
        "train_played_positions": len(ordinary_x),
        "played_sources": [{"seed": seed, "games": len(rows)} for seed, rows in train_sources],
        "tablebase_sha256": {
            str(seed): {
                filename: digest(args.tablebase / str(seed) / filename)
                for filename in ("board0.bin", "raid00.a", "raid00.d")
            }
            for seed in TRAIN_MAPS + HELD_OUT_MAPS
        },
        "sha256": {
            str(p): digest(p)
            for p in [
                args.arena,
                args.pack / "scene.json",
                args.value,
                args.policy,
                Path(__file__),
                Path(filename),
                *[(Path(p)) for p, _ in args.snapshot],
                args.tablebase / "labels.py",
            ]
        },
        "models": {},
    }
    torch.manual_seed(args.seed)
    initial = torch.nn.Sequential(
        torch.nn.Linear(BASE_INPUTS, 64), torch.nn.ReLU(), torch.nn.Linear(64, 1)
    )
    for name, width in (("distance", BASE_INPUTS), ("routes", ROUTE_INPUTS)):
        model = torch.nn.Sequential(
            torch.nn.Linear(width, 64), torch.nn.ReLU(), torch.nn.Linear(64, 1)
        )
        with torch.no_grad():
            model[0].weight.copy_(
                torch.nn.functional.pad(initial[0].weight, (0, width - BASE_INPUTS))
            )
            model[0].bias.copy_(initial[0].bias)
            model[2].load_state_dict(initial[2].state_dict())
        optimizer = torch.optim.Adam(model.parameters(), lr=0.002)
        rng = np.random.default_rng(args.seed)
        ex = torch.from_numpy(x[:, :width])
        goal = torch.from_numpy(y / TIME_SCALE)
        ax = torch.from_numpy(ordinary_x[:, :width])
        observed = torch.from_numpy(ordinary_y / TIME_SCALE)
        for _ in range(args.epochs):
            order = rng.permutation(len(x) // 2)
            actual = np.resize(rng.permutation(len(ordinary_x)), len(order))
            for i in range(0, len(order), 128):
                a = torch.from_numpy(order[i : i + 128] * 2)
                b = torch.from_numpy(actual[i : i + 128])
                indices = torch.stack((a, a + 1), dim=1)
                predicted = model(ex[indices]).squeeze(-1)
                expected = goal[indices]
                huber = torch.nn.functional.smooth_l1_loss
                loss = huber(predicted, expected) + 3 * huber(
                    predicted[:, 1] - predicted[:, 0], expected[:, 1] - expected[:, 0]
                )
                loss += 0.35 * huber(model(ax[b]).flatten(), observed[b])
                optimizer.zero_grad()
                loss.backward()
                optimizer.step()
        result = {
            "exact": metrics(model, xt, yt, width, True),
            "played": metrics(model, validation_x, validation_y, width),
        }
        report["models"][name] = result
        hidden, output = model[0], model[2]
        head = {
            "routes": name == "routes",
            "bias": float(output.bias.detach()[0]),
            "hidden": [
                {"weights": w.tolist(), "bias": float(b), "output": float(o)}
                for w, b, o in zip(
                    hidden.weight.detach(),
                    hidden.bias.detach(),
                    output.weight.detach()[0],
                    strict=True,
                )
            ],
        }
        write_json(args.out / f"{name}.json", {**parent, "finish_time": head})
        print(name, result, flush=True)
    write_json(args.out / "report.json", report)


if __name__ == "__main__":
    main()
