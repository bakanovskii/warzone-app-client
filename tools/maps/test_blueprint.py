"""Scene assembly must work with a clean checkout and no private media."""

import unittest
from copy import deepcopy

import blueprint
from home import CONFIG, read


class SceneSourceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scene = blueprint.load()

    def test_expansion_snapshot_uses_the_plot_registry_in_numeric_order(self):
        types, plots, _ = blueprint.reference_tables(CONFIG)
        expected = self.scene["expansions"]["available"]
        self.assertEqual(expected, sorted(plots.values()))
        reordered = dict(reversed(list(plots.items())))
        self.assertEqual(blueprint.geometry(CONFIG, types, reordered)["plots"], expected)
        with self.assertRaisesRegex(ValueError, "Duplicate plot ID"):
            blueprint.geometry(CONFIG, types, dict(plots, duplicate=expected[0]))
        for invalid in [True, 0, "49"]:
            with (
                self.subTest(invalid=invalid),
                self.assertRaisesRegex(ValueError, "Invalid plot ID"),
            ):
                blueprint.geometry(CONFIG, types, dict(plots, extra=invalid))

    def test_prepared_identity_covers_resolved_input(self):
        old = read(CONFIG / "scene/legacy/source.yml")
        current = {"template.yml": "new", "scene_source": old["resolved"]}
        original = {"layout.json": old["layout"]}
        self.assertTrue(blueprint.compatible(original, current))
        second = {"layout.json": old["assembled_layout"], "scene_source": old["resolved"]}
        self.assertTrue(blueprint.compatible(second, current))
        self.assertFalse(blueprint.compatible(second, dict(current, scene_source="edited")))
        self.assertTrue(blueprint.compatible(current, current))
        changed = dict(current, scene_source="edited")
        self.assertFalse(blueprint.compatible(current, changed))
        self.assertFalse(blueprint.compatible(original, changed))
        self.assertFalse(blueprint.compatible(dict(original, scene_source="unknown"), current))
        self.assertFalse(blueprint.compatible({"layout.json": "new"}, current))

    def test_prepared_campaign_must_match_even_with_same_projection(self):
        prepared = deepcopy(self.scene)
        blueprint.verify_map(self.scene, prepared)
        mission = next(m for m in prepared["combat"]["missions"].values() if m["triggers"])
        mission["triggers"].pop()
        with self.assertRaisesRegex(ValueError, "combat.missions"):
            blueprint.verify_map(self.scene, prepared)

    def test_invalid_run(self):
        run = dict(x=1, y=5, tile=1, length=2)
        self.assertEqual(blueprint.terrain([run], "map"), [[1, 5, 1], [1, 6, 1]])
        for bad in (dict(y=127), dict(length=0), dict(x=-1), dict(tile=True)):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "terrain run"):
                blueprint.terrain([run | bad], "map")
        with self.assertRaisesRegex(ValueError, "overlapping"):
            blueprint.terrain([run, dict(run, y=6)], "map")

    def test_locked_rectangles_preserve_empty_columns_and_exclusive_run_ends(self):
        fog = [16, 16, 4, 9]
        first = dict(x_from=1, x_to=2, y_from=0, y_to=2)
        last = dict(x_from=2, x_to=3, y_from=8, y_to=8)
        adjacent = dict(x_from=2, x_to=2, y_from=3, y_to=4)
        expected = [None, [0, 3], [0, 5, 8, 9], [8, 9]]
        for rows in ([first, last, adjacent], [adjacent, last, first]):
            self.assertEqual(blueprint.locked_columns(rows, fog, "map"), expected)
        self.assertEqual(blueprint.locked_columns([], fog, "map"), [])
        corner = dict(x_from=111, x_to=111, y_from=-16, y_to=-16)
        self.assertEqual(
            blueprint.locked_columns([corner], [127, 0, 1, 1], "map"),
            [None] * 111 + [[-16, -15]],
        )

    def test_locked_rectangles_reject_ambiguous_or_unreachable_cells(self):
        fog = [16, 16, 4, 9]
        rect = dict(x_from=1, x_to=2, y_from=0, y_to=2)
        for patch in (
            dict(x_from=False),
            dict(y_to=1.5),
            dict(x_from=3),
            dict(y_to=-1),
            dict(x_to=4),
            dict(y_to=9),
            dict(extra=0),
        ):
            with self.subTest(patch=patch), self.assertRaisesRegex(ValueError, "map.locked"):
                blueprint.locked_columns([rect | patch], fog, "map")
        for invalid in (None, [[0, 3]], [None], [rect, dict(rect, x_from=2, y_from=2)]):
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, "map.locked"):
                blueprint.locked_columns(invalid, fog, "map")
        # A shifted fog and a world boundary are independent checks.
        for shifted in ([18, 16, 4, 9], [16, 17, 4, 9], [16, 16, 4, True]):
            with self.subTest(fog=shifted), self.assertRaises(ValueError):
                blueprint.locked_columns([rect], shifted, "map")
        with self.assertRaisesRegex(ValueError, "map.locked"):
            blueprint.locked_columns([dict(rect, x_to=112)], [0, 0, 256, 256], "map")

    def test_published_locked_runs_keep_mission_cells_and_gaps(self):
        missions = self.scene["combat"]["missions"]
        rows = {key: m["locked"] for key, m in missions.items() if m["locked"]}
        self.assertEqual(set(rows), {"mission_7", "mission_zombie_1"})
        for key, size, runs, cells in (
            ("mission_7", 50, 83, 295),
            ("mission_zombie_1", 27, 54, 379),
        ):
            columns = rows[key]
            self.assertEqual(len(columns), size)
            spans = [
                (a, b)
                for column in columns
                if column
                for a, b in zip(column[::2], column[1::2], strict=True)
            ]
            self.assertEqual(len(spans), runs)
            self.assertEqual(sum(b - a for a, b in spans), cells)
        self.assertEqual(
            [x for x, c in enumerate(rows["mission_7"]) if c is None], [30, 35, 36, 37, 38]
        )
        self.assertEqual(rows["mission_7"][5], [0, 1, 8, 12])
        self.assertEqual(rows["mission_zombie_1"][-1], [0, 27])

    def test_unknown_trigger_or_text_binding(self):
        trigger = dict(id=1, name="trigger", actions=[], conditions=[], events=[])
        for group in ("actions", "conditions", "events"):
            invalid = trigger | {group: [{"name": "Bogus", "data": {}}]}
            with self.subTest(group=group), self.assertRaisesRegex(ValueError, "unsupported"):
                blueprint.validate_script("map", [invalid])
        for key in ("text_key", "source_text"):
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "Unknown scene"):
                blueprint.script([{key: "missing.key"}], {}, {}, {})

    def test_trigger_ids_resolve_without_rewriting_durations(self):
        def resolve(value):
            return blueprint.script(
                {"mItemId": value, "mDuration": 1000}, {}, {}, {"trooper": 2001}
            )

        self.assertEqual(resolve("trooper"), {"mItemId": 2001, "mDuration": 1000})
        self.assertEqual(resolve("{ANY}")["mItemId"], "{ANY}")
        for value in (2001, "unknown"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                resolve(value)
