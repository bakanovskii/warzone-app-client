"""Spend the existing planner retry slots on exact TRAIN regressions."""

import asyncio

from . import sampling
from .store import fingerprint, require

SLOTS = 4


def identity(entry):
    """Labels and line metadata do not identify the opponent that played a card."""
    return fingerprint([entry["card"], entry["actor"]])


def select(store, source, train, previous, active, old, queued):
    """Prioritise losses missed by neural replay. Leave room for ordinary reviews.

    A scheduled probe still owns its family. A historical line which isn't due
    may coexist with a new search, but must not be queued twice. Never feed an
    old winning answer to the new student.
    """
    memory = store.json(source["memory"])
    cards = {r["family"]: r["card"] for r in memory}
    safety = source["safety"]
    pending = safety["retry"] + safety.get("deferred", [])
    require(
        len(set(pending)) == len(pending) and set(pending) <= set(safety["wins"]),
        "Invalid protected replay queue",
    )
    busy = {item["card"]["family"] for item in active + old}
    scheduled = {store.json(k)["card"]["family"] for k in queued}
    # Avoid spending a scarce fork on the same pair already selected for
    # rollout, unless every remaining loss is already covered.
    refreshed = sampling.long_refresh(
        store, memory, source, source["version"] + 1, min(len(active), sampling.REANALYSIS_LIMIT)
    )
    covered = {fingerprint([store.json(r["card"]), actor]) for r, actor, _ in refreshed if actor}
    if source["version"]:
        block = store.find(f"samples/{source['version']}")
        require(
            block and fingerprint(block["records"]) == source["samples"],
            "Unbound previous replay batch",
        )
        for row in block["records"]:
            if row["refresh"] and row.get("defence_actor"):
                covered.add(fingerprint([store.json(row["card"]), row["defence_actor"]]))

    verified_weights = set()

    def read(key):
        entry = store.json(key)
        card, actor = entry["card"], entry["actor"]
        family = card["family"]
        require(
            family in train
            and family in cards
            and card["split"] == "train"
            and store.json(cards[family]) == card
            and isinstance(actor, list)
            and len(actor) == 2,
            "Unbound replay challenge",
        )
        for ref in actor:
            if ref not in verified_weights:
                store.get(ref)
                verified_weights.add(ref)
        return family, dict(card=card, actor=actor)

    recent = {f: i for i, phase in enumerate(previous) for f in phase.get("reviewed", [])}
    protected = {}
    for key in pending:
        f, entry = read(key)
        require(f not in protected, "Duplicate protected family")
        protected[f] = entry
    reviews = [(k, *read(k)) for k in source.get("win_review", [])]
    require(len({f for _, f, _ in reviews}) == len(reviews), "Duplicate pending review")
    # Keep one ordinary job if possible. Ties follow the guard's deferred-first
    # queue. Last review breaks ties so repeated losses cannot monopolise it.
    other = [(f, e) for _, f, e in reviews if f not in busy | scheduled | protected.keys()]
    losses = sorted(
        ((f, e) for f, e in protected.items() if f not in busy),
        key=lambda row: (identity(row[1]) in covered, recent.get(row[0], -1)),
    )
    picked = dict(losses[: SLOTS - int(bool(other))])
    picked.update(other[: SLOTS - len(picked)])
    # A different attacker on the same family never discharges a queued case.
    waiting = [k for k, f, e in reviews if picked.get(f) != e]
    report = dict(
        due=len(protected),
        selected=[identity(e) for f, e in picked.items() if f in protected],
        in_rollout=sum(identity(e) in covered for e in protected.values()),
        shared=sum(identity(e) in covered for f, e in picked.items() if f in protected),
        busy=len(busy & protected.keys()),
        archived=sorted(scheduled & picked.keys()),
    )
    return list(picked.values()), waiting, report


def _free(frames, pivot=None):
    require(
        all(
            f["reply"] == i + 1
            and "teacher_index" not in f
            and (i == pivot or (f["played"] == f["stock"] and "line_offered" not in f))
            for i, f in enumerate(frames)
        ),
        "Scripted guard replay",
    )


