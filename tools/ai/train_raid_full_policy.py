"""Refit both native defence policy layers on settled, matched action pairs."""

from collections import Counter
from copy import deepcopy
from math import comb

import numpy as np
import torch
from torch.nn import functional as F

if __package__:
    from .raid_defence_pairs import training_mass
    from .train_raid_star_self_play import ENTITY_FINISH, Head
else:
    from raid_defence_pairs import training_mass
    from train_raid_star_self_play import ENTITY_FINISH, Head


def batch(pairs, device, *, star_pairs=(), hold_pairs=()):
    """Balance families separately within the two defence objectives."""
    if hold_pairs:
        # Split the existing win budget equally across rescues and holds.
        # Repeated losses on one layout must not crowd out existing wins.
        rescue = training_mass(pairs, star_pairs)
        hold = training_mass(hold_pairs, star_pairs)
        mass = (
            [w / 2 for w in rescue[: len(pairs)]]
            + [w / 2 for w in hold[: len(hold_pairs)]]
            + rescue[len(pairs) :]
        )
    else:
        mass = training_mass(pairs, star_pairs)
    x = np.asarray([[a, b] for _, a, b in (*pairs, *hold_pairs, *star_pairs)], dtype=np.float32)
    if x.shape != (len(mass), 2, 105) or not np.isfinite(x).all():
        raise ValueError("Expected finite pairs of native policy inputs")
    if (x[:, :, -1] != 0).any():
        raise ValueError("Unexpected attack finish feature in defence inputs")
    if (x[:, 0] == x[:, 1]).all(axis=1).any():
        raise ValueError("Indistinguishable policy inputs")
    return torch.as_tensor(x, device=device), torch.tensor(mass, device=device)


@torch.no_grad()
def metrics(net, x, mass, temperature, step):
    scores = net(x).squeeze(-1)
    margin = scores[:, 0] - scores[:, 1]
    credit = (margin > 0).float() + 0.5 * (margin == 0).float()
    loss = mass @ F.softplus(-margin / temperature)
    if not torch.isfinite(loss):
        raise ValueError("Non-finite defence tuning loss")
    return dict(step=step, loss=float(loss), accuracy=float(mass @ credit))


def search_records(search):
    """Keep all visits and optionally correct uniform sampling of unvisited actions."""
    rows = []
    counts = Counter(row[0] for row in search)
    if any(not isinstance(f, str) or not f.strip() for f in counts):
        raise ValueError("Missing defence search family")
    for _family, inputs, visits, *extra in search:
        (inclusion,) = extra or [1.0]
        x = np.asarray(inputs, dtype=np.float32)
        y = np.asarray(visits)
        if (
            x.shape != (len(visits), 105)
            or not np.isfinite(x).all()
            or np.any(x[:, -1] != 0)
            or y.ndim != 1
            or len(y) < 2
            or not np.issubdtype(y.dtype, np.integer)
            or y.min() < 0
            or y.sum() <= 0
            or not 0 < inclusion <= 1
        ):
            raise ValueError("Invalid native defence search distribution")
        correction = np.where(y == 0, -np.log(inclusion), 0)
        rows.append((x, y / y.sum(), correction))
    mass = [1 / (counts[row[0]] * len(counts)) for row in search]
    return rows, mass


def _search_batch(records, device):
    width = max(len(x) for x, _, _ in records)
    padded = np.zeros((len(records), width, 107), dtype=np.float32)
    padded[:, :, -1] = -1e8
    for i, (x, y, correction) in enumerate(records):
        row = padded[i, : len(x)]
        row[:, :105] = x
        row[:, 105] = y
        row[:, 106] = correction
    return torch.as_tensor(padded, device=device)


def _log_policy(net, batch):
    scores = net(batch[:, :, :105]).squeeze(-1) + batch[:, :, 106]
    return scores.log_softmax(-1)


def search_loss(net, records, device):
    roots = _search_batch(records, device)
    return -(_log_policy(net, roots) * roots[:, :, 105]).sum(-1).mean()


# On held-out sampled menus this implies mean TV <= 0.1 by Pinsker.
# Rust mixes this distribution equally with the fixed rule prior before PUCT.
# Sampled menus approximate the legal menu, not the planner's final decision.
MAX_SEARCH_KL = 0.02


def _search_errors(net, roots, reference):
    logp = _log_policy(net, roots)
    ce = -(logp * roots[:, :, 105]).sum(-1)
    kl = (reference.exp() * (reference - logp)).sum(-1).clamp_min(0)
    return ce, kl


@torch.no_grad()
def _reference_batches(anchor, records, weights, device):
    for start in range(0, len(records), 128):
        roots = _search_batch(records[start : start + 128], device)
        yield (
            roots,
            _log_policy(anchor, roots),
            torch.tensor(weights[start : start + 128], device=device),
        )


