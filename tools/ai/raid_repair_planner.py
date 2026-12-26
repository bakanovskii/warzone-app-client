"""Relearn a frozen defender's lost choices on the updated networks' actual menus.

The old action is a hypothesis. Only a better terminal outcome after one
intervention supplies a label. Free games with the new planner decide whether
to keep a repair. Promotion against the old networks is a separate check.
"""

import asyncio
import json
from array import array

from . import raid_star_step as stars
from .raid_continuations import MAX_REPLY, same_prefix
from .raid_flow.panels import score
from .raid_flow.store import encode, fingerprint, require


def _pivot(previous, current):
    """Stop at the first discrepancy, including a change in tactical memory."""
    for i, (a, b) in enumerate(zip(previous, current, strict=False)):
        if i >= MAX_REPLY or a["attack"] != b["attack"]:
            return None
        if a["played"] != b["played"]:
            offers = (b.get("plan") or {}).get("offers", [])
            actions = [o["action"] for o in offers]
            if actions.count(a["played"]) != 1 or actions.count(b["stock"]) != 1:
                return None
            gap = (
                offers[actions.index(b["stock"])]["logit"]
                - offers[actions.index(a["played"])]["logit"]
            )
            return i, a["played"], gap
        if not same_prefix(a, b):
            return None
    return None


def _pack(moves):
    # Keep only native float32 inputs, not every decoded Python float and frame.
    return [([array("f", x) for x in menu], old, target) for menu, old, target in moves]


def _batches(rows):
    targets = [i for i, r in enumerate(rows) if "label" in r]
    if not targets:
        return
    yield targets, "all"
    wins = [i for i in targets if rows[i]["target"] == 0]
    if 1 < len(wins) < len(targets):
        yield wins, "all"
    # A single large change can make the joint margin constraints infeasible.
    # Retry easier rescues before smaller reductions in conceded stars.
    if len(targets) > 1:
        for i in sorted(targets, key=lambda i: (rows[i]["target"] != 0, rows[i]["gap"])):
            yield [i], "all"
    # If protecting every partial loss was too constraining, try protecting
    # only victories during fitting. Free replay still checks every start.
    if any(r["anchor"] and i not in targets for i, r in enumerate(rows) if r["current"] > 0):
        yield targets, "wins"


def _rank(before, after, targets):
    """No new unfinished game, no terminal regression, at least one real rescue."""
    require(len(before) == len(after), "Incomplete repair screen")
    settled = [(x, y) for x, y in zip(before, after, strict=True) if x >= 0]
    if any(not 0 <= y <= x for x, y in settled):
        return None
    if not any(0 <= after[i] < before[i] for i in targets):
        return None
    return (
        sum(y == 0 < x for x, y in settled),
        sum(x - y for x, y in settled),
        sum(x < 0 <= y for x, y in zip(before, after, strict=True)),
    )


