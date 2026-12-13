"""Learn a pre-battle deployment selector from matched official raid payouts."""

import argparse
import gzip
import json
import math
from collections import defaultdict
from pathlib import Path

import numpy as np
import torch
from raid_deployment_features import features

FORMAT = "raid-deployment-v1"


def lines(path):
    opener = gzip.open if path.suffix == ".gz" else open
    with opener(path, "rt", encoding="utf-8") as stream:
        for line in stream:
            yield json.loads(line)


def vector(row, keys):
    values = row.get("features")
    if values is None:
        values = features(row["mission"], row["position"])
    if not keys or values.keys() != set(keys):
        raise ValueError("Deployment feature schema changed")
    x = [float(values[k]) for k in keys]
    if not all(map(math.isfinite, x)):
        raise ValueError("Invalid deployment features")
    return x


def utility(outcome, win_bonus):
    payout = outcome["payout"]
    stop = outcome["termination"]
    if (
        stop not in ("terminal", "turn_limit", "repetition")
        or outcome.get("settled_at_stop")
        or (stop == "terminal") != (payout is not None)
    ):
        raise ValueError("Expected official terminal payouts only")
    if payout is None:
        return None
    stars = payout["stars"]
    if type(stars) is not int or stars not in range(4):
        raise ValueError("Invalid stars")
    return stars + win_bonus * (stars > 0)


def samples(rows, win_bonus, floor_weight=0.0):
    """Match complete opponent panels before computing within-family preferences."""
    if not 0 <= floor_weight <= 1:
        raise ValueError("Expected a worst-case weight in [0, 1]")
    opponents = None
    groups = defaultdict(dict)
    split = {}
    names = None
    matchup = None
    for row in rows:
        f, s, k = row["family"], row["split"], row["placement"]
        if not f or s not in ("train", "valid") or split.setdefault(f, s) != s:
            raise ValueError("Unknown or overlapping family split")
        if not k or k in groups[f] or row.get("duplicate_of") is not None:
            raise ValueError("Pass only unique deployment candidates")
        if matchup is None:
            matchup = row["matchup"]
        if not matchup or row["matchup"] != matchup:
            raise ValueError("Mixed attack or defence policies")
        if names is None:
            data = row.get("features")
            names = sorted(data if data is not None else features(row["mission"], row["position"]))
        x = vector(row, names)
        panel = row.get("opponents")
        if "opponents" in row:
            if (
                not isinstance(panel, dict)
                or len(panel) < 2
                or any(not isinstance(k, str) or not k.strip() for k in panel)
                or any(k in row for k in ("payout", "termination", "settled_at_stop"))
            ):
                raise ValueError("Ambiguous opponent panel")
            names_in_panel = tuple(sorted(panel))
            targets = [utility(panel[op], win_bonus) for op in names_in_panel]
        else:
            names_in_panel = ()
            targets = [utility(row, win_bonus)]
        if opponents is None:
            opponents = names_in_panel
        if opponents != names_in_panel:
            raise ValueError("Every placement needs the same opponent panel")
        y = None
        if None not in targets:
            average = sum(targets) / len(targets)
            y = (1 - floor_weight) * average + floor_weight * min(targets)
        groups[f][k] = (x, y)
    batches = {}
    for part in ("train", "valid"):
        rows_by_map = [
            [v for _, v in sorted(groups[f].items()) if v[1] is not None]
            for f in sorted(groups)
            if split[f] == part
        ]
        usable = [a for a in rows_by_map if len(a) >= 2]
        if not usable or not any(len({v for _, v in a}) > 1 for a in usable):
            raise ValueError(f"No informative comparisons in {part}")
        n, m = len(usable), max(map(len, usable))
        x = torch.zeros(n, m, len(names))
        y = torch.zeros(n, m)
        mask = torch.zeros(n, m)
        for i, a in enumerate(usable):
            for j, (v, t) in enumerate(a):
                x[i, j], y[i, j], mask[i, j] = torch.tensor(v), t, 1
        batches[part] = x, y, mask
    return names, matchup, batches


def pair_loss(pred, y, mask):
    """Mean squared pairwise error per family, without enumerating every pair."""
    count = mask.sum(-1, keepdim=True)
    err = (pred - y) * mask
    residual = (err - err.sum(-1, keepdim=True) / count) * mask
    return 2 * residual.square().sum(-1) / (count.squeeze(-1) - 1)


