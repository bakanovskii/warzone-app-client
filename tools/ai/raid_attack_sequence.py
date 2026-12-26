"""Estimate relative terminal stars for short, simulated attack continuations.

Use one frozen spatial encoder for all candidates. A continuation consists of
an opening order, an optional reply position, and optionally a second order
followed by another reply. Only the two executed orders can enter the model.
"""

import torch
from torch import nn
from torch.nn import functional as F

if __package__:
    from . import raid_attack_spatial as net
else:
    import raid_attack_spatial as net


SCHEMA = "raid-spatial-sequence-v4"
STATE = net.WIDTH + 9 + 4 + 4 * 3 + 3
ORDER = 2 * net.WIDTH + 16 + 34 + 5 + 6 + net.volley.HINTS
WIDTHS = (STATE + ORDER, 2 * STATE + ORDER, 3 * STATE + 2 * ORDER)


def _summary(x):
    """Count surviving units, hit points and firepower in overlapping roles."""
    u = x["units"]
    alive = x["live"]
    sides = [
        u[..., 12] > 0,
        (u[..., 13] > 0) & (u[..., 6] > 0),
        (u[..., 13] > 0) & (u[..., 8] > 0),
        u[..., 14] > 0,
    ]
    roles = torch.stack(sides, 2) & alive[..., None]
    fields = torch.stack([torch.ones_like(u[..., 4]), u[..., 4], u[..., 6]], 2)
    totals = (roles.float().transpose(1, 2) @ fields).flatten(1)
    kind, actor, target = x["command"][..., :3].unbind(-1)
    shots = (kind == 3) & x["legal"]
    counts = [shots.sum(1)]
    for slot in (actor, target):
        present = net.volley.aggregate(shots.float(), slot, shots, u.shape[1] + 1)
        counts.append((present > 0).sum(1))
    return torch.cat([totals, torch.stack(counts, 1)], 1)


@torch.no_grad()
def encode_steps(encoder, rows, *, orders):
    """Encode equal-time observations from unrelated games or sibling branches."""
    if encoder.training or encoder.volley is None:
        raise ValueError("Expected a frozen spatial volley model in evaluation mode")
    items = [net.encode(row["input"]) for row in rows]
    if orders and any(
        type(row["chosen"]) is not int or not 0 <= row["chosen"] < len(item["command"])
        for row, item in zip(rows, items, strict=True)
    ):
        raise ValueError("Executed order outside the native menu")
    device = next(encoder.parameters()).device
    x = net.batch(items, device)
    state, units, patch = encoder.context(x)
    odds = encoder.value(state).softmax(1)
    summary = torch.cat([state, x["g"], odds, _summary(x)], 1)
    if not orders:
        return summary, odds, None
    b = torch.arange(len(items), device=device)
    chosen = torch.tensor([row["chosen"] for row in rows], device=device)
    kind, actor, target = x["command"][b, chosen, :3].unbind(-1)
    raw = F.pad(x["units"], (0, 0, 1, 0))
    shots = x["legal"] & (x["command"][..., 0] == 3)
    estimates = net.volley.estimates(x, raw, shots)
    order = torch.cat(
        [
            units[b, actor],
            units[b, target],
            patch[b, chosen],
            raw[b, actor],
            raw[b, target],
            F.one_hot(kind, num_classes=5).float(),
            x["geometry"][b, chosen],
            estimates[b, target] * (kind == 3)[:, None],
        ],
        1,
    )
    return summary, odds, order


def encode_sequences(encoder, trajectories, horizon=2):
    """Return one feature row per candidate and the frozen leaf star forecast.

    The shorter horizons are strict prefixes. Unreached positions cannot be
    replaced by the final score or by a synthetic empty board.
    """
    if horizon not in (0, 1, 2) or not trajectories:
        raise ValueError("Expected a nonempty batch with zero to two defence replies")
    if any(
        [r["ply"] for r in path[: horizon + 1]] != list(range(0, 2 * horizon + 1, 2))
        for path in trajectories
    ):
        raise ValueError("Missing or out-of-order attack observations")
    first, odds, action = encode_steps(encoder, [path[0] for path in trajectories], orders=True)
    parts = [first, action]
    for step in range(1, horizon + 1):
        after, odds, follow = encode_steps(
            encoder, [path[step] for path in trajectories], orders=step < horizon
        )
        parts.append(after - first)
        if follow is not None:
            parts.append(follow)
    features = torch.cat(parts, 1)
    if features.shape[1] != WIDTHS[horizon] or not torch.isfinite(features).all():
        raise ValueError("Invalid spatial sequence features")
    return features, odds @ torch.arange(4, device=odds.device, dtype=odds.dtype)


class SequenceRanker(nn.Module):
    """One shared score function independent of the order of alternatives."""

    def __init__(self, horizon):
        super().__init__()
        if horizon not in (0, 1, 2):
            raise ValueError("Unsupported horizon")
        self.horizon = horizon
        width = WIDTHS[horizon]
        self.register_buffer("center", torch.zeros(width))
        self.register_buffer("scale", torch.ones(width))
        self.score = nn.Sequential(
            nn.Linear(width, 24), nn.GELU(), nn.Dropout(0.15), nn.Linear(24, 1, bias=False)
        )

    @torch.no_grad()
    def normalize_from(self, training):
        if training.ndim != 2 or not len(training) or not torch.isfinite(training).all():
            raise ValueError("Invalid training features")
        self.center.copy_(training.mean(0))
        self.scale.copy_(training.std(0, unbiased=False).clamp_min(0.02))

    def forward(self, features):
        z = (features - self.center) / self.scale
        return self.score(z.clamp(-5, 5)).squeeze(-1)


def paired_loss(scores, stars, valid):
    """Mean squared error on star differences with one vote per position.

    A row contains alternative games from one starting position against the
    same opponent. Exclude padding and unsettled games. Keep true ties.
    """
    if (
        scores.ndim != 2
        or scores.shape != stars.shape
        or scores.shape != valid.shape
        or valid.dtype != torch.bool
        or not len(scores)
        or (valid.sum(1) < 2).any()
    ):
        raise ValueError("Expected at least two settled alternatives per position")
    observed = stars[valid]
    if not torch.isfinite(observed).all() or ((observed < 0) | (observed > 3)).any():
        raise ValueError("Invalid settled star count")
    pairs = valid.unsqueeze(2) & valid.unsqueeze(1)
    pairs = torch.triu(pairs, diagonal=1)
    error = (scores - stars).masked_fill(~valid, 0)
    differences = error.unsqueeze(2) - error.unsqueeze(1)
    return ((differences.square() * pairs).sum((1, 2)) / pairs.sum((1, 2))).mean()
