"""Refine late attack choices or the v9 Finish column from official league payouts."""

import argparse
import copy
import json
import os
from collections import Counter, defaultdict
from pathlib import Path

import numpy as np
import torch
import train_raid_league_attack as league
from train_raid_rescue import signature

MODES = ("late", "star", "finish")
STARS, FINISH = 104, 109


def decision(step, stars, mode):
    """Return one supervised choice or None. ArchivedAttackContext encodes stars / 3."""
    options, label, ply = step["inputs"], step["chosen"], step["ply"]
    if type(ply) is not int or ply < 0 or type(label) is not int or not 0 <= label < len(options):
        raise ValueError("Invalid attack decision")
    if len(options) < 2 or (mode != "finish" and ply < 24):
        return None
    x = np.asarray(options, dtype=np.float32)
    if x.shape != (len(options), league.WIDTH) or not np.isfinite(x).all():
        raise ValueError("Invalid v9 action features")
    current = round(float(x[0, STARS]) * 3)
    flags = x[:, FINISH]
    if (
        current not in range(4)
        or not np.allclose(x[:, STARS], current / 3, atol=1e-6)
        or not ((flags == 0) | (flags == 1)).all()
        or flags.sum() > 1
    ):
        raise ValueError("Invalid Finish indicator or inconsistent star count")
    if mode == "finish":
        # A chosen Finish reveals nothing about the alternative continuation.
        if flags[label] or not flags.any() or current == stars:
            return None
        return torch.from_numpy(x[[label, int(flags.argmax())]]), int(stars < current)
    if mode == "star":
        banked = flags[label] and stars == current
        if current < 1 or (stars <= current and not banked):
            return None
    return torch.from_numpy(x), label


def examples(rows, mode):
    if mode not in MODES:
        raise ValueError("Unknown training mode")
    stats = {split: Counter() for split in ("train", "valid")}
    splits, best = {}, {}
    decisions = defaultdict(dict)
    for row in rows:
        family, split, defender = row["family"], row["split"], row["defender"]
        if not all(isinstance(s, str) and s.strip() for s in (family, defender)):
            raise ValueError("Expected a family and defender")
        if split not in stats or splits.setdefault(family, split) != split:
            raise ValueError(f"Invalid or overlapping split for {family}")
        counts = stats[split]
        counts["rows"] += 1
        trajectories = row["attack_trajectories"]
        if not row["opponents"] or row["opponents"].keys() != trajectories.keys():
            raise ValueError("Expected a trajectory for each opponent")
        for profile, outcomes in row["opponents"].items():
            counts["games"] += 1
            if defender not in outcomes:
                raise ValueError("Missing selected defender")
            result = outcomes[defender]
            payout = result["payout"]
            if payout is None or result.get("settled_at_stop"):
                continue
            stars, honor = payout["stars"], payout["honor"]
            if (
                result["termination"] != "terminal"
                or type(stars) is not int
                or stars not in range(4)
                or type(honor) is not int
            ):
                raise ValueError("Invalid official payout")
            counts["official"] += 1
            if mode != "finish":
                rank = (stars, honor)
                if stars == 0 or family in best and rank < best[family]:
                    continue
                if family not in best or rank > best[family]:
                    best[family] = rank
                    decisions[family].clear()
            for step in trajectories[profile]:
                item = decision(step, stars, mode)
                if item is None:
                    continue
                x, label = item
                key = signature([(x, label, 1.0)])
                if key in decisions[family]:
                    counts["duplicates"] += 1
                else:
                    decisions[family][key] = item
    data = {s: [] for s in stats}
    for family, split in sorted(splits.items()):
        counts = stats[split]
        counts["families"] += 1
        choices = decisions[family]
        if choices:
            counts["used_families"] += 1
        for x, label in choices.values():
            data[split].append((x, label, 1.0 / len(choices)))
            counts["positions"] += 1
            counts["finish" if x[label, FINISH] else "continue"] += 1
    return data["train"], data["valid"], stats


def export(parent, net, mode):
    if mode != "finish":
        return league.export(parent, net)
    # Preserve the exact original JSON numbers for every frozen parameter.
    model = copy.deepcopy(parent)
    for unit, v in zip(model["hidden"], net[0].weight[:, FINISH].tolist(), strict=True):
        unit["weights"][FINISH] = v
    return model


def fit(parent, train, valid, mode, device, seed=121232, epochs=12):
    if not train or not valid:
        raise ValueError("Need usable decisions in both train and valid")
    torch.manual_seed(seed)
    anchor = league.network(parent, device).requires_grad_(False)
    before = league.evaluate(anchor, valid, device)
    scale = len(train) / (min(league.BATCH, len(train)) * sum(w for _, _, w in train))
    history = []
    best = None
    for lr in (0.0005, 0.002) if mode == "finish" else (0.00003, 0.00015):
        net = league.network(parent, device)
        if mode == "finish":
            net.requires_grad_(False)
            net[0].weight.requires_grad_(True)
            mask = torch.zeros_like(net[0].weight)
            mask[:, FINISH] = 1
            net[0].weight.register_hook(mask.mul)
        # No weight decay, so zeroed gradients keep all other columns unchanged.
        optimizer = torch.optim.Adam(net.parameters(), lr=lr)
        generator = torch.Generator().manual_seed(seed)
        for epoch in range(1, epochs + 1):
            order = torch.randperm(len(train), generator=generator).tolist()
            for x, exists, y, w in league.batches(train, device, order):
                p = league.log_policy(net, x, exists)
                original = league.log_policy(anchor, x, exists)
                nll = -p.gather(1, y[:, None])[:, 0]
                kl = (original.exp() * (original - p)).sum(1)
                loss = ((nll + 0.5 * kl) * w).sum() * scale
                optimizer.zero_grad(set_to_none=True)
                loss.backward()
                torch.nn.utils.clip_grad_norm_(net.parameters(), 3, error_if_nonfinite=True)
                optimizer.step()
            item = dict(epoch=epoch, lr=lr, penalty=0.5, **league.evaluate(net, valid, device))
            history.append(item)
            if best is None or item["loss"] < best["loss"]:
                best = item
                elected = export(parent, net, mode)
    check = league.evaluate(league.network(elected, device), valid, device)
    if any(check[k] != best[k] for k in check):
        raise ValueError("Exported policy does not reproduce validation scores")
    return elected, dict(before=before, selected=best, history=history)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--parent", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    parser.add_argument("--seed", type=int, default=121232)
    parser.add_argument("--mode", choices=MODES, required=True)
    parser.add_argument("rows", type=Path, nargs="+")
    args = parser.parse_args()
    os.umask(0o077)
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    train, valid, stats = examples(league.read_rows(args.rows), args.mode)
    print(json.dumps(stats), flush=True)
    if not train or not valid:
        parser.error("Need usable decisions in both train and valid")
    model, report = fit(
        json.loads(args.parent.read_text()), train, valid, args.mode, args.device, args.seed
    )
    report.update(
        stats=stats,
        mode=args.mode,
        seed=args.seed,
        device=args.device,
        parent_sha256=league.digest(args.parent),
        inputs={str(p): league.digest(p) for p in args.rows},
    )
    args.out.mkdir(exist_ok=True, parents=True)
    for name, obj in (("attack", model), ("fit", report)):
        (args.out / f"{name}.json").write_text(json.dumps(obj, allow_nan=False) + "\n")
    print(report["before"], report["selected"], flush=True)


if __name__ == "__main__":
    main()
