#!/usr/bin/env python3
"""Teach a search policy to distinguish sibling moves with different solved outcomes."""

import argparse
import copy
import json
import random
import struct
import subprocess
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from pathlib import Path

import numpy as np
import torch
from run_self_play import digest
from train_finish_time import read_graph
from train_self_play_policy import batches, policy_checkpoint, policy_loss, write_json
from train_spatial_policy import SPATIAL_WIDTH, collect, snapshot_source

TRAIN_MAPS = tuple(range(31001, 31007))
TEST_MAPS = tuple(range(82001, 82007))


def arena_rows(args, command, rows):
    output = subprocess.check_output(
        command, input="".join(json.dumps(row) + "\n" for row in rows), text=True
    )
    results = [json.loads(row) for row in output.splitlines()]
    if len(results) != len(rows) or any("error" in row for row in results):
        raise ValueError(f"Incomplete arena export: {[r for r in results if 'error' in r][:3]}")
    return results


def graph_bytes(graph):
    def pack(numbers):
        return struct.pack(f"<{len(numbers)}i", *numbers)

    pieces = [pack([len(graph["cells"])])]
    for (x, y), distance in zip(graph["cells"], graph["hq_distance"], strict=True):
        pieces.append(pack([x, y, distance]))
    for team in graph["teams"]:
        for adjacent, exceptions in team:
            pieces.append(pack([len(adjacent), *adjacent, len(exceptions)]))
            for blocker, options in exceptions:
                pieces.append(pack([blocker, len(options), *options]))
    return b"".join(pieces)


