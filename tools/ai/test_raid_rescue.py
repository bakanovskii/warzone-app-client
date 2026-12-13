"""Checks for positive trajectory pooling across generations."""

import unittest

import torch
from train_raid_league_attack import FORMAT, WIDTH, fit
from train_raid_rescue import examples


def move(chosen=0, options=(0, 1)):
    return dict(chosen=chosen, inputs=[[float(i)] * WIDTH for i in options])


def row(family="A", defender="joint", source="g4", stars=2, honor=10, split="train", moves=None):
    return dict(
        family=family,
        defender=defender,
        split=split,
        source=source,
        attack_trajectories={"stress": [move()] if moves is None else moves},
        opponents={
            "stress": {
                defender: dict(termination="terminal", payout=dict(stars=stars, honor=honor))
            }
        },
    )


class RescueTests(unittest.TestCase):
    def setUp(self):
        self.valid = row("hold", stars=0, split="valid")

    def test_best_across_sources_and_replays_uses_stars_then_honor(self):
        new = [row(stars=1, honor=100), row(stars=2, honor=2, source="g2"), self.valid]
        train, _, stats = examples(
            new, [[row(stars=2, honor=4, moves=[move(1)])], [row(stars=2, honor=3)]]
        )
        self.assertEqual(len(train), 1)
        self.assertEqual(train[0][1], 1)
        self.assertEqual(stats["train"]["replay_improved_matchups"], 1)

    def test_deduplicate_reordered_inputs_preserving_distinct_choices_and_alternatives(self):
        new = row()
        new["attack_trajectories"]["mirror"] = [move(1, (1, 0))]
        new["opponents"]["mirror"] = new["opponents"]["stress"]
        train, _, stats = examples(
            [new, self.valid], [[row()], [row(moves=[move(1)])], [row(moves=[move(0, (0, 2))])]]
        )
        self.assertEqual(len(train), 3)
        self.assertEqual(stats["train"]["duplicates"], 2)
        self.assertTrue(all(w == 1 / 3 for _, _, w in train))

    def test_family_defender_trajectory_and_position_weights(self):
        train, _, stats = examples(
            [
                row(),
                row(source="other", moves=[move(1), move(1)]),
                row(defender="mini"),
                row("B"),
                self.valid,
            ]
        )
        self.assertEqual([w for _, _, w in train], [0.25, 0.125, 0.125, 0.5, 1.0])
        self.assertEqual(stats["train"]["used_family_defenders"], 3)

    def test_unique_family_only_collapses_matching_defender_demos_within_family(self):
        rows = [
            row(),
            row(source="g3"),
            row(source="g2", moves=[move(1), move(1)]),
            row(defender="mini", moves=[move(1, (1, 0))]),
            row("B"),
            self.valid,
        ]
        default, _, old = examples(rows)
        unique, _, new = examples(rows, unique_family=True)
        self.assertEqual([w for _, _, w in default], [0.25, 0.125, 0.125, 0.5, 1.0])
        self.assertEqual([w for _, _, w in unique], [0.5, 0.25, 0.25, 1.0])
        self.assertEqual(old["train"]["extra_duplicates"], 0)
        self.assertEqual(new["train"]["duplicates"], 1)
        self.assertEqual(new["train"]["extra_duplicates"], 1)
        self.assertEqual(new["train"]["trajectories"], 3)

    def test_unique_family_selects_best_per_defender_before_merging(self):
        rows = [
            row(stars=1),
            row(source="g1", stars=3, moves=[move(1)]),
            row(defender="mini", stars=1),
            self.valid,
        ]
        unique, _, stats = examples(rows, unique_family=True)
        self.assertEqual([(i, w) for _, i, w in unique], [(1, 0.5), (0, 0.5)])
        self.assertEqual(stats["train"]["extra_duplicates"], 0)

    def test_only_new_validation_retains_zeroes_and_all_sources(self):
        old = row("hold", split="valid", moves=[move(1)])
        train, valid, stats = examples(
            [row(), self.valid, row("hold", source="g2", split="valid", stars=0)], [[old]]
        )
        self.assertEqual(len(train), 1)
        self.assertEqual([(i, w) for _, i, w in valid], [(0, 0.5), (0, 0.5)])
        self.assertEqual(stats["train"]["replay_validation_skipped"], 1)
        with self.assertRaises(ValueError):
            examples([row()], [[old]])

    def test_rescues_dropped_zero_and_unpaid_families(self):
        unfinished = row("d")
        unfinished["opponents"]["stress"]["joint"].update(
            payout=None, termination="turn_limit", available_payout=dict(stars=3)
        )
        train, _, stats = examples(
            [row(stars=0), row("b"), row("c", stars=0), unfinished, self.valid],
            [[row(), row("b", stars=0)]],
        )
        self.assertEqual(len(train), 2)
        counts = stats["train"]
        self.assertEqual(counts["rescued_by_replay"], 1)
        self.assertEqual(counts["rescued_by_new"], 1)
        self.assertEqual(counts["coverage"], 0.5)
        self.assertEqual(counts["dropped_zero_families"], 1)
        self.assertEqual(counts["missing_families"], 1)
        with self.assertRaises(ValueError):
            examples([row(stars=0), unfinished, self.valid])

    def test_strict_split_and_file_duplicates_before_filter(self):
        with self.assertRaises(ValueError):
            examples([row(), self.valid], [[row("hold", stars=0)]])
        with self.assertRaises(ValueError):
            examples([row(), self.valid], [[row(split="valid")]])
        for bad in ([row(), row()], [row(stars=0), row()], [self.valid, self.valid]):
            with self.assertRaises(ValueError):
                examples([row("b"), self.valid, *bad])
            with self.assertRaises(ValueError):
                examples([row("b"), self.valid], [bad])

    def test_cpu_compatible_with_legacy_source_free_rows(self):
        legacy = row()
        del legacy["source"]
        train, valid, _ = examples([self.valid], [[legacy]])
        parent = dict(
            format=FORMAT,
            training_battles=75,
            hidden=[dict(weights=[0.01] * WIDTH, bias=0.1, output=0.2)],
        )
        self.addCleanup(torch.set_num_threads, torch.get_num_threads())
        torch.set_num_threads(1)
        with torch.random.fork_rng(devices=[]):
            model, report = fit(parent, train, valid, "cpu", 121230, epochs=1)
        self.assertEqual(model["format"], FORMAT)
        self.assertEqual(report["selected"]["positions"], 1)


if __name__ == "__main__":
    unittest.main()
