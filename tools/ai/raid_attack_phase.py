"""Experimental phase-aware BoardTeacher adapter for native PvP battle decisions.

A worker requests the extended wire format explicitly. The native action list
is authoritative, including its order. Attack-value workers require that menu
even though they return no priors.
The queue contains one-based unit slots following the active shooter.
"""

import argparse
import hashlib
import json
import sys
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

if __package__:
    from . import raid_attack_spatial as spatial
    from .raid_attack_orders import log_multiplicity
else:
    import raid_attack_spatial as spatial
    from raid_attack_orders import log_multiplicity

SCHEMA = "raid-attack-phase-v1"
KINDS = 5


def search_targets(positions, *, budget):
    """Expand sparse PUCT counts for consecutive decisions in one played line.

    Each pair contains the phase board and (native action index, visits) rows.
    A paid turn can include several free maneuvers before the next board.
    The collector must keep the actual branch together and omit free moves.
    """
    if type(budget) is not int or budget <= 0:
        raise ValueError("Expected a positive search budget")
    targets = []
    expected = None
    for board, counts in positions:
        energy = board["energy"]
        if (
            board["schema"] != SCHEMA
            or board["side"] != "attack"
            or board["phase"] != "regular"
            or type(energy) is not int
            or energy < 0
            or (expected is not None and energy != expected)
        ):
            raise ValueError("Expected consecutive paid attack decisions")
        expected = energy + 1
        visits = np.zeros(len(board["actions"]), dtype=np.float64)
        total = 0
        for index, count in counts:
            if (
                type(index) is not int
                or not 0 <= index < len(visits)
                or visits[index] != 0
                or type(count) is not int
                or not 0 < count <= budget
            ):
                raise ValueError("Invalid or repeated search visit")
            visits[index] = count
            total += count
        if total != budget:
            raise ValueError("Incomplete search distribution")
        targets.append(visits / total)
    if not targets:
        raise ValueError("Empty search trajectory")
    return targets


@torch.no_grad()
def search_policy_metrics(logits, targets):
    """Measure a batch against fixed visit targets in native menu order.

    The policy must already mask padded moves. For each row, cross entropy
    splits into the cost of reaching a visited move and cross entropy within
    those moves. Search visits describe the teacher's choices, not wins.
    """
    if logits.ndim != 2 or not logits.numel() or targets.shape != logits.shape:
        raise ValueError("Expected matching nonempty batches of policy and visit targets")
    visited = targets > 0
    total = targets.sum(-1)
    if (targets < 0).any() or not torch.allclose(total, torch.ones_like(total)):
        raise ValueError("Expected normalized visit targets")
    if (logits.isnan() | logits.isposinf() | (visited & logits.isneginf())).any():
        raise ValueError("Invalid policy scores or masked visited move")
    scores = logits if logits.dtype == torch.float64 else logits.float()
    restricted = scores.masked_fill(~visited, -torch.inf)
    log_mass = scores.log_softmax(-1).masked_fill(~visited, -torch.inf).logsumexp(-1)
    log_conditional = restricted.log_softmax(-1).masked_fill(~visited, 0)
    within = -(targets * log_conditional).sum(-1)
    chosen = targets.gather(1, scores.argmax(-1, keepdim=True)).squeeze(1)
    return {
        "ce": within - log_mass,
        "support_cost": -log_mass,
        "within_ce": within,
        "support_mass": log_mass.exp(),
        "any_max": chosen == targets.amax(-1),
    }