def solved_raid(seed, *, args, template, solver, exam=False):
    directory = args.out / "tables" / str(seed)
    directory.mkdir(parents=True, exist_ok=True)
    source = args.tablebase / str(seed)
    command = [args.arena, "--self-play-position", args.pack, args.value, args.policy]
    root = template(seed)
    graph = directory / "board0.bin"
    if (source / graph.name).exists():
        graph.write_bytes((source / graph.name).read_bytes())
    else:
        (board,) = arena_rows(args, command, [dict(root, blockade_graph=True)])
        graph.write_bytes(graph_bytes(board))
    hashes = {graph.name: digest(graph)}
    cells, movement = read_graph(graph, all_teams=True)
    n = len(cells)
    ranks = {}
    for side in ("raid", "defwin"):
        subprocess.run(
            [solver, side, "0", "0"],
            cwd=directory,
            input=graph.read_bytes(),
            check=True,
            capture_output=True,
        )
        for turn in ("a", "d"):
            file = directory / f"{side}00.{turn}"
            ranks[side, turn] = np.memmap(file, dtype="u1", mode="r").reshape(3, 10, 2, n, n)
            hashes[file.name] = digest(file)
            if exam and ranks[side, turn].max() >= 79:
                raise ValueError(f"Proof on map {seed} can exceed the battle's turn limit")

    def verdict(gh, hh, ah, g, a, attack):
        if min(gh, hh) < 0:
            return 1, 0
        if ah < 0:
            return -1, 0
        turn, first, second = ("a", a, g) if attack else ("d", g, a)
        won = int(ranks["raid", turn][gh, hh, ah, first, second])
        lost = int(ranks["defwin", turn][gh, hh, ah, first, second])
        if won and lost:
            raise ValueError("Conflicting outcomes in the two reachability tables")
        return int(won > 0) - int(lost > 0), max(won, lost)

    def outcome(gh, hh, ah, g, a, attack):
        return verdict(gh, hh, ah, g, a, attack)[0]

    def children(g, a, gh, hh, ah, attack):
        if attack:
            adjacent, exceptions = movement[1][a]
            result = [outcome(gh, hh, ah, g, dest, False) for dest in exceptions.get(g, adjacent)]
            if cells[a, 2] <= 4:
                result.append(outcome(gh, hh - 1, ah, g, a, False))
            if np.abs(cells[g, :2] - cells[a, :2]).max() <= 4:
                result.append(outcome(gh - 1, hh, ah, g, a, False))
        else:
            adjacent, exceptions = movement[0][g]
            result = [-outcome(gh, hh, ah, dest, a, True) for dest in exceptions.get(a, adjacent)]
            if np.abs(cells[g, :2] - cells[a, :2]).max() <= 3:
                result.append(-outcome(gh, hh, ah - 1, g, a, True))
        return result

    rng = random.Random(args.seed + seed)
    keys = {}
    for attack in (True, False):
        selected = 0
        for _ in range(args.positions_per_side * 100):
            g, a = rng.sample(range(n), 2)
            gh, hh, ah = rng.randrange(3), rng.randrange(10), rng.randrange(2)
            if rng.random() < 0.30:
                gh, hh, ah = 2, 9, 1
            key = (g, a, gh, hh, ah, attack)
            if key in keys:
                continue
            if exam:
                gap = np.abs(cells[g, :2] - cells[a, :2]).max()
                finishes = (
                    (gh == 0 and gap <= 4 or hh == 0 and cells[a, 2] <= 4)
                    if attack
                    else ah == 0 and gap <= 3
                )
                if finishes:
                    continue
            branches = children(*key)
            if max(branches) == min(branches):
                continue
            verified = outcome(gh, hh, ah, g, a, attack) * (1 if attack else -1)
            if max(branches) != verified:
                raise ValueError(f"Inconsistent minimax value on map {seed}")
            keys[key] = Counter(branches)
            selected += 1
            if selected == args.positions_per_side:
                break
        if selected != args.positions_per_side:
            raise ValueError(f"Insufficient contrasting branches on map {seed}")

    def request(key):
        g, a, gh, hh, ah, attack = key
        query = copy.deepcopy(root)
        query["turn"] = query["position"]["energy"] = 0 if attack else 1
        hq, guard, raider = query["position"]["units"]
        hq["hp"] = 4 * (hh + 1)
        guard.update(x=int(cells[g, 0]), y=int(cells[g, 1]), hp=(2, 6, 10)[gh])
        raider.update(x=int(cells[a, 0]), y=int(cells[a, 1]), hp=(4, 9)[ah])
        query.update(
            review_side="attack" if attack else "defence",
            review_line=[],
        )
        if not exam:
            query.update(
                policy_inputs=True, root_actions=True, line_simulations=args.teacher_budget
            )
        return query

    indices = {tuple(p[:2]): i for i, p in enumerate(cells)}

    def labels(key, actions):
        g, a, gh, hh, ah, attack = key
        values = []
        for action in actions:
            ng, na, nh, ng_hp, na_hp = g, a, hh, gh, ah
            if action != "hold":
                if "move" in action:
                    cell = indices[tuple(action["move"]["cell"])]
                    if attack:
                        na = cell
                    else:
                        ng = cell
                else:
                    target = action["shot"]["target"]
                    nh -= target == 0
                    ng_hp -= target == 1
                    na_hp -= target == 2
            value, turns = verdict(ng_hp, nh, na_hp, ng, na, not attack)
            values.append((value * (1 if attack else -1), turns))
        return values

    result, audit, group = [], [], list(keys)
    for offset in range(0, len(group), 48):
        part = group[offset : offset + 48]
        requests = [request(key) for key in part]
        rows = arena_rows(args, command, requests)
        for key, query, row in zip(part, requests, rows, strict=True):
            actions = row["legal_actions"]
            targets, turns = zip(*labels(key, actions), strict=True)
            if Counter(targets) != keys[key]:
                raise ValueError(f"Native raid and exact graph disagree on map {seed}, {key}")
            if exam:
                audit.append(
                    {"query": query, "actions": actions, "outcomes": targets, "turns": turns}
                )
                continue
            edges = row["root_actions"]
            if actions != [edge["action"] for edge in edges]:
                raise ValueError("Search action order differs from feature order")
            result.append(
                (row["policy_inputs"], targets, [e["visits"] for e in edges], row["side"])
            )
            if seed in TEST_MAPS:
                query.update(policy_inputs=False)
                audit.append({"query": query, "actions": actions, "outcomes": targets})
    if exam:
        print("solved-raid-exam", seed, len(audit), flush=True)
        return audit, hashes
    if audit:
        (directory / "audit.jsonl").write_text("".join(json.dumps(item) + "\n" for item in audit))
    print("solved-raid", seed, len(result), flush=True)
    return result, hashes


