"""Mode selection for paid human attacks with an unchanged spatial policy."""

import hashlib
import io
from pathlib import Path

import torch
from torch import nn

if __package__:
    from . import raid_attack_human as human
else:
    import raid_attack_human as human

SCHEMA = "raid-human-mode-v1"
WIDTH = 1 + 9 + 4 * (17 + human.EXTRA) + 8


@torch.no_grad()
def _features(policy, items):
    """Compare visible targets and available units, stripping any conditional labels."""
    if policy.training or any(p.requires_grad for p in policy.parameters()):
        raise ValueError("Expected a frozen policy in evaluation mode")
    visible = [dict(x, command=x["command"][:0], geometry=x["geometry"][:0]) for x in items]
    x = human.batch(visible, next(policy.parameters()).device)
    out = policy(x)
    scores = out["scores"]
    both = out["valid"].any(-1).all(-1)
    margin = (out["mode"][:, 1] - out["mode"][:, 0]).masked_fill(~both, 0)
    legal = out["valid"]
    odds = scores.softmax(-1) * legal
    obj = torch.cat([x["units"], x["extra"]], dim=-1)
    count = legal.sum(-1)
    confidence = odds.amax(-1)
    mean = (odds @ obj).flatten(1)
    # Pool equally across tied maxima. Never prefer an earlier unit slot.
    best = (scores == scores.amax(-1, keepdim=True)) & legal
    top = ((best.float() @ obj) / best.sum(-1, keepdim=True).clamp_min(1)).flatten(1)
    fire = legal[:, 0]
    active = x["units"][..., 6] > 0
    squad = x["units"][..., 12] > 0
    damage = x["extra"][..., 7] > 0
    extra = torch.stack(
        [
            (fire & active).sum(-1),
            (fire & damage).sum(-1),
            (squad & active).sum(-1),
            ((x["extra"][..., 2] > 0) & squad).sum(-1),
        ],
        -1,
    )
    features = torch.cat(
        [
            margin[:, None],
            x["g"],
            top,
            mean,
            count.float().log1p(),
            confidence,
            extra.float().log1p(),
        ],
        -1,
    )
    return features, legal.any(-1)


def extract(policy, items):
    """Return frozen features and a mask for decisions with both modes."""
    features, available = _features(policy, items)
    return features, available.all(-1)


class ModeHead(nn.Module):
    """Hold the parent logits fixed and learn a correction to log odds of moving."""

    def __init__(self, *, linear=False):
        super().__init__()
        self.register_buffer("center", torch.zeros(WIDTH))
        self.register_buffer("scale", torch.ones(WIDTH))
        self.linear = linear
        self.delta = (
            nn.Sequential(nn.Linear(1, 1))
            if linear
            else nn.Sequential(nn.Linear(WIDTH, 32), nn.GELU(), nn.Linear(32, 1))
        )
        nn.init.zeros_(self.delta[-1].weight)
        nn.init.zeros_(self.delta[-1].bias)

    @torch.no_grad()
    def normalize_from(self, x):
        if x.ndim != 2 or x.size(1) != WIDTH or not x.size(0) or not torch.isfinite(x).all():
            raise ValueError("Invalid training features")
        self.center.copy_(x.mean(0))
        self.scale.copy_(x.std(0, unbiased=False).clamp_min(0.02))

    def forward(self, x):
        z = ((x - self.center) / self.scale).clamp(-5, 5)
        return x[:, 0] + self.delta(z[:, :1] if self.linear else z).squeeze(-1)


def load(parent, checkpoint, device="cpu"):
    """Load a frozen pair using the exact bytes that trained the correction."""
    data = torch.load(checkpoint, map_location="cpu", weights_only=True)
    raw = Path(parent).read_bytes()
    if (
        data.get("schema") != SCHEMA
        or type(data.get("linear")) is not bool
        or data.get("parent") != hashlib.sha256(raw).hexdigest()
    ):
        raise ValueError("Incompatible mode checkpoint or parent")
    policy = human.load(io.BytesIO(raw), device).requires_grad_(False)
    head = ModeHead(linear=data["linear"])
    head.load_state_dict(data["model"])
    if any(not t.isfinite().all() for t in head.state_dict().values()) or (head.scale <= 0).any():
        raise ValueError("Invalid mode parameters")
    return policy, head.eval().to(device).requires_grad_(False)


@torch.inference_mode()
def move_probability(policy, head, items):
    """Probability of moving on paid decisions with at least one attack or move."""
    if head.training or next(policy.parameters()).device != head.center.device:
        raise ValueError("Use an evaluation head on the policy device")
    if not items:
        return head.center.new_empty(0)
    features, available = _features(policy, items)
    if not available.any(-1).all():
        raise ValueError("Expected a paid move or attack")
    return torch.where(available.all(-1), head(features).sigmoid(), available[:, 1].float())
