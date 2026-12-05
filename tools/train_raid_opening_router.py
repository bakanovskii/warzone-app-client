#!/usr/bin/env python3
"""Choose one frozen defence controller per deployment, from paired raid outcomes."""

import argparse
import json
import os
from collections import Counter, defaultdict
from pathlib import Path

import torch
from torch import nn
from torch.nn import functional as F
from train_raid_patterns import compressed_rows, digest, layout_key, paired_layouts, write_json

ATTACKERS = ("archived_attack", "routes")
CONTROLLERS = ("siege", "PUCT96", "prior-policy")


def input_rows(folder):
    paths = sorted(Path(folder).glob("*.jsonl.gz"))
    if not paths:
        raise ValueError(f"No completed arena shards at {folder}")
    return paths


def load_split(spec):
    starts = Path(spec["starts"])
    with starts.open() as stream:
        metadata = {}
        for line in stream:
            row = json.loads(line)
            opponent = row["mission"].get("opponent")
            terms = opponent["honor"] if opponent is not None else [-100, 33, 67, 100]
            scale = max(1, *map(abs, terms))
            raid = row["raid"]
            if raid in metadata:
                raise ValueError(f"Duplicate raid {raid} in {starts}")
            metadata[raid] = (layout_key(row["position"]), row["bot"], scale)

    provenance = [starts]
    vectors = {}
    for path in input_rows(spec["features"]):
        provenance.append(path)
        for row in compressed_rows(path):
            if row["raid"] in vectors:
                raise ValueError(f"{path} duplicates a feature vector")
            vectors[row["raid"]] = row["features"]
    if vectors.keys() != metadata.keys():
        raise ValueError(f"Unexpected set of openings in {spec['features']}")
    if "probes" in spec:
        seen = set()
        for path in input_rows(spec["probes"]):
            provenance.append(path)
            for row in compressed_rows(path):
                raid = row["raid"]
                if raid not in vectors or raid in seen:
                    raise ValueError(f"Unexpected prefix for raid {raid}")
                seen.add(raid)
                for attack in ATTACKERS:
                    outcomes = row["opponents"][attack]
                    baseline = outcomes[CONTROLLERS[0]]["opening_probe"]
                    vectors[raid].extend(baseline)
                    for controller in CONTROLLERS[1:]:
                        alternative = outcomes[controller]["opening_probe"]
                        vectors[raid].extend(
                            delta - original
                            for delta, original in zip(alternative, baseline, strict=True)
                        )
        if seen != vectors.keys():
            raise ValueError(f"Missing prefixes for {spec['features']}")

    games = defaultdict(dict)
    for source in spec["matches"]:
        for path in input_rows(source["folder"]):
            provenance.append(path)
            for row in compressed_rows(path):
                raid = row["raid"]
                if raid not in metadata:
                    raise ValueError(f"{path} includes raid {raid} outside the selected split")
                style = source["format"]
                if style == "teacher":
                    outcomes = {k: {"siege": v["original"]} for k, v in row["teacher"].items()}
                elif style == "pattern":
                    outcomes = {
                        k: {"PUCT96": v["parent"], "prior-policy": v["candidate"]}
                        for k, v in row["matches"].items()
                    }
                elif style == "opponents":
                    outcomes = row["opponents"]
                else:
                    raise ValueError(f"Unknown tournament format {style}")
                for attack, entries in outcomes.items():
                    if attack not in ATTACKERS:
                        raise ValueError(f"Unexpected attacker {attack}")
                    for controller, game in entries.items():
                        if controller not in CONTROLLERS:
                            continue
                        key = raid, attack
                        payout = game["payout"]
                        if controller in games[key] and games[key][controller] != payout:
                            raise ValueError(f"Conflicting payout at {raid} {attack} {controller}")
                        games[key][controller] = payout
    expected = {(raid, attack) for raid in metadata for attack in ATTACKERS}
    if games.keys() != expected or any(set(g) != set(CONTROLLERS) for g in games.values()):
        raise ValueError(f"Missing controllers or actors for {starts}")
    return metadata, vectors, games, {str(p): digest(p) for p in provenance}


def make_tensors(split, device):
    meta, features, games, _ = split
    ids = sorted(meta)
    x = torch.tensor([features[raid] for raid in ids], dtype=torch.float32, device=device)
    target, mask, conservative, complete = [], [], [], []
    layout_sizes = Counter(base for base, _, _ in meta.values())
    weights = []
    for raid in ids:
        base, _, scale = meta[raid]
        weights.append(1 / layout_sizes[base])
        values = [[games[raid, side][name] for side in ATTACKERS] for name in CONTROLLERS]
        ready = all(p is not None for profile in values for p in profile)
        baseline = values[0]
        savings, present = [], []
        choice, gain = 0, 0
        for i, profile in enumerate(values[1:], 1):
            valid = [
                a is not None and b is not None for a, b in zip(baseline, profile, strict=True)
            ]
            change = [
                (a["honor"] - b["honor"]) / scale if good else 0
                for a, b, good in zip(baseline, profile, valid, strict=True)
            ]
            savings.extend(change)
            present.extend(valid)
            if ready and min(change) >= 0 and sum(change) > gain:
                choice, gain = i, sum(change)
        target.append(savings)
        mask.append(present)
        conservative.append(choice)
        complete.append(ready)
    return (
        ids,
        x,
        torch.tensor(target, device=device),
        torch.tensor(mask, device=device),
        torch.tensor(conservative, device=device),
        torch.tensor(complete, device=device),
        torch.tensor(weights, device=device),
    )


