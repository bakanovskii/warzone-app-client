"""Offline prototype for one completed raid per file. No database or network access.

Pack a UTF-8 JSON object containing replay_status, format_version, rules_version,
scene_seed, mission, deployment and ordered steps. Anonymous training exports
with format "warzone-anonymized-raid-v1" are also accepted for measurements.
Unpacking preserves the original bytes, including whitespace and unknown fields.

WZRP v1 contains the uncompressed length (u32 big endian), SHA-256 of the
compressed stream and a single zlib stream. This detects accidental damage.
The source must be trusted. The archive is neither signed nor anonymized.
"""

import argparse
import hashlib
import json
import os
import struct
import zlib
from pathlib import Path

HEADER = struct.Struct(">4sBI32s")
MAX_JSON = 16 * 1024 * 1024
MAX_ARCHIVE = MAX_JSON + 64 * 1024


def _invalid_number(_):
    raise ValueError("Invalid JSON number")


def validate(raw: bytes) -> None:
    if not 0 < len(raw) <= MAX_JSON:
        raise ValueError("Replay size outside prototype limits")
    data = json.loads(raw.decode("utf-8"), parse_constant=_invalid_number)
    if not isinstance(data, dict) or not isinstance(data.get("mission"), dict):
        raise ValueError("Missing mission")
    steps = data.get("steps")
    if not isinstance(steps, list) or not steps:
        raise ValueError("Missing steps")
    if data.get("format") == "warzone-anonymized-raid-v1":
        if not (
            isinstance(data.get("attacker_won"), bool)
            and isinstance(data.get("position"), dict)
            and all(isinstance(s, list) and len(s) == 2 for s in steps)
        ):
            raise ValueError("Incomplete anonymous export")
        return
    if not (
        data.get("replay_status") == "complete"
        and type(data.get("format_version")) is int
        and data["format_version"] == 1
        and isinstance(data.get("deployment"), dict)
        and all(isinstance(data.get(k), str) and data[k] for k in ("rules_version", "scene_seed"))
    ):
        raise ValueError("Expected a complete format 1 raid")
    revision = -1
    for step in steps:
        if not (
            isinstance(step, dict)
            and type(step.get("revision")) is int
            and step["revision"] > revision
            and isinstance(step.get("rules_version"), str)
            and step["rules_version"]
            and isinstance(step.get("events"), list)
            and "command" in step
            and "battle_delta" in step
        ):
            raise ValueError("Incomplete or unordered replay steps")
        revision = step["revision"]


def pack(raw: bytes) -> bytes:
    validate(raw)
    body = zlib.compress(raw, 6)
    return HEADER.pack(b"WZRP", 1, len(raw), hashlib.sha256(body).digest()) + body


def unpack(blob: bytes) -> bytes:
    if not HEADER.size < len(blob) <= MAX_ARCHIVE:
        raise ValueError("Invalid archive length")
    magic, version, size, digest = HEADER.unpack_from(blob)
    if magic != b"WZRP" or version != 1 or not 0 < size <= MAX_JSON:
        raise ValueError("Invalid or unsupported archive header")
    body = blob[HEADER.size :]
    if hashlib.sha256(body).digest() != digest:
        raise ValueError("Damaged archive")
    stream = zlib.decompressobj()
    try:
        raw = stream.decompress(body, size + 1)
    except zlib.error as exc:
        raise ValueError("Invalid compressed stream") from exc
    if len(raw) != size or not stream.eof or stream.unused_data:
        raise ValueError("Incomplete, oversized or trailing compressed stream")
    validate(raw)
    return raw


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("pack", "unpack"))
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    try:
        with args.source.open("rb") as source:
            data = source.read(MAX_ARCHIVE + 1)
        if args.operation == "pack":
            result = pack(data)
            if unpack(result) != data:
                raise ValueError("Replay verification failed")
        else:
            result = unpack(data)
        with open(args.destination, "xb", opener=lambda p, f: os.open(p, f, 0o600)) as out:
            out.write(result)
    except (OSError, ValueError, RecursionError) as exc:
        parser.exit(1, f"Replay archive failed: {exc}\n")


if __name__ == "__main__":
    main()
