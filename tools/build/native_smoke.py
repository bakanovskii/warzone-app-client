"""Run real desktop input and save checks without a display or an existing profile."""

import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
START = 1_795_000_000


def exercise(binary, pack, tmp):
    env = dict(os.environ, SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    env.pop("WARZONE_AI_PUZZLE_FILE", None)

    def launch(directory, *args):
        return subprocess.run(
            [binary, "--pack", pack, "--profile", directory, "--software", "--hidden", *args],
            cwd=tmp,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
            timeout=300,
        )

    # Even without a fake clock, --self-check must never move a player's base.
    ordinary = tmp / "ordinary"
    launch(ordinary, "--frames", "2").check_returncode()
    save = ordinary / "state.json"
    before = save.read_bytes()
    if json.loads(before)["state"].get("test_only"):
        raise RuntimeError("Ordinary startup created a diagnostic profile")
    rejected = launch(ordinary, "--self-check", "--frames", "90")
    if rejected.returncode <= 0 or "Diagnostic and ordinary profiles" not in rejected.stderr:
        raise RuntimeError(f"Expected a profile mismatch. {rejected.stderr.strip()}")
    if save.read_bytes() != before:
        raise RuntimeError("Diagnostics changed the ordinary save")
    print("ordinary save protected", flush=True)

    def run(name, *args, frames=60, now=START, profile=None):
        directory = tmp / (profile or name)
        report = tmp / f"{name}.json"
        process = launch(
            directory,
            "--report",
            report,
            "--frames",
            str(frames),
            "--test-now",
            str(now),
            "--test-entropy",
            "42",
            *args,
        )
        if process.returncode:
            raise RuntimeError(f"{name} failed. {process.stderr.strip()}")
        saved = json.loads((directory / "state.json").read_bytes())["state"]
        if saved.get("test_only") is not True:
            raise RuntimeError(f"{name} created an ordinary profile")
        result = json.loads(report.read_bytes())
        if name == "tutorial" and not result.get("tactical_interface"):
            raise RuntimeError("The opening mission was skipped in a fresh mission replay")
        print(name, "passed", flush=True)

    # These scenarios check their own expected SDL outcomes before writing the report.
    run("camera", "--self-check", frames=90)
    run("rotate", "--world-check", "rotate")
    run("start", "--production-check", "start", profile="production", frames=40)
    run("wait", "--production-check", "wait", profile="production", frames=40, now=START + 1)
    run(
        "collect",
        "--production-check",
        "collect",
        profile="production",
        frames=40,
        now=START + 86400,
    )
    script = tmp / "mission-input.json"
    script.write_text(
        json.dumps(
            {
                "format": "warzone-desktop-mission-script-v1",
                "steps": [
                    {"frame": 8, "action": ["key", "Q"]},
                    {"frame": 35, "action": ["key", "Esc"]},
                ],
            }
        )
    )
    run("tutorial", "--mission-script", script)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True, help="Local desktop executable")
    parser.add_argument("--pack", type=Path, default=ROOT / "assets/pack")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="warzone-native-") as tmp:
        exercise(args.binary.resolve(strict=True), args.pack.resolve(strict=True), Path(tmp))


if __name__ == "__main__":
    main()
