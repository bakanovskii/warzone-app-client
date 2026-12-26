"""Evaluate fixed first-order interventions with matched continuations by raid family."""

import numpy as np


def difference(a, b):
    """Describe the command change without assuming equivalent transitions."""
    if a == b:
        return "same"
    if a[0] != b[0]:
        return "kind"
    if a[0] == 3:
        return "shooter" if a[2] == b[2] else "target"
    if a[0] == 4:
        if a[2] != b[2]:
            return "charge_target"
        return "charge_actor" if a[1] != b[1] else "charge_cell"
    if a[0] == 2:
        return "mover" if a[1] != b[1] else "destination"
    raise ValueError("Unexpected commands")


def check_game(game):
    s = game["stars"]
    if game["stop"] == "terminal":
        if type(s) is not int or not 0 <= s <= 3:
            raise ValueError("Invalid terminal stars")
    elif game["stop"] not in ("turn_limit", "repetition") or s is not None:
        raise ValueError("Unrecognized or labelled nonterminal")
    if type(game["plies"]) is not int or game["plies"] < 1:
        raise ValueError("Invalid trajectory length")


def compare(rows, alternative, control, *, samples=6000, seed=251225):
    """Estimate paired changes, resampling whole families across defences and weights.

    Each entry holds one family, attack version, defence and a games dictionary.
    A game needs action (zero-based menu index), stars, stop, plies, and digest.
    Identical commands must reproduce the deterministic outcome. Unfinished games
    never receive labels, and repeated commands contribute zero to missing bounds.
    """
    if samples < 1 or alternative == control:
        raise ValueError("Expected distinct methods and a positive sample count")
    keys = set()
    by_family = {}
    scores = []
    missing = [0, 0]
    changes = 0
    for row in rows:
        f = row["family"]
        key = (f, row["attack"], row["defence"])
        if not f or key in keys:
            raise ValueError("Empty family or duplicate continuation")
        keys.add(key)
        a, b = (row["games"][key] for key in (alternative, control))
        for game in (a, b):
            check_game(game)
        same = a["action"] == b["action"]
        if same and any(a[k] != b[k] for k in ("digest", "stars", "stop", "plies")):
            raise ValueError("Identical command diverged on the paired continuation")
        changes += int(not same)
        x, y = a["stars"], b["stars"]
        if not same:
            missing[0] += (x if x is not None else 0) - (y if y is not None else 3)
            missing[1] += (x if x is not None else 3) - (y if y is not None else 0)
        if x is None or y is None:
            continue
        scores.append((x, y, a["plies"] - b["plies"]))
        totals = by_family.setdefault(f, np.zeros(4, dtype=np.int64))
        totals += (1, x - y, int(x > 0) - int(y > 0), int(x == 3) - int(y == 3))
    out = dict(
        total=len(keys), changed=changes, n=len(scores), families=len(by_family), bounds=missing
    )
    if not scores:
        return out
    a, b, lengths = np.asarray(scores).T
    blocks = np.stack([by_family[f] for f in sorted(by_family)])
    n = len(blocks)
    # Stream resampling counts so larger panels have bounded working memory.
    rng = np.random.default_rng(seed)
    estimates = []
    for start in range(0, samples, 256):
        counts = rng.multinomial(n, np.full(n, 1 / n), size=min(samples - start, 256))
        totals = counts @ blocks
        estimates.append(totals[:, 1:] / totals[:, :1])
    draws = np.concatenate(estimates)
    for j, (name, x, y) in enumerate(
        [("stars", a, b), ("wins", a > 0, b > 0), ("triples", a == 3, b == 3)]
    ):
        delta = int(x.sum()) - int(y.sum())
        out[name] = dict(
            candidate=int(x.sum()),
            baseline=int(y.sum()),
            delta=delta,
            improved=int((x > y).sum()),
            lost=int((x < y).sum()),
            mean=delta / len(a),
            ci=np.quantile(draws[:, j], [0.025, 0.975]).tolist(),
            ci975=np.quantile(draws[:, j], [0.0125, 0.9875]).tolist(),
        )
    out.update(equal=int((a == b).sum()), equal_plies=int(lengths[a == b].sum()))
    return out


def rank_pairs(rows, candidate, control, margins, *, samples=6000, seed=251225):
    """Test a fixed within-position preference across matched continuations.

    Each family has one pair of commands and one predicted candidate minus
    control margin. A tied prediction receives half credit for ranking.
    A decision keeps the control order on ties. Measure the decision gain
    against keeping control throughout, on the very same unequal outcomes.
    Exclude unfinished comparisons and equal star counts from accuracy.
    Resample entire families so repeated continuations stay together.
    """
    if candidate == control or samples < 1:
        raise ValueError("Expected distinct methods and a positive sample count")
    pairs, counts, keys = {}, {}, set()
    tied = missing = 0
    for row in rows:
        f = row["family"]
        key = (f, row["attack"], row["defence"])
        if (
            not f
            or key in keys
            or f not in margins
            or not isinstance(margins[f], (int, float, np.integer, np.floating))
            or not np.isfinite(margins[f])
        ):
            raise ValueError("Missing or invalid prediction or duplicate continuation")
        keys.add(key)
        a, b = (row["games"][k] for k in (candidate, control))
        for game in (a, b):
            check_game(game)
        pair = (a["action"], b["action"])
        if pair[0] == pair[1] or pairs.setdefault(f, pair) != pair:
            raise ValueError("Need one fixed pair of distinct orders per family")
        x, y = a["stars"], b["stars"]
        if x is None or y is None:
            missing += 1
        elif x == y:
            tied += 1
        else:
            group = counts.setdefault(f, np.zeros(5, dtype=np.int64))
            change = margins[f] > 0
            correct = change == (x > y)
            group[2 if margins[f] == 0 else 0 if correct else 1] += 1
            group[3] += int(y > x)
            group[4] += int(correct)
    out = dict(total=len(keys), missing=missing, ties=tied, families=len(counts), n=0)
    if not counts:
        return out
    blocks = np.stack([counts[k] for k in sorted(counts)])
    correct, wrong, neutral, baseline, chosen = map(int, blocks.sum(0))
    n = correct + wrong + neutral
    rng = np.random.default_rng(seed)
    draws = []
    for start in range(0, samples, 256):
        idx = rng.integers(len(blocks), size=(min(256, samples - start), len(blocks)))
        batch = blocks[idx].sum(1)
        denom = batch[:, :3].sum(1)
        rank = (batch[:, 0] + 0.5 * batch[:, 2]) / denom
        gain = (batch[:, 4] - batch[:, 3]) / denom
        draws.append(np.column_stack((rank, gain)))
    intervals = np.quantile(np.concatenate(draws), [0.025, 0.975], axis=0)
    out.update(
        n=n,
        correct=correct,
        wrong=wrong,
        neutral=neutral,
        accuracy=(correct + 0.5 * neutral) / n,
        ci=intervals[:, 0].tolist(),
        control_accuracy=baseline / n,
        decision_accuracy=chosen / n,
        decision_gain=(chosen - baseline) / n,
        decision_gain_ci=intervals[:, 1].tolist(),
    )
    return out
