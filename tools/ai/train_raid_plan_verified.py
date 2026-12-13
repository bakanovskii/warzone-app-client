#!/usr/bin/env python3
"""Fit the compact defence policy on moves compared through complete PvP raids."""

import argparse
import json
from collections import Counter, defaultdict
from itertools import pairwise
from pathlib import Path

import torch
from torch import nn
from torch.nn import functional as F
from train_raid_patterns import compressed_rows, digest, write_json


def payouts(legs):
    return tuple((leg["payout"]["stars"], leg["payout"]["honor"]) for leg in legs)


def load_confirmations(directories, forks):
    with forks.open() as stream:
        requested = {
            (r["raid"], r["step"]): r.get("verify_actions", r.get("defence_fork"))
            for line in stream
            if (r := json.loads(line))
        }
    results = {}
    for path in sorted(p for directory in directories for p in directory.glob("*.jsonl.gz")):
        for row in compressed_rows(path):
            key = row["raid"], row["step"]
            if key in results or key not in requested or row["status"] != "played":
                raise ValueError(f"Unexpected confirmation for {key}")
            if "checked" in row:
                actions = [item["action"] for item in row["checked"]]
                if actions != requested[key]:
                    raise ValueError(f"Confirmation played different moves for {key}")
                legs = [item["game"] for item in row["checked"]]
            else:
                legs = [row["reference"], row["candidate"]]
            results[key] = (requested[key], legs)
    if results.keys() != requested.keys():
        raise ValueError("Confirmation runs have missing decisions")
    return results


def robust_comparisons(row, settled, confirmations):
    policy = row["policy"]
    incumbent = policy["incumbent"]
    if incumbent == policy["compact_target"]:
        return {}, []
    key = row["raid"], row["step"]
    actions, legs = confirmations[key]
    branches = {b["index"]: b["action"] for b in policy["branches"]}
    indices = policy["group"]["indices"]
    known = {json.dumps(branches[i], sort_keys=True): i for i in indices if i in settled}
    if actions[0] != branches[incumbent] or any(
        json.dumps(action, sort_keys=True) not in known for action in actions
    ):
        raise ValueError(f"Confirmed moves differ from the training case {key}")
    if legs[0]["payout"] is None:
        return {}, []
    reference = payouts(legs[:1])[0]
    compared = {incumbent: (*settled[incumbent], reference)}
    before = indices.index(incumbent)
    pairs = []
    for action, leg in zip(actions[1:], legs[1:], strict=True):
        if leg["payout"] is None:
            continue
        target = known[json.dumps(action, sort_keys=True)]
        candidate = payouts([leg])[0]
        after = indices.index(target)
        pairs.append((after, before) if candidate <= reference else (before, after))
        compared[target] = (*settled[target], candidate)
    return compared, pairs


def load_split(directories, confirmations=None):
    examples = []
    for path in sorted(p for directory in directories for p in directory.glob("*.jsonl.gz")):
        for row in compressed_rows(path):
            policy = row.get("policy")
            if not policy:
                continue
            group = policy["group"]
            settled = {
                branch["index"]: payouts(branch["legs"])
                for branch in policy["branches"]
                if all(leg["payout"] is not None for leg in branch["legs"])
            }
            indices = group["indices"]
            comparisons = []
            for first, a in enumerate(indices):
                for second, b in enumerate(indices):
                    if (
                        a in settled
                        and b in settled
                        and all(x <= y for x, y in zip(settled[a], settled[b], strict=True))
                        and settled[a] != settled[b]
                    ):
                        comparisons.append((first, second))
            if confirmations is not None:
                settled, comparisons = robust_comparisons(row, settled, confirmations)
            examples.append(
                (row["base"], torch.tensor(group["features"]), indices, settled, comparisons)
            )
    if not examples:
        raise ValueError(f"No verified plan positions in {directories}")
    return examples


def summarize(samples, model, reference):
    verdicts = Counter()
    stars = 0
    with torch.no_grad():
        for _, features, indices, settled, _ in samples:
            a = indices[int(model(features).argmax())]
            b = indices[int(reference(features).argmax())]
            if a == b:
                verdicts["unchanged"] += 1
            elif a not in settled or b not in settled:
                verdicts["unsettled"] += 1
            else:
                pairs = list(zip(settled[a], settled[b], strict=True))
                if any(x > y for x, y in pairs):
                    verdicts["regression"] += 1
                elif any(x < y for x, y in pairs):
                    verdicts["improvement"] += 1
                else:
                    verdicts["equal"] += 1
                stars += sum(y[0] - x[0] for x, y in pairs)
    return dict(verdicts, fewer_stars=stars)


