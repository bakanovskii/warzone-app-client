"""Measure two successive changes against the same native continuation.

This is a diagnostic. The second decision belongs to the branch reached after
the first one. It cannot be merged into the original trajectory's menu.
"""

if __package__:
    from . import collect_raid_pair as pair
else:
    import collect_raid_pair as pair


def _option(policy, moves, ply, prefix, arena):
    if len(moves) < ply:
        return None, "ended"
    request = pair._inspect(policy, moves, ply, [])
    request["counterplay"]["defence_prefix"] = prefix
    (result,) = arena(max(54, ply), [request])
    root = result["counterplay"]
    pair._check(
        root["ply"] == ply
        and root["selected"] == moves[ply - 1]["action"]
        and moves[ply - 1]["side"] == "defence",
        "Sequence prefix changed",
    )
    if not root["eligible"]:
        return None, "ineligible"
    alternatives = [o["probe"] for o in root["offers"] if o["probe"]["action"] != root["reference"]]
    if not alternatives:
        return None, "no_alternative"
    # Prefer the frozen Mix recommendation when the student overrode it.
    # Otherwise use the first distinct non-stock command in the native order.
    choice = next((p for p in alternatives if p["action"] == root["mix_action"]), alternatives[0])
    pair._check(
        choice["ply"] == ply and choice["action"] != root["selected"] and root["budget_before"] > 0,
        "Invalid sequence replacement",
    )
    return dict(
        probe=dict(choice, history_choice=True),
        prefix=pair._prefix(moves, ply),
        original=root["selected"],
        original_spends=root["selected"] != root["reference"],
        budget=root["budget_before"],
    ), "ok"


def _replay(policy, steps, arena):
    req = pair._audit(policy, [])
    probes = [s["probe"] for s in steps]
    req["audit"]["sequence"] = probes
    (result,) = arena(640, [req])
    report = result["audit"]
    replay = report["sequence"]
    moves = replay["moves"]
    for s in steps:
        probe = s["probe"]
        ply = probe["ply"]
        pair._check(
            len(moves) >= ply
            and moves[ply - 1]["side"] == "defence"
            and moves[ply - 1]["action"] == probe["action"]
            and pair._prefix(moves, ply) == s["prefix"],
            "Unverified joint replay",
        )
    baseline = report["moves"]["candidate"]
    first = probes[0]["ply"]
    pair._check(
        pair._prefix(baseline, first) == steps[0]["prefix"]
        and baseline[first - 1]["action"] == steps[0]["original"]
        and report["reference"]["payout"] == report["candidate"]["payout"],
        "Original trajectory changed",
    )
    return moves, report["candidate"], replay["settlement"]


def run(job, arena):
    """Schedule both replies before play. Preserve missing and censored cases."""
    a, b = job["replies"]
    pair._check(type(a) is int and type(b) is int and 1 <= a < b <= 320, "Invalid replies")
    pair._check(job["split"] == "train", "Sequence mining requires training starts")
    policy = job["policy"]
    (initial,) = arena(max(48, 2 * a), [pair._audit(policy, [])])
    baseline = initial["audit"]["moves"]["candidate"]
    first, status = _option(policy, baseline, 2 * a, [], arena)
    if first is None:
        return dict(status="first_" + status, steps=[])
    moves, base, one = _replay(policy, [first], arena)
    result = dict(
        steps=[first],
        y=[pair._paid(base), pair._paid(one)],
        stops=[base["termination"], one["termination"]],
    )
    second, status = _option(policy, moves, 2 * b, [first["probe"]], arena)
    if second is None:
        return dict(result, status="second_" + status)
    pair._check(second["budget"] < first["budget"], "Missing intervention charge")
    result["steps"].append(second)
    _, checked, two = _replay(policy, result["steps"], arena)
    pair._check(checked == base, "Repeated control changed")
    result["y"].append(pair._paid(two))
    result["stops"].append(two["termination"])
    return dict(result, status="ok")
