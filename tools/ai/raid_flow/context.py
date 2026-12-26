"""One-way expansion of a v10 student with zero-initialized position features."""

import io
import json

from .store import encode, require

V10 = "warzone-self-play-policy-v10"
V11 = "warzone-self-play-policy-v11"


def expand(store, key):
    model = json.loads(store.get(key))
    require(
        model["format"] == V10
        and model["hidden"]
        and all(len(u["weights"]) == 105 for u in model["hidden"]),
        "Expected a v10 policy",
    )
    for row in model["hidden"]:
        row["weights"] += [0.0] * 8
    model["format"] = V11
    return store.put(encode(model))


def widen_moments(state, height):
    import torch

    optimizer = state["optimizer"]
    index = optimizer["param_groups"][0]["params"][0]
    moments = optimizer["state"][index]
    require(float(moments["step"]) == state["steps"] == state["value_steps"], "Wrong Adam age")
    for k in ("exp_avg", "exp_avg_sq"):
        value = moments[k]
        require(
            tuple(value.shape) == (height, 105) and torch.isfinite(value).all().item(),
            "Wrong policy moments",
        )
        moments[k] = torch.nn.functional.pad(value, (0, 8))


def upgrade(store, initial, seed):
    """Call only at a series boundary. The confirmed opponent stays frozen."""
    row = dict(seed or dict(team=initial, offset=0, adam=None))
    team = list(row["team"])
    model = json.loads(store.get(team[2]))
    if model["format"] == V11:
        return row
    if row["adam"]:
        import torch

        adam = torch.load(io.BytesIO(store.get(row["adam"])), map_location="cpu", weights_only=True)
        require(
            adam["weights"] == team[:4] and adam["defence"]["steps"] == 16 * row["offset"],
            "Mismatched context migration",
        )
        widen_moments(adam["defence"], len(model["hidden"]))
        if "control" in row:
            weights = list(row["control"]["weights"])
            require(weights == adam["control_weights"], "Wrong control model")
            widen_moments(adam["control"], len(json.loads(store.get(weights[0]))["hidden"]))
            weights[0] = expand(store, weights[0])
            adam["control_weights"] = weights
            row["control"] = dict(row["control"], weights=weights)
    else:
        require(row["offset"] == 0, "Missing optimizer at upgrade")
    # Revisit pending rescues on the actual wider model. Zero padding a label
    # would invent a board context and violate the native feature contract.
    migration = dict(policy=team[2], adam=row["adam"])
    row.pop("guard_check", None)
    if "next_pairs" in row:
        pending = row.pop("next_pairs")
        require(pending["defence"] == team[2:], "Stale pending rescue")
        queued = {store.json(k)["card"]["family"] for k in row.get("win_review", [])}
        require(
            all(p["family"] in queued for p in store.json(pending["pairs"])),
            "Missing rescue replay at context upgrade",
        )
        migration["pending"] = pending["pairs"]
    team[2] = expand(store, team[2])
    if row["adam"]:
        adam["weights"] = team[:4]
        buf = io.BytesIO()
        torch.save(adam, buf)
        row["adam"] = store.put(buf.getvalue())
    return dict(row, team=team, context_upgrade=migration)
