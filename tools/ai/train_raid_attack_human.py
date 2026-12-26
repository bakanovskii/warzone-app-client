"""Supervised training on anonymized human raid decisions, split by map family."""

import argparse
import gzip
import hashlib
import json
import random
import time
from collections import Counter
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_dense as dense
    from . import raid_attack_human as human
else:
    import raid_attack_dense as dense
    import raid_attack_human as human


def samples(decisions, split):
    """Native decisions are emitted before applying the recorded command."""
    with gzip.open(decisions, "rb") as stream:
        for line in stream:
            row = json.loads(line)
            group = split[str(row["raid"])]
            if group["split"] == "exclude":
                continue
            if (
                group.get("seen_spatial", False)
                or any(type(row[k]) is not bool for k in ("old", "bot", "economic"))
                or any(k in group and group[k] is not row[k] for k in ("old", "bot"))
                or (row["kind"] == "move" and row["economic"])
                or (
                    "target_id" in row
                    and row["economic"] != (row["target_id"] in (1000, 1027, 1016, 1816))
                )
            ):
                raise ValueError("Inconsistent human decision metadata or overlapping family")
            x, y = human.example(row)
            yield (
                x,
                y,
                {
                    "family": group["family"],
                    "split": group["split"],
                    **{k: row[k] for k in ("raid", "step", "old", "economic", "bot")},
                },
            )


def partition(records):
    seen = set()
    roles = {}
    groups = {"fit": [], "test": []}
    raids = {}
    for x, y, meta in records:
        split, family = meta["split"], meta["family"]
        key = meta["raid"], meta["step"]
        if (
            split not in groups
            or roles.setdefault(family, split) != split
            or raids.setdefault(meta["raid"], family) != family
            or key in seen
        ):
            raise ValueError("Repeated decision or inconsistent family split")
        groups[split].append((x, y, meta))
        seen.add(key)
    if not all(groups.values()):
        raise ValueError("Both human training and validation examples are required")
    return groups["fit"], groups["test"]


def weights(rows):
    counts = Counter(m["family"] for _, _, m in rows)
    w = np.array(
        [
            (0.15 if m["economic"] and m["old"] else 1.0) / np.sqrt(counts[m["family"]])
            for _, _, m in rows
        ],
        np.float32,
    )
    return w / w.mean()


