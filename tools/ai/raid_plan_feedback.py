"""Fit the final compact defence planner from verified native decisions.

Callers verify the rollout identities and common prefix. Keep the whole observed
menu for the anchor penalty. An unoffered action cannot supervise this ranker.
"""

import hashlib
import json
from collections import Counter
from copy import deepcopy

import numpy as np
import torch
from torch.nn import functional as F

if __package__:
    from .raid_defence_pairs import confirmed_menu, confirmed_objective
else:
    from raid_defence_pairs import confirmed_menu, confirmed_objective


def observed_menu(family, frame, alternatives):
    """Join verified forks to the actual planner trace by command, never by logit."""
    alternatives = list(alternatives)
    verified = confirmed_menu(family, frame, alternatives)
    if verified is None or verified[1] == "stars":
        return None
    kind = verified[1]
    trace = frame["plan"]
    offers = trace["offers"]
    if not offers:
        # A forced command or another controller skipped the compact planner.
        return None
    actions = [e["action"] for e in offers]
    indices = [e["source_index"] for e in offers]
    if (
        len(set(indices)) != len(indices)
        or any(type(i) is not int or not 0 <= i < frame["legal"] for i in indices)
        or any(actions.count(a) != 1 for a in actions)
        or trace["baseline"] not in actions
        or max(offers, key=lambda e: e["logit"])["action"] != frame["stock"]
    ):
        raise ValueError("Inconsistent native planner trace")
    x = np.asarray([e["inputs"] for e in offers], np.float32)
    y = np.asarray([e["logit"] for e in offers], np.float64)
    if x.shape != (len(offers), 161) or not np.isfinite(x).all() or not np.isfinite(y).all():
        raise ValueError("Invalid compact planner features or scores")
    tested = []
    for alternative, trials in alternatives:
        if confirmed_objective(trials) != kind or alternative["played"] not in actions:
            continue
        i = actions.index(alternative["played"])
        if i not in tested:
            tested.append(i)
    return dict(
        family=family,
        kind=kind,
        stock=actions.index(frame["stock"]),
        tested=tested,
        inputs=x,
        logits=y,
    )


def _weights(families):
    counts = Counter(families)
    return [1 / (len(counts) * counts[f]) for f in families]


def _batch(data, device, *, training):
    width = max(len(row["inputs"]) for row in data)
    x = np.zeros((len(data), width, 161), dtype=np.float64)
    logits = np.full((len(data), width), -np.inf)
    pairs = []
    weights = []
    for kind in ("rescue", "hold"):
        families = []
        for i, row in enumerate(data):
            if row["kind"] != kind:
                continue
            stock = row["stock"]
            n = len(row["inputs"])
            x[i, :n] = row["inputs"]
            logits[i, :n] = row["logits"]
            for j in row["tested"]:
                pairs.append((i, j, stock) if kind == "rescue" else (i, stock, j))
                families.append(row["family"])
        if training and not families:
            raise ValueError(f"No offered {kind} comparisons")
        weights.extend(w / 2 for w in _weights(families))
    return (
        torch.as_tensor(x, device=device),
        torch.as_tensor(logits, device=device),
        torch.tensor(pairs, device=device, dtype=torch.long).reshape(-1, 3).T,
        torch.tensor(weights, device=device, dtype=torch.float64),
        torch.tensor(_weights([r["family"] for r in data]), device=device, dtype=torch.float64),
    )


def _params(checkpoint, device):
    if checkpoint["format"] not in (
        "warzone-raid-plan-policy-v1",
        "warzone-raid-plan-policy-hq-v2",
    ):
        raise ValueError("Expected a compact plan model")
    hidden = checkpoint["hidden"]
    if (
        not hidden
        or len(checkpoint["output_bias"]) != 1
        or not np.isfinite(checkpoint["output_bias"][0])
    ):
        raise ValueError("Invalid planner head")
    params = []
    for key, shape in (("weights", (161,)), ("bias", ()), ("output", (1,))):
        x = torch.tensor([row[key] for row in hidden], dtype=torch.float64, device=device)
        if x.shape != (len(hidden), *shape) or not torch.isfinite(x).all():
            raise ValueError("Invalid planner weights")
        params.append(x.requires_grad_())
    return params


