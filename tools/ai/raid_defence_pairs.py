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


def confirmed_objective(trials):
    """Classify a proposed stock replacement under independent continuations.

    Each trial is (attacker digest, stock result, alternative result). The first
    attacker discovered the difference. Require a second witness and reject
    contradictions, duplicate continuations and incomplete settlements.
    """
    seen = set()
    outcomes = []
    paths = []
    for attacker, stock, alternative in trials:
        if not isinstance(attacker, str) or not attacker or attacker in seen:
            raise ValueError("Expected distinct continuation models")
        seen.add(attacker)
        outcomes.append((_official(stock), _official(alternative)))
        paths.append((stock.get("digest"), alternative.get("digest")))
    if len(seen) < 2:
        raise ValueError("A discovery alone cannot verify a label")
    if any(None in pair for pair in outcomes):
        return "missing"
    if any(not isinstance(d, str) or not d.strip() for pair in paths for d in pair):
        raise ValueError("Missing continuation digest")
    a, b = outcomes[0]
    if a == b:
        return "tie"
    forward = b < a
    ordered = [(x, y) if forward else (y, x) for x, y in outcomes]
    if any(y > x for x, y in ordered):
        return "conflict"
    # A different attacker can reproduce the discovery command for command.
    # The *same* witness must both diverge and confirm the claimed advantage.
    # A third, divergent tie does not make an identical replay independent.
    witnesses = [result for path, result in zip(paths, ordered, strict=True) if path != paths[0]]
    if not witnesses:
        return "identical"
    if min(a, b) == 0:
        if not any(x > 0 and y == 0 for x, y in witnesses):
            return "unconfirmed"
        return "rescue" if forward else "hold"
    if not any(x > y > 0 for x, y in witnesses):
        return "unconfirmed"
    return "stars"


def confirmed_menu(family, stock, alternatives):
    """Build one conditional policy target from independent trials at a common root.

    The caller checks model and start digests. Each alternative is a native frame
    and the trials passed to confirmed_objective. Adjacent evidence tiers have
    9:1 training odds. A confirmed win must outrank a smaller loss at the same
    fork, even when both alternatives improve on stock.
    """
    if not isinstance(family, str) or not family.strip() or stock["played"] != stock["stock"]:
        raise ValueError("Missing family or stock action")
    frames = [stock]
    ranks = [0]
    kinds = set()
    discoveries = {}
    for frame, trials in alternatives:
        if any(
            stock[k] != frame[k] for k in ("prefix", "reply", "attack", "inputs", "legal", "stock")
        ):
            raise ValueError("Mismatched defence root")
        kind = confirmed_objective(trials)
        if kind not in ("rescue", "hold", "stars"):
            continue
        actor, original, replacement = trials[0]
        # Two attackers may reach exactly the same prefix before diverging.
        source = (original["digest"], _official(original))
        if discoveries.setdefault(actor, source) != source:
            raise ValueError("Inconsistent stock continuation at one fork")
        rank = 1 if _official(replacement) < _official(original) else -1
        if kind == "rescue":
            rank = 2
        kinds.add(kind)
        duplicate = next((i for i, f in enumerate(frames) if f["played"] == frame["played"]), None)
        if duplicate is not None:
            if ranks[duplicate] != rank or any(
                frames[duplicate][k] != frame[k] for k in ("after", "policy_inputs")
            ):
                raise ValueError("Conflicting evidence for the same action")
            continue
        frames.append(frame)
        ranks.append(rank)
    if not kinds:
        return None
    if {"rescue", "hold"} <= kinds:
        raise ValueError("Incompatible stock outcomes")
    x = np.stack([_inputs(f, "policy_inputs") for f in frames])
    if len(np.unique(x, axis=0)) != len(x):
        raise ValueError("Distinct commands have identical input features")
    levels = sorted(set(ranks))
    weights = np.int32([9 ** levels.index(v) for v in ranks])
    kind = next(k for k in ("rescue", "hold", "stars") if k in kinds)
    return (family, x, weights, 1.0), kind
