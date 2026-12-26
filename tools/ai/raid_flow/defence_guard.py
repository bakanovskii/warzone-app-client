"""Keep a tested defence separate from the trainable heads and Adam."""

import asyncio
import json

from .. import raid_continuations as lines
from . import forks, guard_replay, path_residual
from .store import encode, fingerprint, require

RECENT = 12
RETRY = 8
LIMITS = 8
ANCHORS = 16


def anchor_window(safety, index):
    """Return one circular batch and the position just beyond its last win."""
    wins = safety.get("wins", [])
    cursor = safety.get("anchor_cursor", 0)
    require(type(cursor) is int and 0 <= cursor < max(1, len(wins)), "Invalid anchor cursor")
    if not wins:
        return [], 0
    if "anchor_cursor" not in safety:
        cursor = ((index - 1) * ANCHORS) % len(wins)
    take = min(ANCHORS, len(wins))
    start = cursor
    end = start + take
    return [wins[i % len(wins)] for i in range(start, end)], (end - 1) % len(wins) + 1


def state(defence):
    return dict(defence=list(defence), wins=[], retry=[], residual=None)


def validate(store, safety, memory):
    """Bind each remembered win to its original attacker and training card."""
    require(len(safety["defence"]) == 3, "Incomplete playing defence")
    if "anchor_cursor" in safety:
        anchor_window(safety, 1)
    for key in safety["defence"]:
        store.get(key)
    if safety["residual"]:
        store.get(safety["residual"])
    cards = {r["family"]: r["card"] for r in memory}
    pending = safety["retry"] + safety.get("deferred", [])
    require(
        len(set(pending)) == len(pending) and set(pending) <= set(safety["wins"]),
        "Unknown or duplicate regression",
    )
    families = set()
    limits = safety.get("limits", [])
    require(len(limits) <= LIMITS, "Too many star limits")
    for key in safety["wins"] + limits:
        e = store.json(key)
        c = e["card"]
        f = c["family"]
        require(
            c["split"] == "train"
            and f not in families
            and f in cards
            and c == store.json(cards[f])
            and len(e["actor"]) == 2
            and (
                type(e.get("limit")) is int and e["limit"] in (1, 2)
                if key in limits
                else "limit" not in e
            )
            and (
                "rescue_reply" not in e
                or type(e["rescue_reply"]) is int
                and 1 <= e["rescue_reply"] <= lines.MAX_REPLY
            ),
            "Unbound protected win",
        )
        families.add(f)
        for k in e["actor"]:
            store.get(k)


async def rediscover(pool, entry, defence, hint):
    """An old label suggests a reply number only. Reprove the entire intervention."""
    card = entry["card"]
    i = hint["reply"] - 1
    require(
        card["split"] == "train" and card["family"] == hint["family"] and 0 <= i < lines.MAX_REPLY,
        "Wrong recovery position",
    )

    async def trace(teacher):
        steps = ["plan_trace"] * lines.MAX_REPLY
        if teacher:
            steps[i] = "teacher_offer"
        task = dict(mode="branch", card=card, steps=steps, full_trace=True, teacher=teacher)
        return await pool.run(task, entry["actor"] + defence)

    before, ordinary = await trace(None)
    if lines._stars(before) not in (1, 2, 3) or len(ordinary) <= i:
        return None
    after, path = await trace(i + 1)
    if lines._stars(after) != 0:
        return None
    a, b = forks._decision(ordinary, path, i)
    if b["played"] == b["stock"]:
        return None
    current = lines._label(card["family"], a, b, before, after)
    if current and current.get("heads_only"):
        return dict(current, parent=0, source="direct")
    return None


def better(check):
    return (
        not check["lost"]
        and not check["missing"]
        and min(check["stars_saved"], check["triples_saved"]) >= 0
        and (bool(check["gained"]) or check["stars_saved"] > 0 or check["triples_saved"] > 0)
    )