def train(train_data, check_data, args, relative):
    torch.manual_seed(args.seed)
    _, x, changes, observed, safe, complete, w = train_data
    _, vx, val_changes, val_observed, val_safe, val_complete, vw = check_data
    mean = x.mean(0)
    scale = x.std(0, unbiased=False).clamp_min(0.1)
    xx, vv = (x - mean) / scale, (vx - mean) / scale
    model = nn.Sequential(
        nn.Linear(x.shape[1], 48), nn.ReLU(), nn.Linear(48, 4 if relative else 3)
    ).to(x.device)
    opt = torch.optim.AdamW(model.parameters(), lr=0.003, weight_decay=0.03)

    def loss(scores, deltas, mask, selected, matched, weights):
        if relative:
            active = weights[:, None] * mask
            return (
                F.smooth_l1_loss(scores, deltas, reduction="none") * active
            ).sum() / active.sum()
        active = weights * matched
        return (F.cross_entropy(scores, selected, reduction="none") * active).sum() / active.sum()

    best = None
    for epoch in range(1, args.epochs + 1):
        opt.zero_grad()
        loss(model(xx), changes, observed, safe, complete, w).backward()
        opt.step()
        with torch.no_grad():
            error = float(loss(model(vv), val_changes, val_observed, val_safe, val_complete, vw))
        if best is None or error < best[0]:
            best = (
                error,
                epoch,
                {name: p.detach().clone() for name, p in model.state_dict().items()},
            )
    error, epoch, checkpoint = best
    model.load_state_dict(checkpoint)
    with torch.no_grad():
        first = model[0].weight / scale
        bias = model[0].bias - first @ mean
        family = "relative" if relative else "safe-choice"
        weights = {
            "format": "warzone-raid-opening-router-v1",
            "mode": family,
            "hidden": [
                {"weights": v, "bias": b, "output": o}
                for v, b, o in zip(
                    first.tolist(), bias.tolist(), model[2].weight.T.tolist(), strict=True
                )
            ],
            "output_bias": model[2].bias.tolist(),
        }
    return model, mean, scale, weights, {"validation_loss": error, "epoch": epoch}


@torch.no_grad()
def choose(model, relative, mean, scale, tensor):
    ids, x, *_ = tensor
    scores = model((x - mean) / scale)
    if relative:
        outcomes = scores.reshape(-1, 2, 2)
        predicted_gain = outcomes.sum(-1).masked_fill((outcomes < 0).any(-1), float("-inf"))
        scores = torch.cat((predicted_gain.new_zeros((len(predicted_gain), 1)), predicted_gain), -1)
    return dict(zip(ids, map(CONTROLLERS.__getitem__, scores.argmax(-1).tolist()), strict=True))


def compare(split, picks, seed):
    meta, _, games, _ = split
    selections = Counter(picks.values())
    groups = defaultdict(lambda: defaultdict(list))
    for raid, (base, bot, _) in meta.items():
        for attacker in ATTACKERS:
            payouts = games[raid, attacker]
            for label in ("all", "bots" if bot else "players", attacker):
                groups[label][base].append((payouts["siege"], payouts[picks[raid]]))
    return {
        "selected": selections,
        "paired": {key: paired_layouts(group, seed) for key, group in groups.items()},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), required=True)
    parser.add_argument("--epochs", type=int, default=80)
    parser.add_argument("--seed", type=int, default=512202611)
    parser.add_argument("--dev-only", action="store_true")
    args = parser.parse_args()
    if args.epochs < 1:
        parser.error("--epochs must be positive")
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.use_deterministic_algorithms(True)
    torch.set_num_threads(2)
    spec = json.loads(args.manifest.read_text())
    names = ("train", "check") if args.dev_only else ("train", "check", "held")
    splits = {name: load_split(spec[name]) for name in names}
    bases = {name: {item[0] for item in split[0].values()} for name, split in splits.items()}
    for i, current in enumerate(names):
        if any(bases[current] & bases[previous] for previous in names[:i]):
            raise ValueError("A base occurs in more than one router split")
    tensor = {name: make_tensors(split, args.device) for name, split in splits.items()}
    for name in ("train", "check"):
        if not tensor[name][3].any() or not tensor[name][5].any():
            raise ValueError(f"No completed pairs in {name}")
    args.out.mkdir(parents=True, exist_ok=True)
    summary = {}
    for relative in (True, False):
        net, mean, scale, weights, fit = train(tensor["train"], tensor["check"], args, relative)
        name = weights["mode"]
        write_json(args.out / f"{name}.json", weights)
        summary[name] = dict(
            fit,
            check=compare(
                splits["check"], choose(net, relative, mean, scale, tensor["check"]), args.seed
            ),
        )
        if "held" in splits:
            held_choice = choose(net, relative, mean, scale, tensor["held"])
            write_json(args.out / f"{name}-held-choices.json", held_choice)
            summary[name]["held"] = compare(splits["held"], held_choice, args.seed)
        print(
            name,
            {
                k: v["paired"]["all"]["paired_score_pct"]
                for k, v in summary[name].items()
                if k in {"check", "held"}
            },
            flush=True,
        )
    write_json(
        args.out / "result.json",
        {
            "device": args.device,
            "seed": args.seed,
            "epochs": args.epochs,
            "manifest_sha256": digest(args.manifest),
            "trainer_sha256": digest(Path(__file__)),
            "splits": {
                name: {"layouts": len(bases[name]), "raids": len(split[0]), "sources": split[3]}
                for name, split in splits.items()
            },
            "router": summary,
        },
    )


if __name__ == "__main__":
    main()
