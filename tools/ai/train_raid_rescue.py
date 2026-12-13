"""Refit an archived attacker using unique positive demonstrations from multiple generations."""

import argparse
import hashlib
import json
import os
from collections import Counter, defaultdict
from pathlib import Path

import torch
import train_raid_league_attack as league


def signature(steps):
    """Match the ordered choices even when shortlist indices or alternative order differ."""
    digest = hashlib.sha256()
    for inputs, chosen, _ in steps:
        # Fixed width float32 vectors. Preserve multiplicity and normalize signed zeros.
        vectors = [row.tobytes() for row in inputs.numpy() + 0.0]
        digest.update(len(vectors).to_bytes(4, "little"))
        digest.update(vectors.pop(chosen))
        for alternative in sorted(vectors):
            digest.update(alternative)
    return digest.digest()


def validation_row(row):
    # League validation weights the demonstrations within each family, including failures.
    # Label distinct source records separately for the league duplicate guard.
    defender = row["defender"]
    alias = json.dumps([defender, row.get("source")])
    outcomes = {}
    for profile, results in row["opponents"].items():
        if defender not in results:
            raise ValueError(f"Missing outcome against {defender}")
        outcomes[profile] = {alias: results[defender]}
    return dict(row, defender=alias, opponents=outcomes)


