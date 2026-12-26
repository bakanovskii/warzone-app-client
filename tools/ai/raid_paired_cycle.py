"""Reanalyse the same TRAIN deployments against two frozen attackers.

The planner sees its menu, not the identity of the opponent. A shared
choice is trainable only when both continuations respect their bounds.
"""

import asyncio

from . import raid_star_step as stars
from .raid_continuations import MAX_REPLY
from .raid_flow.panels import score
from .raid_flow.store import fingerprint, require
from .raid_star_search import alternatives


def _menu(frame):
    return (frame.get("plan") or {}).get("offers", [])


def _key(offers):
    return stars.menu_key([o["inputs"] for o in offers])


def _paired_starts(store, state, cards, actors, excluded):
    starts = stars._starts(store, state, [], excluded)
    index = {(e["key"], tuple(e["actor"])): e for e in starts}
    require(len(actors) == 2 and actors[0] != actors[1], "Expected two distinct attackers")
    require(cards and len(cards) == len(set(cards)), "Missing or duplicate deployment")
    pairs = []
    for card in cards:
        pair = [index.get((card, tuple(a))) for a in actors]
        require(all(pair), "Missing measured outcome against one attacker")
        pairs.append(pair)
    return pairs


async def collect(store, pool, state, cards, actors, *, excluded, budget=4, concurrency=4):
    """Find one compatible change per deployment. Keep rejected probes for diagnosis."""
    require(
        type(concurrency) is int
        and 1 <= concurrency <= 23
        and type(budget) is int
        and 1 <= budget <= 16,
        "Invalid paired search budget",
    )
    pairs = _paired_starts(store, state, cards, actors, excluded)
    slots = asyncio.Semaphore(concurrency)

    async def play(e, steps):
        task = dict(card=e["card"], mode="branch", steps=steps, teacher=None)
        async with slots:
            return await pool.run(task, e["actor"] + state["model"])

    async def one(pair):
        async with asyncio.TaskGroup() as group:
            free = [group.create_task(play(e, ["plan_trace"] * MAX_REPLY)) for e in pair]
        original = [task.result() for task in free]
        menus = []
        requests = {}
        counts = []
        for side, (goal, frames) in enumerate(original):
            limit = pair[side]["limit"]
            require(score(goal) == limit, "Stale paired outcome")
            stars._moves(frames)
            choices = alternatives(frames, limit, budget) if limit else []
            counts.append(len(choices))
            table = {}
            for i, frame in enumerate(frames):
                offers = _menu(frame)
                if len(offers) > 1:
                    table.setdefault(_key(offers), i)
            menus.append(table)
            for i, action in choices:
                offers = _menu(frames[i])
                column = [v["action"] for v in offers].index(action)
                requests[side, i, column] = None

        async def probe(side, i, column):
            e = pair[side]
            base = original[side]
            frame = base[1][i]
            action = _menu(frame)[column]["action"]
            steps = ["plan_trace"] * MAX_REPLY
            steps[i] = dict(offer=dict(stock=frame["stock"], action=action))
            result = await play(e, steps)
            require(
                i < len(result[1]) and result[1][i]["played"] == action,
                "Simulator changed the requested action",
            )
            after = score(result[0])
            if 0 <= after <= e["limit"]:
                stars._path(base, result, i, suffix=True, companion=after == e["limit"])
            return dict(side=side, reply=i + 1, action=action, goal=result[0])

        async def measure(keys):
            async with asyncio.TaskGroup() as group:
                jobs = {k: group.create_task(probe(*k)) for k in keys}
            return {k: task.result() for k, task in jobs.items()}

        trials = await measure(requests)
        candidates = []
        missing = {}
        for key, result in trials.items():
            side, i, column = key
            if not 0 <= score(result["goal"]) < pair[side]["limit"]:
                continue
            group = [key]
            # Use the first occurrence of this menu on the other path.
            # Match the input column, never a command copied across boards.
            inputs = _key(_menu(original[side][1][i]))
            j = menus[1 - side].get(inputs)
            if j is not None:
                other = (1 - side, j, column)
                group.append(other)
                if other not in trials:
                    missing[other] = None
            candidates.append(group)
        trials.update(await measure(missing))
        viable = []
        for group in candidates:
            lessons = []
            wins = gain = 0
            for key in group:
                t = trials[key]
                e = pair[t["side"]]
                after = score(t["goal"])
                if not 0 <= after <= e["limit"]:
                    break
                if after == 3:
                    # The saved limit already demands a terminal replay.
                    # Do not train the whole losing line as a companion.
                    continue
                lesson = dict(
                    card=e["key"],
                    team=e["actor"] + state["model"],
                    reply=t["reply"],
                    action=t["action"],
                )
                if after == e["limit"]:
                    lesson["companion"] = True
                gain += e["limit"] - after
                wins += int(after == 0 < e["limit"])
                lessons.append(lesson)
            else:
                viable.append((wins, gain, lessons))
        # A gain against both attackers can be discovered twice. Deduplicate
        # the whole pair before spending optimizer steps on another path.
        options = {}
        for _, _, lessons in sorted(viable, key=lambda v: v[:2], reverse=True):
            key = tuple(sorted(map(fingerprint, lessons)))
            options.setdefault(key, lessons)
        paths = list(options.values())
        return dict(
            card=pair[0]["key"],
            original=[g for g, _ in original],
            choices=counts,
            shared=len(menus[0].keys() & menus[1].keys()),
            trials=list(trials.values()),
            improved=len(candidates),
            blocked=len(candidates) - len(viable),
            lessons=paths[0] if paths else [],
            alternatives=paths[1:],
        )

    async with asyncio.TaskGroup() as group:
        tasks = [group.create_task(one(pair)) for pair in pairs]
    return [t.result() for t in tasks]


