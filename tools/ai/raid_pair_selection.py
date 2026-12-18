"""Exploratory selection on tune cards, separate from the final promotion test.

Scores are attack stars, with -1 for an unfinished raid. Index zero is the
parent. A card belongs to a comparison only if both sides finished against
both fixed opponents. A third candidate cannot remove that card.
"""

import numpy as np


def _scores(matrix):
    y = np.asarray(matrix)
    if y.ndim != 3 or y.shape[1] != 2 or not y.shape[2]:
        raise ValueError("Expected [cards, 2 opponents, parent + candidates]")
    if y.dtype.kind not in "iuf" or not np.isin(y, (-1, 0, 1, 2, 3)).all():
        raise ValueError("Stars must be integers in -1..3")
    return y.astype(np.int64, copy=False)


def gate(matrix, attack):
    """Rank by paired rates. Keep the existing coverage, progress and stop vetoes.

    Top-level totals and the parent row use the selected comparison. Each
    challenger also carries the parent totals measured on its own cards.
    """
    if not isinstance(attack, (bool, np.bool_)):
        raise ValueError("Expected boolean attack flag")
    return _rank(_scores(matrix), attack, hold=False)


def _rank(y, attack, *, hold):
    complete = (y >= 0).all(axis=1)
    gaps = (y < 0).sum(axis=(0, 1))
    records = []
    for i in range(y.shape[2]):
        mask = complete[:, 0] & complete[:, i]
        old, new = y[mask, :, 0], y[mask, :, i]
        a = (old > 0 if attack else old == 0).astype(np.int64)
        b = (new > 0 if attack else new == 0).astype(np.int64)
        w = b - a
        s = new - old if attack else old - new
        dw, ds = int(w.sum()), int(s.sum())
        changed = int((s != 0).any(axis=1).sum())
        reasons = []
        if i:
            if not len(new) or 5 * len(new) < 4 * len(y):
                reasons.append("coverage")
            if gaps[i] > gaps[0]:
                reasons.append("more_unfinished")
            if changed < 2:
                reasons.append("few_informative_cards")
            if dw < 0:
                reasons.append("fewer_wins")
            if ds < 0:
                reasons.append("worse_stars")
            if dw == ds == 0:
                reasons.append("tie")
            utility = (4 * w + s).sum(axis=1)
            if len(new) and 0 < utility.sum() <= utility.max():
                reasons.append("one_card_only")
        records.append(
            dict(
                index=i,
                complete=len(new),
                pairs=2 * len(new),
                parent_wins=int(a.sum()),
                parent_stars=int(old.sum()),
                wins=int(b.sum()),
                stars=int(new.sum()),
                delta_wins=dw,
                delta_stars=ds,
                wins_by_opponent=w.sum(axis=0).tolist(),
                stars_by_opponent=s.sum(axis=0).tolist(),
                unfinished=int(gaps[i]),
                changed_cards=changed,
                reasons=reasons,
            )
        )

    def key(i):
        row = records[i]
        n = max(1, row["pairs"])
        return (
            bool(row["reasons"]),
            not row["pairs"],
            -row["delta_wins"] / n,
            -row["delta_stars"] / n,
            -min(row["wins_by_opponent"]) / n,
            -min(row["stars_by_opponent"]) / n,
            row["unfinished"],
            i,
        )

    ranking = sorted(range(1, len(records)), key=key)
    index = ranking[0] if not hold and ranking and not records[ranking[0]]["reasons"] else 0
    row = records[index]
    records[0].update(
        complete=row["complete"],
        pairs=row["pairs"],
        wins=row["parent_wins"],
        stars=row["parent_stars"],
        parent_wins=row["parent_wins"],
        parent_stars=row["parent_stars"],
    )
    return dict(
        index=index,
        ranking=ranking,
        attempted=len(y),
        complete=row["complete"],
        pairs=row["pairs"],
        attack=bool(attack),
        metrics=records,
    )


def instability(matrix, attack):
    """Return card indices whose removal changes the winner, including veto flips."""
    y = _scores(matrix)
    original = gate(y, attack)["index"]
    return [i for i in range(len(y)) if gate(np.delete(y, i, axis=0), attack)["index"] != original]


def _panel(scores, cases, geometry, seen):
    if not cases or not isinstance(scores.get("roster_id"), str) or not scores["roster_id"]:
        raise ValueError("Missing tune cards or ordered roster identity")
    if type(scores.get("games")) is not int or scores["games"] <= 0:
        raise ValueError("Invalid game count")
    for card in cases:
        if card.get("split") != "tune":
            raise ValueError("Only tune cards are eligible for selection")
        family = card.get("family")
        layout = geometry(card["position"]) if geometry else card.get("geometry")
        for value, ids in zip((family, layout), seen, strict=True):
            if not isinstance(value, str) or not value or value in ids:
                raise ValueError("Missing or repeated family or geometry")
            ids.add(value)
    sides = [_scores(scores[key]) for key in ("attacks", "defences")]
    if any(len(side) != len(cases) for side in sides):
        raise ValueError("Tune scores do not cover the declared panel")
    return sides


def select_cross(scores, cases, *, extra=None, geometry=None):
    """Select both sides and request at most one extra panel for unstable decisions.

    Each panel carries an ordered roster_id, games, attacks and defences.
    The caller binds roster_id to the same frozen candidates and opponents.
    Supply geometry(position) for raw cards or a geometry ID for each card.
    extra() returns (scores, cases) for an equally sized disjoint tune panel
    or None if the time budget cannot cover the repeat. A stable side always
    keeps its first result. On unresolved sides retain the parent and keep the
    exploratory ranking for diagnostics. Count extra_games only once per cross.
    """
    seen = (set(), set())
    primary = _panel(scores, cases, geometry, seen)
    sides = (True, False)
    flips = [instability(y, attack) for y, attack in zip(primary, sides, strict=True)]
    additional = extra() if any(flips) and extra is not None else None
    games = 0
    if additional is not None:
        other, cards = additional
        more = _panel(other, cards, geometry, seen)
        if (
            scores["roster_id"] != other["roster_id"]
            or scores["games"] != other["games"]
            or any(x.shape != z.shape for x, z in zip(primary, more, strict=True))
        ):
            raise ValueError("Extra panel must repeat the same roster and schedule")
        games = other["games"]

    decisions = []
    for i, attack in enumerate(sides):
        y = primary[i]
        provisional = gate(y, attack)["index"]
        stability = dict(primary=flips[i])
        status = "stable"
        if flips[i]:
            status = "unavailable"
            if additional is not None:
                y = np.concatenate((primary[i], more[i]))
                stability["combined"] = instability(y, attack)
                status = "unresolved" if stability["combined"] else "extended"
        result = _rank(y, attack, hold=status in ("unavailable", "unresolved"))
        result.update(
            provisional=provisional, stability=stability, status=status, extra_games=games
        )
        decisions.append(result)
    return tuple(decisions)
