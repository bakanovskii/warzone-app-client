"""Offline selector for native openings with a common roster in original slot order."""

import hashlib
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_landing_pairs as pairs
else:
    import raid_landing_pairs as pairs


def load(checkpoints, device="cpu"):
    """Match each trained ranker to the exact frozen opening model it used."""
    models = []
    for parent_path, ranker_path in checkpoints:
        parent_path = Path(parent_path)
        key = hashlib.sha256(parent_path.read_bytes()).hexdigest()
        parent = pairs.value.load(parent_path, device)
        ranker = pairs.load(ranker_path, key, device)
        if parent.variant != "combined":
            raise ValueError("Expected combined parent")
        models.append((parent, ranker))
    if not models:
        raise ValueError("No landing models supplied")
    return tuple(models)


def signature(board):
    """Only coordinates of raiders and the induced menu and collisions can change."""
    units = tuple(tuple(row[2:]) if row[12] else tuple(row) for row in board["units"])
    return tuple(board["shape"]), tuple(board["globals"]), units


@torch.inference_mode()
def choose(models, boards):
    """Return a zero-based index and individual utilities in the supplied order."""
    if not boards or not models:
        raise ValueError("Expected models and legal opening alternatives")
    original = signature(boards[0])
    if any(signature(b) != original for b in boards[1:]):
        raise ValueError("Changed roster, board or objective")
    scores = []
    for parent, ranker in models:
        if parent.training or ranker.training:
            raise ValueError("Expected frozen landing models")
        scores.append(ranker.utility(pairs.features(parent, boards)).cpu().tolist())
    means = np.mean(scores, axis=0)
    if not np.isfinite(means).all():
        raise ValueError("Invalid landing utilities")
    choice = int(np.flatnonzero(means >= means.max() - 1.0e-6)[0])
    return choice, means.tolist()
