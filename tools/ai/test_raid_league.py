"""Regression tests for the two-sided matched raid league."""

import hashlib
import json
import unittest
from itertools import product

if __package__:
    from .score_raid_league import evaluate, evaluate_attack, evaluate_transfer
else:
    from score_raid_league import evaluate, evaluate_attack, evaluate_transfer


def outcome(stars, digest="battle"):
    return dict(
        payout=None if stars is None else dict(stars=stars, honor=stars * 10 - 5),
        stop="repetition" if stars is None else "terminal",
        hq=stars is None or stars >= 2,
        stars=2 if stars is None else stars,
        plies=42,
        digest=digest,
    )


def league(n=20, extra=()):
    rows = []
    for i, a, d in product(range(n), ("old", "parent", "new", *extra), ("mini", "parent", "new")):
        stars = 0 if a == d == "new" else 2 + (a == "new") - (d == "new")
        rows.append(
            dict(family=str(i), attack=a, defence=d, outcome=outcome(stars, f"{i}-{a}-{d}"))
        )
    return rows


class LeagueTests(unittest.TestCase):
    def test_targeted_adaptation_does_not_count_as_transfer(self):
        for side in ("attack", "defence"):
            games = []
            roster = dict(attacks={}, defences={}, layouts={})
            for f, opp, arm in product(range(24), ("focus", "other"), ("parent", "new")):
                success = arm == "new" and opp == "focus"
                a, d = (arm, opp) if side == "attack" else (opp, arm)
                stars = 2 if success == (side == "attack") else 0
                row = dict(
                    family=str(f), attack=a, defence=d, outcome=outcome(stars, f"{f}-{a}-{d}")
                )
                for axis, key, field in (
                    ("attacks", "attack", "attack_sha256"),
                    ("defences", "defence", "defence_sha256"),
                    ("layouts", "family", "layout_digest"),
                ):
                    row[field] = hashlib.sha256((axis + row[key]).encode()).hexdigest()
                    roster[axis][row[key]] = row[field]
                games.append(dict(row, start_digest=row["layout_digest"]))
            result = evaluate_transfer(iter(games), roster, side=side, target="focus")
            self.assertTrue(result["all_opponents"]["recommend"])
            self.assertFalse(result["recommend"])
            self.assertEqual(result["other_opponents"]["primary"]["improvement_win"], 0.0)
            with self.assertRaises(ValueError):
                evaluate_transfer(games, roster, side=side, target="missing", draws=50)
            with self.assertRaises(ValueError):
                evaluate_transfer(games[:-1], roster, side=side, target="focus", draws=50)

    def test_attack_only_matches_joint_gate(self):
        games = league()
        roster = dict(attacks={}, defences={}, layouts={})
        for row in games:
            for axis, key, field in (
                ("attacks", "attack", "attack_sha256"),
                ("defences", "defence", "defence_sha256"),
                ("layouts", "family", "layout_digest"),
            ):
                row[field] = hashlib.sha256((axis + row[key]).encode()).hexdigest()
                roster[axis][row[key]] = row[field]
            row["start_digest"] = row["layout_digest"]
        with self.assertRaises(ValueError):
            evaluate_attack(games, roster, draws=15)
        joint = evaluate(games, roster=roster, draws=15)["attack"]
        del roster["attacks"]["old"], roster["defences"]["new"]
        solo = [r for r in games if r["attack"] != "old" and r["defence"] != "new"]
        report = evaluate_attack(solo, roster, draws=15)
        for key in ("recommend", "reasons", "primary", "all_scheduled"):
            self.assertEqual(report[key], joint[key])
        with self.assertRaises(ValueError):
            evaluate_attack(solo[:-1], roster, draws=15)

    def test_strict_primary_uses_same_families_for_each_frozen_opponent(self):
        games = league(30)
        roster = dict(attacks={}, defences={}, layouts={})
        for r in games:
            for axis, key, field in (
                ("attacks", "attack", "attack_sha256"),
                ("defences", "defence", "defence_sha256"),
                ("layouts", "family", "layout_digest"),
            ):
                r[field] = hashlib.sha256((axis + r[key]).encode()).hexdigest()
                roster[axis][r[key]] = r[field]
            r["start_digest"] = hashlib.sha256(("start" + r["family"]).encode()).hexdigest()
            i = int(r["family"])
            if r["attack"] == "new" and (
                (r["defence"] == "mini" and i < 4) or (r["defence"] == "parent" and 4 <= i < 8)
            ):
                r["outcome"] = outcome(None)
        report = evaluate(games, draws=15, roster=roster)
        self.assertEqual(report["primary_metric"], "win")
        self.assertEqual(report["attack"]["primary"]["paired"], 44)
        self.assertEqual(report["attack"]["all_scheduled"]["paired"], 52)
        self.assertAlmostEqual(report["attack"]["primary"]["coverage"], 22 / 30)
        self.assertIn("Less than 80% paired coverage", report["attack"]["reasons"])
        self.assertFalse(report["attack"]["recommend"])
        with self.assertRaises(ValueError):
            evaluate(games, draws=15, roster=roster, primary_metric="stars")
        for field in ("attack_sha256", "defence_sha256", "layout_digest", "start_digest"):
            with self.assertRaisesRegex(ValueError, field):
                evaluate([dict(games[0], **{field: "a" * 64}), *games[1:]], draws=15, roster=roster)
        for r in games:
            r["outcome"] = outcome(None)
        report = evaluate(games, draws=15, roster=roster)
        self.assertEqual(report["attack"]["reasons"], ["No complete families"])

    def test_primary_uses_frozen_opponents_and_sign_of_each_side(self):
        rows = league(extra=("archive",))
        report = evaluate(rows, draws=40)
        self.assertEqual(report, evaluate(reversed(rows), draws=40))
        self.assertEqual(report, json.loads(json.dumps(report, allow_nan=False)))
        for side, n in (("attack", 40), ("defence", 60)):
            result = report[side]
            self.assertTrue(result["recommend"], result["reasons"])
            primary = result["primary"]
            self.assertEqual(primary["paired"], n)
            self.assertEqual(primary["arms"]["new"]["better_equal_worse"], [n, 0, 0])
            self.assertEqual(primary["families"], 20)
            self.assertEqual(primary["coverage"], 1)
            self.assertEqual(primary["improvement_stars"], 1)
            self.assertEqual(primary["improvement_stars_ci95"], [1, 1])
            self.assertEqual(
                primary["missing_sensitivity"]["mean_improvement_stars_bounds"], [1, 1]
            )
        self.assertEqual(
            report["defence"]["primary"]["arms"]["new"]["delta_ci95"]["stars"], [-1, -1]
        )
        self.assertEqual(report["attack"]["primary"]["arms"]["new"]["means"]["three"], 1)
        self.assertEqual(report["defence"]["primary"]["arms"]["new"]["means"]["hq_loss"], 0)
        diagnostic = report["attack"]["by_opponent"]["new"]
        self.assertEqual(diagnostic["improvement_stars"], -1)
        self.assertEqual(diagnostic["arms"]["new"]["means"]["attack_win"], 0)
        self.assertEqual(diagnostic["arms"]["new"]["means"]["defence_win"], 1)
        self.assertEqual(diagnostic["arms"]["new"]["delta_ci95"]["attack_win"], [-1, -1])

    def test_clustered_bootstrap_keeps_opposite_effects_together(self):
        rows = league()
        for row in rows:
            if row["attack"] == "new" and row["defence"] == "mini":
                row["outcome"] = outcome(1)
        attack = evaluate(rows, draws=100)["attack"]
        self.assertEqual(attack["primary"]["improvement_stars_ci95"], [0, 0])
        self.assertFalse(attack["recommend"])
        self.assertTrue(any("95%" in reason for reason in attack["reasons"]))
        # A profitable average cannot conceal a loss against one frozen opponent.
        for row in rows:
            if row["attack"] == "parent" and row["defence"] == "parent":
                row["outcome"] = outcome(0)
        attack = evaluate(rows, draws=100)["attack"]
        self.assertEqual(attack["primary"]["improvement_stars_ci95"], [1, 1])
        self.assertFalse(attack["recommend"])
        self.assertEqual(attack["reasons"], ["Mean stars regressed against mini"])

    def test_family_and_coverage_thresholds(self):
        attack = evaluate(league(19), draws=10)["attack"]
        self.assertFalse(attack["recommend"])
        self.assertEqual(attack["reasons"], ["Fewer than 20 paired families"])
        rows = league()
        mini = [r for r in rows if r["attack"] == "new" and r["defence"] == "mini"]
        for row in mini[:8]:
            row["outcome"] = outcome(None)
        attack = evaluate(rows, draws=10)["attack"]
        self.assertFalse(attack["recommend"])
        self.assertEqual(attack["primary"]["coverage"], 0.8)
        self.assertIn("More unsettled games against mini", attack["reasons"])
        self.assertIn("Less than 80% paired coverage against mini", attack["reasons"])
        self.assertIn("All-scheduled lower bound unsafe for win", attack["reasons"])
        mini[8]["outcome"] = outcome(None)
        attack = evaluate(rows, draws=10)["attack"]
        self.assertFalse(attack["recommend"])
        self.assertIn("Less than 80% paired coverage", attack["reasons"])

    def test_paired_star_gain_cannot_conceal_win_regression(self):
        rows = league(40)
        for row in rows:
            if row["attack"] == "new" and row["defence"] == "mini" and int(row["family"]) < 4:
                row["outcome"] = outcome(0)
        attack = evaluate(rows, draws=100)["attack"]
        self.assertGreater(attack["primary"]["improvement_stars_ci95"][0], 0)
        self.assertAlmostEqual(attack["primary"]["improvement_win"], -0.05)
        self.assertIn("Mean win regressed against mini", attack["reasons"])
        self.assertFalse(attack["recommend"])

    def test_wins_can_be_predeclared_as_primary(self):
        rows = league()
        for r in rows:
            r["outcome"] = outcome(int(r["attack"] == "new" or r["defence"] != "new"))
        report = evaluate(rows, primary_metric="win", draws=100)
        self.assertTrue(report["defence"]["recommend"])
        self.assertFalse(report["attack"]["recommend"])
        self.assertEqual(report["defence"]["primary"]["improvement_win_ci95"], [1, 1])
        self.assertEqual(
            report["defence"]["primary"]["missing_sensitivity"]["total_improvement_win_bounds"],
            [40, 40],
        )

    def test_unknown_payouts_are_bounded_on_both_sides(self):
        rows = league(1)
        for row in rows:
            if row["attack"] == row["defence"] == "parent":
                row["outcome"] = dict(outcome(None), stop="turn_limit")
        report = evaluate(rows, draws=10)
        for side, bounds in (("attack", [1, 4]), ("defence", [0, 3])):
            primary = report[side]["primary"]
            self.assertEqual(primary["missing"], {"parent": 1, "new": 0})
            self.assertEqual(primary["paired"], 1)
            self.assertIsNone(primary["improvement_stars_ci95"])
            self.assertEqual(
                primary["missing_sensitivity"]["total_improvement_stars_bounds"], bounds
            )
        for row in rows:
            row["outcome"] = outcome(None)
        report = evaluate(rows, draws=10)
        for side in ("attack", "defence"):
            self.assertFalse(report[side]["recommend"])
            primary = report[side]["primary"]
            self.assertEqual(primary["coverage"], 0)
            self.assertIsNone(primary["improvement_stars"])
            self.assertEqual(
                primary["missing_sensitivity"]["mean_improvement_stars_bounds"], [-3, 3]
            )

    def test_defeated_raider_receives_zero_despite_destroying_hq(self):
        rows = league(1)
        for row in rows:
            row["outcome"] = dict(outcome(0), hq=True, stars=2)
        arm = evaluate(rows, draws=10)["attack"]["primary"]["arms"]["new"]
        self.assertEqual(arm["means"]["stars"], 0)
        self.assertEqual(arm["means"]["hq_loss"], 1)
        self.assertEqual(arm["means"]["defence_win"], 1)

    def test_reject_incomplete_or_duplicate_schedule_and_invalid_outcomes(self):
        rows = league(2)
        for bad in ([], rows[:-1], [*rows, rows[0]], [r for r in rows if r["defence"] != "mini"]):
            with self.assertRaises(ValueError):
                evaluate(bad, draws=10)
        # Validate even old-vs-mini cells that are outside either direct comparison.
        for changed in (
            dict(stop="turn_limit"),
            dict(payout=None),
            dict(stop="unknown"),
            dict(payout={"stars": True, "honor": 0}),
            dict(payout={"stars": 2}),
            dict(stars=1),
            dict(stars=True),
            dict(hq=0),
            dict(plies=-1),
            dict(digest=""),
            dict(settled_at_stop="repetition"),
        ):
            rows[0]["outcome"] = dict(outcome(2), **changed)
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                evaluate(rows, draws=10)
