#!/usr/bin/env python3
"""Rebuild the raid training control from frozen weights and generated games."""

import argparse
import fcntl
import hashlib
import json
import os
import platform
import subprocess
import sys
from importlib.metadata import version
from pathlib import Path

from run_self_play import digest, read_json, write_json
from train_self_play_generations import completed_stage, model_flags, run

ROOT = Path(__file__).resolve().parents[2]
RECIPE = ROOT / "training/raid-reference.json"


def fingerprint(data):
    return hashlib.sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()


def build_arena():
    output = subprocess.check_output(
        [
            "cargo",
            "build",
            "--locked",
            "--release",
            "--example",
            "ai_arena",
            "--message-format=json-render-diagnostics",
        ],
        text=True,
    )
    for line in output.splitlines():
        artifact = json.loads(line)
        if artifact.get("executable") and artifact["target"]["name"] == "ai_arena":
            return Path(artifact["executable"])
    raise ValueError("Cargo did not report the ai_arena executable")


def inputs(recipe, counts, models, pack, arena):
    weights = {name: digest(path) for name, path in models.items()}
    if weights != recipe["weights_sha256"] or digest(pack / "scene.json") != recipe["scene_sha256"]:
        raise ValueError(f"Starting weights or scene differ from {RECIPE}")
    sources = [
        Path("Cargo.lock"),
        Path("Cargo.toml"),
        Path("client/Cargo.toml"),
        Path("client/build.rs"),
        Path("client/examples/ai_arena.rs"),
        *Path("client/src").rglob("*.rs"),
        Path("shared/Cargo.toml"),
        Path("shared/build.rs"),
        *Path("shared/src").rglob("*.rs"),
        *Path("tools/build").glob("*.rs"),
        *Path("tools/ai").glob("train_self_play*.py"),
        Path("tools/ai/run_self_play.py"),
        Path("tools/ai/reproduce_battle_ai.py"),
    ]
    return {
        "settings": {k: v for k, v in recipe.items() if k not in ("profiles", "verify_sha256")},
        "counts": counts,
        "source_sha256": fingerprint({str(p): digest(p) for p in sources}),
        "arena_sha256": digest(arena),
        "pack_metadata_sha256": {p.name: digest(p) for p in sorted(pack.glob("*.json"))},
        "environment": {
            "python": platform.python_version(),
            "numpy": version("numpy"),
            "torch": version("torch"),
            "machine": platform.machine(),
            "rustc": subprocess.check_output(["rustc", "-Vv"], text=True).strip(),
            "zstd": subprocess.check_output(["zstd", "--version"], text=True).strip(),
        },
    }


def reproduce(profile, out):
    recipe = read_json(RECIPE)
    counts = recipe["profiles"][profile]
    pack = ROOT / "assets/pack"
    models = {
        name: RECIPE.parent / recipe["baseline"] / f"{name}.json" for name in ("value", "policy")
    }
    arena = build_arena()
    provenance = inputs(recipe, counts, models, pack, arena)
    manifest = out / "inputs.json"
    if manifest.exists():
        if read_json(manifest) != provenance:
            raise ValueError("Inputs changed since this run started. Choose a fresh --out.")
    else:
        if any(path.name != ".lock" for path in out.iterdir()):
            raise ValueError(
                "The output directory already contains an unrelated run. Choose a fresh --out."
            )
        write_json(manifest, provenance)

    def validation(work):
        run(
            arena,
            "--self-play",
            pack,
            counts["validation"],
            work,
            "--suite",
            "validation",
            "--objective",
            "raid",
            "--seed",
            recipe["validation_seed"],
            "--random-deployment",
            "--simulations",
            recipe["training_simulations"],
            "--compact",
            *model_flags(models),
            stdout=subprocess.DEVNULL,
        )
        return {**read_json(work / "report.json"), "games_sha256": digest(work / "games.jsonl")}

    validation_dir = out / "validation"
    validation_report = completed_stage(validation_dir, validation)
    games = validation_dir / "games.jsonl"
    if validation_report["games_sha256"] != digest(games):
        raise ValueError("Validation games differ from their recorded checksum")
    series = out / "series"
    run(
        sys.executable,
        "-B",
        ROOT / "tools/ai/train_self_play_generations.py",
        "--out",
        series,
        "--arena",
        arena,
        "--pack",
        pack,
        *model_flags(models),
        "--no-replay-buffer",
        "--validation",
        games,
        "--generations",
        1,
        "--suite",
        "matchups",
        "--objective",
        "raid",
        "--compact",
        "--seed",
        recipe["training_seed"] - 1,
        "--evaluation-seed",
        recipe["tournament_seed"],
        "--simulations",
        recipe["training_simulations"],
        "--evaluation-simulations",
        recipe["tournament_simulations"],
        "--jobs",
        recipe["jobs"],
        "--battles",
        counts["battles"],
        "--pairs",
        counts["pairs"],
        "--epochs",
        counts["epochs"],
        "--learning-rate",
        recipe["learning_rate"],
    )
    generation = series / "gen-001"
    report = read_json(generation / "report.json")
    snapshot = read_json(Path(report["snapshot"]))
    shards = generation / "self-play"
    result = {
        "training_shards_sha256": {name: digest(shards / name) for name in snapshot["shards"]},
        "validation_sha256": validation_report["games_sha256"],
        "weights_sha256": {name: digest(Path(path)) for name, path in report["candidate"].items()},
        "tournament_sha256": {
            label: digest(Path(match["report"]).with_name("games.jsonl"))
            for label, match in report["matches"].items()
        },
        "paired_confidence": report["paired_confidence"],
        "gates": report["gates"],
        "promoted": report["promoted"],
    }
    signature = fingerprint(result)
    path = out / "result.json"
    record = {**result, "sha256": signature}
    if path.exists() and read_json(path) != record:
        raise ValueError(f"Run artifacts differ from their recorded checksums in {path}")
    write_json(path, record)
    print(f"{profile} SHA-256 {signature}\n{path}", flush=True)
    if profile == "verify" and signature != recipe["verify_sha256"]:
        raise ValueError(
            "Verification differs from the published reference. See result.json for the component hashes."
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=("verify", "full"), default="verify")
    parser.add_argument("--out", type=Path, help="Separate directory for a fresh run or resume")
    args = parser.parse_args()
    out = (args.out or ROOT / ".local/ai-arena/reference" / args.profile).resolve()
    os.chdir(ROOT)
    os.environ.update(
        PYTHONHASHSEED="0", OMP_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1", MKL_NUM_THREADS="1"
    )
    out.mkdir(parents=True, exist_ok=True)
    try:
        with (out / ".lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            reproduce(args.profile, out)
    except BlockingIOError:
        parser.exit(1, f"A reference run is already active in {out}\n")
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
