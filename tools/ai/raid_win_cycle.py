"""One repeatable TRAIN update of the compact defence planner.

State contains three defence weight keys and a bank of (card key, actor)
starts. A lesson supplies a card key, the original five-weight team, a
one-based reply and an offered action. The pool caches native replays by
worker identity, task and weights. Only the caller persists the next state.
"""

import asyncio
import json

from . import raid_win_bank, raid_win_replay, raid_win_sequence
from .raid_continuations import MAX_REPLY
from .raid_flow.decks import check_card, geometry
from .raid_flow.store import encode, fingerprint, require


async def _lesson(pool, card, lesson, model, planner):
    team, reply, action = lesson["team"], lesson["reply"], lesson["action"]
    task = dict(mode="branch", card=card, steps=["plan_trace"] * MAX_REPLY, teacher=None)
    free = await pool.run(task, team)
    require(reply <= len(free[1]), "Unreachable intervention")
    frame = free[1][reply - 1]
    actions = [o["action"] for o in (frame.get("plan") or {}).get("offers", [])]
    require(action != frame["stock"] and actions.count(action) == 1, "Unverified alternative")
    steps = list(task["steps"])
    steps[reply - 1] = dict(offer=dict(stock=frame["stock"], action=action))
    win = await pool.run(dict(task, steps=steps), team)
    route = raid_win_sequence.capture(card, team, free, win, reply - 1)
    return await raid_win_sequence.replay(pool, card, team[:2] + model, planner, route)


async def advance(
    store,
    pool,
    state,
    lessons,
    *,
    excluded,
    device="cpu",
    steps=1024,
    concurrency=4,
    reuse_wins=True,
):
    """Refresh old wins, fit, then admit only a proposal winning every required start.

    Pass held-out family and geometry keys in excluded. No tournament data or
    old menu predictions enter the optimizer. Admission here is for the next
    TRAIN step only. A separate evaluation is needed before promotion.
    By default a newly solved start protects the student's own route.
    Set reuse_wins=False only to measure forced imitation as a control.
    """
    model, bank = state["model"], state["bank"]
    require(not state.get("saves"), "Use raid_star_step.advance to retain partial saves")
    require(
        len(model) == 3 and lessons and type(steps) is int and 1 <= steps <= 1024,
        "Invalid planner update",
    )
    require(type(concurrency) is int and 1 <= concurrency <= 23, "Invalid concurrency")
    planner = json.loads(store.get(model[-1]))
    require(fingerprint(planner) == model[-1], "Expected canonical planner weights")
    additions = []
    for lesson in lessons:
        team = lesson["team"]
        require(
            len(team) == 5
            and team[2:4] == model[:2]
            and type(lesson["reply"]) is int
            and 1 <= lesson["reply"] < MAX_REPLY,
            "Invalid lesson source",
        )
        additions.append(dict(card=lesson["card"], actor=team[:2]))
    entries = []
    seen = set(excluded)
    for start in [*bank, *additions]:
        card = store.json(start["card"])
        check_card(card, "train", balance=5)
        keys = {card["family"], geometry(card["position"])}
        require(
            len(start["actor"]) == 2 and not seen.intersection(keys),
            "Repeated, excluded or invalid training start",
        )
        seen.update(keys)
        entries.append(dict(card=card, actor=start["actor"], source=fingerprint(start)))

    async def verify(starts, weights):
        out = await raid_win_replay.rebuild(
            store, pool, starts, weights, excluded=(), concurrency=concurrency
        )
        return out["games"]

    require(type(reuse_wins) is bool, "Invalid replay setting")
    current = await verify(entries if reuse_wins else entries[: len(bank)], model)
    old = current[: len(bank)]
    require(all(g["path"] for g in old), "Previous bank no longer holds")
    solved = {g["family"]: g["path"] for g in current[len(bank) :] if g["score"] == 0}
    require(all(solved.values()), "Missing decisions in a new free win")
    limit = asyncio.Semaphore(concurrency)

    async def prepare(entry, lesson):
        async with limit:
            return await _lesson(pool, entry["card"], lesson, model, planner)

    async with asyncio.TaskGroup() as group:
        tasks = [
            group.create_task(prepare(entry, lesson))
            for entry, lesson in zip(entries[len(bank) :], lessons, strict=True)
            if entry["card"]["family"] not in solved
        ]
    examples = [t.result() for t in tasks]
    candidate = model
    protected = [g["path"] for g in old] + list(solved.values())
    stats = dict(
        changed=False, reason="same_path" if examples else "already_won", steps=0, corrections=0
    )
    if any(t["fix"] for g in examples for t in g["items"]):
        child, stats = await asyncio.to_thread(
            raid_win_bank.fit,
            planner,
            model,
            examples,
            [store.json(k) for k in protected],
            device=device,
            steps=steps,
        )
        candidate = model[:2] + [store.put(encode(child))]
    trial = current if reuse_wins and candidate == model else await verify(entries, candidate)
    accepted = all(g["path"] for g in trial)
    updated = dict(model=candidate, bank=[*bank, *additions]) if accepted else state
    return dict(
        previous=fingerprint(state),
        lessons=fingerprint(lessons),
        reused=list(solved),
        protected=protected,
        targets=[store.put_json(x) for x in examples],
        stats=stats,
        candidate=candidate,
        trials=trial,
        accepted=accepted,
        state=updated,
    )
