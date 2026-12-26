"""Matched diagnostics and offline ablations of the defence value loss."""

import torch
from torch.nn import functional as F

from ..train_raid_line_value import Head, examples, hold_loss, losses, training_head
from .store import require


@torch.no_grad()
def forecast(games, exports):
    """Compare frozen exports on the same incoming TRAIN positions before fitting.

    Use the learner's equal family mass. Games without a result or a position
    remain visible in the denominator but cannot provide a value target.
    """
    require(
        games
        and all(g["split"] == "train" for g in games)
        and len({g["family"] for g in games}) == len(games),
        "Expected distinct TRAIN families for the forecast probe",
    )
    if not any(g["stop"] == "terminal" and g["frames"] for g in games):
        return dict(games=len(games), used=0, positions=0, scores={})
    arrays, _, counts = examples(games)
    x, y, w = map(torch.from_numpy, arrays)
    scores = {}
    # Constructing a temporary CPU module must not change the learner's seed.
    with torch.random.fork_rng(devices=[]):
        for name, export in exports.items():
            net = Head(training_head(export, True), 4).eval()
            z = net(x)
            win, stars = losses(z, y)
            p = z.softmax(1)
            expected = p @ torch.arange(4, dtype=p.dtype)
            scores[name] = dict(
                hold_bce=float(w @ win),
                hold_brier=float(w @ (p[:, 0] - (y == 0).float()).square()),
                stars_ce=float(w @ stars),
                stars_mae=float(w @ (expected - y).abs()),
            )
    return dict(counts, scores=scores)


def components(logits, labels, weight):
    """BCE + .25 CE4 = 1.25 BCE + .25 conditional CE on losses.

    Keep the original weight denominator even when every game was a hold.
    """
    binary = hold_loss(logits, labels)
    severity = F.cross_entropy(logits[:, 1:], labels - 1, ignore_index=-1, reduction="none")
    return 1.25 * (weight @ binary), 0.25 * (weight @ severity)


def projected(model, primary, secondary):
    """Remove only the part of the severity gradient opposing the hold gradient.

    Compute the projection in parameter space before KL, clipping and Adam.
    Treat its coefficient as constant in the final backward pass.
    """
    params = tuple(model.parameters())

    def grad(loss):
        return torch.cat(
            [g.flatten() for g in torch.autograd.grad(loss, params, retain_graph=True)]
        )

    a, b = grad(primary), grad(secondary)
    dot = a @ b
    ratio = dot.clamp_max(0) / (a @ a).clamp_min(1e-20)
    return primary + secondary - ratio * primary, ratio
