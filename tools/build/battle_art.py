"""Export missing unit battle artwork without changing the saved scene seed."""

import hashlib
import json
import struct
import subprocess
import sys
import tempfile
from pathlib import Path
from zipfile import ZipFile

import atlas_regions
import timelines
from animations import with_shadow
from atlas_regions import POSES
from atlas_regions import unit_prefix as atlas_prefix

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "assets"))
from bindings import DIRECTIONS  # noqa: E402


def load_approved(ipa, portraits, *, sources=None):
    root = Path(__file__).resolve().parents[1] / "unit_palettes"
    if not root.exists():
        return None, {}
    approved = {(row["model"], row["extra_palette"]): int(unit) for unit, row in portraits.items()}
    raw = (root / "manifest.json").read_bytes()
    manifest = json.loads(raw)
    if manifest["format"] != "warzone-approved-palettes-handoff-v1":
        raise ValueError("Unsupported unit palette manifest")
    if sources is None:
        sources, _ = timelines.load()
    materials = {}
    with ZipFile(ipa) as bundle:
        for atlas in manifest["atlases"]:
            model, side, pose = (atlas[key] for key in ("model", "side", "pose"))
            key = (model, side, pose)
            if (
                approved.get((model, side)) != atlas["unit_id"]
                or pose not in POSES
                or key in materials
            ):
                raise ValueError(f"Unexpected approved unit atlas: {key}")
            original = "black" if side == "yellow" else "yellow"
            source = atlas_prefix(model, original, pose)
            if source not in sources:
                raise ValueError(f"Missing original palette timeline: {source}")
            track = sources[source]
            table = track.atlas
            table.check_png(source, bundle.read(source + ".png"))
            png = None
            for ext in ("png", "json", "xml"):
                entry = atlas["files"][ext]
                path = Path("units", model, side, f"{model}_{side}_{pose}.{ext}")
                if path.as_posix() != entry["path"]:
                    raise ValueError(f"Unexpected approved unit atlas path: {entry['path']}")
                if ext == "png":
                    png = (root / path).read_bytes()
                    actual = hashlib.sha256(png).hexdigest()
                else:
                    # The handoff hashes the original files after palette renaming.
                    actual = table.palette_xml_sha256 if ext == "xml" else track.palette_sha256
                if not actual or actual != entry["sha256"]:
                    raise ValueError(f"Approved unit atlas checksum changed: {path}")
            if atlas_regions.png_size(png) != table.size or table.size != (
                atlas["width"],
                atlas["height"],
            ):
                raise ValueError(f"Approved unit atlas dimensions changed: {key}")
            symbols = {
                name.replace(f"{model}_{original}_", f"{model}_{side}_"): graph
                for name, graph in track.symbols.items()
            }
            materials[key] = (png, symbols)
    if len(materials) != len(approved) * len(POSES):
        raise ValueError("Incomplete approved unit atlas set")
    return hashlib.sha256(raw).hexdigest(), materials


def register_texture(pack, textures, existing, raw, sparrow):
    sha = hashlib.sha256(raw).hexdigest()
    if sha in existing:
        return existing[sha]
    name = f"assets/{sha}.png"
    if name not in textures:
        width, height = struct.unpack_from(">II", raw, 16)
        textures[name] = {"width": width, "height": height, "sha256": sha}
        if sparrow:
            textures[name]["sparrow_rgba4444"] = True
        (pack / name).write_bytes(raw)
    return name


def thumbnail(pack, texture, body, *, square=True):
    """Composite the first body frame over a transparent background."""
    parts = []

    def visit(index, x, y):
        node = body["nodes"][index]
        if node["kind"] == "image":
            part = node["sprite"]
            dx, dy, _, _ = part["rect"]
            parts.append((*part["src"], round(x + dx), round(y + dy)))
        elif node["kind"] == "change":
            visit(node["target"], x, y)
        else:
            dx, dy = node["pos"]
            for child in node["frames"][0]:
                visit(child, x + dx, y + dy)

    for root in body["roots"]:
        visit(root, 0, 0)
    left = min(x for _, _, _, _, x, _ in parts)
    top = min(y for _, _, _, _, _, y in parts)
    width = max(x + w for _, _, w, _, x, _ in parts) - left
    height = max(y + h for _, _, _, h, _, y in parts) - top
    canvas_width, canvas_height = (max(width, height) + 4,) * 2 if square else (width, height)
    filters = [
        "[0:v]format=rgba,split="
        + str(len(parts))
        + "".join(f"[src{i}]" for i in range(len(parts)))
    ]
    background = "[1:v]"
    for i, (sx, sy, w, h, x, y) in enumerate(parts):
        filters.append(f"[src{i}]crop={w}:{h}:{sx}:{sy}:exact=1[part{i}]")
        x = x - left + (canvas_width - width) // 2
        y = y - top + (canvas_height - height) // 2
        filters.append(f"{background}[part{i}]overlay={x}:{y}:format=rgb:shortest=1[frame{i}]")
        background = f"[frame{i}]"
    return subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-threads",
            "1",
            "-i",
            pack / texture,
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            f"{canvas_width}x{canvas_height}",
            "-i",
            "pipe:0",
            "-filter_complex_threads",
            "1",
            "-filter_complex",
            ";".join(filters),
            "-map",
            background,
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgba",
            "-threads",
            "1",
            "-f",
            "image2pipe",
            "-c:v",
            "png",
            "pipe:1",
        ],
        input=bytes(canvas_width * canvas_height * 4),
        capture_output=True,
        check=True,
        timeout=30,
    ).stdout


