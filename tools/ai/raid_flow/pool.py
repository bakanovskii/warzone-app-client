"""One shared work queue across the pipeline, with a persistent actor per slot."""

import asyncio
import io
import os
import re
import shlex
import signal
import tarfile
import time
from collections import Counter, deque
from contextlib import suppress
from pathlib import Path

from .actor import parse, request
from .store import digest, fingerprint, require

REPO = Path(__file__).resolve().parents[3]
# Give latency-sensitive queries room without starving long-running searches.
SCHEDULE = ("sample", "fork", "sample", "probe", "test", "sample", "fork", "test")
QUEUE = {
    "attack": "sample",
    "defence": "sample",
    "joint": "sample",
    "probe": "probe",
    "menu": "probe",
    "fork": "fork",
    "branch": "fork",
    "match": "test",
}
LIMIT = 64 << 20
HANDOFF_SECONDS = 0.02


class SimulationTimeout(TimeoutError):
    """The actor returned a complete response after its arena timed out."""


def pack_paths(lab):
    paths = {str(p.relative_to(lab)): p for p in (lab / "pack").glob("*.json")}
    for k in ("policy", "value", "gen-policy", "gen-value", "plan"):
        paths[f"models/{k}.json"] = lab / "models" / f"{k}.json"
    paths["action-arena"] = lab / "action-arena"
    for k in (
        "raid_horizon.py",
        "raid_continuations.py",
        *[
            f"raid_flow/{v}.py"
            for v in ("__init__", "store", "actor", "native", "forks", "reanalysis")
        ],
    ):
        paths["tools/ai/" + k] = REPO / "tools/ai" / k
    require("pack/scene.json" in paths, "Missing native pack")
    return paths


def ssh(host):
    address = host["address"]
    require(
        re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*@[A-Za-z0-9][A-Za-z0-9.-]*", address),
        "Invalid worker",
    )
    return [
        "ssh",
        "-T",
        "-F",
        "/dev/null",
        "-i",
        str(Path(host["identity"]).expanduser()),
        "-o",
        "IdentitiesOnly=yes",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=20",
        "-o",
        "ServerAliveCountMax=2",
        address,
    ]


def package(files, pins):
    manifest = "".join(f"{v}  {k}\n" for k, v in sorted(pins.items())).encode()
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w:gz", compresslevel=2, dereference=True) as tar:
        for name, path in sorted(files.items()):
            require(re.fullmatch(r"[a-zA-Z0-9_./-]+", name) and ".." not in name, "Bad bundle path")
            tar.add(path, arcname=name)
        info = tarfile.TarInfo("manifest")
        info.size = len(manifest)
        tar.addfile(info, io.BytesIO(manifest))
    return digest(manifest), data.getvalue()


async def deploy(host, key, blob):
    # The existing private worker installation provides the server runtime.
    root = host["workspace"]
    require(
        re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_/-]*", root)
        and "//" not in root
        and re.fullmatch(r"[a-f0-9]{64}", key),
        "Invalid worker workspace",
    )
    path = f"{root}/flow-{key[:20]}"
    command = f"""set -eu; umask 077; exec 8>{path}.lock; flock -w 40 8
if test -d {path}; then echo cached; else
    d=$(mktemp -d {path}.XXXXXXXX)
    echo upload
    (cd "$d"; tar --no-same-owner -mxzf -; ln -s ../runtime runtime; sha256sum --quiet -c manifest)
    mv -T "$d" {path}
fi
cd {path}
echo '{key}  manifest'|sha256sum --quiet -c -
sha256sum --quiet -c manifest"""
    p = await asyncio.create_subprocess_exec(*ssh(host), command, stdin=-1, stdout=-1, stderr=-1)
    try:
        # Negotiate under the deployment lock. A cached directory still has
        # to pass both checksum checks before any worker starts.
        async with asyncio.timeout(120):
            status = await p.stdout.readline()
            _, err = await p.communicate(blob if status == b"upload\n" else b"")
        if p.returncode == 255:
            raise ConnectionError(err[-240:])
        if p.returncode:
            raise RuntimeError(err[-240:])
        require(status in (b"cached\n", b"upload\n"), "Invalid worker handshake")
    finally:
        if p.returncode is None:
            p.kill()
            await p.wait()
    return path


