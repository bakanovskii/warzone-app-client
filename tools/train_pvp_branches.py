#!/usr/bin/env python3
"""Fit two PvP values on the same settled continuations, with and without a paired loss."""

import argparse
import json
import os
import subprocess
from collections import Counter
from concurrent.futures import ThreadPoolExecutor, as_completed
from itertools import combinations, islice
from pathlib import Path

import torch
from run_self_play import digest, write_json
from torch.nn import functional as F
from train_pvp_value import BASE, HONOR, Value, checkpoint, cut


def sources(snapshot, limit):
    seed, battles, files = cut(snapshot)
    if not 0 < limit <= battles:
        raise ValueError(f"{snapshot} contains {battles} games, requested {limit}")
    parts = []
    for path in files:
        _, start, end = path.parent.name.split("-")
        count = min(int(end), limit) - int(start) + 1
        if count <= 0:
            break
        parts.append((path, count))
    if sum(count for _, count in parts) != limit:
        raise ValueError(f"Discontinuous source for {snapshot}")
    return seed, parts


def label(args, seed, source, count, destination):
    if destination.exists():
        return
    with subprocess.Popen(["zstd", "-qdc", source], stdout=subprocess.PIPE) as archive:
        records = b"".join(islice(archive.stdout, count))
        for _ in archive.stdout:
            pass
        if archive.wait():
            raise RuntimeError(f"Decompression failed for {source}")
    temporary = destination.with_suffix(".tmp")
    if args.confirm_budget:
        mode = [
            "--pvp-depth-forks",
            str(args.deep_budget),
            str(args.rollout_budget),
            str(args.confirm_budget),
        ]
    elif args.attack_defender:
        mode = [
            "--pvp-attack-tactical-forks" if args.tactical else "--pvp-attack-forks",
            str(args.deep_budget),
            str(args.rollout_budget),
            args.attack_defender,
        ]
    else:
        mode = ["--pvp-branches", str(args.rollout_budget)]
    with temporary.open("wb") as stream:
        subprocess.run(
            [
                args.arena,
                "--reanalyze",
                args.pack,
                str(seed),
                str(args.root_budget),
                args.teacher,
                args.policy,
                *mode,
            ],
            input=records,
            stdout=stream,
            check=True,
        )
    temporary.replace(destination)


def stable_search_checks(position, counts, checks, *, scored_limits=False):
    side = position["side"]
    if side not in ("attack", "defence") or len(checks) > 2:
        raise ValueError("A search fork needs a side and at most two continuation checks")
    if not checks:
        return 0
    selected = position["selected"]
    if len(selected) != 2 or selected[0] == selected[1]:
        raise ValueError("Expected two different search choices for a fork")
    counts["disagreements"] += 1
    key = "defender_checks" if "defender_checks" in position else "continuation_checks"
    counts[key] += len(checks)
    if any([branch["action"] for branch in pair] != selected for pair in checks):
        raise ValueError("Different actions replayed in the continuation checks")
    limited = any(branch["termination"] != "terminal" for pair in checks for branch in pair)
    if limited:
        counts["unsettled"] += 1
        if not scored_limits or len(checks) != 2:
            return 0
        if [branch["stars"] for branch in checks[0]] != [branch["stars"] for branch in checks[1]]:
            return 0
    signs = []
    for pair in checks:
        a, b = [branch["honor"] for branch in pair]
        direction = (b > a) - (b < a)
        signs.append(direction if side == "attack" else -direction)
    if len(signs) != 2 or not signs[0] or signs[0] != signs[1]:
        return 0
    if limited:
        counts["stable_at_lab_score"] += 1
        return 0
    counts["stable_positions"] += 1
    counts["deep_preferred" if signs[0] > 0 else "shallow_preferred"] += 1
    counts[f"stable_{side}"] += 1
    counts["stable_terminal"] += 1
    return signs[0]


def pack_branches(settled):
    x = [branch["base"] for branch in settled]
    y = [branch["stars"] for branch in settled]
    if any(len(values) != BASE for values in x) or any(
        branch["honor"] != HONOR[stars] for branch, stars in zip(settled, y, strict=True)
    ):
        raise ValueError("Invalid terminal PvP branch")
    for _ in range(3 - len(y)):
        x.append([0.0] * BASE)
        y.append(-1)
    return x, y