def _batches(records):
    """Keep both sides together, even when isolating incompatible deployments."""
    groups = [row for row in records if row["lessons"]]
    if not groups:
        return
    yield [lesson for row in groups for lesson in row["lessons"]]
    for rank in range(max(len(row["alternatives"]) for row in groups)):
        for i, row in enumerate(groups):
            if rank < len(row["alternatives"]):
                yield [
                    lesson
                    for j, other in enumerate(groups)
                    for lesson in (row["alternatives"][rank] if i == j else other["lessons"])
                ]
    if len(groups) > 1:
        for row in groups:
            yield row["lessons"]


async def advance(
    store,
    pool,
    state,
    cards,
    actors,
    *,
    excluded,
    budget=4,
    concurrency=4,
    steps=1024,
    device="cpu",
    max_fits=3,
):
    """Rebuild the targets after every accepted step. Never reuse stale continuations."""
    require(type(max_fits) is int and 1 <= max_fits <= 16, "Invalid fit budget")
    excluded = set(excluded)
    records = await collect(
        store, pool, state, cards, actors, excluded=excluded, budget=budget, concurrency=concurrency
    )
    report = dict(
        previous=fingerprint(state),
        budget=budget,
        records=records,
        state=state,
        update=None,
        attempts=[],
    )
    for lessons in _batches(records):
        update = await stars.advance(
            store,
            pool,
            state,
            lessons,
            excluded=excluded,
            complete_paths=True,
            device=device,
            steps=steps,
            concurrency=concurrency,
        )
        report["attempts"].append(
            dict(
                lessons=lessons,
                result=fingerprint(update),
                stats=update["stats"],
                accepted=update["accepted"],
            )
        )
        if update["accepted"] or len(report["attempts"]) == max_fits:
            break
    if not report["attempts"]:
        complete = all(score(g) == 0 for row in records for g in row["original"])
        return dict(report, status="complete" if complete else "no_improvement")
    if update["accepted"]:
        before = sum(x["limit"] for x in state.get("saves", []))
        after = sum(x["limit"] for x in update["state"]["saves"])
        require(after < before, "No net progress from paired update")
    return dict(
        report,
        update=update,
        state=update["state"],
        status="accepted" if update["accepted"] else "rejected",
    )


async def train(
    store,
    pool,
    state,
    cards,
    actors,
    *,
    excluded,
    rounds,
    budgets=(4, 8),
    concurrency=4,
    steps=1024,
    device="cpu",
    checkpoint=None,
    max_fits=3,
):
    """Run bounded TRAIN rounds with deeper search after a stall.

    Checkpoints are written by the caller before starting the next round.
    A rejected fit does not commit its weights or proceed to a deeper
    search with the same incompatible labels. A training checkpoint is
    never a promotion decision.
    """
    require(type(rounds) is int and rounds > 0, "Invalid round count")
    require(
        budgets
        and all(type(b) is int and 1 <= b <= 16 for b in budgets)
        and all(x < y for x, y in zip(budgets[:-1], budgets[1:], strict=True)),
        "Expected increasing search budgets",
    )
    excluded = set(excluded)
    history = []
    accepted = 0
    for generation in range(rounds):
        for budget in budgets:
            result = await advance(
                store,
                pool,
                state,
                cards,
                actors,
                excluded=excluded,
                budget=budget,
                concurrency=concurrency,
                steps=steps,
                device=device,
                max_fits=max_fits,
            )
            status = result["status"]
            if checkpoint is not None:
                checkpoint(generation, budget, result)
            history.append(
                dict(
                    generation=generation, budget=budget, status=status, result=fingerprint(result)
                )
            )
            if status != "no_improvement":
                break
        if status != "accepted":
            return dict(state=state, accepted=accepted, history=history, stop=status)
        state = result["state"]
        accepted += 1
    return dict(state=state, accepted=accepted, history=history, stop="round_limit")
