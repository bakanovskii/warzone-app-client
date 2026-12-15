"""Select recent, disjoint development cohorts before measuring candidate performance."""

from itertools import islice


def defence_window(cohorts, *, excluded, minimum=20, target=30, max_rounds=12):
    """Consume newest first. Only changes of winner count towards either quorum.

    Each cohort is (generation, development family IDs, extracted pairs). Return
    whole cohorts so that value calibration also sees the uninformative starts.
    Never decide when to stop from the relative performance of two checkpoints.
    """
    if any(type(n) is not int or n < 1 for n in (minimum, target, max_rounds)) or target < minimum:
        raise ValueError("Invalid tuning limits")
    used = set(excluded)
    chosen = []
    merged = {k: [] for k in ("policy", "value", "policy_stars", "value_stars")}
    counts = dict.fromkeys(merged, 0)
    for generation, families, pairs in islice(cohorts, max_rounds):
        if type(generation) is not int or (chosen and generation != chosen[-1] - 1):
            raise ValueError("Expected consecutive cohorts, newest first")
        allowed = set(families)
        if (
            not allowed
            or len(allowed) != len(families)
            or any(not isinstance(f, str) or not f.strip() for f in allowed)
            or used.intersection(allowed)
        ):
            raise ValueError("Missing or repeated development family")
        if not {"policy", "value"} <= pairs.keys() <= merged.keys():
            raise ValueError("Unexpected comparison keys")
        used.update(allowed)
        chosen.append(generation)
        for key, items in pairs.items():
            present = {family for family, _, _ in items}
            if not present <= allowed:
                raise ValueError("Comparison outside development cohort")
            counts[key] += len(present)
            merged[key].extend(items)
        if min(counts["policy"], counts["value"]) >= target:
            break
    if not chosen:
        raise ValueError("Missing current cohort")
    return merged, dict(
        rounds=chosen,
        families=counts,
        minimum=minimum,
        target=target,
        max_rounds=max_rounds,
        eligible={k: counts[k] >= minimum for k in ("policy", "value")},
    )


def attack_window(cohorts, *, excluded, minimum=20, max_rounds=12):
    """Keep the original four cohorts when sufficient. Add older cohorts only on shortage.

    The caller supplies counts from the attack example extractor, after filtering
    conflicting labels and indistinguishable actions. Cohorts must be disjoint.
    """
    if any(type(n) is not int or n < 1 for n in (minimum, max_rounds)):
        raise ValueError("Invalid tuning limits")
    seen = set(excluded)
    chosen = []
    total = 0
    for generation, families, count in islice(cohorts, max_rounds):
        if type(generation) is not int or (chosen and generation != chosen[-1] - 1):
            raise ValueError("Expected consecutive cohorts, newest first")
        if type(count) is not int or not 0 <= count <= len(set(families)):
            raise ValueError("Invalid number of decisive attack families")
        if seen.intersection(families) or len(set(families)) != len(families):
            raise ValueError("Repeated attack tuning family")
        chosen.append(generation)
        seen.update(families)
        total += count
        if total >= minimum and len(chosen) >= 4:
            break
    if not chosen:
        raise ValueError("Missing current cohort")
    return dict(rounds=chosen, families=total, minimum=minimum, eligible=total >= minimum)
