"""Read independent defence searches without mixing in the controller's original visits."""

import hashlib
import math
from collections import Counter


def _features(x):
    return (
        isinstance(x, list)
        and len(x) in (105, 113)
        and x[104] == 0
        and all(type(v) in (float, int) and math.isfinite(v) for v in x)
    )


def _teacher(frame):
    target = frame["search_target"]
    if not isinstance(target, dict):
        raise ValueError("Missing defence search target")
    if "menu_seeds" in target:
        raise ValueError("Diagnostic menu visits cannot supervise the policy")
    inputs, visits = target.get("inputs"), target.get("visits")
    budget = target.get("budget")
    if (
        type(budget) is not int
        or budget < 1
        or not isinstance(visits, list)
        or not visits
        or any(type(n) is not int or n < 0 for n in visits)
        or sum(visits) != budget
    ):
        raise ValueError("Invalid teacher visit budget")
    legal = frame.get("legal")
    if (
        not isinstance(inputs, list)
        or len(inputs) != len(visits)
        or type(legal) is not int
        or legal < len(visits)
        or (legal > 1 and len(visits) < 2)
        or not all(_features(x) for x in inputs)
        or any(x[105:] != inputs[0][105:] for x in inputs)
    ):
        raise ValueError("Invalid native defence candidates")
    # Older compressed targets used the first unvisited actions. Their inclusion
    # probabilities cannot be reconstructed, so do not train on them.
    indices = target.get("source_indices")
    if (
        type(target.get("legal")) is not int
        or target["legal"] != legal
        or not isinstance(indices, list)
        or len(indices) != len(visits)
        or any(type(i) is not int or not 0 <= i < legal for i in indices)
        or indices != sorted(set(indices))
    ):
        raise ValueError("Missing or invalid sampled defence action indices")
    stock, baseline = target.get("stock_index"), target.get("baseline_index")
    selected = target.get("selected_index")
    for name, i in (("stock", stock), ("baseline", baseline), ("selected", selected)):
        if type(i) is not int or not 0 <= i < len(visits) or visits[i] == 0:
            raise ValueError(f"Missing teacher visit to {name} action")
    if frame.get("stock") is None or frame.get("policy_inputs") != inputs[stock]:
        raise ValueError("Teacher stock does not match the recorded decision")
    # All nominated commands were visited. Each zero is sampled uniformly
    # from the entire complement and carries the same inverse inclusion weight.
    sampled = visits.count(0)
    unvisited = legal - (len(visits) - sampled)
    limit = target.get("negative_limit", 3)
    if type(limit) is not int or limit not in (3, 32) or sampled != min(limit, unvisited):
        raise ValueError("Incomplete sample of unvisited defence actions")
    return inputs, visits, stock, baseline, selected, sampled / unvisited if unvisited else 1.0


