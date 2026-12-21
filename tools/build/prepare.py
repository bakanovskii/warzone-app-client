#!/usr/bin/env python3
"""Build local assets from the user's unchanged Warzone 1.11.2 IPA."""

import argparse
import copy
import hashlib
import json
import re
import shutil
import struct
import subprocess
import tempfile
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

import flash
from animations import build as build_animations
from battle_art import build as build_battle_art
from battle_art import load_approved, zombie_ability_icon

BUILD_TOOLS = Path(__file__).resolve().parent
ROOT = BUILD_TOOLS.parents[1]


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def prepare(ipa, output):
    """Build the IPA alone or stage a complete Flash overlay on its verified scene."""
    output = output.resolve()
    folder = ROOT / "assets/flash"
    marker = output / "build.json"
    previous = json.loads(marker.read_bytes()) if marker.is_file() else {}
    if not folder.exists():
        if "flash" in previous:
            raise ValueError("Restore assets/flash or select a new --output for an IPA-only pack")
        return _prepare_ipa(ipa, output)
    cfg, sources = flash.inputs(folder)
    if output.exists():
        if not previous:
            raise ValueError("Unrecognised output directory. Choose a new --output")
        verify(output)
    # Reuse an existing IPA pack on the first upgrade. Subsequent content changes
    # always start from this clean base, never from a previous composite scene.
    base = output.with_name("." + output.name + "-ipa")
    upgrade = output.exists() and "flash" not in previous and not base.exists()
    original = _prepare_ipa(ipa, output if upgrade else base)
    identity = {
        p.name: digest(p)
        for p in [
            flash.TABLE,
            BUILD_TOOLS / "flash.py",
            BUILD_TOOLS / "flash_campaign.py",
            BUILD_TOOLS / "flash_mid.py",
            BUILD_TOOLS / "flash_extract.py",
            BUILD_TOOLS / "flash_icons.py",
            BUILD_TOOLS / "FlashIcons.java",
            BUILD_TOOLS / "FlashSprites.java",
            BUILD_TOOLS / "FlashAtlas.java",
            BUILD_TOOLS / "FlashDialogs.java",
            BUILD_TOOLS / "FlashRings.java",
            BUILD_TOOLS / "FlashQuestMarks.java",
            BUILD_TOOLS / "flash_tiles.cpp",
            original / "build.json",
            original / "scene.json",
        ]
    }
    # A previously absent optional library can arrive without a table change.
    identity.update({k: v for k, v in cfg.get("optional_sha256", {}).items() if k in sources})
    if previous.get("flash") == identity:
        return output
    with tempfile.TemporaryDirectory(prefix="warzone-flash-", dir=output.parent) as tmp:
        staging = Path(tmp) / "pack"
        shutil.copytree(original, staging)
        with zipfile.ZipFile(ipa) as bundle:
            flash.apply(
                staging, cfg, sources, bundle.read("Payload/warzone.app/data/configs/decor.xml")
            )
        info = json.loads((staging / "build.json").read_bytes())
        info.update(
            flash=identity,
            battle_art_sha256=digest(staging / "battle_art.json"),
            scene_sha256=digest(staging / "scene.json"),
            ambient_sha256=digest(staging / "ambient.json"),
        )
        (staging / "build.json").write_text(json.dumps(info, indent=2) + "\n")
        verify(staging)
        backup = base if upgrade else Path(tmp) / "previous"
        if output.exists():
            output.rename(backup)
        try:
            staging.rename(output)
        except OSError:
            if backup.exists():
                backup.rename(output)
            raise
    return output


