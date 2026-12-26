"""Generate alternative placements subject to the same stationary fire exposure."""

import numpy as np

if __package__:
    from . import raid_attack_deploy as deploy
else:
    import raid_attack_deploy as deploy


def candidates(before):
    """Use cover as a feasible starting assignment for every member of the squad.

    Shot reach and exposure are geometric estimates. The caller must replay the
    placements and build the actual legal orders in the native engine.
    """
    base = deploy.formations(before)["cover"]
    units = before["roster"]
    targets = before["targets"]
    cells = np.asarray(sorted(before["cells"]), np.int64)
    index = {tuple(p): i for i, p in enumerate(cells)}
    original = np.array([index[tuple(p)] for p in base])
    bounds = np.array([t["bounds"] for t in targets])
    gap = np.maximum(
        0, np.maximum(bounds[None, :, 0] - cells[:, None], cells[:, None] - bounds[None, :, 1])
    ).max(-1)
    centers = np.array([t["cell"] for t in targets])
    dist = np.abs(cells[:, None] - centers).max(-1)
    power = np.array([t["gun"] for t in targets], float)
    ranges = np.array([t["range"] for t in targets])
    minimum = np.array([t["min"] for t in targets])
    incoming = ((dist >= minimum) & (dist <= ranges)) @ power
    hp = np.array([t["hp"] for t in targets])
    objectives = np.array([t["eligible"] for t in targets], float)
    hq = np.array([t["hq"] for t in targets], bool)
    to_hq = gap[:, hq].ravel()
    hits = np.array([u["hits"] for u in units])
    ordered = sorted(range(len(units)), key=lambda i: (units[i]["range"], -units[i]["hp"], i))
    result = dict(cover=base)
    for name in ("focus", "pressure"):
        # Focus values suppressing guns, pressure values multiple soft objectives.
        focus = name == "focus"
        priority = (
            (1 + np.log1p(power)) * (power > 0) + 0.2 * objectives
            if focus
            else objectives * (1 + 4 / np.maximum(hp, 4)) + 0.45 * (power > 0)
        )
        area = np.exp(-gap / 5) @ priority
        center = area / max(float(area.max()), 1e-6) - 0.07 * incoming.clip(max=8)
        if not focus:
            center -= to_hq / 18
        rally = cells[center.argmax()]
        distance = np.abs(cells - rally).max(-1)
        assignment = original.copy()
        used = np.zeros(len(cells), bool)
        used[assignment] = True
        damage = np.zeros_like(power)
        for i in ordered:
            # Release just this unit. All remaining units can still keep
            # their reference cell, even with no spare cells in the zone.
            used[assignment[i]] = False
            unit = units[i]
            reach = (gap >= unit["min"]) & (gap <= unit["range"])
            remaining = np.maximum(hp - damage, 0)
            gain = np.minimum(remaining, hits[i]) / hp
            kills = (remaining > 0) & (hits[i] >= remaining)
            value = priority * (gain + 0.65 * kills)
            fire = np.log1p(reach @ value)
            cost = incoming / unit["hp"]
            merit = fire - distance / 11 - 1.35 * np.minimum(cost, 1.5)
            if not focus:
                merit -= to_hq / 16
            allowed = ~used & (incoming <= incoming[original[i]])
            pos = int(np.where(allowed, merit, -np.inf).argmax())
            assignment[i] = pos
            used[pos] = True
            scores = reach[pos] * value
            if scores.max() > 0:
                target = int(scores.argmax())
                damage[target] += hits[i, target]
        result[name] = cells[assignment].tolist()
    return result


def decide(scores):
    """Choose one alternative by average utility, then require unanimous improvement.

    Columns are cover first and then one or more alternatives. Rows correspond
    to individual models. Ties and disagreements about beating cover retain it.
    """
    s = np.asarray(scores, dtype=np.float64)
    if s.ndim != 2 or len(s) < 2 or s.shape[1] < 2 or not np.isfinite(s).all():
        raise ValueError("Expected finite scores for at least two models and two layouts")
    mean = s.mean(0)
    choice = int(np.flatnonzero(mean[1:] >= mean[1:].max() - 1e-6)[0]) + 1
    margin = s[:, choice] - s[:, 0]
    return dict(
        alternative=choice,
        free=choice if mean[choice] > mean[0] + 1e-6 else 0,
        agreed=choice if np.all(margin > 1e-6) else 0,
    )
