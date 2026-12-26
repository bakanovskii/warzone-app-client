"""Screen each side of a joint update on TRAIN before spending a tournament.

An eligible side is only a candidate for independent evaluation. Keep its
original joint checkpoint intact, including the optimizer of the other side.
"""

import asyncio

from . import raid_paired_cycle, raid_paired_learner, raid_star_step
from .raid_flow.panels import score
from .raid_flow.store import fingerprint, require


def _result(rows, *, attacking):
    sign = 1 if attacking else -1
    complete = [r for r in rows if r["new"] >= 0]
    deltas = [sign * (r["new"] - r["old"]) for r in complete]
    gaps = len(rows) - len(complete)
    better = sum(d > 0 for d in deltas)
    worse = sum(d < 0 for d in deltas)
    return dict(
        eligible=bool(better and not worse and not gaps),
        better=better,
        worse=worse,
        unfinished=gaps,
        stars=sum(deltas),
        wins=sign * sum(int(r["old"] == 0) - int(r["new"] == 0) for r in complete),
        games=rows,
    )


async def screen(store, pool, parent, proposal, state, cards, actors, *, excluded, concurrency=4):
    """Replay the new attack against the frozen defender and vice versa."""
    excluded = set(excluded)
    pairs = raid_paired_cycle._paired_starts(store, state, cards, actors, excluded)
    team = proposal["team"]
    old = state["model"]
    feedback = store.json(proposal["feedback"])
    require(
        type(concurrency) is int
        and 1 <= concurrency <= 23
        and proposal["source"] == feedback["source"] == fingerprint(state)
        and proposal["parent"] == fingerprint(parent)
        and parent["team"] == actors[0] + old
        and len(team) == 5
        and team[-1] == old[-1]
        and feedback["actors"] == actors
        and feedback["allowed"] == sorted(pair[0]["card"]["family"] for pair in pairs),
        "Different training panel or stale student",
    )
    slots = asyncio.Semaphore(concurrency)

    async def game(e, attacking):
        weights = team[:2] + old if attacking else e["actor"] + team[2:]
        async with slots:
            g = await pool.run(dict(card=e["card"], mode="match"), weights)
        return dict(card=e["key"], actor=e["actor"], old=e["limit"], new=score(g), goal=g)

    protected = raid_star_step._starts(store, state, [], excluded)
    async with asyncio.TaskGroup() as group:
        attack = [group.create_task(game(pair[0], True)) for pair in pairs]
        defence = [group.create_task(game(e, False)) for e in protected]
    return dict(
        proposal=fingerprint(proposal),
        attack=_result([t.result() for t in attack], attacking=True),
        defence=_result([t.result() for t in defence], attacking=False),
        promoted=False,
    )


async def on_stall(
    store, pool, learner, parent, report, cards, actors, *, seed, excluded, concurrency=4
):
    """Checkpoint both stages so an interrupted review can resume without refitting."""
    excluded = sorted(set(excluded))
    key = fingerprint([parent, report, cards, actors, seed, excluded])
    prefix = f"paired/{key}"
    proposal = store.find(prefix + "/student")
    if proposal is None:
        proposal = await raid_paired_learner.propose(
            store,
            pool,
            learner,
            parent,
            report,
            cards,
            actors,
            seed=seed,
            excluded=excluded,
            concurrency=concurrency,
        )
        store.record(prefix + "/student", proposal)
    require(proposal["search"] == fingerprint(report), "Changed search record")
    result = store.find(prefix + "/screen")
    if result is None:
        result = await screen(
            store,
            pool,
            parent,
            proposal,
            report["state"],
            cards,
            actors,
            excluded=excluded,
            concurrency=concurrency,
        )
        store.record(prefix + "/screen", result)
    require(result["proposal"] == fingerprint(proposal), "Changed proposal")
    return proposal, result
