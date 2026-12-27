"""Small synthetic maps exercise the report without reading any local game files."""

import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
from pathlib import Path

from compare_scenes import compare, differences, main, project
from saved_layout import fingerprints, layout_changes, review


def fixture():
    unit = {"id": 20, "uid": "soldier", "x": 4, "y": 2, "fraction": "enemy"}
    obstacle = {"id": 80, "uid": "tree", "x": 1.5, "y": 3}
    mission = {
        "mission": "tutorial_mission",
        "mission_id": 5000,
        "fractions": ["player", "enemy"],
        "entities": [unit],
        "obstacles": [obstacle],
        "fog": [16, 16, 8, 8],
        "locked": [None, [], [1, 3]],
        "map_data": [[19, 20, 7000], [20, 20, 7001]],
        "zones": [{"name": "landing", "x": 0, "y": 3, "w": 2, "h": 3, "type": 2}],
        "triggers": [
            {
                "id": "intro",
                "name": "start",
                "events": [{"name": "BattleInitialize", "data": {}}],
                "actions": [
                    {
                        "name": "ShowEntityAction",
                        "data": {
                            "mEid": "spawn",
                            "mEntityFilter": {"mSceneId": "spawn", "mItemId": 20},
                        },
                    }
                ],
                "conditions": [],
            },
            {
                "id": "goal",
                "name": "finish",
                "events": [
                    {
                        "name": "DestroyEntity",
                        "data": {
                            "mUnitFilter": {"mSceneId": "soldier", "mItemId": "{ANY}"},
                            "mZoneFilter": {"mZoneId": "landing"},
                        },
                    }
                ],
                "actions": [{"name": "Complete_Objective", "data": {"id": 1, "lang": "#intro"}}],
                "conditions": [],
            },
        ],
    }
    return {
        "format": "warzone-desktop-scene-v1",
        "projection": {"offset_x": 66, "offset_y": 46, "half_width": 62, "half_height": 32},
        "expansions": {"fog": [32, 26, 74, 68]},
        "progression": {"seed_preferences": {"expansionsMap": {"387": 1}}},
        "world": {
            "grid_size": 128,
            "water": ["0" * 128] * 128,
            "catalog": {"10": {"kind": "buildings", "width": 4, "height": 4}},
            "flash_rotations": [10],
        },
        "entities": [
            {
                "uid": "base",
                "kind": "buildings",
                "type_id": 10,
                "width": 4,
                "height": 4,
                "direction": 1048576,
                "x": 12,
                "y": 20,
                "archived": {"uid": "base", "type": 10, "x": 28, "y": 36, "direction": 1048576},
            }
        ],
        "combat": {
            "defs": {
                "20": {"group": "units", "width": 1, "height": 1},
                "80": {"group": "obstacles", "width": 1, "height": 1},
            },
            "missions": {"tutorial_mission": mission},
        },
    }


