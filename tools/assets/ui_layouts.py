"""Validate the selected mission UI nodes and the responsive loading screen."""

import re

from bindings import ROOT, fields, integer, read
from scene_bindings import rank_nodes

DIRECTORY = ROOT / "layouts"
HINTS = ("unit", "commandos", "sniper", "jeep", "in_battle", "item")
MARKERS = ("pvp_marker", "pve_marker")
SCREENS = {"long": "progressScreen_long", "phone": "progressScreen", "ipad": "progressScreen_iPad"}
LOADER = {
    "progressscreen_progress_group_child0.png": "track",
    "progressscreen_child3.png": "studio",
    "logo_ru": "logo",
    "bar": "bar",
    "percents_txt": "percent",
    "status_txt": "status",
}


def _read(root, name):
    data = read(root / f"{name}.yml")
    fields(data, "schema symbols", name)
    if (
        type(data["schema"]) is not int
        or data["schema"] != 1
        or not isinstance(data["symbols"], dict)
    ):
        raise ValueError(f"{name}: invalid layout schema")
    return data["symbols"]


def _geometry(values, label):
    for key, n in values.items():
        if type(n) not in (int, float) or not -16384 <= n <= 16384:
            raise ValueError(f"{label}: invalid {key}")
        if key in ("width", "height", "fontSize", "lineHeight") and n <= 0:
            raise ValueError(f"{label}: expected positive {key}")


def loading(root=DIRECTORY):
    layouts = _read(root, "loading")
    fields(layouts, " ".join(SCREENS), "loading")
    for name, screen in layouts.items():
        fields(screen, "width height elements", name)
        _geometry({k: screen[k] for k in ("width", "height")}, name)
        fields(screen["elements"], " ".join(LOADER.values()), name)
        for key, node in screen["elements"].items():
            label = f"{name}.{key}"
            extra = " fontSize lineHeight align" if key in ("status", "percent") else ""
            fields(node, "x y width height" + extra, label)
            if extra and node["align"] not in ("left", "center", "right"):
                raise ValueError(f"{label}: invalid text alignment")
            _geometry({k: v for k, v in node.items() if k != "align"}, label)
    return layouts


def _node(node, label):
    keys = {
        "id",
        "size",
        "pos",
        "pivot",
        "imageFileName",
        "metaId",
        "children",
        "isButton",
        "bkg",
        "className",
        "text",
        "align",
        "fontName",
        "fontSize",
        "lineHeight",
        "glow",
        "shadow",
        "letterSpacing",
        "fontColor",
        "fontBold",
        "fontItalic",
        "multiline",
    }
    if not isinstance(node, dict) or "size" not in node or node.keys() - keys:
        raise ValueError(f"{label}: invalid UI node")
    for key in ("size", "pos", "pivot"):
        if key in node:
            fields(node[key], "width height" if key == "size" else "x y", label)
            _geometry(node[key], label)
    if "imageFileName" in node and (
        type(node["imageFileName"]) is not str
        or not re.fullmatch(r"[a-zA-Z0-9_]+\.png", node["imageFileName"])
    ):
        raise ValueError(f"{label}: invalid image name")
    for key in ("id", "text", "fontName"):
        if key in node and type(node[key]) is not str:
            raise ValueError(f"{label}: invalid {key}")
    for key in ("isButton", "fontBold", "fontItalic", "multiline"):
        if key in node and type(node[key]) is not bool:
            raise ValueError(f"{label}: expected boolean {key}")
    if node.get("align", "left") not in ("left", "center", "right"):
        raise ValueError(f"{label}: invalid alignment")
    if (
        node.get("className", "TextField") != "TextField"
        or node.get("metaId", "placeholder") != "placeholder"
    ):
        raise ValueError(f"{label}: unsupported UI role")
    if "fontColor" in node:
        integer(node["fontColor"], 0, 0xFFFFFF, label + ".fontColor")
    _geometry({k: node[k] for k in ("fontSize", "lineHeight", "letterSpacing") if k in node}, label)
    for key in ("shadow", "glow"):
        if key in node:
            fields(
                node[key],
                "color blurX blurY strength alpha"
                + (" offsetX offsetY" if key == "shadow" else ""),
                label,
            )
            integer(node[key]["color"], 0, 0xFFFFFF, label + "." + key + ".color")
            _geometry({k: v for k, v in node[key].items() if k != "color"}, label)
    if node.get("isButton"):
        _node(node.get("bkg"), label + ".bkg")
    elif "bkg" in node:
        raise ValueError(f"{label}: unexpected button background")
    if "children" in node:
        if not isinstance(node["children"], list):
            raise ValueError(f"{label}: expected children")
        for i, child in enumerate(node["children"]):
            _node(child, f"{label}[{i}]")


def mission(ranks, root=DIRECTORY):
    markers = _read(root, "mission_markers")
    fields(markers, " ".join(MARKERS), "mission markers")
    hints = _read(root, "map_hints")
    fields(hints, " ".join(HINTS), "map hints")
    symbols = _read(root, "rank_icons")
    if symbols.keys() != {r["symbol"] for group in ("titles", "grades") for r in ranks[group]}:
        raise ValueError("Rank symbols do not match rank_icons.yml")
    for group in (markers, hints, symbols):
        for key, node in group.items():
            _node(node, key)
    for key, node in markers.items():
        if node.get("id") != key:
            raise ValueError(f"Incorrect marker ID {key}")
        children = {n.get("id"): n for n in node.get("children", [])}
        if (
            not children.get("button", {}).get("isButton")
            or children.get("txtProgress", {}).get("className") != "TextField"
        ):
            raise ValueError(f"Missing button or progress text in {key}")
    for key, hint in hints.items():
        if len(hint.get("children", [])) != 2 or any(
            not {"pos", "pivot"} <= child.keys() for child in hint["children"]
        ):
            raise ValueError(f"Expected two positioned children for {key}")
    frame = hints["item"]["children"][1]
    if frame.get("metaId") != "placeholder" or frame.get("id") != "imageFrame":
        raise ValueError("Missing item imageFrame placeholder")
    return {
        "markers": {"resume_" + key: node for key, node in markers.items()},
        "hints": {"bc_gui_020_hint_" + key: node for key, node in hints.items()},
        "ranks": rank_nodes(ranks, symbols),
    }