@torch.no_grad()
def _search_metrics(net, batches):
    total = None
    for roots, reference, weight in batches:
        ce, kl = _search_errors(net, roots, reference)
        item = torch.stack((weight @ ce, weight @ kl))
        total = item if total is None else total + item
    if total is None or not torch.isfinite(total).all():
        raise ValueError("Invalid held-out policy measurements")
    return dict(search_ce=float(total[0]), search_kl=float(total[1]))


def _improves(item, baseline, best):
    """Preserve the parent's ranking of replies that reduce stars in a loss."""
    return (
        item.get("search_kl", 0) <= MAX_SEARCH_KL
        and item["loss"] < baseline["loss"]
        and item.get("star_accuracy", 0) >= baseline.get("star_accuracy", 0)
        and (item["accuracy"], -item["loss"]) > (best["accuracy"], -best["loss"])
    )


def teacher_evidence(trials):
    """Assess one substituted decision followed by stock play on both branches.

    Treat missing payouts adversarially and count each training family once.
    A one-sided sign test protects against a few wins on repeated maps. This
    screens imitation only, never promotion or evaluation on closed panels.
    """
    wins = Counter()
    saved = Counter()
    counts = Counter()
    missing = 0
    for family, stock, teacher in trials:
        if not isinstance(family, str) or not family.strip():
            raise ValueError("Missing defence teacher family")
        if any(
            v is not None and (type(v) is not int or v not in range(4)) for v in (stock, teacher)
        ):
            raise ValueError("Invalid teacher payout")
        counts[family] += 1
        missing += stock is None or teacher is None
        a = 0 if stock is None else stock
        b = 3 if teacher is None else teacher
        saved[family] += a - b
        wins[family] += (b == 0) - (a == 0)
    better = sum(v > 0 for v in wins.values())
    worse = sum(v < 0 for v in wins.values())
    n = better + worse
    p = sum(comb(n, k) for k in range(worse + 1)) / (1 << n)

    def mean(delta):
        return sum(delta[f] / counts[f] for f in counts) / max(1, len(counts))

    return dict(
        trials=sum(counts.values()),
        missing=missing,
        families=len(counts),
        better=better,
        worse=worse,
        sign_p=p,
        win_lower=mean(wins),
        stars_lower=mean(saved),
        eligible=p <= 0.05 and mean(wins) > 0 and mean(saved) >= 0,
    )


def _order(net, x):
    scores = net(x).squeeze(-1)
    if not torch.isfinite(scores).all():
        raise ValueError("Non-finite defence ranking")
    return (scores[:, 0] - scores[:, 1]).sign()


def _changes(before, after, mass):
    change = after - before
    return dict(
        pairs=change.numel(),
        better=int((change > 0).sum()),
        worse=int((change < 0).sum()),
        changed=int((change != 0).sum()),
        delta=float(mass @ change * 0.5),
    )


def _stable_rescues(before, after, mass, pairs):
    """Worst mean rank gain after omitting any one tuning layout family."""
    changes = _changes(before, after, mass)
    sums = Counter()
    counts = Counter()
    for (family, _, _), difference in zip(pairs, (after - before).tolist(), strict=True):
        sums[family] += difference * 0.5
        counts[family] += 1
    gains = [sums[f] / counts[f] for f in counts]
    changes["better_families"] = sum(d > 0 for d in gains)
    changes["worse_families"] = sum(d < 0 for d in gains)
    changes["without_best"] = (
        (sum(gains) - max(gains)) / (len(gains) - 1) if len(gains) > 1 else 0.0
    )
    return changes


@torch.no_grad()
def transfer(parent, candidate, pairs):
    """Compare two native checkpoints on the next cohort before fitting."""
    with torch.random.fork_rng(devices=[]):
        first, second = (Head(model, 1) for model in (parent, candidate))
    report = {}
    for key in ("policy", "policy_stars"):
        if pairs[key]:
            x, mass = batch(pairs[key], "cpu")
            report[key] = _changes(_order(first, x), _order(second, x), mass)
        else:
            report[key] = dict(pairs=0, better=0, worse=0, changed=0, delta=None)
    return report


