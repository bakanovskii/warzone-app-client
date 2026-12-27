"""The gameplay fingerprint includes the effective outputs, including old receipts."""

import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import compatibility


class CompatibilityTests(unittest.TestCase):
    def test_all_shared_outputs_count_but_art_and_stale_outputs_do_not(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            for name in compatibility.SHARED_OUTPUTS:
                (out / name).write_bytes(b"rules")
            initial = compatibility.contract_digest(out)
            for name in ("motion.rs", "previous.json", "compatibility.rs"):
                (out / name).write_bytes(b"irrelevant")
            self.assertEqual(compatibility.contract_digest(out), initial)
            for name in compatibility.SHARED_OUTPUTS:
                (out / name).write_bytes(b"changed")
                self.assertNotEqual(compatibility.contract_digest(out), initial, name)
                (out / name).write_bytes(b"rules")
            with patch.object(compatibility, "GAMEPLAY_REVISION", 999):
                self.assertNotEqual(compatibility.contract_digest(out), initial)

    def test_evaluator_and_map_edits_change_compatibility_at_fixed_prices(self):
        source = Path(__file__).resolve().parents[2]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            out = root / "generated"
            for name in (
                "tools/maps",
                "tools/balance",
                "config/maps",
                "config/balance/shared",
                "config/balance/history",
            ):
                shutil.copytree(source / name, root / name)
            (root / "config/locales").mkdir()
            bindings = "config/locales/bindings.yml"
            shutil.copyfile(source / bindings, root / bindings)

            def generate(script, *args):
                subprocess.run(
                    [sys.executable, "-B", "tools/" + script, *args, "--out", str(out)],
                    cwd=root,
                    check=True,
                    stdout=subprocess.PIPE,
                )

            generate("balance/compile.py", "--scope", "shared")
            generate("maps/home.py")
            generate("maps/guides.py")
            before = compatibility.contract_digest(out)
            balance = (out / "tuning.rs").read_bytes()
            for filename, script, key, values in (
                ("home.yml", "home.py", "zoom", ("0.85", "0.86")),
                ("quest_navigation.yml", "guides.py", "quick", ("true", "false")),
            ):
                path = root / "config/maps" / filename
                original = path.read_text()
                path.write_text(original + "\n# formatting only\n")
                generate("maps/" + script)
                self.assertEqual(compatibility.contract_digest(out), before)
                match = re.search(rf"(?m)^  {key}: (\S+)", original)
                self.assertIsNotNone(match)
                value = values[1] if match[1] == values[0] else values[0]
                path.write_text(original[: match.start(1)] + value + original[match.end(1) :])
                generate("maps/" + script)
                self.assertNotEqual(compatibility.contract_digest(out), before, filename)
                self.assertEqual((out / "tuning.rs").read_bytes(), balance)
                path.write_text(original)
                generate("maps/" + script)

            # Keep all input tables, rule prices and map data unchanged.
            self.assertEqual(compatibility.contract_digest(out), before)
            compiler = root / "tools/balance/raid_rules.py"
            previous = (out / "raid_versions.rs").read_bytes()
            compiler.write_text(re.sub(r'("evaluator": )\d+', r"\g<1>999", compiler.read_text()))
            generate("balance/compile.py", "--scope", "shared")
            self.assertEqual((out / "tuning.rs").read_bytes(), balance)
            self.assertNotEqual((out / "raid_versions.rs").read_bytes(), previous)
            self.assertNotEqual(compatibility.contract_digest(out), before)

    def test_wasm_markers_must_be_unambiguous_and_complete(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "game.wasm"
            identity = {"balance": "a" * 64, "contract": "b" * 64, "scene": "c" * 64}
            markers = {k: f"wz-{k}-{v}".encode() for k, v in identity.items()}
            wasm = b"\x00".join(markers.values())
            path.write_bytes(wasm + wasm)
            self.assertEqual(compatibility.wasm_identity(path), identity)
            for name, marker in markers.items():
                for invalid in (
                    wasm.replace(marker, b""),
                    wasm + f"wz-{name}-".encode() + b"d" * 64,
                ):
                    path.write_bytes(invalid)
                    with self.assertRaisesRegex(ValueError, name):
                        compatibility.wasm_identity(path)