def _prepare_ipa(ipa, output):
    manifest = json.loads((BUILD_TOOLS / "assets.json").read_text())
    if digest(ipa) != manifest["ipa_sha256"]:
        raise ValueError("Expected the supported, unchanged Warzone 1.11.2 IPA")
    output = output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    # Reusing an already verified complete pack never touches profiles.
    marker = output / "build.json"
    inputs = [
        BUILD_TOOLS / "layout.json",
        BUILD_TOOLS / "assets.json",
        Path(__file__),
        BUILD_TOOLS / "animations.py",
        BUILD_TOOLS / "battle_art.py",
    ]
    identity = {p.name: digest(p) for p in inputs}
    palette_hash, approved = load_approved(ipa)
    if palette_hash is not None:
        identity["approved-unit-palettes"] = palette_hash
    if marker.is_file() and json.loads(marker.read_text()).get("inputs") == identity:
        verify(output)
        return output
    if marker.is_file():
        previous = json.loads(marker.read_text())
        if all(
            previous.get("inputs", {}).get(k) == identity[k] for k in ("layout.json", "assets.json")
        ):
            # Add complete cosmetic timelines to an existing verified pack. Do
            # not rewrite scene.json: its checksum identifies existing saves.
            verify(output)
            with zipfile.ZipFile(ipa) as bundle:
                ambient = build_animations(
                    bundle, json.loads((output / "scene.json").read_text()), manifest
                )
                write_pvp_art(output, bundle)
                write_battle_art(output, bundle, approved)
            write_animations(output, ambient, identity, manifest["ipa_sha256"])
            return output
    if output.exists():
        raise ValueError("Pack is stale/incomplete; choose a NEW --output; never overwrite a save")
    with tempfile.TemporaryDirectory(prefix="warzone-pack-", dir=output.parent) as tmp:
        staging = Path(tmp) / "pack"
        staging.mkdir()
        (staging / "assets").mkdir()
        source = ROOT / "assets/ipa"
        source.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(ipa) as bundle:
            # No executable, account data, signing files or arbitrary ZIP paths.
            for name in bundle.namelist():
                prefix = "Payload/warzone.app/"
                if not name.startswith(prefix) or name.endswith("/"):
                    continue
                relative = Path(name[len(prefix) :])
                if any(p in ("..", ".") for p in relative.parts) or relative.is_absolute():
                    raise ValueError("Unsafe IPA path")
                if relative.parts[0] == "data" or (
                    len(relative.parts) == 1 and relative.suffix.lower() == ".ttf"
                ):
                    target = source / relative
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(bundle.read(name))
            namespace = "{urn:schemas-microsoft-com:office:spreadsheet}"
            rows = list(
                ET.fromstring((source / "data/configs/lang.xml").read_bytes()).iter(
                    namespace + "Row"
                )
            )
            cells = {}
            for row_id, row in enumerate(rows):
                col = 1
                for cell in row.findall(namespace + "Cell"):
                    col = int(cell.get(namespace + "Index", col))
                    cells[row_id, col] = "".join(cell.itertext()).strip().replace("\\n", "\n")
                    col += 1

            layout = json.loads((BUILD_TOOLS / "layout.json").read_text())
            decoded = {}

            def decode(value):
                if isinstance(value, dict):
                    if list(value) == ["$shared"]:
                        index = value["$shared"]
                        if index not in decoded:
                            decoded[index] = decode(layout["shared"][index])
                        return decoded[index]
                    if list(value) == ["$ipa_text"]:
                        return cells[tuple(value["$ipa_text"])]
                    return {k: decode(v) for k, v in value.items()}
                if isinstance(value, list):
                    return [decode(v) for v in value]
                return value

            scene = decode(layout["root"])
            for name, entry in manifest["files"].items():
                raw = (
                    bundle.read(entry["ipa"])
                    if "ipa" in entry
                    else (ROOT / entry["local"]).read_bytes()
                )
                if hashlib.sha256(raw).hexdigest() != entry["sha256"]:
                    raise ValueError("Asset checksum mismatch: " + name)
                (staging / name).write_bytes(raw)
            # Original icon also supplies desktop/PWA icons; no synthetic artwork.
            (staging / "app-icon.png").write_bytes(bundle.read(manifest["icon"]))
            for name, clip in scene["audio"]["clips"].items():
                original = source / "data" / clip["source"]
                if digest(original) != clip["source_sha256"]:
                    raise ValueError("Audio source checksum mismatch")
                subprocess.run(
                    [
                        "ffmpeg",
                        "-nostdin",
                        "-v",
                        "error",
                        "-threads",
                        "1",
                        "-i",
                        str(original),
                        "-vn",
                        "-threads",
                        "1",
                        "-ac",
                        "2",
                        "-ar",
                        "44100",
                        "-f",
                        "s16le",
                        str(staging / name),
                    ],
                    check=True,
                    timeout=120,
                )
                clip["sha256"] = digest(staging / name)
                clip["frames"] = (staging / name).stat().st_size // 4
            scene["provenance"]["byoa"]["ipa_sha256"] = manifest["ipa_sha256"]
            (staging / "scene.json").write_text(
                json.dumps(scene, ensure_ascii=False, separators=(",", ":")) + "\n"
            )
            write_pvp_art(staging, bundle)
            write_battle_art(staging, bundle, approved)
            write_animations(
                staging, build_animations(bundle, scene, manifest), identity, manifest["ipa_sha256"]
            )
            verify(staging)
            staging.rename(output)
    return output