def hints(store, student, feedback, entries):
    revision = student.get("transfer", {}).get("revision")
    keys = [revision["labels"]] if revision else []
    refit = student.get("planner_refit", {})
    if "labels" in refit and refit["defence"] == student["team"][2:]:
        keys.append(refit["labels"])
    keys.append(feedback["direct"])
    seen = set()
    for key in dict.fromkeys(keys):
        for r in store.json(key):
            if (
                r.get("heads_only")
                and r["parent"] == r["better_stars"] == 0
                and r["prefer_forced"]
                and r["verified"]
                and r["source"] == "direct"
            ):
                pair = (r["family"], r["reply"])
                if pair not in seen:
                    seen.add(pair)
                    yield r
    for f, entry in entries.items():
        reply = entry.get("rescue_reply")
        if reply is not None and (f, reply) not in seen:
            yield dict(family=f, reply=reply)


def teach(store, student, entry, label):
    """Distil a re-proved rescue into the next raw update, once per comparison."""
    f = entry["card"]["family"]
    require(
        entry["card"]["split"] == "train"
        and label["family"] == f
        and label["source"] == "direct"
        and label["heads_only"]
        and label["prefer_forced"]
        and label["better_stars"] == 0,
        "Unbound defence rescue",
    )
    _enqueue(store, student, label)
    queue_search(store, student, entry)


def _enqueue(store, student, label):
    target = lines.training_pair(label)
    core = student["team"][2:]
    pending = student.get("next_pairs")
    require(not pending or pending["defence"] == core, "Stale defence target")
    pairs = store.json(pending["pairs"]) if pending else []
    if fingerprint(target) not in {fingerprint(r) for r in pairs}:
        pairs.append(target)
    student["next_pairs"] = dict(defence=core, pairs=store.put_json(pairs))


async def capture_losses(store, pool, student, panel, previous, current, budget):
    """Check a lost hold before the next update can change its menu or continuation."""
    prior = student["safety"]
    incumbent, core = prior["defence"], student["team"][2:]
    pending = student.get("next_pairs")
    require(not pending or pending["defence"] == core, "Stale defence target")
    covered = {r["family"] for r in store.json(pending["pairs"])} if pending else set()
    seen = {
        guard_replay.identity(store.json(k)) for k in prior["retry"] + prior.get("deferred", [])
    }
    lost = [
        (e, a, b)
        for e, a, b in zip(panel, previous, current, strict=True)
        if lines._stars(a) == 0
        and lines._stars(b) in (1, 2, 3)
        and e["card"]["family"] not in covered
    ]
    # Repeated losses have a separate queue for the next planner phase.
    lost.sort(key=lambda item: guard_replay.identity(item[0]) in seen)

    async def check(e, before, after):
        return await guard_replay.reprove(
            pool, e, incumbent, core, dict(stock=after, labels=[], line=None), expected=before
        )

    tasks = [asyncio.create_task(check(*item)) for item in lost[: min(budget, guard_replay.SLOTS)]]
    try:
        results = await asyncio.gather(*tasks)
    finally:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
    # The control pays for the same probes. Keep all existing refit evidence,
    # including a pending pair for another family, intact in both arms.
    audit = student.get("audit_guard_capture", False)
    checks = []
    for result, proof in results:
        if proof["status"] == "verified":
            [label] = result["labels"]
            if not audit:
                _enqueue(store, student, label)
            proof = dict(proof, label=store.put_json(label), queued=not audit)
        checks.append(proof)
    return dict(eligible=len(lost), checks=checks)


def queue_search(store, student, entry):
    """Reopen the actual game for a new fork without carrying its old result."""
    f = entry["card"]["family"]
    review = student.setdefault("win_review", [])
    if all(store.json(k)["card"]["family"] != f for k in review):
        review.append(store.put_json(dict(card=entry["card"], actor=entry["actor"])))


