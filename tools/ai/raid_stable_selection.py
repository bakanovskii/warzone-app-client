"""Screen frozen raid candidates on disjoint tuning groups against a common baseline.

The caller binds map IDs to distinct layout families and opponent indices to
fixed checkpoints. Prespecify the schedule before collecting scores. A finalist
still needs a separate evaluation on unseen layouts.
"""

from collections.abc import Mapping


def _named(items, minimum, what):
    if not isinstance(items, Mapping) or len(items) < minimum:
        raise ValueError(f"Expected at least {minimum} {what}")
    if any(not isinstance(k, str) or not k.strip() or k.strip() != k for k in items):
        raise ValueError(f"Invalid name in {what}")
    return sorted(items)


def _check_id(card):
    if type(card) is int and card >= 0:
        return
    if type(card) is str and card.strip() and card.strip() == card:
        return
    raise ValueError("Expected a non-negative map index or non-empty family ID")


def _schedule(schedule):
    result = {}
    seen = set()
    for name in _named(schedule, 2, "tuning groups"):
        ids = schedule[name]
        if not isinstance(ids, (tuple, list)) or not ids:
            raise ValueError("Expected a non-empty list of map IDs")
        for card in ids:
            _check_id(card)
            if card in seen:
                raise ValueError("Map repeated within or across groups")
            seen.add(card)
        result[name] = set(ids)
    if len({type(card) for card in seen}) != 1:
        raise ValueError("Inconsistent map ID types")
    return result


def _block(rows, opponents):
    if not isinstance(rows, (tuple, list)) or not rows:
        raise ValueError("Expected non-empty match rows")
    matches = {}
    maps = set()
    for row in rows:
        if not isinstance(row, (tuple, list)) or len(row) != 4:
            raise ValueError("Expected [map, opponent, baseline stars, candidate stars]")
        card, index, old, new = row
        _check_id(card)
        if type(index) is not int or index not in range(opponents):
            raise ValueError("Invalid opponent index")
        if any(type(s) is not int or s not in range(-1, 4) for s in (old, new)):
            raise ValueError("Expected integer attack stars in -1..3")
        if (card, index) in matches:
            raise ValueError("Repeated matchup")
        matches[card, index] = old, new
        maps.add(card)
    if len(matches) != len(maps) * opponents:
        raise ValueError("Missing opponent rows")
    return matches, maps


def _summary(matches, maps, attack):
    pairs = [(old, new) for old, new in matches.values() if min(old, new) >= 0]
    incomplete = {card for (card, _), scores in matches.items() if min(scores) < 0}
    # Bound each missing outcome independently in favour of the incumbent.
    best, worst = (3, 0) if attack else (0, 3)
    bounds = [
        (old if old >= 0 else best, new if new >= 0 else worst) for old, new in matches.values()
    ]
    result = dict(
        maps=len(maps),
        complete_maps=len(maps) - len(incomplete),
        games=len(matches),
        pairs=len(pairs),
        old_missing=sum(x < 0 for x, _ in matches.values()),
        new_missing=sum(y < 0 for _, y in matches.values()),
    )
    sign = 1 if attack else -1
    for prefix, rows in (("", pairs), ("lower_", bounds)):
        result[prefix + "wins"] = sign * sum((y > 0) - (x > 0) for x, y in rows)
        result[prefix + "stars"] = sign * sum(y - x for x, y in rows)
        result[prefix + "triples"] = sign * sum((y == 3) - (x == 3) for x, y in rows)
    return result


def _report(groups):
    fields = next(iter(groups.values())).keys()
    total = {k: sum(g[k] for g in groups.values()) for k in fields}
    omitted = {name: {k: total[k] - g[k] for k in fields} for name, g in groups.items()}
    # Normalize each remaining sample separately for unequal block sizes.
    score = []
    for key in ("lower_wins", "lower_stars", "lower_triples"):
        score.append(min(r[key] / r["games"] for r in omitted.values()))
        score.append(total[key] / total["games"])
    score.append(-total["new_missing"])
    reasons = []
    if any(5 * g["complete_maps"] < 4 * g["maps"] for g in groups.values()):
        reasons.append("coverage")
    if total["new_missing"] > total["old_missing"]:
        reasons.append("more_unfinished")
    if any(r["lower_wins"] <= 0 for r in omitted.values()):
        reasons.append("unstable_wins")
    if any(r["lower_stars"] < 0 for r in omitted.values()):
        reasons.append("unstable_stars")
    return dict(
        groups=groups,
        total=total,
        leave_one_out=omitted,
        score=score,
        reasons=reasons,
        eligible=not reasons,
    )


def select(role, candidates, *, opponents=2, schedule=None):
    """Return a diagnostic ranking and eligible challengers, with no promotion.

    Supply {candidate: {group: [[global_map_id, opponent_index, old, new], ...]}}.
    Old and new are attack stars (0..3) or -1 for an explicitly unfinished
    game. All candidates must replay the same baseline on the same starts.
    Pass schedule={group: [global_map_id, ...]} to detect starts omitted
    across the entire cohort. Without it only internal consistency is checked.

    Wins, stars and triples are deltas in favour of the named role on pairs
    completed by both versions. Lower bounds cover all scheduled starts.
    Rank each endpoint by worst leave-one-group-out rate, then pooled rate.
    Fewer unfinished games and alphabetical order break any remaining ties.
    Admission requires at least 80% complete maps per group, no increase in
    unfinished games and robust gains in wins without a star regression.
    Empty finalists means retain the baseline even when ranking is nonempty.
    """
    if role not in ("attack", "defence"):
        raise ValueError("Unknown raid role")
    if type(opponents) is not int or opponents < 2:
        raise ValueError("Expected at least two fixed opponents")
    expected = _schedule(schedule) if schedule is not None else None
    reference = None
    reports = {}
    for name in _named(candidates, 1, "candidates"):
        panels = candidates[name]
        groups, ids, baseline = {}, {}, {}
        for block in _named(panels, 2, "tuning groups"):
            matches, maps = _block(panels[block], opponents)
            ids[block] = list(maps)
            baseline[block] = {key: old for key, (old, _) in matches.items()}
            groups[block] = _summary(matches, maps, role == "attack")
        actual = _schedule(ids)
        if expected is None:
            expected = actual
        if actual != expected:
            raise ValueError("Inconsistent tuning schedule")
        if reference is None:
            reference = baseline
        if baseline != reference:
            raise ValueError("Different baseline outcomes on the same starts")
        reports[name] = _report(groups)
    ranking = sorted(reports, key=lambda k: reports[k]["score"], reverse=True)
    finalists = [k for k in ranking if reports[k]["eligible"]]
    return dict(role=role, ranking=ranking, finalists=finalists, reports=reports, promoted=False)
