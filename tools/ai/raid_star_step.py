"""Learn verified reductions in conceded stars without labelling defeats as wins.

Each proposal starts from a fresh native trace. A correction can tighten a
previous star limit, or graduate that start to the win bank. The optimizer
only supplies a candidate. Free games determine the next TRAIN state.
"""

import asyncio
import json
import math

from .raid_continuations import MAX_REPLY, check_course
from .raid_flow.decks import check_card, geometry
from .raid_flow.forks import _decision
from .raid_flow.panels import score
from .raid_flow.store import encode, fingerprint, require
from .raid_horizon import MAX_REPLIES
from .raid_plan_update import MAX_OFFERS


def _moves(frames, *, pivot=None, source=None, sources=None):
    """Use the original menu at each explicitly rechecked decision."""
    require(len(frames) <= MAX_REPLIES, "Trace exceeds the native horizon")
    require(sources is None or pivot is None and source is None, "Ambiguous intervention")
    if sources is None:
        sources = {} if pivot is None else {pivot: source}
    require(all(0 <= i < len(frames) for i in sources), "Missing intervention")
    moves = []
    for i, frame in enumerate(frames):
        require(
            frame["reply"] == i + 1 and (frame["stock"] != frame["played"]) == (i in sources),
            "Missing reply or unexpected intervention",
        )
        root = sources.get(i, frame)
        offers = (root.get("plan") or {}).get("offers", [])
        if len(offers) < 2:
            require(i not in sources, "No alternative in the original menu")
            continue
        actions = [o["action"] for o in offers]
        require(
            actions.count(frame["played"]) == actions.count(frame["stock"]) == 1
            and max(offers, key=lambda x: x["logit"])["action"] == frame["stock"],
            "Unverified native decision",
        )
        moves.append(
            (
                [o["inputs"] for o in offers],
                actions.index(frame["stock"]),
                actions.index(frame["played"]),
            )
        )
    return moves


def demonstration(free, branch, index, *, suffix):
    """Return one objective for a whole sibling comparison, not a reward per turn."""
    return _path(free, branch, index, suffix=suffix, companion=False)


def _path(free, branch, index, *, suffix, companion):
    old, before = free
    goal, after = branch
    require(
        type(index) is int and 0 <= index < MAX_REPLY and type(suffix) is bool,
        "Invalid intervention",
    )
    if companion:
        require(suffix and 0 <= score(goal) == score(old), "Unverified companion outcome")
    else:
        require(0 <= score(goal) < score(old), "No settled improvement")
    require(all(t["stock"] == t["played"] for t in before), "Intervened baseline")
    source, forced = _decision(before, after, index)
    require(source["reply"] == index + 1, "Invalid source reply")
    check_course(source, forced)
    moves = _moves(after, pivot=index, source=source)
    if not suffix:
        # Keep every decision required to reach the intervention. The rest
        # of the game has already been checked for a second intervention.
        end = next(i for i, (_, a, b) in enumerate(moves) if a != b)
        moves = moves[: end + 1]
    return moves


def menu_key(menu):
    """Compare the exact ordered planner inputs after native float32 rounding."""
    import numpy as np

    x = np.asarray(menu, dtype=np.float32)
    require(x.ndim == 2 and x.shape[1] == 161 and np.isfinite(x).all(), "Bad planner menu")
    # Native inference cannot distinguish signed zero.
    return (x + np.float32(0)).tobytes()


def _conflicts(rows):
    # One deterministic scorer cannot pick two winners for the same input.
    # Only changed choices can contradict a decision made by the parent.
    changed = {}
    for menu, old, target in rows:
        if old != target:
            changed.setdefault(menu_key(menu), set()).add(target)
    if changed:
        for menu, _, target in rows:
            winners = changed.get(menu_key(menu))
            if winners is not None:
                winners.add(target)
    return sum(len(winners) > 1 for winners in changed.values())


def _same_probability(p, q):
    return 0 <= p <= 1 and 0 <= q <= 1 and abs(p - q) <= 8 * max(math.ulp(p), math.ulp(q))


