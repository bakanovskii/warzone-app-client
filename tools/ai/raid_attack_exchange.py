"""Compare searched PvP orders and learn auxiliary forecasts from separate rollouts.

Cache candidate_features once per root with a frozen phase encoder. Only the
root observation and its search statistics are available at prediction time.
Use map-disjoint training folds, including when a map has multiple archives.
"""

import math

import torch
from torch import nn
from torch.nn import functional as F

if __package__:
    from . import raid_attack_phase as phase
else:
    import raid_attack_phase as phase

HORIZONS = (1, 4, 8)
# Losses refer to the original roster. Exposure is the largest direct volley
# against one current target, including reinforcements, after the last reply.
OUTCOMES = (
    "attacker_hp_lost",
    "guard_hp_lost",
    "attackers_lost",
    "guards_lost",
    "attacker_firepower_lost",
    "guard_firepower_lost",
    "attacker_exposure",
    "guard_exposure",
    "attacker_exposed_firepower",
    "guard_exposed_firepower",
    "stars_gained",
    "buildings_destroyed",
    "hq_hp_lost",
)
MENU_WIDTH = 48
INPUT_WIDTH = 4 * phase.spatial.WIDTH + phase.spatial.motion.FEATURES + 8 + MENU_WIDTH


def search_features(board, choice):
    """Fixed-width features of one legal, visited command from a root review."""
    j = choice["index"]
    n, forced, q = choice["visits"], choice["forced"], choice["q"]
    if not 0 <= j < len(board["actions"]) or n <= 0 or not 0 <= forced <= n or not math.isfinite(q):
        raise ValueError("Invalid reviewed command")
    kind, actor, target, x, y = board["actions"][j]
    result = [q, math.log(n), forced, int(n == forced)]
    result.extend(int(kind == k) for k in range(5))
    for slot in (actor, target):
        result.extend(board["units"][slot - 1][2:] if slot else [0] * 15)
        result.extend(board["mechanics"][slot - 1] if slot else [0] * 4)
    hq = next((u for u in board["units"] if u[15]), None)
    if hq is None:
        raise ValueError("Raid observation lacks headquarters")
    result.append(math.hypot(x - hq[0], y - hq[1]))
    return result


@torch.no_grad()
def candidate_features(encoder, board, choices):
    """Return one feature row per reviewed command, preserving the caller's order."""
    indices = [c["index"] for c in choices]
    if encoder.training or board["phase"] != "regular" or board["side"] != "attack":
        raise ValueError("Expected a frozen encoder and a regular raid attack")
    if len(indices) < 2 or len(set(indices)) != len(indices):
        raise ValueError("Expected at least two distinct commands")
    menu = [search_features(board, c) for c in choices]
    device = next(encoder.parameters()).device
    x = phase.batch([phase.encode(board, tactical=True, range_aware=True)], device)
    _, joint = encoder._score_actions(x)
    mechanics = F.pad(x["mechanics"], (0, 0, 1, 0))
    return torch.cat(
        [
            joint[0, indices],
            x["tactical"][0, indices],
            mechanics[0, x["actor"][0, indices]],
            mechanics[0, x["command"][0, indices, 2]],
            joint.new_tensor(menu),
        ],
        dim=-1,
    )


