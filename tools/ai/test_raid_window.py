"""Checks for one intervention per sparse validation trajectory."""

import unittest
from unittest.mock import patch

import torch
from test_raid_league import outcome
from train_raid_history import pack
from train_raid_window import MARGINS, calibrate, calibrate_games, fit, predictions, prepare


def row(family="A", reply=4, style="first", split="valid", y=(2, 0)):
    return dict(
        family=family,
        style=style,
        split=split,
        reply=reply,
        history=[0.0] * 16,
        x=[[float(i)] * 135 for i in range(len(y))],
        terminal=[None] * len(y),
        targets=[None] * len(y),
        y=list(y),
    )


def valid(*rows):
    return prepare([row("train", split="train"), *rows])["valid"]


class RaidWindowTests(unittest.TestCase):
    def test_native_games_require_exact_panel_and_budget(self):
        config = dict(margin=0.1, max_changes=2, min_gap=3)
        ref = dict(family="valid", attack="parent", defence="mini", outcome=outcome(1))
        new = dict(ref, defence="candidate", history_window=config, outcome=outcome(0))

        def rank(rows):
            return calibrate_games(rows, ["valid"], ["parent"], {"candidate": config})

        for invalid in (
            [ref, new, new],
            [ref, dict(new, family="test")],
            [ref, dict(new, history_window=dict(config, max_changes=1))],
            [ref, dict(new, outcome=outcome(None))],
        ):
            with self.assertRaises(ValueError):
                rank(invalid)
        self.assertEqual(rank([ref, new])["selected"]["mean_improvement_win_bounds"], [1, 1])

    def test_multiple_replies_keep_training_family_weights(self):
        data = prepare(
            [
                row("t", 1, split="train"),
                row("t", 320, split="train"),
                row("u", split="train"),
                row(),
            ]
        )
        self.assertEqual(pack(data["train"], "cpu")[-1].tolist(), [0.5, 0.5, 1.0])

    def test_reject_overlap_duplicates_and_invalid_replies(self):
        for bad in (
            row(),
            row(reply=5, split="train"),
            row(reply=0),
            row(reply=True),
            row(reply=321),
            row(reply=2.0),
        ):
            with self.assertRaises(ValueError):
                valid(row(), bad)
        with self.assertRaises(ValueError):
            calibrate([(None, None, row(split="train"))], [[2.0, 0.0]])

    def test_unsettled_first_choice_consumes_the_intervention(self):
        rows = valid(row(reply=12), row(reply=5, y=(1, None)), row(reply=1))
        report = calibrate(rows, [[2.0, 0.0], [1.0, 0.8], [1.0, 1.0]])
        self.assertEqual([item["margin"] for item in report["grid"]], list(MARGINS))
        first = report["grid"][0]
        self.assertEqual(first["first_replies"], {5: 1})
        self.assertEqual((first["unknown"], first["paired"]), (1, 0))
        self.assertEqual((first["gain_lower"], first["gain_upper"]), (-2, 1))
        self.assertEqual(report["selected"]["first_replies"], {12: 1})
        self.assertEqual(report["margin"], 0.6)
        self.assertEqual(report["validation"]["unknown_actions"], 1)

    def test_exact_threshold_no_trigger_and_first_minimum_wins(self):
        report = calibrate(
            valid(row(reply=1), row(reply=6, y=(2, 1, 3))), [[1.0, 0.75], [2.0, 0.0, 0.0]]
        )
        at_threshold = report["grid"][2]
        self.assertEqual(at_threshold["margin"], 0.25)
        self.assertEqual(at_threshold["first_replies"], {6: 1})
        self.assertEqual(at_threshold["stars_saved"], 1)

    def test_family_balancing_and_no_rejecting_negative_results(self):
        rows = valid(row(y=(None, 2)), row(style="second", y=(1, 3)), row(family="B", y=(1, 2)))
        report = calibrate(rows, [[1.0, 0.8]] * 3)
        chosen = report["selected"]
        self.assertEqual(chosen["changes"], 3)
        self.assertEqual(chosen["unknown_base"], 1)
        self.assertAlmostEqual(chosen["gain_lower"], -1.5)
        self.assertAlmostEqual(chosen["gain_upper"], -0.75)
        self.assertEqual(report["margin"], 0.1)
        inactive = calibrate(rows, [[1.0, 1.0]] * 3)
        self.assertEqual(inactive["minimum_changes"], 0)
        self.assertEqual(inactive["selected"]["coverage"], 0)

    def test_exact_terminal_scores_and_ragged_alignment(self):
        rows = valid(dict(row(), terminal=[2, None]), row(reply=7, y=(1, 0, 2)))
        with patch("train_raid_window.history.predict", return_value=torch.arange(5)):
            self.assertEqual(predictions({}, rows), [[2, 1], [2, 3, 4]])

    def test_cpu_board_only_fit(self):
        self.addCleanup(torch.set_num_threads, torch.get_num_threads())
        torch.set_num_threads(1)
        data = prepare(
            [
                dict(
                    row(str(i), j, split="train" if i < 5 else "valid"), history=[float(i + j)] * 16
                )
                for i in range(10)
                for j in (2, 9)
            ]
        )
        with torch.random.fork_rng(devices=[]):
            report, rule = fit(data, "cpu")
        self.assertEqual(rule["format"], "warzone-history-value-v1")
        self.assertEqual(torch.count_nonzero(torch.tensor(rule["hidden"]["weights"])[:, 135:]), 0)
        self.assertEqual(report["validation"]["trajectories"], 5)
        self.assertEqual(report["selected"]["first_replies"], {2: 5})


if __name__ == "__main__":
    unittest.main()
