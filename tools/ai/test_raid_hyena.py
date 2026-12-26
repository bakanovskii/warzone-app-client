"""One free choice per paired intervention, trained only on settled TRAIN games."""

import unittest
from copy import deepcopy

from tools.ai.raid_flow import hyena


class HyenaTests(unittest.TestCase):
    def setUp(self):
        self.card = dict(split="train", family="one", position=dict(maneuver_after_shot=True))
        move = {"move": {"actor": 1, "cell": [10, 11]}}
        row = dict(
            actor=1,
            action=move,
            actions=["hold", move],
            selected=1,
            features=[[0.0] * hyena.WIDTH, [1.0] * hyena.WIDTH],
        )
        self.base = dict(stars=1, maneuvers=[deepcopy(row), row])
        self.trial = deepcopy(self.base)
        self.trial.update(stars=3)
        self.trial["maneuvers"][1].update(action="hold", selected=0)
        self.force = next(f for f in hyena.probes(self.card, self.base) if f["step"] == 1)

    def test_skip_is_legal_and_does_not_change_the_prefix(self):
        self.assertEqual(len(hyena.probes(self.card, self.base)), 2)
        row = hyena.example(self.card, self.base, self.force, self.trial)
        self.assertEqual(row["stars"], [1, 3])
        self.assertEqual(row["features"][1], [0.0] * hyena.WIDTH)
        self.trial["maneuvers"][0]["actor"] = 2
        with self.assertRaisesRegex(ValueError, "Divergent"):
            hyena.example(self.card, self.base, self.force, self.trial)

    def test_no_targets_on_old_rules_or_held_out_maps(self):
        for card in [
            dict(self.card, split="tune"),
            dict(self.card, split="valid"),
            dict(self.card, position={}),
        ]:
            with self.assertRaisesRegex(ValueError, "TRAIN"):
                hyena.probes(card, self.base)
            with self.assertRaisesRegex(ValueError, "TRAIN"):
                hyena.survivor_probes(card, self.base, [])
            with self.assertRaisesRegex(ValueError, "TRAIN"):
                hyena.example(card, self.base, self.force, self.trial)
        self.base["stars"] = None
        self.assertEqual(hyena.probes(self.card, self.base), [])

    def test_supplement_skips_kills_structures_and_repeated_choices(self):
        source = self.base["maneuvers"][0]
        self.base["maneuvers"] = [
            dict(source, unit=unit, survived=survived)
            for unit, survived in [(True, True), (True, True), (False, True), (True, False)]
        ]
        extra = hyena.survivor_probes(self.card, self.base, [self.force])
        self.assertEqual([(r["step"], r["action"]) for r in extra], [(0, "hold")])
        self.base["stars"] = None
        self.assertEqual(hyena.survivor_probes(self.card, self.base, []), [])

    def test_learning_excludes_ties_and_unfinished_trials(self):
        example = hyena.example(self.card, self.base, self.force, self.trial)
        rows = [dict(example, family=str(i)) for i in range(8)]
        with self.assertRaisesRegex(ValueError, "Too few"):
            hyena.fit(
                rows[:7] + [dict(example, stars=[1, None]), dict(example, stars=[1, 1])], "cpu"
            )
        with self.assertRaisesRegex(ValueError, "TRAIN"):
            hyena.fit(rows + [dict(example, split="valid")], "cpu")
        for model in hyena.fit(rows, "cpu").values():
            self.assertEqual(len(model["weights"]), hyena.WIDTH)
            self.assertEqual(model["weights"][0], 1)
            self.assertLess(sum(model["weights"]), 0)
