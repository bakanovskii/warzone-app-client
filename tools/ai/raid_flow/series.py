"""Chain ordinary raid_flow manifests. Only the native VALID gate can promote a side."""

import argparse
import fcntl
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from . import __main__ as native
from . import panels
from .continuity import research_registry
from .engine import check_lineage
from .store import FILES, Store, digest, encode, fingerprint, require, write_once

STARTUP_SECONDS = 30


class _ReadOnly(Store):
    """Recheck a finished export without creating or repairing any files."""

    def export(self, team, name):
        require(self.find(name + "/weights") == team, "Changed export")
        for key, file in zip(team, FILES, strict=True):
            require((self.path / name / file).read_bytes() == self.get(key), "Changed weights")


def _verified(store, initial, controls):
    final = panels.verify_final(_ReadOnly(store.path), native.Decks, initial, controls)
    closed = store.find("closed")
    student = store.find(f"students/{closed['version']}")
    for key in [*student["team"], student["adam"], student["memory"]]:
        store.get(key)
    for version in reversed(range(closed["version"])):
        parent = store.find(f"students/{version}")
        require(
            parent and parent["version"] == version and student["parent"] == fingerprint(parent),
            "Broken series ancestry",
        )
        student = parent
    return final


def _inspect(root, config, store, *, bind_seed):
    """Validate static options even for later stages whose predecessor is still unknown."""
    balance = config.get("balance", 5)
    require(type(balance) is int and balance in native.BALANCES, "Unknown combat balance")
    require(type(config.get("context_defence", False)) is bool, "Invalid context_defence")
    initial, controls, actors, history = native.sources(config, root, store)
    decks = native.Decks(
        root / "cards", config["steps"], config["registry"], history, balance=balance
    )
    seed = None
    if bind_seed:
        initial, seed = native.prepare_seed(config, root, store, decks, initial, controls, actors)
    comparison = config.get("compare_defence")
    flow = native.Flow(
        store,
        None,
        decks,
        initial,
        controls,
        actors,
        history,
        native.Learner(store, compare_defence=comparison),
        seed=seed,
        nomination=config.get("nomination", "screened"),
        audit_defence=comparison is not None,
        **native.training_options(config),
    )
    return flow, seed


def _plan(path, journal):
    """Pin every input and check disjoint metadata before allocating any deck."""
    plan = json.loads(path.read_bytes())
    require(
        isinstance(plan, dict)
        and set(plan) == {"series"}
        and isinstance(plan["series"], list)
        and plan["series"],
        "Expected a nonempty series schedule",
    )
    code = native.dependencies()
    roots, layouts, seen = set(), set(), {}
    trained = set()
    previous_guard = False
    previous_format = None
    entries = []
    for i, spec in enumerate(plan["series"], 1):
        require(
            isinstance(spec, dict)
            and set(spec) == {"manifest", "seconds", "reserve"}
            and isinstance(spec["manifest"], str)
            and type(spec["seconds"]) is type(spec["reserve"]) is int
            and 0 < spec["reserve"] < spec["seconds"] - 180 - STARTUP_SECONDS,
            "Invalid series budget or manifest",
        )
        manifest = (path.parent / spec["manifest"]).resolve(strict=True)
        root = manifest.parent
        require(root not in roots, "Repeated deck directory")
        roots.add(root)
        config = json.loads(manifest.read_bytes())
        require(
            (i == 1 or not {"continue_from", "bootstrap_student"} & config.keys())
            and config.get("continuation_mode", "student") == "student"
            and (
                not (i > 1 or config.get("continue_from"))
                or config.get("inherit_train", True) is True
            ),
            "Series requires automatic student continuation",
        )
        hosts, _ = native.actor_settings(config)
        require(
            "desktop" in hosts
            and "address" not in hosts["desktop"]
            and all(type(h["slots"]) is int and h["slots"] > 0 for h in hosts.values())
            and sum(h["slots"] for h in hosts.values()) <= 23,
            "Invalid host budget",
        )
        files = native.pack_paths((root / config["lab"]).resolve())
        pins = {k: digest(p.read_bytes()) for k, p in files.items()}
        require(
            fingerprint(pins) == config["worker"] and fingerprint(code) == config["code"],
            "Worker or learner code changed",
        )
        with tempfile.TemporaryDirectory() as tmp:
            flow, _ = _inspect(root, config, Store(tmp), bind_seed=False)
            decks = flow.decks
            encoder = json.loads(flow.store.get(flow.initial[1]))["unit_encoder"]
            signature = (decks.balance, fingerprint(encoder))
            require(previous_format in (None, signature), "Incompatible series balance or encoder")
            require(not previous_guard or flow.guard_defence, "Cannot drop the playing defence")
            previous_format, previous_guard = signature, flow.guard_defence
        if i == 1 and "bootstrap_student" in config:
            origin = config["bootstrap_student"]
            require(
                isinstance(origin, dict) and isinstance(origin.get("path"), str),
                "Invalid bootstrap_student",
            )
            seen = Store(root / origin["path"]).find("exclusions")
            require(
                seen and fingerprint(seen) == origin.get("exclusions"),
                "Changed research TRAIN registry",
            )
            seen = research_registry(root, origin, seen)
            layouts.update(g for g, _ in seen.values())
            if "research_exclusions" in origin:
                # Extra research maps are skip-only. Do not let a later
                # archive declaration admit one as a historical TRAIN task.
                trained.update(seen)
        if i == 1 and config.get("continue_from"):
            prior = config["continue_from"]
            source = Store(root / prior["path"])
            protocol = source.find("protocol")
            require(protocol, "Missing predecessor protocol")
            final = _verified(source, protocol["initial"], protocol["controls"])
            require(fingerprint(final) == prior["final"], "Changed predecessor")
            seen = source.find("exclusions")
            layouts.update(g for g, _ in seen.values())
        for family, item in decks.identities.items():
            if decks.archive.get(family) == item == seen.get(family):
                require(family not in trained, "Series archive overlaps inherited training")
                continue
            require(family not in seen and item[0] not in layouts, "Reused series family or layout")
            seen[family] = item
            layouts.add(item[0])
        trained.update(decks.train.difference(decks.archive))
        run = Store(journal.path / "runs" / str(i))
        require(run.path == journal.path / "runs" / str(i), "Redirected series output")
        if not journal.find(f"started/{i}"):
            require(
                not Store(root).find("allocation")
                and not run.path.exists()
                and not (root / ".raid-flow-series.json").exists(),
                "Unregistered run or allocated deck",
            )
        entries.append(dict(spec, manifest=str(manifest), config=config, pins=pins))
    return entries, code


