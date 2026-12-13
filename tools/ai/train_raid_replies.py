#!/usr/bin/env python3
"""Verify defensive alternatives after archived PvP moves and train a policy correction."""

import argparse
import hashlib
import json
import sys
from collections import Counter
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from contextlib import ExitStack
from itertools import combinations, islice
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "pvp"))
from pvp_delta_smoke import patch
from train_raid_patterns import (
    archived_rows,
    compressed_rows,
    digest,
    json_line,
    layout_key,
    run_shard,
    write_json,
)

ATTACKS = {"Attack", "AttackAll", "AttackFrom"}
COMBAT = ATTACKS | {"Move", "Skip"}


def snapshots(row):
    state = row["position"]
    steps = row["steps"]
    ordered = [
        i
        for i, (cmd, _) in enumerate(steps)
        if (cmd if isinstance(cmd, str) else next(iter(cmd))) in COMBAT
    ]
    sequence = {step: ordinal for ordinal, step in enumerate(ordered)}
    by_phase = {}
    engagement = None
    for step, (command, delta) in enumerate(steps):
        before = state
        if delta:
            state = patch(state, delta, preserve=True)
        if step not in sequence or before["phase"] != "battle" or before["result"] is not None:
            continue
        if state["energy"] != before["energy"] + 1 or before["queue"]:
            continue
        units, observed = before["units"], state["units"]
        if len(units) != len(observed) or not any(u["own"] and u["hp"] > 0 for u in units):
            continue
        kind = command if isinstance(command, str) else next(iter(command))
        headquarters = sum(
            max(0, a["hp"] - b["hp"])
            for a, b in zip(units, observed, strict=True)
            if a["id"] == 1000 and not a["own"]
        )
        damage = sum(
            max(0, a["hp"] - b["hp"])
            for a, b in zip(units, observed, strict=True)
            if a["kind"] == "unit" and a["enemy"]
        )
        priority = (headquarters > 0, headquarters, damage, kind in ATTACKS, -step)
        phase = sequence[step] * 3 // max(1, len(ordered))
        candidate = (priority, step, before, state, command)
        if phase not in by_phase or priority > by_phase[phase][0]:
            by_phase[phase] = candidate
        if engagement is None and kind in ATTACKS:
            engagement = candidate
    chosen = {item[1]: item for item in by_phase.values()}
    if engagement is not None:
        chosen.setdefault(engagement[1], engagement)
    for _, step, before, after, command in sorted(chosen.values(), key=lambda item: item[1]):
        yield {
            "step": step,
            "position": before,
            "command": command,
            "observed": [[u["uid"], int(u["x"]), int(u["y"]), u["hp"]] for u in after["units"]],
        }


