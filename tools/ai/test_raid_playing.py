"""Tournament eligibility must follow the approved defence, independently of Adam."""

import io
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_research as research
from tools.ai.raid_flow import defence_guard, panels, plans
from tools.ai.raid_flow.engine import Flow
from tools.ai.raid_flow.store import Store, fingerprint
from tools.ai.test_raid_flow import Decks
from tools.ai.test_raid_research import Arena, Training


class TournamentTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Store(tmp.name)
        self.decks = Decks(steps=2)
        self.decks.registry = {}
        self.decks.identities = {
            c["family"]: [self.decks.geometry(c["position"]), "tune"]
            for i in [1, 2]
            for c in self.decks.get("tune", i)
        }
        teams = [[self.store.put_json([t, k]) for k in range(5)] for t in range(5)]
        self.start, self.raw, self.other, *self.controls = teams
        self.approved = self.raw[:2] + self.other[2:]
        self.recorded = []

    async def run_game(self, task, team):
        self.assertEqual(task["mode"], "match")
        self.recorded.append(team)
        self.assertNotEqual(team[2:5], self.raw[2:])
        if task.get("pair"):
            self.assertNotEqual(team[5:], self.raw[2:])
            return [dict(stop="terminal", stars=1), dict(stop="terminal", stars=0)]
        return dict(stop="terminal", stars=int(team[2:] != self.approved[2:]))

    def student(self, parent, step):
        return dict(
            team=self.raw,
            safety=defence_guard.state(self.approved[2:]),
            version=step,
            parent=fingerprint(parent),
            memory=self.store.put_json([]),
            adam=self.store.put_json(self.raw[:4]),
            updates={},
        )

    def test_explicit_safety_cannot_fall_back_to_the_unreviewed_learner(self):
        self.assertEqual(panels.playing_team(dict(team=self.raw)), self.raw)
        for bad in [None, {}, dict(defence=self.raw), dict(defence="abc")]:
            with self.assertRaisesRegex(ValueError, "approved defence"):
                panels.playing_team(dict(team=self.raw, safety=bad))

    async def test_cannot_resume_a_guarded_series_without_the_defence(self):
        flow = Flow(
            self.store,
            None,
            self.decks,
            self.start,
            self.controls,
            [],
            [],
            None,
            nomination="latest",
            guard_defence=True,
        )
        row = self.student(flow.zero, 1)
        row.pop("safety")
        self.store.record("students/1", row)
        with self.assertRaisesRegex(ValueError, "Missing defence review"):
            await flow.train()
        with self.assertRaisesRegex(ValueError, "Missing defence review"):
            flow.seal()
        self.assertIsNone(self.store.find("closed"))

    async def check_freeze(self, nomination):
        pool = SimpleNamespace(run=self.run_game)
        flow = Flow(
            self.store,
            pool,
            self.decks,
            self.start,
            self.controls,
            [],
            [],
            None,
            nomination=nomination,
            guard_defence=True,
        )
        # A deadline may arrive on an odd step before the next planner check.
        row = self.store.record("students/1", self.student(flow.zero, 1))
        with patch(
            "tools.ai.raid_pair_selection.select_cross", return_value=[dict(index=1), dict(index=0)]
        ):
            frozen = await flow.freeze()
        self.assertEqual(frozen["trial"], self.approved)
        self.assertEqual(self.store.find("latest/weights"), self.raw)
        self.assertEqual(self.store.find("playing/weights"), self.approved)
        self.assertEqual(self.store.find("nominee/weights"), self.approved)
        self.assertEqual(self.store.json(row["adam"]), self.raw[:4])
        invalid = dict(
            frozen, trial=self.raw, roster=panels.roster(self.start, self.raw, self.controls)
        )
        count = len(self.recorded)
        with self.assertRaisesRegex(ValueError, "nominee"):
            await panels.confirm(self.store, pool, self.decks, invalid, self.controls)
        self.assertEqual(len(self.recorded), count)
        with patch(
            "tools.ai.raid_pair_selection.confirm_fixed",
            return_value=[dict(promote=True) for _ in range(2)],
        ):
            result = await panels.confirm(self.store, pool, self.decks, frozen, self.controls)
        self.assertEqual(
            panels.verify_final(self.store, self.decks, self.start, self.controls), result
        )
        return result

    async def test_latest_uses_approved_team_and_rejects_bad_publication_on_restart(self):
        result = await self.check_freeze("latest")
        self.assertEqual(result["confirmed"], self.approved)
        (self.store.path / "confirmed" / "policy.json").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "Conflicting"):
            panels.verify_final(self.store, self.decks, self.start, self.controls)

    async def test_screened_diagnostic_side_is_ineligible_even_if_valid_wins(self):
        result = await self.check_freeze("screened")
        self.assertEqual(result["confirmed"], self.approved[:2] + self.start[2:])
        self.assertEqual(self.store.find("screen/1/schedule")["student"], self.approved)
        find = self.store.find

        def wrong(name):
            item = find(name)
            if name == "screen/1/schedule":
                item["student"] = self.raw
            return item

        with patch.object(self.store, "find", wrong), self.assertRaisesRegex(ValueError, "history"):
            panels.verify_final(self.store, self.decks, self.start, self.controls)

    async def test_research_tune_uses_the_protected_team(self):
        branches = [research.Branch(self.store, name) for name in ("base", "b" + "1" * 24)]
        for b, defence in zip(branches, [self.start[2:], self.approved[2:]], strict=True):
            b.record("students/2", dict(version=2, team=self.raw, safety=dict(defence=defence)))
        pool = SimpleNamespace(run=self.run_game)
        winner = await research.screen(
            self.store, pool, self.decks, self.controls, branches, 2, [1, 2]
        )
        self.assertEqual(winner, branches[1])
        self.assertEqual(
            self.store.find("research/tune/2/schedule")["defences"],
            [self.start[2:], self.approved[2:]],
        )

    async def test_research_long_memory_resumes_validation_with_approved_defence(self):
        arena = Arena(self.store)
        learner = Training()
        self.decks = Decks(steps=8)
        self.decks.registry = {}
        self.store.record("exclusions", {})

        async def game(task, team):
            if task["card"]["split"] == "valid" and not task.get("pair"):
                self.assertEqual(team[2:], self.start[2:])
                return dict(stop="terminal", stars=1)
            return await arena.run(task, team)

        def league():
            return research.Research(
                self.store,
                SimpleNamespace(run=game, counts={}),
                self.decks,
                self.start,
                self.controls,
                [t[:2] for t in self.controls],
                [],
                learner,
                long_memory=True,
                guard_defence=True,
            )

        with (
            redirect_stdout(io.StringIO()),
            patch(
                "tools.ai.raid_flow.engine.shutil.disk_usage",
                return_value=SimpleNamespace(free=32 << 30),
            ),
            patch.object(plans, "propose", lambda s, k, t: (dict(changed=False), k)),
        ):
            selection = await league().train()
            source, row = league().selected()
            self.assertEqual(selection["team"], row["team"][:2] + self.start[2:])
            self.assertNotEqual(row["team"], selection["team"])
            self.assertEqual(
                source.find("samples/6")["snapshot"], fingerprint(source.find("students/5"))
            )
            arena.fail = "valid/1/0"
            with self.assertRaisesRegex(RuntimeError, "interrupted"):
                await league().confirm()
            self.assertEqual(self.store.find("frozen")["trial"], selection["team"])
            self.assertEqual(self.store.find("latest/weights"), row["team"])
            final = await league().confirm()
            self.assertTrue(final["defence"]["diagnostic_only"])
            self.assertEqual(final["confirmed"], self.start)
            self.assertEqual(len(learner.updates), 6)
            self.assertEqual(league().selected()[1], self.store.find("students/6"))

    def test_long_memory_fork_keeps_approved_team_and_discards_stale_rescues(self):
        base = research.Branch(self.store, "base")
        child = research.Branch(self.store, "b" + "2" * 24)
        initial = base.record("students/0", dict(team=self.start, version=0))
        first = dict(family="first")
        second = dict(family="other")
        pending = dict(defence=self.raw[2:], pairs=base.put_json([first, second]))
        parent = initial
        for i in (1, 2):
            if i == 2:
                plan = base.record(
                    "plans/1",
                    dict(version=1, parent=fingerprint(parent), pairs=base.put_json([first])),
                )
            records = [dict(actor_version=parent["version"])]
            base.record(
                f"samples/{i}",
                dict(snapshot=fingerprint(parent), records=records, long_memory=True),
            )
            parent = base.record(
                f"students/{i}",
                dict(
                    self.student(parent, i),
                    samples=fingerprint(records),
                    feedback=fingerprint(plan if i == 2 else None),
                    comparisons=pending["pairs"] if i == 2 else None,
                    next_pairs=pending,
                ),
            )
        copied = research.copy_prefix(base, child, 2, origin=dict(plan=self.start[4]))
        self.assertEqual(panels.playing_team(copied), self.approved)
        self.assertEqual(copied["team"][4], self.start[4])
        self.assertEqual(copied["adam"], parent["adam"])
        self.assertNotIn("next_pairs", copied)
        self.assertEqual(child.json(copied["comparisons"]), [first, second])
        find = base.find
        stale = dict(plan, version=0, parent=fingerprint(initial))

        def delayed(path):
            if path == "plans/1":
                return stale
            row = find(path)
            return dict(row, feedback=fingerprint(stale)) if path == "students/2" else row

        with (
            patch.object(base, "find", delayed),
            self.assertRaisesRegex(ValueError, "training phase"),
        ):
            research.copy_prefix(base, child, 2, origin=dict(plan=self.start[4]))

        for name, changes, error in [
            ("samples/2", dict(snapshot=fingerprint(initial)), "rollout"),
            ("samples/2", dict(long_memory=False), "rollout"),
            ("students/2", dict(comparisons=plan["pairs"]), "rescue comparisons"),
        ]:

            def wrong(path, name=name, changes=changes):
                row = find(path)
                return dict(row, **changes) if path == name else row

            with patch.object(base, "find", wrong), self.assertRaisesRegex(ValueError, error):
                research.copy_prefix(base, child, 2, origin=dict(plan=self.start[4]))
