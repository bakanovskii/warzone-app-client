#!/usr/bin/env python3
"""Fit the local PvP move ranker to scores from the full tactical search."""

import argparse
import json
from dataclasses import dataclass
from itertools import combinations
from pathlib import Path

import numpy as np


@dataclass
class Positions:
    inputs: np.ndarray
    scores: np.ndarray
    groups: list[slice]
    layouts: set[str]
    outcome_positions: int


def rank_inputs(units, candidate):
    # Match lab_rank_inputs in client/src/battle/ai/lab/ranker.rs.
    plan = candidate["plan"]
    inputs = [*candidate["features"], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
    if plan is None:
        return inputs
    if "Move" in plan:
        actor = units[plan["Move"][0]]
        inputs[7] = 1.0
    else:
        actor_idx, target_idx, _ = plan["Attack"]
        actor, target = units[actor_idx], units[target_idx]
        inputs[8] = 1.0
        inputs[12] = target["hp"] / max(target["hp_max"], 1)
        inputs[13] = target["attack"] / 8
    inputs[9] = actor["hp"] / max(actor["hp_max"], 1)
    inputs[10] = actor["attack"] / 8
    inputs[11] = actor["distance"] / 8
    return inputs


def load_positions(paths, suite, checkpoint, context, outcome_weight=0):
    inputs, scores, groups, layouts = [], [], [], set()
    outcome_positions = 0
    allowed_suites = {"train", "curriculum"} if suite == "train" else {suite}
    for path in paths:
        with path.open(encoding="utf-8") as source:
            for line in source:
                raid = json.loads(line)
                if (
                    raid["format"] != "warzone-lab-dataset-v1"
                    or raid["suite"] not in allowed_suites
                    or raid.get("branch_limit") is not None
                    or raid.get("checkpoint") != checkpoint
                ):
                    raise ValueError(f"{path}: expected a complete {suite} search export")
                layouts.add(raid["layout"])
                for position in raid["decisions"]:
                    # Export order follows the teacher's scores. Use a different
                    # tie order when comparing the rankers on an exported position.
                    candidates = sorted(
                        position["candidates"], key=lambda row: json.dumps(row["plan"])
                    )
                    if not candidates:
                        continue
                    labels = [candidate["lookahead"] for candidate in candidates]
                    outcomes = [candidate.get("outcome_score") for candidate in candidates]
                    if all(isinstance(value, (int, float)) for value in outcomes):
                        outcome_positions += 1
                        if outcome_weight:
                            outcome_mean = sum(outcomes) / len(outcomes)
                            teacher_mean = sum(labels) / len(labels)
                            labels = [
                                (1 - outcome_weight) * label
                                + outcome_weight
                                * (teacher_mean + max(-1.5, min(1.5, outcome - outcome_mean)))
                                for label, outcome in zip(labels, outcomes, strict=True)
                            ]
                    start = len(scores)
                    for candidate in candidates:
                        if context:
                            inputs.append(candidate["rank_features"])
                        else:
                            inputs.append(rank_inputs(position["units"], candidate))
                    scores.extend(labels)
                    groups.append(slice(start, len(scores)))
    x, y = np.asarray(inputs, dtype=np.float64), np.asarray(scores, dtype=np.float64)
    width = 22 if context else 14
    if x.ndim != 2 or x.shape[1] != width or not np.isfinite(x).all() or not np.isfinite(y).all():
        raise ValueError(f"Invalid features or search scores in {suite}")
    return Positions(x, y, groups, layouts, outcome_positions)


def fit(positions, epochs, branches, width, seed, priority_weight):
    x = positions.inputs
    y = positions.scores
    center = x.mean(axis=0)
    scale = 1 / np.maximum(x.std(axis=0), 0.05)
    x = (x - center) * scale
    pairs = np.asarray(
        [
            pair
            for group in positions.groups
            for pair in combinations(range(group.start, group.stop), 2)
        ]
    )
    if pairs.size == 0:
        raise ValueError("Training positions must contain alternative moves")
    rng = np.random.default_rng(seed)
    weights = rng.normal(0, 1 / np.sqrt(x.shape[1]), (x.shape[1], width))
    hidden_bias = np.zeros(width)
    output = rng.normal(0, 1 / np.sqrt(width), width)
    bias = np.array(y.mean())
    parameters = [weights, hidden_bias, output, bias]
    momentum = [np.zeros_like(parameter) for parameter in parameters]
    variance = [np.zeros_like(parameter) for parameter in parameters]
    step = 0
    for _ in range(epochs):
        order = rng.permutation(len(pairs))
        for start in range(0, len(order), 512):
            left, right = pairs[order[start : start + 512]].T
            selected = np.concatenate((left, right))
            features = x[selected]
            hidden = np.tanh(features @ weights + hidden_bias)
            error = hidden @ output + bias - y[selected]
            # Fit scores and the gap between alternatives in the same position.
            gradient = np.clip(error, -1, 1) * (0.15 / len(selected))
            half = len(left)
            difference = np.clip(error[:half] - error[half:], -1, 1)
            if priority_weight:
                importance = 1 + priority_weight * np.minimum(np.abs(y[left] - y[right]), 1)
                difference *= importance / importance.sum()
            else:
                difference /= half
            gradient[:half] += difference
            gradient[half:] -= difference
            hidden_gradient = gradient[:, None] * output * (1 - hidden**2)
            gradients = [
                features.T @ hidden_gradient,
                hidden_gradient.sum(axis=0),
                hidden.T @ gradient,
                gradient.sum(),
            ]
            step += 1
            for param, mean, square, grad in zip(
                parameters, momentum, variance, gradients, strict=True
            ):
                mean[...] = 0.9 * mean + 0.1 * grad
                square[...] = 0.999 * square + 0.001 * grad**2
                param -= (
                    0.001 * (mean / (1 - 0.9**step)) / (np.sqrt(square / (1 - 0.999**step)) + 1e-8)
                )
    return {
        "branches": branches,
        "center": center.tolist(),
        "scale": scale.tolist(),
        "hidden": [
            {"weights": row.tolist(), "bias": float(offset), "output": float(coefficient)}
            for row, offset, coefficient in zip(weights.T, hidden_bias, output, strict=True)
        ],
        "bias": float(bias),
    }


def predict(network, inputs):
    hidden = network["hidden"]
    x = (inputs - network["center"]) * network["scale"]
    activation = np.tanh(
        x @ np.asarray([row["weights"] for row in hidden]).T + [row["bias"] for row in hidden]
    )
    return activation @ np.asarray([row["output"] for row in hidden]) + network["bias"]


def metrics(positions, estimates):
    rows = {}
    for budget in (1, 2, 3, 4):
        regrets = []
        checked = 0
        for group in positions.groups:
            labels = positions.scores[group]
            order = np.argsort(-estimates[group], kind="stable")[:budget]
            checked += len(order)
            regrets.append(max(0.0, labels.max() - labels[order].max()))
        rows[str(budget)] = {
            "candidates_checked": checked,
            "best_recalled": float(np.mean(np.asarray(regrets) <= 1e-9)),
            "mean_regret": float(np.mean(regrets)),
            "missed_by_over_quarter_point": float(np.mean(np.asarray(regrets) > 0.25)),
        }
    return rows


def write_json(path, data):
    with path.open("x", encoding="utf-8") as dest:
        json.dump(data, dest, indent=2, allow_nan=False)
        dest.write("\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--train", nargs="+", required=True, type=Path)
    parser.add_argument("--validation", nargs="+", required=True, type=Path)
    parser.add_argument("--teacher", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--epochs", type=int, default=40)
    parser.add_argument("--branches", type=int, default=3)
    parser.add_argument("--width", type=int, default=24)
    parser.add_argument("--seed", type=int, default=23)
    parser.add_argument("--context", action="store_true")
    parser.add_argument("--keep-baseline", action="store_true")
    parser.add_argument("--outcome-weight", type=float, default=0)
    parser.add_argument("--value-mix", type=float, default=0)
    parser.add_argument("--priority-weight", type=float, default=0)
    args = parser.parse_args()
    if args.epochs < 1 or not 1 <= args.branches <= 64:
        parser.error("Use positive epochs and a branch budget between 1 and 64")
    if not 1 <= args.width <= 64 or args.seed < 0:
        parser.error("Use a network width between 1 and 64 and a non-negative seed")
    if not 0 <= args.outcome_weight <= 1:
        parser.error("Use an outcome weight between zero and one")
    if not 0 <= args.value_mix <= 0.5 or (args.value_mix and not args.outcome_weight):
        parser.error("Use a value mix between zero and 0.5 and provide an outcome weight")
    if not 0 <= args.priority_weight <= 10:
        parser.error("Use a priority weight between zero and ten")
    teacher = json.loads(args.teacher.read_text(encoding="utf-8"))
    if teacher["format"] < 3 or teacher.get("network") is not None:
        parser.error("Use a full-search teacher from V3 or later")
    provenance = [teacher["format"], teacher["epoch"]]
    if args.context and teacher["format"] < 8:
        parser.error("Context features require teacher exports from V8 or later")
    train = load_positions(args.train, "train", provenance, args.context, args.outcome_weight)
    validation = load_positions(args.validation, "validation", provenance, args.context)
    if not train.layouts.isdisjoint(validation.layouts):
        parser.error("Training and validation layouts must be disjoint")
    if args.outcome_weight and not train.outcome_positions:
        parser.error("The training export needs sampled outcomes for --outcome-weight")
    network = fit(train, args.epochs, args.branches, args.width, args.seed, args.priority_weight)
    if args.keep_baseline:
        network["keep_baseline"] = True
    if args.value_mix:
        network["value_mix"] = args.value_mix
    report = {
        "teacher": provenance,
        "width": args.width,
        "seed": args.seed,
        "inputs": train.inputs.shape[1],
        "outcome_weight": args.outcome_weight,
        "value_mix": args.value_mix,
        "priority_weight": args.priority_weight,
        "train": {
            "positions": len(train.groups),
            "candidates": len(train.scores),
            "layouts": sorted(train.layouts),
            "outcome_positions": train.outcome_positions,
        },
        "validation": {
            "positions": len(validation.groups),
            "candidates": len(validation.scores),
            "layouts": sorted(validation.layouts),
            "linear": metrics(
                validation, validation.inputs[:, :7] @ np.asarray(teacher["weights"])
            ),
            "neural": metrics(validation, predict(network, validation.inputs)),
        },
    }
    args.out.mkdir(parents=True, exist_ok=True)
    write_json(
        args.out / "checkpoint.json",
        {
            "format": max(4, teacher["format"]),
            "epoch": args.epochs,
            "weights": teacher["weights"],
            "network": network,
        },
    )
    write_json(args.out / "ranking-report.json", report)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
