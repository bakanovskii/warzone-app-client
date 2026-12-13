#!/usr/bin/env python3
"""Fit a PvP defence ranker from settled continuations of legal actions."""

import argparse
import json
import os
import time
from collections import Counter
from dataclasses import dataclass
from itertools import combinations
from pathlib import Path

import torch
from torch import nn
from torch.nn import functional as F
from train_raid_patterns import compressed_rows, digest, layout_key, write_json

GLOBAL_RELATIONAL_WIDTH = 180
RELATION_GROUPS = 3
RELATION_SLOTS = 6
RELATION_FIELDS = 22
RELATION_CHANNELS = 16
RAW_RELATIONAL_WIDTH = GLOBAL_RELATIONAL_WIDTH + RELATION_GROUPS * RELATION_SLOTS * RELATION_FIELDS
ENCODED_RELATIONAL_WIDTH = GLOBAL_RELATIONAL_WIDTH + 2 * RELATION_GROUPS * RELATION_CHANNELS
CONTACT_TRACE_FIELDS = 2 * 2 * 7
RAW_CONTACT_TRACE_WIDTH = RAW_RELATIONAL_WIDTH + CONTACT_TRACE_FIELDS
OUTCOME_FORMATS = {154: "v1", 180: "v2", RAW_RELATIONAL_WIDTH: "v3", RAW_CONTACT_TRACE_WIDTH: "v4"}


@dataclass
class Split:
    features: torch.Tensor
    stars: torch.Tensor
    honor: torch.Tensor
    observed_payouts: torch.Tensor
    weights: torch.Tensor
    pairs: torch.Tensor
    pair_weights: torch.Tensor
    ties: torch.Tensor
    tie_weights: torch.Tensor
    forks: list[tuple[str, tuple[int, ...]]]
    layouts: set[str]
    statistics: dict


class OutcomeRanker(nn.Module):
    def __init__(self, width, comparison):
        super().__init__()
        self.encoder = (
            nn.Linear(RELATION_FIELDS, RELATION_CHANNELS) if width >= RAW_RELATIONAL_WIDTH else None
        )
        encoded = (
            width
            if self.encoder is None
            else ENCODED_RELATIONAL_WIDTH + width - RAW_RELATIONAL_WIDTH
        )
        self.head = nn.Sequential(
            nn.Linear(encoded * (2 if comparison else 1), 128),
            nn.ReLU(),
            nn.Linear(128, 1 if comparison else 4),
        )

    def encode(self, features):
        if self.encoder is None:
            return features
        entities = features[:, GLOBAL_RELATIONAL_WIDTH:RAW_RELATIONAL_WIDTH].reshape(
            -1, RELATION_GROUPS, RELATION_SLOTS, RELATION_FIELDS
        )
        present = entities[..., :1] > 0
        embedding = self.encoder(entities).relu() * present
        mean = embedding.sum(2) / present.sum(2).clamp_min(1)
        maximum = embedding.amax(2)
        pooled = torch.cat((maximum, mean), dim=-1).flatten(1)
        return torch.cat(
            (features[:, :GLOBAL_RELATIONAL_WIDTH], pooled, features[:, RAW_RELATIONAL_WIDTH:]),
            dim=-1,
        )


def outcome_files(folders):
    return [path for folder in folders for path in sorted(folder.glob("*.jsonl.gz"))]


def cross_checked_forks(files):
    verified = {}
    for path in files:
        for row in compressed_rows(path):
            for attacker, game in row["teacher"].items():
                continuation = game["continuation"]
                if continuation == attacker:
                    raise ValueError(f"{path} reruns the same attacking policy")
                for fork in game["forks"]:
                    key = (row["raid"], attacker, fork["ply"])
                    continuations = verified.setdefault(key, {})
                    if continuation in continuations:
                        raise ValueError(f"Duplicate cross-check {key} with {continuation}")
                    continuations[continuation] = fork["branches"]
    return verified


