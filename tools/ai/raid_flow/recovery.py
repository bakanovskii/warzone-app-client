"""Recheck a lost TRAIN win on the challenger's own trajectory.

The original planner can suggest a legal move, never supply its payoff. Only
the current challenger plays both sides of each one-command comparison.
"""

import asyncio
import json

from .. import raid_continuations as lines
from . import forks
from .store import require


def check_budget(budget):
    require(type(budget) is int and 0 <= budget <= 4, "Invalid recovery budget")


def choices(frames, reference, challenger, family, budget):
    """Test the first change and then consequential later disagreements."""
    import torch

    from ..raid_plan_feedback import _params, _scores

    check_budget(budget)
    require(reference["format"] == challenger["format"], "Different planner shortlists")
    moves = []
    inputs = []
    for i, frame in enumerate(frames):
        require(
            frame["reply"] == i + 1 and frame["played"] == frame["stock"],
            "Expected an unassisted defence trace",
        )
        if not forks.fork_menu(frame):
            continue
        menu = frame["plan"]["offers"]
        require(len(menu) <= min(128, frame["legal"]), "Invalid recovery menu")
        moves.append((i, len(inputs), menu))
        inputs.extend(o["inputs"] for o in menu)
    if not moves or not budget:
        return []
    # Rust evaluates f32 features in f64 and resolves ties in menu order.
    with torch.no_grad():
        x = torch.tensor(inputs, dtype=torch.float32).double()
        require(x.shape == (len(inputs), 161), "Invalid recovery features")

        def evaluate(net):
            params = _params(net, "cpu")
            return _scores(params, x, net["output_bias"][0])

        old = evaluate(reference)
        current = evaluate(challenger)
        native = torch.tensor([o["logit"] for _, _, m in moves for o in m], dtype=torch.float64)
        require(
            torch.isfinite(old).all().item()
            and torch.isfinite(current).all().item()
            and torch.allclose(current, native, atol=1e-8, rtol=1e-8),
            "Recovery trace does not match challenger",
        )

    changes = []
    for i, start, menu in moves:
        stock = frames[i]["stock"]
        require(max(menu, key=lambda o: o["logit"])["action"] == stock, "Unranked stock move")
        choice = int(old[start : start + len(menu)].argmax())
        action = menu[choice]["action"]
        if action != stock:
            changes.append((i, action))
    if not changes:
        return []
    later = sorted(
        changes[1:], key=lambda t: forks.fork_priority(frames, t[0], family), reverse=True
    )
    return [changes[0], *later[: budget - 1]]


async def replay(pool, card, team, before, frames, i, action):
    """Change one command and verify the actual prefix and the free suffix's result."""
    stock = frames[i]["stock"]
    steps = ["stock"] * i + [dict(offer=dict(stock=stock, action=action))]
    child, path = await pool.run(dict(mode="branch", card=card, steps=steps, teacher=None), team)
    require(
        len(path) == i + 1 and all(f["reply"] == j + 1 for j, f in enumerate(path)),
        "Invalid recovery path",
    )
    a, b = forks._decision(frames, path, i)
    require(b["played"] == action != stock, "Wrong recovery command")
    lines.check_course(a, b)
    row = lines._label(card["family"], a, b, before, child)
    return dict(reply=i + 1, after=child), row


async def review(store, pool, entry, defence, original, free, budget):
    """Return at most one candidate-local rescue. Never replace the free score."""
    card = entry["card"]
    check_budget(budget)
    require(
        budget
        and card["split"] == "train"
        and len(entry["actor"]) == 2
        and len(defence) == 3
        and original != defence[2]
        and lines._stars(free) in (1, 2, 3),
        "Invalid recovery request",
    )
    team = entry["actor"] + defence
    task = dict(mode="branch", card=card, steps=["plan_trace"] * lines.MAX_REPLY, teacher=None)
    before, frames = await pool.run(task, team)
    require(before == free and len(frames) <= lines.MAX_REPLY, "Changed recovery baseline")
    selected = await asyncio.to_thread(
        choices,
        frames,
        json.loads(store.get(original)),
        json.loads(store.get(defence[2])),
        card["family"],
        budget,
    )
    attempts = await asyncio.gather(
        *(replay(pool, card, team, before, frames, i, action) for i, action in selected)
    )
    record = dict(reference=original, planner=defence[2], attempts=[a for a, _ in attempts])
    for _, row in attempts:
        if row and row["better_stars"] == 0:
            record["label"] = dict(row, source="pupil", prefix=[], recovered=True, off_pivot=True)
            break
    return record
