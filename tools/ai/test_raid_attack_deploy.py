"""Public synthetic checks for the landing and outcome interfaces."""

import copy
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_deploy as deploy
    from . import raid_landing_value as value
    from . import train_raid_landing_value as train
    from .test_raid_attack_phase import board
else:
    import raid_attack_deploy as deploy
    import raid_landing_value as value
    import train_raid_landing_value as train
    from test_raid_attack_phase import board


def roster():
    return dict(
        schema=deploy.SCHEMA,
        cells=[[i, j] for i in [3, 4, 5, 6] for j in [1, 2]],
        targets=[
            dict(
                slot=0,
                cell=[1, 1],
                bounds=[[0, 0], [2, 2]],
                gun=2,
                hp=8,
                min=0,
                range=3,
                eligible=True,
                hq=True,
            ),
            dict(
                slot=1,
                cell=[4, 5],
                bounds=[[4, 5], [4, 5]],
                gun=3,
                hp=4,
                min=2,
                range=4,
                eligible=False,
                hq=False,
            ),
        ],
        roster=[
            dict(slot=3, hp=8, min=0, range=1, hits=[3, 3]),
            dict(slot=4, hp=4, min=3, range=6, hits=[2, 2]),
        ],
    )


def opened():
    b = board()
    b["globals"][1] = 0
    b["energy"] = 0
    return b


class DeployTests(unittest.TestCase):
    def test_cells_disjoint_and_independent_of_zone_order(self):
        r = roster()
        a = deploy.formations(r)
        self.assertEqual(set(a), {"cover", "breach"})
        for out in a.values():
            self.assertEqual(len(set(map(tuple, out))), 2)
            self.assertTrue(all(k in r["cells"] for k in out))
        r["cells"].reverse()
        self.assertEqual(deploy.formations(r), a)

    def test_deployment_masks_and_units(self):
        for cells in ([[1, 1]], [[1, 1], [1, 1]], [[1, 1.5], [1, 2]]):
            with self.assertRaises(ValueError):
                deploy.formations(dict(roster(), cells=cells))
        r = roster()
        r["targets"][0]["hq"] = False
        with self.assertRaises(ValueError):
            deploy.formations(r)

    def test_choose_target_before_actor_before_landing(self):
        a = [[4, 1, 2, 4, 5], [3, 5, 3, 7, 5], [4, 1, 3, 6, 5], [4, 1, 3, 7, 6]]
        p = [0.6, 0.17, 0.12, 0.11]
        t = [0.0, -1.0, 1.0, 0.0, 0.0]
        self.assertEqual(deploy.first_attack(a, p, t), 2)
        self.assertEqual(deploy.first_attack(a[::-1], p[::-1], t), 1)
        self.assertIsNone(deploy.first_attack([], [], t))
        self.assertIsNone(deploy.first_attack([[2, 1, 0, 1, 2]], [1.0], t))
        with self.assertRaises(ValueError):
            deploy.first_attack(a, p, t[:2])
        with self.assertRaises(ValueError):
            deploy.first_attack(a, [0.0] * 4, t)


class ValueTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(29)
        self.b = opened()

    def test_new_landing_same_roster(self):
        b = copy.deepcopy(self.b)
        b["units"][0][0] += 1
        a, c = [value.encode(z) for z in [self.b, b]]
        np.testing.assert_array_equal(
            a["aggregate"][: value.TOTALS], c["aggregate"][: value.TOTALS]
        )
        self.assertFalse(np.array_equal(a["aggregate"], c["aggregate"]))
        scores = value.predict(value.LandingValue("totals").eval(), [self.b, b])
        np.testing.assert_allclose(*scores, atol=1e-6)

    def test_charge_landings_do_not_add_shooters(self):
        a = copy.deepcopy(self.b)
        a["actions"] = [[4, 1, 2, 4, 4], [4, 1, 2, 5, 4]]
        b = dict(a, actions=a["actions"][:1])
        np.testing.assert_array_equal(value.encode(a)["aggregate"], value.encode(b)["aggregate"])
        self.assertEqual(len(value.encode(a)["command"]), 0)

    def test_reject_midgame_and_unavailable_targets(self):
        with self.assertRaises(ValueError):
            value.encode(board())
        with self.assertRaises(ValueError):
            value.encode(dict(self.b, actions=[[3, 1, 4, 8, 6]]))
        with self.assertRaises(ValueError):
            value.encode(dict(self.b, actions=[[3, 2, 1, 2, 6]]))
        with self.assertRaises(ValueError):
            value.LandingValue("other")

    def test_missing_outcomes_and_exact_split(self):
        games = [
            dict(defense="first", stars=0, stop="terminal"),
            dict(defense="second", stars=None, stop="repetition"),
        ]
        np.testing.assert_array_equal(train.distribution(games), [1, 0, 0, 0])
        self.assertIsNone(train.distribution(games[1:]))
        with self.assertRaises(ValueError):
            train.distribution([games[0]] * 2)
        with self.assertRaises(ValueError):
            train.distribution([dict(games[1], stars=0)])
        boards = [dict(index=i, family=str(i), input=self.b) for i in range(3)]
        data = [dict(index=i, family=str(i), games=games) for i in range(3)]
        rows = list(train.samples(boards, data, {"1"}))
        self.assertEqual([x[0] for x in rows], ["0", "2"])
        with self.assertRaises(ValueError):
            list(train.samples(boards, data[::-1], set()))
        with self.assertRaises(ValueError):
            list(train.samples(boards * 2, data * 2, set()))
        with self.assertRaises(ValueError):
            list(train.samples(boards, data[:1], set()))
        m = train.fit(rows, "combined", "cpu", 32, 1, 2)
        scores = train.evaluate(m, rows, 2)
        self.assertTrue(all(np.isfinite(v) for v in scores.values()))

    def test_normalization_gradient_and_reload(self):
        rows = [value.encode(self.b), value.encode(dict(self.b, actions=[]))]
        x = value.batch(rows)
        for variant in value.VARIANTS:
            m = value.LandingValue(variant)
            with self.assertRaises(ValueError):
                m.normalize_from(x["aggregate"][:0])
            m.normalize_from(x["aggregate"])
            out = m(x)
            self.assertEqual(out.shape, (2, 4))
            out.sum().backward()
            self.assertTrue(
                all(p.grad is not None and p.grad.isfinite().all() for p in m.parameters())
            )
            with tempfile.TemporaryDirectory() as d:
                p = Path(d) / "state.pt"
                torch.save(dict(schema=value.SCHEMA, variant=variant, model=m.state_dict()), p)
                loaded = value.load(p)
                pred = value.predict(loaded, [self.b])[0]
                np.testing.assert_allclose(pred, out[0].detach().softmax(-1), atol=1e-6)
                self.assertAlmostEqual(sum(pred), 1, places=6)
                torch.save(dict(schema="other"), p)
                with self.assertRaises(ValueError):
                    value.load(p)


if __name__ == "__main__":
    unittest.main()
