"""Fit an independent binary win predictor on early native Siege decisions.

Each line is a training game with family, attack_sha256, split, termination,
payout and defence_line frames from the native tournament. Only pre-command
inputs reach the network. A fixed checkpoint is intended for lab evaluation.
"""

import argparse
import gzip
import json
from collections import Counter
from pathlib import Path

import torch
from torch import nn

WIDTH = 135


def dataset(games, split):
    if split not in ("train", "valid"):
        raise ValueError("Unexpected dataset split")
    seen = set()
    rows = []
    counts = Counter()
    for game in games:
        key = (game["family"], game["attack_sha256"])
        if game["split"] != split or not all(key) or key in seen:
            raise ValueError("Wrong split or duplicate family and attack")
        seen.add(key)
        end = game["termination"]
        payout = game["payout"]
        if end in ("repetition", "turn_limit") and payout is None:
            counts["unsettled"] += 1
            continue
        if end != "terminal" or not payout or game.get("settled_at_stop") is not None:
            raise ValueError("Only official terminal payouts can label wins")
        y = payout["stars"]
        if type(y) is not int or y not in range(4):
            raise ValueError("Invalid payout")
        offers = []
        previous = 0
        for frame in game["defence_line"]:
            reply = frame["reply"]
            if type(reply) is not int or reply != previous + 1:
                raise ValueError("Missing or repeated reply")
            previous = reply
            if type(frame["legal"]) is not int or frame["legal"] < 1:
                raise ValueError("Invalid legal action count")
            if reply > 10 or frame["legal"] < 2:
                continue
            x = frame["inputs"]
            if (
                not isinstance(x, list)
                or len(x) != WIDTH
                or any(type(v) not in (int, float) for v in x)
            ):
                raise ValueError("Unexpected value inputs")
            offers.append((reply, x))
        if not offers:
            counts["no_choice"] += 1
            continue
        counts[f"stars_{y}"] += 1
        counts["opening"] += offers[0][0] == 1
        for reply, x in offers:
            rows.append((key, reply, x, float(y == 0), 1.0 / len(offers)))
    if not rows or (
        split == "train"
        and (
            not counts["opening"]
            or not counts["stars_0"]
            or not any(counts[f"stars_{i}"] for i in (1, 2, 3))
        )
    ):
        raise ValueError("Need opening decisions and both binary labels for training")
    x, y, w = (torch.tensor([r[i] for r in rows], dtype=torch.float32) for i in (2, 3, 4))
    if not torch.isfinite(x).all():
        raise ValueError("Non-finite features")
    counts["positions"] = len(rows)
    return rows, x, y, w, dict(counts)


def network():
    return nn.Sequential(nn.Linear(WIDTH, 32), nn.ReLU(), nn.Linear(32, 1))


def fit(data, seed, device, steps=100):
    _, x, y, w, _ = data
    torch.manual_seed(seed)
    net = network().to(device)
    x, y, w = x.to(device), y.to(device), w.to(device)
    opt = torch.optim.AdamW(net.parameters(), lr=0.003)
    for _ in range(steps):
        logits = net(x).flatten()
        loss = (
            nn.functional.binary_cross_entropy_with_logits(logits, y, weight=w, reduction="sum")
            / w.sum()
        )
        opt.zero_grad()
        loss.backward()
        nn.utils.clip_grad_norm_(net.parameters(), 3.0, error_if_nonfinite=True)
        opt.step()
    return net.cpu().eval()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("games", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=131226)
    parser.add_argument("--device", default="cpu")
    args = parser.parse_args()
    torch.set_num_threads(1)
    with (gzip.open if args.games.suffix == ".gz" else open)(args.games, "rt") as source:
        data = dataset(map(json.loads, source), "train")
    net = fit(data, args.seed, args.device)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    torch.save(dict(state=net.state_dict(), seed=args.seed, coverage=data[-1]), args.out)
    print(json.dumps(data[-1], sort_keys=True))


if __name__ == "__main__":
    main()
