#!/usr/bin/env python3
"""Generate raids from archived starts, distil the defender and run paired matches."""

import argparse
import gzip
import hashlib
import json
import os
import random
import subprocess
import time
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from tempfile import TemporaryFile

SIEGE_EXPERIMENTS = (
    "immediate",
    "replan",
    "wide",
    "perimeter",
    "stars",
    "payout",
    "retarget",
    "deep",
)


def json_line(row):
    return json.dumps(row, separators=(",", ":"), allow_nan=False) + "\n"


def write_json(path, row):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(row, indent=2, allow_nan=False) + "\n")
    temporary.replace(path)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def archived_rows(path):
    with subprocess.Popen(["zstd", "-dc", "--", path], stdout=subprocess.PIPE) as stream:
        for line in stream.stdout:
            yield json.loads(line)
        if stream.wait():
            raise RuntimeError(f"Unable to read {path}")


def layout_key(position):
    layout = sorted(
        (u["kind"], u["id"], u["x"], u["y"], u["w"], u["h"])
        for u in position["units"]
        if not u["own"] and u["kind"] in ("building", "decor")
    )
    return hashlib.sha256(json_line(layout).encode()).hexdigest()


def prepare(args):
    tables = {"development": [], "held": []}
    starts = []
    seen = set()
    sealed = set()
    archive_counts = {}
    for path in args.archives:
        number = 0
        for row in archived_rows(path):
            number += 1
            start = {k: row[k] for k in ("mission", "position")}
            # Use coordinates and footprints. Upgrades and changing garrisons
            # cannot move an otherwise identical base between data splits.
            key = layout_key(start["position"])
            held = row["held"] or not row["bot"]
            if held:
                sealed.add(key)
            identity = hashlib.sha256(json_line(start).encode()).hexdigest()
            if identity not in seen:
                seen.add(identity)
                starts.append((key, start, row["bot"], held))
        archive_counts[str(path)] = {"starts": number, "sha256": digest(path)}

    for raid, (base, start, bot, held) in enumerate(starts, 1):
        if base not in sealed or held:
            tables["held" if held else "development"].append(
                dict(start, raid=raid, base=base, bot=bot)
            )
    args.out.mkdir(parents=True, exist_ok=True)
    stats = {"archives": archive_counts, "sealed_layouts": len(sealed)}
    for split, rows in tables.items():
        if not rows:
            raise ValueError(f"No {split} raid starts")
        path = args.out / f"{split}.jsonl"
        with path.with_suffix(".tmp").open("w") as stream:
            stream.writelines(map(json_line, rows))
        path.with_suffix(".tmp").replace(path)
        stats[split] = {
            "starts": len(rows),
            "layouts": len({row["base"] for row in rows}),
            "player_bases": sum(not row["bot"] for row in rows),
            "sha256": digest(path),
        }
    stats["discarded_overlap"] = len(starts) - sum(map(len, tables.values()))
    write_json(args.out / "splits.json", stats)
    print(json.dumps(stats), flush=True)


def load_starts(path):
    with path.open() as stream:
        return list(map(json.loads, stream))