def _same_frame(a, b):
    """Only native softmax probabilities may differ by a few ULPs between CPUs."""
    if a == b:
        return True
    if a.keys() != b.keys():
        return False
    if a.get("attack_prediction") != b.get("attack_prediction"):
        x, y = a["attack_prediction"], b["attack_prediction"]
        if not (
            x
            and y
            and len(x) == len(y) == 4
            and all(_same_probability(p, q) for p, q in zip(x, y, strict=True))
        ):
            return False
        b = dict(b, attack_prediction=x)
        if a == b:
            return True
    left, right = a.get("plan"), b.get("plan")
    if not left or not right or dict(a, plan=None) != dict(b, plan=None):
        return False
    if dict(left, offers=None) != dict(right, offers=None):
        return False
    x, y = left["offers"], right["offers"]
    if len(x) != len(y):
        return False
    for u, v in zip(x, y, strict=True):
        if u == v:
            continue
        if "prior" not in u or "prior" not in v or dict(u, prior=None) != dict(v, prior=None):
            return False
        if not _same_probability(u["prior"], v["prior"]):
            return False
    return True


def _fit(parent, rows, *, steps, device, allow_partial=False):
    """Enforce chosen-vs-rival margins, using only real (unpadded) offers."""
    import torch

    from .raid_plan_feedback import _export, _params, _scores

    n = sum(len(menu) for menu, _, _ in rows)
    require(
        n > 0
        and all(
            2 <= len(menu) <= 128
            and all(len(x) == 161 for x in menu)
            and all(type(i) is int and 0 <= i < len(menu) for i in (old, new))
            for menu, old, new in rows
        ),
        "Invalid batch",
    )
    report = dict(
        decisions=len(rows), offers=n, corrections=sum(a != b for _, a, b in rows), changed=False
    )
    require(report["corrections"] > 0, "No correction")
    if n > MAX_OFFERS:
        # A long continuation can exceed the batch limit. Never truncate
        # protected paths or allocate the oversized GPU tensor.
        for menu, _, _ in rows:
            menu_key(menu)
        return parent, dict(report, steps=0, reason="offer_limit", limit=MAX_OFFERS)
    conflicts = _conflicts(rows)
    if conflicts:
        return parent, dict(report, steps=0, conflicts=conflicts)
    x = (
        torch.tensor([x for menu, _, _ in rows for x in menu], dtype=torch.float32)
        .to(device)
        .double()
    )
    require(torch.isfinite(x).all().item(), "Nonfinite inputs")
    best, rival, prior, offsets = [], [], [], []
    base = 0
    for menu, old, new in rows:
        for i in range(len(menu)):
            if i != new:
                best.append(base + new)
                rival.append(base + i)
                prior.append(base + old)
                offsets.append(base + i if i != old else base + new)
        base += len(menu)
    win, other, stock, against = [
        torch.tensor(v, device=device) for v in (best, rival, prior, offsets)
    ]
    params = _params(parent, device)

    def scores(p):
        return _scores(p, x, parent["output_bias"][0])

    def correct(z, a, b):
        # The first maximum wins a tie.
        return (z[a] > z[b]) | ((z[a] == z[b]) & (a < b))

    initial = scores(params).detach()
    require(
        torch.isfinite(initial).all().item() and correct(initial, stock, against).all().item(),
        "Native menu disagrees with current weights",
    )
    target = torch.where(stock == win, (initial[win] - initial[other]).clamp(0, 0.02) * 0.5, 0.02)
    opt = torch.optim.Adam(params, lr=0.0005, foreach=False)
    # Only the repair pass can request a partial fit. Each unsatisfied
    # correction costs at least one pair, so anything below this bound
    # actually implements one or more requested changes.
    best_missed = report["corrections"]
    partial = None
    for step in range(1, steps + 1):
        if step in (513, 897):
            opt.param_groups[0]["lr"] *= 0.25
        z = scores(params)
        deficit = (target - (z[win] - z[other])).relu().square()
        loss = deficit.sum() + deficit.max() + 1e-6 * (z - initial).square().sum()
        opt.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(params, 1.0, error_if_nonfinite=True)
        opt.step()
        if step % 8 and step != steps:
            continue
        with torch.no_grad():
            missed = int((~correct(scores(params), win, other)).sum())
            if not missed:
                child = _export(parent, params)
                require(
                    correct(scores(_params(child, device)), win, other).all().item(),
                    "Export changed planner decisions",
                )
                return child, dict(report, changed=True, steps=step, violations=0)
            if allow_partial and missed < best_missed:
                best_missed = missed
                partial = step, [p.detach().clone() for p in params]
    if partial is not None:
        chosen, params = partial
        child = _export(parent, params)
        exported = scores(_params(child, device)).detach()
        require(
            torch.isfinite(exported).all().item()
            and int((~correct(exported, win, other)).sum()) == best_missed,
            "Export changed partial planner fit",
        )
        return child, dict(
            report, changed=True, steps=steps, selected_step=chosen, violations=best_missed
        )
    return parent, dict(report, steps=steps, violations=missed)


