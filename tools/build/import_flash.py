"""Populate the optional Flash input directory from a recovered collection."""

import argparse
import hashlib
import shutil
import tempfile
import tomllib
from pathlib import Path

import flash


def collect(source, destination, table=flash.TABLE):
    cfg = tomllib.loads(table.read_text())
    checksums = cfg.get("optional_sha256", {}) | cfg["sha256"]
    if not source.is_dir():
        raise ValueError(f"Expected a directory: {source}")
    missing = set(checksums)
    selected = {}
    for path in source.rglob("*"):
        if path.name not in missing or not path.is_file():
            continue
        with path.open("rb") as stream:
            if hashlib.file_digest(stream, "sha256").hexdigest() != checksums[path.name]:
                continue
        selected[path.name] = path
        missing.remove(path.name)
        if not missing:
            break
    missing.intersection_update(cfg["sha256"])
    if missing:
        raise ValueError("No matching copy found for " + ", ".join(sorted(missing)))
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        staged = Path(tmp) / "flash"
        staged.mkdir()
        for name, path in selected.items():
            shutil.copyfile(path, staged / name)
        flash.inputs(staged, table)
        # Repeated imports only fill gaps. Keep user-owned files and refuse conflicts.
        if not destination.exists():
            staged.rename(destination)
        else:
            for name in selected:
                target = destination / name
                if target.is_symlink() or (
                    target.exists() and target.read_bytes() != (staged / name).read_bytes()
                ):
                    raise ValueError(f"Existing file differs: {target}")
            for name in selected:
                if not (destination / name).exists():
                    (destination / name).hardlink_to(staged / name)
    return len(selected)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("collection", type=Path)
    args = parser.parse_args()
    count = collect(args.collection, flash.ROOT / "assets/flash")
    print(f"Verified {count} local Flash inputs in assets/flash")
