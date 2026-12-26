"""Offline flow contract. No native battles, optimizer steps, devices or network."""

import asyncio
import io
import sys
import tempfile
import threading
import time
import unittest
from collections import Counter
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import AsyncMock, patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import actor, panels, plans, retention, sampling
from tools.ai.raid_flow.__main__ import actors, bind, check_models, continuation, verify_sampling
from tools.ai.raid_flow.engine import Flow, train_group
from tools.ai.raid_flow.native import LEAGUE
from tools.ai.raid_flow.pool import Pool
from tools.ai.raid_flow.store import Store, encode, fingerprint


class Decks:
    blocks = 2

    def __init__(self, steps=17):
        self.steps = steps
        self.train = {c["family"] for i in range(1, steps + 1) for c in self.get("train", i)}

    @staticmethod
    def geometry(position):
        return position["layout"]

    def get(self, split, i):
        n = 6 if split == "train" else 3
        return [
            dict(family=f"{split}/{i}/{j}", split=split, position=dict(layout=f"{split}-{i}-{j}"))
            for j in range(n)
        ]


class FakeSlot:
    def __init__(self):
        self.work = []
        self.failure = None

    async def close(self):
        pass

    async def __call__(self, key, task, team):
        self.work.append((key, task))
        if self.failure:
            raise self.failure
        mode = task["mode"]
        c = task["card"]
        await asyncio.sleep(0)
        if mode == "match":
            data = dict(stars=1, stop="terminal")
            if task.get("pair"):
                assert len(team) == 8
                data = [data, data]
        elif mode == "fork":
            data = dict(stock=dict(stars=1, stop="terminal"), line=None, labels=[])
        else:
            assert mode in ("attack", "defence", "joint")
            data = dict(
                family=c["family"],
                split=c["split"],
                attack=fingerprint(team[:2]),
                model=fingerprint([LEAGUE, *team[2:]]),
                stars=1,
                payout=dict(stars=1),
                stop="terminal",
                frames=[dict(stock=1, played=1, attack_prediction=[0.25] * 4)],
            )
            if task.get("surprise_defence"):
                assert mode in ("joint", "defence")
                data["defence_teacher"] = dict(verified=0, budget=128)
        return dict(data=data, seconds=1)