def _prefix(frames, index):
    return fingerprint(
        [[f[k] for k in ("attack", "played", "after", "line_course")] for f in frames[:index]]
    )


def execution(label, game, frames):
    """Distinguish a missing position, an omitted offer and a failed continuation."""
    from .. import raid_continuations as lines

    _free(frames)
    row = dict(stars=lines._stars(game), decision="different_prefix")
    i, review = label["reply"] - 1, label["review"]
    if i >= len(frames) or _prefix(frames, i) != review["prefix"]:
        return row
    pivot = frames[i]
    if pivot["attack"] != review["attack"]:
        return row
    if (
        "observation" in review
        and fingerprint([pivot["legal"], pivot["inputs"]]) != review["observation"]
    ):
        return dict(row, decision="different_observation")
    action = review["alternative"]
    if pivot["played"] == action:
        row["decision"] = "played"
        if "after" in review:
            # The same command can leave the same board but commit a different
            # course. Keep the stricter continuation metric for older reports.
            row["same_after"] = pivot["after"] == review["after"]
            row["same_course"] = pivot["line_course"] == review["course"]
            row["same_followup"] = row["same_after"] and row["same_course"]
            if row["same_followup"] and row["stars"] is not None:
                row["lost_later"] = row["stars"] > 0
        return row
    offers = (pivot.get("plan") or {}).get("offers", [])
    hits = [o for o in offers if o["action"] == action]
    if not hits:
        return dict(row, decision="absent")
    require(len(hits) == 1, "Ambiguous capture alternative")
    # Keep the native planner's first-on-tie ordering.
    rank = 1 + sorted(offers, key=lambda o: -o["logit"]).index(hits[0])
    return dict(row, decision="outscored", planner_rank=rank)


def pending_audits(store, checkpoint, train):
    """Absolute learner ages survive a series boundary. No audit becomes a target."""
    from .. import raid_continuations as lines

    age = checkpoint["offset"] + checkpoint["version"]
    seen = set()
    for item in checkpoint.get("execution_queue", []):
        key = (item["born"], item["pair"])
        entry = store.json(item["entry"])
        card = entry["card"]
        label = store.json(item["label"])
        require(
            type(item["born"]) is int
            and 0 <= age - item["born"] < 8
            and key not in seen
            and item["pair"] == identity(entry)
            and len(entry["actor"]) == 2
            and card["split"] == label["split"] == "train"
            and card["family"] == label["family"]
            and card["family"] in train
            and label["verified"]
            and label["prefer_forced"]
            and label["better_stars"] == 0
            and 1 <= label["reply"] <= lines.MAX_REPLY
            and label["review"]["ordinary"] != label["review"]["alternative"],
            "Unbound delayed execution audit",
        )
        seen.add(key)
        yield item, entry, label


async def follow_up(store, pool, parent, student, train):
    """Replay the same opponents after two and eight updates without prompting either copy."""
    from .. import raid_continuations as lines

    now = student["offset"] + student["version"]
    require(
        student["parent"] == fingerprint(parent)
        and now == parent["offset"] + parent["version"] + 1,
        "Wrong execution audit age",
    )
    waiting, due = [], []
    for item, entry, label in pending_audits(store, parent, train):
        delta = now - item["born"]
        if delta < 8:
            waiting.append(item)
        if delta in (2, 8):
            due.append((item, entry, label, delta))

    # Keep at most four full traces in flight. One delayed audit cannot
    # change the choice or order of games in the learner's training batch.
    limit = asyncio.Semaphore(SLOTS)

    async def observe(item, entry, label, delta, role, defence):
        task = dict(
            mode="branch",
            card=entry["card"],
            steps=["plan_trace"] * lines.MAX_REPLY,
            teacher=None,
            full_trace=True,
        )
        async with limit:
            game, frames = await pool.run(task, entry["actor"] + defence)
            return dict(
                **item,
                delay=delta,
                role=role,
                defence=fingerprint(defence),
                **execution(label, game, frames),
            )

    tasks = [
        asyncio.create_task(observe(*probe, role, defence))
        for probe in due
        for role, defence in (
            ("student", student["team"][2:]),
            ("playing", student["safety"]["defence"]),
        )
    ]
    try:
        observations = await asyncio.gather(*tasks)
    finally:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
    for row in student["guard_execution"]:
        waiting.append(
            dict(born=now, **{k: row[k] for k in ("pair", "entry", "label", "included", "queued")})
        )
    if waiting:
        student["execution_queue"] = waiting
    if observations:
        student["execution_retention"] = observations


