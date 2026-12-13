#!/usr/bin/env python3
"""Generate legal tactical variations, train a policy, and check unseen boards."""

import argparse
import hashlib
import json
import os
import random
import subprocess
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from copy import deepcopy
from itertools import chain, islice
from pathlib import Path
from statistics import median

from run_self_play import digest
from train_self_play_generations import completed_stage, paired_interval
from train_self_play_policy import (
    ENTITY_WIDTH,
    WIDTH,
    action_features,
    batches,
    policy_checkpoint,
    policy_loss,
    write_json,
)

ROOT = Path(__file__).resolve().parents[2]
CATALOG = ROOT / "training/tactical-puzzles.json"
BLIND = {
    "hq-flank-guard-north",
    "hq-flank-guard-south",
    "mirror-guard-south",
    "perimeter-gap",
    "save-long-range",
    "retaliate-or-shelter",
    "hq-no-oscillation",
    "same-board-garrison",
    "same-board-headquarters",
}
HELD_OUT = BLIND | {
    "ranged-safe-fork",
    "ranged-safe-fork-long",
    "weakness-squad-counter",
    "hq-two-shots",
    "hq-cover-flank",
    "setup-hammer-healthy",
    "split-volley",
    "diagonal-full-hp",
    "building-hammer-open",
}
VERSIONS = {"v2": WIDTH, "v3": ENTITY_WIDTH, "v6": ENTITY_WIDTH + 18, "v7": ENTITY_WIDTH + 26}


def battle_key(puzzle, types):
    """Deduplicate equivalent physical boards independently of task labels."""
    w, h = puzzle["size"]
    result = []
    for fx, fy in ((False, False), (True, False), (False, True), (True, True)):

        def project(unit, x, y, fx=fx, fy=fy):
            width, height = (types[unit][k] for k in ("width", "height"))
            return (w - x - width % 2 if fx else x, h - y - height % 2 if fy else y)

        def profile(unit, slot):
            d = types[unit] | puzzle.get("stats", {}).get(slot, {})
            if d["group"] != "units":
                return ("structure", (unit,))
            return (
                "troop",
                tuple(
                    d[field]
                    for field in ("health", "attack", "distance", "speed", "ability", "heavy")
                ),
            )

        units = [
            sorted(
                (profile(unit, f"{side[0]}{i}"), *project(unit, x, y), hp)
                for i, (unit, x, y, hp) in enumerate(puzzle[side])
            )
            for side in ("attack", "defence")
        ]
        rocks = sorted(project(8000, x, y) for x, y in puzzle.get("rocks", []))
        result.append(
            json.dumps(
                [
                    puzzle["origin"],
                    [w, h],
                    units,
                    rocks,
                    puzzle["side"],
                    puzzle.get("objective")
                    or ("raid" if any(u[0] == 1000 for u in puzzle["defence"]) else "elimination"),
                ],
                sort_keys=True,
            )
        )
    return min(result)


def alter(row, rng, types):
    row = deepcopy(row)
    row["origin"] = row.get("origin", [47, 45])
    goal = row["goal"]
    pair = (
        (goal.get("building_pressure") or goal.get("building_opposition") or goal.get("opposition"))
        if isinstance(goal, dict)
        else None
    )
    if pair or row.get("attack_moves"):
        # Preserve initial firing distances, coordinated approach and equal
        # duel profiles. Translate all pieces together across the authored map.
        shift = [rng.randint(-2, 2), rng.randint(-2, 2)]
        for side in ("attack", "defence"):
            for unit in row[side]:
                unit[1] += shift[0]
                unit[2] += shift[1]
        for rock in row.get("rocks", []):
            rock[0] += shift[0]
            rock[1] += shift[1]
        if pair:
            guard, raider = pair[:2]
            profile = types[row["defence"][int(guard[1:])][0]] | row.get("stats", {}).get(guard, {})
            health = max(2, profile["health"] + rng.choice([-1, 0, 1]))
            damage = max(1, profile["attack"] + rng.choice([0, 0, 1]))
            for slot in (guard, raider):
                row.setdefault("stats", {}).setdefault(slot, {}).update(
                    health=health, attack=damage
                )
                row["attack" if slot[0] == "a" else "defence"][int(slot[1:])][3] = health
        return row
    movable = [
        (unit, row.get("stats", {}).get(f"{side[0]}{i}", {}))
        for side in ("attack", "defence")
        for i, unit in enumerate(row[side])
        if types[unit[0]]["group"] == "units"
    ]
    if not movable:
        return row
    for unit, overrides in rng.sample(movable, rng.randint(1, min(3, len(movable)))):
        unit_type, x, y, hp = unit
        old = types[unit_type] | overrides
        if rng.random() < 0.30:
            # Substitutes may differ in damage, speed, bulk and resistance.
            # Leave a direct-fire vs charge role intact within a template.
            options = [
                (tid, d)
                for tid, d in types.items()
                if d["group"] == "units"
                and d["width"] == d["height"] == 1
                and (old["ability"] == 10) == (d["ability"] == 10)
                and abs(old["distance"] - d["distance"]) <= 2
                and abs(old["speed"] - d["speed"]) <= 2
                and d["attack"] > 0
                and d["speed"] > 0
                and d["health"] > 0
            ]
            unit_type, spec = rng.choice(options) if options else (unit_type, old)
            hp = max(1, round(hp / old["health"] * overrides.get("health", spec["health"])))
        unit[:] = [
            unit_type,
            x + rng.choice([-1, 0, 0, 0, 1]),
            y + rng.choice([-1, 0, 0, 1]),
            min(
                overrides.get("health", types[unit_type]["health"]),
                max(1, hp + rng.choice([-1, 0, 0, 1])),
            ),
        ]
    return row


