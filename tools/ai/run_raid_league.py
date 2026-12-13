"""Finite two-sided raid training loop. Native match scheduling belongs to the lab adapter."""

import gzip
import hashlib
import json
import math
import os
import subprocess
import sys
import tempfile
from copy import deepcopy
from pathlib import Path

if __package__:
    from . import prepare_raid_population as population
    from . import score_raid_league as scoring
    from . import train_raid_history as history
    from . import train_raid_window as window
    from .train_raid_league_attack import LABEL_MODES, digest
else:
    import prepare_raid_population as population
    import score_raid_league as scoring
    import train_raid_history as history
    import train_raid_window as window
    from train_raid_league_attack import LABEL_MODES, digest


def write_json(path, obj):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(obj, allow_nan=False, sort_keys=True) + "\n")
    tmp.replace(path)


def load(path):
    return json.loads(path.read_text())


def lock(path, obj):
    if path.exists():
        if load(path) != obj:
            raise ValueError(f"Run inputs changed at {path}, use a fresh directory")
    else:
        write_json(path, obj)


def rows(path):
    with gzip.open(path, "rt") as source:
        yield from map(json.loads, source)


def save(path, records, splits):
    tmp = path.with_suffix(".tmp")
    count = 0
    with gzip.open(tmp, "wt", compresslevel=2) as stream:
        for record in records:
            split = record["split"]
            if split not in ("train", "valid") or splits.get(record["family"]) != split:
                raise ValueError("Unexpected or overlapping training family")
            print(json.dumps(record, allow_nan=False, separators=(",", ":")), file=stream)
            count += 1
    if not count:
        raise ValueError("Empty league data")
    tmp.replace(path)


def schedule(splits, panels, reserved):
    if set(splits.values()) != {"train", "valid"} or not panels:
        raise ValueError("Need train, valid and at least one evaluation panel")
    seen = set(reserved)
    if seen.intersection(splits):
        raise ValueError("Reserved training family")
    seen.update(splits)
    for panel in panels:
        if not panel or len(panel) != len(set(panel)) or seen.intersection(panel):
            raise ValueError("Empty, duplicate or overlapping evaluation panel")
        seen.update(panel)


def _layout_sha(markers):
    return hashlib.sha256(json.dumps(sorted(markers), separators=(",", ":")).encode()).hexdigest()


def layout_digest(position):
    """Hash the oriented building layout relative to the headquarters."""
    return _layout_sha(population.layout(position))


def start_digest(position, mission):
    """Include the entire anonymous deployment, sides and mission in match pairing."""
    data = json.dumps([position, mission], sort_keys=True, allow_nan=False, separators=(",", ":"))
    return hashlib.sha256(data.encode()).hexdigest()


def check_layouts(layouts, families):
    """Check all declared layouts jointly so renamed and reflected repeats fail."""
    if not isinstance(layouts, dict) or set(layouts) != families:
        raise ValueError("Supply the geometry of every scheduled and reserved family")
    keys = {f: frozenset(tuple(m) for m in layout) for f, layout in layouts.items()}
    if any(
        not isinstance(f, str)
        or not f.strip()
        or not k
        or any(len(m) != 5 or any(type(v) is not int for v in m) for m in k)
        or sum(m[:3] == (1000, 0, 0) for m in k) != 1
        for f, k in keys.items()
    ):
        raise ValueError("Expected complete HQ-relative building layouts")
    grouped = population.families(keys.values())
    if len(set(grouped.values())) != len(keys):
        raise ValueError("Repeated or overlapping layout geometries under different family names")
    return {f: _layout_sha(k) for f, k in keys.items()}


def checked_examples(
    records, layouts, *, attacks=None, defences=None, required_attacks=(), menu=False
):
    """Verify identities supplied by the collector, never infer them from the roster."""
    observed = set()
    for r in records:
        family = r["family"]
        if family not in layouts or r.get("layout_digest") != layouts[family]:
            raise ValueError("Training example has a different layout_digest")
        for mapping, field, key in (
            (attacks, "attack_sha256", "attack"),
            (defences, "defence_sha256", "defender"),
        ):
            if mapping is None:
                continue
            name = r.get(key)
            if name not in mapping or r.get(field) != mapping[name]:
                raise ValueError(f"Unverified {field} in training example")
        if r["split"] == "train":
            observed.add(r.get("attack"))
        if menu:
            if (
                r.get("settled_at_stop") is not None
                or not r.get("stops")
                or any(
                    stop not in ("terminal", "turn_limit", "repetition")
                    or (stop == "terminal") != (y is not None)
                    for stop, y in zip(r["stops"], r["y"], strict=True)
                )
            ):
                raise ValueError("Inconsistent official training outcomes")
        yield r
    if not set(required_attacks) <= observed:
        raise ValueError("Missing scheduled training opponent")


