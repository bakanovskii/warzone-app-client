"""Isolate visit targets on identical raid positions, actions and sampling weights."""

import math
from dataclasses import dataclass

if __package__:
    from .raid_flow import reanalysis
    from .raid_flow.store import require
else:
    from raid_flow import reanalysis
    from raid_flow.store import require


@dataclass(frozen=True)
class Menu:
    ids: tuple
    inputs: tuple
    multiplicity: tuple
    short: tuple
    deep: tuple | None


def _check(root, budget):
    # Reuse the native shape, digest, compact negative count and feature checks.
    payload = dict(root, state_digest=root["digest"])
    checked = reanalysis.compact(payload, budget)
    require(
        checked is not None
        and checked["inclusion"] == root["inclusion"]
        and type(root["ply"]) is int
        and 0 <= root["ply"]
        and root["ply"] % 2 == 0
        and root.get("teacher_budget", reanalysis.CONTROL_BUDGET) == budget,
        "Invalid policy supervision",
    )


def align(short, deep=None):
    """Align compact menus by full action index, preserving all probability mass.

    All visited actions appear in their own export. The union of the two exports
    therefore contains every positive target for either search. A zero in just
    one search still has multiplicity one. Only the common unvisited stratum is
    subsampled, with the same correction in both policy normalizers.
    """
    _check(short, reanalysis.CONTROL_BUDGET)
    rows = [short]
    if deep is not None:
        _check(deep, reanalysis.DEEP_BUDGET)
        require(
            all(short[k] == deep[k] for k in ("ply", "digest", "chosen", "legal", "criticality"))
            and deep["control_visits"] == reanalysis.CONTROL_BUDGET,
            "Teacher and control belong to different decisions",
        )
        rows.append(deep)
    inputs = {}
    counts = []
    visited = set()
    for root in rows:
        visits = dict(zip(root["ids"], root["visits"], strict=True))
        for i, x in zip(root["ids"], root["inputs"], strict=True):
            require(inputs.setdefault(i, x) == x, "Changed action features between searches")
        visited.update(i for i, count in visits.items() if count)
        counts.append(visits)
    ids = tuple(sorted(inputs))
    population = short["legal"] - len(visited)
    sampled = len(ids) - len(visited)
    require(population == 0 or sampled > 0, "No common unvisited actions sampled")
    factor = population / sampled if sampled else 1.0
    weights = tuple(1.0 if i in visited else factor for i in ids)
    require(math.isclose(sum(weights), short["legal"]), "Invalid policy normalizer")
    return Menu(
        ids,
        tuple(inputs[i] for i in ids),
        weights,
        tuple(counts[0].get(i, 0) for i in ids),
        tuple(counts[1].get(i, 0) for i in ids) if deep is not None else None,
    )


def batch(games, device, *, paired):
    """Build policy-only objective terms for the same family-weighted data."""
    import numpy as np
    import torch

    require(games and len({g["family"] for g in games}) == len(games), "Repeated family")
    menus = []
    owners = []
    for game in games:
        require(game["split"] == "train", "Only TRAIN permitted")
        roots = game["roots"]
        require(
            [x["ply"] for x in roots] == sorted({x["ply"] for x in roots}),
            "Duplicate or unordered decision",
        )
        other = game["teacher"] if paired else [None] * len(roots)
        for x, y in zip(roots, other, strict=True):
            require((y is not None) == paired, "Missing teacher")
            menus.append(align(x, y))
            owners.append((game["family"],))
    require(menus, "Empty supervision batch")
    weight, _ = reanalysis.focus_weights(games, owners, "attack")
    width = max(len(m.ids) for m in menus)
    require(len(menus) * width <= 2_000_000, "Policy batch is too large")

    def tensor(values, dtype=torch.float32):
        return torch.as_tensor(np.asarray(values), dtype=dtype, device=device)

    features = tensor([x for m in menus for x in m.inputs])
    offset = tensor(
        [j * width + i for j, m in enumerate(menus) for i in range(len(m.ids))], torch.long
    )
    correction = tensor([u for m in menus for u in m.multiplicity]).log()
    w = tensor([v for m, v in zip(menus, weight, strict=True) for _ in m.ids])
    targets = {"short": tensor([n for m in menus for n in m.short]) / reanalysis.CONTROL_BUDGET}
    if paired:
        targets["deep"] = tensor([n for m in menus for n in m.deep]) / reanalysis.DEEP_BUDGET
    require(all(abs(float(w @ y) - 1) < 1e-5 for y in targets.values()), "Incorrect label mass")

    def distribution(model):
        logits = model(features).squeeze(-1) + correction
        flat = logits.new_full((len(menus) * width,), float("-inf"))
        padded = flat.index_copy(0, offset, logits).view(-1, width)
        return padded.log_softmax(-1).flatten().index_select(0, offset)

    return distribution, targets, w, len(menus)
