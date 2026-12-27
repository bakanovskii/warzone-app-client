"""The table and the IPA-only path are testable without distributing any art."""

import hashlib
import json
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import flash
import flash_icons
import import_flash
import prepare


class FlashPackTests(unittest.TestCase):
    def test_training_markers_keep_native_pixels_and_original_rectangles(self):
        ipa = prepare.ROOT / "warzone.ipa"
        if not ipa.is_file():
            self.skipTest("No local IPA")
        expected = {
            "unit": ("trooperl1", 23, 31),
            "commandos": ("scoutl1", 15, 26),
            "sniper": ("sniperl1", 26, 28),
            "jeep": ("jeep1", 29, 23),
            "bmp": ("bmp", 29, 22),
            "artillery": ("artillery", 28.5, 21),
            "tank": ("tank", 29.5, 29),
        }
        icons = "Payload/warzone.app/data/ui/icons/bc_gui_011_custom_quest_icon/exercises_x/"
        with tempfile.TemporaryDirectory() as tmp, zipfile.ZipFile(ipa) as bundle:
            pack = Path(tmp)
            (pack / "assets").mkdir()
            read = bundle.read

            def art_only(name):
                self.assertEqual(Path(name).suffix.lower(), ".png")
                return read(name)

            with patch.object(bundle, "read", side_effect=art_only):
                prepare.write_pvp_art(
                    pack,
                    bundle,
                    prepare.bindings.battle()["zombie_icon"],
                    prepare.ui_layouts.mission(prepare.scene_bindings.rank_icons()),
                )
            textures = json.loads((pack / "pvp_art.json").read_bytes())
            ui = json.loads((pack / "mission_ui.json").read_bytes())
            self.assertEqual(len([s for s in ui if s.startswith("pvp_rank_")]), 24)
            for key, (icon, width, height) in expected.items():
                badge, portrait = ui[f"world_ready_{key}"]["nodes"]
                self.assertEqual(badge["rect"], [-13.5, -32, 27, 29])
                self.assertEqual(portrait["rect"][2:], [width, height])
                texture = portrait["texture"]
                original = bundle.read(icons + f"bc_gui_011_custom_quest_icon_{icon}_i.png")
                self.assertEqual((pack / texture).read_bytes(), original)
                x, y, w, h = portrait["source"]
                self.assertLessEqual(x + w, textures[texture]["width"])
                self.assertLessEqual(y + h, textures[texture]["height"])
                self.assertGreater(min(w / width, h / height), 4)
            self.assertEqual(ui["world_ready_bmp"]["nodes"][1]["source"], [10, 10, 144, 110])

    def test_icon_aliases_preserve_partial_collections(self):
        symbol = flash_icons.symbol_for
        skills = {flash_icons.SKILLS}
        self.assertEqual(
            symbol("bcm_gui_icons_abilities_x2damage", skills),
            "bc_gui_063_ability_x2infantry_icon",
        )
        self.assertIsNone(symbol("bcm_gui_icons_abilities_knife", skills))
        self.assertIsNone(symbol("bcm_gui_icons_abilities_zombie", flash_icons.LIBRARIES))
        for item, prefix in [("ambulance_box", "022_upgrade"), ("bandage", "icons_001")]:
            name = f"bc_gui_icons_001_items_{item}"
            self.assertEqual(symbol(name, flash_icons.LIBRARIES), f"bc_gui_{prefix}_items_{item}")
            self.assertEqual(symbol(name, {flash_icons.ITEMS}), name)
        self.assertIsNone(symbol("bc_gui_020_map_icons_mission_i", flash_icons.LIBRARIES))

    def test_bookmark_and_iron_variants_require_the_matching_sources(self):
        symbol = flash_icons.symbol_for
        for key in ["bcm_gui_shop_tab7", "bcm_gui_shop_tab7_big"]:
            self.assertIsNone(symbol(key, {flash_icons.MAIN}))
            self.assertEqual(symbol(key, {flash_icons.SHOP}), "bc_gui_002_shop_bookmark_icon_items")
        gray = "bcm_gui_productionr_slot1_res_iron0_gray"
        self.assertIsNone(symbol(gray, {flash_icons.MAIN}))
        self.assertEqual(symbol(gray, {flash_icons.SHOP}), "bc_gui_001_hud_icon_iron")
        ability = "bcm_gui_shop_item_normal_ability_child4"
        self.assertIsNone(symbol(ability, {flash_icons.MAIN}))
        self.assertEqual(
            symbol(ability, {flash_icons.ABILITIES}), "bc_gui_icons_005_abilities_honor_icon"
        )
        files = {
            key: {"ipa": f"icons/{key}/bc_gui_026_iron_icon1.png"}
            for key in ("exercises", "quests", "shift")
        }
        scene = {"interface": {}, "textures": files}
        self.assertEqual(
            list(flash_icons.requests(None, scene, {flash_icons.MAIN}, files)),
            [("textures", "exercises", "bc_gui_icons_000_main_iron", "exercises")],
        )
        self.assertEqual(list(flash_icons.requests(None, scene, {flash_icons.SHOP}, files)), [])

    def test_partial_hit_effects_preserve_ipa_duration_and_missing_symbols(self):
        symbol = "sfx_003_sniper_bullet"
        filename = symbol + ".swf"
        ipa = {"fps": 12, "frames": [[]] * 13}
        scene = {"combat": {"hit_clips": {symbol: {"tracks": [ipa]}}}}
        battle = {"textures": {}}
        flash.hit_effects(None, scene, battle, {})
        self.assertNotIn("hit_clips", battle)
        with patch("flash_extract.extract") as extract, patch("flash.Art") as ctor:
            exporter = ctor.return_value
            exporter.symbol.return_value = (Path("frames"), 51)
            exporter.bounds = {(symbol, 51): (25, 24, -12, -60)}
            exporter.atlases.return_value = {symbol: {"frames": [[i] for i in range(25)]}}
            sources = {filename: Path(filename)}
            flash.hit_effects(None, scene, battle, sources)
            extract.assert_called_once_with(sources)
            exporter.atlases.assert_called_once_with(
                [(symbol, Path("frames"), 25, 1, 0, -12, -60, 24)], textures=battle["textures"]
            )
            self.assertEqual(set(battle["hit_clips"]), {symbol})
            frames = battle["hit_clips"][symbol]["frames"]
            self.assertEqual(len(frames), len(ipa["frames"]) * 2)
            self.assertEqual(frames[-2:], [[24], [24]])
            exporter.bounds = {(symbol, 51): (25, 30, -12, -60)}
            with self.assertRaisesRegex(ValueError, "Unexpected hit timeline"):
                flash.hit_effects(None, scene, battle, sources)

    def test_dialog_inputs_are_optional_but_still_verified(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source, out = root / "collection", root / "flash"
            source.mkdir()
            checksum = hashlib.sha256(b"fixture").hexdigest()
            table = root / "pc-cache.toml"
            table.write_text(
                f'[sha256]\n"base.swf" = "{checksum}"\n[optional_sha256]\n'
                f'"{flash.SPEED}" = "{checksum}"\n"{flash.CAPACITY}" = "{checksum}"\n'
            )
            (source / "base.swf").write_bytes(b"fixture")
            self.assertEqual(import_flash.collect(source, out, table), 1)
            (source / flash.SPEED).write_bytes(b"fixture")
            self.assertEqual(import_flash.collect(source, out, table), 2)
            battle = {}
            flash.production_dialogs(root, battle, flash.inputs(out, table)[1])
            self.assertNotIn("production_dialogs", battle)
            (out / flash.CAPACITY).write_bytes(b"invalid")
            with self.assertRaises(ValueError):
                flash.inputs(out, table)

    def test_hash_gate_rejects_missing_or_changed_sources(self):
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp)
            data = b"fixture"
            sha = hashlib.sha256(data).hexdigest()
            table = folder / "pc-cache.toml"
            table.write_text(f'[sha256]\n"file.swf" = "{sha}"\n')
            with self.assertRaises(ValueError):
                flash.inputs(folder, table)
            original = folder / "file.swf"
            original.write_bytes(data)
            self.assertEqual(flash.inputs(folder, table)[1], {"file.swf": original})
            original.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                flash.inputs(folder, table)

    def test_background_uses_archived_water_and_original_swf_projection(self):
        from flash_extract import background_inputs

        rule = flash.source_table(flash.TABLE)["map"]
        mask, params = background_inputs(rule)
        self.assertEqual(params, [7808, 784, 64, 32])
        self.assertEqual(
            hashlib.sha256(mask).hexdigest(),
            "dbce9851cb2040d58af9b01a2db69f4a24fed19862d202177cfe8a66e7032394",
        )
        for field in ("half_tile", "origin"):
            with self.assertRaisesRegex(ValueError, field):
                background_inputs({**rule, field: [64, False]})

    def test_collection_and_build_ignore_retired_game_configuration_files(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source, out = root / "collection", root / "flash"
            source.mkdir()
            checksum = hashlib.sha256(b"fixture").hexdigest()
            names = (
                "art.swf",
                "decor.xml",
                "buildings.xml",
                "defaultmap.json",
                "tutorial_mission.json",
            )
            table = root / "pc-cache.toml"
            table.write_text("[sha256]\n" + "".join(f'"{n}" = "{checksum}"\n' for n in names))
            for name in names:
                (source / name).write_bytes(b"fixture")
            self.assertEqual(import_flash.collect(source, out, table), 1)
            self.assertEqual(list(out.iterdir()), [out / "art.swf"])
            (out / "decor.xml").write_bytes(b"stale")
            self.assertEqual(flash.inputs(out, table)[1], {"art.swf": out / "art.swf"})

    def test_import_only_picks_verified_copies_and_never_replaces_files(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source, out = root / "collection", root / "flash"
            (source / "archive").mkdir(parents=True)
            data = b"fixture"
            (source / "asset.swf").write_bytes(b"wrong")
            table = root / "pc-cache.toml"
            table.write_text(f'[sha256]\n"asset.swf" = "{hashlib.sha256(data).hexdigest()}"\n')
            with self.assertRaises(ValueError):
                import_flash.collect(source, out, table)
            self.assertFalse(out.exists())
            (source / "archive/asset.swf").write_bytes(data)
            self.assertEqual(import_flash.collect(source, out, table), 1)
            self.assertEqual((out / "asset.swf").read_bytes(), data)
            (out / "asset.swf").write_bytes(b"local")
            with self.assertRaises(ValueError):
                import_flash.collect(source, out, table)
            self.assertEqual((out / "asset.swf").read_bytes(), b"local")

    def test_missing_folder_keeps_ipa_path_but_cannot_downgrade(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(prepare, "ROOT", Path(temp)):
            pack = Path(temp) / "pack"
            with patch.object(prepare, "_prepare_ipa", return_value=pack) as ipa:
                self.assertEqual(prepare.prepare(None, pack), pack)
                ipa.assert_called_once()
                pack.mkdir()
                (pack / "build.json").write_text('{"flash": {}}')
                with self.assertRaises(ValueError):
                    prepare.prepare(None, pack)
                ipa.assert_called_once()

    def test_working_alignment_moves_graph_once_and_all_mission_frames(self):
        def work():
            frames = [[dict(src=[0, 0, 8, 8], rect=[x, 1, 8, 8])] for x in (4, 5)]
            return {"normal": {"1": [dict(texture="lab", frames=frames)]}}

        working = {"1038": work(), "1501": work()}
        scene = dict(
            world=dict(working=working),
            combat=dict(defs={key: dict(animation="laboratory") for key in working}),
        )
        clip = dict(symbol="laboratory_sw_working", texture="lab", offset=[0, 2])
        flash.align_ipa_working(scene, [clip], {"laboratory": {"sw": [3.25, 0.3]}}, {"sw": 1})
        self.assertEqual(clip["offset"], [3.25, 2.3])
        for item in working.values():
            frames = item["normal"]["1"][0]["frames"]
            self.assertEqual(
                [frame[0]["rect"] for frame in frames], [[7.25, 1.3, 8, 8], [8.25, 1.3, 8, 8]]
            )

    def test_optional_pack_when_prepared(self):
        pack = flash.ROOT / "assets/pack"
        marker = pack / "build.json"
        inputs = json.loads(marker.read_bytes()).get("flash") if marker.is_file() else None
        if inputs is None:
            self.skipTest("No locally prepared Flash pack")
        scene = json.loads((pack / "scene.json").read_bytes())
        art = json.loads((pack / "battle_art.json").read_bytes())
        if {flash.READY_MARKS, flash.LEGACY_MARKS} <= inputs.keys():
            self.assertIn(art["ready_marks"]["idle"], art["textures"])
            for name in ("energy_full", "energy_small"):
                self.assertIn(art["inventory_art"][name], art["textures"])
        if {flash_icons.SHOP, flash.INVENTORY} <= inputs.keys():
            for name in ("panel", "arrows", "close", "stats", "deploy"):
                self.assertIn(art["inventory_art"][name], art["textures"])
        self.assertEqual("icons" in art, bool(flash_icons.LIBRARIES & inputs.keys()))
        if "icons" in art:
            icons = art["icons"]
            if flash_icons.QUESTS in inputs:
                self.assertEqual(len(icons["quests"]), 23)
                self.assertNotIn("21", icons["quests"])
                self.assertIn("131", icons["quests"])
                self.assertNotIn("bc_gui_011_custom_quest_icon_scoutL1", icons["exercises"])
            if flash_icons.RANKS in inputs or flash_icons.STRAPS in inputs:
                self.assertEqual(len(icons["ranks"]), 19)
            for old, new in icons["textures"].items():
                source, target = scene["textures"][old], art["textures"][new]
                for axis in ("width", "height"):
                    self.assertEqual(target[axis], 2 * source[axis])
                self.assertNotIn(new, scene["textures"])
                self.assertEqual(prepare.digest(pack / new), target["sha256"])
        self.assertEqual(
            "quest_marks" in art, flash.QUEST_MARKS in inputs or flash.QUEST_ARROW in inputs
        )
        if "quest_marks" in art:
            for kind, count in (("new", 60), ("progress", 24)):
                mark = art["quest_marks"][kind]
                self.assertEqual((mark["fps"], len(mark["frames"])), (24, count))
                meta = art["textures"][mark["texture"]]
                self.assertEqual(prepare.digest(pack / mark["texture"]), meta["sha256"])
                for (part,) in mark["frames"]:
                    x, y, w, h = part["src"]
                    self.assertEqual(part["rect"][2:], [w / 3, h / 3])
                    self.assertLessEqual(x + w, meta["width"])
                    self.assertLessEqual(y + h, meta["height"])
        impacts = art.get("hit_clips", {})
        self.assertEqual(set(impacts), {Path(k).stem for k in flash.HIT_CLIPS if k in inputs})
        for symbol, track in impacts.items():
            (ipa,) = scene["combat"]["hit_clips"][symbol]["tracks"]
            self.assertEqual(track["fps"], 24)
            self.assertEqual(len(track["frames"]), 2 * len(ipa["frames"]))
            meta = art["textures"][track["texture"]]
            self.assertEqual(prepare.digest(pack / track["texture"]), meta["sha256"])
            for (part,) in track["frames"]:
                x, y, w, h = part["src"]
                self.assertEqual(part["rect"][2:], [w, h])
                self.assertLessEqual(x + w, meta["width"])
                self.assertLessEqual(y + h, meta["height"])
        if {flash.CAPACITY, flash.SPEED} <= inputs.keys():
            dialogs = art["production_dialogs"]
            self.assertEqual(len(set(dialogs.values())), 18)
            for key, size in [
                ("capacity_loss", (1285, 760)),
                ("capacity_get", (504, 150)),
                ("capacity_cancel", (504, 150)),
                ("capacity_iron", (188, 137)),
                ("capacity_fuel", (98, 130)),
                ("speed_panel", (1326, 252)),
                ("speed_yes", (444, 150)),
                ("speed_no", (444, 150)),
            ]:
                meta = art["textures"][dialogs[key]]
                self.assertEqual((meta["width"], meta["height"]), size)
            for key in ("speed_factory", "speed_object", "speed_iron", "speed_oil"):
                meta = art["textures"][dialogs[key]]
                self.assertEqual((meta["width"], meta["height"]), (992, 788))
            for name in dialogs.values():
                self.assertEqual(prepare.digest(pack / name), art["textures"][name]["sha256"])
        # Both interfaces use the same static approach arrows from the IPA.
        tiles = scene["combat"]["selection"]["directions"]
        self.assertEqual(set(tiles), {"N", "NE", "E", "SE", "S", "SW", "W", "NW"})
        self.assertEqual(len({t["texture"] for t in tiles.values()}), 8)
        for t in tiles.values():
            self.assertEqual((t["fps"], len(t["frames"]), len(t["frames"][0])), (0, 1, 1))
            meta = scene["textures"][t["texture"]]
            self.assertEqual(prepare.digest(pack / t["texture"]), meta["sha256"])
        rings = dict(art["selection_rings"])
        marker = rings.pop("target")
        meta = art["textures"][marker]
        self.assertEqual((meta["width"], meta["height"]), (368, 184))
        self.assertEqual(prepare.digest(pack / marker), meta["sha256"])
        for keys, sizes in [
            (rings.pop("fire_area"), [(256, 128)] * 8),
            (rings.pop("placement"), [(259, 133)] * 2),
            (art["expansion_borders"], [(507, 254)] * 12),
        ]:
            self.assertEqual(len(set(keys)), len(sizes))
            for key, size in zip(keys, sizes, strict=True):
                meta = art["textures"][key]
                self.assertEqual((meta["width"], meta["height"]), size)
                self.assertEqual(prepare.digest(pack / key), meta["sha256"])
        self.assertEqual(set(rings), {"green", "yellow", "red", "blue"})
        self.assertEqual(len({name for row in rings.values() for name in row}), 16)
        for row in rings.values():
            self.assertEqual(len(row), 4)
            for name, size in zip(
                row, [(221, 112), (490, 247), (739, 371), (982, 492)], strict=True
            ):
                meta = art["textures"][name]
                self.assertEqual((meta["width"], meta["height"]), size)
                self.assertEqual(prepare.digest(pack / name), meta["sha256"])
        enemy = art["enemy_buildings"]
        self.assertEqual(set(enemy), {"1006", "1022", "1026", "1038", "1040", "1051"})
        # The original shared afterfight icons have their own untrimmed canvases.
        for key, size in [("1038", (72, 71)), ("1040", (72, 71)), ("1051", (84, 84))]:
            meta = art["textures"][enemy[key]]
            self.assertEqual((meta["width"], meta["height"]), size)
        for key, name in enemy.items():
            meta = art["textures"][name]
            self.assertLessEqual(max(meta["width"], meta["height"]), 96)
            self.assertNotEqual(name, scene["interface"]["building_thumbs"].get(key))
            self.assertEqual(prepare.digest(pack / name), meta["sha256"])
        items = scene["shop"]["items"]
        wire, fence = items["3001"], items["3002"]
        self.assertGreater(fence["order"] or fence["id"], wire["order"] or wire["id"])
        self.assertEqual(fence["cost"], {"playMoney": 300, "fuel": 25, "iron": 2})
        self.assertEqual(len(scene["world"]["fences"]["3002"]), 11)
        self.assertEqual(len(scene["world"]["catalog"]["3004"]["variants"]), 4)
        barrels = scene["world"]["catalog"]["3005"]["variants"]
        self.assertIn(3005, scene["world"]["flash_rotations"])
        self.assertEqual(len({layers[1]["texture"] for layers in barrels.values()}), 4)
        self.assertEqual(scene["ground_detail_layer"], 11705)
        for side in ["", "black/"]:
            for direction in ["se", "sw", "ne", "nw"]:
                tracks = scene["combat"]["animations"][f"building/1022/{side}{direction}/attack"]
                self.assertEqual(len(tracks[1]["frames"]), 23)
                self.assertEqual([t["fps"] for t in tracks], [30, 30])

        self.assertIn(
            "04ed8faf22af7034133922dddb0331e84133f5c5e4998cc6e964642da6153ea5",
            scene["provenance"]["compatible_native_seeds"],
        )
        world, combat = scene["world"], scene["combat"]
        directions = {"se": 1 << 20, "sw": 1 << 21, "ne": 1 << 22, "nw": 1 << 23}
        flags = {
            c["symbol"]: c
            for c in json.loads((pack / "ambient.json").read_bytes())["clips"]
            if c.get("replaces") and c["symbol"].startswith("bs_animations_001_barracks_")
        }
        self.assertEqual(len(flags), 8)
        self.assertEqual(len({c["texture"] for c in flags.values()}), 2)
        for symbol, clip in flags.items():
            side = "black/" if "_black_" in symbol else ""
            facing = symbol.split("_")[-2]
            old = combat["sprites"][f"1003/{side}{facing}/done"][2]
            self.assertEqual(clip["replaces"], old["texture"])
            self.assertEqual(clip["fps"], 30)
            self.assertIn(clip["texture"], art["textures"])
            self.assertNotIn(clip["texture"], scene["textures"])
            nodes = clip["nodes"]
            frames = nodes[clip["roots"][0]]["frames"]
            self.assertEqual(len(frames), 40)
            sprites = [nodes[i]["sprite"] for (i,) in frames]
            self.assertEqual(len({tuple(s["src"]) for s in sprites}), 40)
            self.assertTrue(all(s["rect"] == old["frames"][0][0]["rect"] for s in sprites))
        self.assertIn(
            "8d434bd4c1cb1f27ceb44f2cb7a32c17fed5101c10bfc1ca2e83af8f8d208550",
            scene["provenance"]["compatible_native_seeds"],
        )
        hospital = items["1051"]
        self.assertEqual(hospital["cost"], {"playMoney": 500, "fuel": 50})
        self.assertEqual(hospital["limits"], [{"level": 1, "count": 1}])
        self.assertEqual(combat["defs"]["1051"]["health"], 25)
        self.assertEqual([world["catalog"]["1051"][k] for k in ("width", "height")], [4, 4])
        self.assertIn(scene["interface"]["building_thumbs"]["1051"], scene["textures"])
        mid = items["1040"]
        self.assertEqual(mid["cost"], {"playMoney": 2500, "fuel": 500, "iron": 5})
        self.assertEqual(mid["limits"], [{"level": 1, "count": 1}])
        self.assertEqual((mid["min_level"], mid["unlock_price"], mid["tab"]), (8, 5, 2))
        self.assertEqual(scene["construction"]["buildings"]["1040"]["times"], {"1": 300})
        self.assertEqual(combat["defs"]["1040"]["health"], 50)
        self.assertEqual([world["catalog"]["1040"][k] for k in ("width", "height")], [3, 3])
        self.assertIn(scene["interface"]["building_thumbs"]["1040"], scene["textures"])
        tractor = scene["obstacles"]["tractor"]
        self.assertEqual((len(tractor["frames"]), tractor["fps"]), (142, 30))
        self.assertTrue(all(len(frame) == 1 for frame in tractor["frames"]))
        for key in ["1019", "1020", "1038", "1501"]:
            self.assertEqual(
                world["catalog"][key]["stages"]["0"], world["catalog"]["1005"]["stages"]["0"]
            )
            for side in ["", "black/"]:
                for name in directions:
                    path = f"/{side}{name}/damaged"
                    self.assertEqual(
                        combat["sprites"][key + path], combat["sprites"]["1005" + path]
                    )
        for mode, count in [("normal", 295), ("alternate", 296)]:
            work = world["working"]["1027"][mode]
            # Northern workers share an atlas but have different paths.
            self.assertEqual(len({tuple(t[0]["frames"][0][0]["rect"]) for t in work.values()}), 4)
            for value in directions.values():
                (track,) = work[str(value)]
                self.assertEqual((len(track["frames"]), track["fps"]), (count, 10))
        production = {
            "1027": 295,
            "1051": 100,
            "1005": 40,
            "1006": 80,
            "1502": 80,
            "1007": 15,
            "1010": 10,
        }
        for key in [
            "1003",
            "1034",
            "1500",
            "1016",
            "1035",
            "1000",
            "1021",
            "1036",
            "1040",
            *production,
        ]:
            self.assertIn(int(key), world["flash_rotations"])
            entry = world["catalog"][key]
            for variants in [entry["variants"], *entry["stages"].values()]:
                self.assertEqual(set(variants), {str(v) for v in directions.values()})
                self.assertTrue(all(variants.values()))
            for side in ["", "black/"]:
                bodies = set()
                for name, value in directions.items():
                    stem = f"{key}/{side}{name}/"
                    ready = combat["sprites"][stem + "done"]
                    bodies.add(ready[1]["texture"])
                    ruins = combat["sprites"][stem + "damaged"]
                    self.assertEqual(len(ruins), 1)
                    if key in ["1003", "1034", "1500"]:
                        self.assertEqual((len(ready[2]["frames"]), ready[2]["fps"]), (20, 15))
                    if key == "1000":
                        self.assertEqual(len(ready[2]["frames"]), 1 if name == "ne" else 75)
                        self.assertEqual((len(ready[3]["frames"]), ready[3]["fps"]), (20, 15))
                    if key == "1051" and not side:
                        self.assertEqual(len(ready[2]["frames"]), 75)
                    if key == "1040":
                        self.assertEqual((len(ready[2]["frames"]), ready[2]["fps"]), (40, 30))
                        if not side:
                            flag, *guards = world["working"][key]["normal"][str(value)]
                            self.assertEqual(flag, ready[2])
                            self.assertEqual(
                                [(len(g["frames"]), g["fps"]) for g in guards],
                                [] if name == "ne" else [(240, 30)],
                            )
                    if key == "1010":
                        self.assertEqual(len(ready), 3)
                    if not side and key in production:
                        (track,) = world["working"][key]["normal"][str(value)]
                        self.assertEqual(len(track["frames"]), production[key])
                        self.assertGreater(track["fps"], 0)
                    if not side:
                        self.assertEqual(ready, entry["variants"][str(value)])
                        self.assertEqual(ruins, entry["stages"]["0"][str(value)])
                    for view in combat["views"].values():
                        for state in ["done", "damaged"]:
                            if stem + state in view["sprites"]:
                                self.assertEqual(
                                    view["sprites"][stem + state], combat["sprites"][stem + state]
                                )
                self.assertEqual(len(bodies), 4)
        tent = next(e for e in scene["entities"] if e["type_id"] == 1003)
        self.assertEqual(
            tent["tracks"], world["catalog"]["1003"]["variants"][str(tent["direction"])]
        )

        # Static parts of the derrick appear in both layers. The four registered
        # origins below align the legs and tank rims throughout the pump cycle.
        origins = {"se": [-79, -50], "sw": [-71, -46], "ne": [-64, -60], "nw": [-63, -36]}
        for name, pos in origins.items():
            (pump,) = world["working"]["1007"]["normal"][str(directions[name])]
            for frame in pump["frames"]:
                self.assertEqual(frame[0]["rect"][:2], pos)
        for key, name, pos in [
            ("1010", "se", [-56, -93]),
            ("1010", "nw", [-27, -101]),
            ("1006", "se", [-49, -216]),
            ("1502", "se", [-49, -216]),
        ]:
            (track,) = world["working"][key]["normal"][str(directions[name])]
            self.assertEqual(track["frames"][0][0]["rect"][:2], pos)