def dataset(paths, expected, args, *, training):
    features, targets, sides = [], [], []
    anchors = []
    counts, layouts = Counter(), set()
    if args.confirm_budget:
        fmt = "warzone-pvp-depth-forks-v2"
    elif args.attack_defender:
        fmt = "warzone-pvp-attack-forks-v1"
    else:
        fmt = "warzone-pvp-branches-v1"
    for path in paths:
        with path.open() as stream:
            for line in stream:
                row = json.loads(line)
                if (
                    row["format"] != fmt
                    or row["objective"] != "pvp"
                    or row["simulations"] != args.root_budget
                    or row["rollout_simulations"] != args.rollout_budget
                    or (args.attack_defender and row["deep_simulations"] != args.deep_budget)
                    or (args.attack_defender and row.get("tactical", False) != args.tactical)
                    or (
                        args.confirm_budget
                        and (
                            row["deep_simulations"] != args.deep_budget
                            or row["confirm_simulations"] != args.confirm_budget
                        )
                    )
                ):
                    raise ValueError(f"Invalid PvP branch record in {path}")
                counts["battles"] += 1
                layouts.add(row["layout"])
                for position in row["positions"]:
                    counts["positions"] += 1
                    if args.confirm_budget:
                        if training:
                            anchors.append(position["anchor"])
                        checks = position["checks"]
                        direction = stable_search_checks(
                            position, counts, checks, scored_limits=args.scored_limits
                        )
                        if not direction or (training and direction < 0):
                            continue
                        groups = checks[-1:]
                    elif args.attack_defender:
                        if position["side"] != "attack":
                            raise ValueError("An attack fork needs an attacking turn")
                        checks = position["defender_checks"]
                        groups = checks if stable_search_checks(position, counts, checks) else []
                    else:
                        groups = [position["branches"]]
                    for branches in groups:
                        counts["branches"] += len(branches)
                        settled = [b for b in branches if b["termination"] == "terminal"]
                        counts["settled"] += len(settled)
                        for pair in combinations(settled, 2):
                            if pair[0]["stars"] != pair[1]["stars"]:
                                counts[f"differing_{position['side']}"] += 1
                            x, y = pack_branches(pair)
                            features.append(x)
                            targets.append(y)
                            sides.append(1 if position["side"] == "attack" else -1)
    if counts["battles"] != expected or not sum(
        counts[f"differing_{side}"] for side in ("attack", "defence")
    ):
        raise ValueError(f"Missing completed PvP branch comparisons in {paths[0].parent}")
    data = torch.tensor(features), torch.tensor(targets), torch.tensor(sides)
    if not torch.isfinite(data[0]).all():
        raise ValueError("Non-finite branch features")
    replay = torch.tensor(anchors) if anchors else None
    if replay is not None and (
        replay.shape != (len(anchors), BASE) or not torch.isfinite(replay).all()
    ):
        raise ValueError("Invalid source position features")
    return data, {"layouts": sorted(layouts), **counts}, replay


def defence_replay(paths):
    features = []
    for path in paths:
        with path.open() as stream:
            for line in stream:
                row = json.loads(line)
                if row["format"] != "warzone-pvp-branches-v1":
                    raise ValueError(f"Invalid defence replay source {path}")
                for position in row["positions"]:
                    if position["side"] == "defence":
                        features.extend(branch["base"] for branch in position["branches"])
    data = torch.tensor(features)
    if data.shape != (len(features), BASE) or not torch.isfinite(data).all():
        raise ValueError("Missing or invalid defence replay features")
    return data


def load_value(initial):
    model = Value(spatial=False)
    head = initial["pvp_head"]
    if head["spatial"]:
        raise ValueError("Use a compact parent PvP value")
    hidden = head["hidden"]
    with torch.no_grad():
        model.hidden.weight.copy_(torch.tensor([neuron["weights"] for neuron in hidden]))
        model.hidden.bias.copy_(torch.tensor([neuron["bias"] for neuron in hidden]))
        model.output.weight.copy_(torch.tensor([neuron["output"] for neuron in hidden]).T)
        model.output.bias.copy_(torch.tensor(head["output_bias"]))
    return model


