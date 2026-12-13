"""Fit a one-reply raid value network with visible attack history and auxiliary targets."""

import argparse
import gzip
import json
import os
from collections import Counter
from itertools import product
from pathlib import Path

import torch
from torch.nn import functional as F

MODES = {
    "board": (False, False),
    "memory": (True, False),
    "auxiliary": (False, True),
    "full": (True, True),
}


def prepare(rows):
    groups = {"train": [], "valid": []}
    seen, splits = set(), {}
    for row in rows:
        f, s, attack = row["family"], row["split"], row["style"]
        if not f or not attack or s not in groups or splits.setdefault(f, s) != s:
            raise ValueError("Invalid or overlapping families")
        if (f, attack) in seen:
            raise ValueError("Duplicate fourth decision")
        seen.add((f, attack))
        n = len(row["x"])
        if (
            n < 2
            or len(row["history"]) != 16
            or any(len(x) != 135 for x in row["x"])
            or any(len(row[k]) != n for k in ("terminal", "targets", "y"))
        ):
            raise ValueError("Inconsistent action rows")
        x = torch.tensor([a + row["history"] for a in row["x"]], dtype=torch.float32)
        if not x.isfinite().all():
            raise ValueError("Nonfinite features")
        for t, y, a in zip(row["terminal"], row["y"], row["targets"], strict=True):
            if (
                any(v is not None and (type(v) is not int or v not in range(4)) for v in (t, y))
                or (t is not None and y != t)
                or (
                    a is not None
                    and (len(a) != 2 or any(type(v) is not int or v not in (0, 1) for v in a))
                )
            ):
                raise ValueError("Invalid terminal or short-horizon target")
        groups[s].append((f, x, row))
    if not all(groups.values()):
        raise ValueError("Need training and validation rows")
    return groups


def pack(groups, device):
    counts = Counter(f for f, _, _ in groups)
    n = max(len(x) for _, x, _ in groups)
    x = torch.zeros(len(groups), n, 151)
    y = torch.full((len(groups), n), -1)
    terminal = torch.full_like(y, -1)
    short = torch.full((len(groups), n, 2), -1.0)
    exists = torch.zeros_like(y, dtype=torch.bool)
    for i, (_, a, r) in enumerate(groups):
        x[i, : len(a)] = a
        exists[i, : len(a)] = True
        for j, (score, t, b) in enumerate(zip(r["y"], r["terminal"], r["targets"], strict=True)):
            if score is not None:
                y[i, j] = score
            if t is not None:
                terminal[i, j] = t
            if b is not None:
                short[i, j] = torch.tensor(b)
    mass = torch.tensor([1 / counts[f] for f, _, _ in groups])
    return tuple(v.to(device) for v in (x, y, terminal, short, exists, mass))


def predict(rule, x):
    def as_tensor(a):
        return torch.as_tensor(a, dtype=torch.float64, device=x.device)

    x = ((x.double() - as_tensor(rule["center"])) / as_tensor(rule["scale"])).clamp(-5, 5)
    layer = rule["hidden"]
    h = F.relu(x @ as_tensor(layer["weights"]).T + as_tensor(layer["bias"]))
    z = h @ as_tensor(rule["weights"]).T + as_tensor(rule["bias"])
    return z.softmax(-1) @ as_tensor(range(4))


