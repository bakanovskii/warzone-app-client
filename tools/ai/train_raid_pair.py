"""Fit a defence comparison model on verified native menus with a fixed decision rule."""

import argparse
import hashlib
import json
import os
from collections import Counter, defaultdict
from pathlib import Path

os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")

import torch
from torch.nn import functional as F
from torch.nn.utils.rnn import pad_sequence

if __package__:
    from .prepare_raid_choices import merge_decisions, records
    from .raid_pair import (
        RaidPair,
        choose_pair,
        joint_targets,
        menu_loss,
        pair_inputs,
        utility_loss,
    )
else:
    from prepare_raid_choices import merge_decisions, records
    from raid_pair import RaidPair, choose_pair, joint_targets, menu_loss, pair_inputs, utility_loss


def digest(path):
    with path.open("rb") as source:
        h = hashlib.sha256()
        for block in iter(lambda: source.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def prepare(rows, context, phase_starts=()):
    if any(type(x) is not int or not 2 <= x <= 320 for x in phase_starts) or list(
        phase_starts
    ) != sorted(set(phase_starts)):
        raise ValueError("Phase starts must be increasing integers from 2 to 320")
    groups = defaultdict(list)
    families = {}
    seen = set()
    layouts = {}
    attacks_by_continuation = {}
    parent_by_continuation = {}
    for row in rows:
        key = tuple(row[k] for k in ("family", "placement", "reply"))
        if (*key, row["attack"]) in seen:
            raise ValueError("Merge repeated decisions before training")
        seen.add((*key, row["attack"]))
        split = row["split"]
        if split not in ("train", "valid") or families.setdefault(key[0], split) != split:
            raise ValueError("Overlapping family or forbidden split")
        if "layout_digest" in row:
            geom = row["layout_digest"]
            if not geom or layouts.setdefault(geom, key[0]) != key[0]:
                raise ValueError("Layout occurs under multiple families")
        if context:
            continuation = row.get("continuation")
            if not isinstance(continuation, str) or not continuation.strip():
                raise ValueError("Missing defence continuation")
            if parent_by_continuation.setdefault(continuation, row.get("match_parent")) != row.get(
                "match_parent"
            ):
                raise ValueError("Different parents under one continuation")
            a = row.get("attack_sha256")
            identity = (continuation, row["attack"])
            if attacks_by_continuation.setdefault(identity, a) != a:
                raise ValueError("Opponent weights changed under one continuation")
        if not row.get("local") or len(row["actions"]) > 256:
            raise ValueError("Missing local features or excessive menu")
        if context:
            n = len(row["actions"])
            if (
                not row.get("prefix")
                or not row.get("continuation")
                or row.get("mix_action") != row["actions"][0]
                or type(row.get("budget_before")) is not int
                or not 1 <= row["budget_before"] <= 8
                or type(row.get("played_index")) is not int
                or not 0 <= row["played_index"] < n
                or len(row.get("courses", [])) != n
                or len(row.get("stops", [])) != n
                or type(row.get("already_conceded")) is not int
                or row.get("already_conceded") not in range(4)
                or not 1 <= row["reply"] <= 320
            ):
                raise ValueError("Incomplete trajectory metadata")
            for stop, y in zip(row["stops"], row["y"], strict=True):
                if stop not in ("terminal", "turn_limit", "repetition", "unplayed") or (
                    stop == "terminal"
                ) != (y is not None):
                    raise ValueError("Inconsistent official payout")
        fields = (
            "actions",
            "stock",
            "history",
            "x",
            "local",
            "terminal",
            "prefix",
            "courses",
            "continuation",
            "match_parent",
            "layout_digest",
            "budget_before",
            "already_conceded",
            "played_index",
        )
        signature = json.dumps([row.get(k) for k in fields], sort_keys=True, allow_nan=False)
        groups[(*key, hashlib.sha256(signature.encode()).digest())].append(row)
        row["labels"] = torch.tensor([-1 if v is None else v for v in row["y"]])
        row["features"] = torch.tensor(
            [
                x + row["history"] + local
                for x, local in zip(row.pop("x"), row.pop("local"), strict=True)
            ],
            dtype=torch.float64,
        )
    for group in groups.values():
        if len(group) > 2:
            raise ValueError("Specify exactly two reference attacks for joint supervision")
        if len(group) == 2 and any("attack_sha256" in r for r in group):
            stamps = {r.get("attack_sha256") for r in group}
            if len(stamps) != 2 or not all(stamps):
                raise ValueError("Joint labels need two identified opponents")
        for i, r in enumerate(group):
            r["other"] = (
                group[1 - i]["labels"] if len(group) == 2 else torch.full_like(r["labels"], -2)
            )
    result = {}
    for split in ("train", "valid"):
        data = [r for r in rows if r["split"] == split]
        starts = phase_starts if split == "train" else ()

        def phase(r, starts=starts):
            return sum(r["reply"] >= start for start in starts)

        counts = Counter((phase(r), r["family"], r["attack"]) for r in data)
        attacks = Counter((p, f) for p, f, _ in counts)
        phases = Counter(p for p, _ in attacks)
        if starts and len(phases) != len(starts) + 1:
            raise ValueError("Training data missing a requested phase")
        for r in data:
            p, f = phase(r), r["family"]
            r["weight"] = len(data) / (
                len(phases) * phases[p] * attacks[p, f] * counts[p, f, r["attack"]]
            )
        result[split] = data
    if not result["train"]:
        raise ValueError("No train families")
    return result


def normalization(parent, train):
    # Local statistics use one unit of mass per family, then equal mass per opponent.
    first, second = torch.zeros(2, 56, dtype=torch.float64)
    for r in train:
        v = r["features"][:, 151:]
        first += r["weight"] * v.mean(0) / len(train)
        second += r["weight"] * v.square().mean(0) / len(train)
    scale = (second - first.square()).clamp_min(0).sqrt().clamp_min(0.01)
    return tuple(
        torch.tensor(parent[k] + v.tolist(), dtype=torch.float64)
        for k, v in (("center", first), ("scale", scale))
    )


def batch(rows, parent, norm, context):
    def pad(key):
        return pad_sequence([r[key] for r in rows], batch_first=True, padding_value=-2)

    stars, other = pad("labels"), pad("other")
    t = pad_sequence(
        [torch.tensor([v if v is not None else -1 for v in r["terminal"]]) for r in rows],
        batch_first=True,
        padding_value=-1,
    )
    stock = F.one_hot(torch.tensor([r["stock_index"] for r in rows]), stars.size(1)).bool()
    x = ((pad("features") - norm[0]) / norm[1]).clamp(-5, 5)

    def linear(block, v):
        return F.linear(v, x.new_tensor(block["weights"]), x.new_tensor(block["bias"]))

    base = pad("features")[:, :, :151]
    base = ((base - base.new_tensor(parent["center"])) / base.new_tensor(parent["scale"])).clamp(
        -5, 5
    )
    z = linear(parent, F.relu(linear(parent["hidden"], base)))
    utility = x.new_tensor([0.0, 7 / 3, 8 / 3, 3.0])
    costs = torch.where(t >= 0, utility[t], z.softmax(-1) @ utility) - 0.1 * stock
    if not torch.isfinite(x).all() or not torch.isfinite(costs).all():
        raise ValueError("Nonfinite features or parent scores")
    if ((costs < costs[:, :1] - 1e-8) & (stars != -2)).any():
        raise ValueError("First command disagrees with frozen Mix parent")
    args = (
        {k: torch.tensor([r[k] for r in rows]) for k in ("reply", "budget_before")}
        if context
        else {}
    )
    return dict(
        pairs=pair_inputs(x, stock, costs, **args),
        stars=stars,
        other=other,
        terminal=t,
        stock=stock,
        weight=torch.tensor([r["weight"] for r in rows]),
    )


def opportunities(b):
    """Count menus with a verified alternative under the native terminal mask."""
    y = b["stars"]
    base = y[:, :1]
    allowed = (y >= 0) & (base >= 0) & (b["terminal"] <= 0) & (b["terminal"][:, :1] != 0)
    allowed[:, 0] = False
    rescue = (allowed & (base > 0) & (y == 0)).any(1)
    risk = (allowed & (base == 0) & (y > 0)).any(1)
    return allowed, rescue, risk


def summarize(rows, batches):
    counts = Counter(families=len({r["family"] for r in rows}), menus=len(rows))
    rescue_families = set()
    offset = 0
    for b in batches:
        y, v = b["stars"], b["other"]
        target, valid = joint_targets(y, v)
        allowed, rescue, risk = opportunities(b)
        rescue_families.update(
            rows[offset + i]["family"] for i in rescue.nonzero().flatten().tolist()
        )
        offset += len(y)
        counts.update(
            comparable=int(allowed.sum()),
            comparable_menus=int(allowed.any(1).sum()),
            rescue_menus=int(rescue.sum()),
            risk_menus=int(risk.sum()),
            opposite_joint_labels=int(
                (valid & (target[..., 1] > 0) & (y[:, :1] > 0) & (y == 0)).sum()
            ),
            unknown=int((y == -1).sum()),
            known=int((y >= 0).sum()),
            joint_comparisons=int(valid.sum()),
            joint_rescues=int(target[:, :, 0].sum()),
            restored_rescues=int(
                ((target[:, :, 0] > 0) & ((y[:, :1] == 0) ^ (v[:, :1] == 0))).sum()
            ),
        )
    counts["rescue_families"] = len(rescue_families)
    for k in ("joint_comparisons", "joint_rescues", "restored_rescues"):
        counts[k] //= 2
    return dict(counts)


@torch.no_grad()
def replay(model, batches, threshold, risk):
    counts = Counter()
    for b in batches:
        y = b["stars"]
        chosen = choose_pair(model(b["pairs"]), y != -2, b["terminal"], b["stock"], threshold, risk)
        base = y[:, 0]
        new = y.gather(1, chosen[:, None]).squeeze(1)
        known = (base >= 0) & (new >= 0)
        _, rescue, risk_menu = opportunities(b)
        counts.update(
            changes=int((chosen != 0).sum()),
            unchanged_payout_changes=int(((chosen != 0) & known & (base == new)).sum()),
            unresolved=int((~known).sum()),
            available_saves=int(rescue.sum()),
            unresolved_saves=int((rescue & ~known).sum()),
            at_risk=int(risk_menu.sum()),
            saves=int(((base > 0) & (new == 0)).sum()),
            losses=int(((base == 0) & (new > 0)).sum()),
            stars_saved=int((base - new)[known].sum()),
        )
    return dict(counts)


@torch.no_grad()
def history_effect(model, batches, threshold, risk):
    """Ablate direct history in the student, keeping the Mix anchor and its costs fixed."""
    counts = Counter()
    for b in batches:
        x = b["pairs"]
        neutral = x.clone()
        for offset in (0, 207, 414):
            neutral[..., offset + 135 : offset + 151] = 0
        y = b["stars"]
        args = (y != -2, b["terminal"], b["stock"], threshold, risk)
        actual = choose_pair(model(x), *args)
        removed = choose_pair(model(neutral), *args)
        scores = y.gather(1, torch.stack((actual, removed), dim=1))
        a, r = scores.unbind(1)
        known = (a >= 0) & (r >= 0)
        counts.update(
            menus=len(actual),
            changes=int((actual != removed).sum()),
            unknown_changes=int(((actual != removed) & ~known).sum()),
            saves=int(((a == 0) & (r > 0)).sum()),
            losses=int(((r == 0) & (a > 0)).sum()),
            stars_saved=int((r - a)[known].sum()),
        )
    return dict(counts)


@torch.no_grad()
def initialize(model, checkpoint, parent):
    """Expand a v4 student without changing its decisions before the first step."""
    frozen = dict(checkpoint)
    pair = frozen.pop("pair")
    if frozen.get("format") != "warzone-history-value-v4":
        raise ValueError("Expected a v4 warm start")
    frozen["format"] = "warzone-history-value-v1"
    if frozen != parent:
        raise ValueError("Warm start and Mix parent disagree")
    for name, layer in model.named_children():
        w = torch.tensor(pair[name]["weights"])
        b = torch.tensor(pair[name]["bias"])
        if name == "hidden" and model.context and not pair.get("context", False):
            w = F.pad(w, (0, 2))
        if w.shape != layer.weight.shape or b.shape != layer.bias.shape:
            raise ValueError("Invalid warm start shape")
        layer.weight.copy_(w)
        layer.bias.copy_(b)
    norm = tuple(torch.tensor(pair[k], dtype=torch.float64) for k in ("center", "scale"))
    if any(len(v) != 207 or not torch.isfinite(v).all() for v in norm) or (norm[1] <= 0).any():
        raise ValueError("Invalid warm start normalization")
    return norm


def training_loss(logits, auxiliary, b, objective, risk):
    args = (logits, auxiliary, b["stars"], b["other"], b["terminal"])
    if objective == "mixed":
        return menu_loss(*args, risk=risk)
    if objective not in ("utility", "policy"):
        raise ValueError("Unknown training objective")
    return utility_loss(*args, rank=objective == "policy", risk=risk)


def train(args):
    parent = json.loads(args.parent.read_bytes())
    if parent["format"] != "warzone-history-value-v1":
        raise ValueError("Expected frozen history v1")
    rows = prepare(merge_decisions(records(args.inputs)), not args.legacy, args.phase_starts)
    torch.manual_seed(args.seed)
    torch.use_deterministic_algorithms(True)
    model = RaidPair(context=not args.legacy).to(args.device)
    if args.initial:
        norm = initialize(model, json.loads(args.initial.read_bytes()), parent)
    else:
        norm = normalization(parent, rows["train"])
    outcome = torch.nn.Linear(32, 4 if args.objective == "mixed" else 6).to(args.device)
    optimizer = torch.optim.AdamW([*model.parameters(), *outcome.parameters()], lr=0.001)
    batches = {
        s: [batch(data[i : i + 128], parent, norm, model.context) for i in range(0, len(data), 128)]
        for s, data in rows.items()
    }
    report = dict(
        parent=digest(args.parent),
        initial=digest(args.initial) if args.initial else None,
        inputs=[digest(p) for p in args.inputs],
        seed=args.seed,
        epochs=args.epochs,
        risk=args.risk,
        threshold=args.threshold,
        context=model.context,
        objective=args.objective,
        phase_starts=args.phase_starts,
        source_hashes={
            name: digest(Path(__file__).with_name(name))
            for name in ("raid_pair.py", "train_raid_pair.py", "prepare_raid_choices.py")
        },
        device=str(args.device),
        loss=[],
        torch=torch.__version__,
    )
    for split, data in rows.items():
        report[split] = summarize(data, batches[split])
    if not report["train"]["known"]:
        raise ValueError("No official training outcomes")
    if not report["train"]["comparable"]:
        raise ValueError("No verified comparison can affect a decision")
    print(report, flush=True)
    for b in batches["train"]:
        for k, v in b.items():
            b[k] = (v.float() if k == "pairs" else v).to(args.device)
    for _ in range(args.epochs):
        total = 0.0
        for i in torch.randperm(len(batches["train"])).tolist():
            b = batches["train"][i]
            optimizer.zero_grad(set_to_none=True)
            h = model.encode(b["pairs"])
            per = training_loss(model.out(h), outcome(h), b, args.objective, args.risk)
            # Do not let a short tail batch contribute a full batch of gradient.
            denom = min(128, len(rows["train"]))
            loss = (b["weight"] * per).sum() / denom
            loss.backward()
            torch.nn.utils.clip_grad_norm_(
                [*model.parameters(), *outcome.parameters()], 1.0, error_if_nonfinite=True
            )
            optimizer.step()
            total += float(loss.detach()) * denom
        report["loss"].append(total / len(rows["train"]))
    model = model.cpu().double().eval()
    checkpoint = model.checkpoint(parent, norm, threshold=args.threshold, risk=args.risk)
    report["one_reply_diagnostic"] = replay(model, batches["valid"], args.threshold, args.risk)
    report["history_effect"] = history_effect(model, batches["valid"], args.threshold, args.risk)
    args.output.mkdir(parents=True, exist_ok=False)
    path = args.output / "candidate.json"
    path.write_text(json.dumps(checkpoint, allow_nan=False, separators=(",", ":")) + "\n")
    report["candidate"] = digest(path)
    (args.output / "report.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
    print(report, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", nargs="+", type=Path)
    parser.add_argument("--initial", type=Path, help="Warm start from a v4 comparison model")
    parser.add_argument("--parent", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument(
        "--legacy", action="store_true", help="Allow old menus without trajectory context"
    )
    parser.add_argument("--objective", choices=("mixed", "utility", "policy"), default="mixed")
    parser.add_argument(
        "--phase-starts",
        type=int,
        nargs="+",
        default=[],
        help="First replies of later phases with equal training mass",
    )
    parser.add_argument("--seed", type=int, default=131226)
    parser.add_argument("--epochs", type=int, default=12)
    parser.add_argument("--risk", type=float, default=1.0)
    parser.add_argument("--threshold", type=float, default=0.0)
    parser.add_argument("--device", default="cpu")
    args = parser.parse_args()
    if args.epochs < 1 or not 0 <= args.risk <= 100 or not -100 <= args.threshold <= 1:
        parser.error("Invalid settings")
    torch.set_num_threads(1)
    train(args)


if __name__ == "__main__":
    main()
