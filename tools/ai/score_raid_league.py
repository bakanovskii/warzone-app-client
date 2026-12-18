"""Compare each side of a raid league against the same frozen opponents.

The arms retain paired_report's attacker-star and defence-win conventions.
Improvement and sensitivity use the evaluated side's sign, so positive is better.
Recommendations select laboratory champions only. New-vs-new is diagnostic.
"""

import argparse
import json
from collections import Counter
from itertools import product
from pathlib import Path

if __package__:
    from .score_raid_branches import paired_report, values
else:
    from score_raid_branches import paired_report, values

ARMS = ("parent", "new")


def _label(value):
    return isinstance(value, str) and bool(value.strip()) and value == value.strip()


def validate_outcome(outcome):
    if not isinstance(outcome, dict) or not {
        "payout",
        "stop",
        "hq",
        "stars",
        "plies",
        "digest",
    }.issubset(outcome):
        raise ValueError("Incomplete raid outcome")
    payout = outcome["payout"]
    if (
        outcome["stop"] not in ("terminal", "turn_limit", "repetition")
        or (outcome["stop"] == "terminal") != (payout is not None)
        or outcome.get("settled_at_stop") is not None
        or type(outcome["hq"]) is not bool
        or type(outcome["stars"]) is not int
        or outcome["stars"] not in range(4)
        or type(outcome["plies"]) is not int
        or outcome["plies"] < 0
        or not _label(outcome["digest"])
    ):
        raise ValueError("Invalid raid outcome")
    if payout is not None:
        if not isinstance(payout, dict) or not {"stars", "honor"}.issubset(payout):
            raise ValueError("Invalid raid payout")
        # A defeated raider may have earned stars on the board yet received zero.
        if values(outcome)[0] not in (0, outcome["stars"]):
            raise ValueError("Payout disagrees with board stars")


def verify_roster(roster):
    """Bind the schedule to contents, including implicit old and Mini baselines."""
    for axis in ("attacks", "defences", "layouts"):
        entries = roster.get(axis)
        if (
            not isinstance(entries, dict)
            or not entries
            or any(
                not _label(k)
                or not isinstance(v, str)
                or len(v) != 64
                or any(c not in "0123456789abcdef" for c in v)
                for k, v in entries.items()
            )
        ):
            raise ValueError(f"Expected named SHA-256 digests for {axis}")
        if len(set(entries.values())) != len(entries):
            raise ValueError(f"Duplicate frozen identity among {axis}")


def _schedule(rows, roster=None, *, fixed_attacks=False, fixed_defences=False):
    cells = {}
    starts = {}
    families, attacks, defences = set(), set(), set()
    if roster is not None:
        verify_roster(roster)
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError("Invalid league row")
        key = tuple(row.get(k) for k in ("family", "attack", "defence"))
        if not all(map(_label, key)) or key in cells:
            raise ValueError(f"Missing label or duplicate league cell {key}")
        validate_outcome(row.get("outcome"))
        cells[key] = row["outcome"]
        family, attack, defence = key
        if roster is not None:
            start = row.get("start_digest")
            if (
                not isinstance(start, str)
                or len(start) != 64
                or any(c not in "0123456789abcdef" for c in start)
                or starts.setdefault(family, start) != start
            ):
                raise ValueError(f"Unverified or different start_digest at {key}")
            for axis, field, label in (
                ("attacks", "attack_sha256", attack),
                ("defences", "defence_sha256", defence),
                ("layouts", "layout_digest", family),
            ):
                if label not in roster[axis] or row.get(field) != roster[axis][label]:
                    raise ValueError(f"Unverified {field} at {key}")
        families.add(family)
        attacks.add(attack)
        defences.add(defence)
    if fixed_attacks:
        if not attacks or "new" in attacks or defences != set(ARMS):
            raise ValueError("Expected frozen attacks and two defences")
    elif fixed_defences:
        if not defences or "new" in defences or attacks != set(ARMS):
            raise ValueError("Expected frozen defences and two attacks")
    elif not {"old", *ARMS} <= attacks or not {"mini", *ARMS} <= defences:
        raise ValueError("Need old, parent, new attacks and mini, parent, new defences")
    if len(cells) != len(families) * len(attacks) * len(defences):
        raise ValueError("Incomplete league rectangle")
    if roster is not None and (
        roster["layouts"].keys() != families
        or roster["attacks"].keys() != attacks
        or roster["defences"].keys() != defences
    ):
        raise ValueError("Incomplete predeclared roster or panel")
    return cells, sorted(families), sorted(attacks), sorted(defences)


