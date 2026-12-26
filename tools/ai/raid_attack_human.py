"""Spatial behaviour cloning for paid human attacks in recorded PvP raids.

A shot and a charge can name the same target. Predict that target once,
regardless of how many initiators or charge destinations reach it. A move
instead selects a unit and a legal cell conditional on that unit.
"""

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

if __package__:
    from . import raid_attack_spatial as spatial
    from .raid_attack_search import mix_shots
else:
    import raid_attack_spatial as spatial
    from raid_attack_search import mix_shots

SCHEMA = "raid-spatial-human-v5"
EXTRA = 8


def menu_features(units, shooters, targets, chargers, victims, move_counts):
    """Object-level features shared by native menus and compact replay streams."""
    n = len(units)

    def count(indices):
        return np.bincount(indices, minlength=n + 1)[1:]

    distinct = np.unique(chargers * (n + 1) + victims)
    ammo = np.r_[0.0, units[:, 6]]
    power = np.bincount(targets, weights=ammo[shooters], minlength=n + 1)[1:]
    return np.column_stack(
        [
            np.log1p(count(targets)),
            np.log1p(count(distinct % (n + 1))),
            np.log1p(count(shooters)),
            np.log1p(count(distinct // (n + 1))),
            np.log1p(move_counts),
            power,
            np.minimum(power / 2, units[:, 4]),
            (power > 0) & (power / 2 >= units[:, 4]),
        ]
    ).astype(np.float32)


def observation(board, mover=0):
    """Compress the legal menu into object features and a conditional cell menu.

    Mover is a one-based native slot, or zero to omit the conditional menu.
    The mode and unit heads do not receive this selection.
    """
    x = spatial.encode(board)
    actions = x["command"]
    kind, actor, target = actions[:, :3].T
    n = len(x["units"])
    shot, charge, move = kind == 3, kind == 4, kind == 2

    extra = menu_features(
        x["units"],
        actor[shot],
        target[shot],
        actor[charge],
        target[charge],
        np.bincount(actor[move], minlength=n + 1)[1:],
    )
    cells = move & (actor == mover)
    if mover and not cells.any():
        raise ValueError("Selected mover has no legal destinations")
    return dict(
        grid=np.packbits(x["raster"], axis=0)[0],
        g=x["g"],
        units=x["units"],
        xy=x["xy"],
        live=x["live"],
        extra=extra,
        command=actions[cells].astype(np.int16),
        geometry=x["geometry"][cells],
    )


def example(row):
    """Resolve labels without including the replay result in any model input."""
    board = row["input"]
    target, chosen = row["target"], row["chosen"]
    if row["kind"] == "fire":
        if type(target) is not int or target < 1 or chosen is not None:
            raise ValueError("Bad human target label")
        x = observation(board)
        if target > len(x["units"]) or not x["extra"][target - 1, :2].any():
            raise ValueError("Target missing from native menu")
        return x, (0, target - 1, 0)
    a = board["actions"]
    if (
        row["kind"] != "move"
        or type(target) is not int
        or target != 0
        or type(chosen) is not int
        or not 0 <= chosen < len(a)
        or a[chosen][0] != 2
    ):
        raise ValueError("Bad human move label")
    mover = a[chosen][1]
    x = observation(board, mover)
    match = np.flatnonzero((x["command"] == a[chosen]).all(1))
    if len(match) != 1:
        raise ValueError("Missing or repeated destination")
    return x, (1, mover - 1, int(match[0]))


def batch(items, device):
    if not items:
        raise ValueError("Empty human batch")
    h = max(x["grid"].shape[0] for x in items)
    w = max(x["grid"].shape[1] for x in items)
    n = max(len(x["units"]) for x in items)
    m = max(1, max(len(x["command"]) for x in items))
    sizes = dict(
        grid=(h, w),
        g=(9,),
        units=(n, 17),
        xy=(n, 2),
        live=(n,),
        extra=(n, EXTRA),
        command=(m, 5),
        geometry=(m, 6),
    )
    out = {}
    for key, shape in sizes.items():
        block = np.zeros((len(items), *shape), items[0][key].dtype)
        for i, x in enumerate(items):
            v = x[key]
            block[(i, *(slice(0, d) for d in v.shape))] = v
        out[key] = torch.as_tensor(block, device=device)
    bits = 1 << torch.arange(7, 7 - spatial.CHANNELS, -1, device=device, dtype=torch.uint8)
    out["raster"] = (out.pop("grid")[:, None] & bits[None, :, None, None]) != 0
    out["command"] = out["command"].long()
    return out


class HumanAttack(spatial.SpatialAttack):
    def __init__(self):
        super().__init__()
        del self.value, self.policy, self.kind
        width = spatial.WIDTH
        self.choose = nn.Sequential(
            nn.Linear(2 * width + 17 + EXTRA, 64), nn.GELU(), nn.Linear(64, 2)
        )
        self.mode = nn.Sequential(nn.Linear(width + 4, 32), nn.GELU(), nn.Linear(32, 2))
        self.cell = nn.Sequential(
            nn.Linear(2 * width + 16 + 6, 48), nn.GELU(), nn.Linear(48, 1, bias=False)
        )

    def initialize(self, parent):
        """Copy the encoder. All copied parameters continue to learn."""
        if parent.volley is None:
            raise ValueError("Expected the spatial volley parent")
        weights = {
            k: v
            for k, v in parent.state_dict().items()
            if not k.startswith(("value.", "policy.", "kind.", "volley."))
        }
        missing, extra = self.load_state_dict(weights, strict=False)
        if extra or any(not k.startswith(("choose.", "mode.", "cell.")) for k in missing):
            raise ValueError("Incompatible spatial encoder")

    def forward(self, x):
        state, units, patch = self.context(x)
        hints = x["extra"]
        valid = torch.stack([hints[..., :2].sum(-1) > 0, hints[..., 4] > 0], 1)
        features = torch.cat(
            [state[:, None].expand_as(units[:, 1:]), units[:, 1:], x["units"], hints], -1
        )
        scores = self.choose(features).transpose(1, 2).masked_fill(~valid, -1e9)
        available = valid.any(-1)
        high = scores.amax(-1).masked_fill(~available, 0)
        mode = self.mode(torch.cat([state, high, valid.sum(-1).float().log1p()], -1))
        mode = mode.masked_fill(~available, -1e9)
        # Only the conditional cell head sees which unit the player chose.
        orders = x["command"]
        selected = spatial.gather(units, orders[..., 1])
        edge = torch.cat([state[:, None].expand_as(selected), selected, patch, x["geometry"]], -1)
        cell = self.cell(edge).squeeze(-1).masked_fill(orders[..., 0] != 2, -1e9)
        return dict(mode=mode, scores=scores, cell=cell, valid=valid)


def per_example(output, labels):
    mode, obj, cell = labels.unbind(-1)
    rows = torch.arange(len(labels), device=mode.device)
    scores = output["scores"][rows, mode]
    # The cell conditional is undefined for fire. A dummy slot makes the
    # unused cross-entropy finite without changing the firing loss.
    return (
        F.cross_entropy(output["mode"], mode, reduction="none")
        + F.cross_entropy(scores, obj, reduction="none")
        + F.cross_entropy(output["cell"], cell, reduction="none") * mode
    )


def load(path, device="cpu"):
    data = torch.load(path, map_location="cpu", weights_only=True)
    if data["schema"] != SCHEMA:
        raise ValueError("Wrong human policy schema")
    model = HumanAttack()
    model.load_state_dict(data["model"])
    return model.eval().to(device)


@torch.inference_mode()
def propose(model, requests, fraction=0.5):
    """Reweight existing stationary shots, leaving all other decisions to search."""
    boards = [r["chain_input"] for r in requests]
    x = batch([observation(b) for b in boards], next(model.parameters()).device)
    scores = model(x)["scores"][:, 0]
    direct = x["extra"][..., 0] > 0
    probs = scores.masked_fill(~direct, -1e9).softmax(-1).cpu().numpy()
    replies = []
    for r, b, p in zip(requests, boards, probs, strict=True):
        actions = b["actions"]
        # Deposit each target's probability once. mix_shots uses only its sum.
        indices = {e[2]: i for i, e in enumerate(actions) if e[0] == 3}
        if len(indices) < 2:
            replies.append(dict(priors=list(r["prior"])))
            continue
        q = np.zeros(len(actions))
        for t, i in indices.items():
            q[i] = p[t - 1]
        replies.append(dict(priors=mix_shots(actions, r["prior"], q, fraction)))
    return replies
