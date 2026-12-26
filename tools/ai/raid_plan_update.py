"""Propose a native compact plan from verified sibling rollouts.

An update is a challenger. The caller must play it independently, including
the ordinary wins it could lose. Model selection never uses the loss here.
"""

import math
from collections import Counter
from contextlib import closing
from itertools import pairwise

if __package__:
    from .raid_continuations import MAX_REPLY
else:
    from raid_continuations import MAX_REPLY

MAX_ROWS = 4096
MAX_OFFERS = 64000


def examples(rows):
    if not isinstance(rows, list) or len(rows) > MAX_ROWS:
        raise ValueError("Too many planner rows")
    result = []
    seen = set()
    rechecked = set()
    # A new comparison can reverse an earlier one on exactly the same two
    # inputs. Full trajectories may have different digests even at that fork.
    for r in rows:
        menu, p, n = r["menu"], r["positive"], r["negative"]
        if not (
            r["split"] == "train"
            and r["verified"] is True
            and r["via_followup"] is False
            and r["source"] in ("direct", "pupil")
            and isinstance(r["family"], str)
            and r["family"].strip()
            and type(r["reply"]) is int
            and 1 <= r["reply"] <= MAX_REPLY
            and type(r["better_stars"]) is type(r["worse_stars"]) is int
            and 0 <= r["better_stars"] < r["worse_stars"] <= 3
            and isinstance(menu, list)
            and 2 <= len(menu) <= 128
            and all(
                len(x) == 161 and all(type(z) in (float, int) and math.isfinite(z) for z in x)
                for x in menu
            )
            and all(type(j) is int and 0 <= j < len(menu) for j in (p, n))
            and menu[p] == r["x_better"] != r["x_worse"] == menu[n]
            and all(
                isinstance(r[k], str) and len(r[k]) == 64 for k in ("stock_digest", "branch_digest")
            )
            and r["stock_digest"] != r["branch_digest"]
        ):
            raise ValueError("Unverified or malformed planner example")
        if r["source"] == "pupil":
            prefix = r.get("prefix")
            if not (
                r["better_stars"] == 0
                and r["prefer_forced"] is True
                and isinstance(prefix, list)
                and all(type(i) is int and 0 <= i < r["reply"] - 1 for i in prefix)
                and prefix == sorted(set(prefix))
            ):
                raise ValueError("Invalid pupil comparison")
            rechecked.add(_pair_key(r))
    for r in rows:
        if r["source"] == "direct" and rechecked and _pair_key(r) in rechecked:
            continue
        key = (r["family"], r["reply"], r["stock_digest"], r["branch_digest"])
        if key not in seen:
            seen.add(key)
            result.append(r)
    return result


def _pair_key(row):
    a, b = tuple(row["x_better"]), tuple(row["x_worse"])
    return row["family"], row["reply"], min(a, b), max(a, b)


def head_targets(eligible, direct, allowed, *, fresh=None):
    """Export pupil labels from this check and sibling labels from this fork.

    The historical planner replay bank must never enter a policy/value update.
    Pass fresh separately when allowed also includes rechecked archive families.
    """
    if __package__:
        from .raid_continuations import training_pair
    else:
        from raid_continuations import training_pair

    fresh = allowed if fresh is None else fresh
    if (
        not fresh <= allowed
        or any(
            r["source"] != "pupil" or r["family"] not in allowed or r.get("recovered")
            for r in eligible
        )
        or any(r["source"] != "direct" or r["family"] not in fresh for r in direct)
    ):
        raise ValueError("Unverified or out-of-batch training pair")
    return [training_pair(r) for r in examples(eligible + direct)]