def extract(games):
    """Return family-labelled policy roots and counts over sampled, nontrivial decisions."""
    search = []
    budgets = Counter()
    stats = dict(
        frames=0,
        unsampled=0,
        single_action=0,
        prior_known=0,
        prior_unvisited=0,
        teacher_unvisited=0,
        teacher_stock_once=0,
        teacher_stock_visits=0,
        baseline_disagrees=0,
        teacher_prefers_other=0,
        teacher_disagrees=0,
        teacher_returns_to_baseline=0,
        teacher_keeps_override=0,
        teacher_third_choice_after_override=0,
        teacher_new_action=0,
        visits=0,
        visited_actions=0,
    )
    for game in games:
        family = game.get("family")
        if (
            not isinstance(family, str)
            or not family.strip()
            or game.get("split", "train") != "train"
        ):
            raise ValueError("Expected a training family")
        for frame in game["frames"]:
            stats["frames"] += 1
            if frame.get("stock") != frame.get("played"):
                raise ValueError("Expected uninterrupted stock decisions")
            if "search_target" not in frame:
                key = "single_action" if frame.get("legal") == 1 else "unsampled"
                stats[key] += 1
                continue
            inputs, visits, stock, baseline, selected, inclusion = _teacher(frame)
            if len(visits) == 1:
                stats["single_action"] += 1
                continue
            # A zero in the earlier controller search is useful diagnostic evidence.
            # Only the independent search distribution supplies the learning target.
            if "visits" in frame:
                prior = frame["visits"]
                if type(prior) is not int or prior < 0:
                    raise ValueError("Invalid prior visit count")
                stats["prior_known"] += 1
                stats["prior_unvisited"] += prior == 0
            stats["teacher_unvisited"] += visits[stock] == 0
            stats["teacher_stock_once"] += visits[stock] == 1
            stats["teacher_stock_visits"] += visits[stock]
            stats["baseline_disagrees"] += stock != baseline
            # Partition planner overrides. When stock == baseline a new teacher
            # choice is still a disagreement, but it says nothing about overrides.
            if stock != baseline:
                stats["teacher_keeps_override"] += selected == stock
                stats["teacher_third_choice_after_override"] += selected not in (stock, baseline)
            # Keep the strict visit comparison separate. The native selector
            # breaks ties by mean value and can prioritize a proven solution.
            stats["teacher_prefers_other"] += visits[stock] < max(visits)
            if selected != stock:
                stats["teacher_disagrees"] += 1
                if selected == baseline:
                    stats["teacher_returns_to_baseline"] += 1
                else:
                    stats["teacher_new_action"] += 1
            budget = sum(visits)
            stats["visits"] += budget
            stats["visited_actions"] += sum(n > 0 for n in visits)
            budgets[str(budget)] += 1
            search.append((family, inputs, visits, inclusion))
    stats.update(roots=len(search), families=len({r[0] for r in search}), budgets=dict(budgets))
    return search, stats


def _uncertainty(frame):
    p = frame["attack_prediction"]
    if (
        len(p) != 4
        or not all(math.isfinite(x) and 0 <= x <= 1 for x in p)
        or abs(sum(p) - 1) > 1e-4
    ):
        raise ValueError("Invalid four-star prediction")
    if (
        type(frame["legal"]) is not int
        or frame["legal"] < 1
        or type(frame["visits"]) is not int
        or frame["visits"] < 0
    ):
        raise ValueError("Invalid defence search telemetry")
    if frame["legal"] < 2:
        return -math.inf
    win = 4 * p[0] * (1 - p[0]) if frame["inputs"][119] == 0 else 0
    stars = 1 - sum(x * x for x in p)
    breadth = min(1.0, math.log2(frame["legal"]) / 8)
    confidence = min(1.0, frame["visits"] / 24)
    return 2 * win + stars + 0.25 * breadth - 0.25 * confidence


def allocate(candidates, budget, *, extra=512, seed="depth", explore=0.0):
    """Allocate extra visits to uncertain forks before observing branch outcomes.

    Input pairs contain a stable ID and stock telemetry. Keep a reproducible
    exploratory fraction and leave the underlying live controller unchanged.
    """
    if (
        not 0 <= explore <= 1
        or type(extra) is not int
        or extra <= 0
        or type(budget) is not int
        or budget < 0
    ):
        raise ValueError("Invalid visit budget")
    scores = {}
    for key, frame in candidates:
        if not isinstance(key, str) or not key or key in scores:
            raise ValueError("Missing or repeated candidate ID")
        scores[key] = _uncertainty(frame)

    def tie(key):
        return hashlib.sha256((seed + key).encode()).digest()

    eligible = [k for k, s in scores.items() if math.isfinite(s)]
    n = min(budget // extra, len(eligible))
    sample = set(sorted(eligible, key=tie)[: int(n * explore)])
    remaining = sorted((k for k in eligible if k not in sample), key=lambda k: (-scores[k], tie(k)))
    selected = sample | set(remaining[: n - len(sample)])
    return {k: extra if k in selected else 0 for k in scores}
