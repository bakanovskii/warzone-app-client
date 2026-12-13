"""Learn a native four-class afterstate head from matched PvP continuations."""

import argparse
import gzip
import json
import os
from collections import Counter
from itertools import combinations, product
from pathlib import Path

import numpy as np
import torch
from torch.nn import functional as F


def examples(positions):
    """Match actions only on attackers with official outcomes for both actions."""
    seen = set()
    splits = {}
    train, valid = [], []
    counts = Counter()
    for row in positions:
        family, split = row["family"], row["split"]
        key = (family, row["position_id"])
        if not family or key in seen:
            raise ValueError(f"Missing family or duplicate decision {key}")
        seen.add(key)
        if split not in ("train", "valid") or splits.setdefault(family, split) != split:
            raise ValueError(f"Invalid or overlapping layout split for {family}")
        x = np.asarray(row["x"], dtype=np.float64)
        if x.ndim != 2 or x.shape[1] != 135 or not np.isfinite(x).all():
            raise ValueError(f"Expected 135 finite features per action in {key}")
        outcomes = row["outcomes"]
        if not outcomes:
            raise ValueError(f"No attack styles in {key}")
        for style, payouts in outcomes.items():
            if len(payouts) != len(x) or any(
                y is not None and (type(y) is not int or y not in range(4)) for y in payouts
            ):
                raise ValueError(f"Invalid settlements in {key}, {style}")
            if split == "valid" and None not in payouts and len(payouts) > 1:
                valid.append((family, x, payouts))
        for i, j in combinations(range(len(x)), 2):
            paired = [
                (p[i], p[j]) for p in outcomes.values() if p[i] is not None and p[j] is not None
            ]
            if not paired:
                continue
            if np.array_equal(x[i], x[j]):
                counts[split + "_identical"] += len(paired)
                continue
            changed = sum(a != b for a, b in paired)
            counts[split + "_pairs"] += len(paired)
            counts[split + "_different"] += changed
            if split == "train":
                # Both the mean and worst response use exactly the same set of styles.
                hist = np.eye(4)[paired].mean(axis=0)
                worst = np.eye(4)[np.max(paired, axis=0)]
                train.append((family, x[[i, j]], hist, worst, i == 0, bool(changed)))
    if not train or not valid:
        raise ValueError("Need training pairs and fully settled validation choices")
    return train, valid, dict(counts)


def export_head(weights, bias, output, intercept, center, scale):
    """Fold standardization and the mean of three logit vectors into one native head."""
    seeds, width, hidden = weights.shape
    w = weights.transpose(1, 2).reshape(-1, width).double() / scale.double()
    b = bias.reshape(-1).double() - w @ center.double()
    o = output.reshape(-1, 4).double() / seeds
    c = intercept.double().mean((0, 1))
    if seeds * hidden > 128 or any((~t.isfinite() | (t.abs() > 1000)).any() for t in (w, b, o, c)):
        raise ValueError("Head exceeds native checkpoint limits")
    return dict(
        standalone=True,
        side="attack",
        spatial=[],
        output_bias=c.tolist(),
        hidden=[
            dict(weights=h, bias=v, output=p)
            for h, v, p in zip(w.tolist(), b.tolist(), o.tolist(), strict=True)
        ],
    )


def training_grid(hist, worst):
    # Separate decisions can share a family while having only one matched attacker.
    # In that case all risk settings train exactly the same network for each seed.
    risk = [0.0] if np.array_equal(hist, worst) else [0.0, 0.35, 1.0]
    return list(product([119, 135], risk, [0.05, 0.5], [0.15, 1.0], [False, True]))


def pair_weights(ids, membership, anchor, different, ties, reference_only, balance):
    """Normalize by family, optionally separating informative and tied comparisons."""
    allowed = torch.where(reference_only > 0, anchor[None], 1.0)

    def normalize(w):
        return w / (w @ membership)[:, ids].clamp_min(0.001)

    if balance:
        # A family with only ties would otherwise regain full weight after normalization.
        contrasts = normalize(allowed * different[None])
        draws = normalize(allowed * (1.0 - different[None]))
        contrasts /= contrasts.sum(1, keepdim=True).clamp_min(1.0)
        draws /= draws.sum(1, keepdim=True).clamp_min(1.0)
        w = contrasts + ties * draws
    else:
        w = normalize(torch.where(different[None] > 0, 1.0, ties) * allowed)
    return w / w.sum(1, keepdim=True).clamp_min(0.001)


def training_support(train, valid, selected, balance):
    """Report effective comparisons after masks and per-layout normalization."""
    family, _, _, _, anchor, different = zip(*train, strict=True)
    _, _, _, tie_weight, reference_only = selected["parameters"]
    ids = torch.as_tensor(np.unique(family, return_inverse=True)[1], dtype=torch.long)
    changed = torch.tensor(different, dtype=torch.float32)
    weights = pair_weights(
        ids,
        F.one_hot(ids).float(),
        torch.tensor(anchor, dtype=torch.float32),
        changed,
        torch.tensor([[float(tie_weight)]]),
        torch.tensor([[float(reference_only)]]),
        balance,
    )[0]
    active = weights > 0
    return dict(
        active_pairs=int(active.sum()),
        active_families=int(ids[active].unique().numel()),
        active_contrasts=int((active & changed.bool()).sum()),
        contrast_weight=float(weights @ changed),
        validation_decisions=len(valid),
        validation_families=len({f for f, _, _ in valid}),
        validation_improvable=sum(min(y) < y[0] for _, _, y in valid),
    )