def comparison(model, data):
    features, labels, side = data
    valid = labels >= 0
    payouts = torch.tensor(HONOR, dtype=features.dtype) / 100
    logits = model(features, None, None)
    expected = (logits.softmax(dim=-1) @ payouts) * side[:, None]
    actual = payouts[labels.clamp_min(0)] * side[:, None]
    upper = torch.ones((3, 3), dtype=torch.bool).triu(diagonal=1)
    differences = actual[:, :, None] - actual[:, None, :]
    differences = differences.masked_fill(~(valid[:, :, None] & valid[:, None, :] & upper), 0)
    predictions = expected[:, :, None] - expected[:, None, :]
    preferred = differences != 0
    absolute_loss = F.cross_entropy(logits[valid], labels[valid])
    return absolute_loss, actual, expected, valid, differences[preferred], predictions[preferred]


@torch.no_grad()
def metrics(model, data):
    error, actual, expected, valid, differences, predictions = comparison(model, data)
    index = expected.masked_fill(~valid, -torch.inf).argmax(dim=1, keepdim=True)
    best = actual.masked_fill(~valid, -torch.inf).amax(dim=1)
    contested = best > actual.masked_fill(~valid, torch.inf).amin(dim=1)
    regret = (best - actual.gather(1, index).squeeze(1))[contested]
    return {
        "cross_entropy": error.item(),
        "pairs": differences.numel(),
        "pair_accuracy": (differences * predictions > 0).float().mean().item(),
        "mean_honor_regret": 100 * regret.mean().item(),
    }


