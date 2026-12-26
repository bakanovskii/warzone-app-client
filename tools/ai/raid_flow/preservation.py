"""Fit recovered commands without changing the decisions along verified TRAIN wins."""

import asyncio
import json

from .. import raid_continuations as lines
from .. import raid_horizon
from .. import raid_plan_update as plan
from . import forks
from .store import encode, require


async def winning_path(pool, entry, defence, trial, repair):
    """Verify the actual winning suffix before constraining any of its choices."""
    card = entry["card"]
    family = card["family"]
    require(card["split"] == "train", "Preservation requires a TRAIN card")
    team = entry["actor"] + defence
    steps = ["plan_trace"] * lines.MAX_REPLY

    async def trace():
        return await pool.run(
            dict(mode="branch", card=card, steps=steps.copy(), teacher=None, full_trace=True), team
        )

    free, root = await trace()
    require(free == trial["free"], "Wrong preservation baseline")
    pivot = None
    outcome, path = free, root
    if repair:
        require(
            repair["family"] == family
            and repair["recovered"]
            and repair["prefix"] == []
            and repair["stock_digest"] == free["digest"]
            and trial["recovery"]["planner"] == defence[2],
            "Stale recovery path",
        )
        pivot = repair["reply"] - 1
        require(0 <= pivot < len(root), "Missing intervention")
        frame = root[pivot]
        menu = frame["plan"]["offers"]
        require([o["inputs"] for o in menu] == repair["menu"], "Changed recovery menu")
        action = menu[repair["positive"]]["action"]
        steps[pivot] = dict(offer=dict(stock=frame["stock"], action=action))
        outcome, path = await trace()
        a, b = forks._decision(root, path, pivot)
        require(
            b["played"] == action != a["stock"] and outcome["digest"] == repair["branch_digest"],
            "Changed winning continuation",
        )
        lines.check_course(a, b)

    require(
        lines._stars(outcome) == 0 and len(path) <= raid_horizon.MAX_REPLIES, "Missing verified win"
    )
    items = []
    for i, frame in enumerate(path):
        require(
            frame["reply"] == i + 1 and (frame["played"] != frame["stock"]) == (i == pivot),
            "Unexpected prompt in winning path",
        )
        if i == pivot:
            items.append(dict(menu=repair["menu"], chosen=repair["positive"], fix=True))
            continue
        offers = (frame.get("plan") or {}).get("offers", [])
        if len(offers) < 2:
            continue
        pos = max(range(len(offers)), key=lambda j: offers[j]["logit"])
        require(offers[pos]["action"] == frame["stock"], "Invalid winning action")
        items.append(dict(menu=[o["inputs"] for o in offers], chosen=pos, fix=False))
    return dict(family=family, team=team, digest=outcome["digest"], items=items)


async def sequence_moves(pool, entry, defence, free):
    """Recheck a whole TRAIN line. A preparatory action gets no individual payoff."""
    from .. import raid_star_step as stars

    card, line = entry["card"], entry["line"]
    pivots, refs = line["pivots"], line["frames"]
    require(
        card["split"] == "train"
        and len(entry["actor"]) == 2
        and lines._stars(free[0]) in (1, 2, 3)
        and lines._stars(line["teacher"]) == 0
        and 2 <= len(pivots) <= lines.MAX_DEPTH
        and all(type(i) is int and 0 <= i < lines.MAX_REPLY for i in pivots)
        and pivots == sorted(set(pivots))
        and len(refs) == pivots[-1] + 1,
        "Invalid winning sequence",
    )
    team = entry["actor"] + defence
    steps = ["plan_trace"] * lines.MAX_REPLY
    sources = {}
    path = free[1]
    for i in pivots:
        require(i < len(path), "Winning sequence ended before the pivot")
        frame = path[i]
        action = refs[i]["played"]
        offers = (frame.get("plan") or {}).get("offers", [])
        if not any(o["action"] == action for o in offers):
            # A teacher-only offer cannot become a planner training target.
            return None
        require(action != frame["stock"], "Redundant winning intervention")
        steps[i] = dict(offer=dict(stock=frame["stock"], action=action))
        task = dict(mode="branch", card=card, steps=steps.copy(), full_trace=True, teacher=None)
        if sources:
            task["trace_pivots"] = [*sources, i]
        result, branch = await pool.run(task, team)
        a, b = forks._decision(path, branch, i)
        require(
            b["played"] == action
            and all(
                f["reply"] == k + 1 and (f["played"] != f["stock"]) == (k in sources or k == i)
                for k, f in enumerate(branch)
            )
            and all(
                all(
                    actual.get(k) == ref.get(k)
                    for k in ("attack", "played", "after", "line_course")
                )
                for actual, ref in zip(branch[: i + 1], refs[: i + 1], strict=True)
            ),
            "Changed winning sequence",
        )
        lines.check_course(a, b)
        sources[i] = a
        path = branch
    require(result == line["teacher"], "Winning suffix changed")
    return stars._moves(path, sources=sources)