def load_split(starts, folders, device, cross_files):
    beginnings = {}
    for path in starts:
        with path.open() as stream:
            for line in stream:
                row = json.loads(line)
                raid = row["raid"]
                if raid in beginnings:
                    raise ValueError(f"{path} contains duplicate raid {raid}")
                opponent = row["mission"].get("opponent")
                terms = opponent["honor"] if opponent is not None else [-100, 33, 67, 100]
                if len(terms) != 4 or sorted(terms) != terms:
                    raise ValueError(f"Unordered payout for raid {raid}")
                beginnings[raid] = layout_key(row["position"]), terms

    files = outcome_files(folders)
    verified = cross_checked_forks(cross_files)
    features, stars, feature_bases, forks, pairs = [], [], [], [], []
    ties = []
    payoffs = []
    branch_honor = []
    observed_payouts = []
    seen = set()
    used = set()
    stats = Counter()
    for path in files:
        for row in compressed_rows(path):
            raid = row["raid"]
            if raid in seen:
                raise ValueError(f"Raid {raid} occurs more than once in {folders}")
            seen.add(raid)
            base, terms = beginnings[raid]
            scale = max(1, *map(abs, terms))
            for attacker, game in row["teacher"].items():
                for fork in game["forks"]:
                    key = (raid, attacker, fork["ply"])
                    branches = fork["branches"]
                    cross = verified.get(key, {})
                    if cross_files and not cross:
                        continue
                    for verification in cross.values():
                        for established, current in zip(verification, branches, strict=True):
                            features_before = established["features"]
                            if (
                                established["action"] != current["action"]
                                or features_before != (current["features"][: len(features_before)])
                            ):
                                raise ValueError(
                                    f"Different move or position features on cross-check {key}"
                                )
                    used.add(raid)
                    stats["forks"] += 1
                    members = []
                    for i, branch in enumerate(branches):
                        outcomes = [
                            branch["outcome"]["payout"],
                            *(c[i]["outcome"]["payout"] for c in cross.values()),
                        ]
                        if any(payout is None for payout in outcomes):
                            stats["unsettled_branches"] += 1
                            members.append(None)
                            continue
                        for payout in outcomes:
                            outcome = payout["stars"]
                            if not 0 <= outcome <= 3 or terms[outcome] != payout["honor"]:
                                raise ValueError(f"Unexpected settlement {payout} in raid {raid}")
                        if not all(-1e6 <= x <= 1e6 for x in branch["features"]):
                            raise ValueError(f"Invalid action features in raid {raid}")
                        members.append(len(features))
                        features.append(branch["features"])
                        stars.append(max(payout["stars"] for payout in outcomes))
                        branch_honor.append(tuple(payout["honor"] for payout in outcomes))
                        observed_payouts.append([payout["honor"] / scale for payout in outcomes])
                        payoffs.append([term / scale for term in terms])
                        feature_bases.append(base)
                    for first, second in combinations((i for i in members if i is not None), 2):
                        differences = [
                            x - y
                            for x, y in zip(branch_honor[first], branch_honor[second], strict=True)
                        ]
                        # A move that gives more honor to either attacker
                        # does not get a preference just for winning on average.
                        conflict = min(differences) < 0 < max(differences)
                        if conflict or not any(differences):
                            ties.append((first, second, base))
                            if conflict:
                                stats["opposing_preferences"] += 1
                            continue
                        better, worse = (second, first) if sum(differences) > 0 else (first, second)
                        severity = sum(abs(d) for d in differences) / (scale * len(differences))
                        pairs.append((better, worse, base, severity))
                    if len(members) > 1 and all(i is not None for i in members):
                        forks.append((base, tuple(members)))

    if not forks or not pairs:
        raise ValueError(f"{folders} has no completed, discriminating forks")
    if len({len(payouts) for payouts in observed_payouts}) != 1:
        raise ValueError(f"{folders} has different numbers of attacking policies per fork")
    layout_weights = Counter(feature_bases)
    pair_weights = Counter(base for _, _, base, _ in pairs)
    tie_weights = Counter(base for _, _, base in ties)
    stats.update(
        raids=len(used), settled_branches=len(stars), pairs=len(pairs), evaluated_forks=len(forks)
    )
    stats["layouts"] = len(layout_weights)
    for star, count in sorted(Counter(stars).items()):
        stats[f"settled_{star}_stars"] = count
    stats = dict(
        stats,
        inputs={str(path): digest(path) for path in (*starts, *files)},
        cross_inputs={str(path): digest(path) for path in cross_files},
    )
    weights = torch.tensor([1 / layout_weights[base] for base in feature_bases], device=device)
    comparison_weights = torch.tensor(
        [severity / pair_weights[base] for _, _, base, severity in pairs],
        device=device,
    )
    return Split(
        features=torch.tensor(features, device=device),
        stars=torch.tensor(stars, device=device),
        honor=torch.tensor(payoffs, device=device),
        observed_payouts=torch.tensor(observed_payouts, device=device),
        weights=weights / weights.sum(),
        pairs=torch.tensor([[better, worse] for better, worse, _, _ in pairs], device=device),
        pair_weights=comparison_weights / comparison_weights.sum(),
        ties=torch.tensor(
            [[first, second] for first, second, _ in ties], device=device, dtype=torch.long
        ).reshape(-1, 2),
        tie_weights=torch.tensor(
            [1 / (tie_weights[base] * len(tie_weights)) for _, _, base in ties], device=device
        ),
        forks=forks,
        layouts={base for base, _ in beginnings.values()},
        statistics=stats,
    )


