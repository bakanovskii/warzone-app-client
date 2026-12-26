"""Partial human labels and exact native decisions on mixed action menus."""

import hashlib
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_orders as orders
    from . import raid_attack_phase as phase
    from .test_raid_attack_phase import board
else:
    import raid_attack_orders as orders
    import raid_attack_phase as phase
    from test_raid_attack_phase import board


class OrdersTest(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        self.menu = np.asarray(
            [
                [0, 0, 0, -1, -1],
                [1, 0, 0, -1, -1],
                [2, 1, 0, 3, 7],
                [2, 1, 0, 4, 7],
                [2, 2, 0, 4, 7],
                [3, 1, 3, 9, 3],
                [3, 2, 3, 9, 3],
                [4, 2, 3, 8, 2],
                [4, 2, 4, 7, 5],
            ]
        )

    def test_equal_families_movers_and_targets_keep_each_native_action(self):
        cost = orders.log_multiplicity(self.menu)
        p = np.exp(-cost)
        np.testing.assert_allclose(p, [1, 1, 0.25, 0.25, 0.5, 1 / 6, 1 / 6, 1 / 6, 0.5], rtol=1e-6)
        np.testing.assert_array_equal(cost[::-1], orders.log_multiplicity(self.menu[::-1]))
        self.assertEqual(len(orders.log_multiplicity(self.menu[:0])), 0)

    def test_probability_of_evidence_and_native_choice(self):
        a = orders.accepted(self.menu, label=["fire", 0, 3, -1, -1])
        b = orders.accepted(self.menu, label=["move", 1, 0, 4, 7])
        c = orders.accepted(self.menu, chosen=0)
        np.testing.assert_array_equal(np.flatnonzero(a), [5, 6, 7])
        np.testing.assert_array_equal(np.flatnonzero(b), [3])
        y = orders.supervision([a, b, c], 10, "cpu")
        self.assertFalse(y[:, 9].any())
        z = torch.tensor([[0.0] * 9 + [-1e9]] * 3, requires_grad=True)
        loss = orders.per_example(z, y)
        torch.testing.assert_close(loss, torch.tensor([3.0, 9.0, 9.0]).log())
        loss.sum().backward()
        self.assertTrue(torch.isfinite(z.grad).all())
        self.assertTrue((z.grad[y] < 0).all())

    def test_invalid_or_empty_supervision(self):
        for bad in (
            dict(),
            dict(chosen=9),
            dict(chosen=True),
            dict(label=["fire", 0, 7, -1, -1]),
            dict(label=["move", 1, 0, 4, 9]),
            dict(label=["fire", 1, 3, -1, -1]),
            dict(chosen=2, label=["move", 1, 0, 3, 7]),
        ):
            with self.assertRaises(ValueError):
                orders.accepted(self.menu, **bad)
        with self.assertRaises(ValueError):
            orders.supervision([np.zeros(1, bool)], 2, "cpu")

    def test_balance_opt_in_round_trip_and_worker_guard(self):
        raw = phase.PhaseAttack().eval()
        balanced = phase.PhaseAttack(balance_orders=True).eval()
        balanced.load_state_dict(raw.state_dict())
        x = phase.batch([phase.encode(board(True)), phase.encode(board())])
        mask = x["legal"]
        a, b = raw(x), balanced(x)
        torch.testing.assert_close(a["stars"], b["stars"])
        torch.testing.assert_close(b["policy"][mask], (a["policy"] - x["multiplicity"])[mask])
        self.assertTrue((b["policy"][~mask] < -1e20).all())
        with tempfile.TemporaryDirectory() as d:
            ckpt = Path(d) / "raw.pt"
            data = dict(
                schema=phase.SCHEMA,
                model=balanced.state_dict(),
                balance_orders=True,
                value_trained=False,
            )
            torch.save(data, ckpt)
            self.assertTrue(phase.load(ckpt).balance_orders)
            with self.assertRaises(ValueError):
                phase.load(ckpt, require_value=True)
            data["value_trained"] = True
            torch.save(data, ckpt)
            torch.testing.assert_close(
                phase.load(ckpt, require_value=True)(x)["policy"], b["policy"]
            )

    def test_select_family_then_slot_then_edge(self):
        menu = self.menu
        # The single largest probability is Hold. Collectively Move wins,
        # and two destinations make the first mover more likely.
        p = [0.27, 0.01, 0.17, 0.16, 0.18, 0.05, 0.05, 0.05, 0.06]
        self.assertEqual(orders.select_order(menu, p), 2)
        p = [0.19, 0.01, 0.05, 0.05, 0.06, 0.10, 0.18, 0.16, 0.20]
        self.assertEqual(orders.select_order(menu, p), 6)
        self.assertEqual(orders.select_order(menu[[0, 2, 3]], [0.4, 0.28, 0.32]), 2)
        for bad in ([1.0, 0.0], [1.0, -0.01, 0.01], [0.9, 0.0, 0.0], [np.nan, 1.0, 0.0]):
            with self.assertRaises(ValueError):
                orders.select_order(menu[:3], bad)

    def test_refine_preserves_shots_hold_and_each_paid_movers_mass(self):
        ordinary = board()
        ordinary["actions"] += [[2, 5, 0, 4, 5], [2, 5, 0, 4, 6]]
        ordinary["cost"] += [1, 1]
        free = board(True)
        empty = dict(ordinary, actions=[], cost=[])
        m = phase.PhaseAttack().eval()
        original = phase.recommend(m, [ordinary, free, empty])
        m.refiner = phase.CellRefinement(True)
        result = phase.recommend(m, [ordinary, free, empty])
        cmds = np.array(ordinary["actions"])
        before, after = [np.array(out[0]["priors"]) for out in (original, result)]
        np.testing.assert_allclose(before[cmds[:, 0] != 2], after[cmds[:, 0] != 2], atol=1e-6)
        for actor in [1, 5]:
            mask = (cmds[:, 0] == 2) & (cmds[:, 1] == actor)
            self.assertAlmostEqual(before[mask].sum(), after[mask].sum(), places=6)
        self.assertNotEqual(original[1]["priors"], result[1]["priors"])
        self.assertEqual(result[2]["priors"], [])
        for a, b in zip(original, result, strict=True):
            np.testing.assert_array_equal(a["stars"], b["stars"])
        self.assertAlmostEqual(sum(result[1]["priors"]), 1, places=6)

    def test_cell_model_must_match_parent(self):
        with tempfile.TemporaryDirectory() as d:
            ckpt = Path(d) / "phase.pt"
            cells = Path(d) / "cells.pt"
            torch.save(dict(schema=phase.SCHEMA, model=phase.PhaseAttack().state_dict()), ckpt)
            torch.save(dict(schema="phase-cell-probe-1", parent="wrong"), cells)
            with self.assertRaises(ValueError):
                phase.load(ckpt, destinations=cells)

    def test_range_features_follow_destination_checkpoint_version(self):
        with tempfile.TemporaryDirectory() as d:
            ckpt = Path(d) / "phase.pt"
            cells = Path(d) / "cells.pt"
            torch.save(dict(schema=phase.SCHEMA, model=phase.PhaseAttack().state_dict()), ckpt)
            parent = hashlib.sha256(ckpt.read_bytes()).hexdigest()
            head = phase.CellRefinement(True).head.state_dict()
            for version in (1, 2):
                torch.save(
                    dict(
                        schema=f"phase-cell-probe-{version}",
                        parent=parent,
                        tactical=True,
                        head=head,
                    ),
                    cells,
                )
                net = phase.load(ckpt, destinations=cells)
                self.assertEqual(net.refiner.range_aware, version == 2)
                b = board(True)
                x = phase.batch([phase.encode(b, tactical=True, range_aware=version == 2)])
                expected = net(x)["policy"].softmax(-1)[0].detach().numpy()
                np.testing.assert_allclose(
                    phase.recommend(net, [b])[0]["priors"], expected, atol=1e-6
                )
