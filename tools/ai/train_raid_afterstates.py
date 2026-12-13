#!/usr/bin/env python3
"""Fit compact four-class native afterstate heads on verified humans and paired native rollouts."""

import argparse
import copy
import gzip
import hashlib
import itertools
import json
import os
from collections import Counter, defaultdict
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F


def states(root, splits=None):
    """Read verified human and branch samples referenced by the run's gzip JSONL manifests."""
    data = defaultdict(list)
    counts = Counter()
    manifests = sorted(
        (path.stem.split("-", 1)[1], stage, path)
        for stage in ("data", "late")
        for path in root.glob(f"{stage}-*.gz")
    )
    if not manifests:
        raise ValueError(f"No native data manifests under {root}")
    for shard, stage_name, manifest in manifests:
        with gzip.open(manifest, "rt") as source:
            for job in map(json.loads, source):
                split = job["split"]
                if splits is not None and split not in splits:
                    continue
                stage = job["stage"]
                name = f"{job['c']['raid']}-{stage}.gz"
                with gzip.open(root / f"{stage_name}-out-{shard}" / name, "rt") as file:
                    r = json.load(file)
                if (r["raid"], r["split"], r["family"], r["style"]) != (
                    job["c"]["raid"],
                    split,
                    job["family"],
                    stage,
                ):
                    raise ValueError(f"Result does not match manifest for {name}")
                outcome = r["data"]
                counts[str((stage, split, outcome["status"]))] += 1
                if outcome["status"] == "verified":
                    data["pairs" if stage == "later" else stage, split].append(
                        (r["family"], outcome)
                    )
    return data, counts


def predictions(head, x):
    hidden = head["hidden"]
    w, b, o = [np.asarray([v[k] for v in hidden]) for k in ("weights", "bias", "output")]
    logits = np.maximum(x @ w.T + b, 0) @ o + np.asarray(head["output_bias"])
    logits -= logits.max(axis=-1, keepdims=True)
    return logits - np.log(np.exp(logits).sum(axis=-1, keepdims=True))


def expected(logp):
    return np.exp(logp) @ np.arange(4)


def family_ci(values):
    if not values:
        return None
    a = np.asarray([np.mean(row) for row in values.values()])
    boot = np.random.default_rng(1287).choice(a, (12000, len(a))).mean(1)
    return dict(
        mean=float(a.mean()), ci95=np.quantile(boot, [0.025, 0.975]).tolist(), families=len(a)
    )


def evaluate(head, samples, margin=0, base=False):
    def log_probabilities(xs):
        return predictions(head, np.asarray(xs)[:, :119] if base else np.asarray(xs))

    human_raids, branch_positions = samples
    h_loss = defaultdict(list)
    h_mae = defaultdict(list)
    opening = defaultdict(list)
    for family, sample in human_raids:
        x = log_probabilities(sample["x"])
        y = sample["stars"]
        h_loss[family].append(float(-x[:, y].mean()))
        h_mae[family].append(float(np.abs(expected(x) - y).mean()))
        opening[family].append(float(-x[0, y]))
    outcomes = defaultdict(list)
    ranking = defaultdict(list)
    counts = Counter()
    for family, sample in branch_positions:
        score = expected(log_probabilities(sample["x"]))
        score = np.array(
            [v if t is None else t for v, t in zip(score, sample["terminal"], strict=True)]
        )
        choice = int(np.argmin(score))
        choice = choice if score[0] - score[choice] > margin else 0
        counts["positions"] += 1
        counts["changed"] += choice != 0
        for obs in sample["outcomes"].values():
            actual = [x["payout"]["stars"] if x["payout"] is not None else None for x in obs]
            if actual[choice] is not None and actual[0] is not None:
                outcomes[family].append(actual[0] - actual[choice])
                counts["paired"] += 1
            for i, j in itertools.combinations(range(len(actual)), 2):
                if actual[i] is None or actual[j] is None or actual[i] == actual[j]:
                    continue
                ranking[family].append(
                    0.5 + 0.5 * np.sign((score[i] - score[j]) * (actual[i] - actual[j]))
                )
                counts["distinct_pairs"] += 1
    return dict(
        raids=len(human_raids),
        logloss=family_ci(h_loss),
        opening=family_ci(opening),
        mae=family_ci(h_mae),
        decision_stars_saved=family_ci(outcomes),
        decisive_order=family_ci(ranking),
        counts=counts,
    )


