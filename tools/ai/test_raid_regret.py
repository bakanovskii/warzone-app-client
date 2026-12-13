"""Checks for matched afterstate outcomes and native checkpoint export."""

import unittest

import numpy as np
import torch
from train_raid_regret import examples, export_head, pair_weights, training_grid, training_support


class RegretTests(unittest.TestCase):
    def setUp(self):
        self.row = dict(
            family="first",
            position_id="a",
            split="train",
            x=[[0.0] * 135, [1.0] * 135, [2.0] * 135],
            outcomes={"one": [0, 1, 3], "two": [3, None, 1], "three": [None, 2, 3]},
        )
        self.valid = dict(self.row, family="second", split="valid")

    def test_compare_on_common_settlements_including_nonreference_pairs(self):
        train, valid, stats = examples([self.row, self.valid])
        self.assertEqual(len(train), 3)
        self.assertEqual(len(valid), 1)
        self.assertEqual(stats["train_pairs"], 5)
        self.assertEqual(stats["train_different"], 5)
        self.assertEqual(valid[0][2], [0, 1, 3])
        self.assertTrue(train[0][4])
        self.assertFalse(train[2][4])
        # Style two did not settle on the middle move. It must not
        # inflate the worst score of the first move when comparing those two.
        self.assertEqual(train[0][3].argmax(1).tolist(), [0, 1])
        self.assertEqual(train[1][3].argmax(1).tolist(), [3, 3])
        np.testing.assert_equal(train[1][2][0], [0.5, 0, 0, 0.5])

    def test_different_rewards_with_identical_inputs_are_excluded(self):
        self.row["x"][2] = self.row["x"][0]
        train, _, stats = examples([self.row, self.valid])
        self.assertEqual(len(train), 2)
        self.assertEqual(stats["train_identical"], 2)

    def test_reject_leakage_duplicates_and_malformed_payouts(self):
        for bad in (
            self.row,
            dict(self.row, position_id="b", split="valid"),
            dict(self.valid, outcomes={"one": [2, 1]}),
            dict(self.valid, outcomes={"one": [2, False, 3]}),
            dict(self.valid, x=[[float("nan")] * 135] * 3),
        ):
            with self.assertRaises(ValueError):
                examples([self.row, bad, self.valid])

    def test_risk_sweep_requires_distinct_matched_targets(self):
        for styles, expected in ((["one"], 16), (["one", "two"], 48)):
            row = dict(self.row, outcomes={s: self.row["outcomes"][s] for s in styles})
            train, _, _ = examples([row, self.valid])
            grid = training_grid([r[2] for r in train], [r[3] for r in train])
            self.assertEqual(len(grid), expected)
            self.assertEqual(grid[0][1], 0.0)

    def test_tie_only_families_do_not_cancel_contrast_balance(self):
        ids = torch.tensor([0, 0, 1, 2, 2])
        args = (
            ids,
            torch.nn.functional.one_hot(ids).float(),
            torch.tensor([1.0, 1.0, 1.0, 0.0, 1.0]),
            torch.tensor([0.0, 0.0, 0.0, 1.0, 1.0]),
            torch.tensor([[0.25], [0.25]]),
            torch.tensor([[0.0], [1.0]]),
        )
        w = pair_weights(*args, True)
        torch.testing.assert_close(w[0], torch.tensor([0.05, 0.05, 0.1, 0.4, 0.4]))
        torch.testing.assert_close(w[1], torch.tensor([0.05, 0.05, 0.1, 0.0, 0.8]))
        torch.testing.assert_close(
            pair_weights(*args, False)[:, -2:].sum(1), torch.full((2,), 1 / 3)
        )

    def test_balanced_single_class_is_finite(self):
        ids = torch.zeros(3, dtype=torch.long)
        for label in (0.0, 1.0):
            w = pair_weights(
                ids,
                torch.ones(3, 1),
                torch.ones(3),
                torch.full((3,), label),
                torch.tensor([[0.15]]),
                torch.tensor([[1.0]]),
                True,
            )
            torch.testing.assert_close(w, torch.full((1, 3), 1 / 3))

    def test_support_counts_active_comparisons_and_not_attackers(self):
        train, valid, _ = examples([self.row, self.valid])
        selected = dict(parameters=[135, 0.0, 0.05, 0.15, True])
        support = training_support(train, valid, selected, False)
        self.assertEqual(support["active_pairs"], 2)
        self.assertEqual(support["active_contrasts"], 2)
        self.assertEqual(support["contrast_weight"], 1.0)
        self.assertEqual(support["validation_decisions"], 1)
        self.assertEqual(support["validation_improvable"], 0)

    def test_export_recovers_average_logits(self):
        g = torch.Generator().manual_seed(7)

        def rnd(*dims):
            return torch.randn(*dims, generator=g)

        x = rnd(13, 135)
        w, b, o, c = rnd(3, 135, 32), rnd(3, 1, 32), rnd(3, 32, 4), rnd(3, 1, 4)
        mu, sd = rnd(135), rnd(135).abs() + 1.0
        head = export_head(w, b, o, c, mu, sd)
        self.assertEqual(len(head["hidden"]), 96)
        z = (x.double() - mu.double()) / sd.double()
        logits = (torch.relu(z @ w.double() + b.double()) @ o.double() + c.double()).mean(0)
        weights, bias, output = [
            torch.tensor([a[k] for a in head["hidden"]], dtype=torch.double)
            for k in ("weights", "bias", "output")
        ]
        actual = torch.relu(x.double() @ weights.T + bias) @ output + torch.tensor(
            head["output_bias"], dtype=torch.double
        )
        torch.testing.assert_close(logits, actual, atol=1e-10, rtol=1e-10)


if __name__ == "__main__":
    unittest.main()
