"""Offline selector for matched deployments with two simulated enemy replies."""

import hashlib
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_landing_plan as plan
    from .raid_landing_select import signature
else:
    import raid_landing_plan as plan
    from raid_landing_select import signature


def load(checkpoints, device="cpu"):
    models = []
    for path, ranker in checkpoints:
        parent = plan.pairs.value.load(path, device)
        key = hashlib.sha256(Path(path).read_bytes()).hexdigest()
        models.append((parent, plan.load(ranker, key, device)))
    if not models or len({m.variant for _, m in models}) != 1:
        raise ValueError("Supply at least one model and a single feature variant")
    return models


@torch.inference_mode()
def choose(models, prefixes):
    """Return layout index and mean relative scores. Put the fallback first.

    Supply only attack decision boards in chronological order. A truncated
    preview for any layout keeps the fallback and produces no scores.
    """
    prefixes = list(prefixes)
    if not models or not prefixes or any(not 1 <= len(p) <= 3 for p in prefixes):
        raise ValueError("Expected models and nonempty native previews")
    if len({m.variant for _, m in models}) != 1 or any(m.training for _, m in models):
        raise ValueError("Expected one frozen model variant")
    if any(signature(p[0]) != signature(prefixes[0][0]) for p in prefixes[1:]):
        raise ValueError("Changed opening roster or objectives")
    if any(len(p) < 3 for p in prefixes):
        return 0, None
    # Identical rollouts can have slightly different round-off at different
    # positions of a padded batch. Evaluate a repeated preview only once.
    unique = []
    ids = []
    for p in prefixes:
        if p not in unique:
            unique.append(p)
        ids.append(unique.index(p))
    features = plan.features([m for m, _ in models], unique)
    scores = torch.stack([m.utility(x) for (_, m), x in zip(models, features, strict=True)])
    means = scores.mean(0).cpu().numpy()[ids]
    if not np.isfinite(means).all():
        raise ValueError("Non-finite preview scores")
    return int(np.flatnonzero(means >= means.max() - 1e-6)[0]), means.tolist()
