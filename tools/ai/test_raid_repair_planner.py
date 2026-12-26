"""Planner recovery must be demonstrated, then checked from fresh starts."""

import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_repair_planner as repair
from tools.ai.raid_flow.decks import current_start
from tools.ai.raid_flow.store import Store, encode
from tools.ai.test_raid_win_bank import example
from tools.ai.test_raid_win_replay import deployment


class PlannerRepairs(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Store(tmp.name)
        self.parent, team, _, self.goal, self.frame = example()
        self.store.put(encode(self.parent))
        self.old = team[2:]
        self.new = ["new", "updated", self.old[-1]]
        self.card = self.store.put_json(current_start(deployment("recovery", 3)))
        self.entries = [dict(card=self.card, actor=[a, "leaf"]) for a in ("a", "b")]
        self.protected = dict(model=self.old, bank=self.entries[:1], saves=[])
        self.frame.update(attack=10, after=[42])
        for i, o in enumerate(self.frame["plan"]["offers"]):
            o["inputs"][:2] = [0, i]
        self.current = [1, 0]
        self.target = [0, 0]
        self.actual = [0, 0]
        self.requests = []

    def outcome(self, value):
        if value is None:
            return dict(stop="repetition", stars=None, digest="e" * 64)
        return dict(self.goal, stars=value, digest=str(value) * 64)

    async def game(self, task, team):
        i = int(team[0] == "b")
        self.requests.append((task, team))
        if task["mode"] == "match":
            self.assertEqual(set(task), {"mode", "card"})
            self.assertEqual(team[2:4], self.new[:2])
            self.assertNotEqual(team[-1], self.new[-1])
            return self.outcome(self.actual[i])
        self.assertEqual(task["mode"], "branch")
        f = deepcopy(self.frame)
        if i:
            f["plan"]["offers"][0]["inputs"][0] = 1
        if team[2:] == self.old:
            f.update(stock=1, played=1)
            f["plan"]["offers"][1]["logit"] = 4
            return self.outcome(0), [f]
        self.assertEqual(team[2:], self.new)
        if task["steps"][0] != "plan_trace":
            self.assertEqual(task["steps"][0], dict(offer=dict(stock=0, action=1)))
            self.assertEqual(task["steps"][1:], ["plan_trace"] * 191)
            f["played"] = 1
            del f["plan"]
            return self.outcome(self.target[i]), [f]
        return self.outcome(self.current[i]), [f]

    async def run_repair(self, game=None, **kw):
        return await repair.repair(
            self.store,
            SimpleNamespace(run=game or self.game),
            self.protected,
            self.new,
            excluded=set(),
            steps=64,
            **kw,
        )

    async def test_only_the_new_menu_and_free_confirmation_count(self):
        self.protected["bank"] = self.entries
        result = await self.run_repair()
        encode(result)
        self.assertTrue(result["stats"]["changed"])
        self.assertEqual(result["stats"]["wins_recovered"], 1)
        self.assertEqual(result["stats"]["remaining"], 0)
        self.assertEqual(result["scores"], [0, 0])
        self.assertEqual(result["model"][:2], self.new[:2])
        self.assertEqual(result["attempts"][0]["fit"]["decisions"], 2)
        self.assertEqual(result["attempts"][0]["fit"]["corrections"], 1)
        self.assertEqual(sum(t["mode"] == "match" for t, _ in self.requests), 2)

    def test_partial_fit_requires_a_real_correction_and_explicit_opt_in(self):
        x, y = [0] * 161, [0, 1] + [0] * 159
        # A deterministic scorer can never choose the second identical row.
        rows = [([x, y], 0, 1), ([x, x], 0, 1)]
        for enabled in (False, True):
            candidate, stats = repair.stars._fit(
                self.parent, rows, steps=64, device="cpu", allow_partial=enabled
            )
            self.assertEqual(stats["violations"], 1)
            self.assertEqual(stats["changed"], enabled)
            self.assertEqual(candidate != self.parent, enabled)
        _, stats = repair.stars._fit(
            self.parent, rows[1:], steps=64, device="cpu", allow_partial=True
        )
        self.assertFalse(stats["changed"])

    async def test_partial_fit_cannot_bypass_a_lost_game(self):
        self.protected["bank"] = self.entries
        self.actual = [0, 1]
        child = dict(self.parent, output_bias=[1.0])
        with patch.object(
            repair.stars, "_fit", return_value=(child, dict(changed=True, violations=1))
        ) as fit:
            row = await self.run_repair()
        self.assertTrue(fit.call_args.kwargs["allow_partial"])
        self.assertEqual(row["model"], self.new)
        self.assertFalse(row["attempts"][0]["accepted"])

    async def test_no_lesson_from_a_gap_or_no_gain(self):
        with patch.object(repair.stars, "_fit") as fit:
            for current, forced, probes in (
                (None, 0, 0),
                (0, 0, 0),
                (1, None, 1),
                (1, 1, 1),
                (1, 2, 1),
            ):
                self.current[0], self.target[0] = current, forced
                result = await self.run_repair()
                self.assertEqual(result["model"], self.new)
                self.assertEqual(result["stats"]["improved"], 0)
                self.assertEqual(result["stats"]["probes"], probes)
                self.assertEqual(result["stats"]["unfinished"], int(current is None))
            fit.assert_not_called()

    async def test_replay_rejects_lost_victory_new_gap_or_no_target_improvement(self):
        self.protected["bank"] = self.entries
        for self.actual in ([0, 1], [0, None], [1, 0]):
            result = await self.run_repair()
            self.assertEqual(result["model"], self.new)
            self.assertEqual(result["scores"], self.current)
            self.assertTrue(result["attempts"][0]["fit"]["changed"])
            self.assertFalse(result["attempts"][0]["accepted"])

    async def test_existing_gap_is_visible_and_cannot_supply_a_label(self):
        self.protected["bank"] = self.entries
        self.current[1] = self.actual[1] = None
        result = await self.run_repair()
        self.assertEqual(result["stats"]["probes"], 1)
        self.assertEqual(result["stats"]["remaining"], 1)
        self.assertEqual(result["scores"], [0, -1])
        self.assertTrue(result["stats"]["changed"])

    async def test_second_intervention_rejected_before_fit(self):
        async def game(task, team):
            g, frames = await self.game(task, team)
            if task["steps"][0] != "plan_trace":
                frames.append(dict(reply=2, stock=0, played=1))
            return g, frames

        with self.assertRaises(ExceptionGroup) as error:
            await self.run_repair(game)
        self.assertRegex(str(error.exception.exceptions[0]), "unexpected intervention")

    async def test_long_target_uses_full_continuation_and_checks_prefix(self):
        tamper = False

        async def game(task, team):
            if task["mode"] == "match":
                return await self.game(task, team)
            g, frames = await self.game(task, team)
            if task["steps"][0] != "plan_trace":
                frames.extend(dict(reply=i, stock=0, played=0) for i in range(2, 193))
                if task.get("full_trace"):
                    tail = deepcopy(self.frame)
                    tail["reply"] = 193
                    tail["plan"]["offers"][0]["inputs"][0] = 1
                    frames.append(tail)
                    if tamper:
                        frames[2]["stock"] = 1
            return g, frames

        result = await self.run_repair(game)
        self.assertEqual(result["attempts"][0]["fit"]["decisions"], 2)
        tamper = True
        with self.assertRaises(ExceptionGroup) as error:
            await self.run_repair(game)
        self.assertRegex(str(error.exception.exceptions[0]), "Inconsistent planner continuation")

    async def test_hard_budget_retries_the_same_parent_and_keeps_best(self):
        self.protected["bank"] = self.entries
        self.current = [1, 1]
        self.actual = [1, 0]

        async def game(task, team):
            if task["mode"] == "match" and team[-1] == self.first:
                return self.outcome(0 if team[0] == "a" else 1)
            return await self.game(task, team)

        a, b = [dict(self.parent, output_bias=[i]) for i in (0.5, 0.7)]
        self.first = self.store.put(encode(a))
        with patch.object(
            repair.stars, "_fit", side_effect=[(v, dict(changed=True)) for v in (a, b)]
        ) as fit:
            result = await self.run_repair(game, max_fits=2)
            self.assertEqual([c.args[0] for c in fit.call_args_list], [self.parent] * 2)
        self.assertEqual(result["stats"]["fits"], 2)
        self.assertEqual(result["model"][-1], self.first)
        self.assertEqual(result["scores"], [0, 1])
        self.assertEqual(result["stats"]["remaining"], 1)

    async def test_bad_request_stops_before_worker(self):
        for args in (dict(max_fits=0), dict(concurrency=24)):
            with self.assertRaises(ValueError):
                await self.run_repair(**args)
        with self.assertRaisesRegex(ValueError, "Excluded"):
            await repair.repair(self.store, None, self.protected, self.new, excluded={"recovery"})
        self.assertFalse(self.requests)

    def test_earlier_course_or_attack_disagreement_invalidates_later_change(self):
        x = self.frame
        y = dict(x, played=1, stock=1, reply=2)
        self.assertEqual(repair._pivot([x, y], [x, x])[:2], (1, 1))
        for z in (dict(x, attack=12), dict(x, line_course="tactical"), dict(x, after=[99])):
            self.assertIsNone(repair._pivot([x, y], [z, x]))
        self.assertIsNone(repair._pivot([y], [dict(x, plan=None)]))
        self.assertIsNone(repair._pivot([x] * 192 + [y], [x] * 193))