def load_model(checkpoint):
    if checkpoint["format"] not in {
        "warzone-raid-plan-policy-v1",
        "warzone-raid-plan-policy-hq-v2",
    }:
        raise ValueError("Expected a compact plan policy")
    hidden = checkpoint["hidden"]
    model = nn.Sequential(
        nn.Linear(len(hidden[0]["weights"]), len(hidden)), nn.ReLU(), nn.Linear(len(hidden), 1)
    )
    with torch.no_grad():
        model[0].weight.copy_(torch.tensor([unit["weights"] for unit in hidden]))
        model[0].bias.copy_(torch.tensor([unit["bias"] for unit in hidden]))
        model[2].weight.copy_(torch.tensor([unit["output"] for unit in hidden]).T)
        model[2].bias.copy_(torch.tensor(checkpoint["output_bias"]))
    return model


def native_recheck_key(row, offer):
    return row["raid"], row["ply"], json.dumps(offer["proposal"], sort_keys=True)


def raid_leg_gain(reference, proposal):
    if reference is None or proposal is None:
        return None
    stars = reference["stars"] - proposal["stars"]
    honor = reference["honor"] - proposal["honor"]
    gain = float(stars) if stars else honor / (abs(honor) + 100)
    return 2 * gain if gain < 0 else gain


def load_native_rechecks(directories):
    results = {}
    for path in sorted(p for directory in directories for p in directory.glob("*.jsonl.gz")):
        for row in compressed_rows(path):
            if not row["offer"]:
                raise ValueError(f"Unexpected native recheck for raid {row['raid']}")
            for offer in [row["offer"], *row.get("other_offers", [])]:
                key = native_recheck_key(row, offer)
                if key in results:
                    raise ValueError(f"Duplicate native recheck for {key}")
                results[key] = offer
    return results


def native_counterplay_review(offer, require_routes=False):
    volleys = offer.get("volley_pairs", [])
    routes = offer.get("route_pairs", []) if require_routes else []
    recorded = offer.get("human_followup")
    trials = [*volleys, *routes, *offer.get("challenge_pairs", [])]
    if recorded and recorded["commands"]:
        trials.append(recorded)
    unresolved = not (routes if require_routes else volleys)
    route_gain = None
    for pair in trials:
        before, after = (pair.get(side, {}).get("payout") for side in ("anchor", "proposal"))
        if before is None or after is None:
            unresolved = True
        elif (after["stars"], after["honor"]) > (before["stars"], before["honor"]):
            return False, True, None
        elif "commands" in pair and "objective" in pair:
            gain = (before["stars"] - after["stars"], before["honor"] - after["honor"])
            route_gain = max(route_gain or (0, 0), gain)
    return not unresolved, False, route_gain


def native_regression_cost(offer, outcomes):
    trials = [
        *outcomes,
        *offer.get("volley_pairs", []),
        *offer.get("route_pairs", []),
        *offer.get("challenge_pairs", []),
    ]
    if offer.get("human_followup", {}).get("commands"):
        trials.append(offer["human_followup"])
    lost_headquarters = False
    worst_payout = 0.0
    for pair in trials:
        anchor, proposal = (pair.get(side) or {} for side in ("anchor", "proposal"))
        if anchor.get("payout") is None or anchor.get("settled_at_stop") is not None:
            continue
        lost_headquarters |= (
            anchor.get("headquarters_destroyed") is False
            and proposal.get("headquarters_destroyed") is True
        )
        if proposal.get("settled_at_stop") is None:
            gain = raid_leg_gain(anchor["payout"], proposal.get("payout"))
            if gain is not None:
                worst_payout = max(worst_payout, -gain / 2)
    return lost_headquarters, worst_payout


