"""Immutable objects and write-once decisions. A checkpoint is a single commit record."""

import gzip
import hashlib
import json
import os
import tempfile
from pathlib import Path

FILES = ("player.actor.json", "player.actor.leaf", "policy.json", "value.json", "plan.json")


PAIR_FILES = (*FILES, *("other." + f for f in FILES[2:]))


def require(ok, message):
    if not ok:
        raise ValueError(message)


def encode(value):
    return json.dumps(value, sort_keys=True, allow_nan=False, separators=(",", ":")).encode()


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def fingerprint(value):
    return digest(encode(value))


def write_once(path, raw):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as fp:
        tmp = Path(fp.name)
        try:
            fp.write(raw)
            fp.flush()
            os.fsync(fp.fileno())
            try:
                os.link(tmp, path)
            except FileExistsError:
                require(path.read_bytes() == raw, f"Conflicting record {path}")
            else:
                directory = os.open(path.parent, os.O_DIRECTORY | os.O_RDONLY)
                try:
                    os.fsync(directory)
                finally:
                    os.close(directory)
        finally:
            tmp.unlink(missing_ok=True)


class Store:
    def __init__(self, path):
        self.path = Path(path).resolve()

    def put(self, raw):
        key = digest(raw)
        location = self.object_path(key)
        if not location.exists():
            write_once(location, raw)
        return key

    def object_path(self, key):
        require(
            isinstance(key, str) and len(key) == 64 and all(c in "0123456789abcdef" for c in key),
            "Bad object ID",
        )
        return self.path / "objects" / key[:2] / key

    def get(self, key):
        raw = self.object_path(key).read_bytes()
        require(digest(raw) == key, f"Changed checkpoint object {key}")
        return raw

    def put_json(self, value):
        return self.put(gzip.compress(encode(value), compresslevel=2, mtime=0))

    def json(self, key):
        return json.loads(gzip.decompress(self.get(key)))

    def record(self, name, value):
        write_once(
            self.path / (name + ".json"),
            encode(dict(value=value, checksum=fingerprint(value))) + b"\n",
        )
        return value

    def find(self, name):
        path = self.path / (name + ".json")
        if not path.exists():
            return None
        row = json.loads(path.read_bytes())
        require(fingerprint(row["value"]) == row["checksum"], f"Changed record {name}")
        return row["value"]

    def team(self, directory):
        return [self.put((directory / k).read_bytes()) for k in FILES]

    def export(self, team, name):
        for key, file in zip(team, FILES, strict=True):
            write_once(self.path / name / file, self.get(key))
        self.record(name + "/weights", team)
