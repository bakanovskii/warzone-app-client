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
        if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
            raise ValueError(f"Missing, empty or linked game file: {name}")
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


def bundle_header(manifest):
    entries = [dict(name=name, size=m["size"], sha256=m["sha256"]) for name, m in manifest.items()]
    header = json.dumps(entries, separators=(",", ":")).encode()
    prefix = b"WZCACHE1" + struct.pack(">I", len(header)) + header
    return entries, prefix


def bundle_matches(path, entries, prefix):
    if not path.is_file() or path.stat().st_size != len(prefix) + sum(e["size"] for e in entries):
        return False
    with path.open("rb") as stream:
        if stream.read(len(prefix)) != prefix:
            return False
        for entry in entries:
            digest = hashlib.sha256()
            remaining = entry["size"]
            while remaining:
                block = stream.read(min(CHUNK_SIZE, remaining))
                if not block:
                    return False
                digest.update(block)
                remaining -= len(block)
            if digest.hexdigest() != entry["sha256"]:
                return False
        return not stream.read(1)


def cache_bundle(dist, manifest):
    entries, prefix = bundle_header(manifest)
    path = dist / BUNDLE
    if bundle_matches(path, entries, prefix):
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


def compatible_ids(previous, identity):
    if not isinstance(previous, dict) or not isinstance(previous.get("compatible", []), list):
        raise ValueError("Invalid previous version.json")
    builds = [previous.get("build"), *previous.get("compatible", [])]
    if not all(isinstance(item, str) and re.fullmatch("[a-f0-9]{20}", item) for item in builds):
        raise ValueError("Invalid build identifier in previous version.json")
    for key, value in identity.items():
        if previous.get(key) != value:
            raise ValueError(f"{key.title()} changes require a mandatory update")
    return set(builds)


def build_tag(worker, versions):
    return hashlib.sha256((worker + json.dumps(versions, sort_keys=True)).encode()).hexdigest()[:20]


def inherited_runtime(dist):
    """Verify the previous release before a shell update can rehash its game files."""
    release = json.loads((dist / "version.json").read_bytes())
    if not isinstance(release, dict) or not all(
        name in release for name in ("balance", "contract", "scene", "build")
    ):
        raise ValueError("Incomplete previous version.json. Build the full web client")
    compatible_ids(release, {})
    # The worker template in the checkout may have changed. Recreate the
    # published template from the two substitutions made by version_distribution.
    generated = (dist / "sw.js").read_text()
    start = generated.find('["./",')
    if start < 0 or release["build"] not in generated:
        raise ValueError("Cannot identify the previous service worker. Build the full web client")
    _, length = json.JSONDecoder().raw_decode(generated[start:])
    worker = generated[:start] + "__PRECACHE_FILES__" + generated[start + length :]
    worker = worker.replace(release["build"], "__BUILD_HASH__")
    versions = verify_distribution(dist, worker, release)
    return {name: versions[name] for name in GAME_FILES}


def verify_distribution(dist, worker, release, published=None):
    """Verify the distribution and return the asset versions used by the browser."""
    tag = release["build"]
    identity = {key: release[key] for key in ("balance", "contract", "scene")}
    compatible_ids(release, identity)
    if published is not None and release.get("compatible"):
        expected = compatible_ids(published, identity) - {tag}
        if set(release["compatible"]) != expected:
            raise ValueError("Soft update was built from a different published version")

    before, marker, after = worker.replace("__BUILD_HASH__", tag).partition("__PRECACHE_FILES__")
    generated = (dist / "sw.js").read_text()
    if not marker or not generated.startswith(before) or not generated.endswith(after):
        raise ValueError("Service worker does not match the candidate build")
    entries = json.loads(generated[len(before) : len(generated) - len(after)])
    if not isinstance(entries, list) or not entries or entries[0] != "./":
        raise ValueError("Invalid service worker file list")
    manifest = game_manifest(dist)
    versions = {}
    for entry in entries[1:]:
        match = re.fullmatch(r"([\w.-]+)\?v=([a-f0-9]{20})", entry)
        if not match or match[1] in versions:
            raise ValueError(f"Invalid service worker entry {entry!r}")
        name, expected = match.groups()
        path = dist / name
        if name in manifest:
            actual = manifest[name]["sha256"]
        else:
            with path.open("rb") as stream:
                actual = hashlib.file_digest(stream, "sha256").hexdigest()
        if actual[:20] != expected:
            raise ValueError(f"Web resource does not match the service worker: {name}")
        versions[name] = expected
    for name in (*GAME_FILES, "app.js", "index.html"):
        if name not in versions:
            raise ValueError(f"Missing service worker resource: {name}")
    if json.dumps(manifest) not in (dist / "app.js").read_text():
        raise ValueError("Game files disagree with the browser download manifest")

    # Reconstruct the untagged page used to avoid a self-referential build ID.
    page = (dist / "index.html").read_bytes()
    page, count = re.subn(
        rb'(<meta\s+name="warzone-build"\s+content=")' + tag.encode() + b'"',
        rb'\1__CLIENT_BUILD__"',
        page,
    )
    untagged = {**versions, "index.html": hashlib.sha256(page).hexdigest()[:20]}
    if count != 1 or build_tag(worker, untagged) != tag:
        raise ValueError("Web build ID does not match the published files")
    if not bundle_matches(dist / BUNDLE, *bundle_header(manifest)):
        raise ValueError(f"Missing or invalid {BUNDLE}")
    return versions


def version_distribution(dist, worker, *, identity, soft_update=False):
    if set(identity) != {"balance", "contract", "scene"} or not all(
        isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value)
        for value in identity.values()
    ):
        raise ValueError("Invalid gameplay identity")
    probe = dist / "version.json"
    compatible = compatible_ids(json.loads(probe.read_text()), identity) if soft_update else set()
    manifest = game_manifest(dist)
    files = {
        path.name: path
        for path in dist.iterdir()
        if path.is_file() and path.name not in {"sw.js", "version.json", BUNDLE, BUNDLE + ".tmp"}
    }
    # game_manifest already read the largest files to compute chunk hashes.
    versions = {name: entry["sha256"][:20] for name, entry in manifest.items()}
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
    tag = build_tag(worker, versions)
    page = files["index.html"]
    page.write_text(page.read_text().replace("__CLIENT_BUILD__", tag))
    versions["index.html"] = hashlib.sha256(page.read_bytes()).hexdigest()[:20]
    release = {"build": tag, "compatible": sorted(compatible - {tag}), **identity}
    probe.write_text(json.dumps(release) + "\n")
    precache = ["./", *[f"{name}?v={versions[name]}" for name in sorted(files)]]
    (dist / "sw.js").write_text(
        worker.replace("__BUILD_HASH__", tag).replace("__PRECACHE_FILES__", json.dumps(precache))
    )
    cache_bundle(dist, manifest)
    return versions
