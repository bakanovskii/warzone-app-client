"""Only a native, still reachable TRAIN victory may supervise a later planner."""

import sys
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import AsyncMock

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow.store import fingerprint
from tools.ai.raid_win_sequence import capture, replay
from tools.ai.test_raid_win_bank import example


class SequenceTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.parent, self.team, self.card, self.goal, frame = example()
        for o in frame["plan"]["offers"]:
            o["inputs"][-7] = 1
        self.before = [
            dict(deepcopy(frame), reply=i, after=str(i), attack=i, line_course="tactical")
            for i in range(1, 4)
        ]
        self.win = deepcopy(self.before)
        del self.win[1]["plan"]
        self.win[1].update(played=1, after="won", line_offered=True)
        self.loss = dict(self.goal, stars=2, digest="b" * 64)
        self.pool = AsyncMock()
        self.pool.run.return_value = self.goal, self.win
        self.route = self.capture()

    def capture(self):
        return capture(self.card, self.team, (self.loss, self.before), (self.goal, self.win), 1)

    async def test_same_planner_recovers_pivot_from_unforced_menu(self):
        game = await replay(self.pool, self.card, self.team, self.parent, self.route)
        self.assertEqual([r["fix"] for r in game["items"]], [False, True, False])
        task, team = self.pool.run.await_args.args
        self.assertEqual(team, self.team)
        self.assertIsNone(task["teacher"])
        self.assertEqual(
            task["steps"][:3], ["plan_trace", dict(offer=dict(stock=0, action=1)), "plan_trace"]
        )

    async def test_new_planner_needs_an_earlier_and_a_later_correction(self):
        child = deepcopy(self.parent)
        child["hidden"][0]["output"] = [-1.0]
        team = self.team[:4] + [fingerprint(child)]
        frames = deepcopy(self.win)
        for f in frames:
            f["stock"] = 1
            if f["played"] == 0:
                del f["plan"]
                f["line_offered"] = True
            else:
                del f["line_offered"]
                f["plan"] = deepcopy(self.before[1]["plan"])
                for o in f["plan"]["offers"]:
                    o["logit"] *= -1
        self.pool.run.return_value = self.goal, frames
        original = deepcopy(self.route)
        game = await replay(self.pool, self.card, team, child, self.route)
        self.assertEqual(self.route, original)
        self.assertEqual(game["model"], team[2:])
        self.assertEqual([x["fix"] for x in game["items"]], [True, False, True])
        self.assertEqual([x["chosen"] for x in game["items"]], [0, 1, 0])
        task, used = self.pool.run.await_args.args
        forced = dict(offer=dict(stock=1, action=0))
        self.assertEqual(used, team)
        self.assertEqual(task["steps"][:3], [forced, "plan_trace", forced])

    def test_require_exactly_one_rescue_from_a_complete_loss(self):
        for result in (self.goal, dict(stars=None, stop="turn_limit")):
            with self.assertRaises(ValueError):
                capture(self.card, self.team, (result, self.before), (self.goal, self.win), 1)
        for i, changes in [
            (0, dict(after="different")),
            (1, dict(line_offered=False)),
            (2, dict(played=1)),
            (2, dict(reply=4)),
        ]:
            bad = deepcopy(self.win)
            bad[i].update(changes)
            with self.assertRaises(ValueError):
                capture(self.card, self.team, (self.loss, self.before), (self.goal, bad), 1)
        self.win.extend([self.win[-1]] * 189)
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            self.capture()

    async def test_stale_model_or_different_card_never_reaches_arena(self):
        for key in range(5):
            team = list(self.team)
            team[key] = "other"
            with self.assertRaises(ValueError):
                await replay(self.pool, self.card, team, self.parent, self.route)
        for changes in (dict(family="different"), dict(split="tune"), dict(split="valid")):
            card = dict(self.card, **changes)
            with self.assertRaises(ValueError):
                await replay(self.pool, card, self.team, self.parent, self.route)
        for split in ("tune", "valid"):
            card = dict(self.card, split=split)
            with self.assertRaises(ValueError):
                capture(card, self.team, (self.loss, self.before), (self.goal, self.win), 1)
        self.pool.run.assert_not_awaited()

    async def test_matching_outcome_alone_is_insufficient(self):
        for i, changes in [
            (1, dict(line_offered=False)),
            (0, dict(plan=None)),
            (2, dict(after="other")),
            (2, dict(line_course="garrison")),
            (1, dict(stock=1)),
            (2, dict(attack=123)),
        ]:
            frames = deepcopy(self.win)
            frames[i].update(changes)
            self.pool.run.return_value = self.goal, frames
            with self.assertRaises(ValueError):
                await replay(self.pool, self.card, self.team, self.parent, self.route)
        self.pool.run.return_value = dict(self.goal, digest="different"), self.win
        with self.assertRaises(ValueError):
            await replay(self.pool, self.card, self.team, self.parent, self.route)