def _direct_fixes(baseline, direct):
    fixes = {}
    for r in direct:
        if (
            r["parent"] == 0
            and r["prefer_forced"]
            and r["better_stars"] == 0
            and not r.get("heads_only")
        ):
            f = r["family"]
            require(
                r["source"] == "direct"
                and r["verified"]
                and r["split"] == "train"
                and not r["via_followup"]
                and baseline[f]["digest"] == r["stock_digest"]
                and baseline[f]["stars"] == r["worse_stars"],
                "Unbound winning path",
            )
            fixes.setdefault(f, r)
    return fixes


async def _replay(pool, entry, defence, baseline, row, *, chain=False, saved=False):
    from .. import raid_star_step as stars

    card = entry["card"]
    require(card["split"] == "train", "Non-training path")
    team = entry["actor"] + defence
    steps = ["plan_trace"] * lines.MAX_REPLY
    free = await pool.run(
        dict(mode="branch", card=card, steps=steps.copy(), teacher=None, full_trace=True),
        team,
    )
    if saved:
        # The playing defence may be different. Recheck the raw
        # parent and never promote an old loss to a winning label.
        stars_now = lines._stars(free[0])
        if stars_now is None or stars_now > entry.get("limit", 0):
            return []
        return stars._moves(free[1])
    require(free[0] == baseline, "Changed winning path source")
    if chain:
        return await sequence_moves(pool, entry, defence, free)
    if row is None:
        return stars._moves(free[1])
    i = row["reply"] - 1
    require(0 <= i < min(len(free[1]), lines.MAX_REPLY), "Unreachable rescue")
    frame = free[1][i]
    offers = frame["plan"]["offers"]
    require([o["inputs"] for o in offers] == row["menu"], "Changed rescue menu")
    action = offers[row["positive"]]["action"]
    steps[i] = dict(offer=dict(stock=frame["stock"], action=action))
    branch = await pool.run(
        dict(mode="branch", card=card, steps=steps, teacher=None, full_trace=True), team
    )
    require(
        branch[0]["digest"] == row["branch_digest"] and lines._stars(branch[0]) == 0,
        "Changed winning continuation",
    )
    return stars.demonstration(free, branch, i, suffix=True)


async def prepare_rescue(pool, entry, defence, out, limit):
    """Start only replays already required by the first preservation fit.

    Pool.run retains each full trace under its exact task and team. The fit
    reads these through the normal checked path, in panel order. Stock wins
    and anchors must wait until we know whether the panel has any rescue.
    """
    family = entry["card"]["family"]
    stock = out["stock"]
    row = _direct_fixes({family: stock}, out["labels"]).get(family)
    line = out["line"]
    chain = bool(not row and line and len(line["pivots"]) >= 2)
    if row or chain:
        async with limit:
            await _replay(pool, dict(entry, line=line), defence, stock, row, chain=chain)