def load_override(
    directories,
    use_settled_regressions=False,
    rechecks=None,
    all_offers=False,
    course_replies=None,
    window=None,
    require_verifier=False,
    require_counterplay=False,
    protect_headquarters=False,
    measure_severity=False,
):
    attackers = ("routes", "archived_attack", "independent")
    if require_verifier:
        attackers += ("verifier",)
    examples = []
    for path in sorted(p for directory in directories for p in directory.glob("*.jsonl.gz")):
        for row in compressed_rows(path):
            if row.get("window") != window:
                raise ValueError(f"Different verification window in {path}")
            if "skipped_regressions" in row and not use_settled_regressions:
                raise ValueError(f"Decision labels require --use-settled-regressions: {path}")
            if row.get("probe_after_ply", 0) > 0 and window != "archived-plans":
                raise ValueError(
                    f"The deployed policy only reviews the first tactical window: {path}"
                )
            if window == "archived-plans" and not row.get("recorded"):
                raise ValueError(f"An archive plan needs a reproduced native raid: {path}")
            if not (first := row.get("offer")):
                continue
            if row.get("course_replies") != course_replies:
                raise ValueError(f"Different course duration in {path}")
            offers = [first, *row.get("other_offers", [])] if all_offers else [first]
            for offer in offers:
                by_attacker = {r["attacker"]: r for r in offer["outcomes"]}
                if by_attacker.keys() != set(attackers) or len(offer["outcomes"]) != len(attackers):
                    raise ValueError(f"Unexpected attackers in headquarters verification {path}")
                outcomes = [by_attacker[name] for name in attackers]
                if rechecks is not None and "ply" in row:
                    key = native_recheck_key(row, offer)
                    if review := rechecks.pop(key, None):
                        if (
                            review["anchor"] != offer["anchor"]
                            or review["outcomes"][:2] != outcomes[:2]
                            or review["outcomes"][2]["attacker"] != "independent"
                            or course_replies is not None
                            and (
                                review["inputs"] != offer["inputs"]
                                or review["outcomes"][2]["anchor"] != outcomes[2]["anchor"]
                            )
                        ):
                            raise ValueError(f"Different branch in native recheck for {key}")
                        outcomes = [*outcomes[:2], review["outcomes"][2]]
                pairs = [
                    (r["anchor"]["payout"], r["proposal"]["payout"] if r["proposal"] else None)
                    for r in outcomes
                ]
                if window == "archived-plans":
                    pairs = [
                        tuple(
                            branch["payout"]
                            if branch is not None and not branch.get("settled_at_stop")
                            else None
                            for branch in (outcome["anchor"], outcome["proposal"])
                        )
                        for outcome in outcomes
                    ]
                settled = [
                    ((a["stars"], a["honor"]), (b["stars"], b["honor"]))
                    for a, b in pairs
                    if a is not None and b is not None
                ]
                complete = len(settled) == len(pairs)
                # One verified loss rules out a replacement even if another
                # game is unresolved. A positive label needs every result.
                worse = (complete or use_settled_regressions) and any(b > a for a, b in settled)
                if window == "archived-plans":
                    worse = any(b[0] > a[0] or b[1] > a[1] for a, b in settled)
                    for recorded in (
                        offer.get("human_followup", {}),
                        *offer.get("archived_rechecks", []),
                    ):
                        before, after = (
                            recorded.get(side, {}).get("payout") for side in ("anchor", "proposal")
                        )
                        if before is not None and after is not None:
                            worse |= any(
                                after[field] > before[field] for field in ("stars", "honor")
                            )
                better = complete and not worse and any(b < a for a, b in settled)
                route_stars = 0
                if require_counterplay and not worse:
                    verified, counterexample, route_gain = native_counterplay_review(
                        offer,
                        require_routes=window
                        in ("precontact-plans", "precontact-route-context", "early-pressure"),
                    )
                    worse = counterexample
                    if route_gain and route_gain > (0, 0):
                        better |= complete
                        route_stars = route_gain[0]
                    if better:
                        complete &= verified
                        better = complete and not worse
                assessment = ()
                if protect_headquarters or measure_severity:
                    lost_headquarters, worst_payout = native_regression_cost(offer, outcomes)
                    assessment = ((lost_headquarters, worst_payout),)
                    if protect_headquarters and lost_headquarters:
                        worse = True
                        better = False
                stars = sum(a[0] - b[0] for a, b in settled) + route_stars if complete else 0
                window_position = (row["raid"], row.get("step", row.get("ply")))
                if window == "archived-plans":
                    window_position = (row["base"], row["ply"])
                examples.append(
                    (
                        row["base"],
                        offer["inputs"],
                        complete,
                        better,
                        worse,
                        stars,
                        window_position,
                        tuple(raid_leg_gain(*pair) for pair in pairs),
                        *assessment,
                    )
                )
    if not examples:
        raise ValueError(f"No headquarters offers in {directories}")
    return examples


def load_shortlist_override(directories, confirmations):
    examples = []
    for path in sorted(p for directory in directories for p in directory.glob("*.jsonl.gz")):
        for row in compressed_rows(path):
            if not (policy := row.get("policy")):
                continue
            group = policy["group"]
            options = dict(zip(group["indices"], group["features"], strict=True))
            anchor = policy["incumbent"]
            branches = {b["index"]: b for b in policy["branches"]}
            key = row["raid"], row["step"]
            independent = {}
            if key in confirmations:
                actions, legs = confirmations[key]
                independent = {
                    json.dumps(a, sort_keys=True): g for a, g in zip(actions, legs, strict=True)
                }

            games = {
                index: [
                    *branch["legs"],
                    independent.get(json.dumps(branch["action"], sort_keys=True)),
                ]
                for index, branch in branches.items()
                if index in options
            }

            actual = games[anchor]
            for index in options:
                if index == anchor:
                    continue
                paired = [
                    (a["payout"], b["payout"])
                    for a, b in zip(actual, games[index], strict=True)
                    if a is not None
                    and b is not None
                    and a["payout"] is not None
                    and b["payout"] is not None
                ]
                resolved = [((a["stars"], a["honor"]), (b["stars"], b["honor"])) for a, b in paired]
                worse = any(b > a for a, b in resolved)
                known = len(resolved) == 3 or worse
                better = len(resolved) == 3 and not worse and any(b < a for a, b in resolved)
                stars = sum(a[0] - b[0] for a, b in resolved)
                examples.append(
                    (
                        row["base"],
                        options[anchor] + options[index],
                        known,
                        better,
                        worse,
                        stars,
                        key,
                    )
                )
    if not examples:
        raise ValueError(f"No compact shortlist choices in {directories}")
    return examples


