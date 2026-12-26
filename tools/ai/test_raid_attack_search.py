import asyncio
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_search as search
    from .test_raid_attack_spatial import fixture
else:
    import raid_attack_search as search
    from test_raid_attack_spatial import fixture


class TestTargetMix(unittest.TestCase):
    def setUp(self):
        self.menu = [
            [3, 1, 2, 1, 1],
            [3, 4, 2, 1, 1],
            [3, 4, 3, 2, 1],
            [4, 1, 3, 0, 1],
            [2, 1, 0, 1, 2],
        ]
        self.p = [0.2, 0.1, 0.1, 0.55, 0.05]
        self.q = [0.03, 0.07, 0.7, 0.1, 0.1]

    def test_equal_target_blend_retains_native_shooter_and_mass(self):
        z = search.mix_shots(self.menu, self.p, self.q)
        self.assertAlmostEqual(z[0] / z[1], 2.0)
        self.assertAlmostEqual(z[0] + z[1], 0.175)
        self.assertAlmostEqual(z[2], 0.225)
        self.assertEqual(z[3:], self.p[3:])
        self.assertAlmostEqual(sum(z), 1.0)
        self.assertEqual(search.mix_shots(self.menu, self.p, self.q, 0), self.p)

    def test_zero_support_and_permutation(self):
        for p in ([0, 0, 0.4, 0.55, 0.05], [0, 0, 0, 0.55, 0.45]):
            self.assertEqual(search.mix_shots(self.menu, p, self.q), p)
        self.assertEqual(search.mix_shots(self.menu, self.p, [0, 0, 0, 0.5, 0.5]), self.p)
        a = search.mix_shots(self.menu, self.p, self.q)
        b = search.mix_shots(self.menu[::-1], self.p[::-1], self.q[::-1])
        np.testing.assert_allclose(a, b[::-1])

    def test_reject_bad_distributions(self):
        for bad in (
            [0.5, 0.5],
            [1.01, -0.01, 0, 0, 0],
            [0, 0, 0, 0, float("nan")],
            [0, 0, 0, 0, 0],
        ):
            with self.assertRaises(ValueError):
                search.mix_shots(self.menu, self.p, bad)
        with self.assertRaises(ValueError):
            search.mix_shots(self.menu, self.p, self.q, 1.1)


class TestSpatialBroker(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        torch.set_num_threads(1)
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        checkpoint = Path(self.tmp.name) / "test.pt"
        model = search.net.SpatialAttack(hierarchical=True, volley_targets=True)
        torch.save(dict(schema=search.net.volley.SCHEMA, model=model.state_dict()), checkpoint)
        self.broker = search.SpatialBroker(checkpoint, max_batch=2)
        self.addCleanup(self.broker.close)
        self.request = dict(chain_input=fixture()[0]["input"], prior=[0.4, 0.1, 0.25, 0.25])

    async def test_batch_and_recovery(self):
        broker = self.broker
        responses = await asyncio.gather(*(broker.predict(self.request) for _ in range(3)))
        np.testing.assert_allclose(responses[0]["priors"], responses[-1]["priors"], atol=1e-6)
        self.assertEqual(broker.stats()["batches"], {"1": 1, "2": 1})
        self.assertEqual(responses[0]["priors"][1::2], [0.1, 0.25])
        with self.assertRaises(ValueError):
            await broker.predict(dict(self.request, prior=[1.0]))
        out = await broker.predict(self.request)
        self.assertAlmostEqual(sum(out["priors"]), 1.0)
        broker.close()
        with self.assertRaises(RuntimeError):
            await broker.predict(self.request)


if __name__ == "__main__":
    unittest.main()
