"""Match whole-game trials and resample clusters jointly across depth contrasts."""

from collections import Counter

import numpy as np

if __package__:
    from .raid_search_effect import check_game
else:
    from raid_search_effect import check_game


def _draws(blocks, samples, seed):
    """Keep distinct pairwise and equal-star denominators in each draw."""
    n = len(blocks)
    rng = np.random.default_rng(seed)
    estimates = []
    for start in range(0, samples, 256):
        counts = rng.multinomial(n, np.full(n, 1 / n), size=min(samples - start, 256))
        total = (counts.astype(float) @ blocks.reshape(n, -1)).reshape(-1, blocks.shape[1], 6)
        num = total[:, :, [1, 2, 3, 5]]
        den = total[:, :, [0, 0, 0, 4]]
        estimates.append(np.divide(num, den, out=np.full_like(num, np.nan), where=den > 0))
    return np.concatenate(estimates)


def compare(rows, contrasts, *, cluster="family", primary=1, samples=20000, seed=251226):
    """Each contrast is (candidate, baseline). The first primary contrasts share alpha .05.

    Rows must carry a family, defence, a stable cluster ID and a games dictionary.
    A game's full command digest, stars, stop and plies refer to one fixed start.
    Missing outcomes are bounded independently even when the played prefixes agree.
    """
    contrasts = list(contrasts)
    rows = list(rows)
    if not rows or samples < 1 or type(primary) is not int or not 1 <= primary <= len(contrasts):
        raise ValueError("Invalid depth comparison")
    if len(set(contrasts)) != len(contrasts) or any(x == y for x, y in contrasts):
        raise ValueError("Expected distinct comparisons")
    families = {}
    keys = set()
    arms = sorted({arm for pair in contrasts for arm in pair})
    for row in rows:
        f, d, label = row["family"], row["defence"], row[cluster]
        if not f or not d or not label or (f, d) in keys or families.setdefault(f, label) != label:
            raise ValueError("Duplicate or inconsistent cluster")
        keys.add((f, d))
        history = {}
        for arm in arms:
            g = row["games"][arm]
            check_game(g)
            status = g["stop"], g["stars"], g["plies"]
            if not g["digest"] or history.setdefault(g["digest"], status) != status:
                raise ValueError("Identical trajectories have different outcomes")
    labels = {v: j for j, v in enumerate(sorted(set(families.values())))}
    at = [labels[r[cluster]] for r in rows]
    blocks = np.zeros((len(labels), len(contrasts), 6))
    result = []
    for j, (candidate, baseline) in enumerate(contrasts):
        pairs = [(r["games"][candidate], r["games"][baseline]) for r in rows]
        x, y = np.array(
            [[g["stars"] if g["stars"] is not None else -1 for g in p] for p in pairs]
        ).T
        ok = (x >= 0) & (y >= 0)
        equal = ok & (x == y)
        length = np.array([a["plies"] - b["plies"] for a, b in pairs])
        out = dict(
            candidate=candidate,
            baseline=baseline,
            total=len(pairs),
            n=int(ok.sum()),
            identical=sum(a["digest"] == b["digest"] for a, b in pairs),
            equal=int(equal.sum()),
            equal_plies=int(length[equal].sum()),
            primary=j < primary,
            families=len(families),
            clusters=len(labels),
        )
        np.add.at(blocks[:, j, 0], at, ok)
        np.add.at(blocks[:, j, 4], at, equal)
        np.add.at(blocks[:, j, 5], at, np.where(equal, length, 0))
        for col, (metric, left, right, limit) in enumerate(
            [("wins", x > 0, y > 0, 1), ("stars", x, y, 3), ("triples", x == 3, y == 3, 1)], 1
        ):
            delta = left.astype(int) - right.astype(int)
            np.add.at(blocks[:, j, col], at, np.where(ok, delta, 0))
            lo = np.where(x < 0, 0, left) - np.where(y < 0, limit, right)
            hi = np.where(x < 0, limit, left) - np.where(y < 0, 0, right)
            out[metric] = dict(
                candidate=int(left[ok].sum()),
                baseline=int(right[ok].sum()),
                improved=int((delta[ok] > 0).sum()),
                lost=int((delta[ok] < 0).sum()),
                bounds=[float(lo.mean()), float(hi.mean())],
            )
        out["plies"] = {}
        result.append(out)
    draws = _draws(blocks, samples, seed)
    for j, row in enumerate(result):
        totals = blocks[:, j].sum(axis=0)
        for k, key in enumerate(("wins", "stars", "triples", "plies")):
            denom, num = (4, 5) if key == "plies" else (0, k + 1)
            if totals[denom]:
                row[key]["mean"] = float(totals[num] / totals[denom])
            if np.count_nonzero(blocks[:, j, denom]) < 2:
                continue
            tail = 0.025 / primary if key == "wins" and j < primary else 0.025
            row[key]["ci"] = np.nanquantile(draws[:, j, k], [tail, 1 - tail]).tolist()
            row[key]["coverage"] = 1 - 2 * tail
    return dict(
        pairs=result, stops={a: dict(Counter(r["games"][a]["stop"] for r in rows)) for a in arms}
    )
