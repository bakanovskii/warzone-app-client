import copy
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_spatial as net
    from . import train_raid_attack_motion as train
    from .test_raid_attack_spatial import fixture
else:
    import raid_attack_spatial as net
    import train_raid_attack_motion as train
    from test_raid_attack_spatial import fixture


class MotionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(9)
        self.model = net.SpatialAttack(hierarchical=True)
        self.b = fixture()[0]["input"]
        self.row = dict(
            ply=2, input=self.b, visits=[15, 17, 0, 0], chosen=1, move_fire=[1], origin_fire=[0]
        )
        self.game = dict(plies=7, rows=[dict(self.row, ply=0), self.row], stop="terminal", stars=1)

    def test_orders_sum_and_have_finite_gradients(self):
        only = dict(self.b, actions=[[1, 0, 0, -1, -1]])
        x = net.batch([net.encode(b, tactical=True) for b in (self.b, only)])
        out = self.model(x)
        p = out["policy"].exp()
        sums = torch.zeros(2, 5).scatter_add_(1, x["command"][:, :, 0], p)
        torch.testing.assert_close(sums, out["order"].softmax(1))
        torch.testing.assert_close(p.sum(1), torch.ones(2))
        torch.testing.assert_close(p[1], torch.tensor([1.0, 0.0, 0.0, 0.0]))
        (-out["policy"][0, 0] + out["fire"][0, 1]).backward()
        for name, param in self.model.named_parameters():
            if not name.startswith("value."):
                self.assertTrue(torch.isfinite(param.grad).all(), name)
        self.assertGreater(self.model.policy.order[-1].weight.grad.abs().sum().item(), 0)

    def test_no_move_count_bias(self):
        b = copy.deepcopy(self.b)
        b["units"].append(b["units"][0])
        b["actions"] = [[2, 1, 0, 2, 5], [2, 5, 0, 2, 5]]
        more = dict(b, actions=b["actions"] + [b["actions"][0]] * 8)
        first, second = net.recommend(self.model, [b, more])
        self.assertAlmostEqual(first["priors"][1], 0.5, places=6)
        self.assertAlmostEqual(second["priors"][1], 0.5, places=6)
        self.assertAlmostEqual(sum(second["priors"]), 1, places=6)

    def test_empty_menu_and_order_independence(self):
        a, b, c = net.recommend(
            self.model,
            [self.b, dict(self.b, actions=self.b["actions"][::-1]), dict(self.b, actions=[])],
        )
        np.testing.assert_allclose(a["priors"], b["priors"][::-1], atol=1e-6)
        np.testing.assert_allclose(a["stars"], c["stars"], atol=1e-6)
        self.assertEqual(c["priors"], [])
        self.assertEqual(
            net.recommend(self.model, [dict(self.b, actions=[], units=[])])[0]["priors"], []
        )

    def test_features_use_shooter_origin_and_footprint(self):
        z = net.encode(self.b, tactical=True)["tactical"]
        np.testing.assert_array_equal(z[0, :7], z[0, 7:14])
        self.assertEqual(z[0, 16], 0)
        self.assertGreater(z[1, 16], 0)
        # At x=2, the closest edge of the HQ is 4 cells away. At x=3 the gap is 3.
        b = copy.deepcopy(self.b)
        b["units"][0][7] = 3 / 8
        b["units"][1][16] = 0
        b["actions"] = [[2, 1, 0, 3, 6]]
        z = net.encode(b, tactical=True)["tactical"][0]
        self.assertAlmostEqual(z[0], 4 / 24)
        self.assertEqual(z[2], 0)
        self.assertEqual(z[9], 1)

    def test_sampling_no_leakage_and_unsettled_outcomes(self):
        rows = [dict(self.row, ply=i * 2) for i in range(18)]
        rows[0]["input"] = None
        game = dict(self.game, plies=36, rows=rows, stop="turn_limit", stars=None)
        samples = list(train.midgame(game))
        self.assertEqual(len(samples), 12)
        self.assertFalse(samples[0][2].any())
        before = samples[0][0]
        self.row.update(move_fire=[3], origin_fire=[], chosen=3)
        after = next(train.midgame(self.game))[0]
        self.assertFalse(np.array_equal(before["fire_label"], after["fire_label"]))
        batch = net.batch([before, after])
        self.assertNotIn("fire_label", batch)
        self.assertNotIn("chosen", batch)
        self.assertNotIn("can_fire", batch)
        for column in batch.values():
            torch.testing.assert_close(column[0], column[1])

    def test_fire_loss_excludes_openings_and_nonmoves(self):
        samples = list(train.midgame(self.game))
        samples.append(train.base.example(*fixture()))
        logits = torch.zeros(2, 4, requires_grad=True)
        loss = train.fire_loss(logits, samples)
        loss.backward()
        torch.testing.assert_close(logits.grad, torch.tensor([[0, -0.25, 0, 0.25], [0, 0, 0, 0]]))

    def test_reject_invalid_bindings(self):
        for patch in (
            dict(move_fire=[2]),
            dict(move_fire=[-1]),
            dict(move_fire=[1, 1]),
            dict(origin_fire=[4]),
            dict(ply=0),
            dict(ply=1),
            dict(visits=[32]),
            dict(chosen=4),
            dict(visits=[31, 0, 0, 0]),
        ):
            game = dict(self.game, rows=[self.game["rows"][0], dict(self.row, **patch)])
            with self.assertRaises(ValueError):
                list(train.midgame(game))
        with self.assertRaises(ValueError):
            list(train.midgame(dict(self.game, stop="repetition")))

    def test_target_identity_does_not_replace_exact_command(self):
        b = copy.deepcopy(self.b)
        b["units"].append(b["units"][0])
        b["actions"].extend([[3, 5, 2, 5, 3], [2, 5, 0, 2, 5]])
        x = net.batch([net.encode(b) for _ in range(3)])
        scores = torch.tensor(
            [
                [0.0, 0.0, 0.0, 0.0, 3.0, 1.0],
                [0.0, 2.0, 0.0, 1.0, 0.0, 3.0],
                [0.0, 1.0, 0.0, 0.0, 2.0, 1.0],
            ]
        )
        counts = train.decision_counts(x, scores, torch.tensor([0, 1, -1]))
        self.assertEqual(counts.tolist(), [1, 0, 1, 1, 1, 0, 0, 1])

    def test_finish_can_override_search(self):
        self.b["actions"].append([1, 0, 0, -1, -1])
        self.row.update(chosen=4, visits=[15, 17, 0, 0, 0])
        x, p, _ = next(train.midgame(self.game))
        self.assertEqual(x["chosen"], 4)
        self.assertEqual(p[4], 0)

    def test_checkpoint_roundtrip(self):
        with tempfile.TemporaryDirectory() as d:
            ckpt = Path(d) / "copy.pt"
            flat = net.SpatialAttack()
            torch.save(dict(schema=net.SCHEMA, model=flat.state_dict()), ckpt)
            model = train.initialise(ckpt, True)
            torch.testing.assert_close(flat.first.weight, model.first.weight)
            torch.testing.assert_close(
                flat.policy[0].weight, model.policy.command[0].weight[:, : -net.motion.FEATURES]
            )
            torch.save(dict(schema=net.motion.SCHEMA, model=model.state_dict()), ckpt)
            self.assertEqual(
                net.recommend(model, [self.b]), net.recommend(net.load(ckpt), [self.b])
            )


if __name__ == "__main__":
    unittest.main()
