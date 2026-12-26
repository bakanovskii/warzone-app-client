"""Fit complete defence demonstrations alongside revalidated, unassisted TRAIN wins.

The bank is specific to the current policy, value and planner. Replay its starts
with the current team before reusing it on a later generation. Training agreement
only nominates a candidate. It never replaces a free-game tournament.
"""

from .raid_continuations import MAX_REPLY
from .raid_flow.store import digest, encode, fingerprint, require
from .raid_plan_update import MAX_OFFERS


def unassisted(card, team, outcome, frames):
    """Extract the actual legal menus from a native replay with no interventions."""
    require(card["split"] == "train" and len(team) == 5, "Expected a TRAIN replay")
    require(
        outcome["stop"] == "terminal" and type(outcome["stars"]) is int and outcome["stars"] == 0,
        "Expected a completed defence win",
    )
    require(len(frames) <= MAX_REPLY, "Trace exceeds the recorded horizon")
    items = []
    for i, frame in enumerate(frames, 1):
        require(
            frame["reply"] == i and frame["played"] == frame["stock"],
            "Intervention or gap in a free win",
        )
        offers = (frame.get("plan") or {}).get("offers", [])
        if len(offers) < 2:
            continue
        actions = [o["action"] for o in offers]
        chosen = max(range(len(offers)), key=lambda j: offers[j]["logit"])
        require(
            actions[chosen] == frame["played"] and actions.count(frame["played"]) == 1,
            "Action disagrees with the native menu",
        )
        items.append(
            dict(
                menu=[o["inputs"] for o in offers],
                chosen=chosen,
                stock=chosen,
                fix=False,
                reply=i,
            )
        )
    return dict(
        split="train",
        family=card["family"],
        card=fingerprint(card),
        actor=team[:2],
        model=team[2:],
        goal=outcome,
        items=items,
    )


def _validate(games, count, model):
    require(len({g["family"] for g in games}) == len(games), "Repeated TRAIN family")
    for i, g in enumerate(games):
        require(
            g["split"] == "train"
            and g["model"] == model
            and g["goal"]["stop"] == "terminal"
            and type(g["goal"]["stars"]) is int
            and g["goal"]["stars"] == 0
            and g["items"],
            "Stale, empty or unverified TRAIN path",
        )
        previous = 0
        for item in g["items"]:
            menu = item["menu"]
            require(
                type(item["reply"]) is int
                and previous < item["reply"] <= MAX_REPLY
                and 2 <= len(menu) <= 128
                and all(len(row) == 161 for row in menu)
                and all(
                    type(item[k]) is int and 0 <= item[k] < len(menu) for k in ("chosen", "stock")
                )
                and item["fix"] is (item["stock"] != item["chosen"])
                and (i < count or not item["fix"]),
                "Invalid decision or correction in a protected win",
            )
            previous = item["reply"]


def fit(parent, model, examples, bank, *, device="cpu", steps=1024):
    """Return a diagnostic proposal, requiring exact imitation of every target path.

    Rank checkpoints by whole protected paths, breaking ties by decision errors.
    Stop early only on a perfect score. If the required corrections conflict,
    return the parent and make the failed attempt visible to the caller.
    """
    import torch

    from .raid_plan_feedback import _export, _params, _scores

    require(
        type(steps) is int and 1 <= steps <= 1024 and len(model) == 3 and examples,
        "Invalid fit request",
    )
    require(model[-1] == digest(encode(parent)), "Wrong planner weights")
    games = [*examples, *bank]
    _validate(games, len(examples), model)
    sizes = [len(g["items"]) for g in games]
    rows = [t for g in games for t in g["items"]]
    n = len(rows)
    width = max(len(t["menu"]) for t in rows)
    require(n * width <= MAX_OFFERS, "Too many menu entries")
    x = torch.zeros((n, width, 161), dtype=torch.float32)
    mask = torch.ones((n, width), dtype=torch.bool)
    for i, row in enumerate(rows):
        k = len(row["menu"])
        x[i, :k] = torch.tensor(row["menu"], dtype=torch.float32)
        mask[i, :k] = False
    require(torch.isfinite(x).all().item(), "Nonfinite inputs")
    x, mask = x.to(device).double(), mask.to(device)
    ids = torch.arange(n, device=device)
    choice = torch.tensor([t["chosen"] for t in rows], device=device)
    current = torch.tensor([t["stock"] for t in rows], device=device)
    other = mask.clone()
    other[ids, choice] = True
    params = _params(parent, device)

    def score(p):
        return _scores(p, x, parent["output_bias"][0]).masked_fill(mask, -torch.inf)

    def gap(z):
        return z[ids, choice] - z.masked_fill(other, -torch.inf).max(1).values

    original = score(params).detach()
    require(torch.equal(original.argmax(1), current), "Source no longer plays the recorded moves")
    corrections = int((current != choice).sum())
    require(corrections > 0, "No new decisions to learn")
    # An entire trajectory has one outcome. Do not assign a win to every
    # intermediate correction. Penalize the worst decision on each path.
    target = torch.where(choice == current, gap(original).clamp(0, 0.02) * 0.5, 0.03)
    opt = torch.optim.Adam(params, lr=0.0005, foreach=False)
    stops = torch.tensor(sizes, device=device).cumsum(0) - 1
    boundary = sum(sizes[: len(examples)])
    best = None
    child = parent
    report = dict(
        changed=False,
        examples=len(examples),
        protected=len(bank),
        corrections=corrections,
        target_decisions=boundary,
        protected_decisions=n - boundary,
        best_target_errors=corrections,
    )
    for step in range(1, steps + 1):
        if step in (513, 897):
            opt.param_groups[0]["lr"] = 0.00012 if step == 513 else 0.000035
        z = score(params)
        drift = (z - original).masked_fill(mask, 0).square().sum()
        deficit = (target - gap(z)).relu().square()
        worst = torch.stack([r.max() for r in deficit.split(sizes)]).sum()
        loss = deficit.sum() + worst + 1e-6 * drift
        opt.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(params, 1.0, error_if_nonfinite=True)
        opt.step()
        if step % 8 and step != steps:
            continue
        with torch.no_grad():
            predicted = score(params).argmax(1)
            errors = predicted != choice
            missed = int(errors[:boundary].sum())
            report["best_target_errors"] = min(report["best_target_errors"], missed)
            if missed:
                continue
            cumulative = errors.long().cumsum(0)[stops]
            broken = int((cumulative.diff(prepend=cumulative.new_zeros(1)) > 0).sum())
            rank = broken, int(cumulative[-1])
            if best is None or rank < best:
                child = _export(parent, params)
                require(
                    torch.equal(score(_params(child, device)).argmax(1), predicted),
                    "Export changed planner decisions",
                )
                best = rank
                report.update(changed=True, selected=step, broken_paths=broken, errors=rank[1])
            if not broken:
                break
    return child, dict(report, steps=step)