def zombie_squad_thumbnail(pack, texture, bodies, formation):
    """Scale complete sprites before layering the three squad members."""
    size = 224
    canvas = f"{size}x{size}"
    with tempfile.TemporaryDirectory(prefix="warzone-squad-") as directory:
        inputs = []
        filters = ["[0:v]format=rgba[base]"]
        background = "[base]"
        frames = {}
        for i, layer in enumerate(formation, 1):
            direction = layer["facing"]
            x, y, height = layer["x"], layer["y"], layer["height"]
            if direction not in frames:
                raw = thumbnail(pack, texture, bodies[direction], square=False)
                frame = Path(directory) / f"{direction}.png"
                frame.write_bytes(raw)
                frames[direction] = frame, struct.unpack_from(">II", raw, 16)
            frame, (source_width, source_height) = frames[direction]
            width = round(source_width * height / source_height)
            if x < 0 or y < 0 or x + width > size or y + height > size:
                raise ValueError(f"Zombie sprite exceeds thumbnail bounds: {direction}")
            inputs.extend(("-i", frame))
            # Scale premultiplied RGB so transparent texels do not darken the outline.
            filters.extend(
                [
                    f"[{i}:v]format=gbrap,premultiply=inplace=1:planes=7,"
                    f"scale={width}:{height}:flags=lanczos,"
                    f"unpremultiply=inplace=1:planes=7,format=rgba[sprite{i}]",
                    f"{background}[sprite{i}]overlay={x}:{y}:format=rgb:shortest=1[layer{i}]",
                ]
            )
            background = f"[layer{i}]"
        return subprocess.run(
            [
                "ffmpeg",
                "-nostdin",
                "-v",
                "error",
                "-f",
                "rawvideo",
                "-pixel_format",
                "rgba",
                "-video_size",
                canvas,
                "-i",
                "pipe:0",
                *inputs,
                "-filter_complex_threads",
                "1",
                "-filter_complex",
                ";".join(filters),
                "-map",
                background,
                "-frames:v",
                "1",
                "-pix_fmt",
                "rgba",
                "-threads",
                "1",
                "-f",
                "image2pipe",
                "-c:v",
                "png",
                "pipe:1",
            ],
            input=bytes(size * size * 4),
            capture_output=True,
            check=True,
            timeout=30,
        ).stdout


