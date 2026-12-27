"""Pack-independent regressions for the source vocabulary and game messages."""

import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from catalog import ROOT, compile_catalogs, compile_native, compile_scene, read


class CatalogTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "locales"
        shutil.copytree(ROOT, self.root)

    def test_isolated_compilation_and_edit(self):
        dest = self.root.parent / "out"
        for name in ("telegram.yml", "api.yml", "web.yml"):
            for path in self.root.glob("*/" + name):
                path.unlink()
        self.assertEqual(compile_catalogs(self.root), compile_catalogs())
        first = compile_catalogs(self.root, dest)
        before = json.loads((dest / "catalogs.json").read_bytes())
        target = self.root / "ru/game/units.yml"
        key = read(self.root / "bindings.yml")["units"]["st_105_tank"]["name"]
        source = target.read_text()
        target.write_text(source + "\n# Editorial note\n")
        self.assertEqual(first, compile_catalogs(self.root))
        target.write_text(
            source.replace(json.dumps(before["1"][key], ensure_ascii=False), '"Tank test"')
        )
        self.assertNotEqual(first, compile_catalogs(self.root, dest))
        after = json.loads((dest / "catalogs.json").read_bytes())
        self.assertEqual(after["1"][key], "Tank test")
        self.assertEqual(after["0"], before["0"])
        self.assertEqual(after["2"], before["2"])

    def test_rejects_missing_or_unbound_vocabulary(self):
        file = self.root / "en/game/units.yml"
        source = file.read_text()
        file.write_text(source + '\nnew_unit: "Extra"\n')
        with self.assertRaisesRegex(ValueError, "unbound"):
            compile_scene(self.root)
        file.unlink()
        with self.assertRaisesRegex(ValueError, "missing translations"):
            compile_scene(self.root)

    def test_partial_language_cannot_silently_lose_an_entire_directory_or_a_misplaced_file(self):
        language = self.root / "zh"
        file = language / "game/units.yml"
        file.rename(language / "units.yml")
        with self.assertRaisesRegex(ValueError, "zh/game/"):
            compile_scene(self.root)
        (language / "units.yml").rename(file)
        (language / "game").rename(language / "old")
        with self.assertRaisesRegex(ValueError, "Missing game catalog directory"):
            compile_scene(self.root)

    def test_original_and_native_argument_contracts(self):
        file = self.root / "ru/game/common.yml"
        text = file.read_text()
        self.assertIn("[1]", text)
        file.write_text(text.replace("[1]", "[9001]", 1))
        with self.assertRaisesRegex(ValueError, "original slots"):
            compile_scene(self.root)
        file = self.root / "en/game/native.yml"
        text = file.read_text()
        self.assertIn("{gold}", text)
        file.write_text(text.replace("{gold}", "{wrong}", 1))
        with self.assertRaisesRegex(ValueError, "formatting arguments"):
            compile_native(self.root)

    def test_duplicate_aliases(self):
        file = self.root / "bindings.yml"
        file.write_text(file.read_text() + '\nduplicate: "#ITEM_2001_NAME"\n')
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            compile_scene(self.root)


if __name__ == "__main__":
    unittest.main()
