"""One-way transition between successive versions of the vehicle rules.

The playing defence, the student, and the confirmed roster are different.
Re-evaluate the playing copy against the original TRAIN attackers. No old
trajectory, residual, rescue label or outcome is training evidence here.
"""

import math

from ..raid_continuations import _stars
from . import defence_guard
from .decks import MANEUVER_AFTER_SHOT, VEHICLES, check_card, current_start, geometry
from .store import fingerprint, require

PREVIOUS = {VEHICLES: 5, MANEUVER_AFTER_SHOT: VEHICLES}


def prepare(store, source, last, *, balance=VEHICLES):
    """Build fresh start/attacker pairs for an offline comparison."""
    require(balance in PREVIOUS, "Unknown vehicle migration")
    memory = source.json(last["memory"])
    old = last["safety"]
    defence_guard.validate(source, old, memory)
    for k in old["defence"]:
        require(store.put(source.get(k)) == k, "Changed playing defence")
    entries = []
    for key in old["wins"] + old.get("limits", []):
        entry = source.json(key)
        check_card(entry["card"], "train", balance=PREVIOUS[balance])
        for k in entry["actor"]:
            require(store.put(source.get(k)) == k, "Changed guard attacker")
        entries.append(
            dict(card=current_start(entry["card"], balance=balance), actor=entry["actor"])
        )
    return entries


def evidence(worker, last, entries, games):
    """Bind the entire ordered panel to an exact simulator and learner."""
    require(len(entries) == len(games), "Incomplete vehicle replay")
    return dict(
        worker=worker,
        checkpoint=fingerprint(last),
        panel=fingerprint(entries),
        games=[{k: g[k] for k in ("stop", "stars", "digest")} for g in games],
    )


def _hyena_reviews(store, source, last, cards, lost):
    """Keep the original TRAIN opponents, never their pre-upgrade answers."""

    def rebuild(key):
        entry = source.json(key)
        card, actor = entry["card"], entry["actor"]
        family = card["family"]
        require(
            family in cards
            and card == source.json(cards[family])
            and isinstance(actor, list)
            and len(actor) == 2,
            "Unbound vehicle review",
        )
        for ref in actor:
            require(store.put(source.get(ref)) == ref, "Changed review attacker")
        fresh = current_start(card, balance=MANEUVER_AFTER_SHOT)
        return family, store.put_json(dict(card=fresh, actor=actor))

    # guard_replay accepts one immediate review per family. A hold that
    # failed the replay may already be queued for the same opponent.
    reviews = {store.json(k)["card"]["family"]: k for k in lost}
    for key in last.get("win_review", []):
        family, fresh = rebuild(key)
        require(reviews.setdefault(family, fresh) == fresh, "Conflicting vehicle review actors")

    # A delayed audit is independent of the immediate search, even if both
    # use the same pair. Its due date is measured in global learner updates.
    scheduled = {}
    for row in last.get("scheduled_wins", []):
        age = row["age"]
        require(
            type(age) is int and 0 <= age <= last.get("offset", 0) + last["version"],
            "Invalid win age",
        )
        family, fresh = rebuild(row["entry"])
        require(family not in scheduled, "Duplicate scheduled vehicle review")
        scheduled[family] = dict(age=age, entry=fresh)
    return list(reviews.values()), list(scheduled.values())


def transfer(store, decks, source, exclusions, last, worker, proof):
    require(decks.balance in PREVIOUS and not decks.archive, "Expected fresh vehicle decks")
    entries = prepare(store, source, last, balance=decks.balance)
    require(proof == evidence(worker, last, entries, proof["games"]), "Wrong vehicle replay")
    memory = []
    cards = {}
    for row in source.json(last["memory"]):
        card = source.json(row["card"])
        check_card(card, "train", balance=PREVIOUS[decks.balance])
        f = card["family"]
        require(
            row["family"] == f
            and exclusions.get(f) == [geometry(card["position"]), "train"]
            and f not in decks.identities
            and f not in cards
            and type(row["last"]) is int
            and row["last"] <= last["version"]
            and type(row["visits"]) is int
            and row["visits"] >= 0
            and math.isfinite(row["difficulty"]),
            "Invalid vehicle migration card",
        )
        cards[f] = row["card"]
        key = store.put_json(current_start(card, balance=decks.balance))
        memory.append(dict(row, card=key, last=row["last"] - last["version"]))
    old = last["safety"]
    safety = defence_guard.state(old["defence"])
    limits, review = [], []
    renewed = {}
    for i, (entry, game) in enumerate(zip(entries, proof["games"], strict=True)):
        stars = _stars(game)
        if stars == 0:
            key = store.put_json(entry)
            safety["wins"].append(key)
            if i < len(old["wins"]):
                renewed[old["wins"][i]] = key
        else:
            if stars in (1, 2):
                limits.append(store.put_json(dict(entry, limit=stars)))
            if i < len(old["wins"]):
                review.append(store.put_json(entry))
    if limits:
        safety["limits"] = limits[-defence_guard.LIMITS :]
    scheduled = []
    if decks.balance == MANEUVER_AFTER_SHOT:
        review, scheduled = _hyena_reviews(store, source, last, cards, review)
        # A retry must point at a reverified win. Close holes in the front
        # of the queue from the deferred tail without changing their order.
        pending = old["retry"] + old.get("deferred", [])
        due = [renewed[k] for k in pending if k in renewed]
        safety["retry"] = due[: defence_guard.RETRY]
        if len(due) > defence_guard.RETRY:
            safety["deferred"] = due[defence_guard.RETRY :]
        if "anchor_cursor" in old and safety["wins"]:
            before = old["wins"][: old["anchor_cursor"]]
            safety["anchor_cursor"] = sum(k in renewed for k in before) % len(safety["wins"])
    defence_guard.validate(store, safety, memory)
    decks.train.update(cards)
    seed = dict(memory=store.put_json(memory), safety=safety, rehearsal=[])
    if review:
        seed["win_review"] = review
    if scheduled:
        seed["scheduled_wins"] = scheduled
    return seed