def fit(groups, device, modes=tuple(MODES), seed=121226):
    torch.manual_seed(seed)
    x, y, _, short, exists, mass = pack(groups["train"], device)
    vx, vy, vt, _, ve, vm = pack(groups["valid"], device)
    paid = y >= 0
    known = (vy[:, 0] >= 0) & ((vy >= 0).sum(1) >= 2)
    if not known.any() or not (paid[:, 0] & (paid.sum(1) >= 2)).any():
        raise ValueError("Need comparable payouts")
    center = x[exists].mean(0)
    scale = x[exists].std(0).clamp(min=0.005)

    def norm(a):
        return ((a - center) / scale).clamp(-5, 5).flatten(0, 1)

    base, val = norm(x), norm(vx)
    grid = list(product(modes, [0.15, 1.0], [0.1, 0.6], [0.0, 0.00005]))
    seeds, hidden = 3, 32

    def column(xs):
        return torch.tensor(xs, device=device, dtype=torch.float32).repeat_interleave(seeds)

    ties, ce_weight, reg = [column([r[i] for r in grid]) for i in range(1, 4)]
    history, aux = [column([MODES[r[0]][i] for r in grid]) for i in range(2)]
    mask = torch.ones(len(history), 151, 1, device=device)
    mask[:, 135:, 0] = history[:, None]

    def init(a, b):
        return torch.nn.Parameter(
            (torch.randn(seeds, a, b, device=device) * 0.07).repeat(len(grid), 1, 1)
        )

    w, b, u, c = init(151, hidden), init(1, hidden), init(hidden, 6), init(1, 6)

    def forward(data, shape):
        z = F.relu(data @ (w * mask) + b) @ u + c
        return z.reshape(len(history), *shape, 6)

    def normalized_weights(eligible):
        wt = eligible.float()
        wt = wt / wt.sum(1, keepdim=True).clamp_min(1) * mass[:, None]
        return wt / wt.sum().clamp_min(1e-8)

    # Compare each candidate to the executed move on the same opponent.
    pairs = paid & paid[:, 0:1] & (x != x[:, 0:1]).any(2)
    diff = (y - y[:, 0:1]).float()
    signal = normalized_weights(pairs & (diff != 0))
    draw = normalized_weights(pairs & (diff == 0))
    pw = signal + ties[:, None, None] * draw
    pw = pw / pw.sum((1, 2), keepdim=True).clamp_min(1e-8)
    class_w = normalized_weights(paid)
    aux_w = normalized_weights(short[:, :, 0] >= 0)
    labels = F.one_hot(y.clamp_min(0), 4).float()
    levels = torch.arange(4, device=device, dtype=torch.float32)
    vm = vm * known
    vm = vm / vm.sum()
    best = {}
    opt = torch.optim.Adam([w, b, u, c], lr=0.008)
    for epoch in range(1, 81):
        z = forward(base, y.shape)
        logp = z[..., :4].log_softmax(-1)
        cost = logp.exp() @ levels
        delta = cost - cost[:, :, :1]
        loss = F.smooth_l1_loss(delta, diff.expand_as(delta), beta=0.3, reduction="none")
        ce = -(logp * labels).sum(-1)
        extra = F.binary_cross_entropy_with_logits(
            z[..., 4:], short.clamp_min(0).expand_as(z[..., 4:]), reduction="none"
        ).mean(-1)
        win = F.binary_cross_entropy(
            logp[..., 0].exp(), labels[..., 0].expand_as(cost), reduction="none"
        )
        total = (pw * loss).sum((1, 2)) + ce_weight * (class_w * ce).sum((1, 2))
        total += aux * ((extra * aux_w).sum((1, 2)) + 0.3 * (win * class_w).sum((1, 2)))
        total += reg * ((w * mask).square().sum((1, 2)) + u.square().sum((1, 2)))
        opt.zero_grad()
        total.sum().backward()
        opt.step()
        if epoch not in (10, 25, 50, 80):
            continue
        with torch.no_grad():
            z = forward(val, vy.shape)[..., :4].reshape(len(grid), seeds, *vy.shape, 4)
            scores = torch.cat((z.mean(1, keepdim=True), z), 1).softmax(-1) @ levels
            scores = torch.where(vt >= 0, vt.float(), scores).masked_fill(~ve, 1e6)
            low, k = scores.min(-1)
            for margin in (0.025, 0.1, 0.25):
                use = scores[..., 0] - low > margin
                pick = torch.where(use, k, 0)
                outcomes = (
                    vy.expand(*pick.shape, vy.shape[-1]).gather(-1, pick.unsqueeze(-1)).squeeze(-1)
                )
                # Penalize unresolved selections conservatively only for validation ranking.
                gain = vy[:, 0] - torch.where(outcomes >= 0, outcomes, 3)
                gain = (gain * vm).sum(-1)
                changes = (use[:, :, known]).sum(-1)
                rank = 0.5 * (gain[:, 0] + gain[:, 1:].mean(1) - gain[:, 1:].std(1))
                for i, (name, tie, cw, penalty) in enumerate(grid):
                    value = rank[i].item()
                    if changes[i, 0] < 3 or (name in best and value <= best[name][0]["rank"]):
                        continue
                    idx = slice(i * seeds, (i + 1) * seeds)
                    rule = dict(
                        format="warzone-history-value-v1",
                        center=center.tolist(),
                        scale=scale.tolist(),
                        hidden=dict(
                            weights=(w * mask)[idx].transpose(1, 2).reshape(-1, 151).tolist(),
                            bias=b[idx].flatten().tolist(),
                        ),
                        weights=(u[idx, :, :4].reshape(-1, 4).T.double() / seeds).tolist(),
                        bias=c[idx, :, :4].double().mean((0, 1)).tolist(),
                    )
                    report = dict(
                        rank=value,
                        epoch=epoch,
                        margin=margin,
                        changes=int(changes[i, 0]),
                        valid=int(known.sum()),
                        tie=tie,
                        classification=cw,
                        regularization=penalty,
                        gain=gain[i].tolist(),
                        unresolved=int(((outcomes[i, 0] < 0) & known).sum()),
                    )
                    best[name] = (report, rule, scores[i, 0].clone())
    if set(modes) != set(best):
        raise ValueError("Insufficient validation interventions for one or more modes")
    for _report, rule, expected in best.values():
        native = predict(rule, vx)
        valid = ve & (vt < 0)
        if (native[valid] - expected[valid]).abs().max() > 1e-4:
            raise ValueError("Exported values differ from selection")
    return {name: (v[0], v[1]) for name, v in best.items()}


if __name__ == "__main__":
    os.umask(0o077)
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rows", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cuda", "cpu"), default="cuda")
    parser.add_argument("--full-only", action="store_true")
    args = parser.parse_args()
    with (gzip.open if args.rows.suffix == ".gz" else open)(args.rows, "rt") as f:
        groups = prepare(map(json.loads, f))
    for mode, (report, rule) in fit(
        groups, args.device, ("full",) if args.full_only else tuple(MODES)
    ).items():
        folder = args.out / mode
        folder.mkdir(parents=True, exist_ok=True)
        for key, obj in (("fit", report), ("value", rule)):
            (folder / (key + ".json")).write_text(json.dumps(obj, allow_nan=False) + "\n")
        print(mode, report, flush=True)