def training_rows(human_raids, branch_positions, device):
    human_x = []
    human_y = []
    human_w = []
    groups = Counter(family for family, sample in human_raids)
    for family, sample in human_raids:
        human_x.extend(sample["x"])
        human_y.extend([sample["stars"]] * len(sample["x"]))
        human_w.extend([1 / (groups[family] * len(sample["x"]))] * len(sample["x"]))
    boards = []
    left = []
    right = []
    star_differences = []
    weights = []
    for _, sample in branch_positions:
        start = len(boards)
        boards.extend(sample["x"])
        examples = []
        for branches in sample["outcomes"].values():
            for i, j in itertools.combinations(range(len(branches)), 2):
                a, other = branches[i]["payout"], branches[j]["payout"]
                if (
                    a is None
                    or other is None
                    or sample["terminal"][i] is not None
                    or sample["terminal"][j] is not None
                ):
                    continue
                examples.append((start + i, start + j, a["stars"] - other["stars"]))
        for i, j, y in examples:
            left.append(i)
            right.append(j)
            star_differences.append(y)
            weights.append(1 / len(examples))

    def tensor(x, dtype=torch.float):
        return torch.tensor(np.asarray(x), dtype=dtype, device=device)

    return (
        tensor(human_x),
        tensor(human_y, torch.long),
        tensor(human_w),
        tensor(boards),
        tensor(left, torch.long),
        tensor(right, torch.long),
        tensor(star_differences),
        tensor(weights),
    )


def export(net, mu, scale):
    a, b = net[0], net[-1]
    w = a.weight.detach().cpu().double().numpy() / scale
    bias = a.bias.detach().cpu().double().numpy() - w @ mu
    out = b.weight.detach().cpu().T.tolist()
    return dict(
        standalone=True,
        side="attack",
        spatial=[],
        hidden=[
            dict(weights=v.tolist(), bias=float(z), output=o)
            for v, z, o in zip(w, bias, out, strict=True)
        ],
        output_bias=b.bias.detach().cpu().tolist(),
    )


