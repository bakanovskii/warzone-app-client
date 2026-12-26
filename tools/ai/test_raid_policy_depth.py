"""Contract tests for the common command denominator and controlled target swap."""

import sys
import unittest
from importlib.util import find_spec
from pathlib import Path

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_policy_depth import align, batch


def root(budget, chosen=99, ply=0):
    # The two searches choose different commands and sample distinct zero sets.
    ids = list(range(49)) if budget == 32 else list(range(10, 59))
    return dict(
        ply=ply,
        legal=100,
        ids=ids,
        digest="a" * 64,
        chosen=chosen,
        visits=[budget] + [0] * 48,
        inputs=[[i * 0.001] * 116 for i in ids],
        inclusion=48 / 99,
        criticality=[0, 0],
        teacher_budget=budget,
        control_visits=32,
    )


def game():
    return dict(family="first", split="train", roots=[root(32)], teacher=[root(256)])


class PolicyDepthTests(unittest.TestCase):
    def test_common_normalizer_and_target_mass(self):
        menu = align(root(32), root(256))
        self.assertEqual(menu.ids, tuple(range(59)))
        self.assertEqual(menu.short[0], 32)
        self.assertEqual(menu.short[10], 0)
        self.assertEqual(menu.deep[10], 256)
        self.assertEqual(menu.deep[0], 0)
        self.assertEqual(menu.multiplicity[0], 1)
        self.assertEqual(menu.multiplicity[10], 1)
        self.assertEqual(menu.multiplicity[11], 98 / 57)
        self.assertAlmostEqual(sum(menu.multiplicity), 100)
        control = align(root(32))
        self.assertIsNone(control.deep)
        self.assertEqual(control.multiplicity[1], 99 / 48)

    def test_different_root_or_action_is_rejected(self):
        for field, val in [
            ("chosen", 1),
            ("digest", "b" * 64),
            ("ply", 2),
            ("legal", 110),
            ("criticality", [0, 1]),
            ("teacher_budget", 32),
            ("control_visits", 24),
            ("inclusion", 1.0),
        ]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                align(root(32), dict(root(256), **{field: val}))
        changed = root(256)
        changed["inputs"][1][3] = 0.1
        with self.assertRaisesRegex(ValueError, "features"):
            align(root(32), changed)

    @unittest.skipUnless(find_spec("torch") and find_spec("numpy"), "needs torch")
    def test_paired_loss_differs_only_by_visits(self):
        import torch

        a = game()
        b = dict(game(), family="second")
        b["roots"].append(root(32, ply=20))
        b["teacher"].append(root(256, ply=20))
        logp, y, w, n = batch([a, b], "cpu", paired=True)
        self.assertEqual(n, 3)
        net = torch.nn.Linear(116, 1, bias=False)
        torch.nn.init.zeros_(net.weight)
        p = logp(net)
        self.assertAlmostEqual(float(p[0].detach().exp()), 0.01, places=6)
        self.assertAlmostEqual(float(p[:59].detach().exp().sum()), 1, places=5)
        for k in ("short", "deep"):
            self.assertAlmostEqual(float(w @ y[k]), 1)
            self.assertAlmostEqual(float(w[:59] @ y[k][:59]), 0.5)
            self.assertAlmostEqual(float(w[-59:] @ y[k][-59:]), 0.25)
        self.assertFalse(torch.equal(y["short"], y["deep"]))
        self.assertEqual(float(y["deep"][10]), 1.0)
        self.assertEqual(float(y["short"][10]), 0.0)

    @unittest.skipUnless(find_spec("torch") and find_spec("numpy"), "needs torch")
    def test_split_and_alignment(self):
        a = game()
        for data in (
            [dict(a, split="valid")],
            [a, a],
            [dict(a, teacher=[])],
            [dict(a, roots=a["roots"] * 2)],
        ):
            with self.assertRaises(ValueError):
                batch(data, "cpu", paired=True)