def expected_honor(logits, split):
    return (logits.softmax(-1) * split.honor).sum(-1)


def prediction_loss(logits, split):
    return (F.cross_entropy(logits, split.stars, reduction="none") * split.weights).sum()


def choose_report(split, picks):
    # Score the whole choice set on each position rather than counting a
    # winning move several times because a few variants all lose equally.
    by_layout = Counter()
    baseline = Counter()
    honor_by_layout = Counter()
    honor_baseline = Counter()
    counts = Counter()
    gain_by_layout = Counter()
    safe_improvements = harmful_substitutions = teacher_opportunities = teacher_retained = 0
    observed = split.stars.tolist()
    actual_honor = split.honor.gather(1, split.stars.unsqueeze(1)).flatten().tolist()
    payouts = split.observed_payouts.tolist()
    for (base, indices), picked in zip(split.forks, picks, strict=True):
        best = min(observed[i] for i in indices)
        counts[base] += 1
        by_layout[base] += observed[picked] - best
        baseline[base] += observed[indices[0]] - best
        floor = min(actual_honor[i] for i in indices)
        honor_by_layout[base] += actual_honor[picked] - floor
        honor_baseline[base] += actual_honor[indices[0]] - floor
        gains = [
            [a - b for a, b in zip(payouts[indices[0]], payouts[index], strict=True)]
            for index in indices
        ]
        saving = gains[indices.index(picked)]
        gain_by_layout[base] += sum(saving) / len(saving) + min(0, *saving)
        safe = min(saving) >= 0 and max(saving) > 0
        safe_improvements += safe
        harmful_substitutions += min(saving) < 0
        possible = max(sum(delta) for delta in gains if min(delta) >= 0)
        teacher_opportunities += possible > 0
        teacher_retained += possible > 0 and safe and sum(saving) >= possible - 1e-6
    return {
        "missed_stars_per_fork": sum(by_layout[k] / n for k, n in counts.items()) / len(counts),
        "reference_missed_stars_per_fork": sum(baseline[k] / n for k, n in counts.items())
        / len(counts),
        "payout_regret_per_fork": sum(honor_by_layout[k] / n for k, n in counts.items())
        / len(counts),
        "reference_payout_regret_per_fork": sum(honor_baseline[k] / n for k, n in counts.items())
        / len(counts),
        "gain_with_regression_penalty": sum(gain_by_layout[k] / n for k, n in counts.items())
        / len(counts),
        "safe_improvements": safe_improvements,
        "harmful_substitutions": harmful_substitutions,
        "teacher_opportunities": teacher_opportunities,
        "teacher_retained": teacher_retained,
    }


@torch.no_grad()
def evaluate(logits, split):
    predicted = expected_honor(logits, split)
    better, worse = split.pairs.T
    correctness = (predicted[better] < predicted[worse]).float()
    choices = predicted.tolist()
    picks = [min(indices, key=choices.__getitem__) for _, indices in split.forks]
    return choose_report(split, picks) | {
        "pair_accuracy": float((correctness * split.pair_weights).sum()),
        "loss": float(prediction_loss(logits, split)),
    }


def paired_margin(model, x, preferred, reference):
    good, baseline = x[preferred], x[reference]
    return (
        model(torch.cat((good, baseline), -1)) - model(torch.cat((baseline, good), -1))
    ).flatten()


