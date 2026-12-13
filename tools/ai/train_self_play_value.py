#!/usr/bin/env python3
"""Train a small self-play value network for the native MCTS arena."""

import argparse
import json
import subprocess
import sys
from concurrent.futures import ProcessPoolExecutor
from contextlib import ExitStack
from functools import partial
from itertools import repeat
from pathlib import Path

import numpy as np
import torch
from run_self_play import digest


def footprints(units):
    return np.array([u.get("footprint", [1, 1]) for u in units])


def distance_to_footprint(origin, center, size):
    left = center - size // 2
    right = left + size - 1
    return np.maximum(np.maximum(left - origin, origin - right), 0).max(axis=-1)


def contact_features(
    pair_distance,
    damage,
    friendly,
    enemy,
    health,
    speed,
    shot_range,
    reach,
    ability,
    power,
    headquarters,
    headquarters_hp_max,
    attackers,
    attack_turn,
):
    # Must agree with self_play_contact_features in the native leaf evaluator.
    in_reach = pair_distance <= reach[None, :, None]
    direct_range = pair_distance <= shot_range[None, :, None]
    gaps = np.maximum(pair_distance - reach[None, :, None], 0)
    moves = np.minimum(
        8, (gaps + np.maximum(speed, 1)[None, :, None] - 1) // np.maximum(speed, 1)[None, :, None]
    )
    moves = np.where((gaps > 0) & (speed[None, :, None] <= 0), 8, moves)
    columns = []
    for team, other in ((friendly, enemy), (enemy, friendly)):
        live_pairs = team[:, :, None] & other[:, None, :] & (damage > 0)
        safe = ~np.any(in_reach.transpose(0, 2, 1) & other[:, None, :], axis=2)
        engaged = live_pairs & direct_range
        direct_hits = damage * engaged
        volley = direct_hits.sum(axis=1)
        extra = (
            damage * live_pairs * in_reach * ~direct_range * (ability[None, :, None] == 10)
        ).max(axis=1)
        count = engaged.sum(axis=1)
        safe_damage = (direct_hits * safe[:, :, None]).sum(axis=1)
        target_hp = np.maximum(health, 1)
        can_kite = (
            engaged & ~in_reach.transpose(0, 2, 1) & (speed[None, :, None] >= speed[None, None, :])
        ).any(axis=1)
        columns.extend(
            (
                np.minimum(2, volley / target_hp).max(axis=1),
                np.minimum(2, (volley + extra) / target_hp).max(axis=1),
                ((volley < health) & (volley + extra >= health) & other).sum(axis=1) / 6,
                ((count >= 2) & (volley >= health) & other).sum(axis=1) / 6,
                np.minimum(2, safe_damage / target_hp).max(axis=1),
                (safe_damage > 0).sum(axis=1) / 6,
                (count >= 2).sum(axis=1) / 6,
                np.where(live_pairs, moves, 8).min(axis=(1, 2)) / 8,
                np.minimum(volley - direct_hits.max(axis=1), target_hp).max(axis=1) / 16,
                can_kite.sum(axis=1) / 6,
            )
        )
    if headquarters is None:
        return np.column_stack([*columns, *(np.zeros(len(health)) for _ in range(4))])
    defenders = np.where(attack_turn[:, None], enemy, friendly)
    safe = ~np.any(in_reach.transpose(0, 2, 1) & defenders[:, None, :], axis=2)
    wave = attackers & (health > 0) & (power > 0)
    active = health[:, headquarters] > 0
    hit = damage[:, headquarters]
    steps = moves[:, :, headquarters]
    hq_columns = (
        (hit * wave * safe * direct_range[:, :, headquarters]).sum(axis=1) / headquarters_hp_max,
        (hit * wave * in_reach[:, :, headquarters]).sum(axis=1) / headquarters_hp_max,
        np.where(wave, steps, 8).min(axis=1) / 8,
        (wave & (steps <= 1)).sum(axis=1) / 6,
    )
    return np.column_stack([*columns, *(active * c for c in hq_columns)])


UNIT_FIELDS = 16
UNIT_EMBEDDING = 16
UNIT_SLOTS = 16
VALUE_STATIC_WIDTH = 55
ENTITY_DATA_WIDTH = VALUE_STATIC_WIDTH + UNIT_SLOTS * (UNIT_FIELDS + 1)
OBJECTIVE_FIELDS = 2
GEOMETRY_FIELDS = 12