def _scores(params, x, bias):
    w, b, out = params
    return (F.relu(F.linear(x, w, b)) @ out).squeeze(-1) + bias


def _metrics(scores, reference, data):
    changes = Counter()
    for chosen, row in zip(scores.argmax(1).tolist(), data, strict=True):
        kind = row["kind"]
        changes[kind] += 1
        changes[kind + "_offered"] += bool(row["tested"])
        if chosen != row["stock"]:
            changes[kind + ("_verified_switch" if chosen in row["tested"] else "_other")] += 1
    return dict(changes, max_logit_shift=float((scores - reference).nan_to_num().abs().max()))


def _export(parent, params):
    child = deepcopy(parent)
    for key, param in zip(("weights", "bias", "output"), params, strict=True):
        for row, v in zip(child["hidden"], param.detach().tolist(), strict=True):
            row[key] = v
    return child


def fit(parent, train, tune, *, device, steps=64, lr=0.00035, anchor=4.0):
    """Return one fixed-budget proposal. Only the train split influences weights."""
    if (
        not train
        or not tune
        or {r["family"] for r in train} & {r["family"] for r in tune}
        or type(steps) is not int
        or steps < 1
        or not np.isfinite([lr, anchor]).all()
        or lr <= 0
        or anchor < 0
    ):
        raise ValueError("Invalid split or update parameters")
    params = _params(parent, device)
    (bias,) = parent["output_bias"]
    optimizer = torch.optim.Adam(params, lr=lr)
    x, ref, (index, better, worse), weights, mass = _batch(train, device, training=True)
    mask = ref.isneginf()
    with torch.no_grad():
        raw = _scores(params, x, bias)
        if not torch.allclose(raw[~mask], ref[~mask], atol=1e-8, rtol=1e-8):
            raise ValueError("Training traces belong to a different planner")
        prior = ref.log_softmax(1).masked_fill(mask, 0)
    for _ in range(steps):
        scores = _scores(params, x, bias)
        preference = F.softplus(scores[index, worse] - scores[index, better])
        logp = scores.masked_fill(mask, -torch.inf).log_softmax(1).masked_fill(mask, 0)
        kl = (prior.exp() * (prior - logp)).sum(1)
        loss = weights @ preference + anchor * (mass @ kl)
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(params, 2.0, error_if_nonfinite=True)
        optimizer.step()
    child = _export(parent, params)
    result = {}
    with torch.no_grad():
        saved = _params(child, device)
        for label, rows in (("train", train), ("tune", tune)):
            x, ref, _, _, mass = _batch(rows, device, training=False)
            mask = ref.isneginf()
            raw = _scores(_params(parent, device), x, bias)
            if not torch.allclose(raw[~mask], ref[~mask], atol=1e-8, rtol=1e-8):
                raise ValueError("Evaluation traces belong to a different planner")
            scores = _scores(saved, x, bias).masked_fill(mask, -torch.inf)
            if not torch.equal(scores, _scores(params, x, bias).masked_fill(mask, -torch.inf)):
                raise ValueError("Planner export changed scores")
            if not torch.isfinite(scores[~mask]).all():
                raise ValueError("Nonfinite compact planner")
            kl = ref.softmax(1) * (ref.log_softmax(1) - scores.log_softmax(1)).masked_fill(mask, 0)
            result[label] = dict(_metrics(scores, ref, rows), kl=float(mass @ kl.sum(1)))
    return child, result


def _digest(obj):
    return hashlib.sha256(json.dumps(obj, sort_keys=True, allow_nan=False).encode()).hexdigest()


