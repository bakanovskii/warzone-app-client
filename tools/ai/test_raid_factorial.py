"""Tests for whole-game comparisons, censoring and family-level resampling."""

import unittest

if __package__:
    from . import raid_factorial as stats
else:
    import raid_factorial as stats


ARMS = ("aa", "ba", "ab", "bb")


def row(stars, family="first", defence="a", army="shared"):
    return dict(
        family=family,
        defence=defence,
        army=army,
        games={
            arm: dict(
                stars=s, digest=arm, plies=9 + j, stop="terminal" if s is not None else "repetition"
            )
            for j, (s, arm) in enumerate(zip(stars, ARMS, strict=True))
        },
    )


def compare(*rows, cluster="family"):
    return stats.compare(rows, ARMS, samples=512, cluster=cluster)


class RaidFactorialTests(unittest.TestCase):
    def test_contrasts(self):
        q = compare(row([0, 1, 0, 3]))["quartets"]
        self.assertEqual(q["totals"]["stars"], dict(aa=0, ba=1, ab=0, bb=3))
        effects = {k: v["mean"] for k, v in q["effects"]["stars"].items()}
        self.assertEqual(
            effects,
            dict(
                policy_only=1,
                value_only=0,
                policy_with_new_value=3,
                value_with_new_policy=2,
                policy=2,
                value=1,
                both=3,
                interaction=2,
            ),
        )
        self.assertEqual(q["effects"]["wins"]["policy"]["mean"], 1)
        self.assertEqual(q["effects"]["wins"]["value"]["mean"], 0)
        self.assertEqual(q["effects"]["triples"]["value"]["mean"], 0.5)

    def test_matching_unit_and_order(self):
        rows = [row([0, 0, 1, 1], f, "a") for f in "abc"] + [
            row([1, 1, 1, 0], f, "b") for f in "abc"
        ]
        result = compare(*rows)
        self.assertEqual(result, compare(*reversed(rows)))
        self.assertEqual(result["families"], 3)
        self.assertEqual(result["pair"]["wins"]["ci975"], [0, 0])
        self.assertEqual(result["quartets"]["effects"]["wins"]["both"]["ci"], [0, 0])
        self.assertEqual(compare(*rows, cluster="army")["clusters"], 1)
        self.assertNotIn("ci", compare(*rows, cluster="army")["pair"]["wins"])

    def test_censoring_and_quartets(self):
        base = row([3, 3, 1, 3])
        censored = row([0, None, 1, 2], "two")
        missing = row([2, 0, 0, None], "three")
        r = compare(base, censored, missing)
        self.assertEqual(r["pair"]["n"], 2)
        self.assertEqual(r["pair"]["wins"]["bounds"], [0, 1 / 3])
        self.assertEqual(r["pair"]["stars"]["bounds"], [0, 1])
        self.assertEqual(r["pair"]["wins"]["mean"], 0.5)
        self.assertEqual(r["pair"]["wins"]["improved"], 1)
        self.assertEqual(r["pair"]["equal"], 1)
        self.assertEqual(r["pair"]["equal_plies"], 3)
        self.assertEqual(r["quartets"]["n"], 1)
        self.assertEqual(r["quartets"]["effects"]["wins"]["both"]["mean"], 0)

    def test_unfinished_and_identical(self):
        battle = row([None, 1, 1, None])
        self.assertEqual(compare(battle)["pair"]["wins"]["bounds"], [-1, 1])
        battle["games"]["bb"] = battle["games"]["aa"].copy()
        report = compare(battle)
        self.assertEqual(report["pair"]["stars"]["bounds"], [-3, 3])
        self.assertNotIn("mean", report["pair"]["stars"])
        self.assertFalse(report["quartets"]["effects"]["stars"])
        battle["games"]["bb"]["plies"] += 1
        with self.assertRaises(ValueError):
            compare(battle)

    def test_validation(self):
        battle = row([0, 1, 2, 3])
        with self.assertRaises(ValueError):
            compare(battle, battle)
        with self.assertRaises(ValueError):
            compare(battle, row([0, 1, 2, 3], defence="b", army="other"), cluster="army")
        with self.assertRaises(ValueError):
            stats.compare([battle], ["aa"] * 4)
        with self.assertRaises(ValueError):
            compare(row([0, 4, 0, 1]))
        del battle["games"]["ab"]
        with self.assertRaises(KeyError):
            compare(battle)