def fit(args, parent, train, validation, name, pair_weight, replay=None):
    model = load_value(parent)
    if replay is not None:
        with torch.no_grad():
            anchor = model(replay, None, None).softmax(dim=-1)
    optimizer = torch.optim.AdamW(model.parameters(), lr=args.learning_rate)
    order = torch.Generator().manual_seed(args.seed)
    scores = []
    for epoch in range(1, args.epochs + 1):
        batches = torch.randperm(len(train[0]), generator=order).split(
            64 if replay is not None else 256
        )
        for indices in batches:
            optimizer.zero_grad(set_to_none=True)
            loss, _, _, _, differences, predictions = comparison(
                model, tuple(t[indices] for t in train)
            )
            if pair_weight and differences.numel():
                penalty = F.softplus(-4 * predictions * differences.sign())
                loss = loss + pair_weight * (differences.abs() * penalty).mean()
            if replay is not None:
                rows = torch.randint(len(replay), (len(indices),), generator=order)
                log_probs = model(replay[rows], None, None).log_softmax(dim=-1)
                loss = loss + F.kl_div(log_probs, anchor[rows], reduction="batchmean")
            loss.backward()
            optimizer.step()
        scores.append(metrics(model, validation))
        print(f"{name} epoch {epoch}: {scores[-1]}", flush=True)
    path = args.out / f"{name}.json"
    write_json(path, checkpoint(parent, model, args.train_battles))
    return {"pair_weight": pair_weight, "validation": scores, "sha256": digest(path)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("arena", "snapshot", "validation", "teacher", "policy", "initial", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--train-battles", type=int, default=2000)
    parser.add_argument("--validation-battles", type=int, default=400)
    parser.add_argument("--root-budget", type=int, default=96)
    parser.add_argument("--rollout-budget", type=int, default=128)
    parser.add_argument("--deep-budget", type=int, default=256)
    parser.add_argument("--confirm-budget", type=int)
    parser.add_argument(
        "--scored-limits", action="store_true", help="Report stable cutoff scores for diagnostics"
    )
    parser.add_argument("--attack-defender", type=Path)
    parser.add_argument("--defence-replay", type=Path)
    parser.add_argument("--tactical", action="store_true")
    parser.add_argument("--jobs", type=int, default=6)
    parser.add_argument("--epochs", type=int, default=6)
    parser.add_argument("--seed", type=int, default=41201603)
    parser.add_argument("--learning-rate", type=float, default=0.0004)
    args = parser.parse_args()
    if min(args.root_budget, args.rollout_budget, args.jobs, args.epochs) <= 0:
        parser.error("Use positive simulation budgets, job and epoch counts.")
    if not 0 < args.learning_rate < 1:
        parser.error("Use a learning rate in (0, 1).")
    if bool(args.attack_defender) != bool(args.defence_replay):
        parser.error("Attack forks require an alternate defender and defence replay labels.")
    if (
        args.attack_defender or args.confirm_budget is not None
    ) and args.deep_budget <= args.root_budget:
        parser.error("The deep search budget must exceed the root budget.")
    if args.confirm_budget is not None and (
        args.attack_defender or args.confirm_budget <= args.rollout_budget
    ):
        parser.error("Depth forks require a higher confirmation budget and no alternate defender.")
    if args.scored_limits and not args.confirm_budget:
        parser.error("Cutoff score diagnostics require checked depth forks.")
    if args.tactical and not args.attack_defender:
        parser.error("Tactical choices require the alternate defender.")

    parent = json.loads(args.initial.read_text())
    teacher = json.loads(args.teacher.read_text())
    if parent["unit_encoder"] != teacher["unit_encoder"]:
        raise ValueError("The training value and rollout teacher must share the base encoder")
    labels = args.out / "labels"
    labels.mkdir(parents=True, exist_ok=True)
    inputs = [args.arena, args.pack / "scene.json", args.teacher, args.policy, args.initial]
    replay_files = []
    if args.attack_defender:
        if digest(args.attack_defender) == digest(args.teacher):
            raise ValueError("The continuation checks need distinct defenders")
        replay_files = sorted(args.defence_replay.glob("train-*.jsonl"))
        inputs.extend([args.attack_defender, *replay_files])
    tasks, datasets, seeds = [], [], []
    for name, snapshot, count in (
        ("train", args.snapshot, args.train_battles),
        ("validation", args.validation, args.validation_battles),
    ):
        seed, parts = sources(snapshot, count)
        seeds.append(seed)
        inputs.extend([snapshot, snapshot.parent.parent / "run.json", *(p for p, _ in parts)])
        targets = []
        for source, games in parts:
            destination = labels / f"{name}-{source.parent.name}.jsonl"
            tasks.append((args, seed, source, games, destination))
            targets.append(destination)
        datasets.append((targets, count))
    if args.confirm_budget and seeds[0] == seeds[1]:
        parser.error("Use independent generation seeds for depth-fork training and validation.")
    spec = {
        **{
            key: str(value) if isinstance(value, Path) else value
            for key, value in vars(args).items()
        },
        "sha256": {str(path): digest(path) for path in [*inputs, Path(__file__)]},
        "torch_version": torch.__version__,
    }
    manifest = args.out / "inputs.json"
    if manifest.exists() and json.loads(manifest.read_text()) != spec:
        raise ValueError("Training inputs changed. Choose a new output directory.")
    write_json(manifest, spec)
    with ThreadPoolExecutor(args.jobs) as executor:
        running = {executor.submit(label, *task): task for task in tasks}
        for future in as_completed(running):
            future.result()
            _, _, _, games, destination = running[future]
            print(f"{destination.stem}: {games} games", flush=True)

    torch.set_num_threads(min(4, len(os.sched_getaffinity(0))))
    (train, train_info, source_replay), (validation, validation_info, _) = [
        dataset(paths, games, args, training=index == 0)
        for index, (paths, games) in enumerate(datasets)
    ]
    if not args.confirm_budget and not set(train_info["layouts"]).isdisjoint(
        validation_info["layouts"]
    ):
        raise ValueError("Use different map families for validation")
    summary = {
        "train": train_info,
        "validation": validation_info,
        "initial": metrics(load_value(parent), validation),
    }
    print(json.dumps(summary, ensure_ascii=False), flush=True)
    if args.confirm_budget:
        summary["source_replay_positions"] = len(source_replay)
        summary["paired"] = fit(
            args, parent, train, validation, "paired", 0.5, replay=source_replay
        )
    elif args.attack_defender:
        replay = defence_replay(replay_files)
        summary["defence_replay_positions"] = len(replay)
        summary["attack"] = fit(args, parent, train, validation, "attack", 0.5, replay=replay)
    else:
        for name, pair_weight in (("absolute", 0.0), ("paired", 0.5)):
            summary[name] = fit(args, parent, train, validation, name, pair_weight)
    write_json(args.out / "result.json", summary)


if __name__ == "__main__":
    main()
