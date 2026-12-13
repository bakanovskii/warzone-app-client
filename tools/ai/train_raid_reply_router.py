"""Fit a causal attacker classifier and map its probabilities to defender gains.

The style labels are simulation targets. The native router consumes only board
and pressure features recorded before a defence decision. See docs/ai-lab.md.
"""

import argparse
import hashlib
import itertools
import json
import math
from collections import Counter
from pathlib import Path

import torch

STYLES = (
    "archived_attack",
    "headquarters_attack",
    "stress_attack",
    "buildings_attack",
    "garrison_attack",
)
WIDTH = 119
PHASE = "fourth_reply"
FORMAT = "warzone-lab-reply-router-v1"
RIDGE = (0.0001, 0.0003, 0.001, 0.003, 0.01, 0.03, 0.1, 0.3, 1.0, 3.0, 10.0, 30.0)
TEMPERATURE = (0.025, 0.05, 0.075, 0.1, 0.15, 0.20, 0.3, 0.5)
SOURCES = (0.0, 0.25, 1.0, 2.0)
LATER = (0.0, 0.25, 1.0)
GROUPS = {
    "all": range(WIDTH),
    "board": range(103),
    "pressure": range(103, WIDTH),
    "orders": range(103, 108),
    "progress_and_pressure": (*range(16), *range(103, WIDTH)),
    "orders_and_position": (*range(16), *range(103, 111)),
}


def validate(rows):
    splits = {"train": set(), "valid": set()}
    seen = set()
    for r in rows:
        key = r["family"], r["style"], r["phase"]
        if not r["family"] or key in seen or r["split"] not in splits:
            raise ValueError("Missing or repeated family, style and phase")
        seen.add(key)
        splits[r["split"]].add(r["family"])
        if r["style"] not in STYLES or r["phase"] not in (
            PHASE,
            "first_star",
            "objective_approach",
        ):
            raise ValueError("Invalid training label")
        if len(r["x"]) != WIDTH or not all(map(math.isfinite, r["x"])):
            raise ValueError("Expected 119 finite pre-decision features")
    if len(splits["train"]) < 5 or not splits["valid"] or splits["train"] & splits["valid"]:
        raise ValueError("Need five training families and a separate validation set")


def partition(names):
    order = sorted(
        set(names), key=lambda k: hashlib.sha256(("reply-routing:" + k).encode()).digest()
    )
    return {f: i % 5 for i, f in enumerate(order)}


