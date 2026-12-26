"""Distinct targets for a finished raid and the score under a fixed action budget."""

from typing import NamedTuple

import torch
from torch import nn
from torch.nn import functional as F

if __package__:
    from . import raid_attack_phase as phase
else:
    import raid_attack_phase as phase


class BudgetAttack(phase.ContinuationAttack):
    """The extra head predicts the star distribution at the end of the budget.

    The controller may keep using natural outcomes. Budgeted outcomes share the
    action encoder, with separate parameters and no input from a future state.
    """

    def __init__(self, *, balance_orders=False):
        super().__init__(balance_orders=balance_orders)
        self.at_budget = nn.Linear(self.outcomes.in_features, 4)

    def forward(self, x):
        scores, hidden = self._continuation_scores(x)
        scores["at_budget"] = self.at_budget(hidden).masked_fill(~x["legal"][..., None], 0)
        return scores


class Outcome(NamedTuple):
    natural: int | None
    budget: int | None


MISSING = Outcome(None, None)


def outcome(branch, limit):
    """A limit may be a valid training target only at the declared paid horizon."""
    paid = branch["paid"]
    if type(limit) is not int or limit < 1 or type(paid) is not int or not 0 <= paid <= limit:
        raise ValueError("Invalid raid budget")
    stop = branch["stop"]
    if stop == "limit":
        level = branch.get("at_stop", branch["stars"])
        if paid != limit or branch["stars"] not in (None, level):
            raise ValueError("Inconsistent cut-off")
    elif stop in ("surrender", "terminal"):
        level = branch["stars"]
        if stop == "surrender" and level != 0:
            raise ValueError("Surrender cannot award stars")
    else:
        raise ValueError("Unknown stopping condition")
    if type(level) is not int or not 0 <= level <= 3:
        raise ValueError("Missing or invalid score")
    return Outcome(None if stop == "limit" else level, level)


def threshold_loss(logits, labels):
    """Mean binary log loss of reaching at least 1, 2 and 3 stars. -1 masks a row."""
    if logits.shape != (*labels.shape, 4) or labels.dtype != torch.long:
        raise ValueError("Expected one integer per four-way prediction")
    if bool(((labels < -1) | (labels > 3)).any()):
        raise ValueError("Invalid budget label")
    # Use log probabilities on each side of each threshold to avoid cancellation.
    z = logits.float().log_softmax(-1)
    below = torch.logcumsumexp(z, -1)[..., :3]
    above = torch.logcumsumexp(z.flip(-1), -1)[..., :3].flip(-1)
    valid = labels != -1
    pos = labels[..., None] > torch.arange(3, device=labels.device)
    terms = -torch.where(pos, above, below).mean(-1)
    return terms.masked_fill(~valid, 0).sum() / valid.sum().clamp_min(1)


def paired_losses(pred, actions, final, budget):
    """One or two actions per row. Only fully settled pairs inform preferences."""
    shape = (pred["policy"].shape[0], 2)
    if any(v.shape != shape or v.dtype != torch.long for v in (actions, final, budget)):
        raise ValueError("Expected two native action slots per position")
    if bool(
        ((actions < 0) | (actions >= pred["policy"].shape[1]) | (final < -1) | (final > 3)).any()
    ):
        raise ValueError("Invalid action index or natural outcome")
    idx = torch.arange(shape[0], device=actions.device)[:, None]
    count = (final >= 0).sum().clamp_min(1)

    def natural(logits):
        return (
            F.cross_entropy(
                logits.reshape(-1, 4), final.reshape(-1), ignore_index=-1, reduction="sum"
            )
            / count
        )

    future = natural(pred["outcomes"][idx, actions])
    state = natural(pred["stars"][:, None].expand(-1, 2, -1))
    by_limit = threshold_loss(pred["at_budget"][idx, actions], budget)
    y, z = final.unbind(-1)
    valid = (y >= 0) & (z >= 0)
    sign = (y - z).float().sign()
    a, b = actions.unbind(-1)
    row = idx[:, 0]
    pref = pred["preference"][row, a] - pred["preference"][row, b]
    weight = (
        valid.float()
        * torch.where(sign == 0, 0.15, 1.0)
        * torch.where((y > 0) != (z > 0), 1.5, 1.0)
    )
    preference = (
        torch.where(sign == 0, 0.5 * pref.square(), F.softplus(-sign * pref)) * weight
    ).sum() / weight.sum().clamp_min(1.0)
    gap = pred["policy"][row, a] - pred["policy"][row, b]
    mask = valid & (sign != 0)
    policy = (F.softplus(-sign * gap) * mask).sum() / mask.sum().clamp_min(1)
    return dict(state=state, future=future, preference=preference, policy=policy, by_limit=by_limit)
