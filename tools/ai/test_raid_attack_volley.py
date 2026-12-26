import copy
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import train_raid_attack_volley as trainer
    from .test_raid_attack_spatial import fixture
else:
    import train_raid_attack_volley as trainer
    from test_raid_attack_spatial import fixture

net = trainer.net
volley = net.volley


class VolleyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(931)
        self.model = net.SpatialAttack(hierarchical=True, volley_targets=True).eval()
        self.board = fixture()[0]["input"]
        self.board["units"].append(self.board["units"][0].copy())
        self.board["actions"].append([3, 5, 2, 5, 3])

    def inputs(self, *boards):
        return net.batch([net.encode(b, tactical=True) for b in boards or [self.board]])

    def test_target_first_preserves_initiator_and_excludes_charge(self):
        actions = self.board["actions"] + [[4, 1, 3, 5, 6]]
        # Two shots at target 2 outweigh one stronger order on target 3.
        self.assertEqual(volley.select_shot(actions, [0.11, 0.0, 0.22, 0.0, 0.12, 0.55]), 4)
        self.assertIsNone(volley.select_shot(actions, [0.0] * 6))
        with self.assertRaises(ValueError):
            volley.select_shot(actions, [0.1, 0.2])
        with self.assertRaises(ValueError):
            volley.select_shot(actions, [float("nan")] * 6)

    def test_identity_and_conditional_invariance(self):
        x = self.inputs()
        old = self.model.score_board(x)[0]
        neutral = self.model(x)
        torch.testing.assert_close(old["policy"], neutral["policy"])
        torch.nn.init.normal_(self.model.volley.net[-1].weight)
        updated = self.model(x)
        a, b = [z["policy"][0].exp() for z in (old, updated)]
        torch.testing.assert_close(a.sum(), b.sum())
        torch.testing.assert_close(a[[1, 3]], b[[1, 3]])
        torch.testing.assert_close(a[0] / a[4], b[0] / b[4])
        self.assertFalse(torch.allclose(a, b))
        for key in ["order", "fire", "stars"]:
            torch.testing.assert_close(old[key], updated[key])

    def test_padding_and_absent_shots(self):
        torch.nn.init.normal_(self.model.volley.net[-1].weight)
        b = self.board
        no = dict(b, actions=[[4, 1, 2, 2, 5], [0, 0, 0, -1, -1]])
        empty = dict(b, actions=[], units=[])
        a, rev, single, z = net.recommend(
            self.model, [b, dict(b, actions=b["actions"][::-1]), no, empty]
        )
        np.testing.assert_allclose(a["priors"], rev["priors"][::-1], atol=1e-6)
        np.testing.assert_allclose(
            single["priors"], net.recommend(self.model, [no])[0]["priors"], atol=1e-6
        )
        self.assertEqual(z["priors"], [])
        self.assertEqual(net.recommend(self.model, [empty])[0]["priors"], [])
        x = self.inputs(no)
        torch.testing.assert_close(self.model(x)["policy"], self.model.score_board(x)[0]["policy"])

    def test_damage_and_charge_support(self):
        b = copy.deepcopy(self.board)
        b["units"][0][9] = 11 / 16
        b["units"][1][9] = 7 / 16
        b["units"][4][6] = 3 / 16
        # The first shooter's 4 becomes 8 vs infantry, then 4 vs resistance.
        # The second contributes ceil(3/2)=2. The charge unit can join from
        # the edge of a building but is too far from the armoured infantry.
        b["units"].append(
            [5, 6, 0.25, 0.25, 1, 1, 2 / 16, 1 / 8, 5 / 8, 10 / 16, 0, 1, 1, 0, 0, 0, 1]
        )
        b["actions"].extend([[4, 6, 2, 3, 3], [4, 6, 2, 4, 4]])
        x = self.inputs(b)
        raw = torch.nn.functional.pad(x["units"], (0, 0, 1, 0))
        hints = volley.estimates(x, raw, x["command"][..., 0] == 3)
        self.assertEqual(hints[0, 2, 1].item() * 32, 6)
        self.assertEqual(hints[0, 3, 1].item() * 32, 6)
        self.assertEqual(hints[0, 3, 4].item(), 0)

    def test_extraction_does_not_read_labels_as_features(self):
        m = net.SpatialAttack(hierarchical=True).eval()
        x = net.encode(self.board, tactical=True)
        a = (dict(x, chosen=0), np.array([0.25, 0.25, 0.25, 0, 0.25]), np.zeros(4))
        b = (dict(x, chosen=2), np.array([0, 0, 1.0, 0, 0]), np.ones(4))
        r, s = trainer.extract(m, [a, b], "cpu")
        torch.testing.assert_close(r[:, :-3], s[:, :-3])
        torch.testing.assert_close(r[:, -3], torch.tensor([0.5, 0.25]))
        torch.testing.assert_close(s[:, -3], torch.tensor([0.0, 1.0]))
        torch.testing.assert_close(r[:, -2], torch.tensor([1.0, 0.0]))
        self.assertEqual(len(r), 2)
        with self.assertRaises(ValueError):
            trainer.extract(self.model, [a], "cpu")
        with self.assertRaises(ValueError):
            trainer.pack([r[:1]], 1, "cpu", training=True)
        with self.assertRaises(ValueError):
            trainer.pack([r * 0], 1, "cpu", training=True)

    def test_checkpoint_and_frozen_update(self):
        m = net.SpatialAttack(hierarchical=True).eval()
        row = (
            dict(net.encode(self.board, tactical=True), chosen=0),
            np.array([1.0, 0, 0, 0, 0]),
            np.zeros(4),
        )
        batches = trainer.pack(trainer.extract(m, [row], "cpu"), 1, "cpu", training=True)
        head = self.model.volley
        opt = torch.optim.AdamW(head.parameters(), lr=0.002)
        before = trainer.evaluate(head, batches)
        trainer.epoch(head, opt, batches)
        after = trainer.evaluate(head, batches)
        self.assertLess(after["ce"], before["ce"])
        self.assertTrue(all(p.grad is None for p in m.parameters()))
        with tempfile.TemporaryDirectory() as d:
            ckpt = Path(d) / "copy.pt"
            torch.save(dict(schema=volley.SCHEMA, model=self.model.state_dict()), ckpt)
            self.assertEqual(
                net.recommend(self.model, [self.board]), net.recommend(net.load(ckpt), [self.board])
            )


if __name__ == "__main__":
    unittest.main()
