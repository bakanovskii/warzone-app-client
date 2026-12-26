"""Crossed outcome signs, incomplete games and the map as a sampling unit."""

import itertools
import unittest

if __package__:
    from .raid_coupling import common, effect
else:
    from raid_coupling import common, effect

ARMS = ("old", "proposal", "student", "swap")


def card(i, first, second=None, *, case=0):
    def scores(xs):
        return dict(zip(ARMS, xs, strict=True))

    return dict(
        case=case, family=f"f{i}", geometry=f"g{i}", rows=[scores(first), scores(second or first)]
    )


class CouplingTests(unittest.TestCase):
    def test_loss_of_planner_gain_after_the_network_changes(self):
        maps = [card(i, [3, 0, 1, 1]) for i in range(3)]
        data = common(maps, ARMS)
        self.assertEqual(data["pairs"], 6)
        self.assertEqual(data["arms"]["proposal"]["holds"], 6)
        metrics = effect(maps, ARMS, draws=32)["metrics"]
        self.assertEqual(metrics["holds"]["delta"], -6)
        self.assertEqual(metrics["stars_saved"]["delta"], -18)
        self.assertEqual(metrics["threes_prevented"]["by_attacker"], [-3, -3])
        self.assertEqual(metrics["holds"]["interval"], [-1, -1])

    def test_opponents_stay_together_within_cases(self):
        maps = [
            card(0, [0, 1, 2, 2], [1, 0, 3, 3]),
            card(1, [2, 0, 3, 3], [0, 2, 0, 1]),
            card(2, [3, 0, 0, 0], case=1),
        ]
        out = effect(maps, ARMS[:2], draws=300)
        self.assertEqual(out["metrics"]["holds"]["by_case"], {"0": 0, "1": 2})
        self.assertEqual(out["metrics"]["holds"]["interval"], [1 / 3, 1 / 3])

    def test_common_panel_and_matched_effect_use_explicit_denominators(self):
        maps = [card(0, [0, 1, 0, 0], [1, 0, 1, -1], case=1), card(1, [1, 0, 0, 0])]
        self.assertEqual(common(maps, ARMS)["pairs"], 3)
        self.assertEqual(effect(maps, ARMS, draws=10)["pairs"], 2)
        self.assertIsNone(effect(maps, ARMS, draws=10)["metrics"]["holds"]["interval"])
        self.assertEqual(effect(maps, ARMS[:2], draws=10)["pairs"], 4)
        self.assertEqual(common(maps, ARMS)["arms"]["swap"]["unfinished"], 1)

    def test_missing_outcome_bounds_match_exhaustive_completions(self):
        for names in [ARMS, ARMS[:2]]:
            actual = effect([card(0, [-1, 0, 1, 2], [3, 1, 0, -1])], names, draws=8)
            self.assertEqual(actual["complete_maps"], 0)
            outcomes = [
                effect([card(0, [a, 0, 1, 2], [3, 1, 0, b])], names, draws=8)["metrics"]
                for a, b in itertools.product(range(4), repeat=2)
            ]
            for k, v in actual["metrics"].items():
                values = [row[k]["delta"] for row in outcomes]
                self.assertEqual(v["all_outcomes_bounds"], [min(values), max(values)])
                self.assertIsNone(v["per_game"])

    def test_reject_duplicate_maps_missing_arms_and_invalid_scores(self):
        a = card(1, [1, 0, 1, 0])
        b = card(2, [1, 2, 2, 3])
        for corrupt in [
            dict(b, geometry=a["geometry"]),
            dict(b, family=a["family"]),
            dict(b, rows=[{}]),
            card(2, [3, None, 0, 0]),
            card(2, [True, 0, 0, 1]),
        ]:
            with self.assertRaises(ValueError):
                effect([a, corrupt], ARMS)
        with self.assertRaises(ValueError):
            effect([a], ["old", "old"])
