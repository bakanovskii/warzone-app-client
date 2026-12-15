"""Measure learning against the actual starting weights on the same starts.

A training decision can never promote a checkpoint. Only the two independent
league gates may do that. Roles below use model identities, not filenames.
"""

if __package__:
    from .score_raid_league import evaluate_attack, evaluate_defence
else:
    from score_raid_league import evaluate_attack, evaluate_defence


def paired_step(side, games, *, layouts, before, after, opponents, seed):
    """Reuse tournament cells and add the missing teacher or student cells once."""
    if side not in ("attack", "defence") or before == after:
        raise ValueError("Expected distinct checkpoints on one side")
    if len(set(opponents.values())) != len(opponents) or not opponents:
        raise ValueError("Expected distinct opponents")
    axis = {before: "parent", after: "new"}
    frozen = {digest: name for name, digest in opponents.items()}
    attackers, defenders = (axis, frozen) if side == "attack" else (frozen, axis)
    roster = dict(
        attacks={v: k for k, v in attackers.items()},
        defences={v: k for k, v in defenders.items()},
        layouts=layouts,
    )
    rows = []
    for row in games:
        a, d = row["attack_sha256"], row["defence_sha256"]
        if a in attackers and d in defenders:
            rows.append(dict(row, attack=attackers[a], defence=defenders[d]))
    evaluate = evaluate_attack if side == "attack" else evaluate_defence
    return evaluate(rows, roster, seed=seed)


def _clear_loss(report):
    p = report.get("primary", {})
    return any(
        ci and ci[1] < 0 for ci in (p.get("improvement_win_ci95"), p.get("improvement_stars_ci95"))
    )


def training_choice(screen, direct, *, changed, rollback=False):
    """Choose a reversible training checkpoint. Preserve unchanged weights.

    A poor update does not falsify its parent. When either arm has unresolved
    games, require a gain that survives worst-case completion on at least one
    endpoint. Equal missing counts can cover different games.
    """
    if screen["recommend"]:
        if not screen.get("confirmation", {}).get("recommend"):
            raise ValueError("Champion requires independent confirmation")
        return "candidate", "confirmed"
    if rollback:
        return "champion", "prior transfer failed"
    if not changed:
        return "learner", "identical weights"
    if not direct:
        raise ValueError("Missing comparison with training parent")
    p = direct["primary"]
    if p["families"] < 20 or p["coverage"] < 0.8:
        return "learner", "insufficient common families"
    if _clear_loss(direct) or _clear_loss(screen):
        return "learner", "regression on full games"
    if "confirmation" in screen and not screen["confirmation"]["recommend"]:
        return "learner", "failed replication"
    win, stars = p["improvement_win"], p["improvement_stars"]
    if win < 0 or stars < 0 or (win == 0 and stars == 0):
        return "learner", "no joint progress over training parent"
    scheduled = direct["all_scheduled"]
    if scheduled["missing"]["new"] or scheduled["missing"]["parent"]:
        limits = scheduled["missing_sensitivity"]
        if not any(limits["total_improvement_" + m + "_bounds"][0] > 0 for m in ("win", "stars")):
            return "learner", "progress sensitive to unresolved games"
    return "candidate", "improved over training parent"


def tuning_choice(rows):
    """Select a provisional defence on common tuning games, leaving the arena closed.

    Each row maps candidate names to two official attacker payouts in fixed
    opponent order. Exclude an entire family if any arm lacks a settlement.
    """
    if not rows or "parent" not in rows[0]:
        raise ValueError("Missing defence controls")
    names = list(rows[0])
    complete = []
    missing = dict.fromkeys(names, 0)
    for row in rows:
        if row.keys() != rows[0].keys():
            raise ValueError("Missing defence arm")
        for key, payouts in row.items():
            if len(payouts) != 2 or any(
                x is not None and (type(x) is not int or x not in range(4)) for x in payouts
            ):
                raise ValueError("Expected two valid outcomes")
            missing[key] += payouts.count(None)
        if all(None not in r for r in row.values()):
            complete.append(row)
    stats = {}
    for key in names:
        z = [x for r in complete for x in r[key]]
        stats[key] = dict(wins=z.count(0), stars=sum(z), three=z.count(3), missing=missing[key])
    base = stats["parent"]
    eligible = [
        k
        for k, t in stats.items()
        if t["wins"] >= base["wins"]
        and t["stars"] <= base["stars"]
        and t["missing"] <= base["missing"]
    ]
    selected = "parent"
    if len(complete) >= 20 and len(complete) >= 0.8 * len(rows):
        selected = max(
            eligible,
            key=lambda k: (stats[k]["wins"], -stats[k]["stars"], -stats[k]["three"], k == "parent"),
        )
    return dict(selected=selected, stats=stats, families=len(rows), complete=len(complete))
