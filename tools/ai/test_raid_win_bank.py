"""Verify joint demonstrations, replay provenance and preservation of old wins."""

import sys
import unittest
from copy import deepcopy
from pathlib import Path

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_win_bank as wins
from tools.ai.raid_flow.store import fingerprint


def example():
    parent = dict(
        format="warzone-raid-plan-policy-v1",
        output_bias=[0.0],
        hidden=[dict(weights=[1, -0.003] + [0] * 159, bias=1.0, output=[1.0])],
    )
    team = ["actor", "leaf", "policy", "value", fingerprint(parent)]
    goal = dict(stop="terminal", stars=0, digest="f" * 64)
    card = dict(family="hold", split="train")
    frame = dict(
        reply=1,
        played=0,
        stock=0,
        plan=dict(
            offers=[
                dict(action=0, logit=2, inputs=[1] + [0] * 160),
                dict(action=1, logit=1, inputs=[0] * 161),
            ]
        ),
    )
    return parent, team, card, goal, frame


class WinBankTests(unittest.TestCase):
    def setUp(self):
        self.parent, self.team, self.card, self.goal, self.frame = example()
        self.keep = wins.unassisted(self.card, self.team, self.goal, [self.frame])
        correction = dict(
            menu=[[0, 1] + [0] * 159, [0] * 161], chosen=0, stock=1, fix=True, reply=1
        )
        self.path = dict(
            self.keep,
            family="rescue",
            items=[correction, dict(self.keep["items"][0], reply=2), dict(correction, reply=4)],
        )

    def fit(self, examples, bank):
        return wins.fit(self.parent, self.team[2:], examples, bank, steps=32)

    def test_multiple_corrections_with_a_protected_win(self):
        original = deepcopy(self.parent)
        child, report = self.fit([self.path], [self.keep])
        self.assertNotEqual(child, original)
        self.assertEqual(self.parent, original)
        self.assertEqual(report["corrections"], 2)
        self.assertEqual(report["protected_decisions"], 1)
        self.assertEqual(report["errors"], 0)
        self.assertEqual(report["broken_paths"], 0)

    def test_conflicting_targets_do_not_return_a_partial_fit(self):
        opposite = dict(self.path["items"][0], chosen=1, fix=False)
        other = dict(self.path, family="other", items=[opposite])
        child, report = self.fit([self.path, other], [])
        self.assertEqual(child, self.parent)
        self.assertFalse(report["changed"])
        self.assertGreater(report["best_target_errors"], 0)

    def test_protected_conflict_is_counted_even_if_the_targets_fit(self):
        old = dict(self.path["items"][0], chosen=1, fix=False)
        hold = dict(self.keep, items=[old, dict(old, reply=3)])
        _, report = self.fit([self.path], [hold])
        self.assertEqual(report["broken_paths"], 1)
        self.assertEqual(report["errors"], 2)
        self.assertEqual(report["steps"], 32)

    def test_never_learn_from_unsettled_or_intervened_archive_games(self):
        for outcome in (
            dict(self.goal, stars=1),
            dict(self.goal, stars=False),
            dict(self.goal, stop="repetition", stars=None),
        ):
            with self.assertRaises(ValueError):
                wins.unassisted(self.card, self.team, outcome, [self.frame])
        for changes in (dict(played=1), dict(reply=2), dict(played=1, stock=1)):
            with self.assertRaises(ValueError):
                wins.unassisted(self.card, self.team, self.goal, [dict(self.frame, **changes)])
        for split in ("tune", "valid"):
            with self.assertRaises(ValueError):
                wins.unassisted(dict(self.card, split=split), self.team, self.goal, [self.frame])

    def test_reject_stale_wrong_split_and_repeated_examples(self):
        for changes in (
            dict(family="rescue"),
            dict(model=["policy", "new", self.team[-1]]),
            dict(split="valid"),
            dict(items=self.path["items"]),
            dict(items=[dict(self.keep["items"][0], chosen=1, stock=1)]),
            dict(items=[]),
        ):
            with self.assertRaises(ValueError):
                self.fit([self.path], [dict(self.keep, **changes)])
        self.parent["output_bias"][0] += 0.1
        with self.assertRaisesRegex(ValueError, "planner weights"):
            self.fit([self.path], [])
