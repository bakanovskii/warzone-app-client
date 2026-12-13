#!/usr/bin/env python3
"""Train and evaluate the PvP objective value and stateful raid plan selector."""

import argparse
import hashlib
import json
import os
import subprocess
from collections import Counter
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

import torch
from torch import nn
from torch.nn import functional as F


def rows(path):
    with path.open() as stream:
        return [json.loads(line) for line in stream]


def file_hash(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def base_key(row):
    layout = sorted(
        (u["kind"], u["id"], u["x"], u["y"], u["hp_max"], u["direction"])
        for u in row["position"]["units"]
        if not u["own"] and (u["kind"] in ("building", "decor") or u["enemy"])
    )
    return hashlib.sha256(json.dumps(layout).encode()).hexdigest()


def building_layout(row):
    return tuple(
        sorted(
            (u["kind"], u["id"], u["x"], u["y"])
            for u in row["position"]["units"]
            if not u["own"] and u["kind"] in ("building", "decor")
        )
    )


def write_json(path, payload):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(payload, sort_keys=True, indent=2) + "\n")
    temporary.replace(path)


def run_arena(args, starts, phase, candidate=None, *, mode="--raid-controller"):
    command = [
        str(args.arena),
        mode,
        str(args.pack),
        str(args.budget if candidate or mode == "--raid-league" else args.collect_budget),
        str(args.ply_limit),
        str(args.value),
        str(args.policy),
    ]
    if mode == "--raid-league":
        command.extend(map(str, (args.reference_value, args.reference_policy)))
    if candidate:
        command.append(str(candidate))
    path = args.out / f"{phase}.jsonl"
    cached = {row["raid"]: row for row in rows(path)} if path.exists() else {}
    pending = [row for row in starts if row["raid"] not in cached]

    def play(row):
        result = subprocess.run(
            command, input=json.dumps(row).encode() + b"\n", capture_output=True, check=False
        )
        if result.returncode:
            raise RuntimeError(f"Raid {row['raid']}: {result.stderr.decode().strip()}")
        outcome = json.loads(result.stdout)
        if outcome["raid"] != row["raid"]:
            raise ValueError(f"Unexpected result for raid {row['raid']}")
        opponent = row["mission"].get("opponent") or {}
        terms = opponent.get("honor", [-100, 33, 67, 100])
        return {**outcome, "base": base_key(row), "bot": row.get("bot"), "terms": terms}

    with path.open("a") as output, ThreadPoolExecutor(args.jobs) as executor:
        futures = [executor.submit(play, row) for row in pending]
        for index, future in enumerate(as_completed(futures), 1):
            result = future.result()
            cached[result["raid"]] = result
            output.write(json.dumps(result, separators=(",", ":")) + "\n")
            output.flush()
            if index % 8 == 0 or index == len(pending):
                print(f"{phase} {len(cached)}/{len(starts)}", flush=True)
    return [cached[row["raid"]] for row in starts]


def fit_value(data, seed):
    examples = [
        (sample["features"], sample["prior"], row["game"]["payout"]["stars"], row["base"])
        for row in data
        if row["game"]["payout"] is not None
        for sample in row["values"]
    ]
    if not examples:
        raise ValueError("No officially settled positions for the objective value")
    inputs, priors, outcomes, bases = zip(*examples, strict=True)
    x = torch.tensor(inputs)
    prior = torch.tensor(priors).clamp_min(1e-12).log()
    y = torch.tensor(outcomes)
    counts = Counter(bases)
    weights = torch.tensor([1 / counts[b] for b in bases])
    weights /= weights.mean()
    torch.manual_seed(seed)
    net = nn.Sequential(nn.Linear(x.shape[1], 48), nn.ReLU(), nn.Linear(48, 4))
    nn.init.zeros_(net[2].weight)
    nn.init.zeros_(net[2].bias)
    opt = torch.optim.AdamW(net.parameters(), lr=0.001)
    for _ in range(24):
        for ids in torch.randperm(len(x)).split(128):
            loss = F.cross_entropy(prior[ids] + net(x[ids]), y[ids], reduction="none")
            opt.zero_grad()
            (loss * weights[ids]).mean().backward()
            opt.step()
    head = {
        "output_bias": net[2].bias.tolist(),
        "hidden": [
            {"weights": w, "bias": b, "output": out}
            for w, b, out in zip(
                net[0].weight.tolist(), net[0].bias.tolist(), net[2].weight.T.tolist(), strict=True
            )
        ],
    }
    return head, {
        "positions": len(examples),
        "bases": len(counts),
        "stars": dict(Counter(outcomes)),
    }


