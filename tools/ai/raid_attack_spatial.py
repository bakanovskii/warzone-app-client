"""Experimental attacker for the native BoardTeacher protocol.

Encode each board once. All action scores share the terrain CNN and the
attention layers over live entities. The value head cannot see the menu.
The native engine remains responsible for generating legal commands.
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
    from . import raid_attack_motion as motion
    from . import raid_attack_volley as volley
else:
    import raid_attack_motion as motion
    import raid_attack_volley as volley

SCHEMA = "raid-spatial-attack-v1"
WIDTH = 48
HEADS = 4
CHANNELS = 7


def encode(board, *, tactical=False):
    """Only public decision-time features from board_teacher_input in Rust."""
    h, w = board["shape"]
    if not (type(h) is int and type(w) is int and 0 < h <= 512 and 0 < w <= 512):
        raise ValueError("Bad board size")
    terrain = np.frombuffer(board["terrain"].encode("ascii"), np.uint8) - 48
    g = np.asarray(board["globals"], np.float32)
    u = np.array(board["units"], np.float32, copy=True)
    if u.shape == (0,):
        u = np.zeros((0, 17), np.float32)
    if (
        terrain.size != h * w
        or (terrain > 2).any()
        or g.shape != (9,)
        or g[0] != 1
        or u.ndim != 2
        or u.shape[1] != 17
        or not np.isfinite(u).all()
        or not np.isfinite(g).all()
    ):
        raise ValueError("Expected a finite native attack board")
    a = np.asarray(board["actions"])
    if a.shape == (0,):
        a = np.zeros((0, 5), np.int64)
    if a.ndim != 2 or a.shape[1] != 5 or a.dtype.kind != "i":
        raise ValueError("Expected native integer commands")
    kind, actor, target, x, y = a.T
    if (
        (kind < 0).any()
        or (kind > 4).any()
        or (a[:, 1:3] < 0).any()
        or (a[:, 1:3] > len(u)).any()
        or ((kind >= 2) != (actor > 0)).any()
        or ((kind >= 3) != (target > 0)).any()
        or ((kind < 2) & ((x != -1) | (y != -1))).any()
        or ((kind >= 2) & ((x < 0) | (x >= w) | (y < 0) | (y >= h))).any()
    ):
        raise ValueError("Invalid native command or destination")
    wh = np.array([w, h], np.float32)
    # Retain native row numbers. Zero is reserved for absent actors and targets.
    live = (u[:, 16] > 0) & (u[:, 4] > 0)
    if not np.r_[True, live][a[:, 1:3]].all():
        raise ValueError("Command references a dead or pending entity")
    xy = u[:, :2].copy()
    if (xy[live] != np.floor(xy[live])).any():
        raise ValueError("Expected integer cell coordinates")
    u[~live] = 0
    xy[~live] = 0
    u[:, :2] /= wh
    raster = np.zeros((CHANNELS, h, w), np.uint8)
    raster[:3] = terrain.reshape(h, w)[None] == np.arange(3)[:, None, None]
    # Terrain covers the whole native footprint. These four planes mark the
    # centre of each raider, defender, objective and headquarters separately.
    visible = live & (xy >= 0).all(1) & (xy < wh).all(1)
    col, row = xy[visible].astype(np.int64).T
    for channel in range(4):
        np.maximum.at(raster[3 + channel], (row, col), u[visible, 12 + channel] > 0)
    dest = a[:, 3:].clip(min=0)
    loc = np.vstack([np.zeros((1, 2), np.float32), xy])
    delta = (dest - loc[actor]) / 24
    gap = (loc[target] - dest) / 24
    # Preserve the distinction between adjacent cells after CNN downsampling.
    geometry = np.column_stack(
        [dest / wh, delta * (actor > 0)[:, None], gap * (target > 0)[:, None]]
    ).astype(np.float32)
    encoded = dict(
        raster=raster,
        g=g,
        units=u,
        xy=xy,
        live=live,
        command=a.astype(np.int64),
        geometry=geometry,
        legal=np.ones(len(a), bool),
    )

    if tactical:
        encoded["tactical"] = motion.features(encoded)
    return encoded


def batch(rows, device="cpu"):
    if not rows:
        raise ValueError("Empty batch")
    n = len(rows)
    h = max(r["raster"].shape[-2] for r in rows)
    w = max(r["raster"].shape[-1] for r in rows)
    u = max(len(r["units"]) for r in rows)
    m = max(len(r["command"]) for r in rows)
    sizes = dict(
        raster=(CHANNELS, h, w),
        g=(9,),
        units=(u, 17),
        xy=(u, 2),
        live=(u,),
        command=(m, 5),
        geometry=(m, 6),
        legal=(m,),
    )
    if any("tactical" in row for row in rows):
        if not all("tactical" in row for row in rows):
            raise ValueError("Mixed attack encoders")
        sizes["tactical"] = (m, motion.FEATURES)
    out = {}
    for key, size in sizes.items():
        block = np.zeros((n, *size), dtype=rows[0][key].dtype)
        for i, r in enumerate(rows):
            val = r[key]
            block[(i, *(slice(0, s) for s in val.shape))] = val
        out[key] = torch.as_tensor(block, device=device)
    return out


def gather(matrix, index):
    return matrix.gather(1, index.unsqueeze(-1).expand(-1, -1, matrix.shape[-1]))


class AttentionBlock(nn.Module):
    """Pre-normalized Transformer block with a shared board-specific distance bias."""

    def __init__(self):
        super().__init__()
        self.norm = nn.LayerNorm(WIDTH)
        self.qkv = nn.Linear(WIDTH, 3 * WIDTH)
        self.merge = nn.Linear(WIDTH, WIDTH)
        self.ff = nn.Sequential(
            nn.LayerNorm(WIDTH), nn.Linear(WIDTH, 2 * WIDTH), nn.GELU(), nn.Linear(2 * WIDTH, WIDTH)
        )

    def forward(self, tokens, bias):
        b, n, _ = tokens.shape
        q, k, v = (
            self.qkv(self.norm(tokens))
            .view(b, n, 3, HEADS, WIDTH // HEADS)
            .permute(2, 0, 3, 1, 4)
            .unbind()
        )
        attn = F.scaled_dot_product_attention(q, k, v, attn_mask=bias)
        tokens = tokens + self.merge(attn.transpose(1, 2).reshape(b, n, WIDTH))
        return tokens + self.ff(tokens)


class SpatialAttack(nn.Module):
    def __init__(self, *, hierarchical=False, volley_targets=False):
        super().__init__()
        self.first = nn.Conv2d(CHANNELS, 12, 3, stride=2, padding=1)
        self.second = nn.Conv2d(12, 16, 3, stride=2, padding=1)
        self.world = nn.Linear(9 + 16, WIDTH)
        self.entity = nn.Linear(17 + 16, WIDTH)
        self.blocks = nn.ModuleList([AttentionBlock() for _ in range(2)])
        self.register_buffer(
            "scales", torch.tensor([0.0, 1 / 16, 1 / 6, 1 / 2]).view(1, HEADS, 1, 1)
        )
        self.norm = nn.LayerNorm(WIDTH)
        self.value = nn.Sequential(nn.Linear(WIDTH, 48), nn.GELU(), nn.Linear(48, 4))
        self.kind = nn.Embedding(5, 8)
        joint = 3 * WIDTH + 16 + 8 + 6
        if volley_targets and not hierarchical:
            raise ValueError("The volley head requires a hierarchical policy")
        self.hierarchical = hierarchical
        self.policy = (
            motion.MotionHead(WIDTH, joint)
            if hierarchical
            else nn.Sequential(nn.Linear(joint, 64), nn.GELU(), nn.Linear(64, 1, bias=False))
        )

        self.volley = volley.VolleyHead(WIDTH) if volley_targets else None

    def context(self, x):
        grid = x["raster"].float()
        mask = grid[:, :3].sum(1, keepdim=True)
        z = F.gelu(self.first(grid)) * mask[:, :, ::2, ::2]
        valid = mask[:, :, ::4, ::4]
        z = F.gelu(self.second(z)) * valid
        pooled = z.sum((2, 3)) / valid.sum((2, 3)).clamp_min(1)
        _, _, h, w = z.shape
        cells = z.flatten(2).transpose(1, 2)

        def local(coords):
            cx, cy = coords.long().clamp_min(0).div(4, rounding_mode="floor").unbind(-1)
            idx = cy.clamp_max(h - 1) * w + cx.clamp_max(w - 1)
            return gather(cells, idx)

        xy = x["xy"]
        # Padded or outside centres have no local patch. Live entities outside
        # the visible rectangle still contribute their own data to attention.
        inside = (x["units"][..., :2] >= 0).all(-1) & (x["units"][..., :2] < 1).all(-1)
        unit_patch = local(xy) * inside[..., None]
        entities = self.entity(torch.cat([x["units"], unit_patch], -1))
        summary = self.world(torch.cat([x["g"], pooled], -1))
        z = torch.cat([summary[:, None], entities], 1)
        # One global attention head and three local heads at different scales.
        dx, dy = xy.unbind(-1)
        dist = torch.maximum(
            (dx[:, :, None] - dx[:, None]).abs(), (dy[:, :, None] - dy[:, None]).abs()
        )
        bias = -F.pad(dist, (1, 0, 1, 0))[:, None] * self.scales
        allowed = F.pad(x["live"], (1, 0), value=True)
        bias = bias.masked_fill(~allowed[:, None, None, :], float("-inf"))
        for block in self.blocks:
            z = block(z, bias)
        z = self.norm(z)
        slots = F.pad(z[:, 1:], (0, 0, 1, 0))
        action = x["command"]
        patch = local(action[..., 3:]) * (action[..., 0:1] >= 2)
        return z[:, 0], slots, patch

    def score_board(self, x):
        state, units, patch = self.context(x)
        kind, actor, target = x["command"][..., :3].unbind(-1)
        joint = torch.cat(
            [
                state[:, None].expand(-1, kind.size(1), -1),
                gather(units, actor),
                gather(units, target),
                patch,
                self.kind(kind),
                x["geometry"],
            ],
            -1,
        )
        if self.hierarchical:
            return dict(**self.policy(state, joint, x), stars=self.value(state)), state, units
        logits = self.policy(joint).squeeze(-1)
        return (
            dict(
                policy=logits.masked_fill(~x["legal"], torch.finfo(logits.dtype).min),
                stars=self.value(state),
            ),
            state,
            units,
        )

    def forward(self, x):
        out, state, units = self.score_board(x)
        if self.volley is not None:
            out["policy"] = self.volley(x, state, units, out["policy"])
        return out


def load(path, device="cpu"):
    data = torch.load(path, map_location="cpu", weights_only=True)
    if data.get("schema") not in (SCHEMA, motion.SCHEMA, volley.SCHEMA):
        raise ValueError("Wrong spatial attack schema")
    model = SpatialAttack(
        hierarchical=data["schema"] != SCHEMA, volley_targets=data["schema"] == volley.SCHEMA
    )
    model.load_state_dict(data["model"])
    return model.eval().to(device)


@torch.inference_mode()
def recommend(model, boards, device="cpu"):
    if not boards:
        return []
    x = batch([encode(b, tactical=model.hierarchical) for b in boards], device)
    y = model(x)
    priors = y["policy"].softmax(-1).masked_fill(~x["legal"], 0).cpu()
    stars = y["stars"].softmax(-1).cpu()
    if not torch.isfinite(priors).all() or not torch.isfinite(stars).all():
        raise ValueError("Non-finite model output")
    return [
        dict(priors=priors[i, : len(b["actions"])].tolist(), stars=stars[i].tolist())
        for i, b in enumerate(boards)
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("worker", "predict"))
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument(
        "--device", choices=("cpu", "cuda"), default=os.getenv("WARZONE_TEACHER_DEVICE", "cpu")
    )
    a = parser.parse_args()
    torch.set_num_threads(1)
    if a.device == "cuda":
        torch.cuda.set_per_process_memory_fraction(0.25)
    model = load(a.checkpoint, a.device)
    if a.mode == "worker":
        print("ready", flush=True)
    for line in sys.stdin:
        request = json.loads(line)
        single = isinstance(request, dict)
        answers = recommend(model, [request] if single else request, a.device)
        print(json.dumps(answers[0] if single else answers, allow_nan=False), flush=True)


if __name__ == "__main__":
    main()
