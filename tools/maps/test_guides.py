"""Quest links and saved battle tutorials, without an installed game pack."""

import unittest
from copy import deepcopy

import scene_source
from guides import CONFIG, compile_guides, navigation, pvp_tutorial, read, tutorial


class GuideTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.quests = read(CONFIG / "balance/shared/quests.yml")
        cls.bindings = read(CONFIG / "locales/bindings.yml")
        cls.links = read(CONFIG / "maps/quest_navigation.yml")
        cls.story = read(CONFIG / "maps/tutorial.yml")
        cls.pvp = read(CONFIG / "maps/pvp_tutorial.yml")

    def test_existing_progress_matches_tracked_layout(self):
        # Compare indices, controls and saved targets. Translations, arrows and
        # navigation flags can change without altering a saved continuation.
        compiled = compile_guides()
        layout = scene_source.load()

        def unpack(value):
            while isinstance(value, dict) and "$shared" in value:
                value = layout["shared"][value["$shared"]]
            return value

        def path(*keys):
            node = unpack(layout["root"])
            for key in keys:
                node = unpack(node[key])
            return node

        self.assertEqual(
            {key: len(unpack(rows)) for key, rows in path("quest_navigation", "exercises").items()},
            {key: len(rows) for key, rows in compiled["navigation"]["exercises"].items()},
        )
        for current, ref in zip(
            compiled["tutorial"], path("combat", "tutorial_steps"), strict=True
        ):
            previous = unpack(ref)
            for key in ("iD", "placeX", "placeY", "unitID", "andAction", "screen"):
                self.assertEqual(current.get(key, False), unpack(previous.get(key, False)), key)
            for key in ("text", "btnText"):
                self.assertEqual(bool(current.get(key)), bool(unpack(previous.get(key))), key)
        for current, ref in zip(compiled["pvp"], path("combat", "pvp", "steps"), strict=True):
            previous = unpack(ref)
            self.assertEqual(current["iD"], previous["iD"])
            self.assertEqual(current.get("actionID", 0), previous.get("actionID", 0))
            if current.get("actionID"):
                self.assertEqual(current["txtAction"], unpack(previous["txtAction"]))

    def test_navigation_by_exercise_kind(self):
        doc = deepcopy(self.links)
        name = "free_the_officer"
        doc["overrides"][name] = {"start_mission": {"button": False}}
        key = str(self.quests["ids"]["quests"][name])
        first = navigation(doc, self.quests)["exercises"][key]
        changed = deepcopy(self.quests)
        exercises = changed["quests"][name]["exercises"]
        exercises.reverse()
        self.assertNotEqual(first[0], first[1])
        self.assertEqual(navigation(doc, changed)["exercises"][key], first[::-1])
        exercises.append(exercises[-1])
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            navigation(doc, changed)

    def test_invalid_navigation(self):
        for name, changes in (
            ("missing", {}),
            ("troop_training", {"missing": {}}),
            ("troop_training", {"collect_entity": {"quick": 1}}),
            ("troop_training", {"collect_entity": {"unknown": True}}),
        ):
            with self.subTest(name=name, changes=changes), self.assertRaises(ValueError):
                navigation({**self.links, "overrides": {name: changes}}, self.quests)

    def test_dialogue_uses_locale_keys(self):
        changed = deepcopy(self.story)
        changed["steps"][0]["button"] = "common.ok"
        row = tutorial(changed, self.bindings)[0]
        self.assertEqual(row["btnText"], "#OK")
        self.assertTrue(row["text"].startswith("#"))
        pvp = pvp_tutorial(self.pvp, self.bindings)
        self.assertTrue(all(step["btnText"] == "#OK" for step in pvp))
        self.assertEqual(pvp[-1]["txtAction"], "show_placement;noanimation")

    def test_invalid_step(self):
        for index, changes in (
            (0, {"text": "dialogs.typo"}),
            (0, {"id": True}),
            (0, {"button": False}),
            (0, {"dark": 1}),
            (0, {"x": 12}),
            (2, {"unit": "first_guard"}),
            (3, {"camera_ms": 1500}),
            (3, {"y": 112}),
            (15, {"unit": "missing"}),
        ):
            with self.subTest(index=index, changes=changes), self.assertRaises(ValueError):
                changed = deepcopy(self.story)
                changed["steps"][index].update(changes)
                tutorial(changed, self.bindings)
        for camera in ("zone;noanimation", "scroll:oil_depots_camera", ""):
            with self.subTest(camera=camera), self.assertRaises(ValueError):
                changed = deepcopy(self.pvp)
                changed["steps"][3]["camera"] = camera
                pvp_tutorial(changed, self.bindings)
        for compile_steps, doc in ((tutorial, self.story), (pvp_tutorial, self.pvp)):
            with self.assertRaisesRegex(ValueError, "steps"):
                compile_steps({**doc, "steps": doc["steps"][:-1]}, self.bindings)


if __name__ == "__main__":
    unittest.main()
