"""Public decision data only. No human labels, saved raids or GPU required."""

import copy
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_phase as phase
    from .test_raid_attack_spatial import fixture
else:
    import raid_attack_phase as phase
    from test_raid_attack_spatial import fixture


def board(maneuver=False):
    b = fixture()[0]["input"]
    b["units"] += [[4, 7, *b["units"][0][2:]], [1, 2, *b["units"][0][2:]]]
    b["globals"][1] = 1 / 80
    b.update(
        schema=phase.SCHEMA,
        side="attack",
        phase="regular",
        energy=1,
        active=0,
        queue=[],
        vehicle_skills=True,
        maneuver_after_shot=True,
        mechanics=[[0, int(u[8] * 8), int(u[12]), 0] for u in b["units"]],
    )
    b["actions"].append([0, 0, 0, -1, -1])
    if maneuver:
        b.update(phase="maneuver", active=1, queue=[5, 6])
        b["actions"] = [b["actions"][i] for i in [4, 1, 3]]
        for i, r in enumerate(b["mechanics"]):
            r[1] = 0 if i else 2
    b["cost"] = [0 if maneuver else 1] * len(b["actions"])
    return b


class PhaseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(141)
        self.model = phase.PhaseAttack().eval()

    def test_policy_can_fit_the_visited_set_and_rank_it_worse(self):
        y = torch.tensor([[0.75, 0.25, 0.0, 0.0]] * 2)
        p = torch.tensor([[0.15, 0.05, 0.8, 0.0], [0.4, 0.5, 0.1, 0.0]])
        stats = phase.search_policy_metrics(p.log(), y)
        expected = -(y[:, :2] * p[:, :2].log()).sum(-1)
        torch.testing.assert_close(stats["ce"], expected)
        torch.testing.assert_close(stats["support_mass"], torch.tensor([0.2, 0.9]))
        self.assertLess(stats["ce"][1], stats["ce"][0])
        self.assertGreater(stats["within_ce"][1], stats["within_ce"][0])

    def test_policy_metrics_handle_ties_masked_actions_and_small_mass(self):
        logits = torch.tensor([[0.0, 1.0, -torch.inf], [-1000.0, 0.0, -torch.inf]])
        y = torch.tensor([[0.5, 0.5, 0.0], [1.0, 0.0, 0.0]])
        stats = phase.search_policy_metrics(logits, y)
        self.assertEqual(stats["any_max"].tolist(), [True, False])
        self.assertEqual(stats["within_ce"][1], 0)
        self.assertEqual(stats["support_cost"][1], 1000)
        for bad in (y * 0.5, y.roll(1, dims=1), y[:, :2], y * torch.nan):
            with self.assertRaises(ValueError):
                phase.search_policy_metrics(logits, bad)

    def test_visit_targets_keep_menu_order_and_require_the_next_paid_turn(self):
        a, b = board(), board()
        b["energy"] = 2
        b["globals"][1] = 2 / 80
        b["actions"].pop()
        b["cost"].pop()
        last = len(a["actions"]) - 1
        x, y = phase.search_targets([(a, [(last, 5), (0, 3)]), (b, [(1, 8)])], budget=8)
        self.assertEqual(len(y), len(b["actions"]))
        np.testing.assert_array_equal(x[[0, last]], [3 / 8, 5 / 8])
        self.assertEqual(x.sum(), 1)
        self.assertEqual(y[1], 1)
        for bad in [dict(b, energy=9), a, board(True), dict(b, side="defence")]:
            with self.assertRaisesRegex(ValueError, "consecutive"):
                phase.search_targets([(a, [(0, 8)]), (bad, [(0, 8)])], budget=8)

    def test_invalid_search_history_is_not_a_training_label(self):
        start = board()
        for counts in [
            [],
            [(1, 7)],
            [(1, 4), (1, 4)],
            [(0, 8), (2, 0)],
            [(1, 8.0)],
            [(-1, 8)],
            [(True, 8)],
            [(len(start["actions"]), 8)],
        ]:
            with self.assertRaises(ValueError):
                phase.search_targets([(start, counts)], budget=8)
        with self.assertRaises(ValueError):
            phase.search_targets([], budget=8)

    def test_attack_leaf_export_keeps_state_predictions_and_requires_the_menu(self):
        model = phase.ContinuationAttack(balance_orders=True).eval()
        samples = [board(False), board(True)]
        original = phase.recommend(model, samples)
        self.assertTrue(all(x["priors"] for x in original))
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "leaf.pt"
            with self.assertRaises(ValueError):
                phase.attack_value_checkpoint(model, value_trained=False)
            data = phase.attack_value_checkpoint(model, value_trained=True)
            torch.save(data, path)
            worker = phase.load(path, require_value=True)
            actual = phase.recommend(worker, samples)
            for before, after in zip(original, actual, strict=True):
                np.testing.assert_allclose(before["stars"], after["stars"], atol=1e-6)
                self.assertEqual(after["priors"], [])
            with self.assertRaisesRegex(ValueError, "attack menu"):
                phase.recommend(worker, [dict(samples[0], side="defence")])
            with self.assertRaisesRegex(ValueError, "attack menu"):
                phase.recommend(worker, [dict(samples[0], actions=[], cost=[])])
            with self.assertRaisesRegex(ValueError, "movement policy"):
                phase.load(path, destinations=path)
            torch.save(dict(data, value_trained=False), path)
            with self.assertRaisesRegex(ValueError, "trained value"):
                phase.load(path)

    def test_minimum_range_and_declining_a_maneuver_use_the_actual_cell(self):
        b = board(True)
        # Distance three at the origin and two at the first destination.
        b["units"][1][:2] = [2, 3]
        b["mechanics"][1][0] = 3
        old = phase.encode(b, tactical=True)
        new = phase.encode(b, tactical=True, range_aware=True)
        np.testing.assert_array_equal(new["command"], old["command"])
        np.testing.assert_array_equal(old["tactical"][0], 0)
        self.assertAlmostEqual(new["tactical"][0, 12] * 12, 1)
        self.assertAlmostEqual(old["tactical"][1, 12] * 12, 1)
        self.assertEqual(new["tactical"][1, 12], 0)
        self.assertEqual(new["tactical"][0, 16], 0)
        np.testing.assert_array_equal(new["tactical"][0, :7], new["tactical"][0, 7:14])
        with self.assertRaises(ValueError):
            phase.CellRefinement(False, range_aware=True)

    def test_minimum_range_also_limits_outgoing_direct_fire(self):
        b = board(True)
        b["units"][1][:2] = [2, 3]
        b["units"][2][16] = 0
        b["mechanics"][0][0] = 3
        x = phase.encode(b, tactical=True, range_aware=True)
        self.assertEqual(x["tactical"][0, 9], 1)
        self.assertEqual(x["tactical"][1, 9], 0)

    def test_equal_fields_and_menus_different_pending_orders(self):
        first = board(True)
        reverse = dict(first, queue=[6, 5])
        a, b = [phase.encode(x) for x in (first, reverse)]
        np.testing.assert_array_equal(a["rank"], [1, 0, 0, 0, 2, 3])
        np.testing.assert_array_equal(b["rank"], [1, 0, 0, 0, 3, 2])
        np.testing.assert_array_equal(a["actor"], [1, 1, 1])
        np.testing.assert_array_equal(a["command"][:, 1], [0, 1, 1])
        out = self.model(phase.batch([a, b]))
        for key in ("policy", "stars"):
            self.assertGreater(float((out[key][0] - out[key][1]).detach().abs().max()), 1e-6)

    def test_menu_identity_not_just_number_of_cells(self):
        a = board(True)
        b = copy.deepcopy(a)
        b["actions"][2][3:] = [4, 6]
        x = phase.batch([phase.encode(r) for r in (a, b)])
        self.assertTrue(torch.equal(x["kind_mask"][0], x["kind_mask"][1]))
        self.assertFalse(torch.equal(x["geometry"][0], x["geometry"][1]))
        out = self.model(x)
        # Compare an unchanged move, not just the entry that changed.
        self.assertNotEqual(out["policy"][0, 1].item(), out["policy"][1, 1].item())
        self.assertFalse(torch.equal(out["stars"][0], out["stars"][1]))

    def test_native_order_masking_and_padding(self):
        a = board(True)
        b = dict(a, actions=a["actions"][::-1], cost=a["cost"][::-1])
        large = dict(board(), shape=[16, 18], terrain="0" * 288)
        large["mechanics"].append(large["mechanics"][3])
        large["units"].append(large["units"][3])
        empty = dict(a, actions=[], cost=[])
        c, d, z, _ = phase.recommend(self.model, [a, b, empty, large])
        solo = phase.recommend(self.model, [a])[0]
        np.testing.assert_allclose(d["priors"][::-1], c["priors"], atol=1e-6)
        np.testing.assert_allclose(d["stars"], c["stars"], atol=1e-6)
        for k in solo:
            np.testing.assert_allclose(c[k], solo[k], atol=1e-6)
        self.assertEqual(z["priors"], [])
        self.assertAlmostEqual(sum(z["stars"]), 1, places=6)
        self.assertEqual(phase.recommend(self.model, [empty])[0]["priors"], [])
        self.assertEqual(phase.recommend(self.model, []), [])

    def test_slot_renumbering_preserves_the_queue(self):
        a = board(True)
        b = copy.deepcopy(a)
        for key in ("units", "mechanics"):
            b[key][0], b[key][4] = b[key][4], b[key][0]
        b.update(active=5, queue=[1, 6])
        for cmd in b["actions"]:
            if cmd[1]:
                cmd[1] = 5
        p, q = phase.recommend(self.model, [a, b])
        for k in p:
            np.testing.assert_allclose(p[k], q[k], atol=1e-6)

    def test_energy_and_kinds_when_some_commands_are_missing(self):
        b = board()
        b["units"][5][9] = 10 / 16
        b["units"][5][11] = 1
        b["mechanics"][5][2] = 0
        b["globals"][2] = 1 / 3
        b["actions"] += [[4, 6, 2, 4, 3], [1, 0, 0, -1, -1]]
        b["cost"] += [1, 0]
        fire = dict(b, actions=b["actions"][:1], cost=[1])
        defend = dict(
            b, side="defence", globals=[0, *b["globals"][1:]], actions=[[3, 2, 1, 2, 6]], cost=[0]
        )
        x = phase.batch([phase.encode(r) for r in (b, fire, defend)])
        self.assertTrue(x["kind_mask"][0].all())
        np.testing.assert_array_equal(x["kind_mask"][1], [0, 0, 0, 1, 0])
        np.testing.assert_array_equal(x["g"][:, 0], [1, 1, 0])
        np.testing.assert_array_equal(x["cost"][0], [1, 1, 1, 1, 1, 1, 0])
        self.assertFalse(x["cost"][2].any())
        self.assertEqual(phase.recommend(self.model, [defend])[0]["priors"], [1.0])

    def test_invalid_phase_or_mismatched_label_is_rejected(self):
        b = board(True)
        for patch in (
            dict(schema="ready"),
            dict(active=0),
            dict(active=5),
            dict(queue=[1]),
            dict(queue=[5, 5]),
            dict(queue=[4]),
            dict(queue=[7]),
            dict(cost=[1, 0, 0]),
            dict(phase="regular"),
            dict(energy=0),
            dict(vehicle_skills=False),
            dict(side="defence"),
            dict(actions=[[3, 1, 2, 5, 3]], cost=[0]),
            dict(actions=[[2, 5, 0, 3, 7]], cost=[0]),
            dict(actions=[[2, 1, 0, 6, 6]], cost=[0]),
            dict(actions=[[1, 0, 0, -1, -1]], cost=[0]),
        ):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                phase.encode(dict(b, **patch))
        with self.assertRaises(ValueError):
            phase.encode(fixture()[0]["input"])

    def test_checkpoint_and_backpropagate(self):
        parent = phase.spatial.SpatialAttack(hierarchical=True, volley_targets=True)
        self.model.initialize(parent)
        torch.testing.assert_close(parent.first.weight, self.model.first.weight)
        samples = [board(), board(True)]
        x = phase.batch([phase.encode(r) for r in samples])
        out = self.model(x)
        (out["policy"][:, 0].sum() + out["stars"][:, 1].sum()).backward()
        for key in ("first", "blocks.0.qkv", "rules", "edge.0", "board.0", "policy.2", "value.2"):
            grad = self.model.get_parameter(key + ".weight").grad
            self.assertTrue(torch.isfinite(grad).all())
            self.assertGreater(grad.abs().sum().item(), 0, key)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "phase.pt"
            torch.save(dict(schema=phase.SCHEMA, model=self.model.state_dict()), path)
            self.assertEqual(
                phase.recommend(phase.load(path), samples), phase.recommend(self.model, samples)
            )
            torch.save(dict(schema=phase.spatial.SCHEMA), path)
            with self.assertRaises(ValueError):
                phase.load(path)