def unit_inputs(
    pair_range,
    damage,
    friendly,
    enemy,
    health,
    hp_max,
    attack,
    direct_range,
    effective_range,
    speed,
    heavy,
    ability,
    headquarters,
):
    own_masks = np.where(friendly[:, :, None], friendly[:, None, :], enemy[:, None, :])
    foe_masks = np.where(friendly[:, :, None], enemy[:, None, :], friendly[:, None, :])
    own_masks &= ~np.eye(len(ability), dtype=bool)[None]
    role = np.where(friendly, 1, np.where(enemy, -1, 0))
    health_safe = np.maximum(health, 1)
    direct = pair_range <= direct_range[None, :, None]
    nominal = pair_range <= effective_range[None, :, None]
    incoming = damage.T * foe_masks
    columns = [
        role,
        health_safe / 16,
        health_safe / hp_max,
        np.broadcast_to(attack / 8, health.shape),
        np.broadcast_to(direct_range / 8, health.shape),
        np.broadcast_to(speed / 8, health.shape),
        *[np.broadcast_to(ability == code, health.shape) for code in (10, 11, 7)],
        np.broadcast_to(heavy, health.shape),
        np.minimum(np.where(foe_masks, pair_range, 24).min(axis=2), 24) / 24,
        np.minimum(np.where(own_masks, pair_range, 24).min(axis=2), 24) / 24,
        np.minimum(2, (incoming * direct.transpose(0, 2, 1)).sum(axis=2) / health_safe),
        np.minimum(
            2,
            (
                incoming * (nominal & ~direct).transpose(0, 2, 1) * (ability[None, None, :] == 10)
            ).max(axis=2)
            / health_safe,
        ),
        (direct & foe_masks).sum(axis=2) / 6,
        (nominal & foe_masks).sum(axis=2) / 6,
        np.minimum(pair_range[:, :, headquarters], 24) / 24
        if headquarters is not None
        else np.zeros_like(health),
    ]
    packed = np.zeros((len(role), UNIT_SLOTS, UNIT_FIELDS + 1), dtype=np.float32)
    for i, row in enumerate(np.stack(columns, axis=-1)):
        active = row[row[:, 0] != 0]
        if len(active) > UNIT_SLOTS:
            raise ValueError("Position has more living squads than the self-play input capacity")
        packed[i, : len(active)] = active
    return packed


class EntityValue(torch.nn.Module):
    """Share an encoder across troops, then aggregate each side independently."""

    def __init__(self, extra_fields=0, hidden_width=32):
        super().__init__()
        self.units = torch.nn.Linear(UNIT_FIELDS, UNIT_EMBEDDING)
        width = VALUE_STATIC_WIDTH + 4 * UNIT_EMBEDDING + extra_fields
        self.head = torch.nn.Sequential(
            torch.nn.Linear(width, hidden_width),
            torch.nn.ReLU(),
            torch.nn.Linear(hidden_width, 3),
        )

    def forward(self, features):
        squads = features[:, VALUE_STATIC_WIDTH:ENTITY_DATA_WIDTH]
        shape = squads.reshape(-1, UNIT_SLOTS, UNIT_FIELDS + 1)
        active = shape[..., :1]
        encoded = self.units(shape[..., 1:]).relu()
        pools = []
        for sign in (1, -1):
            eligible = active == sign
            group = encoded * eligible
            pools.extend(
                (
                    group.sum(dim=1) / eligible.sum(dim=1).clamp(min=1),
                    group.amax(dim=1),
                )
            )
        return self.head(
            torch.cat(
                [features[:, :VALUE_STATIC_WIDTH], *pools, features[:, ENTITY_DATA_WIDTH:]], dim=1
            )
        )


def sample_indices(plies):
    return np.linspace(0, plies - 1, min(plies, 6)).astype(int)


