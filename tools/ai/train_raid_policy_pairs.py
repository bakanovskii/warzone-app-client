"""Fit the output of a defence policy or compact plan using paired terminal outcomes.

All candidate moves at a position share a reference move. Each game describes
the difference in outcome against one attacker with both branches settled.
See docs/ai-lab.md for the schema. Keep evaluation families out of this file.
"""

import argparse
import copy
import hashlib
import itertools
import json
import math
from collections import Counter
from pathlib import Path

import torch
from train_raid_star_self_play import ENTITY_FINISH

PLAN = "warzone-raid-plan-policy-v1"


def validate(policy, records):
    if policy["format"] not in (ENTITY_FINISH, PLAN) or not policy["hidden"]:
        raise ValueError("Expected a v10 entity policy or a v1 compact plan")
    plan = policy["format"] == PLAN
    width = 161 if plan else 105
    for neuron in policy["hidden"]:
        output = neuron["output"]
        if len(neuron["weights"]) != width or (
            plan and (not isinstance(output, list) or len(output) != 1)
        ):
            raise ValueError("Invalid defence checkpoint dimensions")
        if not math.isfinite(output[0] if plan else output):
            raise ValueError("Invalid defence output")
    groups = {"train": set(), "valid": set()}
    for row in records:
        if row["split"] not in groups or not row["family"]:
            raise ValueError("Each position needs a family and a train or valid split")
        groups[row["split"]].add(row["family"])
        if not 1 <= len(row["choices"]) <= 255:
            raise ValueError("Expected 1 to 255 alternatives")
        for features in [row["anchor"], *(o["x"] for o in row["choices"])]:
            if (
                len(features) != width
                or features[0] != 0
                or (not plan and features[-1] != 0)
                or not all(map(math.isfinite, features))
            ):
                raise ValueError("Invalid defence features")
        for option in row["choices"]:
            if option["x"] == row["anchor"] or len(option["games"]) < 2:
                raise ValueError("Each distinct alternative needs at least two settled comparisons")
            for game in option["games"]:
                if len(game) != 4 or not all(map(math.isfinite, game)):
                    raise ValueError("Expected four finite outcome differences")
                stars, third, zero, honor = game
                if (
                    stars not in range(-3, 4)
                    or third not in (-1, 0, 1)
                    or zero not in (-1, 0, 1)
                    or abs(honor) > 1
                ):
                    raise ValueError("Invalid paired outcomes")
    if len(groups["train"]) < 5 or not groups["valid"] or groups["train"] & groups["valid"]:
        raise ValueError("Need five training families and a separate validation set")


