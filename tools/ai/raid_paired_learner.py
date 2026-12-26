"""Use a stalled paired planner search to train the four policy/value networks.

The learner gets independent search visits plus verified sibling comparisons.
The resulting weights are a proposal only. Replay the two sides separately
against the unchanged opponent before considering another generation.
"""

import asyncio

from . import raid_paired_cycle, raid_paired_feedback
from .raid_flow.native import LEAGUE
from .raid_flow.panels import score
from .raid_flow.store import fingerprint, require


async def propose(
    store, pool, learner, parent, report, cards, actors, *, seed, excluded, concurrency=4
):
    """Consume only a final, unchanged TRAIN state, never the pre-update targets."""
    state = report["state"]
    model = state["model"]
    excluded = set(excluded)
    require(
        report["status"] in ("no_improvement", "rejected")
        and report["previous"] == fingerprint(state)
        and type(seed) is int
        and type(concurrency) is int
        and 1 <= concurrency <= 23,
        "Expected a stalled search on the current weights",
    )
    starts = raid_paired_cycle._paired_starts(store, state, cards, actors, excluded)
    require(parent["team"] == actors[0] + model, "Learner and search snapshots differ")
    feedback = await raid_paired_feedback.extract(
        store, pool, state, report, cards, actors, excluded=excluded, concurrency=concurrency
    )
    slots = asyncio.Semaphore(concurrency)
    controller = fingerprint([LEAGUE, *model])

    async def observe(e, side, original):
        task = dict(card=e["card"], mode="defence" if side else "joint", seed=seed, deep=not side)
        async with slots:
            g = await pool.run(task, e["actor"] + model)
        require(
            g["split"] == "train"
            and g["family"] == e["card"]["family"]
            and g["attack"] == fingerprint(e["actor"])
            and g["model"] == controller
            and g["digest"] == original["digest"]
            and score(g) == e["limit"],
            "Teacher game changed the deployment, snapshot or result",
        )
        return g

    async with asyncio.TaskGroup() as group:
        jobs = [
            [
                group.create_task(observe(e, side, row["original"][side]))
                for side, e in enumerate(pair)
            ]
            for pair, row in zip(starts, report["records"], strict=True)
        ]
    # Each slice has unique families. Reuse primary attack samples while
    # the defence targets alternate between opponents.
    batches = [[], []]
    samples = []
    for pair in jobs:
        games = [job.result() for job in pair]
        samples.append([store.put_json(g) for g in games])
        for batch, game in zip(batches, games, strict=True):
            batch.append(
                dict(attack=games[0], defence=game, attack_value=model[1], defence_value=model[1])
            )
    team, adam, updates = await asyncio.to_thread(
        learner, parent, batches * 2, feedback["signals"], set(feedback["allowed"])
    )
    require(len(team) == 5 and team[4] == model[2], "Head update replaced the planner")
    return dict(
        source=fingerprint(state),
        search=fingerprint(report),
        parent=fingerprint(parent),
        seed=seed,
        samples=samples,
        feedback=store.put_json(feedback),
        team=team,
        adam=adam,
        updates=updates,
        offset=parent["offset"],
        version=parent["version"] + 1,
        promoted=False,
    )