class ExchangeRanker(nn.Module):
    """A shared action scorer with outcome and multi-horizon auxiliary heads."""

    def __init__(self, *, ranking="per_side"):
        super().__init__()
        if ranking not in ("shared", "swing", "per_side"):
            raise ValueError("Unknown exchange comparison mode")
        self.register_buffer("center", torch.zeros(INPUT_WIDTH))
        self.register_buffer("scale", torch.ones(INPUT_WIDTH))
        self.register_buffer("units", torch.tensor([8, 8, 2, 2, 8, 8, 6, 6, 6, 6, 1, 2, 12.0]))
        self.hidden = nn.Sequential(
            nn.Linear(INPUT_WIDTH, 96), nn.GELU(), nn.Linear(96, 64), nn.GELU()
        )
        self.preference = nn.Linear(64, 1, bias=False)
        self.stars = nn.Linear(64, 4)
        self.forecast = nn.Linear(64, len(HORIZONS) * len(OUTCOMES))
        # A pairwise margin has arbitrary scale. Applying its classification
        # gradient to hit points encourages exaggerated damage estimates.
        self.ranking = ranking
        self.comparison = None
        if ranking != "shared":
            width = 3 if ranking == "per_side" else 1
            self.comparison = nn.Linear(64, len(HORIZONS) * width, bias=False)

    @torch.no_grad()
    def calibrate(self, training_features):
        rows = training_features.reshape(-1, INPUT_WIDTH)
        if not rows.numel() or not torch.isfinite(rows).all():
            raise ValueError("Expected finite training observations")
        spread, mean = torch.std_mean(rows, dim=0, correction=0)
        self.center.copy_(mean)
        self.scale.copy_(spread.clamp_min(1e-4))

    def forward(self, features):
        hidden = self.hidden(((features - self.center) / self.scale).clamp(-8, 8))
        output = {
            "preference": self.preference(hidden).squeeze(-1),
            "stars": self.stars(hidden),
            "exchange": self.forecast(hidden).unflatten(-1, (len(HORIZONS), len(OUTCOMES)))
            * self.units,
        }
        if self.comparison is not None:
            output["comparison"] = self.comparison(hidden).unflatten(-1, (len(HORIZONS), -1))
        return output

    @staticmethod
    def outcome_loss(output, stars):
        """Use only the observed arm of a truncated pair. Unknown scores are -1."""
        if stars.ndim != 2 or stars.shape[1] != 2 or output["preference"].shape != stars.shape:
            raise ValueError("Expected pairs of final scores")
        valid = stars >= 0
        ce = F.cross_entropy(
            output["stars"].flatten(0, 1), stars.flatten(), ignore_index=-1, reduction="sum"
        ) / valid.sum().clamp_min(1)
        sign = (stars[:, 0] - stars[:, 1]).sign()
        gap = output["preference"][:, 0] - output["preference"][:, 1]
        decisive = (stars[:, 0] > 0) != (stars[:, 1] > 0)
        weight = valid.all(1) * torch.where(decisive, 1.5, 1.0) * torch.where(sign == 0, 0.15, 1.0)
        rank = torch.where(sign == 0, 0.5 * gap.square(), F.softplus(-sign * gap))
        return ce + (weight * rank).sum() / weight.sum().clamp_min(1.0)

    def exchange_loss(self, output, targets, reached):
        """Regress each observed arm and compare the two orders at equal depth."""
        pred = output["exchange"]
        if (
            pred.ndim != 4
            or pred.shape[1] != 2
            or targets.shape != pred.shape
            or reached.shape != pred.shape[:-1]
            or reached.dtype != torch.bool
        ):
            raise ValueError("Expected a reachability mask for each arm and horizon")
        # Mask before arithmetic so missing targets may contain NaN.
        actual = targets.masked_fill(~reached.unsqueeze(-1), 0.0)
        error = F.smooth_l1_loss(pred / self.units, actual / self.units, reduction="none")
        regression = (error.mean(-1) * reached).sum() / reached.sum().clamp_min(1)

        swing = actual[..., 1] - actual[..., 0]
        if self.ranking == "per_side":
            goals = torch.stack((swing, -actual[..., 0], actual[..., 1]), dim=-1)
        else:
            goals = swing.unsqueeze(-1)
        if self.ranking == "shared":
            # Original coupled baseline, retained for controlled comparisons.
            logits = ((pred[..., 1] - pred[..., 0]) / self.units[0]).unsqueeze(-1)
        else:
            logits = output["comparison"]
        sign = (goals[:, 0] - goals[:, 1]).sign()
        decisive = reached.all(1).unsqueeze(-1) & (sign != 0)
        rank = F.softplus(-sign * (logits[:, 0] - logits[:, 1]))
        return regression + (rank * decisive).sum() / decisive.sum().clamp_min(1)
