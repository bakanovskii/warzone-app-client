"""Matched diagnostic of a defence planner before and after a network update.

Every map has two fixed opponents. A case identifies the training proposal that
supplied the networks and planners. These figures never select a checkpoint.
"""

import numpy as np


def _scores(maps, names):
    if not maps or not names or len(set(names)) != len(names):
        raise ValueError("Empty panel or repeated arm")
    for field in ("family", "geometry"):
        keys = [m[field] for m in maps]
        if any(not isinstance(k, str) or not k for k in keys) or len(set(keys)) != len(keys):
            raise ValueError("Missing or repeated map")
    rows = []
    for m in maps:
        if len(m["rows"]) != 2 or type(m["case"]) is not int:
            raise ValueError("Expected two opponents and a case index")
        for r in m["rows"]:
            if any(type(r.get(k)) is not int or r[k] not in range(-1, 4) for k in names):
                raise ValueError("Missing or invalid score")
        rows.append([[r[k] for k in names] for r in m["rows"]])
    return np.asarray(rows)


def common(maps, names):
    """Compare all named arms on exactly the same completed start/opponent pairs."""
    y = _scores(maps, names)
    ok = (y >= 0).all(axis=2)
    arms = {}
    for i, k in enumerate(names):
        stars = y[:, :, i][ok]
        arms[k] = dict(
            holds=int((stars == 0).sum()),
            conceded=int(stars.sum()),
            threes=int((stars == 3).sum()),
            unfinished=int((y[:, :, i] < 0).sum()),
        )
    return dict(
        maps=len(maps), complete_maps=int(ok.all(axis=1).sum()), pairs=int(ok.sum()), arms=arms
    )


def _intervals(values, cases, draws, seed):
    """Resample complete maps within each proposal. Keep both opponents together."""
    rng = np.random.default_rng(seed)
    sums = np.zeros((draws, values.shape[1]), dtype=np.float64)
    for k in np.unique(cases):
        sample = values[cases == k]
        for start in range(0, draws, 256):
            dest = sums[start : start + 256]
            idx = rng.integers(len(sample), size=(len(dest), len(sample)))
            dest += sample[idx].sum(axis=1)
    return np.quantile(sums / (2 * len(values)), [0.025, 0.975], axis=0).T.tolist()


def effect(maps, names, *, draws=10000, seed=201226):
    """B−A for a pair or (D−C)−(B−A) for a 2×2 interaction.

    Use order [old networks/old plan, old/new, new/old, new/new].
    A positive sign always favours the defence. The interval describes
    variation across complete maps for these particular fitted models.
    """
    if len(names) not in (2, 4) or type(draws) is not int or draws <= 0:
        raise ValueError("Expected a pair or a crossed panel and positive draw count")
    y = _scores(maps, names)
    weights = np.array([-1, 1] if len(names) == 2 else [1, -1, -1, 1])
    complete = (y >= 0).all(axis=(1, 2))
    case = np.asarray([m["case"] for m in maps])
    # Optimistic/pessimistic limits include every unresolved result, even
    # maps omitted from matched estimates. Equal arms are still distinct slots.
    missing = (y < 0).astype(int)
    scores = ((y == 0).astype(int), -np.maximum(0, y), -(y == 3).astype(int))
    values = np.stack([s @ weights for s in scores], axis=2)
    delta = values[complete].sum(axis=1)
    represented = set(case[complete]) == set(case)
    intervals = _intervals(delta, case[complete], draws, seed) if represented else [None] * 3
    metrics = {}
    for j, (key, span) in enumerate(
        zip(("holds", "stars_saved", "threes_prevented"), (1, -3, -1), strict=True)
    ):
        fallback = int(values[:, :, j].sum())
        changes = missing * weights * span
        metrics[key] = dict(
            delta=int(delta[:, j].sum()),
            by_attacker=values[complete, :, j].sum(axis=0).tolist(),
            by_case={str(k): int(delta[case[complete] == k, j].sum()) for k in np.unique(case)},
            per_game=float(delta[:, j].mean() / 2) if len(delta) else None,
            interval=intervals[j],
            all_outcomes_bounds=[
                fallback + int(np.minimum(changes, 0).sum()),
                fallback + int(np.maximum(changes, 0).sum()),
            ],
        )
    return dict(
        names=list(names),
        maps=len(maps),
        complete_maps=int(complete.sum()),
        pairs=int(complete.sum()) * 2,
        metrics=metrics,
    )
