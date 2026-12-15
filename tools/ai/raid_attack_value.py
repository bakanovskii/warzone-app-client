"""Refit the archived attacker's search evaluator from native line observations.

The native defender exports both sides of the board with its own unit encoder.
The archived attacker's search also evaluates both sides, using a separate value
checkpoint. Only the encoder must agree. Keep the four official payout classes.
"""

from copy import deepcopy

import numpy as np
import torch

if __package__:
    from . import train_raid_line_value as line
else:
    import train_raid_line_value as line


def verify_encoder(parent, source):
    """Call for every checkpoint used to collect native defence frames."""
    if not parent.get("unit_encoder") or parent["unit_encoder"] != source.get("unit_encoder"):
        raise ValueError("Defence line and attack evaluator need the same unit encoder")


def _batch(games, split, device):
    games = list(games)
    if any(g.get("split", split) != split for g in games):
        raise ValueError("Unexpected attack value split")
    (x, y, w), families, stats = line.examples(games)
    # Native raid_objective_inputs stores current stars / 3 at 119. Only this
    # pre-decision observation identifies the phase. Final stars stay labels.
    # Renormalize the late slice within each family, so long winning runs
    # cannot dominate the preservation check.
    names = [
        g["family"]
        for g in games
        if g["payout"] is not None
        for f in g["frames"]
        for k in ("inputs", "attack_inputs")
        if k in f
    ]
    _, idx = np.unique(names, return_inverse=True)
    mask = w * (x[:, 119] > 0)
    mass = np.bincount(idx, weights=mask)
    stats["after_star_families"] = int(np.count_nonzero(mass))
    after = np.divide(mask, mass[idx], out=np.zeros_like(w), where=mass[idx] > 0)
    after /= max(1, stats["after_star_families"])
    return tuple(torch.as_tensor(r, device=device) for r in (x, y, w, after)), families, stats


def _errors(logits, y):
    # Estimate the probabilities of settling with at least two and three stars separately.
    p = logits.softmax(1)
    return (
        (p[:, 2:].sum(1) - (y >= 2).float()).square() + (p[:, 3] - (y == 3).float()).square()
    ) * 0.5


@torch.no_grad()
def _measure(net, batch):
    x, y, w, after = batch
    logits = net(x)
    win, stars = line.losses(logits, y)
    return dict(
        win=float(w @ win), stars=float(w @ stars), after_star=float(after @ _errors(logits, y))
    )


def _improves(item, baseline, best):
    return (
        item["win"] <= baseline["win"]
        and item["after_star"] <= baseline["after_star"]
        and item["stars"] < best["stars"]
    )


def fit(parent, train, tune, *, seed, device, steps=96, min_families=20):
    """Return a v5 checkpoint and history. Step zero reuses the parent unchanged."""
    if type(min_families) is not int or min_families < 1 or type(steps) is not int or steps < 0:
        raise ValueError("Invalid training budget or family threshold")
    if parent.get("format") != "warzone-self-play-value-v5" or not parent.get("unit_encoder"):
        raise ValueError("Expected a native v5 PvP evaluator")
    if parent.get("pvp_withdrawal_head") is not None:
        raise ValueError("Withdrawal head would change baseline predictions")
    training, a, stats = _batch(train, "train", device)
    validation, b, held = _batch(tune, "tune", device)
    if a & b:
        raise ValueError("Overlapping train and tuning families")
    head = deepcopy(line.training_head(parent, True))
    net = line.Head(head, 4).to(device)
    baseline = dict(step=0, **_measure(net, validation))
    history = [baseline]
    report = dict(train=stats, tune=held, history=history, selected=baseline)
    if min(stats["after_star_families"], held["after_star_families"]) < min_families:
        return parent, dict(report, skipped="Insufficient settled families after first star")
    x, y, w, _ = training
    rng = np.random.default_rng(seed)
    probabilities = w.cpu().numpy()
    opt = torch.optim.AdamW(net.parameters(), lr=0.0004)
    result = parent
    for step in range(1, steps + 1):
        ids = rng.choice(len(y), size=256, p=probabilities)
        logits = net(x[ids])
        win, stars = line.losses(logits, y[ids])
        loss = (stars + win + _errors(logits, y[ids])).mean()
        opt.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 2.0, error_if_nonfinite=True)
        opt.step()
        if step % 8 and step != steps:
            continue
        item = dict(step=step, **_measure(net, validation))
        history.append(item)
        if _improves(item, baseline, report["selected"]):
            report["selected"] = item
            net.export(head)
            result = dict(parent, pvp_objective_head=deepcopy(head))
    return result, report
