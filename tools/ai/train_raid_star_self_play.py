"""Fit compact PvP policy and four-star value heads on native two-sided PUCT games."""

import argparse
import gzip
import json
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

ENTITY = "warzone-self-play-policy-v3"
ENTITY_FINISH = "warzone-self-play-policy-v10"
VALUE_INPUTS = 119
OBJECTIVE_INPUTS = 16


class Head(nn.Module):
    def __init__(self, checkpoint, outputs):
        super().__init__()
        hidden = checkpoint["hidden"]
        self.hidden = nn.Linear(len(hidden[0]["weights"]), len(hidden))
        self.output = nn.Linear(len(hidden), outputs, bias=outputs > 1)
        with torch.no_grad():
            self.hidden.weight.copy_(torch.tensor([row["weights"] for row in hidden]))
            self.hidden.bias.copy_(torch.tensor([row["bias"] for row in hidden]))
            weights = torch.tensor([row["output"] for row in hidden]).reshape(len(hidden), outputs)
            self.output.weight.copy_(weights.T)
            if self.output.bias is not None:
                self.output.bias.copy_(torch.tensor(checkpoint["output_bias"]))

    def forward(self, inputs):
        return self.output(F.relu(self.hidden(inputs)))

    def export(self, checkpoint):
        outputs = self.output.weight.detach().cpu().T.tolist()
        checkpoint["hidden"] = [
            {
                "weights": weights,
                "bias": bias,
                "output": out[0] if self.output.bias is None else out,
            }
            for weights, bias, out in zip(
                self.hidden.weight.tolist(), self.hidden.bias.tolist(), outputs, strict=True
            )
        ]
        if self.output.bias is not None:
            checkpoint["output_bias"] = self.output.bias.tolist()


def samples(
    game,
    separate_finish=False,
    use_continuations=False,
    *,
    settled_choices=False,
    objective_value=False,
):
    payout = game["payout"]
    if (payout is not None) != (game["termination"] == "terminal"):
        raise ValueError(f"Inconsistent payout for raid {game['raid']}")
    if game["termination"] == "cleanup" or (use_continuations and "continuation" in game):
        end = game.get("continuation")
        if (
            game["termination"] not in ("turn_limit", "repetition", "cleanup")
            or not isinstance(end, dict)
            or not {"plies", "termination", "payout"} <= end.keys()
            or type(end["plies"]) is not int
            or end["plies"] < game["plies"]
            or (end["payout"] is not None) != (end["termination"] == "terminal")
        ):
            raise ValueError(f"Inconsistent continuation for raid {game['raid']}")
        if use_continuations:
            payout = end["payout"]
    target = -1 if payout is None else payout["stars"]
    if payout is not None and target not in range(4):
        raise ValueError(f"Invalid star target for raid {game['raid']}")
    positions = game["samples"]
    if "opponent" in game and any(pos["side"] != "defence" for pos in positions):
        raise ValueError(f"Scripted attack leaked into policy targets for raid {game['raid']}")
    # A rescue used an unvisited action outside the recorded visit budget.
    # Exclude the stale distribution before computing per-game weights.
    positions = [pos for pos in positions if not pos.get("repetition_rescue", False)]
    if settled_choices:
        if payout is None:
            return
        positions = [pos for pos in positions if len(pos["actions"]) > 1]
    for pos in positions:
        visits, features = zip(*pos["actions"], strict=True)
        visits = np.asarray(visits, dtype=np.float32)
        features = np.asarray(features, dtype=np.float32)
        value = np.asarray(pos["value"], dtype=np.float32)
        inclusion = pos["zero_inclusion"]
        if not (0 < inclusion <= 1 and visits.sum() > 0 and np.all(visits >= 0)):
            raise ValueError(f"Invalid search distribution for raid {game['raid']}")
        if separate_finish:
            if "finish_index" not in pos:
                raise ValueError("Regenerate the samples with finish_index before training v10")
            finish = pos["finish_index"]
            flag = np.zeros(len(visits), dtype=np.float32)
            if finish is not None:
                if (
                    type(finish) is not int
                    or not 0 <= finish < len(visits)
                    or pos["side"] != "attack"
                ):
                    raise ValueError("Invalid sampled Finish action")
                flag[finish] = 1
            if features.shape == (len(visits), 104):
                features = np.column_stack((features, flag))
            elif features.shape == (len(visits), 105) and not np.array_equal(features[:, -1], flag):
                raise ValueError("Finish feature does not match the sampled action")
        width = 105 if separate_finish else 104
        if features.shape != (len(visits), width) or value.shape != (VALUE_INPUTS,):
            raise ValueError(f"Unexpected native feature dimensions for raid {game['raid']}")
        if objective_value:
            objective = pos.get("objective")
            if (
                not isinstance(objective, list)
                or len(objective) != OBJECTIVE_INPUTS
                or any(type(x) not in (int, float) for x in objective)
                or not np.isfinite(np.asarray(objective, dtype=np.float32)).all()
            ):
                raise ValueError(f"Missing or invalid objective features for raid {game['raid']}")
            value = np.concatenate((value, objective), dtype=np.float32)
        yield features, visits, inclusion, value, target, 1 / len(positions)


