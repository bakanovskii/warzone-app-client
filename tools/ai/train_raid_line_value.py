"""Refit the native PvP search value from settled, unforced turns on both sides."""

from collections import Counter
from copy import deepcopy

import numpy as np
import torch
from torch.nn import functional as F

if __package__:
    from .raid_defence_pairs import STAR_WEIGHT, mass
    from .train_raid_star_self_play import Head, training_head
else:
    from raid_defence_pairs import STAR_WEIGHT, mass
    from train_raid_star_self_play import Head, training_head


def examples(games):
    """Use one unit of mass per family, then equal weight per game and position."""
    seen = set()
    rows = []
    counts = Counter()
    families = set()
    for game in games:
        family = game["family"]
        key = family, game["attack"], game["model"], game["digest"]
        if not all(key) or key in seen:
            raise ValueError("Missing or repeated trajectory identity")
        seen.add(key)
        families.add(family)
        payout = game["payout"]
        if (
            game["stop"] not in ("terminal", "turn_limit", "repetition")
            or (game["stop"] == "terminal") != (payout is not None)
            or game.get("settled_at_stop") is not None
        ):
            raise ValueError("Inconsistent settlement")
        if payout is None:
            continue
        stars = payout["stars"]
        if type(stars) is not int or stars not in range(4):
            raise ValueError("Invalid payout")
        positions = []
        replies = game.get("sampled_replies")
        if replies is not None and (
            not isinstance(replies, list)
            or len(replies) != len(game["frames"])
            or any(type(i) is not int or i < 1 for i in replies)
            or replies != sorted(set(replies))
            or not replies
            or replies[0] != 1
            or replies[-1] != game["plies"] // 2
        ):
            raise ValueError("Invalid full-game reply sample")
        for i, frame in enumerate(game["frames"], 1):
            if (
                frame["reply"] != (i if replies is None else replies[i - 1])
                or frame["stock"] != frame["played"]
            ):
                raise ValueError("Expected uninterrupted native play")
            for side, field in enumerate(("inputs", "attack_inputs")):
                if side and field not in frame:
                    if i != len(game["frames"]):
                        raise ValueError("Missing nonterminal afterstate")
                    continue
                x = np.asarray(frame[field], dtype=np.float32)
                if x.shape != (135,) or not np.isfinite(x).all() or x[129] != side:
                    raise ValueError("Wrong side or invalid native inputs")
                positions.append(x)
        if positions:
            counts[family] += 1
            rows.extend((family, x, stars, len(positions)) for x in positions)
    if not rows:
        raise ValueError("No settled training positions")
    x = np.stack([r[1] for r in rows])
    y = np.array([r[2] for r in rows])
    w = np.array([1 / (counts[f] * n) for f, _, _, n in rows], dtype=np.float32)
    return (
        (x, y, w / w.sum()),
        families,
        dict(
            games=len(seen),
            used=sum(counts.values()),
            families=len(counts),
            positions=len(rows),
            attack=int(x[:, 129].sum()),
            defence=int((1 - x[:, 129]).sum()),
        ),
    )


def losses(logits, y):
    # The zero-star class is a defensive win. Preserve distinctions among 1..3.
    margin = logits[:, 0] - torch.logsumexp(logits[:, 1:], dim=1)
    win = F.binary_cross_entropy_with_logits(margin, (y == 0).float(), reduction="none")
    stars = F.cross_entropy(logits, y, reduction="none")
    return win, stars


@torch.no_grad()
def metrics(net, batch):
    x, y, w = batch
    logits = net(x)
    win, stars = losses(logits, y)
    brier = (torch.softmax(logits, 1)[:, 0] - (y == 0).float()).square()
    return dict(win=float(w @ win), stars=float(w @ stars), brier=float(w @ brier))


def contrast_batch(pairs, allowed, device):
    """Match post-command attack-to-move positions, weighting each family equally."""
    if not {f for f, _, _ in pairs} <= allowed:
        raise ValueError("Comparison outside allowed families")
    x = np.asarray([[a, b] for _, a, b in pairs], dtype=np.float32)
    if x.shape != (len(pairs), 2, 135) or not np.isfinite(x).all() or not (x[:, :, 129] == 1).all():
        raise ValueError("Expected two native attack-to-move positions")
    w = mass(pairs)
    return torch.as_tensor(x, device=device), torch.tensor(w, device=device)


