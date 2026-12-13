"""Checks for partial outcomes, hidden history and export in the raid trainer."""

import unittest

import torch
from train_raid_history import fit, pack, predict, prepare


class HistoryTests(unittest.TestCase):
    def setUp(self):
        self.row = dict(
            family="A",
            split="train",
            style="one",
            history=[0.0] * 16,
            x=[[0.0] * 135, [1.0] * 135],
            y=[2, 0],
            terminal=[None, None],
            targets=[[1, 0], [0, 0]],
        )
        self.valid = dict(self.row, family="B", split="valid")

    def test_histories_are_identical_before_all_replies(self):
        r = dict(self.row, history=list(range(16)), targets=[None, [0, 1]], y=[None, 3])
        data = prepare([r, self.valid])
        x, y, _, future, exists, _ = pack(data["train"], "cpu")
        self.assertTrue(exists.all())
        torch.testing.assert_close(x[0, 0, -16:], x[0, 1, -16:])
        self.assertEqual(y.tolist(), [[-1, 3]])
        self.assertEqual(future.tolist(), [[[-1.0, -1.0], [0.0, 1.0]]])

    def test_invalid_or_leaking_records(self):
        for r in (
            dict(self.row, split="valid", style="two"),
            self.row,
            dict(self.row, style="two", history=[0.0] * 15),
            dict(self.row, style="two", x=[[float("nan")] * 135] * 2),
            dict(self.row, style="two", y=[None, False]),
            dict(self.row, style="two", targets=[None, [2, 0]]),
            dict(self.row, style="two", terminal=[3, None]),
        ):
            with self.assertRaises(ValueError):
                prepare([self.row, self.valid, r])

    def test_export_and_masking(self):
        threads = torch.get_num_threads()
        self.addCleanup(torch.set_num_threads, threads)
        torch.set_num_threads(1)
        data = prepare(
            [
                dict(
                    self.row,
                    family=str(i),
                    history=[float(i)] * 16,
                    split="train" if i < 5 else "valid",
                )
                for i in range(10)
            ]
        )
        with torch.random.fork_rng(devices=[]):
            results = fit(data, "cpu")
        self.assertEqual(len(results), 4)
        for key, (metrics, rule) in results.items():
            self.assertEqual(metrics["valid"], 5)
            self.assertEqual(rule["center"][-1], 2.0)
            self.assertEqual(len(rule["hidden"]["bias"]), 96)
            x = torch.tensor(self.row["x"])
            x = torch.cat([x, torch.ones(2, 16)], 1)
            p = predict(rule, x)
            self.assertTrue(0 <= p[1] < p[0] <= 3)
            if key in ("board", "auxiliary"):
                self.assertEqual(
                    torch.count_nonzero(torch.tensor(rule["hidden"]["weights"])[:, 135:]), 0
                )


if __name__ == "__main__":
    unittest.main()
