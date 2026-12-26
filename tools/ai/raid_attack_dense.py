"""Decode sequential native observations without expanding unused movement menus.

A delta is relative to the preceding emitted paid position. Intervening free
commands carry history only. The next delta already includes their effects.
This projection is sufficient for the v5 policy, not for battle simulation.
"""

import gzip
import json

import numpy as np

if __package__:
    from . import raid_attack_human as human
else:
    import raid_attack_human as human


def _pairs(values, live):
    if not values:
        return np.empty((2, 0), dtype=np.int64)
    pairs = np.asarray(values)
    if (
        pairs.shape != (len(values), 2)
        or pairs.dtype.kind != "i"
        or pairs.min() < 1
        or pairs.max() > len(live)
        or not live[pairs - 1].all()
    ):
        raise ValueError("Invalid combat pair")
    return pairs.T


def encode(board, row):
    """Build the same v5 tensor inputs and conditional targets as human.example."""
    kind, actor, target, cx, cy = row["label"]
    h, w = board["shape"]
    if (
        row["kind"] != kind
        or kind not in ("fire", "move")
        or any(type(i) is not int for i in (actor, target, cx, cy))
        or (kind == "fire" and (actor != 0 or target <= 0 or (cx, cy) != (-1, -1)))
        or (kind == "move" and (actor <= 0 or target != 0 or row["economic"]))
    ):
        raise ValueError("Invalid paid order")
    counts = np.zeros(len(board["units"]), dtype=np.int64)
    actions = []
    for slot, runs in row["moves"]:
        if type(slot) is not int or not 1 <= slot <= len(counts) or counts[slot - 1] or not runs:
            raise ValueError("Invalid mover")
        for p, n in runs:
            if type(p) is not int or type(n) is not int or p < 0 or n < 1 or p // w + n > h:
                raise ValueError("Invalid vertical movement run")
            counts[slot - 1] += n
            if slot == actor:
                actions.extend([2, slot, 0, p % w, p // w + j] for j in range(n))
    # Only the conditional destination head receives the chosen mover's cells.
    x = human.spatial.encode(dict(board, globals=row["globals"], actions=actions))
    if counts[~x["live"]].any():
        raise ValueError("Dead mover in menu")
    shots = _pairs(row["shots"], x["live"])
    charges = _pairs(row["charges"], x["live"])
    extra = human.menu_features(x["units"], *shots, *charges, counts)
    if kind == "fire":
        if target > len(extra) or not extra[target - 1, :2].any():
            raise ValueError("Unreachable target")
        label = (0, target - 1, 0)
    else:
        matches = [i for i, a in enumerate(actions) if a[3] == cx and a[4] == cy]
        if len(matches) != 1:
            raise ValueError("Missing or repeated destination")
        label = (1, actor - 1, matches[0])
    return dict(
        grid=np.packbits(x["raster"], axis=0)[0],
        g=x["g"],
        units=x["units"],
        xy=x["xy"],
        live=x["live"],
        extra=extra,
        command=x["command"].astype(np.int16),
        geometry=x["geometry"],
    ), label


def samples(decisions, split):
    """Yield the standard trainer records, plus prior order and free-event history."""
    board = None
    seen = set()
    with gzip.open(decisions, "rb") as stream:
        for line in stream:
            row = json.loads(line)
            kind = row["kind"]
            if kind == "start":
                raid = row["raid"]
                group = split[str(raid)]
                if (
                    raid in seen
                    or group["split"] not in ("fit", "test", "exclude")
                    or any(type(row[k]) is not bool for k in ("old", "bot"))
                    or any(k in group and group[k] is not row[k] for k in ("old", "bot"))
                    or (group["split"] != "exclude" and group.get("seen_spatial", False))
                ):
                    raise ValueError("Repeated raid or inconsistent split")
                seen.add(raid)
                h, w = row["shape"]
                terrain = bytearray(row["terrain"], "ascii")
                if not 0 < h <= 512 or not 0 < w <= 512 or len(terrain) != h * w:
                    raise ValueError("Bad compact map dimensions")
                board = dict(shape=row["shape"], units=row["units"])
                old, bot = row["old"], row["bot"]
                previous, free, step = None, [], -1
                continue
            if board is None or row.get("raid", raid) != raid or row["step"] <= step:
                raise ValueError("Missing start or unordered replay")
            step = row["step"]
            if kind in ("free_move", "free_skip"):
                free.append(row)
                continue
            if kind in ("break", "paid_skip"):
                previous, free = None, []
                continue
            if (
                kind not in ("move", "fire")
                or row["raid"] != raid
                or row["prev"] != previous
                or type(row["economic"]) is not bool
            ):
                raise ValueError("Broken prefix or invalid decision")
            if group["split"] != "exclude":
                for slot, unit in row["units"]:
                    if not 1 <= slot <= len(board["units"]):
                        raise ValueError("Unknown unit in delta")
                    board["units"][slot - 1] = unit
                for pos, tile in row["terrain"]:
                    if not 0 <= pos < len(terrain) or tile not in (0, 1, 2):
                        raise ValueError("Invalid terrain delta")
                    terrain[pos] = 48 + tile
                board["terrain"] = terrain.decode("ascii")
                x, label = encode(board, row)
                yield (
                    x,
                    label,
                    dict(
                        raid=raid,
                        step=step,
                        family=group["family"],
                        split=group["split"],
                        bot=bot,
                        old=old,
                        economic=row["economic"],
                        previous=tuple(previous) if previous else None,
                        free=tuple(free),
                    ),
                )
            previous, free = row["label"], []
