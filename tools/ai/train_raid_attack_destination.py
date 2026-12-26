"""Refine a human policy's conditional destination scores using firing geometry."""

import argparse
import hashlib
import json
import random
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

if __package__:
    from . import train_raid_attack_human as train
else:
    import train_raid_attack_human as train

human = train.human
spatial = human.spatial
motion = spatial.motion
SCHEMA = "human-dest-v1"


def new_head(model):
    """Match the original cell logits at initialization, even with nonzero hints."""
    a, _, b = model.cell
    head = nn.Sequential(
        nn.Linear(a.in_features + motion.FEATURES, a.out_features),
        nn.GELU(),
        nn.Linear(a.out_features, 1, bias=False),
    ).to(a.weight.device)
    with torch.no_grad():
        head[0].weight.zero_()
        head[0].weight[:, : a.in_features].copy_(a.weight)
        head[0].bias.copy_(a.bias)
        head[2].load_state_dict(b.state_dict())
    return head


@torch.no_grad()
def extract(model, items):
    """One native mover per board. Only that unit's legal destinations are scored."""
    if not items or any(not len(r["command"]) for r in items):
        raise ValueError("Select a mover on each board first")
    x = human.batch(items, next(model.parameters()).device)
    state, units, patch = model.context(x)
    orders = x["command"]
    selected = spatial.gather(units, orders[..., 1])
    edges = torch.cat([state[:, None].expand_as(selected), selected, patch, x["geometry"]], -1)
    hints = nn.utils.rnn.pad_sequence(
        [torch.from_numpy(motion.features(r)) for r in items], batch_first=True
    ).to(edges.device)
    return edges, hints, orders[..., 0] == 2


def logits(head, features, tactical):
    edges, hints, valid = features
    z = torch.cat([edges, hints if tactical else torch.zeros_like(hints)], -1)
    return head(z).squeeze(-1).masked_fill(~valid, -1e9)


def load(parent, checkpoint, device="cpu"):
    data = torch.load(checkpoint, map_location="cpu", weights_only=True)
    if (
        data.get("schema") != SCHEMA
        or data.get("parent") != hashlib.sha256(parent.read_bytes()).hexdigest()
        or type(data.get("tactical")) is not bool
    ):
        raise ValueError("Wrong destination checkpoint or human parent")
    model = human.load(parent, device)
    head = new_head(model)
    head.load_state_dict(data["head"])
    return model, head.eval(), data["tactical"]


def prepare(model, rows, rng=None):
    weights = train.weights(rows)
    device = next(model.parameters()).device
    out = []
    for ids in train.batches(rows, 64, rng):
        items = [rows[i][0] for i in ids]
        y = torch.tensor([rows[i][1][2] for i in ids], device=device)
        w = torch.as_tensor(weights[ids], device=device)
        out.append((ids, extract(model, items), y, w))
    return out


@torch.no_grad()
def evaluate(head, test, tactical):
    out = np.empty((sum(len(r[0]) for r in test), 4), np.float32)
    for ids, features, y, _ in test:
        scores = logits(head, features, tactical)
        metrics = [
            F.cross_entropy(scores, y, reduction="none"),
            *train.hits(scores, y),
            features[2].sum(1),
        ]
        out[ids] = torch.stack(metrics, 1).cpu().numpy()
    if not np.isfinite(out).all():
        raise ValueError("Invalid destination metrics")
    return out


def refine(records, parent, output, device, *, seed=241246, epochs=6):
    """Use matched batches for the geometry and continuation-only controls."""
    if epochs < 1:
        raise ValueError("Positive epoch count required")
    torch.manual_seed(seed)
    pin = hashlib.sha256(parent.read_bytes()).hexdigest()
    model = human.load(parent, device).requires_grad_(False)
    fit, test = train.partition(r for r in records if r[1][0] == 1)
    output.mkdir(parents=True, exist_ok=False)
    batches = prepare(model, fit, random.Random(seed))
    validation = prepare(model, test)
    keys = np.array([[m["raid"], m["step"]] for _, _, m in test])
    info = dict(parent=pin, seed=seed, epochs=epochs, fit=len(fit), test=len(test))
    for variant, tactical in [("control", False), ("range", True)]:
        rng = random.Random(seed)
        head = new_head(model)
        opt = torch.optim.AdamW(head.parameters(), lr=0.003, weight_decay=0.01)
        order = list(range(len(batches)))
        for _ in range(epochs):
            rng.shuffle(order)
            for i in order:
                _, z, y, w = batches[i]
                opt.zero_grad(set_to_none=True)
                loss = F.cross_entropy(logits(head, z, tactical), y, reduction="none")
                (loss * w).mean().backward()
                nn.utils.clip_grad_norm_(head.parameters(), 1, error_if_nonfinite=True)
                opt.step()
        stats = evaluate(head, validation, tactical)
        path = output / (variant + ".pt")
        torch.save(dict(parent=pin, schema=SCHEMA, tactical=tactical, head=head.state_dict()), path)
        np.savez(output / (variant + ".npz"), keys=keys, stats=stats)
        selected = stats[stats[:, 3] > 1]
        info[variant] = dict(
            sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
            n=len(selected),
            top1=float(selected[:, 1].mean()) if len(selected) else None,
            top3=float(selected[:, 2].mean()) if len(selected) else None,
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
    reader = train.dense.samples if args.dense else train.samples
    records = reader(args.decisions, json.loads(args.split.read_bytes()))
    print(json.dumps(refine(records, args.parent, args.output, args.device)))


if __name__ == "__main__":
    main()
