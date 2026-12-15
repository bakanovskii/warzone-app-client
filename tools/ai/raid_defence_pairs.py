"""Pair native defence actions at a verified fork using official attacker payouts.

In every pair the better defence comes first. Win-changing pairs and pairs that
only reduce the attacker's stars stay separate through training and validation.
"""

from collections import Counter
from itertools import combinations

import numpy as np

if __package__:
    from .search_raid_lines import outcome
else:
    from search_raid_lines import outcome

# Each objective assigns equal mass to each of its own layout families.
# The number of star comparisons cannot swamp the win comparisons.
STAR_WEIGHT = 0.25


def objective(a, b):
    if a is None or b is None or a == b:
        return None
    return "win" if min(a, b) == 0 else "stars"


def _official(result):
    stars = outcome(result)
    payout = result["payout"]
    if stars is None:
        if payout is not None:
            raise ValueError("Unsettled branch carries a payout")
    elif (
        not isinstance(payout, dict)
        or type(payout.get("stars")) is not int
        or payout["stars"] != stars
    ):
        raise ValueError("Branch label differs from official payout")
    return stars


def _inputs(frame, field):
    # A branch that ends on the defence reply has no attack-to-move state.
    if field == "attack_inputs" and field not in frame:
        return None
    x = np.asarray(frame[field], dtype=np.float32)
    policy = field == "policy_inputs"
    if (
        x.shape != ((105,) if policy else (135,))
        or not np.isfinite(x).all()
        or (x[-1] != 0 if policy else x[129] != 1)
    ):
        raise ValueError("Invalid native defence contrast")
    return x


def extract(groups):
    """Read (family, [(frame, completed_result), ...]) after checking common prefixes.

    Callers verify the same start, models, action history and stock continuation.
    Here we additionally check the fork itself and reject duplicate actions.
    """
    out = dict(policy=[], value=[], policy_stars=[], value_stars=[])
    counts = Counter()
    for family, branches in groups:
        if not isinstance(family, str) or not family.strip():
            raise ValueError("Missing defence family")
        rows = [(frame, _official(result)) for frame, result in branches]
        for (u, a), (v, b) in combinations(rows, 2):
            if any(u[k] != v[k] for k in ("reply", "attack", "stock", "legal", "inputs")):
                raise ValueError("Mismatched defence fork")
            if u["played"] == v["played"]:
                raise ValueError("Repeated defence action")
            if a is None or b is None:
                counts["unfinished"] += 1
                continue
            counts["settled"] += 1
            kind = objective(a, b)
            if kind is None:
                counts["ties"] += 1
                continue
            counts[kind] += 1
            suffix = "" if kind == "win" else "_stars"
            counts[("early" if u["reply"] <= 8 else "late") + suffix] += 1
            better, worse = (u, v) if a < b else (v, u)
            for role, field in (("policy", "policy_inputs"), ("value", "attack_inputs")):
                first = _inputs(better, field)
                second = _inputs(worse, field)
                if first is None or second is None:
                    counts["no_afterstate"] += 1
                elif np.array_equal(first, second):
                    counts[role + "_aliased"] += 1
                else:
                    out[role + suffix].append((family, better[field], worse[field]))
    return out, counts


def mass(pairs):
    counts = Counter(f for f, _, _ in pairs)
    if any(not isinstance(f, str) or not f.strip() for f in counts):
        raise ValueError("Missing defence family")
    return [1 / (counts[f] * len(counts)) for f, _, _ in pairs]


def training_mass(pairs, star_pairs):
    if not pairs:
        raise ValueError("No win-changing training pairs")
    if not star_pairs:
        return mass(pairs)
    weights = mass(pairs) + [w * STAR_WEIGHT for w in mass(star_pairs)]
    return [w / (1 + STAR_WEIGHT) for w in weights]
