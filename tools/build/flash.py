"""Combine verified, locally supplied Flash exports with the IPA gameplay scene."""

import copy
import hashlib
import json
import struct
import subprocess
import tempfile
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TABLE = ROOT / "pc-cache.toml"


def inputs(folder, table=TABLE):
    cfg = tomllib.loads(table.read_text())
    sources = {}
    for name, checksum in cfg["sha256"].items():
        if Path(name).name != name or not name:
            raise ValueError(f"Expected a Flash source filename: {name}")
        path = folder / name
        if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != checksum:
            raise ValueError(f"Missing or mismatched Flash source: {path}")
        sources[name] = path
    return cfg, sources


def item(xml, rule):
    node = xml.find(f"item[@id='{rule['id']}']")
    if node is None or node.findtext("model") != rule["model"]:
        raise ValueError(f"Unexpected Flash model for {rule['id']}")
    return node


def cost(node):
    return {
        p.findtext("type"): int(p.findtext("count"))
        for p in node.findall("purchases/purchase/purchaseItem")
    }


def image(tool, *args, blob=None):
    return subprocess.check_output([tool, *args, "-strip", "PNG32:-"], timeout=60, input=blob)


class Art:
    def __init__(self, pack, scene, cache):
        self.pack = pack
        self.textures = scene["textures"]
        self.cache = cache
        self.bounds = {}
        self.idle_clips = []
        self.flag_textures = {}
        self.flag_atlases = {}
        for line in (cache / "bounds.txt").read_text().splitlines():
            file, tag, count, fps, x, y, *_ = line.split()
            self.bounds[Path(file).stem, int(tag)] = (
                int(count),
                float(fps),
                round(float(x)),
                round(float(y)),
            )

    def texture(self, data, *, textures=None):
        if not data.startswith(b"\x89PNG\r\n\x1a\n"):
            raise ValueError("Expected exported PNG")
        if textures is None:
            textures = self.textures
        w, h = struct.unpack_from(">II", data, 16)
        sha = hashlib.sha256(data).hexdigest()
        key = f"assets/{sha}.png"
        if key not in textures:
            (self.pack / key).write_bytes(data)
            textures[key] = dict(width=w, height=h, sha256=sha, sparrow_rgba4444=False)
        return key, w, h

    def symbol(self, name):
        (folder,) = (self.cache / "art").glob("DefineSprite_*_" + name)
        return folder, int(folder.name.split("_")[1])

    def icon(self, source, rule, offset=0, blob=None, *, align_base=False):
        w, h = rule["shop_size"]
        data = image(
            "convert",
            source,
            "-trim",
            "+repage",
            "-filter",
            "Lanczos",
            "-resize",
            f"{w}x{h}",
            "-unsharp",
            "0x0.95+0.65+0.02",
            "-gravity",
            "south" if align_base else "center",
            "-background",
            "none",
            "-extent",
            f"230x170+0{-offset:+}",
            blob=blob,
        )
        return self.texture(data)[0]

    def still(self, lib, suffix, frame):
        folder, tag = self.symbol(lib + "_" + suffix)
        _, _, x, y = self.bounds[lib, tag]
        key, w, h = self.texture((folder / f"{frame}.png").read_bytes())
        return dict(texture=key, fps=0, frames=[[dict(src=[0, 0, w, h], rect=[x, y, w, h])]])

    def pair(self, lib, direction, frame):
        return [self.still(lib, prefix + direction, frame) for prefix in ("shadow_", "")]

    def attack(self, lib, direction, shadow):
        _, tag = self.symbol(f"{lib}_{direction}_attack")
        _, _, x, y = self.bounds[lib, tag]
        count, fps, _, _ = self.bounds[lib, tag - 1]
        if count != 23 or fps <= 0:
            raise ValueError(f"Unexpected attack timeline: {lib}/{direction}")
        folder = self.cache / lib / f"DefineSprite_{tag - 1}"
        # Playback uses the longest track. A 0-fps shadow would extend this clip
        # to a second and loop the first seven frames of the attack.
        return [dict(shadow, fps=fps), self.timeline(folder, count, fps, x, y)]

    def flag(self, lib, direction, child):
        folder, tag = self.symbol(f"{lib}_{direction}_idle")
        count, _, x, y = self.bounds[lib, tag]
        full_count, _, _, _ = self.bounds[lib, child]
        if (count, full_count) != (20, 40):
            raise ValueError(f"Unexpected flag timeline: {lib}/{direction}")
        # Keep the serialized wrapper byte-identical for saves and reviewed bots.
        # Its child never resets at frame 20. Play all 40 frames in the same
        # 4/3 seconds as the mobile loop, retaining each wrapper's pole and scale.
        track = self.timeline(folder, count, 15, x, y)
        if lib not in self.flag_atlases:
            source = self.cache / lib / f"DefineSprite_{child}"
            self.flag_atlases[lib] = self.timeline(
                source, full_count, 30, 0, 0, textures=self.flag_textures
            )
        full = copy.deepcopy(self.flag_atlases[lib])
        for frame in full["frames"]:
            frame[0]["rect"] = track["frames"][0][0]["rect"]
        self.register_loop(f"{lib}_{direction}_idle", full, replaces=track["texture"])
        return track

    def register_loop(self, symbol, track, *, replaces=None, overlay_for=None):
        # The same clip graph backs the base, visits, localization and battle art.
        frames = [[i + 1] for i in range(len(track["frames"]))]
        nodes = [dict(kind="clip", pos=[0, 0], frames=frames)]
        nodes.extend(dict(kind="image", pos=[0, 0], sprite=f[0]) for f in track["frames"])
        self.idle_clips.append(
            dict(
                texture=track["texture"],
                symbol=symbol,
                fps=track["fps"],
                offset=[0, 0],
                roots=[0],
                nodes=nodes,
            )
        )
        if replaces is not None:
            self.idle_clips[-1]["replaces"] = replaces
        if overlay_for is not None:
            self.idle_clips[-1]["overlay_for"] = overlay_for
        return track

    def hospital_loops(self, rule, activities):
        # Two flags loop every 40 frames. Baking them into the 150-frame idle
        # timeline resets their phase ten frames early on every sixth second.
        lib = rule["clip"]
        jobs = []
        targets = {}
        for direction, staff in rule["staff"].items():
            prefix = f"{lib}_{direction}_"
            for action, (tag, x, y) in zip(("idle", "working"), staff, strict=True):
                symbol = prefix + action
                count, fps, _, _ = self.bounds[lib, tag]
                if (count, fps) != (150 if action == "idle" else 200, 25):
                    raise ValueError(f"Unexpected hospital staff timeline: {symbol}")
                folder = self.cache / lib / f"DefineSprite_{tag}"
                jobs.append((symbol, folder, count, 1, 0, x, y, fps))
                targets[symbol] = dict(replaces=activities[symbol]["texture"])
            folder, tag = self.symbol(prefix + "complete")
            count, fps, x, y = self.bounds[lib, tag]
            if (count, fps) != (40, 25):
                raise ValueError(f"Unexpected hospital flags: {direction}")
            jobs.append((prefix + "flags", folder, count, 1, 0, x, y, fps))
            targets[prefix + "flags"] = dict(overlay_for=activities[prefix + "idle"]["texture"])
        for name, track in self.atlases(jobs, textures=self.flag_textures).items():
            self.register_loop(name, track, **targets[name])
        return targets.keys()

    def activities(self, rules, directions):
        # Batch all atlases in one JVM. The input folder and tags come from
        # verified SWFs, never from untrusted names inside a saved profile.
        jobs = []
        for rule in rules:
            for side in ("", "_black"):
                for action in ("ambient", "friendly_idle", "production"):
                    if action not in rule or (side and action != "ambient"):
                        continue
                    lib = rule["clip"] + side
                    for direction in directions:
                        symbol = f"{lib}_{direction}_{rule[action]}"
                        folder, tag = self.symbol(symbol)
                        count, fps, x, y = self.bounds[lib, tag]
                        if child := rule.get("children", {}).get(direction):
                            if count != 1:
                                raise ValueError(f"Expected single frame wrapper: {symbol}")
                            folder = self.cache / lib / f"DefineSprite_{child}"
                            count, fps, _, _ = self.bounds[lib, child]
                        if action == "production":
                            dx, dy = rule.get("working_offsets", {}).get(direction, (0, 0))
                            x += dx
                            y += dy
                        if action == "ambient" and "ambient_frames" in rule:
                            count = rule["ambient_frames"]
                        # A single outer frame still has to replace the idle conveyor at work.
                        skip = rule.get("flag_height", 0)
                        if skip and direction == "ne":
                            count = 1  # only the flag moves in this view
                        if action == "production" and "worker_top" in rule:
                            if direction not in rule["worker_top"]:
                                continue
                            skip = rule["worker_top"][direction]
                        step = rule.get("stride", 1) if count > 1 else 1
                        if count % step:
                            raise ValueError(f"Incomplete loop: {symbol}")
                        jobs.append((symbol, folder, count, step, skip, x, y, fps / step))
        tracks = self.atlases(jobs)
        replaced = set()
        for rule in rules:
            if "staff" in rule:
                replaced.update(self.hospital_loops(rule, tracks))
        for symbol, track in tracks.items():
            if symbol not in replaced:
                self.register_loop(symbol, track)
        return tracks

    def atlases(self, jobs, *, textures=None):
        tracks = {}
        with tempfile.TemporaryDirectory(dir=self.pack) as temp:
            args = []
            outputs = []
            for symbol, folder, count, step, skip, x, y, fps in jobs:
                output = Path(temp) / str(len(outputs))
                args.extend([folder, output, str(count), str(step), str(skip)])
                outputs.append((symbol, output, x, y, fps))
            if args:
                subprocess.run(
                    [
                        "java",
                        "-Xmx384m",
                        "-Djava.awt.headless=true",
                        Path(__file__).with_name("FlashAtlas.java"),
                        *args,
                    ],
                    check=True,
                )
            for symbol, output, x, y, fps in outputs:
                key, _, _ = self.texture(output.with_suffix(".png").read_bytes(), textures=textures)
                frames = []
                for row in output.with_suffix(".txt").read_text().splitlines():
                    u, v, w, h, dx, dy = map(int, row.split())
                    frames.append([dict(src=[u, v, w, h], rect=[x + dx, y + dy, w, h])])
                tracks[symbol] = dict(texture=key, fps=fps, frames=frames)
        return tracks

    def headquarters_flag(self, rule, side, direction):
        lib = rule["clip"] + side
        index = int(bool(side))
        tag = rule["flag_tags"][index]
        _, parent = self.symbol(f"{lib}_{direction}_{rule['ambient']}")
        _, _, x, y = self.bounds[lib, parent]
        count, fps, _, _ = self.bounds[lib, tag]
        if count != 40 or fps != 30:
            raise ValueError("Unexpected headquarters flag timeline")
        folder = self.cache / lib / f"DefineSprite_{tag}"
        x += rule["flag_x"][direction][index]
        track = self.timeline(folder, count // 2, fps / 2, x, y, step=2)
        return self.register_loop(f"{lib}_{direction}_flag", track)

    def timeline(self, folder, count, fps, x, y, step=1, *, textures=None):
        rows = (count + 4) // 5
        data = image(
            "montage",
            *(folder / f"{i}.png" for i in range(1, count * step + 1, step)),
            "-tile",
            f"5x{rows}",
            "-geometry",
            "+0+0",
            "-background",
            "none",
        )
        key, w, h = self.texture(data, textures=textures)
        if w % 5 or h % rows:
            raise ValueError("Inconsistent sprite frame sizes")
        w //= 5
        h //= rows
        frames = [
            [dict(src=[(i % 5) * w, (i // 5) * h, w, h], rect=[x, y, w, h])] for i in range(count)
        ]
        return dict(texture=key, fps=fps, frames=frames)

    def fence_icon(self, rule, projection):
        # Join two native segments at the same spacing as on the base.
        dx, dy = (int(projection[k]) for k in ("half_width", "half_height"))
        args = ["-size", "240x200", "xc:none"]
        for layer in self.pair(rule["model"], "se", rule["shop_frame"]):
            for x, y in [(dx, 0), (0, dy)]:
                args.extend([self.pack / layer["texture"], "-geometry", f"+{x}+{y}", "-composite"])
        return self.icon("png:-", rule, offset=12, blob=image("convert", *args))


def terrain(scene, art, rule):
    proj = scene["projection"]
    x0, y0 = rule["origin"]
    sx = proj["half_width"] / rule["half_tile"][0]
    sy = proj["half_height"] / rule["half_tile"][1]
    folder = art.cache / "map"
    pages = {}
    tiles = []
    for row in (folder / "index.tsv").read_text().splitlines():
        page, x, y, n, u, v = map(int, row.split())
        if page not in pages:
            pages[page] = art.texture((folder / f"page{page}.png").read_bytes())[0]
        rect = [proj["offset_x"] + (u - x0) * sx, proj["offset_y"] + (v - y0) * sy, n * sx, n * sy]
        tiles.append(dict(texture=pages[page], src=[x, y, n, n], rect=rect))
    if not tiles:
        raise ValueError("No map tiles")
    fog = scene["terrain"][scene["ground_detail_layer"] :]
    scene.update(terrain=tiles + fog, ground_details=[], ground_detail_layer=len(tiles))


def oil_barrels(scene, art, rule, directions, decor):
    """Keep the original shop item. The IPA reuses SE for both north views."""
    item(decor, rule)
    key = str(rule["id"])
    world = scene["world"]
    entry = world["catalog"][key]
    if entry["kind"] != "decor" or scene["combat"]["defs"][key]["model"] != rule["model"]:
        raise ValueError(f"Unexpected barrel model for {key}")
    variants = {str(v): art.pair(rule["model"], k, 1) for k, v in directions.items()}
    entry["variants"] = variants
    world["flash_rotations"].append(rule["id"])
    for entity in scene["entities"]:
        if entity["type_id"] == rule["id"]:
            entity["tracks"] = variants[str(entity["direction"])]


def medicines(scene, art, rule, directions, decor):
    node = item(decor, rule)
    name = node.findtext("alias")
    model = rule["model"]
    key = str(rule["id"])
    variants = {str(v): art.pair(model, k, 1) for k, v in directions.items()}
    scene["world"]["catalog"][key] = dict(
        kind="decor", name=name, width=1.0, height=1.0, variants=variants
    )
    defs = scene["combat"]["defs"]
    defs[key] = dict(defs["3006"], alias=name, model=model)
    shop = scene["shop"]["items"]
    thumb = art.icon(art.symbol(model + "_shop")[0] / "1.png", rule)
    shop[key] = dict(
        shop[str(rule["reference"])],
        id=rule["id"],
        name=name,
        thumbnail=thumb,
        cost={"playMoney": rule["coins"]},
        unlock_price=2,
        unlock_points=[],
    )
    scene["lifecycle"]["prices"][key] = rule["coins"]
    scene["lifecycle"]["sales"][key] = rule["coins"] // 5


def fence(scene, art, rule, directions, decor, ipa_decor):
    node = item(decor, rule)
    ios = item(ipa_decor, rule)
    key = str(rule["id"])
    for field in ("health", "canPass", "width", "height", "smartConnectionId"):
        if node.findtext(field) != ios.findtext(field):
            raise ValueError(f"Fence mismatch: {field}")
    hp = int(node.findtext("health"))
    if scene["combat"]["defs"][key]["health"] != hp or node.findtext("canPass") != "0":
        raise ValueError("Unexpected IPA barrier rules")
    levels = [
        dict(level=int(p.findtext("id")), count=int(p.findtext("count")))
        for p in ios.findall("requirements/levelRestrictions/level")
    ]
    if rule["first_level"] < levels[0]["level"]:
        levels.insert(0, dict(level=rule["first_level"], count=levels[0]["count"]))
    variants = {str(i): art.pair(rule["model"], "se", j) for i, j in enumerate(rule["frames"], 1)}
    world = scene["world"]
    world["fences"][key] = variants
    world["catalog"][key]["variants"] = {str(v): variants["11"] for v in directions.values()}
    shop = scene["shop"]["items"]
    entry = shop[key] = copy.deepcopy(shop[str(rule["reference"])])
    entry.update(
        id=rule["id"],
        order=rule["shop_order"],
        name=node.findtext("alias"),
        cost=cost(node),
        thumbnail=art.fence_icon(rule, scene["projection"]),
        limits=levels,
        min_level=levels[0]["level"],
        unlock_price=int(node.findtext("unlock_price")),
        unlock_points=[],
    )
    entry["stats"]["health"] = hp


def cannon(scene, art, rule, directions, buildings):
    node = item(buildings, rule)
    model, clip = rule["model"], rule["clip"]
    if (clip, rule["sound"]) != (node.findtext("animation"), node.findtext("soundPreset")):
        raise ValueError("Unexpected cannon clip or sound")
    key, ref = str(rule["id"]), str(rule["reference"])
    name = node.findtext("alias")
    world, combat = scene["world"], scene["combat"]
    cat = dict(
        kind="buildings",
        name=name,
        width=1.0,
        height=1.0,
        variants={},
        stages={"0": {}, "1": {}, "2": {}},
    )
    world["catalog"][key] = cat
    world["hit_areas"][key] = world["hit_areas"][ref]
    for suffix, color in [("", ""), ("_black", "black/")]:
        lib = model + suffix
        for direction, value in directions.items():
            di = str(value)
            idle = art.pair(lib, direction, rule["ready"])
            ruins = [art.still(lib, "shadow_" + direction, rule["ruins"])]
            if not suffix:
                cat["variants"][di] = idle
                cat["stages"]["0"][di] = ruins
                for stage, n in enumerate(rule["construction"], 1):
                    cat["stages"][str(stage)][di] = art.pair(lib, direction, n)
            stem = f"{key}/{color}{direction}"
            combat["sprites"][stem + "/done"] = idle
            combat["sprites"][stem + "/damaged"] = ruins
            combat["animations"][f"building/{stem}/attack"] = art.attack(
                clip + suffix, direction, idle[0]
            )
    scene["interface"]["building_thumbs"][key] = art.texture(
        (art.symbol(model + "_thumb")[0] / "1.png").read_bytes()
    )[0]
    stats = {k: int(node.findtext(k)) for k in ("health", "attack", "distance")}
    combat["defs"][key] = dict(
        combat["defs"][ref],
        **stats,
        alias=name,
        model=model,
        animation=clip,
        endamage=node.findtext("endamageAnim"),
    )
    combat["hit_types"][key] = node.findtext("endamageAnim")
    combat["destroy_bonuses"][key] = [dict(kind="honor", item_id=0, count=25, probability=100)]
    shop = scene["shop"]["items"]
    limits = [
        dict(level=p["level"], count=max(1, p["count"] * rule["limit_percent"] // 100))
        for p in shop[ref]["limits"]
    ]
    common = dict(
        id=rule["id"],
        cost=cost(node),
        order=rule["shop_order"],
        min_level=shop[ref]["min_level"],
        limits=limits,
    )
    thumb = art.icon(art.cache / "bitmaps" / f"{rule['preview_bitmap']}.png", rule)
    shop[key] = dict(
        shop[ref],
        **common,
        name=name,
        thumbnail=thumb,
        unlock_price=0,
        unlock_points=[],
        stats=dict(shop[ref]["stats"], **stats),
    )
    build = scene["construction"]["buildings"]
    timers = {k: v for k, v in build[ref]["times"].items() if int(k) <= limits[-1]["count"]}
    rewards = [
        dict(kind=k, count=n, probability=100) for k, n in [("playMoney", 100), ("experience", 1)]
    ]
    build[key] = dict(build[ref], **common, times=timers, awards=rewards)
    money = common["cost"]["playMoney"]
    scene["lifecycle"]["sales"][key] = money // 5
    scene["lifecycle"]["repairs"][key] = scene["lifecycle"]["repairs"][ref]
    scene["lifecycle"]["prices"][key] = money
    scene["workshop"]["population"][key] = 0
    audio = scene["audio"]
    audio["units"][key] = rule["sound"]
    for events in [audio["events"], *audio["localized_events"].values()]:
        events[rule["sound"] + "/shoot"] = [
            dict(path=events[rule["shot"]][0]["path"], channel="building")
        ]
        events[rule["sound"] + "/click"] = events["defence_weapon/click"]


def hospital_badge(art, rule):
    # The window timeline includes mock counters and buttons. Only compose
    # its two emblem layers. The client draws live slots and timers.
    rim, tent = [
        art.cache / rule["window"] / f"DefineSprite_{i}" / "1.png" for i in rule["medallion"]
    ]
    return image(
        "convert",
        rim,
        "-background",
        "none",
        "-gravity",
        "center",
        "-resize",
        "136x136",
        "-extent",
        "150x150",
        tent,
        "-composite",
    )


def support_building(scene, art, rule, buildings):
    node = item(buildings, rule)
    kind = "administrative" if "shop_variant" in rule else "hospital"
    if node.findtext("animation") != rule["clip"] or node.findtext("eBuildingType") != kind:
        raise ValueError(f"Unexpected {kind} definition")
    key = str(rule["id"])
    name = node.findtext("alias")
    width, height, health = (int(node.findtext(k)) for k in ("width", "height", "health"))
    scene["world"]["catalog"][key] = dict(
        kind="buildings",
        name=name,
        width=width,
        height=height,
        variants={},
        stages={"0": {}, "1": {}, "2": {}},
    )
    scene["world"]["working"][key] = dict(normal={}, alternate={})
    combat = scene["combat"]
    combat["defs"][key] = dict(
        group="buildings",
        alias=name,
        model=rule["model"],
        animation=rule["clip"],
        width=width,
        height=height,
        health=health,
        attack=0,
        distance=0,
        speed=0,
        heavy=False,
        ability=0,
        endamage="",
    )

    def bonuses(tag):
        return [
            dict(
                kind=b.findtext("type"),
                count=int(b.findtext("count")),
                probability=int(b.findtext("probability")),
            )
            for b in node.findall(tag + "/bonus")
        ]

    combat["destroy_bonuses"][key] = [dict(b, item_id=0) for b in bonuses("destroyCompleteBonus")]
    preview = art.symbol(rule["model"] + "_sw")[0] / f"{rule['ready']}.png"
    level, limits, unlock = 1, [dict(level=1, count=1)], 0
    if "shop_variant" in rule:
        variant = item(buildings, dict(rule, id=rule["shop_variant"]))
        if cost(variant) != cost(node):
            raise ValueError(f"Unexpected price for shop variant of {key}")
        level = int(variant.findtext("requirements/needLevel"))
        limits = [
            dict(level=int(r.findtext("id")), count=int(r.findtext("count")))
            for r in variant.findall("requirements/levelRestrictions/level")
        ]
        unlock = int(node.findtext("unlock_price"))
        badge = image("convert", preview, "-trim", "+repage", "-resize", "150x150>")
    else:
        badge = hospital_badge(art, rule)
    scene["interface"]["building_thumbs"][key] = art.texture(badge)[0]
    common = dict(
        id=rule["id"],
        order=rule["shop_order"],
        min_level=level,
        cost=cost(node),
        limits=limits,
    )
    scene["shop"]["items"][key] = dict(
        **common,
        kind="buildings",
        name=name,
        tab=2,
        # The two neighbouring shop diamonds touch the last row of the card.
        thumbnail=art.icon(preview, rule, align_base=True),
        research=0,
        unlock_price=unlock,
        unlock_points=[],
        ability=0,
        stats=dict(health=health, attack=0, distance=0, speed=0, population=0),
    )
    scene["construction"]["buildings"][key] = dict(
        **common, times={"1": rule["build_seconds"]}, awards=bonuses("buildCompleteBonus")
    )
    money = common["cost"]["playMoney"]
    scene["lifecycle"]["sales"][key] = money // 5
    scene["lifecycle"]["repairs"][key] = bonuses("buildStepBonus")[0]
    scene["lifecycle"]["prices"][key] = money
    scene["workshop"]["population"][key] = 0


def selection_rings(pack, scene, textures, source):
    from flash_extract import extract

    art = Art(pack, scene, extract({source.name: source}))
    # The green symbol is lime. Preserve the dark outline and translucent fill
    # while separating friendly green from the gold used on visits and allies.
    rings = {}
    for color, symbol, tint in (
        ("green", "green", ("-channel", "R", "-evaluate", "multiply", "0.28", "+channel")),
        ("yellow", "green", ("-channel", "G", "-evaluate", "multiply", "0.84", "+channel")),
        ("red", "red", ()),
    ):
        rings[color] = []
        for size in range(1, 5):
            folder, tag = art.symbol(f"bc_gui_004_selection_objectSelection{size}x{size}_{symbol}")
            if art.bounds[source.stem, tag][0] != 60:
                raise ValueError(f"Unexpected selection timeline in {folder}")
            # Only scale changes on the timeline. Animate it at draw time.
            data = image("convert", folder / "1.png", *tint)
            rings[color].append(art.texture(data, textures=textures)[0])
    return rings


def melee_cursors(pack, scene, textures, source):
    from flash_extract import extract

    art = Art(pack, scene, extract({source.name: source}))
    # Name the blade by its screen direction towards the victim. Grid north
    # projects to the upper right, so the blade on that tile points southwest.
    directions = scene["combat"]["selection"]["directions"]
    cursors = {}
    for grid, blade in zip(
        ("NW", "N", "NE", "E", "SE", "S", "SW", "W"),
        ("s", "sw", "w", "nw", "n", "ne", "e", "se"),
        strict=True,
    ):
        folder, tag = art.symbol(f"bc_gui_001_knife_attack_{blade}")
        if art.bounds[source.stem, tag][0] != 1:
            raise ValueError(f"Unexpected melee cursor timeline in {folder}")
        # Keep the IPA tile at its exact original offset. Trim the displaced
        # translucent SWF shadow before centring the blade above the arrow.
        tile = directions[grid]
        ((part,),) = tile["frames"]
        x, y, w, h = part["rect"]
        if part["src"] != [0, 0, w, h] or x != -w / 2:
            raise ValueError(f"Unexpected melee tile for {grid}")
        lift = 46
        data = image(
            "convert",
            pack / tile["texture"],
            "-background",
            "none",
            "-gravity",
            "North",
            "-splice",
            f"0x{lift}",
            "(",
            folder / "1.png",
            "-channel",
            "A",
            "-level",
            "42%,87%",
            "+channel",
            "-trim",
            "+repage",
            ")",
            "-gravity",
            "Center",
            "-geometry",
            "+0-11",
            "-composite",
        )
        texture, width, height = art.texture(data, textures=textures)
        if (width, height) != (w, h + lift):
            raise ValueError(f"Invalid melee cursor size for {grid}")
        combined = dict(src=[0, 0, width, height], rect=[x, y - lift, width, height])
        cursors[grid] = dict(texture=texture, fps=0, frames=[[combined]])
    return cursors


def flash_art(pack, scene, cfg, sources, flag_textures):
    """Keep purely visual changes in battle_art so they do not affect save identity."""
    from battle_art import register_texture
    from flash_extract import extract

    path = pack / "battle_art.json"
    battle = json.loads(path.read_bytes())
    battle["base_ground_dy"] = cfg["map"]["ground_dy"]
    from flash_campaign import campaign_art
    from flash_mid import mid_art

    battle["textures"].update(flag_textures)
    campaign_art(pack, scene, battle, sources)
    mid_art(pack, scene, battle, sources["bc_gui_057_mid.swf"])
    battle["selection_rings"] = selection_rings(
        pack, scene, battle["textures"], sources[cfg["selection"]["library"]]
    )
    battle["melee_cursors"] = melee_cursors(
        pack, scene, battle["textures"], sources[cfg["selection"]["cursors"]]
    )
    sprites = scene["combat"]["sprites"]
    portraits = {}
    # Keep the SWF canvas, including transparent margins around the circular cutout.
    rounds = cfg["enemy_round"]
    icons = Art(pack, scene, extract({f"{s}.swf": sources[f"{s}.swf"] for s in rounds.values()}))
    for key, symbol in rounds.items():
        model = scene["combat"]["defs"][key]["model"]
        if symbol not in (model + "_round", model + "_black_round"):
            raise ValueError(f"Unexpected result portrait for {key}: {symbol}")
        folder, _ = icons.symbol(symbol)
        data = (folder / "1.png").read_bytes()
        portraits[key] = register_texture(pack, battle["textures"], {}, data, False)

    # The factory and cannon have separate black icons missing from this cache.
    # In a completed building layer zero is the shadow. The deposit has one layer.
    for key, layer in [(1006, 1), (1022, 1), (1026, 0)]:
        if str(key) in portraits:
            continue
        track = sprites[f"{key}/black/sw/done"][layer]
        x, y, w, h = track["frames"][0][0]["src"]
        data = image(
            "convert",
            pack / track["texture"],
            "-crop",
            f"{w}x{h}+{x}+{y}",
            "+repage",
            "-trim",
            "+repage",
            "-filter",
            "Lanczos",
            "-resize",
            "96x96>",
        )
        portraits[str(key)] = register_texture(pack, battle["textures"], {}, data, False)
    battle["enemy_buildings"] = portraits
    path.write_text(json.dumps(battle, separators=(",", ":")) + "\n")


def building_art(scene, art, rules, directions):
    """Replace only the visual states of existing buildings and their variants."""
    world, combat = scene["world"], scene["combat"]
    activities = art.activities(rules, directions)
    for rule in rules:
        ids = [str(i) for i in rule["ids"]]
        for key in ids:
            if combat["defs"][key]["model"] != rule["model"]:
                raise ValueError(f"Unexpected building model for {key}")
            for name, rects in rule.get("hit_areas", {}).items():
                world["hit_areas"][key][str(directions[name])] = [
                    dict(rect=rect, ellipse=True) for rect in rects
                ]
        world["flash_rotations"].extend(rule["ids"])
        for suffix, color in [("", ""), ("_black", "black/")]:
            lib = rule["model"] + suffix
            for direction, value in directions.items():
                ready = art.pair(lib, direction, rule["ready"])
                if "idle" in rule:
                    ready.append(art.flag(rule["idle"] + suffix, direction, rule["idle_child"]))
                if "ambient" in rule:
                    ready.append(
                        activities[f"{rule['clip']}{suffix}_{direction}_{rule['ambient']}"]
                    )
                if not suffix and "friendly_idle" in rule:
                    ready.append(activities[f"{rule['clip']}_{direction}_{rule['friendly_idle']}"])
                if "flag_tags" in rule:
                    ready.append(art.headquarters_flag(rule, suffix, direction))
                ruins = [art.still(lib, "shadow_" + direction, rule["ruins"])]
                for key in ids:
                    stem = f"{key}/{color}{direction}/"
                    combat["sprites"][stem + "done"] = ready
                    combat["sprites"][stem + "damaged"] = ruins
                    if suffix:
                        continue
                    if "production" in rule:
                        symbol = f"{rule['clip']}_{direction}_{rule['production']}"
                        if "worker_top" in rule:
                            layers = [ready[2]]
                            if direction in rule["worker_top"]:
                                layers.append(activities[symbol])
                        else:
                            layers = [activities[symbol]]
                        world["working"][key]["normal"][str(value)] = layers
                    entry = world["catalog"][key]
                    entry["variants"][str(value)] = ready
                    for stage, variants in entry["stages"].items():
                        variants[str(value)] = (
                            ruins
                            if stage == "0"
                            else art.pair(lib, direction, rule["construction"][int(stage) - 1])
                        )
        refresh_building_views(scene, ids)


def refresh_building_views(scene, ids, damaged_only=False):
    world, combat = scene["world"], scene["combat"]
    # Mission-local sprites take precedence over the shared combat table.
    for view in combat["views"].values():
        for name in view["sprites"]:
            if damaged_only and not name.endswith("/damaged"):
                continue
            if name.split("/")[0] in ids and name in combat["sprites"]:
                view["sprites"][name] = combat["sprites"][name]
    for entity in scene["entities"]:
        key = str(entity["type_id"])
        if key in ids:
            entry = world["catalog"][key]
            stage = str(entity["archived"]["state"])
            if damaged_only and stage != "0":
                continue
            variants = entry["variants"] if stage == "3" else entry["stages"][stage]
            entity["tracks"] = variants[str(entity["direction"])]


def tractor(scene, art, rule):
    lib = rule["clip"]
    folder, tag = art.symbol(lib + "_se")
    count, fps, _, _ = art.bounds[lib, tag]
    if (count, fps) != (142, 30):
        raise ValueError("Unexpected tractor timeline")
    # Match the pivot of the mobile debris effect, including its 1.3x zoom.
    x, y = rule["anchor"]
    track = art.atlases([(lib, folder, count, 1, 0, -x, -y, fps)])[lib]
    for frame in track["frames"]:
        for sprite in frame:
            sprite["rect"] = [c * rule["scale"] for c in sprite["rect"]]
    scene["obstacles"]["tractor"] = track


def harvester(scene, art, rule, directions):
    key = str(rule["id"])
    world, combat = scene["world"], scene["combat"]
    if combat["defs"][key]["model"] != rule["model"]:
        raise ValueError("Unexpected harvester model")
    world["flash_rotations"].append(rule["id"])
    entry = world["catalog"][key]
    jobs = []
    for mode, lib in [("normal", rule["clip"]), ("alternate", rule["alternate"])]:
        for name in directions:
            symbol = f"{lib}_{name}_working"
            folder, tag = art.symbol(symbol)
            count, fps, x, y = art.bounds[lib, tag]
            if mode == "normal":
                # The moving vehicle is a translated child of a static wrapper.
                if count != 1:
                    raise ValueError(f"Unexpected harvester wrapper: {symbol}")
                folder = art.cache / lib / f"DefineSprite_{tag - 1}"
                count, fps, _, _ = art.bounds[lib, tag - 1]
            if count != (885 if mode == "normal" else 887):
                raise ValueError(f"Unexpected harvester loop: {symbol}")
            jobs.append((symbol, folder, count, 3, 0, x, y, fps / 3))
    tracks = art.atlases(jobs)
    for mode, lib in [("normal", rule["clip"]), ("alternate", rule["alternate"])]:
        for name, value in directions.items():
            symbol = f"{lib}_{name}_working"
            world["working"][key][mode][str(value)] = [art.register_loop(symbol, tracks[symbol])]
    for suffix, color in [("", ""), ("_black", "black/")]:
        lib = rule["model"] + suffix
        for direction, value in directions.items():
            stem = f"{key}/{color}{direction}/"
            vehicle = rule["enemy"] if suffix else rule["clip"]
            # The black north idle exports contain a white footprint guide.
            parked = art.still(vehicle, direction + "_complete", 1)
            parked["fps"] = 1  # Normal production replaces the parked vehicle.
            art.register_loop(f"{vehicle}_{direction}_parked", parked)
            ruins = [art.still(lib, "shadow_" + direction, rule["ruins"])]
            combat["sprites"][stem + "damaged"] = ruins
            if not suffix:
                entry["stages"]["0"][str(value)] = ruins
            for stage, frame in enumerate([rule["ready"], *rule["construction"]]):
                if suffix and stage:
                    continue
                pair = art.pair(lib, direction, frame)
                if not suffix and direction == "sw":
                    # The deposit is a separate world entity. Only SW includes
                    # a second copy baked into the body on every build frame.
                    path, _ = art.symbol(lib + "_sw")
                    body = image(
                        "convert",
                        path / f"{frame}.png",
                        path / "1.png",
                        "-compose",
                        "ChangeMask",
                        "-composite",
                    )
                    pair[1]["texture"] = art.texture(body)[0]
                if stage:
                    entry["stages"][str(stage)][str(value)] = pair
                else:
                    pair.append(parked)
                    combat["sprites"][stem + "done"] = pair
                    if not suffix:
                        entry["variants"][str(value)] = pair
    refresh_building_views(scene, [key])


def shared_ruins(scene, groups, directions):
    world, combat = scene["world"], scene["combat"]
    for source, targets in groups.items():
        ref = world["catalog"][source]
        for target in targets:
            key = str(target)
            entry = world["catalog"][key]
            if any(entry[k] != ref[k] for k in ("width", "height")):
                raise ValueError(f"Rubble footprint mismatch: {source} -> {key}")
            entry["stages"]["0"] = copy.deepcopy(ref["stages"]["0"])
            for side in ["", "black/"]:
                for direction in directions:
                    path = f"/{side}{direction}/damaged"
                    combat["sprites"][key + path] = combat["sprites"][source + path]
            refresh_building_views(scene, [key], damaged_only=True)


def align_ipa_working(scene, clips, offsets, directions):
    """Align the IPA fallback frames and their live clip graph at the same origin."""
    by_symbol = {clip["symbol"]: clip for clip in clips}
    for model, facings in offsets.items():
        # A mission variant may reuse the same clip but has its own frame list.
        matching = [
            work["normal"]
            for key, work in scene["world"]["working"].items()
            if scene["combat"]["defs"][key].get("animation") == model
        ]
        if not matching:
            raise ValueError(f"No working animation for {model}")
        for direction, (dx, dy) in facings.items():
            clip = by_symbol[f"{model}_{direction}_working"]
            clip["offset"][0] += dx
            clip["offset"][1] += dy
            for variants in matching:
                (track,) = variants[str(directions[direction])]
                if track["texture"] != clip["texture"]:
                    raise ValueError(f"Unexpected working atlas for {model}/{direction}")
                for frame in track["frames"]:
                    for part in frame:
                        part["rect"][0] += dx
                        part["rect"][1] += dy


def apply(pack, cfg, sources, ipa_decor):
    from flash_extract import extract

    raw = (pack / "scene.json").read_bytes()
    scene = json.loads(raw)
    # Keep the new building and UI separate from the large terrain/animation
    # cache. The campaign and diplomacy windows have their own exporters.
    mid = cfg["mid"]
    mid_models = {
        name: sources[name]
        for root in (mid["model"], mid["clip"])
        for name in (root + ".swf", root + "_black.swf")
    }
    ui = {
        "bc_gui_020_map.swf",
        "bc_gui_020_map_icons.swf",
        "bc_gui_057_mid.swf",
    }
    models = {
        k: p
        for k, p in sources.items()
        if not k.endswith("_round.swf")
        and k not in cfg["selection"].values()
        and k not in mid_models
        and k not in ui
    }
    art = Art(pack, scene, extract(models))
    mid_art = Art(pack, scene, extract(mid_models))
    decor = ET.parse(sources["decor.xml"])
    directions = cfg["directions"]
    terrain(scene, art, cfg["map"])
    medicines(scene, art, cfg["medicines"], directions, decor)
    buildings = ET.parse(sources["buildings.xml"])
    cannon(scene, art, cfg["cannon"], directions, buildings)
    support_building(scene, art, cfg["hospital"], buildings)
    support_building(scene, mid_art, mid, buildings)
    fence(scene, art, cfg["fence"], directions, decor, ET.fromstring(ipa_decor))
    scene["world"]["flash_rotations"] = []
    building_art(scene, art, cfg["buildings"], directions)
    building_art(scene, mid_art, [dict(mid, ids=[mid["id"]])], directions)
    oil_barrels(scene, art, cfg["oil_barrels"], directions, decor)
    shared_ruins(scene, cfg["shared_ruins"], directions)
    harvester(scene, art, cfg["harvester"], directions)
    tractor(scene, art, cfg["tractor"])
    flash_art(pack, scene, cfg, sources, art.flag_textures)
    ambient = pack / "ambient.json"
    clips = json.loads(ambient.read_bytes())
    align_ipa_working(scene, clips["clips"], cfg["ipa_working_offsets"], directions)
    clips["clips"].extend(art.idle_clips)
    clips["clips"].extend(mid_art.idle_clips)
    ambient.write_text(json.dumps(clips, ensure_ascii=False, separators=(",", ":")) + "\n")
    scene["provenance"]["compatible_native_seeds"].extend(
        [hashlib.sha256(raw).hexdigest(), *cfg["compatible_native_seeds"]]
    )
    (pack / "scene.json").write_text(
        json.dumps(scene, ensure_ascii=False, separators=(",", ":")) + "\n"
    )
