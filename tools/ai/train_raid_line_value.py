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
        # A terminal opening can end before the defender has any position to evaluate.
        if (
            replies == []
            and game["frames"] == []
            and type(game.get("plies")) is int
            and game["plies"] in (0, 1)
        ):
            continue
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
            if frame.get("policy_only"):
                teacher = game.get("defence_teacher", {})
                if (
                    teacher.get("verified") != 1
                    or teacher.get("reply") != frame["reply"]
                    or not frame.get("search_target")
                    or i in (1, len(game["frames"]))
                ):
                    raise ValueError("Unbound supplementary search")
                continue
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


def hold_loss(logits, y):
    """Binary log loss for a defensive win (zero stars)."""
    margin = logits[:, 0] - torch.logsumexp(logits[:, 1:], dim=1)
    return F.binary_cross_entropy_with_logits(margin, (y == 0).float(), reduction="none")


def losses(logits, y):
    win = hold_loss(logits, y)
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


def honor_margin(logits, positions):
    """Match self_play_estimate and raid_leaf_value for the native Honor search.

    Normalized payouts are from the attacker's perspective. The better defence
    comes first, so a lower expected payout there gives a positive margin.
    """
    payouts = positions[..., 125:129]
    expected = (logits.softmax(-1) * payouts).sum(-1)
    stars = (positions[..., 119:120] * 3).round().long()
    cash = payouts.gather(-1, stars).squeeze(-1)
    score = torch.where(positions[..., 130].bool(), expected.maximum(cash), expected)
    return score[:, 1] - score[:, 0]


def _honor_batches(groups, allowed, device, stats):
    batches = {}
    for kind, pairs in groups.items():
        stats[kind + "_contrasts"] = len(pairs)
        stats[kind + "_contrast_families"] = len({r[0] for r in pairs})
        if not pairs:
            continue
        x, weights = contrast_batch(pairs, allowed, device)
        # Provenance and outcomes are checked by the fork collector. Reject
        # incompatible payout tables and impossible native objective fields here.
        stars = x[..., 119] * 3
        if (
            not torch.equal(x[:, 0, 125:129], x[:, 1, 125:129])
            or not ((stars >= 0) & (stars <= 3) & (stars == stars.round())).all()
            or not ((x[..., 130] == 0) | (x[..., 130] == 1)).all()
            or (x[:, 0] == x[:, 1]).all(-1).any()
        ):
            raise ValueError("Invalid Honor comparison")
        batches[kind] = x, weights
    return batches


def _honor_improves(item, baseline, best):
    # A calibration-only proposal must never bypass the ranking veto.
    if not all(np.isfinite(v) for v in item.values()):
        return False
    if any(item[k] > baseline[k] for k in ("win", "stars", "brier")):
        return False
    if any(item[k] < baseline[k] for k in baseline if k.endswith("ranking")):
        return False
    return (item["ranking"], item["star_ranking"]) > (best["ranking"], best["star_ranking"])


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
    honor=False,
    hold_pairs=(),
    tune_hold_pairs=(),
):
    """Tune on separate families. Proposals require a separate full-game trial.

    With honor=True, provide verified (family, better, worse) afterstates in
    pairs for rescues, hold_pairs for preserving wins and star_pairs for losses.
    Each available win category has equal mass. Calibration-only proposals
    are disabled in this mode, even when propose=True.
    """
    (x, y, w), a, stats = examples(train)
    data, b, validation = examples(tune)
    if a & b:
        raise ValueError("Overlapping train and tuning families")
    if type(honor) is not bool or (not honor and (hold_pairs or tune_hold_pairs)):
        raise ValueError("Hold comparisons require honor=True")
    fit_groups = dict(rescue=pairs, hold=hold_pairs, star=star_pairs)
    tune_groups = dict(rescue=tune_pairs, hold=tune_hold_pairs, star=tune_star_pairs)
    for info, groups in ((stats, fit_groups), (validation, tune_groups)):
        primary = [*groups["rescue"], *groups["hold"]]
        info.update(
            contrasts=len(primary),
            contrast_families=len({r[0] for r in primary}),
            star_contrasts=len(groups["star"]),
            star_contrast_families=len({r[0] for r in groups["star"]}),
        )
    if honor:
        training = _honor_batches(fit_groups, a, device, stats)
        held = _honor_batches(tune_groups, b, device, validation)
        win_groups = training.keys() - {"star"}
        if not win_groups or not (held.keys() - {"star"}) or "star" not in held:
            return parent, dict(
                train=stats,
                tune=validation,
                history=[dict(step=0)],
                selected=dict(step=0),
                skipped="Need win training pairs and both win and star tuning pairs",
            )
    else:
        training = {k: contrast_batch(rows, a, device) for k, rows in fit_groups.items() if rows}
        held = {k: contrast_batch(rows, b, device) for k, rows in tune_groups.items() if rows}
    torch.manual_seed(seed)
    rng = np.random.default_rng(seed)
    head = deepcopy(training_head(parent, True))
    net = Head(head, 4).to(device)
    valid = tuple(torch.as_tensor(r, device=device) for r in data)
    features, targets = (torch.as_tensor(r, device=device) for r in (x, y))
    opt = torch.optim.AdamW(net.parameters(), lr=0.0004)

    scales = {}
    if honor:
        # Honor is bounded. Star-only gaps can be much smaller than win gaps.
        # Estimate each scale once on training margins, without tuning leakage.
        with torch.no_grad():
            for kind, (pos, weights) in training.items():
                gap = honor_margin(net(pos), pos)
                scales[kind] = (weights @ gap.abs()).clamp_min(0.01)
                stats[kind + "_scale"] = float(scales[kind])

    @torch.no_grad()
    def measure():
        info = metrics(net, valid)
        for kind, (pos, weights) in held.items():
            prefix = kind + "_" if honor or kind == "star" else ""
            logits = net(pos)
            diff = (
                honor_margin(logits, pos)
                if honor
                else contrast_margin(logits, stars=kind == "star")
            )
            info[prefix + "ranking"] = float(
                weights @ ((diff > 0).float() + 0.5 * (diff == 0).float())
            )
            info[prefix + "contrast"] = float(weights @ F.softplus(-diff))
        if honor:
            for key in ("ranking", "contrast"):
                values = [info[k + "_" + key] for k in ("rescue", "hold") if k in held]
                info[key] = sum(values) / len(values)
        return info

    baseline = measure()
    history = [dict(step=0, **baseline)]
    best = history[0]
    result = parent
    improves = _honor_improves if honor else _improves
    proposal = None
    for step in range(1, steps + 1):
        ids = rng.choice(len(y), size=256, p=w)
        win, stars = losses(net(features[ids]), targets[ids])
        loss = (win + 0.25 * stars).mean()
        for kind, (positions, weights) in training.items():
            logits = net(positions)
            if honor:
                diff = honor_margin(logits, positions)
                penalty = weights @ F.softplus(-diff / scales[kind])
                weight = STAR_WEIGHT if kind == "star" else 1 / len(win_groups)
            else:
                penalty = contrast_loss(logits, weights, stars=kind == "star")
                weight = STAR_WEIGHT if kind == "star" else 1.0
            loss = loss + 0.25 * weight * penalty
        opt.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 2.0, error_if_nonfinite=True)
        opt.step()
        if step % 8 and step != steps:
            continue
        item = dict(step=step, **measure())
        history.append(item)
        if improves(item, baseline, best):
            best = item
            net.export(head)
            result = dict(parent, pvp_objective_head=deepcopy(head))
        elif (
            propose
            and not honor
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