def encode(game, contact=False, entities=False, objective=False):
    steps = game["decisions"]
    chosen = sample_indices(len(steps))
    count = len(chosen)
    units = game["units"]
    state = np.array([steps[i]["units"] for i in chosen], dtype=np.float32)
    attack_turn = np.array([steps[i]["side"] == "attack" for i in chosen])
    attacker = np.array([u["attacker"] for u in units])
    defender = np.array([u["defender"] for u in units])
    friendly = np.where(attack_turn[:, None], attacker, defender) & (state[..., 2] > 0)
    enemy = np.where(attack_turn[:, None], defender, attacker) & (state[..., 2] > 0)
    power = np.array([u["attack"] for u in units], dtype=np.float32)
    speed = np.array([u["speed"] for u in units], dtype=np.float32)
    shot_range = np.array([u["distance"] for u in units], dtype=np.float32)
    ability = np.array([u["ability"] for u in units])
    heavy = np.array([u["heavy"] for u in units])
    effective_range = np.where(ability == 10, speed + 1, shot_range)
    health = state[..., 2]
    health_ratio = health / np.maximum(1, [u["hp_max"] for u in units])
    material = (health + 0.75 * (power + effective_range)) * (0.25 + 0.75 * health_ratio)
    pair_distance = distance_to_footprint(
        state[:, :, None, :2], state[:, None, :, :2], footprints(units)
    )
    troop = np.array([u["kind"] == "unit" for u in units])
    damage = power[:, None] * np.where(
        (ability[:, None] == 11) & troop[None, :] & ~heavy[None, :], 2, 1
    )
    reduced = troop[:, None] & ~heavy[:, None] & troop[None, :] & (ability[None, :] == 7)
    damage = np.where(reduced, np.ceil(damage / 2), damage)
    columns = [attack_turn.astype(float)]
    material_by_side = []
    for team, other in ((friendly, enemy), (enemy, friendly)):
        live = np.sum(team, axis=1)
        total_material = np.sum(material * team, axis=1)
        material_by_side.append(total_material)
        shots = (pair_distance <= shot_range[None, :, None]) & team[:, :, None] & other[:, None, :]
        possible = (
            (pair_distance <= effective_range[None, :, None]) & team[:, :, None] & other[:, None, :]
        )
        volley = np.sum(shots * damage[None, :, :], axis=1)
        threatened = (volley >= health) & other
        distance = np.where(team[:, :, None] & other[:, None, :], pair_distance, 128)
        columns.extend(
            [
                live / 6,
                np.sum(health * team, axis=1) / 32,
                np.sum(health_ratio * team, axis=1) / 6,
                total_material / 48,
                np.sum(power * team, axis=1) / 25,
                np.sum(effective_range * team, axis=1) / 24,
                np.sum(speed * team, axis=1) / 24,
                np.sum(heavy * team, axis=1) / 6,
                np.sum((ability == 10) * team, axis=1) / 6,
                np.sum(np.any(shots, axis=2), axis=1) / 6,
                np.sum(np.any(possible, axis=2), axis=1) / 6,
                np.sum(threatened, axis=1) / 6,
                np.minimum(np.min(distance, axis=(1, 2)), 24) / 24,
            ]
        )
    # Same material estimate as the arena, for the validation baseline.
    our_material, their_material = material_by_side
    material_prediction = (
        0.9 * (our_material - their_material) / np.maximum(our_material + their_material, 1)
    )
    headquarters = next((i for i, unit in enumerate(units) if unit["id"] == 1000), None)
    context = np.zeros((4, count))
    if headquarters is not None:
        living_attackers = attacker & (health > 0)
        active = health[:, headquarters] > 0
        max_hp = max(units[headquarters]["hp_max"], 1)
        gap = pair_distance[:, :, headquarters]
        context[0] = active
        context[1] = np.clip(health[:, headquarters] / max_hp, 0, 1)
        context[2] = active * np.minimum(np.where(living_attackers, gap, 24).min(axis=1), 24) / 24
        volley = np.sum((gap <= shot_range) * living_attackers * damage[:, headquarters], axis=1)
        context[3] = active * np.minimum(1, volley / max_hp)
        sign = np.where(attack_turn, 1, -1)
        material_prediction = np.clip(
            material_prediction + sign * active * 0.25 * (1 - context[1]), -0.99, 0.99
        )
    columns.extend(context)
    labels = np.where(attack_turn, game["attacker_value"], -game["attacker_value"]).astype(np.int64)
    matrix = np.column_stack(columns)
    if contact or entities or objective:
        extras = contact_features(
            pair_distance,
            damage,
            friendly,
            enemy,
            health,
            speed,
            shot_range,
            effective_range,
            ability,
            power,
            headquarters,
            max(units[headquarters]["hp_max"], 1) if headquarters is not None else 1,
            attacker,
            attack_turn,
        )
        matrix = np.column_stack((matrix, extras))
    if entities or objective:
        extras = unit_inputs(
            pair_distance,
            damage,
            friendly,
            enemy,
            health,
            np.maximum(1, [u["hp_max"] for u in units]),
            power,
            shot_range,
            effective_range,
            speed,
            heavy,
            ability,
            headquarters,
        )
        matrix = np.column_stack((matrix, extras.reshape(len(matrix), -1)))
    if objective:
        flags = (game["objective"] == "raid", game["objective"] == "headquarters")
        matrix = np.column_stack((matrix, np.broadcast_to(flags, (len(matrix), OBJECTIVE_FIELDS))))
    return matrix.astype(np.float32), labels, material_prediction


def record(
    features, game, contact=False, entities=False, objective=False, ply_discount=None, geometry=None
):
    if game.get("objective") == "pvp" and game.get("result") not in ("win", "lose"):
        return
    if game["attacker_value"] is not None:
        x, y, material = encode(game, contact, entities, objective)
        if geometry is not None:
            if [p["ply"] for p in geometry] != sample_indices(len(game["decisions"])).tolist() or [
                p["target"] for p in geometry
            ] != y.tolist():
                raise ValueError("Native geometry does not match the sampled positions")
            extras = np.asarray([p["geometry"] for p in geometry], dtype=np.float32)
            if extras.shape != (len(y), GEOMETRY_FIELDS) or not np.isfinite(extras).all():
                raise ValueError("Invalid native geometry inputs")
            x = np.column_stack((x, extras))
        row = (game["battle_number"], x, y, material)
        if ply_discount is not None:
            plies = len(game["decisions"])
            weights = np.power(ply_discount, plies - sample_indices(plies)).astype(np.float32)
            row = (*row, weights)
        features.append(row)


