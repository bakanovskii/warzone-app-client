"""Static PvP deployment features. Supply the mission and a deployed starting position.

Counts and distances are in game units. Fractions use zero for an empty denominator.
Fit any scaling on training families only. The observable inputs are the board and
unit properties, including the unit type codes used by the game's objective rules.
"""

from collections import deque
from itertools import combinations, product
from math import fsum

_NEIGHBOURS = tuple(p for p in product((-1, 0, 1), repeat=2) if p != (0, 0))
_OFFSET = 16  # Mission obstacles and locked runs use local coordinates.
_EXCLUDED = {3001, 3002, 3010, 3011, 1026, 1028}  # pvp::eligible


def _ratio(total, count):
    return total / count if count else 0.0


def _xy(u):
    return int(u["x"]), int(u["y"])


def _bounds(u):
    # Unit::size and Unit::distance_from use floor division for even footprints.
    x, y = _xy(u)
    w, h = u.get("w", 1), u.get("h", 1)
    if u.get("direction", "se") not in {"se", "nw"}:
        w, h = h, w
    x -= w // 2
    y -= h // 2
    return x, y, x + w - 1, y + h - 1


def _distance(cell, box):
    x, y = cell
    left, top, right, bottom = box
    return max(0, left - x, x - right, top - y, y - bottom)


def _terrain(mission, units):
    """Battle::collisions. Missing cells are blocked, 0 is free and 1 is light."""
    x, y, w, h = mission.get("fog", (0, 0, 128, 128))
    grid = dict.fromkeys(product(range(x, x + w), range(y, y + h)), 0)
    for u in units:
        mobile = u["kind"] == "unit"
        left, top, right, bottom = _bounds(u)
        value = 1 if mobile and not u.get("heavy") else 2
        for p in product(range(left, right + 1), range(top, bottom + 1)):
            if grid.get(p) == 0:
                grid[p] = value
    # All raid obstacle definitions in the pack have a one-cell footprint.
    for obj in mission.get("obstacles", ()):
        p = tuple(v + _OFFSET for v in _xy(obj))
        if grid.get(p) == 0:
            grid[p] = 2
    for x, y, v in mission.get("map_data", ()):
        if v == 7000 and (x, y) in grid:
            grid[x, y] = 2
    for i, runs in enumerate(mission.get("locked", ())):
        if isinstance(runs, list):
            for start, end in zip(runs[::2], runs[1::2], strict=False):
                for j in range(start, end):
                    p = i + _OFFSET, j + _OFFSET
                    if grid.get(p) == 0:
                        grid[p] = 2
    return grid


def _charge_cells(grid, actor):
    """Landing cells for ability 10. Only light units may cross other light units."""
    start = _xy(actor)
    x, y = start
    speed = min(64, max(0, actor["speed"]))
    limit = 0 if actor.get("heavy") else 1
    dist = {start: 0}

    def neighbours(p):
        for dx, dy in _NEIGHBOURS:
            q = p[0] + dx, p[1] + dy
            if 1 <= q[0] <= 126 and 1 <= q[1] <= 126 and grid.get(q, 2) <= limit:
                yield q

    if actor.get("own"):
        # Attack uses the original row-major distance_map sweeps. A BFS can
        # produce additional landing cells where the first sweep locks a detour.
        cells = tuple(product(range(x - speed, x + speed + 1), range(y - speed, y + speed + 1)))
        seen = set()
        changed = True
        while changed:
            changed = False
            for p in cells:
                if p in seen or p not in dist:
                    continue
                seen.add(p)
                for q in neighbours(p):
                    if q not in seen and dist.get(q, 16384) > dist[p] + 1:
                        dist[q] = dist[p] + 1
                        changed = True
    else:
        # Defence uses charge_field, which visits cells in breadth-first order.
        queue = deque([start])
        while queue:
            p = queue.popleft()
            if dist[p] < speed:
                for q in neighbours(p):
                    if q not in dist:
                        dist[q] = dist[p] + 1
                        queue.append(q)
    return [p for p, d in dist.items() if p == start or (grid[p] == 0 and d <= speed)]


def _damage(actor, target):
    value = actor["attack"]
    if actor.get("ability") == 11 and target["kind"] == "unit" and not target.get("heavy"):
        value *= 2
    if (
        actor["kind"] == "unit"
        and not actor.get("heavy")
        and target["kind"] == "unit"
        and target.get("ability") == 7
    ):
        value = (value + 1) // 2
    return value


def _pressure(actors, targets):
    """Pressure on each independent target from direct support plus one charge.

    The same actor may threaten several targets. These are potential attacks from
    the fixed position, not simultaneous damage or a prediction of battle outcome.
    """
    active = set()
    direct = set()
    losses = kills = touched = 0
    for target in targets:
        box = _bounds(target)
        support = charge = 0
        for i, (actor, landings) in enumerate(actors):
            d = _distance(_xy(actor), box)
            if d <= actor["distance"]:
                support += _damage(actor, target)
                direct.add(i)
            elif (
                landings
                and d <= actor["speed"] + 1
                and any(_distance(p, box) == 1 for p in landings)
            ):
                charge = max(charge, _damage(actor, target))
            else:
                continue
            active.add(i)
        potential = support + charge
        touched += potential > 0
        losses += min(target["hp"], potential)
        kills += potential >= target["hp"]
    return dict(
        active=len(active),
        direct=len(direct),
        targets=touched,
        kills=kills,
        pressure=_ratio(losses, sum(u["hp"] for u in targets)),
    )