def sensitivity(pairs, side):
    n = len(pairs)
    missing = dict.fromkeys(ARMS, 0)
    paired = 0
    sign = 1 if side == "attack" else -1
    # Bound the all-scheduled mean with each unknown payout in [0, 3].
    # Even identical prefixes may diverge if play resumes.
    low = high = win_low = win_high = changed = changed_missing = 0
    for pair in pairs:
        a, b = (pair["outcomes"][arm] for arm in ARMS)
        missing["parent"] += a["payout"] is None
        missing["new"] += b["payout"] is None
        paired += a["payout"] is not None and b["payout"] is not None
        if a["digest"] != b["digest"]:
            changed += 1
            changed_missing += a["payout"] is None or b["payout"] is None
        for outcome, direction in ((a, -sign), (b, sign)):
            if outcome["payout"] is None:
                low += min(0, 3 * direction)
                high += max(0, 3 * direction)
                win_low += min(0, direction)
                win_high += max(0, direction)
            else:
                delta = direction * outcome["payout"]["stars"]
                low += delta
                high += delta
                win = direction * (outcome["payout"]["stars"] > 0)
                win_low += win
                win_high += win
    bounds = {
        "unpaired": n - paired,
        "changed_unpaired": changed_missing,
        "total_improvement_stars_bounds": [low, high],
        "mean_improvement_stars_bounds": [low / n, high / n],
        "total_improvement_win_bounds": [win_low, win_high],
        "mean_improvement_win_bounds": [win_low / n, win_high / n],
    }
    return dict(paired=paired, missing=missing, changed=changed, missing_sensitivity=bounds)


def _report(pairs, side, draws, seed):
    report = paired_report(pairs, ARMS, draws=draws, seed=seed)
    report.update(sensitivity(pairs, side))
    report["terminations"] = {
        arm: dict(Counter(pair["outcomes"][arm]["stop"] for pair in pairs)) for arm in ARMS
    }
    report["coverage"] = report["paired"] / report["scenarios"]
    sign = 1 if side == "attack" else -1
    report["improvement_stars"] = report["improvement_stars_ci95"] = None
    report["improvement_win"] = report["improvement_win_ci95"] = None
    if report["paired"]:
        for arm in report["arms"].values():
            wins = report["paired"] - arm["totals"]["defence_win"]
            arm["totals"]["attack_win"] = wins
            arm["means"]["attack_win"] = wins / report["paired"]
        new = report["arms"]["new"]
        # paired_report scores fewer attacker stars as better for defence.
        # The transition matrix stays in raw star order for either side.
        if side == "attack":
            new["better_equal_worse"].reverse()
        new["delta"]["attack_win"] = -new["delta"]["defence_win"]
        report["improvement_stars"] = sign * new["delta"]["stars"]
        report["improvement_win"] = new["delta"][side + "_win"]
        if "delta_ci95" in new:
            ci = new["delta_ci95"]
            ci["attack_win"] = [-x for x in reversed(ci["defence_win"])]
            report["improvement_stars_ci95"] = sorted(sign * x for x in ci["stars"])
            report["improvement_win_ci95"] = ci[side + "_win"]
    return report


def _evaluate_side(cells, families, side, opponents, draws, seed, primary_metric, strict):
    def compare(labels, selected=families):
        pairs = []
        for family, opponent in product(selected, labels):
            outcomes = {}
            for arm in ARMS:
                attack, defence = (arm, opponent) if side == "attack" else (opponent, arm)
                outcomes[arm] = cells[family, attack, defence]
            pairs.append(dict(family=family, style=opponent, outcomes=outcomes))
        return _report(pairs, side, draws, seed)

    frozen = [o for o in opponents if o != "new"]
    scheduled = primary = compare(frozen)
    by_opponent = {o: compare([o]) for o in opponents}
    reasons = []
    if strict:

        def complete(f):
            for o, arm in product(frozen, ARMS):
                attack, defence = (arm, o) if side == "attack" else (o, arm)
                if cells[f, attack, defence]["payout"] is None:
                    return False
            return True

        eligible = [f for f in families if complete(f)]
        if not eligible:
            return dict(
                primary=dict(
                    families=0,
                    paired=0,
                    coverage=0,
                    improvement_win=None,
                    improvement_stars=None,
                    improvement_win_ci95=None,
                    improvement_stars_ci95=None,
                ),
                all_scheduled=scheduled,
                by_opponent=by_opponent,
                recommend=False,
                reasons=["No complete families"],
            )
        if len(eligible) != len(families):
            primary = compare(frozen, eligible)
            primary["coverage"] = len(eligible) / len(families)
        if draws < 10000:
            reasons.append("Strict promotion needs at least 10000 bootstrap draws")
        if primary["improvement_stars"] < 0:
            reasons.append("Stars regressed on complete families")
    if primary["families"] < 20:
        reasons.append("Fewer than 20 paired families")
    if primary["coverage"] < 0.8:
        reasons.append("Less than 80% paired coverage")
    # Predeclare one endpoint. Do not select whichever interval looks better.
    interval = primary[f"improvement_{primary_metric}_ci95"]
    if not interval or interval[0] <= 0:
        reasons.append(f"No strictly positive 95% lower bound on {primary_metric} improvement")
    for metric in ("stars", "win"):
        lower = scheduled["missing_sensitivity"][f"total_improvement_{metric}_bounds"][0]
        if lower < 0 or (metric == primary_metric and lower == 0 and primary["coverage"] < 1):
            reasons.append(f"All-scheduled lower bound unsafe for {metric}")
    for opponent in frozen:
        report = by_opponent[opponent]
        if report["coverage"] < 0.8:
            reasons.append(f"Less than 80% paired coverage against {opponent}")
        if report["missing"]["new"] > report["missing"]["parent"]:
            reasons.append(f"More unsettled games against {opponent}")
        for metric in ("stars", "win"):
            gain = report[f"improvement_{metric}"]
            if gain is not None and gain < 0:
                reasons.append(f"Mean {metric} regressed against {opponent}")
    result = dict(primary=primary, by_opponent=by_opponent, recommend=not reasons, reasons=reasons)
    if strict:
        result["all_scheduled"] = scheduled
    return result