def solved_duels(path, args, pool):
    boards = [json.loads(row) for row in path.read_text().splitlines()]
    command = [
        args.arena,
        "--puzzle-data",
        args.pack,
        args.policy,
        args.value,
        str(args.teacher_budget),
        "endgame-policy",
    ]
    groups = [boards[i : i + 8] for i in range(0, len(boards), 8)]
    positions = []
    for rows in pool.map(partial(arena_rows, args, command), groups):
        for row in rows:
            for item in row["positions"]:
                outcomes, choice = item["outcomes"], item["selected"]
                if choice is None or min(outcomes) == max(outcomes):
                    raise ValueError("Incomplete duel alternatives")
                visits = [int(i == choice) for i in range(len(outcomes))]
                positions.append((item["inputs"], outcomes, visits, item["side"]))
    return positions


def dataset(positions):
    features, outcomes, visits, sides = zip(*positions, strict=True)
    lengths = np.array([len(row) for row in outcomes])
    x = np.concatenate(features, dtype=np.float32)
    y = np.concatenate(outcomes, dtype=np.int8)
    visit_targets = np.concatenate([np.asarray(row, dtype=np.float32) / sum(row) for row in visits])
    if x.shape != (len(y), SPATIAL_WIDTH) or not np.isfinite(x).all():
        raise ValueError("Unexpected policy inputs")
    return x, y, visit_targets, lengths, sides


def load_network(parent):
    count = len(parent["hidden"])
    model = torch.nn.Sequential(
        torch.nn.Linear(SPATIAL_WIDTH, count),
        torch.nn.ReLU(),
        torch.nn.Linear(count, 1, bias=False),
    )
    with torch.no_grad():
        model[0].weight.copy_(torch.tensor([n["weights"] for n in parent["hidden"]]))
        model[0].bias.copy_(torch.tensor([n["bias"] for n in parent["hidden"]]))
        model[2].weight[0].copy_(torch.tensor([n["output"] for n in parent["hidden"]]))
    return model


def ranking_pairs(y, visits, lengths, rng):
    groups, offset = [], 0
    for length in lengths:
        outcomes, teacher = y[offset : offset + length], visits[offset : offset + length]
        tiers = [np.flatnonzero(outcomes == value) for value in np.unique(outcomes)]
        low = np.concatenate(tiers[:-1])
        top = tiers[-1]
        hard = low[np.argmax(teacher[low])]
        good = top[np.argmax(teacher[top])]
        groups.append(
            [
                np.column_stack((np.full(4, good), np.r_[hard, rng.choice(low, 3)])),
                np.column_stack((rng.choice(top, 4), rng.choice(low, 4))),
            ]
        )
        offset += length
    return np.array(groups).reshape(-1, 8, 2)