def prepare_benchmark(args):
    excluded = set()
    for path in args.exclude_starts:
        with path.open() as stream:
            excluded.update(layout_key(json.loads(line)["position"]) for line in stream)
    for path in args.exclude_splits:
        splits = json.loads(path.read_text())["layout_keys"]
        excluded.update(splits.get("train", ()))
        excluded.update(splits.get("validation", ()))

    held = {
        layout_key(row["position"])
        for path in args.archives
        for row in archived_rows(path)
        if row["held"] or not row["bot"]
    } - excluded
    layouts = defaultdict(set)
    player_layouts = set()
    counts = Counter()
    args.out.mkdir(parents=True, exist_ok=True)
    starts = args.out / "starts.jsonl"
    temporary = starts.with_suffix(".tmp")
    with temporary.open("w") as stream:
        for path in args.archives:
            for row in archived_rows(path):
                position = row["position"]
                key = layout_key(position)
                if key not in held:
                    continue
                deployment = tuple(
                    sorted(
                        (u["id"], u["x"], u["y"], u["hp"], u["attack"], u["distance"], u["speed"])
                        for u in position["units"]
                        if u["own"] and u["hp"] > 0
                    )
                )
                if not deployment or deployment in layouts[key]:
                    continue
                layouts[key].add(deployment)
                if not row["bot"]:
                    player_layouts.add(key)
                counts["starts"] += 1
                counts["player_starts"] += not row["bot"]
                stream.write(
                    json_line(
                        {
                            "raid": counts["starts"],
                            "base": key,
                            "bot": row["bot"],
                            "mission": row["mission"],
                            "position": position,
                        }
                    )
                )
    if not counts["starts"]:
        raise ValueError("No archived benchmark starts remain after exclusions")
    checksum = digest(temporary)
    if starts.exists() and digest(starts) != checksum:
        temporary.unlink()
        raise ValueError(f"Benchmark starts changed. Use a fresh directory instead of {args.out}")
    temporary.replace(starts)
    report = {
        "starts": counts["starts"],
        "player_starts": counts["player_starts"],
        "layouts": len(layouts),
        "player_layouts": len(player_layouts),
        "paired_raid_attempts": 2 * counts["starts"],
        "excluded_layouts": len(excluded),
        "sha256": checksum,
        "inputs": {
            str(path): digest(path)
            for path in [*args.archives, *args.exclude_starts, *args.exclude_splits]
        },
    }
    write_json(args.out / "benchmark.json", report)
    print(json_line(report).strip(), flush=True)


