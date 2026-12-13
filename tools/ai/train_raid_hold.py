"""Fine-tune a raid defender using paired replies and optional visible attack history."""

import argparse
import copy
import gzip
import json
import math
import os
import struct
from collections import Counter
from itertools import combinations
from pathlib import Path

import torch
from torch.nn import functional as F


def costs(bonus):
    if not 0 <= bonus <= 100:
        raise ValueError("Expected a finite win bonus in [0, 100]")
    return [0.0, (1 + bonus) * 3 / (3 + bonus), (2 + bonus) * 3 / (3 + bonus), 3.0]


def pairs(rows, *, balance_attackers=False, history=False):
    """Deduplicate unordered comparisons at the precision used for fitting."""
    splits = {}
    seen = set()
    for r in rows:
        f, split = r["family"], r["split"]
        if not f or split not in ("train", "valid") or splits.setdefault(f, split) != split:
            raise ValueError("Invalid or overlapping family split")
        group = f
        if balance_attackers:
            attack = r.get("attack")
            if not isinstance(attack, str) or not attack.strip():
                raise ValueError("Expected a nonempty attack label for every decision")
            group = (f, attack)
        pressure = r.get("history") if history else []
        if history and (
            not isinstance(pressure, list)
            or len(pressure) != 16
            or not all(type(v) in (int, float) and math.isfinite(v) for v in pressure)
        ):
            raise ValueError("Expected 16 visible history features from the same decision")
        candidates = []
        for x, y, t in zip(r["x"], r["y"], r["terminal"], strict=True):
            if (
                len(x) != 135
                or any(v is not None and (type(v) is not int or v not in range(4)) for v in (t, y))
                or (t is not None and t != y)
            ):
                raise ValueError("Expected a board and consistent official payouts")
            if y is not None:
                inputs = [*x, *pressure]
                candidates.append((struct.pack(f"<{len(inputs)}f", *inputs), inputs, y, t))
        for a, b in combinations(candidates, 2):
            if a[0] == b[0]:
                continue
            key = group, tuple(sorted(((a[0], a[2]), (b[0], b[2]))))
            if key in seen:
                continue
            seen.add(key)
            yield split, group, (a[1], b[1]), (a[2], b[2]), (a[3], b[3])


def family(group):
    return group[0] if isinstance(group, tuple) else group


def pack(data, rule, device, bonus):
    if not data:
        raise ValueError("Missing complete comparisons")
    groups, x, y, t = zip(*data, strict=True)

    def tensor(v):
        return torch.tensor(v, dtype=torch.float32, device=device)

    width = len(x[0][0])
    center, scale = tensor(rule["center"][:width]), tensor(rule["scale"][:width])
    if not scale.isfinite().all() or (scale <= 0).any() or not center.isfinite().all():
        raise ValueError("Invalid input normalization")
    x = ((tensor(x) - center) / scale).clamp(-5, 5)
    if not x.isfinite().all():
        raise ValueError("Nonfinite board values")
    y = tensor(y).long()
    c = tensor(costs(bonus))
    delta = c[y[:, 1]] - c[y[:, 0]]
    flip = (y[:, 0] == 0) ^ (y[:, 1] == 0)

    def balanced(mask):
        count = Counter(g for g, keep in zip(groups, mask, strict=True) if keep)
        # Share each family's mass among the attackers with eligible pairs.
        profiles = Counter(family(g) for g in count)
        return tensor(
            [
                1 / (len(profiles) * profiles[family(g)] * count[g]) if keep else 0
                for g, keep in zip(groups, mask, strict=True)
            ]
        )

    weight = balanced([True] * len(y))
    focus = balanced(flip.tolist()) if flip.any() else weight
    terminal = tensor([[v is not None for v in row] for row in t]).bool()
    return dict(
        x=x, y=y, c=c, delta=delta, flip=flip, weight=weight, focus=focus, terminal=terminal
    )


def parameters(parent, device, *, mode="board"):
    layer = parent["hidden"]
    if mode not in ("board", "joint", "history"):
        raise ValueError("Invalid update mode")
    width = 135 if mode == "board" else 151
    if any(len(w) != 151 or any(w[width:]) for w in layer["weights"]):
        raise ValueError("Invalid width or active history inputs in board mode")
    net = tuple(
        torch.nn.Parameter(torch.tensor(v, dtype=torch.float32, device=device))
        for v in (
            [w[:width] for w in layer["weights"]],
            layer["bias"],
            parent["weights"],
            parent["bias"],
        )
    )
    if mode == "history":
        for param in net[1:]:
            param.requires_grad_(False)
        net[0].register_hook(lambda g: F.pad(g[:, 135:], (135, 0)))
    return net


