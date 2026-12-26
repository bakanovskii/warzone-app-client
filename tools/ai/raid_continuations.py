"""Credit one real change at a time in a native defence trajectory.

This module also travels to the simulation workers. It has no project or ML dependencies.
The search tree is evidence about possible outcomes. Only a sibling pair with a free
continuation supplies a label. Rechecking a plan never scripts the attack.
"""

import math
from array import array

MAX_DEPTH = 5
MAX_REPLY = 192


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


def same_prefix(a, b):
    return all(a[k] == b[k] for k in ("attack", "stock", "played", "after")) and a.get(
        "line_course"
    ) == b.get("line_course")


def check_course(common, branch):
    """Match the chosen offer to the native memory used for the free suffix."""
    if "line_course" not in common and "line_course" not in branch:
        return
    _check(branch.get("line_offered") is True, "Unverified plan memory")
    for frame in (common, branch):
        course = frame["line_course"]
        if isinstance(course, dict):
            _check(len(course) == 1, "Invalid course identifier")
            kind, target = next(iter(course.items()))
            _check(
                kind in ("intercept", "cover") and type(target) is int and target >= 0,
                "Invalid course target",
            )
        else:
            _check(course in ("tactical", "garrison"), "Missing plan memory")
            kind = course
        matches = [o for o in common["plan"]["offers"] if o["action"] == frame["played"]]
        _check(len(matches) == 1, "Unidentified plan action")
        expected = [int(kind == label) for label in ("tactical", "garrison", "intercept", "cover")]
        _check(matches[0]["inputs"][-7:-3] == expected, "Plan memory does not match chosen offer")


class PriorRoundingMismatch(ValueError):
    """The two native traces need to be replayed together on one worker."""


def _prior_rounding_only(original, observed):
    # Different CPU math libraries can round the exported f64 prior differently.
    # This classifies a retry only. Never accept these menus as training evidence.
    for left, right in zip(original, observed, strict=True):
        if left == right:
            continue
        x, y = left.get("prior"), right.get("prior")
        if not (
            type(x) is type(y) is float
            and 0 < x <= 1
            and 0 < y <= 1
            and abs(x - y) <= 2 * min(math.ulp(x), math.ulp(y))
            and dict(left, prior=y) == right
        ):
            return False
    return True


def comparison_frame(common, branch):
    """Bind the extra teacher command to the unchanged, pre-intervention menu."""
    if "teacher_index" not in branch:
        return common
    plan = common["plan"]
    new = branch["plan"]
    original, offers = plan["offers"], new["offers"]
    _check(plan["baseline"] == new["baseline"], "Teacher changed the compact menu")
    prefix = offers[: len(original)]
    drift = prefix != original
    if drift:
        _check(
            len(prefix) == len(original) and _prior_rounding_only(original, prefix),
            "Teacher changed the compact menu",
        )
    index = branch["teacher_index"]
    _check(
        type(index) is int
        and 0 <= index < common["legal"]
        and sum(o["source_index"] == index for o in offers) == 1
        and any(o["source_index"] == index and o["action"] == branch["played"] for o in offers),
        "Teacher action does not match its search",
    )
    if len(offers) != len(original):
        _check(
            len(offers) == len(original) + 1
            and len(offers) <= min(128, common["legal"])
            and offers[-1]["source_index"] == index
            and all(o["action"] != branch["played"] for o in original)
            and branch.get("line_offered") is True
            and branch.get("line_course") == "tactical",
            "Invalid tactical offer",
        )
    if drift:
        raise PriorRoundingMismatch("Teacher changed the compact menu prior by roundoff")
    return common if len(offers) == len(original) else dict(common, plan=new)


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
    _check(before["digest"] != after["digest"], "One command trace has two outcomes")
    original = common
    common = comparison_frame(common, branch)
    offers = (common.get("plan") or {}).get("offers", [])
    legal = common["legal"]
    _check(type(legal) is int and legal > 0, "Invalid native action count")
    # Replay records the chosen command, not the planner's shortlist. The
    # unmodified decision must offer both commands to this actual controller.
    if not 2 <= len(offers) <= min(legal, 128):
        return None
    if any("source_index" in o for o in offers):
        indices = [o.get("source_index") for o in offers]
        _check(
            all(type(i) is int and 0 <= i < legal for i in indices)
            and len(set(indices)) == len(indices),
            "Invalid planner action indices",
        )
    actions = [item["action"] for item in offers]
    if actions.count(common["played"]) != 1 or actions.count(branch["played"]) != 1:
        return None
    check_course(common, branch)
    _check(all(math.isfinite(item["logit"]) for item in offers), "Invalid planner score")
    if max(original["plan"]["offers"], key=lambda e: e["logit"])["action"] != common["played"]:
        # Another controller made the stock decision. Do not assign this to the planner.
        return None
    good, bad = (common, branch) if x < y else (branch, common)
    low, high = sorted((x, y))
    menu = [_vector(o["inputs"], 161) for o in offers]
    pos, neg = (actions.index(f["played"]) for f in (good, bad))
    # Native inference cannot distinguish commands that alias in float32.
    vectors = [array("f", v) for v in menu]
    if vectors.count(vectors[pos]) != 1 or vectors.count(vectors[neg]) != 1:
        return None
    width = len(good["policy_inputs"])
    _check(width in (105, 113), "Wrong policy width")
    policy = [_vector(f["policy_inputs"], width) for f in (good, bad)]
    _check(all(z[104] == 0 for z in policy), "Wrong policy side")
    _check(policy[0][105:] == policy[1][105:], "Different policy contexts")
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
        **({"heads_only": True} if common is not original else {}),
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
            frames=[
                {k: row[k] for k in ("attack", "played", "after", "line_course") if k in row}
                for row in ref
            ],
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
            all(same_prefix(u, v) for u, v in zip(a[:i], b[:i], strict=True)),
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


