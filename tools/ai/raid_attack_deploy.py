"""Offline proposals for a full raid roster, prior to the first combat order.

Coordinates and unit slots here are internal to the engine. A native placement
and start are still required before generating a legal combat menu.
"""

import numpy as np

SCHEMA = "raid-landing-v1"


def _array(values, shape):
    a = np.asarray(values)
    if a.shape != shape or a.dtype.kind not in "iu":
        raise ValueError("Expected integer coordinates or stats")
    return a.astype(np.int64)


def formations(before):
    """Produce two fixed baselines from a vacant deployment zone, with no labels."""
    if before.get("schema") != SCHEMA:
        raise ValueError("Wrong landing schema")
    squad = before["roster"]
    targets = before["targets"]
    n = len(squad)
    m = len(targets)
    cells = _array(before["cells"], (len(before["cells"]), 2))
    if (
        not n
        or not m
        or len(cells) < n
        or len(set(map(tuple, cells))) != len(cells)
        or len({u["slot"] for u in squad + targets}) != n + m
        or any(u["hp"] <= 0 or u["min"] < 0 or u["range"] < u["min"] for u in squad + targets)
    ):
        raise ValueError("Invalid deployment or roster")
    # Canonical ordering makes tied cells independent of the export order.
    cells = cells[np.lexsort((cells[:, 1], cells[:, 0]))]
    bounds = _array([t["bounds"] for t in targets], (m, 2, 2))
    centers = _array([t["cell"] for t in targets], (m, 2))
    if (bounds[:, 0] > centers).any() or (bounds[:, 1] < centers).any():
        raise ValueError("Wrong target footprint")
    dist = np.maximum(
        0, np.maximum(bounds[None, :, 0] - cells[:, None], cells[:, None] - bounds[None, :, 1])
    ).max(-1)
    back = np.abs(cells[:, None] - centers).max(-1)
    guns = np.array([t["gun"] for t in targets])
    lo = np.array([t["min"] for t in targets])
    hi = np.array([t["range"] for t in targets])
    incoming = ((back >= lo) & (back <= hi)) @ guns
    counts = np.array([t["eligible"] for t in targets], float)
    hq = np.array([t["hq"] for t in targets], bool)
    if hq.sum() != 1 or (guns < 0).any():
        raise ValueError("Expected one headquarters and nonnegative attack")
    gap = dist[:, hq].ravel()
    hits = _array([u["hits"] for u in squad], (n, m))
    health = _array([t["hp"] for t in targets], (m,))
    if (hits < 0).any():
        raise ValueError("Negative damage")
    # Use a common rally area and rank cells anew for the actual unit.
    # Exposure estimates stationary fire only, without any simulated replies.
    pairwise = np.abs(cells[:, None] - cells[None]).max(-1)
    output = {}
    for name in ("cover", "breach"):
        cover = name == "cover"
        importance = (
            (guns > 0) * (1 + np.log1p(guns)) + 0.25 * counts
            if cover
            else counts + 0.2 * (guns > 0)
        )
        area = np.exp(-dist / 5) @ importance
        anchor = area / (area.max() + 1e-8) - (0.08 if cover else 0.02) * np.minimum(incoming, 8)
        if not cover:
            anchor -= gap / 20
        distance = pairwise[:, anchor.argmax()]
        # Greedy assignment. Give the shortest effective ranges first choice.
        priority = sorted(range(n), key=lambda j: (squad[j]["range"], -squad[j]["hp"], j))
        used = np.zeros(len(cells), bool)
        layout = [None] * n
        for j in priority:
            u = squad[j]
            reach = (dist >= u["min"]) & (dist <= u["range"])
            # Distinct targets contribute once. This measures opportunity, not kills.
            fire = reach @ (importance * np.minimum(hits[j] / health, 1.0))
            exposure = np.minimum(incoming / u["hp"], 1.5)
            score = np.log1p(fire) - distance / 10
            if cover:
                score -= 1.4 * exposure
            else:
                score -= gap / 14 + 0.35 * exposure
            i = int(np.where(used, -np.inf, score).argmax())
            used[i] = True
            layout[j] = cells[i].tolist()
        output[name] = layout
    return output


def first_attack(actions, priors, targets):
    """Select a legal target, then a mover or shooter, then a landing."""
    p = np.asarray(priors, dtype=np.float64)
    t = np.asarray(targets, dtype=np.float64)
    if (
        p.shape != (len(actions),)
        or t.ndim != 1
        or not np.isfinite(t).all()
        or not np.isfinite(p).all()
        or (p < 0).any()
        or (len(p) and abs(p.sum() - 1) > 1e-5)
    ):
        raise ValueError("Invalid action distribution or target logits")
    groups = {}
    for i, (kind, actor, target, _, _) in enumerate(actions):
        if kind in (3, 4):
            if not (1 <= actor <= len(t) and 1 <= target <= len(t)):
                raise ValueError("Invalid native slot")
            groups.setdefault(target, {}).setdefault(actor, []).append(i)
    if not groups:
        return None
    by_actor = groups[max(groups, key=lambda j: t[j - 1])]
    ids = max(by_actor.values(), key=lambda g: p[g].sum())
    return max(ids, key=lambda i: p[i])