def schedule(starts, seed, first, count):
    by_base = defaultdict(list)
    for row in starts:
        by_base[row["base"]].append(row)
    bases = sorted(by_base)
    if not bases:
        raise ValueError("No training layouts")
    period = len(bases)
    for cycle in range(first // period, (first + count - 1) // period + 1):
        order = bases.copy()
        random.Random(f"{seed}:layout:{cycle}").shuffle(order)
        for i in range(max(first - cycle * period, 0), min(first + count - cycle * period, period)):
            raid = cycle * period + i
            rng = random.Random(f"{seed}:raid:{raid}")
            options = by_base[order[i]]
            start = options[(rng.randrange(len(options)) + cycle) % len(options)]
            # Keep some exact human landings. Vary the radius and pilot on
            # independent schedules so each can appear with each other.
            radius = (0, 3, 5, 7)[(cycle + i) % 4]
            yield {
                **start,
                "raid": raid,
                "template": start["raid"],
                "seed": rng.getrandbits(64),
                "radius": radius,
                "archived_opponent": bool((cycle // 4 + rng.randrange(2)) % 2),
            }


def compressed_rows(path):
    with gzip.open(path, "rt") as stream:
        yield from map(json.loads, stream)


def run_shard(command, path, batch):
    if path.exists() and path.stat().st_size:
        if [(r["raid"], r.get("step")) for r in compressed_rows(path)] != [
            (r["raid"], r.get("step")) for r in batch
        ]:
            raise ValueError(f"Unexpected raid or step IDs in {path}")
        return path
    with TemporaryFile() as requests, TemporaryFile() as errors:
        for row in batch:
            requests.write(json_line(row).encode())
        requests.seek(0)
        temporary = path.with_suffix(".partial")
        with subprocess.Popen(
            command, stdin=requests, stdout=subprocess.PIPE, stderr=errors
        ) as arena:
            complete = False
            with gzip.open(temporary, "wb", compresslevel=3) as output:
                for request in batch:
                    line = arena.stdout.readline()
                    if not line:
                        break
                    row = json.loads(line)
                    if (row["raid"], row.get("step")) != (request["raid"], request.get("step")):
                        raise ValueError(f"Unexpected raid ID from {command[0]}")
                    row["bot_base"] = request["bot"]
                    if "deployment" in row:
                        row["template"] = request["template"]
                        row["radius"] = request["radius"]
                        original = [
                            (int(u["x"]), int(u["y"]))
                            for u in request["position"]["units"]
                            if u["own"] and u["hp"] > 0
                        ]
                        row["moved_attackers"] = sum(
                            tuple(cell) != old
                            for cell, old in zip(row["deployment"], original, strict=True)
                        )
                    output.write(json_line(row).encode())
                else:
                    complete = not arena.stdout.read(1) and arena.wait() == 0
            if complete:
                # Close gzip first so the final file always has its trailer.
                with temporary.open("rb") as output:
                    os.fsync(output.fileno())
                temporary.replace(path)
                directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
                try:
                    os.fsync(directory)
                finally:
                    os.close(directory)
                return path
            arena.terminate()
        errors.seek(0)
        raise RuntimeError(f"Shard {batch[0]['raid']} failed: {errors.read().decode().strip()}")


def siege_control(args, sources):
    directory, value = args.siege_control
    settings = json.loads((directory / "run.json").read_text())
    report = json.loads((directory / "result.json").read_text())
    if (
        settings["controller"] != "siege"
        or not settings["all_starts"]
        or settings["budget"] != args.budget
        or settings["limit"] != args.limit
        or settings["inputs"]["value"] != digest(value)
        or any(
            settings["inputs"][key] != digest(sources[key])
            for key in ("scene", "starts", "policy", "opponent")
        )
    ):
        raise ValueError("The completed siege control uses different game settings or weights")
    candidate = json.loads(args.value.read_text())
    candidate.pop("pvp_siege_head", None)
    if candidate != json.loads(value.read_text()):
        raise ValueError("Candidate and cached siege control differ in shared Value weights")
    rows = {}
    for path in sorted(directory.glob("*.jsonl.gz")):
        for row in compressed_rows(path):
            for attacker, pair in row["matches"].items():
                key = row["raid"], attacker
                if key in rows:
                    raise ValueError(f"Duplicate siege control result for {key}")
                rows[key] = pair["candidate"]
        sources[f"siege_control/{path.name}"] = path
    if len(rows) != report["all"]["pairs"]:
        raise ValueError("Incomplete siege control files")
    sources["siege_control/settings"] = directory / "run.json"
    sources["siege_control/value"] = value
    return rows


def play(args):
    starts = load_starts(args.starts)
    evaluating = args.mode == "evaluate"
    grouped = evaluating and args.all_starts
    if grouped and args.first >= len(starts):
        raise ValueError("No benchmark starts at the requested offset")
    if args.count is None:
        args.count = max(0, len(starts) - args.first) if grouped else 100
    command = [
        str(args.arena.resolve()),
        "--raid-pattern-match" if evaluating else "--raid-pattern-teacher",
        str(args.pack),
        str(args.budget),
        str(args.limit),
        str(args.value),
        str(args.policy),
        str(args.opponent),
    ]
    sources = {
        "arena": args.arena,
        "scene": args.pack / "scene.json",
        "starts": args.starts,
        "value": args.value,
        "policy": args.policy,
        "opponent": args.opponent,
    }
    if args.arena_binary is not None:
        sources["arena_binary"] = args.arena_binary
    control = {}
    if evaluating:
        if args.controller == "policy":
            command.extend(map(str, (args.candidate_value, args.candidate_policy)))
            sources.update(
                candidate_value=args.candidate_value, candidate_policy=args.candidate_policy
            )
        elif args.controller in SIEGE_EXPERIMENTS:
            command[1] = "--raid-siege-experiment-with-control"
            command.append(args.controller)
        else:
            command[1] = {
                "plans": "--raid-plan-search-with-control",
                "adaptive": "--raid-adaptive-plans-with-control",
                "siege": "--raid-siege-plans-with-control",
                "siege-model": "--raid-siege-model-with-control",
            }[args.controller]
        if args.siege_control:
            control = siege_control(args, sources)
            command[1] = (
                "--raid-siege-model"
                if args.controller == "siege-model"
                else "--raid-siege-experiment"
            )
        if any(not row["bot"] for row in starts):
            # Prefer independent player bases. Keep only one replay per layout
            # ahead of repeats in the deterministic evaluation order.
            starts.sort(key=lambda row: (row["bot"], row["raid"]))
        rng = random.Random(args.seed)
        order = {}
        screening = {}
        for player in (True, False):
            pool = [row for row in starts if row["bot"] != player]
            rng.shuffle(pool)
            if args.screen_layouts:
                distinct = {}
                for row in pool:
                    distinct.setdefault(row["base"], row)
                if len(distinct) < args.screen_layouts:
                    raise ValueError("Too few unique layouts for the requested screening sample")
                screening.update(
                    (row["base"], row) for row in list(distinct.values())[: args.screen_layouts]
                )
            for row in pool:
                order.setdefault(row["raid"] if grouped else row["base"], row)
        selected = list(order.values())
        if args.screen_layouts:
            selected = (
                [row for row in selected if row["base"] not in screening]
                if args.exclude_screen
                else list(screening.values())
            )
        if args.base_group != "all":
            selected = [row for row in selected if row["bot"] == (args.base_group == "bots")]
        if args.exclude_layout_raid:
            by_raid = {row["raid"]: row["base"] for row in starts}
            excluded = {by_raid[raid] for raid in args.exclude_layout_raid}
            selected = [row for row in selected if row["base"] not in excluded]
        selected = selected[args.first : args.first + args.count]
        args.count = len(selected)
        if args.count == 0:
            raise ValueError("The requested evaluation contains no raid starts")
        selected = iter(selected)
    else:
        command.append(str(args.depth))
        selected = schedule(starts, args.seed, args.first, args.count)

    args.out.mkdir(parents=True, exist_ok=True)
    manifest = {
        "inputs": {name: digest(path) for name, path in sources.items()},
        "driver": digest(Path(__file__)),
        **{
            key: getattr(args, key)
            for key in ("seed", "first", "count", "budget", "depth", "limit", "shard")
        },
    }
    if evaluating:
        manifest.update(controller=args.controller, all_starts=grouped)
        if args.screen_layouts:
            manifest.update(screen_layouts=args.screen_layouts, exclude_screen=args.exclude_screen)
        if args.base_group != "all" or args.exclude_layout_raid:
            manifest.update(
                base_group=args.base_group, exclude_layout_raid=args.exclude_layout_raid
            )
    config = args.out / "run.json"
    if config.exists() and json.loads(config.read_text()) != manifest:
        raise ValueError(f"Run settings changed. Use a fresh directory instead of {args.out}")
    write_json(config, manifest)
    counts = Counter()
    layouts = set()
    deployments = set()
    comparison = defaultdict(list)
    by_layout = defaultdict(lambda: defaultdict(list))
    base_by_raid = {row["raid"]: row["base"] for row in starts} if grouped else {}
    start = time.monotonic()
    from itertools import islice

    with ThreadPoolExecutor(args.jobs) as executor:

        def submit():
            batch = list(islice(selected, args.shard))
            return (
                executor.submit(
                    run_shard, command, args.out / f"{batch[0]['raid']:08d}.jsonl.gz", batch
                )
                if batch
                else None
            )

        pending = {future for _ in range(args.jobs) if (future := submit()) is not None}
        while pending:
            future = next(as_completed(pending))
            pending.remove(future)
            for row in compressed_rows(future.result()):
                counts["battles"] += 1
                if evaluating:
                    for attacker, pair in row["matches"].items():
                        baseline = control[row["raid"], attacker] if control else pair["parent"]
                        p, c = baseline["payout"], pair["candidate"]["payout"]
                        group = "bot_bases" if row["bot_base"] else "player_bases"
                        if grouped:
                            base = base_by_raid[row["raid"]]
                            for split in ("all", group, attacker):
                                by_layout[split][base].append((p, c))
                        else:
                            scores = tuple(
                                None if payout is None else payout["honor"] for payout in (p, c)
                            )
                            comparison[attacker].append(scores)
                            comparison[f"{attacker}_{group}"].append(scores)
                    continue
                layouts.add(row["base"])
                deployments.add((row["template"], tuple(map(tuple, row["deployment"]))))
                counts["varied_deployments"] += row["moved_attackers"] > 0
                positions = row["positions"]
                counts["positions"] += len(positions)
                counts["decisions"] += row["game"]["plies"]
                counts["changed_decisions"] += sum(
                    p["shallow_choice"] != p["deep_choice"] for p in positions
                )
                counts[row["game"]["termination"]] += 1
                counts[row["opponent"]] += 1
                if payout := row["game"]["payout"]:
                    counts[f"stars_{payout['stars']}"] += 1
            elapsed = time.monotonic() - start
            report = dict(
                counts,
                seconds=round(elapsed, 2),
                battles_per_second=round(counts["battles"] / max(elapsed, 0.001), 4),
            )
            if grouped:
                report.update(
                    layouts=len(by_layout["all"]), paired_raid_attempts=2 * counts["battles"]
                )
            elif evaluating:
                report["opponents"] = {
                    name: paired(deltas, args.seed) for name, deltas in comparison.items()
                }
            else:
                report.update(layouts=len(layouts), unique_deployments=len(deployments))
            write_json(args.out / "progress.json", report)
            print(json_line(report).strip(), flush=True)
            if (future := submit()) is not None:
                pending.add(future)
    if grouped:
        result = {label: paired_layouts(rows, args.seed) for label, rows in by_layout.items()}
        write_json(args.out / "result.json", result)
        print(json_line(result["all"]).strip(), flush=True)


def paired_layouts(groups, seed):
    metrics = []
    counts = Counter()
    for games in groups.values():
        counts["pairs"] += len(games)
        final = [(p, c) for p, c in games if p is not None and c is not None]
        if not final:
            continue
        n = len(final)
        wins = sum(c["honor"] < p["honor"] for p, c in final)
        ties = sum(c["honor"] == p["honor"] for p, c in final)
        counts["both_settled"] += n
        counts["candidate_better"] += wins
        counts["candidate_worse"] += n - wins - ties
        counts["equal"] += ties
        metrics.append(
            (
                100 * (wins + 0.5 * ties) / n,
                sum(p["honor"] - c["honor"] for p, c in final) / n,
                100 * sum((c["stars"] == 0) - (p["stars"] == 0) for p, c in final) / n,
                100 * sum((p["stars"] >= 2) - (c["stars"] >= 2) for p, c in final) / n,
                100 * sum((p["stars"] >= 3) - (c["stars"] >= 3) for p, c in final) / n,
                100 * wins / n,
            )
        )
    report = dict(counts, layouts=len(groups), layouts_with_paired_final=len(metrics))
    unresolved = counts["pairs"] - counts["both_settled"]
    report["unresolved_pairs"] = unresolved
    if counts["pairs"]:
        wins = counts["candidate_better"]
        report["strict_win_all_pairs_bounds_pct"] = [
            100 * wins / counts["pairs"],
            100 * (wins + unresolved) / counts["pairs"],
        ]
    if metrics:
        report["strict_win_paid_pairs_pct"] = (
            100 * counts["candidate_better"] / counts["both_settled"]
        )
        rng = random.Random(seed)
        n = len(metrics)

        def means(sample):
            return tuple(sum(column) / n for column in zip(*sample, strict=True))

        bootstrap = [means(rng.choices(metrics, k=n)) for _ in range(1200)]
        for index, (label, estimate) in enumerate(
            zip(
                (
                    "paired_score_pct",
                    "honor_saved",
                    "zero_star_gain_pp",
                    "second_star_denied_pp",
                    "third_star_denied_pp",
                    "strict_win_layout_pct",
                ),
                means(metrics),
                strict=True,
            )
        ):
            distribution = sorted(sample[index] for sample in bootstrap)
            report[label] = estimate
            report[f"{label}_ci95"] = [distribution[30], distribution[1169]]
    return report


def paired(pairs, seed):
    settled = [
        candidate - parent
        for parent, candidate in pairs
        if parent is not None and candidate is not None
    ]
    stats = {
        "pairs": len(pairs),
        "both_settled": len(settled),
        "parent_settled": sum(parent is not None for parent, _ in pairs),
        "candidate_settled": sum(candidate is not None for _, candidate in pairs),
        "candidate_better": sum(d < 0 for d in settled),
        "candidate_worse": sum(d > 0 for d in settled),
        "equal": settled.count(0),
    }
    if settled:
        rng = random.Random(seed)
        n = len(settled)
        bootstrap = sorted(sum(rng.choices(settled, k=n)) / n for _ in range(1200))
        stats["candidate_attacker_honor_delta"] = sum(settled) / n
        stats["ci95"] = [bootstrap[30], bootstrap[1169]]
    return stats


def fit(args):
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    import numpy as np
    import torch
    from torch import nn
    from torch.nn import functional as F

    parent_policy = json.loads(args.policy.read_text())
    parent_value = json.loads(args.value.read_text())
    torch.manual_seed(args.seed)
    torch.set_num_threads(2)
    torch.use_deterministic_algorithms(True)
    device = torch.device(
        "cuda"
        if args.device == "auto" and torch.cuda.is_available()
        else "cpu"
        if args.device == "auto"
        else args.device
    )
    if device.type == "cuda" and not torch.cuda.is_available():
        raise ValueError("This PyTorch environment has no CUDA device")
    if parent_policy["format"] != "warzone-self-play-policy-v3":
        raise ValueError("The raid-pattern fitter expects the entity-based policy v3")
    batches = sorted({path for directory in args.corpus for path in directory.glob("*.jsonl.gz")})
    policy_counts, value_counts = Counter(), Counter()
    ids = set()
    stars = Counter()
    width = None
    for path in batches:
        for row in compressed_rows(path):
            if row["raid"] in ids:
                raise ValueError("Duplicate generated raid ID across corpora")
            ids.add(row["raid"])
            policy_counts[row["base"]] += len(row["positions"])
            if row["positions"] and width is None:
                width = len(row["positions"][0]["features"])
            if payout := row["game"]["payout"]:
                stars[payout["stars"]] += 1
                value_counts[row["base"]] += len(row["positions"])
    if not width or not sum(value_counts.values()):
        raise ValueError("Need samples with official PvP payouts to fit Value")
    hidden = parent_policy["hidden"]
    action_width = len(hidden[0]["weights"])
    policy = nn.Sequential(
        nn.Linear(action_width, len(hidden)), nn.ReLU(), nn.Linear(len(hidden), 1, bias=False)
    )
    value = nn.Sequential(nn.Linear(width, 48), nn.ReLU(), nn.Linear(48, 4))
    with torch.no_grad():
        policy[0].weight.copy_(torch.tensor([n["weights"] for n in hidden]))
        policy[0].bias.copy_(torch.tensor([n["bias"] for n in hidden]))
        policy[2].weight.copy_(torch.tensor([[n["output"] for n in hidden]]))
        value[2].weight.zero_()
        value[2].bias.zero_()
    policy, value = policy.to(device), value.to(device)
    optimizers = [
        torch.optim.AdamW(policy.parameters(), lr=0.0003),
        torch.optim.AdamW(value.parameters(), lr=0.001),
    ]
    args.out.mkdir(parents=True, exist_ok=True)
    report = {
        "battles": len(ids),
        "layouts": len(policy_counts),
        "terminal_battles": sum(stars.values()),
        "policy_positions": sum(policy_counts.values()),
        "value_positions": sum(value_counts.values()),
        "stars": dict(stars),
        "device": str(device),
        "torch": torch.__version__,
        "parent_policy": digest(args.policy),
        "parent_value": digest(args.value),
        "corpus": {str(path): digest(path) for path in batches},
        "seed": args.seed,
        "epochs": [],
    }

    def tensor(x):
        return torch.as_tensor(x, device=device)

    def update(batch):
        policy_examples = sorted(batch, key=lambda row: len(row[0]["visits"]))
        for i in range(0, len(policy_examples), 64):
            examples = policy_examples[i : i + 64]
            size = max(len(p["visits"]) for p, _, _ in examples)
            actions = np.zeros((len(examples), size, action_width), dtype=np.float32)
            targets = np.zeros((len(examples), size), dtype=np.float32)
            mask = np.zeros((len(examples), size), dtype=np.bool_)
            weights = np.empty(len(examples), dtype=np.float32)
            for idx, (p, key, _) in enumerate(examples):
                n = len(p["visits"])
                actions[idx, :n] = p["actions"]
                targets[idx, :n] = np.asarray(p["visits"], dtype=np.float32) / sum(p["visits"])
                mask[idx, :n] = True
                weights[idx] = 1 / policy_counts[key]
            logits = policy(tensor(actions)).squeeze(-1).masked_fill(~tensor(mask), -1e9)
            loss = -(tensor(targets) * logits.log_softmax(1)).sum(1)
            w = tensor(weights)
            optimizers[0].zero_grad()
            ((loss * w).sum() / w.sum()).backward()
            optimizers[0].step()

        with_result = [(p, key, label) for p, key, label in batch if label is not None]
        for i in range(0, len(with_result), 128):
            examples = with_result[i : i + 128]
            x = tensor(np.asarray([p["features"] for p, _, _ in examples], dtype=np.float32))
            log_prior = (
                tensor(np.asarray([p["prior"] for p, _, _ in examples], dtype=np.float32))
                .clamp_min(1e-12)
                .log()
            )
            y = tensor([label for _, _, label in examples])
            w = tensor([1 / value_counts[key] for _, key, _ in examples])
            loss = F.cross_entropy(log_prior + value(x), y, reduction="none")
            optimizers[1].zero_grad()
            ((loss * w).sum() / w.sum()).backward()
            optimizers[1].step()

    rng = random.Random(args.seed)
    for epoch in range(args.epochs):
        started = time.monotonic()
        rng.shuffle(batches)
        examples = []
        for path in batches:
            for row in compressed_rows(path):
                payout = row["game"]["payout"]
                label = None if payout is None else payout["stars"]
                examples.extend((p, row["base"], label) for p in row["positions"])
                if len(examples) >= 512:
                    rng.shuffle(examples)
                    update(examples)
                    examples.clear()
        if examples:
            rng.shuffle(examples)
            update(examples)
        if device.type == "cuda":
            torch.cuda.synchronize()
        elapsed = time.monotonic() - started
        stats = {
            "epoch": epoch + 1,
            "seconds": round(elapsed, 2),
            "positions_per_second": round(report["policy_positions"] / elapsed, 1),
        }
        report["epochs"].append(stats)
        print(json_line(stats).strip(), flush=True)

    parent_policy["training_battles"] += len(ids)
    parent_policy["hidden"] = [
        {"weights": w, "bias": b, "output": out}
        for w, b, out in zip(
            policy[0].weight.tolist(),
            policy[0].bias.tolist(),
            policy[2].weight.flatten().tolist(),
            strict=True,
        )
    ]
    parent_value["pvp_objective_head"] = {
        "side": "defence",
        "output_bias": value[2].bias.tolist(),
        "hidden": [
            {"weights": w, "bias": b, "output": out}
            for w, b, out in zip(
                value[0].weight.tolist(),
                value[0].bias.tolist(),
                value[2].weight.T.tolist(),
                strict=True,
            )
        ],
    }
    write_json(args.out / "policy.json", parent_policy)
    write_json(args.out / "value.json", parent_value)
    write_json(args.out / "fit.json", report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="mode", required=True)
    prep = commands.add_parser("prepare")
    prep.add_argument("--out", type=Path, required=True)
    prep.add_argument("archives", type=Path, nargs="+")
    bench = commands.add_parser("prepare-benchmark")
    bench.add_argument("--out", type=Path, required=True)
    bench.add_argument("--exclude-starts", type=Path, nargs="+", required=True)
    bench.add_argument("--exclude-splits", type=Path, nargs="*", default=[])
    bench.add_argument("archives", type=Path, nargs="+")
    trainer = commands.add_parser("fit")
    for name in ("policy", "value", "out"):
        trainer.add_argument(f"--{name}", type=Path, required=True)
    trainer.add_argument("--corpus", type=Path, nargs="+", required=True)
    trainer.add_argument("--device", choices=("auto", "cpu", "cuda"), default="auto")
    trainer.add_argument("--epochs", type=int, default=6)
    trainer.add_argument("--seed", type=int, default=312191703)
    for command in ("generate", "evaluate"):
        run = commands.add_parser(command)
        for name in ("arena", "pack", "value", "policy", "opponent", "starts", "out"):
            run.add_argument(f"--{name}", type=Path, required=True)
        run.add_argument(
            "--arena-binary", type=Path, help="Record the binary hash when --arena is a launcher"
        )
        if command == "evaluate":
            run.add_argument("--candidate-value", type=Path)
            run.add_argument("--candidate-policy", type=Path)
            run.add_argument(
                "--controller",
                choices=("policy", "plans", "adaptive", "siege", "siege-model", *SIEGE_EXPERIMENTS),
                default="policy",
            )
            run.add_argument("--all-starts", action="store_true")
            run.add_argument("--siege-control", type=Path, nargs=2, metavar=("RESULTS", "VALUE"))
            run.add_argument(
                "--screen-layouts", type=int, help="Fixed number of layouts from each base group"
            )
            run.add_argument(
                "--exclude-screen",
                action="store_true",
                help="Keep only layouts outside the screening split",
            )
            run.add_argument("--base-group", choices=("all", "players", "bots"), default="all")
            run.add_argument(
                "--exclude-layout-raid",
                type=int,
                nargs="+",
                help="Exclude every deployment on the listed raids' layouts",
            )
        for name, default in (
            ("seed", 312191703),
            ("first", 0),
            ("count", None),
            ("jobs", 4),
            ("budget", 96),
            ("depth", 512),
            ("limit", 240),
            ("shard", 8),
        ):
            run.add_argument(f"--{name}", type=int, default=default)
    args = parser.parse_args()
    if (
        args.mode == "evaluate"
        and args.siege_control
        and (args.controller not in ("siege-model", *SIEGE_EXPERIMENTS) or not args.all_starts)
    ):
        parser.error("--siege-control requires a siege candidate and --all-starts")
    if args.mode == "evaluate" and (
        args.screen_layouts is not None
        and (args.screen_layouts <= 0 or not args.all_starts)
        or args.exclude_screen
        and args.screen_layouts is None
    ):
        parser.error(
            "Use a positive --screen-layouts with --all-starts and optionally --exclude-screen"
        )
    if (
        args.mode == "evaluate"
        and (args.base_group != "all" or args.exclude_layout_raid)
        and not args.all_starts
    ):
        parser.error("--base-group and --exclude-layout-raid require --all-starts")
    if args.mode == "prepare":
        prepare(args)
    elif args.mode == "prepare-benchmark":
        prepare_benchmark(args)
    elif args.mode == "fit":
        if args.epochs < 1:
            parser.error("Expected a positive epoch count")
        fit(args)
    elif (
        min(args.jobs, args.shard, args.budget) <= 0
        or args.first < 0
        or (args.count is not None and args.count <= 0)
    ):
        parser.error("Expected positive budgets, worker and game counts, and nonnegative first ID")
    else:
        if (
            args.mode == "evaluate"
            and args.controller == "policy"
            and not (args.candidate_value and args.candidate_policy)
        ):
            parser.error("Policy evaluation needs --candidate-value and --candidate-policy")
        play(args)


if __name__ == "__main__":
    main()