def combine(replay, responses, policy, reply_window=None):
    def annotate(row, *, legacy):
        if reply_window is None:
            if row.get("reply", 4) != 4:
                raise ValueError("Multiple reply numbers require a reply window")
            return {}
        reply = row.get("reply", 4 if legacy else None)
        first, last = reply_window
        if type(reply) is not int or not first <= reply <= last:
            raise ValueError("Missing or out-of-window response")
        return {"reply": reply}

    style = "archive_" + digest(policy)
    previous = {}

    def fingerprint(record):
        blob = json.dumps(record, sort_keys=True, allow_nan=False).encode()
        return hashlib.sha256(blob).digest()

    for old in rows(replay):
        old = dict(old, **annotate(old, legacy=True))
        if old.get("style") == style:
            previous[old["family"], old.get("reply", 4)] = fingerprint(old)
        yield old
    used = 0
    seen = set()
    for row in responses:
        if row["style"] != "archived_attack":
            raise ValueError("Expected responses to this generation's archived attacker")
        used += row["split"] == "train"
        record = dict(
            {k: row[k] for k in ("family", "split", "x", "history", "y", "terminal", "targets")},
            style=style,
            **annotate(row, legacy=False),
        )
        key = record["family"], record.get("reply", 4)
        if key in seen:
            raise ValueError("Duplicate response in generation")
        seen.add(key)
        if key in previous:
            if previous[key] != fingerprint(record):
                raise ValueError("Conflicting response for the same archived attack")
            continue
        yield record
    if not used:
        raise ValueError("No new training responses")


def fit_defence(data, folder, device, seed, mode="board"):
    import torch

    torch.set_num_threads(1)
    torch.use_deterministic_algorithms(True)
    groups = history.prepare(rows(data))
    report, value = history.fit(groups, device, (mode,), seed=seed)[mode]
    folder.mkdir(exist_ok=True)
    report.update(
        device=device,
        mode=mode,
        seed=seed,
        input_sha256=digest(data),
        rows={k: len(v) for k, v in groups.items()},
    )
    write_json(folder / "value.json", value)
    write_json(folder / "fit.json", report)


def fit_window(data, folder, device, seed, reply_window, mode="board"):
    # The same entry point as the standalone calibration, with the run's fixed bounds.
    subprocess.run(
        [
            sys.executable,
            "-Bu",
            Path(__file__).with_name("train_raid_window.py"),
            data,
            "--out",
            folder,
            "--device",
            device,
            "--mode",
            mode,
            "--seed",
            str(seed),
        ],
        check=True,
    )
    report = load(folder / "fit.json")
    first, last = reply_window
    report.update(
        device=device,
        input_sha256=digest(data),
        history_window=dict(
            first=first, last=last, margin=report["margin"], checkpoint=str(folder / "value.json")
        ),
    )
    write_json(folder / "fit.json", report)


def pair_parent_digest(defence):
    """Pin the exact defender and runtime configuration when scheduling a job."""
    hasher = hashlib.sha256(b"raid-pair-parent-v1\0")
    for name in ("value.json", "fit.json"):
        hasher.update(bytes.fromhex(digest(defence / name)))
    return hasher.hexdigest()


