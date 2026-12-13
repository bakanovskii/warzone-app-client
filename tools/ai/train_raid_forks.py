"""Refine a v9 attack policy from paired payouts against two frozen defenders."""

import argparse
import json
import os
from collections import Counter
from itertools import product
from pathlib import Path

import numpy as np
import torch
import train_raid_league_attack as league
from torch.nn import functional as F

DEFENDERS = ("mini", "three")


def preference(outcomes, strict=False):
    """Return a positive sign when the alternative earns more stars than the baseline."""
    if not isinstance(outcomes, dict) or set(outcomes) != set(DEFENDERS):
        raise ValueError("Expected paired payouts against mini and three")
    for pair in outcomes.values():
        if (
            not isinstance(pair, list)
            or len(pair) != 2
            or any(t is not None and (type(t) is not int or t not in range(4)) for t in pair)
        ):
            raise ValueError("Expected two star ratings or nulls per defender")
    if any(None in pair for pair in outcomes.values()):
        return None, "incomplete"
    a, b = (alt - base for base, alt in outcomes.values())
    if a * b < 0:
        return None, "conflict"
    if a == b == 0:
        return None, "tie"
    if strict and a * b == 0:
        return None, "one_tied"
    return (1 if a + b > 0 else -1), ("both" if a * b else "one")


def examples(rows, strict=False):
    groups = {"train": [], "valid": []}
    stats = {split: Counter() for split in groups}
    splits = {}
    for row in rows:
        family, split, ply = row["family"], row["split"], row["ply"]
        if not isinstance(family, str) or not family.strip():
            raise ValueError("Expected a layout family")
        if split not in groups or splits.setdefault(family, split) != split:
            raise ValueError(f"Invalid or overlapping split for {family}")
        if type(ply) is not int or ply < 1 or ply % 2 != 1:
            raise ValueError("An attacking fork needs an odd, positive ply")
        pair = np.asarray(row["x"], dtype=np.float32)
        if pair.shape != (2, league.WIDTH) or not np.isfinite(pair).all():
            raise ValueError(f"Expected two finite vectors of width {league.WIDTH}")
        counts = stats[split]
        counts["rows"] += 1
        sign, reason = preference(row["y"], strict)
        if sign is None:
            counts[reason] += 1
            continue
        if np.array_equal(pair[0], pair[1]):
            counts["identical"] += 1
            continue
        counts[reason] += 1
        counts["alternative" if sign > 0 else "baseline"] += 1
        groups[split].append((family, torch.from_numpy(pair), sign))

    data = {}
    for split, group in groups.items():
        sizes = Counter(f for f, _, _ in group)
        stats[split].update(
            families=sum(v == split for v in splits.values()),
            used_families=len(sizes),
            pairs=len(group),
        )
        data[split] = [(x, sign, 1.0 / sizes[family]) for family, x, sign in group]
    return data["train"], data["valid"], stats


def pack(rows, device):
    x, signs, weights = zip(*rows, strict=True)
    w = torch.tensor(weights, device=device, dtype=torch.float32)
    return (
        torch.stack(x).to(device),
        torch.tensor(signs, device=device, dtype=torch.float32),
        w / w.sum(),
    )


def margins(logits, signs):
    return signs * (logits[:, 1] - logits[:, 0])


@torch.no_grad()
def evaluate(model, data):
    x, signs, weights = data
    gap = margins(model(x).squeeze(-1), signs)
    return dict(
        loss=float(weights @ F.softplus(-gap)),
        accuracy=float(weights @ (gap > 0).float()),
        matched=int((gap > 0).sum()),
        tied=int((gap == 0).sum()),
        pairs=len(gap),
    )


def fit(parent, train, valid, device, seed=121231, epochs=32):
    if not train or not valid:
        raise ValueError("Need at least one usable attack preference in each split")
    torch.manual_seed(seed)
    x, signs, weights = pack(train, device)
    validation = pack(valid, device)
    anchor = league.network(parent, device).requires_grad_(False)
    before = evaluate(anchor, validation)
    reference = anchor(x).squeeze(-1)
    history = []
    best = None
    # Sparse labels fit in one batch. Penalize drift in both action logits, including
    # a shared shift that the pairwise objective cannot see on a longer shortlist.
    for rate, penalty in product((1e-5, 5e-5, 2e-4), (0.01, 0.1)):
        net = league.network(parent, device)
        opt = torch.optim.Adam(net.parameters(), lr=rate)
        for epoch in range(1, epochs + 1):
            logits = net(x).squeeze(-1)
            logistic = F.softplus(-margins(logits, signs))
            drift = (logits - reference).square().mean(-1)
            loss = weights @ (logistic + penalty * drift)
            opt.zero_grad(set_to_none=True)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(net.parameters(), 3, error_if_nonfinite=True)
            opt.step()
            if epoch not in (1, 4, 8, 16, epochs):
                continue
            metrics = dict(epoch=epoch, lr=rate, penalty=penalty, **evaluate(net, validation))
            history.append(metrics)
            if best is None or metrics["loss"] < best["loss"]:
                best = metrics
                model = league.export(parent, net)
    check = evaluate(league.network(model, device), validation)
    if any(check[k] != best[k] for k in check):
        raise ValueError("Exported policy does not reproduce validation scores")
    return model, dict(before=before, selected=best, history=history)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--parent", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    parser.add_argument("--seed", type=int, default=121231)
    parser.add_argument(
        "--strict",
        action="store_true",
        help="Require both defenders to strictly prefer the same move",
    )
    parser.add_argument("rows", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    train, valid, stats = examples(league.read_rows([args.rows]), args.strict)
    print(json.dumps(stats), flush=True)
    if not train or not valid:
        parser.error("Need at least one usable attack preference in each split")
    parent = json.loads(args.parent.read_text())
    model, report = fit(parent, train, valid, args.device, args.seed)
    report.update(
        stats=stats,
        seed=args.seed,
        device=args.device,
        strict=args.strict,
        parent_sha256=league.digest(args.parent),
        inputs={str(args.rows): league.digest(args.rows)},
    )
    args.out.mkdir(exist_ok=True, parents=True)
    for name, obj in (("attack", model), ("fit", report)):
        (args.out / f"{name}.json").write_text(json.dumps(obj, allow_nan=False) + "\n")
    print(report["before"], report["selected"], flush=True)


if __name__ == "__main__":
    main()
