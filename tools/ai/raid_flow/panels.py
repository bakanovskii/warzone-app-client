"""Paired scoring against fixed opponents for planner checks and tournaments."""

import asyncio

from .store import fingerprint, require


def playing_team(student):
    """Keep the learner and Adam together while testing the approved defence."""
    team = student["team"]
    require(isinstance(team, list) and len(team) == 5, "Invalid student team")
    if "safety" not in student:
        return team.copy()
    safety = student["safety"]
    require(
        isinstance(safety, dict)
        and isinstance(safety.get("defence"), list)
        and len(safety["defence"]) == 3,
        "Missing approved defence",
    )
    return team[:2] + safety["defence"]


def roster(parent, student, controls):
    return fingerprint(dict(teams=[parent, student], opponents=controls))


def score(result):
    stars = result["stars"]
    require(
        (result["stop"] == "terminal" and type(stars) is int and stars in range(4))
        or (stars is None and result["stop"] in ("turn_limit", "repetition")),
        "Invalid outcome",
    )
    return -1 if stars is None else stars


async def pair(pool, card, attack, a, b):
    # One arena process per paired opponent. Each game retains its own search.
    if a == b:
        result = await pool.run(dict(card=card, mode="match"), attack + a)
        return [score(result)] * 2
    y = await pool.run(dict(card=card, mode="match", pair=True), attack + a + b)
    require(len(y) == 2, "Incomplete native pair")
    return list(map(score, y))


def planner_decision(first, second):
    """Replicate with frozen heads. Each card includes both fixed attackers."""
    from ..raid_pair_selection import gate, instability

    require(len(first) == len(second) > 0, "Incomplete planner checks")
    combined = first + second
    reports = []
    reasons = []
    for label, rows in (("first", first), ("second", second), ("combined", combined)):
        result = gate(rows, attack=False)
        require(len(result["metrics"]) == 2, "Expected two planners")
        trial = result["metrics"][1]
        reports.append(trial)
        reasons.extend(label + "_" + reason for reason in trial["reasons"])
        # A gain against one attack can hide lost holds against the other.
        # Pool the two disjoint blocks before checking each opponent.
        if label == "combined" and min(trial["wins_by_opponent"]) < 0:
            reasons.append("combined_opponent_fewer_wins")
    flips = instability(combined, attack=False)
    if flips:
        reasons.append("unstable")
    return dict(accepted=not reasons, reasons=reasons, metrics=reports, unstable=flips)


async def defence_audit(store, pool, decks, student, controls, block):
    """Matched TUNE-only comparison. Never feed these results to selection or learning."""
    version = student["version"]
    control = student["updates"]["defence"]["control"]["weights"] + [student["team"][4]]
    trial = student["team"][2:]
    attackers = [team[:2] for team in controls]
    cards = decks.get("tune", block)
    require(
        len(attackers) == 2
        and len(control) == len(trial) == 3
        and all(c["split"] == "tune" for c in cards),
        "Invalid control audit",
    )
    key = f"audit/{block}"
    identity = fingerprint([student, attackers, block, [c["family"] for c in cards]])
    prior = store.find(key)
    if prior:
        require(prior["identity"] == identity, "Changed control audit")
        return
    results = await asyncio.gather(
        *(pair(pool, c, a, control, trial) for c in cards for a in attackers)
    )
    complete = [(x, y) for x, y in results if min(x, y) >= 0]
    delta = dict(
        pairs=len(complete),
        wins=sum((y == 0) - (x == 0) for x, y in complete),
        stars_saved=sum(x - y for x, y in complete),
        unfinished=[sum(t[i] < 0 for t in results) for i in (0, 1)],
    )
    store.record(
        key,
        dict(
            identity=identity,
            version=version,
            control=control,
            trial=trial,
            attackers=attackers,
            results=results,
            delta=delta,
        ),
    )
    print("control audit", version, block, delta, flush=True)


async def play(pool, cards, parent, student, controls):
    """Keep both opponents on the same sampling unit. Identical match requests coalesce."""
    require(len(controls) == 2 and len(parent) == len(student) == 5, "Invalid matrix")

    async def one(card):
        left, right, d1, d2 = await asyncio.gather(
            *(
                pair(pool, card, team[:2], controls[0][2:], controls[1][2:])
                for team in (parent, student)
            ),
            *(pair(pool, card, opp[:2], parent[2:], student[2:]) for opp in controls),
        )
        return [[left[j], right[j]] for j in range(2)], [d1, d2]

    pairs = await asyncio.gather(*(one(c) for c in cards))
    return dict(
        roster_id=roster(parent, student, controls),
        games=len(cards) * 2 * (2 + (parent[:2] != student[:2]) + (parent[2:] != student[2:])),
        attacks=[a for a, _ in pairs],
        defences=[d for _, d in pairs],
    )


def composition(position):
    # Ordered units, excluding the map and their coordinates.
    fields = ("id", "hp", "hp_max", "attack", "distance", "speed", "ability", "heavy")
    army = [
        [u[k] for k in fields]
        for u in position.get("units", ())
        if u["own"] and u["kind"] == "unit"
    ]
    return fingerprint(army) if army else None


