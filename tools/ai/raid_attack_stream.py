"""Train the v5 attack policy from a compact dense replay stream, one batch at a time."""

import argparse
import hashlib
import json
import os
import random
import resource
import shutil
import struct
import sys
import tempfile
import time
import zlib
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_dense as dense
    from . import raid_attack_human as human
    from . import train_raid_attack_human as base
else:
    import raid_attack_dense as dense
    import raid_attack_human as human
    import train_raid_attack_human as base

# Only this fixed-size index, family metadata and the sampling plan scale with
# the number of examples. Random reads never map the entire feature store.
_INDEX = struct.Struct("<QIqi???4I3I")
_DTYPE = np.dtype(
    [
        ("offset", "<u8"),
        ("size", "<u4"),
        ("raid", "<i8"),
        ("step", "<i4"),
        ("economic", "?"),
        ("old", "?"),
        ("bot", "?"),
        ("shape", "<u4", 4),
        ("label", "<u4", 3),
    ]
)
_TRAILER = struct.Struct("<QQ32s")
_MAX_RECORD = 16 << 20


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def _identity(decisions, split):
    return dict(
        schema=human.SCHEMA,
        dense=digest(decisions),
        split=digest(split),
        numpy=np.__version__,
        byteorder=sys.byteorder,
        source={
            p.name: digest(p)
            for p in map(
                Path,
                (__file__, dense.__file__, human.__file__, human.spatial.__file__, base.__file__),
            )
        },
    )


def _layout(h, w, n, m):
    yield "grid", np.uint8, (h, w)
    yield "g", np.float32, (9,)
    yield "units", np.float32, (n, 17)
    yield "xy", np.float32, (n, 2)
    yield "live", bool, (n,)
    yield "extra", np.float32, (n, human.EXTRA)
    yield "command", np.int16, (m, 5)
    yield "geometry", np.float32, (m, 6)


def _pack(x, shape):
    parts = []
    for k, dtype, dims in _layout(*shape):
        if x[k].dtype != dtype or x[k].shape != dims:
            raise ValueError(f"Unexpected v5 feature {k}")
        parts.append(x[k].tobytes())
    raw = b"".join(parts)
    if len(raw) >= _MAX_RECORD:
        raise ValueError("Oversized training example")
    return zlib.compress(raw, 1)


def _unpack(data, shape):
    codec = zlib.decompressobj()
    raw = codec.decompress(data, _MAX_RECORD)
    if not codec.eof or codec.unused_data or len(raw) >= _MAX_RECORD:
        raise ValueError("Corrupt training example")
    result = {}
    offset = 0
    for k, dtype, dims in _layout(*map(int, shape)):
        result[k] = np.ndarray(dims, dtype=dtype, buffer=raw, offset=offset)
        offset += result[k].nbytes
    if offset != len(raw):
        raise ValueError("Corrupt training layout")
    return result


def _write(file, decisions, groups, identity):
    # Keep one encoded position at a time. The two index streams preserve
    # original order independently, even for interleaved raids.
    roles = {}
    with (
        tempfile.TemporaryFile(dir=file.parent) as fit,
        tempfile.TemporaryFile(dir=file.parent) as test,
        file.open("w+b") as output,
    ):
        for x, y, m in dense.samples(decisions, groups):
            role, family = m["split"], m["family"]
            if roles.setdefault(family, role) != role:
                raise ValueError("Overlapping human family")
            shape = (*x["grid"].shape, len(x["units"]), len(x["command"]))
            data = _pack(x, shape)
            index = fit if role == "fit" else test
            index.write(
                _INDEX.pack(
                    output.tell(),
                    len(data),
                    m["raid"],
                    m["step"],
                    m["economic"],
                    m["old"],
                    m["bot"],
                    *shape,
                    *y,
                )
            )
            output.write(data)
        sizes = fit.tell(), test.tell()
        if not all(sizes):
            raise ValueError("Both human training and validation examples are required")
        for index in (fit, test):
            index.seek(0)
            shutil.copyfileobj(index, output)
        output.write(_TRAILER.pack(*sizes, identity))
        output.seek(0)
        checksum = hashlib.file_digest(output, "sha256").digest()
        output.seek(0, os.SEEK_END)
        output.write(checksum)
        output.flush()
        os.fsync(output.fileno())


