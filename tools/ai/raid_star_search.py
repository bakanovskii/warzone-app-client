"""Revisit partial saves until the planner stops improving them or reaches zero."""

import asyncio

from . import raid_star_step
from .raid_continuations import MAX_REPLY
from .raid_flow.panels import score
from .raid_flow.store import fingerprint, require


def alternatives(frames, limit, budget):
    """Probe the opening and rises in P(conceding at least the current limit)."""
    require(
        type(limit) is int and 1 <= limit <= 3 and type(budget) is int and 1 <= budget <= 16,
        "Invalid star search budget",
    )
    ranked = []
    previous = None
    for i, frame in enumerate(frames):
        # The defence cannot rescind stars already scored on a previous turn.
        if i and frames[i - 1]["stars"] >= limit:
            break
        pred = frame.get("attack_prediction")
        risk = sum(pred[limit:]) if pred else float(frame["stars"] >= limit)
        rise = 0 if previous is None else risk - previous
        previous = risk
        plan = frame.get("plan") or {}
        offers = plan.get("offers", [])
        actions = [v["action"] for v in offers]
        if actions.count(frame["stock"]) != 1:
            continue
        options = [
            v for v in offers if v["action"] != frame["stock"] and actions.count(v["action"]) == 1
        ]
        if not options:
            continue
        options.sort(key=lambda v: (-v["logit"], -v.get("visits", 0)))
        baseline = plan.get("baseline")
        menu = [v["action"] for v in options]
        if baseline in menu[1:]:
            menu.remove(baseline)
            menu.insert(1, baseline)
        ranked.append((rise, i, menu))
    if not ranked:
        return []
    first = ranked[0]
    ranked.sort(key=lambda r: -r[0])
    # Spread the first sweep over distinct decisions, then try alternatives
    # at those decisions before expanding to lower-ranked turns.
    order = [first] + [r for r in ranked if r[1] != first[1]]
    width = max(1, (budget + 1) // 2)
    result = []
    for j in range(0, len(order), width):
        window = order[j : j + width]
        for k in range(max(len(menu) for _, _, menu in window)):
            for _, i, menu in window:
                if k < len(menu):
                    result.append((i, menu[k]))
                    if len(result) == budget:
                        return result
    return result


async def refine(
    store, pool, state, *, excluded, budget=6, concurrency=4, steps=1024, device="cpu"
):
    """Run one automatic search, update and free replay using TRAIN evidence alone.

    Repeated calls use the accepted state. Each accepted update strictly
    reduces the sum of star limits. Idle and rejected steps keep their input.
    """
    require(
        type(concurrency) is int
        and 1 <= concurrency <= 23
        and type(budget) is int
        and 1 <= budget <= 16
        and type(steps) is int
        and 1 <= steps <= 1024,
        "Invalid refinement budget",
    )
    excluded = set(excluded)
    starts = raid_star_step._starts(store, state, [], excluded)
    pending = [e for e in starts if e["limit"] > 0]
    gate = asyncio.Semaphore(concurrency)

    async def play(e, steps):
        task = dict(card=e["card"], mode="branch", steps=steps, teacher=None)
        async with gate:
            return await pool.run(task, e["actor"] + state["model"])

    async def search(e):
        free = await play(e, ["plan_trace"] * MAX_REPLY)
        goal, frames = free
        require(score(goal) == e["limit"], "Stale star limit")
        raid_star_step._moves(frames)

        async def probe(index, action):
            path = ["plan_trace"] * MAX_REPLY
            path[index] = dict(offer=dict(stock=frames[index]["stock"], action=action))
            pair = await play(e, path)
            require(
                index < len(pair[1]) and pair[1][index]["played"] == action,
                "Simulator changed the requested action",
            )
            result = score(pair[0])
            if 0 <= result < e["limit"]:
                raid_star_step.demonstration(free, pair, index, suffix=True)
            return dict(reply=index + 1, action=action, goal=pair[0])

        async with asyncio.TaskGroup() as group:
            jobs = [
                group.create_task(probe(i, a)) for i, a in alternatives(frames, e["limit"], budget)
            ]
        trials = [job.result() for job in jobs]
        improved = [t for t in trials if 0 <= score(t["goal"]) < e["limit"]]
        lesson = None
        if improved:
            best = min(improved, key=lambda t: score(t["goal"]))
            lesson = dict(
                card=e["key"],
                team=e["actor"] + state["model"],
                reply=best["reply"],
                action=best["action"],
            )
        return dict(card=e["key"], actor=e["actor"], original=goal, trials=trials, lesson=lesson)

    async with asyncio.TaskGroup() as group:
        tasks = [group.create_task(search(e)) for e in pending]
    records = [t.result() for t in tasks]
    lessons = [r["lesson"] for r in records if r["lesson"]]
    report = dict(previous=fingerprint(state), records=records, state=state, update=None)
    if not lessons:
        return dict(report, status="no_improvement" if pending else "complete")
    update = await raid_star_step.advance(
        store,
        pool,
        state,
        lessons,
        excluded=excluded,
        device=device,
        steps=steps,
        concurrency=concurrency,
    )
    if update["accepted"]:

        def total(x):
            return sum(e["limit"] for e in x.get("saves", []))

        require(total(update["state"]) < total(state), "Refinement made no progress")
    return dict(
        report,
        update=update,
        state=update["state"],
        status="accepted" if update["accepted"] else "rejected",
    )