def write_battle_art(pack, bundle, approved):
    data = build_battle_art(bundle, json.loads((pack / "scene.json").read_text()), pack, approved)
    temporary = pack / "battle_art.json.tmp"
    temporary.write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")) + "\n")
    temporary.replace(pack / "battle_art.json")


def write_ui_texture(pack, textures, filename, raw):
    name = "assets/" + filename
    width, height = struct.unpack_from(">II", raw, 16)
    (pack / name).write_bytes(raw)
    textures[name] = {
        "width": width,
        "height": height,
        "sha256": hashlib.sha256(raw).hexdigest(),
    }
    return name, width, height


def write_pvp_art(pack, bundle):
    root = "Payload/warzone.app/data/ui/"
    history = root + "pvp_history/bcm_ui_pvp_history_"
    leaderboard = root + "pvp_leaderboard/bcm_ui_pvp_leaderboard_"
    social_art = (
        history,
        root + "friends/bcm_gui_friendlist_",
        root + "league_reward/bcm_ui_pvp_reward_",
        root + "icons/bc_gui_050_rank_icons/",
    )
    leaderboard_rows = {
        leaderboard + name + ".png"
        for name in (
            "row_my_child0",
            "row_other_child0",
            "row_other_child4",
            "row_other_child5_visit_btn",
        )
    }
    east_mine = (
        "Payload/warzone.app/data/game/buildings/bs_buildings_006_mine_01/black/"
        "bs_buildings_006_mine_01_black_se_frame3.png"
    )
    extra = (
        leaderboard_rows
        | {east_mine}
        | {
            root + "mission_goals/bcm_gui_missiongoal_arrowleft.png",
            root + "reward_icons/bc_gui_map_icons_star_star1.png",
            root + "hud/bc_gui_001_main_hud_top_panel2_pvp_marker_button.png",
            root + "hud/bc_gui_001_main_hud_top_panel2_pve_marker_button.png",
            root + "map_hints/bc_gui_020_hint_in_battle_child1.png",
            root + "map_hints/bc_gui_020_hint_building_child0.png",
            root + "map_hints/bc_gui_020_hint_commandos_child1.png",
            root + "map_hints/bc_gui_020_hint_sniper_child1.png",
            root + "map_tooltips/bcm_gui_maptooltips_building_withitem_clock_icon.png",
        }
    )
    textures = {}
    for member in bundle.namelist():
        if member not in extra and not (member.startswith(social_art) and member.endswith(".png")):
            continue
        name, _, _ = write_ui_texture(pack, textures, Path(member).name, bundle.read(member))
        if member == east_mine:
            textures[name]["sparrow_rgba4444"] = True
    write_mission_ui(pack, bundle, textures)
    temporary = pack / "pvp_art.json.tmp"
    temporary.write_text(json.dumps(textures, indent=2) + "\n")
    temporary.replace(pack / "pvp_art.json")


