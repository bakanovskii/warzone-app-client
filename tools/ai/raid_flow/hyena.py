"""Learn a small free-move policy from paired, terminal PvP attack continuations."""

import math
import random

from .store import fingerprint, require

WIDTH = 16
FORMAT = "warzone-hyena-v1"


def _training(card):
    require(
        card["split"] == "train" and card["position"].get("maneuver_after_shot") is True,
        "Expected a new-rule Hyena TRAIN deployment",
    )


def _menus(baseline):
    for step, row in enumerate(baseline["maneuvers"]):
        actions, features = row["actions"], row["features"]
        picked = row["selected"]
        require(
            len(actions) == len(features)
            and actions
            and actions[0] == "hold"
            and 0 <= picked < len(actions)
            and row["action"] == actions[picked]
            and all(len(x) == WIDTH and all(map(math.isfinite, x)) for x in features),
            "Inconsistent free-move trace",
        )
        others = [i for i in range(len(actions)) if i != picked]
        if others:
            yield step, row, others


def probes(card, baseline, budget=4):
    """Select alternatives without looking at their outcome. One intervention per replay."""
    _training(card)
    require(1 <= budget <= 8, "Invalid maneuver search budget")
    if baseline["stars"] is None:
        return []
    rng = random.Random(fingerprint([card["family"], "hyena-v1"]))
    available = list(_menus(baseline))
    # Try a close alternative, a skip, a move towards headquarters,
    # and an exploration sample on different turns where possible.
    rng.shuffle(available)
    result = []
    for turn in range(budget):
        if not available:
            break
        item = available[turn % len(available)]
        step, row, others = item
        x = row["features"]
        if turn == 0:
            alt = max(others, key=lambda i: x[i][0])
        elif turn == 1 and 0 in others:
            alt = 0
        elif turn == 2:
            alt = min(others, key=lambda i: (x[i][6], -x[i][9], x[i][3]))
        else:
            alt = rng.choice(others)
        result.append(
            dict(step=step, actor=row["actor"], expected=row["action"], action=row["actions"][alt])
        )
        others.remove(alt)
        if not others:
            available.remove(item)
    return result


def survivor_probes(card, baseline, previous, budget=4):
    """Cover new nonlethal squad shots missed by the general sample."""
    _training(card)
    require(1 <= budget <= 8, "Invalid maneuver search budget")
    if baseline["stars"] is None:
        return []
    seen = {f["step"] for f in previous}
    available = [
        (i, row, others)
        for i, row, others in _menus(baseline)
        if i not in seen and row["unit"] and row["survived"]
    ]
    rng = random.Random(fingerprint([card["family"], "hyena-survivor-v1"]))
    rng.shuffle(available)
    result = []
    for step, row, others in available[:budget]:
        # Compare leaving the enemy's firing arc with staying in range
        # to finish a kill. Resolve the whole battle to label either choice.
        x = row["features"]
        safe = min(others, key=lambda i: (x[i][3], x[i][11], -x[i][0]))
        pressure = max(others, key=lambda i: (x[i][10], x[i][9], x[i][0]))
        alt = rng.choice([safe, pressure])
        result.append(
            dict(step=step, actor=row["actor"], expected=row["action"], action=row["actions"][alt])
        )
    return result


def example(card, baseline, intervention, trial):
    """Reject prefix drift, never assign a loss to an unfinished game."""
    _training(card)
    i = intervention["step"]
    a, b = baseline["maneuvers"], trial["maneuvers"]
    require(0 <= i < min(len(a), len(b)), "Missing free-move intervention")
    require(
        all(
            (u["actor"], u["action"]) == (v["actor"], v["action"])
            for u, v in zip(a[:i], b[:i], strict=True)
        )
        and a[i]["actor"] == b[i]["actor"] == intervention["actor"]
        and a[i]["action"] == intervention["expected"]
        and b[i]["action"] == intervention["action"] != a[i]["action"]
        and 0 <= b[i]["selected"] < len(a[i]["actions"])
        and a[i]["actions"][b[i]["selected"]] == b[i]["action"],
        "Divergent free-move intervention",
    )
    scores = [baseline["stars"], trial["stars"]]
    require(all(v is None or type(v) is int and v in range(4) for v in scores), "Bad payout")
    return dict(
        split="train",
        family=card["family"],
        step=i,
        features=[a[i]["features"][r["selected"]] for r in (a[i], b[i])],
        stars=scores,
    )


def fit(rows, device):
    """Regularised pairwise ranking, one unit of total weight per training family."""
    from collections import Counter

    import torch

    require(rows and all(r["split"] == "train" for r in rows), "TRAIN comparisons required")
    changed = [r for r in rows if None not in r["stars"] and r["stars"][0] != r["stars"][1]]
    counts = Counter(r["family"] for r in changed)
    require(len(counts) >= 8, "Too few independent maneuver outcomes")
    x = torch.tensor([r["features"] for r in changed], device=device, dtype=torch.float64)
    require(
        x.shape == (len(changed), 2, WIDTH) and torch.isfinite(x).all().item(),
        "Invalid maneuver features",
    )
    scores = torch.tensor([r["stars"] for r in changed], device=device, dtype=x.dtype)
    reward = scores + 2.0 * (scores > 0)
    gap = reward[:, 1] - reward[:, 0]
    diff = (x[:, 1] - x[:, 0]) * gap.sign().unsqueeze(1)
    weights = gap.abs() / torch.tensor([counts[r["family"]] for r in changed], device=device)
    weights = weights / weights.sum()
    # Four regularisation strengths. Keep the prior as a fixed offset so a
    # zero correction reproduces the rule. Select only on separate TUNE maps.
    penalty = x.new_tensor([0.3, 0.08, 0.02, 0.005])
    correction = torch.zeros(
        (len(penalty), WIDTH - 1), device=device, dtype=x.dtype, requires_grad=True
    )
    opt = torch.optim.Adam([correction], lr=0.05)
    for _ in range(240):
        opt.zero_grad(set_to_none=True)
        margin = diff[:, :1] + diff[:, 1:] @ correction.T
        loss = weights @ torch.nn.functional.softplus(-margin)
        objective = (loss + penalty * correction.square().sum(dim=1)).sum()
        objective.backward()
        opt.step()
    out = {}
    for i, values in enumerate(correction.detach().cpu().tolist()):
        require(all(abs(w) <= 16 for w in values), "Maneuver coefficient outside native limits")
        out[f"rank{i}"] = dict(format=FORMAT, weights=[1.0, *values])
    return out
