"""Published achievement and obstacle rewards survive later edits."""

import json
import shutil
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import progression_rules as rules
from compile import ROOT, compile_rules
from history import version


class ProgressionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = {}
        cls.labels = {}
        compile_rules(ROOT, "shared", snapshot=cls.tables, labels=cls.labels)
        cls.params = cls.tables.pop("parameters")
        cls.current = rules.terms(cls.tables, cls.params)

    def test_published_claims_and_clearing_orders_keep_their_terms(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "history/progression", root / "history/progression")
            tables = deepcopy(self.tables)
            tables["achievements"]["1"][0].update(need=2, award=9)
            tables["obstacles"]["8000"][1].update(count=15, probability=0)
            params = {**self.params, "obstacle_clear_seconds": 9}
            current = rules.terms(tables, params)
            with self.assertRaisesRegex(ValueError, "archive-progression"):
                rules.verify_release(root, current)
            rules.compile_progression(root, tables, params, self.labels, root, True)
            rules.verify_release(root, current, ROOT)
            records = json.loads((root / "progression.json").read_bytes())
            self.assertEqual(records[version(self.current)], self.current)
            self.assertEqual(records[version(current)], current)
            self.assertEqual(records[rules.ORIGINAL]["obstacle_clear_seconds"], 5)
            with self.assertRaisesRegex(ValueError, "append-only"):
                rules.verify_release(ROOT, self.current, root)

    def test_malformed_receipt_tables_are_rejected(self):
        for field in ("obstacle_clear_seconds", "achievements", "obstacles"):
            bad = deepcopy(self.current)
            if field == "achievements":
                bad[field]["1"][0]["need"] = bad[field]["1"][1]["need"]
            elif field == "obstacles":
                bad[field]["8000"][1]["kind"] = "experience"
            else:
                bad[field] = 0
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, field):
                rules.validate(bad)

    def test_edited_snapshot_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "history/progression" / (rules.ORIGINAL + ".yml")
            path.parent.mkdir(parents=True)
            original = (ROOT / "history/progression" / path.name).read_text(encoding="utf-8")
            path.write_text(
                original.replace("obstacle_clear_seconds: 5", "obstacle_clear_seconds: 6"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "changed published progression terms"):
                list(rules.archived(Path(tmp)))