def fit_plans(data, seed, *, commitment=False, trajectories=None):
    pairs = []
    statuses = Counter()
    for row in data:
        for fork in row["forks"]:
            alternatives = fork["alternatives"]
            utilities = [a["utility"] for a in alternatives]
            side = fork["side"]
            statuses[f"{side}_forks"] += 1
            if None in utilities:
                continue
            statuses[f"{side}_settled"] += 1
            if utilities[0] != utilities[1]:
                statuses[f"{side}_distinct"] += 1
            pairs.append(
                (
                    [a["features"] for a in alternatives],
                    utilities,
                    row["base"],
                    side,
                    row.get("domain", "replay"),
                )
            )
    if not pairs or {p[3] for p in pairs} != {"attack", "defence"}:
        raise ValueError(f"Need paired settlements from both roles: {dict(statuses)}")
    if commitment and any(not statuses[f"{side}_distinct"] for side in ("attack", "defence")):
        raise ValueError(f"No outcome-changing plan choices for one of the roles: {dict(statuses)}")
    x, y, bases, sides, domains = zip(*pairs, strict=True)
    if commitment:
        # Give each role's outcome-changing comparisons their own weight.
        # A map with many equivalent trajectories must not dominate that signal.
        groups = [
            (domain, side, a != b) for domain, side, (a, b) in zip(domains, sides, y, strict=True)
        ]
        keys = list(zip(groups, bases, strict=True))
        examples_per_base = Counter(keys)
        bases_per_group = Counter(group for group, _ in examples_per_base)
        weights = torch.tensor(
            [1 / (examples_per_base[key] * bases_per_group[key[0]]) for key in keys]
        )
    else:
        counts = Counter(zip(sides, bases, strict=True))
        weights = torch.tensor([1 / counts[(s, b)] for s, b in zip(sides, bases, strict=True)])
    weights /= weights.mean()
    x, y = torch.tensor(x), torch.tensor(y)
    torch.manual_seed(seed)
    net = nn.Sequential(nn.Linear(x.shape[2], 32), nn.ReLU(), nn.Linear(32, 1))
    if trajectories is not None:
        inputs, progress, utility = trajectories
        settled = utility.isfinite()
        auxiliary = nn.Linear(32, progress.shape[1])
        pretrain = torch.optim.AdamW([*net.parameters(), *auxiliary.parameters()], lr=0.001)
        for _ in range(8):
            for ids in torch.randperm(len(inputs)).split(512):
                encoded = net[:2](inputs[ids])
                predicted = net[-1](encoded).squeeze(1)
                dense_loss = F.smooth_l1_loss(auxiliary(encoded), progress[ids])
                # Mask incomplete games while retaining their observed eight-ply targets.
                known = settled[ids]
                reward = torch.where(known, utility[ids], predicted.detach())
                payout_loss = (predicted - reward).square().sum() / known.sum().clamp_min(1)
                pretrain.zero_grad()
                (payout_loss + dense_loss).backward()
                pretrain.step()
        statuses["trajectory_positions"] = len(inputs)
        statuses["trajectory_settled_positions"] = int(settled.sum())
    opt = torch.optim.AdamW(net.parameters(), lr=0.001)
    for _ in range(80):
        for ids in torch.randperm(len(x)).split(32):
            predicted = net(x[ids]).squeeze(-1)
            absolute = (predicted - y[ids]).square().mean(dim=1)
            difference = (predicted.diff(dim=1) - y[ids].diff(dim=1)).square().squeeze(1)
            opt.zero_grad()
            ((absolute + difference) * weights[ids]).mean().backward()
            opt.step()
    head = {
        "bias": float(net[2].bias.detach()[0]),
        "hidden": [
            {"weights": w, "bias": b, "output": out}
            for w, b, out in zip(
                net[0].weight.tolist(), net[0].bias.tolist(), net[2].weight[0].tolist(), strict=True
            )
        ],
    }
    return head, dict(statuses)