async def repair(
    store, pool, protected, model, *, excluded, device="cpu", steps=1024, concurrency=4, max_fits=2
):
    """Try bounded independent planner fits from one post-update snapshot.

    Unfinished free games never produce targets or count as victories.
    The returned model can still lag behind protected. It is the best
    verified improvement over model, not an accepted league member.
    """
    require(
        len(model) == len(protected["model"]) == 3
        and type(steps) is int
        and 1 <= steps <= 1024
        and type(concurrency) is int
        and 1 <= concurrency <= 23
        and type(max_fits) is int
        and 1 <= max_fits <= 16,
        "Invalid repair request",
    )
    starts = stars._starts(store, protected, [], excluded)
    require(starts, "Empty protected panel")
    slots = asyncio.Semaphore(concurrency)

    async def batch(fn):
        async def bounded(e):
            async with slots:
                return await fn(e)

        async with asyncio.TaskGroup() as group:
            jobs = [group.create_task(bounded(e)) for e in starts]
        return [j.result() for j in jobs]

    async def play(e, weights, *, pivot=None, action=None, extend=False):
        line = ["plan_trace"] * MAX_REPLY
        if pivot is not None:
            i, stock = pivot
            line[i] = dict(offer=dict(stock=stock, action=action))
        task = dict(card=e["card"], mode="branch", steps=line, teacher=None)
        team = e["actor"] + weights
        goal, frames = await pool.run(task, team)
        result = score(goal)
        if extend and 0 <= result < 3 and len(frames) == MAX_REPLY:
            terminal, full = await pool.run(dict(task, full_trace=True), team)
            require(
                terminal == goal
                and len(full) >= MAX_REPLY
                and all(
                    stars._same_frame(a, b) for a, b in zip(frames, full[:MAX_REPLY], strict=True)
                ),
                "Inconsistent planner continuation",
            )
            frames = full
        return goal, frames

    async def prepare(e):
        free = await play(e, model, extend=True)
        goal, frames = free
        n = score(goal)
        moves = stars._moves(frames)
        row = dict(
            card=e["key"],
            actor=e["actor"],
            limit=e["limit"],
            current=n,
            anchor=_pack(moves) if 0 <= n < 3 else [],
        )
        if n < 0 or n <= e["limit"]:
            return row
        old, previous = await play(e, protected["model"])
        stars._moves(previous)
        if score(old) < 0:
            row["previous_unfinished"] = True
            return row
        require(score(old) <= e["limit"], "Stale protected outcome")
        change = _pivot(previous, frames)
        if change is None:
            return row
        i, action, gap = change
        alt = await play(e, model, pivot=(i, frames[i]["stock"]), action=action, extend=True)
        require(
            i < len(alt[1]) and alt[1][i]["played"] == action,
            "Requested repair was not played",
        )
        target = score(alt[0])
        row.update(reply=i + 1, action=action, target=target, gap=gap)
        if 0 <= target < n:
            path = stars._path(free, alt, i, suffix=True, companion=False)
            row["label"] = _pack(path)
        return row

    rows = await batch(prepare)
    before = [r["current"] for r in rows]
    best, best_rank, final = model, None, before
    attempts = []
    for targets, scope in _batches(rows):
        if len(attempts) >= max_fits:
            break
        data = []
        for i, row in enumerate(rows):
            if i in targets:
                data.extend(row["label"])
            elif scope == "all" or row["current"] == 0:
                data.extend(row["anchor"])
        plan, fit = await asyncio.to_thread(
            stars._fit,
            json.loads(store.get(model[-1])),
            data,
            steps=steps,
            device=device,
            allow_partial=True,
        )
        attempt = dict(targets=targets, scope=scope, fit=fit, accepted=False)
        attempts.append(attempt)
        if not fit["changed"]:
            continue
        candidate = model[:2] + [store.put(encode(plan))]

        async def replay(e, candidate=candidate):
            game = await pool.run(dict(card=e["card"], mode="match"), e["actor"] + candidate)
            return score(game)

        scores = await batch(replay)
        rank = _rank(before, scores, targets)
        attempt.update(model=candidate, scores=scores, accepted=rank is not None)
        if rank is not None and (best_rank is None or rank > best_rank):
            best, best_rank, final = candidate, rank, scores
            if all(0 <= y <= r["limit"] for r, y in zip(rows, scores, strict=True)):
                break
    stats = dict(
        starts=len(starts),
        regressions=sum(not 0 <= r["current"] <= r["limit"] for r in rows),
        unfinished=before.count(-1),
        probes=sum("target" in r for r in rows),
        improved=sum("label" in r for r in rows),
        fits=len(attempts),
        changed=best != model,
        wins_recovered=best_rank[0] if best_rank else 0,
        stars_saved=best_rank[1] if best_rank else 0,
        remaining=sum(not 0 <= y <= r["limit"] for r, y in zip(rows, final, strict=True)),
    )
    for r in rows:
        del r["anchor"]
        r.pop("label", None)
    return dict(
        model=best,
        stats=stats,
        protected=fingerprint(protected),
        source=model,
        rows=rows,
        attempts=attempts,
        scores=final,
    )
