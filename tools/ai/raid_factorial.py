"""Paired evaluation of whole-game policy and value swaps on fixed raid starts."""

from collections import Counter

import numpy as np

if __package__:
    from .raid_search_effect import check_game
else:
    from raid_search_effect import check_game


METRICS = ("wins", "stars", "triples")
# Column order is (baseline, policy only, value only, both).
CONTRASTS = {
    "policy_only": (-1, 1, 0, 0),
    "value_only": (-1, 0, 1, 0),
    "policy_with_new_value": (0, 0, -1, 1),
    "value_with_new_policy": (0, -1, 0, 1),
    "policy": (-0.5, 0.5, -0.5, 0.5),
    "value": (-0.5, -0.5, 0.5, 0.5),
    "interaction": (1, -1, -1, 1),
    "both": (-1, 0, 0, 1),
}


def _estimates(labels, values, valid, samples, seed):
    """Resample clusters, retaining paired rows and their actual denominators."""
    observed = valid.sum()
    if not observed:
        return {}
    names = list(values)
    matrix = np.column_stack([valid, *values.values()]).astype(float)
    matrix[~valid] = 0
    # Stable ordering makes the bootstrap independent of worker completion order.
    keys = {k: i for i, k in enumerate(sorted(set(labels)))}
    n = len(keys)
    blocks = np.zeros((n, matrix.shape[1]))
    np.add.at(blocks, [keys[k] for k in labels], matrix)
    active = np.count_nonzero(blocks[:, 0])
    means = matrix[:, 1:].sum(axis=0) / observed
    results = {key: {"mean": float(m)} for key, m in zip(names, means, strict=True)}
    if active < 2:
        return results
    rng = np.random.default_rng(seed)
    draws = []
    for offset in range(0, samples, 256):
        weights = rng.multinomial(n, np.full(n, 1 / n), size=min(256, samples - offset))
        totals = weights.astype(float) @ blocks
        totals = totals[totals[:, 0] > 0]
        draws.append(totals[:, 1:] / totals[:, :1])
    intervals = np.quantile(np.concatenate(draws), [0.0125, 0.025, 0.975, 0.9875], axis=0)
    for name, (lo, left, right, hi) in zip(names, intervals.T, strict=True):
        results[name].update(ci=[float(left), float(right)], ci975=[float(lo), float(hi)])
    return results


def _metrics(stars):
    return {"wins": (stars > 0).astype(int), "stars": stars, "triples": (stars == 3).astype(int)}


def _pair(stars, plies, same, labels, samples, seed):
    x, y = stars[:, 0], stars[:, -1]
    valid = (x >= 0) & (y >= 0)
    scores = _metrics(stars)
    deltas = {key: v[:, -1] - v[:, 0] for key, v in scores.items()}
    effects = _estimates(labels, deltas, valid, samples, seed)
    equal = valid & (x == y)
    result = dict(
        total=len(x),
        n=int(valid.sum()),
        equal=int(equal.sum()),
        equal_plies=int((plies[:, -1] - plies[:, 0])[equal].sum()),
        identical=int(same.sum()),
        both_unknown=int(((x < 0) & (y < 0)).sum()),
    )
    for key, v in scores.items():
        limit = 3 if key == "stars" else 1
        # Two controllers may still disagree after an identical truncated prefix.
        lower = np.where(y < 0, 0, v[:, -1]) - np.where(x < 0, limit, v[:, 0])
        upper = np.where(y < 0, limit, v[:, -1]) - np.where(x < 0, 0, v[:, 0])
        diff = deltas[key][valid]
        result[key] = dict(
            baseline=int(v[valid, 0].sum()),
            candidate=int(v[valid, -1].sum()),
            improved=int((diff > 0).sum()),
            lost=int((diff < 0).sum()),
            bounds=[int(lower.sum()) / len(x), int(upper.sum()) / len(x)],
            **effects.get(key, {}),
        )
    return result


def compare(rows, arms, *, samples=20000, seed=251225, cluster="family"):
    """Compare two complete controllers and decompose their change on complete quartets.

    Each row contains family, defence and games keyed by arm. Each game has stop,
    stars, plies and the digest of every command, starting from the same position.
    Pass arms in order baseline, policy only, value only, both. A nonterminal
    counts toward missing bounds and never supplies a score. A missing file is
    an error. Cluster IDs may group several families, e.g. by army.
    """
    arms = tuple(arms)
    rows = list(rows)
    if not rows or len(arms) != 4 or len(set(arms)) != 4 or samples < 1:
        raise ValueError("Require rows, four distinct arms and a positive sample count")
    keys = set()
    clusters = {}
    labels = []
    stops = {arm: Counter() for arm in arms}
    stars, plies, same = [], [], []
    for row in rows:
        key = (row["family"], row["defence"])
        if not all(key) or key in keys:
            raise ValueError("Duplicate or empty family and defence")
        keys.add(key)
        label = row[cluster]
        if not label or clusters.setdefault(key[0], label) != label:
            raise ValueError("A family must have one stable cluster")
        labels.append(label)
        games = [row["games"][a] for a in arms]
        histories = {}
        for arm, game in zip(arms, games, strict=True):
            check_game(game)
            outcome = (game["stop"], game["stars"], game["plies"])
            h = game["digest"]
            if not h or histories.setdefault(h, outcome) != outcome:
                raise ValueError("Identical trajectories must have identical outcomes")
            stops[arm][game["stop"]] += 1
        stars.append([g["stars"] if g["stars"] is not None else -1 for g in games])
        plies.append([g["plies"] for g in games])
        same.append(games[0]["digest"] == games[-1]["digest"])
    stars = np.asarray(stars)
    pair = _pair(stars, np.asarray(plies), np.asarray(same), labels, samples, seed)
    complete = (stars >= 0).all(axis=1)
    values = {}
    totals = {}
    for name, score in _metrics(stars).items():
        totals[name] = dict(zip(arms, score[complete].sum(axis=0).tolist(), strict=True))
        for contrast, weights in CONTRASTS.items():
            values[name, contrast] = score @ weights
    estimates = _estimates(labels, values, complete, samples, seed)
    effects = {k: {} for k in METRICS}
    for (name, contrast), value in estimates.items():
        effects[name][contrast] = value
    return dict(
        arms=list(arms),
        stops=stops,
        families=len(clusters),
        clusters=len(set(labels)),
        pair=pair,
        quartets=dict(n=int(complete.sum()), totals=totals, effects=effects),
    )
