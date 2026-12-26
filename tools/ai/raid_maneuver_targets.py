"""Separate native post-volley decisions from their one-reply supervision."""

from .raid_flow.store import require


def _outcome(board, branch):
    units = board["units"]
    own = {i: round(u[4] * 32) for i, u in enumerate(units, 1) if u[12] and u[16]}
    losses = dict(branch["losses"])
    require(
        len(losses) == len(branch["losses"])
        and all(
            type(i) is int and i in own and type(n) is int and 0 < n <= own[i]
            for i, n in losses.items()
        ),
        "Invalid losses on the garrison reply",
    )
    lost = sorted(i for i, hp in own.items() if losses.get(i, 0) == hp)
    remaining = {}
    for key, (hp, order) in branch["followups"].items():
        slot = int(key)
        require(
            len(order) == 1
            and next(iter(order)) in ("shot", "charge")
            and str(slot) == key
            and 1 <= slot <= len(units)
            and not units[slot - 1][12]
            and type(hp) is int
            and 0 <= hp <= round(units[slot - 1][4] * 32),
            "Invalid follow-up target",
        )
        witness = next(iter(order.values()))
        actor = witness["actor"] + 1
        require(
            actor in own and actor not in lost and witness["target"] + 1 == slot,
            "Follow-up does not match the surviving actor and target",
        )
        remaining[slot] = hp
    require(
        branch["result"] in (None, "win", "lose")
        and (branch["result"] is None or not remaining)
        and 0 <= branch["suffix"] <= len(board["queue"]),
        "Invalid maneuver continuation",
    )
    return dict(
        lost=lost,
        damage=sum(losses.values()),
        targets=sorted(remaining),
        lethal=sorted(i for i, hp in remaining.items() if hp == 0),
    )


def maneuver_targets(row):
    """Keep the original menu order. Only input goes to the spatial model.

    Slots in the returned labels are one-based as in the phase input. A
    lethal target can be killed by the next paid order of the attacking team.
    These are alternative orders, so their effects cannot be added together.
    """
    board = row["phase_input"]
    moves = row["actions"]
    chosen = row["selected"]
    active = board["active"]
    require(
        board["schema"] == "raid-attack-phase-v1"
        and board["side"] == "attack"
        and board["phase"] == "maneuver"
        and 1 <= active <= len(board["units"])
        and row["actor"] + 1 == active
        and row["remaining"] == 1 + len(board["queue"])
        and len(moves) == len(board["actions"]) == len(row["branches"])
        and board["cost"] == [0] * len(moves)
        and type(chosen) is int
        and 0 <= chosen < len(moves)
        and row["action"] == moves[chosen]
        and moves[0] == "hold"
        and board["actions"][0] == [0, 0, 0, -1, -1],
        "Mismatched free decision or queue",
    )
    # Native cells include the fog origin, spatial coordinates do not.
    origins = set()
    for move, action in zip(moves[1:], board["actions"][1:], strict=True):
        require(
            isinstance(move, dict)
            and set(move) == {"move"}
            and move["move"]["actor"] == row["actor"]
            and action[:3] == [2, active, 0],
            "Incorrect free mover",
        )
        x, y = move["move"]["cell"]
        origins.add((x - action[3], y - action[4]))
    require(
        len(origins) <= 1 and len({tuple(a) for a in board["actions"]}) == len(moves),
        "Inconsistent free destinations",
    )
    return dict(input=board, chosen=chosen, labels=[_outcome(board, b) for b in row["branches"]])