def _matched(path, refs):
    """Length of the contiguous demonstrated line, before a different winning move."""
    for i, (frame, ref) in enumerate(zip(path, refs, strict=False)):
        if any(frame[k] != ref[k] for k in ("attack", "played", "after")) or (
            "line_course" in ref and ref["line_course"] != frame.get("line_course")
        ):
            return i
    return min(len(path), len(refs))


def probe(family, line, rollout, *, max_forced=MAX_DEPTH + 2, redirect=False, review=False):
    """Start free. Force a minimal prefix up to the next unresolved decision.

    Each new probe uses the pupil's *current* stock command, with the original
    action and resulting board. Only a winning free suffix after precisely one
    additional intervention can unlock a preceding decision. A different winning
    continuation counts for the outcome but not for exact line reproduction.
    """
    _check(type(review) is bool and (not review or redirect), "Review requires alternatives")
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
    report = dict(
        free=result, exact=False, forced=[], calls=1, frontier=None, evidence=[], matched=0
    )
    report["free_matched"] = _matched(frames, refs)
    report["first_pivot"] = pivots[0]
    if score == 0:
        report["matched"] = report["free_matched"]
        report["exact"] = report["matched"] == len(refs)
        trial = dict(report, status="free_win")
        if review and max_forced > 0:
            return _redirect(family, line, rollout, frames, trial, review=True)
        return trial
    trial = _follow(family, line, rollout, max_forced, steps, result, frames, report)
    if not redirect or score is None or trial["frontier"] or len(trial["forced"]) >= max_forced:
        return trial
    return _redirect(family, line, rollout, frames, trial, review=review)


