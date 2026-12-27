"""Verify the atlas handoff with synthetic archives and no external artwork."""

import hashlib
import json
import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

import animations
import atlas_regions
import battle_art
import timelines
from import_timelines import export_timelines


def sha(value):
    return hashlib.sha256(value).hexdigest()


def png(label):
    return b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" + struct.pack(">II", 20, 32) + label.encode()


def sprite(path):
    return (
        f'<TextureAtlas imagePath="{Path(path).name}.png">'
        '<SubTexture name="7" x="4" y="6" width="10" height="12" frameX="-1" frameY="-3"/>'
        '<SubTexture name="2" x="0" y="3" width="2" height="4"/>'
        "</TextureAtlas>\n"
    ).encode()


def clip(pose):
    symbols = {
        f"pilot_black_{layer}se_{pose}": {
            "frameRate": 20,
            "instId": "root",
            "frames": [{"children": [{"instId": "1", "imageFileName": "7.png"}]}],
        }
        for layer in ("", "shadow_")
    }
    return json.dumps({"symbols": symbols}).encode()


class RegionTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.ipa = self.root / "source.ipa"
        self.media = self.root / "pixels.ipa"
        self.tables = self.root / "tables"
        self.manifest_path = self.root / "manifest.json"
        self.idle = atlas_regions.unit_prefix("pilot", "black", "idle")
        self.building = atlas_regions.PREFIX + "animations/base/black/base_black_working"
        with ZipFile(self.ipa, "w") as original, ZipFile(self.media, "w") as media:
            for pose in (*atlas_regions.POSES, "working"):
                name = (
                    self.building
                    if pose == "working"
                    else atlas_regions.unit_prefix("pilot", "black", pose)
                )
                original.writestr(name + ".xml", sprite(name))
                original.writestr(name + ".json", clip(pose))
                for bundle in (original, media):
                    bundle.writestr(name + ".png", png(pose))
        self.manifest = {
            "ipa_sha256": sha(self.ipa.read_bytes()),
            "files": {"base": {"ipa": self.building + ".png", "sha256": sha(png("working"))}},
        }
        self.manifest_path.write_text(json.dumps(self.manifest))
        self.original = atlas_regions.import_catalog(self.ipa, self.manifest_path, self.tables)
        self.catalog = atlas_regions.load(self.tables)
        self.frames = self.root / "timelines"
        with ZipFile(self.ipa) as bundle:
            self.timeline_digest = export_timelines(bundle, self.catalog, self.frames)
        self.sources, digest = timelines.load(self.frames, self.catalog)
        self.assertEqual(self.timeline_digest, digest)

    def test_import_only_keeps_regions_and_reproduces_bytes(self):
        other = self.root / "second"
        self.assertEqual(
            atlas_regions.import_catalog(self.ipa, self.manifest_path, other), self.original
        )
        with self.assertRaises(FileExistsError):
            atlas_regions.import_catalog(self.ipa, self.manifest_path, self.tables)
        self.assertEqual(
            {p.name for p in other.iterdir()}, {f"{g}.json" for g in atlas_regions.GROUPS}
        )
        self.assertEqual(len(self.catalog), 5)
        table = self.catalog[self.idle]
        self.assertEqual(table.xml_sha256, sha(sprite(self.idle)))
        self.assertEqual(table.regions["2"]["frameY"], 0)
        self.assertEqual(table.regions["7"]["frameX"], -1)
        self.assertEqual(
            table.palette_xml_sha256, sha(sprite(self.idle).replace(b"_black_", b"_yellow_"))
        )
        with self.assertRaisesRegex(ValueError, "manifest"):
            atlas_regions.import_catalog(self.media, self.manifest_path, self.root / "wrong")

    def test_ambient_and_battle_require_only_the_pixels(self):
        scene = {
            "textures": {
                "pilot": {"sha256": sha(png("idle"))},
                "base": self.manifest["files"]["base"],
            },
            "combat": {
                "defs": {"1": {"group": "units", "model": "pilot"}},
                "sprites": {},
                "animations": {},
            },
        }
        config = {"portraits": {}, "unit_offset_y": 35, "run_speed": 1.5}
        (self.root / "assets").mkdir()
        with ZipFile(self.media) as media:
            ambient = animations.build(media, scene, self.manifest, 35, tracks=self.sources)
            battle = battle_art.build(media, scene, self.root, {}, config, sources=self.sources)
            self.assertEqual(len(battle["tracks"]), 4)
            self.assertEqual(ambient["sources"][self.idle + ".xml"], sha(sprite(self.idle)))
            self.assertEqual(ambient["sources"][self.idle + ".json"], sha(clip("idle")))
            self.assertEqual(ambient["sources"][self.building + ".xml"], sha(sprite(self.building)))
            idle = next(t for t in battle["tracks"] if t["pose"] == "idle")
            self.assertIn(idle["clip"], ambient["clips"])
            self.assertEqual(idle["clip"]["nodes"][1]["sprite"]["rect"], [1, 3, 10, 12])
            scene["textures"]["base"] = {"sha256": sha(png("idle"))}
            with self.assertRaisesRegex(ValueError, "scene texture"):
                animations.build(media, scene, self.manifest, 35, tracks=self.sources)

    def test_palette_manifest_still_authenticates_all_three_files(self):
        palettes = self.root / "unit_palettes"
        manifest = {"format": "warzone-approved-palettes-handoff-v1", "atlases": []}
        for pose in atlas_regions.POSES:
            prefix = atlas_regions.unit_prefix("pilot", "black", pose)
            files = {}
            for ext, raw in (("png", png("new")), ("json", clip(pose)), ("xml", sprite(prefix))):
                path = f"units/pilot/yellow/pilot_yellow_{pose}.{ext}"
                data = raw.replace(b"_black_", b"_yellow_")
                files[ext] = {"path": path, "sha256": sha(data)}
                if ext == "png":
                    (palettes / path).parent.mkdir(parents=True, exist_ok=True)
                    (palettes / path).write_bytes(data)
            manifest["atlases"].append(
                dict(
                    model="pilot",
                    unit_id=1,
                    pose=pose,
                    side="yellow",
                    width=20,
                    height=32,
                    files=files,
                )
            )
        path = palettes / "manifest.json"
        path.write_text(json.dumps(manifest))
        portraits = {"1": {"model": "pilot", "extra_palette": "yellow"}}
        with patch.object(battle_art, "__file__", str(self.root / "build/battle_art.py")):
            digest, approved = battle_art.load_approved(self.media, portraits, sources=self.sources)
            self.assertEqual(digest, sha(path.read_bytes()))
            self.assertEqual(
                approved["pilot", "yellow", "idle"][1]["pilot_yellow_se_idle"],
                self.sources[self.idle].symbols["pilot_black_se_idle"],
            )
            for ext, record in manifest["atlases"][0]["files"].items():
                saved = record["sha256"]
                record["sha256"] = "0" * 64
                path.write_text(json.dumps(manifest))
                with self.subTest(ext=ext), self.assertRaisesRegex(ValueError, "checksum"):
                    battle_art.load_approved(self.media, portraits, sources=self.sources)
                record["sha256"] = saved

    def test_timeline_fingerprint_requires_exact_atlas_coverage(self):
        other = self.root / "reimport"
        with ZipFile(self.ipa) as bundle:
            self.assertEqual(export_timelines(bundle, self.catalog, other), self.timeline_digest)
        path = self.frames / "units_idle.json"
        data = json.loads(path.read_bytes())
        row = data["timelines"][0]
        row["symbols"]["pilot_black_se_idle"]["fps"] = 12
        path.write_text(json.dumps(data))
        tables, digest = timelines.load(self.frames, self.catalog)
        self.assertNotEqual(digest, self.timeline_digest)
        self.assertEqual(tables[self.idle].symbols["pilot_black_se_idle"]["fps"], 12)
        for rows in (
            [],
            [row, row],
            [dict(row, path="../outside")],
            [dict(row, source_sha256="invalid")],
            [dict(row, palette_sha256=None)],
            [dict(row, symbols={})],
            [dict(row, symbols={"broken": {"fps": 8, "frames": [[["image", 0, 0, 100]]]}})],
        ):
            path.write_text(json.dumps(dict(data, timelines=rows)))
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                timelines.load(self.frames, self.catalog)

    def test_invalid_images_and_source_xml(self):
        with self.assertRaisesRegex(ValueError, "PNG"):
            atlas_regions.require(self.catalog, self.idle, png("different"))
        with self.assertRaisesRegex(ValueError, "Missing"):
            atlas_regions.require({}, self.idle, png("idle"))
        for xml in (
            sprite(self.idle).replace(b"idle.png", b"run.png"),
            sprite(self.idle).replace(b'name="7"', b'rotated="true" name="7"'),
        ):
            with self.assertRaises(ValueError):
                atlas_regions._extract(
                    self.idle[len(atlas_regions.PREFIX) :], xml, png("idle"), set()
                )

    def test_fingerprint_checks_every_table_without_source_media(self):
        path = self.tables / "units_idle.json"
        data = json.loads(path.read_bytes())
        row = data["atlases"][0]
        row["regions"][0][1] += 1
        path.write_text(json.dumps(data))
        self.assertNotEqual(atlas_regions.fingerprint(self.tables), self.original)
        for invalid in (
            dict(regions=[[7, 0, 0, 21, 1, 0, 0]]),
            dict(regions=[[7, 0, 0, 5, True, 0, 0]]),
            dict(regions=row["regions"] * 2),
            dict(path="../outside"),
            dict(xml_sha256="invalid"),
        ):
            path.write_text(json.dumps({**data, "atlases": [row | invalid]}))
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                atlas_regions.fingerprint(self.tables)
        path.write_text(json.dumps({**data, "atlases": [row, row]}))
        with self.assertRaisesRegex(ValueError, "Duplicate atlas"):
            atlas_regions.fingerprint(self.tables)

    def test_tracked_tables_validate_without_an_archive(self):
        self.assertEqual(len(atlas_regions.fingerprint()), 64)
        self.assertEqual(len(timelines.fingerprint()), 64)


if __name__ == "__main__":
    unittest.main()
