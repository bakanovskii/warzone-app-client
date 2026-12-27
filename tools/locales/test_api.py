"""Check the legacy localized revenge notice and the private server copy."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from api import ROOT, compile_api


class ApiTests(unittest.TestCase):
    def test_api_messages_and_revenge_placeholders(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for lang in ("en", "ru"):
                (root / lang).mkdir()
                path = Path(lang) / "api.yml"
                (root / path).write_text((ROOT / path).read_text())
            self.assertGreater(compile_api(root, root), 0)
            source = (root / "api.rs").read_text()
            self.assertIn("(ru, battle.cooldown)", source)
            self.assertIn("(en, revenge.refund)", source)
            path = root / "en" / "api.yml"
            path.write_text(path.read_text().replace("{gold}", "{fuel}"))
            with self.assertRaisesRegex(ValueError, "revenge.refund"):
                compile_api(root)


if __name__ == "__main__":
    unittest.main()