def batch(records, device):
    width = max(len(row[0]) for row in records)
    inputs = np.zeros((len(records), width, records[0][0].shape[1]), dtype=np.float32)
    mass = np.zeros((len(records), width), dtype=np.float32)
    correction = np.full((len(records), width), -1e8, dtype=np.float32)
    for i, (features, visits, inclusion, *_) in enumerate(records):
        n = len(visits)
        inputs[i, :n] = features
        mass[i, :n] = visits / visits.sum()
        # Visited actions are always present. Estimate the missing zero-visit
        # contribution to the softmax denominator from its sampled actions.
        correction[i, :n] = np.where(visits == 0, -np.log(inclusion), 0)
    arrays = (
        inputs,
        mass,
        correction,
        np.stack([r[3] for r in records]),
        np.array([r[4] for r in records]),
        np.array([r[5] for r in records], dtype=np.float32),
    )
    return tuple(torch.as_tensor(item, device=device) for item in arrays)


def training_head(value, objective_value):
    base = value.get("pvp_head")
    if (
        not base
        or base.get("spatial")
        or not base.get("hidden")
        or any(len(n["weights"]) != VALUE_INPUTS for n in base["hidden"])
    ):
        raise ValueError("Expected a compact pvp_head")
    head = value.get("pvp_objective_head")
    if head is not None:
        if not objective_value:
            raise ValueError("An existing pvp_objective_head requires --objective-value")
        if (
            head.get("standalone") is not True
            or head.get("side") is not None
            or head.get("shared_across_turns")
            or head.get("spatial")
            or not head.get("hidden")
            or any(len(n["weights"]) != VALUE_INPUTS + OBJECTIVE_INPUTS for n in head["hidden"])
        ):
            raise ValueError("Expected a compact standalone pvp_objective_head for both sides")
        return head
    if not objective_value:
        return base
    # Match the prior's logits exactly on initialization, keeping the prior frozen.
    return {
        "standalone": True,
        "output_bias": base["output_bias"],
        "hidden": [
            dict(n, weights=n["weights"] + [0.0] * OBJECTIVE_INPUTS) for n in base["hidden"]
        ],
    }


def fit(
    policy,
    value,
    records,
    epochs,
    seed,
    device,
    *,
    independent_clipping=False,
    objective_value=False,
):
    head = training_head(value, objective_value)
    if not any(r[4] >= 0 for r in records):
        raise ValueError("The training set has no official terminal star targets")
    torch.manual_seed(seed)
    rng = np.random.default_rng(seed)
    policy_net = Head(policy, 1).to(device)
    value_net = Head(head, 4).to(device)
    parameters = [*policy_net.parameters(), *value_net.parameters()]
    optimizer = torch.optim.AdamW(parameters, lr=0.001, weight_decay=0.001)
    for _ in range(epochs):
        order = rng.permutation(len(records))
        for start in range(0, len(records), 64):
            x, y, adjustment, z, stars, weights = batch(
                [records[i] for i in order[start : start + 64]], device
            )
            log_policy = (policy_net(x).squeeze(-1) + adjustment).log_softmax(-1)
            loss = (-(log_policy * y).sum(-1) * weights).sum() / weights.sum()
            paid = stars >= 0
            if paid.any():
                value_loss = F.cross_entropy(value_net(z[paid]), stars[paid], reduction="none")
                loss = loss + (value_loss * weights[paid]).sum() / weights[paid].sum()
            if not torch.isfinite(loss):
                raise ValueError("Non-finite self-play loss")
            optimizer.zero_grad()
            loss.backward()
            if independent_clipping:
                # The networks share no parameters. A change to value targets
                # should leave the policy update unchanged in a paired study.
                torch.nn.utils.clip_grad_norm_(policy_net.parameters(), 3.0)
                torch.nn.utils.clip_grad_norm_(value_net.parameters(), 3.0)
            else:
                torch.nn.utils.clip_grad_norm_(parameters, 3.0)
            optimizer.step()
    policy_net.export(policy)
    value_net.export(head)
    if objective_value:
        value["pvp_objective_head"] = head


