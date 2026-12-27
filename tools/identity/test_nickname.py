"""Verify nickname limits and the server-only v16 bot vocabulary without Cargo."""

import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from identity.nickname import ROOT, compile_identity, nickname_limits, nickname_text


class NicknameTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.config = Path(tmp.name)
        shutil.copytree(ROOT / "identity", self.config / "identity")
        self.rules = self.config / "identity/public/nickname.yml"
        self.bots = self.config / "identity/server/bots.yml"

    def test_limits_apply_to_rust_and_copy(self):
        self.rules.write_text("---\nmin_length: 1\nmax_length: 25\n")
        self.assertEqual(compile_identity(self.config, self.config), 120)
        generated = (self.config / "identity.rs").read_text()
        self.assertIn("MIN_LENGTH: usize = 1;", generated)
        self.assertIn("MAX_LENGTH: usize = 25;", generated)
        self.assertEqual(generated.count("&CYRILLIC),"), 60)
        self.assertEqual(generated.count("&LATIN),"), 60)
        limits = nickname_limits(self.config)
        self.assertEqual(nickname_text("{min_length}-{max_length}", limits, "test"), "1-25")
        with self.assertRaisesRegex(ValueError, "max_length"):
            nickname_text("{min_length}-18", limits, "test")

    def test_invalid_or_incompatible_limits(self):
        for minimum, maximum in (("true", 25), (0, 20), (10, 9), (1, 5), (10, 25)):
            with self.subTest(minimum=minimum, maximum=maximum):
                self.rules.write_text(f"---\nmin_length: {minimum}\nmax_length: {maximum}\n")
                with self.assertRaises(ValueError):
                    compile_identity(self.config)

    def test_invalid_bot_data(self):
        lines = self.bots.read_text().splitlines(keepends=True)
        first = lines.index("  stems:\n") + 1
        prefix = lines.index("  prefixes:\n") + 1
        for index, value in (
            (first, lines[first + 1].lower()),
            (first, '    - "bad!"\n'),
            (first, ""),
            (prefix, ""),
            (prefix, "    - false\n"),
            (prefix, '    - "Two words"\n'),
        ):
            with self.subTest(index=index, value=value):
                candidate = lines.copy()
                candidate[index] = value
                self.bots.write_text("".join(candidate))
                with self.assertRaisesRegex(ValueError, "bots.yml"):
                    compile_identity(self.config)
