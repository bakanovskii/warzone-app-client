"""Offline tests for replay_archive.py."""

import hashlib
import json
import unittest
import zlib

import replay_archive as archive


def example():
    return {
        "replay_status": "complete",
        "format_version": 1,
        "rules_version": "a" * 64,
        "scene_seed": "test",
        "mission": {"title": "Учебный бой"},
        "deployment": {"units": [], "attacker_models": {}},
        "steps": [
            {
                "revision": 90,
                "rules_version": "a" * 64,
                "command": "Start",
                "events": [],
                "battle_delta": None,
            },
            {
                "revision": 93,
                "rules_version": "b" * 64,
                "command": "Retreat",
                "events": [{"Death": {"uid": "unit-1"}}],
                "battle_delta": {"set": {"result": "lose"}},
            },
        ],
        "extra": {"future": True},
    }


class ReplayArchiveTests(unittest.TestCase):
    def test_exact_bytes_and_distinct_step_versions(self):
        raw = json.dumps(example(), ensure_ascii=False, indent=2).encode() + b"\n"
        self.assertEqual(archive.unpack(archive.pack(raw)), raw)

    def test_anonymous_export(self):
        raw = (
            b'{"format":"warzone-anonymized-raid-v1","attacker_won":false,'
            b'"mission":{},"position":{},"steps":[["Retreat",null]]}'
        )
        self.assertEqual(archive.unpack(archive.pack(raw)), raw)

    def test_no_active_unsupported_or_reordered_raids(self):
        for update in [
            {"replay_status": "in_progress"},
            {"format_version": 2},
            {"steps": []},
            {"steps": example()["steps"][::-1]},
            {"steps": example()["steps"] * 2},
            {"steps": [{"revision": 123}]},
        ]:
            with self.assertRaises(ValueError):
                archive.pack(json.dumps(example() | update).encode())

    def test_corruption(self):
        blob = archive.pack(json.dumps(example()).encode())
        for i in [0, 4, 8, 14, archive.HEADER.size, len(blob) - 1]:
            damaged = bytearray(blob)
            damaged[i] ^= 1
            with self.assertRaises(ValueError):
                archive.unpack(bytes(damaged))
        for bad in (b"", blob[:10], blob[:-1], blob + b"junk"):
            with self.assertRaises(ValueError):
                archive.unpack(bad)

    def test_strict_stream_boundaries_even_with_matching_digest(self):
        raw = json.dumps(example()).encode()
        stream = zlib.compress(raw)
        for body in (stream[:-1], stream + stream, zlib.compress(raw * 1000)):
            header = archive.HEADER.pack(b"WZRP", 1, len(raw), hashlib.sha256(body).digest())
            with self.assertRaises(ValueError):
                archive.unpack(header + body)
