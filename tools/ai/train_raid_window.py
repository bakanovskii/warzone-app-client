"""Fit a raid value and calibrate from observed prefixes or complete validation games."""

import argparse
import gzip
import json
import os
from collections import Counter, defaultdict
from itertools import product
from math import fsum
from pathlib import Path

import torch

if __package__:
    from . import score_raid_league as scoring
    from . import train_raid_history as history
else:
    import score_raid_league as scoring
    import train_raid_history as history

MARGINS = (0.025, 0.1, 0.25, 0.4, 0.6)


def prepare(rows):
    def keyed_rows():
        for row in rows:
            reply = row.get("reply")
            if type(reply) is not int or not 1 <= reply <= 320:
                raise ValueError("Expected a reply number from 1 to 320")
            if not all(isinstance(row[k], str) and row[k].strip() for k in ("family", "style")):
                raise ValueError("Expected a family and an attack style")
            # Scope the one-reply duplicate check by reply without changing family weights.
            yield dict(row, style=(row["style"], reply))

    groups = history.prepare(keyed_rows())
    for batch in groups.values():
        for _, _, row in batch:
            row["style"] = row["style"][0]
    return groups


def predictions(rule, valid):
    """Use native double precision and replace terminal scores with official stars."""
    inputs = [x + row["history"] for _, _, row in valid for x in row["x"]]
    values = history.predict(rule, torch.tensor(inputs, dtype=torch.float64))
    if not values.isfinite().all():
        raise ValueError("Nonfinite validation prediction")
    parts = values.split([len(row["x"]) for _, _, row in valid])
    return [
        [v if t is None else t for v, t in zip(part.tolist(), row["terminal"], strict=True)]
        for (_, _, row), part in zip(valid, parts, strict=True)
    ]


def evaluate(lines, margin):
    """Rank by a lower bound over all trajectories, equally weighting each family."""
    counts = Counter(f for f, _ in lines)
    replies = Counter()
    changes = Counter()
    lower, upper = [], []
    for (family, _), decisions in lines.items():
        weight = 1 / (len(counts) * counts[family])
        for reply, scores, payouts in decisions:
            # Mirror the strict native cutoff and keep the first action on exact ties.
            chosen = min(range(len(scores)), key=scores.__getitem__)
            if scores[chosen] >= scores[0] - margin:
                continue
            replies[reply] += 1
            base, picked = payouts[0], payouts[chosen]
            if base is None or picked is None:
                changes["unknown"] += 1
                changes["unknown_base"] += base is None
                changes["unknown_pick"] += picked is None
            else:
                changes["paired"] += 1
                changes["stars_saved"] += base - picked
                changes["better" if base > picked else "worse" if base < picked else "equal"] += 1
            lower.append(
                weight * ((base if base is not None else 0) - (picked if picked is not None else 3))
            )
            upper.append(
                weight * ((base if base is not None else 3) - (picked if picked is not None else 0))
            )
            # The later prefix follows Mini and cannot describe this changed game.
            break
    total = sum(replies.values())
    return dict(
        margin=margin,
        changes=total,
        coverage=total / len(lines),
        unchanged=len(lines) - total,
        first_replies=dict(sorted(replies.items())),
        gain_lower=fsum(lower),
        gain_upper=fsum(upper),
        **{
            k: changes[k]
            for k in (
                "paired",
                "unknown",
                "unknown_base",
                "unknown_pick",
                "stars_saved",
                "better",
                "equal",
                "worse",
            )
        },
    )


def calibrate(valid, scores):
    lines = defaultdict(list)
    for (family, _, row), costs in zip(valid, scores, strict=True):
        if row["split"] != "valid" or len(costs) != len(row["y"]):
            raise ValueError("Calibration requires one prediction per validation action")
        lines[family, row["style"]].append((row["reply"], costs, row["y"]))
    for decisions in lines.values():
        decisions.sort(key=lambda decision: decision[0])
    grid = [evaluate(lines, margin) for margin in MARGINS]
    minimum = min(3, max(item["changes"] for item in grid))
    selected = max(
        (item for item in grid if item["changes"] >= minimum),
        key=lambda item: (item["gain_lower"], -item["unknown"], item["margin"]),
    )
    return dict(
        calibration="first_change_on_recorded_prefix",
        margin=selected["margin"],
        selected=selected,
        grid=grid,
        minimum_changes=minimum,
        validation=dict(
            families=len({f for f, _ in lines}),
            trajectories=len(lines),
            observations=len(valid),
            observed_replies=dict(sorted(Counter(r["reply"] for _, _, r in valid).items())),
            unknown_reference_rows=sum(r["y"][0] is None for _, _, r in valid),
            unknown_actions=sum(r["y"].count(None) for _, _, r in valid),
            actions=sum(len(r["y"]) for _, _, r in valid),
        ),
    )


