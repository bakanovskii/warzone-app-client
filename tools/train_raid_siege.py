#!/usr/bin/env python3
"""Fit the siege forecaster against legal continuations on disjoint PvP layouts."""

import argparse
import json
from collections import Counter, defaultdict
from itertools import combinations
from pathlib import Path

import torch
from torch import nn
from torch.nn import functional as F
from train_raid_patterns import compressed_rows, digest, write_json


def load_split(path):
    features, labels, layouts, nodes, bots = [], [], [], [], []
    for shard in sorted(path.glob("*.jsonl.gz")):
        for row in compressed_rows(shard):
            for sample in row.get("samples", ()):
                entry, outcome = sample["input"], sample["label"]
                stars = round(entry[2] * 3)
                features.append(entry)
                labels.append(
                    (
                        outcome["headquarters_lost"],
                        outcome["payable_stars"] > stars and outcome["headquarters_lost"],
                    )
                )
                layouts.append(row["base"])
                nodes.append((row["raid"], row["step"], entry[3]))
                bots.append(row["bot_base"])
    if not features:
        raise ValueError(f"No siege samples in {path}")
    counts = Counter(layouts)
    weights = torch.tensor([1 / counts[base] for base in layouts])
    return {
        "x": torch.tensor(features),
        "y": torch.tensor(labels, dtype=torch.float32),
        "weights": weights / weights.mean(),
        "layouts": layouts,
        "nodes": nodes,
        "bots": bots,
    }


def report(split, probabilities, prior, baseline, examples=None):
    if examples is None:
        examples = list(range(len(probabilities)))
    if not examples:
        return None
    counts = Counter(split["layouts"][i] for i in examples)
    weights = torch.tensor([1 / counts[split["layouts"][i]] for i in examples])
    weights /= weights.sum()
    target, prediction = split["y"][examples], probabilities[examples]

    def brier(errors):
        return (errors.square() * weights[:, None]).sum(0).tolist()

    safe = (prediction <= 0.1).all(1)
    positive = target[:, 1] > 0
    nodes = defaultdict(list)
    for i in examples:
        nodes[split["nodes"][i]].append(i)
    comparisons = Counter()
    baseline_comparisons = Counter()
    for indices in nodes.values():
        for first, second in combinations(indices, 2):
            correct = float(split["y"][first, 1] - split["y"][second, 1])
            if correct == 0:
                continue
            margin = float(probabilities[first, 1] - probabilities[second, 1])
            baseline_margin = float(baseline[first, 1] - baseline[second, 1])
            for tally, difference in (
                (comparisons, margin),
                (baseline_comparisons, baseline_margin),
            ):
                tally[
                    "correct" if correct * difference > 0 else "wrong" if difference else "tie"
                ] += 1
    return {
        "samples": len(examples),
        "layouts": len(counts),
        "label_counts": target.sum(0).int().tolist(),
        "brier": brier(prediction - target),
        "prior_brier": brier(prior - target),
        "baseline_brier": brier(baseline[examples] - target),
        "safe_below_point_one": int(safe.sum()),
        "successful_sieges_below_point_one": int((safe & positive).sum()),
        "headquarters_lost_below_point_one": int((safe & (target[:, 0] > 0)).sum()),
        "paired_replies": dict(comparisons),
        "baseline_paired_replies": dict(baseline_comparisons),
    }


