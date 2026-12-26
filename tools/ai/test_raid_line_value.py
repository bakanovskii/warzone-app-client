import unittest
from unittest.mock import patch

import numpy as np
import torch
from train_raid_line_value import (
    _honor_improves,
    _improves,
    contrast_batch,
    contrast_loss,
    examples,
    fit,
    honor_margin,
    losses,
)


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

    def test_terminal_before_first_reply_has_no_value_positions(self):
        early = [dict(game(f, length=0), sampled_replies=[], plies=i) for i, f in enumerate("bc")]
        (_, _, weights), ids, stats = examples([game(), *early])
        self.assertEqual(ids, {"a", "b", "c"})
        self.assertEqual((stats["games"], stats["used"], stats["families"]), (3, 1, 1))
        np.testing.assert_allclose(weights, [0.5, 0.5])
        with self.assertRaisesRegex(ValueError, "No settled training positions"):
            examples(early)

    def test_empty_reply_sample_requires_no_frames_and_zero_or_one_ply(self):
        empty = dict(game("b", length=0), sampled_replies=[])
        for invalid in (
            empty,
            *(dict(empty, plies=i) for i in (-1, 2, False, 1.0)),
            dict(empty, plies=1, frames=game()["frames"]),
            dict(empty, plies=0, sampled_replies=[1]),
        ):
            with self.subTest(game=invalid), self.assertRaisesRegex(ValueError, "reply sample"):
                examples([game(), invalid])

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


def honor_pair(family):
    first, second = features(True), features(True)
    first[0] = 1.0
    first[125:129] = second[125:129] = [-1.0, 0.3, 0.7, 1.0]
    return family, first, second


