"""Checks for balanced attack prefixes and the native hidden router export."""

import unittest

import torch
from train_raid_intent import metrics, pairs, predict, train


class IntentTests(unittest.TestCase):
    def setUp(self):
        self.styles = ["adaptive", "staged"]
        self.rows = []
        for i, split in enumerate(("train", "train", "valid", "test")):
            for j, style in enumerate(self.styles):
                x = [0.0] * 119
                x[0] = i
                x[103 + j] = 1.0
                self.rows.append(dict(family=str(i), split=split, style=style, reply=4, x=x))

    def test_complete_pairs_follow_style_order_and_do_not_mix_replies(self):
        self.rows[0]["reply"] = 6
        data = pairs(reversed(self.rows), self.styles, 4)
        self.assertEqual(list(data["train"].shape), [1, 2, 119])
        self.assertEqual(data["train"][0, :, 0].tolist(), [1.0, 1.0])
        torch.testing.assert_close(data["train"][0, :, 103:105], torch.eye(2))
        self.assertNotIn("test", pairs(self.rows[:-1], self.styles, 4))

    def test_reject_duplicate_and_overlapping_families_even_at_another_reply(self):
        row = self.rows[0]
        for extra in (row, dict(row, split="test", reply=6)):
            with self.assertRaises(ValueError):
                pairs([*self.rows, extra], self.styles, 4)
        for x in ([0.0] * 118, [float("nan")] * 119):
            with self.assertRaises(ValueError):
                pairs([dict(row, x=x), *self.rows[1:]], self.styles, 4)

    def test_merged_export_matches_validation_and_uses_train_statistics(self):
        threads = torch.get_num_threads()
        self.addCleanup(torch.set_num_threads, threads)
        torch.set_num_threads(1)
        data = pairs(self.rows, self.styles, 4)
        with torch.random.fork_rng(devices=[]):
            rule, best, history = train(data, 4, 0.6, "cpu")
        self.assertEqual(rule["center"][0], 0.5)
        self.assertEqual(len(rule["hidden"]["bias"]), 96)
        score = metrics(rule, data["valid"])
        self.assertAlmostEqual(score["log_loss"], best["validation_loss"], places=5)
        self.assertEqual(best, min(history, key=lambda a: a["validation_loss"]))
        rule["weights"] = [[0.0] * 96] * 2
        rule["bias"] = [0.0, 0.0]
        p = predict(rule, data["test"])
        torch.testing.assert_close(p, torch.full_like(p, 0.5))
        self.assertEqual(metrics(rule, data["test"])["routed"], 0)


if __name__ == "__main__":
    unittest.main()