def encode(board, *, tactical=False, range_aware=False):
    """Preserve native command indices. Never infer a maneuver from a short menu."""
    if range_aware and not tactical:
        raise ValueError("Minimum firing distances require tactical features")
    if board.get("schema") != SCHEMA:
        raise ValueError("Phase metadata required, use the spatial adapter for old boards")
    side, phase = board["side"], board["phase"]
    attack = side == "attack"
    free = phase == "maneuver"
    active, waiting = board["active"], board["queue"]
    flags = [board["vehicle_skills"], board["maneuver_after_shot"]]
    g, energy = board["globals"], board["energy"]
    if (
        side not in ("attack", "defence")
        or phase not in ("regular", "maneuver")
        or len(g) != 9
        or g[0] != int(attack)
        or type(energy) is not int
        or energy < 0
        or not np.isclose(g[1], energy / 80, rtol=1e-6, atol=0)
        or type(active) is not int
        or not isinstance(waiting, list)
        or any(type(v) is not bool for v in flags)
        or (free and not (attack and flags[0] and energy >= 1 and active > 0))
        or (not free and (active != 0 or waiting))
    ):
        raise ValueError("Inconsistent phase, side or energy")
    # The original encoder only accepts attack. Geometry and unit channels
    # are always in native attack coordinates, including on defence.
    x = spatial.encode(dict(board, globals=[1, *g[1:]]))
    x["g"][0] = float(attack)
    n = len(x["units"])
    traits = np.asarray(board["mechanics"])
    if n == 0 and traits.shape == (0,):
        traits = np.empty((0, 4), np.int32)
    if (
        traits.shape != (n, 4)
        or traits.dtype.kind not in "iu"
        or (traits < 0).any()
        or (traits[:, 2:] > 1).any()
    ):
        raise ValueError("Expected one native mechanics row per unit")
    rank = np.zeros(n, np.int64)
    for i, slot in enumerate([active, *waiting] if free else [], 1):
        if (
            type(slot) is not int
            or not 1 <= slot <= n
            or rank[slot - 1]
            or not x["live"][slot - 1]
            or not x["units"][slot - 1, 12]
            or not traits[slot - 1, 2]
        ):
            raise ValueError("Invalid pending vehicle slot")
        rank[slot - 1] = i
    kind, actor, target = x["command"][:, :3].T
    cost = board["cost"]
    expected = (kind != 1) & attack & ~np.bool_(free)
    if (
        len(cost) != len(kind)
        or any(type(v) is not int for v in cost)
        or not np.array_equal(cost, expected)
    ):
        raise ValueError("Incorrect energy cost for a native action")
    if (not attack and (kind == 1).any()) or (
        free and not ((kind == 0) | ((kind == 2) & (actor == active))).all()
    ):
        raise ValueError("Action unavailable in this phase")
    units = x["units"]
    if (actor.any() and not units[actor[actor > 0] - 1, 12 if attack else 13].all()) or (
        target.any() and (units[target[target > 0] - 1, 12] != int(not attack)).any()
    ):
        raise ValueError("Command on the wrong side")
    if free:
        travel = traits[:, 1]
        reachable = np.max(np.abs(x["command"][kind == 2, 3:] - x["xy"][active - 1]), axis=1)
        if (
            not 0 < travel[active - 1] <= 2
            or travel[rank != 1].any()
            or (reachable > travel[active - 1]).any()
            or (reachable == 0).any()
        ):
            raise ValueError("Illegal maneuver destination or travel limit")
    x["mechanics"] = traits.astype(np.float32)
    x["mechanics"][:, :2] /= 8
    x["rank"] = rank
    x["phase"] = np.array([free, *flags, np.log1p(len(waiting))], np.float32)
    x["kind_mask"] = np.bincount(kind, minlength=KINDS) > 0
    x["cost"] = np.asarray(cost, np.float32)
    x["multiplicity"] = log_multiplicity(x["command"])
    if range_aware:
        x["tactical"] = spatial.motion.features(x, minimum=traits[:, 0], holding=active)
    elif tactical:
        x["tactical"] = spatial.motion.features(x)
    # Hold has no actor on the legacy wire, but declines this shooter's move.
    x["actor"] = np.where((kind == 0) & free, active, actor).astype(np.int64)
    return x


def batch(rows, device="cpu"):
    x = spatial.batch(rows, device)
    for key in ("phase", "kind_mask"):
        x[key] = torch.as_tensor(np.stack([r[key] for r in rows]), device=device)
    for key, width in (
        ("actor", "command"),
        ("cost", "command"),
        ("multiplicity", "command"),
        ("rank", "units"),
        ("mechanics", "units"),
    ):
        size = x[width].shape[1]
        block = np.zeros((len(rows), size, *rows[0][key].shape[1:]), dtype=rows[0][key].dtype)
        for i, r in enumerate(rows):
            block[i, : len(r[key])] = r[key]
        x[key] = torch.as_tensor(block, device=device)
    return x


class CellRefinement(nn.Module):
    """Refine positions of a given mover. Keep regular action and mover mass fixed."""

    def __init__(self, tactical, *, range_aware=False):
        super().__init__()
        if (
            type(tactical) is not bool
            or type(range_aware) is not bool
            or (range_aware and not tactical)
        ):
            raise ValueError("Invalid cell feature flag")
        self.tactical = tactical
        self.range_aware = range_aware
        width = spatial.WIDTH + 16 + 6 + 4 + 4 + 1 + spatial.motion.FEATURES
        self.head = nn.Sequential(nn.Linear(width, 48), nn.GELU(), nn.Linear(48, 1, bias=False))

    def forward(self, x, units, patch, logits):
        actor = x["actor"]
        kind = x["command"][..., 0]
        free = x["phase"][:, :1].bool()
        attack = x["g"][:, :1].bool()
        # A free Hold belongs to the active shooter's conditional choices.
        mask = x["legal"] & attack & ((kind == 2) | (free & (kind == 0)))
        if self.tactical:
            hints = x["tactical"]
        else:
            hints = logits.new_zeros((*logits.shape, spatial.motion.FEATURES))
        features = torch.cat(
            [
                spatial.gather(units, actor),
                patch,
                x["geometry"],
                x["phase"][:, None].expand(-1, actor.shape[1], -1),
                spatial.gather(F.pad(x["mechanics"], (0, 0, 1, 0)), actor),
                (kind == 0).float().unsqueeze(-1),
                hints,
            ],
            -1,
        )
        scores = logits + self.head(features).squeeze(-1)
        groups = units.shape[1]
        _, mass = spatial.motion.group_log_probs(logits, actor, mask, groups)
        conditional, _ = spatial.motion.group_log_probs(scores, actor, mask, groups)
        return torch.where(mask, conditional + mass.gather(1, actor), logits)


