import unittest
from copy import deepcopy

import numpy as np
import raid_attack_value as value
import torch


def parent():
    return dict(
        format="warzone-self-play-value-v5",
        unit_encoder=[{"weights": [0.0]}],
        pvp_head=dict(
            hidden=[dict(weights=[0.0] * 119, bias=1.0, output=[0.0] * 4)],
            output_bias=[0.0] * 4,
        ),
    )


def game(family, replies=1, score=1):
    def inputs(side):
        x = [0.0] * 135
        x[119] = score / 3
        x[129] = side
        return x

    return dict(
        family=family,
        attack="actor",
        model="model",
        digest="digest",
        stop="terminal",
        payout=dict(stars=2),
        frames=[
            dict(
                inputs=inputs(0), attack_inputs=inputs(1), reply=i + 1, played="move", stock="move"
            )
            for i in range(replies)
        ],
    )


class AttackValueTests(unittest.TestCase):
    def setUp(self):
        self.options = dict(seed=42, device="cpu", steps=4, min_families=1)

    def test_require_compatible_encoder(self):
        value.verify_encoder(parent(), parent())
        for source in ({}, dict(unit_encoder=[2])):
            with self.assertRaisesRegex(ValueError, "encoder"):
                value.verify_encoder(parent(), source)

    def test_guard_does_not_trade_off_wins_or_late_predictions(self):
        base = dict(win=0.5, stars=1.0, after_star=0.24)
        better = dict(base, stars=0.9)
        self.assertTrue(value._improves(better, base, base))
        for bad in (dict(better, win=0.6), dict(better, after_star=0.25), base):
            self.assertFalse(value._improves(bad, base, base))

    def test_no_leakage_or_mislabelled_split(self):
        for row in (game("a"), dict(game("b"), split="valid")):
            with self.assertRaises(ValueError):
                value.fit(parent(), [game("a")], [row], **self.options)

    def test_unsettled_excluded_and_late_phase_uses_current_score(self):
        data = [
            game("a", 2),
            game("b"),
            game("c", score=0),
            dict(game("d"), stop="turn_limit", payout=None),
        ]
        (x, _, _, w), _, h = value._batch(data, "train", "cpu")
        self.assertEqual(h["after_star_families"], 2)
        self.assertEqual(x.shape, (8, 135))
        np.testing.assert_allclose(w.numpy(), [0.125] * 4 + [0.25] * 2 + [0.0] * 2)

    def test_skip_and_export(self):
        model = parent()
        original = deepcopy(model)
        result, details = value.fit(model, [game("a")], [game("b", score=0)], **self.options)
        self.assertIs(model, result)
        self.assertEqual(details["selected"]["step"], 0)
        result, details = value.fit(model, [game("a")], [game("b")], **self.options)
        self.assertEqual(model, original)
        self.assertEqual(details["selected"]["step"], 4)
        head = value.line.Head(result["pvp_objective_head"], 4)
        batch, _, _ = value._batch([game("b")], "tune", "cpu")
        for key, score in value._measure(head, batch).items():
            self.assertAlmostEqual(score, details["selected"][key])
        prob = head(torch.zeros(1, 135)).softmax(1)
        self.assertGreater(float(prob.detach()[0, 2]), 0.25)

    def test_after_star_can_still_be_lost(self):
        logits = torch.tensor([[10.0, 0.0, 0.0, 0.0]])
        self.assertLess(float(value._errors(logits, torch.tensor([0]))), 1e-6)
        self.assertGreater(float(value._errors(logits, torch.tensor([3]))), 0.99)
