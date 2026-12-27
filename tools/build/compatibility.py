"""Fingerprint the shared rules actually loaded by both Rust targets."""

import argparse
import hashlib
import json
import os
import re
from pathlib import Path

# Increment for incompatible gameplay or save semantics implemented in Rust.
GAMEPLAY_REVISION = 4
SHARED_OUTPUTS = (
    "balance.json",
    "callbacks.json",
    "campaign_terms.json",
    "construction.json",
    "guides.json",
    "home.rs",
    "production.json",
    "progression.json",
    "property.json",
    "raid_terms.json",
    "raid_versions.rs",
)


def contract_digest(out):
    # OUT_DIR persists across builds. Never glob obsolete or platform-specific files.
    files = {name: hashlib.sha256((out / name).read_bytes()).hexdigest() for name in SHARED_OUTPUTS}
    data = json.dumps([GAMEPLAY_REVISION, files], sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(data.encode()).hexdigest()


def wasm_identity(path):
    # A shell-only build may use a runtime from another checkout.
    wasm = path.read_bytes()
    identity = {}
    for key in ("balance", "contract", "scene"):
        matches = set(re.findall(rb"wz-" + key.encode() + rb"-([a-f0-9]{64})", wasm))
        if len(matches) != 1:
            raise ValueError(f"Missing or ambiguous {key} digest. Build the full web client")
        identity[key] = matches.pop().decode("ascii")
    return identity


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    out = parser.parse_args().out
    digest = contract_digest(out)
    (out / "compatibility.rs").write_text(
        f'pub const CONTRACT_HASH: &str = "{digest}";\n'
        f'pub const CONTRACT_MARKER: &str = "wz-contract-{digest}";\n',
        encoding="utf-8",
    )
    if os.environ.get("CARGO_CFG_TARGET_OS") == "emscripten":
        scene = Path(__file__).resolve().parents[2] / "assets/pack/scene.json"
        print(f"cargo:rerun-if-changed={scene}")
        print(
            f"cargo:rustc-env=WARZONE_SCENE_SHA256={hashlib.sha256(scene.read_bytes()).hexdigest()}"
        )


if __name__ == "__main__":
    main()
