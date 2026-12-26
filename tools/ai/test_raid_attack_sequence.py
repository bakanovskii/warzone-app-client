import copy
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_sequence as sequence
    from . import train_raid_attack_sequence as trainer
    from .test_raid_attack_spatial import fixture
else:
    import raid_attack_sequence as sequence
    import train_raid_attack_sequence as trainer
    from test_raid_attack_spatial import fixture


class TestSequences(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)
        torch.manual_seed(17)
        cls.encoder = sequence.net.SpatialAttack(hierarchical=True, volley_targets=True).eval()

    def setUp(self):
        self.path = [dict(ply=i * 2, input=fixture()[0]["input"], chosen=i) for i in range(3)]

    def test_strict_prefix_and_no_third_order_or_payout(self):
        path = self.path
        full, _ = sequence.encode_sequences(self.encoder, [path])
        for i in range(3):
            prefix, _ = sequence.encode_sequences(self.encoder, [path[: i + 1]], i)
            torch.testing.assert_close(prefix, full[:, : sequence.WIDTHS[i]])
        path[2]["chosen"] = 9999
        for row in path:
            row.update(stars=3, plies=100, stock=-1, visits=[], opponent="unseen")
        actual, _ = sequence.encode_sequences(self.encoder, [path])
        torch.testing.assert_close(actual, full)
        path[1]["chosen"] = 2
        after_change, _ = sequence.encode_sequences(self.encoder, [path])
        width = sequence.WIDTHS[1]
        torch.testing.assert_close(after_change[:, :width], full[:, :width])
        self.assertFalse(torch.equal(after_change[:, width:], full[:, width:]))

    def test_sibling_permutation_and_hit_points(self):
        other = copy.deepcopy(self.path)
        other[2]["input"]["units"][0][4] /= 2
        f, v = sequence.encode_sequences(self.encoder, [self.path, other])
        g, w = sequence.encode_sequences(self.encoder, [other, self.path])
        torch.testing.assert_close(f, g.flip(0))
        torch.testing.assert_close(v, w.flip(0))
        torch.testing.assert_close(f[0, : sequence.WIDTHS[1]], f[1, : sequence.WIDTHS[1]])
        self.assertFalse(torch.equal(f[0], f[1]))

    def test_reject_short_illegal_or_misordered_continuations(self):
        for path in (self.path[1:], self.path[::-1], self.path[:2]):
            with self.assertRaises(ValueError):
                sequence.encode_sequences(self.encoder, [path])
        self.path[0]["chosen"] = -1
        with self.assertRaises(ValueError):
            sequence.encode_sequences(self.encoder, [self.path])

    def test_one_vote_per_group_and_skip_unknown(self):
        stars = torch.tensor([[2.0, 0.0, float("nan")], [3.0, 3.0, 3.0]])
        y = torch.zeros_like(stars, requires_grad=True)
        ok = stars.isfinite()
        loss = sequence.paired_loss(y, stars, ok)
        self.assertEqual(loss.item(), 2.0)
        loss.backward()
        self.assertEqual(y.grad[0, 2].item(), 0.0)
        self.assertLess(y.grad[0, 0].item(), 0.0)
        self.assertTrue(y.grad.isfinite().all())
        with self.assertRaises(ValueError):
            sequence.paired_loss(y, stars, ok & (stars > 0))

    def test_exclude_short_and_unsettled_outcomes(self):
        x = np.zeros((3, sequence.WIDTHS[2]), dtype=np.float32)
        row = dict(
            x=x,
            stars=np.array([1.0, np.nan, 3.0]),
            available=np.ones(3, bool),
            reached=np.array([True, True, False]),
        )
        self.assertEqual(trainer.examples(row)[2].tolist(), [True, False, False])
        with self.assertRaises(ValueError):
            trainer.examples(dict(row, stars=np.array([0, 2, 4])))

    def test_fit_and_restore(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            parent = folder / "encoder.pt"
            parent.write_bytes(b"fixture")
            x = np.zeros((3, sequence.WIDTHS[2]), dtype=np.float32)
            x[:, :20] = np.arange(3)[:, None]
            path = folder / "fit-0.npz"
            np.savez(
                path, x=x, stars=np.arange(3), available=np.ones(3, bool), reached=np.ones(3, bool)
            )
            out = folder / "out"
            info = trainer.train([path], out, parent, "cpu")
            self.assertEqual(info["pairs"], 3)
            for i in range(3):
                models = trainer.ensemble(out, i, parent, "cpu")
                value = trainer.predict(models, torch.tensor(x))
                self.assertGreater(value[2], value[0])
            parent.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                trainer.ensemble(out, 1, parent, "cpu")


if __name__ == "__main__":
    unittest.main()