async def direct_paths(
    store,
    pool,
    entries,
    defence,
    baseline,
    direct,
    *,
    sequences=(),
    anchors=(),
    retries=None,
    device="cpu",
):
    """Fit complete rescues and keep decisions on independently replayed wins."""
    from .. import raid_star_step as stars

    fixes = _direct_fixes(baseline, direct)
    # A queued regression can already be in the archive and therefore
    # bypass the fresh fork. Reprove its current, unconditional comparison
    # with the same suffix checks. Never relabel it as a new discovery.
    for r in plan._frontiers(retries or {}):
        if r["prefix"] or r.get("heads_only"):
            continue
        f = r["family"]
        require(
            r["prefer_forced"]
            and r["verified"]
            and r["split"] == "train"
            and not r["via_followup"]
            and f not in fixes
            and baseline[f] == retries[f]["free"],
            "Unbound planner retry",
        )
        fixes[f] = r
    chains = {e["card"]["family"]: e for e in sequences}
    require(
        len(chains) == len(sequences)
        and chains.keys() <= baseline.keys()
        and all(e in entries for e in chains.values()),
        "Unbound winning sequence",
    )
    if not fixes and not chains:
        return None
    # A verified one-command improvement already suffices for this family.
    chains = {f: e for f, e in chains.items() if f not in fixes}
    saved = {e["card"]["family"] for e in anchors}
    require(
        len(saved) == len(anchors) and saved.isdisjoint(baseline),
        "Duplicate preservation start",
    )
    limit = asyncio.Semaphore(4)

    async def collect(entry):
        card = entry["card"]
        f = card["family"]
        row = fixes.get(f)
        if f not in saved and f not in chains and row is None and baseline[f]["stars"] != 0:
            return []
        async with limit:
            return await _replay(
                pool, entry, defence, baseline.get(f), row, chain=f in chains, saved=f in saved
            )

    starts = [*entries, *anchors]
    paths = await asyncio.gather(*(collect(t) for t in starts))
    learned = [
        t
        for t, path in zip(starts, paths, strict=True)
        if t["card"]["family"] in chains and path is not None
    ]
    if not fixes and not learned:
        return None
    data = [item for path in paths if path for item in path]
    expected = len(fixes) + sum(len(t["line"]["pivots"]) for t in learned)
    require(sum(a != b for _, a, b in data) == expected, "Missing rescue")
    parent = defence[2]
    child, stats = await asyncio.to_thread(
        stars._fit, json.loads(store.get(parent)), data, steps=1024, device=device
    )
    key = store.put(encode(child)) if stats["changed"] else parent
    return dict(
        stats,
        source=parent,
        output=key,
        full_paths=True,
        targets=store.put_json(list(fixes.values())),
        sequences=store.put_json(learned),
        retained=sum(bool(path) for path in paths) - len(learned) - len(fixes),
    ), key


