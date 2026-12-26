"""Play every command in one native TRAIN menu against the same free attacker."""

import asyncio
import math
import random

from .. import raid_continuations as lines
from .. import raid_experience
from . import native, outcomes, path_policy
from .store import fingerprint, require


def _sample(card, team, game):
    family = card["family"]
    require(
        card["split"] == game["split"] == "train"
        and isinstance(family, str)
        and family.strip()
        and family == game["family"]
        and len(team) == 5
        and game["attack"] == fingerprint(team[:2])
        and game["model"] == fingerprint([native.LEAGUE, *team[2:]]),
        "Unbound TRAIN menu",
    )
    score = outcomes._outcome(game)
    replies = [f["reply"] for f in game["frames"]]
    require(
        type(game["plies"]) is int
        and 0 <= game["plies"] <= native.TURNS
        and replies == game["sampled_replies"] == sorted(set(replies))
        and all(type(i) is int and i > 0 for i in replies)
        and (not replies or replies[0] == 1)
        and (replies[-1] if replies else 0) == game["plies"] // 2
        and (game["payout"] is None if score is None else game["payout"]["stars"] == score)
        and all(f["stock"] == f["played"] for f in game["frames"]),
        "Invalid stock observation",
    )
    return [f for f in game["frames"] if "search_target" in f and f["reply"] <= lines.MAX_REPLY]


def _check_stock(game, result, path):
    outcomes._outcome(result)
    require(
        all(game[k] == result[k] for k in ("digest", "stars", "stop"))
        and len(path) == game["plies"] // 2,
        "Free trace changed the original game",
    )
    # Checking at the final sampled reply covers every preceding command,
    # including intervals between saved observations.
    last = game["frames"][-1]
    end = outcomes._check_path(game, last, path)
    require(
        "teacher_index" not in end
        and "line_offered" not in end
        and all(end[k] == last[k] for k in ("played", "after", "policy_inputs")),
        "Changed final stock reply",
    )


def _choose(card, candidates, path, seed, random_reply):
    eligible = [
        f
        for f in candidates
        if 2 <= len((path[f["reply"] - 1].get("plan") or {}).get("offers", [])) <= 8
    ]
    if not eligible:
        return None
    # Validate the independent searches in both arms. The random arm never
    # uses their preferences, scores, or the result of a trial branch.
    preferred = outcomes._choose(dict(frames=eligible))
    if preferred is not None and not random_reply:
        return preferred
    return random.Random(fingerprint([seed, card])).choice(eligible)


def _options(frame, pivot):
    offers = pivot["plan"]["offers"]
    actions = [o["action"] for o in offers]
    sources = [o["source_index"] for o in offers]
    require(
        len({fingerprint(a) for a in actions}) == len(offers)
        and actions.count(pivot["stock"]) == 1
        and len(set(sources)) == len(offers)
        and all(type(i) is int and 0 <= i < frame["legal"] for i in sources),
        "Ambiguous native menu",
    )
    root = frame["search_target"]
    stock = actions.index(pivot["stock"])
    require(sources[stock] == root["source_indices"][root["stock_index"]], "Wrong stock index")
    # Compact offers retain the entity features, even for commands omitted
    # by the teacher's negative sampler. Check them against actual execution.
    features = path_policy.menu(pivot)
    options = list(zip(offers, features, strict=True))
    options.insert(0, options.pop(stock))
    return options


def _rounding(actual, expected):
    """Classify a one-ULP difference only for abstention, never as an exact match."""
    if actual == expected:
        return False
    require(
        all(
            x == y or (type(x) is type(y) is float and math.nextafter(x, y) == y)
            for x, y in zip(actual, expected, strict=True)
        ),
        "Changed menu policy inputs",
    )
    return True


async def collect(pool, card, team, game, *, seed, random_reply, trace=None):
    """Test a single menu completely, keeping stock first and all other offers in order."""
    require(type(random_reply) is bool, "Invalid menu sampling mode")
    candidates = _sample(card, team, game)
    if not candidates:
        return dict(status="no_target", reply=None, menu=None)
    steps = ["plan_trace"] * lines.MAX_REPLY
    task = dict(mode="branch", card=card, steps=steps, full_trace=True, teacher=None)
    result, ordinary = trace if trace is not None else await pool.run(task, team)
    _check_stock(game, result, ordinary)
    frame = _choose(card, candidates, ordinary, seed, random_reply)
    if frame is None:
        return dict(status="no_menu", reply=None, menu=None)
    reply = frame["reply"]
    index = reply - 1
    pivot = ordinary[index]
    options = _options(frame, pivot)
    if result["stars"] is None:
        return dict(status="unsettled", reply=reply, menu=None)

    async def play(offer):
        branch = steps.copy()
        branch[index] = dict(offer=dict(stock=pivot["stock"], action=offer["action"]))
        after, path = await pool.run(dict(task, steps=branch), team)
        outcomes._outcome(after)
        current = outcomes._check_path(game, frame, path)
        require(
            all(lines.same_prefix(ordinary[i], path[i]) for i in range(index))
            and current["played"] == offer["action"]
            and current.get("line_offered") is True
            and "teacher_index" not in current,
            "Unverified native offer",
        )
        # Explicit offers export the committed course but no planner menu.
        lines.check_course(pivot, current)
        return after, current["policy_inputs"]

    alternatives = await asyncio.gather(*(play(o) for o, _ in options[1:]))
    records = [(result, pivot["policy_inputs"]), *alternatives]
    digests = [r["digest"] for r, _ in records]
    require(len(set(digests)) == len(records), "Repeated command trace")
    scores = [r["stars"] for r, _ in records]
    width = len(pivot["policy_inputs"])
    root = frame["search_target"]
    observed = dict(zip(root["source_indices"], root["inputs"], strict=True))
    rounded = False
    vectors = []
    for (_, x), (offer, expected) in zip(records, options, strict=True):
        vectors.append(tuple(raid_experience._features(dict(inputs=x), "inputs", width)))
        rounded |= _rounding(x, expected)
        if offer["source_index"] in observed:
            rounded |= _rounding(x, observed[offer["source_index"]])
    if rounded:
        return dict(status="rounding", reply=reply, menu=None)
    if None in scores:
        return dict(status="unsettled", reply=reply, menu=None)
    if len(set(scores)) == 1:
        return dict(status="tie", reply=reply, menu=None)
    native_scores = {}
    for vector, stars in zip(vectors, scores, strict=True):
        if native_scores.setdefault(vector, stars) != stars:
            return dict(status="alias", reply=reply, menu=None)
    menu = dict(
        family=card["family"],
        split="train",
        reply=reply,
        inputs=[x for _, x in records],
        scores=scores,
        actions=[o["action"] for o, _ in options],
        sources=[o["source_index"] for o, _ in options],
        digests=digests,
    )
    return dict(status="verified", reply=reply, menu=menu)