def predict(net, batch):
    w, b, u, c = net
    return F.linear(F.relu(F.linear(batch["x"], w, b)), u, c).log_softmax(-1)


def objective(net, batch):
    z = predict(net, batch)
    p = z.exp()
    y, c = batch["y"], batch["c"]
    value = torch.where(batch["terminal"], c[y], p @ c)
    d = value[:, 1] - value[:, 0]
    weight = batch["weight"]
    # Preserve the payout distribution on all pairs. Focus the ranking loss on
    # comparisons where choosing the other response changes the winning side.
    nll = -z.gather(-1, y.unsqueeze(-1)).squeeze(-1).mean(1)
    regret = F.smooth_l1_loss(d, batch["delta"], reduction="none", beta=0.4)
    loss = regret @ (0.55 * batch["focus"] + 0.45 * weight) + 0.2 * (nll @ weight)
    before = batch["parent"]
    kl = (before.exp() * (before - z)).sum(-1).mean(1) @ weight
    return loss, kl, d


def export(net, parent, *, mode="board"):
    w, b, u, c = net
    out = copy.deepcopy(parent)
    if mode == "history":
        for row, learned in zip(out["hidden"]["weights"], w.tolist(), strict=True):
            row[135:] = learned[135:]
        return out
    out["hidden"] = dict(weights=[a + [0.0] * (151 - len(a)) for a in w.tolist()], bias=b.tolist())
    out.update(weights=u.tolist(), bias=c.tolist())
    return out


def fit(rows, parent, device, bonus=6.0, *, balance_attackers=False, mode="board"):
    groups = {"train": [], "valid": []}
    for split, *pair in pairs(rows, balance_attackers=balance_attackers, history=mode != "board"):
        groups[split].append(pair)
    frozen = parameters(parent, device, mode=mode)
    batches = {}
    stats = {}
    for s, group in groups.items():
        b = pack(group, parent, device, bonus)
        batches[s] = b
        with torch.no_grad():
            b["parent"] = predict(frozen, b)
        stats[s] = dict(
            families=len({family(p[0]) for p in group}),
            pairs=len(group),
            flips=int(b["flip"].sum()),
        )
        if balance_attackers:
            stats[s]["pairs_by_attack"] = dict(Counter(p[0][1] for p in group))

    @torch.no_grad()
    def measure(net):
        b = batches["valid"]
        loss, kl, d = objective(net, b)
        return dict(
            loss=float(loss), kl=float(kl), correct=int(((d * b["delta"] > 0) & b["flip"]).sum())
        )

    before = measure(frozen)
    best = dict(epoch=0, lr=0, **before)
    chosen = parent
    history = []
    for lr in (0.00005, 0.00025, 0.0008):
        net = parameters(parent, device, mode=mode)
        opt = torch.optim.Adam(net, lr=lr)
        for epoch in range(1, 65):
            opt.zero_grad(set_to_none=True)
            loss, kl, _ = objective(net, batches["train"])
            (loss + 0.4 * kl).backward()
            torch.nn.utils.clip_grad_norm_(net, 2.0, error_if_nonfinite=True)
            opt.step()
            if epoch in (2, 4, 8, 16, 32, 48, 64):
                item = dict(epoch=epoch, lr=lr, **measure(net))
                history.append(item)
                if item["loss"] < best["loss"]:
                    best = item
                    chosen = export(net, parent, mode=mode)
    return chosen, dict(
        win_bonus=bonus,
        before=before,
        selected=best,
        history=history,
        samples=stats,
        device=device,
        mode=mode,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--win-bonus", type=float, default=6.0)
    parser.add_argument(
        "--mode",
        choices=("board", "joint", "history"),
        default="board",
        help="Update the board model, the full network or only the 16 history columns",
    )
    parser.add_argument(
        "--balance-attackers",
        action="store_true",
        help="Weight attack labels equally within each layout family",
    )
    parser.add_argument("parent", type=Path)
    parser.add_argument("data", type=Path)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    with (gzip.open if args.data.suffix == ".gz" else open)(args.data, "rt") as source:
        model, report = fit(
            map(json.loads, source),
            json.loads(args.parent.read_text()),
            args.device,
            args.win_bonus,
            balance_attackers=args.balance_attackers,
            mode=args.mode,
        )
    args.out.mkdir(parents=True, exist_ok=False, mode=0o700)
    for name, obj in (("value", model), ("fit", report)):
        (args.out / (name + ".json")).write_text(json.dumps(obj, allow_nan=False) + "\n")
    print(report["samples"], report["before"], report["selected"])


if __name__ == "__main__":
    main()