def contrast_margin(logits, *, stars=False):
    if stars:
        # Both defences lost. The expected saving relative to two stars,
        # conditional on a loss, is P(1 | loss) - P(3 | loss). Do not train
        # the defensive win logit with a preference between two losses.
        loss_probs = logits[..., 1:].softmax(-1)
        score = loss_probs[..., 0] - loss_probs[..., 2]
    else:
        score = logits[..., 0] - torch.logsumexp(logits[..., 1:], dim=-1)
    return score[:, 0] - score[:, 1]


def contrast_loss(logits, weights, *, stars=False):
    return weights @ F.softplus(-contrast_margin(logits, stars=stars))


def _improves(item, baseline, best):
    """Preserve the parent's ranking of replies that reduce stars in a loss."""
    return (
        item["win"] < baseline["win"]
        and item["stars"] <= baseline["stars"]
        and item.get("ranking", 0) >= baseline.get("ranking", 0)
        and item.get("star_ranking", 0) >= baseline.get("star_ranking", 0)
        and (item.get("ranking", 0), -item["win"]) > (best.get("ranking", 0), -best["win"])
    )


def fit(
    parent,
    train,
    tune,
    *,
    seed,
    device,
    steps=96,
    pairs=(),
    tune_pairs=(),
    star_pairs=(),
    tune_star_pairs=(),
    propose=False,
):
    """Tune the checkpoint on separate families. Optional proposals require a separate full-game trial."""
    (x, y, w), a, stats = examples(train)
    data, b, validation = examples(tune)
    if a & b:
        raise ValueError("Overlapping train and tuning families")
    contrasts = contrast_batch(pairs, a, device) if pairs else None
    star_contrasts = contrast_batch(star_pairs, a, device) if star_pairs else None
    held = contrast_batch(tune_pairs, b, device) if tune_pairs else None
    held_stars = contrast_batch(tune_star_pairs, b, device) if tune_star_pairs else None
    for info, primary, secondary in (
        (stats, pairs, star_pairs),
        (validation, tune_pairs, tune_star_pairs),
    ):
        info.update(
            contrasts=len(primary),
            contrast_families=len({r[0] for r in primary}),
            star_contrasts=len(secondary),
            star_contrast_families=len({r[0] for r in secondary}),
        )
    torch.manual_seed(seed)
    rng = np.random.default_rng(seed)
    head = deepcopy(training_head(parent, True))
    net = Head(head, 4).to(device)
    valid = tuple(torch.as_tensor(r, device=device) for r in data)
    features, targets = (torch.as_tensor(r, device=device) for r in (x, y))
    opt = torch.optim.AdamW(net.parameters(), lr=0.0004)

    @torch.no_grad()
    def measure():
        info = metrics(net, valid)
        for batch, prefix in ((held, ""), (held_stars, "star_")):
            if batch is None:
                continue
            pos, weights = batch
            diff = contrast_margin(net(pos), stars=bool(prefix))
            info[prefix + "ranking"] = float(
                weights @ ((diff > 0).float() + 0.5 * (diff == 0).float())
            )
            info[prefix + "contrast"] = float(weights @ F.softplus(-diff))
        return info

    baseline = measure()
    history = [dict(step=0, **baseline)]
    best = history[0]
    result = parent
    proposal = None
    for step in range(1, steps + 1):
        ids = rng.choice(len(y), size=256, p=w)
        win, stars = losses(net(features[ids]), targets[ids])
        loss = (win + 0.25 * stars).mean()
        if contrasts is not None:
            positions, weights = contrasts
            loss = loss + 0.25 * contrast_loss(net(positions), weights)
        if star_contrasts is not None:
            positions, weights = star_contrasts
            loss = loss + 0.25 * STAR_WEIGHT * contrast_loss(net(positions), weights, stars=True)
        opt.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 2.0, error_if_nonfinite=True)
        opt.step()
        if step % 8 and step != steps:
            continue
        item = dict(step=step, **measure())
        history.append(item)
        if _improves(item, baseline, best):
            best = item
            net.export(head)
            result = dict(parent, pvp_objective_head=deepcopy(head))
        elif (
            propose
            and not best["step"]
            and item["win"] < baseline["win"]
            and item["stars"] < baseline["stars"]
        ):
            score = item["win"] + 0.25 * item["stars"]
            if proposal is None or score < proposal[0]:
                other = deepcopy(head)
                net.export(other)
                proposal = score, item, dict(parent, pvp_objective_head=other)
    info = dict(train=stats, tune=validation, history=history, selected=best)
    if not best["step"] and proposal:
        _, info["selected"], result = proposal
        info["provisional"] = True
    return result, info
