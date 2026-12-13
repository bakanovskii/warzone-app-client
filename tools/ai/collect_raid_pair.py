"""One complete native defence menu per raid and deterministic variant."""

import json
import math
from hashlib import sha256


def _check(ok, message):
    if not ok:
        raise ValueError(message)


def _vector(v, width):
    _check(len(v) == width and all(math.isfinite(x) for x in v), "Invalid branch input")
    return v


def _paid(outcome):
    payout = outcome["payout"]
    stop = outcome["termination"]
    _check(not outcome.get("settled_at_stop"), "Synthetic settlement")
    _check(stop in ("terminal", "turn_limit", "repetition"), "Unknown stopping condition")
    _check((payout is not None) == (stop == "terminal"), "Inconsistent official payout")
    if payout is None:
        return None
    stars = payout["stars"]
    _check(type(stars) is int and stars in range(4), "Invalid official stars")
    return stars


def _menu(job, root):
    (base,) = root["afterstates"]
    offers = root["offers"]
    probes = [dict(o["probe"], history_choice=True) for o in offers]
    actions = [root["selected"]] + [p["action"] for p in probes]
    _check(all(p["ply"] == root["ply"] for p in probes), "Probe at wrong ply")
    _check(all(a not in actions[:i] for i, a in enumerate(actions)), "Repeated command")
    stock = root["reference"]
    _check(stock in actions, "Missing pre-scorer reference")
    local = [_vector(s["local"], 56) for s in [base, *offers]]
    menu = {k: job[k] for k in ("family", "placement", "attack", "split")}
    for field in ("match_parent", "attack_sha256", "layout_digest"):
        if field in job:
            menu[field] = job[field]
    menu.update(
        reply=root["ply"] // 2,
        history=_vector(root["history"], 16),
        actions=actions,
        stock=stock,
        stock_index=actions.index(stock),
        x=[_vector(s["features"], 135) for s in [base, *offers]],
        local=local,
        terminal=[(base["payout"] or {}).get("stars")] + [s["terminal_stars"] for s in offers],
    )
    menu.update(
        courses=[root["selected_course"], *(p.get("course") for p in probes)],
        mix_action=root["mix_action"],
        budget_before=root["budget_before"],
        continuation=job["continuation"],
    )
    _check(menu["mix_action"] in actions, "Missing parent action")
    _check(1 <= menu["budget_before"] <= 8, "Missing intervention budget")
    return menu, probes


def _audit(policy, probes):
    return dict(
        archived_budget=32,
        audit=dict(
            candidate=policy,
            reference=policy,
            attacker="archived_attack",
            trace=True,
            probes=probes,
        ),
        shared_attack_search=True,
        shared_defence_search=True,
        repetition_challenges=0,
    )


def _inspect(policy, moves, ply, probes):
    original = moves[ply - 1]["action"]
    return dict(
        archived_budget=32,
        counterplay=dict(
            defender=policy,
            strategy="archived_attack",
            repetition_challenges=0,
            attack_prefix=[m["action"] for m in moves[:ply:2]],
            original_response=original,
            replacement=dict(ply=ply, action=original),
            root_alternatives=probes,
            export_afterstates=True,
        ),
    )