def join(examples):
    return tuple(
        np.concatenate([row[column] for row in examples]) for column in range(1, len(examples[0]))
    )


def load_games(
    lines,
    target,
    layout,
    contact=False,
    entities=False,
    objective=False,
    ply_discount=None,
    geometry_lines=None,
):
    total = 0
    pairs = (
        zip(lines, geometry_lines, strict=True)
        if geometry_lines is not None
        else zip(lines, repeat(None))
    )
    for line, extra in pairs:
        game = json.loads(line)
        if (
            game["format"] not in ("warzone-self-play-v1", "warzone-self-play-v2")
            or game["objective"] not in ("elimination", "raid", "headquarters")
            or game["simulation_budgets"]["attack"] != game["simulation_budgets"]["defence"]
        ):
            raise ValueError("Expected symmetric self-play data")
        total += 1
        layout.add(game["layout"])
        geometry = None
        if extra is not None:
            decoded = json.loads(extra)
            if any(
                decoded[k] != game[k] for k in ("battle_number", "variation", "layout", "objective")
            ):
                raise ValueError("Native geometry does not match the recorded battle")
            geometry = decoded["positions"]
        record(target, game, contact, entities, objective, ply_discount, geometry)
    return total


def replay_source(stack, path):
    if path.suffix != ".zst":
        return stack.enter_context(path.open("rb")), None
    decoder = stack.enter_context(subprocess.Popen(["zstd", "-qdc", path], stdout=subprocess.PIPE))
    return stack.enter_context(decoder.stdout), decoder


def load_source(task, contact, entities, objective, ply_discount, native):
    path, seed = task
    examples, layouts = [], set()
    with ExitStack() as stack:
        source, decoder = replay_source(stack, path)
        geometry = None
        processes = [decoder]
        if native is not None:
            arena, pack, value, policy = native
            replay, replay_decoder = replay_source(stack, path)
            process = stack.enter_context(
                subprocess.Popen(
                    [arena, "--reanalyze", pack, str(seed), "1", value, policy, "--value-geometry"],
                    stdin=replay,
                    stdout=subprocess.PIPE,
                )
            )
            geometry = stack.enter_context(process.stdout)
            processes.extend((process, replay_decoder))
        count = load_games(
            source,
            examples,
            layouts,
            contact,
            entities,
            objective,
            ply_discount,
            geometry,
        )
        for process in processes:
            if process is not None and process.wait():
                raise RuntimeError(f"Failed to replay or decompress {path}")
    return count, examples, layouts


def load_shard(task, **options):
    count, examples, layouts = load_source(task, **options)
    return count, len(examples), join(examples) if examples else None, layouts


def load_fork_pairs(path, snapshot, cut, train_layouts):
    manifest = json.loads((snapshot.parent.parent / "run.json").read_text())
    features, outcomes = [], []
    excluded = 0
    with ExitStack() as stack:
        decoder = None
        if path.suffix == ".zst":
            decoder = stack.enter_context(
                subprocess.Popen(["zstd", "-qdc", path], stdout=subprocess.PIPE)
            )
            stream = decoder.stdout
        else:
            stream = stack.enter_context(path.open("rb"))
        numbers = range(cut["first_battle"], cut["last_battle"] + 1)
        for number, line in zip(numbers, stream, strict=True):
            game = json.loads(line)
            if (
                game["format"] != "warzone-value-forks-v1"
                or game["battle_number"] != number
                or game["objective"] != cut["objective"]
                or game["seed"] != manifest["seed"]
                or game["suite"] != manifest["suite"]
                or game["layout"] not in train_layouts
            ):
                raise ValueError("Fork outcomes do not match the training snapshot")
            for position in game["positions"]:
                pair = [position["chosen"], position["safe"]]
                if any(b["terminal_at_fork"] or b["termination"] == "turn_limit" for b in pair):
                    excluded += 1
                    continue
                x = np.asarray([b["features"] for b in pair], dtype=np.float32)
                labels = [b["attacker_value"] for b in pair]
                if (
                    x.shape != (2, 31)
                    or not np.isfinite(x).all()
                    or not np.all(x[:, 0] == 1)
                    or any(label not in (-1, 0, 1) for label in labels)
                ):
                    raise ValueError("Invalid value features or result after the defender's move")
                features.append(x)
                outcomes.append(labels)
        if decoder is not None and decoder.wait():
            raise ValueError(f"Failed to decompress {path}")
    if not outcomes:
        raise ValueError("No completed, nonterminal training pairs")
    return np.stack(features), np.asarray(outcomes, dtype=np.int64), excluded