def _starts(store, state, lessons, excluded, *, fresh=()):
    model = state["model"]
    starts = {}
    layouts = set(excluded)
    cards = {}

    def add(entry, limit, lesson):
        card = store.json(entry["card"])
        check_card(card, "train", balance=5)
        family = card["family"]
        actor = entry["actor"]
        require(len(actor) == 2 and all(isinstance(k, str) for k in actor), "Missing opponent")
        # An identical deployment can have different outcomes against two
        # opponents. It still belongs to just one family and one split.
        if family in cards:
            require(cards[family] == entry["card"], "Changed deployment for a known family")
        else:
            keys = {family, geometry(card["position"])}
            require(not keys.intersection(layouts), "Excluded or repeated layout")
            layouts.update(keys)
            cards[family] = entry["card"]
        key = (family, tuple(actor))
        if key in starts:
            prev = starts[key]
            require(
                lesson
                and not prev["lesson"]
                and (prev["limit"] > 0 or lesson.get("companion") is True),
                "Repeated start",
            )
            prev["lesson"] = lesson
            return
        starts[key] = dict(card=card, actor=actor, key=entry["card"], limit=limit, lesson=lesson)

    for e in state["bank"]:
        add(e, 0, None)
    for e in state.get("saves", []):
        require(type(e["limit"]) is int and e["limit"] in (1, 2, 3), "Invalid star limit")
        add(e, e["limit"], None)
    for e in fresh:
        add(e, 3, None)
    for e in lessons:
        require(
            e["team"][2:] == model and type(e["reply"]) is int and 1 <= e["reply"] <= MAX_REPLY,
            "Stale or invalid lesson",
        )
        add(dict(card=e["card"], actor=e["team"][:2]), 3, e)
    return list(starts.values())


async def protect(store, pool, state, fresh, *, excluded, concurrency=4, keep_losses=False):
    """Keep the current result on additional TRAIN starts before the next update.

    Record the actual baseline, without crediting it as a new improvement.
    With keep_losses, retain three-star losses for search and require a
    terminal replay. Unfinished games remain explicit in the evidence.
    """
    require(
        len(state["model"]) == 3
        and type(concurrency) is int
        and 1 <= concurrency <= 23
        and type(keep_losses) is bool,
        "Invalid protection request",
    )
    starts = _starts(store, state, [], excluded, fresh=fresh)
    limit = asyncio.Semaphore(concurrency)

    async def measure(e):
        task = dict(card=e["card"], mode="branch", steps=["plan_trace"] * MAX_REPLY, teacher=None)
        async with limit:
            goal, frames = await pool.run(task, e["actor"] + state["model"])
        _moves(frames)
        return dict(card=e["key"], actor=e["actor"], goal=goal)

    async with asyncio.TaskGroup() as group:
        prior = len(state["bank"]) + len(state.get("saves", []))
        tasks = [group.create_task(measure(e)) for e in starts[prior:]]
    evidence = [t.result() for t in tasks]
    bank, saves = list(state["bank"]), list(state.get("saves", []))
    for record in evidence:
        result = score(record["goal"])
        start = dict(card=record["card"], actor=record["actor"])
        if result == 0:
            bank.append(start)
        elif result in (1, 2) or (keep_losses and result == 3):
            saves.append(dict(start, limit=result))
    return dict(
        previous=fingerprint(state), evidence=evidence, state=dict(state, bank=bank, saves=saves)
    )


