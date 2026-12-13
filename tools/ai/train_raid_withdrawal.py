"""Fit the per-decision probability of taking a legal PvP payout on verified replays."""

import argparse
import gzip
import json
from pathlib import Path

import numpy as np
import torch
from torch.nn import functional as F


def fit(rows, device):
    features = torch.tensor([r["inputs"] for r in rows], dtype=torch.float64, device=device)
    labels = torch.tensor([r["finish"] for r in rows], dtype=torch.float64, device=device)
    if features.shape != (len(rows), 20) or not features.isfinite().all():
        raise ValueError("Expected 20 finite native features per withdrawal decision")
    if not 0 < labels.sum() < len(rows):
        raise ValueError("Training requires both completed withdrawals and continuations")
    center = features.mean(0)
    scale = features.std(0, unbiased=False).clamp(min=0.05)
    x = (features - center) / scale
    rate = labels.mean().logit().item()
    weights = torch.zeros(20, device=device, dtype=x.dtype, requires_grad=True)
    bias = torch.tensor(rate, device=device, dtype=x.dtype, requires_grad=True)
    optimizer = torch.optim.LBFGS([weights, bias], max_iter=100, line_search_fn="strong_wolfe")

    def closure():
        optimizer.zero_grad()
        loss = F.binary_cross_entropy_with_logits(x @ weights + bias, labels)
        loss = loss + 0.0005 * weights.square().sum()
        loss.backward()
        return loss

    optimizer.step(closure)
    with torch.no_grad():
        raw = weights / scale
        return (
            {"format": "warzone-raid-withdrawal-v1", "bias": rate, "weights": [0.0] * 20},
            {
                "format": "warzone-raid-withdrawal-v1",
                "bias": (bias - center @ raw).item(),
                "weights": raw.tolist(),
            },
        )


def evaluate(rows, reference, model):
    x = np.array([r["inputs"] for r in rows])
    y = np.array([r["finish"] for r in rows])
    families = np.unique([r["family"] for r in rows], return_inverse=True)
    losses = []
    metrics = {}
    for name, net in (("constant", reference), ("human", model)):
        z = x @ np.array(net["weights"]) + net["bias"]
        p = np.exp(-np.logaddexp(0, -z))
        loss = np.logaddexp(0, z) - y * z
        losses.append(loss)
        metrics[name] = dict(logloss=loss.mean(), brier=((p - y) ** 2).mean(), predicted=p.sum())
    counts = np.bincount(families[1])
    sums = np.bincount(families[1], weights=losses[0] - losses[1])
    rng = np.random.default_rng(69241)
    indices = rng.integers(len(counts), size=(10000, len(counts)))
    paired = sums[indices].sum(1) / counts[indices].sum(1)
    return dict(
        decisions=len(y),
        withdrawals=int(y.sum()),
        families=len(counts),
        raids=len({r["raid"] for r in rows}),
        metrics=metrics,
        logloss_gain=sums.sum() / len(y),
        ci95=np.quantile(paired, [0.025, 0.975]).tolist(),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "rows", type=Path, help="Gzipped JSONL with split, family, raid and native decisions"
    )
    parser.add_argument("out", type=Path)
    parser.add_argument("--device", default="cuda")
    args = parser.parse_args()
    with gzip.open(args.rows, "rt") as source:
        rows = list(map(json.loads, source))
    training = [r for r in rows if r["split"] == "train"]
    families = {r["family"] for r in training}
    reference, model = fit(training, args.device)
    scores = {}
    for split in sorted({r["split"] for r in rows}):
        section = [r for r in rows if r["split"] == split]
        if split != "train" and any(r["family"] in families for r in section):
            raise ValueError(f"{split} includes a training family")
        scores[split] = evaluate(section, reference, model)
    args.out.mkdir(exist_ok=True, parents=True)
    for name, data in (("human", model), ("constant", reference), ("withdrawal-report", scores)):
        (args.out / f"{name}.json").write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
