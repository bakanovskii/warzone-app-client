"""Credit an adjacent change of controller to the decision at the boundary.

Each simulation starts with the student and transfers permanently to the
teacher after k student replies. Adjacent runs have a common suffix controller,
even when the winning outcome is not monotone in k. The native worker checks
exact command prefixes and records the actual planner menu.
"""

import hashlib
import json
import math

if __package__:
    from .raid_defence_pairs import confirmed_objective
else:
    from raid_defence_pairs import confirmed_objective


def needs_localization(first):
    """Schedule every change of winner, even if a one-step replay tied."""
    a, b = first["base"], first["child"]
    for row in (a, b):
        if row.get("settled_at_stop") is not None:
            raise ValueError("Synthetic settlement")
        if row["stop"] != "terminal":
            if row["stars"] is not None:
                raise ValueError("Unsettled game with a payout")
            return False
        if type(row["stars"]) is not int or row["stars"] not in range(4):
            raise ValueError("Invalid native payout")
    return (a["stars"] == 0) != (b["stars"] == 0)


def _prefix_digest(frames):
    moves = []
    for frame in frames:
        for side, field in (("attack", "attack"), ("defence", "played")):
            action = frame[field]
            if isinstance(action, dict) and "charge" in action:
                # Rust hashes enum declaration order, while JSON object keys may be sorted.
                action = {"charge": {k: action["charge"][k] for k in ("actor", "target", "cell")}}
            moves.append((side, action))
    return hashlib.sha256(json.dumps(moves[:-1], separators=(",", ":")).encode()).hexdigest()


def collect_switch(query, original, *, discovery, witness, teacher, student, turns=960):
    """Run after a native parent/student match, before any first-action filter.

    query(actor_digest, turns, **options) must use the same pinned start, models
    and search settings throughout. Return the raw evidence for switch_example.
    """
    if not needs_localization(original):
        return None
    if (
        original["actor"] != discovery
        or discovery == witness
        or teacher == student
        or type(turns) is not int
        or turns < 2
    ):
        raise ValueError("Invalid controllers or turn budget")

    def audit(actor, prefix):
        cfg = dict(
            attacker="archived_attack", reference=teacher, candidate=student, switch_boundary=prefix
        )
        return query(actor, turns, audit=cfg)["audit"]

    first = audit(discovery, [])
    runs = {r["count"]: _branch(r) for r in first["runs"]}
    if len(runs) != len(first["runs"]):
        raise ValueError("Repeated boundary run")
    for count, name in ((0, "base"), (turns // 2, "child")):
        if (
            count not in runs
            or any(runs[count][key] != original[name][key] for key in ("stars", "stop", "digest"))
            or runs[count]["settled_at_stop"] is not None
        ):
            raise ValueError("Switch replay differs from original game")
    result = dict(actors=dict(discovery=discovery, witness=witness), first=first)
    if "fork" not in first:
        return result
    fork = first["fork"]
    i = fork["reply"]
    if type(i) is not int or not 1 <= i <= turns // 2 or len(fork["attacks"]) != i:
        raise ValueError("Invalid decision index")
    result["second"] = audit(witness, fork["attacks"])
    if result["second"].get("fork") != fork:
        raise ValueError("Witness reached another decision")
    frames = query(
        discovery,
        2 * i,
        attackers=["archived_attack"],
        defenders=[student],
        defence_line=["stock"] * (i - 1) + ["plan_trace"],
        line_value=True,
    )["defence_line"]
    if (
        [f["attack"] for f in frames] != fork["attacks"]
        or frames[-1]["played"] != frames[-1]["stock"]
        or frames[-1]["played"] != fork["student"]
        or _prefix_digest(frames) != fork["prefix"]
    ):
        raise ValueError("Planner trace differs from switch replay")
    result["offers"] = frames[-1]["plan"]["offers"]
    return result


def _branch(row):
    outcome = row["result"]
    payout = outcome["payout"]
    return dict(
        stop=outcome["termination"],
        stars=payout["stars"] if payout is not None else None,
        payout=payout,
        digest=row["digest"],
        settled_at_stop=outcome.get("settled_at_stop"),
    )


def switch_example(family, generation, data, *, discovery, witness, split):
    """Return a verified planner pair or a reason for exclusion.

    Discovery and witness are the pinned policy/evaluator digests, in order.
    Positive labels are always relative to the student at this position.
    """
    if split != "train" or not family or type(generation) is not int or generation < 1:
        raise ValueError("Expected a training family and generation")
    if discovery == witness or set(data["actors"].values()) != {discovery, witness}:
        raise ValueError("Expected independent attackers")
    first = data["first"]
    if "fork" not in first:
        return None, "memory_only" if first.get("memory_only") else "unresolved"
    fork = first["fork"]
    i = fork["reply"]
    if (
        type(i) is not int
        or i < 1
        or len(fork["attacks"]) != i
        or not fork["prefix"]
        or fork["student"] == fork["teacher"]
        or data["second"]["fork"] != fork
    ):
        raise ValueError("Mismatched switch point")
    trials = []
    for attacker, record in zip((discovery, witness), (first, data["second"]), strict=True):
        runs = {r["count"]: r for r in record["runs"]}
        if len(runs) != len(record["runs"]) or not {i - 1, i} <= runs.keys():
            raise ValueError("Missing or repeated adjacent trajectory")
        student, teacher = _branch(runs[i]), _branch(runs[i - 1])
        if teacher["digest"] == student["digest"]:
            raise ValueError("Different actions with identical command traces")
        trials.append((attacker, student, teacher))
    kind = confirmed_objective(trials)
    if kind not in ("rescue", "hold"):
        return None, kind
    items = data["offers"]
    actions = [e["action"] for e in items]
    if fork["student"] not in actions or fork["teacher"] not in actions:
        return None, "unoffered"
    if (
        any(actions.count(a) != 1 for a in actions)
        or any(len(e["inputs"]) != 161 or not all(map(math.isfinite, e["inputs"])) for e in items)
        or any(not math.isfinite(e["logit"]) for e in items)
        or max(items, key=lambda e: e["logit"])["action"] != fork["student"]
    ):
        raise ValueError("Invalid student planner trace")
    a, b = actions.index(fork["student"]), actions.index(fork["teacher"])
    if kind == "rescue":
        a, b = b, a
    return dict(
        family=family,
        round=generation,
        split=split,
        root=fork["prefix"],
        kind=kind,
        positive=a,
        negative=b,
        x=[e["inputs"] for e in items],
    ), kind
