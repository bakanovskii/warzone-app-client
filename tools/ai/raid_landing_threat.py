"""Estimate extra enemy fire from a charge on a replayed deployment board."""

from collections import deque


def _adjacent(cell, width, height):
    x, y = cell
    for j in range(max(y - 1, 0), min(y + 2, height)):
        for i in range(max(x - 1, 0), min(x + 2, width)):
            if (i, j) != cell:
                yield i, j


def _landings(start, speed, heavy, terrain, width, height):
    seen = {start}
    pending = deque([(start, 0)])
    while pending:
        p, d = pending.popleft()
        if d >= speed:
            continue
        for q in _adjacent(p, width, height):
            if q in seen:
                continue
            seen.add(q)
            kind = terrain[q[1] * width + q[0]]
            if kind == "0":
                yield q
            elif heavy or kind != "1":
                continue
            pending.append((q, d + 1))


def charge_sources(board):
    """Map raider slots to defenders able to join only by moving before firing.

    The native teacher exports a cropped collision map. Only paths inside it
    are considered. Start positions are frozen before the first order. Moving
    or removing a unit can change the set of replies. Use the maximum raw power
    among these slots as an extra feature, since only one shooter can charge.
    """
    height, width = board["shape"]
    terrain = board["terrain"]
    if min(height, width) <= 0 or len(terrain) != width * height or set(terrain) - set("012"):
        raise ValueError("Invalid teacher collision map")
    units = board["units"]
    cells = {}
    for i, u in enumerate(units):
        if not u[16] or not (u[12] or (u[13] and u[11])):
            continue
        x, y = u[:2]
        if not (0 <= x < width and 0 <= y < height and int(x) == x and int(y) == y):
            raise ValueError("Active unit outside the teacher collision map")
        cells[i] = (int(x), int(y))
    out = {i: [] for i in cells if units[i][12]}
    for j, (x, y) in cells.items():
        u = units[j]
        if not (u[13] and u[11] and u[6] > 0):
            continue
        speed = min(64, int(u[8] * 8))
        candidates = [
            i
            for i in out
            if u[7] * 8 < max(abs(x - cells[i][0]), abs(y - cells[i][1])) <= speed + 1
        ]
        if not candidates:
            continue
        stops = set(_landings((x, y), speed, u[10], terrain, width, height))
        for i in candidates:
            if not stops.isdisjoint(_adjacent(cells[i], width, height)):
                out[i].append(j)
    return out


def extra_power(board):
    """Additional raw attack before resistances and target-specific bonuses."""
    units = board["units"]
    return {
        i: max((units[j][6] * 16 for j in sources), default=0)
        for i, sources in charge_sources(board).items()
    }