@torch.no_grad()
def assess(model, data):
    x, outcomes, visits, lengths, sides = data
    scores = torch.cat([model(torch.from_numpy(rows)).flatten() for rows in np.array_split(x, 32)])
    report, offset = Counter(), 0
    for size, side in zip(lengths, sides, strict=True):
        labels = outcomes[offset : offset + size]
        logits = scores[offset : offset + size]
        optimal = labels == labels.max()
        report[f"{side}_positions"] += 1
        report[f"{side}_top1"] += int(optimal[logits.argmax()])
        report[f"{side}_top4"] += int(optimal[logits.topk(min(4, size)).indices.numpy()].any())
        report[f"{side}_teacher"] += int(optimal[visits[offset : offset + size].argmax()])
        report[f"{side}_optimal_mass"] += float(logits.softmax(0)[optimal].sum())
        offset += size
    return dict(report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--tablebase", type=Path, required=True)
    parser.add_argument(
        "--duels", type=Path, required=True, help="Directory with train/test-boards.jsonl"
    )
    parser.add_argument("--arena", type=Path, required=True)
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--value", type=Path, required=True)
    parser.add_argument("--snapshot", action="append", nargs=2, required=True)
    parser.add_argument("--positions-per-side", type=int, default=320)
    parser.add_argument("--teacher-budget", type=int, default=64)
    parser.add_argument("--jobs", type=int, default=6)
    parser.add_argument("--epochs", type=int, default=6)
    parser.add_argument("--seed", type=int, default=30112731)
    args = parser.parse_args()
    if min(args.positions_per_side, args.teacher_budget, args.jobs, args.epochs) <= 0:
        parser.error("Use positive counts")
    args.out.mkdir(parents=True, exist_ok=True)
    sys.path.insert(0, str(args.tablebase.resolve()))
    from labels import training_board

    solver = (args.out / "solve").resolve()
    subprocess.run(
        ["g++", "-O3", "-std=c++20", args.tablebase / "full.cpp", "-o", solver], check=True
    )
    with ThreadPoolExecutor(args.jobs) as pool:
        solved = list(
            pool.map(
                partial(solved_raid, args=args, template=training_board, solver=solver),
                TRAIN_MAPS + TEST_MAPS,
            )
        )
        duel_train = solved_duels(args.duels / "train-boards.jsonl", args, pool)
        duel_test = solved_duels(args.duels / "test-boards.jsonl", args, pool)
    raid_train = [item for positions, _ in solved[: len(TRAIN_MAPS)] for item in positions]
    raid_test = [item for positions, _ in solved[len(TRAIN_MAPS) :] for item in positions]
    train = dataset(raid_train + duel_train)
    test = {"raid": dataset(raid_test), "duel": dataset(duel_test)}
    print("solved positions", len(train[3]), {k: len(v[3]) for k, v in test.items()}, flush=True)

    pack_hash = digest(args.pack / "scene.json")
    sources = [snapshot_source(Path(p), int(n), pack_hash) for p, n in args.snapshot]
    anchor, source_report = collect(sources, args, "anchor")
    parent = json.loads(args.policy.read_text())
    torch.set_num_threads(2)
    report = {
        "seed": args.seed,
        "epochs": args.epochs,
        "positions_per_side": args.positions_per_side,
        "teacher_budget": args.teacher_budget,
        "train_maps": TRAIN_MAPS,
        "test_maps": TEST_MAPS,
        "raid_train_positions": len(raid_train),
        "duel_train_positions": len(duel_train),
        "anchor": source_report,
        "table_sha256": {
            str(s): hashes for s, (_, hashes) in zip(TRAIN_MAPS + TEST_MAPS, solved, strict=True)
        },
        "sha256": {
            str(path): digest(path)
            for path in (
                args.arena,
                args.pack / "scene.json",
                args.policy,
                args.value,
                Path(__file__),
                args.tablebase / "labels.py",
                args.tablebase / "full.cpp",
                args.duels / "train-boards.jsonl",
                args.duels / "test-boards.jsonl",
                *[Path(p) for p, _ in args.snapshot],
            )
        },
        "models": {
            "parent": {name: assess(load_network(parent), data) for name, data in test.items()}
        },
    }
    x, outcomes, teacher, lengths, _ = train
    for label in ("teacher", "exact"):
        rng = np.random.default_rng(args.seed)
        model = load_network(parent)
        optimizer = torch.optim.Adam(model.parameters(), lr=0.00020)
        for epoch in range(args.epochs):
            pairs = ranking_pairs(outcomes, teacher, lengths, rng)
            # The same labels and minibatch order are used in both fits.
            # Only the exact arm adds the relative outcome ranking term.
            order = rng.permutation(len(lengths))
            anchor_batches = iter(
                anchor.batches(rng.permutation(len(anchor.lengths)), SPATIAL_WIDTH, 0.6)
            )
            start = 0
            for features, target, owner, sizes in batches((x, teacher, lengths), order):
                loss = 0.35 * policy_loss(model, features, target, owner, len(sizes))
                if label == "exact":
                    logits = model(features).flatten()
                    groups = order[start : start + len(sizes)]
                    offsets = np.concatenate(([0], sizes.cumsum()[:-1]))
                    chosen = torch.from_numpy(pairs[groups] + offsets[:, None, None])
                    loss += torch.nn.functional.softplus(
                        logits[chosen[:, :, 1]] - logits[chosen[:, :, 0]]
                    ).mean()
                step = next(anchor_batches, None)
                if step is not None:
                    features, target, owner, sizes = step
                    loss += policy_loss(model, features, target, owner, len(sizes))
                optimizer.zero_grad()
                loss.backward()
                optimizer.step()
                start += len(sizes)
            print(label, f"epoch {epoch + 1}/{args.epochs}", flush=True)
        report["models"][label] = {name: assess(model, data) for name, data in test.items()}
        write_json(
            args.out / f"{label}.json",
            policy_checkpoint(model, sum(len(x) for _, x in sources), SPATIAL_WIDTH, 8),
        )
        print(label, report["models"][label], flush=True)
    write_json(args.out / "report.json", report)


if __name__ == "__main__":
    main()