def evaluate_defence(rows, roster, *, draws=10000, seed=121226):
    """Apply the strict league gate to one challenger against frozen attacks."""
    if not isinstance(roster, dict) or type(draws) is not int or draws < 1:
        raise ValueError("Need a frozen roster and a positive bootstrap sample count")
    cells, families, attacks, _ = _schedule(rows, roster, fixed_attacks=True)
    return _evaluate_side(cells, families, "defence", attacks, draws, seed, "win", True)


def evaluate_attack(rows, roster, *, draws=10000, seed=121226):
    """Score an attack update even when the defence retained its parent."""
    if not isinstance(roster, dict) or type(draws) is not int or draws < 1:
        raise ValueError("Need a frozen roster and a positive bootstrap sample count")
    cells, families, _, defences = _schedule(rows, roster, fixed_defences=True)
    return _evaluate_side(cells, families, "attack", defences, draws, seed, "win", True)


def evaluate_transfer(rows, roster, *, side, target, draws=10000, seed=121226):
    """Report a targeted response separately from performance on other opponents.

    A league can contain an opponent trained explicitly against the parent.
    Keep the usual all-opponent result and repeat the same strict evaluation
    excluding that opponent. Neither comparison drops unsettled games before
    computing sensitivity bounds. The caller must name the target in advance.
    """
    if side not in ("attack", "defence") or not _label(target):
        raise ValueError("Expected a league side and named target")
    scorer = evaluate_attack if side == "attack" else evaluate_defence
    field, axis = ("defence", "defences") if side == "attack" else ("attack", "attacks")
    games = list(rows)
    full = scorer(games, roster, draws=draws, seed=seed)
    if target not in roster[axis] or len(roster[axis]) < 2:
        raise ValueError("Expected the target and at least one other opponent")
    others = {k: v for k, v in roster[axis].items() if k != target}
    transfer = scorer(
        [row for row in games if row[field] != target],
        {**roster, axis: others},
        draws=draws,
        seed=seed,
    )
    return dict(
        side=side,
        target=target,
        all_opponents=full,
        other_opponents=transfer,
        recommend=full["recommend"] and transfer["recommend"],
    )


def evaluate(rows, *, draws=10000, seed=121226, primary_metric=None, roster=None):
    """Score one full family × attack × defence table, bootstrapping whole families."""
    if type(draws) is not int or draws < 1:
        raise ValueError("Need a positive number of bootstrap draws")
    strict = roster is not None
    if primary_metric is None:
        primary_metric = "win" if strict else "stars"
    if primary_metric not in ("stars", "win") or (strict and primary_metric != "win"):
        raise ValueError("Primary metric must be stars or win")
    cells, families, attacks, defences = _schedule(rows, roster)
    return {
        "families": len(families),
        "cells": len(cells),
        "primary_metric": primary_metric,
        "strict_protocol": strict,
        "attack": _evaluate_side(
            cells, families, "attack", defences, draws, seed, primary_metric, strict
        ),
        "defence": _evaluate_side(
            cells, families, "defence", attacks, draws, seed, primary_metric, strict
        ),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rows", type=Path)
    parser.add_argument("--draws", type=int, default=10000)
    parser.add_argument("--seed", type=int, default=121226)
    parser.add_argument("--primary-metric", choices=("stars", "win"))
    parser.add_argument("--roster", type=Path, help="Frozen strict roster and family digests")
    args = parser.parse_args()
    print(
        json.dumps(
            evaluate(
                json.loads(args.rows.read_text()),
                draws=args.draws,
                seed=args.seed,
                primary_metric=args.primary_metric,
                roster=json.loads(args.roster.read_text()) if args.roster else None,
            ),
            indent=2,
        )
    )
