"""Rebuild a rehearsal set from completed planner phases and audit its transfer."""

import asyncio

from . import raid_coupling, raid_win_bank
from .raid_continuations import MAX_REPLY
from .raid_flow.decks import check_card, current_start, geometry
from .raid_flow.panels import score
from .raid_flow.store import fingerprint, require


def sources(store, index, registry):
    """Read fresh, unassisted wins. Never count replayed history as a new win."""
    plan = store.find(f"plans/{index}")
    start = 2 * (index - 1)
    require(plan and plan["version"] == start, "Missing or misnumbered planner phase")
    student = store.find(f"students/{start}")
    require(student and plan["parent"] == fingerprint(student), "Changed archive parent")
    # A fork can finish after the series stops. Require a later learner
    # checkpoint that actually consumed this phase, including odd final steps.
    following = store.find(f"students/{start + 1}")
    last = store.find(f"students/{start + 2}") or following
    require(
        following
        and following["parent"] == plan["parent"]
        and (last is following or last["parent"] == fingerprint(following))
        and last["feedback"] == fingerprint(plan),
        "Uncommitted planner phase",
    )
    games = store.json(plan["panel"])
    baseline = store.json(plan["baseline"])
    prior = store.json(plan["prior"])
    families = {g["card"]["family"] for g in games}
    require(
        len(families) == len(games)
        and families == set(plan["allowed"]) == baseline.keys()
        and prior.keys() <= families,
        "Inconsistent planner panel",
    )
    wins = []
    for game in games:
        card = game["card"]
        family = card["family"]
        require(
            card["split"] == "train"
            and registry.get(family) == [geometry(card["position"]), "train"],
            "Unregistered TRAIN start",
        )
        if family not in prior and score(baseline[family]) == 0:
            wins.append(
                dict(card=current_start(card), actor=game["actor"], source=fingerprint(game))
            )
    return wins


async def rebuild(store, pool, entries, model, *, excluded, concurrency=4):
    """Replay with the historical attacker and current defender before each fit.

    The caller supplies the union of held-out and demonstration families.
    Record rejections as well as wins. Save only menus from the current rules.
    """
    require(
        type(concurrency) is int and 1 <= concurrency <= 23 and len(model) == 3,
        "Invalid replay budget or model",
    )
    families = set(excluded)
    layouts = set()
    for entry in entries:
        card = entry["card"]
        check_card(card, "train", balance=5)
        family, layout = card["family"], geometry(card["position"])
        require(family not in families and layout not in layouts, "Repeated or excluded start")
        require(len(entry["actor"]) == 2, "Incomplete archival attacker")
        families.add(family)
        layouts.add(layout)
    limit = asyncio.Semaphore(concurrency)

    async def verify(entry):
        async with limit:
            card = entry["card"]
            team = entry["actor"] + model
            task = dict(mode="branch", card=card, steps=["plan_trace"] * MAX_REPLY, teacher=None)
            goal, frames = await pool.run(task, team)
            result = dict(
                source=entry["source"], family=card["family"], score=score(goal), path=None
            )
            if result["score"] == 0:
                path = raid_win_bank.unassisted(card, team, goal, frames)
                if path["items"]:
                    result["path"] = store.put_json(path)
            return result

    async with asyncio.TaskGroup() as group:
        tasks = [group.create_task(verify(t)) for t in entries]
    return dict(model=model, games=[t.result() for t in tasks])


def turnover(rows, old, new):
    """Count gains and losses on paired games, retaining unresolved assignments."""
    if not rows or old == new:
        raise ValueError("Expected paired scores")
    pairs = [(r[old], r[new]) for r in rows]
    require(
        all(type(v) is int and -1 <= v <= 3 for pair in pairs for v in pair),
        "Expected native scores",
    )
    complete = [(x, y) for x, y in pairs if x >= 0 and y >= 0]
    return dict(
        assigned=len(pairs),
        paired=len(complete),
        gains=sum(x > 0 == y for x, y in complete),
        losses=sum(x == 0 < y for x, y in complete),
        stars_saved=sum(x - y for x, y in complete),
        new_gaps=sum(x >= 0 > y for x, y in pairs),
        resolved=sum(x < 0 <= y for x, y in pairs),
    )


def transfer(maps, old, new, *, draws=15000):
    """Diagnostic only. Use both the unmodified parent and a no-bank control."""
    names = [old, new]
    totals = raid_coupling.common(maps, names)
    effects = raid_coupling.effect(maps, names, draws=draws)
    rows = [r for m in maps for r in m["rows"]]
    flips = turnover(rows, old, new)
    a, b = (totals["arms"][k] for k in names)
    require(
        flips["paired"] == totals["pairs"]
        and flips["gains"] - flips["losses"] == b["holds"] - a["holds"]
        and flips["stars_saved"] == a["conceded"] - b["conceded"],
        "Inconsistent matched scores",
    )
    return dict(
        totals=totals,
        effects=effects,
        turnover=flips,
        opponents=[turnover([m["rows"][j] for m in maps], old, new) for j in range(2)],
    )
