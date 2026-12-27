"""Pack-free checks for the home layout compiler."""

import unittest
from copy import deepcopy

from home import CONFIG, compile_home, read


class HomeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.doc = read(CONFIG / "maps/home.yml")

    def test_editable_layout(self):
        original = compile_home(self.doc)
        changed = deepcopy(self.doc)
        unit = changed["units"]["left_trooper"]
        unit["facing"] = "ne" if unit["facing"] != "ne" else "nw"
        self.assertNotEqual(compile_home(changed), original)

    def test_invalid_layout(self):
        cases = [
            ("schema", True),
            ("camera.zoom", 0.1),
            ("camera.x", True),
            ("units.left_trooper.uid", "typo"),
            ("units.left_trooper.type", "tent"),
            ("units.left_trooper.extra", 1),
            ("units.left_trooper.facing", "east"),
            ("buildings.tent.x", 112),
            ("buildings.tent.y", -17),
            ("stacked_obstacles.two_palms.hidden", self.doc["units"]["right_trooper"]["uid"]),
            ("units.left_trooper", {**self.doc["units"]["right_trooper"], "uid": "A" * 20}),
        ]
        for path, replacement in cases:
            with self.subTest(path=path):
                changed = deepcopy(self.doc)
                keys = path.split(".")
                row = changed
                for key in keys[:-1]:
                    row = row[key]
                row[keys[-1]] = replacement
                with self.assertRaises(ValueError):
                    compile_home(changed)
