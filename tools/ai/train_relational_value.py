#!/usr/bin/env python3
"""Train capacity-matched value checkpoints with or without directed combat pairs."""

import argparse
import json
import subprocess
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from pathlib import Path
from time import perf_counter

import numpy as np
import torch
from run_self_play import digest
from train_self_play_value import value_checkpoint, write_json
from train_spatial_policy import snapshot_source, source_rows

EDGE_WIDTH = 20
RELATION_WIDTH = 8


def export(task, *, args, width):
    seed, games = task
    native = [
        args.arena,
        "--reanalyze",
        args.pack,
        str(seed),
        "1",
        args.value,
        args.policy,
        "--value-relations",
    ]
    results = subprocess.check_output(native, input=b"".join(games)).splitlines()
    rows, layouts = [], set()
    for source, result in zip(games, results, strict=True):
        source, result = json.loads(source), json.loads(result)
        if any(
            result[k] != source[k] for k in ("battle_number", "objective", "layout", "variation")
        ):
            raise ValueError("Feature export does not correspond to the recorded battle")
        expected = 0 if source["attacker_value"] is None else min(6, len(source["decisions"]))
        if len(result["positions"]) != expected:
            raise ValueError(f"Incomplete training positions in battle {source['battle_number']}")
        layouts.add(result["layout"])
        for pos in result["positions"]:
            x = np.asarray(pos["base"], dtype=np.float32)
            edges = [
                np.asarray(team, dtype=np.float32).reshape(-1, EDGE_WIDTH)
                for team in pos["relations"]
            ]
            if x.shape != (width,) or len(edges) != 2 or pos["target"] not in (-1, 0, 1):
                raise ValueError("Invalid value features or target")
            rows.append((x, int(pos["target"]), edges))
    return rows, layouts


def dataset(sources, args, width, label):
    tasks = [(seed, rows[i : i + 48]) for seed, rows in sources for i in range(0, len(rows), 48)]
    positions, layouts = [], set()
    with ThreadPoolExecutor(args.jobs) as pool:
        for i, (rows, maps) in enumerate(
            pool.map(partial(export, args=args, width=width), tasks), 1
        ):
            positions.extend(rows)
            layouts.update(maps)
            if i % 60 == 0 or i == len(tasks):
                print(label, f"{i}/{len(tasks)} batches", flush=True)
    maximum = max(len(team) for _, _, edges in positions for team in edges)
    x = np.empty((len(positions), width), np.float32)
    y = np.empty(len(positions), np.int64)
    pairs = np.zeros((len(positions), 2, max(maximum, 1), EDGE_WIDTH), np.float32)
    counts = np.zeros((len(positions), 2), np.int32)
    for i, (base, target, edges) in enumerate(positions):
        x[i], y[i] = base, target
        for side, team in enumerate(edges):
            pairs[i, side, : len(team)] = team
            counts[i, side] = len(team)
    if not np.isfinite(x).all() or not np.isfinite(pairs).all():
        raise ValueError("Non-finite position features")
    return tuple(map(torch.from_numpy, (x, pairs, counts, y))), {
        "positions": len(y),
        "max_directed_pairs_per_side": int(maximum),
        "mean_directed_pairs": float(counts.sum(axis=1).mean()),
        "layouts": sorted(layouts),
    }


class Value(torch.nn.Module):
    def __init__(self, parent, relations, width_control):
        super().__init__()
        hidden = parent["hidden"]
        width = len(hidden[0]["weights"])
        channels = 4 * RELATION_WIDTH if relations else 0
        self.encoder = torch.nn.Linear(EDGE_WIDTH, RELATION_WIDTH) if relations else None
        head_width = len(hidden) if relations else width_control
        self.head = torch.nn.Sequential(
            torch.nn.Linear(width + channels, head_width),
            torch.nn.ReLU(),
            torch.nn.Linear(head_width, 3),
        )
        with torch.no_grad():
            self.head[0].weight[: len(hidden), :width].copy_(
                torch.tensor([n["weights"] for n in hidden])
            )
            self.head[0].bias[: len(hidden)].copy_(torch.tensor([n["bias"] for n in hidden]))
            self.head[0].weight[:, width:].zero_()
            self.head[2].weight[:, : len(hidden)].copy_(
                torch.tensor([n["output"] for n in hidden]).T
            )
            self.head[2].weight[:, len(hidden) :].zero_()
            self.head[2].bias.copy_(torch.tensor(parent["output_bias"]))

    def forward(self, base, pairs, counts):
        if self.encoder is not None:
            available = torch.arange(pairs.shape[-2], device=base.device) < counts.unsqueeze(-1)
            encoded = self.encoder(pairs).relu() * available.unsqueeze(-1)
            mean = encoded.sum(dim=2) / counts.clamp_min(1).unsqueeze(-1)
            pooled = torch.cat((mean, encoded.amax(dim=2)), dim=-1).flatten(start_dim=1)
            base = torch.cat((base, pooled), dim=1)
        return self.head(base)


