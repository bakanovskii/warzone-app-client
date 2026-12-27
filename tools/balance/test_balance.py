"""Balance compiler regression checks. Run with python3 -B tools/balance/test_balance.py."""

import json
import shutil
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import callback_rules
import history as archives
from compile import ROOT, check_release, compile_rules, review_diff, review_transition
from reader import read
from validate import catalog, parameter, server_parameters


class CatalogTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = {}
        compile_rules(ROOT, "shared", snapshot=cls.tables)
        cls.params = cls.tables.pop("parameters")

    def reject(self, cases):
        for path, replacement in cases:
            with self.subTest(path=path, replacement=replacement):
                tables = deepcopy(self.tables)
                target = tables
                keys = path.split(".")
                for key in keys[:-1]:
                    target = target[int(key) if isinstance(target, list) else key]
                target[int(keys[-1]) if isinstance(target, list) else keys[-1]] = replacement
                with self.assertRaises(ValueError) as error:
                    catalog(tables, self.params)
                self.assertIn(keys[0], str(error.exception))

    def test_saved_quest_slots_keep_order_targets_and_filters(self):
        before = {**self.tables, "parameters": self.params}
        after = deepcopy(before)
        after["quests"]["94"]["exercises"][1]["value"] += 1
        after["quests"]["113"]["exercises"][0]["recipes"].reverse()
        review_transition(before, after, "shared")
        for key, change in (
            ("94", lambda rows: rows.reverse()),
            ("94", lambda rows: rows.pop()),
            ("113", lambda rows: rows[0]["recipes"].pop()),
            ("113", lambda rows: rows[0].update(recipes=None)),
            ("3", lambda rows: rows.extend(before["quests"]["94"]["exercises"])),
        ):
            candidate = deepcopy(after)
            change(candidate["quests"][key]["exercises"])
            with self.assertRaisesRegex(ValueError, "saved objective slots"):
                review_transition(before, candidate, "shared")

    def test_programmatic_release_review_also_protects_saved_objective_slots(self):
        with tempfile.TemporaryDirectory() as tmp:
            previous = Path(tmp) / "previous"
            shutil.copytree(ROOT, previous)
            path = previous / "shared/quests.yml"
            before, quest = path.read_text().split("\n  militarist:\n", 1)
            block, after = quest.split("\n\n", 1)
            # Swap two valid objectives. Their saved counters are positional.
            block = (
                block.replace("collect_pvp_playmoney", "old_first")
                .replace("collect_pvp_fuel", "collect_pvp_playmoney")
                .replace("old_first", "collect_pvp_fuel")
            )
            path.write_text(f"{before}\n  militarist:\n{block}\n\n{after}")
            with self.assertRaisesRegex(ValueError, "quests.94 changes saved objective slots"):
                check_release(ROOT, previous)

    def test_callback_delays_keep_both_clock_precisions_and_require_publication(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "history/callbacks", root / "history/callbacks")
            params = {name: self.params[name] + 1 for name in callback_rules.DELAYS}
            with self.assertRaisesRegex(ValueError, "archive-callbacks"):
                callback_rules.verify_release(root, params)
            callback_rules.compile_callbacks(root, params, root, True)
            callback_rules.verify_release(root, params, ROOT)
            records = json.loads((root / "callbacks.json").read_bytes())
            self.assertEqual(records[callback_rules.ORIGINAL]["bonus_flight_delay_millis"], 3750)
            current = callback_rules.terms(params)
            self.assertEqual(records[archives.version(current)], current)
            with self.assertRaisesRegex(ValueError, "append-only"):
                callback_rules.verify_release(ROOT, self.params, root)
            for name in callback_rules.DELAYS:
                for value in (0, True, 2**31):
                    with self.assertRaisesRegex(ValueError, name):
                        callback_rules.validate({**current, name: value})

    def test_existing_catalog_and_editable_price(self):
        tables = deepcopy(self.tables)
        catalog(tables, self.params)
        # Both removed quests and the imported wire limit inversion are intentional.
        self.assertEqual(tables["quests"]["3"]["parents"], [9999])
        self.assertEqual([x["level"] for x in tables["shop"]["3001"]["limits"][5:7]], [11, 10])
        tables["buildings"]["1003"]["cost"]["playMoney"] += 1
        tables["curve"]["time_multiplier"] = 136
        catalog(tables, self.params)

    def test_types_and_required_fields(self):
        self.reject(
            [
                ("buildings.1003.cost", {}),
                ("buildings.1003.cost.playMoney", True),
                ("buildings.1003.cost", {"gold": 3}),
                ("buildings.1003.times", {"01": 1}),
                ("buildings.1003.times.1", 864000),
                ("buildings.1003.limits.1.level", 1),
                ("buildings.1003.unlock_points.1.number", 1),
                ("buildings.1003.awards.0", {}),
                ("buildings.1003.extra", 3),
                ("stats.2001.heavy", 1),
                ("stats.2001.speed", 33),
                ("stats.2001.attack", 0.5),
                ("resources.exp", -1),
                ("prices.1000", 2**31),
                ("levels.2.experience", 0),
                ("exchange.fuel.quantity", 0),
                ("exchange.fuel.price_real", 0),
                ("energy_recover_seconds", 0),
                ("curve.time_power", float("inf")),
                ("curve.time_multiplier", 0),
                ("curve.time_subtrahend", 600),
                ("available", [49, 49]),
                ("inventory", {"unknown": 3}),
                ("population.2001", "3"),
            ]
        )

    def test_retired_bot_landing_buffer_is_only_accepted_for_comparison(self):
        with tempfile.TemporaryDirectory() as tmp:
            previous = Path(tmp) / "previous"
            shutil.copytree(ROOT, previous)
            path = previous / "server/bots.yml"
            path.write_text(path.read_text() + "\nbot_hq_min_landing_distance: 11\n")
            with self.assertRaisesRegex(ValueError, "bot_hq_min_landing_distance"):
                compile_rules(previous, "server")
            self.assertEqual(check_release(ROOT, previous), check_release(ROOT))

    def test_campaign_honor_is_only_readable_when_comparing_a_previous_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            previous = Path(tmp) / "previous"
            shutil.copytree(ROOT, previous)
            path = previous / "shared/missions.yml"
            old = path.read_text().replace(
                "  cannon_tower:\n    - kind: experience", "  cannon_tower:\n    - kind: honor", 1
            )
            path.write_text(old)
            with self.assertRaisesRegex(ValueError, "campaign_drops"):
                compile_rules(previous, "shared")
            self.assertEqual(check_release(ROOT, previous), check_release(ROOT))

    def test_reward_shapes_and_probabilities(self):
        self.reject(
            [
                ("levels.1.awards.0.count", 5),
                ("levels.1.awards.0.count", "max"),
                ("levels.1.awards.1.kind", "coins"),
                ("levels.1.awards.1.item_id", 4801),
                ("levels.1.awards.0", {"kind": "item", "count": "1", "item_id": 99999}),
                ("special_items.4807.cost", {}),
                ("special_items.4000.outputs", []),
                ("achievements.1.1.need", 1),
                ("achievements.1.2.award", 65536),
                ("obstacles.8000.0.kind", "playMoney"),
                ("bonuses.1000", []),
                ("campaign_drops.1000.0.probability", 101),
                ("repairs.1000.probability", -1),
                ("destroy.1000.0.item_id", 7),
                ("weights.1000.1", float("nan")),
            ]
        )

    def test_material_graph_and_recipe_links(self):
        self.reject(
            [
                ("training.2052.items", {"4803": 1}),
                ("training.2051.items", {"4801": 1}),
                ("training.2051.output", 4802),
                ("training.2051.output", 4807),
                ("training.2051.output", 9999),
                ("training.2055.items.4801", 0),
                ("training.2051.cost", {"realMoney": 3}),
                ("research.10000.cost", {"realMoney": 10}),
                ("training.2051.items", {"4910": 1}),
                ("training.2005.research", 10002),
                ("training.2009.seconds", 60),
                ("workshops.1005", [2001, 2001]),
                ("workshops.1005", [2001, 2005, 2017, 2056]),
                ("workshops.1005", []),
                ("recipes.1000.outputs", {}),
                ("recipes.1000.outputs.iron.count", False),
                ("recipes.1000.outputs.iron.probability", -1),
                ("recipes.1000.special_item", 9999),
                ("producers.1010.recipes", [9999]),
                ("producers.1000.storage", {"fuel": -2}),
            ]
        )

    def test_campaign_links_and_modifiers(self):
        self.reject(
            [
                ("missions.mission_1.parent", 5007),
                ("missions.mission_1.no_bonuses", "true"),
                ("research.10000.parent", 10002),
                ("research.10000.unit", 9999),
                ("upgrades.11000.parents", [11000]),
                ("upgrades.11000.modifiers", []),
                ("upgrades.11000.modifiers.0.ids", [9999]),
                ("upgrades.11000.modifiers.0.values", {"health": "cheap"}),
                ("upgrades.11000.modifiers.0.values", {"typo": 1}),
                ("quests.1.parents", [3]),
                ("quests.1.parents", [1]),
                ("quests.113.exercises.0.recipes", [1000]),
                ("quests.113.exercises.0.kind", "unsupported"),
                ("quests.113.exercises.0.value", 0),
            ]
        )

    def test_parameter_bounds_and_references(self):
        for key, value in [
            ("plot_payment_percent", 0),
            ("plot_payment_history", [25]),
            ("obstacle_clear_history", [5, 5]),
            ("obstacle_clear_seconds", 864000),
            ("legacy_energy_recover_seconds", 2**30),
            ("battle_action_energy", 999999),
            ("movement_xp_one_in", 0),
            ("movement_xp_amount", -1),
            ("tutorial_raid_resources", [3000, 100, -1]),
            ("tutorial_raid_honor_wins", [90, 60, 100]),
            ("tutorial_raid_loot_ppm", 1000001),
            ("pvp_min_descent", 0),
            ("rank_honor_offset", 10**8),
            ("tank_pierce_divisor", 0),
            ("hyena_maneuver_tiles", 100),
            ("infantry_resistance_divisor", 0),
            ("infantry_bonus_multiplier", 0),
            ("speedup_scale_hours", 0),
            ("harvester_coin_multipliers", [1, 4, 2]),
            ("process_refund_percent", 101),
            ("crate_percent", [1] * 7),
            ("daily_scout_types", [9999]),
            ("daily_band_starts", [10, 20, 15, 30]),
            ("league_min_honor", [1, 2, 2]),
        ]:
            with self.subTest(parameter=key), self.assertRaises(ValueError):
                catalog(self.tables, {**self.params, key: value})
        for kind, value in (
            ("i32", True),
            ("u32", -1),
            ("usize", 2**32),
            ("bool", 1),
            ("[u8; 2]", [1]),
            ("[u8; 2]", [1, 256]),
            ("&[u32]", [1, -3]),
            ("&[i64]", True),
        ):
            with self.subTest(kind=kind, value=value), self.assertRaises(ValueError):
                parameter(kind, value, "sample")