class SharedRaidUtility(nn.Module):
    """Score both choices with the same network before comparing them."""

    def __init__(self, features, leg_mix=(1.0,)):
        super().__init__()
        outputs = len(leg_mix)
        self.utility = nn.Sequential(nn.Linear(features, 32), nn.ReLU(), nn.Linear(32, outputs))
        self.bias = nn.Parameter(torch.zeros(outputs))
        self.register_buffer("mix", torch.tensor([leg_mix]))

    def values(self, inputs):
        baseline, proposal = inputs.chunk(2, dim=-1)
        return self.utility(proposal) - self.utility(baseline) + self.bias

    def forward(self, inputs):
        return self.values(inputs) @ self.mix.T


def fuse_override(model, center, scale):
    if isinstance(model, SharedRaidUtility):
        first, _, last = model.utility
        width = first.weight.shape[1]
        weight = first.weight / scale[:width]
        bias = first.bias - weight @ center[:width]
        zeros = torch.zeros_like(weight)
        # Use the existing native MLP format for the difference of the two
        # shared evaluations, so tournament and server load the same weights.
        return (
            torch.cat((torch.cat((zeros, weight), dim=1), torch.cat((weight, zeros), dim=1))),
            bias.repeat(2),
            model.mix @ torch.cat((last.weight, -last.weight), dim=1),
            (model.mix @ model.bias).flatten(),
        )
    first, _, last = model
    weight = first.weight / scale[None, :]
    return weight, first.bias - weight @ center, last.weight, last.bias


def load_warm_override(weights, checkpoint, center, scale):
    spec = json.loads(weights.read_text())
    if spec["format"] != "warzone-raid-plan-hq-override-v1" or spec["base"] != checkpoint:
        raise ValueError("Warm start must use the same compact Siege anchor")
    override = spec["override"]
    if override["scope"] != "shortlist":
        raise ValueError("Warm start requires a shortlist override")
    hidden = override["hidden"]
    model = nn.Sequential(
        nn.Linear(center.numel(), len(hidden)), nn.ReLU(), nn.Linear(len(hidden), 1)
    )
    model = model.to(center.device)
    with torch.no_grad():
        first, _, last = model
        weight = torch.tensor([n["weights"] for n in hidden], device=center.device)
        first.weight.copy_(weight * scale)
        first.bias.copy_(
            torch.tensor([n["bias"] for n in hidden], device=center.device) + weight @ center
        )
        last.weight.copy_(torch.tensor([n["output"] for n in hidden], device=center.device).T)
        last.bias.fill_(override["output_bias"] - override["threshold"])
    first.requires_grad_(False)
    return model


