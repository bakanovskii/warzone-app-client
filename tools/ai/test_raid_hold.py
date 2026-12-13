"""Contracts for the first-star defence objective."""

import unittest

import torch
from train_raid_hold import costs, export, objective, pack, pairs, parameters, predict


def row(f="a", split="train", scores=(1, 0), **changes):
    base = dict(
        family=f,
        split=split,
        x=[[float(i)] * 135 for i in range(len(scores))],
        y=list(scores),
        terminal=[None] * len(scores),
    )
    return base | changes


def model():
    return dict(
        center=[0.0] * 151,
        scale=[1.0] * 151,
        hidden=dict(weights=[[0.0] * 151], bias=[0.0]),
        weights=[[0.0] for _ in range(4)],
        bias=[0.0] * 4,
    )


class HoldTests(unittest.TestCase):
    def test_payout_scale(self):
        self.assertEqual(costs(0), [0, 1, 2, 3])
        self.assertEqual(costs(6), [0, 7 / 3, 8 / 3, 3])
        for bad in (-1, float("nan"), 101):
            with self.assertRaises(ValueError):
                costs(bad)

    def test_all_unordered_distinct_pairs_even_when_reference_missing(self):
        r = row(scores=(None, 1, 0, 2))
        reverse = {k: v[::-1] if isinstance(v, list) else v for k, v in r.items()}
        a = list(pairs([r, reverse]))
        self.assertEqual([x[3] for x in a], [(1, 0), (1, 2), (0, 2)])
        self.assertFalse(list(pairs([row(x=[[1.0] * 135] * 2)])))

    def test_bad_rows(self):
        for bad in (
            row(split="valid"),
            row(split="test"),
            row(scores=(True, 1)),
            row(terminal=[0, None]),
            row(terminal=[None]),
            row(x=[[1.0] * 134] * 2),
        ):
            with self.assertRaises(ValueError):
                list(pairs([row(), bad]))

    def test_balanced_flips_and_nonflips(self):
        entries = [r[1:] for r in pairs([row(scores=(0, 1, 2)), row("b"), row("c", scores=(2, 3))])]
        b = pack(entries, model(), "cpu", 6.0)
        torch.testing.assert_close(b["focus"], torch.tensor([0.25, 0.25, 0.0, 0.5, 0.0]))
        torch.testing.assert_close(b["weight"], torch.tensor([1 / 9] * 3 + [1 / 3] * 2))

    def test_attackers_share_each_family_and_flip_subset(self):
        a = row(attack="old", scores=(0, 1, 2))
        b = row(attack="new", scores=(0, 1))
        c = row("other", attack="new", scores=(2, 1))
        entries = [r[1:] for r in pairs([a, b, b, c], balance_attackers=True)]
        batch = pack(entries, model(), "cpu", 6.0)
        torch.testing.assert_close(batch["weight"], torch.tensor([1 / 12] * 3 + [0.25, 0.5]))
        torch.testing.assert_close(batch["focus"], torch.tensor([0.25, 0.25, 0, 0.5, 0]))
        self.assertEqual(len(list(pairs([a, b, b, c]))), 4)

    def test_attacker_label_cannot_bypass_family_split(self):
        for bad in [row(), row(attack=" "), row(split="valid", attack="new")]:
            with self.assertRaises(ValueError):
                list(pairs([row(attack="old"), bad], balance_attackers=True))

    def test_terminal_costs_override_predictions(self):
        r = row(scores=(0, 1), terminal=[0, 1])
        b = pack([next(pairs([r]))[1:]], model(), "cpu", 6.0)
        net = parameters(model(), "cpu")
        b["parent"] = predict(net, b).detach()
        loss, kl, d = objective(net, b)
        self.assertAlmostEqual(d.item(), 7 / 3, places=6)
        self.assertEqual(kl.item(), 0.0)
        loss.backward()
        self.assertTrue(all(t.grad.isfinite().all() for t in net))
        self.assertEqual(export(net, model()), model())

    def test_preserve_parent_history_contract(self):
        m = model()
        m["hidden"]["weights"][0][-1] = 1.0
        with self.assertRaises(ValueError):
            parameters(m, "cpu")

    def test_decision_history_shared_with_all_options(self):
        a = row(history=[1.0] * 16)
        b = row(history=[2.0] * 16)
        self.assertEqual(len(list(pairs([a, b]))), 1)
        items = [r[1:] for r in pairs([a, b, b], history=True)]
        batch = pack(items, model(), "cpu", 6.0)
        self.assertEqual(batch["x"].shape, (2, 2, 151))
        for i in range(2):
            torch.testing.assert_close(batch["x"][i, :, 135:], torch.full((2, 16), i + 1.0))
        for bad in (None, [0.0] * 15, [float("inf")] * 16, [True] * 16):
            with self.assertRaises(ValueError):
                list(pairs([row(history=bad)], history=True))

    def test_history_only_keeps_the_exact_original_board_weights(self):
        parent = model()
        parent["hidden"]["weights"][0][0] = 1.0000000001
        parent["hidden"]["bias"][0] = 0.1
        parent["weights"][0][0] = 0.5
        inputs = row(history=[1.0] * 16)
        batch = pack([next(pairs([inputs], history=True))[1:]], parent, "cpu", 6.0)
        net = parameters(parent, "cpu", mode="history")
        joint = parameters(parent, "cpu", mode="joint")
        torch.testing.assert_close(predict(net, batch), predict(joint, batch))
        opt = torch.optim.Adam(net, lr=0.01)
        predict(net, batch)[0, 0, 0].backward()
        self.assertFalse(net[0].grad[:, :135].any())
        self.assertTrue(net[0].grad[:, 135:].any())
        opt.step()
        updated = export(net, parent, mode="history")
        self.assertTrue(any(updated["hidden"]["weights"][0][135:]))
        updated["hidden"]["weights"][0][135:] = [0.0] * 16
        self.assertEqual(updated, parent)


if __name__ == "__main__":
    unittest.main()
