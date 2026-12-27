"""Contract checks use tracked bindings and the scene blueprint without the IPA."""

import copy
import tempfile
import unittest
from pathlib import Path

from prepare import bindings


class AssetBindingTests(unittest.TestCase):
    def test_font_exports_match_the_browser_shell(self):
        self.assertEqual(
            bindings.web_fonts(),
            {
                "candara.ttf": "CANDARA.TTF",
                "candara-bold.ttf": "CANDARAB.TTF",
                "candara-bold-italic.ttf": "CANDARAZ.TTF",
                "franklin.ttf": "FRANKLIN GOTHIC DEMI COND REGULAR.TTF",
                "domino.ttf": "a_DomIno BoldItalic.ttf",
                "cafeta.ttf": "CAFETA_.TTF",
            },
        )

    def test_fonts_reject_external_files(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = (bindings.ROOT / "fonts.yml").read_text()
            (root / "fonts.yml").write_text(source.replace("CANDARA.TTF", "../other.ttf"))
            with self.assertRaisesRegex(ValueError, "candara"):
                bindings.fonts(root)

    def test_named_portraits_and_muzzles_exist_in_original_scene(self):
        doc = bindings.scene_source.load()

        def unpack(ref):
            return doc["shared"][ref["$shared"]] if "$shared" in ref else ref

        combat = unpack(unpack(doc["root"])["combat"])
        defs = {key: unpack(value) for key, value in unpack(combat["defs"]).items()}
        models = {d["model"] for d in defs.values() if d["group"] == "units"}
        config = bindings.battle()
        for alias, portrait in config["portraits"].items():
            self.assertEqual(portrait["model"], defs[alias]["model"])
        for prefix in config["unit_muzzles"]:
            self.assertTrue(any(model.startswith(prefix) for model in models), prefix)
        self.assertEqual(set(config["building_muzzles"]), {1021, 1022, 1036})
        self.assertEqual(config["zombie_icon"]["model"], defs["2112"]["model"])

    def test_muzzle_timing_is_compiled_without_repacking_atlases(self):
        base = bindings.battle()
        changed = copy.deepcopy(base)
        changed["unit_muzzles"]["bs_units_051_"]["frames_before_flash"] = 4
        self.assertIn('("bs_units_051_", 4)', bindings.rust_motion(changed))
        self.assertNotEqual(bindings.rust_motion(base), bindings.rust_motion(changed))
        self.assertEqual(bindings.pack_digest(base), bindings.pack_digest(changed))
        changed["portraits"]["2112"]["squad"][0]["x"] += 1
        self.assertNotEqual(bindings.pack_digest(base), bindings.pack_digest(changed))

    def test_muzzle_rejects_unknown_prefixes_stale_fps_and_out_of_clip_frames(self):
        for group, name, frame, message in (
            ("unit_muzzles", "bs_units_999_", 1, "unknown unit model prefix"),
            ("unit_muzzles", "bs_units_051_", 7, "frames_before_flash"),
            ("building_muzzles", 1021, 13, "frames_before_flash"),
            ("building_muzzles", 1000, 1, "no attack clips"),
        ):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, message):
                config = bindings.battle()
                config[group][name] = {"frames_before_flash": frame}
                bindings.validate_muzzles(config)
        config = bindings.battle()
        config["unit_muzzles"]["bs_units_051_"]["fps"] = 8
        with self.assertRaisesRegex(ValueError, "frames_before_flash"):
            bindings.validate_muzzles(config)

    def test_source_timelines_preserve_original_shot_delays(self):
        config = bindings.battle()
        expected = {
            "bs_units_051_": 3 / 8,
            "bs_units_052_": 3 / 8,
            "bs_units_010_": 2 / 8,
            "bs_units_49_": 2 / 8,
            "bs_units_018_": 3 / 8,
            "bs_units_009_": 1 / 8,
            "bs_units_012_": 1 / 15,
            "building/1021/": 2 / 15,
            "building/1036/": 2 / 15,
        }
        doc = bindings.scene_source.load()

        def unpack(ref):
            return (
                doc["shared"][ref["$shared"]] if isinstance(ref, dict) and "$shared" in ref else ref
            )

        animations = unpack(unpack(unpack(doc["root"])["combat"])["animations"])
        for prefix, delay in expected.items():
            row = (
                config["building_muzzles"][int(prefix.split("/")[1])]
                if prefix.startswith("building/")
                else config["unit_muzzles"][prefix]
            )
            attacks = [
                tracks
                for key, tracks in animations.items()
                if key.startswith(prefix) and key.endswith("/attack")
            ]
            self.assertTrue(attacks, prefix)
            for tracks in attacks:
                layer = max(map(unpack, unpack(tracks)), key=lambda t: len(unpack(t["frames"])))
                self.assertEqual(row["frames_before_flash"] / layer["fps"], delay, prefix)

    def test_squad_requires_valid_facing_and_visible_layers(self):
        portrait = bindings.battle()["portraits"]["2112"]
        for key, invalid in (("x", -1), ("y", 224), ("height", 224), ("facing", "left")):
            row = copy.deepcopy(portrait)
            row["squad"][0][key] = invalid
            with self.subTest(key=key), self.assertRaises(ValueError):
                bindings.portrait_binding("zombie", row)


if __name__ == "__main__":
    unittest.main()
