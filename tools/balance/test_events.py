"""Contract checks for the event compiler and the published Telegram campaign."""

import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from events import ROOT, compile_events


class EventTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = shutil.copytree(ROOT, Path(tmp.name) / "events")
        self.file = self.root / "new_year_2027.yml"
        self.original = self.file.read_text()

    def test_published_campaign_and_independent_digest(self):
        out = self.root.parent / "out"
        digest = compile_events(self.root, out, check=True)
        generated = (out / "events.rs").read_text()
        self.assertIn('start_param: "newyear2027"', generated)
        self.assertIn("allow_web_link: true,", generated)
        self.assertIn("ends_at: 1800046800,", generated)
        self.assertIn("min_level: 10,", generated)
        self.assertIn("banknotes: 100,", generated)
        self.file.write_text(
            self.original.replace("2027-01-16T00:00:00+03:00", "2027-01-15T21:00:00Z")
        )
        self.assertEqual(digest, compile_events(self.root, check=True))
        self.file.write_text(self.original.replace("banknotes: 100", "banknotes: 23"))
        self.assertNotEqual(digest, compile_events(self.root, out))
        self.assertIn("banknotes: 23,", (out / "events.rs").read_text())
        with self.assertRaisesRegex(ValueError, "Unreviewed events"):
            compile_events(self.root, check=True)

    def test_web_access_is_an_explicit_reviewed_setting(self):
        self.file.write_text(self.original.replace("allow_web_link: true", "allow_web_link: false"))
        with self.assertRaisesRegex(ValueError, "Unreviewed events"):
            compile_events(self.root, check=True)

    def test_public_map_schedule_is_outside_the_private_digest(self):
        digest = compile_events(self.root, check=True)
        public = self.root / "public"
        public.mkdir(exist_ok=True)
        (public / "preview.yml").write_text("---\nenabled: true\n")
        self.assertEqual(digest, compile_events(self.root, check=True))

    def test_invalid_or_unregistered_event_fails_closed(self):
        for field, value in [
            ("kind", "automatic_gift"),
            ("enabled", "1"),
            ("allow_web_link", "1"),
            ("start_param", '"invalid value"'),
            ("starts_at", '"2027-01-16T00:00:00+03:00"'),
            ("ends_at", '"2027-01-16T00:00:00"'),
            ("ends_at", '"2027-01-32T00:00:00Z"'),
            ("min_level", "true"),
            ("min_level", "41"),
            ("banknotes", "0"),
            ("banknotes", "2147483647"),
        ]:
            with self.subTest(field=field, value=value):
                before, after = self.original.split(field + ": ")
                self.file.write_text(
                    before + field + ": " + value + "\n" + after.partition("\n")[2]
                )
                with self.assertRaises(ValueError):
                    compile_events(self.root)
        self.file.write_text(self.original + "unknown: true\n")
        with self.assertRaises(ValueError):
            compile_events(self.root)
        self.file.write_text(self.original)
        (self.root / "bonus.yml").write_text(self.original)
        with self.assertRaisesRegex(ValueError, "unregistered event"):
            compile_events(self.root)


if __name__ == "__main__":
    unittest.main()