def pair_window(defence, folder, max_changes, min_gap, reply_window=(2, 24)):
    first, last = reply_window
    if (
        type(first) is not int
        or type(last) is not int
        or not 1 <= first <= last <= 320
        or type(max_changes) is not int
        or not 1 <= max_changes <= 8
        or type(min_gap) is not int
        or not 1 <= min_gap <= 320
    ):
        raise ValueError("Invalid pair history window")
    config = dict(
        first=first,
        last=last,
        max_changes=max_changes,
        min_gap=min_gap,
        margin=0.1,
        win_bonus=6,
        extra_actions=12,
    )
    inherited = load(defence / "fit.json").get("history_window")
    if (
        not isinstance(inherited, dict)
        or any(inherited.get(k) != v or type(inherited[k]) is bool for k, v in config.items())
        or inherited.get("review") is not None
    ):
        raise ValueError("The training parent's window differs from the frozen Mix configuration")
    if "checkpoint" in inherited:
        if not isinstance(inherited["checkpoint"], str) or not inherited["checkpoint"].strip():
            raise ValueError("Invalid pair history checkpoint path")
        checkpoint = Path(inherited["checkpoint"])
        if not checkpoint.is_absolute() and not checkpoint.is_file():
            checkpoint = defence / checkpoint
        if not checkpoint.is_file() or digest(checkpoint) != digest(defence / "value.json"):
            raise ValueError("The history window points to a different checkpoint")
    if "diverse_targets" in inherited:
        if type(inherited["diverse_targets"]) is not bool:
            raise ValueError("Expected boolean diverse_targets")
        config["diverse_targets"] = inherited["diverse_targets"]
    if "unlock_replies" in inherited:
        schedule = inherited["unlock_replies"]
        if (
            not isinstance(schedule, list)
            or len(schedule) != max_changes
            or any(type(r) is not int or not first <= r <= last for r in schedule)
            or sorted(schedule) != schedule
        ):
            raise ValueError("Invalid pair unlock_replies")
        config["unlock_replies"] = schedule
    return dict(config, checkpoint=str(folder / "value.json"))


def fit_pair(
    data,
    folder,
    defence,
    device,
    seed,
    max_changes,
    min_gap,
    reply_window=(2, 24),
    pair_objective="mixed",
    phase_starts=(),
):
    """Continue v4 on its own trajectories. Keep the underlying Mix rule frozen."""
    config = pair_window(defence, folder, max_changes, min_gap, reply_window)
    parent_key = pair_parent_digest(defence)
    if pair_objective not in ("mixed", "utility", "policy"):
        raise ValueError("Invalid pair_objective")
    continuations = set()
    releases = config.get("unlock_replies", [config["first"]] * max_changes)
    for row in rows(data):
        if row.get("match_parent") != parent_key:
            raise ValueError("Missing or stale match_parent in pair responses")
        continuation = row.get("continuation")
        if not isinstance(continuation, str) or not continuation.strip():
            raise ValueError("Missing pair continuation")
        continuations.add(continuation)
        reply, budget = row.get("reply"), row.get("budget_before")
        if type(reply) is not int or not config["first"] <= reply <= config["last"]:
            raise ValueError("Pair response outside training window")
        if type(budget) is not int or not 1 <= budget <= max_changes:
            raise ValueError("Unexpected pair intervention budget")
        used = max_changes - budget
        if any(reply < releases[i] + min_gap * (used - i) for i in range(used + 1)):
            raise ValueError("Pair response before a permitted intervention")
    if len(continuations) != 1:
        raise ValueError("A generation requires exactly one defence continuation")
    initial = defence / "value.json"
    parent = load(initial)
    options = []
    if parent["format"] == "warzone-history-value-v4":
        pair = parent.pop("pair")
        parent["format"] = "warzone-history-value-v1"
        options = [
            "--initial",
            initial,
            "--threshold",
            str(pair["threshold"]),
            "--risk",
            str(pair["risk"]),
        ]
    if parent["format"] != "warzone-history-value-v1":
        raise ValueError("A pair generation requires the Mix parent or a v4 student")
    if phase_starts:
        options.extend(["--phase-starts", *map(str, phase_starts)])
    folder.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=folder) as temp:
        path = Path(temp)
        write_json(path / "mix.json", parent)
        fit = path / "fit"
        subprocess.run(
            [
                sys.executable,
                "-Bu",
                Path(__file__).with_name("train_raid_pair.py"),
                data,
                "--parent",
                path / "mix.json",
                "--device",
                device,
                "--seed",
                str(seed),
                "--objective",
                pair_objective,
                "--output",
                fit,
                *options,
            ],
            check=True,
        )
        report = load(fit / "report.json")
        if (
            report.get("objective") != pair_objective
            or report.get("phase_starts", []) != list(phase_starts)
            or pair_parent_digest(defence) != parent_key
        ):
            raise ValueError("Pair objective or training parent changed during fit")
        (fit / "candidate.json").replace(folder / "value.json")
    report.update(
        mode="pair",
        calibration="fixed",
        history_window=config,
        match_parent=parent_key,
        continuation=continuations.pop(),
    )
    write_json(folder / "fit.json", report)


