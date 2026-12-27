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
import sys
import tempfile
import zipfile
from contextlib import ExitStack, contextmanager
from pathlib import Path

import atlas_regions
import flash
import timelines
from animations import build as build_animations
from battle_art import build as build_battle_art
from battle_art import load_approved, zombie_ability_icon

BUILD_TOOLS = Path(__file__).resolve().parent
ROOT = BUILD_TOOLS.parents[1]
sys.path.insert(0, str(BUILD_TOOLS.parent / "assets"))
import bindings  # noqa: E402
import pack_inputs  # noqa: E402
import scene_bindings  # noqa: E402
import ui_layouts  # noqa: E402

sys.path.insert(0, str(BUILD_TOOLS.parent / "maps"))
import blueprint  # noqa: E402
import home_map  # noqa: E402

# The 1.11.2 manifest lists the application icon separately from its hashed
# files. Keep the existing manifest byte-identical for installed packs.
APP_ICON_SHA256 = "de2c0de9e2f66ea7b3a45a2ed3d562489549b2796ca4c81a84e649d1a05e4141"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


@contextmanager
def _replace(staging, output):
    """Keep the original outside temporary directories until all switches succeed."""
    backup = output.with_name(f".{output.name}.previous")
    if backup.exists() or backup.is_symlink():
        raise FileExistsError(f"Check the previous asset directory before replacing it: {backup}")
    if output.is_symlink() or (output.exists() and not output.is_dir()):
        raise ValueError(f"Expected an asset directory: {output}")
    existed = output.exists()
    if existed:
        output.rename(backup)
    try:
        staging.rename(output)
        yield
    except BaseException:
        try:
            if output.exists():
                output.rename(staging)
            if existed:
                backup.rename(output)
        except OSError as error:
            raise OSError(f"Could not restore {output}. Check {backup} before retrying") from error
        raise


def _publish_pack(staging, output, *, ipa=None):
    """Stage both directories. Roll back earlier switches if a later rename fails."""
    changes = []
    if staging != output:
        verify(staging)
        changes.append((staging, output))
    with tempfile.TemporaryDirectory(prefix="warzone-inputs-", dir=output.parent) as tmp:
        if ipa is not None:
            inputs = Path(tmp) / "inputs"
            live = pack_inputs.directory(output)
            if pack_inputs.stage(ipa, staging, inputs, live):
                changes.append((inputs, live))
        with ExitStack() as switch:
            for source, target in changes:
                switch.enter_context(_replace(source, target))
        for _, target in changes:
            backup = target.with_name(f".{target.name}.previous")
            if backup.exists():
                shutil.rmtree(backup)
    return output


def prepare(ipa, output):
    """Build the IPA alone or stage a complete Flash overlay on its verified scene."""
    output = output.resolve()
    folder = ROOT / "assets/flash"
    marker = output / "build.json"
    previous = json.loads(marker.read_bytes()) if marker.is_file() else {}
    if not folder.exists():
        if "flash" in previous:
            raise ValueError("Restore assets/flash or select a new --output for an IPA-only pack")
        return _prepare_ipa(ipa, output, with_inputs=True)
    cfg, sources = flash.inputs(folder)
    if output.exists():
        if not previous:
            raise ValueError("Unrecognised output directory. Choose a new --output")
        verify(output)
    # Reuse an existing IPA pack on the first upgrade. Subsequent content changes
    # always start from this clean base, never from a previous composite scene.
    base = output.with_name("." + output.name + "-ipa")
    if output.exists() and "flash" not in previous and not base.exists():
        # An upgrade of this base may itself change artwork. Keep it separate
        # until the complete overlay and compiler inputs have been verified.
        with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
            source = Path(tmp) / "base"
            shutil.copytree(output, source)
            source.rename(base)
    original = _prepare_ipa(ipa, base)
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
            BUILD_TOOLS / "FlashInventory.java",
            BUILD_TOOLS / "FlashRings.java",
            BUILD_TOOLS / "FlashQuestMarks.java",
            BUILD_TOOLS / "flash_tiles.cpp",
            original / "build.json",
            original / "scene.json",
        ]
    }
    identity["backgrounds.yml"] = scene_bindings.fingerprint(scene_bindings.backgrounds())
    legacy_scene = scene_bindings.legacy_scene()
    identity["legacy_scene.yml"] = scene_bindings.fingerprint(legacy_scene)
    # A previously absent optional library can arrive without a table change.
    identity.update({k: v for k, v in cfg.get("optional_sha256", {}).items() if k in sources})
    if previous.get("flash") == identity:
        return _publish_pack(output, output, ipa=ipa)
    with tempfile.TemporaryDirectory(prefix="warzone-flash-", dir=output.parent) as tmp:
        staging = Path(tmp) / "pack"
        shutil.copytree(original, staging)
        flash.apply(staging, cfg, sources, legacy_scene)
        info = json.loads((staging / "build.json").read_bytes())
        info.update(
            flash=identity,
            battle_art_sha256=digest(staging / "battle_art.json"),
            scene_sha256=digest(staging / "scene.json"),
            ambient_sha256=digest(staging / "ambient.json"),
        )
        (staging / "build.json").write_text(json.dumps(info, indent=2) + "\n")
        return _publish_pack(staging, output, ipa=ipa)


