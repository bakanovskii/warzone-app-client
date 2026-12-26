"""Local protocol and process lifecycle tests. No network or game simulations."""

import asyncio
import os
import sys
import tempfile
import threading
import time
import unittest
from contextlib import chdir
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_continuations import PriorRoundingMismatch
from tools.ai.raid_flow import actor, pool
from tools.ai.raid_flow.__main__ import actor_hosts
from tools.ai.raid_flow.actor import wire
from tools.ai.raid_flow.store import Store, digest


class TestRequest(unittest.TestCase):
    def setUp(self):
        actor._packed_model.cache_clear()
        self.addCleanup(actor._packed_model.cache_clear)
        self.blobs = {digest(b): b for b in (b'{"v":"a.b"}', b"1", b"2", b"3", b"4")}
        self.team = list(self.blobs)

    def test_compressed_models_shared_across_slots_preserve_order_and_content(self):
        for i, team in enumerate((self.team, self.team[::-1])):
            message = actor.request(str(i), {"mode": "match"}, team, self.blobs, 20)
            self.assertEqual(message.count(b"\n"), 1)
            job = actor.read_request(message)
            cache = {}
            actor.receive(job, cache)
            self.assertEqual(job["weights"], team)
            self.assertEqual(job["key"], str(i))
            self.assertEqual({k: v.encode() for k, v in cache.items()}, self.blobs)
        self.assertEqual(actor._packed_model.cache_info().hits, len(self.blobs))
        job = dict(key="k", task={}, weights=self.team, blobs={}, timeout=10)
        self.assertEqual(actor.read_request(wire(job)), job)
        self.assertEqual(actor.read_request(actor.request("k", {}, self.team, {}, 10)), job)

    def test_bound_entire_job_and_reject_missing_extra_and_swapped_weights(self):
        msg = actor.request("k", {}, self.team, self.blobs, 10)
        header, *parts = msg.strip().split(b".")
        for invalid in [parts[:-1], parts + [parts[0]], []]:
            with self.assertRaisesRegex(ValueError, "Invalid model frames"):
                actor.read_request(b".".join([header, *invalid]))
        switched = actor.read_request(b".".join([header, *reversed(parts)]))
        with self.assertRaisesRegex(ValueError, "Changed model"):
            actor.receive(switched, {})
        size = len(actor.encode(actor.parse(header))) + sum(map(len, self.blobs.values()))
        with patch.object(actor, "MAX_REPLY", size):
            actor.receive(actor.read_request(msg), {})
        with (
            patch.object(actor, "MAX_REPLY", size - 1),
            self.assertRaisesRegex(ValueError, "versized job"),
        ):
            actor.read_request(msg)

    def test_large_models_are_sent_without_retaining_them(self):
        data = b"0" * ((512 << 10) + 1)
        key = digest(data)
        message = actor.request("k", {}, [key] * 5, {key: data}, 10)
        actor.receive(actor.read_request(message), {})
        self.assertEqual(actor._packed_model.cache_info().currsize, 0)


class TestDeployment(unittest.IsolatedAsyncioTestCase):
    async def test_remote_slot_has_an_exclusive_lease_inside_timeout(self):
        worker = pool.Slot(None, dict(address="remote", slot_index=4), "base", time.time() + 60)
        with (
            patch.object(pool, "ssh", return_value=["ssh"]),
            patch.object(asyncio, "create_subprocess_exec", new_callable=AsyncMock) as spawn,
        ):
            await worker.connect()
            self.assertRegex(
                spawn.await_args.args[-1], r"timeout -k 3 \d+ flock -w 20 \.actor-4\.lock prlimit"
            )
            worker.host["slot_index"] = -1
            with self.assertRaisesRegex(ValueError, "Invalid remote slot"):
                await worker.connect()
            self.assertEqual(spawn.await_count, 1)

    async def test_deploy_sends_bundle_once_and_verifies_each_time(self):
        # Exercise the actual remote shell snippet in a disposable local directory.
        sent = []
        spawn = asyncio.create_subprocess_exec

        async def local(*args, **kwargs):
            p = await spawn(*args, **kwargs)
            communicate = p.communicate

            async def measure(data):
                sent.append(len(data))
                return await communicate(data)

            p.communicate = measure
            return p

        with (
            tempfile.TemporaryDirectory() as tmp,
            chdir(tmp),
            patch.object(pool, "ssh", return_value=["bash", "-c"]),
            patch.object(asyncio, "create_subprocess_exec", side_effect=local),
        ):
            Path("lab").mkdir()
            asset = Path("model")
            asset.write_bytes(b"frozen model")
            key, blob = pool.package({"asset": asset}, {"asset": digest(asset.read_bytes())})
            host = dict(workspace="lab")
            dest = await pool.deploy(host, key, blob)
            self.assertEqual(await pool.deploy(host, key, blob), dest)
            (Path(dest) / "asset").write_bytes(b"drift")
            with self.assertRaises(RuntimeError):
                await pool.deploy(host, key, blob)
            self.assertEqual(sent, [len(blob), 0, 0])

    async def test_failed_connection_is_retryable(self):
        with patch.object(pool, "ssh", return_value=["bash", "-c", "exit 255"]):
            with self.assertRaises(ConnectionError):
                await pool.deploy(dict(workspace="lab"), "a" * 64, b"payload")


