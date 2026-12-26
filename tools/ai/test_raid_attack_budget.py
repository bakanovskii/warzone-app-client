"""Synthetic CPU checks for settled outcomes and action-budget targets."""

import unittest

import torch
from torch.nn import functional as F

if __package__:
    from . import raid_attack_budget as budget
    from . import raid_attack_phase as phase
    from .test_raid_attack_continuation import batch
    from .test_raid_attack_phase import board
else:
    import raid_attack_budget as budget
    import raid_attack_phase as phase
    from test_raid_attack_continuation import batch
    from test_raid_attack_phase import board


class BudgetTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(47)

    def test_archive_cutoff_is_not_a_terminal_score(self):
        for stars in range(4):
            cut = dict(stop="limit", paid=256, stars=stars)
            archive = dict(cut, stars=None, at_stop=stars)
            self.assertEqual(budget.outcome(cut, 256), (None, stars))
            self.assertEqual(budget.outcome(archive, 256), (None, stars))
            self.assertEqual(budget.outcome(dict(cut, stop="terminal"), 256), (stars, stars))
        surrender = dict(stop="surrender", paid=0, stars=0)
        self.assertEqual(budget.outcome(surrender, 256), (0, 0))

    def test_reject_inconsistent_budget_and_scores(self):
        cut = dict(stop="limit", paid=256, stars=2)
        for limit in (0, -1, True, 256.0, 255, 257):
            with self.subTest(limit=limit), self.assertRaises(ValueError):
                budget.outcome(cut, limit)
        for changes in [
            dict(paid=True),
            dict(paid=-1),
            dict(stars=None),
            dict(stars=4),
            dict(stars=None, at_stop=-1),
            dict(at_stop=3),
            dict(stop="surrender"),
            dict(stop="terminal", stars=None, at_stop=2),
            dict(stop="unknown"),
        ]:
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                budget.outcome(dict(cut, **changes), 256)

    def test_threshold_rejects_out_of_range_labels(self):
        for label in (-2, 4):
            with self.subTest(label=label), self.assertRaises(ValueError):
                budget.threshold_loss(torch.zeros(1, 4), torch.tensor([label]))

    def test_all_three_binary_thresholds_and_mask(self):
        labels = torch.tensor([[0, 3], [2, 1], [-1, 0]])
        logits = torch.randn(3, 2, 4, requires_grad=True)
        loss = budget.threshold_loss(logits, labels)
        valid = labels >= 0
        p = logits[valid].softmax(-1)
        expected = torch.stack(
            [
                F.binary_cross_entropy(p[:, i:].sum(-1), (labels[valid] >= i).float())
                for i in (1, 2, 3)
            ]
        ).mean()
        torch.testing.assert_close(loss, expected)
        (grad,) = torch.autograd.grad(loss, logits)
        (ref,) = torch.autograd.grad(expected, logits)
        torch.testing.assert_close(grad, ref)
        self.assertFalse(grad[~valid].any())

    def test_parent_logits_padding_and_leaf_export(self):
        base = phase.ContinuationAttack(balance_orders=True)
        model = budget.BudgetAttack(balance_orders=True)
        missing, extra = model.load_state_dict(base.state_dict(), strict=False)
        self.assertEqual(set(missing), {"at_budget.weight", "at_budget.bias"})
        self.assertFalse(extra)
        x = batch(board(), board(True))
        out = model(x)
        for name, old in base(x).items():
            self.assertTrue(torch.equal(old, out[name]))
        self.assertEqual(out["at_budget"].shape, out["outcomes"].shape)
        self.assertFalse(out["at_budget"][~x["legal"]].any())
        leaf = phase.attack_value_checkpoint(model, value_trained=True)
        worker = phase.PhaseAttack(balance_orders=True)
        worker.load_state_dict(leaf["model"])
        torch.testing.assert_close(worker(x)["stars"], out["stars"])

    def test_cutoff_trains_only_budget_head_and_shared_features(self):
        model = budget.BudgetAttack()
        x = batch(board())
        actions = torch.tensor([[1, 3]])
        absent = torch.tensor([[-1, -1]])
        losses = budget.paired_losses(model(x), actions, absent, torch.tensor([[0, 3]]))
        for name in ("future", "state", "preference", "policy"):
            self.assertEqual(losses[name].item(), 0)
        sum(losses.values()).backward()
        for name in ("at_budget", "continuation.0", "edge.0"):
            grad = model.get_parameter(name + ".weight").grad
            self.assertTrue(grad.isfinite().all() and grad.any(), name)
        for name in ("outcomes", "value.2", "preference", "policy.2"):
            grad = model.get_parameter(name + ".weight").grad
            self.assertTrue(grad is None or not grad.any(), name)

    def test_each_finished_side_survives_without_inventing_a_pair(self):
        # The third row is one command, with the unused slot masked.
        model = budget.BudgetAttack()
        out = model(batch(board(), board(), board()))
        actions = torch.tensor([[3, 1], [1, 3], [2, 2]])
        final = torch.tensor([[0, -1], [-1, 3], [2, -1]])
        at_stop = torch.tensor([[0, 3], [0, 3], [2, -1]])
        for t in out.values():
            t.retain_grad()
        losses = budget.paired_losses(out, actions, final, at_stop)
        truth = torch.tensor([0, 3, 2])
        selected = out["outcomes"][[0, 1, 2], [3, 3, 2]]
        torch.testing.assert_close(losses["future"], F.cross_entropy(selected, truth))
        torch.testing.assert_close(losses["state"], F.cross_entropy(out["stars"], truth))
        self.assertEqual(losses["preference"].item(), 0)
        self.assertEqual(losses["policy"].item(), 0)
        sum(losses.values()).backward()
        self.assertTrue(out["stars"].grad.any(-1).all())
        self.assertFalse(out["policy"].grad.any())
        self.assertFalse(out["preference"].grad.any())
        for key, labels in (("outcomes", final), ("at_budget", at_stop)):
            expected = torch.zeros_like(out["policy"], dtype=torch.bool)
            i, j = torch.where(labels >= 0)
            expected[i, actions[i, j]] = True
            self.assertTrue(torch.equal(expected, out[key].grad.any(-1)), key)

    def test_complete_pairs_learn_in_both_directions(self):
        model = budget.BudgetAttack()
        out = model(batch(board(), board()))
        actions = torch.tensor([[2, 1], [2, 1]])
        final = torch.tensor([[2, 0], [0, 2]])
        losses = budget.paired_losses(out, actions, final, final)
        for key in ("policy", "preference"):
            (grad,) = torch.autograd.grad(losses[key], out[key])
            self.assertLess(grad[0, 2], 0)
            self.assertGreater(grad[0, 1], 0)
            self.assertLess(grad[1, 1], 0)
            self.assertGreater(grad[1, 2], 0)

    def test_no_targets_gives_finite_zero_losses(self):
        model = budget.BudgetAttack()
        out = model(batch(board()))
        empty = torch.tensor([[-1, -1]])
        losses = budget.paired_losses(out, torch.tensor([[1, 1]]), empty, empty)
        for key, value in losses.items():
            self.assertEqual(value.item(), 0, key)
        sum(losses.values()).backward()
        for name, param in model.named_parameters():
            self.assertTrue(param.grad is None or not param.grad.any(), name)


if __name__ == "__main__":
    unittest.main()
