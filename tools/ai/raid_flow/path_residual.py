"""Fit a bounded proposal for one TRAIN rescue without resizing the optimizer.

The two extra units belong to an inference copy. Retest both the original
route and unrelated games after changing the parent. A proposal is never a
certificate that the move will enter the search or improve defence.
"""

import asyncio
import json
import math
from array import array
from copy import deepcopy

from .. import raid_continuations as lines
from . import path_policy as path
from .store import encode, fingerprint, require


def observations(card, free, win, label, retained, trials):
    """Protect the winner and learn from earlier departures in free games.

    Only the first diverging decision is still on the same board. Later
    decisions belong to a different game. We constrain score changes, without
    assigning losses to individual moves or training on held-out outcomes.
    """
    pivot = path.verify(card, free, win, label)
    target = win[1][pivot]["policy_inputs"]
    anchors = []
    for i, frame in enumerate(win[1]):
        choices = path.menu(frame)
        if i == pivot:
            require(choices.count(target) == 1, "Ambiguous target")
            choices.remove(target)
        anchors.extend(choices)
    for other, (result, frames) in retained:
        require(
            other["split"] == "train"
            and lines._stars(result) == 0
            and frames
            and all(f["stock"] == f["played"] for f in frames),
            "Expected an unassisted TRAIN win",
        )
        for frame in frames:
            anchors.extend(path.menu(frame))
    earlier = {}
    for case, trial in trials:
        require(case == card, "Different training start")
        observed = path.measure(free[1], win[1], trial, pivot)
        for n, frame in enumerate(trial[1][:pivot]):
            if frame["attack"] != free[1][n]["attack"]:
                break
            for row in path.menu(frame):
                earlier[tuple(row)] = row
            if n == observed["prefix"]:
                break
    return target, anchors, list(earlier.values())


def fit(target, anchors):
    """Separate the target from the convex hull of protected policy inputs.

    Frank-Wolfe iterations on target minus anchors give a separating
    direction. Check the actual minimum gap rather than assuming convergence.
    """
    import numpy as np

    width = len(target)
    require(width in (105, 113) and 0 < len(anchors) <= 8192, "Bad feature bank")
    x = np.asarray(target, dtype=np.float32).astype(np.float64)
    rows = np.asarray(anchors, dtype=np.float32).astype(np.float64)
    require(
        x.shape == (width,)
        and rows.shape == (len(anchors), width)
        and np.isfinite(x).all()
        and np.isfinite(rows).all(),
        "Invalid policy features",
    )
    diff = x - np.unique(rows, axis=0)
    require(not (diff == 0).all(axis=1).any(), "Identical protected policy input")
    point = diff[(diff * diff).sum(axis=1).argmin()].copy()
    best = 0.0
    normal = None
    for _ in range(6000):
        length = np.linalg.norm(point)
        if length < 1e-10:
            break
        dots = diff @ point
        index = dots.argmin()
        gap = dots[index] / length
        if gap > best:
            best, normal = gap, point / length
        if gap >= 0.999 * length:
            break
        step = diff[index] - point
        point -= step * ((step @ point) / (step @ step))
    require(normal is not None and best > 1e-6, "No safe linear separation")
    return normal, x @ normal, best


def neurons(boundary, *, boost, width, plateau=0.0):
    """Two shifted ReLUs cap the bonus outside the observed region."""
    normal, centre, gap = boundary
    require(
        0 <= plateau < width < 1 and math.isfinite(boost) and boost > 0,
        "Invalid correction",
    )
    scale = min(80 / max(1, abs(centre) + gap), 1 / ((width - plateau) * gap))
    output = boost / (scale * gap * (width - plateau))
    require(0 < output <= 100, "Correction outside native limits")
    return [
        dict(
            weights=(scale * normal).tolist(),
            bias=float(scale * (cut * gap - centre)),
            output=float(value),
        )
        for cut, value in [(width, output), (plateau, -output)]
    ]


def compose(model, correction):
    """Return a native inference model, leaving the trained core intact."""
    width = {"warzone-self-play-policy-v10": 105, "warzone-self-play-policy-v11": 113}.get(
        model["format"]
    )
    require(
        width is not None
        and 1 <= len(model["hidden"]) <= 126
        and len(correction) == 2
        and all(
            len(u["weights"]) == width
            and all(abs(v) <= 100 for v in [*u["weights"], u["bias"], u["output"]])
            for u in correction
        ),
        "Incompatible inference correction",
    )
    child = deepcopy(model)
    child["hidden"].extend(deepcopy(correction))
    return child


async def games(pool, entries, defence):
    """Keep the original order, including unfinished games."""
    require(
        entries
        and len(defence) == 3
        and all(e["card"]["split"] == "train" and len(e["actor"]) == 2 for e in entries)
        and len({e["card"]["family"] for e in entries}) == len(entries),
        "Expected unique TRAIN comparisons",
    )

    return await asyncio.gather(
        *(pool.run(dict(card=e["card"], mode="match"), e["actor"] + defence) for e in entries)
    )