def review_targets(results, allowed):
    """Rebuild head targets only from this snapshot's unprompted sibling checks."""
    if not results.keys() <= allowed:
        raise ValueError("Unregistered review family")
    rows = []
    for family, trial in results.items():
        row = trial.get("comparison")
        if row is None:
            continue
        attempt = trial.get("redirect") or {}
        before, after = trial["free"], attempt.get("after", {})
        reply = trial["first_pivot"] + 1 if trial["exact"] else trial["free_matched"] + 1
        low, high = row["better_stars"], row["worse_stars"]
        won = before["stars"] == 0
        if not (
            row["source"] == "direct"
            and row["parent"] == 0
            and row["family"] == family
            and row["reply"] == attempt.get("reply") == reply
            and trial["frontier"] is None
            and trial["status"] != "verified"
            and won == (trial["status"] == "free_win")
            and (not won or not trial["forced"])
            and (not trial["exact"] or won)
            and before["stop"] == after.get("stop") == "terminal"
            and before["digest"] == row["stock_digest"]
            and after.get("digest") == row["branch_digest"]
            and type(before["stars"]) is type(after.get("stars")) is int
            and after["stars"] > 0
            and sorted((before["stars"], after["stars"])) == [low, high]
            and row["prefer_forced"] is (after["stars"] < before["stars"])
        ):
            raise ValueError("Mismatched review evidence")
        rows.append(row)
    return head_targets([], rows, allowed, fresh=results.keys())


def _batch(current, bank, base, historic):
    """Reserve capacity for fresh comparisons and trim the oldest replay first."""
    # The policy can learn to nominate an absent command. The compact ranker
    # cannot select it until it actually enters a student's menu.
    bank = [r for r in bank if not r.get("heads_only")]
    active = [r for r in bank if r["family"] in base]
    replay = [r for r in bank if r["family"] not in base and r["family"] not in historic]
    # The probed historic families have a new, on-policy result. Their old
    # labels are invalid even if the current check did not supply a new one.
    rows = current + active
    width = max((len(t["menu"]) for t in rows), default=0)
    if len(rows) > MAX_ROWS or len(rows) * width > MAX_OFFERS:
        raise ValueError("Too many current planner targets")
    for t in reversed(replay):
        size = max(width, len(t["menu"]))
        if len(rows) == MAX_ROWS:
            break
        if size * (len(rows) + 1) <= MAX_OFFERS:
            rows.append(dict(t, rehearsal=True))
            width = size
    return examples(rows)


def weights(rows):
    """Normalize within each family, then across families. Prioritize decisive evidence."""
    count = Counter(r["family"] for r in rows)
    mass = []
    for r in rows:
        low, high = r["better_stars"], r["worse_stars"]
        priority = high - low + 6 * (low == 0) + 2 * (high == 3)
        mass.append(priority * (2 if r["source"] == "pupil" else 1) / count[r["family"]])
    # A growing archive should not dilute a new decision indefinitely.
    # Cap replay at the total weight of all current evidence.
    fresh = sum(w for r, w in zip(rows, mass, strict=True) if not r.get("rehearsal"))
    old = sum(mass) - fresh
    if old > fresh > 0:
        mass = [
            w * fresh / old if r.get("rehearsal") else w for r, w in zip(rows, mass, strict=True)
        ]
    total = sum(mass)
    return [v / total for v in mass]


def route_check(routes, data):
    """Score only the first proposal with the original policy, value and actor.

    Each prefix ends in a verified TRAIN comparison. A changed early choice
    invalidates the static estimate, even when the final action ranks first.
    This is a snapshot selection rule. Only free games can accept a proposal.
    """
    if not routes:
        return lambda score: (0, 0)
    import torch

    lookup = {
        (r["family"], r["reply"], r["branch_digest"]): r
        for r in data
        if r["source"] == "direct"
        and r["verified"] is True
        and r["split"] == "train"
        and r["parent"] == 0
        and not r.get("rehearsal")
        and r["prefer_forced"]
        and r["better_stars"] == 0
    }
    choices = []
    stops = []
    seen = set()
    for path in routes:
        family, reply = path["family"], path["reply"]
        final = lookup.get((family, reply, path["branch_digest"]))
        prefix = path["prefix"]
        if family in seen or final is None or not len(prefix) < reply <= MAX_REPLY:
            raise ValueError("Unverified rescue route")
        seen.add(family)
        choices.extend(prefix)
        stops.append(len(choices))
        choices.append(dict(menu=final["menu"], chosen=final["positive"]))
    width = max(len(t["menu"]) for t in choices)
    if width > 128 or width * len(choices) > MAX_OFFERS:
        raise ValueError("Oversized planner prefix")
    x = torch.zeros((len(choices), width, 161), dtype=torch.float64)
    mask = torch.ones((len(choices), width), dtype=torch.bool)
    for i, t in enumerate(choices):
        n = len(t["menu"])
        if (
            type(t["chosen"]) is not int
            or not 0 <= t["chosen"] < n
            or any(len(row) != 161 for row in t["menu"])
        ):
            raise ValueError("Invalid prefix choice")
        x[i, :n] = torch.tensor(t["menu"], dtype=torch.float32).double()
        mask[i, :n] = False
    if not torch.isfinite(x).all():
        raise ValueError("Nonfinite prefix")
    expected = torch.tensor([t["chosen"] for t in choices])

    def check(score):
        logits = score(x)
        if logits.shape != mask.shape or not torch.isfinite(logits).all():
            raise ValueError("Invalid planner logits")
        picked = logits.masked_fill(mask, -torch.inf).argmax(1)
        misses = (picked != expected).long().cumsum(0)[stops]
        counts = misses - torch.cat([misses.new_zeros(1), misses[:-1]])
        return int((counts == 0).sum()), int((picked[stops] == expected[stops]).sum())

    return check


