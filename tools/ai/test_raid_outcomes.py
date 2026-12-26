"""A sampled stock game and one full native intervention, with no worker process."""

import math
import sys
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import AsyncMock

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_continuations, raid_horizon
from tools.ai.raid_flow import native, outcomes
from tools.ai.raid_flow.store import fingerprint
from tools.ai.test_raid_continuations import game, outcome
from tools.ai.test_raid_flow_native import annotate


class OutcomeTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.card = dict(family="a", split="train")
        self.team = ["external", "leaf", "policy", "value", "plan"]
        result, stock = game(payout=lambda _: 2)(["stock"] * 3)
        self.result, self.path = game(payout=lambda _: 0)(["stock", "puct", "stock"])
        annotate(self.path)
        for row in self.path:
            row["legal"] = 35
            for o, source in zip(row["plan"]["offers"], [0, 34, 2], strict=True):
                o["source_index"] = source
        self.pivot = self.path[1]
        self.pivot["teacher_index"] = 34
        self.pivot["policy_inputs"][0] = 1.0
        for frame in stock:
            frame.pop("plan")
            frame["legal"] = 35
        # Native source 1 was omitted by negative sampling. The selected
        # command has index 33 in the saved target and 34 in the branch.
        self.root = stock[1]["search_target"] = dict(
            stock_index=0,
            baseline_index=33,
            selected_index=33,
            visits=[1] + [0] * 32 + [127],
            budget=128,
            negative_limit=32,
            inputs=[stock[1]["policy_inputs"]]
            + [[i] + [0] * 104 for i in range(2, 34)]
            + [self.pivot["policy_inputs"].copy()],
            source_indices=[0, *range(2, 35)],
            legal=35,
        )
        self.game = dict(
            **self.card,
            **result,
            attack=fingerprint(self.team[:2]),
            model=fingerprint([native.LEAGUE, *self.team[2:]]),
            frames=raid_horizon.sample_frames(stock, "seed"),
            sampled_replies=[1, 2, 3],
            plies=6,
            payout=dict(stars=2),
        )
        self.pool = AsyncMock()
        self.pool.run.return_value = [self.result, self.path]

    async def compare(self):
        return await outcomes.compare(self.pool, self.card, self.team, self.game)

    async def test_one_offer_on_actual_opponent_with_original_compressed_indices(self):
        before = deepcopy(self.game)
        report = await self.compare()
        steps = ["plan_trace"] * raid_continuations.MAX_REPLY
        steps[1] = "teacher_offer"
        self.pool.run.assert_awaited_once_with(
            dict(mode="branch", card=self.card, full_trace=True, teacher=2, steps=steps),
            self.team,
        )
        self.assertEqual(self.game, before)
        self.assertEqual(report["status"], "verified")
        self.assertEqual(
            report["target"], dict(family="a", reply=2, stock_index=0, selected_index=33)
        )
        pair = report["pair"]
        self.assertEqual((pair["better_stars"], pair["worse_stars"]), (0, 2))
        self.assertEqual(pair["policy_better"], self.pivot["policy_inputs"])
        self.assertEqual(pair["value_worse"], self.game["frames"][1]["attack_inputs"])

    async def test_stock_win_still_tests_the_same_disagreement(self):
        self.game.update(stars=0, payout=dict(stars=0))
        self.result.update(stars=3)
        del self.pivot["attack_inputs"]
        report = await self.compare()
        self.assertEqual(report["reply"], 2)
        pair = report["pair"]
        self.assertEqual(pair["policy_worse"], self.pivot["policy_inputs"])
        self.assertIsNone(pair["value_worse"])
        self.assertIsNone(pair["value_better"])

    async def test_ties_and_unsettled_outcomes_give_no_evidence(self):
        for a, b, status in ((2, 2, "tie"), (2, None, "unsettled"), (None, 0, "unsettled")):
            self.game.update(outcome([0, 0, 0], a), payout=None if a is None else dict(stars=a))
            self.result.update(outcome([0, 1, 0], b))
            report = await self.compare()
            self.assertEqual(report["status"], status)
            self.assertIsNone(report["pair"])
            self.assertIsNone(report["target"])

    async def test_agreement_skips_simulation(self):
        self.root["selected_index"] = 0
        self.assertIsNone((await self.compare())["reply"])
        self.pool.run.assert_not_awaited()

    def test_selection_prioritizes_early_windows_then_visit_advantage(self):
        frame = self.game["frames"][1]
        candidates = [deepcopy(dict(frame, reply=i)) for i in [3, 5, 65, 193]]
        candidates[0]["search_target"]["visits"] = [64] + [0] * 32 + [64]
        candidates[1]["search_target"]["visits"] = [50] + [0] * 32 + [78]
        self.assertEqual(outcomes._choose(dict(frames=candidates))["reply"], 5)
        self.assertIsNone(outcomes._choose(dict(frames=candidates[-1:])))

    async def test_absent_or_changed_teacher_cannot_supply_a_label(self):
        self.pivot["teacher_index"] = 1
        self.pivot["plan"]["offers"][1]["source_index"] = 1
        report = await self.compare()
        self.assertEqual(report["status"], "changed_offer")
        self.assertIsNone(report["target"])
        stock, path = game(payout=lambda _: 2)(["stock"] * 3)
        annotate(path)
        for row in path:
            row["legal"] = 35
        self.pool.run.return_value = [stock, path]
        report = await self.compare()
        self.assertEqual(report["status"], "no_offer")
        self.assertIsNone(report["pair"])

    async def test_one_ulp_never_supplies_a_label(self):
        self.pivot["policy_inputs"][0] = math.nextafter(1.0, 2.0)
        report = await self.compare()
        self.assertEqual(report["status"], "rounding")
        self.assertIsNone(report["pair"])
        self.pivot["policy_inputs"][0] = 1.01
        with self.assertRaises(ValueError):
            await self.compare()

    async def test_hash_covers_unsampled_history_and_free_tail_extends_past_search_limit(self):
        length = raid_continuations.MAX_REPLY + 1
        _, stock = game(length=length)(["stock"] * length)
        result, path = game(length=length, payout=lambda _: 0)(
            ["stock"] * 50 + ["puct"] + ["stock"] * (length - 51)
        )
        for frame in stock:
            frame.pop("plan")
            frame["legal"] = 35
        stock[50]["search_target"] = self.root
        saved = raid_horizon.sample_frames(stock, "sparse")
        replies = [f["reply"] for f in saved]
        self.game.update(frames=saved, sampled_replies=replies, plies=2 * length)
        annotate(path)
        for row in path:
            row["legal"] = 35
        path[50]["teacher_index"] = 34
        path[50]["plan"] = self.pivot["plan"]
        self.pool.run.return_value = [result, path]
        self.assertEqual((await self.compare())["status"], "verified")
        path[-1]["played"] = 2
        with self.assertRaisesRegex(ValueError, "Additional intervention"):
            await self.compare()
        path[-1]["played"] = 0
        next(f for f in path if f["reply"] not in replies)["after"] = [999]
        with self.assertRaisesRegex(ValueError, "prefix"):
            await self.compare()

    async def test_wrong_team_split_and_tampered_trajectory_fail_closed(self):
        for row, field, new in [
            (self.game, "model", "bad"),
            (self.game, "attack", "bad"),
            (self.game, "split", "tune"),
            (self.card, "family", "b"),
            (self.game["frames"][1], "prefix", "bad"),
            (self.game["frames"][0], "after", [99]),
            (self.root, "budget", 127),
            (self.path[0], "after", [99]),
            (self.pivot, "attack", [99]),
            (self.pivot, "inputs", [99]),
            (self.pivot, "line_offered", False),
            (self.pivot, "teacher_index", 1),
            (self.pivot, "line_course", "tactical"),
            (self.path[-1], "played", 1),
            (self.result, "digest", self.game["digest"]),
            (self.result, "stop", "repetition"),
        ]:
            with self.subTest(field=field):
                old = row[field]
                row[field] = new
                with self.assertRaises(ValueError):
                    await self.compare()
                row[field] = old


if __name__ == "__main__":
    unittest.main()