class HonorValueTests(unittest.TestCase):
    def test_branch_outcomes_use_only_distinguishable_single_move_pairs(self):
        from tools.ai.raid_flow.learner import branch_loss, branch_targets, contrasts
        from tools.ai.test_raid_experience import comparison

        row = comparison()
        for field in ("value_better", "value_worse"):
            row[field][125:129] = [-1.0, 0.0, 0.5, 1.0]
        signals = [
            dict(row, value_better=row["value_worse"]),
            dict(row, value_better=None, value_worse=None),
            row,
            dict(row, better_stars=1, worse_stars=2),
        ]
        pairs, _ = contrasts(signals, {"a"}, "cpu")
        targets = branch_targets(signals, pairs, "cpu")
        for key, label, gap in (("value", [0, 3], 2.0), ("value_stars", [1, 2], 0.5)):
            self.assertEqual(targets[key][0].tolist(), [label])
            self.assertEqual(targets[key][1].tolist(), [gap])
            correct = torch.eye(4)[label].reshape(1, 2, 4) * 20
            x = pairs[key][0]
            self.assertLess(branch_loss(correct, x, targets[key]).item(), 1e-5)
            self.assertGreater(branch_loss(correct.flip(1), x, targets[key]).item(), 1.0)
        with self.assertRaisesRegex(ValueError, "follow-up"):
            branch_targets([dict(row, via_followup=True)], pairs, "cpu")
        pairs["value"][0][0, 1, 125] = 0.0
        with self.assertRaisesRegex(ValueError, "payout tables"):
            branch_targets(signals, pairs, "cpu")

    def setUp(self):
        self.parent = dict(
            pvp_head=dict(
                hidden=[dict(weights=[1.0] + [0.0] * 118, bias=1.0, output=[0.0] * 4)],
                output_bias=[0.0] * 4,
            )
        )
        self.opts = dict(
            honor=True,
            seed=3,
            device="cpu",
            steps=8,
            pairs=[honor_pair("a")],
            hold_pairs=[honor_pair("a")],
            star_pairs=[honor_pair("a")],
            tune_pairs=[honor_pair("b")],
            tune_hold_pairs=[honor_pair("b")],
            tune_star_pairs=[honor_pair("b")],
            propose=True,
        )

    def train(self, **args):
        return fit(self.parent, [game()], [game("b")], **dict(self.opts, **args))

    def test_payout_and_immediate_exit(self):
        # Higher P(0) for the first defence, yet worse expected payout.
        x = torch.tensor([honor_pair("a")[1:]])
        p = torch.tensor([[[0.4, 0.0, 0.0, 0.6], [0.3, 0.7, 0.0, 0.0]]])
        self.assertAlmostEqual(float(honor_margin(p.log(), x)), -0.29, places=6)
        x[:, :, 119] = 1 / 3
        x[:, :, 130] = 1
        self.assertEqual(float(honor_margin(p.log(), x)), 0.0)
        x[:, :, 130] = 0
        self.assertAlmostEqual(float(honor_margin(p.log(), x)), -0.29, places=6)

    def test_hold_balanced_against_rescue_and_family_weighted(self):
        f, a, b = honor_pair("b")
        _, info = self.train(tune_hold_pairs=[(f, b, a)] * 4)
        after = info["history"][-1]
        self.assertEqual(after["rescue_ranking"], 1.0)
        self.assertEqual(after["hold_ranking"], 0.0)
        self.assertEqual(after["ranking"], 0.5)
        self.assertEqual(info["tune"]["hold_contrast_families"], 1)
        self.assertEqual(info["selected"]["step"], 0)

    def test_native_export_after_training(self):
        value, info = self.train()
        self.assertNotIn("pvp_objective_head", self.parent)
        self.assertTrue(value["pvp_objective_head"]["standalone"])
        self.assertEqual(info["selected"]["step"], 8)
        self.assertEqual(info["history"][0]["ranking"], 0.5)
        self.assertEqual(info["selected"]["ranking"], 1.0)
        self.assertEqual(info["selected"]["star_ranking"], 1.0)
        self.assertLess(info["selected"]["brier"], info["history"][0]["brier"])
        self.assertEqual(info["train"]["contrasts"], 2)
        self.assertEqual(info["train"]["contrast_families"], 1)

    def test_rank_and_forecast_guards(self):
        baseline = dict(win=0.4, stars=0.55, brier=0.25, ranking=0.5, star_ranking=0.6)
        better = dict(baseline, ranking=0.6)
        self.assertTrue(_honor_improves(better, baseline, baseline))
        self.assertTrue(_honor_improves(dict(baseline, star_ranking=0.7), baseline, baseline))
        for key in ("win", "stars", "brier"):
            self.assertFalse(_honor_improves(dict(better, **{key: 1.0}), baseline, baseline))
        self.assertFalse(_honor_improves(dict(better, star_ranking=0.59), baseline, baseline))
        with patch("train_raid_line_value._honor_improves", return_value=False):
            value, info = self.train()
            self.assertIs(value, self.parent)
            self.assertNotIn("provisional", info)

    def test_missing_tuning_or_train_coverage_keeps_parent(self):
        for args in (
            dict(tune_star_pairs=[]),
            dict(tune_pairs=[], tune_hold_pairs=[]),
            dict(pairs=[], hold_pairs=[]),
        ):
            value, info = self.train(**args)
            self.assertIs(value, self.parent)
            self.assertIn("skipped", info)
            self.assertEqual(info["history"][0]["step"], 0)
            self.assertEqual(info["selected"]["step"], 0)

    def test_bad_pair_or_leak_rejected(self):
        f, a, b = honor_pair("a")
        for args in (
            dict(tune_hold_pairs=[honor_pair("a")]),
            dict(honor=False),
            dict(pairs=[(f, a, a)]),
        ):
            with self.assertRaises(ValueError):
                self.train(**args)
        for i, v in ((119, 0.5), (126, 0.9), (130, 2)):
            row = b.copy()
            row[i] = v
            with self.assertRaises(ValueError):
                self.train(star_pairs=[(f, a, row)])
