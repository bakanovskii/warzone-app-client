"""Settled native menus, sampled teacher visits and the CPU defence learner."""

import math
import sys
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import torch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import learner, menu_loss
from tools.ai.raid_flow.store import fingerprint


def example(family="a", scores=(2, 0, 0)):
    def features(i):
        return [float(i)] + [0.0] * 104

    indices = [0, 1, 3, 4, 5]
    target = dict(
        budget=8,
        visits=[7, 0, 0, 0, 1],
        legal=8,
        stock_index=4,
        baseline_index=0,
        selected_index=0,
        source_indices=indices,
        inputs=[features(i) for i in indices],
    )
    # Source 1 is a sampled negative. Source 6 was omitted by the teacher.
    # The teacher's selected source 0 did not reach the native planner menu.
    sources = [5, 1, 6][: len(scores)]
    menu = dict(
        family=family,
        split="train",
        reply=1,
        actions=[dict(action=i) for i in sources],
        sources=sources,
        scores=list(scores),
        inputs=[features(i) for i in sources],
        digests=[fingerprint([family, i]) for i in sources],
    )
    frame = dict(
        reply=1,
        stock=dict(action=5),
        played=dict(action=5),
        legal=8,
        inputs=[0.0] * 135,
        policy_inputs=features(5),
        search_target=target,
    )
    return dict(
        family=family,
        split="train",
        frames=[frame],
        stars=scores[0],
        stop="terminal",
        payout=dict(stars=scores[0]),
        digest=menu["digests"][0],
        attack="actor",
        model="model",
        verified_menu=menu,
    )


def prepare(*games):
    return menu_loss.prepare([[(g, None) for g in games]] * 4, 105, "cpu")


class MenuLossTests(unittest.TestCase):
    def test_tied_winners_group_weights_and_padding(self):
        menus = prepare(example(), example("b", (0, 1)), example("c", (2, 1)))
        self.assertEqual(menus.weights.tolist(), [0.125, 0.125, 0.0625])
        z = torch.tensor([[2.0, 1.0, 3.0], [1.0, 1.0, 50.0], [2.0, 0.0, 50.0]], requires_grad=True)

        def policy(x):
            return z.unsqueeze(-1)

        cost = menus.loss(policy)
        p = z[0].softmax(0)
        expected = (
            -0.125 * (p[1] + p[2]).log() + 0.125 * math.log(2) + 0.0625 * math.log1p(math.exp(2))
        )
        torch.testing.assert_close(cost, expected)
        cost.backward()
        self.assertTrue((z.grad[0, 1:] < 0).all())
        self.assertEqual(z.grad[1:, 2].tolist(), [0, 0])
        menus.measure(policy, "before")
        self.assertEqual(menus.report["top1_before"], 2)
        self.assertEqual(menus.report["stars_before"], 2)

    def test_pool_only_shared_sources_after_inclusion_correction(self):
        first, second = example(), example("b")
        del first["verified_menu"]
        rows = [(first, None), (second, None)]
        groups = menu_loss.overlap(rows, "cpu")
        self.assertEqual([x.tolist() for x in groups], [[6, 9]])
        distribution, _, _, _, _ = learner.tensors(rows, "defence", "cpu")
        p = distribution(lambda x: x[:, :1] * 0)
        pooled = menu_loss.grouped_logp(p, groups)
        expected = torch.tensor([1, 2, 2, 2, 1, 1, 3, 2, 2, 3]) / 8
        torch.testing.assert_close(pooled.exp(), expected)
        self.assertAlmostEqual(float(p[6].exp()), 0.25)
        self.assertEqual(second["frames"][0]["search_target"]["visits"], [7, 0, 0, 0, 1])

    def test_tampering_aliases_and_replay(self):
        for field, value in (
            ("family", "other"),
            ("split", "valid"),
            ("reply", 2),
            ("scores", [1, 0, 0]),
            ("scores", [2, 2, 2]),
            ("scores", [2, None, 0]),
            ("sources", [5, 5, 6]),
            ("sources", [5, 3, 6]),
            ("actions", [0, 1, 2]),
        ):
            game = example()
            game["verified_menu"][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                prepare(game)
        game = example()
        game["verified_menu"]["inputs"][2][0] = 5 + 1e-10
        with self.assertRaisesRegex(ValueError, "float32"):
            prepare(game)
        game = example()
        game["verified_menu"]["inputs"][0][0] = 4
        with self.assertRaisesRegex(ValueError, "stock"):
            prepare(game)
        with self.assertRaisesRegex(ValueError, "replay"):
            menu_loss.prepare([[(example(), None)], [(example(scores=(2, 1)), None)]], 105, "cpu")

    def test_covered_pair_loses_only_its_policy_weight(self):
        game = example()
        a, b, _ = game["verified_menu"]["inputs"]
        pair = dict(
            family="a",
            split="train",
            verified=True,
            better_stars=0,
            worse_stars=2,
            policy_better=b,
            policy_worse=a,
            value_better=[0.0] * 129 + [1.0] + [0.0] * 5,
            value_worse=[1.0] * 135,
        )
        pairs = [pair, dict(pair, family="b")]
        data, audit = learner.contrasts(pairs, {"a", "b"}, "cpu", menus=prepare(game))
        self.assertEqual(data["policy"][1].tolist(), [0, 1])
        self.assertEqual(data["value"][1].tolist(), [0.5, 0.5])
        self.assertEqual(audit["counts"]["policy"], 2)

    def test_full_menu_every_step_keeps_value_and_raw_metrics(self):
        policy = dict(hidden=[dict(weights=[0.1] * 105, bias=1.0, output=0.1)])
        value = dict(
            pvp_head=dict(
                hidden=[dict(weights=[0.0] * 119, bias=1.0, output=[0.0] * 4)],
                output_bias=[0.0] * 4,
            )
        )
        a, b = example(), example("b")
        del b["verified_menu"]
        batches = [[(a, value), (b, value)]] + [[(b, value)]] * 3
        baseline = deepcopy(batches)
        del baseline[0][0][0]["verified_menu"]
        ordinary, _, raw = learner.update(
            (policy, value), "defence", None, baseline, [], set(), "cpu"
        )
        self.assertNotIn("menus", raw)
        with patch.object(
            menu_loss.Menus, "loss", autospec=True, side_effect=menu_loss.Menus.loss
        ) as loss:
            learned, _, stats = learner.update(
                (policy, value), "defence", None, batches, [], set(), "cpu"
            )
        self.assertEqual(loss.call_count, 16)
        self.assertNotEqual(learned[0], ordinary[0])
        self.assertEqual(learned[1], ordinary[1])
        self.assertEqual(stats["menus"]["count"], 1)
        self.assertEqual(stats["menus"]["top1_before"], 1)
        self.assertEqual(stats["menus"]["top1_after"], 1)
        self.assertEqual(stats["batches"][0]["visits"], 16)
        self.assertEqual(a, example())


if __name__ == "__main__":
    unittest.main()
