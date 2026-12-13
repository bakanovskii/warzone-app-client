#!/usr/bin/env python3
"""Fit two PvP value heads to the same settled native self-play positions."""

import argparse
import json
import os
import subprocess
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
from time import perf_counter

import numpy as np
import torch
from run_self_play import digest, write_json

BASE = 119
PATCH = 494
GROUPS = 3
HONOR = (-100, 33, 67, 100)


def cut(path):
    snapshot = json.loads(path.read_text())
    run = json.loads((path.parent.parent / "run.json").read_text())
    if snapshot["objective"] != "pvp" or run["objective"] != "pvp":
        raise ValueError(f"{path} is not a PvP snapshot")
    return run["seed"], snapshot["battles"], [path.parent.parent / p for p in snapshot["shards"]]


def replay(args, seed, checkpoint):
    return [
        args.arena,
        "--reanalyze",
        args.pack,
        str(seed),
        "1",
        checkpoint,
        args.policy,
        "--pvp-value",
    ]


def pack_rows(rows):
    base = np.asarray([row["base"] for row in rows], dtype=np.float32)
    if not rows:
        base = base.reshape(0, BASE)
    if base.shape != (len(rows), BASE) or not np.isfinite(base).all():
        raise ValueError("Invalid native base features")
    width = max((len(row["patches"]) for row in rows), default=0)
    patches = np.zeros((len(rows), width, PATCH), dtype=np.uint8)
    groups = np.full((len(rows), width), -1, dtype=np.int8)
    for i, row in enumerate(rows):
        for j, patch in enumerate(row["patches"]):
            if not 0 <= patch["group"] < GROUPS or len(patch["data"]) != PATCH:
                raise ValueError("Invalid native map patch")
            patches[i, j] = patch["data"]
            groups[i, j] = patch["group"]
    return base, patches, groups


def export_shard(args, seed, source, destination):
    if destination.exists():
        return destination
    with ExitStack() as stack:
        archive = stack.enter_context(
            subprocess.Popen(["zstd", "-qdc", source], stdout=subprocess.PIPE)
        )
        native = stack.enter_context(
            subprocess.Popen(
                replay(args, seed, args.parent), stdin=archive.stdout, stdout=subprocess.PIPE
            )
        )
        archive.stdout.close()
        positions, labels, layouts, battles, settled = [], [], set(), 0, 0
        for record in native.stdout:
            row = json.loads(record)
            battles += 1
            payout = row["payout"]
            if payout is None:
                if row["positions"]:
                    raise ValueError(f"Unsettled game has PvP outcome labels in {source}")
                continue
            if payout["honor"] != HONOR[payout["stars"]] or not 1 <= len(row["positions"]) <= 6:
                raise ValueError(f"Incomplete PvP value record in {source}")
            positions.extend(row["positions"])
            labels.extend([payout["stars"]] * len(row["positions"]))
            layouts.add(row["layout"])
            settled += 1
        if native.wait() or archive.wait():
            raise RuntimeError(f"Native PvP feature export failed for {source}")
    base, patches, groups = pack_rows(positions)
    temporary = destination.with_suffix(".tmp")
    with temporary.open("wb") as stream:
        np.savez_compressed(
            stream,
            base=base,
            patches=patches,
            groups=groups,
            labels=np.asarray(labels, dtype=np.int64),
            layouts=sorted(layouts),
            battles=battles,
            settled=settled,
        )
    temporary.replace(destination)
    return destination


