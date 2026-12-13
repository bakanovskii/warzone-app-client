"""Contract checks for learning the attacking preference between two native moves."""

import json
import unittest

import torch
import train_raid_league_attack as league
from train_raid_forks import evaluate, examples, fit, margins, pack


def row(family="A", split="train", ply=1, mini=(0, 2), three=(1, 3)):
    return dict(
        family=family,
        split=split,
        ply=ply,
        x=[[0.0] * league.WIDTH, [1.0] * league.WIDTH],
        y=dict(mini=list(mini), three=list(three)),
    )


def parent():
    return dict(
        format=league.FORMAT,
        training_battles=75,
        hidden=[dict(weights=[0.01] * league.WIDTH, bias=0.1, output=0.2)],
    )


class ForkTests(unittest.TestCase):
    def setUp(self):
        self.valid = row("hold", "valid")

    def test_strict_and_weak_dominance_in_both_directions(self):
        rows = [
            row(),
            row(ply=3, mini=(3, 1), three=(1, 0)),
            row(ply=5, mini=(2, 2)),
            row(ply=7, mini=(1, 0), three=(3, 3)),
            self.valid,
        ]
        train, _, stats = examples(rows)
        self.assertEqual([s for _, s, _ in train], [1, -1, 1, -1])
        self.assertEqual(stats["train"]["one"], 2)
        train, _, stats = examples(rows, strict=True)
        self.assertEqual([s for _, s, _ in train], [1, -1])
        self.assertEqual(stats["train"]["one_tied"], 2)

    def test_filter_incomplete_conflicting_tied_and_indistinguishable_pairs(self):
        train, valid, stats = examples(
            [
                row(mini=(None, 2)),
                row(ply=3, three=(3, 2)),
                row(ply=5, three=(2, 2), mini=(1, 1)),
                dict(row(ply=7), x=[[1.0] * league.WIDTH] * 2),
                self.valid,
            ]
        )
        self.assertFalse(train)
        self.assertEqual(len(valid), 1)
        for key in ("incomplete", "conflict", "tie", "identical"):
            self.assertEqual(stats["train"][key], 1)
        with self.assertRaises(ValueError):
            fit(parent(), train, valid, "cpu")

    def test_invalid_split_ply_features_and_payouts(self):
        for bad in (
            row("hold", mini=(None, 0)),
            row(split="test"),
            row(ply=0),
            row(ply=-1),
            row(ply=True),
            row(ply=2),
            row(mini=(0, 4)),
            row(three=(1, False)),
            row(three=(1,)),
            dict(row(), y={"mini": [1, 2]}),
            dict(row(), x=[[0.0] * 115] * 2),
            dict(row(), x=[[float("nan")] * league.WIDTH] * 2),
        ):
            with self.assertRaises(ValueError):
                examples([bad, self.valid])

    def test_equal_family_weight_after_filtering(self):
        train, _, _ = examples(
            [row(), row(ply=3), row(ply=5, mini=(0, None)), row("B"), self.valid]
        )
        self.assertEqual([w for _, _, w in train], [0.5, 0.5, 1.0])
        tensors = pack(train, "cpu")
        torch.testing.assert_close(tensors[2], torch.tensor([0.25, 0.25, 0.5]))

    def test_action_order_invariance(self):
        logits = torch.tensor([[1.0, 2.0], [2.0, 1.0]])
        signs = torch.tensor([1.0, -1.0])
        torch.testing.assert_close(margins(logits, signs), margins(logits.flip(1), -signs))
        torch.testing.assert_close(margins(logits, signs), torch.ones(2))

    def test_deterministic_cpu_export_with_single_validation_pair(self):
        self.addCleanup(torch.set_num_threads, torch.get_num_threads())
        torch.set_num_threads(1)
        train, valid, _ = examples([row(), self.valid])
        with torch.random.fork_rng(devices=[]):
            model, report = fit(parent(), train, valid, "cpu", epochs=2)
            repeated = fit(parent(), train, valid, "cpu", epochs=2)
            reloaded = league.network(json.loads(json.dumps(model)), "cpu")
        self.assertEqual((model, report), repeated)
        self.assertEqual(report["selected"]["pairs"], 1)
        self.assertLess(report["selected"]["loss"], report["before"]["loss"])
        self.assertEqual(report["selected"]["loss"], min(i["loss"] for i in report["history"]))
        self.assertEqual(report["selected"]["loss"], evaluate(reloaded, pack(valid, "cpu"))["loss"])


if __name__ == "__main__":
    unittest.main()
