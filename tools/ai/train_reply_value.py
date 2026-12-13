#!/usr/bin/env python3
"""Fit matched value checkpoints on shallow and deep counterfactual replies."""

import argparse
import json
import subprocess
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from itertools import combinations
from pathlib import Path
from time import perf_counter

import numpy as np
import torch
from run_self_play import digest
from train_self_play_value import value_checkpoint, write_json
from train_spatial_policy import snapshot_source, source_rows


def export(task, args):
    seed, source = task
    started = perf_counter()
    result = subprocess.check_output(
        [
            args.arena,
            "--reanalyze",
            args.pack,
            str(seed),
            str(args.budget),
            args.value,
            args.policy,
            "--reply-value-screen" if args.screen else "--reply-value",
        ],
        input=b"".join(source),
    )
    rows = [json.loads(line) for line in result.splitlines()]
    for old, row in zip(source, rows, strict=True):
        game = json.loads(old)
        keys = ("battle_number", "objective", "variation", "layout")
        if (
            row["format"] != "warzone-reply-value-v1"
            or any(row[k] != game[k] for k in keys)
            or len(row["positions"]) != min(6, len(game["decisions"]))
        ):
            raise ValueError("Reply exports must match their recorded positions")
    return rows, perf_counter() - started


def collect(sources, path, args):
    jobs = [(seed, games[i : i + 12]) for seed, games in sources for i in range(0, len(games), 12)]
    rows, worker_time = [], 0.0
    started = perf_counter()
    with ThreadPoolExecutor(args.jobs) as pool:
        for i, (batch, duration) in enumerate(pool.map(partial(export, args=args), jobs), 1):
            rows.extend(batch)
            worker_time += duration
            if i % 20 == 0 or i == len(jobs):
                print(path.stem, f"{i}/{len(jobs)} batches", flush=True)
    wall_time = perf_counter() - started
    with (
        path.open("xb") as target,
        subprocess.Popen(["zstd", "-q1c"], stdin=subprocess.PIPE, stdout=target) as compressor,
    ):
        with compressor.stdin as stream:
            for row in rows:
                stream.write((json.dumps(row, separators=(",", ":")) + "\n").encode())
        if compressor.wait():
            raise RuntimeError(f"Could not compress {path}")
    return rows, {
        "battles": len(rows),
        "layouts": sorted({r["layout"] for r in rows}),
        "workers": args.jobs,
        "wall_seconds": wall_time,
        "sum_subprocess_wall_seconds": worker_time,
        "labels_sha256": digest(path),
    }


def cached_labels(cache, name, expected_report):
    labels = cache / f"{name}.jsonl.zst"
    if digest(labels) != expected_report["labels_sha256"]:
        raise ValueError(f"Cached {name} labels differ from the recorded hash")
    count = expected_report["battles"]
    rows = [json.loads(line) for line in source_rows(labels, count + 1)]
    if len(rows) != count or any(row["format"] != "warzone-reply-value-v1" for row in rows):
        raise ValueError(f"Invalid cached {name} labels")
    return rows


