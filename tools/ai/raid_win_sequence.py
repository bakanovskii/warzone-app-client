"""Carry a verified defence rescue across updates of the compact planner alone.

The original intervention proves that the route was playable. Later planners
may leave it earlier, so recompute every deviation and verify the whole route
in the simulator before turning it into one demonstration for raid_win_bank.
"""

from .raid_continuations import MAX_REPLY, check_course
from .raid_flow.forks import _decision
from .raid_flow.panels import score
from .raid_flow.store import fingerprint, require


def _state(frame):
    return [frame[k] for k in ("reply", "attack", "played", "after", "line_course")]


def _menu(frame):
    return (frame.get("plan") or {}).get("offers", [])


def capture(card, team, free, win, pivot):
    """Bind the unforced menu at the intervention to the winning continuation."""
    loss, before = free
    goal, frames = win
    require(card["split"] == "train" and len(team) == 5, "Expected a TRAIN team")
    require(score(loss) > 0 and score(goal) == 0, "Expected a completed rescue")
    require(type(pivot) is int and 0 <= pivot < len(frames) < MAX_REPLY, "Incomplete route")
    source, forced = _decision(before, frames, pivot)
    require(source["reply"] == pivot + 1 and forced["played"] != source["stock"], "Wrong pivot")
    check_course(source, forced)
    items = []
    for i, frame in enumerate(frames):
        require(frame["reply"] == i + 1, "Missing reply")
        require((frame["stock"] != frame["played"]) == (i == pivot), "Unexpected intervention")
        offers = _menu(source if i == pivot else frame)
        if len(offers) < 2:
            require(i != pivot, "Missing alternatives")
            continue
        actions = [o["action"] for o in offers]
        require(
            actions.count(frame["played"]) == 1
            and actions.count(frame["stock"]) == 1
            and max(offers, key=lambda o: o["logit"])["action"] == frame["stock"],
            "Inconsistent planner menu",
        )
        items.append(
            dict(
                reply=i + 1,
                actions=actions,
                menu=[o["inputs"] for o in offers],
                chosen=actions.index(frame["played"]),
            )
        )
    return dict(
        card=fingerprint(card), team=team, goal=goal, states=list(map(_state, frames)), items=items
    )


def _choices(planner, items):
    import torch

    from .raid_plan_feedback import _params, _scores

    # Native planner inputs are f32, while its scores and exported weights are f64.
    rows = [row for t in items for row in t["menu"]]
    require(rows and all(len(row) == 161 for row in rows), "Invalid planner inputs")
    with torch.no_grad():
        x = torch.tensor(rows, dtype=torch.float32).double()
        logits = _scores(_params(planner, "cpu"), x, planner["output_bias"][0])
        require(torch.isfinite(logits).all().item(), "Nonfinite planner scores")
        return [int(z.argmax()) for z in logits.split([len(t["menu"]) for t in items])]


async def replay(pool, card, team, planner, route):
    """Return one verified TRAIN example, even when several moves now need help."""
    require(card["split"] == "train" and fingerprint(card) == route["card"], "Changed TRAIN start")
    require(
        len(team) == 5 and team[:4] == route["team"][:4] and team[4] == fingerprint(planner),
        "Changed opponent, networks or planner identity",
    )
    states = route["states"]
    require(0 < len(states) < MAX_REPLY and score(route["goal"]) == 0, "Incomplete win")
    steps = ["plan_trace"] * MAX_REPLY
    items = []
    last = 0
    for t, stock in zip(route["items"], _choices(planner, route["items"]), strict=True):
        actions, chosen, reply = t["actions"], t["chosen"], t["reply"]
        require(
            type(reply) is int
            and last < reply <= len(states)
            and len(actions) == len(t["menu"]) >= 2
            and type(chosen) is int
            and 0 <= chosen < len(actions)
            and actions[chosen] == states[reply - 1][2]
            and actions.count(actions[stock]) == actions.count(actions[chosen]) == 1,
            "Invalid demonstration",
        )
        last = reply
        if stock != chosen:
            steps[reply - 1] = dict(offer=dict(stock=actions[stock], action=actions[chosen]))
        items.append(
            dict(reply=reply, menu=t["menu"], chosen=chosen, stock=stock, fix=chosen != stock)
        )
    task = dict(mode="branch", card=card, steps=steps, teacher=None)
    goal, frames = await pool.run(task, team)
    require(
        score(goal) == 0 and goal == route["goal"] and list(map(_state, frames)) == states,
        "Native route diverged",
    )
    by_reply = {x["reply"]: (x, t) for x, t in zip(items, route["items"], strict=True)}
    for i, frame in enumerate(frames, 1):
        require(frame["reply"] == i, "Missing replay frame")
        offers = _menu(frame)
        if i not in by_reply:
            require(frame["played"] == frame["stock"] and len(offers) < 2, "Unrecorded decision")
            continue
        item, target = by_reply[i]
        require(frame["stock"] == target["actions"][item["stock"]], "Native choice diverged")
        if item["fix"]:
            require(frame.get("line_offered") is True, "Unverified action")
        else:
            require(
                [o["action"] for o in offers] == target["actions"]
                and [o["inputs"] for o in offers] == item["menu"],
                "Changed native menu",
            )
    return dict(
        split="train",
        family=card["family"],
        card=route["card"],
        actor=team[:2],
        model=team[2:],
        goal=goal,
        items=items,
    )
