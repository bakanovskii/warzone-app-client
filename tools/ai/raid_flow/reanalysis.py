"""Auxiliary teacher searches on exact prefixes of the scored game."""

import math
import random
import re

from .. import raid_horizon
from .store import fingerprint, require

CONTROL_BUDGET = 32
DEEP_BUDGET = 256
DEPTH = 64
ATTACK_NEGATIVES = 48


def sample_plies(seed, deep, *, dense=False):
    """Draw one-based attack plies, preserving all six control roots in dense mode."""
    require(type(dense) is bool and not (dense and deep), "Invalid dense attack sampling")
    rng = random.Random(seed)
    windows = [(1, 3), (4, 9), (10, 22), (23, 52), (53, 131)]
    if deep:
        windows = [(1, 3), (4, 9), (10, 15), (16, 31), (32, 63)]
    plies = [1] + [2 * rng.randint(a, b) + 1 for a, b in windows]
    if not dense:
        return plies
    # Zero-based attack decisions, independent of the outcome and the value frames.
    # Keep 32 requests through decision 150, then 16 across the remaining horizon.
    control = set(plies)
    for start, stop, count in (
        (1, 10, 4),
        (10, 32, 6),
        (32, 64, 6),
        (64, 150, 10),
        (150, raid_horizon.MAX_REPLIES, 16),
    ):
        available = [p for p in range(2 * start + 1, 2 * stop + 1, 2) if p not in control]
        n = len(available)
        for i in range(count):
            plies.append(available[rng.randrange(i * n // count, (i + 1) * n // count)])
    return sorted(plies)


def compact(root, budget):
    """Validate already sampled native rows. Both chosen and ids index the full menu."""
    x, y = root.get("inputs"), root.get("visits")
    ids, legal, chosen = root.get("ids"), root.get("legal"), root.get("chosen")
    require(
        type(legal) is int
        and type(chosen) is int
        and 0 <= chosen < legal
        and isinstance(ids, list)
        and isinstance(x, list)
        and isinstance(y, list)
        and 0 < len(ids) == len(x) == len(y) <= budget + ATTACK_NEGATIVES
        and all(type(i) is int and 0 <= i < legal for i in ids)
        and ids == sorted(set(ids))
        and all(type(n) is int and n >= 0 for n in y)
        and isinstance(root.get("state_digest"), str)
        and re.fullmatch("[a-f0-9]{64}", root["state_digest"]),
        "Invalid compact attack menu",
    )
    visited = sum(n > 0 for n in y)
    zeros = legal - visited
    sampled = len(y) - visited
    require(
        sampled == min(ATTACK_NEGATIVES, zeros)
        and all(
            isinstance(row, list)
            and len(row) == 116
            and all(type(z) in (float, int) and math.isfinite(z) for z in row)
            for row in x
        ),
        "Invalid compact attack sample or features",
    )
    if legal == 1 or not visited:
        return None
    require(sum(y) == budget, "Invalid compact attack visits")
    return dict(
        ply=root["ply"],
        digest=root["state_digest"],
        legal=legal,
        ids=ids,
        chosen=chosen,
        inputs=x,
        visits=y,
        inclusion=sampled / zeros if zeros else 1.0,
    )


def sparse(root, budget, seed):
    """Retain every visited action and an unbiased sample of unvisited actions."""
    x, y = root["inputs"], root["visits"]
    require(
        len(x) == len(y) == len(root["actions"])
        and type(root["chosen"]) is int
        and 0 <= root["chosen"] < len(y)
        and all(type(n) is int and n >= 0 for n in y),
        "Invalid attack menu",
    )
    if len(y) <= 1 or sum(y) == 0:
        return None
    require(
        sum(y) == budget
        and all(len(row) == 116 and all(math.isfinite(z) for z in row) for row in x),
        "Invalid attack visits or features",
    )
    zero = [i for i, n in enumerate(y) if n == 0]
    sample = random.Random(seed).sample(zero, min(ATTACK_NEGATIVES, len(zero)))
    ids = sorted(sample + [i for i, n in enumerate(y) if n])
    return dict(
        ply=root["ply"],
        digest=root["state_digest"],
        legal=len(y),
        ids=ids,
        chosen=root["chosen"],
        inputs=[x[i] for i in ids],
        visits=[y[i] for i in ids],
        inclusion=len(sample) / len(zero) if zero else 1.0,
    )


def priority(previous):
    # This observation is made before either action in this round.
    p = previous.get("attack_prediction") if previous else None
    if not p:
        return [0.0, 0.0]
    require(
        len(p) == 4 and all(math.isfinite(x) and 0 <= x <= 1 for x in p) and abs(sum(p) - 1) < 1e-4,
        "Invalid predicted classes",
    )
    return [4 * p[0] * (1 - p[0]), 4 * p[2] * p[3]]


def defence_pivot(line):
    """Look one decision back from a large forecast change, within the replay budget."""
    best = None
    for i, frame in enumerate(line[:DEPTH]):
        if i + 1 >= len(line) or frame["legal"] < 2 or "search_target" in frame:
            continue
        following = line[i + 1]
        if not frame.get("attack_prediction") or not following.get("attack_prediction"):
            continue
        priority(frame)
        priority(following)
        # Forecasts are recorded *after* the reply. The change only chooses
        # where to look. Neither forecast supplies a target for the search.
        pair = zip(frame["attack_prediction"], following["attack_prediction"], strict=True)
        shift = 0.5 * sum(abs(a - b) for a, b in pair)
        uncertainty = max(priority(line[i - 1] if i else None))
        rank = (shift, uncertainty)
        if best is None or rank > best[0]:
            best = rank, i + 1
    if best is None or best[0] == (0.0, 0.0):
        return None
    (shift, uncertainty), reply = best
    return dict(reply=reply, swing_reply=reply + 1, shift=shift, uncertainty=uncertainty)


def _lock(line, n):
    last = line[n - 1]
    require(last["stock"] == last["played"], "Expected untouched defence")
    steps = ["stock"] * (n - 1) + [
        dict(replay=dict(stock=last["stock"], action=last["played"], after=last["after"]))
    ]
    return dict(line_attack_prefix=[x["attack"] for x in line[:n]], defence_line=steps)


def defence(query, teacher, result):
    """Attach one independent visit target without replacing the scored continuation."""
    line = result["defence_line"]
    pivot = defence_pivot(line)
    if pivot is None:
        return dict(verified=0, budget=teacher["budget"])
    n = pivot["reply"]
    probe = dict(**_lock(line, n), line_value=True, line_teacher=dict(teacher, replies=[n]))
    shadow = query(probe, turns=2 * n, cap=240)
    observed = shadow["defence_line"]
    require(shadow["raid"] == result["raid"] and len(observed) == n, "Wrong defence replay")
    fields = ("reply", "attack", "stock", "played", "after", "legal", "policy_inputs")
    for a, b in zip(line[:n], observed, strict=True):
        require(all(a[k] == b[k] for k in fields), "Defence teacher diverged")
    target = observed[-1].get("search_target")
    require(
        target
        and target["budget"] == sum(target["visits"]) == teacher["budget"]
        and target["legal"] == line[n - 1]["legal"]
        and target["inputs"][target["stock_index"]] == line[n - 1]["policy_inputs"],
        "Missing or inconsistent defence teacher",
    )
    line[n - 1]["search_target"] = target
    prefix = fingerprint([[row[k] for k in fields[:5]] for row in observed])
    return dict(**pivot, verified=1, budget=teacher["budget"], prefix=prefix)


def _replay(query, req, result, wanted):
    """Lock the original commands. Only sampled positions run the larger attack search."""
    line = result["defence_line"]
    n = max(wanted) // 2 + 1
    probe = dict(
        req,
        # The complete prefix fixes every move. Only requested roots supply
        # visits. The scored game above still searches every decision.
        replay_targets_only=True,
        **_lock(line, n),
        archived_budget=DEEP_BUDGET,
        attack_trajectory_plies=sorted(i + 1 for i in wanted),
    )
    # A joint request observes the defence teacher on the full game only.
    # Its later replies are outside the shorter locked attack prefix.
    probe.pop("line_teacher", None)
    # Compact export is specific to the original 32-simulation game. Replaying
    # requires the full menu, including actions absent from the compact sample.
    probe.pop("attack_sample_seed", None)
    shadow = query(probe, turns=2 * n, cap=240)
    require(shadow["raid"] == result["raid"], "Wrong raid")
    for a, b in zip(line[:n], shadow["defence_line"], strict=True):
        require(
            all(a[k] == b[k] for k in ("attack", "reply", "stock", "played", "after")),
            "Attack teacher diverged",
        )
    rows = {r["ply"]: r for r in shadow["attack_trajectories"]["archived_attack"]}
    require(
        len(rows) == len(shadow["attack_trajectories"]["archived_attack"])
        and set(rows) == set(wanted),
        "Missing replay root",
    )
    return rows


def deep(query, req, result):
    """Rerun the same commands up to the last teaching position, with a larger search."""
    budget = DEEP_BUDGET
    base = result["attack_trajectories"]["archived_attack"]
    line = result["defence_line"]
    wanted = {
        r["ply"]: r
        for r in base
        if r["ply"] // 2 < min(DEPTH, len(line)) and len(r["visits"]) > 1 and sum(r["visits"]) > 0
    }
    if not wanted:
        return {}, dict(reason="no roots in replayable prefix", budget=budget)
    rows = _replay(query, req, result, wanted)
    n = max(wanted) // 2 + 1
    changed = 0
    for ply, r in rows.items():
        b = wanted[ply]
        require(
            all(b[k] == r[k] for k in ("state_digest", "actions", "inputs", "chosen")),
            "Changed attack root",
        )
        require(
            sum(b["visits"]) == CONTROL_BUDGET and sum(r["visits"]) == budget, "Invalid visit count"
        )
        require(b["actions"][b["chosen"]] == line[ply // 2]["attack"], "Changed chosen action")
        old = b["visits"]
        visits = r["visits"]
        changed += visits[old.index(max(old))] < max(visits)
    return rows, dict(
        budget=budget,
        verified=len(rows),
        replies=n,
        mode_changed=changed,
        base_budget=CONTROL_BUDGET,
        late_verified=sum(ply // 2 >= 16 for ply in rows),
    )


def _dense_pivots(roots, replies, seed):
    """One random control and one small visit gap per phase, without outcome labels."""
    rng = random.Random(seed)
    selected = {}
    for start, stop in ((0, 16), (16, DEPTH), (DEPTH, raid_horizon.MAX_REPLIES)):
        pool = [p for p in roots if start <= p // 2 < min(stop, replies)]
        if not pool:
            continue
        rng.shuffle(pool)
        selected[pool.pop()] = "random"
        if pool:

            def gap(ply):
                a, b = sorted(roots[ply]["visits"], reverse=True)[:2]
                return a - b

            selected[min(pool, key=gap)] = "close"
    return selected


def dense_teacher(query, req, result, seed):
    """Keep the original outcome and supply policy labels only from locked deep searches."""
    base = result["attack_trajectories"]["archived_attack"]
    line = result["defence_line"]
    roots = {r["ply"]: c for r in base if (c := compact(r, CONTROL_BUDGET)) is not None}
    picked = _dense_pivots(roots, len(line), seed)
    audit = dict(
        budget=DEEP_BUDGET,
        base_budget=CONTROL_BUDGET,
        available=len(roots),
        verified=len(picked),
        replies=max(picked) // 2 + 1 if picked else 0,
        decisions=[],
    )
    if not picked:
        return {}, audit
    rows = _replay(query, req, result, picked)
    for ply, row in sorted(rows.items()):
        root = roots[ply]
        chosen = root["chosen"]
        visits = row["visits"]
        require(
            row["state_digest"] == root["digest"]
            and row["chosen"] == chosen
            and len(row["actions"]) == len(row["inputs"]) == len(visits) == root["legal"]
            and row["actions"][chosen] == line[ply // 2]["attack"]
            and [row["inputs"][i] for i in root["ids"]] == root["inputs"]
            and all(type(n) is int and n >= 0 for n in visits)
            and sum(visits) == DEEP_BUDGET,
            "Changed dense attack replay or search budget",
        )
        visited = {i: n for i, n in zip(root["ids"], root["visits"], strict=True) if n}
        best = max(visited.values())
        leaders = [i for i, n in visited.items() if n == best]
        audit["decisions"].append(
            dict(
                ply=ply,
                selection=picked[ply],
                legal=root["legal"],
                visited=len(visited),
                control_max=best,
                teacher_max=max(visits),
                control_ties=len(leaders),
                new_visits=DEEP_BUDGET - sum(visits[i] for i in visited),
                changed=max(visits[i] for i in leaders) < max(visits),
                outside=max(visits[i] for i in visited) < max(visits),
            )
        )
    return rows, audit


def focus_weights(samples, roots, side):
    """Change mass only within one family, using the pre-action forecast."""
    from collections import Counter

    labels = []
    for game in samples:
        if side == "attack":
            source = game["roots"]
        else:
            source = [
                fr
                for fr in game["frames"]
                if "search_target" in fr and len(fr["search_target"]["visits"]) > 1
            ]
        for fr in source:
            p, q = fr.get("criticality", [0.0, 0.0])
            require(all(math.isfinite(a) and 0 <= a <= 1.0001 for a in [p, q]), "Bad criticality")
            labels.append((game["family"], p, q))
    require([f for f, *_ in labels] == [f for f, *_ in roots], "Criticality order mismatch")
    total = Counter()
    values = []
    for f, p, q in labels:
        # Keep coverage of easy decisions. 0 vs 1 remains the higher priority.
        weight = 1.0 + p + 0.75 * q
        total[f] += weight
        values.append(weight)
    weights = [w / total[f] / len(total) for w, (f, _, _) in zip(values, labels, strict=True)]
    require(abs(sum(weights) - 1) < 1e-6, "Criticality weights")
    return weights, dict(
        menus=len(labels),
        near_hold=sum(p >= 0.5 for f, p, q in labels),
        near_three=sum(q >= 0.5 for f, p, q in labels),
        mass_hold=sum(w for w, (f, p, q) in zip(weights, labels, strict=True) if p >= 0.5),
        mass_three=sum(w for w, (f, p, q) in zip(weights, labels, strict=True) if q >= 0.5),
    )