def legal_placement(row, types):
    width, height = row["size"]
    cells = set()
    for unit, x, y, _ in [
        *row["attack"],
        *row["defence"],
        *[[8000, x, y, 0] for x, y in row.get("rocks", [])],
    ]:
        w, h = (types[unit][k] for k in ("width", "height"))
        if not (0 <= x - w // 2 <= width - w and 0 <= y - h // 2 <= height - h):
            return False
        area = {
            (px, py)
            for px in range(x - w // 2, x - w // 2 + w)
            for py in range(y - h // 2, y - h // 2 + h)
        }
        if area & cells:
            return False
        cells.update(area)
    return True


def variations(catalog, types, seed, per_case):
    seen = {battle_key({**row, "origin": row.get("origin", [47, 45])}, types) for row in catalog}
    for row in catalog:
        if row["plies"] is None:
            continue
        key = hashlib.sha256(f"{seed}/{row['id']}".encode()).digest()
        rng = random.Random(int.from_bytes(key, "big"))
        i = 0
        for _ in range(per_case * 40):
            variant = alter(row, rng, types)
            if not legal_placement(variant, types):
                continue
            key = battle_key(variant, types)
            if key in seen:
                continue
            seen.add(key)
            i += 1
            variant["id"] = f"{row['id']}/{i:04}"
            if row["id"] in BLIND:
                split = "blind"
            else:
                split = "test" if row["id"] in HELD_OUT or i % 8 == 0 else "train"
            yield split, variant
            if i == per_case:
                break


def native_rows(args):
    shell, positions = args
    encoded = "".join(json.dumps(p, ensure_ascii=False) + "\n" for p in positions)
    out = subprocess.run(shell, input=encoded, text=True, check=True, capture_output=True).stdout
    rows = [json.loads(line) for line in out.splitlines()]
    if [r["id"] for r in rows] != [p["id"] for p in positions]:
        raise ValueError("Native output did not match the requested puzzle order")
    return rows


def assess(arena, pack, policy, value, budget, version, positions, jobs, *, project=False):
    shell = [
        arena,
        "--puzzle-data",
        pack,
        policy,
        value,
        str(budget),
        version
        if version in {"prediction", "pair-followups"}
        else f"{('project:' if project else '')}warzone-self-play-policy-{version}",
    ]
    groups = [positions[i : i + 8] for i in range(0, len(positions), 8)]
    with ProcessPoolExecutor(max_workers=jobs) as pool:
        for rows in pool.map(native_rows, [(shell, group) for group in groups]):
            yield from rows


def pair_followups(args, catalog, selected, types):
    prefix = "crossfire-pair-form"
    original = {"origin": [47, 45], **next(row for row in catalog if row["id"] == prefix)}
    roots = [
        (part, row)
        for part, row in selected
        if row["id"].startswith(f"{prefix}/") and "/reply-" not in row["id"]
    ]
    sources = {row["id"]: (part, row) for part, row in [("original", original), *roots]}
    seen = {
        battle_key({"origin": [47, 45], **row}, types)
        for row in [*catalog, *(row for _, row in selected)]
    }
    pools = defaultdict(list)
    for row in assess(
        args.arena,
        args.pack,
        args.policy,
        args.value,
        0,
        "pair-followups",
        [original, *(row for _, row in roots)],
        args.jobs,
    ):
        if "error" in row:
            raise ValueError(row)
        part, source = sources[row["id"]]
        pools[part].extend({**source, **followup} for followup in row["followups"])
    # Reserve all exact continuations of the original exercise and the distinct
    # evaluation roots before sampling from training roots.
    seen.update(battle_key(row, types) for row in pools["original"])
    candidates = []
    rng = random.Random(args.seed)
    for part in ("blind", "test", "train"):
        pool = pools[part]
        rng.shuffle(pool)
        kept = 0
        limit = args.pair_followups if part == "train" else min(args.pair_followups, 96)
        for row in pool:
            key = battle_key(row, types)
            if key in seen:
                continue
            seen.add(key)
            if kept < limit:
                candidates.append((part, row))
                kept += 1
            if part == "train" and kept == limit:
                break
    return candidates


def label(args):
    output = args.out
    catalog_path = (
        args.reuse_labels / "catalogue.json" if args.reuse_labels else (args.catalogue or CATALOG)
    )
    if args.reuse_labels and not catalog_path.is_file():
        catalog_path = CATALOG
    label_inputs = {
        str(path): digest(path)
        for path in (
            catalog_path,
            args.arena,
            args.pack / "scene.json",
            args.policy,
            args.value,
            Path(__file__),
        )
    }
    catalog = json.loads(catalog_path.read_text())
    definitions = subprocess.check_output([args.arena, "--puzzle-definitions", args.pack])
    types = {int(k): v for k, v in json.loads(definitions).items()}
    # The lab and live units both use the prepared PvP stats. IDs are used
    # to instantiate troops and do not enter the training feature vector.
    replay = {}
    if args.reuse_labels:
        for part in ("train", "test", "blind"):
            labels = read_labels(args.reuse_labels / f"{part}.jsonl.zst")
            replay.update((row["id"], (part, row)) for row in labels)
        selected = [
            (record["split"], record["puzzle"])
            for line in (args.reuse_labels / "positions.jsonl").read_text().splitlines()
            if (record := json.loads(line))["puzzle"]["id"] in replay
        ]
        if len(selected) != len(replay):
            raise ValueError("Labelled positions missing in the frozen catalogue")
    else:
        selected = list(variations(catalog, types, args.seed, args.variants))
    followups = pair_followups(args, catalog, selected, types) if args.pair_followups else []
    split = {p["id"]: name for name, p in chain(selected, followups)}
    count = Counter()
    continuation_count = Counter()
    playable = {"train": [], "test": [], "blind": []}
    rows = assess(
        args.arena,
        args.pack,
        args.policy,
        args.value,
        0,
        args.version,
        [p for _, p in selected],
        args.jobs,
        project=bool(replay),
    )
    if followups:
        rows = chain(
            rows,
            assess(
                args.arena,
                args.pack,
                args.policy,
                args.value,
                0,
                args.version,
                [p for _, p in followups],
                args.jobs,
            ),
        )
    for i, row in enumerate(rows, 1):
        if row["id"] in replay:
            _, frozen = replay[row["id"]]
            if any(row.get(field) != frozen[field] for field in ("actions", "units", "legal")):
                raise ValueError(f"Native opening differs from frozen labels for {row['id']}")
            for field in ("correct", "solution_line", "continuation", "status"):
                row[field] = frozen[field]
        if "error" in row:
            count["invalid"] += 1
        elif (
            row["id"] not in replay
            and "/reply-" in row["id"]
            and not (
                row["correct"]
                and all("move" in action for action in row["correct"])
                and any("shot" in action for action in row["actions"])
            )
        ):
            count["other_followups"] += 1
        elif 0 < len(row["correct"]) < row["legal"]:
            part = split[row["id"]]
            count[part] += 1
            playable[part].append(row)
            if "/reply-" in row["id"]:
                continuation_count[part] += 1
        elif row["correct"]:
            count["all_actions"] += 1
        else:
            count["no_solution"] += 1
        if i % 128 == 0:
            print(f"Labelled {i}/{len(selected) + len(followups)} {dict(count)}", flush=True)
    if not all(playable.values()):
        raise ValueError("Every labelled split must contain discriminative positions.")
    output.mkdir(parents=True, exist_ok=True)
    for name, rows in playable.items():
        with (output / f"{name}.jsonl.zst").open("xb") as file:
            subprocess.run(
                ["zstd", "-q1c"],
                input=b"".join(
                    (json.dumps(row, ensure_ascii=False) + "\n").encode() for row in rows
                ),
                stdout=file,
                check=True,
            )
    with (output / "positions.jsonl").open("x") as stream:
        for name, variant in chain(selected, followups):
            print(json.dumps({"split": name, "puzzle": variant}, ensure_ascii=False), file=stream)
    write_json(output / "catalogue.json", catalog)
    write_json(
        output / "labels.json",
        {
            "seed": args.seed,
            "variants_per_case": args.variants,
            "pair_followup_limit": args.pair_followups,
            "pair_followups": dict(continuation_count),
            "input_format": args.version,
            "reused_labels": digest(args.reuse_labels / "labels.json")
            if args.reuse_labels
            else None,
            "held_out": sorted(HELD_OUT - BLIND),
            "blind": sorted(BLIND),
            "counts": dict(count),
            "families": {
                name: dict(Counter(r["family"] for r in rows)) for name, rows in playable.items()
            },
            "sha256": {
                **label_inputs,
                **{
                    str(p): digest(p)
                    for p in (
                        output / "train.jsonl.zst",
                        output / "test.jsonl.zst",
                        output / "blind.jsonl.zst",
                        output / "positions.jsonl",
                        output / "catalogue.json",
                    )
                },
            },
        },
    )
    print(f"Labels {dict(count)}", flush=True)


def read_labels(path):
    with subprocess.Popen(["zstd", "-qdc", path], stdout=subprocess.PIPE) as process:
        rows = [json.loads(line) for line in process.stdout]
        if process.wait():
            raise RuntimeError(f"Failed to read {path}")
    return rows


def flatten(rows, width):
    import numpy as np

    matrices, targets, lengths = [], [], []
    for row in rows:
        actions = [json.dumps(action, sort_keys=True) for action in row["actions"]]
        correct = {json.dumps(action, sort_keys=True) for action in row["correct"]}
        mask = np.array([action in correct for action in actions], dtype=np.float32)
        matrices.append(np.array(row["inputs"], dtype=np.float32)[:, :width])
        targets.append(mask / mask.sum())
        lengths.append(len(actions))
    return np.concatenate(matrices), np.concatenate(targets), np.array(lengths)


def unresolved_feature_ties(data):
    # If every good action shares its exact features with a bad action, this
    # policy cannot prefer any good one without an external tie breaker.
    x, y, lengths = data
    offset = 0
    count = 0
    for length in lengths:
        block = x[offset : offset + length]
        good = y[offset : offset + length] > 0
        negative = {row.tobytes() for row in block[~good]}
        count += all(row.tobytes() in negative for row in block[good])
        offset += length
    return count


def anchor_inputs(shards, count, rng, version):
    import numpy as np

    matrices = []
    for path in shards:
        with subprocess.Popen(["zstd", "-qdc", path], stdout=subprocess.PIPE) as stream:
            for line in islice(stream.stdout, count):
                game = json.loads(line)
                sides = defaultdict(list)
                for decision in game["decisions"]:
                    if "visits" in decision and len(decision["actions"]) > 1:
                        sides[decision["side"]].append(decision)
                for turns in sides.values():
                    row = rng.choice(turns)
                    matrices.append(action_features(game["units"], row, version != "v2"))
            # Drain the compressed stream so exit status detects corruption.
            for _ in stream.stdout:
                pass
            if stream.wait():
                raise RuntimeError(f"Failed to read {path}")
    return np.concatenate(matrices), np.array([len(x) for x in matrices])


def native_anchor(task):
    args, path = task
    with subprocess.Popen(["zstd", "-qdc", path], stdout=subprocess.PIPE) as stream:
        lines = b"".join(islice(stream.stdout, args.games_per_shard))
        for _ in stream.stdout:
            pass
        if stream.wait():
            raise RuntimeError(f"Failed to read {path}")
    command = [
        args.arena,
        "--reanalyze",
        args.pack,
        str(args.anchor_seed),
        "1",
        args.value,
        args.policy,
        "--coverage-inputs" if args.version == "v7" else "--policy-inputs",
    ]
    result = subprocess.run(command, input=lines, check=True, stdout=subprocess.PIPE)
    return [
        (row["inputs"], row.get("visits"))
        for line in result.stdout.splitlines()
        for row in json.loads(line)["positions"]
    ]


def reply_anchor_inputs(args):
    import numpy as np

    fitted, labels = [], []
    with ProcessPoolExecutor(max_workers=args.jobs) as pool:
        for path, group in zip(
            args.anchor,
            pool.map(native_anchor, [(args, path) for path in args.anchor]),
            strict=True,
        ):
            for matrix, visits in group:
                if len(matrix) <= 1:
                    continue
                fitted.append(np.asarray(matrix, dtype=np.float32))
                if args.anchor_visits:
                    if visits is None or len(visits) != len(matrix) or sum(visits) <= 0:
                        raise ValueError(f"Missing or invalid teacher visits in {path}")
                    labels.append(np.asarray(visits, dtype=np.float32) / sum(visits))
            print(f"Anchor {path.parent.name}: {len(group)} positions", flush=True)
    return (
        np.concatenate(fitted),
        np.array([len(m) for m in fitted]),
        np.concatenate(labels) if labels else None,
    )


def fit(args):
    import numpy as np
    import torch

    torch.set_num_threads(1)
    torch.manual_seed(args.seed)
    rng = np.random.default_rng(args.seed)
    fit_rows = read_labels(args.labels / "train.jsonl.zst")
    held_out = read_labels(args.labels / "test.jsonl.zst")
    inputs = VERSIONS[args.version]
    train = flatten(fit_rows, inputs)
    validation = flatten(held_out, inputs)
    if train[0].shape[1] != inputs:
        raise ValueError("Training dataset and network input width differ")
    parent = json.loads(args.policy.read_text())
    width = len(parent["hidden"][0]["weights"])
    neurons = len(parent["hidden"])
    new_neurons = 16 if width < inputs else 0
    model = torch.nn.Sequential(
        torch.nn.Linear(inputs, neurons + new_neurons),
        torch.nn.ReLU(),
        torch.nn.Linear(neurons + new_neurons, 1, bias=False),
    )
    with torch.no_grad():
        starting_weights = torch.tensor([row["weights"] for row in parent["hidden"]])
        model[0].weight[:neurons].copy_(
            torch.nn.functional.pad(starting_weights, (0, inputs - width))
        )
        model[0].bias[:neurons].copy_(torch.tensor([row["bias"] for row in parent["hidden"]]))
        model[2].weight.zero_()
        model[2].weight[0, :neurons].copy_(
            torch.tensor([row["output"] for row in parent["hidden"]])
        )
    teacher = None
    if args.version in ("v6", "v7"):
        anchor_x, anchor_lengths, teacher = reply_anchor_inputs(args)
    else:
        anchor_x, anchor_lengths = anchor_inputs(
            args.anchor,
            args.games_per_shard,
            random.Random(args.seed),
            args.version,
        )
    with torch.no_grad():
        logits = model(torch.from_numpy(anchor_x)).flatten()
        anchor_y = torch.cat(
            [part.softmax(dim=0) for part in logits.split(anchor_lengths.tolist())]
        ).numpy()
    if teacher is not None:
        anchor_y = (1 - args.anchor_visits) * anchor_y + args.anchor_visits * teacher
    anchors = anchor_x, anchor_y, anchor_lengths
    optimizer = torch.optim.Adam(model.parameters(), lr=args.learning_rate)
    args.out.mkdir(parents=True, exist_ok=True)

    @torch.no_grad()
    def score(data):
        x, y, lengths = data
        logits = model(torch.from_numpy(x)).flatten()
        parts = logits.split(lengths.tolist())
        flags = torch.from_numpy(y).split(lengths.tolist())
        return sum(bool(label[p.argmax()]) for p, label in zip(parts, flags, strict=True))

    def evaluate(epoch):
        report = {
            "epoch": epoch,
            "train_top1": score(train),
            "test_top1": score(validation),
            "train_total": len(fit_rows),
            "test_total": len(held_out),
        }
        print(json.dumps(report), flush=True)
        return report

    history = [evaluate(0)]
    family_counts = Counter(r["family"] for r in fit_rows)
    # A large family cannot drown out rare patterns such as perimeter defence.
    weights = np.array([1 / family_counts[r["family"]] ** 0.5 for r in fit_rows])
    weights /= weights.sum()
    positions_per_epoch = args.positions_per_epoch or len(fit_rows)
    for epoch in range(1, args.epochs + 1):
        train_order = rng.choice(len(fit_rows), positions_per_epoch, p=weights)
        anchor_order = rng.choice(len(anchor_lengths), positions_per_epoch)
        batch_start = 0
        for puzzle, anchor in zip(
            batches(train, train_order), batches(anchors, anchor_order), strict=True
        ):
            x, y, owner, lengths = puzzle
            ax, ay, aowner, alengths = anchor
            logits = model(x).flatten()
            # Maximize aggregate probability of any proven action. Equal labels
            # may have different strategic value beyond the puzzle horizon.
            losses = []
            for index, part, label in zip(
                train_order[batch_start : batch_start + len(lengths)],
                logits.split(lengths.tolist()),
                y.split(lengths.tolist()),
                strict=True,
            ):
                correct = label > 0
                loss = torch.logsumexp(part, 0) - torch.logsumexp(part[correct], 0)
                if args.rank_pair_followups and "/reply-" in fit_rows[index]["id"]:
                    # Search starts from individual actions. A high total over
                    # several safe cells can still leave the solo shot at the top.
                    loss += torch.nn.functional.softplus(part[~correct].max() - part[correct].max())
                losses.append(loss)
            batch_start += len(lengths)
            loss = torch.stack(losses).mean() + args.anchor_weight * policy_loss(
                model, ax, ay, aowner, len(alengths)
            )
            optimizer.zero_grad()
            loss.backward()
            optimizer.step()
        history.append(evaluate(epoch))
        write_json(
            args.out / f"policy-{epoch:02}.json",
            policy_checkpoint(model, parent["training_battles"], inputs, int(args.version[1:])),
        )
    write_json(
        args.out / "fit.json",
        {
            "training_labels": digest(args.labels / "train.jsonl.zst"),
            "held_out_labels": digest(args.labels / "test.jsonl.zst"),
            "anchor_sha256": {str(p): digest(p) for p in args.anchor},
            "parent": digest(args.policy),
            "seed": args.seed,
            "epochs": args.epochs,
            "learning_rate": args.learning_rate,
            "positions_per_epoch": positions_per_epoch,
            "rank_pair_followups": args.rank_pair_followups,
            "anchor_positions": len(anchor_lengths),
            "anchor_weight": args.anchor_weight,
            "anchor_seed": args.anchor_seed,
            "anchor_visits": args.anchor_visits,
            "training_code": digest(Path(__file__)),
            "games_per_shard": args.games_per_shard,
            "version": args.version,
            "validation_feature_ties": unresolved_feature_ties(validation),
            "history": history,
        },
    )


def evaluate(args):
    variants = [
        row["puzzle"]
        for line in (args.labels / "positions.jsonl").read_text().splitlines()
        if (row := json.loads(line))["split"] == args.split
    ]
    labelled = {row["id"]: row for row in read_labels(args.labels / f"{args.split}.jsonl.zst")}
    random.Random(args.seed).shuffle(variants)
    boards = [row for row in variants if row["id"] in labelled][: args.limit]
    catalogue = args.labels / "catalogue.json"
    if not catalogue.is_file():
        catalogue = CATALOG
    fixed = [
        p
        for p in json.loads(catalogue.read_text())
        if (p["id"] in BLIND) == (args.split == "blind")
    ]
    # Exact labels depend on game rules and the task. Reuse them across
    # checkpoints, then match each search's selected action on that board.
    proof = dict(labelled)
    for row in assess(
        args.arena, args.pack, args.candidates[0], args.value, args.budget, "v2", fixed, args.jobs
    ):
        if "error" in row:
            raise ValueError(row)
        proof[row["id"]] = row
    for path in args.candidates:
        report = list(
            assess(
                args.arena,
                args.pack,
                path,
                args.value,
                args.budget,
                "prediction",
                [*boards, *fixed],
                args.jobs,
            )
        )
        for row in report:
            if "error" in row:
                raise ValueError(row)
            expected = proof[row["id"]]
            if row["plies"] is not None and (
                expected["legal"] != row["legal"] or expected["units"] != row["units"]
            ):
                raise ValueError(f"Board differs from proof for {row['id']}")
            correct = expected.get("correct")
            if correct is not None:
                row["correct"] = correct
                row["solution_line"] = expected["solution_line"]
                row["status"] = (
                    "no_solution"
                    if not correct
                    else "pass"
                    if row["selected"] in correct
                    else "miss"
                )
        stats = defaultdict(Counter)
        families = defaultdict(Counter)
        for row in report:
            key = "variations" if "/" in row["id"] else row["difficulty"]
            stats[key][row["status"]] += 1
            if "/" in row["id"]:
                families[row["family"]][row["status"]] += 1
        print(path, {k: dict(v) for k, v in stats.items()}, flush=True)
        write_json(
            args.out / f"{path.parent.name}-{path.stem}-{args.budget}.json",
            {
                "policy_sha256": digest(path),
                "value_sha256": digest(args.value),
                "simulations": args.budget,
                "stats": stats,
                "family_stats": families,
                "positions": [
                    {k: v for k, v in r.items() if k not in ("inputs", "parent_prior")}
                    for r in report
                ],
            },
        )


def tournament_opening_sha256(game):
    opening = [
        game["units"],
        game["decisions"][0]["units"],
        game["fog"],
        game["terrain"],
        game["obstacles"],
    ]
    return hashlib.sha256(json.dumps(opening, sort_keys=True).encode()).hexdigest()


def tournament_batch(task):
    args, start, pairs = task
    folder = args.out / f"pairs-{start:05}-{start + pairs - 1:05}"

    def play(directory):
        command = [
            args.arena,
            "--self-play",
            args.pack,
            str(pairs * 2),
            directory,
            "--start-at",
            str(start * 2 + 1),
            "--suite",
            args.suite,
            "--objective",
            args.objective,
            "--random-deployment",
            "--seed",
            str(args.seed),
            "--simulations",
            str(args.budget),
            "--policy-model",
            args.policy,
            "--value-model",
            args.value,
        ]
        if args.solve_terminal:
            command.append("--solve-terminal")
        if args.verify_replies:
            command.append("--verify-replies")
        if args.search_audit:
            command.append("--search-audit")
        if args.short_refutations:
            command.append("--short-refutations")
        if args.finish_guard:
            command.append("--finish-guard")
        if args.alpha_beta_nodes is not None:
            command.extend(
                [
                    "--alpha-beta-nodes",
                    str(args.alpha_beta_nodes),
                    "--alpha-beta-width",
                    str(args.alpha_beta_width),
                ]
            )
        for flag, limit in (
            ("--search-depth", args.search_depth),
            ("--opponent-depth", args.opponent_depth),
        ):
            if limit is not None:
                command.extend([flag, str(limit)])
        if args.rules:
            command.append("--opponent-rules")
        else:
            command.extend(
                [
                    "--opponent-policy-model",
                    args.opponent,
                    "--opponent-value-model",
                    args.opponent_value or args.value,
                    "--opponent-simulations",
                    str(args.opponent_budget or args.budget),
                ]
            )
        subprocess.run(command, check=True, stdout=subprocess.DEVNULL)
        raw = directory / "games.jsonl"
        with raw.open("rb") as stream, (directory / "games.jsonl.zst").open("xb") as zipped:
            subprocess.run(["zstd", "-q1c"], stdin=stream, stdout=zipped, check=True)
        raw.unlink()
        return json.loads((directory / "report.json").read_text())

    report = completed_stage(folder, play)
    raw = folder / "games.jsonl"
    command = ["cat", raw] if raw.exists() else ["zstd", "-qdc", folder / "games.jsonl.zst"]
    with subprocess.Popen(command, stdout=subprocess.PIPE) as rows:
        games = [
            (
                r["battle_number"],
                r["candidate_side"],
                r["attacker_value"],
                r["layout"],
                r["variation"],
                r["termination"],
                len(r["decisions"]),
                tuple(
                    sum(u[team] and u["kind"] == "unit" for u in r["units"])
                    for team in ("attacker", "defender")
                ),
                tournament_opening_sha256(r),
                r.get("pvp_score"),
            )
            for line in rows.stdout
            if (r := json.loads(line))
        ]
        if rows.wait():
            raise RuntimeError(f"Could not read the recorded matches in {folder}")
    if len(games) != pairs * 2:
        raise ValueError(f"Incomplete tournament batch {folder}")
    print(f"Pairs {start + 1}–{start + pairs} done", flush=True)
    return report, games


def paired_honor_summary(differences):
    directions = [(difference > 0) - (difference < 0) for difference in differences]
    score = paired_interval([direction / 2 for direction in directions])
    return {
        "paired_honor_difference": paired_interval(differences),
        "honor_score": 0.5 + score["difference"],
        "honor_score_ci95": [0.5 + score["lower_95"], 0.5 + score["upper_95"]],
        "pairs_by_honor_difference": Counter(differences),
        "pairs": {
            "better": directions.count(1),
            "equal": directions.count(0),
            "worse": directions.count(-1),
        },
    }


def tournament(args):
    args.out.mkdir(parents=True, exist_ok=True)
    provenance = {
        "pairs": args.pairs,
        "budget": args.budget,
        "seed": args.seed,
        "suite": args.suite,
        "objective": args.objective,
        "rules": args.rules,
        "solve_terminal": args.solve_terminal,
        "opponent_value_sha256": None if args.rules else digest(args.opponent_value or args.value),
        "sha256": {
            str(p): digest(p)
            for p in (
                args.arena,
                args.pack / "scene.json",
                args.policy,
                args.value,
                *([] if args.rules else [args.opponent, args.opponent_value or args.value]),
            )
        },
    }
    if args.opponent_budget is not None:
        provenance["opponent_budget"] = args.opponent_budget
    for path in (args.value, *([] if args.rules else [args.opponent_value or args.value])):
        weights = json.loads(path.read_text()).get("board_teacher")
        if weights:
            checkpoint_path = path.parent / weights
            provenance["sha256"][str(checkpoint_path)] = digest(checkpoint_path)
    openings = {}
    if args.openings is not None:
        selection = json.loads(args.openings.read_text())
        if any(selection[name] != provenance[name] for name in ("seed", "suite", "objective")):
            raise ValueError("Selected openings use a different arena configuration")
        for opening in selection["openings"]:
            index = opening["index"]
            if type(index) is not int or index < 0 or index in openings or not opening["stratum"]:
                raise ValueError(f"Invalid selected opening {index!r}")
            openings[index] = opening
        if len(openings) != args.pairs:
            raise ValueError("--pairs must match the opening selection size")
        provenance["opening_selection_sha256"] = digest(args.openings)
    if args.batch_size != 100:
        provenance["batch_size"] = args.batch_size
    if args.verify_replies:
        provenance["verify_replies"] = True
    for field in ("search_depth", "opponent_depth"):
        if (depth := getattr(args, field)) is not None:
            provenance[field] = depth
    if args.search_audit:
        provenance["search_audit"] = True
    if args.short_refutations:
        provenance["short_refutations"] = True
    if args.finish_guard:
        provenance["finish_guard"] = True
    if args.alpha_beta_nodes is not None:
        provenance["alpha_beta"] = {"nodes": args.alpha_beta_nodes, "width": args.alpha_beta_width}
    manifest = args.out / "inputs.json"
    if manifest.exists():
        if json.loads(manifest.read_text()) != provenance:
            raise ValueError("Tournament inputs differ from its manifest")
    else:
        write_json(manifest, provenance)
    result_file = args.out / "result.json"
    if result_file.exists():
        saved = json.loads(result_file.read_text())
        if any(saved.get(k) != v for k, v in provenance.items()):
            raise ValueError("Completed tournament disagrees with its manifest")
        print(
            json.dumps({k: v for k, v in saved.items() if k != "planning_time_by_batch"}),
            flush=True,
        )
        return
    tasks = (
        [(args, index, 1) for index in openings]
        if openings
        else [
            (args, start, min(args.batch_size, args.pairs - start))
            for start in range(0, args.pairs, args.batch_size)
        ]
    )
    sides = defaultdict(Counter)
    layouts = defaultdict(Counter)
    terminations = Counter()
    pair_outcomes = Counter()
    pair_points = Counter()
    size_scores = defaultdict(list)
    tempo = defaultdict(list)
    depth_stats = defaultdict(Counter)
    depth_histograms = defaultdict(Counter)
    pvp_stars = defaultdict(Counter)
    pvp_terminations = defaultdict(Counter)
    pvp_differences = []
    honor_differences = []
    honor_by_stratum = defaultdict(list)
    refutations = defaultdict(Counter)
    alpha_beta_stats = defaultdict(Counter)
    alpha_beta_depths = defaultdict(Counter)
    paired, timings = [], []
    with ProcessPoolExecutor(max_workers=args.jobs) as pool:
        for report, games in pool.map(tournament_batch, tasks):
            timings.append(report["planning_time"])
            if args.search_audit:
                for controller, stats in report["search_depth_by_controller"].items():
                    depth_histograms[controller].update(dict(enumerate(stats["simulation_depths"])))
                    depth_stats[controller].update(
                        {
                            name: count
                            for name, count in stats.items()
                            if name != "simulation_depths"
                        }
                    )
            if args.short_refutations:
                for side, stats in report["short_refutations"].items():
                    refutations[side].update(stats)
            if args.alpha_beta_nodes is not None:
                for side, stats in report["alpha_beta"]["by_side"].items():
                    alpha_beta_stats[side].update(
                        decisions=stats["decisions"], nodes=stats["nodes"]
                    )
                    alpha_beta_depths[side].update(stats["completed_depths"])
            for j in range(0, len(games), 2):
                pair = games[j : j + 2]
                if (
                    [side for _, side, *_ in pair] != ["attack", "defence"]
                    or pair[0][0] + 1 != pair[1][0]
                    or pair[0][3:5] != pair[1][3:5]
                    or pair[0][8] != pair[1][8]
                ):
                    raise ValueError(f"Invalid same-opening pair at battle {pair[0][0]}")
                opening_index = (pair[0][0] - 1) // 2
                opening = openings[opening_index] if openings else None
                if opening is not None and pair[0][8] != opening["sha256"]:
                    raise ValueError(f"Opening {opening_index} differs from its screened position")
                scores = []
                for _, side, result, layout, _, termination, _, _, _, pvp in pair:
                    score = (result or 0) * (1 if side == "attack" else -1)
                    sides[side][str(int(score))] += 1
                    layouts[layout][str(int(score))] += 1
                    terminations[termination] += 1
                    scores.append(score)
                    if pvp is not None:
                        controller = "candidate" if side == "attack" else "opponent"
                        pvp_stars[controller][pvp["stars"]] += 1
                        pvp_terminations[termination][pvp["stars"]] += 1
                if args.objective == "pvp" or (
                    args.search_audit and args.objective != "elimination"
                ):
                    if any(game[9] is None for game in pair):
                        raise ValueError(f"Missing PvP score for opening {pair[0][0]}")
                    pvp_differences.append(pair[0][9]["stars"] - pair[1][9]["stars"])
                    if args.objective == "pvp":
                        delta = pair[0][9]["honor"] - pair[1][9]["honor"]
                        honor_differences.append(delta)
                        if opening is not None:
                            honor_by_stratum[opening["stratum"]].append(delta)
                difference = int(sum(scores))
                paired.append(difference / 4)
                pair_points[f"{(2 + difference) / 2:g}"] += 1
                pair_outcomes[
                    "candidate_ahead"
                    if difference > 0
                    else "opponent_ahead"
                    if difference < 0
                    else "level"
                ] += 1
                pair_outcomes["attack_won_both"] += pair[0][2] == pair[1][2] == 1.0
                pair_outcomes["defence_won_both"] += pair[0][2] == pair[1][2] == -1.0
                pair_outcomes["both_draws"] += pair[0][2] == pair[1][2] == 0.0
                pair_outcomes["any_turn_limit"] += any(game[5] == "turn_limit" for game in pair)
                raiders, guards = pair[0][7]
                size_scores[f"{raiders}v{guards}"].append(sum(scores) / 4)
                if pair[0][2] == pair[1][2] == 1:
                    tempo["attack"].append(pair[0][6] - pair[1][6])
                elif pair[0][2] == pair[1][2] == -1:
                    tempo["defence"].append(pair[1][6] - pair[0][6])
    ci = paired_interval(paired)
    summary = {
        **provenance,
        "score": 0.5 + ci["difference"],
        "score_ci95": [0.5 + ci["lower_95"], 0.5 + ci["upper_95"]],
        "sides_win0lose": sides,
        "layouts_win0lose": layouts,
        "terminations": terminations,
        "pair_outcomes": pair_outcomes,
        "candidate_points_per_pair": {f"{i / 2:g}": pair_points[f"{i / 2:g}"] for i in range(5)},
        "scores_by_initial_size": {
            group: {"pairs": len(scores), "candidate_score": 0.5 + sum(scores) / len(scores)}
            for group, scores in sorted(size_scores.items())
        },
        "same_side_wins_tempo": {
            side: {
                "pairs": len(deltas),
                "median_candidate_minus_opponent_plies": median(deltas),
                "candidate_faster": sum(n < 0 for n in deltas),
                "same_length": sum(n == 0 for n in deltas),
            }
            for side, deltas in tempo.items()
        },
        "planning_time_by_batch": timings,
    }
    if args.search_audit:
        summary["search_depth_by_controller"] = {
            controller: {
                **stats,
                "simulation_depths": [
                    depth_histograms[controller][ply]
                    for ply in range(max(depth_histograms[controller]) + 1)
                ],
            }
            for controller, stats in depth_stats.items()
        }
    if pvp_differences:
        key = "pvp_settlement" if honor_differences else "pvp_at_lab_stop"
        summary[key] = {
            "attacker_stars": pvp_stars,
            "attacker_stars_by_termination": pvp_terminations,
            "paired_star_difference": paired_interval(pvp_differences),
            "pairs_by_star_difference": Counter(pvp_differences),
        }
        if honor_differences:
            summary[key].update(paired_honor_summary(honor_differences))
            if honor_by_stratum:
                summary[key]["by_stratum"] = {
                    group: paired_honor_summary(deltas)
                    for group, deltas in sorted(honor_by_stratum.items())
                }
    if args.short_refutations:
        summary["refutations_by_side"] = refutations
    if args.alpha_beta_nodes is not None:
        summary["alpha_beta_by_side"] = {
            side: {**stats, "completed_depths": alpha_beta_depths[side]}
            for side, stats in alpha_beta_stats.items()
        }
    write_json(result_file, summary)
    print(
        json.dumps({k: v for k, v in summary.items() if k != "planning_time_by_batch"}), flush=True
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    labelling = modes.add_parser("label")
    training = modes.add_parser("fit")
    checking = modes.add_parser("evaluate")
    playing = modes.add_parser("tournament")
    for mode in (labelling, training, checking, playing):
        mode.add_argument("--out", type=Path, required=True)
        mode.add_argument("--seed", type=int, default=31123016)
        mode.add_argument("--version", choices=VERSIONS, default="v3")
    for mode in (labelling, training, checking, playing):
        mode.add_argument("--arena", type=Path, default=ROOT / "target/release/examples/ai_arena")
        mode.add_argument("--pack", type=Path, default=ROOT / "assets/pack")
        mode.add_argument("--value", type=Path, default=ROOT / "training/matchups/value.json")
        mode.add_argument("--jobs", type=int, default=min(4, len(os.sched_getaffinity(0))))
    for mode in (labelling, training, playing):
        mode.add_argument("--policy", type=Path, default=ROOT / "training/matchups/policy.json")
    for mode in (training, checking):
        mode.add_argument("--labels", type=Path, required=True)
    labelling.add_argument("--variants", type=int, default=64)
    labelling.add_argument(
        "--pair-followups",
        type=int,
        default=0,
        help="Add up to this many second-turn positions from frozen crossfire-pair-form variants",
    )
    source = labelling.add_mutually_exclusive_group()
    source.add_argument("--reuse-labels", type=Path)
    source.add_argument(
        "--catalogue", type=Path, help="Generate variants of a frozen puzzle catalogue"
    )
    training.add_argument(
        "--anchor-visits",
        type=float,
        default=0.0,
        help="Mix recorded search visits into the anchor target",
    )
    training.add_argument("--anchor-seed", type=int, default=31123001)
    training.add_argument("--anchor", nargs="+", type=Path, required=True)
    training.add_argument("--games-per-shard", type=int, default=500)
    training.add_argument("--epochs", type=int, default=10)
    training.add_argument(
        "--positions-per-epoch",
        type=int,
        help="Keep the number of training draws fixed when extending the puzzle set",
    )
    training.add_argument(
        "--rank-pair-followups",
        action="store_true",
        help="Penalize any incorrect move ranked above every proven follow-up",
    )
    training.add_argument("--learning-rate", type=float, default=0.0008)
    training.add_argument("--anchor-weight", type=float, default=2.0)
    checking.add_argument("--candidates", nargs="+", type=Path, required=True)
    checking.add_argument("--split", choices=("test", "blind"), default="test")
    checking.add_argument("--limit", type=int, default=320)
    checking.add_argument("--budget", type=int, default=64)
    playing.add_argument("--pairs", type=int, default=1000)
    playing.add_argument("--openings", type=Path, help="Frozen selection of opening indices")
    playing.add_argument(
        "--batch-size", type=int, default=100, help="Paired openings per worker task"
    )
    playing.add_argument("--budget", type=int, default=64)
    playing.add_argument("--opponent-budget", type=int, help="Use a different search budget")
    playing.add_argument("--search-depth", type=int, help="Candidate maximum depth in plies")
    playing.add_argument("--opponent-depth", type=int, help="Opponent maximum depth in plies")
    playing.add_argument(
        "--search-audit", action="store_true", help="Record search depth and PvP stars"
    )
    playing.add_argument(
        "--short-refutations", action="store_true", help="Check root choices for forced losses"
    )
    playing.add_argument(
        "--finish-guard", action="store_true", help="Withdraw if the last raider can be killed"
    )
    playing.add_argument(
        "--alpha-beta-nodes", type=int, help="Use Alpha-Beta with this node budget"
    )
    playing.add_argument(
        "--alpha-beta-width", type=int, default=12, help="Maximum moves per Alpha-Beta node"
    )
    playing.add_argument("--opponent", type=Path, default=ROOT / "training/matchups/policy.json")
    playing.add_argument("--opponent-value", type=Path)
    playing.add_argument("--rules", action="store_true")
    playing.add_argument("--solve-terminal", action="store_true")
    playing.add_argument("--verify-replies", action="store_true")
    playing.add_argument(
        "--suite",
        choices=(
            "blind",
            "validation",
            "matchups",
            "mixed",
            "arena_mixed",
            "dense",
            "garrison",
            "full_garrison",
        ),
        default="blind",
    )
    playing.add_argument(
        "--objective", choices=("raid", "headquarters", "elimination", "pvp"), default="raid"
    )
    args = parser.parse_args()
    if (
        getattr(args, "jobs", 1) < 1
        or getattr(args, "budget", 1) < 1
        or getattr(args, "pairs", 1) < 1
        or getattr(args, "batch_size", 1) < 1
    ):
        parser.error("Use positive jobs, budgets and pair counts")
    if args.mode == "label" and (
        args.pair_followups < 0 or (args.pair_followups and not args.reuse_labels)
    ):
        parser.error("--pair-followups needs a nonnegative limit and a frozen --reuse-labels set")
    if args.mode == "fit" and args.positions_per_epoch is not None and args.positions_per_epoch < 1:
        parser.error("--positions-per-epoch must be positive")
    if args.mode == "fit" and (
        not 0 <= args.anchor_visits <= 1 or args.anchor_visits and args.version not in ("v6", "v7")
    ):
        parser.error(
            "Teacher mixing needs native replay features (v6/v7) and a fraction from 0 to 1"
        )
    if (
        args.mode == "tournament"
        and args.opponent_budget is not None
        and (args.opponent_budget < 1 or args.rules)
    ):
        parser.error("--opponent-budget requires a positive budget and a search opponent.")
    if args.mode == "tournament" and (
        any(depth is not None and depth < 1 for depth in (args.search_depth, args.opponent_depth))
        or args.opponent_depth is not None
        and args.rules
    ):
        parser.error("Depth must be positive, and opponent depth needs a search opponent.")
    if (
        args.mode == "tournament"
        and args.alpha_beta_nodes is not None
        and not (
            1 <= args.alpha_beta_width <= 64 and args.alpha_beta_nodes >= args.alpha_beta_width
        )
    ):
        parser.error("Alpha-Beta needs a width from 1 to 64 and at least that many nodes.")
    args.out.mkdir(parents=True, exist_ok=True)
    {"label": label, "fit": fit, "evaluate": evaluate, "tournament": tournament}[args.mode](args)


if __name__ == "__main__":
    main()
