"""Published land and building repair terms are immutable and append-only."""

import json
import shutil
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import property_rules as rules
from compile import ROOT, compile_rules
from history import version


class PropertyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = {}
        cls.labels = {}
        compile_rules(ROOT, "shared", snapshot=cls.tables, labels=cls.labels)
        cls.params = cls.tables.pop("parameters")
        cls.current = rules.terms(cls.tables, cls.params)

    def test_release_keeps_earlier_prices_exchange_and_duration(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "history/property", root / "history/property")
            tables = deepcopy(self.tables)
            tables["plots"]["71"] += 1
            tables["exchange"]["playMoney"]["price_real"] += 1
            params = {**self.params, "building_repair_millis": 1037, "plot_payment_percent": 64}
            current = rules.terms(tables, params)
            digest = version(current)
            with self.assertRaisesRegex(ValueError, "archive-property"):
                rules.verify_release(root, current)
            rules.compile_property(root, tables, params, self.labels, root, True)
            rules.verify_release(root, current, ROOT)
            records = json.loads((root / "property.json").read_bytes())
            self.assertEqual(records[version(self.current)], self.current)
            self.assertEqual(records[digest], current)
            with self.assertRaisesRegex(ValueError, "append-only"):
                rules.verify_release(ROOT, self.current, root)
            path = root / "history/property" / (digest + ".yml")
            path.write_text(path.read_text().replace("millis: 1037", "millis: 1038"))
            with self.assertRaisesRegex(ValueError, "changed published"):
                rules.verify_release(root, current)

    def test_rejects_bad_durations_ratios_and_unrepresentable_prices(self):
        for key, bad in [
            ("building_repair_millis", 0),
            ("plot_payment_percent", True),
            ("playMoney", {"quantity": 0, "price_real": 10}),
            ("playMoney", {"quantity": 2**31 - 1, "price_real": 1}),
            ("repairs", {}),
        ]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                rules.validate({**self.current, key: bad})
