"""Deployment searches use a fixed shortlist and separate scouting opponents."""

import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from search_raid_deployment import choose, choose_robust, main, shortlist


def trial(stars):
    if stars is None:
        return dict(termination="repetition", payout=None)
    return dict(termination="terminal", payout=dict(stars=stars))


class SearchTests(unittest.TestCase):
    def test_budget_and_priority(self):
        scores = dict(original=-2, close=-1, left=3, right=4, spread=3)
        self.assertEqual(shortlist(scores, 2), ["original", "right"])
        self.assertEqual(shortlist(scores, 4), ["original", "close", "right", "left"])
        self.assertEqual(len(shortlist(scores, 8)), 5)
        with self.assertRaises(ValueError):
            shortlist({}, 4)

    def test_retains_ties_and_stops_at_maximum(self):
        candidates = ["original", "left", "right"]
        trials = dict(original=trial(2), left=trial(2), right=trial(None))
        self.assertEqual(choose(candidates, trials), "original")
        trials["left"] = trial(3)
        del trials["right"]
        self.assertEqual(choose(candidates, trials), "left")

    def test_unknowns_and_forced_outcomes(self):
        c = ["original", "close"]
        self.assertEqual(choose(c, dict(original=trial(None), close=trial(0))), "original")
        self.assertEqual(choose(c, dict(original=trial(None), close=trial(1))), "close")
        with self.assertRaises(ValueError):
            choose(c, dict(original=trial(0), close=dict(trial(2), settled_at_stop=True)))
        with self.assertRaises(ValueError):
            choose(c, dict(original=trial(0), close=trial(4)))

    def test_wins_then_sum_then_minimum_then_order(self):
        names = ["original", "first", "second", "third", "fourth"]
        rows = [(3, 3, 0), (1, 1, 1), (3, 2, 1), (2, 2, 2), (2, 2, 2)]
        panel = {
            f"opponent{i}": {k: trial(stars[i]) for k, stars in zip(names, rows, strict=True)}
            for i in range(3)
        }
        for n, expected in enumerate(["original", "first", "second", "third", "third"], 1):
            with self.subTest(n=n):
                self.assertEqual(choose_robust(names[:n], panel), expected)
                self.assertEqual(choose_robust(names[:n], dict(reversed(panel.items()))), expected)

    def test_early_return_only_when_every_opponent_gives_three(self):
        c = ["original", "left", "right"]
        panel = {
            "a": dict(original=trial(3), left=trial(3)),
            "b": dict(original=trial(2), left=trial(3)),
        }
        self.assertEqual(choose_robust(c, panel), "left")
        panel["b"]["left"] = trial(1)
        with self.assertRaisesRegex(ValueError, "Missing trial"):
            choose_robust(c, panel)

    def test_incomplete_candidates_and_original_fallback(self):
        c = ["original", "left", "right"]
        panel = {
            "a": dict(original=trial(3), left=trial(3), right=trial(None)),
            "b": dict(original=trial(None), left=trial(None), right=trial(3)),
        }
        self.assertEqual(choose_robust(c, panel), "original")
        panel["a"]["right"] = trial(0)
        panel["b"]["right"] = trial(0)
        self.assertEqual(choose_robust(c, panel), "original")
        panel["b"]["right"] = trial(1)
        self.assertEqual(choose_robust(c, panel), "right")
        panel["b"]["original"] = trial(0)
        self.assertEqual(choose_robust(c, panel), "original")

    def test_checks_every_result_even_when_another_is_unfinished(self):
        for bad in (
            dict(trial(1), settled_at_stop=True),
            dict(trial(2), termination="turn_limit"),
            dict(trial(None), termination="terminal"),
            dict(trial(None), termination="unknown"),
            dict(termination="terminal"),
            trial(True),
            trial(-1),
            trial(1.0),
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                choose_robust(
                    ["original"], {"a": {"original": trial(None)}, "b": {"original": bad}}
                )

    def test_pruning_matches_exhaustive_search(self):
        from itertools import product

        for a, b, c, d in product((None, 0, 1, 2, 3), repeat=4):
            panel = {
                "a": dict(original=trial(a), left=trial(c)),
                "b": dict(original=trial(b), left=trial(d)),
            }
            plans = ["original", "left"]
            self.assertEqual(choose_robust(plans, panel), choose_robust(plans, panel, prune=True))
        panel = {"a": dict(original=trial(2), left=trial(2)), "b": dict(original=trial(3))}
        self.assertEqual(choose_robust(plans, panel, prune=True), "original")
        panel["a"]["left"] = trial(3)
        with self.assertRaisesRegex(ValueError, "Missing trial"):
            choose_robust(plans, panel, prune=True)

    def test_validation(self):
        panel = {"a": {"original": trial(0)}}
        for c in ([], ["left"], ["original", ""], ["original", "original"]):
            with self.subTest(c=c), self.assertRaises(ValueError):
                choose_robust(c, panel)
        for invalid in ({}, {"": panel["a"]}, {"b": None}, {"a": {}}):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                choose_robust(["original"], invalid)

    def test_cli_mixed_and_repeated_trials(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            scores = root / "scores.json"
            scores.write_text(json.dumps({"f": {"scores": {"original": 0, "left": 1}}}))

            def write(name, rows):
                path = root / name
                path.write_text("".join(json.dumps(row) + "\n" for row in rows))
                return path

            starts = write(
                "starts",
                [
                    dict(family="f", placement=k, raid=i, mission={}, position={})
                    for i, k in enumerate(("original", "left"))
                ],
            )
            a = [
                dict(trial(s), family="f", placement=k, matchup="a")
                for k, s in [("original", 3), ("left", 1)]
            ]
            b = [
                dict(trial(s), family="f", placement=k, matchup="b")
                for k, s in [("original", 0), ("left", 1)]
            ]
            first, second, mixed = write("a", a), write("b", b), write("all", a + b)

            def run(name, *paths):
                output = root / name
                args = ["--scores", str(scores)]
                for path in paths:
                    args.extend(["--trials", str(path)])
                main([*args, str(starts), str(output)])
                return json.loads(output.read_text())["placement"]

            self.assertEqual(run("single", first), "original")
            self.assertEqual(run("mixed", mixed), "left")
            self.assertEqual(run("repeated", first, second), "left")
            with self.assertRaisesRegex(ValueError, "Duplicate trial"):
                run("dup", first, mixed)
            with self.assertRaisesRegex(ValueError, "Incomplete opponent panel"):
                run("gap", first, write("elsewhere", [dict(row, family="g") for row in b]))
            with self.assertRaisesRegex(ValueError, "Empty trials file"):
                run("empty", first, write("blank", []))