def sensitivity(parts, attack):
    """Report uncertainty if attack rosters recur. No effect on the selection rule."""
    import numpy as np

    field = "attacks" if attack else "defences"
    y = np.concatenate([np.asarray(scores[field]) for scores, _ in parts])
    ids = [card["army"] for _, cards in parts for card in cards]
    keep = (y >= 0).all(axis=(1, 2))
    x = y[keep]
    sign = 1 if attack else -1
    per_card = sign * np.stack(
        [np.diff((x > 0).astype(int), axis=2), np.diff(x, axis=2)], axis=-1
    ).mean(1).reshape(len(x), 2)
    result = dict(cards=len(x), army_groups=0, by_map_se=None, by_army_se=None)
    if len(x) < 2:
        return result
    result["by_map_se"] = (per_card.std(0, ddof=1) / np.sqrt(len(x))).tolist()
    groups = {}
    for key, delta in zip(
        [k for k, take in zip(ids, keep, strict=True) if take],
        per_card - per_card.mean(0),
        strict=True,
    ):
        if key is None:
            return result
        groups[key] = groups.get(key, 0) + delta
    count = len(groups)
    result["army_groups"] = count
    if count > 1:
        result["by_army_se"] = (
            np.sqrt((np.array(list(groups.values())) ** 2).sum(0) * count / (count - 1)) / len(x)
        ).tolist()
    return result


def headers(cards, geometry):
    return [
        dict(
            family=c["family"],
            split=c["split"],
            geometry=geometry(c["position"]),
            army=composition(c["position"]),
        )
        for c in cards
    ]


async def _blocks(store, pool, decks, indices, split, prefix, start, trial, controls):
    """Overlap two independent panels, with a bounded queue and ordered commits."""
    code = roster(start, trial, controls)
    remaining = iter(indices)
    pending = {}
    parts = []

    async def evaluate(i):
        cards = decks.get(split, i)
        path = f"{prefix}{i}"
        score = store.find(path)
        if score is None:
            score = await play(pool, cards, start, trial, controls)
        require(score["roster_id"] == code, "Wrong cached panel roster")
        return path, score, headers(cards, decks.geometry)

    try:
        while True:
            while len(pending) < 2:
                i = next(remaining, None)
                if i is None:
                    break
                pending[i] = asyncio.create_task(evaluate(i))
            if not pending:
                return parts
            i = next(iter(pending))
            path, score, metadata = await pending[i]
            del pending[i]
            store.record(path, score)
            parts.append((score, metadata))
    finally:
        for task in pending.values():
            task.cancel()
        await asyncio.gather(*pending.values(), return_exceptions=True)


def _schedule(index, champ, student, controls):
    return dict(
        champion=champ,
        student=student,
        panels=[2 * index - 1, 2 * index],
        roster=roster(champ, student, controls),
    )


async def screen(store, pool, decks, index, champ, student, controls):
    from ..raid_pair_selection import select_cross

    prefix = f"screen/{index}"
    registration = store.record(prefix + "/schedule", _schedule(index, champ, student, controls))
    cached = store.find(prefix + "/decision")
    if cached:
        return cached["winner"]
    parts = await _blocks(
        store,
        pool,
        decks,
        registration["panels"],
        "tune",
        prefix + "/tune",
        champ,
        student,
        controls,
    )
    attack, defence = select_cross(*parts[0], extra=parts[1], fixed=True)
    teams = [champ, student]
    winner = teams[attack["index"]][:2] + teams[defence["index"]][2:]
    store.record(prefix + "/decision", dict(attack=attack, defence=defence, winner=winner))
    return winner


