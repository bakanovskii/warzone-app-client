#!/usr/bin/env python3
"""Fit a PvP leaf value from complete trajectories of a frozen defence policy."""

import argparse
import gzip
import json
import os
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import torch
from run_self_play import digest, write_json
from torch.nn import functional as F
from train_pvp_value import BASE, PATCH, Value, checkpoint

WIDTH = BASE + 16
SEED = 20261205


@dataclass
class Position:
    base: np.ndarray
    prior: np.ndarray
    patches: np.ndarray
    groups: np.ndarray
    stars: int
    weight: float


def load_panel(run, group, controller, manifest):
    starts = {}
    for host, settings in manifest[group].items():
        path = run / f"{group}-{host}.jsonl"
        if digest(path) != settings["sha256"]:
            raise ValueError(f"{path} differs from the frozen starts")
        for line in path.read_text().splitlines():
            row = json.loads(line)
            if row["raid"] in starts:
                raise ValueError(f"Duplicated raid {row['raid']}")
            starts[row["raid"]] = row["base"]
    expected = set(starts)
    weights = Counter(starts.values())
    stats = Counter()
    positions = []
    for host, settings in manifest[group].items():
        files = sorted((run / f"{group}-{controller}-{host}-results").glob("*.jsonl.gz"))
        if len(files) != settings["starts"]:
            raise ValueError(f"Incomplete trajectories for {group}/{controller}/{host}")
        for path in files:
            with gzip.open(path, "rt") as source:
                (row,) = map(json.loads, source)
            expected.remove(row["raid"])
            if row["matched"] != (controller == "matched"):
                raise ValueError(f"Unexpected controller in {path}")
            for record in row["games"].values():
                stats["games"] += 1
                payout = record["outcome"]["payout"]
                frames = record["positions"]
                if payout is None:
                    if frames:
                        raise ValueError(f"Unsettled game with labelled positions in {path}")
                    continue
                if not frames:
                    raise ValueError(f"Missing settled positions in {path}")
                stats["settled"] += 1
                weight = 1 / (len(frames) * weights[starts[row["raid"]]])
                for frame in frames:
                    base = np.asarray(frame["base"], dtype=np.float32)
                    prior = np.asarray(frame["prior"], dtype=np.float32)
                    patches = np.asarray(
                        [patch["data"] for patch in frame["patches"]], dtype=np.uint8
                    ).reshape(-1, PATCH)
                    groups = np.asarray(
                        [patch["group"] for patch in frame["patches"]], dtype=np.int8
                    )
                    if (
                        base.shape != (WIDTH,)
                        or prior.shape != (4,)
                        or not np.isfinite(base).all()
                        or not np.isfinite(prior).all()
                        or not np.isclose(prior.sum(), 1)
                        or not 0 <= payout["stars"] < 4
                        or np.any((groups < 0) | (groups > 2))
                    ):
                        raise ValueError(f"Invalid native Value features in {path}")
                    positions.append(
                        Position(base, prior, patches, groups, payout["stars"], weight)
                    )
                    stats[frame["side"]] += 1
    if expected or not positions:
        raise ValueError(f"Missing {group}/{controller} trajectories")
    return positions, dict(stats, positions=len(positions)), set(starts.values())


def batch(rows, indices, device, spatial):
    selected = [rows[i] for i in indices]
    width = max((len(row.groups) for row in selected), default=0) if spatial else 0
    patches = np.zeros((len(selected), max(1, width), PATCH), dtype=np.uint8)
    groups = np.full((len(selected), max(1, width)), -1, dtype=np.int8)
    if spatial:
        for i, row in enumerate(selected):
            patches[i, : len(row.groups)] = row.patches
            groups[i, : len(row.groups)] = row.groups
    arrays = (
        np.stack([r.base for r in selected]),
        patches,
        groups,
        np.stack([r.prior for r in selected]),
        np.asarray([r.stars for r in selected], dtype=np.int64),
        np.asarray([r.weight for r in selected], dtype=np.float32),
    )
    return [torch.as_tensor(array, device=device) for array in arrays]


