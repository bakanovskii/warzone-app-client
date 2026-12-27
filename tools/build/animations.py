"""Bind ambient animation graphs to the supplied PNG artwork.

Frames are ordered array entries, not Flash frameIndex timestamps. Nested
MovieClips and AnimationChange references use the symbol's clock independently.
Keep graphs rather than baking a truncated (or huge least-common-period) loop.
"""

import atlas_regions
import timelines


def with_shadow(body, shadow):
    """Combine the original independently clocked shadow and body graphs."""
    count = len(shadow["nodes"])
    shifted = []
    for node in body["nodes"]:
        node = dict(node)
        if node["kind"] == "clip":
            node["frames"] = [[i + count for i in f] for f in node["frames"]]
        elif node["kind"] == "change":
            node["target"] += count
        shifted.append(node)
    return {
        "fps": body["fps"],
        "offset": body["offset"],
        "roots": shadow["roots"] + [i + count for i in body["roots"]],
        "nodes": shadow["nodes"] + shifted,
    }


def build(bundle, scene, manifest, unit_offset_y, *, tracks=None):
    textures = {
        entry["ipa"]: texture
        for texture, entry in manifest["files"].items()
        if "ipa" in entry and texture in scene["textures"]
    }
    # Older prepared atlases were copied via recovery paths. Identity is the
    # original PNG hash, so no recovery directory is needed in a clean checkout.
    hashes = {info["sha256"]: texture for texture, info in scene["textures"].items()}
    if tracks is None:
        tracks, _ = timelines.load()
    clips, sources = [], {}
    for prefix, track in sorted(tracks.items()):
        if not prefix.endswith(("_idle", "_working")):
            continue
        unit = prefix.startswith(atlas_regions.PREFIX + "units/")
        png = prefix + ".png"
        texture = textures.get(png) or hashes.get(track.atlas.png_sha256)
        if texture is None:
            continue
        track.atlas.check_png(prefix, bundle.read(png))
        if scene["textures"][texture]["sha256"] != track.atlas.png_sha256:
            raise ValueError(f"Ambient atlas does not match the scene texture: {texture}")
        sources[prefix + ".json"] = track.source_sha256
        sources[prefix + ".xml"] = track.atlas.xml_sha256
        graphs = {}
        for name, symbol in track.symbols.items():
            graph = timelines.with_offset(symbol, unit_offset_y if unit else 0)
            graphs[name] = graph
            clips.append({"texture": texture, "symbol": name, **graph})
        if unit:
            for name, body in graphs.items():
                if "_shadow_" in name:
                    continue
                prefix, direction, pose = name.rsplit("_", 2)
                shadow = graphs.get(f"{prefix}_shadow_{direction}_{pose}")
                if shadow is None:
                    continue
                # Battle/upgraded artwork stores shadow and body in one Track;
                # base artwork stores them in separate Tracks. Bind both forms.
                clips.append(
                    {
                        "texture": texture,
                        "symbol": name + "+shadow",
                        **with_shadow(body, shadow),
                    }
                )
    if not clips:
        raise ValueError("No original ambient animations found")
    return {"format": "warzone-ambient-v1", "clips": clips, "sources": sources}