async def advance(
    store,
    pool,
    state,
    lessons,
    *,
    excluded,
    suffix=True,
    steps=1024,
    device="cpu",
    concurrency=4,
    complete_paths=False,
):
    """Propose and recheck a single step. The caller commits the returned state.

    A lesson names a TRAIN card key, the current five weights, one-based
    reply and a legal alternative. No actor, search or validation data
    from another snapshot can substitute for the live comparison.
    """
    model = state["model"]
    require(
        len(model) == 3
        and lessons
        and type(suffix) is bool
        and type(complete_paths) is bool
        and type(steps) is int
        and 1 <= steps <= 1024
        and type(concurrency) is int
        and 1 <= concurrency <= 23,
        "Invalid step",
    )
    planner = json.loads(store.get(model[-1]))
    starts = _starts(store, state, lessons, excluded)
    limit = asyncio.Semaphore(concurrency)

    async def play(e, weights, steps=None, *, continue_path=False):
        task = dict(
            card=e["card"], mode="branch", steps=steps or ["plan_trace"] * MAX_REPLY, teacher=None
        )
        async with limit:
            team = e["actor"] + weights
            game = await pool.run(task, team)
            if not (complete_paths and continue_path and len(game[1]) == MAX_REPLY):
                return game
            extended = await pool.run(dict(task, full_trace=True), team)
            require(
                extended[0] == game[0]
                and len(extended[1]) >= MAX_REPLY
                and all(
                    _same_frame(a, b) for a, b in zip(extended[1][:MAX_REPLY], game[1], strict=True)
                ),
                "Long trace changed the original trajectory",
            )
            return extended

    async def prepare(e):
        lesson = e["lesson"]
        free = await play(e, model, continue_path=not lesson and e["limit"] < 3)
        goal, frames = free
        require(0 <= score(goal) <= e["limit"], "Previous result no longer holds")
        path = _moves(frames)
        if not lesson:
            # Keep these starts for reanalysis without imitating a total defeat.
            return goal, goal, path if score(goal) < 3 else []
        i = lesson["reply"] - 1
        require(i < len(frames), "Unreachable decision")
        frame = frames[i]
        actions = [o["action"] for o in (frame.get("plan") or {}).get("offers", [])]
        action = lesson["action"]
        require(action != frame["stock"] and actions.count(action) == 1, "Unverified alternative")
        steps = ["plan_trace"] * MAX_REPLY
        steps[i] = dict(offer=dict(stock=frame["stock"], action=action))
        alt = await play(e, model, steps, continue_path=suffix)
        require(
            i < len(alt[1]) and alt[1][i]["played"] == action,
            "Simulator changed the requested action",
        )
        companion = lesson.get("companion", False)
        require(type(companion) is bool, "Invalid companion")
        moves = _path(free, alt, i, suffix=suffix, companion=companion)
        menu, _, target = next(x for x in moves if x[1] != x[2])
        e["choice"] = e["key"], menu_key(menu), target
        if score(alt[0]) == 3:
            # The other opponent supplies the strict improvement. A tied
            # total loss only requires a terminal outcome in the free game.
            moves = []
        return goal, alt[0], moves

    async def batch(fn):
        async with asyncio.TaskGroup() as group:
            jobs = [group.create_task(fn(e)) for e in starts]
        return [t.result() for t in jobs]

    evidence = await batch(prepare)
    improvements = {e["choice"] for e in starts if e["lesson"] and not e["lesson"].get("companion")}
    require(
        all(e["choice"] in improvements for e in starts if e["lesson"]),
        "Companion requires a strict improvement on the same deployment, menu and choice",
    )
    child, stats = await asyncio.to_thread(
        _fit, planner, [m for _, _, path in evidence for m in path], steps=steps, device=device
    )
    candidate = model[:2] + [store.put(encode(child))] if stats["changed"] else model

    async def check(e):
        goal, frames = await play(e, candidate)
        _moves(frames)
        return goal

    outcomes = await batch(check) if stats["changed"] else [g for g, _, _ in evidence]
    updated = dict(model=candidate, bank=[], saves=[])
    trials = []
    accepted = True
    for e, (original, target, _), goal in zip(starts, evidence, outcomes, strict=True):
        result = score(goal)
        ok = 0 <= result <= score(target)
        accepted &= ok
        start = dict(card=e["key"], actor=e["actor"])
        trials.append(dict(start, original=original, target=target, goal=goal, passed=ok))
        if result == 0:
            updated["bank"].append(start)
        elif ok:
            updated["saves"].append(dict(start, limit=result))
    return dict(
        previous=fingerprint(state),
        lessons=fingerprint(lessons),
        suffix=suffix,
        candidate=candidate,
        stats=stats,
        trials=trials,
        accepted=accepted,
        state=updated if accepted else state,
    )