def fit_value_steps(value, games, steps, seed, device, *, objective_value=False):
    """Sample games uniformly, then one decision per draw, with replacement."""
    if steps < 1 or not games or any(not game for game in games):
        raise ValueError("Fixed updates require a positive step count and non-empty games")
    head = training_head(value, objective_value)
    torch.manual_seed(seed)
    rng = np.random.default_rng(seed)
    net = Head(head, 4).to(device)
    optimizer = torch.optim.AdamW(net.parameters(), lr=0.001, weight_decay=0.001)
    seen = set()
    for _ in range(steps):
        batch = []
        for u, v in rng.random((64, 2)):
            index = int(u * len(games))
            seen.add(index)
            game = games[index]
            batch.append(game[int(v * len(game))])
        features, labels = zip(*batch, strict=True)
        x = torch.as_tensor(np.stack(features), device=device)
        y = torch.as_tensor(labels, device=device, dtype=torch.long)
        loss = F.cross_entropy(net(x), y)
        if not torch.isfinite(loss):
            raise ValueError("Non-finite value loss")
        optimizer.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 3.0, error_if_nonfinite=True)
        optimizer.step()
    net.export(head)
    if objective_value:
        value["pvp_objective_head"] = head
    return len(seen)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--value", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    schedule = parser.add_mutually_exclusive_group()
    schedule.add_argument("--epochs", type=int, default=5)
    schedule.add_argument(
        "--value-steps",
        type=int,
        help="Freeze policy and run N updates of 64 settled choices sampled uniformly by game",
    )
    parser.add_argument(
        "--defence-only", action="store_true", help="Restrict --value-steps to defence turns"
    )
    parser.add_argument("--seed", type=int, default=48)
    parser.add_argument("--device", default="cuda")
    parser.add_argument(
        "--independent-clipping",
        action="store_true",
        help="Clip each head separately when comparing supervision on identical samples",
    )
    parser.add_argument(
        "--use-continuations",
        action="store_true",
        help="Use official payouts after stalls or strategic cleanup on the original positions",
    )
    parser.add_argument(
        "--objective-value",
        action="store_true",
        help="Train a standalone PvP value head with 16 extra objective features and freeze pvp_head",
    )
    parser.add_argument(
        "--settled-choices",
        action="store_true",
        help="Keep settled raids with at least two retained actions per sampled decision",
    )
    parser.add_argument(
        "--separate-finish",
        action="store_true",
        help="Upgrade a v3 entity policy to v10 using samples with finish_index",
    )
    parser.add_argument("games", type=Path, nargs="+", help="Native JSONL or .gz outputs")
    args = parser.parse_args()
    if args.epochs < 1:
        parser.error("--epochs must be positive")
    fixed = args.value_steps is not None
    if fixed and args.value_steps < 1:
        parser.error("--value-steps must be positive")
    if args.defence_only and not fixed:
        parser.error("--defence-only requires --value-steps")
    policy, value = (json.loads(path.read_text()) for path in (args.policy, args.value))
    if policy["format"] not in (ENTITY, ENTITY_FINISH):
        parser.error("Expected a v3 or v10 entity policy")
    if args.separate_finish and policy["format"] == ENTITY:
        if fixed:
            parser.error("Cannot upgrade a frozen v3 policy with --separate-finish")
        for neuron in policy["hidden"]:
            neuron["weights"].append(0.0)
        policy["format"] = ENTITY_FINISH
    records = []
    count = 0
    for path in args.games:
        with (gzip.open if path.suffix == ".gz" else open)(path, "rt") as source:
            for game in map(json.loads, source):
                if args.defence_only:
                    game["samples"] = [s for s in game["samples"] if s["side"] == "defence"]
                data = samples(
                    game,
                    policy["format"] == ENTITY_FINISH,
                    args.use_continuations,
                    settled_choices=fixed or args.settled_choices,
                    objective_value=args.objective_value,
                )
                if fixed:
                    choices = [(r[3], r[4]) for r in data]
                    if choices:
                        records.append(choices)
                else:
                    before = len(records)
                    records.extend(data)
                    count += int(len(records) > before)
    if fixed:
        count = fit_value_steps(
            value,
            records,
            args.value_steps,
            args.seed,
            args.device,
            objective_value=args.objective_value,
        )
    else:
        fit(
            policy,
            value,
            records,
            args.epochs,
            args.seed,
            args.device,
            independent_clipping=args.independent_clipping,
            objective_value=args.objective_value,
        )
        policy["training_battles"] += count
    value["training_battles"] += count
    args.out.mkdir(parents=True, exist_ok=True)
    for name, model in (("policy", policy), ("value", value)):
        (args.out / f"{name}.json").write_text(json.dumps(model, separators=(",", ":")) + "\n")


if __name__ == "__main__":
    main()
