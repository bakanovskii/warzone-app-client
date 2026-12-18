"""Offline checks for long-term replay selection and verified follow-up labels."""

import unittest
from collections import Counter

if __package__:
    from .raid_experience import difficulty, schedule, verified_targets
else:
    from raid_experience import difficulty, schedule, verified_targets


def family(step, i, **overrides):
    record = dict(family=f"{step}/{i}", step=step, visits=0, last=step, difficulty=0.1)
    return {**record, **overrides}


def plan(rows, **kwargs):
    opts = dict(step=4, size=22, seed=29)
    return schedule(rows, ["fresh"], {"holdout"}, **{**opts, **kwargs})


def game(p, stars):
    return dict(
        split="train",
        family="f",
        stop="terminal" if stars is not None else "turn_limit",
        payout=dict(stars=stars) if stars is not None else None,
        stars=stars,
        frames=[dict(stock=1, played=1, attack_prediction=p)],
    )


def comparison(f="a"):
    return dict(
        family=f,
        split="train",
        verified=True,
        better_stars=0,
        worse_stars=3,
        policy_better=[1] + [0] * 104,
        policy_worse=[0] * 105,
        value_better=[1] + [0] * 128 + [1] + [0] * 5,
        value_worse=[0] * 129 + [1] + [0] * 5,
    )


class ExperienceTests(unittest.TestCase):
    def setUp(self):
        self.rows = [family(k, j) for k in (1, 2, 3) for j in range(22)]

    def test_schedule(self):
        self.rows[0].update(difficulty=1.2)
        self.rows[25].update(difficulty=1.1)
        self.rows[2].update(visits=1, last=3, difficulty=1.25)
        selected = plan(self.rows)
        self.assertEqual(selected, plan(self.rows[::-1]))
        self.assertEqual(22, len({r["family"] for r in selected}))
        self.assertEqual(Counter(r["reason"] for r in selected), dict(hard=2, rare=2, recent=18))
        self.assertEqual({"1/0", "2/3"}, {r["family"] for r in selected if r["reason"] == "hard"})
        self.assertEqual({3}, {r["age"] for r in selected if r["reason"] == "rare"})
        self.assertTrue(all((r["age"] == 1) == (r["reason"] == "recent") for r in selected))

    def test_bootstrap(self):
        self.assertFalse(plan([], step=1))
        self.assertFalse(plan(self.rows, size=0))
        self.assertEqual(22, len(plan(self.rows[:22], step=2)))
        self.assertEqual(1, len(plan(self.rows, size=1)))
        self.assertEqual(3, len(plan(self.rows[:3], step=2, size=22)))

    def test_reject_heldout_missing_or_duplicate(self):
        for bad in [
            self.rows + [self.rows[1]],
            self.rows[22:],
            [*self.rows, family(1, 23, family="fresh")],
            [*self.rows, family(1, 23, family="holdout")],
            [*self.rows, family(1, 23, last=4)],
            [*self.rows, family(1, 23, visits=-1)],
            [*self.rows, family(1, 23, difficulty=float("nan"))],
        ]:
            with self.assertRaises(ValueError):
                plan(bad)

    def test_difficulty(self):
        perfect = game([1, 0, 0, 0], 0)
        error = game([1, 0, 0, 0], 3)
        timeout = game([1, 0, 0, 0], None)
        self.assertEqual(difficulty(perfect, error), 1.25)
        self.assertEqual(difficulty(perfect, timeout), 0.0)
        for bad in [
            dict(error, split="valid"),
            dict(error, family="x"),
            dict(timeout, payout={"stars": 0}),
            game([1, 1, 1, 1], 3),
            dict(error, frames=[dict(stock=0, played=1)]),
        ]:
            with self.assertRaises(ValueError):
                difficulty(perfect, bad)

    def test_keep_terminal_policy_and_group_by_objective(self):
        win = comparison()
        limited = dict(win, better_stars=1, value_better=None, value_worse=None)
        grouped, stats = verified_targets([win, limited], {"a"})
        self.assertEqual(
            {k: len(v) for k, v in grouped.items()},
            dict(value=1, value_stars=0, policy=1, policy_stars=1),
        )
        self.assertEqual(stats, dict(no_afterstate=1))
        self.assertFalse(any(verified_targets([], set())[0].values()))

    def test_skip_native_alias_only_in_affected_head(self):
        row = comparison()
        alias = [1 + 1e-10] + [0] * 104
        same = dict(row, policy_worse=alias, value_worse=row["value_better"])
        grouped, stats = verified_targets([same, dict(row, policy_worse=alias)], {"a"})
        self.assertEqual((len(grouped["value"]), len(grouped["policy"])), (1, 0))
        self.assertEqual(stats, dict(value_aliased=1, policy_aliased=2))

    def test_fail_closed_on_unverified_or_off_split_targets(self):
        row = comparison()
        for bad in [
            dict(verified=1),
            dict(verified=False),
            dict(split="tune"),
            dict(family="b"),
            dict(better_stars=-1),
            dict(worse_stars=0),
            dict(worse_stars=None),
            dict(policy_worse=[0] * 104),
            dict(value_better=None),
            dict(value_better=[0] * 135),
            dict(value_worse=[float("nan")] * 135),
            dict(policy_better=[1] * 105),
        ]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verified_targets([{**row, **bad}], {"a"})


if __name__ == "__main__":
    unittest.main()