def menu_choices(rows, selected):
    """Audit the final choice for each pair, including commands outside that pair.

    A menu may supply several comparisons. An outside choice has no outcome
    in this particular comparison, even if another sibling job evaluated it.
    """
    counts = dict(better=0, worse=0, outside_pair=0)
    for row, index in zip(rows, selected, strict=True):
        if type(index) is not int or not 0 <= index < len(row["menu"]):
            raise ValueError("Invalid planner selection")
        if index == row["positive"]:
            counts["better"] += 1
        elif index == row["negative"]:
            counts["worse"] += 1
        else:
            counts["outside_pair"] += 1
    return counts


def propose(parent, rows, *, steps=32, routes=()):
    """Update hidden features as well as output, keeping the native checkpoint schema."""
    data = [r for r in examples(rows) if not r.get("heads_only")]
    stats = dict(
        rows=len(rows), pairs=len(data), changed=False, families=len({r["family"] for r in data})
    )
    if not data:
        return parent, dict(stats, reason="no_verified_comparison")
    import torch

    if __package__:
        from .raid_plan_feedback import _export, _params, _scores
    else:
        from raid_plan_feedback import _export, _params, _scores

    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    device = "cpu"
    params = _params(parent, device)
    (bias,) = parent["output_bias"]
    opt = torch.optim.Adam(params, lr=0.001)
    sample_weights = weights(data)
    stats.update(
        pupil_mass=sum(
            w for r, w in zip(data, sample_weights, strict=True) if r["source"] == "pupil"
        ),
        pupil_rows=sum(r["source"] == "pupil" for r in data),
        off_pivot=sum(bool(r.get("off_pivot")) for r in data),
    )
    mass = torch.tensor(sample_weights, dtype=torch.float64)
    pos = torch.tensor([r["positive"] for r in data])
    neg = torch.tensor([r["negative"] for r in data])
    ids = torch.arange(len(data))
    decisive = torch.tensor([r["better_stars"] == 0 for r in data])
    # Cap allocations before building the padded batch.
    width = max(len(r["menu"]) for r in data)
    if width * len(data) > MAX_OFFERS:
        raise ValueError("Planner batch exceeds the worker memory budget")
    x = torch.zeros((len(data), width, 161), dtype=torch.float64)
    mask = torch.ones((len(data), width), dtype=torch.bool)
    for i, row in enumerate(data):
        size = len(row["menu"])
        x[i, :size] = torch.tensor(row["menu"], dtype=torch.float32).double()
        mask[i, :size] = False

    def logits(tensors):
        return _scores(tensors, x, bias).masked_fill(mask, -torch.inf)

    def cost(y):
        pair = torch.nn.functional.softplus(y[ids, neg] - y[ids, pos])
        logp = y.log_softmax(1)
        # Winning commands must compete with the whole native menu. When
        # only the star count changed, supervise just the tested pair.
        imitation = torch.where(decisive, -logp[ids, pos], pair)
        kl = (prior.exp() * (prior - logp).masked_fill(mask, 0)).sum(1).clamp_min(0)
        return mass @ (0.5 * (pair + imitation) + kl)

    check = route_check(routes, data)
    with torch.no_grad():
        start = logits(params)
        prior = start.log_softmax(1)
        before = best = float(cost(start))
        snapshot = None
        best_reached = -1
        minimum_loss = before
        minimum_reached = 0
    for _ in range(steps):
        opt.zero_grad(set_to_none=True)
        loss = cost(logits(params))
        loss.backward()
        torch.nn.utils.clip_grad_norm_(params, 1.0, error_if_nonfinite=True)
        opt.step()
        with torch.no_grad():
            candidate = logits(params)
            score = float(cost(candidate))
            if not math.isfinite(score) or score >= before - 1e-10:
                continue
            reached, _ = check(lambda x: _scores(params, x, bias))
            if score < minimum_loss:
                minimum_loss, minimum_reached = score, reached
            if reached > best_reached or (reached == best_reached and score < best - 1e-10):
                snapshot = [t.detach().clone() for t in params]
                best, best_reached = score, reached
    if snapshot is None:
        return parent, dict(stats, reason="no_improvement", before=before, after=before)
    with torch.no_grad():
        child = _export(parent, snapshot)
        final = logits(_params(child, device))
        if not torch.equal(final, logits(snapshot)):
            raise ValueError("Native plan export changed logits")
        if routes:
            reached, last = check(lambda x: _scores(snapshot, x, bias))
            stats["route_check"] = dict(
                total=len(routes),
                reached=reached,
                final_choice=last,
                minimum_loss_reached=minimum_reached,
                minimum_loss=minimum_loss,
            )
        stats.update(
            changed=True,
            before=before,
            after=best,
            positive_before=int((start[ids, pos] > start[ids, neg]).sum()),
            positive_after=int((final[ids, pos] > final[ids, neg]).sum()),
            chosen_before=int((start.argmax(1) == pos).sum()),
            chosen_after=int((final.argmax(1) == pos).sum()),
            menu_before=menu_choices(data, start.argmax(1).tolist()),
            menu_after=menu_choices(data, final.argmax(1).tolist()),
            max_logit_delta=float((final - start).masked_fill(mask, 0).abs().max()),
        )
    return child, stats


