"""Check the replay projection and the conditional focus probe on native menus."""

import gzip
import json
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_dense as dense
    from . import raid_attack_focus as focus
    from . import raid_attack_human as human
    from .test_raid_attack_spatial import fixture
else:
    import raid_attack_dense as dense
    import raid_attack_focus as focus
    import raid_attack_human as human
    from test_raid_attack_spatial import fixture


class DenseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(86)
        b = self.board = fixture()[0]["input"]
        b["units"].append([3, 5, *b["units"][0][2:]])
        b["actions"].extend([[3, 5, 2, 5, 3], [4, 5, 3, 6, 5], [4, 5, 3, 7, 4], [2, 5, 0, 3, 4]])
        self.start = dict(
            kind="start",
            raid=7,
            bot=False,
            old=True,
            shape=b["shape"],
            terrain=b["terrain"],
            units=b["units"],
        )
        self.fire = dict(
            raid=7,
            step=0,
            kind="fire",
            globals=b["globals"],
            units=[],
            terrain=[],
            moves=[[1, [[62, 1], [50, 1]]], [5, [[51, 1]]]],
            shots=[[1, 2], [1, 3], [5, 2]],
            charges=[[5, 3]],
            label=["fire", 0, 3, -1, -1],
            prev=None,
            economic=False,
        )
        self.move = dict(
            self.fire, kind="move", label=["move", 1, 0, 2, 4], prev=self.fire["label"], step=2
        )
        self.split = {"7": dict(split="fit", family="a", old=True, bot=False)}

    def replay(self, *lines):
        with tempfile.TemporaryDirectory() as root:
            data = Path(root) / "stream.gz"
            with gzip.open(data, "wt") as f:
                for line in lines:
                    print(json.dumps(line), file=f)
            return list(dense.samples(data, self.split))

    def test_native_parity_and_free_order(self):
        free = dict(kind="free_move", step=1, actor=5, x=3, y=4)
        records = self.replay(self.start, self.fire, free, self.move)
        self.assertEqual(len(records), 2)
        self.assertEqual(records[0][2]["free"], ())
        self.assertEqual(records[1][2]["free"], (free,))
        self.assertEqual(records[1][2]["previous"], tuple(self.fire["label"]))
        for (x, y, _), kind, target, chosen in zip(
            records, ("fire", "move"), (3, 0), (None, 3), strict=True
        ):
            expected, label = human.example(
                dict(input=self.board, kind=kind, target=target, chosen=chosen)
            )
            self.assertEqual(y, label)
            self.assertEqual(set(x), set(expected))
            for k, v in x.items():
                np.testing.assert_array_equal(v, expected[k])

    def test_snapshot_deltas_reset_and_prefix(self):
        unit = list(self.board["units"][1])
        unit[4] = 0.125
        moved = dict(self.move, units=[[2, unit]], terrain=[[0, 1]], prev=None)
        a, b = self.replay(self.start, self.fire, dict(kind="paid_skip", step=1), moved)
        self.assertIsNone(b[2]["previous"])
        self.assertIsNone(a[2]["previous"])
        self.assertNotEqual(float(a[0]["units"][1, 4]), 0.125)
        self.assertEqual(float(b[0]["units"][1, 4]), 0.125)
        self.assertNotEqual(a[0]["grid"][0, 0], b[0]["grid"][0, 0])
        self.split["7"]["split"] = "exclude"
        self.assertEqual(self.replay(self.start, self.fire), [])

    def test_reject_bad_stream(self):
        for stream in (
            [self.fire],
            [self.start, self.move],
            [self.start, self.fire, self.fire],
            [self.start, dict(self.fire, raid=9)],
            [self.start, dict(self.fire, moves=[[1, [[99, 2]]]])],
            [self.start, dict(self.fire, shots=[[4, 2]])],
            [self.start, dict(self.fire, label=["fire", 0, 5, -1, -1])],
            [self.start, self.fire, dict(self.move, label=["move", 1, 0, 6, 8])],
            [self.start, self.fire, dict(self.move, terrain=[[-1, 0]])],
            [self.start, dict(self.fire, shots=[], charges=[])],
            [self.start, self.start],
        ):
            with self.assertRaises(ValueError):
                self.replay(*stream)

    def test_focus_conditional_on_prior_only(self):
        a, b = self.replay(
            self.start,
            self.fire,
            dict(self.fire, step=1, prev=self.fire["label"], label=["fire", 0, 2, -1, -1]),
        )
        frozen = human.HumanAttack().eval()
        with self.assertRaises(ValueError):
            focus.extract(frozen, [a[0]], [2])
        frozen.requires_grad_(False)
        for previous in [0, 1, 6]:
            with self.assertRaises(ValueError):
                focus.extract(frozen, [a[0]], [previous])
        features, scores, others = focus.extract(frozen, [a[0], b[0]], [2, 2])
        torch.testing.assert_close(features[0], features[1])
        self.assertFalse(features.requires_grad)
        self.assertEqual(features.shape, (2, focus.WIDTH))
        self.assertEqual(int(others.sum()), 2)
        self.assertTrue(others[:, 2].all())
        self.assertFalse(others[:, 1].any())
        self.assertTrue(torch.isfinite(scores).all())
        probe = focus.classifier()
        probe(features).sum().backward()
        self.assertGreater(float(probe[0].weight.grad.abs().sum()), 0)
        self.assertTrue(all(p.grad is None for p in frozen.parameters()))

    def test_balance(self):
        base = torch.tensor([1.0, 2.0, 0.15, 1.0])
        switch = torch.tensor([True, False, False, False])
        natural = focus.weights(base, switch, balanced=False)
        weighted = focus.weights(base, switch, balanced=True)
        torch.testing.assert_close(natural, base / base.mean())
        torch.testing.assert_close(weighted[switch].sum(), weighted[~switch].sum())
        torch.testing.assert_close(weighted.mean(), torch.tensor(1.0))
        with self.assertRaises(ValueError):
            focus.weights(base, switch & False, balanced=True)
        with self.assertRaises(ValueError):
            focus.weights(base * 0, switch, balanced=False)


if __name__ == "__main__":
    unittest.main()
