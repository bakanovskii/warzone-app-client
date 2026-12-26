"""Bounded generation of TRAIN attack trajectories for a frozen actor snapshot."""

import asyncio

from .native import LEAGUE
from .store import FILES, fingerprint, require


async def collect(
    pool,
    starts,
    *,
    allowed,
    seed,
    batch_size,
    consume,
    dense=True,
    dense_teacher=False,
    prior_plies=None,
    order_by_size=False,
):
    """Feed ordered batches while actors play the next batch on the same weights.

    Each start pairs a card with its own immutable team, so a league may schedule
    different defenders. Callers explicitly start another window to change actors.
    Use a previous TRAIN length or the initial troop count to prioritize work
    within the two batches in flight. Neither hint changes the task or the
    order of examples consumed by the learner.

    With dense_teacher, keep value examples from the ordinary game. Train
    policy only on the subset reanalysed at the larger simulation budget.
    """
    require(
        type(batch_size) is int
        and 1 <= batch_size <= 64
        and type(seed) is int
        and type(dense) is bool
        and type(dense_teacher) is bool
        and (not dense_teacher or dense)
        and type(order_by_size) is bool
        and not (order_by_size and prior_plies is not None),
        "Invalid attack collection window",
    )
    starts = [(card, tuple(team)) for card, team in starts]
    seen = set()
    for card, team in starts:
        family = card["family"]
        require(
            card["split"] == "train" and family in allowed and family not in seen,
            "Expected distinct allowed TRAIN families",
        )
        require(
            len(team) == len(FILES) and team[:2] == starts[0][1][:2],
            "Mixed attack snapshots",
        )
        seen.add(family)
    require(starts, "Empty attack window")

    ordered = order_by_size or prior_plies is not None
    if prior_plies is not None:
        require(
            isinstance(prior_plies, dict)
            and set(prior_plies) == seen
            and all(type(n) is int and n >= 0 for n in prior_plies.values()),
            "Expected one previous TRAIN game length per start",
        )

    async def play(card, team):
        task = dict(mode="attack", card=card, seed=seed)
        if dense:
            task["dense_attack"] = True
        if dense_teacher:
            task["dense_teacher"] = True
        if ordered:
            game = await pool.run(task, list(team), prefer_fast=True)
        else:
            game = await pool.run(task, list(team))
        require(
            game["family"] == card["family"]
            and game["split"] == "train"
            and game["attack"] == fingerprint(team[:2])
            and game["model"] == fingerprint([LEAGUE, *team[2:]]),
            "Wrong attack trajectory",
        )
        if dense_teacher:
            from .reanalysis import DEEP_BUDGET

            audit = game.get("attack_teacher", {})
            roots = game["roots"]
            require(
                audit.get("budget") == DEEP_BUDGET
                and len(roots) == audit.get("verified")
                and [r["ply"] for r in roots] == [d["ply"] for d in audit["decisions"]]
                and all(r.get("teacher_budget") == DEEP_BUDGET for r in roots),
                "Missing dense attack teacher",
            )
        return game

    def cost(i):
        card, _ = starts[i]
        # Longer games pay for more searches, each scanning the board.
        units = card["position"]["units"]
        length = (
            sum(unit["kind"] == "unit" for unit in units)
            if order_by_size
            else prior_plies[card["family"]]
        )
        return length * len(units)

    async with asyncio.TaskGroup() as group:
        pending = {}
        queued = 0
        for offset in range(0, len(starts), batch_size):
            end = min(offset + 2 * batch_size, len(starts))
            indices = range(queued, end)
            if ordered:
                indices = sorted(indices, key=cost, reverse=True)
            for i in indices:
                pending[i] = group.create_task(play(*starts[i]))
            queued = end
            batch = range(offset, min(offset + batch_size, len(starts)))
            games = [await pending.pop(i) for i in batch]
            await consume(offset, games)
