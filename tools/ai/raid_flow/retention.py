"""Measure preference changes at three points on exactly the same TRAIN comparisons."""

from collections import Counter

from .store import fingerprint, require


def gap(key, policy, value, x):
    if key.startswith("value"):
        from ..train_raid_line_value import contrast_margin

        return contrast_margin(value(x), stars=key.endswith("_stars"))
    # A previous v10 champion may still be playing while a v11 student trains.
    # Its action features are the exact prefix of each contextual observation.
    if x.shape[-1] == 113 and policy.hidden.in_features == 105:
        x = x[..., :105]
    logits = policy(x).squeeze(-1)
    return logits[:, 0] - logits[:, 1]


def preferences(policy, value, batches):
    import torch

    with torch.no_grad():
        result = {}
        for k, (x, _) in batches.items():
            z = gap(k, policy, value, x)
            require(torch.isfinite(z).all().item(), "Invalid comparison margin")
            result[k] = z.tolist()
            if k.startswith("value"):
                # The search prices stars with the map's payout table and the
                # option to cash out. A change in the raw contrast can disappear.
                from ..train_raid_line_value import honor_margin

                score = honor_margin(value(x), x)
                require(torch.isfinite(score).all().item(), "Invalid native payoff margin")
                result[k.replace("value", "honor", 1)] = score.tolist()
        return result


def movement(before, after, end):
    """Counts are per comparison, never independent wins or played games."""
    result = Counter()
    for x, y, z in zip(before, after, end, strict=True):
        result.update(
            comparisons=1,
            before=x > 0,
            after=y > 0,
            end=z > 0,
            gained=x <= 0 < y,
            lost=y <= 0 < x,
            kept_gains=x <= 0 < y and z > 0,
            ties_at_end=z == 0,
        )
    return result


def direct_groups(rows):
    """Audit rescue visibility and reversals on the unassisted path separately."""
    from ..raid_continuations import training_pair

    groups = dict(
        all=[],
        rescue_visited=[],
        rescue_unvisited=[],
        free_rescue=[],
        free_hold=[],
        prevent_third=[],
        save_third=[],
    )
    for r in rows:
        require(r["source"] == "direct", "Archive in direct comparison")
        pair = training_pair(r)
        groups["all"].append(pair)
        if r.get("parent") == 0:
            if r["better_stars"] == 0:
                groups["free_rescue" if r["prefer_forced"] else "free_hold"].append(pair)
            elif r["worse_stars"] == 3:
                # Both lines lose. Distinguish reducing damage from preserving
                # an existing defence against a worse alternative.
                groups["save_third" if r["prefer_forced"] else "prevent_third"].append(pair)
        if r["prefer_forced"] and r["better_stars"] == 0:
            # The last compact planner feature is the fraction of root visits.
            share = r["x_better"][-1]
            require(0 <= share <= 1, "Invalid native visit share")
            groups["rescue_visited" if share else "rescue_unvisited"].append(pair)
    return groups


def discovery_labels(feedback, seen, labels):
    """Keep deliberate retraining out of the first-encounter comparison."""
    reviewed = set(feedback.get("reviewed", ()))
    fresh = set(feedback.get("fresh", ()))
    require(reviewed <= seen and not fresh & seen, "Invalid discovery history")
    new = [r for r in labels if r["family"] not in reviewed]
    require(not any(t["family"] in seen for t in new), "Repeated discovery family")
    if "fresh" in feedback:
        require(all(t["family"] in fresh for t in new), "Unknown discovery family")
    return new


def direct_review(store, row, train, start, end, totals):
    """Compare the starting, discovery and last networks on identical fork inputs.

    Discovery is before the first optimizer update on these families. The
    final snapshot has seen the examples and measures fit only.
    """
    import json

    from ..raid_plan_update import examples
    from .learner import contrasts, networks

    feedback = store.find(f"plans/{(row['version'] + 1) // 2}")
    require(fingerprint(feedback) == row["feedback"], "Mismatched planner report")
    source = store.find(f"students/{feedback['version']}")
    require(fingerprint(source) == feedback["parent"], "Mismatched discovery checkpoint")
    seen = {t["family"] for t in store.json(source["memory"])}
    labels = discovery_labels(feedback, seen, examples(store.json(feedback["direct"])))
    discovery = networks([json.loads(store.get(k)) for k in source["team"][2:4]], "defence", "cpu")
    for group, rows in direct_groups(labels).items():
        if not rows:
            continue
        batches, _ = contrasts(rows, train, "cpu")
        base, prior, last = [preferences(*net, batches) for net in (start, discovery, end)]
        for key in base:
            counts = totals.setdefault(group, {}).setdefault(key, Counter())
            for x, y, z in zip(base[key], prior[key], last[key], strict=True):
                counts.update(comparisons=1, start=x > 0, discovery=y > 0, end=z > 0)


def review(store, version, latest, trial, train):
    """Pure CPU forward pass. No effect on nominations, training or validation."""
    import json

    from .learner import contrasts, networks

    candidates = dict(latest=latest, trial=trial)
    models = {}
    totals = {name: {} for name in candidates}
    totals["direct"] = {}
    for i in range(1, version + 1):
        row = store.find(f"students/{i}")
        changes = row["updates"].get("defence", {}).get("margins")
        if not changes:
            continue
        before, after = changes
        pairs, _ = contrasts(store.json(row["comparisons"]), train, "cpu")

        for name, team in candidates.items():
            if name not in models:
                models[name] = networks(
                    [json.loads(store.get(k)) for k in team[2:4]], "defence", "cpu"
                )
            final = preferences(*models[name], pairs)
            require(before.keys() == after.keys() == final.keys(), "Missing training contrast")
            for key, vals in final.items():
                counts = totals[name].setdefault(key, Counter())
                counts.update(movement(before[key], after[key], vals))
        if "start" not in models:
            start = store.find("students/0")["team"]
            models["start"] = networks(
                [json.loads(store.get(k)) for k in start[2:4]], "defence", "cpu"
            )
        if row["feedback"] != fingerprint(None):
            direct_review(store, row, train, models["start"], models["latest"], totals["direct"])
    return totals
