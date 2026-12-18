"""One frozen validation panel for multiple native defence planners.

Use once per predeclared cohort after tuning. Supply every start from the
schedule, including explicitly unsettled games. A recommendation is for a
laboratory league only. Keep the parent if nobody clears both endpoints.
"""

import numpy as np

if __package__:
    from .score_raid_league import verify_roster
else:
    from score_raid_league import verify_roster


def _stars(result):
    stars = result["stars"]
    digest = result.get("digest")
    if (
        result.get("settled_at_stop") is not None
        or not isinstance(digest, str)
        or len(digest) != 64
        or any(c not in "0123456789abcdef" for c in digest)
    ):
        raise ValueError("Missing or synthetic result")
    if result["stop"] == "terminal" and type(stars) is int and stars in range(4):
        return stars
    if result["stop"] in ("turn_limit", "repetition") and stars is None:
        return -1
    raise ValueError("Invalid native outcome")


def _panel(rows, roster, parent, excluded):
    verify_roster(roster)
    names = sorted(roster["defences"])
    attacks = sorted(roster["attacks"])
    families = sorted(roster["layouts"])
    budget = roster.get("simulations", {})
    if (
        len(names) < 2
        or parent not in names
        or len(attacks) < 2
        or set(budget) != set(names)
        or any(type(b) is not int or b < 1 for b in budget.values())
        or len(set(budget.values())) != 1
        or set(excluded).intersection(families)
    ):
        raise ValueError(
            "Need distinct controllers, two attacks, equal budgets and reserved families"
        )
    table = {}
    for row in rows:
        f, a = row["family"], row["attack"]
        if (
            row["split"] != "valid"
            or (f, a) in table
            or f not in roster["layouts"]
            or a not in roster["attacks"]
            or row["start"] != roster["layouts"][f]
            or row["actor"] != roster["attacks"][a]
            or row["defences"] != roster["defences"]
            or row.get("simulations", budget) != budget
            or set(row["matches"]) != set(names)
        ):
            raise ValueError("Unexpected, mismatched or duplicate validation row")
        table[f, a] = [_stars(row["matches"][k]) for k in names]
    if len(table) != len(families) * len(attacks):
        raise ValueError("Incomplete validation schedule")
    return names, np.array([[table[f, a] for a in attacks] for f in families])


def _bounds(changes, draws, seed):
    # Positive means more wins or fewer stars conceded. Keep both attacks and
    # every candidate together. Bonferroni covers all challenger/metric tests.
    n, arms, metrics = changes.shape
    alpha = 0.05 / (arms * metrics)
    rng = np.random.default_rng(seed)
    samples = np.empty((draws, arms, metrics))
    batch = max(1, min(128, 1_000_000 // (n * arms * metrics)))
    for i in range(0, draws, batch):
        ids = rng.integers(n, size=(min(batch, draws - i), n))
        samples[i : i + batch] = changes[ids].mean(axis=1)
    return np.quantile(samples, alpha, axis=0), alpha


def select(rows, roster, *, parent="base", excluded=(), min_maps=200, draws=10000, seed=171226):
    """Score common complete layouts against a predeclared parent.

    Each native row has family, attack, start, actor, defences, split and
    matches. Bind roster.layouts to start hashes, attacks and defences to model
    hashes, simulations to each defender's frozen budget. Pass train and tune
    family IDs in excluded. No candidate can substitute another panel.
    """
    if type(draws) is not int or draws < 1 or type(min_maps) is not int or min_maps < 1:
        raise ValueError("Invalid gate settings")
    names, y = _panel(rows, roster, parent, excluded)
    p = names.index(parent)
    children = [k for k in names if k != parent]
    mask = (y >= 0).all(axis=(1, 2))
    n = int(mask.sum())
    report = dict(
        attempted=len(mask), maps=n, selected=parent, recommend=False, stats={}, reasons=[]
    )
    if n < max(20, min_maps):
        report["reasons"].append("Too few complete layouts")
    if n < 0.8 * len(mask):
        report["reasons"].append("Less than 80% complete layouts")
    if draws < max(10000, 2000 * len(children)):
        report["reasons"].append("Insufficient bootstrap draws")
    if n < 2:
        return report
    x = y[mask]
    reference = x[:, :, p, None]
    alternatives = np.delete(x, p, axis=2)
    win = (alternatives == 0).astype(int) - (reference == 0)
    saved = reference - alternatives
    changes = np.stack((win.mean(1), saved.mean(1)), axis=2)
    bounds, alpha = _bounds(changes, draws, seed)
    report["one_sided_alpha"] = alpha
    eligible = []
    for j, k in enumerate(children):
        reasons = []
        old, new = y[:, :, p], y[:, :, names.index(k)]
        # For unknown outcomes assume an old win and a three-star new loss.
        worst_win = int((new == 0).sum() - (old <= 0).sum())
        worst_saved = int(np.maximum(old, 0).sum() - np.where(new < 0, 3, new).sum())
        informative = int((win[:, :, j] != 0).any(1).sum())
        if informative < 20:
            reasons.append("Too few layouts with a winner change")
        if bounds[j, 0] <= 0 or bounds[j, 1] < 0:
            reasons.append("Lower bounds do not establish more wins without star regression")
        if worst_win <= 0 or worst_saved < 0:
            reasons.append("Unsafe under missing outcomes")
        if (win[:, :, j].sum(0) < 0).any() or (saved[:, :, j].sum(0) < 0).any():
            reasons.append("Regression against a frozen opponent")
        if ((new < 0).sum(0) > (old < 0).sum(0)).any():
            reasons.append("More unsettled games against a frozen opponent")
        report["stats"][k] = dict(
            delta_win=float(changes[:, j, 0].mean()),
            saved=float(changes[:, j, 1].mean()),
            lower_win=float(bounds[j, 0]),
            lower_saved=float(bounds[j, 1]),
            informative=informative,
            worst_win=worst_win,
            worst_saved=worst_saved,
            reasons=reasons,
        )
        if not reasons and not report["reasons"]:
            eligible.append((*bounds[j], k))
    if eligible:
        report.update(selected=max(eligible)[2], recommend=True)
    return report
