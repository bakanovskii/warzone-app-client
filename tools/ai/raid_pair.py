"""Compare each alternative with the command selected by a frozen v1 defender."""

import copy
import math

import torch
from torch import nn
from torch.nn import functional as F


def pair_inputs(x, stock, costs, *, reply=None, budget_before=None):
    """Use normalized v2 inputs and the margin-adjusted costs from the parent."""
    if x.ndim != 3 or x.size(2) != 207 or x.size(1) < 1:
        raise ValueError("Expected one or more actions with 207 inputs")
    if stock.shape != x.shape[:2] or costs.shape != stock.shape:
        raise ValueError("Expected one stock flag and one parent cost per action")
    parent = x[:, :1].expand_as(x)
    extra = torch.stack((stock, stock[:, :1].expand_as(stock), costs - costs[:, :1]), dim=2)
    parts = [x, parent, x - parent, extra]
    if reply is not None or budget_before is not None:
        if any(v is None or v.shape != (len(x),) for v in (reply, budget_before)):
            raise ValueError("Expected both reply and remaining budget per menu")
        context = torch.stack((reply.to(x) / 24, budget_before.to(x) / 8), dim=1)
        parts.append(context[:, None].expand(-1, x.size(1), -1))
    return torch.cat(parts, dim=2)


def pair_targets(stars):
    """Zero stars is a defence win. Mask unknown results and the parent itself."""
    base = stars[:, :1]
    valid = (base >= 0) & (stars >= 0)
    valid[:, 0] = False
    save = (base > 0) & (stars == 0)
    lose = (base == 0) & (stars > 0)
    return torch.stack((save, lose), dim=2).float(), valid


def choose_pair(logits, real, terminal, stock, threshold, risk):
    """A strict improvement must beat the parent. Stock wins alternative ties."""
    # Match the native scorer when two strong commands saturate float32.
    save, lose = logits.double().sigmoid().unbind(-1)
    score = save - risk * lose
    allowed = real & (terminal <= 0) & (terminal[:, :1] != 0)
    allowed[:, 0] = False
    score = score.masked_fill(~allowed, -torch.inf)
    best, index = score.max(1)
    tied = stock & (score == best[:, None])
    index = torch.where(tied.any(1), tied.long().argmax(1), index)
    return torch.where(best > threshold, index, 0)


class RaidPair(nn.Module):
    def __init__(self, *, context=False):
        super().__init__()
        self.context = context
        self.hidden = nn.Linear(626 if context else 624, 64)
        self.middle = nn.Linear(64, 32)
        self.out = nn.Linear(32, 2)

    def encode(self, pairs):
        return F.relu(self.middle(F.relu(self.hidden(pairs))))

    def forward(self, pairs):
        return self.out(self.encode(pairs))

    @torch.no_grad()
    def checkpoint(self, parent, norm, *, threshold, risk):
        if parent["format"] != "warzone-history-value-v1":
            raise ValueError("Expected a v1 parent")
        if not (-100 <= threshold <= 1 and 0 <= risk <= 100):
            raise ValueError("Invalid pair decision settings")
        center, scale = (v.tolist() for v in norm)
        if (
            len(center) != 207
            or len(scale) != 207
            or not all(math.isfinite(x) for x in center + scale)
            or min(scale) <= 0
        ):
            raise ValueError("Invalid pair normalization")
        pair = dict(center=center, scale=scale, threshold=threshold, risk=risk)
        if self.context:
            pair["context"] = True
        for name, layer in self.named_children():
            if not all((v.abs() <= 100).all() for v in (layer.weight, layer.bias)):
                raise ValueError("Invalid pair parameters")
            pair[name] = dict(weights=layer.weight.tolist(), bias=layer.bias.tolist())
        return dict(copy.deepcopy(parent), format="warzone-history-value-v4", pair=pair)


def joint_targets(stars, other):
    """Confirm a rescue against both opponents, or a lost win against either."""
    _, valid = pair_targets(stars)
    _, checked = pair_targets(other)
    known = valid & checked
    a, b = stars[:, :1], other[:, :1]
    save = ((a > 0) | (b > 0)) & (stars == 0) & (other == 0)
    lose = ((a == 0) & (stars > 0)) | ((b == 0) & (other > 0))
    return torch.stack((save & known, lose & known), dim=2).float(), known


