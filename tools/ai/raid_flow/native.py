"""One isolated arena assignment, with a single deadline covering all subqueries."""

import json
import math
import os
import re
import subprocess
import time
from collections import Counter
from pathlib import Path

from .. import raid_continuations, raid_horizon
from . import forks, reanalysis
from .store import FILES, digest, encode, fingerprint, require

LEAGUE = dict(
    name="base",
    controller="native_siege",
    policy="policy.json",
    value="value.json",
    plan="plan.json",
    simulations=24,
)
DEFENCE_BUDGET = 128
DEFENCE_NEGATIVES = 32
TURNS = 2 * raid_horizon.MAX_REPLIES


def _outcome(raw, name="base"):
    game = raw["opponents"]["archived_attack"][name]
    stop = game["termination"]
    payout = game["payout"]
    commands = raw["command_digests"]["archived_attack"][name]
    require(
        not game.get("settled_at_stop") and re.fullmatch("[a-f0-9]{64}", commands),
        "Missing native commands or artificial settlement",
    )
    if payout is None:
        require(stop in ("turn_limit", "repetition"), "Unexplained missing outcome")
        stars = None
    else:
        stars = payout["stars"]
        require(
            stop == "terminal" and type(stars) is int and 0 <= stars <= 3, "Invalid native payout"
        )
    return dict(stop=stop, stars=stars, digest=commands)


def _observe(query, task, directory):
    card = task["card"]
    attack = task["mode"] in ("attack", "joint")
    defence = task["mode"] in ("defence", "joint")
    deep = task.get("deep", False)
    dense = task.get("dense_attack", False)
    teach_dense = task.get("dense_teacher", False)
    seed = fingerprint([task.get("seed", 0), card["family"]])
    req = dict(defence_line=["stock"] * raid_horizon.MAX_REPLIES, line_value=True)
    if attack:
        req.update(
            attack_trajectory_reference="base",
            full_attack_trajectory=True,
            attack_trajectory_plies=reanalysis.sample_plies(seed, deep, dense=dense),
        )
        if dense:
            req["attack_sample_seed"] = int(seed[:16], 16)
    if defence:
        req.update(
            line_teacher=dict(
                budget=DEFENCE_BUDGET,
                replies=raid_horizon.teacher_replies(seed),
                negative_limit=DEFENCE_NEGATIVES,
            )
        )
    # Preserve the original replay request for the independent attack teacher.
    fused = task.get("stock_trace", False)
    options = req
    if fused:
        options = dict(
            req, defence_line=["plan_trace"] * raid_horizon.MAX_REPLIES, line_follow_course=True
        )
    raw = query(options)
    outcome = _outcome(raw)
    game = raw["opponents"]["archived_attack"]["base"]
    full = raw["defence_line"]
    require(
        0 <= game["plies"] <= TURNS and len(full) == game["plies"] // 2, "Incomplete native line"
    )
    if fused:
        require(
            raw.get("line_follow_course") is True
            and all(
                f["reply"] == i
                and f["stock"] == f["played"]
                and "line_course" in f
                and "line_offered" not in f
                and "teacher_index" not in f
                for i, f in enumerate(full, 1)
            ),
            "Incomplete ordinary planner trace",
        )
        # Match the branch API. search_target belongs only to the learner.
        path = [{k: v for k, v in f.items() if k != "search_target"} for f in full]
        # Keep the original value sample, prefix digests and teacher inputs.
        full = [
            {k: v for k, v in f.items() if k not in ("plan", "line_course", "simulations")}
            for f in full
        ]
        raw["defence_line"] = full
    extra = {}
    if "command_costs" in game:
        costs = game["command_costs"]
        raid_horizon.check_command_costs(costs, game["plies"], full)
        extra["command_costs"] = costs
    if task.get("surprise_defence"):
        extra["defence_teacher"] = reanalysis.defence(query, req["line_teacher"], raw)
    frames = raid_horizon.sample_frames(
        full, seed, extra_reply=extra.get("defence_teacher", {}).get("reply")
    )
    if defence:
        for frame in frames:
            if "search_target" in frame:
                require(
                    frame["search_target"].get("negative_limit") == DEFENCE_NEGATIVES,
                    "Arena did not export the requested defence sample",
                )
                i = frame["reply"] - 1
                frame["criticality"] = reanalysis.priority(full[i - 1] if i else None)
    roots = []
    audit = {}
    if attack:
        base = raw["attack_trajectories"]["archived_attack"]
        plies = [r["ply"] for r in base]
        require(
            plies == sorted(set(plies))
            and all(
                0 <= p < game["plies"] and p + 1 in req["attack_trajectory_plies"] for p in plies
            ),
            "Unexpected attack ply",
        )
        targets = {}
        if dense:
            require(
                all(type(p) is int for p in plies)
                and plies == [p - 1 for p in req["attack_trajectory_plies"] if p <= game["plies"]],
                "Incomplete dense attack trajectory",
            )
        if deep:
            targets, audit = reanalysis.deep(query, req, raw)
        if teach_dense:
            targets, audit = reanalysis.dense_teacher(query, req, raw, seed)
        for row in base:
            ply = row["ply"]
            if teach_dense and ply not in targets:
                continue
            budget = reanalysis.DEEP_BUDGET if ply in targets else reanalysis.CONTROL_BUDGET
            if dense and not teach_dense:
                root = reanalysis.compact(row, budget)
            else:
                root = reanalysis.sparse(targets.get(ply, row), budget, seed + str(ply))
            if root:
                i = ply // 2
                root["criticality"] = reanalysis.priority(full[i - 1] if i else None)
                if ply in targets:
                    root["teacher_budget"] = budget
                    root["control_visits"] = sum(row["visits"])
                roots.append(root)

    # Paths and worker IDs must not leak into checkpoint identity.
    keys = [digest((directory / name).read_bytes()) for name in FILES]
    observation = dict(
        **outcome,
        family=card["family"],
        split="train",
        attack=fingerprint(keys[:2]),
        model=fingerprint([LEAGUE, *keys[2:]]),
        plies=game["plies"],
        payout=game["payout"],
        frames=frames,
        sampled_replies=[f["reply"] for f in frames],
        roots=roots,
        attack_teacher=audit,
        **extra,
    )
    if not fused:
        return observation
    # Keep the entire prefix and course history. Only sampled teacher roots
    # can be chosen by menu_search. The extra surprise reply is now known.
    candidates = {
        f["reply"]
        for f in frames
        if "search_target" in f and f["reply"] <= raid_continuations.MAX_REPLY
    }
    for f in path:
        if f["reply"] not in candidates:
            f.pop("plan", None)
            f.pop("simulations", None)
    return [observation, [outcome, path]]


