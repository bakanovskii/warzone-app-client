"""Continue a spatial attacker on openings and native midgame samples.

Train a flat control and a hierarchical model with identical minibatches.
The direct-fire labels are supervision only, never part of a board input.
"""

import argparse
import gzip
import hashlib
import json
import random
import time
from pathlib import Path

import numpy as np
import torch
from torch.nn import functional as F

if __package__:
    from . import raid_attack_spatial as net
    from . import train_raid_attack_spatial as base
else:
    import raid_attack_spatial as net
    import train_raid_attack_spatial as base


def indices(raw, size):
    ids = np.asarray(raw)
    if ids.ndim != 1 or (ids.size and ids.dtype.kind != "i"):
        raise ValueError("Invalid fire index type")
    if np.any(ids < 0) or np.any(ids >= size) or np.unique(ids).size != ids.size:
        raise ValueError("Invalid fire indices")
    return ids.astype(np.int64)


def midgame(game, limit=12):
    rows = game["rows"]
    plies = [r["ply"] for r in rows]
    if (
        not plies
        or plies[0] != 0
        or plies != sorted(set(plies))
        or any(type(p) is not int or p % 2 or p >= game["plies"] for p in plies)
    ):
        raise ValueError("Invalid sampled attack plies")
    y = np.zeros(4, np.float32)
    stars = game["stars"]
    if game["stop"] == "terminal" and type(stars) is int and stars in range(4):
        y[stars] = 1
    elif game["stop"] not in ("turn_limit", "repetition") or stars is not None:
        raise ValueError("Bad midgame outcome")
    # Ply zero already occurs once in the opening archive.
    for i in np.linspace(1, len(rows) - 1, min(len(rows) - 1, limit), dtype=int):
        r = rows[i]
        x = net.encode(r["input"], tactical=True)
        a = x["command"]
        p = np.asarray(r["visits"])
        chosen = r["chosen"]
        if (
            p.shape != (len(a),)
            or p.dtype.kind != "i"
            or (p < 0).any()
            or p.sum() != 32
            or type(chosen) is not int
            or not 0 <= chosen < len(a)
        ):
            raise ValueError("Bad midgame search distribution")
        # A forced finish can override the search, even with zero visits.
        # Keep the executed order separate from the visit distribution.
        hit = indices(r["move_fire"], len(a))
        if (a[hit, 0] != 2).any():
            raise ValueError("Direct fire label on a non-move")
        origin = indices(r["origin_fire"], len(x["units"]))
        x["fire_label"] = np.where(a[:, 0] == 2, 0, -1).astype(np.float32)
        x["fire_label"][hit] = 1
        x["can_fire"] = np.isin(a[:, 1] - 1, origin)
        x["chosen"] = chosen
        yield x, p.astype(np.float32) / 32, y


def dataset(boards, labels, games):
    train = []
    test = {"opening": [], "midgame": []}
    index = {}
    with gzip.open(boards) as f, gzip.open(labels) as g:
        for b, label in zip(f, g, strict=True):
            board, record = json.loads(b), json.loads(label)
            family = board["family"]
            if family in index:
                raise ValueError("Duplicate opening")
            index[family] = board["index"]
            row = base.example(board, record)
            row[0]["tactical"] = net.motion.features(row[0])
            row[0]["chosen"] = record["games"][0]["chosen"]
            (test["opening"] if base.held(family) else train).append(row)
    seen = set()
    for path in sorted(games.glob("*.json.gz")):
        with gzip.open(path) as f:
            game = json.load(f)
        family = game["family"]
        if family in seen or family not in index or index[family] != game["index"]:
            raise ValueError("Duplicate or unmatched midgame")
        seen.add(family)
        (test["midgame"] if base.held(family) else train).extend(midgame(game))
    if not train or not all(test.values()) or all(base.held(f) for f in seen):
        raise ValueError("Need training and held families with both types of samples")
    return (
        train,
        test,
        dict(openings=len(index), games=len(seen), held_games=sum(map(base.held, seen))),
    )


def initialise(checkpoint, hierarchical):
    old = net.load(checkpoint)
    if old.hierarchical:
        raise ValueError("Expected a flat spatial checkpoint")
    if not hierarchical:
        return old
    model = net.SpatialAttack(hierarchical=True)
    state = {k: v for k, v in old.state_dict().items() if not k.startswith("policy.")}
    missing, extra = model.load_state_dict(state, strict=False)
    if extra or any(not k.startswith("policy.") for k in missing):
        raise ValueError("Incompatible spatial trunk")
    # Use the old scorer to initialise the existing part of the command inputs.
    with torch.no_grad():
        head = model.policy.command
        head[0].weight[:, : old.policy[0].in_features].copy_(old.policy[0].weight)
        head[0].bias.copy_(old.policy[0].bias)
        head[2].weight[:2].copy_(old.policy[2].weight.expand(2, -1))
        head[2].bias[:2].zero_()
    return model


def fire_loss(logits, rows):
    labels = np.full(tuple(logits.shape), -1, np.float32)
    for i, (x, p, _) in enumerate(rows):
        if "fire_label" in x:
            labels[i, : len(p)] = x["fire_label"]
    labels = torch.as_tensor(labels, device=logits.device)
    mask = labels >= 0
    loss = F.binary_cross_entropy_with_logits(logits, labels.clamp_min(0), reduction="none")
    per_position = (loss * mask).sum(1) / mask.sum(1).clamp_min(1)
    return per_position.sum() / mask.any(1).sum().clamp_min(1)


