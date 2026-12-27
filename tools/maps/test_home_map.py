"""Check home terrain against the tracked archive, without private artwork or saves."""

import json
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import blueprint
from home import CONFIG, read
from home_map import OFFSET, compile_map, water_mask
from saved_layout import review


def reference():
    scene = blueprint.load()
    return {
        "entities": [
            {
                k: row[k]
                for k in (
                    "uid",
                    "kind",
                    "type_id",
                    "x",
                    "y",
                    "direction",
                    "width",
                    "height",
                    "archived",
                )
            }
            for row in scene["entities"]
        ],
        "provenance": scene["provenance"],
        "world": {key: scene["world"][key] for key in ("grid_size", "water")},
    }


class HomeMapTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.water, cls.fixed, cls.home = (
            read(CONFIG / "maps" / name) for name in ("water.yml", "fixed.yml", "home.yml")
        )
        cls.terrain = compile_map(cls.water, cls.fixed, cls.home)
        cls.scene = reference()

    def test_import_reproduces_reference_even_with_wrong_source_positions(self):
        self.terrain.verify(self.scene)
        changed = deepcopy(self.scene)
        changed["world"]["water"] = []
        self.assertEqual(len(self.terrain.fixed), 516 + 3)
        for row in changed["entities"]:
            if row["uid"] in self.terrain.fixed:
                row.update(x=0, y=0)
                row["archived"].update(x=0, y=0)
        self.terrain.apply(changed)
        self.assertEqual(json.dumps(changed), json.dumps(self.scene))

    def test_mask_uses_x_first_and_includes_the_margin(self):
        mask = self.terrain.water
        self.assertEqual(sum(row.count("1") for row in mask), 5594)
        for x, y, expected in (
            (-10, 111, "1"),
            (-11, 111, "0"),
            (22, 67, "1"),
            (67, 22, "0"),
            (41, 56, "0"),
            (42, 56, "1"),
        ):
            self.assertEqual(mask[x + OFFSET][y + OFFSET], expected, (x, y))

    def test_water_requires_exact_non_overlapping_rectangles(self):
        rect = dict(x_from=-16, x_to=0, y_from=1, y_to=4)
        for changes in (
            dict(x_from=True),
            dict(y_to=112),
            dict(x_from=-17),
            dict(x_from=1),
            dict(y_from=5),
            dict(y=0),
        ):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                water_mask(dict(schema=1, water=[rect | changes]))
        with self.assertRaisesRegex(ValueError, "overlapping water"):
            water_mask(dict(schema=1, water=[rect, dict(rect, x_from=0)]))

    def test_otherwise_valid_move_requires_fresh_pack_and_updates_both_positions(self):
        fixed = deepcopy(self.fixed)
        field = fixed["crystal_fields"]["north_west"]
        field["x"] = 0
        field["y"] = 0
        candidate = compile_map(self.water, fixed, self.home)
        with self.assertRaisesRegex(ValueError, "fixed.yml"):
            candidate.verify(self.scene)
        fresh = deepcopy(self.scene)
        candidate.apply(fresh)
        candidate.verify(fresh)
        entry = next(r for r in fresh["entities"] if r["uid"] == field["uid"])
        self.assertEqual((entry["x"], entry["y"]), (0, 0))
        self.assertEqual((entry["archived"]["x"], entry["archived"]["y"]), (16, 16))
        entry["archived"]["y"] += 1
        with self.assertRaisesRegex(ValueError, "fixed.yml"):
            candidate.verify(fresh)

    def test_release_review_rejects_stale_geometry_before_fingerprinting(self):
        changed = deepcopy(self.water)
        changed["water"][0]["x_from"] += 1
        candidate = compile_map(changed, self.fixed, self.home)
        with tempfile.TemporaryDirectory() as folder:
            scene = Path(folder) / "scene.json"
            scene.write_text(json.dumps(self.scene))
            with self.assertRaisesRegex(ValueError, "water.yml"):
                review(scene, {}, terrain=candidate)

    def test_invalid_fixed_placements(self):
        for changes in (
            dict(x=False),
            dict(uid="bad"),
            dict(uid=self.home["buildings"]["tent"]["uid"]),
            dict(x=28, y=20),
            dict(x=41, y=21),
            dict(x=22, y=67),
            dict(y=112),
            dict(x=0, y=0, unexpected=True),
        ):
            fixed = deepcopy(self.fixed)
            fixed["obstacles"]["palm_1"][0].update(changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                compile_map(self.water, fixed, self.home)
        for changes in (dict(type="tent"), dict(x=-15), dict(x=42, y=54)):
            fixed = deepcopy(self.fixed)
            fixed["crystal_fields"]["north_west"].update(changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                compile_map(self.water, fixed, self.home)

    def test_bound_footprints_include_the_edge_of_the_headquarters(self):
        water = deepcopy(self.water)
        water["water"].append(dict(x_from=46, x_to=46, y_from=44, y_to=44))
        with self.assertRaisesRegex(ValueError, "footprint on water"):
            compile_map(water, self.fixed, self.home).verify(self.scene)
        home = deepcopy(self.home)
        home["units"]["left_trooper"].update(x=46, y=44)
        with self.assertRaisesRegex(ValueError, "Overlapping starter"):
            compile_map(self.water, self.fixed, home).verify(self.scene)

    def test_preserve_both_members_of_each_stack(self):
        for pair in self.home["stacked_obstacles"].values():
            fixed = deepcopy(self.fixed)
            for rows in fixed["obstacles"].values():
                rows[:] = [row for row in rows if row["uid"] != pair["hidden"]]
            with self.assertRaisesRegex(ValueError, "two known obstacles"):
                compile_map(self.water, fixed, self.home)
        home = deepcopy(self.home)
        home["stacked_obstacles"] = {}
        with self.assertRaisesRegex(ValueError, "overlapping home"):
            compile_map(self.water, self.fixed, home)

    def test_reject_broken_archive_bindings_before_modifying_the_scene(self):
        for cause in ("missing", "duplicate", "type", "shape", "archive"):
            scene = deepcopy(self.scene)
            row = scene["entities"][-1]
            if cause == "missing":
                scene["entities"].pop()
            elif cause == "duplicate":
                scene["entities"].append(row)
            elif cause == "type":
                row["type_id"] = row["archived"]["type"] = 1
            elif cause == "shape":
                row["width"] = 2
            else:
                row["archived"]["uid"] = "wrong"
            scene["world"]["water"] = []
            with self.subTest(cause=cause), self.assertRaises(ValueError):
                self.terrain.apply(scene)
            self.assertFalse(scene["world"]["water"])