def panel_for(store, student, feedback):
    prior = student["safety"]
    cards = {r["family"]: r["card"] for r in store.json(student["memory"])}
    entries = {}
    saved = {}
    for key in prior["wins"]:
        entry = store.json(key)
        saved[entry["card"]["family"]] = key
    early = list(dict.fromkeys(prior["retry"] + prior["wins"][-RECENT:]))
    for key in early:
        e = store.json(key)
        entries[e["card"]["family"]] = e
    for key in prior.get("limits", []):
        e = store.json(key)
        # A partial result is a comparison, never a win or a search hint.
        entries[e["card"]["family"]] = dict(card=e["card"], actor=e["actor"])
    for item in store.json(feedback["panel"]):
        c = item["card"]
        f = c["family"]
        require(c["split"] == "train", "Wrong guard split")
        # Externally archived challenges have no current replay card.
        if f not in cards:
            continue
        require(c == store.json(cards[f]), "Guard card mismatch")
        e = store.json(saved[f]) if f in saved else dict(card=c, actor=item["actor"])
        entries.setdefault(f, e)
    return entries, saved


async def select(store, pool, candidates, entries, saved, records):
    """Try unique candidates in rolling-panel order until the full archive agrees."""
    ranked = sorted(
        (v for v in candidates.values() if better(v[2])),
        key=lambda v: (len(v[2]["gained"]), v[2]["stars_saved"], v[2]["triples_saved"]),
        reverse=True,
    )
    if not ranked:
        return None, []
    rest = [store.json(key) for f, key in saved.items() if f not in entries]
    if not rest:
        return ranked[0], []
    checks = []
    lost = []
    chosen = None
    for candidate in ranked:
        defence = candidate[0]
        archive = await path_residual.review(pool, rest, records["incumbent"], defence)
        require(all(x == 0 for x in archive["before"].values()), "Stale win archive")
        checks.append(dict(defence=defence, review=archive))
        if not archive["lost"]:
            chosen = candidate
            break
        lost.extend(archive["lost"])
    # Keep the original single-check record. When a fallback wins, its
    # review describes the selected model and the earlier vetoes stay auditable.
    records["archive"] = checks[-1 if chosen else 0]["review"]
    if len(checks) > 1:
        records["archive_checks"] = checks
    return chosen, [] if chosen else lost