class TestSlot(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.slot = pool.Slot(None, {}, Path.cwd(), time.time() + 30)
        self.addAsyncCleanup(self.slot.close)

    async def test_close_releases_a_full_pipe(self):
        p = self.slot.process = await asyncio.create_subprocess_exec(
            sys.executable,
            "-B",
            "-c",
            "import sys; sys.stdout.buffer.write(b'x' * (1 << 20))",
            stdin=-1,
            stdout=-1,
            limit=4096,
            start_new_session=True,
        )
        self.assertEqual(await p.stdout.readexactly(1), b"x")
        await asyncio.wait_for(self.slot.close(), 3)
        self.assertEqual(p.returncode, 0)
        self.assertIsNone(self.slot.process)

    async def test_actor_is_isolated_and_cleanly_reaped(self):
        await self.slot.connect()
        p = self.slot.process
        self.assertEqual(os.getpgid(p.pid), p.pid)
        self.assertNotEqual(os.getpgrp(), p.pid)
        await self.slot.close()
        self.assertEqual(p.returncode, 0)

    async def test_truncated_reply_is_transient_but_integrity_errors_are_not(self):
        p = Mock()
        p.stdin.drain = AsyncMock()
        p.stdout.readline = AsyncMock(
            side_effect=[
                b"YWJj",
                wire(dict(key="other")),
                wire(dict(key="key", transient=True, error="Arena timeout")),
            ]
        )
        self.slot.process = p
        try:
            with self.assertRaises(ConnectionError):
                await self.slot("key", {}, [])
            with self.assertRaisesRegex(ValueError, "Stale reply"):
                await self.slot("key", {}, [])
            with self.assertRaises(pool.SimulationTimeout):
                await self.slot("key", {}, [])
        finally:
            self.slot.process = None

    async def test_close_cancellation_still_reaps_local_process(self):
        p = self.slot.process = await asyncio.create_subprocess_exec(
            sys.executable,
            "-B",
            "-c",
            "import time; print('ready',flush=True); time.sleep(20)",
            stdin=-1,
            stdout=-1,
            start_new_session=True,
        )
        await p.stdout.readline()
        self.assertEqual(os.getpgid(p.pid), p.pid)
        closing = asyncio.create_task(self.slot.close())
        await asyncio.sleep(0)
        closing.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await asyncio.wait_for(closing, 3)
        self.assertIsNotNone(p.returncode)


class TestScheduling(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.slot = AsyncMock()
        self.queue = pool.Pool(Store(temp.name), "test", [("local", self.slot)])
        self.queue.start()
        self.addAsyncCleanup(self.queue.close)
        self.job = dict(mode="fork", card=dict(split="train", family="A"))

    async def test_rounding_replays_one_whole_fork_and_coalesces_callers(self):
        self.queue.split_forks = True
        self.slot.return_value = dict(data="serial", seconds=1)
        with patch("tools.ai.raid_flow.forks.parallel_fork", side_effect=PriorRoundingMismatch()):
            answers = await asyncio.gather(*(self.queue.run(self.job, ["w"]) for _ in range(2)))
            self.assertEqual(answers, ["serial", "serial"])
            self.assertEqual(await self.queue.run(self.job, ["w"]), "serial")
        self.slot.assert_awaited_once()
        self.assertEqual(self.slot.await_args.args[1:], (self.job, ["w"]))
        self.assertEqual(self.queue.telemetry()["prior_replays"], 1)

    async def test_no_retry_for_changed_commands_or_failed_single_actor(self):
        self.queue.split_forks = True
        with patch(
            "tools.ai.raid_flow.forks.parallel_fork",
            side_effect=[ValueError("changed command"), PriorRoundingMismatch()],
        ):
            with self.assertRaisesRegex(ValueError, "changed command"):
                await self.queue.run(self.job, ["w"])
            self.slot.assert_not_awaited()
            self.slot.side_effect = PriorRoundingMismatch()
            with self.assertRaises(PriorRoundingMismatch):
                await self.queue.run(self.job, ["w"])
        self.slot.assert_awaited_once()
        self.assertFalse(self.queue.pending)
        self.assertFalse(self.queue.counts)

    async def test_forward_hint_keeps_the_same_cache_key_and_leaves_valid_alone(self):
        slow = AsyncMock(return_value=dict(data="slow", seconds=1))
        fast = AsyncMock(return_value=dict(data="fast", seconds=1))
        queue = pool.Pool(
            self.queue.store, "rank", [("slow", slow), ("fast", fast)], branch_priority={"fast": 2}
        )
        queue.start()
        self.addAsyncCleanup(queue.close)
        await asyncio.sleep(0)
        task = dict(self.job, mode="match")
        self.assertEqual(await queue.run(task, ["w"], prefer_fast=True), "fast")
        self.assertEqual(await queue.run(task, ["w"]), "fast")
        valid = dict(task, card=dict(family="B", split="valid"))
        self.assertEqual(await queue.run(valid, ["w"], prefer_fast=True), "slow")
        fast.assert_awaited_once()
        slow.assert_awaited_once()

    async def test_linked_result_waits_for_sync_while_another_worker_can_finish(self):
        slow = AsyncMock(return_value=dict(data="slow", seconds=1))
        fast = AsyncMock(return_value=dict(data="fast", seconds=1))
        store = self.queue.store
        queue = pool.Pool(store, "disk", [("one", slow), ("two", fast)])
        queue.start()
        self.addAsyncCleanup(queue.close)
        published = asyncio.Event()
        release = threading.Event()
        loop = asyncio.get_running_loop()
        original = store.record

        def delayed(name, row):
            original(name, row)
            if row["host"] == "one":
                loop.call_soon_threadsafe(published.set)
                if not release.wait(5):
                    raise TimeoutError("Disk blocked event loop")

        with patch.object(store, "record", delayed):
            first = asyncio.create_task(queue.run(self.job, []))
            try:
                await asyncio.wait_for(published.wait(), 2)
                second = asyncio.create_task(queue.run(self.job, []))
                other = dict(self.job, card=dict(family="B", split="train"))
                self.assertEqual(await asyncio.wait_for(queue.run(other, []), 2), "fast")
                self.assertFalse(first.done())
                self.assertFalse(second.done())
                self.assertEqual(queue.telemetry()["saving"], 1)
            finally:
                release.set()
            self.assertEqual(await asyncio.gather(first, second), ["slow", "slow"])
        self.assertEqual(await queue.run(self.job, []), "slow")
        slow.assert_awaited_once()
        fast.assert_awaited_once()
        self.assertGreater(queue.telemetry()["save_seconds"], 0)

    async def test_failed_write_does_not_count_or_cache_a_success(self):
        self.slot.return_value = dict(data="ok", seconds=1)
        with patch.object(self.queue.store, "record", side_effect=OSError("disk full")):
            with self.assertRaisesRegex(OSError, "disk full"):
                await self.queue.run(self.job, [])
        self.assertFalse(self.queue.counts)
        self.assertFalse(self.queue.pending)
        self.assertEqual(await self.queue.run(self.job, []), "ok")
        self.assertEqual(self.slot.await_count, 2)

    async def test_close_waits_for_started_writers(self):
        loop = asyncio.get_running_loop()
        started = asyncio.Event()
        release = threading.Event()
        done = threading.Event()
        self.slot.return_value = dict(data="ok", seconds=1)

        def blocked(*args):
            loop.call_soon_threadsafe(started.set)
            if release.wait(5):
                done.set()

        with patch.object(self.queue, "_record", blocked):
            job = asyncio.create_task(self.queue.run(self.job, []))
            try:
                await asyncio.wait_for(started.wait(), 2)
                closing = asyncio.create_task(self.queue.close())
                await asyncio.sleep(0)
                self.assertFalse(done.is_set())
                self.assertFalse(closing.done())
            finally:
                release.set()
            await asyncio.wait_for(closing, 2)
            self.assertTrue(done.is_set())
            self.assertFalse(self.queue.saving)
            with self.assertRaises(asyncio.CancelledError):
                await job

    async def test_arena_timeout_keeps_host_and_queue_class(self):
        calls = []

        async def answer(key, task, team):
            calls.append(task["card"]["family"])
            self.assertIn("fork", self.queue.telemetry()["oldest_seconds"])
            if len(calls) == 1:
                raise pool.SimulationTimeout()
            return dict(data=calls[-1], seconds=0.1)

        self.slot.side_effect = answer
        other = dict(self.job, card=dict(split="train", family="B"))
        both = asyncio.gather(self.queue.run(self.job, []), self.queue.run(other, []))
        self.assertEqual(await asyncio.wait_for(both, 2), ["A", "B"])
        self.assertEqual(calls, ["A", "B", "A"])
        self.assertEqual(self.queue.counts["retries"], 1)
        self.assertFalse(self.queue.pause_until)
        self.assertFalse(self.queue.telemetry()["oldest_seconds"])
        self.slot.close.assert_not_awaited()

    async def test_retry_limit_and_waiter_coalescing(self):
        self.slot.side_effect = pool.SimulationTimeout("Arena timeout")
        requests = asyncio.gather(
            *(self.queue.run(self.job, []) for _ in range(3)), return_exceptions=True
        )
        results = await asyncio.wait_for(requests, 2)
        self.assertTrue(all(isinstance(err, pool.SimulationTimeout) for err in results))
        self.assertEqual(self.slot.await_count, 4)
        self.assertEqual(self.queue.counts["retries"], 3)
        self.assertFalse(self.queue.pending)

    async def test_host_disconnect_preserves_retry_lane(self):
        waiting = asyncio.Event()
        self.slot.side_effect = ConnectionError()

        async def paused():
            waiting.set()
            await asyncio.sleep(20)

        self.slot.close.side_effect = paused
        request = asyncio.create_task(self.queue.run(self.job, []))
        await asyncio.wait_for(waiting.wait(), 2)
        stats = self.queue.telemetry()
        self.assertEqual(stats["waiting"]["fork"], 1)
        self.assertEqual(stats["waiting"]["sample"], 0)
        self.assertGreater(self.queue.pause_until["local"], time.monotonic())
        self.slot.close.side_effect = None
        await self.queue.close()
        with self.assertRaises(asyncio.CancelledError):
            await request

    async def test_priorities_are_optional_and_strictly_nonnegative_integers(self):
        config = dict(hosts={"a": dict(slots=1, branch_priority=2), "b": dict(slots=1)})
        self.assertEqual(actor_hosts(config)["a"]["branch_priority"], 2)
        self.assertNotIn("branch_priority", actor_hosts(config)["b"])
        for value in (True, -1, 0.5, "1", None):
            config["hosts"]["a"]["branch_priority"] = value
            with self.assertRaisesRegex(ValueError, "branch priority"):
                actor_hosts(config)
            with self.assertRaisesRegex(ValueError, "branch priority"):
                pool.Pool(self.queue.store, "sig", self.queue.slots, branch_priority={"a": value})

    async def test_priorities_only_break_ties_between_available_slots(self):
        loop = asyncio.get_running_loop()
        workers = [(host, AsyncMock()) for host in ("mid", "fast", "other", "slow")]
        direct = pool.Pool(
            self.queue.store,
            "sig",
            workers,
            branch_priority={"mid": 1, "fast": 2, "other": 2},
        )
        direct.idle = {h: (h, loop.create_future()) for h, _ in workers}
        task = dict(self.job, mode="branch", steps=["stock"] * 12)

        def assigned(job):
            waiting = direct.idle.copy()
            direct.queues[pool.QUEUE[job["mode"]]].append(("key", job, ["w"], 0))
            direct.dispatch()
            return [h for h, (_, request) in waiting.items() if request.done()]

        self.assertEqual(
            direct.preferred_slot(
                direct.idle, dict(self.job, mode="match"), ["w"], prefer_fast=True
            ),
            "fast",
        )
        self.assertEqual(
            direct.preferred_slot(
                direct.idle, dict(self.job, mode="attack"), ["w"], prefer_fast=True
            ),
            "fast",
        )
        self.assertEqual(assigned(dict(self.job, mode="attack")), ["slow"])
        self.assertEqual(assigned(task), ["fast"])
        direct.warm["mid"] = (["w"], "A", ["plan_trace"] * 12)
        direct.warm["other"] = (["w"], "A", ["plan_trace"] * 10)
        self.assertEqual(assigned(task), ["mid"])
        self.assertEqual(assigned(task), ["other"])

    async def test_measured_cost_uses_only_free_train_roots_and_available_hosts(self):
        queue = self.queue
        queue.branch_priority = {"fast": 2, "mid": 1}
        root = dict(self.job, mode="branch", steps=["plan_trace"] * 12)
        for f, elapsed in [("A", 9), ("B", 2), ("C", 6)]:
            self.slot.return_value = dict(data=f, seconds=elapsed)
            await queue.run(dict(root, card=dict(family=f, split="train")), ["w"])
        self.slot.return_value = dict(data="other", seconds=1)
        for changes in (dict(teacher=2), dict(steps=["puct"]), dict(full_trace=True)):
            await queue.run(dict(root, **changes), ["w"])
        self.assertEqual(queue.root_seconds, {"A": 9, "B": 2, "C": 6})
        direct = pool.Pool(queue.store, "rank", queue.slots, branch_priority=queue.branch_priority)
        direct.root_seconds.update(queue.root_seconds)
        direct.idle = {h: (h, None) for h in ("mid", "fast", "slow")}
        for mode in ("probe", "match"):
            for f, host in [("A", "fast"), ("B", "slow"), ("C", "mid"), ("D", "mid")]:
                job = dict(mode=mode, card=dict(split="train", family=f))
                self.assertEqual(direct.preferred_slot(direct.idle, job, []), host)
            for split in ("tune", "valid"):
                job = dict(mode=mode, card=dict(split=split, family="A"))
                self.assertEqual(direct.preferred_slot(direct.idle, job, []), "mid")
        job = dict(self.job, mode="match")
        self.assertEqual(direct.preferred_slot(["slow", "mid"], job, []), "mid")
        self.assertEqual(direct.preferred_slot(["slow"], job, []), "slow")
        await queue.close()
        self.assertFalse(queue.root_seconds)

    async def test_small_probe_panel_ranks_among_free_workers_and_reuses_cached_results(self):
        names = ["slow", "slow", "slow", "slow", "fast", "fast"]
        workers = [(h, AsyncMock(return_value=dict(data=h, seconds=1))) for h in names]
        queue = pool.Pool(self.queue.store, "panel", workers, branch_priority={"fast": 2})
        queue.root_seconds.update(A=5, B=9, C=1)
        queue.start()
        self.addAsyncCleanup(queue.close)
        await asyncio.sleep(0)
        probe = dict(self.job, mode="probe")
        self.assertEqual(await queue.run(probe, ["w"], probe_count=3), "fast")
        self.assertEqual(await queue.run(probe, ["w"]), "fast")
        self.assertEqual(await queue.run(probe, ["v"], probe_count=9), "slow")
        self.assertEqual(sum(slot.await_count for _, slot in workers), 2)

    async def test_priorities_leave_teacher_and_untimed_tests_alone_and_skip_paused_hosts(self):
        loop = asyncio.get_running_loop()
        workers = [(host, AsyncMock()) for host in ("first", "fast", "last")]
        direct = pool.Pool(self.queue.store, "sig", workers, branch_priority={"fast": 2})
        for mode, teacher in (("branch", 2), ("match", None), ("probe", None), ("branch", None)):
            direct.idle = {h: (h, loop.create_future()) for h, _ in workers}
            if mode == "branch" and teacher is None:
                direct.pause_until["fast"] = time.monotonic() + 60
            job = dict(self.job, mode=mode, teacher=teacher)
            direct.queues[pool.QUEUE[mode]].append(("key", job, ["w"], 0))
            direct.dispatch()
            self.assertEqual(list(direct.idle), ["fast", "last"])
            for _, future in direct.idle.values():
                future.cancel()

    async def test_handoff_uses_longest_available_prefix_and_skips_paused_host(self):
        loop = asyncio.get_running_loop()
        queue = pool.Pool(self.queue.store, "handoff", [("host", AsyncMock())], split_forks=True)
        self.addAsyncCleanup(queue.close)
        for host, length in (("short", 2), ("offline", 7), ("long", 5)):
            queue.warm[host] = (["w"], "A", ["plan_trace"] * length)
            queue.offers[host] = (host, loop.create_future())
        queue.pause_until["offline"] = time.monotonic() + 60
        job = dict(self.job, mode="branch", steps=["stock"] * 8)
        ready = queue.offers["long"][1]
        request = asyncio.create_task(queue.run(job, ["w"]))
        key, task, team, retries = await asyncio.wait_for(ready, 1)
        self.assertEqual((task, team, retries), (job, ["w"], 0))
        self.assertEqual(set(queue.offers), {"short", "offline"})
        queue.pending.pop(key).set_result("restored")
        self.assertEqual(await request, "restored")

    async def test_warm_branch_gets_first_refusal_under_contention(self):
        for case in ("continuation", "different", "teacher", "diverged", "expired"):
            # The positive case checks priority independently of CI load.
            timeout = 1 if case == "continuation" else pool.HANDOFF_SECONDS
            with self.subTest(case=case), patch.object(pool, "HANDOFF_SECONDS", timeout):
                await self.check_handoff(case)

    async def check_handoff(self, case):
        started = asyncio.Event()
        release = asyncio.Event()
        order = []

        async def answer(key, task, team):
            order.append(task["card"]["family"])
            if len(order) == 1:
                started.set()
                await release.wait()
            return dict(data=order[-1], seconds=0.1, reused_replies=0)

        slot = AsyncMock(side_effect=answer)
        queue = pool.Pool(self.queue.store, case, [("host", slot)], split_forks=True)
        queue.start()
        root = dict(self.job, mode="branch", steps=["plan_trace"] * 24)
        other = dict(root, card=dict(family="B", split="train"), steps=["stock"])
        child = dict(root, steps=["stock"] * 12 + ["puct"])
        if case == "teacher":
            child.update(teacher=13, steps=["stock"] * 12 + ["teacher_offer"])
        if case == "diverged":
            child.update(steps=["puct", "stock"])
        try:
            first = asyncio.create_task(queue.run(root, ["w"]))
            await asyncio.wait_for(started.wait(), 2)
            queued = asyncio.create_task(queue.run(other, ["w"]))
            await asyncio.sleep(0)
            release.set()
            await asyncio.wait_for(first, 2)
            if case != "expired":
                team = ["z"] if case == "different" else ["w"]
                await asyncio.wait_for(queue.run(child, team), 2)
            await asyncio.wait_for(queued, 2)
            if case == "continuation":
                self.assertEqual(order, ["A", "A", "B"])
            else:
                self.assertEqual(order[:2], ["A", "B"])
            self.assertFalse(queue.offers)
        finally:
            await queue.close()

    async def test_branch_prefers_idle_parent_without_blocking_its_siblings(self):
        release = asyncio.Event()
        started = asyncio.Event()
        calls = []

        def actor(name):
            async def answer(key, task, team):
                calls.append((name, task["steps"][-1]))
                if task["steps"][-1] == "puct":
                    started.set()
                    await release.wait()
                return dict(
                    data=name,
                    seconds=0.1,
                    reused_replies=12 if name == "one" and len(calls) > 1 else 0,
                )

            return AsyncMock(side_effect=answer)

        workers = [("local", actor(name)) for name in ("one", "two")]
        queue = pool.Pool(self.queue.store, "warm", workers, split_forks=True)
        queue.start()
        self.addAsyncCleanup(queue.close)

        async def submit(steps):
            return await asyncio.wait_for(
                queue.run(dict(self.job, mode="branch", steps=steps), ["w"]), 2
            )

        self.assertEqual(await submit(["plan_trace"] * 24), "one")
        primary = asyncio.create_task(submit(["stock"] * 12 + ["puct"]))
        try:
            await asyncio.wait_for(started.wait(), 2)
            self.assertEqual(await submit(["stock"] * 9 + ["shot"]), "two")
        finally:
            release.set()
        self.assertEqual(await primary, "one")
        self.assertEqual(await submit(["stock"] * 12 + ["puct", "move"]), "one")
        self.assertEqual(queue.telemetry()["reused_replies"], 24)
        self.assertEqual([x[0] for x in calls], ["one", "one", "two", "one"])

    async def test_branch_affinity_does_not_cross_weights_or_cards(self):
        queue = self.queue
        loop = asyncio.get_running_loop()
        for team, family in ((["w2"], "A"), (["w1"], "B")):
            direct = pool.Pool(queue.store, "cold", [("a", AsyncMock()), ("b", AsyncMock())])
            first, second = loop.create_future(), loop.create_future()
            direct.idle = {1: ("a", first), 2: ("b", second)}
            direct.warm[2] = (["w1"], "A", ["plan_trace"] * 24)
            task = dict(
                self.job,
                card=dict(split="train", family=family),
                mode="branch",
                steps=["stock"] * 12,
            )
            direct.queues["fork"].append(("key", task, team, 0))
            direct.dispatch()
            self.assertTrue(first.done())
            self.assertFalse(second.done())
            second.cancel()


if __name__ == "__main__":
    unittest.main()
