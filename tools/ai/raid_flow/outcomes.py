"""Compare one sampled teacher decision with the free TRAIN game that supplied it."""

import hashlib
import math
import re

from .. import raid_continuations as lines
from .. import raid_experience, raid_horizon, raid_search_targets
from . import native
from .store import fingerprint, require


def _choose(game):
    """Prefer early windows, then the largest visit advantage within a window."""
    roots = []
    for frame in game["frames"]:
        require(frame["stock"] == frame["played"], "Intervention in stock game")
        if "search_target" not in frame:
            continue
        _, visits, stock, _, selected, _ = raid_search_targets._teacher(frame)
        target = frame["search_target"]
        require(
            target["budget"] == native.DEFENCE_BUDGET
            and target.get("negative_limit") == native.DEFENCE_NEGATIVES,
            "Unexpected teacher search",
        )
        reply = frame["reply"]
        if reply <= lines.MAX_REPLY and selected != stock:
            window = (reply > 16) + (reply > 64)
            roots.append(((window, visits[stock] - visits[selected], reply), frame))
    return min(roots)[1] if roots else None


def _check_path(game, frame, path):
    # Native full_trace checks the length against actual plies, including the free tail.
    n = frame["reply"]
    require(n <= len(path) <= raid_horizon.MAX_REPLIES, "Missing teacher reply")
    sampled = {f["reply"]: f for f in game["frames"]}
    history = hashlib.sha256()
    for j, row in enumerate(path, 1):
        require(
            type(row["reply"]) is int and row["reply"] == j and "line_course" in row,
            "Incomplete native trace",
        )
        if j != n:
            require(
                row["played"] == row["stock"]
                and "teacher_index" not in row
                and "line_offered" not in row,
                "Additional intervention",
            )
        if j < n:
            # Only planner traces export the menu, course and root visit count.
            # Preserve the digest of the ordinary sample, including the actual moves.
            ordinary = {
                k: v for k, v in row.items() if k not in ("plan", "line_course", "simulations")
            }
            if j in sampled:
                saved = sampled[j]
                require(
                    saved["prefix"] == history.hexdigest()
                    and all(
                        saved[k] == ordinary[k]
                        for k in ("attack", "stock", "after", "inputs", "policy_inputs", "legal")
                    ),
                    "Inconsistent sampled prefix",
                )
            raid_horizon._prefix_step(history, ordinary)
    require(history.hexdigest() == frame["prefix"], "Different native prefix")
    pivot = path[n - 1]
    require(
        all(pivot[k] == frame[k] for k in ("attack", "stock", "legal", "inputs")),
        "Different native decision",
    )
    return pivot


def _offer(frame, pivot):
    """The native branch exports its chosen source index before dropping search telemetry."""
    if pivot["played"] == pivot["stock"]:
        require("teacher_index" not in pivot and "line_offered" not in pivot, "Spurious offer")
        return "no_offer"
    index = pivot.get("teacher_index")
    require(
        pivot.get("line_offered") is True and type(index) is int and 0 <= index < frame["legal"],
        "Unverified teacher offer",
    )
    target = frame["search_target"]
    ids = target["source_indices"]
    selected = target["selected_index"]
    offers = pivot["plan"]["offers"]
    sources = [o["source_index"] for o in offers]
    require(
        2 <= len(offers) <= min(128, frame["legal"])
        and all(type(i) is int and 0 <= i < frame["legal"] for i in sources)
        and len(sources) == len(set(sources)),
        "Invalid native offer indices",
    )
    for action, source in ((pivot["stock"], ids[target["stock_index"]]), (pivot["played"], index)):
        require(
            [o["action"] for o in offers if o["source_index"] == source] == [action]
            and sum(o["action"] == action for o in offers) == 1,
            "Inconsistent native offer",
        )
    # The stock observation has no planner trace. The branch alone supplies both
    # the native menu and the committed course for the intervened command.
    lines.check_course(pivot, pivot)
    if index != ids[selected]:
        return "changed_offer"
    actual, expected = pivot["policy_inputs"], target["inputs"][selected]
    if actual != expected:
        require(
            all(
                x == y
                or (type(x) is type(y) is float and math.isfinite(x) and math.nextafter(x, y) == y)
                for x, y in zip(actual, expected, strict=True)
            ),
            "Teacher policy inputs changed",
        )
        return "rounding"
    return None


def _outcome(result):
    require(
        re.fullmatch("[0-9a-f]{64}", result["digest"]) and not result.get("settled_at_stop"),
        "Invalid native outcome",
    )
    return lines._stars(result)


async def compare(pool, card, team, game):
    """Play one teacher offer with exactly the original attacker and defence."""
    family = card["family"]
    require(
        card["split"] == game["split"] == "train"
        and isinstance(family, str)
        and family.strip()
        and game["family"] == family
        and len(team) == 5
        and game["attack"] == fingerprint(team[:2])
        and game["model"] == fingerprint([native.LEAGUE, *team[2:]]),
        "Unbound TRAIN comparison",
    )
    stock = _outcome(game)
    replies = [f["reply"] for f in game["frames"]]
    require(
        type(game["plies"]) is int
        and 0 <= game["plies"] <= native.TURNS
        and replies == game["sampled_replies"] == sorted(set(replies))
        and all(type(i) is int and 1 <= i <= game["plies"] // 2 for i in replies)
        and (not replies or replies[0] == 1)
        and (replies[-1] if replies else 0) == game["plies"] // 2
        and (game["payout"] is None if stock is None else game["payout"]["stars"] == stock),
        "Invalid stock observation",
    )
    report = dict(pair=None, target=None, reply=None, stock_stars=stock, teacher_stars=None)
    frame = _choose(game)
    if frame is None:
        return dict(report, status="no_disagreement")
    reply = report["reply"] = frame["reply"]
    steps = ["plan_trace"] * lines.MAX_REPLY
    steps[reply - 1] = "teacher_offer"
    task = dict(mode="branch", card=card, steps=steps, teacher=reply, full_trace=True)
    result, path = await pool.run(task, team)
    teacher = _outcome(result)
    pivot = _check_path(game, frame, path)
    status = _offer(frame, pivot)
    if status == "no_offer":
        require(
            all(game[k] == result[k] for k in ("stop", "digest", "stars"))
            and len(path) == game["plies"] // 2
            and all(frame[k] == pivot[k] for k in ("after", "policy_inputs")),
            "Untouched game changed",
        )
    else:
        require(game["digest"] != result["digest"], "Unchanged command trace")
    if status:
        return dict(report, status=status)
    report["teacher_stars"] = teacher
    if stock is None or teacher is None:
        return dict(report, status="unsettled")
    if stock == teacher:
        return dict(report, status="tie")
    good, bad = (frame, pivot) if stock < teacher else (pivot, frame)
    values = [good.get("attack_inputs"), bad.get("attack_inputs")]
    if None in values:
        values = [None, None]
    else:
        require(values[0][125:129] == values[1][125:129], "Different payout tables")
    label = dict(
        family=family,
        split="train",
        source="direct",
        verified=True,
        via_followup=False,
        better_stars=min(stock, teacher),
        worse_stars=max(stock, teacher),
        policy_better=good["policy_inputs"],
        policy_worse=bad["policy_inputs"],
        value_better=values[0],
        value_worse=values[1],
    )
    pair = lines.training_pair(label)
    raid_experience.verified_targets([pair], {family})
    root = frame["search_target"]
    target = dict(
        family=family,
        reply=reply,
        stock_index=root["stock_index"],
        selected_index=root["selected_index"],
    )
    return dict(report, status="verified", pair=pair, target=target)
