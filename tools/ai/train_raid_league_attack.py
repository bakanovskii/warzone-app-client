"""Refit a v9 policy from demonstrations or paid choices at a common attack prefix."""

import argparse
import gzip
import hashlib
import json
import os
from collections import Counter, defaultdict
from itertools import combinations
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn.utils.rnn import pad_sequence

WIDTH = 116
FORMAT = "warzone-self-play-policy-v9"
BATCH = 128
LABEL_MODES = ("demonstrations", "branches", "controlled")


def read_rows(paths):
    for path in paths:
        with (gzip.open if path.suffix == ".gz" else open)(path, "rt") as source:
            yield from map(json.loads, source)


def winners(row, stats):
    """Select all tied winners by stars and honor among playable, settled trajectories."""
    defender = row["defender"]
    trajectories = row["attack_trajectories"]
    opponents = row["opponents"]
    if not opponents or trajectories.keys() != opponents.keys():
        raise ValueError("Expected one trajectory per attack profile")
    ranked = {}
    moves = {}
    for profile, outcomes in opponents.items():
        if defender not in outcomes:
            raise ValueError(f"Missing outcome against {defender}")
        result = outcomes[defender]
        stats["games"] += 1
        payout = result["payout"]
        if payout is None or result.get("settled_at_stop") is not None:
            continue
        if result["termination"] != "terminal":
            raise ValueError("Only official terminal payouts can supervise the attacker")
        stars, honor = official_payout(result)
        stats["official"] += 1
        samples = []
        for step in trajectories[profile]:
            options, label = step["inputs"], step["chosen"]
            if type(label) is not int or not 0 <= label < len(options):
                raise ValueError("Invalid archived attack action index")
            if len(options) > 1:
                samples.append(step)
        if samples:
            ranked[profile] = (stars, honor)
            moves[profile] = samples
    if not ranked:
        return []
    best = max(ranked.values())
    tied = [key for key, rank in ranked.items() if rank == best]
    stats[f"paid_{best[0]}"] += 1
    stats["used"] += 1
    # Prefer successful demonstrations within a family, while retaining zero-star layouts.
    mass = (1.0 if best[0] else 0.1) / len(tied)
    steps = []
    for profile in tied:
        stats["winners"][profile] += 1
        for step in moves[profile]:
            options = np.asarray(step["inputs"], dtype=np.float32)
            if options.ndim != 2 or options.shape[1] != WIDTH or not np.isfinite(options).all():
                raise ValueError(f"Expected {WIDTH} finite inputs per attack action")
            steps.append((torch.from_numpy(options), step["chosen"], mass / len(moves[profile])))
    return steps


def check_digest(value, name):
    if (
        not isinstance(value, str)
        or len(value) != 64
        or any(c not in "0123456789abcdef" for c in value)
    ):
        raise ValueError(f"Expected a SHA-256 {name}")
    return value


def official_payout(result):
    payout = result["payout"]
    if (
        not isinstance(payout, dict)
        or type(payout.get("stars")) is not int
        or payout["stars"] not in range(4)
        or type(payout.get("honor")) is not int
    ):
        raise ValueError("Invalid raid payout")
    current = result.get("current_stars", payout["stars"])
    if type(current) is not int or current not in range(4) or payout["stars"] not in (0, current):
        raise ValueError("Paid attack result disagrees with board stars")
    return payout["stars"], payout["honor"]


def branch_stars(result, stats):
    """Only unmodified terminal payouts establish which played branch did better."""
    stats["games"] += 1
    if not isinstance(result, dict) or "payout" not in result or "termination" not in result:
        raise ValueError("Missing branch outcome")
    if "plies" in result and (type(result["plies"]) is not int or result["plies"] < 0):
        raise ValueError("Invalid branch duration")
    if result.get("settled_at_stop") is not None:
        stats["artificial"] += 1
        return None
    payout = result["payout"]
    if payout is None and result["termination"] in ("turn_limit", "repetition"):
        stats["unsettled"] += 1
        return None
    if result["termination"] != "terminal":
        raise ValueError("Invalid official branch payout")
    stars, _ = official_payout(result)
    stats["official"] += 1
    return stars


