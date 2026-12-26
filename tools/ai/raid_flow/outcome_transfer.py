"""Revisit verified TRAIN decisions in free games with the original opponents."""

import asyncio

from . import panels
from .store import fingerprint, require
from .update_review import checked_game, checked_menu

DELAYS = (0, 2, 8)


def summarize(rows, column):
    """Keep missed rescues, lost wins and unresolved games visible separately."""
    data = [(r["stock"], r["teacher"], r["results"][column]) for r in rows]
    return dict(
        count=len(data),
        missing=sum(s < 0 for _, _, s in data),
        rescues=sum(b > 0 and t == 0 for b, t, _ in data),
        rescued=sum(b > 0 and t == s == 0 for b, t, s in data),
        holds=sum(b == 0 for b, _, _ in data),
        retained=sum(b == s == 0 for b, _, s in data),
        gained=sum(b > 0 and s == 0 for b, _, s in data),
        improved=sum(0 <= s < b for b, _, s in data),
        damaged=sum(s > b for b, _, s in data),
        stars_saved=sum(b - s for b, _, s in data if s >= 0),
    )


async def replay(store, pool, parent, records, train, defences):
    """Use the same cohort for every defence. A win can follow a different line."""
    require(defences and all(len(d) == 3 for d in defences), "Invalid review defence")
    cases = []
    for rec in records:
        proof = store.json(rec["outcome_test"])
        if proof["status"] != "verified":
            continue
        card, actor, game = checked_game(store, parent, rec, train)
        if "menu" in proof:
            scores = checked_menu(proof, rec, game)["scores"]
            # A different move can tie the original win. It is not a new rescue.
            b, t = scores[0], min(scores[1:])
        else:
            b, t = proof["stock_stars"], proof["teacher_stars"]
        require(
            rec["card"] == proof["card"]
            and rec["row"] == proof["row"]
            and b == panels.score(game)
            and type(t) is int
            and 0 <= t <= 3
            and b >= 0
            and (b != t or "menu" in proof),
            "Invalid transfer source",
        )
        cases.append((rec["outcome_test"], card, actor, b, t))

    async def play(key, card, actor, b, t):
        games = await asyncio.gather(
            *(pool.run(dict(mode="match", card=card), actor + d) for d in defences)
        )
        return dict(proof=key, stock=b, teacher=t, results=list(map(panels.score, games)))

    rows = await asyncio.gather(*(play(*case) for case in cases))
    return dict(
        defences=defences,
        rows=rows,
        summary=[summarize(rows, i) for i in range(len(defences))],
    )


async def after_fit(store, pool, student, train):
    """Read only committed ancestors and the current proposal after its planner decision."""
    step = student["version"]
    history = [student]
    audit = {}
    cohorts = []
    mode = student["updates"]["outcomes"].get("mode", "off")
    for delay in DELAYS:
        i = step - delay
        if i < 1:
            break
        while len(history) <= delay + 1:
            prev = store.find(f"students/{step - len(history)}")
            require(prev and fingerprint(prev) == history[-1]["parent"], "Broken transfer history")
            history.append(prev)
        source, parent = history[delay : delay + 2]
        block = store.find(f"samples/{i}")
        require(
            block["snapshot"] == source["parent"]
            and block.get("defence_menus", "off") == mode
            and (mode in ("audit", "train") or block.get("verify_defence") is True)
            and fingerprint(block["records"]) == source["samples"],
            "Changed transfer cohort",
        )
        cohorts.append((delay, source, parent, block["records"]))

    # Every cohort uses the same frozen proposal. Delayed comparisons read
    # their own committed +0 evidence, so they can share one worker queue.
    async with asyncio.TaskGroup() as group:
        jobs = [
            group.create_task(replay(store, pool, parent, records, train, [student["team"][2:]]))
            for _, _, parent, records in cohorts
        ]
    for (delay, source, _, _), job in zip(cohorts, jobs, strict=True):
        i = step - delay
        result = job.result()
        require(
            len(result["rows"]) == source["updates"]["outcomes"].get("verified", 0),
            "Incomplete transfer cohort",
        )
        entry = dict(step=i, evidence=store.put_json(result), **result["summary"][0])
        if delay and mode != "off":
            initial = store.json(source["outcome_transfer"]["0"]["evidence"])
            require(
                initial["defences"] == [source["team"][2:]]
                and [r["proof"] for r in initial["rows"]] == [r["proof"] for r in result["rows"]],
                "Changed delayed defence menu results",
            )
            changes = [
                (r["stock"], a["results"][0], r["results"][0])
                for a, r in zip(initial["rows"], result["rows"], strict=True)
            ]
            entry.update(
                retained_gains=sum(b > 0 and a == s == 0 for b, a, s in changes),
                lost_gains=sum(b > 0 and a == 0 and s > 0 for b, a, s in changes),
                unresolved_gains=sum(b > 0 and a == 0 and s < 0 for b, a, s in changes),
                delayed_gains=sum(b > 0 and a > 0 and s == 0 for b, a, s in changes),
            )
        audit[str(delay)] = entry
    return audit
