"""Rank extra defence search proposals with a linear score on native v10 inputs.

Each contrast is (family, preferred_action, other_action) from the same position.
The exported dot product orders candidates for search, never the final action.
"""

from collections import defaultdict

import numpy as np
import torch
from torch.nn import functional as F

if __package__:
    from .train_raid_full_policy import batch
else:
    from train_raid_full_policy import batch


def _data(pairs, device, star_pairs=()):
    x, mass = batch(pairs, device, star_pairs=star_pairs)
    return x.double(), mass.double() / mass.double().sum()


def _solve(x, mass, penalty):
    # No intercept is identifiable in pair differences. The full-batch solve
    # starts at zero and leaves all constant features at exactly zero.
    delta = x[:, 0] - x[:, 1]
    weights = delta.new_zeros(delta.size(1), requires_grad=True)
    opt = torch.optim.LBFGS([weights], max_iter=80, line_search_fn="strong_wolfe")

    def closure():
        opt.zero_grad()
        loss = mass @ F.softplus(-(delta @ weights)) + penalty * weights.square().sum()
        loss.backward()
        return loss

    opt.step(closure)
    return weights.detach().float().tolist()


def _scores(data, weights):
    x, mass = data
    v = x.new_tensor(weights)
    if v.shape != (105,) or not torch.isfinite(v).all():
        raise ValueError("Expected 105 finite proposal weights")
    scores = x @ v
    margin = scores[:, 0] - scores[:, 1]
    credit = (margin > 0).double() + 0.5 * (margin == 0).double()
    return dict(accuracy=float(mass @ credit), loss=float(mass @ F.softplus(-margin))), credit


def evaluate(weights, pairs, *, device, seed):
    """Report accuracy with equal family mass and a bootstrap over families."""
    measurements, credit = _scores(_data(pairs, device), weights)
    grouped = defaultdict(list)
    for (family, _, _), hit in zip(pairs, credit.tolist(), strict=True):
        grouped[family].append(hit)
    rates = np.array([np.mean(group) for group in grouped.values()])
    rng = np.random.default_rng(seed)
    draws = np.concatenate([rng.choice(rates, (100, len(rates))).mean(1) for _ in range(100)])
    return dict(
        **measurements,
        pairs=len(pairs),
        families=len(grouped),
        accuracy_ci95=np.quantile(draws, (0.025, 0.975)).tolist(),
    )


def fit(train_pairs, tune_pairs, *, seed, device, star_pairs=(), tune_star_pairs=()):
    """Keep proposals disabled unless ranking and loss both improve."""
    train = {f for f, _, _ in train_pairs}
    tune = {f for f, _, _ in tune_pairs}
    star_train = {f for f, _, _ in star_pairs}
    star_tune = {f for f, _, _ in tune_star_pairs}
    if (train | star_train) & (tune | star_tune):
        raise ValueError("Overlapping train and tuning families")
    info = dict(
        train=dict(
            families=len(train),
            pairs=len(train_pairs),
            star_families=len(star_train),
            star_pairs=len(star_pairs),
        ),
        tune=dict(
            families=len(tune),
            pairs=len(tune_pairs),
            star_families=len(star_tune),
            star_pairs=len(tune_star_pairs),
        ),
        seed=seed,
        history=[],
        selected=None,
    )
    if not train or not tune:
        return None, dict(info, skipped="missing train or tuning contrasts")
    data = _data(train_pairs, device, star_pairs)
    valid = _data(tune_pairs, device)
    secondary = _data(tune_star_pairs, device) if tune_star_pairs else None
    baseline, _ = _scores(valid, [0.0] * 105)
    info["baseline"] = baseline
    selected = None
    best = (baseline["accuracy"], -baseline["loss"])
    for penalty in (10.0, 3.0, 1.0, 0.3, 0.1):
        weights = _solve(*data, penalty)
        metrics, _ = _scores(valid, weights)
        item = dict(penalty=penalty, **metrics)
        if secondary is not None:
            stars, _ = _scores(secondary, weights)
            item.update(star_accuracy=stars["accuracy"], star_loss=stars["loss"])
        info["history"].append(item)
        rank = (metrics["accuracy"], -metrics["loss"])
        if metrics["accuracy"] <= baseline["accuracy"] or metrics["loss"] >= baseline["loss"]:
            continue
        if rank > best:
            selected, best = weights, rank
            info["selected"] = item
    if selected is None:
        return None, dict(info, skipped="no tuning gain")
    info["tune"].update(evaluate(selected, tune_pairs, device=device, seed=seed))
    if secondary is not None:
        info["tune"]["stars"] = evaluate(selected, tune_star_pairs, device=device, seed=seed)
    return selected, info
