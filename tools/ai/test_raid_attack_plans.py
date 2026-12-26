"""Plan proposals and move/fire calibration on synthetic native menus."""

import hashlib
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_mode as mode
    from . import raid_attack_plans as plans
    from .test_raid_attack_phase import board
else:
    import raid_attack_mode as mode
    import raid_attack_plans as plans
    from test_raid_attack_phase import board


def opening():
    b = board()
    b["energy"] = 0
    b["globals"][1] = 0
    b["actions"].extend([[2, 5, 0, 3, 7], [2, 6, 0, 1, 1], [2, 5, 0, 5, 7], [3, 5, 2, 5, 3]])
    b["cost"] += [1] * 4
    return dict(input=b, family="test", origin_fire=[0], move_fire=[1, 3, 5, 6, 7])


class OpeningTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        self.root = opening()
        self.p = np.array([3, 50, 5, 10, 1, 8, 11, 7, 5]) / 100
        self.s = np.array([0, 5, 6, 0, 0, 0])

    def test_select_by_actor_then_cell_and_group_by_target(self):
        r = plans.select(self.root, self.p, self.s)
        self.assertEqual(r["shots"], [2, 8])
        # Slot 1 already shoots. Slot 5 has more mass than 6 across two cells.
        self.assertEqual(r["moves"][:2], [5, 6])
        self.assertEqual(r["moves"][2], 7)
        self.assertEqual(r, plans.select(self.root, self.p, self.s))
        self.assertEqual(
            plans.select(dict(self.root, move_fire=[6]), self.p, self.s)["moves"], [6, None, None]
        )

    def test_separate_native_charge_and_stationary_shot(self):
        b = self.root["input"]
        b["units"][4][11] = 1
        b["actions"][8] = [4, 5, 2, 3, 7]
        b["actions"].extend([[4, 5, 3, 3, 7], [4, 5, 2, 5, 7], [4, 6, 3, 3, 7]])
        b["cost"] += [1] * 3
        self.assertEqual(plans.charge_for_move(b, 5, self.s), 9)
        self.assertEqual(plans.charge_for_move(b, 5, self.s * 0), 8)
        self.assertEqual(plans.charge_for_move(b, 7, self.s), 10)
        self.assertIsNone(plans.charge_for_move(b, 1, self.s))
        with self.assertRaises(ValueError):
            plans.charge_for_move(b, 8, self.s)
        r = plans.select(self.root, np.r_[self.p, 0, 0, 0], self.s)
        self.assertEqual(r["moves"], [6, 1, 3])
        self.assertEqual(r["shots"], [2, 0])
        policy = plans.phase.PhaseAttack().eval()
        teacher = plans.human.HumanAttack().eval()
        (result,) = plans.propose(policy, teacher, [self.root])
        self.assertEqual(len(result["charges"]), 1)
        pair = result["charges"][0]
        u, v = [b["actions"][pair[k]] for k in ("move", "charge")]
        self.assertEqual((u[0], v[0]), (2, 4))
        self.assertEqual((u[1], u[3:]), (v[1], v[3:]))
        self.assertFalse(set(result["proposal"]["moves"]) & {5, 7})
        self.assertEqual(plans.propose(policy, teacher, []), [])

    def test_charge_select_target_before_landing(self):
        b = self.root["input"]
        b["units"][4][11] = 1
        b["actions"] = [
            [4, 5, 2, 4, 3],
            [4, 5, 2, 5, 2],
            [4, 5, 3, 6, 6],
            [4, 5, 3, 6, 5],
            [4, 6, 2, 5, 4],
        ]
        p = [0.6, 0.2, 0.05, 0.10, 0.05]
        self.assertEqual(plans.target_first_charges(b, p, self.s), {5: 3, 6: 4})
        self.assertEqual(plans.target_first_charges(b, [0.2] * 5, self.s * 0), {5: 0, 6: 4})
        b["actions"][0][2] = 0
        with self.assertRaises(ValueError):
            plans.target_first_charges(b, p, self.s)

    def test_prior_never_replaces_stop_or_duplicate_target(self):
        p = dict(proposal=plans.select(self.root, self.p, self.s), prefers_move=False, top_target=3)
        a = self.root["input"]["actions"]
        self.assertEqual(plans.prior_choice(a[0], p), "shot")
        self.assertEqual(plans.prior_choice(a[2], p), "stock")
        self.assertEqual(plans.prior_choice(a[1], p), "shot")
        p["prefers_move"] = True
        self.assertEqual(plans.prior_choice(a[0], p), "plan")
        self.assertEqual(plans.prior_choice(a[4], p), "stock")
        self.assertEqual(plans.prior_choice([1, 0, 0, -1, -1], p), "stock")
        p["proposal"]["moves"] = [None] * 3
        self.assertEqual(plans.prior_choice(a[0], p), "stock")

    def test_invalid_native_mask_or_prediction(self):
        for bad in (
            dict(move_fire=[0]),
            dict(move_fire=[1, 1]),
            dict(origin_fire=[-1]),
            dict(move_fire=[True]),
        ):
            with self.assertRaises(ValueError):
                plans.select(dict(self.root, **bad), self.p, self.s)
        for p in (self.p * 2, self.p[:-1], self.p * np.nan):
            with self.assertRaises(ValueError):
                plans.select(self.root, p, self.s)
        with self.assertRaises(ValueError):
            plans.select(self.root, self.p, self.s[:-1])
        self.root["input"]["energy"] = 1
        with self.assertRaises(ValueError):
            plans.select(self.root, self.p, self.s)