def _menu_probe(query, task):
    """Compare teacher searches on a fixed prefix, optionally playing one decision.

    The diagnostic has no training trajectory. Observation stops at the last
    requested reply. A played pivot always gets a free suffix to the normal cap.
    """
    replies, minimum = task["replies"], task["menu_visits"]
    prefix = task.get("prefix", [])
    play = task.get("play", False)
    probe = task.get("menu_probe")
    intervention = task.get("intervention", "teacher")
    require(
        type(minimum) is int
        and minimum in range(5)
        and type(play) is bool
        and probe in (None, "trace", "equal_priors", "actor_replies")
        and (
            intervention == "teacher"
            or (
                play
                and probe is not None
                and (
                    intervention == "stock"
                    or (
                        isinstance(intervention, dict)
                        and set(intervention) == {"offer"}
                        and isinstance(intervention["offer"], dict)
                        and set(intervention["offer"]) == {"stock", "action"}
                        and intervention["offer"]["stock"] != intervention["offer"]["action"]
                    )
                )
            )
        )
        and isinstance(prefix, list)
        and isinstance(replies, list)
        and 1 <= len(replies) <= (1 if play else 6)
        and all(type(i) is int and len(prefix) < i <= raid_horizon.MAX_REPLIES for i in replies)
        and sorted(set(replies)) == replies
        and all(
            step in ("stock", "puct") or (isinstance(step, dict) and set(step) == {"offer"})
            for step in prefix
        ),
        "Invalid teacher probe",
    )
    line = prefix + ["stock"] * (replies[-1] - len(prefix))
    for i in replies:
        line[i - 1] = intervention if play else "plan_trace"
    teacher = dict(budget=DEFENCE_BUDGET, replies=replies, menu_visits=minimum)
    if probe is not None:
        teacher["menu_probe"] = probe
        if play and len(line) < raid_horizon.MAX_REPLIES:
            line.append("stock")
    raw = query(
        dict(
            defence_line=line,
            line_follow_course=True,
            line_value=True,
            line_teacher=teacher,
        ),
        turns=TURNS if play else 2 * len(line),
    )
    frames = raw["defence_line"]
    require(
        raw.get("line_follow_course") is True and len(frames) <= len(line), "Invalid teacher line"
    )
    history = []
    decisions = []
    for i, f in enumerate(frames, 1):
        require(f["reply"] == i and "line_course" in f, "Missing teacher prefix")
        if i > len(prefix) and not (play and i == replies[-1]):
            require(f["played"] == f["stock"], "Intervention during observation")
        if i in replies and "search_target" in f:
            target = f["search_target"]
            require(
                target["menu_seeds"]["minimum"] == minimum
                and sum(target["visits"]) == target["budget"] == DEFENCE_BUDGET,
                "Teacher seed budget mismatch",
            )
            if probe is not None:
                inspect = target["inspection"]
                sims = inspect["simulations"]
                forced = target["menu_seeds"]["source_indices"]
                visits = dict(zip(target["source_indices"], target["visits"], strict=True))
                require(
                    inspect["probe"] == probe
                    and len(sims) == DEFENCE_BUDGET
                    and [j for j, _ in sims[: len(forced)]] == forced
                    and all(math.isfinite(value) for _, value in sims)
                    and Counter(j for j, _ in sims) == Counter(visits)
                    and sorted(e["index"] for e in inspect["edges"])
                    == sorted(j for j, n in visits.items() if n)
                    and len(inspect["contenders"]) <= 2,
                    "Inconsistent teacher simulation trace",
                )
                if play and isinstance(intervention, dict):
                    require(
                        f.get("line_offered") is True
                        and f["stock"] == intervention["offer"]["stock"]
                        and f["played"] == intervention["offer"]["action"],
                        "Missing offer",
                    )
                if play and intervention == "stock":
                    require(f["stock"] == f["played"], "Stock action changed")
            decisions.append(
                dict(
                    reply=i,
                    context=fingerprint([history, f["attack"], f["stock"], f["legal"]]),
                    stock=f["stock"],
                    played=f["played"],
                    offered=f.get("line_offered"),
                    course=f["line_course"],
                    after=f["after"],
                    plan=f.get("plan"),
                    target=target,
                )
            )
            if probe is not None and play:
                decisions[-1]["next_attack"] = frames[i]["attack"] if i < len(frames) else None
        history.append([f[k] for k in ("attack", "played", "after", "line_course")])
    return dict(decisions=decisions, trajectory=fingerprint(history), outcome=_outcome(raw))


