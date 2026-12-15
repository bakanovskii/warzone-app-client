"""Read independent defence searches without mixing in the controller's original visits."""

import math
from collections import Counter


def _features(x):
    return (
        isinstance(x, list)
        and len(x) == 105
        and x[-1] == 0
        and all(type(v) in (float, int) and math.isfinite(v) for v in x)
    )


def _teacher(frame):
    target = frame["search_target"]
    if not isinstance(target, dict):
        raise ValueError("Missing defence search target")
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
    for name, i in (
        ("stock", stock),
        ("baseline", baseline),
        ("selected", target.get("selected_index")),
    ):
        if type(i) is not int or not 0 <= i < len(visits) or visits[i] == 0:
            raise ValueError(f"Missing teacher visit to {name} action")
    if frame.get("stock") is None or frame.get("policy_inputs") != inputs[stock]:
        raise ValueError("Teacher stock does not match the recorded decision")
    # All nominated commands were visited. Each zero is sampled uniformly
    # from the entire complement and carries the same inverse inclusion weight.
    sampled = visits.count(0)
    unvisited = legal - (len(visits) - sampled)
    if sampled != min(3, unvisited):
        raise ValueError("Incomplete sample of unvisited defence actions")
    return inputs, visits, stock, baseline, sampled / unvisited if unvisited else 1.0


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
            inputs, visits, stock, baseline, inclusion = _teacher(frame)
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
            stats["teacher_prefers_other"] += visits[stock] < max(visits)
            budget = sum(visits)
            stats["visits"] += budget
            stats["visited_actions"] += sum(n > 0 for n in visits)
            budgets[str(budget)] += 1
            search.append((family, inputs, visits, inclusion))
    stats.update(roots=len(search), families=len({r[0] for r in search}), budgets=dict(budgets))
    return search, stats