class Index:
    """Expose lengths and labels for the standard v5 sampler, never the full boards."""

    def __init__(self, path, rows, groups):
        self.path, self.rows, self.groups = path, rows, groups
        self._stamp = self._identity(path.stat())

    @staticmethod
    def _identity(stat):
        return (stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns)

    def __len__(self):
        return len(self.rows)

    def __getitem__(self, i):
        row = self.rows[i]
        n, m = row["shape"][2:]
        raid = int(row["raid"])
        meta = dict(
            self.groups[str(raid)],
            raid=raid,
            step=int(row["step"]),
            economic=bool(row["economic"]),
            old=bool(row["old"]),
            bot=bool(row["bot"]),
        )
        return dict(units=range(n), command=range(m)), tuple(map(int, row["label"])), meta

    def read(self, ids):
        batch = []
        with self.path.open("rb", buffering=0) as f:
            if self._identity(os.fstat(f.fileno())) != self._stamp:
                raise ValueError("Cache changed during training")
            for i in ids:
                row = self.rows[i]
                f.seek(int(row["offset"]))
                x = _unpack(f.read(int(row["size"])), row["shape"])
                _, label, meta = self[i]
                batch.append((x, label, meta))
        return batch


def _read(cache, groups, identity):
    checksum = hashlib.sha256()
    with cache.open("rb") as f:
        size = os.fstat(f.fileno()).st_size
        left = size - 32
        if left <= _TRAILER.size:
            raise ValueError("Incomplete v5 cache")
        while left:
            data = f.read(min(left, 1 << 20))
            if not data:
                raise ValueError("Truncated v5 cache")
            checksum.update(data)
            left -= len(data)
        if f.read(32) != checksum.digest():
            raise ValueError("Corrupt v5 cache")
        f.seek(-32 - _TRAILER.size, os.SEEK_END)
        train_bytes, test_bytes, stored = _TRAILER.unpack(f.read(_TRAILER.size))
        if stored != identity:
            raise ValueError("Stale v5 cache, use a fresh path")
        start = size - 32 - _TRAILER.size - train_bytes - test_bytes
        if (
            start <= 0
            or not train_bytes
            or not test_bytes
            or (train_bytes % _DTYPE.itemsize or test_bytes % _DTYPE.itemsize)
        ):
            raise ValueError("Invalid v5 cache index")
        f.seek(start)
        return tuple(
            Index(cache, np.fromfile(f, _DTYPE, n // _DTYPE.itemsize), groups)
            for n in (train_bytes, test_bytes)
        )


def dataset(decisions, split, cache):
    """Build once with atomic publication. Reject stale or corrupt existing files."""
    start = time.monotonic()
    sources = _identity(decisions, split)
    identity = hashlib.sha256(json.dumps(sources, sort_keys=True).encode()).digest()
    groups = json.loads(split.read_bytes())
    reused = cache.exists()
    if not reused:
        cache.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=cache.parent) as tmp:
            path = Path(tmp) / "data"
            _write(path, decisions, groups, identity)
            if _identity(decisions, split) != sources:
                raise ValueError("Inputs changed during caching")
            os.link(path, cache)
    fit, test = _read(cache, groups, identity)
    info = dict(
        sources=sources,
        reused=reused,
        bytes=cache.stat().st_size,
        index_bytes=fit.rows.nbytes + test.rows.nbytes,
        seconds=time.monotonic() - start,
        rss_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
    )
    return fit, test, info


def evaluate(model, test, size, device):
    # Reuse the production metric implementation and its fractional tie credit.
    # Within each already sorted batch, base.evaluate's stable sort is a no-op.
    values = np.empty((len(test), 9), dtype=np.float32)
    for ids in base.batches(test, size):
        values[ids] = base.evaluate(model, test.read(ids), size, device)
    return values


def verify(output, test, device):
    """Reload the final policy and reproduce the per-decision validation artifact."""
    info = json.loads((output / "metrics.json").read_bytes())
    last = info["runs"][-1]
    path = output / f"human-{last['epoch']}.pt"
    if digest(path) != last["sha256"]:
        raise ValueError("Wrong saved attack policy")
    model = human.load(path, device)
    stats = evaluate(model, test, info["size"], device)
    with np.load(output / "validation.npz", allow_pickle=False) as report:
        np.testing.assert_array_equal(report["keys"], _keys(test))
        np.testing.assert_array_equal(report["labels"], test.rows["label"])
        np.testing.assert_array_equal(report["stats"], stats)
    if base.summary(test, stats) != last["test"]:
        raise ValueError("Different restored validation metrics")


def _keys(rows):
    return np.column_stack((rows.rows["raid"], rows.rows["step"]))


def train(fit, test, parent, output, device, *, seed=241245, epochs=1, size=48, cache_info=None):
    """Use the same v5 objective, update order and optimizer as train_raid_attack_human."""
    if epochs < 1 or size < 1:
        raise ValueError("Positive batch size and epoch count are required")
    start = time.monotonic()
    weights = base.weights(fit)
    torch.manual_seed(seed)
    rng = random.Random(seed)
    model = human.HumanAttack()
    model.initialize(human.spatial.load(parent))
    before = {k: v.clone() for k, v in model.named_parameters()}
    model.to(device)
    backbone, heads = [], []
    for k, v in model.named_parameters():
        (heads if k.startswith(("mode.", "choose.", "cell.")) else backbone).append(v)
    optimizer = torch.optim.AdamW(
        [dict(params=backbone, lr=0.00035), dict(params=heads, lr=0.0015)], weight_decay=0.01
    )
    output.mkdir(parents=True, exist_ok=False)
    info = dict(
        schema=human.SCHEMA,
        parent=digest(parent),
        seed=seed,
        size=size,
        device=str(device),
        fit=len(fit),
        test=len(test),
        cache=cache_info,
        deterministic=torch.are_deterministic_algorithms_enabled(),
        runs=[],
    )
    for epoch in range(1, epochs + 1):
        model.train()
        train_loss = torch.zeros((), device=device)
        began = time.monotonic()
        for ids in base.batches(fit, size, rng):
            x, y = base.collate(fit.read(ids), range(len(ids)), device)
            optimizer.zero_grad(set_to_none=True)
            loss = human.per_example(model(x), y)
            objective = loss * torch.as_tensor(weights[ids], device=device)
            objective.mean().backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1, error_if_nonfinite=True)
            optimizer.step()
            train_loss += objective.detach().sum()
        avg = float(train_loss) / len(fit)
        elapsed = time.monotonic() - began
        stats = evaluate(model, test, size, device)
        report = dict(epoch=epoch, train_s=elapsed, train_loss=avg, test=base.summary(test, stats))
        path = output / f"human-{epoch}.pt"
        torch.save(
            dict(schema=human.SCHEMA, parent=info["parent"], epoch=epoch, model=model.state_dict()),
            path,
        )
        report["sha256"] = digest(path)
        info["runs"].append(report)
        print(json.dumps(report, allow_nan=False), flush=True)
    info["change"] = {
        k: float((v.detach().cpu() - before[k]).norm()) for k, v in model.named_parameters()
    }
    info["peak_mib"] = (
        torch.cuda.max_memory_allocated() // 2**20 if str(device).startswith("cuda") else None
    )
    np.savez(
        output / "validation.npz",
        keys=_keys(test),
        stats=stats,
        labels=test.rows["label"].astype(np.int64),
    )
    info["elapsed_s"] = time.monotonic() - start
    info["rss_kib"] = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    (output / "metrics.json").write_text(json.dumps(info, indent=2, allow_nan=False) + "\n")
    return info


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("decisions", type=Path, help="Sequential dense JSONL.gz")
    parser.add_argument("split", type=Path, help="Map family split JSON")
    parser.add_argument("parent", type=Path, help="Spatial volley checkpoint")
    parser.add_argument("output", type=Path, help="New directory for v5 artifacts")
    parser.add_argument("--cache", type=Path, required=True, help="Reusable numeric feature file")
    parser.add_argument("--device", default="cpu")
    parser.add_argument(
        "--deterministic",
        action="store_true",
        help="Require deterministic kernels (CUDA needs CUBLAS_WORKSPACE_CONFIG=:4096:8)",
    )
    parser.add_argument("--epochs", type=int, default=1)
    parser.add_argument("--size", type=int, default=48)
    parser.add_argument("--seed", type=int, default=241245)
    parser.add_argument(
        "--verify", action="store_true", help="Recompute validation after reloading the saved model"
    )
    args = parser.parse_args()
    if args.size < 1 or args.epochs < 1 or args.output.exists():
        parser.error("Choose positive size and epochs and a new output directory")
    if args.deterministic:
        torch.use_deterministic_algorithms(True)
    if args.device.startswith("cuda"):
        index = torch.device(args.device).index
        torch.cuda.set_per_process_memory_fraction(0.47, device=index)
    fit, test, cache = dataset(args.decisions, args.split, args.cache)
    print(json.dumps(cache), flush=True)
    info = train(
        fit,
        test,
        args.parent,
        args.output,
        args.device,
        epochs=args.epochs,
        size=args.size,
        seed=args.seed,
        cache_info=cache,
    )
    print(
        "fit",
        len(fit),
        "test",
        len(test),
        "elapsed_s",
        info["elapsed_s"],
        "peak_mib",
        info["peak_mib"],
        "rss_kib",
        info["rss_kib"],
        flush=True,
    )
    if args.verify:
        began = time.monotonic()
        verify(args.output, test, args.device)
        print("verified", time.monotonic() - began, flush=True)


if __name__ == "__main__":
    main()
