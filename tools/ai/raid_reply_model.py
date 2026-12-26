"""Predict a visible garrison order from a ragged native defence menu.

There is one row of units per settled defence decision. Slot zero is padding.
The offsets into the flat menu come from the rules. Caller-visible past picks
are the only additional information available to the recurrent model.
"""

import torch
from torch import nn


class ReplyModel(nn.Module):
    def __init__(self, *, history, spatial, tactical=32, width=96):
        super().__init__()
        self.history = history
        self.spatial = spatial
        self.register_buffer("kinds", torch.eye(5))
        self.register_buffer("tiles", torch.eye(3))
        self.unit = nn.Sequential(nn.Linear(21, 24), nn.SiLU(), nn.Linear(24, 16))
        self.position = nn.Sequential(nn.Linear(9 + 3 * 16, 48), nn.SiLU(), nn.Linear(48, 24))
        if spatial:
            self.map = nn.Sequential(
                nn.Conv2d(12, 16, 3, stride=2, padding=1),
                nn.SiLU(),
                nn.Conv2d(16, 16, 3, padding=1),
                nn.SiLU(),
                nn.Conv2d(16, 12, 3, padding=2, dilation=2),
            )
        # Two 2D coordinates, offset to aim point and distance to centre.
        self.action = nn.Sequential(
            nn.Linear(tactical + 5 + 6 + 32 + 24 + (36 if spatial else 0), width),
            nn.SiLU(),
            nn.Linear(width, 64),
            nn.SiLU(),
        )
        self.memory = nn.GRU(64, 32, batch_first=True)
        self.score = nn.Sequential(nn.Linear(64 + 32 + 6, 48), nn.SiLU(), nn.Linear(48, 1))

    def _map_context(self, batch, turn, source, target, dest):
        tiles = batch["terrain"]
        n, h, w = tiles.shape
        u = batch["units"]
        live = u[..., 16]
        features = u[..., [12, 13, 14, 15, 4, 6, 7, 8, 17]] * live.unsqueeze(-1)
        x, y = u[..., :2].long().unbind(-1)
        valid = (x >= 0) & (y >= 0) & (x < w) & (y < h)
        cell = (y * w + x).clamp(0, h * w - 1)
        overlay = features.new_zeros(n, h * w, features.size(-1))
        overlay.scatter_add_(1, cell[..., None].expand_as(features), features * valid[..., None])
        grid = torch.cat((self.tiles[tiles.long()], overlay.view(n, h, w, -1)), dim=-1)
        field = self.map(grid.permute(0, 3, 1, 2)).permute(0, 2, 3, 1)

        def sample(xy, keep):
            x, y = xy.long().unbind(-1)
            pixel = field[turn, y.clamp(0, h - 1) // 2, x.clamp(0, w - 1) // 2]
            return pixel * keep.unsqueeze(-1)

        return (
            sample(u[turn, source, :2], source != 0),
            sample(u[turn, target, :2], target != 0),
            sample(dest, source != 0),
        )

    def _history(self, batch, rep):
        # Rows are contiguous within each battle. The GRU resets at every
        # battle boundary. Feed order t only when predicting order t+1.
        t = batch["turn"]
        if not self.history:
            return rep.new_zeros((len(t), 32)), rep.new_zeros((len(t), 6))
        seq = batch["seq"]
        valid = seq >= 0
        index = seq.clamp_min(0)
        chosen = batch["choice"]
        events = rep[chosen][index] * valid[..., None]
        padded = torch.cat((torch.zeros_like(events[:, :1]), events[:, :-1]), dim=1)
        memories, _ = self.memory(padded)
        game, step = batch["game"], batch["step"]
        context = memories[game, step] * (step > 0)[:, None]
        commands = batch["cmd"]
        labels = commands[chosen]
        repeat = []
        for lag in (1, 2, 4):
            previous = labels[(t - lag).clamp_min(0), 1:3]
            slots = commands[:, 1:3]
            repeat.append((slots == previous) & (slots > 0) & (step[t, None] >= lag))
        return context[t], torch.cat(repeat, dim=-1).to(rep.dtype)

    def forward(self, batch):
        u = batch["units"]
        unit = self.unit(torch.cat(((u[..., :2] - 36) / 36, u[..., 2:]), dim=-1))
        live = u[..., 16:17]
        unit = unit * live
        groups = u[..., 12:15] * live
        pooled = torch.bmm(groups.transpose(1, 2), unit)
        pooled = pooled / groups.sum(1).clamp_min(1).sqrt().unsqueeze(-1)
        board = self.position(torch.cat((batch["g"], pooled.flatten(1)), dim=-1))
        menu = batch["cmd"]
        turn = batch["turn"]
        kind, src, dst = menu[:, :3].unbind(-1)
        point = menu[:, 3:5].to(u.dtype)
        origin = u[turn, src, :2]
        geometry = torch.cat(((point - 36) / 36, (point - origin) / 8, (origin - 36) / 36), -1)
        parts = [
            self.kinds[kind],
            batch["tact"],
            geometry * (src != 0)[:, None],
            unit[turn, src],
            unit[turn, dst],
            board[turn],
        ]
        if self.spatial:
            parts.extend(self._map_context(batch, turn, src, dst, point))
        rep = self.action(torch.cat(parts, dim=-1))
        context, same = self._history(batch, rep)
        return self.score(torch.cat((rep, context, same), dim=-1)).squeeze(-1)


def negative_log_likelihood(logits, turn, choice):
    """Stable cross-entropy over each entire legal menu without padding."""
    maximum = logits.new_full((len(choice),), -torch.inf)
    maximum.scatter_reduce_(0, turn, logits.detach(), reduce="amax")
    centered = logits - maximum[turn]
    mass = torch.zeros_like(maximum).scatter_add_(0, turn, centered.exp())
    return mass.log() - centered[choice]


def winners(logits, turn, choice):
    """Use native menu order to break exact ties, for both top one and top three."""
    ix = torch.arange(len(logits), device=logits.device)
    maximum = logits.new_full((len(choice),), -torch.inf)
    maximum.scatter_reduce_(0, turn, logits, reduce="amax")
    best = torch.full_like(choice, len(logits))
    best.scatter_reduce_(
        0, turn, torch.where(logits == maximum[turn], ix, len(logits)), reduce="amin"
    )
    gold = logits[choice][turn]
    ahead = (logits > gold) | ((logits == gold) & (ix < choice[turn]))
    rank = torch.zeros_like(choice).scatter_add_(0, turn, ahead.long())
    return best, rank < 3
