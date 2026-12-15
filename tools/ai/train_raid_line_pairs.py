"""Learn relative scores from settled native defence lines sharing an exact start.

One JSONL row is one replay with the split, family, start_digest, attack_sha256,
defence_sha256, command digest, stop, stars and frames from defence_line.
A policy comparison requires the stock controller after the first fork on
both sides. Full lines can also teach the separate fifth-reply scorer.
"""

import argparse
import copy
import gzip
import json
import math
from collections import Counter, defaultdict
from itertools import combinations
from pathlib import Path

import torch
from torch.nn import functional as F

if __package__:
    from .raid_defence_pairs import objective, training_mass
    from .search_raid_lines import outcome
    from .train_raid_star_self_play import ENTITY_FINISH
else:
    from raid_defence_pairs import objective, training_mass
    from search_raid_lines import outcome
    from train_raid_star_self_play import ENTITY_FINISH


def vector(values, size):
    if (
        not isinstance(values, list)
        or len(values) != size
        or any(type(v) not in (int, float) or not math.isfinite(v) for v in values)
    ):
        raise ValueError("Invalid native features")
    return tuple(values)


def first_difference(a, b):
    """Match the actual command history, including each intervening attack."""
    for i, (left, right) in enumerate(zip(a, b, strict=False)):
        if any(left[k] != right[k] for k in ("attack", "inputs", "legal", "stock")):
            raise ValueError("Position changed before the fork")
        if left["played"] != right["played"]:
            return i
        if left["after"] != right["after"] or left["policy_inputs"] != right["policy_inputs"]:
            raise ValueError("Inconsistent transition")
    raise ValueError("Different outcomes without a recorded fork")


def examples(games, *, line_credit=False):
    groups = defaultdict(dict)
    counts = Counter()
    for r in games:
        if r["split"] != "train":
            raise ValueError("Only training lines may supply labels")
        key = tuple(r[k] for k in ("family", "start_digest", "attack_sha256", "defence_sha256"))
        if any(not isinstance(k, str) or not k.strip() for k in (*key, r["digest"])):
            raise ValueError("Missing replay identity")
        if outcome(r) is None:
            counts["unfinished"] += 1
            continue
        frames = r["frames"]
        if len(frames) > 5 or any(f["reply"] != i + 1 for i, f in enumerate(frames)):
            raise ValueError("Expected the first five replies or an earlier terminal")
        if len(frames) == 5 and frames[-1]["played"] != frames[-1]["stock"]:
            raise ValueError("Expected stock continuation after four decisions")
        group = groups[key]
        if r["digest"] in group:
            other = group[r["digest"]]
            if other["stars"] != r["stars"] or other["frames"] != frames:
                raise ValueError("Conflicting records for one command history")
            counts["duplicates"] += 1
        else:
            group[r["digest"]] = r
    pending = defaultdict(set)
    for key, group in groups.items():
        for a, b in combinations(group.values(), 2):
            target = objective(a["stars"], b["stars"])
            if target is None:
                continue
            suffix = "" if target == "win" else "_stars"
            counts["contrasts" + suffix] += 1
            better, worse = (
                (a["frames"], b["frames"])
                if a["stars"] < b["stars"]
                else (b["frames"], a["frames"])
            )
            i = first_difference(better, worse)
            if i >= 4:
                raise ValueError("First divergence outside opening")
            for kind, idx, field, width in (
                ("policy", i, "policy_inputs", 105),
                ("leaf", 4, "inputs", 135),
            ):
                if (
                    kind == "policy"
                    and not line_credit
                    and any(
                        frame["played"] != frame["stock"]
                        for path in (better, worse)
                        for frame in path[i + 1 :]
                    )
                ):
                    counts["different_followups"] += 1
                    continue
                if min(len(better), len(worse)) <= idx:
                    counts["early_terminal"] += 1
                    continue
                x, y = vector(better[idx][field], width), vector(worse[idx][field], width)
                if x == y:
                    counts[kind + "_aliased"] += 1
                    continue
                # Several continuations can share the same first comparison.
                # Drop conflicts instead of counting repeated votes.
                pending[key, kind + suffix, min(x, y), max(x, y)].add(x < y)
    result = {"policy": [], "leaf": [], "policy_stars": [], "leaf_stars": []}
    for (key, kind, x, y), votes in pending.items():
        if kind.endswith("_stars") and (key, kind.removesuffix("_stars"), x, y) in pending:
            continue
        if len(votes) > 1:
            counts[kind + "_conflict"] += 1
            continue
        if False in votes:
            x, y = y, x
        result[kind].append((key[0], x, y))
    for k, data in result.items():
        counts[k + "_examples"] = len(data)
        counts[k + "_families"] = len({r[0] for r in data})
    return result, dict(counts)


