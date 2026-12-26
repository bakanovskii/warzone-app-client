"""Generate opening plans from native menus before any defence reply is observed."""

import hashlib

import numpy as np
import torch

if __package__:
    from . import raid_attack_human as human
    from . import raid_attack_phase as phase
else:
    import raid_attack_human as human
    import raid_attack_phase as phase


def _indices(values, stop):
    if any(type(i) is not int or not 0 <= i < stop for i in values) or len(set(values)) != len(
        values
    ):
        raise ValueError("Invalid or duplicate native index")
    return set(values)


def _predictions(actions, n, phase_probs, fire_logits):
    p = np.asarray(phase_probs, np.float64)
    score = np.asarray(fire_logits, np.float64)
    if (
        p.shape != (len(actions),)
        or score.shape != (n,)
        or not np.isfinite(score).all()
        or not np.isfinite(p).all()
        or (p < 0).any()
        or abs(p.sum() - 1) > 1e-5
    ):
        raise ValueError("Expected normalized probabilities and finite target scores")
    return p, score


def _options(root, phase_probs, fire_logits):
    """Choose distinct movers by reachable mass and two stationary fire targets.

    Slot numbers are one-based in commands and zero-based in origin_fire.
    Precomputed reachability belongs to the engine. A move is only a proposal,
    as the actor or target may be gone by the next decision.
    """
    board = root["input"]
    actions = board["actions"]
    n = len(board["units"])
    if board["side"] != "attack" or board["phase"] != "regular" or board["energy"] != 0:
        raise ValueError("Expected the first attack decision")
    p, score = _predictions(actions, n, phase_probs, fire_logits)
    direct = _indices(root["move_fire"], len(actions))
    origin = _indices(root["origin_fire"], n)
    shots = {}
    charging = {}
    moves = {}
    for i, (kind, actor, target, _, _) in enumerate(actions):
        if i in direct:
            if kind != 2 or not 1 <= actor <= n:
                raise ValueError("Non-movement index in the native range mask")
            # A charger can initiate only Charge, even when already adjacent.
            # Geometric range alone does not imply a legal stationary Shot.
            dest = charging if board["units"][actor - 1][11] else moves
            dest.setdefault(actor, []).append(i)
        if kind == 3:
            if not (1 <= actor <= n and 1 <= target <= n):
                raise ValueError("Invalid stationary shot")
            shots.setdefault(target, []).append(i)

    def highest(ids):
        return max(ids, key=lambda i: (p[i], -i))

    # Ties use insertion order from the native menu, never the numerical unit ID.
    targets = sorted(shots, key=lambda t: score[t - 1], reverse=True)[:2]
    fire = [highest(shots[t]) for t in targets]

    def best_cells(groups):
        ranked = sorted(groups, key=lambda u: (u - 1 in origin, -float(p[groups[u]].sum())))
        return [highest(groups[u]) for u in ranked[:2]]

    chosen = best_cells(moves)
    others = sorted({i for group in moves.values() for i in group}.difference(chosen))
    fresh = [i for i in others if actions[i][1] - 1 not in origin]
    pool = fresh or others
    token = hashlib.sha256(("plan24-control:" + root["family"]).encode()).digest()
    random_index = pool[int.from_bytes(token, "big") % len(pool)] if pool else None
    proposal = dict(
        moves=chosen + [None] * (2 - len(chosen)) + [random_index],
        shots=fire + [None] * (2 - len(fire)),
    )

    charges = []
    for move in best_cells(charging):
        index = charge_for_move(board, move, score)
        if index is not None:
            charges.append(dict(move=move, charge=index))
    return proposal, charges


def select(root, phase_probs, fire_logits):
    """Return only the native Move→Shot and stationary fire proposal."""
    return _options(root, phase_probs, fire_logits)[0]


def charge_for_move(board, index, fire_logits):
    """Match the mover and endpoint exactly, without requiring any future state."""
    actions = board["actions"]
    _indices([index], len(actions))
    kind, actor, _, x, y = actions[index]
    n = len(board["units"])
    scores = np.asarray(fire_logits, np.float64)
    if kind != 2 or not 1 <= actor <= n or scores.shape != (n,) or not np.isfinite(scores).all():
        raise ValueError("Expected a legal move and finite target scores")
    matches = []
    for i, (k, u, t, a, b) in enumerate(actions):
        if k == 4 and (u, a, b) == (actor, x, y):
            if not 1 <= t <= n:
                raise ValueError("Invalid charge target")
            matches.append(i)
    return max(matches, key=lambda i: (scores[actions[i][2] - 1], -i), default=None)


def target_first_charges(board, phase_probs, fire_logits):
    """For each charger choose a target over all landings, then a legal cell.

    The native menu may contain several landings per target. Compare each
    target once, without rewarding extra landing cells. Keys are actor slots.
    """
    actions = board["actions"]
    n = len(board["units"])
    p, score = _predictions(actions, n, phase_probs, fire_logits)
    groups = {}
    for i, (kind, actor, target, _, _) in enumerate(actions):
        if kind == 4:
            if not (1 <= actor <= n and 1 <= target <= n):
                raise ValueError("Invalid charge")
            groups.setdefault(actor, {}).setdefault(target, []).append(i)
    choices = {}
    for actor, targets in groups.items():
        target = max(targets, key=lambda t: score[t - 1])
        choices[actor] = max(targets[target], key=lambda i: p[i])
    return choices


def prior_choice(order, prediction):
    """Return one line from the opening only. No visits after the reply or final score."""
    if order[0] < 2:
        return "stock"
    proposal = prediction["proposal"]
    if prediction["prefers_move"]:
        return "plan" if proposal["moves"][0] is not None else "stock"
    top = proposal["shots"][0]
    if top is None or (order[0] >= 3 and order[2] == prediction["top_target"]):
        return "stock"
    return "shot"


@torch.inference_mode()
def propose(policy, teacher, roots):
    if not roots:
        return []
    device = next(policy.parameters()).device
    if next(teacher.parameters()).device != device or policy.training or teacher.training:
        raise ValueError("Use frozen evaluation models on the same device")
    boards = [r["input"] for r in roots]
    predictions = phase.recommend(policy, boards, device)
    x = human.batch([human.observation(b) for b in boards], device)
    out = teacher(x)
    scores = out["scores"][:, 0].cpu().numpy()
    modes = out["mode"].softmax(-1).cpu().numpy()
    results = []
    for row, p, s, m in zip(roots, predictions, scores, modes, strict=True):
        board = row["input"]
        proposal, charges = _options(row, p["priors"], s[: len(board["units"])])
        top = proposal["shots"][0]
        results.append(
            dict(
                proposal=proposal,
                charges=charges,
                target_first=target_first_charges(board, p["priors"], s[: len(board["units"])]),
                top_target=None if top is None else board["actions"][top][2],
                prefers_move=bool(m[1] > m[0]),
                move_probability=float(m[1]),
            )
        )
    return results
