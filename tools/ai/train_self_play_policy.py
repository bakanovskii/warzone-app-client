#!/usr/bin/env python3
"""Fit the root action prior to recorded self-play MCTS visits."""

import argparse
import io
import json
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor
from contextlib import ExitStack, nullcontext
from pathlib import Path
from time import monotonic

import numpy as np
import torch
from run_self_play import digest
from train_self_play_value import distance_to_footprint, footprints

WIDTH = 32
ENTITY_SLOTS = 3
ENTITY_FIELDS = 12
ENTITY_WIDTH = WIDTH + 2 * ENTITY_SLOTS * ENTITY_FIELDS
BATCH_SIZE = 64


def action_features(units, row, entities=False):
    """Match the features in client/src/battle/ai/lab/policy.rs."""
    state = np.asarray(row["units"], dtype=np.int32)
    xy, hp = state[:, :2], state[:, 2]
    hp_max = np.maximum(1, [u["hp_max"] for u in units])
    attack = np.array([u["attack"] for u in units])
    speed = np.array([u["speed"] for u in units])
    distance = np.array([u["distance"] for u in units])
    ability = np.array([u["ability"] for u in units])
    heavy = np.array([u["heavy"] for u in units])
    troop = np.array([u["kind"] == "unit" for u in units])
    reach = np.where(ability == 10, speed + 1, distance)
    hit = attack[:, None] * np.where(
        (ability[:, None] == 11) & troop[None, :] & ~heavy[None, :], 2, 1
    )
    reduced = troop[:, None] & ~heavy[:, None] & troop[None, :] & (ability[None, :] == 7)
    hit = np.where(reduced, (hit + 1) // 2, hit)
    attacking = row["side"] == "attack"
    sides = ("attacker", "defender") if attacking else ("defender", "attacker")
    friend, enemy = [np.array([u[side] for u in units]) & (hp > 0) for side in sides]
    actions = row["actions"]
    kinds, actor_ids, target_ids, cells = [], [], [], []
    for action in actions:
        if action == "hold":
            kinds.append(1)
            actor_ids.append(0)
            target_ids.append(0)
            cells.append(xy[0])
            continue
        kind, data = next(iter(action.items()))
        i = data["actor"]
        kinds.append({"move": 2, "shot": 3, "charge": 4}[kind])
        actor_ids.append(i)
        target_ids.append(data.get("target", 0))
        cells.append(data.get("cell", xy[i]))

    kind, actor, target, cell = map(np.asarray, (kinds, actor_ids, target_ids, cells))
    out = np.zeros((len(actions), ENTITY_WIDTH if entities else WIDTH), dtype=np.float32)
    out[:, 0] = attacking
    out[np.arange(len(actions)), kind] = 1
    out[:, 5], out[:, 6] = friend.sum() / 6, enemy.sum() / 6
    origin = xy[actor]
    size = footprints(units)
    before = distance_to_footprint(origin[:, None, :], xy, size)
    after = distance_to_footprint(cell[:, None, :], xy, size)
    to_target = distance_to_footprint(xy, xy[target, None, :], size[target, None, :])
    incoming_before = np.max(np.abs(origin[:, None, :] - xy), axis=2)
    incoming_after = np.max(np.abs(cell[:, None, :] - xy), axis=2)
    our_hp = np.maximum(1, hp[actor])
    their_hp = np.maximum(1, hp[target])
    support = friend & (np.arange(len(units)) != actor[:, None])
    can_help = support & (to_target <= distance[None, :])
    damage = hit[actor, target] + np.sum(can_help * hit[:, target].T, axis=1)
    has_target = kind >= 3
    killed = has_target & (damage >= hp[target])
    remaining = enemy & ~(killed[:, None] & (np.arange(len(units)) == target[:, None]))
    incoming = hit[:, actor].T
    in_range_before = enemy & (incoming_before <= distance[None, :])
    in_range_after = remaining & (incoming_after <= distance[None, :])
    out[:, 7] = our_hp / hp_max[actor]
    out[:, 8] = our_hp / 16
    out[:, 9:13] = np.column_stack(
        [attack[actor] / 8, reach[actor] / 8, speed[actor] / 8, heavy[actor]]
    )
    out[:, 13] = np.max(np.abs(cell - origin), axis=1) / 8
    out[:, 14] = np.minimum(24, np.where(enemy, before, 24).min(axis=1)) / 24
    out[:, 15] = np.minimum(24, np.where(enemy, after, 24).min(axis=1)) / 24
    out[:, 16] = np.minimum(2, np.sum(incoming * in_range_before, axis=1) / our_hp)
    out[:, 17] = np.minimum(2, np.sum(incoming * in_range_after, axis=1) / our_hp)
    out[:, 18] = np.sum(enemy & (after <= distance[actor, None]), axis=1) / 6
    out[:, 19] = np.sum(support & (after <= 3), axis=1) / 6
    out[:, 20] = np.minimum(24, np.where(support, after, 24).min(axis=1)) / 24
    out[:, 21:26] = (
        np.column_stack(
            [
                their_hp / hp_max[target],
                attack[target] / 8,
                reach[target] / 8,
                np.minimum(2, damage / their_hp),
                killed,
            ]
        )
        * has_target[:, None]
    )
    out[:, 26] = np.sum(in_range_after, axis=1) / 6
    out[:, 27] = np.sum(remaining & (ability == 10) & (after <= reach[None, :]), axis=1) / 6
    headquarters = next((i for i, u in enumerate(units) if u["id"] == 1000 and hp[i] > 0), None)
    if headquarters is not None:
        out[:, 28] = hp[headquarters] / hp_max[headquarters]
        moving = kind != 1
        out[moving, 29] = np.minimum(before[moving, headquarters], 24) / 24
        out[moving, 30] = np.minimum(after[moving, headquarters], 24) / 24
        out[:, 31] = has_target & (target == headquarters)
    out[kind == 1, 7:28] = 0
    if entities:
        hold = kind == 1
        anchor = cell.copy()
        anchor[hold] = (
            xy[headquarters]
            if headquarters is not None
            else xy[friend].sum(axis=0) // max(1, friend.sum())
        )
        delta = xy - anchor[:, None, :]
        gap = distance_to_footprint(anchor[:, None, :], xy, size)
        unit_gap = distance_to_footprint(xy[:, None, :], xy, size)
        volleys = (unit_gap <= distance[:, None]) * hit
        ids = np.arange(len(units))
        hp_after = hp - (has_target[:, None] & (ids == target[:, None])) * damage[:, None]
        hq_gap = (
            np.minimum(24, unit_gap[:, headquarters])
            if headquarters is not None
            else np.zeros(len(units))
        )
        # Stationary fire support after the acting unit moves, fires or kills a shooter.
        hits_on_foes = volleys[friend].sum(axis=0) + (~hold[:, None]) * (
            (after <= distance[actor, None]) * hit[actor] - volleys[actor]
        )
        hits_on_friends = (
            volleys[enemy].sum(axis=0) - (killed & enemy[target])[:, None] * volleys[target]
        )
        for team, (available, fire) in enumerate(
            (
                (friend & (hold[:, None] | (ids != actor[:, None])), hits_on_friends),
                (remaining, hits_on_foes),
            )
        ):
            order = np.lexsort(
                (delta[:, :, 1], delta[:, :, 0], np.where(available, gap, 1000)), axis=1
            )
            indices = order[:, :ENTITY_SLOTS]
            rows = np.arange(len(actions))[:, None]
            valid = available[rows, indices]
            hp_slot = hp_after[rows, indices]
            slots = np.stack(
                (
                    valid,
                    np.clip(delta[rows, indices, 0], -24, 24) / 24,
                    np.clip(delta[rows, indices, 1], -24, 24) / 24,
                    np.minimum(gap[rows, indices], 24) / 24,
                    hp_slot / 16,
                    attack[indices] / 8,
                    distance[indices] / 8,
                    speed[indices] / 8,
                    heavy[indices],
                    ability[indices] == 10,
                    hq_gap[indices] / 24,
                    np.minimum(2, fire[rows, indices] / np.maximum(1, hp_slot)),
                ),
                axis=-1,
            )
            start = WIDTH + team * ENTITY_SLOTS * ENTITY_FIELDS
            out[:, start : start + indices.shape[1] * ENTITY_FIELDS] = (
                slots * valid[:, :, None]
            ).reshape(len(actions), -1)
    return out


def read_games(
    lines,
    overlays=None,
    priority_weight=0.0,
    openings=None,
    pair_rows=None,
    entities=False,
    policy_openings=False,
):
    battles, layouts, features, targets, lengths, weights = 0, set(), [], [], [], []
    rows = (
        ((line, None) for line in lines) if overlays is None else zip(lines, overlays, strict=True)
    )
    rows = (
        (((line, visits), None) for line, visits in rows)
        if openings is None
        else zip(rows, openings, strict=True)
    )
    for (line, overlay_line), opening_line in rows:
        game = json.loads(line)
        if (
            game["format"] not in ("warzone-self-play-v1", "warzone-self-play-v2")
            or game["objective"] not in ("elimination", "raid", "headquarters")
            or game["simulation_budgets"]["attack"] != game["simulation_budgets"]["defence"]
        ):
            raise ValueError("Expected symmetric self-play data")
        battles += 1
        layouts.add(game["layout"])
        extra_visits = None
        overlay_budget = None
        if overlay_line is not None:
            overlay = json.loads(overlay_line)
            if any(
                overlay[key] != game[key] for key in ("battle_number", "variation", "objective")
            ):
                raise ValueError("Reanalyzed visits do not match their source battle")
            overlay_budget = overlay["simulations"]
            extra_visits = {item["ply"]: item["visits"] for item in overlay["positions"]}
            if len(extra_visits) != len(overlay["positions"]):
                raise ValueError("Duplicate reanalyzed positions")
        turns = game["decisions"]
        plies = []
        for side in (0, 1):
            count = len(turns[side::2])
            plies.extend(i * 2 + side for i in sorted({count // 4, count * 3 // 4}) if count)
        if policy_openings:
            plies.extend(ply for ply in range(min(2, len(turns))) if ply not in plies)
        if extra_visits is not None and extra_visits.keys() != set(plies):
            raise ValueError("Missing or unexpected reanalyzed positions")
        opening_positions = {}
        if opening_line is not None:
            opening = json.loads(opening_line)
            if any(
                opening[key] != game[key] for key in ("battle_number", "variation", "objective")
            ):
                raise ValueError("Opening positions do not match their source battle")
            if opening["simulations"] != overlay_budget:
                raise ValueError("Opening and regular labels need the same search budget")
            expected_plies = [ply for ply in (1, 3) if ply < len(turns)]
            if [row["ply"] for row in opening["positions"]] != expected_plies:
                raise ValueError("Expected the first two available turns of defence")
            opening_positions = {row["ply"]: row for row in opening["positions"]}
            plies.extend(ply for ply in opening_positions if ply not in plies)
        for ply in plies:
            row = turns[ply]
            counts = row.get("visits") if extra_visits is None else extra_visits.pop(ply, None)
            extra = opening_positions.get(ply)
            if extra is not None:
                if (
                    row["side"] != extra["side"]
                    or (row.get("actions") is not None and row["actions"] != extra["actions"])
                    or (row.get("units") is not None and row["units"] != extra["units"])
                ):
                    raise ValueError("Opening labels do not match the recorded position")
                row, counts = extra, extra["visits"]
            if counts is None:
                raise ValueError("Missing visit labels")
            visits = np.asarray(counts, dtype=np.float32)
            total = visits.sum()
            if (
                len(visits) != len(row["actions"])
                or total <= 0
                or overlay_budget is not None
                and (total != overlay_budget or np.any(visits < 0))
            ):
                raise ValueError("Invalid MCTS visits")
            features.append(action_features(game["units"], row, entities))
            targets.append(visits / total)
            lengths.append(len(visits))
            if priority_weight:
                shallow = np.asarray(row["visits"])
                shallow_leaders = shallow == shallow.max()
                gap = (visits.max() - visits[shallow_leaders].max()) / total
                weights.append(1 + priority_weight * gap)
            if pair_rows is not None:
                pair = row.get("tactical_pair") if extra is not None else None
                if pair is not None:
                    good, bad = pair
                    if (
                        not isinstance(good, int)
                        or not isinstance(bad, int)
                        or good == bad
                        or bad != row["selected"]
                        or not all(0 <= i < len(visits) for i in pair)
                    ):
                        raise ValueError("Invalid tactical pair")
                pair_rows.append(pair if pair is not None else [-1, -1])
    if not lengths:
        raise ValueError("No policy positions in the input")
    return (
        battles,
        layouts,
        np.concatenate(features),
        np.concatenate(targets),
        np.asarray(lengths),
        np.asarray(weights, dtype=np.float32),
    )


def read_shard(
    path,
    overlay=None,
    priority_weight=0.0,
    opening=None,
    pair_rows=None,
    entities=False,
    policy_openings=False,
):
    with ExitStack() as stack:
        source = stack.enter_context(
            subprocess.Popen(["zstd", "-qdc", path], stdout=subprocess.PIPE)
        )
        visits = stack.enter_context(overlay.open("rb")) if overlay is not None else None
        openings = stack.enter_context(opening.open("rb")) if opening is not None else None
        result = read_games(
            source.stdout,
            visits,
            priority_weight,
            openings,
            pair_rows,
            entities,
            policy_openings,
        )
        if source.wait():
            raise RuntimeError(f"Failed to decompress {path}")
        return result


def cache_shard(entry):
    source, output, overlay, priority_weight, opening, entities, policy_openings = entry
    pair_rows = [] if opening is not None else None
    battles, layouts, x, y, lengths, weights = read_shard(
        source,
        overlay,
        priority_weight,
        opening,
        pair_rows,
        entities,
        policy_openings,
    )
    pairs = (
        np.asarray(pair_rows, dtype=np.int32)
        if pair_rows is not None
        else np.empty((0, 2), dtype=np.int32)
    )
    # Keep one feature shard in memory and compress the scratch data as it is written.
    with (
        output.open("wb") as target,
        subprocess.Popen(["zstd", "-q1c"], stdin=subprocess.PIPE, stdout=target) as compressor,
    ):
        with compressor.stdin as stream:
            np.savez(stream, x=x, y=y, lengths=lengths, weights=weights, pairs=pairs)
        if compressor.wait():
            raise RuntimeError(f"Failed to compress features for {source}")
    return (
        battles,
        layouts,
        len(lengths),
        np.count_nonzero(weights > 1),
        np.count_nonzero(pairs[:, 0] >= 0),
    )


def batches(data, order, weights=None, tactical_pairs=None):
    features, targets, lengths = data
    offsets = np.concatenate(([0], lengths.cumsum()))
    for start in range(0, len(order), BATCH_SIZE):
        groups = order[start : start + BATCH_SIZE]
        rows = np.concatenate([np.arange(offsets[i], offsets[i + 1]) for i in groups])
        group_sizes = lengths[groups]
        positions = torch.from_numpy(np.repeat(np.arange(len(groups)), group_sizes))
        batch_targets = targets[rows]
        if weights is not None:
            importance = weights[groups]
            batch_targets *= np.repeat(importance / importance.mean(), group_sizes)
        batch = (
            torch.from_numpy(features[rows]),
            torch.from_numpy(batch_targets),
            positions,
            group_sizes,
        )
        if tactical_pairs is None:
            yield batch
        else:
            pairs = tactical_pairs[groups]
            present = pairs[:, 0] >= 0
            local_offsets = np.concatenate(([0], group_sizes.cumsum()[:-1]))
            yield (*batch, torch.from_numpy(pairs[present] + local_offsets[present, None]))


def write_cuda_shard(stream, data, order, weights):
    features, targets, lengths = data
    source_offsets = np.concatenate(([0], lengths.cumsum()))
    rows = np.concatenate([np.arange(source_offsets[i], source_offsets[i + 1]) for i in order])
    group_sizes = lengths[order]
    offsets = np.concatenate(([0], group_sizes.cumsum())).astype("<i4")
    visits = targets[rows]
    if weights is not None:
        importance = weights[order]
        for start in range(0, len(order), BATCH_SIZE):
            batch = importance[start : start + BATCH_SIZE]
            batch /= batch.mean()
        visits *= np.repeat(importance, group_sizes)
    stream.write(np.asarray([len(order), len(rows)], dtype="<i4").tobytes())
    stream.write(offsets.tobytes())
    stream.write(memoryview(np.ascontiguousarray(features[rows], dtype="<f4")).cast("B"))
    stream.write(memoryview(np.asarray(visits, dtype="<f4")).cast("B"))


def policy_loss(model, x, y, position, groups, pairs=None, pair_weight=0.0):
    logits = model(x).squeeze(-1)
    maximum = torch.full((groups,), -torch.inf)
    maximum.scatter_reduce_(0, position, logits.detach(), reduce="amax")
    shifted = logits - maximum[position]
    normalizer = torch.zeros(groups).scatter_add_(0, position, shifted.exp())
    loss = -(y * (shifted - normalizer[position].log())).sum()
    if pairs is not None and pairs.numel():
        good, bad = pairs.T
        loss += pair_weight * torch.nn.functional.softplus(logits[bad] - logits[good]).sum()
    return loss / groups


def metrics(model, data):
    count = len(data[2])
    total, uniform, matches, mass = 0.0, 0.0, 0, 0.0
    with torch.no_grad():
        for x, y, owner, lengths in batches(data, np.arange(count)):
            total += policy_loss(model, x, y, owner, len(lengths)).item() * len(lengths)
            uniform += np.log(lengths).sum()
            parts = model(x).squeeze(-1).split(lengths.tolist())
            for score, label in zip(parts, y.split(lengths.tolist()), strict=True):
                top = score.topk(min(5, len(score))).indices
                matches += bool(label[top].max() == label.max())
                mass += label[top].sum().item()
    return {
        "positions": count,
        "actions": len(data[0]),
        "cross_entropy": total / count,
        "uniform_cross_entropy": uniform / count,
        "top_five_contains_highest_visit_action": matches / count,
        "top_five_visit_mass": mass / count,
    }


def write_json(path, data):
    with path.open("x", encoding="utf-8") as stream:
        json.dump(data, stream, indent=2, allow_nan=False)
        stream.write("\n")


def policy_checkpoint(model, battles, width, version=None):
    hidden, head = model[0], model[2]
    version = version or {28: 1, WIDTH: 2, ENTITY_WIDTH: 3}[width]
    return {
        "format": f"warzone-self-play-policy-v{version}",
        "training_battles": battles,
        "hidden": [
            {"weights": w[:width].tolist(), "bias": bias, "output": output}
            for w, bias, output in zip(
                hidden.weight.detach(),
                hidden.bias.detach().tolist(),
                head.weight.detach()[0].tolist(),
                strict=True,
            )
        ],
    }


def load_cuda_weights(model, data):
    trained = np.frombuffer(data, dtype="<f4").copy()
    if len(trained) != sum(p.numel() for p in model.parameters()) or not np.isfinite(trained).all():
        raise RuntimeError("CUDA fitter did not produce complete, finite policy weights")
    offset = 0
    with torch.no_grad():
        for parameter in model.parameters():
            end = offset + parameter.numel()
            parameter.copy_(torch.from_numpy(trained[offset:end]).reshape(parameter.shape))
            offset = end


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--snapshot", required=True, type=Path, action="append")
    parser.add_argument("--validation", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--epochs", type=int, default=6)
    parser.add_argument(
        "--save-epochs",
        type=int,
        nargs="+",
        default=[],
        help="Save intermediate policies at these epochs",
    )
    parser.add_argument("--seed", type=int, default=23)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--initial-model", type=Path)
    parser.add_argument(
        "--entities",
        action="store_true",
        help="Train v3 with nearby allies and enemies represented individually",
    )
    parser.add_argument(
        "--visit-overlays", type=Path, help="Reanalyzed visit JSONL per source shard"
    )
    parser.add_argument(
        "--priority-weight",
        type=float,
        default=0.0,
        help="Upweight cases where deep search gives the shallow leaders fewer visits",
    )
    parser.add_argument(
        "--opening-overlays", type=Path, help="Early defence labels from --opening-replies"
    )
    parser.add_argument(
        "--tactical-pair-weight",
        type=float,
        default=0.0,
        help="Weight of the checked action-pair loss",
    )
    parser.add_argument("--learning-rate", type=float, default=0.003)
    parser.add_argument(
        "--policy-openings",
        action="store_true",
        help="Also learn the recorded first turns of both teams",
    )
    parser.add_argument(
        "--cuda-fitter", type=Path, help="Executable built from train_self_play_policy_cuda.cu"
    )
    args = parser.parse_args()
    if args.entities and args.cuda_fitter:
        # Older CUDA binaries accept rates only. They remain usable for v2.
        check = subprocess.run(
            [args.cuda_fitter.resolve(), "--dimensions"], capture_output=True, text=True
        )
        if check.returncode or check.stdout.split() != [str(ENTITY_WIDTH), "48"]:
            parser.error("Compile a v3 CUDA fitter with -DWARZONE_POLICY_ENTITIES")
    if args.jobs < 1 or args.epochs < 1 or args.seed < 0 or not 0 < args.learning_rate < 1:
        parser.error(
            "Use positive epochs and jobs, a nonnegative seed and a learning rate in (0, 1)"
        )
    if not 0 <= args.priority_weight <= 10 or (args.priority_weight and not args.visit_overlays):
        parser.error("Use a priority weight between 0 and 10 with --visit-overlays")
    if args.opening_overlays and (not args.visit_overlays or args.priority_weight):
        parser.error("Opening overlays require visit overlays with the default position weighting")
    if not 0 <= args.tactical_pair_weight <= 10 or (
        args.tactical_pair_weight and (not args.opening_overlays or args.cuda_fitter)
    ):
        parser.error(
            "Use a tactical pair weight between 0 and 10 with opening overlays and the CPU fitter"
        )
    if any(not 0 < epoch < args.epochs for epoch in args.save_epochs):
        parser.error("Intermediate checkpoint epochs must be before the final epoch")
    snapshots = [(path, json.loads(path.read_text())) for path in args.snapshot]
    if any(cut["format"] != "warzone-self-play-snapshot-v1" for _, cut in snapshots):
        parser.error("Expected self-play snapshots")
    expected = sum(cut["battles"] for _, cut in snapshots)
    paths = [path.parent.parent / part for path, cut in snapshots for part in cut["shards"]]
    overlays = [
        args.visit_overlays / (path.parent.name + ".jsonl") if args.visit_overlays else None
        for path in paths
    ]
    opening_overlays = [
        args.opening_overlays / (path.parent.name + ".jsonl") if args.opening_overlays else None
        for path in paths
    ]
    with args.validation.open("rb") as stream:
        _, test_layouts, x, y, lengths, _ = read_games(
            stream,
            entities=args.entities,
            policy_openings=args.policy_openings,
        )
        validation = (x, y, lengths)
    torch.set_num_threads(1)
    torch.manual_seed(args.seed)
    rng = np.random.default_rng(args.seed)
    inputs, neurons = (ENTITY_WIDTH, 48) if args.entities else (WIDTH, 16)
    model = torch.nn.Sequential(
        torch.nn.Linear(inputs, neurons), torch.nn.ReLU(), torch.nn.Linear(neurons, 1, bias=False)
    )
    initial = json.loads(args.initial_model.read_text()) if args.initial_model else None
    if initial is not None:
        versions = {
            "warzone-self-play-policy-v1": 28,
            "warzone-self-play-policy-v2": WIDTH,
            "warzone-self-play-policy-v3": ENTITY_WIDTH,
        }
        if initial["format"] not in versions or versions[initial["format"]] > inputs:
            raise ValueError("Expected a self-play policy checkpoint")
        hidden = initial["hidden"]
        with torch.no_grad():
            weights = torch.tensor([neuron["weights"] for neuron in hidden])
            count = len(hidden)
            if not 0 < count <= neurons or weights.shape[1] != versions[initial["format"]]:
                raise ValueError("Invalid initial policy dimensions")
            model[0].weight[:count].copy_(
                torch.nn.functional.pad(weights, (0, inputs - weights.shape[1]))
            )
            model[0].bias[:count].copy_(torch.tensor([neuron["bias"] for neuron in hidden]))
            # Preserve every starting logit. New hidden units start learning through their output weights.
            model[2].weight.zero_()
            model[2].weight[0, :count].copy_(torch.tensor([neuron["output"] for neuron in hidden]))
    optimizer = torch.optim.Adam(model.parameters(), lr=args.learning_rate)
    raid_features = any(
        cut.get("objective", "elimination") != "elimination" for _, cut in snapshots
    )
    raid_features |= initial is not None and initial["format"] == "warzone-self-play-policy-v2"
    width = inputs if args.entities or raid_features else 28
    args.out.mkdir(parents=True, exist_ok=True)
    prepare_started = monotonic()
    with tempfile.TemporaryDirectory(prefix=".features-", dir=args.out) as scratch:
        cached = [Path(scratch) / f"{i}.npz.zst" for i in range(len(paths))]
        battles, positions, prioritized, tactical_positions, layouts = 0, 0, 0, 0, set()
        inputs = [
            (
                path,
                target,
                overlay,
                args.priority_weight,
                opening,
                args.entities,
                args.policy_openings,
            )
            for path, target, overlay, opening in zip(
                paths, cached, overlays, opening_overlays, strict=True
            )
        ]
        with ProcessPoolExecutor(max_workers=args.jobs) as pool:
            for i, (count, maps, rows, priority_rows, pairs) in enumerate(
                pool.map(cache_shard, inputs), 1
            ):
                battles += count
                positions += rows
                prioritized += int(priority_rows)
                tactical_positions += int(pairs)
                layouts.update(maps)
                print(f"Loaded shard {i}/{len(paths)}", file=sys.stderr)
        if battles != expected or not layouts.isdisjoint(test_layouts):
            parser.error("Need a complete snapshot and distinct validation layouts")
        fit_started = monotonic()
        process = (
            subprocess.Popen(
                [args.cuda_fitter.resolve(), str(args.learning_rate)],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
            )
            if args.cuda_fitter
            else nullcontext()
        )
        with process as fitter:
            if fitter:
                params = [values.detach().numpy().ravel() for values in model.parameters()]
                parameters = np.concatenate(params).astype("<f4").tobytes()
                fitter.stdin.write(parameters)
            for epoch in range(1, args.epochs + 1):
                for i in rng.permutation(len(cached)):
                    raw = subprocess.check_output(["zstd", "-qdc", cached[i]])
                    with np.load(io.BytesIO(raw)) as shard:
                        data = (shard["x"], shard["y"], shard["lengths"])
                        weights = shard["weights"] if args.priority_weight else None
                        pairs = shard["pairs"] if args.tactical_pair_weight else None
                    del raw
                    order = rng.permutation(len(data[2]))
                    if fitter:
                        write_cuda_shard(fitter.stdin, data, order, weights)
                    else:
                        for x, y, indices, lengths, *batch_pairs in batches(
                            data, order, weights, pairs
                        ):
                            pair_indices = batch_pairs[0] if batch_pairs else None
                            loss = policy_loss(
                                model,
                                x,
                                y,
                                indices,
                                len(lengths),
                                pair_indices,
                                args.tactical_pair_weight,
                            )
                            optimizer.zero_grad()
                            loss.backward()
                            optimizer.step()
                if epoch in args.save_epochs:
                    if fitter:
                        fitter.stdin.write(np.zeros(2, dtype="<i4").tobytes())
                        fitter.stdin.flush()
                        load_cuda_weights(model, fitter.stdout.read(len(parameters)))
                    checkpoint = args.out / f"policy-epoch-{epoch:02d}.json"
                    write_json(checkpoint, policy_checkpoint(model, battles, width))
                print(f"Trained epoch {epoch}/{args.epochs}", file=sys.stderr)
            if fitter:
                fitter.stdin.close()
                trained = fitter.stdout.read()
                if fitter.wait():
                    raise RuntimeError("CUDA fitter did not produce complete policy weights")
                load_cuda_weights(model, trained)
        fit_seconds = monotonic() - fit_started
    report = {
        "policy_inputs": width,
        "parameters": neurons * (width + 2),
        "training_battles": battles,
        "training_positions": positions,
        "training_layouts": sorted(layouts),
        "validation_layouts": sorted(test_layouts),
        "epochs": args.epochs,
        "saved_epochs": sorted(set(args.save_epochs)),
        "seed": args.seed,
        "learning_rate": args.learning_rate,
        "initial_model_training_battles": initial["training_battles"] if initial else None,
        "initial_model_sha256": digest(args.initial_model) if args.initial_model else None,
        "source_battles": [cut["battles"] for _, cut in snapshots],
        "snapshot_sha256": [digest(path) for path, _ in snapshots],
        "validation_sha256": digest(args.validation),
        "reanalyzed": args.visit_overlays is not None,
        "priority_weight": args.priority_weight,
        "prioritized_positions": prioritized,
        "opening_overlays": args.opening_overlays is not None,
        "policy_openings": args.policy_openings,
        "tactical_pair_weight": args.tactical_pair_weight,
        "tactical_pair_positions": tactical_positions,
        "device": "cuda" if args.cuda_fitter else "cpu",
        "prepare_seconds": fit_started - prepare_started,
        "fit_seconds": fit_seconds,
        "validation": metrics(model, validation),
    }
    args.out.mkdir(parents=True, exist_ok=True)
    write_json(args.out / "policy.json", policy_checkpoint(model, battles, width))
    write_json(args.out / "training-report.json", report)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