def fit(parent, games, *, steps=256, device="cpu"):
    """Use a margin on the changed move, and preserve half the old margin elsewhere.

    Count a path only if every observed decision agrees. The actual arena
    still selects models, including moves beyond the recorded horizon.
    """
    import torch

    from ..raid_plan_feedback import _export, _params, _scores

    require(
        type(steps) is int
        and 1 <= steps <= 1024
        and len({g["family"] for g in games}) == len(games)
        and all(sum(t["fix"] for t in g["items"]) <= 1 for g in games),
        "Invalid fit",
    )
    data = [item for game in games for item in game["items"]]
    sizes = [len(g["items"]) for g in games if g["items"]]
    n = len(data)
    width = max((len(t["menu"]) for t in data), default=0)
    stats = dict(changed=False, paths=len(sizes), decisions=n)
    if not n or n * width > plan.MAX_OFFERS:
        return parent, dict(stats, reason="empty_or_oversized_paths")
    x = torch.zeros((n, width, 161), dtype=torch.float32)
    mask = torch.ones((n, width), dtype=torch.bool)
    for i, item in enumerate(data):
        k = len(item["menu"])
        require(
            2 <= k <= 128
            and type(item["chosen"]) is int
            and 0 <= item["chosen"] < k
            and type(item["fix"]) is bool
            and all(len(row) == 161 for row in item["menu"]),
            "Invalid trajectory decision",
        )
        x[i, :k] = torch.tensor(item["menu"], dtype=torch.float32)
        mask[i, :k] = False
    require(torch.isfinite(x).all().item(), "Nonfinite trajectory")
    x, mask = x.to(device), mask.to(device)
    choice = torch.tensor([t["chosen"] for t in data], device=device)
    repair = torch.tensor([t["fix"] for t in data], device=device)
    ids = torch.arange(n, device=device)
    others = mask.clone()
    others[ids, choice] = True
    stops = torch.tensor(sizes, device=device).cumsum(0) - 1
    kept = torch.tensor(
        [not any(t["fix"] for t in g["items"]) for g in games if g["items"]], device=device
    )
    bias = parent["output_bias"][0]

    def logits(params, features=x):
        return _scores(params, features, bias).masked_fill(mask, -torch.inf)

    def margin(z):
        return z[ids, choice] - z.masked_fill(others, -torch.inf).max(1).values

    def count(z):
        errors = (z.argmax(1) != choice).long().cumsum(0)[stops]
        previous = torch.cat((errors.new_zeros(1), errors[:-1]))
        intact = errors == previous
        return int(intact.sum()), int(errors[-1]), bool(intact[kept].all())

    params = [v.detach().float().requires_grad_() for v in _params(parent, device)]
    with torch.no_grad():
        original = logits(params)
        target = torch.where(repair, 0.03, margin(original).clamp(0, 0.02) * 0.5)
        source = logits(_params(parent, device), x.double())
        require(
            torch.equal(source.argmax(1) != choice, repair), "Winning paths disagree with source"
        )
        initial = count(source)
        best = (initial[0], -initial[1], 0.0)
        stats.update(paths_before=initial[0], corrections=initial[1])
        selected = None
    opt = torch.optim.Adam(params, lr=0.0005, foreach=False)
    for step in range(steps + 1):
        if step in (512, 896):
            opt.param_groups[0]["lr"] = 0.00012 if step == 512 else 0.000035
        opt.zero_grad(set_to_none=True)
        z = logits(params)
        drift = (z - original).masked_fill(mask, 0).square().sum()
        loss = (target - margin(z)).relu().square().sum() + 1e-6 * drift
        if step and (step % 8 == 0 or step == steps):
            with torch.no_grad():
                complete, errors, safe = count(z)
                rank = (complete, -errors, -float(drift))
                if safe and rank > best:
                    best = rank
                    selected = _export(parent, params)
                    stats["step"] = step
        if step == steps:
            break
        loss.backward()
        torch.nn.utils.clip_grad_norm_(params, 1.0, error_if_nonfinite=True)
        opt.step()
    if selected is not None:
        with torch.no_grad():
            complete, errors, safe = count(logits(_params(selected, device), x.double()))
            stats.update(paths_after=complete, errors=errors)
            if safe and complete > initial[0]:
                return selected, dict(stats, changed=True)
    return parent, dict(stats, reason="no_additional_path")


async def propose(store, pool, entries, defence, checked, targets):
    """One dedicated recovery pass. Fresh forks are re-evaluated in the next free games."""
    repairs = {r["family"]: r for r in targets if r.get("recovered")}
    limit = asyncio.Semaphore(4)

    async def collect(entry):
        f = entry["card"]["family"]
        if f in repairs or checked[f]["free"]["stars"] == 0:
            async with limit:
                return await winning_path(pool, entry, defence, checked[f], repairs.get(f))
        return None

    paths = await asyncio.gather(*(collect(entry) for entry in entries))
    games = [g for g in paths if g]
    require(len(repairs) == sum(t["fix"] for g in games for t in g["items"]), "Missing repair")
    source = defence[2]
    child, stats = await asyncio.to_thread(fit, json.loads(store.get(source)), games)
    key = store.put(encode(child)) if stats["changed"] else source
    return dict(
        stats,
        source=source,
        output=key,
        paths_key=store.put_json(games),
        targets=store.put_json(list(repairs.values())),
    ), key