class TestState(unittest.TestCase):
    def test_paired_search_keeps_the_full_external_roster_at_each_depth(self):
        class Schedule(Decks):
            def get(self, split, i):
                return [dict(family=f"{split}/{i}/{n}") for n in range(22)]

        decks = Schedule(steps=128)
        actors = [[i, "leaf"] for i in range(16)]
        team = ["self", "leaf"]
        counts = {2: Counter(), 5: Counter()}
        schedule = [2, 2, 2, 5]
        for phase in range(1, 65):
            turn = plans.depth_round(schedule, phase)
            panel = plans.fresh_panel(decks, phase, team, actors, turn, current_only=True)
            paired = sampling.paired_opponents(decks.get("train", 2 * phase), panel, team, actors)
            self.assertEqual(sum(paired[t["card"]["family"]] == t["actor"] for t in panel), 20)
            self.assertCountEqual(paired.values(), [t["actor"] for t in panel])
            depth = schedule[(phase - 1) % len(schedule)]
            counts[depth].update(a[0] for a in paired.values() if a != team)
        self.assertEqual(counts[2], Counter(dict.fromkeys(range(16), 33)))
        self.assertEqual(counts[5], Counter(dict.fromkeys(range(16), 11)))
        with self.assertRaisesRegex(ValueError, "Invalid planner opponents"):
            sampling.paired_opponents(decks.get("train", 1), panel, team, actors)

    def test_retention_separates_lost_gains_and_damage_to_previous_choices(self):
        from tools.ai.raid_flow.learner import policy_movement

        def net(j):
            return dict(hidden=[dict(weights=[int(i == j) for i in range(3)], bias=0, output=1)])

        roots = [
            ("a", [[1 - int(x) for x in pattern], [int(x) for x in pattern]], [1, 3], 1)
            for pattern in ("011", "010", "010", "110", "001", "111", "101")
        ]
        result = policy_movement(roots, net(0), net(1), later=net(2))
        self.assertEqual(result["gains_retained"], 1)
        self.assertEqual(result["gains_forgotten"], 2)
        self.assertEqual(result["previously_correct_lost"], 1)
        self.assertEqual(result["later_gains"], 1)
        self.assertEqual(sum(result["transitions"].values()), len(roots))

    def test_retention_binds_eight_updates_and_fresh_train_trajectories(self):
        from tools.ai.raid_flow.learner import retention_probe

        with tempfile.TemporaryDirectory() as root:
            store = Store(root)
            row = dict(family="a", split="train", frames=[], roots=[])
            key = store.put_json(dict(attack=row, defence=row))
            samples = [dict(family="a", step=1, refresh=False, row=key), dict(refresh=True)]
            store.record("samples/1", dict(records=samples))
            model = store.put(encode(dict(hidden=[dict(weights=[1], bias=0, output=1)])))
            team = [model] * 5
            parent = None
            for i in range(9):
                parent = store.record(
                    f"students/{i}",
                    dict(
                        version=i,
                        parent=fingerprint(parent),
                        team=team,
                        samples=fingerprint(samples) if i == 1 else None,
                    ),
                )
                if i < 8:
                    self.assertEqual(retention_probe(store, parent, team), {})
            result = retention_probe(store, parent, team)
            for side in ("attack", "defence"):
                self.assertEqual(result[side]["fit"], 1)
                self.assertEqual(result[side]["version"], 9)
                self.assertEqual(result[side]["families"], 1)
            with self.assertRaisesRegex(ValueError, "Broken retention history"):
                retention_probe(store, dict(parent, parent="wrong"), team)
            with patch.object(
                store, "json", return_value=dict(attack=row, defence=dict(row, split="valid"))
            ):
                with self.assertRaisesRegex(ValueError, "Invalid retention sample"):
                    retention_probe(store, parent, team)

    def test_future_menu_counts_ties_and_losses_separately(self):
        from tools.ai.raid_flow.learner import policy_movement

        model = dict(hidden=[dict(weights=[1], bias=0, output=1)])
        other = dict(hidden=[dict(weights=[1], bias=0, output=-1)])
        rows = [("a", [[1], [2]], visits, 1) for visits in ([2, 1], [1, 2], [1, 1])]
        stats = policy_movement(rows, model, other)
        self.assertEqual(stats, dict(menus=3, changed=3, gained=1, lost=1, before=2, after=2))

    def test_inheritance_rebases_age_and_rejects_non_train_or_uncommitted_evidence(self):
        from tools.ai.raid_flow.continuity import inherit
        from tools.ai.raid_flow.decks import geometry

        with tempfile.TemporaryDirectory() as tmp:
            s, dest = Store(Path(tmp) / "prev"), Store(Path(tmp) / "dest")
            deck = Decks()
            deck.identities = {}
            hq = dict(own=False, id=1000, x=1, y=2, w=3, h=4, kind="building")
            pos = dict(pvp=dict(messages=[]), result=None, unit_balance_v4=True, units=[hq])
            card = dict(
                family="old",
                split="train",
                bot=True,
                placement="empirical",
                mission=dict(opponent=dict(name="")),
                position=pos,
            )
            memory = [dict(family="old", card=s.put_json(card), difficulty=1, visits=2, last=1)]
            exclusions = {"old": [geometry(pos), "train"]}
            actor = [s.put(b"p"), s.put(b"v")]
            challenge = s.put_json(dict(actor=actor, card=card))
            label = dict(
                family="old", source="direct", split="train", verified=True, via_followup=False
            )
            phase = s.record(
                "plans/1",
                dict(direct=s.put_json([label]), challenges=[challenge], pending=[], recent=[]),
            )
            s.record("plans/2", dict(phase, challenges=["uncommitted"]))
            zero = s.record("students/0", dict(version=0))
            first = s.record(
                "students/1", dict(version=1, parent=fingerprint(zero), feedback=fingerprint(None))
            )
            last = dict(
                version=2,
                parent=fingerprint(first),
                feedback=fingerprint(phase),
                memory=s.put_json(memory),
            )
            with self.assertRaisesRegex(ValueError, "training card"):
                inherit(dest, deck, s, {"old": [geometry(pos), "valid"]}, last)
            with self.assertRaisesRegex(ValueError, "Unbound"):
                inherit(dest, deck, s, exclusions, dict(last, feedback="wrong"))
            self.assertNotIn("old", deck.train)
            seed = inherit(dest, deck, s, exclusions, last)
            self.assertEqual(dest.json(seed["memory"]), [dict(memory[0], last=-1)])
            self.assertEqual(plans.recent_challenges(seed["rehearsal"]), ([challenge], []))
            self.assertEqual([dest.get(k) for k in actor], [b"p", b"v"])
            self.assertIn("old", deck.train)

    def test_direct_report_separates_rescues_from_holds_and_star_savings(self):
        source = dict(
            source="direct",
            parent=0,
            split="train",
            verified=True,
            via_followup=False,
            family="a",
            policy_better=[1],
            policy_worse=[0],
            value_better=None,
            value_worse=None,
            better_stars=0,
            worse_stars=2,
            x_better=[0],
            prefer_forced=True,
        )
        rows = [
            source,
            dict(source, family="b", x_better=[1 / 24]),
            dict(source, family="c", prefer_forced=False),
            dict(source, family="d", better_stars=1),
            dict(source, family="e", better_stars=2, worse_stars=3),
            dict(source, family="f", better_stars=1, worse_stars=3, prefer_forced=False),
            dict(source, family="g", prefer_forced=False, parent=2),
            dict(source, family="h", better_stars=2, worse_stars=3, parent=1),
        ]
        groups = retention.direct_groups(rows)
        self.assertEqual(len(groups["all"]), 8)
        self.assertEqual([r["family"] for r in groups["free_rescue"]], ["a", "b"])
        self.assertEqual([r["family"] for r in groups["free_hold"]], ["c"])
        self.assertEqual([r["family"] for r in groups["save_third"]], ["e"])
        self.assertEqual([r["family"] for r in groups["prevent_third"]], ["f"])
        self.assertEqual([r["family"] for r in groups["rescue_unvisited"]], ["a"])
        self.assertEqual([r["family"] for r in groups["rescue_visited"]], ["b"])
        for invalid in [dict(source, source="pupil"), dict(source, x_better=[-1])]:
            with self.assertRaises(ValueError):
                retention.direct_groups([invalid])

    def test_adam_reopens_raw_value_without_any_update(self):
        import torch

        from tools.ai.raid_flow.learner import resume_optimizer

        p, v = torch.nn.Linear(2, 1), torch.nn.Linear(3, 4)
        opt, a, b = resume_optimizer(p, v, None, True)
        self.assertEqual((a, b), (0, 0))
        for group in opt.param_groups:
            for param in group["params"]:
                opt.state[param] = dict(
                    step=torch.tensor(16.0),
                    exp_avg=torch.zeros_like(param),
                    exp_avg_sq=torch.ones_like(param),
                )
        raw = {k: torch.full_like(t, 0.125) for k, t in v.state_dict().items()}
        state = dict(steps=16, value_steps=16, raw_value=raw, optimizer=opt.state_dict())
        restored, a, b = resume_optimizer(p, v, state, True)
        self.assertEqual((a, b), (16, 16))
        self.assertTrue(all(torch.equal(t, raw[k]) for k, t in v.state_dict().items()))
        self.assertEqual(len(restored.state), 4)
        with self.assertRaisesRegex(ValueError, "counters"):
            resume_optimizer(p, v, dict(state, steps=32), True)
        first = state["optimizer"]["state"][0]
        first["step"] = torch.tensor(17.0)
        with self.assertRaisesRegex(ValueError, "continuity"):
            resume_optimizer(p, v, state, True)
        first["step"] = torch.tensor(16.0)
        first["exp_avg_sq"] = torch.tensor([-1.0])
        with self.assertRaisesRegex(ValueError, "moments"):
            resume_optimizer(p, v, state, True)
        with self.assertRaisesRegex(ValueError, "Nonfinite"):
            resume_optimizer(
                p, v, dict(state, raw_value={"bias": torch.tensor([float("nan")])}), True
            )

    def test_native_utility_includes_opportunity_to_finish(self):
        import torch

        x = torch.zeros((1, 2, 135))
        x[:, :, 125:129] = torch.tensor([-1.0, 0.3, 0.67, 1.0])
        x[0, 0, 119] = 2 / 3
        x[0, 0, 130] = 1.0
        logits = torch.log(torch.tensor([[[0.6, 0.2, 0.1, 0.1], [0.2, 0.7, 0.05, 0.05]]]))
        out = retention.preferences(None, lambda batch: logits, dict(value=(x, None)))
        self.assertGreater(out["value"][0], 0)
        self.assertLess(out["honor"][0], 0)
        x[0, 0, 130] = 0.0
        self.assertGreater(
            retention.preferences(None, lambda batch: logits, dict(value=(x, None)))["honor"][0], 0
        )


