"""Local binary cache of the validated motion training set.

A single atomic file stores aligned, typed arrays followed by a JSON index,
its byte length and a SHA-256 over everything preceding the digest. The
decoder constructs only fixed numerical dtypes. Writable views are private.
"""

import fcntl
import hashlib
import json
import mmap
import os
import struct
import sys
import tempfile
from pathlib import Path

import numpy as np

if __package__:
    from . import train_raid_attack_motion as training
else:
    import train_raid_attack_motion as training


_VERSION = 1
_LIMIT = 3_000_000_000
_INDEX_LIMIT = 16 << 20
_TRAILER = struct.Struct("<Q32s")


def _digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def _sources(boards, labels, games):
    code = [Path(m.__file__) for m in (training, training.base, training.net, training.net.motion)]
    return dict(
        version=_VERSION,
        byteorder=sys.byteorder,
        numpy=np.__version__,
        source={p.name: _digest(p) for p in code},
        boards=_digest(boards),
        labels=_digest(labels),
        games={p.name: _digest(p) for p in sorted(games.glob("*.json.gz"))},
    )


def _layout(h, w, units, actions, fire, chosen):
    if (
        any(type(n) is not int or n < 0 for n in (h, w, units, actions))
        or not 0 < h <= 512
        or not 0 < w <= 512
        or type(fire) is not bool
        or (chosen is not None and (type(chosen) is not int or not 0 <= chosen < actions))
    ):
        raise ValueError("Invalid cached attack dimensions or choice")
    yield "raster", np.uint8, (training.net.CHANNELS, h, w)
    yield "g", np.float32, (9,)
    yield "units", np.float32, (units, 17)
    yield "xy", np.float32, (units, 2)
    yield "live", bool, (units,)
    yield "command", np.int64, (actions, 5)
    yield "geometry", np.float32, (actions, 6)
    yield "legal", bool, (actions,)
    yield "tactical", np.float32, (actions, training.net.motion.FEATURES)
    if fire:
        yield "fire_label", np.float32, (actions,)
        yield "can_fire", bool, (actions,)
    yield "p", np.float32, (actions,)
    yield "y", np.float32, (4,)


def _write(f, sources, dataset, available):
    train, test, counts = dataset
    sha = hashlib.sha256()

    def append(block):
        if f.tell() + len(block) + 32 >= available:
            raise ValueError("Attack cache exceeds disk budget")
        sha.update(block)
        f.write(block)

    def store(rows):
        index = []
        for x, p, y in rows:
            spec = (*x["raster"].shape[1:], len(x["units"]), len(p), "fire_label" in x, x["chosen"])
            arrays = {k: v for k, v in x.items() if k != "chosen"}
            arrays.update(p=p, y=y)
            layout = list(_layout(*spec))
            if list(arrays) != [k for k, _, _ in layout]:
                raise ValueError("Unexpected attack training features")
            for name, dtype, shape in layout:
                a = arrays[name]
                if a.shape != shape or a.dtype != dtype:
                    raise ValueError(f"Unexpected attack array {name}")
                append(bytes(-f.tell() % 8))
                append(memoryview(np.ascontiguousarray(a)).cast("B") if a.size else b"")
            index.append(spec)
        return index

    header = dict(
        sources=sources,
        counts=counts,
        train=store(train),
        test={k: store(v) for k, v in test.items()},
    )
    raw = json.dumps(header, separators=(",", ":"), allow_nan=False).encode()
    if len(raw) > _INDEX_LIMIT:
        raise ValueError("Oversized attack cache index")
    append(raw)
    append(struct.pack("<Q", len(raw)))
    f.write(sha.digest())


def _load(path, sources):
    with path.open("rb") as f:
        size = os.fstat(f.fileno()).st_size
        if not _TRAILER.size < size < _LIMIT:
            raise ValueError("Incomplete or oversized attack cache")
        data = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_COPY)
    length, expected = _TRAILER.unpack_from(data, size - _TRAILER.size)
    end = size - _TRAILER.size - length
    if (
        not 0 < length <= _INDEX_LIMIT
        or end < 0
        or hashlib.sha256(memoryview(data)[:-32]).digest() != expected
    ):
        raise ValueError("Damaged attack cache")
    info = json.loads(data[end : end + length])
    if info["sources"] != sources:
        return None

    offset = 0

    def load(index):
        nonlocal offset
        rows = []
        for spec in index:
            x = {}
            for name, dtype, shape in _layout(*spec):
                offset = (offset + 7) // 8 * 8
                a = np.ndarray(shape, dtype, buffer=data, offset=offset)
                offset += a.nbytes
                if offset > end:
                    raise ValueError("Truncated attack array")
                x[name] = a
            x["chosen"] = spec[-1]
            p, y = x.pop("p"), x.pop("y")
            rows.append((x, p, y))
        return rows

    train = load(info["train"])
    test = {k: load(v) for k, v in info["test"].items()}
    if offset != end or not train or set(test) != {"opening", "midgame"} or not all(test.values()):
        raise ValueError("Incomplete attack cache")
    return train, test, info["counts"]


def cached_dataset(boards, labels, games, cache: Path):
    """Return training.dataset's rows, reusing a checked file inside cache.

    A source change causes a rebuild. A corrupt published cache raises
    ValueError. Staging files never participate in reads.
    """
    boards, labels, games, cache = map(Path, (boards, labels, games, cache))
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = cache / "dataset.bin"
    directory = os.open(cache, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(directory, fcntl.LOCK_EX)
        sources = _sources(boards, labels, games)
        # Reserve space for any interrupted publication while keeping old views valid.
        available = _LIMIT - sum(p.stat().st_size for p in cache.glob(".dataset-*.tmp"))
        if path.exists():
            result = _load(path, sources)
            if result is not None:
                return result
            available -= path.stat().st_size
        data = training.dataset(boards, labels, games)
        with tempfile.NamedTemporaryFile(
            dir=cache, prefix=".dataset-", suffix=".tmp", delete=False
        ) as f:
            tmp = Path(f.name)
            try:
                _write(f, sources, data, available)
                f.flush()
                os.fsync(f.fileno())
                if _sources(boards, labels, games) != sources:
                    raise ValueError("Attack inputs changed during caching")
                os.replace(tmp, path)
                os.fsync(directory)
            finally:
                tmp.unlink(missing_ok=True)
        return data
    finally:
        os.close(directory)
