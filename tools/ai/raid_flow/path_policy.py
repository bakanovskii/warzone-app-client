"""Offline policy proposals for a verified one-command TRAIN rescue.

The policy nominates moves and the compact planner scores available commands.
An extra teacher offer is a training target, never evidence of a free choice.
"""

import math
from copy import deepcopy

from .. import raid_continuations as lines
from .. import raid_horizon
from . import forks
from .store import require


def verify(card, free, win, label):
    """Bind the whole trace to the same legal alternative that won in the fork."""
    before, ordinary = free
    after, path = win
    i = label["reply"] - 1
    require(
        card["split"] == label["split"] == "train"
        and label["family"] == card["family"]
        and label["parent"] == 0
        and label["source"] == "direct"
        and label.get("heads_only") is True
        and lines._stars(before) in (1, 2, 3)
        and lines._stars(after) == 0
        and 0 <= i < min(len(ordinary), len(path), lines.MAX_REPLY),
        "Expected a direct TRAIN rescue",
    )
    for frames, pivot in [(ordinary, None), (path, i)]:
        require(
            len(frames) <= raid_horizon.MAX_REPLIES
            and all(
                f["reply"] == k + 1 and (f["played"] != f["stock"]) == (k == pivot)
                for k, f in enumerate(frames)
            ),
            "Unexpected intervention",
        )
    a, b = forks._decision(ordinary, path, i)
    derived = lines._label(card["family"], a, b, before, after)
    require(
        derived and derived.get("heads_only") and all(label[k] == v for k, v in derived.items()),
        "Changed rescue",
    )
    return i


def measure(ordinary, winner, trial, i):
    """Separate arrival, nomination, execution and outcome on a free rollout."""
    result, frames = trial
    require(0 <= i < min(len(ordinary), len(winner)), "Missing pivot")
    require(
        all(f["stock"] == f["played"] and f["reply"] == n for n, f in enumerate(frames, 1)),
        "Assisted trial",
    )
    prefix = 0
    for a, b in zip(ordinary[:i], frames, strict=False):
        if not lines.same_prefix(a, b):
            break
        prefix += 1
    reached = prefix == i and len(frames) > i and frames[i]["attack"] == ordinary[i]["attack"]
    target = winner[i]["played"]
    offered = picked = False
    if reached:
        menu = (frames[i].get("plan") or {}).get("offers", [])
        offered = any(o["action"] == target for o in menu)
        picked = frames[i]["played"] == target
    return dict(
        prefix=prefix,
        reached=reached,
        offered=offered,
        picked=picked,
        stars=lines._stars(result),
    )


def menu(frame):
    """The first 104 planner features come from the entity policy; defence never cashes out."""
    offers = (frame.get("plan") or {}).get("offers", [])
    if not offers:
        return []
    require(
        len(offers) <= 128 and all(len(o["inputs"]) == 161 for o in offers),
        "Bad compact menu",
    )
    features = frame["policy_inputs"]
    require(len(features) in (105, 113), "Invalid policy width")
    rows = [o["inputs"][:104] + [0.0] + features[105:] for o in offers]
    chosen = [k for k, o in enumerate(offers) if o["action"] == frame["played"]]
    require(
        len(chosen) == 1 and rows[chosen[0]] == frame["policy_inputs"],
        "Policy features differ from native trace",
    )
    return rows


def direction(model, frame, protected, *, ridge, device):
    """Linearize the hidden layer, minimize changes to recorded non-target logits.

    Compute the regularized least-squares direction for a unit increase of
    the target logit. The Gram matrix uses the factorized ReLU Jacobian.
    No changes to the value network or the learner's optimizer.
    """
    import torch

    choices = menu(frame)
    require(
        frame["played"] != frame["stock"]
        and len(choices) >= 2
        and math.isfinite(ridge)
        and ridge > 0,
        "Invalid training intervention",
    )
    pos = choices.index(frame["policy_inputs"])
    rows = choices + [v for f in protected for v in menu(f)]
    require(len(rows) <= 4096, "Path exceeds the offline fit budget")
    data = torch.tensor(rows, device=device, dtype=torch.float32).double()
    require(torch.isfinite(data).all().item(), "Nonfinite policy features")
    same = (data == data[pos]).all(dim=1)
    require(same.sum().item() == 1, "Conflicting policy inputs")
    x = torch.cat((data, torch.ones_like(data[:, :1])), dim=1)
    units = model["hidden"]
    w = torch.tensor([u["weights"] + [u["bias"]] for u in units], dtype=x.dtype, device=device)
    out = torch.tensor([u["output"] for u in units], dtype=x.dtype, device=device)
    require(w.shape[1] == x.shape[1] and out.ndim == 1, "Incorrect policy shape")
    h = x @ w.T
    active = (h > 0) * out
    gram = (x @ x.T) * (active @ active.T)
    gram.diagonal().add_(ridge)
    coeff = torch.linalg.solve(gram, same.to(x.dtype))
    delta = (active.T * coeff) @ x
    move = x @ delta.T
    scale = (move[pos] * active[pos]).sum()
    require(scale > 0 and torch.isfinite(delta).all().item(), "Unreachable policy target")
    delta = delta / scale
    old = h.relu() @ out
    rivals = torch.arange(len(choices), device=device) != pos

    def propose(margin):
        require(math.isfinite(margin) and margin > 0, "Invalid policy margin")
        shift = float(old[: len(choices)][rivals].max() - old[pos]) + margin
        child = deepcopy(model)
        weights = (w + max(shift, 0) * delta).float().double()
        for unit, vals in zip(child["hidden"], weights.tolist(), strict=True):
            unit["weights"], unit["bias"] = vals[:-1], vals[-1]
        z = (x @ weights.T).relu() @ out
        require(torch.isfinite(z).all().item(), "Invalid adjusted policy")
        return child, dict(
            alternatives=len(choices),
            anchors=len(rows) - len(choices),
            target_rank=1 + int((z[: len(choices)][rivals] >= z[pos]).sum()),
            realized_margin=float(z[pos] - z[: len(choices)][rivals].max()),
            max_drift=float((z - old)[~same].abs().max()),
        )

    return propose
