"""Reassemble the Flash campaign terrain, retaining the existing mission catalogue."""

import struct
import tempfile
import zlib
from pathlib import Path

from flash_extract import _blocks, extract


def _sea_tile(source):
    # map_sea_bg is bitmap 2 in this library. Unlike the transparent terrain
    # sprite it was tiled by CampaignMapPanel at runtime. It's a 100px indexed
    # DefineBitsLossless bitmap with 16 RGB entries and no scanline padding.
    for tag, block in _blocks(source.read_bytes()):
        if tag != 20 or int.from_bytes(block[:2], "little") != 2:
            continue
        if struct.unpack_from("<BHHB", block, 2) != (3, 100, 100, 15):
            raise ValueError("Unexpected map_sea_bg format")
        data = zlib.decompress(block[8:])
        if len(data) != 48 + 10000 or max(data[48:]) >= 16:
            raise ValueError("Invalid map_sea_bg palette indices")
        palette = [data[i : i + 3] for i in range(0, 48, 3)]
        return b"P6\n100 100\n255\n" + b"".join(palette[i] for i in data[48:])
    raise ValueError("Missing campaign sea tile")


def campaign_art(pack, scene, battle, sources):
    from flash import Art, image

    source = sources["bc_gui_020_map.swf"]
    art = Art(pack, scene, extract({source.name: source}))
    folder, tag = art.symbol(source.stem)
    terrain = folder / "1.png"
    if art.bounds[source.stem, tag][2:] != (-1031, -985) or struct.unpack_from(
        ">II", terrain.read_bytes(), 16
    ) != (2670, 1836):
        raise ValueError("Unexpected campaign terrain bounds")
    # Keep both textures below 2048px. Their two-pixel overlap hides rounding
    # seams when panning at fractional HUD scales.
    with tempfile.TemporaryDirectory() as tmp:
        tile = Path(tmp) / "sea.ppm"
        tile.write_bytes(_sea_tile(source))
        whole = image("convert", "-size", "2670x1836", f"tile:{tile}", terrain, "-composite")
    tiles = []
    for x in (0, 1334):
        png = image("convert", "png:-", "-crop", f"1336x1836+{x}+0", "+repage", blob=whole)
        texture, _, _ = art.texture(png, textures=battle["textures"])
        tiles.append(texture)
    battle["campaign"] = {"tiles": tiles}