def masked_rank(scores, gains, comparable, *, keep_ties=False):
    """Compare only verified actions with a fixed parent of relative value zero."""
    parent = torch.zeros_like(comparable)
    parent[:, 0] = True
    logits = scores.masked_fill(parent, 0).masked_fill(~(comparable | parent), -torch.inf)
    target = gains.masked_fill(parent, 0).masked_fill(~(comparable | parent), -torch.inf)
    best = target == target.max(dim=1, keepdim=True).values
    if keep_ties:
        # Unchanged reward gives no evidence that a replacement is needed.
        best = torch.where(best[:, :1], parent, best)
    # Sum probability over tied optima. The parent keeps empty rows finite.
    return logits.logsumexp(1) - logits.masked_fill(~best, -torch.inf).logsumexp(1)


def menu_loss(logits, outcomes, stars, other, terminal, *, risk=1.0):
    """One loss per menu. The auxiliary four-way outcome head is training-only."""
    single, valid = pair_targets(stars)
    joint, both = joint_targets(stars, other)

    def mean(value, mask):
        return value.masked_fill(~mask, 0).sum(1) / mask.sum(1).clamp_min(1)

    def binary(target, mask):
        raw = F.binary_cross_entropy_with_logits(logits, target, reduction="none")
        return mean(raw.sum(-1), mask)

    # Single-opponent evidence never supplies a missing joint observation.
    relative = binary(single, valid) + binary(joint, both)
    delta = (stars[:, :1] - stars).float()
    # Among equal winners teach the direction and magnitude of a star change.
    same = valid & (stars > 0) & (stars[:, :1] > 0)
    delta_targets = torch.stack((delta.relu(), (-delta).relu()), dim=2) / 9
    relative = relative + binary(delta_targets, same & (delta != 0))
    gain, loss = logits.sigmoid().unbind(-1)
    allowed = valid & (terminal <= 0) & (terminal[:, :1] != 0)
    scores = (gain - risk * loss) / 0.2
    individual_gain = 6 * (single[..., 0] - risk * single[..., 1]) + delta
    joint_gain = joint[..., 0] - risk * joint[..., 1]
    rank = masked_rank(scores, individual_gain, allowed)
    rank = rank + masked_rank(scores, joint_gain, allowed & both)
    absolute = F.cross_entropy(outcomes.transpose(1, 2), stars.clamp_min(0), reduction="none")
    return relative + rank + mean(absolute, stars >= 0)


def utility_targets(stars):
    """Split the change in normalized Mix cost into expected upside and downside."""
    _, valid = pair_targets(stars)
    cost = (stars.float() + 6 * (stars > 0)) / 9
    delta = (cost[:, :1] - cost).masked_fill(~valid, 0)
    return torch.stack((delta.relu(), (-delta).relu()), dim=2), valid


def continuation_preference(logits, original, replacement, before, after, *, risk=1.0):
    """Compare two executed alternatives even when neither is the Mix anchor.

    The caller must match both outcomes to their actual prefixes. Censored
    results and equal payouts give no preference. The Mix score is always zero.
    """
    gain, loss = logits.sigmoid().unbind(-1)
    scores = gain - risk * loss
    scores = torch.cat((torch.zeros_like(scores[:, :1]), scores[:, 1:]), dim=1)
    indices = torch.stack((original, replacement), dim=1)
    old, new = scores.gather(1, indices).unbind(1)
    known = (before >= 0) & (after >= 0)
    delta = (before + 6 * (before > 0) - after - 6 * (after > 0)).masked_fill(~known, 0)
    return F.softplus(delta.sign() * (old - new) / 0.2) * delta.abs() / 9


def utility_loss(logits, auxiliary, stars, other, terminal, *, rank, risk=1.0):
    """Fit one scalar utility in the native heads, with distinct auxiliary tasks."""
    targets, valid = utility_targets(stars)
    joint, both = joint_targets(stars, other)

    def mean(value, mask):
        return value.masked_fill(~mask, 0).sum(1) / mask.sum(1).clamp_min(1)

    def binary(outputs, labels, mask):
        raw = F.binary_cross_entropy_with_logits(outputs, labels, reduction="none")
        return mean(raw.sum(-1), mask)

    # Joint rescue is not an individual rescue. In particular swapping winners
    # across opponents must not invert the individual comparison on either row.
    per = binary(logits, targets, valid)
    per = per + binary(auxiliary[..., 4:], joint, both)
    absolute = F.cross_entropy(
        auxiliary[..., :4].transpose(1, 2), stars.clamp_min(0), reduction="none"
    )
    per = per + mean(absolute, stars >= 0)
    if rank:
        gain, loss = logits.sigmoid().unbind(-1)
        allowed = valid & (terminal <= 0) & (terminal[:, :1] != 0)
        values = targets[..., 0] - risk * targets[..., 1]
        per = per + masked_rank((gain - risk * loss) / 0.2, values, allowed, keep_ties=True)
    return per
