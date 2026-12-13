"""Action-conditioned cross-attention for native history value checkpoints."""

import copy
import math

import torch
from torch import nn
from torch.nn import functional as F


def relative_inputs(local, tokens):
    """Match the two native axes in cells / 16. Coordinates in the trace use cells / 128."""
    xy = (tokens[:, None, :, :2] - local[:, :, None, 28:30]) * 8
    dx, dy = xy.unbind(-1)
    d = torch.maximum(dx.abs(), dy.abs())
    return torch.stack(
        (
            dx,
            dy,
            dx.abs(),
            dy.abs(),
            d,
            (1 + d * 16).reciprocal(),
            (d <= 3 / 16).to(d.dtype),
            (d == 0).to(d.dtype),
        ),
        dim=-1,
    )


class RaidAttention(nn.Module):
    """Two independent eight-channel heads. Keep the parent at initialization."""

    def __init__(self, *, distance_prior=True):
        super().__init__()
        self.query = nn.Linear(56, 16)
        self.key = nn.Linear(32, 16)
        self.value = nn.Linear(32, 16)
        self.out = nn.Linear(16, 4)
        with torch.no_grad():
            self.out.weight.zero_()
            self.out.bias.zero_()
            if distance_prior:
                # The first head starts local and the second can inspect the whole board.
                self.query.weight[0].zero_()
                self.query.bias[0] = math.sqrt(8)
                self.key.weight[0].zero_()
                self.key.weight[0, 28] = -3
                self.key.bias[0] = 0

    def forward(self, local, tokens, present):
        if present.dtype != torch.bool or present.shape != tokens.shape[:2]:
            raise ValueError("Expected one boolean mask entry per object")
        if local.size(0) != tokens.size(0) or not present.any(dim=1).all():
            raise ValueError("Each position needs at least one board object")
        # Split object and relative projections to avoid materializing a copy
        # of every object's 24 channels per action.
        n, a = local.shape[:2]
        t = tokens.size(1)
        rel = relative_inputs(local, tokens)

        def project(layer):
            base = F.linear(tokens, layer.weight[:, :24], layer.bias)
            delta = F.linear(rel, layer.weight[:, 24:])
            return (base[:, None] + delta).reshape(n, a, t, 2, 8)

        q = self.query(local).reshape(n, a, 1, 2, 8)
        logits = (q * project(self.key)).sum(-1) / math.sqrt(8)
        weights = logits.masked_fill(~present[:, None, :, None], -torch.inf).softmax(2)
        context = (weights.unsqueeze(-1) * project(self.value)).sum(2)
        return self.out(context.reshape(n, a, 16))

    @torch.no_grad()
    def checkpoint(self, parent, scale=1.0):
        """Freeze the residual on top of a compatible board/history or local model."""
        if parent["format"] not in ("warzone-history-value-v1", "warzone-history-value-v2"):
            raise ValueError("Expected a v1 or v2 parent")
        checkpoint = copy.deepcopy(parent)
        if checkpoint["format"] == "warzone-history-value-v1":
            checkpoint["center"].extend([0.0] * 56)
            checkpoint["scale"].extend([1.0] * 56)
            for row in checkpoint["hidden"]["weights"]:
                row.extend([0.0] * 56)
        checkpoint["format"] = "warzone-history-value-v3"
        checkpoint["attention"] = {}
        for name, layer in self.named_children():
            factor = scale if name == "out" else 1.0
            w, b = layer.weight * factor, layer.bias * factor
            if not all((v.abs() <= 100).all() for v in (w, b)):
                raise ValueError("Nonfinite or out-of-range attention weights")
            checkpoint["attention"][name] = dict(weights=w.tolist(), bias=b.tolist())
        return checkpoint