def datasets(rows, width):
    anchors, observed, pairs, scores = [], [], [], []
    reviewed = Counter()
    for game in rows:
        for row in game["positions"]:
            if row["target"] is not None:
                anchors.append(row["inputs"])
                observed.append(int(row["target"]))
            branches = row["branches"]
            if not branches:
                continue
            reviewed["positions_with_branches"] += 1
            reviewed["branch_evaluations"] += len(branches)
            reviewed["proofs_at_deep_budget"] += sum(
                a["evaluations"][1]["proof"] is not None for a in branches
            )
            reviewed["changed_first_reply"] += sum(
                a["evaluations"][0]["reply"] != a["evaluations"][1]["reply"] for a in branches
            )
            first, second = max(
                combinations(branches, 2),
                key=lambda pair: abs(
                    pair[0]["evaluations"][1]["value"] - pair[1]["evaluations"][1]["value"]
                ),
            )
            target = np.array(
                [[leg["value"] for leg in arm["evaluations"]] for arm in (first, second)]
            )
            if abs(target[0, 1] - target[1, 1]) < 0.18:
                continue
            reviewed["pairs_with_high_budget_margin"] += 1
            reviewed["high_budget_changes_preference"] += int(
                np.sign(target[0, 1] - target[1, 1]) != np.sign(target[0, 0] - target[1, 0])
            )
            reviewed[f"pairs_{game['objective']}_{row['side']}"] += 1
            pairs.append([first["inputs"], second["inputs"]])
            scores.append(target)
    x = torch.tensor(np.asarray(anchors, dtype=np.float32))
    y = torch.tensor(observed, dtype=torch.long)
    fork_x = torch.tensor(np.asarray(pairs, dtype=np.float32))
    fork_y = torch.tensor(np.asarray(scores, dtype=np.float32))
    if (
        x.shape != (len(y), width)
        or not len(y)
        or fork_x.shape != (len(fork_y), 2, width)
        or not len(fork_y)
        or not x.isfinite().all()
        or not fork_x.isfinite().all()
        or not fork_y.isfinite().all()
        or fork_y.abs().max() > 1.0001
    ):
        raise ValueError("Incomplete or invalid value-training data")
    return (x, y, fork_x, fork_y), dict(reviewed)


def model_from(checkpoint):
    hidden = checkpoint["hidden"]
    model = torch.nn.Sequential(
        torch.nn.Linear(len(hidden[0]["weights"]), len(hidden)),
        torch.nn.ReLU(),
        torch.nn.Linear(len(hidden), 3),
    )
    with torch.no_grad():
        model[0].weight.copy_(torch.tensor([n["weights"] for n in hidden]))
        model[0].bias.copy_(torch.tensor([n["bias"] for n in hidden]))
        model[2].weight.copy_(torch.tensor([n["output"] for n in hidden]).T)
        model[2].bias.copy_(torch.tensor(checkpoint["output_bias"]))
    return model


def expected(logits):
    p = logits.softmax(dim=-1)
    return p[..., 2] - p[..., 0]


@torch.no_grad()
def assess(network, data):
    x, y, alternatives, labels = data
    anchor = expected(network(x))
    estimate = expected(network(alternatives))
    difference = estimate[:, 0] - estimate[:, 1]
    shallow, deep = (labels[:, 0] - labels[:, 1]).T
    disagreement = shallow.sign() != deep.sign()
    right = difference.sign() == deep.sign()
    return {
        "ordinary_positions": len(x),
        "ordinary_mse": float((anchor - y).square().mean()),
        "reply_pairs": len(labels),
        "correct_pair_order": int(right.sum()),
        "disputed_pairs": int(disagreement.sum()),
        "correct_disputed_pair_order": int(right[disagreement].sum()),
        "reply_mse": float((estimate - labels[:, :, 1]).square().mean()),
    }


