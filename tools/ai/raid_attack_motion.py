"""Hierarchical native attack policy and geometric hints from the observed board.

The engine supplies legal actions. Distance hints are approximations, never
legality checks. The phase encoder can supply minimum firing distances.
These hints do not simulate movement before an attack or special ammunition.
"""

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

SCHEMA = "raid-spatial-motion-v2"
FEATURES = 20
KINDS = 5


def features(x, *, minimum=None, holding=0):
    """Compare the current firing position with the proposed destination.

    Work on unique (unit, cell) pairs. Ordinary shots remain at the shooter's
    origin even though Rust encodes the target location as the action cell.
    """
    u = x["units"]
    xy = x["xy"]
    a = x["command"]
    if holding:
        # A free Hold has a destination for range calculations only. Keep the
        # native menu unchanged for policy logits, costs and label alignment.
        a = a.copy()
        a[a[:, 0] == 0] = [2, holding, 0, *xy[holding - 1]]
    result = np.zeros((len(a), FEATURES), np.float32)
    rows = np.flatnonzero(a[:, 0] >= 2)
    if not len(rows):
        return result
    kind, actor, target = (a[rows, i] for i in range(3))
    actor = actor - 1
    old = xy[actor].astype(np.int32)
    new = np.where((kind == 3)[:, None], old, a[rows, 3:]).astype(np.int32)
    endpoints = np.r_[old, new]
    id_pair = np.tile(actor, 2)
    # A single cell can be reached by several units of different ranges.
    keys = (id_pair.astype(np.int64) * 1024 + endpoints[:, 0]) * 1024 + endpoints[:, 1]
    _, first, reverse = np.unique(keys, return_index=True, return_inverse=True)
    loc = endpoints[first]
    me = id_pair[first]
    foe = x["live"] & (u[:, 13:16] > 0).any(1) & (u[:, 12] == 0)
    if foe.any():
        b = u[foe]
        extent = np.rint(b[:, 2:4] * 4).astype(np.int32).clip(min=1)
        low = xy[foe].astype(np.int32) - extent // 2
        high = low + extent - 1
        z = np.empty((len(me), 7), np.float32)
        # Bound transient memory on large native menus.
        for start in range(0, len(me), 256):
            sl = slice(start, start + 256)
            dx, dy = (loc[sl, j, None] for j in (0, 1))
            d = np.maximum(
                np.maximum(low[:, 0] - dx, dx - high[:, 0]),
                np.maximum(low[:, 1] - dy, dy - high[:, 1]),
            ).clip(min=0)
            radius = np.rint(8 * u[me[sl], 7])[:, None]
            reach = d <= radius
            danger = (d <= np.rint(b[:, 7] * 8)) & (b[:, 6] > 0)
            if minimum is not None:
                reach &= d >= minimum[me[sl], None]
                danger &= d >= minimum[foe]
            nearest = d.min(1)
            hq = np.where(b[:, 15] > 0, d, 48).min(1)
            z[sl] = np.column_stack(
                [
                    nearest.clip(max=24) / 24,
                    (nearest - radius[:, 0]).clip(-8, 24) / 24,
                    reach.any(1),
                    reach.sum(1).clip(max=12) / 12,
                    (reach & (b[:, 14] > 0)).any(1),
                    danger.sum(1).clip(max=12) / 12,
                    hq.clip(max=48) / 48,
                ]
            )
        before, after = np.split(z[reverse.reshape(-1)], 2)
        result[rows, :7] = before
        result[rows, 7:14] = after
        result[rows, 14] = before[:, 0] - after[:, 0]
        result[rows, 15] = before[:, 6] - after[:, 6]
    result[rows, 16] = (np.abs(new - old).max(1) / 12).clip(max=1)
    attacks = target > 0
    missile = rows[attacks]
    if len(missile):
        refs = target[attacks] - 1
        # Legal stationary shots give an observable proxy for supporting fire.
        shots = a[a[:, 0] == 3]
        counts = np.bincount(shots[:, 2], minlength=len(u) + 1)
        result[missile, 17] = counts[refs + 1].clip(max=10) / 10
        result[missile, 18] = (u[actor[attacks], 6] / (2 * u[refs, 4].clip(min=1 / 32))).clip(max=2)
        result[missile, 19] = np.abs(xy[refs] - new[attacks]).max(1).clip(max=24) / 24
    return result


def group_log_probs(scores, index, mask, groups):
    """Masked log softmax per group. Absent groups have no mass or gradient."""
    low = torch.finfo(scores.dtype).min
    size = (scores.shape[0], groups)
    peak = scores.new_full(size, low)
    peak.scatter_reduce_(1, index, scores.detach().masked_fill(~mask, low), reduce="amax")
    centered = (scores - peak.gather(1, index)).masked_fill(~mask, low)
    total = scores.new_zeros(size).scatter_add_(1, index, centered.exp())
    log_total = total.clamp_min(1).log()
    return (centered - log_total.gather(1, index)).masked_fill(~mask, low), peak + log_total


class MotionHead(nn.Module):
    """P(kind) P(actor | kind) P(command | actor, kind), with legal masks."""

    def __init__(self, width, joint):
        super().__init__()
        self.command = nn.Sequential(nn.Linear(joint + FEATURES, 64), nn.GELU(), nn.Linear(64, 3))
        self.order = nn.Sequential(
            nn.Linear(width + KINDS * 2, 48), nn.GELU(), nn.Linear(48, KINDS)
        )

    def forward(self, state, joint, x):
        legal = x["legal"]
        kind, actor = x["command"][..., :2].unbind(-1)
        per_actor = x["units"].shape[1] + 1
        groups = KINDS * per_actor
        key = kind * per_actor + actor
        local, which, fire = self.command(torch.cat([joint, x["tactical"]], -1)).unbind(-1)
        given, _ = group_log_probs(local, key, legal, groups)
        # Log-mean-exp prevents a unit with many similar moves getting a
        # higher score solely because it occupies more rows of the menu.
        count = local.new_zeros((len(local), groups)).scatter_add_(1, key, legal.to(local.dtype))
        present = count > 0
        _, actor_logits = group_log_probs(which, key, legal, groups)
        actor_logits = (actor_logits - count.clamp_min(1).log()).reshape(-1, KINDS, per_actor)
        live = present.reshape(-1, KINDS, per_actor)
        n = live.sum(-1)
        active = n > 0
        low = torch.finfo(local.dtype).min
        # Keep the inactive softmax finite even for an empty action menu.
        flat = actor_logits.masked_fill(~live, low)
        log_actor = flat.log_softmax(-1).flatten(1)
        best = flat.amax(-1).masked_fill(~active, 0)
        order = self.order(torch.cat([state, best, n.float().log1p()], -1)).masked_fill(
            ~active, low
        )
        log_kind = F.log_softmax(order, -1)
        adjustment = log_actor.gather(1, key) + log_kind.gather(1, kind)
        policy = (given + adjustment).masked_fill(~legal, low)
        return dict(policy=policy, fire=fire, order=order)
