"""Export the Ministry panel without its sample text and placeholder clock."""

import struct
import tempfile
import zlib
from pathlib import Path

from flash_extract import _blocks, extract


def _panel(source):
    # Only the frame, close button, badge and card/timer backings are static.
    # Omit the seven runtime fields from sprite 43 in the export copy.
    raw = source.read_bytes()
    body = zlib.decompress(raw[8:])
    (sprite,) = (data for tag, data in _blocks(raw) if tag == 39 and data[:2] == b"\x2b\0")
    kept = bytearray(sprite[:4])
    pos = 4
    removed = set()
    while pos < len(sprite):
        (header,) = struct.unpack_from("<H", sprite, pos)
        tag, size = header >> 6, header & 63
        start = pos + 2
        if size == 63:
            (size,) = struct.unpack_from("<I", sprite, start)
            start += 4
        end = start + size
        if tag in (26, 70) and (
            depth := struct.unpack_from("<H", sprite, start + 1 + (tag == 70))[0]
        ) in {44, 45, 46, 65, 66, 68, 69}:
            removed.add(depth)
        else:
            kept.extend(sprite[pos:end])
        pos = end
    if len(removed) != 7 or body.count(sprite) != 1:
        raise ValueError("Unexpected MID panel layout")
    offset = body.index(sprite)
    if struct.unpack_from("<HI", body, offset - 6) != (39 * 64 + 63, len(sprite)):
        raise ValueError("Unexpected MID sprite header")
    body = body[: offset - 4] + struct.pack("<I", len(kept)) + kept + body[offset + len(sprite) :]
    return raw[:4] + struct.pack("<I", 8 + len(body)) + zlib.compress(body)


def mid_art(pack, scene, battle, source):
    from flash import Art

    with tempfile.TemporaryDirectory() as folder:
        panel = Path(folder) / source.name
        panel.write_bytes(_panel(source))
        art = Art(pack, scene, extract({source.name: panel}))
    battle["mid"] = []
    for suffix in ("", "_dove_icon"):
        sprite, _ = art.symbol(source.stem + suffix)
        key, w, h = art.texture((sprite / "1.png").read_bytes(), textures=battle["textures"])
        if not suffix and (w, h) != (616, 434):
            raise ValueError(f"Unexpected MID panel size: {w}x{h}")
        battle["mid"].append(key)
