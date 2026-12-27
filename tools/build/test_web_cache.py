"""A shell release must not invalidate the unchanged game download."""

import fnmatch
import hashlib
import json
import os
import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import build
from web_cache import verify_distribution, version_distribution

IDENTITY = {"balance": "a" * 64, "contract": "b" * 64, "scene": "c" * 64}
WORKER = 'const CACHE="__BUILD_HASH__"; const FILES=__PRECACHE_FILES__;'


class WebCacheTests(unittest.TestCase):
    def test_published_loader_omits_packager_paths_and_keeps_dependency_ids_paired(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            runtime = root / "wasm32-unknown-emscripten/web"
            (runtime / "deps").mkdir(parents=True)
            package = runtime / "deps/warzone_app_client.data"
            package.write_bytes(b"assets")
            (runtime / "warzone_app_client.wasm").write_bytes(b"wasm")
            (runtime / "warzone-app-client.js").write_text(
                f"// include: {root}/tmp.js\n"
                f"var PACKAGE_NAME='{package}';\n"
                f"addRunDependency('datafile_{package}');\n"
                f"removeRunDependency('datafile_{package}');\n"
                f"// end include: {root}/tmp.js\n"
                "FS.mkdir('/home/web_user');\n"
            )
            with patch.object(build, "cargo_target_dir", return_value=root):
                build.copy_runtime(root)
            script = (root / "game.js").read_text()
            self.assertNotIn(str(root), script)
            self.assertIn("PACKAGE_NAME='game.data'", script)
            self.assertIn("addRunDependency('datafile_game.data')", script)
            self.assertIn("removeRunDependency('datafile_game.data')", script)
            self.assertIn("FS.mkdir('/home/web_user')", script)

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

    def test_asset_exclusions_only_invalidate_the_final_web_link(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "game with spaces"
            pack = root / "assets/pack"
            compiler = root / ".tools/emsdk/upstream/emscripten/emcc"
            compiler.parent.mkdir(parents=True)
            compiler.touch()
            pack.mkdir(parents=True)
            (pack / "new frame.png").write_bytes(b"fixture")
            (root / ".local/web-audio").mkdir(parents=True)
            with (
                patch.dict(os.environ, {"PATH": "/usr/bin"}, clear=True),
                patch.object(build, "ROOT", root),
                patch.object(build, "check_prepared", return_value={"new frame.png"}),
                patch.object(build, "prepare_web_audio", return_value=set()),
                patch.object(build, "replaced_web_textures", side_effect=[[], ["new frame.png"]]),
                patch.object(build, "publish"),
                patch.object(build, "run") as run,
            ):
                build.build(web=True, prepared=True)
                first = run.call_args
                build.build(web=True, prepared=True)
                second = run.call_args
            shared = first.kwargs["env"]["CARGO_ENCODED_RUSTFLAGS"]
            # cargo rustc cannot infer a package from our virtual workspace.
            package = first.args.index("--package")
            self.assertEqual(first.args[package + 1], "warzone-app-client")
            self.assertEqual(second.kwargs["env"]["CARGO_ENCODED_RUSTFLAGS"], shared)
            self.assertIn("-Cpanic=abort", shared)
            self.assertNotIn("-Clink-arg", shared)
            self.assertIn("rustc", first.args)
            args = first.args[first.args.index("--") + 1 :]
            self.assertIn(f"-Clink-arg={pack}@/assets", args)
            self.assertIn(f"-Clink-arg={root}/.local/bridge.o", args)
            self.assertIn("-Clink-arg=-sASYNCIFY=1", args)
            self.assertEqual(first.args, second.args[:-2])
            self.assertEqual(
                second.args[-2:], ("-Clink-arg=--exclude-file", f"-Clink-arg={pack}/new frame.png")
            )

    def test_conflicting_runtime_files_block_publication(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            runtime = root / "wasm32-unknown-emscripten/web"
            (runtime / "deps").mkdir(parents=True)
            js = runtime / "warzone-app-client.js"
            js.write_text("loader")
            (runtime / "deps/warzone_app_client.js").hardlink_to(js)
            (runtime / "warzone-app-client.wasm").write_bytes(b"old")
            (runtime / "deps/warzone_app_client.wasm").write_bytes(b"new")
            with (
                patch.object(build, "cargo_target_dir", return_value=root),
                self.assertRaisesRegex(RuntimeError, r"Conflicting Emscripten outputs: .*wasm"),
            ):
                build.copy_runtime(root)
            self.assertFalse((root / "game.wasm").exists())

    def test_native_and_web_use_the_selected_cargo_target_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dist = root / "dist"
            dist.mkdir()
            for name in ("target", "custom"):
                runtime = root / name / "wasm32-unknown-emscripten/web"
                (runtime / "deps").mkdir(parents=True)
                (runtime / "warzone-app-client.js").write_text(name)
                (runtime / "warzone_app_client.wasm").write_text(name)
                (runtime / "deps/warzone_app_client.data").write_text(name)
            for setting in (None, "custom", str(root / "custom")):
                env = {"CARGO_TARGET_DIR": setting} if setting else {}
                expected = "custom" if setting else "target"
                with (
                    self.subTest(setting=setting),
                    patch.dict(os.environ, env, clear=True),
                    patch.object(build, "ROOT", root),
                    patch.object(build, "prepare"),
                    patch.object(build, "run") as run,
                ):
                    self.assertEqual(build.build(), root / expected / "release/warzone-app-client")
                    self.assertEqual(
                        run.call_args.kwargs["env"]["CARGO_TARGET_DIR"], str(root / expected)
                    )
                    build.copy_runtime(dist)
                    for filename in build.GAME_FILES:
                        self.assertEqual((dist / filename).read_text(), expected)

    def distribution(self, root, *, title="Game", wasm=b"wasm-v1", soft_update=False, **identity):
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
            WORKER,
            soft_update=soft_update,
            identity=IDENTITY | identity,
        )
        return versions

    def test_release_verifier_rejects_mixed_files_without_repairing_them(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.distribution(root)
            release = json.loads((root / "version.json").read_bytes())
            (root / "unpublished.txt").write_text("ignored")
            verify_distribution(root, WORKER, release)
            for name in (
                "game.data",
                "game.wasm",
                "game.js",
                "app.js",
                "index.html",
                "logo.png",
                "sw.js",
                "warzone-cache.wzcache",
            ):
                with self.subTest(name=name):
                    path = root / name
                    good = path.read_bytes()
                    edited = good[:-1] + bytes([good[-1] ^ 1])
                    path.write_bytes(edited)
                    with self.assertRaises(ValueError):
                        verify_distribution(root, WORKER, release)
                    self.assertEqual(path.read_bytes(), edited)
                    path.write_bytes(good)
            verify_distribution(root, WORKER, release)

    def test_soft_update_must_follow_the_actual_published_chain(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.distribution(root)
            previous = json.loads((root / "version.json").read_bytes())
            self.distribution(root, title="Revised", soft_update=True)
            candidate = json.loads((root / "version.json").read_bytes())
            verify_distribution(root, WORKER, candidate, previous)
            with self.assertRaisesRegex(ValueError, "different published"):
                verify_distribution(root, WORKER, candidate, previous | {"build": "0" * 20})
            with self.assertRaisesRegex(ValueError, "mandatory update"):
                verify_distribution(root, WORKER, candidate, previous | {"scene": "0" * 64})
            # A required update intentionally drops all previous build IDs.
            verify_distribution(root, WORKER, candidate | {"compatible": []}, previous)

    def test_soft_update_cannot_cross_the_balance_boundary(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.distribution(root, balance="a" * 64)
            self.distribution(root, title="Compatible", soft_update=True, balance="a" * 64)
            manifest = (root / "version.json").read_bytes()
            self.assertEqual(json.loads(manifest)["balance"], "a" * 64)
            with self.assertRaisesRegex(ValueError, "mandatory update"):
                self.distribution(root, wasm=b"new", soft_update=True, balance="b" * 64)
            self.assertEqual((root / "version.json").read_bytes(), manifest)

    def test_soft_update_requires_same_scene_and_gameplay_even_for_older_manifests(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.distribution(root)
            self.distribution(root, wasm=b"ui-only", soft_update=True)
            probe = root / "version.json"
            original = json.loads(probe.read_bytes())
            for key in ("contract", "scene"):
                for value in (None, "d" * 64):
                    previous = original.copy()
                    if value is None:
                        del previous[key]
                    else:
                        previous[key] = value
                    probe.write_text(json.dumps(previous))
                    with self.assertRaisesRegex(ValueError, "mandatory update"):
                        self.distribution(root, soft_update=True)
                    self.assertEqual(json.loads(probe.read_text()), previous)

    def test_only_displaced_hashed_ipa_textures_are_excluded_from_web(self):
        with tempfile.TemporaryDirectory() as directory:
            pack = Path(directory) / "pack"
            layout = Path(directory) / "config/scene/snapshot/textures.json"
            layout.parent.mkdir(parents=True)
            pack.mkdir()
            removed, used, clip, dynamic = [f"assets/{x * 64}.png" for x in "abcd"]
            original = [removed, used, clip, "assets/menu.png"]
            for file, refs in [(layout, original), (pack / "scene.json", [used])]:
                scene = {"textures": dict.fromkeys(original + [dynamic]), "paths": refs}
                file.write_text(json.dumps(scene))
            (pack / "build.json").write_text('{"flash":{}}')
            (pack / "ambient.json").write_text(json.dumps({"texture": clip}))
            for name in ("mission_ui", "pvp_art", "battle_art"):
                (pack / (name + ".json")).write_text("{}")
            (pack / "backup.json").write_text(json.dumps({"texture": removed}))
            with patch.object(build, "ROOT", Path(directory)):
                self.assertEqual(build.replaced_web_textures(pack), [removed])
                (pack / "build.json").write_text("{}")
                self.assertEqual(build.replaced_web_textures(pack), [])

    def test_preload_excludes_every_unregistered_file_without_deleting_it(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "game[1]"
            for path, registered, backups in (
                (
                    "pack",
                    {"assets/static.png", "assets/fallback.ttf"},
                    {"notes.bak", "assets/*.png", "assets/old.1.png", "backup.json"},
                ),
                ("web-audio", {"sound.mp3"}, {"old.mp3", "extra/other.txt"}),
            ):
                folder = root / path
                for name in registered | backups:
                    file = folder / name
                    file.parent.mkdir(parents=True, exist_ok=True)
                    file.write_bytes(b"fixture")
                args = list(build.preload_args(folder, registered))
                self.assertEqual(args[::2], ["--exclude-file"] * len(backups))
                for name in registered | backups:
                    file = folder / name
                    excluded = any(fnmatch.fnmatch(str(file), pattern) for pattern in args[1::2])
                    self.assertEqual(excluded, name in backups)
                    self.assertEqual(file.read_bytes(), b"fixture")
                (folder / "link").symlink_to(root)
                with self.assertRaisesRegex(ValueError, "symlink"):
                    list(build.preload_args(folder, registered))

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
            probe.write_text(json.dumps({"build": first["build"], **IDENTITY}))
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

    def shell_fixture(self, directory):
        root = Path(directory)
        dist = root / "web/dist"
        dist.parent.mkdir()
        self.distribution(dist)
        worker = WORKER + "// updated service worker"
        (root / "web/sw.js").write_text(worker)

        def shell(staged, *, soft_update):
            (staged / "index.html").write_text(
                '<meta name="warzone-build" content="__CLIENT_BUILD__">'
            )
            (staged / "app.js").write_text("const manifest = __GAME_FILE_MANIFEST__;")
            version_distribution(staged, worker, identity=IDENTITY, soft_update=soft_update)

        self.enterContext(patch.object(build, "ROOT", root))
        self.enterContext(patch.object(build, "web_shell", shell))
        return dist, worker

    def test_shell_never_rehashes_missing_empty_or_modified_runtime_files(self):
        with tempfile.TemporaryDirectory() as directory:
            dist, _ = self.shell_fixture(directory)
            for name in build.GAME_FILES:
                path = dist / name
                original = path.read_bytes()
                for bad in (None, b"", b"!" + original[1:]):
                    if bad is None:
                        path.unlink()
                    else:
                        path.write_bytes(bad)
                    before = {p.name: p.read_bytes() for p in dist.iterdir()}
                    for soft in (True, False):
                        with self.subTest(name=name, bad=bad, soft=soft):
                            with self.assertRaisesRegex(ValueError, name):
                                build.publish(rebuild=False, soft_update=soft)
                            self.assertEqual(
                                before, {p.name: p.read_bytes() for p in dist.iterdir()}
                            )
                    path.write_bytes(original)

    def test_interruption_at_the_only_switch_leaves_one_complete_release(self):
        for after in (False, True):
            with self.subTest(after=after), tempfile.TemporaryDirectory() as directory:
                dist, worker = self.shell_fixture(directory)
                previous = json.loads((dist / "version.json").read_bytes())
                before = {p.name: p.read_bytes() for p in dist.iterdir()}
                exchange = build.exchange_directories

                def interrupt(staged, live, before=before, after=after, exchange=exchange):
                    self.assertEqual(before, {p.name: p.read_bytes() for p in live.iterdir()})
                    if after:
                        exchange(staged, live)
                    raise OSError("interrupted")

                with patch.object(build, "exchange_directories", interrupt):
                    with self.assertRaisesRegex(OSError, "interrupted"):
                        build.publish(rebuild=False, soft_update=True)
                release = json.loads((dist / "version.json").read_bytes())
                if after:
                    self.assertNotEqual(previous["build"], release["build"])
                    verify_distribution(dist, worker, release, previous)
                else:
                    self.assertEqual(before, {p.name: p.read_bytes() for p in dist.iterdir()})
                    verify_distribution(dist, WORKER, release)

    def test_publish_ignores_unrelated_files_from_the_last_release(self):
        with tempfile.TemporaryDirectory() as directory:
            dist, worker = self.shell_fixture(directory)
            mode = dist.stat().st_mode
            build.publish(rebuild=False)
            before = {name: (dist / name).read_bytes() for name in ["version.json", "sw.js"]}
            (dist / "old-video.webm").write_bytes(b"old")
            (dist / "base.mp4").write_bytes(b"retired")
            build.publish(rebuild=False, soft_update=True)
            for name, content in before.items():
                self.assertEqual((dist / name).read_bytes(), content)
            self.assertEqual((dist / "old-video.webm").read_bytes(), b"old")
            self.assertFalse((dist / "base.mp4").exists())
            self.assertEqual(dist.stat().st_mode, mode)
            verify_distribution(dist, worker, json.loads(before["version.json"]))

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
                root / "a",
                'const CACHE="__BUILD_HASH__"; const FILES=__PRECACHE_FILES__;',
                identity=IDENTITY,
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
