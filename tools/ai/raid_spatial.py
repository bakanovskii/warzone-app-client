"""Small defence BoardTeachers with interchangeable spatial encoders.

All three receive the same 10x10 grid of terrain and living units, individual
unit records and the legal action list supplied by the simulator. The worker
implements the native BoardTeacher protocol. Its policy is defence-only.
"""

import argparse
import json
import os
import sys
from pathlib import Path

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

if __package__:
    from .raid_spatial_replay import COMMANDS
else:
    from raid_spatial_replay import COMMANDS

SIDE = 10
TILES = SIDE**2
WIDTH = 32
ARCH = ("cnn", "gnn", "transformer")
HEADS = ("policy", "value", "stars", "hq", "survival", "damage", "opponent")
XY = np.stack(np.indices((SIDE, SIDE))[::-1], -1).reshape(-1, 2)


def cells(xy, wh):
    return np.clip(xy * SIDE // wh, 0, SIDE - 1).astype(np.int32) @ [1, SIDE]


def encode(board):
    """The *only* model inputs, independent of visits and all target fields."""
    height, width = board["shape"]
    wh = np.array([width, height])
    terrain = np.frombuffer(board["terrain"].encode("ascii"), np.uint8) - 48
    u = np.array(board["units"], dtype=np.float32).reshape(-1, 17)
    g = np.array(board["globals"], dtype=np.float32)
    a = np.array(board["actions"], dtype=np.int64).reshape(-1, 5)
    if (
        not 0 < height <= 512
        or not 0 < width <= 512
        or terrain.size != height * width
        or (terrain > 2).any()
        or g.shape != (9,)
        or not np.isfinite(u).all()
        or not np.isfinite(g).all()
        or (a[:, :3] < 0).any()
        or (a[:, 0] > 4).any()
        or (a[:, 1:3] > len(u)).any()
    ):
        raise ValueError("Invalid native board")
    valid = (u[:, 16] > 0) & (u[:, 4] > 0) & (u[:, :2] >= 0).all(1) & (u[:, :2] < wh).all(1)
    if not np.r_[True, valid][a[:, 1:3]].all():
        raise ValueError("Action references a masked unit")
    if ((a[:, 0] >= 2) != (a[:, 1] > 0)).any() or ((a[:, 0] >= 3) != (a[:, 2] > 0)).any():
        raise ValueError("Action actor/target indices do not match its kind")
    tile = cells(u[:, :2], wh)
    u[~valid] = 0
    u[:, :2] /= wh
    # Mean features and occupancy per tile retain distinctions between crowds
    # and empty terrain. Coordinates are relative to the playable rectangle.
    grid = np.zeros((TILES, 23), np.float32)
    grid[:, :2] = (XY + 0.5) / SIDE
    where = (
        np.arange(height)[:, None] * SIDE // height * SIDE + np.arange(width) * SIDE // width
    ).ravel()
    for i in range(3):
        grid[:, 2 + i] = np.bincount(where[terrain == i], minlength=TILES)
    grid[:, 2:5] /= np.maximum(1, grid[:, 2:5].sum(1, keepdims=True))
    np.add.at(grid[:, 6:], tile, u)
    grid[:, 5] = np.log1p(grid[:, -1])
    grid[:, 6:] /= np.maximum(1, grid[:, -1:])
    # Zero index reserves a sentinel for hold/finish and absent targets.
    act = np.column_stack([a[:, :3], np.where(a[:, 0] >= 2, 1 + cells(a[:, 3:], wh), 0)])
    return dict(
        grid=grid,
        g=g,
        u=u,
        tile=tile,
        act=act,
        legal=np.ones(len(a), bool),
        dest=(np.maximum(a[:, 3:], 0) / wh).astype(np.float32),
    )


def example(frame):
    board = frame["board"]
    x = encode(board["input"])
    y = frame["labels"]
    p = np.asarray(board["visits"], np.float32)
    u = x["u"]
    if (
        p.shape != x["legal"].shape
        or not np.isfinite(p).all()
        or (p < 0).any()
        or p.sum() <= 0
        or x["g"][0] != 0
        or y["win"] not in (0, 1)
        or y["stars"] not in range(4)
        or y["opponent"] not in range(-1, len(COMMANDS))
        or y["hq"] not in (0, 1, None)
        or len(y["hp"]) != len(u)
    ):
        raise ValueError("Invalid defence targets")
    terminal = np.array(y["hp"], np.float32) / 32
    # Only current, living combatants are eligible. Decor and missing terminal
    # observations are never silently counted as destroyed units.
    mask = (u[:, 16] > 0) & (u[:, 12:14].sum(1) > 0) & np.isfinite(terminal)
    damage = np.clip((u[:, 4] - terminal) / np.maximum(u[:, 5], 1 / 32), 0, 1)
    return dict(
        **x,
        p=p / p.sum(),
        targets=np.array(
            [y["win"], y["stars"], -1 if y["hq"] is None else y["hq"], y["opponent"]], np.float32
        ),
        unit_mask=mask,
        survival=(terminal > 0).astype(np.float32),
        damage=np.where(mask, damage, 0).astype(np.float32),
    )


def batch(rows, device="cpu"):
    size = len(rows)
    counts = {
        "u": max(1, max(len(x["u"]) for x in rows)),
        "act": max(1, max(len(x["act"]) for x in rows)),
    }
    out = {}
    for key, v in rows[0].items():
        if key in {"grid", "g", "targets"}:
            a = np.stack([r[key] for r in rows])
        else:
            width = counts["act" if key in {"act", "legal", "p", "dest"} else "u"]
            a = np.zeros((size, width, *v.shape[1:]), dtype=v.dtype)
            for i, r in enumerate(rows):
                a[i, : len(r[key])] = r[key]
        out[key] = torch.from_numpy(a).to(device)
    return out


class ResidualCNN(nn.Module):
    def __init__(self):
        super().__init__()
        self.layers = nn.Sequential(
            nn.Conv2d(WIDTH, 16, 3, padding=1), nn.GELU(), nn.Conv2d(16, WIDTH, 3, padding=1)
        )

    def forward(self, x):
        residual = self.layers(x.transpose(1, 2).reshape(-1, WIDTH, SIDE, SIDE))
        return x + residual.flatten(2).transpose(1, 2)


class GridGraph(nn.Module):
    """Two rounds of typed mean aggregation on the grid's 8-neighbour graph."""

    def __init__(self):
        super().__init__()
        dist = ((XY[:, None] - XY[None, :]) ** 2).sum(-1)
        for radius, name in ((1, "edge"), (2, "corner")):
            adj = torch.tensor(dist == radius, dtype=torch.float32)
            self.register_buffer(name, adj / adj.sum(-1, keepdim=True))
        self.steps = nn.ModuleList(
            nn.Sequential(
                nn.LayerNorm(3 * WIDTH),
                nn.Linear(3 * WIDTH, WIDTH),
                nn.GELU(),
                nn.Linear(WIDTH, WIDTH),
            )
            for _ in range(2)
        )

    def forward(self, x):
        for step in self.steps:
            x = x + step(torch.cat([x, self.edge @ x, self.corner @ x], -1))
        return x


def gather(matrix, index):
    return matrix.gather(1, index.unsqueeze(-1).expand(-1, -1, matrix.shape[-1]))


class Spatial(nn.Module):
    def __init__(self, arch):
        super().__init__()
        self.project = nn.Linear(23, WIDTH)
        self.encoder = {
            "cnn": ResidualCNN,
            "gnn": GridGraph,
            "transformer": lambda: nn.TransformerEncoderLayer(
                WIDTH, 4, 2 * WIDTH, dropout=0, batch_first=True, norm_first=True, activation="gelu"
            ),
        }[arch]()
        self.norm = nn.LayerNorm(WIDTH)
        self.context = nn.Sequential(nn.Linear(WIDTH + 9, WIDTH), nn.GELU())
        self.unit = nn.Sequential(nn.Linear(17 + 2 * WIDTH, WIDTH), nn.GELU())
        self.outcome = nn.Linear(WIDTH, 6 + len(COMMANDS))
        self.attrition = nn.Linear(WIDTH, 2)
        self.kind = nn.Embedding(5, 8)
        self.score = nn.Sequential(nn.Linear(3 * WIDTH + 10, 32), nn.GELU(), nn.Linear(32, 1))

    def forward(self, x):
        grid = self.norm(self.encoder(self.project(x["grid"])))
        z = self.context(torch.cat([grid.mean(1), x["g"]], -1))
        u = x["u"]
        units = self.unit(
            torch.cat([u, gather(grid, x["tile"]), z[:, None].expand(-1, u.size(1), -1)], -1)
        )
        units = units * u[:, :, 16:]
        survival, damage = self.attrition(units).unbind(-1)
        units = F.pad(units, (0, 0, 1, 0))
        kind, actor, target, cell = x["act"].unbind(-1)
        logits = self.score(
            torch.cat(
                [
                    self.kind(kind),
                    gather(units, actor),
                    gather(units, target),
                    gather(F.pad(grid, (0, 0, 1, 0)), cell),
                    x["dest"],
                ],
                -1,
            )
        ).squeeze(-1)
        y = self.outcome(z)
        return dict(
            policy=logits.masked_fill(~x["legal"], torch.finfo(logits.dtype).min),
            value=y[:, 0],
            stars=y[:, 1:5],
            hq=y[:, 5],
            survival=survival,
            damage=damage.sigmoid(),
            opponent=y[:, 6:],
        )


def mean_masked(values, mask):
    return (values * mask).sum(-1) / mask.sum(-1).clamp_min(1)


def losses(out, x):
    """Per-frame losses. Apply missing-target masks before the batch reduction."""
    win, stars, hq, opp = x["targets"].unbind(-1)
    return dict(
        policy=-(x["p"] * out["policy"].log_softmax(-1)).sum(-1),
        value=F.binary_cross_entropy_with_logits(out["value"], win, reduction="none"),
        stars=F.cross_entropy(out["stars"], stars.long(), reduction="none"),
        hq=F.binary_cross_entropy_with_logits(out["hq"], hq.clamp_min(0), reduction="none")
        * (hq >= 0),
        survival=mean_masked(
            F.binary_cross_entropy_with_logits(out["survival"], x["survival"], reduction="none"),
            x["unit_mask"],
        ),
        damage=mean_masked(
            F.smooth_l1_loss(out["damage"], x["damage"], beta=0.1, reduction="none"), x["unit_mask"]
        ),
        opponent=F.cross_entropy(out["opponent"], opp.long(), ignore_index=-1, reduction="none"),
    )


def validity(x):
    return dict(
        hq=x["targets"][:, 2] >= 0,
        opponent=x["targets"][:, 3] >= 0,
        survival=x["unit_mask"].any(-1),
        damage=x["unit_mask"].any(-1),
    )


def objective(parts, x, heads):
    masks = validity(x)
    return sum(
        (1 if k in ("policy", "value") else 0.25)
        * (mean_masked(parts[k], masks[k]) if k in masks else parts[k].mean())
        for k in HEADS[:heads]
    )


@torch.inference_mode()
def recommend(model, boards, device="cpu", details=False):
    """Use only the simulator's legal menu, preserving its original order."""
    if not boards:
        return []
    x = batch([encode(b) for b in boards], device)
    y = model(x)
    probs = y["policy"].softmax(-1).masked_fill(~x["legal"], 0)
    rows = []
    for i, b in enumerate(boards):
        priors = probs[i, : len(b["actions"])].tolist()
        # The model has no attacker demonstration labels. Leave the residual
        # policy neutral at attack nodes if a native search visits one.
        if b["globals"][0] and priors:
            priors = [1 / len(priors)] * len(priors)
        r = dict(priors=priors, stars=y["stars"][i].softmax(-1).tolist())
        if details:
            live = (x["u"][i, :, 16] > 0) & (x["u"][i, :, 12:14].sum(-1) > 0)
            unit_values = torch.stack([y["survival"][i].sigmoid(), y["damage"][i]], -1)
            # Use native one-based action indices. Exclude padding and scenery.
            ids = live.nonzero().flatten().add(1).tolist()
            best = None if not priors or b["globals"][0] else int(np.argmax(priors))
            r.update(
                defence_win=y["value"][i].sigmoid().item(),
                hq_survival=y["hq"][i].sigmoid().item(),
                opponent=dict(zip(COMMANDS, y["opponent"][i].softmax(-1).tolist(), strict=True)),
                best=best,
                action=None if best is None else b["actions"][best],
                units=[
                    dict(index=unit_id, survival=survival, damage=damage)
                    for unit_id, (survival, damage) in zip(
                        ids, unit_values[live].tolist(), strict=True
                    )
                ],
            )
        rows.append(r)
    return rows


def load(path, device="cpu"):
    state = torch.load(path, map_location="cpu", weights_only=True)
    if state["heads"] != 7 or state["schema"] != 1:
        raise ValueError("Worker requires a full seven-head spatial checkpoint")
    model = Spatial(state["arch"])
    model.load_state_dict(state["model"])
    return model.eval().to(device)


def configure(device):
    torch.set_num_threads(1)
    if device == "cuda":
        torch.cuda.set_per_process_memory_fraction(
            min(1.0, 1200 * 1024**2 / torch.cuda.get_device_properties(0).total_memory)
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("worker", "distill"))
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument(
        "--device", choices=("cpu", "cuda"), default=os.getenv("WARZONE_TEACHER_DEVICE", "cpu")
    )
    a = parser.parse_args()
    configure(a.device)
    model = load(a.checkpoint, a.device)
    if a.mode == "worker":
        print("ready", flush=True)
    for line in sys.stdin:
        request = json.loads(line)
        rows = request if isinstance(request, list) else [request]
        result = recommend(model, rows, a.device, details=a.mode == "distill")
        print(
            json.dumps(result if isinstance(request, list) else result[0], allow_nan=False),
            flush=True,
        )


if __name__ == "__main__":
    main()