def _verify_nomination(store, decks, frozen, controls):
    """Bind both sides to their journal before any VALID game or resumed export."""
    require(frozen, "Missing frozen roster")
    start, trial = frozen["initial"], frozen["trial"]
    code = roster(start, trial, controls)
    require(frozen["roster"] == code and frozen["blocks"] == decks.blocks, "Changed frozen test")
    flags = frozen["diagnostic_sides"]
    nomination = frozen.get("nomination", "screened")
    require(nomination in ("screened", "latest"), "Unknown nomination rule")
    skip = frozen.get("skip_diagnostic_validation", False)
    zero = store.find("students/0") or {}
    require(
        type(skip) is bool
        and skip is zero.get("skip_diagnostic_validation", False)
        and (not skip or nomination == "screened"),
        "Changed validation mode",
    )
    closed = store.find("closed")
    require(
        closed and closed["version"] == frozen["version"] == frozen["through"],
        "Wrong closed version",
    )
    student = store.find(f"students/{closed['version']}")
    require(
        student
        and student["version"] == closed["version"]
        and fingerprint(student) == closed["checkpoint"] == frozen["checkpoint"],
        "Changed last checkpoint",
    )
    latest = playing_team(student)
    if nomination == "latest":
        require(frozen["screened"] is None, "Unexpected TUNE selection")
        candidate = latest
    else:
        candidate = start
        for i in range(1, (closed["version"] + 7) // 8 + 1):
            step = min(8 * i, closed["version"])
            contender = playing_team(store.find(f"students/{step}"))
            decision = store.find(f"screen/{i}/decision")
            require(
                store.find(f"screen/{i}/schedule") == _schedule(i, candidate, contender, controls)
                and decision
                and all(decision[k]["index"] in (0, 1) for k in ("attack", "defence")),
                "Changed tournament history",
            )
            sides = (candidate, contender)
            candidate = (
                sides[decision["attack"]["index"]][:2] + sides[decision["defence"]["index"]][2:]
            )
            require(candidate == decision["winner"], "Changed tournament winner")
        require(candidate == frozen["screened"], "Changed screened team")
    require(
        flags == dict(attack=start[:2] == candidate[:2], defence=start[2:] == candidate[2:])
        and frozen["diagnostic_only"] == all(flags.values()),
        "Changed nomination eligibility",
    )
    require(
        trial[:2] == (latest if flags["attack"] else candidate)[:2]
        and trial[2:] == (latest if flags["defence"] else candidate)[2:]
        and frozen["exclusions"] == fingerprint(store.find("exclusions"))
        and frozen == store.find("frozen")
        and store.find("latest/weights") == student["team"]
        and ("safety" not in student or store.find("playing/weights") == latest)
        and store.find("nominee/weights") == trial,
        "Unbound validation nominee",
    )
    if skip and frozen["diagnostic_only"]:
        require(
            candidate == start and not (store.path / "control").exists(),
            "Cannot skip an eligible or started validation",
        )
        return True
    return False


def _skipped_final(frozen):
    """Keep the original champion and all deck exclusions without claiming a score."""
    return dict(
        status="skipped",
        reason="diagnostic_only",
        attack=dict(diagnostic_only=True, promote=False, index=0),
        defence=dict(diagnostic_only=True, promote=False, index=0),
        frozen=fingerprint(frozen),
        diagnostic_only=True,
        diagnostic_sides=frozen["diagnostic_sides"],
        confirmed=frozen["initial"],
        deployment=False,
    )


def verify_final(store, decks, initial, controls):
    """Reopen only a completed, side-by-side promotion from this frozen test."""
    frozen, final = store.find("frozen"), store.find("final")
    skip = _verify_nomination(store, decks, frozen, controls)
    flags = frozen["diagnostic_sides"]
    require(
        final
        and initial == frozen["initial"]
        and final["frozen"] == fingerprint(frozen)
        and final["deployment"] is False
        and final["diagnostic_sides"] == flags
        and final["diagnostic_only"] == frozen["diagnostic_only"]
        and all(
            type(final[k]["promote"]) is bool and not (flags[k] and final[k]["promote"])
            for k in ("attack", "defence")
        ),
        "Unbound final",
    )
    if skip or final.get("status") == "skipped":
        require(
            skip and fingerprint(final) == fingerprint(_skipped_final(frozen)),
            "Invalid skipped validation",
        )
    trial = frozen["trial"]
    confirmed = (trial if final["attack"]["promote"] else initial)[:2] + (
        trial if final["defence"]["promote"] else initial
    )[2:]
    require(
        confirmed == final["confirmed"] == store.find("confirmed/weights"),
        "Changed confirmed team",
    )
    store.export(confirmed, "confirmed")
    return final


async def confirm(store, pool, decks, frozen, controls):
    if _verify_nomination(store, decks, frozen, controls):
        final = _skipped_final(frozen)
        store.export(final["confirmed"], "confirmed")
        return store.record("final", final)

    from ..raid_pair_selection import confirm_fixed

    start, trial = frozen["initial"], frozen["trial"]
    code = frozen["roster"]
    diagnostic, flags = frozen["diagnostic_only"], frozen["diagnostic_sides"]
    parts = await _blocks(
        store, pool, decks, range(1, decks.blocks + 1), "valid", "control/", start, trial, controls
    )
    attack, defence = await asyncio.to_thread(
        confirm_fixed,
        parts,
        roster_id=code,
        expected_blocks=decks.blocks,
        min_maps=1300,
        draws=15000,
        seed=191226,
    )
    for side, result in (("attack", attack), ("defence", defence)):
        result["diagnostic_only"] = flags[side]
        if flags[side]:
            result.update(promote=False, index=0)
        result["sampling"] = sensitivity(parts, side == "attack")
    confirmed = (trial if attack["promote"] else start)[:2] + (
        trial if defence["promote"] else start
    )[2:]
    # VALID is the sole authority for the next run's baseline. Commit last.
    store.export(confirmed, "confirmed")
    return store.record(
        "final",
        dict(
            attack=attack,
            defence=defence,
            frozen=fingerprint(frozen),
            diagnostic_only=diagnostic,
            diagnostic_sides=flags,
            confirmed=confirmed,
            deployment=False,
        ),
    )
