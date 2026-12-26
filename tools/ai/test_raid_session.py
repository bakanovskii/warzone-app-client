"""Process boundaries and backpressure of the optional warm simulation slot."""

import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import actor, pool
from tools.ai.raid_flow.__main__ import actor_hosts
from tools.ai.raid_flow.store import Store


class SessionTests(unittest.TestCase):
    def test_reuse_requires_a_boolean_and_allows_per_host_opt_out(self):
        config = dict(hosts={"a": dict(slots=3), "b": dict(slots=1, reuse_arena=False)})
        self.assertFalse(actor_hosts(config)["a"]["reuse_arena"])
        config["reuse_arena"] = True
        self.assertTrue(actor_hosts(config)["a"]["reuse_arena"])
        self.assertFalse(actor_hosts(config)["b"]["reuse_arena"])
        self.assertNotIn("reuse_arena", config["hosts"]["a"])
        with self.assertRaises(ValueError):
            actor_hosts(dict(config, reuse_arena=1))
        config["hosts"]["a"]["reuse_arena"] = "yes"
        with self.assertRaises(ValueError):
            actor_hosts(config)

    def setUp(self):
        self.session = actor.ArenaSession()
        self.addCleanup(self.session.close)

    def call(self, script, payload=b"one\n", *, limit=3, args=()):
        return self.session.query(
            [sys.executable, "-BSu", "-c", script, *args],
            cwd=Path.cwd(),
            env=os.environ.copy(),
            payload=payload,
            timeout=limit,
        )

    def test_saturated_pipes_and_command_changes(self):
        script = """import sys
for line in sys.stdin.buffer:
    sys.stderr.buffer.write(b"!" * 200000)
    sys.stdout.buffer.write(line)
"""
        large = b"a" * 300000 + b"\n"
        self.assertEqual(self.call(script, large), large)
        first = self.session.process
        self.assertEqual(self.call(script), b"one\n")
        self.assertIs(self.session.process, first)
        self.assertEqual(self.call(script, args=("different-limit",)), b"one\n")
        self.assertIsNot(self.session.process, first)
        self.assertIsNotNone(first.returncode)
        last = self.session.process
        self.session.close()
        self.assertIsNotNone(last.returncode)

    def test_deadline_covers_input_and_unterminated_output(self):
        for script, payload in (
            ("import time; time.sleep(20)", b"x" * (2 << 20) + b"\n"),
            ("import time,sys; print(input(),end=''); time.sleep(20)", b"two\n"),
        ):
            with self.assertRaises(TimeoutError):
                self.call(script, payload, limit=0.15)
            self.assertIsNone(self.session.process)
        self.assertEqual(self.call("print(input())"), b"one\n")

    def test_eof_and_excess_output_reset_the_child(self):
        with self.assertRaisesRegex(RuntimeError, "closed stdout"):
            self.call("print(input(),end='')")
        self.assertIsNone(self.session.process)
        with patch.object(actor, "MAX_REPLY", 12):
            with self.assertRaisesRegex(ValueError, "Oversized arena reply"):
                self.call("print(input()*10)")
        self.assertIsNone(self.session.process)
        self.assertEqual(self.call("print(input())"), b"one\n")


# A test process loads the roster at startup, exactly once per launch.
ARENA = """#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
with (Path(__file__).parent / "starts").open("a") as log:
    print(os.getpid(), Path("player.actor.json").read_text(), file=log)
league = json.loads(Path("league.json").read_bytes())
game = dict(termination="terminal", payout=dict(stars=2))
for line in sys.stdin:
    row = json.loads(line)
    outcomes = {e["name"]: game for e in league}
    digests = {e["name"]: f"{os.getpid():064x}" for e in league}
    print(json.dumps(dict(raid=row["raid"], opponents=dict(archived_attack=outcomes),
                          command_digests=dict(archived_attack=digests))), flush=True)
"""


class WarmSlotTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        arena = self.root / "action-arena"
        arena.write_text(ARENA)
        arena.chmod(0o700)
        store = Store(self.root)
        self.team = [store.put(f"player-{i}".encode()) for i in range(5)]
        self.worker = pool.Slot(store, {}, self.root, time.time() + 30)
        self.addAsyncCleanup(self.worker.close)

    async def play(self, index, weights, pair=False):
        card = dict(
            raid=index,
            family="a",
            split="train",
            mission=dict(opponent=dict(name="")),
            position=dict(pvp=dict(messages=[])),
        )
        return await self.worker(str(index), dict(mode="match", card=card, pair=pair), weights)

    async def test_old_cli_starts_a_new_process_for_each_job(self):
        for i in range(2):
            self.assertNotIn("reused_replies", await self.play(i, self.team))
        self.assertEqual(len((self.root / "starts").read_text().splitlines()), 2)

    async def test_ordered_team_pair_and_eof(self):
        self.worker.host["reuse_arena"] = True
        first = await self.play(1, self.team)
        self.assertEqual(first["reused_replies"], 0)
        self.assertEqual(first["data"], (await self.play(2, self.team))["data"])
        swapped = self.team[::-1]
        await self.play(3, swapped)
        paired = await self.play(4, swapped + swapped[2:], pair=True)
        self.assertEqual(len(paired["data"]), 2)
        self.assertEqual(paired["data"][0], paired["data"][1])
        await self.play(5, swapped)
        await self.worker.close()
        launches = [line.split() for line in (self.root / "starts").read_text().splitlines()]
        self.assertEqual(
            [name for _, name in launches], ["player-0", "player-4", "player-4", "player-4"]
        )
        for pid, _ in launches:
            with self.assertRaises(ProcessLookupError):
                os.kill(int(pid), 0)


if __name__ == "__main__":
    unittest.main()
