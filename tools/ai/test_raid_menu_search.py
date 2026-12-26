"""Verify one complete native menu without a worker, Torch or saved weights."""

import math
import random
import sys
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import AsyncMock

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_continuations, raid_horizon
from tools.ai.raid_flow import menu_search, native
from tools.ai.raid_flow.store import fingerprint
from tools.ai.test_raid_continuations import game
from tools.ai.test_raid_flow_native import annotate


class MenuSearchTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.card = dict(family="training", split="train")
        self.team = ["opponent", "leaf", "policy", "value", "plan"]
        self.scores = [2, 0, 3]
        self.features = [[float(i)] + [0] * 104 + [0.25] * 8 for i in range(3)]
        self.tamper = None
        result, rows = self.simulate()
        for row in rows:
            row.pop("line_course")
            row.pop("plan")
        self.target = rows[1]["search_target"] = dict(
            stock_index=0,
            baseline_index=1,
            selected_index=1,
            visits=[1, 126, 1],
            budget=128,
            negative_limit=32,
            inputs=self.features,
            source_indices=[0, 1, 2],
            legal=3,
        )
        self.game = dict(
            **self.card,
            **result,
            attack=fingerprint(self.team[:2]),
            model=fingerprint([native.LEAGUE, *self.team[2:]]),
            frames=raid_horizon.sample_frames(rows, "menu"),
            sampled_replies=[1, 2, 3],
            plies=6,
            payout=dict(stars=2),
        )
        self.calls = []
        self.pool = AsyncMock()
        self.pool.run.side_effect = self.run_branch

    def simulate(self, action=0):
        steps = ["stock", dict(replay=dict(stock=0, action=action)), "stock"]
        result, rows = game(payout=lambda _: self.scores[action])(steps)
        annotate(rows)
        for row in rows:
            row["policy_inputs"] = self.features[row["played"]].copy()
            options = row["plan"]["offers"]
            for i, o in enumerate(options):
                o["source_index"] = i
                o["inputs"][:104] = self.features[i][:104]
            row["plan"]["offers"] = [options[2], options[0], options[1]]
        if action:
            del rows[1]["plan"]
        if self.tamper:
            self.tamper(action, result, rows)
        return result, rows

    async def run_branch(self, task, team):
        self.assertEqual(self.team, team)
        self.assertEqual(task["card"], self.card)
        self.assertEqual(task["mode"], "branch")
        self.assertIs(task["full_trace"], True)
        self.assertIsNone(task["teacher"])
        self.assertEqual(len(task["steps"]), raid_continuations.MAX_REPLY)
        changes = [(i, s) for i, s in enumerate(task["steps"]) if s != "plan_trace"]
        action = 0
        if changes:
            action = changes[0][1]["offer"]["action"]
            self.assertEqual(changes, [(1, dict(offer=dict(stock=0, action=action)))])
        self.calls.append(action)
        return self.simulate(action)

    async def collect(self):
        return await menu_search.collect(
            self.pool, self.card, self.team, self.game, seed=4, random_reply=False
        )

    async def test_planner_visit_count_is_trace_only_but_the_board_must_match(self):
        def annotate_visits(action, result, rows):
            for row in rows:
                if "plan" in row:
                    row["simulations"] = 24

        self.tamper = annotate_visits
        self.assertEqual((await self.collect())["status"], "verified")

        def change_board(action, result, rows):
            annotate_visits(action, result, rows)
            rows[0]["after"] = ["changed"]

        self.tamper = change_board
        with self.assertRaisesRegex(ValueError, "Inconsistent sampled prefix"):
            await self.collect()

    async def test_fused_trace_skips_only_stock_and_checks_every_prefix(self):
        expected = await self.collect()
        self.assertEqual(self.calls, [0, 2, 1])
        self.calls.clear()
        result, path = self.simulate()
        for row in (path[0], path[-1]):
            del row["plan"]

        async def submit():
            return await menu_search.collect(
                self.pool,
                self.card,
                self.team,
                self.game,
                seed=4,
                random_reply=False,
                trace=[result, path],
            )

        self.assertEqual(await submit(), expected)
        self.assertEqual(self.calls, [2, 1])
        path[0]["after"] = ["changed"]
        with self.assertRaisesRegex(ValueError, "Inconsistent sampled prefix"):
            await submit()
        self.assertEqual(self.calls, [2, 1])

    async def test_stock_first_then_every_offer_once_in_parent_order(self):
        original = deepcopy(self.game)
        report = await self.collect()
        self.assertEqual(report["status"], "verified")
        self.assertEqual(report["reply"], 2)
        menu = report["menu"]
        self.assertEqual(self.calls, [0, 2, 1])
        self.assertEqual(menu["digests"][0], self.game["digest"])
        self.assertEqual(menu["inputs"], [self.features[i] for i in self.calls])
        self.assertEqual(menu["actions"], self.calls)
        self.assertEqual(menu["sources"], self.calls)
        self.assertEqual(menu["scores"], [2, 3, 0])
        self.assertEqual(menu["family"], self.card["family"])
        self.assertEqual(menu["split"], "train")
        self.assertEqual(self.game, original)

    async def test_ties_unsettled_and_float32_conflicts_never_produce_labels(self):
        for scores, status in (
            ([2, 2, 2], "tie"),
            ([2, 1, None], "unsettled"),
            ([2, 1, 0], "alias"),
        ):
            self.scores = scores
            if status == "alias":
                self.features[2][0] = 1 + 1e-10
            report = await self.collect()
            self.assertEqual(report, dict(status=status, reply=2, menu=None))
        # Two commands with the same inference features and score are consistent.
        self.scores = [2, 0, 0]
        self.assertEqual((await self.collect())["status"], "verified")

    async def test_one_missing_result_or_worker_failure_cannot_create_a_partial_menu(self):
        def fail(action, result, rows):
            if action == 1:
                raise TimeoutError("worker unavailable")

        self.tamper = fail
        with self.assertRaises(TimeoutError):
            await self.collect()

    async def test_ulp_drift_abstains_without_hiding_other_corruption(self):
        near = math.nextafter(1.0, 2.0)
        self.target["inputs"] = deepcopy(self.features)
        self.target["inputs"][1][0] = near
        self.assertEqual((await self.collect())["status"], "rounding")
        self.target["inputs"][1][0] = math.nextafter(near, 2.0)
        with self.assertRaisesRegex(ValueError, "policy inputs"):
            await self.collect()
        self.target["inputs"] = self.features

        def drift(action, result, rows):
            if action == 1:
                rows[1]["policy_inputs"][0] = near

        self.tamper = drift
        self.assertEqual(await self.collect(), dict(status="rounding", reply=2, menu=None))
        self.target["inputs"] = deepcopy(self.features)
        self.target["inputs"][2][0] = 4.0
        with self.assertRaisesRegex(ValueError, "policy inputs"):
            await self.collect()

    async def test_no_candidate_or_incomplete_menu(self):
        self.tamper = lambda a, r, p: p[1]["plan"].update(offers=[])
        self.assertEqual((await self.collect())["status"], "no_menu")
        del self.game["frames"][1]["search_target"]
        self.assertEqual((await self.collect())["status"], "no_target")
        self.assertEqual(self.calls, [0])

    def test_seeded_random_uses_each_eligible_reply_and_ignores_teacher_preference(self):
        _, path = self.simulate()
        candidates = [deepcopy(dict(self.game["frames"][1], reply=i)) for i in [1, 2, 3]]
        candidates[0]["search_target"]["selected_index"] = 0
        candidates[2]["search_target"]["selected_index"] = 0

        def choose(seed, random_reply):
            return menu_search._choose(self.card, candidates, path, seed, random_reply)["reply"]

        self.assertEqual(choose(32, False), 2)
        draws = [random.Random(fingerprint([i, self.card])).choice([1, 2, 3]) for i in range(24)]
        self.assertEqual(set(draws), {1, 2, 3})
        self.assertEqual([choose(i, True) for i in range(24)], draws)
        candidates[1]["search_target"]["selected_index"] = 0
        self.assertEqual([choose(i, False) for i in range(24)], draws)

    async def test_bound_to_actual_team_and_training_family(self):
        for key in ["attack", "model", "split", "family"]:
            old = self.game[key]
            self.game[key] = "changed"
            with self.assertRaises(ValueError):
                await self.collect()
            self.game[key] = old
        self.pool.run.assert_not_awaited()

    async def test_rejects_modified_stock_and_forced_or_misidentified_siblings(self):
        for action, edit in [
            (0, lambda r, p: r.update(digest="0" * 64)),
            (0, lambda r, p: p[-1].update(after=[42])),
            (0, lambda r, p: p[1]["plan"]["offers"][0].update(action=0)),
            (0, lambda r, p: p[1]["plan"]["offers"][0].update(source_index=0)),
            (1, lambda r, p: r.update(digest=self.game["digest"])),
            (1, lambda r, p: p[0].update(after=[42])),
            (1, lambda r, p: p[0].update(line_course="garrison")),
            (1, lambda r, p: p[1].update(played=2)),
            (1, lambda r, p: p[1].update(line_course="tactical")),
            (1, lambda r, p: p[1].update(line_offered=False)),
            (1, lambda r, p: p[1].update(policy_inputs=self.features[2])),
            (1, lambda r, p: p[2].update(played=1)),
        ]:
            self.tamper = (
                lambda a, r, p, key=action, change=edit: change(r, p) if a == key else None
            )
            with self.subTest(edit=edit), self.assertRaises(ValueError):
                await self.collect()


if __name__ == "__main__":
    unittest.main()
