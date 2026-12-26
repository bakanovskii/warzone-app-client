"""Small deterministic self-play league. Uses real flow scheduling and confirmation."""

import asyncio
import io
import json
import sys
import tempfile
import threading
import time
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import run_raid_research as runner
from tools.ai.raid_flow import panels, plans
from tools.ai.raid_flow.store import Store, fingerprint
from tools.ai.raid_research import Branch, Research, alternative, checkpoint, fork, screen
from tools.ai.test_raid_flow import Decks, FakeSlot


class Training:
    def __init__(self):
        self.updates = []

    def __call__(self, parent, batches, signals, allowed):
        i = parent["version"] + 1
        if hasattr(self, "lock"):
            assert self.lock.locked()
            self.threads.setdefault(i, set()).add(threading.current_thread())
        assert parent == self.store.find(f"students/{i - 1}")
        assert all(g["defence"]["split"] == "train" for batch in batches for g in batch)
        if i > 1:
            state = self.store.json(parent["adam"])
            assert state["step"] == i - 1 and state["heads"] == parent["team"][:4]
        self.updates.append((self.store.name, i))
        keys = [self.store.put_json([p, parent["team"][4], i]) for p in parent["team"][:4]]
        adam = self.store.put_json(dict(heads=keys, step=i))
        return keys + parent["team"][4:], adam, {}


class Arena:
    def __init__(self, root):
        self.root = root
        self.slot = FakeSlot()
        self.counts = {}
        self.matches = []
        self.fail = None

    async def run(self, task, team):
        c = task["card"]
        if task["mode"] != "match":
            assert c["split"] == "train"
            return (await self.slot(None, task, team))["data"]
        if self.fail == c["family"]:
            self.fail = None
            raise RuntimeError("interrupted")
        self.matches.append((c["split"], c["family"], team))

        def result(n):
            return dict(stop="terminal", stars=n)

        if c["split"] == "tune":
            assert not self.root.find("research/selection")
            return result(0 if team[4] == self.preferred else 1)
        if c["split"] == "valid":
            assert self.root.find("research/selection") and self.root.find("frozen")
            return [result(1), result(0)] if task.get("pair") else result(1)
        if not task.get("pair"):
            return result(1)
        # Rejected after head update. Only the research fork may inherit it.
        return [result(1), result(2)]


class LeagueTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.enterContext(redirect_stdout(io.StringIO()))
        self.enterContext(
            patch(
                "tools.ai.raid_flow.engine.shutil.disk_usage",
                return_value=type("Disk", (), {"free": 32 << 30}),
            )
        )
        self.root = Store(tmp.name)
        self.training = Training()
        self.arena = Arena(self.root)
        self.decks = Decks(steps=10)
        self.decks.registry = {}
        self.decks.identities = {
            c["family"]: [c["position"]["layout"], split]
            for split in ("train", "tune", "valid")
            for i in range(1, 11)
            for c in self.decks.get(split, i)
        }
        self.root.record("exclusions", self.decks.identities)
        self.teams = [[self.root.put_json([i, j]) for j in range(5)] for i in range(3)]
        self.proposals = {n: self.root.put_json(["plan", n]) for n in (1, 2)}
        self.arena.preferred = self.proposals[1]
        self.original = plans.train_plan
        self.enterContext(patch.object(plans, "train_plan", self.plan))
        self.enterContext(patch.object(plans, "propose", lambda s, k, t: (dict(changed=False), k)))

    def league(self, width=3):
        return Research(
            self.root,
            self.arena,
            self.decks,
            self.teams[0],
            self.teams[1:],
            [t[:2] for t in self.teams[1:]],
            [],
            self.training,
            width=width,
        )

    async def plan(self, store, pool, decks, index, source, history, actors, **kwargs):
        # Fabricate only the local planner's offered weights. Commit, transfer,
        # rollout collection, replay, selection and final evaluation are real.
        proposal = self.proposals.get(index)
        old = source["team"][4]
        if store.name != "base" or proposal is None:
            return await self.original(store, pool, decks, index, source, history, actors, **kwargs)
        panel = plans.fresh_panel(
            decks,
            index,
            source["team"],
            actors,
            kwargs["round_at_depth"],
            current_only=source["version"] == 2 * index - 1,
        )
        fresh = [e["card"]["family"] for e in panel]
        row = dict(
            parent=fingerprint(source),
            version=source["version"],
            plan=proposal,
            feedback_plan=old,
            panel=store.put_json(panel),
            baseline=store.put_json({f: dict(stars=1) for f in fresh}),
            outcomes=store.put_json({f: dict(free=dict(stars=0)) for f in fresh}),
            allowed=fresh,
            fresh=fresh,
            pairs=store.put_json([]),
            history=[
                dict(
                    fit=dict(changed=True, source=old, output=proposal), results=dict(eligible=True)
                )
            ],
            chosen=1,
            direct=store.put_json([]),
            challenges=[],
            pending=[],
            recent=[],
        )
        return store.record(f"plans/{index}", row)

    async def test_shared_incumbent_compares_students_only_on_tune(self):
        branches = [Branch(self.root, "base"), Branch(self.root, "b" + "1" * 24)]
        incumbent = self.teams[0][2:]
        control = self.teams[1]
        candidate = self.teams[2][:4] + [self.arena.preferred]
        for branch, team in zip(branches, [control, candidate], strict=True):
            branch.record("students/8", dict(version=8, team=team, safety=dict(defence=incumbent)))
        args = (self.root, self.arena, self.decks, self.teams[1:], branches, 8, [1, 2])
        winner = await screen(*args, training_league=True)
        self.assertIs(winner, branches[1])
        schedule = self.root.find("research/tune/8/schedule")
        self.assertTrue(schedule["compare_students"])
        self.assertEqual(schedule["defences"], [control[2:], candidate[2:]])
        self.assertEqual(panels.playing_team(checkpoint(winner, 8))[2:], incumbent)
        before = len(self.arena.matches)
        self.assertIs(await screen(*args, training_league=True), winner)
        self.assertEqual(len(self.arena.matches), before)
        self.assertTrue(all(split == "tune" for split, _, _ in self.arena.matches))
        self.assertIsNone(self.root.find("confirmed/weights"))

    async def test_distinct_approved_defences_still_take_priority(self):
        branches = [Branch(self.root, "base"), Branch(self.root, "b" + "1" * 24)]
        approved = [self.teams[0][2:], self.teams[1][2:]]
        for branch, defence in zip(branches, approved, strict=True):
            branch.record(
                "students/8", dict(version=8, team=self.teams[2], safety=dict(defence=defence))
            )
        await screen(
            self.root,
            self.arena,
            self.decks,
            self.teams[1:],
            branches,
            8,
            [1, 2],
            training_league=True,
        )
        schedule = self.root.find("research/tune/8/schedule")
        self.assertFalse(schedule["compare_students"])
        self.assertEqual(schedule["defences"], approved)

    async def test_complete_branch_checkpoint_and_only_one_strict_final(self):
        league = self.league()
        selection = await league.train()
        self.assertEqual(selection["version"], 8)
        self.assertEqual(selection["team"][4], self.proposals[1])
        self.assertEqual(len(self.root.find("research/rounds/4")["active"]), 3)
        self.assertFalse(any(s == "valid" for s, *_ in self.arena.matches))
        self.assertIsNone(self.root.find("confirmed/weights"))
        base = Branch(self.root, "base")
        child = Branch(self.root, selection["name"])
        self.assertFalse(checkpoint(base, 2)["transfer"]["accepted"])
        self.assertEqual(checkpoint(child, 2)["adam"], checkpoint(base, 2)["adam"])
        self.assertNotEqual(checkpoint(child, 8)["adam"], checkpoint(base, 8)["adam"])
        self.assertEqual(child.find("samples/4")["snapshot"], fingerprint(checkpoint(base, 1)))
        self.assertEqual(child.find("samples/5")["snapshot"], fingerprint(checkpoint(child, 2)))
        self.assertIsNone(child.find("samples/9"))
        self.assertEqual(len(self.root.find("research/tune/8/schedule")["blocks"]), 6)
        with self.assertRaisesRegex(ValueError, "sealed"):
            await league.train()
        self.arena.fail = "valid/1/0"
        with self.assertRaisesRegex(RuntimeError, "interrupted"):
            await league.confirm()
        self.assertIsNone(self.root.find("final"))
        frozen = self.root.find("frozen")
        self.assertEqual(frozen["trial"], selection["team"])
        self.assertEqual(frozen["checkpoint"], fingerprint(checkpoint(self.root, 8)))
        self.assertEqual(checkpoint(self.root, 8), checkpoint(child, 8))
        previous = len(self.training.updates)
        final = await self.league().confirm()
        self.assertEqual(previous, len(self.training.updates))
        # The tiny test has favourable scores but cannot pass the real 1300-map minimum.
        self.assertEqual(final["confirmed"], self.teams[0])
        self.assertFalse(final["defence"]["promote"])
        self.assertFalse(final["deployment"])
        calls = len(self.arena.matches)
        self.assertEqual(await self.league().confirm(), final)
        self.assertEqual(len(self.arena.matches), calls)

    async def test_resume_half_screen_preserves_tune_cards_and_optimizer(self):
        self.arena.fail = "tune/2/0"
        with self.assertRaisesRegex(RuntimeError, "interrupted"):
            await self.league().train()
        self.assertIsNone(self.root.find("research/selection"))
        work = self.training.updates.copy()
        finished = self.root.find("research/tune/8/block/1")
        self.assertTrue(finished)
        first = sum(f.startswith("tune/1/") for _, f, _ in self.arena.matches)
        await self.league().train()
        self.assertEqual(work, self.training.updates)
        self.assertEqual(first, sum(f.startswith("tune/1/") for _, f, _ in self.arena.matches))
        with self.assertRaisesRegex(ValueError, "Conflicting"):
            self.league(2)

    async def test_fork_excludes_future_samples_and_validation(self):
        base = Branch(self.root, "base")
        await self.league().flow(base).train(through=4)
        base.record("final", dict(unrelated=True))
        child = fork(base, 2)
        self.assertIsNone(child.find("samples/3"))
        self.assertIsNone(child.find("plans/2"))
        self.assertIsNone(child.find("final"))
        self.assertEqual(child.name, fork(base, 2).name)
        with self.assertRaisesRegex(ValueError, "non-TUNE"):
            self.decks.train.add("tune/1/0")
            await screen(
                self.root, self.arena, self.decks, self.teams[1:], [base, child], 2, [1, 2]
            )

    async def test_broken_proposal_and_missing_selection_fail_closed(self):
        base = Branch(self.root, "base")
        league = self.league()
        await league.flow(base).train(through=2)
        before = base.find

        def wrong(name):
            r = before(name)
            if name == "students/2":
                r["transfer"]["proposed"] = self.proposals[2]
            return r

        with patch.object(base, "find", wrong), self.assertRaisesRegex(ValueError, "Unbound"):
            alternative(base, 2)
        with self.assertRaisesRegex(ValueError, "selection"):
            await league.confirm()

    async def test_no_proposals_no_extra_candidates(self):
        self.proposals.clear()
        selected = await self.league().train()
        self.assertEqual(selected["name"], "base")
        self.assertEqual(len(self.training.updates), 8)
        # A fixed planner still needs one unaided replay per TRAIN position
        # after each two neural updates. It cannot start a TUNE tournament.
        base = Branch(self.root, "base")
        expected = sum(len(base.find(f"plans/{i}")["allowed"]) for i in range(1, 5))
        self.assertGreater(expected, 0)
        self.assertEqual(len(self.arena.matches), expected)
        self.assertTrue(all(s == "train" and len(t) == 5 for s, _, t in self.arena.matches))
        self.assertIsNone(self.root.find("research/tune/8/decision"))

    async def test_three_simultaneous_planners_share_one_learner_lock(self):
        league = self.league()
        self.training.lock = league.update_lock
        self.training.threads = {}
        waiting = set()
        barrier = asyncio.Barrier(3)

        async def together(store, pool, decks, index, *args, **kwargs):
            if index == 3:
                waiting.add(store.name)
                await asyncio.wait_for(barrier.wait(), 5)
            return await self.plan(store, pool, decks, index, *args, **kwargs)

        with patch.object(plans, "train_plan", together):
            await league.train()
        self.assertEqual(waiting, set(self.root.find("research/rounds/4")["active"]))
        self.assertFalse(league.update_lock.locked())
        self.assertEqual(len(self.training.threads[5] | self.training.threads[6]), 1)

    async def test_young_branch_survives_change_of_leader_until_second_tournament(self):
        self.decks.steps = 16
        self.decks.train = Decks(16).train
        self.proposals[3] = self.proposals.pop(2)
        league = self.league()
        selected = await league.train()
        first = self.root.find("research/tune/8/schedule")
        last = self.root.find("research/tune/14/schedule")
        leader = selected["name"]
        young = self.root.find("research/rounds/6")["active"][2]
        self.assertEqual(first["names"], ["base", leader])
        self.assertEqual(first["blocks"], [1, 2])
        self.assertEqual(last["names"], [leader, young])
        self.assertEqual(last["blocks"], [3, 4, 5, 6])
        self.assertNotIn(("base", 9), self.training.updates)
        self.assertIn((young, 14), self.training.updates)
        self.assertEqual(selected["version"], 14)
        self.assertFalse(any(s == "valid" for s, *_ in self.arena.matches))
        await league.confirm()
        self.assertEqual(checkpoint(self.root, 14), checkpoint(Branch(self.root, leader), 14))

    async def test_run_resume_completed_final_without_workers_and_reject_wrong_closure(self):
        path = self.root.path / "manifest.json"
        path.write_text(
            json.dumps(
                dict(
                    steps=10,
                    registry={},
                    lab=".",
                    hosts=dict(fast=dict(branch_priority=2), slow=dict(reuse_arena=False)),
                    reuse_arena=True,
                    split_forks=True,
                    worker=fingerprint({}),
                    code=fingerprint(runner.native.dependencies()),
                )
            )
        )
        inputs = self.teams[0], self.teams[1:], [t[:2] for t in self.teams[1:]], []
        self.enterContext(patch.object(runner.native, "sources", return_value=inputs))
        self.enterContext(patch.object(runner, "Decks", return_value=self.decks))
        self.enterContext(patch.object(runner, "pack_paths", return_value={}))
        self.enterContext(patch.object(runner, "Learner", return_value=self.training))
        pool = self.enterContext(patch.object(runner, "Pool", return_value=self.arena))
        launch = self.enterContext(patch.object(runner.native, "actors", new_callable=AsyncMock))
        self.training.prepare = Mock()
        self.arena.start = Mock()
        self.arena.monitor = AsyncMock()
        self.arena.close = AsyncMock()
        get = self.decks.get

        def cards(split, i):
            batch = get(split, i)
            for c in batch:
                c["position"]["units"] = []
            return batch

        self.decks.get = cards
        args = path, self.root.path, time.time() + 180, 60, 3
        with tempfile.TemporaryDirectory() as scratch:
            manifest = path.read_bytes()
            path.write_text(json.dumps(dict(json.loads(manifest), split_forks="false")))
            with self.assertRaisesRegex(ValueError, "split_forks"):
                await runner.run(path, scratch, None, None, 3, check_only=True)
            path.write_bytes(manifest)

            def legacy(split, i):
                if split == "valid" and i == self.decks.blocks:
                    raise ValueError("Unexpected combat balance")
                return cards(split, i)

            with (
                patch.object(self.decks, "get", legacy),
                self.assertRaisesRegex(ValueError, "balance"),
            ):
                await runner.run(path, scratch, None, None, 3, check_only=True)
            verified = await runner.run(path, scratch, None, None, 3, check_only=True)
        self.assertEqual(verified["updates"], 8)
        self.assertIsNone(self.root.find("allocation"))
        launch.assert_not_awaited()
        self.training.prepare.assert_not_called()
        final = await runner.run(*args)
        hosts = launch.await_args.args[4]
        self.assertTrue(hosts["fast"]["reuse_arena"])
        self.assertFalse(hosts["slow"]["reuse_arena"])
        self.assertEqual(pool.call_args.kwargs, dict(split_forks=True, branch_priority={"fast": 2}))
        self.assertEqual(verified["signature"], self.root.find("protocol")["signature"])
        self.assertEqual(await runner.run(*args), final)
        self.arena.close.assert_awaited_once()
        launch.assert_awaited_once()
        self.training.prepare.assert_called_once()
        find = Store.find

        def changed(store, name):
            return {} if name == "closed" else find(store, name)

        with patch.object(Store, "find", changed), self.assertRaisesRegex(ValueError, "nominee"):
            await runner.run(*args)
        launch.assert_awaited_once()
