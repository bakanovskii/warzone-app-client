"""Credit one real change at a time in a native defence trajectory.

This module also travels to the simulation workers. It has no project or ML dependencies.
The search tree is evidence about possible outcomes. Only a sibling pair with a free
continuation supplies a label. Rechecking a plan never scripts the attack.
"""

import math

MAX_DEPTH = 5
MAX_REPLY = 40


def _check(ok, message):
    if not ok:
        raise ValueError(message)


def _stars(result):
    stars = result["stars"]
    if stars is None:
        _check(result["stop"] in ("turn_limit", "repetition"), "Unexplained missing outcome")
    else:
        _check(
            type(stars) is int and 0 <= stars <= 3 and result["stop"] == "terminal",
            "Only settled native outcomes can supply labels",
        )
    return stars


def _vector(x, width):
    _check(
        isinstance(x, list)
        and len(x) == width
        and all(type(z) in (float, int) and math.isfinite(z) for z in x),
        "Malformed native input",
    )
    return x


def _label(family, common, branch, before, after):
    """The two trajectories differ at this command. Neither has a forced suffix."""
    _check(
        all(common[k] == branch[k] for k in ("reply", "attack", "stock", "inputs", "legal")),
        "Different decision contexts",
    )
    _check(common["played"] == common["stock"] != branch["played"], "Not an intervention")
    x, y = _stars(before), _stars(after)
    if x is None or y is None or x == y:
        return None
    offers = (common.get("plan") or {}).get("offers", [])
    actions = [item["action"] for item in offers]
    if actions.count(common["played"]) != 1 or actions.count(branch["played"]) != 1:
        return None
    _check(all(math.isfinite(item["logit"]) for item in offers), "Invalid planner score")
    if max(offers, key=lambda e: e["logit"])["action"] != common["played"]:
        # Another controller made the stock decision. Do not assign this to the planner.
        return None
    good, bad = (common, branch) if x < y else (branch, common)
    low, high = sorted((x, y))
    menu = [_vector(o["inputs"], 161) for o in offers]
    pos, neg = (actions.index(f["played"]) for f in (good, bad))
    if menu[pos] == menu[neg]:
        return None
    policy = [_vector(f["policy_inputs"], 105) for f in (good, bad)]
    _check(all(z[-1] == 0 for z in policy), "Wrong policy side")
    value = [f.get("attack_inputs") for f in (good, bad)]
    if None in value:
        value = [None, None]
    else:
        _check(all(_vector(z, 135)[129] == 1 for z in value), "Wrong afterstate side")
    return dict(
        family=family,
        split="train",
        verified=True,
        reply=common["reply"],
        x_better=menu[pos],
        x_worse=menu[neg],
        menu=menu,
        positive=pos,
        negative=neg,
        better_stars=low,
        worse_stars=high,
        weight=high - low + 6 * (low == 0) + 2 * (high == 3),
        policy_better=policy[0],
        policy_worse=policy[1],
        value_better=value[0],
        value_worse=value[1],
        stock_digest=before["digest"],
        branch_digest=after["digest"],
        prefer_forced=y < x,
        via_followup=False,
    )


def extract(family, nodes, winner):
    """Keep the teacher's line separate from supervised one-change comparisons."""
    path = []
    stock = _stars(nodes[0]["result"])
    if stock and winner and _stars(nodes[winner]["result"]) == 0:
        k = winner
        while k:
            n = nodes[k]
            _check(n["usable"] and 0 <= n["parent"] < k, "Invalid winning path")
            path.append(k)
            k = n["parent"]
        path.reverse()
    line = None
    blocked = set()
    if path:
        pivots = [nodes[k]["i"] for k in path]
        _check(
            len(path) <= MAX_DEPTH
            and pivots == sorted(set(pivots))
            and 0 <= pivots[0] <= pivots[-1] < MAX_REPLY,
            "Invalid intervention order",
        )
        ref = nodes[winner]["path"][: pivots[-1] + 1]
        _check(len(ref) == pivots[-1] + 1, "Missing teacher response")
        line = dict(
            pivots=pivots,
            frames=[{k: row[k] for k in ("attack", "played", "after")} for row in ref],
            teacher=nodes[winner]["result"],
        )
        # A preparatory move can even be harmful on its own. Do not train the
        # opposite preference on the same decision while its suffix is pending.
        blocked = {(nodes[k]["parent"], nodes[k]["i"]) for k in path[:-1]}
    labels = []
    seen = set()
    for k, n in enumerate(nodes[1:], 1):
        if not n["usable"] or (n["parent"], n["i"]) in blocked:
            continue
        parent = nodes[n["parent"]]
        i = n["i"]
        _check(
            parent["usable"]
            and len(n["steps"]) == i + 1
            and len(parent["steps"]) <= i
            and n["steps"][:i] == parent["steps"] + ["stock"] * (i - len(parent["steps"])),
            "Additional forced command in a comparison",
        )
        a, b = parent["path"], n["path"]
        _check(
            all(
                all(u[key] == v[key] for key in ("attack", "stock", "played", "after"))
                for u, v in zip(a[:i], b[:i], strict=True)
            ),
            "Fork history mismatch",
        )
        rec = _label(family, a[i], b[i], parent["result"], n["result"])
        if rec is None:
            continue
        key = (i, rec["stock_digest"], rec["branch_digest"])
        if key not in seen:
            labels.append(dict(rec, node=k, parent=n["parent"], source="direct"))
            seen.add(key)
    return dict(line=line, labels=labels)


