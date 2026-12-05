#!/usr/bin/env python3
"""Compare spatial inputs and certified actions on recorded battle trajectories."""

import argparse
import hashlib
import json
import subprocess
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from functools import partial
from itertools import islice
from pathlib import Path

import numpy as np
import torch
from run_self_play import digest
from train_self_play_policy import ENTITY_WIDTH, batches, policy_checkpoint, policy_loss, write_json

SPATIAL_WIDTH = ENTITY_WIDTH + 5 * 25 + 4


@dataclass
class Positions:
    features: np.ndarray
    visits: np.ndarray
    proof: np.ndarray
    lengths: np.ndarray
    depths: np.ndarray
    replies: np.ndarray

    def batches(self, order, width, weight=0):
        # Uniform support over certified actions gives several equivalent wins
        # a target without designating any unproved move as a proven loss.
        targets = self.visits
        if weight:
            active = np.repeat(self.depths > 0, self.lengths)
            targets = np.where(active, (1 - weight) * targets + weight * self.proof, targets)
        return batches((self.features[:, :width], targets, self.lengths), order)


def source_rows(path, limit):
    if path.suffix != ".zst":
        with path.open("rb") as rows:
            yield from islice(rows, limit)
        return
    with subprocess.Popen(["zstd", "-qdc", path], stdout=subprocess.PIPE) as reader:
        yield from islice(reader.stdout, limit)
        while reader.stdout.read(1 << 20):
            pass
        if reader.wait():
            raise ValueError(f"Could not read {path}")


def snapshot_source(path, count, pack_hash):
    snapshot = json.loads(path.read_text())
    root = path.parent.parent
    manifest = json.loads((root / "run.json").read_text())
    if (
        snapshot["format"] != "warzone-self-play-snapshot-v1"
        or manifest["pack_sha256"] != pack_hash
    ):
        raise ValueError(f"Input pack differs from recorded data in {path}")
    if count > snapshot["battles"]:
        raise ValueError(f"Insufficient battles in {path}")
    rows = []
    for shard in snapshot["shards"]:
        rows.extend(source_rows(root / shard, count - len(rows)))
        if len(rows) == count:
            break
    if len(rows) != count:
        raise ValueError(f"Incomplete snapshot {path}")
    return manifest["seed"], rows


def export(task, *, args):
    seed, games = task
    output = subprocess.check_output(
        [
            args.arena,
            "--reanalyze",
            args.pack,
            str(seed),
            str(args.teacher_budget),
            args.value,
            args.policy,
            "--spatial-policy",
        ],
        input=b"".join(games),
    )
    counts, layouts = Counter(), set()
    x, y, proofs, lengths, depths, replies = [], [], [], [], [], []
    for line, origin in zip(output.splitlines(), games, strict=True):
        battle, source = json.loads(line), json.loads(origin)
        if battle["format"] != "warzone-spatial-policy-positions-v1" or any(
            battle[k] != source[k] for k in ("battle_number", "objective", "variation", "layout")
        ):
            raise ValueError("Native output does not match the recorded battle")
        layouts.add(battle["layout"])
        counts[f"games_{battle['objective']}"] += 1
        for row in battle["positions"]:
            visits = np.array(row["visits"], dtype=np.float32)
            if len(visits) < 2:
                continue
            features = np.asarray(row["inputs"], dtype=np.float32)
            if (
                features.shape != (len(visits), SPATIAL_WIDTH)
                or visits.sum() != args.teacher_budget
            ):
                raise ValueError("Unexpected native spatial inputs or visit count")
            target = np.zeros(len(visits), dtype=np.float32)
            depth = 0
            certificate = row["proof"]
            if certificate:
                depth, indices = certificate["plies"], certificate["actions"]
                if (
                    depth not in (1, 3, 5)
                    or not indices
                    or len(set(indices)) != len(indices)
                    or not all(0 <= i < len(visits) for i in indices)
                ):
                    raise ValueError("Invalid proof target")
                target[indices] = 1 / len(indices)
                counts[f"proof_{depth}"] += 1
                counts[f"proof_{row['side']}"] += 1
                counts["replies"] += "reply" in row
                counts["teacher_missed_proof"] += not bool(target[visits.argmax()])
            x.append(features)
            y.append(visits / visits.sum())
            proofs.append(target)
            lengths.append(len(visits))
            depths.append(depth)
            replies.append("reply" in row)
    return (x, y, proofs, lengths, depths, replies), counts, layouts


def collect(sources, args, name):
    tasks, counts, layouts = [], Counter(), set()
    source_hashes = []
    columns = tuple([] for _ in range(6))
    for seed, rows in sources:
        source_hashes.append(
            {"seed": seed, "count": len(rows), "sha256": hashlib.sha256(b"".join(rows)).hexdigest()}
        )
        tasks.extend((seed, rows[i : i + 8]) for i in range(0, len(rows), 8))
    with ThreadPoolExecutor(args.jobs) as workers:
        for i, (group, totals, maps) in enumerate(
            workers.map(partial(export, args=args), tasks), 1
        ):
            for entire, block in zip(columns, group, strict=True):
                entire.extend(block)
            counts.update(totals)
            layouts.update(maps)
            if i % 24 == 0 or i == len(tasks):
                print(name, f"{i}/{len(tasks)}", dict(counts), flush=True)
    x, y, proof, lengths, depths, replies = columns
    data = Positions(
        np.concatenate(x),
        np.concatenate(y),
        np.concatenate(proof),
        np.asarray(lengths),
        np.asarray(depths),
        np.asarray(replies),
    )
    return data, {
        **counts,
        "positions": len(lengths),
        "actions": len(data.features),
        "layouts": sorted(layouts),
        "sources": source_hashes,
    }


