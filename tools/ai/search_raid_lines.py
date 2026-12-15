"""Bounded beam search over native Siege replies, with separate terminal selection.

The evaluator receives a batch of equally long tuples and a ply limit. Each tuple specifies
which proposal to recompute on the actual board at each reply. It returns one
list of results per tuple, in a fixed order of opposing checkpoints. No results
from the control opponents are used here.
"""

import json
import math

STEPS = ("stock", "puct", "shot", "move", "screen", "focus", "unvisited")


def outcome(row):
    if row.get("settled_at_stop") is not None:
        raise ValueError("Synthetic settlements cannot supply payouts")
    stars = row["stars"]
    if row["stop"] == "terminal":
        if type(stars) is not int or stars not in range(4):
            raise ValueError("Invalid terminal payout")
    elif row["stop"] not in ("turn_limit", "repetition") or stars is not None:
        raise ValueError("Unsettled lines cannot supply payouts")
    return stars


def isolate_replies(paths, histories):
    """Plan one-decision comparisons for one start, opponent and controller.

    Each returned path hands control back to stock after the chosen action.
    Reuse an existing full game only if it already played the same commands.
    Forks list (reply index, [(planned index, source index), ...]).
    """

    def command(value):
        return json.dumps(value, sort_keys=True, allow_nan=False)

    def effective(history):
        length = len(history)
        while length and history[length - 1]["played"] == history[length - 1]["stock"]:
            length -= 1
        return tuple((command(t["attack"]), command(t["played"])) for t in history[:length])

    nodes, existing = {}, {}
    for i, (path, history) in enumerate(zip(paths, histories, strict=True)):
        if len(path) != 5 or path[-1] != "stock" or not set(path) <= set(STEPS) or len(history) > 5:
            raise ValueError("Expected four proposals then stock")
        prefix = ()
        for j, t in enumerate(history):
            if t["reply"] != j + 1 or (path[j] == "stock" and t["stock"] != t["played"]):
                raise ValueError("Invalid recorded command")
            if j == 4:
                break
            attack, played = command(t["attack"]), command(t["played"])
            position, actions = nodes.setdefault(prefix, ((attack, t["stock"]), {}))
            if position != (attack, t["stock"]):
                raise ValueError("Inconsistent opponent or stock at fork")
            actions.setdefault(played, i)
            prefix += ((attack, played),)
        existing.setdefault(effective(history[:4]), i)

    planned, reuse, forks, indices = [], {}, [], {}
    for prefix, (_, actions) in nodes.items():
        if len(actions) < 2:
            continue
        options = []
        for i in actions.values():
            key = effective(histories[i][: len(prefix) + 1])
            if key not in indices:
                index = indices[key] = len(planned)
                planned.append(tuple(paths[i][: len(key)]) + ("stock",) * (5 - len(key)))
                if key in existing:
                    reuse[index] = existing[key]
            options.append((indices[key], i))
        forks.append((len(prefix), options))
    return planned, reuse, forks


def prefix_cost(row):
    """Use a provisional score only to prune branches, never to label games."""
    stars = outcome(row)
    if stars is not None:
        return -10.0 if stars == 0 else 10.0 + stars
    if row["stop"] == "repetition" or not row["frames"]:
        return 9.0
    last = row["frames"][-1]
    material = last["material"]
    if not math.isfinite(material) or not -1 <= material <= 1:
        raise ValueError("Invalid material estimate")
    return 2 * last["stars"] + material


def expand(active):
    """Expand every surviving history, including the stock prefix."""
    return [path + (step,) for path in active for step in STEPS]


def prune(paths, rows, opponents, width):
    """Retain stock and up to width - 1 distinct lines on a common layer."""
    if not paths or opponents < 1 or not 2 <= width <= 64:
        raise ValueError("Invalid beam parameters")
    ply = len(paths[0])
    if not 1 <= ply <= 32 or paths[0] != ("stock",) * ply:
        raise ValueError("Missing stock prefix")
    if any(len(path) != ply or not set(path) <= set(STEPS) for path in paths):
        raise ValueError("Invalid path")
    unique = {}
    for path, group in zip(paths, rows, strict=True):
        if len(group) != opponents:
            raise ValueError("Missing opponent")
        # Full command histories, including replies by each attacker.
        key = tuple(row["digest"] for row in group)
        if not all(key):
            raise ValueError("Missing command digest")
        scores = [prefix_cost(row) for row in group]
        unique.setdefault(key, (sum(scores), max(scores), path))
    stock = ("stock",) * ply
    best = sorted(unique.values(), key=lambda item: item[:2])
    alternatives = [path for _, _, path in best if path != stock]
    return [stock, *alternatives[: width - 1]]


def select(lines, results, opponents):
    """Choose only using complete paired settlements. Prefer stock on ties."""
    if not lines or not lines[0] or set(lines[0]) != {"stock"} or opponents < 1:
        raise ValueError("First candidate must be stock")
    if len(set(lines)) != len(lines):
        raise ValueError("Duplicate candidate")
    table = []
    for line, group in zip(lines, results, strict=True):
        if len(group) != opponents or len(line) != len(lines[0]):
            raise ValueError("Incomplete comparison")
        table.append([outcome(r) for r in group])
    if any(None in scores for scores in table):
        return 0, "missing"
    best = max(range(len(table)), key=lambda i: (table[i].count(0), -sum(table[i])))
    if best == 0:
        return 0, "stock"
    return best, "wins" if table[best].count(0) > table[0].count(0) else "stars"


def search(evaluate, opponents, *, depth=4, width=4, limit=640):
    """Plan one opening using the same fixed opponents throughout search."""
    if not 1 <= depth <= 32 or limit < 2 * depth or opponents < 1 or not 2 <= width <= 64:
        raise ValueError("Invalid search limits")
    active = [()]
    for reply in range(1, depth + 1):
        paths = expand(active)
        active = prune(paths, evaluate(paths, 2 * reply), opponents, width)
    settled = evaluate(active, limit)
    index, reason = select(active, settled, opponents)
    return active[index], reason, active