def decision_counts(x, policy, chosen):
    """Separate targeting from initiator choice, and unit choice from movement.

    A legal Shot on the same target can still produce a different Hyena move
    order. Target matches are diagnostics only. Keep the original root labels.
    """
    ids = torch.arange(len(policy), device=policy.device)
    kind, actor, target = x["command"][..., :3].unbind(-1)
    first = policy.argmax(1)
    expected = chosen.clamp_min(0)
    valid = (chosen >= 0) & x["legal"][ids, expected]
    shot = (kind == 3) & x["legal"]
    move = (kind == 2) & x["legal"]
    want_shot = valid & shot[ids, expected]
    want_move = valid & move[ids, expected]
    same_unit = actor == actor[ids, expected, None]
    same_target = target == target[ids, expected, None]
    best_move = policy.masked_fill(~move, -torch.inf).argmax(1)
    best_cell = policy.masked_fill(~(move & same_unit), -torch.inf).argmax(1)
    return torch.stack(
        [
            want_shot,
            want_shot & (first == chosen),
            want_shot & shot[ids, first] & same_target[ids, first],
            want_shot & ((shot & same_target).sum(1) > 1),
            want_move,
            want_move & (first == chosen),
            want_move & same_unit[ids, best_move],
            want_move & (best_cell == chosen),
        ]
    ).sum(1)


@torch.inference_mode()
def evaluate_orders(model, batches, device):
    model.eval()
    names = (
        "shots",
        "exact_shot",
        "shot_target",
        "multiple_initiators",
        "moves",
        "exact_move",
        "actor_given_move",
        "cell_given_actor_and_move",
    )
    counts = torch.zeros(len(names), dtype=torch.long, device=device)
    for rows in batches:
        x = net.batch([row[0] for row in rows], device)
        chosen = torch.tensor(
            [r[0]["chosen"] if r[0]["chosen"] is not None else -1 for r in rows], device=device
        )
        counts += decision_counts(x, model(x)["policy"], chosen)
    return dict(zip(names, counts.tolist(), strict=True))


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def fit(args):
    started = time.monotonic()
    torch.set_num_threads(1)
    if args.device == "cuda":
        torch.cuda.set_per_process_memory_fraction(0.35)
    args.output.mkdir(parents=True, exist_ok=False)
    sources = {k: digest(getattr(args, k)) for k in ("boards", "labels", "checkpoint")}
    sources["games"] = hashlib.sha256(
        "".join(digest(p) for p in sorted(args.games.glob("*.json.gz"))).encode()
    ).hexdigest()
    train, test, counts = dataset(args.boards, args.labels, args.games)
    metadata = dict(
        **counts,
        train=len(train),
        held={k: len(v) for k, v in test.items()},
        sources=sources,
        seed=args.seed,
        batch=args.batch,
        device=args.device,
    )
    print(json.dumps(metadata), flush=True)
    batches = base.buckets(train, args.batch)
    test = {k: base.buckets(v, args.batch) for k, v in test.items()}
    for hierarchical in (False, True):
        name = "motion" if hierarchical else "flat"
        schema = net.motion.SCHEMA if hierarchical else net.SCHEMA
        rng = random.Random(args.seed)
        torch.manual_seed(args.seed)
        model = initialise(args.checkpoint, hierarchical).to(args.device)
        opt = torch.optim.AdamW(model.parameters(), lr=7e-4)
        queue = batches.copy()
        for epoch in range(1, args.epochs + 1):
            model.train()
            rng.shuffle(queue)
            for items in queue:
                x, p, y = base.collate(items, args.device)
                out = model(x)
                loss = base.objective(base.per_board(out, p, y), p, y)
                if hierarchical:
                    loss = loss + 0.15 * fire_loss(out["fire"], items)
                opt.zero_grad(set_to_none=True)
                loss.backward()
                torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0, error_if_nonfinite=True)
                opt.step()
            metrics = {k: base.evaluate(model, b, args.device) for k, b in test.items()}
            if epoch == args.epochs:
                for phase, items in test.items():
                    metrics[phase]["orders"] = evaluate_orders(model, items, args.device)
            result = dict(
                name=name, epoch=epoch, elapsed=round(time.monotonic() - started, 2), **metrics
            )
            if args.device == "cuda":
                result["peak_mib"] = torch.cuda.max_memory_allocated() // 2**20
            print(json.dumps(result, allow_nan=False), flush=True)
            weights = {k: v.detach().cpu() for k, v in model.state_dict().items()}
            torch.save(
                dict(**metadata, schema=schema, epoch=epoch, model=weights),
                args.output / f"{name}-{epoch}.pt",
            )
            (args.output / f"{name}-{epoch}.json").write_text(
                json.dumps(dict(**metadata, **result), indent=2, allow_nan=False)
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("boards", "labels", "games", "checkpoint", "output"):
        parser.add_argument(key, type=Path)
    parser.add_argument("--device", choices=("cuda", "cpu"), default="cpu")
    parser.add_argument("--batch", type=int, default=24)
    parser.add_argument("--epochs", type=int, default=3)
    parser.add_argument("--seed", type=int, default=241230)
    args = parser.parse_args()
    if args.epochs < 1 or args.batch < 1:
        parser.error("Expected positive batch size and epoch count")
    fit(args)


if __name__ == "__main__":
    main()