def _prefix(moves, ply):
    visible = [[m["side"], m["action"]] for m in moves[: ply - 1]]
    return sha256(json.dumps(visible, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def _parent_first(menu, menu_order=None):
    # The observed policy may have overridden Mix. Keep all columns aligned.
    mix = menu["actions"].index(menu["mix_action"])
    indices = list(range(len(menu["actions"])))
    if menu_order is not None:
        indices = [menu["actions"].index(a) for a in menu_order]
        _check(sorted(indices) == list(range(len(menu["actions"]))), "Invalid native order")
    order = [mix] + [i for i in indices if i != mix]
    for k in ("actions", "courses", "terminal", "x", "local", "y", "stops"):
        menu[k] = [menu[k][i] for i in order]
    menu["played_index"] = order.index(0)
    menu["stock_index"] = menu["actions"].index(menu["stock"])


def run(job, arena):
    """Call a native arena(turns, requests) with the same policy for tracing and forks.

    Assign a reply band before play. Never use a future star or outcome to select
    a decision. A missing reply stays missing, including after early termination.
    """
    variant = job["variant"]
    _check(type(variant) is int and 0 <= variant < 23, "Invalid variant")
    _check(job["split"] in ("train", "valid"), "Do not mine closed test games")
    policy = job["policy"]
    _check(policy and job["continuation"], "A policy and its fingerprint are required")
    replies = (2, 6, 13, 3, 7, 14, 4, 8, 15, 5, 9, 16, 10, 17, 11, 18, 12, 19, 20, 21, 22, 23, 24)
    start = job.get("reply", replies[variant])
    _check(type(start) is int and 1 <= start <= 320, "Invalid reply")
    limit = max(48, 2 * start)
    (initial,) = arena(limit, [_audit(policy, [])])
    moves = initial["audit"]["moves"]["candidate"]
    for i, move in enumerate(moves, 1):
        _check(
            move["ply"] == i and move["side"] == ("attack" if i % 2 else "defence"),
            "Non-contiguous trace",
        )
    # Inspect the assigned reply only. No fallback to early or pre-star replies.
    ply = 2 * start
    if ply > len(moves):
        return dict(rows=[], status="ended", variant=variant)
    (response,) = arena(max(54, limit), [_inspect(policy, moves, ply, [])])
    root = response["counterplay"]
    _check(root["ply"] == ply and root["selected"] == moves[ply - 1]["action"], "Changed prefix")
    if not root["eligible"] or not root["offers"]:
        return dict(
            rows=[],
            status="no_options",
            variant=variant,
            budget_before=root.get("budget_before"),
            eligible=root["eligible"],
            already_conceded=root.get("stars_before_reply"),
            reply=start,
        )
    menu, probes = _menu(job, root)

    (checked,) = arena(max(54, limit), [_inspect(policy, moves, ply, probes)])
    check = checked["counterplay"]
    _check(
        check["eligible"]
        and check["mix_action"] == menu["mix_action"]
        and check["budget_before"] == menu["budget_before"]
        and check["selected_course"] == menu["courses"][0]
        and check["reference"] == menu["stock"]
        and check["history"] == menu["history"]
        and check["selected"] == menu["actions"][0],
        "Changed prefix at native verification",
    )
    for i, (state, x) in enumerate(zip(check["afterstates"], menu["x"], strict=True)):
        _check(
            state["features"] == x and (state["payout"] or {}).get("stars") == menu["terminal"][i],
            "Native replay disagrees with proposed afterstate",
        )
        if menu["local"] is not None:
            _check(state["local"] == menu["local"][i], "Changed local action features")

    (full,) = arena(640, [_audit(policy, probes)])
    report = full["audit"]
    played = report["moves"]["candidate"]
    _check(
        [(v["side"], v["action"]) for v in played[:ply]]
        == [(v["side"], v["action"]) for v in moves[:ply]],
        "Settlement prefix changed",
    )
    _check(
        report["candidate"]["payout"] == report["reference"]["payout"],
        "Reference settlement changed",
    )
    outcomes = [report["candidate"]]
    for p in probes:
        (fork,) = [
            b
            for b in report["forks"]
            if b.get("history_choice")
            and b["ply"] == ply
            and b["replacement"] == p["action"]
            and b.get("course") == p.get("course")
        ]
        _check(fork["original"] == menu["actions"][0], "Wrong fork origin")
        outcomes.append(fork["settlement"])
    menu["y"] = [_paid(outcome) for outcome in outcomes]
    _check(
        all(t is None or t == y for t, y in zip(menu["terminal"], menu["y"], strict=True)),
        "Terminal outcome changed in continuation",
    )
    menu["stops"] = [o["termination"] for o in outcomes]
    menu["prefix"] = _prefix(moves, ply)
    _check(check["stars_before_reply"] == root["stars_before_reply"], "Changed pre-reply score")
    menu["already_conceded"] = root["stars_before_reply"]
    _parent_first(menu, root["menu_order"])
    return dict(
        rows=[menu],
        status="ok",
        variant=variant,
        reply=menu["reply"],
        stops=menu["stops"],
    )
