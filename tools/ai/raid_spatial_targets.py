"""Pair a native pre-action board with search visits at two budgets."""

from .raid_flow import reanalysis
from .raid_flow.store import require
from .raid_policy_depth import align


def paired_targets(export, control, teacher):
    """Return labels in original menu order. Only input goes to the encoder.

    The compact export must reproduce the archived control, including every
    sampled feature and visit. The caller verifies the game and split first.
    """
    menu = align(control, teacher)
    replay = reanalysis.compact(export, reanalysis.CONTROL_BUDGET)
    require(
        replay and all(control[k] == value for k, value in replay.items()),
        "Spatial replay diverged from control",
    )
    board = export.get("phase_input")
    n = control["legal"]
    require(
        isinstance(board, dict)
        and board.get("schema") == "raid-attack-phase-v1"
        and board.get("side") == "attack"
        and len(board["actions"]) == len(board["cost"]) == n,
        "Expected the full native attack menu with costs",
    )
    # Every visited order is included. The omitted orders have zero visits
    # but still belong in the spatial policy's full softmax denominator.
    short, deep = [0] * n, [0] * n
    for idx, a, b in zip(menu.ids, menu.short, menu.deep, strict=True):
        short[idx], deep[idx] = a, b
    return dict(
        input=board,
        ply=control["ply"],
        state_digest=control["digest"],
        chosen=control["chosen"],
        short=short,
        deep=deep,
    )
