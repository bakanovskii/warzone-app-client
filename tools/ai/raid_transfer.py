"""Measure defence ranking on the following cohort before it enters replay.

Each row holds a family and the better and worse choices at a single fork.
The signal here concerns ranking, not tournament win rate or promotion.
"""

from math import comb

import numpy as np
import torch

if __package__:
    from .train_raid_full_policy import batch
    from .train_raid_line_value import contrast_batch, contrast_margin
    from .train_raid_star_self_play import ENTITY_FINISH, Head, training_head
else:
    from train_raid_full_policy import batch
    from train_raid_line_value import contrast_batch, contrast_margin
    from train_raid_star_self_play import ENTITY_FINISH, Head, training_head

KEYS = ("policy", "value", "policy_stars", "value_stars")


def _credit(net, x, key):
    scores = net(x)
    if key.startswith("value"):
        margin = contrast_margin(scores, stars=key == "value_stars")
    else:
        margin = scores[:, 0, 0] - scores[:, 1, 0]
    if not torch.isfinite(scores).all() or not torch.isfinite(margin).all():
        raise ValueError("Non-finite defence prediction")
    return (0.5 + 0.5 * margin.sign()).numpy()


def _interval(delta):
    if len(delta) < 2:
        return None
    rng = np.random.default_rng(151226)
    means = np.concatenate([rng.choice(delta, (100, len(delta))).mean(1) for _ in range(100)])
    return np.quantile(means, (0.025, 0.975)).tolist()


def _compare(key, rows, models, excluded):
    if not rows:
        return dict(
            pairs=0,
            families=0,
            parent=None,
            candidate=None,
            delta=None,
            delta_ci95=None,
            better=0,
            worse=0,
            sign_p=None,
            regressed=False,
        )
    labels = [family for family, _, _ in rows]
    if any(not isinstance(f, str) or not f.strip() for f in labels):
        raise ValueError("Missing defence transfer family")
    if excluded.intersection(labels):
        raise ValueError("Overlapping transfer and prior families")
    if key.startswith("value"):
        x, _ = contrast_batch(rows, set(labels), "cpu")
        if (x[:, 0] == x[:, 1]).all(dim=1).any():
            raise ValueError("Indistinguishable value inputs")
    else:
        x, _ = batch(rows, "cpu")
    # Keep both predictions paired and give every family equal mass.
    families, index, sizes = np.unique(labels, return_inverse=True, return_counts=True)
    before, after = [np.bincount(index, weights=_credit(net, x, key)) / sizes for net in models]
    delta = after - before
    ci = _interval(delta)
    better = int((delta > 0).sum())
    worse = int((delta < 0).sum())
    changed = better + worse
    # A few families can give a degenerate bootstrap interval. Also require an
    # exact one-sided family sign test, Bonferroni corrected for four metrics.
    p = sum(comb(changed, k) for k in range(better + 1)) / (1 << changed)
    return dict(
        pairs=len(rows),
        families=len(families),
        parent=float(before.mean()),
        candidate=float(after.mean()),
        delta=float(delta.mean()),
        delta_ci95=ci,
        better=better,
        worse=worse,
        sign_p=p,
        regressed=ci is not None and ci[1] < 0 and p <= 0.05 / len(KEYS),
    )


@torch.no_grad()
def evaluate(parent_policy, parent_value, candidate_policy, candidate_value, pairs, *, excluded=()):
    """Evaluate four fresh pair lists. Pass prior train and tune families in excluded.

    A clear regression flags a possible rollback of the experimental learner.
    A neutral result, including missing evidence, does not certify improvement.
    """
    if set(pairs) != set(KEYS):
        raise ValueError("Expected four defence transfer pair lists")
    policies = parent_policy, candidate_policy
    if any(p.get("format") != ENTITY_FINISH for p in policies):
        raise ValueError("Expected v10 defence policies")
    # Head constructs random linear layers before copying the checkpoint.
    with torch.random.fork_rng(devices=[]):
        policy = [Head(p, 1) for p in policies]
        value = [Head(training_head(v, True), 4) for v in (parent_value, candidate_value)]
    excluded = set(excluded)
    metrics = {
        key: _compare(key, pairs[key], policy if key.startswith("policy") else value, excluded)
        for key in KEYS
    }
    regressions = [key for key, result in metrics.items() if result["regressed"]]
    return dict(regressed=bool(regressions), regressions=regressions, metrics=metrics)
