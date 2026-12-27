"""Read reviewed sprite regions or extract a fresh catalog into a separate directory."""

import argparse
import hashlib
import json
import re
import struct
from dataclasses import dataclass
from pathlib import Path
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2] / "config/assets/atlases"
PREFIX = "Payload/warzone.app/data/game/"
POSES = ("idle", "run", "attack", "death")
GROUPS = ("buildings", *("units_" + pose for pose in POSES))
FIELDS = ("x", "y", "width", "height", "frameX", "frameY")
COLUMNS = ["id", *FIELDS]


def unit_prefix(model, side, pose):
    return f"{PREFIX}units/{model}/{side}/{model}_{side}_{pose}"


def _sha(data):
    return hashlib.sha256(data).hexdigest()


def png_size(png):
    if not png.startswith(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") or len(png) < 24:
        raise ValueError("Invalid atlas PNG header")
    return struct.unpack_from(">II", png, 16)


@dataclass(frozen=True)
class Atlas:
    size: tuple
    png_sha256: str
    xml_sha256: str
    palette_xml_sha256: str | None
    regions: dict

    def check_png(self, prefix, png):
        if _sha(png) != self.png_sha256 or png_size(png) != self.size:
            raise ValueError(f"Atlas regions do not match PNG: {prefix}")


def group_for(path):
    if not isinstance(path, str) or not re.fullmatch(
        r"(units|animations)/[a-zA-Z0-9_]+/(black|yellow)/[a-zA-Z0-9_]+", path
    ):
        raise ValueError(f"Invalid atlas path: {path!r}")
    folder, model, side, stem = path.split("/")
    pose = stem.rsplit("_", 1)[-1]
    if folder == "animations" and pose in ("idle", "working"):
        return "buildings"
    if folder == "units" and pose in POSES and stem == f"{model}_{side}_{pose}":
        return "units_" + pose
    raise ValueError(f"Unexpected atlas model or pose: {path}")


def _atlas(row, group):
    keys = {"path", "size", "png_sha256", "xml_sha256", "regions"}
    if not isinstance(row, dict) or set(row) not in (keys, keys | {"palette_xml_sha256"}):
        raise ValueError(f"{group}: invalid atlas fields")
    path = row["path"]
    if group_for(path) != group or (group == "buildings" and "palette_xml_sha256" in row):
        raise ValueError(f"{group}: misplaced atlas {path}")
    for key in ("png_sha256", "xml_sha256", "palette_xml_sha256"):
        if key in row and (
            not isinstance(row[key], str) or not re.fullmatch("[0-9a-f]{64}", row[key])
        ):
            raise ValueError(f"{path}: invalid {key}")
    size = row["size"]
    if (
        not isinstance(size, list)
        or len(size) != 2
        or not all(type(n) is int and 0 < n <= 16384 for n in size)
    ):
        raise ValueError(f"{path}: invalid atlas size")
    if not isinstance(row["regions"], list) or not row["regions"]:
        raise ValueError(f"{path}: expected sprite regions")
    regions = {}
    for index, values in enumerate(row["regions"]):
        if (
            not isinstance(values, list)
            or len(values) != len(COLUMNS)
            or any(type(n) is not int for n in values)
        ):
            raise ValueError(f"{path}: invalid sprite row {index}")
        ident, x, y, w, h, fx, fy = values
        if ident < 0 or str(ident) in regions:
            raise ValueError(f"{path}: invalid or duplicate sprite ID {ident}")
        if not (
            0 <= x < x + w <= size[0]
            and 0 <= y < y + h <= size[1]
            and max(abs(fx), abs(fy)) <= 16384
        ):
            raise ValueError(f"{path}: invalid sprite bounds or frame offsets for {ident}")
        regions[str(ident)] = dict(zip(FIELDS, values[1:], strict=True))
    return Atlas(
        tuple(size), row["png_sha256"], row["xml_sha256"], row.get("palette_xml_sha256"), regions
    )


def unique_fields(items):
    row = {}
    for key, value in items:
        if key in row:
            raise ValueError(f"Duplicate atlas field {key!r}")
        row[key] = value
    return row


def _read(root):
    if {p.stem for p in root.glob("*.json")} != set(GROUPS):
        raise ValueError(f"Missing or unexpected atlas groups in {root}")
    digest = hashlib.sha256()
    catalog = {}
    for group in GROUPS:
        raw = (root / f"{group}.json").read_bytes()
        data = json.loads(raw, object_pairs_hook=unique_fields)
        if (
            not isinstance(data, dict)
            or set(data) != {"schema", "columns", "atlases"}
            or type(data["schema"]) is not int
            or data["schema"] != 1
            or data["columns"] != COLUMNS
            or not isinstance(data["atlases"], list)
        ):
            raise ValueError(f"{group}: unexpected atlas schema")
        for row in data["atlases"]:
            atlas = _atlas(row, group)
            path = PREFIX + row["path"]
            if path in catalog:
                raise ValueError(f"Duplicate atlas {path}")
            catalog[path] = atlas
        digest.update(group.encode() + b"\0" + hashlib.sha256(raw).digest())
    if not catalog:
        raise ValueError("Empty sprite catalog")
    return catalog, digest.hexdigest()


def load(root=ROOT):
    return _read(root)[0]


def fingerprint(root=ROOT):
    """Validate all tracked tables without opening an archive or a palette directory."""
    return _read(root)[1]


def require(catalog, prefix, png):
    atlas = catalog.get(prefix)
    if atlas is None:
        raise ValueError(f"Missing tracked atlas for {prefix}")
    atlas.check_png(prefix, png)
    return atlas


def _extract(path, xml, png, available):
    # XML belongs exclusively to the explicit, offline catalog import.
    from xml.etree import ElementTree

    root = ElementTree.fromstring(xml)
    basename = path.rsplit("/", 1)[-1]
    if root.tag != "TextureAtlas" or root.get("imagePath") != basename + ".png":
        raise ValueError(f"{path}: atlas imagePath does not match PNG")
    row = dict(path=path, size=list(png_size(png)), png_sha256=_sha(png), xml_sha256=_sha(xml))
    folder, model, side, _ = path.split("/")
    if folder == "units":
        other = "yellow" if side == "black" else "black"
        pose = basename.rsplit("_", 1)[-1]
        if unit_prefix(model, other, pose) + ".png" not in available:
            # Approved handoffs rename the original imagePath. Retain the SHA
            # of those exact XML bytes, including TexturePacker whitespace.
            original, replacement = f"{model}_{side}_".encode(), f"{model}_{other}_".encode()
            if xml.count(original) != 1:
                raise ValueError(f"{path}: ambiguous palette rename")
            row["palette_xml_sha256"] = _sha(xml.replace(original, replacement))
    regions = []
    for region in root:
        key = region.get("name", "")
        if (
            region.tag != "SubTexture"
            or region.get("rotated", "false") != "false"
            or not re.fullmatch("0|[1-9][0-9]*", key)
            or not set(FIELDS[:4]) <= set(region.keys())
        ):
            raise ValueError(f"{path}: invalid or rotated sprite {key!r}")
        regions.append([int(key), *(int(region.get(k, 0)) for k in FIELDS)])
    row["regions"] = sorted(regions)
    return row


def _render(rows):
    def compact(value):
        return json.dumps(value, separators=(",", ":"), allow_nan=False)

    lines = ["{", '  "schema": 1,', f'  "columns": {compact(COLUMNS)},', '  "atlases": [']
    for i, row in enumerate(rows):
        lines.append("    {")
        lines.extend(f'      "{k}": {compact(v)},' for k, v in row.items() if k != "regions")
        lines.append('      "regions": [')
        lines.append(",\n".join("        " + compact(values) for values in row["regions"]))
        lines.extend(["      ]", "    }" + ("," if i + 1 < len(rows) else "")])
    return "\n".join([*lines, "  ]", "}", ""])


def import_catalog(ipa, manifest_path, out):
    manifest = json.loads(manifest_path.read_bytes())
    with ipa.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != manifest["ipa_sha256"]:
            raise ValueError("Source archive does not match the selected asset manifest")
    active = {v["sha256"] for v in manifest["files"].values()}
    tables = {group: [] for group in GROUPS}
    with ZipFile(ipa) as bundle:
        files = set(bundle.namelist())
        for entry in sorted(files):
            if not entry.startswith(
                (PREFIX + "units/", PREFIX + "animations/")
            ) or not entry.endswith(".json"):
                continue
            prefix = entry[:-5]
            if prefix + ".png" not in files:
                continue
            path = prefix[len(PREFIX) :]
            png = bundle.read(prefix + ".png")
            if path.startswith("animations/") and (
                not path.endswith(("_idle", "_working")) or _sha(png) not in active
            ):
                continue
            if prefix + ".xml" not in files:
                raise ValueError(f"Missing XML for {prefix}")
            group = group_for(path)
            row = _extract(path, bundle.read(prefix + ".xml"), png, files)
            _atlas(row, group)
            tables[group].append(row)
    if not any(tables.values()):
        raise ValueError("No matching sprite atlases")
    out.mkdir(parents=True, exist_ok=False)
    for group, rows in tables.items():
        (out / f"{group}.json").write_text(_render(rows), encoding="utf-8")
    return fingerprint(out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--import-ipa", type=Path)
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if args.import_ipa and args.manifest and args.out:
        print(import_catalog(args.import_ipa, args.manifest, args.out))
    elif any(vars(args).values()):
        parser.error("Use --import-ipa, --manifest and --out together")
    else:
        print(fingerprint())
