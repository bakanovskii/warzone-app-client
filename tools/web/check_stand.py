"""Verify the local HTTP proxy, active API build and resumable downloads without signing in."""

import argparse
import json
import sys
from contextlib import contextmanager
from http.client import HTTPConnection, HTTPException
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "build"))
from web_cache import BUNDLE, GAME_FILES, verify_distribution

ROOT = Path(__file__).resolve().parents[2]


@contextmanager
def request(port, path, status, headers=None):
    # No proxy settings, redirects, accounts or session cookies.
    client = HTTPConnection("127.0.0.1", port, timeout=30)
    try:
        client.request("GET", path, headers=headers or {})
        with client.getresponse() as response:
            if response.status != status:
                raise ValueError(f"{path} returned {response.status}, expected {status}")
            yield response
    finally:
        client.close()


def check_file(port, path, file):
    size = file.stat().st_size
    # Fetch the same file in two requests to exercise a real interrupted download.
    split = min(4096, size // 2) if file.name in (*GAME_FILES, BUNDLE) else 0
    parts = [(0, split), (split, size)] if split else [(0, size)]
    with file.open("rb") as source:
        for start, stop in parts:
            headers = {"Range": f"bytes={start}-{stop - 1}"} if split else {}
            with request(port, path, 206 if split else 200, headers) as response:
                if (
                    split
                    and response.getheader("Content-Range") != f"bytes {start}-{stop - 1}/{size}"
                ):
                    raise ValueError(f"Wrong byte range for {path}")
                if response.getheader("Content-Length") != str(stop - start):
                    raise ValueError(f"Wrong length for {path}")
                while source.tell() < stop:
                    block = source.read(min(256 * 1024, stop - source.tell()))
                    if not block or response.read(len(block)) != block:
                        raise ValueError(f"Served bytes differ from the build for {path}")


def check(port, dist, worker):
    release = json.loads((dist / "version.json").read_bytes())
    versions = verify_distribution(dist, worker, release)
    build = release["build"]
    check_file(port, "/version.json", dist / "version.json")
    # Missing a build ID should require an upgrade. Every supported build
    # should reach authentication, which rejects this anonymous request.
    for candidate in (None, build, *release.get("compatible", [])):
        headers = {"X-Warzone-Build": candidate} if candidate else {}
        with request(port, "/api/pvp/profile", 401 if candidate else 426, headers) as response:
            if response.getheader("X-Warzone-Test") != "1":
                raise ValueError("Expected a test API")
            if response.getheader("X-Warzone-Build") != build:
                raise ValueError("The test API and served web build disagree")
    check_file(port, "/", dist / "index.html")
    check_file(port, "/sw.js", dist / "sw.js")
    for name, tag in versions.items():
        check_file(port, f"/{name}?v={tag}", dist / name)
    check_file(port, f"/{BUNDLE}", dist / BUNDLE)
    return build, len(versions)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--web", type=Path, required=True, help="Expected web distribution")
    args = parser.parse_args()
    if not 1 <= args.port <= 65535:
        parser.error("Choose a local port between 1 and 65535")
    try:
        build, count = check(args.port, args.web, (ROOT / "web/sw.js").read_text())
    except (ValueError, KeyError, TypeError, OSError, HTTPException) as error:
        parser.error(str(error))
    print(f"Verified test API, build {build}, {count} web resources and {BUNDLE}")
