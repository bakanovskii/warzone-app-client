"""Review a proposed map transition against the actual archived geometry."""

import json
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace

from compare_scenes import home_fingerprint
from home import CONFIG, read
from home_map import compile_map
from saved_layout import review
from test_compare_scenes import fixture
from test_home_map import reference


class MigrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.home, cls.water, cls.fixed = (
            read(CONFIG / "maps" / name) for name in ("home.yml", "water.yml", "fixed.yml")
        )
        cls.scene = reference()
        cls.item = cls.fixed["obstacles"]["palm_1"][0]

    def proposal(self):
        item = self.item
        return {
            "from_scene": "a" * 64,
            "obstacles": [
                dict(uid=item["uid"], from_x=0, from_y=0, to_x=item["x"], to_y=item["y"])
            ],
            "terrain": [dict(x=22, y=67, becomes="water")],
        }

    def build(self, row):
        return compile_map(
            self.water, self.fixed, self.home, {"schema": 1, "migrations": {"coast": row}}
        )

    def test_only_direct_sources_are_accepted_by_the_new_pack(self):
        row = self.proposal()
        terrain = self.build(row)
        fresh = deepcopy(self.scene)
        with self.assertRaisesRegex(ValueError, "migrations.yml"):
            terrain.verify(fresh)
        terrain.apply(fresh)
        terrain.verify(fresh)
        self.assertEqual(fresh["provenance"]["compatible_native_seeds"], [row["from_scene"]])
        fresh["provenance"]["compatible_native_seeds"].append("b" * 64)
        with self.assertRaisesRegex(ValueError, "migrations.yml"):
            terrain.verify(fresh)

    def test_empty_upgrade_section_cannot_override_cosmetic_compatibility(self):
        terrain = compile_map(self.water, self.fixed, self.home)
        fresh = deepcopy(self.scene)
        terrain.apply(fresh)
        fresh["provenance"]["home_migrations"] = {}
        with self.assertRaisesRegex(ValueError, "migrations.yml"):
            terrain.verify(fresh)

    def test_metadata_only_release_preserves_direct_paths_from_both_older_maps(self):
        guides = {"tutorial": [], "pvp": []}
        a = fixture()
        a.update(deepcopy(self.scene))
        a["world"]["catalog"] = {
            str(e["type_id"]): {k: e[k] for k in ("kind", "width", "height")} for e in a["entities"]
        }
        # A predates the move and the new patch of water in B.
        palm = next(e for e in a["entities"] if e["uid"] == self.item["uid"])
        palm.update(x=0, y=0)
        palm["archived"].update(x=16, y=16)
        mask = a["world"]["water"]
        mask[38] = mask[38][:83] + "0" + mask[38][84:]

        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "scene.json"

            def publish(scene, previous=None, terrain=None):
                path.write_text(json.dumps(scene))
                seed, layout = review(path, guides, previous, terrain=terrain)
                return {"scene": seed, "saved_layout": layout}

            first = publish(a)
            coast = dict(self.proposal(), from_scene=first["scene"])
            terrain_b = self.build(coast)
            b = deepcopy(a)
            terrain_b.apply(b)
            second = publish(b, first, terrain_b)
            c = deepcopy(b)
            c["textures"] = {"new_art": {}}
            with self.assertRaisesRegex(ValueError, "previous scene seed"):
                publish(c, second, terrain_b)
            alias = {"from_scene": second["scene"], "unchanged_home": home_fingerprint(b)}
            doc = {"schema": 1, "migrations": {"coast": coast, "art": alias}}
            terrain_c = compile_map(self.water, self.fixed, self.home, doc)
            terrain_c.apply(c)
            third = publish(c, second, terrain_c)
            self.assertEqual(publish(c, first, terrain_c), third)
            self.assertNotEqual(second["scene"], third["scene"])
            self.assertEqual(second["saved_layout"], third["saved_layout"])
            self.assertEqual(publish(c, third, terrain_c), third)
            self.assertEqual(
                c["provenance"]["compatible_native_seeds"],
                sorted([first["scene"], second["scene"]]),
            )
            # A matching home fingerprint never authorizes other map changes.
            c["combat"]["missions"]["tutorial_mission"]["triggers"].reverse()
            with self.assertRaisesRegex(ValueError, "missions"):
                publish(c, second, terrain_c)
            # Mislabeling a geometry transition as cosmetic still fails
            # against the actual deployed layout.
            with self.assertRaisesRegex(ValueError, "world.water"):
                alias_a = dict(alias, from_scene=first["scene"])
                wrong = self.build(alias_a)
                wrong.apply(b)
                publish(b, first, wrong)

    def test_unchanged_sources_cannot_hide_edits_or_keep_a_stale_fingerprint(self):
        alias = {"from_scene": "b" * 64, "unchanged_home": home_fingerprint(self.scene)}
        for row in (
            dict(alias, unchanged_home=True),
            dict(alias, unchanged_home="f" * 63),
            dict(alias, obstacles=[]),
            dict(alias, terrain=[]),
            dict(self.proposal(), obstacles=[], terrain=[]),
        ):
            with self.subTest(row=row), self.assertRaises(ValueError):
                self.build(row)
        duplicate = dict(alias, from_scene=self.proposal()["from_scene"])
        with self.assertRaisesRegex(ValueError, "duplicate source"):
            compile_map(
                self.water,
                self.fixed,
                self.home,
                {"schema": 1, "migrations": {"coast": self.proposal(), "art": duplicate}},
            )
        stale = self.build(dict(alias, unchanged_home="f" * 64))
        with self.assertRaisesRegex(ValueError, "unchanged_home"):
            stale.apply(deepcopy(self.scene))
        current = self.build(alias)
        fresh = deepcopy(self.scene)
        current.apply(fresh)
        fresh["entities"].reverse()
        current.verify(fresh)
        plan = fresh["provenance"]["home_migrations"][alias["from_scene"]]
        plan["version"] = True
        with self.assertRaisesRegex(ValueError, "migrations.yml"):
            current.verify(fresh)
        plan["version"] = 1
        changed = fresh["entities"][0]
        changed["direction"] = changed["archived"]["direction"] = changed["direction"] ^ 1
        with self.assertRaisesRegex(ValueError, "unchanged_home"):
            current.verify(fresh)

    def test_invalid_moves_are_rejected_before_publication(self):
        for changes in (
            dict(from_x=-17),
            dict(to_x=112),
            dict(uid="typo"),
            dict(from_x=True),
            dict(uid=self.home["stacked_obstacles"]["two_palms"]["visible"]),
            dict(from_x=self.item["x"], from_y=self.item["y"]),
        ):
            row = self.proposal()
            row["obstacles"][0].update(changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.build(row)
        for key in ("terrain", "obstacles"):
            row = self.proposal()
            row[key] *= 2
            with self.assertRaises(ValueError):
                self.build(row)
        row = self.proposal()
        row["terrain"][0]["becomes"] = "land"
        with self.assertRaises(ValueError):
            self.build(row)

    def test_release_allows_only_the_reviewed_difference(self):
        old = fixture()
        old["world"]["catalog"]["80"] = {"kind": "obstacles", "width": 1, "height": 1}
        uid = self.item["uid"]
        old["entities"].append(
            dict(
                uid=uid,
                kind="obstacles",
                type_id=80,
                width=1,
                height=1,
                direction=0,
                x=0,
                y=0,
                archived=dict(uid=uid, type=80, x=16, y=16, direction=0),
            )
        )
        guides = {"tutorial": [], "pvp": []}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "scene.json"
            path.write_text(json.dumps(old))
            before, layout = review(path, guides)
            baseline = {"scene": before, "saved_layout": layout}
            proposal = self.proposal()
            proposal["from_scene"] = before
            terrain = self.build(proposal)
            # Exercise the release comparator with a miniature scene. Full pack
            # identity checks are covered separately on the real blueprint.
            subset = SimpleNamespace(migrations=terrain.migrations, verify=lambda scene: None)
            changed = deepcopy(old)
            changed["provenance"] = {"compatible_native_seeds": [before]}
            x, y = self.item["x"], self.item["y"]
            changed["entities"][-1].update(x=x, y=y)
            changed["entities"][-1]["archived"].update(x=x + 16, y=y + 16)
            changed["world"]["water"][38] = "0" * 83 + "1" + "0" * 44
            path.write_text(json.dumps(changed))
            with self.assertRaisesRegex(ValueError, "Saved map layout changed"):
                review(path, guides, baseline)
            _, updated = review(path, guides, baseline, terrain=subset)
            self.assertNotEqual(updated["world.entities"], layout["world.entities"])
            self.assertNotEqual(updated["world.water"], layout["world.water"])
            changed["world"]["water"][39] = "1" + "0" * 127
            path.write_text(json.dumps(changed))
            with self.assertRaisesRegex(ValueError, "world.water"):
                review(path, guides, baseline, terrain=subset)
            changed["world"]["water"][39] = "0" * 128
            changed["combat"]["missions"]["tutorial_mission"]["triggers"].reverse()
            path.write_text(json.dumps(changed))
            with self.assertRaisesRegex(ValueError, "missions"):
                review(path, guides, baseline, terrain=subset)