class CompareTests(unittest.TestCase):
    def setUp(self):
        self.original = fixture()
        self.changed = deepcopy(self.original)
        self.mission = self.changed["combat"]["missions"]["tutorial_mission"]

    def diff(self):
        old, issues = project(self.original)
        self.assertEqual(issues, [])
        new, issues = project(self.changed)
        self.assertEqual(issues, [])
        return differences(old, new, limit=1)

    def test_release_checks_map_shape_even_for_an_explicitly_compatible_seed(self):
        guides = {"tutorial": [], "pvp": []}
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "scene.json"
            path.write_text(json.dumps(self.original))
            seed, layout = review(path, guides)
            published = {"scene": seed, "saved_layout": layout}
            with self.assertRaisesRegex(ValueError, "map baseline"):
                review(path, guides, {"scene": seed})
            self.changed["textures"] = {"unrelated": {}}
            path.write_text(json.dumps(self.changed))
            with self.assertRaisesRegex(ValueError, "previous scene seed"):
                review(path, guides, published)
            self.changed["provenance"] = {"compatible_native_seeds": [seed]}
            path.write_text(json.dumps(self.changed))
            new_seed, new_layout = review(path, guides, published)
            self.assertNotEqual(new_seed, seed)
            self.assertEqual(new_layout, layout)
            self.changed["world"]["water"][17] = "1" + "0" * 127
            path.write_text(json.dumps(self.changed))
            with self.assertRaisesRegex(ValueError, "world.water"):
                review(path, guides, published)

    def test_release_checks_active_guide_targets_even_on_an_unchanged_scene(self):
        guides = {
            "tutorial": [{"iD": 1, "unitID": "soldier", "text": "first"}],
            "pvp": [{"iD": 2, "actionID": 1, "txtAction": "scroll:mine"}],
        }
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "scene.json"
            path.write_text(json.dumps(self.original))
            seed, layout = review(path, guides)
            published = {"scene": seed, "saved_layout": layout}
            guides["tutorial"][0].update(text="translated", useArrow=True)
            self.assertEqual(review(path, guides, published), (seed, layout))
            for kind, change in (
                ("tutorial", {"unitID": "other"}),
                ("tutorial", {"btnText": "ok"}),
                ("pvp", {"txtAction": "scroll:headquarters"}),
            ):
                edited = deepcopy(guides)
                edited[kind][0].update(change)
                with self.assertRaisesRegex(ValueError, "guides." + kind):
                    review(path, edited, published)

    def test_new_missions_and_types_leave_previously_saved_targets_unchanged(self):
        old, _ = project(self.original)
        self.changed["combat"]["defs"]["21"] = {"group": "units", "width": 1, "height": 1}
        extra = deepcopy(self.mission)
        extra.update(mission="bonus", mission_id=999)
        self.changed["combat"]["missions"]["bonus"] = extra
        new, issues = project(self.changed)
        self.assertEqual(issues, [])
        before, after = fingerprints(old), fingerprints(new)
        self.assertEqual(list(layout_changes(before, after)), [])
        self.assertIn("missions/bonus", list(layout_changes(after, before)))
        new["combat.defs"]["20"]["width"] += 1
        new["world.entities"]["extra"] = {}
        self.assertEqual(
            list(layout_changes(before, fingerprints(new))), ["combat.defs/20", "world.entities"]
        )

    def test_hash_matches_raw_bytes_and_visual_only_changes_still_need_review(self):
        with tempfile.TemporaryDirectory() as temp:
            pack = Path(temp)
            path = pack / "scene.json"
            original = json.dumps(self.original).encode()
            path.write_bytes(original)
            with redirect_stdout(io.StringIO()) as output:
                self.assertEqual(main([str(pack), str(path), "--json"]), 0)
            report = json.loads(output.getvalue())
            self.assertTrue(report["same_seed"])
            self.assertEqual(report["map_changes"], {})
            # Cross-language fixture for shared/src/world/migration.rs.
            self.assertEqual(
                report["base"]["home_sha256"],
                "410f2cb5da348ba3157a1c57c179f3dfc29f875a91f6f43ece3e024acfd453e5",
            )
            self.changed["textures"] = {"unrelated": {}}
            other = pack / "candidate.json"
            other.write_text(json.dumps(self.changed))
            report = compare(pack, other)
            self.assertFalse(report["same_seed"])
            self.assertEqual(report["map_changes"], {})
            self.assertEqual(report["base"]["home_sha256"], report["candidate"]["home_sha256"])
            with redirect_stdout(io.StringIO()):
                self.assertEqual(main([str(path), str(other)]), 1)
            self.assertEqual(path.read_bytes(), original)

    def test_world_masks_use_xy_minus_16_and_count_all_changes(self):
        self.changed["world"]["water"][17] = "0" * 19 + "11" + "0" * 107
        self.changed["expansions"]["fog"][0] += 1
        self.changed["progression"]["seed_preferences"]["expansionsMap"]["388"] = 1
        result = self.diff()
        self.assertEqual(result["world.water"]["added"], {"count": 2, "examples": ["1,3"]})
        self.assertIn("world", result)
        self.assertIn("world.starting_plots", result)

    def test_footprint_rotation_and_uid_replacement(self):
        building = self.changed["entities"][0]
        building["uid"] = building["archived"]["uid"] = "new"
        building["width"] = self.changed["world"]["catalog"]["10"]["width"] = 3
        self.changed["world"]["flash_rotations"] = []
        self.changed["combat"]["defs"]["20"]["height"] = 2
        result = self.diff()
        self.assertEqual(result["world.entities"]["removed"]["examples"], ["base"])
        self.assertEqual(result["world.entities"]["added"]["examples"], ["new"])
        self.assertIn("world.catalog", result)
        self.assertIn("combat.defs", result)
        self.assertIn("world.flash_rotations", result)

    def test_mission_geometry_and_half_open_locked_runs(self):
        self.mission["locked"][2] = [1, 2, 2, 3]
        self.mission["map_data"][1][2] = 7002
        self.assertEqual(self.diff(), {})
        self.mission["obstacles"][0]["x"] += 0.25
        self.mission["locked"][2] = [1, 2]
        self.mission["map_data"][0][2] = 7001
        self.mission["zones"][0]["h"] += 1
        self.mission["fog"][2] += 1
        result = self.diff()
        prefix = "missions.tutorial_mission."
        self.assertEqual(result[prefix + "water"]["removed"]["examples"], ["3,4"])
        self.assertEqual(result[prefix + "locked"]["removed"]["examples"], ["2,2"])
        self.assertIn(prefix + "zones", result)
        self.assertIn(prefix + "obstacles", result)
        self.assertIn("missions", result)

    def test_trigger_order_event_and_objective(self):
        self.mission["triggers"].reverse()
        result = self.diff()
        prefix = "missions.tutorial_mission."
        self.assertIn(prefix + "order", result)
        self.mission["triggers"][0]["actions"][0]["data"]["id"] = True
        result = self.diff()
        self.assertIn(prefix + "objectives", result)
        change = result[prefix + "triggers"]["changed"]["examples"][0]
        self.assertEqual(change["field"], "actions[0].data.id")
        self.assertEqual(change["key"], "goal")

    def test_broken_targets_and_archive_are_reported(self):
        self.changed["entities"][0]["archived"]["x"] -= 1
        self.mission["zones"] = []
        self.mission["entities"] = []
        self.mission["triggers"][0]["actions"][0]["data"]["mEntityFilter"]["mItemId"] = 404
        _, issues = project(self.changed)
        self.assertEqual(len(issues), 4)
        for field in ("mItemId 404", "mZoneId landing", "mSceneId soldier", "archived.x"):
            self.assertTrue(any(field in message for message in issues), field)

    def test_no_silent_overwrite_or_unbounded_locked_range(self):
        for section in ("entities", "obstacles", "triggers", "zones"):
            with self.subTest(section=section):
                self.mission[section].append(self.mission[section][0])
                with self.assertRaisesRegex(ValueError, "duplicate"):
                    project(self.changed)
                self.mission[section].pop()
        for runs in ([1], [1, 10**12], [4, 1]):
            self.mission["locked"] = [runs]
            with self.assertRaisesRegex(ValueError, "locked"):
                project(self.changed)

    def test_invalid_inputs_exit_two(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "scene.json"
            for value in ('{"format": 1, "format": 2}', "NaN", "{}", "{"):
                path.write_text(value)
                with redirect_stderr(io.StringIO()) as error:
                    self.assertEqual(main([str(path), str(path)]), 2)
                self.assertIn("invalid scene data", error.getvalue())


if __name__ == "__main__":
    unittest.main()