def _planner_trial(query, step, *, trace):
    """Unassisted, whole-game TRAIN comparison at a fixed per-reply visit count."""
    require(step in ("plan_trace", "plan_deep", "plan_pair"), "Unexpected planner trial")
    raw = query(dict(defence_line=[step] * raid_horizon.MAX_REPLIES, line_follow_course=True))
    frames = raw["defence_line"]
    plies = raw["opponents"]["archived_attack"]["base"]["plies"]
    require(
        raw.get("line_follow_course") is True
        and type(plies) is int
        and 0 <= plies <= TURNS
        and len(frames) == plies // 2,
        "Incomplete planner trial",
    )
    budget = 24 if step == "plan_trace" else 32
    contests = switches = 0
    for i, frame in enumerate(frames, 1):
        require(
            frame["reply"] == i
            and frame["played"] == frame["stock"]
            and "line_course" in frame
            and not {"line_offered", "search_target", "teacher_index"}.intersection(frame)
            and frame["simulations"] == budget
            and ("review" in frame) == (step == "plan_pair"),
            "Wrong planner budget or assisted move",
        )
        offers = sorted(frame["plan"]["offers"], key=lambda o: -o["logit"])
        if len(offers) > 1:
            contests += 1
        if step == "plan_pair":
            r = frame["review"]
            a, b = r["values"]
            runner = offers[1]["action"] if len(offers) > 1 else None
            require(
                math.isfinite(a)
                and math.isfinite(b)
                and r["planner"] == (offers[0]["action"] if offers else frame["stock"])
                and r["runner_up"] == runner
                and r["extra"] == ([4, 4] if runner is not None else [8, 0])
                and frame["stock"] == (runner if b > a + 0.05 else r["planner"]),
                "Unverified pair review",
            )
            switches += frame["played"] != r["planner"]
    game = _outcome(raw)
    if trace:
        return game, frames
    return dict(game, replies=len(frames), contests=contests, switches=switches, budget=budget)


