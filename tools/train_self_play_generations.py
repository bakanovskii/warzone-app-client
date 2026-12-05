#!/usr/bin/env python3
"""Generate, train and compare self-play generations with resumable stages."""

import argparse
import fcntl
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from statistics import mean, stdev

from run_self_play import digest, read_json, write_json

TOOLS = Path(__file__).resolve().parent
DATA = Path(".local/ai-arena/self-play")
VALUE = DATA / "model-100k/value.json"
POLICY = DATA / "policy-10k/policy.json"
VALIDATION = DATA / "optimization/learning-validation/games.jsonl"
REPLAY_BUFFER = DATA / "scale-32/snapshots/0010000.json"
V7 = Path(".local/ai-lab/overnight/neural-v7-outcomes/checkpoint.json")


def run(*args, **kwargs):
    subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def model_flags(models, prefix=""):
    return [
        part for name in ("value", "policy") for part in (f"--{prefix}{name}-model", models[name])
    ]


def completed_stage(folder, operation):
    if (folder / "report.json").exists():
        return read_json(folder / "report.json")
    with tempfile.TemporaryDirectory(prefix=f".{folder.name}-", dir=folder.parent) as temporary:
        work = Path(temporary)
        report = operation(work)
        write_json(work / "report.json", report)
        work.rename(folder)
    return report


def train(name, args, folder, snapshots, initial, seed):
    checkpoint = read_json(initial)
    architecture = {
        "warzone-self-play-value-v4": "--contact",
        "warzone-self-play-value-v5": "--entity-value",
        "warzone-self-play-value-v6": "--objective-value",
        "warzone-self-play-policy-v3": "--entities",
    }.get(checkpoint["format"])
    discount = (
        ["--ply-discount", checkpoint["ply_discount"]]
        if name == "value" and "ply_discount" in checkpoint
        else []
    )

    def operation(work):
        run(
            sys.executable,
            "-B",
            TOOLS / f"train_self_play_{name}.py",
            *(part for path in snapshots for part in ("--snapshot", path)),
            "--validation",
            args.validation,
            "--out",
            work,
            "--initial-model",
            initial,
            "--epochs",
            args.epochs,
            "--learning-rate",
            args.learning_rate,
            "--jobs",
            min(args.jobs, 3),
            "--seed",
            seed,
            *([architecture] if architecture else []),
            *discount,
        )
        return read_json(work / "training-report.json")

    completed_stage(folder, operation)
    return folder / f"{name}.json"


def match(args, arena, folder, models, seed, *opponent):
    def operation(work):
        objective = [] if args.objective == "elimination" else ["--objective", args.objective]
        run(
            arena,
            "--self-play",
            args.pack,
            args.pairs * 2,
            work,
            "--suite",
            args.evaluation_suite,
            "--random-deployment",
            "--seed",
            seed,
            "--simulations",
            args.evaluation_simulations or args.simulations,
            *objective,
            *model_flags(models),
            *opponent,
            stdout=subprocess.DEVNULL,
        )
        report = read_json(work / "report.json")
        if report["battles"] != args.pairs * 2 or any(
            sum(report["comparison_by_side"][side].values()) != args.pairs
            for side in ("attack", "defence")
        ):
            raise ValueError(f"Incomplete paired match: {folder}")
        return report

    report = completed_stage(folder, operation)
    return {
        "report": str(folder / "report.json"),
        "overall": report["comparison"],
        **report["comparison_by_side"],
        "planning_time": report["planning_time"],
    }


def balance(result):
    # With fixed match sizes this is equivalent to comparing points, with
    # draws and inconclusive games contributing equally to both players.
    return result.get("wins", 0) - result.get("losses", 0)


def match_points(match):
    data = Path(match["report"]).with_name("games.jsonl")
    points = {}
    with data.open("rb") as games:
        for line in games:
            game = json.loads(line)
            side = game["candidate_side"]
            value = game["attacker_value"] or 0
            key = (game["battle_number"], game["layout"], game["variation"], side)
            points[key] = (1 + (value if side == "attack" else -value)) / 2
    return points


def paired_interval(differences):
    advantage = mean(differences)
    if len(differences) < 2:
        return {"difference": advantage, "lower_95": -1, "upper_95": 1}
    half_width = 1.96 * stdev(differences) / math.sqrt(len(differences))
    return {
        "difference": advantage,
        "lower_95": advantage - half_width,
        "upper_95": advantage + half_width,
    }