def examples(new, replays=(), unique_family=False):
    """Read each file once and pool only training demonstrations across generations."""
    splits = {}
    stats = Counter()
    best = {}
    demos = defaultdict(dict)
    seen_keys = set()
    paid = set()
    positive = {"new": set(), "replay": set()}
    observed = {"new": set(), "replay": set()}
    ranks = {"new": {}, "replay": {}}

    def validation_stream():
        # examples() needs one usable train row to validate both splits. Its training
        # result is discarded. Retain one original row and stream validation through it.
        sample = None
        for kind, files in (("replay", replays), ("new", [new])):
            for rows in files:
                seen = set()
                for row in rows:
                    family, defender, split = row["family"], row["defender"], row["split"]
                    source = row.get("source", "default")
                    if not all(
                        isinstance(s, str) and s.strip() for s in (family, defender, source)
                    ):
                        raise ValueError("Invalid raid family, defender or source")
                    if split not in ("train", "valid") or splits.setdefault(family, split) != split:
                        raise ValueError(f"Invalid or overlapping split for {family}")
                    key = (family, defender)
                    if (key, source) in seen:
                        raise ValueError(f"Duplicate row for {key} from {source}")
                    seen.add((key, source))
                    if split == "valid":
                        if kind == "new":
                            yield validation_row(row)
                        else:
                            stats["replay_validation_skipped"] += 1
                        continue
                    seen_keys.add(key)
                    observed[kind].add(family)
                    stats["rows"] += 1
                    stats[kind + "_rows"] += 1
                    counts = Counter(winners=Counter())
                    steps = league.winners(row, counts)
                    stats["games"] += counts["games"]
                    stats["official"] += counts["official"]
                    if not steps:
                        continue
                    paid.add(family)
                    profiles = counts["winners"]
                    winner = next(iter(profiles))
                    payout = row["opponents"][winner][defender]["payout"]
                    rank = payout["stars"], payout["honor"]
                    if rank[0] == 0:
                        stats["zero_rows"] += 1
                        continue
                    if sample is None:
                        sample = row
                    positive[kind].add(family)
                    ranks[kind][key] = max(rank, ranks[kind].get(key, rank))
                    if key in best and rank < best[key]:
                        continue
                    if key not in best or rank > best[key]:
                        demos[key].clear()
                        best[key] = rank
                    # winners() concatenates the non-forced decisions of each tied profile.
                    offset = 0
                    for profile in profiles:
                        n = sum(
                            len(step["inputs"]) > 1 for step in row["attack_trajectories"][profile]
                        )
                        trajectory = steps[offset : offset + n]
                        offset += n
                        fingerprint = signature(trajectory)
                        if fingerprint in demos[key]:
                            demos[key][fingerprint][1] += 1
                        else:
                            demos[key][fingerprint] = [trajectory, 1]
                    if offset != len(steps):
                        raise ValueError("League trajectory length mismatch")
        if sample is None:
            raise ValueError("No paid positive training trajectory")
        yield sample

    _, valid, league_stats = league.examples(validation_stream())
    train = []
    defenders = Counter(f for f, _ in demos)
    families_seen = defaultdict(set)
    if unique_family:
        for (family, _), unique in demos.items():
            families_seen[family].update(unique)
    family_sizes = {family: len(keys) for family, keys in families_seen.items()}
    stats["extra_duplicates"] = 0
    for (family, _), unique in sorted(demos.items()):
        for fingerprint, (trajectory, copies) in unique.items():
            stats["duplicates"] += copies - 1
            denominator = defenders[family] * len(unique)
            if unique_family:
                if fingerprint not in families_seen[family]:
                    stats["extra_duplicates"] += 1
                    continue
                families_seen[family].remove(fingerprint)
                denominator = family_sizes[family]
            mass = 1.0 / (denominator * len(trajectory))
            train.extend((x, chosen, mass) for x, chosen, _ in trajectory)
            stats["trajectories"] += 1
    families = observed["new"] | observed["replay"]
    new_ok, replay_ok = positive["new"], positive["replay"]
    stats.update(
        families=len(families),
        used_families=len(defenders),
        coverage=len(defenders) / len(families),
        dropped_zero_families=len(paid - set(defenders)),
        missing_families=len(families - paid),
        family_defenders=len(seen_keys),
        used_family_defenders=len(demos),
        positions=len(train),
        new_positive_families=len(new_ok),
        replay_positive_families=len(replay_ok),
        rescued_by_replay=len((replay_ok & observed["new"]) - new_ok),
        rescued_by_new=len((new_ok & observed["replay"]) - replay_ok),
        replay_only_positive_families=len(replay_ok - observed["new"]),
        new_only_positive_families=len(new_ok - observed["replay"]),
        replay_improved_matchups=sum(
            score > ranks["new"][k] for k, score in ranks["replay"].items() if k in ranks["new"]
        ),
        new_improved_matchups=sum(
            score > ranks["replay"][k] for k, score in ranks["new"].items() if k in ranks["replay"]
        ),
    )
    return train, valid, dict(train=dict(stats), valid=league_stats["valid"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--parent", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    parser.add_argument("--seed", type=int, default=121230)
    parser.add_argument("--replay", type=Path, action="append", default=[])
    parser.add_argument(
        "--unique-family",
        action="store_true",
        help="Weight each distinct demonstration once across defenders in a family",
    )
    parser.add_argument("new", type=Path)
    args = parser.parse_args()
    paths = [*args.replay, args.new]
    if len({p.resolve() for p in paths}) != len(paths):
        parser.error("Use each league file only once")
    os.umask(0o077)
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    torch.manual_seed(args.seed)
    train, valid, stats = examples(
        league.read_rows([args.new]),
        [league.read_rows([path]) for path in args.replay],
        unique_family=args.unique_family,
    )
    print(stats, flush=True)
    parent = json.loads(args.parent.read_text())
    model, report = league.fit(parent, train, valid, args.device, args.seed)
    report.update(
        stats=stats,
        seed=args.seed,
        unique_family=args.unique_family,
        device=args.device,
        parent_sha256=league.digest(args.parent),
        new=str(args.new),
        inputs={str(path): league.digest(path) for path in paths},
    )
    args.out.mkdir(exist_ok=True, parents=True)
    for name, obj in (("attack", model), ("fit", report)):
        (args.out / f"{name}.json").write_text(json.dumps(obj, allow_nan=False) + "\n")
    print(report["before"], report["selected"], flush=True)


if __name__ == "__main__":
    main()