def fit(
    rows,
    device="cpu",
    seed=121233,
    members=128,
    hidden=24,
    win_bonus=1.0,
    steps=120,
    floor_weight=0.0,
):
    if min(members, hidden, steps) < 1 or not 0 <= win_bonus <= 5:
        raise ValueError("Invalid deployment training settings")
    keys, matchup, batches = samples(rows, win_bonus, floor_weight)
    torch.manual_seed(seed)
    train, labels, keep = batches["train"]
    flat = train[keep.bool()]
    mean, scale = flat.mean(0), flat.std(0, unbiased=False).clamp_min(1e-4)
    for k, (x, y, m) in batches.items():
        batches[k] = (
            ((x - mean) / scale).clamp(-5, 5).flatten(0, 1).to(device),
            y.to(device),
            m.to(device),
        )
    dim = len(keys)
    # Bootstrap complete maps and drop a different subset of features per member.
    n = len(train)
    boot = (
        torch.zeros(members, n)
        .scatter_add_(1, torch.randint(n, (members, n)), torch.ones(members, n))
        .to(device)
    )
    subset = (torch.rand(members, dim, 1) > 0.12).float().to(device)

    def parameter(*shape, scale):
        return torch.nn.Parameter((torch.randn(*shape) * scale).to(device))

    w = parameter(members, dim, hidden, scale=dim**-0.5)
    b = parameter(members, 1, hidden, scale=0.1)
    v = parameter(members, hidden, 1, scale=0.05)
    opt = torch.optim.AdamW([w, b, v], lr=0.012, weight_decay=0.05)

    def predict(x, y):
        z = torch.tanh(torch.matmul(x, w * subset) + b)
        return torch.bmm(z, v).view(members, *y.shape)

    best = math.inf
    history = []
    x, y, mask = batches["train"]
    vx, vy, vm = batches["valid"]
    for step in range(1, steps + 1):
        loss = (pair_loss(predict(x, y), y, mask) * boot).mean()
        opt.zero_grad(set_to_none=True)
        loss.backward()
        opt.step()
        if step % 5 == 0 or step == steps:
            with torch.no_grad():
                error = pair_loss(predict(vx, vy).mean(0), vy, vm).mean().item()
                history.append(dict(step=step, valid_mse=error, train_mse=loss.item()))
                if error < best:
                    best, chosen = error, step
                    weights = [t.detach().cpu().clone() for t in (w * subset, b, v)]
    if not math.isfinite(best):
        raise ValueError("Non-finite training loss")
    model = dict(
        format=FORMAT,
        keys=keys,
        mean=mean.tolist(),
        scale=scale.tolist(),
        weights=[t.tolist() for t in weights],
        matchup=matchup,
        win_bonus=win_bonus,
        step=chosen,
        floor_weight=floor_weight,
        seed=seed,
    )
    summary = dict(
        history=history,
        step=chosen,
        device=str(device),
        members=members,
        samples={
            p: dict(
                families=len(m),
                games=int(m.sum()),
                pairs=int((m.sum(1) * (m.sum(1) - 1) / 2).sum()),
            )
            for p, (_, _, m) in batches.items()
        },
    )
    return model, summary


class Selector:
    """CPU inference uses only the available landing states, never the outcomes."""

    def __init__(self, model):
        if model["format"] != FORMAT:
            raise ValueError("Unknown selector format")
        self.keys = model["keys"]
        self.mean = np.asarray(model["mean"])
        self.scale = np.asarray(model["scale"])
        self.w, self.b, self.v = (np.asarray(v) for v in model["weights"])
        if not (self.scale > 0).all():
            raise ValueError("Invalid normalization")

    def rank(self, rows):
        if not rows or len({r["family"] for r in rows}) != 1:
            raise ValueError("Expected one family")
        names = [r["placement"] for r in rows]
        if len(set(names)) != len(names):
            raise ValueError("Duplicate placement name")
        x = np.asarray([vector(r, self.keys) for r in rows])
        z = np.clip((x - self.mean) / self.scale, -5, 5)
        scores = (np.tanh(z @ self.w + self.b) @ self.v).squeeze(-1).mean(0)
        if not np.isfinite(scores).all():
            raise ValueError("Invalid deployment score")
        return dict(zip(names, scores.tolist(), strict=True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    train = commands.add_parser("fit")
    train.add_argument("--device", choices=("cuda", "cpu"), default="cpu")
    train.add_argument("--seed", type=int, default=121233)
    train.add_argument("--members", type=int, default=128)
    train.add_argument("--win-bonus", type=float, default=1.0)
    train.add_argument("--floor-weight", type=float, default=0.0)
    pick = commands.add_parser("choose")
    pick.add_argument("--model", type=Path, required=True)
    for cmd in (train, pick):
        cmd.add_argument("input", type=Path)
        cmd.add_argument("output", type=Path)
    args = parser.parse_args()
    if args.action == "fit":
        torch.set_num_threads(2)
        model, stats = fit(
            lines(args.input),
            device=args.device,
            seed=args.seed,
            members=args.members,
            win_bonus=args.win_bonus,
            floor_weight=args.floor_weight,
        )
        args.output.write_text(json.dumps(model, allow_nan=False))
        print(json.dumps(stats))
    else:
        selector = Selector(json.loads(args.model.read_text()))
        groups = defaultdict(list)
        for row in lines(args.input):
            if row.get("duplicate_of") is None:
                # Keep only vectors, even when the input contains thousands of full boards.
                values = vector(row, selector.keys)
                groups[row["family"]].append(
                    dict(
                        family=row["family"],
                        placement=row["placement"],
                        features=dict(zip(selector.keys, values, strict=True)),
                    )
                )
        choices = {}
        for f, group in groups.items():
            scores = selector.rank(group)
            choices[f] = dict(choice=max(scores, key=scores.get), scores=scores)
        args.output.write_text(json.dumps(choices, allow_nan=False))


if __name__ == "__main__":
    main()