async def after_update(store, pool, parent, student, train):
    """Audit the old rescue on the updated controller. Never feed these outcomes back."""
    from .. import raid_continuations as lines
    from . import forks

    require(student["parent"] == fingerprint(parent), "Wrong capture parent")
    if not parent.get("guard_check"):
        return []
    guard = store.json(parent["guard_check"])
    require(guard["core"] == parent["team"][2:], "Changed capture defence")
    if "guard_replay" not in guard and parent.get("version") == 0:
        # A predecessor with zero rescue budget has holds but no proofs.
        return []
    entries = {identity(e): e for e in store.json(guard["panel"])}
    targets = store.json(student["comparisons"]) if student.get("comparisons") else []
    rows = []
    for proof in guard["guard_replay"]["checks"]:
        if proof["status"] != "verified":
            continue
        entry = entries[proof["pair"]]
        card, actor = entry["card"], entry["actor"]
        z = store.json(proof["label"])
        require(
            card["split"] == z["split"] == "train"
            and card["family"] == z["family"]
            and card["family"] in train
            and len(actor) == 2
            and proof["student"] == fingerprint(guard["core"])
            and z["reply"] == proof["reply"]
            and 1 <= z["reply"] <= lines.MAX_REPLY
            and z["stock_digest"] == proof["stock"]
            and z["branch_digest"] == proof["alternative"]
            and z["verified"]
            and z["prefer_forced"]
            and z["better_stars"] == 0,
            "Unbound capture evidence",
        )
        included = lines.training_pair(z) in targets
        require(not proof["queued"] or included, "Missing rescue in learner update")
        team = actor + student["team"][2:]
        task = dict(
            mode="branch",
            card=card,
            steps=["plan_trace"] * lines.MAX_REPLY,
            teacher=None,
            full_trace=True,
        )
        game, frames = await pool.run(task, team)
        row = dict(
            pair=proof["pair"],
            label=proof["label"],
            entry=store.put_json(dict(card=card, actor=actor)),
            queued=proof["queued"],
            included=included,
            **execution(z, game, frames),
        )
        rows.append(row)
        if row["decision"] != "outscored":
            continue
        i = z["reply"] - 1
        pivot, action = frames[i], z["review"]["alternative"]
        # A previously winning action can now turn a free win into a loss.
        steps = task["steps"].copy()
        steps[i] = dict(offer=dict(stock=pivot["stock"], action=action))
        forced, path = await pool.run(dict(task, steps=steps), team)
        _free(path, i)
        a, b = forks._decision(frames, path, i)
        require(
            b.get("line_offered") is True
            and b["played"] == action
            and a["inputs"] == b["inputs"]
            and a["legal"] == b["legal"],
            "Changed capture intervention",
        )
        lines.check_course(a, b)
        row["forced_stars"] = lines._stars(forced)
    return rows