def _prepare_ipa(ipa, output, *, with_inputs=False):
    inputs_ipa = ipa if with_inputs else None
    manifest = json.loads((BUILD_TOOLS / "assets.json").read_text())
    if digest(ipa) != manifest["ipa_sha256"]:
        raise ValueError("Expected the supported, unchanged Warzone 1.11.2 IPA")
    output = output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    # Reusing an already verified complete pack never touches profiles.
    marker = output / "build.json"
    inputs = [
        blueprint.LAYOUT,
        BUILD_TOOLS / "assets.json",
        Path(__file__),
        BUILD_TOOLS / "animations.py",
        BUILD_TOOLS / "battle_art.py",
        Path(bindings.__file__),
        Path(scene_bindings.__file__),
        Path(atlas_regions.__file__),
        Path(timelines.__file__),
        Path(ui_layouts.__file__),
    ]
    config = bindings.battle()
    identity = {p.name: digest(p) for p in inputs}
    scene = blueprint.load(blueprint.LAYOUT)
    identity["scene_source"] = blueprint.digest(scene)
    identity["atlas_regions"] = atlas_regions.fingerprint()
    tracks, identity["timelines"] = timelines.load()
    identity["battle.yml"] = bindings.pack_digest(config)
    ranks = scene_bindings.rank_icons()
    identity["rank_icons.yml"] = scene_bindings.fingerprint(ranks)
    layouts = ui_layouts.mission(ranks)
    identity["mission_ui"] = scene_bindings.fingerprint(layouts)
    palette_hash, approved = load_approved(ipa, config["portraits"], sources=tracks)
    if palette_hash is not None:
        identity["approved-unit-palettes"] = palette_hash
    if marker.is_file():
        previous = json.loads(marker.read_text())
        if previous.get("inputs") == identity:
            verify(output)
            return _publish_pack(output, output, ipa=inputs_ipa) if with_inputs else output
        previous_inputs = previous.get("inputs", {})
        if previous_inputs.get("assets.json") == identity["assets.json"] and blueprint.compatible(
            previous_inputs, identity
        ):
            # Add complete cosmetic timelines to an existing verified pack. Do
            # not rewrite scene.json: its checksum identifies existing saves.
            verify(output)
            with tempfile.TemporaryDirectory(prefix="warzone-refresh-", dir=output.parent) as tmp:
                staging = Path(tmp) / "pack"
                # The art writers can overwrite individual PNGs in place,
                # so the staged files must not be hard links to the live pack.
                shutil.copytree(output, staging)
                with zipfile.ZipFile(ipa) as bundle:
                    ambient = build_animations(
                        bundle,
                        json.loads((staging / "scene.json").read_text()),
                        manifest,
                        config["unit_offset_y"],
                        tracks=tracks,
                    )
                    write_pvp_art(staging, bundle, config["zombie_icon"], layouts)
                    write_battle_art(staging, bundle, approved, config, tracks)
                write_animations(staging, ambient, identity, manifest["ipa_sha256"])
                if digest(staging / "scene.json") != digest(output / "scene.json"):
                    raise ValueError("A cosmetic refresh changed scene.json")
                return _publish_pack(staging, output, ipa=inputs_ipa)
    if output.exists():
        raise ValueError("Pack is stale/incomplete; choose a NEW --output; never overwrite a save")
    with tempfile.TemporaryDirectory(prefix="warzone-pack-", dir=output.parent) as tmp:
        staging = Path(tmp) / "pack"
        staging.mkdir()
        (staging / "assets").mkdir()
        with zipfile.ZipFile(ipa) as bundle:
            prefix = "Payload/warzone.app/data/"
            home_map.load().apply(scene)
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
                original = staging.parent / "source.mp3"
                original.write_bytes(bundle.read(prefix + clip["source"]))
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
            write_pvp_art(staging, bundle, config["zombie_icon"], layouts)
            write_battle_art(staging, bundle, approved, config, tracks)
            write_animations(
                staging,
                build_animations(bundle, scene, manifest, config["unit_offset_y"], tracks=tracks),
                identity,
                manifest["ipa_sha256"],
            )
            return _publish_pack(staging, output, ipa=inputs_ipa)