@torch.no_grad()
def measure(model, rows, device):
    loss_sum = weight_sum = predicted = 0.0
    for indices in np.array_split(np.arange(len(rows)), (len(rows) + 127) // 128):
        x, patches, groups, prior, stars, weights = batch(
            rows, indices, device, model.patch is not None
        )
        logits = prior.clamp_min(1e-12).log() + model(x, patches, groups)
        loss_sum += (F.cross_entropy(logits, stars, reduction="none") * weights).sum().item()
        weight_sum += weights.sum().item()
        predicted += (logits.argmax(-1).eq(stars) * weights).sum().item()
    return {"cross_entropy": loss_sum / weight_sum, "accuracy": predicted / weight_sum}


def fit(parent, training, validation, spatial, device):
    torch.manual_seed(SEED)
    order = np.random.default_rng(SEED)
    model = Value(spatial, WIDTH).to(device)
    with torch.no_grad():
        model.output.weight.zero_()
        model.output.bias.zero_()
    optimizer = torch.optim.AdamW(model.parameters(), lr=3e-4)
    history = [measure(model, validation, device)]
    best_loss = history[0]["cross_entropy"]
    selected, weights = 0, parent
    for epoch in range(1, 7):
        for indices in np.array_split(order.permutation(len(training)), (len(training) + 63) // 64):
            x, patches, groups, prior, stars, weight = batch(training, indices, device, spatial)
            residual = model(x, patches, groups)
            logits = prior.clamp_min(1e-12).log() + residual
            loss = F.cross_entropy(logits, stars, reduction="none") + 0.01 * residual.square().mean(
                -1
            )
            optimizer.zero_grad()
            ((loss * weight).sum() / weight.sum()).backward()
            optimizer.step()
        metrics = measure(model, validation, device)
        history.append(metrics)
        if metrics["cross_entropy"] < best_loss:
            selected = epoch
            best_loss = metrics["cross_entropy"]
            head = checkpoint(parent, model, parent["training_battles"])["pvp_head"]
            weights = {**parent, "pvp_objective_head": head}
        print(json.dumps({"epoch": epoch, **metrics}), flush=True)
    return weights, history, selected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", required=True, type=Path)
    parser.add_argument("--parent", required=True, type=Path)
    parser.add_argument("--device", default="cuda")
    parser.add_argument("--controller", choices=("matched", "control"))
    args = parser.parse_args()
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(2)
    torch.use_deterministic_algorithms(True)
    manifest = json.loads((args.run / "inputs.json").read_text())
    parent = json.loads(args.parent.read_text())
    if "pvp_head" not in parent or "pvp_objective_head" in parent:
        raise ValueError("Expected the frozen base PvP Value")
    validation, valid_stats, held = load_panel(args.run, "valid", "matched", manifest)
    for controller, variants in (("matched", ("flat", "spatial")), ("control", ("spatial",))):
        if args.controller is not None and controller != args.controller:
            continue
        training, train_stats, layouts = load_panel(args.run, "train", controller, manifest)
        if held & layouts:
            raise ValueError("Training and validation layouts overlap")
        for variant in variants:
            out = args.run / f"{controller}-{variant}"
            out.mkdir(exist_ok=True)
            print(
                f"{controller}-{variant}: {train_stats['positions']} training positions", flush=True
            )
            weights, history, selected = fit(
                parent, training, validation, variant == "spatial", args.device
            )
            write_json(out / "value.json", weights)
            write_json(
                out / "fit.json",
                {
                    "seed": SEED,
                    "device": args.device,
                    "parent": digest(args.parent),
                    "training": train_stats,
                    "validation": valid_stats,
                    "epochs": history,
                    "selected_epoch": selected,
                },
            )


if __name__ == "__main__":
    main()
