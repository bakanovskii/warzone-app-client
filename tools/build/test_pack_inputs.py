"""Rebuilding a prepared client must not require the private source archive."""

import json
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import build
import prepare
from prepare import pack_inputs as inputs


class PackInputsTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.pack = self.root / "sample"
        self.pack.mkdir()
        self.archive = self.root / "source.ipa"
        self.source = "audio/a.mp3"
        self.write_scene(self.source)
        with zipfile.ZipFile(self.archive, "w") as bundle:
            for name in inputs.required(self.pack):
                bundle.writestr("Payload/warzone.app/" + name, name.encode())
            bundle.writestr("Payload/warzone.app/data/configs/lang.xml", b"private")

    def install(self):
        prepare._publish_pack(self.pack, self.pack, ipa=self.archive)

    def write_scene(self, source):
        clip = {"source": source, "source_sha256": inputs.checksum(b"data/audio/a.mp3")}
        scene = {"audio": {"clips": {"a.pcm": clip}}}
        (self.pack / "scene.json").write_text(json.dumps(scene))

    def test_selective_import_and_offline_verification(self):
        self.install()
        root = inputs.directory(self.pack)
        self.archive.unlink()
        self.assertFalse((root / "data/configs/lang.xml").exists())
        self.assertFalse((root / inputs.LEGACY_LOADING).exists())
        self.assertEqual(list(self.pack.iterdir()), [self.pack / "scene.json"])
        inputs.verify(self.pack)
        build.prepare_web_audio(self.pack, self.root / "audio")
        self.assertEqual((self.root / "audio/a.mp3").read_bytes(), b"data/audio/a.mp3")
        (root / inputs.LEGACY_LOADING).write_text("tampered")
        with patch.object(build, "verify"), self.assertRaisesRegex(SystemExit, "progressscreen"):
            build.check_prepared(self.pack)

    def test_legacy_loading_file_is_verified_until_successful_reimport(self):
        self.install()
        root = inputs.directory(self.pack)
        path = root / inputs.LEGACY_LOADING
        index = root / "index.json"
        records = json.loads(index.read_bytes())
        path.write_bytes(b"old screen")
        records[inputs.LEGACY_LOADING] = inputs.checksum(path.read_bytes())
        index.write_text(json.dumps(records))
        inputs.verify(self.pack)
        path.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "progressscreen"):
            inputs.verify(self.pack)
        path.unlink()
        with self.assertRaises(FileNotFoundError):
            inputs.verify(self.pack)
        path.write_bytes(b"old screen")
        unrelated = root / path.name
        unrelated.write_bytes(b"preserve")
        self.install()
        inputs.verify(self.pack)
        self.assertNotIn(inputs.LEGACY_LOADING, json.loads(index.read_bytes()))
        self.assertFalse(path.exists())
        self.assertEqual(unrelated.read_bytes(), b"preserve")

    def test_missing_font_and_damaged_sound_can_be_reimported(self):
        self.install()
        root = inputs.directory(self.pack)
        filename = root / inputs.web_files()["candara.ttf"]
        filename.unlink()
        with self.assertRaises(FileNotFoundError):
            inputs.verify(self.pack)
        self.install()
        audio = root / "data" / self.source
        audio.write_bytes(b"bad")
        with self.assertRaisesRegex(ValueError, "audio"):
            inputs.verify(self.pack)
        self.install()
        inputs.verify(self.pack)

    def test_escaped_index_cannot_be_read_or_overwritten(self):
        root = inputs.directory(self.pack)
        root.mkdir()
        outside = self.root / "other.json"
        outside.write_text("unchanged")
        (root / "index.json").symlink_to(outside)
        with self.assertRaisesRegex(ValueError, "Unsafe compiler input"):
            self.install()
        with self.assertRaisesRegex(ValueError, "Unsafe compiler input"):
            inputs.verify(self.pack)
        self.assertEqual(outside.read_text(), "unchanged")

    def test_unsafe_source_is_rejected(self):
        for name in ("audio/../../a.mp3", "audio/other.png", "/audio/a.mp3"):
            self.write_scene(name)
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "audio source"):
                self.install()
