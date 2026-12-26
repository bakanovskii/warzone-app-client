import json
import unittest
from unittest.mock import Mock

import numpy as np

if __package__:
    from .raid_pair_selection import confirm_fixed, gate, instability, select_cross
else:
    from raid_pair_selection import confirm_fixed, gate, instability, select_cross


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

    def test_request_only_one_repeat_across_sides_and_none_for_stable_holds(self):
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
            self.assertEqual(choice["index"], 1)
            self.assertEqual(choice["attempted"], 10)
        fetch.assert_called_once_with()
        fetch.reset_mock()
        for choice in select_cross(*panel("a", 0), extra=fetch):
            self.assertEqual(choice["status"], "stable")
            self.assertEqual(choice["extra_games"], 0)
        fetch.assert_not_called()

    def test_repeat_for_unstable_incumbent_cannot_nominate_after_seeing_it(self):
        q, cases = panel("a")
        for k in ("attacks", "defences"):
            q[k][2][0] = [3, 0] if k == "attacks" else [0, 3]
        fetch = Mock(return_value=panel("b", 5))
        for choice in select_cross(q, cases, extra=fetch):
            self.assertEqual((choice["provisional"], choice["index"]), (0, 0))
            self.assertEqual(choice["stability"]["primary"], [2])
            self.assertEqual(choice["attempted"], 10)
        fetch.assert_called_once_with()

    def test_stable_side_also_uses_second_panel(self):
        q, cases = panel("a")
        q["defences"] = panel("a", 5)[0]["defences"]
        other, cards = panel("b", 5)
        other["defences"] = other["attacks"]
        for c in cases + cards:
            c["position"] = {"id": c.pop("geometry")}
        a, d = select_cross(q, cases, geometry=lambda p: p["id"], extra=lambda: (other, cards))
        self.assertEqual((a["provisional"], a["index"]), (1, 1))
        self.assertEqual(a["stability"]["primary"], [0, 1])
        self.assertEqual((d["status"], d["index"], d["attempted"]), ("unresolved", 0, 10))
        self.assertEqual(d["stability"]["primary"], [])
        self.assertIn("repeat_fewer_wins", d["reasons"])

    def test_large_primary_gain_cannot_hide_negative_repeat(self):
        first, cases = panel("a", 5)
        other, cards = panel("b", 0)
        other["attacks"][0][0] = [1, 0]
        other["defences"][0][0] = [1, 2]
        combined = np.concatenate([first["attacks"], other["attacks"]])
        self.assertEqual(gate(combined, True)["index"], 1)
        self.assertEqual(instability(combined, True), [])
        a, d = select_cross(first, cases, extra=(other, cards), fixed=True)
        self.assertEqual([a["index"], d["index"]], [0, 0])
        self.assertIn("repeat_fewer_wins", a["reasons"])
        self.assertNotIn("repeat_fewer_wins", d["reasons"])
        self.assertIn("repeat_worse_stars", d["reasons"])
        self.assertEqual(a["metrics"][1]["delta_wins"], 4)
        self.assertEqual(json.loads(json.dumps(a)), a)

    def test_fixed_requires_repeat_wins_even_with_better_stars(self):
        first, cases = panel("a", 5)
        other, cards = panel("b", 5)
        for row in other["attacks"]:
            row[0] = [1, 3]
        a, d = select_cross(first, cases, extra=(other, cards), fixed=True)
        self.assertEqual((a["index"], d["index"]), (0, 1))
        self.assertIn("blocks_unstable_wins", a["reasons"])
        self.assertTrue(d["stability"]["blocks"]["eligible"])
        self.assertEqual(a["stability"]["blocks"]["groups"]["repeat"]["stars"], 10)

    def test_fixed_uses_unfinished_bounds_with_equal_missing_counts(self):
        first, cases = panel("a", 5)
        other, cards = panel("b", 2)
        other["attacks"][4] = [[-1, -1], [-1, -1]]
        a, d = select_cross(first, cases, extra=(other, cards), fixed=True)
        block = a["stability"]["blocks"]["groups"]["repeat"]
        self.assertEqual((block["wins"], block["lower_wins"]), (2, 0))
        self.assertEqual((a["index"], d["index"]), (0, 1))
        self.assertIn("blocks_unstable_stars", a["reasons"])

    def test_pooled_ranking_cannot_replace_the_nominee(self):
        first, cases = panel("a", 5)
        other, cards = panel("b", 2)
        first["attacks"] = np.concatenate(
            (first["attacks"], np.array(panel("a", 4)[0]["attacks"])[:, :, 1:]), axis=2
        )
        other["attacks"] = np.concatenate(
            (other["attacks"], np.array(panel("b", 5)[0]["attacks"])[:, :, 1:]), axis=2
        )
        a, d = select_cross(first, cases, extra=(other, cards))
        self.assertEqual((a["provisional"], a["ranking"][0], a["index"]), (1, 2, 0))
        self.assertIn("changed_winner", a["reasons"])
        self.assertEqual(d["index"], 1)
        with self.assertRaises(ValueError):
            select_cross(first, cases, extra=(other, cards), fixed=True)

    def test_fixed_always_checks_both_panels_and_precomputed_data_is_consumed(self):
        fetch = Mock(return_value=panel("b", 0))
        for d in select_cross(*panel("a", 0), extra=fetch, fixed=True):
            self.assertEqual((d["attempted"], d["index"]), (10, 0))
        fetch.assert_called_once_with()
        for d in select_cross(*panel("a", 0), extra=panel("b", 0)):
            self.assertEqual((d["attempted"], d["index"]), (10, 0))
        for d in select_cross(*panel("a", 5)):
            self.assertEqual((d["status"], d["index"]), ("unavailable", 0))
            self.assertEqual(d["reasons"], ["missing_repeat"])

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