def build(bundle, scene, pack, approved, config, *, sources=None):
    combat = scene["combat"]
    models = [
        (str(unit), d["model"]) for unit, d in combat["defs"].items() if d["group"] == "units"
    ]
    models += [(model, model) for model in scene.get("upgrades", {}).get("models", {})]
    names = set(bundle.namelist())
    if sources is None:
        sources, _ = timelines.load()
    textures, tracks, thumbnails, shop_thumbnails = {}, [], {}, {}
    existing = {info["sha256"]: key for key, info in scene["textures"].items()}
    portraits = config["portraits"]
    for alias, portrait in portraits.items():
        if combat["defs"].get(alias, {}).get("model") != portrait["model"]:
            raise ValueError(f"Portrait model does not match the scene for unit {alias}")
    for alias, model in sorted(set(models)):
        portrait = portraits.get(alias, {})
        portrait_side = "black" if "squad" in portrait and not approved else "yellow"
        for side in ("yellow", "black"):
            for pose in POSES:
                keys = {
                    d: f"{alias}/{side}/{d}" if pose == "idle" else f"{model}/{side}/{d}/{pose}"
                    for d in DIRECTIONS
                }
                catalog = combat["sprites"] if pose == "idle" else combat["animations"]
                material = approved.get((model, side, pose))
                prefix = atlas_prefix(model, side, pose)
                if not material and prefix not in sources:
                    if prefix + ".png" in names:
                        raise ValueError(f"Missing animation timeline for {prefix}")
                    continue  # Some heroes have only their canonical palette.
                symbols = dict(material[1] if material else sources[prefix].symbols)
                # Five trooper attack clips have a trailing space in their shadow
                # key. The saved scene already has body-only tracks for them.
                repaired = set()
                for direction in DIRECTIONS:
                    shadow = f"{model}_{side}_shadow_{direction}_{pose}"
                    if shadow not in symbols and shadow + " " in symbols:
                        symbols[shadow] = symbols[shadow + " "]
                        repaired.add(direction)
                pending = {
                    d
                    for d, key in keys.items()
                    if material or d in repaired or not catalog.get(key)
                }
                draw = portrait if side == portrait_side and pose == "idle" else {}
                formation = draw.get("squad")
                if not pending and not draw:
                    continue
                if material:
                    raw = material[0]
                else:
                    raw = bundle.read(prefix + ".png")
                    sources[prefix].atlas.check_png(prefix, raw)
                texture = register_texture(pack, textures, existing, raw, True)
                bodies = {}
                thumbnail_directions = {slot["facing"] for slot in formation or ()}
                for direction, key in keys.items():
                    make_hero_thumbnail = direction == draw.get("inventory")
                    make_hero_shop_thumbnail = direction == draw.get("shop")
                    if (
                        direction not in pending
                        and direction not in thumbnail_directions
                        and not make_hero_thumbnail
                        and not make_hero_shop_thumbnail
                    ):
                        continue
                    body_name = f"{model}_{side}_{direction}_{pose}"
                    shadow_name = f"{model}_{side}_shadow_{direction}_{pose}"
                    if body_name not in symbols or shadow_name not in symbols:
                        if (
                            material
                            or direction in thumbnail_directions
                            or make_hero_thumbnail
                            or make_hero_shop_thumbnail
                        ):
                            raise ValueError(f"Required body or shadow graph missing: {body_name}")
                        continue
                    body = timelines.with_offset(symbols[body_name], config["unit_offset_y"])
                    if direction in thumbnail_directions:
                        bodies[direction] = body
                    if make_hero_thumbnail:
                        raw_thumbnail = thumbnail(pack, texture, body)
                        thumbnails[alias] = register_texture(
                            pack, textures, existing, raw_thumbnail, False
                        )
                    if make_hero_shop_thumbnail:
                        raw_thumbnail = thumbnail(pack, texture, body, square=False)
                        shop_thumbnails[alias] = register_texture(
                            pack, textures, existing, raw_thumbnail, False
                        )
                    if direction not in pending:
                        continue
                    clip = with_shadow(body, symbols[shadow_name])
                    # Firing and death use the authored rate, including nested clips.
                    if pose == "run":
                        clip["fps"] *= config["run_speed"]
                    tracks.append(
                        {
                            "key": key,
                            **({"replace": True} if material or direction in repaired else {}),
                            "pose": pose,
                            "frames": max(
                                len(node["frames"])
                                for node in clip["nodes"]
                                if node["kind"] == "clip"
                            ),
                            "clip": {"texture": texture, "symbol": body_name + "+shadow", **clip},
                        }
                    )
                if formation:
                    raw_thumbnail = zombie_squad_thumbnail(pack, texture, bodies, formation)
                    thumbnails[alias] = register_texture(
                        pack, textures, existing, raw_thumbnail, False
                    )
    unique = {track["key"]: track for track in tracks}
    return {
        "format": "warzone-battle-art-v1",
        "textures": textures,
        "tracks": [unique[key] for key in sorted(unique)],
        "thumbnails": thumbnails,
        "shop_thumbnails": shop_thumbnails,
    }


def zombie_ability_icon(bundle, icon):
    """Use the helmeted foreground soldier from the original south-facing idle frame."""
    atlas = atlas_prefix(icon["model"], "black", "idle")
    raw = bundle.read(atlas + ".png")
    width, height = struct.unpack_from(">II", raw, 16)
    x, y, size = icon["x"], icon["y"], icon["size"]
    if x + size > width or y + size > height:
        raise ValueError("Zombie ability icon exceeds source atlas bounds")
    return subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-threads",
            "1",
            "-i",
            "pipe:0",
            "-filter_threads",
            "1",
            "-vf",
            f"format=rgba,crop={size}:{size}:{x}:{y},scale=64:64:flags=lanczos,format=gbrap,"
            "geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':"
            "a='alpha(X,Y)*clip(32.5-hypot(X-31.5,Y-31.5),0,1)'",
            "-frames:v",
            "1",
            "-pix_fmt",
            "rgba",
            "-threads",
            "1",
            "-f",
            "image2pipe",
            "-c:v",
            "png",
            "pipe:1",
        ],
        input=raw,
        capture_output=True,
        check=True,
        timeout=30,
    ).stdout
