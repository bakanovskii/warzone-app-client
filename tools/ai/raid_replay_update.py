"""Continue one defence learner from a joint or defence-only Adam checkpoint."""

import io
import json

from .raid_flow import learner
from .raid_flow.store import encode, fingerprint, require

FORMAT = "raid-defence-adam-v1"


def advance_series(store, seed, previous, batches, signals, allowed, *, step, planner, **options):
    """Advance a one-based replay series, changing only the incoming planner.

    Pass None for the first predecessor, then the saved result of the preceding
    step. The teacher may change its planner while the student retains its own
    policy, raw value, EMA and Adam. A missing predecessor must stop the series.
    """
    require(type(step) is int and step >= 1, "Invalid defence series step")
    require(isinstance(planner, str) and planner, "Missing defence planner")
    origin = fingerprint(seed)
    if step == 1:
        require(previous is None, "Unexpected defence predecessor")
        previous = seed
    else:
        require(
            previous
            and previous.get("series", {}).get("origin") == origin
            and previous["series"]["step"] == step - 1
            and previous["version"] == seed["version"] + step - 1
            and previous["offset"] == seed["offset"]
            and previous["team"][:2] == seed["team"][:2]
            and previous.get("adam_format") == FORMAT
            and previous.get("adam"),
            "Missing or stale defence predecessor",
        )
    parent = dict(previous, team=previous["team"][:4] + [planner])
    child = update_defence(store, parent, batches, signals, allowed, **options)
    require(
        child["version"] == seed["version"] + step
        and child["offset"] == seed["offset"]
        and child["team"][:2] == seed["team"][:2]
        and child["team"][4] == planner,
        "Broken defence series",
    )
    child["series"] = dict(origin=origin, step=step, previous=fingerprint(previous))
    return child


def _resume(store, parent, age):
    import torch

    if parent["adam"] is None:
        require(age == 0, "Missing defence optimizer")
        return None
    data = torch.load(io.BytesIO(store.get(parent["adam"])), map_location="cpu", weights_only=True)
    if data.get("format") == FORMAT:
        require(
            data["weights"] == parent["team"][2:4] and data["age"] == age,
            "Different defence weights or age",
        )
    else:
        require(
            "format" not in data
            and data["weights"] == parent["team"][:4]
            and data["attack"]["steps"] == 16 * age,
            "Different joint learner",
        )
    state = data["defence"]
    require(state["steps"] == state["value_steps"] == 16 * age, "Stale defence optimizer")
    return state


def update_defence(
    store,
    parent,
    batches,
    signals,
    allowed,
    *,
    device="cuda",
    anchor_export=False,
    policy_kl=12,
    policy_contrast=1,
    branch_mix=0,
    defence_objective="control",
):
    """Train on four TRAIN slices, keeping the attack and planner frozen.

    Each sample names its own value export so retained trajectories can come
    from older actors. The caller initializes the device once, as in Learner.
    The returned optimizer can only advance the defence part of the team.
    The hold, damage and project ablations retain Adam history and the value
    KL penalty. Use them on identical trajectories without branch signals.
    """
    import torch

    team = list(parent["team"])
    offset, version = parent["offset"], parent["version"]
    require(
        len(team) == 5 and all(type(n) is int and n >= 0 for n in (offset, version)),
        "Invalid defence parent",
    )
    allowed = set(allowed)
    require(
        len(batches) == 4
        and all(batches)
        and all(
            row["defence"]["split"] == "train" and row["defence"]["family"] in allowed
            for batch in batches
            for row in batch
        ),
        "Expected four nonempty slices of allowed TRAIN families",
    )
    age = offset + version
    state = _resume(store, parent, age)
    models = [json.loads(store.get(k)) for k in team[2:4]]
    values = {
        k: json.loads(store.get(k))
        for k in {row["defence_value"] for batch in batches for row in batch}
    }
    rows = [[(row["defence"], values[row["defence_value"]]) for row in batch] for batch in batches]
    torch.manual_seed(191226 + age)
    child, adam, report = learner.update(
        models,
        "defence",
        state,
        rows,
        signals,
        allowed,
        device,
        anchor_export=anchor_export,
        policy_kl=policy_kl,
        policy_contrast=policy_contrast,
        branch_mix=branch_mix,
        defence_objective=defence_objective,
    )
    require(report["steps"] == report["value_steps"] == 16 * (age + 1), "Optimizer reset")
    team[2:4] = [store.put(encode(model)) for model in child]
    buf = io.BytesIO()
    torch.save(dict(format=FORMAT, age=age + 1, weights=team[2:4], defence=adam), buf)
    return dict(
        team=team,
        adam=store.put(buf.getvalue()),
        adam_format=FORMAT,
        version=version + 1,
        offset=offset,
        updates=dict(defence=dict(report, anchor_export=anchor_export)),
    )
