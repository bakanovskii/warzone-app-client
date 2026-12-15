"""Generate two-reply defence probes and isolate the second decision for training."""

import random
from collections import Counter

if __package__:
    from .raid_defence_pairs import extract
    from .raid_horizon import sample_frames
    from .search_raid_lines import STEPS, outcome
else:
    from raid_defence_pairs import extract
    from raid_horizon import sample_frames
    from search_raid_lines import STEPS, outcome


def opening_paths(paths, seed):
    """Add distinct second proposals before seeing any outcome or search results."""
    if not paths or len(paths) > len(STEPS) - 1:
        raise ValueError("Invalid opening width")
    depth = len(paths[0])
    if not 1 <= depth < 8 or any(
        len(p) != depth or set(p[:-1]) - {"stock"} or p[-1] not in (*STEPS[1:], "teacher")
        for p in paths
    ):
        raise ValueError("Expected one opening proposal after a stock prefix")
    proposals = random.Random(seed).sample(STEPS[1:], len(paths))
    return [[*p, step] for p, step in zip(paths, proposals, strict=True)]


def split_frames(frames, reply):
    """Match the worker's prefix encoding even on an early terminal line."""
    if not 1 <= reply < 8 or len(frames) not in (reply, reply + 1):
        raise ValueError("Unexpected opening length")
    if any(f["played"] != f["stock"] for f in frames[: reply - 1]):
        raise ValueError("Changed opening prefix")
    (first,) = sample_frames(frames[:reply], 0, fork=True)
    if len(frames) == reply:
        return first, None
    (second,) = sample_frames(frames, 0, fork=True)
    return first, second


def second_pairs(lines):
    """Compare stock → stock to a plan for telemetry only.

    Train the second decision using a replay with the identical first change
    and a stock continuation. The caller verifies the start, model identities,
    and the first change against the initial one-reply scan.
    """
    forks = []
    stats = Counter()
    for family, base, single, plan in lines:
        first, a = single
        second, b = plan
        if (
            not 2 <= first["reply"] <= 8
            or not first["prefix"]
            or first["prefix"] != second["prefix"]
            or first["played"] != first["stock"]
            or second["played"] == second["stock"]
        ):
            raise ValueError("Expected different second actions after the same first change")
        forks.append((family, (single, plan)))
        stats["plans"] += 1
        z, x, y = outcome(base), outcome(a), outcome(b)
        if z is None or y is None:
            stats["plan_unresolved"] += 1
            continue
        stats["plan_settled"] += 1
        stats["plan_better"] += y < z
        stats["plan_worse"] += y > z
        stats["plan_rescues"] += y == 0 < z
        stats["plan_throws"] += z == 0 < y
        if x is not None:
            stats["rescues_after_single_loss"] += y == 0 < min(x, z)
    data, counts = extract(forks)
    return data, counts, stats
