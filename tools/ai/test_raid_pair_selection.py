import json
import unittest
from unittest.mock import Mock

import numpy as np

if __package__:
    from .raid_pair_selection import gate, instability, select_cross
else:
    from raid_pair_selection import gate, instability, select_cross


def panel(prefix, gains=2):
    cards = [
        dict(split="tune", family=f"{prefix}-{k}", geometry=f"layout-{prefix}-{k}")
        for k in range(5)
    ]
    scores = np.zeros((5, 2, 2), dtype=int)
    scores[:gains, 0, 1] = 1
    return (
        dict(
            attacks=scores.tolist(),
            defences=scores[:, :, ::-1].tolist(),
            roster_id="ordered-models",
            games=35,
        ),
        cards,
    )


class PairSelectionTests(unittest.TestCase):
    def test_incomplete_third_arm_cannot_erase_another_candidates_win(self):
        x = np.zeros((5, 2, 3), dtype=int)
        x[:2, 0, 1] = 1
        x[0, 1, 2] = -1
        report = gate(x, True)
        self.assertEqual(report["index"], 1)
        self.assertEqual(report["pairs"], 10)
        self.assertEqual(report["metrics"][:2], gate(x[:, :, :2], True)["metrics"])
        self.assertEqual(report["metrics"][2]["complete"], 4)
        self.assertIn("more_unfinished", report["metrics"][2]["reasons"])
        self.assertEqual(json.loads(json.dumps(report)), report)

    def test_use_rates_on_different_subsets_and_report_matched_parent_totals(self):
        x = np.zeros((10, 2, 3), dtype=int)
        x[0, 0, 0] = x[1, 0, 2] = -1
        x[1, 1, :] = 1
        x[2:4, 0, 1:] = 1
        report = gate(x, True)
        self.assertEqual(report["ranking"], [2, 1])
        self.assertEqual(report["index"], 2)
        parent, first, second = report["metrics"]
        self.assertEqual([first["pairs"], second["pairs"]], [18, 16])
        self.assertEqual(first["parent_wins"], 1)
        self.assertEqual(parent["wins"], second["parent_wins"])
        self.assertEqual(parent["wins"], 0)
        self.assertEqual(parent["pairs"], 16)

    def test_preserve_vetoes_even_with_net_win_gain(self):
        x = np.asarray(panel("a")[0]["attacks"])
        x[2, 0] = [3, 0]
        self.assertIn("worse_stars", gate(x, True)["metrics"][1]["reasons"])
        self.assertIn("fewer_wins", gate(x, False)["metrics"][1]["reasons"])
        x[:] = 0
        x[0, 0] = [0, 3]
        x[1, 0] = [2, 1]
        self.assertIn("one_card_only", gate(x, True)["metrics"][1]["reasons"])
        x[2:, 0, 1] = -1
        self.assertIn("coverage", gate(x, True)["metrics"][1]["reasons"])
        x.fill(-1)
        self.assertEqual(gate(x, True)["index"], 0)
        x.fill(0)
        self.assertIn("tie", gate(x, False)["metrics"][1]["reasons"])
        self.assertEqual(gate(x[:, :, :1], False)["ranking"], [])

    def test_invalid_matrices(self):
        for bad in ([], [[[0]]], [[[-2], [1]]], [[[0], [4]]], [[[0.5], [1.0]]], [[["0"], [1]]]):
            with self.assertRaises(ValueError):
                gate(bad, True)
        with self.assertRaises(ValueError):
            gate(panel("a")[0]["attacks"], 1)

    def test_request_only_one_repeat_across_sides_and_none_when_stable(self):
        q, cases = panel("a")
        self.assertEqual(instability(q["attacks"], True), [0, 1])
        fetch = Mock(return_value=panel("b"))
        for choice in select_cross(q, cases, extra=fetch):
            self.assertEqual(choice["status"], "extended")
            self.assertEqual(choice["stability"]["combined"], [])
            self.assertEqual(choice["index"], 1)
            self.assertEqual(choice["attempted"], 10)
            self.assertEqual(choice["extra_games"], 35)
        fetch.assert_called_once_with()
        fetch.reset_mock()
        for choice in select_cross(*panel("a", 5), extra=fetch):
            self.assertEqual(choice["status"], "stable")
            self.assertEqual(choice["extra_games"], 0)
        fetch.assert_not_called()

    def test_incumbent_can_also_be_unstable_and_stable_side_keeps_first_panel(self):
        q, cases = panel("a")
        q["attacks"][2][0] = [3, 0]
        q["defences"] = panel("a", 5)[0]["defences"]
        other, cards = panel("b", 5)
        other["defences"] = other["attacks"]
        for c in cases + cards:
            c["position"] = {"id": c.pop("geometry")}
        a, d = select_cross(q, cases, geometry=lambda p: p["id"], extra=lambda: (other, cards))
        self.assertEqual((a["provisional"], a["index"]), (0, 1))
        self.assertEqual(a["stability"]["primary"], [2])
        self.assertEqual((d["status"], d["index"], d["attempted"]), ("stable", 1, 5))

    def test_unavailable_or_still_fragile_keeps_parent(self):
        for callback, reason in [
            (None, "unavailable"),
            (lambda: None, "unavailable"),
            (lambda: panel("b", 0), "unresolved"),
        ]:
            for result in select_cross(*panel("a"), extra=callback):
                self.assertEqual(result["status"], reason)
                self.assertEqual((result["provisional"], result["index"]), (1, 0))
                self.assertEqual(result["ranking"], [1])

    def test_guard_against_reuse_and_schedule_drift(self):
        invalid = [
            ("family", "a-1"),
            ("geometry", "layout-a-0"),
            ("family", "b-4"),
            ("split", "valid"),
            ("split", "train"),
            ("geometry", ""),
        ]
        for key, value in invalid:
            other, cards = panel("b")
            cards[0][key] = value
            with self.assertRaises(ValueError):
                select_cross(*panel("a"), extra=Mock(return_value=(other, cards)))
        for key, value in [
            ("attacks", np.zeros((5, 2, 3))),
            ("defences", np.zeros((4, 2, 2))),
            ("games", 36),
            ("roster_id", "reordered"),
        ]:
            other, cards = panel("b")
            other[key] = value
            with self.assertRaises(ValueError):
                select_cross(*panel("a"), extra=Mock(return_value=(other, cards)))
