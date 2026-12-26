"""Train on the same candidate scores the attack controller uses to issue orders.

The tree winner is the first option of each review. Native indices address the
full action menu, which can include many actions outside the review. Only the
attacker's three prediction heads and the tree's pre-action statistics contribute
to the margins. Outcomes of paired games enter only in pair_loss().
"""

import math

import torch
from torch.nn import functional as F


def _options(options, size):
    if len(options) < 2:
        raise ValueError("A review needs the native order and at least one alternative")
    ids = []
    penalties = []
    for option in options:
        index, visits, q = option["index"], option["visits"], option["q"]
        if (
            type(index) is not int
            or not 0 <= index < size
            or index in ids
            or type(visits) is not int
            or visits <= 0
            or type(q) not in (int, float)
            or not math.isfinite(q)
        ):
            raise ValueError("Invalid candidate index, visit count or Q value")
        if not ids:
            penalty = 0.0
        else:
            base = options[0]
            penalty = (
                0.08
                + 0.08 * max(0.0, math.log(base["visits"] / visits))
                + 0.35 * max(0.0, base["q"] - q)
            )
            if not math.isfinite(penalty):
                raise ValueError("Non-finite candidate penalty")
        ids.append(index)
        penalties.append(penalty)
    return ids, penalties


def margins(scores, menus):
    """Return full-menu indices and differentiable margins in review order.

    menus contains a list of {index, visits, q} candidates for each position.
    Unused columns repeat the native index with a margin of negative infinity.
    Compute differences in the model's precision, then use double precision for
    the controller evidence and tree penalties, as in the scalar controller.
    """
    policy, preference, outcomes = (scores[k] for k in ("policy", "preference", "outcomes"))
    if (
        policy.ndim != 2
        or not len(menus)
        or len(menus) != len(policy)
        or preference.shape != policy.shape
        or outcomes.shape != (*policy.shape, 4)
        or policy.dtype not in (torch.float32, torch.float64)
        or any(x.dtype != policy.dtype or x.device != policy.device for x in (preference, outcomes))
    ):
        raise ValueError("Expected matched floating-point heads and one review per position")

    width = max(map(len, menus))
    rows = []
    penalties = []
    for options in menus:
        ids, costs = _options(options, policy.shape[1])
        pad = width - len(ids)
        rows.append(ids + [ids[0]] * pad)
        penalties.append(costs + [math.inf] * pad)
    indices = torch.tensor(rows, dtype=torch.long, device=policy.device)
    p = policy.gather(1, indices)
    pref = preference.gather(1, indices)
    # The continuation model uses the finite minimum to mark illegal actions.
    # Reject these before taking differences. A saturating tanh could otherwise
    # turn an illegal action or an overflow into a plausible finite margin.
    missing = torch.finfo(policy.dtype).min
    dp = p - p[:, :1]
    d_pref = pref - pref[:, :1]
    if bool(
        ((p == missing) | (pref == missing) | ~dp.isfinite() | ~d_pref.isfinite()).any()
        | ~outcomes.isfinite().all()
    ):
        raise ValueError("Masked action or invalid candidate score")

    probs = outcomes.softmax(-1)
    utility = probs @ probs.new_tensor([-1.0, 0.25, 0.60, 1.0])
    u = utility.gather(1, indices)
    evidence = (
        0.55 * d_pref.double().tanh() + 1.4 * (u - u[:, :1]).double() + 0.06 * dp.double().tanh()
    )
    return indices, evidence - evidence.new_tensor(penalties)


def _check(indices, scores):
    if (
        indices.ndim != 2
        or indices.dtype != torch.long
        or scores.shape != indices.shape
        or not scores.is_floating_point()
        or indices.device != scores.device
        or bool(((indices < 0) | scores.isnan() | scores.isposinf()).any())
    ):
        raise ValueError("Expected native indices and finite or masked controller margins")


def select(indices, scores):
    """Return one native index per row, retaining the first option on a tie."""
    _check(indices, scores)
    if not scores.shape[1] or not bool(scores[:, 0].isfinite().all()):
        raise ValueError("Missing native candidate")
    return indices.gather(1, scores.argmax(-1, keepdim=True)).squeeze(1)


def pair_loss(indices, scores, actions, natural):
    """Mean logistic loss and mask for two executable, differently scored orders.

    actions contains two full-menu indices per position. A missing order,
    repeated index, tied score or unfinished game (-1) contributes no gradient.
    A batch without usable pairs returns a differentiable zero.
    """
    _check(indices, scores)
    if any(
        x.shape != (len(indices), 2) or x.dtype != torch.long or x.device != indices.device
        for x in (actions, natural)
    ):
        raise ValueError("Expected two action indices and two integer scores per row")
    if bool(((natural < -1) | (natural > 3)).any()):
        raise ValueError("Expected settled scores from 0 to 3 or -1 for an unfinished game")

    finite = scores.isfinite()
    mask = (indices[:, None, :] == actions[:, :, None]) & finite[:, None, :]
    eligible = (
        (mask.sum(-1) == 1).all(-1)
        & (natural >= 0).all(-1)
        & (natural[:, 0] != natural[:, 1])
        & (actions[:, 0] != actions[:, 1])
    )
    if not scores.shape[1]:
        return scores.sum(), eligible

    columns = mask.int().argmax(-1)
    pair = scores.gather(1, columns).masked_fill(~eligible[:, None], 0)
    a, b = pair.unbind(-1)
    sign = (natural[:, 0] - natural[:, 1]).sign()
    return (F.softplus(-sign * (a - b)) * eligible).sum() / eligible.sum().clamp_min(1), eligible
