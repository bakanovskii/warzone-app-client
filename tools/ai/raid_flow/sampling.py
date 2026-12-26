"""Bound the age of actors and targets independently of the size of the archive."""

import asyncio
import random

from ..raid_experience import difficulty
from .native import LEAGUE
from .store import fingerprint, require

LOOKAHEAD = 3
REPLAY_AGE = 2
REANALYSIS_LIMIT = 8


def menu_enabled(mode, verify_defence):
    require(
        mode in ("off", "audit", "train") and (mode == "off" or not verify_defence),
        "Invalid defence menu mode or duplicate outcome supervision",
    )
    return mode != "off"


def lookahead(long_memory=False):
    """Reanalyse with the immediate parent, or use the legacy rollout pipeline."""
    require(type(long_memory) is bool, "Invalid sampling mode")
    return 1 if long_memory else LOOKAHEAD


def refresh(memory, version):
    # Revisit old states without passing their previous targets off as fresh.
    aged = [
        r
        for r in memory
        if r["last"] < version - REPLAY_AGE
        and int(fingerprint(r["family"])[:8], 16) % LOOKAHEAD == version % LOOKAHEAD
    ]
    hard = sorted(
        aged, key=lambda r: (-r["difficulty"] / (1 + r["visits"]), r["last"], r["family"])
    )[:2]
    rest = sorted(
        (r for r in aged if r not in hard), key=lambda r: (r["visits"], r["last"], r["family"])
    )
    return hard + rest[:2]


def _recent_holds(store, snapshot, cards, *, complete=False):
    """Use a settled TRAIN hold to choose a starting pair, never as the new label."""
    source = snapshot
    if source["version"] % 2 and not source.get("guard_check"):
        source = store.find(f"students/{snapshot['version'] - 1}")
        if snapshot["version"] == 1 and not (
            source and (source.get("guard_check") or source.get("recent_holds"))
        ):
            return {}
        require(
            source
            and source["version"] == snapshot["version"] - 1
            and fingerprint(source) == snapshot["parent"],
            "Unbound previous guard",
        )
    if source.get("recent_holds"):
        require(source["version"] == 0 and not source.get("guard_check"), "Ambiguous guard source")
        # A previous series stopped between two guard checks. These are
        # starting pairs only, never evidence about the new defence.
        held = store.json(source["recent_holds"])
        candidates = {}
        for family, entry in held.items():
            if not complete and family not in cards:
                continue
            actor = entry["actor"]
            require(
                family in cards
                and cards[family]["card"] == entry["card"]
                and isinstance(actor, list)
                and len(actor) == 2,
                "Invalid inherited hold",
            )
            candidates[family] = actor
        return candidates
    if not source.get("guard_check"):
        return {}
    guard = store.json(source["guard_check"])
    panel = store.json(guard["panel"])
    check = guard["baseline"]
    require(
        source["team"][2:] == guard["core"]
        and check["identity"] == fingerprint([panel, guard["incumbent"], guard["core"]]),
        "Unbound guard holds",
    )
    candidates = {}
    for entry in panel:
        card, actor = entry["card"], entry["actor"]
        family = card["family"]
        if (complete or family in cards) and check["after"][family] == 0:
            require(
                family in cards
                and type(check["after"][family]) is int
                and card["split"] == "train"
                and card == store.json(cards[family]["card"])
                and isinstance(actor, list)
                and len(actor) == 2
                and family not in candidates,
                "Invalid held position",
            )
            candidates[family] = actor
    return candidates


def inherit_holds(store, previous, last, memory):
    """Keep only settled TRAIN holds from the odd checkpoint's committed parent."""
    cards = {r["family"]: r for r in memory}
    pairs = _recent_holds(previous, last, cards, complete=True)
    if not pairs:
        return {}
    held = {}
    for family, actor in pairs.items():
        for key in actor:
            require(store.put(previous.get(key)) == key, "Changed hold attacker")
        held[family] = dict(card=cards[family]["card"], actor=actor)
    return dict(recent_holds=store.put_json(held))