async def _drain_process(p):
    # A cancelled job can leave a large reply in the pipe. A bare wait()
    # can deadlock when asyncio has paused the reader due to backpressure.
    while await p.stdout.read(65536):
        pass
    await p.wait()


class Slot:
    def __init__(self, store, host, base, deadline):
        self.store, self.host, self.base, self.deadline = store, host, base, deadline
        self.process = None
        self.keys = set()

    async def close(self):
        p, self.process = self.process, None
        self.keys.clear()
        if p is None:
            return
        p.stdin.close()
        try:
            try:
                await asyncio.wait_for(_drain_process(p), 2)
            except TimeoutError:
                with suppress(ProcessLookupError):
                    p.terminate()
                await asyncio.wait_for(_drain_process(p), 4)
        except (TimeoutError, asyncio.CancelledError) as exc:
            # Only this slot owns its process group, including local arena
            # descendants. Remote jobs also have a server-side lease.
            with suppress(ProcessLookupError):
                os.killpg(p.pid, signal.SIGKILL)
            await asyncio.wait_for(_drain_process(p), 2)
            if isinstance(exc, asyncio.CancelledError):
                raise

    async def connect(self):
        left = int(self.deadline - time.time())
        if left <= 4:
            raise TimeoutError("End of actor lease")
        remote = "address" in self.host
        cmd = [
            "timeout",
            "-k",
            "3",
            str(left - 2),
            "prlimit",
            "--as=1610612736",
            "--",
            "nice",
            "-n",
            "8",
            "python3",
            "-Bu",
            "-m",
            "tools.ai.raid_flow.actor",
            "." if remote else str(self.base),
            "loader" if self.host.get("loader") else "native",
        ]
        if self.host.get("reuse_arena") is True:
            cmd.append("--reuse-arena")
        if remote:
            # A dropped SSH session may leave a single arena finishing its
            # previous game. Never run its replacement on the same slot yet.
            slot = self.host.get("slot_index", "pilot")
            require(
                slot == "pilot" or (type(slot) is int and 0 <= slot < 23), "Invalid remote slot"
            )
            cmd[4:4] = ["flock", "-w", "20", f".actor-{slot}.lock"]
            cmd = ssh(self.host) + [f"cd {self.base} && exec " + shlex.join(cmd)]
        self.process = await asyncio.create_subprocess_exec(
            *cmd, cwd=REPO, stdin=-1, stdout=-1, limit=LIMIT, start_new_session=True
        )

    async def __call__(self, key, task, team):
        if self.process is None:
            await self.connect()
        seconds = min(840, int(self.deadline - time.time()) - 5)
        if seconds <= 1:
            raise TimeoutError("Job deadline")
        blobs = {k: self.store.get(k) for k in dict.fromkeys(team) if k not in self.keys}
        payload = request(key, task, team, blobs, seconds)
        p = self.process
        async with asyncio.timeout(seconds + 3):
            p.stdin.write(payload)
            await p.stdin.drain()
            line = await p.stdout.readline()
        if not line.endswith(b"\n"):
            raise ConnectionError("Actor closed stream mid-response")
        row = parse(line)
        require(row["key"] == key, "Stale reply")
        self.keys = set(team)
        if row.get("transient"):
            raise SimulationTimeout(row["error"])
        if "error" in row:
            raise RuntimeError(row["error"])
        return row


def checked_priority(value):
    require(type(value) is int and value >= 0, "Invalid branch priority")
    return value


