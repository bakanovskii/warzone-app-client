"""Rank matched raid openings by a distribution of paired star differences."""

from itertools import combinations

import numpy as np
import torch
from torch import nn

if __package__:
    from . import raid_landing_value as value
else:
    import raid_landing_value as value

SCHEMA = "raid-landing-pairs-v1"
VARIANTS = ("contact", "spatial", "tactical")
TACTICAL = 16
WIDTH = value.TOTALS + value.CONTACT + value.spatial.WIDTH + 4 + TACTICAL


def comparisons(series, names):
    """Match both outcomes within each guard and budget. Keep draws in bin three."""
    if len(set(names)) != len(names) or len(names) < 2:
        raise ValueError("Expected distinct alternatives")
    seen = set()
    outcomes = []
    for r in series:
        key = (r["guard"], r["budget"])
        if key in seen:
            raise ValueError("Duplicate continuation")
        seen.add(key)
        scores = {}
        for name in names:
            if name not in r["games"]:
                raise ValueError("Incomplete continuation menu")
            g = r["games"][name]
            s = g["stars"]
            if g["stop"] == "terminal":
                if type(s) is not int or not 0 <= s <= 3:
                    raise ValueError("Invalid terminal result")
            elif g["stop"] not in ("turn_limit", "repetition") or s is not None:
                raise ValueError("Invalid incomplete game")
            scores[name] = s
        outcomes.append(scores)
    for a, b in combinations(names, 2):
        bins = [3 + s[a] - s[b] for s in outcomes if s[a] is not None and s[b] is not None]
        if bins:
            yield a, b, np.bincount(bins, minlength=7).astype(np.float32) / len(bins), len(bins)


def exposure(x, actions):
    """Approximate firing risk with visible ranges. Only native orders count as legal."""
    u, xy = x["units"], x["xy"]
    own = np.flatnonzero(x["live"] & (u[:, 12] > 0))
    foe = np.flatnonzero(x["live"] & (u[:, 13] > 0) & (u[:, 6] > 0))
    objectives = np.flatnonzero(x["live"] & (u[:, 14] > 0) & (u[:, 12] == 0))

    def distance(to):
        return np.abs(xy[own, None] - xy[to]).max(-1)

    dist = distance(foe)
    incoming = dist <= 8 * u[foe, 7]
    damage = incoming @ (16 * u[foe, 6])
    hp = 32 * u[own, 4]
    # Maximum one-shot risk and total area pressure are separate estimates.
    single = (incoming * (16 * u[foe, 6])).max(1, initial=0)
    armed_count = incoming.sum(1)
    spread = np.abs(xy[own] - xy[own].mean(0)).max(1)
    legal = np.asarray(actions, dtype=np.int64).reshape(-1, 5)
    fire = legal[legal[:, 0] >= 3]
    actor, target = np.unique(fire[:, 1:3], axis=0).T - 1
    lethal = u[actor, 6] >= 2 * u[target, 4]
    closest = distance(objectives).min(1, initial=64)
    stats = [
        (damage > 0).mean(),
        (single >= hp).mean(),
        (damage >= hp).mean(),
        np.minimum(damage / hp, 3).mean(),
        armed_count.mean(),
        armed_count.max(),
        spread.mean(),
        spread.max(),
        closest.mean(),
        closest.min(),
        (dist <= 8 * u[own, 7, None]).sum(1).mean(),
        len(np.unique(target[lethal])),
        len(np.unique(target[lethal & (u[target, 6] > 0)])),
        len(np.unique(target[lethal & (u[target, 14] > 0)])),
        np.isin(own, np.unique(actor)).mean(),
        np.isin(own[single < hp], np.unique(actor)).sum() / len(own),
    ]
    return np.log1p(np.asarray(stats, dtype=np.float32))


@torch.no_grad()
def features(parent, boards):
    """Freeze the parent, including its normalization, and cache opening features."""
    if parent.training or parent.variant != "combined" or not boards:
        raise ValueError("Expected frozen combined encoder and nonempty batch")
    rows = [value.encode(b) for b in boards]
    hints = np.stack([exposure(x, b["actions"]) for x, b in zip(rows, boards, strict=True)])
    batch = value.batch(rows, parent.center.device)
    aggregate = batch["aggregate"]
    z = parent.encoder.context(batch)[0]
    standardized = ((aggregate - parent.center) / parent.scale).clamp(-5, 5)
    p = parent.readout(torch.cat([standardized, z], -1)).softmax(-1)
    out = torch.cat([aggregate, z, p, torch.as_tensor(hints, device=z.device)], -1)
    if out.shape != (len(boards), WIDTH) or not out.isfinite().all():
        raise ValueError("Invalid opening features")
    return out


class PairRanker(nn.Module):
    """One utility per landing. Symmetric scale terms leave the order transitive."""

    def __init__(self, variant):
        super().__init__()
        if variant not in VARIANTS:
            raise ValueError("Invalid pair model")
        self.variant = variant
        self.register_buffer("center", torch.zeros(WIDTH))
        self.register_buffer("scale", torch.ones(WIDTH))
        self.individual = nn.Sequential(
            nn.Linear(WIDTH, 24), nn.GELU(), nn.Linear(24, 1, bias=False)
        )
        self.magnitude = nn.Sequential(nn.Linear(WIDTH * 2, 16), nn.GELU(), nn.Linear(16, 4))

    @torch.no_grad()
    def normalize_from(self, train):
        if (
            train.ndim != 2
            or train.shape[1] != WIDTH
            or len(train) < 2
            or not train.isfinite().all()
        ):
            raise ValueError("Invalid training features")
        self.center.copy_(train.mean(0))
        self.scale.copy_(train.std(0, unbiased=False).clamp_min(0.01))

    def inputs(self, x):
        z = ((x - self.center) / self.scale).clamp(-4, 4)
        if self.variant == "contact":
            z[..., value.TOTALS + value.CONTACT :] = 0
        elif self.variant == "spatial":
            z[..., -TACTICAL:] = 0
        return z

    def utility(self, x):
        return self.individual(self.inputs(x)).squeeze(-1)

    def forward(self, a, b):
        x, y = self.inputs(a), self.inputs(b)
        s = self.individual(x) - self.individual(y)
        bias = self.magnitude(torch.cat([(x + y) * 0.5, (x - y).abs()], -1))
        k = torch.arange(-3, 4, device=s.device)
        return bias[..., k.abs()] + s * k


def load(path, parent_sha, device="cpu"):
    data = torch.load(path, map_location="cpu", weights_only=True)
    if data.get("schema") != SCHEMA or data.get("parent") != parent_sha:
        raise ValueError("Wrong schema or frozen parent")
    model = PairRanker(data["variant"])
    model.load_state_dict(data["model"])
    if not all(t.isfinite().all() for t in model.state_dict().values()) or (model.scale <= 0).any():
        raise ValueError("Invalid ranker parameters")
    return model.eval().to(device)