def load_endgames(path):
    features, exact, played = [], [], []
    families = set()
    with ExitStack() as stack:
        source, decoder = replay_source(stack, path)
        for line in source:
            game = json.loads(line)
            if game["format"] != "warzone-duel-labels-v1":
                raise ValueError("Expected native duel labels")
            families.add(game["family"])
            teacher = game["teacher_attack_value"]
            if teacher is None:
                continue
            if teacher not in (-1, 0, 1):
                raise ValueError("Invalid teacher outcome")
            for row in game["positions"]:
                units = np.asarray(row["units"], dtype=np.float32)
                side, label = row["side"], row["exact"]
                if (
                    units.shape != (2, UNIT_FIELDS + 1)
                    or units[:, 0].tolist() != [1, -1]
                    or len(row["features"]) != VALUE_STATIC_WIDTH
                    or len(row["geometry"]) != GEOMETRY_FIELDS
                    or side not in ("attack", "defence")
                    or row["features"][0] != (side == "attack")
                    or label not in (-1, 0, 1)
                ):
                    raise ValueError("Invalid native endgame row")
                padded = np.zeros((UNIT_SLOTS, UNIT_FIELDS + 1), dtype=np.float32)
                padded[: len(units)] = units
                features.append(np.concatenate((row["features"], padded.ravel(), row["geometry"])))
                exact.append(label)
                played.append(teacher if side == "attack" else -teacher)
        if decoder is not None and decoder.wait():
            raise RuntimeError(f"Failed to decompress {path}")
    x = np.asarray(features, dtype=np.float32)
    if not len(x) or not np.isfinite(x).all():
        raise ValueError("Missing or nonfinite endgame inputs")
    return x, np.asarray(exact, dtype=np.int64), np.asarray(played, dtype=np.int64), families


def endgame_metrics(model, x, labels):
    with torch.no_grad():
        probabilities = model(torch.from_numpy(x)).softmax(dim=1).numpy()
    choice = probabilities.argmax(axis=1) - 1
    estimates = probabilities[:, 2] - probabilities[:, 0]
    return {
        "positions": len(labels),
        "accuracy": float(np.mean(choice == labels)),
        "mse": float(np.mean((estimates - labels) ** 2)),
        "by_result": {
            name: {
                "positions": int((labels == outcome).sum()),
                "correct_class": int(((labels == outcome) & (choice == labels)).sum()),
                "mean_value": float(estimates[labels == outcome].mean())
                if (labels == outcome).any()
                else None,
            }
            for outcome, name in ((-1, "loss"), (0, "draw"), (1, "win"))
        },
    }


def train(
    features,
    epochs,
    seed,
    learning_rate,
    initial,
    *,
    shuffle_seed=None,
    discounts=None,
    hidden_width=32,
):
    x, y = features[:2]
    xt, yt = torch.from_numpy(x), torch.from_numpy(y + 1)
    if discounts is not None:
        weights = torch.from_numpy(discounts)
        yt = torch.nn.functional.one_hot(yt, num_classes=3) * weights[:, None]
        yt[:, 1] += 1 - weights
    torch.manual_seed(seed)
    torch.set_num_threads(1)
    if x.shape[1] in (
        ENTITY_DATA_WIDTH,
        ENTITY_DATA_WIDTH + OBJECTIVE_FIELDS,
        ENTITY_DATA_WIDTH + GEOMETRY_FIELDS,
    ):
        model = EntityValue(extra_fields=x.shape[1] - ENTITY_DATA_WIDTH, hidden_width=hidden_width)
    else:
        model = torch.nn.Sequential(
            torch.nn.Linear(x.shape[1], hidden_width),
            torch.nn.ReLU(),
            torch.nn.Linear(hidden_width, 3),
        )
    head = model.head if isinstance(model, EntityValue) else model
    if initial is not None:
        hidden = initial["hidden"]
        width = head[0].in_features
        if (
            initial["format"]
            not in (
                "warzone-self-play-value-v1",
                "warzone-self-play-value-v2",
                "warzone-self-play-value-v4",
                "warzone-self-play-value-v5",
                "warzone-self-play-value-v6",
                "warzone-self-play-value-v7",
            )
            or len(hidden[0]["weights"]) > width
            or len(hidden) > hidden_width
            or initial.get("unit_encoder")
            and not isinstance(model, EntityValue)
        ):
            raise ValueError("Expected a compatible self-play value checkpoint")
        with torch.no_grad():
            weights = torch.tensor([neuron["weights"] for neuron in hidden])
            old = len(hidden)
            head[0].weight[:old].copy_(
                torch.nn.functional.pad(weights, (0, width - weights.shape[1]))
            )
            head[0].bias[:old].copy_(torch.tensor([neuron["bias"] for neuron in hidden]))
            head[2].weight[:, :old].copy_(torch.tensor([neuron["output"] for neuron in hidden]).T)
            # Preserve the initial value while allowing the new neurons to learn.
            head[2].weight[:, old:].zero_()
            head[2].bias.copy_(torch.tensor(initial["output_bias"]))
            if encoder := initial.get("unit_encoder"):
                model.units.weight.copy_(torch.tensor([neuron["weights"] for neuron in encoder]))
                model.units.bias.copy_(torch.tensor([neuron["bias"] for neuron in encoder]))
    optimizer = torch.optim.Adam(model.parameters(), lr=learning_rate)
    generator = None if shuffle_seed is None else torch.Generator().manual_seed(shuffle_seed)
    for _ in range(epochs):
        for batch in torch.randperm(len(yt), generator=generator).split(256):
            loss = torch.nn.functional.cross_entropy(model(xt[batch]), yt[batch])
            optimizer.zero_grad()
            loss.backward()
            optimizer.step()
    return model


