"""Measure throughput of identical, independent native PvP arena processes."""

import argparse
import hashlib
import json
import statistics
import subprocess
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from time import perf_counter


def measure(requests, command, counts, timeout):
    raids = [json.loads(row) for row in requests.splitlines()]
    if not raids or not all(r.get("digest_commands") for r in raids):
        raise ValueError("Provide JSONL arena requests with digest_commands enabled")

    def run(_):
        start = perf_counter()
        p = subprocess.run(
            command, input=requests, stdout=subprocess.PIPE, timeout=timeout, check=True
        )
        elapsed = perf_counter() - start
        replies = [json.loads(line) for line in p.stdout.splitlines()]
        signatures = []
        plies = 0
        for req, result in zip(raids, replies, strict=True):
            if req["raid"] != result["raid"]:
                raise ValueError("Unexpected raid id")
            for attack, defenders in sorted(result["opponents"].items()):
                for name, game in sorted(defenders.items()):
                    digest = result["command_digests"][attack][name]
                    if not digest:
                        raise ValueError("Missing command digest")
                    plies += game["plies"]
                    signatures.append(
                        (
                            result["raid"],
                            attack,
                            name,
                            digest,
                            game["plies"],
                            game["termination"],
                            game["payout"],
                        )
                    )
        if not plies:
            raise ValueError("No plies simulated")
        signature = hashlib.sha256(json.dumps(signatures, sort_keys=True).encode()).hexdigest()
        return elapsed, signature, plies

    _, expected, work = run(0)
    samples = defaultdict(list)
    for count in counts:
        start = perf_counter()
        with ThreadPoolExecutor(count) as pool:
            results = list(pool.map(run, range(count)))
        seconds = perf_counter() - start
        if any((digest, plies) != (expected, work) for _, digest, plies in results):
            raise ValueError("Simulation differs from warmup")
        samples[count].append(
            dict(
                wall_seconds=seconds,
                median_task_seconds=statistics.median(r[0] for r in results),
                plies_per_second=work * count / seconds,
            )
        )
    return dict(
        requests_sha256=hashlib.sha256(requests).hexdigest(),
        outcomes_sha256=expected,
        plies_per_process=work,
        median_plies_per_second={
            k: statistics.median(v["plies_per_second"] for v in group)
            for k, group in samples.items()
        },
        samples=dict(samples),
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--requests", type=Path, required=True)
    parser.add_argument("--workers", type=int, nargs="+", required=True)
    parser.add_argument("--timeout", type=int, default=600)
    parser.add_argument("command", nargs=argparse.REMAINDER, help="-- ARENA ARGS ...")
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command or min(args.workers) < 1 or args.timeout < 1:
        parser.error("Provide a command, positive worker counts and a positive timeout")
    print(
        json.dumps(
            measure(args.requests.read_bytes(), command, args.workers, args.timeout), indent=2
        )
    )
