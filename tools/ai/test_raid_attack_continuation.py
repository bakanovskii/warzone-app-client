"""Portable synthetic tests for the per-action continuation heads."""

import io
import unittest

import torch
from torch.nn import functional as F

if __package__:
    from . import raid_attack_phase as phase
    from .test_raid_attack_phase import board
else:
    import raid_attack_phase as phase
    from test_raid_attack_phase import board


def batch(*boards):
    return phase.batch([phase.encode(b, tactical=True, range_aware=True) for b in boards])


class ContinuationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(207)
        self.model = phase.ContinuationAttack(balance_orders=True)

    def test_parent_logits_and_state_dict_round_trip(self):
        parent = phase.PhaseAttack(balance_orders=True)
        missing, extra = self.model.load_state_dict(parent.state_dict(), strict=False)
        self.assertFalse(extra)
        self.assertEqual(
            set(missing),
            {
                k
                for k in self.model.state_dict()
                if k.startswith(("continuation.", "outcomes.", "preference."))
            },
        )
        boards = [board(), board(True)]
        x = batch(*boards)
        ref = parent(x)
        result = self.model(x)
        self.assertEqual(set(ref), {"policy", "stars"})
        for key in ref:
            self.assertTrue(torch.equal(ref[key], result[key]))
        self.assertEqual(phase.recommend(parent, boards), phase.recommend(self.model, boards))
        buf = io.BytesIO()
        torch.save(self.model.state_dict(), buf)
        buf.seek(0)
        restored = phase.ContinuationAttack(balance_orders=True)
        restored.load_state_dict(torch.load(buf, weights_only=True))
        for key, value in restored(x).items():
            self.assertTrue(torch.equal(result[key], value))

    def test_permutation_padding_and_value_only(self):
        a = board(True)
        reverse = dict(a, actions=a["actions"][::-1], cost=a["cost"][::-1])
        large = dict(board(), shape=[16, 18], terrain="0" * 288)
        large["units"].append(large["units"][3])
        large["mechanics"].append(large["mechanics"][3])
        empty = dict(a, actions=[], cost=[])
        x = batch(a, reverse, large, empty)
        out = self.model(x)
        self.assertEqual(out["outcomes"].shape, (4, 5, 4))
        self.assertEqual(out["preference"].shape, (4, 5))
        self.assertEqual(out["stars"].shape, (4, 4))
        self.assertEqual(out["policy"].shape, (4, 5))
        for key in ("policy", "preference"):
            values = out[key]
            self.assertTrue((values[~x["legal"]] == torch.finfo(values.dtype).min).all())
        self.assertFalse(out["outcomes"][~x["legal"]].any())
        solo = self.model(batch(a))
        for key in ("policy", "preference", "outcomes"):
            z = out[key][0, :3]
            torch.testing.assert_close(z, out[key][1, :3].flip(0))
            torch.testing.assert_close(z, solo[key][0])
        zero = self.model(batch(empty))
        self.assertEqual(zero["preference"].shape, (1, 0))
        self.assertEqual(zero["outcomes"].shape, (1, 0, 4))
        torch.testing.assert_close(zero["stars"][0], out["stars"][-1])

    def test_autocast_menu_reductions(self):
        x = batch(board(), board(True))
        with torch.autocast(device_type="cpu", dtype=torch.bfloat16):
            out = self.model(x)
            loss = out["outcomes"][x["legal"]].float().square().mean()
        loss.backward()
        for value in out.values():
            self.assertTrue(value.isfinite().all())
        self.assertTrue(self.model.edge[0].weight.grad.isfinite().all())

    def test_only_observable_features_and_finite_gradients(self):
        regular = board()
        free = board(True)
        free["units"][1][:2] = [2, 3]
        free["mechanics"][1][0] = 3
        with self.assertRaisesRegex(ValueError, "range_aware"):
            self.model(phase.batch([phase.encode(free)]))
        x = batch(regular, free)
        self.assertEqual(x["tactical"][1, 1, 12], 0)
        self.assertGreater(x["tactical"][1, 0, 12], 0)
        x["tactical"].requires_grad_()
        x["mechanics"].requires_grad_()
        out = self.model(x)
        marked = self.model(dict(x, chosen=torch.tensor([1, 2]), stars=torch.tensor([0, 3])))
        for key in out:
            self.assertTrue(torch.equal(out[key], marked[key]))
        legal = x["legal"]
        outcomes = out["outcomes"][legal]
        preference = out["preference"]
        loss = F.cross_entropy(outcomes, torch.arange(len(outcomes)) % 4)
        loss += F.softplus(preference[:, 1] - preference[:, 0]).mean()
        loss.backward()
        for key in ("tactical", "mechanics"):
            grad = x[key].grad
            self.assertTrue(torch.isfinite(grad).all())
            self.assertGreater(grad.abs().sum().item(), 0)
        self.assertFalse(x["tactical"].grad[~legal].any())
        for name in (
            "first",
            "blocks.0.qkv",
            "edge.0",
            "board.0",
            "rules",
            "continuation.0",
            "outcomes",
            "preference",
        ):
            grad = self.model.get_parameter(name + ".weight").grad
            self.assertTrue(torch.isfinite(grad).all(), name)
            self.assertGreater(grad.abs().sum().item(), 0, name)
        self.assertIsNone(self.model.policy[2].weight.grad)
        self.assertIsNone(self.model.value[2].weight.grad)