class TestFlow(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        td = tempfile.TemporaryDirectory()
        self.addCleanup(td.cleanup)
        self.root = Path(td.name)
        self.store = Store(self.root / "run")
        self.slots = [(f"pc{i}", FakeSlot()) for i in range(4)]
        self.pool = Pool(self.store, "sig", self.slots)
        self.addAsyncCleanup(self.pool.close)
        self.calls = []
        self.fail_at = None
        self.decks = Decks()
        self.initial = self.team(0)
        self.controls = [self.team(-1), self.team(-2)]
        self.enterContext(
            patch.object(
                plans, "propose", lambda store, parent, targets: (dict(changed=False), parent)
            )
        )
        self.enterContext(redirect_stdout(io.StringIO()))
        self.enterContext(
            patch(
                "tools.ai.raid_flow.engine.shutil.disk_usage",
                return_value=type("Disk", (), {"free": 32 << 30}),
            )
        )

    def team(self, n):
        return [self.store.put(f"{n}/{i}".encode()) for i in range(4)] + [self.store.put(b"{}")]

    def learn(self, parent, batches, signals, allowed):
        i = parent["version"] + 1
        self.assertEqual(parent["team"], self.team(i - 1))
        self.assertEqual(parent["adam"], self.store.put_json(i - 1) if i > 1 else None)
        self.assertEqual(len(batches), 4)
        self.assertTrue(allowed <= self.decks.train)
        for batch in batches:
            for side in ("attack", "defence"):
                keys = {r[side]["family"] for r in batch}
                self.assertEqual(len(keys), len(batch))
                self.assertTrue(keys <= self.decks.train)
        if i == self.fail_at:
            raise RuntimeError("interruption")
        self.calls.append(i)
        return self.team(i), self.store.put_json(i), dict(batch_sizes=list(map(len, batches)))

    def flow(self, **kwargs):
        return Flow(
            self.store,
            self.pool,
            self.decks,
            self.initial,
            self.controls,
            [t[:2] for t in self.controls],
            [],
            self.learn,
            **kwargs,
        )

    async def test_guard_replay_is_pinned_through_interrupt_and_resume(self):
        from tools.ai.raid_flow.__main__ import training_options

        for bad in (
            dict(guard_replay=True),
            dict(guard_replay=1, guard_defence=True, long_memory=True),
        ):
            with self.assertRaisesRegex(ValueError, "Guard replay"):
                self.flow(**bad)
        opts = training_options(dict(guard_replay=True, recovery_budget=0))
        opts["nomination"] = "latest"
        self.decks.steps = 4
        self.pool.start()
        self.fail_at = 2
        with self.assertRaisesRegex(RuntimeError, "interruption"):
            await self.flow(**opts).train(through=2)
        self.assertIn("guard_replay", self.store.find("plans/1"))
        with self.assertRaisesRegex(ValueError, "Changed guard replay mode"):
            await self.flow(**dict(opts, guard_replay=False)).train(through=2)
        self.fail_at = None
        for _ in range(2):
            await self.flow(**opts).train(through=4)
        self.assertEqual(self.calls, [1, 2, 3, 4])
        for i in (1, 2):
            plan = self.store.find(f"plans/{i}")
            self.assertEqual(fingerprint(plan), self.store.find(f"students/{2 * i}")["feedback"])
            self.assertIn("guard_replay", plan)

    async def test_capture_audit_cannot_switch_after_resume(self):
        from tools.ai.raid_flow.__main__ import training_options

        opts = training_options(
            dict(
                guard_replay=True, audit_guard_capture=True, recovery_budget=1, preserve_wins=False
            )
        )
        opts["nomination"] = "latest"
        for change in (
            dict(guard_replay=False),
            dict(recovery_budget=0),
            dict(audit_guard_capture=1),
        ):
            with self.assertRaisesRegex(ValueError, "Guard capture audit"):
                self.flow(**(opts | change))
        self.pool.start()
        self.decks.steps = 2
        await self.flow(**opts).train(through=2)
        self.assertTrue(self.store.find("students/1")["audit_guard_capture"])
        with self.assertRaisesRegex(ValueError, "Changed guard execution audit"):
            await self.flow(**dict(opts, audit_guard_execution=True)).train(through=2)
        with self.assertRaisesRegex(ValueError, "Changed guard capture audit"):
            await self.flow(**dict(opts, audit_guard_capture=False)).train(through=2)
        await self.flow(**opts).train(through=2)
        self.assertEqual(self.calls, [1, 2])

    async def test_execution_audit_is_opt_in_for_both_guard_branches(self):
        from tools.ai.raid_flow.__main__ import training_options

        opts = training_options(
            dict(guard_replay=True, recovery_budget=1, audit_guard_execution=True)
        )
        opts["nomination"] = "latest"
        for change in (dict(guard_replay=False), dict(audit_guard_execution="yes")):
            with self.assertRaisesRegex(ValueError, "Guard execution audit"):
                self.flow(**(opts | change))
        self.pool.start()
        self.decks.steps = 2
        await self.flow(**opts).train(through=2)
        self.assertEqual(self.store.find("students/1")["guard_execution"], [])
        with self.assertRaisesRegex(ValueError, "Changed guard execution audit"):
            await self.flow(**dict(opts, audit_guard_execution=False)).train(through=2)
        self.assertEqual(self.calls, [1, 2])

    async def test_cached_student_cannot_change_training_league_on_resume(self):
        with self.assertRaisesRegex(ValueError, "Training league"):
            self.flow(training_league=True)
        self.decks.steps = 4
        self.pool.start()
        options = dict(guard_defence=True, long_memory=True, nomination="latest")
        for _ in range(2):
            await self.flow(training_league=True, **options).train(through=2)
        self.assertEqual(self.calls, [1, 2])
        with self.assertRaisesRegex(ValueError, "Changed training league"):
            await self.flow(**options).train(through=2)

    async def test_new_teacher_and_refit_are_opt_in_and_bound_on_resume(self):
        from tools.ai.raid_flow.__main__ import training_options

        with self.assertRaisesRegex(ValueError, "Planner refit"):
            self.flow(refit_planner=True)
        with self.assertRaisesRegex(ValueError, "Invalid defence search"):
            self.flow(surprise_defence=1)
        options = training_options(dict(refit_planner=True, surprise_defence=True))
        self.decks.steps = 4
        self.pool.start()
        for _ in range(2):
            await self.flow(**options).train(through=2)
        self.assertEqual(self.calls, [1, 2])
        self.assertIn("planner_refit", self.store.find("students/2"))
        self.assertNotIn("planner_refit", self.store.find("students/1"))
        self.assertTrue(self.store.find("samples/2")["surprise_defence"])
        for field in ("refit_planner", "surprise_defence"):
            with self.assertRaisesRegex(ValueError, "Changed"):
                await self.flow(**dict(options, **{field: False})).train(through=2)

    async def test_verified_updates_are_optional_bound_and_resumable(self):
        from tools.ai.raid_flow.__main__ import training_options

        flags = ("verify_defence", "protect_update")
        for field in flags:
            self.assertFalse(training_options({})[field])
            with self.assertRaisesRegex(ValueError, "Defence checks"):
                self.flow(**{field: True})
            with self.assertRaisesRegex(ValueError, "Defence checks"):
                self.flow(
                    nomination="latest", audit_defence=True, **training_options({field: True})
                )
        options = training_options(dict.fromkeys(flags, True))
        self.decks.steps = 4
        self.pool.start()
        abstain = dict(status="no_disagreement", pair=None, target=None, stock_stars=1)
        with patch("tools.ai.raid_flow.outcomes.compare", return_value=abstain) as compare:
            await self.flow(**options).train(through=2)
            n = compare.await_count
            self.assertGreater(n, 0)
            await self.flow(**options).train(through=2)
            self.assertEqual(compare.await_count, n)
        self.assertEqual(self.calls, [1, 2])
        for step in (1, 2):
            u = self.store.find(f"students/{step}")
            block = self.store.find(f"samples/{step}")
            self.assertEqual(u["updates"]["outcomes"]["no_disagreement"], len(block["records"]))
            self.assertNotIn("retry", u["update_review"])
            for record in block["records"]:
                self.assertEqual(self.store.json(record["outcome_test"])["row"], record["row"])
        for field in flags:
            with self.assertRaisesRegex(ValueError, "Changed defence checks"):
                await self.flow(**dict(options, **{field: False})).train(through=2)

    async def test_stock_trace_sidecar_is_train_only_and_never_part_of_learner_row(self):
        slot = FakeSlot()
        calls = []

        async def submit(task, team):
            mode = task["mode"]
            calls.append(mode)
            self.assertEqual(task.get("stock_trace", False), mode in ("joint", "defence"))
            data = (await slot("test", task, team))["data"]
            data["command_costs"] = [[1, 1, 1]]
            if mode == "attack":
                return data
            return [data, ["sidecar", task["card"]["family"]]]

        async def search(pool, card, team, game, *, seed, random_reply, trace):
            self.assertEqual(trace, ["sidecar", card["family"]])
            self.assertEqual(game["command_costs"], [[1, 1, 1]])
            return dict(status="no_target", reply=None, menu=None)

        snap = dict(team=self.initial, version=0, memory=self.store.put_json([]))
        args = (
            self.store,
            AsyncMock(run=submit),
            self.decks,
            1,
            snap,
            self.initial,
            self.controls,
            [t[:2] for t in self.controls],
        )
        with patch("tools.ai.raid_flow.menu_search.collect", search):
            opts = dict(long_memory=True, defence_menus="train")
            records = await sampling.collect(*args, **opts, stock_trace=True)
            self.assertEqual(set(calls), {"attack", "defence", "joint"})
            self.assertTrue(self.store.find("samples/1")["stock_trace"])
            self.assertEqual(await sampling.collect(*args, **opts, stock_trace=True), records)
            with self.assertRaisesRegex(ValueError, "Changed stock trace mode"):
                await sampling.collect(*args, **opts)
            for record in records:
                self.assertNotIn(b"sidecar", encode(self.store.json(record["row"])))

    async def test_complete_menus_share_the_audit_budget_and_record_delayed_games(self):
        from tools.ai.raid_flow.__main__ import training_options

        self.assertEqual(training_options({})["defence_menus"], "off")
        self.assertNotIn("stock_trace", training_options({}))
        with self.assertRaisesRegex(ValueError, "Stock trace"):
            self.flow(**training_options(dict(stock_trace=True)))
        with self.assertRaisesRegex(ValueError, "Stock trace"):
            self.flow(**training_options(dict(stock_trace=1, defence_menus="train")))
        for bad in (True, 1, None, "fit"):
            with self.assertRaisesRegex(ValueError, "menu mode"):
                self.flow(**training_options(dict(defence_menus=bad)))
        options = dict(training_options(dict(defence_menus="train")), nomination="latest")
        with self.assertRaisesRegex(ValueError, "menu mode"):
            self.flow(**dict(options, verify_defence=True))
        with self.assertRaisesRegex(ValueError, "Defence checks"):
            self.flow(defence_menus="train")

        original = FakeSlot.__call__

        async def run(slot, key, task, team):
            output = await original(slot, key, task, team)
            if task["mode"] in ("joint", "defence"):
                game = output["data"]
                game["digest"] = fingerprint([key, team])
                game["frames"][0].update(reply=1, policy_inputs=[1])
            return output

        async def search(pool, card, team, game, *, seed, random_reply):
            self.assertEqual(game["attack"], fingerprint(team[:2]))
            menu = dict(
                reply=1,
                family=card["family"],
                split="train",
                inputs=[[1], [2], [3]],
                actions=[1, 2, 3],
                sources=[4, 2, 1],
                scores=[1, 0, 0],
                digests=[game["digest"], fingerprint(2), fingerprint(3)],
            )
            return dict(status="verified", reply=1, menu=menu)

        self.enterContext(patch.object(FakeSlot, "__call__", run))
        self.enterContext(patch("tools.ai.raid_flow.menu_search.collect", search))
        self.decks.steps = 12
        self.pool.start()

        def learner(parent, batches, signals, allowed):
            team, adam, stats = self.learn(parent, batches, signals, allowed)
            for batch in batches:
                for row in batch:
                    self.assertNotIn("verified_menu", row["attack"])
                    self.assertIn("verified_menu", row["defence"])
            stats["defence"] = dict(menus=dict(count=len(batches[0])))
            return team, adam, stats

        flow = self.flow(**options)
        flow.learner = learner
        await flow.train(through=10)
        self.assertEqual(self.calls, list(range(1, 11)))
        first = self.store.find("samples/1")["records"]
        self.assertEqual(sum(self.store.json(r["outcome_test"])["random_reply"] for r in first), 3)
        for r in first:
            self.assertNotIn("verified_menu", self.store.json(r["row"])["defence"])
        audit = self.store.find("students/9")["outcome_transfer"]
        self.assertEqual(set(audit), {"0", "2", "8"})
        self.assertEqual(audit["8"]["rescues"], 6)
        self.assertEqual(audit["8"]["lost_gains"], 0)
        await self.flow(**options).train(through=10)
        self.assertEqual(self.calls, list(range(1, 11)))
        with self.assertRaisesRegex(ValueError, "Changed stock trace mode"):
            await self.flow(**dict(options, stock_trace=True)).train(through=2)
        for mode in ("audit", "off"):
            with self.assertRaisesRegex(ValueError, "Changed defence menu"):
                await self.flow(**dict(options, defence_menus=mode)).train(through=2)

    async def test_preregistered_last_checkpoint_has_no_selection_or_retry(self):
        self.decks.steps = 3
        with (
            patch.object(panels, "screen", side_effect=AssertionError("TUNE leakage")),
            patch(
                "tools.ai.raid_pair_selection.confirm_fixed",
                return_value=[dict(index=1, promote=True), dict(index=0, promote=False)],
            ) as confirm,
        ):
            flow = self.flow(nomination="latest")
            report = await flow.run(time.time() + 60)
            self.assertEqual(await flow.run(time.time() + 60), report)
        self.assertEqual(confirm.call_count, 1)
        self.assertEqual(report["confirmed"], self.team(3)[:2] + self.initial[2:])
        frozen = self.store.find("frozen")
        self.assertEqual(frozen["trial"], self.team(3))
        self.assertIsNone(frozen["screened"])
        self.assertFalse(report["diagnostic_only"])
        with self.assertRaisesRegex(ValueError, "Changed nomination"):
            await self.flow().freeze()
        with self.assertRaisesRegex(ValueError, "Changed last checkpoint"):
            await panels.confirm(
                self.store, self.pool, self.decks, dict(frozen, checkpoint=""), self.controls
            )

    async def test_two_panels_overlap_commit_in_order_and_resume(self):
        first = asyncio.Event()
        seen = []
        code = panels.roster(self.initial, self.team(1), self.controls)

        async def play(pool, cards, *args):
            i = int(cards[0]["family"].split("/")[1])
            seen.append(i)
            if i == 1:
                await asyncio.wait_for(first.wait(), timeout=1)
                self.assertIsNone(self.store.find("control/2"))
                self.assertEqual(seen, [1, 2])
            if i == 2:
                first.set()
            return dict(roster_id=code, i=i)

        args = (
            self.store,
            self.pool,
            self.decks,
            range(1, 5),
            "valid",
            "control/",
            self.initial,
            self.team(1),
            self.controls,
        )
        with patch.object(panels, "play", play):
            result = await panels._blocks(*args)
            self.assertEqual(await panels._blocks(*args), result)
        self.assertEqual([row["i"] for row, _ in result], [1, 2, 3, 4])
        self.assertEqual(seen, [1, 2, 3, 4])

    async def test_intermediate_pause_preserves_schedule_and_unseen_blocks(self):
        self.decks.steps = 6
        flow = self.flow(nomination="latest")
        for invalid in (0, 3, 7, True):
            with self.assertRaisesRegex(ValueError, "complete planner phase"):
                await flow.train(through=invalid)
        self.pool.start()
        await flow.train(through=2)
        self.assertEqual(self.calls, [1, 2])
        self.assertIsNone(self.store.find("samples/3"))
        self.assertIsNone(self.store.find("closed"))
        self.assertEqual(self.decks.steps, 6)
        await self.flow(nomination="latest").train(through=6)
        self.assertEqual(self.calls, list(range(1, 7)))
        self.assertEqual(self.store.find("plans/3")["round_at_depth"], 2)

    async def test_passes_rotate_independently_of_student_updates(self):
        self.decks.steps = 10
        with self.assertRaisesRegex(ValueError, "Invalid planner schedule"):
            self.flow(planner_passes=[2, 0])
        await self.flow(planner_passes=[2, 2, 2, 5], nomination="latest").run(time.time() + 60)
        self.assertEqual(
            [self.store.find(f"plans/{i}")["passes"] for i in range(1, 6)], [2, 2, 2, 5, 2]
        )

    async def test_group_requires_independent_journals_and_one_pool(self):
        first = self.flow()
        with self.assertRaisesRegex(ValueError, "Repeated learner"):
            await train_group([first, self.flow()], through=2)
        other = self.flow()
        other.store = Store(self.root / "other")
        other.pool = None
        with self.assertRaisesRegex(ValueError, "shared actor"):
            await train_group([first, other], through=2)

    async def test_reanalysis_plans_on_immediate_parent_even_after_resume_and_odd_finale(self):
        self.decks.steps = 5
        self.pool.start()
        await self.flow(long_memory=True, nomination="latest").train(through=2)
        flow = self.flow(long_memory=True, nomination="latest")
        await flow.train()
        for i in (2, 4, 5):
            phase = self.store.find(f"plans/{(i + 1) // 2}")
            parent = self.store.find(f"students/{i - 1}")
            self.assertEqual(phase["version"], i - 1)
            self.assertEqual(phase["parent"], fingerprint(parent))
            block = self.store.find(f"samples/{i}")
            self.assertEqual(phase["parent"], block["snapshot"])
            fresh = {r["family"] for r in block["records"] if not r["refresh"]}
            self.assertEqual(fresh, set(phase["fresh"]))
            seen = {r["family"] for r in self.store.json(parent["memory"])}
            self.assertFalse(seen & fresh)
            retention.discovery_labels(phase, seen, [dict(family=f) for f in fresh])
            actors = {
                e["card"]["family"]: fingerprint(e["actor"])
                for e in self.store.json(phase["panel"])
                if e["card"]["family"] in fresh
            }
            sampled = {
                r["family"]: self.store.json(r["row"])["defence"]["attack"]
                for r in block["records"]
                if not r["refresh"]
            }
            self.assertCountEqual(sampled.values(), actors.values())
            self.assertEqual(sum(actors[f] != sampled[f] for f in fresh), 2)
            with self.assertRaisesRegex(ValueError, "Expired evidence"):
                flow.commit(i, parent, block["records"], dict(phase, version=i - 2))
            with self.assertRaisesRegex(ValueError, "Wrong discovery"):
                flow.commit(i, parent, block["records"], dict(phase, fresh=[]))

    async def test_feedback_requires_the_same_planner_before_any_update(self):
        self.decks.steps = 2
        with self.assertRaisesRegex(ValueError, "Invalid defence review"):
            self.flow(review_defence=1)
        original = plans.train_plan

        async def changed(*args, **kwargs):
            self.assertTrue(kwargs["review"])
            feedback = await original(*args, **kwargs)
            self.assertEqual(feedback["feedback_plan"], self.initial[4])
            return dict(feedback, feedback_plan=self.store.put(b"unaccepted"))

        with (
            patch.object(plans, "train_plan", changed),
            self.assertRaisesRegex(ValueError, "Wrong feedback planner"),
        ):
            await self.flow(review_defence=True).run(time.time() + 60)
        self.assertEqual(self.calls, [1])
        self.assertIsNone(self.store.find("students/2"))

    async def test_feedback_requires_same_neural_checkpoint_even_if_planner_matches(self):
        self.decks.steps = 2
        original = plans.train_plan

        async def stale(*args, **kwargs):
            return dict(await original(*args, **kwargs), parent="changed")

        with (
            patch.object(plans, "train_plan", stale),
            self.assertRaisesRegex(ValueError, "Wrong feedback checkpoint"),
        ):
            await self.flow().run(time.time() + 60)
        self.assertEqual(self.calls, [1])
        self.assertIsNone(self.store.find("students/2"))

    async def test_inherited_wins_observed_at_eight_without_consuming_the_transfer_queue(self):
        memory, scheduled = [], []
        actor = self.controls[0][:2]
        for born in (445, 446):
            family = f"old-{born}"
            self.decks.train.add(family)
            card = dict(family=family, split="train")
            memory.append(
                dict(family=family, card=self.store.put_json(card), last=-1, visits=1, difficulty=1)
            )
            entry = self.store.put_json(dict(card=card, actor=actor))
            scheduled.append(dict(age=born, entry=entry))
        seed = dict(
            team=self.initial,
            adam=None,
            offset=452,
            memory=self.store.put_json(memory),
            scheduled_wins=scheduled,
        )
        opts = dict(seed=seed, nomination="latest", long_memory=True, guard_defence=True)
        slot = FakeSlot()
        matches = []

        async def watch(task, team, **kwargs):
            f = task["card"]["family"]
            if task["mode"] == "match" and f.startswith("old-"):
                matches.append((f, team))
            return (await slot(None, task, team))["data"]

        with patch.object(self.pool, "run", watch):
            self.fail_at = 2
            with self.assertRaisesRegex(RuntimeError, "interruption"):
                await self.flow(**opts).train(through=2)
            first = self.store.find("students/1")
            self.assertEqual(first["scheduled_wins"], scheduled)
            self.assertEqual(first["win_review"], [])
            self.assertEqual(
                first["win_retention"], [dict(scheduled[0], family="old-445", actual=1)]
            )
            self.fail_at = None
            await self.flow(**opts).train(through=2)
        second = self.store.find("students/2")
        self.assertEqual(second["win_retention"], [dict(scheduled[1], family="old-446", actual=1)])
        self.assertEqual(second["scheduled_wins"], [])
        self.assertEqual(second["win_review"], [s["entry"] for s in scheduled])
        self.assertEqual(
            [row["entry"] for row in second["head_check"]["delayed"]], second["win_review"]
        )
        self.assertCountEqual(
            matches,
            [
                ("old-445", actor + self.team(1)[2:]),
                ("old-445", actor + self.team(2)[2:]),
                ("old-446", actor + self.team(2)[2:]),
            ],
        )

    async def test_pending_tactical_rescue_reaches_exactly_one_neural_update(self):
        f = self.decks.get("train", 1)[0]["family"]
        row = dict(family=f, split="train", verified=True, better_stars=0, worse_stars=1)
        key = self.store.put_json([row])
        seed = dict(
            team=self.initial,
            adam=None,
            offset=0,
            next_pairs=dict(defence=self.initial[2:], pairs=key),
        )
        flow = self.flow(seed=seed, nomination="latest")
        observed = []

        def capture(parent, batches, signals, allowed):
            observed.append(signals)
            return self.learn(parent, batches, signals, allowed)

        flow.learner = capture
        self.pool.start()
        await flow.train(through=2)
        self.assertEqual(observed, [[row], []])
        self.assertEqual(self.store.find("students/1")["comparisons"], key)
        self.assertNotIn("next_pairs", self.store.find("students/1"))
        records = self.store.find("samples/1")["records"]
        bad = dict(flow.zero, next_pairs=dict(defence=self.team(1)[2:], pairs=key))
        with self.assertRaisesRegex(ValueError, "Wrong rescue checkpoint"):
            flow.commit(1, bad, records, None)
        invalid = self.store.put_json([dict(row, split="valid")])
        bad = dict(flow.zero, next_pairs=dict(defence=self.initial[2:], pairs=invalid))
        with self.assertRaisesRegex(ValueError, "Unverified rescue target"):
            flow.commit(1, bad, records, None)
        self.assertEqual(len(observed), 2)

    def test_discovery_excludes_only_registered_retries(self):
        rows = [dict(family="new"), dict(family="again")]
        info = dict(fresh=["new"], reviewed=["again"])
        self.assertEqual(retention.discovery_labels(info, {"again"}, rows), rows[:1])
        with self.assertRaisesRegex(ValueError, "Repeated discovery"):
            retention.discovery_labels({}, {"again"}, rows)
        with self.assertRaisesRegex(ValueError, "Invalid discovery"):
            retention.discovery_labels(info, set(), rows)
        with self.assertRaisesRegex(ValueError, "Invalid discovery"):
            retention.discovery_labels(info, {"new", "again"}, rows)

    def test_retention_uses_identical_examples(self):
        measured = retention.movement([-1, 1, -1, 1], [1, -1, 1, 1], [-1, 1, 1, 1])
        self.assertEqual((measured["gained"], measured["lost"], measured["kept_gains"]), (2, 1, 1))
        with self.assertRaises(ValueError):
            retention.movement([1, 1], [1], [1])

    async def test_rollouts_overlap_learner(self):
        self.decks.steps = 3
        started = threading.Event()
        concurrent = threading.Event()
        flow = self.flow()

        def slow(*args):
            started.set()
            self.assertTrue(concurrent.wait(timeout=4))
            return self.learn(*args)

        flow.learner = slow
        run = self.pool.run

        async def watch(task, team):
            if task["card"]["family"].startswith("train/2/") and task["mode"] == "joint":
                while not started.is_set():
                    await asyncio.sleep(0.005)
                result = await run(task, team)
                concurrent.set()
                return result
            return await run(task, team)

        with patch.object(self.pool, "run", watch):
            await asyncio.wait_for(flow.run(time.time() + 60), timeout=10)
        state = self.pool.telemetry()
        self.assertFalse(state["active"])
        self.assertTrue(all(not v for v in state["waiting"].values()))
        self.assertEqual(state["modes"]["attack"] + state["modes"]["joint"], 18)
        self.assertGreaterEqual(state["modes"]["joint"], 9)

    def test_feature_compatibility_for_historical_opponent(self):
        def put(name, **kw):
            return self.store.put(encode(dict(format="warzone-" + name, **kw)))

        def value(key):
            return put(
                "self-play-value-v5", pvp_objective_head=dict(standalone=True), unit_encoder=[key]
            )

        team = [
            put("self-play-policy-v9"),
            value(1),
            put("self-play-policy-v10"),
            value(1),
            put("raid-plan-policy-v1"),
        ]
        check_models(self.store, [team], [team], [team[:2]])
        wider = team.copy()
        wider[2] = put("self-play-policy-v11", hidden=[dict(weights=[0] * 113)])
        check_models(self.store, [team, wider], [team], [team[:2]])
        wider[2] = put("self-play-policy-v11", hidden=[dict(weights=[0] * 105)])
        with self.assertRaisesRegex(ValueError, "student architecture"):
            check_models(self.store, [team, wider], [team], [team[:2]])
        with self.assertRaisesRegex(ValueError, "unit encoders"):
            check_models(self.store, [team], [], [[team[0], value(2)]])
        with self.assertRaisesRegex(ValueError, "student architecture"):
            check_models(self.store, [team[2:4] + team[:2] + team[4:]], [], [])

    async def test_joint_sampling_must_match_independent_targets(self):
        outcome = dict(stop="terminal", stars=2, digest="a")
        row = dict(outcome, roots=[0], attack_teacher={"p": 1}, frames=[1], sampled_replies=[1])

        async def check(joint):
            verify = AsyncMock(side_effect=[joint, row, row, dict(free=outcome), (outcome, [1])])
            with patch("tools.ai.raid_flow.menu_search._check_stock") as validate:
                await verify_sampling(verify, {}, None, {}, self.initial, outcome)
                validate.assert_called_once_with(row, outcome, [1])
            self.assertEqual(
                [x.args[2]["mode"] for x in verify.await_args_list],
                ["joint", "attack", "defence", "probe", "branch"],
            )

        await check(row)
        for k in ("digest", "roots", "frames", "attack_teacher", "sampled_replies"):
            with self.assertRaisesRegex(ValueError, "changed"):
                await check(dict(row, **{k: None}))

    async def test_only_confirmed_side_carries_as_next_baseline(self):
        self.decks.steps = 1
        self.decks.identities = {"train": ["layout", "train"]}
        continuation(self.store, self.decks)
        with (
            patch(
                "tools.ai.raid_pair_selection.select_cross",
                return_value=[dict(index=1), dict(index=1)],
            ),
            patch(
                "tools.ai.raid_pair_selection.confirm_fixed",
                return_value=[dict(promote=False), dict(promote=True)],
            ),
        ):
            report = await self.flow().run(time.time() + 60)
        expected = self.initial[:2] + self.team(1)[2:]
        self.assertEqual(report["confirmed"], expected)
        self.assertEqual(self.store.find("nominee/weights"), self.team(1))
        self.assertEqual(self.store.find("confirmed/weights"), expected)
        self.decks.identities, self.decks.archive = {}, {}
        future = Store(self.root / "next")
        seed = continuation(future, self.decks, self.store, fingerprint(report))
        self.assertEqual(seed["team"], self.team(1))
        self.assertEqual(seed["confirmed"], expected)
        self.assertEqual(future.json(seed["adam"]), 1)

    async def test_screen_never_replaces_learner(self):
        self.decks.steps = 10

        def promote_attack(*args, **kwargs):
            return dict(index=1), dict(index=0)

        with (
            patch("tools.ai.raid_pair_selection.select_cross", promote_attack),
            patch(
                "tools.ai.raid_pair_selection.confirm_fixed",
                return_value=[dict(index=1, promote=True) for _ in range(2)],
            ),
        ):
            report = await self.flow().run(time.time() + 60)
        self.assertEqual(report["confirmed"], self.team(10)[:2] + self.initial[2:])
        self.assertFalse(report["defence"]["promote"])
        self.assertTrue(report["attack"]["promote"])
        self.assertEqual(report["diagnostic_sides"], dict(attack=False, defence=True))
        frozen = self.store.find("frozen")
        self.assertFalse(frozen["diagnostic_only"])
        self.assertEqual(frozen["trial"], self.team(10))
        self.assertEqual(self.store.find("students/10")["team"], self.team(10))

    async def test_fresh_experiment_carries_student_not_champion_and_blocks_prior_maps(self):
        self.decks.steps = 1
        self.decks.identities = {"old": ["layout", "valid"], "history": ["known", "train"]}
        continuation(self.store, self.decks)
        report = await self.flow().run(time.time() + 60)
        future = Store(self.root / "another-run")
        self.decks.archive = {"history": ["known", "train"]}
        for duplicate in ({"new": ["layout", "train"]}, {"old": ["different", "valid"]}):
            self.decks.identities = duplicate
            with self.assertRaisesRegex(ValueError, "Previous card"):
                continuation(future, self.decks, self.store, fingerprint(report))
        self.decks.identities = {"new": ["fresh", "valid"]} | self.decks.archive
        seed = continuation(future, self.decks, self.store, fingerprint(report))
        self.assertEqual(seed["team"], self.team(1))
        self.assertEqual(future.json(seed["adam"]), 1)
        self.assertEqual(seed["offset"], 1)
        self.assertIn("old", future.find("exclusions"))

    async def test_hole_after_checkpoint_stops_before_retraining_or_validation(self):
        flow = self.flow()
        self.store.record("students/2", dict(version=2, parent=fingerprint(flow.zero)))
        with self.assertRaisesRegex(ValueError, "Broken student chain"):
            await flow.run(time.time() + 60)
        with self.assertRaisesRegex(ValueError, "Broken student chain"):
            flow.seal()
        self.assertIsNone(self.store.find("closed"))
        self.assertFalse(self.calls)

    async def test_unbroken_lineage_and_restart_after_interruption(self):
        self.fail_at = 10
        with self.assertRaisesRegex(RuntimeError, "interruption"):
            await self.flow().run(time.time() + 60)
        self.assertFalse(self.store.find("students/10"))
        self.assertFalse(self.store.find("closed"))
        self.fail_at = None
        report = await self.flow().run(time.time() + 60)
        self.assertEqual(self.calls, list(range(1, 18)))
        self.assertTrue(report["diagnostic_only"])
        self.assertFalse(report["attack"]["promote"] or report["defence"]["promote"])
        frozen = self.store.find("frozen")
        self.assertEqual(frozen["trial"], self.team(17))
        self.assertEqual(frozen["screened"], self.initial)
        self.assertEqual(frozen["through"], 17)
        self.assertEqual(self.store.find("screen/3/schedule")["panels"], [5, 6])
        self.assertEqual(self.store.find("students/2")["updates"]["batch_sizes"], [8, 8, 7, 7])
        self.assertEqual(len(self.store.find("samples/17")["records"]), 10)
        before = dict(self.pool.counts)
        self.assertEqual(report, await self.flow().run(time.time() + 3600))
        self.assertEqual(dict(self.pool.counts), before)
        self.assertFalse(self.pool.workers or self.pool.pending)

    async def test_deadline_finishes_unscreened_tail_and_resumes_validation(self):
        self.fail_at = 4
        with self.assertRaisesRegex(RuntimeError, "interruption"):
            await self.flow().run(time.time() + 60)
        self.decks.blocks = 26
        get = self.decks.get

        def interrupted(split, i):
            if split == "valid" and i == 14:
                raise TimeoutError("absolute stop")
            return get(split, i)

        with (
            patch.object(self.decks, "get", interrupted),
            patch.object(Flow, "train", side_effect=AssertionError("collection after deadline")),
        ):
            with self.assertRaisesRegex(TimeoutError, "absolute stop"):
                await self.flow().run(time.time() - 1)
        self.assertEqual(self.store.find("frozen")["through"], 3)
        self.assertIsNotNone(self.store.find("control/13"))
        self.assertIsNone(self.store.find("final"))
        frozen = self.store.find("frozen")
        with (
            patch.object(panels, "screen", side_effect=AssertionError),
            patch.object(panels, "play", wraps=panels.play) as play,
        ):
            await self.flow().run(time.time() + 3600)
            self.assertEqual(play.await_count, 13)
        self.assertEqual(frozen, self.store.find("frozen"))
        self.assertEqual(self.calls, [1, 2, 3])

    async def test_diagnostic_cannot_promote_even_with_passing_statistics(self):
        self.decks.steps = 1

        def gates(*args, **kwargs):
            return [dict(test=dict(promote=True), index=1, promote=True) for _ in range(2)]

        with patch("tools.ai.raid_pair_selection.confirm_fixed", gates):
            report = await self.flow().run(time.time() + 60)
        for s in ("attack", "defence"):
            self.assertTrue(report[s]["test"]["promote"])
            self.assertFalse(report[s]["promote"])
            self.assertEqual(report[s]["index"], 0)

    def test_army_cluster_sensitivity_preserves_paired_outcomes(self):
        rows = [
            [[0, 1], [0, 1]],
            [[0, 1], [0, 1]],
            [[1, 0], [1, 0]],
            [[1, 0], [1, 0]],
            [[1, 1], [1, -1]],
        ]
        part = dict(attacks=rows, defences=rows)
        stats = panels.sensitivity([(part, [dict(army=k) for k in "aabbc"])], False)
        self.assertEqual((stats["cards"], stats["army_groups"]), (4, 2))
        self.assertEqual(stats["by_army_se"], [1.0, 1.0])
        self.assertAlmostEqual(stats["by_map_se"][0], (1 / 3) ** 0.5)
        stats = panels.sensitivity([(part, [dict(army=k) for k in "abcde"])], True)
        self.assertAlmostEqual(stats["by_map_se"][1], stats["by_army_se"][1])

    async def test_defence_audit_counts_complete_pairs_once_with_same_planner(self):
        control = ["ref-policy", "ref-value"]
        student = dict(
            version=8,
            team=self.team(8),
            updates=dict(defence=dict(control=dict(weights=control))),
        )
        controls = [self.team(2), self.team(3)]
        outcomes = [[0, 1], [1, 0], [3, 0], [2, 1], [-1, 0], [0, -1]]
        with patch.object(panels, "pair", new_callable=AsyncMock, side_effect=outcomes) as pair:
            for _ in range(2):
                await panels.defence_audit(self.store, None, self.decks, student, controls, 1)
            self.assertEqual(pair.await_count, 6)
            for call in pair.await_args_list:
                _, card, attack, left, right = call.args
                self.assertEqual(card["split"], "tune")
                self.assertIn(attack, [x[:2] for x in controls])
                self.assertEqual(left, control + [right[2]])
                self.assertEqual(right, student["team"][2:])
        self.assertEqual(
            self.store.find("audit/1")["delta"],
            dict(pairs=4, wins=1, stars_saved=4, unfinished=[1, 1]),
        )
        self.assertIsNone(self.store.find("final"))

    async def test_matches_pair_order_and_distinct_sides(self):
        p = AsyncMock()

        async def game(task, team):
            return [dict(stop="terminal", stars=k) for k in [int(team[0][-1]), int(team[2][-1])]]

        p.run.side_effect = game
        start = ["0"] * 5
        trial = ["1"] * 5
        result = await panels.play(
            p, self.decks.get("valid", 1), start, trial, [["2"] * 5, ["3"] * 5]
        )
        self.assertEqual(result["attacks"][0], [[0, 1], [2, 2]])
        self.assertEqual(result["defences"][0], [[2, 0], [3, 0]])
        self.assertEqual(result["games"], 24)
        self.assertEqual(p.run.await_count, 12)

    async def test_transfer_needs_unseen_blocks_even_if_training_games_improve(self):
        c = self.decks.get("train", 1)[0]
        f = c["family"]
        student = dict(version=2, team=self.team(2))
        self.decks.steps = 3
        ref = self.store.put_json
        previous = student["team"][4]
        feedback = dict(
            panel=ref([dict(card=c, actor=self.initial[:2])]),
            allowed=[f],
            plan="next",
            baseline=ref({f: dict(stars=1)}),
            outcomes=ref({f: dict(free=dict(stars=0))}),
        )
        p = AsyncMock()
        for score in [1, 0]:
            p.run.return_value = [dict(stars=1), dict(stars=score)]
            await plans.transfer(self.store, p, student, feedback, self.decks, self.controls)
            self.assertEqual(student["transfer"]["qualified"], score == 0)
            self.assertFalse(student["transfer"]["accepted"])
            self.assertEqual(student["team"][4], previous)
        self.assertEqual(student["transfer"]["forward"]["reasons"], ["missing_forward_blocks"])
        self.assertEqual(p.run.await_count, 2)

    async def test_unconfirmed_planner_cannot_cross_the_experiment_boundary(self):
        self.decks.steps = 1
        self.decks.identities = {}
        continuation(self.store, self.decks)
        new_plan = self.store.put(b"unconfirmed")
        flow = self.flow()

        async def change(store, pool, student, feedback, decks, controls):
            student["team"][4] = new_plan

        with patch.object(plans, "transfer", change):
            report = await flow.run(time.time() + 60)
        self.assertEqual(self.store.find("students/1")["team"][4], new_plan)
        self.assertEqual(report["confirmed"][4], self.initial[4])
        target = Store(self.root / "future")
        seed = continuation(target, self.decks, self.store, fingerprint(report))
        self.assertEqual(seed["team"], self.team(1)[:4] + [self.initial[4]])
        self.assertEqual(target.json(seed["adam"]), 1)

    async def test_temporary_outage_retry_and_coalescing(self):
        self.slots[0][1].failure = TimeoutError()
        self.pool.start()
        job = dict(card=self.decks.get("tune", 1)[0], mode="match")
        results = await asyncio.gather(*(self.pool.run(job, self.initial) for _ in range(5)))
        self.assertEqual(len(results), 5)
        self.assertEqual(self.pool.counts["retries"], 1)
        self.assertEqual(sum(len(s.work) for _, s in self.slots), 2)
        await self.pool.run(job, self.initial)
        self.assertEqual(sum(len(s.work) for _, s in self.slots), 2)
        with self.assertRaises(ValueError):
            await self.pool.run(dict(job, mode="attack"), self.initial)

    async def test_corruption_stops_without_retry(self):
        self.pool.start()
        self.slots[0][1].failure = ValueError("digest")
        with self.assertRaisesRegex(ValueError, "digest"):
            await self.pool.run(dict(card=self.decks.get("train", 1)[0], mode="fork"), self.initial)
        self.assertEqual(self.pool.counts["retries"], 0)

    async def test_unavailable_host_skipped_but_divergence_fatal(self):
        hosts = dict(desktop=dict(slots=1), remote=dict(slots=2, address="test"))
        dummy = dict(stars=1, digest="q")
        expected = [dict(data=dummy), dict(data=[dummy, dummy]), dict(data=dummy)]
        for diverged in (False, True):
            with (
                patch("tools.ai.raid_flow.__main__.deploy", new=AsyncMock(return_value="remote")),
                patch("tools.ai.raid_flow.__main__.package", return_value=("key", b"")),
                patch(
                    "tools.ai.raid_flow.__main__.Slot.__call__",
                    new=AsyncMock(
                        side_effect=expected + [dict(data=[]) if diverged else ConnectionError()]
                    ),
                ),
            ):
                call = actors(
                    self.store, None, {}, {}, hosts, 100, {}, self.initial, self.controls[0]
                )
                if diverged:
                    with self.assertRaisesRegex(ValueError, "divergence"):
                        await call
                else:
                    self.assertEqual(len(await call), 1)

    def test_protocol_and_immutable_objects(self):
        bind(self.root, self.store, "method", 1200, 600)
        bind(self.root, self.store, "method", 2400, 600)
        for other, sig in [(self.store, "different"), (Store(self.root / "duplicate"), "method")]:
            with self.assertRaisesRegex(ValueError, "Conflicting"):
                bind(self.root, other, sig, 3400, 400)
        key = self.store.put(b"valid")
        self.store.object_path(key).write_bytes(b"bad")
        with self.assertRaises(ValueError):
            self.store.get(key)
        with self.assertRaises(ValueError):
            self.store.get("../private")

    def test_scheduling_and_messages(self):
        rows = [dict(family=str(i), last=1, difficulty=i % 7 / 7, visits=0) for i in range(80)]
        self.assertFalse(sampling.refresh(rows, 3))
        groups = [{r["family"] for r in sampling.refresh(rows, i)} for i in range(4, 7)]
        self.assertEqual(len(set.union(*groups)), 12)
        msg = dict(task=dict(pair=True, mode="match"), weights=self.initial + self.controls[1][2:])
        msg["blobs"] = {k: self.store.get(k).decode() for k in msg["weights"]}
        cache = {}
        self.assertEqual(len(actor.receive(actor.parse(actor.wire(msg)), cache)), 8)
        bad = dict(msg, blobs={self.initial[0]: "changed"})
        with self.assertRaisesRegex(ValueError, "Changed"):
            actor.receive(bad, cache)


if __name__ == "__main__":
    unittest.main()