def fit(root, device):
    data, counts = states(root, {"train", "valid"})
    training = (data["human", "train"], data["pairs", "train"])
    validation = (data["human", "valid"], data["pairs", "valid"])
    if not all(training) or not all(validation):
        raise ValueError("Both splits need human outcomes and settled branch comparisons")
    if {f for rows in training for f, _ in rows}.intersection(
        f for rows in validation for f, _ in rows
    ):
        raise ValueError("Layout families overlap between training and validation")
    human_inputs, stars, human_weights, branch_inputs, left, right, difference, pair_weights = (
        training_rows(*training, device)
    )
    mu = human_inputs.mean(0).detach().cpu().double().numpy()
    scale = human_inputs.std(0).clamp(min=0.1).detach().cpu().double().numpy()
    mean = torch.as_tensor(mu, device=device, dtype=torch.float32)
    std = torch.as_tensor(scale, device=device, dtype=torch.float32)
    human_inputs = (human_inputs - mean) / std
    branch_inputs = (branch_inputs - mean) / std
    torch.manual_seed(101226)
    torch.use_deterministic_algorithms(True)
    torch.backends.cuda.matmul.allow_tf32 = False
    template = json.loads((root / "models/value.json").read_text())
    net = nn.Sequential(nn.Linear(human_inputs.shape[1], 32), nn.ReLU(), nn.Linear(32, 4)).to(
        device
    )
    levels = torch.arange(4, device=device, dtype=torch.float32)
    report = {
        "device": torch.cuda.get_device_name(device) if device.type == "cuda" else "cpu",
        "verified": counts,
        "targets": dict(
            official_human=Counter(stars.cpu().tolist()),
            action_pairs=len(difference),
            different=int((difference != 0).sum()),
        ),
        "validation": {},
        "weights": {},
    }

    def ce():
        loss = F.cross_entropy(net(human_inputs), stars, reduction="none")
        return (human_weights * loss).sum() / human_weights.sum()

    def metrics(mode, h):
        return evaluate(h, validation, 0.05 if mode == "joint" else 0.0)

    def save(name, h):
        checkpoint = dict(template, pvp_objective_head=h)
        p = root / f"{name}-value.json"
        p.write_text(json.dumps(checkpoint, separators=(",", ":")))
        report["weights"][name] = hashlib.sha256(p.read_bytes()).hexdigest()

    report["validation"]["stock_value_scoring"] = evaluate(
        template["pvp_head"], validation, base=True
    )

    def val_loss():
        h = export(net, mu, scale)
        ev = metrics("human", h)
        return ev["logloss"]["mean"]

    opt = torch.optim.AdamW(net.parameters(), lr=0.004, weight_decay=0.015)
    best = None
    for epoch in range(1, 151):
        loss = ce()
        opt.zero_grad()
        loss.backward()
        opt.step()
        if epoch in [10, 25, 50, 100, 150]:
            v = val_loss()
            if best is None or v < best[0]:
                best = v, copy.deepcopy(net.state_dict()), epoch
    net.load_state_dict(best[1])
    human = export(net, mu, scale)
    save("human", human)
    report["human_epoch"] = best[2]
    report["validation"]["human-scoring"] = metrics("human", human)
    # Keep production calibration while learning relative value on the very small feature changes a single move makes.
    if not torch.any(difference != 0):
        raise ValueError("Pairwise training requires settled branches with different star payouts")
    opt = torch.optim.AdamW(net.parameters(), lr=0.002, weight_decay=0.02)
    best = None
    for epoch in range(1, 201):
        score = net(branch_inputs).softmax(-1) @ levels
        delta = score[left] - score[right]
        decisive = difference != 0
        ties = ~decisive
        rank = (
            pair_weights[decisive]
            * F.softplus(-difference[decisive].sign() * delta[decisive] / 0.10)
        ).sum() / pair_weights[decisive].sum()
        tie = (pair_weights[ties] * (delta[ties] ** 2)).sum() / pair_weights[ties].sum().clamp_min(
            1e-12
        )
        loss = ce() + 0.8 * rank + 0.35 * tie
        opt.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 3)
        opt.step()
        if epoch in [10, 25, 50, 100, 200]:
            h = export(net, mu, scale)
            ev = metrics("joint", h)
            score = (
                ev["logloss"]["mean"]
                <= report["validation"]["stock_value_scoring"]["logloss"]["mean"],
                ev["decision_stars_saved"]["mean"],
                ev["decisive_order"]["mean"],
                -ev["logloss"]["mean"],
            )
            if best is None or score > best[0]:
                best = score, h, epoch
    joint = best[1]
    save("joint", joint)
    report["joint_epoch"] = best[2]
    report["validation"]["joint-margin"] = metrics("joint", joint)
    report["validation"]["joint-scoring"] = metrics("human", joint)
    r = report["validation"]
    report["selected"] = max(
        ["joint-margin", "joint-scoring", "human-scoring"],
        key=lambda m: r[m]["decision_stars_saved"]["mean"],
    )
    # Both files and the selected policy are frozen before evaluating any family in the test set.
    (root / "fit.json").write_text(json.dumps(report, indent=2))
    print(report["device"], report["selected"], report["weights"], flush=True)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--run",
        type=Path,
        required=True,
        help="Directory with frozen Mini weights, data/late manifests and native results",
    )
    parser.add_argument("--device", choices=("cuda", "cpu"), default="cuda")
    args = parser.parse_args()
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    fit(args.run.resolve(), torch.device(args.device))
