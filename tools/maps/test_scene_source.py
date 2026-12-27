"""Contract for the immutable source scene and its cross-section references."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import blueprint
import scene_source


class SnapshotTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        base = Path(temp.name)
        self.template = base / "template.yml"
        self.template.write_text(
            "---\nschema: 1\nsections:\n  - header\n  - combat\ncombat:\n  - views\n"
        )
        self.fragments = base / "snapshot"
        self.fragments.mkdir()
        (self.fragments / "header.json").write_text('{"title":"Map","id":9}')
        (self.fragments / "views.json").write_text('{"sprites":[]}')
        (self.fragments / "shared.json").write_text("[]")

    def test_field_order_and_folder_membership(self):
        doc = scene_source.load(self.template)
        self.assertEqual(list(doc["root"]), ["title", "id", "combat"])
        self.assertEqual(doc["root"]["combat"], {"sprites": []})
        (self.fragments / "extra.json").write_text("{}")
        with self.assertRaisesRegex(ValueError, "must match"):
            scene_source.load(self.template)
        (self.fragments / "extra.json").unlink()
        (self.fragments / "views.json").unlink()
        with self.assertRaisesRegex(ValueError, "must match"):
            scene_source.load(self.template)

    def test_fragment_names_must_be_unique_and_local(self):
        template = self.template.read_text()
        for name in ("header", "shared", '"../outside"'):
            self.template.write_text(template.replace("views", name))
            with self.assertRaisesRegex(ValueError, "Invalid or duplicate"):
                scene_source.load(self.template)

    def test_duplicate_fields_and_malformed_pool(self):
        for name, value, reason in (
            ("header", '{"id":0,"id":1}', "Duplicate"),
            ("header", '{"combat":{}}', "overlapping"),
            ("shared", "{}", "shared"),
        ):
            path = self.fragments / f"{name}.json"
            before = path.read_text()
            path.write_text(value)
            with self.assertRaisesRegex(ValueError, reason):
                scene_source.load(self.template)
            path.write_text(before)

    def test_invalid_or_recursive_references_fail_before_scene_construction(self):
        for index in (-1, 1, False, "0"):
            with self.assertRaisesRegex(ValueError, "Invalid scene reference"):
                scene_source.resolve({"$shared": index}, ["text"])
        ref = {"$shared": 0}
        for pool, message in (([ref], "Cycle"), (["one", "two"], "Unused")):
            with patch.object(scene_source, "load", return_value={"root": ref, "shared": pool}):
                with self.assertRaisesRegex(ValueError, message):
                    blueprint.load()