class Pool:
    def __init__(self, store, signature, slots, *, split_forks=False, branch_priority=None):
        require(0 < len(slots) <= 23, "Invalid simulation worker count")
        self.store, self.signature, self.slots = store, signature, slots
        self.split_forks = split_forks
        self.branch_priority = {
            host: checked_priority(value) for host, value in (branch_priority or {}).items()
        }
        self.queues = {k: deque() for k in SCHEDULE}
        self.idle = {}
        self.warm = {}
        self.offers = {}
        self.root_seconds = {}
        self.pending = {}
        self.workers = []
        self.writes = asyncio.Semaphore(4)
        self.saving = 0
        self.save_seconds = 0.0
        self.pause_until = {}
        self.index = 0
        self.counts = Counter()
        self.seconds = Counter()
        self.active = Counter()
        self.started = {}
        self.modes = Counter()
        self.prior_replays = 0
        self.reused_replies = 0

    def telemetry(self):
        now = time.monotonic()
        oldest = {}
        for mode, at in self.started.values():
            oldest[mode] = max(oldest.get(mode, 0), round(now - at, 2))
        return dict(
            at=int(time.time()),
            slots=Counter(name for name, _ in self.slots),
            active=+self.active,
            oldest_seconds=oldest,
            waiting={k: len(q) for k, q in self.queues.items()},
            saving=self.saving,
            save_seconds=self.save_seconds,
            completed=+self.counts,
            modes=+self.modes,
            prior_replays=self.prior_replays,
            reused_replies=self.reused_replies,
            slot_seconds=+self.seconds,
        )

    async def monitor(self):
        import json

        while True:
            print(json.dumps(self.telemetry()), flush=True)
            await asyncio.sleep(60)

    def start(self):
        require(not self.workers, "Already running")
        self.workers = [asyncio.create_task(self.work(h, slot)) for h, slot in self.slots]

    async def close(self):
        for w in self.workers:
            w.cancel()
        await asyncio.gather(*self.workers, return_exceptions=True)
        for f in self.pending.values():
            f.cancel()
        self.pending.clear()
        self.workers.clear()
        self.idle.clear()
        self.warm.clear()
        self.offers.clear()
        self.root_seconds.clear()
        for queue in self.queues.values():
            queue.clear()

    def next(self):
        for _ in SCHEDULE:
            kind = SCHEDULE[self.index]
            self.index = (self.index + 1) % len(SCHEDULE)
            if self.queues[kind]:
                return self.queues[kind].popleft()
        return None

    def shared_steps(self, sid, task, team):
        prior = self.warm.get(sid)
        if prior is None or prior[:2] != (team, task["card"].get("family")):
            return 0
        shared = 0
        for a, b in zip(prior[2], task.get("steps", ()), strict=False):
            if a != b and (a, b) != ("plan_trace", "stock"):
                break
            shared += 1
        return shared

    def preferred_slot(self, available, task, team, *, prefer_fast=False, probe_count=None):
        def priority(sid):
            return self.branch_priority.get(self.idle[sid][0], 0)

        # Cost-ordered attacks and forward checks submit heavy games first.
        # Ordinary samples leave the fastest workers for search.
        if (
            prefer_fast
            and self.branch_priority
            and task["mode"] in ("match", "attack")
            and task["card"]["split"] == "train"
        ):
            return max(available, key=priority)
        if QUEUE[task["mode"]] == "sample" and self.branch_priority:
            return min(available, key=priority)
        if (
            self.branch_priority
            and task["mode"] in ("probe", "match")
            and task["card"]["split"] == "train"
        ):
            # Map the cost rank of this card's unassisted game to a speed
            # rank among idle workers. Never hold a slot or change the FIFO
            # order within a priority. Held-out games supply no timings.
            cost = self.root_seconds.get(task["card"].get("family"))
            if cost is not None:
                longer = sum(s > cost for s in self.root_seconds.values())
                # A six-card probe on an idle 21-slot pool only needs six
                # workers. Rank within that many of the fastest free slots.
                width = len(available)
                if task["mode"] == "probe" and probe_count:
                    width = min(width, probe_count)
                rank = longer * width // len(self.root_seconds)
                target = sorted(map(priority, available), reverse=True)[rank]
                return next(sid for sid in available if priority(sid) == target)
        if task["mode"] != "branch" or task.get("teacher") is not None:
            return next(iter(available))

        def affinity(sid):
            # The arena checks the complete request and ordered command
            # prefix before restoring any state. Ties keep idle order.
            return self.shared_steps(sid, task, team), priority(sid)

        return max(available, key=affinity)

    def dispatch(self, *, hint_key=None, prefer_fast=False, probe_count=None):
        # Keep the existing weighted queue order. Prefer the process that
        # finished this line, but never wait for a busy or disconnected one.
        now = time.monotonic()
        available = {
            sid: future
            for sid, (host, future) in self.idle.items()
            if not future.done() and self.pause_until.get(host, 0) <= now
        }
        while available and any(self.queues.values()):
            item = self.next()
            key, task, team, _ = item
            chosen = self.preferred_slot(
                available,
                task,
                team,
                prefer_fast=prefer_fast and key == hint_key,
                probe_count=probe_count if key == hint_key else None,
            )
            self.idle.pop(chosen)
            available.pop(chosen).set_result(item)

    async def run(self, task, team, *, prefer_fast=False, probe_count=None):
        return await self._run(task, team, prefer_fast, probe_count, self.split_forks)

    async def _run(self, task, team, prefer_fast, probe_count, split_forks):
        card = task["card"]
        require(
            card["split"] in ("train", "tune", "valid")
            and (card["split"] == "train" or task["mode"] == "match"),
            "Evaluation card outside match",
        )
        kind = QUEUE[task["mode"]]
        key = fingerprint([self.signature, task, team])
        # A writer may have linked a record but not yet synced its directory.
        # Coalesce waiters before consulting the on-disk cache.
        if key in self.pending:
            return await asyncio.shield(self.pending[key])
        record = self.store.find("jobs/" + key)
        if record:
            return self.store.json(record["result"])
        if split_forks and task["mode"] == "fork":
            from ..raid_continuations import PriorRoundingMismatch
            from .forks import parallel_fork

            async def branch(steps, teacher):
                return await self.run(
                    dict(mode="branch", card=card, steps=steps, teacher=teacher), team
                )

            try:
                return await parallel_fork(card["family"], branch)
            except PriorRoundingMismatch:
                # Discard the mixed-host fork. Repeat the entire search once
                # on one actor, with exact comparisons and the usual job key.
                self.prior_replays += 1
                return await self._run(task, team, prefer_fast, probe_count, False)
        future = asyncio.get_running_loop().create_future()
        self.pending[key] = future
        if self.offers and task["mode"] == "branch" and task.get("teacher") is None:
            # A resumed search still runs through the normal arena checks and
            # durable job journal. The prefix only influences placement.
            now = time.monotonic()
            eligible = (s for s, (h, _) in self.offers.items() if self.pause_until.get(h, 0) <= now)
            sid = max(eligible, key=lambda s: self.shared_steps(s, task, team), default=None)
            if sid is not None and self.shared_steps(sid, task, team):
                _, ready = self.offers.pop(sid)
                ready.set_result((key, task, team, 0))
                return await asyncio.shield(future)
        self.queues[kind].append((key, task, team, 0))
        # A hint only for currently idle actors, never part of a replay key.
        self.dispatch(hint_key=key, prefer_fast=prefer_fast, probe_count=probe_count)
        return await asyncio.shield(future)

    def _record(self, key, host, mode, row):
        ref = self.store.put_json(row["data"])
        self.store.record(
            "jobs/" + key,
            dict(host=host, mode=mode, seconds=row["seconds"], result=ref),
        )

    async def save(self, key, host, mode, row):
        # Keep the owning slot occupied until both durable writes finish.
        # Other actors can drain replies and take new work during fsync.
        began = time.monotonic()
        self.saving += 1
        try:
            async with self.writes:
                writer = asyncio.create_task(asyncio.to_thread(self._record, key, host, mode, row))
                try:
                    await asyncio.shield(writer)
                except asyncio.CancelledError:
                    # Do not let a thread publish after close() releases the run.
                    await asyncio.gather(writer, return_exceptions=True)
                    raise
        finally:
            self.saving -= 1
            self.save_seconds += time.monotonic() - began

    async def next_job(self, sid, host):
        ready = asyncio.get_running_loop().create_future()
        prior = self.warm.get(sid)
        if (
            self.split_forks
            and prior
            and prior[2]
            and prior[2][-1] == "plan_trace"
            and any(self.queues.values())
        ):
            # A root or intermediate node can immediately spawn a dependent
            # branch. Give the search coroutine a bounded chance to submit it
            # before an unrelated queued job evicts the arena's only snapshot.
            self.offers[sid] = (host, ready)
            try:
                await asyncio.wait((ready,), timeout=HANDOFF_SECONDS)
                if ready.done():
                    return ready.result()
            finally:
                self.offers.pop(sid, None)
        self.idle[sid] = (host, ready)
        self.dispatch()
        return await ready

    async def work(self, host, slot):
        sid = asyncio.current_task()
        try:
            while True:
                delay = self.pause_until.get(host, 0) - time.monotonic()
                if delay > 0:
                    await asyncio.sleep(delay)
                    continue
                key, task, team, retries = await self.next_job(sid, host)
                self.warm.pop(sid, None)
                try:
                    self.active[host] += 1
                    self.started[key] = (task["mode"], time.monotonic())
                    try:
                        row = await slot(key, task, team)
                    finally:
                        self.active[host] -= 1
                        del self.started[key]
                except (ConnectionError, TimeoutError) as exc:
                    # A slow game is not a broken host. Its actor has already
                    # reaped the arena and can serve another pending job.
                    healthy = isinstance(exc, SimulationTimeout)
                    if not healthy:
                        self.pause_until[host] = time.monotonic() + 10 * (1 + retries)
                    if retries < 3:
                        self.counts["retries"] += 1
                        self.queues[QUEUE[task["mode"]]].append((key, task, team, retries + 1))
                        self.dispatch()
                    else:
                        self.pending.pop(key).set_exception(exc)
                    if healthy:
                        await asyncio.sleep(0)
                    else:
                        await slot.close()
                    continue
                except Exception as exc:
                    self.pending.pop(key).set_exception(exc)
                    continue
                try:
                    await self.save(key, host, task["mode"], row)
                    self.counts[host] += 1
                    self.modes[task["mode"]] += 1
                    if (
                        self.branch_priority
                        and task["mode"] == "branch"
                        and task.get("teacher") is None
                        and not task.get("full_trace")
                        and task.get("steps")
                        and all(s == "plan_trace" for s in task["steps"])
                    ):
                        family = task["card"]["family"]
                        self.root_seconds.pop(family, None)
                        self.root_seconds[family] = row["seconds"]
                        if len(self.root_seconds) > 128:
                            self.root_seconds.pop(next(iter(self.root_seconds)))
                    if "reused_replies" in row:
                        self.reused_replies += row["reused_replies"]
                        if task["mode"] == "branch" and task.get("teacher") is None:
                            self.warm[sid] = (
                                team,
                                task["card"].get("family"),
                                task.get("steps", ()),
                            )
                    self.seconds[host] += row["seconds"]
                    self.pending.pop(key).set_result(row["data"])
                except Exception as exc:
                    self.pending.pop(key).set_exception(exc)
        finally:
            self.idle.pop(sid, None)
            self.warm.pop(sid, None)
            await slot.close()
