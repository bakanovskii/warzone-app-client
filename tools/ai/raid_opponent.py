"""Refit a native archived attacker's search evaluator from one defender's stock games.

Only the v5 PvP objective head changes. Never updates the archived policy, the
defender or the state encoder. The training split and stock rollout provenance
must be established by the caller when passing in-memory observations.
"""

import hashlib
import json
import os
import tempfile
from pathlib import Path

import numpy as np


def _sha(data):
    return hashlib.sha256(data).hexdigest()


def _pack(obj):
    return json.dumps(obj, sort_keys=True, allow_nan=False, separators=(",", ":")).encode()


def _write(path, data):
    if path.exists():
        if path.read_bytes() != data:
            raise ValueError(f"Cannot mix runs at {path}")
        return
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(data)
    try:
        os.link(tmp.name, path)
    finally:
        Path(tmp.name).unlink()


def _net(value):
    if (
        value.get("format") != "warzone-self-play-value-v5"
        or not value.get("pvp_head")
        or value.get("pvp_withdrawal_head")
    ):
        raise ValueError("Expected v5 PvP with no withdrawal head")
    objective = value.get("pvp_objective_head")
    h = objective or value["pvp_head"]
    if (
        h.get("spatial")
        or h.get("shared_across_turns")
        or h.get("side") is not None
        or bool(h.get("standalone")) != bool(objective)
    ):
        raise ValueError("Expected compact shared PvP evaluator")
    hidden = h["hidden"]
    n = len(hidden)
    params = [
        np.asarray([row[k] for row in hidden], np.float32) for k in ("weights", "bias", "output")
    ] + [np.asarray(h["output_bias"], np.float32)]
    shapes = [(n, 135 if objective else 119), (n,), (n, 4), (4,)]
    if not 1 <= n <= 128 or any(
        v.shape != s or not np.isfinite(v).all() or np.max(abs(v)) > 1000
        for v, s in zip(params, shapes, strict=True)
    ):
        raise ValueError("Invalid native v5 head")
    if not objective:
        params[0] = np.pad(params[0], ((0, 0), (0, 16)))
    return params


def _checkpoint(value, params):
    w, b, v, o = params
    neurons = [
        dict(weights=x.tolist(), bias=float(y), output=z.tolist())
        for x, y, z in zip(w, b, v, strict=True)
    ]
    return dict(
        value, pvp_objective_head=dict(standalone=True, output_bias=o.tolist(), hidden=neurons)
    )


def _forward(x, params):
    w, b, v, o = params
    h = np.maximum(x @ w.T + b, 0.0)
    z = h @ v + o
    return h, z


def _softmax(z):
    p = np.exp(z - z.max(axis=1, keepdims=True))
    return p / p.sum(axis=1, keepdims=True)


def _dataset(games, defender_id, defender, allowed):
    seen = set()
    by_family = {}
    records = []
    closed = 0
    check_x = []
    check_y = []
    for g in games:
        f = g["family"]
        key = (f, g["attack"])
        if (
            not f
            or not g["attack"]
            or key in seen
            or not g.get("digest")
            or g["model"] != defender_id
        ):
            raise ValueError("Duplicate stock rollout or wrong defender")
        seen.add(key)
        if g.get("split", "train") != "train" or (allowed is not None and f not in allowed):
            raise ValueError("Unexpected family outside train")
        p = g["payout"]
        if (
            g["stop"] not in ("terminal", "turn_limit", "repetition")
            or (g["stop"] == "terminal") != (p is not None)
            or g.get("settled_at_stop") is not None
        ):
            raise ValueError("Invalid stock termination")
        replies = [fr["reply"] for fr in g["frames"]]
        if (
            not replies
            or replies != sorted(set(replies))
            or replies[0] != 1
            or replies[-1] != g["plies"] // 2
            or g.get("sampled_replies", replies) != replies
        ):
            raise ValueError("Incomplete stock sample")
        positions = []
        for fr in g["frames"]:
            if fr["stock"] != fr["played"]:
                raise ValueError("Forced defence in stock data")
            for side, field in enumerate(("inputs", "attack_inputs")):
                if side and field not in fr and fr["reply"] == replies[-1]:
                    continue
                x = np.asarray(fr[field], np.float32)
                if (
                    x.shape != (135,)
                    or not np.isfinite(x).all()
                    or x[129] != side
                    or not 0 <= x[119] <= 1
                ):
                    raise ValueError("Invalid side or position features")
                positions.append(x)
                if side:
                    check_x.append(x)
                    check_y.append(fr["attack_prediction"])
        x = np.stack(positions)
        records.append([*key, g["digest"], _sha(x.tobytes()), p])
        if p is None:
            continue
        y = p["stars"]
        if type(y) is not int or y not in range(4) or y != g["stars"]:
            raise ValueError("Invalid star target")
        closed += 1
        by_family.setdefault(f, []).append((g["attack"], x, y))
    if allowed is not None and {f for f, _ in seen} != allowed:
        raise ValueError("Training families missing from stock games")
    if not check_x:
        raise ValueError("Missing predictor parity observations")
    native = np.asarray(check_y, np.float64)
    if native.shape != (len(check_x), 4) or not np.isfinite(native).all():
        raise ValueError("Invalid native prediction")
    err = float(np.abs(_softmax(_forward(np.stack(check_x), _net(defender))[1]) - native).max())
    if not err < 2e-5:
        raise ValueError(f"Defender checkpoint did not produce these samples ({err})")
    return by_family, dict(
        games=len(seen),
        completed=closed,
        positions=sum(len(x) for gs in by_family.values() for _, x, _ in gs),
        families=len(by_family),
        prediction_rows=len(check_x),
        max_native_error=err,
        source_sha256=_sha(_pack(sorted(records))),
    )


