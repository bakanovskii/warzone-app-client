"""CPU updates with a real Adam checkpoint, search targets and an exported EMA."""

import io
import json
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import torch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import learner, objective
from tools.ai.raid_flow.store import Store, encode, fingerprint
from tools.ai.raid_replay_update import FORMAT, advance_series, update_defence
from tools.ai.train_raid_line_value import losses
from tools.ai.train_raid_star_self_play import Head


class DefenceReplayTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.db = Store(tmp.name)
        policy = dict(hidden=[dict(weights=[0.1] * 105, bias=1.0, output=0.1)])
        value = dict(
            format="warzone-self-play-value-v5",
            pvp_head=dict(
                hidden=[dict(weights=[0.0] * 119, bias=1.0, output=[0.0] * 4)],
                output_bias=[0.0] * 4,
            ),
        )
        p, v = [self.db.put(encode(x)) for x in (policy, value)]
        self.parent = dict(team=["actor", "leaf", p, v, "plan"], offset=0, version=0, adam=None)
        target = dict(
            budget=128,
            inputs=[[i] + [0.0] * 104 for i in range(2)],
            visits=[110, 18],
            stock_index=1,
            baseline_index=0,
            selected_index=0,
            source_indices=[0, 1],
            legal=2,
        )
        fr = dict(
            reply=1,
            stock=1,
            played=1,
            legal=2,
            policy_inputs=target["inputs"][1],
            search_target=target,
            inputs=[0.0] * 135,
            attack_inputs=[0.0] * 129 + [1.0] + [0.0] * 5,
            attack_prediction=[0.25] * 4,
        )
        game = dict(
            family="train-a",
            split="train",
            plies=2,
            digest="free",
            attack="attack",
            model="parent",
            frames=[fr],
            stop="terminal",
            stars=0,
            payout=dict(stars=0),
        )
        self.batches = [[dict(defence=deepcopy(game), defence_value=v)] for _ in range(4)]

    def step(self, parent, **kwargs):
        return update_defence(
            self.db, parent, self.batches, [], {"train-a"}, device="cpu", **kwargs
        )

    def load(self, result):
        return torch.load(io.BytesIO(self.db.get(result["adam"])), weights_only=True)

    def test_alignment_only_counts_fresh_trajectories_once(self):
        batches = deepcopy(self.batches)
        for batch in batches:
            batch[0]["attack"] = dict(family="train-a", split="train", roots=[])
            batch.append({s: dict(family="replay") for s in ("attack", "defence")})
        self.db.record(
            "samples/2",
            dict(
                records=[dict(family="train-a", refresh=False), dict(family="replay", refresh=True)]
            ),
        )
        team = list(self.parent["team"])
        team[0] = team[2]
        self.db.record("students/0", dict(team=team))
        parent = dict(
            version=1,
            team=team,
            parent=fingerprint(dict(team=team)),
            memory=self.db.put_json([dict(family="replay")]),
        )
        rng = torch.get_rng_state()
        probe = learner.forward_probe(self.db, parent, batches)
        self.assertTrue(torch.equal(torch.get_rng_state(), rng))
        self.assertNotIn("search_alignment", probe["attack"])
        stats = probe["defence"]["search_alignment"]
        self.assertEqual(stats["roots"], 1)
        self.assertEqual(stats["teacher_returns_to_baseline"], 1)
        forecast = probe["defence"]["forecast"]
        self.assertEqual(forecast["used"], 1)
        self.assertEqual(forecast["positions"], 2)
        before = forecast["scores"]["before"]
        self.assertEqual(before, forecast["scores"]["after"])
        self.assertAlmostEqual(before["hold_brier"], 0.75**2)
        self.assertAlmostEqual(before["stars_mae"], 1.5)

    def test_forecast_does_not_count_unfinished_games_as_holds(self):
        game = self.batches[0][0]["defence"]
        unknown = dict(game, family="unknown", stop="turn_limit", stars=None, payout=None)
        self.assertEqual(objective.forecast([unknown], {})["used"], 0)
        report = objective.forecast([game, unknown], {})
        self.assertEqual((report["games"], report["used"]), (2, 1))
        for other in (game, dict(unknown, split="valid")):
            with self.assertRaisesRegex(ValueError, "distinct TRAIN"):
                objective.forecast([game, other], {})

    def test_value_split_has_same_loss_and_gradient(self):
        z = torch.tensor([[2.0, -3.0, 0.1, 0.0], [-4.0, 1.0, 2.0, 3.0]] * 2, requires_grad=True)
        weight = torch.tensor([0.1, 0.3, 0.2, 0.4])
        for labels in (torch.arange(4), torch.zeros(4, dtype=torch.long)):
            primary, secondary = objective.components(z, labels, weight)
            win, stars = losses(z, labels)
            control = weight @ (win + 0.25 * stars)
            torch.testing.assert_close(primary + secondary, control)
            torch.testing.assert_close(
                torch.autograd.grad(primary + secondary, z)[0], torch.autograd.grad(control, z)[0]
            )
            if not labels.any():
                self.assertEqual(secondary.item(), 0)

    def test_projection_only_removes_opposing_component(self):
        model = torch.nn.Linear(2, 1, bias=False)
        x, y = model.weight[0]
        for a, b, expected in (
            (x, -2 * x + y, [1.0, 1.0]),
            (x, 2 * x + y, [3.0, 1.0]),
            (0 * x, y, [0.0, 1.0]),
            (x, 0 * y, [1.0, 0.0]),
        ):
            total, ratio = objective.projected(model, a, b)
            self.assertFalse(ratio.requires_grad)
            gradient = torch.autograd.grad(total, model.weight, retain_graph=True)[0]
            torch.testing.assert_close(gradient[0], torch.tensor(expected))

    def test_offline_objective_keeps_policy_adam_and_plan(self):
        parent = self.joint()
        control = self.step(parent)
        self.assertEqual(control["team"], self.step(parent, defence_objective="control")["team"])
        for mode in ("hold", "damage", "project"):
            result = self.step(parent, defence_objective=mode)
            self.assertEqual(result["team"][:3], control["team"][:3])
            self.assertEqual(result["team"][4], control["team"][4])
            self.assertEqual(self.load(result)["defence"]["value_steps"], 32)
            for batch in result["updates"]["defence"]["batches"]:
                self.assertEqual(batch["defence_objective"], mode)
                if mode == "project":
                    self.assertEqual(batch["hold_gradient_corrections"], [0.0] * 4)
        with self.assertRaisesRegex(ValueError, "isolated defence"):
            self.step(parent, defence_objective="typo")
        for side, signals in (("attack", []), ("defence", [{}])):
            with self.assertRaisesRegex(ValueError, "isolated defence"):
                learner.update([], side, None, [], signals, set(), "cpu", defence_objective="hold")

    def joint(self):
        first = self.step(self.parent)
        buf = io.BytesIO()
        torch.save(
            dict(
                weights=first["team"][:4],
                attack=dict(steps=16),
                defence=self.load(first)["defence"],
            ),
            buf,
        )
        return dict(offset=1, version=0, team=first["team"], adam=self.db.put(buf.getvalue()))

    def test_series_rejects_resets_and_resumes_with_a_different_planner(self):
        seed = self.joint()

        def replay(step, previous, origin=seed):
            return advance_series(
                self.db,
                origin,
                previous,
                self.batches,
                [],
                {"train-a"},
                step=step,
                planner=f"plan-{step}",
                device="cpu",
            )

        first = replay(1, None)
        saved = self.db.json(self.db.put_json(first))
        second = replay(2, saved)
        self.assertEqual(second["series"]["previous"], fingerprint(first))
        self.assertEqual(second["team"][4], "plan-2")
        self.assertEqual(second["team"][:4], self.step(first)["team"][:4])
        self.assertEqual(self.load(second)["defence"]["steps"], 48)
        for step, prev in ((1, first), (2, None), (2, seed), (3, first), (2, second)):
            with self.assertRaisesRegex(ValueError, "predecessor"):
                replay(step, prev)
        with self.assertRaisesRegex(ValueError, "predecessor"):
            replay(2, first, dict(seed, adam="other"))

    def test_from_joint_then_defence_only_across_planner_change(self):
        parent = self.joint()
        child = self.step(parent)
        self.assertEqual(json.loads(encode(child)), child)
        self.assertEqual(child["adam_format"], FORMAT)
        self.assertEqual(child["team"][:2], parent["team"][:2])
        self.assertEqual(child["team"][4], parent["team"][4])
        state = self.load(child)
        self.assertEqual(state["format"], FORMAT)
        self.assertNotIn("attack", state)
        self.assertEqual(state["weights"], child["team"][2:4])
        self.assertEqual(state["age"], 2)
        self.assertIn("raw_value", state["defence"])
        self.assertEqual(state["defence"]["steps"], 32)
        grandchild = self.step(dict(child, team=child["team"][:4] + ["new-plan"]))
        self.assertEqual(grandchild["team"][4], "new-plan")
        self.assertEqual((grandchild["offset"], grandchild["version"]), (1, 2))
        self.assertEqual(self.load(grandchild)["defence"]["value_steps"], 48)

    def test_value_reference_can_change_without_resetting_raw_value(self):
        parent = self.joint()
        old = json.loads(self.db.get(parent["team"][3]))["pvp_objective_head"]
        ema = torch.tensor(old["output_bias"])
        raw = self.load(parent)["defence"]["raw_value"]["output.bias"]
        self.assertFalse(torch.equal(ema, raw))
        forward = Head.forward
        calls = []

        def capture(net, x):
            if net.output.bias is not None:
                calls.append(net.output.bias.detach().clone())
            return forward(net, x)

        with patch.object(Head, "forward", capture):
            baseline = self.step(parent)
            self.assertTrue(torch.equal(calls[0], raw))
            calls.clear()
            candidate = self.step(parent, anchor_export=True)
            self.assertTrue(torch.equal(calls[0], ema))
            self.assertTrue(torch.equal(calls[1], raw))
        self.assertEqual(baseline["team"][2], candidate["team"][2])
        self.assertNotEqual(baseline["team"][3], candidate["team"][3])
        self.assertEqual(self.load(candidate)["defence"]["steps"], 32)

    def test_reject_stale_age_weights_and_incorrect_replay_source(self):
        parent = self.joint()
        child = self.step(parent)
        for state in (parent, child):
            stale = dict(state, offset=state["offset"] + 1)
            with self.assertRaises(ValueError):
                self.step(stale)
            with self.assertRaises(ValueError):
                self.step(dict(state, team=self.parent["team"]))
        self.batches[0][0]["defence_value"] = child["team"][3]
        with self.assertRaisesRegex(ValueError, "did not produce"):
            self.step(child)

    def test_reject_wrong_split_family_and_invalid_anchor(self):
        g = self.batches[0][0]["defence"]
        with self.assertRaisesRegex(ValueError, "exported value"):
            self.step(self.parent, anchor_export=1)
        for split, family in (("tune", "train-a"), ("train", "outside")):
            g.update(split=split, family=family)
            with self.assertRaisesRegex(ValueError, "allowed TRAIN"):
                self.step(self.parent)
