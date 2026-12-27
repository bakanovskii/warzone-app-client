"""Exercise --prepared without local art, the IPA or a Rust toolchain."""

import json
import shutil
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import build
import prepare
from prepare import bindings, digest


class PreparedPackTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(build.pack_inputs, "verify"))
        # The real catalogs have their own integration tests. Use small
        # equivalents to exercise the metadata transition repeatedly.
        original = prepare.scene_bindings.ORIGINAL_TIMELINES
        self.enterContext(patch.object(prepare.timelines, "load", return_value=({}, original)))
        self.tracks = self.enterContext(
            patch.object(prepare.timelines, "fingerprint", return_value=original)
        )
        self.layouts = self.enterContext(
            patch.object(prepare.ui_layouts, "mission", return_value={})
        )
        self.enterContext(
            patch.object(
                prepare.scene_bindings,
                "ORIGINAL_MISSION_UI",
                prepare.scene_bindings.fingerprint({}),
            )
        )
        # This small pack exercises the asset index without a full scene.
        self.terrain = self.enterContext(patch.object(prepare.home_map, "load")).return_value
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.pack = self.root / "assets/pack"
        self.pack.mkdir(parents=True)
        self.enterContext(patch.object(prepare, "BUILD_TOOLS", self.root))
        self.table = self.root / "pc-cache.toml"
        self.enterContext(patch.object(prepare.flash, "TABLE", self.table))
        self.ipa_sha = "1" * 64
        icon = self.pack / "app-icon.png"
        icon.write_bytes(b"fixture icon")
        self.enterContext(patch.object(prepare, "APP_ICON_SHA256", digest(icon)))
        fallback = self.pack / "fallback.ttf"
        fallback.write_bytes(b"fixture font")
        self.manifest = {
            "ipa_sha256": self.ipa_sha,
            "files": {fallback.name: {"sha256": digest(fallback)}},
        }
        (self.root / "assets.json").write_text(json.dumps(self.manifest))
        self.enterContext(patch.object(prepare.blueprint, "LAYOUT", self.root / "template.yml"))
        (self.root / "template.yml").write_text("{}")
        self.blueprint = self.enterContext(patch.object(prepare.blueprint, "load", return_value={}))
        self.inputs = {
            "battle.yml": bindings.pack_digest(bindings.battle()),
            "scene_source": prepare.blueprint.digest({}),
            "atlas_regions": prepare.scene_bindings.ORIGINAL_ATLASES,
        }
        for name in ("template.yml", "assets.json"):
            self.inputs[name] = digest(self.root / name)
        self.inputs["prepare.py"] = digest(Path(prepare.__file__))
        for name in ("font", "bold", "label", "frame", "sound", "battle", "pvp"):
            (self.pack / name).write_text(name)

        def asset(name):
            return {name: {"sha256": digest(self.pack / name)}}

        scene = {
            "font": "font",
            "provenance": {"font_sha256": digest(self.pack / "font")},
            "hud": {"bold_font": "bold", "bold_font_sha256": digest(self.pack / "bold")},
            "presentation": {
                "fonts": {"label": {"path": "label", "sha256": digest(self.pack / "label")}}
            },
            "textures": asset("frame"),
            "audio": {"clips": asset("sound")},
        }
        (self.pack / "scene.json").write_text(json.dumps(scene))
        (self.pack / "battle_art.json").write_text(json.dumps({"textures": asset("battle")}))
        (self.pack / "pvp_art.json").write_text(json.dumps(asset("pvp")))
        (self.pack / "mission_ui.json").write_text("{}")
        prepare.write_animations(self.pack, {}, self.inputs, self.ipa_sha)
        self.marker = json.loads((self.pack / "build.json").read_bytes())

    def write_marker(self):
        (self.pack / "build.json").write_text(json.dumps(self.marker))

    def warm_import(self):
        """Exercise the importer with an empty archive and synthetic art writers."""
        ipa = self.root / "sample.ipa"
        with zipfile.ZipFile(ipa, "w"):
            pass
        sha = digest(ipa)
        manifest = self.root / "assets.json"
        manifest.write_text(json.dumps(self.manifest | {"ipa_sha256": sha}))
        self.marker["ipa_sha256"] = sha
        self.marker["inputs"]["assets.json"] = digest(manifest)
        for name in ("animations.py", "battle_art.py"):
            (self.root / name).write_text("new importer")
        self.write_marker()
        self.enterContext(patch.object(prepare, "load_approved", return_value=(None, {})))
        self.enterContext(patch.object(prepare, "build_animations", return_value={"new": True}))

        def art(pack, _bundle, _icon, _ranks):
            (pack / "pvp").write_text("updated")
            texture = {"pvp": {"sha256": digest(pack / "pvp")}}
            (pack / "pvp_art.json").write_text(json.dumps(texture))

        self.enterContext(patch.object(prepare, "write_pvp_art", side_effect=art))
        self.enterContext(patch.object(prepare, "write_battle_art"))
        return ipa

    def test_warm_import_publishes_verified_assets_once_and_keeps_scene_bytes(self):
        ipa = self.warm_import()
        scene = (self.pack / "scene.json").read_bytes()
        self.assertEqual(prepare._prepare_ipa(ipa, self.pack), self.pack)
        self.assertEqual((self.pack / "scene.json").read_bytes(), scene)
        self.assertEqual((self.pack / "pvp").read_text(), "updated")
        self.assertEqual(json.loads((self.pack / "ambient.json").read_bytes()), {"new": True})
        build.check_prepared(self.pack)
        with patch.object(prepare.shutil, "copytree") as copy:
            prepare._prepare_ipa(ipa, self.pack)
            copy.assert_not_called()
        self.assertEqual(list(self.pack.parent.iterdir()), [self.pack])

    def test_warm_import_failure_keeps_original_assets_and_allows_retry(self):
        ipa = self.warm_import()
        before = {f.name: f.read_bytes() for f in self.pack.iterdir()}

        def fail(staging, *_):
            self.assertEqual((staging / "pvp").read_text(), "updated")
            self.assertEqual((self.pack / "pvp").read_text(), "pvp")
            raise RuntimeError("interrupted battle art")

        def corrupt(staging, *_):
            (staging / "battle").write_text("invalid")

        def rewrite(staging, *_):
            (staging / "scene.json").write_text("{}")

        for writer, error, message in (
            (fail, RuntimeError, "interrupted battle art"),
            (corrupt, ValueError, "Invalid prepared asset: battle"),
            (rewrite, ValueError, "cosmetic refresh changed scene.json"),
        ):
            with self.subTest(writer=writer.__name__):
                with patch.object(prepare, "write_battle_art", side_effect=writer):
                    with self.assertRaisesRegex(error, message):
                        prepare._prepare_ipa(ipa, self.pack)
                self.assertEqual(before, {f.name: f.read_bytes() for f in self.pack.iterdir()})
                self.assertEqual(list(self.pack.parent.iterdir()), [self.pack])
                build.check_prepared(self.pack)
        prepare._prepare_ipa(ipa, self.pack)
        build.check_prepared(self.pack)

    def test_directory_switch_preserves_original_even_when_rollback_fails(self):
        ipa = self.warm_import()
        rename = Path.rename
        backup = self.pack.with_name(".pack.previous")
        for failures in ((1,), (2,), (2, 3)):
            calls = 0

            def fault(src, dst, failures=failures):
                nonlocal calls
                calls += 1
                if calls in failures:
                    raise OSError("rename failed")
                return rename(src, dst)

            with self.subTest(failures=failures):
                with patch.object(Path, "rename", fault), self.assertRaises(OSError):
                    prepare._prepare_ipa(ipa, self.pack)
                if 3 in failures:
                    self.assertFalse(self.pack.exists())
                    build.check_prepared(backup)
                    backup.rename(self.pack)
                self.assertEqual(list(self.pack.parent.iterdir()), [self.pack])
                self.assertEqual((self.pack / "pvp").read_text(), "pvp")
                build.check_prepared(self.pack)

    def test_failed_input_index_or_switch_keeps_both_previous_directories(self):
        ipa = self.warm_import()
        inputs = prepare.pack_inputs
        live = inputs.directory(self.pack)
        live.mkdir()
        (live / "index.json").write_text("previous")
        (live / "image").write_text("original")
        with zipfile.ZipFile(ipa, "a") as source:
            source.writestr("Payload/warzone.app/image", "candidate")
        self.enterContext(patch.object(inputs, "required", return_value={"image": None}))
        update = inputs.update
        rename = Path.rename

        def fail_index(root, name, content):
            if name == "index.json":
                self.assertEqual((root / "image").read_text(), "candidate")
                raise OSError("index interrupted")
            return update(root, name, content)

        def fail_switch(source, target):
            if target == live and source.name == "inputs":
                self.assertEqual((self.pack / "pvp").read_text(), "updated")
                raise OSError("input switch interrupted")
            return rename(source, target)

        with tempfile.TemporaryDirectory(dir=self.pack.parent) as tmp:
            staged = Path(tmp) / "pack"
            shutil.copytree(self.pack, staged)
            (staged / "pvp").write_text("updated")
            (staged / "pvp_art.json").write_text(
                json.dumps({"pvp": {"sha256": digest(staged / "pvp")}})
            )
            prepare.write_animations(staged, {}, self.inputs, self.ipa_sha)
            for fault in [
                patch.object(inputs, "update", fail_index),
                patch.object(Path, "rename", fail_switch),
            ]:
                with fault, self.assertRaisesRegex(OSError, "interrupted"):
                    prepare._publish_pack(staged, self.pack, ipa=ipa)
                self.assertEqual((self.pack / "pvp").read_text(), "pvp")
                self.assertEqual((live / "index.json").read_text(), "previous")
                self.assertEqual((live / "image").read_text(), "original")
                build.check_prepared(self.pack)
            prepare._publish_pack(staged, self.pack, ipa=ipa)
        self.assertEqual((self.pack / "pvp").read_text(), "updated")
        self.assertEqual((live / "image").read_text(), "candidate")
        self.assertEqual(
            json.loads((live / "index.json").read_bytes()), {"image": digest(live / "image")}
        )
        self.assertEqual(set(self.pack.parent.iterdir()), {self.pack, live})

    def test_existing_backup_blocks_switch(self):
        backup = self.pack.with_name(".pack.previous")
        backup.mkdir()
        with tempfile.TemporaryDirectory(dir=self.pack.parent) as tmp:
            staged = Path(tmp) / "pack"
            shutil.copytree(self.pack, staged)
            with self.assertRaises(FileExistsError):
                prepare._publish_pack(staged, self.pack)
            self.assertTrue(backup.is_dir())
            build.check_prepared(self.pack)

    def test_prepared_rejects_an_edited_mission_with_unchanged_art(self):
        self.blueprint.return_value = {"combat": {"missions": {"mission_1": {}}}}
        with self.assertRaisesRegex(SystemExit, "scene configuration"):
            build.check_prepared(self.pack)

    def test_valid_marker_does_not_hide_stale_terrain(self):
        self.terrain.verify.side_effect = ValueError("stale home map")
        with self.assertRaisesRegex(SystemExit, "stale home map"):
            build.check_prepared(self.pack)
        with self.assertRaisesRegex(ValueError, "stale home map"):
            prepare.verify(self.pack)

    def test_only_baked_settings_require_reimport_before_cargo(self):
        settings = bindings.battle()
        settings["tiles_per_second"] += 1
        with (
            patch.object(build, "ROOT", self.root),
            patch.object(bindings, "battle", return_value=settings),
            patch.object(build, "run") as run,
            patch.object(build, "prepare") as prepare,
        ):
            build.build(prepared=True)
            run.assert_called_once()
            run.reset_mock()
            settings["run_speed"] += 0.25
            with self.assertRaisesRegex(SystemExit, "battle.yml"):
                build.build(web=True, prepared=True)
            run.assert_not_called()
            prepare.assert_not_called()

    def test_missing_settings_require_a_fresh_import(self):
        for inputs in (None, {}, {"animations.py": "legacy"}, {"battle.yml": None}):
            self.marker["inputs"] = inputs
            self.write_marker()
            with self.subTest(inputs=inputs), self.assertRaisesRegex(SystemExit, "prepare.py"):
                build.check_prepared(self.pack)

    def test_invalid_metadata(self):
        (self.pack / "build.json").write_text("{")
        with self.assertRaisesRegex(SystemExit, "Invalid prepared pack build.json"):
            build.check_prepared(self.pack)

    def test_interrupted_reimport_does_not_pass_with_old_fingerprint(self):
        for stem in ("scene", "ambient", "mission_ui", "battle_art", "pvp_art"):
            path = self.pack / f"{stem}.json"
            original = path.read_bytes()
            path.write_text("changed")
            with self.subTest(path=path.name), self.assertRaisesRegex(SystemExit, path.name):
                build.check_prepared(self.pack)
            path.write_bytes(original)
            key = stem + "_sha256"
            expected = self.marker.pop(key)
            self.write_marker()
            with self.subTest(key=key), self.assertRaisesRegex(SystemExit, key):
                build.check_prepared(self.pack)
            self.marker[key] = expected
            self.write_marker()

    def test_files_referenced_by_scene_and_battle_art_are_verified(self):
        for name in ("font", "bold", "label", "frame", "sound", "battle", "pvp"):
            path = self.pack / name
            original = path.read_bytes()
            path.write_text("changed")
            with self.subTest(asset=name), self.assertRaisesRegex(SystemExit, name):
                build.check_prepared(self.pack)
            path.write_bytes(original)

    def test_application_icon_and_archive_only_files_are_mandatory(self):
        for name in ("app-icon.png", "fallback.ttf"):
            path = self.pack / name
            data = path.read_bytes()
            path.unlink()
            with self.subTest(missing=name), self.assertRaisesRegex(SystemExit, name):
                build.check_prepared(self.pack)
            path.write_bytes(b"corrupt")
            with self.subTest(corrupt=name), self.assertRaisesRegex(ValueError, name):
                prepare.verify(self.pack)
            path.write_bytes(data)
            self.assertIn(name, build.check_prepared(self.pack))

    def test_stale_blueprint_and_asset_manifest(self):
        for name in ("template.yml", "assets.json"):
            original = self.marker["inputs"].pop(name)
            self.write_marker()
            with self.subTest(missing=name), self.assertRaisesRegex(SystemExit, name):
                build.check_prepared(self.pack)
            self.marker["inputs"][name] = "stale"
            self.write_marker()
            with self.subTest(stale=name), self.assertRaisesRegex(SystemExit, name):
                build.check_prepared(self.pack)
            self.marker["inputs"][name] = original
        self.marker["ipa_sha256"] = "stale"
        self.write_marker()
        with self.assertRaisesRegex(SystemExit, "ipa_sha256"):
            build.check_prepared(self.pack)

    def test_stale_graphic_metadata_requires_fresh_media(self):
        for value in ("stale", None):
            if value is None:
                self.marker["inputs"].pop("atlas_regions")
            else:
                self.marker["inputs"]["atlas_regions"] = value
            self.write_marker()
            with self.assertRaisesRegex(SystemExit, "atlases"):
                build.check_prepared(self.pack)
        self.marker["inputs"]["atlas_regions"] = prepare.scene_bindings.ORIGINAL_ATLASES
        self.table.write_text("[sha256]")
        self.marker["flash"] = {"pc-cache.toml": digest(self.table)}
        for value in (None, "stale"):
            if value is not None:
                self.marker["flash"]["backgrounds.yml"] = value
            self.write_marker()
            with self.assertRaisesRegex(SystemExit, "backgrounds"):
                build.check_prepared(self.pack)

    def test_legacy_and_current_packs_require_matching_timelines_and_layouts(self):
        build.check_prepared(self.pack)
        self.tracks.return_value = "updated"
        with self.assertRaisesRegex(SystemExit, "timelines"):
            build.check_prepared(self.pack)
        self.tracks.return_value = prepare.scene_bindings.ORIGINAL_TIMELINES
        self.layouts.return_value = {"edit": True}
        with self.assertRaisesRegex(SystemExit, "layouts"):
            build.check_prepared(self.pack)
        current = self.marker["inputs"]
        current["timelines.py"] = "current"
        current["timelines"] = self.tracks.return_value
        current["mission_ui"] = prepare.scene_bindings.fingerprint(self.layouts.return_value)
        self.write_marker()
        build.check_prepared(self.pack)
        for key, label in (("timelines", "timelines"), ("mission_ui", "layouts")):
            expected = current.pop(key)
            self.write_marker()
            with self.subTest(missing=key), self.assertRaisesRegex(SystemExit, label):
                build.check_prepared(self.pack)
            current[key] = "stale"
            self.write_marker()
            with self.subTest(stale=key), self.assertRaisesRegex(SystemExit, label):
                build.check_prepared(self.pack)
            current[key] = expected

    def test_flash_manifest_only_required_for_flash_packs(self):
        # Neither the source IPA nor any SWF or palette manifest is present.
        build.check_prepared(self.pack)
        self.table.write_text("[sha256]")
        self.marker["flash"] = {
            "pc-cache.toml": digest(self.table),
            "backgrounds.yml": prepare.scene_bindings.ORIGINAL_BACKGROUND,
        }
        self.write_marker()
        build.check_prepared(self.pack)
        self.table.write_text("changed")
        with self.assertRaisesRegex(SystemExit, "pc-cache.toml"):
            build.check_prepared(self.pack)
        self.marker["flash"] = {}
        self.write_marker()
        with self.assertRaisesRegex(SystemExit, "pc-cache.toml"):
            build.check_prepared(self.pack)

    def test_legacy_ipa_pack_can_only_be_upgraded_before_reuse(self):
        scene = self.pack / "scene.json"
        original = scene.read_bytes()
        self.marker["inputs"]["prepare.py"] = "previous"
        self.marker.pop("scene_sha256")
        self.write_marker()
        prepare.verify(self.pack)
        with self.assertRaisesRegex(SystemExit, "scene_sha256"):
            build.check_prepared(self.pack)
        prepare.write_animations(self.pack, {}, self.inputs, self.ipa_sha)
        self.assertEqual(original, scene.read_bytes())
        build.check_prepared(self.pack)


if __name__ == "__main__":
    unittest.main()