def fit(args):
    torch.manual_seed(args.seed)
    torch.set_num_threads(2)
    train, validation, test = map(load_split, (args.train, args.validation, args.test))
    memberships = [set(split["layouts"]) for split in (train, validation, test)]
    if any(a & b for a, b in combinations(memberships, 2)):
        raise ValueError("A layout occurs in more than one split")
    values, labels, weights = (train[k] for k in ("x", "y", "weights"))
    prior = (labels * weights[:, None]).mean(0)
    center = values.mean(0)
    scale = values.std(0, unbiased=False).clamp_min(0.1)
    model = nn.Sequential(nn.Linear(values.shape[1], 48), nn.ReLU(), nn.Linear(48, 2))
    global_fields = 8
    with torch.random.fork_rng(devices=[]):
        baseline = nn.Sequential(nn.Linear(global_fields, 48), nn.ReLU(), nn.Linear(48, 2))
    optimizer = torch.optim.AdamW(model.parameters(), lr=0.0015, weight_decay=0.012)
    baseline_optimizer = torch.optim.AdamW(baseline.parameters(), lr=0.0015, weight_decay=0.012)
    best = None
    baseline_best = None
    epochs = []
    for epoch in range(1, args.epochs + 1):
        for indices in torch.randperm(len(values)).split(64):
            normalized = (values[indices] - center) / scale
            for prediction, step in (
                (model(normalized), optimizer),
                (baseline(normalized[:, :global_fields]), baseline_optimizer),
            ):
                loss = F.binary_cross_entropy_with_logits(
                    prediction, labels[indices], reduction="none"
                )
                loss = ((loss[:, 0] * 0.35 + loss[:, 1]) * weights[indices]).mean()
                step.zero_grad()
                loss.backward()
                step.step()
        with torch.no_grad():
            normalized = (validation["x"] - center) / scale
            estimate = model(normalized).sigmoid()
            global_estimate = baseline(normalized[:, :global_fields]).sigmoid()
            quality = report(validation, estimate, prior, global_estimate)
            score = quality["brier"][1]
            baseline_score = quality["baseline_brier"][1]
            epochs.append({"epoch": epoch, "validation": quality})
            if best is None or score < best[0]:
                best = (
                    score,
                    epoch,
                    {name: data.clone() for name, data in model.state_dict().items()},
                )
            if baseline_best is None or baseline_score < baseline_best[0]:
                baseline_best = (
                    baseline_score,
                    epoch,
                    {name: data.clone() for name, data in baseline.state_dict().items()},
                )
    model.load_state_dict(best[2])
    baseline.load_state_dict(baseline_best[2])
    args.out.mkdir(parents=True, exist_ok=True)
    with torch.no_grad():
        actual = model((test["x"] - center) / scale).sigmoid()
        global_actual = baseline(((test["x"] - center) / scale)[:, :global_fields]).sigmoid()
        first, _, last = model
        weight = first.weight / scale[None, :]
        bias = first.bias - weight @ center
        fused = last(F.linear(test["x"], weight, bias).relu()).sigmoid()
        torch.testing.assert_close(fused, actual, atol=1e-5, rtol=0)
        serialized = {
            "hidden": [
                {"weights": w, "bias": b, "output": o}
                for w, b, o in zip(
                    weight.tolist(), bias.tolist(), last.weight.T.tolist(), strict=True
                )
            ],
            "output_bias": last.bias.tolist(),
        }
    value = json.loads(args.value.read_text())
    value["pvp_siege_head"] = serialized
    write_json(args.out / "value.json", value)
    result = {
        "selected_epoch": best[1],
        "baseline_epoch": baseline_best[1],
        "train_samples": len(values),
        "train_layouts": len(memberships[0]),
        "test": report(test, actual, prior, global_actual),
        "player_test": report(
            test, actual, prior, global_actual, [i for i, bot in enumerate(test["bots"]) if not bot]
        ),
        "seed": args.seed,
        "epochs": epochs,
        "source_value": digest(args.value),
        "inputs": {
            str(path): digest(path / "run.json")
            for path in (args.train, args.validation, args.test)
        },
    }
    write_json(args.out / "fit.json", result)
    print(json.dumps({key: value for key, value in result.items() if key != "epochs"}, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("train", "validation", "test", "value", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=4122026)
    parser.add_argument("--epochs", type=int, default=60)
    args = parser.parse_args()
    if args.epochs < 1:
        parser.error("--epochs must be positive")
    fit(args)


if __name__ == "__main__":
    main()
