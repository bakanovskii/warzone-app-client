"""Keep the game, its API and the release notes on the same version."""

import re
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class ReleaseTest(unittest.TestCase):
    def test_release_versions(self):
        notes = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
        releases = re.findall(r"^## (\d+\.\d+\.\d+)\b", notes, re.MULTILINE)
        self.assertTrue(releases)
        self.assertEqual(len(releases), len(set(releases)), "Duplicate release heading")
        self.assertLessEqual(notes.splitlines().count("## Unreleased"), 1)
        version = releases[0]
        packages = {}
        for directory in ("client", "server"):
            manifest = ROOT / directory / "Cargo.toml"
            package = tomllib.loads(manifest.read_text())["package"]
            self.assertEqual(package["version"], version, str(manifest))
            packages[directory] = package["name"]
        for path, names in [
            ("Cargo.lock", [packages["client"]]),
            ("server/Cargo.lock", list(packages.values())),
        ]:
            locked = tomllib.loads((ROOT / path).read_text())["package"]
            for name in names:
                versions = [item["version"] for item in locked if item["name"] == name]
                self.assertEqual(versions, [version], f"{name} in {path}")