def fit_pairs(policy, records, device, *, legacy_selection=False):
    validate(policy, records)
    # Assign all positions from a family to one fold. The validation families
    # never participate in a solve or in selection of the readout.
    train = sorted(
        {r["family"] for r in records if r["split"] == "train"},
        key=lambda k: hashlib.sha256(("xval:" + k).encode()).digest(),
    )
    groups = {k: i % 5 for i, k in enumerate(train)}
    specs = list(itertools.product(range(5), range(4), range(10), range(10)))
    hidden = policy["hidden"]

    def tensor(x):
        return torch.tensor(x, device=device, dtype=torch.float64)

    w = tensor([n["weights"] for n in hidden])
    b = tensor([n["bias"] for n in hidden])
    prior = tensor([n["output"] for n in hidden]).reshape(len(hidden))

    def encode(xs):
        return (tensor(xs) @ w.T + b).relu()

    anchor = encode([r["anchor"] for r in records])
    size = max(len(r["choices"]) for r in records)
    delta = anchor.new_zeros(len(records), size, len(hidden))
    gains = anchor.new_zeros(len(records), size, 4)
    masks = anchor.new_zeros(len(records), size)
    stability = anchor.new_zeros(len(records), size)
    for i, r in enumerate(records):
        for j, o in enumerate(r["choices"]):
            delta[i, j] = encode(o["x"]) - anchor[i]
            scores = tensor(o["games"])
            gains[i, j] = scores.mean(0)
            stability[i, j] = scores[:, 0].std(correction=0)
            masks[i, j] = 1
    family = Counter(r["family"] for r in records)
    normalizer = tensor([1 / family[r["family"]] for r in records])
    folds = tensor([groups.get(r["family"], 5) for r in records])
    pre = tensor([int(r["window"] == "precontact-plans") for r in records])
    objectives = tensor(
        [[1, 0, 0, 0], [1, 0.75, 0, 0], [1, 0, 1, 0], [1, 0.5, 0.5, 0.5], [0.5, 1, 1, 1]]
    )
    penalties = tensor([0.00003, 0.0001, 0.0003, 0.001, 0.003, 0.01, 0.03, 0.1, 0.3, 1.0])
    strengths = tensor([0.05, 0.10, 0.15, 0.20, 0.25, 0.30, 0.40, 0.50, 0.65, 0.80])

    def candidates(keep):
        X = delta[keep].flatten(0, 1)
        Y = (gains[keep] @ objectives.T).flatten(0, 1)
        A = masks[keep]
        norms = normalizer[keep, None] / A.sum(-1, keepdim=True)
        filters = torch.stack(
            [
                A,
                A / (1 + stability[keep] * 3),
                A * (1 + 3 * pre[keep, None]),
                A * (0.25 + gains[keep, :, 0].abs()),
            ]
        )
        weights = (filters * norms).flatten(1)
        weights = weights / weights.sum(-1, keepdim=True)
        cov = X.T @ (X * weights[:, :, None])
        goal = (X.T @ (Y * weights[:, :, None])) * 3
        ridge = penalties[:, None, None] * torch.eye(X.shape[1], dtype=X.dtype, device=device)
        # Ridge residual around the original logits. Only the readout changes.
        target = goal - (cov @ prior)[:, :, None]
        step = torch.linalg.solve(cov[:, None] + ridge, target[:, None]).permute(3, 0, 1, 2)
        return (prior + step[:, :, :, None, :] * strengths[:, None]).reshape(-1, len(prior))

    def score(heads, which):
        estimates = delta[which] @ heads.T
        estimates = estimates.masked_fill(masks[which, :, None] == 0, -torch.inf)
        values, chosen = estimates.max(1)
        observed = gains[which][torch.arange(len(values), device=device)[:, None], chosen]
        selected = values > 0
        observed = observed * selected[..., None]
        components = (observed * normalizer[which, None, None]).sum(0)
        cost = tensor([1, 0.5, 0.5, 0.25])
        return (
            components @ cost / normalizer[which].sum(),
            components,
            torch.where(selected, chosen + 1, 0),
        )

    fold_scores = []
    choices = []
    references = []
    for f in range(5):
        h = candidates((folds < 5) & (folds != f))
        vals, _, idx = score(h, folds == f)
        reference, _, _ = score(prior[None, :], folds == f)
        references.append(reference)
        fold_scores.append(vals)
        choices.append(idx)

    xs = torch.stack(fold_scores)
    final = candidates(folds < 5)

    # A model may already prefer some of the alternatives. Measure actual gains
    # over its decisions within each fold, including an unchanged checkpoint.
    baseline = torch.stack(references)
    gains_over_prior = xs - baseline
    drift = (
        (delta[folds < 5] @ (final - prior).T).square().sum((0, 1)) / masks[folds < 5].sum()
    ).sqrt()
    if legacy_selection:
        rank = xs.mean(0) - 0.5 * xs.std(0) - 0.05 * drift
        rank[drift > 0.40] = -torch.inf
    else:
        rank = gains_over_prior.mean(0) - 0.5 * gains_over_prior.std(0)
    rank[(final.abs().amax(1) > 100) | ~torch.isfinite(rank)] = -torch.inf
    winner = rank.argmax().item()
    if not torch.isfinite(rank[winner]) or (not legacy_selection and rank[winner] <= 0):
        winner = None
    selected = prior if winner is None else final[winner]
    m = copy.deepcopy(policy)
    for neuron, v in zip(m["hidden"], selected.tolist(), strict=True):
        neuron["output"] = [v] if policy["format"] == PLAN else v
    output = torch.stack([prior, selected])
    score_train = score(output, folds < 5)
    score_valid = score(output, folds == 5)
    ids = torch.cat(choices).T.to(torch.uint8).cpu().numpy()
    summary = dict(
        configurations=len(specs),
        unique_choices=len(set(row.tobytes() for row in ids)),
        winner=winner,
        legacy_selection=legacy_selection,
        settings=None if winner is None else specs[winner],
        drift=0 if winner is None else drift[winner].item(),
        folds=(baseline[:, 0] if winner is None else xs[:, winner]).tolist(),
        baseline=baseline[:, 0].tolist(),
        changed_train=(score_train[2][:, 0] != score_train[2][:, 1]).sum().item(),
        changed_valid=(score_valid[2][:, 0] != score_valid[2][:, 1]).sum().item(),
        train=score_train[1].tolist(),
        validation=score_valid[1].tolist(),
        coefficient_update=(selected - prior).norm().item(),
    )
    sweep = dict(
        specs=specs,
        folds=xs.tolist(),
        drift=drift.tolist(),
        rank=[v if math.isfinite(v) else None for v in rank.tolist()],
    )
    return m, summary, sweep


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--pairs", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", default="cuda", choices=("cpu", "cuda"))
    parser.add_argument(
        "--legacy-selection",
        action="store_true",
        help="Reproduce the original drift-capped ranking",
    )
    args = parser.parse_args()
    torch.set_num_threads(1)
    policy, summary, sweep = fit_pairs(
        json.loads(args.policy.read_text()),
        json.loads(args.pairs.read_text()),
        args.device,
        legacy_selection=args.legacy_selection,
    )
    args.out.mkdir(parents=True, exist_ok=True)
    for name, obj in (("policy", policy), ("summary", summary), ("sweep", sweep)):
        (args.out / f"{name}.json").write_text(
            json.dumps(obj, allow_nan=False, separators=(",", ":")) + "\n"
        )


if __name__ == "__main__":
    main()