def metrics(model, examples):
    x, y, material, *discounts = join(examples)
    with torch.no_grad():
        probabilities = torch.softmax(model(torch.from_numpy(x)), dim=1).numpy()
    value = probabilities[:, 2] - probabilities[:, 0]
    report = {
        "labeled_battles": len(examples),
        "positions": len(y),
        "network_mse": float(np.mean((value - y) ** 2)),
        "material_mse": float(np.mean((material - y) ** 2)),
    }
    if discounts:
        report["network_discounted_mse"] = float(np.mean((value - y * discounts[0]) ** 2))
    return report


def write_json(path, data):
    with path.open("x", encoding="utf-8") as output:
        json.dump(data, output, indent=2, allow_nan=False)
        output.write("\n")


def value_checkpoint(model, battles, version, width, initial, ply_discount=None):
    network = model.head if isinstance(model, EntityValue) else model
    hidden, head = network[0], network[2]
    checkpoint = {
        "format": f"warzone-self-play-value-v{version}",
        "training_battles": battles,
        "hidden": [
            {"weights": w[:width].tolist(), "bias": bias, "output": out.tolist()}
            for w, bias, out in zip(
                hidden.weight.detach(),
                hidden.bias.detach().tolist(),
                head.weight.detach().T,
                strict=True,
            )
        ],
        "output_bias": head.bias.detach().tolist(),
    }
    if isinstance(model, EntityValue):
        checkpoint["unit_encoder"] = [
            {"weights": weights.tolist(), "bias": bias}
            for weights, bias in zip(
                model.units.weight.detach(), model.units.bias.detach().tolist(), strict=True
            )
        ]
    if initial and "reply_threat" in initial:
        checkpoint["reply_threat"] = initial["reply_threat"]
    if ply_discount is not None:
        checkpoint["ply_discount"] = ply_discount
    return checkpoint


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--snapshot", required=True, type=Path, action="append")
    parser.add_argument("--validation", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--epochs", type=int, default=15)
    parser.add_argument(
        "--hidden-width",
        type=int,
        choices=range(1, 129),
        metavar="1..128",
        help="Hidden layer width, defaulting to the initial checkpoint or 32",
    )
    parser.add_argument("--seed", type=int, default=17)
    parser.add_argument(
        "--shuffle-seed", type=int, help="Use the same batches across architectures"
    )
    parser.add_argument(
        "--ply-discount", type=float, help="Downweight decisive results per remaining ply"
    )
    parser.add_argument("--initial-model", type=Path)
    parser.add_argument("--learning-rate", type=float, default=0.003)
    parser.add_argument("--jobs", type=int, default=1, help="Number of shard readers")
    parser.add_argument(
        "--fork-outcomes",
        type=Path,
        help="Paired continuation results from --reanalyze --value-forks for this snapshot",
    )
    parser.add_argument(
        "--chosen-only",
        action="store_true",
        help="Matched control: use the incumbent's branch for both slots in each pair",
    )
    parser.add_argument(
        "--entity-value", action="store_true", help="Use v5 with a shared encoder for every squad"
    )
    parser.add_argument(
        "--objective-value", action="store_true", help="Use v6 with squads and the battle objective"
    )
    parser.add_argument(
        "--geometry-value", action="store_true", help="Use v7 with native movement inputs"
    )
    parser.add_argument("--arena", type=Path, default=Path("target/release/examples/ai_arena"))
    parser.add_argument("--pack", type=Path, default=Path("assets/pack"))
    parser.add_argument(
        "--geometry-policy", type=Path, help="Policy checkpoint required by native replay"
    )
    parser.add_argument(
        "--validation-seed", type=int, help="Recorded seed of the geometry validation games"
    )
    parser.add_argument(
        "--endgame-data", type=Path, help="Mix native duel rows into one eighth of training"
    )
    parser.add_argument("--endgame-label", choices=("exact", "played"), default="exact")
    parser.add_argument("--endgame-validation", type=Path, help="Other layouts with exact outcomes")
    parser.add_argument("--contact", action="store_true", help="Use v4 crossfire and timing inputs")
    args = parser.parse_args()
    if args.geometry_value and (args.contact or args.objective_value):
        parser.error("Choose one input format when using --geometry-value")
    if args.geometry_value and (
        args.geometry_policy is None
        or args.initial_model is None
        or args.validation_seed is None
        or args.validation_seed < 0
    ):
        parser.error(
            "Geometry needs --geometry-policy, --initial-model and a nonnegative --validation-seed"
        )
    if (args.endgame_data or args.endgame_validation) and (
        not args.endgame_data
        or not args.endgame_validation
        or not args.geometry_value
        or args.ply_discount is not None
    ):
        parser.error("Use both endgame files with --geometry-value and undiscounted targets")
    if args.endgame_label == "played" and not args.endgame_data:
        parser.error("--endgame-label played requires --endgame-data")
    if args.ply_discount is not None and not 0 < args.ply_discount <= 1:
        parser.error("Use a ply discount in (0, 1].")
    if args.fork_outcomes and (
        args.contact
        or args.entity_value
        or args.objective_value
        or args.geometry_value
        or args.ply_discount is not None
    ):
        parser.error("Legacy --value-forks require the original value inputs and targets")
    if (
        args.chosen_only
        and not args.fork_outcomes
        or args.fork_outcomes
        and len(args.snapshot) != 1
    ):
        parser.error(
            "Fork training requires one snapshot; --chosen-only also requires --fork-outcomes"
        )
    if args.epochs < 1 or args.jobs < 1 or args.seed < 0 or not 0 < args.learning_rate < 1:
        parser.error(
            "Use positive epochs and jobs, a nonnegative seed and a learning rate in (0, 1)"
        )
    if args.shuffle_seed is not None and args.shuffle_seed < 0:
        parser.error("Use a nonnegative shuffle seed")
    snapshots = [(path, json.loads(path.read_text())) for path in args.snapshot]
    if any(cut["format"] != "warzone-self-play-snapshot-v1" for _, cut in snapshots):
        parser.error("Use self-play snapshots from run_self_play.py")
    expected = sum(cut["battles"] for _, cut in snapshots)
    train_chunks = []
    train_layouts = set()
    battles = 0
    labeled_battles = 0
    native = None
    pack_hash = None
    if args.geometry_value:
        native = (args.arena, args.pack, args.initial_model, args.geometry_policy)
        pack_hash = digest(args.pack / "scene.json")
    options = dict(
        contact=args.contact,
        entities=args.entity_value or args.geometry_value,
        objective=args.objective_value,
        ply_discount=args.ply_discount,
        native=native,
    )
    tasks = []
    for path, cut in snapshots:
        root = path.parent.parent
        seed = None
        if native:
            manifest = json.loads((root / "run.json").read_text())
            if manifest["pack_sha256"] != pack_hash:
                parser.error(f"Asset pack differs from the one recorded for {path}")
            seed = manifest["seed"]
        tasks.extend((root / shard, seed) for shard in cut["shards"])
    with ProcessPoolExecutor(max_workers=args.jobs) as pool:
        for count, labeled, features, layouts in pool.map(
            partial(load_shard, **options),
            tasks,
        ):
            battles += count
            labeled_battles += labeled
            if features is not None:
                train_chunks.append(features)
            train_layouts.update(layouts)
            if battles % 10_000 == 0:
                print(f"Loaded {battles}/{expected} battles", file=sys.stderr)
    _, validation, validation_layouts = load_source(
        (args.validation, args.validation_seed), **options
    )
    if battles != expected or not train_chunks or not validation:
        parser.error("Incomplete or empty self-play data")
    if not train_layouts.isdisjoint(validation_layouts):
        parser.error("Use different layouts for training and validation")
    initial = json.loads(args.initial_model.read_text()) if args.initial_model else None
    hidden_width = args.hidden_width or (len(initial["hidden"]) if initial else 32)
    train_features = tuple(np.concatenate([chunk[i] for chunk in train_chunks]) for i in (0, 1))
    discounts = (
        np.concatenate([chunk[3] for chunk in train_chunks])
        if args.ply_discount is not None
        else None
    )
    train_chunks.clear()
    fork_report = None
    if args.fork_outcomes:
        fx, fy, excluded = load_fork_pairs(args.fork_outcomes, *snapshots[0], train_layouts)
        x, y = train_features
        # Allocate one quarter of the training rows to the forks. Cycle through
        # shuffled pairs to give both arms equal weight, also in the control.
        pair_count = max(1, len(y) // 6)
        order = np.resize(np.random.default_rng(args.seed).permutation(len(fy)), pair_count)
        arms = [0, 0] if args.chosen_only else [0, 1]
        fork_x = fx[order][:, arms].reshape(-1, x.shape[1])
        fork_y = fy[order][:, arms].ravel()
        train_features = (np.concatenate((x, fork_x)), np.concatenate((y, fork_y)))
        fork_report = {
            "completed_pairs": len(fy),
            "excluded_pairs": excluded,
            "chosen_only": args.chosen_only,
            "anchor_positions": len(y),
            "fork_rows": len(fork_y),
            "safe_branch_better_for_defence": int(np.sum(fy[:, 1] < fy[:, 0])),
            "same_outcome": int(np.sum(fy[:, 1] == fy[:, 0])),
            "chosen_branch_better_for_defence": int(np.sum(fy[:, 1] > fy[:, 0])),
        }
    endgames = None
    if args.endgame_data:
        x, exact, played, families = load_endgames(args.endgame_data)
        validation_x, validation_exact, _, validation_families = load_endgames(
            args.endgame_validation
        )
        if not families.isdisjoint(validation_families):
            parser.error("Use distinct training and validation endgame layouts")
        source_x, source_y = train_features
        draws = max(1, len(source_y) // 7)
        rng = np.random.default_rng(args.seed)
        disputed = np.flatnonzero(exact != played)
        agreed = np.flatnonzero(exact == played)
        # Both students see the same positions. Reserve a quarter of this
        # supplement for places where the two teachers give different labels.
        if len(disputed) and len(agreed):
            order = np.concatenate(
                (
                    np.resize(rng.permutation(disputed), draws // 4),
                    np.resize(rng.permutation(agreed), draws - draws // 4),
                )
            )
        else:
            order = np.resize(rng.permutation(len(x)), draws)
        y = exact if args.endgame_label == "exact" else played
        train_features = (
            np.concatenate((source_x, x[order])),
            np.concatenate((source_y, y[order])),
        )
        endgames = {
            "label": args.endgame_label,
            "anchor_positions": len(source_y),
            "available_positions": len(x),
            "mixed_positions": len(order),
            "mixed_label_disagreements": int(np.count_nonzero(exact[order] != played[order])),
            "source_sha256": digest(args.endgame_data),
            "validation_sha256": digest(args.endgame_validation),
        }
    model = train(
        train_features,
        args.epochs,
        args.seed,
        args.learning_rate,
        initial,
        shuffle_seed=args.shuffle_seed,
        discounts=discounts,
        hidden_width=hidden_width,
    )
    raid_features = any(
        cut.get("objective", "elimination") != "elimination" for _, cut in snapshots
    )
    raid_features |= initial is not None and initial["format"] == "warzone-self-play-value-v2"
    width = (
        model.head[0].in_features
        if args.entity_value or args.objective_value or args.geometry_value
        else train_features[0].shape[1]
        if args.contact
        else 31
        if raid_features
        else 27
    )
    version = (
        7
        if args.geometry_value
        else 6
        if args.objective_value
        else 5
        if args.entity_value
        else 4
        if args.contact
        else 2
        if raid_features
        else 1
    )
    checkpoint = value_checkpoint(model, battles, version, width, initial, args.ply_discount)
    report = {
        "training_battles": battles,
        "value_format": version,
        "training_targets": {
            name: int(np.count_nonzero(train_features[1] == outcome))
            for outcome, name in ((-1, "loss"), (0, "draw"), (1, "win"))
        },
        "labeled_training_battles": labeled_battles,
        "training_positions": len(train_features[1]),
        "training_layouts": sorted(train_layouts),
        "validation_layouts": sorted(validation_layouts),
        "epochs": args.epochs,
        "hidden_width": hidden_width,
        "seed": args.seed,
        "shuffle_seed": args.shuffle_seed,
        "ply_discount": args.ply_discount,
        "learning_rate": args.learning_rate,
        "initial_model_training_battles": initial["training_battles"] if initial else None,
        "initial_model_sha256": digest(args.initial_model) if args.initial_model else None,
        "source_battles": [cut["battles"] for _, cut in snapshots],
        "snapshot_sha256": [digest(path) for path, _ in snapshots],
        "validation_sha256": digest(args.validation),
        "validation": metrics(model, validation),
    }
    if fork_report:
        report["forks"] = fork_report
    if endgames:
        report["endgames"] = {
            **endgames,
            "validation": endgame_metrics(model, validation_x, validation_exact),
        }
    if native:
        report["geometry"] = {
            "fields": GEOMETRY_FIELDS,
            "arena_sha256": digest(args.arena),
            "pack_sha256": pack_hash,
            "policy_sha256": digest(args.geometry_policy),
            "validation_seed": args.validation_seed,
        }
    args.out.mkdir(parents=True, exist_ok=True)
    write_json(args.out / "value.json", checkpoint)
    write_json(args.out / "training-report.json", report)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
