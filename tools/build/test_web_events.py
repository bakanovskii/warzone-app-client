"""Verify the browser receives only the public winter cutoff."""

import shutil
import tempfile
import unittest
from pathlib import Path

from web_events import prepare_web_events

ROOT = Path(__file__).resolve().parents[2]


class WebEventsTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dist = self.root / "dist"
        self.dist.mkdir()
        self.app = self.dist / "app.js"
        shutil.copyfile(ROOT / "web/app.js", self.app)
        self.event = self.root / "config/events/public/winter_map.yml"
        self.event.parent.mkdir(parents=True)
        self.original = (ROOT / self.event.relative_to(self.root)).read_text(encoding="utf-8")
        self.event.write_text(self.original, encoding="utf-8")

    def test_build_uses_public_cutoff_in_milliseconds(self):
        (self.event.parent.parent / "gift.yml").write_text("private", encoding="utf-8")
        prepare_web_events(self.root, self.dist)
        source = self.app.read_text(encoding="utf-8")
        self.assertNotIn("__WINTER_END_MS__", source)
        self.assertNotIn("private", source)
        self.assertEqual(list(self.dist.iterdir()), [self.app])

    def test_cutoff_accepts_an_explicit_offset(self):
        self.event.write_text('---\nschedule:\n  ends_at: "2027-03-01T00:00:00+03:00"\n')
        prepare_web_events(self.root, self.dist)
        self.assertIn("1803848400000", self.app.read_text(encoding="utf-8"))

    def test_unregistered_public_settings_fail_closed(self):
        for config in ('ends_at: "2027-03-01T00:00:00"', 'ends_at: "bad"', "banknotes: 100"):
            self.event.write_text(f"---\nschedule:\n  {config}\n")
            with self.assertRaisesRegex(ValueError, "winter_map.yml"):
                prepare_web_events(self.root, self.dist)
        self.event.write_text(self.original)
        (self.event.parent / "gift.yml").write_text("---\nreward: 100\n")
        with self.assertRaisesRegex(ValueError, "expected only"):
            prepare_web_events(self.root, self.dist)