def generation(args, arena, out, index, incumbent, history):
    folder = out / f"gen-{index:03d}"
    folder.mkdir(exist_ok=True)
    report_path = folder / "report.json"
    if report_path.exists():
        return read_json(report_path)

    seed = args.seed + index
    evaluation_seed = seed if args.evaluation_seed is None else args.evaluation_seed + index - 1
    corpus = folder / "self-play"
    print(f"Generation {index}: {args.battles:,} games", flush=True)
    run(
        sys.executable,
        "-B",
        TOOLS / "run_self_play.py",
        "--out",
        corpus,
        "--battles",
        args.battles,
        "--jobs",
        args.jobs,
        "--shard-size",
        min(1000, max(2, args.battles // args.jobs)),
        "--arena",
        arena,
        "--pack",
        args.pack,
        "--seed",
        seed,
        "--simulations",
        args.simulations,
        "--objective",
        args.objective,
        *(["--suite", args.suite] if args.suite != "curriculum" else []),
        *(["--compact"] if args.compact else []),
        *model_flags(incumbent),
    )
    snapshot = corpus / "snapshots" / f"{args.battles:07d}.json"
    snapshots = [*args.snapshot, *history[-1:], snapshot]
    candidate = {
        name: train(name, args, folder / name, snapshots, incumbent[name], seed)
        for name in ("value", "policy")
    }
    print(f"Generation {index}: {args.pairs} paired openings per matchup", flush=True)
    # Use the same unseen openings for both matches against the rules AI.
    opponents = {
        "against_incumbent": (candidate, model_flags(incumbent, "opponent-")),
        "against_rules": (candidate, ["--opponent-rules"]),
        "incumbent_against_rules": (incumbent, ["--opponent-rules"]),
    }
    if args.v7:
        opponents["against_v7"] = (candidate, ["--opponent-checkpoint", args.v7])
    with ThreadPoolExecutor(max_workers=min(args.jobs, len(opponents))) as pool:
        pending = {
            label: pool.submit(
                match,
                args,
                arena,
                folder / label.replace("_", "-"),
                models,
                evaluation_seed,
                *flags,
            )
            for label, (models, flags) in opponents.items()
        }
        matches = {label: task.result() for label, task in pending.items()}
    head = matches["against_incumbent"]
    rules = matches["against_rules"]
    reference = matches["incumbent_against_rules"]
    gates = {
        "beats_incumbent": balance(head["overall"]) > 0,
        "rules_overall_no_regression": balance(rules["overall"]) >= balance(reference["overall"]),
        "rules_defence_no_regression": balance(rules["defence"]) >= balance(reference["defence"]),
    }
    confidence = {}
    if args.objective != "elimination":
        points = match_points(head)
        openings = {}
        for (number, layout, variation, _), value in points.items():
            openings.setdefault(((number - 1) // 2, layout, variation), []).append(value)
        if any(len(scores) != 2 for scores in openings.values()):
            raise ValueError("Expected two assignments for each tournament opening")
        confidence["against_incumbent"] = paired_interval(
            [mean(scores) - 0.5 for scores in openings.values()]
        )
        challenger, control = match_points(rules), match_points(reference)
        if challenger.keys() != control.keys():
            raise ValueError("The rules matches must use identical openings and sides")
        confidence["rules_defence"] = paired_interval(
            [challenger[key] - control[key] for key in challenger if key[-1] == "defence"]
        )
        gates["confirmed_head_to_head"] = confidence["against_incumbent"]["lower_95"] > 0
        gates["rules_defence_within_two_points"] = confidence["rules_defence"]["lower_95"] >= -0.02
    promoted = all(gates.values())
    report = {
        "generation": index,
        "objective": args.objective,
        "snapshot": str(snapshot),
        "training_snapshots": [str(path) for path in snapshots],
        "candidate": {name: str(path) for name, path in candidate.items()},
        "previous_incumbent": {name: str(path) for name, path in incumbent.items()},
        "promoted": promoted,
        "gates": gates,
        "matches": matches,
    }
    if confidence:
        report["paired_confidence"] = confidence
    write_json(report_path, report)
    print(json.dumps({"generation": index, "promoted": promoted, **gates}), flush=True)
    return report


def series(args):
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    arena = out / "ai_arena"
    manifest = out / "run.json"
    starting_models = {"value": args.value_model.resolve(), "policy": args.policy_model.resolve()}
    config = {
        "format": "warzone-self-play-generations-v1",
        **{
            name: getattr(args, name)
            for name in (
                "battles",
                "pairs",
                "simulations",
                "epochs",
                "seed",
                "learning_rate",
            )
        },
        "pack_sha256": digest(args.pack / "scene.json"),
        "models_sha256": {name: digest(path) for name, path in starting_models.items()},
        "validation_sha256": digest(args.validation),
        "buffer_sha256": [digest(path) for path in args.snapshot],
        "v7_sha256": digest(args.v7) if args.v7 else None,
    }
    if args.objective != "elimination":
        config["objective"] = args.objective
    if args.suite != "curriculum":
        config["suite"] = args.suite
    if args.evaluation_suite != "blind":
        config["evaluation_suite"] = args.evaluation_suite
    if args.compact:
        config["compact"] = True
    for name in ("evaluation_seed", "evaluation_simulations"):
        if getattr(args, name) is not None:
            config[name] = getattr(args, name)
    if manifest.exists():
        if read_json(manifest) != {**config, "arena_sha256": digest(arena)}:
            raise ValueError("This series uses different inputs or settings. Use another --out.")
    else:
        temporary = out / ".arena-copy"
        shutil.copy2(args.arena, temporary)
        temporary.replace(arena)
        write_json(manifest, {**config, "arena_sha256": digest(arena)})

    incumbent, history = starting_models, []
    promoted_index = 0
    # Reopening a series after a longer run must not move its best pointer back.
    completed = max(
        (int(path.parent.name.removeprefix("gen-")) for path in out.glob("gen-[0-9]*/report.json")),
        default=0,
    )
    best = out / "best.json"
    if not best.exists():
        write_json(
            best,
            {
                "generation": 0,
                "completed_generations": 0,
                **{name: str(path) for name, path in incumbent.items()},
            },
        )
    published = read_json(best)["completed_generations"]
    for index in range(1, max(args.generations, completed) + 1):
        report = generation(args, arena, out, index, incumbent, history)
        history.append(Path(report["snapshot"]))
        if report["promoted"]:
            incumbent = {name: Path(path) for name, path in report["candidate"].items()}
            promoted_index = index
        if index > published:
            write_json(
                best,
                {
                    "generation": promoted_index,
                    "completed_generations": index,
                    **{name: str(path) for name, path in incumbent.items()},
                },
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=DATA / "generations")
    parser.add_argument("--generations", type=int, default=3)
    parser.add_argument(
        "--battles", type=int, default=10_000, help="New self-play games per generation"
    )
    parser.add_argument(
        "--pairs", type=int, default=200, help="Side-swapped opening pairs per matchup"
    )
    parser.add_argument("--jobs", type=int, default=len(os.sched_getaffinity(0)))
    parser.add_argument("--simulations", type=int, default=32)
    parser.add_argument("--evaluation-simulations", type=int)
    parser.add_argument("--evaluation-seed", type=int, help="First generation's tournament seed")
    parser.add_argument(
        "--suite",
        choices=("curriculum", "expanded", "matchups", "varied", "arena"),
        default="curriculum",
    )
    parser.add_argument(
        "--evaluation-suite", choices=("blind", "mixed", "arena_mixed"), default="blind"
    )
    parser.add_argument(
        "--compact", action="store_true", help="Write compact self-play training records"
    )
    parser.add_argument(
        "--objective", choices=("elimination", "raid", "headquarters"), default="elimination"
    )
    parser.add_argument("--epochs", type=int, default=3)
    parser.add_argument("--learning-rate", type=float, default=0.0005)
    parser.add_argument("--seed", type=int, default=710_000)
    parser.add_argument("--arena", type=Path, default=Path("target/release/examples/ai_arena"))
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--value-model", type=Path, default=VALUE)
    parser.add_argument("--policy-model", type=Path, default=POLICY)
    parser.add_argument("--validation", type=Path, default=VALIDATION)
    history = parser.add_mutually_exclusive_group()
    history.add_argument("--no-replay-buffer", action="store_true", help="Use only generated games")
    history.add_argument(
        "--snapshot", type=Path, action="append", help="Historical training snapshot"
    )
    parser.add_argument("--v7", type=Path)
    args = parser.parse_args()
    if args.v7 is None and args.objective == "elimination" and V7.is_file():
        args.v7 = V7
    if (
        min(args.battles, args.pairs, args.generations, args.jobs, args.simulations, args.epochs)
        < 1
    ):
        parser.error("Use positive counts.")
    if args.seed < 0 or not 0 < args.learning_rate < 1:
        parser.error("Use a nonnegative seed and a learning rate in (0, 1).")
    if args.evaluation_simulations is not None and args.evaluation_simulations < 1:
        parser.error("Use a positive tournament search budget.")
    if args.evaluation_seed is not None and args.evaluation_seed < 0:
        parser.error("Use a nonnegative tournament seed.")
    default_buffer = [] if args.no_replay_buffer or not REPLAY_BUFFER.is_file() else [REPLAY_BUFFER]
    args.snapshot = list(
        dict.fromkeys(path.resolve() for path in (args.snapshot or default_buffer))
    )
    args.out.mkdir(parents=True, exist_ok=True)
    with (args.out / ".lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            series(args)
        except BlockingIOError:
            parser.error(f"Another process is training in {args.out}.")
        except (OSError, ValueError, subprocess.CalledProcessError) as error:
            parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