def replacement_targets(split):
    observed = split.observed_payouts.tolist()
    references, alternatives, classes, targets, layouts = [], [], [], [], []
    for layout, indices in split.forks:
        reference = indices[0]
        for alternative in indices[1:]:
            delta = [a - b for a, b in zip(observed[reference], observed[alternative], strict=True)]
            change = min(delta) if min(delta) < 0 else max(delta)
            kind = (change > 0) - (change < 0)
            references.append(reference)
            alternatives.append(alternative)
            classes.append(kind)
            targets.append(kind + change)
            layouts.append(layout)

    # Give safe gains, losses and ties comparable influence, then let each
    # layout contribute equally within its outcome class.
    counts = Counter(zip(classes, layouts, strict=True))
    groups = Counter(kind for kind, _ in counts)
    weights = [
        1 / (len(groups) * groups[kind] * counts[kind, layout])
        for kind, layout in zip(classes, layouts, strict=True)
    ]
    device = split.features.device
    return (
        references,
        alternatives,
        torch.tensor(targets, device=device),
        torch.tensor(weights, device=device),
    )


def choice_targets(split):
    observed = split.observed_payouts.tolist()
    width = max(len(indices) for _, indices in split.forks)
    slates, masks, targets, costs, groups = [], [], [], [], []
    for layout, indices in split.forks:
        reference = indices[0]
        deltas = [
            [a - b for a, b in zip(observed[reference], observed[index], strict=True)]
            for index in indices
        ]
        best = max(
            (i for i, delta in enumerate(deltas) if min(delta) >= 0),
            key=lambda i: sum(deltas[i]),
        )
        padding = width - len(indices)
        slates.append([*indices, *([reference] * padding)])
        masks.append([True] * len(indices) + [False] * padding)
        costs.append([-min(0.0, *delta) for delta in deltas] + [0.0] * padding)
        targets.append(best)
        groups.append((best != 0, layout))

    counts = Counter(groups)
    class_layouts = Counter(kind for kind, _ in counts)
    weights = [
        1 / (len(class_layouts) * class_layouts[kind] * counts[kind, layout])
        for kind, layout in groups
    ]
    device = split.features.device
    return tuple(
        torch.tensor(values, device=device) for values in (slates, masks, targets, costs, weights)
    )


def choice_loss(model, encoded, targets):
    indices, mask, best, cost, weight = targets
    references = indices[:, :1].expand_as(indices)
    margins = paired_margin(model, encoded, indices.flatten(), references.flatten())
    baseline = torch.zeros_like(mask)
    baseline[:, 0] = True
    logits = (margins.view_as(indices) - 0.62).masked_fill(baseline, 0)
    logits = logits.masked_fill(~mask, -torch.inf)
    policy_loss = F.cross_entropy(logits, best, reduction="none")
    expected_cost = (logits.softmax(-1) * cost).sum(-1)
    return ((policy_loss + expected_cost) * weight).sum()


@torch.no_grad()
def evaluate_comparison(model, x, split):
    better, worse = split.pairs.T
    encoded = model.encode(x)
    margin = paired_margin(model.head, encoded, better, worse)
    reference = []
    alternatives = []
    for _, indices in split.forks:
        reference.extend([indices[0]] * (len(indices) - 1))
        alternatives.extend(indices[1:])
    forecasts = iter(paired_margin(model.head, encoded, alternatives, reference).tolist())
    picks = []
    for _, indices in split.forks:
        pick = indices[0]
        best = 0.62
        for choice in indices[1:]:
            delta = next(forecasts)
            if delta > best:
                pick, best = choice, delta
        picks.append(pick)
    return choose_report(split, picks) | {
        "pair_accuracy": float(((margin > 0) * split.pair_weights).sum()),
        "loss": float((F.softplus(-margin) * split.pair_weights).sum()),
    }


