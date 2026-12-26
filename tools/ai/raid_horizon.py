"""Bound the cost of long native raid observations without truncating the battle."""

import hashlib
import json
import random

MAX_REPLIES = 480
MAX_FRAMES = 32


def check_command_costs(costs, plies, frames):
    """Validate every native turn, including a possible last unpaired command."""
    if not (
        isinstance(costs, list)
        and len(costs) == (plies + 1) // 2
        and all(
            isinstance(row, list)
            and len(row) == 3
            and all(type(n) is int for n in row)
            and 0 <= row[0] <= row[1]
            and (row[0] == 0) == (row[1] == 0)
            and 0 <= row[2] <= 3
            for row in costs
        )
        and all(
            1 <= f["reply"] <= plies // 2 and costs[f["reply"] - 1][2] == f["stars"] for f in frames
        )
    ):
        raise ValueError("Invalid native command costs")


def teacher_replies(seed, length=MAX_REPLIES):
    """Cover both short and long battles with up to six additional searches."""
    if type(length) is not int or not 1 <= length <= MAX_REPLIES:
        raise ValueError("Invalid raid length")
    rng = random.Random(seed)
    return [
        rng.randint(start, min(end, length))
        for start, end in ((1, 4), (5, 16), (17, 32), (33, 64), (65, 128), (129, MAX_REPLIES))
        if start <= length
    ]


def _prefix_step(hasher, frame):
    # Compare every earlier command and board even when the network receives
    # only a fraction of the frames. Search telemetry differs across probes.
    row = {
        k: v for k, v in frame.items() if k not in ("search_target", "attack_prediction", "prefix")
    }
    hasher.update(
        json.dumps(row, sort_keys=True, allow_nan=False, separators=(",", ":")).encode() + b"\n"
    )


def _interesting(frames):
    best = None
    prior = None
    for i, frame in enumerate(frames):
        pred = frame.get("attack_prediction")
        if pred is None:
            continue
        if prior is not None and frame["legal"] > 1:
            # Include changes between predicted star classes even after a first star.
            jump = sum(abs(a - b) for a, b in zip(prior, pred, strict=True))
            if best is None or jump > best[0]:
                best = (jump, i)
        prior = pred
    return best[1] if best else None


def sample_frames(frames, seed, *, fork=False, extra_reply=None):
    """Retain the final reply of a branch, or a bounded sample of a stock game."""
    if len(frames) > MAX_REPLIES or any(f["reply"] != i for i, f in enumerate(frames, 1)):
        raise ValueError("Non-contiguous native line")
    if extra_reply is not None and (
        fork
        or type(extra_reply) is not int
        or not 1 <= extra_reply < len(frames)
        or "search_target" not in frames[extra_reply - 1]
    ):
        raise ValueError("Invalid supplementary teacher")
    if not frames:
        return []
    n = len(frames)
    if fork:
        keep = {n - 1}
    else:
        if any(f["stock"] != f["played"] for f in frames):
            raise ValueError("Forced stock action")
        keep = {0, n - 1}
        # Draw exactly the ordinary value sample before adding the independent
        # policy teacher. One extra search must not reroll all value examples.
        keep.update(
            i for i, f in enumerate(frames) if "search_target" in f and i + 1 != extra_reply
        )
        swing = _interesting(frames)
        if swing is not None:
            keep.add(swing)
        available = [i for i in range(n) if i not in keep]
        slots = min(MAX_FRAMES - len(keep), len(available))
        if slots < 0:
            raise ValueError("Too many required frames")
        rng = random.Random(seed)
        for j in range(slots):
            keep.add(
                available[
                    rng.randrange(j * len(available) // slots, (j + 1) * len(available) // slots)
                ]
            )
    digest = hashlib.sha256()
    out = []
    for i, frame in enumerate(frames):
        if i in keep:
            out.append(dict(frame, prefix=digest.hexdigest(), swing=not fork and i == swing))
        elif i + 1 == extra_reply:
            out.append(dict(frame, prefix=digest.hexdigest(), swing=False, policy_only=True))
        _prefix_step(digest, frame)
    return out


def select_reply(frames, role, seed, *, exclude=(), prefer_pre_star=False):
    """Sample an opening, a high-impact decision or a late alternative, without payout labels."""
    allowed = [
        f
        for f in frames
        if f["legal"] > 1 and f["reply"] not in exclude and "attack_prediction" in f
    ]
    if not allowed:
        return None
    rng = random.Random(seed)
    if role == 0:
        choices = [f for f in allowed if f["reply"] <= 8]
        return rng.choice(choices) if choices else None
    if role == 1:
        if prefer_pre_star:
            # The first of the 16 objective fields is the attacker's stars / 3
            # BEFORE this reply. A later branch can still limit the final stars.
            if any(len(f["inputs"]) != 135 for f in allowed):
                raise ValueError("Expected 135 pre-command defence features")
            allowed = [f for f in allowed if f["inputs"][119] == 0] or allowed
        return next(
            (f for f in allowed if f.get("swing")),
            min(allowed, key=lambda f: abs(f["attack_prediction"][0] - 0.5)),
        )
    if role != 2:
        raise ValueError("Invalid sampling role")
    late = [f for f in allowed if f["reply"] > max(8, frames[-1]["reply"] // 2)]
    return rng.choice(late) if late else None