def vehicle_hints(pack, bundle, textures, template):
    quest_icons = "Payload/warzone.app/data/ui/icons/bc_gui_011_custom_quest_icon/exercises_x/"
    ffmpeg = [
        "ffmpeg",
        "-nostdin",
        "-hide_banner",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-f",
        "image2pipe",
        "-c:v",
        "png",
        "-i",
        "pipe:0",
    ]
    symbols = {}
    for unit in ("bmp", "artillery", "tank"):
        raw = bundle.read(quest_icons + f"bc_gui_011_custom_quest_icon_{unit}_i.png")
        bounds = subprocess.run(
            [*ffmpeg, "-vf", "alphaextract,bbox=min_val=0", "-frames:v", "1", "-f", "null", "-"],
            input=raw,
            capture_output=True,
            check=True,
            timeout=10,
        )
        crop = re.search(rb"\bcrop=(\d+):(\d+):(\d+):(\d+)\b", bounds.stderr)
        if crop is None:
            raise ValueError(f"No visible artwork for training marker {unit}")
        crop_width, crop_height, x, y = map(int, crop.groups())
        # The stock jeep marker is 58x46 from roughly 143x112 visible source pixels.
        width, height = round(crop_width * 0.4), round(crop_height * 0.4)
        filters = f"crop={crop_width}:{crop_height}:{x}:{y},scale={width}:{height}:flags=bilinear"
        resized = subprocess.run(
            [
                *ffmpeg,
                "-vf",
                filters,
                "-frames:v",
                "1",
                "-threads",
                "1",
                "-pix_fmt",
                "rgba",
                "-c:v",
                "png",
                "-compression_level",
                "9",
                "-f",
                "image2pipe",
                "pipe:1",
            ],
            input=raw,
            capture_output=True,
            check=True,
            timeout=10,
        )
        filename = f"bc_gui_020_hint_{unit}_child1.png"
        _, width, height = write_ui_texture(pack, textures, filename, resized.stdout)

        source = copy.deepcopy(template)
        base, artwork = source["children"]
        artwork["imageFileName"] = filename
        old_size = artwork["size"]
        artwork["pivot"]["x"] -= (width / 2 - old_size["width"]) / 2
        artwork["pivot"]["y"] -= height / 2 - old_size["height"]
        artwork["size"] = {"width": width / 2, "height": height / 2}
        top = artwork["pos"]["y"] + artwork["pivot"]["y"]
        base_top = base["pos"]["y"] + base["pivot"]["y"]
        source["size"] = {
            "width": max(base["size"]["width"], width / 2),
            "height": max(base_top + base["size"]["height"], top + height / 2) - min(base_top, top),
        }
        symbols[f"world_ready_{unit}"] = source
    return symbols


def write_mission_ui(pack, bundle, textures):
    """Retain original node geometry for HUD art, map hints and rank badges."""
    root = "Payload/warzone.app/data/ui/"
    hud = json.loads(bundle.read(root + "hud/top_hud.json"))["symbols"][
        "bc_gui_001_main_hud_top_panel2"
    ]
    hints = json.loads(bundle.read(root + "map_hints/map_hints.json"))["symbols"]
    sources = {
        "resume_" + n["id"]: n
        for n in hud["children"]
        if n.get("id") in ("pvp_marker", "pve_marker")
    }
    zombie = "zombie.png"
    write_ui_texture(pack, textures, zombie, zombie_ability_icon(bundle))
    sources["unit_ability_zombie"] = {
        "id": "icon_ability",
        "imageFileName": zombie,
        "size": {"width": 16, "height": 16},
    }
    sources["world_in_battle"] = hints["bc_gui_020_hint_in_battle"]
    for name in ("commandos", "sniper", "item"):
        sources[f"world_ready_{name}"] = hints[f"bc_gui_020_hint_{name}"]
    sources.update(vehicle_hints(pack, bundle, textures, hints["bc_gui_020_hint_jeep"]))
    rank_icons = json.loads(bundle.read(root + "icons/bc_gui_050_rank_icons/rank_icons.json"))[
        "symbols"
    ]
    ranks = ET.fromstring(bundle.read("Payload/warzone.app/data/configs/ranks.xml"))
    for rank in ranks.findall("rank"):
        if rank.findtext("icon_rank") == "1":
            title = int(rank.attrib["id"]) // 5 + 1
            sources[f"pvp_rank_{title}"] = rank_icons[rank.findtext("icon")]
    for grade in range(1, 6):
        sources[f"pvp_rank_grade_{grade}"] = rank_icons[f"bc_gui_050_level{grade}"]["bkg"]

    def read_symbol(key, source):
        nodes, buttons, frames = [], {}, {}

        def visit(n, x=0.0, y=0.0, parents=()):
            pos, pivot, size = n.get("pos", {}), n.get("pivot", {}), n.get("size", {})
            x, y = x + pos.get("x", 0), y + pos.get("y", 0)
            ident = n.get("id", "")
            image = n.get("imageFileName")
            if ident and n.get("metaId") == "placeholder":
                frames[ident] = [
                    x + pivot.get("x", 0),
                    y + pivot.get("y", 0),
                    size["width"],
                    size["height"],
                ]
            if image or n.get("className") == "TextField":
                node = {
                    "id": ident,
                    "group": parents[-1] if parents else key,
                    "kind": "image" if image else "text",
                    "rect": [
                        x + (pivot.get("x", 0) if image else 0),
                        y + (pivot.get("y", 0) if image else 0),
                        size["width"],
                        size["height"],
                    ],
                    "texture": "assets/" + image if image else "",
                    "text": n.get("text", ""),
                    "font_family": n.get("fontName", "Candara"),
                    "font_size": n.get("fontSize", 11),
                    "bold": n.get("fontBold", False),
                    "italic": n.get("fontItalic", False),
                    "align": n.get("align", "left"),
                    "line_height": n.get("lineHeight", 13.375),
                    "multiline": n.get("multiline", False),
                    "color": n.get("fontColor", 0xFFFFFF),
                    "parents": list(parents),
                    "letter_spacing": n.get("letterSpacing", 0),
                }
                for effect in ("glow", "shadow"):
                    if effect in n:
                        node[effect] = n[effect]
                nodes.append(node)
            lineage = parents + ((ident,) if ident else ())
            if n.get("isButton"):
                buttons[ident] = [
                    x + pivot.get("x", 0),
                    y + pivot.get("y", 0),
                    size["width"],
                    size["height"],
                ]
                if n.get("bkg"):
                    visit(n["bkg"], x, y, lineage + ("source_button_background",))
            for child in n.get("children", []) + n.get("textFields", []):
                visit(child, x, y, lineage)

        # The marker's exported position is supplied by the responsive HUD.
        source = dict(source, pos={"x": 0, "y": 0})
        visit(source)
        symbol = {
            "size": [source["size"]["width"], source["size"]["height"]],
            "nodes": nodes,
            "buttons": buttons,
        }
        if frames:
            symbol["frames"] = frames
        return symbol

    symbols = {key: read_symbol(key, source) for key, source in sources.items()}
    temporary = pack / "mission_ui.json.tmp"
    temporary.write_text(json.dumps(symbols, ensure_ascii=False, indent=2) + "\n")
    temporary.replace(pack / "mission_ui.json")


