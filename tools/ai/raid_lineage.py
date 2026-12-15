"""Separate exploration from promotion in sequential self-play runs."""

from copy import deepcopy


def continue_attack(report, *, experimental=False):
    """Compatibility entry point for older queues using a boolean carry flag."""
    return student_source("attack", report, changed=not experimental) == "candidate"


def opponents(generation, actor, anchor, champion, challenger, archives):
    """Return unique training opponents by digest. Hold tournament opponents fixed elsewhere."""
    if generation < 1 or actor == anchor:
        raise ValueError("Invalid training roster")
    pool = {"actor": actor, "anchor": anchor}
    if champion not in pool.values():
        pool["champion"] = champion
    if challenger not in pool.values():
        pool["challenger"] = challenger
    available = list(dict.fromkeys(k for k in archives if k not in pool.values()))
    if available:
        pool["rival"] = available[(generation - 1) % len(available)]
    return pool


def confirmation(screen, repeat, first_families, second_families):
    """Promote only a candidate that independently passed both complete league gates."""
    a, b = set(first_families), set(second_families)
    if not a or not b or a & b or len(a) != len(first_families) or len(b) != len(second_families):
        raise ValueError("Confirmation needs fresh independent families")
    result = deepcopy(screen)
    for side in ("attack", "defence"):
        if not screen[side]["recommend"]:
            continue
        row = result[side]
        row["confirmation"] = repeat[side]
        if not repeat[side]["recommend"]:
            row["recommend"] = False
            row["reasons"] = [*row["reasons"], "Not confirmed on a fresh panel"]
    return result


def student_source(side, report, *, changed, rollback=False):
    """Select training weights only. Re-evaluate a retained student on fresh starts.

    If a new update fails, its score does not describe the previous learner.
    Keep that learner for another attempt unless transfer already rejected it.
    An unchanged challenger supplies no evidence about a training step.
    """
    if side not in ("attack", "defence"):
        raise ValueError("Invalid training side")
    if report["recommend"]:
        return "candidate"
    if rollback:
        return "champion"
    fallback = "learner"
    primary = report.get("primary", {})
    if primary.get("families", 0) < 20 or primary.get("coverage", 0) < 0.8:
        return fallback
    schedule = report["all_scheduled"]
    if schedule["missing"]["new"] > schedule["missing"]["parent"]:
        return fallback
    win = primary["improvement_win"]
    stars = primary["improvement_stars"]
    if win < 0 or stars < 0 or (not win and not stars):
        return fallback
    # A failed replication is evidence too, even when the screen looked good.
    repeat = report.get("confirmation")
    if repeat is not None and not repeat["recommend"]:
        return fallback
    return "candidate"


def select_actor(scores):
    """Choose one experimental attacker from a crossed policy/value tuning panel.

    Map each name to one official 0..3 payout or None per family. Preserve the
    parent when the variants lose wins, stars, or two- and three-star finishes.
    The fixed-order tie break favours fewer changes. No promotion happens here.
    """
    if not scores or "actor" not in scores or not scores["actor"]:
        raise ValueError("Missing actor controls")
    n = len(scores["actor"])
    if any(
        len(row) != n
        or any(v is not None and (type(v) is not int or v not in range(4)) for v in row)
        for row in scores.values()
    ):
        raise ValueError("Invalid crossed comparison")
    ids = [i for i in range(n) if all(row[i] is not None for row in scores.values())]
    metrics = {}
    for key, row in scores.items():
        metrics[key] = dict(
            wins=sum(row[i] > 0 for i in ids),
            stars=sum(row[i] for i in ids),
            two_plus=sum(row[i] >= 2 for i in ids),
            three=sum(row[i] == 3 for i in ids),
            missing=row.count(None),
        )
    baseline = metrics["actor"]
    viable = [
        k
        for k, item in metrics.items()
        if item["missing"] <= baseline["missing"]
        and all(item[m] >= baseline[m] for m in ("wins", "stars", "two_plus", "three"))
    ]
    chosen = "actor"
    if len(ids) >= 20 and len(ids) >= 0.8 * n:
        chosen = max(
            viable,
            key=lambda k: (
                metrics[k]["wins"],
                metrics[k]["stars"],
                metrics[k]["two_plus"],
                metrics[k]["three"],
                k == "actor",
            ),
        )
    return dict(selected=chosen, metrics=metrics, families=n, complete=len(ids))


def sparring_actor(panel, assigned):
    """Use a distinct training-only opponent when no challenger cleared tuning."""
    if "challenger" in assigned:
        return None
    blocked = set(assigned.values())
    metrics = panel.get("metrics", {})
    options = [k for k in metrics if panel["actors"][k]["identity"] not in blocked]
    if not options:
        return None
    # Prefer successful attacks even if they lost stars relative to the parent.
    role = max(
        options, key=lambda k: (metrics[k]["wins"], metrics[k]["stars"], -metrics[k]["missing"])
    )
    return panel["actors"][role]