def fit_style(rows, device):
    validate(rows)
    groups = partition(r["family"] for r in rows if r["split"] == "train")

    def tensor(values):
        return torch.as_tensor(values, dtype=torch.float64, device=device)

    x = tensor([r["x"] for r in rows])
    y = tensor([[float(k == r["style"]) for k in STYLES] for r in rows])
    folds = tensor([groups.get(r["family"], 5) for r in rows])
    fourth = tensor([r["phase"] == PHASE for r in rows]).bool()
    archived = tensor([r["source"] == "archive" for r in rows]).bool()
    cases = Counter(r["family"] for r in rows if r["phase"] == PHASE)
    fw = tensor([1 / max(1, cases[r["family"]]) for r in rows])
    specs = list(itertools.product(GROUPS, SOURCES, LATER, RIDGE, TEMPERATURE))

    def solve(f, selected=None):
        train = (folds < 5) & (folds != f)
        eval_mask = (folds == f) & fourth & archived
        if not eval_mask.any():
            raise ValueError("Each fold needs fourth-reply examples on archived layouts")
        center = x[train].mean(0)
        scale = x[train].std(0, correction=0).clamp_min(0.01)
        z = ((x - center) / scale).clamp(-5, 5)
        losses = []
        checks = [selected[:3]] if selected else itertools.product(GROUPS, SOURCES, LATER)
        for name, synthetic_weight, later_weight in checks:
            cols = list(GROUPS[name])
            features = z[:, cols]
            weights = (
                train
                * fw
                * torch.where(archived, 1.0, synthetic_weight)
                * torch.where(fourth, 1.0, later_weight)
            )
            # Balance the five simulated labels, including the archive-only pilot.
            counts = weights @ y
            if (counts == 0).any():
                raise ValueError("Need every style in the training portion of each fold")
            weights = weights / (y @ counts) / len(STYLES)
            xm, ym = weights @ features, weights @ y
            X, Y = features - xm, y - ym
            cov = X.T @ (X * weights[:, None])
            rhs = X.T @ (Y * weights[:, None])
            penalties = tensor([selected[3]] if selected else RIDGE)
            reg = penalties[:, None, None] * torch.eye(len(cols), dtype=x.dtype, device=device)
            coeff = torch.linalg.solve(cov + reg, rhs.expand(len(penalties), -1, -1))
            pred = X[eval_mask] @ coeff + ym
            temp = tensor([selected[4]] if selected else TEMPERATURE)
            probs = (pred[:, None] / temp[:, None, None]).softmax(-1)
            error = (probs - y[eval_mask]).square().sum(-1)
            losses.append((error @ fw[eval_mask] / fw[eval_mask].sum()).flatten())
            if selected:
                w = x.new_zeros(len(STYLES), WIDTH)
                w[:, cols] = coeff[0].T / temp[0]
                b = (ym - xm @ coeff[0]) / temp[0]
                model = dict(
                    format=FORMAT,
                    start=4,
                    interval=1,
                    center=center.tolist(),
                    scale=scale.tolist(),
                    weights=w.tolist(),
                    bias=b.tolist(),
                )
                return model, losses[0].item()
        return torch.cat(losses)

    cv = torch.stack([solve(i) for i in range(5)])
    winner = cv.mean(0).argmin().item()
    model, loss = solve(5, specs[winner])
    pred = (
        ((x - tensor(model["center"])) / tensor(model["scale"])).clamp(-5, 5)
        @ tensor(model["weights"]).T
        + tensor(model["bias"])
    ).argmax(-1)
    report = {}
    for phase in (PHASE, "first_star", "objective_approach"):
        mask = (folds == 5) & archived & tensor([r["phase"] == phase for r in rows]).bool()
        if not mask.any():
            continue
        confusion = y[mask].T @ torch.nn.functional.one_hot(pred[mask], len(STYLES)).double()
        report[phase] = dict(
            n=int(mask.sum()),
            accuracy=(confusion.trace() / mask.sum()).item(),
            majority=(confusion.sum(1).max() / mask.sum()).item(),
            confusion=confusion.tolist(),
        )
    scores = dict(
        specs=specs,
        folds=cv.tolist(),
        winner=winner,
        chosen=specs[winner],
        styles=STYLES,
        archive_validation=report,
        brier=loss,
    )
    return model, scores


def fit_payoffs(pairs):
    totals = [[0.0] * len(STYLES) for _ in range(3)]
    counts = [[0] * len(STYLES) for _ in range(3)]
    seen = set()
    for r in pairs:
        k = r["family"], r["style"]
        if k in seen:
            raise ValueError("Repeated matched scenario")
        seen.add(k)
        label = STYLES.index(r["style"])
        stars = r["stars"]
        if len(stars) != 3 or any(
            s is not None and (type(s) is not int or s not in range(4)) for s in stars
        ):
            raise ValueError("Expected three star payouts or nulls")
        if stars[0] is None:
            continue
        for arm, s in enumerate(stars):
            if s is not None:
                totals[arm][label] += stars[0] - s
                counts[arm][label] += 1
    if not all(all(c) for c in counts):
        raise ValueError("Missing matched outcomes for a defender and style")
    # Shrink noisy gains towards a tie with the base defender.
    payoff = [
        [a / (n + 15) for a, n in zip(t, c, strict=True)]
        for t, c in zip(totals, counts, strict=True)
    ]
    return payoff, dict(counts=counts, saved=totals)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pressure", type=Path, required=True)
    parser.add_argument("--pairs", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    args = parser.parse_args()
    torch.set_num_threads(1)
    rows = json.loads(args.pressure.read_text())
    model, scores = fit_style(rows, args.device)
    files = {"style": model, "grid": scores}
    if args.pairs:
        pairs = json.loads(args.pairs.read_text())
        if {r["family"] for r in pairs} & {r["family"] for r in rows if r["split"] == "valid"}:
            raise ValueError("Payoffs cross the validation split")
        payoff, stats = fit_payoffs(pairs)
        files.update(
            adaptive=dict(model, payoffs=payoff),
            fixed=dict(model, payoffs=payoff, interval=0),
            matched=stats,
        )
    args.out.mkdir(exist_ok=True, parents=True)
    for name, obj in files.items():
        (args.out / f"{name}.json").write_text(
            json.dumps(obj, allow_nan=False, separators=(",", ":")) + "\n"
        )


if __name__ == "__main__":
    main()