def _expected(root, config, pins, code):
    """Rebuild the native signature and exact student zero in scratch storage."""
    with tempfile.TemporaryDirectory() as tmp:
        shadow = Store(tmp)
        flow, seed = _inspect(root, config, shadow, bind_seed=True)
        protocol = dict(
            signature=fingerprint([config, pins, code, seed]),
            initial=flow.initial,
            controls=flow.controls,
            registry=config["registry"],
        )
        return protocol, flow.zero, shadow.find("exclusions")


def _run(manifest, directory, until, reserve, closed):
    # A fresh interpreter owns each resident CUDA learner and its native run lock.
    command = [
        sys.executable,
        "-B",
        "-m",
        "tools.ai.raid_flow",
        "--train",
        "--manifest",
        str(manifest),
        "--output",
        str(directory),
        "--until",
        str(until),
        "--reserve",
        str(reserve),
    ]
    if closed:
        command.append("--confirm-only")
    subprocess.run(
        command,
        cwd=Path(__file__).resolve().parents[3],
        check=True,
        timeout=max(1, until - time.time()),
    )


def _check_run(root, store, expected, config):
    # A previous supervisor may have exited while its learner was finishing
    # an audit. Never launch another group of workers alongside that process.
    lock = store.path / "lock"
    if lock.exists():
        with lock.open("rb") as handle:
            fcntl.flock(handle, fcntl.LOCK_SH | fcntl.LOCK_NB)
    protocol, zero, exclusions = expected
    allocation = Store(root).find("allocation")
    frozen, final = store.find("frozen"), store.find("final")
    require(final or not (store.path / "final.json").exists(), "Malformed series final")
    committed = store.find("students/1") or store.find("closed") or frozen or final
    manifest = root / ".raid-flow-series.json"
    if committed or manifest.exists():
        require(
            not manifest.is_symlink() and manifest.read_bytes() == encode(config),
            "Changed bound manifest",
        )
    if allocation is not None or committed:
        require(
            allocation == dict(signature=protocol["signature"], output=str(store.path)),
            "Changed series allocation",
        )
    for name, value in (("protocol", protocol), ("students/0", zero), ("exclusions", exclusions)):
        existing = store.find(name)
        if existing is not None or committed:
            require(existing == value, f"Changed series {name}")
    check_lineage(store, zero, config["steps"])
    require(frozen or not (store.path / "control").exists(), "VALID without frozen nominee")
    if frozen:
        require(
            frozen["initial"] == protocol["initial"]
            and frozen["nomination"] == config.get("nomination", "screened")
            and 1 <= frozen["version"] <= config["steps"],
            "Unbound frozen series",
        )
        panels._verify_nomination(store, native.Decks, frozen, protocol["controls"])
    return final


