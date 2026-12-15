import json
import math
import unittest
from copy import deepcopy

from raid_search_targets import extract


def sample(budget=24):
    inputs = [[float(v)] + [0.0] * 104 for v in range(3)]
    target = dict(
        budget=budget,
        inputs=inputs,
        visits=[budget - 1, 0, 1],
        stock_index=2,
        baseline_index=0,
        selected_index=0,
        source_indices=[0, 1, 2],
        legal=3,
    )
    return dict(
        stock="hold",
        played="hold",
        legal=3,
        policy_inputs=inputs[2],
        visits=0,
        search_target=target,
    )


def game(*frames):
    return dict(family="base", frames=list(frames))


class SearchTargetTests(unittest.TestCase):
    def test_exact_native_counts_after_prior_miss(self):
        from train_raid_full_policy import search_records

        games = [game(sample(b)) for b in (24, 96, 256, 512)]
        saved = deepcopy(games)
        roots, counts = extract(games)
        self.assertEqual(games, saved)
        self.assertEqual(counts["roots"], 4)
        self.assertEqual(counts["prior_unvisited"], 4)
        self.assertEqual(counts["teacher_unvisited"], 0)
        self.assertEqual(counts["teacher_stock_once"], 4)
        self.assertEqual(counts["teacher_stock_visits"], 4)
        self.assertEqual(counts["baseline_disagrees"], 4)
        self.assertEqual(counts["teacher_prefers_other"], 4)
        self.assertEqual(counts["visited_actions"], 8)
        self.assertEqual(counts["visits"], 888)
        self.assertEqual(counts["families"], 1)
        self.assertEqual(counts, json.loads(json.dumps(counts)))
        self.assertEqual(roots[0][2], [23, 0, 1])
        self.assertEqual(roots[0][3], 1.0)
        records, _ = search_records(roots)
        self.assertAlmostEqual(records[0][1][2], 1 / 24)

    def test_correct_inclusion_for_unvisited_actions_only(self):
        from train_raid_full_policy import search_records

        frame = sample()
        frame["legal"] = 700
        target = frame["search_target"]
        target["legal"] = 700
        target["inputs"].extend([[0.0] * 105] * 2)
        target["visits"].extend([0, 0])
        target["source_indices"] = [2, 18, 40, 59, 201]
        roots, _ = extract([game(frame)])
        self.assertEqual(roots[0][3], 3 / 698)
        records, _ = search_records(roots)
        self.assertEqual(records[0][2][0], 0.0)
        self.assertEqual(records[0][2][2], 0.0)
        self.assertAlmostEqual(records[0][2][1], math.log(698 / 3))
        target["source_indices"] = [2, 18, 40, 59, 59]
        with self.assertRaises(ValueError):
            extract([game(frame)])

    def test_agreement_ties_and_sparse_capture(self):
        frame = sample()
        del frame["visits"]
        frame["search_target"].update(baseline_index=2, visits=[12, 0, 12])
        single = sample()
        single["legal"] = 1
        single["search_target"].update(
            stock_index=0,
            baseline_index=0,
            visits=[24],
            inputs=[single["policy_inputs"]],
            source_indices=[0],
            legal=1,
        )
        roots, stats = extract([game({}, dict(legal=1), frame, single)])
        self.assertEqual(len(roots), 1)
        self.assertEqual(stats["unsampled"], 1)
        self.assertEqual(stats["single_action"], 2)
        self.assertEqual(stats["prior_known"], 0)
        self.assertEqual(stats["teacher_prefers_other"], 0)
        self.assertEqual(stats["baseline_disagrees"], 0)
        self.assertEqual(extract([])[0], [])

    def test_no_synthetic_counts_or_invalid_anchors(self):
        for bad in (
            dict(visits=[24, 0, 0]),
            dict(visits=[0, 0, 24]),
            dict(visits=[25, -2, 1]),
            dict(visits=[23, 0, True]),
            dict(visits=[23.0, 0, 1]),
            dict(budget=25),
            dict(budget=0),
            dict(budget=True),
            dict(stock_index=-1),
            dict(stock_index=0),
            dict(baseline_index=3),
            dict(baseline_index=False),
            dict(selected_index=1),
            dict(source_indices=[0, 2, 1]),
            dict(source_indices=[0, 1, 3]),
            dict(source_indices=[False, 1, 2]),
            dict(legal=4),
            dict(inputs=[[0.0] * 105] * 2),
        ):
            frame = sample()
            frame["search_target"].update(bad)
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                extract([game(frame)])
        for missing in (
            "stock_index",
            "baseline_index",
            "selected_index",
            "budget",
            "visits",
            "inputs",
            "source_indices",
            "legal",
        ):
            frame = sample()
            del frame["search_target"][missing]
            with self.assertRaises(ValueError):
                extract([game(frame)])

    def test_reject_legacy_or_short_samples(self):
        frame = sample()
        frame["legal"] = 700
        target = frame["search_target"]
        target["legal"] = 700
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            extract([game(frame)])
        del target["legal"], target["source_indices"]
        with self.assertRaisesRegex(ValueError, "sampled"):
            extract([game(frame)])

    def test_reject_wrong_input_side_or_forced_play(self):
        for val in (float("nan"), 1.0, "0"):
            frame = sample()
            frame["search_target"]["inputs"][0][-1] = val
            with self.assertRaises(ValueError):
                extract([game(frame)])
        for bad in (
            dict(played="move"),
            dict(visits=False),
            dict(visits=-1),
            dict(legal=1),
            dict(policy_inputs=[1.0] * 105),
        ):
            with self.assertRaises(ValueError):
                extract([game(sample() | bad)])
        with self.assertRaises(ValueError):
            extract([game(dict(played="move", stock="hold"), sample())])
        with self.assertRaises(ValueError):
            extract([game(sample()) | dict(split="tune")])