@torch.no_grad()
def assess(model, data):
    x, pairs, counts, target = data
    loss, squared, correct = 0.0, 0.0, 0
    for batch in torch.arange(len(x)).split(1024):
        prediction = model(x[batch], pairs[batch], counts[batch])
        actual = target[batch]
        p = prediction.softmax(-1)
        squared += (p[:, 2] - p[:, 0] - actual).square().sum().item()
        loss += torch.nn.functional.cross_entropy(prediction, actual + 1, reduction="sum").item()
        correct += (prediction.argmax(-1) == actual + 1).sum().item()
    return {
        "positions": len(target),
        "cross_entropy": loss / len(target),
        "mse": squared / len(target),
        "correct_class": correct,
    }


def fit(parent, train, test, args, relations, width, name):
    torch.manual_seed(args.seed)
    model = Value(parent, relations, width)
    batch_order = torch.Generator().manual_seed(args.seed)
    x, edges, counts, y = train
    optimizer = torch.optim.Adam(model.parameters(), lr=0.00025)
    for epoch in range(args.epochs):
        for batch in torch.randperm(len(y), generator=batch_order).split(256):
            output = model(x[batch], edges[batch], counts[batch])
            loss = torch.nn.functional.cross_entropy(output, y[batch] + 1)
            optimizer.zero_grad()
            loss.backward()
            optimizer.step()
        print(name, f"epoch {epoch + 1}/{args.epochs}", flush=True)
    report = assess(model, test)
    report["trainable_parameters"] = sum(p.numel() for p in model.parameters())
    return model, report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arena", type=Path, required=True)
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--value", type=Path, required=True)
    parser.add_argument("--snapshot", nargs=2, action="append", required=True)
    parser.add_argument("--validation", nargs=3, action="append", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--epochs", type=int, default=6)
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--seed", type=int, default=30112771)
    args = parser.parse_args()
    if min(args.epochs, args.jobs) < 1:
        parser.error("Use positive job and epoch counts")
    parent = json.loads(args.value.read_text())
    if parent["format"] != "warzone-self-play-value-v5":
        parser.error("Expected the resident v5 value checkpoint")
    args.out.mkdir(parents=True)
    torch.set_num_threads(min(args.jobs, 3))
    pack = args.pack / "scene.json"
    pack_hash = digest(pack)
    width = len(parent["hidden"][0]["weights"])
    starting = perf_counter()
    sources = [snapshot_source(Path(path), int(count), pack_hash) for path, count in args.snapshot]
    holdout = [
        (int(seed), list(source_rows(Path(path), int(count))))
        for path, seed, count in args.validation
    ]
    train, train_report = dataset(sources, args, width, "train")
    test, test_report = dataset(holdout, args, width, "validation")
    if not set(train_report["layouts"]).isdisjoint(test_report["layouts"]):
        raise ValueError("Validation needs distinct scenario layouts")
    report = {
        "source_sha256": {
            str(p): digest(p)
            for p in (
                args.arena,
                pack,
                args.policy,
                args.value,
                Path(__file__),
                *[Path(p) for p, _ in args.snapshot],
                *[Path(p) for p, _, _ in args.validation],
            )
        },
        "train": train_report,
        "validation": test_report,
        "train_sources": args.snapshot,
        "validation_sources": args.validation,
        "epochs": args.epochs,
        "seed": args.seed,
        "export_seconds": perf_counter() - starting,
        "models": {"gen-001": assess(Value(parent, False, len(parent["hidden"])), test)},
    }
    for name, relations in (("control", False), ("relations", True)):
        started = perf_counter()
        model, metrics = fit(parent, train, test, args, relations, 42, name)
        checkpoint = value_checkpoint(
            model.head,
            sum(len(rows) for _, rows in sources),
            8 if relations else 5,
            model.head[0].in_features,
            parent,
        )
        checkpoint["unit_encoder"] = parent["unit_encoder"]
        if model.encoder is not None:
            checkpoint["relation_encoder"] = [
                {"weights": weights, "bias": bias}
                for weights, bias in zip(
                    model.encoder.weight.detach().tolist(),
                    model.encoder.bias.detach().tolist(),
                    strict=True,
                )
            ]
        write_json(args.out / f"{name}.json", checkpoint)
        report["models"][name] = {**metrics, "fit_seconds": perf_counter() - started}
        print(name, report["models"][name], flush=True)
    write_json(args.out / "report.json", report)


if __name__ == "__main__":
    main()
