import unittest
from unittest.mock import patch

import numpy as np
import torch
from train_raid_line_value import _improves, contrast_batch, contrast_loss, examples, fit, losses


def features(attack):
    return [0.0] * 129 + [float(attack)] + [0.0] * 5


def game(family="a", digest="d", length=1):
    return dict(
        family=family,
        attack="a",
        model="p",
        digest=digest,
        stop="terminal",
        payout=dict(stars=0),
        frames=[
            dict(
                reply=i + 1, inputs=features(False), attack_inputs=features(True), played=1, stock=1
            )
            for i in range(length)
        ],
    )


class LineValueTests(unittest.TestCase):
    def test_only_better_calibration_is_proposed_after_rank_veto(self):
        parent = dict(
            pvp_head=dict(
                hidden=[dict(weights=[0.0] * 119, bias=1.0, output=[0.0] * 4)],
                output_bias=[0.0] * 4,
            )
        )
        args = parent, [game()], [game("b")]
        with patch("train_raid_line_value._improves", return_value=False):
            opts = dict(device="cpu", seed=3, steps=8)
            self.assertIs(fit(*args, **opts)[0], parent)
            alt, info = fit(*args, propose=True, **opts)
            self.assertTrue(info["provisional"])
            self.assertIn("pvp_objective_head", alt)
            self.assertNotIn("pvp_objective_head", parent)
            for key in ["win", "stars"]:
                self.assertLess(info["selected"][key], info["history"][0][key])
            with patch(
                "train_raid_line_value.metrics",
                side_effect=[dict(win=1, stars=1), dict(win=0.5, stars=2)],
            ):
                self.assertIs(fit(*args, propose=True, **opts)[0], parent)

    def test_win_gain_must_preserve_star_ranking(self):
        initial = dict(win=0.5, stars=0.8, ranking=0.5, star_ranking=0.6)
        better = dict(initial, win=0.4, ranking=0.55)
        self.assertTrue(_improves(better, initial, initial))
        worse = dict(better, ranking=0.65, star_ranking=0.59)
        self.assertFalse(_improves(worse, initial, better))
        self.assertTrue(_improves(dict(worse, star_ranking=0.60), initial, better))

    def test_loss_severity_does_not_label_a_win(self):
        logits = torch.tensor([[[-9.0, 4.0, 0.0, 0.0], [8.0, 0.0, 0.0, 4.0]]], requires_grad=True)
        w = torch.ones(1)
        preferred = contrast_loss(logits, w, stars=True)
        self.assertLess(preferred, contrast_loss(logits.flip(1), w, stars=True))
        self.assertGreater(contrast_loss(logits, w), contrast_loss(logits.flip(1), w))
        preferred.backward()
        self.assertTrue((logits.grad[..., 0] == 0).all())
        self.assertLess(logits.grad[0, 0, 1], 0)
        self.assertGreater(logits.grad[0, 0, 3], 0)

    def test_secondary_families_do_not_count_toward_win_quorum(self):
        parent = dict(
            pvp_head=dict(
                hidden=[dict(weights=[0.0] * 119, bias=1.0, output=[0.0] * 4)],
                output_bias=[0.0] * 4,
            )
        )
        x, y = features(True), features(True)
        y[0] = 1.0
        config = dict(device="cpu", seed=13, steps=3, tune_star_pairs=[("b", x, y)])
        _, info = fit(parent, [game()], [game("b")], star_pairs=[("a", x, y)], **config)
        self.assertEqual(info["tune"]["contrast_families"], 0)
        self.assertEqual(info["tune"]["star_contrast_families"], 1)
        self.assertIn("star_ranking", info["selected"])
        self.assertNotIn("ranking", info["selected"])
        with self.assertRaisesRegex(ValueError, "outside"):
            fit(parent, [game()], [game("b")], star_pairs=[("b", x, y)], **config)

    def test_equal_families_then_games(self):
        (x, y, w), ids, stats = examples([game(), game(digest="e", length=3), game("b")])
        self.assertEqual(ids, {"a", "b"})
        self.assertEqual(stats["positions"], 10)
        self.assertEqual(list(x[:, 129]), [0, 1] * 5)
        self.assertTrue((y == 0).all())
        np.testing.assert_allclose([sum(w[:2]), sum(w[2:8]), sum(w[8:])], [0.25, 0.25, 0.5])

    def test_only_settled_continuations(self):
        r = game("b")
        r.update(stop="repetition", payout=None)
        _, ids, stats = examples([game(), r])
        self.assertIn("b", ids)
        self.assertEqual(stats["used"], 1)
        with self.assertRaises(ValueError):
            examples([dict(game(), settled_at_stop=True)])

    def test_reject_mismatch(self):
        for changes in (
            dict(played=2),
            dict(inputs=features(True)),
            dict(reply=4),
            dict(inputs=[0]),
        ):
            r = game()
            r["frames"][0].update(changes)
            with self.assertRaises(ValueError):
                examples([r])
        with self.assertRaises(ValueError):
            examples([game(), game()])

    def test_no_leakage(self):
        with self.assertRaises(ValueError):
            fit({}, [game()], [game()], seed=1, device="cpu")
        with self.assertRaises(ValueError):
            contrast_batch([("other", features(True), features(True))], {"a"}, "cpu")

        with self.assertRaises(ValueError):
            fit(
                {},
                [game()],
                [game("b")],
                seed=2,
                device="cpu",
                tune_pairs=[("a", features(True), features(True))],
            )

    def test_win_ranking(self):
        logits = torch.tensor([[3.0, 0.0, 0.0, 0.0], [0.0, 3.0, 0.0, 0.0]])
        win, _ = losses(logits, torch.tensor([0, 2]))
        self.assertTrue((win < 0.2).all())
        scores = logits[None]
        w = torch.ones(1)
        self.assertLess(contrast_loss(scores, w), contrast_loss(scores.flip(1), w))

    def test_export_and_no_mutation(self):
        parent = {
            "pvp_head": dict(
                hidden=[dict(weights=[0.0] * 119, bias=1.0, output=[0.0] * 4)],
                output_bias=[0.0] * 4,
            )
        }
        value, info = fit(
            parent,
            [game()],
            [game("b")],
            seed=8,
            device="cpu",
            steps=4,
            tune_pairs=[("b", features(True), features(True))],
            pairs=[("a", features(True), features(True))],
        )
        self.assertEqual(info["selected"]["ranking"], 0.5)
        self.assertNotIn("pvp_objective_head", parent)
        self.assertTrue(value["pvp_objective_head"]["standalone"])
        self.assertEqual(info["selected"]["step"], 4)
