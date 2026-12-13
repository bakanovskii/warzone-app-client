"""Generate controlled attack pairs by changing one command within a frozen native policy."""

import json
from hashlib import sha256


def _prefix(trace, length):
    prefix = []
    if len(trace) < length:
        raise ValueError("Missing attack prefix")
    for ply, m in enumerate(trace[:length], 1):
        if m["ply"] != ply or m["side"] != ("attack" if ply % 2 else "defence"):
            raise ValueError("Noncontiguous trace")
        prefix.append(m["action"])
    return prefix


def run(job, arena, *, plies, budget=32, turns=640, compare_finish=False):
    """Use one short full-root export, then a single audit with independent forks."""
    if job["split"] not in ("train", "valid"):
        raise ValueError("Closed attack panel")
    if (
        not plies
        or len(set(plies)) != len(plies)
        or any(type(p) is not int or p < 1 or p % 2 != 1 or p >= turns for p in plies)
    ):
        raise ValueError("Expected distinct one-based attack plies")
    name = job["defender"]
    if not job["continuation"] or type(budget) is not int or budget < 1:
        raise ValueError("Missing continuation or attack budget")
    policy = "archived_attack"
    settings = dict(archived_budget=budget, repetition_challenges=0)
    continuation = sha256(
        json.dumps([job["continuation"], name, settings, turns], sort_keys=True).encode()
    ).hexdigest()
    (export,) = arena(
        max(plies) + 1,
        [
            dict(
                settings,
                attackers=[policy],
                defenders=[name],
                full_attack_trajectory=True,
                attack_trajectory_reference=name,
            )
        ],
    )
    roots = export["attack_trajectories"][policy]
    chosen = {}
    probes = []
    for step in roots:
        ply = step["ply"] + 1
        if ply not in plies:
            continue
        moves = step["actions"]
        if (
            ply in chosen
            or len(moves) != len(step["visits"])
            or len(moves) != len(step["inputs"])
            or not 0 <= step["chosen"] < len(moves)
        ):
            raise ValueError("Invalid native attack root")
        if len(moves) < 2:
            continue
        # The strongest remaining visited candidate, before observing any rollout.
        alt = max(
            (i for i in range(len(moves)) if i != step["chosen"]), key=step["visits"].__getitem__
        )
        if compare_finish and "finish" in moves and moves[step["chosen"]] != "finish":
            alt = moves.index("finish")
        probes.append(dict(ply=ply, action=moves[alt]))
        chosen[ply] = (step, alt)
    if not probes:
        return None
    (result,) = arena(
        turns,
        [
            dict(
                settings,
                audit=dict(
                    candidate=name,
                    reference=name,
                    attacker=policy,
                    trace=True,
                    attack_probes=probes,
                ),
            )
        ],
    )
    if export["raid"] != result["raid"]:
        raise ValueError("Changed attack start")
    audit = result["audit"]
    trace = audit["moves"]["candidate"]
    if audit["candidate"]["payout"] != audit["reference"]["payout"]:
        raise ValueError("Changed reference payout")
    for step in roots:
        ply = step["ply"] + 1
        if ply <= max(chosen) and trace[ply - 1]["action"] != step["actions"][step["chosen"]]:
            raise ValueError("Changed native attack prefix")
    row = dict(
        family=job["family"],
        split=job["split"],
        defender=name,
        attack_trajectories={},
        opponents={},
    )
    for key in ("attack", "attack_sha256", "defence_sha256", "layout_digest"):
        if key in job:
            row[key] = job[key]
    for request, fork in zip(probes, audit["attacker_replacements"], strict=True):
        ply = request["ply"]
        step, alt = chosen[ply]
        before = _prefix(trace, ply)
        after = _prefix(fork["moves"], ply)
        if (
            request != fork["probe"]
            or before[:-1] != after[:-1]
            or after[-1] != step["actions"][alt]
            or before[-1] == after[-1]
        ):
            raise ValueError("Attack probe changed the prefix or missed the requested command")
        for idx, outcome in ((step["chosen"], audit["candidate"]), (alt, fork["settlement"])):
            profile = f"ply{ply}-action{idx}"
            row["attack_trajectories"][profile] = [
                dict(step, chosen=idx, continuation_digest=continuation)
            ]
            row["opponents"][profile] = {name: outcome}
    return row