@torch.no_grad()
def restore_comparison(model, path, mean, scale, width):
    weights = json.loads(path.read_text())
    format_version = f"warzone-raid-outcome-comparison-{OUTCOME_FORMATS[width]}"
    from_grounded = (
        width == RAW_RELATIONAL_WIDTH and weights["format"] == "warzone-raid-outcome-comparison-v2"
    )
    from_relational = (
        width == RAW_CONTACT_TRACE_WIDTH
        and weights["format"] == "warzone-raid-outcome-comparison-v3"
    )
    if weights["format"] != format_version and not (from_grounded or from_relational):
        raise ValueError(f"{path} uses a different outcome feature schema")
    hidden = weights["hidden"]
    raw = torch.tensor([n["weights"] for n in hidden], device=mean.device)
    bias = torch.tensor([n["bias"] for n in hidden], device=mean.device)
    if from_grounded:
        # Preserve the exact comparison before the new shared encoder sees data.
        zeros = raw.new_zeros(raw.shape[0], ENCODED_RELATIONAL_WIDTH - GLOBAL_RELATIONAL_WIDTH)
        raw = torch.cat(
            (raw[:, :GLOBAL_RELATIONAL_WIDTH], zeros, raw[:, GLOBAL_RELATIONAL_WIDTH:], zeros),
            dim=1,
        )
    elif model.encoder is not None:
        relations = weights["relations"]
        model.encoder.weight.copy_(
            torch.tensor([n["weights"] for n in relations], device=mean.device)
        )
        model.encoder.bias.copy_(torch.tensor([n["bias"] for n in relations], device=mean.device))
    if from_relational:
        zeros = raw.new_zeros(raw.shape[0], CONTACT_TRACE_FIELDS)
        raw = torch.cat(
            (raw[:, :ENCODED_RELATIONAL_WIDTH], zeros, raw[:, ENCODED_RELATIONAL_WIDTH:], zeros),
            dim=1,
        )
    head = model.head
    head[0].weight.copy_(raw * scale.repeat(2))
    head[0].bias.copy_(bias + raw @ mean.repeat(2))
    head[2].weight.copy_(torch.tensor([n["output"] for n in hidden], device=mean.device).T)
    head[2].bias.copy_(torch.tensor(weights["output_bias"], device=mean.device))