def fit_override(args):
    checked = 0
    if args.shortlist_override:
        confirmed = load_confirmations(args.confirmations, args.forks)
        train, valid = (
            load_shortlist_override(paths, confirmed) for paths in (args.train, args.valid)
        )
        scope = "shortlist"
    else:
        rechecks = load_native_rechecks(args.native_rechecks) if args.native_rechecks else None
        checked = len(rechecks or ())
        window = None
        if args.native_tactical_override:
            window = "tactical"
        elif args.native_early_pressure_override:
            window = "early-pressure"
        elif args.native_precontact_override:
            window = (
                "precontact-route-context" if args.native_precontact_context else "precontact-plans"
            )
        elif args.native_archive_plan:
            window = "archived-plans"
        train, valid = (
            load_override(
                paths,
                args.use_settled_regressions,
                rechecks,
                args.all_native_offers,
                args.native_course_replies,
                window,
                args.native_verify_fourth,
                args.native_verify_counterplay,
                args.native_hq_safety,
                args.native_severe_regressions,
            )
            for paths in (args.train, args.valid)
        )
        if rechecks:
            raise ValueError(f"Unmatched native rechecks for {len(rechecks)} positions")
        if window:
            scope = window.replace("-", "_")
        else:
            scope = "shortlist" if args.native_shortlist_override else "perimeter"
    layouts = Counter(row[0] for row in train)
    if layouts.keys() & {row[0] for row in valid}:
        raise ValueError("Training and validation layouts overlap")
    known = (
        [row for row in train if any(gain is not None for gain in row[7])]
        if args.native_leg_values
        else [row for row in train if row[2] or row[4]]
    )
    if not known:
        raise ValueError("No complete payoffs in the headquarters override training set")
    inputs = torch.tensor([row[1] for row in known], device=args.device)
    valid_inputs = torch.tensor([row[1] for row in valid], device=args.device)
    checkpoint = json.loads(args.parent.read_text())
    if checkpoint["format"] != "warzone-raid-plan-policy-v1":
        raise ValueError("A headquarters override needs the original compact policy as an anchor")
    if args.shared_native_utility:
        per_move = inputs.reshape(-1, inputs.shape[1] // 2)
        center = per_move.mean(dim=0).repeat(2)
        scale = per_move.std(dim=0, unbiased=False).clamp_min(0.10).repeat(2)
        leg_mix = (1.0,)
        if args.native_regression_head:
            leg_mix = (1.0, -1.0)
        elif args.native_leg_auxiliary:
            leg_mix = (1.0, 0.0, 0.0, 0.0, 0.0)
        elif args.native_leg_values:
            leg_mix = (0.25,) * 4 if args.native_verify_fourth else (0.25, 0.25, 0.5)
        model = SharedRaidUtility(per_move.shape[1], leg_mix).to(args.device)
    else:
        center = inputs.mean(dim=0)
        scale = inputs.std(dim=0, unbiased=False).clamp_min(0.10)
        model = (
            load_warm_override(args.warm_native_plan, checkpoint, center, scale)
            if args.warm_native_plan
            else nn.Sequential(nn.Linear(inputs.shape[1], 32), nn.ReLU(), nn.Linear(32, 1)).to(
                args.device
            )
        )
    targets = torch.tensor([row[3] for row in known], device=args.device, dtype=torch.float32)
    positive = sum(row[3] for row in known)
    classifiable = (
        sum(row[2] or row[4] for row in known) if args.native_leg_auxiliary else len(known)
    )
    positive_weight = torch.tensor(
        max(1, (classifiable - positive) / max(1, positive)),
        dtype=torch.float32,
        device=args.device,
    )

    def example_weight(row):
        weight = 2 if row[4] else 1
        if row[4] and args.native_severe_regressions:
            lost_headquarters, worst_payout = row[8]
            weight += worst_payout + 2 * lost_headquarters
        return weight / layouts[row[0]]

    weights = torch.tensor(
        [example_weight(row) for row in known],
        device=args.device,
        dtype=torch.float32,
    )
    if args.native_regression_head:
        regressions = sum(row[4] for row in known)
        regression_targets = torch.tensor(
            [row[4] for row in known], device=args.device, dtype=torch.float32
        )
        regression_weight = inputs.new_tensor(
            max(1, (len(known) - regressions) / max(1, regressions))
        )
    leg_gains, leg_weights = None, None
    safety_weights = None
    if args.native_leg_auxiliary:
        safety_weights = (
            torch.tensor([row[2] or row[4] for row in known], device=args.device) * weights
        )
    if args.native_leg_values:
        leg_gains = torch.tensor(
            [[gain if gain is not None else 0 for gain in row[7]] for row in known],
            device=args.device,
        )
        leg_weights = (
            torch.tensor(
                [[gain is not None for gain in row[7]] for row in known], device=args.device
            )
            * weights[:, None]
        )
    rank_groups = defaultdict(list)
    if args.rank_native_offers:
        for index, row in enumerate(known):
            if args.native_leg_auxiliary and not (row[2] or row[4]):
                continue
            quality = (int(row[3]) - int(row[4]), row[5] if row[3] else 0)
            rank_groups[row[6]].append((index, quality))
    pairs = []
    pair_weights = []
    for group in rank_groups.values():
        comparisons = [(a, b) for a, value in group for b, other in group if value > other]
        pairs.extend(comparisons)
        pair_weights.extend([1 / len(comparisons)] * len(comparisons) if comparisons else [])
    better_index, worse_index = (
        (
            torch.tensor(indices, device=args.device, dtype=torch.long)
            for indices in zip(*pairs, strict=True)
        )
        if pairs
        else (None, None)
    )
    rank_weight = torch.tensor(pair_weights, device=args.device, dtype=torch.float32)
    optimizer = torch.optim.AdamW(
        (p for p in model.parameters() if p.requires_grad),
        lr=0.00015 if args.warm_native_plan else 0.001,
    )
    prior = model((inputs - center) / scale).flatten().detach() if args.warm_native_plan else None
    thresholds = (0.0, 0.4, 0.8, 1.2, 1.6, 2.0, 2.5, 3.0)
    best = (0, 0, 0)
    epoch_selected = 0
    settings_selected = None
    experiment_key = None
    experiment_selected = None
    epochs = []
    args.out.mkdir(parents=True, exist_ok=True)
    write_json(args.out / "plan.json", checkpoint)
    research_path = args.out / "research-plan.json"
    if args.research_checkpoint:
        research_path.unlink(missing_ok=True)

    def save_override(path, threshold):
        weight, bias, projection, output_bias = fuse_override(model, center, scale)
        torch.testing.assert_close(
            F.linear(F.linear(valid_inputs, weight, bias).relu(), projection, output_bias),
            model((valid_inputs - center) / scale),
            atol=1e-5,
            rtol=0.0,
        )
        override = {
            "scope": scope,
            **(
                {"course_replies": args.native_course_replies}
                if args.native_course_replies is not None
                else {}
            ),
            "threshold": threshold,
            "output_bias": output_bias.item(),
            "hidden": [
                {"weights": w, "bias": b, "output": o}
                for w, b, o in zip(
                    weight.tolist(), bias.tolist(), projection.T.tolist(), strict=True
                )
            ],
        }
        write_json(
            path,
            {
                "format": "warzone-raid-plan-hq-override-v1",
                "base": checkpoint,
                "override": override,
            },
        )

    for epoch in range(1, 41):
        for idx in torch.randperm(len(inputs), device=args.device).split(64):
            scaled = (inputs[idx] - center) / scale
            if leg_gains is not None:
                values = model.values(scaled)
                gains = values if safety_weights is None else values[:, 1:]
                payout_loss = F.smooth_l1_loss(gains, leg_gains[idx], reduction="none")
                payout_weights = leg_weights[idx]
                loss = (payout_loss * payout_weights).sum() / payout_weights.sum()
                if safety_weights is not None:
                    safe_loss = F.binary_cross_entropy_with_logits(
                        values[:, 0], targets[idx], pos_weight=positive_weight, reduction="none"
                    )
                    safe_weights = safety_weights[idx]
                    loss = loss + (safe_loss * safe_weights).sum() / safe_weights.sum().clamp_min(
                        1e-8
                    )
            else:
                values = model.values(scaled) if args.native_regression_head else None
                scores = model(scaled).flatten() if values is None else values[:, 0]
                loss = F.binary_cross_entropy_with_logits(
                    scores, targets[idx], pos_weight=positive_weight, reduction="none"
                )
                if values is not None:
                    loss = loss + F.binary_cross_entropy_with_logits(
                        values[:, 1],
                        regression_targets[idx],
                        pos_weight=regression_weight,
                        reduction="none",
                    )
                if prior is not None:
                    loss = loss + 0.5 * (scores - prior[idx]).square()
                batch_weights = weights[idx]
                loss = (loss * batch_weights).sum() / batch_weights.sum()
            optimizer.zero_grad()
            loss.backward()
            optimizer.step()
        if better_index is not None:
            scores = model((inputs - center) / scale).flatten()
            rank_loss = F.softplus(scores[worse_index] - scores[better_index])
            optimizer.zero_grad()
            (rank_loss * rank_weight).sum().div(rank_weight.sum()).backward()
            optimizer.step()
        with torch.no_grad():
            scores = model((valid_inputs - center) / scale).flatten().tolist()
            decisions = []
            by_position = {}
            for i, score in enumerate(scores):
                key = valid[i][6]
                if key not in by_position or score > scores[by_position[key]]:
                    by_position[key] = i
            cutoffs = thresholds
            if args.all_native_offers:
                # Each midpoint separates two possible sets of overrides on
                # the calibration boards. Equal scores must fire together.
                positive_scores = sorted(
                    {scores[i] for i in by_position.values() if scores[i] > 0.0}
                )
                cutoffs = (0.0,) + tuple(
                    (low + high) / 2 for low, high in pairwise(positive_scores)
                )
            for threshold in cutoffs:
                chosen = [i for i in by_position.values() if scores[i] > threshold]
                gains = sum(valid[i][3] for i in chosen)
                regressions = sum(valid[i][4] for i in chosen)
                unsettled = sum(not valid[i][2] for i in chosen)
                saved = sum(valid[i][5] for i in chosen)
                summary = dict(
                    threshold=threshold,
                    changes=len(chosen),
                    improvements=gains,
                    regressions=regressions,
                    unsettled=unsettled,
                    fewer_stars=saved,
                )
                if gains and not regressions and unsettled:
                    summary["pending_validation"] = [
                        {"index": i, "raid": valid[i][6][0], "ply": valid[i][6][1]}
                        for i in chosen
                        if not valid[i][2]
                    ]
                decisions.append(summary)
                key = (gains, saved, -len(chosen))
                if gains > 0 and not regressions and not unsettled and key > best:
                    best = key
                    epoch_selected = epoch
                    settings_selected = summary
                    save_override(args.out / "plan.json", threshold)
                if args.research_checkpoint and gains > 0:
                    quality = (gains - 2 * regressions - unsettled, saved, -len(chosen))
                    if experiment_key is None or quality > experiment_key:
                        experiment_key = quality
                        experiment_selected = {**summary, "epoch": epoch}
                        save_override(research_path, threshold)
            epochs.append({"epoch": epoch, "validation": decisions})
        print(f"epoch={epoch} selected={epoch_selected}", flush=True)
    write_json(
        args.out / "fit.json",
        {
            "device": args.device,
            "seed": args.seed,
            "parent": digest(args.parent),
            "scope": scope,
            "uses_settled_regressions": args.use_settled_regressions,
            "native_rechecks": checked,
            "all_native_offers": args.all_native_offers,
            "course_replies": args.native_course_replies,
            "rank_pairs": len(pairs),
            "shared_native_utility": args.shared_native_utility,
            "native_leg_values": args.native_leg_values,
            "native_leg_auxiliary": args.native_leg_auxiliary,
            **({"native_regression_head": True} if args.native_regression_head else {}),
            **({"research_selection": experiment_selected} if args.research_checkpoint else {}),
            "native_counterplay_required": args.native_verify_counterplay,
            **(
                {
                    "native_severe_regressions": args.native_severe_regressions,
                    "native_hq_safety": args.native_hq_safety,
                    "training_hq_losses": sum(row[8][0] for row in known),
                    "validation_hq_losses": sum(row[8][0] for row in valid),
                }
                if args.native_severe_regressions or args.native_hq_safety
                else {}
            ),
            "training_legs": (
                sum(gain is not None for row in known for gain in row[7])
                if args.native_leg_values
                else None
            ),
            "warm_native_plan": digest(args.warm_native_plan) if args.warm_native_plan else None,
            "regressions_from_incomplete_comparisons": sum(not row[2] for row in known),
            "selected_epoch": epoch_selected,
            "selection": settings_selected,
            "epochs": epochs,
            "training": len(known),
            "training_positive": positive,
            "validation": len(valid),
            "validation_positive": sum(row[3] for row in valid),
            "inputs": {
                str(path): digest(path)
                for directory in (
                    *args.train,
                    *args.valid,
                    *(args.confirmations or ()),
                    *(args.native_rechecks or ()),
                )
                for path in sorted(directory.glob("*.jsonl.gz"))
            }
            | ({str(args.forks): digest(args.forks)} if args.forks else {}),
        },
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("train", "valid"):
        parser.add_argument(f"--{name}", type=Path, nargs="+", required=True)
    for name in ("parent", "out"):
        parser.add_argument(f"--{name}", type=Path, required=True)
    parser.add_argument("--seed", type=int, default=20261205)
    parser.add_argument("--device", default="cpu")
    parser.add_argument("--confirmations", type=Path, nargs="+")
    parser.add_argument("--forks", type=Path)
    override = parser.add_mutually_exclusive_group()
    override.add_argument("--headquarters-override", action="store_true")
    override.add_argument("--shortlist-override", action="store_true")
    override.add_argument("--native-shortlist-override", action="store_true")
    override.add_argument("--native-tactical-override", action="store_true")
    override.add_argument("--native-early-pressure-override", action="store_true")
    override.add_argument("--native-precontact-override", action="store_true")
    override.add_argument("--native-archive-plan", action="store_true")
    parser.add_argument("--native-precontact-context", action="store_true")
    parser.add_argument("--use-settled-regressions", action="store_true")
    parser.add_argument("--native-rechecks", type=Path, nargs="+")
    parser.add_argument("--all-native-offers", action="store_true")
    parser.add_argument("--rank-native-offers", action="store_true")
    parser.add_argument("--shared-native-utility", action="store_true")
    parser.add_argument("--warm-native-plan", type=Path)
    parser.add_argument("--native-course-replies", type=int, choices=range(3))
    parser.add_argument("--native-leg-values", action="store_true")
    parser.add_argument("--native-leg-auxiliary", action="store_true")
    parser.add_argument("--native-regression-head", action="store_true")
    parser.add_argument("--native-severe-regressions", action="store_true")
    parser.add_argument("--native-hq-safety", action="store_true")
    parser.add_argument("--research-checkpoint", action="store_true")
    parser.add_argument("--native-verify-fourth", action="store_true")
    parser.add_argument("--native-verify-counterplay", action="store_true")
    args = parser.parse_args()
    tactical_override = (
        args.native_tactical_override
        or args.native_early_pressure_override
        or args.native_archive_plan
    )
    windowed_override = tactical_override or args.native_precontact_override
    if (args.confirmations is None) != (args.forks is None):
        parser.error("--confirmations and --forks must be provided together")
    if args.shortlist_override and args.confirmations is None:
        parser.error("--shortlist-override requires confirmations")
    if (args.use_settled_regressions or args.native_rechecks) and not (
        args.headquarters_override or args.native_shortlist_override or windowed_override
    ):
        parser.error("Partial results and rechecks require native override labels")
    if args.all_native_offers and not (args.native_shortlist_override or windowed_override):
        parser.error("--all-native-offers requires a native shortlist or tactical override")
    if args.native_course_replies is not None and not (
        args.all_native_offers and args.native_shortlist_override
    ):
        parser.error("--native-course-replies requires all native shortlist offers")
    if args.native_leg_values and not (
        args.shared_native_utility
        and (args.native_course_replies is not None or args.native_verify_fourth)
    ):
        parser.error(
            "--native-leg-values requires a shared course model or four verified attackers"
        )
    if args.native_leg_auxiliary and not (args.native_leg_values and args.native_verify_fourth):
        parser.error("--native-leg-auxiliary requires four verified attacker payoffs")
    if args.native_regression_head and not (
        tactical_override and args.shared_native_utility and not args.native_leg_values
    ):
        parser.error("--native-regression-head requires shared tactical utility without leg values")
    if (args.native_severe_regressions or args.native_hq_safety) and not windowed_override:
        parser.error("Severity and headquarters safety need full native raid comparisons")
    if args.research_checkpoint and not tactical_override:
        parser.error("--research-checkpoint is for tactical override experiments")
    if args.native_verify_fourth and (not windowed_override or args.native_rechecks):
        parser.error(
            "--native-verify-fourth requires native tactical data without separate rechecks"
        )
    if args.native_verify_counterplay and not args.native_verify_fourth:
        parser.error("--native-verify-counterplay requires all four ordinary tactical trials")
    if (
        args.native_precontact_override
        or args.native_early_pressure_override
        or args.native_archive_plan
    ) and (not args.all_native_offers or not args.native_verify_fourth):
        parser.error("Precontact, early-pressure and archive plans need all offers and four trials")
    if args.native_archive_plan and (
        not args.use_settled_regressions or args.native_verify_counterplay
    ):
        parser.error("Archive plans need settled regressions and use their recorded follow-up")
    if args.native_precontact_context and not args.native_precontact_override:
        parser.error("--native-precontact-context needs --native-precontact-override")
    if args.rank_native_offers and not args.all_native_offers:
        parser.error("--rank-native-offers requires --all-native-offers")
    if args.shared_native_utility and not args.all_native_offers:
        parser.error("--shared-native-utility requires --all-native-offers")
    if args.warm_native_plan and (
        not args.all_native_offers or args.shared_native_utility or windowed_override
    ):
        parser.error(
            "--warm-native-plan requires --all-native-offers with the original architecture"
        )
    torch.manual_seed(args.seed)
    torch.set_num_threads(2)
    torch.use_deterministic_algorithms(True)
    if (
        args.headquarters_override
        or args.shortlist_override
        or args.native_shortlist_override
        or windowed_override
    ):
        fit_override(args)
        return
    confirmations = (
        load_confirmations(args.confirmations, args.forks) if args.confirmations else None
    )
    train, valid = (load_split(path, confirmations) for path in (args.train, args.valid))
    layouts = Counter(row[0] for row in train)
    if layouts.keys() & {row[0] for row in valid}:
        raise ValueError("Training and validation layouts overlap")
    checkpoint = json.loads(args.parent.read_text())
    parent, model = (load_model(checkpoint).to(args.device) for _ in range(2))
    reference = parent.requires_grad_(False)
    train, valid = (
        [
            (base, features.to(args.device), indices, settled, pairs)
            for base, features, indices, settled, pairs in rows
        ]
        for rows in (train, valid)
    )
    targets = [
        (base, features, reference(features), pairs) for base, features, _, _, pairs in train
    ]
    optimizer = torch.optim.AdamW(model.parameters(), lr=0.00015)
    winner = (0, 0)
    epochs = [{"epoch": 0, "validation": summarize(valid, model, reference)}]
    args.out.mkdir(parents=True, exist_ok=True)
    write_json(args.out / "plan.json", checkpoint)
    for epoch in range(1, 21):
        for batch in torch.randperm(len(targets)).split(12):
            losses = []
            for i in batch.tolist():
                base, features, original, pairs = targets[i]
                logits = model(features).flatten()
                loss = F.mse_loss(logits, original.flatten()) * 0.5
                if pairs:
                    better, worse = zip(*pairs, strict=True)
                    loss = loss + F.softplus(logits[list(worse)] - logits[list(better)]).mean()
                losses.append(loss / layouts[base])
            optimizer.zero_grad()
            torch.stack(losses).mean().backward()
            optimizer.step()
        verdict = summarize(valid, model, reference)
        epochs.append({"epoch": epoch, "validation": verdict})
        # A change needs more verified improvements than regressions.
        score = (
            verdict.get("improvement", 0)
            - 2 * verdict.get("regression", 0)
            - (verdict.get("unsettled", 0) if confirmations is not None else 0),
            verdict["fewer_stars"],
        )
        if score > winner and score[0] > 0:
            winner = score
            selected = epoch
            first, _, last = model
            write_json(
                args.out / "plan.json",
                {
                    "format": checkpoint["format"],
                    "hidden": [
                        {"weights": w, "bias": b, "output": o}
                        for w, b, o in zip(
                            first.weight.tolist(),
                            first.bias.tolist(),
                            last.weight.T.tolist(),
                            strict=True,
                        )
                    ],
                    "output_bias": last.bias.tolist(),
                },
            )
        print(f"epoch={epoch} {json.dumps(verdict)}", flush=True)
    write_json(
        args.out / "fit.json",
        {
            "parent": digest(args.parent),
            "device": args.device,
            "seed": args.seed,
            "selected_epoch": selected if winner[0] > 0 else 0,
            "train": len(train),
            "validation": len(valid),
            "train_pairs": sum(len(row[-1]) for row in train),
            "validation_pairs": sum(len(row[-1]) for row in valid),
            "confirmed_by_third_attacker": confirmations is not None,
            "inputs": {
                str(path): digest(path)
                for directory in (*args.train, *args.valid, *(args.confirmations or ()))
                for path in sorted(directory.glob("*.jsonl.gz"))
            }
            | ({str(args.forks): digest(args.forks)} if args.forks else {}),
            "epochs": epochs,
        },
    )


if __name__ == "__main__":
    main()