def write_animations(pack, ambient, identity, ipa_sha):
    temporary = pack / "ambient.json.tmp"
    temporary.write_text(json.dumps(ambient, ensure_ascii=False, separators=(",", ":")) + "\n")
    temporary.replace(pack / "ambient.json")
    temporary = pack / "build.json.tmp"
    temporary.write_text(
        json.dumps(
            {
                "inputs": identity,
                "ipa_sha256": ipa_sha,
                "ambient_sha256": digest(pack / "ambient.json"),
                "pvp_art_sha256": digest(pack / "pvp_art.json"),
                "mission_ui_sha256": digest(pack / "mission_ui.json"),
                "battle_art_sha256": digest(pack / "battle_art.json"),
            },
            indent=2,
        )
        + "\n"
    )
    temporary.replace(pack / "build.json")


def verify(pack):
    scene = json.loads((pack / "scene.json").read_text())
    expected = {k: v["sha256"] for k, v in scene["textures"].items()}
    expected[scene["font"]] = scene["provenance"]["font_sha256"]
    expected[scene["hud"]["bold_font"]] = scene["hud"]["bold_font_sha256"]
    expected.update({v["path"]: v["sha256"] for v in scene["presentation"]["fonts"].values()})
    expected.update({k: v["sha256"] for k, v in scene["audio"]["clips"].items()})
    marker = json.loads((pack / "build.json").read_text())
    if "scene_sha256" in marker:
        expected["scene.json"] = marker["scene_sha256"]
    if "ambient_sha256" in marker:
        expected["ambient.json"] = marker["ambient_sha256"]
    if "pvp_art_sha256" in marker:
        expected["pvp_art.json"] = marker["pvp_art_sha256"]
        expected.update(
            {k: v["sha256"] for k, v in json.loads((pack / "pvp_art.json").read_text()).items()}
        )
    if "mission_ui_sha256" in marker:
        expected["mission_ui.json"] = marker["mission_ui_sha256"]
    if "battle_art_sha256" in marker:
        expected["battle_art.json"] = marker["battle_art_sha256"]
        expected.update(
            {
                k: v["sha256"]
                for k, v in json.loads((pack / "battle_art.json").read_text())["textures"].items()
            }
        )
    for name, sha in expected.items():
        path = (pack / name).resolve()
        if not path.is_relative_to(pack.resolve()) or digest(path) != sha:
            raise ValueError("Invalid prepared asset: " + name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ipa", type=Path, default=ROOT / "warzone.ipa")
    parser.add_argument("--output", type=Path, default=ROOT / "assets/pack")
    args = parser.parse_args()
    print(prepare(args.ipa, args.output))
