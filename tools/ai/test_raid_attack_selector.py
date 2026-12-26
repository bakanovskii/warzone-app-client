"""CPU checks for the native attack controller's differentiable selection rule."""

import math
import unittest

import torch
from torch.nn import functional as F

if __package__:
    from . import raid_attack_selector as selector
else:
    import raid_attack_selector as selector


def candidate(index, visits=4, q=0.0):
    return dict(index=index, visits=visits, q=q)


def heads(batch, width):
    return {
        "policy": torch.randn(batch, width, requires_grad=True),
        "preference": torch.randn(batch, width, requires_grad=True),
        "outcomes": torch.randn(batch, width, 4, requires_grad=True),
    }


def controller(scores, menus):
    """Scalar reference with float32 gaps and Python float comparisons."""
    probs = scores["outcomes"].softmax(-1)
    utility = probs @ probs.new_tensor([-1.0, 0.25, 0.60, 1.0])
    rows = torch.stack([scores["preference"], utility, scores["policy"]], -1).detach().numpy()
    selections, margins = [], []
    for row, options in zip(rows, menus, strict=True):
        base = options[0]
        j = base["index"]
        picked, best = j, 0.0
        values = [best]
        for c in options[1:]:
            k = c["index"]
            p, u, prior_gap = map(float, row[k] - row[j])
            evidence = 0.55 * math.tanh(p) + 1.4 * u + 0.06 * math.tanh(prior_gap)
            required = (
                0.08
                + 0.08 * max(0.0, math.log(base["visits"] / c["visits"]))
                + 0.35 * max(0.0, base["q"] - c["q"])
            )
            margin = evidence - required
            values.append(margin)
            if margin > best:
                picked, best = k, margin
        selections.append(picked)
        margins.append(values)
    return selections, margins


class SelectorTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(47)

    def test_controller_parity_on_ragged_native_indices(self):
        scores = heads(48, 23)
        menus = [
            [
                candidate(j, 1 + (j + i) % 12, 0.1 * (j % 7 - 3))
                for j in torch.randperm(23)[: 2 + i % 4].tolist()
            ]
            for i in range(48)
        ]
        expected, reference = controller(scores, menus)
        ids, margins = selector.margins(scores, menus)
        self.assertEqual(selector.select(ids, margins).tolist(), expected)
        self.assertEqual(margins.dtype, torch.float64)
        self.assertEqual(ids.shape, (48, 5))
        for i, row in enumerate(reference):
            n = len(row)
            self.assertEqual(ids[i, :n].tolist(), [c["index"] for c in menus[i]])
            self.assertTrue((ids[i, n:] == ids[i, 0]).all())
            self.assertTrue(margins[i, n:].isneginf().all())
            torch.testing.assert_close(margins[i, :n], margins.new_tensor(row), rtol=0, atol=1e-14)

    def test_native_and_first_alternative_win_exact_ties(self):
        ids = torch.tensor([[5, 0, 1], [6, 4, 2]])
        margins = torch.tensor([[0.0, 0.0, -math.inf], [0.0, 0.4, 0.4]])
        self.assertEqual(selector.select(ids, margins).tolist(), [5, 4])

    def test_pair_loss_and_gradients_use_only_executable_settled_pairs(self):
        scores = heads(7, 8)
        menus = [[candidate(5), candidate(1)] for _ in range(7)]
        menus[0].append(candidate(2))
        ids, margins = selector.margins(scores, menus)
        actions = torch.tensor([[1, 2], [5, 1], [1, 5], [5, 7], [5, 5], [0, 1], [1, 5]])
        targets = torch.tensor([[3, 0], [1, 3], [0, 0], [3, 2], [2, 1], [0, 1], [-1, 2]])
        loss, eligible = selector.pair_loss(ids, margins, actions, targets)
        self.assertEqual(eligible.tolist(), [True, True, False, False, False, False, False])
        expected = (
            F.softplus(margins[0, 2] - margins[0, 1]) + F.softplus(margins[1, 0] - margins[1, 1])
        ) / 2
        torch.testing.assert_close(loss, expected)
        # Reversing the executed pair preserves the training signal.
        rev, same = selector.pair_loss(ids, margins, actions.flip(1), targets.flip(1))
        torch.testing.assert_close(rev, loss)
        self.assertTrue(torch.equal(same, eligible))
        margins.retain_grad()
        loss.backward()
        self.assertLess(float(margins.grad[0, 1]), 0)
        self.assertGreater(float(margins.grad[0, 2]), 0)
        self.assertGreater(float(margins.grad[1, 0]), 0)
        self.assertLess(float(margins.grad[1, 1]), 0)
        for head in scores.values():
            self.assertTrue(head.grad.isfinite().all())
            self.assertFalse(head.grad[~eligible].any())
            self.assertTrue(head.grad[eligible].flatten(1).abs().sum(1).gt(0).all())
            self.assertFalse(head.grad[:, [0, 3, 4, 6, 7]].any())

    def test_empty_or_masked_pairs_produce_differentiable_zero(self):
        for width in (0, 2):
            ids = torch.tensor([[4, 6], [1, 3], [7, 8]])[:, :width]
            values = torch.tensor(
                [[0.0, -math.inf], [-math.inf, -math.inf], [0, 1]], requires_grad=True
            )
            actions = torch.tensor([[4, 6], [1, 3], [8, 999]])
            targets = torch.tensor([[1, 0], [2, 3], [3, 0]])
            loss, mask = selector.pair_loss(ids, values[:, :width], actions, targets)
            self.assertFalse(mask.any())
            self.assertEqual(loss.item(), 0)
            loss.backward()
            self.assertTrue(torch.equal(values.grad, torch.zeros_like(values)))

    def test_invalid_menus_and_masked_candidates(self):
        scores = heads(1, 4)
        for bad in [
            candidate(0),
            candidate(4),
            candidate(-1),
            candidate(True),
            candidate(1, 0),
            candidate(1, 1.5),
            candidate(1, q=math.nan),
            candidate(1, q=math.inf),
        ]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                selector.margins(scores, [[candidate(0), bad]])
        for menus in ([], [[]], [[candidate(0)]]):
            with self.assertRaises(ValueError):
                selector.margins(scores, menus)
        menus = [[candidate(1), candidate(2)]]
        for head in ["policy", "preference", "outcomes"]:
            bad = heads(1, 4)
            with torch.no_grad():
                bad[head][0, 2] = math.nan if head == "outcomes" else torch.finfo(torch.float32).min
            with self.assertRaises(ValueError):
                selector.margins(bad, menus)

    def test_reject_invalid_targets_and_nonfinite_margins(self):
        ids = torch.tensor([[3, 4]])
        margins = torch.tensor([[0.0, 0.2]])
        for bad in [torch.tensor([[0, -2]]), torch.tensor([[4, 1]]), ids.float(), ids[:, :1]]:
            with self.assertRaises(ValueError):
                selector.pair_loss(ids, margins, ids, bad)
        for val in (math.inf, math.nan):
            bad = torch.tensor([[0.0, val]])
            with self.assertRaises(ValueError):
                selector.select(ids, bad)
            with self.assertRaises(ValueError):
                selector.pair_loss(ids, bad, ids, torch.tensor([[0, 1]]))


if __name__ == "__main__":
    unittest.main()