def _follow(family, line, rollout, max_forced, steps, result, frames, report):
    refs, pivots = line["frames"], line["pivots"]
    score = _stars(result)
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
            if "line_course" in ref and frame.get("line_course") != ref["line_course"]:
                return dict(report, status="different_course")
            continue
        if "line_course" in frame:
            offers = (frame.get("plan") or {}).get("offers", [])
            if not all(
                sum(o["action"] == cmd for o in offers) == 1
                for cmd in (frame["stock"], ref["played"])
            ):
                return dict(report, status="outside_menu")
        if len(report["forced"]) >= max_forced:
            return dict(report, status="prefix_limit")
        steps[i] = dict(replay=dict(stock=frame["stock"], action=ref["played"], after=ref["after"]))
        child, path = rollout(list(steps))
        report["calls"] += 1
        report["forced"].append(i)
        _check(
            len(path) > i
            and all(t["reply"] == k + 1 for k, t in enumerate(path))
            and all(
                all(actual[k] == known[k] for k in ("attack", "played", "after"))
                and actual["stock"] == frames[j]["stock"]
                for j, (actual, known) in enumerate(zip(path[: i + 1], refs[: i + 1], strict=True))
            ),
            "Native prefix divergence",
        )
        _check(
            all(same_prefix(a, b) for a, b in zip(path[:i], frames[:i], strict=True)),
            "Prefix memory mismatch",
        )
        if path[i].get("line_offered") is False:
            return dict(report, status="outside_menu")
        if "line_course" in path[i]:
            check_course(frame, path[i])
        _check(all(t["played"] == t["stock"] for t in path[i + 1 :]), "Forced suffix")
        new_score = _stars(child)
        report["evidence"].append(dict(reply=i + 1, before=result, after=child))
        if new_score == 0:
            if score is None:
                return dict(report, status="unsettled_comparator")
            # A different learner can fail at a move the teacher played
            # without intervention. Test it against the current free sibling
            # under exactly the same prefix, even outside the old pivot list.
            rec = _label(family, frame, path[i], result, child)
            if rec is None:
                return dict(report, status="outside_menu")
            report["matched"] = _matched(path, refs)
            report["suffix_exact"] = report["matched"] == len(refs)
            report["frontier"] = dict(
                rec, source="pupil", prefix=report["forced"][:-1], off_pivot=i not in pivots
            )
            return dict(report, status="verified")
        result, frames, score = child, path, new_score
    return dict(report, status="suffix_failed")


def _redirect(family, line, rollout, frames, trial, *, review):
    """Try one legal sibling at the first divergence on the pupil's free path."""
    # When a free win reproduced the whole line, challenge its first pivot.
    # The result of that challenge never changes the free trajectory or its status.
    i = trial["first_pivot"] if trial["exact"] else trial["free_matched"]
    if i >= min(len(frames), len(line["frames"])):
        return trial
    frame = frames[i]
    plan = frame.get("plan") or {}
    offers = plan.get("offers", [])
    stock = frame["stock"]
    if sum(o["action"] == stock for o in offers) != 1:
        return trial
    # A previous replay at this decision has already tested the reference.
    skip = [stock]
    if i in trial["forced"]:
        skip.append(line["frames"][i]["played"])
    options = [o for o in offers if o["action"] not in skip]
    if not options:
        return trial
    chosen = max(
        options,
        key=lambda o: (o["action"] == plan["baseline"], o["logit"], o.get("visits", 0)),
    )["action"]
    _check(sum(o["action"] == chosen for o in offers) == 1, "Ambiguous alternative")
    step = dict(offer=dict(stock=stock, action=chosen))
    child, path = rollout(["stock"] * i + [step])
    _check(
        len(path) > i
        and all(t["reply"] == k + 1 for k, t in enumerate(path))
        and all(same_prefix(a, b) for a, b in zip(frames[:i], path[:i], strict=True))
        and path[i]["played"] == chosen
        and path[i].get("line_offered") is True
        and all(t["stock"] == t["played"] for t in path[i + 1 :]),
        "Different alternative or forced continuation",
    )
    check_course(frame, path[i])
    rec = _label(family, frame, path[i], trial["free"], child)
    attempt = dict(reply=i + 1, after=child, prior_status=trial["status"])
    trial.update(calls=trial["calls"] + 1, redirect=attempt)
    if rec is None:
        return trial
    if rec["better_stars"] != 0 or not rec["prefer_forced"]:
        # A reversal of a win, or different losses. Both continuations are
        # free after one sibling action. Keep this out of the victory chain.
        if review:
            trial["comparison"] = dict(rec, source="direct", parent=0)
        return trial
    # Discard the failed reference chain. The new comparison has no prompts
    # before the alternative, and it does not demonstrate the old route.
    return dict(
        trial,
        status="verified",
        matched=trial["free_matched"],
        suffix_exact=False,
        forced=[i],
        evidence=[dict(reply=i + 1, before=trial["free"], after=child)],
        frontier=dict(
            rec, source="pupil", prefix=[], off_pivot=i not in line["pivots"], redirected=True
        ),
    )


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
