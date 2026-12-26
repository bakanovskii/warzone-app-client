"""Diagnostic value models for the position just after a native deployment."""

import numpy as np
import torch
from torch import nn

if __package__:
    from . import raid_attack_spatial as spatial
else:
    import raid_attack_spatial as spatial

SCHEMA = "raid-landing-value-v1"
VARIANTS = ("totals", "map", "contact", "combined")
TOTALS = 9 + 4 * 5
CONTACT = 2 * 7 + 2


def encode(board):
    """Separate roster totals, legal opportunities and the spatial observation."""
    x = spatial.encode(board)
    if (
        x["g"][1] != 0
        or board.get("phase", "regular") != "regular"
        or board.get("side", "attack") != "attack"
    ):
        raise ValueError("Expected an opening attack decision")
    u = x["units"]
    live = x["live"]
    own = (u[:, 12] > 0) & live
    enemies = (u[:, 13] > 0) & live
    objective = (u[:, 14] > 0) & live
    if not own.any():
        raise ValueError("Empty raiding party")
    totals = list(x["g"])
    for mask in (own, enemies, objective, objective & enemies):
        totals.extend(np.log1p([mask.sum(), *u[mask][:, [4, 6, 7, 8]].sum(0)]))
    kind, actor, target = x["command"][:, :3].T
    active = kind >= 3
    if active.any() and (not own[actor[active] - 1].all() or own[target[active] - 1].any()):
        raise ValueError("Invalid attack participants")
    contact = []
    for mode in (3, 4):
        # A long list of legal charge landings does not add more shooters.
        pairs = np.unique(x["command"][kind == mode, 1:3], axis=0) - 1
        guns, objects = pairs.T
        ids = np.unique(objects)
        power = np.bincount(objects, weights=u[guns, 6], minlength=len(u))
        # Estimate only. Charge actors cannot all initiate a single volley.
        if mode == 4:
            power.fill(0)
            np.maximum.at(power, objects, u[guns, 6])
        contact.extend(
            np.log1p(
                [
                    len(np.unique(guns)),
                    len(ids),
                    enemies[ids].sum(),
                    objective[ids].sum(),
                    u[ids, 6].sum(),
                    power.max(initial=0),
                    power[ids].sum(),
                ]
            )
        )
    hq = x["xy"][live & (u[:, 15] > 0)]
    if len(hq) != 1:
        raise ValueError("Expected one live headquarters at deployment")
    distance = np.abs(x["xy"][own] - hq[0]).max(-1)
    contact.extend(np.log1p([distance.min(), distance.mean()]))
    x.update(aggregate=np.asarray(totals + contact, np.float32))
    for k in ("geometry", "command", "legal"):
        x[k] = x[k][:0].copy()
    return x


def batch(rows, device="cpu"):
    x = spatial.batch(rows, device)
    x["aggregate"] = torch.as_tensor(np.stack([r["aggregate"] for r in rows]), device=device)
    return x


class LandingValue(nn.Module):
    """Use a common readout and initialization for each feature ablation."""

    def __init__(self, variant):
        super().__init__()
        if variant not in VARIANTS:
            raise ValueError("Unknown value variant")
        self.variant = variant
        self.readout = nn.Sequential(
            nn.Linear(spatial.WIDTH + TOTALS + CONTACT, 64), nn.GELU(), nn.Linear(64, 4)
        )
        self.register_buffer("center", torch.zeros(TOTALS + CONTACT))
        self.register_buffer("scale", torch.ones(TOTALS + CONTACT))
        self.encoder = None
        if variant in ("combined", "map"):
            self.encoder = spatial.SpatialAttack()
            del self.encoder.policy, self.encoder.value, self.encoder.kind

    @torch.no_grad()
    def normalize_from(self, train):
        if (
            train.ndim != 2
            or train.shape[1] != TOTALS + CONTACT
            or not len(train)
            or not train.isfinite().all()
        ):
            raise ValueError("Invalid training aggregate")
        self.center.copy_(train.mean(0))
        self.scale.copy_(train.std(0, unbiased=False).clamp_min(0.05))

    def forward(self, x):
        features = ((x["aggregate"] - self.center) / self.scale).clamp(-5, 5)
        if self.variant == "totals":
            features = nn.functional.pad(features[:, :TOTALS], (0, CONTACT))
        elif self.variant == "map":
            features = torch.zeros_like(features)
        state = (
            features.new_zeros(len(features), spatial.WIDTH)
            if self.encoder is None
            else self.encoder.context(x)[0]
        )
        return self.readout(torch.cat([features, state], -1))


def load(path, device="cpu"):
    data = torch.load(path, map_location="cpu", weights_only=True)
    if data.get("schema") != SCHEMA:
        raise ValueError("Wrong deployment value schema")
    model = LandingValue(data["variant"])
    model.load_state_dict(data["model"])
    if not all(v.isfinite().all() for v in model.state_dict().values()) or (model.scale <= 0).any():
        raise ValueError("Invalid network or normalization parameters")
    return model.eval().to(device)


@torch.inference_mode()
def predict(model, boards):
    """Return one distribution of terminal stars per post-deployment board."""
    if model.training:
        raise ValueError("Use an evaluation model")
    if not boards:
        return []
    p = model(batch([encode(b) for b in boards], model.center.device)).softmax(-1)
    if not p.isfinite().all():
        raise ValueError("Non-finite deployment forecast")
    return p.cpu().tolist()
