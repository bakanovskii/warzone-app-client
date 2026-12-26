"""Recheck train-only lines with their real opponents before each credit assignment."""

import asyncio
import json
import random
from collections import Counter

from .. import raid_plan_update as plan
from ..raid_continuations import MAX_DEPTH
from . import guard_replay as replays
from . import panels, preservation, recovery
from .continuity import PLAN_WINDOW
from .defence_guard import anchor_window
from .store import encode, fingerprint, require


def rotate(items, index, n):
    if not items:
        return []
    return [items[((index - 1) * n + j) % len(items)] for j in range(min(n, len(items)))]


def recent_challenges(previous, limit=4):
    """Recheck new lines in discovery order, then revisit the least recently seen.

    The unserved tail survives bursts longer than the six-batch replay window.
    All identities are immutable challenge keys, including the original actor.
    """
    if not previous:
        return [], []
    latest = [key for row in previous for key in row["challenges"]]
    last_seen = {key: i for i, row in enumerate(previous) for key in row["recent"]}
    due = previous[-1]["pending"] + previous[-1]["challenges"]
    require(len(set(due)) == len(due) and not last_seen.keys() & set(due), "Repeated challenge")
    selected = due[:limit]
    if len(selected) < limit:
        again = sorted((k for k in latest if k in last_seen), key=last_seen.get)
        selected.extend(again[: limit - len(selected)])
    return selected, due[limit:]


def preservation_anchors(store, source, train, excluded, index):
    """Bound trace cost. Rotate older wins and replay recent partial defences."""
    safety = source.get("safety", {})
    wins, _ = anchor_window(safety, index)
    entries = []
    for key in wins + safety.get("limits", []):
        entry = store.json(key)
        card = entry["card"]
        require(
            card["split"] == "train" and card["family"] in train and len(entry["actor"]) == 2,
            "Unregistered preservation anchor",
        )
        if card["family"] not in excluded:
            entries.append(entry)
    return entries


def rechecked_line(entry, trial):
    """Only reuse the prefix reproduced by this learner, with its own winning suffix."""
    forced = trial.get("forced", [])
    if not (
        trial.get("status") == "verified"
        and trial.get("suffix_exact")
        and 2 <= len(forced) <= MAX_DEPTH
        and trial["free"]["stars"] in (1, 2, 3)
    ):
        return None
    require(
        [e["reply"] - 1 for e in trial["evidence"]] == forced
        and trial["evidence"][0]["before"] == trial["free"],
        "Unbound rechecked line",
    )
    return dict(
        entry,
        line=dict(
            pivots=forced,
            frames=entry["line"]["frames"][: forced[-1] + 1],
            teacher=trial["evidence"][-1]["after"],
        ),
    )


def archived_retries(store, source, old, historic):
    """Keep the original attacker when a guard retry is already being probed."""
    entries = {e["card"]["family"]: e for e in old}
    trials = {}
    for key in source.get("safety", {}).get("retry", []):
        retry = store.json(key)
        family = retry["card"]["family"]
        entry = entries.get(family)
        if entry and entry["card"] == retry["card"] and entry["actor"] == retry["actor"]:
            trials[family] = historic[family]
    return trials


async def assess(pool, entries, defence, *, review=False):
    hints = {}
    if getattr(pool, "split_forks", False) is True and pool.branch_priority:
        hints["probe_count"] = len(entries)

    async def probe(entry):
        card = entry["card"]
        require(card["split"] == "train", "Invalid planner source")
        task = dict(mode="probe", card=card, line=entry["line"])
        if review:
            task["review"] = True
        r = await pool.run(task, entry["actor"] + defence, **hints)
        point = r["frontier"]
        if point:
            i = point["reply"] - 1
            require(
                i == r["forced"][-1]
                and r["forced"][:-1] == point["prefix"]
                and point["off_pivot"] == (i not in entry["line"]["pivots"]),
                "Unverified pivotal action",
            )
        return card["family"], r

    # Forced prefixes can require several games. Submit these first, but
    # preserve the panel's original order for the next gradient update.
    ordered = sorted(entries, key=lambda t: -len(t["line"]["pivots"]) if t["line"] else 0)
    results = dict(await asyncio.gather(*(probe(t) for t in ordered)))
    require(len(results) == len(entries), "Repeated planner card")
    return {t["card"]["family"]: results[t["card"]["family"]] for t in entries}


