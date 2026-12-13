import copy
import math
import unittest

import torch
from raid_attention import RaidAttention, relative_inputs


class AttentionTests(unittest.TestCase):
    def setUp(self):
        torch.manual_seed(7)
        self.model = RaidAttention().double()
        self.local = torch.rand(2, 3, 56, dtype=torch.float64)
        self.tokens = torch.rand(2, 7, 24, dtype=torch.float64)
        self.mask = torch.tensor([[True] * 4 + [False] * 3, [True] * 7])

    def test_exact_parent_at_initialization_and_nonzero_gradient(self):
        y = self.model(self.local, self.tokens, self.mask)
        self.assertEqual(y.count_nonzero(), 0)
        y.sum().backward()
        self.assertGreater(self.model.out.weight.grad.abs().max(), 0)

    def test_unpadded_per_command_reference_and_permutation(self):
        net = self.model
        with torch.no_grad():
            net.out.weight.normal_()
        y = net(self.local, self.tokens, self.mask)
        for i in range(2):
            for j in range(3):
                local = self.local[i, j]
                tokens = self.tokens[i, self.mask[i]]
                rows = []
                for token in tokens:
                    dx, dy = ((token[:2] - local[28:30]) * 8).tolist()
                    d = max(abs(dx), abs(dy))
                    rows.append(
                        token.tolist()
                        + [
                            dx,
                            dy,
                            abs(dx),
                            abs(dy),
                            d,
                            1 / (1 + 16 * d),
                            float(d <= 3 / 16),
                            float(d == 0),
                        ]
                    )
                x = torch.tensor(rows, dtype=torch.float64)
                q = net.query(local)
                contexts = []
                for start in [0, 8]:
                    head = slice(start, start + 8)
                    raw = net.key(x)[:, head] @ q[head] / math.sqrt(8)
                    contexts.append(raw.softmax(0) @ net.value(x)[:, head])
                torch.testing.assert_close(y[i, j], net.out(torch.cat(contexts)))
        order = torch.randperm(7)
        torch.testing.assert_close(y, net(self.local, self.tokens[:, order], self.mask[:, order]))
        self.tokens[~self.mask] = 100
        torch.testing.assert_close(y, net(self.local, self.tokens, self.mask))

    def test_relative_distance_in_cells_and_head_initialization(self):
        local = torch.zeros(1, 1, 56)
        tokens = torch.zeros(1, 3, 24)
        tokens[0, :, 0] = torch.tensor([0, 3, 4]) / 128
        rel = relative_inputs(local, tokens)[0, 0]
        self.assertEqual(rel[:, 6].tolist(), [1, 1, 0])
        self.assertEqual(rel[:, 7].tolist(), [1, 0, 0])
        self.assertEqual(rel[1, 5], 0.25)

    def test_missing_board_cannot_broadcast_or_produce_nan(self):
        for mask in (self.mask[:1], self.mask.float(), self.mask[:, :-1]):
            with self.assertRaises(ValueError):
                self.model(self.local, self.tokens, mask)
        self.mask[0].zero_()
        with self.assertRaises(ValueError):
            self.model(self.local, self.tokens, self.mask)
        with self.assertRaises(ValueError):
            self.model(self.local, self.tokens[:1], self.mask[:1])

    def test_checkpoint_preserves_original_and_handles_nonfinite(self):
        parent = dict(
            format="warzone-history-value-v1",
            center=[0.0] * 151,
            scale=[1.0] * 151,
            hidden=dict(weights=[[0.0] * 151]),
        )
        saved = copy.deepcopy(parent)
        v3 = self.model.checkpoint(parent)
        self.assertEqual(parent, saved)
        self.assertEqual(v3["format"], "warzone-history-value-v3")
        self.assertEqual(len(v3["hidden"]["weights"][0]), 207)
        self.assertEqual(len(v3["attention"]["query"]["weights"][0]), 56)
        with self.assertRaises(ValueError):
            self.model.checkpoint(v3)
        with self.assertRaises(ValueError):
            self.model.checkpoint(parent, float("nan"))
