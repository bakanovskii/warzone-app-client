"""Selection must use only one observed board per family."""

import unittest
from copy import deepcopy

import torch
from train_raid_schedule import Schedule, fit, prepare


def result(stars):
    return dict(
        payout=None if stars is None else dict(stars=stars),
        termination="turn_limit" if stars is None else "terminal",
    )


def sample(family="t", split="train", stars=(1, 0, 2)):
    return dict(
        family=family,
        split=split,
        features={"a": 1.0, "b": 2.0},
        outcomes={k: result(v) for k, v in zip(("base", "x", "y"), stars, strict=True)},
    )


class ScheduleTest(unittest.TestCase):
    def setUp(self):
        self.rows = [sample(), sample("v", "valid")]

    def test_defender_reward(self):
        _, names, groups, _ = prepare(self.rows, "base", 4.0)
        self.assertEqual(names, ["x", "y"])
        self.assertEqual(groups["train"][0][1], [5.0, -1.0])

    def test_missing_settlements(self):
        data = self.rows + [sample("m", stars=(0, None, 1)), sample("skip", stars=(None, 0, 1))]
        _, _, groups, skipped = prepare(data, "base", 4.0)
        self.assertEqual(groups["train"][-1][1:], ([0.0, -5.0], [False, True]))
        self.assertEqual(skipped, {"train": 1})

    def test_duplicates_and_nonofficial_outcomes(self):
        invalid = sample("z")
        invalid["outcomes"]["base"]["settled_at_stop"] = True
        sparse = sample("s")
        del sparse["outcomes"]["y"]
        for bad in (sample(), sample("t", "valid"), sample("x", "test"), invalid, sparse):
            with self.assertRaises(ValueError):
                prepare([*self.rows, bad], "base", 4.0)

    def test_labels_do_not_enter_selector(self):
        with torch.random.fork_rng(devices=[]):
            model, report = fit(self.rows, "base", "cpu", members=5, steps=4)
        self.assertEqual(report["samples"]["valid"]["comparisons"], 2)
        row = deepcopy(self.rows[1])
        ref = Schedule(model).scores(row)
        del row["outcomes"]
        self.assertEqual(ref, Schedule(model).scores(row))
        model["weights"][-1] = [[[-100.0, -100.0]]] * 5
        self.assertEqual(Schedule(model).choose(row), "base")
        row["features"] = {"a": 2.0}
        with self.assertRaises(ValueError):
            Schedule(model).choose(row)


if __name__ == "__main__":
    unittest.main()