def _rank_improves(item, best):
    # Ties count as half a change. Require a family-balanced net improvement,
    # separate win and star objectives, and retain the original KL ceiling.
    def key(x):
        if "hold_changes" in x:
            return (
                x["win_changes"]["without_best"],
                x["win_changes"]["delta"],
                x["hold_changes"]["delta"],
                x.get("star_changes", {}).get("delta", 0),
                -x["loss"],
            )
        return (x["win_changes"]["delta"], x.get("star_changes", {}).get("delta", 0), -x["loss"])

    if "hold_changes" in item:
        return (
            item["search_kl"] <= MAX_SEARCH_KL
            and item["win_changes"]["without_best"] > 1e-7
            and item["hold_changes"]["delta"] >= -1e-7
            and item.get("star_changes", {}).get("delta", 0) >= -1e-7
            and key(item) > key(best)
        )
    win, stars, _ = key(item)
    return (
        item["search_kl"] <= MAX_SEARCH_KL
        and win >= -1e-7
        and stars >= -1e-7
        and (win > 1e-7 or stars > 1e-7)
        and key(item) > key(best)
    )


def fit(
    parent,
    train_pairs,
    tune_pairs,
    *,
    device,
    seed,
    steps=128,
    search=(),
    star_pairs=(),
    tune_star_pairs=(),
    guard_search=False,
    tune_search=(),
    search_weight=0.1,
    propose=False,
    rank_changes=False,
    teacher_trials=(),
    train_families=None,
    hold_pairs=None,
    tune_hold_pairs=None,
):
    """Select on disjoint families. Optional proposals require a separate full-game trial.

    With both hold sets supplied, train_pairs and tune_pairs are rescues only
    (a winning replacement for a losing stock reply). Holds put a winning
    stock reply first. Both use the usual (family, better, worse) convention.
    """
    if (
        parent["format"] != ENTITY_FINISH
        or not parent["hidden"]
        or any(len(h["weights"]) != 105 for h in parent["hidden"])
    ):
        raise ValueError("Expected a v10 entity policy")
    if (
        type(search_weight) not in (int, float)
        or not np.isfinite(search_weight)
        or search_weight < 0
    ):
        raise ValueError("Invalid search weight")
    if type(guard_search) is not bool or (tune_search and not guard_search):
        raise ValueError("Held-out search needs guard_search=True")
    if propose and not guard_search:
        raise ValueError("Proposals require a held-out search guard")
    if rank_changes and not guard_search:
        raise ValueError("Rank changes require a held-out search guard")
    if teacher_trials and not rank_changes:
        raise ValueError("Teacher trials require rank_changes=True")
    split = hold_pairs is not None or tune_hold_pairs is not None
    if split and (hold_pairs is None or tune_hold_pairs is None or not rank_changes):
        raise ValueError("Both hold sets and rank_changes=True are required for rescues")
    hold_train = {f for f, _, _ in hold_pairs} if split else set()
    hold_tune = {f for f, _, _ in tune_hold_pairs} if split else set()
    train = {f for f, _, _ in train_pairs}
    tune = {f for f, _, _ in tune_pairs}
    star_train = {f for f, _, _ in star_pairs}
    star_tune = {f for f, _, _ in tune_star_pairs}
    search_families = {r[0] for r in search}
    tune_roots = {r[0] for r in tune_search}
    current = search_families if train_families is None else set(train_families)
    if not search_families <= current:
        raise ValueError("Unexpected search family")
    if (train | hold_train | star_train | current) & (tune | hold_tune | star_tune | tune_roots):
        raise ValueError("Overlapping train and tuning families")
    info = dict(
        search=dict(families=len(search_families), positions=len(search)),
        train=dict(
            families=len(train),
            pairs=len(train_pairs),
            star_families=len(star_train),
            star_pairs=len(star_pairs),
        ),
        tune=dict(
            families=len(tune),
            pairs=len(tune_pairs),
            star_families=len(star_tune),
            star_pairs=len(tune_star_pairs),
        ),
    )
    if split:
        info["train"].update(hold_families=len(hold_train), hold_pairs=len(hold_pairs))
        info["tune"].update(hold_families=len(hold_tune), hold_pairs=len(tune_hold_pairs))
    if rank_changes:
        if any(f not in current for f, _, _ in teacher_trials):
            raise ValueError("Expected teacher outcomes from training search families")
        # Short games can have a branch probe and no sampled search menu.
        verified = [r for r in teacher_trials if r[0] in search_families]
        gate = teacher_evidence(verified)
        info["teacher"] = dict(
            gate, requested_weight=search_weight, unsampled=len(teacher_trials) - len(verified)
        )
        if not gate["eligible"]:
            search_weight = 0.0
    rows, weights = search_records(search)
    if guard_search:
        held, held_weights = search_records(tune_search)
        info["guard"] = dict(
            families=len(tune_roots),
            positions=len(held),
            max_kl=MAX_SEARCH_KL,
            search_weight=search_weight,
        )
        if not held or not rows:
            item = dict(step=0, loss=None, accuracy=None)
            return parent, dict(info, history=[item], selected=item, skipped="missing search menus")
    rng = np.random.default_rng(seed)
    if not train or not tune:
        item = dict(step=0, loss=None, accuracy=None)
        return parent, dict(info, history=[item], selected=item, skipped="no contrasts")
    if split and (not hold_train or not hold_tune or len(tune) < 2):
        item = dict(step=0, loss=None, accuracy=None)
        return parent, dict(
            info, history=[item], selected=item, skipped="insufficient rescue or hold support"
        )

    x, mass = batch(
        train_pairs, device, star_pairs=star_pairs, hold_pairs=hold_pairs if split else ()
    )
    valid = batch(tune_pairs, device)
    valid_hold = batch(tune_hold_pairs, device) if split else None
    valid_stars = batch(tune_star_pairs, device) if tune_star_pairs else None
    torch.manual_seed(seed)
    net = Head(parent, 1).to(device)
    prior = [p.detach().clone() for p in net.parameters()]
    with torch.no_grad():
        stock = net(x).squeeze(-1)
        # Native margins can exceed 30. Fix a scale on training data only,
        # without altering the logits exported for use by the game.
        temperature = (mass @ (stock[:, 0] - stock[:, 1]).abs()).clamp_min(1.0)

    if guard_search:
        reference = deepcopy(net).requires_grad_(False)
        held_batches = list(_reference_batches(reference, held, held_weights, device))

    if rank_changes:
        before = _order(reference, valid[0])
        if split:
            before_hold = _order(reference, valid_hold[0])
        if valid_stars is not None:
            before_star = _order(reference, valid_stars[0])

    @torch.no_grad()
    def measure(step):
        item = metrics(net, *valid, temperature, step)
        if rank_changes:
            after = _order(net, valid[0])
            if split:
                item["win_changes"] = _stable_rescues(before, after, valid[1], tune_pairs)
                item["hold_changes"] = _changes(
                    before_hold, _order(net, valid_hold[0]), valid_hold[1]
                )
                held_out = metrics(net, *valid_hold, temperature, step)
                item.update(hold_accuracy=held_out["accuracy"], hold_loss=held_out["loss"])
            else:
                item["win_changes"] = _changes(before, after, valid[1])
            if valid_stars is not None:
                item["star_changes"] = _changes(
                    before_star, _order(net, valid_stars[0]), valid_stars[1]
                )
        if guard_search:
            item.update(_search_metrics(net, held_batches))
        if valid_stars is not None:
            secondary = metrics(net, *valid_stars, temperature, step)
            item.update(star_accuracy=secondary["accuracy"], star_loss=secondary["loss"])
        return item

    baseline = measure(0)
    history = [baseline]
    best = baseline
    proposal = None
    result = parent
    opt = torch.optim.Adam(net.parameters(), lr=0.000375 if guard_search else 0.0015)
    for step in range(1, steps + 1):
        scores = net(x).squeeze(-1)
        comparisons = F.softplus((scores[:, 1] - scores[:, 0]) / temperature)
        if rank_changes:
            # Expected pairwise error under a two-action softmax. Its gradient
            # focuses on reversible decisions in native logit units. Preserve
            # a logistic term so confident mistakes also receive gradients.
            comparisons = 0.5 * (comparisons + torch.sigmoid(scores[:, 1] - scores[:, 0]))
        # Penalize score drift as well as parameter drift. Pair loss alone
        # leaves common shifts of both logits unconstrained.
        drift = ((scores - stock) / temperature).square().mean(dim=1)
        anchor = sum((p - q).square().mean() for p, q in zip(net.parameters(), prior, strict=True))
        loss = mass @ (comparisons + 0.25 * drift) + 2.0 * anchor
        if rows:
            ids = rng.choice(len(rows), size=128, p=weights)
            sampled = [rows[i] for i in ids]
            if guard_search:
                roots = _search_batch(sampled, device)
                ce, kl = _search_errors(net, roots, _log_policy(reference, roots))
                loss = loss + (search_weight * ce + kl).mean()
            else:
                loss = loss + search_weight * search_loss(net, sampled, device)
        opt.zero_grad()
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 2.0, error_if_nonfinite=True)
        opt.step()
        if step % 8 and step != steps:
            continue
        item = measure(step)
        history.append(item)
        improves = _rank_improves(item, best) if rank_changes else _improves(item, baseline, best)
        if improves:
            result = deepcopy(parent)
            net.export(result)
            best = item
        elif (
            propose
            and not rank_changes
            and not best["step"]
            and item["search_kl"] <= MAX_SEARCH_KL
            and item["loss"] < baseline["loss"]
            and (proposal is None or item["loss"] < proposal[0]["loss"])
        ):
            other = deepcopy(parent)
            net.export(other)
            proposal = item, other
    if not best["step"] and proposal:
        best, result = proposal
        info["provisional"] = True
    return result, dict(info, temperature=float(temperature), history=history, selected=best)
