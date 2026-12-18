"""Balanced self-play, Gumbel distillation and independent laboratory promotion."""

import hashlib
from collections import Counter

import numpy as np


def opponent_mix(families, pools, *, seed):
    """Use exact quotas per twenty starts, before observing any outcomes."""
    quotas = dict(champion=8, archive=5, aggressive=3, unusual=2, imitation=2)
    if (
        not families
        or len(families) % 20
        or len(set(families)) != len(families)
        or set(pools) != set(quotas)
        or any(not v for v in pools.values())
    ):
        raise ValueError("Expected distinct families in groups of twenty and five pools")

    def order(f):
        return hashlib.sha256(f"{seed}/{f}".encode()).digest()

    result = {}
    labels = [k for k, n in quotas.items() for _ in range(n)]
    seen = Counter()
    for i, f in enumerate(sorted(families, key=order)):
        key = labels[i % 20]
        pool = pools[key]
        result[f] = (key, pool[seen[key] % len(pool)])
        seen[key] += 1
    return [result[f] for f in families]


def gumbel_records(games, budget, *, split):
    """Use improved conditional distributions, never the halving visit counts."""
    if split not in ("train", "tune") or type(budget) is not int or budget < 2:
        raise ValueError("Expected training or tuning roots with a fixed budget")
    records = []
    seen = set()
    for game in games:
        f = game["family"]
        if not f or f in seen or game["split"] != split:
            raise ValueError("Duplicate or unexpected family")
        seen.add(f)
        last = 0
        for frame in game["frames"]:
            g = frame["gumbel"]
            actions = g["actions"]
            n = len(actions)
            x = np.asarray(g["inputs"], np.float32)
            target = np.asarray(g["target"], np.float64)
            indices = g["source_indices"]
            visits = g["visits"]
            i = g["selected_index"]
            if (
                not last < frame["reply"]
                or g["budget"] != budget
                or not 1 <= n <= min(32, budget)
                or len(indices) != n
                or len(set(indices)) != n
                or any(type(j) is not int or not 0 <= j < g["legal"] for j in indices)
                or len(visits) != n
                or any(type(j) is not int or j <= 0 for j in visits)
                or sum(visits) != budget
                or type(i) is not int
                or not 0 <= i < n
                or actions[i] != frame["played"]
                or x.shape != (n, 105)
                or not np.isfinite(x).all()
                or np.any(x[:, -1] != 0)
                or target.shape != (n,)
                or not np.isfinite(target).all()
                or target.min() < 0
                or abs(target.sum() - 1) > 1e-5
            ):
                raise ValueError("Invalid native Gumbel menu or replay")
            last = frame["reply"]
            if n > 1:
                records.append((f, x, target / target.sum()))
    if not records:
        raise ValueError("No informative Gumbel roots")
    return records


def distill(parent, train, tune, *, device, steps=32):
    """Train a native v10 student only on train families. No tuning on match results."""
    import torch

    if __package__:
        from .train_raid_full_policy import Head, _log_policy, _search_batch
    else:
        from train_raid_full_policy import Head, _log_policy, _search_batch
    from copy import deepcopy

    if not train or not tune or {r[0] for r in train} & {r[0] for r in tune} or steps < 1:
        raise ValueError("Expected disjoint nonempty train and tune sets")
    net = Head(parent, 1).to(device)

    def batch(rows):
        freq = Counter(r[0] for r in rows)
        w = torch.tensor([1 / (freq[f] * len(freq)) for f, *_ in rows], device=device)
        data = _search_batch([(x, t, np.zeros_like(t)) for _, x, t in rows], device)
        with torch.no_grad():
            anchor = _log_policy(net, data).exp()
        return data, w, anchor

    tr, va = batch(train), batch(tune)

    @torch.no_grad()
    def metrics(b):
        data, w, _ = b
        y = data[:, :, 105]
        z = _log_policy(net, data)
        return dict(
            roots=len(w),
            nll=float(w @ (-(y * z).sum(1))),
            top=float(w @ (z.argmax(1) == y.argmax(1)).float()),
        )

    report = dict(before=metrics(va), train_before=metrics(tr))
    optimizer = torch.optim.Adam(net.parameters(), lr=0.0003)
    data, w, anchor = tr
    for _ in range(steps):
        logp = _log_policy(net, data)
        loss = -w @ (((data[:, :, 105] + 0.5 * anchor) * logp).sum(1))
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 2.0, error_if_nonfinite=True)
        optimizer.step()
    report.update(after=metrics(va), train_after=metrics(tr))
    child = deepcopy(parent)
    net.cpu().export(child)
    return child, report


def paired_gate(stars, *, attack, attempts, min_maps=200, draws=10000, seed=171226):
    """Compare two models on identical families vs multiple frozen opponents.

    Dimensions are family, opponent, parent/challenger. -1 denotes an unsettled
    game. Require evidence on both wins and stars. Allocate error over both
    sides, both metrics, and all planned promotion attempts.
    """
    y = np.asarray(stars)
    if (
        y.ndim != 3
        or y.shape[1] < 2
        or y.shape[2] != 2
        or not np.issubdtype(y.dtype, np.integer)
        or np.any((y < -1) | (y > 3))
        or type(attack) is not bool
        or type(attempts) is not int
        or attempts < 1
        or draws < 10000
        or min_maps < 200
    ):
        raise ValueError("Invalid common panel or promotion schedule")
    mask = (y >= 0).all(axis=(1, 2))
    n = int(mask.sum())
    r = dict(attempted=len(mask), complete=n, promote=False)
    if not n:
        return r
    x = y[mask]
    sign = 1 if attack else -1

    def gains(a, b):
        return sign * np.stack([(b > 0).astype(int) - (a > 0), b - a], axis=-1)

    delta = gains(x[:, :, 0], x[:, :, 1])
    worst = gains(
        np.where(y[:, :, 0] < 0, 3 if attack else 0, y[:, :, 0]),
        np.where(y[:, :, 1] < 0, 0 if attack else 3, y[:, :, 1]),
    ).sum((0, 1))
    by_map = delta.mean(1)
    rng = np.random.default_rng(seed)
    means = np.empty((draws, 2))
    for k in range(0, draws, 128):
        indices = rng.integers(n, size=(min(128, draws - k), n))
        means[k : k + 128] = by_map[indices].mean(1)
    alpha = 0.05 / (4 * attempts)
    bounds = np.quantile(means, alpha, axis=0)
    informative = int((delta[:, :, 0] != 0).any(1).sum())
    passed = (
        n >= min_maps
        and n >= 0.8 * len(mask)
        and informative >= 20
        and draws * alpha >= 10
        and (bounds > 0).all()
        and (worst > 0).all()
        and (delta.sum(0) >= 0).all()
        and ((y[:, :, 1] < 0).sum(0) <= (y[:, :, 0] < 0).sum(0)).all()
    )
    r.update(
        promote=bool(passed),
        win_star_change=by_map.mean(0).tolist(),
        lower=bounds.tolist(),
        informative=informative,
        alpha=alpha,
        worst=worst.tolist(),
    )
    return r
