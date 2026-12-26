"""Offline tests of policy feature collisions on sampled action menus."""

import math
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow.aliasing import MenuAliases


class TestMenuAliases(unittest.TestCase):
    def test_float32_alias_hits_do_not_depend_on_command_order(self):
        x = [[1.0, -0.0], [1 + 1e-10, 0.0], [2, 0.0]]
        a = MenuAliases()
        a.add(x, [7, 1, 4], 1, 0, 2)
        b = MenuAliases()
        b.add(x, [1, 7, 4], 1, 0, 2)
        self.assertEqual(a.report(), b.report())
        r = a.report()
        self.assertEqual(r["ambiguous_leaders"], 1)
        self.assertEqual((r["before_min"], r["before_max"]), (0, 1))
        self.assertEqual((r["after_min"], r["after_max"]), (0, 0))
        self.assertGreater(r["visited_kl_floor"], 0)
        self.assertEqual(r["corrected_kl_floor"], r["visited_kl_floor"])

    def test_menus_are_independent_and_equal_targets_stay_unambiguous(self):
        a = MenuAliases()
        a.add([[1], [1], [2]], [5, 5, 1], 1, 0, 1)
        a.add([[1], [2], [1]], [0, 9, 0], 0.1, 1, 0)
        a.add([[1], [2]], [3, 7], 1, 0, 1)
        r = a.report()
        self.assertEqual((r["menus"], r["repeated"], r["ambiguous"]), (3, 2, 0))
        self.assertEqual((r["before_min"], r["before_max"]), (2, 2))
        self.assertEqual((r["after_min"], r["after_max"]), (2, 2))
        self.assertEqual(r["corrected_kl_floor"], 0)

    def test_negative_alias_can_limit_fit_without_changing_leader(self):
        a = MenuAliases()
        a.add([[1], [1], [2]], [1, 0, 9], 0.25, 2, 2)
        a.add([[3], [4]], [3, 2], 1, 0, 1)
        r = a.report()
        self.assertEqual((r["ambiguous"], r["ambiguous_leaders"], r["mixed_zero"]), (1, 0, 1))
        self.assertEqual(r["visited_kl_floor"], 0)
        self.assertAlmostEqual(r["corrected_kl_floor"], math.log(5) / 20)

    def test_kl_floor_is_attained_by_group_logits_in_the_live_learner(self):
        import torch

        from tools.ai import train_raid_line_value
        from tools.ai.raid_flow import learner

        x, y = [[1, 0], [1, 0], [1, 0], [0, 1]], [3, 1, 0, 4]
        a = MenuAliases()
        a.add(x, y, 0.25, 0, 3)
        with (
            patch.object(learner, "validate_games", return_value=([], [("f", x, y, 0.25)])),
            patch.object(learner.reanalysis, "focus_weights", return_value=([1], {})),
            patch.object(train_raid_line_value, "examples", return_value=(([], [], []), None, {})),
        ):
            logp, target, weights, _, _ = learner.tensors([], "attack", "cpu")
        # Two positive rows and one zero at inclusion 1/4 carry multiplicity six.
        score = torch.tensor([math.log(0.5 / 6), math.log(0.5)], requires_grad=True)
        log_prob = logp(lambda z: z @ score)
        positive = target > 0
        kl = weights[positive] @ (target[positive] * (target[positive].log() - log_prob[positive]))
        self.assertAlmostEqual(kl.item(), a.report()["corrected_kl_floor"], places=6)
        kl.backward()
        self.assertLess(float(score.grad.abs().max()), 1e-6)

    def test_invalid_inputs_are_rejected_before_updating_totals(self):
        a = MenuAliases()
        for inputs, visits, inclusion, i in (
            ([[1], [2]], [1, 0], 0, 0),
            ([[1], [2]], [1, 0], 1, 2),
            ([[1], [2]], [0, 0], 1, 0),
            ([[math.inf], [2]], [1, 0], 1, 0),
        ):
            with self.assertRaises(ValueError):
                a.add(inputs, visits, inclusion, i, 0)
        self.assertEqual(a.report()["menus"], 0)


if __name__ == "__main__":
    unittest.main()