def long_refresh(store, memory, snapshot, version, budget):
    """Choose starts for fresh simulations with the current student.

    Recoveries keep the attacker from the actual lost game. With a full
    budget, reserve half for the wider archive even during a backlog.
    """
    require(0 <= budget <= REANALYSIS_LIMIT, "Invalid reanalysis budget")
    index = {r["family"]: r for r in memory}
    require(len(index) == len(memory), "Repeated family in replay")
    chosen = {}
    pending = set()

    def oldest(f):
        return index[f]["last"], index[f]["visits"], f

    def bound(keys):
        candidates = {}
        for key in keys:
            entry = store.json(key)
            card = entry["card"]
            f = card["family"]
            require(
                f in index
                and card["split"] == "train"
                and card == store.json(index[f]["card"])
                and isinstance(entry["actor"], list)
                and len(entry["actor"]) == 2,
                "Unbound reanalysis start",
            )
            if f not in pending:
                candidates.setdefault(f, entry["actor"])
        # A deferred loss must not consume an ordinary slot against the
        # wrong attacker and get moved to the back of the recovery queue.
        pending.update(candidates)
        return candidates

    def protect(candidates, source, limit):
        for f in sorted(candidates, key=oldest)[: max(0, limit - len(chosen))]:
            chosen[f] = (candidates[f], source)

    quota = min(budget, REANALYSIS_LIMIT // 2)
    safety = snapshot.get("safety", {})
    age = snapshot.get("offset", 0) + version
    protect(bound(safety.get("retry", [])), "lost", min(2, quota))
    # A deferred loss still owns its attacker and cannot use an archive slot.
    bound(safety.get("deferred", []))
    reviews = bound(snapshot.get("win_review", []))
    scheduled = bound(r["entry"] for r in snapshot.get("scheduled_wins", []))
    # A persistent backlog of ordinary reviews used to exclude scheduled wins
    # from both protected and generic replay. Keep a slot for each after losses.
    free = quota - len(chosen)
    reserve = bool(scheduled) and (free >= 2 or (free == 1 and (not reviews or age % 2 == 0)))
    protect(reviews, "review", quota - int(reserve))
    protect(scheduled, "scheduled", quota)
    aged = [f for f, r in index.items() if f not in pending and r["last"] < version - REPLAY_AGE]

    def take(families, reason, slots):
        for f in families:
            if not slots or len(chosen) >= budget:
                break
            if f not in chosen:
                chosen[f] = (None, reason)
                slots -= 1

    def difficulty_order(f):
        r = index[f]
        return -r["difficulty"] / (1 + r["visits"]), oldest(f)

    remaining = budget - len(chosen)
    watched = [f for f in aged if index[f].get("watch")]
    # Small TRAIN blocks leave only one to three generic slots. Schedule
    # fractional quotas across updates instead of rounding them down forever.
    watch_slots = age * remaining // 4 - (age - 1) * remaining // 4
    if watch_slots and snapshot.get("guard_replay"):
        # The watch bit alone cannot identify the opponent. Give at most one
        # slot to a recent raw learner hold outside the urgent queues.
        held = _recent_holds(store, snapshot, {f: index[f] for f in aged})
        if held:
            protect(held, "prior_win", len(chosen) + 1)
            watch_slots -= 1
    take(sorted(watched, key=oldest), "prior_win", watch_slots)
    left = budget - len(chosen)
    hard_slots = left // 2
    if left == 1:
        hard_slots = int(age % 4 in (1, 2))
    take(sorted(aged, key=difficulty_order), "hard", hard_slots)
    take(sorted(aged, key=oldest), "oldest", budget - len(chosen))
    return [(index[f], actor, reason) for f, (actor, reason) in chosen.items()]


def memory_after(memory, records, step):
    index = {r["family"]: r for r in memory}
    require(len(index) == len(memory), "Repeated family in replay")
    for row in records:
        f = row["family"]
        old = index.get(f)
        require(
            bool(old) == row["refresh"]
            and (not old or (old["card"] == row["card"] and old["last"] < step)),
            "Unregistered or duplicate refresh",
        )
        index[f] = dict(
            family=f,
            card=row["card"],
            last=step,
            visits=old["visits"] + 1 if old else 0,
            difficulty=row["difficulty"],
        )
        if row.get("watch") or (old and old.get("watch")):
            # Only a scheduling hint. A past win must never become a training label.
            index[f]["watch"] = True
    return list(index.values())


def paired_opponents(cards, panel, team, actors):
    """Keep the depth-specific roster. Swap one pair to expose alternative opponents."""
    starts = {e["card"]["family"]: e["actor"] for e in panel}
    require(
        len(starts) == len(cards) == len(panel)
        and {fingerprint(e["card"]) for e in panel} == {fingerprint(c) for c in cards}
        and all(a == team[:2] or a in actors for a in starts.values()),
        "Invalid planner opponents",
    )
    external = [f for f, a in starts.items() if a != team[:2]]
    if len(external) >= 2:
        first = external[0]
        for other in external[1:]:
            if starts[first] != starts[other]:
                starts[first], starts[other] = starts[other], starts[first]
                break
    # Keep self-play together to reuse joint attack/defence simulations.
    cards.sort(key=lambda c: starts[c["family"]] != team[:2])
    return starts


def defence_schedule(store, snapshot, initial, controls, count):
    """Draw TRAIN defences by weight identity, independent of the promotion decision."""
    version = snapshot["version"]
    age = snapshot.get("offset", 0) + version
    latest = snapshot["team"][2:]
    approved = snapshot["safety"]["defence"]
    groups = {}
    seen = set()

    def add(role, weights):
        require(isinstance(weights, list) and len(weights) == 3, "Incomplete league defence")
        key = tuple(weights)
        if key not in seen:
            groups.setdefault(role, []).append(weights)
            seen.add(key)

    add("latest", latest)
    add("approved", approved)
    for team in [initial, *controls]:
        add("control", team[2:])
    # Follow committed ancestors only. Do not mix sibling experiments or
    # assume that a previous series kept all intermediate weights.
    student = snapshot
    for i in range(version - 1, max(-1, version - 9), -1):
        previous = store.find(f"students/{i}")
        require(
            previous and previous["version"] == i and fingerprint(previous) == student["parent"],
            "Broken league history",
        )
        add("history", previous["team"][2:])
        student = previous

    # One cycle targets 40/30/20/10. Rotate the partial cycle for small
    # batches and shuffle independently of difficulty and recovery priority.
    cycle = (
        "latest",
        "approved",
        "history",
        "latest",
        "approved",
        "control",
        "latest",
        "history",
        "approved",
        "latest",
    )
    rng = random.Random(270000 + age)
    for choices in groups.values():
        rng.shuffle(choices)
    draw = []
    offsets = {role: 0 for role in groups}
    for j in range(count):
        role = cycle[(age + j) % len(cycle)]
        if role not in groups:
            # At startup there may be no history, or the checkpoint may be
            # both latest and approved. Do not give aliases an extra vote.
            role = min(groups, key=lambda k: (offsets[k], k == "latest"))
        choices = groups[role]
        draw.append((role, choices[offsets[role] % len(choices)]))
        offsets[role] += 1
    rng.shuffle(draw)
    return draw


async def collect(
    store,
    pool,
    decks,
    i,
    snapshot,
    initial,
    controls,
    actors,
    *,
    long_memory=False,
    panel=None,
    training_league=False,
    surprise_defence=False,
    verify_defence=False,
    protect_update=False,
    defence_menus="off",
    stock_trace=False,
):
    """Send independent pairs to the cluster; workers have no learner write access."""
    require(snapshot["version"] == max(0, i - lookahead(long_memory)), "Stale actor")
    tag = f"samples/{i}"
    pin = fingerprint(snapshot)
    require(panel is None or long_memory, "Unexpected discovery panel")
    require(type(surprise_defence) is bool, "Invalid defence search mode")
    extra = {"surprise_defence": True} if surprise_defence else {}
    checks = dict(verify_defence=verify_defence, protect_update=protect_update)
    menus = menu_enabled(defence_menus, verify_defence)
    require(type(stock_trace) is bool and (not stock_trace or menus), "Stock trace needs menus")
    require(
        all(type(v) is bool for v in checks.values())
        and (not (menus or any(checks.values())) or long_memory),
        "Defence checks require current actors",
    )
    require(not training_league or (long_memory and "safety" in snapshot), "Missing league parent")
    pairings = fingerprint(panel) if panel is not None else None
    league = fingerprint([initial, controls, actors]) if training_league else None
    existing = store.find(tag)
    if existing:
        require(existing["snapshot"] == pin, "Changed collection parent")
        require(existing.get("stock_trace", False) is stock_trace, "Changed stock trace mode")
        require(existing.get("long_memory", False) is long_memory, "Changed sampling mode")
        require(existing.get("pairings") == pairings, "Changed discovery panel")
        require(existing.get("training_league") == league, "Changed training league")
        require(existing.get("defence_menus", "off") == defence_menus, "Changed defence menu mode")
        for key, enabled in checks.items():
            require(existing.get(key, False) is enabled, "Changed defence checks")
        require(
            existing.get("surprise_defence", False) is surprise_defence,
            "Changed defence search mode",
        )
        return existing["records"]
    team = snapshot["team"]
    memory = store.json(snapshot["memory"])
    cards = list(decks.get("train", i))
    n = len(cards)
    age = i + snapshot.get("offset", 0) if long_memory else i
    random.Random(190000 + age).shuffle(cards)
    opponents = paired_opponents(cards, panel, team, actors) if panel is not None else {}
    defence_peer = team[2:]
    repeats = {}
    if long_memory:
        defence_peer = snapshot.get("safety", {}).get("defence", defence_peer)
        require(
            isinstance(defence_peer, list) and len(defence_peer) == 3, "Incomplete defence peer"
        )
        for old, actor, reason in long_refresh(
            store, memory, snapshot, i, min(n, REANALYSIS_LIMIT)
        ):
            card = store.json(old["card"])
            require(card["family"] == old["family"], "Substituted reanalysis card")
            repeats[old["family"]] = actor, reason
            cards.append(card)
        require(
            len({c["family"] for c in cards}) == len(cards)
            and all(c["family"] in decks.train and c["split"] == "train" for c in cards),
            "Repeated or non-training start",
        )
    else:
        cards.extend(store.json(t["card"]) for t in refresh(memory, i))
    schedule = (
        defence_schedule(store, snapshot, initial, controls, len(cards)) if training_league else []
    )
    # Balance random and disagreement-first decisions separately on fresh and
    # revisited cards, without coupling to the attacker's search depth.
    random_cards = set()
    if menus:
        for group in (cards[:n], cards[n:]):
            ordered = sorted(group, key=lambda c: fingerprint([age, "menu", c["family"]]))
            random_cards.update(c["family"] for c in ordered[age % 2 :: 2])

    async def sample(j, card):
        f = card["family"]
        require(f in decks.train and card["split"] == "train", "Invalid rollout family")
        # Fixed population plus the advancing peer, independently of tournament outcomes.
        challenger, origin = repeats.get(f, (None, "fresh"))
        a, d = challenger or team[:2], defence_peer
        if n // 2 <= j < n:
            if not opponents:
                a = actors[((age - 1) * (n - n // 2) + j - n // 2) % len(actors)]
            d = [initial, *controls][(j + age) % 3][2:]
        a = opponents.get(f, a)
        if training_league:
            _, d = schedule[j]
        attack_team, defence_team = team[:2] + d, a + team[2:]
        seed = 191226 + age
        deep = j >= n or (j + age) % 2 == 0
        query = dict(card=card, seed=seed, **extra)
        if stock_trace:
            query["stock_trace"] = True
        joint = attack_team == defence_team
        if joint:
            observed = await pool.run(dict(mode="joint", deep=deep, **query), attack_team)
        else:
            attack, observed = await asyncio.gather(
                pool.run(dict(mode="attack", card=card, seed=seed, deep=deep), attack_team),
                pool.run(dict(mode="defence", **query), defence_team),
            )
        defence, trace = observed if stock_trace else (observed, None)
        if stock_trace:
            require("command_costs" in defence, "Arena lacks stock trace command costs")
        if joint:
            attack = defence
        for game, weights in ((attack, attack_team), (defence, defence_team)):
            require(
                game["family"] == f
                and game["attack"] == fingerprint(weights[:2])
                and game["model"] == fingerprint([LEAGUE, *weights[2:]]),
                "Wrong trajectory or controller",
            )
        if surprise_defence:
            teacher = defence.get("defence_teacher")
            require(
                isinstance(teacher, dict) and teacher.get("verified") in (0, 1),
                "Missing defence reanalysis",
            )
        shard = dict(
            attack=attack,
            defence=defence,
            attack_value=attack_team[3],
            defence_value=defence_team[3],
        )
        result = dict(
            family=f,
            card=store.put_json(card),
            row=store.put_json(shard),
            refresh=j >= n,
            difficulty=difficulty(attack, defence),
            step=i,
            actor_version=snapshot["version"],
        )
        if long_memory:
            result.update(origin=origin, watch=challenger is not None or defence["stars"] == 0)
        if training_league:
            result.update(defence_source=schedule[j][0], joint=attack_team == defence_team)
        if verify_defence or protect_update or menus:
            # The opponent of this particular defender can be an archived
            # attacker, and need not be the one in the planner's fresh panel.
            result["defence_actor"] = a
        if verify_defence:
            from .outcomes import compare

            proof = await compare(pool, card, defence_team, defence)
            # Bind even abstentions to this exact trajectory, including its
            # two controllers, before the result enters the immutable journal.
            result["outcome_test"] = store.put_json(
                dict(proof, card=result["card"], row=result["row"])
            )
        if menus:
            from .menu_search import collect as search

            proof = await search(
                pool,
                card,
                defence_team,
                defence,
                seed=seed,
                random_reply=f in random_cards,
                **({"trace": trace} if stock_trace else {}),
            )
            result["outcome_test"] = store.put_json(
                dict(proof, card=result["card"], row=result["row"], random_reply=f in random_cards)
            )
        return result

    results = await asyncio.gather(*(sample(j, c) for j, c in enumerate(cards)))
    block = dict(snapshot=pin, records=results, **extra)
    block.update({k: True for k, v in checks.items() if v})
    if stock_trace:
        block["stock_trace"] = True
    if menus:
        block["defence_menus"] = defence_menus
    if long_memory:
        block["long_memory"] = True
    if pairings is not None:
        block["pairings"] = pairings
    if training_league:
        block["training_league"] = league
    store.record(tag, block)
    return results


def _rotate(base, records):
    """Keep the full forward probe, then leave out a different third each time."""
    batches = [base]
    fresh = [i for i, r in enumerate(records) if not r["refresh"]]
    repeated = [i for i, r in enumerate(records) if r["refresh"]]
    if len(fresh) < 3:
        return [base.copy() for _ in range(4)]

    # Policy and value normalize independently by family. A game with no
    # decision can still have a value target, a timeout can still have roots.
    channels = [
        set(range(len(base))),
        {i for i, row in enumerate(base) if row["attack"].get("roots")},
        {
            i
            for i, row in enumerate(base)
            if any(
                len((f.get("search_target") or {}).get("visits", [])) > 1
                for f in row["defence"]["frames"]
            )
        },
    ]
    for side in ("attack", "defence"):
        channels.append(
            {i for i, row in enumerate(base) if row[side]["frames"] and row[side]["payout"]}
        )
    groups = [(c.intersection(fresh), c.intersection(repeated)) for c in channels if c]
    for k in range(3):
        omit = set(fresh[k::3])
        for new, _ in groups:
            if new and new <= omit:
                omit.remove(min(new))
        # Reanalysis is priority ordered. Keep the highest priority examples
        # when rounding, and never reduce the replay share of any objective.
        for i in reversed(repeated[k::3]):
            trial = omit | {i}
            if all(
                old - trial and len(old & trial) * len(new) <= len(new & trial) * len(old)
                for new, old in groups
                if i in old
            ):
                omit = trial
        batches.append([row for i, row in enumerate(base) if i not in omit])
    return batches


def slices(store, records, step, allowed, *, long_memory=False):
    """Build four batches with either recomputed targets or legacy recent replay."""
    fresh = {r["family"]: r for r in records}
    require(
        len(fresh) == len(records)
        and all(f in allowed and r["step"] == step for f, r in fresh.items()),
        "Duplicate or non-training start",
    )
    if long_memory:
        require(
            all(r["actor_version"] == step - 1 for r in records),
            "Stale reanalysis target",
        )
    # In long-memory mode, the replay budget is spent on native reanalysis
    # during collection. Mixing old labels back in here would undo that work.
    replay_age = 0 if long_memory else REPLAY_AGE
    replay = {}
    for i in range(step - 1, max(0, step - 1 - replay_age), -1):
        block = store.find(f"samples/{i}")
        for r in block["records"]:
            f = r["family"]
            require(
                r["step"] == i
                and f in allowed
                and 0 <= step - 1 - r["actor_version"] < LOOKAHEAD + REPLAY_AGE,
                "Replay outside permitted history",
            )
            if f not in fresh:
                replay.setdefault(f, r)

    def load(r):
        row = store.json(r["row"])
        require(
            "verified_menu" not in row["defence"]
            and all(
                row[s]["family"] == r["family"] and row[s]["split"] == "train"
                for s in ("attack", "defence")
            ),
            "Substituted replay record",
        )
        return row

    base = [load(r) for r in records]
    if long_memory:
        return _rotate(base, records)
    old = sorted(replay.values(), key=lambda r: (-r["difficulty"], r["family"]))
    return [base + [load(r) for r in old[k::4]] for k in range(4)]
