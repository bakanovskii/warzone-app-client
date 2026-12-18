"""Generate controlled attack pairs by changing one command within a frozen native policy."""

import json
import math
from array import array
from collections import Counter, defaultdict
from hashlib import sha256

NEGATIVES = 3
MAX_PHASE_SAMPLES = 6


def _phase_plies(length, samples, family, seed, *, opening_turns=None):
    """Cover both ends, with the remaining strata spanning every turn between them."""
    turns = (length + 1) // 2
    count = min(turns, samples)
    plies = []
    if count > 2:
        edge = min(8, turns // count)
        middle = turns - 2 * edge
        cuts = [0, *(edge + i * middle // (count - 2) for i in range(count - 1)), turns]
    else:
        cuts = [i * turns // count for i in range(count)] + [turns]
    if opening_turns is not None:
        if samples != 6 or type(opening_turns) is not int or opening_turns < 32:
            raise ValueError("Opening focus requires six samples and at least 32 turns")
        # Narrow the first four strata only in long games. Keep the final
        # stratum and cover the entire remaining middle with the fifth.
        if count == 6 and opening_turns < cuts[4]:
            cuts = [0, *(i * opening_turns // 4 for i in range(1, 5)), turns - edge, turns]
    for i, (lo, hi) in enumerate(zip(cuts[:-1], cuts[1:], strict=True)):
        key = json.dumps([family, seed, i], sort_keys=True).encode()
        offset = int.from_bytes(sha256(key).digest(), "big") % (hi - lo)
        plies.append(2 * (lo + offset) + 1)
    return plies


def _alternative(step):
    """Choose one strongest challenger, breaking visit ties without order bias."""
    options = [i for i in range(len(step["actions"])) if i != step["chosen"]]
    best = max(step["visits"][i] for i in options)
    return min(
        (i for i in options if step["visits"][i] == best), key=lambda i: _priority(step, i, "probe")
    )


def _intent(action, features):
    """Tactical role and destination, using only the pre-action v9 menu."""
    if isinstance(action, str):
        return action, None
    ((kind, command),) = action.items()
    # ArchivedAttackContext in lab/policy.rs. A shot and a charge on the
    # same target can lead to the same volley. Changing actor alone is weak.
    if kind in ("shot", "charge"):
        return ("structure" if features[111] else "other_target"), command["target"]
    if kind == "move":
        role = "approach" if features[113] < features[112] else "reposition"
        return role, command["actor"]
    raise ValueError("Unknown native attack action")


def _diverse(step):
    """Contrast tactical roles among search-supported, distinguishable continuations."""
    chosen = step["chosen"]
    actions, inputs, visits = step["actions"], step["inputs"], step["visits"]
    base = _intent(actions[chosen], inputs[chosen])
    anchor = array("f", inputs[chosen])
    alternatives = [
        i
        for i, action in enumerate(actions)
        if i != chosen and action not in ("hold", "finish") and array("f", inputs[i]) != anchor
    ]
    if not alternatives:
        return _alternative(step)
    # Do not reward random unvisited moves simply for being different. Use
    # them only if there are no distinct continuations supported by search.
    options = [i for i in alternatives if visits[i]] or alternatives

    def rank(i):
        intent = _intent(actions[i], inputs[i])
        return intent[0] == base[0], intent == base, -visits[i], _priority(step, i, "probe")

    return min(options, key=rank)


def _priority(step, index, domain):
    """Reproducible, command-order independent tie breaking at a native position."""
    data = [domain, step["state_digest"], step["actions"][index]]
    return sha256(json.dumps(data, sort_keys=True, separators=(",", ":")).encode()).digest()


def _search_target(step, alt, budget):
    # Keep both played commands even when unvisited. Only other zero-visit
    # commands are sampled. Their inclusion probability is recovered from legal.
    visits = step["visits"]
    required = {step["chosen"], alt}
    keep = [i for i, n in enumerate(visits) if n or i in required]
    others = [i for i, n in enumerate(visits) if not n and i not in required]
    others.sort(key=lambda i: _priority(step, i, "search"))
    indices = sorted(keep + others[:NEGATIVES])
    return dict(
        ply=step["ply"],
        state_digest=step["state_digest"],
        legal=len(visits),
        budget=budget,
        **{k: [step[k][i] for i in indices] for k in ("actions", "visits", "inputs")},
    )


def _prefix(trace, length):
    prefix = []
    if len(trace) < length:
        raise ValueError("Missing attack prefix")
    for ply, m in enumerate(trace[:length], 1):
        if m["ply"] != ply or m["side"] != ("attack" if ply % 2 else "defence"):
            raise ValueError("Noncontiguous trace")
        prefix.append(m["action"])
    return prefix


def run(
    job,
    arena,
    *,
    plies=None,
    phase_samples=None,
    opening_turns=None,
    budget=32,
    turns=640,
    compare_finish=False,
    extra_finish=False,
    search_targets=False,
    repetition_visits=3,
    probe_policy="visits",
):
    """Audit fixed plies, or sample the actual duration of a frozen pilot game.

    Phase sampling observes only the command count for timing. The challenger
    is chosen from the pre-action menu before comparing any outcomes. The native exporter
    retains full menus only at the selected roots and hashes the entire prefix.
    With extra_finish, collect the immediate payout as a separate comparison
    without altering the two played actions or the search sampling weights.
    The probe policy affects only the forced action, not the frozen continuation.
    """
    if opening_turns is not None and phase_samples != 6:
        raise ValueError("Opening focus needs six phase samples")
    if probe_policy not in ("visits", "diverse"):
        raise ValueError("Unknown attack probe policy")
    if type(extra_finish) is not bool or (extra_finish and compare_finish):
        raise ValueError("Use either extra_finish or compare_finish")
    if job["split"] not in ("train", "valid"):
        raise ValueError("Closed attack panel")
    if type(turns) is not int or turns < 2:
        raise ValueError("Invalid attack turn limit")
    name = job["defender"]
    if not job["continuation"] or type(budget) is not int or budget < 1:
        raise ValueError("Missing continuation or attack budget")
    policy = "archived_attack"
    settings = dict(archived_budget=budget, repetition_challenges=0)
    if type(repetition_visits) is not int or not 3 <= repetition_visits <= 12:
        raise ValueError("Expected 3..12 repetition visits")
    if repetition_visits > 3:
        settings["repetition_visits"] = repetition_visits
    continuation = sha256(
        json.dumps([job["continuation"], name, settings, turns], sort_keys=True).encode()
    ).hexdigest()
    request = dict(settings, attackers=[policy], defenders=[name])
    if phase_samples is not None:
        if (
            type(phase_samples) is not int
            or not 1 <= phase_samples <= MAX_PHASE_SAMPLES
            or plies is not None
            or compare_finish
        ):
            raise ValueError("Expected 1..6 phase samples without fixed plies or forced finish")
        request["digest_commands"] = True
        (pilot,) = arena(turns, [dict(request)])
        length = pilot["opponents"][policy][name]["plies"]
        if type(length) is not int or not 0 <= length <= turns:
            raise ValueError("Invalid pilot length")
        if pilot["raid"] != job.get("raid", pilot["raid"]):
            raise ValueError("Changed attack start")
        if not length:
            return None
        plies = _phase_plies(
            length,
            phase_samples,
            job["family"],
            job.get("phase_seed", 0),
            opening_turns=opening_turns,
        )
        request["attack_trajectory_plies"] = plies
        horizon = turns
        finish_plies = set()
    else:
        if (
            not plies
            or len(set(plies)) != len(plies)
            or any(type(p) is not int or p < 1 or p % 2 != 1 or p >= turns for p in plies)
        ):
            raise ValueError("Expected distinct one-based attack plies")
        finish_plies = (
            set(plies if compare_finish else ())
            if isinstance(compare_finish, bool)
            else set(compare_finish)
        )
        if not finish_plies.issubset(plies):
            raise ValueError("Finish comparisons require a sampled ply")
        horizon = max(plies) + 1
    request.update(full_attack_trajectory=True, attack_trajectory_reference=name)
    (export,) = arena(horizon, [request])
    roots = export["attack_trajectories"][policy]
    if phase_samples is not None and (
        export["raid"] != pilot["raid"]
        or export["command_digests"][policy][name] != pilot["command_digests"][policy][name]
        or [step["ply"] + 1 for step in roots] != plies
    ):
        raise ValueError("Changed pilot trajectory or missing sparse attack roots")
    chosen = {}
    probes = []
    for step in roots:
        ply = step["ply"] + 1
        if ply not in plies:
            continue
        moves = step["actions"]
        if (
            ply in chosen
            or len(moves) != len(step["visits"])
            or len(moves) != len(step["inputs"])
            or type(step["chosen"]) is not int
            or not 0 <= step["chosen"] < len(moves)
            or any(type(n) is not int or n < 0 for n in step["visits"])
        ):
            raise ValueError("Invalid native attack root")
        if len(moves) < 2:
            continue
        if sum(step["visits"]) != budget:
            raise ValueError("Native attack visit count disagrees with budget")
        alt = _diverse(step) if probe_policy == "diverse" else _alternative(step)
        if ply in finish_plies and "finish" in moves and moves[step["chosen"]] != "finish":
            alt = moves.index("finish")
        probes.append(dict(ply=ply, action=moves[alt]))
        chosen[ply] = (step, alt)
        if (
            extra_finish
            and "finish" in moves
            and "finish" not in (moves[step["chosen"]], moves[alt])
        ):
            probes.append(dict(ply=ply, action="finish"))
    if not probes:
        return None
    (result,) = arena(
        turns,
        [
            dict(
                settings,
                audit=dict(
                    candidate=name,
                    reference=name,
                    attacker=policy,
                    trace=True,
                    attack_probes=probes,
                ),
            )
        ],
    )
    if export["raid"] != result["raid"] or export["raid"] != job.get("raid", export["raid"]):
        raise ValueError("Changed attack start")
    audit = result["audit"]
    trace = audit["moves"]["candidate"]
    if phase_samples is not None and len(trace) != length:
        raise ValueError("Changed attack pilot length")
    if audit["candidate"]["payout"] != audit["reference"]["payout"]:
        raise ValueError("Changed reference payout")
    for step in roots:
        ply = step["ply"] + 1
        if ply <= max(chosen) and trace[ply - 1]["action"] != step["actions"][step["chosen"]]:
            raise ValueError("Changed native attack prefix")
    row = dict(
        family=job["family"],
        split=job["split"],
        defender=name,
        probe_policy=probe_policy,
        changed_plies=[step["ply"] for step, alt in chosen.values() if alt != _alternative(step)],
        attack_trajectories={},
        opponents={},
    )
    if search_targets:
        row["search_targets"] = []
        row["endings"] = {}
    for key in ("attack", "attack_sha256", "defence_sha256", "layout_digest"):
        if key in job:
            row[key] = job[key]
    for request, fork in zip(probes, audit["attacker_replacements"], strict=True):
        ply = request["ply"]
        step, alt = chosen[ply]
        additional = request["action"] != step["actions"][alt]
        expected = "finish" if additional else step["actions"][alt]
        before = _prefix(trace, ply)
        after = _prefix(fork["moves"], ply)
        if (
            request != fork["probe"]
            or before[:-1] != after[:-1]
            or after[-1] != expected
            or before[-1] == after[-1]
        ):
            raise ValueError("Attack probe changed the prefix or missed the requested command")
        if additional:
            settlement = fork["settlement"]
            if (
                len(fork["moves"]) != ply
                or settlement.get("plies") != ply
                or settlement.get("termination") != "terminal"
                or settlement.get("payout") is None
                or settlement.get("settled_at_stop") is not None
            ):
                raise ValueError("Exit probe must settle immediately")
            row.setdefault("finish_pairs", []).append(
                dict(
                    anchor=f"ply{ply}-action{step['chosen']}",
                    ply=step["ply"],
                    state_digest=step["state_digest"],
                    continuation_digest=continuation,
                    inputs=step["inputs"][step["actions"].index("finish")],
                    outcome=settlement,
                )
            )
            continue
        if search_targets:
            row["search_targets"].append(_search_target(step, alt, budget))
            for idx, moves in ((step["chosen"], trace), (alt, fork["moves"])):
                row["endings"][f"ply{ply}-action{idx}"] = moves[-1]["action"]
        for idx, outcome in ((step["chosen"], audit["candidate"]), (alt, fork["settlement"])):
            profile = f"ply{ply}-action{idx}"
            row["attack_trajectories"][profile] = [
                dict(step, chosen=idx, continuation_digest=continuation)
            ]
            row["opponents"][profile] = {name: outcome}
    return row


def probe_metrics(rows, seconds=None):
    """Measure useful pairs before adding optional immediate exits.

    Rate denominators are probed roots, visits at those roots and (optionally)
    elapsed wall time. Root visits do not include the cost of continuations.
    """
    counts = Counter(
        pairs=0,
        changed_probe=0,
        different_group=0,
        different_role=0,
        root_visits=0,
        win_flips=0,
        star_flips=0,
        ties=0,
        unresolved=0,
        identical_features=0,
    )
    wins, families = set(), set()
    for row in rows:
        family = row["family"]
        families.add(family)
        pairs = defaultdict(list)
        for name, (step,) in row["attack_trajectories"].items():
            idx = step["chosen"]
            command, x = step["actions"][idx], step["inputs"][idx]
            result = row["opponents"][name][row["defender"]]
            payout = result["payout"]
            if result.get("settled_at_stop") or (result["termination"] == "terminal") != (
                payout is not None
            ):
                raise ValueError("Invalid probe settlement")
            score = payout["stars"] if payout is not None else None
            if score is not None and (type(score) is not int or score not in range(4)):
                raise ValueError("Invalid probe stars")
            pairs[step["ply"]].append((_intent(command, x), array("f", x), score))
        targets = row["search_targets"]
        if len(targets) != len(pairs) or {t["ply"] for t in targets} != pairs.keys():
            raise ValueError("Expected one search target per probe")
        for root in targets:
            (a, u, x), (b, v, y) = pairs[root["ply"]]
            counts["pairs"] += 1
            counts["changed_probe"] += root["ply"] in row.get("changed_plies", ())
            counts["different_group"] += a != b
            counts["different_role"] += a[0] != b[0]
            counts["root_visits"] += sum(root["visits"])
            if x is None or y is None:
                counts["unresolved"] += 1
            elif u == v:
                counts["identical_features"] += 1
            elif x == y:
                counts["ties"] += 1
            elif min(x, y) == 0:
                counts["win_flips"] += 1
                wins.add(family)
            else:
                counts["star_flips"] += 1
    result = dict(counts, families=len(families), win_families=len(wins))
    for key in ("pairs", "root_visits"):
        result["per_1000_" + key] = 1000 * len(wins) / counts[key] if counts[key] else None
    if seconds is not None:
        if type(seconds) not in (int, float) or not math.isfinite(seconds) or seconds <= 0:
            raise ValueError("Expected positive elapsed seconds")
        result["per_hour"] = 3600 * len(wins) / seconds
    return result