def write_battle_art(pack, bundle, approved, config, tracks):
    data = build_battle_art(
        bundle,
        json.loads((pack / "scene.json").read_text()),
        pack,
        approved,
        config,
        sources=tracks,
    )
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


def write_pvp_art(pack, bundle, zombie_icon, layouts):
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
    write_mission_ui(pack, bundle, textures, zombie_icon, layouts)
    temporary = pack / "pvp_art.json.tmp"
    temporary.write_text(json.dumps(textures, indent=2) + "\n")
    temporary.replace(pack / "pvp_art.json")


def training_hints(pack, bundle, textures, hints):
    """Keep the original exercise art at full resolution inside each ready bubble."""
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
    for unit, icon in {
        "unit": "trooperl1",
        "commandos": "scoutl1",
        "sniper": "sniperl1",
        "jeep": "jeep1",
        "bmp": "bmp",
        "artillery": "artillery",
        "tank": "tank",
    }.items():
        raw = bundle.read(quest_icons + f"bc_gui_011_custom_quest_icon_{icon}_i.png")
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
        filename = f"bc_gui_020_hint_{unit}_child1.png"
        write_ui_texture(pack, textures, filename, raw)
        key = f"bc_gui_020_hint_{unit}"
        source = copy.deepcopy(hints.get(key, hints["bc_gui_020_hint_jeep"]))
        symbols[f"world_ready_{unit}"] = source
        base, artwork = source["children"]
        artwork["imageFileName"] = filename
        artwork["source"] = [x, y, crop_width, crop_height]
        if key in hints:
            continue

        # Use the jeep's scale and ground line for vehicles without an IPA bubble.
        width, height = round(crop_width * 0.4), round(crop_height * 0.4)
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
    return symbols


def write_mission_ui(pack, bundle, textures, zombie_icon, layouts):
    """Retain original node geometry for HUD art, map hints and rank badges."""
    hints = layouts["hints"]
    sources = dict(layouts["markers"])
    zombie = "zombie.png"
    write_ui_texture(pack, textures, zombie, zombie_ability_icon(bundle, zombie_icon))
    sources["unit_ability_zombie"] = {
        "id": "icon_ability",
        "imageFileName": zombie,
        "size": {"width": 16, "height": 16},
    }
    sources["world_in_battle"] = hints["bc_gui_020_hint_in_battle"]
    sources["world_ready_item"] = hints["bc_gui_020_hint_item"]
    sources.update(training_hints(pack, bundle, textures, hints))
    sources.update(layouts["ranks"])

    def read_symbol(key, source):
        nodes, buttons, frames = [], {}, {}

        def visit(n, x=0.0, y=0.0, parents=()):
            pos, pivot, size = n.get("pos", {}), n.get("pivot", {}), n.get("size", {})
            x, y = x + pos.get("x", 0), y + pos.get("y", 0)
            ident = n.get("id", "")
            image = n.get("imageFileName")
            if image and "assets/" + image not in textures:
                raise ValueError(f"Missing mission UI texture for {key}: {image}")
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
                if "source" in n:
                    node["source"] = n["source"]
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
                "scene_sha256": digest(pack / "scene.json"),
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


