"""Regression cases for matched continuations, ordering and portable weights."""

import copy
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_landing_pairs as pairs
    from . import raid_landing_select as select
    from . import train_raid_landing_pairs as train
    from .test_raid_attack_deploy import opened
else:
    import raid_landing_pairs as pairs
    import raid_landing_select as select
    import train_raid_landing_pairs as train
    from test_raid_attack_deploy import opened


def continuation(guard, *scores):
    return dict(
        guard=guard,
        budget=32,
        games={
            name: dict(stars=s, stop="terminal" if s is not None else "turn_limit")
            for name, s in zip(("a", "b", "c")[: len(scores)], scores, strict=True)
        },
    )


class PairTests(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(8)
        torch.set_num_threads(1)

    def test_draws_and_incomplete_continuations(self):
        rows = [continuation(1, 1, 1), continuation(2, 0, 3), continuation(3, None, 3)]
        [(a, b, y, n)] = pairs.comparisons(rows, ["a", "b"])
        self.assertEqual((a, b, n), ("a", "b", 2))
        np.testing.assert_array_equal(y, [0.5, 0, 0, 0.5, 0, 0, 0])
        self.assertEqual(list(pairs.comparisons(rows[-1:], ["a", "b"])), [])
        with self.assertRaises(ValueError):
            list(pairs.comparisons(rows + rows, ["a", "b"]))
        for wrong in (True, 4, -1, 1.5):
            with self.assertRaises(ValueError):
                list(pairs.comparisons([continuation(1, wrong, 1)], ["a", "b"]))

    def test_only_played_roots_and_disjoint_families(self):
        group = dict(index=1, family="one", series=[continuation(1, 2, 1)])
        group["series"][0]["games"]["forced"] = dict(stars=0, stop="terminal")
        roots = [
            dict(family="one", index=1, name=name, input=opened()) for name in ["a", "b", "unused"]
        ]
        [(f, boards, labels)] = train.samples(roots, [group], set())
        self.assertEqual((f, sorted(boards), len(labels)), ("one", ["a", "b"], 1))
        for xs, ys, excluded in [
            (roots, [group], {"one"}),
            (roots, [group, group], set()),
            (roots + roots, [group], set()),
            (roots[:1], [group], set()),
        ]:
            with self.assertRaises(ValueError):
                list(train.samples(xs, ys, excluded))

    def test_families_have_equal_weight(self):
        rows = []
        for n in (2, 3):
            boards = {k: opened() for k in "abc"[:n]}
            labels = list(pairs.comparisons([continuation("guard", 0, 1, 3)], list(boards)))
            rows.append((str(n), boards, labels))
        data = train.materialize(rows, pairs.value.LandingValue("combined").eval())
        self.assertAlmostEqual(float(data["w"][0]), 0.5)
        self.assertAlmostEqual(float(data["w"][1:].sum()), 0.5)
        self.assertEqual(data["matched"], 4)
        with self.assertRaises(ValueError):
            train.materialize(rows + rows, pairs.value.LandingValue("combined").eval())

    def test_distribution_symmetry_and_order(self):
        a, b = torch.randn(2, 12, pairs.WIDTH)
        for variant in pairs.VARIANTS:
            m = pairs.PairRanker(variant)
            m.normalize_from(a)
            q = m(a, b).softmax(-1)
            torch.testing.assert_close(m(b, a).softmax(-1), q.flip(-1))
            torch.testing.assert_close(m(a, a), m(a, a).flip(-1))
            self.assertTrue(
                torch.equal(
                    (q @ torch.arange(-3, 4, dtype=q.dtype)).sign(),
                    (m.utility(a) - m.utility(b)).sign(),
                )
            )
            other = a.clone()
            other[:, -pairs.TACTICAL :] += 1
            if variant != "tactical":
                torch.testing.assert_close(m.utility(a), m.utility(other))

    def test_selection_rejects_mixed_rosters_and_resolves_ties(self):
        a = opened()
        parent = pairs.value.LandingValue("combined").eval()
        model = pairs.PairRanker("tactical").eval()
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "parent.pt"
            g = Path(tmp) / "pair.pt"
            torch.save(
                dict(schema=pairs.value.SCHEMA, variant="combined", model=parent.state_dict()), f
            )
            train.save(g, model, train.sha(f))
            loaded = select.load([(f, g)])
        index, scores = select.choose(loaded, [a, copy.deepcopy(a)])
        self.assertEqual(index, 0)
        self.assertAlmostEqual(*scores)
        other = copy.deepcopy(a)
        other["units"][0][4] += 0.125
        with self.assertRaises(ValueError):
            select.choose(loaded, [a, other])
        with self.assertRaises(ValueError):
            select.choose(loaded, [])
        with self.assertRaises(ValueError):
            select.choose([(parent, model.train())], [a])

    def test_frozen_parent_and_checkpoint(self):
        a = opened()
        b = copy.deepcopy(a)
        b["actions"] = []
        m = pairs.value.LandingValue("combined").eval()
        x = pairs.features(m, [a, b])
        self.assertFalse(x.requires_grad)
        self.assertTrue(x.isfinite().all())
        row = (
            "key",
            dict(a=a, b=b),
            list(pairs.comparisons([continuation("guard", 3, 1)], ["a", "b"])),
        )
        d = train.materialize([row], m)
        model, curve = train.fit(d, "tactical", 123, 4)
        self.assertLess(curve[-1], curve[0])
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "model.pt"
            train.save(f, model, "parent")
            with self.assertRaises(ValueError):
                pairs.load(f, "other")
            restored = pairs.load(f, "parent")
            torch.testing.assert_close(model.utility(x), restored.utility(x))
        self.assertTrue(all(param.grad is None for param in m.parameters()))
