"""Whole-game policy-depth reports retain paired denominators and missing bounds."""

import unittest

if __package__:
    from .raid_depth_effect import compare
else:
    from raid_depth_effect import compare

CONTRASTS = [("deep", "short"), ("deep", "time"), ("deep", "base"), ("short", "base")]


def row(f, d, scores):
    games = {
        a: dict(stars=s, stop="repetition" if s is None else "terminal", plies=20 + j, digest=a)
        for j, (a, s) in enumerate(zip(["base", "short", "deep", "time"], scores, strict=True))
    }
    return dict(family=f, defence=d, army="shared", games=games)


class PolicyCompareTests(unittest.TestCase):
    def test_clusters_keep_both_opponents(self):
        rows = [row(f, "one", [1, 0, 1, 1]) for f in "abc"] + [
            row(f, "two", [1, 1, 0, 0]) for f in "abc"
        ]
        a = compare(rows, CONTRASTS, samples=384, primary=3)
        self.assertEqual(a, compare(reversed(rows), CONTRASTS, samples=384, primary=3))
        p, q, r, other = a["pairs"]
        self.assertEqual(p["wins"]["ci"], [0, 0])
        self.assertEqual(p["wins"]["improved"], 3)
        self.assertEqual(p["wins"]["lost"], 3)
        self.assertAlmostEqual(p["wins"]["coverage"], 1 - 0.05 / 3)
        self.assertEqual(q["plies"]["ci"], [-1, -1])
        self.assertEqual(r["wins"]["mean"], -0.5)
        self.assertEqual(other["wins"]["coverage"], 0.95)
        self.assertNotIn(
            "ci", compare(rows, CONTRASTS, cluster="army", samples=8)["pairs"][0]["wins"]
        )

    def test_stops_and_distinct_denominators(self):
        rows = [
            row("a", "one", [3, 0, 2, None]),
            row("b", "one", [0, None, None, 1]),
            row("c", "one", [2, 3, 3, 3]),
        ]
        p, q, r, _ = compare(rows, CONTRASTS, samples=32)["pairs"]
        self.assertEqual(p["n"], 2)
        self.assertEqual(q["n"], 1)
        self.assertEqual(r["n"], 2)
        self.assertEqual(p["stars"]["bounds"], [-1 / 3, 5 / 3])
        self.assertEqual(p["wins"]["bounds"], [0, 2 / 3])
        self.assertEqual(r["triples"]["mean"], 0)
        self.assertEqual(p["equal"], 1)
        self.assertEqual(p["plies"]["mean"], 1)
        self.assertEqual(q["stars"]["bounds"], [-2 / 3, 4 / 3])

    def test_bad_rows(self):
        a = row("x", "one", [1, 0, 2, 3])
        with self.assertRaises(ValueError):
            compare([a, a], CONTRASTS)
        a["games"]["base"]["digest"] = "short"
        with self.assertRaises(ValueError):
            compare([a], CONTRASTS)
        with self.assertRaises(ValueError):
            compare([a], CONTRASTS, primary=8)

    def test_unsettled_outcomes_are_never_wins(self):
        a = row("x", "one", [None] * 4)
        r = compare([a], CONTRASTS, samples=3)["pairs"][0]
        self.assertEqual(r["wins"]["bounds"], [-1, 1])
        self.assertNotIn("mean", r["wins"])
        self.assertEqual(r["plies"], {})