def branch_choice(step):
    """Join by native command, never by order in a profile-specific action list."""
    actions, inputs, chosen = step.get("actions"), step.get("inputs"), step.get("chosen")
    if (
        not isinstance(actions, list)
        or not isinstance(inputs, list)
        or len(actions) != len(inputs)
        or type(chosen) is not int
        or not 0 <= chosen < len(actions)
        or any(not isinstance(a, (dict, str)) or not a for a in actions)
    ):
        raise ValueError("Expected aligned full-trajectory actions, inputs and chosen index")
    keys = [json.dumps(a, sort_keys=True, allow_nan=False, separators=(",", ":")) for a in actions]
    if len(set(keys)) != len(keys):
        raise ValueError("Duplicate command at a branch")
    x = np.asarray(inputs, dtype=np.float32)
    if x.shape != (len(actions), WIDTH) or not np.isfinite(x).all():
        raise ValueError(f"Expected {WIDTH} finite inputs per attack action")
    # Keep only the selected vector and a permutation-invariant check of the full root.
    root = hashlib.sha256()
    for i in sorted(range(len(keys)), key=keys.__getitem__):
        root.update(keys[i].encode())
        root.update((x[i] + 0.0).tobytes())
    return root.digest(), keys[chosen], x[chosen].copy()


def branch_examples(row, stats, states, *, controlled):
    """Compare only actions actually played from the exact same prefix and defender.

    Branches rank whole continuations of different pilots. Controlled records
    instead contain only the forced decision, with a matching continuation_digest
    identifying the frozen post-decision pilot, memory, budget and seed.
    """
    defender = row["defender"]
    trajectories, opponents = row.get("attack_trajectories"), row.get("opponents")
    if (
        not isinstance(trajectories, dict)
        or not trajectories
        or not isinstance(opponents, dict)
        or trajectories.keys() != opponents.keys()
    ):
        raise ValueError("Expected attack trajectories and paired branch outcomes")
    roots = {}
    choices = defaultdict(dict)
    for profile, trajectory in trajectories.items():
        if (
            not isinstance(opponents[profile], dict)
            or defender not in opponents[profile]
            or not isinstance(trajectory, list)
        ):
            raise ValueError("Missing trajectory or branch defender")
        if controlled and len(trajectory) != 1:
            raise ValueError("Controlled branches require only the forced decision")
        result = opponents[profile][defender]
        stars = branch_stars(result, stats)
        last = -1
        for step in trajectory:
            if not isinstance(step, dict):
                raise ValueError("Invalid attack step")
            ply = step.get("ply")
            if (
                type(ply) is not int
                or ply <= last
                or ply % 2
                or ("plies" in result and ply >= result["plies"])
            ):
                raise ValueError("Invalid or repeated zero-based attack ply")
            last = ply
            state = check_digest(step.get("state_digest"), "state_digest")
            origin = (row["family"], ply)
            if states.setdefault(state, origin) != origin:
                raise ValueError("Attack state reused across families or plies")
            continuation = (
                check_digest(step.get("continuation_digest"), "continuation_digest")
                if controlled
                else None
            )
            root, command, vector = branch_choice(step)
            if roots.setdefault(state, root) != root:
                raise ValueError("Different action sets or features for the same attack state")
            actions = choices[state, continuation]
            if controlled and command in actions:
                raise ValueError("Repeated controlled action at the same state and continuation")
            actions.setdefault(command, (vector, []))[1].append(stars)

    groups = []
    for actions in choices.values():
        stats["observed_states"] += 1
        if len(actions) < 2:
            if controlled:
                raise ValueError(
                    "Missing controlled same-state alternative with matching continuation"
                )
            stats["no_alternative"] += 1
            continue
        pairs = []
        for left, right in combinations(sorted(actions), 2):
            a, scores_a = actions[left]
            b, scores_b = actions[right]
            # Multiple pilots can select the same action and diverge later.
            # Require strict dominance across all its observed continuations.
            if None in scores_a or None in scores_b:
                stats["incomplete_pairs"] += 1
            elif np.array_equal(a, b):
                stats["indistinguishable_pairs"] += 1
            elif min(scores_a) > max(scores_b) or min(scores_b) > max(scores_a):
                pairs.append(
                    (torch.from_numpy(np.stack([a, b])), int(min(scores_b) > max(scores_a)))
                )
            else:
                stats["tied_or_conflicting_pairs"] += 1
        if pairs:
            groups.append(pairs)
    stats["labelled_states"] += len(groups)
    stats["used"] += bool(groups)
    # Every usable defender and then every decision gets equal mass within its family.
    return [(x, y, 1 / (len(groups) * len(group))) for group in groups for x, y in group]


