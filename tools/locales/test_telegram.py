"""Ensure Telegram translations stay consistent without a native build or art pack."""

import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from catalog import LANGUAGES, ROOT
from telegram import compile_telegram


class TelegramCopyTests(unittest.TestCase):
    def test_build_and_reject_mismatched_prompts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "locales"
            root.mkdir()
            rules = root.parent / "identity/public/nickname.yml"
            rules.parent.mkdir(parents=True)
            rules.write_text("---\nmin_length: 3\nmax_length: 21\n")
            for lang in LANGUAGES:
                (root / lang).mkdir()
                shutil.copyfile(ROOT / lang / "telegram.yml", root / lang / "telegram.yml")
            out = root / "out"
            self.assertGreater(compile_telegram(root, out), 0)
            emitted = (out / "telegram.rs").read_text()
            self.assertIn("fn login_code(", emitted)
            self.assertIn("fn invites_incoming(", emitted)
            self.assertIn("3–21", emitted)
            self.assertNotIn("{max_length}", emitted)
            en = root / "en" / "telegram.yml"
            original = en.read_text()
            for old, new in (("{code}", "{money}"), ("  play:", "  extra:"), ("{name}", "{who")):
                with self.subTest(old=old):
                    self.assertIn(old, original)
                    en.write_text(original.replace(old, new))
                    with self.assertRaises(ValueError):
                        compile_telegram(root)


if __name__ == "__main__":
    unittest.main()