def _batch(by_family, keys):
    xs = []
    ys = []
    ws = []
    post = []
    for f in keys:
        games = sorted(by_family[f], key=lambda t: t[0])
        base = np.concatenate([np.full(len(x), 1 / (len(games) * len(x))) for _, x, _ in games])
        x = np.vstack([x for _, x, _ in games])
        y = np.concatenate([np.full(len(v), y) for _, v, y in games])
        after = base * (x[:, 119] > 0)
        xs.append(x)
        ys.append(y)
        ws.append(base)
        post.append(after / max(after.sum(), 1e-12))
    w = np.concatenate(ws)
    z = np.concatenate(post)
    return np.vstack(xs), np.concatenate(ys), w / w.sum(), z / max(z.sum(), 1.0)


def _metrics(batch, params):
    x, y, w, after = batch
    z = _forward(x, params)[1].astype(np.float64)
    a = np.logaddexp.reduce(z[:, 1:], axis=1)
    lse = np.logaddexp(z[:, 0], a)
    q = _softmax(z)
    late = ((q[:, 2:].sum(axis=1) - (y >= 2)) ** 2 + (q[:, 3] - (y == 3)) ** 2) / 2
    return dict(
        win_ce=float(w @ (lse - np.where(y == 0, z[:, 0], a))),
        stars_ce=float(w @ (lse - z[np.arange(len(y)), y])),
        win_brier=float(w @ ((q[:, 0] - (y == 0)) ** 2)),
        late_brier=float(after @ late),
    )


def _gradient(x, y, params, prior):
    # Four-way cross entropy plus win/loss and a KL anchor to the frozen parent.
    h, z = _forward(x, params)
    p = _softmax(z)
    target = np.eye(4, dtype=np.float32)[y]
    binary = target.copy()
    rows = y > 0
    binary[rows, 1:] = _softmax(z[rows, 1:])
    dz = ((p - target) + 0.6 * (p - binary) + 0.15 * (p - prior)) / len(y)
    dh = (dz @ params[2].T) * (h > 0)
    return [dh.T @ x, dh.sum(axis=0), h.T @ dz, dz.sum(axis=0)]


def _fit(train, tune, params, seed, steps):
    x, y, w, _ = train
    prior = _softmax(_forward(x, params)[1])
    rng = np.random.default_rng(seed)
    current = [a.copy() for a in params]
    m = [np.zeros_like(a) for a in current]
    v = [np.zeros_like(a) for a in current]
    baseline = dict(step=0, **_metrics(tune, params))
    history = [baseline]
    best = baseline
    winner = params
    for step in range(1, steps + 1):
        ids = rng.choice(len(y), 256, p=w)
        grads = _gradient(x[ids], y[ids], current, prior[ids])
        scale = min(1.0, 2.0 / max(1e-12, float(np.sqrt(sum((a * a).sum() for a in grads)))))
        for weight, grad, avg, sq in zip(current, grads, m, v, strict=True):
            grad *= scale
            avg *= 0.9
            avg += 0.1 * grad
            sq *= 0.999
            sq += 0.001 * grad**2
            weight -= 0.0004 * (avg / (1 - 0.9**step)) / (np.sqrt(sq / (1 - 0.999**step)) + 1.0e-8)
        if step % 8 and step < steps:
            continue
        candidate = dict(step=step, **_metrics(tune, current))
        history.append(candidate)
        if candidate["stars_ce"] < best["stars_ce"] and all(
            candidate[k] <= baseline[k] for k in ("win_ce", "win_brier", "late_brier")
        ):
            best = candidate
            winner = [a.copy() for a in current]
    return winner, best, history