def _window(journal, i, start, entry, store, until):
    """Keep the original training cutoff even after a supervisor restart."""
    now = time.time()
    reserve = entry["reserve"]
    saved = bool(store.find("students/1"))
    slot = 1
    deadline = None
    while (window := journal.find(f"windows/{i}/{slot}")) is not None:
        deadline = window["until"]
        require(
            window["start"] == fingerprint(start)
            and type(deadline) is int
            and deadline == window["opened"] + entry["seconds"],
            "Changed series window",
        )
        slot += 1
    require(deadline is not None or not journal.find(f"started/{i}"), "Missing series window")
    if store.find("closed") or (saved and deadline is not None and now >= deadline - reserve):
        # A committed student may still need selection and the frozen tournament.
        # Another invocation can fund confirmation only, never additional training.
        end = int(now) + max(reserve, STARTUP_SECONDS + 1)
        if deadline and deadline <= until and deadline > now + STARTUP_SECONDS:
            end = min(end, deadline)
        return (end, True) if end <= until else None
    if deadline is None or (not saved and deadline <= now):
        deadline = int(now) + entry["seconds"]
        if deadline > until:
            return None
        journal.record(
            f"windows/{i}/{slot}",
            dict(start=fingerprint(start), opened=int(now), until=deadline),
        )
    if deadline > until or (not saved and deadline - reserve <= now + 180 + STARTUP_SECONDS):
        return None
    return deadline, False


def _run_stage(root, store, expected, config, manifest, deadline, reserve, confirm_only):
    for attempt in range(2):
        try:
            _run(manifest, store.path, deadline, reserve, confirm_only)
        except (subprocess.TimeoutExpired, subprocess.CalledProcessError) as error:
            if _check_run(root, store, expected, config):
                print(
                    f"Child exited after writing a final ({error}). Verifying it.", file=sys.stderr
                )
                return
            # Only a lost connection merits another worker pool. No retry on
            # invalid inputs, numerical errors, an expired deadline or a crash.
            if attempt or getattr(error, "returncode", None) != native.ACTOR_DISCONNECTED:
                raise
            remaining = deadline - time.time()
            if remaining <= STARTUP_SECONDS or (
                not store.find("students/1") and remaining <= reserve + 180 + STARTUP_SECONDS
            ):
                raise
            confirm_only = confirm_only or bool(store.find("closed")) or remaining <= reserve
            print("Reconnecting actors within the original deadline.", file=sys.stderr)
        else:
            require(_check_run(root, store, expected, config), "Series stopped without a final")
            return


def sequence(path, output, *, until=None):
    """Check only when until is absent. Return None if the next window does not fit."""
    journal = Store(output)
    entries, code = _plan(path.resolve(), journal)
    plan = dict(schedule=fingerprint(entries), count=len(entries), output=str(journal.path))
    require(journal.find("plan") in (None, plan), "Changed series schedule")
    previous = None
    for i, entry in enumerate(entries, 1):
        root = Path(entry["manifest"]).parent
        config = entry["config"].copy()
        if previous:
            config["continue_from"] = previous
        store = Store(journal.path / "runs" / str(i))
        expected = _expected(root, config, entry["pins"], code)
        protocol = expected[0]
        start = dict(
            plan=fingerprint(plan),
            signature=protocol["signature"],
            previous=config.get("continue_from"),
        )
        require(journal.find(f"started/{i}") in (None, start), "Changed series predecessor")
        completed = _check_run(root, store, expected, config)
        if i == 1 and until is not None:
            # Reject an invalid first seed before pinning an immutable schedule.
            journal.record("plan", plan)
        transition = journal.find(f"transitions/{i}")
        if not completed:
            require(not transition and not journal.find(f"started/{i + 1}"), "Missing series final")
            if until is None:
                return dict(plan, completed=i - 1)
            launch = _window(journal, i, start, entry, store, until)
            if launch is None:
                return None
            deadline, confirm_only = launch
            journal.record(f"started/{i}", start)
            manifest = root / ".raid-flow-series.json"
            require(not manifest.is_symlink(), "Redirected series manifest")
            write_once(manifest, encode(config))
            _run_stage(
                root, store, expected, config, manifest, deadline, entry["reserve"], confirm_only
            )
        final = _verified(store, protocol["initial"], protocol["controls"])
        previous = dict(path=str(store.path), final=fingerprint(final))
        result = dict(
            start=fingerprint(start),
            final=previous["final"],
            confirmed=final["confirmed"],
            promoted={side: final[side]["promote"] for side in ("attack", "defence")},
            diagnostic_sides=final["diagnostic_sides"],
            deployment=False,
        )
        require(transition in (None, result), "Changed series result")
        if until is not None:
            journal.record(f"transitions/{i}", result)
    return dict(plan, completed=len(entries), last=previous)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--schedule", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--until", type=int, help="Absolute Unix stop for the entire invocation")
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check-only", action="store_true")
    modes.add_argument("--train", action="store_true")
    args = parser.parse_args()
    require(__debug__, "Checks disabled")
    os.umask(0o077)
    if args.check_only:
        require(args.until is None, "No deadline for check-only")
        result = sequence(args.schedule, args.output)
    else:
        require(args.until and args.until > time.time(), "Missing or invalid deadline")
        args.output.mkdir(mode=0o700, parents=True, exist_ok=True)
        with (args.output / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            result = sequence(args.schedule, args.output, until=args.until)
    if result is None:
        print("Paused before the next series. Resume the same schedule with a later deadline.")
        raise SystemExit(75)
    print(json.dumps(result))


if __name__ == "__main__":
    main()
