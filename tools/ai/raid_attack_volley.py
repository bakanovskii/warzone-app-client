"""Refine stationary shot targets while preserving the original initiator mix."""

import math

import torch
from torch import nn
from torch.nn import functional as F

if __package__:
    from .raid_attack_motion import group_log_probs
else:
    from raid_attack_motion import group_log_probs

SCHEMA = "raid-spatial-volley-v3.1"
HINTS = 8


def select_shot(actions, priors):
    """Return a native index conditional on Shot, or None without shot mass.

    Sum probabilities over initiators before choosing the target. Preserve
    each original command so the shooter still determines Hyena move order.
    """
    mass = {}
    best = {}
    for i, (action, p) in enumerate(zip(actions, priors, strict=True)):
        if not math.isfinite(p) or p < 0:
            raise ValueError("Invalid action probability")
        if action[0] != 3 or p == 0:
            continue
        target = action[2]
        mass[target] = mass.get(target, 0.0) + float(p)
        if target not in best or p > best[target][0]:
            best[target] = (p, i)
    if not mass:
        return None
    target = max(mass, key=lambda k: (mass[k], -k))
    return best[target][1]


def aggregate(values, target, shot, slots):
    """Sum a per-order quantity by target. Slot zero is the absent unit."""
    return values.new_zeros((len(values), slots)).scatter_add_(
        1, target, values.masked_fill(~shot, 0)
    )


def supporting_damage(x, raw):
    """Charge-capable allies can join at direct range without a Shot row."""
    batch, actor = torch.where((raw[..., 11] > 0) & (raw[..., 12] > 0) & (raw[..., 6] > 0))
    shooter = raw[batch, actor]
    cells = F.pad(x["xy"], (0, 0, 1, 0))
    size = (raw[batch, :, 2:4] * 4).round().clamp_min(1)
    low = cells[batch] - (size / 2).floor()
    pos = cells[batch, actor, None, :]
    distance = torch.maximum(low - pos, pos - (low + size - 1)).amax(-1).clamp_min(0)
    in_range = distance <= (8 * shooter[:, 7:8]).round()
    strength = (16 * shooter[:, 6:7]).round()
    resist = (
        (shooter[:, 10:11] == 0) & ((raw[batch, :, 9] * 16).round() == 7) & (raw[batch, :, 8] > 0)
    )
    damage = torch.where(resist, ((strength + 1) / 2).floor(), strength)
    result = raw.new_zeros(raw.shape[:2])
    return result.index_add_(0, batch, damage * in_range)


def estimates(x, raw, shot):
    """Menu-based estimate of primary damage, excluding rays and secondary hits.

    BoardTeacher omits unit IDs, the artillery blind flag and some supporting
    shooters. Use mobile defenders as a proxy for units. The head can learn
    corrections to these estimates. Rust remains authoritative for settlement.
    """
    actor, target = x["command"][..., 1:3].unbind(-1)
    slots = raw.shape[1]
    strength = (raw[:, :, 6] * 16).round().gather(1, actor)
    ability = (raw[:, :, 9] * 16).round()
    light = raw[:, :, 10] == 0
    infantry = light & (raw[:, :, 13] > 0) & (raw[:, :, 8] > 0)
    sniper = (ability.gather(1, actor) == 11) & infantry.gather(1, target)
    resist = (
        light.gather(1, actor)
        & (ability.gather(1, target) == 7)
        & (raw[:, :, 8].gather(1, target) > 0)
    )
    power = torch.where(sniper, strength * 2, strength)
    power = torch.where(resist, ((power + 1) / 2).floor(), power)
    count = aggregate(torch.ones_like(power), target, shot, slots)
    direct = shot & (raw[..., 11].gather(1, actor) == 0)
    damage = aggregate(power, target, direct, slots) + supporting_damage(x, raw)
    hp = (raw[:, :, 4] * 32).round().clamp_min(1)
    loss = torch.minimum(hp, damage)
    return torch.stack(
        [
            count.log1p(),
            damage / 32,
            loss / 32,
            loss / hp,
            (damage >= hp).float(),
            (damage - hp).clamp_min(0) / 32,
            (hp - loss) / 32,
            (hp / damage.clamp_min(1)).clamp(max=8) / 8,
        ],
        -1,
    )


def inputs(x, state, units, policy):
    """Construct one row per target from the frozen spatial model."""
    kind, _, target = x["command"][..., :3].unbind(-1)
    shot = (kind == 3) & x["legal"]
    _, base = group_log_probs(policy, target, shot, units.shape[1])
    valid = base > torch.finfo(base.dtype).min
    log_prior = base.log_softmax(1).masked_fill(~valid, 0)
    raw = F.pad(x["units"], (0, 0, 1, 0))
    hints = estimates(x, raw, shot)
    features = torch.cat(
        [state[:, None].expand_as(units), units, raw, log_prior.unsqueeze(-1) / 8, hints], -1
    )
    return features, base, valid


class VolleyHead(nn.Module):
    """A shared residual on log P(target | Shot), initially the identity."""

    def __init__(self, width):
        super().__init__()
        self.net = nn.Sequential(
            nn.Linear(width * 2 + 17 + 1 + HINTS, 64),
            nn.GELU(),
            nn.Linear(64, 32),
            nn.GELU(),
            nn.Linear(32, 1),
        )
        nn.init.zeros_(self.net[-1].weight)
        nn.init.zeros_(self.net[-1].bias)

    def scores(self, features, base, valid):
        return (base + self.net(features).squeeze(-1)).masked_fill(
            ~valid, torch.finfo(base.dtype).min
        )

    def forward(self, x, state, units, policy):
        features, base, valid = inputs(x, state, units, policy)
        scores = self.scores(features, base, valid)
        # Reallocate only the mass of Shot. Applying a single log ratio per
        # target leaves P(initiator | target, Shot) and free-move choices intact.
        delta = (scores.log_softmax(-1) - base.log_softmax(-1)).masked_fill(~valid, 0)
        kind, _, target = x["command"][..., :3].unbind(-1)
        return torch.where((kind == 3) & x["legal"], policy + delta.gather(1, target), policy)
