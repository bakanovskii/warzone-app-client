import json
import unittest

from train_raid_proposals import evaluate, fit


def action(x):
    return [float(x)] + [0.0] * 104


class ProposalTests(unittest.TestCase):
    def test_secondary_scores_do_not_replace_primary(self):
        stars = [("c", action(-1), action(1))] * 100
        opts = dict(self.options, star_pairs=stars, tune_star_pairs=[("d", action(-1), action(1))])
        weights, info = fit([self.x], [self.y], **opts)
        self.assertGreater(weights[0], 0)
        self.assertEqual(info["tune"]["families"], 1)
        self.assertEqual(info["tune"]["star_families"], 1)
        self.assertEqual(info["tune"]["stars"]["accuracy"], 0)
        self.assertIsNone(fit([self.x], [], **opts)[0])
        with self.assertRaisesRegex(ValueError, "Overlapping"):
            fit([self.x], stars, **opts)

    def setUp(self):
        self.x = ("a", action(1), action(-1))
        self.y = ("b", action(2), action(-1))
        self.options = dict(seed=23, device="cpu")

    def test_scoring_and_repeatability(self):
        weights, info = fit([self.x], [self.y], **self.options)
        self.assertEqual(len(weights), 105)
        self.assertGreater(weights[0], 0)
        self.assertEqual(weights[1:], [0.0] * 104)
        self.assertEqual(info["selected"]["accuracy"], 1)
        self.assertLess(info["selected"]["loss"], info["baseline"]["loss"])
        self.assertEqual((weights, info), fit([self.x], [self.y], **self.options))
        json.dumps((weights, info), allow_nan=False)

    def test_family_balancing_and_ties(self):
        rows = [self.x] * 7 + [("b", action(-1), action(1))]
        metrics = evaluate(action(1), rows, **self.options)
        self.assertAlmostEqual(metrics["accuracy"], 0.5)
        self.assertEqual(metrics["families"], 2)
        tied = evaluate(action(0), rows, **self.options)
        self.assertEqual(tied["accuracy_ci95"], [0.5, 0.5])

    def test_disable_on_regression_or_empty_split(self):
        for train, tune in (
            ([], [self.y]),
            ([self.x], []),
            ([self.x], [("b", action(-1), action(1))]),
        ):
            weights, info = fit(train, tune, **self.options)
            self.assertIsNone(weights)
            self.assertIsNone(info["selected"])

    def test_overlap_or_invalid_inputs(self):
        with self.assertRaisesRegex(ValueError, "Overlapping"):
            fit([self.x], [self.x], **self.options)
        for bad in ([0], action(float("inf")), action(1), [0] * 104 + [1]):
            with self.assertRaises(ValueError):
                fit([("a", action(1), bad)], [self.y], **self.options)
        with self.assertRaises(ValueError):
            evaluate([0.0] * 104, [self.x], **self.options)