def run(task, directory, arena, pack, models, *, timeout=840, session=None):
    """Run one anonymized match, training trajectory, branch search or pupil check.

    The caller owns an isolated temporary directory with five model files.
    The executable prefix may contain a loader and its arguments.
    """
    require(
        type(timeout) in (float, int) and math.isfinite(timeout) and timeout > 0, "Invalid timeout"
    )
    deadline = time.monotonic() + timeout
    mode = task["mode"]
    card = task["card"]
    require(
        mode in ("attack", "defence", "joint", "fork", "branch", "probe", "menu", "match"),
        "Unknown native mode",
    )
    require(
        card["split"] == "train" or (mode == "match" and card["split"] in ("tune", "valid")),
        "Only matches may use held-out cards",
    )
    require(
        "stock_trace" not in task
        or (mode in ("defence", "joint") and type(task["stock_trace"]) is bool),
        "Stock trace requires a TRAIN defence observation",
    )
    require(
        isinstance(card["family"], str)
        and card["family"]
        and type(task.get("seed", 0)) is int
        and type(task.get("deep", False)) is bool
        and type(task.get("dense_attack", False)) is bool
        and (not task.get("dense_attack") or (mode in ("attack", "joint") and not task.get("deep")))
        and type(task.get("dense_teacher", False)) is bool
        and (not task.get("dense_teacher") or (mode == "attack" and task.get("dense_attack")))
        and type(task.get("surprise_defence", False)) is bool
        and (not task.get("surprise_defence") or mode in ("defence", "joint")),
        "Invalid task metadata",
    )
    require(
        not card["mission"]["opponent"]["name"] and not card["position"]["pvp"]["messages"],
        "Expected an anonymous card",
    )
    require(
        arena and Path(arena[0]).is_absolute() and Path(arena[-1]).is_absolute(),
        "Native command requires absolute executable paths",
    )
    directory, pack, models = map(Path.absolute, (Path(directory), Path(pack), Path(models)))
    league = [LEAGUE]
    if task.get("pair"):
        require(mode == "match", "Pairing is restricted to tournament games")
        other = dict(LEAGUE, name="other")
        for field in ("policy", "value", "plan"):
            other[field] = "other." + other[field]
        league.append(other)
    (directory / "league.json").write_bytes(encode(league))
    env = {k: v for k, v in os.environ.items() if not k.startswith("LAB_")}
    env.update(LAB_RAID_ESCAPE="1", LAB_RAID_OPPONENT="off", LAB_RAID_ATTACK_STARS="0")
    start = {k: card[k] for k in ("position", "mission", "raid")}
    start.update(
        attackers=["archived_attack"],
        defenders=[entry["name"] for entry in league],
        digest_commands=True,
        shared_attack_search=False,
        shared_defence_search=False,
        archived_budget=reanalysis.CONTROL_BUDGET,
        repetition_challenges=0,
        repetition_visits=6,
    )

    def query(options, *, turns=TURNS, cap=600):
        cmd = [
            *arena,
            "--raid-defence-stress",
            str(pack),
            "64",
            str(turns),
            "player.actor.leaf",
            str(models / "policy.json"),
            "player.actor.json",
            "league.json",
            str(models / "gen-value.json"),
            str(models / "gen-policy.json"),
            "--attack-strategies",
        ]
        limit = min(deadline - time.monotonic(), cap)
        if limit <= 0:
            raise TimeoutError("Native task deadline")
        payload = encode(start | options) + b"\n"
        if session is None:
            proc = subprocess.run(
                cmd, cwd=directory, input=payload, env=env, capture_output=True, timeout=limit
            )
            if proc.returncode:
                raise RuntimeError(proc.stderr[-600:].decode(errors="replace"))
            response = proc.stdout
        else:
            response = session.query(cmd, cwd=directory, env=env, payload=payload, timeout=limit)
        raw = json.loads(response)
        require(raw["raid"] == card["raid"], "Wrong raid returned by native worker")
        return raw

    if "attack_contest" in task:
        require(
            mode == "match"
            and card["split"] == "train"
            and set(task) == {"mode", "card", "attack_contest"}
            and task["attack_contest"] in ("opening", "runner_up", "third", "fourth", "whole"),
            "Attack contest requires an isolated TRAIN match and a known trial",
        )
        raw = query({"attack_contest": task["attack_contest"]})
        game = raw["opponents"]["archived_attack"]["base"]
        report = game.get("attack_contest")
        require(isinstance(report, dict), "Missing attack contest report")
        opening = report["opening"]
        require(
            type(game["plies"]) is int
            and 0 <= game["plies"] <= TURNS
            and type(report["decisions"]) is int
            and 0 <= report["decisions"] <= (game["plies"] + 1) // 2
            and type(report["overrides"]) is int
            and 0 <= report["overrides"] <= (game["plies"] + 1) // 2
            and (
                task["attack_contest"] == "whole"
                or (report["decisions"] == int(bool(opening)) and not report["overrides"])
            )
            and isinstance(opening, list)
            and (
                not opening
                or (
                    report["decisions"] > 0
                    and [x["visits"] for x in opening] == [12, 12, 4, 4]
                    and len({x["id"] for x in opening}) == 4
                    and all(
                        type(x["id"]) is int
                        and x["id"] >= 0
                        and type(x["terminal"]) is bool
                        and x["reply_visits"] == (0 if x["terminal"] else x["visits"] - 1)
                        and len(x["inputs"]) == 116
                        and all(math.isfinite(v) for v in x["inputs"])
                        and math.isfinite(x["average"])
                        and math.isfinite(x["prior"])
                        for x in opening
                    )
                    and all(opening[i]["average"] >= opening[i + 1]["average"] for i in (0, 2))
                )
            ),
            "Invalid attack contest allocation or missing reply",
        )
        return dict(_outcome(raw), plies=game["plies"], **report)
    if "planner_trial" in task:
        require(
            mode == "match"
            and card["split"] == "train"
            and set(task) <= {"mode", "card", "planner_trial", "trace"}
            and type(task.get("trace", False)) is bool,
            "Planner experiments require a single TRAIN game",
        )
        return _planner_trial(query, task["planner_trial"], trace=task.get("trace", False))
    if "hyena_trial" in task:
        trial = task["hyena_trial"]
        require(
            mode == "match"
            and not task.get("pair")
            and card["position"].get("maneuver_after_shot") is True
            and isinstance(trial, dict)
            and (
                card["split"] == "train"
                or not (
                    trial.get("collect") or trial.get("branches") or trial.get("force") is not None
                )
            ),
            "Hyena examples and interventions require a single TRAIN raid",
        )
        raw = query({"hyena_trial": trial})
        rows = raw["maneuvers"]
        require(isinstance(rows, list), "Missing maneuver decisions")
        plies = raw["opponents"]["archived_attack"]["base"]["plies"]
        require(type(plies) is int and plies >= 0, "Invalid native turn count")
        return dict(_outcome(raw), maneuvers=rows, plies=plies)
    if mode == "menu":
        return _menu_probe(query, task)
    if mode == "match":
        raw = query({})
        if task.get("pair"):
            return [_outcome(raw, entry["name"]) for entry in league]
        return _outcome(raw)
    if mode in ("attack", "defence", "joint"):
        return _observe(query, task, directory)

    def rollout(steps, teacher=None):
        opts = dict(defence_line=steps, line_value=True, line_follow_course=True)
        if teacher is not None:
            opts["line_teacher"] = dict(budget=DEFENCE_BUDGET, replies=[teacher])
        elif session is not None and mode == "branch":
            opts["reuse_branch"] = True
        raw = query(opts)
        if opts.get("reuse_branch"):
            reused = raw.get("reused_replies", 0)
            require(type(reused) is int and 0 <= reused <= len(steps), "Invalid branch reuse")
            session.reused_replies = reused
        require(raw.get("line_follow_course") is True, "Arena lacks branch course tracking")
        if mode == "branch" and task.get("full_trace"):
            plies = raw["opponents"]["archived_attack"]["base"]["plies"]
            line = raw["defence_line"]
            require(
                type(plies) is int
                and 0 <= plies <= TURNS
                and len(line) == plies // 2
                and all(f["reply"] == i for i, f in enumerate(line, 1)),
                "Incomplete full planner trace",
            )
        frames = raw["defence_line"][: len(steps)]
        if teacher and steps[teacher - 1] == "teacher_offer":
            require(len(frames) >= teacher, "Missing teacher reply")
            pivot = frames[teacher - 1]
            if pivot["played"] != pivot["stock"]:
                target = pivot.get("search_target") or {}
                selected = target.get("selected_index")
                require(
                    target.get("budget") == DEFENCE_BUDGET
                    and sum(target["visits"]) == DEFENCE_BUDGET
                    and type(selected) is int
                    and 0 <= selected < len(target["source_indices"])
                    and target["visits"][selected] > 0
                    and pivot.get("line_offered") is True,
                    "Unverified deep-search decision",
                )
                pivot["teacher_index"] = target["source_indices"][selected]
        for f in frames:
            require("line_course" in f, "Missing resulting plan memory")
            if f["stock"] != f["played"]:
                require(type(f.get("line_offered")) is bool, "Missing course provenance")
        return _outcome(raw), frames

    if mode == "fork":
        return forks.deep_fork(card["family"], rollout)
    if mode == "branch":
        steps, teacher = task["steps"], task.get("teacher")
        full_trace = task.get("full_trace", False)
        pivots = task.get("trace_pivots")
        require(
            isinstance(steps, list)
            and 1 <= len(steps) <= raid_continuations.MAX_REPLY
            and type(full_trace) is bool
            and (
                teacher is None
                or (
                    type(teacher) is int
                    and 1 <= teacher <= len(steps)
                    and (full_trace or teacher == len(steps))
                )
            )
            and [i + 1 for i, step in enumerate(steps) if step in ("teacher", "teacher_offer")]
            == ([] if teacher is None else [teacher]),
            "Invalid branch",
        )
        if pivots is not None:
            require(
                full_trace
                and card["split"] == "train"
                and teacher is None
                and isinstance(pivots, list)
                and 2 <= len(pivots) <= raid_continuations.MAX_DEPTH
                and all(type(i) is int for i in pivots)
                and pivots == [i for i, t in enumerate(steps) if isinstance(t, dict)]
                and all(
                    set(steps[i]) == {"offer"}
                    and isinstance(steps[i]["offer"], dict)
                    and set(steps[i]["offer"]) == {"stock", "action"}
                    and steps[i]["offer"]["stock"] != steps[i]["offer"]["action"]
                    for i in pivots
                ),
                "Unbound sequence of planner offers",
            )
        if full_trace:
            require(
                len(steps) == raid_continuations.MAX_REPLY
                and all(
                    step in ("plan_trace", "teacher_offer")
                    or (isinstance(step, dict) and set(step) == {"offer"})
                    for step in steps
                )
                and (pivots is not None or sum(step != "plan_trace" for step in steps) <= 1),
                "Expected one intervention or an explicit sequence of offers",
            )
            # Keep the search horizon fixed. Reconstruct the student's
            # ordinary continuation up to the existing native game limit.
            steps = steps + ["plan_trace"] * (raid_horizon.MAX_REPLIES - len(steps))
        outcome, frames = rollout(steps, teacher)
        if pivots is not None:
            require(
                [i for i, f in enumerate(frames) if f["stock"] != f["played"]] == pivots
                and all(
                    frames[i].get("line_offered") is True
                    and frames[i]["stock"] == steps[i]["offer"]["stock"]
                    and frames[i]["played"] == steps[i]["offer"]["action"]
                    for i in pivots
                ),
                "Arena did not reproduce the requested sequence",
            )
        for frame in frames:
            frame.pop("search_target", None)
        return [outcome, frames]
    if task.get("line") is not None:
        return raid_continuations.probe(
            card["family"], task["line"], rollout, redirect=True, review=task.get("review", False)
        )
    free, _ = rollout(["plan_trace"])
    return dict(
        free=free, status="ordinary", exact=False, frontier=None, forced=[], evidence=[], calls=1
    )
