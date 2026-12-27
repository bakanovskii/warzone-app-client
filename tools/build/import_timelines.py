"""Extract animation descriptions and selected UI symbols into a new review directory."""

import argparse
import hashlib
import json
import sys
from pathlib import Path
from zipfile import ZipFile

import atlas_regions
import timelines

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "assets"))
import scene_bindings  # noqa: E402
import ui_layouts  # noqa: E402


def project_symbol(source):
    """Keep ordered frame entries and resolve exporter instance IDs in drawing order."""
    count = 0
    instances = {}

    def visit(node, depth=0):
        nonlocal count
        if depth > 24 or count >= 12000:
            raise ValueError("Animation graph exceeds supported size")
        index = count
        count += 1
        uid = str(node["instId"])
        pos = [node.get("pos", {}).get(k, 0) for k in ("x", "y")]
        if "frames" in node:
            instances[uid] = index
            frames = []
            for frame in node["frames"]:
                children = frame.get("children", [frame] if "imageFileName" in frame else [])
                frames.append([visit(child, depth + 1) for child in children])
            return ["clip", *pos, frames]
        if "imageFileName" in node:
            instances[uid] = index
            pivot = [node.get("pivot", {}).get(k, 0) for k in ("x", "y")]
            sprite = int(node["imageFileName"].removesuffix(".png"))
            return ["image", *pos, sprite, *(pivot if any(pivot) else [])]
        if uid not in instances:
            raise ValueError(f"Unknown animation instance {uid}")
        return ["change", *pos, instances[uid]]

    # SPAnimation renders the root without its exported position.
    return {"fps": source["frameRate"], "frames": visit(source)[3]}


def _render(rows):
    def compact(value):
        return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False)

    lines = ["{", '  "schema": 1,', '  "timelines": [']
    for i, row in enumerate(rows):
        lines.append("    {")
        lines.extend(f'      "{k}": {compact(v)},' for k, v in row.items() if k != "symbols")
        lines.append('      "symbols": {')
        lines.append(
            ",\n".join(f"        {compact(k)}: {compact(v)}" for k, v in row["symbols"].items())
        )
        lines.extend(["      }", "    }" + ("," if i + 1 < len(rows) else "")])
    return "\n".join([*lines, "  ]", "}", ""])


def export_timelines(bundle, catalog, out):
    groups = {name: [] for name in atlas_regions.GROUPS}
    for prefix, atlas in sorted(catalog.items()):
        atlas.check_png(prefix, bundle.read(prefix + ".png"))
        raw = bundle.read(prefix + ".json")
        path = prefix[len(atlas_regions.PREFIX) :]
        row = {"path": path, "source_sha256": hashlib.sha256(raw).hexdigest()}
        if atlas.palette_xml_sha256:
            _, model, side, _ = path.split("/")
            other = "yellow" if side == "black" else "black"
            renamed = raw.replace(f"{model}_{side}_".encode(), f"{model}_{other}_".encode())
            row["palette_sha256"] = hashlib.sha256(renamed).hexdigest()
        symbols = json.loads(raw, object_pairs_hook=atlas_regions.unique_fields)["symbols"]
        row["symbols"] = {name: project_symbol(symbol) for name, symbol in symbols.items()}
        groups[atlas_regions.group_for(path)].append(row)
    out.mkdir()
    for group, rows in groups.items():
        (out / f"{group}.json").write_text(_render(rows), encoding="utf-8")
    return timelines.load(out, catalog)[1]


def _yaml(value, indent=0):
    keys = value.items() if isinstance(value, dict) else (("-", v) for v in value)
    for key, v in keys:
        start = " " * indent + ("-" if key == "-" else key + ":")
        if isinstance(v, (dict, list)) and v:
            yield start
            yield from _yaml(v, indent + 2)
        else:
            yield start + " " + json.dumps(v, ensure_ascii=False, allow_nan=False)


def _node(source):
    # Keep only fields consumed by the mission UI exporter.
    row = {
        k: source[k]
        for k in (
            "id",
            "size",
            "pos",
            "pivot",
            "imageFileName",
            "isButton",
            "text",
            "align",
            "fontName",
            "fontSize",
            "lineHeight",
            "letterSpacing",
            "fontColor",
            "fontBold",
            "fontItalic",
            "multiline",
            "glow",
            "shadow",
        )
        if k in source
    }
    if source.get("className") == "TextField":
        row["className"] = "TextField"
    if source.get("metaId") == "placeholder":
        row["metaId"] = "placeholder"
    if source.get("bkg"):
        row["bkg"] = _node(source["bkg"])
    children = source.get("children", []) + source.get("textFields", [])
    if children:
        row["children"] = [_node(n) for n in children]
    return row


def _screen(root):
    elements = {}

    def visit(node, x=0, y=0):
        pos, pivot = node.get("pos", {}), node.get("pivot", {})
        x, y = x + pos.get("x", 0), y + pos.get("y", 0)
        key = ui_layouts.LOADER.get(node.get("id")) or ui_layouts.LOADER.get(
            node.get("imageFileName")
        )
        if key:
            if key in elements:
                raise ValueError(f"Ambiguous loading element {key}")
            elements[key] = {
                "x": x + pivot.get("x", 0),
                "y": y + pivot.get("y", 0),
                "width": node["size"]["width"],
                "height": node["size"]["height"],
                **{k: node[k] for k in ("fontSize", "lineHeight", "align") if k in node},
            }
        for child in node.get("children", []):
            visit(child, x, y)

    visit(root)
    return {"width": root["size"]["width"], "height": root["size"]["height"], "elements": elements}


def export_layouts(bundle, out):
    def read(name):
        return json.loads(bundle.read("Payload/warzone.app/data/ui/" + name))["symbols"]

    hud = read("hud/top_hud.json")["bc_gui_001_main_hud_top_panel2"]
    hints = read("map_hints/map_hints.json")
    ranks = read("icons/bc_gui_050_rank_icons/rank_icons.json")
    screens = read("progress/progressscreen.json")
    layouts = {
        "mission_markers": {
            n["id"]: _node(n) for n in hud["children"] if n.get("id") in ui_layouts.MARKERS
        },
        "map_hints": {name: _node(hints["bc_gui_020_hint_" + name]) for name in ui_layouts.HINTS},
        "rank_icons": {key: _node(n) for key, n in ranks.items()},
        "loading": {name: _screen(screens[key]) for name, key in ui_layouts.SCREENS.items()},
    }
    out.mkdir()
    for name, symbols in layouts.items():
        text = "\n".join(["---", "schema: 1", "", *_yaml({"symbols": symbols}), ""])
        (out / f"{name}.yml").write_text(text, encoding="utf-8")
    ui_layouts.loading(out)
    return scene_bindings.fingerprint(ui_layouts.mission(scene_bindings.rank_icons(), out))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ipa", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--atlases", type=Path, default=atlas_regions.ROOT)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    with args.ipa.open("rb") as stream:
        if (
            hashlib.file_digest(stream, "sha256").hexdigest()
            != json.loads(args.manifest.read_bytes())["ipa_sha256"]
        ):
            raise ValueError("Source archive differs from manifest")
    args.out.mkdir(parents=True, exist_ok=False)
    with ZipFile(args.ipa) as bundle:
        print(
            "timelines",
            export_timelines(bundle, atlas_regions.load(args.atlases), args.out / "timelines"),
        )
        print("mission_ui", export_layouts(bundle, args.out / "layouts"))


if __name__ == "__main__":
    main()