def train(parent, data, teacher, args):
    model = model_from(parent)
    x, y, positions, both_targets = data
    targets = both_targets[:, :, teacher]
    rng = torch.Generator().manual_seed(args.seed)
    optimizer = torch.optim.Adam(model.parameters(), lr=0.0003)
    for _ in range(args.epochs):
        pairs = torch.randperm(len(positions), generator=rng)
        anchor = torch.randperm(len(x), generator=rng).split(256)
        offsets = torch.arange(len(x)) % len(positions)
        for i, sample in enumerate(anchor):
            fork = pairs[offsets[i * 256 : i * 256 + len(sample)]]
            estimate = expected(model(positions[fork]))
            goal = targets[fork]
            loss = torch.nn.functional.cross_entropy(model(x[sample]), y[sample] + 1)
            loss += 0.5 * (estimate - goal).square().mean()
            loss += (
                0.75
                * ((estimate[:, 0] - estimate[:, 1]) - (goal[:, 0] - goal[:, 1])).square().mean()
            )
            optimizer.zero_grad()
            loss.backward()
            optimizer.step()
    return model


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arena", type=Path, required=True)
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--value", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--snapshot", nargs=2, action="append", required=True)
    parser.add_argument("--validation", nargs=3, action="append", required=True)
    parser.add_argument("--budget", type=int, default=32)
    parser.add_argument("--epochs", type=int, default=8)
    parser.add_argument("--jobs", type=int, default=6)
    parser.add_argument("--seed", type=int, default=30112741)
    parser.add_argument("--screen", action="store_true", help="Skip deep search for most near ties")
    parser.add_argument(
        "--reuse-labels", type=Path, help="Load matching labelled games from an earlier fit"
    )
    args = parser.parse_args()
    if min(args.budget, args.epochs, args.jobs) <= 0:
        parser.error("Counts must be positive")
    parent = json.loads(args.value.read_text())
    if parent["format"] != "warzone-self-play-value-v5":
        parser.error("Use the v5 value checkpoint that supplies the frozen unit encoder")
    args.out.mkdir(parents=True, exist_ok=True)
    pack = args.pack / "scene.json"
    pack_hash = digest(pack)
    inputs = {
        str(p): digest(p)
        for p in (
            args.arena,
            pack,
            args.value,
            args.policy,
            *[Path(p) for p, _ in args.snapshot],
            *[Path(p) for p, _, _ in args.validation],
        )
    }
    recipe = {
        "inputs": inputs,
        "snapshot": args.snapshot,
        "validation": args.validation,
        "budget": args.budget,
    }
    if args.screen:
        recipe["screen"] = True
    started = perf_counter()
    if args.reuse_labels:
        previous = json.loads((args.reuse_labels / "report.json").read_text())
        if recipe != previous.get("label_recipe"):
            parser.error("Cached labels use different inputs, budgets or game counts")
        train_report = previous["train"]
        test_report = previous["validation"]
        samples = cached_labels(args.reuse_labels, "train", train_report)
        checks = cached_labels(args.reuse_labels, "validation", test_report)
    else:
        learning = [snapshot_source(Path(p), int(count), pack_hash) for p, count in args.snapshot]
        heldout = [
            (int(seed), list(source_rows(Path(p), int(count))))
            for p, seed, count in args.validation
        ]
        samples, train_report = collect(learning, args.out / "train.jsonl.zst", args)
        checks, test_report = collect(heldout, args.out / "validation.jsonl.zst", args)
    if not set(train_report["layouts"]).isdisjoint(test_report["layouts"]):
        raise ValueError("Use disjoint training and validation layouts")
    width = len(parent["hidden"][0]["weights"])
    train_data, training_stats = datasets(samples, width)
    validation_data, validation_stats = datasets(checks, width)
    torch.set_num_threads(2)
    data_time = perf_counter() - started
    print("training", training_stats, "validation", validation_stats, flush=True)
    report = {
        "search_budgets": [args.budget, 4 * args.budget],
        "seed": args.seed,
        "epochs": args.epochs,
        "sha256": {**inputs, str(Path(__file__)): digest(Path(__file__))},
        "label_recipe": recipe,
        "labels_reused_from": str(args.reuse_labels) if args.reuse_labels else None,
        "train": {**train_report, **training_stats, "ordinary_positions": len(train_data[0])},
        "validation": {
            **test_report,
            **validation_stats,
            "ordinary_positions": len(validation_data[0]),
        },
        "models": {"gen-001": assess(model_from(parent), validation_data)},
        "data_wall_seconds": data_time,
    }
    for name, teacher in (("shallow", 0), ("deep", 1)):
        stage_start = perf_counter()
        model = train(parent, train_data, teacher, args)
        elapsed = perf_counter() - stage_start
        checkpoint = value_checkpoint(model, train_report["battles"], 5, width, parent)
        checkpoint["unit_encoder"] = parent["unit_encoder"]
        write_json(args.out / f"{name}.json", checkpoint)
        report["models"][name] = {**assess(model, validation_data), "fit_wall_seconds": elapsed}
        print(name, report["models"][name], flush=True)
    write_json(args.out / "report.json", report)


if __name__ == "__main__":
    main()
