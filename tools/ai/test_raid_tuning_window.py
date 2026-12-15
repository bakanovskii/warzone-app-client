import unittest

from raid_tuning_window import defence_window


def cohort(i, n, value=None):
    families = [f"{i}/{j}" for j in range(29)]
    items = [(f, [1], [0]) for f in families]
    return (
        i,
        families,
        dict(
            policy=items[:n] * 2,
            value=items[: n if value is None else value],
            policy_stars=items,
            value_stars=items,
        ),
    )


class WindowTests(unittest.TestCase):
    def test_december_run(self):
        counts = [2, 4, 6, 2, 1, 3, 6, 3, 2, 7, 4, 6, 5, 4, 7, 1]
        rows = [cohort(i, n) for i, n in enumerate(counts)]
        for end in range(8, len(counts) + 1):
            pairs, info = defence_window(reversed(rows[:end]), excluded={"train", "test"})
            self.assertTrue(all(info["eligible"].values()))
            self.assertEqual(len(pairs["policy"]), 2 * info["families"]["policy"])
            self.assertEqual(info["families"]["value"], sum(counts[i] for i in info["rounds"]))

    def test_stop_before_old_data_and_enforce_both_limits(self):
        def rows():
            yield cohort(9, 29, 0)
            yield cohort(8, 24, 21)
            yield cohort(7, 25, 10)
            raise AssertionError("Read past target")

        _, info = defence_window(rows(), excluded=[])
        self.assertEqual(info["rounds"], [9, 8, 7])
        _, info = defence_window(rows(), excluded=[], max_rounds=1)
        self.assertEqual(info["eligible"], dict(policy=True, value=False))
        self.assertEqual(info["families"]["value_stars"], 29)

    def test_guard_reused_starts_and_foreign_contrasts(self):
        x = cohort(9, 5)
        for rows in ([x, (8, x[1], x[2])], [x, cohort(7, 1)], [(9, ["bad"], x[2])]):
            with self.assertRaises(ValueError):
                defence_window(rows, excluded=[])
        with self.assertRaises(ValueError):
            defence_window([x], excluded={"9/28"})
        with self.assertRaises(ValueError):
            defence_window([x], excluded=[], minimum=0)


class AttackWindowTests(unittest.TestCase):
    def test_extend_only_when_needed(self):
        from raid_tuning_window import attack_window

        rows = [(i, [f"{i}/{n}" for n in range(10)], 4) for i in range(7, 0, -1)]
        self.assertEqual(attack_window(rows, excluded=[])["rounds"], [7, 6, 5, 4, 3])
        self.assertEqual(len(attack_window(rows, excluded=[], minimum=12)["rounds"]), 4)
        self.assertFalse(attack_window(rows, excluded=[], max_rounds=4)["eligible"])
        with self.assertRaises(ValueError):
            attack_window(rows, excluded={"7/1"})
        with self.assertRaises(ValueError):
            attack_window([(3, ["one"], 2)], excluded=[])