class CompilerTests(unittest.TestCase):
    def test_private_generator_policy(self):
        snapshot = {}
        compile_rules(ROOT, "server", snapshot=snapshot)
        params = snapshot["parameters"]
        for key, bad in [
            ("bot_guest_limit", 6),
            ("bot_guest_ids", [2001]),
            ("bot_clear_percent", [100, 10]),
            ("honor_min_payout", params["honor_min_stake"] + 1),
            ("league_visible_rows", 0),
            ("bot_fortress_opening", [2005, 2005]),
            ("bot_strike_signature", [2100]),
            ("bot_infantry_opening", []),
            ("bot_gold_start_percent", 101),
        ]:
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, key):
                server_parameters({**params, key: bad})
        server_parameters({**params, "bot_infantry_opening": [2001, 2005]})

    def test_prior_rates_and_timers_must_survive_later_edits(self):
        for rate, history, oldrate, newrate in (
            ("plot_payment_percent", "plot_payment_history", 65, 75),
            ("obstacle_clear_seconds", "obstacle_clear_history", 12, 8),
        ):
            previous = {}
            compile_rules(ROOT, "shared", snapshot=previous)
            previous["parameters"][rate] = oldrate
            current = deepcopy(previous)
            current["parameters"][rate] = newrate
            with self.assertRaisesRegex(ValueError, history):
                review_transition(previous, current, "shared")
            current["parameters"][history].append(oldrate)
            notes = review_transition(previous, current, "shared")
            if rate == "plot_payment_percent":
                self.assertTrue(any("old receipts" in text for text in notes))
            else:
                self.assertEqual(notes, [])
            with self.assertRaisesRegex(ValueError, "append-only"):
                review_transition(current, previous, "shared")

    def test_offline_bank_receipts_are_bound_to_immutable_rows(self):
        previous = {}
        compile_rules(ROOT, "shared", snapshot=previous)
        current = deepcopy(previous)
        params = current["parameters"]
        bank = params["offline_bank_cash"]
        bank[0] += 1
        with self.assertRaisesRegex(ValueError, "offline_bank_cash"):
            review_transition(previous, current, "shared")
        bank[0] -= 1
        bank.extend([10, 20, 50, 100, 200])
        review_transition(previous, current, "shared")
        with self.assertRaisesRegex(ValueError, "offline_bank_cash"):
            review_transition(current, previous, "shared")
        params["offline_skalov_price"] += 1
        review_transition(previous, current, "shared")
        later = deepcopy(current)
        later["parameters"]["offline_skalov_price"] += 1
        with self.assertRaisesRegex(ValueError, "offline_skalov_price_history"):
            review_transition(current, later, "shared")
        later["parameters"]["offline_skalov_price_history"].append(params["offline_skalov_price"])
        review_transition(current, later, "shared")
        params["offline_skalov_price"] = 0
        with self.assertRaisesRegex(ValueError, "offline_skalov_price"):
            catalog({k: v for k, v in current.items() if k != "parameters"}, params)

    def test_api_checks_standalone_and_does_not_export_public_data(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / "out"
            shutil.copytree(ROOT / "server", root / "server")
            compile_rules(root, "server", out)
            self.assertFalse((out / "balance.json").exists())
            raid = root / "server" / "raid.yml"
            original = raid.read_text()
            for key, bad in [
                ("raid_loot_divisor", " 0"),
                ("honor_star_weights", "\n  - 3\n  - 2\n  - 1"),
                ("search_distant_min_gap", " 0"),
            ]:
                with self.subTest(key=key):
                    before, _, after = original.partition(key + ":")
                    raid.write_text(before + key + ":" + bad + "\n\n" + after.partition("\n\n")[2])
                    with self.assertRaisesRegex(ValueError, key):
                        compile_rules(root, "server", out)

    def test_alias_changes_and_reference_errors(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "shared", root / "shared")
            digest = compile_rules(root, "shared")
            path = root / "shared" / "academy.yml"
            data = path.read_text()
            quests = root / "shared" / "quests.yml"
            story = quests.read_text()
            path.write_text(data.replace("trooper_health_2", "trooper_second_health_upgrade"))
            with self.assertRaisesRegex(ValueError, "trooper_health_2"):
                compile_rules(root, "shared")
            quests.write_text(story.replace("trooper_health_2", "trooper_second_health_upgrade"))
            self.assertEqual(digest, compile_rules(root, "shared"))
            quests.write_text(story)
            for old, new, error in (
                ("trooper_health_1: 11000", "trooper_health_1: 11001", "duplicate ID"),
                ("reagent: 1", "trooper: 1", "items"),
                ("reagent: 1", '"4801": 1', "items"),
                ("- trooper\n", "- reagent\n", "modifiers"),
                ("- trooper_health_1\n", "- typo\n", "parents"),
            ):
                with self.subTest(new=new), self.assertRaisesRegex(ValueError, error):
                    self.assertIn(old, data)
                    path.write_text(data.replace(old, new, 1))
                    compile_rules(root, "shared")

    def test_registry_rejects_reassigned_ids_and_removed_records_before_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "shared", root / "shared")
            for name, old, new in (
                ("academy", "trooper_health_1: 11000", "trooper_health_1: 11999"),
                (
                    "academy",
                    "trooper_health_1: 11000\n    trooper_attack_1: 11001",
                    "trooper_health_1: 11001\n    trooper_attack_1: 11000",
                ),
                ("raid", "destroy:\n  headquarters:", "destroy:\n  legacy_building_1071:"),
                ("quests", "archived_quests:\n  - 3\n", "archived_quests:\n"),
                ("ids", "mission_1: counterattack", "other_key: counterattack"),
            ):
                path = root / "shared" / (name + ".yml")
                original = path.read_text()
                self.assertIn(old, original)
                path.write_text(original.replace(old, new, 1))
                with (
                    self.subTest(name=name, old=old),
                    self.assertRaisesRegex(ValueError, "fingerprint"),
                ):
                    compile_rules(root, "shared", root / "out")
                self.assertFalse(any((root / "out").iterdir()))
                path.write_text(original)

    def test_registry_is_required_except_for_comparing_an_older_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            previous = Path(tmp) / "previous"
            shutil.copytree(ROOT, previous)
            (previous / "shared/ids.yml").unlink()
            with self.assertRaisesRegex(ValueError, "ids.yml"):
                compile_rules(previous, "shared")
            self.assertEqual(check_release(ROOT, previous), check_release(ROOT))

    def test_published_inventory_preserves_truce_hours_but_allows_new_prices(self):
        old = {}
        compile_rules(ROOT, "shared", snapshot=old)
        current = deepcopy(old)
        current["parameters"]["truce_prices"][2] += 1
        review_transition(old, current, "shared")
        current["parameters"]["truce_hours"][2] = 6
        with self.assertRaisesRegex(ValueError, "truce_hours.*new item ID"):
            review_transition(old, current, "shared")

    def test_truce_offers_are_bound_to_items(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "shared", root / "shared")
            digest = compile_rules(root, "shared")
            path = root / "shared/parameters/consumables.yml"
            data = path.read_text()
            start = data.index("  truce_1:")
            second = data.index("  truce_2:")
            third = data.index("  truce_3:")
            path.write_text(data[:start] + data[second:third] + data[start:second] + data[third:])
            self.assertEqual(digest, compile_rules(root, "shared"))
            path.write_text(data.replace("truce_2:", "reagent:"))
            with self.assertRaisesRegex(ValueError, "truce_offers"):
                compile_rules(root, "shared")

    def test_release_checks_names_and_legacy_extensions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "balance"
            shutil.copytree(ROOT, root)
            bots = root / "server" / "bots.yml"
            original = bots.read_text()
            bots.write_text(original.replace("skalov", "another_character"))
            with self.assertRaisesRegex(ValueError, "must match"):
                check_release(root)
            bots.write_text(original)
            bots.with_suffix(".yaml").write_text(original)
            with self.assertRaisesRegex(ValueError, "extension"):
                compile_rules(root, "server")

    def test_strict_yaml(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "rules.yml"
            path.write_text("n: 1")
            with self.assertRaisesRegex(ValueError, "start the file"):
                read(path)
            path.write_text(
                '---\nrows:\n  - name: trooper\n    entries:\n      - "1 # 2"\n    empty: {}\n'
            )
            self.assertEqual(
                read(path), {"rows": [{"name": "trooper", "entries": ["1 # 2"], "empty": {}}]}
            )
            for text in (
                "n: [1]",
                "n: {key: 1}",
                "n: 1\n---\nx: 1",
                "n:\n  - name: a\n    name: b",
                "n:\n  - a\n  x: b",
                "n: 1\nn: 2",
                'n: {"a": 1, "a": 2}',
                "n: NaN",
                "n: *anchor",
                "n: !tag 1",
                "n: 1\n  nested: 2",
                "n:\n   nested: 2",
            ):
                with self.subTest(text=text), self.assertRaises(ValueError):
                    path.write_text("---\n" + text, encoding="utf-8")
                    read(path)

    def test_construction_archive_pins_old_terms_and_blocks_history_changes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "balance"
            shutil.copytree(ROOT, root)
            before, after = {}, {}
            original = compile_rules(root, "shared", snapshot=before)
            current = archives.construction(before, before["parameters"])
            active = archives.version(current)
            price = current["buildings"]["1003"]["cost"]["playMoney"]
            path = root / "shared/buildings.yml"
            path.write_text(
                path.read_text().replace(f"playMoney: {price}", f"playMoney: {price + 50}", 1)
            )
            newer = compile_rules(root, "shared", snapshot=after)
            manifest = root / "manifest.yml"
            manifest.write_text(manifest.read_text().replace(original, newer))
            with self.assertRaisesRegex(ValueError, "archive-construction"):
                check_release(root)
            compile_rules(root, "shared", publish=True, publish_production=True)
            check_release(root, ROOT)
            changed = archives.construction(after, after["parameters"])
            version = archives.version(changed)
            self.assertNotEqual(active, version)
            out = root / "out"
            compile_rules(root, "shared", out)
            registry = json.loads((out / "construction.json").read_bytes())
            self.assertEqual(registry[active]["buildings"]["1003"]["cost"]["playMoney"], price)
            self.assertEqual(
                registry[version]["buildings"]["1003"]["cost"]["playMoney"], price + 50
            )
            with self.assertRaisesRegex(ValueError, "append-only"):
                check_release(ROOT, root)
            archive = root / "history/construction" / f"{version}.yml"
            archive.write_text(
                archive.read_text().replace(f"playMoney: {price + 50}", f"playMoney: {price}", 1)
            )
            with self.assertRaisesRegex(ValueError, "changed published terms"):
                compile_rules(root, "shared", out)
            with self.assertRaisesRegex(ValueError, "changed published terms"):
                check_release(root)

    def test_sale_and_cancellation_policies_have_separate_lifetimes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "balance"
            shutil.copytree(ROOT, root)
            path = root / "shared/buildings.yml"
            raw = path.read_text()
            before = {}
            original = compile_rules(root, "shared", snapshot=before)
            current = archives.construction(before, before["parameters"])
            path.write_text(raw.replace("blocked_sales:", "blocked_sales:\n    - tent"))
            changed = {}
            self.assertNotEqual(original, compile_rules(root, "shared", snapshot=changed))
            self.assertEqual(current, archives.construction(changed, changed["parameters"]))
            path.write_text(
                raw.replace("blocked_cancellations:", "blocked_cancellations:\n    - tent")
            )
            changed.clear()
            compile_rules(root, "shared", snapshot=changed)
            new = archives.construction(changed, changed["parameters"])
            self.assertNotEqual(archives.version(current), archives.version(new))
            registry = archives.registry(root, new)
            old = registry[archives.LEGACY_CONSTRUCTION]["buildings"]
            self.assertTrue(old["1003"]["can_cancel"])
            self.assertFalse(old["1019"]["can_cancel"])
            self.assertFalse(registry[archives.version(new)]["buildings"]["1003"]["can_cancel"])
            self.assertTrue(
                any("paid orders" in note for note in review_transition(before, changed, "shared"))
            )

    def test_invalid_facility_references_are_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(ROOT / "shared", root / "shared")
            path = root / "shared/buildings.yml"
            raw = path.read_text()
            for old, new in [
                ("- headquarters", "- trooper"),
                ("- headquarters", "- training_ground"),
                ("- headquarters", "- hospital"),
                ("blocked_cancellations:", "blocked_cancellations:\n    - headquarters"),
                ("mercenary_tent: tent", "mercenary_tent: mercenary_warehouse"),
                ("mercenary_tent: tent", "mercenary_tent: headquarters"),
            ]:
                with self.subTest(new=new), self.assertRaisesRegex(ValueError, "facilities"):
                    path.write_text(raw.replace(old, new, 1))
                    compile_rules(root, "shared")
            path.write_text(raw.replace("mercenary_tent: tent", "mercenary_tent: warehouse"))
            before, altered = {}, {}
            compile_rules(ROOT, "shared", snapshot=before)
            compile_rules(root, "shared", snapshot=altered)
            with self.assertRaisesRegex(ValueError, "migration"):
                review_transition(before, altered, "shared")

    def test_building_edit_updates_linked_prices_and_public_digest(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / "out"
            shutil.copytree(ROOT / "shared", root / "shared")
            shutil.copytree(ROOT / "history", root / "history")
            before, after, labels = {}, {}, {}
            digest = compile_rules(root, "shared", out, snapshot=before)
            path = root / "shared" / "buildings.yml"
            original = path.read_text()
            price = read(path)["buildings"]["tent"]["cost"]["playMoney"] + 1
            for schema in ("true", "1.0", "2"):
                path.write_text(f"---\nschema: {schema}\nbuildings: {{}}\n")
                with self.subTest(schema=schema), self.assertRaisesRegex(ValueError, "schema"):
                    compile_rules(root, "shared", out)
            path.write_text(original.replace(f"playMoney: {price - 1}", f"playMoney: {price}", 1))
            self.assertNotEqual(
                digest, compile_rules(root, "shared", out, snapshot=after, labels=labels)
            )
            self.assertEqual(
                list(review_diff(before, after, "shared", labels)),
                [f"shared.buildings.tent.cost.playMoney  {price - 1} -> {price}"],
            )
            runtime = json.loads((out / "balance.json").read_bytes())
            self.assertEqual(runtime["shop"]["1003"]["cost"]["playMoney"], price)
            self.assertEqual(runtime["buildings"]["1003"]["cost"]["playMoney"], price)
            self.assertEqual(runtime["prices"]["1003"], price)

    def test_late_archive_failure_leaves_all_previous_generated_files_intact(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "balance"
            out = Path(tmp) / "out"
            shutil.copytree(ROOT, root)
            compile_rules(root, "shared", out)
            # Distinct output makes it observable if any earlier stage was published.
            (out / "campaign_terms.json").write_bytes(b"previous")
            prior = {p.name: p.read_bytes() for p in out.iterdir()}
            archive = root / "history/construction" / (archives.LEGACY_CONSTRUCTION + ".yml")
            archive.unlink()
            with self.assertRaisesRegex(ValueError, "Missing original construction archive"):
                compile_rules(root, "shared", out)
            self.assertEqual({p.name: p.read_bytes() for p in out.iterdir()}, prior)

    def test_shared_compile_needs_only_yaml_and_preserves_output_on_invalid_input(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / "out"
            shutil.copytree(ROOT / "shared", root / "shared")
            shutil.copytree(ROOT / "history", root / "history")
            digest = compile_rules(root, "shared", out)
            data = (out / "balance.json").read_bytes()
            runtime = json.loads(data)
            self.assertEqual(runtime["shop"]["1003"]["cost"], runtime["buildings"]["1003"]["cost"])
            self.assertIn(digest, (out / "tuning.rs").read_text())
            self.assertEqual(digest, compile_rules(root, "shared", out))
            self.assertEqual(data, (out / "balance.json").read_bytes())
            with (root / "shared" / "buildings.yml").open("a") as f:
                f.write("\nunknown: 1\n")
            with self.assertRaises(ValueError):
                compile_rules(root, "shared", out)
            self.assertEqual(data, (out / "balance.json").read_bytes())


if __name__ == "__main__":
    unittest.main()
