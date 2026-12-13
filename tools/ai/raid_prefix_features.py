"""Prefix-only observations from strategy_trace. The rules defender emits sparse plies."""

from collections import Counter
from itertools import islice

from raid_deployment_features import _EXCLUDED, _bounds, _damage, _distance, _ratio, _xy


def _side():
    return dict(
        turns=0,
        moves=0,
        charges=0,
        holds=0,
        hits=0,
        unit_hits=0,
        heavy_hits=0,
        actors=0,
        targets=0,
        repeat_target=0,
        max_focus=0,
        first_hit=0,
        late_hits=0,
        travel=0,
        approach=0,
        unit_damage_est=0,
        unit_losses_est=0,
        pressure_est=0,
        close_hits=0,
        attack_distance=0,
    )


def features(position: dict, moves, plies: int) -> dict[str, float]:
    """Summarize observed actions up to and including the absolute ply limit.

    Read only starting units and visible actions, HQ health and running stars.
    The side prefix denotes the acting side. Unit damage and enemy losses are
    estimates from named actors only. Support fire and unlogged replies are
    not reconstructed. Distances use the last visible coordinates. Attack
    approach refers to the original scoring footprints, defence approach to
    visible raider positions. The late window is relative to the given limit.
    """
    if type(plies) is not int or plies < 0:
        raise ValueError("Expected a non-negative ply limit")
    units = position["units"]
    hq = next((u for u in units if u.get("id") == 1000 and u["hp"] > 0), None)
    boxes = [
        _bounds(u)
        for u in units
        if u.get("id") not in _EXCLUDED
        and u["kind"] in {"building", "decor"}
        and u["hp"] > 0
        and not u.get("damaged")
    ]
    cells = [_xy(u) for u in units]
    hp = [max(0, u["hp"]) for u in units]
    hq_initial = hq_hp = hq["hp"] if hq else 0
    sides = {"attack": _side(), "defence": _side()}
    actors = {k: set() for k in sides}
    targets = {k: Counter() for k in sides}
    last = dict.fromkeys(sides)
    out = dict(
        last_ply=0,
        stars=0,
        first_star=0,
        hq_damage=0,
        hq_fraction=0,
        first_hq_hit=0,
        hq_down=0,
        hq_hits=0,
        scoring_hits=0,
        scoring_targets=0,
        tower_hits=0,
        obstruction_hits=0,
        hq_approach=0,
        finish=0,
    )
    scoring = set()
    # With a scripted defender the recorded sequence can be 1,3,5,... .
    # islice also prevents fetching the next event when every ply was logged.
    for event in islice(moves, plies):
        ply = event["ply"]
        if type(ply) is not int or ply <= out["last_ply"]:
            raise ValueError("Expected strictly increasing positive trace plies")
        if ply > plies:
            break
        side = event["side"]
        stats = sides[side]
        stats["turns"] += 1
        out["last_ply"] = ply
        out["stars"] = event.get("stars", out["stars"])
        if out["stars"] and not out["first_star"]:
            out["first_star"] = ply
        hq_before = hq_hp
        if hq and "headquarters_hp" in event:
            hq_hp = max(0, event["headquarters_hp"] or 0)
            if hq_hp < hq_initial and not out["first_hq_hit"]:
                out["first_hq_hit"] = ply
        action = event["action"]
        if action == "finish":
            out["finish"] = 1
            break
        if action == "hold":
            stats["holds"] += 1
            continue
        ((kind, args),) = action.items()
        if kind not in ("move", "charge", "shot"):
            raise ValueError("Unexpected trace action")
        i = args["actor"]
        if type(i) is not int or not 0 <= i < len(units):
            raise ValueError("Invalid trace actor")
        actors[side].add(i)
        if kind in ("move", "charge"):
            a, b = cells[i], tuple(args["cell"])
            stats["moves"] += kind == "move"
            stats["charges"] += kind == "charge"
            stats["travel"] += max(abs(a[0] - b[0]), abs(a[1] - b[1]))
            if side == "attack" and hq_before > 0:
                out["hq_approach"] += _distance(a, _bounds(hq)) - _distance(b, _bounds(hq))
            if side == "attack":
                goals = boxes
            else:
                goals = [
                    (*cells[j], *cells[j])
                    for j, u in enumerate(units)
                    if u.get("own") and hp[j] > 0
                ]
            if goals:
                stats["approach"] += min(_distance(a, g) for g in goals) - min(
                    _distance(b, g) for g in goals
                )
            cells[i] = b
            if kind == "move":
                continue
        j = args["target"]
        if type(j) is not int or not 0 <= j < len(units):
            raise ValueError("Invalid trace target")
        t = units[j]
        mobile = t["kind"] == "unit"
        d = _distance(cells[i], (*cells[j], *cells[j]) if mobile else _bounds(t))
        stats["attack_distance"] += d
        stats["close_hits"] += d <= 1
        stats["hits"] += 1
        stats["late_hits"] += ply > plies // 2
        stats["first_hit"] = stats["first_hit"] or ply
        stats["repeat_target"] += last[side] == j
        last[side] = j
        targets[side][j] += 1
        if mobile:
            stats["unit_hits"] += 1
            stats["heavy_hits"] += bool(t.get("heavy"))
            damage = min(hp[j], _damage(units[i], t))
            stats["unit_damage_est"] += damage
            hp[j] -= damage
            stats["unit_losses_est"] += damage > 0 and hp[j] == 0
        elif side == "attack":
            if t.get("id") in _EXCLUDED:
                out["obstruction_hits"] += 1
            else:
                out["scoring_hits"] += 1
                scoring.add(j)
            out["hq_hits"] += t is hq
            out["tower_hits"] += t.get("attack", 0) > 0 and t.get("appropriate", True)
    out["scoring_targets"] = len(scoring)
    out["hq_damage"] = hq_initial - hq_hp
    out["hq_fraction"] = _ratio(hq_initial - hq_hp, hq_initial)
    out["hq_down"] = hq_initial > 0 and hq_hp == 0
    out["exchange"] = min(v["unit_hits"] for v in sides.values())
    for side, stats in sides.items():
        stats["actors"] = len(actors[side])
        stats["targets"] = len(targets[side])
        stats["max_focus"] = max(targets[side].values(), default=0)
        stats["attack_distance"] = _ratio(stats["attack_distance"], stats["hits"])
        enemy_hp = sum(
            u["hp"]
            for u in units
            if u["kind"] == "unit" and u["hp"] > 0 and u.get("enemy" if side == "attack" else "own")
        )
        stats["pressure_est"] = _ratio(stats["unit_damage_est"], enemy_hp)
        out.update({side + "_" + k: v for k, v in stats.items()})
    return {"early_" + k: float(v) for k, v in out.items()}