def _gaps(units, targets):
    boxes = [_bounds(t) for t in targets]
    return [min((_distance(_xy(u), b) for b in boxes), default=0) for u in units]


def features(mission: dict, position: dict) -> dict[str, float]:
    """Return fixed-order features from a raid start without reading labels or metadata.

    Army and guard contact refers to mobile units only. A unit is active when
    it can hit a target now, including legal charges. Incoming pressure also
    includes towers. Pressure is the fraction of target HP threatened when
    considering each target separately. Kills count potentially lethal hits.
    HQ mean moves is a geometric lower bound measured in movement budgets.
    Missing target classes have zero distances and zero counts.
    """
    units = [
        u
        for u in position["units"]
        if not u.get("pending") and (u["hp"] > 0 if u["kind"] == "unit" else not u.get("damaged"))
    ]
    grid = _terrain(mission, units)
    army = [u for u in units if u.get("own") and u["kind"] == "unit"]
    guards = [u for u in units if u.get("enemy") and u["kind"] == "unit"]
    structures = [
        u for u in units if u["kind"] in {"building", "decor"} and u["hp"] > 0 and not u.get("own")
    ]
    towers = [u for u in structures if u.get("attack", 0) > 0 and u.get("appropriate", True)]
    scoring = [u for u in structures if u["id"] not in _EXCLUDED]
    hq = [u for u in scoring if u["id"] == 1000]

    def ready(group):
        return [
            (u, _charge_cells(grid, u) if u.get("ability") == 10 else ())
            for u in group
            if u["attack"] > 0
        ]

    raiders, defenders, batteries = ready(army), ready(guards), ready(towers)
    out = {}
    for name, group in (("army", army), ("guard", guards)):
        out.update(
            {
                name + "_count": len(group),
                name + "_hp": sum(u["hp"] for u in group),
                name + "_attack": sum(u["attack"] for u in group),
                name + "_ranged_share": _ratio(sum(u["distance"] >= 4 for u in group), len(group)),
                name + "_mobile_share": _ratio(
                    sum(u.get("ability") == 10 for u in group), len(group)
                ),
                name + "_heavy_share": _ratio(sum(bool(u.get("heavy")) for u in group), len(group)),
            }
        )
    out.update(
        tower_count=len(towers),
        scoring_count=len(scoring),
        scoring_hp=sum(u["hp"] for u in scoring),
        hq_hp=sum(u["hp"] for u in hq),
        blocked_fraction=_ratio(sum(v == 2 for v in grid.values()), len(grid)),
        local_free_fraction=_ratio(
            sum(
                grid.get((x + dx, y + dy)) == 0 for x, y in map(_xy, army) for dx, dy in _NEIGHBOURS
            ),
            8 * len(army),
        ),
    )
    pairs = [max(abs(x - a), abs(y - b)) for (x, y), (a, b) in combinations(map(_xy, army), 2)]
    out.update(
        army_diameter=max(pairs, default=0),
        army_spread=_ratio(sum(pairs), len(pairs)),
        army_close_share=_ratio(sum(d <= 3 for d in pairs), len(pairs)),
    )
    for name, targets in (("guard", guards), ("tower", towers), ("hq", hq), ("scoring", scoring)):
        gaps = _gaps(army, targets)
        out[name + "_min_distance"] = min(gaps, default=0)
        out[name + "_mean_distance"] = _ratio(sum(gaps), len(gaps))
    out["hq_mean_moves"] = _ratio(
        fsum(
            max(0, d - u["distance"]) / max(1, u["speed"])
            for d, u in zip(_gaps(army, hq), army, strict=True)
        ),
        len(army),
    )
    attack = _pressure(raiders, guards)
    defence = _pressure(defenders, army)
    for name, stats in (("army", attack), ("guard", defence)):
        out.update({name + "_" + k: v for k, v in stats.items()})
    out["mutual_active"] = min(attack["active"], defence["active"])
    out["hot"] = out["mutual_active"] >= 3
    combined = _pressure(defenders + batteries, army)
    out.update(
        exposed_share=_ratio(combined["targets"], len(army)),
        incoming_pressure=combined["pressure"],
        threatened_losses=combined["kills"],
    )
    for name, targets in (("hq", hq), ("scoring", scoring), ("tower", towers)):
        stats = _pressure(raiders, targets)
        out[name + "_active"] = stats["active"]
        out[name + "_pressure"] = stats["pressure"]
        if name == "scoring":
            out["scoring_reachable_share"] = _ratio(stats["targets"], len(scoring))
            out["scoring_kills"] = stats["kills"]
    return {k: float(v) for k, v in out.items()}
