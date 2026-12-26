"""Research lab. No default training, network activity or automatic deployment."""

import argparse
import asyncio
import fcntl
import gzip
import json
import os
import sys
import time
from pathlib import Path

from . import context, panels, vehicle_transfer
from .continuity import bootstrap, inherit
from .decks import BALANCES, Decks
from .engine import Flow
from .learner import Learner
from .pool import Pool, Slot, checked_priority, deploy, pack_paths, package
from .store import Store, digest, fingerprint, require

ACTOR_DISCONNECTED = 75


def check_models(store, students, controls, attackers):
    """Reply features come from the defender. Both learners must share their encoder."""
    encoders = set()
    for team in students:
        for i, version in [(0, 9), (2, 10)]:
            p = json.loads(store.get(team[i]))
            v = json.loads(store.get(team[i + 1]))
            require(
                (
                    p.get("format") == f"warzone-self-play-policy-v{version}"
                    or (
                        i == 2
                        and p.get("format") == "warzone-self-play-policy-v11"
                        and p.get("hidden")
                        and all(len(h["weights"]) == 113 for h in p["hidden"])
                    )
                )
                and v.get("pvp_objective_head", {}).get("standalone") is True,
                "Incompatible student architecture",
            )
        require(
            json.loads(store.get(team[4])).get("format") == "warzone-raid-plan-policy-v1",
            "Incompatible student planner",
        )
    leaves = {a[1] for a in attackers}
    for team in [*students, *controls]:
        leaves.update(team[1:4:2])
    for key in leaves:
        v = json.loads(store.get(key))
        require(
            v.get("format") == "warzone-self-play-value-v5" and v.get("unit_encoder"),
            "Missing value encoder",
        )
        encoders.add(fingerprint(v["unit_encoder"]))
    require(len(encoders) == 1, "Incompatible unit encoders")


def sources(config, root, store):
    def group(paths):
        return [store.put((root / p).read_bytes()) for p in paths]

    def team(paths):
        require(len(paths) == 5, "Missing policy, value or planner")
        return group(paths)

    start = team(config["initial"])
    opponents = [team(paths) for paths in config["controls"]]
    actors = [group(paths) for paths in config["actors"]]
    require(
        len(actors) >= 2
        and all(len(a) == 2 for a in actors)
        and len({tuple(a) for a in actors}) == len(actors),
        "Invalid opponent population",
    )
    require(
        len(opponents) == 2
        and opponents[0][:2] != opponents[1][:2]
        and opponents[0][2:] != opponents[1][2:],
        "Incomplete control roster",
    )
    history_raw = (root / "history.gz").read_bytes()
    require(digest(history_raw) == config["history"], "Changed historical panel")
    history = list(map(json.loads, gzip.decompress(history_raw).splitlines()))
    for t in history:
        require(t["card"]["split"] == "train" and len(t["actor"]) == 2, "Unexpected history")
        for k in t["actor"]:
            store.object_path(k)
            require(store.put((root / "actors" / k).read_bytes()) == k, "Changed archive actor")
    history.sort(
        key=lambda t: (
            t["card"]["family"] not in config.get("priority", []),
            len(t["line"]["pivots"]) == 1,
        )
    )
    require(fingerprint([start, opponents, actors]) == config["weights"], "Model inputs changed")
    check_models(store, [start], opponents, actors + [t["actor"] for t in history])
    return start, opponents, actors, history


def dependencies():
    ai = Path(__file__).resolve().parents[1]
    require(not {p.stem for p in ai.glob("*.py")} & sys.stdlib_module_names, "Module shadowing")
    # Pin imported training code too, without tying a run to unrelated project changes.
    paths = [*Path(__file__).parent.glob("*.py")]
    paths.extend(
        ai / (name + ".py")
        for name in (
            "raid_autonomy",
            "prepare_raid_population",
            "raid_pair_selection",
            "raid_stable_selection",
            "raid_plan_update",
            "raid_plan_feedback",
            "raid_horizon",
            "raid_search_targets",
            "raid_star_step",
            "raid_continuations",
            "raid_experience",
            "raid_opponent",
            "raid_defence_pairs",
            "search_raid_lines",
            "train_raid_star_self_play",
            "train_raid_full_policy",
            "train_raid_league_attack",
            "train_raid_line_value",
        )
    )
    return {str(p.relative_to(ai)): digest(p.read_bytes()) for p in paths}


