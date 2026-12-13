"""Score matched PvP branches with paired intervals clustered by layout family."""

import argparse
import json
import random
from collections import defaultdict
from pathlib import Path

FIELDS = ("stars", "honor", "hq_loss", "defence_win", "at_least_two", "three")


def values(outcome):
    """Only a terminal payout establishes the result, including HQ survival."""
    payout = outcome["payout"]
    if payout is None:
        return None
    stars = payout["stars"]
    if (
        type(stars) is not int
        or stars not in range(4)
        or type(payout["honor"]) is not int
        or type(outcome["hq"]) is not bool
        or outcome.get("stop", "terminal") != "terminal"
    ):
        raise ValueError("Invalid raid settlement")
    return (
        stars,
        payout["honor"],
        int(outcome["hq"]),
        int(stars == 0),
        int(stars >= 2),
        int(stars == 3),
    )


def paired_report(rows, names, draws=10000, seed=121226):
    """Compare every named arm on the same completed rows, first arm as reference."""
    if len(set(names)) != len(names) or len(names) < 2 or draws < 1:
        raise ValueError("Need distinct arms and a positive bootstrap sample count")
    seen = set()
    missing = dict.fromkeys(names, 0)
    pairs = []
    for row in rows:
        key = row["family"], row["style"]
        if not all(key) or key in seen:
            raise ValueError("Missing or repeated family and style")
        seen.add(key)
        game = {name: values(row["outcomes"][name]) for name in names}
        for name, result in game.items():
            missing[name] += result is None
        if None not in game.values():
            pairs.append((row["family"], game))
    n = len(pairs)
    families = sorted({f for f, _ in pairs})
    report = dict(scenarios=len(seen), paired=n, families=len(families), missing=missing)
    if not n:
        return report
    baseline = names[0]
    report["reference"] = baseline
    report["arms"] = {}
    for name in names:
        totals = [sum(game[name][i] for _, game in pairs) for i in range(len(FIELDS))]
        arm = dict(
            totals=dict(zip(FIELDS, totals, strict=True)),
            means={key: total / n for key, total in zip(FIELDS, totals, strict=True)},
            distribution=[sum(game[name][0] == s for _, game in pairs) for s in range(4)],
        )
        report["arms"][name] = arm
        if name == baseline:
            continue
        table = [[0] * 4 for _ in range(4)]
        blocks = defaultdict(lambda: [0] * (1 + len(FIELDS)))
        better = worse = 0
        for family, game in pairs:
            a, b = game[baseline], game[name]
            table[a[0]][b[0]] += 1
            better += b[0] < a[0]
            worse += b[0] > a[0]
            block = blocks[family]
            block[0] += 1
            for i, (x, y) in enumerate(zip(a, b, strict=True), 1):
                block[i] += y - x
        arm["transitions"] = table
        arm["better_equal_worse"] = [better, n - better - worse, worse]
        arm["delta"] = {
            key: arm["means"][key] - report["arms"][baseline]["means"][key] for key in FIELDS
        }
        if len(families) < 2:
            continue
        # Both attack styles and every controller stay together in each resampled family.
        rng = random.Random(seed)
        population = [blocks[f] for f in families]
        samples = {key: [] for key in FIELDS}
        for _ in range(draws):
            sample = rng.choices(population, k=len(population))
            count, *diff = map(sum, zip(*sample, strict=True))
            for key, d in zip(FIELDS, diff, strict=True):
                samples[key].append(d / count)
        arm["delta_ci95"] = {
            key: [ordered[int((draws - 1) * 0.025)], ordered[int((draws - 1) * 0.975)]]
            for key, sample in samples.items()
            if (ordered := sorted(sample))
        }
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rows", type=Path)
    parser.add_argument("names", nargs="+")
    args = parser.parse_args()
    print(json.dumps(paired_report(json.loads(args.rows.read_text()), args.names), indent=2))