def validation_block(prefix, n=100):
    cards = [
        dict(split="valid", family=f"{prefix}-{k}", geometry=f"layout-{prefix}-{k}")
        for k in range(n)
    ]
    y = np.tile([[0, 2], [0, 3]], (n, 1, 1))
    return dict(
        attacks=y.tolist(), defences=y[:, :, ::-1].tolist(), roster_id="frozen", games=n * 8
    ), cards


class FixedConfirmationTests(unittest.TestCase):
    def test_one_decision_per_side_on_the_entire_panel(self):
        blocks = [validation_block("a"), validation_block("b")]
        a, d = confirm_fixed(blocks, roster_id="frozen", expected_blocks=2)
        for side in a, d:
            self.assertTrue(side["promote"])
            self.assertEqual(side["index"], 1)
            self.assertEqual(side["test"]["attempted"], 200)
            self.assertEqual(side["pairs"], 400)
            self.assertEqual(side["wins"], [0, 400])
            self.assertEqual(side["rescued"], 400)
            self.assertEqual(side["lost"], 0)
            self.assertEqual(side["by_opponent"], [[0, 200], [0, 200]])
            self.assertEqual(json.loads(json.dumps(side)), side)
        self.assertEqual(a["stars"], [0, 1000])
        self.assertEqual(d["stars"], [1000, 0])
        self.assertEqual(d["three"], [200, 0])

    def test_unsettled_outcomes_and_independent_vetoes(self):
        blocks = [validation_block("a"), validation_block("b")]
        blocks[0][0]["defences"][0][0][1] = -1
        a, d = confirm_fixed(blocks, roster_id="frozen", expected_blocks=2)
        self.assertTrue(a["promote"])
        self.assertFalse(d["promote"])
        self.assertEqual(d["test"]["complete"], 199)
        self.assertEqual(d["pairs"], 398)
        self.assertEqual(d["unsettled"], [[0, 1], [0, 0]])
        self.assertEqual(d["wins"], [0, 398])

    def test_validation_requires_exactly_one_challenger_and_a_frozen_complete_schedule(self):
        first = validation_block("a")
        for count in (True, 0, 1, 3):
            with self.assertRaises(ValueError):
                confirm_fixed(
                    [first, validation_block("b")], roster_id="frozen", expected_blocks=count
                )
        with self.assertRaises(ValueError):
            confirm_fixed([first], roster_id="changed", expected_blocks=1)
        with self.assertRaises(ValueError):
            confirm_fixed([first, first], roster_id="frozen", expected_blocks=2)
        for key, bad in (
            ("roster_id", "modified"),
            ("games", 900),
            ("attacks", np.zeros((100, 2, 3))),
            ("defences", np.zeros((100, 2, 1))),
            ("split", "tune"),
            ("geometry", "layout-a-0"),
        ):
            other, cards = validation_block("b")
            if key in cards[0]:
                cards[0][key] = bad
            else:
                other[key] = bad
            with self.subTest(key=key), self.assertRaises(ValueError):
                confirm_fixed([first, (other, cards)], roster_id="frozen", expected_blocks=2)