def dataset(args, snapshot, name):
    seed, expected, sources = cut(snapshot)
    features = args.out / "features"
    features.mkdir(exist_ok=True)
    destinations = [features / f"{name}-{p.parent.name}-settled.npz" for p in sources]
    with ThreadPoolExecutor(args.jobs) as pool:
        futures = [
            pool.submit(export_shard, args, seed, source, destination)
            for source, destination in zip(sources, destinations, strict=True)
        ]
        batches, layouts, battles, settled, stars = [], set(), 0, 0, Counter()
        for i, future in enumerate(futures, 1):
            with np.load(future.result(), allow_pickle=False) as data:
                arrays = [
                    torch.from_numpy(data[key]) for key in ("base", "patches", "groups", "labels")
                ]
                if len(arrays[-1]):
                    batches.append(arrays)
                settled += int(data["settled"])
                layouts.update(data["layouts"].tolist())
                battles += int(data["battles"])
                stars.update(Counter(arrays[-1].tolist()))
            print(
                f"{name} features {i}/{len(futures)} ({settled:,} settled of {battles:,} games)",
                flush=True,
            )
    if battles != expected:
        raise ValueError(f"{snapshot}: expected {expected} games, got {battles}")
    if not batches:
        raise ValueError(f"{snapshot}: no officially settled games")
    return batches, {
        "battles": settled,
        "source_battles": battles,
        "positions": sum(stars.values()),
        "layouts": sorted(layouts),
        "stars": dict(stars),
    }


class Value(torch.nn.Module):
    def __init__(self, spatial, base_width=BASE):
        super().__init__()
        embedding = 24 if spatial else 0
        self.patch = torch.nn.Linear(PATCH, embedding) if spatial else None
        self.hidden = torch.nn.Linear(base_width + 2 * GROUPS * embedding, 128 if spatial else 32)
        self.output = torch.nn.Linear(self.hidden.out_features, len(HONOR))

    def forward(self, base, patches, groups):
        if self.patch is not None:
            encoded = self.patch(patches.float() / 16).relu()
            pooled = []
            for group in range(GROUPS):
                mask = (groups == group).unsqueeze(-1)
                group_values = encoded * mask
                pooled.extend(
                    (
                        group_values.sum(dim=1) / mask.sum(dim=1).clamp_min(1),
                        group_values.amax(dim=1),
                    )
                )
            base = torch.cat([base, *pooled], dim=1)
        return self.output(self.hidden(base).relu())


@torch.no_grad()
def metrics(model, validation):
    total, loss, hits, honor_error = 0, 0.0, 0, 0.0
    payouts = torch.tensor(HONOR, dtype=torch.float32)
    for base, patches, groups, labels in validation:
        for rows in torch.arange(len(labels)).split(256):
            actual = labels[rows]
            logits = model(base[rows], patches[rows], groups[rows])
            loss += torch.nn.functional.cross_entropy(logits, actual, reduction="sum").item()
            hits += (logits.argmax(dim=-1) == actual).sum().item()
            honor_error += ((logits.softmax(dim=-1) @ payouts) - payouts[actual]).abs().sum().item()
            total += len(rows)
    return {
        "positions": total,
        "cross_entropy": loss / total,
        "accuracy": hits / total,
        "honor_mae": honor_error / total,
    }


def checkpoint(parent, model, battles):
    if model.patch is None:
        patches = []
    else:
        patches = [
            {"weights": row, "bias": bias}
            for row, bias in zip(
                model.patch.weight.tolist(), model.patch.bias.tolist(), strict=True
            )
        ]
    hidden = [
        {"weights": row, "bias": bias, "output": out}
        for row, bias, out in zip(
            model.hidden.weight.tolist(),
            model.hidden.bias.tolist(),
            model.output.weight.T.tolist(),
            strict=True,
        )
    ]
    return {
        **parent,
        "training_battles": battles,
        "pvp_head": {
            "spatial": patches,
            "hidden": hidden,
            "output_bias": model.output.bias.tolist(),
        },
    }


@torch.no_grad()
def verify_native(args, model, path):
    seed, _, files = cut(args.validation)
    with subprocess.Popen(["zstd", "-qdc", files[0]], stdout=subprocess.PIPE) as archive:
        preview = b"".join(archive.stdout.readline() for _ in range(12))
        for _ in archive.stdout:
            pass
        if archive.wait():
            raise RuntimeError("Could not read the PvP validation records")
    result = subprocess.check_output(replay(args, seed, path), input=preview)
    rows = [position for line in result.splitlines() for position in json.loads(line)["positions"]]
    inputs = tuple(map(torch.from_numpy, pack_rows(rows)))
    native = np.asarray([row["native_prediction"] for row in rows])
    delta = np.abs(model(*inputs).softmax(dim=-1).numpy() - native).max().item()
    if not np.isfinite(delta) or delta > 0.0001:
        raise ValueError(f"Native PvP value prediction differs by {delta}")
    return {"positions": len(rows), "max_probability_error": delta}


