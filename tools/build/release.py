"""Check candidate artifacts against the approved rules and last published catalog.

This program never connects to a server. An operator supplies the published
version.json and records a snapshot only after the external deployment succeeds.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from compatibility import contract_digest, wasm_identity
from web_cache import verify_distribution

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "balance"))
from compile import check_release
from events import compile_events
from reader import read

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "maps"))
import blueprint  # noqa: E402
import home_map
from saved_layout import review as review_layout

ROOT = Path(__file__).resolve().parents[2]
PUBLIC = ("balance", "contract", "scene")


def compiler(tool, *args):
    subprocess.run(
        [sys.executable, "-B", ROOT / "tools" / tool, *args],
        cwd=ROOT,
        check=True,
        stdout=subprocess.DEVNULL,
    )


def candidate(previous=None, *, scene=None, baseline=None):
    """Compile from sources, isolated from any existing Cargo build directories."""

    def review(line):
        if line.startswith("Review:"):
            print(line)

    with tempfile.TemporaryDirectory() as output:
        manifest = check_release(
            ROOT / "config/balance", previous, shared_out=Path(output), report=review
        )
        print("Approved balance", manifest["revision"])
        result = {
            "balance": manifest["shared"],
            "server": manifest["server"],
            "events": compile_events(ROOT / "config/events", check=True),
        }
        for script in ("maps/home.py", "maps/guides.py"):
            compiler(script, "--out", output)
        terrain = home_map.load()
        authored = blueprint.load()
        result["contract"] = contract_digest(Path(output))
        layout = None
        if scene:
            guides = json.loads((Path(output) / "guides.json").read_bytes())
            result["scene"], layout = review_layout(
                scene, guides, baseline, terrain=terrain, authored=authored
            )
    return result, layout


def compare(actual, expected, label):
    if not isinstance(actual, dict):
        raise ValueError(f"{label} must be an object")
    for key, value in expected.items():
        if actual.get(key) != value:
            raise ValueError(f"{label} has different or missing {key}")


def web_release(path):
    release = json.loads(path.read_bytes())
    build = release.get("build") if isinstance(release, dict) else None
    if not isinstance(build, str) or not re.fullmatch("[a-f0-9]{20}", build):
        raise ValueError(f"Invalid web build in {path}")
    return release


def check_artifacts(expected, web, api, pack):
    public = {key: expected[key] for key in PUBLIC}
    version = None
    if web:
        version = web_release(web / "version.json")
        compare(version, public, "Web manifest")
        compare(wasm_identity(web / "game.wasm"), public, "WebAssembly")
    if api:
        # Keep the subprocess local, with no inherited WARZONE_* settings.
        env = {k: v for k, v in os.environ.items() if not k.startswith("WARZONE_")}
        env["WARZONE_PACK"] = str(pack.resolve())
        info = subprocess.check_output([api.resolve(), "--release-info"], env=env, cwd=ROOT)
        compare(json.loads(info), expected, "API executable")
    return version


def catalog_id(catalog):
    """Identify a private snapshot independently of comment-insensitive balance hashes."""
    files = {}
    for path in sorted(catalog.rglob("*.yml")):
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"Invalid catalog entry {path}")
        files[path.relative_to(catalog).as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
    if "manifest.yml" not in files:
        raise ValueError("Missing balance manifest")
    return hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()


def check_catalog_binding(catalog, identity):
    manifest = read(catalog / "manifest.yml")
    compare(
        manifest,
        {"shared": identity["balance"], "server": identity["server"]},
        "Balance snapshot",
    )


def load_previous(state):
    pointer = state / "current.json"
    if not pointer.exists():
        return None, None
    ref = json.loads(pointer.read_bytes())
    if not isinstance(ref, dict) or any(
        not isinstance(ref.get(name), str) or not re.fullmatch("[a-f0-9]{64}", ref[name])
        for name in ("catalog", *PUBLIC, "server", "events")
    ):
        raise ValueError("Invalid previous release reference")
    path = state / ref["catalog"]
    if path.is_symlink() or catalog_id(path) != ref["catalog"]:
        raise ValueError("The previous release snapshot changed")
    check_catalog_binding(path, ref)
    return path, ref


def record(state, source, expected, web=None, *, source_id=None):
    private = state.resolve()
    locations = [
        source.resolve(),
        (ROOT / "config").resolve(),
        (ROOT / "web").resolve(),
        (ROOT / "assets").resolve(),
    ]
    if web is not None:
        locations.append(web.resolve())
    if any(private.is_relative_to(path) for path in locations):
        raise ValueError("Keep the private release state outside assets, config and the web root")
    tag = catalog_id(source)
    if source_id is not None and tag != source_id:
        raise ValueError("Balance inputs changed during release verification")
    check_catalog_binding(source, expected)
    state.mkdir(parents=True, mode=0o700, exist_ok=True)
    destination = state / tag
    with tempfile.TemporaryDirectory(dir=state) as scratch:
        temp = Path(scratch)
        if not destination.exists():
            copy = temp / "balance"
            for path in source.rglob("*.yml"):
                target = copy / path.relative_to(source)
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, target)
            if catalog_id(copy) != tag:
                raise ValueError("Catalog changed during snapshot")
            copy.rename(destination)
        if destination.is_symlink() or catalog_id(destination) != tag:
            raise ValueError("Existing snapshot is damaged")
        pointer = temp / "current.json"
        pointer.write_text(json.dumps({**expected, "catalog": tag}, sort_keys=True) + "\n")
        pointer.replace(state / "current.json")


def check_transition(published, previous, expected, full):
    """A partial deployment leaves one side of the current pair in service."""
    if published is None:
        if not full:
            raise ValueError("Partial deployment requires --published")
        return
    if not full:
        compare(published, {key: expected[key] for key in PUBLIC}, "Partial deployment")
    if previous is not None:
        compare(published, {key: previous[key] for key in PUBLIC}, "Recorded release")
    elif "contract" in published or "scene" in published:
        raise ValueError(
            "Missing previous catalog. Restore the release state from the deployed revision"
        )
    elif "balance" in published and published["balance"] != expected["balance"]:
        raise ValueError(
            "The old deployment has a different balance. Restore the previous release state"
        )
    elif home_map.load().migrations:
        raise ValueError("Restore the deployed map baseline before a home map upgrade")
    else:
        print("First full migration from a legacy manifest. Verify existing profiles separately.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--state", type=Path, help="Private directory of successful release snapshots"
    )
    parser.add_argument(
        "--previous", type=Path, help="Previous config/balance directory for a local review"
    )
    parser.add_argument("--pack", type=Path, default=ROOT / "assets/pack")
    parser.add_argument("--api", type=Path, help="Local compiled API executable")
    parser.add_argument("--web", type=Path, help="Web distribution to verify")
    parser.add_argument(
        "--published", type=Path, help="Copy of the live version.json before publication"
    )
    parser.add_argument(
        "--artifacts-only",
        action="store_true",
        help="Inspect local artifacts without approving a deployment or recording state",
    )
    parser.add_argument(
        "--record", action="store_true", help="Record a successful full or API deployment"
    )
    args = parser.parse_args()
    if args.previous and args.state:
        parser.error("Choose either --previous or --state")
    if args.record and (not args.api or not args.state or not (args.web or args.published)):
        parser.error("--record requires --state, --api and either --web or --published")
    if args.published and not (args.api or args.web):
        parser.error("Supply the candidate --web or --api")
    artifacts = args.api or args.web
    full = bool(args.web and args.api)
    if args.artifacts_only:
        if not artifacts or args.published or args.record:
            parser.error("--artifacts-only needs --web or --api without --published or --record")
    elif artifacts and not full and not args.published:
        parser.error(
            "Partial deployment requires --published. Use --artifacts-only for local checks"
        )
    try:
        prior, ref = load_previous(args.state) if args.state else (args.previous, None)
        source = ROOT / "config/balance"
        source_id = catalog_id(source) if args.record else None
        expected, layout = candidate(
            prior, scene=args.pack / "scene.json" if artifacts else None, baseline=ref
        )
        if artifacts:
            version = check_artifacts(expected, args.web, args.api, args.pack)
            published = web_release(args.published) if args.published else None
            if not args.artifacts_only:
                check_transition(published, ref, expected, full)
            if version:
                verify_distribution(args.web, (ROOT / "web/sw.js").read_text(), version, published)
        if args.record:
            identity = {**expected, "saved_layout": layout}
            record(args.state, source, identity, args.web, source_id=source_id)
        if args.artifacts_only:
            print(
                "Local artifacts verified. Deployment compatibility unchecked", expected["contract"]
            )
        else:
            print("Release inputs verified", expected["contract"])
    except (
        ValueError,
        KeyError,
        TypeError,
        OSError,
        OverflowError,
        subprocess.CalledProcessError,
    ) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