def train(args):
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.manual_seed(args.seed)
    torch.set_num_threads(2)
    torch.use_deterministic_algorithms(True)
    device = torch.device(args.device)
    cross = outcome_files(args.cross)
    if args.cross and not cross:
        raise ValueError("The requested opponent cross-check directories are empty")
    training = load_split(args.train_starts, args.train, device, cross)
    validation = load_split(args.validation_starts, args.validation, device, cross)
    if training.layouts & validation.layouts:
        raise ValueError("A base layout occurs on both sides of the split")
    width = training.features.shape[1]
    if width != validation.features.shape[1] or width not in OUTCOME_FORMATS:
        raise ValueError("Training and validation use different feature schemas")

    comparison = args.objective != "payout"
    safe_replacement = args.objective == "safe-replacement"
    listwise = args.objective == "listwise"
    if width == RAW_CONTACT_TRACE_WIDTH and not comparison:
        raise ValueError("Contact traces require the comparison objective")
    model = OutcomeRanker(width, comparison).to(device)
    mean = training.features.mean(0)
    scale = training.features.std(0, unbiased=False).clamp_min(0.1)
    if model.encoder is not None:
        # Keep the three groups on the same per-entity physical scales.
        mean[GLOBAL_RELATIONAL_WIDTH:RAW_RELATIONAL_WIDTH] = 0
        scale[GLOBAL_RELATIONAL_WIDTH:RAW_RELATIONAL_WIDTH] = 1
    train_x = (training.features - mean) / scale
    valid_x = (validation.features - mean) / scale
    if model.encoder is not None:
        mean = torch.cat((mean[:ENCODED_RELATIONAL_WIDTH], mean[RAW_RELATIONAL_WIDTH:]))
        scale = torch.cat((scale[:ENCODED_RELATIONAL_WIDTH], scale[RAW_RELATIONAL_WIDTH:]))
    if args.warm_start:
        restore_comparison(model, args.warm_start, mean, scale, width)
    optimizer = torch.optim.AdamW(
        model.parameters(), lr=0.0005 if args.warm_start else 0.002, weight_decay=0.01
    )
    better, worse = training.pairs.T
    replacements = replacement_targets(training) if safe_replacement else None
    choices = choice_targets(training) if listwise else None
    best = None
    history = []

    def rank(report):
        if safe_replacement or listwise or width == RAW_CONTACT_TRACE_WIDTH:
            return (
                -report["gain_with_regression_penalty"],
                report["harmful_substitutions"],
                report["loss"],
            )
        return report["payout_regret_per_fork"], report["loss"]

    if args.warm_start:
        initial = evaluate_comparison(model, valid_x, validation)
        history.append(dict(initial, epoch=0))
        best = (
            rank(initial),
            0,
            {name: tensor.detach().clone() for name, tensor in model.state_dict().items()},
        )
    started = time.perf_counter()
    for epoch in range(1, args.epochs + 1):
        encoded = model.encode(train_x)
        if choices is not None:
            loss = choice_loss(model.head, encoded, choices)
        elif replacements is not None:
            reference, alternative, target, weight = replacements
            margin = paired_margin(model.head, encoded, alternative, reference)
            loss = (F.smooth_l1_loss(margin, target, reduction="none") * weight).sum()
        elif comparison:
            margin = paired_margin(model.head, encoded, better, worse)
            equal = paired_margin(model.head, encoded, *training.ties.T)
            # Equal settlements also constrain the comparison. Zero margin
            # avoids inventing a preference when neither action saves honor.
            loss = (F.softplus(-margin) * training.pair_weights).sum()
            loss += (
                F.smooth_l1_loss(equal, torch.zeros_like(equal), reduction="none")
                * training.tie_weights
            ).sum()
        else:
            logits = model.head(encoded)
            honor = expected_honor(logits, training)
            pair_loss = (F.softplus(honor[better] - honor[worse]) * training.pair_weights).sum()
            loss = prediction_loss(logits, training) + pair_loss
        optimizer.zero_grad()
        loss.backward()
        optimizer.step()

        with torch.no_grad():
            check = (
                evaluate_comparison(model, valid_x, validation)
                if comparison
                else evaluate(model.head(model.encode(valid_x)), validation)
            )
        history.append(dict(check, epoch=epoch))
        score = rank(check)
        export_epoch = args.export_epoch
        if (export_epoch is None and (best is None or score < best[0])) or epoch == export_epoch:
            best = (
                score,
                epoch,
                {name: tensor.detach().clone() for name, tensor in model.state_dict().items()},
            )
        if epoch == 1 or epoch % 10 == 0:
            print(json.dumps(history[-1]), flush=True)

    _, epoch, checkpoint = best
    seconds = time.perf_counter() - started
    model.load_state_dict(checkpoint)
    with torch.no_grad():
        if comparison:
            scale = scale.repeat(2)
            mean = mean.repeat(2)
        head = model.head
        raw = head[0].weight / scale
        bias = head[0].bias - raw @ mean
        family = "comparison" if comparison else "proposal"
        output = {
            "format": f"warzone-raid-outcome-{family}-{OUTCOME_FORMATS[width]}",
            "hidden": [
                {"weights": row, "bias": intercept, "output": projection}
                for row, intercept, projection in zip(
                    raw.tolist(), bias.tolist(), head[2].weight.T.tolist(), strict=True
                )
            ],
            "output_bias": head[2].bias.tolist(),
        }
        if model.encoder is not None:
            output["relations"] = [
                {"weights": row, "bias": intercept}
                for row, intercept in zip(
                    model.encoder.weight.tolist(), model.encoder.bias.tolist(), strict=True
                )
            ]
    args.out.parent.mkdir(parents=True, exist_ok=True)
    write_json(args.out, output)
    write_json(
        args.out.with_suffix(".fit.json"),
        {
            "device": str(device),
            "gpu": torch.cuda.get_device_name(device) if device.type == "cuda" else None,
            "fit_seconds": round(seconds, 3),
            "objective": args.objective,
            "warm_start_sha256": digest(args.warm_start) if args.warm_start else None,
            "training": training.statistics,
            "validation": validation.statistics,
            "seed": args.seed,
            "best_epoch": epoch,
            "metrics": history,
            "script_sha256": digest(Path(__file__)),
            "model_sha256": digest(args.out),
        },
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("train", "validation"):
        parser.add_argument(f"--{option}", type=Path, nargs="+", required=True)
        parser.add_argument(f"--{option}-starts", type=Path, nargs="+", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), required=True)
    parser.add_argument(
        "--objective",
        choices=("payout", "comparison", "safe-replacement", "listwise"),
        default="payout",
    )
    parser.add_argument("--cross", type=Path, nargs="+", default=[])
    parser.add_argument("--warm-start", type=Path)
    parser.add_argument("--epochs", type=int, default=80)
    parser.add_argument("--export-epoch", type=int)
    parser.add_argument("--seed", type=int, default=512202611)
    args = parser.parse_args()
    if args.epochs < 1:
        parser.error("--epochs must be positive")
    if args.export_epoch is not None and not 1 <= args.export_epoch <= args.epochs:
        parser.error("--export-epoch must be between 1 and --epochs")
    if args.cross and args.objective == "payout":
        parser.error("--cross trains the comparative model")
    if args.warm_start and args.objective == "payout":
        parser.error("--warm-start initializes the comparative model")
    train(args)


if __name__ == "__main__":
    main()
