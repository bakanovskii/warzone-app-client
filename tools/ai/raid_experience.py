"""Cross-cohort raid memory. Keep training identities separate from optimizer lineage."""

import hashlib
import math
from array import array
from collections import Counter


def _check(ok, message):
    if not ok:
        raise ValueError(message)


def _difficulty(game):
    """Use the mean forecast error over sampled positions. Never impute a timeout."""
    stars = game["stars"]
    if stars is None:
        _check(game["payout"] is None and game["stop"] in ("turn_limit", "repetition"), "Bad stop")
        return 0.0
    _check(
        type(stars) is int
        and stars in range(4)
        and game["stop"] == "terminal"
        and game["payout"]["stars"] == stars,
        "Invalid settlement",
    )
    errors = []
    for frame in game["frames"]:
        if frame.get("policy_only"):
            continue
        p = frame.get("attack_prediction")
        if p is None:
            continue
        _check(
            len(p) == 4 and all(0 <= v <= 1 for v in p) and abs(sum(p) - 1) < 1e-4,
            "Bad forecast",
        )
        expected = sum(i * v for i, v in enumerate(p))
        errors.append(abs(p[0] - (stars == 0)) + 0.25 * abs(expected - stars) / 3)
    return sum(errors) / max(len(errors), 1)


def difficulty(attack, defence):
    """Score only fully identified, unforced training trajectories."""
    _check(attack["family"] == defence["family"], "Mismatched family")
    for game in (attack, defence):
        _check(
            game.get("split") == "train"
            and game.get("settled_at_stop") is None
            and all(f["stock"] == f["played"] for f in game["frames"]),
            "Expected uninterrupted training play",
        )
    return max(_difficulty(attack), _difficulty(defence))


def schedule(records, current, excluded, *, step, size, seed):
    """Keep recent targets and re-simulate at most four older starts on both sides.

    Half the older slots favor high prediction errors. The rest favor rare examples,
    oldest first. Only the immediately preceding generation may contribute cached
    labels. The schedule is shared by the two sides, including after recombination.
    """
    _check(type(size) is int and 0 <= size <= 44, "Invalid replay budget")
    _check(type(step) is int and step >= 1, "Invalid experience step")
    ids = list(current) + [r["family"] for r in records]
    _check(
        len(ids) == len(set(ids)) and set(ids).isdisjoint(excluded),
        "Duplicate or held-out experience",
    )
    _check(set(r["step"] for r in records) == set(range(1, step)), "Missing experience generation")
    for r in records:
        _check(
            type(r["visits"]) is int
            and r["visits"] >= 0
            and r["step"] <= r["last"] < step
            and 0 <= r["difficulty"] <= 1.251,
            "Invalid experience record",
        )

    def tie(r):
        return hashlib.sha256(f"{seed}/{step}/{r['family']}".encode()).digest()

    recent = sorted((r for r in records if r["step"] == step - 1), key=tie)
    old = [r for r in records if r["step"] < step - 1]
    n = min(len(old), 4, (size + 5) // 6)
    # Prefer starts not refreshed in the last round, then the most surprising ones.
    hard = sorted(
        old,
        key=lambda r: (r["last"] == step - 1, -r["difficulty"] / (1 + r["visits"]), tie(r)),
    )[: (n + 1) // 2]
    hard_ids = {r["family"] for r in hard}
    rare = sorted(
        (r for r in old if r["family"] not in hard_ids),
        key=lambda r: (r["visits"], r["last"], tie(r)),
    )[: n - len(hard)]
    return [
        dict(r, reason=reason, age=step - r["step"])
        for reason, rows in (("recent", recent[: size - n]), ("hard", hard), ("rare", rare))
        for r in rows
    ]


def _features(row, key, width):
    x = row[key]
    _check(
        isinstance(x, list)
        and len(x) == width
        and all(type(v) in (float, int) and math.isfinite(v) for v in x)
        and (x[104] == 0 if width in (105, 113) else x[129] == 1),
        f"Invalid native feature vector {key}",
    )
    native = array("f", x)
    _check(all(math.isfinite(v) for v in native), "Nonfinite native feature")
    return native


def verified_targets(rows, allowed):
    """Keep only learner-verified comparisons from the preceding training batch.

    Group win-changing and star-only contrasts separately. Native inference uses
    float32, so inputs that alias after conversion cannot supply a ranking target.
    """
    _check(isinstance(rows, list) and len(rows) <= 4096, "Invalid verified pair count")
    result = dict(policy=[], policy_stars=[], value=[], value_stars=[])
    skipped = Counter()
    for r in rows:
        f = r["family"]
        _check(
            f in allowed and r.get("split") == "train" and r.get("verified") is True,
            "Unverified or out-of-split comparison",
        )
        a, b = r["better_stars"], r["worse_stars"]
        _check(type(a) is int and type(b) is int and 0 <= a < b <= 3, "Bad verified payouts")
        policy_width = len(r["policy_better"])
        _check(policy_width in (105, 113), "Invalid native feature vector policy_better")
        for role, width in (("policy", policy_width), ("value", 135)):
            better, worse = role + "_better", role + "_worse"
            if role == "value" and r[better] is None and r[worse] is None:
                skipped["no_afterstate"] += 1
                continue
            x, y = _features(r, better, width), _features(r, worse, width)
            if role == "policy":
                _check(x[105:] == y[105:], "Changed policy context")
            if x == y:
                skipped[role + "_aliased"] += 1
                continue
            result[role if a == 0 else role + "_stars"].append((f, r[better], r[worse]))
    return result, dict(skipped)
