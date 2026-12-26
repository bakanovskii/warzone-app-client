import unittest

if __package__:
    from . import raid_attack_forecast as teacher
else:
    import raid_attack_forecast as teacher


class TestForecast(unittest.TestCase):
    def test_native_indices_and_equal_scenario_mass(self):
        a = {17: [0.2, 0.8, 0, 0], 3: 0}
        b = {3: [0.1, 0, 0, 0.9], 17: 1}
        c = {3: 1, 17: 1}
        decision = teacher.choose([17, 3], {"a": a, "b": b, "c": c})
        self.assertEqual(decision.selected, 3)
        self.assertEqual((decision.prefer_incumbent, decision.prefer_alternative), (1, 1))
        self.assertAlmostEqual(decision.scores[0], 2.8 / 3)
        self.assertAlmostEqual(decision.scores[1], 3.7 / 3)
        self.assertEqual(decision, teacher.choose([17, 3], {"c": c, "b": b, "a": a}))
        self.assertEqual(teacher.choose([3, 17], {"c": c, "b": b, "a": a}).selected, 3)

    def test_tied_mean_and_roundoff(self):
        a = {17: 0, 3: 3}
        b = {3: 0, 17: [0, 0, 0, 0.999999]}
        self.assertEqual(teacher.choose([17, 3], {"a": a, "b": b}).selected, 17)

    def test_no_missing_or_duplicate_orders(self):
        for orders, guards in [
            ([0, 0], {"x": {0: 1}}),
            ([-1, 2], {"x": {-1: 1, 2: 2}}),
            ([0, 1], {}),
            ([0, 1], {"x": {0: 1}}),
            ([0, 1], {"x": {0: 1, 2: 2}}),
            ([0, 1], {"x": {False: 1, 1: 2}}),
        ]:
            with self.assertRaises(ValueError):
                teacher.choose(orders, guards)

    def test_invalid_predictions(self):
        for v in (
            None,
            -1,
            4,
            True,
            0.9,
            [0.5],
            [0, 0, 0, 0],
            [1, -0.1, 0.1, 0],
            [0, 0, 1, float("nan")],
        ):
            with self.assertRaises(ValueError):
                teacher.choose([2, 9], {"x": {2: v, 9: 2}})

    def test_keep_opposing_results_separate(self):
        lose = ("surrender", 0)
        win = ("terminal", 2)
        data = {"x": {9: win, 2: lose}, "y": {2: win, 9: lose}, "z": {9: win, 2: win}}
        result = teacher.evidence([2, 9], data)
        self.assertTrue(result.conflict)
        self.assertEqual(result, teacher.PairEvidence(3, 0, 1, 1))
        data["y"][2] = ("limit", 3)
        result = teacher.evidence([2, 9], data)
        self.assertFalse(result.conflict)
        self.assertEqual(result, teacher.PairEvidence(2, 1, 0, 1))

    def test_forecast_is_not_settlement(self):
        for wrong in [("forecast", 2), ("terminal", None), ("surrender", 1), ("terminal", 4)]:
            with self.assertRaises(ValueError):
                teacher.evidence([2, 9], {"x": {2: ("limit", None), 9: wrong}})


if __name__ == "__main__":
    unittest.main()
