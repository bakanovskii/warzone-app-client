"""Rebuild cached artwork from the checksum-verified Flash sources in the pack table."""

import hashlib
import json
import os
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
CACHE = HERE.parents[1] / "assets/flash-cache"
JAVA = HERE / "FlashSprites.java"
TILES = HERE / "flash_tiles.cpp"


def _blocks(swf):
    # This map uses compressed SWF, JPEG3 for RGB + alpha and SymbolClass for positions.
    if swf[:3] != b"CWS":
        raise ValueError("Expected CWS map")
    body = zlib.decompress(swf[8:])
    if len(body) + 8 != int.from_bytes(swf[4:8], "little"):
        raise ValueError("Truncated map")
    offset = ((body[0] >> 3) * 4 + 12) // 8 + 4  # RECT, frame rate, frame count
    while offset < len(body):
        (header,) = struct.unpack_from("<H", body, offset)
        offset += 2
        size = header & 63
        if size == 63:
            (size,) = struct.unpack_from("<I", body, offset)
            offset += 4
        if offset + size > len(body):
            raise ValueError("Truncated SWF tag")
        yield header >> 6, body[offset : offset + size]
        offset += size


def _map(src, config, folder):
    images, coordinates = {}, {}
    for kind, data in _blocks(src.read_bytes()):
        if kind == 35:
            idx, size = struct.unpack_from("<HI", data)
            images[idx] = data[6 : 6 + size], data[6 + size :]
        elif kind == 76:
            offset = 2
            for _ in range(int.from_bytes(data[:2], "little")):
                end = data.index(0, offset + 2)
                idx = int.from_bytes(data[offset : offset + 2], "little")
                if idx:
                    _, x, y = data[offset + 2 : end].decode().rsplit("_", 2)
                    coordinates[int(x), int(y)] = idx
                offset = end + 1
    if coordinates.keys() != {(x, y) for x in range(1, 9) for y in range(1, 5)}:
        raise ValueError("Expected 32 named map images")
    water = json.loads(config.read_bytes())["paths"]["water"]
    mask = bytearray(b"0" * 10000)
    for x, intervals in enumerate(water):
        for start, stop in zip(intervals[::2], intervals[1::2], strict=True):
            if not (x < 100 and 0 <= start <= stop <= 100):
                raise ValueError("Invalid water span")
            mask[100 * x + start : 100 * x + stop] = b"1" * (stop - start)

    folder.mkdir()
    with tempfile.TemporaryDirectory(dir=folder) as temp:
        tmp = Path(temp)
        (tmp / "mask").write_bytes(mask)
        with (tmp / "src.bin").open("wb") as stream:
            for (x, y), idx in sorted(coordinates.items()):
                jpg, alpha = images[idx]
                stream.write(
                    struct.pack("=4I", (x - 1) * 2000, (y - 1) * 2000, len(jpg), len(alpha))
                )
                stream.write(jpg)
                stream.write(alpha)
        tool = tmp / "tiles"
        subprocess.run(
            [
                os.environ.get("CXX", "g++"),
                "-std=c++17",
                "-O2",
                TILES,
                "-lpng",
                "-ljpeg",
                "-lz",
                "-o",
                tool,
            ],
            check=True,
        )
        subprocess.run([tool], cwd=tmp, check=True)
        for output in (tmp / "index.tsv", *tmp.glob("page*.png")):
            output.rename(folder / output.name)


def _sprites(files, folder):
    lib = Path(os.environ.get("FFDEC_LIB", "/usr/share/java/ffdec/lib")).resolve()
    if not (lib / "ffdec_lib.jar").is_file():
        raise FileNotFoundError("Set FFDEC_LIB to the directory containing ffdec_lib.jar")
    with tempfile.TemporaryDirectory(dir=folder) as home:
        subprocess.run(
            [
                "java",
                "-Xmx512m",
                "-Djava.awt.headless=true",
                f"-Duser.home={home}",
                "-cp",
                lib / "*",
                JAVA,
                *files,
            ],
            cwd=folder,
            check=True,
        )


def _manifest(folder):
    return {
        f.relative_to(folder).as_posix(): hashlib.sha256(f.read_bytes()).hexdigest()
        for f in sorted(folder.rglob("*"))
        if f.is_file() and f.name != "manifest.json"
    }


def extract(sources: dict[str, Path], cache: Path = CACHE) -> Path:
    """Return sprites, bounds and map atlases. Recheck all PNGs before reusing a cache."""
    files = {
        p.name: p.absolute()
        for p in sources.values()
        if p.suffix == ".swf" or p.name == "defaultmap.json"
    }
    fingerprint = hashlib.sha256()
    for path in (Path(__file__), JAVA, TILES, *sorted(files.values(), key=lambda p: p.name)):
        fingerprint.update(path.name.encode() + b"\0" + hashlib.sha256(path.read_bytes()).digest())
    version = fingerprint.hexdigest()
    cache = cache.resolve()
    cache.mkdir(parents=True, exist_ok=True)
    for entry in cache.glob(version + "-*"):
        try:
            manifest = json.loads((entry / "manifest.json").read_bytes())
        except (OSError, ValueError):
            continue
        if manifest and manifest == _manifest(entry):
            return entry

    with tempfile.TemporaryDirectory(dir=cache) as temp:
        folder = Path(temp) / "out"
        folder.mkdir()
        map_file = files.pop("bg_defaultmap.swf", None)
        config = files.pop("defaultmap.json", None)
        if map_file:
            if not config:
                raise ValueError("bg_defaultmap.swf requires defaultmap.json")
            _map(map_file, config, folder / "map")
        if files:
            _sprites([files[k] for k in sorted(files)], folder)
        (folder / "manifest.json").write_text(json.dumps(_manifest(folder), indent=2))
        # Publish only complete entries. Concurrent builds can finish independently.
        return folder.rename(cache / (version + "-" + Path(temp).name))