def probe(family, line, rollout, *, max_forced=MAX_DEPTH + 2):
    """Start free. Force a minimal prefix up to the next unresolved decision.

    Each new probe uses the pupil's *current* stock command, with the original
    action and resulting board. Only a winning free suffix after precisely one
    additional intervention can unlock a preceding decision. A different winning
    continuation counts for the outcome but not for exact line reproduction.
    """
    refs = line["frames"]
    pivots = line["pivots"]
    _check(
        1 <= len(pivots) <= MAX_DEPTH
        and sorted(set(pivots)) == pivots
        and all(type(i) is int and 0 <= i < MAX_REPLY for i in pivots)
        and len(refs) == pivots[-1] + 1
        and _stars(line["teacher"]) == 0,
        "Invalid teacher line",
    )
    steps = ["plan_trace"] * len(refs)
    result, frames = rollout(list(steps))
    score = _stars(result)
    _check(
        all(t["reply"] == k + 1 and t["stock"] == t["played"] for k, t in enumerate(frames)),
        "Free rollout contains an intervention or a missing reply",
    )
    report = dict(free=result, exact=False, forced=[], calls=1, frontier=None, evidence=[])
    if score == 0:
        report["exact"] = len(frames) >= len(refs) and all(
            all(r[k] == f[k] for k in ("attack", "played", "after"))
            for r, f in zip(refs, frames[: len(refs)], strict=True)
        )
        return dict(report, status="free_win")
    for i, ref in enumerate(refs):
        if i >= len(frames) or frames[i]["attack"] != ref["attack"]:
            return dict(report, status="different_response")
        frame = frames[i]
        _check(
            frame["reply"] == i + 1 and frame["stock"] == frame["played"],
            "Pupil did not choose freely at the pivot",
        )
        if frame["played"] == ref["played"]:
            _check(frame["after"] == ref["after"], "Command reproduced a different state")
            continue
        if len(report["forced"]) >= max_forced:
            return dict(report, status="prefix_limit")
        steps[i] = dict(replay=dict(stock=frame["stock"], action=ref["played"], after=ref["after"]))
        child, path = rollout(list(steps))
        report["calls"] += 1
        report["forced"].append(i)
        _check(
            len(path) > i
            and all(
                all(actual[k] == known[k] for k in ("attack", "played", "after"))
                and actual["stock"] == frames[j]["stock"]
                for j, (actual, known) in enumerate(zip(path[: i + 1], refs[: i + 1], strict=True))
            ),
            "Native prefix divergence",
        )
        _check(all(t["played"] == t["stock"] for t in path[i + 1 :]), "Forced suffix")
        new_score = _stars(child)
        report["evidence"].append(dict(reply=i + 1, before=result, after=child))
        if new_score == 0:
            if i not in pivots:
                return dict(report, status="prefix_drift")
            if score is None:
                return dict(report, status="unsettled_comparator")
            rec = _label(family, frame, path[i], result, child)
            if rec is None:
                return dict(report, status="outside_menu")
            report["suffix_exact"] = len(path) >= len(refs) and all(
                all(r[k] == f[k] for k in ("attack", "played", "after"))
                for r, f in zip(refs[i + 1 :], path[i + 1 : len(refs)], strict=True)
            )
            report["frontier"] = dict(rec, source="pupil", prefix=report["forced"][:-1])
            return dict(report, status="verified")
        result, frames, score = child, path, new_score
    return dict(report, status="suffix_failed")


def training_pair(label):
    """Only native policy inputs and genuine attack-to-move afterstates reach the heads."""
    _check(
        label["verified"] is True
        and label["split"] == "train"
        and label["source"] in ("direct", "pupil")
        and label["via_followup"] is False
        and 0 <= label["better_stars"] < label["worse_stars"] <= 3,
        "Unverified training pair",
    )
    return {
        k: label[k]
        for k in (
            "family",
            "split",
            "verified",
            "better_stars",
            "worse_stars",
            "policy_better",
            "policy_worse",
            "value_better",
            "value_worse",
        )
    }