async def verify_sampling(verify, host, base, card, team, reference):
    """Compare two independent captures to their combined form before scaling."""

    async def play(mode):
        task = dict(card=card, mode=mode, seed=191227, deep=mode in ("joint", "attack"))
        row = await verify(host, base, task, team)
        require(
            all(row[k] == reference[k] for k in ("stop", "stars", "digest")),
            "Observation changed a free game",
        )
        return row

    joint = await play("joint")
    attack = await play("attack")
    defence = await play("defence")
    require(
        all(joint[k] == attack[k] for k in ("roots", "attack_teacher"))
        and all(joint[k] == defence[k] for k in ("frames", "sampled_replies"))
        and joint.get("command_costs")
        == defence.get("command_costs")
        == attack.get("command_costs"),
        "Joint observation changed the search targets",
    )
    traced = await verify(host, base, dict(card=card, mode="probe", line=None), team)
    require(traced["free"] == reference, "Plan tracing changed stock play")
    if defence["frames"]:
        # A matching terminal digest alone does not ensure the sampled prefixes
        # can be replayed by the menu trainer. Check one before scaling out.
        from ..raid_continuations import MAX_REPLY
        from .menu_search import _check_stock

        task = dict(
            card=card,
            mode="branch",
            steps=["plan_trace"] * MAX_REPLY,
            full_trace=True,
            teacher=None,
        )
        result, path = await verify(host, base, task, team)
        _check_stock(defence, result, path)


async def actors(store, lab, files, pins, hosts, until, pilot, team, opponent, *, sample=False):
    require(
        hosts
        and all(type(h["slots"]) is int and h["slots"] > 0 for h in hosts.values())
        and sum(h["slots"] for h in hosts.values()) <= 23,
        "Invalid host budget",
    )
    require("desktop" in hosts and "address" not in hosts["desktop"], "Missing local reference")
    job = dict(card=pilot, mode="match", pair=True)
    paired = team + opponent[2:]
    slots = []

    # Verify a single local card before any deployment or larger batch.
    async def verify(host, base, task, weights):
        key = fingerprint([pins, task, weights])
        slot = Slot(store, host, base, until)
        try:
            return (await slot(key, task, weights))["data"]
        finally:
            await slot.close()

    local = hosts["desktop"]
    single = dict(card=pilot, mode="match")
    reference = await verify(local, lab, single, team)
    expected = await verify(local, lab, job, paired)
    require(
        expected == [reference, await verify(local, lab, single, team[:2] + opponent[2:])],
        "Paired evaluation changed the trajectories",
    )
    if sample:
        await verify_sampling(verify, local, lab, pilot, team, reference)
    remote = None
    for name, host in hosts.items():
        base = lab
        if "address" in host:
            if remote is None:
                remote = package(files, pins)
            try:
                base = await deploy(host, *remote)
                received = await verify(host, base, job, paired)
            except (TimeoutError, ConnectionError) as exc:
                print("Unavailable host", name, type(exc).__name__, flush=True)
                continue
            require(received == expected, "Cross-machine simulation divergence")
        slots.extend(
            (name, Slot(store, dict(host, slot_index=j), base, until)) for j in range(host["slots"])
        )
        print("verified host", name, host["slots"], flush=True)
    return slots


def bind(root, store, signature, until, reserve):
    # A new wall clock deadline may resume this experiment, never a new candidate on VALID.
    Store(root).record("allocation", dict(signature=signature, output=str(store.path)))
    store.record("sessions/" + str(time.time_ns()), dict(until=until, reserve=reserve))


