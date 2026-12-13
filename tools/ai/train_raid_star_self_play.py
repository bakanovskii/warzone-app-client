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


def samples(game, separate_finish=False, use_continuations=False, *, settled_choices=False):
    payout = game["payout"]
    if (payout is not None) != (game["termination"] == "terminal"):
        raise ValueError(f"Inconsistent payout for raid {game['raid']}")
    if use_continuations and "continuation" in game:
        end = game["continuation"]
        if (
            game["termination"] not in ("turn_limit", "repetition")
            or end["plies"] < game["plies"]
            or (end["payout"] is not None) != (end["termination"] == "terminal")
        ):
            raise ValueError(f"Inconsistent continuation for raid {game['raid']}")
        payout = end["payout"]
    target = -1 if payout is None else payout["stars"]
    if payout is not None and target not in range(4):
        raise ValueError(f"Invalid star target for raid {game['raid']}")
    positions = game["samples"]
    if "opponent" in game and any(pos["side"] != "defence" for pos in positions):
        raise ValueError(f"Scripted attack leaked into policy targets for raid {game['raid']}")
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
        if features.shape != (len(visits), width) or value.shape != (119,):
            raise ValueError(f"Unexpected native feature dimensions for raid {game['raid']}")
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


def fit(policy, value, records, epochs, seed, device, *, independent_clipping=False):
    if not any(r[4] >= 0 for r in records):
        raise ValueError("The training set has no official terminal star targets")
    torch.manual_seed(seed)
    rng = np.random.default_rng(seed)
    policy_net = Head(policy, 1).to(device)
    value_net = Head(value["pvp_head"], 4).to(device)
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
    value_net.export(value["pvp_head"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--policy", type=Path, required=True)
    parser.add_argument("--value", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--epochs", type=int, default=5)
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
        help="Use official payouts from --continue-stalled for value labels on the original positions",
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
    policy, value = (json.loads(path.read_text()) for path in (args.policy, args.value))
    if policy["format"] not in (ENTITY, ENTITY_FINISH):
        parser.error("Expected a v3 or v10 entity policy")
    if args.separate_finish and policy["format"] == ENTITY:
        for neuron in policy["hidden"]:
            neuron["weights"].append(0.0)
        policy["format"] = ENTITY_FINISH
    records = []
    count = 0
    for path in args.games:
        with (gzip.open if path.suffix == ".gz" else open)(path, "rt") as source:
            for game in map(json.loads, source):
                before = len(records)
                records.extend(
                    samples(
                        game,
                        policy["format"] == ENTITY_FINISH,
                        args.use_continuations,
                        settled_choices=args.settled_choices,
                    )
                )
                count += int(not args.settled_choices or len(records) > before)
    fit(
        policy,
        value,
        records,
        args.epochs,
        args.seed,
        args.device,
        independent_clipping=args.independent_clipping,
    )
    args.out.mkdir(parents=True, exist_ok=True)
    for name, model in (("policy", policy), ("value", value)):
        model["training_battles"] += count
        (args.out / f"{name}.json").write_text(json.dumps(model, separators=(",", ":")) + "\n")


if __name__ == "__main__":
    main()
