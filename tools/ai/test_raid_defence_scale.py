"""Exercise a defence retry and the next ordinary update on CPU."""

import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import torch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import learner
from tools.ai.raid_flow.store import Store, encode
from tools.ai.train_raid_league_attack import FORMAT


class DefenceScaleTests(unittest.TestCase):
    def test_scale_requires_defence_and_excludes_comparison(self):
        args = (None, [], [], set())
        for scale in (None, True, "0.5", 0, -0.5, 1.1, float("nan"), float("inf")):
            with self.subTest(scale=scale), self.assertRaisesRegex(ValueError, "defence scale"):
                learner.update([], "defence", *args, "cpu", defence_scale=scale)
        with self.assertRaisesRegex(ValueError, "Only defence"):
            learner.update([], "attack", *args, "cpu", defence_scale=0.5)
        comparison = dict(policy_contrast=1, branch_mix=0)
        with self.assertRaisesRegex(ValueError, "compare_defence"):
            learner.Learner(None, compare_defence=comparison)(*args, defence_scale=0.5)

    def test_retry_uses_the_same_parent_and_resumes_at_nominal_rates(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        store = Store(tmp.name)

        def policy(width):
            return dict(hidden=[dict(weights=[0.1] * width, bias=1.0, output=0.1)])

        attack = dict(policy(116), format=FORMAT, training_battles=1)
        value = dict(
            pvp_head=dict(
                hidden=[dict(weights=[0.0] * 119, bias=1.0, output=[0.0] * 4)],
                output_bias=[0.0] * 4,
            )
        )
        team = [store.put(encode(m)) for m in (attack, value, policy(105), value)] + ["plan"]
        target = dict(
            budget=128,
            inputs=[[i] + [0.0] * 104 for i in range(2)],
            visits=[110, 18],
            source_indices=[0, 1],
            legal=2,
            stock_index=1,
            baseline_index=0,
            selected_index=0,
        )
        frame = dict(
            reply=1,
            stock=1,
            played=1,
            legal=2,
            policy_inputs=target["inputs"][1],
            search_target=target,
            inputs=[0.0] * 135,
        )
        root = dict(inputs=[[i] + [0.0] * 115 for i in range(2)], visits=[24, 8], inclusion=1)
        game = dict(
            family="train-a",
            split="train",
            attack="actor",
            model="model",
            digest="free",
            stop="terminal",
            stars=0,
            payout=dict(stars=0),
            frames=[frame],
            roots=[root],
        )
        row = dict(attack=game, defence=game, attack_value=team[1], defence_value=team[3])
        resident = learner.Learner(store)
        resident.ready = True
        update = learner.update

        def cpu(*args, **kwargs):
            return update(*args[:-1], "cpu", **kwargs)

        def advance(parent, **kwargs):
            with patch.object(learner, "update", cpu):
                weights, adam, stats = resident(parent, [[row]] * 4, [], set(), **kwargs)
            return dict(
                offset=0, version=parent["version"] + 1, team=weights, adam=adam, updates=stats
            )

        def state(student):
            return torch.load(io.BytesIO(store.get(student["adam"])), weights_only=True)

        def ema(student):
            head = json.loads(store.get(student["team"][3]))["pvp_objective_head"]
            return torch.tensor(head["output_bias"])

        parent = advance(dict(team=team, offset=0, version=0, adam=None))
        normal = advance(parent)
        self.assertEqual(normal, advance(parent, defence_scale=1.0))
        self.assertNotIn("defence_scale", normal["updates"]["defence"])
        step = torch.optim.Adam.step
        applied = []

        def capture_rates(opt):
            applied.append([group["lr"] for group in opt.param_groups])
            return step(opt)

        with patch.object(torch.optim.Adam, "step", capture_rates):
            retry = advance(parent, defence_scale=0.25)
        nominal = [0.00028, 0.00045]
        self.assertEqual(applied, [nominal] * 16 + [[lr * 0.25 for lr in nominal]] * 16)
        self.assertEqual(retry["updates"]["defence"]["defence_scale"], 0.25)
        self.assertEqual(retry["team"][:2], normal["team"][:2])
        self.assertEqual(retry["updates"]["attack"], normal["updates"]["attack"])
        self.assertNotEqual(retry["team"][2], normal["team"][2])
        defence = state(retry)["defence"]
        self.assertEqual(defence["steps"], 32)
        rates = [g["lr"] for g in defence["optimizer"]["param_groups"]]
        self.assertEqual(rates, nominal)
        raw = defence["raw_value"]["output.bias"]
        self.assertFalse(torch.equal(raw, state(normal)["defence"]["raw_value"]["output.bias"]))
        self.assertTrue(torch.equal(ema(retry), ema(parent).lerp(raw, 0.05)))
        resumed = advance(retry)
        after = state(resumed)["defence"]
        self.assertEqual((after["steps"], after["value_steps"]), (48, 48))
        expected = ema(retry).lerp(after["raw_value"]["output.bias"], 0.2)
        self.assertTrue(torch.equal(ema(resumed), expected))
        self.assertNotIn("defence_scale", resumed["updates"]["defence"])


if __name__ == "__main__":
    unittest.main()