def score(base, results):
    # Include original wins, even those for which the teacher found no alternative.
    if not base or not base.keys() <= results.keys():
        raise ValueError("Incomplete pupil check")
    pairs = [(r["stars"], results[f]["free"]["stars"]) for f, r in base.items()]
    kept = [(x, y) for x, y in pairs if x is not None and y is not None]
    rescued = sum(x > 0 == y for x, y in kept)
    lost = sum(x == 0 < y for x, y in kept)
    delta = sum(x - y for x, y in kept)
    new_gaps = sum(x is not None and y is None for x, y in pairs)
    return dict(
        paired=len(kept),
        saved=rescued,
        lost=lost,
        stars_saved=delta,
        new_gaps=new_gaps,
        unfinished=sum(y is None for _, y in pairs),
        eligible=bool(kept and not new_gaps and rescued >= lost and delta >= 0),
    )


def panel_score(base, results, fresh):
    """Protect both the entire TRAIN panel and its newly searched subset."""
    if base.keys() != results.keys() or not fresh or not fresh <= base.keys():
        raise ValueError("Invalid planner comparison panel")
    combined = score(base, results)
    current = score({f: base[f] for f in fresh}, results)
    return dict(
        combined,
        combined_eligible=combined["eligible"],
        fresh=current,
        eligible=combined["eligible"] and current["eligible"],
    )