def resume_series(config, root, store, decks, *, initial=None, controls=None, opponents=None):
    """Share the continuation policy between both training entry points.

    With continue_from, the student retains its own planner, optimizer and
    TRAIN memory. Set continuation_mode to legacy to use the confirmed planner
    and opt into inherited TRAIN separately with inherit_train.
    """
    migration = None
    if "vehicle_recheck" in config:
        require(
            bool(config.get("continue_from")) != bool(config.get("bootstrap_student"))
            and decks.balance in vehicle_transfer.PREVIOUS
            and isinstance(config.get("worker"), str)
            and config["worker"]
            and config.get("continuation_mode", "student") == "student"
            and config.get("inherit_train", True) is True,
            "Vehicle migration requires student continuation",
        )
        raw = (root / "vehicle-recheck.json").read_bytes()
        require(digest(raw) == config["vehicle_recheck"], "Vehicle recheck changed")
        migration = (config["worker"], json.loads(raw))
    if "bootstrap_student" in config:
        require(
            not {"continue_from", "continuation_mode", "inherit_train", "compare_defence"}
            & config.keys()
            and config.get("long_memory", True) is True
            and config.get("guard_defence", True) is True,
            "Research bootstrap requires a separate guarded TRAIN origin",
        )
        return bootstrap(
            store,
            decks,
            root,
            config["bootstrap_student"],
            migration=migration,
            initial=initial,
            roster=(controls, opponents),
            options=training_options(config),
        )
    prior = config.get("continue_from")
    mode = config.get("continuation_mode", "student")
    require(mode in ("student", "legacy"), "Unknown continuation mode")
    replay = config.get("inherit_train", prior is not None and mode == "student")
    require(type(replay) is bool, "Invalid inherit_train setting")
    if prior is None:
        require(
            not replay and "continuation_mode" not in config,
            "Continuation requires continue_from",
        )
        return continuation(store, decks)
    require(
        isinstance(prior, dict)
        and isinstance(prior.get("path"), str)
        and prior["path"].strip()
        and isinstance(prior.get("final"), str)
        and prior["final"],
        "Invalid continue_from",
    )
    return continuation(
        store,
        decks,
        Store(root / prior["path"]),
        prior["final"],
        replay=replay,
        mode=mode,
        migration=migration,
    )


def continuation(
    store, decks, previous=None, pin=None, *, replay=False, mode="legacy", migration=None
):
    """Load a pinned predecessor. Direct callers retain the original legacy defaults."""
    require(mode in ("student", "legacy"), "Unknown continuation mode")
    require(
        mode != "student" or (previous is not None and replay is True),
        "Student continuation requires a predecessor and inherited TRAIN",
    )
    exclusions = {}
    seed = None
    if previous is not None:
        final = previous.find("final")
        frozen = previous.find("frozen")
        require(
            final
            and frozen
            and fingerprint(final) == pin
            and fingerprint(frozen) == final["frozen"],
            "Unconfirmed predecessor",
        )
        closed = previous.find("closed")
        require(closed and closed["version"] == frozen["version"], "Missing closed checkpoint")
        row = previous.find(f"students/{closed['version']}")
        require(
            row
            and row["version"] == closed["version"]
            and len(row["team"]) == 5
            and row["adam"]
            and fingerprint(row) == closed["checkpoint"] == frozen["checkpoint"],
            "Inconsistent predecessor",
        )
        exclusions = previous.find("exclusions")
        require(fingerprint(exclusions) == frozen["exclusions"], "Previous exclusions changed")
        layouts = {g for g, _ in exclusions.values()}
        for f, item in decks.identities.items():
            if decks.archive.get(f) == item and exclusions.get(f) == item:
                continue
            require(f not in exclusions and item[0] not in layouts, "Previous card reused")
        confirmed = final["confirmed"]
        require(
            len(confirmed) == 5 and previous.find("confirmed/weights") == confirmed,
            "Wrong confirmed champion",
        )
        # Adam and the raw value EMA are bound to the four neural heads.
        # The confirmed team stays separate for tournament and export decisions.
        seed = dict(
            team=list(row["team"]) if mode == "student" else row["team"][:4] + [confirmed[4]],
            adam=row["adam"],
            offset=row["offset"] + row["version"],
            confirmed=confirmed,
        )
        for key in [*confirmed, *seed["team"], seed["adam"]]:
            require(store.put(previous.get(key)) == key, "Predecessor weight corruption")
        control = row.get("updates", {}).get("defence", {}).get("control")
        if mode == "student" and control is not None:
            require(
                len(control["weights"]) == 2 and control["steps"] == 16 * seed["offset"],
                "Stale comparison learner",
            )
            for key in control["weights"]:
                require(store.put(previous.get(key)) == key, "Changed comparison weights")
            seed["control"] = control
        if migration is not None:
            require(replay and mode == "student", "Invalid vehicle continuation")
            seed.update(
                vehicle_transfer.transfer(store, decks, previous, exclusions, row, *migration)
            )
        elif replay:
            seed.update(inherit(store, decks, previous, exclusions, row))
            if mode == "legacy" and seed["team"][4] != row["team"][4]:
                seed.pop("next_pairs", None)
                seed.pop("guard_check", None)
    store.record("exclusions", exclusions | decks.identities)
    return seed


