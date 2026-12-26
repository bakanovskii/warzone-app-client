"""Rebuild policy and value comparisons from paired TRAIN search evidence."""

import asyncio
from array import array
from collections import Counter

from . import raid_continuations, raid_experience, raid_paired_cycle, raid_star_step
from .raid_flow.forks import _decision
from .raid_flow.panels import score
from .raid_flow.store import fingerprint, require


def _consistent(rows, allowed):
    """Do not teach opposite rankings to a head that sees identical inputs."""
    raid_experience.verified_targets(rows, allowed)
    signs = set()
    keys = []
    for r in rows:
        pairs = []
        for role in ("policy", "value"):
            if r[role + "_better"] is None:
                continue
            a, b = (tuple(array("f", r[role + suffix])) for suffix in ("_better", "_worse"))
            if a != b:
                pairs.append((role, a, b))
        keys.append(pairs)
        signs.update(pairs)
    kept = []
    skipped = Counter()
    for r, pairs in zip(rows, keys, strict=True):
        if not pairs:
            skipped["no_distinct_inputs"] += 1
        elif any((role, b, a) in signs for role, a, b in pairs):
            skipped["opposed"] += 1
        else:
            kept.append(r)
    return kept, dict(skipped)


async def extract(store, pool, state, report, cards, actors, *, excluded, concurrency=4):
    """Bind the head targets to the exact planner and attackers that played.

    Unlike planner corrections, these comparisons also include failed moves.
    A neutral companion has no ranking label. Only real terminal differences
    with a single changed command can train the heads.
    """
    require(
        type(concurrency) is int
        and 1 <= concurrency <= 23
        and report["previous"] == fingerprint(state),
        "Stale feedback or invalid concurrency",
    )
    starts = raid_paired_cycle._paired_starts(store, state, cards, actors, excluded)
    records = report["records"]
    require([r["card"] for r in records] == list(cards), "Mismatched paired records")
    gate = asyncio.Semaphore(concurrency)

    async def play(e, steps):
        task = dict(card=e["card"], mode="branch", steps=steps, teacher=None)
        async with gate:
            return await pool.run(task, e["actor"] + state["model"])

    async def collect(e, r, side):
        path = ["plan_trace"] * raid_continuations.MAX_REPLY
        base, before = await play(e, path)
        require(base == r["original"][side] and score(base) == e["limit"], "Changed source")
        raid_star_step._moves(before)
        result = []
        seen = set()
        for t in r["trials"]:
            require(type(t["side"]) is int and t["side"] in (0, 1), "Unknown actor")
            if t["side"] != side:
                continue
            key = fingerprint([t["reply"], t["action"]])
            require(key not in seen, "Repeated paired probe")
            seen.add(key)
            require(type(t["reply"]) is int and 1 <= t["reply"] <= len(before), "Bad pivot")
            i = t["reply"] - 1
            branch = path.copy()
            branch[i] = dict(offer=dict(stock=before[i]["stock"], action=t["action"]))
            goal, after = await play(e, branch)
            source, changed = _decision(before, after, i)
            require(goal == t["goal"] and changed["played"] == t["action"], "Changed branch")
            raid_star_step._moves(after, pivot=i, source=source)
            label = raid_continuations._label(e["card"]["family"], source, changed, base, goal)
            if label:
                result.append(raid_continuations.training_pair(dict(label, source="direct")))
        return result

    async with asyncio.TaskGroup() as group:
        tasks = [
            group.create_task(collect(e, r, side))
            for pair, r in zip(starts, records, strict=True)
            for side, e in enumerate(pair)
        ]
    allowed = {pair[0]["card"]["family"] for pair in starts}
    rows = [r for t in tasks for r in t.result()]
    signals, skipped = _consistent(rows, allowed)
    return dict(
        source=report["previous"],
        evidence=fingerprint(records),
        actors=actors,
        allowed=sorted(allowed),
        comparisons=len(rows),
        skipped=skipped,
        signals=signals,
    )
