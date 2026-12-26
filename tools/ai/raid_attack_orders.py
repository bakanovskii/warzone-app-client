"""Partial supervision and optional multiplicity correction for native orders."""

import numpy as np
import torch


def log_multiplicity(commands):
    """Count commands per semantic choice, then choices per action family.

    With equal logits each available family has equal total probability.
    A move first chooses a mover and fire first chooses a target. Every
    legal cell and initiator remains available within its own choice.
    The input is one unpadded menu already checked by the phase encoder.
    """
    kind, actor, target = commands[:, :3].T
    out = np.zeros(len(kind), np.float32)
    for mask, slot in ((kind == 2, actor), (kind >= 3, target)):
        indices = slot[mask]
        counts = np.bincount(indices)
        out[mask] = np.log(counts[indices] * np.count_nonzero(counts))
    return out


def accepted(commands, *, label=None, chosen=None):
    """Mark exactly observed decisions without guessing an unknown shooter."""
    if (label is None) == (chosen is None):
        raise ValueError("Provide either an observed order or a native index")
    if chosen is not None:
        if type(chosen) is not int or not 0 <= chosen < len(commands):
            raise ValueError("No such native order")
        return np.arange(len(commands)) == chosen
    name, actor, target, x, y = label
    if any(type(n) is not int for n in (actor, target, x, y)):
        raise ValueError("Expected integer order arguments")
    if name == "fire" and actor == 0 and target > 0 and x == y == -1:
        mask = (commands[:, 0] >= 3) & (commands[:, 2] == target)
    elif name == "move" and actor > 0 and target == 0:
        mask = (commands == [2, actor, 0, x, y]).all(axis=1)
    else:
        raise ValueError("Invalid observed order")
    if not mask.any() or (name == "move" and mask.sum() != 1):
        raise ValueError("Missing or ambiguous native order")
    return mask


def supervision(masks, width, device):
    """Pad on CPU and reject missing labels before scheduling GPU work."""
    rows = np.zeros((len(masks), width), dtype=bool)
    for i, mask in enumerate(masks):
        if mask.ndim != 1 or mask.dtype != np.bool_ or len(mask) > width or not mask.any():
            raise ValueError("Expected a non-empty set of accepted commands")
        rows[i, : len(mask)] = mask
    return torch.as_tensor(rows, device=device)


def per_example(logits, positive):
    """Negative log probability of a set. Use logits masked by the native menu."""
    if positive.shape != logits.shape or positive.dtype != torch.bool:
        raise ValueError("Invalid order supervision")
    return torch.logsumexp(logits, -1) - torch.logsumexp(
        logits.masked_fill(~positive, -torch.inf), -1
    )


def select_order(commands, probabilities):
    """Select family, then target or mover, then one native command.

    This deterministic decoder is independent of PUCT. It keeps all joint
    choices, including the initiator and the destination of a charge. In a
    maneuver it compares Hold to the total probability of moving.
    """
    p = np.asarray(probabilities, dtype=np.float64)
    if (
        not len(commands)
        or p.shape != (len(commands),)
        or not np.isfinite(p).all()
        or (p < 0).any()
        or abs(p.sum() - 1) > 1e-5
    ):
        raise ValueError("Expected probabilities for one non-empty native menu")
    kind, actor, target = commands[:, :3].T
    # Stable ties use native menu order at each level, including across slots.
    ids = np.arange(len(commands))
    for group in (np.minimum(kind, 3), np.where(kind == 2, actor, target)):
        mass = np.bincount(group[ids], weights=p[ids])
        best = group[ids][mass[group[ids]].argmax()]
        ids = ids[group[ids] == best]
    return int(ids[p[ids].argmax()])
