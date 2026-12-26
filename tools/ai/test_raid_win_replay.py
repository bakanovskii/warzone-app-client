"""Verify archival selection and free rollouts used by a planner update."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import AsyncMock

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow.decks import geometry
from tools.ai.raid_flow.store import Store, fingerprint
from tools.ai.raid_win_replay import rebuild, sources, transfer
from tools.ai.test_raid_win_bank import example


def deployment(family, offset):
    head = dict(id=1000, own=False, x=1, y=1, w=1, h=1, kind="building")
    return dict(
        family=family,
        split="train",
        bot=True,
        mission=dict(opponent=dict(name="")),
        placement="empirical",
        position=dict(
            units=[head, dict(head, id=1022, x=offset, distance=3)],
            unit_balance_v2=True,
            unit_balance_v3=True,
            unit_balance_v4=True,
            result=None,
            pvp=dict(messages=[]),
            phase="battle",
        ),
    )


class ReplayTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        store = self.store = Store(tmp.name)
        _, self.team, _, self.goal, self.frame = example()
        student = store.record("students/2", dict(team=self.team))
        games = [
            dict(card=deployment(f, j + 2), actor=self.team[:2])
            for j, f in enumerate(["first", "lost", "second", "history"])
        ]
        self.registry = {
            entry["card"]["family"]: [geometry(entry["card"]["position"]), "train"]
            for entry in games
        }
        scores = dict.fromkeys(self.registry, self.goal)
        scores["lost"] = dict(self.goal, stars=1)
        phase = store.record(
            "plans/2",
            dict(
                allowed=sorted(self.registry),
                panel=store.put_json(games),
                baseline=store.put_json(scores),
                prior=store.put_json(dict(history={})),
                version=2,
                parent=fingerprint(student),
            ),
        )
        store.record("students/3", dict(parent=fingerprint(student), feedback=fingerprint(phase)))

    def test_skip_an_uncommitted_planner_after_a_series_stops(self):
        self.store.record("students/4", dict(team=self.team))
        self.store.record("plans/3", dict(version=4, parent=fingerprint(dict(team=self.team))))
        with self.assertRaisesRegex(ValueError, "Uncommitted"):
            sources(self.store, 3, self.registry)

    async def test_old_wins_need_a_new_free_victory_before_fitting(self):
        rows = sources(self.store, 2, self.registry)
        self.assertEqual([x["card"]["family"] for x in rows], ["first", "second"])
        self.assertTrue(all(x["card"]["position"]["units"][1]["distance"] == 4 for x in rows))
        pool = AsyncMock()
        pool.run.side_effect = [(self.goal, [self.frame]), (dict(self.goal, stars=2), [])]
        result = await rebuild(self.store, pool, rows, self.team[2:], excluded=set())
        first, second = result["games"]
        self.assertEqual(self.store.json(first["path"])["family"], "first")
        self.assertIsNone(second["path"])
        self.assertEqual(second["score"], 2)
        for call in pool.run.await_args_list:
            job, team = call.args
            self.assertEqual(team, self.team)
            self.assertEqual(set(job["steps"]), {"plan_trace"})
            self.assertIsNone(job["teacher"])

    async def test_reject_overlap_before_requesting_a_match(self):
        rows = sources(self.store, 2, self.registry)
        pool = AsyncMock()
        with self.assertRaises(ValueError):
            await rebuild(self.store, pool, rows, self.team[2:], excluded={"second"})
        with self.assertRaises(ValueError):
            await rebuild(self.store, pool, rows * 2, self.team[2:], excluded=set())
        pool.run.assert_not_called()
        self.registry["first"][1] = "valid"
        with self.assertRaises(ValueError):
            sources(self.store, 2, self.registry)

    def test_turnover_counts_gaps_separately_and_keeps_both_attacks_together(self):
        maps = [
            dict(case=0, family="a", geometry="1", rows=[dict(x=1, y=0), dict(x=0, y=3)]),
            dict(case=0, family="b", geometry="2", rows=[dict(x=0, y=-1), dict(x=2, y=0)]),
        ]
        data = transfer(maps, "x", "y", draws=10)
        self.assertEqual(data["totals"]["pairs"], 3)
        self.assertEqual(data["effects"]["pairs"], 2)
        self.assertEqual(data["turnover"]["gains"], 2)
        self.assertEqual(data["turnover"]["losses"], 1)
        self.assertEqual(data["turnover"]["new_gaps"], 1)
        self.assertEqual(data["turnover"]["stars_saved"], 0)
        self.assertEqual(data["opponents"][0]["gains"], 1)
        self.assertEqual(data["opponents"][1]["losses"], 1)
