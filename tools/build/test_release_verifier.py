"""Deployment checks never contact a server or write the published web tree."""

import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import release

BUILD = "1" * 20
PUBLIC = {"balance": "a" * 64, "contract": "b" * 64, "scene": "c" * 64}
ALL = {**PUBLIC, "server": "d" * 64, "events": "e" * 64}


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.state = self.root / "private"
        self.catalog = self.root / "balance"
        self.catalog.mkdir()
        (self.catalog / "manifest.yml").write_text(
            f'---\nschema: 1\nshared: "{ALL["balance"]}"\nserver: "{ALL["server"]}"\n'
        )
        (self.catalog / "shared").mkdir()
        (self.catalog / "shared/prices.yml").write_text("---\nprice: 500\n")

    def test_only_successful_releases_advance_an_immutable_baseline(self):
        self.assertEqual(release.load_previous(self.state), (None, None))
        release.record(self.state, self.catalog, ALL)
        first, meta = release.load_previous(self.state)
        self.assertEqual(meta["server"], ALL["server"])
        release.record(self.state, self.catalog, ALL)
        self.assertEqual(release.load_previous(self.state), (first, meta))
        (self.catalog / "shared/prices.yml").write_text("---\nprice: 550\n")
        with patch.object(release.shutil, "copyfile", side_effect=OSError("interrupted")):
            with self.assertRaises(OSError):
                release.record(self.state, self.catalog, ALL)
        self.assertEqual(release.load_previous(self.state), (first, meta))
        release.record(self.state, self.catalog, ALL)
        second, _ = release.load_previous(self.state)
        self.assertNotEqual(first, second)
        self.assertIn("500", (first / "shared/prices.yml").read_text())
        self.assertIn("550", (second / "shared/prices.yml").read_text())
        (second / "shared/prices.yml").write_text("modified")
        with self.assertRaisesRegex(ValueError, "snapshot changed"):
            release.load_previous(self.state)

    def test_baselines_never_go_into_the_web_distribution_or_source(self):
        web = self.root / "dist"
        for state in (web / "private", self.catalog / "state"):
            with self.assertRaisesRegex(ValueError, "private release"):
                release.record(state, self.catalog, ALL, web)
            self.assertFalse(state.exists())

    def test_baseline_must_still_match_the_approved_input_and_its_release_identity(self):
        release.record(self.state, self.catalog, ALL)
        pointer = self.state / "current.json"
        published = pointer.read_bytes()
        tag = release.catalog_id(self.catalog)
        (self.catalog / "shared/prices.yml").write_text("---\nprice: 555\n")
        with self.assertRaisesRegex(ValueError, "changed during"):
            release.record(self.state, self.catalog, ALL, source_id=tag)
        self.assertEqual(pointer.read_bytes(), published)
        other = json.loads(published)
        other["server"] = "0" * 64
        pointer.write_text(json.dumps(other))
        with self.assertRaisesRegex(ValueError, "Balance snapshot.*server"):
            release.load_previous(self.state)

    def test_changes_to_shared_inputs_need_a_matched_pair(self):
        with patch.object(release.home_map, "load") as terrain:
            terrain.return_value.migrations = {}
            release.check_transition({"build": BUILD}, None, ALL, True)
            terrain.return_value.migrations = {"old": {}}
            with self.assertRaisesRegex(ValueError, "deployed map baseline"):
                release.check_transition({"build": BUILD}, None, ALL, True)
        with self.assertRaisesRegex(ValueError, "Missing previous catalog"):
            release.check_transition(PUBLIC, None, ALL, True)
        with self.assertRaisesRegex(ValueError, "different balance"):
            release.check_transition({"balance": "f" * 64}, None, ALL, True)
        for key in PUBLIC:
            new = ALL | {key: "f" * 64}
            release.check_transition(PUBLIC, ALL, new, True)
            with self.assertRaisesRegex(ValueError, "Partial deployment"):
                release.check_transition(PUBLIC, ALL, new, False)
            with self.assertRaisesRegex(ValueError, "Recorded release"):
                release.check_transition(PUBLIC, new, ALL, True)
        release.check_transition(PUBLIC, ALL, ALL | {"server": "f" * 64}, False)

    def test_partial_deployment_cannot_skip_the_published_manifest(self):
        changed = ALL | {"contract": "f" * 64}
        for previous in (None, ALL):
            with self.subTest(previous=bool(previous)):
                with self.assertRaisesRegex(ValueError, "--published"):
                    release.check_transition(None, previous, changed, False)
                with self.assertRaisesRegex(ValueError, "Partial deployment.*contract"):
                    release.check_transition(PUBLIC, previous, changed, False)
        release.check_transition(None, None, ALL, True)

    def test_local_checks_are_explicit_and_never_advance_the_release_state(self):
        for flag in ("--api", "--web"):
            argv = ["release.py", "--state", str(self.state), flag, str(self.root)]
            for extra in (
                [],
                ["--artifacts-only", "--published", "live"],
                ["--artifacts-only", "--record"],
            ):
                with (
                    self.subTest(flag=flag, extra=extra),
                    patch("sys.argv", argv + extra),
                    patch("sys.stderr", new_callable=io.StringIO) as errors,
                    patch.object(release, "candidate") as candidate,
                ):
                    with self.assertRaises(SystemExit):
                        release.main()
                    candidate.assert_not_called()
                    self.assertIn("--published", errors.getvalue())
            with (
                patch("sys.argv", [*argv, "--artifacts-only"]),
                patch("sys.stdout", new_callable=io.StringIO) as output,
                patch.object(release, "candidate", return_value=(ALL, {})),
                patch.object(release, "check_artifacts", return_value=None) as verify,
                patch.object(release, "check_transition") as transition,
            ):
                release.main()
                verify.assert_called_once()
                transition.assert_not_called()
                self.assertIn("compatibility unchecked", output.getvalue())
                self.assertFalse(self.state.exists())

    def test_web_manifest_wasm_api_and_approved_sources_must_all_agree(self):
        version = self.root / "version.json"
        version.write_text(json.dumps({**PUBLIC, "build": BUILD}))
        wasm = self.root / "game.wasm"
        wasm.write_bytes(b"".join(f"wz-{k}-{v}".encode() for k, v in PUBLIC.items()))
        api = self.root / "api"
        with patch.object(release.subprocess, "check_output") as run:
            run.return_value = json.dumps(ALL)
            release.check_artifacts(ALL, self.root, api, self.root)
            self.assertEqual(run.call_args.args[0], [api, "--release-info"])
            self.assertNotIn("WARZONE_DATABASE_URL", run.call_args.kwargs["env"])
            for key in ALL:
                run.return_value = json.dumps(ALL | {key: "f" * 64})
                with self.assertRaisesRegex(ValueError, f"API executable.*{key}"):
                    release.check_artifacts(ALL, self.root, api, self.root)
        wasm.write_bytes(wasm.read_bytes().replace(b"b" * 64, b"a" * 64))
        with self.assertRaisesRegex(ValueError, "WebAssembly.*contract"):
            release.check_artifacts(ALL, self.root, None, self.root)
        version.write_text(json.dumps({"build": int(BUILD)}))
        with self.assertRaisesRegex(ValueError, "Invalid web build"):
            release.web_release(version)