class PhaseAttack(spatial.SpatialAttack):
    """Shared spatial backbone with queue-aware values and native action logits."""

    def __init__(self, *, balance_orders=False):
        super().__init__()
        if type(balance_orders) is not bool:
            raise ValueError("Expected a boolean order balancing flag")
        self.balance_orders = balance_orders
        self.attack_value_only = False
        self.refiner = None
        w = spatial.WIDTH
        self.rules = nn.Linear(6, w, bias=False)
        self.edge = nn.Sequential(
            nn.Linear(2 * w + 16 + 6 + self.kind.embedding_dim + 1, w), nn.GELU()
        )
        self.board = nn.Sequential(nn.Linear(3 * w + 4 + KINDS, w), nn.GELU())
        self.policy = nn.Sequential(nn.Linear(4 * w, 64), nn.GELU(), nn.Linear(64, 1, bias=False))

    def initialize(self, parent):
        """Copy the existing spatial backbone, leaving task-specific heads fresh."""
        with torch.no_grad():
            for name in ("first", "second", "world", "entity", "blocks", "norm"):
                getattr(self, name).load_state_dict(getattr(parent, name).state_dict())

    def _score_actions(self, x):
        """Return the original phase scores and a joint embedding per native action."""
        state, backbone, patch = self.context(x)
        rank = x["rank"]
        priority = (rank > 0).float() / rank.clamp_min(1)
        rules = torch.cat([x["mechanics"], (rank == 1).unsqueeze(-1), priority.unsqueeze(-1)], -1)
        units = backbone + F.pad(self.rules(rules) * x["live"][..., None], (0, 0, 1, 0))
        # Ranks travel with each object under a permutation of the native slots.
        queue = (units[:, 1:] * priority[..., None]).sum(1)
        kind, _, target = x["command"][..., :3].unbind(-1)
        actor = x["actor"]
        legal = x["legal"]
        edge = (
            self.edge(
                torch.cat(
                    [
                        spatial.gather(units, actor),
                        spatial.gather(units, target),
                        patch,
                        self.kind(kind),
                        x["geometry"],
                        x["cost"][..., None],
                    ],
                    -1,
                )
            )
            * legal[..., None]
        )

        # Aggregate every destination before scoring a unit. No chosen action
        # or outcome is needed, and adding padding contributes zero mass.
        # Keep the reductions in float32 even under autocast. In-place scatter
        # requires matching dtypes and large menus may exceed half precision.
        weights = legal.float()
        features = edge.float()

        def grouped(index):
            count = weights.new_zeros(units.shape[:2]).scatter_add_(1, index, weights)
            total = features.new_zeros(units.shape).scatter_add_(
                1, index[..., None].expand_as(features), features
            )
            means = total / count.clamp_min(1)[..., None]
            return spatial.gather(means, index) * (index != 0)[..., None]

        menu = features.sum(1) / legal.sum(1, keepdim=True).clamp_min(1)
        context = self.board(torch.cat([state, queue, menu, x["phase"], x["kind_mask"]], -1))
        joint = torch.cat(
            [context[:, None].expand_as(edge), edge, grouped(actor), grouped(target)], -1
        )
        logits = self.policy(joint).squeeze(-1)
        if self.balance_orders:
            logits = logits - x["multiplicity"]
        if self.refiner is not None:
            logits = self.refiner(x, backbone, patch, logits)
        scores = dict(
            policy=logits.masked_fill(~legal, torch.finfo(logits.dtype).min),
            stars=self.value(context),
        )
        return scores, joint

    def forward(self, x):
        return self._score_actions(x)[0]