def fit(train, valid, device, seed=121226, balance=False):
    torch.manual_seed(seed)

    def tensor(x):
        return torch.as_tensor(np.asarray(x), device=device, dtype=torch.float32)

    family, xs, hist, worst, anchor, different = zip(*train, strict=True)
    family_ids = np.unique(family, return_inverse=True)[1]
    ids = torch.as_tensor(family_ids, device=device)
    membership = F.one_hot(ids).float()
    count = Counter(r[0] for r in valid)
    max_actions = max(len(r[1]) for r in valid)
    vx = np.zeros((len(valid), max_actions, 135))
    paid = np.full((len(valid), max_actions), -1)
    for i, (_, features, stars) in enumerate(valid):
        vx[i, : len(stars)] = features
        paid[i, : len(stars)] = stars
    pay = tensor(paid)
    validation_weights = tensor([1 / count[f] for f, _, _ in valid])
    validation_weights /= validation_weights.sum()
    x = tensor(xs)
    center = x.mean((0, 1))
    scale = x.flatten(0, 1).std(0).clamp(min=0.1)
    base = ((x - center) / scale).flatten(0, 1)
    validation = ((tensor(vx) - center) / scale).flatten(0, 1)
    # The same three initializations are reused across every configuration.
    grid = training_grid(hist, worst)
    seeds = 3
    size = len(grid) * seeds

    def column(j):
        return tensor([conf[j] for conf in grid]).repeat_interleave(seeds)[:, None]

    mask = (torch.arange(135, device=device)[None, :] < column(0)).float()[:, :, None]
    risk, auxiliary, ties, reference_only = (column(i) for i in range(1, 5))
    mix = risk[:, :, None, None]
    dist = tensor(hist)[None] * (1 - mix) + tensor(worst)[None] * mix
    levels = tensor(range(4))
    delta = (dist[:, :, 1] - dist[:, :, 0]) @ levels
    w = pair_weights(
        ids, membership, tensor(anchor), tensor(different), ties, reference_only, balance
    )

    def init(*shape):
        return torch.nn.Parameter(
            (torch.randn(seeds, *shape, device=device) * 0.06).repeat(len(grid), 1, 1)
        )

    weight, bias, output, intercept = init(135, 32), init(1, 32), init(32, 4), init(1, 4)

    def predict(inputs):
        return F.relu(inputs @ (weight * mask) + bias) @ output + intercept

    opt = torch.optim.AdamW([weight, bias, output, intercept], lr=0.007, weight_decay=0.01)
    best = None
    history = []
    for epoch in range(1, 81):
        logp = predict(base).view(size, len(x), 2, 4).log_softmax(-1)
        estimate = logp.exp() @ levels
        difference = estimate[:, :, 1] - estimate[:, :, 0]
        ce = -(logp * dist).sum(-1).mean(-1)
        loss = F.smooth_l1_loss(difference, delta, beta=0.3, reduction="none") + auxiliary * ce
        opt.zero_grad()
        (loss * w).sum().backward()
        opt.step()
        if epoch not in (10, 25, 50, 80):
            continue
        with torch.no_grad():
            logits = predict(validation).view(len(grid), seeds, len(valid), max_actions, 4)
            scores = torch.cat([logits.mean(1, keepdim=True), logits], 1).softmax(-1) @ levels
            scores = scores.masked_fill(pay[None, None] < 0, 1e7)
            minimum, choice = scores.min(-1)
            for margin in (0.025, 0.1, 0.25):
                use = scores[:, :, :, 0] - minimum > margin
                pick = torch.where(use, choice, 0)
                gain = pay[:, 0] - pay.expand(*pick.shape, max_actions).gather(
                    -1, pick[..., None]
                ).squeeze(-1)
                gain = (gain * validation_weights).sum(-1)
                ranks = 0.5 * (gain[:, 0] + gain[:, 1:].mean(-1) - gain[:, 1:].std(-1))
                changes = use[:, 0].sum(-1)
                for j, score in enumerate(ranks.tolist()):
                    item = dict(
                        parameters=grid[j],
                        epoch=epoch,
                        margin=margin,
                        score=score,
                        stars_saved=gain[j].tolist(),
                        changes=int(changes[j]),
                    )
                    history.append(item)
                    if (
                        item["changes"] < max(4, len(valid) // 20)
                        or best
                        and score <= best["score"]
                    ):
                        continue
                    best = item
                    k = slice(j * seeds, (j + 1) * seeds)
                    head = export_head(
                        (weight * mask)[k], bias[k], output[k], intercept[k], center, scale
                    )
    if best is None:
        raise ValueError("No candidate changed enough validation decisions")
    return head, best, history


def read_rows(paths):
    for path in paths:
        with (gzip.open if path.suffix == ".gz" else open)(path, "rt") as source:
            yield from map(json.loads, source)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--balance-contrasts",
        action="store_true",
        help="Normalize families separately for pairs with different and equal payouts",
    )
    parser.add_argument("--value", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    parser.add_argument("rows", type=Path, nargs="+")
    args = parser.parse_args()
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    train, valid, stats = examples(read_rows(args.rows))
    parent = json.loads(args.value.read_text())
    if not parent.get("pvp_head"):
        parser.error("Expected a four-class parent value head")
    head, best, history = fit(train, valid, args.device, balance=args.balance_contrasts)
    args.out.mkdir(parents=True, exist_ok=True)
    checkpoint = dict(parent, pvp_objective_head=head)
    report = dict(
        counts=stats,
        selected=best,
        validation=history,
        balance_contrasts=args.balance_contrasts,
        support=training_support(train, valid, best, args.balance_contrasts),
    )
    for name, obj in (("value", checkpoint), ("fit", report)):
        (args.out / (name + ".json")).write_text(json.dumps(obj, allow_nan=False) + "\n")
    print(stats, best)