def calibrate_games(rows, families, attacks, windows, primary_metric="stars"):
    """Rank actual validation battles with equal family and opponent weights.

    Every window must be played through by the adapter. A replay prefix cannot
    be reused for another decision after a change. Missing payouts are bounded
    on the whole panel. This grid is for tuning only, never promotion.
    """
    if not families or not attacks or not windows or "mini" in windows:
        raise ValueError("Empty or invalid window calibration schedule")
    keys = list(product(families, attacks))
    expected = {(f, a, d) for f, a in keys for d in ("mini", *windows)}
    cells = {}
    for row in rows:
        key = row["family"], row["attack"], row["defence"]
        if key not in expected or key in cells:
            raise ValueError("Unexpected or duplicate window validation game")
        if row.get("history_window") != windows.get(row["defence"]):
            raise ValueError("Wrong validation history window")
        scoring.validate_outcome(row["outcome"])
        cells[key] = row["outcome"]
    if cells.keys() != expected:
        raise ValueError("Incomplete window validation games")
    grid = []
    for label, config in windows.items():
        pairs = [
            dict(
                family=f, style=a, outcomes=dict(parent=cells[f, a, "mini"], new=cells[f, a, label])
            )
            for f, a in keys
        ]
        # Grid ranking uses sensitivity bounds, not a significance test.
        report = scoring.sensitivity(pairs, "defence")
        grid.append(
            dict(
                margin=config["margin"],
                paired=report["paired"],
                missing=report["missing"],
                changed=report["changed"],
                **report["missing_sensitivity"],
            )
        )

    def rank(item):
        primary = item[f"mean_improvement_{primary_metric}_bounds"][0]
        secondary = "win" if primary_metric == "stars" else "stars"
        guard = item[f"mean_improvement_{secondary}_bounds"][0]
        missing = item["missing"]
        return (
            guard >= 0 and missing["new"] <= missing["parent"],
            primary,
            guard,
            -missing["new"],
            item["margin"],
        )

    usable = [item for item in grid if item["paired"]]
    if not usable:
        raise ValueError("No paired validation settlements for any window")
    selected = max(usable, key=rank)
    return dict(
        calibration="full_validation_games",
        primary_metric=primary_metric,
        margin=selected["margin"],
        selected=selected,
        grid=grid,
        validation=dict(families=len(families), attacks=sorted(attacks), cells=len(cells)),
    )


def fit(groups, device, seed=121226, mode="board"):
    checkpoint, rule = history.fit(groups, device, modes=(mode,), seed=seed)[mode]
    valid = groups["valid"]
    report = calibrate(valid, predictions(rule, valid))
    report.update(
        seed=seed,
        mode=mode,
        checkpoint=checkpoint,
        training=dict(
            families=len({f for f, _, _ in groups["train"]}), observations=len(groups["train"])
        ),
    )
    return report, rule


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rows", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cuda", "cpu"), default="cuda")
    parser.add_argument("--seed", type=int, default=121226)
    parser.add_argument("--mode", choices=tuple(history.MODES), default="board")
    args = parser.parse_args()
    os.umask(0o077)
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    with (gzip.open if args.rows.suffix == ".gz" else open)(args.rows, "rt") as source:
        groups = prepare(map(json.loads, source))
    report, rule = fit(groups, args.device, args.seed, args.mode)
    args.out.mkdir(exist_ok=True, parents=True)
    for name, obj in (("value", rule), ("fit", report)):
        (args.out / f"{name}.json").write_text(json.dumps(obj, allow_nan=False) + "\n")
    print(report["selected"], flush=True)


if __name__ == "__main__":
    main()