async def advance(store, pool, decks, student, feedback, budget, *, transfer=None):
    """One bounded repair pass, followed by a veto from every earlier protected win."""
    prior = student["safety"]
    prior_key = fingerprint(prior)
    incumbent = prior["defence"].copy()
    entries, saved = panel_for(store, student, feedback)
    require(
        entries and set(entries) | set(saved) <= decks.train, "Empty or invalid retention panel"
    )
    panel = list(entries.values())

    # The incumbent and its opponents are known before transfer. Only the
    # challenger's planner depends on the transfer verdict. Never score a
    # speculative team or write a guard decision before both sides finish.
    async def challenger():
        if transfer is not None:
            await transfer()
        return await path_residual.games(pool, panel, student["team"][2:])

    reference = asyncio.create_task(path_residual.games(pool, panel, incumbent))
    candidate = asyncio.create_task(challenger())
    try:
        incumbent_games, learner_games = await asyncio.gather(reference, candidate)
    finally:
        reference.cancel()
        candidate.cancel()
        await asyncio.gather(reference, candidate, return_exceptions=True)
    require(fingerprint(student["safety"]) == prior_key, "Changed incumbent")
    core = student["team"][2:]
    baseline = path_residual.comparison(panel, incumbent, core, incumbent_games, learner_games)
    require(
        all(baseline["before"][f] == 0 for f in entries if f in saved),
        "Previously protected win changed",
    )
    records = dict(
        incumbent=incumbent, core=core, panel=store.put_json(panel), baseline=baseline, repairs=[]
    )
    candidates = {tuple(core): (core, None, baseline)}

    async def consider(defence, residual):
        key = tuple(defence)
        if key not in candidates:
            games = await path_residual.games(pool, panel, defence)
            check = path_residual.comparison(panel, incumbent, defence, incumbent_games, games)
            candidates[key] = (defence, residual, check)
        return candidates[key][2]

    if prior["residual"]:
        units = json.loads(store.get(prior["residual"]))
        model = json.loads(store.get(core[0]))
        if len(model["hidden"]) <= 126 and len(units[0]["weights"]) == len(
            model["hidden"][0]["weights"]
        ):
            adjusted = [store.put(encode(path_residual.compose(model, units))), *core[1:]]
            records["carried"] = await consider(adjusted, prior["residual"])
    retained = [entries[f] for f, x in baseline["after"].items() if x == 0][:5]
    for hint in hints(store, student, feedback, entries):
        if len(records["repairs"]) >= budget:
            break
        f = hint["family"]
        if f not in entries or baseline["after"][f] not in (1, 2, 3):
            continue
        rescue = await rediscover(pool, entries[f], core, hint)
        if rescue is None:
            records["repairs"].append(dict(family=f, reason="no_current_rescue"))
            continue
        result = await path_residual.propose(
            store,
            pool,
            entries[f],
            core,
            rescue,
            retained,
            panel,
            boost=2.0,
            width=0.4,
            attempts=4,
        )
        records["repairs"].append(dict(family=f, label=store.put_json(rescue), result=result))
        if result["candidate"]:
            records["repairs"][-1]["versus_incumbent"] = await consider(
                result["candidate"], result["residual"]
            )

    chosen, vetoed = await select(store, pool, candidates, entries, saved, records)
    defence, residual = (chosen[0], chosen[1]) if chosen else (incumbent, prior["residual"])
    actual = chosen[2]["after"] if chosen else baseline["before"]
    for f, stars in actual.items():
        if stars == 0 and f not in saved:
            saved[f] = store.put_json(entries[f])
    for repair in records["repairs"]:
        # A local edit may help the playing copy while the learner still
        # omits that action. Only a verified intervention on this core can
        # supply its target. Never train on a previous checkpoint's label.
        if not chosen or repair.get("result", {}).get("candidate") != defence:
            continue
        f = repair["family"]
        require(actual[f] == 0 and f in saved, "Selected rescue was not retained")
        label = store.json(repair["label"])
        teach(store, student, entries[f], label)
        saved[f] = store.put_json(dict(entries[f], rescue_reply=label["reply"]))
        repair["queued"] = True
    if student.get("guard_replay") and budget:
        records["guard_replay"] = await capture_losses(
            store, pool, student, panel, incumbent_games, learner_games, budget
        )
    unsolved = [f for f, stars in actual.items() if stars == 0 and baseline["after"][f] != 0]
    # Carry the unserved tail ahead of persistent losses. A pending case
    # outside this round's panel remains due until the archive is cleared.
    waiting = [store.json(k)["card"]["family"] for k in prior.get("deferred", [])]
    waiting = [f for f in waiting if f in unsolved or (not chosen and f not in entries)]
    todo = [saved[f] for f in dict.fromkeys(waiting + vetoed + unsolved)]
    retry = todo[:RETRY]
    # Sampling the losing learner again need not expose the alternative.
    # The planner also has to search this position against its original actor.
    for key in retry:
        queue_search(store, student, store.json(key))
    if "head_check" in student:
        student["head_check"]["pending"] = len(student["win_review"])
    student["safety"] = dict(
        defence=defence, residual=residual, wins=list(saved.values()), retry=retry
    )
    if student.get("guard_replay") and saved:
        # Existing wins retain their order. When a batch ended at the old
        # tail, visit newly appended wins before wrapping back to the head.
        _, following = anchor_window(prior, (student.get("version", 1) + 1) // 2)
        student["safety"]["anchor_cursor"] = following % len(saved)
    # Keep a rolling sample of settled one- and two-star losses. Only the
    # selected playing copy sets these limits, never a vetoed challenger.
    limits = [
        store.put_json(dict(card=entry["card"], actor=entry["actor"], limit=actual[f]))
        for f, entry in entries.items()
        if actual[f] in (1, 2)
    ]
    if limits:
        student["safety"]["limits"] = limits[-LIMITS:]
    if len(todo) > RETRY:
        student["safety"]["deferred"] = todo[RETRY:]
    records.update(selected=defence, changed=defence != incumbent, protected=len(saved))
    student["guard_check"] = store.put_json(records)
