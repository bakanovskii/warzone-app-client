"""Exploratory selection on tune cards, separate from the final promotion test.

Scores are attack stars, with -1 for an unfinished raid. Index zero is the
parent. A card belongs to a comparison only if both sides finished against
both fixed opponents. A third candidate cannot remove that card.
"""

import numpy as np

if __package__:
    from .raid_autonomy import paired_gate
    from .raid_stable_selection import select as select_stable
else:
    from raid_autonomy import paired_gate
    from raid_stable_selection import select as select_stable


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


def _panel(scores, cases, geometry, seen, *, split, fixed):
    roster = scores.get("roster_id")
    if not cases or not isinstance(roster, str) or not roster.strip():
        raise ValueError("Missing cards or ordered roster identity")
    games = scores.get("games")
    if type(games) is not int or games <= 0 or games % len(cases):
        raise ValueError("Expected the same number of games per card")
    for card in cases:
        if card.get("split") != split:
            raise ValueError(f"Expected {split} cards")
        family = card.get("family")
        layout = geometry(card["position"]) if geometry else card.get("geometry")
        for value, ids in zip((family, layout), seen, strict=True):
            if not isinstance(value, str) or not value.strip() or value in ids:
                raise ValueError("Missing or repeated family or geometry")
            ids.add(value)
    sides = [_scores(scores.get(key)) for key in ("attacks", "defences")]
    if any(len(side) != len(cases) for side in sides):
        raise ValueError("Scores do not cover the declared panel")
    if fixed and any(side.shape[2] != 2 for side in sides):
        raise ValueError("Expected exactly [champion, frozen challenger] on each side")
    return sides


def _fixed_groups(attack, primary, repeat):
    """Keep both opponents of a layout in the same preassigned TUNE block."""
    groups = {}
    for name, (cards, scores) in (("primary", primary), ("repeat", repeat)):
        groups[name] = [
            [card["family"], opponent, int(old), int(new)]
            for card, row in zip(cards, scores, strict=True)
            for opponent, (old, new) in enumerate(row)
        ]
    report = select_stable("attack" if attack else "defence", {"challenger": groups})
    return report["reports"]["challenger"]


def select_cross(scores, cases, *, extra=None, geometry=None, fixed=False):
    """Nominate on one tune panel and replicate on a disjoint panel for both sides.

    Supply extra as a ready (scores, cases) pair or a callback returning it
    or None. Always count a ready panel. Request a repeat when either side
    could change or is sensitive to removing a single card. In fixed mode
    always request both panels for one checkpoint against the champion.

    A leave-one-out stable ranking on one panel cannot establish replication.
    Only the original nominee can advance. It must clear the same coverage,
    win, star and completion checks on each panel, and remain the stable
    winner after pooling. Never switch to a new contender on replication.
    In fixed mode wins must also improve on both panels when missing
    results are resolved in favour of the incumbent.
    The two decisions share a single extra_games cost.
    """
    seen = (set(), set())
    primary = _panel(scores, cases, geometry, seen, split="tune", fixed=fixed)
    sides = (True, False)
    first = [gate(y, attack)["index"] for y, attack in zip(primary, sides, strict=True)]
    flips = [instability(y, attack) for y, attack in zip(primary, sides, strict=True)]
    needed = fixed or any(first) or any(flips)
    additional = extra
    if callable(extra):
        additional = extra() if needed else None
    games = 0
    if additional is not None:
        other, cards = additional
        more = _panel(other, cards, geometry, seen, split="tune", fixed=fixed)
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
        candidate = first[i]
        stability = dict(primary=flips[i])
        reasons = []
        if additional is None:
            if fixed or candidate or flips[i]:
                reasons.append("missing_repeat")
            status = "unavailable" if reasons else "stable"
        else:
            if fixed:
                blocks = _fixed_groups(attack, (cases, primary[i]), (cards, more[i]))
                stability["blocks"] = blocks
                if candidate:
                    reasons.extend("blocks_" + reason for reason in blocks["reasons"])
            if candidate:
                check = gate(more[i], attack)["metrics"][candidate]
                reasons.extend("repeat_" + reason for reason in check["reasons"])
            y = np.concatenate((y, more[i]))
            if gate(y, attack)["index"] != candidate:
                reasons.append("changed_winner")
            stability["combined"] = instability(y, attack)
            if stability["combined"]:
                reasons.append("unstable")
            status = "unresolved" if reasons else "extended"
        result = _rank(y, attack, hold=bool(reasons))
        result.update(
            provisional=candidate,
            stability=stability,
            status=status,
            reasons=reasons,
            extra_games=games,
        )
        decisions.append(result)
    return tuple(decisions)


def confirm_fixed(
    panels,
    *,
    roster_id,
    expected_blocks,
    attempts=1,
    min_maps=200,
    draws=15000,
    seed=181226,
    geometry=None,
):
    """Evaluate one predeclared challenger once after all validation blocks finish.

    Pass (scores, cases) blocks from the frozen validation schedule. The caller
    pins the order of the cards and the roster_id (including both opponents and
    both columns) before observing scores. No tuning cards, interim promotion,
    alternative checkpoint or reselection is allowed. Disjoint families are
    the sampling units. Both opponents stay together during resampling.
    """
    if type(expected_blocks) is not int or expected_blocks < 1:
        raise ValueError("Invalid validation schedule")
    seen = (set(), set())
    batches = []
    per_card = None
    for scores, cases in panels:
        sides = _panel(scores, cases, geometry, seen, split="valid", fixed=True)
        if scores["roster_id"] != roster_id:
            raise ValueError("Validation roster differs from the frozen pair")
        games = scores["games"] // len(cases)
        if per_card is not None and games != per_card:
            raise ValueError("Validation game schedule changed")
        per_card = games
        batches.append(sides)
    if len(batches) != expected_blocks:
        raise ValueError("Validation must cover the entire predeclared schedule")

    decisions = []
    for i, attack in enumerate((True, False)):
        y = np.concatenate([block[i] for block in batches])
        test = paired_gate(
            y, attack=attack, attempts=attempts, min_maps=min_maps, draws=draws, seed=seed
        )
        kept = y[(y >= 0).all((1, 2))]
        w = kept > 0 if attack else kept == 0
        decisions.append(
            dict(
                test=test,
                promote=test["promote"],
                index=int(test["promote"]),
                pairs=2 * len(kept),
                wins=w.sum((0, 1)).tolist(),
                stars=kept.sum((0, 1)).tolist(),
                rescued=int((~w[:, :, 0] & w[:, :, 1]).sum()),
                lost=int((w[:, :, 0] & ~w[:, :, 1]).sum()),
                by_opponent=w.sum(0).tolist(),
                star_by_opponent=kept.sum(0).tolist(),
                three=(kept == 3).sum((0, 1)).tolist(),
                unsettled=(y < 0).sum(0).tolist(),
            )
        )
    return tuple(decisions)