def batches(rows, size, rng=None):
    indices = list(range(len(rows)))
    if rng:
        rng.shuffle(indices)
    indices.sort(key=lambda i: (len(rows[i][0]["units"]) // 16, len(rows[i][0]["command"]) // 32))
    blocks = [indices[i : i + size] for i in range(0, len(indices), size)]
    if rng:
        rng.shuffle(blocks)
    return blocks


def collate(rows, ids, device):
    return (
        human.batch([rows[i][0] for i in ids], device),
        torch.tensor([rows[i][1] for i in ids], device=device),
    )


def hits(logits, expected):
    """Fractional tie credit prevents order bias for equivalent units or cells."""
    score = logits.gather(1, expected[:, None])
    ahead = (logits > score + 1e-6).sum(1)
    tied = ((logits - score).abs() <= 1e-6).sum(1).clamp_min(1)
    return [((k - ahead) / tied).clamp(0, 1) for k in (1, 3)]


@torch.no_grad()
def evaluate(model, rows, size, device):
    model.eval()
    values = np.empty((len(rows), 9), dtype=np.float32)
    for ids in batches(rows, size):
        x, y = collate(rows, ids, device)
        out = model(x)
        mode, obj, cell = y.unbind(1)
        idx = torch.arange(len(ids), device=device)
        legal = out["valid"]
        score = out["scores"][idx, mode]
        metrics = [
            human.per_example(out, y),
            hits(out["mode"], mode)[0],
            *hits(score, obj),
            *(hit * mode for hit in hits(out["cell"], cell)),
            legal[idx, mode].sum(1),
            (x["command"][..., 0] == 2).sum(1),
            legal.any(-1).sum(1),
        ]
        values[ids] = torch.stack(metrics, 1).cpu().numpy()
    if not np.isfinite(values).all():
        raise ValueError("Invalid human policy metrics")
    return values


def summary(rows, stats):
    def metric(mask, column):
        return dict(
            n=int(mask.sum()), mean=float(stats[mask, column].mean()) if mask.any() else None
        )

    fire = np.array([label[0] == 0 for _, label, _ in rows])
    return dict(
        loss=float(stats[:, 0].mean()),
        mode=metric(stats[:, 8] >= 2, 1),
        target=metric(fire & (stats[:, 6] >= 2), 2),
        target_top3=metric(fire & (stats[:, 6] >= 2), 3),
        mover=metric(~fire & (stats[:, 6] >= 2), 2),
        cell=metric(~fire & (stats[:, 7] >= 2), 4),
    )


def train(records, parent, output, device, *, seed=241245, epochs=3, size=48):
    if epochs < 1 or size < 1:
        raise ValueError("Positive batch size and epoch count are required")
    start = time.monotonic()
    fit, test = partition(records)
    w = weights(fit)
    torch.manual_seed(seed)
    rng = random.Random(seed)
    model = human.HumanAttack()
    model.initialize(human.spatial.load(parent))
    before = {k: v.clone() for k, v in model.named_parameters()}
    model.to(device)
    backbone, heads = [], []
    for k, v in model.named_parameters():
        (heads if k.startswith(("mode.", "choose.", "cell.")) else backbone).append(v)
    optimizer = torch.optim.AdamW(
        [dict(params=backbone, lr=0.00035), dict(params=heads, lr=0.0015)], weight_decay=0.01
    )
    output.mkdir(parents=True, exist_ok=False)
    info = dict(
        schema=human.SCHEMA,
        parent=hashlib.sha256(parent.read_bytes()).hexdigest(),
        seed=seed,
        size=size,
        device=device,
        fit=len(fit),
        test=len(test),
        runs=[],
    )
    print("prepared", len(fit), len(test), round(time.monotonic() - start, 2), flush=True)
    for epoch in range(1, epochs + 1):
        model.train()
        train_loss = torch.zeros((), device=device)
        began = time.monotonic()
        for ids in batches(fit, size, rng):
            x, y = collate(fit, ids, device)
            optimizer.zero_grad(set_to_none=True)
            loss = human.per_example(model(x), y)
            objective = loss * torch.as_tensor(w[ids], device=device)
            objective.mean().backward()
            torch.nn.utils.clip_grad_norm_(model.parameters(), 1, error_if_nonfinite=True)
            optimizer.step()
            train_loss += objective.detach().sum()
        avg = float(train_loss) / len(fit)
        elapsed = time.monotonic() - began
        stats = evaluate(model, test, size, device)
        report = dict(epoch=epoch, train_s=elapsed, train_loss=avg, test=summary(test, stats))
        path = output / f"human-{epoch}.pt"
        torch.save(
            dict(schema=human.SCHEMA, parent=info["parent"], epoch=epoch, model=model.state_dict()),
            path,
        )
        report["sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
        info["runs"].append(report)
        print(json.dumps(report, allow_nan=False), flush=True)
    info["change"] = {
        k: float((v.detach().cpu() - before[k]).norm()) for k, v in model.named_parameters()
    }
    info["elapsed_s"] = time.monotonic() - start
    info["peak_mib"] = (
        torch.cuda.max_memory_allocated() // 2**20 if str(device).startswith("cuda") else None
    )
    np.savez(
        output / "validation.npz",
        keys=np.array([[m["raid"], m["step"]] for _, _, m in test]),
        stats=stats,
        labels=np.array([y for _, y, _ in test]),
    )
    (output / "metrics.json").write_text(json.dumps(info, indent=2, allow_nan=False) + "\n")
    return info


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("decisions", type=Path)
    parser.add_argument("split", type=Path)
    parser.add_argument("parent", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--device", default="cpu")
    parser.add_argument(
        "--dense", action="store_true", help="Read compact sequential replay deltas"
    )
    args = parser.parse_args()
    reader = dense.samples if args.dense else samples
    records = reader(args.decisions, json.loads(args.split.read_bytes()))
    train(records, args.parent, args.output, args.device)


if __name__ == "__main__":
    main()