async def review(pool, entries, before, after):
    """Recheck a proposed inference copy on a fixed TRAIN panel at each update."""
    previous, current = await asyncio.gather(
        games(pool, entries, before), games(pool, entries, after)
    )
    return comparison(entries, before, after, previous, current)


def comparison(entries, before, after, previous, current):
    changes = []
    for entry, a, b in zip(entries, previous, current, strict=True):
        changes.append((entry["card"]["family"], lines._stars(a), lines._stars(b)))
    settled = [(x, y) for _, x, y in changes if x is not None and y is not None]
    gained = [f for f, x, y in changes if x is not None and x > 0 and y == 0]
    lost = [f for f, x, y in changes if x == 0 and y != 0]
    missing = [f for f, x, y in changes if x is not None and y is None]
    saved = sum(x - y for x, y in settled)
    triples = sum((x == 3) - (y == 3) for x, y in settled)
    return dict(
        identity=fingerprint([entries, before, after]),
        before={f: x for f, x, _ in changes},
        after={f: y for f, _, y in changes},
        pairs=len(settled),
        gained=gained,
        lost=lost,
        missing=missing,
        stars_saved=saved,
        triples_saved=triples,
        improved=bool(gained) and not lost and not missing and min(saved, triples) >= 0,
    )


async def propose(store, pool, entry, defence, label, retained, panel, *, boost, width, attempts):
    """Rebuild the current teacher line, then mine premature moves from free rollouts.

    Each fit starts from the same core. Keep a proposal only if the free game
    actually uses the missing move, wins, and preserves earlier TRAIN wins.
    No optimizer, deployment selection or held-out evaluations are modified.
    """
    card = entry["card"]
    reply = label["reply"]
    require(
        card["split"] == "train"
        and entry in panel
        and all(e in panel for e in retained)
        and 1 <= attempts <= 8
        and 1 <= reply <= lines.MAX_REPLY,
        "Invalid training proposal",
    )

    async def trace(e, model, teacher=None):
        steps = ["plan_trace"] * lines.MAX_REPLY
        if teacher is not None:
            steps[teacher - 1] = "teacher_offer"
        task = dict(mode="branch", card=e["card"], steps=steps, teacher=teacher, full_trace=True)
        return await pool.run(task, e["actor"] + model)

    free, win = await asyncio.gather(trace(entry, defence), trace(entry, defence, reply))
    pivot = path.verify(card, free, win, label)
    report = dict(source=defence, attempts=[], candidate=None)
    # Distinct legal commands can differ only in the planner features.
    # A policy-only bonus would boost both. Reject just this proposal,
    # after checking the action identity and the native trace.
    frame = win[1][pivot]
    choices = path.menu(frame)
    require(choices, "Missing teacher menu")
    target = array("f", frame["policy_inputs"])
    matches = sum(array("f", row) == target for row in choices)
    if matches > 1:
        return dict(report, reason="ambiguous_policy_target", matches=matches)
    wins = await asyncio.gather(*(trace(e, defence) for e in retained))
    bank = [(e["card"], game) for e, game in zip(retained, wins, strict=True)]
    parent = json.loads(store.get(defence[0]))
    failures = []
    for _ in range(attempts):
        target, anchors, extra = observations(card, free, win, label, bank, failures)
        if target in extra:
            return dict(report, reason="indistinguishable_earlier_action")
        try:
            boundary = await asyncio.to_thread(fit, target, anchors + extra)
        except ValueError as exc:
            return dict(report, reason=str(exc))
        try:
            units = neurons(boundary, boost=boost, width=width)
        except ValueError as exc:
            if str(exc) != "Correction outside native limits":
                raise
            return dict(report, reason="correction_limit")
        key = store.put(encode(compose(parent, units)))
        if any(a["policy"] == key for a in report["attempts"]):
            return dict(report, reason="unchanged_proposal")
        model = [key, *defence[1:]]
        trial = await trace(entry, model)
        result = path.measure(free[1], win[1], trial, pivot)
        report["attempts"].append(
            dict(result, policy=key, trace=store.put_json(trial), extra=len(extra))
        )
        if result["reached"]:
            if not (result["offered"] and result["picked"] and result["stars"] == 0):
                return dict(report, reason="unconfirmed_rescue")
            check = await review(pool, panel, defence, model)
            require(card["family"] in check["gained"], "Free match disagrees with trace")
            if check["improved"]:
                return dict(
                    report, candidate=model, review=check, residual=store.put(encode(units))
                )
            return dict(report, reason="panel_regression", review=check)
        failures.append((card, trial))
    return dict(report, reason="attempt_limit")