def training_options(config):
    """Keep normal runs and branching research on one training contract."""
    budget = config.get("recovery_budget", 2)
    return dict(
        planner_passes=config.get("planner_passes", [5]),
        review_defence=config.get("review_defence", False),
        recovery_budget=budget,
        preserve_wins=config.get("preserve_wins", budget != 0),
        guard_defence=config.get("guard_defence", True),
        long_memory=config.get("long_memory", True),
        training_league=config.get("training_league", False),
        surprise_defence=config.get("surprise_defence", False),
        refit_planner=config.get("refit_planner", False),
        guard_replay=config.get("guard_replay", False),
        skip_diagnostic_validation=config.get("skip_diagnostic_validation", False),
        audit_guard_capture=config.get("audit_guard_capture", False),
        audit_guard_execution=config.get("audit_guard_execution", False),
        verify_defence=config.get("verify_defence", False),
        protect_update=config.get("protect_update", False),
        defence_menus=config.get("defence_menus", "off"),
        **({"stock_trace": config["stock_trace"]} if "stock_trace" in config else {}),
    )


def prepare_seed(config, root, store, decks, initial, controls, opponents):
    seed = resume_series(
        config, root, store, decks, initial=initial, controls=controls, opponents=opponents
    )
    if seed and "confirmed" in seed:
        initial = seed.pop("confirmed")
    contextual = config.get("context_defence", False)
    require(type(contextual) is bool, "Invalid context_defence")
    if contextual:
        seed = context.upgrade(store, initial, seed)
    if seed:
        students = [initial, seed["team"]]
        if "safety" in seed:
            students.append(seed["team"][:2] + seed["safety"]["defence"])
        check_models(store, students, controls, opponents)
    return initial, seed


def actor_hosts(config):
    reuse = config.get("reuse_arena", False)
    require(type(reuse) is bool, "Invalid arena reuse flag")
    hosts = {}
    for name, host in config["hosts"].items():
        enabled = host.get("reuse_arena", reuse)
        require(type(enabled) is bool, "Invalid host arena reuse flag")
        checked_priority(host.get("branch_priority", 0))
        hosts[name] = dict(host, reuse_arena=enabled)
    return hosts


def actor_settings(config):
    """Resolve the same worker and scheduler settings for both training runners."""
    hosts = actor_hosts(config)
    split = config.get("split_forks", False)
    require(type(split) is bool, "Invalid split_forks flag")
    priorities = {k: h["branch_priority"] for k, h in hosts.items() if "branch_priority" in h}
    return hosts, dict(split_forks=split, branch_priority=priorities)


def _check_window(store, until, reserve, confirm_only):
    if store.find("final") or store.find("students/1"):
        return
    require(not confirm_only, "No student for recovery")
    require(until - time.time() > reserve + 180, "No training window")


