"""Propose a native compact plan from verified sibling rollouts.

An update is a challenger. The caller must play it independently, including
the ordinary wins it could lose. Model selection never uses the loss here.
"""

import math
from collections import Counter


def examples(rows):
    if not isinstance(rows, list) or len(rows) > 4096:
        raise ValueError("Too many planner rows")
    result = []
    seen = set()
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
            and 1 <= r["reply"] <= 40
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
        key = (r["family"], r["reply"], r["stock_digest"], r["branch_digest"])
        if key not in seen:
            seen.add(key)
            result.append(r)
    return result


def weights(rows):
    """Normalize within each family, then across families. Prioritize decisive evidence."""
    count = Counter(r["family"] for r in rows)
    mass = []
    for r in rows:
        low, high = r["better_stars"], r["worse_stars"]
        priority = high - low + 6 * (low == 0) + 2 * (high == 3)
        mass.append(priority * (2 if r["source"] == "pupil" else 1) / count[r["family"]])
    total = sum(mass)
    return [v / total for v in mass]


def propose(parent, rows, *, steps=32):
    """Update hidden features as well as output, keeping the native checkpoint schema."""
    data = examples(rows)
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
    mass = torch.tensor(weights(data), dtype=torch.float64)
    pos = torch.tensor([r["positive"] for r in data])
    neg = torch.tensor([r["negative"] for r in data])
    ids = torch.arange(len(data))
    decisive = torch.tensor([r["better_stars"] == 0 for r in data])
    # Cap allocations before building the padded batch.
    width = max(len(r["menu"]) for r in data)
    if width * len(data) > 64000:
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

    with torch.no_grad():
        start = logits(params)
        prior = start.log_softmax(1)
        before = best = float(cost(start))
        snapshot = None
    for _ in range(steps):
        opt.zero_grad(set_to_none=True)
        loss = cost(logits(params))
        loss.backward()
        torch.nn.utils.clip_grad_norm_(params, 1.0, error_if_nonfinite=True)
        opt.step()
        with torch.no_grad():
            candidate = logits(params)
            score = float(cost(candidate))
            if math.isfinite(score) and score < best - 1e-10:
                snapshot = [t.detach().clone() for t in params]
                best = score
    if snapshot is None:
        return parent, dict(stats, reason="no_improvement", before=before, after=before)
    with torch.no_grad():
        child = _export(parent, snapshot)
        final = logits(_params(child, device))
        if not torch.equal(final, logits(snapshot)):
            raise ValueError("Native plan export changed logits")
        stats.update(
            changed=True,
            before=before,
            after=best,
            positive_before=int((start[ids, pos] > start[ids, neg]).sum()),
            positive_after=int((final[ids, pos] > final[ids, neg]).sum()),
            chosen_before=int((start.argmax(1) == pos).sum()),
            chosen_after=int((final.argmax(1) == pos).sum()),
            max_logit_delta=float((final - start).masked_fill(mask, 0).abs().max()),
        )
    return child, stats


def score(base, results):
    # Compare ALL fresh starts, including original wins, before looking at suffix progress.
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


def curriculum(original, base, historic, pivots, bank, fit_step, check_step, *, max_depth=5):
    """Use fresh checks after each proposal, returning the best safe TRAIN candidate.

    The callbacks separate model updates and native rollouts from the learning
    rule so that the rule can be checked without starting either. All proposal
    checks must cover the exact same panel of starts and opponents.
    """
    if (
        not 1 <= max_depth <= 5
        or not base
        or set(base).intersection(historic)
        or not set(pivots) <= set(base)
    ):
        raise ValueError("Invalid training panel")
    current = [r["frontier"] for r in historic.values() if r["frontier"]]
    initial = {
        f: dict(free=x, exact=False, status="original", frontier=None) for f, x in base.items()
    }
    initial.update(historic)
    best = original
    proven = {}
    retained = []
    best_step = 0
    best_outcomes = initial
    best_rank = (0, 0, 0, 0, 0, 0)
    history = []
    source = original
    # Fresh chains enter through their final direct decision. Old lines enter
    # only through rechecked sibling results for this policy, value and plan.
    for step in range(1, max_depth + 1):
        targets = examples(current + bank)
        stats, out = fit_step(step, source, targets)
        if not stats["changed"]:
            history.append(dict(fit=stats, step=step))
            break
        checked, digest = check_step(step, out)
        if set(checked) != set(initial):
            raise ValueError("Pupil check changed the comparison panel")
        metric = score(base, checked)
        solved = sum(v["status"] == "free_win" for v in checked.values())
        exact = sum(v["exact"] for v in checked.values())
        # Shorter assisted prefixes break ties, never count as real wins.
        progress = sum(
            len(pivots[f]) - len(v["forced"])
            for f, v in checked.items()
            if f in pivots and v["status"] == "verified"
        )
        record = dict(
            suffix_progress=progress,
            fit=stats,
            step=step,
            results=metric,
            solved=solved,
            exact=exact,
            outcomes=digest,
            status=dict(Counter(t["status"] for t in checked.values())),
        )
        history.append(record)
        # Compare with the fixed parent. A loss caused by this planner can never
        # disappear by excluding a newly unfinished attack from the comparison.
        rank = (
            metric["saved"] - metric["lost"],
            metric["stars_saved"],
            solved - sum(t["status"] == "free_win" for t in historic.values()),
            exact,
            progress,
            1,
        )
        for label in current:
            proven[label["family"], label["reply"]] = label
        # Rehearse a previously verified suffix while adding an earlier move.
        # Drop it immediately if the new continuation wins a different way.
        demonstrated = []
        for (f, reply), row in proven.items():
            trial = checked[f]
            if trial["exact"] or (trial.get("suffix_exact") and reply > trial["frontier"]["reply"]):
                demonstrated.append(row)
        if metric["eligible"] and rank > best_rank:
            best = out
            best_step = step
            best_rank = rank
            best_outcomes = checked
            retained = [row for row in demonstrated if row["family"] in base]
        # Rebuild targets every time. Never keep a conditional label whose
        # continuation the current student no longer executes.
        current = [v["frontier"] for v in checked.values() if v["frontier"]]
        if not current:
            break
        current.extend(demonstrated)
        source = out
    eligible = [r["frontier"] for f, r in best_outcomes.items() if f in base and r["frontier"]]
    return best, best_step, best_outcomes, history, eligible + retained, len(retained)