def configure_window(
    folder, adapter, valid, attacks, max_changes, min_gap, margin, metric, layouts=None
):
    """Keep first-change diagnostics separate from the actual runtime margin."""
    path = folder / "window" / "fit.json"
    report = load(path)
    config = report["history_window"]
    config.update(max_changes=max_changes, min_gap=min_gap)
    if margin is not None or max_changes > 1:
        report["first_change"] = {
            k: report.pop(k)
            for k in ("calibration", "margin", "selected", "grid", "minimum_changes", "validation")
            if k in report
        }
        if margin is not None:
            report.update(calibration="fixed", margin=margin)
        else:
            windows = {f"window_{i}": dict(config, margin=m) for i, m in enumerate(window.MARGINS)}
            games = list(
                adapter.window_matches(folder, valid.copy(), attacks.copy(), deepcopy(windows))
            )
            if layouts is not None:
                fingerprints = {name: digest(path) for name, path in attacks.items()}
                for row in games:
                    if (
                        row["attack"] not in fingerprints
                        or row.get("attack_sha256") != fingerprints[row["attack"]]
                        or row.get("layout_digest") != layouts[row["family"]]
                    ):
                        raise ValueError("Unverified window validation opponent or layout")
            report.update(window.calibrate_games(games, valid, attacks, windows, metric))
            write_json(folder / "validation-games.json", games)
        config["margin"] = report["margin"]
    write_json(path, report)


def label_opponent(records, defence):
    """Distinguish parent defenders even when the arena reuses the same roster name."""
    key = "parent_" + digest(defence / "value.json") + "_" + digest(defence / "fit.json")
    for row in records:
        if row["defender"] != "parent":
            yield row
            continue
        opponents = {}
        for profile, results in row["opponents"].items():
            if "parent" not in results or key in results:
                raise ValueError("Invalid parent defender results")
            opponents[profile] = {(key if k == "parent" else k): v for k, v in results.items()}
        yield dict(row, defender=key, opponents=opponents)


def identity(path, defender):
    return (digest(path / "value.json"), digest(path / "fit.json")) if defender else digest(path)


def reference_roster(references, initial, *, defender=False):
    roster = {}
    seen = set()
    for label, path in [("anchor", initial), *(references or {}).items()]:
        if (
            not isinstance(label, str)
            or not label.strip()
            or label != label.strip()
            or label in ("old", "new", "parent", "mini")
            or label in roster
        ):
            raise ValueError(f"Invalid reference name {label!r}")
        key = identity(path, defender)
        if key in seen:
            raise ValueError(f"Duplicate frozen opponent {label}")
        seen.add(key)
        roster[label] = path
    return roster


def lineup(roster, champion, *, defender=False):
    key = identity(champion, defender)
    remaining = {k: v for k, v in roster.items() if identity(v, defender) != key}
    return dict(remaining, parent=champion)


def hashes(files):
    return {str(p): digest(p) for p in files}


def match_roster(attacks, defences, old_attack, mini_manifest, layouts, panel):
    roster = dict(
        attacks=dict(old=digest(old_attack), **{k: digest(v) for k, v in attacks.items()}),
        defences=dict(
            mini=digest(mini_manifest), **{k: pair_parent_digest(v) for k, v in defences.items()}
        ),
        layouts={f: layouts[f] for f in panel},
    )
    scoring.verify_roster(roster)
    return roster


def champion_pair(attack, defence, generations):
    return dict(
        attack=dict(generation=generations["attack"], path=str(attack), files=hashes([attack])),
        defence=dict(
            generation=generations["defence"],
            path=str(defence),
            files=hashes([defence / "value.json", defence / "fit.json"]),
        ),
    )