def summarize(tournament):
    summary = {}
    for row in tournament:
        for match in row["matches"]:
            role = match["side"]
            group = f"{role}_vs_{match['opponent']}"
            a, b = match["reference"], match["learned"]
            sign = 1 if role == "attack" else -1
            floor, ceiling = sorted((min(row["terms"]) * sign, max(row["terms"]) * sign))
            ar = [a["payout"]["honor"] * sign] * 2 if a["payout"] else [floor, ceiling]
            br = [b["payout"]["honor"] * sign] * 2 if b["payout"] else [floor, ceiling]
            lower, upper = br[0] - ar[1], br[1] - ar[0]
            groups = [group]
            if row["bot"] is not None:
                groups.append(f"{group}_{'bot' if row['bot'] else 'player'}")
            for key in groups:
                score = summary.setdefault(key, Counter())
                score["pairs"] += 1
                score[f"reference_{a['termination']}"] += 1
                score[f"learned_{b['termination']}"] += 1
                score["honor_delta_lower_bound"] += lower
                score["honor_delta_upper_bound"] += upper
                if a["payout"] is None or b["payout"] is None:
                    score["censored_pairs"] += 1
                else:
                    score["paired_honor_delta"] += lower
                    score["better" if lower > 0 else "worse" if lower < 0 else "equal"] += 1
    return summary


def attack_audit_report(scenarios):
    tournament = []
    metrics = {}
    for row in scenarios:
        comparisons = []
        for game in row["attacks"]:
            arms = game["arms"]
            for name in ("value_only", "commitment_only", "commitment_ranked"):
                reference = (
                    arms["commitment_only"] if name == "commitment_ranked" else arms["routes"]
                )
                chosen = arms[name]
                key = f"{name}_vs_{game['opponent']}"
                comparisons.append(
                    {
                        "side": "attack",
                        "opponent": key,
                        "reference": reference,
                        "learned": chosen,
                    }
                )
                counts = metrics.setdefault("attack_vs_" + key, Counter())
                counts["planning_decisions"] += chosen["planning_decisions"]
                counts["plan_overrides"] += chosen["plan_overrides"]
                if reference["payout"] and reference["payout"] == chosen["payout"]:
                    diff = reference["plies"] - chosen["plies"]
                    counts["plies_saved_on_equal_payouts"] += diff
                    counts["faster" if diff > 0 else "slower" if diff < 0 else "same_plies"] += 1
        tournament.append({**row, "matches": comparisons})
    report = summarize(tournament)
    for key, counts in metrics.items():
        report[key].update(counts)
    return report


def league_report(scenarios):
    tournament = []
    terminations = Counter()
    for row in scenarios:
        games = row["league"]
        matches = []
        for game, outcome in games.items():
            terminations[f"{game}_{outcome['termination']}"] += 1
        for model in ("parent", "candidate"):
            if f"{model}_attack" not in games:
                continue
            matches.extend(
                (
                    {
                        "side": "attack",
                        "opponent": f"{model}_vs_gen001",
                        "reference": games[f"{model}_defence"],
                        "learned": games[f"{model}_attack"],
                    },
                    {
                        "side": "defence",
                        "opponent": f"{model}_vs_rules",
                        "reference": games["rules_defence"],
                        "learned": games[f"{model}_defence"],
                    },
                )
            )
        if "candidate_attack" in games:
            for role in ("attack", "defence"):
                matches.append(
                    {
                        "side": role,
                        "opponent": "candidate_vs_parent",
                        "reference": games[f"parent_{role}"],
                        "learned": games[f"candidate_{role}"],
                    }
                )
        tournament.append({**row, "matches": matches})
    return {"matches": summarize(tournament), "terminations": dict(terminations)}


