"""Pick legal starts from a frozen deployment shortlist using one or more sparring policies."""

import argparse
import json
from collections.abc import Mapping, Sequence
from pathlib import Path


def shortlist(scores, budget):
    """Retain the original for safety and include compact deployment from budget four."""
    if budget < 1 or "original" not in scores:
        raise ValueError("Missing original deployment or invalid budget")
    fixed = ["original"]
    if budget >= 4 and "close" in scores:
        fixed.append("close")
    ranked = sorted(scores, key=lambda k: (-scores[k], k))
    return (fixed + [k for k in ranked if k not in fixed])[:budget]


def choose(candidates, trials):
    """Single-opponent interface for previously recorded searches."""
    return choose_robust(candidates, {"single": trials})


def _name(value):
    return isinstance(value, str) and bool(value.strip())


def _stars(result):
    if not isinstance(result, Mapping) or "payout" not in result:
        raise ValueError("Missing trial payout")
    stop = result.get("termination")
    forced = result.get("settled_at_stop")
    payout = result["payout"]
    if (
        stop not in ("terminal", "turn_limit", "repetition")
        or (forced is not None and forced is not False)
        or (stop == "terminal") != (payout is not None)
    ):
        raise ValueError("Expected official terminal payouts only")
    if payout is None:
        return None
    stars = payout.get("stars") if isinstance(payout, Mapping) else None
    if type(stars) is not int or stars not in range(4):
        raise ValueError("Invalid stars")
    return stars


def score_panel(stars):
    """Compare victories first, then total stars, then the worst result."""
    if None in stars:
        return (0, 0, 0)
    return (sum(s > 0 for s in stars), sum(stars), min(stars))


def can_improve(known, remaining, incumbent):
    """A later placement must strictly beat the incumbent, even with perfect replies."""
    return score_panel([*known, *([3] * remaining)]) > incumbent


def choose_robust(candidates, trials_by_opponent, *, prune=False):
    """Rank complete placements by wins, total stars and then worst-case stars.

    The first candidate wins a tie. Explicitly unfinished games disqualify a
    placement. By default all trials are required up to the first perfect sweep.
    With pruning, skip the rest of a candidate once even perfect results against
    the remaining opponents cannot beat the current selection.
    """
    if (
        not isinstance(candidates, Sequence)
        or not candidates
        or candidates[0] != "original"
        or not all(map(_name, candidates))
        or len(set(candidates)) != len(candidates)
    ):
        raise ValueError("Expected distinct candidates beginning with original")
    if (
        not isinstance(trials_by_opponent, Mapping)
        or not trials_by_opponent
        or any(
            not _name(opponent) or not isinstance(trials, Mapping)
            for opponent, trials in trials_by_opponent.items()
        )
    ):
        raise ValueError("Expected a nonempty mapping of opponents to placement trials")
    # Even an unfinished original takes precedence over a fully evaluated sweep of losses.
    best, top = "original", (0, 0, 0)
    for name in candidates:
        stars = []
        for opponent, trials in trials_by_opponent.items():
            if name not in trials:
                raise ValueError(f"Missing trial for {name!r} against {opponent!r}")
            stars.append(_stars(trials[name]))
            if prune and not can_improve(stars, len(trials_by_opponent) - len(stars), top):
                break
        if len(stars) < len(trials_by_opponent):
            continue
        score = score_panel(stars)
        if score > top:
            best, top = name, score
        if score[2] == 3:
            break
    return best


def _select(scores, paths, budget, prune=False):
    from train_raid_deployment import lines

    families = {}
    opponents = set()
    for path in paths:
        empty = True
        for row in lines(path):
            empty = False
            if not isinstance(row, dict) or not all(
                _name(row.get(k)) for k in ("family", "matchup", "placement")
            ):
                raise ValueError("Expected a family, matchup and placement for every trial")
            family, opponent, name = row["family"], row["matchup"], row["placement"]
            opponents.add(opponent)
            trials = families.setdefault(family, {}).setdefault(opponent, {})
            if name in trials:
                raise ValueError(f"Duplicate trial for {family!r}, {opponent!r}, {name!r}")
            trials[name] = row
        if empty:
            raise ValueError(f"Empty trials file {path}")
    selected = {}
    for family, entry in scores.items():
        panel = families.get(family, {})
        if not panel or panel.keys() != opponents:
            raise ValueError(f"Incomplete opponent panel for family {family!r}")
        selected[family] = choose_robust(shortlist(entry["scores"], budget), panel, prune=prune)
    return selected


def main(argv=None):
    from train_raid_deployment import lines

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--scores", type=Path, required=True, help="Output of train_raid_deployment.py choose"
    )
    parser.add_argument(
        "--trials",
        type=Path,
        action="append",
        required=True,
        help="JSONL of official scouting results grouped by matchup. Repeat for more files.",
    )
    parser.add_argument("--budget", type=int, default=8)
    parser.add_argument(
        "--prune",
        action="store_true",
        help="Allow provably unnecessary trials to be omitted in matchup input order",
    )
    parser.add_argument("starts", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args(argv)
    scores = json.loads(args.scores.read_text())
    selected = _select(scores, args.trials, args.budget, args.prune)
    output = {}
    for row in lines(args.starts):
        f = row["family"]
        if f in selected and row["placement"] == selected[f]:
            if f in output or row.get("duplicate_of") is not None:
                raise ValueError("Ambiguous selected start")
            output[f] = {k: row[k] for k in ("raid", "mission", "position", "family", "placement")}
    if output.keys() != selected.keys():
        raise ValueError("Missing selected deployment")
    with args.output.open("x", encoding="utf-8") as stream:
        for row in output.values():
            print(json.dumps(row, separators=(",", ":")), file=stream)


if __name__ == "__main__":
    main()
