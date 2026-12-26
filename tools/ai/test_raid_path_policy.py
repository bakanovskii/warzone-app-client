"""Verify that a training intervention cannot masquerade as an autonomous win."""

import asyncio
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import AsyncMock

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_continuations as lines
from tools.ai.raid_flow import path_policy as path
from tools.ai.raid_flow import path_residual as residual
from tools.ai.raid_flow.store import Store, encode
from tools.ai.test_raid_continuations import game
from tools.ai.test_raid_flow_native import annotate


def example(assisted):
    step = dict(replay=dict(stock=0, action=2)) if assisted else "stock"
    score, frames = game(payout=lambda h: 0 if h[1] == 2 else 1)(["stock", step, "stock"])
    annotate(frames)
    for frame in frames:
        offers = frame["plan"]["offers"]
        for i, offer in enumerate(offers):
            offer["source_index"] = i
        if frame["played"] == 2:
            frame.update(teacher_index=2, line_course="tactical")
            offers[-1]["inputs"][-7:-3] = [1, 0, 0, 0]
        else:
            offers.pop()
        frame["policy_inputs"] = offers[frame["played"]]["inputs"][:104] + [0]
    return score, frames


class PathTests(unittest.TestCase):
    def setUp(self):
        self.card = dict(family="f", split="train")
        self.free = example(False)
        self.win = example(True)
        self.before = self.free[1]
        self.after = self.win[1]
        self.label = dict(
            lines._label("f", self.before[1], self.after[1], self.free[0], self.win[0]),
            parent=0,
            source="direct",
        )

    def test_only_one_proven_training_intervention(self):
        self.assertEqual(path.verify(self.card, self.free, self.win, self.label), 1)
        with self.assertRaises(ValueError):
            path.verify(dict(self.card, split="valid"), self.free, self.win, self.label)
        with self.assertRaisesRegex(ValueError, "Changed rescue"):
            path.verify(self.card, self.free, self.win, dict(self.label, branch_digest="stale"))
        self.after[2]["stock"] = 1
        with self.assertRaisesRegex(ValueError, "intervention"):
            path.verify(self.card, self.free, self.win, self.label)

    def test_distinguish_reached_offered_picked_and_won(self):
        def measure(trial):
            return path.measure(self.before, self.after, trial, 1)

        with self.assertRaisesRegex(ValueError, "Assisted"):
            measure(self.win)
        expected = dict(prefix=1, reached=True, offered=False, picked=False, stars=1)
        self.assertEqual(measure(self.free), expected)
        free = deepcopy(self.free)
        free[1][1]["plan"] = self.after[1]["plan"]
        self.assertEqual(measure(free), dict(expected, offered=True))
        chosen = deepcopy(self.win)
        chosen[1][1]["stock"] = 2
        self.assertEqual(measure(chosen), dict(expected, offered=True, picked=True, stars=0))
        chosen[1][1]["attack"] = [7]
        self.assertEqual(measure(chosen), dict(expected, reached=False, stars=0))
        chosen[1][0]["line_course"] = "garrison"
        self.assertEqual(measure(chosen), dict(expected, prefix=0, reached=False, stars=0))

    def test_policy_features_match_the_native_action(self):
        frame = self.after[1]
        self.assertEqual(path.menu(frame)[2], frame["policy_inputs"])
        frame["policy_inputs"][-1] = 1
        with self.assertRaisesRegex(ValueError, "features differ"):
            path.menu(frame)

    def test_fit_does_not_change_parent_or_allow_an_aliased_target(self):
        model = dict(hidden=[dict(weights=[0, -1] + [0] * 103, bias=10, output=1)])
        original = deepcopy(model)
        frame = self.after[1]
        solve = path.direction(model, frame, self.after[:1], ridge=0.01, device="cpu")
        child, info = solve(4)
        self.assertEqual(model, original)
        self.assertNotEqual(child, model)
        self.assertEqual((info["alternatives"], info["anchors"], info["target_rank"]), (3, 2, 1))
        with self.assertRaises(ValueError):
            solve(float("nan"))
        with self.assertRaisesRegex(ValueError, "Conflicting"):
            path.direction(model, frame, [frame], ridge=0.01, device="cpu")

    def test_only_observe_until_the_first_diverging_decision(self):
        baseline = deepcopy(self.free)
        first = baseline[1][0]
        first["played"] = first["stock"] = 1
        first["policy_inputs"] = first["plan"]["offers"][1]["inputs"][:104] + [0]
        baseline[1][1]["plan"] = {"offers": [None]}
        args = self.card, self.free, self.win, self.label
        target, bank, extra = residual.observations(*args, [], [(self.card, baseline)])
        self.assertEqual(target, self.after[1]["policy_inputs"])
        self.assertNotIn(target, bank)
        self.assertEqual(extra, path.menu(first))
        with self.assertRaisesRegex(ValueError, "Different training"):
            residual.observations(*args, [], [(dict(self.card, family="other"), baseline)])
        with self.assertRaisesRegex(ValueError, "TRAIN win"):
            residual.observations(*args, [(dict(self.card, split="valid"), self.win)], [])
        with self.assertRaisesRegex(ValueError, "Assisted"):
            residual.observations(*args, [], [(self.card, self.win)])

    def test_margin_rejects_aliases_and_inseparable_inputs(self):
        def features(x):
            return [x] + [0] * 104

        with self.assertRaisesRegex(ValueError, "Identical"):
            residual.fit(features(1.0), [features(1.0 + 1e-10)])
        with self.assertRaisesRegex(ValueError, "separation"):
            residual.fit(features(0), [features(-1), features(1)])
        with self.assertRaisesRegex(ValueError, "features"):
            residual.fit(features(1), [features(float("nan"))])

    def test_inference_copy_caps_bonus_and_leaves_anchor_logits_unchanged(self):
        import numpy as np

        def features(x):
            return [x] + [0.0] * 104

        boundary = residual.fit(features(1), [features(0), features(-2)])
        units = residual.neurons(boundary, boost=2.0, width=0.4)
        parent = dict(format="warzone-self-play-policy-v10", hidden=[dict(weights=features(0))])
        child = residual.compose(parent, units)
        self.assertEqual((len(parent["hidden"]), len(child["hidden"])), (1, 3))
        for value, expected in [(-2, 0), (0, 0), (1, 2), (10, 2)]:
            shift = sum(
                max(np.dot(features(value), u["weights"]) + u["bias"], 0) * u["output"]
                for u in units
            )
            self.assertAlmostEqual(shift, expected)
        with self.assertRaisesRegex(ValueError, "native limits"):
            residual.neurons(boundary, boost=1e6, width=0.1)
        with self.assertRaisesRegex(ValueError, "Incompatible"):
            residual.compose(dict(parent, hidden=parent["hidden"] * 127), units)

    def test_do_not_hide_a_lost_win_behind_an_unfinished_game(self):
        pool = AsyncMock()
        pool.run.side_effect = [
            self.free[0],
            self.win[0],
            self.win[0],
            dict(stop="turn_limit", stars=None),
        ]
        panel = [dict(card=dict(self.card, family=k), actor=["a", "b"]) for k in ("f", "g")]
        stats = asyncio.run(residual.review(pool, panel, [1, 2, 3], [4, 2, 3]))
        self.assertEqual(stats["gained"], ["f"])
        self.assertEqual(stats["lost"], ["g"])
        self.assertEqual(stats["missing"], ["g"])
        self.assertFalse(stats["improved"])
        panel[1]["card"]["split"] = "valid"
        with self.assertRaisesRegex(ValueError, "TRAIN"):
            asyncio.run(residual.review(pool, panel, [1, 2, 3], [4, 2, 3]))
        self.assertEqual(pool.run.await_count, 4)

    def test_planner_can_distinguish_actions_that_alias_in_the_policy(self):
        entry = dict(card=self.card, actor=["a", "b"])
        core = ["policy", "value", "planner"]
        pool = AsyncMock()

        def propose():
            pool.run.reset_mock()
            pool.run.side_effect = [self.free, self.win]
            return asyncio.run(
                residual.propose(
                    None,
                    pool,
                    entry,
                    core,
                    self.label,
                    [entry],
                    [entry],
                    boost=2,
                    width=0.4,
                    attempts=2,
                )
            )

        # The third offer is a different command with a different course.
        # Preserve its planner suffix while making the policy inputs collide.
        frame = self.after[1]
        offers = frame["plan"]["offers"]
        for width, delta in [(113, 0), (105, 1e-10)]:
            with self.subTest(width=width):
                offers[2]["inputs"][:104] = offers[1]["inputs"][:104]
                offers[2]["inputs"][1] += delta
                frame["policy_inputs"] = offers[2]["inputs"][:104] + [0] * (width - 104)
                self.before[1]["policy_inputs"] = [1] + [0] * (width - 1)
                self.label = dict(
                    lines._label("f", self.before[1], frame, self.free[0], self.win[0]),
                    parent=0,
                    source="direct",
                )
                result = propose()
                self.assertEqual(result["reason"], "ambiguous_policy_target")
                self.assertEqual(result["matches"], 2)
                self.assertIsNone(result["candidate"])
                self.assertEqual(result["attempts"], [])
                self.assertEqual(pool.run.await_count, 2)

        self.label["branch_digest"] = "wrong"
        with self.assertRaisesRegex(ValueError, "Changed rescue"):
            propose()

    def test_only_offer_a_copy_after_an_unassisted_win_and_a_panel_recheck(self):
        with tempfile.TemporaryDirectory() as folder:
            store = Store(folder)
            unit = dict(weights=[0] * 105, bias=1, output=1)
            key = store.put(encode(dict(format="warzone-self-play-policy-v10", hidden=[unit])))
            entry = dict(card=self.card, actor=["a", "b"])
            pool = AsyncMock()
            core = [key, "value", "planner"]

            def propose():
                return asyncio.run(
                    residual.propose(
                        store,
                        pool,
                        entry,
                        core,
                        self.label,
                        [],
                        [entry],
                        boost=2,
                        width=0.4,
                        attempts=2,
                    )
                )

            chosen = deepcopy(self.win)
            chosen[1][1]["stock"] = 2
            pool.run.side_effect = [self.free, self.win, chosen, self.free[0], self.win[0]]
            result = propose()
            self.assertTrue(result["review"]["improved"])
            self.assertNotEqual(result["candidate"][0], key)
            self.assertEqual(result["candidate"][1:], core[1:])
            self.assertEqual(
                [c.args[0].get("teacher") for c in pool.run.await_args_list],
                [None, 2, None, None, None],
            )
            pool.run.side_effect = [self.free, self.win, (self.win[0], self.before)]
            self.assertIsNone(propose()["candidate"])
