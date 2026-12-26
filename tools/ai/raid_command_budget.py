"""Audit fresh TRAIN games against the automatic raid command budget, read-only."""

import argparse
import json
from collections import Counter
from pathlib import Path

from .raid_flow.store import Store, fingerprint, require
from .raid_horizon import check_command_costs

MAX_COMMANDS = 256
MAX_REPLAY_COMMANDS = 384


def project_commands(start, game, regular=MAX_COMMANDS, total=MAX_REPLAY_COMMANDS):
    """Project a fixed native line onto the automatic raid limits, without dialogue.

    Start includes all placements and the Start command. Reserve the closure
    before accepting a volley, even if some vehicles will later be blocked.
    """
    costs = game["command_costs"]
    require(
        type(start) is int
        and type(regular) is int
        and type(total) is int
        and 0 < start < regular <= total,
        "Invalid command limits",
    )
    check_command_costs(costs, game["plies"], game["frames"])
    commands = start
    actual = start
    score = 0
    closed = None
    full = start
    for free, queued, stars in costs:
        full += 1 + free
        if closed:
            continue
        if commands + 1 >= regular or actual + 2 + queued > total:
            closed = "regular" if commands + 1 >= regular else "replay"
            commands += 1
            actual += 1
        else:
            commands += 1
            actual += 1 + free
            score = stars
    return dict(
        full_commands=full,
        free_commands=full - start - len(costs),
        regular_commands=commands,
        replay_commands=actual,
        forced_close=closed,
        projected_stars=score if closed else game["stars"],
    )


def audit_game(position, game, limit=MAX_COMMANDS):
    """Keep the original lower bound comparable with older sampled logs."""
    require(
        position["phase"] == "battle"
        and position["energy"] == 0
        and position["result"] is None
        and not position.get("maneuver")
        and not position.get("maneuver_queue"),
        "Expected an initial deployment",
    )
    placed = sum(bool(u.get("own")) and u.get("profile") is not None for u in position["units"])
    plies = game["plies"]
    require(
        placed > 0
        and type(plies) is int
        and plies >= 0
        and type(limit) is int
        and limit > 0
        and game["split"] == "train",
        "Invalid initial army, trajectory or budget",
    )
    # Each native reply follows one attacker command. A final unpaired command
    # can also end the raid. The server counts placement and Start, excluding Open.
    start = placed + 1
    minimum = start + (plies + 1) // 2
    stars = game["stars"]
    if stars is None:
        require(game["stop"] in ("turn_limit", "repetition"), "Missing terminal outcome")
    else:
        require(
            game["stop"] == "terminal" and type(stars) is int and 0 <= stars <= 3,
            "Invalid terminal outcome",
        )
    previous = 0
    late = []
    for frame in game["frames"]:
        reply, score = frame["reply"], frame["stars"]
        require(
            type(reply) is int
            and previous < reply <= plies // 2
            and type(score) is int
            and 0 <= score <= 3,
            "Invalid sampled reply",
        )
        previous = reply
        if start + reply > limit:
            late.append(score)
    require(previous == plies // 2, "Missing final reply")
    # A sampled score below the terminal score after the deadline proves a late
    # gain. Sparse samples cannot reconstruct the exact score at the boundary.
    late_gain = stars is not None and any(score < stars for score in late)
    result = dict(
        minimum_commands=minimum,
        over_budget=minimum > limit,
        settled=stars is not None,
        late_gain=late_gain,
        late_first=late_gain and 0 in late,
    )
    if "command_costs" in game:
        require(not position.get("pvp", {}).get("messages"), "Unexpected deployment dialogue")
        result["automatic"] = project_commands(start, game)
    return result


def audit(store, first, last, limit=MAX_COMMANDS):
    require(1 <= first <= last, "Invalid step range")
    stats = {"attack": Counter(), "defence": Counter()}
    seen = set()
    for step in range(first, last + 1):
        samples = store.find(f"samples/{step}")
        child = store.find(f"students/{step}")
        require(
            samples and child and child["samples"] == fingerprint(samples["records"]),
            "Missing or uncommitted samples",
        )
        for rec in samples["records"]:
            if rec["refresh"]:
                continue
            card = store.json(rec["card"])
            family = card["family"]
            require(
                card["split"] == "train" and rec["family"] == family and family not in seen,
                "Repeated or mismatched TRAIN family",
            )
            seen.add(family)
            games = store.json(rec["row"])
            for role, counts in stats.items():
                game = games[role]
                require(game["family"] == family, "Mismatched game")
                report = audit_game(card["position"], game, limit)
                counts["total"] += 1
                if "automatic" in report:
                    projection = report["automatic"]
                    counts["measured"] += 1
                    counts["free_commands"] += projection["free_commands"]
                    if reason := projection["forced_close"]:
                        counts[f"closed_{reason}"] += 1
                        if report["settled"]:
                            counts["lost_stars"] += game["stars"] - projection["projected_stars"]
                if not report["settled"]:
                    counts[game["stop"]] += 1
                    continue
                counts["settled"] += 1
                counts["over_budget"] += report["over_budget"]
                counts["late_gain"] += report["late_gain"]
                counts["late_first"] += report["late_first"]
                counts["triples"] += game["stars"] == 3
                counts["late_triple"] += report["late_gain"] and game["stars"] == 3
    require(seen, "No fresh games")
    return dict(limit=limit, families=len(seen), **stats)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("store", type=Path)
    parser.add_argument("--first", type=int, default=1)
    parser.add_argument("--last", type=int, required=True)
    parser.add_argument("--limit", type=int, default=MAX_COMMANDS)
    args = parser.parse_args()
    print(json.dumps(audit(Store(args.store), args.first, args.last, args.limit), indent=2))


if __name__ == "__main__":
    main()
