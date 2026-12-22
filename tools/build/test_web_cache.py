"""A shell release must not invalidate the unchanged game download."""

import hashlib
import json
import os
import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import build
from web_cache import version_distribution


class WebCacheTests(unittest.TestCase):
    def test_build_uses_requested_cargo_jobs_and_defaults_to_one(self):
        for env, expected in [({}, "1"), ({"CARGO_BUILD_JOBS": "2"}, "2")]:
            with (
                self.subTest(env=env),
                patch.dict(os.environ, env, clear=True),
                patch.object(build, "prepare"),
                patch.object(build, "run") as run,
            ):
                build.build()
                self.assertEqual(run.call_args.kwargs["env"]["CARGO_BUILD_JOBS"], expected)

    def distribution(self, root, *, title="Game", wasm=b"wasm-v1", soft_update=False):
        root.mkdir(exist_ok=True)
        for name, data in {
            "game.data": b"unchanged-large-resource-package",
            "game.wasm": wasm,
            "game.js": b"runtime",
            "logo.png": b"logo",
            "update.js": b"update",
        }.items():
            (root / name).write_bytes(data)
        (root / "app.js").write_text(
            "const assets = __ASSET_VERSIONS__; const sizes = __GAME_FILE_SIZES__; const manifest = __GAME_FILE_MANIFEST__;"
        )
        (root / "style.css").write_text('body { background: url("logo.png?v=__WEB_BUILD__"); }')
        (root / "index.html").write_text(
            f"<title>{title}</title>"
            '<meta name="warzone-build" content="__CLIENT_BUILD__">'
            '<link href="style.css?v=__WEB_BUILD__">'
            '<script src="update.js?v=__WEB_BUILD__"></script>'
            '<script src="app.js?v=__WEB_BUILD__"></script>'
        )
        versions = version_distribution(
            root,
            'const CACHE="__BUILD_HASH__"; const FILES=__PRECACHE_FILES__;',
            soft_update=soft_update,
        )
        return versions

    def test_only_displaced_hashed_ipa_textures_are_excluded_from_web(self):
        with tempfile.TemporaryDirectory() as directory:
            pack = Path(directory) / "pack"
            base = pack.with_name(".pack-ipa")
            removed, used, clip, dynamic = [f"assets/{x * 64}.png" for x in "abcd"]
            original = [removed, used, clip, "assets/menu.png"]
            for folder, refs in [(base, original), (pack, [used])]:
                folder.mkdir()
                scene = {"textures": dict.fromkeys(original + [dynamic]), "paths": refs}
                (folder / "scene.json").write_text(json.dumps(scene))
            (pack / "build.json").write_text('{"flash":{}}')
            (pack / "ambient.json").write_text(json.dumps({"texture": clip}))
            self.assertEqual(build.replaced_web_textures(pack), [removed])
            (pack / "build.json").write_text("{}")
            self.assertEqual(build.replaced_web_textures(pack), [])

    def test_build_marker_matches_probe_and_worker_caches_the_stamped_page(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            versions = self.distribution(root)
            page = (root / "index.html").read_bytes()
            release = json.loads((root / "version.json").read_text())
            self.assertIn(f'content="{release["build"]}"', page.decode())
            self.assertIn(f"update.js?v={versions['update.js']}", page.decode())
            page_hash = hashlib.sha256(page).hexdigest()[:20]
            self.assertEqual(versions["index.html"], page_hash)
            self.assertIn(f"index.html?v={page_hash}", (root / "sw.js").read_text())

    def test_soft_releases_keep_only_builds_since_the_last_required_update(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            probe = root / "version.json"

            def release(title, *, soft=False):
                self.distribution(root, title=title, soft_update=soft)
                return json.loads(probe.read_text())

            first = release("A")
            self.assertEqual(first["compatible"], [])
            probe.write_text(json.dumps({"build": first["build"]}))
            second = release("B", soft=True)
            self.assertEqual(second["compatible"], [first["build"]])
            third = release("C", soft=True)
            self.assertEqual(third["compatible"], sorted([first["build"], second["build"]]))
            self.assertEqual(release("C", soft=True), third)
            fourth = release("D")
            self.assertEqual(fourth["compatible"], [])
            self.assertEqual(release("E", soft=True)["compatible"], [fourth["build"]])

    def test_soft_release_rejects_missing_or_malformed_build_identifiers(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for previous in [{}, {"build": ""}, {"build": "a" * 20, "compatible": ["*"]}]:
                with self.subTest(previous=previous):
                    (root / "version.json").write_text(json.dumps(previous))
                    with self.assertRaisesRegex(ValueError, "previous version.json"):
                        self.distribution(root, soft_update=True)

    def test_failed_shell_update_keeps_the_served_build_intact(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dist = root / "web/dist"
            dist.parent.mkdir()
            self.distribution(dist)
            before = {p.name: p.read_bytes() for p in dist.iterdir()}

            def interrupted(staged, *, soft_update):
                self.assertFalse(soft_update)
                (staged / "app.js").write_text("__ASSET_VERSIONS__")
                self.assertEqual((dist / "app.js").read_bytes(), before["app.js"])
                raise RuntimeError("interrupted")

            with patch.object(build, "ROOT", root), patch.object(build, "web_shell", interrupted):
                with self.assertRaisesRegex(RuntimeError, "interrupted"):
                    build.publish(rebuild=False)
            self.assertEqual(before, {p.name: p.read_bytes() for p in dist.iterdir()})

    def test_publish_ignores_unrelated_files_from_the_last_release(self):
        def shell(staged, *, soft_update):
            (staged / "index.html").write_text("<title>__CLIENT_BUILD__</title>")
            version_distribution(staged, "__PRECACHE_FILES__", soft_update=soft_update)

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dist = root / "web/dist"
            dist.mkdir(parents=True)
            for name in build.GAME_FILES:
                (dist / name).write_bytes(name.encode())
            with patch.object(build, "ROOT", root), patch.object(build, "web_shell", shell):
                build.publish(rebuild=False)
                before = {name: (dist / name).read_bytes() for name in ["version.json", "sw.js"]}
                (dist / "old-video.webm").write_bytes(b"old")
                (dist / "base.mp4").write_bytes(b"retired")
                build.publish(rebuild=False, soft_update=True)
                for name, content in before.items():
                    self.assertEqual((dist / name).read_bytes(), content)
                self.assertEqual((dist / "old-video.webm").read_bytes(), b"old")
                self.assertFalse((dist / "base.mp4").exists())

    def test_independent_resource_versions_and_recursive_references(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            before = self.distribution(root / "before")
            after = self.distribution(root / "after", title="New release", wasm=b"wasm-v2")
            self.assertEqual(before["game.data"], after["game.data"])
            self.assertEqual(before["style.css"], after["style.css"])
            self.assertNotEqual(before["game.wasm"], after["game.wasm"])
            self.assertNotEqual(before["app.js"], after["app.js"])
            self.assertNotEqual(before["index.html"], after["index.html"])
            self.assertNotEqual(
                (root / "before/version.json").read_bytes(),
                (root / "after/version.json").read_bytes(),
            )
            self.assertIn(after["game.data"], (root / "after/app.js").read_text())
            self.assertIn(
                f'"game.data": {(root / "after/game.data").stat().st_size}',
                (root / "after/app.js").read_text(),
            )
            self.assertIn(after["app.js"], (root / "after/index.html").read_text())
            self.assertIn(after["logo.png"], (root / "after/style.css").read_text())
            self.assertNotIn("__WEB_BUILD__", (root / "after/index.html").read_text())

    def test_same_inputs_produce_identical_worker_and_urls(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.assertEqual(self.distribution(root / "a"), self.distribution(root / "b"))
            self.assertEqual((root / "a/sw.js").read_bytes(), (root / "b/sw.js").read_bytes())
            manifest = json.loads((root / "a/version.json").read_text())
            self.assertEqual(len(manifest["build"]), 20)
            self.assertIn(manifest["build"], (root / "a/sw.js").read_text())
            self.assertEqual(
                (root / "a/version.json").read_bytes(), (root / "b/version.json").read_bytes()
            )

    def test_previous_generated_manifest_does_not_change_build_hash(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.distribution(root / "a")
            # Shell-only builds can leave a previous distribution's probe here.
            (root / "a/version.json").write_text('{"build":"obsolete"}')
            versions = version_distribution(
                root / "a", 'const CACHE="__BUILD_HASH__"; const FILES=__PRECACHE_FILES__;'
            )
            self.distribution(root / "b")
            self.assertNotIn("version.json", versions)
            self.assertEqual((root / "a/sw.js").read_bytes(), (root / "b/sw.js").read_bytes())
            self.assertEqual(
                (root / "a/version.json").read_bytes(), (root / "b/version.json").read_bytes()
            )

    def test_shareable_bundle_has_only_versioned_game_files_and_is_not_precached(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "dist"
            versions = self.distribution(root)
            data = (root / "warzone-cache.wzcache").read_bytes()
            self.assertEqual(data[:8], b"WZCACHE1")
            length = struct.unpack(">I", data[8:12])[0]
            entries = json.loads(data[12 : 12 + length])
            self.assertEqual([e["name"] for e in entries], ["game.data", "game.wasm", "game.js"])
            offset = 12 + length
            for entry in entries:
                content = data[offset : offset + entry["size"]]
                self.assertEqual(content, (root / entry["name"]).read_bytes())
                self.assertEqual(hashlib.sha256(content).hexdigest(), entry["sha256"])
                offset += entry["size"]
            self.assertEqual(offset, len(data))
            self.assertNotIn("warzone-cache.wzcache", versions)
            self.assertNotIn("warzone-cache.wzcache", (root / "sw.js").read_text())
            self.assertNotIn("__GAME_FILE_MANIFEST__", (root / "app.js").read_text())
