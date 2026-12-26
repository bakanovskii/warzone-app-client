import copy
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_spatial as net
    from . import train_raid_attack_spatial as train
else:
    import raid_attack_spatial as net
    import train_raid_attack_spatial as train


def fixture():
    b = dict(
        shape=[9, 12],
        terrain="0200" * 27,
        globals=[1, 0, 0, 0, 0.5, -1, 0.3, 0.7, 1],
        units=[
            [2, 6, 0.25, 0.25, 0.5, 1, 0.25, 0.75, 0.5, 0, 0, 0, 1, 0, 0, 0, 1],
            [5, 3, 0.25, 0.25, 0.4, 0.5, 0.5, 0.5, 0.5, 0, 0, 0, 0, 1, 0, 0, 1],
            [7, 5, 0.75, 0.75, 0.9, 1, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1, 1],
            [8, 6, 0.25, 0.25, 0, 0.5, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0],
        ],
        actions=[[3, 1, 2, 5, 3], [2, 1, 0, 2, 5], [3, 1, 3, 7, 5], [2, 1, 0, 2, 4]],
    )
    row = dict(family="base", index=0, input=b)
    a = dict(
        ids=[0, 1], visits=[24, 8], legal=4, chosen=0, stop="terminal", stars=2, defense="first"
    )
    return row, dict(
        family="base", index=0, games=[a, dict(a, defense="second", stop="turn_limit", stars=None)]
    )


class SpatialAttackTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(38)
        self.model = net.SpatialAttack().eval()
        self.row, self.r = fixture()
        self.b = self.row["input"]

    def test_masked_payout_and_all_gradients(self):
        sample = train.example(self.row, self.r)
        np.testing.assert_equal(sample[1], [0.75, 0.25, 0, 0])
        np.testing.assert_equal(sample[2], [0, 0, 1, 0])
        x, p, y = train.collate([sample], "cpu")
        out = self.model(x)
        train.objective(train.per_board(out, p, y), p, y).backward()
        for key in ("first", "second", "blocks.0.qkv", "blocks.1.qkv", "value.2", "policy.2"):
            grad = dict(self.model.named_parameters())[key + ".weight"].grad
            self.assertTrue(torch.isfinite(grad).all())
            self.assertGreater(float(grad.abs().sum()), 0, key)

    def test_no_outcome_leakage_or_false_losses(self):
        old = train.example(self.row, self.r)
        self.r["games"][0].update(stop="repetition", stars=None, visits=[7, 25])
        sample = train.example(self.row, self.r)
        self.assertFalse(sample[2].any())
        for key in sample[0]:
            np.testing.assert_equal(old[0][key], sample[0][key])
        x, p, y = train.collate([sample], "cpu")
        loss = train.objective(train.per_board(self.model(x), p, y), p, y)
        loss.backward()
        self.assertEqual(self.model.value[-1].weight.grad.abs().sum().item(), 0)

    def test_reject_invalid_bindings_and_commands(self):
        for patch in (dict(family="another"), dict(index=1)):
            with self.assertRaises(ValueError):
                train.example(self.row, dict(self.r, **patch))
        for patch in (
            dict(ids=[0, 0]),
            dict(legal=5),
            dict(visits=[21, 2]),
            dict(stars=4),
            dict(stop="turn_limit"),
        ):
            rec = copy.deepcopy(self.r)
            rec["games"][0].update(patch)
            with self.assertRaises(ValueError):
                train.example(self.row, rec)
        for action in (
            [3, 1, 4, 8, 6],
            [3, 1, 0, 0, 1],
            [2, 1, 0, 12, 2],
            [0, 1, 0, -1, -1],
            [4, 1, 3, 1.5, 2],
        ):
            with self.assertRaises(ValueError):
                net.encode(dict(self.b, actions=[action]))
        with self.assertRaises(ValueError):
            net.encode(dict(self.b, globals=[0] * 9))

    def test_order_and_value_independence(self):
        first, other, empty = net.recommend(
            self.model,
            [self.b, dict(self.b, actions=self.b["actions"][::-1]), dict(self.b, actions=[])],
        )
        np.testing.assert_allclose(first["priors"], other["priors"][::-1], atol=1e-6)
        np.testing.assert_allclose(first["stars"], empty["stars"], atol=1e-6)
        self.assertEqual(empty["priors"], [])
        self.assertEqual(
            net.recommend(self.model, [dict(self.b, actions=[], units=[])])[0]["priors"], []
        )
        self.assertAlmostEqual(sum(first["priors"]), 1, places=6)
        self.assertAlmostEqual(sum(first["stars"]), 1, places=6)

    def test_dead_entities_and_batch_padding(self):
        other = copy.deepcopy(self.b)
        other["units"][-1][6] = 999
        other["units"].append(other["units"][-1])
        big = dict(
            self.b,
            shape=[16, 20],
            terrain="0" * 320,
            actions=self.b["actions"] + [[1, 0, 0, -1, -1]],
        )
        single = net.recommend(self.model, [self.b])[0]
        together = net.recommend(self.model, [other, big])[0]
        for k in ("stars", "priors"):
            np.testing.assert_allclose(single[k], together[k], atol=1e-6)

    def test_unit_permutation(self):
        b = copy.deepcopy(self.b)
        b["units"][0], b["units"][1] = b["units"][1], b["units"][0]
        for row in b["actions"]:
            for i in [1, 2]:
                row[i] = {1: 2, 2: 1}.get(row[i], row[i])
        a, z = net.recommend(self.model, [self.b, b])
        for k in ("stars", "priors"):
            np.testing.assert_allclose(a[k], z[k], atol=1e-6)

    def test_geometry_and_terrain_reach_the_heads(self):
        b = copy.deepcopy(self.b)
        b["units"][0][0] += 1
        a, moved, water = net.recommend(self.model, [self.b, b, dict(self.b, terrain="2" * 108)])
        for k in ("stars", "priors"):
            self.assertFalse(np.allclose(a[k], moved[k]))
            self.assertFalse(np.allclose(a[k], water[k]))
        self.assertNotEqual(a["priors"][1], a["priors"][3])

    def test_tied_policy_and_missing_root(self):
        logits = torch.tensor([[3.0, 3.0, 1.0, -10.0]])
        p = torch.tensor([[0.8, 0.2, 0.0, 0.0]])
        y = torch.tensor([[1.0, 0.0, 0.0, 0.0]])
        r = train.per_board(dict(policy=logits, stars=logits), p, y)
        self.assertEqual(r["top1_tie_adjusted"].item(), 0.5)
        for g in self.r["games"]:
            g.update(ids=None, visits=None, legal=None, chosen=None)
        sample = train.example(self.row, self.r)
        x, p, y = train.collate([sample], "cpu")
        losses = train.per_board(self.model(x), p, y)
        train.objective(losses, p, y).backward()
        self.assertEqual(self.model.policy[-1].weight.grad.abs().sum().item(), 0)
        self.assertGreater(self.model.value[-1].weight.grad.abs().sum().item(), 0)

    def test_checkpoint_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "spatial.pt"
            torch.save(dict(schema=net.SCHEMA, model=self.model.state_dict()), path)
            self.assertEqual(
                net.recommend(self.model, [self.b]), net.recommend(net.load(path), [self.b])
            )
            torch.save(dict(schema="other"), path)
            with self.assertRaises(ValueError):
                net.load(path)
