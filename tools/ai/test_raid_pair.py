import unittest

import torch
from raid_pair import RaidPair, choose_pair, pair_inputs, pair_targets


class PairTests(unittest.TestCase):
    def setUp(self):
        self.x = torch.arange(621.0).reshape(1, 3, 207)
        self.stock = torch.tensor([[False, False, True]])
        self.costs = torch.tensor([[0.5, 0.75, 1.5]])
        self.real = torch.ones_like(self.stock)
        self.term = torch.full((1, 3), -1)

    def test_feature_order_and_adjusted_cost(self):
        features = pair_inputs(self.x, self.stock, self.costs)
        self.assertEqual(list(features.shape), [1, 3, 624])
        torch.testing.assert_close(features[0, 2, :207], self.x[0, 2])
        torch.testing.assert_close(features[0, 2, 207:414], self.x[0, 0])
        torch.testing.assert_close(features[0, 2, 414:621], self.x[0, 2] - self.x[0, 0])
        self.assertEqual(features[0, 2, -3:].tolist(), [1.0, 0.0, 1.0])
        self.assertEqual(features[0, 1, -3:].tolist(), [0.0, 0.0, 0.25])
        with self.assertRaises(ValueError):
            pair_inputs(self.x, self.stock, self.costs[:, 1:])

    def test_masks_and_both_labels(self):
        y = torch.tensor([[0, 1, 0, -1], [1, 0, 3, -2], [-1, 0, -1, 2]])
        t, mask = pair_targets(y)
        self.assertEqual(t[:, 1].tolist(), [[0, 1], [1, 0], [0, 0]])
        self.assertEqual(int(mask.sum()), 4)
        self.assertFalse(mask[:, 0].any())
        self.assertFalse(mask[2].any())
        self.assertFalse(mask[:, 3].any())

    def test_stock_tie_guard_and_terminal(self):
        logits = torch.zeros(1, 3, 2)

        def pick(threshold):
            return choose_pair(logits, self.real, self.term, self.stock, threshold, 1).item()

        self.assertEqual(pick(0), 0)
        self.assertEqual(pick(-0.2), 2)
        self.term[0, 2] = 3
        self.assertEqual(pick(-0.2), 1)
        self.real[0, 1] = False
        self.assertEqual(pick(-0.2), 0)
        self.real[0, 1] = True
        self.term[0, 0] = 0
        self.assertEqual(pick(-0.2), 0)

    def test_saturated_alternatives_and_independent_heads(self):
        logits = torch.tensor([[[30.0, 0.0], [26.0, 0.0], [21.0, 0.0]]])
        choice = choose_pair(logits, self.real, self.term, self.stock, 0.0, 1.0)
        self.assertEqual(choice.item(), 1)
        self.assertEqual(choose_pair(logits, self.real, self.term, self.stock, 0.0, 2.0).item(), 0)

    def test_export_and_bad_weights(self):
        model = RaidPair()
        parent = {"format": "warzone-history-value-v1"}
        norm = torch.zeros(207), torch.ones(207)
        ck = model.checkpoint(parent, norm, threshold=0, risk=1)
        self.assertEqual(ck["format"], "warzone-history-value-v4")
        self.assertEqual(len(ck["pair"]["hidden"]["weights"][0]), 624)
        self.assertNotIn("pair", parent)
        with torch.no_grad():
            model.middle.bias[1] = torch.inf
        with self.assertRaises(ValueError):
            model.checkpoint(parent, norm, threshold=0, risk=1)