def fit_opponent(
    games,
    *,
    actor,
    defender_value,
    defender_id,
    out_dir,
    seed=161226,
    actor_leaf=None,
    train_families=None,
    steps=96,
):
    """Return (actor_path, report) for the *next training roster* only.

    Use a fresh out_dir per round. Keep both next.actor.* files together.
    Provide a set of allowed train_families for a hard family allowlist.
    Only settled, unforced rollouts for one defender are used. Updates start
    at the actor leaf, not at the defender's value checkpoint.
    """
    if (
        not defender_id
        or type(seed) is not int
        or seed < 0
        or type(steps) is not int
        or not 1 <= steps <= 512
    ):
        raise ValueError("Bad training arguments")
    actor = Path(actor)
    out = Path(out_dir)
    leaf = (
        actor.with_suffix(".leaf")
        if actor.name.endswith(".actor.json")
        else Path("models/value.json")
    )
    if actor_leaf is not None:
        leaf = Path(actor_leaf)
    policy = actor.read_bytes()
    if json.loads(policy).get("format") != "warzone-self-play-policy-v9":
        raise ValueError("Expected v9 attack policy")
    base = leaf.read_bytes()
    defender = Path(defender_value).read_bytes()
    value = json.loads(base)
    source = json.loads(defender)
    if not value.get("unit_encoder") or value["unit_encoder"] != source.get("unit_encoder"):
        raise ValueError("Mismatched state encoders")
    params = _net(value)
    families, counts = _dataset(
        games, defender_id, source, None if train_families is None else set(train_families)
    )
    keys = sorted(families, key=lambda f: _sha(_pack([seed, f])))
    n = len(keys) // 5
    parts = dict(train=keys[2 * n :], tune=keys[n : 2 * n], audit=keys[:n])
    metadata = dict(
        protocol=1,
        seed=seed,
        steps=steps,
        defender_id=defender_id,
        policy_sha256=_sha(policy),
        defender_value_sha256=_sha(defender),
        parent_leaf_sha256=_sha(base),
        counts=counts,
        split=parts,
        updated=False,
        leaf_sha256=_sha(base),
    )
    result = actor
    candidate = None
    if len(keys) < 30:
        metadata["skipped"] = "Need at least 30 settled train families"
    elif any(
        sum(any((x[:, 119] > 0).any() for _, x, _ in families[f]) for f in group) < 3
        for group in (parts["train"], parts["tune"])
    ):
        metadata["skipped"] = "Not enough families with post-star positions"
    else:
        train, tune, audit = (_batch(families, g) for g in parts.values())
        winner, best, history = _fit(train, tune, params, seed, steps)
        metadata.update(
            history=history,
            selected=best,
            audit=dict(before=_metrics(audit, params), after=_metrics(audit, winner)),
        )
        if best["step"] == 0:
            metadata["skipped"] = "Parent preferred by tuning guard"
        else:
            candidate = _pack(_checkpoint(value, winner)) + b"\n"
            decoded = _net(json.loads(candidate))
            if not all(np.array_equal(a, b) for a, b in zip(winner, decoded, strict=True)):
                raise ValueError("Export round trip changed evaluator")
            metadata.update(updated=True, leaf_sha256=_sha(candidate))
            result = out / "next.actor.json"
    out.mkdir(mode=0o700, parents=True, exist_ok=True)
    record = _pack(metadata) + b"\n"
    path = out / "opponent.json"
    if path.exists() and path.read_bytes() != record:
        raise ValueError("Different fit in same directory")
    if candidate is not None:
        _write(result.with_suffix(".leaf"), candidate)
        _write(result, policy)
    _write(path, record)
    return result, metadata


def next_roster(actors, candidate, *, actor_id):
    """Replace the rotating training anchor only. Never alter G5/G8 controls.
    For the next generation's collection only, not a population promotion.
    """
    required = {"actor", "challenger", "anchor"}
    if set(actors) != required:
        raise ValueError("Expected fixed pair and one rotating anchor")
    current = {name: actor_id(path) for name, path in actors.items()}
    if len(set(current.values())) != 3:
        raise ValueError("Duplicate incumbent")
    roster = dict(actors)
    if actor_id(candidate) not in current.values():
        roster["anchor"] = Path(candidate)
    return roster