class ModeTests(unittest.TestCase):
    def setUp(self):
        torch.set_num_threads(1)
        torch.manual_seed(55)
        self.policy = plans.human.HumanAttack().eval().requires_grad_(False)
        b = opening()["input"]
        self.items = [plans.human.observation(b, i) for i in [0, 1, 5, 6]]

    def test_frozen_features_ignore_conditional_labels(self):
        x, both = mode.extract(self.policy, self.items)
        self.assertTrue(both.all())
        torch.testing.assert_close(x, x[:1].expand_as(x))
        self.assertFalse(x.requires_grad)
        for linear in (False, True):
            head = mode.ModeHead(linear=linear)
            head.normalize_from(x)
            torch.testing.assert_close(head(x), x[:, 0])
            head(x).sum().backward()
            self.assertTrue(all(p.grad.isfinite().all() for p in head.parameters()))
            with self.assertRaises(ValueError):
                head.normalize_from(x[:0])
        with self.assertRaises(ValueError):
            mode.extract(self.policy.train(), self.items)
        with self.assertRaises(ValueError):
            mode.extract(self.policy.eval().requires_grad_(True), self.items)

    def test_only_legal_modes(self):
        b = opening()["input"]
        single = [plans.human.observation(dict(b, actions=[a])) for a in b["actions"][:2]]
        head = mode.ModeHead().eval()
        prob = mode.move_probability(self.policy, head, single + self.items[:1])
        self.assertEqual(prob[:2].tolist(), [0, 1])
        x, _ = mode.extract(self.policy, self.items[:1])
        torch.testing.assert_close(prob[2:], x[:, 0].sigmoid())
        with self.assertRaises(ValueError):
            mode.move_probability(
                self.policy, head, [plans.human.observation(dict(b, actions=[[0, 0, 0, -1, -1]]))]
            )

    def test_checkpoint_compares_parent_and_validates_normalization(self):
        with tempfile.TemporaryDirectory() as tmp:
            a, b = Path(tmp) / "policy.pt", Path(tmp) / "mode.pt"
            torch.save(dict(schema=plans.human.SCHEMA, model=self.policy.state_dict()), a)
            head = mode.ModeHead(linear=True).eval()
            saved = dict(
                schema=mode.SCHEMA,
                parent=hashlib.sha256(a.read_bytes()).hexdigest(),
                linear=True,
                model=head.state_dict(),
            )
            torch.save(saved, b)
            policy, new = mode.load(a, b)
            torch.testing.assert_close(
                mode.move_probability(policy, new, self.items),
                mode.move_probability(self.policy, head, self.items),
            )
            for bad in (dict(parent="wrong"), dict(schema="other"), dict(linear=0)):
                torch.save(dict(saved, **bad), b)
                with self.assertRaises(ValueError):
                    mode.load(a, b)
            saved["model"]["scale"][0] = 0
            torch.save(saved, b)
            with self.assertRaises(ValueError):
                mode.load(a, b)


if __name__ == "__main__":
    unittest.main()
