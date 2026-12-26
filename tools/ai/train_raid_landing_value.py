"""Fit an opening star distribution on family-disjoint native games."""

import argparse
import gzip
import json
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_landing_value as net
    from .train_raid_attack_spatial import held
else:
    import raid_landing_value as net
    from train_raid_attack_spatial import held


def distribution(games):
    """Use one sample per board, ignoring unfinished raids without relabeling them."""
    if not games or len({g["defense"] for g in games}) != len(games):
        raise ValueError("Missing or repeated opponent")
    counts = np.zeros(4, np.float32)
    for game in games:
        score = game["stars"]
        if game["stop"] == "terminal":
            if type(score) is not int or not 0 <= score <= 3:
                raise ValueError("Invalid raid outcome")
            counts[score] += 1
        elif game["stop"] not in ("turn_limit", "repetition") or score is not None:
            raise ValueError("Invalid incomplete game")
    return counts / counts.sum() if counts.sum() else None


def samples(boards, labels, excluded):
    seen = set()
    for b, y in zip(boards, labels, strict=True):
        family = b["family"]
        if not family or family in seen or y["family"] != family or y["index"] != b["index"]:
            raise ValueError("Duplicate or misaligned opening")
        seen.add(family)
        if family in excluded:
            continue
        target = distribution(y["games"])
        if target is not None:
            yield family, net.encode(b["input"]), target


def fit(rows, variant, device, seed, epochs, batch_size):
    if not rows or epochs < 1 or batch_size < 1:
        raise ValueError("Expected training rows and a positive schedule")
    torch.manual_seed(seed)
    rng = np.random.default_rng(seed)
    model = net.LandingValue(variant)
    totals = torch.as_tensor(np.stack([r[1]["aggregate"] for r in rows]))
    model.normalize_from(totals)
    model.to(device)
    y = torch.as_tensor(np.stack([r[2] for r in rows]), device=device)
    optimizer = torch.optim.AdamW(model.parameters(), lr=0.001)
    for _ in range(epochs):
        order = rng.permutation(len(rows))
        for i in range(0, len(order), batch_size):
            ids = order[i : i + batch_size]
            x = (
                net.batch([rows[j][1] for j in ids], device)
                if model.encoder is not None
                else dict(aggregate=totals[ids].to(device))
            )
            loss = -(model(x).log_softmax(-1) * y[ids]).sum(-1).mean()
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1, error_if_nonfinite=True)
            optimizer.step()
    return model.eval()


@torch.inference_mode()
def evaluate(model, rows, batch_size):
    device = model.center.device
    predicted = torch.cat(
        [
            model(net.batch([r[1] for r in rows[i : i + batch_size]], device)).softmax(-1).cpu()
            for i in range(0, len(rows), batch_size)
        ]
    ).numpy()
    true = np.stack([r[2] for r in rows])
    return dict(
        mae=float(np.abs((predicted - true) @ np.arange(4)).mean()),
        win_mse=float(((predicted[:, 0] - true[:, 0]) ** 2).mean()),
        cross_entropy=float(-(true * np.log(predicted.clip(min=1e-12))).sum(-1).mean()),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("boards", type=Path)
    parser.add_argument("outcomes", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--exclude",
        type=Path,
        action="append",
        default=[],
        help="Gzipped JSON lines with a family field. May be repeated.",
    )
    parser.add_argument("--variant", choices=net.VARIANTS, default="combined")
    parser.add_argument("--device", choices=("cuda", "cpu"), default="cpu")
    parser.add_argument("--seed", type=int, default=241270)
    parser.add_argument("--epochs", type=int, default=3)
    parser.add_argument("--batch-size", type=int, default=32)
    args = parser.parse_args()
    torch.set_num_threads(1)
    if args.device == "cuda":
        torch.cuda.set_per_process_memory_fraction(0.42)
    torch.use_deterministic_algorithms(True)
    excluded = set()
    for path in args.exclude:
        with gzip.open(path) as f:
            excluded.update(json.loads(line)["family"] for line in f)
    train = []
    test = []
    with gzip.open(args.boards) as b, gzip.open(args.outcomes) as y:
        for row in samples(map(json.loads, b), map(json.loads, y), excluded):
            (test if held(row[0]) else train).append(row)
    if not train or not test:
        raise ValueError("Need examples on both sides of the family split")
    args.output.mkdir(parents=True, exist_ok=False)
    m = fit(train, args.variant, args.device, args.seed, args.epochs, args.batch_size)
    scores = evaluate(m, test, args.batch_size)
    summary = dict(
        variant=args.variant,
        seed=args.seed,
        epochs=args.epochs,
        batch_size=args.batch_size,
        train=len(train),
        held=len(test),
        excluded=len(excluded),
        **scores,
    )
    path = args.output / "value.pt"
    torch.save(dict(schema=net.SCHEMA, variant=args.variant, model=m.cpu().state_dict()), path)
    net.load(path)
    (args.output / "metrics.json").write_text(json.dumps(summary, indent=2, allow_nan=False) + "\n")
    (args.output / "families.json").write_text(
        json.dumps(
            dict(train=[r[0] for r in train], held=[r[0] for r in test], excluded=sorted(excluded))
        )
        + "\n"
    )
    print(summary)


if __name__ == "__main__":
    main()