def fit(args, parent, train, validation, battles, name):
    path = args.out / f"{name}.json"
    report_path = args.out / f"{name}-training.json"
    if path.exists() and report_path.exists():
        saved = json.loads(report_path.read_text())
        if digest(path) != saved["checkpoint_sha256"]:
            raise ValueError(f"Checkpoint changed for {name}")
        return saved
    torch.manual_seed(args.seed)
    order = torch.Generator().manual_seed(args.seed)
    model = Value(spatial=name == "spatial")
    optimizer = torch.optim.AdamW(model.parameters(), lr=args.learning_rate)
    started = perf_counter()
    details = []
    for epoch in range(1, args.epochs + 1):
        model.train()
        for i in torch.randperm(len(train), generator=order):
            base, patches, groups, labels = train[i]
            for rows in torch.randperm(len(labels), generator=order).split(256):
                optimizer.zero_grad(set_to_none=True)
                logits = model(base[rows], patches[rows], groups[rows])
                loss = torch.nn.functional.cross_entropy(logits, labels[rows])
                loss.backward()
                optimizer.step()
        model.eval()
        details.append(metrics(model, validation))
        print(f"{name} epoch {epoch}: {details[-1]}", flush=True)
    write_json(path, checkpoint(parent, model, battles))
    summary = {
        "parameters": sum(p.numel() for p in model.parameters()),
        "fit_seconds": perf_counter() - started,
        "validation": details,
        "native_parity": verify_native(args, model, path),
        "checkpoint_sha256": digest(path),
    }
    write_json(report_path, summary)
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arena", type=Path, required=True)
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--snapshot", type=Path, required=True)
    parser.add_argument("--validation", type=Path, required=True)
    parser.add_argument("--parent", type=Path, required=True)
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--epochs", type=int, default=6)
    parser.add_argument("--jobs", type=int, default=min(4, len(os.sched_getaffinity(0))))
    parser.add_argument("--threads", type=int, default=min(4, len(os.sched_getaffinity(0))))
    parser.add_argument("--seed", type=int, default=41201504)
    parser.add_argument("--learning-rate", type=float, default=0.0007)
    args = parser.parse_args()
    if min(args.epochs, args.jobs, args.threads) < 1 or args.learning_rate <= 0:
        parser.error("Use positive epochs, worker counts and learning rate.")

    args.out.mkdir(parents=True, exist_ok=True)
    spec = {
        "inputs_sha256": {
            str(path): digest(path)
            for path in (
                args.arena,
                args.pack / "scene.json",
                args.snapshot,
                args.validation,
                args.parent,
                args.policy,
                Path(__file__),
            )
        },
        "seed": args.seed,
        "epochs": args.epochs,
        "learning_rate": args.learning_rate,
        "torch_version": torch.__version__,
        "threads": args.threads,
    }
    spec["corpus_sha256"] = {
        str(path): digest(path)
        for snapshot in (args.snapshot, args.validation)
        for path in [snapshot.parent.parent / "run.json", *cut(snapshot)[2]]
    }
    manifest = args.out / "inputs.json"
    if manifest.exists() and json.loads(manifest.read_text()) != spec:
        raise ValueError("PvP training inputs changed. Choose a new output directory.")
    write_json(manifest, spec)
    torch.set_num_threads(args.threads)
    parent = json.loads(args.parent.read_text())
    train, train_info = dataset(args, args.snapshot, "train")
    validation, validation_info = dataset(args, args.validation, "validation")
    if not set(train_info["layouts"]).isdisjoint(validation_info["layouts"]):
        raise ValueError("Hold out entire PvP layouts during training.")
    summary = {**spec, "train": train_info, "validation": validation_info}
    for name in ("compact", "spatial"):
        summary[name] = fit(args, parent, train, validation, train_info["battles"], name)
    write_json(args.out / "result.json", summary)


if __name__ == "__main__":
    main()
