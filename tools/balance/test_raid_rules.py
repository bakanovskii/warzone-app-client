"""Regression checks for saved PvP combat and loot terms."""

import json
import shutil
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import raid_rules as rules
from compile import ROOT, compile_rules
from history import version


class RaidRulesTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = {}
        labels = {}
        compile_rules(ROOT, "shared", snapshot=cls.tables, labels=labels)
        cls.params = cls.tables.pop("parameters")
        cls.aliases = labels["buildings"]

    def test_combat_is_independent_of_shop_and_loot(self):
        old = rules.combat_version(self.tables, self.params)
        tables = deepcopy(self.tables)
        tables["buildings"]["1003"]["cost"]["playMoney"] += 1
        tables["upgrades"]["11000"]["seconds"] += 1
        params = dict(self.params, hit_loot_percent=37)
        self.assertEqual(rules.combat_version(tables, params), old)
        params["battle_action_energy"] += 1
        self.assertNotEqual(rules.combat_version(tables, params), old)
        tables["stats"]["2001"]["attack"] += 1
        self.assertNotEqual(rules.combat_version(tables, self.params), old)

    def test_published_terms_and_build_id_agree_after_retuning(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            shutil.copytree(ROOT / "history" / "pvp", root / "history" / "pvp")
            older = dict(rules.archived(root))
            params = dict(self.params, hit_loot_percent=(self.params["hit_loot_percent"] + 1) % 101)
            digest = version(rules.terms(self.tables, params))
            with self.assertRaisesRegex(ValueError, "archive-raid"):
                rules.verify_release(root, self.tables, params)
            out = root / "build"
            constants = rules.compile_raid(root, self.tables, params, self.aliases, out, True)
            self.assertIn(f'pub const PVP_LOOT: &str = "{digest}";', constants)
            rules.verify_release(root, self.tables, params, ROOT)
            emitted = json.loads((out / "raid_terms.json").read_text())
            self.assertEqual(emitted[digest]["hit_loot_percent"], params["hit_loot_percent"])
            for key, old in older.items():
                self.assertEqual(emitted[key]["hit_loot_percent"], old["hit_loot_percent"])
                self.assertEqual(emitted[key]["allocation"]["weights"], old["weights"])
            with self.assertRaisesRegex(ValueError, "append-only"):
                rules.verify_release(ROOT, self.tables, self.params, root)
            path = root / "history" / "pvp" / (digest + ".yml")
            path.write_text(
                path.read_text().replace(
                    f"hit_loot_percent: {params['hit_loot_percent']}",
                    f"hit_loot_percent: {self.params['hit_loot_percent']}",
                )
            )
            with self.assertRaisesRegex(ValueError, "changed published"):
                rules.verify_release(root, self.tables, params)

    def test_invalid_tariffs_are_not_emitted(self):
        for key, value in (
            ("hit_loot_percent", 101),
            ("headquarters_loot_divisor", 0),
            ("destruction_percent", False),
        ):
            with self.subTest(key=key), self.assertRaises(ValueError):
                rules.validate(rules.terms(self.tables, dict(self.params, **{key: value})))


if __name__ == "__main__":
    unittest.main()