async def reprove(pool, entry, incumbent, defence, search, *, expected=None):
    """Use one previous command as a proposal. Judge it on the current controller only."""
    from .. import raid_continuations as lines
    from . import forks, path_policy

    card, actor = entry["card"], entry["actor"]
    require(
        card["split"] == "train" and len(actor) == 2 and len(incumbent) == len(defence) == 3,
        "Invalid guard replay",
    )
    info = dict(
        pair=identity(entry), reference=fingerprint(incumbent), student=fingerprint(defence)
    )
    if (
        lines._stars(search["stock"]) not in (1, 2, 3)
        or search["line"]
        or any(r["parent"] == 0 and r["better_stars"] == 0 for r in search["labels"])
    ):
        return search, dict(info, status="not_needed")
    task = dict(
        mode="branch",
        card=card,
        steps=["plan_trace"] * lines.MAX_REPLY,
        teacher=None,
        full_trace=True,
    )
    reference, old = await pool.run(task, actor + incumbent)
    before, free = await pool.run(task, actor + defence)
    require(
        lines._stars(reference) == 0
        and (expected is None or reference == expected)
        and before == search["stock"],
        "Guard replay changed a baseline",
    )
    _free(old)
    _free(free)
    for i, (ref, pivot) in enumerate(zip(old, free, strict=False)):
        require(
            ref["reply"] == pivot["reply"] == i + 1
            and ref["attack"] == pivot["attack"]
            and ref["legal"] == pivot["legal"],
            "Different guard replay state",
        )
        if ref["played"] != pivot["played"]:
            break
        require(ref["after"] == pivot["after"], "Guard replay state drift")
    else:
        return search, dict(info, status="no_split")
    if i >= lines.MAX_REPLY:
        return search, dict(info, status="outside_horizon")
    action = ref["played"]
    info.update(reply=i + 1, stock=before["digest"], historical=reference["digest"])
    offers = (pivot.get("plan") or {}).get("offers", [])
    matches = [j for j, o in enumerate(offers) if o["action"] == action]
    if not matches:
        return search, dict(info, status="absent")
    require(len(matches) == 1, "Ambiguous guard replay command")
    # The current student's course and features are authoritative. In particular
    # a previous 105-wide policy must never label the current 113-wide input.
    step = dict(offer=dict(stock=pivot["stock"], action=action))
    steps = task["steps"].copy()
    steps[i] = step
    after, path = await pool.run(dict(task, steps=steps), actor + defence)
    _free(path, i)
    a, b = forks._decision(free, path, i)
    require(
        b.get("line_offered") is True
        and b["played"] == action
        and b["after"] == ref["after"]
        and a["inputs"] == b["inputs"]
        and a["legal"] == b["legal"],
        "Unbound guard replay intervention",
    )
    lines.check_course(a, b)
    if b["policy_inputs"] != path_policy.menu(a)[matches[0]]:
        from .menu_search import _rounding

        _rounding(b["policy_inputs"], path_policy.menu(a)[matches[0]])
        return search, dict(info, status="rounding")
    info.update(actual=lines._stars(after), alternative=after["digest"])
    if info["actual"] is None:
        return search, dict(info, status="unfinished", stop=after["stop"])
    if info["actual"] != 0:
        return search, dict(info, status="did_not_hold")
    evidence = lines.extract(
        card["family"],
        [
            dict(result=before, path=free, usable=True, steps=[]),
            dict(result=after, path=path, usable=True, parent=0, i=i, steps=["stock"] * i + [step]),
        ],
        1,
    )
    if not evidence["labels"]:
        return search, dict(info, status="untrainable")
    [label] = evidence["labels"]
    route = forks.verified_route(card["family"], free, evidence)
    require(
        label["prefer_forced"] and label["better_stars"] == 0 and label["parent"] == 0,
        "Invalid guard replay target",
    )
    # This evidence lives outside the original fork tree. Preserve the cached
    # fork as-is, including the search diagnostics and its original stock.
    label.pop("node")
    label["review"] = dict(
        attack=a["attack"],
        ordinary=a["played"],
        alternative=action,
        prefix=_prefix(free, i),
        observation=fingerprint([a["legal"], a["inputs"]]),
        after=b["after"],
        course=b["line_course"],
    )
    return dict(
        search, line=evidence["line"], labels=search["labels"] + [label], route=route
    ), dict(info, status="verified")
