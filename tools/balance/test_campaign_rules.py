"""Campaign opens and receipts keep a single immutable price and payout schedule."""

import json
import shutil
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import campaign_rules as rules
from compile import ROOT, compile_rules
from history import version
from registry import engine_ids


class CampaignTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = {}
        cls.labels = {}
        compile_rules(ROOT, "shared", snapshot=cls.tables, labels=cls.labels)
        cls.params = cls.tables.pop("parameters")

    def test_layout_mission_names_and_ids_match_the_registry(self):
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "maps"))
        import blueprint

        missions = blueprint.load()["combat"]["missions"]
        self.assertEqual(
            {key: m["mission_id"] for key, m in missions.items()}, engine_ids()["missions"]
        )
        for key, mission in missions.items():
            self.assertEqual(mission["mission"], key)

    def test_campaign_version_covers_turns_payouts_and_deployment_not_unlock_price(self):
        tables = deepcopy(self.tables)
        old = rules.terms(self.tables, self.params)
        tables["missions"]["mission_3_1"]["unlock_price"] += 1
        tables["missions"]["pvptutorial_1"]["min_descent"] += 1
        self.assertEqual(rules.terms(tables, self.params), old)
        tables["missions"]["mission_3_1"]["awards"][0]["count"] = "1123"
        self.assertNotEqual(rules.terms(tables, self.params), old)
        for key in ("movement_xp_amount", "boosted_drop_multiplier", "battle_action_energy"):
            params = {**self.params, key: self.params[key] + 1}
            self.assertNotEqual(rules.terms(self.tables, params), old)

    def test_price_change_preserves_legacy_and_versioned_openings(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "history/campaign", root / "history/campaign")
            legacy = root / "history/campaign" / (rules.ORIGINAL + ".yml")
            before = legacy.read_bytes()
            old = version(rules.terms(self.tables, self.params))
            prior_max = max(rules.action_energy(row) for _, row in rules.archived(root))
            params = {**self.params, "battle_action_energy": prior_max + 1}
            new = version(rules.terms(self.tables, params))
            with self.assertRaisesRegex(ValueError, "archive-campaign"):
                rules.verify_release(root, self.tables, params)
            out = root / "out"
            rules.compile_campaign(root, self.tables, params, self.labels, out, True)
            rules.verify_release(root, self.tables, params, ROOT)
            self.assertEqual(legacy.read_bytes(), before)
            self.assertNotIn("battle_action_energy", dict(rules.archived(root))[rules.ORIGINAL])
            records = json.loads((out / "campaign_terms.json").read_bytes())
            self.assertEqual(records[rules.ORIGINAL]["battle_action_energy"], 1)
            self.assertEqual(
                records[old]["battle_action_energy"], self.params["battle_action_energy"]
            )
            self.assertEqual(records[new]["battle_action_energy"], prior_max + 1)

            # A later release restores the live price but lowers capacity below a saved price.
            tables = deepcopy(self.tables)
            next(iter(tables["levels"].values()))["max_energy"] = prior_max
            message = f"{new} costs {prior_max + 1} .*max_energy of {prior_max}.*open missions"
            with self.assertRaisesRegex(ValueError, message):
                rules.verify_release(root, tables, self.params)

    def test_action_price_is_required_only_for_the_new_schema(self):
        terms = rules.terms(self.tables, self.params)
        for n in (0, -1, True):
            with self.subTest(n=n), self.assertRaisesRegex(ValueError, "battle_action_energy"):
                rules.validate({**terms, "battle_action_energy": n})
        with self.assertRaisesRegex(ValueError, "battle_action_energy"):
            rules.validate({**terms, "schema": 1})
        with self.assertRaisesRegex(ValueError, "schema"):
            rules.validate({**terms, "schema": 3})
        del terms["battle_action_energy"]
        with self.assertRaisesRegex(ValueError, "battle_action_energy"):
            rules.validate(terms)

    def test_drop_change_keeps_earlier_receipts_verifiable(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "history/campaign", root / "history/campaign")
            tables = deepcopy(self.tables)
            tables["campaign_drops"]["1003"][1]["count"] = 101
            digest = version(rules.terms(tables, self.params))
            with self.assertRaisesRegex(ValueError, "archive-campaign"):
                rules.verify_release(root, tables, self.params)
            out = root / "out"
            constants = rules.compile_campaign(root, tables, self.params, self.labels, out, True)
            self.assertIn(f'pub const CAMPAIGN_RULESET: &str = "{digest}";', constants)
            rules.verify_release(root, tables, self.params, ROOT)
            records = json.loads((out / "campaign_terms.json").read_bytes())
            self.assertEqual(records[rules.ORIGINAL]["campaign_drops"]["1003"][1]["count"], 100)
            self.assertEqual(records[digest]["campaign_drops"]["1003"][1]["count"], 101)
            with self.assertRaisesRegex(ValueError, "append-only"):
                rules.verify_release(ROOT, self.tables, self.params, root)
            path = root / "history/campaign" / (digest + ".yml")
            path.write_text(path.read_text().replace("count: 101", "count: 102"))
            with self.assertRaisesRegex(ValueError, "changed published"):
                rules.verify_release(root, tables, self.params)

    def test_historical_roll_limits_are_checked(self):
        original = rules.terms(self.tables, self.params)
        for key, n in (("movement_xp_one_in", 0), ("boosted_drop_multiplier", 101)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                rules.validate({**original, key: n})


if __name__ == "__main__":
    unittest.main()