def run_league(
    root,
    *,
    adapter,
    splits,
    panels,
    reserved,
    attack,
    defence,
    replay,
    inputs,
    device="cuda",
    seed=121226,
    draws=10000,
    reply_window=None,
    max_changes=1,
    min_gap=1,
    rescue_attack=False,
    discount_zero_star=False,
    attack_labels="demonstrations",
    continue_rejected=False,
    reference_attacks=None,
    reference_defences=None,
    defence_mode="board",
    pair_objective="mixed",
    pair_phase_starts=(),
    window_margin=None,
    primary_metric=None,
    strict_protocol=False,
    layouts=None,
    old_attack=None,
    mini_manifest=None,
):
    """Run one challenger pair per panel, promoting each side independently.

    The seed pair remains frozen. Candidates train from the laboratory champions
    unless continue_rejected explicitly continues the last exploratory pair.
    Either way tournaments compare candidates to champions and retain responses
    in each generation directory. Optional reference rosters map unique labels to paths.

    adapter.trajectories(folder, attack, defence) yields native labelled attack rows.
    With attack_labels="branches", collect full_attack_trajectory with state digests
    and actions for multiple pilots. "controlled" requires only each forced step
    with a continuation_digest from a matched continuation experiment.
    For defence_mode="pair", adapter.pair_responses(folder, new_attack, defence)
    yields full menus for this continuation only. Use the training parent's
    exact Mix window and keep the two opponents separate. Include
    match_parent=pair_parent_digest(defence) when scheduling each collection
    job, in addition to the environment's continuation fingerprint.
    adapter.responses(folder, new_attack) yields examples against new_attack. With
    reply_window=(first,last) include a reply number per observation. The adapter
    must use the exported history_window at collection and tournament time.
    With rescue_attack, include a unique source label per extra sweep of a family
    and defender. Reuse earlier generations' training data, never validation labels.
    adapter.matches(folder, panel, attacks, defences) adds the old attack and Mini.
    For multiple changes, supply a fixed window_margin or implement
    adapter.window_matches(folder, valid_families, attacks, windows). Play Mini
    and each named window against all supplied attacks on validation families
    only. Return match rows including the applied history_window for each window.
    The adapter must pin its binary, configuration and source data in inputs.
    """
    os.umask(0o077)
    os.environ.setdefault("CUBLAS_WORKSPACE_CONFIG", ":4096:8")
    schedule(splits, panels, reserved)
    if type(strict_protocol) is not bool:
        raise ValueError("Expected a boolean strict_protocol")
    if primary_metric is None:
        primary_metric = "win" if strict_protocol else "stars"
    if strict_protocol:
        if primary_metric != "win" or old_attack is None or mini_manifest is None:
            raise ValueError(
                "Strict league needs a win endpoint and pinned old_attack and mini_manifest"
            )
        scheduled = set(splits).union(reserved, *panels)
        layouts = check_layouts(layouts, scheduled)
    elif any(v is not None for v in (layouts, old_attack, mini_manifest)):
        raise ValueError("Set strict_protocol to verify layouts and implicit baselines")
    if type(continue_rejected) is not bool:
        raise ValueError("Expected a boolean continue_rejected")
    if primary_metric not in ("stars", "win") or defence_mode not in (*history.MODES, "pair"):
        raise ValueError("Invalid primary metric or defence mode")
    if type(draws) is not int or draws < 1:
        raise ValueError("Expected positive bootstrap draws")
    frozen_a = reference_roster(reference_attacks, attack)
    frozen_d = reference_roster(reference_defences, defence, defender=True)
    if type(rescue_attack) is not bool:
        raise ValueError("Expected a boolean rescue_attack")
    if type(discount_zero_star) is not bool or (rescue_attack and discount_zero_star):
        raise ValueError("The zero-star discount is available only for the standard attack fit")
    if attack_labels not in LABEL_MODES or (
        attack_labels != "demonstrations" and (rescue_attack or discount_zero_star)
    ):
        raise ValueError("Invalid attack labels or incompatible demonstration options")
    if (
        type(max_changes) is not int
        or not 1 <= max_changes <= 8
        or type(min_gap) is not int
        or not 1 <= min_gap <= 320
        or (reply_window is None and (max_changes, min_gap) != (1, 1))
    ):
        raise ValueError("Invalid history window budget or gap")
    if reply_window is not None:
        if (
            not isinstance(reply_window, (list, tuple))
            or len(reply_window) != 2
            or any(type(i) is not int for i in reply_window)
            or not 1 <= reply_window[0] <= reply_window[1] <= 320
        ):
            raise ValueError("Expected an inclusive reply window within 1..320")
        reply_window = list(reply_window)
    if window_margin is not None and (
        reply_window is None
        or type(window_margin) not in (int, float)
        or not math.isfinite(window_margin)
        or not 0 <= window_margin <= 3
    ):
        raise ValueError("Invalid fixed window_margin")
    pair_mode = defence_mode == "pair"
    if (
        not isinstance(pair_phase_starts, (list, tuple))
        or (pair_phase_starts and (not pair_mode or reply_window is None))
        or any(
            type(i) is not int or not reply_window[0] < i <= reply_window[1]
            for i in pair_phase_starts
        )
        or list(pair_phase_starts) != sorted(set(pair_phase_starts))
    ):
        raise ValueError("Invalid pair_phase_starts within the reply window")
    if pair_objective not in ("mixed", "utility", "policy") or (
        not pair_mode and pair_objective != "mixed"
    ):
        raise ValueError("Invalid pair_objective for selected defence mode")
    if pair_mode:
        if reply_window is None or window_margin not in (None, 0.1):
            raise ValueError("Pair mode requires the fixed Mix margin and an explicit reply window")
        if not callable(getattr(adapter, "pair_responses", None)):
            raise ValueError("Pair mode requires fresh pair_responses for the training parent")
        window_margin = 0.1
    native_grid = max_changes > 1 and window_margin is None
    if native_grid and not callable(getattr(adapter, "window_matches", None)):
        raise ValueError(
            "Multiple changes require validation window_matches or a fixed window_margin"
        )
    root.mkdir(exist_ok=True, parents=True)
    tools = Path(__file__).parent
    sources = [
        *inputs,
        *frozen_a.values(),
        *(path / name for path in frozen_d.values() for name in ("value.json", "fit.json")),
        *([] if pair_mode else [replay]),
        *[
            tools / f"{name}.py"
            for name in (
                "run_raid_league",
                "score_raid_league",
                "score_raid_branches",
                "train_raid_league_attack",
                "train_raid_history",
                "train_raid_window",
            )
        ],
    ]
    if pair_mode:
        sources.extend(
            tools / (name + ".py")
            for name in (
                "raid_pair",
                "collect_raid_pair",
                "prepare_raid_choices",
                "train_raid_pair",
            )
        )
    if attack_labels == "controlled":
        sources.append(tools / "collect_raid_attack.py")
    if strict_protocol:
        sources.extend([old_attack, mini_manifest, tools / "prepare_raid_population.py"])
    if rescue_attack:
        sources.append(tools / "train_raid_rescue.py")
    manifest = dict(
        strict_protocol=strict_protocol,
        layouts=layouts,
        old_attack=str(old_attack) if strict_protocol else None,
        mini_manifest=str(mini_manifest) if strict_protocol else None,
        continue_rejected=continue_rejected,
        primary_metric=primary_metric,
        defence_mode=defence_mode,
        pair_objective=pair_objective,
        pair_phase_starts=list(pair_phase_starts),
        window_margin=window_margin,
        attack_roster={name: str(p) for name, p in frozen_a.items()},
        defence_roster={name: str(p) for name, p in frozen_d.items()},
        replay=None if pair_mode else str(replay),
        reply_window=reply_window,
        max_changes=max_changes,
        min_gap=min_gap,
        rescue_attack=rescue_attack,
        discount_zero_star=discount_zero_star,
        attack_labels=attack_labels,
        inputs={str(p): digest(p) for p in sources},
        seed=seed,
        device=device,
        splits=splits,
        panels=panels,
        reserved=sorted(reserved),
        draws=draws,
    )
    protocol = root / "protocol.json"
    if not protocol.exists() and any(root.glob("g*/parents.json")):
        raise ValueError("Missing protocol for an existing run")
    lock(protocol, manifest)
    if not pair_mode:
        initial_replay = rows(replay)
        if strict_protocol:
            initial_replay = checked_examples(
                initial_replay,
                layouts,
                attacks=dict(old=digest(old_attack), **{k: digest(v) for k, v in frozen_a.items()}),
                menu=True,
            )
        if any(
            r["split"] not in ("train", "valid") or splits.get(r["family"]) != r["split"]
            for r in initial_replay
        ):
            raise ValueError("Replay contains unexpected families")
    past_samples = []
    reports = []
    champion_a, champion_d = attack, defence
    generations = dict(attack=0, defence=0)
    valid = sorted(f for f, s in splits.items() if s == "valid")
    for index, panel in enumerate(panels):
        folder = root / f"g{index + 1}"
        folder.mkdir(exist_ok=True)
        next_a = folder / "striker" / "attack.json"
        next_d = folder / ("board" if reply_window is None else "window")
        samples = folder / "trajectory.jsonl.gz"
        data = folder / "replay.jsonl.gz"
        results = folder / "games.json"
        report = folder / "score.json"
        stamp = folder / "complete.json"
        parents = folder / "parents.json"
        promoted = folder / "champions.json"
        attack_ready = folder / "attack-ready.json"
        defence_ready = folder / "defence-ready.json"
        window_ready = folder / "window-ready.json"
        prefix = next_d / "prefix-fit.json"
        if (
            (attack_ready.exists() and not parents.exists())
            or (defence_ready.exists() and not attack_ready.exists())
            or (window_ready.exists() and not attack_ready.exists())
            or (native_grid and defence_ready.exists() and not window_ready.exists())
            or (stamp.exists() and not defence_ready.exists())
        ):
            raise ValueError(f"Missing generation checkpoint in {folder}")
        lock(
            parents,
            dict(
                champions=champion_pair(champion_a, champion_d, generations),
                training=dict(
                    attack=str(attack),
                    defence=str(defence),
                    replay=None if pair_mode else str(replay),
                ),
                protocol=digest(protocol),
            ),
        )
        attack_files = [
            parents,
            samples,
            next_a,
            next_a.parent / "fit.json",
        ]
        defence_files = [
            *attack_files,
            attack_ready,
            data,
            next_d / "value.json",
            next_d / "fit.json",
        ]
        if native_grid:
            prefix_files = [*attack_files, attack_ready, data, next_d / "value.json", prefix]
            defence_files.extend([window_ready, prefix, folder / "validation-games.json"])
        artifacts = [*defence_files, defence_ready, results, report, promoted]
        roster_file = folder / "roster.json"
        if strict_protocol:
            artifacts.append(roster_file)
        attacks = lineup(frozen_a, champion_a)
        defences = lineup(frozen_d, champion_d, defender=True)

        if not stamp.exists():
            if pair_mode:
                pair_window(defence, next_d, max_changes, min_gap, reply_window)
                expected_parent = pair_parent_digest(defence)
            print(folder, "attack", flush=True)
            if not attack_ready.exists():
                records = adapter.trajectories(folder, attack, defence)
                if strict_protocol:
                    opponents = dict(
                        mini=digest(mini_manifest),
                        **{k: pair_parent_digest(v) for k, v in frozen_d.items()},
                    )
                    opponents["parent"] = pair_parent_digest(defence)
                    records = checked_examples(
                        records, layouts, attacks={"parent": digest(attack)}, defences=opponents
                    )
                trainer = "train_raid_league_attack.py"
                options = ["--discount-zero-star"] if discount_zero_star else []
                if attack_labels != "demonstrations":
                    options.extend(["--attack-labels", attack_labels])
                if rescue_attack:
                    trainer = "train_raid_rescue.py"
                    options = ["--unique-family"]
                    for path in past_samples:
                        options.extend(["--replay", path])
                    records = label_opponent(records, defence)
                save(samples, records, splits)
                subprocess.run(
                    [
                        sys.executable,
                        "-Bu",
                        tools / trainer,
                        *options,
                        "--parent",
                        attack,
                        "--out",
                        next_a.parent,
                        "--device",
                        device,
                        "--seed",
                        str(seed + index),
                        samples,
                    ],
                    check=True,
                )
            lock(attack_ready, hashes(attack_files))
            print(folder, "defence", flush=True)
            if not defence_ready.exists():
                if pair_mode:
                    # An earlier student changes the prefix and budget. Never join
                    # those outcomes to the current continuation by family alone.
                    responses = adapter.pair_responses(folder, next_a, defence)
                    if strict_protocol:
                        responses = checked_examples(
                            responses,
                            layouts,
                            attacks=dict(new=digest(next_a), old=digest(old_attack)),
                            required_attacks=("new", "old"),
                            menu=True,
                        )
                    save(data, responses, splits)
                    if pair_parent_digest(defence) != expected_parent:
                        raise ValueError("Pair training parent changed during collection")
                    fit_pair(
                        data,
                        next_d,
                        defence,
                        device,
                        seed + index,
                        max_changes,
                        min_gap,
                        reply_window,
                        pair_objective,
                        pair_phase_starts,
                    )
                elif not (native_grid and window_ready.exists()):
                    responses = adapter.responses(folder, next_a)
                    if strict_protocol:
                        responses = checked_examples(
                            responses, layouts, attacks={"new": digest(next_a)}, menu=True
                        )
                    save(
                        data,
                        combine(replay, responses, next_a, reply_window),
                        splits,
                    )
                    if reply_window is None:
                        fit_defence(data, next_d, device, seed, defence_mode)
                    else:
                        fit_window(data, next_d, device, seed, reply_window, defence_mode)
                    if native_grid:
                        write_json(prefix, load(next_d / "fit.json"))
                if native_grid:
                    lock(window_ready, hashes(prefix_files))
                    write_json(next_d / "fit.json", load(prefix))
                if reply_window is not None and not pair_mode:
                    configure_window(
                        folder,
                        adapter,
                        valid,
                        attacks,
                        max_changes,
                        min_gap,
                        window_margin,
                        primary_metric,
                        layouts,
                    )
                    if native_grid:
                        lock(window_ready, hashes(prefix_files))
            lock(defence_ready, hashes(defence_files))
            attacks["new"] = next_a
            defences["new"] = next_d
            roster = None
            if strict_protocol:
                roster = match_roster(attacks, defences, old_attack, mini_manifest, layouts, panel)
                lock(roster_file, roster)
            print(folder, "cross-play", flush=True)
            games = list(adapter.matches(folder, list(panel), attacks.copy(), defences.copy()))
            lock(defence_ready, hashes(defence_files))
            if strict_protocol:
                lock(
                    roster_file,
                    match_roster(attacks, defences, old_attack, mini_manifest, layouts, panel),
                )
            if (
                {g["family"] for g in games} != set(panel)
                or {g["attack"] for g in games} != {"old", *attacks}
                or {g["defence"] for g in games} != {"mini", *defences}
            ):
                raise ValueError("Tournament differs from its scheduled panel")
            metrics = scoring.evaluate(
                games, draws=draws, seed=seed + index, primary_metric=primary_metric, roster=roster
            )
            write_json(results, games)
            write_json(report, metrics)
        else:
            lock(stamp, hashes(artifacts))
            metrics = load(report)
        if metrics["attack"]["recommend"]:
            champion_a = next_a
            generations["attack"] = index + 1
        if metrics["defence"]["recommend"]:
            champion_d = next_d
            generations["defence"] = index + 1
        champions = champion_pair(champion_a, champion_d, generations)
        lock(promoted, champions)
        if not stamp.exists():
            write_json(stamp, hashes(artifacts))
        reports.append(
            {
                side: dict(
                    recommend=metrics[side]["recommend"],
                    reasons=metrics[side]["reasons"],
                    improvement=metrics[side]["primary"]["improvement_stars"],
                    win_improvement=metrics[side]["primary"]["improvement_win"],
                    champion_generation=generations[side],
                )
                for side in ("attack", "defence")
            }
        )
        print(folder, reports[-1], flush=True)
        past_samples.append(samples)
        attack, defence = (next_a, next_d) if continue_rejected else (champion_a, champion_d)
        replay = data
        # Do not publish an older pair while replaying completed generations.
        if index + 1 == len(panels) or not (root / f"g{index + 2}" / "complete.json").exists():
            write_json(root / "summary.json", reports)
            write_json(root / "champions.json", champions)
    return reports
