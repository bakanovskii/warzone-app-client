"""Checks for bounded previews and matched regression with missing continuations."""

import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_landing_plan as plan
    from . import raid_landing_preview as preview
    from . import train_raid_landing_plan as train
    from .test_raid_attack_deploy import opened
    from .train_raid_landing_pairs import sha
else:
    import raid_landing_plan as plan
    import raid_landing_preview as preview
    import train_raid_landing_plan as train
    from test_raid_attack_deploy import opened
    from train_raid_landing_pairs import sha


def frames():
    boards = [opened() for _ in range(3)]
    for i, b in enumerate(boards):
        b["globals"][1] = i / 80
        b["energy"] = i
    return boards


class PlanTests(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(29)
        torch.set_num_threads(1)
        self.parent = plan.pairs.value.LandingValue("combined").eval()

    def test_matched_incomplete_and_reversed_results(self):
        outcomes = [dict(a=3, b=1), dict(a=0, b=2), dict(a=None, b=0), dict(a=1, b=1)]
        a, b, y, n = next(train.labels(["a", "b"], outcomes))
        self.assertEqual((a, b, n), ("a", "b", 3))
        np.testing.assert_allclose(y, [0, -1 / 3])
        self.assertEqual(list(train.labels(["a", "b"], [outcomes[2]])), [])
        for bad in [dict(a=True, b=1), dict(a=-1, b=3), dict(a=1)]:
            with self.assertRaises(ValueError):
                list(train.labels(["a", "b"], [bad]))

    def test_features_and_ablation_do_not_leak_reply_or_charge(self):
        a, b = frames(), frames()
        b[2]["units"].append([0.0] * 17)
        b[2]["globals"][3] = 0.5
        (x,) = plan.features([self.parent], [a, b])
        self.assertEqual(x.shape, (2, plan.WIDTH))
        torch.testing.assert_close(
            x[:, : plan.pairs.WIDTH], plan.pairs.features(self.parent, [a[0], b[0]])
        )
        self.assertFalse(torch.equal(x[0], x[1]))
        start = plan.PlanRanker("start")
        torch.testing.assert_close(start(x[0]), start(x[1]))
        y = x.clone()
        y[:, plan.SIZES["replies"] :] += 2
        for variant in ["start", "replies"]:
            m = plan.PlanRanker(variant)
            torch.testing.assert_close(m(x), m(y))
        m = plan.PlanRanker("mobile")
        self.assertFalse(torch.equal(m(x), m(y)))
        for bad in [a[:2], a[::-1], [a[0], a[2], a[1]]]:
            with self.assertRaises(ValueError):
                plan.features([self.parent], [bad])

    def test_disjoint_families_and_equal_weight(self):
        a = dict(family="x", inputs=dict(a=frames(), b=frames()), outcomes=[dict(a=0, b=1)])
        b = dict(
            family="y",
            inputs=dict(a=frames(), b=frames(), c=frames()),
            outcomes=[dict(a=3, b=1, c=2)],
        )
        data = train.materialize([a, b], [self.parent], set(), chunk=2)
        torch.testing.assert_close(data["w"], torch.tensor([0.5, 1 / 6, 1 / 6, 1 / 6]))
        for rows, excluded in [([a, a], set()), ([b], {"y"}), ([], set())]:
            with self.assertRaises(ValueError):
                train.materialize(rows, [self.parent], excluded)
        m, _ = train.fit(data, 0, "mobile", 12, steps=2)
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "parent.pt"
            g = Path(tmp) / "model.pt"
            torch.save(
                dict(
                    schema=plan.pairs.value.SCHEMA,
                    variant="combined",
                    model=self.parent.state_dict(),
                ),
                f,
            )
            train.save(g, m, sha(f))
            with self.assertRaises(ValueError):
                plan.load(g, "wrong")
            models = preview.load([(f, g)])
            self.assertEqual(preview.choose(models, [frames(), frames()])[0], 0)
            self.assertEqual(preview.choose(models, [frames(), frames()[:1]]), (0, None))
            wrong = frames()
            wrong[0]["units"][0][4] += 1
            with self.assertRaises(ValueError):
                preview.choose(models, [frames(), wrong])