def network(parent, width, hidden, seed):
    torch.manual_seed(seed)
    model = torch.nn.Sequential(
        torch.nn.Linear(width, hidden), torch.nn.ReLU(), torch.nn.Linear(hidden, 1, bias=False)
    )
    count = len(parent["hidden"])
    weights = torch.tensor([n["weights"] for n in parent["hidden"]])
    if count > hidden or weights.shape[1] != ENTITY_WIDTH:
        raise ValueError("Use the entity policy as the common starting point")
    with torch.no_grad():
        model[0].weight[:count].copy_(torch.nn.functional.pad(weights, (0, width - ENTITY_WIDTH)))
        model[0].bias[:count].copy_(torch.tensor([n["bias"] for n in parent["hidden"]]))
        model[2].weight.zero_()
        model[2].weight[0, :count].copy_(torch.tensor([n["output"] for n in parent["hidden"]]))
    return model


@torch.no_grad()
def assess(model, data, width):
    counts, mass = Counter(), Counter()
    i = 0
    for x, _, _, lengths in data.batches(np.arange(len(data.lengths)), width):
        for score in model(x).flatten().split(lengths.tolist()):
            depth = data.depths[counts["positions"]]
            if depth:
                target = torch.from_numpy(data.proof[i : i + len(score)] > 0)
                categories = ["all", str(depth)]
                if data.replies[counts["positions"]]:
                    categories.append("replies")
                for category in categories:
                    counts[category + "_total"] += 1
                    counts[category + "_top1"] += int(target[score.argmax()])
                    mass[category] += float(score.softmax(0)[target].sum())
            counts["positions"] += 1
            i += len(score)
    return {**counts, "mean_proof_mass": {k: v / counts[k + "_total"] for k, v in mass.items()}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--snapshot", required=True, nargs=2, action="append", metavar=("MANIFEST", "GAMES")
    )
    parser.add_argument(
        "--validation",
        required=True,
        nargs=3,
        action="append",
        metavar=("GAMES_JSONL", "SEED", "COUNT"),
    )
    parser.add_argument("--arena", type=Path, default=Path("target/release/examples/ai_arena"))
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--value", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--teacher-budget", type=int, default=64)
    parser.add_argument("--seed", type=int, default=30112711)
    parser.add_argument("--jobs", type=int, default=6)
    parser.add_argument("--epochs", type=int, default=5)
    args = parser.parse_args()
    if min(args.teacher_budget, args.jobs, args.epochs) < 1:
        parser.error("Use positive search and training budgets")
    pack_hash = digest(args.pack / "scene.json")
    training = [snapshot_source(Path(p), int(n), pack_hash) for p, n in args.snapshot]
    heldout = [(int(seed), list(source_rows(Path(p), int(n)))) for p, seed, n in args.validation]
    args.out.mkdir(parents=True)
    train, training_report = collect(training, args, "train")
    test, test_report = collect(heldout, args, "validation")
    if not set(training_report["layouts"]).isdisjoint(test_report["layouts"]):
        raise ValueError("Use whole separate layouts for validation")
    if not np.any(train.depths) or not np.any(test.depths):
        raise ValueError("No verified continuations for comparison")
    parent = json.loads(args.policy.read_text())
    torch.set_num_threads(2)
    report = {
        "train": training_report,
        "validation": test_report,
        "seed": args.seed,
        "epochs": args.epochs,
        "teacher_budget": args.teacher_budget,
        "sha256": {
            str(p): digest(p)
            for p in (args.arena, args.pack / "scene.json", args.policy, args.value, Path(__file__))
        },
        "variants": {
            "gen-001": assess(network(parent, ENTITY_WIDTH, 48, args.seed), test, ENTITY_WIDTH)
        },
    }
    variants = (
        ("entity-proof", ENTITY_WIDTH, 48, 0.6, 3),
        ("spatial-visits", SPATIAL_WIDTH, 96, 0, 8),
        ("spatial-proof", SPATIAL_WIDTH, 96, 0.6, 8),
    )
    battles = sum(len(rows) for _, rows in training)
    for name, width, hidden, proof_weight, version in variants:
        model = network(parent, width, hidden, args.seed)
        optimizer = torch.optim.Adam(model.parameters(), lr=0.00035)
        rng = np.random.default_rng(args.seed)
        for epoch in range(args.epochs):
            for x, y, owner, lengths in train.batches(
                rng.permutation(len(train.lengths)), width, proof_weight
            ):
                loss = policy_loss(model, x, y, owner, len(lengths))
                optimizer.zero_grad()
                loss.backward()
                optimizer.step()
            print(name, f"epoch {epoch + 1}/{args.epochs}", flush=True)
        result = assess(model, test, width)
        report["variants"][name] = {
            **result,
            "parameters": hidden * (width + 2),
            "proof_weight": proof_weight,
        }
        print(name, result, flush=True)
        write_json(args.out / f"{name}.json", policy_checkpoint(model, battles, width, version))
    write_json(args.out / "report.json", report)


if __name__ == "__main__":
    main()
