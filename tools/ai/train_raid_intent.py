"""Fit an ensemble to paired attack prefixes and export one native reply router."""

import argparse
import gzip
import json
import os
from itertools import product
from pathlib import Path

import torch

GROUPS = {
    "all": range(119),
    "board": range(103),
    "pressure": range(103, 119),
    "movement": range(108, 117),
    "orders": range(103, 108),
    "progress": (*range(16), *range(103, 119)),
}


def pairs(rows, styles, reply):
    if not 2 <= len(set(styles)) == len(styles) <= 7 or not 1 <= reply <= 32:
        raise ValueError("Provide two to seven distinct styles and a valid reply")
    families = {}
    seen = {}
    for r in rows:
        family, split = r["family"], r["split"]
        if (
            not family
            or split not in ("train", "valid", "test")
            or families.setdefault(family, split) != split
        ):
            raise ValueError("Invalid or overlapping layout split")
        if r["reply"] != reply or r["style"] not in styles:
            continue
        key = (family, r["style"])
        if key in seen or len(r["x"]) != 119:
            raise ValueError("Duplicate or malformed prefix")
        seen[key] = r["x"]
    out = {}
    for split in ("train", "valid", "test"):
        names = sorted(
            f for f, k in families.items() if k == split and all((f, s) in seen for s in styles)
        )
        if not names:
            if split == "test":
                continue
            raise ValueError("Need complete training and validation families")
        x = torch.tensor([[seen[f, s] for s in styles] for f in names], dtype=torch.float32)
        if not x.isfinite().all():
            raise ValueError("Expected finite pre-decision features")
        out[split] = x
    return out


def train(data, reply, threshold, device):
    # All labels are represented equally in each family. No layout or style ID is an input.
    x = data["train"].to(device).flatten(0, 1)
    n = data["train"].size(1)
    mu = x.mean(0)
    scale = x.std(0).clamp(min=1e-4)

    def normalized(batch):
        return ((batch.to(device).flatten(0, 1) - mu) / scale).clamp(-5, 5)

    x = normalized(data["train"])
    val = normalized(data["valid"])
    configs = list(product(GROUPS, [0.0, 0.001, 0.01, 0.05], [0.0, 0.5]))
    seeds, hidden = 4, 24
    torch.manual_seed(121226)

    def param(width, height):
        return torch.nn.Parameter(
            (torch.randn(seeds, width, height, device=device) * 0.12).repeat(len(configs), 1, 1)
        )

    w, b, u, c = param(119, hidden), param(1, hidden), param(hidden, n), param(1, n)
    mask = torch.zeros(len(configs), 119, device=device)
    for i, (name, _, _) in enumerate(configs):
        mask[i, list(GROUPS[name])] = 1
    mask = mask.repeat_interleave(seeds, 0).unsqueeze(-1)
    reg, paired = [
        torch.tensor([r[j] for r in configs], device=device).repeat_interleave(seeds)
        for j in (1, 2)
    ]

    def forward(t):
        return torch.relu(t @ (w * mask) + b) @ u + c

    def loss(z):
        return -z.log_softmax(-1).diagonal(dim1=-2, dim2=-1).mean((-1, -2))

    opt = torch.optim.Adam([w, b, u, c], lr=0.015)
    best = None
    history = []
    for epoch in range(1, 101):
        logits = forward(x).reshape(-1, len(data["train"]), n, n)
        # Compare styles within a layout as an auxiliary loss. Inference uses one board.
        error = loss(logits) + paired * loss(logits.transpose(-1, -2))
        penalty = (w * mask).square().sum((1, 2)) + u.square().sum((1, 2))
        opt.zero_grad()
        (error + reg * penalty).sum().backward()
        opt.step()
        if epoch not in (5, 10, 20, 40, 70, 100):
            continue
        with torch.no_grad():
            z = forward(val).view(len(configs), seeds, -1, n, n).mean(1)
            for temperature in (0.65, 1.0, 1.5, 2.5):
                for i, score in enumerate(loss(z / temperature).tolist()):
                    item = dict(
                        config=configs[i],
                        epoch=epoch,
                        temperature=temperature,
                        validation_loss=score,
                    )
                    history.append(item)
                    if best is not None and best["validation_loss"] <= score:
                        continue
                    best = item
                    ids = slice(i * seeds, (i + 1) * seeds)
                    layer = dict(
                        weights=(w * mask)[ids].transpose(1, 2).reshape(-1, 119).tolist(),
                        bias=b[ids].flatten().tolist(),
                    )
                    output = u[ids].reshape(-1, n).T.double() / seeds / temperature
                    bias = c[ids].double().mean((0, 1)) / temperature
                    payoffs = [[threshold] * n] + torch.eye(n).tolist()
                    rule = dict(
                        format="warzone-lab-reply-router-v2",
                        start=reply,
                        interval=0,
                        hidden=layer,
                        center=mu.tolist(),
                        scale=scale.tolist(),
                        weights=output.tolist(),
                        bias=bias.tolist(),
                        payoffs=payoffs,
                        capture=True,
                    )
    return rule, best, history


def predict(rule, x):
    def tensor(v):
        return torch.as_tensor(v, dtype=torch.float64)

    t = ((tensor(x) - tensor(rule["center"])) / tensor(rule["scale"])).clamp(-5, 5)
    for layer in (rule["hidden"], rule):
        t = t @ tensor(layer["weights"]).T + tensor(layer["bias"])
        if layer is not rule:
            t = t.relu()
    return t.softmax(-1)


def metrics(rule, data):
    p = predict(rule, data)
    label = torch.arange(data.size(1)).expand(len(data), -1)
    win = p.argmax(-1) == label
    choices = (p @ torch.tensor(rule["payoffs"], dtype=torch.float64).T).argmax(-1)
    return dict(
        families=len(data),
        total=win.numel(),
        correct=int(win.sum()),
        routed=int((choices > 0).sum()),
        routed_correct=int((choices == label + 1).sum()),
        log_loss=float(-p.diagonal(dim1=-2, dim2=-1).log().mean()),
    )


if __name__ == "__main__":
    os.umask(0o077)
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rows", type=Path)
    parser.add_argument("--styles", nargs="+", required=True)
    parser.add_argument("--reply", type=int, default=4)
    parser.add_argument("--threshold", type=float, default=0.6)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    args = parser.parse_args()
    if not 0 <= args.threshold <= 1:
        parser.error("Threshold must be between zero and one")
    with (gzip.open if args.rows.suffix == ".gz" else open)(args.rows, "rt") as stream:
        data = pairs(map(json.loads, stream), args.styles, args.reply)
    rule, best, history = train(data, args.reply, args.threshold, args.device)
    scores = {k: metrics(rule, v) for k, v in data.items()}
    if abs(scores["valid"]["log_loss"] - best["validation_loss"]) > 1e-4:
        raise ValueError("Export does not match model selection")
    report = dict(styles=args.styles, selected=best, scores=scores, grid=history)
    args.out.mkdir(exist_ok=True, parents=True)
    for name, obj in (("router", rule), ("fit", report)):
        (args.out / (name + ".json")).write_text(json.dumps(obj, allow_nan=False) + "\n")
    print(args.reply, best, scores, flush=True)
