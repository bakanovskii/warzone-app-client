"""Fit opening priors and attacker star probabilities on matched native TRAIN archives."""

import argparse
import gzip
import hashlib
import json
import random
import time
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_spatial as net
else:
    import raid_attack_spatial as net


def held(family):
    digest = hashlib.sha256(("spatial24-v1:" + family).encode("ascii")).hexdigest()
    return int(digest[:8], 16) % 5 == 0


def example(board, record):
    if board["family"] != record["family"] or board["index"] != record["index"]:
        raise ValueError("Board and outcome identities differ")
    x = net.encode(board["input"])
    size = len(x["command"])
    if not size:
        raise ValueError("Opening training requires a legal menu")
    p = np.zeros(size, np.float32)
    y = np.zeros(4, np.float32)
    games = record["games"]
    if not games or len(set(g["defense"] for g in games)) != len(games):
        raise ValueError("Missing or repeated opponent")
    for g in games:
        if g["stop"] == "terminal":
            if type(g["stars"]) is not int or g["stars"] not in range(4):
                raise ValueError("Bad star count")
            y[g["stars"]] += 1
        elif g["stop"] not in ("turn_limit", "repetition") or g["stars"] is not None:
            raise ValueError("Invalid unfinished outcome")
        if g["ids"] is None:
            if any(g[k] is not None for k in ("visits", "legal", "chosen")):
                raise ValueError("Partial root")
            continue
        ids, visits = np.asarray(g["ids"]), np.asarray(g["visits"])
        if (
            type(g["legal"]) is not int
            or type(g["chosen"]) is not int
            or g["legal"] != size
            or ids.ndim != 1
            or ids.dtype.kind != "i"
            or visits.dtype.kind != "i"
            or ids.shape != visits.shape
            or not len(ids)
            or len(np.unique(ids)) != len(ids)
            or (ids < 0).any()
            or (ids >= size).any()
            or (visits < 0).any()
            or (visits > 32).any()
            or visits.sum() != 32
            or g["chosen"] not in ids
        ):
            raise ValueError("Bad search distribution")
        # The recorder keeps every visited action. Omitted negatives have zero mass.
        p[ids] += visits / visits.sum()
    return x, p / max(1, p.sum()), y / max(1, y.sum())


def read(boards, labels):
    seen = set()
    with gzip.open(boards, "rb") as f, gzip.open(labels, "rb") as g:
        for a, b in zip(f, g, strict=True):
            board, record = json.loads(a), json.loads(b)
            family = board["family"]
            if family in seen:
                raise ValueError("Repeated opening family")
            seen.add(family)
            yield family, example(board, record)


def collate(rows, device):
    x = net.batch([item[0] for item in rows], device)
    prob = np.zeros(tuple(x["legal"].shape), np.float32)
    for i, (_, p, _) in enumerate(rows):
        prob[i, : len(p)] = p
    return (
        x,
        torch.as_tensor(prob, device=device),
        torch.as_tensor(np.stack([z[2] for z in rows]), device=device),
    )


def per_board(out, p, y):
    policy = out["policy"]
    stars = out["stars"]
    highest = p.amax(1)
    leader = p.gather(1, policy.argmax(1, keepdim=True)).squeeze(1) == highest
    # Equal scores occur frequently when a control omits coordinates.
    # Average credit across ties so menu order cannot break the tie for us.
    tied = policy.amax(1, keepdim=True) - policy <= 1e-5
    fair = (tied & (p == highest[:, None])).sum(1) / tied.sum(1)
    log = stars.log_softmax(-1)
    return dict(
        policy_ce=-(p * policy.log_softmax(-1)).sum(1),
        top1=leader.float(),
        top1_tie_adjusted=fair,
        star_ce=-(y * log).sum(1),
        win_brier=(log[:, 0].exp() - y[:, 0]).square(),
    )


def objective(metrics, p, y):
    return metrics["policy_ce"].sum() / p.sum().clamp_min(1) + metrics[
        "star_ce"
    ].sum() / y.sum().clamp_min(1)


@torch.inference_mode()
def evaluate(model, batches, device):
    model.eval()
    sums = {}
    for rows in batches:
        x, p, y = collate(rows, device)
        metrics = per_board(model(x), p, y)
        for key, z in metrics.items():
            mask = (p if key in ("policy_ce", "top1", "top1_tie_adjusted") else y).sum(1) > 0
            sums[key] = sums.get(key, 0) + torch.stack([(z * mask).sum(), mask.sum()])
    result = {}
    for name, pair in sums.items():
        total, count = pair.tolist()
        result[name] = total / count if count else None
        result[name + "_n"] = int(count)
    return result


def buckets(rows, size):
    ordered = sorted(rows, key=lambda r: (len(r[0]["units"]) // 48, len(r[0]["command"])))
    return [ordered[i : i + size] for i in range(0, len(rows), size)]


def fit(args):
    started = time.monotonic()
    torch.set_num_threads(1)
    if args.device == "cuda":
        torch.cuda.set_per_process_memory_fraction(0.35)
    torch.manual_seed(args.seed)
    rng = random.Random(args.seed)
    train = []
    test = []
    hashes = {
        k: hashlib.sha256(getattr(args, k).read_bytes()).hexdigest() for k in ("boards", "labels")
    }
    for family, row in read(args.boards, args.labels):
        (test if held(family) else train).append(row)
    if not train or not test:
        raise ValueError("Both training and evaluation families are required")
    train_b = buckets(train, args.batch)
    test_b = buckets(test, args.batch)
    model = net.SpatialAttack().to(args.device)
    opt = torch.optim.AdamW(model.parameters(), lr=1e-3)
    args.output.mkdir(parents=True, exist_ok=False)
    metadata = dict(
        schema=net.SCHEMA,
        seed=args.seed,
        train=len(train),
        held=len(test),
        sources=hashes,
        batch=args.batch,
        device=args.device,
        parameters=sum(p.numel() for p in model.parameters()),
    )
    print(json.dumps(metadata), flush=True)
    records = []
    for epoch in range(args.epochs + 1):
        if epoch:
            model.train()
            rng.shuffle(train_b)
            for items in train_b:
                x, p, y = collate(items, args.device)
                loss = objective(per_board(model(x), p, y), p, y)
                opt.zero_grad(set_to_none=True)
                loss.backward()
                torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0, error_if_nonfinite=True)
                opt.step()
        scores = evaluate(model, test_b, args.device)
        result = dict(epoch=epoch, elapsed=round(time.monotonic() - started, 2), **scores)
        records.append(result)
        print(json.dumps(result, allow_nan=False), flush=True)
        weights = {k: v.detach().cpu() for k, v in model.state_dict().items()}
        torch.save(dict(**metadata, epoch=epoch, model=weights), args.output / f"epoch-{epoch}.pt")
        if args.device == "cuda":
            result["peak_mib"] = torch.cuda.max_memory_allocated() // 2**20
        (args.output / "metrics.json").write_text(
            json.dumps(dict(**metadata, epochs=records), indent=2, allow_nan=False)
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("boards", type=Path)
    parser.add_argument("labels", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cpu")
    parser.add_argument("--batch", type=int, default=24)
    parser.add_argument("--epochs", type=int, default=4)
    parser.add_argument("--seed", type=int, default=241227)
    args = parser.parse_args()
    if args.epochs < 1 or args.batch < 1:
        parser.error("Expected positive batch size and epoch count")
    fit(args)


if __name__ == "__main__":
    main()
