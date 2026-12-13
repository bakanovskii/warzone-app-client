"""Regression tests for observed-state routing in native defence tournaments."""

import copy
import unittest

import torch
from train_raid_reply_router import STYLES, fit_payoffs, fit_style, validate


class ReplyRouterTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        self.rows = []
        for i in range(6):
            for j, style in enumerate(STYLES):
                x = [0.0] * 119
                x[103 + j] = 1.0
                self.rows.append(
                    dict(
                        x=x,
                        family=str(i),
                        source="archive",
                        style=style,
                        split="train" if i < 5 else "valid",
                        phase="fourth_reply",
                    )
                )

    def test_validation_labels_cannot_affect_fitted_scores(self):
        before, report = fit_style(self.rows, "cpu")
        self.assertEqual(report["archive_validation"]["fourth_reply"]["accuracy"], 1.0)
        for r in self.rows[-5:]:
            r["style"] = STYLES[(STYLES.index(r["style"]) + 1) % len(STYLES)]
        after, other = fit_style(self.rows, "cpu")
        self.assertEqual(before, after)
        self.assertEqual(report["winner"], other["winner"])
        self.assertEqual(other["archive_validation"]["fourth_reply"]["accuracy"], 0.0)

    def test_corrupt_rows_are_rejected(self):
        for bad in (
            dict(family="0"),
            dict(style="unknown"),
            dict(x=[0.0] * 103),
            dict(x=[float("nan")] * 119),
            dict(phase="terminal"),
        ):
            records = copy.deepcopy(self.rows)
            records[-1].update(bad)
            with self.subTest(bad=list(bad)), self.assertRaises(ValueError):
                validate(records)

    def test_partial_pairs_use_only_official_results(self):
        pairs = [dict(family="one", style=k, stars=[3, 1, 2]) for k in STYLES]
        pairs += [
            dict(family="two", style=STYLES[0], stars=[0, None, 3]),
            dict(family="three", style=STYLES[0], stars=[None, 0, 0]),
        ]
        matrix, stats = fit_payoffs(pairs)
        self.assertEqual(stats["counts"][1][0], 1)
        self.assertEqual(stats["counts"][2][0], 2)
        self.assertEqual(matrix[1][0], 2 / 16)
        self.assertEqual(matrix[2][0], -2 / 17)
        with self.assertRaises(ValueError):
            fit_payoffs([*pairs, pairs[0]])


if __name__ == "__main__":
    unittest.main()
