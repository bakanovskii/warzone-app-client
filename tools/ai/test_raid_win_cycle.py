"""Verify admission, replay and rollback of one automatic planner update."""

import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow.decks import current_start, geometry
from tools.ai.raid_flow.store import Store, encode
from tools.ai.raid_win_cycle import advance
from tools.ai.test_raid_win_bank import example
from tools.ai.test_raid_win_replay import deployment


class CycleTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Store(tmp.name)
        parent, self.team, _, self.goal, self.hold = example()
        self.assertEqual(self.store.put(encode(parent)), self.team[-1])
        self.start = current_start(deployment("save", 3))
        self.lesson = dict(card=self.store.put_json(self.start), team=self.team, reply=1, action=1)
        seed = self.store.put_json(current_start(deployment("old", 4)))
        self.state = dict(model=self.team[2:], bank=[dict(card=seed, actor=self.team[:2])])
        self.free = dict(deepcopy(self.hold), attack=7, after="lost", line_course="tactical")
        for j, o in enumerate(self.free["plan"]["offers"]):
            o["inputs"][:2] = [0, j]
            o["inputs"][-7] = 1
        self.drop = False
        self.calls = 0

    async def simulate(self, task, team):
        self.calls += 1
        new = team != self.team
        loss = dict(self.goal, stars=2)
        if task["card"]["family"] in ("old", "solved"):
            return (loss if self.drop and new else self.goal), [self.hold]
        if task["steps"][0] != "plan_trace":
            self.assertEqual(task["steps"][0], dict(offer=dict(stock=0, action=1)))
            f = dict(self.free, played=1, after="won", line_offered=True)
            del f["plan"]
            return self.goal, [f]
        if new:
            f = dict(deepcopy(self.free), played=1, stock=1, after="won")
            f["plan"]["offers"][1]["logit"] = 3
            return self.goal, [f]
        return loss, [self.free]

    async def propose(self, excluded=()):
        pool = SimpleNamespace(run=self.simulate)
        return await advance(
            self.store, pool, self.state, [self.lesson], excluded=excluded, steps=32
        )

    async def test_only_admit_unassisted_wins_and_refresh_all_paths(self):
        before = deepcopy(self.state)
        out = await self.propose()
        self.assertTrue(out["accepted"])
        self.assertTrue(out["stats"]["changed"])
        self.assertEqual(self.state, before)
        self.assertEqual(len(out["state"]["bank"]), 2)
        self.assertEqual(out["state"]["model"], out["candidate"])
        for trial in out["trials"]:
            game = self.store.json(trial["path"])
            self.assertEqual(game["model"], out["candidate"])
            self.assertFalse(any(t["fix"] for t in game["items"]))

    async def test_old_loss_rolls_back_weights_and_bank_together(self):
        self.drop = True
        out = await self.propose()
        self.assertTrue(out["stats"]["changed"])
        self.assertFalse(out["accepted"])
        self.assertEqual([x["score"] for x in out["trials"]], [2, 0])
        self.assertNotEqual(out["candidate"], self.state["model"])
        self.assertEqual(out["state"], self.state)

    async def test_win_only_update_cannot_silently_discard_partial_saves(self):
        self.state["saves"] = [dict(card=self.lesson["card"], actor=self.team[:2], limit=1)]
        with self.assertRaisesRegex(ValueError, "partial saves"):
            await self.propose()
        self.assertEqual(self.calls, 0)

    async def test_a_student_win_enters_the_bank_without_imitation(self):
        solved = current_start(deployment("solved", 5))
        self.lesson["card"] = self.store.put_json(solved)
        out = await self.propose()
        self.assertTrue(out["accepted"])
        self.assertEqual(self.calls, 2)
        self.assertEqual(out["stats"]["reason"], "already_won")
        self.assertEqual(out["reused"], ["solved"])
        self.assertEqual(out["targets"], [])
        self.assertEqual(out["state"]["model"], self.state["model"])
        self.assertEqual(len(out["state"]["bank"]), 2)

    async def test_mixed_batch_protects_already_solved_games(self):
        solved = self.store.put_json(current_start(deployment("solved", 5)))
        out = await advance(
            self.store,
            SimpleNamespace(run=self.simulate),
            self.state,
            [dict(self.lesson, card=solved), self.lesson],
            excluded=set(),
            steps=32,
        )
        self.assertEqual(out["stats"]["examples"], 1)
        self.assertEqual(out["stats"]["protected"], 2)
        self.assertEqual(out["reused"], ["solved"])
        self.assertEqual(len(out["state"]["bank"]), 3)

    async def test_reject_held_out_or_repeated_starts_before_any_work(self):
        for excluded in ({"save"}, {geometry(self.start["position"])}, {"old"}):
            with self.assertRaises(ValueError):
                await self.propose(excluded)
        self.lesson["card"] = self.state["bank"][0]["card"]
        with self.assertRaises(ValueError):
            await self.propose()
        self.assertEqual(self.calls, 0)
