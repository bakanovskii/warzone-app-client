"""Tests for lazy pre-battle scouting and wider candidate ordering."""

import unittest
from unittest.mock import Mock

from play_raid_deployment import Trials, ordered_candidates, play


def row(k):
    return dict(family="map", placement=k, mission={}, position={}, raid=1)


class PlayTests(unittest.TestCase):
    def test_sparing_trials_and_cache(self):
        def simulate(r, op):
            score = {"original": (2, 3), "skip": (1, 2), "best": (3, 3)}[r["placement"]][op == "b"]
            return dict(payout=dict(stars=score), termination="terminal")

        names = ["original", "skip", "best", "never"]
        selected, records = play([row(k) for k in names], names, ["a", "b"], simulate)
        self.assertEqual(selected, row("best"))
        self.assertEqual(
            [(t["placement"], t["matchup"]) for t in records],
            [("original", "a"), ("skip", "a"), ("best", "a"), ("original", "b"), ("best", "b")],
        )
        inner = Mock(return_value=4)
        m = Trials(names, inner)
        self.assertEqual(m["best"], m["best"])
        inner.assert_called_once_with("best")

    def test_order_and_duplicates(self):
        group = [row(k) for k in ["original", "close", "b", "a", "c", "d", "e", "f", "new"]]
        group[3]["duplicate_of"] = "b"
        model = Mock()
        model.rank.return_value = {r["placement"]: i for i, r in enumerate(group) if i != 3}
        opening = Mock()
        opening.rank.return_value = {
            k: -v for k, v in model.rank.return_value.items() if k != "new"
        }
        self.assertEqual(
            ordered_candidates(group, model, None, 4), ["original", "close", "new", "f"]
        )
        self.assertEqual(
            ordered_candidates(group, model, opening, 8),
            ["original", "close", "b", "c", "d", "e", "f", "new"],
        )
        self.assertEqual(ordered_candidates(group, model, opening, 2), ["original", "close"])

    def test_mixed_families_or_repeated_opponents_rejected(self):
        group = [row("original"), row("close")]
        with self.assertRaises(ValueError):
            play(group, ["original"], ["a", "a"], None)
        group[1]["family"] = "other"
        with self.assertRaises(ValueError):
            play(group, ["original"], ["a"], None)
