"""One persistent simulation slot. No PyTorch or local user configuration here."""

import base64
import json
import os
import selectors
import subprocess
import sys
import tempfile
import time
import zlib
from contextlib import ExitStack
from functools import lru_cache
from pathlib import Path

from .store import FILES, PAIR_FILES, digest, encode, require

MAX_REPLY = 64 << 20


def _pack(raw):
    return base64.b64encode(zlib.compress(raw, level=1))


def wire(value):
    return _pack(encode(value)) + b"\n"


def _unpack(part, limit):
    require(limit > 0, "Oversized job")
    payload = zlib.decompressobj()
    raw = payload.decompress(base64.b64decode(part, validate=True), limit)
    require(
        payload.eof and not payload.unused_data and not payload.unconsumed_tail,
        "Truncated or oversized job",
    )
    return raw


def parse(line):
    return json.loads(_unpack(line.strip(), MAX_REPLY))


# The controller shares these immutable compressed bytes across its slots.
# Bound both the number and size of retained inputs. Store.get still verifies
# the source object on every send, and the actor checks each decoded digest.
_packed_model = lru_cache(maxsize=32)(_pack)


def request(key, task, weights, blobs, timeout):
    if not blobs:
        return wire(dict(key=key, task=task, weights=weights, blobs={}, timeout=timeout))
    header = dict(key=key, task=task, weights=weights, blobs=list(blobs), timeout=timeout)
    parts = [_pack(encode(header))]
    for raw in blobs.values():
        parts.append(_packed_model(raw) if len(raw) <= 512 << 10 else _pack(raw))
    # A dot cannot occur in standard base64. Keep one line per job.
    return b".".join(parts) + b"\n"


def read_request(line):
    header, *parts = line.strip().split(b".", len(PAIR_FILES) + 1)
    raw = _unpack(header, MAX_REPLY)
    job = json.loads(raw)
    keys = job["blobs"]
    if not parts and isinstance(keys, dict):
        return job
    require(
        isinstance(keys, list)
        and 0 < len(parts) == len(keys) <= len(PAIR_FILES)
        and all(isinstance(k, str) and k in job["weights"] for k in keys)
        and len(set(keys)) == len(keys),
        "Invalid model frames",
    )
    remaining = MAX_REPLY - len(raw)
    job["blobs"] = {}
    for key, part in zip(keys, parts, strict=True):
        blob = _unpack(part, remaining)
        remaining -= len(blob)
        job["blobs"][key] = blob.decode()
    return job


def receive(request, cache):
    # The controller sends only weights missing from this slot's last team.
    team = request["weights"]
    task = request.get("task", {})
    files = PAIR_FILES if task.get("mode") == "match" and task.get("pair") else FILES
    require(len(team) == len(files), "Incomplete team")
    for key, text in request["blobs"].items():
        require(key in team and digest(text.encode()) == key, "Changed model")
        cache[key] = text
    for key in list(cache):
        if key not in team:
            del cache[key]
    require(set(cache) == set(team), "Missing model")
    return files


class ArenaSession:
    """One sequential JSONL arena for one immutable, ordered team."""

    def __init__(self):
        self.process = None

    def close(self):
        child, self.process = self.process, None
        if child is not None:
            with child:
                child.kill()

    def query(self, cmd, *, cwd, env, payload, timeout):
        deadline = time.monotonic() + timeout
        # A probe can change the ply limit even when every checkpoint matches.
        if self.process is not None and (
            self.process.args != cmd or self.process.poll() is not None
        ):
            self.close()
        try:
            if self.process is None:
                self.process = subprocess.Popen(
                    cmd, cwd=cwd, env=env, stdin=-1, stdout=-1, stderr=-1, bufsize=0
                )
                os.set_blocking(self.process.stdin.fileno(), False)
            return self._exchange(payload, deadline)
        except BaseException:
            # Never let a late or incomplete response become the next job's result.
            self.close()
            raise

    def _exchange(self, payload, deadline):
        child = self.process
        pending = memoryview(payload)
        reply = bytearray()
        errors = b""
        # Bound both directions. A child may stop reading a large input, or
        # block on stderr while the caller waits for the response newline.
        with selectors.DefaultSelector() as streams:
            streams.register(child.stdin, selectors.EVENT_WRITE)
            streams.register(child.stderr, selectors.EVENT_READ)
            streams.register(child.stdout, selectors.EVENT_READ)
            while True:
                left = deadline - time.monotonic()
                if left <= 0:
                    raise TimeoutError("Native task deadline")
                for event, _ in streams.select(left):
                    if event.fileobj is child.stdin:
                        pending = pending[os.write(event.fd, pending) :]
                        if not pending:
                            streams.unregister(child.stdin)
                        continue
                    chunk = os.read(event.fd, 65536)
                    if event.fileobj is child.stderr:
                        if not chunk:
                            streams.unregister(child.stderr)
                        errors = (errors + chunk)[-600:]
                        continue
                    if not chunk:
                        raise RuntimeError(errors.decode(errors="replace") or "Arena closed stdout")
                    require(len(reply) + len(chunk) <= MAX_REPLY, "Oversized arena reply")
                    reply.extend(chunk)
                    if b"\n" in chunk:
                        require(
                            not pending and chunk.find(b"\n") == len(chunk) - 1,
                            "Extra arena output",
                        )
                        return reply


def serve(root, loader, *, reuse_arena=False):
    from .native import run

    arena = [str(root / "action-arena")]
    if loader:
        rt = root / "runtime"
        arena = [str(rt / "ld-linux-x86-64.so.2"), "--library-path", str(rt), *arena]
    cache = {}
    team = None
    with ExitStack() as current:
        for line in sys.stdin.buffer:
            job = read_request(line)
            start = time.monotonic()
            try:
                files = receive(job, cache)
                if team != job["weights"]:
                    current.close()
                    folder = Path(
                        current.enter_context(tempfile.TemporaryDirectory(prefix="raid-slot-"))
                    )
                    team = job["weights"]
                    for key, name in zip(team, files, strict=True):
                        (folder / name).write_bytes(cache[key].encode())
                    session = ArenaSession() if reuse_arena else None
                    if session is not None:
                        current.callback(session.close)
                if session is not None:
                    session.reused_replies = 0
                data = run(
                    job["task"],
                    folder,
                    arena,
                    root / "pack",
                    root / "models",
                    timeout=job["timeout"],
                    session=session,
                )
                reply = dict(data=data, seconds=time.monotonic() - start)
                if session is not None:
                    reply["reused_replies"] = session.reused_replies
            except (TimeoutError, subprocess.TimeoutExpired):
                reply = dict(error="Native timeout", transient=True)
            except Exception as exc:
                reply = dict(error=f"{type(exc).__name__} {str(exc)[:350]}")
            if not reuse_arena or "error" in reply:
                current.close()
                team = None
            sys.stdout.buffer.write(wire(dict(reply, key=job["key"])))
            sys.stdout.buffer.flush()


if __name__ == "__main__":
    os.umask(0o077)
    serve(
        Path(sys.argv[1]).resolve(),
        sys.argv[2] == "loader",
        reuse_arena="--reuse-arena" in sys.argv[3:],
    )