def prepare(args):
    files = ("train", "validation") if args.fresh_players else ("train", "validation", "test")
    counts = Counter()
    layouts = {name: set() for name in files}
    with args.held.open() as stream:
        sealed = {layout_key(json.loads(line)["position"]) for line in stream}
    fresh_players = set()
    for archive in args.archives:
        for row in archived_rows(archive):
            if args.fresh_players and not row["bot"]:
                fresh_players.add(layout_key(row["position"]))
            elif not args.fresh_players and (row["held"] or not row["bot"]):
                sealed.add(layout_key(row["position"]))
    fresh_players -= sealed
    by_seed = sorted(
        fresh_players,
        key=lambda base: hashlib.sha256((base + ":player-outcome-041226").encode()).digest(),
    )
    validation_players = set(by_seed[: max(1, len(by_seed) // 4)])
    args.out.mkdir(parents=True, exist_ok=True)
    paths = {name: args.out / f"{name}.jsonl" for name in files}
    manifests = {str(path): digest(path) for path in [args.held, *args.archives]}
    base_ids = {}
    with ExitStack() as stack:
        streams = {
            name: stack.enter_context(path.with_suffix(".tmp").open("w"))
            for name, path in paths.items()
        }
        raid = 0
        for archive in args.archives:
            for row in archived_rows(archive):
                raid += 1
                base = layout_key(row["position"])
                if args.fresh_players and (row["bot"] or base not in fresh_players):
                    continue
                base_id = base_ids.setdefault(base, len(base_ids) + 1)
                score = hashlib.sha256((base + ":verified-replies-041226").encode()).digest()[0]
                if args.fresh_players:
                    split = "validation" if base in validation_players else "train"
                else:
                    split = "test" if base in sealed else "validation" if score < 51 else "train"
                for snapshot in snapshots(row):
                    streams[split].write(
                        json_line(
                            dict(
                                snapshot,
                                raid=raid,
                                base=base_id,
                                bot=row["bot"],
                                validation=split != "train",
                                mission=row["mission"],
                            )
                        )
                    )
                    layouts[split].add(base)
                    counts[split] += 1
    if any(not counts[name] for name in files) or layouts["train"] & (
        layouts["validation"] | layouts.get("test", set())
    ):
        raise ValueError("Expected three disjoint sets of archived bases")
    for path in paths.values():
        path.with_suffix(".tmp").replace(path)
    stats = {name: {"positions": counts[name], "layouts": len(layouts[name])} for name in files}
    stats.update(inputs=manifests, split_version=1, fresh_players=args.fresh_players)
    if args.fresh_players:
        stats["layout_keys"] = {name: sorted(layouts[name]) for name in files}
    write_json(args.out / "splits.json", stats)
    print(json_line(stats).strip(), flush=True)


def verified_forks(stream, labels):
    forks = {}
    for path in labels:
        for row in compressed_rows(path):
            if row["status"] != "verified":
                continue
            key = row["raid"], row["step"]
            if key in forks:
                raise ValueError(f"Duplicate verified fork {key}")
            result = row["result"]
            actions = [result[name]["response"]["action"] for name in ("reference", "candidate")]
            forks[key] = row["base"], row["validation"], actions
    for row in map(json.loads, stream):
        key = row["raid"], row["step"]
        if key in forks:
            base, validation, actions = forks.pop(key)
            if (row["base"], row["validation"]) != (base, validation):
                raise ValueError(f"Wrong split or layout for verified fork {key}")
            yield dict(row, defence_fork=actions)
    if forks:
        raise ValueError(f"Missing archived positions for {len(forks)} verified forks")


def count_fork_outcomes(outcomes, counts):
    comparisons = []
    for attacker, games in outcomes.items():
        payouts = [games[name]["payout"] for name in ("reference", "candidate")]
        if any(payout is None for payout in payouts):
            counts[f"{attacker}_unsettled"] += 1
            continue
        reference, candidate = [payout["honor"] for payout in payouts]
        result = (
            "better" if candidate < reference else "worse" if candidate > reference else "equal"
        )
        counts[f"{attacker}_{result}"] += 1
        comparisons.append(result)
    if len(comparisons) == len(outcomes):
        counts["both_settled"] += 1
        if "better" in comparisons and "worse" in comparisons:
            counts["opposite"] += 1
        elif "better" in comparisons:
            counts["confirmed_better"] += 1
        elif "worse" in comparisons:
            counts["confirmed_worse"] += 1
        else:
            counts["confirmed_equal"] += 1


def outcome_preferences(row):
    for first, second in combinations(row.get("branches", ()), 2):
        payouts = [
            (first["games"][key]["payout"], second["games"][key]["payout"])
            for key in ("routes", "archived_attack")
        ]
        if any(a is None or b is None for a, b in payouts):
            continue
        savings = [a["honor"] - b["honor"] for a, b in payouts]
        if max(savings) > 0 and min(savings) >= 0:
            yield second["features"], first["features"]
        elif min(savings) < 0 and max(savings) <= 0:
            yield first["features"], second["features"]


def collect(args):
    args.out.mkdir(parents=True, exist_ok=True)
    cmd = [
        str(args.arena.resolve()),
        "--raid-verified-replies",
        str(args.pack),
        str(args.value),
        str(args.policy),
    ]
    inputs = [
        args.arena,
        args.pack / "scene.json",
        args.value,
        args.policy,
        args.starts,
        Path(__file__),
    ]
    labels = []
    if args.verified_outcomes:
        label_dir, opponent = args.verified_outcomes
        labels = sorted(label_dir.glob("*.jsonl.gz"))
        if not labels:
            raise ValueError(f"No verified reply shards in {label_dir}")
        cmd[1] = "--raid-verified-outcomes"
        cmd.append(str(opponent))
        inputs += [opponent, *labels]
    elif opponent := args.outcome_teacher or args.outcome_teacher_fast:
        cmd[1] = (
            "--raid-outcome-teacher-fast" if args.outcome_teacher_fast else "--raid-outcome-teacher"
        )
        cmd.append(str(opponent))
        inputs.append(opponent)
    elif args.siege_teacher:
        cmd[1] = "--raid-siege-teacher"
    elif args.candidate:
        cmd += list(map(str, args.candidate))
        inputs += args.candidate
    manifest = {"sha256": {str(path): digest(path) for path in inputs}, "shard": args.shard}
    if args.outcome_teacher_fast:
        manifest["continuation"] = "policy_and_rules"
    recipe = args.out / "run.json"
    if recipe.exists() and json.loads(recipe.read_text()) != manifest:
        raise ValueError("Run inputs changed. Use a fresh output directory")
    write_json(recipe, manifest)
    counts, extra = Counter(), Counter()
    with args.starts.open() as stream, ThreadPoolExecutor(args.jobs) as pool:
        rows = verified_forks(stream, labels) if labels else map(json.loads, stream)

        def submit(index):
            chunk = list(islice(rows, args.shard))
            if chunk:
                return pool.submit(run_shard, cmd, args.out / f"{index:06d}.jsonl.gz", chunk)
            return None

        pending = {future for i in range(args.jobs) if (future := submit(i)) is not None}
        index = args.jobs
        while pending:
            done, pending = wait(pending, return_when=FIRST_COMPLETED)
            for future in done:
                for row in compressed_rows(future.result()):
                    counts[row["status"]] += 1
                    if "outcomes" in row:
                        count_fork_outcomes(row["outcomes"], extra)
                    if "branches" in row:
                        preferences = sum(a != b for a, b in outcome_preferences(row))
                        extra["simulated_games"] += 2 * len(row["branches"])
                        extra["confirmed_positions"] += preferences > 0
                        extra["confirmed_preferences"] += preferences
                    if "samples" in row:
                        extra["siege_samples"] += len(row["samples"])
                        extra["headquarters_lost"] += sum(
                            sample["label"]["headquarters_lost"] for sample in row["samples"]
                        )
                    result = row.get("result") or {}
                    for field in ("reason", "better", "worse"):
                        if reason := result.get(field):
                            extra[f"{field}_{reason}"] += 1
                    if args.candidate and (reference := result.get("reference")):
                        choices = (reference, result.get("candidate", reference))
                        for label, choice in zip(("reference", "candidate"), choices, strict=True):
                            reply = choice["response"]["reply"]
                            extra[f"{label}_headquarters"] += choice["offers_headquarters"]
                            extra[f"{label}_guard_loss"] += bool(reply["lost_guards"])
                            extra[f"{label}_forced_payout"] += reply["attacker_wins"]
                stats = dict(counts, positions=sum(counts.values()), **extra)
                write_json(args.out / "progress.json", stats)
                print(json_line(stats).strip(), flush=True)
                if (future := submit(index)) is not None:
                    pending.add(future)
                index += 1


def fit(args):
    import torch
    from torch import nn
    from torch.nn import functional as F

    def pairs(folder):
        rows = []
        for path in sorted(folder.glob("*.jsonl.gz")):
            for row in compressed_rows(path):
                if args.outcomes:
                    moves = outcome_preferences(row)
                elif row["status"] == "verified":
                    label = row["result"]
                    moves = [(label["preferred"], label["rejected"])]
                else:
                    continue
                rows.extend((row["base"], (a, b)) for a, b in moves if a != b)
        if not rows:
            raise ValueError(f"No comparable labelled moves in {folder}")
        counts = Counter(base for base, _ in rows)
        moves = torch.tensor([features for _, features in rows])
        weights = torch.tensor([1 / counts[base] for base, _ in rows])
        return moves, weights / weights.mean(), set(counts)

    torch.manual_seed(args.seed)
    torch.set_num_threads(2)
    parent = json.loads(args.policy.read_text())
    train, weights, train_bases = pairs(args.train)
    validation, _, validation_bases = pairs(args.validation)
    if train_bases & validation_bases:
        raise ValueError("Validation layouts overlap with training")
    neurons = parent["hidden"]
    if len(neurons) > 112 or len(neurons[0]["weights"]) != train.shape[-1]:
        raise ValueError("The policy has no room for a compatible 16-neuron correction")
    base_w = torch.tensor([n["weights"] for n in neurons])
    base_b = torch.tensor([n["bias"] for n in neurons])
    base_out = torch.tensor([n["output"] for n in neurons])

    def parent_margin(x):
        logits = torch.relu(x @ base_w.T + base_b) @ base_out
        return logits[:, 0] - logits[:, 1]

    model = nn.Sequential(nn.Linear(train.shape[-1], 16), nn.ReLU(), nn.Linear(16, 1, bias=False))
    nn.init.zeros_(model[-1].weight)
    opt = torch.optim.AdamW(model.parameters(), lr=0.005)
    train_base = parent_margin(train)
    valid_base = parent_margin(validation)
    report = {
        "train": len(train),
        "validation": len(validation),
        "baseline": int((valid_base > 0).sum()),
        "train_layouts": len(train_bases),
        "validation_layouts": len(validation_bases),
        "outcome_labels": args.outcomes,
        "epochs": [],
        "seed": args.seed,
        "parent": digest(args.policy),
    }
    best = None
    for epoch in range(1, 25):
        for ids in torch.randperm(len(train)).split(64):
            correction = model(train[ids]).squeeze(-1)
            margin = train_base[ids] + correction[:, 0] - correction[:, 1]
            loss = (F.softplus(-margin) * weights[ids]).mean() + 0.15 * correction.square().mean()
            opt.zero_grad()
            loss.backward()
            opt.step()
        with torch.no_grad():
            residual = model(validation).squeeze(-1)
            margin = valid_base + residual[:, 0] - residual[:, 1]
            correct = int((margin > 0).sum())
            loss = F.softplus(-margin).mean().item()
            report["epochs"].append({"epoch": epoch, "correct": correct, "loss": loss})
            if best is None or (correct, -loss) > best[0]:
                best = ((correct, -loss), epoch, [x.detach().clone() for x in model.parameters()])
    (_, _), report["selected_epoch"], [w, b, o] = best
    parent["hidden"].extend(
        {"weights": vector, "bias": bias, "output": out}
        for vector, bias, out in zip(w.tolist(), b.tolist(), o.flatten().tolist(), strict=True)
    )
    args.out.mkdir(parents=True, exist_ok=True)
    write_json(args.out / "policy.json", parent)
    write_json(args.out / "fit.json", report)
    print(json_line({k: v for k, v in report.items() if k != "epochs"}).strip(), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="command", required=True)
    make = subs.add_parser("prepare")
    make.add_argument("archives", type=Path, nargs="+")
    make.add_argument("--held", type=Path, required=True)
    make.add_argument("--fresh-players", action="store_true")
    label = subs.add_parser("collect")
    for field in ("arena", "pack", "value", "policy", "starts"):
        label.add_argument(f"--{field}", type=Path, required=True)
    mode = label.add_mutually_exclusive_group()
    mode.add_argument("--candidate", type=Path, nargs=2, metavar=("VALUE", "POLICY"))
    mode.add_argument("--outcome-teacher", type=Path, metavar="ATTACK_POLICY")
    mode.add_argument("--outcome-teacher-fast", type=Path, metavar="ATTACK_POLICY")
    mode.add_argument("--siege-teacher", action="store_true")
    mode.add_argument(
        "--verified-outcomes", type=Path, nargs=2, metavar=("LABELS", "ATTACK_POLICY")
    )
    label.add_argument("--jobs", type=int, default=5)
    label.add_argument("--shard", type=int, default=24)
    train = subs.add_parser("fit")
    for field in ("policy", "train", "validation"):
        train.add_argument(f"--{field}", type=Path, required=True)
    train.add_argument("--seed", type=int, default=4121110)
    train.add_argument("--outcomes", action="store_true")
    for entry in (make, label, train):
        entry.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "collect" and min(args.jobs, args.shard) <= 0:
        parser.error("Expected positive --jobs and --shard")
    {"prepare": prepare, "collect": collect, "fit": fit}[args.command](args)


if __name__ == "__main__":
    main()