def _frontiers(results):
    """Bind each returned label to the actual paired rollouts for that start."""
    rows = []
    for family, trial in results.items():
        row = trial["frontier"]
        won = trial["status"] == "free_win"
        if (won and (trial["free"]["stars"] != 0 or trial["forced"])) or (
            trial["exact"] and not won
        ):
            raise ValueError("Invalid unassisted win")
        if row is None:
            if trial["status"] == "verified":
                raise ValueError("Missing conditional label")
            continue
        evidence, forced = trial["evidence"], trial["forced"]
        if row.get("redirected"):
            attempt = trial.get("redirect") or {}
            if not (
                trial.get("free_matched") == row["reply"] - 1
                and forced == [row["reply"] - 1]
                and attempt.get("reply") == row["reply"]
                and len(evidence) == 1
                and attempt.get("after") == evidence[0]["after"]
            ):
                raise ValueError("Unbound alternative at first divergence")
        if not (
            trial["status"] == "verified"
            and trial["free"]["stars"] != 0
            and not trial["exact"]
            and row["family"] == family
            and row["source"] == "pupil"
            and forced == row["prefix"] + [row["reply"] - 1]
            and [e["reply"] - 1 for e in evidence] == forced
            and evidence[0]["before"] == trial["free"]
            and all(a["after"] == b["before"] for a, b in pairwise(evidence))
            and evidence[-1]["before"]["stop"] == evidence[-1]["after"]["stop"] == "terminal"
            and evidence[-1]["before"]["stars"] == row["worse_stars"]
            and evidence[-1]["after"]["stars"] == row["better_stars"] == 0
            and evidence[-1]["before"]["digest"] == row["stock_digest"]
            and evidence[-1]["after"]["digest"] == row["branch_digest"]
        ):
            raise ValueError("Mismatched conditional evidence")
        rows.append(row)
    return rows


def _repairs(original, challenger, baseline, checked):
    """Keep repairs inside this planner fit. Free outcomes and teacher lines are unchanged."""
    rows = []
    for family, trial in checked.items():
        if "recovery" not in trial:
            continue
        record = trial["recovery"]
        before = trial["free"]
        attempts = record["attempts"]
        if not (
            original != challenger
            and record["reference"] == original
            and record["planner"] == challenger
            and baseline[family]["stars"] == 0
            and baseline[family]["stop"] == "terminal"
            and before["stop"] == "terminal"
            and before["stars"] in (1, 2, 3)
            and trial["frontier"] is None
            and len({a["reply"] for a in attempts}) == len(attempts) <= 4
            and all(type(a["reply"]) is int and 1 <= a["reply"] <= MAX_REPLY for a in attempts)
        ):
            raise ValueError("Unbound planner recovery")
        row = record.get("label")
        if row is None:
            continue
        if not (
            row["family"] == family
            and row["source"] == "pupil"
            and row.get("recovered") is True
            and row["prefix"] == []
            and not row.get("heads_only")
            and row["stock_digest"] == before["digest"]
            and row["worse_stars"] == before["stars"]
            and any(
                a["reply"] == row["reply"]
                and a["after"]["stop"] == "terminal"
                and a["after"]["stars"] == 0
                and a["after"]["digest"] == row["branch_digest"]
                for a in attempts
            )
        ):
            raise ValueError("Unverified recovery label")
        rows.append(row)
    return examples(rows)


def _demonstrated(row, trial):
    # A new winning continuation may depart from the teacher later. Rehearse
    # only decisions up to that divergence, strictly after the last prompt.
    if (
        row.get("recovered")
        or row.get("redirected")
        or trial["status"] not in ("free_win", "verified")
    ):
        return False
    last_prompt = trial["forced"][-1] + 1 if trial["forced"] else 0
    return last_prompt < row["reply"] <= trial["matched"]


