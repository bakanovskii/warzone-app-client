"""Deployment selection must only use pre-battle inputs at inference time."""

import itertools
import json
import unittest

import torch
from train_raid_deployment import Selector, fit, pair_loss, samples


def corpus():
    return [
        dict(
            family=f,
            split=s,
            placement=k,
            features=dict(a=x, b=1),
            matchup="g5-mini",
            termination="terminal",
            payout=dict(stars=stars),
        )
        for f, s in (("t", "train"), ("v", "valid"))
        for k, x, stars in (("near", 1, 3), ("far", -1, 0), ("mid", 0, 1))
    ]


class DeploymentTests(unittest.TestCase):
    def test_loss_matches_all_pairs_and_ignores_padding(self):
        y = torch.tensor([[3.0, 0.0, 1.0], [2.0, 1.0, 0.0]])
        mask = torch.tensor([[1.0, 1.0, 1.0], [1.0, 1.0, 0.0]])
        p = torch.tensor([[[2.0, 2.0, 0.0], [8.0, 5.0, 99.0]]])
        loss = pair_loss(p, y, mask)
        diff = (p - y)[0, 0]
        self.assertAlmostEqual(
            float(loss[0, 0]),
            sum(float((a - b) ** 2) for a, b in itertools.combinations(diff, 2)) / 3,
            places=5,
        )
        self.assertEqual(float(loss[0, 1]), 4)
        torch.testing.assert_close(loss, pair_loss(p + 7, y, mask))

    def test_rewards_and_unknowns(self):
        data = corpus()
        data[2].update(payout=None, termination="repetition")
        _, _, batch = samples(data, 1.0)
        self.assertEqual(batch["train"][1].tolist(), [[0.0, 4.0]])
        self.assertEqual(batch["valid"][1].tolist(), [[0.0, 2.0, 4.0]])

    def panel(self):
        data = corpus()
        for row in data:
            first = dict(payout=row.pop("payout"), termination=row.pop("termination"))
            row["opponents"] = dict(a=first, b=dict(termination="terminal", payout=dict(stars=1)))
        return data

    def test_panel_rewards_and_unknowns(self):
        data = self.panel()
        data[2]["opponents"]["b"] = dict(payout=None, termination="turn_limit")
        _, _, batch = samples(data, 1.0, 0.5)
        self.assertEqual(batch["train"][1].tolist(), [[0.5, 2.5]])
        self.assertEqual(batch["valid"][1].tolist(), [[0.5, 2.0, 2.5]])
        _, _, batch = samples(data, 1.0, 1.0)
        self.assertEqual(batch["train"][1].tolist(), [[0.0, 2.0]])

    def test_panel_requires_constant_opponents(self):
        for changed in (dict(payout=None), dict(opponents={}), dict(opponents=None)):
            data = self.panel()
            data[0].update(changed)
            with self.assertRaises(ValueError):
                samples(data, 1.0)
        data = self.panel()
        panel = data[-1]["opponents"]
        panel["different"] = panel.pop("b")
        with self.assertRaisesRegex(ValueError, "same opponent"):
            samples(data, 1.0)
        with self.assertRaises(ValueError):
            samples(self.panel(), 1.0, 1.1)

    def test_input_guards(self):
        for change in (
            dict(split="test"),
            dict(family="v", placement="x"),
            dict(matchup="other"),
            dict(placement="far"),
            dict(duplicate_of="x"),
            dict(settled_at_stop=True),
            dict(payout=None),
            dict(payout=dict(stars=4)),
            dict(features={"a": float("nan"), "b": 1}),
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                data = corpus()
                data[0].update(change)
                samples(data, 1.0)

    def test_no_supervised_variation(self):
        data = corpus()
        for row in data[:3]:
            row["payout"]["stars"] = 2
        with self.assertRaisesRegex(ValueError, "informative"):
            samples(data, 1.0)

    def test_portable_ranking_ignores_metadata_and_payout(self):
        data = corpus()
        data[3]["features"]["b"] = 2000
        model, stats = fit(data, members=4, steps=15, hidden=8)
        self.assertEqual(stats["samples"]["train"]["pairs"], 3)
        self.assertEqual(model["mean"], [0.0, 1.0])
        selector = Selector(json.loads(json.dumps(model)))
        scores = selector.rank(data[:3])
        self.assertGreater(scores["near"], scores["far"])
        for r in data:
            r.pop("payout")
            r.pop("termination")
            r["split"] = "test"
        reordered = selector.rank(data[:3][::-1])
        for k, score in scores.items():
            self.assertAlmostEqual(score, reordered[k], places=12)
        with self.assertRaises(ValueError):
            selector.rank(data)
        with self.assertRaises(ValueError):
            selector.rank([data[0], data[0]])
        data[0]["features"].pop("a")
        with self.assertRaises(ValueError):
            selector.rank(data[:3])


if __name__ == "__main__":
    unittest.main()
