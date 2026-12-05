#!/usr/bin/env python3
"""Generate a resumable, compressed self-play corpus across CPU workers."""

import argparse
import fcntl
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time
from collections import Counter
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from pathlib import Path

MILESTONES = (100, 1_000, 10_000, 100_000, 1_000_000)


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def write_json(path, value):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")
    temporary.replace(path)


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def shard_name(first, last):
    return f"shard-{first:07d}-{last:07d}"


def plan_shards(target, shard_size, existing):
    first = 1
    while first <= target:
        if first in existing:
            first = existing[first]["last_battle"] + 1
            continue
        end_of_block = ((first - 1) // shard_size + 1) * shard_size
        next_slice = next((n for n in MILESTONES if n >= first), target)
        next_existing = min((n for n in existing if n > first), default=target + 1)
        last = min(end_of_block, next_slice, next_existing - 1, target)
        yield first, last
        first = last + 1


def prepare_run(args, out):
    manifest_path = out / "run.json"
    arena = out / "ai_arena"
    settings = {
        "format": "warzone-self-play-run-v1",
        "pack_sha256": digest(args.pack / "scene.json"),
        "seed": args.seed,
        "simulations_per_decision": args.simulations,
        "random_deployment": True,
        "suite": args.suite,
    }
    if args.objective != "elimination":
        settings["objective"] = args.objective
    if args.compact:
        settings["compact"] = True
    if args.policy_openings:
        settings["policy_openings"] = True
    models = [
        (flag, source, out / f"{flag}.json")
        for flag, source in (("value-model", args.value_model), ("policy-model", args.policy_model))
        if source is not None
    ]
    for flag, source, _ in models:
        settings[f"{flag}_sha256"] = digest(source)
    if manifest_path.exists():
        manifest = read_json(manifest_path)
        if manifest != {**settings, "arena_sha256": digest(arena)} or any(
            digest(pinned) != settings[f"{flag}_sha256"] for flag, _, pinned in models
        ):
            raise ValueError("This run uses a different arena, asset pack, search or checkpoint.")
    else:
        temporary = out / ".arena-copy"
        shutil.copy2(args.arena, temporary)
        temporary.replace(arena)
        for _, source, pinned in models:
            shutil.copy2(source, pinned)
        write_json(manifest_path, {**settings, "arena_sha256": digest(arena)})
    return arena, [item for flag, _, path in models for item in (f"--{flag}", path)]


def restore_reports(shards):
    reports = {}
    previous_end = 0
    for path in sorted(shards.glob("shard-*")):
        report = read_json(path / "report.json")
        first, last = report["first_battle"], report["last_battle"]
        if (
            first <= previous_end
            or report["battles"] != last - first + 1
            or path.name != shard_name(first, last)
            or not (path / "games.jsonl.zst").is_file()
        ):
            raise ValueError(f"Invalid or overlapping shard {path}")
        reports[first] = report
        previous_end = last
    # A killed worker can leave a partial shard. It has never been committed.
    for path in shards.glob(".working-*"):
        shutil.rmtree(path)
    return reports


def run_shard(arena, model_flags, args, shards, first, last):
    count = last - first + 1
    folder = shards / shard_name(first, last)
    objective = [] if args.objective == "elimination" else ["--objective", args.objective]
    suite = [] if args.suite == "curriculum" else ["--suite", args.suite]
    with tempfile.TemporaryDirectory(prefix=".working-", dir=shards) as working:
        work = Path(working)
        logfile = work / "arena.log"
        try:
            with logfile.open("wb") as log:
                subprocess.run(
                    [
                        arena,
                        "--self-play",
                        args.pack,
                        str(count),
                        work,
                        "--start-at",
                        str(first),
                        "--seed",
                        str(args.seed),
                        "--simulations",
                        str(args.simulations),
                        "--random-deployment",
                        *(["--compact"] if args.compact else []),
                        *(["--policy-openings"] if args.policy_openings else []),
                        *objective,
                        *suite,
                        *model_flags,
                    ],
                    stdout=subprocess.DEVNULL,
                    stderr=log,
                    check=True,
                )
        except subprocess.CalledProcessError as error:
            log = logfile.read_text(encoding="utf-8", errors="replace")
            raise RuntimeError(f"Battles {first}–{last} failed.\n{log[-4000:]}") from error
        report = read_json(work / "report.json")
        if (report["first_battle"], report["last_battle"], report["battles"]) != (
            first,
            last,
            count,
        ):
            raise ValueError(f"The arena returned an incorrect range for {folder}")
        if report.get("objective", "elimination") != args.objective:
            raise ValueError(f"The arena returned an incorrect objective for {folder}")
        if report.get("suite", "curriculum") != args.suite:
            raise ValueError(f"The arena returned an incorrect suite for {folder}")
        raw = work / "games.jsonl"
        compressed = work / "games.jsonl.zst"
        subprocess.run(["zstd", "-q", "-1", raw, "-o", compressed], check=True)
        report["compressed_bytes"] = compressed.stat().st_size
        report["uncompressed_bytes"] = raw.stat().st_size
        raw.unlink()
        write_json(work / "report.json", report)
        work.rename(folder)
    return report


def summarize(reports):
    outcomes = Counter()
    terminations = Counter()
    for report in reports:
        outcomes.update(report["outcomes"])
        terminations.update(report.get("terminations", {}))
    return {
        "battles": sum(row["battles"] for row in reports),
        "outcomes": dict(outcomes),
        "terminations": dict(terminations),
        **{
            key: sum(row[key] for row in reports)
            for key in (
                "positions",
                "value_positions",
                "search_visits",
                "compressed_bytes",
                "uncompressed_bytes",
            )
        },
    }


def save_progress(out, args, reports, prior, started, status):
    prefix = []
    next_battle = 1
    while next_battle in reports:
        report = reports[next_battle]
        prefix.append(report)
        next_battle = report["last_battle"] + 1
    paths = []
    for report in prefix:
        first, last = report["first_battle"], report["last_battle"]
        folder = f"shards/{shard_name(first, last)}"
        paths.append(f"{folder}/games.jsonl.zst")
        if last in MILESTONES or last == args.battles:
            snapshot = out / "snapshots" / f"{last:07d}.json"
            if not snapshot.exists():
                rows = prefix[: len(paths)]
                replay = f"{folder}/raid-{last:06d}.json"
                write_json(
                    snapshot,
                    {
                        "format": "warzone-self-play-snapshot-v1",
                        "objective": args.objective,
                        "first_battle": 1,
                        "last_battle": last,
                        "shards": paths,
                        "replay": replay if (out / replay).is_file() else None,
                        **summarize(rows),
                    },
                )
    stats = summarize(list(reports.values()))
    elapsed = time.monotonic() - started
    session_battles = stats["battles"] - prior
    rate = session_battles / elapsed if elapsed > 0 else 0
    write_json(
        out / "progress.json",
        {
            "status": status,
            "objective": args.objective,
            "target_battles": args.battles,
            "contiguous_battles": next_battle - 1,
            "workers": args.jobs,
            "session_battles": session_battles,
            "session_seconds": elapsed,
            "battles_per_second": rate,
            "eta_seconds": (args.battles - stats["battles"]) / rate if rate else None,
            **stats,
        },
    )
    print(
        f"{stats['battles']:,}/{args.battles:,} committed "
        f"({next_battle - 1:,} consecutive), {rate:.2f} battles/s, {status}",
        flush=True,
    )


def run(args, out):
    arena, model_flags = prepare_run(args, out)
    shards = out / "shards"
    shards.mkdir(exist_ok=True)
    (out / "snapshots").mkdir(exist_ok=True)
    reports = restore_reports(shards)
    if any(report["last_battle"] > args.battles for report in reports.values()):
        raise ValueError("The target is smaller than the committed corpus.")
    ranges = iter(plan_shards(args.battles, args.shard_size, reports))
    prior = sum(report["battles"] for report in reports.values())
    # An evaluation/training resume can reopen an already finished corpus.
    # Keep the measured generation rate when there is no work to perform.
    progress = out / "progress.json"
    if prior == args.battles and progress.is_file():
        last = read_json(progress)
        expected = {prior, *(n for n in MILESTONES if n <= prior)}
        if (
            last.get("status") == "complete"
            and last.get("contiguous_battles") == last.get("target_battles") == prior
            and all((out / "snapshots" / f"{n:07d}.json").is_file() for n in expected)
        ):
            print(f"{prior:,} games already committed", flush=True)
            return
    started = time.monotonic()
    save_progress(out, args, reports, prior, started, "running")
    try:
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            pending = {}

            def submit():
                if interval := next(ranges, None):
                    first, last = interval
                    future = pool.submit(run_shard, arena, model_flags, args, shards, first, last)
                    pending[future] = first

            for _ in range(args.jobs):
                submit()
            while pending:
                finished, _ = wait(pending, return_when=FIRST_COMPLETED)
                for future in finished:
                    reports[pending.pop(future)] = future.result()
                    submit()
                save_progress(out, args, reports, prior, started, "running")
    except (Exception, KeyboardInterrupt):
        # Workers that finished during shutdown can already have committed a shard.
        reports = restore_reports(shards)
        save_progress(out, args, reports, prior, started, "interrupted")
        raise
    save_progress(out, args, reports, prior, started, "complete")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--battles", required=True, type=int)
    parser.add_argument("--arena", type=Path, default=Path("target/release/examples/ai_arena"))
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--simulations", type=int, default=32)
    parser.add_argument(
        "--suite",
        choices=(
            "curriculum",
            "expanded",
            "matchups",
            "varied",
            "arena",
            "mixed",
            "garrison",
            "full_garrison",
        ),
        default="curriculum",
    )
    parser.add_argument(
        "--compact", action="store_true", help="Store full search data only for training samples"
    )
    parser.add_argument(
        "--policy-openings", action="store_true", help="Retain visit counts for the first two plies"
    )
    parser.add_argument(
        "--objective", choices=("elimination", "raid", "headquarters", "pvp"), default="elimination"
    )
    parser.add_argument("--value-model", type=Path)
    parser.add_argument("--policy-model", type=Path)
    parser.add_argument("--jobs", type=int, default=len(os.sched_getaffinity(0)))
    parser.add_argument("--shard-size", type=int, default=1_000)
    args = parser.parse_args()
    if min(args.battles, args.simulations, args.jobs, args.shard_size) < 1 or args.seed < 0:
        parser.error("Use positive counts and a nonnegative seed.")
    if args.policy_openings and not args.compact:
        parser.error("--policy-openings applies to compact records.")
    if not shutil.which("zstd"):
        parser.error("zstd is required to compress the self-play corpus.")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    with (out / ".lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            parser.error(f"Self-play is already running in {out}.")
        try:
            run(args, out)
        except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
            parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
