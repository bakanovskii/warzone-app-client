"""Content-address web resources independently of the surrounding release."""

import hashlib
import json
import re
import struct

GAME_FILES = ("game.data", "game.wasm", "game.js")
CHUNK_SIZE = 4 * 1024 * 1024
BUNDLE = "warzone-cache.wzcache"


def game_manifest(dist):
    result = {}
    for name in GAME_FILES:
        path = dist / name
        chunks = []
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            while block := stream.read(CHUNK_SIZE):
                digest.update(block)
                chunks.append(hashlib.sha256(block).hexdigest())
        result[name] = {
            "size": path.stat().st_size,
            "sha256": digest.hexdigest(),
            "chunk_size": CHUNK_SIZE,
            "chunks": chunks,
        }
    return result


def cache_bundle(dist, manifest):
    entries = [dict(name=name, size=m["size"], sha256=m["sha256"]) for name, m in manifest.items()]
    header = json.dumps(entries, separators=(",", ":")).encode()
    prefix = b"WZCACHE1" + struct.pack(">I", len(header)) + header
    path = dist / BUNDLE
    if path.exists() and path.stat().st_size == len(prefix) + sum(e["size"] for e in entries):
        with path.open("rb") as stream:
            valid = stream.read(len(prefix)) == prefix
            for entry in entries:
                digest = hashlib.sha256()
                remaining = entry["size"]
                while remaining:
                    block = stream.read(min(CHUNK_SIZE, remaining))
                    if not block:
                        valid = False
                        break
                    digest.update(block)
                    remaining -= len(block)
                valid = valid and digest.hexdigest() == entry["sha256"]
            if valid:
                return
    temporary = dist / (BUNDLE + ".tmp")
    try:
        with temporary.open("wb") as output:
            output.write(prefix)
            for entry in entries:
                with (dist / entry["name"]).open("rb") as source:
                    while block := source.read(CHUNK_SIZE):
                        output.write(block)
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def compatible_builds(path):
    previous = json.loads(path.read_text())
    if not isinstance(previous, dict) or not isinstance(previous.get("compatible", []), list):
        raise ValueError("Invalid previous version.json")
    builds = [previous.get("build"), *previous.get("compatible", [])]
    if not all(isinstance(item, str) and re.fullmatch("[a-f0-9]{20}", item) for item in builds):
        raise ValueError("Invalid build identifier in previous version.json")
    return set(builds)


def version_distribution(dist, worker, *, soft_update=False):
    probe = dist / "version.json"
    compatible = compatible_builds(probe) if soft_update else set()
    manifest = game_manifest(dist)
    files = {
        path.name: path
        for path in dist.iterdir()
        if path.is_file() and path.name not in {"sw.js", "version.json", BUNDLE, BUNDLE + ".tmp"}
    }
    versions = {}
    visiting = set()
    text_files = {"index.html", "style.css", "loading-layout.css", "app.js", "manifest.webmanifest"}

    def version(name):
        if name in versions:
            return versions[name]
        if name in visiting:
            raise ValueError(f"Circular web resource reference: {name}")
        visiting.add(name)
        path = files[name]
        if name in text_files:
            content = path.read_text()
            if name == "index.html":
                # Normalize an already stamped page before hashing it again.
                content = re.sub(
                    r'(<meta\s+name="warzone-build"\s+content=")[0-9a-f]{20}"',
                    r'\1__CLIENT_BUILD__"',
                    content,
                )
                if content.count("__CLIENT_BUILD__") != 1:
                    raise ValueError("Expected one client build marker in index.html")
            content = content.replace("__GAME_FILE_MANIFEST__", json.dumps(manifest))
            if "__ASSET_VERSIONS__" in content:
                content = content.replace(
                    "__ASSET_VERSIONS__",
                    json.dumps(
                        {key: version(key) for key in sorted(files) if key not in text_files}
                    ),
                )
            if "__GAME_FILE_SIZES__" in content:
                content = content.replace(
                    "__GAME_FILE_SIZES__",
                    json.dumps(
                        {name: files[name].stat().st_size for name in ("game.wasm", "game.data")}
                    ),
                )
            content = re.sub(
                r"([\w.-]+)\?v=__WEB_BUILD__",
                lambda match: f"{match[1]}?v={version(match[1])}",
                content,
            )
            if "__WEB_BUILD__" in content:
                raise ValueError(f"Unresolved web resource reference: {name}")
            path.write_text(content)
        with path.open("rb") as stream:
            versions[name] = hashlib.file_digest(stream, "sha256").hexdigest()[:20]
        visiting.remove(name)
        return versions[name]

    for name in sorted(files):
        version(name)
    # Hash the release with the placeholder intact to avoid self-reference.
    # The worker must cache the exact bytes that the browser will receive.
    tag = hashlib.sha256((worker + json.dumps(versions, sort_keys=True)).encode()).hexdigest()[:20]
    page = files["index.html"]
    page.write_text(page.read_text().replace("__CLIENT_BUILD__", tag))
    versions["index.html"] = hashlib.sha256(page.read_bytes()).hexdigest()[:20]
    release = {"build": tag, "compatible": sorted(compatible - {tag})}
    probe.write_text(json.dumps(release) + "\n")
    precache = ["./", *[f"{name}?v={versions[name]}" for name in sorted(files)]]
    (dist / "sw.js").write_text(
        worker.replace("__BUILD_HASH__", tag).replace("__PRECACHE_FILES__", json.dumps(precache))
    )
    cache_bundle(dist, manifest)
    return versions
