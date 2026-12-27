"""Published settlement terms must remain usable by active and historical orders."""

import json
import shutil
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import jobs
from compile import ROOT, check_release, compile_rules, review_transition
from history import version
from job_schema import validate_archive
from validate import catalog


class ProductionArchiveTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = {}
        cls.labels = {}
        compile_rules(ROOT, "shared", snapshot=cls.tables, labels=cls.labels)
        cls.current = jobs.terms(cls.tables, cls.tables["parameters"])

    def test_iridium_thresholds_and_percentages_have_separate_archives(self):
        records = json.loads(jobs.registry(ROOT, self.current))
        old = records[jobs.LEGACY]
        current = records[version(self.current)]
        self.assertEqual(old["schema"], 1)
        self.assertEqual(current["schema"], 2)
        for key, recipe in old["recipes"].items():
            if recipe["special_item"] == 4807:
                self.assertEqual(
                    current["recipes"][key]["special_probability"],
                    recipe["special_probability"] + 1,
                    key,
                )
        with self.assertRaisesRegex(ValueError, "production schema"):
            validate_archive({**self.current, "schema": 3})

    def test_paid_orders_keep_every_recipe_link(self):
        for section in ("producers", "workshops"):
            updated = deepcopy(self.tables)
            if section == "producers":
                well = updated[section]["1007"]["recipes"]
                mine = updated[section]["1010"]["recipes"]
                well[0], mine[0] = mine[0], well[0]
            else:
                # The mercenary laboratory still offers the removed contract.
                updated[section]["1038"].pop()
            # Both catalogs pass validation in isolation. Only the transition
            # reveals the lost link for an existing building.
            catalog({k: v for k, v in updated.items() if k != "parameters"}, updated["parameters"])
            with self.subTest(section=section), self.assertRaisesRegex(ValueError, section):
                review_transition(self.tables, updated, "shared")

    def test_retired_recipe_can_move_behind_active_cards(self):
        updated = deepcopy(self.tables)
        recipes = updated["producers"]["1010"]["recipes"]
        recipes.append(recipes.pop(0))
        review_transition(self.tables, updated, "shared")

    def test_extra_malformed_archive_fails_even_with_a_matching_digest(self):
        invalid = deepcopy(self.current)
        invalid["recovery"]["recovery_band_size"] = "ten"
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / "balance"
            shutil.copytree(ROOT, root)
            jobs.publish(root, invalid, self.labels)
            with self.assertRaisesRegex(ValueError, "recovery_band_size"):
                check_release(root)
            with self.assertRaisesRegex(ValueError, "recovery_band_size"):
                jobs.registry(root, self.current)

    def test_archive_shape_and_limits(self):
        for path, replacement in (
            ("recipes.1000.outputs.iron.probability", 101),
            ("recipes.1000.special_item", "4807"),
            ("training.2001.seconds", 0),
            ("training.2001.research", 1),
            ("training.2001.output", 1003),
            ("training.2001.output", 2005),
            ("training.2051.items", {"4801": 1}),
            ("research.10000.cost", {"realMoney": 5}),
            ("upgrades.11000.modifiers", [{"kind": "item"}]),
            (
                "upgrades.11000.modifiers",
                [{"kind": "recipe", "ids": [2001], "values": {"time": -300}}],
            ),
            ("recovery.recovery_window_seconds", 0),
            ("recovery.legacy_recovery_skalov_rate", 2**31 - 1),
            ("item_prices.4801", False),
            ("curve.time_power", 0),
            ("exchange.fuel.quantity", "free"),
            ("process_refund_percent", 101),
            ("shop.1003.max_count", 65536),
            ("shop.1003.unlock_points", [{"number": 0, "price": 10}]),
            ("shop.1003.cost", {"typo": 50}),
            ("sale_fallback_percent", -1),
            ("laboratory_extra_unlock_cash", 2**31),
            ("wall_unlock_count", 0),
            ("prices", {"unknown": 10}),
            ("sales.1000", 1.5),
        ):
            updated = deepcopy(self.current)
            keys = path.split(".")
            target = updated
            for key in keys[:-1]:
                target = target[key]
            target[keys[-1]] = replacement
            with self.subTest(path=path), self.assertRaises(ValueError):
                validate_archive(updated)

    def test_shop_and_production_prices_survive_a_later_revision(self):
        updated = deepcopy(self.current)
        updated["shop"]["1003"]["cost"]["playMoney"] += 1
        updated["recipes"]["1000"]["seconds"] += 1
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / "balance"
            shutil.copytree(ROOT, root)
            with self.assertRaisesRegex(ValueError, "archive-production"):
                jobs.verify_release(root, updated)
            jobs.publish(root, updated, self.labels)
            jobs.verify_release(root, updated, ROOT)
            registry = json.loads(jobs.registry(root, updated))
            for snapshot in (self.current, updated):
                row = registry[version(snapshot)]
                self.assertEqual(row["shop"], snapshot["shop"])
                self.assertEqual(
                    row["recipes"]["1000"]["seconds"], snapshot["recipes"]["1000"]["seconds"]
                )


if __name__ == "__main__":
    unittest.main()