def _history(rows, generation, held_out):
    """Fingerprint the ordered, accumulating native menus, including unused alternatives."""
    seen = set()
    digest = hashlib.sha256()
    for r in rows:
        key = (r["family"], r["root"], r["positive"], r["negative"])
        x = np.asarray(r["x"], dtype="<f8")
        if (
            not all(isinstance(v, str) and v.strip() for v in key[:2])
            or r.get("split", "train") != "train"
            or r["family"] in held_out
            or type(r["round"]) is not int
            or not 0 <= r["round"] <= generation
            or r["kind"] not in ("rescue", "hold", "stars")
            or x.ndim != 2
            or x.shape[1] != 161
            or not np.isfinite(x).all()
            or any(type(i) is not int or not 0 <= i < len(x) for i in key[2:])
            or r["positive"] == r["negative"]
            or key in seen
        ):
            raise ValueError("Invalid, repeated or held-out planner comparison")
        seen.add(key)
        digest.update(_digest([key, r["kind"], r["round"], len(x)]).encode())
        digest.update(x.tobytes())
    return digest.hexdigest()


def replay_weights(train, generation, *, recent=0.25, max_family_weight=0.02):
    """Cap a family's total preference mass across roots, alternatives and objectives.

    Recent families can earn at most twice the uniform within-class share.
    Clip excess aggregate mass and redistribute proportionally among uncapped
    families. Return None if the cap cannot be met with decisive families.
    """
    if not 0 <= recent < 1 or not 0 < max_family_weight <= 1:
        raise ValueError("Invalid replay weighting")
    decisive = {r["family"] for r in train if r["kind"] in ("rescue", "hold")}
    if len(decisive) * max_family_weight < 1:
        return None
    weights = np.zeros(len(train))
    for label, base in (("hold", 0.46), ("rescue", 0.46), ("stars", 0.08)):
        indices = [i for i, t in enumerate(train) if t["kind"] == label]
        if not indices:
            if label == "stars":
                continue
            return None
        families = [train[i]["family"] for i in indices]
        fresh = {train[i]["family"] for i in indices if train[i]["round"] >= max(1, generation - 1)}
        # For k recent families out of n, (1-f)/n + f/k <= 2/n.
        n, k = len(set(families)), len(fresh)
        fraction = min(recent, k / (n - k)) if 0 < k < n else 0
        multiplier = [1 - fraction + (fraction * n / k if f in fresh else 0) for f in families]
        weights[indices] = base * np.asarray(_weights(families)) * multiplier
    ids = {f: i for i, f in enumerate(sorted(set(r["family"] for r in train)))}
    index = np.array([ids[r["family"]] for r in train])
    mass = np.bincount(index, weights)
    capped = mass / mass.sum()
    while (capped > max_family_weight + 1e-14).any():
        excess = np.maximum(0, capped - max_family_weight).sum()
        available = capped < max_family_weight
        capped = np.minimum(capped, max_family_weight)
        capped[available] *= 1 + excess / capped[available].sum()
    return weights * (capped / mass)[index]


def _resume(state, train, generation, held_out, config):
    if state is None:
        return 0, 0
    if (
        state["digest"] != _digest({k: v for k, v in state.items() if k != "digest"})
        or state["config"] != config
        or type(state["generation"]) is not int
        or not 0 < state["generation"] < generation
        or not 0 <= state["size"] <= len(train)
        or _history(train[: state["size"]], state["generation"], held_out) != state["history"]
        or any(t["round"] <= state["generation"] for t in train[state["size"] :])
    ):
        raise ValueError("Planner replay, anchor or optimizer state changed")
    return state["steps"], state["size"]


def _restore_adam(optimizer, params, moments, steps):
    """Restore only the expected Adam fields. No executable checkpoint format."""
    for p, item in zip(params, moments, strict=True):
        value = {"step": torch.tensor(float(steps), dtype=torch.float32, device="cpu")}
        for name in ("exp_avg", "exp_avg_sq"):
            x = torch.tensor(item[name], dtype=p.dtype, device=p.device)
            if (
                x.shape != p.shape
                or not torch.isfinite(x).all()
                or (name == "exp_avg_sq" and (x < 0).any())
            ):
                raise ValueError("Invalid Adam moments")
            value[name] = x
        optimizer.state[p] = value


