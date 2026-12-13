"""Checks for late attack targets, cross-generation pooling and frozen Finish weights."""

import copy
import unittest

import torch
import train_raid_league_attack as league
from train_raid_late import FINISH, MODES, STARS, decision, examples, fit


def step(ply=24, current=1, label=0, finish=True, marker=1):
    x = [[0.0] * league.WIDTH for _ in range(3)]
    for v in x:
        v[STARS] = current / 3
    x[0][0] = marker
    x[1][1] = marker
    x[2][FINISH] = float(finish)
    return dict(ply=ply, chosen=label, inputs=x)


def row(family="A", split="train", stars=2, honor=7, moves=None, defender="mini"):
    return dict(
        family=family,
        split=split,
        defender=defender,
        opponents={
            "test": {defender: dict(termination="terminal", payout=dict(stars=stars, honor=honor))}
        },
        attack_trajectories={"test": [step()] if moves is None else moves},
    )


def parent():
    return dict(
        format=league.FORMAT,
        training_battles=75,
        hidden=[dict(weights=[0.000123456789] * league.WIDTH, bias=0.1, output=0.2)],
    )


class LateTests(unittest.TestCase):
    def setUp(self):
        self.valid = row("hold", "valid")

    def test_late_and_star_filters(self):
        self.assertIsNone(decision(step(22), 3, "late"))
        self.assertIsNotNone(decision(step(24, current=0), 3, "late"))
        self.assertIsNone(decision(step(22), 3, "star"))
        self.assertIsNone(decision(step(24, current=0), 3, "star"))
        self.assertIsNone(decision(step(current=1), 1, "star"))
        self.assertIsNotNone(decision(step(current=1), 2, "star"))
        self.assertIsNotNone(decision(step(current=2, label=2), 2, "star"))
        self.assertIsNone(decision(step(current=2, label=2), 1, "star"))

    def test_finish_targets_only_observed_continuation_against_finish(self):
        x, label = decision(step(ply=8, label=1), 2, "finish")
        self.assertEqual(x.shape, (2, league.WIDTH))
        self.assertEqual(x[0, 1], 1)
        self.assertEqual(x[:, FINISH].tolist(), [0, 1])
        self.assertEqual(label, 0)
        self.assertEqual(decision(step(), 0, "finish")[1], 1)
        self.assertIsNone(decision(step(), 1, "finish"))
        self.assertIsNone(decision(step(label=2), 2, "finish"))
        self.assertIsNone(decision(step(finish=False), 2, "finish"))

    def test_zero_allowed_only_for_finish_and_missing_skipped(self):
        missing = row("B")
        missing["opponents"]["test"]["mini"].update(
            payout=None, termination="turn_limit", available_payout=dict(stars=3)
        )
        rows = [row(stars=0), missing, self.valid]
        for mode in MODES:
            train, _, stats = examples(rows, mode)
            self.assertEqual(len(train), int(mode == "finish"))
            self.assertEqual(stats["train"]["official"], 1)

    def test_best_per_family_across_files_with_tied_unique_choices(self):
        original = row()
        swapped = copy.deepcopy(original)
        move = swapped["attack_trajectories"]["test"][0]
        move["inputs"].reverse()
        move["chosen"] = 2
        train, _, stats = examples(
            [
                original,
                swapped,
                row(stars=1, honor=15, moves=[step(marker=3)]),
                row(stars=2, honor=6, moves=[step(marker=4)]),
                row(defender="other", moves=[step(marker=5)]),
                row("B"),
                self.valid,
            ],
            "late",
        )
        self.assertEqual([x[0, 0].item() for x, _, _ in train], [1, 5, 1])
        self.assertEqual([w for _, _, w in train], [0.5, 0.5, 1.0])
        self.assertEqual(stats["train"]["duplicates"], 1)

    def test_finish_keeps_negative_and_positive_examples_in_one_family(self):
        train, _, stats = examples([row(), row(stars=0), self.valid], "finish")
        self.assertEqual([(label, w) for _, label, w in train], [(0, 0.5), (1, 0.5)])
        self.assertEqual(stats["train"]["finish"], 1)

    def test_leakage_and_bad_inputs(self):
        with self.assertRaises(ValueError):
            examples([row("hold", stars=0), self.valid], "late")
        with self.assertRaises(ValueError):
            examples([row(stars=True), self.valid], "late")
        bad = step()
        bad["inputs"][1][STARS] = 0.0
        for invalid in [bad, step(label=-1), step(current=4)]:
            with self.assertRaises(ValueError):
                decision(invalid, 3, "finish")

    def test_cpu_export_and_exact_freeze_of_other_parameters(self):
        self.addCleanup(torch.set_num_threads, torch.get_num_threads())
        torch.set_num_threads(1)
        for mode in MODES:
            train, valid, _ = examples([row(), self.valid], mode)
            source = parent()
            with torch.random.fork_rng(devices=[]):
                model, report = fit(source, train, valid, mode, "cpu", epochs=2)
            self.assertEqual(
                report["selected"]["loss"], min(item["loss"] for item in report["history"])
            )
            self.assertEqual(model["format"], league.FORMAT)
            self.assertNotEqual(model, source)
            if mode == "finish":
                self.assertLess(
                    model["hidden"][0]["weights"][FINISH], source["hidden"][0]["weights"][FINISH]
                )
                model["hidden"][0]["weights"][FINISH] = source["hidden"][0]["weights"][FINISH]
                self.assertEqual(source, model)
                self.assertEqual(source, parent())


if __name__ == "__main__":
    unittest.main()
