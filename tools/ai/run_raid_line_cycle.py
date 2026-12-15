"""Run bounded defence or two-sided generations from native command comparisons.

The adapter supplies native games, a trainer and a checkpoint store. A generation
can reuse training families, never an evaluation family. Each panel contains
one start per family. Only the laboratory parent changes on success.
"""

from copy import deepcopy

if __package__:
    from .score_raid_league import evaluate, evaluate_attack, evaluate_defence, verify_roster
else:
    from score_raid_league import evaluate, evaluate_attack, evaluate_defence, verify_roster


def check_schedule(rounds):
    if not rounds:
        raise ValueError("Empty cycle")
    train = set()
    reserved = set()
    names = set(rounds[0]["panels"])
    for stage in rounds:
        families = stage["train"]
        if not families or len(set(families)) != len(families):
            raise ValueError("Missing or repeated training family within a round")
        if not names or set(stage["panels"]) != names:
            raise ValueError("Missing training or validation panel")
        train.update(families)
        for group in stage["panels"].values():
            if not group or reserved.intersection(group) or len(set(group)) != len(group):
                raise ValueError("Missing or repeated validation family")
            reserved.update(group)
    if train.intersection(reserved):
        raise ValueError("Training family overlaps validation")


def run_cycle(adapter, rounds, parent, *, seed=131226):
    """Use model digests as identities. The adapter verifies its immutable inputs."""
    check_schedule(rounds)
    reports = []
    evaluated_layouts = set()
    for index, stage in enumerate(rounds, start=1):
        adapter.collect(index, parent, stage["train"])
        child = adapter.fit(index, parent)
        decisions = {}
        if child is None:
            reason = "insufficient_examples"
        elif child == parent:
            reason = "unchanged"
        else:
            panels = stage["panels"]
            rosters = deepcopy(adapter.freeze(index, parent, child, deepcopy(panels)))
            if set(rosters) != set(panels):
                raise ValueError("Validation panels changed")
            for name, roster in rosters.items():
                verify_roster(roster)
                if roster["defences"] != {"parent": parent, "new": child}:
                    raise ValueError("Wrong checkpoint for validation")
                if set(roster["layouts"]) != set(panels[name]):
                    raise ValueError("Unexpected validation families")
                layouts = set(roster["layouts"].values())
                if evaluated_layouts.intersection(layouts):
                    raise ValueError("Reused validation geometry")
                evaluated_layouts.update(layouts)
            for name, roster in rosters.items():
                games = adapter.matches(index, name, parent, child)
                decisions[name] = evaluate_defence(games, roster, seed=seed + index)
            reason = "passed" if all(r["recommend"] for r in decisions.values()) else "rejected"
        promoted = child if reason == "passed" else parent
        report = dict(
            generation=index,
            parent=parent,
            candidate=child,
            panels=decisions,
            reason=reason,
            champion=promoted,
        )
        adapter.record(report)
        reports.append(report)
        parent = promoted
    return reports


def _validate_cross_play(rosters, panels, parents, challengers, evaluated):
    """Verify all panels and both checkpoint axes before scheduling any games."""
    if set(rosters) != set(panels):
        raise ValueError("Missing validation panel")
    for name, roster in rosters.items():
        verify_roster(roster)
        for side, reference in (("attack", "old"), ("defence", "mini")):
            axis = roster[side + "s"]
            if axis.get("parent") != parents[side] or axis.get("new") != challengers.get(side):
                raise ValueError("Checkpoint changed before cross-play")
            if (len(challengers) == 2 or side not in challengers) and reference not in axis:
                raise ValueError("Missing frozen reference opponent")
            if len(challengers) == 1 and side in challengers and set(axis) != {"parent", "new"}:
                raise ValueError("Expected exactly two models on the challenged side")
        layouts = roster["layouts"]
        if set(layouts) != set(panels[name]) or evaluated.intersection(layouts.values()):
            raise ValueError("Unexpected or reused validation layout")
        evaluated.update(layouts.values())


def run_self_play(adapter, rounds, attack, defence, *, seed=131226):
    """Train one response per side, then compare both against frozen opponents.

    The adapter verifies dataset geometry and checkpoints and records each round.
    A challenger teaches the opposing side even if it later fails promotion.
    Each next round inherits only the independently accepted parents.
    For validation, a missing candidate is represented by its parent. With a
    single change, freeze only parent and new on that axis, facing the other
    parent and its archived reference (old attack or mini defence).
    """
    check_schedule(rounds)
    parents = {"attack": attack, "defence": defence}
    reports = []
    evaluated = set()
    for i, stage in enumerate(rounds, 1):
        train = tuple(stage["train"])
        attacker = adapter.train_attack(i, train, parents["attack"], parents["defence"])
        opponent = parents["attack"] if attacker is None else attacker
        defender = adapter.train_defence(i, train, opponent, parents["defence"])
        children = {"attack": attacker, "defence": defender}
        challengers = {s: c for s, c in children.items() if c is not None and c != parents[s]}
        panels = stage["panels"]
        results = {}
        rosters = {}
        if challengers:
            entrants = parents | challengers
            rosters = deepcopy(adapter.freeze(i, parents.copy(), entrants.copy(), deepcopy(panels)))
            _validate_cross_play(rosters, panels, parents, challengers, evaluated)
            for name, roster in rosters.items():
                games = adapter.matches(i, name, parents.copy(), entrants.copy())
                if len(challengers) == 2:
                    results[name] = evaluate(games, roster=roster, seed=seed + i)
                else:
                    side = next(iter(challengers))
                    scorer = evaluate_attack if side == "attack" else evaluate_defence
                    results[name] = {side: scorer(games, roster=roster, seed=seed + i)}
        champions = {
            side: children[side]
            if side in challengers and all(r[side]["recommend"] for r in results.values())
            else parents[side]
            for side in parents
        }
        report = dict(
            generation=i,
            parents=parents,
            candidates=children,
            training_attack=opponent,
            rosters=rosters,
            panels=results,
            champions=champions,
            status="evaluated" if results else "incomplete_candidates",
        )
        adapter.record(report)
        reports.append(report)
        parents = champions
    return reports