def advance(
    parent,
    train,
    *,
    generation,
    device,
    state=None,
    held_out=(),
    steps=8,
    lr=0.0003,
    anchor=4.0,
    recent=0.25,
    max_family_weight=0.02,
):
    """Continue a fixed planner lineage from verified native pair records.

    Pass the same initial parent and the complete append-only train history
    each time. Rows have round, family, root, kind, positive, negative and x
    (the full menu with 161 features per action). held_out names all reserved
    families. Returns the native model, JSON checkpoint, and update summary.
    Empty or stars-only additions record the generation without moving Adam.
    """
    if (
        type(generation) is not int
        or generation < 1
        or type(steps) is not int
        or steps < 1
        or not np.isfinite([lr, anchor, recent, max_family_weight]).all()
        or lr <= 0
        or anchor < 0
    ):
        raise ValueError("Invalid generation or update parameters")
    held_out = set(held_out)
    history = _history(train, generation, held_out)
    config = _digest(["planner-v1", parent, lr, anchor, recent, max_family_weight, steps])
    done, offset = _resume(state, train, generation, held_out, config)
    source = state["model"] if state else parent
    params = _params(source, device)
    optimizer = torch.optim.Adam(params, lr=lr)
    if done:
        _restore_adam(optimizer, params, state["moments"], done)
    weights = replay_weights(train, generation, recent=recent, max_family_weight=max_family_weight)
    decisive = sum(t["round"] > 0 and t["kind"] != "stars" for t in train[offset:])
    update = bool(decisive and weights is not None)
    if update:
        width = max(len(r["x"]) for r in train)
        data = np.zeros((len(train), width, 161))
        valid = np.zeros((len(train), width), bool)
        for i, t in enumerate(train):
            n = len(t["x"])
            data[i, :n] = t["x"]
            valid[i, :n] = True
        x = torch.as_tensor(data, device=device)
        mask = torch.as_tensor(~valid, device=device)
        ids = torch.arange(len(train), device=device)
        good, bad = [
            torch.tensor([r[k] for r in train], device=device) for k in ("positive", "negative")
        ]
        w = torch.as_tensor(weights, device=device)
        mass = torch.tensor(_weights([t["family"] for t in train]), device=device, dtype=x.dtype)
        (bias,) = parent["output_bias"]

        def logp(p):
            y = _scores(p, x, bias).masked_fill(mask, -torch.inf)
            return y.log_softmax(1).masked_fill(mask, 0.0)

        with torch.no_grad():
            root = logp(_params(parent, device))
            prior = root.exp().masked_fill(mask, 0.0)
            old = logp(params).exp().masked_fill(mask, 0.0)
        for _ in range(steps):
            z = logp(params)
            contrast = F.softplus(z[ids, bad] - z[ids, good])
            kl = (prior * (root - z)).sum(1)
            drift = -(old * z).sum(1)
            loss = w @ contrast + mass @ (anchor * kl + 0.75 * drift)
            optimizer.zero_grad(set_to_none=True)
            loss.backward()
            torch.nn.utils.clip_grad_norm_(params, 2.0, error_if_nonfinite=True)
            optimizer.step()
        done += steps

    child = _export(source, params) if update else deepcopy(source)
    moments = (
        [{k: optimizer.state[p][k].tolist() for k in ("exp_avg", "exp_avg_sq")} for p in params]
        if done
        else []
    )
    memory = dict(
        model=deepcopy(child),
        moments=moments,
        steps=done,
        config=config,
        generation=generation,
        history=history,
        size=len(train),
    )
    memory["digest"] = _digest(memory)
    return child, memory, dict(updated=update, new_decisive=decisive, steps=done, pairs=len(train))
