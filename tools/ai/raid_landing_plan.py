"""Score a deployment using a bounded preview of two native replies on the same board."""

import numpy as np
import torch
from torch import nn

if __package__:
    from . import raid_landing_pairs as pairs
    from .raid_landing_threat import extra_power
else:
    import raid_landing_pairs as pairs
    from raid_landing_threat import extra_power

SCHEMA = "raid-landing-plan-v1"
SPATIAL = pairs.value.spatial
DYNAMIC = SPATIAL.WIDTH + pairs.TACTICAL + 15
MOBILE = 6
SIZES = dict(start=pairs.WIDTH, replies=pairs.WIDTH + 2 * DYNAMIC)
WIDTH = SIZES["mobile"] = SIZES["replies"] + 3 * MOBILE


def snapshot(board):
    """Visible contacts and current forces, without search statistics or later outcomes."""
    x = SPATIAL.encode(board)
    u = x["units"]
    own = np.flatnonzero(x["live"] & (u[:, 12] > 0))
    foe = np.flatnonzero(x["live"] & (u[:, 13] > 0) & (u[:, 6] > 0))
    goals = np.flatnonzero(x["live"] & (u[:, 14] > 0))
    if not len(own):
        raise ValueError("No live raiders in the prefix")
    totals = []
    for ids in (own, foe, goals):
        totals.extend([len(ids), *u[ids][:, [4, 6, 8]].sum(0)])
    totals.extend([u[u[:, 15] > 0, 4].sum(), x["g"][2], x["g"][3]])
    contact = np.r_[pairs.exposure(x, board["actions"]), np.log1p(totals)]

    # Direct fire is geometric. Adding the maximum reachable charge avoids
    # counting two selected shooters or counting a direct shooter twice.
    distance = np.abs(x["xy"][own, None] - x["xy"][foe]).max(-1)
    static = (distance <= u[foe, 7] * 8) @ (16 * u[foe, 6])
    hp = 32 * u[own, 4]
    power = extra_power(board)
    extra = np.array([power[i] for i in own])
    lethal = (static < hp) & (static + extra >= hp)
    mobile = np.log1p(
        [
            (extra > 0).sum(),
            lethal.sum(),
            u[own[lethal], 6].sum(),
            (static + extra >= hp).sum(),
            np.minimum(extra / hp, 2).sum(),
            np.maximum(0, np.minimum(extra, hp - static)).sum(),
        ]
    )
    for key in ("command", "geometry", "legal"):
        x[key] = x[key][:0].copy()
    return x, contact, mobile


@torch.no_grad()
def features(parents, prefixes):
    """Return one feature matrix per frozen parent for a small batch of board triples."""
    if not parents or not prefixes or any(m.training or m.variant != "combined" for m in parents):
        raise ValueError("Expected frozen combined parents and a nonempty prefix batch")
    frames = []
    for boards in prefixes:
        if len(boards) != 3:
            raise ValueError("Expected the opening and two reply boards")
        for j, b in enumerate(boards):
            if (
                b["shape"] != boards[0]["shape"]
                or (j > 0 and len(b["units"]) < len(boards[j - 1]["units"]))
                or abs(b["globals"][1] * 80 - j) > 1e-4
                or b.get("phase", "regular") != "regular"
            ):
                raise ValueError("Misaligned rollout prefix")
            frames.append(snapshot(b))
    encoded, contacts, mobile = zip(*frames, strict=True)
    device = parents[0].center.device
    x = SPATIAL.batch(encoded, device)

    def block(values):
        return torch.as_tensor(np.stack(values), dtype=torch.float32, device=device)

    contact = block(contacts)
    charge = block(mobile).reshape(len(prefixes), -1)
    results = []
    for parent in parents:
        start = pairs.features(parent, [p[0] for p in prefixes])
        state = parent.encoder.context(x)[0]
        steps = torch.cat([state, contact], dim=-1).reshape(len(prefixes), 3, DYNAMIC)
        # Compare each post-reply position with the same deployment.
        changes = (steps[:, 1:] - steps[:, :1]).flatten(1)
        out = torch.cat([start, changes, charge], dim=1)
        if out.shape != (len(prefixes), WIDTH) or not out.isfinite().all():
            raise ValueError("Invalid features")
        results.append(out)
    return results


class PlanRanker(nn.Module):
    """Two relative scores per layout. Only differences have a meaning."""

    def __init__(self, variant):
        super().__init__()
        if variant not in SIZES:
            raise ValueError("Unknown preview variant")
        self.variant = variant
        self.register_buffer("center", torch.zeros(WIDTH))
        self.register_buffer("scale", torch.ones(WIDTH))
        self.head = nn.Sequential(nn.Linear(WIDTH, 24), nn.GELU(), nn.Linear(24, 2, bias=False))

    @torch.no_grad()
    def normalize_from(self, x):
        if x.ndim != 2 or len(x) < 2 or x.shape[1] != WIDTH or not x.isfinite().all():
            raise ValueError("Invalid training matrix")
        self.center.copy_(x.mean(0))
        self.scale.copy_(x.std(0, unbiased=False).clamp_min(0.01))

    def forward(self, x):
        z = ((x - self.center) / self.scale).clamp(-4, 4)
        z[..., SIZES[self.variant] :] = 0
        return self.head(z)

    def utility(self, x):
        return self(x).sum(-1)


def load(path, parent_sha, device="cpu"):
    data = torch.load(path, map_location="cpu", weights_only=True)
    if data["schema"] != SCHEMA or data["parent"] != parent_sha:
        raise ValueError("Wrong model or parent")
    m = PlanRanker(data["variant"])
    m.load_state_dict(data["model"])
    if not all(t.isfinite().all() for t in m.state_dict().values()) or (m.scale <= 0).any():
        raise ValueError("Invalid model")
    return m.eval().to(device)