def solve(pairs, device, hidden=None, *, star_pairs=()):
    """Regularized logistic comparisons. Each family has equal total weight."""
    if not pairs:
        raise ValueError("No win-changing training pairs")

    def tensor(x):
        return torch.as_tensor(x, device=device, dtype=torch.float64)

    _, x, y = zip(*pairs, *star_pairs, strict=True)
    mass = tensor(training_mass(pairs, star_pairs))
    x, y = tensor(x), tensor(y)
    if hidden is None:
        prior = x.new_zeros(x.size(1))
        scale = ((x - y).square() * mass[:, None]).sum(0).sqrt().clamp_min(0.05)
    else:
        matrix = tensor([h["weights"] for h in hidden])
        bias = tensor([h["bias"] for h in hidden])
        prior = tensor([h["output"] for h in hidden])
        x, y = (x @ matrix.T + bias).relu(), (y @ matrix.T + bias).relu()
        scale = torch.ones_like(prior)
    diff = (x - y) / scale
    delta = torch.zeros_like(prior, requires_grad=True)
    optimizer = torch.optim.LBFGS([delta], max_iter=100, line_search_fn="strong_wolfe")

    def closure():
        optimizer.zero_grad()
        loss = mass @ F.softplus(-(diff @ (prior + delta))) + 0.1 * delta.square().sum()
        if hidden is not None:
            loss = loss + 0.5 * (mass @ ((x @ delta).square() + (y @ delta).square()))
        if not torch.isfinite(loss):
            raise ValueError("Non-finite pair loss")
        loss.backward()
        return loss

    optimizer.step(closure)
    with torch.no_grad():
        if hidden is not None:
            limit = 0.1 * prior.norm()
            delta.mul_((limit / delta.norm().clamp_min(1e-12)).clamp_max(1.0))
        result = (prior + delta) / scale
        if not torch.isfinite(result).all():
            raise ValueError("Invalid fitted weights")
        return result.cpu().tolist()


def choose_line(weights, menus):
    """Score fifth-reply inputs from selector opponents only. Stock is first."""
    weights = vector(weights, 135)
    if not menus or not menus[0] or any(len(m) != len(menus[0]) for m in menus):
        raise ValueError("Incomplete selector panel")
    totals = [0.0] * len(menus[0])
    for menu in menus:
        for i, inputs in enumerate(menu):
            if inputs is None:
                return 0
            totals[i] += math.fsum(w * v for w, v in zip(weights, vector(inputs, 135), strict=True))
            if not math.isfinite(totals[i]):
                raise ValueError("Invalid selector score")
    return max(range(len(totals)), key=totals.__getitem__)


def fit(games, policy, device, *, line_credit=False):
    if policy["format"] != ENTITY_FINISH:
        raise ValueError("Expected a v10 entity policy")
    pairs, stats = examples(games, line_credit=line_credit)
    leaf = solve(pairs["leaf"], device, star_pairs=pairs["leaf_stars"])
    trained = copy.deepcopy(policy)
    values = solve(pairs["policy"], device, trained["hidden"], star_pairs=pairs["policy_stars"])
    for neuron, v in zip(trained["hidden"], values, strict=True):
        neuron["output"] = v
    return trained, leaf, stats


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("games", type=Path)
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", default="cpu", choices=("cpu", "cuda"))
    parser.add_argument(
        "--line-credit",
        action="store_true",
        help="Ablation only. Credit the first fork for later overrides.",
    )
    args = parser.parse_args()
    torch.set_num_threads(1)
    with (gzip.open if args.games.suffix == ".gz" else open)(args.games, "rt") as source:
        trained, leaf, stats = fit(
            map(json.loads, source),
            json.loads(args.policy.read_text()),
            args.device,
            line_credit=args.line_credit,
        )
    args.out.mkdir(parents=True, exist_ok=True)
    for name, value in (("policy", trained), ("leaf", leaf), ("coverage", stats)):
        (args.out / (name + ".json")).write_text(json.dumps(value, allow_nan=False) + "\n")
    print(stats)


if __name__ == "__main__":
    main()
