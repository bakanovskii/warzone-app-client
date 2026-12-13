"""Learn a defence schedule from matched raids using only the initial board at selection."""

import argparse
import json
import math
import os
from collections import Counter
from pathlib import Path

import numpy as np
import torch
from raid_deployment_features import features
from search_raid_deployment import _stars
from train_raid_deployment import lines, vector

FORMAT = "raid-defence-schedule-v1"


def prepare(rows, baseline, bonus):
    """Compare every settled schedule to the reference on exactly the same start."""
    if not baseline or not math.isfinite(bonus) or not 0 <= bonus <= 100:
        raise ValueError("Invalid baseline or defence bonus")
    names = keys = None
    seen = set()
    groups = {"train": [], "valid": []}
    skipped = Counter()
    for r in rows:
        f, split = r["family"], r["split"]
        if not f or f in seen or split not in groups:
            raise ValueError("Expected one matched deployment per train or validation family")
        seen.add(f)
        panel = r["outcomes"]
        if names is None:
            names = sorted(set(panel) - {baseline})
            if not names or baseline not in panel:
                raise ValueError("Missing defence schedule or baseline")
            keys = sorted(
                r["features"] if "features" in r else features(r["mission"], r["position"])
            )
        if set(panel) != {baseline, *names}:
            raise ValueError("Inconsistent defence panel")
        x = vector(r, keys)
        y = {k: _stars(v) for k, v in panel.items()}
        mask = [y[k] is not None for k in names]
        if y[baseline] is None or not any(mask):
            skipped[split] += 1
            continue

        def utility(k, y=y):
            return bonus * (y[k] == 0) - y[k]

        gains = [
            utility(k) - utility(baseline) if ok else 0.0 for k, ok in zip(names, mask, strict=True)
        ]
        groups[split].append((x, gains, mask))
    if not all(groups.values()):
        raise ValueError("Need complete comparisons in both splits")
    for group in groups.values():
        if not all(any(col) for col in zip(*(row[2] for row in group), strict=True)):
            raise ValueError("Each defence needs settled comparisons in both splits")
    return keys, names, groups, dict(skipped)


def fit(rows, baseline, device, bonus=4.0, seed=121236, members=128, steps=80):
    if members < 1 or steps < 1:
        raise ValueError("Invalid ensemble size or step count")
    keys, names, groups, skipped = prepare(rows, baseline, bonus)
    torch.manual_seed(seed)

    def tensor(v):
        return torch.tensor(v, dtype=torch.float32, device=device)

    batches = {s: tuple(tensor(t) for t in zip(*group, strict=True)) for s, group in groups.items()}
    x, y, mask = batches["train"]
    vx, vy, vm = batches["valid"]
    center = x.mean(0)
    scale = x.std(0, unbiased=False).clamp_min(1e-4)
    x, vx = [((t - center) / scale).clamp(-5, 5) for t in (x, vx)]
    n, d = x.shape
    # Bootstrap families, preserving the whole panel under every draw.
    counts = (
        torch.zeros(members, n)
        .scatter_add_(1, torch.randint(n, (members, n)), torch.ones(members, n))
        .to(device)
    )
    drop = (torch.rand(members, d, 1) > 0.15).float().to(device)

    def param(*dims, scale):
        return torch.nn.Parameter((torch.randn(*dims) * scale).to(device))

    w = param(members, d, 16, scale=d**-0.5)
    b = param(members, 1, 16, scale=0.12)
    u = param(members, 16, len(names), scale=0.03)
    c = param(members, 1, len(names), scale=0.0)
    opt = torch.optim.AdamW([w, b, u, c], lr=0.01, weight_decay=0.08)

    def predict(t):
        return torch.bmm(torch.tanh(t @ (w * drop) + b), u) + c

    def loss(a, y, mask):
        return ((a - y).square() * mask).sum(-1) / mask.sum(-1)

    null = float(loss(torch.zeros_like(vy), vy, vm).mean())
    history = []
    best = None
    for step in range(1, steps + 1):
        err = (loss(predict(x), y, mask) * counts).mean()
        opt.zero_grad(set_to_none=True)
        err.backward()
        opt.step()
        if step in (1, 2, 4, 8, 16, 32, 48, 64, steps):
            with torch.no_grad():
                error = float(loss(predict(vx).mean(0), vy, vm).mean())
                if not math.isfinite(error):
                    raise ValueError("Nonfinite validation loss")
                history.append(dict(step=step, error=error))
                if best is None or error < best["error"]:
                    best = history[-1]
                    weights = [t.tolist() for t in (w * drop, b, u, c)]
    model = dict(
        format=FORMAT,
        keys=keys,
        names=names,
        baseline=baseline,
        bonus=bonus,
        center=center.tolist(),
        scale=scale.tolist(),
        weights=weights,
    )
    report = dict(
        history=history,
        selected=best,
        null_error=null,
        skipped=skipped,
        seed=seed,
        device=device,
        samples={
            s: dict(families=len(group), comparisons=int(batches[s][2].sum()))
            for s, group in groups.items()
        },
    )
    return model, report


class Schedule:
    def __init__(self, model):
        if model["format"] != FORMAT:
            raise ValueError("Unknown defence schedule format")
        self.keys = model["keys"]
        self.names = [model["baseline"], *model["names"]]
        self.center = np.asarray(model["center"])
        self.scale = np.asarray(model["scale"])
        self.w, self.b, self.u, self.c = map(np.asarray, model["weights"])
        if not (self.scale > 0).all() or len(set(self.names)) != len(self.names):
            raise ValueError("Invalid schedule model")

    def scores(self, row):
        x = np.clip((np.asarray(vector(row, self.keys)) - self.center) / self.scale, -5, 5)
        pred = (np.tanh(x[None, :] @ self.w + self.b) @ self.u + self.c).mean(0)[0]
        if not np.isfinite(pred).all():
            raise ValueError("Nonfinite defence score")
        return dict(zip(self.names, [0.0, *pred.tolist()], strict=True))

    def choose(self, row):
        scores = self.scores(row)
        return max(scores, key=scores.get)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    train = commands.add_parser("fit")
    train.add_argument("--baseline", required=True)
    train.add_argument("--bonus", type=float, default=4.0)
    train.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    choose = commands.add_parser("choose")
    choose.add_argument("--model", type=Path, required=True)
    for sub in (train, choose):
        sub.add_argument("rows", type=Path)
        sub.add_argument("out", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    if args.action == "fit":
        os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
        torch.set_num_threads(1)
        torch.use_deterministic_algorithms(True)
        model, report = fit(lines(args.rows), args.baseline, args.device, args.bonus)
        args.out.mkdir(parents=True, mode=0o700)
        for k, r in (("schedule", model), ("fit", report)):
            (args.out / (k + ".json")).write_text(json.dumps(r, allow_nan=False) + "\n")
        print(report)
    else:
        model = Schedule(json.loads(args.model.read_text()))
        with args.out.open("x") as dest:
            for r in lines(args.rows):
                print(
                    json.dumps(
                        dict(family=r["family"], placement=r["placement"], defender=model.choose(r))
                    ),
                    file=dest,
                )


if __name__ == "__main__":
    main()