def examples(rows, *, discount_zero_star=False, attack_labels="demonstrations"):
    """Share family weight across defenders, optionally retaining the zero-star discount."""
    splits = {}
    states = {}
    layouts = {}
    defender_ids = {}
    if attack_labels not in LABEL_MODES or (
        discount_zero_star and attack_labels != "demonstrations"
    ):
        raise ValueError("Invalid attack labels or incompatible zero-star discount")
    seen = set()
    grouped = {}
    defenders = Counter()
    stats = {split: Counter(winners=Counter()) for split in ("train", "valid")}
    for row in rows:
        family, split, defender = row["family"], row["split"], row["defender"]
        if not all(isinstance(k, str) and k.strip() for k in (family, defender)):
            raise ValueError("Expected a family and defender name")
        if split not in stats or splits.setdefault(family, split) != split:
            raise ValueError(f"Invalid or overlapping split for {family}")
        if "layout_digest" in row:
            layout = check_digest(row["layout_digest"], "layout_digest")
            if layouts.setdefault(layout, family) != family:
                raise ValueError("Repeated layout under a different family")
        if "defence_sha256" in row:
            identity = check_digest(row["defence_sha256"], "defence_sha256")
            if defender_ids.setdefault(defender, identity) != identity:
                raise ValueError("Defender changed under a fixed name")
        key = (family, defender)
        if key in seen:
            raise ValueError(f"Duplicate raid family and defender {key}")
        seen.add(key)
        counts = stats[split]
        counts["rows"] += 1
        defenders[family] += 1
        if attack_labels == "demonstrations":
            samples = winners(row, counts)
        else:
            samples = branch_examples(row, counts, states, controlled=attack_labels == "controlled")
        grouped.setdefault(family, []).extend(samples)

    data = {split: [] for split in stats}
    for family, steps in grouped.items():
        split = splits[family]
        counts = stats[split]
        counts["families"] += 1
        if not steps:
            counts["missing_families"] += 1
            continue
        counts["used_families"] += 1
        counts["positions"] += len(steps)
        # Unit normalization cancels the 0.1 factor when every example is a loss.
        # With the discount enabled each defender gets a fixed share. A missing
        # demonstration contributes no weight, even when other defenders settled.
        total = defenders[family] if discount_zero_star else sum(w for _, _, w in steps)
        data[split].extend((x, label, weight / total) for x, label, weight in steps)
    if not all(data.values()):
        if attack_labels != "demonstrations":
            raise ValueError(
                f"Both train and valid require paid same-state alternatives. Counts {stats}"
            )
        raise ValueError("Both train and valid require paid trajectories with choices")
    return data["train"], data["valid"], stats


def batches(data, device, indices):
    """Keep the ragged dataset on the CPU and pad only the current minibatch."""
    for start in range(0, len(indices), BATCH):
        items = [data[i] for i in indices[start : start + BATCH]]
        inputs, labels, weights = zip(*items, strict=True)
        x = pad_sequence(inputs, batch_first=True)
        mask = torch.arange(x.shape[1])[None, :] < torch.tensor(list(map(len, inputs)))[:, None]
        yield (
            x.to(device),
            mask.to(device),
            torch.tensor(labels, device=device),
            torch.tensor(weights, device=device),
        )


def network(model, device):
    hidden = model["hidden"]
    if (
        model["format"] != FORMAT
        or not 1 <= len(hidden) <= 128
        or type(model["training_battles"]) is not int
        or model["training_battles"] <= 0
    ):
        raise ValueError("Expected an archived v9 attack policy")
    net = nn.Sequential(
        nn.Linear(WIDTH, len(hidden)), nn.ReLU(), nn.Linear(len(hidden), 1, bias=False)
    )
    with torch.no_grad():
        for key, param in (
            ("weights", net[0].weight),
            ("bias", net[0].bias),
            ("output", net[2].weight[0]),
        ):
            values = torch.tensor([unit[key] for unit in hidden], dtype=torch.float32)
            if values.shape != param.shape or not (values.abs() <= 100).all():
                raise ValueError(f"Invalid native attack policy {key}")
            param.copy_(values)
    return net.to(device)