def propose(store, source, targets, routes=()):
    candidate, stats = plan.propose(json.loads(store.get(source)), targets, routes=routes)
    key = store.put(encode(candidate)) if stats["changed"] else source
    return dict(stats, source=source, targets=store.put_json(targets), output=key), key


def depth_round(schedule, index):
    """Zero-based number of previous phases at this depth, including repeated slots."""
    rounds, slot = divmod(index - 1, len(schedule))
    depth = schedule[slot]
    return rounds * schedule.count(depth) + schedule[:slot].count(depth)


def replay_bank(store, previous, base, direct):
    """A later search supersedes older labels even if it found no usable comparison."""
    excluded = set(base)
    batches = []
    for phase in reversed(previous):
        labels = store.json(phase["direct"])
        batches.append([r for r in labels if r["family"] not in excluded])
        excluded.update(phase.get("reviewed", ()))
        excluded.update(r["family"] for r in labels)
    return [r for batch in reversed(batches) for r in batch] + direct


def fresh_panel(decks, index, team, actors, round_at_depth, *, current_only=False):
    # The immediate parent has already trained on the odd block. Keep
    # discovery strictly pre-update by taking the full unseen block.
    first = 2 * index if current_only else 2 * index - 1
    cards = list(decks.get("train", first))
    rng = random.Random(1900000 + index)
    rng.shuffle(cards)
    if not current_only and first < decks.steps:
        other = list(decks.get("train", first + 1))
        require(len(cards) == len(other), "Unequal training blocks")
        rng.shuffle(other)
        cards = cards[::2] + other[1::2]
        rng.shuffle(cards)
    # One continuous external roster per depth. Advancing by two here used
    # to exclude half the opponents on every fourth phase with 16 attackers.
    offset = round_at_depth * (len(cards) // 2)
    require(len(cards) < 2 or actors, "Missing external opponents")
    return [
        dict(card=c, actor=team[:2] if j % 2 == 0 else actors[(offset + j // 2) % len(actors)])
        for j, c in enumerate(cards)
    ]


async def train_plan(
    store,
    pool,
    decks,
    index,
    source,
    history,
    actors,
    *,
    passes=5,
    round_at_depth=None,
    review=False,
    recovery_budget=0,
    preserve_wins=False,
    guard_replay=False,
):
    """Update once per two student batches. The entire proposal uses one fixed snapshot."""
    name = f"plans/{index}"
    if round_at_depth is None:
        round_at_depth = index - 1
    require(type(round_at_depth) is int and 0 <= round_at_depth < index, "Invalid depth round")
    require(type(passes) is int and 1 <= passes <= 5, "Invalid planner pass count")
    require(type(review) is bool, "Invalid review option")
    recovery.check_budget(recovery_budget)
    require(
        type(preserve_wins) is bool and (not preserve_wins or recovery_budget),
        "Preservation requires recovery",
    )
    require(
        type(guard_replay) is bool and (not guard_replay or "safety" in source),
        "Guard replay needs a guarded student",
    )
    cached = store.find(name)
    if cached:
        require(("guard_replay" in cached) == guard_replay, "Changed guard replay mode")
        require(cached["parent"] == fingerprint(source), "Wrong planner parent")
        require(cached.get("passes", 5) == passes, "Changed planner pass count")
        require(cached.get("round_at_depth") == round_at_depth, "Changed opponent rotation")
        require(cached.get("review", False) == review, "Changed review option")
        require(cached.get("recovery_budget", 0) == recovery_budget, "Changed recovery budget")
        require(cached.get("preserve_wins", False) == preserve_wins, "Changed preservation option")
        return cached
    team = source["team"]
    active = fresh_panel(
        decks, index, team, actors, round_at_depth, current_only=source["version"] == 2 * index - 1
    )
    fresh = [t["card"]["family"] for t in active]
    start = store.find("students/0") or {}
    previous = [store.find(f"plans/{j}") for j in range(max(1, index - PLAN_WINDOW), index)]
    previous = (start.get("rehearsal", []) + previous)[-PLAN_WINDOW:]
    recent, pending = recent_challenges(previous)
    old = rotate(history, index, 12) + [store.json(k) for k in recent]
    # A previous win lost after a neural update needs another search with
    # the current weights. Never replay a label earned by the older model.
    queued = set(pending)
    queued.update(k for phase in previous for k in phase["challenges"])
    replay = None
    if guard_replay:
        retry, waiting, replay = replays.select(
            store, source, decks.train, previous, active, old, queued
        )
    else:
        busy = set(fresh) | {t["card"]["family"] for t in old}
        if source.get("win_review"):
            busy.update(store.json(k)["card"]["family"] for k in queued)
        retry = []
        waiting = []
        for key in source.get("win_review", []):
            entry = store.json(key)
            card = entry["card"]
            require(
                card["split"] == "train"
                and card["family"] in decks.train
                and len(entry["actor"]) == 2,
                "Invalid win review",
            )
            if card["family"] in busy or len(retry) >= 4:
                waiting.append(key)
                continue
            busy.add(card["family"])
            retry.append(entry)
    active.extend(retry)
    require(
        all(t["card"]["family"] in decks.train for t in old + active), "Unregistered train start"
    )

    trace_limit = asyncio.Semaphore(4)

    async def fork(t):
        out = await pool.run(dict(mode="fork", card=t["card"]), t["actor"] + team[2:])
        require(
            all(r["family"] == t["card"]["family"] for r in out["labels"]),
            "Fork feedback outside family",
        )
        if replay and replays.identity(t) in replay["selected"]:
            async with trace_limit:
                out, proof = await replays.reprove(
                    pool, t, source["safety"]["defence"], team[2:], out
                )
            t["guard_check"] = proof
        if preserve_wins and getattr(pool, "split_forks", False) is True:
            await preservation.prepare_rescue(pool, t, team[2:], out, trace_limit)
        return out

    work = [asyncio.create_task(assess(pool, old, team[2:], review=review))]
    work.extend(asyncio.create_task(fork(t)) for t in active)
    try:
        historic, *results = await asyncio.gather(*work)
    finally:
        for task in work:
            task.cancel()
        await asyncio.gather(*work, return_exceptions=True)
    base = {}
    pivots = {}
    direct = []
    positions = []
    challenges = []
    routes = []
    for t, out in zip(active, results, strict=True):
        if "guard_check" in t:
            replay.setdefault("checks", []).append(t.pop("guard_check"))
        f = t["card"]["family"]
        base[f] = out["stock"]
        t["line"] = out["line"]
        if out["line"]:
            pivots[f] = out["line"]["pivots"]
            # A preparatory action may be useless on its own. Preserve the
            # complete winning continuation on a retry too, without counting
            # this family as a first discovery. A rediscovery after eviction
            # is a new probe even when the moves match the historical line.
            challenge = t if f in fresh else dict(t, rediscovered_from=fingerprint(source))
            # A due regression may be searched again while an older line
            # awaits its independent probe. Never enqueue two such probes.
            if not replay or f not in replay["archived"]:
                challenges.append(store.put_json(challenge))
        for r in out["labels"]:
            if "review" in r:
                require(
                    r["source"] == "direct"
                    and r["parent"] == r["better_stars"] == 0
                    and r["verified"]
                    and not r["via_followup"]
                    and r["split"] == "train",
                    "Unverified review position",
                )
                positions.append(
                    dict(
                        **r["review"],
                        reply=r["reply"],
                        start=fingerprint(t["card"]),
                        weights=t["actor"] + team[2:],
                        kind="rescue" if r["prefer_forced"] else "lost_win",
                        ordinary_digest=r["stock_digest"],
                        alternative_digest=r["branch_digest"],
                    )
                )
        direct.extend(out["labels"])
        route = out.get("route")
        if route:
            require(
                route["family"] == f
                and t["line"]["pivots"] == [route["reply"] - 1]
                and t["line"]["teacher"]["digest"] == route["branch_digest"],
                "Wrong planner prefix",
            )
            routes.append(route)
    bank = replay_bank(store, previous, base, direct)
    last_check = None

    async def fit(step, parent, targets):
        if preserve_wins and any(r.get("recovered") for r in targets):
            require(last_check is not None and last_check[0] == parent, "Stale recovery source")
            return await preservation.propose(
                store, pool, active + old, team[2:4] + [parent], last_check[1], targets
            )
        if preserve_wins and step == 1:
            entries = active.copy()
            sequences = [t for t in active if t["line"] and len(t["line"]["pivots"]) >= 2]
            for entry in old:
                replay = rechecked_line(entry, historic[entry["card"]["family"]])
                entries.append(replay or entry)
                if replay:
                    sequences.append(replay)
            paths = await preservation.direct_paths(
                store,
                pool,
                entries,
                team[2:],
                baseline,
                direct,
                sequences=sequences,
                anchors=preservation_anchors(store, source, decks.train, baseline, index),
                retries=archived_retries(store, source, old, historic),
            )
            if paths is not None:
                return paths
        if step == 1 and routes:
            return await asyncio.to_thread(propose, store, parent, targets, routes)
        return await asyncio.to_thread(propose, store, parent, targets)

    baseline = base | {f: t["free"] for f, t in historic.items()}

    async def check(step, key):
        nonlocal last_check
        defence = team[2:4] + [key]
        checked = await assess(pool, active + old, defence)
        # A stock win normally has no teacher line. Losing it used to count
        # against selection but could not trigger a corrective fit.
        if recovery_budget and step < passes and key != team[4]:
            limit = asyncio.Semaphore(4)

            async def recover(entry):
                f = entry["card"]["family"]
                trial = checked[f]
                if (
                    baseline[f]["stars"] == 0
                    and trial["free"]["stars"] in (1, 2, 3)
                    and trial["frontier"] is None
                ):
                    async with limit:
                        repair = await recovery.review(
                            store, pool, entry, defence, team[4], trial["free"], recovery_budget
                        )
                    checked[f] = dict(trial, recovery=repair)

            await asyncio.gather(*(recover(t) for t in active + old))
        last_check = (key, checked)
        return checked, store.put_json(checked)

    best, chosen, outcomes, steps, _, kept = await plan.curriculum_async(
        team[4], base, historic, pivots, bank, fit, check, max_depth=passes, fresh=fresh
    )
    allowed = set(base) | set(historic)
    # The learner still plays with the source planner. A challenger might
    # require different continuations and can be rejected *after* this update.
    # Its demonstrations belong only to curriculum and transfer evaluation.
    pairs = plan.head_targets(plan._frontiers(historic), direct, allowed, fresh=set(base))
    # Only recheck the original snapshot once. No archive labels, assisted
    # wins or challenger-dependent negatives enter the review channel.
    extra = plan.review_targets(historic, allowed) if review else []
    return store.record(
        name,
        dict(
            parent=fingerprint(source),
            passes=passes,
            round_at_depth=round_at_depth,
            panel=store.put_json([dict(card=t["card"], actor=t["actor"]) for t in active + old]),
            baseline=store.put_json(baseline),
            version=source["version"],
            plan=best,
            chosen=chosen,
            history=steps,
            retained=kept,
            allowed=sorted(allowed),
            fresh=fresh,
            reviewed=[t["card"]["family"] for t in retry],
            **({"guard_replay": replay} if guard_replay else {}),
            waiting=waiting,
            challenges=challenges,
            recent=recent,
            pending=pending,
            direct=store.put_json(direct),
            second_chance=store.put_json(positions),
            review=review,
            recovery_budget=recovery_budget,
            preserve_wins=preserve_wins,
            review_pairs=len(extra),
            feedback_plan=team[4],
            routes=store.put_json(routes),
            pairs=store.put_json(pairs + extra),
            prior=store.put_json(historic),
            outcomes=store.put_json(outcomes),
            status=dict(Counter(r["status"] for r in outcomes.values())),
        ),
    )


async def forward_check(store, pool, student, feedback, decks, controls):
    """Test the locked proposal on the next two TRAIN blocks before learning from them.

    The collection queue may already be simulating these cards. The current
    learner and planner have not seen their labels. Even-numbered transfer
    steps give each proposal its own two blocks. Never borrow TUNE or VALID.
    """
    i = student["version"]
    if i + 2 > decks.steps:
        return dict(accepted=False, reasons=["missing_forward_blocks"])
    require(i > 0 and i % 2 == 0, "Off-schedule planner check")
    attacks = [t[:2] for t in controls]
    require(
        len(attacks) == 2 and attacks[0] != attacks[1] and all(len(a) == 2 for a in attacks),
        "Expected two fixed attacks",
    )
    before = student["team"][2:]
    after = before[:2] + [feedback["plan"]]
    blocks = [i + 1, i + 2]
    first, second = [decks.get("train", j) for j in blocks]
    cards = first + second
    families = [c["family"] for c in cards]
    seen = {r["family"] for r in store.json(student["memory"])} | set(feedback["allowed"])
    require(
        len(first) == len(second) > 0
        and len(set(families)) == len(cards)
        and all(c["split"] == "train" for c in cards)
        and set(families) <= decks.train - seen,
        "Repeated, seen or non-training planner check",
    )
    schedule = dict(blocks=blocks, families=families, attacks=attacks, before=before, after=after)
    store.record(f"planner-check/{i}/schedule", schedule)
    if (
        getattr(pool, "split_forks", False) is True
        and pool.branch_priority
        and len(pool.slots) >= 2 * len(attacks)
        and before != after
    ):
        # A large map can keep one arena busy playing both games while the
        # rest are idle. Split the TRAIN pair, retaining its original indices.
        def cost(j):
            units = cards[j].get("position", {}).get("units", ())
            return sum(u["own"] and u["kind"] == "unit" for u in units)

        order = sorted(range(len(cards)), key=cost, reverse=True)
        jobs = [(j, k, side) for j in order for k in range(len(attacks)) for side in (0, 1)]
        results = await asyncio.gather(
            *(
                pool.run(
                    dict(card=cards[j], mode="match"),
                    attacks[k] + (before, after)[side],
                    prefer_fast=True,
                )
                for j, k, side in jobs
            )
        )
        scores_by_job = dict(zip(jobs, map(panels.score, results), strict=True))
        scores = [
            [[scores_by_job[j, k, side] for side in (0, 1)] for k in range(len(attacks))]
            for j in range(len(cards))
        ]
    else:
        pairs = await asyncio.gather(
            *(panels.pair(pool, c, a, before, after) for c in cards for a in attacks)
        )
        scores = [pairs[j : j + 2] for j in range(0, len(pairs), 2)]
    decision = panels.planner_decision(scores[: len(first)], scores[len(first) :])
    return store.record(
        f"planner-check/{i}/decision",
        dict(decision, schedule=fingerprint(schedule), scores=store.put_json(scores)),
    )


def _win_entry(store, anchor, decks):
    entry = store.json(anchor["entry"])
    card = entry["card"]
    require(card["split"] == "train" and card["family"] in decks.train, "Wrong win split")
    return card, entry["actor"]


async def observe_wins(store, pool, student, decks):
    """Measure retention at exactly +8, even across a change of planner phase."""
    age = student.get("offset", 0) + student["version"]
    if "head_check" in student:
        # Transfer has already tested the actual planner. Its veto may also
        # include older entries whose eighth update was between two checks.
        rows = [
            {k: r[k] for k in ("age", "entry", "family", "actual")}
            for r in student["head_check"]["delayed"]
            if age - r["age"] == 8
        ]
    else:
        # Observation alone must neither consume a future veto nor enqueue a
        # second review. Use the original attacker and the just-fitted heads.
        async def play(anchor):
            card, actor = _win_entry(store, anchor, decks)
            game = await pool.run(dict(mode="match", card=card), actor + student["team"][2:])
            return dict(anchor, family=card["family"], actual=panels.score(game))

        due = [a for a in student.get("scheduled_wins", []) if age - a["age"] == 8]
        rows = await asyncio.gather(*(play(a) for a in due))
    if rows:
        student["win_retention"] = rows


async def delayed_wins(store, pool, student, decks, proposed):
    """Keep the original veto at the first planner check on or after +8."""
    age = student.get("offset", 0) + student["version"]
    pending = []
    due = []
    for anchor in student.get("scheduled_wins", []):
        if age - anchor["age"] < 8:
            pending.append(anchor)
        else:
            due.append(anchor)

    async def play(anchor):
        card, actor = _win_entry(store, anchor, decks)
        before = student["team"][2:]
        pair = await panels.pair(pool, card, actor, before, before[:2] + [proposed])
        return dict(anchor, family=card["family"], before=pair[0], after=pair[1])

    return pending, await asyncio.gather(*(play(a) for a in due))


def _refit_entries(entries, before, feedback, check, trial, budget):
    """Spend the same bounded search on regressions first, then new losses."""
    dropped = set(check["dropped"])
    missing = set(trial["lost_saves"]) if trial else set()
    retry = set(feedback.get("reviewed", ()))
    fresh = set(feedback["fresh"])
    candidates = []
    for entry in entries:
        family = entry["card"]["family"]
        if before[family]["stars"] not in (1, 2, 3):
            continue
        # A previous rescue still has to be retained by the transfer gate.
        # Preserve panel order within groups, including the original actor.
        for rank, group in enumerate((missing, dropped, retry, fresh)):
            if family in group:
                candidates.append((rank, entry))
                break
    return [entry for _, entry in sorted(candidates, key=lambda x: x[0])[:budget]]


def _refit_score(report, trial, status, store):
    _, after = store.json(trial["compared"])
    applied = [f for f in report["rescued"] if after[f]["free"]["stars"] == 0]
    report.update(
        status=status,
        applied=applied,
        reproduced=[f for f in applied if after[f]["free"]["digest"] == report["teacher"][f]],
        saved=trial["saved"],
        lost=trial["lost"],
        stars_saved=trial["stars_saved"],
        compared=trial["compared"],
    )


async def transfer(store, pool, student, feedback, decks, controls, *, refit_planner=False):
    """Try one bounded re-search on the actual heads before any forward inspection."""
    budget = feedback.get("recovery_budget", 0)
    if refit_planner:
        recovery.check_budget(budget)
        require(
            budget and feedback.get("preserve_wins") and "safety" in student,
            "Planner refit requires guarded recovery",
        )
        require(set(feedback["allowed"]) <= decks.train, "Unknown refit family")
    # Keep a pristine checkpoint for a second evaluation. A TRAIN proposal
    # gets at most one look at the two forward blocks, even when it fails.
    initial = dict(student, team=student["team"].copy())
    await _transfer(store, pool, student, feedback, decks, controls)
    trial = student.get("transfer")
    report = None
    if refit_planner:
        report = dict(
            status="forward_used",
            defence=initial["team"][2:],
            searched=[],
            rescued=[],
            applied=[],
            reproduced=[],
        )
        student["planner_refit"] = report
        if trial and trial["qualified"]:
            return
    elif not (
        budget
        and feedback.get("preserve_wins")
        and trial
        and not trial["qualified"]
        and trial["lost_saves"]
    ):
        return
    entries = store.json(feedback["panel"])
    before = store.json(student["head_check"]["compared"])
    defence = initial["team"][2:]
    if refit_planner:
        selected = _refit_entries(entries, before, feedback, student["head_check"], trial, budget)
        if not selected:
            report["status"] = "no_losses"
            return
    else:
        failed = set(trial["lost_saves"])
        selected = [
            e
            for e in entries
            if e["card"]["family"] in failed and before[e["card"]["family"]]["stars"]
        ][:budget]

    async def repeat(entry):
        card = entry["card"]
        result = await pool.run(dict(mode="fork", card=card), entry["actor"] + defence)
        require(
            result["stock"] == before[card["family"]]
            and all(r["family"] == card["family"] for r in result["labels"]),
            "Wrong post-update search",
        )
        return result

    found = await asyncio.gather(*(repeat(t) for t in selected))
    labels = [r for batch in found for r in batch["labels"]]
    sequences = [
        dict(entry, line=out["line"])
        for entry, out in zip(selected, found, strict=True)
        if out.get("line") and len(out["line"]["pivots"]) >= 2
    ]
    revision = dict(
        defence=defence,
        searched=[e["card"]["family"] for e in selected],
        labels=store.put_json(labels),
    )
    if trial:
        trial["revision"] = revision
    teacher = {}
    if refit_planner:
        teacher = {
            e["card"]["family"]: out["line"]["teacher"]["digest"]
            for e, out in zip(selected, found, strict=True)
            if out.get("line") and out["line"]["teacher"]["stars"] == 0
        }
        report.update(
            searched=revision["searched"],
            rescued=list(teacher),
            teacher=teacher,
            labels=revision["labels"],
        )
        require(
            all(
                r["source"] == "direct"
                and (
                    r["parent"] != 0
                    or (
                        r["stock_digest"] == before[r["family"]]["digest"]
                        and before[r["family"]]["stars"]
                        == r["worse_stars" if r["prefer_forced"] else "better_stars"]
                    )
                )
                for r in plan.examples(labels)
            ),
            "Unbound planner refit target",
        )
    # Keep out-of-menu rescues and the verified winning branch selected
    # by the new search. A rejected whole planner can still teach one
    # reachable move. Never teach the end of a forced sequence in isolation.
    archive = store.json(feedback["prior"]) if "prior" in feedback else {}
    rescues = [
        r
        for r in labels
        if (
            r.get("heads_only")
            or (r["family"] in teacher and r["branch_digest"] == teacher[r["family"]])
        )
        and r["family"] not in archive
        and r["parent"] == r["better_stars"] == 0
        and r["prefer_forced"]
    ]
    if rescues:
        require(
            all(before[r["family"]]["digest"] == r["stock_digest"] for r in rescues),
            "Unbound tactical rescue",
        )
        pairs = plan.head_targets([], rescues, set(revision["searched"]))
        if refit_planner:
            report["teaching_pairs"] = len(pairs)
        student["next_pairs"] = dict(defence=defence, pairs=store.put_json(pairs))
    by_family = {e["card"]["family"]: e for e in sequences}
    entries = [by_family.get(e["card"]["family"], e) for e in entries]
    attempt = await preservation.direct_paths(
        store,
        pool,
        entries,
        defence,
        before,
        labels,
        sequences=sequences,
        anchors=preservation_anchors(
            store, initial, decks.train, before, (initial["version"] + 1) // 2
        ),
    )
    if refit_planner and not attempt:
        # A verified reduction in damage can still improve a losing game.
        # Only the actual unprompted menu may teach this fallback. Never
        # attribute a continuation requiring earlier hints to one command.
        reductions = [
            r
            for r in labels
            if r["parent"] == 0
            and r["prefer_forced"]
            and r["better_stars"] > 0
            and not r.get("heads_only")
        ]
        if reductions:
            attempt = await asyncio.to_thread(propose, store, defence[2], reductions)
        else:
            report["status"] = "no_targets"
    if not attempt:
        return
    fit, key = attempt
    revision["fit"] = fit
    if refit_planner:
        require(
            fit["source"] == defence[2]
            and fit["output"] == key
            and fit["changed"] == (key != defence[2]),
            "Unbound planner refit",
        )
        report["fit"] = fit
        if not fit["changed"]:
            report["status"] = "no_change"
        elif key == feedback["plan"]:
            _refit_score(report, trial, "already_checked", store)
    if not fit["changed"] or key == feedback["plan"]:
        return
    # Keep the original set of claimed rescues as the target. An easier
    # win elsewhere cannot substitute for every lost rescue.
    await _transfer(store, pool, initial, dict(feedback, plan=key), decks, controls)
    checked = initial["transfer"]
    require(store.json(checked["compared"])[0] == before, "Changed post-update baseline")
    if refit_planner:
        status = "forward_rejected" if checked["qualified"] else "transfer_rejected"
        _refit_score(report, checked, "accepted" if checked["accepted"] else status, store)
    if checked["accepted"]:
        if trial:
            checked["original"] = trial
        student.pop("next_pairs", None)
        student.update(initial)
    elif trial:
        revision["transfer"] = checked
    else:
        # Keep a rejected post-update proposal out of the parent curriculum
        # branch election. There was no original local winner to fork from.
        report["transfer"] = checked


async def _transfer(store, pool, student, feedback, decks, controls):
    """The teacher used an older snapshot. Check the real combination with no hints."""
    team = student["team"]
    changed = feedback["plan"] != team[4]
    entries = store.json(feedback["panel"])
    allowed = set(feedback["allowed"])
    require(
        len(entries) == len(allowed) and {e["card"]["family"] for e in entries} == allowed,
        "Wrong transfer panel",
    )
    original = store.json(feedback["baseline"])
    source = store.json(feedback["outcomes"])
    old = store.json(feedback["prior"]) if "prior" in feedback else {}
    require(
        original.keys() == source.keys() == allowed and old.keys() < allowed, "Wrong source panel"
    )
    before = {}
    after = {}

    async def compare(e):
        c = e["card"]
        require(c["split"] == "train", "Non-training planner check")
        f = c["family"]
        if changed and "safety" in student:
            # The guard plays the selected side again on the same TRAIN
            # start. Give each side its own pool key so the exact match
            # can be reused whichever planner survives the transfer gate.
            before[f], trial = await asyncio.gather(
                pool.run(dict(card=c, mode="match"), e["actor"] + team[2:]),
                pool.run(dict(card=c, mode="match"), e["actor"] + team[2:4] + [feedback["plan"]]),
            )
        elif changed:
            before[f], trial = await pool.run(
                dict(card=c, mode="match", pair=True),
                e["actor"] + team[2:] + team[2:4] + [feedback["plan"]],
            )
        else:
            trial = before[f] = await pool.run(dict(card=c, mode="match"), e["actor"] + team[2:])
        after[f] = dict(free=trial)

    # Both checks use the same frozen heads and proposed planner. Wait for
    # every delayed veto before deciding whether to install that planner.
    work = [asyncio.create_task(compare(e)) for e in entries]
    delayed_check = asyncio.create_task(delayed_wins(store, pool, student, decks, feedback["plan"]))
    try:
        await asyncio.gather(*work, delayed_check)
    finally:
        for task in [*work, delayed_check]:
            task.cancel()
        await asyncio.gather(*work, delayed_check, return_exceptions=True)
    scheduled, delayed = delayed_check.result()
    fresh = set(feedback.get("fresh", allowed - old.keys()))
    require(fresh and fresh <= allowed - old.keys(), "Invalid fresh transfer set")
    metrics = plan.panel_score(before, after, fresh)
    head_scores = plan.panel_score(original, {f: dict(free=r) for f, r in before.items()}, fresh)
    original_wins = {f for f in allowed if original[f]["stars"] == 0}
    dropped = {f for f in original_wins if before[f]["stars"] != 0}
    unsafe = {
        f
        for f in allowed
        if (f in original_wins or before[f]["stars"] == 0) and after[f]["free"]["stars"] != 0
    }
    unsafe.update(t["family"] for t in delayed if t["before"] == 0 and t["after"] != 0)
    saves = {f for f in allowed if original[f]["stars"] and source[f]["free"]["stars"] == 0}
    # A newer policy/value can already win with the original planner. Only
    # count a win if the paired current student actually needed the new plan.
    kept = sum(before[f]["stars"] in (1, 2, 3) and after[f]["free"]["stars"] == 0 for f in saves)
    strict = feedback.get("preserve_wins", False)
    qualified = (
        changed and metrics["eligible"] and (not saves or kept > 0) and not (strict and unsafe)
    )
    forward = None
    if qualified:
        forward = await forward_check(store, pool, student, feedback, decks, controls)
    accepted = qualified and forward["accepted"]
    if accepted:
        team[4] = feedback["plan"]
    # Protect the learner's optimizer chain independently of the tournament.
    # Revisit lost TRAIN wins on the next phase. Archived challenges already
    # have a separate recheck queue. Never call these families fresh again.
    retry = set(feedback.get("reviewed", []))
    actual = {f: after[f]["free"] if accepted else before[f] for f in allowed}
    missing = {f for f in (original_wins | retry | saves) - old.keys() if actual[f]["stars"] != 0}
    held = {f: e for e in entries if actual[(f := e["card"]["family"])]["stars"] == 0}
    waiting = []
    for key in feedback.get("waiting", []):
        entry = store.json(key)
        win = held.get(entry["card"]["family"])
        if not win or win["actor"] != entry["actor"] or win["card"] != entry["card"]:
            waiting.append(key)
    if feedback.get("guard_replay"):
        # A waiting review against a different actor remains live. Guard
        # losses have their own queue even when the ordinary review is busy.
        missing_for_queue = missing - {store.json(k)["card"]["family"] for k in waiting}
    else:
        missing_for_queue = missing
    student["win_review"] = waiting + [
        store.put_json(e) for e in entries if e["card"]["family"] in missing_for_queue
    ]
    # Keep delayed checks outside the discovery and transfer score. An
    # unfinished replay needs another look but is not a confirmed loss.
    # A guard retry has only the position and opponent. Its scheduled
    # counterpart may still carry an earlier line, hence a different key.
    queued = {store.json(k)["card"]["family"] for k in student["win_review"]}
    for row in delayed:
        row["actual"] = row["after"] if accepted else row["before"]
        if row["actual"] != 0 and row["family"] not in queued:
            student["win_review"].append(row["entry"])
            queued.add(row["family"])
    wins = [e for e in entries if (f := e["card"]["family"]) in fresh and actual[f]["stars"] == 0]
    wins.sort(key=lambda e: original[e["card"]["family"]]["stars"] == 0)
    age = student.get("offset", 0) + student["version"]
    student["scheduled_wins"] = scheduled + [
        dict(age=age, entry=store.put_json(e)) for e in wins[:2]
    ]
    student["head_check"] = dict(
        metrics=head_scores,
        prior_wins=len(original_wins),
        dropped=sorted(f for f in dropped if before[f]["stars"] is not None),
        unresolved=sorted(f for f in dropped if before[f]["stars"] is None),
        reviewed=sorted(retry),
        restored=sorted(retry - missing),
        delayed=delayed,
        pending=len(student["win_review"]),
        compared=store.put_json(before),
    )
    if not changed:
        return
    student["transfer"] = dict(
        metrics,
        unsafe_wins=sorted(unsafe),
        source_saves=len(saves),
        lost_saves=sorted(
            f for f in saves if before[f]["stars"] != 0 and after[f]["free"]["stars"] != 0
        ),
        already_won=sum(before[f]["stars"] == 0 for f in saves),
        unsettled_before=sum(before[f]["stars"] is None for f in saves),
        kept=kept,
        qualified=qualified,
        forward=forward,
        proposed=feedback["plan"],
        accepted=accepted,
        compared=store.put_json([before, after]),
    )
