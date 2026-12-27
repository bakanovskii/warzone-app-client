"""Exercise historical scene inputs without access to the IPA or PC cache."""

import unittest
from unittest.mock import patch

from prepare import scene_bindings as bindings


class SceneBindingsTests(unittest.TestCase):
    def test_background_sheet_and_tutorial_anchors(self):
        data = bindings.backgrounds()
        details = data["details"]
        self.assertEqual(sum(len(row["tutorial"]) for row in details.values()), 198)
        row = details["grass_01_se"]
        with patch.object(bindings, "read", return_value=data):
            for change in (
                {"tutorial": [row["tutorial"][0]] * 2},
                {"tutorial": [{"x": -1, "y": 2}]},
                {"output": dict(row["output"], x=data["width"])},
                {"output": details["grass_01_sw"]["output"]},
                {"source": dict(row["source"], width=0)},
            ):
                with patch.dict(row, change), self.assertRaises(ValueError):
                    bindings.backgrounds()

    def test_rank_slots_resolve_case_sensitive_titles_and_grade_backgrounds(self):
        config = bindings.rank_icons()
        atlas = {r["symbol"]: {"id": r["slot"]} for r in config["titles"]}
        for r in config["grades"]:
            atlas[r["symbol"]] = {"bkg": {"id": r["slot"]}}
        icons = bindings.rank_nodes(config, atlas)
        self.assertEqual(len(icons), 24)
        self.assertIs(icons["pvp_rank_14"], atlas["bc_gui_050_LtCol_strap_icon"])
        self.assertIs(icons["pvp_rank_grade_5"], atlas["bc_gui_050_level5"]["bkg"])
        atlas["bc_gui_050_level5"] = {}
        with self.assertRaisesRegex(ValueError, "level5"):
            bindings.rank_nodes(config, atlas)
        del atlas["bc_gui_050_LtCol_strap_icon"]
        with self.assertRaisesRegex(ValueError, "LtCol"):
            bindings.rank_nodes(config, atlas)

    def test_invalid_or_repeated_slots_and_symbols_are_rejected(self):
        for key, value in (
            ("slot", True),
            ("slot", 2),
            ("symbol", "bc_gui_050_lancecorporal_strap_icon"),
            ("symbol", "../invalid"),
        ):
            data = bindings.rank_icons()
            data["titles"][0][key] = value
            with (
                self.subTest(key=key, value=value),
                patch.object(bindings, "read", return_value=data),
            ):
                with self.assertRaises(ValueError):
                    bindings.rank_icons()

    def test_legacy_prices_are_locked_and_absent_from_ipa_only_imports(self):
        changed = bindings.legacy_scene()
        changed["fence"]["cost"]["iron"] += 1
        read = bindings.read
        with patch.object(
            bindings,
            "read",
            side_effect=lambda p: changed if p.name == "legacy_scene.yml" else read(p),
        ):
            bindings.check_inputs({}, None)
            with self.assertRaisesRegex(ValueError, "config/balance"):
                bindings.check_inputs({}, {})

    def test_legacy_markers_require_the_original_bindings_and_new_markers_require_hashes(self):
        bindings.check_inputs({}, {})
        data = bindings.rank_icons()
        data["titles"][0]["symbol"] = "bc_gui_050_other"
        with patch.object(bindings, "rank_icons", return_value=data):
            with self.assertRaisesRegex(ValueError, "rank_icons.yml"):
                bindings.check_inputs({}, None)
            inputs = {"scene_bindings.py": "current"}
            with self.assertRaisesRegex(ValueError, "rank_icons.yml"):
                bindings.check_inputs(inputs, None)
            inputs["rank_icons.yml"] = bindings.fingerprint(data)
            bindings.check_inputs(inputs, None)
            for flash in ({}, {"legacy_scene.yml": "old"}):
                with self.assertRaisesRegex(ValueError, "legacy_scene.yml"):
                    bindings.check_inputs(inputs, flash)
            bindings.check_inputs(inputs, {"legacy_scene.yml": bindings.ORIGINAL_SCENE})
