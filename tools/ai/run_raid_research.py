"""Opt-in research league. Run as python3 -m tools.ai.run_raid_research --help."""

import argparse
import asyncio
import fcntl
import json
import os
import tempfile
import time
from pathlib import Path

from . import raid_research
from .raid_flow import __main__ as native
from .raid_flow.decks import Decks
from .raid_flow.learner import Learner
from .raid_flow.pool import Pool, pack_paths
from .raid_flow.store import Store, digest, fingerprint, require


async def run(path, output, until, reserve, width, *, check_only=False):
    root, store = path.parent, Store(output)
    config = json.loads(path.read_bytes())
    require(config.get("balance", 5) == 5, "Research requires current deployments")
    hosts, pool_options = native.actor_settings(config)
    initial, controls, actors, history = native.sources(config, root, store)
    decks = Decks(root / "cards", config["steps"], config["registry"], history, balance=5)
    initial, seed = native.prepare_seed(config, root, store, decks, initial, controls, actors)
    lab = (root / config["lab"]).resolve()
    files = pack_paths(lab)
    pins = {k: digest(f.read_bytes()) for k, f in files.items()}
    code = native.dependencies()
    require(
        fingerprint(pins) == config["worker"] and fingerprint(code) == config["code"],
        "Worker or learner code changed",
    )
    extra = {p.name: digest(p.read_bytes()) for p in (Path(__file__), Path(raid_research.__file__))}
    signature = fingerprint([config, pins, code, extra, seed, width])
    # Validate all starts before spending time on the first update. In
    # particular, old TUNE or VALID rules must fail before reserving this deck.
    if check_only or not store.find("protocol"):
        require(
            decks.steps >= raid_research.GRACE + 4 and decks.steps % 2 == 0,
            "Invalid research horizon",
        )
        for split, count in (
            ("train", decks.steps),
            ("tune", 2 * ((decks.steps + 7) // 8) + 2),
            ("valid", decks.blocks),
        ):
            for index in range(1, count + 1):
                decks.get(split, index)
    if check_only:
        allocation = Store(root).find("allocation")
        require(not allocation or allocation["signature"] == signature, "Deck already allocated")
        return dict(signature=signature, updates=decks.steps - 2, width=width)
    native.bind(root, store, signature, until, reserve)
    store.record(
        "protocol",
        dict(
            signature=signature,
            initial=initial,
            controls=controls,
            registry=config["registry"],
            research=extra,
            width=width,
        ),
    )
    learner = Learner(store, measure_transfer=True, compare_defence=config.get("compare_defence"))
    league = raid_research.Research(
        store,
        None,
        decks,
        initial,
        controls,
        actors,
        history,
        learner,
        width=width,
        seed=seed,
        **native.training_options(config),
    )
    if store.find("final"):
        return await league.confirm()
    training = not store.find("research/selection")
    if training:
        require(not store.find("closed") and not store.find("frozen"), "Missing selection")
        require(until - reserve > time.time(), "No training window")
        learner.prepare()
    else:
        league.selected()
    pilot = min(decks.get("train", 1), key=lambda c: len(c["position"]["units"]))
    async with asyncio.timeout_at(asyncio.get_running_loop().time() + until - time.time() - 5):
        workers = await native.actors(
            store,
            lab,
            files,
            pins,
            hosts,
            until,
            pilot,
            seed["team"] if seed else initial,
            controls[1],
            sample=training,
        )
        pool = Pool(store, signature, workers, **pool_options)
        league.pool = pool
        pool.start()
        monitor = asyncio.create_task(pool.monitor())
        try:
            if training:
                budget = asyncio.timeout(max(0, until - reserve - time.time()))
                try:
                    async with budget:
                        await league.train()
                except TimeoutError:
                    if not budget.expired():
                        raise
                    print(
                        "Training paused. Resume the same schedule with a new deadline. VALID unused.",
                        flush=True,
                    )
                    return None
            return await league.confirm()
        finally:
            monitor.cancel()
            await asyncio.gather(monitor, return_exceptions=True)
            await pool.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--width", type=int, choices=(2, 3), default=3)
    parser.add_argument("--until", type=int, help="Absolute Unix stop time")
    parser.add_argument("--reserve", type=int, help="Seconds held for the one final")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--train", action="store_true")
    mode.add_argument(
        "--check-only",
        action="store_true",
        help="Verify inputs offline, without reserving the deck",
    )
    args = parser.parse_args()
    require(__debug__, "Checks disabled")
    os.umask(0o077)
    for k in ("OPENBLAS_NUM_THREADS", "MKL_NUM_THREADS", "OMP_NUM_THREADS", "NUMEXPR_NUM_THREADS"):
        os.environ[k] = "1"
    os.environ["CUBLAS_WORKSPACE_CONFIG"] = ":4096:8"
    if args.check_only:
        with tempfile.TemporaryDirectory() as output:
            result = asyncio.run(
                run(args.manifest.resolve(), output, None, None, args.width, check_only=True)
            )
        print(json.dumps(result))
        return
    if not (
        args.output
        and args.until
        and args.until > time.time() + 30
        and args.reserve
        and args.reserve > 0
    ):
        parser.error("--train requires --output, a future --until and a positive --reserve")
    args.output.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (args.output / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        result = asyncio.run(
            run(args.manifest.resolve(), args.output, args.until, args.reserve, args.width)
        )
    if result is None:
        raise SystemExit(75)
    print("confirmed", result["confirmed"], flush=True)


if __name__ == "__main__":
    main()