def curriculum_steps(original, base, historic, pivots, bank, *, max_depth=5, fresh=None):
    """Produce updates and rechecks, returning the best safe TRAIN candidate.

    A fit request (step, source, targets) expects (stats, output). A check
    request (step, output) expects (results, digest) for the same panel.
    """
    fresh = base.keys() if fresh is None else set(fresh)
    if (
        not fresh
        or not fresh <= base.keys()
        or not 1 <= max_depth <= 5
        or not base
        or set(base).intersection(historic)
        or not set(pivots) <= set(base)
        or any(r["source"] != "direct" for r in bank)
    ):
        raise ValueError("Invalid training panel")
    current = _frontiers(historic)
    budget = {f: len(p) for f, p in pivots.items()}
    budget.update({f: len(v["forced"]) for f, v in historic.items() if v["frontier"]})
    initial = {
        f: dict(free=x, exact=False, status="original", frontier=None) for f, x in base.items()
    }
    initial.update(historic)
    baseline = {f: t["free"] for f, t in initial.items()}
    best = original
    retained = []
    best_step = 0
    best_outcomes = initial
    best_rank = (0,) * 8
    history = []
    source = original
    # Fresh chains enter through their final direct decision. Old lines enter
    # only through rechecked sibling results for this policy, value and plan.
    for step in range(1, max_depth + 1):
        targets = _batch(current, bank, base, historic)
        stats, out = yield step, source, targets
        if not stats["changed"]:
            history.append(dict(fit=stats, step=step))
            break
        checked, digest = yield step, out
        if set(checked) != set(initial):
            raise ValueError("Pupil check changed the comparison panel")
        frontiers = _frontiers(checked)
        repairs = _repairs(original, out, baseline, checked)
        metric = panel_score(baseline, checked, fresh)
        solved = sum(v["status"] == "free_win" for v in checked.values())
        exact = sum(v["exact"] for v in checked.values())
        # Shorter assisted prefixes break ties, never count as real wins.
        progress = sum(
            budget[f] - len(v["forced"])
            for f, v in checked.items()
            if f in budget and v["status"] == "verified"
        )
        record = dict(
            suffix_progress=progress,
            fit=stats,
            step=step,
            results=metric,
            solved=solved,
            exact=exact,
            off_pivot=sum(bool(t.get("off_pivot")) for t in frontiers),
            alternative_checks=sum("redirect" in v for v in checked.values()),
            alternative_rescues=sum(bool(t.get("redirected")) for t in frontiers),
            recovery_checks=sum(
                len(v["recovery"]["attempts"]) for v in checked.values() if "recovery" in v
            ),
            recovery_labels=len(repairs),
            checked_routes=sum("free_matched" in v for v in checked.values()),
            lost_before_first_pivot=sum(
                "free_matched" in v
                and v["free"]["stars"] in (1, 2, 3)
                and v["free_matched"] < v["first_pivot"]
                for v in checked.values()
            ),
            outcomes=digest,
            status=dict(Counter(t["status"] for t in checked.values())),
        )
        history.append(record)
        # Compare with the fixed parent. A loss caused by this planner can never
        # disappear by excluding a newly unfinished attack from the comparison.
        rank = (
            metric["saved"] - metric["lost"],
            metric["stars_saved"],
            metric["fresh"]["saved"] - metric["fresh"]["lost"],
            metric["fresh"]["stars_saved"],
            solved - sum(t["status"] == "free_win" for t in historic.values()),
            exact - sum(t["exact"] for t in historic.values()),
            progress,
            1,
        )
        # A dropped comparison must be independently reverified before it
        # can enter a later pass again. Never resurrect it from an old table.
        demonstrated = [r for r in current if _demonstrated(r, checked[r["family"]])]
        if metric["eligible"] and rank > best_rank:
            best = out
            best_step = step
            best_rank = rank
            best_outcomes = checked
            retained = demonstrated
        # Rebuild targets every time. Never keep a conditional label whose
        # continuation the current student no longer executes.
        current = frontiers + repairs
        if not current:
            break
        current.extend(demonstrated)
        source = out
    eligible = _frontiers(best_outcomes)
    return best, best_step, best_outcomes, history, eligible + retained, len(retained)


def curriculum(original, base, historic, pivots, bank, fit_step, check_step, *, max_depth=5):
    """Drive the curriculum with synchronous fit and check callbacks."""
    steps = curriculum_steps(original, base, historic, pivots, bank, max_depth=max_depth)
    with closing(steps):
        response = None
        while True:
            try:
                request = steps.send(response)
            except StopIteration as done:
                return done.value
            callback = fit_step if len(request) == 3 else check_step
            response = callback(*request)


async def curriculum_async(
    original, base, historic, pivots, bank, fit_step, check_step, *, max_depth=5, fresh=None
):
    """Allow actors to collect other starts while the planner waits for a check."""
    steps = curriculum_steps(
        original, base, historic, pivots, bank, max_depth=max_depth, fresh=fresh
    )
    with closing(steps):
        response = None
        while True:
            try:
                request = steps.send(response)
            except StopIteration as done:
                return done.value
            callback = fit_step if len(request) == 3 else check_step
            response = await callback(*request)