async def run(path, run_dir, until, reserve, *, confirm_only=False):
    config = json.loads(path.read_bytes())
    hosts, pool_options = actor_settings(config)
    root = path.parent
    lab = (root / config["lab"]).resolve()
    store = Store(run_dir)
    _check_window(store, until, reserve, confirm_only)
    initial, controls, opponents, history = sources(config, root, store)
    balance = config.get("balance", 5)
    require(type(balance) is int and balance in BALANCES, "Unknown combat balance")
    decks = Decks(root / "cards", config["steps"], config["registry"], history, balance=balance)
    initial, seed = prepare_seed(config, root, store, decks, initial, controls, opponents)
    files = pack_paths(lab)
    pins = {k: digest(p.read_bytes()) for k, p in files.items()}
    require(fingerprint(pins) == config["worker"], "Worker bundle changed")
    signature = fingerprint([config, pins, dependencies(), seed])
    require(fingerprint(dependencies()) == config["code"], "Training code changed")
    _check_window(store, until, reserve, confirm_only)
    bind(root, store, signature, until, reserve)
    store.record(
        "protocol",
        dict(
            signature=signature,
            initial=initial,
            controls=controls,
            registry=config["registry"],
        ),
    )
    if store.find("final"):
        return panels.verify_final(store, decks, initial, controls)
    comparison = config.get("compare_defence")
    learner = Learner(store, measure_transfer=True, compare_defence=comparison)
    if not confirm_only and not store.find("closed") and time.time() < until - reserve:
        learner.prepare()
    pilot = min(decks.get("train", 1), key=lambda c: len(c["position"]["units"]))
    async with asyncio.timeout(until - time.time() - 5):
        workers = await actors(
            store,
            lab,
            files,
            pins,
            hosts,
            until,
            pilot,
            seed["team"] if seed else initial,
            controls[1],
            sample=learner.ready,
        )
        pool = Pool(store, signature, workers, **pool_options)
        flow = Flow(
            store,
            pool,
            decks,
            initial,
            controls,
            opponents,
            history,
            learner,
            seed=seed,
            nomination=config.get("nomination", "screened"),
            audit_defence=comparison is not None,
            **training_options(config),
        )
        monitor = asyncio.create_task(pool.monitor())
        try:
            report = await flow.run(0 if confirm_only else until - reserve)
            print("confirmed", report["confirmed"], flush=True)
            if comparison is not None and time.time() < until - 65:
                await flow.finish_audit(until - 35)
        finally:
            monitor.cancel()
            await asyncio.gather(monitor, return_exceptions=True)
        print(
            json.dumps(dict(jobs=pool.counts, slot_seconds=pool.seconds, report=report)), flush=True
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--until", type=int, required=True, help="Unix time of absolute stop")
    parser.add_argument(
        "--reserve", type=int, required=True, help="Seconds reserved for confirmation"
    )
    parser.add_argument("--train", action="store_true", required=True)
    parser.add_argument(
        "--confirm-only", action="store_true", help="Recover from the last committed student"
    )
    args = parser.parse_args()
    require(
        0 < args.reserve and args.until > time.time() + 30 and __debug__,
        "Invalid deadline or checks disabled",
    )
    os.umask(0o077)
    for var in [
        "OPENBLAS_NUM_THREADS",
        "MKL_NUM_THREADS",
        "OMP_NUM_THREADS",
        "NUMEXPR_NUM_THREADS",
    ]:
        os.environ[var] = "1"
    os.environ["CUBLAS_WORKSPACE_CONFIG"] = ":4096:8"
    args.output.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (args.output / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        try:
            asyncio.run(
                run(
                    args.manifest.resolve(),
                    args.output,
                    args.until,
                    args.reserve,
                    confirm_only=args.confirm_only,
                )
            )
        except (ConnectionError, ExceptionGroup) as error:
            if isinstance(error, ExceptionGroup) and error.split(ConnectionError)[1] is not None:
                raise
            print(f"Actor disconnected ({type(error).__name__})", file=sys.stderr)
            raise SystemExit(ACTOR_DISCONNECTED) from error


if __name__ == "__main__":
    main()