def validation_starts(snapshots, previous):
    prior_layouts = {building_layout(r) for r in previous}
    prior_layouts.update(building_layout(r) for r in snapshots if not r.get("validation"))
    validation = sorted(
        (
            r
            for r in snapshots
            if r.get("validation")
            and r["position"]["energy"] == 0
            and building_layout(r) not in prior_layouts
        ),
        key=lambda r: r["raid"],
    )
    if not validation or len({r["raid"] for r in validation}) != len(validation):
        raise ValueError("Expected distinct validation raids on unseen base layouts")
    return validation


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("arena", "pack", "value", "policy", "development", "holdout", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument(
        "--attack-audit",
        type=Path,
        metavar="FAILED_CHECKPOINT",
        help="Evaluate the objective Value and the plan selector separately on unseen layouts",
    )
    parser.add_argument(
        "--reference-value", type=Path, help="Gen-001 Value for the reference league"
    )
    parser.add_argument(
        "--reference-policy", type=Path, help="Gen-001 Policy for the reference league"
    )
    parser.add_argument(
        "--candidate", type=Path, help="Optional commitment model for the reference league"
    )
    parser.add_argument("--collect-budget", type=int, default=64)
    parser.add_argument("--budget", type=int, default=96)
    parser.add_argument("--ply-limit", type=int, default=240)
    parser.add_argument("--jobs", type=int, default=min(4, os.cpu_count() or 1))
    parser.add_argument("--seed", type=int, default=3120301)
    args = parser.parse_args()
    if bool(args.reference_value) != bool(args.reference_policy):
        parser.error("Provide both reference checkpoint files.")
    if args.reference_value and args.attack_audit or args.candidate and not args.reference_value:
        parser.error("The reference league is separate from the attack audit.")
    args.out.mkdir(parents=True, exist_ok=True)
    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)

    held = sorted(rows(args.holdout), key=lambda row: row["raid"])
    sealed = {base_key(row) for row in held}
    snapshots = rows(args.development)
    development = sorted(
        (
            row
            for row in snapshots
            if row["position"]["energy"] == 0
            and not row.get("validation", False)
            and base_key(row) not in sealed
        ),
        key=lambda row: row["raid"],
    )
    for source in (development, held):
        if not source or len(source) != len({row["raid"] for row in source}):
            raise ValueError("Expected distinct archived raid starts in each split")
    manifest = {
        "files": {
            name: file_hash(getattr(args, name))
            for name in ("arena", "value", "policy", "development", "holdout")
        },
        "pack_scene": file_hash(args.pack / "scene.json"),
        "script": file_hash(Path(__file__)),
        "collect_budget": args.collect_budget,
        "evaluation_budget": args.budget,
        "ply_limit": args.ply_limit,
        "seed": args.seed,
        "torch": torch.__version__,
    }
    for name in ("attack_audit", "reference_value", "reference_policy", "candidate"):
        path = getattr(args, name)
        if path:
            manifest["files"][name] = file_hash(path)
    manifest_path = args.out / "run.json"
    if manifest_path.exists() and json.loads(manifest_path.read_text()) != manifest:
        raise ValueError("Run input changed. Use a new output directory.")
    write_json(manifest_path, manifest)
    if args.attack_audit or args.reference_value:
        validation = validation_starts(snapshots, held)
        layouts = len({building_layout(r) for r in validation})
        phase = "attack-audit" if args.attack_audit else "raid-league"
        print(f"{phase} {len(validation)} deployments on {layouts} unseen layouts", flush=True)
        results = run_arena(
            args,
            validation,
            phase,
            args.attack_audit or args.candidate,
            mode=f"--{phase}" if not args.attack_audit else "--raid-attack-audit",
        )
        scores = (
            {"matches": attack_audit_report(results)}
            if args.attack_audit
            else league_report(results)
        )
        report = {"deployments": len(validation), "layouts": layouts, **scores}
        write_json(args.out / "result.json", report)
        print(json.dumps(report, indent=2), flush=True)
        return

    print(
        f"Development {len(development)} raids, holdout {len(held)} raids on {len(sealed)} bases",
        flush=True,
    )
    data = run_arena(args, development, "branches")
    formats = {row.get("format") for row in data}
    checkpoint = json.loads(args.value.read_text())
    commitment = formats in ({"warzone-raid-commitments-v1"}, {"warzone-raid-commitments-v2"})
    plans, pairs = fit_plans(data, args.seed + 1, commitment=commitment)
    report = {"plan_training": pairs}
    if commitment:
        # Keep the evaluator that produced the alternatives. This run measures the plan head.
        plans["commitment"] = True
        report["frozen_value"] = file_hash(args.value)
    elif formats == {None}:
        objective, samples = fit_value(data, args.seed)
        checkpoint["pvp_objective_head"] = objective
        report["objective_training"] = samples
    else:
        raise ValueError(f"Mixed or unsupported raid training protocols: {formats}")
    checkpoint["raid_plan_head"] = plans
    candidate = args.out / "value.json"
    write_json(candidate, checkpoint)
    write_json(args.out / "result.json", report)
    print(json.dumps(report), flush=True)
    tournament = run_arena(args, held, "tournament", candidate)
    report["matches"] = summarize(tournament)
    write_json(args.out / "result.json", report)
    print(json.dumps(report, indent=2), flush=True)


if __name__ == "__main__":
    main()