def export(parent, net):
    units = zip(
        net[0].weight.tolist(), net[0].bias.tolist(), net[2].weight[0].tolist(), strict=True
    )
    return dict(parent, hidden=[dict(weights=w, bias=b, output=o) for w, b, o in units])


def log_policy(net, x, mask):
    return net(x).squeeze(-1).masked_fill(~mask, -1e5).log_softmax(-1)


@torch.no_grad()
def evaluate(net, data, device):
    total = torch.zeros(3, device=device)
    for x, mask, labels, weights in batches(data, device, range(len(data))):
        p = log_policy(net, x, mask)
        total[0] -= (p.gather(1, labels[:, None])[:, 0] * weights).sum()
        total[1] += weights.sum()
        total[2] += (p.argmax(-1) == labels).sum()
    return dict(loss=float(total[0] / total[1]), matched=int(total[2]), positions=len(data))


def fit(parent, train, valid, device, seed, epochs=16):
    anchor = network(parent, device).requires_grad_(False)
    before = evaluate(anchor, valid, device)
    history = []
    # A fixed divisor preserves family weights even when a batch contains short trajectories.
    scale = len(train) / (min(len(train), BATCH) * sum(w for _, _, w in train))
    best = None
    for penalty in (0.2, 0.8):
        model = network(parent, device)
        optimizer = torch.optim.AdamW(model.parameters(), lr=0.0004)
        generator = torch.Generator().manual_seed(seed)
        for epoch in range(1, epochs + 1):
            order = torch.randperm(len(train), generator=generator).tolist()
            for x, mask, labels, weights in batches(train, device, order):
                p = log_policy(model, x, mask)
                target = log_policy(anchor, x, mask)
                nll = -p.gather(1, labels[:, None])[:, 0]
                kl = (target.exp() * (target - p)).sum(-1)
                loss = ((nll + penalty * kl) * weights).sum() * scale
                optimizer.zero_grad(set_to_none=True)
                loss.backward()
                nn.utils.clip_grad_norm_(model.parameters(), 3, error_if_nonfinite=True)
                optimizer.step()
            item = dict(epoch=epoch, penalty=penalty, **evaluate(model, valid, device))
            history.append(item)
            if best is None or item["loss"] < best["loss"]:
                best = item
                elected = export(parent, model)
    check = evaluate(network(elected, device), valid, device)
    if any(check[k] != best[k] for k in check):
        raise ValueError("Exported policy does not reproduce validation scores")
    return elected, dict(before=before, selected=best, history=history)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--parent", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    parser.add_argument("--seed", type=int, default=121226)
    parser.add_argument(
        "--attack-labels",
        choices=LABEL_MODES,
        default="demonstrations",
        help="branches compares played continuations. controlled requires matched continuation digests.",
    )
    parser.add_argument(
        "--discount-zero-star",
        action="store_true",
        help="Keep a 0.1 multiplier on zero-star demonstrations even with a single defender.",
    )
    parser.add_argument("rows", type=Path, nargs="+")
    args = parser.parse_args()
    os.umask(0o077)
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    torch.manual_seed(args.seed)
    train, valid, stats = examples(
        read_rows(args.rows),
        discount_zero_star=args.discount_zero_star,
        attack_labels=args.attack_labels,
    )
    print(stats, flush=True)
    parent = json.loads(args.parent.read_text())
    model, report = fit(parent, train, valid, args.device, args.seed)
    report.update(
        stats=stats,
        seed=args.seed,
        device=args.device,
        discount_zero_star=args.discount_zero_star,
        attack_labels=args.attack_labels,
        parent_sha256=digest(args.parent),
        inputs={str(p): digest(p) for p in args.rows},
    )
    args.out.mkdir(exist_ok=True, parents=True)
    for name, result in (("attack", model), ("fit", report)):
        (args.out / f"{name}.json").write_text(json.dumps(result, allow_nan=False) + "\n")
    print(report["before"], report["selected"])


if __name__ == "__main__":
    main()
