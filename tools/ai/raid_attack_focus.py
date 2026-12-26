"""Probe whether to keep firing, using cached features of a fixed human policy."""

import torch
from torch import nn

if __package__:
    from . import raid_attack_human as human
else:
    import raid_attack_human as human

SCHEMA = "human-focus-v1"
WIDTH = 9 + 3 * (17 + human.EXTRA) + 6


def eligible(observation, previous):
    """Previous is the one-based target of the last paid order, zero otherwise."""
    extra = observation["extra"]
    if not 1 <= previous <= len(extra):
        return False
    fire = (extra[:, :2] > 0).any(1)
    return bool(fire[previous - 1] and fire.sum() >= 2)


@torch.no_grad()
def extract(model, items, previous):
    """Summarize the prior target and alternatives without seeing the current order."""
    if len(previous) != len(items) or not all(
        eligible(item, slot) for item, slot in zip(items, previous, strict=True)
    ):
        raise ValueError("Expected a legal previous target and an alternative")
    if model.training or any(p.requires_grad for p in model.parameters()):
        raise ValueError("Cache only a frozen policy in evaluation mode")
    device = next(model.parameters()).device
    x = human.batch(items, device)
    scores = model(x)["scores"][:, 0]
    last = torch.as_tensor(previous, dtype=torch.long, device=device) - 1
    row = torch.arange(len(items), device=device)
    legal = x["extra"][..., :2].sum(-1) > 0
    other = legal.clone()
    other[row, last] = False
    alternatives = scores.masked_fill(~other, -torch.inf)
    best = alternatives.argmax(-1)
    weights = alternatives.softmax(-1)
    objects = torch.cat((x["units"], x["extra"]), -1)
    mean_other = (weights[..., None] * objects).sum(1)
    stats = torch.stack(
        [
            scores[row, last] - scores[row, best],
            scores[row, last] - alternatives.logsumexp(-1),
            scores.softmax(-1)[row, last],
            weights[row, best],
            -(weights * weights.clamp_min(1e-12).log()).sum(-1),
            other.sum(-1).float().log1p(),
        ],
        dim=1,
    )
    features = torch.cat([x["g"], objects[row, last], objects[row, best], mean_other, stats], dim=1)
    return features, scores, other


def classifier():
    return nn.Sequential(nn.Linear(WIDTH, 32), nn.GELU(), nn.Linear(32, 1))


def weights(base, switch, *, balanced):
    """Normalize once on training examples, preserving within-class weights."""
    if base.ndim != 1 or base.shape != switch.shape or switch.dtype != torch.bool:
        raise ValueError("Expected matching weights and Boolean labels")
    if not torch.isfinite(base).all() or not (base > 0).all() or not base.numel():
        raise ValueError("Invalid training weights")
    if not balanced:
        return base / base.mean()
    mass = torch.stack([base[~switch].sum(), base[switch].sum()])
    if not (mass > 0).all():
        raise ValueError("Both choices are required to balance classes")
    return base * (len(base) / 2) / mass[switch.long()]
