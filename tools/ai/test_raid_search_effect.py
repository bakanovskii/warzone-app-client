"""Regression cases for matched search comparisons."""

import unittest

if __package__:
    from . import raid_search_effect as effect
else:
    import raid_search_effect as effect


def game(action, stars, plies=5):
    return dict(
        action=action,
        stars=stars,
        plies=plies,
        stop="terminal" if stars is not None else "turn_limit",
        digest=str(action),
    )


def row(f, guard, a, b):
    return dict(family=f, attack=468, defence=guard, games=dict(a=a, b=b))


class EffectTests(unittest.TestCase):
    def test_grouping_by_family_and_missing(self):
        rows = [
            row("x", "one", game(3, 3), game(5, 0)),
            row("x", "two", game(0, 0), game(2, 3)),
            row("y", "one", game(0, 2, 6), game(3, 2, 11)),
            row("y", "two", game(0, None), game(0, None)),
            row("z", "two", game(3, None), game(1, 2)),
        ]
        s = effect.compare(rows, "a", "b", samples=512)
        self.assertEqual((s["total"], s["n"], s["changed"], s["families"]), (5, 3, 4, 2))
        self.assertEqual(s["bounds"], [-2, 1])
        self.assertEqual(s["equal_plies"], -5)
        for k in ["wins", "stars", "triples"]:
            self.assertEqual(s[k]["ci"], [0, 0])
            self.assertEqual((s[k]["improved"], s[k]["lost"]), (1, 1))
        self.assertEqual(s, effect.compare(rows[::-1], "a", "b", samples=512))

    def test_invalid_or_empty(self):
        r = row("x", "d", game(0, 1), game(1, 2))
        for rows in [
            [r, r],
            [row("x", "d", game(1, 2), game(1, 3))],
            [row("x", "d", game(1, 4), game(2, 3))],
        ]:
            with self.assertRaises(ValueError):
                effect.compare(rows, "a", "b")
        self.assertEqual(effect.compare([], "a", "b")["n"], 0)
        self.assertNotIn(
            "wins", effect.compare([row("f", "x", game(1, None), game(2, None))], "a", "b")
        )

    def test_changes(self):
        self.assertEqual(effect.difference([3, 5, 7, 1, 1], [3, 6, 7, 1, 1]), "shooter")
        self.assertEqual(effect.difference([3, 5, 7, 1, 1], [3, 5, 6, 2, 1]), "target")
        self.assertEqual(effect.difference([4, 5, 7, 1, 1], [4, 5, 7, 1, 2]), "charge_cell")

    def test_fixed_ranking_resamples_both_defences_as_one(self):
        rows = [
            row("x", "one", game(2, 3), game(5, 0)),
            row("x", "two", game(2, 0), game(5, 2)),
            row("y", "one", game(1, 0), game(3, 1)),
            row("y", "two", game(1, 0), game(3, 0)),
            row("z", "one", game(8, 2), game(9, None)),
        ]
        scores = {"x": 1.0, "y": 0.0, "z": -1.0}
        s = effect.rank_pairs(rows, "a", "b", scores, samples=512)
        self.assertEqual((s["n"], s["families"], s["ties"], s["missing"]), (3, 2, 1, 1))
        self.assertEqual((s["correct"], s["wrong"], s["neutral"]), (1, 1, 1))
        self.assertEqual(s["ci"], [0.5, 0.5])
        self.assertEqual((s["control_accuracy"], s["decision_accuracy"]), (2 / 3, 2 / 3))
        self.assertEqual(s["decision_gain_ci"], [0.0, 0.0])
        self.assertEqual(s, effect.rank_pairs(rows[::-1], "a", "b", scores, samples=512))
        self.assertNotIn("accuracy", effect.rank_pairs(rows[-2:], "a", "b", scores))

    def test_preference_cannot_change_orders_across_continuations(self):
        a = row("x", "one", game(1, 1), game(2, 3))
        b = row("x", "two", game(1, 2), game(3, 0))
        c = row("x", "one", game(1, 1), game(1, 1))
        for rows, value in [([a, b], 1), ([a, a], 1), ([a], float("nan")), ([c], 0)]:
            with self.assertRaises(ValueError):
                effect.rank_pairs(rows, "a", "b", {"x": value})
        self.assertEqual(effect.rank_pairs([a], "a", "b", {"x": -2})["accuracy"], 1)
        changed = effect.rank_pairs([a], "a", "b", {"x": 1})
        self.assertEqual(changed["decision_gain_ci"], [-1.0, -1.0])
        self.assertEqual(changed["decision_gain"], -1)