def verify(pack, *, prepared=False):
    """Return verified runtime file names. Direct reuse also checks tracked inputs."""
    pack = pack.resolve()
    try:
        marker = json.loads((pack / "build.json").read_bytes())
    except ValueError as exc:
        raise ValueError(f"Invalid prepared pack build.json: {exc}") from exc
    inputs = marker.get("inputs") if isinstance(marker, dict) else None
    if not isinstance(inputs, dict):
        raise ValueError("Missing inputs in prepared pack build.json")
    manifest = json.loads((BUILD_TOOLS / "assets.json").read_bytes())
    if prepared:
        if inputs.get("battle.yml") != bindings.pack_digest(bindings.battle()):
            raise ValueError("Missing or stale config/assets/battle.yml fingerprint")
        if inputs.get("assets.json") != digest(BUILD_TOOLS / "assets.json"):
            raise ValueError("Missing or stale assets.json fingerprint")
        layout = blueprint.LAYOUT
        current = {
            "template.yml": digest(layout),
            "scene_source": blueprint.digest(blueprint.load(layout)),
        }
        if not blueprint.compatible(inputs, current):
            raise ValueError("Missing or stale template.yml or scene configuration fingerprint")
        if marker.get("ipa_sha256") != manifest["ipa_sha256"]:
            raise ValueError("Prepared pack ipa_sha256 differs from assets.json")
        if "flash" in marker:
            sources = marker["flash"]
            if not isinstance(sources, dict) or sources.get("pc-cache.toml") != digest(flash.TABLE):
                raise ValueError("Missing or stale pc-cache.toml fingerprint")
        scene_bindings.check_inputs(inputs, marker.get("flash"))
        previous_atlas = scene_bindings.ORIGINAL_ATLASES if "template.yml" not in inputs else None
        if inputs.get("atlas_regions", previous_atlas) != atlas_regions.fingerprint():
            raise ValueError("Missing or stale config/assets/atlases fingerprint")
        previous = not {"timelines.py", "ui_layouts.py", "timelines", "mission_ui"}.intersection(
            inputs
        )
        if (
            inputs.get("timelines", scene_bindings.ORIGINAL_TIMELINES if previous else None)
            != timelines.fingerprint()
        ):
            raise ValueError("Missing or stale config/assets/timelines fingerprint")
        layouts = ui_layouts.mission(scene_bindings.rank_icons())
        if inputs.get(
            "mission_ui", scene_bindings.ORIGINAL_MISSION_UI if previous else None
        ) != scene_bindings.fingerprint(layouts):
            raise ValueError("Missing or stale config/assets/layouts fingerprint")

    # A previous IPA-only importer omitted the scene hash. During a normal
    # upgrade _prepare_ipa first checks that pack, then write_animations adds
    # the missing hash without rewriting scene.json. Never allow direct reuse.
    upgrading = (
        not prepared
        and "flash" not in marker
        and inputs.get("prepare.py") != digest(Path(__file__))
    )
    checked = {}

    def check(name, sha):
        if name in checked:
            if checked[name] != sha:
                raise ValueError(f"Conflicting prepared asset checksums: {name}")
            return
        path = pack / name
        if (
            Path(name).is_absolute()
            or path.resolve() != path
            or not path.is_file()
            or digest(path) != sha
        ):
            raise ValueError(f"Invalid prepared asset: {name}")
        checked[name] = sha

    for stem in ("scene", "ambient", "pvp_art", "mission_ui", "battle_art"):
        key = stem + "_sha256"
        if key not in marker:
            if upgrading and stem == "scene":
                continue
            raise ValueError(f"Missing {key} in prepared pack build.json")
        check(stem + ".json", marker[key])

    check("app-icon.png", APP_ICON_SHA256)
    scene = json.loads((pack / "scene.json").read_bytes())
    home_map.load().verify(scene)
    check(scene["font"], scene["provenance"]["font_sha256"])
    check(scene["hud"]["bold_font"], scene["hud"]["bold_font_sha256"])
    for font in scene["presentation"]["fonts"].values():
        check(font["path"], font["sha256"])
    # Fallback fonts and their licenses can be absent from the scene index.
    sources = [scene["textures"], scene["audio"]["clips"], manifest["files"]]
    if "pvp_art_sha256" in marker:
        sources.append(json.loads((pack / "pvp_art.json").read_bytes()))
    if "battle_art_sha256" in marker:
        sources.append(json.loads((pack / "battle_art.json").read_bytes())["textures"])
    for entries in sources:
        for name, entry in entries.items():
            check(name, entry["sha256"])
    return frozenset(checked)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ipa", type=Path, default=ROOT / "warzone.ipa")
    parser.add_argument("--output", type=Path, default=ROOT / "assets/pack")
    args = parser.parse_args()
    print(prepare(args.ipa, args.output))
