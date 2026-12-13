"""Regression cases for matched raid metrics."""

import unittest

from score_raid_branches import paired_report


def result(s):
    if s is None:
        return dict(payout=None, hq=False, stars=0)
    return dict(payout=dict(stars=s, honor=10 * s - 4), hq=s >= 2)


def case(family, style, a, b):
    return dict(family=family, style=style, outcomes=dict(mini=result(a), test=result(b)))


class BranchTests(unittest.TestCase):
    def test_strict_wins_and_first_star_are_distinct(self):
        rows = [
            case("a", "1", 3, 2),
            case("a", "2", 1, 0),
            case("b", "1", 0, 1),
            case("b", "2", 0, 0),
        ]
        out = paired_report(rows, ["mini", "test"], draws=500)
        arm = out["arms"]["test"]
        self.assertEqual(arm["better_equal_worse"], [2, 1, 1])
        self.assertEqual(arm["distribution"], [2, 1, 1, 0])
        self.assertEqual(arm["means"]["defence_win"], 0.5)
        self.assertEqual(arm["delta"]["stars"], -0.25)
        self.assertEqual(arm["delta"]["honor"], -2.5)
        self.assertEqual(arm["delta"]["hq_loss"], 0)
        self.assertEqual(arm["delta_ci95"]["stars"], [-1, 0.5])

    def test_all_arms_need_a_settlement(self):
        rows = [case("a", "1", 1, None), case("b", "1", None, 2), case("c", "1", 2, 2)]
        out = paired_report(rows, ["mini", "test"])
        self.assertEqual(out["missing"], dict(mini=1, test=1))
        self.assertEqual(out["paired"], 1)
        self.assertNotIn("delta_ci95", out["arms"]["test"])
        self.assertNotIn("arms", paired_report(rows[:2], ["mini", "test"]))

    def test_invalid_or_duplicate_game(self):
        row = case("a", "1", 1, 2)
        for data in ([row, row], [case("a", "1", -1, 2)], [case("a", "1", 2, 4)]):
            with self.assertRaises(ValueError):
                paired_report(data, ["mini", "test"])