class ContinuationAttack(PhaseAttack):
    """Predict final star logits and pairwise scores per action from a single board.

    Use encode(board, tactical=True, range_aware=True). Only legal rows may be
    used in a loss. Padded outcomes are zero and preference uses the policy mask.
    """

    def __init__(self, *, balance_orders=False):
        super().__init__(balance_orders=balance_orders)
        width = 4 * spatial.WIDTH + spatial.motion.FEATURES + 2 * 4
        self.continuation = nn.Sequential(nn.Linear(width, 64), nn.GELU())
        self.outcomes = nn.Linear(64, 4)
        # A constant offset cancels in every comparison within one menu.
        self.preference = nn.Linear(64, 1, bias=False)

    def _continuation_scores(self, x):
        if "tactical" not in x:
            raise ValueError("Encode continuations with tactical=True, range_aware=True")
        scores, joint = self._score_actions(x)
        mechanics = F.pad(x["mechanics"], (0, 0, 1, 0))
        # A free Hold belongs to the active shooter, although its wire slot is zero.
        actor = spatial.gather(mechanics, x["actor"])
        target = spatial.gather(mechanics, x["command"][..., 2])
        hidden = self.continuation(torch.cat([joint, x["tactical"], actor, target], -1))
        illegal = ~x["legal"]
        scores["outcomes"] = self.outcomes(hidden).masked_fill(illegal[..., None], 0)
        preference = self.preference(hidden).squeeze(-1)
        scores["preference"] = preference.masked_fill(illegal, torch.finfo(preference.dtype).min)
        return scores, hidden

    def forward(self, x):
        return self._continuation_scores(x)[0]


def attack_value_checkpoint(model, *, value_trained):
    """Export a trained position head and its shared features for Rust leaf evaluation."""
    if value_trained is not True or not isinstance(model, PhaseAttack):
        raise ValueError("Expected a trained phase value head")
    # The per-action continuation, destination and preference heads run after
    # the state embedding. They have no effect on its star distribution.
    state = {
        k: v.detach().cpu().clone()
        for k, v in model.state_dict().items()
        if not k.startswith(("continuation.", "outcomes.", "preference.", "refiner.", "at_budget."))
    }
    return dict(
        schema=SCHEMA,
        model=state,
        balance_orders=model.balance_orders,
        value_trained=True,
        attack_value_only=True,
    )


@torch.inference_mode()
def recommend(model, boards, device="cpu"):
    if not boards:
        return []
    if model.attack_value_only and any(b["side"] != "attack" or not b["actions"] for b in boards):
        raise ValueError("Attack value requires the native attack menu")
    continuation = isinstance(model, ContinuationAttack)
    tactical = continuation or (model.refiner is not None and model.refiner.tactical)
    range_aware = continuation or (tactical and model.refiner.range_aware)
    x = batch([encode(b, tactical=tactical, range_aware=range_aware) for b in boards], device)
    out = model(x)
    policy = out["policy"].softmax(-1).masked_fill(~x["legal"], 0).cpu()
    stars = out["stars"].softmax(-1).cpu()
    if not torch.isfinite(policy).all() or not torch.isfinite(stars).all():
        raise ValueError("Non-finite phase teacher output")
    return [
        dict(
            priors=[] if model.attack_value_only else policy[i, : len(b["actions"])].tolist(),
            stars=stars[i].tolist(),
        )
        for i, b in enumerate(boards)
    ]


def load(path, *, require_value=False, destinations=None):
    data = torch.load(path, map_location="cpu", weights_only=True)
    if data.get("schema") != SCHEMA:
        raise ValueError("Expected a phase teacher checkpoint")
    attack_value_only = data.get("attack_value_only", False)
    if type(attack_value_only) is not bool:
        raise ValueError("Expected boolean attack_value_only flag")
    if attack_value_only and destinations is not None:
        raise ValueError("Attack value does not supply a movement policy")
    if (require_value or attack_value_only) and data.get("value_trained") is not True:
        raise ValueError("BoardTeacher requires a trained value head")
    model = PhaseAttack(balance_orders=data.get("balance_orders", False))
    model.load_state_dict(data["model"])
    model.attack_value_only = attack_value_only
    if destinations is not None:
        cells = torch.load(destinations, map_location="cpu", weights_only=True)
        if (
            cells.get("schema") not in ("phase-cell-probe-1", "phase-cell-probe-2")
            or cells.get("parent") != hashlib.sha256(Path(path).read_bytes()).hexdigest()
        ):
            raise ValueError("Destination checkpoint does not match the phase policy")
        model.refiner = CellRefinement(
            cells["tactical"], range_aware=cells["schema"] == "phase-cell-probe-2"
        )
        model.refiner.head.load_state_dict(cells["head"])
    return model.eval()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("worker",))
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("--destinations", type=Path)
    args = parser.parse_args()
    torch.set_num_threads(1)
    model = load(args.checkpoint, require_value=True, destinations=args.destinations)
    print("ready " + SCHEMA + (" attack-value" if model.attack_value_only else ""), flush=True)
    for line in sys.stdin:
        reply = recommend(model, [json.loads(line)])[0]
        print(json.dumps(reply, allow_nan=False), flush=True)


if __name__ == "__main__":
    main()
